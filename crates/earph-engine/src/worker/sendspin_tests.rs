// ABOUTME: Plays a real Sendspin peer through the real worker and its scheduler into an ALSA file capture.
// ABOUTME: Runs in a child process so its private ALSA configuration reaches no other test.
use super::sendspin::drift_fixture::{self, Scenario};
use super::*;
use crate::sendspin_schedule::{ChunkFacts, Correction, Decision};
use earph_core::{control::*, ids::*, safety::*, sendspin_source::*};
use earph_network::sendspin::*;
use earph_sendspin::{
    pairing::{AttemptId, Candidate, CommitOutcome, PairingRecord, RecordCatalog, RecordUpdate},
    player::{PlayerBinding, PlayerSupport, Volume},
    session::{AdmissionProposal, SessionConfig},
    timing::{Binding, TimePolicy},
};
use std::{
    fs,
    net::{IpAddr, TcpListener, UdpSocket},
    path::{Path, PathBuf},
    process::Command,
    sync::atomic::{AtomicIsize, AtomicUsize},
    time::Instant,
};
#[allow(dead_code, reason = "this test uses a subset of the shared peer")]
#[path = "../../tests/support/sendspin_player_peer.rs"]
pub(super) mod peer;

pub(super) const CHUNK_FRAMES: usize = 1200;
const PREAMBLE_FRAMES: usize = 4800;
const PATTERN_FRAMES: usize = 43200;
/// The scheduler pads an anchor with at most 5 ms of silence.
const ANCHOR_PAD_FRAMES: u64 = 240;
/// Eight chunks. A part lasts 200 ms.
const PART_FRAMES: u64 = 9600;
const PART_US: i64 = 200_000;
const DEADLINE: Duration = Duration::from_secs(10);
const CHILD_DEADLINE: Duration = Duration::from_secs(60);

#[derive(Clone, Copy, Debug)]
pub(super) struct AnchorWait {
    facts: ChunkFacts,
    until_us: i64,
}

#[derive(Debug)]
struct LateAnchor {
    server_us: i64,
    wait: Option<AnchorWait>,
    decision: ChunkFacts,
    skipped_frames: u64,
}

/// Keep the first lost prefix in this isolated process. Print it after all audio has played.
static FIRST_LATE_ANCHOR: std::sync::OnceLock<LateAnchor> = std::sync::OnceLock::new();

pub(super) fn record_anchor(
    wait: &mut Option<AnchorWait>,
    server_us: i64,
    facts: ChunkFacts,
    decision: Decision,
    correction: Correction,
) {
    let skipped_frames = match decision {
        Decision::Wait { until_us } => {
            *wait = Some(AnchorWait { facts, until_us });
            return;
        }
        Decision::DropChunk => facts.frames,
        Decision::Write { skip_frames, .. }
            if skip_frames > 0 && correction == Correction::None =>
        {
            skip_frames
        }
        _ => return,
    };
    let _ = FIRST_LATE_ANCHOR.set(LateAnchor {
        server_us,
        wait: *wait,
        decision: facts,
        skipped_frames,
    });
}

fn isolate(name: &str) -> Option<PathBuf> {
    if std::env::var("EARPH_SENDSPIN_WORKER_CHILD").as_deref() == Ok(name) {
        return Some(
            std::env::var_os("EARPH_SENDSPIN_WORKER_ARTIFACTS")
                .unwrap()
                .into(),
        );
    }
    let directory = earph_test::directory();
    let config = directory.join("alsa.conf");
    let endpoint = crate::alsa_fixture::endpoint(&directory, "capture");
    fs::write(
        &config,
        format!(
            "pcm.null {{ type null }}\npcm.{endpoint} {{ type file slave.pcm null file \"{}\" format raw }}\n",
            directory.join("capture.pcm").display()
        ),
    )
    .unwrap();
    // Log files keep a talkative child from blocking on a full pipe.
    let log = |name: &str| fs::File::create(directory.join(name)).unwrap();
    let mut child = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", name, "--nocapture"])
        .env("EARPH_SENDSPIN_WORKER_CHILD", name)
        .env("EARPH_SENDSPIN_WORKER_ARTIFACTS", &directory)
        .env("ALSA_CONFIG_PATH", config)
        .stdout(log("stdout.log"))
        .stderr(log("stderr.log"))
        .spawn()
        .unwrap();
    // A hung worker must fail this test, so the wait has a deadline.
    let deadline = Instant::now() + CHILD_DEADLINE;
    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break Some(status);
        }
        if Instant::now() >= deadline {
            child.kill().unwrap();
            child.wait().unwrap();
            break None;
        }
        thread::sleep(Duration::from_millis(5));
    };
    assert!(
        status.is_some_and(|status| status.success()),
        "child {status:?}: {} / {}",
        fs::read_to_string(directory.join("stdout.log")).unwrap(),
        fs::read_to_string(directory.join("stderr.log")).unwrap()
    );
    None
}
/// The transport refuses loopback pins, so the peer listens on a private interface.
fn interface() -> IpAddr {
    let socket = UdpSocket::bind("0.0.0.0:0").unwrap();
    socket.connect("192.0.2.1:9").unwrap();
    let address = socket.local_addr().unwrap().ip();
    assert!(matches!(address, IpAddr::V4(ip) if ip.is_private()));
    address
}
struct Services;
impl SendspinServices for Services {
    fn playback_authorized(&self) -> bool {
        true
    }
    fn admission(&mut self, _: AdmissionProposal) -> Operation<Result<bool, DriverError>> {
        Box::pin(async { Ok(true) })
    }
    fn candidate(&mut self, _: AttemptId) -> Operation<Result<Candidate, DriverError>> {
        Box::pin(async { Err(DriverError::Service) })
    }
    fn commit(&mut self, _: AttemptId, _: RecordUpdate) -> Operation<Result<(), CommitOutcome>> {
        Box::pin(async { Err(CommitOutcome::Unchanged) })
    }
}
fn session_config() -> SessionConfig {
    SessionConfig {
        private: peer::CLIENT_PRIVATE,
        pairing_psk: peer::PAIRING_PSK,
        connection_generation: 1,
        hello: serde_json::json!({"name":"Earph fixture","supported_roles":[]}),
        catalog: RecordCatalog::from_committed(
            5,
            vec![PairingRecord {
                server_public: server_public(),
                psk: peer::RECORD_PSK,
                last_used_order: 1,
            }],
            vec![],
        )
        .unwrap(),
        protected: vec![],
        limits: roleless_session_limits(),
    }
}
pub(super) fn server_public() -> [u8; 32] {
    earph_sendspin::noise::static_public_key(&peer::SERVER_PRIVATE).unwrap()
}
fn settings(endpoint: &str) -> Settings {
    let mut snapshot = earph_core::session::Session::new_owner(
        ZoneId::new("main").unwrap(),
        OwnerId::new("sendspin-owner").unwrap(),
        ControlLimits::default(),
    )
    .snapshot();
    snapshot.session_id = Some(SessionId::new("sendspin-session").unwrap());
    snapshot.epochs = Epochs {
        session: 1,
        stream: 0,
    };
    snapshot.muted = false;
    snapshot.software_gain_db = 0.0;
    // The ramp ends inside the zero preamble, so every pattern frame passes at unity.
    snapshot.gain_ramp_frames = 2400;
    snapshot.output_consented = true;
    snapshot.output = Some(OutputConfiguration {
        backend: OutputBackend::Alsa,
        route: OutputRoute::System,
        endpoint: crate::alsa_fixture::endpoint(
            &PathBuf::from(std::env::var_os("EARPH_SENDSPIN_WORKER_ARTIFACTS").unwrap()),
            endpoint,
        ),
        device_id: DeviceId::new("capture").unwrap(),
        profile_id: ProfileId::new("profile").unwrap(),
        period_frames: 480,
        buffer_frames: 1920,
        volume_mode: VolumeMode::Fixed,
        fidelity: FidelityPolicy::StrictPreservation,
    });
    Settings {
        snapshot,
        playing: true,
        pcm_processing: false,
    }
}
/// Every frame differs from every other frame, and the first byte is nonzero.
fn pattern() -> Vec<u8> {
    (0..PATTERN_FRAMES as u16)
        .flat_map(|frame| {
            let left = (frame + 1).to_le_bytes();
            let right = (!frame).to_le_bytes();
            [left[0], left[1], right[0], right[1]]
        })
        .collect()
}
pub(super) fn wait(what: &str, mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + DEADLINE;
    while !done() {
        assert!(Instant::now() < deadline, "deadline: {what}");
        thread::sleep(Duration::from_millis(1));
    }
}

pub(crate) fn player_connection() -> (TcpListener, MonotonicDomain, SendspinWorker, SendspinHandle)
{
    let listener = TcpListener::bind((interface(), 0)).unwrap();
    let address = listener.local_addr().unwrap();
    let permit = SendspinConnectPermit::new(
        OwnerId::new("sendspin-owner").unwrap(),
        1,
        1,
        Instant::now() + Duration::from_secs(60),
        &format!("ws://player-fixture.test:{}/sendspin", address.port()),
        vec![address.ip()],
    )
    .unwrap();
    let domain = MonotonicDomain::new(1).unwrap();
    let mut network = SendspinWorker::default();
    let handle = network
        .start_player(
            permit.clone(),
            &permit,
            session_config(),
            ClockConfiguration {
                domain: domain.clone(),
                policy: TimePolicy::new(250_000, 10_000_000, 60_000_000).unwrap(),
            },
            Box::new(Services),
            DriverLimits::default(),
            PlayerSupport::new(262144).unwrap().with_pcm24(),
        )
        .unwrap();
    (listener, domain, network, handle)
}

/// One real transport connection and one real playback worker that owns its source.
struct Bench {
    listener: TcpListener,
    network: SendspinWorker,
    transport: SendspinObserver,
    observation: Arc<SendspinProgress>,
    worker: Worker,
}
impl Bench {
    fn start(settings: Settings) -> Self {
        Self::start_at(settings, 100, false)
    }
    /// Starts a source that a reconnect hands this server stage.
    fn start_at(settings: Settings, server_volume: u8, server_muted: bool) -> Self {
        Self::with_worker(settings, server_volume, server_muted, Worker::spawn())
    }
    fn with_worker(
        settings: Settings,
        server_volume: u8,
        server_muted: bool,
        mut worker: Worker,
    ) -> Self {
        let (listener, domain, network, handle) = player_connection();
        let transport = handle.observer();
        let observation = Arc::new(SendspinProgress::new(SendspinSourceObservation {
            server_volume,
            server_muted,
            ..SendspinSourceObservation::new(SendspinTransportPhase::Preparing, 0)
        }));
        worker
            .send(Action::StartSendspin {
                initial_format: earph_sendspin::player::StreamFormat::PCM,
                settings,
                handle,
                clock: domain,
                binding: PlayerBinding::new(Binding::new(server_public(), 1, 1), 1, 1),
                observation: observation.clone(),
                cancel: Arc::new(AtomicBool::new(false)),
                correct_drift: CORRECT_DRIFT.load(Ordering::Acquire),
            })
            .unwrap();
        Self {
            listener,
            network,
            transport,
            observation,
            worker,
        }
    }
    fn observed(&self) -> SendspinSourceObservation {
        self.observation.last().unwrap()
    }
    /// Returns the phase and error of the next worker event, which must be a Sendspin event.
    fn reported(&self) -> (SendspinTransportPhase, Option<ErrorCode>) {
        match self.worker.events.recv_timeout(DEADLINE) {
            Ok(Event::Sendspin(event, source)) => {
                assert!(Arc::ptr_eq(&source, &self.observation));
                (event.observation.phase, event.error)
            }
            _ => panic!("the Sendspin source must report its next event"),
        }
    }
    /// Joins the Network worker and returns why its connection ended.
    fn retire(&mut self) -> Option<DriverError> {
        self.network.retire().unwrap();
        let transport = self.transport.observation();
        assert!(transport.joined);
        transport.terminal
    }
}

/// Accepts the client, activates the player role, and starts one stream.
fn streaming_peer(bench: &Bench) -> peer::PlayerPeer {
    streaming_peer_with_lead(bench, 150)
}
/// As `streaming_peer`, for a player that declares this required lead time.
fn streaming_peer_with_lead(bench: &Bench, lead_ms: u64) -> peer::PlayerPeer {
    let mut peer = activated_peer(bench, lead_ms);
    peer.start_stream();
    peer
}
fn activated_peer(bench: &Bench, lead_ms: u64) -> peer::PlayerPeer {
    let mut peer = peer::PlayerPeer::accept(&bench.listener);
    assert_player_declaration(peer.activate_player(), lead_ms);
    peer.serve_until("the source awaits its first stream", || {
        bench.observed().phase == SendspinTransportPhase::AwaitingStream
    });
    peer
}
pub(super) fn assert_player_declaration(declaration: serde_json::Value, lead_ms: u64) {
    // The declared lead time and buffer need are admitted values, not measurements.
    // Both grow by the applied device latency: a server holds a live source at the buffer floor.
    assert_eq!(
        declaration,
        serde_json::json!({"available":true,"player":{"volume":100,"muted":false,"output_delay_ms":0,"required_lead_time_ms":lead_ms,"min_buffer_ms":lead_ms + 50,"supported_commands":["volume","mute"]}})
    );
}
/// Sends PCM as 25 ms chunks, then waits until the scheduler placed all `sent` frames.
/// The output accepts every sent frame that was not dropped, plus the inserted and the idle silence.
/// A stream end discards queued audio, so callers confirm submission before they end a stream.
fn stream(peer: &mut peer::PlayerPeer, bench: &Bench, first_timestamp: i64, pcm: &[u8], sent: u64) {
    send_chunks(peer, first_timestamp, pcm);
    placed(peer, bench, sent);
}
fn send_chunks(peer: &mut peer::PlayerPeer, first_timestamp: i64, pcm: &[u8]) {
    for (index, chunk) in pcm.chunks(CHUNK_FRAMES * 4).enumerate() {
        peer.send_chunk(first_timestamp + index as i64 * 25_000, chunk);
        // The transport ends a connection that holds more than 32 undrained events.
        let paced = Instant::now() + Duration::from_millis(5);
        peer.serve_until("chunk pacing", || Instant::now() >= paced);
    }
}
/// Waits until the scheduler placed all `sent` frames.
fn placed(peer: &mut peer::PlayerPeer, bench: &Bench, sent: u64) {
    peer.serve_until("the output accepts every scheduled frame", || {
        let observed = bench.observed();
        observed.submitted_frames + observed.timing.dropped_frames
            == sent + silence(observed.timing)
    });
}
/// Returns every silence frame that the source wrote: the scheduler's silence and the idle silence.
fn silence(timing: SendspinTiming) -> u64 {
    timing.inserted_silence_frames + timing.idle_silence_frames
}
/// Closes the peer, joins both workers, and returns the capture and the final timing.
/// Idle silence reaches the output until the source closes, so only the final timing counts it all.
fn finish(peer: peer::PlayerPeer, mut bench: Bench, directory: &Path) -> (Vec<u8>, SendspinTiming) {
    peer.close();
    wait("the source closes after its peer", || {
        bench.observed().phase == SendspinTransportPhase::Closed
    });
    assert_eq!(bench.retire(), Some(DriverError::PeerClosed));
    let timing = bench.observed().timing;
    drop(bench);
    (fs::read(directory.join("capture.pcm")).unwrap(), timing)
}
/// Returns the capture from its first audible frame through its last one.
/// Idle silence may surround the audio. Silence inside this span belongs to the stream.
fn audible_span(capture: &[u8]) -> &[u8] {
    let (frames, rest) = capture.as_chunks::<4>();
    assert!(rest.is_empty(), "the capture holds whole frames");
    let first = frames.iter().position(|frame| *frame != [0; 4]).unwrap();
    let last = frames.iter().rposition(|frame| *frame != [0; 4]).unwrap();
    &capture[first * 4..(last + 1) * 4]
}
/// Returns the capture after this much leading silence.
fn after_silence(capture: &[u8], frames: u64) -> &[u8] {
    let (silence, rest) = capture.split_at(frames as usize * 4);
    assert!(silence.iter().all(|byte| *byte == 0));
    rest
}
/// Returns the capture without its silence, and the count of silent frames. No pattern frame is silent.
fn without_silence(capture: &[u8]) -> (Vec<u8>, u64) {
    let (frames, rest) = capture.as_chunks::<4>();
    assert!(rest.is_empty(), "the capture holds whole frames");
    let audible: Vec<u8> = frames
        .iter()
        .filter(|frame| **frame != [0; 4])
        .flatten()
        .copied()
        .collect();
    let silent = (capture.len() - audible.len()) as u64 / 4;
    (audible, silent)
}
/// Splits the pattern into four parts of eight chunks each.
fn parts() -> [Vec<u8>; 4] {
    let pattern = pattern();
    let part = |index: usize| {
        let bytes = PART_FRAMES as usize * 4;
        pattern[index * bytes..(index + 1) * bytes].to_vec()
    };
    [part(0), part(1), part(2), part(3)]
}
/// Report both little-endian channel words at the first missing, added or altered stereo frame.
fn first_stereo_difference(expected: &[u8], captured: &[u8]) -> String {
    let (expected, _) = expected.as_chunks::<4>();
    let (captured, _) = captured.as_chunks::<4>();
    let index = expected
        .iter()
        .zip(captured)
        .position(|(a, b)| a != b)
        .unwrap_or(expected.len().min(captured.len()));
    let words = |&[a, b, c, d]: &[u8; 4]| [u16::from_le_bytes([a, b]), u16::from_le_bytes([c, d])];
    format!(
        "first differing stereo frame {index}: expected {:?}, captured {:?}",
        expected.get(index).map(words),
        captured.get(index).map(words),
    )
}
/// Asserts that the capture is exactly these parts plus the silence that the final timing counts.
fn assert_capture(capture: &[u8], parts: &[&[u8]], timing: SendspinTiming) {
    let (audible, silent) = without_silence(capture);
    let expected = parts.concat();
    assert!(
        audible == expected,
        "captured {} audible bytes; expected {}; {}; dropped_frames={}",
        audible.len(),
        expected.len(),
        first_stereo_difference(&expected, &audible),
        timing.dropped_frames
    );
    assert_eq!(silent, silence(timing));
    assert_eq!(timing.dropped_frames, 0);
}

