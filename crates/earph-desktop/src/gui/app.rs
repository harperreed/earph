// ABOUTME: Renders the native Earph controller with opaque local Light and Dark choices.
// ABOUTME: Owns local drafts while the workflow retains actual owner observations.
use super::{
    GuiController, UiIntent, connect, correction, diagnostics, graph_editor::GraphIntentEditor,
    output, packages, profiles, queue, receipts, signal_path, status, transport,
};
use eframe::egui;
use std::{path::PathBuf, time::Instant};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum View {
    Connect,
    Queue,
    Output,
    Profiles,
    SignalPath,
}
pub struct GuiApp {
    pub(super) controller: GuiController,
    pub(super) cover_texture: Option<(
        std::sync::Arc<earph_core::queue::QueueCover>,
        egui::TextureHandle,
    )>,
    pub(super) runtime: String,
    pub(super) executable: String,
    pub(super) native_executable: Option<PathBuf>,
    pub(super) file: String,
    pub(super) folder: String,
    pub(super) output: output::Draft,
    pub(super) transport: transport::Draft,
    pub(super) profiles: profiles::Draft,
    pub(super) correction: correction::Draft,
    pub(super) packages: packages::Draft,
    pub(super) graph: GraphIntentEditor,
    view: View,
    dark: bool,
    applied_theme: Option<bool>,
    pub(super) confirm_shutdown: bool,
    pub(super) pairing: Option<connect::WindowPairing>,
    pub(super) paired_server: String,
    pub(super) paired_read: Option<(String, earph_core::ids::RequestId)>,
    pub(super) paired_key: Option<String>,
}
impl GuiApp {
    fn for_window(context: &egui::Context, runtime: Option<PathBuf>) -> Self {
        let context = context.clone();
        let mut controller = GuiController::new();
        controller.wake_on_reply = Some(std::sync::Arc::new(move || context.request_repaint()));
        let mut app = Self::new(controller);
        if let Some(runtime) = runtime.and_then(|path| path.into_os_string().into_string().ok()) {
            app.runtime = runtime;
            app.launch_owner();
            if app.controller.error().is_none() {
                app.view = View::Queue;
            }
        }
        app
    }
    pub fn new(controller: GuiController) -> Self {
        let path = std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(|p| p.join("earph-engine")))
            .unwrap_or_default();
        let (executable, native_executable) = match path.into_os_string().into_string() {
            Ok(text) => (text, None),
            Err(path) => (String::new(), Some(PathBuf::from(path))),
        };
        Self {
            controller,
            cover_texture: None,
            runtime: String::new(),
            executable,
            native_executable,
            file: String::new(),
            folder: String::new(),
            output: output::Draft::default(),
            transport: transport::Draft::default(),
            profiles: profiles::Draft::default(),
            correction: correction::Draft::default(),
            packages: packages::Draft::default(),
            graph: GraphIntentEditor::default(),
            view: View::Connect,
            dark: true,
            applied_theme: None,
            confirm_shutdown: false,
            pairing: None,
            paired_server: String::new(),
            paired_read: None,
            paired_key: None,
        }
    }
    pub(super) fn launch_owner(&mut self) {
        let executable = match &self.native_executable {
            Some(path) if self.executable.is_empty() => path.clone(),
            _ => PathBuf::from(&self.executable),
        };
        self.controller.handle(UiIntent::Launch {
            runtime: self.runtime.clone(),
            executable,
        });
    }
    pub fn draw(&mut self, ui: &mut egui::Ui) {
        if self.applied_theme != Some(self.dark) {
            ui.ctx().options_mut(|o| o.sync_window_theme = false);
            ui.ctx().set_theme(if self.dark {
                egui::Theme::Dark
            } else {
                egui::Theme::Light
            });
            self.applied_theme = Some(self.dark);
        }
        egui::CentralPanel::default()
            .frame(egui::Frame::central_panel(ui.style()).fill(ui.visuals().panel_fill))
            .show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.heading("Earph");
                    ui.selectable_value(&mut self.dark, false, "Light");
                    ui.selectable_value(&mut self.dark, true, "Dark");
                    if ui.button("Quit").clicked() {
                        self.pairing = None;
                        self.controller.handle(UiIntent::Quit);
                    }
                });
                status::show(ui, &mut self.controller);
                diagnostics::waiting(ui, &self.controller);
                ui.separator();
                ui.horizontal_wrapped(|ui| {
                    for (view, title) in [
                        (View::Connect, "Connect"),
                        (View::Queue, "Queue"),
                        (View::Output, "Output / Safety"),
                        (View::Profiles, "Profiles / DSP"),
                        (View::SignalPath, "Signal Path / Recovery"),
                    ] {
                        ui.selectable_value(&mut self.view, view, title);
                    }
                });
                ui.separator();
                if self.view != View::Connect {
                    self.pairing = None;
                }
                egui::ScrollArea::vertical().show(ui, |ui| {
                    match self.view {
                        View::Connect => connect::show(ui, self),
                        View::Queue => queue::show(ui, self),
                        View::Output => output::show(ui, self),
                        View::Profiles => profiles::show(ui, self),
                        View::SignalPath => signal_path::show(ui, &mut self.controller),
                    }
                    ui.separator();
                    receipts::show(ui, &mut self.controller);
                });
            });
    }
}
impl eframe::App for GuiApp {
    fn clear_color(&self, visuals: &egui::Visuals) -> [f32; 4] {
        visuals.panel_fill.to_normalized_gamma_f32()
    }
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.controller.tick(Instant::now());
        if ui.ctx().input(|i| i.viewport().close_requested()) && !self.controller.ready_to_close() {
            self.pairing = None;
            // Closing the only window quits Earph, and Quit stops playback.
            self.controller.handle(UiIntent::Quit);
            ui.ctx()
                .send_viewport_cmd(egui::ViewportCommand::CancelClose);
        }
        self.draw(ui);
        if self.controller.ready_to_close() {
            ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
        }
        ui.ctx()
            .request_repaint_after(self.controller.tick_interval());
    }
}
pub fn run() -> eframe::Result {
    eframe::run_native(
        "Earph",
        eframe::NativeOptions {
            renderer: eframe::Renderer::Glow,
            viewport: egui::ViewportBuilder::default()
                .with_inner_size([1100.0, 820.0])
                .with_min_inner_size([760.0, 580.0]),
            ..Default::default()
        },
        Box::new(|cc| {
            Ok(Box::new(GuiApp::for_window(
                &cc.egui_ctx,
                earph_engine::default_player_runtime().and_then(|p| std::path::absolute(p).ok()),
            )))
        }),
    )
}
pub(super) fn field(ui: &mut egui::Ui, label: &str, id: &str, text: &mut String, limit: usize) {
    let label = ui.label(label);
    ui.add(
        egui::TextEdit::singleline(text)
            .id(egui::Id::unique(id))
            .char_limit(limit)
            .desired_width(f32::INFINITY),
    )
    .labelled_by(label.id);
}

