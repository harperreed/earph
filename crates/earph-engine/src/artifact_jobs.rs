// ABOUTME: Runs profile and diagnostic artifacts through one bounded worker lifecycle.
// ABOUTME: Drains completion ownership before normal cancellation and shutdown joins.
use super::*;
use earph_core::{diagnostics::*, profile_control::ProfileSaveBinding};
use std::{
    sync::mpsc::{self, Receiver, SyncSender, TryRecvError},
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};
enum Task {
    Profile {
        job: Box<ProfileWorkRequest>,
        catalog: Arc<Vec<Arc<ProfileRecord>>>,
        retained: u64,
    },
    Diagnostic {
        job: Arc<DiagnosticWorkRequest>,
        deadline: Instant,
    },
}
struct Work {
    task: Task,
    cancel: Arc<AtomicBool>,
}
enum Output {
    Profile {
        binding: ProfileSaveBinding,
        result: Result<ProfileWorkOutput, EngineError>,
    },
    Diagnostic {
        binding: DiagnosticBinding,
        result: Box<DiagnosticWorkCompletion>,
    },
}
struct Completion {
    id: RequestId,
    output: Output,
}
enum Kind {
    /// The binding outlives a settled save. Core frees its worker slot only for this binding.
    Profile(ProfileSaveBinding),
    Diagnostic,
}
struct Active {
    id: RequestId,
    cancel: Arc<AtomicBool>,
    kind: Kind,
}
pub(crate) struct ArtifactJobs {
    sender: Option<SyncSender<Work>>,
    receiver: Receiver<Completion>,
    active: Option<Active>,
    join: Option<JoinHandle<()>>,
}
impl ArtifactJobs {
    pub fn spawn(directory: PathBuf) -> Self {
        let (sender, work) = mpsc::sync_channel::<Work>(1);
        let (complete, receiver) = mpsc::sync_channel(1);
        let join = thread::spawn(move || {
            while let Ok(work) = work.recv() {
                let (id, output) = match work.task {
                    Task::Profile {
                        job,
                        catalog,
                        retained,
                    } => {
                        let result =
                            execute_profile(&job, &catalog, retained, &work.cancel, &directory);
                        (
                            job.request_id,
                            Output::Profile {
                                binding: job.binding,
                                result,
                            },
                        )
                    }
                    Task::Diagnostic { job, deadline } => {
                        let result =
                            diagnostic_artifacts::execute(&directory, &job, &work.cancel, deadline);
                        (
                            job.request_id.clone(),
                            Output::Diagnostic {
                                binding: job.binding.clone(),
                                result: Box::new(result),
                            },
                        )
                    }
                };
                if complete.send(Completion { id, output }).is_err() {
                    break;
                }
            }
        });
        Self {
            sender: Some(sender),
            receiver,
            active: None,
            join: Some(join),
        }
    }
    pub fn is_idle(&self) -> bool {
        self.active.is_none()
    }
    pub fn submit(&mut self, session: &Session, now: u64) -> Result<(), EngineError> {
        if self.active.is_some() {
            return Err(EngineError::new(
                ErrorCode::SourceBusy,
                "artifact worker is still retiring an operation",
            ));
        }
        let cancel = Arc::new(AtomicBool::new(false));
        let (id, kind, task) = if let Some(job) = session.diagnostic_work() {
            let remaining = job
                .deadline_monotonic_ns
                .checked_sub(now)
                .filter(|n| *n > 0)
                .ok_or(CANCELLED)?
                .min(DIAGNOSTIC_JOB_DEADLINE_NS);
            let deadline = Instant::now()
                .checked_add(Duration::from_nanos(remaining))
                .ok_or(BUDGET)?;
            (
                job.request_id.clone(),
                Kind::Diagnostic,
                Task::Diagnostic { job, deadline },
            )
        } else {
            let job = session.profile_work().ok_or(INVALID)?;
            (
                job.request_id.clone(),
                Kind::Profile(job.binding.clone()),
                Task::Profile {
                    job: Box::new(job),
                    catalog: session.profile_records()?,
                    retained: preparation_retained_bytes(session)?,
                },
            )
        };
        self.sender
            .as_ref()
            .ok_or(runtime::IO)?
            .try_send(Work {
                task,
                cancel: cancel.clone(),
            })
            .map_err(|_| runtime::IO)?;
        self.active = Some(Active { id, cancel, kind });
        Ok(())
    }
    pub fn cancel(&mut self, session: &mut Session) {
        session.cancel_artifact_work();
        if let Some(active) = &self.active {
            active.cancel.store(true, Ordering::Release);
        }
    }
    pub fn poll(
        &mut self,
        session: &mut Session,
        now: u64,
        directory: &Path,
        token: &str,
    ) -> Result<(), EngineError> {
        session.expire_profile_work(now);
        session.expire_diagnostic_work(now);
        if let Some(active) = &self.active {
            let cancel = match active.kind {
                Kind::Profile(_) => session
                    .profile_work()
                    .is_none_or(|j| j.request_id != active.id),
                Kind::Diagnostic => session.diagnostic_cancel_requested(&active.id),
            };
            if cancel {
                active.cancel.store(true, Ordering::Release);
            }
        }
        loop {
            let completion = match self.receiver.try_recv() {
                Ok(completion) => completion,
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    if self.join.as_ref().is_some_and(|j| j.is_finished()) && self.active.is_some()
                    {
                        let active = self.active.take().expect("checked active worker");
                        match active.kind {
                            Kind::Diagnostic => {
                                if let Some(job) = session.diagnostic_work() {
                                    let mut receipt = job.pending_receipt();
                                    receipt.reason =
                                        Some(DiagnosticArtifactReason::StorageUnavailable);
                                    session.complete_diagnostic_work(
                                        &job.request_id,
                                        &job.binding,
                                        now,
                                        DiagnosticWorkCompletion {
                                            receipt,
                                            status: earph_core::control::ReceiptStatus::Failed,
                                            error: Some(runtime::IO),
                                        },
                                    )?;
                                }
                            }
                            Kind::Profile(binding) => {
                                // A save that already settled keeps its receipt and only frees its slot.
                                let _ = session.complete_profile_work(
                                    &active.id,
                                    &binding,
                                    now,
                                    Err(runtime::IO),
                                    |_| Ok(()),
                                );
                            }
                        }
                    }
                    break;
                }
            };
            if self.active.as_ref().is_none_or(|a| a.id != completion.id) {
                continue;
            }
            self.active = None;
            match completion.output {
                Output::Diagnostic { binding, result } => {
                    session.complete_diagnostic_work(&completion.id, &binding, now, *result)?;
                }
                Output::Profile { binding, result } => {
                    let mut persistence_error = None;
                    let _ = session.complete_profile_work(
                        &completion.id,
                        &binding,
                        now,
                        result,
                        |staged| {
                            let bytes =
                                serde_json::to_vec(&staged.checkpoint()).map_err(|_| INVALID)?;
                            runtime::write_checkpoint(
                                directory,
                                &format!("{token}-profile-{}", staged.snapshot().revision),
                                &bytes,
                            )
                            .inspect_err(|e| persistence_error = Some(*e))
                        },
                    );
                    if let Some(error) = persistence_error {
                        return Err(error);
                    }
                }
            }
        }
        Ok(())
    }
}
impl Drop for ArtifactJobs {
    fn drop(&mut self) {
        if let Some(active) = &self.active {
            active.cancel.store(true, Ordering::Release);
        }
        self.sender = None;
        if let Some(join) = self.join.take() {
            while !join.is_finished() {
                let _ = self.receiver.recv_timeout(Duration::from_millis(10));
            }
            while self.receiver.try_recv().is_ok() {}
            let _ = join.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use earph_core::{
        control::{Command, CommandEnvelope, ControlLimits, Receipt, ReceiptStatus},
        ids::{OwnerId, ProfileId, ZoneId},
    };

    fn envelope(session: &Session, id: &str, payload: Command) -> CommandEnvelope {
        let state = session.snapshot();
        CommandEnvelope {
            schema_version: 1,
            request_id: RequestId::new(id).unwrap(),
            zone_id: state.zone_id,
            owner_id: state.owner_id,
            session_id: state.session_id,
            expected_revision: Some(state.revision),
            payload,
        }
    }
    fn save(session: &Session, id: &str) -> CommandEnvelope {
        let draft = serde_json::from_value(serde_json::json!({"name":"Owned","source_policy":"local_file","fidelity":"compatible_conversion",
            "output":{"backend":"alsa","route":"system","device_id":"owned","manual_setup":null},
            "volume":{"mode":"software","software_cap_millidecibels":-20000,"hardware_cap_millidecibels":null},
            "latency":{"mode":"balanced","max_resident_bytes":268435456,"max_preparation_bytes":268435456,"max_latency_frames":null},"corrections":[]})).unwrap();
        let port = serde_json::json!({"domain":"pcm","sample_rate_hz":48000,"channels":"stereo","precision":"signed16","max_quantum_frames":64});
        let graph = serde_json::from_value(serde_json::json!({"graph":{"schema_version":1,"output":"output","nodes":[
            {"id":"input","kind":{"kind":"input"},"format":port},{"id":"output","kind":{"kind":"output"},"format":port}],
            "edges":[{"from":"input","to":"output","from_port":0,"to_port":0}]},"processing":{"kind":"integer_bypass"}})).unwrap();
        envelope(
            session,
            id,
            Command::ProfilesCreate {
                id: ProfileId::new(id).unwrap(),
                draft: Arc::new(draft),
                graph: Arc::new(graph),
            },
        )
    }
    /// Returns a submitted save whose worker takes the job and waits. Dropping the sender ends that
    /// worker without a completion, as a panic in the real one does.
    fn stranded() -> (Session, CommandEnvelope, ArtifactJobs, SyncSender<()>) {
        let mut session = Session::new_owner(
            ZoneId::new("main").unwrap(),
            OwnerId::new("owner").unwrap(),
            ControlLimits::default(),
        );
        let command = save(&session, "save");
        assert_eq!(
            session.submit_graph(command.clone(), 1).status,
            ReceiptStatus::Accepted
        );
        let (sender, work) = mpsc::sync_channel::<Work>(1);
        let (complete, receiver) = mpsc::sync_channel(1);
        let (release, held) = mpsc::sync_channel::<()>(0);
        let join = thread::spawn(move || {
            let _complete: SyncSender<Completion> = complete;
            let _work = work.recv();
            let _ = held.recv();
        });
        let mut jobs = ArtifactJobs {
            sender: Some(sender),
            receiver,
            active: None,
            join: Some(join),
        };
        jobs.submit(&session, 1).unwrap();
        (session, command, jobs, release)
    }
    fn poll(jobs: &mut ArtifactJobs, session: &mut Session, now: u64) {
        // A lost worker has nothing to save, so a checkpoint write here would fail on this path.
        jobs.poll(session, now, Path::new("/nonexistent/earph"), "lost")
            .unwrap();
    }
    fn lose_worker(
        jobs: &mut ArtifactJobs,
        session: &mut Session,
        release: SyncSender<()>,
        now: u64,
    ) {
        drop(release);
        let end = Instant::now() + Duration::from_secs(10);
        while !jobs.is_idle() {
            assert!(Instant::now() < end, "the lost worker never retired");
            poll(jobs, session, now);
            thread::yield_now();
        }
    }
    fn receipt(session: &mut Session, command: &CommandEnvelope) -> Receipt {
        session.submit(command.clone())
    }

    #[test]
    fn a_settled_save_frees_core_when_its_worker_is_lost() {
        for (cause, now) in [("cancel", 2), ("timeout", u64::MAX)] {
            let (mut session, command, mut jobs, release) = stranded();
            if cause == "cancel" {
                jobs.cancel(&mut session);
            }
            poll(&mut jobs, &mut session, now);
            let settled = receipt(&mut session, &command);
            assert_eq!(settled.status, ReceiptStatus::Cancelled, "{cause}");
            // The worker still lives, so both layers keep its slot.
            assert!(!jobs.is_idle() && session.artifact_worker_busy(), "{cause}");
            let before = session.snapshot();
            lose_worker(&mut jobs, &mut session, release, now);
            assert!(!session.artifact_worker_busy(), "{cause}");
            assert_eq!(receipt(&mut session, &command), settled, "{cause}");
            let after = session.snapshot();
            assert_eq!(
                (after.revision, after.event_sequence),
                (before.revision, before.event_sequence),
                "{cause}"
            );
            assert!(session.profile_references().is_empty(), "{cause}");
        }
    }
    #[test]
    fn a_running_save_fails_when_its_worker_is_lost() {
        let (mut session, command, mut jobs, release) = stranded();
        lose_worker(&mut jobs, &mut session, release, 2);
        assert!(!session.artifact_worker_busy());
        let failed = receipt(&mut session, &command);
        assert_eq!(failed.status, ReceiptStatus::Failed);
        assert_eq!(failed.error, Some(runtime::IO));
    }
    #[test]
    fn a_lost_worker_cannot_free_the_slot_of_another_save() {
        let (mut session, _, mut jobs, release) = stranded();
        let job = session.profile_work().unwrap();
        session.cancel_artifact_work();
        let _ = session.complete_profile_work(
            &job.request_id,
            &job.binding,
            2,
            Err(runtime::IO),
            |_| Ok(()),
        );
        let next = save(&session, "next");
        assert_eq!(
            session.submit_graph(next.clone(), 2).status,
            ReceiptStatus::Accepted
        );
        lose_worker(&mut jobs, &mut session, release, 2);
        assert!(session.artifact_worker_busy());
        assert_eq!(receipt(&mut session, &next).status, ReceiptStatus::Accepted);
    }
}
