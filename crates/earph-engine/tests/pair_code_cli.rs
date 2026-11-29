// ABOUTME: Exercises the private desktop pairing helper through its packaged CLI interface.
// ABOUTME: Verifies setup refusals and cancellation before any store or connection can be opened.
use serde_json::{Value, json};
use std::process::{Command, Stdio};

#[test]
fn pairing_code_reports_input_errors_and_cancellation_without_opening_the_store() {
    let root = std::env::temp_dir().join(format!("earph-unused-pairing-{}", std::process::id()));
    assert!(!root.exists());
    for (args, expected) in [
        (vec![], "invalid_request"),
        (
            vec!["--server", "https://example.invalid/"],
            "invalid_request",
        ),
        (
            vec![
                "--server",
                "ws://192.168.1.2:8927/sendspin",
                "--timeout",
                "121",
            ],
            "invalid_request",
        ),
        (
            vec!["--server", "ws://192.168.1.2:8927/sendspin"],
            "cancelled",
        ),
    ] {
        let mut child = Command::new(env!("CARGO_BIN_EXE_earph"))
            .arg("--runtime")
            .arg(&root)
            .args(["sendspin", "pair-code", "--json"])
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        drop(child.stdin.take());
        let result = child.wait_with_output().unwrap();
        assert!(!result.status.success());
        let message: Value = serde_json::from_slice(&result.stdout)
            .expect("desktop must receive a structured failure");
        assert_eq!(message, json!({"event":"failed","reason":expected}));
        assert!(result.stderr.is_empty());
        assert!(!root.exists());
    }
}

#[test]
fn setup_refuses_a_shared_runtime_before_initializing_credentials() {
    use std::{fs, os::unix::fs::PermissionsExt};
    let root = std::env::temp_dir().join(format!("earph-code-shared-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    fs::set_permissions(&root, fs::Permissions::from_mode(0o755)).unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_earph"))
        .arg("--runtime")
        .arg(&root)
        .args([
            "sendspin",
            "pair-code",
            "--json",
            "--server",
            "ws://192.168.1.2:8927/sendspin",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    // Keep the desktop attached until the helper answers.
    let keep_input = child.stdin.take().unwrap();
    let result = child.wait_with_output().unwrap();
    drop(keep_input);
    let untouched = fs::read_dir(&root).unwrap().count() == 0;
    fs::remove_dir(&root).unwrap();
    assert!(untouched && !result.status.success() && result.stderr.is_empty());
    assert_eq!(
        serde_json::from_slice::<Value>(&result.stdout).unwrap(),
        json!({"event":"failed","reason":"invalid_request"})
    );
}

#[test]
fn desktop_can_distinguish_a_busy_store_from_a_locked_keychain() {
    use rustix::fs::{FlockOperation, flock};
    use std::{
        fs,
        os::unix::fs::{DirBuilderExt, OpenOptionsExt},
    };

    let root = std::env::temp_dir().join(format!("earph-busy-pair-{}", std::process::id()));
    fs::DirBuilder::new().mode(0o700).create(&root).unwrap();
    let lock = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(root.join("sendspin-credentials.lock"))
        .unwrap();
    flock(&lock, FlockOperation::NonBlockingLockExclusive).unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_earph"))
        .arg("--runtime")
        .arg(&root)
        .arg("--credential-store")
        .arg(root.join("synthetic-store"))
        .args([
            "--credential-helper",
            env!("CARGO_BIN_EXE_earph"),
            "sendspin",
            "pair-code",
            "--json",
            "--server",
            "ws://192.168.1.2:8927/sendspin",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let keep_input = child.stdin.take().unwrap();
    let result = child.wait_with_output().unwrap();
    drop(keep_input);
    drop(lock);
    fs::remove_dir_all(root).unwrap();
    assert!(!result.status.success() && result.stderr.is_empty());
    assert_eq!(
        serde_json::from_slice::<Value>(&result.stdout).unwrap(),
        json!({"event":"failed","reason":"store_busy"})
    );
}
