// ABOUTME: Exercises owner device queries through shared command and receipt contracts.
// ABOUTME: Keeps discovery independent from output authority and transport state.
use earph_core::{EngineError, ErrorCode, devices::*};
use earph_core::{control::*, ids::*, session::Session};
use serde_json::json;

fn session() -> Session {
    Session::new_owner(
        ZoneId::new("main").unwrap(),
        OwnerId::new("device-owner").unwrap(),
        ControlLimits::default(),
    )
}
fn query(method: &str) -> CommandEnvelope {
    let mut payload = json!({"method":method,"backend":"alsa"});
    if method == "devices.inspect" {
        payload["endpoint"] = json!("null");
    }
    let bytes = serde_json::to_vec(&json!({"schema_version":1,"request_id":"discovery","zone_id":"main","owner_id":null,"session_id":null,"expected_revision":null,"payload":payload})).unwrap();
    decode_command(&bytes, &ControlLimits::default()).expect("canonical device query must decode")
}
#[test]
fn evidence_result_cannot_match_another_target_or_overstate_freshness() {
    let backend = OutputBackend::Alsa;
    let target = "null";
    let mut read = DeviceEvidenceRead {
        reason: EvidenceReason::AdvertisementMatches,
        freshness: EvidenceFreshness::Current,
        record: None,
    };
    assert!(!read.matches_query(DeviceEvidenceAction::Record, backend, target));
    let digest = DeviceEvidenceRecord::endpoint_digest(backend, target);
    read.record = Some(DeviceEvidenceRecord {
        level: DeviceEvidenceLevel::Advertised,
        backend,
        read_boundary: backend.into(),
        endpoint_sha256: digest,
        environment_sha256: digest,
        observation_sha256: digest,
        observed_at_unix_ms: 1,
    });
    assert!(read.matches_query(DeviceEvidenceAction::Record, backend, target));
    assert!(!read.matches_query(DeviceEvidenceAction::Compare, backend, "different"));
    read.reason = EvidenceReason::EnvironmentChanged;
    assert!(!read.matches_query(DeviceEvidenceAction::Compare, backend, target));
    read.freshness = EvidenceFreshness::Stale;
    assert!(read.matches_query(DeviceEvidenceAction::Compare, backend, target));
    assert!(!read.matches_query(DeviceEvidenceAction::Record, backend, target));
}

#[test]
fn evidence_requires_the_live_owner_and_recording_revision() {
    let mut owner = session();
    owner.enable_device_discovery(OutputBackend::Alsa);
    let initial = owner.snapshot();
    let mut command = query("devices.inspect");
    command.payload = Command::DevicesEvidence {
        backend: OutputBackend::Alsa,
        endpoint: "null".into(),
        action: DeviceEvidenceAction::Record,
    };
    assert_eq!(
        owner.submit(command.clone()).error.unwrap().code,
        ErrorCode::StaleSession
    );
    command.request_id = RequestId::new("missing-revision").unwrap();
    command.owner_id = initial.owner_id.clone();
    assert_eq!(
        owner.submit(command.clone()).error.unwrap().code,
        ErrorCode::StaleRevision
    );
    command.request_id = RequestId::new("old-revision").unwrap();
    command.expected_revision = Some(initial.revision + 1);
    assert_eq!(
        owner.submit(command.clone()).error.unwrap().code,
        ErrorCode::StaleRevision
    );
    command.request_id = RequestId::new("target-session").unwrap();
    command.expected_revision = Some(initial.revision);
    command.session_id = Some(SessionId::new("forbidden").unwrap());
    assert_eq!(
        owner.submit(command).error.unwrap().code,
        ErrorCode::StaleSession
    );
    assert!(owner.device_query_job().is_none());
    assert_eq!(owner.snapshot(), initial);
}

