//! Design tokens for the player (take 1). Plain constants, no UI-framework types:
//! colours are 0xRRGGBB plus a separate alpha, sizes are logical px as f32.
#![allow(dead_code)]

pub struct Rgba(pub u32, pub f32);

pub struct Theme {
    pub ink: u32,
    pub sub: u32,
    pub on_ink: u32,
    pub window_fill: Rgba,
    pub popover_fill: Rgba,
    pub window_border: Rgba,
    pub row_line: Rgba,
    pub key_fill: Rgba,
    pub key_border: Rgba,
    /// Alpha of the accent tint behind the current playlist row.
    pub current_row_tint: f32,
    /// Alpha of the accent tint behind the selected menu / command item.
    pub selected_item_tint: f32,
}

pub const LIGHT: Theme = Theme {
    ink: 0x111214,
    sub: 0x565B62,
    on_ink: 0xFFFFFF,
    window_fill: Rgba(0xF8F8F6, 0.76),
    popover_fill: Rgba(0xFCFCFA, 0.92),
    window_border: Rgba(0x000000, 0.12),
    row_line: Rgba(0x000000, 0.09),
    key_fill: Rgba(0x000000, 0.05),
    key_border: Rgba(0x000000, 0.16),
    current_row_tint: 0.34,
    selected_item_tint: 0.36,
};

pub const DARK: Theme = Theme {
    ink: 0xF2F2F0,
    sub: 0xA4A9B0,
    on_ink: 0x111214,
    window_fill: Rgba(0x1C1E22, 0.74),
    popover_fill: Rgba(0x24262B, 0.90),
    window_border: Rgba(0xFFFFFF, 0.14),
    row_line: Rgba(0xFFFFFF, 0.10),
    key_fill: Rgba(0xFFFFFF, 0.07),
    key_border: Rgba(0xFFFFFF, 0.18),
    current_row_tint: 0.26,
    selected_item_tint: 0.28,
};

/// The display is black in both appearances.
pub mod display {
    pub const BG: u32 = 0x0B0C0E;
    pub const TEXT: u32 = 0xF2F2F0;
    pub const DIM: u32 = 0xA4A9B0;
    pub const RAIL: u32 = 0x3A3D42;
    pub const IDLE: u32 = 0x5B6068;
}

pub mod accent {
    /// Used when the track has no artwork.
    pub const FALLBACK: u32 = 0xFF7A59;
    /// Example of an accent taken from artwork (the mock's album).
    pub const EXAMPLE_FROM_ALBUM: u32 = 0x8DB4F0;
    pub const TEXT_ON_ACCENT: u32 = 0x0B0C0E;
    pub const FALLBACK_ART_GROUND: u32 = 0xFFD166;
    pub const FALLBACK_ART_LARGE: u32 = 0xFF7A59;
    pub const FALLBACK_ART_SMALL: u32 = 0x6CC5FF;
}

pub mod radius {
    pub const WINDOW: f32 = 12.0;
    pub const POPOVER: f32 = 10.0;
    pub const DISPLAY: f32 = 8.0;
    pub const KEY: f32 = 7.0;
    pub const CONTROL: f32 = 6.0;
    pub const ART: f32 = 5.0;
    pub const VOLUME_SEGMENT: f32 = 2.0;
}

pub mod size {
    pub const SNAP_GAP: f32 = 8.0;
    pub const CORE: (f32, f32) = (380.0, 300.0);
    pub const PLAYLIST: (f32, f32) = (380.0, 244.0);
    pub const SIGNAL: (f32, f32) = (320.0, 300.0);
    pub const SIGNAL_WITH_EQ: (f32, f32) = (320.0, 552.0);
    pub const OUTPUT: (f32, f32) = (320.0, 244.0);
    pub const COLLAPSED_BAR: (f32, f32) = (380.0, 46.0);
    pub const ABOUT: (f32, f32) = (320.0, 340.0);
    pub const COMMAND_PALETTE_W: f32 = 440.0;
    pub const FILTER_MENU_W: f32 = 252.0;
    pub const TITLE_BAR: f32 = 24.0;
    pub const TITLE_BAR_BOX: f32 = 11.0;
    pub const WINDOW_PADDING: f32 = 12.0;
    pub const ROW: f32 = 30.0;
    pub const FOOTER: f32 = 40.0;
    pub const ART: f32 = 56.0;
    pub const KEY_ROW_H: f32 = 44.0;
    pub const TRANSPORT_KEY_W: f32 = 46.0;
    pub const PLAY_KEY_W: f32 = 54.0;
    pub const PALETTE_KEY_W: f32 = 36.0;
    pub const VOLUME_SEGMENTS: usize = 8;
}

pub mod signal_path {
    pub const STRIP_H: f32 = 44.0;
    pub const STRIP_MARGIN_X: f32 = 22.0;
    pub const RAIL_Y: f32 = 9.0;
    /// Node centres as a fraction of the strip width.
    pub const NODES: [f32; 6] = [0.0, 0.2, 0.4, 0.6, 0.8, 1.0];
    pub const PULSE_COUNT: usize = 4;
    pub const PULSE_SIZE: (f32, f32) = (4.0, 3.0);
    /// Fraction of the strip a pulse advances per tick.
    pub const PULSE_STEP: f32 = 0.016;
    pub const TICK_MS: u64 = 90;
    /// Pulses past this point are drawn in the accent colour.
    pub const ACCENT_AFTER: f32 = 0.8;
    /// A node lights when a pulse is within this distance of it.
    pub const NODE_HOT_WITHIN: f32 = 0.04;
}
