// ABOUTME: Gives the playback worker one bounded output interface.
// ABOUTME: Preserves backend timing uncertainty instead of inventing DAC positions.
use crate::runtime::OwnerLock;
use earph_core::{
    EngineError, ErrorCode,
    audio::{PcmBlock, PcmFormat},
    control::{OutputBackend, OutputConfiguration, OutputRoute},
    ids::Epochs,
    session::{BackendObservation, ObservedStreamFormat, PreservationState},
};
use std::sync::Arc;
#[cfg(any(target_os = "macos", test))]
mod coreaudio;
mod reservation;

#[derive(Debug, Clone, Copy)]
pub(crate) struct Counters {
    pub submitted: u64,
    pub consumed: Option<u64>,
    pub restart_cursor: Option<u64>,
    pub delay: Option<u64>,
    pub basis: &'static str,
    /// Frames of output time that passed with nothing queued since this output opened.
    /// `None` means that the backend fails a call instead, as an ALSA underrun does.
    pub starved: Option<u64>,
}
/// The latency that an output device reports beyond the frames that `Counters` cover.
/// It is a device report, never an audible position.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct DeviceLatency {
    /// Frames at the rate of the opened format.
    pub frames: u64,
    /// The measurement boundary of a delay that includes these frames.
    pub basis: &'static str,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum LocalOutputPolicy {
    SystemDefault,
    SameRate,
    AllowConversion,
}

pub(crate) trait Output {
    #[cfg(target_os = "linux")]
    fn driver_gain_lease(&mut self) -> Option<earph_alsa::DriverGainLease> {
        None
    }

    /// Keeps the same endpoint reserved while the worker replaces its stopped native stream.
    fn reservation_for(&self, _config: &OutputConfiguration) -> Option<Arc<OwnerLock>> {
        None
    }
    /// Policy used when this output opened. A newly applied profile can precede the next settings snapshot.
    fn local_output_policy(&self) -> LocalOutputPolicy {
        LocalOutputPolicy::SystemDefault
    }
    /// Retains the converter and queued audio across a transport-only pause when supported.
    fn hold_local_output(&mut self) -> Result<bool, EngineError> {
        Ok(false)
    }
    fn resume_held_output(&mut self) -> Result<(), EngineError> {
        Err(EngineError::new(
            ErrorCode::InternalFault,
            "output has no retained pause",
        ))
    }
    /// Actual adapter audio capacity, excluding metadata and opaque native storage.
    fn audio_storage_bytes(&self) -> Result<u64, EngineError>;
    fn is_running(&self) -> bool;
    fn observation(&self) -> Result<BackendObservation, EngineError>;
    fn activity(&self) -> Option<earph_core::session::OutputActivity> {
        None
    }
    /// Native underruns that failed a call since this output opened.
    /// `None` means that the backend fails no call on an underrun, so it has no such count.
    fn underruns(&self) -> Option<u64> {
        None
    }
    fn write(
        &mut self,
        block: &PcmBlock,
        offset: usize,
        frames: usize,
    ) -> Result<Option<usize>, EngineError>;
    /// Local playback can permit a source-free start on an unconstrained system output.
    fn write_local(
        &mut self,
        block: &PcmBlock,
        offset: usize,
        frames: usize,
        _allow_silent_start: bool,
    ) -> Result<Option<usize>, EngineError> {
        self.write(block, offset, frames)
    }
    /// True only while CoreAudio awaits its first valid client clock within its startup deadline.
    fn initial_restart_cursor_pending(&self) -> bool {
        false
    }
    fn progress(&mut self) -> Result<Counters, EngineError>;
    /// Hands every accepted frame to the device, including a tail that fills no whole device buffer.
    /// Call it when no more frames follow for now. An output that holds no tail back does nothing.
    fn flush(&mut self) -> Result<(), EngineError> {
        Ok(())
    }
    /// Returns the latency that the device reported when this output last opened.
    /// `None` means that the backend reports none.
    fn device_latency(&self) -> Option<DeviceLatency> {
        None
    }
    fn suspend(&mut self, epochs: Epochs) -> Result<Counters, EngineError>;
    /// Drops unplayed audio and reprepares the output for other audio.
    /// Unlike `suspend`, it reports no position, so it also works while the output still starts.
    fn discard(&mut self, epochs: Epochs) -> Result<(), EngineError> {
        self.suspend(epochs).map(|_| ())
    }
    /// Reprepares the same stream after a native underrun failed the last call.
    /// Returns false when that failure was no underrun. The output then stays failed.
    fn recover(&mut self, _epochs: Epochs) -> Result<bool, EngineError> {
        Ok(false)
    }
    fn finish(&mut self) -> Result<Option<Counters>, EngineError>;
    fn wait(&mut self) -> Result<(), EngineError>;
    fn stop(&mut self) -> Result<(), EngineError>;
}

