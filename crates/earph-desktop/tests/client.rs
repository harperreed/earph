// ABOUTME: Tests immutable desktop requests through the actual LocalClient and owner.
// ABOUTME: Catches stale-target repair, reply rewriting, and client-owned shutdown.
mod common;
use common::*;
use earph_core::{ErrorCode, control::Command, ids::RequestId};
use earph_desktop::{Lane, Reply, ReplyStatus, Request};

#[test]
fn actual_owner_renderer_query_and_disabled_grant_use_the_shared_request_path() {
    let mut owner = Owner::start();
    let client = owner.client();
    let initial = owner.state();
    let Reply::Receipt(receipt) = client
        .request(&query(Command::RendererGet {}))
        .expect("real renderer query must cross OwnerClient")
    else {
        panic!("receipt");
    };
    assert_eq!(receipt.status, ReplyStatus::Applied);
    let request = Request::mutation(
        RequestId::new(unique()).unwrap(),
        &initial,
        Command::RendererGrantsReplace {
            expected_generation: 0,
            lifetime_ms: 100,
            grants: std::sync::Arc::new(earph_core::renderer::RendererGrantDocument {
                controllers: vec![earph_core::renderer::RendererControllerGrant {
                    playback: None,
                    id: earph_core::ids::RendererControllerId::new("controller-a").unwrap(),
                    peers: vec!["192.168.1.2".parse().unwrap()],
                    rights: vec![earph_core::renderer::RendererRight::Stage],
                }],
            }),
        },
    )
    .unwrap();
    let Reply::Receipt(receipt) = client.request(&request).unwrap() else {
        panic!("receipt");
    };
    assert_eq!(receipt.status, ReplyStatus::Rejected);
    assert_eq!(
        receipt.error.unwrap().code,
        ErrorCode::CapabilityUnsupported
    );
    let revoke = Request::mutation(
        RequestId::new(unique()).unwrap(),
        &initial,
        Command::RendererGrantsRevoke {
            expected_generation: 0,
            controller_id: earph_core::ids::RendererControllerId::new("controller-a").unwrap(),
        },
    )
    .unwrap();
    assert_eq!(revoke.lane(), Lane::Safety);
    assert_eq!(owner.state(), initial);
    owner.stop();
}

#[test]
fn exact_zero_projects_through_the_real_desktop_owner_and_diagnostic_consumers() {
    let mut owner = Owner::start();
    let client = owner.client();
    let output = serde_json::from_value(serde_json::json!({"method":"output.select","output":{
        "backend":if cfg!(target_os="macos") {"core_audio"} else {"alsa"},
        "route":"system","endpoint":"unopened-u2-fixture","device_id":"dac","profile_id":"profile",
        "period_frames":64,"buffer_frames":256,"volume_mode":"software","fidelity":"compatible_conversion"
    }})).unwrap();
    for payload in [output, Command::VolumeSilence] {
        let request =
            Request::mutation(RequestId::new(unique()).unwrap(), &owner.state(), payload).unwrap();
        let Reply::Receipt(receipt) = client.request(&request).unwrap() else {
            panic!("receipt")
        };
        assert_eq!(receipt.status, ReplyStatus::Applied);
    }
    assert!(owner.state().software_gain_zero);
    assert_eq!(owner.state().software_gain_db, -40.0);
    assert!(owner.state().muted);
    let Reply::Receipt(receipt) = client.request(&query(Command::SignalPathGet {})).unwrap() else {
        panic!("receipt")
    };
    let Some(earph_desktop::ResultView::SignalPath(path)) = receipt.result else {
        panic!("signal path")
    };
    assert!(path.report.requested.software_gain_zero);
    assert_eq!(path.report.requested.software_gain_db, -40.0);
    let request = Request::mutation(
        RequestId::new(unique()).unwrap(),
        &owner.state(),
        Command::VolumeSet {
            millidecibels: -40000,
            ramp_frames: 0,
        },
    )
    .unwrap();
    let Reply::Receipt(receipt) = client.request(&request).unwrap() else {
        panic!("receipt")
    };
    assert_eq!(receipt.status, ReplyStatus::Applied);
    assert!(!owner.state().software_gain_zero);
    assert!(owner.state().muted);
    owner.stop();
}

fn discovery_receipts(
    request: &Request,
    observation: earph_core::devices::DeviceObservation,
) -> (Vec<u8>, Vec<u8>) {
    use earph_core::{
        control::{ControlLimits, OutputBackend, ReceiptStatus},
        ids::{OwnerId, ZoneId},
        session::Session,
    };
    let mut owner = Session::new_owner(
        ZoneId::new("main").unwrap(),
        OwnerId::new("controlled-owner").unwrap(),
        ControlLimits::default(),
    );
    owner.enable_device_discovery(OutputBackend::Alsa);
    let accepted = owner.submit(request.envelope().clone());
    assert_eq!(accepted.status, ReceiptStatus::Accepted);
    owner
        .complete_device_query(&owner.device_query_job().unwrap(), u64::MAX, observation)
        .unwrap();
    let receipt = owner.submit(request.envelope().clone());
    assert_eq!(owner.submit(request.envelope().clone()), receipt);
    (
        serde_json::to_vec(&serde_json::json!({"receipt":accepted})).unwrap(),
        serde_json::to_vec(&serde_json::json!({"receipt":receipt})).unwrap(),
    )
}