/// The file device never underruns, so this seam stands in for the native failure.
/// It fails this many writes as underruns do. Recovery reprepares the real ALSA output.
static UNDERRUNS: AtomicUsize = AtomicUsize::new(0);
static FAIL_CLOSE: AtomicBool = AtomicBool::new(false);
/// Fails this many writes that carry an audible frame, so the failure never hits idle silence.
static AUDIBLE_UNDERRUNS: AtomicUsize = AtomicUsize::new(0);
/// A nonzero value puts a clock in front of the next opened output. It is the start time in ms.
static CLOCK_START_MS: AtomicUsize = AtomicUsize::new(0);
/// A nonzero value makes the next opened output report this device latency, in frames.
/// The clocked output then plays each frame that much later.
static DEVICE_LATENCY_FRAMES: AtomicUsize = AtomicUsize::new(0);
const DEVICE_LATENCY_BASIS: &str = "test_output_clock_plus_device_latency";
/// When the clocked output plays each first audible frame after silence.
static AUDIBLE_AT: Mutex<Vec<Instant>> = Mutex::new(Vec::new());
/// The most frames that the running clocked output held right after it accepted an audible frame.
static PEAK_HELD_FRAMES: AtomicUsize = AtomicUsize::new(0);
/// A nonzero value makes the clocked output report a backend delay, as ALSA does: its held frames plus this many, less one.
/// An ALSA delay can count frames that already left the buffer for the device.
static REPORTED_DELAY_EXTRA: AtomicUsize = AtomicUsize::new(0);
/// The output still accepts real samples but provides no measurable playback position.
static UNKNOWN_OUTPUT_HOLD: AtomicBool = AtomicBool::new(false);
/// What the clocked output does when it runs dry. It fails for good by default, as the Core Audio hardware route does.
static STARVATION: AtomicUsize = AtomicUsize::new(STARVATION_FAILS);
const STARVATION_FAILS: usize = 0;
/// The output clock runs on, and frames that arrive behind it never play. The Mac loopback capture showed this.
const STARVATION_DROPS: usize = 1;
/// The output clock stops while the output is dry, so every later frame plays that much later.
const STARVATION_SLIPS: usize = 2;
/// A nonzero value blocks the next audible write for this many milliseconds, as a stalled worker thread does.
static STALL_MS: AtomicUsize = AtomicUsize::new(0);
/// A nonzero value makes the clocked output stage its frames in whole buffers of this size, as the Core Audio system route does.
/// A tail that fills no whole buffer waits for more frames or for a flush.
static STAGED_BUFFER_FRAMES: AtomicUsize = AtomicUsize::new(0);
/// The staging output renders this far ahead of its clock. The Mac queue rendered 512 to 1024 frames ahead.
const RENDER_AHEAD_FRAMES: u64 = 1000;
/// Audible frames that left staging after the output had rendered past them. They never play, and no counter moves.
static LATE_AUDIBLE_FRAMES: AtomicUsize = AtomicUsize::new(0);
/// Whether the next source may correct drift, as a session start with `drift_correction` asks.
static CORRECT_DRIFT: AtomicBool = AtomicBool::new(false);
/// The clocked output plays this many parts per million faster than the server clock. A negative value plays slower.
static CLOCK_RATE_PPM: AtomicIsize = AtomicIsize::new(0);
const CLOCK_PERIOD_FRAMES: u64 = 960;
/// The longest ALSA buffer that a Sendspin source admits: 150 ms, the declared lead time.
const CLOCK_BUFFER_FRAMES: u64 = 7200;
/// The source keeps at most 100 ms of scheduled audio in an output that counts its queued frames.
const CLOCK_DEPTH_FRAMES: u64 = 4800;

thread_local! {
    pub(super) static OUTPUT_TIME: std::cell::Cell<Option<Instant>> = const { std::cell::Cell::new(None) };
}

#[test]
fn a_controlled_output_clock_only_plays_elapsed_fixture_time() {
    let start = Instant::now() - Duration::from_secs(1);
    let mut clock = OutputClock::new(Duration::ZERO);
    clock.running_at = Some(start);
    clock.accepted = 4800;
    OUTPUT_TIME.set(Some(start));
    assert_eq!(clock.played().unwrap(), 0);
    OUTPUT_TIME.set(Some(start + Duration::from_millis(25)));
    assert_eq!(clock.played().unwrap(), 1200);
    OUTPUT_TIME.set(None);
}

/// Models an output with a clock, as Core Audio behaves. The file device has none.
/// A write after two accepted periods requests the start, and the output runs `start` later.
/// A running output plays 48 frames each millisecond and holds at most its buffer.
/// It fails for good once it runs dry, unless `STARVATION` says otherwise. It reports no delay by default.
struct OutputClock {
    start: Duration,
    /// Frames accepted since the output was prepared.
    accepted: u64,
    running_at: Option<Instant>,
    dry: bool,
    /// Whether the last accepted frame was silence.
    silent: bool,
    /// Accepted audible frames that follow silence and await the running time.
    unplaced: Vec<u64>,
    /// Frames of output time that passed with nothing queued.
    starved: u64,
    /// Whether each accepted frame that still waits in staging is audible.
    staged: Vec<bool>,
    /// Frames that left staging.
    enqueued: u64,
}
fn output_now() -> Instant {
    OUTPUT_TIME.get().unwrap_or_else(Instant::now)
}

impl OutputClock {
    fn new(start: Duration) -> Self {
        Self {
            start,
            accepted: 0,
            running_at: None,
            dry: false,
            silent: true,
            unplaced: Vec::new(),
            starved: 0,
            staged: Vec::new(),
            enqueued: 0,
        }
    }
    /// Moves staged frames on: every whole buffer, and with `tail` the shorter rest as well.
    /// Counts the audible frames that arrive behind the render point of a running output.
    fn enqueue(&mut self, tail: bool) {
        let buffer = STAGED_BUFFER_FRAMES.load(Ordering::Acquire);
        if buffer == 0 {
            return;
        }
        let now = output_now();
        let rendered = self.running_at.filter(|at| now >= *at).map_or(0, |at| {
            (now - at).as_micros() as u64 * 48 / 1000 + RENDER_AHEAD_FRAMES
        });
        while self.staged.len() >= buffer || (tail && !self.staged.is_empty()) {
            let first = self.enqueued;
            let count = buffer.min(self.staged.len());
            let late = self
                .staged
                .drain(..count)
                .enumerate()
                .filter(|(index, audible)| *audible && first + (*index as u64) < rendered)
                .count();
            LATE_AUDIBLE_FRAMES.fetch_add(late, Ordering::AcqRel);
            self.enqueued += count as u64;
        }
    }
    fn running(&self) -> bool {
        !self.dry && self.running_at.is_some_and(|at| output_now() >= at)
    }
    /// Returns the position of the output clock in frames, or the failure of an output that ran dry.
    /// A starved output that drops late frames has a clock ahead of its accepted frames.
    fn played(&mut self) -> Result<u64, EngineError> {
        let rate = 1_000_000 + CLOCK_RATE_PPM.load(Ordering::Acquire) as i128;
        let mut played = self.running_at.map_or(0, |at| {
            let micros = output_now().saturating_duration_since(at).as_micros() as i128;
            (micros * 48 * rate / 1_000_000_000) as u64
        });
        match STARVATION.load(Ordering::Acquire) {
            STARVATION_DROPS => return Ok(played),
            STARVATION_SLIPS if played > self.accepted => {
                let dry = played - self.accepted;
                self.starved += dry;
                self.running_at = self
                    .running_at
                    .map(|at| at + Duration::from_micros(dry * 1000 / 48));
                played = self.accepted;
            }
            _ => {}
        }
        if !self.dry && played > self.accepted {
            eprintln!(
                "fixture output underrun: clock played {played}, accepted {}",
                self.accepted
            );
        }
        self.dry |= played > self.accepted;
        if self.dry {
            return Err(EngineError::new(
                ErrorCode::OutputFault,
                "test seam: the clocked output ran dry",
            ));
        }
        Ok(played)
    }
    /// Returns how many of `frames` fit the buffer now. Requests the start when it is due.
    fn admit(&mut self, frames: usize) -> Result<usize, EngineError> {
        let played = self.played()?;
        if self.running_at.is_none() && self.accepted >= 2 * CLOCK_PERIOD_FRAMES {
            self.running_at = Some(output_now() + self.start);
        }
        let room = CLOCK_BUFFER_FRAMES - self.accepted.saturating_sub(played);
        Ok(frames.min(room as usize))
    }
    /// Records accepted frames and when each first audible frame after silence plays.
    fn record(&mut self, block: &PcmBlock, offset: usize, frames: usize) {
        // Frames behind the clock never play.
        let behind = self.played().unwrap_or(0).saturating_sub(self.accepted);
        self.starved += behind.min(frames as u64);
        for frame in offset..offset + frames {
            let silent = !audible(block, frame, 1);
            if self.silent && !silent {
                self.unplaced.push(self.accepted);
            }
            self.silent = silent;
            self.accepted += 1;
            if STAGED_BUFFER_FRAMES.load(Ordering::Acquire) > 0 {
                self.staged.push(!silent);
            }
        }
        self.enqueue(false);
        if self.running() && audible(block, offset, frames) {
            // The frames played since this write only lower the count, so the peak is no overestimate.
            let held = self
                .accepted
                .saturating_sub(self.played().unwrap_or(self.accepted));
            PEAK_HELD_FRAMES.fetch_max(held as usize, Ordering::AcqRel);
        }
        if let Some(at) = self.running_at {
            let latency = DEVICE_LATENCY_FRAMES.load(Ordering::Acquire) as u64;
            let mut audible_at = AUDIBLE_AT.lock().unwrap();
            for frame in self.unplaced.drain(..) {
                audible_at.push(at + Duration::from_micros((frame + latency) * 1000 / 48));
            }
        }
    }
    fn counters(&mut self) -> Result<output::Counters, EngineError> {
        let cursor = self.played()?.min(self.accepted);
        let delay = match REPORTED_DELAY_EXTRA.load(Ordering::Acquire) as u64 {
            0 => None,
            extra => Some((self.accepted - cursor + extra - 1).min(self.accepted)),
        };
        Ok(output::Counters {
            submitted: self.accepted,
            consumed: None,
            restart_cursor: Some(cursor),
            delay,
            basis: "test_output_clock",
            starved: (STARVATION.load(Ordering::Acquire) != STARVATION_FAILS)
                .then_some(self.starved),
        })
    }
}
/// Returns whether any of these frames holds a nonzero sample.
fn audible(block: &PcmBlock, offset: usize, frames: usize) -> bool {
    (offset * 2..(offset + frames) * 2).any(|index| block.integer_sample(index) != Some(0))
}
struct UnderrunSeam {
    inner: Box<dyn Output>,
    underran: bool,
    clock: Option<OutputClock>,
}
pub(super) fn underrun_seam(inner: Box<dyn Output>) -> Box<dyn Output> {
    let start = CLOCK_START_MS.load(Ordering::Acquire) as u64;
    Box::new(UnderrunSeam {
        inner,
        underran: false,
        clock: (start > 0).then(|| OutputClock::new(Duration::from_millis(start))),
    })
}
impl Output for UnderrunSeam {
    fn reservation_for(
        &self,
        config: &OutputConfiguration,
    ) -> Option<Arc<crate::runtime::OwnerLock>> {
        self.inner.reservation_for(config)
    }
    fn audio_storage_bytes(&self) -> Result<u64, EngineError> {
        self.inner.audio_storage_bytes()
    }
    fn is_running(&self) -> bool {
        match &self.clock {
            Some(clock) => clock.running(),
            None => self.inner.is_running(),
        }
    }
    fn observation(&self) -> Result<earph_core::session::BackendObservation, EngineError> {
        self.inner.observation()
    }
    fn write(
        &mut self,
        block: &PcmBlock,
        offset: usize,
        frames: usize,
    ) -> Result<Option<usize>, EngineError> {
        let armed = |left: usize| left.checked_sub(1);
        let injected = UNDERRUNS
            .fetch_update(Ordering::AcqRel, Ordering::Acquire, armed)
            .is_ok()
            || (audible(block, offset, frames)
                && AUDIBLE_UNDERRUNS
                    .fetch_update(Ordering::AcqRel, Ordering::Acquire, armed)
                    .is_ok());
        if injected {
            self.underran = true;
            return Err(EngineError::new(
                ErrorCode::OutputFault,
                "test seam: the output underran",
            ));
        }
        if audible(block, offset, frames) {
            let stall = STALL_MS.swap(0, Ordering::AcqRel) as u64;
            if stall > 0 {
                thread::sleep(Duration::from_millis(stall));
            }
        }
        let Some(clock) = self.clock.as_mut() else {
            return self.inner.write(block, offset, frames);
        };
        let frames = clock.admit(frames)?;
        if frames == 0 {
            return Ok(None);
        }
        let written = self.inner.write(block, offset, frames)?;
        if let Some(frames) = written {
            clock.record(block, offset, frames);
        }
        Ok(written)
    }
    fn progress(&mut self) -> Result<output::Counters, EngineError> {
        let mut counters = match self.clock.as_mut() {
            Some(clock) => clock.counters(),
            None => self.inner.progress(),
        }?;
        if UNKNOWN_OUTPUT_HOLD.load(Ordering::Acquire) {
            counters.delay = None;
            counters.restart_cursor = None;
        }
        Ok(counters)
    }
    fn flush(&mut self) -> Result<(), EngineError> {
        if let Some(clock) = self.clock.as_mut() {
            clock.enqueue(true);
        }
        self.inner.flush()
    }
    fn device_latency(&self) -> Option<output::DeviceLatency> {
        match DEVICE_LATENCY_FRAMES.load(Ordering::Acquire) {
            0 => self.inner.device_latency(),
            frames => Some(output::DeviceLatency {
                frames: frames as u64,
                basis: DEVICE_LATENCY_BASIS,
            }),
        }
    }
    fn suspend(&mut self, epochs: Epochs) -> Result<output::Counters, EngineError> {
        let counters = match self.clock.as_mut() {
            Some(clock) => Some(clock.counters()?),
            None => None,
        };
        let suspended = self.inner.suspend(epochs)?;
        if let Some(clock) = self.clock.as_mut() {
            *clock = OutputClock::new(clock.start);
        }
        Ok(counters.unwrap_or(suspended))
    }
    fn recover(&mut self, epochs: Epochs) -> Result<bool, EngineError> {
        if !std::mem::take(&mut self.underran) {
            // A clocked output that ran dry stays failed, as Core Audio does.
            return self.inner.recover(epochs);
        }
        // A native recovery prepares the stream again. Suspend does that for a healthy stream.
        self.inner.suspend(epochs)?;
        if let Some(clock) = self.clock.as_mut() {
            *clock = OutputClock::new(clock.start);
        }
        Ok(true)
    }
    fn finish(&mut self) -> Result<Option<output::Counters>, EngineError> {
        self.inner.finish()
    }
    fn wait(&mut self) -> Result<(), EngineError> {
        if self.clock.is_some() {
            thread::sleep(Duration::from_millis(1));
            return Ok(());
        }
        self.inner.wait()
    }
    fn stop(&mut self) -> Result<(), EngineError> {
        self.inner.stop()?;
        if FAIL_CLOSE.swap(false, Ordering::AcqRel) {
            return Err(EngineError::new(
                ErrorCode::OutputFault,
                "controlled native close failure",
            ));
        }
        Ok(())
    }
}
/// Returns after the worker applied these settings.
fn apply(bench: &mut Bench, settings: Settings) {
    bench
        .worker
        .send(Action::Settings(settings.clone()))
        .unwrap();
    // The worker reads the second copy only after it applied the first.
    bench.worker.send(Action::Settings(settings)).unwrap();
    wait("the playback worker applies the settings", || {
        bench.worker.queued.load(Ordering::Acquire) == 0
    });
}

