// ABOUTME: Owns the worker's explicit Core Audio stream and bounded prebuffer.
// ABOUTME: Uses route-specific restart evidence and drains through the native completion boundary.
use super::activity::ActivityTracker;
use super::*;
use earph_coreaudio::{CoreAudioOutput, OutputState, SignalPermission, WriteProgress};
use std::{
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};

static RESTART_REQUIRED: AtomicBool = AtomicBool::new(false);
static DIAGNOSTICS: FaultReporter = FaultReporter::new();
fn error(error: earph_coreaudio::CoreAudioError) -> EngineError {
    if error.code == ErrorCode::OutputFault && error.os_status.is_some() {
        RESTART_REQUIRED.store(true, Ordering::Release);
    }
    EngineError::new(error.code, error.message)
}
fn report_fault(
    operation: &'static str,
    error: Option<earph_coreaudio::CoreAudioError>,
    progress: Option<earph_coreaudio::OutputProgress>,
) {
    if let Some(sender) = DIAGNOSTICS.get() {
        // Bounded, best-effort diagnostics never delay native close or terminal publication.
        // The original native error and first-fault latch remain authoritative if this queue fills.
        let _ = sender.try_send(FaultDiagnostic {
            operation,
            error,
            progress,
        });
    }
}
fn open_error(operation: &'static str, failure: earph_coreaudio::CoreAudioError) -> EngineError {
    report_fault(operation, Some(failure), None);
    error(failure)
}
fn counters(
    restart_cursor: Option<u64>,
    operation: &'static str,
    progress: earph_coreaudio::OutputProgress,
) -> Result<Counters, EngineError> {
    if progress.fault {
        report_fault(operation, None, Some(progress));
        return Err(EngineError::new(
            ErrorCode::OutputFault,
            "Core Audio output faulted; explicit recovery is required",
        ));
    }
    Ok(Counters {
        submitted: progress.submitted_frames,
        consumed: None,
        restart_cursor,
        delay: None,
        basis: if progress.queue_acquired_frames.is_some() {
            "audio_queue_sample_time_not_audible_position"
        } else if progress.measurement_boundary == "audio_unit_render_callback_delivery" {
            "audio_unit_render_callback_delivery"
        } else {
            "core_audio_ioproc_delivery_not_audible_position"
        },
        starved: progress.queue_starved_frames,
    })
}
/// Reads the latency that the opened device reports. The reads start no IO.
fn reported_latency(native: &CoreAudioOutput, request: &OutputRequest) -> Option<DeviceLatency> {
    if native.report().unit_client_format.is_some() {
        let frames = earph_coreaudio::output_latency(&native.report().observed)
            .frames_at(request.format.sample_rate_hz(), true)?;
        return Some(DeviceLatency {
            frames,
            basis: "audio_unit_callback_plus_reported_device_latency_not_audible_position",
        });
    }
    device_latency(
        &earph_coreaudio::output_latency(&native.report().observed),
        request,
    )
}
pub(in crate::output) struct NativeOutput {
    native: CoreAudioOutput,
    request: OutputRequest,
    reservation: std::sync::Arc<crate::runtime::OwnerLock>,
    /// Read when the native output opened, and again after each reopen.
    latency: Option<DeviceLatency>,
    policy: LocalOutputPolicy,
    started_with_silence: bool,
    drain_deadline: Option<Instant>,
    complete: Option<Counters>,
    activity: ActivityTracker,
    #[cfg(test)]
    start_permission: Option<SignalPermission>,
}
impl NativeOutput {
    pub(in crate::output) fn open(
        config: &OutputConfiguration,
        format: PcmFormat,
        epochs: Epochs,
        reservation: std::sync::Arc<crate::runtime::OwnerLock>,
        policy: LocalOutputPolicy,
    ) -> Result<Self, EngineError> {
        if RESTART_REQUIRED.load(Ordering::Acquire) {
            return Err(EngineError::new(
                ErrorCode::OutputFault,
                "native output recovery requires an owner process restart",
            ));
        }
        if DIAGNOSTICS
            .get_or_start(|| spawn_fault_reporter(std::io::stderr()))
            .is_err()
        {
            return Err(EngineError::new(
                ErrorCode::OutputFault,
                "native fault diagnostics could not start",
            ));
        }
        let request = request(config, format)?;
        let native = Self::prepare(&request, epochs, &reservation, policy)
            .map_err(|failure| open_error("open", failure))?;
        Ok(Self {
            latency: reported_latency(&native, &request),
            native,
            request,
            reservation,
            policy,
            started_with_silence: false,
            drain_deadline: None,
            complete: None,
            activity: ActivityTracker::opened(epochs),
            #[cfg(test)]
            start_permission: None,
        })
    }
    fn prepare(
        request: &OutputRequest,
        epochs: Epochs,
        reservation: &Arc<OwnerLock>,
        policy: LocalOutputPolicy,
    ) -> Result<CoreAudioOutput, earph_coreaudio::CoreAudioError> {
        let open = match policy {
            LocalOutputPolicy::SystemDefault => CoreAudioOutput::open_reserved,
            LocalOutputPolicy::SameRate => CoreAudioOutput::open_local_reserved,
            LocalOutputPolicy::AllowConversion => CoreAudioOutput::open_standard_local_reserved,
        };
        open(request.clone(), epochs, reservation.clone())
    }
    /// Closes the native output and opens a fresh one for the same request.
    fn reopen(
        &mut self,
        epochs: Epochs,
        close: &'static str,
        open: &'static str,
    ) -> Result<(), EngineError> {
        self.native
            .close()
            .map_err(|failure| self.native_error(close, failure))?;
        self.activity.closed();
        self.native = Self::prepare(&self.request, epochs, &self.reservation, self.policy)
            .map_err(|failure| open_error(open, failure))?;
        self.activity.reopened();
        self.latency = reported_latency(&self.native, &self.request);
        self.started_with_silence = false;
        self.drain_deadline = None;
        self.complete = None;
        Ok(())
    }
    fn native_error(
        &self,
        operation: &'static str,
        failure: earph_coreaudio::CoreAudioError,
    ) -> EngineError {
        report_fault(operation, Some(failure), Some(self.native.progress()));
        error(failure)
    }
    fn counters(&self, operation: &'static str) -> Result<Counters, EngineError> {
        let progress = self.native.progress();
        let restart = self
            .native
            .restart_cursor_frames()
            .map_err(|failure| self.native_error(operation, failure))?;
        counters(restart, operation, progress)
    }
    fn signal_permission(&self) -> SignalPermission {
        #[cfg(test)]
        if let Some(permission) = self.start_permission {
            return permission;
        }
        SignalPermission::Granted
    }
    fn start_ready(&mut self, eof: bool) -> Result<(), EngineError> {
        if self.native.state() == OutputState::Prepared
            && self.native.submitted_frames() > 0
            && (eof
                || self.native.submitted_frames()
                    >= if self.native.report().unit_client_format.is_some() {
                        u64::from(self.request.ring_frames)
                    } else {
                        u64::from(self.request.buffer_frames) * 2
                    })
        {
            let permission = self.signal_permission();
            self.activity
                .start(|| self.native.start(permission))
                .map_err(|failure| self.native_error("start", failure))?;
        }
        Ok(())
    }
}
impl Output for NativeOutput {
    fn reservation_for(&self, config: &OutputConfiguration) -> Option<Arc<OwnerLock>> {
        (config.backend == OutputBackend::CoreAudio && config.endpoint == self.request.device_uid)
            .then(|| self.reservation.clone())
    }
    fn activity(&self) -> Option<earph_core::session::OutputActivity> {
        Some(self.activity.snapshot())
    }
    fn local_output_policy(&self) -> LocalOutputPolicy {
        self.policy
    }
    fn audio_storage_bytes(&self) -> Result<u64, EngineError> {
        self.native.audio_storage_bytes().map_err(error)
    }
    fn is_running(&self) -> bool {
        self.native.state() == OutputState::Running
            && !self.native.initial_restart_cursor_pending()
            && (!self.started_with_silence || self.native.submitted_frames() != 0)
    }
    fn observation(&self) -> Result<BackendObservation, EngineError> {
        backend_observation(
            self.native.report(),
            self.native.audio_storage_bytes().map_err(error)?,
        )
    }
    fn write(
        &mut self,
        block: &PcmBlock,
        offset: usize,
        frames: usize,
    ) -> Result<Option<usize>, EngineError> {
        // Start only an already acknowledged prefix. A start error must not hide this write's acceptance.
        self.start_ready(false)?;
        let result = self
            .activity
            .write(|| self.native.write(block, offset, frames))
            .map_err(|failure| self.native_error("write", failure))?;
        match result {
            WriteProgress::Accepted { frames } => Ok(Some(frames)),
            WriteProgress::WouldBlock => Ok(None),
        }
    }
    fn write_local(
        &mut self,
        block: &PcmBlock,
        offset: usize,
        frames: usize,
        allow_silent_start: bool,
    ) -> Result<Option<usize>, EngineError> {
        if self.request.route == PlaybackRoute::Float32Compatibility
            && self.native.submitted_frames() == 0
        {
            if allow_silent_start && self.native.supports_silent_start() {
                if !self.started_with_silence {
                    let permission = self.signal_permission();
                    self.activity
                        .start(|| self.native.start_silent(permission))
                        .map_err(|failure| self.native_error("silent_start", failure))?;
                    self.started_with_silence = true;
                    return Ok(None);
                }
                if !self
                    .native
                    .silent_start_ready()
                    .map_err(|failure| self.native_error("startup_clock", failure))?
                {
                    return Ok(None);
                }
            } else if self.started_with_silence {
                // A newly applied ceiling may not inherit even an exclusively silent startup.
                self.reopen(block.header().epochs, "startup_cancel", "startup_reopen")?;
            }
        }
        self.write(block, offset, frames)
    }
    fn initial_restart_cursor_pending(&self) -> bool {
        self.native.initial_restart_cursor_pending()
    }
    fn progress(&mut self) -> Result<Counters, EngineError> {
        self.complete.map_or_else(|| self.counters("progress"), Ok)
    }
    fn flush(&mut self) -> Result<(), EngineError> {
        self.native
            .flush()
            .map_err(|failure| self.native_error("flush", failure))
    }
    fn device_latency(&self) -> Option<DeviceLatency> {
        self.latency
    }
    fn hold_local_output(&mut self) -> Result<bool, EngineError> {
        if !self.native.uses_converted_local_callback() || self.complete.is_some() {
            return Ok(false);
        }
        match self.native.state() {
            OutputState::Running => self
                .native
                .pause()
                .map_err(|e| self.native_error("pause", e))?,
            OutputState::Prepared | OutputState::Paused => {}
            _ => return Ok(false),
        }
        self.drain_deadline = None;
        Ok(true)
    }
    fn resume_held_output(&mut self) -> Result<(), EngineError> {
        if self.native.state() == OutputState::Prepared {
            // The worker starts this output after it finishes prebuffering.
            return Ok(());
        }
        let permission = self.signal_permission();
        self.activity
            .start(|| self.native.resume(permission))
            .map_err(|e| self.native_error("resume", e))
    }
    fn suspend(&mut self, epochs: Epochs) -> Result<Counters, EngineError> {
        if self.started_with_silence && self.native.submitted_frames() == 0 {
            // With no source admitted, closing the queue discards only backend-owned silence.
            let progress = self.native.progress();
            self.reopen(epochs, "suspend_close", "suspend_reopen")?;
            return counters(Some(0), "source_free_suspend", progress);
        }
        if self.native.state() == OutputState::Running {
            self.native
                .pause()
                .map_err(|failure| self.native_error("suspend_pause", failure))?;
        }
        let progress = self.counters("suspend_progress")?;
        self.reopen(epochs, "suspend_close", "suspend_reopen")?;
        Ok(progress)
    }
    fn discard(&mut self, epochs: Epochs) -> Result<(), EngineError> {
        // A starting AudioQueue has no restart position yet, and a pause without one faults it.
        // Closing needs none.
        self.reopen(epochs, "discard_close", "discard_reopen")
    }
    fn finish(&mut self) -> Result<Option<Counters>, EngineError> {
        if let Some(complete) = self.complete {
            return Ok(Some(complete));
        }
        let deadline = *self
            .drain_deadline
            .get_or_insert_with(|| Instant::now() + Duration::from_secs(5));
        self.native
            .finish()
            .map_err(|failure| self.native_error("finish", failure))?;
        self.start_ready(true)?;
        let progress = self.counters("finish_progress")?;
        if progress.submitted == 0
            || self
                .native
                .scheduled_output_complete()
                .map_err(|failure| self.native_error("finish_presentation", failure))?
                == Some(true)
        {
            // Completion may first be observed above. Read its proven final prefix before disposal.
            let progress = self.counters("finish_complete")?;
            self.native
                .close()
                .map_err(|failure| self.native_error("finish_close", failure))?;
            self.activity.closed();
            self.complete = Some(progress);
            return Ok(Some(progress));
        }
        if Instant::now() >= deadline {
            report_fault("finish_deadline", None, Some(self.native.progress()));
            return Err(EngineError::new(
                ErrorCode::OutputFault,
                "Core Audio scheduled handoff remained pending or unknown",
            ));
        }
        Ok(None)
    }
    fn wait(&mut self) -> Result<(), EngineError> {
        std::thread::sleep(Duration::from_millis(1));
        Ok(())
    }
    fn stop(&mut self) -> Result<(), EngineError> {
        self.native
            .close()
            .map_err(|failure| self.native_error("stop", failure))?;
        self.activity.closed();
        Ok(())
    }
}

