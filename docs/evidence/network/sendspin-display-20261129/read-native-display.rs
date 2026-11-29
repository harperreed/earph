// ABOUTME: Captures a live desktop snapshot from a private Music Assistant fixture.
// ABOUTME: Attaches the stock native controller and waits for the requested synthetic cover.
use earph_desktop::gui::NativeController;
use serde_json::{Value, json};
use std::{
    env, fs,
    path::PathBuf,
    thread,
    time::{Duration, Instant},
};
fn main() {
    let args: Vec<_> = env::args().collect();
    assert_eq!(args.len(), 4);
    let runtime = PathBuf::from(&args[1]).canonicalize().unwrap();
    assert!(runtime.starts_with("/tmp") && runtime.file_name().is_some_and(|n| n == "ipc"));
    let controller = NativeController::new();
    controller
        .send(json!({"version":1,"kind":"attach","runtime":runtime}).to_string())
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(12);
    loop {
        let raw = controller.tick().unwrap();
        let snapshot: Value = serde_json::from_str(&raw).unwrap();
        let state = &snapshot["state"];
        if state["sendspin_now_playing"]["title"].as_str() == Some(&args[2])
            && snapshot["sendspin_cover"]["rgba"]
                .as_str()
                .is_some_and(|p| p.len() == 4 * (96 * 96 * 4 / 3))
        {
            let title = &state["sendspin_now_playing"]["title"];
            println!("Native bridge read {title} and its 96 × 96 cover");
            fs::write(&args[3], raw).unwrap();
            break;
        }
        assert!(
            Instant::now() < deadline,
            "Native bridge did not load the live title and artwork"
        );
        thread::sleep(Duration::from_millis(35));
    }
}