/// Starts a bench whose gain is unity from its first frame.
fn unity_bench() -> Bench {
    let mut settings = settings("capture");
    settings.snapshot.gain_ramp_frames = 0;
    Bench::start(settings)
}
/// Starts a bench at unity gain whose output has a clock and runs this long after its start request.
fn clocked_bench(start_ms: usize) -> Bench {
    Bench::start(clocked_settings(start_ms))
}

fn clocked_settings(start_ms: usize) -> Settings {
    CLOCK_START_MS.store(start_ms, Ordering::Release);
    let mut settings = settings("capture");
    settings.snapshot.gain_ramp_frames = 0;
    let output = settings.snapshot.output.as_mut().unwrap();
    output.period_frames = CLOCK_PERIOD_FRAMES as u32;
    output.buffer_frames = CLOCK_BUFFER_FRAMES as u32;
    settings
}
/// Asserts that the clocked output played each first audible frame within tolerance of its target.
/// The scheduler pads to the frame, and the worker ticks once each millisecond.
fn assert_audible_on_time(due: &[Instant]) {
    let audible_at = AUDIBLE_AT.lock().unwrap().clone();
    assert_eq!(audible_at.len(), due.len(), "audible starts {audible_at:?}");
    for (at, due) in audible_at.iter().zip(due) {
        let late = at.saturating_duration_since(*due);
        let early = due.saturating_duration_since(*at);
        assert!(
            late <= Duration::from_millis(10) && early <= Duration::from_millis(10),
            "audio started {late:?} late or {early:?} early"
        );
    }
}
/// Returns this many frames. Every frame differs from every other frame, and none is silent.
fn long_pattern(frames: usize) -> Vec<u8> {
    (0..frames)
        .flat_map(|frame| {
            let left = ((frame % 65535) as u16 + 1).to_le_bytes();
            let right = ((frame / 65535) as u16).to_le_bytes();
            [left[0], left[1], right[0], right[1]]
        })
        .collect()
}
/// Sends PCM as 25 ms chunks, each 300 ms before its timestamp, as a server with a live source does.
/// Returns the timestamp that continues the PCM.
fn stream_live(peer: &mut peer::PlayerPeer, first_timestamp: i64, pcm: &[u8]) -> i64 {
    let mut timestamp = first_timestamp;
    for chunk in pcm.chunks(CHUNK_FRAMES * 4) {
        let ahead = (timestamp - 300_000 - peer.server_now_us()).max(0) as u64;
        let due = Instant::now() + Duration::from_micros(ahead);
        peer.serve_until("live pacing", || Instant::now() >= due);
        peer.send_chunk(timestamp, chunk);
        timestamp += 25_000;
    }
    timestamp
}
/// Waits until the scheduler placed all `sent` frames of a stream that drift correction changed.
/// The output accepts each repeated frame, and never a frame that the correction dropped.
fn placed_with_corrections(peer: &mut peer::PlayerPeer, bench: &Bench, sent: u64) {
    peer.serve_until("the output accepts every corrected frame", || {
        let observed = bench.observed();
        let timing = observed.timing;
        observed.submitted_frames + timing.dropped_frames + timing.correction_dropped_frames
            == sent + silence(timing) + timing.correction_repeated_frames
    });
}
/// Walks the capture along the sent frames.
/// Returns the sent frames that the capture lacks and the frames that it holds a second time.
/// Every other captured frame is a sent frame, in order. Silence does not count.
fn account(capture: &[u8], sent: &[u8]) -> (u64, u64) {
    let (audible, _) = without_silence(capture);
    let (captured, _) = audible.as_chunks::<4>();
    let (sent, _) = sent.as_chunks::<4>();
    let (mut next, mut missing, mut doubled) = (0, 0, 0);
    for frame in captured {
        if next > 0 && sent[next - 1] == *frame {
            doubled += 1;
            continue;
        }
        let ahead = sent[next..]
            .iter()
            .position(|sent| sent == frame)
            .expect("every captured frame was sent, in order");
        missing += ahead as u64;
        next += ahead + 1;
    }
    (missing + (sent.len() - next) as u64, doubled)
}
/// Asserts that the source feeds no idle silence for 100 ms.
fn assert_no_idle_silence(peer: &mut peer::PlayerPeer, bench: &Bench) {
    let before = bench.observed();
    let settled = Instant::now() + Duration::from_millis(100);
    peer.serve_until("the output stays released", || Instant::now() >= settled);
    assert_eq!(bench.observed(), before);
}
/// Returns after the worker finished every action sent before this call.
fn settle(bench: &mut Bench) {
    // The worker counts an action as read before it applies it. A second action proves the first.
    bench.worker.send(Action::StopSendspin).unwrap();
    wait("the playback worker reads its actions", || {
        bench.worker.queued.load(Ordering::Acquire) == 0
    });
}

#[test]
fn real_peer_audio_reaches_the_alsa_capture_bit_exact_and_the_source_closes_cleanly() {
    let Some(directory) = isolate(
        "worker::sendspin_tests::real_peer_audio_reaches_the_alsa_capture_bit_exact_and_the_source_closes_cleanly",
    ) else {
        return;
    };
    let mut bench = Bench::start(settings("capture"));
    let mut peer = streaming_peer(&bench);
    let pattern = pattern();
    let sent = [vec![0; PREAMBLE_FRAMES * 4], pattern.clone()].concat();
    let frames = (PREAMBLE_FRAMES + PATTERN_FRAMES) as u64;
    let first_timestamp = peer.server_now_us() + 300_000;
    stream(&mut peer, &bench, first_timestamp, &sent, frames);
    let streaming = bench.observed();
    assert_eq!(streaming.phase, SendspinTransportPhase::Streaming);
    let timing = streaming.timing;
    assert!(timing.anchored);
    assert_eq!(
        timing.qualification,
        SendspinTimingQualification::Unqualified
    );
    assert_eq!(timing.correction, SendspinTimingCorrection::None);
    assert_eq!(timing.dropped_frames, 0);
    let pad = timing.inserted_silence_frames;
    assert!(pad <= ANCHOR_PAD_FRAMES, "anchor pad {pad}");
    // The file device has no clock and reports zero delay, so it accepts the second chunk at once.
    // That chunk leaves at most one 25 ms chunk plus the anchor pad before its target.
    let start = timing.start_error_us.expect("a measured start error");
    assert!((-31_000..=0).contains(&start), "start error {start}");
    assert!(timing.last_error_us.is_some());
    assert!(timing.max_abs_error_us >= start.unsigned_abs());
    assert!(timing.mapping_revision.is_some());
    assert!(timing.backend_delay_known);
    assert_eq!(timing.backend_delay_basis, Some("alsa_client_estimate"));
    peer.end_stream();
    peer.serve_until("the source awaits another stream", || {
        bench.observed().phase == SendspinTransportPhase::AwaitingStream
    });
    peer.close();
    wait("the source closes after its peer", || {
        bench.observed().phase == SendspinTransportPhase::Closed
    });
    settle(&mut bench);
    assert_eq!(bench.retire(), Some(DriverError::PeerClosed));
    let closed = bench.observed();
    assert_eq!(closed.phase, SendspinTransportPhase::Closed);
    let idle = closed.timing.idle_silence_frames;
    assert_eq!(closed.submitted_frames, frames + pad + idle);
    assert!(!closed.timing.anchored, "a closed source holds no anchor");
    assert_eq!(closed.timing.start_error_us, None);
    assert_eq!(closed.timing.dropped_frames, 0);
    assert_eq!(closed.timing.inserted_silence_frames, pad);
    for phase in [
        SendspinTransportPhase::Preparing,
        SendspinTransportPhase::AwaitingStream,
        SendspinTransportPhase::Streaming,
        SendspinTransportPhase::AwaitingStream,
        SendspinTransportPhase::Closed,
    ] {
        assert_eq!(bench.reported(), (phase, None));
    }
    assert!(bench.worker.events.try_recv().is_err());
    // Dropping the worker joins its thread, which proves only that the thread is not hung.
    drop(bench);

    // Nothing else writes this output, so the capture holds the counted silence and the sent bytes.
    let capture = fs::read(directory.join("capture.pcm")).unwrap();
    assert_eq!(capture.len() as u64, (frames + pad + idle) * 4);
    let audible = audible_span(&capture);
    assert!(
        audible == pattern,
        "captured {} audible bytes; sent {}",
        audible.len(),
        pattern.len()
    );
}

#[test]
fn holding_the_progress_snapshot_does_not_interrupt_sendspin_output() {
    let Some(directory) = isolate(
        "worker::sendspin_tests::holding_the_progress_snapshot_does_not_interrupt_sendspin_output",
    ) else {
        return;
    };
    let bench = Bench::start(settings("capture"));
    let mut peer = activated_peer(&bench, 150);
    let pattern = &pattern()[..CHUNK_FRAMES * 4 * 4];
    let sent = [vec![0; PREAMBLE_FRAMES * 4], pattern.to_vec()].concat();
    let capture = directory.join("capture.pcm");
    let held = bench.observation.value.lock().unwrap();
    let before = held.submitted_frames;
    peer.start_stream();
    let timestamp = peer.server_now_us() + 300_000;
    send_chunks(&mut peer, timestamp, &sent);
    let deadline = Instant::now() + Duration::from_secs(3);
    let has_audio = || fs::read(&capture).unwrap().iter().any(|byte| *byte != 0);
    peer.serve_until(
        "the private capture receives PCM while the snapshot is held",
        || has_audio() || Instant::now() >= deadline,
    );
    let played_while_held = has_audio();
    drop(held);
    assert!(played_while_held, "the status reader blocked scheduled PCM");
    placed(&mut peer, &bench, sent.len() as u64 / 4);
    assert!(bench.observed().submitted_frames > before);
    let (captured, timing) = finish(peer, bench, &directory);
    assert_eq!(timing.dropped_frames, 0);
    assert!(audible_span(&captured) == pattern);
}

#[test]
fn the_source_reports_its_received_and_output_formats_apart_and_no_original() {
    use earph_core::{
        audio::{ChannelLayout, PcmFormat, PcmRepresentation},
        network_source::{SourceFormatFact, SourceFormatUnknown},
    };
    let Some(_directory) = isolate(
        "worker::sendspin_tests::the_source_reports_its_received_and_output_formats_apart_and_no_original",
    ) else {
        return;
    };
    let format = PcmFormat::new(48000, ChannelLayout::Stereo, PcmRepresentation::Signed16).unwrap();
    let no_stream = SourceFormatFact::unknown(SourceFormatUnknown::NoStream);
    let undeclared = SourceFormatFact::unknown(SourceFormatUnknown::NotDeclared);
    let mut bench = Bench::start(settings("capture"));
    let mut peer = peer::PlayerPeer::accept(&bench.listener);
    peer.activate_player();
    peer.serve_until("the source awaits its first stream", || {
        bench.observed().phase == SendspinTransportPhase::AwaitingStream
    });
    // The output is open before any stream start names a format.
    let waiting = bench.observed();
    assert_eq!(waiting.received_format, no_stream);
    assert_eq!(waiting.output_format, SourceFormatFact::known(format));
    assert_eq!(waiting.original_format, undeclared);
    peer.start_stream();
    let first_timestamp = peer.server_now_us() + 300_000;
    stream(
        &mut peer,
        &bench,
        first_timestamp,
        &pattern(),
        PATTERN_FRAMES as u64,
    );
    let streaming = bench.observed();
    assert_eq!(streaming.received_format, SourceFormatFact::known(format));
    assert_eq!(streaming.output_format, SourceFormatFact::known(format));
    // Sendspin declares no original format, so the received format never stands in for it.
    assert_eq!(streaming.original_format, undeclared);
    peer.end_stream();
    peer.serve_until("the source awaits another stream", || {
        bench.observed().phase == SendspinTransportPhase::AwaitingStream
    });
    assert_eq!(bench.observed().received_format, no_stream);
    peer.close();
    wait("the source closes after its peer", || {
        bench.observed().phase == SendspinTransportPhase::Closed
    });
    settle(&mut bench);
    let closed = bench.observed();
    assert_eq!(closed.received_format, no_stream);
    assert_eq!(
        closed.output_format,
        SourceFormatFact::unknown(SourceFormatUnknown::NoOutput)
    );
}

#[test]
fn a_precision_change_drops_future_16_bit_audio_and_plays_the_new_24_bit_samples() {
    use earph_core::{
        audio::{ChannelLayout, PcmRepresentation},
        network_source::SourceFormatFact,
    };
    let Some(directory) = isolate(
        "worker::sendspin_tests::a_precision_change_drops_future_16_bit_audio_and_plays_the_new_24_bit_samples",
    ) else {
        return;
    };
    let mut config = settings("capture");
    config.snapshot.gain_ramp_frames = 0;
    let bench = Bench::start(config);
    let mut peer = streaming_peer(&bench);
    let now = peer.server_now_us();
    peer.send_chunk(now + 1_000_000, &[0x11; 4]);
    peer.start_stream_at_depth(24);
    let sample = [0x21, 0x43, 0x65, 0xff, 0xff, 0x80];
    peer.send_chunk(now + 300_000, &sample.repeat(480));
    let exact = PcmFormat::new(48000, ChannelLayout::Stereo, PcmRepresentation::Signed24).unwrap();
    let expected = SourceFormatFact::known(exact);
    peer.serve_until("the worker opens its 24-bit output or closes", || {
        let seen = bench.observed();
        seen.output_format == expected || seen.phase == SendspinTransportPhase::Closed
    });
    let seen = bench.observed();
    assert_eq!(seen.received_format, expected);
    assert_eq!(seen.output_format, expected);
    placed(&mut peer, &bench, 480);
    let (capture, _) = finish(peer, bench, &directory);
    let (frames, trailing) = capture.as_chunks::<6>();
    assert!(trailing.is_empty());
    assert_eq!(frames.iter().filter(|frame| **frame != [0; 6]).count(), 480);
    assert!(
        frames
            .iter()
            .all(|frame| *frame == sample || *frame == [0; 6])
    );
}

#[test]
fn a_precision_change_keeps_the_server_mute_and_both_gain_stages() {
    let Some(directory) = isolate(
        "worker::sendspin_tests::a_precision_change_keeps_the_server_mute_and_both_gain_stages",
    ) else {
        return;
    };
    let mut config = settings("capture");
    config.snapshot.gain_ramp_frames = 0;
    config.snapshot.software_gain_db = 20.0 * 0.5_f64.log10();
    let bench = Bench::start_at(config, 50, true);
    let mut peer = peer::PlayerPeer::accept(&bench.listener);
    let state = peer.activate_player();
    assert_eq!(state["player"]["muted"], true);
    peer.start_stream_at_depth(24);
    let samples = [0, 0, 0x60, 0, 0, 0xa0];
    peer.send_chunk(peer.server_now_us() + 300_000, &samples.repeat(480));
    placed(&mut peer, &bench, 480);
    assert_eq!(
        (
            bench.observed().server_volume,
            bench.observed().server_muted
        ),
        (50, true)
    );
    assert_eq!(
        command(
            &mut peer,
            serde_json::json!({"command":"mute","mute":false})
        ),
        (50, false)
    );
    let mut input = vec![0; 960 * 6];
    input.extend(samples.repeat(480));
    peer.send_chunk(peer.server_now_us() + 300_000, &input);
    placed(&mut peer, &bench, 1920);
    let (capture, _) = finish(peer, bench, &directory);
    let value = (0x300000 as f64 * stage_gain(50)).round() as i32;
    let [l0, l1, l2, _] = value.to_le_bytes();
    let [r0, r1, r2, _] = (-value).to_le_bytes();
    let expected = [l0, l1, l2, r0, r1, r2];
    let (frames, rest) = capture.as_chunks::<6>();
    assert!(rest.is_empty());
    assert_eq!(
        frames.iter().filter(|frame| **frame == expected).count(),
        480
    );
    assert!(
        frames
            .iter()
            .all(|frame| *frame == expected || *frame == [0; 6])
    );
}

