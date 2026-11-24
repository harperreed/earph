// ABOUTME: Turns the handoff's colour tokens into gpui colours for one appearance and material.
// ABOUTME: Names the type styles so every view uses the same family, size and line height.
use gpui::{Div, FontWeight, Hsla, ParentElement, Rgba, SharedString, Styled, div, px};

use crate::cli::Material;
use crate::model::{Artwork, Player};
use crate::tokens;

pub const INTER: &str = "Inter";
pub const MONO: &str = "JetBrains Mono";
pub const PIXEL: &str = "Pixelify Sans";

pub fn color(rgb: u32, alpha: f32) -> Hsla {
    Rgba {
        r: (rgb >> 16 & 0xFF) as f32 / 255.0,
        g: (rgb >> 8 & 0xFF) as f32 / 255.0,
        b: (rgb & 0xFF) as f32 / 255.0,
        a: alpha,
    }
    .into()
}

pub fn solid(rgb: u32) -> Hsla {
    color(rgb, 1.0)
}

#[derive(Clone, Copy, Debug)]
pub struct Theme {
    pub dark: bool,
    pub ink: Hsla,
    pub sub: Hsla,
    pub on_ink: Hsla,
    pub window_fill: Hsla,
    pub popover_fill: Hsla,
    /// Opaque window colour, used inside EQ band handles.
    pub window_solid: Hsla,
    pub window_border: Hsla,
    pub row_line: Hsla,
    pub key_fill: Hsla,
    pub key_border: Hsla,
    pub accent: Hsla,
    pub current_row_tint: Hsla,
    pub selected_item_tint: Hsla,
    pub display_bg: Hsla,
    pub display_text: Hsla,
    pub display_dim: Hsla,
    pub display_rail: Hsla,
    pub display_idle: Hsla,
}

impl Theme {
    pub fn new(dark: bool, material: Material, player: &Player) -> Self {
        let tokens = if dark { tokens::DARK } else { tokens::LIGHT };
        let alpha = |token: tokens::Rgba| color(token.0, token.1);
        // The handoff's platform notes give these opaque fills for compositors without blur.
        let (window_solid, popover_solid) = if dark {
            (0x1C1E22, 0x24262B)
        } else {
            (0xF8F8F6, 0xFCFCFA)
        };
        let frosted = material == Material::Frosted;
        let accent_rgb = match player.artwork {
            Artwork::Album if player.is_loaded() => tokens::accent::EXAMPLE_FROM_ALBUM,
            _ => tokens::accent::FALLBACK,
        };
        Self {
            dark,
            ink: solid(tokens.ink),
            sub: solid(tokens.sub),
            on_ink: solid(tokens.on_ink),
            window_fill: if frosted {
                alpha(tokens.window_fill)
            } else {
                solid(window_solid)
            },
            popover_fill: if frosted {
                alpha(tokens.popover_fill)
            } else {
                solid(popover_solid)
            },
            window_solid: solid(window_solid),
            window_border: alpha(tokens.window_border),
            row_line: alpha(tokens.row_line),
            key_fill: alpha(tokens.key_fill),
            key_border: alpha(tokens.key_border),
            accent: solid(accent_rgb),
            current_row_tint: color(accent_rgb, tokens.current_row_tint),
            selected_item_tint: color(accent_rgb, tokens.selected_item_tint),
            display_bg: solid(tokens::display::BG),
            display_text: solid(tokens::display::TEXT),
            display_dim: solid(tokens::display::DIM),
            display_rail: solid(tokens::display::RAIL),
            display_idle: solid(tokens::display::IDLE),
        }
    }
}

/// A single line of text in a box `height` tall.
///
/// gpui 0.2.2 floors glyph baselines to whole pixels, while a browser rounds the ascent. For the
/// faces where those disagree, `lift` lays the line out one pixel taller inside the same box,
/// which moves the baseline down to where the design's markup puts it.
fn line(family: &'static str, size: f32, height: f32, lift: bool) -> Div {
    div()
        .flex_none()
        .font_family(family)
        .text_size(px(size))
        .h(px(height))
        .line_height(px(if lift { height + 1.0 } else { height }))
        .whitespace_nowrap()
}

/// Values and numbers: JetBrains Mono 11.
pub fn number(text: impl Into<SharedString>) -> Div {
    line(MONO, 11.0, 14.0, true).child(text.into())
}

/// Segmented controls and band chips: JetBrains Mono 10.5.
pub fn segment(text: impl Into<SharedString>) -> Div {
    line(MONO, 10.5, 14.0, true).child(text.into())
}

/// Small labels, hints and display tags: JetBrains Mono 9.5 with 0.04em tracking.
///
/// gpui 0.2.2 has no letter spacing. The face is monospaced, so each character gets a cell of
/// its 0.6em advance plus the tracking.
pub fn small(text: impl Into<SharedString>) -> Div {
    const SIZE: f32 = 9.5;
    let text: SharedString = text.into();
    let cells = text.chars().map(|character| {
        div()
            .flex_none()
            .w(px(SIZE * (0.6 + 0.04)))
            .child(character.to_string())
    });
    line(MONO, SIZE, 13.0, true)
        .flex()
        .children(cells.collect::<Vec<_>>())
}

/// The display's track title: Inter 14 / 600.
pub fn display_title(text: impl Into<SharedString>) -> Div {
    line(INTER, 14.0, 17.0, true)
        .flex_initial()
        .font_weight(FontWeight::SEMIBOLD)
        .child(text.into())
}

/// The command palette's query: Inter 15.
pub fn command_query(text: impl Into<SharedString>) -> Div {
    line(INTER, 15.0, 19.0, true).child(text.into())
}

/// The handoff's type styles for text that may wrap or be inherited by children. Line heights
/// are what a browser gives each face at `normal`, so rows built from these match the markup.
pub trait Type: Styled + Sized {
    fn inter(self, size: f32, line_height: f32) -> Self {
        self.font_family(INTER)
            .text_size(px(size))
            .line_height(px(line_height))
    }

    /// Interface text: Inter 12.5.
    fn body(self) -> Self {
        self.inter(12.5, 15.0)
    }

    /// Field and block labels: Inter 10.5 / 500.
    fn label(self) -> Self {
        self.inter(10.5, 13.0).font_weight(FontWeight::MEDIUM)
    }

    /// Secondary lines in menus, the collapsed bar and the EQ status: Inter 11.
    fn note(self) -> Self {
        self.inter(11.0, 14.0)
    }

    fn semibold(self) -> Self {
        self.font_weight(FontWeight::SEMIBOLD)
    }
}

impl<T: Styled> Type for T {}