#[cfg(test)]
mod repaint_tests {
    use super::super::workflow::test_common::Owner;
    use super::*;
    use std::sync::mpsc;
    use std::time::Duration;

    #[test]
    fn window_startup_observes_the_existing_idle_owner_without_a_connect_gesture() {
        let owner = Owner::start();
        let expected = owner.state();
        let mut app = GuiApp::for_window(&egui::Context::default(), Some(owner.runtime.clone()));
        let deadline = Instant::now() + Duration::from_secs(5);
        while app.controller.state().is_none() {
            app.controller.tick(Instant::now());
            assert!(
                Instant::now() < deadline,
                "window did not attach to the existing owner"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
        let state = app.controller.state().unwrap();
        assert_eq!(state.owner_id, expected.owner_id);
        assert_eq!(state.revision, expected.revision);
        assert!(state.muted && state.source.is_none() && state.output.is_none());
        assert!(matches!(
            app.controller.host_status(),
            super::super::HostStatus::AttachedExisting { .. }
        ));
    }

    #[test]
    fn completed_owner_read_wakes_the_window_without_another_timer_tick() {
        let owner = Owner::start();
        let context = egui::Context::default();
        let (send, wake) = mpsc::channel();
        context.set_request_repaint_callback(move |repaint| {
            if repaint.delay.is_zero() {
                let _ = send.send(());
            }
        });
        let mut app = GuiApp::for_window(&context, None);
        app.controller.handle(UiIntent::Attach {
            runtime: owner.runtime.to_str().unwrap().into(),
        });
        app.controller.tick(Instant::now());
        wake.recv_timeout(Duration::from_secs(2))
            .expect("completed owner read must wake the waiting window");
        app.controller.tick(Instant::now());
        assert!(app.controller.state().is_some());
    }
}
