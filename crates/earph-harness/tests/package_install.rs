// ABOUTME: Exercises install, upgrade, rollback, uninstall, and recovery on real package fixtures.
// ABOUTME: Works only inside private test directories and real child processes.
#![cfg(all(target_os = "linux", target_arch = "x86_64"))]
use earph_harness::{
    package::{
        self, Product,
        install::{self, Action, Options},
    },
    sha256,
};
use std::{
    collections::BTreeMap,
    env, fs,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::Duration,
};
#[path = "support/package_fixture.rs"]
mod package_fixture;
mod support;

const PLAIN: Options = Options {
    dry_run: false,
    stop_owner: false,
    runtime: None,
};

/// Builds a verified package whose engine bytes follow `engine` for the given final prefix.
fn package(root: &Path, prefix: &Path, name: &str, engine: Option<Product>) -> PathBuf {
    let inputs = root.join(format!("{name}-inputs"));
    fs::create_dir(&inputs).unwrap();
    let mut request = package_fixture::request(&inputs);
    request.credential_helper = package_fixture::product(&inputs, &format!("{name}-helper"));
    request.engine = engine.unwrap_or_else(|| package_fixture::product(&inputs, name));
    request.linux_final_prefix = Some(prefix.to_str().unwrap().into());
    let output = root.join(name);
    package::build(&request, &output).unwrap();
    output
}

fn prefix(root: &Path) -> PathBuf {
    let prefix = root.join("prefix");
    fs::create_dir(&prefix).unwrap();
    prefix
}

fn run(action: Action, prefix: &Path, options: &Options) -> Result<serde_json::Value, String> {
    install::run(action, prefix, options, &mut |_| {})
}

/// Lists every file under `root` with its digest, except the installer's empty lock file.
fn tree(root: &Path) -> BTreeMap<PathBuf, String> {
    let mut files = BTreeMap::new();
    let mut pending = vec![root.to_path_buf()];
    while let Some(directory) = pending.pop() {
        for entry in fs::read_dir(directory).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                pending.push(path);
            } else if !path.ends_with(".earph-install/lock") {
                let name = path.strip_prefix(root).unwrap().to_path_buf();
                files.insert(name, sha256(&fs::read(path).unwrap()));
            }
        }
    }
    files
}

fn retained(prefix: &Path) -> Vec<PathBuf> {
    let mut found: Vec<_> = fs::read_dir(prefix.join(".earph-install/retained"))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect();
    found.sort();
    found
}

#[test]
fn install_upgrade_rollback_and_uninstall_keep_prior_versions_and_user_files() {
    let root = support::TestDir::new();
    let home = fs::canonicalize(&root.0).unwrap();
    let prefix = prefix(&home);
    let (v1, v2) = (
        package(&home, &prefix, "v1", None),
        package(&home, &prefix, "v2", None),
    );
    let (source1, source2) = (tree(&v1), tree(&v2));
    let engine = Path::new("bin/earph-engine");
    let helper = Path::new("bin/earph-credential-helper");
    assert_ne!(source1[helper], source2[helper]);
    assert_ne!(source1[engine], source2[engine]);
    let dry = Options {
        dry_run: true,
        ..PLAIN
    };

    let planned = run(Action::Install(&v1), &prefix, &dry).unwrap();
    assert_eq!(planned["status"], "planned");
    assert!(!planned["plan"].as_array().unwrap().is_empty());
    assert!(tree(&prefix).is_empty());
    assert!(run(Action::Upgrade(&v1), &prefix, &PLAIN).is_err());
    assert!(run(Action::Rollback, &prefix, &PLAIN).is_err());
    assert!(run(Action::Uninstall, &prefix, &PLAIN).is_err());

    run(Action::Install(&v1), &prefix, &PLAIN).unwrap();
    let installed = tree(&prefix);
    for (name, hash) in source1.iter().filter(|(name, _)| *name != "package.json") {
        assert_eq!(&installed[name], hash, "{name:?}");
    }
    assert_eq!(
        installed[Path::new(".earph-install/current.json")],
        source1[Path::new("package.json")]
    );
    assert!(installed.contains_key(Path::new(".earph-install/directories.json")));
    assert_eq!(installed.len(), source1.len() + 1);
    assert_eq!(tree(&v1), source1);
    assert!(run(Action::Install(&v2), &prefix, &PLAIN).is_err());
    assert_eq!(tree(&prefix), installed);

    let user_files = ["bin/other-tool", "user-data.json", "runtime/owner.lock"];
    for name in user_files {
        fs::create_dir_all(prefix.join(name).parent().unwrap()).unwrap();
        fs::write(prefix.join(name), name).unwrap();
    }
    run(Action::Upgrade(&v2), &prefix, &PLAIN).unwrap();
    assert_eq!(tree(&prefix)[engine], source2[engine]);
    assert_eq!(tree(&prefix)[helper], source2[helper]);
    let kept = retained(&prefix);
    assert_eq!(kept.len(), 1);
    assert_eq!(tree(&kept[0]), source1);
    package::verify(&kept[0]).unwrap();

    let restored = run(Action::Rollback, &prefix, &PLAIN).unwrap();
    assert_eq!(restored["status"], "pass");
    assert_eq!(tree(&prefix)[engine], source1[engine]);
    assert_eq!(tree(&prefix)[helper], source1[helper]);
    let kept = retained(&prefix);
    assert_eq!(kept.len(), 1);
    assert_eq!(tree(&kept[0]), source2);

    let before = tree(&prefix);
    assert_eq!(
        run(Action::Uninstall, &prefix, &dry).unwrap()["status"],
        "planned"
    );
    assert_eq!(tree(&prefix), before);
    let removed = run(Action::Uninstall, &prefix, &PLAIN).unwrap();
    let after = tree(&prefix);
    for name in source1.keys().filter(|name| *name != "package.json") {
        assert!(!after.contains_key(name), "{name:?}");
    }
    for name in user_files {
        assert_eq!(fs::read(prefix.join(name)).unwrap(), name.as_bytes());
    }
    assert!(!prefix.join(".earph-install/current.json").exists());
    assert!(!prefix.join("share").exists());
    assert_eq!(tree(&retained(&prefix)[0]), source2);
    let left: Vec<String> = serde_json::from_value(removed["left"].clone()).unwrap();
    assert!(left.contains(&prefix.join("bin").to_str().unwrap().to_owned()));
    assert!(left.contains(&kept[0].to_str().unwrap().to_owned()));
}

