// ABOUTME: Claims a seek or output change against the worker's actual cursor after owner persistence.
// ABOUTME: Lets the owner withdraw an unclaimed control without stopping or waiting on playback.
use super::*;
use earph_core::control::LocalSeekPosition;
use std::sync::atomic::AtomicU8;

const PENDING: u8 = 0;
const CLAIMED: u8 = 1;
const STALE: u8 = 2;
const WITHDRAWN: u8 = 3;
const CHANGED: EngineError =
    EngineError::new(ErrorCode::StaleSession, "the observed local track changed");
const OCCUPIED: EngineError = EngineError::new(
    ErrorCode::SourceBusy,
    "the worker could not claim this track change",
);

#[derive(Clone, Copy)]
pub(crate) enum EntryChange {
    Seek(LocalSeekPosition),
    Output,
}

pub(crate) struct EntryControl {
    settings: Settings,
    entry_id: QueueEntryId,
    change: EntryChange,
    decision: Arc<AtomicU8>,
    wake: SyncSender<()>,
}
impl EntryControl {
    pub(super) fn claim(self, source: &mut Option<ActiveSource>) -> Option<Action> {
        let position = if matches!(self.change, EntryChange::Output) {
            source
                .as_mut()
                .and_then(ActiveSource::pcm_mut)
                .and_then(|current| {
                    let counters = current.output.progress().ok()?;
                    current.route_position(counters)
                })
        } else {
            None
        };
        self.claim_at(source.as_ref(), position)
    }

    fn claim_at(self, source: Option<&ActiveSource>, position: Option<u64>) -> Option<Action> {
        let cursor = match (source, self.change) {
            (
                Some(ActiveSource::Pcm(current)),
                EntryChange::Seek(LocalSeekPosition::PcmFrames(_)) | EntryChange::Output,
            ) => current.current.entry.as_ref().map(|entry| {
                (
                    &entry.id,
                    &current.settings,
                    current.installed_graph_epoch,
                    &current.cancel,
                )
            }),
            (
                Some(ActiveSource::Dsd(current)),
                EntryChange::Seek(LocalSeekPosition::DsdBits(_)),
            ) => Some((
                current.seek_entry(),
                &current.settings,
                current.settings.snapshot.graph_epoch,
                &current.cancel,
            )),
            _ => None,
        };
        let expected = &self.settings.snapshot;
        let matches = cursor.is_some_and(|(entry, source, graph_epoch, cancel)| {
            let actual = &source.snapshot;
            !cancel.load(Ordering::Acquire)
                && entry == &self.entry_id
                && actual.owner_id == expected.owner_id
                && actual.session_id == expected.session_id
                && graph_epoch == expected.graph_epoch
                && match self.change {
                    EntryChange::Seek(_) => actual.device_epoch == expected.device_epoch,
                    EntryChange::Output => {
                        position.is_some()
                            && actual.device_epoch.checked_add(1) == Some(expected.device_epoch)
                    }
                }
                && actual.epochs.next_stream().ok() == Some(expected.epochs)
        });
        self.finish_claim(matches, position)
    }
    fn finish_claim(self, matches: bool, position: Option<u64>) -> Option<Action> {
        let outcome = if matches { CLAIMED } else { STALE };
        let won = self
            .decision
            .compare_exchange(PENDING, outcome, Ordering::AcqRel, Ordering::Acquire)
            .is_ok();
        let _ = self.wake.try_send(());
        if !won || !matches {
            return None;
        }
        Some(match self.change {
            EntryChange::Output => Action::ChangeOutput {
                settings: self.settings,
                position: position.expect("matched output cursor"),
            },
            EntryChange::Seek(LocalSeekPosition::PcmFrames(position)) => Action::Seek {
                settings: self.settings,
                position,
            },
            EntryChange::Seek(LocalSeekPosition::DsdBits(position_bits)) => Action::SeekDsd {
                settings: self.settings,
                position_bits,
            },
        })
    }
}
impl Worker {
    pub(crate) fn control_entry(
        &mut self,
        settings: Settings,
        entry_id: QueueEntryId,
        change: EntryChange,
    ) -> Result<(), EngineError> {
        let decision = Arc::new(AtomicU8::new(PENDING));
        let (wake, notified) = mpsc::sync_channel(1);
        self.send(Action::ControlEntry(EntryControl {
            settings,
            entry_id,
            change,
            decision: decision.clone(),
            wake,
        }))?;
        // Wait for the worker to claim the cursor. Seeking or reopening proceeds independently.
        let _ = notified.recv_timeout(Duration::from_millis(20));
        match decision.compare_exchange(PENDING, WITHDRAWN, Ordering::AcqRel, Ordering::Acquire) {
            Err(CLAIMED) => Ok(()),
            Err(STALE) if matches!(change, EntryChange::Output) => Err(EngineError::new(
                ErrorCode::StaleSession,
                "the current track or its output position changed; try choosing the output again",
            )),
            Err(STALE) => Err(CHANGED),
            _ => Err(match change {
                EntryChange::Output => EngineError::new(
                    ErrorCode::SourceBusy,
                    "Playback is busy. Choose the output again to retry.",
                ),
                EntryChange::Seek(_) => OCCUPIED,
            }),
        }
    }
}

