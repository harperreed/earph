// ABOUTME: Lays out and drives the real player view in gpui's test window.
// ABOUTME: Checks the handoff's window sizes and that clicks and keys reach the model.
use earph_player::assets;
use earph_player::cli::{AppearanceChoice, Material, Options};
use earph_player::demo::{self, View};
use earph_player::layout::Layout;
use earph_player::model::{Artwork, Editor, OutputDevice, Player};
use earph_player::ui::PlayerView;
use gpui::{Bounds, Entity, Modifiers, Pixels, TestAppContext, VisualTestContext, point, px, size};

fn open(cx: &mut TestAppContext, player: Player) -> (Entity<PlayerView>, &mut VisualTestContext) {
    cx.update(|cx| assets::load_fonts(cx).expect("the bundled fonts load"));
    let options = Options {
        runtime: None,
        view: Some(View::Empty),
        artwork: Artwork::Album,
        appearance: AppearanceChoice::Light,
        material: Material::Opaque,
        desk: false,
        frozen: true,
    };
    cx.add_window_view(|window, cx| PlayerView::new(player, options, window, cx))
}

fn rect(x: f32, y: f32, width: f32, height: f32) -> Option<Bounds<Pixels>> {
    Some(Bounds::new(
        point(px(x), px(y)),
        size(px(width), px(height)),
    ))
}

fn click(cx: &mut VisualTestContext, selector: &'static str) {
    let bounds = cx
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("no element '{selector}'"));
    cx.simulate_click(bounds.center(), Modifiers::default());
    cx.run_until_parked();
}

/// What the view will draw next. gpui 0.2.2's `debug_bounds` keeps the last bounds of elements
/// that are no longer drawn, so tests ask the layout whether a window is gone.
fn layout(view: &Entity<PlayerView>, cx: &mut VisualTestContext) -> Layout {
    view.read_with(cx, |view, _| Layout::arrange(&view.player, None))
}

const COMMAND_K: &str = if cfg!(target_os = "macos") {
    "cmd-k"
} else {
    "ctrl-k"
};

#[gpui::test]
fn the_cluster_has_the_handoff_geometry(cx: &mut TestAppContext) {
    let (_, cx) = open(cx, demo::view(View::Cluster, Artwork::Album));
    assert_eq!(cx.debug_bounds("core"), rect(60.0, 60.0, 380.0, 300.0));
    assert_eq!(cx.debug_bounds("playlist"), rect(60.0, 368.0, 380.0, 244.0));
    assert_eq!(cx.debug_bounds("signal"), rect(448.0, 60.0, 320.0, 300.0));
    assert_eq!(cx.debug_bounds("output"), rect(448.0, 368.0, 320.0, 244.0));
    // 1px border, 24px title bar and 12px padding; the 44px key row sits 12px below the display.
    assert_eq!(cx.debug_bounds("display"), rect(73.0, 97.0, 354.0, 194.0));
    assert_eq!(cx.debug_bounds("key-row"), rect(73.0, 303.0, 354.0, 44.0));
    // The volume takes what the transport and palette keys leave.
    assert_eq!(
        cx.debug_bounds("volume").map(|bounds| bounds.size.width),
        Some(px(64.0))
    );
    assert_eq!(
        cx.debug_bounds("palette-playlist")
            .map(|bounds| bounds.size),
        Some(size(px(36.0), px(44.0)))
    );
    assert_eq!(
        cx.debug_bounds("switch-eq").map(|bounds| bounds.size),
        Some(size(px(26.0), px(14.0)))
    );
}

#[gpui::test]
fn an_output_notice_keeps_the_headphones_under_the_pointer(cx: &mut TestAppContext) {
    let mut player = demo::view(View::Cluster, Artwork::Album);
    player.engine_status = Some("Playing".into());
    player.output_setup.can_edit = true;
    player.output_setup.devices = ["Speakers", "Headphones"]
        .map(|name| OutputDevice {
            endpoint: name.into(),
            name: name.into(),
        })
        .into();
    let (view, cx) = open(cx, player);
    let headphones = cx.debug_bounds("output-device-1").expect("headphone row");
    for notice in ["Playback is busy. Choose the output again to retry.", ""] {
        view.update(cx, |view, cx| {
            view.player.output_setup.notice = notice.into();
            cx.notify();
        });
        cx.run_until_parked();
        assert_eq!(cx.debug_bounds("output-device-1"), Some(headphones));
    }
}

#[gpui::test]
fn a_palette_key_closes_and_reopens_its_palette(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, demo::view(View::Cluster, Artwork::Album));
    click(cx, "palette-playlist");
    assert_eq!(layout(&view, cx).playlist, None);
    click(cx, "palette-playlist");
    assert_eq!(cx.debug_bounds("playlist"), rect(60.0, 368.0, 380.0, 244.0));
}

