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
    let click = |cx: &mut VisualTestContext, key| {
        let bounds = cx
            .debug_bounds(key)
            .unwrap_or_else(|| panic!("missing {key}"));
        cx.simulate_click(bounds.center(), Modifiers::default());
        cx.run_until_parked();
    };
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
        p.output_setup.selected.is_some() && !p.output_setup.approved && p.output_setup.can_edit
    });
    assert!(
        !capture.exists(),
        "Selecting a speaker must not submit audio"
    );
    click(cx, "approve-output");
    wait(&view, cx, |p| {
        p.transport_available && p.output_setup.approved
    });
    assert!(
        !capture.exists(),
        "Approving a speaker must not start the album"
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