#[test]
fn owner_bound_discovery_cannot_dispatch_after_owner_replacement() {
    for method in ["devices.list", "devices.inspect"] {
        let mut original = session();
        original.enable_device_discovery(OutputBackend::Alsa);
        let mut command = query(method);
        command.owner_id = original.snapshot().owner_id.clone();
        let accepted = original.submit(command.clone());
        assert_eq!(accepted.status, ReceiptStatus::Accepted);
        assert_eq!(original.submit(command.clone()), accepted);
        assert!(original.device_query_job().is_some());

        let mut replacement = Session::new_owner(
            ZoneId::new("main").unwrap(),
            OwnerId::new("replacement-owner").unwrap(),
            ControlLimits::default(),
        );
        replacement.enable_device_discovery(OutputBackend::Alsa);
        let before = replacement.snapshot();
        let rejected = replacement.submit(command.clone());
        assert_eq!(rejected.status, ReceiptStatus::Rejected);
        assert_eq!(rejected.error.unwrap().code, ErrorCode::StaleSession);
        assert!(replacement.device_query_job().is_none());
        assert_eq!(replacement.snapshot(), before);

        command.request_id = RequestId::new("ownerless").unwrap();
        command.owner_id = None;
        assert_eq!(replacement.submit(command).status, ReceiptStatus::Accepted);
    }
}

#[test]
fn embedded_domain_without_helper_support_reports_discovery_unavailable() {
    for method in ["devices.list", "devices.inspect"] {
        let mut session = session();
        let before = session.snapshot();
        let receipt = session.submit(query(method));
        assert_eq!(receipt.status, ReceiptStatus::Rejected);
        assert_eq!(
            receipt.error.unwrap().code,
            earph_core::ErrorCode::CapabilityUnsupported
        );
        assert_eq!(session.snapshot(), before);
    }
}

#[test]
fn discovery_replay_pins_pending_receipts_and_never_changes_playback_state() {
    let mut session = session();
    session.enable_device_discovery(OutputBackend::Alsa);
    let before = session.snapshot();
    let command = query("devices.list");
    let accepted = session.submit(command.clone());
    assert_eq!(accepted.status, ReceiptStatus::Accepted);
    let job = session.device_query_job().unwrap();
    assert_eq!(session.submit(command.clone()), accepted);
    let mut collision = command.clone();
    collision.payload = query("devices.inspect").payload;
    assert_eq!(
        session.submit(collision).error.unwrap().code,
        ErrorCode::AssetInvalid
    );
    let mut busy = command.clone();
    busy.request_id = RequestId::new("busy").unwrap();
    assert_eq!(
        session.submit(busy).error.unwrap().code,
        ErrorCode::SourceBusy
    );
    for index in 0..1030 {
        let mut state = command.clone();
        state.request_id = RequestId::new(format!("state-{index}")).unwrap();
        state.payload = Command::State;
        assert_eq!(session.submit(state).status, ReceiptStatus::Applied);
    }
    assert_eq!(session.submit(command.clone()), accepted);
    let mut stale = job.clone();
    stale.owner_id = OwnerId::new("another-owner").unwrap();
    assert_eq!(
        session
            .fail_device_query(&stale, 1, DEVICE_INVALID)
            .unwrap_err()
            .code,
        ErrorCode::StaleSession
    );
    session
        .complete_device_query(
            &job,
            42,
            DeviceObservation::List {
                devices: vec![],
                complete: true,
                failures: vec![],
            },
        )
        .unwrap();
    let applied = session.submit(command.clone());
    assert_eq!(applied.status, ReceiptStatus::Applied);
    assert_eq!(session.submit(command), applied);
    let wire = serde_json::to_value(applied).unwrap();
    assert_eq!(wire["result"]["kind"], "devices");
    assert_eq!(wire["result"]["value"]["read_boundary"], "alsa_pcm_hints");
    assert_eq!(wire["result"]["value"]["completed_monotonic_ns"], 42);
    assert_eq!(session.snapshot(), before);
    assert!(session.device_query_job().is_none());
}

