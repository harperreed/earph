// ABOUTME: Places the player's windows, menus and dialogs inside the single transparent host window.
// ABOUTME: Follows the handoff's snapping arrangement: 8px gaps, core top-left, palettes around it.
use crate::model::{Editor, Player};
use crate::tokens::size;

pub const SNAP_GAP: f32 = size::SNAP_GAP;
/// Space around the cluster for window shadows. The handoff's mock desktop uses the same offset.
pub const MARGIN: f32 = 60.0;
pub const CORE: (f32, f32) = size::CORE;
pub const COLLAPSED_BAR: (f32, f32) = size::COLLAPSED_BAR;
pub const PLAYLIST: (f32, f32) = size::PLAYLIST;
pub const SIGNAL: (f32, f32) = size::SIGNAL;
pub const SIGNAL_WITH_EQ: (f32, f32) = size::SIGNAL_WITH_EQ;
pub const OUTPUT: (f32, f32) = size::OUTPUT;
pub const ABOUT: (f32, f32) = size::ABOUT;
pub const COMMANDS_WIDTH: f32 = size::COMMAND_PALETTE_W;
pub const COMMANDS_TOP: f32 = 118.0;
pub const MENU_WIDTH: f32 = size::FILTER_MENU_W;
pub const TITLE_BAR: f32 = size::TITLE_BAR;
pub const ROW: f32 = size::ROW;
pub const COMMAND_INPUT: f32 = 47.0;
pub const COMMAND_ROW: f32 = 32.0;
pub const COMMAND_FOOTER: f32 = 33.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    fn new(x: f32, y: f32, size: (f32, f32)) -> Self {
        Self {
            x,
            y,
            w: size.0,
            h: size.1,
        }
    }

    fn bottom(&self) -> f32 {
        self.y + self.h
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Layout {
    /// Size of the host window.
    pub desk: (f32, f32),
    /// The core player, or the collapsed bar that replaces it.
    pub core: Rect,
    pub playlist: Option<Rect>,
    pub signal: Option<Rect>,
    pub output: Option<Rect>,
    /// Top-left corner of the open filter or modulator menu.
    pub menu: Option<(f32, f32)>,
    /// Top-left corner of the command palette.
    pub commands: Option<(f32, f32)>,
    pub about: Option<Rect>,
}

impl Layout {
    /// Arranges the windows. `fixed_desk` pins the host size, as the handoff's mock desktop does;
    /// otherwise the host is just large enough for what is open.
    pub fn arrange(player: &Player, fixed_desk: Option<(f32, f32)>) -> Self {
        let core_size = if player.collapsed {
            COLLAPSED_BAR
        } else {
            CORE
        };
        let core = Rect::new(MARGIN, MARGIN, core_size);
        let playlist = player
            .playlist_open
            .then(|| Rect::new(MARGIN, core.bottom() + SNAP_GAP, PLAYLIST));

        let column_b = MARGIN + CORE.0 + SNAP_GAP;
        let eq_open = player.editor == Some(Editor::Eq);
        let signal = player.signal_open.then(|| {
            Rect::new(
                column_b,
                MARGIN,
                if eq_open { SIGNAL_WITH_EQ } else { SIGNAL },
            )
        });
        let output_top = signal.map_or(MARGIN, |signal| signal.bottom() + SNAP_GAP);
        let output = player
            .output_visible()
            .then(|| Rect::new(column_b, output_top, OUTPUT));

        let windows = [Some(core), playlist, signal, output];
        let right = windows
            .iter()
            .flatten()
            .map(|rect| rect.x + rect.w)
            .fold(0.0, f32::max);
        let mut bottom = windows
            .iter()
            .flatten()
            .map(Rect::bottom)
            .fold(0.0, f32::max);
        if player.commands.is_some() {
            let rows = player.matching_commands().len() as f32;
            let height = COMMAND_INPUT + 6.0 + rows * COMMAND_ROW + 6.0 + COMMAND_FOOTER;
            bottom = bottom.max(COMMANDS_TOP + height);
        }
        if player.about_open {
            bottom = bottom.max(MARGIN + ABOUT.1);
        }
        let desk = fixed_desk.unwrap_or((right + MARGIN, bottom + MARGIN));

        let menu = signal.and_then(|signal| {
            let rows_above = match player.editor? {
                Editor::FilterMenu => 4.0,
                Editor::ModulatorMenu => 5.0,
                Editor::Eq => return None,
            };
            Some((
                signal.x + 56.0,
                signal.y + TITLE_BAR + rows_above * ROW + 4.0,
            ))
        });
        let commands = player
            .commands
            .is_some()
            .then(|| (((desk.0 - COMMANDS_WIDTH) / 2.0).round(), COMMANDS_TOP));
        let about = player.about_open.then(|| {
            Rect::new(
                ((desk.0 - ABOUT.0) / 2.0).round(),
                ((desk.1 - ABOUT.1) / 2.0).round(),
                ABOUT,
            )
        });

        Self {
            desk,
            core,
            playlist,
            signal,
            output,
            menu,
            commands,
            about,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::demo::{self, View};
    use crate::model::{Action, Artwork, Palette};

    const MOCK_DESK: Option<(f32, f32)> = Some((840.0, 672.0));

    fn arrange(view: View) -> Layout {
        Layout::arrange(&demo::view(view, Artwork::Album), None)
    }

    #[test]
    fn the_full_cluster_is_708_by_552_with_8px_gaps() {
        let layout = arrange(View::Cluster);
        assert_eq!(layout.desk, (708.0 + 120.0, 552.0 + 120.0));
        assert_eq!(
            layout.core,
            Rect {
                x: 60.0,
                y: 60.0,
                w: 380.0,
                h: 300.0
            }
        );
        assert_eq!(
            layout.playlist,
            Some(Rect {
                x: 60.0,
                y: 368.0,
                w: 380.0,
                h: 244.0
            })
        );
        assert_eq!(
            layout.signal,
            Some(Rect {
                x: 448.0,
                y: 60.0,
                w: 320.0,
                h: 300.0
            })
        );
        assert_eq!(
            layout.output,
            Some(Rect {
                x: 448.0,
                y: 368.0,
                w: 320.0,
                h: 244.0
            })
        );
        assert_eq!(
            (layout.menu, layout.commands, layout.about),
            (None, None, None)
        );
    }

    #[test]
    fn the_eq_editor_grows_the_signal_palette_and_hides_output() {
        let layout = arrange(View::Eq);
        assert_eq!(
            layout.signal,
            Some(Rect {
                x: 448.0,
                y: 60.0,
                w: 320.0,
                h: 552.0
            })
        );
        assert_eq!(layout.output, None);
        assert_eq!(layout.desk, (828.0, 672.0));
    }

    #[test]
    fn the_core_alone_and_the_collapsed_bar_shrink_the_host() {
        assert_eq!(arrange(View::Core).desk, (500.0, 420.0));
        let shade = arrange(View::Shade);
        assert_eq!(
            shade.core,
            Rect {
                x: 60.0,
                y: 60.0,
                w: 380.0,
                h: 46.0
            }
        );
        assert_eq!(shade.desk, (500.0, 166.0));
    }

    #[test]
    fn palettes_follow_the_collapsed_bar() {
        let mut player = demo::player();
        player.apply(Action::ToggleCollapsed);
        let layout = Layout::arrange(&player, None);
        assert_eq!(layout.playlist.unwrap().y, 60.0 + 46.0 + 8.0);
        assert_eq!(layout.signal.unwrap().y, 60.0);
    }

    #[test]
    fn output_takes_the_top_of_its_column_when_signal_is_closed() {
        let mut player = demo::player();
        player.apply(Action::TogglePalette(Palette::Signal));
        let layout = Layout::arrange(&player, None);
        assert_eq!(
            layout.output,
            Some(Rect {
                x: 448.0,
                y: 60.0,
                w: 320.0,
                h: 244.0
            })
        );
    }

    #[test]
    fn menus_open_4px_below_their_row_56px_in() {
        assert_eq!(arrange(View::Menu).menu, Some((504.0, 208.0)));
        let mut player = demo::player();
        player.apply(Action::ToggleEditor(Editor::ModulatorMenu));
        assert_eq!(Layout::arrange(&player, None).menu, Some((504.0, 238.0)));
    }

    #[test]
    fn overlays_match_the_mock_desktop_positions() {
        let cmd = Layout::arrange(&demo::view(View::Cmd, Artwork::Album), MOCK_DESK);
        assert_eq!(cmd.commands, Some((200.0, 118.0)));
        let about = Layout::arrange(&demo::view(View::About, Artwork::Album), MOCK_DESK);
        assert_eq!(
            about.about,
            Some(Rect {
                x: 260.0,
                y: 166.0,
                w: 320.0,
                h: 340.0
            })
        );
    }

    #[test]
    fn overlays_enlarge_a_host_that_is_too_short_for_them() {
        let mut player = demo::view(View::Shade, Artwork::Album);
        player.apply(Action::OpenAbout);
        let layout = Layout::arrange(&player, None);
        assert_eq!(layout.desk, (500.0, 460.0));
        assert_eq!(layout.about.unwrap().y, 60.0);
        player.apply(Action::CloseAbout);
        player.apply(Action::OpenCommands);
        player.type_query("dsd");
        assert_eq!(
            Layout::arrange(&player, None).desk.1,
            118.0 + 47.0 + 12.0 + 160.0 + 33.0 + 60.0
        );
    }
}