// This controlled peer tests wire corruption, rather than native or filesystem behavior.
fn request_with_reply(
    request: &Request,
    bytes: Vec<u8>,
) -> Result<Reply, earph_desktop::DeliveryFailure> {
    use std::{
        fs,
        io::{Read, Write},
        os::unix::{fs::PermissionsExt, net::UnixListener},
        path::PathBuf,
        thread,
        time::{Duration, Instant},
    };
    let runtime = PathBuf::from("/tmp").join(unique());
    fs::create_dir(&runtime).unwrap();
    fs::set_permissions(&runtime, fs::Permissions::from_mode(0o700)).unwrap();
    let listener = UnixListener::bind(runtime.join("o-reply.sock")).unwrap();
    listener.set_nonblocking(true).unwrap();
    fs::set_permissions(
        runtime.join("o-reply.sock"),
        fs::Permissions::from_mode(0o600),
    )
    .unwrap();
    fs::write(
        runtime.join("endpoint.json"),
        br#"{"schema_version":1,"socket":"o-reply.sock"}"#,
    )
    .unwrap();
    fs::set_permissions(
        runtime.join("endpoint.json"),
        fs::Permissions::from_mode(0o600),
    )
    .unwrap();
    let exact = request.bytes().to_vec();
    let peer = thread::spawn(move || {
        let deadline = Instant::now() + Duration::from_secs(3);
        let mut stream = loop {
            match listener.accept() {
                Ok((stream, _)) => break stream,
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    assert!(
                        Instant::now() < deadline,
                        "controlled receipt peer received no request"
                    );
                    thread::sleep(Duration::from_millis(1));
                }
                Err(error) => panic!("controlled receipt peer: {error}"),
            }
        };
        stream
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        stream
            .set_write_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        let mut header = [0; 4];
        stream.read_exact(&mut header).unwrap();
        assert_eq!(u32::from_be_bytes(header) as usize, exact.len());
        let mut received = vec![0; exact.len()];
        stream.read_exact(&mut received).unwrap();
        assert_eq!(received, exact);
        stream
            .write_all(&(bytes.len() as u32).to_be_bytes())
            .unwrap();
        stream.write_all(&bytes).unwrap();
    });
    let result = earph_desktop::OwnerClient::attach(runtime.to_str().unwrap().into())
        .unwrap()
        .request(request);
    peer.join().unwrap();
    result
}

fn pending_diagnostic_export() -> (
    earph_core::session::Session,
    Request,
    Vec<u8>,
    earph_desktop::StateView,
) {
    use earph_core::{control::*, ids::*, session::Session};
    let mut owner = Session::new_owner(
        ZoneId::new("main").unwrap(),
        OwnerId::new("controlled-owner").unwrap(),
        ControlLimits::default(),
    );
    let initial = owner.submit(CommandEnvelope {
        schema_version: 1,
        request_id: RequestId::new("state").unwrap(),
        zone_id: ZoneId::new("main").unwrap(),
        owner_id: None,
        session_id: None,
        expected_revision: None,
        payload: Command::State,
    });
    let Reply::Receipt(initial) = earph_desktop::decode_reply(
        serde_json::to_vec(&serde_json::json!({"receipt":initial})).unwrap(),
    )
    .unwrap() else {
        panic!("Core state")
    };
    let state = initial.state().unwrap().clone();
    let preview = Request::diagnostic_query(
        RequestId::new("preview").unwrap(),
        &state,
        Command::DiagnosticsPreview {
            playback_test: None,
        },
    )
    .unwrap();
    let Some(QueryResult::DiagnosticPreview(preview)) =
        owner.submit(preview.envelope().clone()).result
    else {
        panic!("Core preview")
    };
    let request = Request::diagnostic_artifact(
        RequestId::new("artifact").unwrap(),
        &state,
        Command::DiagnosticsExport {
            directory: "/owned/evidence".into(),
            expected_sha256: preview.report.sha256,
        },
    )
    .unwrap();
    let receipt = owner.submit(request.envelope().clone());
    assert_eq!(receipt.status, ReceiptStatus::Accepted);
    let bytes = serde_json::to_vec(&serde_json::json!({"receipt":receipt})).unwrap();
    (owner, request, bytes, state)
}

#[test]
fn diagnostic_artifact_replies_match_the_exact_owner_operation_destination_and_digest() {
    use earph_desktop::DeliveryFailure;
    use serde_json::{Value, json};
    let (_, request, bytes, _) = pending_diagnostic_export();
    assert_eq!(
        request_with_reply(&request, bytes.clone()).unwrap().bytes(),
        bytes
    );
    let original: Value = serde_json::from_slice(&bytes).unwrap();
    for (field, replacement) in [
        ("directory", json!("/owned/another-destination")),
        ("expected_sha256", json!("b".repeat(64))),
        ("operation", json!("inspect")),
        ("binding", {
            let mut b = original["receipt"]["result"]["value"]["binding"].clone();
            b["owner_id"] = json!("other-owner");
            b
        }),
    ] {
        let mut corrupt = original.clone();
        corrupt["receipt"]["result"]["value"][field] = replacement;
        if field == "operation" {
            corrupt["receipt"]["result"]["value"]["effect"] = json!("unchanged");
        }
        let raw = serde_json::to_vec(&corrupt).unwrap();
        earph_desktop::decode_reply(raw.clone()).expect("independently valid artifact shape");
        let Err(DeliveryFailure::Protocol(error)) = request_with_reply(&request, raw.clone())
        else {
            panic!("mismatched artifact {field} admitted")
        };
        assert_eq!(&*error.bytes, raw);
    }
    let Command::DiagnosticsExport {
        directory,
        expected_sha256,
    } = &request.envelope().payload
    else {
        unreachable!()
    };
    let unbound = Request::query(
        request.envelope().request_id.clone(),
        request.envelope().zone_id.clone(),
        Command::DiagnosticsInspect {
            directory: directory.clone(),
            expected_sha256: *expected_sha256,
        },
    )
    .unwrap();
    let mut inspection = original.clone();
    inspection["receipt"]["result"]["value"]["operation"] = json!("inspect");
    inspection["receipt"]["result"]["value"]["effect"] = json!("unchanged");
    let raw = serde_json::to_vec(&inspection).unwrap();
    earph_desktop::decode_reply(raw.clone()).expect("valid inspection shape");
    assert!(
        matches!(
            request_with_reply(&unbound, raw),
            Err(DeliveryFailure::Protocol(_))
        ),
        "an unbound request cannot accept an owner-scoped artifact result"
    );
    let mut missing = original;
    missing["receipt"]["result"] = Value::Null;
    assert!(matches!(
        request_with_reply(&request, serde_json::to_vec(&missing).unwrap()),
        Err(DeliveryFailure::Protocol(_))
    ));
}