impl Drop for NativeOutput {
    fn drop(&mut self) {
        if let Err(failure) = self.native.close() {
            let _ = self.native_error("drop_close", failure);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use earph_core::{
        audio::{ChannelLayout, MemoryBudget, PcmRepresentation},
        ids::{DeviceId, ProfileId},
        safety::{FidelityPolicy, VolumeMode},
    };

    #[test]
    #[ignore = "requires the explicitly selected private virtual Core Audio output"]
    fn local_pause_discards_only_priming_and_one_source_frame_drains() {
        let uid =
            std::env::var("EARPH_TEST_VIRTUAL_UID").expect("select the private virtual output");
        let device = earph_coreaudio::inspect(&uid).unwrap();
        let format =
            PcmFormat::new(48000, ChannelLayout::Stereo, PcmRepresentation::Signed16).unwrap();
        let config = OutputConfiguration {
            backend: OutputBackend::CoreAudio,
            route: OutputRoute::System,
            endpoint: uid,
            device_id: DeviceId::new("virtual-pause").unwrap(),
            profile_id: ProfileId::new("virtual-pause").unwrap(),
            period_frames: 64,
            buffer_frames: device.buffer_frames.checked_mul(4).unwrap(),
            volume_mode: VolumeMode::Software,
            fidelity: FidelityPolicy::CompatibleConversion,
        };
        let epochs = Epochs::default();
        let block = PcmBlock::prepare(format, 1, epochs, MemoryBudget::default()).unwrap();
        let reservation = crate::output::reservation::acquire(&config).unwrap();
        let mut output = NativeOutput::open(
            &config,
            format,
            epochs,
            reservation,
            LocalOutputPolicy::SystemDefault,
        )
        .unwrap();

        output.start_permission = Some(SignalPermission::Denied);
        assert_eq!(
            output.write_local(&block, 0, 1, true).unwrap_err().code,
            ErrorCode::SafetyPolicyBlocked
        );
        assert_eq!(output.native.state(), OutputState::Prepared);
        output.start_permission = Some(SignalPermission::Granted);
        assert_eq!(output.write_local(&block, 0, 1, true).unwrap(), None);
        assert_eq!(output.native.state(), OutputState::Running);
        let idle_payload = output.native.progress();
        assert_eq!(idle_payload.submitted_frames, 0);
        assert_eq!(idle_payload.queue_acquired_frames, Some(0));
        assert_eq!(idle_payload.queue_enqueued_frames, Some(0));
        let held = output.suspend(epochs).unwrap();
        assert_eq!(held.restart_cursor, Some(0));
        assert_eq!(held.submitted, 0);

        assert_eq!(output.write_local(&block, 0, 1, true).unwrap(), None);
        // A newly applied frame ceiling drops a silence-only generation before accepting source PCM.
        assert_eq!(output.write_local(&block, 0, 1, false).unwrap(), Some(1));
        assert_eq!(output.native.state(), OutputState::Prepared);
        assert_eq!(output.native.submitted_frames(), 1);
        output.discard(epochs).unwrap();

        let deadline = Instant::now() + Duration::from_secs(2);
        while output.write_local(&block, 0, 1, true).unwrap().is_none() {
            assert!(
                Instant::now() < deadline,
                "silent startup did not acquire a clock"
            );
            output.wait().unwrap();
        }
        assert_eq!(output.native.submitted_frames(), 1);
        let completed = loop {
            if let Some(final_counts) = output.finish().unwrap() {
                break final_counts;
            }
            assert!(
                Instant::now() < deadline,
                "one-frame output did not complete"
            );
            output.wait().unwrap();
        };
        assert_eq!(completed.submitted, 1);
        assert_eq!(completed.restart_cursor, Some(1));
        output.stop().unwrap();
    }

    #[test]
    #[ignore = "requires a real interleaved float32 output; run the explicit Mac native gate"]
    fn denied_prebuffer_start_never_hides_an_accepted_native_prefix() {
        let device = earph_coreaudio::devices()
            .unwrap()
            .devices
            .into_iter()
            .find(|device| {
                device.alive
                    && device.output_streams.len() == 1
                    && device.output_streams[0].virtual_format.format_flags & !64 == 9
                    && device.output_streams[0].virtual_format.bits_per_channel == 32
                    && [1, 2].contains(&device.output_streams[0].virtual_format.channels_per_frame)
            })
            .expect("silent native test requires an interleaved float32 mono/stereo output");
        let before = earph_coreaudio::inspect(&device.uid).unwrap();
        let observed = &device.output_streams[0].virtual_format;
        assert_eq!(observed.sample_rate_hz.fract(), 0.0);
        let format = PcmFormat::new(
            observed.sample_rate_hz as u32,
            if observed.channels_per_frame == 1 {
                ChannelLayout::Mono
            } else {
                ChannelLayout::Stereo
            },
            PcmRepresentation::Signed24,
        )
        .unwrap();
        let config = OutputConfiguration {
            backend: OutputBackend::CoreAudio,
            route: OutputRoute::System,
            endpoint: device.uid.clone(),
            device_id: DeviceId::new("silent-start-test").unwrap(),
            profile_id: ProfileId::new("silent-start-test").unwrap(),
            period_frames: device.buffer_frames,
            buffer_frames: device.buffer_frames.checked_mul(4).unwrap(),
            volume_mode: VolumeMode::Software,
            fidelity: FidelityPolicy::CompatibleConversion,
        };
        let reservation = crate::output::reservation::acquire(&config).unwrap();
        let mut output = NativeOutput::open(
            &config,
            format,
            Epochs::default(),
            reservation,
            LocalOutputPolicy::SystemDefault,
        )
        .unwrap();
        output.start_permission = Some(SignalPermission::Denied);
        let frames = device.buffer_frames as usize;
        let mut block =
            PcmBlock::prepare(format, frames, Epochs::default(), MemoryBudget::default()).unwrap();
        for sequence in 0..2 {
            block
                .set_span(
                    Epochs::default(),
                    sequence,
                    sequence * frames as u64,
                    frames as u64,
                )
                .unwrap();
            assert_eq!(output.write(&block, 0, frames).unwrap(), Some(frames));
        }
        let accepted = output.native.progress().submitted_frames;
        assert_eq!(accepted, frames as u64 * 2);
        let activity = output.activity().unwrap();
        assert_eq!(activity.sdk_write_attempts, 2);
        assert_eq!(activity.accepted_frames, accepted);
        assert_eq!(activity.sdk_start_attempts, 0);
        block
            .set_span(Epochs::default(), 2, accepted, frames as u64)
            .unwrap();
        assert_eq!(
            output.write(&block, 0, frames).unwrap_err().code,
            ErrorCode::SafetyPolicyBlocked
        );
        let progress = output.native.progress();
        assert_eq!(progress.submitted_frames, accepted);
        assert_eq!(progress.callback_delivered_frames, 0);
        assert!(progress.queue_acquired_frames.is_some());
        assert_eq!(output.native.state(), OutputState::Prepared);
        let activity = output.activity().unwrap();
        assert_eq!(activity.sdk_write_attempts, 2);
        assert_eq!(activity.accepted_frames, accepted);
        assert_eq!(activity.sdk_start_attempts, 1);
        output.stop().unwrap();
        assert!(output.activity().unwrap().close_confirmed);
        drop(output);
        let after = earph_coreaudio::inspect(&device.uid).unwrap();
        assert_eq!(before.nominal_rate_hz, after.nominal_rate_hz);
        assert_eq!(before.buffer_frames, after.buffer_frames);
        assert_eq!(before.hog_owner_pid, after.hog_owner_pid);
        assert_eq!(
            serde_json::to_value(before.output_streams).unwrap(),
            serde_json::to_value(after.output_streams).unwrap()
        );
    }
}