#[test]
fn a_precision_change_charges_the_overlapping_native_staging() {
    let Some(directory) = isolate(
        "worker::sendspin_tests::a_precision_change_charges_the_overlapping_native_staging",
    ) else {
        return;
    };
    // The file plugin gives each open a numbered capture when truncation is disabled.
    let path = directory.join("alsa.conf");
    let alsa = fs::read_to_string(&path).unwrap();
    fs::write(
        path,
        alsa.replace("format raw", "format raw truncate false"),
    )
    .unwrap();
    let mut config = settings("capture");
    let mut bench = Bench::start(config.clone());
    let mut peer = streaming_peer(&bench);
    peer.serve_until("the initial output streams", || {
        bench.observed().phase == SendspinTransportPhase::Streaming
    });
    let existing = bench.observed().retained_audio_bytes.unwrap().get();
    let frames = u64::from(config.snapshot.output.as_ref().unwrap().period_frames);
    // ALSA expands from 8 to 14 bytes per frame across its scratch and our period.
    // Eight bytes of headroom per frame fit the growth but cannot retain both pairs.
    config.snapshot.profile_storage_bytes = 256 * 1024 * 1024 - existing - 8 * frames;
    apply(&mut bench, config);
    peer.start_stream_at_depth(24);
    wait("the staging peak refuses the new output", || {
        bench.observed().phase == SendspinTransportPhase::Closed
    });
    loop {
        let (phase, error) = bench.reported();
        if phase == SendspinTransportPhase::Closed {
            assert_eq!(error, Some(ErrorCode::ResourceBudgetExceeded));
            break;
        }
        assert_eq!(error, None);
    }
    assert_eq!(bench.retire(), Some(DriverError::Cancelled));
    assert!(directory.join("capture.pcm").exists());
    assert!(!directory.join("capture.pcm.0001").exists());
}

#[test]
fn a_precision_change_reports_a_discard_whose_held_frame_count_is_unknown() {
    let Some(_directory) = isolate(
        "worker::sendspin_tests::a_precision_change_reports_a_discard_whose_held_frame_count_is_unknown",
    ) else {
        return;
    };
    let bench = unity_bench();
    let mut peer = streaming_peer(&bench);
    peer.send_chunk(peer.server_now_us() + 300_000, &[1; 480 * 4]);
    placed(&mut peer, &bench, 480);
    assert!(!bench.observed().timing.output_discard_count_incomplete);
    UNKNOWN_OUTPUT_HOLD.store(true, Ordering::Release);
    peer.start_stream_at_depth(24);
    peer.serve_until("the native output changes precision", || {
        bench.observed().output_format.format.is_some_and(|fmt| {
            fmt.representation() == earph_core::audio::PcmRepresentation::Signed24
        })
    });
    let timing = bench.observed().timing;
    assert_eq!(timing.output_discarded_frames, 0);
    assert!(timing.output_discard_count_incomplete);
    UNKNOWN_OUTPUT_HOLD.store(false, Ordering::Release);
    peer.send_chunk(peer.server_now_us() + 300_000, &[1; 480 * 6]);
    placed(&mut peer, &bench, 960);
    peer.end_stream();
    peer.serve_until("the measured release completes", || {
        bench.observed().phase == SendspinTransportPhase::AwaitingStream
    });
    assert!(bench.observed().timing.output_discard_count_incomplete);
    peer.close();
}

#[test]
fn a_late_stream_drops_its_overdue_frames_and_plays_the_exact_remainder() {
    let Some(directory) = isolate(
        "worker::sendspin_tests::a_late_stream_drops_its_overdue_frames_and_plays_the_exact_remainder",
    ) else {
        return;
    };
    const LATE_US: i64 = 40_000;
    let bench = unity_bench();
    let mut peer = streaming_peer(&bench);
    let pattern = pattern();
    let stamped = Instant::now();
    let first_timestamp = peer.server_now_us() - LATE_US;
    // Transit and scheduling add lateness, so the test measures when the anchor appeared.
    let mut anchored = None;
    for (index, chunk) in pattern.chunks(CHUNK_FRAMES * 4).enumerate() {
        peer.send_chunk(first_timestamp + index as i64 * 25_000, chunk);
        let paced = Instant::now() + Duration::from_millis(5);
        peer.serve_until("chunk pacing", || {
            if anchored.is_none() && bench.observed().timing.anchored {
                anchored = Some(stamped.elapsed());
            }
            Instant::now() >= paced
        });
    }
    placed(&mut peer, &bench, PATTERN_FRAMES as u64);
    let (capture, timing) = finish(peer, bench, &directory);
    // The clock mapping may err by a fraction of a millisecond; allow 2 ms.
    let dropped = timing.dropped_frames;
    let least = LATE_US as u64 * 48 / 1000 - 96;
    let overdue_us = LATE_US as u64 + anchored.expect("an anchor while sending").as_micros() as u64;
    let most = overdue_us * 48 / 1000 + CHUNK_FRAMES as u64;
    assert!(
        (least..=most).contains(&dropped),
        "dropped {dropped}, expected {least}..={most}"
    );
    assert!(
        audible_span(&capture) == &pattern[dropped as usize * 4..],
        "the capture is the pattern without its first {dropped} frames"
    );
    assert_eq!(without_silence(&capture).1, silence(timing));
}

#[test]
fn a_short_timestamp_gap_becomes_exactly_that_much_silence() {
    let Some(directory) =
        isolate("worker::sendspin_tests::a_short_timestamp_gap_becomes_exactly_that_much_silence")
    else {
        return;
    };
    const GAP_FRAMES: u64 = 480;
    let bench = unity_bench();
    let mut peer = streaming_peer(&bench);
    let pattern = pattern();
    let (before, after) = pattern.split_at(pattern.len() / 2);
    let first_timestamp = peer.server_now_us() + 100_000;
    stream(
        &mut peer,
        &bench,
        first_timestamp,
        before,
        before.len() as u64 / 4,
    );
    let chunks = (before.len() / 4 / CHUNK_FRAMES) as i64;
    // The second part starts 10 ms after the first part ends.
    stream(
        &mut peer,
        &bench,
        first_timestamp + chunks * 25_000 + 10_000,
        after,
        PATTERN_FRAMES as u64,
    );
    let timing = bench.observed().timing;
    let (capture, closed) = finish(peer, bench, &directory);
    assert!(timing.anchored, "a short gap keeps the anchor");
    assert_eq!(timing.dropped_frames, 0);
    let pad = timing.inserted_silence_frames - GAP_FRAMES;
    assert!(pad <= ANCHOR_PAD_FRAMES, "anchor pad {pad}");
    let played = audible_span(&capture);
    assert_eq!(played.len(), pattern.len() + GAP_FRAMES as usize * 4);
    assert!(played[..before.len()] == *before);
    assert!(after_silence(&played[before.len()..], GAP_FRAMES) == after);
    assert_eq!(without_silence(&capture).1, silence(closed));
}

#[test]
fn mute_silences_the_capture_while_the_source_still_consumes_the_stream() {
    let Some(directory) = isolate(
        "worker::sendspin_tests::mute_silences_the_capture_while_the_source_still_consumes_the_stream",
    ) else {
        return;
    };
    let mut bench = Bench::start(settings("capture"));
    let mut peer = streaming_peer(&bench);
    let pattern = pattern();
    let (audible, silenced) = pattern.split_at(pattern.len() / 2);
    let sent = [vec![0; PREAMBLE_FRAMES * 4], audible.to_vec()].concat();
    let first_timestamp = peer.server_now_us() + 200_000;
    stream(
        &mut peer,
        &bench,
        first_timestamp,
        &sent,
        sent.len() as u64 / 4,
    );
    let mut muted = settings("capture");
    muted.snapshot.muted = true;
    muted.snapshot.gain_ramp_frames = 0;
    apply(&mut bench, muted);
    let chunks = (sent.len() / 4 / CHUNK_FRAMES) as i64;
    let frames = (PREAMBLE_FRAMES + PATTERN_FRAMES) as u64;
    stream(
        &mut peer,
        &bench,
        first_timestamp + chunks * 25_000,
        silenced,
        frames,
    );
    let streaming = bench.observed();
    assert_eq!(streaming.phase, SendspinTransportPhase::Streaming);
    assert!(streaming.timing.anchored, "a muted source stays scheduled");
    assert_eq!(streaming.timing.dropped_frames, 0);
    let (capture, closed) = finish(peer, bench, &directory);
    assert_eq!(capture.len() as u64, (frames + silence(closed)) * 4);
    // Every frame outside this span is silence, so the muted frames reached the output as silence.
    assert!(audible_span(&capture) == audible);
}

/// Returns these samples as the output holds them behind one gain stage.
fn attenuated(pcm: &[u8], gain: f64) -> Vec<u8> {
    let (samples, _) = pcm.as_chunks::<2>();
    let scaled = |sample: &[u8; 2]| (f64::from(i16::from_le_bytes(*sample)) * gain).round() as i16;
    samples
        .iter()
        .flat_map(|sample| scaled(sample).to_le_bytes())
        .collect()
}
/// The gain of the server stage at this volume, as the gain ramp computes it from decibels.
fn stage_gain(volume: u8) -> f64 {
    10f64.powf(20.0 * Volume::new(volume).unwrap().amplitude().log10() / 20.0)
}
/// Sends one server command and returns the volume and the mute that the player then reports.
fn command(peer: &mut peer::PlayerPeer, player: serde_json::Value) -> (u64, bool) {
    peer.command(player);
    let state = peer.await_player_state();
    (
        state["volume"].as_u64().unwrap(),
        state["muted"].as_bool().unwrap(),
    )
}
/// Sends consecutive stretches of one stream. A chunk of silence leads each one, so a gain ramp ends inside it.
struct Stretches {
    next_timestamp: i64,
    sent: u64,
}
impl Stretches {
    fn send(&mut self, peer: &mut peer::PlayerPeer, bench: &Bench, lead_frames: usize, pcm: &[u8]) {
        let pcm = [vec![0; lead_frames * 4], pcm.to_vec()].concat();
        self.sent += pcm.len() as u64 / 4;
        stream(peer, bench, self.next_timestamp, &pcm, self.sent);
        self.next_timestamp += (pcm.len() / 4 / CHUNK_FRAMES) as i64 * 25_000;
    }
}

#[test]
fn the_capture_follows_the_server_stage_and_full_volume_stays_bit_exact() {
    let Some(directory) = isolate(
        "worker::sendspin_tests::the_capture_follows_the_server_stage_and_full_volume_stays_bit_exact",
    ) else {
        return;
    };
    let bench = Bench::start(settings("capture"));
    let mut peer = streaming_peer(&bench);
    let [exact, halved, muted, restored] = parts();
    let mut stream = Stretches {
        next_timestamp: peer.server_now_us() + 200_000,
        sent: 0,
    };
    stream.send(&mut peer, &bench, PREAMBLE_FRAMES, &exact);
    let live = bench.observed().meter.unwrap();
    assert!(live.peak_dbfs.iter().all(|db| *db > -120));
    assert!(live.bands_dbfs.iter().any(|db| *db > -120));
    let volume = command(
        &mut peer,
        serde_json::json!({"command":"volume","volume":50}),
    );
    assert_eq!(volume, (50, false));
    stream.send(&mut peer, &bench, CHUNK_FRAMES, &halved);
    let mute = command(&mut peer, serde_json::json!({"command":"mute","mute":true}));
    assert_eq!(mute, (50, true));
    stream.send(&mut peer, &bench, CHUNK_FRAMES, &muted);
    let silent = bench.observed().meter.unwrap();
    assert_eq!(silent.peak_dbfs, [-120; 2]);
    assert_eq!(silent.rms_dbfs, [-120; 2]);
    assert_eq!(silent.bands_dbfs, [-120; 40]);
    // The specification keeps the two apart: a volume command leaves the mute alone.
    let volume = command(
        &mut peer,
        serde_json::json!({"command":"volume","volume":100}),
    );
    assert_eq!(volume, (100, true));
    assert!(bench.observed().server_muted);
    let unmute = command(
        &mut peer,
        serde_json::json!({"command":"mute","mute":false}),
    );
    assert_eq!(unmute, (100, false));
    stream.send(&mut peer, &bench, CHUNK_FRAMES, &restored);
    let observed = bench.observed();
    assert_eq!(
        (observed.server_volume, observed.server_muted),
        (100, false)
    );
    assert_eq!(observed.timing.dropped_frames, 0);
    let (capture, closed) = finish(peer, bench, &directory);
    let (audible, silent) = without_silence(&capture);
    // Full volume passes every bit. Volume 50 scales by 0.5^1.5, and the mute leaves nothing.
    assert!(audible == [exact, attenuated(&halved, stage_gain(50)), restored].concat());
    let quiet = (PREAMBLE_FRAMES + 3 * CHUNK_FRAMES) as u64 + PART_FRAMES;
    assert_eq!(silent, silence(closed) + quiet);
}

/// Earph's volume and mute are the user's safety controls. The server stage only attenuates behind them.
#[test]
fn the_server_cannot_raise_the_output_above_the_earph_level_or_clear_an_earph_mute() {
    let Some(directory) = isolate(
        "worker::sendspin_tests::the_server_cannot_raise_the_output_above_the_earph_level_or_clear_an_earph_mute",
    ) else {
        return;
    };
    let mut quiet = settings("capture");
    quiet.snapshot.software_gain_db = -6.0;
    let earph = 10f64.powf(-6.0 / 20.0);
    let mut bench = Bench::start(quiet.clone());
    let mut peer = streaming_peer(&bench);
    let [level, halved, muted, _] = parts();
    let mut stream = Stretches {
        next_timestamp: peer.server_now_us() + 200_000,
        sent: 0,
    };
    // Full volume and an unmute are the most that a server can ask for. They change nothing.
    peer.command(serde_json::json!({"command":"volume","volume":100}));
    peer.command(serde_json::json!({"command":"mute","mute":false}));
    stream.send(&mut peer, &bench, PREAMBLE_FRAMES, &level);
    let volume = command(
        &mut peer,
        serde_json::json!({"command":"volume","volume":50}),
    );
    assert_eq!(volume, (50, false));
    stream.send(&mut peer, &bench, CHUNK_FRAMES, &halved);
    // The user mutes Earph. The server then opens its own stage as far as it can.
    quiet.snapshot.muted = true;
    quiet.snapshot.gain_ramp_frames = 0;
    apply(&mut bench, quiet);
    peer.command(serde_json::json!({"command":"mute","mute":false}));
    let volume = command(
        &mut peer,
        serde_json::json!({"command":"volume","volume":100}),
    );
    assert_eq!(volume, (100, false));
    stream.send(&mut peer, &bench, CHUNK_FRAMES, &muted);
    let observed = bench.observed();
    assert_eq!(
        (observed.server_volume, observed.server_muted),
        (100, false)
    );
    let (capture, _) = finish(peer, bench, &directory);
    let (audible, _) = without_silence(&capture);
    let at_level = attenuated(&level, earph);
    let below = attenuated(&attenuated(&halved, earph), stage_gain(50));
    // At full server volume the capture is the Earph level, bit for bit.
    let (captured_level, captured_below) = audible.split_at(at_level.len());
    assert!(captured_level == at_level);
    assert!(captured_below == below, "the Earph mute held");
    // No captured sample of the attenuated stretch is louder than the same sample at the Earph level.
    let limit = attenuated(&halved, earph);
    let (captured, _) = captured_below.as_chunks::<2>();
    let (limit, _) = limit.as_chunks::<2>();
    assert_eq!(captured.len(), limit.len());
    assert!(captured.iter().zip(limit).all(|(captured, limit)| {
        i16::from_le_bytes(*captured).unsigned_abs() <= i16::from_le_bytes(*limit).unsigned_abs()
    }));
}

/// A ramp advances only with scheduled audio. A command between two streams must not ramp into the next one.
#[test]
fn a_server_command_between_streams_holds_from_the_first_frame_of_the_next_stream() {
    let Some(directory) = isolate(
        "worker::sendspin_tests::a_server_command_between_streams_holds_from_the_first_frame_of_the_next_stream",
    ) else {
        return;
    };
    let bench = unity_bench();
    let mut peer = streaming_peer(&bench);
    let [exact, halved, muted, _] = parts();
    let mut stream = Stretches {
        next_timestamp: peer.server_now_us() + 150_000,
        sent: 0,
    };
    stream.send(&mut peer, &bench, 0, &exact);
    for (player, pcm) in [
        (serde_json::json!({"command":"volume","volume":50}), &halved),
        (serde_json::json!({"command":"mute","mute":true}), &muted),
    ] {
        peer.end_stream();
        peer.serve_until("the source awaits another stream", || {
            bench.observed().phase == SendspinTransportPhase::AwaitingStream
        });
        command(&mut peer, player);
        peer.start_stream();
        stream.next_timestamp = peer.server_now_us() + 150_000;
        // No silence leads this stretch, so a ramp would show in its first frames.
        stream.send(&mut peer, &bench, 0, pcm);
    }
    let (capture, closed) = finish(peer, bench, &directory);
    let (audible, silent) = without_silence(&capture);
    assert!(audible == [exact, attenuated(&halved, stage_gain(50))].concat());
    assert_eq!(silent, silence(closed) + PART_FRAMES);
}

