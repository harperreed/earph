// ABOUTME: Samples the selected direct PCM through the owner's existing device-query lane.
// ABOUTME: Presents a retained driver observation only while its captured output binding matches.
use super::*;
use crate::TransportView;
use earph_core::{control::OutputRoute, devices::DeviceEvidenceAction};

pub(super) fn is_gain(command: &Command) -> bool {
    matches!(
        command,
        Command::DevicesEvidence {
            action: DeviceEvidenceAction::ObserveDriverGain { .. },
            ..
        }
    )
}

fn open_alsa(state: &StateView) -> Option<&str> {
    let output = state.output.as_ref()?;
    (state.owner_id.is_some()
        && state.session_id.is_some()
        && !state.shutdown_requested
        && state.source == Some(SourceKind::LocalFile)
        && matches!(
            state.transport,
            TransportView::Buffering | TransportView::Playing | TransportView::Paused
        )
        && output.backend == OutputBackend::Alsa
        && output.route == OutputRoute::DirectHardware
        && state.playback.as_ref()?.backend.as_ref()?.backend == OutputBackend::Alsa)
        .then_some(output.endpoint.as_str())
}

impl GuiController {
    fn latest_driver_gain(&self) -> Option<&RequestRecord> {
        self.model()
            .records()
            .iter()
            .rev()
            .find(|record| is_gain(&record.request.envelope().payload))
    }
    fn current_driver_gain(&self, record: &RequestRecord) -> bool {
        let envelope = record.request.envelope();
        let Command::DevicesEvidence {
            endpoint,
            action:
                DeviceEvidenceAction::ObserveDriverGain {
                    expected_epochs,
                    expected_device_epoch,
                },
            ..
        } = &envelope.payload
        else {
            return false;
        };
        !record.owner_changed
            && self.connected()
            && self.state().is_some_and(|s| {
                s.owner_id == envelope.owner_id
                    && s.zone_id == envelope.zone_id
                    && s.session_id == envelope.session_id
                    && s.epochs == *expected_epochs
                    && s.device_epoch == *expected_device_epoch
                    && open_alsa(s) == Some(endpoint.as_str())
            })
    }
    pub(in crate::gui) fn driver_gain_available(&self) -> bool {
        self.control_edit_available()
            && self
                .capabilities()
                .is_some_and(|c| c.devices.backends.contains(&OutputBackend::Alsa))
            && self.state().and_then(open_alsa).is_some()
            && !self.latest_driver_gain().is_some_and(|r| {
                self.current_driver_gain(r)
                    && matches!(
                        r.presentation,
                        Presentation::Queued | Presentation::Accepted | Presentation::Uncertain
                    )
            })
    }
    pub(super) fn sample_driver_gain(&mut self, basis: Arc<StateView>) -> Result<(), String> {
        if !self.driver_gain_available()
            || !self
                .state()
                .is_some_and(|current| same_context(current, &basis))
        {
            return Err(
                "Refresh the selected open direct ALSA output before reading driver gain".into(),
            );
        }
        let endpoint = open_alsa(&basis).ok_or("The observed direct ALSA PCM is unavailable")?;
        let command = Command::DevicesEvidence {
            backend: OutputBackend::Alsa,
            endpoint: endpoint.to_owned(),
            action: DeviceEvidenceAction::ObserveDriverGain {
                expected_epochs: basis.epochs,
                expected_device_epoch: basis.device_epoch,
            },
        };
        self.device_read(basis, command)
    }
    pub(in crate::gui) fn driver_gain_text(&self) -> String {
        if self.waiting_queue_edit().is_some_and(is_gain) {
            return "Driver gain read waiting".into();
        }
        let Some(record) = self.latest_driver_gain() else {
            return "Sampled driver gain unknown".into();
        };
        if !self.current_driver_gain(record) {
            return "Previous driver gain sample is stale".into();
        }
        if let Some(Ok(Reply::Receipt(receipt))) = &record.outcome {
            if let Some(ResultView::DeviceDriverGain(read)) = &receipt.result {
                let levels = read.gain.map_or_else(
                    || "unknown".to_owned(),
                    |gain| {
                        let [left, right] = gain.channel_centidb;
                        let switch = if gain.playback_enabled {
                            "enabled"
                        } else {
                            "disabled"
                        };
                        format!(
                            "left {left} centidB, right {right} centidB, playback switch {switch}"
                        )
                    },
                );
                let boundary = match read.read_boundary {
                    earph_core::devices::DriverGainBoundary::AlsaUsbMixer => "ALSA USB mixer",
                };
                return format!(
                    "Sampled driver gain {levels} ({boundary}, owner monotonic time {} ns)",
                    read.completed_monotonic_ns
                );
            }
            if let Some(error) = &receipt.error {
                return format!("Driver gain unknown ({:?}, {})", error.code, error.message);
            }
        }
        if let Some(Ok(Reply::OwnerError(error))) = &record.outcome {
            return format!(
                "Driver gain unknown ({:?}, {})",
                error.error.code, error.error.message
            );
        }
        match record.presentation {
            Presentation::Queued | Presentation::Accepted => "Driver gain read pending".into(),
            status => format!("Driver gain unknown ({status:?})"),
        }
    }
}
