// ABOUTME: Presents explicit owner attachment, launch, disconnect, and shutdown controls.
// ABOUTME: Keeps runtime paths and executable drafts separate from connection observations.
use super::{GuiApp, UiIntent, app::field};
use super::{PairingDisplay, PairingSession};
use eframe::egui;
use std::sync::Arc;

pub(super) struct WindowPairing {
    session: Arc<PairingSession>,
    runtime: String,
    server: String,
    owner: Option<earph_core::ids::OwnerId>,
    read_id: Option<earph_core::ids::RequestId>,
}

pub(super) fn show(ui: &mut egui::Ui, app: &mut GuiApp) {
    ui.heading("Connect to the local owner");
    ui.label(
        "Enter an absolute private runtime path of at most 60 UTF-8 bytes. Its parent must exist.",
    );
    field(
        ui,
        "Runtime directory",
        "runtime-directory",
        &mut app.runtime,
        2048,
    );
    field(
        ui,
        "Owner executable",
        "owner-executable",
        &mut app.executable,
        4096,
    );
    if app.native_executable.is_some() {
        ui.label("Leave the executable blank to use the engine beside this app.");
    }
    ui.label(
        "Start local engine launches this exact executable. Attachment never starts an engine.",
    );
    ui.horizontal_wrapped(|ui| {
        let can_attach = !app.controller.attached() && !app.controller.busy();
        if ui
            .add_enabled(can_attach, egui::Button::new("Attach"))
            .clicked()
        {
            app.controller.handle(UiIntent::Attach {
                runtime: app.runtime.clone(),
            });
        }
        if ui
            .add_enabled(can_attach, egui::Button::new("Start local engine"))
            .clicked()
        {
            app.launch_owner();
        }
        if ui
            .add_enabled(
                app.controller.attached(),
                egui::Button::new("Reconnect / Refresh"),
            )
            .clicked()
        {
            app.controller.handle(UiIntent::Refresh);
        }
        if ui
            .add_enabled(app.controller.attached(), egui::Button::new("Disconnect"))
            .clicked()
        {
            app.pairing = None;
            app.controller.handle(UiIntent::Disconnect);
        }
    });
    let panel = ui.collapsing("Music Assistant", |ui| paired_server(ui, app));
    if panel.header_response.clicked() || panel.body_returned.is_none() {
        app.pairing = None;
    }
    ui.label(format!(
        "Host observation: {:?}",
        app.controller.host_status()
    ));
    if let Some(runtime) = app.controller.runtime() {
        ui.label(format!("Attached path: {runtime}"));
    }
    ui.label("Quitting Earph stops playback and the local engine.");
    ui.label("Disconnect does not cancel a command already sent to the owner.");
    if ui
        .add_enabled(
            app.controller.connected(),
            egui::Button::new("Stop engine and quit…"),
        )
        .clicked()
    {
        app.confirm_shutdown = true;
    }
    if app.confirm_shutdown {
        ui.group(|ui| {
            ui.label("Shutdown affects playback and every attached controller.");
            ui.label("Confirm only if you want the shared local engine to stop.");
            ui.horizontal(|ui| {
                if ui.button("Confirm engine shutdown").clicked() {
                    app.confirm_shutdown = false;
                    app.controller.handle(UiIntent::ShutdownAndQuit);
                }
                if ui.button("Keep engine running").clicked() {
                    app.confirm_shutdown = false;
                }
            });
        });
    }
}