/// A reconnect inside one session starts its new source at the stage that the server last set.
#[test]
fn a_source_that_a_reconnect_starts_declares_the_server_stage_that_it_was_handed() {
    let Some(directory) = isolate(
        "worker::sendspin_tests::a_source_that_a_reconnect_starts_declares_the_server_stage_that_it_was_handed",
    ) else {
        return;
    };
    let bench = Bench::start_at(settings("capture"), 50, true);
    let mut peer = peer::PlayerPeer::accept(&bench.listener);
    let state = peer.activate_player();
    assert_eq!(
        (&state["player"]["volume"], &state["player"]["muted"]),
        (&50.into(), &true.into())
    );
    peer.serve_until("the source awaits its first stream", || {
        bench.observed().phase == SendspinTransportPhase::AwaitingStream
    });
    let observed = bench.observed();
    assert_eq!((observed.server_volume, observed.server_muted), (50, true));
    peer.start_stream();
    let pattern = parts()[0].clone();
    let mut stream = Stretches {
        next_timestamp: peer.server_now_us() + 200_000,
        sent: 0,
    };
    stream.send(&mut peer, &bench, PREAMBLE_FRAMES, &pattern);
    let (capture, _) = finish(peer, bench, &directory);
    assert!(
        capture.iter().all(|byte| *byte == 0),
        "the handed mute held"
    );
}

#[test]
fn held_lifecycle_reader_closes_sendspin_before_it_resumes() {
    let Some(directory) =
        isolate("worker::sendspin_tests::held_lifecycle_reader_closes_sendspin_before_it_resumes")
    else {
        return;
    };
    for (fail_close, expected) in [
        (false, ErrorCode::ResourceBudgetExceeded),
        (true, ErrorCode::OutputFault),
    ] {
        FAIL_CLOSE.store(fail_close, Ordering::Release);
        let mut bench = Bench::with_worker(
            settings("capture"),
            100,
            false,
            Worker::with_event_capacity(1),
        );
        // Preparing occupies the host slot. This real unsupported seek adds a distinct transition.
        bench
            .worker
            .send(Action::Seek {
                settings: settings("capture"),
                position: 1,
            })
            .unwrap();
        wait("pressure closes the source before any host read", || {
            bench.observed().phase == SendspinTransportPhase::Closed
        });
        let closed = bench.observed();
        assert_eq!(closed.submitted_frames, 0);
        assert_eq!(bench.reported(), (SendspinTransportPhase::Preparing, None));
        assert_eq!(
            bench.reported(),
            (
                SendspinTransportPhase::Preparing,
                Some(ErrorCode::CapabilityUnsupported)
            )
        );
        assert_eq!(
            bench.reported(),
            (SendspinTransportPhase::Closed, Some(expected))
        );
        assert_eq!(closed, bench.observed());
        assert_eq!(
            fs::metadata(directory.join("capture.pcm")).unwrap().len(),
            0
        );
        bench.retire();
    }
}

#[test]
fn seek_is_refused_and_pause_stop_or_cancellation_close_the_source() {
    if isolate(
        "worker::sendspin_tests::seek_is_refused_and_pause_stop_or_cancellation_close_the_source",
    )
    .is_none()
    {
        return;
    }
    // No peer accepts these connections, so each transport stays in its upgrade.
    let preparing = (SendspinTransportPhase::Preparing, None);
    let closed = (SendspinTransportPhase::Closed, None);
    let mut bench = Bench::start(settings("capture"));
    assert_eq!(bench.reported(), preparing);
    let seek = Action::Seek {
        settings: settings("capture"),
        position: 0,
    };
    bench.worker.send(seek).unwrap();
    assert_eq!(
        bench.reported(),
        (
            SendspinTransportPhase::Preparing,
            Some(ErrorCode::CapabilityUnsupported)
        ),
        "a refused seek leaves the source running"
    );
    // Pause is a safety action. This source cannot hold a stream, so it closes.
    bench
        .worker
        .send(Action::Pause(settings("capture")))
        .unwrap();
    assert_eq!(bench.reported(), closed);
    assert_eq!(bench.retire(), Some(DriverError::Cancelled));

    let mut bench = Bench::start(settings("capture"));
    assert_eq!(bench.reported(), preparing);
    let stop = StopRequest {
        request_id: RequestId::new("stop").unwrap(),
        settings: settings("capture"),
    };
    bench.worker.send(Action::Stop(stop)).unwrap();
    assert_eq!(bench.reported(), closed);
    assert!(matches!(
        bench.worker.events.recv_timeout(DEADLINE),
        Ok(Event::Stopped {
            observation: None,
            ..
        })
    ));
    assert_eq!(bench.retire(), Some(DriverError::Cancelled));

    let mut bench = Bench::start(settings("capture"));
    assert_eq!(bench.reported(), preparing);
    bench.worker.cancel_active();
    // The source reports Closed only after its output stopped without an error.
    assert_eq!(bench.reported(), closed);
    assert_eq!(bench.observed().phase, SendspinTransportPhase::Closed);
    assert_eq!(bench.retire(), Some(DriverError::Cancelled));
}

#[test]
fn a_failed_start_reports_one_closed_event_that_carries_its_error() {
    if isolate(
        "worker::sendspin_tests::a_failed_start_reports_one_closed_event_that_carries_its_error",
    )
    .is_none()
    {
        return;
    }
    let mut ramp = settings("capture");
    ramp.snapshot.gain_ramp_frames = 48001;
    for (settings, code) in [
        (settings("missing"), ErrorCode::DeviceUnavailable),
        (ramp, ErrorCode::SafetyPolicyBlocked),
    ] {
        let mut bench = Bench::start_at(settings, 40, true);
        assert_eq!(
            bench.reported(),
            (SendspinTransportPhase::Closed, Some(code))
        );
        let closed = bench.observed();
        assert_eq!(closed.phase, SendspinTransportPhase::Closed);
        let failure = serde_json::to_value(closed).unwrap();
        if code == ErrorCode::DeviceUnavailable {
            assert_eq!(failure["failure_stage"], "output_prepare");
        } else {
            assert!(failure["failure_stage"].is_null());
        }
        // A reconnect handed this stage. The refusal must not report full volume in its place.
        assert_eq!((closed.server_volume, closed.server_muted), (40, true));
        settle(&mut bench);
        assert!(
            bench.worker.events.try_recv().is_err(),
            "a failed start reports once"
        );
        assert_eq!(bench.retire(), Some(DriverError::Cancelled));
    }
}

#[test]
fn a_worker_that_wakes_late_after_a_clear_records_the_wait_and_skips_only_expired_frames() {
    let Some(directory) = isolate(
        "worker::sendspin_tests::a_worker_that_wakes_late_after_a_clear_records_the_wait_and_skips_only_expired_frames",
    ) else {
        return;
    };
    let mut settings = settings("capture");
    settings.snapshot.gain_ramp_frames = 0;
    let mut connection = drift_fixture::Connection::start(settings, false);
    let mut media = connection.media();
    let [first, second, ..] = parts();
    let first = &first[..CHUNK_FRAMES * 4];
    let second = &second[..CHUNK_FRAMES * 4];
    media.burst(first, 150_000);
    media.clear();
    let target = media.wake_late(second, 150_000, 8_220);
    let timing = connection.finish();
    let capture = fs::read(directory.join("capture.pcm")).unwrap();
    let (audible, silent) = without_silence(&capture);
    assert_eq!(timing.dropped_frames, 395);
    assert!(audible == [first, &second[395 * 4..]].concat());
    assert_eq!(silent, silence(timing));
    assert_eq!((timing.anchors, timing.underruns), (2, 0));
    let late = FIRST_LATE_ANCHOR.get().expect("record the late anchor");
    let AnchorWait {
        facts: wait,
        until_us,
    } = late.wait.expect("the early chunk waited");
    let write = late.decision;
    let server_us = late.server_us;
    assert_eq!(
        (server_us, wait.target_us, write.target_us),
        (target, target, target)
    );
    assert_eq!(wait.target_us - wait.now_us, 150_000);
    assert_eq!(until_us, target - 5_000);
    assert_eq!(write.now_us - target, 8_220);
    assert_eq!(write.delay_frames, Some(0));
    assert_eq!(write.mapping_revision, wait.mapping_revision);
    assert_eq!(late.skipped_frames, timing.dropped_frames);
}

#[test]
fn a_full_clear_discards_queued_audio_and_the_next_audio_anchors_again() {
    let Some(directory) = isolate(
        "worker::sendspin_tests::a_full_clear_discards_queued_audio_and_the_next_audio_anchors_again",
    ) else {
        return;
    };
    let bench = unity_bench();
    let mut peer = streaming_peer(&bench);
    let [first, cleared, second, third] = parts();
    let play_section = |peer: &mut peer::PlayerPeer, timestamp, pcm: &[u8], sent| {
        let peer_lead_us = timestamp - peer.server_now_us();
        stream(peer, &bench, timestamp, pcm, sent);
        (peer_lead_us, bench.observed().timing)
    };
    let start = peer.server_now_us() + 100_000;
    let first_observation = play_section(&mut peer, start, &first, PART_FRAMES);
    assert_eq!(first_observation.1.anchors, 1);
    // These timestamps continue the first part. Only the clear makes this audio anchor again.
    peer.clear_stream(None);
    let second_observation = play_section(&mut peer, start + PART_US, &second, 2 * PART_FRAMES);
    let timing = second_observation.1;
    assert!(timing.anchored);
    assert_eq!(timing.anchors, 2, "audio after a full clear anchors again");
    // This audio is due in three seconds, so it is still queued when the clear arrives.
    for (index, chunk) in cleared.chunks(CHUNK_FRAMES * 4).enumerate() {
        peer.send_chunk(start + 3_000_000 + index as i64 * 25_000, chunk);
        let paced = Instant::now() + Duration::from_millis(5);
        peer.serve_until("chunk pacing", || Instant::now() >= paced);
    }
    peer.clear_stream(None);
    let restart = peer.server_now_us() + 150_000;
    let third_observation = play_section(&mut peer, restart, &third, 3 * PART_FRAMES);
    // Write after the last section so diagnostics cannot delay the next clear or first chunk.
    for (name, timestamp, pcm, (peer_lead_us, timing)) in [
        ("first", start, &first, first_observation),
        ("second", start + PART_US, &second, second_observation),
        ("third", restart, &third, third_observation),
    ] {
        let first_marker = u16::from_le_bytes([pcm[0], pcm[1]]);
        eprintln!(
            "section={name} server_us={timestamp} first_marker={first_marker} peer_lead_us={peer_lead_us} \
             first_lead_us={:?} first_wait_us={:?} dropped_frames={}",
            timing.first_lead_us, timing.first_wait_us, timing.dropped_frames
        );
    }
    if let Some(late) = FIRST_LATE_ANCHOR.get() {
        eprintln!("first late anchor {late:?}");
    }
    let streaming = bench.observed();
    assert_eq!(streaming.phase, SendspinTransportPhase::Streaming);
    assert_eq!(streaming.timing.anchors, 3);
    assert_eq!(streaming.timing.underruns, 0);
    let (capture, closed) = finish(peer, bench, &directory);
    assert_capture(&capture, &[&first, &second, &third], closed);
}

#[test]
fn a_partial_clear_keeps_submitted_audio_and_trims_its_replacement() {
    let Some(directory) = isolate(
        "worker::sendspin_tests::a_partial_clear_keeps_submitted_audio_and_trims_its_replacement",
    ) else {
        return;
    };
    let bench = unity_bench();
    let mut peer = streaming_peer(&bench);
    let [first, replacement, ..] = parts();
    let start = peer.server_now_us() + 100_000;
    stream(&mut peer, &bench, start, &first, PART_FRAMES);
    // The output already accepted the whole first part, so its second half cannot be retracted.
    // The replacement starts at the cutoff. Its first half covers that submitted audio.
    let cutoff = start + PART_US / 2;
    peer.clear_stream(Some(cutoff));
    stream(
        &mut peer,
        &bench,
        cutoff,
        &replacement,
        PART_FRAMES + PART_FRAMES / 2,
    );
    // A wrongly accepted replacement would follow here.
    let settled = Instant::now() + Duration::from_millis(100);
    peer.serve_until("the scheduler stays idle", || Instant::now() >= settled);
    let streaming = bench.observed();
    assert_eq!(streaming.phase, SendspinTransportPhase::Streaming);
    assert_eq!(
        streaming.timing.anchors, 1,
        "a partial clear keeps the anchor"
    );
    let (capture, closed) = finish(peer, bench, &directory);
    let kept = &replacement[replacement.len() / 2..];
    assert_capture(&capture, &[&first, kept], closed);
}

#[test]
fn a_second_stream_after_a_stream_end_plays_exactly_and_anchors_again() {
    let Some(directory) = isolate(
        "worker::sendspin_tests::a_second_stream_after_a_stream_end_plays_exactly_and_anchors_again",
    ) else {
        return;
    };
    let bench = unity_bench();
    let mut peer = streaming_peer(&bench);
    let [first, second, ..] = parts();
    let start = peer.server_now_us() + 100_000;
    stream(&mut peer, &bench, start, &first, PART_FRAMES);
    let first_drops = bench.observed().timing.dropped_frames;
    peer.end_stream();
    peer.serve_until("the source awaits another stream", || {
        bench.observed().phase == SendspinTransportPhase::AwaitingStream
    });
    assert!(!bench.observed().timing.anchored);
    peer.start_stream();
    let restart = peer.server_now_us() + 150_000;
    stream(&mut peer, &bench, restart, &second, 2 * PART_FRAMES);
    let streaming = bench.observed();
    // The parent reports the child log on failure. Record both sections after the restart settles.
    eprintln!(
        "first server_us={start} dropped_frames={first_drops}; restart server_us={restart} dropped_frames={}; first late anchor {:?}",
        streaming.timing.dropped_frames - first_drops,
        FIRST_LATE_ANCHOR.get(),
    );
    assert_eq!(streaming.phase, SendspinTransportPhase::Streaming);
    assert_eq!(streaming.timing.anchors, 2);
    let (capture, closed) = finish(peer, bench, &directory);
    assert_capture(&capture, &[&first, &second], closed);
}

#[test]
fn a_reactivated_player_declares_again_and_plays_the_next_stream() {
    let Some(directory) = isolate(
        "worker::sendspin_tests::a_reactivated_player_declares_again_and_plays_the_next_stream",
    ) else {
        return;
    };
    let bench = unity_bench();
    let mut peer = streaming_peer(&bench);
    let [first, lost, second, _] = parts();
    let start = peer.server_now_us() + 100_000;
    stream(&mut peer, &bench, start, &first, PART_FRAMES);
    // This audio is due in three seconds, so the lost role finds it queued.
    for (index, chunk) in lost.chunks(CHUNK_FRAMES * 4).enumerate() {
        peer.send_chunk(start + 3_000_000 + index as i64 * 25_000, chunk);
        let paced = Instant::now() + Duration::from_millis(5);
        peer.serve_until("chunk pacing", || Instant::now() >= paced);
    }
    peer.activate_idle();
    peer.serve_until("the source loses its player role", || {
        bench.observed().phase == SendspinTransportPhase::Preparing
    });
    assert_eq!(
        peer.activate_player()["available"],
        true,
        "a new activation gets a new available declaration"
    );
    peer.serve_until("the source awaits a stream again", || {
        bench.observed().phase == SendspinTransportPhase::AwaitingStream
    });
    peer.start_stream();
    let restart = peer.server_now_us() + 150_000;
    stream(&mut peer, &bench, restart, &second, 2 * PART_FRAMES);
    let streaming = bench.observed();
    assert_eq!(streaming.phase, SendspinTransportPhase::Streaming);
    assert_eq!(streaming.timing.anchors, 2);
    let (capture, closed) = finish(peer, bench, &directory);
    assert_capture(&capture, &[&first, &second], closed);
}

#[test]
fn a_starvation_gap_longer_than_100_ms_anchors_again_and_plays_both_sides_exactly() {
    let Some(directory) = isolate(
        "worker::sendspin_tests::a_starvation_gap_longer_than_100_ms_anchors_again_and_plays_both_sides_exactly",
    ) else {
        return;
    };
    let bench = unity_bench();
    let mut peer = streaming_peer(&bench);
    let [first, second, ..] = parts();
    let start = peer.server_now_us() + 100_000;
    stream(&mut peer, &bench, start, &first, PART_FRAMES);
    assert_eq!(bench.observed().timing.anchors, 1);
    // The server sends nothing for 300 ms of its timeline.
    stream(
        &mut peer,
        &bench,
        start + PART_US + 300_000,
        &second,
        2 * PART_FRAMES,
    );
    let streaming = bench.observed();
    assert_eq!(streaming.phase, SendspinTransportPhase::Streaming);
    assert!(streaming.timing.anchored);
    assert_eq!(streaming.timing.anchors, 2, "a long gap anchors again");
    // Each anchor pads at most 5 ms. The scheduler waits out the gap. Idle silence fills it.
    let pad = streaming.timing.inserted_silence_frames;
    assert!(pad <= 2 * ANCHOR_PAD_FRAMES, "anchor pads {pad}");
    let (capture, closed) = finish(peer, bench, &directory);
    assert_capture(&capture, &[&first, &second], closed);
}

