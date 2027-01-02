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
use crate::model::{Action, Artwork, Editor, PULSE_TICK_MS, Palette, Player};
use crate::tokens::radius;
use theme::{Theme, Type, color, solid};

/// Size of the handoff's mock desktop.
pub const MOCK_DESK: (f32, f32) = (840.0, 672.0);

pub struct PlayerView {
    pub player: Player,
    options: Options,
    engine: Option<crate::engine::Engine>,
    input_error: Option<String>,
    focus: FocusHandle,
    /// Rasterised artwork, keyed by composition and device-pixel edge.
    art: HashMap<(Composition, u32), Arc<RenderImage>>,
    _pulses: Option<Task<()>>,
    #[cfg(target_os = "linux")]
    x11_size: Option<crate::x11_size::FixedSize>,
}

impl PlayerView {
    pub fn new(
        mut player: Player,
        options: Options,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus = cx.focus_handle();
        window.focus(&focus);
        window.set_window_title("Earph");
        cx.observe_window_appearance(window, |_, _, cx| cx.notify())
            .detach();
        let engine = options.view.is_none().then(|| {
            player.engine_status = Some("Connecting to engine".into());
            player.transport_available = false;
            player.queue_edit_available = false;
            let bridge = std::env::var_os("EARPH_PLAYER_BRIDGE")
                .map(std::path::PathBuf::from)
                .unwrap_or_else(|| {
                    std::env::current_exe()
                        .expect("player executable path")
                        .with_file_name("earph-player-bridge")
                });
            match &options.runtime {
                Some(runtime) => crate::engine::Engine::attach(runtime.clone(), bridge),
                None => crate::engine::Engine::launch(bridge),
            }
        });
        cx.on_release(|view, _| {
            if let Some(mut engine) = view.engine.take() {
                engine.shutdown();
            }
        })
        .detach();
        cx.on_app_quit(|view, _| {
            if let Some(mut engine) = view.engine.take() {
                engine.shutdown();
            }
            async {}
        })
        .detach();
        let pulses = (engine.is_some() || !options.frozen).then(|| {
            cx.spawn(async move |view, cx| {
                loop {
                    cx.background_executor()
                        .timer(Duration::from_millis(PULSE_TICK_MS))
                        .await;
                    let alive = view.update(cx, |view, cx| {
                        if let Some(engine) = &mut view.engine
                            && engine.observe(&mut view.player)
                        {
                            // A lost engine outranks an earlier click.
                            if let Some(error) = &view.input_error
                                && !engine.lost()
                            {
                                view.player.engine_status = Some(error.clone());
                            }
                            cx.notify();
                        }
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
            engine,
            input_error: None,
            focus,
            art: HashMap::new(),
            _pulses: pulses,
            #[cfg(target_os = "linux")]
            x11_size: None,
        }
    }

    /// The host window size for the player's current state.
    pub fn desk(player: &Player, options: &Options) -> (f32, f32) {
        Layout::arrange(player, options.desk.then_some(MOCK_DESK)).desk
    }

    /// Applies an action, then resizes the host window if the open windows changed.
    pub fn act(&mut self, action: Action, window: &mut Window, cx: &mut Context<Self>) {
        self.input_error = None;
        let was_open = self.player.output_open;
        let select_for_setup = matches!(action, Action::PlayTrack(_)) && self.player.needs_output();
        let action = if action == Action::PlayPause && self.player.needs_output() {
            Action::SetPalette(Palette::Output, true)
        } else {
            action
        };
        if action == Action::AddFile {
            self.pick_path(false, cx);
        } else if let Some(result) = self
            .engine
            .as_ref()
            .and_then(|engine| engine.transport(action, &self.player))
        {
            if let Err(error) = result {
                self.show_error(error);
            } else if select_for_setup {
                self.player.apply(Action::SetPalette(Palette::Output, true));
            }
        } else if self.engine.is_some() && !action.live_presentation() {
            self.show_error("Open the desktop controller for DSP settings.".into());
        } else {
            self.player.apply(action);
        }
        if !was_open
            && !select_for_setup
            && self.player.output_open
            && self.player.output_setup.can_edit
            && let Some(engine) = &self.engine
            && let Err(error) = engine.discover_outputs()
        {
            self.show_error(error);
        }
        self.fit_window(window);
        cx.notify();
    }

    fn check_context(
        &mut self,
        context: &Option<serde_json::Value>,
        cx: &mut Context<Self>,
    ) -> bool {
        if context != &self.player.engine_context {
            self.show_error("The engine changed. Review the current track and try again.".into());
            cx.notify();
            return false;
        }
        true
    }

    fn show_error(&mut self, error: String) {
        self.player.engine_status = Some(error.clone());
        self.input_error = Some(error);
    }

    fn pick_path(&mut self, directory: bool, cx: &mut Context<Self>) {
        let Some(engine) = &self.engine else {
            return;
        };
        if !self.player.queue_edit_available {
            return;
        }
        let basis = engine.queue_context();
        let picker = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: !directory,
            directories: directory,
            multiple: false,
            prompt: Some("Add to playlist".into()),
        });
        cx.spawn(async move |view, cx| {
            let selection = match picker.await {
                Ok(Ok(Some(paths))) => paths.into_iter().next(),
                Ok(Ok(None)) => return,
                error => {
                    let _ = view.update(cx, |view, cx| {
                        view.show_error(format!("File picker failed: {error:?}"));
                        cx.notify();
                    });
                    return;
                }
            };
            if let Some(path) = selection {
                let _ = view.update(cx, |view, cx| view.add_path(path, basis, cx));
            }
        })
        .detach();
    }

    /// Adds a file or album folder dropped on the compact window.
    pub fn drop_path(&mut self, path: std::path::PathBuf, cx: &mut Context<Self>) {
        if let Some(engine) = &self.engine {
            self.add_path(path, engine.queue_context(), cx);
        }
    }

    fn add_path(
        &mut self,
        path: std::path::PathBuf,
        basis: serde_json::Value,
        cx: &mut Context<Self>,
    ) {
        self.input_error = None;
        cx.spawn(async move |view, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { std::fs::metadata(&path).map(|meta| (path, meta.is_dir())) })
                .await;
            let _ = view.update(cx, |view, cx| {
                let result = result.map_err(|e| e.to_string()).and_then(|(path, dir)| {
                    view.engine
                        .as_ref()
                        .ok_or("Player is closing")?
                        .add(&path, dir, &basis)
                });
                if let Err(error) = result {
                    view.show_error(error);
                }
                cx.notify();
            });
        })
        .detach();
    }

    #[cfg(target_os = "linux")]
    pub(crate) fn set_x11_size(&mut self, native: crate::x11_size::FixedSize, window: &mut Window) {
        self.x11_size = Some(native);
        self.fit_window(window);
    }

    fn fit_window(&mut self, window: &mut Window) {
        let (width, height) = Self::desk(&self.player, &self.options);
        #[cfg(target_os = "linux")]
        if let Some(native) = &mut self.x11_size
            && let Err(error) = native.set((width, height), window.scale_factor())
        {
            eprintln!("Cannot set the X11 player size: {error}");
        }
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
                "enter" => {
                    if let Some(action) = self.player.take_selected_command() {
                        self.act(action, window, cx);
                    }
                }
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
                "space" => self.act(Action::PlayPause, window, cx),
                "o" if command => self.act(Action::AddFile, window, cx),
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
        if self.engine.is_some() {
            desk = desk.on_drop(cx.listener(|view, paths: &gpui::ExternalPaths, _, cx| {
                let [path] = paths.paths() else {
                    view.show_error("Drop one file or folder at a time.".into());
                    cx.notify();
                    return;
                };
                view.drop_path(path.clone(), cx);
            }));
        }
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
            desk = desk.child(match self.engine.as_ref() {
                Some(engine) => palettes::live_signal(engine.signal_rows(), rect, &theme, cx),
                None => palettes::signal(player, &theme, rect, cx),
            });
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
