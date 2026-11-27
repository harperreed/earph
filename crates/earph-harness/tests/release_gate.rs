// ABOUTME: Exercises the release evidence gate on fixture catalogs and the real catalog.
// ABOUTME: Proves that scoped, partial, missing, and dangling evidence never reads as a pass.
mod support;
use earph_harness::gate::evaluate;
use serde_json::{Value, json};
use std::{fs, path::Path, process::Command};

const RECORD: &str = "docs/evidence/unit/run.json";

/// Two first-release requirements and one deferred requirement, each with one scenario.
fn catalog(statuses: [&str; 4], evidence: [Value; 4]) -> Value {
    let decisions: Vec<String> = (1..=24).map(|n| format!("D{n:02}")).collect();
    let [r1, r2, s1, s2] = statuses;
    let [e1, e2, e3, e4] = evidence;
    let requirement = |id: &str, milestone: &str, scenario: &str, status: &str, evidence: Value| {
        json!({"id":id,"milestone":milestone,"acceptance_ids":[scenario],"decision_ids":decisions,
            "depends_on":[],"implementation_status":"implemented","verification_status":status,"evidence":evidence})
    };
    let scenario = |id: &str, milestone: &str, requirement: &str, status: &str, evidence: Value| json!({"id":id,"milestone":milestone,"requirement_ids":[requirement],"status":status,"evidence":evidence});
    json!({"schema_version":1,"q25":{"selection":"D","option_text":null},
        "requirements":[
            requirement("R-1","M1","AC-01",r1,e1),
            requirement("R-2","M4","AC-02",r2,e2),
            requirement("R-9","LATER","AC-09","not_run",json!([]))],
        "acceptance_scenarios":[
            scenario("AC-01","M1","R-1",s1,e3),
            scenario("AC-02","M4","R-2",s2,e4),
            scenario("AC-09","LATER","R-9","not_run",json!([]))]})
}

fn passing_record() -> Value {
    json!({"status":"pass","requirement_ids":["R-1","R-2"],"acceptance_ids":["AC-01","AC-02"]})
}

fn root_with(record: &Value) -> support::TestDir {
    let root = support::TestDir::new();
    let path = root.0.join(RECORD);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, serde_json::to_vec(record).unwrap()).unwrap();
    root
}

fn verified_root() -> support::TestDir {
    use earph_harness::sha256;
    let root = root_with(&passing_record());
    let git = |args: &[&str]| {
        let out = Command::new("git")
            .current_dir(&root.0)
            .args([
                "-c",
                "user.name=Qualification fixture",
                "-c",
                "user.email=fixture@example.invalid",
                "-c",
                "commit.gpgsign=false",
            ])
            .args(args)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8(out.stdout).unwrap()
    };
    let lock = b"# Release gate test fixture\n";
    fs::write(root.0.join("Cargo.lock"), lock).unwrap();
    git(&["init", "--quiet"]);
    git(&["add", "Cargo.lock"]);
    git(&["commit", "--quiet", "-m", "Record the test dependency lock"]);
    let commit = git(&["rev-parse", "HEAD"]);
    let path = root.0.join(RECORD);
    let observed = b"stereo playback completed\n";
    fs::write(path.with_file_name("observation.txt"), observed).unwrap();
    let mut record = passing_record();
    record.as_object_mut().unwrap().extend(json!({
        "schema_version": 1, "evidence_id": "release-gate-test",
        "commit": commit.trim(), "build_id": sha256(b"fixture build"),
        "dependency_lock_sha256": sha256(lock), "harness_version":"fixture 1",
        "environment":{"os":"linux","os_version":"test","architecture":"x86_64",
            "backend":"virtual","device_identity":"test sink","measurement_boundary":"engine_output"},
        "expected_result":"stereo playback completes","observed_result":"stereo playback completed",
        "started_at":"2026-11-26T10:00:00Z","finished_at":"2026-11-26T10:00:00.012Z",
        "command":["fixture","play"],"fixture_sha256":sha256(b"stereo"),"graph_sha256":null,
        "limitations":["No DSP graph was configured."],
        "artifacts":[{"path":"observation.txt","bytes":observed.len(),"sha256":sha256(observed)}]
    }).as_object().unwrap().clone());
    fs::write(path, serde_json::to_vec(&record).unwrap()).unwrap();
    root
}

