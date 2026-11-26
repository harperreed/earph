// ABOUTME: Exercises explicit Sendspin browsing through the user-facing player command.
// ABOUTME: Uses a missing private bus so tests cannot browse the host's interfaces.

use std::{path::PathBuf, process::Command};

fn runtime(case: &str) -> PathBuf {
    std::env::temp_dir().join(format!("earph-browse-{case}-{}", std::process::id()))
}

#[test]
fn browse_requires_one_positive_interface_before_accessing_services() {
    let private = runtime("arguments");
    for args in [
        vec!["sendspin", "discover"],
        vec!["sendspin", "discover", "--interface", "0"],
        vec!["sendspin", "discover", "--interface", "-1"],
    ] {
        let reply = Command::new(env!("CARGO_BIN_EXE_earph"))
            .arg("--runtime")
            .arg(&private)
            .args(args)
            .env("DBUS_SYSTEM_BUS_ADDRESS", "unix:path=/dev/null")
            .output()
            .unwrap();
        assert_eq!(reply.status.code(), Some(2));
        assert!(
            String::from_utf8_lossy(&reply.stderr).contains("positive interface index"),
            "{}",
            String::from_utf8_lossy(&reply.stderr)
        );
        assert!(reply.stdout.is_empty());
        assert!(!private.exists());
    }
}

#[cfg(target_os = "linux")]
#[test]
fn unavailable_native_discovery_does_not_open_an_owner_or_store() {
    let private = runtime("unavailable");
    let reply = Command::new(env!("CARGO_BIN_EXE_earph"))
        .arg("--runtime")
        .arg(&private)
        .args(["sendspin", "discover", "--interface", "1"])
        .env("DBUS_SYSTEM_BUS_ADDRESS", "unix:path=/dev/null")
        .env("DBUS_SESSION_BUS_ADDRESS", "unix:path=/dev/null")
        .output()
        .unwrap();
    assert!(!reply.status.success());
    assert!(reply.stdout.is_empty());
    assert!(
        String::from_utf8_lossy(&reply.stderr).contains("Avahi"),
        "{}",
        String::from_utf8_lossy(&reply.stderr)
    );
    assert!(!private.exists());
}
