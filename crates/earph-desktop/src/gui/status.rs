// ABOUTME: Displays actual owner safety and transport state with explicit freshness.
// ABOUTME: Keeps Mute and Stop independent of ordinary view work without adding policy.
use super::{GuiController, UiIntent};
use crate::{StateView, TransportView};
use earph_core::ErrorCode;
use earph_core::control::{Command, SourceKind};
use eframe::egui;

pub(super) fn output_recovery(controller: &GuiController) -> Option<&'static str> {
    let state = controller.state()?;
    if !controller.connected() || !state.muted || state.output.is_none() {
        return None;
    }
    recovery_message(state)
}

fn recovery_message(state: &StateView) -> Option<&'static str> {
    let local_failure = state.source == Some(SourceKind::LocalFile) && !state.output_consented;
    match (state.transport, state.error) {
        (TransportView::Suspended, _) => Some(
            "The output changed. Check the connection, then select and approve the output you want before restarting playback.",
        ),
        (TransportView::Failed, Some(code))
            if code == ErrorCode::OutputFault
                || (local_failure && code == ErrorCode::DeviceUnavailable) =>
        {
            if local_failure && state.session_id.is_some() {
                Some(
                    "The selected output is unavailable. Press Stop, reconnect it or choose another output, then approve the output and try again.",
                )
            } else {
                Some(
                    "The selected output is unavailable. Reconnect it or choose another output, then approve it if prompted and try again.",
                )
            }
        }
        (TransportView::Failed, Some(ErrorCode::SourceBusy)) if local_failure => {
            if state.session_id.is_some() {
                Some("Playback is busy. Press Stop, then approve the output and try again.")
            } else {
                Some("Playback is busy. Wait a moment, then approve the output and try again.")
            }
        }
        (TransportView::Failed, Some(ErrorCode::FormatUnsupported)) if local_failure => {
            if state.session_id.is_some() {
                Some(
                    "This audio format is unsupported with the current setup. Press Stop, choose a compatible track, then approve the output and try again.",
                )
            } else {
                Some(
                    "This audio format is unsupported with the current setup. Choose a compatible track, then approve the output and try again.",
                )
            }
        }
        (TransportView::Failed, Some(ErrorCode::FidelityPolicyConflict)) if local_failure => {
            if state.session_id.is_some() {
                Some(
                    "Your audio settings prevent playback in this format. Press Stop, change the profile or choose a compatible track, then approve the output and try again.",
                )
            } else {
                Some(
                    "Your audio settings prevent playback in this format. Change the profile or choose a compatible track, then approve the output and try again.",
                )
            }
        }
        _ => None,
    }
}

pub(super) fn show(ui: &mut egui::Ui, controller: &mut GuiController) {
    // Keep both click targets in place while status messages appear and disappear.
    ui.horizontal(|ui| {
        let enabled = controller.attached() && controller.state().is_some();
        if ui.add_enabled(enabled, egui::Button::new("Mute")).clicked() {
            controller.handle(UiIntent::Mute);
        }
        if ui.add_enabled(enabled, egui::Button::new("Stop")).clicked() {
            controller.handle(UiIntent::Stop);
        }
    });
    let status = controller.playback_action_status();
    ui.horizontal_wrapped(|ui| {
        ui.strong(status);
        if controller.connected()
            && let Some(state) = controller.state()
        {
            if state.muted && status != "Muted" {
                ui.label("Muted");
            } else if !state.muted && state.software_gain_zero {
                ui.label("Silent");
            }
        }
    });
    if !controller.connected() && controller.state().is_some() {
        ui.label("Connection lost. Playback details show the last update.");
    }
    if let Some(message) = output_recovery(controller) {
        ui.label(message);
    }
    if let Some(state) = controller.state() {
        ui.collapsing("Playback details", |ui| {
            playback_details(ui, controller, state)
        });
    } else {
        ui.label("No owner snapshot has been observed.");
    }
    if let Some(command) = controller.waiting_queue_edit() {
        // Command Debug redacts authority; this local preview shows only queue and output intent.
        let intent = match command {
            Command::QueueAppend { path } => format!("QueueAppend {{ path: {path:?} }}"),
            Command::QueueAppendDirectory { path } => {
                format!("QueueAppendDirectory {{ path: {path:?} }}")
            }
            Command::OutputSelect { output } => format!("OutputSelect {{ output: {output:?} }}"),
            _ => format!("{command:?}"),
        };
        ui.label(format!(
            "Foreground action waiting for background observation (not sent): {intent}"
        ));
    } else if controller.queue_edit_pending() {
        ui.label("Foreground action preflight, mutation, or discovery pending. Inspect its receipts below.");
    }
    if let Some(error) = controller.error() {
        ui.group(|ui| {
            ui.label(format!("Action / connection error: {error}"));
        });
    }
}