#[test]
fn corrupted_packages_conflicts_and_changed_retained_copies_change_nothing() {
    let root = support::TestDir::new();
    let home = fs::canonicalize(&root.0).unwrap();
    let prefix = prefix(&home);
    let (v1, v2) = (
        package(&home, &prefix, "v1", None),
        package(&home, &prefix, "v2", None),
    );
    let engine = v2.join("bin/earph-engine");
    let genuine = fs::read(&engine).unwrap();
    let mut corrupted = genuine.clone();
    *corrupted.last_mut().unwrap() ^= 1;
    fs::write(&engine, &corrupted).unwrap();
    let error = run(Action::Install(&v2), &prefix, &PLAIN).unwrap_err();
    assert!(error.contains("bin/earph-engine"), "{error}");
    assert!(tree(&prefix).is_empty());

    fs::create_dir(prefix.join("bin")).unwrap();
    fs::write(prefix.join("bin/earph"), b"another program").unwrap();
    let error = run(Action::Install(&v1), &prefix, &PLAIN).unwrap_err();
    assert!(error.contains("bin/earph"), "{error}");
    assert_eq!(tree(&prefix).len(), 1);
    fs::remove_file(prefix.join("bin/earph")).unwrap();

    let elsewhere = package(&home, &home.join("elsewhere"), "moved", None);
    assert!(run(Action::Install(&elsewhere), &prefix, &PLAIN).is_err());

    run(Action::Install(&v1), &prefix, &PLAIN).unwrap();
    let installed = tree(&prefix);
    assert!(run(Action::Upgrade(&v2), &prefix, &PLAIN).is_err());
    assert_eq!(tree(&prefix), installed);

    fs::write(&engine, &genuine).unwrap();
    run(Action::Upgrade(&v2), &prefix, &PLAIN).unwrap();
    let kept = retained(&prefix).remove(0).join("bin/earph-engine");
    let original = fs::read(&kept).unwrap();
    fs::write(&kept, b"changed").unwrap();
    let upgraded = tree(&prefix);
    assert!(run(Action::Rollback, &prefix, &PLAIN).is_err());
    assert_eq!(tree(&prefix), upgraded);
    fs::write(&kept, original).unwrap();
    run(Action::Rollback, &prefix, &PLAIN).unwrap();
}

