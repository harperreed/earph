// ABOUTME: Claims a seek against the worker's actual cursor after owner persistence.
// ABOUTME: Lets the owner withdraw an unclaimed seek without stopping or waiting on playback.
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
    "the worker could not claim this seek",
);

pub(crate) struct EntrySeek {
    settings: Settings,
    entry_id: QueueEntryId,
    position: LocalSeekPosition,
    decision: Arc<AtomicU8>,
    wake: SyncSender<()>,
}
impl EntrySeek {
    pub(super) fn claim(self, source: Option<&ActiveSource>) -> Option<Action> {
        let cursor = match (source, self.position) {
            (Some(ActiveSource::Pcm(current)), LocalSeekPosition::PcmFrames(_)) => {
                current.current.entry.as_ref().map(|entry| {
                    (
                        &entry.id,
                        &current.settings,
                        current.installed_graph_epoch,
                        &current.cancel,
                    )
                })
            }
            (Some(ActiveSource::Dsd(current)), LocalSeekPosition::DsdBits(_)) => Some((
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
                && actual.device_epoch == expected.device_epoch
                && actual.epochs.next_stream().ok() == Some(expected.epochs)
        });
        self.finish_claim(matches)
    }
    fn finish_claim(self, matches: bool) -> Option<Action> {
        let outcome = if matches { CLAIMED } else { STALE };
        let won = self
            .decision
            .compare_exchange(PENDING, outcome, Ordering::AcqRel, Ordering::Acquire)
            .is_ok();
        let _ = self.wake.try_send(());
        if !won || !matches {
            return None;
        }
        Some(match self.position {
            LocalSeekPosition::PcmFrames(position) => Action::Seek {
                settings: self.settings,
                position,
            },
            LocalSeekPosition::DsdBits(position_bits) => Action::SeekDsd {
                settings: self.settings,
                position_bits,
            },
        })
    }
}
impl Worker {
    pub(crate) fn seek_entry(
        &mut self,
        settings: Settings,
        entry_id: QueueEntryId,
        position: LocalSeekPosition,
    ) -> Result<(), EngineError> {
        let decision = Arc::new(AtomicU8::new(PENDING));
        let (wake, notified) = mpsc::sync_channel(1);
        self.send(Action::SeekEntry(EntrySeek {
            settings,
            entry_id,
            position,
            decision: decision.clone(),
            wake,
        }))?;
        // Only wait for the worker's identity check. Native seek and all I/O proceed independently.
        let _ = notified.recv_timeout(Duration::from_millis(20));
        match decision.compare_exchange(PENDING, WITHDRAWN, Ordering::AcqRel, Ordering::Acquire) {
            Err(CLAIMED) => Ok(()),
            Err(STALE) => Err(CHANGED),
            _ => Err(OCCUPIED),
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
    let seek = EntrySeek {
        settings,
        entry_id,
        position,
        decision: decision.clone(),
        wake,
    };
    let action = seek.claim(Some(source));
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
    fn friendly_entry_seek_timeout_withdraws_before_a_later_stop() {
        let (mut worker, pending) = super::super::tests::admission();
        let settings = super::super::tests::settings(true);
        let result = worker.seek_entry(
            settings.clone(),
            QueueEntryId::new("a").unwrap(),
            LocalSeekPosition::PcmFrames(123),
        );
        assert_eq!(result.unwrap_err().code, ErrorCode::SourceBusy);
        let stop_id = RequestId::new("stop-after-withdrawal").unwrap();
        worker
            .send(Action::Stop(StopRequest {
                request_id: stop_id.clone(),
                settings,
            }))
            .unwrap();
        let Action::SeekEntry(late) = pending.try_recv().unwrap().0 else {
            panic!("seek must precede Stop")
        };
        // Even if the target still matches, expiry wins before any native reposition.
        assert!(late.finish_claim(true).is_none());
        assert!(
            matches!(pending.try_recv(), Ok((Action::Stop(request), _)) if request.request_id == stop_id)
        );
    }
}
