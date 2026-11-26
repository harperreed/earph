// ABOUTME: Checks saved profile format negotiation through real local owner requests.
// ABOUTME: Measures explicit rate and width conversion and failed reopen on private ALSA files.
use super::*;

#[test]
fn executable_profile_requires_its_authored_conversion_before_opening_the_exact_target() {
    profile_exact_output_case(false);
}

#[test]
fn executable_profile_exact_reopen_failure_leaves_the_prior_configuration_muted() {
    profile_exact_output_case(true);
}

fn profile_exact_output_case(fail_reopen: bool) {
    let dir = directory();
    let file = dir.join("source.wav");
    wave(&file, 0, 4102);
    let (config, capture) = configuration(&dir);
    let mut host = Host::start(&config);
    let ctl = &host.controller;
    select_output(ctl, "software", "compatible_conversion");
    consent(ctl);
    let target = json!({"sample_rate_hz":44100,"channels":"stereo","representation":"signed16"});
    let draft = json!({"name":"Exact output","source_policy":"local_file","fidelity":"compatible_conversion",
        "output":{"backend":"alsa","route":"system","device_id":"acceptance-output","manual_setup":null,"exact_pcm_target":target},
        "volume":{"mode":"software","software_cap_millidecibels":-10000,"hardware_cap_millidecibels":null},
        "latency":{"mode":"balanced","max_resident_bytes":268435456,"max_preparation_bytes":268435456,"max_latency_frames":null},"corrections":[]});
    let mut src = graph_fixtures::src_roundtrip();
    let nodes = src["nodes"].as_array_mut().unwrap();
    nodes.remove(2);
    nodes[2]["format"]["sample_rate_hz"] = json!(44100);
    src["edges"] = json!([{"from":"in","to":"down","from_port":0,"to_port":0},{"from":"down","to":"out","from_port":0,"to_port":0}]);
    let save = |id: &str, draft: &Value, graph: Value, explicit_width: bool| {
        let mut processing =
            json!({"kind":"float64","quantization":"round_ties_away_saturate_no_dither"});
        if explicit_width {
            processing["output_representation"] = json!("signed16");
        }
        let doc = ctl.document(
            json!({"method":"profiles.create","id":id,"draft":draft,"graph":{
            "graph":graph,"processing":processing}}),
            None,
        );
        ctl.settled(&doc)["receipt"]["result"]["value"]["profile_sha256"].clone()
    };
    let mismatch = save("unconverted", &draft, delay_gain_graph(0, 0.5), false);
    let mut width_draft = draft.clone();
    width_draft["output"]["exact_pcm_target"]["sample_rate_hz"] = json!(48000);
    let width = save("width-only", &width_draft, delay_gain_graph(0, 0.5), false);
    fs::write(
        dir.join("converted-graph.json"),
        serde_json::to_vec_pretty(&src).unwrap(),
    )
    .unwrap();
    let matching = save("converted", &draft, src, true);
    let previous = if fail_reopen {
        let mut old_draft = draft.clone();
        old_draft["output"]
            .as_object_mut()
            .unwrap()
            .remove("exact_pcm_target");
        let doc = ctl.document(json!({"method":"profiles.create","id":"prior","draft":old_draft,"graph":{
            "graph":delay_gain_graph(0,0.5),"processing":{"kind":"float64","quantization":"round_ties_away_saturate_no_dither"}}}),None);
        Some(ctl.settled(&doc)["receipt"]["result"]["value"]["profile_sha256"].clone())
    } else {
        None
    };
    let saved = ctl.query(json!({"method":"profiles.get","id":"converted"}));
    assert_eq!(saved["profile"]["output"]["exact_pcm_target"], target);
    append_selected(ctl, &file);
    start(ctl);
    ctl.wait(|s| s["transport"] == "buffering");
    let prepare = |id: &str, hash: &Value| {
        ctl.document(json!({"method":"profiles.prepare","id":id,"expected_profile_revision":1,"profile_sha256":hash}),None)
    };
    if let Some(hash) = &previous {
        let preview = ctl.settled(&prepare("prior", hash));
        let result = &preview["receipt"]["result"]["value"];
        let old=ctl.document(json!({"method":"profiles.apply","id":"prior","expected_profile_revision":1,"profile_sha256":hash,"token":result["token"],"graph_hash":result["preview"]["graph_hash"]}),None);
        ctl.settled(&old);
        ctl.apply(
            json!({"method":"output.consent","device_id":"acceptance-output","profile_id":"prior"}),
        );
    }
    let width_refused = ctl.terminal(&prepare("width-only", &width));
    assert_eq!(
        width_refused["receipt"]["error"]["code"], "FORMAT_UNSUPPORTED",
        "{width_refused}"
    );
    assert!(
        width_refused["receipt"]["error"]["message"]
            .as_str()
            .unwrap()
            .contains("sample representation")
    );
    let refused = ctl.terminal(&prepare("unconverted", &mismatch));
    assert_eq!(
        refused["receipt"]["error"]["code"], "FORMAT_UNSUPPORTED",
        "{refused}"
    );
    assert!(
        refused["receipt"]["error"]["message"]
            .as_str()
            .unwrap()
            .contains("sample rate")
    );
    assert_eq!(
        ctl.state()["configured_profile"]["id"].as_str(),
        previous.as_ref().map(|_| "prior")
    );
    let ok = ctl.settled(&prepare("converted", &matching));
    let ready = &ok["receipt"]["result"]["value"];
    assert_eq!(ready["preview"]["native_output_format"], target);
    assert_eq!(
        ready["preview"]["backend"]["client_format"]["sample_rate_hz"],
        48000.0
    );
    let apply = ctl.document(json!({"method":"profiles.apply","id":"converted","expected_profile_revision":1,"profile_sha256":matching,"token":ready["token"],"graph_hash":ready["preview"]["graph_hash"]}),None);
    let before = ctl.state();
    if fail_reopen {
        // Withdraw only this test's ALSA definition while the original handle is still open.
        fs::write(&config, "pcm.null { type null }\n").unwrap();
        fs::File::open(&config)
            .unwrap()
            .set_modified(SystemTime::now() + Duration::from_secs(2))
            .unwrap();
        let rejected = ctl.terminal(&apply);
        assert_eq!(rejected["receipt"]["status"], "failed", "{rejected}");
        assert!(rejected["receipt"]["error"]["code"].is_string());
        let failed = ctl.state();
        assert_eq!(failed["muted"], true);
        assert_eq!(failed["output_consented"], false);
        assert_eq!(failed["transport"], "failed");
        assert_eq!(failed["configured_profile"]["id"], "prior");
        assert_eq!(failed["software_gain_db"], before["software_gain_db"]);
        assert_eq!(
            failed["device_epoch"].as_u64().unwrap(),
            before["device_epoch"].as_u64().unwrap() + 1
        );
        assert!(failed["epochs"]["stream"].as_u64() > before["epochs"]["stream"].as_u64());
        let graph = ctl.query(json!({"method":"graph.inspect"}));
        assert!(graph["active"].is_null());
        assert_eq!(graph["recovery_required"], true);
        let record = ctl.document(json!({"method":"devices.evidence","backend":"alsa","endpoint":ctl.endpoint,
            "action":{"record_opened":{"route":"system","expected_device_epoch":failed["device_epoch"]}}}),None);
        let closed = ctl.send(&record);
        assert_eq!(
            closed["receipt"]["error"]["code"], "DEVICE_UNAVAILABLE",
            "{closed}"
        );
        assert_no_capture(&capture);
        println!(
            "{}",
            json!({"result":"refused_reopen","receipt":rejected["receipt"]["error"],
            "transport":failed["transport"],"muted":failed["muted"],"output_consented":failed["output_consented"],
            "retained_profile":failed["configured_profile"]["id"],"opened_evidence":closed["receipt"]["error"]["code"],
            "previous_epochs":before["epochs"],"next_epochs":failed["epochs"]})
        );
        ctl.apply(json!({"method":"owner.shutdown"}));
        assert!(host.child.wait().unwrap().success());
        return;
    }
    ctl.settled(&apply);
    let st = ctl.state();
    assert_eq!(st["configured_profile"]["id"], "converted");
    assert_eq!(st["device_epoch"], before["device_epoch"]);
    assert!(st["epochs"]["stream"].as_u64() > before["epochs"]["stream"].as_u64());
    assert_eq!(st["playback"]["source_position_frames"], 0);
    assert_eq!(st["playback"]["submitted_frames"], 0);
    assert_eq!(
        st["playback"]["backend"]["client_format"]["sample_rate_hz"],
        44100.0
    );
    assert_eq!(
        st["playback"]["backend"]["client_format"]["representation"],
        "signed16"
    );
    assert_eq!(
        st["playback"]["backend"]["client_format"]["bytes_per_frame"],
        4
    );
    assert!(st["playback"]["backend"]["device_format"].is_null());
    assert_eq!(st["muted"], true);
    assert_eq!(st["output_consented"], false);
    assert_no_capture(&capture);
    ctl.apply(
        json!({"method":"output.consent","device_id":"acceptance-output","profile_id":"converted"}),
    );
    ctl.apply(json!({"method":"mute.set","muted":false}));
    let done = ctl.wait(|s| s["transport"] == "idle" || s["transport"] == "failed");
    assert!(done["error"].is_null(), "{done}");
    ctl.apply(json!({"method":"owner.shutdown"}));
    assert!(host.child.wait().unwrap().success());
    let pcm = fs::read(capture).unwrap();
    assert_eq!(
        pcm.len() as u64,
        done["playback"]["submitted_frames"].as_u64().unwrap() * 4
    );
    assert!(pcm.iter().any(|s| *s != 0));
    println!(
        "{}",
        json!({"result":"applied_then_played","requested":target,"prior_client":ready["preview"]["backend"]["client_format"],
        "opened_client":st["playback"]["backend"]["client_format"],"opened_device":st["playback"]["backend"]["device_format"],
        "refused_rate":refused["receipt"]["error"],"refused_width":width_refused["receipt"]["error"],
        "muted_after_apply":st["muted"],"consent_after_apply":st["output_consented"],"source_frames":4102,
        "gain_db":st["software_gain_db"],"ramp_frames":st["gain_ramp_frames"],"fixture":dir.file_name().unwrap().to_string_lossy(),
        "submitted_frames":done["playback"]["submitted_frames"],"capture_bytes":pcm.len(),
        "capture_sha256":<sha2::Sha256 as sha2::Digest>::digest(&pcm).iter().map(|b|format!("{b:02x}")).collect::<String>()})
    );
}
