// ABOUTME: Drives the real player controls against the desktop suite's private software output.
// ABOUTME: Observes playback and pause through the same owner state used by the window.
use earph_player::{assets, cli::Options, model::Player, ui::PlayerView};
use gpui::{Entity, Modifiers, TestAppContext, VisualTestContext};
use std::time::{Duration, Instant};

#[track_caller]
fn wait(
    view: &Entity<PlayerView>,
    cx: &mut VisualTestContext,
    predicate: impl Fn(&Player) -> bool,
) {
    let deadline = Instant::now() + Duration::from_secs(18);
    while !view.read_with(cx, |v, _| predicate(&v.player)) {
        assert!(
            Instant::now() < deadline,
            "state: {:?}",
            view.read_with(cx, |v, _| (
                v.player.engine_status.clone(),
                v.player.title(),
                v.player.playing,
                v.player.output_setup.clone(),
                v.player.queue_edit_available
            ))
        );
        std::thread::sleep(Duration::from_millis(20));
        cx.dispatcher.advance_clock(Duration::from_millis(100));
        cx.run_until_parked();
    }
}

fn click(cx: &mut VisualTestContext, key: &'static str) {
    let bounds = cx
        .debug_bounds(key)
        .unwrap_or_else(|| panic!("missing {key}"));
    cx.simulate_click(bounds.center(), Modifiers::default());
    cx.run_until_parked();
}

#[gpui::test]
#[ignore = "needs a private preconfigured owner; run scripts/check --engine"]
fn play_pause_and_quit(cx: &mut TestAppContext) {
    cx.update(|cx| assets::load_fonts(cx).unwrap());
    let options = Options {
        runtime: Some(std::env::var("EARPH_TEST_RUNTIME").unwrap()),
        ..Default::default()
    };
    let (view, cx) =
        cx.add_window_view(|window, cx| PlayerView::new(Player::empty(), options, window, cx));
    wait(&view, cx, |p| {
        p.title() == "tone.wav" && p.transport_available
    });
    assert!(view.read_with(cx, |v, _| {
        v.player
            .output_setup
            .selected
            .as_deref()
            .is_some_and(|endpoint| {
                v.player.subtitle().contains(endpoint) && v.player.subtitle().contains("dB")
            })
    }));
    let click = cx.debug_bounds("play-pause").unwrap().center();
    cx.simulate_click(click, Modifiers::default());
    wait(&view, cx, |p| {
        p.transport_available && p.playing && p.engine_status.as_deref() == Some("Playing")
    });
    cx.simulate_keystrokes("space");
    wait(&view, cx, |p| {
        p.transport_available && !p.playing && p.engine_status.as_deref() == Some("Paused")
    });
    cx.simulate_keystrokes("space");
    wait(&view, cx, |p| {
        p.transport_available && p.playing && p.engine_status.as_deref() == Some("Playing")
    });
    drop(view);
    cx.update(|window, _| window.remove_window());
    cx.run_until_parked();
}

#[gpui::test]
#[ignore = "needs the private album and ALSA sink from scripts/check --engine"]
fn first_listen(cx: &mut TestAppContext) {
    cx.update(|cx| assets::load_fonts(cx).unwrap());
    let (view, cx) = cx.add_window_view(|window, cx| {
        PlayerView::new(Player::empty(), Options::default(), window, cx)
    });
    wait(&view, cx, |p| {
        p.queue_edit_available && p.engine_context.as_ref().is_some_and(|c| c[0].is_string())
    });
    let album = std::env::var_os("EARPH_TEST_ALBUM").unwrap().into();
    let capture = std::path::PathBuf::from(std::env::var_os("EARPH_TEST_CAPTURE").unwrap());
    assert!(cx.debug_bounds("playlist-add-folder").is_some());
    view.update(cx, |view, cx| view.drop_path(album, cx));
    wait(&view, cx, |p| p.queue.len() == 3 && p.queue_edit_available);
    click(cx, "track-1");
    wait(&view, cx, |p| p.output_open && p.current == Some(1));
    let deadline = Instant::now() + Duration::from_secs(18);
    while cx.debug_bounds("output-device-0").is_none() {
        assert!(Instant::now() < deadline, "No private output appeared");
        std::thread::sleep(Duration::from_millis(20));
        cx.dispatcher.advance_clock(Duration::from_millis(100));
        cx.run_until_parked();
    }
    wait(&view, cx, |p| p.output_setup.can_edit);
    click(cx, "output-device-0");
    wait(&view, cx, |p| {
        p.transport_available && p.output_setup.approved
    });
    assert!(cx.debug_bounds("approve-output").is_none());
    assert!(
        !capture.exists(),
        "Choosing a speaker while idle must stay silent"
    );
    click(cx, "play-pause");
    wait(&view, cx, |_| {
        capture
            .metadata()
            .is_ok_and(|file| file.len() == 2 * 48000 * 4)
    });
    drop(view);
    cx.update(|window, _| window.remove_window());
    cx.run_until_parked();
}

