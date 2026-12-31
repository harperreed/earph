// ABOUTME: Runs a real owner with a Sendspin launch configuration against the real test peer.
// ABOUTME: Drives it over IPC and checks the ALSA capture, stop and reuse, denial, takeover, and shutdown.
#[cfg(target_os = "linux")]
#[path = "support/alsa_fixture.rs"]
mod alsa_fixture;
#[cfg(not(target_os = "linux"))]
fn main() {}
#[cfg(target_os = "linux")]
fn main() {
    linux::main()
}
#[cfg(target_os = "linux")]
#[path = "support/sendspin_credential_helper.rs"]
mod helper;
#[cfg(target_os = "linux")]
#[allow(dead_code, reason = "this test uses a subset of the shared peer")]
#[path = "support/sendspin_player_peer.rs"]
mod peer;

/// The synthetic helper serves this document: the fixture identity, paired with the test peer.
#[cfg(target_os = "linux")]
fn document() -> earph_sendspin::credentials::CommittedCredentials {
    use earph_sendspin::pairing::{PairingRecord, RecordCatalog};
    let server = linux::server_public();
    let record = PairingRecord {
        server_public: server,
        psk: peer::RECORD_PSK,
        last_used_order: 1,
    };
    earph_sendspin::credentials::CommittedCredentials::new(
        peer::CLIENT_PRIVATE,
        peer::PAIRING_PSK,
        RecordCatalog::from_committed(5, vec![record], vec![]).unwrap(),
        Some(server),
    )
    .unwrap()
}

#[cfg(target_os = "linux")]
mod linux {
    use super::{helper, peer};
    use earph_engine::{
        EngineOwner, SendspinConfiguration, sendspin_credentials::StoreConfiguration,
    };
    use serde_json::{Value, json};
    use std::{
        cell::Cell,
        fs,
        io::{BufRead, BufReader, Read},
        net::{IpAddr, TcpListener, UdpSocket},
        os::unix::fs::DirBuilderExt,
        path::PathBuf,
        process::{Child, Command, Stdio},
        sync::{
            Arc,
            atomic::{AtomicBool, Ordering},
        },
        thread::JoinHandle,
        time::{Duration, Instant},
    };

    mod dual_handoff {
        include!("support/dual_network_handoff.rs");
    }

    const CHUNK_FRAMES: usize = 1200;
    const PREAMBLE_FRAMES: usize = 4800;
    const PATTERN_FRAMES: usize = 43200;
    const DEADLINE: Duration = Duration::from_secs(15);
    /// Half of the runtime's retirement fallback, so a fallback exit fails the test.
    const EXIT_DEADLINE: Duration = Duration::from_secs(5);
    /// The scheduler waits until a chunk is at most 5 ms early, then fills that lead with silence.
    const ANCHOR_PAD_FRAMES: u64 = 240;