/// A separate typed owner with close-only controls. It has no PCM processing API.
pub(crate) struct DsdOutput {
    #[cfg(target_os = "linux")]
    native: earph_alsa::DopOutput,
    #[cfg(target_os = "linux")]
    _reservation: Arc<OwnerLock>,
}
impl DsdOutput {
    pub fn open(
        config: &OutputConfiguration,
        stream: earph_core::dop::DopStream,
    ) -> Result<Self, EngineError> {
        #[cfg(target_os = "linux")]
        {
            if config.backend != OutputBackend::Alsa {
                return Err(DSD_UNSUPPORTED);
            }
            let format = PcmFormat::new(
                stream.bit_rate_hz / 16,
                stream.channels,
                earph_core::audio::PcmRepresentation::Signed24,
            )?;
            let reservation = reservation::acquire(config)?;
            prepare_alsa_fault_reporter();
            let native = earph_alsa::DopOutput::open(
                earph_alsa::OpenRequest {
                    schema_version: 1,
                    device: config.endpoint.clone(),
                    route: match config.route {
                        OutputRoute::System => earph_alsa::Route::System,
                        OutputRoute::DirectHardware => earph_alsa::Route::DirectHardware,
                    },
                    format,
                    period_frames: config.period_frames,
                    buffer_frames: config.buffer_frames,
                },
                stream,
            )
            .map_err(error)?;
            native.audio_storage_bytes().map_err(error)?;
            if native.report().observed.format != format {
                return Err(DSD_UNSUPPORTED);
            }
            Ok(Self {
                native,
                _reservation: reservation,
            })
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = (config, stream);
            Err(DSD_UNSUPPORTED)
        }
    }
    pub fn submitted(&self) -> u64 {
        #[cfg(target_os = "linux")]
        {
            self.native.submitted_frames()
        }
        #[cfg(not(target_os = "linux"))]
        {
            0
        }
    }
    pub fn observation(
        &mut self,
        epochs: Epochs,
    ) -> Result<earph_core::dop::DsdOutputObservation, EngineError> {
        #[cfg(target_os = "linux")]
        {
            let progress = self.native.progress().map_err(error)?;
            let report = self.native.report();
            let format = ObservedStreamFormat::from(report.observed.format);
            Ok(earph_core::dop::DsdOutputObservation {
                output_epochs: epochs,
                submitted_carrier_frames: progress.submitted_frames,
                estimated_consumed_carrier_frames: Some(progress.estimated_consumed_frames),
                backend_delay_carrier_frames: Some(progress.backend_delay_frames),
                consumption_basis: progress.measurement_boundary,
                backend: BackendObservation {
                    backend: OutputBackend::Alsa,
                    device_identity_sha256: self.native.opened_device_identity(),
                    audio_storage_bytes: self.native.audio_storage_bytes().map_err(error)?,
                    client_format: format.clone(),
                    device_format: (report.requested.route == earph_alsa::Route::DirectHardware)
                        .then_some(format),
                    measurement_boundary: "alsa_client_negotiation",
                    preservation: PreservationState::Unverified,
                },
            })
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = epochs;
            Err(DSD_UNSUPPORTED)
        }
    }
    pub fn write(
        &mut self,
        block: &earph_core::dop::DopBlock,
        offset: usize,
        frames: usize,
    ) -> Result<Option<usize>, EngineError> {
        #[cfg(target_os = "linux")]
        {
            self.native
                .write(block, offset, frames, earph_alsa::SignalPermission::Granted)
                .map(|progress| match progress {
                    earph_alsa::WriteProgress::Accepted { frames } => Some(frames),
                    earph_alsa::WriteProgress::WouldBlock => None,
                })
                .map_err(error)
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = (block, offset, frames);
            Err(DSD_UNSUPPORTED)
        }
    }
    pub fn wait(&mut self) -> Result<(), EngineError> {
        #[cfg(target_os = "linux")]
        {
            self.native.wait_ready(1).map(|_| ()).map_err(error)
        }
        #[cfg(not(target_os = "linux"))]
        {
            Err(DSD_UNSUPPORTED)
        }
    }
    pub fn stop(&mut self) -> Result<(), EngineError> {
        #[cfg(target_os = "linux")]
        {
            self.native.stop().map_err(error)
        }
        #[cfg(not(target_os = "linux"))]
        {
            Err(DSD_UNSUPPORTED)
        }
    }
}
pub(crate) const DSD_UNSUPPORTED: EngineError = EngineError::new(
    ErrorCode::CapabilityUnsupported,
    "Earph can't play DSD on this output.",
);

