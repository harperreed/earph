// ABOUTME: Describes negotiated PCM at the running backend's open boundary.
// ABOUTME: Correlates historical format receipts without retaining private endpoint or session names.
use super::*;
use crate::{
    control::OutputRoute,
    ids::{Epochs, SessionId},
    profiles::ProfileObjectHash,
    session::{BackendObservation, ObservedStreamFormat},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OpenedBoundary {
    AlsaClientNegotiation,
    AudioQueueClientAndObservedDeviceFormats,
    CoreAudioObservedStreamFormats,
}
impl OpenedBoundary {
    fn backend(self) -> OutputBackend {
        match self {
            Self::AlsaClientNegotiation => OutputBackend::Alsa,
            _ => OutputBackend::CoreAudio,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OpenedNegotiation {
    pub read_boundary: OpenedBoundary,
    pub client_format: ObservedStreamFormat,
    pub device_format: Option<ObservedStreamFormat>,
    pub device_identity_sha256: Option<ProfileObjectHash>,
}
impl OpenedNegotiation {
    pub(crate) fn capture(backend: &BackendObservation) -> Option<Self> {
        let boundary = match backend.measurement_boundary {
            "alsa_client_negotiation" => OpenedBoundary::AlsaClientNegotiation,
            "audio_queue_client_and_observed_device_formats" => {
                OpenedBoundary::AudioQueueClientAndObservedDeviceFormats
            }
            "core_audio_observed_stream_formats" => OpenedBoundary::CoreAudioObservedStreamFormats,
            _ => return None,
        };
        let facts = Self {
            read_boundary: boundary,
            client_format: backend.client_format.clone(),
            device_format: backend.device_format.clone(),
            device_identity_sha256: backend.device_identity_sha256,
        };
        facts.valid(backend.backend).then_some(facts)
    }
    fn valid(&self, backend: OutputBackend) -> bool {
        let valid = |format: &ObservedStreamFormat| {
            format.sample_rate_hz.is_finite()
                && format.sample_rate_hz > 0.0
                && format.channels > 0
                && format.bytes_per_frame > 0
        };
        self.read_boundary.backend() == backend
            && valid(&self.client_format)
            && self.device_format.as_ref().is_none_or(valid)
    }
    pub fn format_digest(&self) -> ProfileObjectHash {
        ProfileObjectHash::digest(
            &serde_json::to_vec(&self.client_format).expect("finite observed format"),
        )
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OpenedOutputObservation {
    pub binding_sha256: ProfileObjectHash,
    pub epochs: Epochs,
    pub device_epoch: u64,
    #[serde(flatten)]
    pub negotiation: OpenedNegotiation,
}
impl OpenedOutputObservation {
    pub fn binding(
        owner: &OwnerId,
        session: &SessionId,
        epochs: Epochs,
        device_epoch: u64,
    ) -> ProfileObjectHash {
        ProfileObjectHash::digest(
            &serde_json::to_vec(&(owner, session, epochs, device_epoch))
                .expect("serializable output binding"),
        )
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OpenedDeviceRecord {
    pub level: DeviceEvidenceLevel,
    pub backend: OutputBackend,
    pub endpoint_sha256: ProfileObjectHash,
    pub route: OutputRoute,
    pub format_sha256: ProfileObjectHash,
    pub environment_sha256: ProfileObjectHash,
    pub observed_at_unix_ms: u64,
    #[serde(flatten)]
    pub observation: OpenedOutputObservation,
}
impl OpenedDeviceRecord {
    pub fn valid(&self) -> bool {
        self.level == DeviceEvidenceLevel::Opened
            && self.observation.negotiation.valid(self.backend)
            && self.format_sha256 == self.observation.negotiation.format_digest()
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OpenedDeviceRead {
    pub freshness: EvidenceFreshness,
    pub reason: EvidenceReason,
    pub record: Option<OpenedDeviceRecord>,
}
impl OpenedDeviceRead {
    pub(crate) fn matches_admission(
        &self,
        action: DeviceEvidenceAction,
        admitted: Option<&OpenedOutputObservation>,
    ) -> bool {
        let saved = self.record.as_ref().map(|record| &record.observation);
        match action {
            DeviceEvidenceAction::RecordOpened { .. } => admitted.is_some() && saved == admitted,
            DeviceEvidenceAction::CompareOpened { .. }
                if self.freshness == EvidenceFreshness::Current =>
            {
                saved
                    .zip(admitted)
                    .is_some_and(|(saved, live)| saved.negotiation == live.negotiation)
            }
            DeviceEvidenceAction::CompareOpened { .. } => true,
            _ => false,
        }
    }
    pub fn matches_query(
        &self,
        action: DeviceEvidenceAction,
        backend: OutputBackend,
        endpoint: &str,
        owner: Option<&OwnerId>,
        session: Option<&SessionId>,
    ) -> bool {
        if owner.is_none() || self.freshness != self.reason.freshness() {
            return false;
        }
        let Some(record) = &self.record else {
            return session.is_none()
                && matches!(action, DeviceEvidenceAction::CompareOpened { .. })
                && self.reason == EvidenceReason::NoRecord;
        };
        if !record.valid()
            || record.backend != backend
            || record.endpoint_sha256 != DeviceEvidenceRecord::endpoint_digest(backend, endpoint)
        {
            return false;
        }
        match action {
            DeviceEvidenceAction::RecordOpened {
                route,
                expected_device_epoch,
            } => {
                self.reason == EvidenceReason::NegotiationMatches
                    && route == record.route
                    && expected_device_epoch == record.observation.device_epoch
                    && owner.zip(session).is_some_and(|(owner, session)| {
                        record.observation.binding_sha256
                            == OpenedOutputObservation::binding(
                                owner,
                                session,
                                record.observation.epochs,
                                expected_device_epoch,
                            )
                    })
            }
            DeviceEvidenceAction::CompareOpened {
                route,
                format_sha256,
            } => {
                session.is_none()
                    && record.route == route
                    && record.format_sha256 == format_sha256
                    && matches!(
                        self.reason,
                        EvidenceReason::NegotiationMatches
                            | EvidenceReason::NegotiationChanged
                            | EvidenceReason::EnvironmentChanged
                            | EvidenceReason::IncompleteObservation
                    )
            }
            _ => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::ObservedSampleRepresentation;

    #[test]
    fn record_completion_must_match_the_native_observation_captured_at_admission() {
        let digest = ProfileObjectHash::digest(b"fixture");
        let admitted = OpenedOutputObservation {
            binding_sha256: digest,
            epochs: Epochs::default(),
            device_epoch: 1,
            negotiation: OpenedNegotiation {
                read_boundary: OpenedBoundary::AlsaClientNegotiation,
                client_format: ObservedStreamFormat {
                    sample_rate_hz: 48000.0,
                    channels: 2,
                    representation: ObservedSampleRepresentation::Signed16,
                    bytes_per_frame: 4,
                    interleaved: true,
                },
                device_format: None,
                device_identity_sha256: None,
            },
        };
        let mut other = admitted.clone();
        other.negotiation.client_format.sample_rate_hz = 44100.0;
        let result = OpenedDeviceRead {
            freshness: EvidenceFreshness::Current,
            reason: EvidenceReason::NegotiationMatches,
            record: Some(OpenedDeviceRecord {
                level: DeviceEvidenceLevel::Opened,
                backend: OutputBackend::Alsa,
                endpoint_sha256: digest,
                route: OutputRoute::System,
                format_sha256: other.negotiation.format_digest(),
                environment_sha256: digest,
                observed_at_unix_ms: 1,
                observation: other,
            }),
        };
        let record = DeviceEvidenceAction::RecordOpened {
            route: OutputRoute::System,
            expected_device_epoch: 1,
        };
        assert!(!result.matches_admission(record, Some(&admitted)));
    }
}