#[test]
fn an_unverifiable_completion_claim_blocks_release() {
    let root = root_with(&passing_record());
    let (catalog, index) = all_pass();
    let report = gate(&root.0, &catalog, &index).unwrap();
    assert_eq!(
        report["release_ready"], false,
        "a pass label alone cannot prove the run"
    );
    assert!(
        report["evidence_validation"][RECORD]
            .as_str()
            .unwrap()
            .contains("commit")
    );
}

#[test]
fn a_physical_run_needs_its_boundary_and_actual_success() {
    let root = verified_root();
    let (catalog, index) = all_pass();
    let path = root.0.join(RECORD);
    let mut record: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    record["started_at"] = json!("2026-11-27T22:55:01.252081+00:00");
    record["finished_at"] = json!("2026-11-27T22:55:03.500000+00:00");
    record["environment"]["physical_output"] = json!(true);
    record["procedure"] = json!(["Submit the generated track and read the output observation"]);
    record["observed_result"] = json!({"status":"pass","dropped_frames":0,"muted":false});
    let evaluate = |run: &Value| {
        fs::write(&path, serde_json::to_vec(run).unwrap()).unwrap();
        gate(&root.0, &catalog, &index).unwrap()
    };
    assert_eq!(evaluate(&record)["release_ready"], true);
    for (pointer, replacement) in [
        ("/environment/os_version", Value::Null),
        ("/environment/measurement_boundary", Value::Null),
        ("/procedure", json!([])),
        ("/started_at", json!("2026-02-30T00:00:00Z")),
        ("/finished_at", json!("2026-11-26T00:00:00Z")),
        ("/observed_result", json!({"status":"fail"})),
        ("/observed_result", json!({"pass":false})),
        ("/observed_result", json!(false)),
        ("/dependency_lock_sha256", json!("0".repeat(64))),
        ("/graph_sha256", json!("missing")),
        ("/artifacts/0/path", json!("/outside/record")),
    ] {
        let mut changed = record.clone();
        *changed.pointer_mut(pointer).unwrap() = replacement;
        let report = evaluate(&changed);
        assert_eq!(report["release_ready"], false, "{pointer}");
        assert!(
            report["evidence_validation"][RECORD].is_string(),
            "{pointer}"
        );
    }
}

#[test]
fn an_exact_record_can_verify_an_id_alongside_an_older_claim() {
    let root = verified_root();
    let (mut catalog, mut index) = all_pass();
    let earlier = "docs/evidence/unit/earlier.json";
    fs::write(
        root.0.join(earlier),
        serde_json::to_vec(&passing_record()).unwrap(),
    )
    .unwrap();
    catalog["requirements"][0]["evidence"]
        .as_array_mut()
        .unwrap()
        .push(json!(earlier));
    index["links"]["R-1"]
        .as_array_mut()
        .unwrap()
        .push(json!({"record":earlier,"scope":"complete"}));
    let report = gate(&root.0, &catalog, &index).unwrap();
    assert_eq!(report["release_ready"], true);
    assert_eq!(report["summary"]["verified_requirements"], 2);
    assert_eq!(report["summary"]["verified_scenarios"], 2);
    assert!(report["evidence_validation"][earlier].is_string());
}

fn gate(root: &Path, catalog: &Value, index: &Value) -> Result<Value, String> {
    let report = evaluate(
        root,
        &serde_json::to_vec(catalog).unwrap(),
        &serde_json::to_vec(index).unwrap(),
    )?;
    Ok(serde_json::to_value(report).unwrap())
}

fn link(scope: &str) -> Value {
    json!([{"record":RECORD,"scope":scope}])
}

fn all_pass() -> (Value, Value) {
    let evidence = || json!(["evidence/unit/run.json"]);
    (
        catalog(
            ["pass"; 4],
            [evidence(), evidence(), evidence(), evidence()],
        ),
        json!({"schema_version":1,"gates":{},"links":{
            "R-1":link("complete"),"R-2":link("complete"),"AC-01":link("complete"),"AC-02":link("complete")}}),
    )
}