#[gpui::test]
fn the_eq_row_opens_the_editor_in_place_and_hides_output(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, demo::view(View::Cluster, Artwork::Album));
    click(cx, "stage-eq");
    assert_eq!(cx.debug_bounds("signal"), rect(448.0, 60.0, 320.0, 552.0));
    assert_eq!(layout(&view, cx).output, None);
    // The editor takes the spare height between the EQ and Filter rows: the handoff's 252px,
    // less the palette's two 1px borders, exactly as its markup lays out.
    assert_eq!(
        cx.debug_bounds("eq-editor"),
        rect(449.0, 175.0, 318.0, 250.0)
    );
    let graph = cx.debug_bounds("eq-graph").expect("the graph is drawn");
    assert_eq!(graph.size.width, px(294.0));
    assert!(graph.size.height >= px(100.0));
    click(cx, "stage-eq");
    assert_eq!(view.read_with(cx, |view, _| view.player.editor), None);
    assert_eq!(cx.debug_bounds("output"), rect(448.0, 368.0, 320.0, 244.0));
}

#[gpui::test]
fn a_switch_toggles_without_opening_its_row(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, demo::view(View::Cluster, Artwork::Album));
    click(cx, "switch-eq");
    let (enabled, editor) =
        view.read_with(cx, |view, _| (view.player.eq_enabled, view.player.editor));
    assert_eq!((enabled, editor), (false, None));
}

#[gpui::test]
fn the_filter_row_opens_its_menu_and_a_click_outside_dismisses_it(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, demo::view(View::Cluster, Artwork::Album));
    click(cx, "stage-filter");
    let menu = cx.debug_bounds("menu").expect("the menu opens");
    assert_eq!(
        (menu.origin, menu.size.width),
        (point(px(504.0), px(208.0)), px(252.0))
    );
    click(cx, "display");
    assert_eq!(
        view.read_with(cx, |view, _| view.player.editor),
        None::<Editor>
    );
    assert_eq!(layout(&view, cx).menu, None);
}

#[gpui::test]
fn the_core_collapses_to_the_bar_and_expands_again(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, demo::view(View::Core, Artwork::Album));
    click(cx, "collapse");
    assert_eq!(
        cx.debug_bounds("collapsed-bar"),
        rect(60.0, 60.0, 380.0, 46.0)
    );
    assert_eq!(layout(&view, cx).desk, (500.0, 166.0));
    click(cx, "expand");
    assert!(!view.read_with(cx, |view, _| view.player.collapsed));
    assert_eq!(layout(&view, cx).desk, (500.0, 420.0));
}

#[gpui::test]
fn the_command_palette_filters_runs_and_closes_from_the_keyboard(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, demo::view(View::Cluster, Artwork::Album));
    cx.simulate_keystrokes(COMMAND_K);
    cx.simulate_keystrokes("d s d");
    // Centred over the 828px host: input, 6px, five 32px rows, 6px, footer.
    assert_eq!(
        cx.debug_bounds("commands"),
        rect(194.0, 118.0, 440.0, 254.0)
    );
    cx.simulate_keystrokes("down enter");
    let (rate, open) = view.read_with(cx, |view, _| {
        (view.player.rate_label(), view.player.commands.is_some())
    });
    assert_eq!((rate, open), ("DSD128", false));

    cx.simulate_keystrokes(COMMAND_K);
    cx.simulate_keystrokes("escape");
    assert!(view.read_with(cx, |view, _| view.player.commands.is_none()));
}

#[gpui::test]
fn the_empty_player_shows_core_and_playlist_and_ignores_play(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, Player::empty());
    assert_eq!(cx.debug_bounds("core"), rect(60.0, 60.0, 380.0, 300.0));
    assert_eq!(cx.debug_bounds("playlist"), rect(60.0, 368.0, 380.0, 244.0));
    assert_eq!(cx.debug_bounds("signal"), None);
    cx.simulate_keystrokes("space");
    assert!(!view.read_with(cx, |view, _| view.player.playing));
}

#[gpui::test]
fn collapsed_transport_clicks_do_not_drag_the_window(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, demo::view(View::Shade, Artwork::Album));
    let playing = view.read_with(cx, |view, _| view.player.playing);
    click(cx, "play-pause");
    assert_ne!(view.read_with(cx, |view, _| view.player.playing), playing);
}

#[gpui::test]
fn the_live_playlist_offers_a_folder_picker(cx: &mut TestAppContext) {
    let mut player = Player::empty();
    player.engine_status = Some("Connected".into());
    let (_, cx) = open(cx, player);
    assert!(cx.debug_bounds("playlist-add-folder").is_some());
}