fn paired_server(ui: &mut egui::Ui, app: &mut GuiApp) {
    ui.label("Enter your Music Assistant server address. Pair a new server or read the servers already in your keyring.");
    field(
        ui,
        "Server address (ws://IP:PORT/PATH)",
        "paired-server-address",
        &mut app.paired_server,
        2048,
    );
    let owner = app
        .controller
        .state()
        .filter(|_| app.controller.connected())
        .and_then(|state| state.owner_id.clone());
    if app.pairing.as_ref().is_some_and(|p| {
        p.runtime != app.runtime
            || p.server != app.paired_server
            || (p.read_id.is_none() && p.owner != owner)
    }) {
        app.pairing = None;
        app.paired_key = None;
        app.paired_read = None;
    }
    if app.pairing.is_none()
        && ui
            .add_enabled(
                !app.paired_server.is_empty()
                    && !app.runtime.is_empty()
                    && !app.controller.reading_paired_servers(),
                egui::Button::new("Pair with Music Assistant"),
            )
            .clicked()
    {
        app.paired_key = None;
        app.paired_read = None;
        app.pairing = Some(WindowPairing {
            session: PairingSession::start(app.runtime.clone(), None, app.paired_server.clone()),
            runtime: app.runtime.clone(),
            server: app.paired_server.clone(),
            owner,
            read_id: None,
        });
    }
    let mut required_key = None;
    if let Some(pairing) = &mut app.pairing {
        let mut dismiss = "Cancel pairing";
        match pairing.session.poll() {
            PairingDisplay::Waiting => {
                ui.label("Open Earph’s player setup in Music Assistant to get your code.");
            }
            PairingDisplay::Code { formatted } => {
                ui.label("Enter this one-time code in Music Assistant’s player setup.");
                ui.monospace(formatted);
            }
            PairingDisplay::Finishing => {
                ui.label("Saving the paired server…");
            }
            PairingDisplay::Paired { server_key } => {
                if pairing.read_id.is_none()
                    && let Ok(read_id) = super::request_id()
                {
                    app.paired_read = Some((app.runtime.clone(), read_id.clone()));
                    pairing.read_id = Some(read_id.clone());
                    app.controller.handle(UiIntent::ReadPaired {
                        read_id,
                        runtime: app.runtime.clone(),
                        keychain: None,
                    });
                }
                let matching = pairing.read_id.is_some()
                    && pairing.read_id.as_ref() == app.controller.paired_read_id();
                if matching && app.controller.paired_servers().contains(&server_key) {
                    app.paired_key = Some(server_key.clone());
                    ui.label("Music Assistant is paired. Start the Engine with this server.");
                } else if app.controller.reading_paired_servers() {
                    ui.label("Checking the saved server identity…");
                } else {
                    ui.label("Could not confirm the paired identity in this keyring. Read paired servers again.");
                }
                required_key = Some(server_key);
                dismiss = "Dismiss pairing result";
            }
            PairingDisplay::Failed { message } => {
                ui.label(message);
                dismiss = "Dismiss pairing result";
            }
            PairingDisplay::Canceled => {}
        }
        if ui.button(dismiss).clicked() {
            if required_key.is_some() && required_key != app.paired_key {
                app.paired_read = None;
                app.paired_key = None;
            }
            app.pairing = None;
        }
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_millis(100));
    }
    if ui
        .add_enabled(
            app.pairing.is_none() && !app.controller.reading_paired_servers(),
            egui::Button::new("Read paired servers"),
        )
        .clicked()
    {
        app.paired_key = None;
        if let Ok(read_id) = super::request_id() {
            app.paired_read = Some((app.runtime.clone(), read_id.clone()));
            app.controller.handle(UiIntent::ReadPaired {
                read_id,
                runtime: app.runtime.clone(),
                keychain: None,
            });
        }
    }
    let matching = app.paired_read.as_ref().is_some_and(|(runtime, id)| {
        runtime == &app.runtime && Some(id) == app.controller.paired_read_id()
    });
    let servers = if matching {
        app.controller.paired_servers()
    } else {
        &[]
    };
    if app
        .paired_key
        .as_ref()
        .is_none_or(|key| !servers.contains(key))
    {
        app.paired_key = match servers {
            [key] if required_key.as_ref().is_none_or(|expected| key == expected) => {
                Some(key.clone())
            }
            _ => None,
        };
    }
    if required_key.is_none() {
        if let [key] = servers {
            ui.label("One paired server found.");
            ui.collapsing("Public server identity", |ui| {
                ui.monospace(key);
            });
        } else {
            for key in servers {
                ui.radio_value(&mut app.paired_key, Some(key.clone()), key);
            }
        }
    }
    if let Some(state) = app
        .controller
        .state()
        .filter(|state| app.controller.can_stop_for_setup(state))
    {
        if ui.button("Stop this idle Engine for setup").clicked() {
            let basis = std::sync::Arc::new(state.clone());
            app.controller.handle(UiIntent::StopIdleForSetup { basis });
        }
    } else if app.controller.attached() {
        ui.label("An Engine is running. Starting with a different server requires a new Engine.");
    }
    let can_launch = !app.controller.attached()
        && !app.controller.busy()
        && app.paired_key.is_some()
        && !app.paired_server.is_empty();
    if ui
        .add_enabled(
            can_launch,
            egui::Button::new("Start Engine with paired server"),
        )
        .clicked()
        && let Some(server_key) = app.paired_key.clone()
    {
        app.controller.handle(UiIntent::LaunchPaired {
            runtime: app.runtime.clone(),
            keychain: None,
            server: app.paired_server.clone(),
            server_key,
        });
    }
    if app.controller.paired_setup_configured() {
        ui.label("The Engine is configured. Choose an output and use Join configured Sendspin server to connect.");
    }
}