#[test]
fn complete_passing_records_for_every_first_release_entry_make_the_release_ready() {
    let root = verified_root();
    let (catalog, index) = all_pass();
    let report = gate(&root.0, &catalog, &index).unwrap();
    assert_eq!(report["release_ready"], true);
    assert_eq!(report["deferred"], json!(["R-9", "AC-09"]));
    assert_eq!(
        report["summary"]["requirements"],
        json!({"first_release":2,"pass":2,"partial":0,"not_run":0})
    );
    assert_eq!(
        report["requirements"][0]["evidence"][0],
        json!({"record":RECORD,"kind":"record","declared_scope":"complete","record_status":"pass","names_id":true,"counts_as_pass":true})
    );
}

#[test]
fn a_requirement_without_a_record_blocks_the_release_and_names_its_gate() {
    let root = root_with(&passing_record());
    let (mut catalog, mut index) = all_pass();
    catalog["requirements"][1]["verification_status"] = json!("not_run");
    catalog["requirements"][1]["evidence"] = json!([]);
    index["links"].as_object_mut().unwrap().remove("R-2");
    let ungated = gate(&root.0, &catalog, &index).unwrap_err();
    assert!(ungated.contains("R-2 has no passing evidence and declares no gate"));
    index["gates"] = json!({"R-2":["physical_setup","software_record"]});
    let report = gate(&root.0, &catalog, &index).unwrap();
    assert_eq!(report["release_ready"], false);
    let row = &report["requirements"][1];
    assert_eq!(
        (&row["id"], &row["status"], &row["evidence"]),
        (&json!("R-2"), &json!("not_run"), &json!([]))
    );
    assert_eq!(
        row["blocked_by"],
        json!(["physical_setup", "software_record"])
    );
    assert_eq!(
        report["summary"]["blocked_by"],
        json!({"software_record":1,"physical_setup":1})
    );
    index["gates"] = json!({"R-1":["legal"],"R-2":["signing"]});
    assert!(
        gate(&root.0, &catalog, &index)
            .unwrap_err()
            .contains("R-1 passes and still declares a gate")
    );
}

#[test]
fn a_partial_or_scoped_record_never_counts_as_a_pass() {
    let mut index = all_pass().1;
    index["links"]["R-2"] = link("scoped");
    index["gates"] = json!({"R-2":["software_record"]});
    let mut scoped_catalog = all_pass().0;
    scoped_catalog["requirements"][1]["verification_status"] = json!("partial");

    // A record that says pass stays partial evidence while the index declares it scoped.
    let root = root_with(&passing_record());
    let report = gate(&root.0, &scoped_catalog, &index).unwrap();
    assert_eq!(report["release_ready"], false);
    assert_eq!(report["requirements"][1]["status"], "partial");
    assert_eq!(
        report["requirements"][1]["evidence"][0]["counts_as_pass"],
        false
    );
    assert!(
        gate(&root.0, &all_pass().0, &index)
            .unwrap_err()
            .contains("R-2: catalog status pass, evidence supports partial")
    );

    // The index cannot declare complete scope for a record that does not say so itself.
    for record in [
        json!({"status":"partial","requirement_ids":["R-1","R-2"],"acceptance_ids":["AC-01","AC-02"]}),
        json!({"status":"pass_for_local_checkpoint","requirement_ids":["R-1","R-2"],"acceptance_ids":["AC-01","AC-02"]}),
        json!({"status":"pass","requirement_ids":["R-1"],"acceptance_ids":["AC-01","AC-02"]}),
        json!({"status":"pass","requirement_status":"partial","requirement_ids":["R-1","R-2"],"acceptance_ids":["AC-01","AC-02"]}),
        json!({"status":"pass","requirements":{"R-1":"pass","R-2":"partial"},"acceptance_ids":["AC-01","AC-02"]}),
        json!(["pass"]),
    ] {
        let root = root_with(&record);
        let (catalog, index) = all_pass();
        let error = gate(&root.0, &catalog, &index).unwrap_err();
        assert!(
            error.contains("R-2: index declares complete scope"),
            "{record}: {error}"
        );
    }
}