#[gpui::test]
#[ignore = "requires the private, hotpluggable ALSA configuration from scripts/check --engine"]
fn switch_while_playing(cx: &mut TestAppContext) {
    cx.update(|cx| assets::load_fonts(cx).unwrap());
    let options = Options {
        runtime: Some(std::env::var("EARPH_TEST_RUNTIME").unwrap()),
        ..Default::default()
    };
    let (view, cx) =
        cx.add_window_view(|window, cx| PlayerView::new(Player::empty(), options, window, cx));
    let endpoint = std::env::var("EARPH_TEST_HEADPHONES").unwrap();
    let capture = std::path::PathBuf::from(std::env::var_os("EARPH_TEST_CAPTURE").unwrap());
    wait(&view, cx, |p| p.playing && p.output_setup.can_edit);
    click(cx, "palette-signal");
    assert!(
        view.read_with(cx, |view, _| view.player.signal_open),
        "a listener can open Signal during playback"
    );
    assert!(
        cx.debug_bounds("observed-signal-output").is_some(),
        "Signal shows the observed output"
    );
    assert!(
        cx.debug_bounds("switch-bit-perfect").is_none(),
        "a demo switch must not appear during playback"
    );
    click(cx, "palette-signal");
    click(cx, "palette-output");
    wait(&view, cx, |p| {
        p.output_setup.devices.len() == 1 && p.output_setup.can_edit
    });
    assert!(!view.read_with(cx, |v, _| {
        v.player
            .output_setup
            .devices
            .iter()
            .any(|d| d.endpoint == endpoint)
    }));
    std::fs::rename(
        std::env::var_os("EARPH_TEST_HOTPLUG_CONFIG").unwrap(),
        std::env::var_os("EARPH_TEST_ALSA_CONFIG").unwrap(),
    )
    .unwrap();
    click(cx, "refresh-outputs");
    wait(&view, cx, |p| {
        p.output_setup.devices.len() == 2 && p.output_setup.can_edit
    });
    assert!(view.read_with(cx, |v, _| v.player.playing
        && v.player.output_setup.selected.as_ref() != Some(&endpoint)));
    let index = view
        .read_with(cx, |v, _| {
            v.player
                .output_setup
                .devices
                .iter()
                .position(|d| d.endpoint == endpoint)
        })
        .unwrap();
    click(cx, ["output-device-0", "output-device-1"][index]);
    wait(&view, cx, |p| {
        p.playing
            && p.output_setup.can_edit
            && p.title() == "tone.wav"
            && p.output_setup.approved
            && p.output_setup.selected.as_ref() == Some(&endpoint)
            && capture.metadata().is_ok_and(|m| m.len() >= 8192)
    });
    drop(view);
    cx.update(|window, _| window.remove_window());
    cx.run_until_parked();
}

#[gpui::test]
#[ignore = "needs the private owner and lost append reply from scripts/check --engine"]
fn retry_original_add_restores_volume(cx: &mut TestAppContext) {
    cx.update(|cx| assets::load_fonts(cx).unwrap());
    let options = Options {
        runtime: Some(std::env::var("EARPH_TEST_RUNTIME").unwrap()),
        ..Default::default()
    };
    let (view, cx) =
        cx.add_window_view(|window, cx| PlayerView::new(Player::empty(), options, window, cx));
    wait(&view, cx, |p| {
        p.queue_edit_available && p.output_setup.approved
    });
    let file = std::env::var_os("EARPH_TEST_APPEND").unwrap().into();
    view.update(cx, |view, cx| view.drop_path(file, cx));
    wait(&view, cx, |p| p.uncertain_add.is_some());
    let volume = cx.debug_bounds("volume").unwrap();
    let first_segment = gpui::point(volume.left() + gpui::px(2.), volume.center().y);
    cx.simulate_click(first_segment, Modifiers::default());
    wait(&view, cx, |p| {
        p.engine_status
            .as_deref()
            .is_some_and(|s| s.contains("before changing volume"))
    });
    assert!(!view.read_with(cx, |v, _| v.player.queue_edit_available));
    click(cx, "retry-original-add");
    wait(&view, cx, |p| p.queue_edit_available);
    cx.simulate_click(first_segment, Modifiers::default());
    wait(&view, cx, |p| {
        p.observed_output
            .as_deref()
            .is_some_and(|s| s.contains("-28.0 dB"))
    });
    drop(view);
    cx.update(|window, _| window.remove_window());
    cx.run_until_parked();
}