#[test]
fn audio_beyond_the_timeline_budget_closes_the_source_with_a_reported_failure() {
    if isolate(
        "worker::sendspin_tests::audio_beyond_the_timeline_budget_closes_the_source_with_a_reported_failure",
    )
    .is_none()
    {
        return;
    }
    let mut bench = unity_bench();
    let mut peer = streaming_peer(&bench);
    let chunk = vec![1; CHUNK_FRAMES * 4];
    // This audio is due in one minute, so nothing plays and every chunk stays charged.
    let start = peer.server_now_us() + 60_000_000;
    // Each chunk costs its payload and a 13-byte header against the wire budget.
    let fitting = earph_sendspin::player::MAX_OUTSTANDING_WIRE_BYTES / (chunk.len() + 13);
    for index in 0..fitting {
        peer.send_chunk(start + index as i64 * 25_000, &chunk);
        let paced = Instant::now() + Duration::from_millis(5);
        peer.serve_until("chunk pacing", || Instant::now() >= paced);
    }
    assert_eq!(
        bench.observed().phase,
        SendspinTransportPhase::Streaming,
        "audio within the budget keeps the source open"
    );
    peer.send_chunk(start + fitting as i64 * 25_000, &chunk);
    // The source cancels its connection, so the client ends it.
    peer.serve_to_close("the source closes its connection");
    wait("the source reports its close", || {
        bench.observed().phase == SendspinTransportPhase::Closed
    });
    let closed = bench.observed();
    assert_eq!(
        closed.submitted_frames, closed.timing.idle_silence_frames,
        "only idle silence reached the output"
    );
    for expected in [
        (SendspinTransportPhase::Preparing, None),
        (SendspinTransportPhase::AwaitingStream, None),
        (SendspinTransportPhase::Streaming, None),
        (
            SendspinTransportPhase::Closed,
            Some(ErrorCode::ResourceBudgetExceeded),
        ),
    ] {
        assert_eq!(bench.reported(), expected);
    }
    assert_eq!(bench.retire(), Some(DriverError::Cancelled));
}

#[test]
fn an_output_underrun_reprepares_the_output_and_anchors_again_with_gain_unchanged() {
    let Some(directory) = isolate(
        "worker::sendspin_tests::an_output_underrun_reprepares_the_output_and_anchors_again_with_gain_unchanged",
    ) else {
        return;
    };
    let mut settings = settings("capture");
    settings.snapshot.gain_ramp_frames = 0;
    let mut bench = Bench::start(settings.clone());
    let mut peer = streaming_peer(&bench);
    let [first, second, muted, _] = parts();
    let start = peer.server_now_us() + 100_000;
    stream(&mut peer, &bench, start, &first, PART_FRAMES);
    // The next audible write fails as a native underrun does, with part of a chunk already in the period.
    AUDIBLE_UNDERRUNS.store(1, Ordering::Release);
    stream(&mut peer, &bench, start + PART_US, &second, 2 * PART_FRAMES);
    assert_eq!(
        AUDIBLE_UNDERRUNS.load(Ordering::Acquire),
        0,
        "the seam failed a write"
    );
    let recovered = bench.observed();
    assert_eq!(recovered.phase, SendspinTransportPhase::Streaming);
    assert_eq!(recovered.timing.underruns, 1);
    assert!(recovered.timing.anchored);
    assert_eq!(recovered.timing.anchors, 2, "an underrun anchors again");
    // A muted session stays muted across the next recovery. This failure may hit idle silence.
    settings.snapshot.muted = true;
    apply(&mut bench, settings);
    UNDERRUNS.store(1, Ordering::Release);
    stream(
        &mut peer,
        &bench,
        start + 2 * PART_US,
        &muted,
        3 * PART_FRAMES,
    );
    let streaming = bench.observed();
    assert_eq!(streaming.phase, SendspinTransportPhase::Streaming);
    assert_eq!(streaming.timing.underruns, 2);
    assert_eq!(streaming.timing.anchors, 3);
    assert_eq!(streaming.timing.dropped_frames, 0);
    let (capture, closed) = finish(peer, bench, &directory);
    // Unity gain survived the first recovery: both audible parts are exact, with no frame lost.
    let (audible, silent) = without_silence(&capture);
    assert!(audible == [first, second].concat());
    assert_eq!(
        silent,
        PART_FRAMES + silence(closed),
        "the muted part reaches the output as silence"
    );
}

#[test]
fn an_underrun_before_the_recovered_output_accepts_a_frame_closes_the_source() {
    if isolate(
        "worker::sendspin_tests::an_underrun_before_the_recovered_output_accepts_a_frame_closes_the_source",
    )
    .is_none()
    {
        return;
    }
    let mut bench = unity_bench();
    let mut peer = streaming_peer(&bench);
    let [first, second, ..] = parts();
    let start = peer.server_now_us() + 100_000;
    stream(&mut peer, &bench, start, &first, PART_FRAMES);
    // The first write after the recovery fails too. No real underrun does that.
    UNDERRUNS.store(2, Ordering::Release);
    peer.send_chunk(start + PART_US, &second[..CHUNK_FRAMES * 4]);
    // The source cancels its connection, so the client ends it.
    peer.serve_to_close("the source closes its connection");
    wait("the source reports its close", || {
        bench.observed().phase == SendspinTransportPhase::Closed
    });
    let closed = bench.observed();
    assert_eq!(closed.timing.underruns, 1, "the second failure is final");
    for expected in [
        (SendspinTransportPhase::Preparing, None),
        (SendspinTransportPhase::AwaitingStream, None),
        (SendspinTransportPhase::Streaming, None),
        (SendspinTransportPhase::Closed, Some(ErrorCode::OutputFault)),
    ] {
        assert_eq!(bench.reported(), expected);
    }
    assert_eq!(bench.retire(), Some(DriverError::Cancelled));
}

#[test]
fn a_slow_starting_output_runs_on_idle_silence_before_each_anchor_so_audio_starts_on_time() {
    let Some(directory) = isolate(
        "worker::sendspin_tests::a_slow_starting_output_runs_on_idle_silence_before_each_anchor_so_audio_starts_on_time",
    ) else {
        return;
    };
    const LEAD: Duration = Duration::from_millis(400);
    // The output runs 150 ms after its start request, as a slow device does.
    // Build the audio first. Idle silence fills a starting output within 20 ms of the stream start.
    // A later chunk waits behind a blocked silence period, and its first lead then reads low.
    let [first, second, ..] = parts();
    let bench = clocked_bench(150);
    let mut peer = streaming_peer(&bench);
    let first_due = Instant::now() + LEAD;
    let start = peer.server_now_us() + LEAD.as_micros() as i64;
    stream(&mut peer, &bench, start, &first, PART_FRAMES);
    assert_eq!(bench.observed().timing.anchors, 1);
    // A stream end releases the output, so the next stream needs a running output again.
    peer.end_stream();
    peer.serve_until("the source awaits another stream", || {
        bench.observed().phase == SendspinTransportPhase::AwaitingStream
    });
    peer.start_stream();
    let second_due = Instant::now() + LEAD;
    let restart = peer.server_now_us() + LEAD.as_micros() as i64;
    stream(&mut peer, &bench, restart, &second, 2 * PART_FRAMES);
    let streaming = bench.observed();
    assert_eq!(streaming.phase, SendspinTransportPhase::Streaming);
    assert_eq!(streaming.timing.anchors, 2);
    assert_eq!(streaming.timing.underruns, 0);
    assert_eq!(streaming.timing.dropped_frames, 0);
    assert!(streaming.timing.idle_silence_frames > 0);
    assert!(streaming.timing.backend_delay_known);
    assert_eq!(
        streaming.timing.backend_delay_basis,
        Some("test_output_clock")
    );
    // The peer stamped each first chunk 400 ms ahead, and the source saw it before the output ran.
    let lead = streaming.timing.first_lead_us.expect("a first lead");
    assert!((300_000..=400_000).contains(&lead), "first lead {lead}");
    let least = streaming.timing.min_first_lead_us.expect("a least lead");
    assert!((300_000..=lead).contains(&least), "least lead {least}");
    // In the second stream the first decision waited for the output, which takes 150 ms to run.
    let waited = streaming.timing.first_wait_us.expect("a first wait");
    assert!((100_000..=300_000).contains(&waited), "first wait {waited}");
    assert!(streaming.timing.max_first_wait_us >= waited);
    assert_audible_on_time(&[first_due, second_due]);
    // A stream end releases the output. Nothing feeds it between streams.
    peer.end_stream();
    peer.serve_until("the source awaits another stream", || {
        bench.observed().phase == SendspinTransportPhase::AwaitingStream
    });
    assert_no_idle_silence(&mut peer, &bench);
    let (capture, closed) = finish(peer, bench, &directory);
    assert_capture(&capture, &[&first, &second], closed);
}

#[test]
fn a_starved_running_output_stays_alive_on_idle_silence_and_the_next_audio_anchors_again() {
    let Some(directory) = isolate(
        "worker::sendspin_tests::a_starved_running_output_stays_alive_on_idle_silence_and_the_next_audio_anchors_again",
    ) else {
        return;
    };
    let [first, second, ..] = parts();
    let mut connection = drift_fixture::Connection::start(clocked_settings(20), false);
    let mut media = connection.media();
    let first_due = media.burst(&first, 200_000);
    media.idle(Duration::from_millis(300));
    let idle = media.observed();
    assert_eq!(idle.phase, SendspinTransportPhase::Streaming);
    assert!(
        !idle.timing.anchored,
        "idle silence ends contiguous playback"
    );
    assert!(idle.timing.idle_silence_frames > 0);
    let second_due = media.burst(&second, 200_000);
    let streaming = media.observed();
    assert_eq!(streaming.phase, SendspinTransportPhase::Streaming);
    assert_eq!(
        streaming.timing.anchors, 2,
        "audio after idle silence anchors again"
    );
    assert_eq!(streaming.timing.underruns, 0, "the output never ran dry");
    assert_audible_on_time(&[first_due, second_due]);
    let closed = connection.finish();
    let capture = fs::read(directory.join("capture.pcm")).unwrap();
    assert_capture(&capture, &[&first, &second], closed);
}

#[test]
fn an_output_without_a_clock_gets_idle_silence_no_faster_than_real_time() {
    let Some(directory) = isolate(
        "worker::sendspin_tests::an_output_without_a_clock_gets_idle_silence_no_faster_than_real_time",
    ) else {
        return;
    };
    // Idle silence keeps three periods, and at least 30 ms, in the output.
    const DEPTH_FRAMES: u64 = 1440;
    let bench = unity_bench();
    let started = Instant::now();
    let mut peer = streaming_peer(&bench);
    let [first, ..] = parts();
    // The file device accepts any amount at once. Only the clock bounds the silence of this wait.
    let start = peer.server_now_us() + 300_000;
    stream(&mut peer, &bench, start, &first, PART_FRAMES);
    let elapsed = started.elapsed().as_micros() as u64 * 48 / 1000;
    let timing = bench.observed().timing;
    let idle = timing.idle_silence_frames;
    // The wait lasts 300 ms. The anchor pad and one tick of slack stay outside the idle silence.
    assert!(idle >= 13_000, "idle silence {idle}");
    assert!(idle <= elapsed + DEPTH_FRAMES, "idle silence {idle}");
    assert_eq!(
        timing.anchors, 1,
        "idle silence before an anchor moves no audio"
    );
    assert_eq!(timing.dropped_frames, 0);
    assert!(timing.inserted_silence_frames <= ANCHOR_PAD_FRAMES);
    peer.end_stream();
    peer.serve_until("the source awaits another stream", || {
        bench.observed().phase == SendspinTransportPhase::AwaitingStream
    });
    assert_no_idle_silence(&mut peer, &bench);
    let (capture, closed) = finish(peer, bench, &directory);
    assert_capture(&capture, &[&first], closed);
    assert!(
        audible_span(&capture) == first,
        "no silence splits the audio"
    );
}

#[test]
fn a_full_clear_before_any_audio_keeps_the_output_running_on_idle_silence() {
    let Some(directory) = isolate(
        "worker::sendspin_tests::a_full_clear_before_any_audio_keeps_the_output_running_on_idle_silence",
    ) else {
        return;
    };
    // The lead is shorter than the 150 ms start, so only a running output plays this audio on time.
    const LEAD: Duration = Duration::from_millis(100);
    let bench = clocked_bench(150);
    let mut peer = streaming_peer(&bench);
    let [cleared, first, ..] = parts();
    // This audio is due in three seconds, so it is still queued when the clear arrives.
    let later = peer.server_now_us() + 3_000_000;
    for (index, chunk) in cleared.chunks(CHUNK_FRAMES * 4).enumerate() {
        peer.send_chunk(later + index as i64 * 25_000, chunk);
        let paced = Instant::now() + Duration::from_millis(5);
        peer.serve_until("chunk pacing", || Instant::now() >= paced);
    }
    let started = Instant::now() + Duration::from_millis(250);
    peer.serve_until("the output starts on idle silence", || {
        Instant::now() >= started
    });
    // The output holds only idle silence, so the clear has nothing to drop there.
    peer.clear_stream(None);
    let due = Instant::now() + LEAD;
    let start = peer.server_now_us() + LEAD.as_micros() as i64;
    stream(&mut peer, &bench, start, &first, PART_FRAMES);
    let streaming = bench.observed();
    assert_eq!(streaming.phase, SendspinTransportPhase::Streaming);
    assert_eq!(streaming.timing.anchors, 1);
    assert_eq!(
        streaming.timing.dropped_frames, 0,
        "the output never stopped"
    );
    assert_audible_on_time(&[due]);
    let (capture, closed) = finish(peer, bench, &directory);
    assert_capture(&capture, &[&first], closed);
}

#[test]
fn a_reported_device_latency_moves_audio_earlier_so_it_leaves_the_device_on_time() {
    let Some(directory) = isolate(
        "worker::sendspin_tests::a_reported_device_latency_moves_audio_earlier_so_it_leaves_the_device_on_time",
    ) else {
        return;
    };
    const LEAD: Duration = Duration::from_millis(600);
    // The device reports 200 ms, as a Bluetooth output does.
    DEVICE_LATENCY_FRAMES.store(9600, Ordering::Release);
    let bench = clocked_bench(150);
    // The player asks the server for its own 150 ms plus the device latency.
    let mut peer = streaming_peer_with_lead(&bench, 350);
    let [first, second, ..] = parts();
    let first_due = Instant::now() + LEAD;
    let start = peer.server_now_us() + LEAD.as_micros() as i64;
    stream(&mut peer, &bench, start, &first, PART_FRAMES);
    // A full clear keeps the output running. The next anchor counts the latency behind the held frames again.
    peer.clear_stream(None);
    let second_due = Instant::now() + LEAD;
    let restart = peer.server_now_us() + LEAD.as_micros() as i64;
    stream(&mut peer, &bench, restart, &second, 2 * PART_FRAMES);
    let timing = bench.observed().timing;
    assert_eq!(timing.anchors, 2);
    assert_eq!(timing.dropped_frames, 0);
    assert_eq!(timing.device_latency_frames, Some(9600));
    assert!(timing.device_latency_applied);
    assert_eq!(timing.backend_delay_basis, Some(DEVICE_LATENCY_BASIS));
    assert_eq!(
        timing.qualification,
        SendspinTimingQualification::Unqualified
    );
    // The seam plays each frame 200 ms after its clock passes it.
    assert_audible_on_time(&[first_due, second_due]);
    let (capture, closed) = finish(peer, bench, &directory);
    assert_capture(&capture, &[&first, &second], closed);
}

#[test]
fn a_server_lead_shorter_than_the_device_latency_drops_the_overdue_audio() {
    let Some(directory) = isolate(
        "worker::sendspin_tests::a_server_lead_shorter_than_the_device_latency_drops_the_overdue_audio",
    ) else {
        return;
    };
    // This server ignores the declared 350 ms and sends 150 ms ahead.
    const LEAD: Duration = Duration::from_millis(150);
    DEVICE_LATENCY_FRAMES.store(9600, Ordering::Release);
    let bench = clocked_bench(1);
    let mut peer = streaming_peer_with_lead(&bench, 350);
    let [first, second, ..] = parts();
    let pcm = [first, second].concat();
    let first_due = Instant::now() + LEAD;
    let start = peer.server_now_us() + LEAD.as_micros() as i64;
    stream(&mut peer, &bench, start, &pcm, 2 * PART_FRAMES);
    let (capture, timing) = finish(peer, bench, &directory);
    // The first audio is due 50 ms before the device can play it. The clock mapping may err by 2 ms.
    let dropped = timing.dropped_frames;
    assert!(
        (2400 - 96..2 * PART_FRAMES).contains(&dropped),
        "dropped {dropped} frames"
    );
    assert!(timing.device_latency_applied);
    // The peer sends faster than real time, so later audio has the lead and leaves on time.
    assert_audible_on_time(&[first_due + Duration::from_micros(dropped * 1000 / 48)]);
    assert!(
        audible_span(&capture) == &pcm[dropped as usize * 4..],
        "the capture is the audio without its first {dropped} frames"
    );
}

