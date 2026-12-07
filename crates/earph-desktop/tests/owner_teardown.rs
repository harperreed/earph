// ABOUTME: Exercises bare owner cleanup with real IPC failures on private runtimes.
// ABOUTME: Checks that cleanup releases the owner lock and preserves the original failure.
mod common;

use common::{Owner, proxy::Proxy, unique};
use std::{
    fs,
    panic::{AssertUnwindSafe, catch_unwind},
    path::PathBuf,
};

#[test]
fn missing_state_during_unwind_preserves_the_assertion_and_releases_the_runtime() {
    let runtime = PathBuf::from("/tmp").join(unique());
    let failure = catch_unwind(|| {
        let owner = Owner::at(runtime.clone());
        assert!(owner.state().owner_id.is_some());
        fs::rename(
            runtime.join("endpoint.json"),
            runtime.join("saved-endpoint"),
        )
        .unwrap();
        panic!("original test assertion");
    })
    .unwrap_err();
    assert_eq!(
        failure.downcast_ref::<&str>(),
        Some(&"original test assertion")
    );
    let replacement = Owner::at(runtime);
    assert!(replacement.state().owner_id.is_some());
}

#[test]
fn lost_shutdown_reply_releases_the_runtime_without_retrying_the_mutation() {
    let mut owner = Owner::start();
    let runtime = owner.runtime.clone();
    let identity = owner.state().owner_id;
    let proxy = Proxy::forward(runtime.clone());
    proxy.drop_next_reply("owner.shutdown");
    owner.runtime = proxy.runtime.clone();

    let failure = catch_unwind(AssertUnwindSafe(|| owner.stop())).unwrap_err();
    let message = failure.downcast_ref::<String>().expect("shutdown error");
    assert!(message.contains("DEVICE_UNAVAILABLE"), "{message}");
    owner.stop();
    let methods: Vec<_> = proxy
        .frames
        .lock()
        .unwrap()
        .iter()
        .map(|frame| {
            let request: serde_json::Value = serde_json::from_slice(frame).unwrap();
            request["payload"]["method"].as_str().unwrap().to_owned()
        })
        .collect();
    assert_eq!(methods, ["state.get", "owner.shutdown"]);
    let replacement = Owner::at(runtime);
    assert_ne!(replacement.state().owner_id, identity);
}

#[test]
fn failed_second_bind_reports_busy_and_leaves_the_first_owner_serving() {
    let owner = Owner::start();
    let identity = owner.state().owner_id;
    let failure = catch_unwind(|| Owner::at(owner.runtime.clone()))
        .err()
        .expect("second bind must fail");
    let message = failure.downcast_ref::<String>().expect("bind error");
    assert!(
        message.contains("another local owner holds this runtime"),
        "{message}"
    );
    assert_eq!(owner.state().owner_id, identity);
}

#[test]
fn abrupt_parent_exit_releases_the_bare_owner_runtime() {
    const RUNTIME: &str = "EARPH_TEST_ABRUPT_EXIT_RUNTIME";
    if let Some(runtime) = std::env::var_os(RUNTIME) {
        let owner = Owner::at(runtime.into());
        assert!(owner.state().owner_id.is_some());
        // Simulate loss of libtest without running any Rust destructors.
        std::process::exit(42);
    }
    let runtime = PathBuf::from("/tmp").join(unique());
    let status = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "abrupt_parent_exit_releases_the_bare_owner_runtime",
        ])
        .env(RUNTIME, &runtime)
        .status()
        .unwrap();
    assert_eq!(status.code(), Some(42));
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(4);
    loop {
        match earph_engine::EngineOwner::bind(&runtime) {
            Ok(_) => break,
            Err(error)
                if error.code == earph_core::ErrorCode::SourceBusy
                    && std::time::Instant::now() < deadline =>
            {
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
            Err(error) => panic!("could not reclaim the exited parent's runtime: {error}"),
        }
    }
}

#[cfg(target_os = "linux")]
#[allow(dead_code)]
#[path = "../../earph-media/tests/support/dsd.rs"]
mod containers;

#[cfg(target_os = "linux")]
#[test]
fn accepted_muted_dsd_shutdown_waits_for_the_owner_to_retire() {
    use earph_core::ids::{RequestId, SessionId};
    use earph_desktop::{Reply, ReplyStatus, Request};
    use serde_json::json;
    use std::time::{Duration, Instant};

    let mut owner = Owner::start();
    let runtime = owner.runtime.clone();
    let source = runtime.join("silent.dff");
    fs::write(&source, containers::dff(&[0x69; 4], 2_822_400)).unwrap();
    let client = owner.client();
    let id = || RequestId::new(unique()).unwrap();
    for payload in [
        json!({"method":"output.select","output":{"backend":"alsa","route":"system",
            "endpoint":"unopened-test-sink","device_id":"test","profile_id":"test","period_frames":64,
            "buffer_frames":256,"volume_mode":"fixed","fidelity":"strict_preservation"}}),
        json!({"method":"volume.set","millidecibels":0,"ramp_frames":0}),
        json!({"method":"output.consent","device_id":"test","profile_id":"test"}),
        json!({"method":"volume.arm_fixed","device_id":"test","profile_id":"test"}),
        json!({"method":"queue.append","path":source}),
    ] {
        let request = Request::mutation(
            id(),
            &owner.state(),
            serde_json::from_value(payload).unwrap(),
        )
        .unwrap();
        let reply = client.request(&request).unwrap();
        assert!(
            matches!(&reply, Reply::Receipt(receipt) if receipt.status == ReplyStatus::Applied),
            "{reply:?}"
        );
    }
    let start = Request::start(id(), &owner.state(), SessionId::new("muted-dsd").unwrap(),
        serde_json::from_value(json!({"method":"sessions.start","source":"local_file","device_id":"test","takeover":false,"seekable":true})).unwrap()).unwrap();
    let reply = client.request(&start).unwrap();
    assert!(
        matches!(&reply, Reply::Receipt(receipt) if receipt.status == ReplyStatus::Accepted),
        "{reply:?}"
    );
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let state = owner.state();
        if let Some(dsd) = state.dsd_playback {
            assert!(state.muted && dsd.output.is_none());
            break;
        }
        assert!(Instant::now() < deadline, "muted DSD reader did not open");
        std::thread::sleep(Duration::from_millis(2));
    }

    let proxy = Proxy::forward(runtime.clone());
    owner.runtime = proxy.runtime.clone();
    owner.stop();
    let shutdown: serde_json::Value =
        serde_json::from_slice(&fs::read(proxy.runtime.join("reply-2.json")).unwrap()).unwrap();
    assert_eq!(shutdown["receipt"]["status"], "accepted");
    assert!(Owner::at(runtime).state().owner_id.is_some());
}