#[test]
fn diagnostic_cancel_replies_match_the_target_and_keep_real_admission_refusals() {
    use earph_core::control::{QueryResult, ReceiptStatus};
    use earph_desktop::DeliveryFailure;
    use serde_json::json;
    let (mut owner, request, _, state) = pending_diagnostic_export();
    let busy = Request::diagnostic_artifact(
        RequestId::new("busy").unwrap(),
        &state,
        request.envelope().payload.clone(),
    )
    .unwrap();
    let refused = owner.submit(busy.envelope().clone());
    assert_eq!(refused.status, ReceiptStatus::Rejected);
    assert!(refused.result.is_none());
    request_with_reply(
        &busy,
        serde_json::to_vec(&json!({"receipt":refused})).unwrap(),
    )
    .expect("actual admission refusal");
    let request = Request::diagnostic_artifact(
        RequestId::new("cancel").unwrap(),
        &state,
        Command::DiagnosticsCancel {
            request_id: RequestId::new("artifact").unwrap(),
        },
    )
    .unwrap();
    let receipt = owner.submit(request.envelope().clone());
    assert!(matches!(
        receipt.result,
        Some(QueryResult::DiagnosticCancel(_))
    ));
    let mut value = json!({"receipt":receipt});
    request_with_reply(&request, serde_json::to_vec(&value).unwrap())
        .expect("actual scoped cancellation");
    value["receipt"]["result"]["value"]["request_id"] = json!("another-operation");
    let raw = serde_json::to_vec(&value).unwrap();
    earph_desktop::decode_reply(raw.clone()).expect("valid cancellation shape");
    let Err(DeliveryFailure::Protocol(error)) = request_with_reply(&request, raw.clone()) else {
        panic!("wrong cancellation target admitted")
    };
    assert_eq!(&*error.bytes, raw);
}

#[test]
fn discovery_queries_require_the_matching_typed_terminal_result() {
    use earph_core::{control::OutputBackend, devices::DeviceObservation};
    use earph_desktop::DeliveryFailure;
    use serde_json::{Value, json};
    for (payload, observation) in [
        (
            Command::DevicesList {
                backend: OutputBackend::Alsa,
            },
            DeviceObservation::List {
                devices: vec![],
                complete: true,
                failures: vec![],
            },
        ),
        (
            Command::DevicesInspect {
                backend: OutputBackend::Alsa,
                endpoint: "null".into(),
            },
            DeviceObservation::Inspection {
                endpoint: "null".into(),
                advertisement: None,
                current_properties: None,
                complete: true,
                failures: vec![],
            },
        ),
    ] {
        let request = query(payload);
        let (accepted, bytes) = discovery_receipts(&request, observation);
        let Reply::Receipt(pending) = request_with_reply(&request, accepted.clone()).unwrap()
        else {
            panic!("accepted receipt");
        };
        assert_eq!(pending.status, ReplyStatus::Accepted);
        assert!(pending.result.is_none());
        assert_eq!(
            request_with_reply(&request, bytes.clone())
                .expect("actual discovery result must match")
                .bytes(),
            bytes
        );
        let original: Value = serde_json::from_slice(&bytes).unwrap();
        let is_inspection = matches!(request.envelope().payload, Command::DevicesInspect { .. });
        for (pointer, replacement) in [
            ("/receipt/result/value/backend", json!("core_audio")),
            (
                "/receipt/result/value/observation",
                if is_inspection {
                    json!({"kind":"list","devices":[],"complete":true,"failures":[]})
                } else {
                    json!({"kind":"inspection","endpoint":"null","advertisement":null,"current_properties":null,"complete":true,"failures":[]})
                },
            ),
            (
                "/receipt/result",
                json!({"kind":"queue","value":{"entries":[],"selected":null,"offset":0,"total":0}}),
            ),
            ("/receipt/result", Value::Null),
            ("/receipt/status", json!("accepted")),
            ("/receipt/status", json!("failed")),
            ("/receipt/request_id", json!("wrong-request")),
            ("/receipt/zone_id", json!("wrong-zone")),
            ("/receipt/session_id", json!("wrong-session")),
        ] {
            let mut corrupt = original.clone();
            *corrupt.pointer_mut(pointer).unwrap() = replacement;
            let raw = serde_json::to_vec(&corrupt).unwrap();
            let Err(DeliveryFailure::Protocol(error)) = request_with_reply(&request, raw.clone())
            else {
                panic!("wrong result admitted: {pointer}");
            };
            assert_eq!(&*error.bytes, raw);
        }
        if is_inspection {
            let mut corrupt = original;
            corrupt["receipt"]["result"]["value"]["observation"]["endpoint"] = json!("other");
            let raw = serde_json::to_vec(&corrupt).unwrap();
            let Err(DeliveryFailure::Protocol(error)) = request_with_reply(&request, raw.clone())
            else {
                panic!("inspection endpoint changed");
            };
            assert_eq!(&*error.bytes, raw);
        }
    }
}

#[test]
fn discovery_failure_receipts_keep_typed_errors_and_validate_the_requested_backend() {
    use earph_core::{
        control::OutputBackend,
        devices::{DeviceObservation, DeviceQueryError},
    };
    for payload in [
        Command::DevicesList {
            backend: OutputBackend::Alsa,
        },
        Command::DevicesInspect {
            backend: OutputBackend::Alsa,
            endpoint: "null".into(),
        },
    ] {
        let request = query(payload);
        for code in [ErrorCode::DeviceUnavailable, ErrorCode::OperationCancelled] {
            let (_, bytes) = discovery_receipts(
                &request,
                DeviceObservation::Failed {
                    error: DeviceQueryError {
                        code,
                        message: "controlled native failure".into(),
                        native_status: None,
                        native_object_id: None,
                    },
                    cleanup_confirmed: true,
                },
            );
            let Reply::Receipt(receipt) = request_with_reply(&request, bytes.clone()).unwrap()
            else {
                panic!("terminal failure");
            };
            assert_eq!(
                receipt.status,
                if code == ErrorCode::OperationCancelled {
                    ReplyStatus::Cancelled
                } else {
                    ReplyStatus::Failed
                }
            );
            assert_eq!(receipt.error.unwrap().code, code);
            assert!(matches!(
                receipt.result,
                Some(earph_desktop::ResultView::Devices(_))
            ));
            let original: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
            for (pointer, replacement) in [
                (
                    "/receipt/result/value/backend",
                    serde_json::json!("core_audio"),
                ),
                (
                    "/receipt/result",
                    serde_json::json!({"kind":"queue","value":{"entries":[],"selected":null,"offset":0,"total":0}}),
                ),
            ] {
                let mut corrupt = original.clone();
                *corrupt.pointer_mut(pointer).unwrap() = replacement;
                let raw = serde_json::to_vec(&corrupt).unwrap();
                let Err(earph_desktop::DeliveryFailure::Protocol(error)) =
                    request_with_reply(&request, raw.clone())
                else {
                    panic!("wrong failure result admitted: {pointer}");
                };
                assert_eq!(&*error.bytes, raw);
            }
        }
    }
}

