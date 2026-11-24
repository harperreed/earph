// ABOUTME: The root view: hosts every player window inside one transparent borderless OS window.
// ABOUTME: Routes clicks and keys to the model and keeps the host window sized to what is open.
mod core;
mod overlays;
mod palettes;
mod parts;
pub mod theme;

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use gpui::{
    Context, Div, FocusHandle, InteractiveElement, IntoElement, KeyDownEvent, ParentElement,
    Render, RenderImage, StatefulInteractiveElement, Styled, Task, Window, WindowAppearance, div,
    px, size,
};
use smallvec::smallvec;

use crate::artwork::Composition;
use crate::cli::{AppearanceChoice, Options};
use crate::layout::{Layout, Rect};
use crate::model::{Action, Artwork, Editor, PULSE_TICK_MS, Player};
use crate::tokens::radius;
use theme::{Theme, Type, color, solid};

/// Size of the handoff's mock desktop.
pub const MOCK_DESK: (f32, f32) = (840.0, 672.0);

pub struct PlayerView {
    pub player: Player,
    options: Options,
    focus: FocusHandle,
    /// Rasterised artwork, keyed by composition and device-pixel edge.
    art: HashMap<(Composition, u32), Arc<RenderImage>>,
    _pulses: Option<Task<()>>,
}

impl PlayerView {
    pub fn new(
        player: Player,
        options: Options,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus = cx.focus_handle();
        window.focus(&focus);
        window.set_window_title("Earph");
        cx.observe_window_appearance(window, |_, _, cx| cx.notify())
            .detach();
        let pulses = (!options.frozen).then(|| {
            cx.spawn(async move |view, cx| {
                loop {
                    cx.background_executor()
                        .timer(Duration::from_millis(PULSE_TICK_MS))
                        .await;
                    let alive = view.update(cx, |view, cx| {
                        if !view.player.pulses().is_empty() {
                            view.player.advance_tick();
                            cx.notify();
                        }
                    });
                    if alive.is_err() {
                        break;
                    }
                }
            })
        });
        Self {
            player,
            options,
            focus,
            art: HashMap::new(),
            _pulses: pulses,
        }
    }

    /// The host window size for the player's current state.
    pub fn desk(player: &Player, options: &Options) -> (f32, f32) {
        Layout::arrange(player, options.desk.then_some(MOCK_DESK)).desk
    }

    /// Applies an action, then resizes the host window if the open windows changed.
    pub fn act(&mut self, action: Action, window: &mut Window, cx: &mut Context<Self>) {
        self.player.apply(action);
        self.fit_window(window);
        cx.notify();
    }

    fn fit_window(&self, window: &mut Window) {
        let (width, height) = Self::desk(&self.player, &self.options);
        let wanted = size(px(width), px(height));
        if window.viewport_size() != wanted {
            window.resize(wanted);
        }
    }

    fn key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let keystroke = &event.keystroke;
        let command = keystroke.modifiers.secondary();
        if self.player.commands.is_some() {
            match keystroke.key.as_str() {
                "escape" => self.player.apply(Action::CloseCommands),
                "enter" => self.player.run_selected_command(),
                "up" => self.player.move_selection(-1),
                "down" => self.player.move_selection(1),
                "backspace" => self.player.erase_query(),
                "k" if command => self.player.apply(Action::CloseCommands),
                _ if command => return,
                "space" => self.player.type_query(" "),
                key => {
                    // Platforms report typed text in `key_char`; a bare one-character key is
                    // the same text when they do not.
                    let typed = keystroke
                        .key_char
                        .clone()
                        .or_else(|| (key.chars().count() == 1).then(|| key.to_owned()));
                    match typed {
                        Some(text) => self.player.type_query(&text),
                        None => return,
                    }
                }
            }
        } else {
            match keystroke.key.as_str() {
                "k" if command => self.player.apply(Action::OpenCommands),
                "q" if command => cx.quit(),
                "space" => self.player.apply(Action::PlayPause),
                "escape" if self.player.about_open => self.player.apply(Action::CloseAbout),
                "escape" => self.player.apply(Action::CloseEditor),
                _ => return,
            }
        }
        cx.stop_propagation();
        self.fit_window(window);
        cx.notify();
    }

    fn dark(&self, window: &Window) -> bool {
        match self.options.appearance {
            AppearanceChoice::Light => false,
            AppearanceChoice::Dark => true,
            AppearanceChoice::System => {
                matches!(
                    window.appearance(),
                    WindowAppearance::Dark | WindowAppearance::VibrantDark
                )
            }
        }
    }

    /// The artwork for the slot, or `None` when nothing is loaded.
    fn artwork(&mut self, small: bool, window: &Window) -> Option<Arc<RenderImage>> {
        if !self.player.is_loaded() {
            return None;
        }
        let composition = match (self.player.artwork, small) {
            (Artwork::Album, false) => Composition::Album,
            (Artwork::Album, true) => Composition::AlbumSmall,
            (Artwork::Missing, false) => Composition::Fallback,
            (Artwork::Missing, true) => Composition::FallbackSmall,
        };
        let scale = window.scale_factor();
        let edge = (composition.size() * scale).round() as u32;
        let image = self.art.entry((composition, edge)).or_insert_with(|| {
            let (edge, mut pixels) = composition.render(scale);
            // gpui wants BGRA.
            let (colors, _) = pixels.as_chunks_mut::<4>();
            colors.iter_mut().for_each(|pixel| pixel.swap(0, 2));
            let buffer = image::RgbaImage::from_raw(edge, edge, pixels)
                .expect("the rasteriser returns edge × edge RGBA pixels");
            Arc::new(RenderImage::new(smallvec![image::Frame::new(buffer)]))
        });
        Some(image.clone())
    }

    /// The handoff's mock desktop: a flat ground with two circles for the material to pick up.
    fn mock_desktop(dark: bool, theme: &Theme) -> [Div; 2] {
        let (width, height) = MOCK_DESK;
        let blob = |left: f32, top: f32, diameter: f32| {
            div()
                .absolute()
                .left(px(left))
                .top(px(top))
                .size(px(diameter))
                .rounded_full()
        };
        [
            blob((width * 0.3).round(), -90.0, 420.0).bg(theme.accent),
            blob(30.0, height - 292.0, 300.0).bg(solid(if dark { 0x3A3F48 } else { 0xF2EEE6 })),
        ]
    }
}

