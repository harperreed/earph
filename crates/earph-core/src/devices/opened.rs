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
    AudioUnitClientAndObservedDeviceFormats,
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
            "audio_unit_client_and_observed_device_formats" => {
                OpenedBoundary::AudioUnitClientAndObservedDeviceFormats
            }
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
#[serde(deny_unknown_fields)]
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
pub struct NativeEvidenceRead<R> {
    pub freshness: EvidenceFreshness,
    pub reason: EvidenceReason,
    pub record: Option<R>,
}
pub type OpenedDeviceRead = NativeEvidenceRead<OpenedDeviceRecord>;
pub type ExercisedDeviceRead = NativeEvidenceRead<ExercisedDeviceRecord>;

impl OpenedDeviceRead {
    pub(crate) fn matches_admission(
        &self,
        action: DeviceEvidenceAction,
        admitted: Option<&OpenedOutputObservation>,
    ) -> bool {
        let saved = self.record.as_ref().map(|r| &r.observation);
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
        !action.exercised()
            && self
                .as_ref()
                .matches_native_query(action, backend, endpoint, owner, session)
    }
}
impl<R> NativeEvidenceRead<R> {
    fn as_ref(&self) -> NativeEvidenceRead<&R> {
        NativeEvidenceRead {
            freshness: self.freshness,
            reason: self.reason,
            record: self.record.as_ref(),
        }
    }
}
impl NativeEvidenceRead<&OpenedDeviceRecord> {
    pub(super) fn matches_native_query(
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
                && matches!(
                    action,
                    DeviceEvidenceAction::CompareOpened { .. }
                        | DeviceEvidenceAction::CompareExercised { .. }
                )
                && self.reason == EvidenceReason::NoRecord;
        };
        let matching = if action.exercised() {
            EvidenceReason::ExerciseMatches
        } else {
            EvidenceReason::NegotiationMatches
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
            }
            | DeviceEvidenceAction::RecordExercised {
                route,
                expected_device_epoch,
            } => {
                self.reason == matching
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
            }
            | DeviceEvidenceAction::CompareExercised {
                route,
                format_sha256,
            } => {
                session.is_none()
                    && record.route == route
                    && record.format_sha256 == format_sha256
                    && (self.reason == matching
                        || matches!(
                            self.reason,
                            EvidenceReason::NegotiationChanged
                                | EvidenceReason::EnvironmentChanged
                                | EvidenceReason::IncompleteObservation
                        ))
            }
            _ => false,
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::ObservedSampleRepresentation;

    fn admitted_output() -> OpenedOutputObservation {
        OpenedOutputObservation {
            binding_sha256: ProfileObjectHash::digest(b"fixture"),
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
        }
    }

    #[test]
    fn reviewed_alsa_capture_requires_a_direct_open_with_a_bound_device() {
        let mut observation = admitted_output();
        observation.negotiation.device_format = Some(observation.negotiation.client_format.clone());
        let key = observation.binding_sha256;
        let mut binding = CaptureBinding {
            method: CaptureMethod::ReviewedDigitalLoopbackV1,
            property: MeasuredProperty::DigitalPcmPayloadEquality,
            capture_point_sha256: key,
            opened: OpenedDeviceRecord {
                level: DeviceEvidenceLevel::Opened,
                backend: OutputBackend::Alsa,
                endpoint_sha256: key,
                route: OutputRoute::DirectHardware,
                format_sha256: observation.negotiation.format_digest(),
                environment_sha256: key,
                observed_at_unix_ms: 1,
                observation,
            },
        };
        assert_eq!(
            binding.format().unwrap_err().code,
            ErrorCode::DeviceUnavailable
        );
        binding
            .opened
            .observation
            .negotiation
            .device_identity_sha256 = Some(key);
        assert_eq!(binding.format().unwrap().sample_rate_hz(), 48_000);
        binding.opened.route = OutputRoute::System;
        assert_eq!(
            binding.format().unwrap_err().code,
            ErrorCode::DeviceUnavailable
        );
    }