#[test]
fn embedded_owner_advertises_empty_discovery_and_retains_capability_rejection() {
    use earph_core::control::OutputBackend;
    let owner = Owner::start();
    let client = owner.client();
    let before = owner.state();
    let Reply::Receipt(caps) = client.request(&query(Command::Capabilities)).unwrap() else {
        panic!("caps");
    };
    let Some(earph_desktop::ResultView::Capabilities(caps)) = caps.result else {
        panic!("typed caps");
    };
    assert!(caps.devices.backends.is_empty());
    for command in [
        Command::DevicesList {
            backend: OutputBackend::Alsa,
        },
        Command::DevicesInspect {
            backend: OutputBackend::Alsa,
            endpoint: "null".into(),
        },
    ] {
        let request = query(command);
        let reply = client.request(&request).unwrap();
        assert_eq!(reply.bytes(), client.request(&request).unwrap().bytes());
        let Reply::Receipt(receipt) = reply else {
            panic!("rejected receipt");
        };
        assert_eq!(receipt.status, ReplyStatus::Rejected);
        assert_eq!(
            receipt.error.unwrap().code,
            ErrorCode::CapabilityUnsupported
        );
        assert!(receipt.result.is_none());
    }
    assert_eq!(owner.state().revision, before.revision);
    assert_eq!(owner.state().epochs, before.epochs);
    assert!(owner.state().muted && !owner.state().output_consented);
}

#[test]
fn device_queries_capture_owner_without_transport_or_revision_fences() {
    use earph_core::control::OutputBackend;
    use earph_desktop::RequestError;
    let owner = Owner::start();
    let mut state = owner.state();
    state.session_id = Some(earph_core::ids::SessionId::new("active-session").unwrap());
    state.revision = 97;
    for payload in [
        Command::DevicesList {
            backend: OutputBackend::Alsa,
        },
        Command::DevicesInspect {
            backend: OutputBackend::Alsa,
            endpoint: "null".into(),
        },
    ] {
        let request =
            Request::device_query(RequestId::new(unique()).unwrap(), &state, payload).unwrap();
        assert_eq!(request.envelope().owner_id, state.owner_id);
        assert_eq!(request.envelope().zone_id, state.zone_id);
        assert!(request.envelope().session_id.is_none());
        assert!(request.envelope().expected_revision.is_none());
        assert_eq!(request.lane(), Lane::Ordinary);
        let decoded: earph_core::control::CommandEnvelope =
            serde_json::from_slice(request.bytes()).unwrap();
        assert_eq!(&decoded, request.envelope());
    }
    for payload in [Command::State, Command::Stop] {
        assert_eq!(
            Request::device_query(RequestId::new(unique()).unwrap(), &state, payload).unwrap_err(),
            RequestError::NotDeviceQuery
        );
    }
    state.owner_id = None;
    assert_eq!(
        Request::device_query(
            RequestId::new(unique()).unwrap(),
            &state,
            Command::DevicesList {
                backend: OutputBackend::Alsa
            }
        )
        .unwrap_err(),
        RequestError::MissingOwner
    );
}

#[test]
fn device_query_bytes_remain_bound_across_actual_owner_restart() {
    use earph_core::control::OutputBackend;
    let mut original = Owner::start();
    let state = original.state();
    let request = Request::device_query(
        RequestId::new(unique()).unwrap(),
        &state,
        Command::DevicesList {
            backend: OutputBackend::Alsa,
        },
    )
    .unwrap();
    let bytes = request.bytes().to_vec();
    let runtime = original.runtime.clone();
    original.stop();
    let replacement = Owner::at(runtime);
    let before = replacement.state();
    assert_ne!(before.owner_id, state.owner_id);
    let Reply::Receipt(receipt) = replacement.client().request(&request).unwrap() else {
        panic!("actual replacement receipt");
    };
    assert_eq!(receipt.status, ReplyStatus::Rejected);
    assert_eq!(receipt.error.unwrap().code, ErrorCode::StaleSession);
    assert_eq!(request.bytes(), bytes);
    assert_eq!(replacement.state().revision, before.revision);
    assert!(replacement.state().output.is_none());
}

#[test]
fn request_builders_capture_targets_and_replay_the_identical_owner_envelope() {
    let owner = Owner::start();
    let client = owner.client();
    let state = owner.state();
    let request = Request::mutation(
        RequestId::new("append-exact").unwrap(),
        &state,
        Command::QueueAppend {
            path: "owned-雪.wav".into(),
        },
    )
    .unwrap();
    assert_eq!(request.lane(), Lane::Ordinary);
    let envelope: serde_json::Value = serde_json::from_slice(request.bytes()).unwrap();
    assert_eq!(
        envelope["owner_id"],
        state.owner_id.as_ref().unwrap().as_str()
    );
    assert_eq!(envelope["expected_revision"], 0);
    assert_eq!(envelope["session_id"], serde_json::Value::Null);
    let reply = client.request(&request).unwrap();
    assert_eq!(
        reply.bytes(),
        earph_engine::request(&owner.runtime, request.bytes()).unwrap()
    );
    assert_eq!(reply.bytes(), client.request(&request).unwrap().bytes());
    let stale = Request::mutation(
        RequestId::new("append-stale").unwrap(),
        &state,
        Command::QueueAppend {
            path: "other.wav".into(),
        },
    )
    .unwrap();
    let Reply::Receipt(receipt) = client.request(&stale).unwrap() else {
        panic!("receipt")
    };
    assert_eq!(receipt.status, ReplyStatus::Rejected);
    assert_eq!(receipt.error.unwrap().code, ErrorCode::StaleRevision);
    assert_eq!(stale.envelope().expected_revision, Some(0));
}

