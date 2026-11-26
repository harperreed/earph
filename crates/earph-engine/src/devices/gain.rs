// ABOUTME: Samples the selected ALSA driver's controls in the existing supervised child.
// ABOUTME: Keeps the open generation, PCM identity and consumption of its receipt inside the owner.
use super::*;
use crate::worker::{Action, Worker};
use earph_alsa::{DriverGainLease, DriverGainNode};
use earph_core::{
    ids::{Epochs, OwnerId, SessionId},
    session::{BackendObservation, SessionSnapshot},
};

pub(crate) struct PcmClaim {
    pub(crate) generation: u64,
    owner: OwnerId,
    session: SessionId,
    endpoint: String,
    opened: Arc<OpenedOutputObservation>,
    pub(crate) reply: SyncSender<Option<DriverGainLease>>,
}
impl PcmClaim {
    pub(crate) fn matches(
        &self,
        state: &SessionSnapshot,
        native_epochs: Epochs,
        backend: &BackendObservation,
    ) -> bool {
        state.owner_id.as_ref() == Some(&self.owner)
            && state.session_id.as_ref() == Some(&self.session)
            && state.device_epoch == self.opened.device_epoch
            && native_epochs == self.opened.epochs
            && state.output.as_ref().is_some_and(|o| {
                o.endpoint == self.endpoint
                    && o.backend == OutputBackend::Alsa
                    && o.route == earph_core::control::OutputRoute::DirectHardware
            })
            && backend.backend == OutputBackend::Alsa
            && backend.device_identity_sha256 == self.opened.negotiation.device_identity_sha256
            && backend.client_format == self.opened.negotiation.client_format
            && backend.device_format == self.opened.negotiation.device_format
    }
}

pub(super) struct PcmRequest {
    lease: Receiver<Option<DriverGainLease>>,
    deadline: Instant,
}
pub(super) const STALE_PCM: EngineError = EngineError::new(
    ErrorCode::StaleSession,
    "selected native PCM changed during device query",
);
const EXPIRED: EngineError = EngineError::new(
    ErrorCode::DeviceUnavailable,
    "native PCM query exceeded its deadline",
);
impl PcmRequest {
    pub(super) fn submit(
        job: &DeviceQueryJob,
        session: &Session,
        worker: &mut Worker,
    ) -> Result<Self, EngineError> {
        Self::for_opening(
            worker,
            job.owner_id.clone(),
            session.snapshot().session_id.ok_or(STALE_PCM)?,
            job.query.endpoint.clone().ok_or(INVALID)?,
            job.opened.clone().ok_or(STALE_PCM)?,
        )
    }
    fn for_opening(
        worker: &mut Worker,
        owner: OwnerId,
        session: SessionId,
        endpoint: String,
        opened: Arc<OpenedOutputObservation>,
    ) -> Result<Self, EngineError> {
        let (reply, lease) = mpsc::sync_channel(1);
        let claim = PcmClaim {
            generation: worker.progress.native_generation.load(Ordering::Acquire),
            owner,
            session,
            endpoint,
            opened,
            reply,
        };
        let deadline = Instant::now() + Duration::from_millis(DEVICE_QUERY_TIMEOUT_MS);
        worker.send(Action::InspectAlsaPcm(claim))?;
        Ok(Self { lease, deadline })
    }
    fn remaining(&self) -> Result<Duration, DeviceQueryError> {
        self.deadline
            .checked_duration_since(Instant::now())
            .filter(|d| !d.is_zero())
            .ok_or_else(|| EXPIRED.into())
    }
    pub(super) fn acquire(&self, work: &Work) -> Result<DriverGainLease, DeviceQueryError> {
        let lease = loop {
            work.check_cancelled()?;
            match self
                .lease
                .recv_timeout(self.remaining()?.min(Duration::from_millis(2)))
            {
                Ok(Some(lease)) => break lease,
                Ok(None) | Err(mpsc::RecvTimeoutError::Disconnected) => {
                    return Err(STALE_PCM.into());
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {}
            }
        };
        if !lease.is_current() {
            return Err(STALE_PCM.into());
        }
        Ok(lease)
    }

    pub(super) fn read_gain(
        &self,
        work: &Work,
        helper: &DeviceDiscoveryHelper,
        lease: DriverGainLease,
    ) -> Result<DeviceRead, DeviceQueryError> {
        let levels = if let Some(node) = lease.node {
            let request = serde_json::to_vec(&GainHelperRequest {
                schema_version: 1,
                gain_pcm: node,
            })
            .map_err(|_| INVALID)?;
            let command = helper.command()?;
            let bytes = supervise_frame(command, &request, &work.cancel, self.remaining()?)?;
            let response: GainReply = serde_json::from_slice(&bytes[4..]).map_err(|_| INVALID)?;
            if response.schema_version != 1 {
                return Err(INVALID.into());
            }
            response.gain
        } else {
            None
        };
        Ok(DeviceRead::Gain(GainCompletion { lease, levels }))
    }
}

/// Samples only the already-open PCM. A busy or retired source leaves manual selection available.
pub(crate) fn live_profile_lease(
    worker: &mut Worker,
    state: &SessionSnapshot,
    opening: Arc<OpenedOutputObservation>,
) -> Option<DriverGainLease> {
    let request = PcmRequest::for_opening(
        worker,
        state.owner_id.clone()?,
        state.session_id.clone()?,
        state.output.as_ref()?.endpoint.clone(),
        opening,
    )
    .ok()?;
    let lease = request
        .lease
        .recv_timeout(Duration::from_millis(20))
        .ok()??;
    lease.is_current().then_some(lease)
}

pub(super) struct GainCompletion {
    lease: DriverGainLease,
    levels: Option<DriverGainLevels>,
}
impl GainCompletion {
    pub(super) fn settle(
        self,
        session: &mut Session,
        job: &DeviceQueryJob,
        now: u64,
    ) -> Result<(), EngineError> {
        if !self.lease.is_current() {
            return Err(STALE_PCM);
        }
        session.complete_driver_gain(job, self.levels, now)
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct GainHelperRequest {
    schema_version: u32,
    gain_pcm: DriverGainNode,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct GainReply {
    schema_version: u32,
    #[serde(deserialize_with = "required_nullable")]
    gain: Option<DriverGainLevels>,
}
fn required_nullable<'de, D: serde::Deserializer<'de>>(
    de: D,
) -> Result<Option<DriverGainLevels>, D::Error> {
    Option::deserialize(de)
}
impl GainHelperRequest {
    pub(super) fn answer(self) -> Result<Vec<u8>, EngineError> {
        if self.schema_version != 1 {
            return Err(INVALID);
        }
        serde_json::to_vec(&GainReply {
            schema_version: 1,
            gain: self.gain_pcm.read_for_parent(),
        })
        .map_err(|_| INVALID)
    }
}
