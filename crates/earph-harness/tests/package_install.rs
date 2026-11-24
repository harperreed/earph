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

fn tree(root: &Path) -> BTreeMap<PathBuf, String> {
    let mut files = BTreeMap::new();
    let mut pending = vec![root.to_path_buf()];
    while let Some(directory) = pending.pop() {
        for entry in fs::read_dir(directory).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                pending.push(path);
            } else {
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
    assert_eq!(installed.len(), source1.len());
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
    let kept = retained(&prefix);
    assert_eq!(kept.len(), 1);
    assert_eq!(tree(&kept[0]), source1);
    package::verify(&kept[0]).unwrap();

    let restored = run(Action::Rollback, &prefix, &PLAIN).unwrap();
    assert_eq!(restored["status"], "pass");
    assert_eq!(tree(&prefix)[engine], source1[engine]);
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

/// Runs inside a child test process: starts the upgrade and aborts at the named step.
#[test]
fn child_aborts_upgrade_at_requested_step() {
    let Ok(step) = env::var("EARPH_TEST_ABORT_STEP") else {
        return;
    };
    let package = PathBuf::from(env::var_os("EARPH_TEST_PACKAGE").unwrap());
    let prefix = PathBuf::from(env::var_os("EARPH_TEST_PREFIX").unwrap());
    let action = match env::var("EARPH_TEST_ACTION").unwrap().as_str() {
        "install" => Action::Install(&package),
        "upgrade" => Action::Upgrade(&package),
        _ => Action::Rollback,
    };
    let _ = install::run(action, &prefix, &PLAIN, &mut |current| {
        if current == step {
            std::process::abort();
        }
    });
    panic!("the requested step never ran: {step}");
}

fn abort_child(action: &str, package: &Path, prefix: &Path, step: &str) {
    let mut child = Command::new(env::current_exe().unwrap());
    child
        .args(["--exact", "child_aborts_upgrade_at_requested_step"])
        .env("EARPH_TEST_ABORT_STEP", step)
        .env("EARPH_TEST_ACTION", action)
        .env("EARPH_TEST_PACKAGE", package)
        .env("EARPH_TEST_PREFIX", prefix)
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let status = child.status().unwrap();
    assert_eq!(
        std::os::unix::process::ExitStatusExt::signal(&status),
        Some(6),
        "{step}"
    );
}

#[test]
fn killed_installations_recover_to_the_prior_state() {
    let root = support::TestDir::new();
    let home = fs::canonicalize(&root.0).unwrap();
    let prefix = prefix(&home);
    let (v1, v2) = (
        package(&home, &prefix, "v1", None),
        package(&home, &prefix, "v2", None),
    );
    assert!(run(Action::Recover, &prefix, &PLAIN).is_err());
    for step in ["stage bin/earph", "activate bin/earph-engine", "verify"] {
        abort_child("install", &v1, &prefix, step);
        assert!(run(Action::Install(&v1), &prefix, &PLAIN).is_err());
        run(Action::Recover, &prefix, &PLAIN).unwrap();
        assert!(tree(&prefix).is_empty(), "{step}");
    }
    run(Action::Install(&v1), &prefix, &PLAIN).unwrap();
    let installed = tree(&prefix);
    for step in [
        "stage package.json",
        "retain bin/earph-engine",
        "activate bin/earph",
        "activate share/earph/LICENSE",
        "verify",
    ] {
        abort_child("upgrade", &v2, &prefix, step);
        assert_ne!(tree(&prefix), installed, "{step}");
        for action in [Action::Upgrade(&v2), Action::Rollback, Action::Uninstall] {
            let error = run(action, &prefix, &PLAIN).unwrap_err();
            assert!(error.contains("package-recover"), "{error}");
        }
        assert_eq!(
            run(Action::Recover, &prefix, &PLAIN).unwrap()["status"],
            "pass"
        );
        assert_eq!(tree(&prefix), installed, "{step}");
    }
    run(Action::Upgrade(&v2), &prefix, &PLAIN).unwrap();
    assert_eq!(tree(&retained(&prefix)[0]), tree(&v1));
    let upgraded = tree(&prefix);
    for step in ["retain bin/earph", "activate bin/earph-engine", "verify"] {
        abort_child("rollback", &v2, &prefix, step);
        let planned = Options {
            dry_run: true,
            ..PLAIN
        };
        assert_eq!(
            run(Action::Recover, &prefix, &planned).unwrap()["status"],
            "planned"
        );
        assert_ne!(tree(&prefix), upgraded, "{step}");
        run(Action::Recover, &prefix, &PLAIN).unwrap();
        assert_eq!(tree(&prefix), upgraded, "{step}");
    }
}

#[test]
fn command_line_prints_plans_results_and_structured_refusals() {
    let root = support::TestDir::new();
    let home = fs::canonicalize(&root.0).unwrap();
    let prefix = prefix(&home);
    let v1 = package(&home, &prefix, "v1", None);
    let harness = |arguments: &[&str]| {
        let output = Command::new(env!("CARGO_BIN_EXE_earph-harness"))
            .args(arguments)
            .output()
            .unwrap();
        let reply: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        (output.status.code(), reply)
    };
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
    if exe.file_name().unwrap() == "earph" && exe.with_file_name("obey-quit").exists() {
        fs::write(exe.with_file_name("stop"), b"").unwrap();
    }
}

#[test]
fn running_owner_blocks_changes_until_it_stops() {
    let root = support::TestDir::new();
    let home = fs::canonicalize(&root.0).unwrap();
    let prefix = prefix(&home);
    let bytes = fs::read(env::current_exe().unwrap()).unwrap();
    let executable = |name: &str| {
        let product = package_fixture::product(&home, name);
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
    let v2 = package(&home, &prefix, "v2", None);
    run(Action::Install(&v1), &prefix, &PLAIN).unwrap();
    let installed = tree(&prefix);

    let mut owner = Command::new(prefix.join("bin/earph-engine"))
        .args(["--exact", "fixture_owner_waits_for_stop_file"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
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
        assert!(error.contains(&format!("pid {}", owner.id())), "{error}");
        assert_eq!(tree(&prefix), installed);
        assert!(owner.try_wait().unwrap().is_none());
    }

    fs::write(prefix.join("bin/obey-quit"), b"").unwrap();
    run(Action::Upgrade(&v2), &prefix, &stop).unwrap();
    assert!(owner.wait().unwrap().success());
    assert_eq!(
        tree(&prefix)[Path::new("bin/earph-engine")],
        tree(&v2)[Path::new("bin/earph-engine")]
    );
}