#[test]
fn start_requests_capture_a_new_session_without_repairing_stale_context() {
    use earph_core::{
        control::SourceKind,
        ids::{DeviceId, SessionId},
    };
    use earph_desktop::RequestError;
    let owner = Owner::start();
    let client = owner.client();
    let state = owner.state();
    assert!(state.session_id.is_none());
    let session = SessionId::new(unique()).unwrap();
    let start = Request::start(
        RequestId::new(unique()).unwrap(),
        &state,
        session.clone(),
        Command::Start {
            source: SourceKind::LocalFile,
            device_id: DeviceId::new("owned-output").unwrap(),
            takeover: false,
            seekable: true,
        },
    )
    .unwrap();
    assert_eq!(start.envelope().session_id.as_ref(), Some(&session));
    assert_eq!(start.envelope().owner_id, state.owner_id);
    assert_eq!(start.envelope().zone_id, state.zone_id);
    assert_eq!(start.envelope().expected_revision, Some(state.revision));
    assert_eq!(start.lane(), Lane::Ordinary);
    assert!(state.session_id.is_none());
    let exact = start.bytes().to_vec();
    let append = Request::mutation(
        RequestId::new(unique()).unwrap(),
        &state,
        Command::QueueAppend {
            path: "owned-not-opened.wav".into(),
        },
    )
    .unwrap();
    client.request(&append).unwrap();
    let Reply::Receipt(refused) = client.request(&start).unwrap() else {
        panic!("actual stale Start receipt");
    };
    assert_eq!(refused.status, ReplyStatus::Rejected);
    assert_eq!(refused.error.unwrap().code, ErrorCode::StaleRevision);
    assert_eq!(start.bytes(), exact);
    assert!(owner.state().session_id.is_none());
    assert_eq!(
        Request::start(
            RequestId::new(unique()).unwrap(),
            &state,
            session.clone(),
            Command::Stop
        )
        .unwrap_err(),
        RequestError::NotStart
    );
    let mut no_owner = state;
    no_owner.owner_id = None;
    assert_eq!(
        Request::start(
            RequestId::new(unique()).unwrap(),
            &no_owner,
            session,
            Command::Start {
                source: SourceKind::LocalFile,
                device_id: DeviceId::new("owned-output").unwrap(),
                takeover: false,
                seekable: true
            }
        )
        .unwrap_err(),
        RequestError::MissingOwner
    );
}

#[test]
fn only_shared_safety_commands_use_the_independent_lane() {
    let owner = Owner::start();
    let state = owner.state();
    for (payload, expected) in [
        (Command::Stop, Lane::Safety),
        (Command::Mute { muted: true }, Lane::Safety),
        (Command::VolumeSilence, Lane::Safety),
        (Command::VolumeFactoryDefaults, Lane::Safety),
        (Command::Mute { muted: false }, Lane::Ordinary),
        (
            Command::VolumeSet {
                millidecibels: -40000,
                ramp_frames: 0,
            },
            Lane::Ordinary,
        ),
    ] {
        assert_eq!(
            Request::mutation(RequestId::new(unique()).unwrap(), &state, payload)
                .unwrap()
                .lane(),
            expected
        );
    }
    assert!(Request::mutation(RequestId::new(unique()).unwrap(), &state, Command::State).is_err());
    assert!(
        Request::query(
            RequestId::new(unique()).unwrap(),
            state.zone_id.clone(),
            Command::Stop
        )
        .is_err()
    );
}

#[test]
fn dropping_an_attached_adapter_never_changes_owner_or_safety_state() {
    let owner = Owner::start();
    let before = owner.state();
    let client = owner.client();
    client.request(&query(Command::Capabilities)).unwrap();
    drop(client);
    let after = owner.state();
    assert_eq!(after.owner_id, before.owner_id);
    assert_eq!(after.revision, before.revision);
    assert!(after.muted);
    assert!(!after.shutdown_requested);
    assert_eq!(after.output, None);
    assert!(!after.output_consented);
}

