// ABOUTME: Exercises operator review through the ordinary uninstalled Engine executable.
// ABOUTME: Uses synthetic saved native observations and external files, without accessing audio devices.
mod support;
use earph_core::{
    devices::{DeviceEvidenceRecord, OpenedDeviceRecord, OpenedOutputObservation},
    profiles::ProfileObjectHash as Hash,
};
use serde_json::json;
use std::{
    fs,
    os::unix::fs::{DirBuilderExt, PermissionsExt},
    path::Path,
    process::{Command, Output},
};

fn cli(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_earph-engine"))
        .arg("measure-capture")
        .args(args)
        .output()
        .unwrap()
}
#[test]
fn reviewed_capture_is_discoverable_without_a_runtime_or_an_output() {
    let output = cli(&["--help"]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        String::from_utf8(output.stdout)
            .unwrap()
            .contains("reviewed-digital-loopback")
    );
}
#[cfg(target_os = "linux")]
const NATIVE_BACKEND: &str = "alsa";
#[cfg(target_os = "macos")]
const NATIVE_BACKEND: &str = "core_audio";

fn seeded(directory: &Path, stable: bool, channels: usize, width: usize) -> (String, String) {
    fs::DirBuilder::new().mode(0o700).create(directory).unwrap();
    let producer =
        serde_json::to_vec(earph_engine::build_provenance().record.as_ref().unwrap()).unwrap();
    #[cfg(target_os = "linux")]
    let versions = (
        Hash::digest(&fs::read("/proc/sys/kernel/osrelease").unwrap()),
        earph_alsa::library_version(),
    );
    #[cfg(target_os = "macos")]
    let versions = (
        Hash::digest(&fs::read("/System/Library/CoreServices/SystemVersion.plist").unwrap()),
        Hash::digest(
            &fs::read("/System/Library/Frameworks/CoreAudio.framework/Resources/Info.plist")
                .unwrap(),
        ),
    );
    let env = Hash::digest(
        &serde_json::to_vec(&(
            std::env::consts::OS,
            std::env::consts::ARCH,
            versions,
            producer,
        ))
        .unwrap(),
    );
    let fmt = json!({
        "sample_rate_hz":48000.0, "channels":channels, "representation":format!("signed{}",width*8),
        "bytes_per_frame":channels*width, "interleaved":true
    });
    let binding = Hash::digest(b"synthetic owner/session/epoch");
    let backend = if stable { NATIVE_BACKEND } else { "alsa" };
    let backend = serde_json::from_value(json!(backend)).unwrap();
    let opened:OpenedOutputObservation=serde_json::from_value(json!({"binding_sha256":binding,"epochs":{"session":1,"stream":0},"device_epoch":2,
        "read_boundary":if stable && NATIVE_BACKEND == "core_audio" {"core_audio_observed_stream_formats"} else {"alsa_client_negotiation"},
        "client_format":fmt,"device_format":fmt,"device_identity_sha256":stable.then(||Hash::digest(b"synthetic native device"))})).unwrap();
    let format = opened.negotiation.format_digest();
    let record:OpenedDeviceRecord=serde_json::from_value(json!({"level":"opened","backend":backend,"endpoint_sha256":DeviceEvidenceRecord::endpoint_digest(backend,"fixture-device"),"route":"direct_hardware","format_sha256":format,"environment_sha256":env,"observed_at_unix_ms":1700000000000u64,"binding_sha256":binding,"epochs":opened.epochs,"device_epoch":2,"read_boundary":opened.negotiation.read_boundary,"client_format":fmt,"device_format":fmt,"device_identity_sha256":opened.negotiation.device_identity_sha256})).unwrap();
    let ledger = directory.join("opened-device-evidence.json");
    fs::write(
        &ledger,
        serde_json::to_vec(&json!({"schema_version":1,"records":[record]})).unwrap(),
    )
    .unwrap();
    fs::set_permissions(ledger, fs::Permissions::from_mode(0o600)).unwrap();
    (binding.as_str().into(), format.as_str().into())
}
#[test]
fn a_logical_alsa_name_cannot_authorize_an_external_digital_measurement() {
    let runtime = support::runtime();
    let (binding, format) = seeded(&runtime, false, 2, 2);
    let wav = runtime.with_extension("wav");
    let answer = cli(&[
        "reference",
        "--runtime",
        runtime.to_str().unwrap(),
        "--binding",
        &binding,
        "--format",
        &format,
        "--capture-point",
        "Test digital return",
        "--wav",
        wav.to_str().unwrap(),
    ]);
    assert!(!answer.status.success());
    assert!(
        String::from_utf8_lossy(&answer.stderr).contains("identity"),
        "{answer:?}"
    );
    assert!(!wav.exists());
    assert!(!runtime.join("measured-device-evidence.json").exists());
}