    pub fn server_public() -> [u8; 32] {
        earph_sendspin::noise::static_public_key(&peer::SERVER_PRIVATE).unwrap()
    }
    pub fn main() {
        let arguments: Vec<String> = std::env::args().skip(1).collect();
        match arguments.first().map(String::as_str) {
            Some("credential-helper") => helper::run(),
            Some("owner") => owner(&arguments[1..]),
            Some("handoff-media") => dual_handoff::media(&arguments[1..]),
            Some("dual-handoff") => dual_handoff::run(&arguments[1..]),
            // A name runs the cases that contain it. No argument runs every case.
            filter => {
                let cases: [(&str, fn()); 22] = [
                    (
                        "authenticated_track_display_follows_the_server_clock",
                        authenticated_track_display_follows_the_server_clock,
                    ),
                    (
                        "late_filter_renegotiates_its_approved_precision",
                        late_filter_renegotiates_its_approved_precision,
                    ),
                    (
                        "negotiated_precision_preserves_each_native_sample",
                        negotiated_precision_preserves_each_native_sample,
                    ),
                    (
                        "upstream_commands_reach_the_server_and_leave_the_local_queue_alone",
                        upstream_commands_reach_the_server_and_leave_the_local_queue_alone,
                    ),
                    (
                        "an_upstream_pause_keeps_the_session_and_a_play_starts_the_stream_again",
                        an_upstream_pause_keeps_the_session_and_a_play_starts_the_stream_again,
                    ),
                    (
                        "rejects_filter_latency_beyond_the_server_buffer_without_stopping",
                        rejects_filter_latency_beyond_the_server_buffer_without_stopping,
                    ),
                    (
                        "saving_a_profile_accounts_for_the_live_stream_reservation",
                        saving_a_profile_accounts_for_the_live_stream_reservation,
                    ),
                    (
                        "switches_named_latency_profiles_on_the_same_live_output",
                        switches_named_latency_profiles_on_the_same_live_output,
                    ),
                    (
                        "applies_a_same_rate_fir_to_scheduled_audio",
                        applies_a_same_rate_fir_to_scheduled_audio,
                    ),
                    (
                        "validates_a_same_rate_fir_without_changing_the_stream",
                        validates_a_same_rate_fir_without_changing_the_stream,
                    ),
                    (
                        "plays_the_stream_and_reports_unqualified_timing",
                        plays_the_stream_and_reports_unqualified_timing,
                    ),
                    (
                        "stop_retires_the_connection_and_a_second_start_plays",
                        stop_retires_the_connection_and_a_second_start_plays,
                    ),
                    (
                        "pause_stops_the_stream_and_leaves_the_owner_reusable",
                        pause_stops_the_stream_and_leaves_the_owner_reusable,
                    ),
                    (
                        "manual_retry_joins_the_same_server_after_an_unavailable_output",
                        manual_retry_joins_the_same_server_after_an_unavailable_output,
                    ),
                    (
                        "a_wrong_server_key_is_denied_without_audio",
                        a_wrong_server_key_is_denied_without_audio,
                    ),
                    (
                        "shutdown_during_a_stream_exits_cleanly",
                        shutdown_during_a_stream_exits_cleanly,
                    ),
                    (
                        "a_local_start_takes_the_output_and_the_retired_stream_stays_silent",
                        a_local_start_takes_the_output_and_the_retired_stream_stays_silent,
                    ),
                    (
                        "a_sendspin_start_takes_the_output_from_local_playback",
                        a_sendspin_start_takes_the_output_from_local_playback,
                    ),
                    (
                        "a_takeover_during_a_reconnect_ends_the_retries",
                        a_takeover_during_a_reconnect_ends_the_retries,
                    ),
                    (
                        "a_stop_or_a_shutdown_during_a_handover_ends_cleanly",
                        a_stop_or_a_shutdown_during_a_handover_ends_cleanly,
                    ),
                    (
                        "server_volume_and_mute_attenuate_behind_the_earph_controls",
                        server_volume_and_mute_attenuate_behind_the_earph_controls,
                    ),
                    (
                        "a_reconnect_plays_its_first_frame_at_the_server_volume_of_the_session",
                        a_reconnect_plays_its_first_frame_at_the_server_volume_of_the_session,
                    ),
                ];
                let mut ran = 0;
                for (name, case) in cases {
                    if filter.is_none_or(|filter| name.contains(filter)) {
                        println!("case {name}");
                        case();
                        ran += 1;
                    }
                }
                println!("Sendspin owner process checks: {ran} passed");
            }
        }
    }
    /// Child role: hosts one real owner. Every connection input comes from these arguments.
    fn owner(arguments: &[String]) {
        let [runtime, url, pin, key, store] = arguments else {
            panic!("owner role needs runtime, url, pin, key, and store");
        };
        let key: Vec<u8> = (0..key.len())
            .step_by(2)
            .map(|index| u8::from_str_radix(&key[index..index + 2], 16).unwrap())
            .collect();
        let owner = EngineOwner::bind(runtime.as_ref())
            .unwrap()
            .with_sendspin(SendspinConfiguration {
                server_url: url.clone(),
                pinned_address: pin.parse().unwrap(),
                server_public_key: key.try_into().unwrap(),
                credentials: StoreConfiguration {
                    helper: std::env::current_exe().unwrap(),
                    native: earph_credentials::NativeConfig::SecretService {
                        address: format!("fixture:owner:{store}"),
                    },
                    lock_path: PathBuf::from(store).join("owner.lock"),
                    operation_timeout: Duration::from_secs(2),
                },
            })
            .unwrap();
        println!("{}", json!({"status":"owner"}));
        owner.serve().unwrap();
    }
    /// The transport refuses loopback pins, so the peer listens on a private interface.
    fn interface() -> IpAddr {
        let socket = UdpSocket::bind("0.0.0.0:0").unwrap();
        socket.connect("192.0.2.1:9").unwrap();
        let address = socket.local_addr().unwrap().ip();
        assert!(matches!(address, IpAddr::V4(ip) if ip.is_private()));
        address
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
    const LOCAL_FRAMES: usize = 96000;
    /// The local file's frames: both channels carry the same value, far from zero.
    fn local_pattern() -> Vec<u8> {
        (0..LOCAL_FRAMES)
            .flat_map(|frame| {
                let value = (1000 + frame % 20000) as u16;
                [value.to_le_bytes(), value.to_le_bytes()].concat()
            })
            .collect()
    }
    /// The chunks of a stream that a takeover retires. No frame equals a `pattern` frame.
    fn retired_pattern(frames: u16) -> Vec<u8> {
        (0..frames)
            .flat_map(|frame| {
                let left = (frame + 1).to_le_bytes();
                let right = (!frame - 1).to_le_bytes();
                [left[0], left[1], right[0], right[1]]
            })
            .collect()
    }
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum Frame {
        Silence,
        Stream,
        Retired,
        Local,
    }
    /// Names the source of each captured frame. The three patterns differ in their channel sum.
    fn classify(capture: &[u8]) -> Vec<Frame> {
        assert!(capture.len().is_multiple_of(4), "{} bytes", capture.len());
        capture
            .chunks(4)
            .map(|frame| {
                let left = u16::from_le_bytes([frame[0], frame[1]]);
                let right = u16::from_le_bytes([frame[2], frame[3]]);
                match left.wrapping_add(right) {
                    0 if left == 0 => Frame::Silence,
                    0 => Frame::Stream,
                    u16::MAX => Frame::Retired,
                    _ if left == right && (1000..21000).contains(&left) => Frame::Local,
                    _ => panic!("captured a frame of no source: {left} {right}"),
                }
            })
            .collect()
    }
    /// Returns the captured bytes of one source, in order.
    fn frames_of(capture: &[u8], kinds: &[Frame], wanted: Frame) -> Vec<u8> {
        capture
            .chunks(4)
            .zip(kinds)
            .filter(|(_, kind)| **kind == wanted)
            .flat_map(|(frame, _)| frame.to_vec())
            .collect()
    }

    /// Holds the capture as a FIFO. It keeps every byte that any source wrote, in order,
    /// where the file device would keep only the bytes since the last open.
    /// A closed gate fills the pipe and then blocks the playback worker in its write.
    struct Gate {
        fifo: fs::File,
        open: Arc<AtomicBool>,
        finished: Arc<AtomicBool>,
        drain: Option<JoinHandle<Vec<u8>>>,
    }
    impl Gate {
        fn new(path: &std::path::Path, open: bool) -> Self {
            use std::os::unix::fs::OpenOptionsExt;
            rustix::fs::mkfifoat(
                rustix::fs::CWD,
                path,
                rustix::fs::Mode::RUSR | rustix::fs::Mode::WUSR,
            )
            .unwrap();
            // This end stays open, so a writer never blocks in its open and never sees a closed pipe.
            let fifo = fs::OpenOptions::new()
                .read(true)
                .write(true)
                .custom_flags(i32::try_from(rustix::fs::OFlags::NONBLOCK.bits()).unwrap())
                .open(path)
                .unwrap();
            let mut reader = fifo.try_clone().unwrap();
            let open = Arc::new(AtomicBool::new(open));
            let finished = Arc::new(AtomicBool::new(false));
            let (opened, stopping) = (open.clone(), finished.clone());
            let drain = std::thread::spawn(move || {
                let mut captured = Vec::new();
                let mut buffer = [0; 8192];
                loop {
                    let stopping = stopping.load(Ordering::Acquire);
                    if opened.load(Ordering::Acquire) {
                        match reader.read(&mut buffer) {
                            Ok(count) if count > 0 => {
                                captured.extend_from_slice(&buffer[..count]);
                                continue;
                            }
                            Ok(_) => {}
                            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {}
                            Err(error) => panic!("capture FIFO read failed: {error}"),
                        }
                    }
                    if stopping {
                        return captured;
                    }
                    std::thread::sleep(Duration::from_millis(1));
                }
            });
            Self {
                fifo,
                open,
                finished,
                drain: Some(drain),
            }
        }
        fn held_bytes(&self) -> u64 {
            rustix::io::ioctl_fionread(&self.fifo).unwrap()
        }
        fn open(&self) {
            self.open.store(true, Ordering::Release);
        }
        /// Returns everything that reached the output. Call it after the owner exits.
        fn finish(mut self) -> Vec<u8> {
            self.open();
            self.finished.store(true, Ordering::Release);
            self.drain.take().unwrap().join().unwrap()
        }
    }
    impl Drop for Gate {
        fn drop(&mut self) {
            self.finished.store(true, Ordering::Release);
            if let Some(drain) = self.drain.take() {
                let _ = drain.join();
            }
        }
    }

    /// One owner process, its private ALSA capture device, and the listener its server uses.
    struct Bench {
        directory: PathBuf,
        listener: TcpListener,
        owner: Child,
        exited: bool,
        next: Cell<u64>,
        gate: Option<Gate>,
    }
    impl Bench {
        fn launch(server_key: [u8; 32]) -> Self {
            Self::launch_with(server_key, None)
        }
        /// Launches an owner whose capture is a FIFO, and queues the local file.
        fn gated(open: bool) -> Self {
            let bench = Self::launch_with(server_public(), Some(open));
            bench.queue_wave(&local_pattern());
            bench
        }
        fn queue_wave(&self, samples: &[u8]) -> PathBuf {
            let mut wave = Vec::new();
            wave.extend(b"RIFF");
            wave.extend((36 + samples.len() as u32).to_le_bytes());
            wave.extend(b"WAVEfmt ");
            wave.extend(16_u32.to_le_bytes());
            wave.extend(1_u16.to_le_bytes());
            wave.extend(2_u16.to_le_bytes());
            wave.extend(48000_u32.to_le_bytes());
            wave.extend(192000_u32.to_le_bytes());
            wave.extend(4_u16.to_le_bytes());
            wave.extend(16_u16.to_le_bytes());
            wave.extend(b"data");
            wave.extend((samples.len() as u32).to_le_bytes());
            wave.extend_from_slice(samples);
            let path = self.directory.join("local.wav");
            fs::write(&path, wave).unwrap();
            self.apply(json!({"method":"queue.append","path":path}));
            path
        }
        fn launch_with(server_key: [u8; 32], gate: Option<bool>) -> Self {
            Self::spawn(server_key, gate, interface(), None)
        }
        fn spawn(
            server_key: [u8; 32],
            gate: Option<bool>,
            ip: IpAddr,
            resident: Option<&std::path::Path>,
        ) -> Self {
            // The Engine needs a short absolute runtime path below a private directory.
            let directory = earph_test::socket_path();
            let private = |path: &PathBuf| fs::DirBuilder::new().mode(0o700).create(path).unwrap();
            private(&directory);
            private(&directory.join("store"));
            let endpoint = crate::alsa_fixture::endpoint(&directory, "earph_capture");
            fs::write(
                directory.join("alsa.conf"),
                format!(
                    "pcm.null {{ type null }}\npcm.{endpoint} {{ type file slave.pcm null file \"{}\" format raw }}\n",
                    directory.join("capture.pcm").display()
                ),
            )
            .unwrap();
            let gate = gate.map(|open| Gate::new(&directory.join("capture.pcm"), open));
            let listener = TcpListener::bind((ip, 0)).unwrap();
            let address = listener.local_addr().unwrap();
            let server = format!("ws://{address}/sendspin");
            let helper = std::env::current_exe().unwrap();
            let mut command = if let Some(executable) = resident {
                use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
                let mut command = Command::new(executable);
                command
                    .arg("owner")
                    .arg("--runtime")
                    .arg(directory.join("rt"))
                    .args([
                        "--renderer-listen",
                        &format!("{ip}:0"),
                        "--sendspin-server",
                        &server,
                    ])
                    .args([
                        "--server-key",
                        &URL_SAFE_NO_PAD.encode(server_key),
                        "--credential-helper",
                    ])
                    .arg(&helper)
                    .arg("--credential-store")
                    .arg(format!(
                        "fixture:owner:{}",
                        directory.join("store").display()
                    ))
                    .arg("--credential-lock")
                    .arg(directory.join("store/owner.lock"));
                command
            } else {
                let mut command = Command::new(&helper);
                command
                    .arg("owner")
                    .arg(directory.join("rt"))
                    .arg(server)
                    .arg(ip.to_string())
                    .arg(server_key.map(|byte| format!("{byte:02x}")).concat())
                    .arg(directory.join("store"));
                command
            };
            let mut owner = command
                .env("ALSA_CONFIG_PATH", directory.join("alsa.conf"))
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(fs::File::create(directory.join("owner.log")).unwrap())
                .spawn()
                .unwrap();
            let mut line = String::new();
            BufReader::new(owner.stdout.take().unwrap())
                .read_line(&mut line)
                .unwrap();
            let announcement: Value = serde_json::from_str(&line).unwrap_or_else(|error| {
                panic!(
                    "owner did not announce: {error}: {}",
                    fs::read_to_string(directory.join("owner.log")).unwrap()
                )
            });
            if resident.is_some() {
                assert_eq!(announcement["status"], "owner");
                assert_eq!(announcement["renderer"]["discovery"], false);
            } else {
                assert_eq!(announcement, json!({"status":"owner"}));
            }
            let bench = Self {
                directory,
                listener,
                owner,
                exited: false,
                next: Cell::new(0),
                gate,
            };
            println!("Sendspin owner artifacts: {}", bench.directory.display());
            bench.select_output();
            bench
        }
        /// Sends one real IPC envelope. The owner may not accept connections yet, so this retries.
        fn send(&self, document: &Value) -> Value {
            let bytes = serde_json::to_vec(document).unwrap();
            let deadline = Instant::now() + DEADLINE;
            loop {
                match earph_engine::request(&self.directory.join("rt"), &bytes) {
                    Ok(reply) => return serde_json::from_slice(&reply).unwrap(),
                    Err(error) => assert!(Instant::now() < deadline, "IPC failed: {error}"),
                }
                std::thread::sleep(Duration::from_millis(5));
            }
        }
        fn query(&self, method: &str) -> Value {
            self.query_with(json!({"method":method}))
        }
        fn query_with(&self, payload: Value) -> Value {
            let next = self.next.replace(self.next.get() + 1);
            let reply = self.send(&json!({
                "schema_version":1,"request_id":format!("query-{next}"),"zone_id":"main",
                "owner_id":null,"session_id":null,"expected_revision":null,"payload":payload
            }));
            assert_eq!(reply["receipt"]["status"], "applied", "{reply}");
            reply["receipt"]["result"]["value"].clone()
        }
        fn settled_command(&self, peer: &mut peer::PlayerPeer, id: &str, payload: &Value) -> Value {
            let receipt = self.terminal_receipt(peer, id, payload);
            assert_eq!(receipt["status"], "applied", "{receipt}");
            receipt
        }
        fn terminal_receipt(
            &self,
            peer: &mut peer::PlayerPeer,
            id: &str,
            payload: &Value,
        ) -> Value {
            let before = self.state();
            let request = json!({"schema_version":1,"request_id":id,"zone_id":"main",
                "owner_id":before["owner_id"],"session_id":before["session_id"],
                "expected_revision":before["revision"],"payload":payload});
            let first = self.send(&request);
            assert_eq!(first["receipt"]["status"], "accepted", "{first}");
            let mut receipt = Value::Null;
            peer.serve_until(id, || {
                receipt = self.send(&request)["receipt"].take();
                receipt["status"] != "accepted"
            });
            receipt
        }
        fn state(&self) -> Value {
            self.query("state.get")
        }
        fn phase(&self) -> Value {
            self.query("sources.sendspin.get")["phase"].clone()
        }
        /// Sends one mutation against fresh state. A background revision can race it, so it retries.
        fn command(&self, payload: Value, session: Option<&str>) -> Value {
            let deadline = Instant::now() + DEADLINE;
            loop {
                let state = self.state();
                let next = self.next.replace(self.next.get() + 1);
                let request = json!({
                    "schema_version":1,"request_id":format!("command-{next}"),"zone_id":"main",
                    "owner_id":state["owner_id"],
                    "session_id":session.map_or_else(|| state["session_id"].clone(), Value::from),
                    "expected_revision":state["revision"],"payload":payload
                });
                let reply = self.send(&request);
                if payload == json!({"method":"mute.set","muted":false})
                    && reply["error"]["code"] == "DEVICE_UNAVAILABLE"
                    && reply["error"]["message"]
                        == "control result is uncertain; reconcile through fresh state"
                {
                    let current = self.state();
                    assert_eq!(current["owner_id"], state["owner_id"], "{reply}");
                    assert_eq!(current["session_id"], state["session_id"], "{reply}");
                    assert_eq!(current["output"], state["output"], "{reply}");
                    assert_eq!(state["muted"], true, "{reply}");
                    assert_eq!(current["muted"], false, "{reply}");
                    // The original envelope retrieves the committed receipt from this owner.
                    let replay = self.send(&request);
                    let receipt = &replay["receipt"];
                    assert_eq!(receipt["request_id"], request["request_id"], "{replay}");
                    assert_eq!(receipt["status"], "applied", "{replay}");
                    return receipt.clone();
                }
                let receipt = reply
                    .get("receipt")
                    .unwrap_or_else(|| panic!("no receipt for {}: {reply}", payload["method"]));
                if receipt["error"]["code"] != "STALE_REVISION" {
                    return receipt.clone();
                }
                assert!(Instant::now() < deadline, "revision never settled: {reply}");
            }
        }
        fn apply(&self, payload: Value) {
            let receipt = self.command(payload, None);
            assert_eq!(receipt["status"], "applied", "{receipt}");
        }
        fn select_output(&self) {
            self.apply(json!({"method":"output.select","output":{
                "backend":"alsa","route":"system","endpoint":crate::alsa_fixture::endpoint(&self.directory, "earph_capture"),"device_id":"capture",
                "profile_id":"profile","period_frames":480,"buffer_frames":1920,
                "volume_mode":"software","fidelity":"compatible_conversion"}}));
            self.apply(
                json!({"method":"output.consent","device_id":"capture","profile_id":"profile"}),
            );
            self.apply(json!({"method":"volume.set","millidecibels":0,"ramp_frames":0}));
        }
        fn start(&self, session: &str) -> Value {
            self.command(
                json!({"method":"sources.sendspin.start","device_id":"capture"}),
                Some(session),
            )
        }
        fn wait(&self, what: &str, done: impl Fn(&Self) -> bool) {
            let deadline = Instant::now() + DEADLINE;
            while !done(self) {
                assert!(
                    Instant::now() < deadline,
                    "deadline: {what}: {} {}",
                    self.state(),
                    self.query("sources.sendspin.get")
                );
                std::thread::sleep(Duration::from_millis(5));
            }
        }
        /// Serves the peer's clock replies until the owner reports the wanted fact.
        fn serve(&self, peer: &mut peer::PlayerPeer, what: &str, done: impl Fn(&Self) -> bool) {
            let mut checked = Instant::now();
            peer.serve_until(what, || {
                // An IPC round trip per poll would starve the peer's clock replies.
                if checked.elapsed() < Duration::from_millis(20) {
                    return false;
                }
                checked = Instant::now();
                done(self)
            });
        }
        fn start_local(&self, session: &str, takeover: bool) -> Value {
            self.command(
                json!({"method":"sessions.start","source":"local_file","device_id":"capture",
                    "takeover":takeover,"seekable":true}),
                Some(session),
            )
        }
        fn takeover(&self, session: &str) -> Value {
            self.command(
                json!({"method":"sources.sendspin.start","device_id":"capture","takeover":true}),
                Some(session),
            )
        }
        /// Unmutes the prepared local session, so its file plays.
        fn play_local(&self) {
            self.wait("the local file is prepared", |bench| {
                bench.state()["transport"] == "buffering"
            });
            self.apply(json!({"method":"mute.set","muted":false}));
        }
        /// Drops every connection that waits in the listener and reports whether one waited.
        fn drain_listener(&self) -> bool {
            self.listener.set_nonblocking(true).unwrap();
            let mut waited = false;
            while self.listener.accept().is_ok() {
                waited = true;
            }
            self.listener.set_nonblocking(false).unwrap();
            waited
        }
        /// Fails when the owner connects to its server again within 1.5 seconds.
        /// The first retry of a lost connection would come after 250 ms.
        fn assert_no_reconnect(&self) {
            self.drain_listener();
            std::thread::sleep(Duration::from_millis(1500));
            assert!(!self.drain_listener(), "the retired source connected again");
            assert_eq!(self.phase(), "disconnected");
        }
        /// Shuts the owner down and returns every byte that reached the output.
        fn capture(mut self) -> Vec<u8> {
            self.shutdown();
            self.gate.take().unwrap().finish()
        }
        /// As `connect`, for a session that declares the controller role beside the player role.
        fn connect_controlled(&self, session: &str) -> peer::PlayerPeer {
            let start =
                json!({"method":"sources.sendspin.start","device_id":"capture","controller":true});
            assert_eq!(self.command(start, Some(session))["status"], "accepted");
            let peer = self.attach();
            assert_eq!(
                *peer.declared_roles(),
                json!(["player@v1", "controller@v1", "metadata@v1", "artwork@v1"])
            );
            peer
        }
        /// Sends one upstream command to the server of the current session and returns the receipt.
        fn upstream(&self, command: Value) -> Value {
            let mut payload = json!({"method":"sources.sendspin.command"});
            let fields = payload.as_object_mut().unwrap();
            fields.extend(command.as_object().unwrap().clone());
            self.command(payload, None)
        }
        /// What the owner shows of the server's offer.
        fn offered(&self) -> Value {
            self.state()["sendspin_playback"]["upstream"].take()
        }
        /// Starts a session, connects the peer, and unmutes once the source is prepared.
        fn connect(&self, session: &str) -> peer::PlayerPeer {
            assert_eq!(self.start(session)["status"], "accepted");
            self.attach()
        }
        /// Connects the peer to an accepted session, and unmutes once the source is prepared.
        fn attach(&self) -> peer::PlayerPeer {
            self.attach_with_mute(true)
        }
        fn attach_with_mute(&self, expect_startup_mute: bool) -> peer::PlayerPeer {
            let unmute = json!({"method":"mute.set","muted":false});
            // No peer has accepted yet, so the source cannot be prepared.
            let early = self.command(unmute.clone(), None);
            assert_eq!(early["status"], "rejected", "{early}");
            assert_eq!(early["error"]["code"], "SAFETY_POLICY_BLOCKED");
            // The peer's accept blocks, so a missing connection must fail here first.
            let mut pending = [rustix::event::PollFd::new(
                &self.listener,
                rustix::event::PollFlags::IN,
            )];
            let timeout = rustix::event::Timespec::try_from(DEADLINE).unwrap();
            assert_eq!(
                rustix::event::poll(&mut pending, Some(&timeout)).unwrap(),
                1,
                "the owner never connected to its server: {}",
                self.query("sources.sendspin.get")
            );
            let mut peer = peer::PlayerPeer::accept(&self.listener);
            peer.activate_player();
            self.serve(&mut peer, "the source awaits its first stream", |bench| {
                bench.phase() == "awaiting_stream"
            });
            assert_eq!(self.state()["transport"], "buffering");
            assert_eq!(self.state()["muted"], expect_startup_mute);
            if expect_startup_mute {
                self.apply(unmute);
            }
            peer
        }
        /// Sends a zero preamble and the pattern as 25 ms chunks, 200 ms ahead of the server clock.
        /// Returns the sent frame count and the anchor silence that the scheduler placed before it.
        fn stream(&self, peer: &mut peer::PlayerPeer) -> (u64, u64) {
            peer.start_stream();
            self.stream_audio(peer, None)
        }
        fn stream_audio(
            &self,
            peer: &mut peer::PlayerPeer,
            mut during_audio: Option<&mut dyn FnMut(&mut peer::PlayerPeer)>,
        ) -> (u64, u64) {
            let sent = [vec![0; PREAMBLE_FRAMES * 4], pattern()].concat();
            let first = peer.server_now_us() + 200_000;
            for (index, chunk) in sent.chunks(CHUNK_FRAMES * 4).enumerate() {
                peer.send_chunk(first + index as i64 * 25_000, chunk);
                if index == 14
                    && let Some(run) = during_audio.take()
                {
                    self.serve(
                        peer,
                        "the native output accepts nonzero pattern frames",
                        |bench| {
                            let seen = bench.state()["sendspin_playback"].take();
                            let timing = &seen["timing"];
                            seen["submitted_frames"].as_u64().unwrap()
                                > PREAMBLE_FRAMES as u64
                                    + timing["inserted_silence_frames"].as_u64().unwrap()
                                    + timing["idle_silence_frames"].as_u64().unwrap()
                        },
                    );
                    run(peer);
                }
                // The transport ends a connection that holds more than 32 undrained events.
                let paced = Instant::now() + Duration::from_millis(5);
                peer.serve_until("chunk pacing", || Instant::now() >= paced);
            }
            let frames = (sent.len() / 4) as u64;
            let count = |playback: &Value, key: &str| playback[key].as_u64().unwrap();
            // The output accepts every sent frame that was not dropped, plus the inserted and the idle silence.
            self.serve(peer, "the output accepts every scheduled frame", |bench| {
                let playback = bench.state()["sendspin_playback"].take();
                let timing = &playback["timing"];
                playback["submitted_frames"].is_u64()
                    && count(&playback, "submitted_frames") + count(timing, "dropped_frames")
                        == frames
                            + count(timing, "inserted_silence_frames")
                            + count(timing, "idle_silence_frames")
            });
            let playback = self.state()["sendspin_playback"].take();
            let timing = &playback["timing"];
            // An early stream loses nothing, so the output accepted exactly the silence and the sent frames.
            assert_eq!(timing["dropped_frames"], 0, "{playback}");
            let pad = count(timing, "inserted_silence_frames");
            assert!(pad <= ANCHOR_PAD_FRAMES, "anchor pad {pad}");
            // The output ran on idle silence while the stream waited for its anchor.
            let idle = count(timing, "idle_silence_frames");
            assert!(idle > 0, "{playback}");
            assert_eq!(
                playback["submitted_frames"],
                frames + pad + idle,
                "{playback}"
            );
            assert_eq!(timing["qualification"], "unqualified");
            assert_eq!(timing["correction"], "none");
            assert_eq!(timing["anchored"], true);
            assert!(timing["start_error_us"].is_i64(), "{playback}");
            (frames, pad)
        }
        /// Ends the session with `sessions.stop` or `sessions.pause` and waits for retirement.
        fn end(&self, method: &str) {
            self.apply(json!({"method":method}));
            self.wait("the connection retires", |bench| {
                bench.phase() == "disconnected"
            });
            let state = self.state();
            assert_eq!(state["transport"], "idle");
            assert_eq!(state["session_id"], Value::Null);
            assert_eq!(state["source"], Value::Null);
            assert_eq!(state["muted"], true);
        }
        /// Nothing else writes this output, so the capture holds silence and the sent bytes.
        /// Idle silence, the anchor pad, and the preamble precede the pattern. Idle silence may follow it.
        /// The owner has exited, so the playback worker has closed and flushed the file.
        /// The comparison is exact, so a dropped, repeated, moved, or split pattern frame fails it.
        fn assert_capture_is_exact(&self, pad: u64) {
            assert!(self.exited, "read the capture only after the owner exits");
            let capture = fs::read(self.directory.join("capture.pcm")).unwrap();
            let pattern = pattern();
            // The first and the last pattern byte are nonzero.
            let first = capture.iter().position(|byte| *byte != 0).unwrap();
            let last = capture.iter().rposition(|byte| *byte != 0).unwrap();
            assert!(
                first.is_multiple_of(4) && first >= (pad as usize + PREAMBLE_FRAMES) * 4,
                "{first} bytes of silence precede the pattern"
            );
            assert!(
                capture[first..=last] == pattern,
                "captured {} bytes of pattern; sent {}",
                last + 1 - first,
                pattern.len()
            );
        }
        /// Shuts the owner down and waits for its exit.
        /// A clean retirement ends far sooner than the runtime's ten second fallback.
        fn shutdown(&mut self) {
            let receipt = self.command(json!({"method":"owner.shutdown"}), None);
            assert_eq!(receipt["status"], "applied", "{receipt}");
            let asked = Instant::now();
            let status = loop {
                if let Some(status) = self.owner.try_wait().unwrap() {
                    break status;
                }
                assert!(
                    asked.elapsed() < EXIT_DEADLINE,
                    "the owner did not exit promptly: {}",
                    fs::read_to_string(self.directory.join("owner.log")).unwrap()
                );
                std::thread::sleep(Duration::from_millis(5));
            };
            assert!(status.success(), "{status:?}");
            self.exited = true;
        }
    }
    impl Drop for Bench {
        fn drop(&mut self) {
            // An unexpected disconnect can leave the owner alive with the reason for the failure.
            if std::thread::panicking() {
                use std::io::Write;
                let request = br#"{"schema_version":1,"request_id":"failure-state","zone_id":"main","owner_id":null,"session_id":null,"expected_revision":null,"payload":{"method":"state.get"}}"#;
                let reply = earph_engine::request(&self.directory.join("rt"), request)
                    .ok()
                    .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok());
                let state = reply
                    .as_ref()
                    .and_then(|doc| doc.pointer("/receipt/result/value"));
                let mut stderr = std::io::stderr().lock();
                if let Some(state) = state {
                    let playback = &state["sendspin_playback"];
                    let _ = writeln!(
                        stderr,
                        "Sendspin owner at failure: {}",
                        json!({
                            "transport": state["transport"], "error": state["error"],
                            "phase": playback["phase"], "last_end": playback["last_end"],
                            "last_end_code": playback["last_end_code"]
                        })
                    );
                } else {
                    let _ = writeln!(stderr, "Sendspin owner state unavailable at failure");
                }
            }
            // The owner is this bench's own child. A failed test keeps its artifacts.
            let _ = self.owner.kill();
            let _ = self.owner.wait();
            if !std::thread::panicking() {
                let _ = fs::remove_dir_all(&self.directory);
            }
        }
    }

