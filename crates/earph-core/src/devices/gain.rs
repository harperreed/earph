// ABOUTME: Describes the driver's stereo gain and playback switch for one observed native open.
// ABOUTME: Correlates a past read with its exact request without adding a volume authority.
use super::{DeviceEvidenceAction, DeviceEvidenceRecord, OpenedOutputObservation};
use crate::{
    control::OutputBackend,
    ids::{Epochs, OwnerId, SessionId},
    profiles::ProfileObjectHash,
};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DriverGainLevels {
    /// Front left and front right as hundredths of a decibel.
    pub channel_centidb: [i32; 2],
    pub playback_enabled: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DriverGainBoundary {
    AlsaUsbMixer,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DeviceDriverGain {
    pub endpoint_sha256: ProfileObjectHash,
    pub binding_sha256: ProfileObjectHash,
    pub epochs: Epochs,
    pub device_epoch: u64,
    pub read_boundary: DriverGainBoundary,
    pub completed_monotonic_ns: u64,
    #[serde(deserialize_with = "crate::serde_helpers::nullable")]
    pub gain: Option<DriverGainLevels>,
}
impl DeviceDriverGain {
    pub fn matches_query(
        &self,
        action: DeviceEvidenceAction,
        backend: OutputBackend,
        endpoint: &str,
        owner: Option<&OwnerId>,
        session: Option<&SessionId>,
    ) -> bool {
        let (Some(owner), Some(session)) = (owner, session) else {
            return false;
        };
        action
            == (DeviceEvidenceAction::ObserveDriverGain {
                expected_epochs: self.epochs,
                expected_device_epoch: self.device_epoch,
            })
            && backend == OutputBackend::Alsa
            && self.endpoint_sha256 == DeviceEvidenceRecord::endpoint_digest(backend, endpoint)
            && self.binding_sha256
                == OpenedOutputObservation::binding(owner, session, self.epochs, self.device_epoch)
    }
}