#[test]
fn operator_previews_and_records_only_the_unchanged_reviewed_capture() {
    use serde_json::Value;

    let runtime = support::runtime();
    let (binding, format) = seeded(&runtime, true, 2, 2);
    let scratch = support::runtime();
    fs::DirBuilder::new().mode(0o700).create(&scratch).unwrap();
    let wav = scratch.join("reference.wav");
    let raw = scratch.join("private-capture-name.raw");
    let invoke = |mode: &str, last: &[&str]| {
        let mut args = vec![
            mode,
            "--runtime",
            runtime.to_str().unwrap(),
            "--binding",
            &binding,
            "--format",
            &format,
            "--capture-point",
            "Private test digital return",
        ];
        args.extend_from_slice(last);
        cli(&args)
    };
    let reference = invoke("reference", &["--wav", wav.to_str().unwrap()]);
    assert!(reference.status.success(), "{reference:?}");
    assert!(
        !invoke(
            "reference",
            &["--wav", runtime.join("private.wav").to_str().unwrap()]
        )
        .status
        .success()
    );
    assert!(!invoke("preview", &["--pcm", "/dev/null"]).status.success());
    let mut bytes = fs::read(&wav).unwrap().split_off(44);
    assert!(
        bytes
            .as_chunks::<2>()
            .0
            .iter()
            .all(|s| i16::from_le_bytes(*s).unsigned_abs() <= 32)
    );
    assert_eq!(bytes.len(), 1031 * 4);
    assert!(bytes.iter().any(|b| *b != 0));
    // Synthetic capture tests the review contract. It cannot establish a real instrument or connection.
    fs::write(&raw, &bytes).unwrap();
    let path = raw.to_str().unwrap();
    let preview = invoke("preview", &["--pcm", path]);
    assert!(preview.status.success(), "{preview:?}");
    let result: Value = serde_json::from_slice(&preview.stdout).unwrap();
    let review = result["review_sha256"].as_str().unwrap();
    let incorrect = Hash::digest(b"another review");
    assert!(
        !invoke(
            "record",
            &[
                "--pcm",
                path,
                "--reviewed-digital-loopback",
                incorrect.as_str()
            ]
        )
        .status
        .success()
    );
    bytes[0] ^= 1;
    fs::write(&raw, &bytes).unwrap();
    assert!(
        !invoke(
            "record",
            &["--pcm", path, "--reviewed-digital-loopback", review]
        )
        .status
        .success()
    );
    let ledger = runtime.join("measured-device-evidence.json");
    assert!(!ledger.exists());
    bytes[0] ^= 1;
    fs::write(&raw, &bytes).unwrap();
    let replaced = scratch.join("another-capture.raw");
    fs::write(&replaced, &bytes).unwrap();
    assert!(
        !invoke(
            "record",
            &[
                "--pcm",
                replaced.to_str().unwrap(),
                "--reviewed-digital-loopback",
                review
            ]
        )
        .status
        .success(),
        "a byte-identical separate capture still requires review"
    );
    assert!(
        !invoke(
            "record",
            &["--pcm", path, "--reviewed-digital-loopback", review]
        )
        .status
        .success(),
        "rewriting a reviewed file requires a fresh preview"
    );
    let fresh: Value = serde_json::from_slice(&invoke("preview", &["--pcm", path]).stdout).unwrap();
    let review = fresh["review_sha256"].as_str().unwrap();
    let record = invoke(
        "record",
        &["--pcm", path, "--reviewed-digital-loopback", review],
    );
    assert!(record.status.success(), "{record:?}");
    let again = invoke(
        "record",
        &["--pcm", path, "--reviewed-digital-loopback", review],
    );
    assert_eq!(record.stdout, again.stdout);
    let stored = fs::read_to_string(&ledger).unwrap();
    assert!(stored.contains(review));
    assert!(!stored.contains("Private test"));
    assert!(!stored.contains("private-capture-name"));
    assert!(!stored.contains("fixture-device"));

    let typed: earph_core::devices::MeasuredDeviceRecord = serde_json::from_value(
        serde_json::from_slice::<Value>(&record.stdout).unwrap()["record"].clone(),
    )
    .unwrap();
    use earph_core::devices::EvidenceReason;
    let environment = Some(typed.binding.opened.environment_sha256);
    let mut live = typed.binding.opened.observation.clone();
    live.epochs.stream += 1;
    live.binding_sha256 = Hash::digest(b"later session");
    live.device_epoch += 1;
    assert_eq!(
        typed.comparison_reason(environment, Some(&live)),
        EvidenceReason::MeasurementMatches
    );
    live.negotiation.device_format = None;
    assert_eq!(
        typed.comparison_reason(environment, Some(&live)),
        EvidenceReason::IncompleteObservation
    );
    live.negotiation.device_identity_sha256 = Some(Hash::digest(b"changed native identity"));
    assert_eq!(
        typed.comparison_reason(environment, Some(&live)),
        EvidenceReason::NegotiationChanged
    );
    assert_eq!(
        typed.comparison_reason(Some(Hash::digest(b"other build")), None),
        EvidenceReason::EnvironmentChanged
    );
    let mut replay = typed.clone();
    replay.binding.capture_point_sha256 = Hash::digest(b"another physical return");
    assert!(!replay.valid());

    // The real idle owner must return historical evidence without starting either discovery or playback.
    let helper = earph_engine::DeviceDiscoveryHelper::from_executable(Path::new(env!(
        "CARGO_BIN_EXE_earph-engine"
    )))
    .unwrap();
    let owner = earph_engine::EngineOwner::bind(&runtime)
        .unwrap()
        .with_device_discovery(helper);
    let before = owner.snapshot();
    let owner_id = before.owner_id.unwrap();
    let thread = std::thread::spawn(move || owner.serve().unwrap());
    assert!(
        !invoke(
            "record",
            &["--pcm", path, "--reviewed-digital-loopback", review]
        )
        .status
        .success()
    );
    let call = |id: &str, revision: Option<u64>, payload: Value| -> Value {
        let wire = serde_json::to_vec(&json!({"schema_version":1,"request_id":id,"zone_id":"main",
            "owner_id":owner_id,"session_id":null,"expected_revision":revision,"payload":payload}))
        .unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        loop {
            let reply: Value =
                serde_json::from_slice(&earph_engine::request(&runtime, &wire).unwrap()).unwrap();
            if reply["receipt"]["status"] != "accepted" {
                return reply["receipt"].clone();
            }
            assert!(
                std::time::Instant::now() < deadline,
                "comparison did not settle"
            );
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
    };
    let compare = |id: &str, endpoint: &str, route: &str| {
        call(
            id,
            None,
            json!({"method":"devices.evidence","backend":NATIVE_BACKEND,"endpoint":endpoint,"action":{"compare_measured":{"route":route,"review_sha256":review}}}),
        )
    };
    let saved = compare("same", "fixture-device", "direct_hardware");
    assert_eq!(saved["status"], "applied", "{saved}");
    assert_eq!(saved["result"]["value"]["freshness"], "unknown");
    assert_eq!(saved["result"]["value"]["reason"], "incomplete_observation");
    assert_eq!(saved["result"]["value"]["record"]["review_sha256"], review);
    for (id, endpoint, route) in [
        ("other", "another-device", "direct_hardware"),
        ("route", "fixture-device", "system"),
    ] {
        let answer = compare(id, endpoint, route);
        assert_eq!(answer["result"]["value"]["reason"], "no_record", "{answer}");
        assert!(answer["result"]["value"]["record"].is_null());
    }
    let state = call("after", None, json!({"method":"state.get"}));
    let state = &state["result"]["value"];
    assert_eq!(state["muted"], true);
    assert!(state["output"].is_null());
    assert_eq!(state["revision"], before.revision);
    assert_eq!(
        call(
            "shutdown",
            Some(before.revision),
            json!({"method":"owner.shutdown"})
        )["status"],
        "applied"
    );
    thread.join().unwrap();
    assert_eq!(fs::read_to_string(ledger).unwrap(), stored);
}

#[test]
fn wider_reference_preserves_frame_geometry_and_wav_padding() {
    let dir = support::runtime();
    fs::DirBuilder::new().mode(0o700).create(&dir).unwrap();
    for (channels, width) in [(1, 3), (2, 4)] {
        let runtime = support::runtime();
        let (binding, format) = seeded(&runtime, true, channels, width);
        let wav = dir.join(format!("reference-{width}.wav"));
        let args = [
            "--runtime",
            runtime.to_str().unwrap(),
            "--binding",
            &binding,
            "--format",
            &format,
            "--capture-point",
            "Synthetic returning port",
        ];
        let mut make = vec!["reference"];
        make.extend(args);
        make.extend(["--wav", wav.to_str().unwrap()]);
        let result = cli(&make);
        assert!(result.status.success(), "{result:?}");
        let wav = fs::read(wav).unwrap();
        let data_len = 1031 * channels * width;
        assert_eq!(
            u32::from_le_bytes(wav[40..44].try_into().unwrap()) as usize,
            data_len
        );
        assert_eq!(wav.len(), 44 + data_len + data_len % 2);
        let raw = dir.join(format!("capture-{width}.raw"));
        fs::write(&raw, &wav[44..44 + data_len]).unwrap();
        let mut preview = vec!["preview"];
        preview.extend(args);
        preview.extend(["--pcm", raw.to_str().unwrap()]);
        assert!(cli(&preview).status.success());
        fs::write(&raw, &wav[44..44 + data_len - width]).unwrap();
        assert!(!cli(&preview).status.success());
    }
}
