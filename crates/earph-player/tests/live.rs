// ABOUTME: Drives the real player controls against the desktop suite's private software output.
// ABOUTME: Observes playback and pause through the same owner state used by the window.
use earph_player::{assets, cli::Options, model::Player, ui::PlayerView};
use gpui::{Entity, Modifiers, TestAppContext, VisualTestContext};
use std::time::{Duration, Instant};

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
                v.player.playing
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
    assert!(
        view.read_with(cx, |v, _| v.player.subtitle().contains("capture")
            && v.player.subtitle().contains("dB"))
    );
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