impl Render for PlayerView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let dark = self.dark(window);
        let theme = Theme::new(dark, self.options.material, &self.player);
        let layout = Layout::arrange(&self.player, self.options.desk.then_some(MOCK_DESK));
        let art = self.artwork(self.player.collapsed, window);
        let player = &self.player;

        let mut desk = div()
            .id("desk")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::key_down))
            .relative()
            .w(px(layout.desk.0))
            .h(px(layout.desk.1))
            .overflow_hidden()
            .body()
            .text_color(theme.ink);
        if self.options.desk {
            desk = desk
                .bg(solid(if dark { 0x15171B } else { 0xBFC8D1 }))
                .children(Self::mock_desktop(dark, &theme));
        }

        desk = desk.child(if player.collapsed {
            core::collapsed_bar(player, &theme, layout.core, art, cx)
        } else {
            core::core_window(player, &theme, layout.core, art, cx)
        });
        if let Some(rect) = layout.playlist {
            desk = desk.child(palettes::playlist(player, &theme, rect, cx));
        }
        if let Some(rect) = layout.signal {
            desk = desk.child(palettes::signal(player, &theme, rect, cx));
        }
        if let Some(rect) = layout.output {
            desk = desk.child(palettes::output(player, &theme, rect, cx));
        }

        if let Some(position) = layout.menu {
            let dismiss = div()
                .id("menu-dismiss")
                .absolute()
                .left(px(0.0))
                .top(px(0.0))
                .size_full()
                .on_click(parts::on_click(cx, Action::CloseEditor));
            let menu = if player.editor == Some(Editor::ModulatorMenu) {
                let (choices, current) = (&player.modulators, player.modulator);
                overlays::choice_menu(choices, current, position, &theme, cx, Action::SetModulator)
            } else {
                let (choices, current) = (&player.filters, player.filter);
                overlays::choice_menu(choices, current, position, &theme, cx, Action::SetFilter)
            };
            desk = desk.child(dismiss).child(menu);
        }

        if let Some(position) = layout.commands {
            let scrim = color(0x000000, 0.28);
            let mut dismiss = div()
                .id("commands-dismiss")
                .absolute()
                .left(px(0.0))
                .top(px(0.0))
                .size_full()
                .on_click(parts::on_click(cx, Action::CloseCommands));
            if self.options.desk {
                dismiss = dismiss.bg(scrim);
            } else {
                // The host is transparent, so only the windows themselves are dimmed.
                let windows = [
                    Some(layout.core),
                    layout.playlist,
                    layout.signal,
                    layout.output,
                ];
                dismiss = dismiss.children(windows.into_iter().flatten().map(|rect: Rect| {
                    div()
                        .absolute()
                        .left(px(rect.x))
                        .top(px(rect.y))
                        .w(px(rect.w))
                        .h(px(rect.h))
                        .rounded(px(radius::WINDOW))
                        .bg(scrim)
                }));
            }
            desk = desk
                .child(dismiss)
                .child(overlays::commands(player, position, &theme, cx));
        }

        if let Some(rect) = layout.about {
            desk = desk.child(overlays::about(rect, &theme, cx));
        }
        desk
    }
}
