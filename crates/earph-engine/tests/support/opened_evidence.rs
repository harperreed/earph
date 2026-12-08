// ABOUTME: Records real native negotiation from a muted private ALSA file output.
// ABOUTME: Checks session fences and the distinction between saved evidence and a live open.
use super::*;

fn request(controller: &Controller, endpoint: &str, action: Value) -> Value {
    let mut command = controller.document(
        json!({"method":"devices.evidence","backend":"alsa","endpoint":endpoint,"action":action}),
        None,
    );
    if command["payload"]["action"].get("record_opened").is_none() {
        command["session_id"] = Value::Null;
    }
    command
}

#[test]
fn opened_evidence_requires_current_negotiation_and_reloads_without_output() {
    let dir = directory();
    let source = dir.join("fixture.wav");
    wave(&source, 0, 8199);
    let (config, capture) = configuration(&dir);
    let runtime = runtime_directory();
    let text = fs::read_to_string(&config).unwrap();
    let hinted = text.replace(
        "format raw",
        "format raw hint { show on description \"Private evidence sink\" }",
    );
    fs::write(
        &config,
        format!(
            "ctl.hw {{ @args [ CARD ] @args.CARD {{ type string }} type hw card $CARD }}\n{hinted}"
        ),
    )
    .unwrap();
    let mut host = Host::start_at(&config, runtime.clone());
    let ctl = &host.controller;
    let endpoint = &ctl.endpoint;
    let read = |ctl: &Controller, action| {
        ctl.settled(&request(ctl, endpoint, action))["receipt"]["result"]["value"].clone()
    };
    let advertisement = read(ctl, json!("record"));
    assert_eq!(advertisement["record"]["level"], "advertised");
    select_fixed(ctl);
    append_selected(ctl, &source);
    start(ctl);
    let state = ctl.wait(|s| s["playback"]["backend"]["client_format"].is_object());
    assert!(state["muted"].as_bool().unwrap());
    let epoch = state["device_epoch"].as_u64().unwrap();
    let record = |epoch| json!({"record_opened":{"route":"system","expected_device_epoch":epoch}});
    let saved = read(ctl, record(epoch));
    assert_eq!(saved["freshness"], "current");
    for rejected in [
        request(ctl, "other-output", record(epoch)),
        request(ctl, endpoint, record(epoch + 1)),
        request(
            ctl,
            endpoint,
            json!({"record_opened":{
                "route":"direct_hardware", "expected_device_epoch":epoch
            }}),
        ),
        {
            let mut command = request(ctl, endpoint, record(epoch));
            command["session_id"] = json!("other-session");
            command
        },
    ] {
        let reply = ctl.send(&rejected);
        assert_eq!(reply["receipt"]["status"], "rejected", "{reply}");
    }
    let fact = &saved["record"];
    assert_eq!(fact["level"], "opened");
    assert_eq!(fact["route"], "system");
    assert_eq!(
        fact["client_format"],
        state["playback"]["backend"]["client_format"]
    );
    assert_eq!(fact["device_epoch"], epoch);
    let key = fact["format_sha256"].as_str().unwrap();
    let compare = json!({"compare_opened":{"route":"system","format_sha256":key}});
    assert_eq!(read(ctl, compare.clone()), saved);
    let missing = read(
        ctl,
        json!({"compare_opened":{
            "route":"system","format_sha256":"0".repeat(64)
        }}),
    );
    assert_eq!(missing["reason"], "no_record");
    assert!(missing["record"].is_null());
    assert_eq!(read(ctl, json!("compare")), advertisement);
    ctl.settled(&ctl.document(json!({"method":"sessions.stop"}), None));
    let stopped = read(ctl, compare.clone());
    assert_eq!(stopped["record"], *fact);
    assert_eq!(stopped["freshness"], "unknown");
    let refused = ctl.send(&request(ctl, endpoint, record(epoch)));
    assert_eq!(refused["receipt"]["status"], "rejected", "{refused}");

    let second = dir.join("44100.wav");
    let mut bytes = fs::read(&source).unwrap();
    bytes[24..28].copy_from_slice(&44_100_u32.to_le_bytes());
    bytes[28..32].copy_from_slice(&(44_100_u32 * 6).to_le_bytes());
    fs::write(&second, bytes).unwrap();
    select_fixed(ctl);
    ctl.apply(json!({"method":"queue.append", "path":second}));
    let queue = ctl.query(json!({"method":"queue.get", "offset":0, "limit":2}));
    ctl.apply(json!({"method":"queue.select","id":queue["entries"][1]["id"]}));
    start(ctl);
    let next = ctl
        .wait(|state| state["playback"]["backend"]["client_format"]["sample_rate_hz"] == 44_100.0);
    let other = read(ctl, record(next["device_epoch"].as_u64().unwrap()));
    assert_ne!(other["record"]["format_sha256"].as_str(), Some(key));
    let original = read(ctl, compare.clone());
    assert_eq!(original["freshness"], "unknown");
    assert_eq!(original["record"], *fact);
    let diagnostic = ctl.query(json!({"method":"diagnostics.preview"}));
    let diagnostic: Value =
        serde_json::from_str(diagnostic["report"]["bytes"].as_str().unwrap()).unwrap();
    assert_no_capture(&capture);
    ctl.apply(json!({"method":"owner.shutdown"}));
    assert!(host.child.wait().unwrap().success());

    let mut restarted = Host::start_at(&config, runtime.clone());
    let ctl = &restarted.controller;
    let restored = read(ctl, compare.clone());
    assert_eq!(restored["record"], *fact);
    assert_eq!(restored["freshness"], "unknown");
    assert_eq!(restored["reason"], "incomplete_observation");
    assert_eq!(read(ctl, json!("compare")), advertisement);
    assert!(ctl.state()["session_id"].is_null());
    assert_no_capture(&capture);
    ctl.apply(json!({"method":"owner.shutdown"}));
    assert!(restarted.child.wait().unwrap().success());

    // Model evidence saved on another OS/backend build. The fixture changes only its saved environment.
    let ledger = runtime.join("opened-device-evidence.json");
    let text = fs::read_to_string(&ledger).unwrap();
    assert!(!text.contains(endpoint));
    assert!(!text.contains("acceptance-session"));
    let mut old: Value = serde_json::from_str(&text).unwrap();
    old["records"][0]["environment_sha256"] = json!("1".repeat(64));
    let stale_bytes = serde_json::to_vec(&old).unwrap();
    fs::write(&ledger, &stale_bytes).unwrap();
    let mut changed = Host::start_at(&config, runtime);
    let ctl = &changed.controller;
    let stale = read(ctl, compare);
    assert_eq!(stale["freshness"], "stale");
    assert_eq!(stale["reason"], "environment_changed");
    assert_eq!(stale["record"], old["records"][0]);
    assert_eq!(fs::read(ledger).unwrap(), stale_bytes);
    assert_no_capture(&capture);
    ctl.apply(json!({"method":"owner.shutdown"}));
    assert!(changed.child.wait().unwrap().success());
    let results = json!({
        "running_build":diagnostic["running_build"],"advertised":advertisement,"opened":saved,
        "after_stop":stopped,"second_format":other,"while_other_format_open":original,
        "after_restart":restored,"after_simulated_environment_change":stale
    });
    fs::write(
        dir.join("opened-evidence-result.json"),
        serde_json::to_vec_pretty(&results).unwrap(),
    )
    .unwrap();
}