fn terminal(client: &earph_desktop::OwnerClient, request: &Request) -> earph_desktop::ReceiptView {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(8);
    loop {
        let Reply::Receipt(receipt) = client.request(request).unwrap() else {
            panic!("actual owner receipt");
        };
        if receipt.status != ReplyStatus::Accepted {
            return receipt;
        }
        assert!(std::time::Instant::now() < deadline);
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
}

#[test]
fn actual_profile_queries_project_records_pages_resolution_and_graph_state() {
    use earph_desktop::{ProfileResolutionView, ProfileSelectionReasonView, ResultView};
    let owner = Owner::start();
    let client = owner.client();
    let request = Request::mutation(
        RequestId::new(unique()).unwrap(),
        &owner.state(),
        profile_payload(),
    )
    .unwrap();
    let saved = terminal(&client, &request);
    let Some(ResultView::ProfileSaved(record)) = saved.result else {
        panic!("typed saved intent");
    };
    let profile_id = record.profile.id.clone();
    let Reply::Receipt(page) = client
        .request(&query(Command::ProfilesList {
            offset: 0,
            limit: 16,
        }))
        .unwrap()
    else {
        panic!("profile page");
    };
    let Some(ResultView::Profiles(page)) = page.result else {
        panic!("typed page");
    };
    assert_eq!(page.entries[0].profile_sha256, record.profile_sha256);
    assert!(page.next_offset.is_none());
    assert!(
        page.operation.stage.is_none()
            && page.operation.request_id.is_none()
            && page.operation.deadline_monotonic_ns.is_none()
    );
    let Reply::Receipt(get) = client
        .request(&query(Command::ProfilesGet {
            id: profile_id.clone(),
        }))
        .unwrap()
    else {
        panic!("profile get");
    };
    let Some(ResultView::Profile(retrieved)) = get.result else {
        panic!("typed profile");
    };
    assert_eq!(record, retrieved);
    let output = &record.profile.output;
    let Reply::Receipt(resolution) = client
        .request(&query(Command::ProfilesResolve {
            manual_profile_id: Some(profile_id.clone()),
            output: earph_core::profiles::ProfileOutputSelector {
                backend: output.backend,
                route: output.route,
                device_id: output.device_id.clone(),
                manual_setup: output.manual_setup.clone(),
                exact_pcm_target: None,
            },
        }))
        .unwrap()
    else {
        panic!("resolution");
    };
    assert!(
        matches!(resolution.result, Some(ResultView::ProfileResolution(ProfileResolutionView::Selected { profile, reason: ProfileSelectionReasonView::Manual })) if profile.id == profile_id)
    );
    let Reply::Receipt(inspection) = client.request(&query(Command::GraphInspect {})).unwrap()
    else {
        panic!("graph inspection");
    };
    let Some(ResultView::GraphInspection(inspection)) = inspection.result else {
        panic!("typed graph inspection");
    };
    assert!(
        inspection.active.is_none()
            && inspection.configured.is_none()
            && inspection.prepared.is_none()
    );
    assert!(owner.state().configured_profile.is_none());
    assert!(owner.state().muted && owner.state().output.is_none());
}

#[test]
fn actual_fir_import_projects_the_owner_computed_reference_without_starting_audio() {
    let owner = Owner::start();
    let client = owner.client();
    let mut wave = Vec::new();
    wave.extend(b"RIFF");
    wave.extend(60_u32.to_le_bytes());
    wave.extend(b"WAVEfmt ");
    wave.extend(16_u32.to_le_bytes());
    wave.extend(3_u16.to_le_bytes());
    wave.extend(1_u16.to_le_bytes());
    wave.extend(48000_u32.to_le_bytes());
    wave.extend(384000_u32.to_le_bytes());
    wave.extend(8_u16.to_le_bytes());
    wave.extend(64_u16.to_le_bytes());
    wave.extend(b"data");
    wave.extend(24_u32.to_le_bytes());
    for value in [0.5_f64, -0.25, 0.0] {
        wave.extend(value.to_le_bytes());
    }
    let source = owner.runtime.join("owned-fir.wav");
    std::fs::write(&source, &wave).unwrap();
    let request = Request::mutation(
        RequestId::new(unique()).unwrap(),
        &owner.state(),
        Command::FirImport {
            path: source.to_str().unwrap().into(),
            purpose: earph_core::dsp_nodes::FirPurpose::Correction,
        },
    )
    .unwrap();
    let receipt = terminal(&client, &request);
    assert_eq!(receipt.status, ReplyStatus::Applied);
    let Some(earph_desktop::ResultView::FirAsset(asset)) = receipt.result else {
        panic!("typed actual FIR reference");
    };
    assert_eq!(asset.sample_rate_hz, 48000);
    assert_eq!(asset.channels, earph_core::audio::ChannelLayout::Mono);
    assert_eq!(asset.taps_per_channel, 3);
    assert_eq!(
        std::fs::read(
            owner
                .runtime
                .join("assets")
                .join(format!("{}.wav", asset.sha256.as_str()))
        )
        .unwrap(),
        wave
    );
    assert_eq!(std::fs::read(source).unwrap(), wave);
    let Command::ProfilesCreate { draft, .. } = profile_payload() else {
        unreachable!();
    };
    let import = Request::mutation(
        RequestId::new(unique()).unwrap(),
        &owner.state(),
        Command::ProfilesImport {
            id: earph_core::ids::ProfileId::new("fir-profile").unwrap(),
            expected_profile_revision: None,
            draft,
            input: std::sync::Arc::new(earph_core::profile_control::ProfileCorrectionInput::Fir {
                path: owner.runtime.join("owned-fir.wav").to_str().unwrap().into(),
                purpose: earph_core::dsp_nodes::FirPurpose::Correction,
                context: earph_core::profile_control::ProfileCorrectionContext {
                    sample_rate_hz: 48000,
                    channels: earph_core::audio::ChannelLayout::Mono,
                    quantum_frames: 64,
                },
                metadata_json: "{}".into(),
                preamp_db: earph_core::graph::FiniteGraphScalar::new(-6.0).unwrap(),
            }),
        },
    )
    .unwrap();
    let imported = terminal(&client, &import);
    assert_eq!(imported.status, ReplyStatus::Applied, "{imported:?}");
    let Some(earph_desktop::ResultView::ProfileSaved(record)) = imported.result else {
        panic!("typed actual correction profile");
    };
    assert_eq!(record.corrections.len(), 1);
    assert_eq!(
        record.correction_preview.as_ref().unwrap().normalization,
        earph_core::profile_control::CorrectionNormalization::Preserved
    );
    assert_eq!(
        record.correction_preview.as_ref().unwrap().preamp_db.get(),
        -6.0
    );
    assert!(
        owner.state().muted && owner.state().output.is_none() && owner.state().playback.is_none()
    );
}

fn source_staging_result(reply: &Reply) -> &earph_core::source::SourceStagingSnapshot {
    let Reply::Receipt(receipt) = reply else {
        panic!("actual source staging receipt");
    };
    assert_eq!(receipt.status, ReplyStatus::Applied);
    let Some(earph_desktop::ResultView::Sources(sources)) = &receipt.result else {
        panic!("typed source staging result");
    };
    sources
}

#[test]
fn actual_owner_client_stages_queries_replays_and_clears_unadmitted_metadata() {
    use earph_core::source::SourceAdmission;
    use earph_desktop::ResultView;

    let owner = Owner::start();
    let first_client = owner.client();
    let second_client = owner.client();
    let append = Request::mutation(
        RequestId::new(unique()).unwrap(),
        &owner.state(),
        Command::QueueAppend {
            path: "unopened-owned-queue.wav".into(),
        },
    )
    .unwrap();
    first_client.request(&append).unwrap();
    let before = owner.state();
    let Reply::Receipt(queue_before) = first_client
        .request(&query(Command::QueueGet {
            offset: 0,
            limit: 64,
        }))
        .unwrap()
    else {
        panic!("local queue before staging");
    };
    let empty = second_client
        .request(&query(Command::SourcesGet {}))
        .unwrap();
    assert_eq!(source_staging_result(&empty).generation, 0);
    assert!(source_staging_result(&empty).staged.is_none());

    let staged = Request::mutation(
        RequestId::new(unique()).unwrap(),
        &before,
        Command::SourceStageUri {
            uri: "http://example.invalid/?token=private-fixture".into(),
            metadata: "private fixture metadata".into(),
        },
    )
    .unwrap();
    assert_eq!(staged.lane(), Lane::Ordinary);
    let exact_request = staged.bytes().to_vec();
    let applied = first_client.request(&staged).unwrap();
    let sources = source_staging_result(&applied);
    assert_eq!(sources.generation, 1);
    let descriptor = sources.staged.as_ref().unwrap();
    assert_eq!(descriptor.media_id.as_str(), "staged-1");
    assert_eq!(descriptor.admission, SourceAdmission::Unadmitted);
    assert_eq!(descriptor.uri_bytes, 45);
    assert_eq!(descriptor.metadata_bytes, 24);
    assert!(
        !String::from_utf8(applied.bytes().to_vec())
            .unwrap()
            .contains("private")
    );
    let observed = second_client
        .request(&query(Command::SourcesGet {}))
        .unwrap();
    assert_eq!(source_staging_result(&observed), sources);

    let replace = Request::mutation(
        RequestId::new(unique()).unwrap(),
        &owner.state(),
        Command::SourceStageUri {
            uri: "untrusted:replacement".into(),
            metadata: String::new(),
        },
    )
    .unwrap();
    let replaced = second_client.request(&replace).unwrap();
    assert_eq!(source_staging_result(&replaced).generation, 2);
    assert_eq!(
        second_client.request(&staged).unwrap().bytes(),
        applied.bytes()
    );
    assert_eq!(staged.bytes(), exact_request);
    let observed = first_client
        .request(&query(Command::SourcesGet {}))
        .unwrap();
    assert_eq!(
        source_staging_result(&observed),
        source_staging_result(&replaced)
    );

    let Reply::Receipt(queue_after) = second_client
        .request(&query(Command::QueueGet {
            offset: 0,
            limit: 64,
        }))
        .unwrap()
    else {
        panic!("local queue after staging");
    };
    assert!(matches!(queue_after.result, Some(ResultView::Queue(_))));
    assert_eq!(queue_after.result, queue_before.result);
    let mut expected = before;
    expected.revision += 2;
    expected.event_sequence += 2;
    assert_eq!(owner.state(), expected);

    let clear = Request::mutation(
        RequestId::new(unique()).unwrap(),
        &owner.state(),
        Command::SourceStageUri {
            uri: String::new(),
            metadata: String::new(),
        },
    )
    .unwrap();
    let cleared = first_client.request(&clear).unwrap();
    assert_eq!(source_staging_result(&cleared).generation, 3);
    assert!(source_staging_result(&cleared).staged.is_none());
    assert_eq!(
        second_client.request(&clear).unwrap().bytes(),
        cleared.bytes()
    );
    let observed = second_client
        .request(&query(Command::SourcesGet {}))
        .unwrap();
    assert_eq!(
        source_staging_result(&observed),
        source_staging_result(&cleared)
    );
    expected.revision += 1;
    expected.event_sequence += 1;
    assert_eq!(owner.state(), expected);
}

#[test]
fn actual_owner_client_keeps_staging_rejections_and_restart_fences() {
    let mut owner = Owner::start();
    let client = owner.client();
    let initial = owner.state();
    let stale = Request::mutation(
        RequestId::new(unique()).unwrap(),
        &initial,
        Command::SourceStageUri {
            uri: "untrusted:stale".into(),
            metadata: String::new(),
        },
    )
    .unwrap();
    let applied_request = Request::mutation(
        RequestId::new(unique()).unwrap(),
        &initial,
        Command::SourceStageUri {
            uri: "untrusted:current".into(),
            metadata: String::new(),
        },
    )
    .unwrap();
    let applied = client.request(&applied_request).unwrap();
    assert_eq!(source_staging_result(&applied).generation, 1);
    let rejected = client.request(&stale).unwrap();
    let Reply::Receipt(receipt) = &rejected else {
        panic!("stale staging receipt");
    };
    assert_eq!(receipt.status, ReplyStatus::Rejected);
    assert_eq!(
        receipt.error.as_ref().unwrap().code,
        ErrorCode::StaleRevision
    );
    assert!(receipt.result.is_none());
    assert_eq!(client.request(&stale).unwrap().bytes(), rejected.bytes());
    assert_eq!(stale.envelope().expected_revision, Some(initial.revision));

    let mut old_session = owner.state();
    old_session.session_id = Some(earph_core::ids::SessionId::new("retired-session").unwrap());
    let invalid_session = Request::mutation(
        RequestId::new(unique()).unwrap(),
        &old_session,
        Command::SourceStageUri {
            uri: "untrusted:old-session".into(),
            metadata: String::new(),
        },
    )
    .unwrap();
    let Reply::Receipt(refused) = client.request(&invalid_session).unwrap() else {
        panic!("stale session receipt");
    };
    assert_eq!(refused.status, ReplyStatus::Rejected);
    assert_eq!(refused.error.unwrap().code, ErrorCode::StaleSession);
    assert!(refused.result.is_none());
    let observed = client.request(&query(Command::SourcesGet {})).unwrap();
    assert_eq!(
        source_staging_result(&observed),
        source_staging_result(&applied)
    );

    let exact_request = applied_request.bytes().to_vec();
    owner.stop();
    let replacement = Owner::at(owner.runtime.clone());
    assert_ne!(replacement.state().owner_id, initial.owner_id);
    let observed = client.request(&query(Command::SourcesGet {})).unwrap();
    assert_eq!(source_staging_result(&observed).generation, 0);
    assert!(source_staging_result(&observed).staged.is_none());
    let Reply::Receipt(refused) = client.request(&applied_request).unwrap() else {
        panic!("old owner staging receipt");
    };
    assert_eq!(refused.status, ReplyStatus::Rejected);
    assert_eq!(refused.error.unwrap().code, ErrorCode::StaleSession);
    assert!(refused.result.is_none());
    assert_eq!(applied_request.bytes(), exact_request);
    assert!(replacement.state().source.is_none());
    assert!(replacement.state().muted);
    assert!(!replacement.state().output_consented);
}

#[test]
fn source_staging_client_rejects_a_clear_result_from_generation_zero() {
    use earph_desktop::DeliveryFailure;
    use serde_json::{Value, json};

    let owner = Owner::start();
    let clear = Request::mutation(
        RequestId::new(unique()).unwrap(),
        &owner.state(),
        Command::SourceStageUri {
            uri: String::new(),
            metadata: String::new(),
        },
    )
    .unwrap();
    let applied = owner.client().request(&clear).unwrap();
    assert_eq!(source_staging_result(&applied).generation, 1);
    assert!(source_staging_result(&applied).staged.is_none());
    let mut corrupted: Value = serde_json::from_slice(applied.bytes()).unwrap();
    corrupted["receipt"]["result"]["value"]["generation"] = json!(0);
    let raw = serde_json::to_vec(&corrupted).unwrap();
    let Err(DeliveryFailure::Protocol(error)) = request_with_reply(&clear, raw.clone()) else {
        panic!("an applied clear cannot have the initial query generation");
    };
    assert_eq!(&*error.bytes, raw);
}

#[test]
fn diagnostic_client_matches_actual_owner_binding_and_replays_original_reads() {
    use earph_core::ids::OwnerId;
    use earph_desktop::{DeliveryFailure, RequestError};
    use serde_json::{Value, json};
    let mut owner = Owner::start();
    let state = owner.state();
    assert!(matches!(
        Request::diagnostic_query(RequestId::new(unique()).unwrap(), &state, Command::State),
        Err(RequestError::NotDiagnosticQuery)
    ));
    for payload in [Command::SignalPathGet {}, Command::MetricsGet {}] {
        let request =
            Request::diagnostic_query(RequestId::new(unique()).unwrap(), &state, payload).unwrap();
        assert_eq!(request.lane(), Lane::Ordinary);
        let actual = owner.client().request(&request).unwrap();
        let mut wrong: Value = serde_json::from_slice(actual.bytes()).unwrap();
        wrong["receipt"]["result"]["value"]["binding"]["owner_id"] = json!("replacement-owner");
        assert!(matches!(
            request_with_reply(&request, serde_json::to_vec(&wrong).unwrap()),
            Err(DeliveryFailure::Protocol(_))
        ));
        assert_eq!(
            owner.client().request(&request).unwrap().bytes(),
            actual.bytes()
        );
        let mut stale = state.clone();
        stale.owner_id = Some(OwnerId::new("previous-owner").unwrap());
        let rejected = Request::diagnostic_query(
            RequestId::new(unique()).unwrap(),
            &stale,
            request.envelope().payload.clone(),
        )
        .unwrap();
        let Reply::Receipt(receipt) = owner.client().request(&rejected).unwrap() else {
            panic!("rejected receipt")
        };
        assert_eq!(receipt.status, ReplyStatus::Rejected);
        assert_eq!(receipt.error.unwrap().code, ErrorCode::StaleSession);
    }
    assert_eq!(owner.state(), state);
    owner.stop();
}

#[test]
fn driver_gain_request_keeps_the_observed_owner_session_and_revision() {
    let owner = Owner::start();
    let mut state = owner.state();
    state.session_id = Some(earph_core::ids::SessionId::new("gain-session").unwrap());
    let payload: Command = serde_json::from_value(serde_json::json!({
        "method":"devices.evidence", "backend":"alsa", "endpoint":"hw:0,0,0",
        "action":{"observe_driver_gain":{"expected_epochs":state.epochs,"expected_device_epoch":state.device_epoch}}
    })).unwrap();
    let request =
        Request::device_query(RequestId::new(unique()).unwrap(), &state, payload).unwrap();
    assert_eq!(request.envelope().owner_id, state.owner_id);
    assert_eq!(request.envelope().session_id, state.session_id);
    assert_eq!(request.envelope().expected_revision, Some(state.revision));
    assert_eq!(request.lane(), Lane::Ordinary);
    assert_eq!(
        serde_json::from_slice::<earph_core::control::CommandEnvelope>(request.bytes()).unwrap(),
        *request.envelope()
    );
}

#[test]
fn typed_driver_gain_reply_rejects_another_endpoint_or_stream() {
    use earph_core::{
        control::{OutputBackend, QueryResult, Receipt, ReceiptStatus},
        devices::*,
    };
    use std::sync::Arc;

    let owner = Owner::start();
    let mut state = owner.state();
    state.session_id = Some(earph_core::ids::SessionId::new("gain-session").unwrap());
    let endpoint = "hw:0,0,0";
    let request = Request::device_query(
        RequestId::new(unique()).unwrap(),
        &state,
        Command::DevicesEvidence {
            backend: OutputBackend::Alsa,
            endpoint: endpoint.into(),
            action: DeviceEvidenceAction::ObserveDriverGain {
                expected_epochs: state.epochs,
                expected_device_epoch: state.device_epoch,
            },
        },
    )
    .unwrap();
    let sampled = DeviceDriverGain {
        binding_sha256: OpenedOutputObservation::binding(
            state.owner_id.as_ref().unwrap(),
            state.session_id.as_ref().unwrap(),
            state.epochs,
            state.device_epoch,
        ),
        endpoint_sha256: DeviceEvidenceRecord::endpoint_digest(OutputBackend::Alsa, endpoint),
        epochs: state.epochs,
        device_epoch: state.device_epoch,
        read_boundary: DriverGainBoundary::AlsaUsbMixer,
        completed_monotonic_ns: 1234,
        gain: Some(DriverGainLevels {
            channel_centidb: [-50, -75],
            playback_enabled: false,
        }),
    };
    let reply = Receipt {
        request_id: request.envelope().request_id.clone(),
        zone_id: state.zone_id.clone(),
        session_id: state.session_id.clone(),
        status: ReceiptStatus::Applied,
        error: None,
        revision: state.revision,
        epochs: state.epochs,
        activation_frame: None,
        result: Some(QueryResult::DeviceDriverGain(Arc::new(sampled))),
    };
    let wire = serde_json::json!({"receipt":reply});
    let Reply::Receipt(decoded) =
        request_with_reply(&request, serde_json::to_vec(&wire).unwrap()).unwrap()
    else {
        panic!("no gain receipt")
    };
    let Some(earph_desktop::ResultView::DeviceDriverGain(read)) = decoded.result.as_ref() else {
        panic!("missing typed gain")
    };
    assert_eq!(read.gain.unwrap().channel_centidb, [-50, -75]);
    assert!(!read.gain.unwrap().playback_enabled);
    for (field, changed) in [
        (
            "endpoint_sha256",
            serde_json::to_value(DeviceEvidenceRecord::endpoint_digest(
                OutputBackend::Alsa,
                "hw:1,0,0",
            ))
            .unwrap(),
        ),
        (
            "epochs",
            serde_json::json!({"session":state.epochs.session,"stream":state.epochs.stream+1}),
        ),
    ] {
        let mut altered = wire.clone();
        altered["receipt"]["result"]["value"][field] = changed;
        assert!(matches!(
            request_with_reply(&request, serde_json::to_vec(&altered).unwrap()),
            Err(earph_desktop::DeliveryFailure::Protocol(_))
        ));
    }
}
