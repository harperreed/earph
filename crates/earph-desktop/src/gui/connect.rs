// ABOUTME: Presents explicit owner attachment, launch, disconnect, and shutdown controls.
// ABOUTME: Keeps runtime paths and executable drafts separate from connection observations.
use super::{GuiApp, UiIntent, app::field};
use eframe::egui;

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
            app.controller.handle(UiIntent::Disconnect);
        }
    });
    ui.collapsing("First-time Music Assistant pairing", |ui| {
        first_pairing(ui, &app.runtime)
    });
    ui.collapsing("Use a paired Music Assistant server", |ui| {
        paired_server(ui, app)
    });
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

fn first_pairing(ui: &mut egui::Ui, runtime: &str) {
    use std::path::Path;
    ui.label("Open a terminal in this desktop session. Run each command in order. Earph uses your desktop keyring.");
    let client = std::env::current_exe()
        .ok()
        .map(|p| p.with_file_name("earph"));
    let quote = |path: &str| {
        (Path::new(path).is_absolute() && !path.chars().any(char::is_control))
            .then(|| format!("'{}'", path.replace('\'', "'\\''")))
    };
    let Some((client, runtime)) = client
        .as_deref()
        .and_then(Path::to_str)
        .and_then(quote)
        .zip(quote(runtime))
    else {
        ui.label("Use the packaged Earph app and enter an absolute runtime directory above to see the commands.");
        return;
    };
    let command = format!("{client} --runtime {runtime} sendspin");
    ui.label("Create a player identity once. If Earph says it already exists, continue with the next command.");
    ui.monospace(format!("{command} init"));
    ui.label("Show the player’s permanent secret token in your private terminal.");
    ui.monospace(format!("{command} token"));
    ui.label("Replace SERVER-IP with your Music Assistant server’s numeric IP address. Use its own port and path if they differ.");
    ui.monospace(format!(
        "{command} pair --server 'ws://SERVER-IP:8927/sendspin'"
    ));
    ui.label("While pair waits, enter the permanent secret token only in Music Assistant’s player setup.");
    ui.label("When the terminal reports paired, open Use a paired Music Assistant server. Choose Read paired servers and select that server.");
}

fn paired_server(ui: &mut egui::Ui, app: &mut GuiApp) {
    ui.label("Read the paired identities from your desktop keyring. Enter the address of the matching server.");
    if ui
        .add_enabled(
            !app.controller.reading_paired_servers(),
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
            [key] => Some(key.clone()),
            _ => None,
        };
    }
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
    field(
        ui,
        "Server address (ws://IP:PORT/PATH)",
        "paired-server-address",
        &mut app.paired_server,
        2048,
    );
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