#[test]
fn exercised_evidence_requires_healthy_native_progress_and_survives_restart() {
    let dir = directory();
    let source = dir.join("exercise.wav");
    let expected = wave(&source, 0, 32_768);
    let (config, capture) = configuration(&dir);
    let gate = CaptureGate::new(&capture);
    let runtime = runtime_directory();
    let mut host = Host::start_at(&config, runtime.clone());
    let ctl = &host.controller;
    select_fixed(ctl);
    append_selected(ctl, &source);
    start(ctl);
    let prepared = ctl.wait(|s| s["playback"]["backend"]["client_format"].is_object());
    let epoch = prepared["device_epoch"].as_u64().unwrap();
    let record = |ctl: &Controller| {
        ctl.document(
            json!({
                "method":"devices.evidence","backend":"alsa","endpoint":ctl.endpoint,
                "action":{"record_exercised":{"route":"system","expected_device_epoch":epoch}}
            }),
            None,
        )
    };
    let refused = ctl.send(&record(ctl));
    assert_eq!(
        refused["receipt"]["error"]["code"], "DEVICE_UNAVAILABLE",
        "{refused}"
    );
    let opened = ctl.settled(&request(
        ctl,
        &ctl.endpoint,
        json!({"record_opened":{"route":"system","expected_device_epoch":epoch}}),
    ));
    let negotiated = &opened["receipt"]["result"]["value"]["record"];
    let key = &negotiated["format_sha256"];
    let compare = json!({"compare_exercised":{"route":"system","format_sha256":key}});
    let read = |ctl: &Controller, action: Value| {
        ctl.settled(&request(ctl, &ctl.endpoint, action))["receipt"]["result"]["value"].clone()
    };
    assert_eq!(read(ctl, compare.clone())["reason"], "no_record");

    ctl.apply(json!({"method":"mute.set","muted":false}));
    gate.wait_full();
    let live = ctl.wait(|s| {
        s["transport"] == "playing" && s["playback"]["consumed_frames"].as_u64().unwrap_or(0) > 0
    });
    let preview = ctl.query(json!({"method":"diagnostics.preview"}));
    let diagnostic: Value =
        serde_json::from_str(preview["report"]["bytes"].as_str().unwrap()).unwrap();
    let command = record(ctl);
    for (pointer, replacement) in [
        ("/owner_id", json!("different-owner")),
        ("/session_id", json!("different-session")),
        ("/expected_revision", json!(0)),
        ("/payload/endpoint", json!("different-output")),
        (
            "/payload/action/record_exercised/expected_device_epoch",
            json!(epoch + 1),
        ),
        (
            "/payload/action/record_exercised/route",
            json!("direct_hardware"),
        ),
    ] {
        let mut invalid = record(ctl);
        *invalid.pointer_mut(pointer).unwrap() = replacement;
        let reply = ctl.send(&invalid);
        assert_eq!(reply["receipt"]["status"], "rejected", "{reply}");
    }
    let reply = ctl.settled(&command);
    assert_eq!(ctl.settled(&command), reply);
    let saved = &reply["receipt"]["result"]["value"];
    assert_eq!(saved["freshness"], "current");
    let fact = &saved["record"];
    assert_eq!(
        reply["receipt"]["result"]["kind"],
        "exercised_device_evidence"
    );
    assert_eq!(fact["level"], "exercised");
    assert_eq!(fact["device"]["format_sha256"], *key);
    assert_eq!(fact["exercise"]["method"], "alsa_client_estimate");
    assert_eq!(fact["exercise"]["underruns"], 0);
    assert!(fact["exercise"]["consumed_frames"].as_u64().unwrap() > 0);
    assert!(
        fact["exercise"]["consumed_frames"].as_u64()
            <= fact["exercise"]["submitted_frames"].as_u64()
    );
    assert_eq!(read(ctl, compare.clone()), *saved);
    assert_eq!(ctl.state()["revision"], live["revision"]);
    let prior = read(
        ctl,
        json!({"compare_opened":{"route":"system","format_sha256":key}}),
    );
    assert_eq!(prior["record"], *negotiated);

    let evidence_file = runtime.join("exercised-device-evidence.json");
    let initial_bytes = fs::read(&evidence_file).unwrap();
    assert!(!String::from_utf8_lossy(&initial_bytes).contains(&ctl.endpoint));
    assert!(!String::from_utf8_lossy(&initial_bytes).contains("acceptance-session"));
    let mut gate = gate;
    gate.release();
    ctl.wait(|s| s["transport"] == "idle");
    let captured = gate.finish();
    assert_eq!(captured, expected);
    let historical = read(ctl, compare.clone());
    assert_eq!(historical["record"], *fact);
    assert_eq!(historical["freshness"], "unknown");
    ctl.apply(json!({"method":"owner.shutdown"}));
    assert!(host.child.wait().unwrap().success());
    let mut restarted = Host::start_at(&config, runtime.clone());
    assert_eq!(read(&restarted.controller, compare.clone()), historical);
    assert!(restarted.controller.state()["session_id"].is_null());
    restarted
        .controller
        .apply(json!({"method":"owner.shutdown"}));
    assert!(restarted.child.wait().unwrap().success());

    let ledger = evidence_file;
    assert_eq!(fs::read(&ledger).unwrap(), initial_bytes);
    let mut changed: Value = serde_json::from_slice(&initial_bytes).unwrap();
    changed["records"][0]["device"]["environment_sha256"] = json!("1".repeat(64));
    let historical_bytes = serde_json::to_vec(&changed).unwrap();
    fs::write(&ledger, &historical_bytes).unwrap();
    let mut changed_host = Host::start_at(&config, runtime);
    let stale = read(&changed_host.controller, compare);
    assert_eq!(stale["reason"], "environment_changed");
    assert_eq!(stale["freshness"], "stale");
    assert_eq!(fs::read(&ledger).unwrap(), historical_bytes);
    changed_host
        .controller
        .apply(json!({"method":"owner.shutdown"}));
    assert!(changed_host.child.wait().unwrap().success());
    let result = json!({
        "running_build": diagnostic["running_build"],
        "opened": negotiated, "exercised": saved, "after_restart": historical,
        "after_environment_change": stale, "compared_pcm_bytes": captured.len(),
    });
    fs::write(
        dir.join("exercised-evidence-result.json"),
        serde_json::to_vec_pretty(&result).unwrap(),
    )
    .unwrap();
}

