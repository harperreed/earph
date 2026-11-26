// ABOUTME: Binds reviewed digital capture results to one native output and declared capture point.
// ABOUTME: Keeps external recordings outside the owner and separates historical results from live observations.
use super::*;
use crate::{
    control::OutputRoute,
    profiles::ProfileObjectHash as Hash,
    session::{ObservedSampleRepresentation, ObservedStreamFormat},
};

pub const MEASUREMENT_FRAMES: u32 = 1031;
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CaptureMethod {
    ReviewedDigitalLoopbackV1,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MeasuredProperty {
    DigitalPcmPayloadEquality,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CaptureBinding {
    pub method: CaptureMethod,
    pub property: MeasuredProperty,
    pub capture_point_sha256: Hash,
    pub opened: OpenedDeviceRecord,
}
impl CaptureBinding {
    pub fn format(&self) -> Result<crate::audio::PcmFormat, EngineError> {
        use crate::audio::{ChannelLayout, PcmFormat, PcmRepresentation};
        let opened = &self.opened;
        let facts = &opened.observation.negotiation;
        if !opened.valid()
            || opened.observed_at_unix_ms == 0
            || opened.route != OutputRoute::DirectHardware
            || !matches!(
                facts.read_boundary,
                OpenedBoundary::CoreAudioObservedStreamFormats
                    | OpenedBoundary::AlsaClientNegotiation
            )
            || facts.device_identity_sha256.is_none()
        {
            return Err(EngineError::new(
                ErrorCode::DeviceUnavailable,
                "measurement requires a verified direct native device identity",
            ));
        }
        let client = &facts.client_format;
        let repr = match client.representation {
            ObservedSampleRepresentation::Signed16 => PcmRepresentation::Signed16,
            ObservedSampleRepresentation::Signed24 => PcmRepresentation::Signed24,
            ObservedSampleRepresentation::Signed32 => PcmRepresentation::Signed32,
            _ => return Err(DEVICE_INVALID),
        };
        let layout = match client.channels {
            1 => ChannelLayout::Mono,
            2 => ChannelLayout::Stereo,
            _ => return Err(DEVICE_INVALID),
        };
        let format = PcmFormat::new(client.sample_rate_hz as u32, layout, repr)?;
        if ObservedStreamFormat::from(format) != *client
            || facts.device_format.as_ref() != Some(client)
        {
            return Err(EngineError::new(
                ErrorCode::FormatUnsupported,
                "capture requires matching observed packed integer client and device formats",
            ));
        }
        Ok(format)
    }
    pub fn digest(&self) -> Hash {
        Hash::digest(&serde_json::to_vec(self).expect("finite capture binding"))
    }
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MeasuredDeviceRecord {
    pub level: DeviceEvidenceLevel,
    pub binding: CaptureBinding,
    pub frames: u32,
    pub reference_sha256: Hash,
    pub capture_sha256: Hash,
    pub capture_revision_sha256: Hash,
    pub review_sha256: Hash,
    pub reviewed_at_unix_ms: u64,
}
impl MeasuredDeviceRecord {
    pub fn review(
        binding: &CaptureBinding,
        reference: Hash,
        capture: Hash,
        capture_revision: Hash,
    ) -> Hash {
        Hash::digest(
            &serde_json::to_vec(&(
                binding,
                MEASUREMENT_FRAMES,
                reference,
                capture,
                capture_revision,
            ))
            .expect("finite verified capture"),
        )
    }
    pub fn comparison_reason(
        &self,
        environment: Option<Hash>,
        live: Option<&OpenedOutputObservation>,
    ) -> EvidenceReason {
        let Some(environment) = environment else {
            return EvidenceReason::IncompleteObservation;
        };
        if self.binding.opened.environment_sha256 != environment {
            return EvidenceReason::EnvironmentChanged;
        }
        let Some(live) = live else {
            return EvidenceReason::IncompleteObservation;
        };
        let saved = &self.binding.opened.observation.negotiation;
        let observed = &live.negotiation;
        if observed == saved {
            EvidenceReason::MeasurementMatches
        } else if observed
            .device_identity_sha256
            .is_some_and(|id| Some(id) != saved.device_identity_sha256)
            || observed.client_format != saved.client_format
            || observed.read_boundary != saved.read_boundary
            || observed
                .device_format
                .as_ref()
                .is_some_and(|f| Some(f) != saved.device_format.as_ref())
        {
            EvidenceReason::NegotiationChanged
        } else {
            EvidenceReason::IncompleteObservation
        }
    }
    pub fn valid(&self) -> bool {
        self.level == DeviceEvidenceLevel::Measured
            && self.binding.format().is_ok()
            && self.reviewed_at_unix_ms >= self.binding.opened.observed_at_unix_ms
            && self.frames == MEASUREMENT_FRAMES
            && self.reference_sha256 == self.capture_sha256
            && self.review_sha256
                == Self::review(
                    &self.binding,
                    self.reference_sha256,
                    self.capture_sha256,
                    self.capture_revision_sha256,
                )
    }
}
pub type MeasuredDeviceRead = NativeEvidenceRead<MeasuredDeviceRecord>;
impl MeasuredDeviceRead {
    pub fn matches_query(
        &self,
        action: DeviceEvidenceAction,
        backend: OutputBackend,
        endpoint: &str,
        owner: Option<&OwnerId>,
        session: Option<&crate::ids::SessionId>,
    ) -> bool {
        let DeviceEvidenceAction::CompareMeasured {
            route,
            review_sha256,
        } = action
        else {
            return false;
        };
        if owner.is_none() || session.is_some() || self.freshness != self.reason.freshness() {
            return false;
        }
        let Some(record) = &self.record else {
            return self.reason == EvidenceReason::NoRecord;
        };
        let opened = &record.binding.opened;
        record.valid()
            && record.review_sha256 == review_sha256
            && opened.backend == backend
            && opened.route == route
            && DeviceEvidenceRecord::endpoint_digest(backend, endpoint) == opened.endpoint_sha256
            && matches!(
                self.reason,
                EvidenceReason::MeasurementMatches
                    | EvidenceReason::EnvironmentChanged
                    | EvidenceReason::NegotiationChanged
                    | EvidenceReason::IncompleteObservation
            )
    }
    pub(crate) fn matches(&self, job: &DeviceQueryJob) -> bool {
        let Some((action, endpoint)) = job.evidence_action.zip(job.query.endpoint.as_deref())
        else {
            return false;
        };
        if !self.matches_query(
            action,
            job.query.backend,
            endpoint,
            Some(&job.owner_id),
            None,
        ) {
            return false;
        }
        match (&self.record, self.reason) {
            (
                Some(record),
                EvidenceReason::MeasurementMatches | EvidenceReason::NegotiationChanged,
            ) => {
                record.comparison_reason(
                    Some(record.binding.opened.environment_sha256),
                    job.opened.as_deref(),
                ) == self.reason
            }
            _ => true,
        }
    }
}