struct KillOnDrop(std::process::Child);
impl Drop for KillOnDrop {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// Runs inside a child test process: performs one action and holds at a counted step.
#[test]
fn child_runs_one_action() {
    let Ok(action) = env::var("EARPH_TEST_ACTION") else {
        return;
    };
    let package = env::var_os("EARPH_TEST_PACKAGE").map(PathBuf::from);
    let prefix = PathBuf::from(env::var_os("EARPH_TEST_PREFIX").unwrap());
    let stop_at: usize = env::var("EARPH_TEST_STEP").unwrap().parse().unwrap();
    let hold = PathBuf::from(env::var_os("EARPH_TEST_HOLD").unwrap());
    let action = match (action.as_str(), &package) {
        ("install", Some(package)) => Action::Install(package),
        ("upgrade", Some(package)) => Action::Upgrade(package),
        ("rollback", _) => Action::Rollback,
        ("uninstall", _) => Action::Uninstall,
        _ => Action::Recover,
    };
    let mut count = 0;
    install::run(action, &prefix, &PLAIN, &mut |_| {
        count += 1;
        if count != stop_at {
            return;
        }
        fs::write(hold.join("reached"), b"").unwrap();
        while !hold.join("go").exists() {
            std::thread::sleep(Duration::from_millis(10));
        }
    })
    .unwrap();
    if let Some(total) = env::var_os("EARPH_TEST_COUNT") {
        fs::write(total, count.to_string()).unwrap();
    }
}

/// Names the directory where a child of this prefix reports that it holds at its step.
fn hold(prefix: &Path) -> PathBuf {
    let directory = prefix.with_extension("hold");
    fs::create_dir_all(&directory).unwrap();
    directory
}

fn child(action: &str, package: Option<&Path>, prefix: &Path, step: usize) -> Command {
    let mut child = Command::new(env::current_exe().unwrap());
    child
        .args(["--exact", "child_runs_one_action"])
        .env("EARPH_TEST_HOLD", hold(prefix))
        .env("EARPH_TEST_ACTION", action)
        .env("EARPH_TEST_PREFIX", prefix)
        .env("EARPH_TEST_STEP", step.to_string())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    if let Some(package) = package {
        child.env("EARPH_TEST_PACKAGE", package);
    }
    child
}

/// Kills the action with SIGKILL just before step `step`. Returns false when the action
/// finished first.
fn killed(action: &str, package: Option<&Path>, prefix: &Path, step: usize) -> bool {
    let reached = hold(prefix).join("reached");
    let mut running = KillOnDrop(child(action, package, prefix, step).spawn().unwrap());
    loop {
        if reached.exists() {
            running.0.kill().unwrap();
            running.0.wait().unwrap();
            fs::remove_file(&reached).unwrap();
            return true;
        }
        if let Some(status) = running.0.try_wait().unwrap() {
            assert!(status.success(), "{action} step {step}");
            return false;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
}

fn interrupted(prefix: &Path) -> bool {
    prefix.join(".earph-install/transaction.json").exists()
}

/// Runs the action to its end in a child and returns its number of steps.
fn steps(action: &str, package: Option<&Path>, prefix: &Path, home: &Path) -> usize {
    let total = home.join(format!("{action}-steps"));
    let mut counted = child(action, package, prefix, 0);
    assert!(
        counted
            .env("EARPH_TEST_COUNT", &total)
            .status()
            .unwrap()
            .success()
    );
    fs::read_to_string(total).unwrap().parse().unwrap()
}

/// Kills the action at its first steps, at every twentieth step, and at each of its last steps.
/// Recovery must restore the earlier state exactly, or finish an action that had reached its
/// commit; `inverse` then reverts it. The action is not left applied.
fn kill_across_phases(
    action: &str,
    package: Option<&Path>,
    prefix: &Path,
    home: &Path,
    inverse: fn() -> Action<'static>,
) {
    let total = steps(action, package, prefix, home);
    run(inverse(), prefix, &PLAIN).unwrap();
    let mut baseline = tree(prefix);
    let mut finished = 0;
    for step in (1..=total).filter(|n| *n <= 2 || n % 20 == 0 || n + 5 > total) {
        assert!(
            killed(action, package, prefix, step),
            "{action} step {step}"
        );
        if interrupted(prefix) {
            for refused in [Action::Rollback, Action::Uninstall] {
                let error = run(refused, prefix, &PLAIN).unwrap_err();
                assert!(error.contains("package-recover"), "{error}");
            }
            run(Action::Recover, prefix, &PLAIN).unwrap();
        }
        assert!(run(Action::Recover, prefix, &PLAIN).is_err());
        if tree(prefix) != baseline {
            finished += 1;
            run(inverse(), prefix, &PLAIN).unwrap();
            baseline = tree(prefix);
        }
    }
    assert!((1..6).contains(&finished), "{action} finished {finished}");
}

#[test]
fn killed_changes_recover_across_every_phase() {
    let root = support::TestDir::new();
    let home = fs::canonicalize(&root.0).unwrap();
    let prefix = prefix(&home);
    let (v1, v2) = (
        package(&home, &prefix, "v1", None),
        package(&home, &prefix, "v2", None),
    );
    assert!(run(Action::Recover, &prefix, &PLAIN).is_err());
    kill_across_phases("install", Some(&v1), &prefix, &home, || Action::Uninstall);
    run(Action::Install(&v1), &prefix, &PLAIN).unwrap();
    kill_across_phases("upgrade", Some(&v2), &prefix, &home, || Action::Rollback);
    run(Action::Upgrade(&v2), &prefix, &PLAIN).unwrap();
    kill_across_phases("rollback", None, &prefix, &home, || Action::Rollback);

    let total = steps("uninstall", None, &prefix, &home);
    for step in (1..=total).filter(|n| n % 8 == 1) {
        run(Action::Install(&v1), &prefix, &PLAIN).unwrap();
        assert!(killed("uninstall", None, &prefix, step));
        if interrupted(&prefix) {
            let error = run(Action::Install(&v1), &prefix, &PLAIN).unwrap_err();
            assert!(error.contains("package-recover"), "{error}");
            let finished = run(Action::Recover, &prefix, &PLAIN).unwrap();
            assert_eq!(finished["completed"], "uninstall");
            assert!(!prefix.join("bin").exists() && !prefix.join("share").exists());
        } else {
            run(Action::Uninstall, &prefix, &PLAIN).unwrap();
        }
    }
}

fn copy_tree(from: &Path, to: &Path) {
    fs::create_dir(to).unwrap();
    for entry in fs::read_dir(from).unwrap() {
        let (path, target) = (
            entry.as_ref().unwrap().path(),
            to.join(entry.unwrap().file_name()),
        );
        if path.is_dir() {
            copy_tree(&path, &target);
        } else {
            fs::copy(&path, &target).unwrap();
        }
    }
}

#[test]
fn recovery_killed_at_every_step_finishes_on_the_next_run() {
    let root = support::TestDir::new();
    let home = fs::canonicalize(&root.0).unwrap();
    let prefix = prefix(&home);
    let (v1, v2) = (
        package(&home, &prefix, "v1", None),
        package(&home, &prefix, "v2", None),
    );
    run(Action::Install(&v1), &prefix, &PLAIN).unwrap();
    let installed = tree(&prefix);
    // Steps 20, 50, and 80 of this upgrade fall in its stage, retain, and activate phases.
    for (interrupted_at, least) in [(20, 15), (50, 30), (80, 60)] {
        assert!(killed("upgrade", Some(&v2), &prefix, interrupted_at));
        let mut step = 1;
        loop {
            let copy = home.join(format!("copy-{interrupted_at}-{step}"));
            copy_tree(&prefix, &copy);
            let was_killed = killed("recover", None, &copy, step);
            if was_killed && interrupted(&copy) {
                let rerun = run(Action::Recover, &copy, &PLAIN).unwrap();
                assert_eq!(rerun["undone"], "upgrade");
            }
            assert!(run(Action::Recover, &copy, &PLAIN).is_err());
            assert_eq!(tree(&copy), installed, "{interrupted_at} {step}");
            if !was_killed {
                break;
            }
            step += 1;
        }
        assert!(step > least, "{interrupted_at}: {step}");
        run(Action::Recover, &prefix, &PLAIN).unwrap();
        assert_eq!(tree(&prefix), installed);
    }
}

#[test]
fn recovery_reports_a_preexisting_edit_and_resumes_only_after_operator_resolution() {
    let root = support::TestDir::new();
    let home = fs::canonicalize(&root.0).unwrap();
    let prefix = prefix(&home);
    let (v1, v2) = (
        package(&home, &prefix, "v1", None),
        package(&home, &prefix, "v2", None),
    );
    run(Action::Install(&v1), &prefix, &PLAIN).unwrap();
    fs::write(prefix.join("share/earph/LICENSE"), b"edited by the user").unwrap();
    assert!(killed("upgrade", Some(&v2), &prefix, 80));
    let interrupted = tree(&prefix);
    let error = run(Action::Recover, &prefix, &PLAIN).unwrap_err();
    assert!(error.contains("share/earph/LICENSE"), "{error}");
    assert_eq!(tree(&prefix), interrupted);
    let kept = retained(&prefix).pop().unwrap().join("share/earph/LICENSE");
    assert_eq!(fs::read(&kept).unwrap(), b"edited by the user");
    fs::copy(v1.join("share/earph/LICENSE"), &kept).unwrap();
    run(Action::Recover, &prefix, &PLAIN).unwrap();
    let restored = tree(&prefix);
    assert!(run(Action::Recover, &prefix, &PLAIN).is_err());
    assert_eq!(tree(&prefix), restored);
}

#[test]
fn symlinked_directories_are_refused_before_any_change() {
    let root = support::TestDir::new();
    let home = fs::canonicalize(&root.0).unwrap();
    let prefix = prefix(&home);
    let (v1, v2) = (
        package(&home, &prefix, "v1", None),
        package(&home, &prefix, "v2", None),
    );
    run(Action::Install(&v1), &prefix, &PLAIN).unwrap();
    let outside = home.join("outside");
    fs::create_dir(&outside).unwrap();
    let link = |name: &str| {
        fs::rename(prefix.join(name), outside.join("moved")).unwrap();
        std::os::unix::fs::symlink(outside.join("moved"), prefix.join(name)).unwrap();
    };
    let unlink = |name: &str| {
        fs::remove_file(prefix.join(name)).unwrap();
        fs::rename(outside.join("moved"), prefix.join(name)).unwrap();
    };
    link("share/earph");
    let (inside, moved) = (tree(&prefix), tree(&outside));
    for action in [Action::Upgrade(&v2), Action::Uninstall] {
        let error = run(action, &prefix, &PLAIN).unwrap_err();
        assert!(error.contains("symlink"), "{error}");
        assert!(!interrupted(&prefix));
        assert_eq!(
            (tree(&prefix), tree(&outside)),
            (inside.clone(), moved.clone())
        );
    }
    unlink("share/earph");

    let installed = tree(&prefix);
    assert!(killed("upgrade", Some(&v2), &prefix, 80));
    link("bin");
    let (inside, moved) = (tree(&prefix), tree(&outside));
    let error = run(Action::Recover, &prefix, &PLAIN).unwrap_err();
    assert!(error.contains("symlink"), "{error}");
    assert_eq!((tree(&prefix), tree(&outside)), (inside, moved));
    unlink("bin");
    run(Action::Recover, &prefix, &PLAIN).unwrap();
    assert_eq!(tree(&prefix), installed);
}

#[test]
fn a_second_command_refuses_while_the_first_holds_the_lock() {
    let root = support::TestDir::new();
    let home = fs::canonicalize(&root.0).unwrap();
    let prefix = prefix(&home);
    let (v1, v2) = (
        package(&home, &prefix, "v1", None),
        package(&home, &prefix, "v2", None),
    );
    run(Action::Install(&v1), &prefix, &PLAIN).unwrap();
    let hold = hold(&prefix);
    let mut first = KillOnDrop(child("upgrade", Some(&v2), &prefix, 80).spawn().unwrap());
    while !hold.join("reached").exists() {
        assert!(first.0.try_wait().unwrap().is_none());
        std::thread::sleep(Duration::from_millis(10));
    }
    let held = tree(&prefix);
    for action in [
        Action::Recover,
        Action::Upgrade(&v2),
        Action::Rollback,
        Action::Uninstall,
    ] {
        let error = run(action, &prefix, &PLAIN).unwrap_err();
        assert!(
            error.contains("another package command is running"),
            "{error}"
        );
        assert_eq!(tree(&prefix), held);
    }
    fs::write(hold.join("go"), b"").unwrap();
    assert!(first.0.wait().unwrap().success());
    assert_eq!(
        tree(&prefix)[Path::new("bin/earph-engine")],
        tree(&v2)[Path::new("bin/earph-engine")]
    );
    run(Action::Rollback, &prefix, &PLAIN).unwrap();
}

#[test]
fn tampered_state_files_cannot_widen_a_change() {
    let root = support::TestDir::new();
    let home = fs::canonicalize(&root.0).unwrap();
    let prefix = prefix(&home);
    let (v1, v2) = (
        package(&home, &prefix, "v1", None),
        package(&home, &prefix, "v2", None),
    );
    run(Action::Install(&v1), &prefix, &PLAIN).unwrap();
    let installed = tree(&prefix);
    let state = prefix.join(".earph-install");
    let edit = |name: &str, change: &dyn Fn(&mut serde_json::Value)| {
        let original = fs::read(state.join(name)).unwrap();
        let mut value = serde_json::from_slice(&original).unwrap();
        change(&mut value);
        fs::write(state.join(name), serde_json::to_vec(&value).unwrap()).unwrap();
        original
    };

    fs::write(prefix.join("user-data.json"), b"mine").unwrap();
    let original = edit("current.json", &|manifest| {
        let mut entry = manifest["files"][0].clone();
        entry["path"] = "user-data.json".into();
        manifest["files"].as_array_mut().unwrap().push(entry);
    });
    for action in [Action::Uninstall, Action::Upgrade(&v2)] {
        assert!(run(action, &prefix, &PLAIN).is_err());
        assert!(prefix.join("user-data.json").exists());
        assert!(prefix.join("bin/earph").exists());
    }
    fs::write(state.join("current.json"), original).unwrap();
    fs::remove_file(prefix.join("user-data.json")).unwrap();

    assert!(killed("upgrade", Some(&v2), &prefix, 80));
    let outside = home.join("outside");
    fs::create_dir(&outside).unwrap();
    let partial = tree(&prefix);
    for (field, value) in [
        ("incoming", "../../outside/x"),
        ("retained", "../../outside"),
    ] {
        let original = edit("transaction.json", &|journal| journal[field] = value.into());
        assert!(run(Action::Recover, &prefix, &PLAIN).is_err());
        assert!(tree(&outside).is_empty());
        fs::write(state.join("transaction.json"), original).unwrap();
        assert_eq!(tree(&prefix), partial);
    }
    run(Action::Recover, &prefix, &PLAIN).unwrap();
    assert_eq!(tree(&prefix), installed);
}

#[test]
fn unreadable_ownership_records_always_leave_the_installation_untouched() {
    let root = support::TestDir::new();
    let home = fs::canonicalize(&root.0).unwrap();
    let prefix = prefix(&home);
    let (v1, v2) = (
        package(&home, &prefix, "v1", None),
        package(&home, &prefix, "v2", None),
    );
    run(Action::Install(&v1), &prefix, &PLAIN).unwrap();
    let journal = prefix.join(".earph-install/transaction.json");
    fs::write(&journal, b"").unwrap();
    assert!(
        run(Action::Upgrade(&v2), &prefix, &PLAIN)
            .unwrap_err()
            .contains("package-recover")
    );
    let engine = prefix.join("bin/earph-engine");
    let genuine = fs::read(&engine).unwrap();
    fs::write(&engine, b"changed").unwrap();
    let error = run(Action::Recover, &prefix, &PLAIN).unwrap_err();
    assert!(
        error.contains("unreadable") && error.contains("nothing changed"),
        "{error}"
    );
    assert!(journal.exists());
    fs::write(&engine, genuine).unwrap();
    let before = tree(&prefix);
    let error = run(Action::Recover, &prefix, &PLAIN).unwrap_err();
    assert!(error.contains("transaction.json"), "{error}");
    assert_eq!(tree(&prefix), before);
}

#[test]
fn retained_versions_order_by_number_and_earlier_directories_survive_uninstall() {
    let root = support::TestDir::new();
    let home = fs::canonicalize(&root.0).unwrap();
    let prefix = prefix(&home);
    let (v1, v2) = (
        package(&home, &prefix, "v1", None),
        package(&home, &prefix, "v2", None),
    );
    fs::create_dir_all(prefix.join("share/applications")).unwrap();
    run(Action::Install(&v1), &prefix, &PLAIN).unwrap();
    let reply = run(Action::Upgrade(&v2), &prefix, &PLAIN).unwrap();
    let notes = reply["notes"].as_array().expect("upgrade reports notes");
    // PID 1 survives the scan. A single-user namespace can expose every executable.
    if fs::metadata("/proc/1/exe")
        .is_err_and(|error| error.kind() == std::io::ErrorKind::PermissionDenied)
    {
        assert!(
            notes.iter().any(|note| note
                .as_str()
                .is_some_and(|text| text.ends_with("processes of other users were not inspected"))),
            "{reply}"
        );
    }
    let kept = retained(&prefix).remove(0);
    let name = kept
        .file_name()
        .unwrap()
        .to_str()
        .unwrap()
        .replace("0001-", "9999-");
    fs::rename(&kept, kept.with_file_name(name)).unwrap();
    fs::create_dir(kept.with_file_name("notes")).unwrap();
    run(Action::Upgrade(&v1), &prefix, &PLAIN).unwrap();
    let names: Vec<_> = retained(&prefix)
        .iter()
        .map(|path| path.file_name().unwrap().to_str().unwrap()[..5].to_owned())
        .collect();
    assert_eq!(names, ["10000", "9999-", "notes"]);
    run(Action::Rollback, &prefix, &PLAIN).unwrap();
    let engine = Path::new("bin/earph-engine");
    assert_eq!(tree(&prefix)[engine], tree(&v2)[engine]);
    run(Action::Uninstall, &prefix, &PLAIN).unwrap();
    assert!(prefix.join("share/applications").is_dir());
    assert!(!prefix.join("share/earph").exists() && !prefix.join("bin").exists());
}

fn harness(arguments: &[&str]) -> (Option<i32>, serde_json::Value) {
    let output = Command::new(env!("CARGO_BIN_EXE_earph-harness"))
        .args(arguments)
        .output()
        .unwrap();
    let reply: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    (output.status.code(), reply)
}

#[test]
fn command_line_prints_plans_results_and_structured_refusals() {
    let root = support::TestDir::new();
    let home = fs::canonicalize(&root.0).unwrap();
    let prefix = prefix(&home);
    let v1 = package(&home, &prefix, "v1", None);
    let (package, target) = (v1.to_str().unwrap(), prefix.to_str().unwrap());
    let install = ["package-install", "--package", package, "--prefix", target];
    let (code, reply) = harness(&[&install[..], &["--dry-run"]].concat());
    assert_eq!((code, &reply["status"]), (Some(0), &"planned".into()));
    assert!(tree(&prefix).is_empty());
    let (code, reply) = harness(&install);
    assert_eq!((code, &reply["status"]), (Some(0), &"pass".into()));
    for refused in [
        &install[..],
        &["package-rollback", "--prefix", target],
        &["package-recover", "--prefix", target],
        &["package-uninstall", "--prefix", target, "--force"],
        &["package-uninstall"],
    ] {
        let (code, reply) = harness(refused);
        assert_eq!((code, &reply["status"]), (Some(2), &"fail".into()));
        assert!(!reply["error"]["message"].as_str().unwrap().is_empty());
    }
    let (code, reply) = harness(&["package-uninstall", "--prefix", target]);
    assert_eq!((code, &reply["status"]), (Some(0), &"pass".into()));
    assert!(tree(&prefix).is_empty());
    let (_, help) = harness(&["--help"]);
    let commands = help["commands"].to_string();
    for name in ["install", "upgrade", "rollback", "uninstall", "recover"] {
        assert!(commands.contains(&format!("package-{name} ")), "{name}");
    }
}

/// Runs as the installed fixture owner: waits until the fixture player asks it to stop.
#[test]
fn fixture_owner_waits_for_stop_file() {
    let exe = env::current_exe().unwrap();
    if exe.file_name().unwrap() == "earph-engine" {
        while !exe.with_file_name("stop").exists() {
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

/// Runs as the installed fixture player: `earph quit` selects this test by name.
#[test]
fn fixture_player_quit_writes_stop_file() {
    let exe = env::current_exe().unwrap();
    if exe.file_name().unwrap() != "earph" {
        return;
    }
    if let Ok(marker) = fs::read_to_string(exe.with_file_name("hold-helper")) {
        fs::write(&marker, std::process::id().to_string()).unwrap();
        std::thread::sleep(Duration::from_secs(9));
        fs::write(marker, "expired without being stopped").unwrap();
    } else if exe.with_file_name("obey-quit").exists() {
        fs::write(exe.with_file_name("stop"), b"").unwrap();
    }
}

fn runnable_package(home: &Path, prefix: &Path) -> PathBuf {
    let bytes = fs::read(env::current_exe().unwrap()).unwrap();
    let executable = |name: &str| {
        let product = package_fixture::product(home, name);
        fs::write(&product.path, &bytes).unwrap();
        Product {
            byte_length: bytes.len() as u64,
            sha256: sha256(&bytes),
            ..product
        }
    };
    let inputs = home.join("inputs");
    fs::create_dir(&inputs).unwrap();
    let mut request = package_fixture::request(&inputs);
    request.engine = executable("runnable-engine");
    request.player = executable("runnable-player");
    request.linux_final_prefix = Some(prefix.to_str().unwrap().into());
    let v1 = home.join("v1");
    package::build(&request, &v1).unwrap();
    v1
}

#[test]
fn running_owner_blocks_changes_until_it_stops() {
    let root = support::TestDir::new();
    let home = fs::canonicalize(&root.0).unwrap();
    let prefix = prefix(&home);
    let v1 = runnable_package(&home, &prefix);
    let v2 = package(&home, &prefix, "v2", None);
    run(Action::Install(&v1), &prefix, &PLAIN).unwrap();
    let installed = tree(&prefix);

    let start_owner = || {
        let mut owner = Command::new(prefix.join("bin/earph-engine"));
        owner
            .args(["--exact", "fixture_owner_waits_for_stop_file"])
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        KillOnDrop(owner.spawn().unwrap())
    };
    assert!(killed("upgrade", Some(&v2), &prefix, 3));
    let mut owner = start_owner();
    let error = run(Action::Recover, &prefix, &PLAIN).unwrap_err();
    assert!(error.contains(&format!("pid {}", owner.0.id())), "{error}");
    assert!(interrupted(&prefix));
    fs::write(prefix.join("bin/stop"), b"").unwrap();
    assert!(owner.0.wait().unwrap().success());
    fs::remove_file(prefix.join("bin/stop")).unwrap();
    run(Action::Recover, &prefix, &PLAIN).unwrap();
    assert_eq!(tree(&prefix), installed);

    let mut owner = start_owner();
    let stop = Options {
        stop_owner: true,
        ..PLAIN
    };
    for (action, options) in [
        (Action::Upgrade(&v2), &PLAIN),
        (Action::Uninstall, &PLAIN),
        (Action::Upgrade(&v2), &stop),
    ] {
        let error = run(action, &prefix, options).unwrap_err();
        assert!(error.contains(&format!("pid {}", owner.0.id())), "{error}");
        assert_eq!(tree(&prefix), installed);
        assert!(owner.0.try_wait().unwrap().is_none());
    }

    fs::write(prefix.join("bin/obey-quit"), b"").unwrap();
    run(Action::Upgrade(&v2), &prefix, &stop).unwrap();
    assert!(owner.0.wait().unwrap().success());
    assert_eq!(
        tree(&prefix)[Path::new("bin/earph-engine")],
        tree(&v2)[Path::new("bin/earph-engine")]
    );
}

#[test]
fn a_stalled_player_is_reaped_and_the_running_owner_and_prefix_survive() {
    let root = support::TestDir::new();
    let home = fs::canonicalize(&root.0).unwrap();
    let prefix = prefix(&home);
    let package = runnable_package(&home, &prefix);
    run(Action::Install(&package), &prefix, &PLAIN).unwrap();
    let marker = home.join("child-pid");
    fs::write(
        prefix.join("bin/hold-helper"),
        marker.as_os_str().as_encoded_bytes(),
    )
    .unwrap();
    let installed = tree(&prefix);
    let mut owner = KillOnDrop(
        Command::new(prefix.join("bin/earph-engine"))
            .args(["--exact", "fixture_owner_waits_for_stop_file"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
    );
    let stop = Options {
        stop_owner: true,
        ..PLAIN
    };
    let (code, reply) = harness(&[
        "package-uninstall",
        "--prefix",
        prefix.to_str().unwrap(),
        "--stop-owner",
        "--dry-run",
    ]);
    assert_eq!((code, reply["status"].as_str()), (Some(0), Some("planned")));
    assert!(!marker.exists());
    let start = std::time::Instant::now();
    let error = run(Action::Uninstall, &prefix, &stop).unwrap_err();
    assert!(error.contains("quit helper timed out"), "{error}");
    assert!(start.elapsed() >= Duration::from_secs(5));
    let helper: u32 = fs::read_to_string(marker).unwrap().parse().unwrap();
    assert_ne!(owner.0.id(), helper);
    assert!(
        !Path::new("/proc").join(helper.to_string()).exists(),
        "helper or zombie survived"
    );
    assert!(owner.0.try_wait().unwrap().is_none());
    assert_eq!(tree(&prefix), installed);
    fs::remove_file(prefix.join("bin/hold-helper")).unwrap();
    fs::write(prefix.join("bin/obey-quit"), b"").unwrap();
    let (code, reply) = harness(&[
        "package-uninstall",
        "--prefix",
        prefix.to_str().unwrap(),
        "--stop-owner",
    ]);
    assert_eq!((code, reply["status"].as_str()), (Some(0), Some("pass")));
    assert!(owner.0.wait().unwrap().success());
}

#[test]
fn recovery_reports_each_edited_file_before_changing_the_prefix() {
    let root = support::TestDir::new();
    let home = fs::canonicalize(&root.0).unwrap();
    let prefix = prefix(&home);
    let first = package(&home, &prefix, "v1", None);
    let second = package(&home, &prefix, "v2", None);
    run(Action::Install(&first), &prefix, &PLAIN).unwrap();

    // Interrupt before final verification, after all incoming files have reached the prefix.
    let interrupted = std::panic::catch_unwind(|| {
        install::run(Action::Upgrade(&second), &prefix, &PLAIN, &mut |step| {
            if step == "verify" {
                panic!("test interruption before verify");
            }
        })
        .unwrap();
    });
    assert!(interrupted.is_err());
    let directory_record = prefix.join(".earph-install/directories.json");
    let saved = fs::read(&directory_record).unwrap();
    fs::remove_file(&directory_record).unwrap();
    let without_record = tree(&prefix);
    let error = run(Action::Recover, &prefix, &PLAIN).unwrap_err();
    assert!(error.contains("directories.json"), "{error}");
    assert_eq!(tree(&prefix), without_record);
    fs::write(directory_record, saved).unwrap();
    let edits = ["share/earph/LICENSE", "share/earph/SOURCE-INSTRUCTIONS.txt"];
    for path in edits {
        assert!(prefix.join(path).is_file());
        fs::write(prefix.join(path), b"operator edit after interruption").unwrap();
    }
    let before = tree(&prefix);
    let error = run(Action::Recover, &prefix, &PLAIN).unwrap_err();
    for path in edits {
        assert!(error.contains(path), "{error}");
    }
    assert_eq!(tree(&prefix), before);
    for path in edits {
        fs::copy(second.join(path), prefix.join(path)).unwrap();
    }
    run(Action::Recover, &prefix, &PLAIN).unwrap();
    assert_eq!(
        fs::read(prefix.join("bin/earph-engine")).unwrap(),
        fs::read(first.join("bin/earph-engine")).unwrap()
    );
}

#[test]
fn commit_recovery_checks_payload_and_directory_ownership_even_in_dry_run() {
    let root = support::TestDir::new();
    let home = fs::canonicalize(&root.0).unwrap();
    let prefix = prefix(&home);
    let first = package(&home, &prefix, "v1", None);
    let stale_partial = prefix.join(".earph-install/transaction.json.partial");
    fs::create_dir(stale_partial.parent().unwrap()).unwrap();
    fs::write(&stale_partial, b"preexisting data").unwrap();
    let stopped = std::panic::catch_unwind(|| {
        install::run(Action::Install(&first), &prefix, &PLAIN, &mut |step| {
            if step == "record directories" {
                panic!("test interruption at commit");
            }
        })
        .unwrap();
    });
    assert!(stopped.is_err());
    assert_eq!(fs::read(&stale_partial).unwrap(), b"preexisting data");
    let live = prefix.join("share/earph/LICENSE");
    fs::write(&live, b"operator edit during commit").unwrap();
    let before = tree(&prefix);
    for dry_run in [true, false] {
        let error = run(Action::Recover, &prefix, &Options { dry_run, ..PLAIN }).unwrap_err();
        assert!(error.contains("share/earph/LICENSE"), "{error}");
        assert_eq!(tree(&prefix), before);
    }
    fs::copy(first.join("share/earph/LICENSE"), &live).unwrap();
    run(Action::Recover, &prefix, &PLAIN).unwrap();
    let directory = prefix.join("personal");
    fs::create_dir(&directory).unwrap();
    let record = prefix.join(".earph-install/directories.json");
    let mut names: Vec<String> = serde_json::from_slice(&fs::read(&record).unwrap()).unwrap();
    names.push("personal".into());
    fs::write(&record, serde_json::to_vec(&names).unwrap()).unwrap();
    let before = tree(&prefix);
    let error = run(Action::Uninstall, &prefix, &PLAIN).unwrap_err();
    assert!(
        error.contains("directories.json") && error.contains("personal"),
        "{error}"
    );
    assert!(directory.is_dir());
    assert_eq!(tree(&prefix), before);
}

#[test]
fn optional_linux_launcher_directory_survives_version_changes_and_recovery() {
    let root = support::TestDir::new();
    let home = fs::canonicalize(&root.0).unwrap();
    let prefix = prefix(&home);
    let fixed = package(&home, &prefix, "fixed", None);
    let inputs = home.join("portable-inputs");
    fs::create_dir(&inputs).unwrap();
    let mut request = package_fixture::request(&inputs);
    request.linux_final_prefix = None;
    let portable = home.join("portable");
    package::build(&request, &portable).unwrap();

    run(Action::Install(&fixed), &prefix, &PLAIN).unwrap();
    let stopped = std::panic::catch_unwind(|| {
        install::run(Action::Upgrade(&portable), &prefix, &PLAIN, &mut |step| {
            if step == "verify" {
                panic!("test interruption after replacing the package");
            }
        })
        .unwrap();
    });
    assert!(stopped.is_err());
    let launcher = prefix.join("share/applications/earph.desktop");
    fs::write(&launcher, b"user launcher").unwrap();
    let before = tree(&prefix);
    let error = run(Action::Recover, &prefix, &PLAIN).unwrap_err();
    assert!(
        error.contains("share/applications/earph.desktop"),
        "{error}"
    );
    assert_eq!(tree(&prefix), before);
    fs::rename(&launcher, home.join("saved.desktop")).unwrap();
    run(Action::Recover, &prefix, &PLAIN).unwrap();
    run(Action::Upgrade(&portable), &prefix, &PLAIN).unwrap();
    run(Action::Rollback, &prefix, &PLAIN).unwrap();
    assert!(launcher.is_file());
    run(Action::Uninstall, &prefix, &PLAIN).unwrap();
}

#[test]
fn rollback_recovery_checks_the_whole_retained_source_before_dismissing_the_journal() {
    let root = support::TestDir::new();
    let home = fs::canonicalize(&root.0).unwrap();
    let prefix = prefix(&home);
    let first = package(&home, &prefix, "v1", None);
    let second = package(&home, &prefix, "v2", None);
    run(Action::Install(&first), &prefix, &PLAIN).unwrap();
    run(Action::Upgrade(&second), &prefix, &PLAIN).unwrap();
    let stopped = std::panic::catch_unwind(|| {
        install::run(Action::Rollback, &prefix, &PLAIN, &mut |step| {
            if step == "journal retain" {
                panic!("test interruption before retain");
            }
        })
        .unwrap();
    });
    assert!(stopped.is_err());
    let file = retained(&prefix).pop().unwrap().join("share/earph/LICENSE");
    let saved = home.join("saved-license");
    fs::rename(&file, &saved).unwrap();
    let before = tree(&prefix);
    let error = run(Action::Recover, &prefix, &PLAIN).unwrap_err();
    assert!(error.contains("share/earph/LICENSE"), "{error}");
    assert_eq!(tree(&prefix), before);
    fs::rename(saved, file).unwrap();

    let journal = prefix.join(".earph-install/transaction.json");
    let original = fs::read(&journal).unwrap();
    let mut record: serde_json::Value = serde_json::from_slice(&original).unwrap();
    record["phase"] = "forget".into();
    fs::write(&journal, serde_json::to_vec(&record).unwrap()).unwrap();
    let before = tree(&prefix);
    let error = run(Action::Recover, &prefix, &PLAIN).unwrap_err();
    assert!(error.contains("transaction.json"), "{error}");
    assert_eq!(tree(&prefix), before);
    fs::write(journal, original).unwrap();
    run(Action::Recover, &prefix, &PLAIN).unwrap();
    assert_eq!(
        fs::read(prefix.join("bin/earph-engine")).unwrap(),
        fs::read(second.join("bin/earph-engine")).unwrap()
    );
}

/// A full disk or a killed process leaves the copy it was writing incomplete.
#[test]
fn recovery_discards_an_incomplete_stage_copy() {
    for upgrade in [false, true] {
        let root = support::TestDir::new();
        let home = fs::canonicalize(&root.0).unwrap();
        let prefix = prefix(&home);
        let first = package(&home, &prefix, "v1", None);
        let second = package(&home, &prefix, "v2", None);
        if upgrade {
            run(Action::Install(&first), &prefix, &PLAIN).unwrap();
        }
        let installed = tree(&prefix);
        let action = || {
            if upgrade {
                Action::Upgrade(&second)
            } else {
                Action::Install(&second)
            }
        };
        let mut staged = Vec::new();
        let interrupted = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            install::run(action(), &prefix, &PLAIN, &mut |step| {
                if let Some(path) = step
                    .strip_prefix("stage ")
                    .filter(|path| *path != "package.json")
                {
                    assert!(
                        staged.len() < 2,
                        "test interruption during the stage copies"
                    );
                    staged.push(path.to_owned());
                }
            })
            .unwrap();
        }));
        assert!(interrupted.is_err());
        let partial = prefix.join(".earph-install/stage").join(&staged[1]);
        fs::File::options()
            .write(true)
            .open(&partial)
            .unwrap()
            .set_len(1)
            .unwrap();
        run(Action::Recover, &prefix, &PLAIN).unwrap();
        assert_eq!(tree(&prefix), installed, "upgrade={upgrade}");
        run(action(), &prefix, &PLAIN).unwrap();
    }
}