    fn one_tap_fir(bench: &Bench, method: &str, coefficient: f64) -> Value {
        let path = bench.directory.join("attenuation.wav");
        // Stereo, one 64-bit float tap per channel.
        let mut fir = b"RIFF4\0\0\0WAVEfmt \x10\0\0\0\x03\0\x02\0".to_vec();
        fir.extend(48000_u32.to_le_bytes());
        fir.extend(768000_u32.to_le_bytes());
        fir.extend([16, 0, 64, 0]);
        fir.extend(b"data\x10\0\0\0");
        fir.extend(coefficient.to_le_bytes());
        fir.extend(coefficient.to_le_bytes());
        fs::write(&path, fir).unwrap();
        let asset =
            earph_engine::assets::import_via_owner(&bench.directory.join("rt"), &path).unwrap();
        let port = json!({"domain":"pcm","sample_rate_hz":48000,"channels":"stereo",
            "precision":"float64","max_quantum_frames":480});
        json!({"method":method,"graph":{
            "schema_version":1,"nodes":[
                {"id":"in","kind":{"kind":"input"},"format":port},
                {"id":"fir","kind":{"kind":"convolution","asset":asset},"format":port},
                {"id":"out","kind":{"kind":"output"},"format":port}],
            "edges":[{"from":"in","to":"fir","from_port":0,"to_port":0},
                {"from":"fir","to":"out","from_port":0,"to_port":0}],"output":"out"},
            "processing":{"kind":"float64","quantization":"round_ties_away_saturate_no_dither"}})
    }

    fn profile(id: &str, source: &str, mode: &str, frames: Option<u64>, graph: &Value) -> Value {
        json!({"method":"profiles.create","id":id,"draft":{
                "name":id,"source_policy":source,"fidelity":"compatible_conversion",
                "output":{"backend":"alsa","route":"system","device_id":"capture","manual_setup":null},
                "volume":{"mode":"software","software_cap_millidecibels":0,"hardware_cap_millidecibels":null},
                "latency":{"mode":mode,"max_resident_bytes":268435456,"max_preparation_bytes":268435456,"max_latency_frames":frames},
                "corrections":[]},"graph":graph})
    }

    fn saving_a_profile_accounts_for_the_live_stream_reservation() {
        let bench = Bench::gated(true);
        let mut peer = bench.connect("profile-save-budget");
        peer.start_stream();
        bench.serve(&mut peer, "the stream reports its open output", |b| {
            b.state()["sendspin_playback"]["received_format"]["format"].is_object()
        });
        let port = json!({"domain":"pcm","sample_rate_hz":48000,"channels":"stereo",
            "precision":"float64","max_quantum_frames":480});
        // 120 MiB of delay fits alongside the catalog reserve and save scratch. The live source
        // additionally reserves its transport payload, decoded PCM, timeline, native output and period.
        let frames = 120 * 1024 * 1024 / 16;
        let graph = json!({"graph":{"schema_version":1,"nodes":[
                {"id":"in","kind":{"kind":"input"},"format":port},
                {"id":"delay","kind":{"kind":"delay","delay_frames":frames},"format":port},
                {"id":"out","kind":{"kind":"output"},"format":port}],
            "edges":[{"from":"in","to":"delay","from_port":0,"to_port":0},
                {"from":"delay","to":"out","from_port":0,"to_port":0}],"output":"out"},
            "processing":{"kind":"float64","quantization":"round_ties_away_saturate_no_dither"}});
        let save = profile(
            "offline-delay",
            "local_file",
            "quality_focused",
            None,
            &graph,
        );
        let refused = bench.terminal_receipt(&mut peer, "save-while-streaming", &save);
        assert_eq!(refused["status"], "failed", "{refused}");
        assert_eq!(
            refused["error"]["code"], "RESOURCE_BUDGET_EXCEEDED",
            "{refused}"
        );
        assert_eq!(bench.state()["muted"], false);
        bench.end("sessions.stop");
        drop(peer);
        let state = bench.state();
        let request = json!({"schema_version":1,"request_id":"save-after-stop","zone_id":"main",
            "owner_id":state["owner_id"],"session_id":null,"expected_revision":state["revision"],"payload":save});
        let receipt = bench.send(&request);
        assert_eq!(receipt["receipt"]["status"], "accepted", "{receipt}");
        bench.wait("the same authoring operation fits after release", |b| {
            let receipt = b.send(&request);
            if receipt["receipt"]["status"] == "accepted" {
                return false;
            }
            assert_eq!(receipt["receipt"]["status"], "applied", "{receipt}");
            true
        });
        let stored = bench.query_with(json!({"method":"profiles.get","id":"offline-delay"}));
        assert_eq!(
            stored["graph"]["graph"]["nodes"][1]["kind"]["delay_frames"],
            frames
        );
        drop(bench.capture());
    }