pub(crate) fn open(
    config: &OutputConfiguration,
    format: PcmFormat,
    epochs: Epochs,
) -> Result<Box<dyn Output>, EngineError> {
    open_replacing(config, format, epochs, None)
}

pub(crate) fn open_replacing(
    config: &OutputConfiguration,
    format: PcmFormat,
    epochs: Epochs,
    previous: Option<&dyn Output>,
) -> Result<Box<dyn Output>, EngineError> {
    open_with_local_policy(
        config,
        format,
        epochs,
        previous,
        LocalOutputPolicy::SystemDefault,
    )
}

pub(crate) fn open_with_local_policy(
    config: &OutputConfiguration,
    format: PcmFormat,
    epochs: Epochs,
    previous: Option<&dyn Output>,
    policy: LocalOutputPolicy,
) -> Result<Box<dyn Output>, EngineError> {
    #[cfg(not(target_os = "macos"))]
    let _ = policy;
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    let reserve = || match previous.and_then(|output| output.reservation_for(config)) {
        Some(reservation) => Ok(reservation),
        None => reservation::acquire(config),
    };
    #[cfg(target_os = "linux")]
    {
        if config.backend != OutputBackend::Alsa {
            return Err(EngineError::new(
                ErrorCode::CapabilityUnsupported,
                "selected output backend is unavailable on this host",
            ));
        }
        let reservation = reserve()?;
        prepare_alsa_fault_reporter();
        let native = earph_alsa::AlsaOutput::open(
            earph_alsa::OpenRequest {
                schema_version: 1,
                device: config.endpoint.clone(),
                route: match config.route {
                    OutputRoute::System => earph_alsa::Route::System,
                    OutputRoute::DirectHardware => earph_alsa::Route::DirectHardware,
                },
                format,
                period_frames: config.period_frames,
                buffer_frames: config.buffer_frames,
            },
            epochs,
        )
        .map_err(error)?;
        verified_output(ReservedAlsa {
            native,
            reservation,
        })
    }
    #[cfg(target_os = "macos")]
    {
        if config.backend != OutputBackend::CoreAudio {
            return Err(EngineError::new(
                ErrorCode::CapabilityUnsupported,
                "selected output backend is unavailable on this host",
            ));
        }
        verified_output(coreaudio::NativeOutput::open(
            config,
            format,
            epochs,
            reserve()?,
            policy,
        )?)
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    {
        let _ = (config, format, epochs, previous);
        Err(EngineError::new(
            ErrorCode::CapabilityUnsupported,
            "local playback output is not implemented on this host",
        ))
    }
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn verified_output(output: impl Output + 'static) -> Result<Box<dyn Output>, EngineError> {
    // Validate actual storage accounting before transferring native output ownership.
    output.audio_storage_bytes()?;
    Ok(Box::new(output))
}

#[cfg(target_os = "linux")]
static ALSA_FAULTS: crate::diagnostic_writer::FaultReporter<earph_alsa::AlsaError> =
    crate::diagnostic_writer::FaultReporter::new();

#[cfg(target_os = "linux")]
fn prepare_alsa_fault_reporter() {
    use std::io::Write;
    let _ = ALSA_FAULTS.get_or_start(|| {
        crate::diagnostic_writer::spawn(|error: earph_alsa::AlsaError| {
            writeln!(
                std::io::stderr().lock(),
                "{}",
                serde_json::json!({"backend_fault": error})
            )
        })
    });
}

#[cfg(target_os = "linux")]
fn error(error: earph_alsa::AlsaError) -> EngineError {
    if error.native_errno.is_some()
        && let Some(reporter) = ALSA_FAULTS.get()
    {
        let _ = reporter.try_send(error);
    }
    EngineError::new(error.code, error.message)
}
#[cfg(target_os = "linux")]
fn counters(progress: earph_alsa::OutputProgress) -> Counters {
    Counters {
        submitted: progress.submitted_frames,
        consumed: Some(progress.estimated_consumed_frames),
        restart_cursor: Some(progress.estimated_consumed_frames),
        delay: Some(progress.backend_delay_frames),
        basis: progress.measurement_boundary,
        starved: None,
    }
}
#[cfg(target_os = "linux")]
struct ReservedAlsa {
    native: earph_alsa::AlsaOutput,
    reservation: Arc<OwnerLock>,
}
#[cfg(target_os = "linux")]
impl Output for ReservedAlsa {
    fn driver_gain_lease(&mut self) -> Option<earph_alsa::DriverGainLease> {
        self.native.driver_gain_lease()
    }
    fn reservation_for(&self, config: &OutputConfiguration) -> Option<Arc<OwnerLock>> {
        (config.backend == OutputBackend::Alsa
            && config.endpoint == self.native.report().requested.device)
            .then(|| self.reservation.clone())
    }
    fn audio_storage_bytes(&self) -> Result<u64, EngineError> {
        self.native.audio_storage_bytes().map_err(error)
    }
    fn is_running(&self) -> bool {
        self.native.state() == earph_alsa::OutputState::Running
    }
    fn observation(&self) -> Result<BackendObservation, EngineError> {
        let report = self.native.report();
        let format = ObservedStreamFormat::from(report.observed.format);
        Ok(BackendObservation {
            backend: OutputBackend::Alsa,
            device_identity_sha256: self.native.opened_device_identity(),
            audio_storage_bytes: self.audio_storage_bytes()?,
            client_format: format.clone(),
            device_format: (report.requested.route == earph_alsa::Route::DirectHardware)
                .then_some(format),
            measurement_boundary: "alsa_client_negotiation",
            preservation: PreservationState::Unverified,
        })
    }
    fn write(
        &mut self,
        block: &PcmBlock,
        offset: usize,
        frames: usize,
    ) -> Result<Option<usize>, EngineError> {
        self.native
            .write(block, offset, frames, earph_alsa::SignalPermission::Granted)
            .map(|progress| match progress {
                earph_alsa::WriteProgress::Accepted { frames } => Some(frames),
                earph_alsa::WriteProgress::WouldBlock => None,
            })
            .map_err(error)
    }
    fn progress(&mut self) -> Result<Counters, EngineError> {
        self.native.progress().map(counters).map_err(error)
    }
    fn suspend(&mut self, epochs: Epochs) -> Result<Counters, EngineError> {
        self.native.suspend(epochs).map(counters).map_err(error)
    }
    fn underruns(&self) -> Option<u64> {
        Some(self.native.underruns())
    }
    fn recover(&mut self, epochs: Epochs) -> Result<bool, EngineError> {
        self.native.recover_underrun(epochs).map_err(error)
    }
    fn finish(&mut self) -> Result<Option<Counters>, EngineError> {
        match self
            .native
            .finish(earph_alsa::SignalPermission::Granted)
            .map_err(error)?
        {
            earph_alsa::DrainProgress::Complete => Ok(Some(Counters {
                submitted: self.native.submitted_frames(),
                consumed: Some(self.native.submitted_frames()),
                restart_cursor: Some(self.native.submitted_frames()),
                delay: Some(0),
                basis: "alsa_client_estimate",
                starved: None,
            })),
            earph_alsa::DrainProgress::WouldBlock => Ok(None),
        }
    }
    fn wait(&mut self) -> Result<(), EngineError> {
        self.native.wait_ready(2).map(|_| ()).map_err(error)
    }
    fn stop(&mut self) -> Result<(), EngineError> {
        self.native.stop().map_err(error)
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    fn config(endpoint: String) -> OutputConfiguration {
        use earph_core::{
            ids::{DeviceId, ProfileId},
            safety::{FidelityPolicy, VolumeMode},
        };
        OutputConfiguration {
            backend: OutputBackend::Alsa,
            route: OutputRoute::System,
            endpoint,
            device_id: DeviceId::new("null").unwrap(),
            profile_id: ProfileId::new("owned-null").unwrap(),
            period_frames: 64,
            buffer_frames: 256,
            volume_mode: VolumeMode::Software,
            fidelity: FidelityPolicy::CompatibleConversion,
        }
    }
    fn private_capture(role: &str) -> std::path::PathBuf {
        use std::os::unix::fs::DirBuilderExt;
        let directory = std::env::temp_dir().join(format!(
            "earph-{role}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::DirBuilder::new()
            .mode(0o700)
            .create(&directory)
            .unwrap();
        directory.join("capture.pcm")
    }
    #[test]
    fn output_trait_reports_actual_alsa_scratch_after_stop() {
        use earph_core::audio::{ChannelLayout, PcmRepresentation};
        let capture = private_capture("storage");
        let config = config(format!("file:{},raw", capture.display()));
        let format =
            PcmFormat::new(48000, ChannelLayout::Stereo, PcmRepresentation::Signed24).unwrap();
        let mut output = open(&config, format, Epochs::default()).unwrap();
        assert_eq!(output.audio_storage_bytes().unwrap(), 384);
        output.stop().unwrap();
        assert_eq!(output.audio_storage_bytes().unwrap(), 384);
        drop(output);
        std::fs::remove_file(&capture).unwrap();
        std::fs::remove_dir(capture.parent().unwrap()).unwrap();
    }
    #[test]
    fn process_exit_releases_an_endpoint_without_running_destructors() {
        use std::{
            io::{BufRead, BufReader, Read},
            process::{Command, Stdio},
        };
        const CHILD: &str = "EARPH_TEST_EXIT_WITH_OUTPUT_RESERVATION";
        if let Ok(endpoint) = std::env::var(CHILD) {
            let _reservation = reservation::acquire(&config(endpoint)).unwrap();
            eprintln!("reserved");
            std::io::stdin().read_exact(&mut [0]).unwrap();
            std::process::exit(0);
        }
        let config = config(format!("crash-release-{}", std::process::id()));
        let mut child = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "output::tests::process_exit_releases_an_endpoint_without_running_destructors",
                "--nocapture",
            ])
            .env(CHILD, &config.endpoint)
            .stdin(Stdio::piped())
            .stderr(Stdio::piped())
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        let mut ready = String::new();
        BufReader::new(child.stderr.take().unwrap())
            .read_line(&mut ready)
            .unwrap();
        assert_eq!(ready.trim(), "reserved");
        assert!(matches!(reservation::acquire(&config), Err(e) if e.code == ErrorCode::SourceBusy));
        std::io::Write::write_all(&mut child.stdin.take().unwrap(), &[1]).unwrap();
        assert!(child.wait().unwrap().success());
        reservation::acquire(&config).unwrap();
    }
    #[test]
    fn pcm_reopen_and_dop_share_one_endpoint_reservation() {
        use earph_core::audio::{ChannelLayout, PcmRepresentation};
        let capture = private_capture("reservation");
        let config = config(format!("file:{},raw", capture.display()));
        let epochs = Epochs::default();
        let format =
            PcmFormat::new(48000, ChannelLayout::Stereo, PcmRepresentation::Signed24).unwrap();
        let stream = earph_core::dop::DopStream {
            bit_rate_hz: 2_822_400,
            channels: ChannelLayout::Stereo,
            epochs,
            source_sample_position: 0,
        };
        let mut pcm = open(&config, format, epochs).unwrap();
        pcm.stop().unwrap();
        let replacement = open_replacing(&config, format, epochs, Some(pcm.as_ref())).unwrap();
        drop(pcm);
        let mut other_profile = config.clone();
        other_profile.profile_id = earph_core::ids::ProfileId::new("headphones").unwrap();
        assert!(
            matches!(DsdOutput::open(&other_profile, stream), Err(e) if e.code == ErrorCode::SourceBusy)
        );
        drop(replacement);
        let dop = DsdOutput::open(&other_profile, stream).unwrap();
        assert!(matches!(open(&config, format, epochs), Err(e) if e.code == ErrorCode::SourceBusy));
        drop(dop);
        drop(open(&config, format, epochs).unwrap());
        assert_eq!(std::fs::metadata(&capture).unwrap().len(), 0);
        std::fs::remove_file(&capture).unwrap();
        std::fs::remove_dir(capture.parent().unwrap()).unwrap();
    }
    #[test]
    fn full_stderr_pipe_does_not_hold_an_alsa_failure() {
        use std::{
            io::{BufRead, BufReader, Write},
            process::{Command, Stdio},
            time::{Duration, Instant},
        };
        let name = "output::tests::full_stderr_pipe_does_not_hold_an_alsa_failure";
        if std::env::var("EARPH_DIAGNOSTIC_TEST_CHILD").as_deref() == Ok(name) {
            let format = PcmFormat::new(
                48000,
                earph_core::audio::ChannelLayout::Stereo,
                earph_core::audio::PcmRepresentation::Signed16,
            )
            .unwrap();
            let _output = open(&config("null".into()), format, Epochs::default()).unwrap();
            println!("reporting-native-fault");
            for _ in 0..64 {
                let native = earph_alsa::AlsaError {
                    code: ErrorCode::OutputFault,
                    message: "ALSA wait failed without recovery or fallback",
                    native_errno: Some(5),
                };
                assert_eq!(error(native).code, ErrorCode::OutputFault);
            }
            return;
        }

        let (mut reader, mut writer) = std::io::pipe().unwrap();
        rustix::io::ioctl_fionbio(&writer, true).unwrap();
        loop {
            match writer.write(&[0; 4096]) {
                Ok(count) => assert!(count > 0),
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => break,
                Err(e) => panic!("fill stderr: {e}"),
            }
        }
        rustix::io::ioctl_fionbio(&writer, false).unwrap();
        let mut child = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", name, "--nocapture"])
            .env("EARPH_DIAGNOSTIC_TEST_CHILD", name)
            .stdout(Stdio::piped())
            .stderr(writer)
            .spawn()
            .unwrap();
        let mut stdout = BufReader::new(child.stdout.take().unwrap());
        assert!(
            (&mut stdout)
                .lines()
                .map_while(Result::ok)
                .any(|s| s.contains("reporting-native-fault"))
        );
        let deadline = Instant::now() + Duration::from_secs(2);
        while child.try_wait().unwrap().is_none() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(2));
        }
        let exited = child.try_wait().unwrap().is_some();
        std::io::copy(&mut reader, &mut std::io::sink()).unwrap();
        assert!(child.wait().unwrap().success());
        assert!(exited, "ALSA failure waited for the stderr reader");
    }

    #[test]
    fn unwritable_diagnostics_preserve_original_backend_error() {
        let name = "output::tests::unwritable_diagnostics_preserve_original_backend_error";
        if std::env::var("EARPH_DIAGNOSTIC_TEST_CHILD").as_deref() != Ok(name) {
            let full = std::fs::OpenOptions::new()
                .write(true)
                .open("/dev/full")
                .unwrap();
            let result = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", name, "--nocapture"])
                .env("EARPH_DIAGNOSTIC_TEST_CHILD", name)
                .stderr(full)
                .output()
                .unwrap();
            assert!(
                result.status.success(),
                "{}",
                String::from_utf8_lossy(&result.stdout)
            );
            return;
        }
        let original = earph_alsa::AlsaError {
            code: ErrorCode::OutputFault,
            message: "ALSA wait failed without recovery or fallback",
            native_errno: Some(5),
        };
        prepare_alsa_fault_reporter();
        let reporter = ALSA_FAULTS.get().unwrap();
        assert_eq!(error(original).code, ErrorCode::OutputFault);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while !matches!(
            reporter.try_send(original),
            Err(std::sync::mpsc::TrySendError::Disconnected(_))
        ) {
            assert!(
                std::time::Instant::now() < deadline,
                "writer did not observe the failed sink"
            );
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        let result = error(original);
        assert_eq!(result.code, ErrorCode::OutputFault);
        assert_eq!(
            result.message,
            "ALSA wait failed without recovery or fallback"
        );
    }
}
