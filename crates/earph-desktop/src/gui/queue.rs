// ABOUTME: Shows observed local queue entries and submits explicit edits with captured context.
// ABOUTME: Starts a selected track only when the listener presses Play on an approved output.
use super::{GuiApp, UiIntent, app::field};
use crate::TransportView;
use earph_core::control::{Command, SourceKind};
use eframe::egui;
use std::{path::Path, sync::Arc};

pub(super) fn show(ui: &mut egui::Ui, app: &mut GuiApp) {
    ui.heading("Local queue");
    ui.label("Drop music files or folders here to add them to the queue.");
    let files = ui.input_mut(|input| std::mem::take(&mut input.raw.dropped_files));
    if !files.is_empty() {
        app.controller.drop_music(files);
    }
    if app
        .controller
        .capabilities()
        .is_some_and(|caps| !caps.sources.contains(&SourceKind::LocalFile))
    {
        ui.label("Local file playback is unavailable.");
    } else {
        playback_button(ui, &mut app.controller);
    }
    field(ui, "File path", "queue-file-path", &mut app.file, 2048);
    let editable = app.controller.queue_edit_available();
    let mut command = None;
    if ui
        .add_enabled(editable, egui::Button::new("Add file"))
        .clicked()
    {
        command = Some(Command::QueueAppend {
            path: app.file.clone(),
        });
    }
    field(
        ui,
        "Folder path",
        "queue-folder-path",
        &mut app.folder,
        2048,
    );
    ui.horizontal(|ui| {
        if ui
            .add_enabled(editable, egui::Button::new("Add folder"))
            .clicked()
        {
            command = Some(Command::QueueAppendDirectory {
                path: app.folder.clone(),
            });
        }
        if ui
            .add_enabled(
                app.controller.attached(),
                egui::Button::new("Refresh queue"),
            )
            .clicked()
        {
            app.controller.handle(UiIntent::Refresh);
        }
        if ui
            .add_enabled(editable, egui::Button::new("Clear selection"))
            .clicked()
        {
            command = Some(Command::QueueSelect { id: None });
        }
    });
    if app.controller.queue_stale() {
        ui.label("Queue is stale or awaiting its owner/revision fence.");
    }
    if let Some(queue) = app.controller.queue() {
        ui.label(format!(
            "{} entries. Selected: {}",
            queue.total,
            queue.selected.as_ref().map_or("none", |id| id.as_str())
        ));
        for (index, entry) in queue.entries.iter().enumerate() {
            ui.push_id(entry.id.as_str(), |ui| {
                ui.group(|ui| {
                    let name = Path::new(&entry.path)
                        .file_name()
                        .map_or_else(|| entry.path.clone(), |p| p.to_string_lossy().into_owned());
                    ui.label(format!("{}: {} ({})", index + 1, name, entry.id.as_str()));
                    ui.label(format!("Preparation: {:?}", entry.status));
                    if let Some(state) = app.controller.state() {
                        if state.active_entry_id.as_ref() == Some(&entry.id) {
                            ui.label("Active entry");
                        }
                        if state.reserved_next_entry_id.as_ref() == Some(&entry.id) {
                            ui.label("Reserved next entry");
                        }
                    }
                    ui.horizontal_wrapped(|ui| {
                        if ui
                            .add_enabled(editable, egui::Button::new("Select"))
                            .clicked()
                        {
                            command = Some(Command::QueueSelect {
                                id: Some(entry.id.clone()),
                            });
                        }
                        if ui
                            .add_enabled(editable && index > 0, egui::Button::new("Move up"))
                            .clicked()
                        {
                            command = Some(Command::QueueMove {
                                id: entry.id.clone(),
                                new_index: index - 1,
                            });
                        }
                        if ui
                            .add_enabled(
                                editable && index + 1 < queue.total,
                                egui::Button::new("Move down"),
                            )
                            .clicked()
                        {
                            command = Some(Command::QueueMove {
                                id: entry.id.clone(),
                                new_index: index + 1,
                            });
                        }
                        if ui
                            .add_enabled(editable, egui::Button::new("Remove"))
                            .clicked()
                        {
                            command = Some(Command::QueueRemove {
                                id: entry.id.clone(),
                            });
                        }
                    });
                    ui.collapsing("Local path", |ui| {
                        ui.label(&entry.path);
                    });
                });
            });
        }
    } else {
        ui.label("No fenced queue observation yet.");
    }
    if let Some(command) = command
        && let Some(state) = app.controller.queue_basis()
    {
        app.controller.handle(UiIntent::QueueEdit {
            basis: Arc::new(state.clone()),
            command,
        });
    }
}

fn playback_button(ui: &mut egui::Ui, controller: &mut super::GuiController) {
    let state = controller.state();
    let selected = controller.queue().and_then(|queue| queue.selected.as_ref());
    let pause = state.is_some_and(|state| {
        state.source == Some(SourceKind::LocalFile)
            && state.transport == TransportView::Playing
            && !state.muted
            && selected.is_none_or(|id| Some(id) == state.active_entry_id.as_ref())
    });
    let enabled = if pause {
        controller.control_edit_available()
    } else {
        controller.play_local_available()
            && state.is_some_and(|state| {
                state.session_id.is_none() || state.source == Some(SourceKind::LocalFile)
            })
    };
    if ui
        .add_enabled(
            enabled,
            egui::Button::new(if pause { "Pause" } else { "Play" }),
        )
        .clicked()
        && let Some(state) = state
    {
        let basis = Arc::new(state.clone());
        controller.handle(if pause {
            UiIntent::ControlEdit {
                basis,
                command: Command::Pause,
            }
        } else {
            UiIntent::PlayLocal {
                basis,
                takeover: false,
                entry_id: selected.cloned(),
            }
        });
    }
}
