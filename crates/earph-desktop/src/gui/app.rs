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
    pub(super) runtime: String,
    pub(super) executable: String,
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
}
impl GuiApp {
    fn for_window(context: &egui::Context) -> Self {
        let context = context.clone();
        let mut controller = GuiController::new();
        controller.wake_on_reply = Some(std::sync::Arc::new(move || context.request_repaint()));
        Self::new(controller)
    }
    pub fn new(controller: GuiController) -> Self {
        let executable = std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(|p| p.join("earph-engine")))
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        Self {
            controller,
            runtime: String::new(),
            executable,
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
        }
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
        Box::new(|cc| Ok(Box::new(GuiApp::for_window(&cc.egui_ctx)))),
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
pub(super) fn executable(text: &str) -> PathBuf {
    PathBuf::from(text)
}

#[cfg(test)]
mod repaint_tests {
    use super::super::workflow::test_common::Owner;
    use super::*;
    use std::sync::mpsc;
    use std::time::Duration;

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
        let mut app = GuiApp::for_window(&context);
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