#[test]
fn test_sources_and_documents_are_references_and_never_evidence_of_a_run() {
    let root = root_with(&passing_record());
    fs::write(root.0.join("docs/notes.md"), "pass").unwrap();
    let (mut catalog, mut index) = all_pass();
    catalog["requirements"][1]["evidence"] = json!(["notes.md"]);
    catalog["requirements"][1]["verification_status"] = json!("not_run");
    index["links"]["R-2"] = json!([{"record":"docs/notes.md","scope":"scoped"}]);
    index["gates"] = json!({"R-2":["software_record"]});
    let report = gate(&root.0, &catalog, &index).unwrap();
    assert_eq!(report["requirements"][1]["status"], "not_run");
    assert_eq!(report["requirements"][1]["evidence"][0]["kind"], "document");
    index["links"]["R-2"][0]["scope"] = json!("complete");
    assert!(
        gate(&root.0, &catalog, &index)
            .unwrap_err()
            .contains("R-2: index declares complete scope")
    );
}

#[test]
fn dangling_escaping_and_duplicate_record_paths_fail() {
    let root = root_with(&passing_record());
    for (path, catalog_path, expected) in [
        (
            "docs/evidence/unit/absent.json",
            "evidence/unit/absent.json",
            "missing record",
        ),
        (
            "docs/../docs/evidence/unit/run.json",
            "docs/../docs/evidence/unit/run.json",
            "not a repository-relative path",
        ),
        (
            "evidence/unit/run.json",
            "evidence/unit/run.json",
            "not a repository-relative path",
        ),
    ] {
        let (mut catalog, mut index) = all_pass();
        catalog["requirements"][0]["evidence"] = json!([catalog_path]);
        index["links"]["R-1"][0]["record"] = json!(path);
        let error = gate(&root.0, &catalog, &index).unwrap_err();
        assert!(error.contains(expected), "{path}: {error}");
    }
    let (catalog, mut index) = all_pass();
    index["links"]["R-1"] =
        json!([{"record":RECORD,"scope":"complete"},{"record":RECORD,"scope":"scoped"}]);
    assert!(
        gate(&root.0, &catalog, &index)
            .unwrap_err()
            .contains("duplicate record")
    );
}

#[test]
fn a_scenario_without_a_record_blocks_the_release() {
    let root = root_with(&passing_record());
    let (mut catalog, mut index) = all_pass();
    catalog["acceptance_scenarios"][1]["status"] = json!("not_run");
    catalog["acceptance_scenarios"][1]["evidence"] = json!([]);
    index["links"].as_object_mut().unwrap().remove("AC-02");
    let report = gate(&root.0, &catalog, &index).unwrap();
    assert_eq!(report["release_ready"], false);
    assert_eq!(
        report["summary"]["requirements"]["pass"],
        report["summary"]["requirements"]["first_release"]
    );
    assert_eq!(report["scenarios"][1]["status"], "not_run");
    assert_eq!(
        report["scenarios"][1]["blocked_by"],
        json!(["software_record"])
    );
}

#[test]
fn catalog_evidence_lists_must_match_the_index_under_every_path_convention() {
    let root = root_with(&passing_record());
    fs::write(root.0.join("docs/notes.md"), "note").unwrap();
    let (mut catalog, mut index) = all_pass();
    catalog["requirements"][0]["evidence"] = json!(["docs/evidence/unit/run.json", "notes.md"]);
    let error = gate(&root.0, &catalog, &index).unwrap_err();
    assert!(
        error.contains("R-1: catalog evidence and index differ: docs/notes.md"),
        "{error}"
    );
    index["links"]["R-1"] =
        json!([{"record":RECORD,"scope":"complete"},{"record":"docs/notes.md","scope":"scoped"}]);
    gate(&root.0, &catalog, &index).unwrap();

    let (catalog, mut index) = all_pass();
    index["links"]["R-7"] = link("scoped");
    assert!(
        gate(&root.0, &catalog, &index)
            .unwrap_err()
            .contains("unknown catalog ID: R-7")
    );
    let (catalog, mut index) = all_pass();
    index["schema_version"] = json!(2);
    assert!(gate(&root.0, &catalog, &index).is_err());
    index = all_pass().1;
    index["links"]["R-1"][0]["outcome"] = json!("pass");
    assert!(gate(&root.0, &catalog, &index).is_err());
}

#[test]
fn a_stale_catalog_status_fails_the_consistency_check() {
    let root = root_with(&passing_record());
    let (mut catalog, index) = all_pass();
    catalog["acceptance_scenarios"][0]["status"] = json!("not_run");
    assert!(
        gate(&root.0, &catalog, &index)
            .unwrap_err()
            .contains("AC-01: catalog status not_run, evidence supports pass")
    );
}