#[test]
fn live_driver_gain_query_refuses_a_system_route_and_stale_stream_without_changing_volume() {
    let dir = directory();
    let source = dir.join("gain.wav");
    wave(&source, 0, 8199);
    let (config, capture) = configuration(&dir);
    let host = Host::start(&config);
    let ctl = &host.controller;
    select_fixed(ctl);
    append_selected(ctl, &source);
    start(ctl);
    let before = ctl.wait(|s| s["playback"]["backend"]["client_format"].is_object());
    assert_eq!(before["muted"], true);
    let current = ctl.document(
        json!({"method":"devices.evidence","backend":"alsa","endpoint":ctl.endpoint,
        "action":{"observe_driver_gain":{
            "expected_epochs":before["epochs"],"expected_device_epoch":before["device_epoch"]
        }}}),
        None,
    );
    let rejected = ctl.send(&current);
    assert_eq!(rejected["receipt"]["status"], "rejected", "{rejected}");
    assert_eq!(
        rejected["receipt"]["error"]["code"], "CAPABILITY_UNSUPPORTED",
        "{rejected}"
    );
    let mut stale = current;
    stale["request_id"] = json!(ctl.id());
    stale["payload"]["action"]["observe_driver_gain"]["expected_epochs"]["stream"] =
        json!(before["epochs"]["stream"].as_u64().unwrap() + 1);
    assert_eq!(
        ctl.send(&stale)["receipt"]["error"]["code"],
        "STALE_SESSION"
    );
    let after = ctl.state();
    for key in [
        "epochs",
        "device_epoch",
        "revision",
        "muted",
        "output_consented",
        "software_gain_db",
        "output",
    ] {
        assert_eq!(before[key], after[key], "{key}");
    }
    assert_no_capture(&capture);
}