    fn switches_named_latency_profiles_on_the_same_live_output() {
        let bench = Bench::gated(true);
        let graph = one_tap_fir(&bench, "graph.prepare", 0.5);
        let correction = json!({"graph":graph["graph"],"processing":graph["processing"]});
        let mut peer = bench.connect("profile-source");
        peer.start_stream();
        bench.serve(&mut peer, "the stream declares its format", |b| {
            b.state()["sendspin_playback"]["received_format"]["format"].is_object()
        });
        let initial = bench.state();
        let prepare = |id: &str, saved: &Value| {
            json!({"method":"profiles.prepare","id":id,
            "expected_profile_revision":1,"profile_sha256":saved["result"]["value"]["profile_sha256"]})
        };
        let local = bench.settled_command(
            &mut peer,
            "save-local",
            &profile("local", "local_file", "balanced", Some(512), &correction),
        );
        let refused = bench.command(prepare("local", &local), None);
        assert_eq!(refused["status"], "rejected", "{refused}");
        assert_eq!(refused["error"]["code"], "FIDELITY_POLICY_CONFLICT");

        let mut direct = correction.clone();
        direct["graph"]["nodes"].as_array_mut().unwrap().remove(1);
        direct["graph"]["edges"] = json!([{"from":"in","from_port":0,"to":"out","to_port":0}]);

        let mut expected = Vec::new();
        let mut source_frames = 0_u64;
        for (id, mode, limit, actual_delay, gain_divisor, input) in [
            ("quality", "quality_focused", 1024, 256_u64, 2, 2000_i16),
            ("tight", "low_latency", 255, 256, 2, 3000),
            ("low", "low_latency", 256, 256, 2, 4000),
            ("direct", "low_latency", 0, 0, 1, 5000),
        ] {
            let graph = if id == "direct" { &direct } else { &correction };
            let before = bench.state();
            let saved = bench.terminal_receipt(
                &mut peer,
                &format!("save-{id}"),
                &profile(id, "sendspin", mode, Some(limit), graph),
            );
            if id == "tight" {
                assert_eq!(saved["status"], "failed", "{saved}");
                assert_eq!(
                    saved["error"]["code"], "RESOURCE_BUDGET_EXCEEDED",
                    "{saved}"
                );
                let state = bench.state();
                assert_eq!(state["configured_profile"], before["configured_profile"]);
                assert_eq!(state["graph_epoch"], before["graph_epoch"]);
                assert_eq!(state["muted"], false);
            } else {
                assert_eq!(saved["status"], "applied", "{saved}");
                let prepared = bench.settled_command(
                    &mut peer,
                    &format!("prepare-{id}"),
                    &prepare(id, &saved),
                );
                let prepared = &prepared["result"]["value"];
                let preview = &prepared["preview"];
                assert_eq!(preview["profile_application"]["source"], "sendspin");
                assert_eq!(preview["profile_application"]["latency"]["mode"], mode);
                assert_eq!(preview["latency_frames"], actual_delay);
                bench.settled_command(&mut peer,&format!("apply-{id}"),&json!({"method":"profiles.apply",
                    "id":id,"expected_profile_revision":1,"profile_sha256":saved["result"]["value"]["profile_sha256"],
                    "token":prepared["token"],"graph_hash":preview["graph_hash"]}));
                let state = bench.state();
                assert_eq!(state["session_id"], initial["session_id"]);
                assert_eq!(
                    state["output"]["period_frames"],
                    initial["output"]["period_frames"]
                );
                assert_eq!(
                    state["output"]["buffer_frames"],
                    initial["output"]["buffer_frames"]
                );
                assert_eq!(state["configured_profile"]["id"], id);
                assert_eq!(state["muted"], true);
                assert_eq!(state["output_consented"], false);
                let refused = bench.command(json!({"method":"mute.set","muted":false}), None);
                assert_eq!(refused["status"], "rejected", "{refused}");
                bench.apply(
                    json!({"method":"output.consent","device_id":"capture","profile_id":id}),
                );
                bench.apply(json!({"method":"mute.set","muted":false}));
            }
            if id == "quality" {
                let mut wider = profile("wider", "sendspin", mode, Some(limit), &correction);
                wider["draft"]["output"]["exact_pcm_target"] = json!({
                    "sample_rate_hz":48000,"channels":"stereo","representation":"signed24"
                });
                wider["graph"]["processing"]["output_representation"] = json!("signed24");
                let saved = bench.settled_command(&mut peer, "save-wider", &wider);
                let refused =
                    bench.terminal_receipt(&mut peer, "prepare-wider", &prepare("wider", &saved));
                assert_eq!(refused["status"], "failed", "{refused}");
                assert_eq!(refused["error"]["code"], "FORMAT_UNSUPPORTED", "{refused}");
                let state = bench.state();
                assert_eq!(state["configured_profile"]["id"], id);
                assert_eq!(state["muted"], false);
            }
            let marker = [input.to_le_bytes(), (-input).to_le_bytes()]
                .concat()
                .repeat(CHUNK_FRAMES);
            let delay_ms = actual_delay.div_ceil(48);
            peer.serve_until_player_state(
                "the current profile declares its minimum buffer",
                |state| state["min_buffer_ms"] == 200 + delay_ms,
            );
            let min_buffer_ms = peer.last_player_state["min_buffer_ms"].as_i64().unwrap();
            peer.send_chunk(peer.server_now_us() + min_buffer_ms * 1_000, &marker);
            source_frames += CHUNK_FRAMES as u64;
            bench.serve(&mut peer, "the current profile sends its marker", |b| {
                let stream = b.state()["sendspin_playback"].take();
                stream["submitted_frames"].as_u64().unwrap()
                    - stream["timing"]["inserted_silence_frames"]
                        .as_u64()
                        .unwrap()
                    - stream["timing"]["idle_silence_frames"].as_u64().unwrap()
                    == source_frames
            });
            let idle = |b: &Bench| {
                b.state()["sendspin_playback"]["timing"]["idle_silence_frames"]
                    .as_u64()
                    .unwrap()
            };
            let previous = idle(&bench);
            bench.serve(
                &mut peer,
                "the current filter emits its final samples",
                |b| idle(b) >= previous + actual_delay,
            );
            assert_eq!(
                peer.last_player_state["required_lead_time_ms"],
                150 + delay_ms
            );
            assert_eq!(peer.last_player_state["min_buffer_ms"], 200 + delay_ms);
            assert_eq!(peer.last_player_state["output_delay_ms"], 0);
            let scaled = input / gain_divisor;
            expected.extend(
                [scaled.to_le_bytes(), (-scaled).to_le_bytes()]
                    .concat()
                    .repeat(CHUNK_FRAMES),
            );
        }
        bench.end("sessions.stop");
        drop(peer);
        let capture = bench.capture();
        let (frames, remainder) = capture.as_chunks::<4>();
        assert!(remainder.is_empty());
        let program: Vec<_> = frames
            .iter()
            .filter(|frame| **frame != [0; 4])
            .flatten()
            .copied()
            .collect();
        assert_eq!(program.len(), expected.len());
        assert!(
            program == expected,
            "captured samples differ from the selected graph"
        );
    }

    fn rejects_filter_latency_beyond_the_server_buffer_without_stopping() {
        let bench = Bench::gated(true);
        let mut payload = one_tap_fir(&bench, "graph.prepare", 0.5);
        let mut peer = bench.connect("buffer-budget");
        peer.start_stream();
        bench.serve(&mut peer, "the owner receives the stream format", |bench| {
            bench.state()["sendspin_playback"]["received_format"]["format"].is_object()
        });
        // 4,800 ms plus the base 200 ms fits the server state. One extra frame does not.
        payload["graph"]["nodes"][1]["kind"] = json!({"kind":"delay","delay_frames":230400});
        payload["method"] = json!("graph.validate");
        bench.settled_command(&mut peer, "maximum-lead", &payload);
        payload["method"] = json!("graph.prepare");
        payload["graph"]["nodes"][1]["kind"]["delay_frames"] = json!(230401);
        let receipt = bench.terminal_receipt(&mut peer, "beyond-maximum-lead", &payload);
        assert_eq!(receipt["status"], "failed", "{receipt}");
        assert_eq!(
            receipt["error"]["code"], "RESOURCE_BUDGET_EXCEEDED",
            "{receipt}"
        );
        assert!(
            receipt["error"]["message"]
                .as_str()
                .unwrap()
                .contains("Sendspin")
        );
        let marker = [1000_i16.to_le_bytes(), 1000_i16.to_le_bytes()]
            .concat()
            .repeat(CHUNK_FRAMES);
        peer.send_chunk(peer.server_now_us() + 200_000, &marker);
        bench.serve(
            &mut peer,
            "audio plays following the refused graph",
            |bench| {
                let playback = bench.state()["sendspin_playback"].take();
                playback["submitted_frames"].as_u64().unwrap()
                    - playback["timing"]["idle_silence_frames"].as_u64().unwrap()
                    - playback["timing"]["inserted_silence_frames"]
                        .as_u64()
                        .unwrap()
                    == CHUNK_FRAMES as u64
            },
        );
        bench.end("sessions.stop");
        let capture = bench.capture();
        assert!(capture.windows(marker.len()).any(|window| window == marker));
    }