#[test]
fn a_full_clear_keeps_the_output_running_and_the_next_audio_needs_no_restart() {
    let Some(directory) = isolate(
        "worker::sendspin_tests::a_full_clear_keeps_the_output_running_and_the_next_audio_needs_no_restart",
    ) else {
        return;
    };
    // The lead is shorter than the 150 ms start, so only an output that kept running plays this audio on time.
    const LEAD: Duration = Duration::from_millis(100);
    let bench = clocked_bench(150);
    let mut peer = streaming_peer(&bench);
    let [first, second, third, _] = parts();
    let first_due = Instant::now() + Duration::from_millis(400);
    let start = peer.server_now_us() + 400_000;
    stream(&mut peer, &bench, start, &first, PART_FRAMES);
    // The output still holds the end of the first part. A track skip looks like this.
    peer.clear_stream(None);
    let second_due = Instant::now() + LEAD;
    let restart = peer.server_now_us() + LEAD.as_micros() as i64;
    stream(&mut peer, &bench, restart, &second, 2 * PART_FRAMES);
    let skipped = bench.observed().timing;
    assert_eq!(skipped.anchors, 2);
    assert_eq!(skipped.dropped_frames, 0, "the output never stopped");
    assert_eq!(skipped.underruns, 0);
    let waited = skipped.first_wait_us.expect("a first wait");
    assert!(waited <= 20_000, "first wait {waited}");
    // The cleared audio that the output held played on. State shows how much, within the depth.
    let held = skipped.clear_held_frames.expect("a running output reports");
    assert!(
        (1..=CLOCK_DEPTH_FRAMES).contains(&held),
        "the clear left {held} frames to play on"
    );
    assert_eq!(skipped.max_clear_held_frames, held);
    // The scheduled audio played out, so this clear meets an output that holds only idle silence.
    let starved = Instant::now() + Duration::from_millis(300);
    peer.serve_until("the server sends nothing", || Instant::now() >= starved);
    peer.clear_stream(None);
    let third_due = Instant::now() + LEAD;
    let restart = peer.server_now_us() + LEAD.as_micros() as i64;
    stream(&mut peer, &bench, restart, &third, 3 * PART_FRAMES);
    let streaming = bench.observed();
    assert_eq!(streaming.phase, SendspinTransportPhase::Streaming);
    assert_eq!(streaming.timing.anchors, 3);
    assert_eq!(streaming.timing.dropped_frames, 0);
    assert_eq!(streaming.timing.underruns, 0);
    assert_eq!(
        streaming.timing.clear_held_frames,
        Some(0),
        "idle silence is no cleared audio"
    );
    assert_eq!(streaming.timing.max_clear_held_frames, held);
    assert_eq!(streaming.timing.output_discarded_frames, 0);
    assert_audible_on_time(&[first_due, second_due, third_due]);
    let (capture, closed) = finish(peer, bench, &directory);
    // The file keeps every accepted frame, so the audio that played on after the first clear is there too.
    assert_capture(&capture, &[&first, &second, &third], closed);
}

#[test]
fn a_running_output_holds_at_most_the_idle_depth_of_scheduled_audio() {
    let Some(directory) = isolate(
        "worker::sendspin_tests::a_running_output_holds_at_most_the_idle_depth_of_scheduled_audio",
    ) else {
        return;
    };
    let bench = clocked_bench(20);
    let mut peer = streaming_peer(&bench);
    let [first, second, ..] = parts();
    let pcm = [first, second].concat();
    // The peer sends 400 ms of audio within 80 ms, far faster than the output plays it.
    let start = peer.server_now_us() + 200_000;
    stream(&mut peer, &bench, start, &pcm, 2 * PART_FRAMES);
    let peak = PEAK_HELD_FRAMES.load(Ordering::Acquire) as u64;
    assert!(peak > 0, "the seam saw audible writes");
    assert!(
        peak <= CLOCK_DEPTH_FRAMES,
        "the output held {peak} frames; its buffer takes {CLOCK_BUFFER_FRAMES}"
    );
    let timing = bench.observed().timing;
    assert_eq!(timing.anchors, 1, "the bound moves no audio");
    assert_eq!(timing.dropped_frames, 0);
    assert_eq!(timing.underruns, 0);
    assert_eq!(timing.output_discarded_frames, 0);
    // This stream end meets an output that still holds audio. The release drops it, and state counts it.
    peer.end_stream();
    peer.serve_until("the source awaits another stream", || {
        bench.observed().phase == SendspinTransportPhase::AwaitingStream
    });
    let discarded = bench.observed().timing.output_discarded_frames;
    assert!(
        (1..=CLOCK_DEPTH_FRAMES).contains(&discarded),
        "the stream end discarded {discarded} frames"
    );
    let (capture, closed) = finish(peer, bench, &directory);
    assert_eq!(closed.clear_held_frames, None, "no full clear arrived");
    // The file keeps every accepted frame, so it holds the discarded frames too.
    assert_capture(&capture, &[&pcm], closed);
}

#[test]
fn an_output_that_reports_a_backend_delay_has_no_bound_so_a_generous_report_starves_no_audio() {
    let Some(directory) = isolate(
        "worker::sendspin_tests::an_output_that_reports_a_backend_delay_has_no_bound_so_a_generous_report_starves_no_audio",
    ) else {
        return;
    };
    // The output reports a delay, as ALSA does, and that delay counts 20 ms behind its buffer.
    REPORTED_DELAY_EXTRA.store(961, Ordering::Release);
    let bench = clocked_bench(20);
    let mut peer = streaming_peer(&bench);
    let [first, second, ..] = parts();
    let pcm = [first, second].concat();
    // The peer sends 400 ms of audio within 80 ms, far faster than the output plays it.
    let start = peer.server_now_us() + 200_000;
    stream(&mut peer, &bench, start, &pcm, 2 * PART_FRAMES);
    // A bound on that delay would keep the buffer 20 ms short of the depth, or starve a longer tail for good.
    let peak = PEAK_HELD_FRAMES.load(Ordering::Acquire) as u64;
    assert!(
        peak > CLOCK_BUFFER_FRAMES - 240,
        "the output held at most {peak} of its {CLOCK_BUFFER_FRAMES} frames"
    );
    let timing = bench.observed().timing;
    assert_eq!(timing.anchors, 1);
    assert_eq!(timing.dropped_frames, 0);
    assert_eq!(timing.underruns, 0);
    assert_eq!(
        timing.starved_frames, None,
        "this output fails when it starves"
    );
    let (capture, closed) = finish(peer, bench, &directory);
    assert_capture(&capture, &[&pcm], closed);
}

pub(super) fn track_settings(settings: &mut Settings) -> std::sync::Weak<str> {
    let title: Arc<str> = "tracked title".into();
    let tracked = Arc::downgrade(&title);
    settings.snapshot.sendspin_now_playing =
        Some(earph_core::sendspin_control::SendspinNowPlaying {
            title: Some(title),
            artist: None,
            album: None,
            position_ms: None,
            duration_ms: None,
        });
    tracked
}

#[test]
fn sendspin_settings_outlast_command_bursts_without_filling_the_lifecycle_queue() {
    let Some(directory) = isolate(
        "worker::sendspin_tests::sendspin_settings_outlast_command_bursts_without_filling_the_lifecycle_queue",
    ) else {
        return;
    };
    let mut level = settings("capture");
    level.snapshot.gain_ramp_frames = 0;
    let mut bench = Bench::with_worker(level.clone(), 100, false, Worker::with_event_capacity(8));
    let mut peer = streaming_peer(&bench);
    for _ in 0..2 * COMMANDS {
        wait("the worker has room for another level change", || {
            bench.worker.has_capacity_for(false, 1)
        });
        bench.worker.send(Action::Settings(level.clone())).unwrap();
    }
    wait("the worker takes the command burst", || {
        bench.worker.queued.load(Ordering::Acquire) == 0
    });
    // This late command must never change the open output. Its storage can wait for shutdown.
    level.snapshot.epochs = level.snapshot.epochs.next_session().unwrap();
    level.snapshot.software_gain_db = -20.0;
    let retained = track_settings(&mut level);
    bench.worker.send(Action::Settings(level)).unwrap();
    wait("the worker takes the late command", || {
        bench.worker.queued.load(Ordering::Acquire) == 0
    });
    let marker = &pattern()[..CHUNK_FRAMES * 4];
    let first = peer.server_now_us() + 200_000;
    stream(&mut peer, &bench, first, marker, CHUNK_FRAMES as u64);
    assert!(retained.upgrade().is_some());
    assert_eq!(bench.worker.event_pressure.generation(), 0);
    let (capture, timing) = finish(peer, bench, &directory);
    assert!(retained.upgrade().is_none());
    assert_eq!(timing.dropped_frames, 0);
    assert_eq!(audible_span(&capture), marker);
}

#[test]
fn active_sendspin_controls_retire_their_snapshots_on_the_host() {
    let Some(_directory) = isolate(
        "worker::sendspin_tests::active_sendspin_controls_retire_their_snapshots_on_the_host",
    ) else {
        return;
    };
    drift_fixture::exercise_settings(clocked_settings(20));
}

#[test]
fn a_same_format_stream_restart_refuses_the_previous_graph_preview() {
    let Some(_directory) = isolate(
        "worker::sendspin_tests::a_same_format_stream_restart_refuses_the_previous_graph_preview",
    ) else {
        return;
    };
    let mut settings = clocked_settings(20);
    let output = settings.snapshot.output.as_mut().unwrap();
    output.fidelity = FidelityPolicy::CompatibleConversion;
    output.volume_mode = VolumeMode::Software;
    let pcm = &pattern()[..CHUNK_FRAMES * 4];
    drift_fixture::play(settings, pcm, Scenario::RestartDuringValidation);
}

#[test]
fn a_stale_sendspin_graph_returns_its_command_and_settings_to_the_host() {
    let Some(_directory) = isolate(
        "worker::sendspin_tests::a_stale_sendspin_graph_returns_its_command_and_settings_to_the_host",
    ) else {
        return;
    };
    let mut settings = clocked_settings(20);
    let output = settings.snapshot.output.as_mut().unwrap();
    output.fidelity = FidelityPolicy::CompatibleConversion;
    output.volume_mode = VolumeMode::Software;
    drift_fixture::play(settings, &[], Scenario::StaleGraphCommit);
}

#[test]
fn an_active_sendspin_graph_refuses_a_precision_change_before_writing() {
    let Some(_directory) = isolate(
        "worker::sendspin_tests::an_active_sendspin_graph_refuses_a_precision_change_before_writing",
    ) else {
        return;
    };
    let mut settings = clocked_settings(20);
    let output = settings.snapshot.output.as_mut().unwrap();
    output.fidelity = FidelityPolicy::CompatibleConversion;
    output.volume_mode = VolumeMode::Software;
    for stop_fails in [false, true] {
        FAIL_CLOSE.store(stop_fails, Ordering::Release);
        drift_fixture::play(
            settings.clone(),
            &[],
            Scenario::PrecisionChangeWithActiveGraph { stop_fails },
        );
    }
}

#[test]
fn a_clear_soon_after_an_anchor_counts_only_the_scheduled_frames_as_held() {
    let Some(directory) = isolate(
        "worker::sendspin_tests::a_clear_soon_after_an_anchor_counts_only_the_scheduled_frames_as_held",
    ) else {
        return;
    };
    let [first, ..] = parts();
    let chunk = &first[..CHUNK_FRAMES * 4];
    let closed = drift_fixture::play(clocked_settings(20), chunk, Scenario::ClearAfterAnchor);
    let held = closed
        .clear_held_frames
        .expect("the full clear counted its held frames");
    assert!(
        (1..=CHUNK_FRAMES as u64 + ANCHOR_PAD_FRAMES).contains(&held),
        "the clear counted {held} held frames of {CHUNK_FRAMES} scheduled ones"
    );
    let capture = fs::read(directory.join("capture.pcm")).unwrap();
    assert_capture(&capture, &[chunk], closed);
}

#[test]
fn a_starved_output_that_drops_late_frames_counts_them_and_keeps_its_anchor() {
    let Some(directory) = isolate(
        "worker::sendspin_tests::a_starved_output_that_drops_late_frames_counts_them_and_keeps_its_anchor",
    ) else {
        return;
    };
    STARVATION.store(STARVATION_DROPS, Ordering::Release);
    let [first, second, third, _] = parts();
    let after_stall = [second, third].concat();
    let bench = clocked_bench(20);
    let mut peer = streaming_peer(&bench);
    let start = peer.server_now_us() + 200_000;
    stream(&mut peer, &bench, start, &first, PART_FRAMES);
    assert_eq!(bench.observed().timing.starved_frames, Some(0));
    // The worker stalls for 250 ms. The output holds at most 100 ms, so its clock runs 150 ms or more past its audio.
    STALL_MS.store(250, Ordering::Release);
    // A stall can consume up to 12,000 frames. Send enough audio to measure a full chunk after recovery.
    stream(
        &mut peer,
        &bench,
        start + PART_US,
        &after_stall,
        3 * PART_FRAMES,
    );
    let timing = bench.observed().timing;
    let starved = timing
        .starved_frames
        .expect("this output counts starved frames");
    assert!(
        (6000..=12000).contains(&starved),
        "the output starved for {starved} frames"
    );
    assert!(
        timing.late_chunks >= 1,
        "the first chunk after the stall is late"
    );
    // The output dropped the late frames, so the audio behind them is on time again. The anchor stays.
    assert_eq!(timing.anchors, 1);
    assert_eq!(timing.dropped_frames, 0);
    assert_eq!(timing.underruns, 0);
    assert!(timing.max_abs_error_us >= 100_000);
    let last = timing.last_error_us.expect("a last error");
    // The last chunk is within the late limit again. The catch-up ends between two chunks.
    assert!(last.abs() <= 20_000, "last error {last}");
    let (capture, closed) = finish(peer, bench, &directory);
    // The file keeps every accepted frame, also the ones that this output dropped.
    assert_capture(&capture, &[&first, &after_stall], closed);
}

#[test]
fn a_starved_output_that_plays_late_frames_late_is_counted_and_nothing_anchors_again() {
    let Some(directory) = isolate(
        "worker::sendspin_tests::a_starved_output_that_plays_late_frames_late_is_counted_and_nothing_anchors_again",
    ) else {
        return;
    };
    STARVATION.store(STARVATION_SLIPS, Ordering::Release);
    let [first, second, third, _] = parts();
    let bench = clocked_bench(20);
    let mut peer = streaming_peer(&bench);
    let start = peer.server_now_us() + 200_000;
    stream(&mut peer, &bench, start, &first, PART_FRAMES);
    // The worker stalls for 250 ms. The output holds at most 100 ms, so every later frame plays 150 ms late or more.
    STALL_MS.store(250, Ordering::Release);
    stream(&mut peer, &bench, start + PART_US, &second, 2 * PART_FRAMES);
    stream(
        &mut peer,
        &bench,
        start + 2 * PART_US,
        &third,
        3 * PART_FRAMES,
    );
    let timing = bench.observed().timing;
    // This source was not asked to correct drift. State shows the lateness, and the source acts on none of it.
    assert!(
        timing.late_chunks >= 8,
        "late chunks {}",
        timing.late_chunks
    );
    assert_eq!(timing.anchors, 1, "a late chunk keeps the anchor");
    assert_eq!(timing.dropped_frames, 0);
    assert_eq!(timing.underruns, 0);
    let starved = timing
        .starved_frames
        .expect("this output counts starved frames");
    assert!(
        (6000..=12000).contains(&starved),
        "the output starved for {starved} frames"
    );
    let last = timing.last_error_us.expect("a last error");
    assert!(last >= 100_000, "last error {last}");
    let (capture, closed) = finish(peer, bench, &directory);
    assert_capture(&capture, &[&first, &second, &third], closed);
}

/// An ALSA output takes scheduled audio until its buffer is full, and a full clear leaves all of it to play on.
/// The declared lead time must cover that hold, so a longer buffer gets no source.
#[test]
fn an_alsa_buffer_longer_than_the_declared_lead_refuses_the_start() {
    if isolate(
        "worker::sendspin_tests::an_alsa_buffer_longer_than_the_declared_lead_refuses_the_start",
    )
    .is_none()
    {
        return;
    }
    // This buffer holds 160 ms. The declared lead time covers 150 ms.
    let mut long = settings("capture");
    let output = long.snapshot.output.as_mut().unwrap();
    output.period_frames = 960;
    output.buffer_frames = 7680;
    let mut bench = Bench::start(long);
    assert_eq!(
        bench.reported(),
        (
            SendspinTransportPhase::Closed,
            Some(ErrorCode::CapabilityUnsupported)
        )
    );
    assert_eq!(bench.observed().phase, SendspinTransportPhase::Closed);
    settle(&mut bench);
    assert!(
        bench.worker.events.try_recv().is_err(),
        "a refused start reports once"
    );
    assert_eq!(bench.retire(), Some(DriverError::Cancelled));
}