fn harness(root: &Path, command: &str) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_earph-harness"))
        .args([command, "--catalog", "docs/requirements.json"])
        .args(["--index", "docs/evidence/index.json"])
        .current_dir(root)
        .output()
        .unwrap()
}

#[test]
fn command_exits_zero_only_for_a_ready_release() {
    let root = verified_root();
    let (catalog, index) = all_pass();
    let write = |catalog: &Value| {
        fs::write(
            root.0.join("docs/requirements.json"),
            serde_json::to_vec(catalog).unwrap(),
        )
        .unwrap();
    };
    write(&catalog);
    fs::write(
        root.0.join("docs/evidence/index.json"),
        serde_json::to_vec(&index).unwrap(),
    )
    .unwrap();
    let ready = harness(&root.0, "release-gate");
    assert_eq!(ready.status.code(), Some(0));
    assert!(String::from_utf8_lossy(&ready.stderr).contains("release gate: READY"));

    fs::write(
        root.0.join(RECORD).with_file_name("observation.txt"),
        "changed",
    )
    .unwrap();
    let changed = harness(&root.0, "release-gate");
    assert_eq!(changed.status.code(), Some(1));
    let result: Value = serde_json::from_slice(&changed.stdout).unwrap();
    assert!(
        result["evidence_validation"][RECORD]
            .as_str()
            .unwrap()
            .contains("observation.txt")
    );

    let mut stale = catalog.clone();
    stale["requirements"][0]["verification_status"] = json!("partial");
    write(&stale);
    for command in ["release-gate", "evidence-index-check"] {
        let output = harness(&root.0, command);
        assert_eq!(output.status.code(), Some(2));
        let result: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(result["status"], "fail");
    }
}

#[test]
fn real_catalog_is_consistent_and_reports_a_stable_evidence_verdict() {
    let root = Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../.."));
    let check = harness(root, "evidence-index-check");
    assert_eq!(
        check.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&check.stdout)
    );
    let result: Value = serde_json::from_slice(&check.stdout).unwrap();
    assert_eq!(result["status"], "pass");

    let first = harness(root, "release-gate");
    let second = harness(root, "release-gate");
    assert_eq!(first.status.code(), second.status.code());
    assert_eq!(first.stdout, second.stdout);
    assert_eq!(first.stderr, second.stderr);
    let report: Value = serde_json::from_slice(&first.stdout).unwrap();
    assert_eq!(report["summary"]["requirements"]["first_release"], 59);
    assert_eq!(report["summary"]["scenarios"]["first_release"], 41);
    assert_eq!(report["deferred"].as_array().unwrap().len(), 19);
    let catalog: Value =
        serde_json::from_slice(&fs::read(root.join("docs/requirements.json")).unwrap()).unwrap();
    let mut ready = true;
    for (report_key, catalog_key, status_key) in [
        ("requirements", "requirements", "verification_status"),
        ("scenarios", "acceptance_scenarios", "status"),
    ] {
        let reported = report[report_key].as_array().unwrap();
        let in_scope: Vec<_> = catalog[catalog_key]
            .as_array()
            .unwrap()
            .iter()
            .filter(|row| row["milestone"] != "LATER")
            .collect();
        assert_eq!(reported.len(), in_scope.len());
        for (actual, expected) in reported.iter().zip(in_scope) {
            assert_eq!(actual["id"], expected["id"]);
            assert_eq!(actual["status"], expected[status_key], "{}", actual["id"]);
            ready &= actual["evidence"].as_array().unwrap().iter().any(|e| {
                e["counts_as_pass"] == true
                    && report["evidence_validation"]
                        .get(e["record"].as_str().unwrap())
                        .is_none()
            });
        }
    }
    assert_eq!(report["release_ready"], ready);
    assert_eq!(first.status.code(), Some(if ready { 0 } else { 1 }));
    for row in report["requirements"].as_array().unwrap() {
        assert_eq!(
            row["status"] == "pass",
            row["blocked_by"].as_array().unwrap().is_empty(),
            "{}",
            row["id"]
        );
    }
    let summary = String::from_utf8(first.stderr).unwrap();
    let verdict = if ready { "READY" } else { "NOT READY" };
    assert_eq!(
        summary.lines().next().unwrap(),
        format!("release gate: {verdict}")
    );
}