#[test]
fn result_admission_rejects_unknown_cleanup_and_rotates_bounded_results() {
    let mut session = session();
    session.enable_device_discovery(OutputBackend::Alsa);
    let first = query("devices.list");
    for index in 0..20 {
        let mut command = first.clone();
        command.request_id = RequestId::new(format!("result-{index}")).unwrap();
        assert_eq!(session.submit(command).status, ReceiptStatus::Accepted);
        let job = session.device_query_job().unwrap();
        assert_eq!(
            session
                .complete_device_query(
                    &job,
                    1,
                    DeviceObservation::Failed {
                        error: DEVICE_INVALID.into(),
                        cleanup_confirmed: false
                    }
                )
                .unwrap_err()
                .code,
            ErrorCode::AssetInvalid
        );
        let devices = (0..40)
            .map(|n| {
                DeviceSummary::advertised(
                    OutputBackend::Alsa,
                    format!("pcm-{n:03}"),
                    None,
                    Some("x".repeat(4000)),
                    None,
                )
            })
            .collect();
        session
            .complete_device_query(
                &job,
                2,
                DeviceObservation::List {
                    devices,
                    complete: true,
                    failures: vec![],
                },
            )
            .unwrap();
    }
    let mut oldest = first.clone();
    oldest.request_id = RequestId::new("result-0").unwrap();
    assert_eq!(
        session.submit(oldest).status,
        ReceiptStatus::Accepted,
        "old terminal data exceeded the result budget instead of being evicted"
    );
    let job = session.device_query_job().unwrap();
    session
        .fail_device_query(
            &job,
            3,
            EngineError::new(ErrorCode::OperationCancelled, "discovery stopped"),
        )
        .unwrap();
    let mut latest = first;
    latest.request_id = RequestId::new("result-19").unwrap();
    assert_eq!(session.submit(latest).status, ReceiptStatus::Applied);
}

#[test]
fn malformed_or_oversize_results_cannot_settle_a_query() {
    let mut session = session();
    session.enable_device_discovery(OutputBackend::Alsa);
    let command = query("devices.list");
    session.submit(command.clone());
    let job = session.device_query_job().unwrap();
    let devices = (0..257)
        .map(|index| {
            DeviceSummary::advertised(
                OutputBackend::Alsa,
                format!("pcm-{index:03}"),
                None,
                None,
                None,
            )
        })
        .collect();
    assert_eq!(
        session
            .complete_device_query(
                &job,
                1,
                DeviceObservation::List {
                    devices,
                    complete: true,
                    failures: vec![]
                }
            )
            .unwrap_err()
            .code,
        ErrorCode::ResourceBudgetExceeded
    );
    let huge = DeviceSummary::advertised(
        OutputBackend::Alsa,
        "null".into(),
        None,
        Some("x".repeat(4097)),
        None,
    );
    assert_eq!(
        session
            .complete_device_query(
                &job,
                1,
                DeviceObservation::List {
                    devices: vec![huge],
                    complete: true,
                    failures: vec![]
                }
            )
            .unwrap_err()
            .code,
        ErrorCode::ResourceBudgetExceeded
    );
    let duplicate = DeviceSummary::advertised(OutputBackend::Alsa, "null".into(), None, None, None);
    assert_eq!(
        session
            .complete_device_query(
                &job,
                1,
                DeviceObservation::List {
                    devices: vec![duplicate.clone(), duplicate],
                    complete: true,
                    failures: vec![]
                }
            )
            .unwrap_err()
            .code,
        ErrorCode::AssetInvalid
    );
    assert_eq!(
        session.submit(command.clone()).status,
        ReceiptStatus::Accepted
    );
    session.fail_device_query(&job, 2, DEVICE_BUDGET).unwrap();
    let failed = session.submit(command.clone());
    assert_eq!(failed.status, ReceiptStatus::Failed);
    assert_eq!(session.submit(command), failed);
}

#[test]
fn opened_actions_cannot_replay_an_advertisement_as_negotiation() {
    let backend = OutputBackend::Alsa;
    let endpoint = "selected";
    let key = DeviceEvidenceRecord::endpoint_digest(backend, endpoint);
    let advertised = DeviceEvidenceRead {
        freshness: EvidenceFreshness::Current,
        reason: EvidenceReason::AdvertisementMatches,
        record: Some(DeviceEvidenceRecord {
            level: DeviceEvidenceLevel::Advertised,
            backend,
            read_boundary: backend.into(),
            endpoint_sha256: key,
            environment_sha256: key,
            observation_sha256: key,
            observed_at_unix_ms: 1,
        }),
    };
    for wire in [
        serde_json::json!({"record_opened":{"route":"system","expected_device_epoch":1}}),
        serde_json::json!({"compare_opened":{"route":"system","format_sha256":key}}),
    ] {
        let action: DeviceEvidenceAction = serde_json::from_value(wire.clone()).unwrap();
        assert_eq!(serde_json::to_value(action).unwrap(), wire);
        assert!(!advertised.matches_query(action, backend, endpoint));
    }
}
