// ABOUTME: Shows observed local queue entries and submits explicit edits with captured context.
// ABOUTME: Starts a selected track only when the listener presses Play on an approved output.
use super::{GuiApp, UiIntent, app::field};
use crate::TransportView;
use earph_core::{
    ErrorCode,
    control::{Command, SourceKind},
    queue::PreparationStatus,
};
use eframe::egui;
use std::{path::Path, sync::Arc};

pub(super) fn show(ui: &mut egui::Ui, app: &mut GuiApp) {
    ui.heading("Local queue");
    show_cover(ui, app);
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
    if let Some(queue) = app.controller.queue() {
        if app.controller.queue_stale() {
            ui.label("Refreshing queue…");
        }
        let unit = if queue.total == 1 { "track" } else { "tracks" };
        ui.label(format!("{} {unit}", queue.total));
        for (index, entry) in queue.entries.iter().enumerate() {
            ui.push_id(entry.id.as_str(), |ui| {
                ui.group(|ui| {
                    let filename = Path::new(&entry.path)
                        .file_name()
                        .and_then(|name| name.to_str())
                        .unwrap_or(&entry.path);
                    let labels = app
                        .controller
                        .current_queue_display()
                        .and_then(|read| read.labels.get(&entry.id));
                    let name = labels
                        .and_then(|tags| tags.title.as_deref())
                        .unwrap_or(filename);
                    ui.strong(format!("{}. {name}", index + 1));
                    if let Some(artist) = labels.and_then(|tags| tags.artist.as_deref()) {
                        ui.label(artist);
                    }
                    ui.label(track_status(entry.status));
                    if queue.selected.as_ref() == Some(&entry.id) {
                        ui.label("Selected");
                    }
                    if let Some(state) = app.controller.state() {
                        if state.active_entry_id.as_ref() == Some(&entry.id) {
                            ui.label("Current track");
                        }
                        if state.reserved_next_entry_id.as_ref() == Some(&entry.id) {
                            ui.label("Up next");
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
                    ui.collapsing("Track details", |ui| {
                        ui.label(&entry.path);
                        ui.label(format!("Queue ID: {}", entry.id.as_str()));
                        ui.label(format!("Preparation: {:?}", entry.status));
                    });
                });
            });
        }
    } else if app.controller.attached() {
        ui.label("Loading queue…");
    } else {
        ui.label("Connect to see your queue.");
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

pub(super) fn track_status(status: PreparationStatus) -> &'static str {
    match status {
        PreparationStatus::Unprepared => "Queued",
        PreparationStatus::Ready { .. } => "Ready",
        PreparationStatus::DsdReady { .. } => "DSD file",
        PreparationStatus::Failed { code } => match code {
            ErrorCode::AssetInvalid => "Couldn’t read this file",
            ErrorCode::FormatUnsupported => "Unsupported audio format",
            ErrorCode::DeviceUnavailable | ErrorCode::OutputFault => "Audio output unavailable",
            ErrorCode::FidelityPolicyConflict => {
                "Audio format conflicts with the playback settings"
            }
            _ => "Couldn’t play this track",
        },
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

fn show_cover(ui: &mut egui::Ui, app: &mut GuiApp) {
    let Some(cover) = app.controller.queue_cover() else {
        app.cover_texture = None;
        return;
    };
    if app
        .cover_texture
        .as_ref()
        .is_none_or(|(prior, _)| !Arc::ptr_eq(prior, cover))
    {
        let Some(rgba) = cover.image.pixels() else {
            return;
        };
        let size = [
            usize::from(cover.image.width),
            usize::from(cover.image.height),
        ];
        let image = egui::ColorImage::from_rgba_unmultiplied(size, &rgba);
        let texture =
            ui.ctx()
                .load_texture("local album cover", image, egui::TextureOptions::LINEAR);
        app.cover_texture = Some((cover.clone(), texture));
    }
    if let Some((_, texture)) = &app.cover_texture {
        ui.add(egui::Image::new(texture).alt_text("Album cover"));
    }
}