    #[test]
    fn record_completion_must_match_the_native_observation_captured_at_admission() {
        let admitted = admitted_output();
        let digest = admitted.binding_sha256;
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

    #[test]
    fn exercise_progress_requires_the_native_healthy_boundary_and_correlated_counts() {
        use crate::diagnostics::{Metric, MetricScope};
        let scope = MetricScope::LastPlaybackObservation;
        let zero = Metric::observed(Some(0), scope);
        let opened = admitted_output();
        let capture = |submitted, consumed, basis, underruns| {
            AlsaExercise::capture(&opened, submitted, consumed, basis, underruns)
        };
        let basis = "alsa_client_estimate";
        for (consumed, method, underruns) in [
            (None, basis, zero),
            (Some(0), basis, zero),
            (Some(11), basis, zero),
            (Some(8), "unobserved", zero),
            (Some(8), basis, Metric::observed(None, scope)),
            (Some(8), basis, Metric::observed(Some(1), scope)),
        ] {
            assert!(capture(10, consumed, method, underruns).is_none());
        }
        let live = capture(10, Some(8), basis, zero).unwrap();
        assert!(live.valid(&opened));
        let mut changed = live;
        changed.consumed_frames -= 1;
        assert!(!changed.valid(&opened));
        let mut other_open = opened.clone();
        other_open.epochs.stream += 1;
        assert!(!live.valid(&other_open));
        let later = capture(12, Some(9), basis, zero).unwrap();
        assert!(later.covers(live));
        assert!(!live.covers(later));
    }

    #[test]
    fn opened_and_exercised_records_require_their_own_wire_shapes() {
        use crate::diagnostics::{Metric, MetricScope};
        let observation = admitted_output();
        let digest = observation.binding_sha256;
        let opened = OpenedDeviceRecord {
            level: DeviceEvidenceLevel::Opened,
            backend: OutputBackend::Alsa,
            endpoint_sha256: digest,
            route: OutputRoute::System,
            format_sha256: observation.negotiation.format_digest(),
            environment_sha256: digest,
            observed_at_unix_ms: 1,
            observation,
        };
        let wire = serde_json::to_value(&opened).unwrap();
        assert_eq!(
            serde_json::from_value::<OpenedDeviceRecord>(wire.clone()).unwrap(),
            opened
        );
        assert!(serde_json::from_value::<ExercisedDeviceRecord>(wire.clone()).is_err());
        let mut malformed = wire;
        malformed["consumed_frames"] = serde_json::json!("unknown");
        assert!(serde_json::from_value::<OpenedDeviceRecord>(malformed.clone()).is_err());
        assert!(serde_json::from_value::<ExercisedDeviceRecord>(malformed).is_err());
        let exercise = AlsaExercise::capture(
            &opened.observation,
            10,
            Some(8),
            "alsa_client_estimate",
            Metric::observed(Some(0), MetricScope::LastPlaybackObservation),
        )
        .unwrap();
        let exercised = ExercisedDeviceRecord {
            level: DeviceEvidenceLevel::Exercised,
            device: opened,
            exercise,
        };
        let current = &exercised.device.observation;
        assert!(exercised.matches_live(current, Some(exercise)));
        let mut reopened = current.clone();
        reopened.binding_sha256 = ProfileObjectHash::digest(b"another native session");
        assert!(!exercised.matches_live(&reopened, Some(exercise)));
        let saved = ExercisedDeviceRead {
            freshness: EvidenceFreshness::Current,
            reason: EvidenceReason::ExerciseMatches,
            record: Some(exercised.clone()),
        };
        let action = DeviceEvidenceAction::RecordExercised {
            route: OutputRoute::System,
            expected_device_epoch: 1,
        };
        assert!(saved.matches_exercise_admission(action, Some(current), Some(exercise)));
        let later = AlsaExercise::capture(
            current,
            12,
            Some(9),
            "alsa_client_estimate",
            Metric::observed(Some(0), MetricScope::LastPlaybackObservation),
        )
        .unwrap();
        assert!(!saved.matches_exercise_admission(action, Some(current), Some(later)));
        let wire = serde_json::to_value(&exercised).unwrap();
        assert_eq!(
            serde_json::from_value::<ExercisedDeviceRecord>(wire.clone()).unwrap(),
            exercised
        );
        assert!(serde_json::from_value::<OpenedDeviceRecord>(wire).is_err());
    }
}