#[test]
fn a_live_clear_preserves_only_accepted_samples_and_places_the_replacement_at_its_target() {
    let Some(directory) = isolate(
        "worker::sendspin_tests::a_live_clear_preserves_only_accepted_samples_and_places_the_replacement_at_its_target",
    ) else {
        return;
    };
    REPORTED_DELAY_EXTRA.store(1, Ordering::Release);
    let samples = long_pattern(32 * CHUNK_FRAMES);
    let (old, replacement) = samples.split_at(24 * CHUNK_FRAMES * 4);
    let mut connection = drift_fixture::Connection::start(clocked_settings(20), false);
    let (accepted, target) = connection.media().cut_live(old, replacement);
    let timing = connection.finish();
    assert_eq!(
        (timing.anchors, timing.dropped_frames, timing.underruns),
        (2, 0, 0)
    );

    let capture = fs::read(directory.join("capture.pcm")).unwrap();
    let first = accepted.start * 4;
    let end = accepted.end * 4;
    let new_start = target * 4;
    let new_end = new_start + replacement.len();
    assert!(end < new_start);
    assert!(capture[..first].iter().all(|&byte| byte == 0));
    assert!(capture[first..end] == old[..accepted.len() * 4]);
    assert!(capture[end..new_start].iter().all(|&byte| byte == 0));
    assert!(&capture[new_start..new_end] == replacement);
    assert!(capture[new_end..].iter().all(|&byte| byte == 0));
}

/// The longest admitted buffer holds as much audio as the declared lead time.
/// A server owes a head start of the declared minimum buffer, which is 50 ms longer.
#[test]
fn a_full_clear_on_the_longest_admitted_alsa_buffer_loses_no_audio_at_the_smallest_head_start() {
    let Some(directory) = isolate(
        "worker::sendspin_tests::a_full_clear_on_the_longest_admitted_alsa_buffer_loses_no_audio_at_the_smallest_head_start",
    ) else {
        return;
    };
    // ALSA reports the delay. Its 150 ms buffer bounds the audio that plays on after a clear.
    REPORTED_DELAY_EXTRA.store(1, Ordering::Release);
    let [first, second, ..] = parts();
    let mut connection = drift_fixture::Connection::start(clocked_settings(20), false);
    let mut media = connection.media();
    let first_due = media.burst(&first, 400_000);
    media.clear();
    let second_due = media.burst(&second, 200_000);
    let timing = media.observed().timing;
    assert_eq!(timing.anchors, 2);
    assert_eq!(
        timing.dropped_frames, 0,
        "the head start covers the held audio"
    );
    assert_eq!(timing.underruns, 0);
    let held = timing.clear_held_frames.expect("a running output reports");
    assert!(
        (CLOCK_DEPTH_FRAMES + 1..=CLOCK_BUFFER_FRAMES).contains(&held),
        "the clear left {held} frames to play on; the buffer takes {CLOCK_BUFFER_FRAMES}"
    );
    assert_audible_on_time(&[first_due, second_due]);
    let closed = connection.finish();
    let capture = fs::read(directory.join("capture.pcm")).unwrap();
    // The file keeps every accepted frame, so the audio that played on after the clear is there too.
    assert_capture(&capture, &[&first, &second], closed);
}

#[test]
fn an_audio_tail_shorter_than_one_staged_buffer_leaves_with_its_audio() {
    let Some(directory) = isolate(
        "worker::sendspin_tests::an_audio_tail_shorter_than_one_staged_buffer_leaves_with_its_audio",
    ) else {
        return;
    };
    const TAIL_FRAMES: u64 = 37;
    // The output stages whole 64-frame buffers and takes 64-frame periods, as the Mac command does by default.
    STAGED_BUFFER_FRAMES.store(64, Ordering::Release);
    CLOCK_START_MS.store(20, Ordering::Release);
    let mut settings = settings("capture");
    settings.snapshot.gain_ramp_frames = 0;
    let output = settings.snapshot.output.as_mut().unwrap();
    output.period_frames = 64;
    output.buffer_frames = CLOCK_BUFFER_FRAMES as u32;
    let bench = Bench::start(settings);
    let mut peer = streaming_peer(&bench);
    let [first, second, ..] = parts();
    let start = peer.server_now_us() + 400_000;
    stream(&mut peer, &bench, start, &first, PART_FRAMES);
    // Idle and anchor silence came before the audio. Cut the second part so that the audio ends 37 frames into a buffer.
    let accepted = bench.observed().submitted_frames;
    let cut = (accepted + PART_FRAMES + 64 - TAIL_FRAMES) % 64;
    let second = &second[..(PART_FRAMES - cut) as usize * 4];
    stream(
        &mut peer,
        &bench,
        start + PART_US,
        second,
        2 * PART_FRAMES - cut,
    );
    let placed = bench.observed();
    assert_eq!(placed.timing.anchors, 1);
    assert_eq!(placed.submitted_frames % 64, TAIL_FRAMES);
    // The audio runs out. Idle silence follows only when the output holds less than 20 ms.
    // The tail must not wait for it: that silence arrives behind the render point of the output.
    peer.serve_until("idle silence follows the audio", || {
        bench.observed().timing.idle_silence_frames > placed.timing.idle_silence_frames + 1440
    });
    assert_eq!(
        LATE_AUDIBLE_FRAMES.load(Ordering::Acquire),
        0,
        "audible frames reached the output after it had rendered past them"
    );
    let timing = bench.observed().timing;
    assert_eq!(timing.anchors, 1);
    assert_eq!(timing.underruns, 0);
    let (capture, closed) = finish(peer, bench, &directory);
    assert_capture(&capture, &[&first, second], closed);
}

/// Plays `seconds` of live audio into a clocked output that runs `ppm` faster than the server.
/// `correct` asks for drift correction, as a session start does.
/// Returns the sent audio, the capture, and the final timing.
fn drifted(
    directory: &Path,
    ppm: isize,
    seconds: usize,
    correct: bool,
) -> (Vec<u8>, Vec<u8>, SendspinTiming) {
    CLOCK_RATE_PPM.store(ppm, Ordering::Release);
    let sent = long_pattern(seconds * 48_000);
    let timing = drift_fixture::play(clocked_settings(20), &sent, Scenario::Drift { correct });
    let capture = fs::read(directory.join("capture.pcm")).unwrap();
    assert_eq!(timing.correction_requested, correct);
    // This output reports its clock to the frame, so its report step stays far inside the 2 ms limit.
    let step = timing.report_step_frames.expect("a measured report step");
    assert!(step <= 48, "report step {step} frames");
    assert_eq!(timing.correction_refusal, None);
    // The capture accounts for every frame: only counted frames are missing or doubled.
    assert_eq!(
        account(&capture, &sent),
        (
            timing.correction_dropped_frames + timing.dropped_frames,
            timing.correction_repeated_frames
        )
    );
    assert_eq!(without_silence(&capture).1, silence(timing));
    let changed = timing.correction_dropped_frames + timing.correction_repeated_frames;
    assert_eq!(
        timing.correction_preservation,
        if changed > 0 {
            earph_core::session::PreservationState::Modified
        } else {
            earph_core::session::PreservationState::Unverified
        }
    );
    (sent, capture, timing)
}

#[test]
fn a_source_that_was_not_asked_to_correct_reports_the_drift_and_changes_no_frame() {
    let Some(directory) = isolate(
        "worker::sendspin_tests::a_source_that_was_not_asked_to_correct_reports_the_drift_and_changes_no_frame",
    ) else {
        return;
    };
    // 500 ppm slow for 6 s: the output falls 3 ms behind.
    let (sent, capture, timing) = drifted(&directory, -500, 6, false);
    assert_eq!(timing.drift_mode, SendspinDriftMode::Measuring);
    assert_eq!(timing.correction, SendspinTimingCorrection::None);
    assert_eq!(
        (
            timing.correction_dropped_frames,
            timing.correction_repeated_frames,
            timing.resyncs
        ),
        (0, 0, 0)
    );
    // The first 500 ms set the baseline, so the drift shows what came after them.
    let drift = timing.drift_error_us.expect("a drift against the baseline");
    assert!((1_500..=3_500).contains(&drift), "drift {drift} us");
    assert!(timing.drift_baseline_us.is_some());
    // Bit-exact: the capture holds the sent frames and the counted silence, and nothing else.
    assert!(without_silence(&capture).0 == sent);
}

#[test]
fn a_slow_output_drops_single_frames_when_the_start_asked_for_correction() {
    let Some(directory) = isolate(
        "worker::sendspin_tests::a_slow_output_drops_single_frames_when_the_start_asked_for_correction",
    ) else {
        return;
    };
    // 500 ppm slow for 8 s: the output falls 4 ms behind, which is 192 frames.
    let (_, _, timing) = drifted(&directory, -500, 8, true);
    assert_eq!(timing.drift_mode, SendspinDriftMode::Correcting);
    let dropped = timing.correction_dropped_frames;
    // The correction leaves the drift inside its band, so it drops fewer frames than the drift.
    assert!((100..=200).contains(&dropped), "dropped {dropped}");
    assert_eq!(timing.correction_repeated_frames, 0);
    assert_eq!(timing.resyncs, 0);
    // Without correction the last chunks lie 4 ms late. Require correction to cut that error by at least half.
    let last = timing.last_error_us.expect("a last error");
    assert!(last.abs() <= 2_000, "last chunk error {last} us");
    assert!(
        timing.max_abs_drift_error_us <= 2_000,
        "drift {} us",
        timing.max_abs_drift_error_us
    );
}

#[test]
fn a_fast_output_repeats_single_frames_when_the_start_asked_for_correction() {
    let Some(directory) = isolate(
        "worker::sendspin_tests::a_fast_output_repeats_single_frames_when_the_start_asked_for_correction",
    ) else {
        return;
    };
    let (_, _, timing) = drifted(&directory, 500, 8, true);
    let repeated = timing.correction_repeated_frames;
    assert!((100..=200).contains(&repeated), "repeated {repeated}");
    assert_eq!(timing.correction_dropped_frames, 0);
    assert_eq!(timing.resyncs, 0);
    let last = timing.last_error_us.expect("a last error");
    assert!(last.abs() <= 2_000, "last chunk error {last} us");
}

#[test]
fn a_slightly_slow_output_is_corrected_after_its_drift_leaves_the_band() {
    let Some(directory) = isolate(
        "worker::sendspin_tests::a_slightly_slow_output_is_corrected_after_its_drift_leaves_the_band",
    ) else {
        return;
    };
    // 100 ppm slow for 12 s: the output falls 1.2 ms behind, which is 58 frames.
    // The drift needs 4 s or more to leave the band of 0.4 ms plus the report step.
    let (_, _, timing) = drifted(&directory, -100, 12, true);
    let dropped = timing.correction_dropped_frames;
    assert!((5..=58).contains(&dropped), "dropped {dropped}");
    assert_eq!(timing.correction_repeated_frames, 0);
    assert_eq!(timing.resyncs, 0);
}

#[test]
fn an_output_without_drift_plays_every_frame_unchanged_even_when_asked_to_correct() {
    let Some(directory) = isolate(
        "worker::sendspin_tests::an_output_without_drift_plays_every_frame_unchanged_even_when_asked_to_correct",
    ) else {
        return;
    };
    let (sent, capture, timing) = drifted(&directory, 0, 5, true);
    assert_eq!(timing.drift_mode, SendspinDriftMode::Correcting);
    assert_eq!(timing.correction, SendspinTimingCorrection::None);
    assert_eq!(
        (
            timing.correction_dropped_frames,
            timing.correction_repeated_frames
        ),
        (0, 0)
    );
    assert!(timing.drift_error_us.is_some());
    // Bit-exact: the capture holds the sent frames and the counted silence, and nothing else.
    assert!(without_silence(&capture).0 == sent);
}

#[test]
fn a_short_gap_and_a_full_clear_keep_every_correction_counted() {
    let Some(directory) = isolate(
        "worker::sendspin_tests::a_short_gap_and_a_full_clear_keep_every_correction_counted",
    ) else {
        return;
    };
    const GAP_FRAMES: u64 = 2400;
    // 1000 ppm slow: the drift leaves its band within the second after each baseline.
    CLOCK_RATE_PPM.store(-1000, Ordering::Release);
    let sent = long_pattern(8 * 48_000);
    let (first, rest) = sent.split_at(3 * 48_000 * 4);
    let (second, third) = rest.split_at(2 * 48_000 * 4);
    let mut connection = drift_fixture::Connection::start(clocked_settings(20), true);
    let mut media = connection.media();
    let next = media.live(first, media.now() + 300_000);
    let before_gap = media.observed().timing;
    assert!(
        before_gap.correction_dropped_frames >= 30,
        "dropped {} before the gap",
        before_gap.correction_dropped_frames
    );
    // The second part starts 50 ms after the first part ends. The gap becomes silence and the filter runs on.
    media.live(second, next + 50_000);
    let after_gap = media.observed().timing;
    assert!(
        after_gap.correction_dropped_frames >= before_gap.correction_dropped_frames + 40,
        "dropped {} after the gap",
        after_gap.correction_dropped_frames
    );
    assert!(after_gap.inserted_silence_frames >= GAP_FRAMES);
    // A full clear makes the next audio anchor again. That anchor starts a new baseline and keeps the counts.
    media.clear();
    media.live(third, media.now() + 300_000);
    let timing = connection.finish();
    let capture = fs::read(directory.join("capture.pcm")).unwrap();
    assert!(timing.anchors >= 2, "anchors {}", timing.anchors);
    assert_eq!(timing.resyncs, 0);
    assert!(
        timing.correction_dropped_frames >= after_gap.correction_dropped_frames + 10,
        "dropped {} after the clear",
        timing.correction_dropped_frames
    );
    assert_eq!(timing.correction_repeated_frames, 0);
    assert_eq!(
        account(&capture, &sent),
        (timing.correction_dropped_frames + timing.dropped_frames, 0)
    );
    assert_eq!(without_silence(&capture).1, silence(timing));
}

#[test]
fn a_correcting_source_whose_output_slipped_anchors_again_and_drops_the_late_audio() {
    let Some(directory) = isolate(
        "worker::sendspin_tests::a_correcting_source_whose_output_slipped_anchors_again_and_drops_the_late_audio",
    ) else {
        return;
    };
    STARVATION.store(STARVATION_SLIPS, Ordering::Release);
    CORRECT_DRIFT.store(true, Ordering::Release);
    let bench = clocked_bench(20);
    let mut peer = streaming_peer(&bench);
    let sent = long_pattern(4 * 48_000);
    let (first, rest) = sent.split_at(48_000 * 4);
    let start = peer.server_now_us() + 300_000;
    let next = stream_live(&mut peer, start, first);
    // The worker stalls for 250 ms. The output holds at most 100 ms, so every later frame plays 150 ms late or more.
    STALL_MS.store(250, Ordering::Release);
    stream_live(&mut peer, next, rest);
    placed_with_corrections(&mut peer, &bench, 4 * 48_000);
    let timing = bench.observed().timing;
    // 500 ms of such chunks are a new position. No correction of 0.5 % recovers 150 ms in 10 s,
    // so the next chunk anchors again, and that anchor drops the audio that is due.
    assert!(timing.resyncs >= 1, "resyncs {}", timing.resyncs);
    assert_eq!(timing.resync_conditions, timing.resyncs);
    assert!(timing.anchors >= 2, "anchors {}", timing.anchors);
    assert!(
        timing.late_chunks >= 10,
        "late chunks {}",
        timing.late_chunks
    );
    assert!(
        (7_000..=14_000).contains(&timing.dropped_frames),
        "dropped {}",
        timing.dropped_frames
    );
    let last = timing.last_error_us.expect("a last error");
    assert!(last.abs() <= 5_000, "last error {last}");
    let (capture, closed) = finish(peer, bench, &directory);
    assert_eq!(
        account(&capture, &sent),
        (
            closed.dropped_frames + closed.correction_dropped_frames,
            closed.correction_repeated_frames
        )
    );
}

impl Drop for Bench {
    fn drop(&mut self) {
        if std::thread::panicking() {
            eprintln!(
                "peer failure: transport end {:?}",
                self.transport.observation().terminal
            );
            if let Ok(source) = self.observation.value.try_lock() {
                eprintln!(
                    "source phase {:?}, failure stage {:?}, submitted {} frames",
                    source.phase, source.failure_stage, source.submitted_frames
                );
            }
            while let Ok(event) = self.worker.events.try_recv() {
                if let Event::Sendspin(event, _) = event {
                    eprintln!(
                        "worker phase {:?}, error {:?}",
                        event.observation.phase, event.error
                    );
                }
            }
        }
    }
}