#[cfg(all(test, target_os = "linux"))]
pub(super) fn test_claim(
    source: &ActiveSource,
    mut settings: Settings,
    entry_id: QueueEntryId,
    position: LocalSeekPosition,
) -> Option<Action> {
    settings.snapshot.epochs = settings.snapshot.epochs.next_stream().unwrap();
    let decision = Arc::new(AtomicU8::new(PENDING));
    let (wake, notified) = mpsc::sync_channel(1);
    let seek = EntryControl {
        settings,
        entry_id,
        change: EntryChange::Seek(position),
        decision: decision.clone(),
        wake,
    };
    let action = seek.claim_at(Some(source), None);
    notified.try_recv().unwrap();
    assert_eq!(
        decision.load(Ordering::Acquire),
        if action.is_some() { CLAIMED } else { STALE }
    );
    action
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn expired_output_choice_explains_how_to_retry_and_cannot_move_the_route_later() {
        let (mut worker, pending) = super::super::tests::admission();
        let error = worker
            .control_entry(
                super::super::tests::settings(true),
                QueueEntryId::new("a").unwrap(),
                EntryChange::Output,
            )
            .unwrap_err();
        assert_eq!(error.code, ErrorCode::SourceBusy);
        assert_eq!(
            error.message,
            "Playback is busy. Choose the output again to retry."
        );
        let Action::ControlEntry(late) = pending.try_recv().unwrap().0 else {
            panic!("expected the pending output choice");
        };
        assert!(late.finish_claim(true, Some(25)).is_none());
    }

    #[test]
    fn friendly_entry_seek_timeout_withdraws_before_a_later_stop() {
        let (mut worker, pending) = super::super::tests::admission();
        let settings = super::super::tests::settings(true);
        let result = worker.control_entry(
            settings.clone(),
            QueueEntryId::new("a").unwrap(),
            EntryChange::Seek(LocalSeekPosition::PcmFrames(123)),
        );
        assert_eq!(result.unwrap_err().code, ErrorCode::SourceBusy);
        let stop_id = RequestId::new("stop-after-withdrawal").unwrap();
        worker
            .send(Action::Stop(StopRequest {
                request_id: stop_id.clone(),
                settings,
            }))
            .unwrap();
        let Action::ControlEntry(late) = pending.try_recv().unwrap().0 else {
            panic!("seek must precede Stop")
        };
        // Even if the target still matches, expiry wins before any native reposition.
        assert!(late.finish_claim(true, None).is_none());
        assert!(
            matches!(pending.try_recv(), Ok((Action::Stop(request), _)) if request.request_id == stop_id)
        );
    }
}
