// ABOUTME: Records the ALSA client's measured progress during a consented local PCM session.
// ABOUTME: Binds the tested interval to its native negotiation without claiming downstream delivery.
use super::*;
use crate::{
    diagnostics::{Metric, MetricScope},
    profiles::ProfileObjectHash,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExerciseMethod {
    AlsaClientEstimate,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AlsaExercise {
    pub method: ExerciseMethod,
    pub submitted_frames: u64,
    pub consumed_frames: u64,
    pub underruns: u64,
    pub observation_sha256: ProfileObjectHash,
}
impl AlsaExercise {
    pub(crate) fn capture(
        opened: &OpenedOutputObservation,
        submitted: u64,
        consumed: Option<u64>,
        basis: &str,
        underruns: Metric<u64>,
    ) -> Option<Self> {
        let consumed = consumed?;
        if opened.negotiation.read_boundary != OpenedBoundary::AlsaClientNegotiation
            || basis != "alsa_client_estimate"
            || consumed == 0
            || consumed > submitted
            || underruns != Metric::observed(Some(0), MetricScope::LastPlaybackObservation)
        {
            return None;
        }
        Some(Self {
            method: ExerciseMethod::AlsaClientEstimate,
            submitted_frames: submitted,
            consumed_frames: consumed,
            underruns: 0,
            observation_sha256: Self::digest(opened, submitted, consumed, 0),
        })
    }
    fn digest(
        opened: &OpenedOutputObservation,
        submitted: u64,
        consumed: u64,
        underruns: u64,
    ) -> ProfileObjectHash {
        ProfileObjectHash::digest(
            &serde_json::to_vec(&(
                opened,
                ExerciseMethod::AlsaClientEstimate,
                submitted,
                consumed,
                underruns,
            ))
            .expect("finite admitted native observation"),
        )
    }
    pub(super) fn valid(self, opened: &OpenedOutputObservation) -> bool {
        opened.negotiation.read_boundary == OpenedBoundary::AlsaClientNegotiation
            && self.consumed_frames > 0
            && self.consumed_frames <= self.submitted_frames
            && self.underruns == 0
            && self.observation_sha256
                == Self::digest(
                    opened,
                    self.submitted_frames,
                    self.consumed_frames,
                    self.underruns,
                )
    }
    pub fn covers(self, prior: Self) -> bool {
        self.submitted_frames >= prior.submitted_frames
            && self.consumed_frames >= prior.consumed_frames
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExercisedDeviceRecord {
    pub level: DeviceEvidenceLevel,
    pub device: OpenedDeviceRecord,
    pub exercise: AlsaExercise,
}
impl ExercisedDeviceRecord {
    pub fn valid(&self) -> bool {
        self.level == DeviceEvidenceLevel::Exercised
            && self.device.backend == OutputBackend::Alsa
            && self.device.valid()
            && self.exercise.valid(&self.device.observation)
    }
    pub fn matches_live(
        &self,
        opened: &OpenedOutputObservation,
        progress: Option<AlsaExercise>,
    ) -> bool {
        self.device.observation == *opened
            && progress.is_some_and(|live| live.covers(self.exercise))
    }
}
impl ExercisedDeviceRead {
    pub(crate) fn matches_exercise_admission(
        &self,
        action: DeviceEvidenceAction,
        opened: Option<&OpenedOutputObservation>,
        progress: Option<AlsaExercise>,
    ) -> bool {
        match action {
            DeviceEvidenceAction::RecordExercised { .. } => self.record.as_ref().is_some_and(|r| {
                Some(&r.device.observation) == opened && Some(r.exercise) == progress
            }),
            DeviceEvidenceAction::CompareExercised { .. } => {
                self.freshness != EvidenceFreshness::Current
                    || self
                        .record
                        .as_ref()
                        .zip(opened)
                        .is_some_and(|(r, current)| r.matches_live(current, progress))
            }
            _ => false,
        }
    }
    pub fn matches_exercise_query(
        &self,
        action: DeviceEvidenceAction,
        backend: OutputBackend,
        endpoint: &str,
        owner: Option<&OwnerId>,
        session: Option<&crate::ids::SessionId>,
    ) -> bool {
        let read = NativeEvidenceRead {
            freshness: self.freshness,
            reason: self.reason,
            record: self.record.as_ref().map(|r| &r.device),
        };
        action.exercised()
            && backend == OutputBackend::Alsa
            && self
                .record
                .as_ref()
                .is_none_or(ExercisedDeviceRecord::valid)
            && read.matches_native_query(action, backend, endpoint, owner, session)
    }
}
