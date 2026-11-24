// ABOUTME: Supplies the design handoff's mock album, EQ and screen states for design review and tests.
// ABOUTME: Nothing here comes from the audio engine; the real application starts empty.
use crate::model::{Action, Artwork, Band, BandKind, CommandPalette, Editor, Player, Track};

/// The screen states drawn in the handoff, named as its `view` property names them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum View {
    Cluster,
    Core,
    Empty,
    Shade,
    Eq,
    Menu,
    Cmd,
    About,
}

impl View {
    pub const ALL: [(&'static str, View); 8] = [
        ("cluster", View::Cluster),
        ("core", View::Core),
        ("empty", View::Empty),
        ("shade", View::Shade),
        ("eq", View::Eq),
        ("menu", View::Menu),
        ("cmd", View::Cmd),
        ("about", View::About),
    ];
}

fn track(title: &str, artist: &str, album: &str, seconds: u32) -> Track {
    Track {
        title: title.into(),
        artist: artist.into(),
        album: album.into(),
        seconds,
        format: "FLAC 24/192".into(),
    }
}

/// The mock's queue: ten tracks lasting 1:27:49, the third one playing at 02:14.
pub fn player() -> Player {
    let miles = "Miles Davis";
    let coltrane = "John Coltrane";
    let mut player = Player::empty();
    player.queue = vec![
        track("So What", miles, "Kind of Blue", 562),
        track("Freddie Freeloader", miles, "Kind of Blue", 586),
        track("Blue in Green", miles, "Kind of Blue", 337),
        track("All Blues", miles, "Kind of Blue", 693),
        track("Flamenco Sketches", miles, "Kind of Blue", 566),
        track("Blue Train", coltrane, "Blue Train", 643),
        track("Moment's Notice", coltrane, "Blue Train", 550),
        track("Locomotion", coltrane, "Blue Train", 434),
        track("I'm Old Fashioned", coltrane, "Blue Train", 478),
        track("Lazy Bird", coltrane, "Blue Train", 420),
    ];
    player.current = Some(2);
    player.position_seconds = 134;
    player.playing = true;
    player.artwork = Artwork::Album;
    player.signal_open = true;
    player.output_open = true;
    player
}

/// The player in one of the handoff's screen states.
pub fn view(view: View, artwork: Artwork) -> Player {
    if view == View::Empty {
        return Player::empty();
    }
    let mut player = player();
    player.artwork = artwork;
    let close_palettes = |player: &mut Player| {
        player.playlist_open = false;
        player.signal_open = false;
        player.output_open = false;
    };
    match view {
        View::Cluster | View::Empty => {}
        View::Core => close_palettes(&mut player),
        View::Shade => {
            close_palettes(&mut player);
            player.collapsed = true;
        }
        View::Eq => player.apply(Action::ToggleEditor(Editor::Eq)),
        View::Menu => player.apply(Action::ToggleEditor(Editor::FilterMenu)),
        View::Cmd => {
            player.commands = Some(CommandPalette {
                query: "dsd".into(),
                selected: 0,
            });
        }
        View::About => {
            close_palettes(&mut player);
            player.about_open = true;
        }
    }
    player
}

/// The five bands of the mock's EQ, with their handles on its curve.
pub fn bands() -> Vec<Band> {
    let band = |kind, hertz, gain_db, q, x: f32, y: f32| Band {
        kind,
        hertz,
        gain_db,
        q,
        handle: (x / 100.0, y / 120.0),
    };
    vec![
        band(BandKind::LowShelf, 105.0, 3.0, 0.71, 9.5, 37.0),
        band(BandKind::Peak, 420.0, 0.2, 1.0, 30.0, 59.0),
        band(BandKind::Peak, 1000.0, 0.0, 1.0, 47.5, 60.0),
        band(BandKind::Peak, 3200.0, -2.0, 1.4, 70.5, 79.0),
        band(BandKind::HighShelf, 10000.0, 1.5, 0.71, 92.0, 46.0),
    ]
}

/// The mock's hand-drawn response curve, flattened from its SVG path (296 × 120 view box).
pub fn response() -> Vec<(f32, f32)> {
    // Start point, then (control, control, end) for each cubic segment.
    const START: (f32, f32) = (0.0, 36.0);
    const SEGMENTS: [[(f32, f32); 3]; 5] = [
        [(26.0, 36.0), (48.0, 38.0), (70.0, 54.0)],
        [(92.0, 70.0), (111.0, 62.0), (141.0, 60.0)],
        [(171.0, 58.0), (178.0, 60.0), (196.0, 72.0)],
        [(214.0, 84.0), (222.0, 80.0), (237.0, 68.0)],
        [(252.0, 56.0), (266.0, 46.0), (296.0, 45.0)],
    ];
    const STEPS: usize = 24;
    let mut points = vec![(START.0 / 296.0, START.1 / 120.0)];
    let mut from = START;
    for [a, b, to] in SEGMENTS {
        for step in 1..=STEPS {
            let t = step as f32 / STEPS as f32;
            let u = 1.0 - t;
            let mix = |p0: f32, p1: f32, p2: f32, p3: f32| {
                u * u * u * p0 + 3.0 * u * u * t * p1 + 3.0 * u * t * t * p2 + t * t * t * p3
            };
            points.push((
                mix(from.0, a.0, b.0, to.0) / 296.0,
                mix(from.1, a.1, b.1, to.1) / 120.0,
            ));
        }
        from = to;
    }
    points
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Palette;

    #[test]
    fn views_open_the_windows_the_handoff_shows() {
        let open = |name: View| {
            let player = view(name, Artwork::Album);
            (
                player.palette_open(Palette::Playlist),
                player.palette_open(Palette::Signal),
                player.palette_open(Palette::Output),
            )
        };
        assert_eq!(open(View::Cluster), (true, true, true));
        assert_eq!(open(View::Core), (false, false, false));
        assert_eq!(open(View::Empty), (true, false, false));
        assert_eq!(open(View::Eq), (true, true, false));
        assert_eq!(open(View::Menu), (true, true, true));
        assert!(view(View::Shade, Artwork::Album).collapsed);
        assert!(view(View::About, Artwork::Album).about_open);
        assert_eq!(view(View::Cmd, Artwork::Album).matching_commands().len(), 5);
        assert_eq!(view(View::Core, Artwork::Missing).artwork, Artwork::Missing);
    }

    #[test]
    fn the_response_curve_runs_edge_to_edge_through_the_mock_points() {
        let curve = response();
        assert_eq!(curve.len(), 121);
        assert_eq!(curve[0], (0.0, 0.3));
        let last = curve[curve.len() - 1];
        assert!((last.0 - 1.0).abs() < 1e-6 && (last.1 - 0.375).abs() < 1e-6);
        assert!(curve.windows(2).all(|pair| pair[0].0 <= pair[1].0));
        // The 1 kHz band sits on the 0 dB line.
        assert!((curve[48].1 - 0.5).abs() < 1e-6);
    }
}
