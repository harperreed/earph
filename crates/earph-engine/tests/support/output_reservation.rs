// ABOUTME: Exercises endpoint contention between independent real Engine owners.
// ABOUTME: Uses private ALSA file outputs to detect any open before reservation admission.
use super::*;

fn open_muted(config: &Path, endpoint: &str, source: &Path) -> Host {
    let host = Host::start(config);
    let controller = &host.controller;
    select_named_output(controller, endpoint, "software", "compatible_conversion");
    consent(controller);
    append_selected(controller, source);
    start(controller);
    host
}

fn shutdown(mut host: Host) {
    host.controller.apply(json!({"method":"owner.shutdown"}));
    assert!(host.child.wait().unwrap().success());
}

#[test]
fn separate_runtimes_reserve_the_exact_output_before_open() {
    let first_dir = directory();
    let second_dir = directory();
    let (first_config, first_capture) = configuration(&first_dir);
    let (second_config, second_capture) = configuration(&second_dir);
    let first_name = capture_endpoint(&first_dir);
    let second_name = capture_endpoint(&second_dir);
    assert_ne!(first_name, second_name);
    let source = first_dir.join("muted.wav");
    wave(&source, 0, 2048);

    // Different ALSA configurations can assign different sinks to the same endpoint name.
    let colliding_config = second_dir.join("collision.conf");
    let distinct = fs::read_to_string(&second_config).unwrap();
    assert!(distinct.contains(&second_name));
    fs::write(
        &colliding_config,
        distinct.replace(&second_name, &first_name),
    )
    .unwrap();

    let first = open_muted(&first_config, &first_name, &source);
    first.controller.wait(|state| state["playback"].is_object());
    assert!(first_capture.is_file());
    let rival = open_muted(&colliding_config, &first_name, &source);
    let result = rival
        .controller
        .wait(|state| state["error"].is_string() || state["playback"].is_object());
    assert_eq!(result["error"], "SOURCE_BUSY", "{result}");
    assert!(!second_capture.exists(), "refused owner opened its backend");
    shutdown(rival);

    let other = open_muted(&second_config, &second_name, &source);
    other.controller.wait(|state| state["playback"].is_object());
    assert!(second_capture.is_file());
    assert_eq!(first.controller.state()["muted"], true);
    shutdown(other);
    shutdown(first);

    let replacement = open_muted(&colliding_config, &first_name, &source);
    replacement
        .controller
        .wait(|state| state["playback"].is_object());
    shutdown(replacement);
    assert_eq!(fs::metadata(first_capture).unwrap().len(), 0);
    assert_eq!(fs::metadata(second_capture).unwrap().len(), 0);
}
