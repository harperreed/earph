// ABOUTME: Retains the source and generations needed to report a worker control failure.
// ABOUTME: Copies admitted ID text inline until a failure needs an owned terminal token.
use super::{local_progress::SampledText, *};

#[derive(Clone)]
pub(super) struct ControlOrigin {
    owner: Option<SampledText<128>>,
    session: Option<SampledText<128>>,
    source: Option<SourceKind>,
    entry: Option<QueueEntryId>,
    pub(super) epochs: Epochs,
    pub(super) graph_epoch: u64,
    device_epoch: u64,
}
impl Settings {
    pub(super) fn control_origin(&self) -> ControlOrigin {
        let state = &self.snapshot;
        ControlOrigin {
            owner: state.owner_id.as_ref().map(|id| id.as_str().into()),
            session: state.session_id.as_ref().map(|id| id.as_str().into()),
            source: state.source,
            entry: state.active_entry_id.clone(),
            epochs: state.epochs,
            graph_epoch: state.graph_epoch,
            device_epoch: state.device_epoch,
        }
    }
}
impl ControlOrigin {
    pub(super) fn token(
        &self,
        observation: Option<&LocalPlaybackObservation>,
    ) -> Result<SourceTerminalToken, EngineError> {
        let entry = observation
            .map(LocalPlaybackObservation::entry_id)
            .or(self.entry.as_ref())
            .ok_or(FAILED)?;
        Ok(SourceTerminalToken {
            owner_id: self
                .owner
                .as_ref()
                .map(|id| OwnerId::new(id.as_str()))
                .transpose()?,
            session_id: SessionId::new(self.session.as_ref().ok_or(FAILED)?.as_str())?,
            origin_epochs: self.epochs,
            graph_epoch: self.graph_epoch,
            device_epoch: self.device_epoch,
            final_entry_id: entry.clone(),
        })
    }
    pub(super) fn matches_dsd(&self, current: &Settings) -> bool {
        let before = &current.snapshot;
        self.source == Some(SourceKind::LocalFile)
            && self.owner.as_ref().map(SampledText::as_str)
                == before.owner_id.as_ref().map(OwnerId::as_str)
            && self.session.as_ref().map(SampledText::as_str)
                == before.session_id.as_ref().map(SessionId::as_str)
            && before.device_epoch == self.device_epoch
            && before.graph_epoch == self.graph_epoch
            && before.epochs.session == self.epochs.session
            && (before.epochs.stream == self.epochs.stream
                || before.epochs.stream.checked_add(1) == Some(self.epochs.stream))
    }
}