    fn applies_a_same_rate_fir_to_scheduled_audio() {
        let bench = Bench::gated(true);
        let payload = one_tap_fir(&bench, "graph.prepare", 0.5);
        let mut peer = bench.connect("live-fir");
        peer.start_stream();
        bench.serve(&mut peer, "the owner receives the stream format", |bench| {
            bench.state()["sendspin_playback"]["received_format"]["format"].is_object()
        });
        // The existing client must already have delivered real program audio at unity.
        let marker = [1000_i16.to_le_bytes(), 1000_i16.to_le_bytes()].concat();
        let intro = marker.repeat(CHUNK_FRAMES);
        peer.send_chunk(peer.server_now_us() + 200_000, &intro);
        let scheduled_frames = |bench: &Bench| {
            let stream = bench.state()["sendspin_playback"].take();
            let timing = &stream["timing"];
            stream["submitted_frames"].as_u64().unwrap()
                - timing["idle_silence_frames"].as_u64().unwrap()
                - timing["inserted_silence_frames"].as_u64().unwrap()
        };
        bench.serve(
            &mut peer,
            "the unfiltered introduction reaches the output",
            |b| scheduled_frames(b) == CHUNK_FRAMES as u64,
        );
        let stale = bench.settled_command(&mut peer, "prepare-before-restart", &payload);
        let stale = &stale["result"]["value"];
        peer.start_stream();
        peer.send_chunk(peer.server_now_us() + 200_000, &[0; 4]);
        bench.serve(
            &mut peer,
            "a frame from the same-format replacement plays",
            |b| scheduled_frames(b) == CHUNK_FRAMES as u64 + 1,
        );
        let refuse = bench.command(
            json!({"method":"graph.commit","token":stale["token"],
            "graph_hash":stale["preview"]["graph_hash"]}),
            None,
        );
        assert_ne!(refuse["status"], "accepted", "{refuse}");
        assert_eq!(refuse["error"]["code"], "STALE_SESSION", "{refuse}");
        assert_eq!(bench.state()["muted"], false);
        let prepared = bench.settled_command(&mut peer, "prepare-attenuation", &payload);
        let prepared = &prepared["result"]["value"];
        let hash = &prepared["preview"]["graph_hash"];
        bench.settled_command(
            &mut peer,
            "apply-attenuation",
            &json!({"method":"graph.commit",
            "token":prepared["token"],"graph_hash":hash}),
        );
        assert_eq!(bench.query("graph.inspect")["active"]["graph_hash"], *hash);
        assert_eq!(bench.state()["muted"], true);
        bench.apply(json!({"method":"mute.set","muted":false}));
        let first = peer.server_now_us() + 300_000;
        // Every input is even, so the exact half gain lies away from a quantizer tie.
        let pattern: Vec<_> = (0..PATTERN_FRAMES)
            .flat_map(|index| {
                let sample = 2 * (1 + (index % 15000) as i16);
                [sample.to_le_bytes(), (-sample).to_le_bytes()].concat()
            })
            .collect();
        let sent = [vec![0; PREAMBLE_FRAMES * 4], pattern.clone()].concat();
        // Keep the filtered stream contiguous across alternating 12.5 and 37.5 ms packets.
        let mut offset = 0;
        for frames in [CHUNK_FRAMES / 2, CHUNK_FRAMES * 3 / 2].into_iter().cycle() {
            if offset == sent.len() / 4 {
                break;
            }
            let end = (offset + frames).min(sent.len() / 4);
            let timestamp = first + offset as i64 * 1_000_000 / 48_000;
            peer.send_chunk(timestamp, &sent[offset * 4..end * 4]);
            offset = end;
            let paced = Instant::now() + Duration::from_millis(5);
            peer.serve_until("clock replies", || Instant::now() >= paced);
        }
        bench.serve(&mut peer, "the output submits the FIR tail", |b| {
            scheduled_frames(b) == CHUNK_FRAMES as u64 + 1 + sent.len() as u64 / 4
        });
        // No zero suffix arrives from the server. Native idle periods must release the final FIR samples.
        let idle = |b: &Bench| {
            b.state()["sendspin_playback"]["timing"]["idle_silence_frames"]
                .as_u64()
                .unwrap()
        };
        assert_eq!(peer.last_player_state["required_lead_time_ms"], 156);
        assert_eq!(peer.last_player_state["min_buffer_ms"], 206);
        assert_eq!(peer.last_player_state["output_delay_ms"], 0);
        let before_idle = idle(&bench);
        bench.serve(
            &mut peer,
            "the native client renders the remaining filter delay",
            |b| idle(b) >= before_idle + 256,
        );
        // The server cancels this future chunk. Its samples must never enter the next stream.
        peer.send_chunk(peer.server_now_us() + 500_000, &intro);
        peer.end_stream();
        bench.serve(&mut peer, "stream end suspends this client", |b| {
            b.state()["transport"] == "buffering"
        });
        peer.start_stream();
        peer.send_chunk(peer.server_now_us() + 200_000, &vec![0; CHUNK_FRAMES * 4]);
        bench.serve(
            &mut peer,
            "the replacement stream renders only silence",
            |b| scheduled_frames(b) == (CHUNK_FRAMES * 2) as u64 + 1 + sent.len() as u64 / 4,
        );
        drop(peer);
        bench.wait("loss of the worker mutes its filtered session", |b| {
            b.phase() == "reconnecting"
        });
        let mut peer = peer::PlayerPeer::accept(&bench.listener);
        peer.activate_player();
        peer.start_stream();
        bench.serve(
            &mut peer,
            "the reconnected worker receives the stream",
            |b| b.phase() == "streaming",
        );
        assert_eq!(bench.state()["muted"], true);
        assert!(bench.query("graph.inspect")["active"].is_null());
        assert_eq!(
            bench.command(json!({"method":"mute.set","muted":false}), None)["error"]["code"],
            "SAFETY_POLICY_BLOCKED"
        );
        peer.send_chunk(peer.server_now_us() + 200_000, &intro);
        bench.serve(&mut peer, "the unfiltered replacement stays silent", |b| {
            scheduled_frames(b) >= CHUNK_FRAMES as u64
        });
        bench.end("sessions.stop");
        drop(peer);
        let restarted = bench.start("filtered-again");
        assert_eq!(restarted["status"], "accepted", "{restarted}");
        let mut peer = peer::PlayerPeer::accept(&bench.listener);
        assert_eq!(
            *peer.player_formats(),
            json!([
                {"codec":"pcm","sample_rate":48000,"channels":2,"bit_depth":16}
            ]),
            "a selected filter must only offer its input format"
        );
        peer.activate_player();
        peer.start_stream();
        bench.serve(&mut peer, "the next session discovers its format", |b| {
            b.phase() == "streaming"
        });
        assert_eq!(
            bench.command(json!({"method":"mute.set","muted":false}), None)["error"]["code"],
            "SAFETY_POLICY_BLOCKED"
        );
        let prepared = bench.settled_command(&mut peer, "prepare-restored-filter", &payload);
        let prepared = &prepared["result"]["value"];
        bench.settled_command(
            &mut peer,
            "install-restored-filter",
            &json!({"method":"graph.commit",
            "token":prepared["token"],"graph_hash":prepared["preview"]["graph_hash"]}),
        );
        bench.apply(json!({"method":"mute.set","muted":false}));
        peer.send_chunk(peer.server_now_us() + 200_000, &intro);
        bench.serve(&mut peer, "the restored filter receives the marker", |b| {
            scheduled_frames(b) == CHUNK_FRAMES as u64
        });
        let before_idle = idle(&bench);
        bench.serve(&mut peer, "the restored filter finishes the marker", |b| {
            idle(b) >= before_idle + 256
        });
        let inverted = one_tap_fir(&bench, "graph.prepare", -0.999999);
        let prepared = bench.settled_command(&mut peer, "prepare-inversion", &inverted);
        let prepared = &prepared["result"]["value"];
        bench.settled_command(
            &mut peer,
            "apply-inversion",
            &json!({"method":"graph.commit",
            "token":prepared["token"],"graph_hash":prepared["preview"]["graph_hash"]}),
        );
        bench.apply(json!({"method":"mute.set","muted":false}));
        let minimum = [i16::MIN.to_le_bytes(), 0_i16.to_le_bytes()]
            .concat()
            .repeat(CHUNK_FRAMES);
        peer.send_chunk(peer.server_now_us() + 200_000, &minimum);
        bench.serve(
            &mut peer,
            "the quantizer receives the full-scale marker",
            |b| scheduled_frames(b) == (2 * CHUNK_FRAMES) as u64,
        );
        let before_idle = idle(&bench);
        bench.serve(
            &mut peer,
            "all saturated samples reach the native client",
            |b| idle(b) >= before_idle + 256,
        );
        let metrics = bench.query("metrics.get");
        assert_eq!(
            metrics["report"]["saturation_count"]["value"], CHUNK_FRAMES as u64,
            "{metrics}"
        );
        let path = bench.query("signal_path.get");
        assert_eq!(
            path["report"]["observed"]["protective_alteration"], "saturated",
            "{path}"
        );
        bench.end("sessions.stop");
        drop(peer);
        let capture = bench.capture();
        let expected: Vec<_> = pattern
            .as_chunks::<2>()
            .0
            .iter()
            .flat_map(|sample| (i16::from_le_bytes(*sample) / 2).to_le_bytes())
            .collect();
        fn after_marker<'a>(capture: &'a [u8], marker: &[u8]) -> &'a [u8] {
            let (frames, remainder) = capture.as_chunks::<4>();
            assert!(remainder.is_empty());
            let first = frames
                .iter()
                .position(|frame| *frame != [0; 4])
                .expect("captured audio");
            capture[first * 4..]
                .strip_prefix(marker)
                .expect("complete marker at its expected gain")
        }
        let after = after_marker(&capture, &intro);
        let after = after_marker(after, &expected);
        let filtered_intro = [500_i16.to_le_bytes(), 500_i16.to_le_bytes()]
            .concat()
            .repeat(CHUNK_FRAMES);
        let after = after_marker(after, &filtered_intro);
        let saturated = [i16::MAX.to_le_bytes(), 0_i16.to_le_bytes()]
            .concat()
            .repeat(CHUNK_FRAMES);
        assert!(
            after_marker(after, &saturated)
                .iter()
                .all(|byte| *byte == 0)
        );
    }

    fn validates_a_same_rate_fir_without_changing_the_stream() {
        let mut bench = Bench::launch(server_public());
        let payload = one_tap_fir(&bench, "graph.validate", 0.5);
        let mut peer = bench.connect("live-fir-preview");
        assert_eq!(bench.command(payload.clone(), None)["status"], "rejected");
        peer.start_stream();
        bench.serve(&mut peer, "the owner observes the received PCM", |bench| {
            bench.state()["sendspin_playback"]["received_format"]["format"].is_object()
        });
        let mut validate_during_audio = |peer: &mut peer::PlayerPeer| {
            let before = bench.state();
            let terminal = bench.settled_command(peer, "live-fir-validation", &payload);
            let preview = &terminal["result"]["value"];
            assert_eq!(preview["timing_kind"], "same_rate");
            assert_eq!(preview["latency_frames"], 256);
            let source = &before["sendspin_playback"]["received_format"]["format"];
            assert_eq!(&preview["source_format"], source);
            assert_eq!(&preview["native_output_format"], source);
            let backend = &preview["backend"];
            assert_eq!(backend["backend"], "alsa");
            assert_eq!(backend["measurement_boundary"], "alsa_client_negotiation");
            assert!(backend["device_format"].is_null());
            assert!(backend["audio_storage_bytes"].as_u64().unwrap() > 0);
            assert_eq!(
                preview["resources"]["backend_audio_bytes"],
                backend["audio_storage_bytes"]
            );
            let transport = earph_network::sendspin::DriverLimits::default().total_payload_bytes;
            assert!(
                preview["resources"]["aggregate_peak_bytes"]
                    .as_u64()
                    .unwrap()
                    > transport as u64
            );
            let after = bench.state();
            for field in [
                "session_id",
                "revision",
                "epochs",
                "graph_epoch",
                "muted",
                "software_gain_db",
                "output_consented",
                "transport",
            ] {
                assert_eq!(after[field], before[field], "{field}");
            }
            let inspect = bench.query("graph.inspect");
            for field in ["configured", "prepared", "active"] {
                assert!(inspect[field].is_null(), "{field}: {inspect}");
            }
            assert_eq!(inspect["service"]["resident_bytes"], 0);
        };
        let (_, pad) = bench.stream_audio(&mut peer, Some(&mut validate_during_audio));
        bench.end("sessions.stop");
        drop(peer);
        bench.shutdown();
        bench.assert_capture_is_exact(pad);
    }
    fn late_filter_renegotiates_its_approved_precision() {
        for (depth, other) in [(16, 24), (24, 16)] {
            let bench = Bench::gated(true);
            let mut peer = bench.connect("precision-filter");
            assert_eq!(peer.player_formats().as_array().unwrap().len(), 2);
            peer.start_stream_at_depth(depth);
            let representation = format!("signed{depth}");
            bench.serve(&mut peer, "first stream uses the chosen precision", |b| {
                b.state()["sendspin_playback"]["received_format"]["format"]["representation"]
                    == representation
            });
            let mut graph = one_tap_fir(&bench, "graph.prepare", 0.5);
            graph["processing"]["output_representation"] = json!(representation);
            let apply_filter = |peer: &mut peer::PlayerPeer, prepare_id: &str, apply_id: &str| {
                let receipt = bench.settled_command(peer, prepare_id, &graph);
                let ready = &receipt["result"]["value"];
                bench.settled_command(
                    peer,
                    apply_id,
                    &json!({"method":"graph.commit",
                    "token":ready["token"],"graph_hash":ready["preview"]["graph_hash"]}),
                );
            };
            apply_filter(&mut peer, "prepare-first", "apply-first");
            bench.apply(json!({"method":"mute.set","muted":false}));
            peer.start_stream_at_depth(other);
            bench.wait("the owner rejoins using the selected filter", |b| {
                b.phase() == "reconnecting"
            });
            drop(peer);
            let mut peer = peer::PlayerPeer::accept(&bench.listener);
            assert_eq!(
                *peer.player_formats(),
                json!([
                    {"codec":"pcm","sample_rate":48000,"channels":2,"bit_depth":depth}
                ])
            );
            peer.activate_player();
            bench.serve(
                &mut peer,
                "the owner opens its pinned format before the stream",
                |b| {
                    let playback = &b.state()["sendspin_playback"];
                    playback["received_format"]["format"].is_null()
                        && playback["output_format"]["format"]["representation"] == representation
                },
            );
            peer.start_stream_at_depth(depth);
            bench.serve(
                &mut peer,
                "the narrowed stream uses its declared precision",
                |b| {
                    b.state()["sendspin_playback"]["received_format"]["format"]["representation"]
                        == representation
                },
            );
            assert_eq!(
                bench.state()["sendspin_playback"]["last_end"],
                "filter_format_changed"
            );
            assert_eq!(bench.state()["muted"], true);
            assert_eq!(
                bench.command(json!({"method":"mute.set","muted":false}), None)["error"]["code"],
                "SAFETY_POLICY_BLOCKED"
            );
            apply_filter(&mut peer, "prepare-again", "apply-again");
            bench.apply(json!({"method":"mute.set","muted":false}));
            let width = usize::from(depth / 8);
            let marker = [2000_i32, -2000]
                .map(|sample| sample.to_le_bytes()[..width].to_vec())
                .concat()
                .repeat(CHUNK_FRAMES);
            peer.send_chunk(peer.server_now_us() + 200_000, &marker);
            bench.serve(
                &mut peer,
                "the restored filter submits its marker and tail",
                |b| {
                    let playback = &b.state()["sendspin_playback"];
                    let timing = &playback["timing"];
                    playback["submitted_frames"].as_u64().unwrap()
                        >= CHUNK_FRAMES as u64
                            + timing["inserted_silence_frames"].as_u64().unwrap()
                            + timing["idle_silence_frames"].as_u64().unwrap()
                },
            );
            let idle = || {
                bench.state()["sendspin_playback"]["timing"]["idle_silence_frames"]
                    .as_u64()
                    .unwrap()
            };
            let before = idle();
            bench.serve(&mut peer, "the restored filter renders its latency", |_| {
                idle() >= before + 256
            });
            bench.end("sessions.stop");
            let captured = bench.capture();
            let expected = [1000_i32, -1000]
                .map(|sample| sample.to_le_bytes()[..width].to_vec())
                .concat()
                .repeat(CHUNK_FRAMES);
            assert!(
                captured
                    .windows(expected.len())
                    .any(|span| span == expected)
            );
        }
    }

    fn negotiated_precision_preserves_each_native_sample() {
        let bench = Bench::gated(true);
        let mut peer = bench.connect("wire-depth");
        let mut sent = Vec::new();
        let mut submitted = 0;
        for (depth, pcm) in [
            (16, vec![0x11, 0x23, 0x22, 0xf4]),
            (24, vec![0x01, 0x23, 0x45, 0xff, 0xdc, 0xba]),
            (16, vec![0x43, 0x32, 0x87, 0xcd]),
        ] {
            peer.start_stream_at_depth(depth);
            let samples = pcm.repeat(CHUNK_FRAMES);
            peer.send_chunk(peer.server_now_us() + 200_000, &samples);
            sent.push(samples);
            submitted += CHUNK_FRAMES as u64;
            let representation = format!("signed{depth}");
            bench.serve(
                &mut peer,
                "the owner submits the negotiated precision",
                |bench| {
                    let state = bench.state();
                    let playback = &state["sendspin_playback"];
                    let timing = &playback["timing"];
                    state["session_id"] == "wire-depth"
                        && playback["received_format"]["format"]["representation"] == representation
                        && playback["output_format"]["format"]["representation"] == representation
                        && playback["submitted_frames"].as_u64().unwrap()
                            == submitted
                                + timing["inserted_silence_frames"].as_u64().unwrap()
                                + timing["idle_silence_frames"].as_u64().unwrap()
                },
            );
            peer.end_stream();
            bench.serve(&mut peer, "the owner retires this stream", |bench| {
                bench.state()["sendspin_playback"]["received_format"]["format"].is_null()
            });
        }
        drop(peer);
        let capture = bench.capture();
        let mut remaining = capture.as_slice();
        for samples in sent {
            let at = remaining
                .windows(samples.len())
                .position(|w| w == samples)
                .expect("native capture must contain the complete exact PCM span in stream order");
            remaining = &remaining[at + samples.len()..];
        }
    }
    fn plays_the_stream_and_reports_unqualified_timing() {
        let mut bench = Bench::launch(server_public());
        let capabilities = bench.query("capabilities.get");
        assert!(
            capabilities["sources"]
                .as_array()
                .unwrap()
                .contains(&json!("sendspin"))
        );
        let joined = bench.command(
            json!({"method":"sources.sendspin.start","device_id":"capture","listener_keep_muted":false}),
            Some("player-1"),
        );
        assert_eq!(joined["status"], "accepted", "{joined}");
        let mut peer = bench.attach_with_mute(false);
        let (_, pad) = bench.stream(&mut peer);
        let state = bench.state();
        assert_eq!(state["source"], "sendspin");
        assert_eq!(state["session_id"], "player-1");
        assert_eq!(state["transport"], "playing");
        assert_eq!(state["seekable"], false);
        assert_eq!(state["audible_position_frames"], Value::Null);
        assert_eq!(state["sendspin_playback"]["phase"], "streaming");
        let meter = &state["sendspin_playback"]["meter"];
        assert_eq!(meter["bands_dbfs"].as_array().map(Vec::len), Some(40));
        assert_eq!(meter["rms_dbfs"].as_array().map(Vec::len), Some(2));
        assert_eq!(meter["peak_dbfs"].as_array().map(Vec::len), Some(2));
        let resume = bench.command(json!({"method":"sessions.resume"}), None);
        assert_eq!(
            resume["error"]["code"], "CAPABILITY_UNSUPPORTED",
            "{resume}"
        );
        peer.end_stream();
        bench.serve(&mut peer, "the stream end returns to buffering", |bench| {
            bench.state()["transport"] == "buffering"
        });
        assert!(bench.state()["sendspin_playback"].get("meter").is_none());
        // A closed server would start a reconnect, and a new output open truncates the capture.
        bench.end("sessions.stop");
        assert_eq!(bench.state()["error"], Value::Null);
        drop(peer);
        bench.shutdown();
        bench.assert_capture_is_exact(pad);
    }
    fn stop_retires_the_connection_and_a_second_start_plays() {
        let mut bench = Bench::launch(server_public());
        let mut peer = bench.connect("player-1");
        bench.stream(&mut peer);
        bench.end("sessions.stop");
        // The owner said why it left, and then ended the connection.
        assert_eq!(
            peer.serve_to_close("the stopped connection ends"),
            Some(json!({"reason":"user_request"}))
        );
        // The file device truncates on open, so this capture belongs to the second session only.
        let mut peer = bench.connect("player-2");
        assert_eq!(
            bench.query("sources.sendspin.get")["connection_generation"],
            2
        );
        let (_, pad) = bench.stream(&mut peer);
        bench.end("sessions.stop");
        drop(peer);
        bench.shutdown();
        bench.assert_capture_is_exact(pad);
    }
    fn pause_stops_the_stream_and_leaves_the_owner_reusable() {
        let mut bench = Bench::launch(server_public());
        let mut peer = bench.connect("player-1");
        let (frames, pad) = bench.stream(&mut peer);
        bench.end("sessions.pause");
        // The closed source keeps its cumulative facts.
        let playback = bench.state()["sendspin_playback"].take();
        assert_eq!(playback["phase"], "closed");
        let idle = playback["timing"]["idle_silence_frames"].as_u64().unwrap();
        assert_eq!(
            playback["submitted_frames"],
            frames + pad + idle,
            "{playback}"
        );
        assert_eq!(playback["timing"]["qualification"], "unqualified");
        assert_eq!(
            peer.serve_to_close("the paused connection ends"),
            Some(json!({"reason":"user_request"}))
        );
        let mut peer = bench.connect("player-2");
        let (_, pad) = bench.stream(&mut peer);
        bench.shutdown();
        // A player that shuts down says so. The goodbye did not hold the exit past its deadline.
        assert_eq!(
            peer.serve_to_close("the connection ends with the owner"),
            Some(json!({"reason":"shutdown"}))
        );
        bench.assert_capture_is_exact(pad);
    }
    fn manual_retry_joins_the_same_server_after_an_unavailable_output() {
        let mut bench = Bench::launch(server_public());
        let mut missing = bench.state()["output"].clone();
        missing["endpoint"] = json!("unplugged-dac");
        missing["device_id"] = json!("unplugged");
        bench.apply(json!({"method":"output.select","output":missing}));
        bench.apply(
            json!({"method":"output.consent","device_id":"unplugged","profile_id":"profile"}),
        );
        let first = bench.command(
            json!({"method":"sources.sendspin.start","device_id":"unplugged"}),
            Some("first-attempt"),
        );
        assert_eq!(first["status"], "accepted", "{first}");
        bench.wait("the unavailable output retires", |b| {
            b.phase() == "disconnected"
        });
        let failed = bench.state();
        assert_eq!(failed["error"], "DEVICE_UNAVAILABLE", "{failed}");
        assert_eq!(
            failed["sendspin_playback"]["failure_stage"],
            "output_prepare"
        );
        assert_eq!(failed["sendspin_retry_ready"], true);
        bench.assert_no_reconnect();
        bench.select_output();
        let changed = bench.state();
        assert!(changed["sendspin_playback"].is_null());
        assert_eq!(changed["sendspin_retry_ready"], true);
        assert_eq!(changed["output_consented"], true);
        let mut peer = bench.connect("second-attempt");
        bench.stream(&mut peer);
        assert_eq!(bench.state()["transport"], "playing");
        bench.shutdown();
    }

    fn a_wrong_server_key_is_denied_without_audio() {
        let mut bench = Bench::launch([22; 32]);
        assert_eq!(bench.start("player-1")["status"], "accepted");
        bench.wait("the denied start fails the session", |bench| {
            bench.state()["transport"] == "failed"
        });
        bench.wait("the denied connection retires", |bench| {
            bench.phase() == "disconnected"
        });
        let state = bench.state();
        assert_eq!(state["error"], "AUTH_DENIED");
        assert_eq!(state["session_id"], Value::Null);
        assert_eq!(state["muted"], true);
        bench.listener.set_nonblocking(true).unwrap();
        assert!(
            bench.listener.accept().is_err(),
            "a denied start opens no connection"
        );
        bench.shutdown();
        let capture = fs::read(bench.directory.join("capture.pcm")).unwrap_or_default();
        assert!(capture.is_empty(), "a denied start writes no audio");
    }
    fn shutdown_during_a_stream_exits_cleanly() {
        let mut bench = Bench::launch(server_public());
        let mut peer = bench.connect("player-1");
        bench.stream(&mut peer);
        assert_eq!(bench.state()["transport"], "playing");
        bench.shutdown();
    }
    /// Out of Sendspin: a local start with takeover retires the stream, and the server sees the end.
    fn a_local_start_takes_the_output_and_the_retired_stream_stays_silent() {
        let bench = Bench::gated(true);
        let mut peer = bench.connect("player-1");
        bench.stream(&mut peer);

        let implicit = bench.start_local("local-1", false);
        assert_eq!(implicit["error"]["code"], "SOURCE_BUSY", "{implicit}");
        let state = bench.state();
        assert_eq!(state["source"], "sendspin");
        assert_eq!(state["transport"], "playing");
        let initial_lead = state["sendspin_playback"]["timing"]["first_lead_us"]
            .as_i64()
            .expect("the playing stream has an initial lead");

        // Leave time to observe the queued marker and obtain the takeover receipt.
        let due = peer.server_now_us() + 4_000_000;
        let retired = retired_pattern(19200);
        for (index, chunk) in retired.chunks(CHUNK_FRAMES * 4).enumerate() {
            peer.send_chunk(due + index as i64 * 25_000, chunk);
            let paced = Instant::now() + Duration::from_millis(5);
            peer.serve_until("chunk pacing", || Instant::now() >= paced);
        }
        bench.serve(
            &mut peer,
            "the scheduler is waiting for the outgoing marker",
            |bench| {
                let state = bench.state();
                let timing = &state["sendspin_playback"]["timing"];
                timing["anchored"] == false
                    && timing["first_lead_us"]
                        .as_i64()
                        .is_some_and(|us| us > initial_lead)
            },
        );
        let explicit = bench.start_local("local-1", true);
        assert_eq!(explicit["status"], "accepted", "{explicit}");
        let remaining_us = due - peer.server_now_us();
        assert!(
            remaining_us > 100_000,
            "fixture missed the future marker window at takeover: {remaining_us} us remaining"
        );
        let duration_us = (retired.len() / 4) as u64 * 1_000_000 / 48_000;
        let observe_through =
            Instant::now() + Duration::from_micros(remaining_us as u64 + duration_us);
        let state = bench.state();
        assert_eq!(state["source"], "local_file");
        assert_eq!(state["session_id"], "local-1");
        assert_eq!(state["muted"], true);
        assert_eq!(state["sendspin_playback"], Value::Null);

        // The player tells the server that the user took it away, and then closes the connection.
        assert_eq!(
            peer.serve_to_close("the retired connection ends"),
            Some(json!({"reason":"user_request"}))
        );
        bench.wait("the retired connection retires", |bench| {
            bench.phase() == "disconnected"
        });
        bench.play_local();
        bench.wait("the local file plays to its end", |bench| {
            bench.state()["transport"] == "idle"
        });
        bench.assert_no_reconnect();
        std::thread::sleep(observe_through.saturating_duration_since(Instant::now()));
        let state = bench.state();
        assert_eq!(state["error"], Value::Null, "{state}");
        assert_ne!(state["source"], "sendspin");
        assert_eq!(
            bench.query("sources.sendspin.get")["connection_generation"],
            1
        );

        let capture = bench.capture();
        let kinds = classify(&capture);
        assert!(!kinds.contains(&Frame::Retired), "a retired chunk played");
        assert!(frames_of(&capture, &kinds, Frame::Stream) == pattern());
        assert!(frames_of(&capture, &kinds, Frame::Local) == local_pattern());
        let handover = kinds.iter().position(|kind| *kind == Frame::Local).unwrap();
        assert!(
            !kinds[handover..].contains(&Frame::Stream),
            "the stream played into the local session"
        );
    }
    /// Into Sendspin: a start with takeover stops local playback, and only then the stream plays.
    fn a_sendspin_start_takes_the_output_from_local_playback() {
        let bench = Bench::gated(false);
        assert_eq!(bench.start_local("local-1", false)["status"], "accepted");
        bench.play_local();
        // The closed gate holds the local source in the middle of its file.
        let gate = bench.gate.as_ref().unwrap();
        bench.wait("local playback fills the closed gate", |_| {
            gate.held_bytes() >= 32768
        });
        assert_eq!(bench.state()["transport"], "playing");

        let implicit = bench.start("player-1");
        assert_eq!(implicit["error"]["code"], "SOURCE_BUSY", "{implicit}");
        assert_eq!(bench.state()["source"], "local_file");
        let explicit = bench.takeover("player-1");
        assert_eq!(explicit["status"], "accepted", "{explicit}");
        let state = bench.state();
        assert_eq!(state["source"], "sendspin");
        assert_eq!(state["session_id"], "player-1");
        assert_eq!(state["muted"], true);
        assert_eq!(state["playback"], Value::Null);
        gate.open();

        let mut peer = bench.attach();
        bench.stream(&mut peer);
        assert_eq!(bench.state()["transport"], "playing");
        bench.end("sessions.stop");
        drop(peer);

        let capture = bench.capture();
        let kinds = classify(&capture);
        let local = frames_of(&capture, &kinds, Frame::Local);
        // The takeover cut the file short, and what played is its unbroken start.
        assert!(!local.is_empty() && local.len() < LOCAL_FRAMES * 4);
        assert!(local_pattern().starts_with(&local));
        assert!(frames_of(&capture, &kinds, Frame::Stream) == pattern());
        let handover = kinds
            .iter()
            .position(|kind| *kind == Frame::Stream)
            .unwrap();
        assert!(
            !kinds[handover..].contains(&Frame::Local),
            "local audio played into the Sendspin session"
        );
    }
    /// A takeover while the server is away ends the retries, so no attempt opens the output again.
    fn a_takeover_during_a_reconnect_ends_the_retries() {
        let bench = Bench::gated(true);
        let peer = bench.connect("player-1");
        peer.abandon();
        bench.wait("the lost server starts a reconnect", |bench| {
            bench.phase() == "reconnecting"
        });
        let explicit = bench.start_local("local-1", true);
        assert_eq!(explicit["status"], "accepted", "{explicit}");
        bench.wait("the reconnecting source retires", |bench| {
            bench.phase() == "disconnected"
        });
        bench.play_local();
        bench.assert_no_reconnect();
        let state = bench.state();
        assert_eq!(state["transport"], "idle", "{state}");
        assert_eq!(state["error"], Value::Null, "{state}");

        let capture = bench.capture();
        let kinds = classify(&capture);
        assert!(frames_of(&capture, &kinds, Frame::Local) == local_pattern());
        assert!(!kinds.contains(&Frame::Stream) && !kinds.contains(&Frame::Retired));
    }
    /// The server sets its own volume and mute. Earph's volume and mute stay the user's.
    fn server_volume_and_mute_attenuate_behind_the_earph_controls() {
        let mut bench = Bench::launch(server_public());
        let mut peer = bench.connect("player-1");
        let stage = |bench: &Bench| {
            let mut playback = bench.state()["sendspin_playback"].take();
            (
                playback["server_volume"].take(),
                playback["server_muted"].take(),
            )
        };
        // Sends one command, reads the state report, and waits until the owner shows the stage.
        let command = |peer: &mut peer::PlayerPeer, player: Value, volume: u8, muted: bool| {
            peer.command(player);
            let reported = peer.await_player_state();
            assert_eq!(reported["volume"], volume, "{reported}");
            assert_eq!(reported["muted"], muted, "{reported}");
            assert_eq!(reported["supported_commands"], json!(["volume", "mute"]));
            bench.serve(peer, "the owner shows the server stage", |bench| {
                stage(bench) == (json!(volume), json!(muted))
            });
        };
        assert_eq!(stage(&bench), (json!(100), json!(false)));
        command(
            &mut peer,
            json!({"command":"volume","volume":25}),
            25,
            false,
        );
        let state = bench.state();
        assert_eq!(state["software_gain_db"], 0.0, "{state}");
        assert_eq!(state["muted"], false, "{state}");
        // The ramp ends inside the silent preamble, so the whole pattern plays at the server's volume.
        bench.stream(&mut peer);

        // The user mutes Earph. The server then opens its own stage as far as it can.
        bench.apply(json!({"method":"mute.set","muted":true}));
        command(&mut peer, json!({"command":"mute","mute":true}), 25, true);
        command(&mut peer, json!({"command":"mute","mute":false}), 25, false);
        command(
            &mut peer,
            json!({"command":"volume","volume":100}),
            100,
            false,
        );
        let state = bench.state();
        assert_eq!(
            state["muted"], true,
            "a server unmute cleared the Earph mute"
        );
        assert_eq!(state["software_gain_db"], 0.0, "{state}");
        // A value outside 0 to 100 is a protocol error, and the specification closes the connection for it.
        peer.command(json!({"command":"volume","volume":101}));
        peer.serve_to_close("the refused command ends the connection");
        bench.wait("the session fails", |bench| {
            bench.state()["transport"] == "failed"
        });
        let state = bench.state();
        assert_eq!(state["error"], "ASSET_INVALID", "{state}");
        assert_eq!(state["muted"], true, "{state}");
        bench.wait("the connection retires", |bench| {
            bench.phase() == "disconnected"
        });
        bench.shutdown();

        // 25 maps to 0.25^1.5. The gain ramp computes that amplitude from decibels.
        let gain = 10f64.powf(20.0 * 0.25f64.powf(1.5).log10() / 20.0);
        let pattern = pattern();
        let (samples, _) = pattern.as_chunks::<2>();
        let expected: Vec<u8> = samples
            .iter()
            .flat_map(|sample| {
                let scaled = (f64::from(i16::from_le_bytes(*sample)) * gain).round() as i16;
                scaled.to_le_bytes()
            })
            .collect();
        let capture = fs::read(bench.directory.join("capture.pcm")).unwrap();
        // The quietest pattern frames round to silence, so the pattern starts before the first audible byte.
        let audible = |bytes: &[u8]| bytes.iter().position(|byte| *byte != 0).unwrap();
        let start = audible(&capture) - audible(&expected);
        assert!(
            capture[start..].starts_with(&expected),
            "the capture differs"
        );
        assert!(
            capture[start + expected.len()..]
                .iter()
                .all(|byte| *byte == 0)
        );
    }
    /// The server stage belongs to the session. A reconnect must not return it to full volume.
    fn a_reconnect_plays_its_first_frame_at_the_server_volume_of_the_session() {
        let mut bench = Bench::launch(server_public());
        let mut peer = bench.connect("player-1");
        peer.command(json!({"command":"volume","volume":50}));
        assert_eq!(peer.await_player_state()["volume"], 50);
        bench.serve(&mut peer, "the owner shows the server volume", |bench| {
            bench.state()["sendspin_playback"]["server_volume"] == 50
        });
        peer.abandon();
        bench.wait("the lost server starts a reconnect", |bench| {
            bench.phase() == "reconnecting"
        });
        assert_eq!(bench.state()["sendspin_playback"]["server_volume"], 50);
        // The new source declares the volume that the session had, and the session stays unmuted.
        let mut peer = peer::PlayerPeer::accept(&bench.listener);
        let declared = peer.activate_player();
        assert_eq!(declared["player"]["volume"], 50, "{declared}");
        assert_eq!(declared["player"]["muted"], false, "{declared}");
        bench.serve(&mut peer, "the restored source awaits a stream", |bench| {
            bench.phase() == "awaiting_stream"
        });
        assert_eq!(bench.state()["muted"], false);
        // No silence leads the pattern, so a first frame at full volume or a ramp would show.
        peer.start_stream();
        let pattern = pattern();
        let first = peer.server_now_us() + 200_000;
        for (index, chunk) in pattern.chunks(CHUNK_FRAMES * 4).enumerate() {
            peer.send_chunk(first + index as i64 * 25_000, chunk);
            let paced = Instant::now() + Duration::from_millis(5);
            peer.serve_until("chunk pacing", || Instant::now() >= paced);
        }
        bench.serve(&mut peer, "the output accepts the pattern", |bench| {
            let playback = bench.state()["sendspin_playback"].take();
            let count = |value: &Value| value.as_u64().unwrap_or(0);
            let timing = &playback["timing"];
            count(&playback["submitted_frames"])
                == PATTERN_FRAMES as u64
                    + count(&timing["inserted_silence_frames"])
                    + count(&timing["idle_silence_frames"])
        });
        let playback = bench.state()["sendspin_playback"].take();
        assert_eq!(playback["timing"]["dropped_frames"], 0, "{playback}");
        assert_eq!(playback["reconnects"], 1, "{playback}");
        bench.end("sessions.stop");
        drop(peer);
        bench.shutdown();

        // The reconnect opened the output again, so the capture holds this connection only.
        let gain = 10f64.powf(20.0 * 0.5f64.powf(1.5).log10() / 20.0);
        let (samples, _) = pattern.as_chunks::<2>();
        let expected: Vec<u8> = samples
            .iter()
            .flat_map(|sample| {
                let scaled = (f64::from(i16::from_le_bytes(*sample)) * gain).round() as i16;
                scaled.to_le_bytes()
            })
            .collect();
        let capture = fs::read(bench.directory.join("capture.pcm")).unwrap();
        let audible = |bytes: &[u8]| bytes.iter().position(|byte| *byte != 0).unwrap();
        let start = audible(&capture) - audible(&expected);
        assert!(
            capture[start..].starts_with(&expected),
            "the capture differs"
        );
        assert!(
            capture[start + expected.len()..]
                .iter()
                .all(|byte| *byte == 0)
        );
    }
    fn authenticated_track_display_follows_the_server_clock() {
        let mut bench = Bench::launch(server_public());
        let mut peer = bench.connect("player-1");
        let song = |timestamp: i64, title: &str, speed: u64| {
            json!({"metadata":{
            "timestamp":timestamp,"title":title,"artist":"Loopback artist","album":"Loopback record",
            "progress":{"track_progress":1530,"track_duration":9000,"playback_speed":speed}}})
        };
        let title = "Loopback <private title>";
        peer.send_json("server/state", song(peer.server_now_us(), title, 0));
        assert!(bench.state()["sendspin_now_playing"].is_null());
        let declared = peer.activate_roles(json!(["player@v1", "metadata@v1", "artwork@v1"]));
        let channel =
            json!({"channels":[{"source":"album","format":"png","width":256,"height":256}]});
        assert_eq!(declared["artwork"], channel);
        let now = peer.server_now_us();
        peer.send_json(
            "stream/start",
            json!({"server_transmitted":now, "artwork":channel}),
        );
        let png = include_bytes!("../../earph-network/tests/fixtures/sendspin-album-256.png");
        let mut announce = vec![2];
        announce.extend(now.to_be_bytes());
        announce.extend((png.len() as u32).to_be_bytes());
        peer.send(8, announce);
        let mut part = vec![0];
        part.extend_from_slice(png);
        peer.send(8, part);
        bench.serve(
            &mut peer,
            "Music Assistant can send the cover before the title",
            |b| b.state()["sendspin_cover_id"].is_u64(),
        );
        peer.send_json("server/state", song(peer.server_now_us(), title, 1000));
        bench.serve(
            &mut peer,
            "the paired song, running clock, and artwork reach the owner",
            |b| {
                let state = b.state();
                let song = &state["sendspin_now_playing"];
                song["title"] == title
                    && song["artist"] == "Loopback artist"
                    && song["album"] == "Loopback record"
                    && song["duration_ms"] == 9000
                    && song["position_ms"].as_u64().is_some_and(|ms| ms > 1530)
                    && state["sendspin_cover_id"].is_u64()
            },
        );
        let cover_id = bench.state()["sendspin_cover_id"].clone();
        let legacy = bench.command(
            json!({"method":"sources.sendspin.cover","cover_id":cover_id}),
            None,
        );
        assert_eq!(legacy["result"]["value"].as_object().unwrap().len(), 3);
        let cover = bench.command(
            json!({"method":"sources.sendspin.cover","cover_id":cover_id, "include_detail":true}),
            None,
        );
        assert_eq!(cover["status"], "applied", "{cover}");
        let pixels = &cover["result"]["value"];
        assert_eq!(pixels["width"], 96);
        let detail = pixels["detail_png"].as_str().unwrap();
        let cover: earph_core::queue::TrackCover = serde_json::from_value(pixels.clone()).unwrap();
        assert_eq!(cover.pixels().unwrap().len(), 96 * 96 * 4);
        let preview = bench.command(json!({"method":"diagnostics.preview"}), None);
        assert_eq!(preview["status"], "applied", "{preview}");
        assert!(!preview.to_string().contains(title));
        assert!(!preview.to_string().contains(cover.rgba.as_ref()));
        assert!(!preview.to_string().contains(detail));
        let checkpoint = fs::read_to_string(bench.directory.join("rt/queue.json")).unwrap();
        assert!(!checkpoint.contains(title) && !checkpoint.contains(cover.rgba.as_ref()));
        assert!(!checkpoint.contains(detail));
        for method in ["sources.sendspin.get", "metrics.get"] {
            assert!(!bench.query(method).to_string().contains(title));
        }
        peer.send_json(
            "server/state",
            song(peer.server_now_us(), "Another song on the album", 0),
        );
        bench.serve(&mut peer, "the next track retains its album artwork", |b| {
            let state = b.state();
            state["sendspin_now_playing"]["title"] == "Another song on the album"
                && state["sendspin_cover_id"] == cover_id
        });
        let change = peer.server_now_us() + 350_000;
        let mut clear = vec![2];
        clear.extend(change.to_be_bytes());
        clear.extend(0u32.to_be_bytes());
        peer.send(8, clear);
        peer.send_json("server/state", song(change, "Following track", 0));
        assert_eq!(
            bench.state()["sendspin_now_playing"]["title"],
            "Another song on the album"
        );
        bench.serve(
            &mut peer,
            "the scheduled transition clears the previous cover",
            |b| {
                let state = b.state();
                state["sendspin_now_playing"]["title"] == "Following track"
                    && state["sendspin_cover_id"].is_null()
            },
        );
        assert_eq!(bench.state()["sendspin_now_playing"]["position_ms"], 1530);
        peer.activate_player();
        bench.serve(
            &mut peer,
            "withdrawing the role clears track details",
            |b| b.state()["sendspin_now_playing"].is_null(),
        );
        peer.activate_roles(json!(["player@v1", "artwork@v1"]));
        let now = peer.server_now_us();
        peer.send_json(
            "stream/start",
            json!({"server_transmitted":now, "artwork":channel}),
        );
        // A part without an announced transfer breaks the authenticated artwork stream.
        peer.send(8, vec![0, 1]);
        bench.wait("a malformed artwork sequence ends the connection", |b| {
            b.state()["transport"] == "failed"
        });
        assert_eq!(bench.state()["error"], "ASSET_INVALID");
        assert!(bench.state()["sendspin_cover_id"].is_null());
        bench.wait("the closed display connection retires", |b| {
            b.phase() == "disconnected"
        });
        bench.shutdown();
    }

    /// The server owns its queue. Earph sends it the transport commands that it offers and keeps its own queue apart.
    fn upstream_commands_reach_the_server_and_leave_the_local_queue_alone() {
        let mut bench = Bench::gated(true);
        let local_queue = bench.query_with(json!({"method":"queue.get","offset":0,"limit":8}));
        assert_eq!(local_queue["entries"].as_array().unwrap().len(), 1);
        let offered = Bench::offered;
        let send = |command: Value| bench.upstream(command);
        let refused = |command: Value| {
            let receipt = send(command);
            assert_eq!(receipt["status"], "rejected", "{receipt}");
            assert_eq!(
                receipt["error"]["code"], "CAPABILITY_UNSUPPORTED",
                "{receipt}"
            );
        };
        // A start without the controller role sends nothing upstream.
        let plain = bench.connect("player-0");
        assert_eq!(
            *plain.declared_roles(),
            json!(["player@v1", "metadata@v1", "artwork@v1"])
        );
        assert_eq!(offered(&bench)["controller"], false);
        refused(json!({"command":"next"}));
        bench.end("sessions.stop");
        drop(plain);
        let mut peer = bench.connect_controlled("player-1");
        // The server activated the player alone, so it takes no command.
        assert_eq!(offered(&bench)["controller"], true);
        assert_eq!(offered(&bench)["commands"], json!([]));
        refused(json!({"command":"next"}));
        // The server adds the controller role and says what it takes. The player declares its state again.
        let declared = peer.activate_roles(json!(["player@v1", "controller@v1"]));
        assert_eq!(declared["available"], true, "{declared}");
        let all = [
            "play",
            "pause",
            "stop",
            "next",
            "previous",
            "seek",
            "shuffle",
            "unshuffle",
            "repeat_off",
            "repeat_one",
            "repeat_all",
        ];
        peer.controller_state(
            &[all.as_slice(), &["volume", "switch"]].concat(),
            Some(240_000),
        );
        bench.serve(&mut peer, "the owner shows the offered commands", |bench| {
            offered(bench)["seek_max_ms"] == 240_000
        });
        assert_eq!(offered(&bench)["commands"], json!(all));
        let commands = [
            json!({"command":"pause"}),
            json!({"command":"play"}),
            json!({"command":"next"}),
            json!({"command":"previous"}),
            json!({"command":"seek","position_ms":61_000}),
            json!({"command":"shuffle"}),
            json!({"command":"unshuffle"}),
            json!({"command":"repeat_off"}),
            json!({"command":"repeat_one"}),
            json!({"command":"repeat_all"}),
            json!({"command":"stop"}),
        ];
        for command in &commands {
            let receipt = send(command.clone());
            assert_eq!(receipt["status"], "applied", "{receipt}");
            assert_eq!(peer.await_command(), *command);
        }
        refused(json!({"command":"seek","position_ms":240_001}));
        // No command changed Earph's session, its mute, or its local queue.
        let state = bench.state();
        assert_eq!(state["source"], "sendspin", "{state}");
        assert_eq!(state["session_id"], "player-1");
        assert_eq!(state["muted"], false);
        assert_eq!(state["active_entry_id"], Value::Null);
        let queue = json!({"method":"queue.get","offset":0,"limit":8});
        assert_eq!(bench.query_with(queue.clone()), local_queue);
        let counted = offered(&bench);
        assert_eq!(
            (&counted["sent"], &counted["unsent"]),
            (&json!(commands.len()), &json!(0))
        );
        // A sent command never confirms a server mode. Only a new server state can do that.
        assert_eq!(counted["shuffle"], false);
        assert_eq!(counted["repeat"], "off");
        let before = state["revision"].as_u64().unwrap();
        peer.controller_object(json!({"supported_commands":all, "seek_max_ms":240_000,
            "repeat":"one", "shuffle":true, "volume":100, "muted":false}));
        bench.serve(&mut peer, "the owner shows the new queue modes", |bench| {
            offered(bench)["shuffle"] == true && offered(bench)["repeat"] == "one"
        });
        assert!(bench.state()["revision"].as_u64().unwrap() > before);
        // The server withdraws what a live stream cannot do. The owner refuses those at once.
        peer.controller_state(&["stop"], None);
        bench.serve(&mut peer, "the owner shows the smaller offer", |bench| {
            offered(bench)["commands"] == json!(["stop"])
        });
        refused(json!({"command":"next"}));
        refused(json!({"command":"seek","position_ms":0}));
        refused(json!({"command":"shuffle"}));
        refused(json!({"command":"repeat_all"}));
        // Earph's own stop stays local. It ends the session at once and says the user's reason.
        bench.apply(json!({"method":"sessions.stop"}));
        let goodbye = peer.serve_to_close("the stop ends the connection");
        assert_eq!(goodbye, Some(json!({"reason":"user_request"})));
        bench.wait("the connection retires", |bench| {
            bench.phase() == "disconnected"
        });
        // A local session sends nothing upstream, and the refused command leaves its queue alone.
        assert_eq!(bench.start_local("local-1", false)["status"], "accepted");
        bench.wait("the local file is prepared", |bench| {
            bench.state()["transport"] == "buffering"
        });
        let playing_queue = bench.query_with(queue.clone());
        assert_eq!(playing_queue["selected"], local_queue["entries"][0]["id"]);
        refused(json!({"command":"next"}));
        assert_eq!(bench.query_with(queue), playing_queue);
        assert!(
            !bench.drain_listener(),
            "a local session connected to the server"
        );
        bench.shutdown();
    }
    /// The server holds its stream on a pause and starts it again on a play. Earph keeps its session meanwhile.
    /// A controller state that Earph cannot read costs the offer, never the playing connection.
    fn an_upstream_pause_keeps_the_session_and_a_play_starts_the_stream_again() {
        let mut bench = Bench::launch(server_public());
        let mut peer = bench.connect_controlled("player-1");
        let both = json!(["player@v1", "controller@v1"]);
        peer.activate_roles(both.clone());
        let offer = |bench: &Bench, peer: &mut peer::PlayerPeer, commands: &[&str]| {
            peer.controller_state(commands, None);
            bench.serve(peer, "the owner shows the offer", |bench| {
                bench.offered()["commands"] == json!(commands)
            });
        };
        let send = |bench: &Bench, peer: &mut peer::PlayerPeer, command: &str| {
            let receipt = bench.upstream(json!({"command":command}));
            assert_eq!(receipt["status"], "applied", "{receipt}");
            assert_eq!(peer.await_command(), json!({"command":command}));
        };
        offer(&bench, &mut peer, &["play", "pause"]);
        bench.stream(&mut peer);
        assert_eq!(bench.state()["transport"], "playing");
        // A wrong shape and an old server's null both leave the empty offer. The stream plays on.
        for (unreadable, malformed) in [(json!({"supported_commands":7}), 1), (Value::Null, 1)] {
            peer.controller_object(unreadable);
            bench.serve(&mut peer, "the owner shows the empty offer", |bench| {
                bench.offered()["commands"] == json!([])
            });
            assert_eq!(bench.offered()["malformed_offers"], malformed);
            let receipt = bench.upstream(json!({"command":"pause"}));
            assert_eq!(
                receipt["error"]["code"], "CAPABILITY_UNSUPPORTED",
                "{receipt}"
            );
            let state = bench.state();
            assert_eq!(state["transport"], "playing", "{state}");
            assert_eq!(state["sendspin_playback"]["phase"], "streaming", "{state}");
            offer(&bench, &mut peer, &["play", "pause"]);
        }
        // The pause goes to the server. The server ends its stream, and the session stays.
        send(&bench, &mut peer, "pause");
        peer.end_stream();
        bench.serve(&mut peer, "the stream end returns to buffering", |bench| {
            bench.state()["transport"] == "buffering"
        });
        let held = bench.state();
        assert_eq!(held["session_id"], "player-1", "{held}");
        assert_eq!(held["source"], "sendspin");
        assert_eq!(held["muted"], false);
        assert_eq!(bench.phase(), "awaiting_stream");
        let submitted = held["sendspin_playback"]["submitted_frames"]
            .as_u64()
            .unwrap();
        // The play goes to the server, and its next stream plays in the same session and connection.
        send(&bench, &mut peer, "play");
        peer.start_stream();
        let first = peer.server_now_us() + 200_000;
        for index in 0..8 {
            peer.send_chunk(first + index * 25_000, &pattern()[..CHUNK_FRAMES * 4]);
        }
        bench.serve(&mut peer, "the second stream plays", |bench| {
            let state = bench.state();
            let accepted = state["sendspin_playback"]["submitted_frames"].as_u64();
            state["transport"] == "playing" && accepted >= Some(submitted + 8 * CHUNK_FRAMES as u64)
        });
        assert_eq!(bench.state()["session_id"], "player-1");
        assert_eq!(bench.state()["sendspin_playback"]["reconnects"], 0);
        assert_eq!(bench.offered()["sent"], 2);
        // A reconnect keeps the choice of the session: the next hello declares both roles again.
        peer.abandon();
        let mut again = peer::PlayerPeer::accept(&bench.listener);
        assert_eq!(
            *again.declared_roles(),
            json!(["player@v1", "controller@v1", "metadata@v1", "artwork@v1"])
        );
        again.activate_roles(both);
        bench.serve(&mut again, "the restored player awaits a stream", |bench| {
            bench.phase() == "awaiting_stream"
        });
        let restored = bench.offered();
        assert_eq!(restored["commands"], json!([]));
        assert_eq!(restored["sent"], 0);
        assert_eq!(restored["unsent"], 0);
        assert_eq!(restored["malformed_offers"], 0);
        let refused = bench.upstream(json!({"command":"pause"}));
        assert_eq!(refused["error"]["code"], "CAPABILITY_UNSUPPORTED");
        offer(&bench, &mut again, &["play", "pause"]);
        send(&bench, &mut again, "play");
        assert_eq!(bench.offered()["sent"], 1);
        bench.shutdown();
    }
    /// A stop right after a takeover cancels both sources. A shutdown in a handover exits in time.
    fn a_stop_or_a_shutdown_during_a_handover_ends_cleanly() {
        let bench = Bench::gated(true);
        assert_eq!(bench.start_local("local-1", false)["status"], "accepted");
        assert_eq!(bench.takeover("player-1")["status"], "accepted");
        // No peer accepted, so this stop cancels the connection attempt.
        bench.end("sessions.stop");
        assert_eq!(bench.state()["error"], Value::Null);
        bench.drain_listener();

        // The owner is reusable in both directions.
        let mut peer = bench.connect("player-2");
        bench.stream(&mut peer);
        let explicit = bench.start_local("local-2", true);
        assert_eq!(explicit["status"], "accepted", "{explicit}");
        // The Sendspin connection still retires and the local file still prepares.
        let capture = bench.capture();
        let kinds = classify(&capture);
        assert!(frames_of(&capture, &kinds, Frame::Stream) == pattern());
        assert!(!kinds.contains(&Frame::Local), "a muted session played");
    }
}