fn playback_details(ui: &mut egui::Ui, controller: &GuiController, state: &StateView) {
    if let Some(time) = controller.observed_at() {
        ui.label(format!(
            "Last state received {:.1} s ago (local time)",
            time.elapsed().as_secs_f32()
        ));
    }
    ui.label(format!(
        "Owner: {} · Session: {} · Zone: {} · Revision: {}",
        state.owner_id.as_ref().map_or("unknown", |id| id.as_str()),
        state.session_id.as_ref().map_or("none", |id| id.as_str()),
        state.zone_id.as_str(),
        state.revision
    ));
    ui.label(format!(
            "Transport: {:?} · Source: {:?} · Muted: {} · Effective software gain: {} · Finite setting: {:.3} dB",
            state.transport, state.source, state.muted,
            if state.software_gain_zero { "exact zero" } else { "finite" }, state.software_gain_db
        ));
    if let Some(network) = state.network_observation() {
        ui.label(format!(
            "{} HTTP FLAC media: {}; lifecycle: {:?}; total source frames: {}",
            if state.source.is_some() {
                "Current"
            } else {
                "Retained"
            },
            network.binding.media_id.as_str(),
            network.lifecycle,
            network
                .total_frames
                .map_or_else(|| "unknown".into(), |n| n.to_string())
        ));
    } else if state.source == Some(earph_core::control::SourceKind::HttpFlac) {
        ui.label("HTTP FLAC is preparing; received format and total source frames are unknown.");
    }
    if let Some(dsd) = &state.dsd_playback {
        ui.label(format!("DSD source position: {} of {} bits per channel; decoded: {} bits; carrier rate: {} frames per second; qualification: unverified",dsd.source_position_bits,dsd.total_source_bits,dsd.decoded_position_bits,dsd.carrier_format.carrier_rate_hz()));
    }
    ui.label(format!(
        "Caps: software {:.3} dB · hardware {} · consent: {}",
        state.volume_policy.software_cap_db,
        state
            .volume_policy
            .hardware_cap_db
            .map_or_else(|| "unknown".into(), |n| format!("{n:.3} dB")),
        state.output_consented
    ));
    ui.label(format!(
        "Output: {} · Pending operation: {} · Error: {:?}",
        state.output_id.as_ref().map_or("none", |id| id.as_str()),
        state.operation.as_ref().map_or("none", |id| id.as_str()),
        state.error
    ));
    ui.label(format!(
        "Epochs: {:?}; graph {}; device {}; event sequence {}",
        state.epochs, state.graph_epoch, state.device_epoch, state.event_sequence
    ));
    ui.label(format!(
        "Decoded position: {} frames; audible position: {}",
        state.decoded_position_frames,
        state
            .audible_position_frames
            .map_or_else(|| "unknown".into(), |n| format!("{n} frames"))
    ));
    ui.label(format!("Requested output: {:?}", state.output));
    ui.label("Fixed-output arming status is not exposed by State. Software gain does not establish acoustic safety.");
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state() -> crate::StateView {
        let snapshot = earph_core::session::Session::new_owner(
            earph_core::ids::ZoneId::new("main").unwrap(),
            earph_core::ids::OwnerId::new("recovery").unwrap(),
            earph_core::control::ControlLimits::default(),
        )
        .snapshot();
        serde_json::from_value(serde_json::to_value(snapshot).unwrap()).unwrap()
    }

    #[test]
    fn an_approved_output_does_not_get_blame_for_a_credential_failure() {
        let mut read = state();
        read.transport = TransportView::Failed;
        read.error = Some(ErrorCode::DeviceUnavailable);
        read.output_consented = true;
        assert!(recovery_message(&read).is_none());
    }

    #[test]
    fn a_busy_decoder_does_not_send_the_listener_to_another_output() {
        let mut read = state();
        read.source = Some(SourceKind::LocalFile);
        read.transport = TransportView::Failed;
        read.error = Some(ErrorCode::SourceBusy);
        let message = recovery_message(&read).unwrap();
        assert!(
            message.contains("busy") && !message.contains("another output"),
            "{message}"
        );
    }

    #[test]
    fn failed_local_output_names_stop_before_restarting_its_retained_session() {
        let mut read = state();
        read.source = Some(SourceKind::LocalFile);
        read.session_id = Some(earph_core::ids::SessionId::new("failed-local").unwrap());
        read.transport = TransportView::Failed;
        read.error = Some(ErrorCode::DeviceUnavailable);
        let message = recovery_message(&read).unwrap();
        assert!(message.contains("Stop"), "{message}");
        assert!(message.contains("approve"), "{message}");
        read.session_id = None;
        assert!(!recovery_message(&read).unwrap().contains("Stop"));
    }

    #[test]
    fn failed_local_format_names_stop_only_while_the_session_is_retained() {
        let mut read = state();
        read.source = Some(SourceKind::LocalFile);
        read.transport = TransportView::Failed;
        for error in [
            ErrorCode::FormatUnsupported,
            ErrorCode::FidelityPolicyConflict,
        ] {
            read.error = Some(error);
            read.session_id = Some(earph_core::ids::SessionId::new("failed-format").unwrap());
            let message = recovery_message(&read).unwrap();
            assert!(message.contains("Stop"), "{message}");
            assert!(message.contains("compatible track"), "{message}");
            read.session_id = None;
            let message = recovery_message(&read).unwrap();
            assert!(!message.contains("Stop"), "{message}");
            assert!(message.contains("compatible track"), "{message}");
        }
    }

    #[test]
    fn output_recovery_distinguishes_a_changed_route_a_format_error_and_a_missing_file() {
        let mut read = state();
        read.transport = TransportView::Suspended;
        assert!(recovery_message(&read).unwrap().contains("output"));
        read.transport = TransportView::Failed;
        read.source = Some(SourceKind::LocalFile);
        read.error = Some(ErrorCode::FidelityPolicyConflict);
        assert!(recovery_message(&read).unwrap().contains("profile"));
        read.output_consented = true;
        assert!(recovery_message(&read).is_none());
        read.output_consented = false;
        read.error = Some(ErrorCode::AssetInvalid);
        assert!(recovery_message(&read).is_none());
        read.transport = TransportView::Playing;
        read.error = Some(ErrorCode::OutputFault);
        assert!(recovery_message(&read).is_none());
    }
}
