// ABOUTME: Runs the actual offline executable against real files.
// ABOUTME: Verifies exit status and machine-readable outcomes.
use std::process::Command;
mod support;

#[test]
fn renderer_consumes_real_payload_and_keeps_capture_on_backend_failure() {
    let temporary = support::TestDir::new();
    let fixtures = temporary.0.join("fixtures");
    earph_harness::fixture::write_bundle(&fixtures).unwrap();
    let fixture = fixtures.join("signed24-stereo-48000-seeded_noise.json");
    let payload = fixtures.join("signed24-stereo-48000-seeded_noise.pcm");
    let mut original = std::fs::read(&payload).unwrap();
    original[0] ^= 1;
    std::fs::write(&payload, &original).unwrap();
    let mut document: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&fixture).unwrap()).unwrap();
    document["payload_sha256"] = earph_harness::sha256(&original).into();
    std::fs::write(&fixture, serde_json::to_vec(&document).unwrap()).unwrap();
    let output_dir = temporary.0.join("render");
    let output = Command::new(env!("CARGO_BIN_EXE_earph-harness"))
        .args(["render", "--fixture"])
        .arg(&fixture)
        .args(["--block-frames", "64", "--output"])
        .arg(&output_dir)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stdout)
    );
    assert_eq!(
        std::fs::read(output_dir.join("capture.pcm")).unwrap(),
        original
    );
    let read_test = |directory: &std::path::Path| -> serde_json::Value {
        serde_json::from_slice(&std::fs::read(directory.join("playback-test.json")).unwrap())
            .unwrap()
    };
    let passed = read_test(&output_dir);
    assert_eq!(passed["outcome"], "passed");
    assert_eq!(passed["fixture_sha256"], document["payload_sha256"]);
    assert_eq!(passed["capture_sha256"], passed["fixture_sha256"]);
    assert_eq!(
        passed["harness_inputs_sha256"],
        earph_harness::build_provenance()["source_inputs_sha256"]
    );
    assert_eq!(passed["format"], document["spec"]["format"]);
    let schedule = temporary.0.join("faults.json");
    std::fs::write(
        &schedule,
        br#"{"schema_version":1,"faults":[{"at_frame":7,"fault":{"kind":"backend_failure"}}]}"#,
    )
    .unwrap();
    let failed = temporary.0.join("failed");
    let output = Command::new(env!("CARGO_BIN_EXE_earph-harness"))
        .args(["render", "--fixture"])
        .arg(&fixture)
        .args(["--block-frames", "256", "--output"])
        .arg(&failed)
        .arg("--faults")
        .arg(&schedule)
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert_eq!(
        std::fs::read(failed.join("capture.pcm")).unwrap(),
        original[..42]
    );
    let report: serde_json::Value =
        serde_json::from_slice(&std::fs::read(failed.join("report.json")).unwrap()).unwrap();
    assert_eq!(report["status"], "fail");
    assert_eq!(report["output_frames"], 7);
    let partial = read_test(&failed);
    assert_eq!(partial["outcome"]["failed"], "OUTPUT_FAULT");
    assert_eq!(partial["output_frames"], report["output_frames"]);
    assert_eq!(partial["decoded_frames"], report["decoded_frames"]);
    assert_eq!(
        partial["capture_sha256"],
        earph_harness::sha256(&original[..42])
    );
    assert_ne!(
        partial["fault_schedule_sha256"],
        passed["fault_schedule_sha256"]
    );
    let mut session = earph_core::session::Session::new(
        earph_core::ids::ZoneId::new("test-zone").unwrap(),
        Default::default(),
    );
    let command: earph_core::control::CommandEnvelope = serde_json::from_value(serde_json::json!({
        "schema_version":1, "request_id":"test-preview", "zone_id":"test-zone", "owner_id":null, "session_id":null,"expected_revision":null,
        "payload":{"method":"diagnostics.preview","playback_test":partial}
    })).unwrap();
    let reply = serde_json::to_value(session.submit(command)).unwrap();
    let bundle: serde_json::Value = serde_json::from_str(
        reply["result"]["value"]["report"]["bytes"]
            .as_str()
            .unwrap(),
    )
    .unwrap();
    assert_eq!(bundle["test_inventory"]["reviewed_offline_render"], partial);
    assert_eq!(bundle["reproduction"], "incomplete");

    let make_command = |test: serde_json::Value| serde_json::json!({"method":"diagnostics.preview","playback_test":test});
    let mut extra_field = partial.clone();
    extra_field["track_path"] = serde_json::json!("/private/music");
    assert!(
        serde_json::from_value::<earph_core::control::Command>(make_command(extra_field)).is_err()
    );
    let mut invalid = passed.clone();
    invalid["output_frames"] = serde_json::json!(0);
    assert!(
        serde_json::from_value::<earph_core::diagnostics::PlaybackTestResult>(invalid)
            .unwrap()
            .validate()
            .is_err()
    );
    let mut malformed_digest = partial.clone();
    malformed_digest["capture_sha256"] = serde_json::json!("some local file");
    assert!(
        serde_json::from_value::<earph_core::control::Command>(make_command(malformed_digest))
            .is_err()
    );
    let response: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(response["error"]["code"], "OUTPUT_FAULT");
}

#[test]
fn renderer_rejects_corrupt_payloads_and_path_escape_before_capture() {
    let temporary = support::TestDir::new();
    let fixtures = temporary.0.join("fixtures");
    earph_harness::fixture::write_bundle(&fixtures).unwrap();
    let path = fixtures.join("signed16-mono-44100-boundary.json");
    let mut manifest: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    for value in [
        serde_json::json!("../private.pcm"),
        serde_json::json!("missing.pcm"),
    ] {
        manifest["payload_file"] = value;
        std::fs::write(&path, serde_json::to_vec(&manifest).unwrap()).unwrap();
        let output_dir = temporary.0.join("rejected");
        let output = Command::new(env!("CARGO_BIN_EXE_earph-harness"))
            .args(["render", "--fixture"])
            .arg(&path)
            .args(["--block-frames", "64", "--output"])
            .arg(&output_dir)
            .output()
            .unwrap();
        assert!(!output.status.success());
        assert!(!output_dir.exists());
    }
}

#[test]
fn fixture_files_and_manifests_are_repeatable_and_never_overwritten() {
    let temporary = support::TestDir::new();
    let first = temporary.0.join("first");
    let second = temporary.0.join("second");
    for directory in [&first, &second] {
        let output = Command::new(env!("CARGO_BIN_EXE_earph-harness"))
            .args(["fixtures", "--output"])
            .arg(directory)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stdout)
        );
    }
    let a = std::fs::read(first.join("manifest.json")).unwrap();
    assert_eq!(a, std::fs::read(second.join("manifest.json")).unwrap());
    let manifest: serde_json::Value = serde_json::from_slice(&a).unwrap();
    assert_eq!(manifest["fixtures"].as_array().unwrap().len(), 72);
    for file in manifest["fixtures"].as_array().unwrap() {
        let path = file["payload_file"].as_str().unwrap();
        let bytes = std::fs::read(first.join(path)).unwrap();
        assert_eq!(bytes, std::fs::read(second.join(path)).unwrap());
        assert_eq!(earph_harness::sha256(&bytes), file["payload_sha256"]);
    }
    let retry = Command::new(env!("CARGO_BIN_EXE_earph-harness"))
        .args(["fixtures", "--output"])
        .arg(&first)
        .output()
        .unwrap();
    assert!(!retry.status.success());
    assert_eq!(a, std::fs::read(first.join("manifest.json")).unwrap());
}

#[test]
fn catalog_command_checks_real_document() {
    let output = Command::new(env!("CARGO_BIN_EXE_earph-harness"))
        .args(["catalog-check", "--catalog", "docs/requirements.json"])
        .current_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/../.."))
        .output()
        .unwrap();
    assert!(output.status.success());
    let result: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(result["requirements"], 69);
}

#[test]
fn invalid_command_and_missing_input_fail_with_json() {
    for args in [
        vec!["missing-method"],
        vec!["catalog-check", "--catalog", "missing.json"],
    ] {
        let output = Command::new(env!("CARGO_BIN_EXE_earph-harness"))
            .args(args)
            .output()
            .unwrap();
        assert!(!output.status.success());
        let result: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(result["status"], "fail");
        assert!(result["error"]["code"].is_string());
    }
}

#[test]
fn qualification_command_writes_recheckable_evidence() {
    let temporary = support::TestDir::new();
    let directory = temporary.0.join("qualification");
    let output = Command::new(env!("CARGO_BIN_EXE_earph-harness"))
        .args(["qualify", "--output"])
        .arg(&directory)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stdout)
    );
    let record = directory.join("evidence.json");
    let check = Command::new(env!("CARGO_BIN_EXE_earph-harness"))
        .args(["evidence-check", "--record"])
        .arg(&record)
        .output()
        .unwrap();
    assert!(
        check.status.success(),
        "{}",
        String::from_utf8_lossy(&check.stdout)
    );
    let value: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&record).unwrap()).unwrap();
    assert!(!value.to_string().contains(temporary.0.to_str().unwrap()));
    std::fs::write(directory.join("render-results.json"), b"[]").unwrap();
    let check = Command::new(env!("CARGO_BIN_EXE_earph-harness"))
        .args(["evidence-check", "--record"])
        .arg(&record)
        .output()
        .unwrap();
    assert!(!check.status.success());
}

#[test]
fn binary_provenance_survives_an_unavailable_execution_checkout() {
    let temporary = support::TestDir::new();
    let unrelated = temporary.0.join("unrelated");
    assert!(
        Command::new("git")
            .args(["init", "--quiet"])
            .arg(&unrelated)
            .status()
            .unwrap()
            .success()
    );
    let output_dir = temporary.0.join("qualification");
    let output = Command::new(env!("CARGO_BIN_EXE_earph-harness"))
        .env("GIT_DIR", unrelated.join(".git"))
        .env("GIT_WORK_TREE", &unrelated)
        .args(["qualify", "--output"])
        .arg(&output_dir)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stdout)
    );
    let info = Command::new(env!("CARGO_BIN_EXE_earph-harness"))
        .arg("build-info")
        .output()
        .unwrap();
    assert!(
        info.status.success(),
        "{}",
        String::from_utf8_lossy(&info.stdout)
    );
    let build: serde_json::Value = serde_json::from_slice(&info.stdout).unwrap();
    let record: serde_json::Value =
        serde_json::from_slice(&std::fs::read(output_dir.join("evidence.json")).unwrap()).unwrap();
    assert_eq!(record["commit"], build["commit"]);
    assert_eq!(
        record["dependency_lock_sha256"],
        build["dependency_lock_sha256"]
    );
    assert_eq!(record["build_provenance"], build);
    assert!(record["execution_checkout"]["commit"].is_null());
}
