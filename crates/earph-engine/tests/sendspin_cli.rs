// ABOUTME: Runs the real `earph sendspin` command against the test Sendspin server and a private ALSA capture.
// ABOUTME: Checks the exact capture, status, refusals, a wrong key, interruption, reconnects, and control from a second process.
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
#[path = "support/sendspin_cli_pairing.rs"]
mod pairing;
#[cfg(target_os = "linux")]
#[allow(dead_code, reason = "this test uses a subset of the shared peer")]
#[path = "support/sendspin_player_peer.rs"]
mod peer;
#[cfg(target_os = "linux")]
#[path = "support/sendspin_cli_python.rs"]
mod python;

/// The synthetic helper serves this document: the fixture identity, paired with the test peer.
#[cfg(target_os = "linux")]
fn document() -> earph_sendspin::credentials::CommittedCredentials {
    use earph_sendspin::pairing::{PairingRecord, RecordCatalog};
    let server = earph_sendspin::noise::static_public_key(&peer::SERVER_PRIVATE).unwrap();
    let record = PairingRecord {
        server_public: server,
        psk: peer::RECORD_PSK,
        last_used_order: 1,
    };
    let catalog = RecordCatalog::from_committed(5, vec![record], vec![]).unwrap();
    earph_sendspin::credentials::CommittedCredentials::new(
        peer::CLIENT_PRIVATE,
        peer::PAIRING_PSK,
        catalog,
        Some(server),
    )
    .unwrap()
}

#[cfg(target_os = "linux")]
mod linux {
    use super::{helper, pairing, peer, python};
    use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
    use serde_json::{Value, json};
    use std::{
        fs,
        net::{IpAddr, TcpListener, UdpSocket},
        os::unix::fs::{DirBuilderExt, PermissionsExt},
        path::PathBuf,
        process::{Child, Command, Output, Stdio},
        sync::atomic::{AtomicU64, Ordering},
        time::{Duration, Instant},
    };

    const CHUNK_FRAMES: usize = 1200;
    const PREAMBLE_FRAMES: usize = 4800;
    const PATTERN_FRAMES: usize = 43200;
    const DEADLINE: Duration = Duration::from_secs(20);

    pub fn main() {
        let chosen = std::env::args().nth(1);
        if chosen.as_deref() == Some("credential-helper") {
            return helper::run();
        }
        let cases: [(&str, fn()); 31] = [
            ("plays", plays_the_stream_shows_status_and_ends_on_a_stop),
            (
                "missing_output",
                an_unavailable_output_names_the_output_recovery,
            ),
            (
                "reconnect",
                reconnects_after_the_server_drops_and_plays_again,
            ),
            (
                "reconnect_denied",
                a_refused_authentication_ends_the_reconnect,
            ),
            (
                "reconnect_flap",
                a_server_that_accepts_and_drops_at_once_sees_growing_delays,
            ),
            (
                "unpaired",
                a_server_that_unpairs_the_player_ends_the_command_without_a_retry,
            ),
            (
                "reconnect_refused",
                an_upgrade_refused_with_403_ends_the_reconnect,
            ),
            (
                "reconnect_facts",
                a_retried_server_shows_its_last_end_and_the_attempt_count,
            ),
            (
                "silent",
                a_silent_server_is_lost_within_seconds_and_a_slow_one_is_kept,
            ),
            (
                "long_buffer",
                an_alsa_buffer_longer_than_the_declared_lead_is_refused_before_any_connection,
            ),
            (
                "close_early",
                a_clean_close_before_the_server_accepts_the_player_ends_without_a_retry,
            ),
            (
                "reconnect_interrupt",
                an_interrupt_during_the_reconnect_delay_exits_at_once,
            ),
            ("refuses", refuses_bad_arguments_before_it_starts_anything),
            ("wrong_key", a_wrong_server_key_fails_without_audio),
            ("interrupt", an_interrupt_stops_the_stream_and_the_engine),
            ("pause", pause_stops_the_stream_and_ends_the_command),
            (
                "upstream",
                transport_verbs_go_to_the_server_and_stop_stays_local,
            ),
            (
                "blocked_unmute",
                a_refused_unmute_says_why_the_stream_stays_silent,
            ),
            ("stop", stop_from_another_terminal_ends_the_command),
            ("quit", quit_from_another_terminal_ends_the_command),
            (
                "status_interrupt",
                interrupt_while_status_is_unavailable_reports_cleanup,
            ),
            (
                "status_unavailable",
                a_persistent_status_failure_reports_the_local_error,
            ),
            (
                "status_read",
                a_temporary_status_read_failure_keeps_the_stream_running,
            ),
            (
                "init",
                pairing::init_creates_one_identity_and_refuses_every_other_store_state,
            ),
            (
                "token",
                pairing::token_prints_the_stored_pairing_token_to_standard_output_only,
            ),
            (
                "pair",
                pairing::pair_stores_one_record_and_prints_the_server_key,
            ),
            (
                "pair_incomplete",
                pairing::an_incomplete_pairing_fails_and_leaves_the_store_unchanged,
            ),
            (
                "pair_uncertain",
                pairing::an_unconfirmed_store_write_reports_that_recovery_is_required,
            ),
            (
                "pair_refuses",
                pairing::pair_refuses_bad_arguments_and_a_missing_identity,
            ),
            (
                "paired_play",
                pairing::a_paired_player_plays_without_a_server_key,
            ),
            (
                "stored_key",
                pairing::play_without_a_server_key_needs_exactly_one_stored_record,
            ),
        ];
        // An argument runs one case: `cargo test --test sendspin_cli -- wrong_key`.
        let mut ran = 0;
        for (name, case) in cases {
            if chosen.as_deref().is_none_or(|chosen| chosen == name) {
                println!("case {name}");
                case();
                ran += 1;
            }
        }
        // This test target has no harness, so no `#[ignore]` exists. These cases run only by name.
        // They need `EARPH_SENDSPIN_PEER`, the launcher of the pinned Python peer.
        let by_name: [(&str, fn()); 3] = [
            (
                "control_python",
                python::the_pinned_python_server_reads_the_controller_role_and_each_command,
            ),
            (
                "pair_python",
                pairing::pair_completes_against_the_pinned_python_server,
            ),
            (
                "play_python",
                python::the_player_plays_streams_from_the_pinned_python_server,
            ),
        ];
        for (name, case) in by_name {
            if chosen.as_deref() == Some(name) {
                println!("case {name}");
                case();
                ran += 1;
            }
        }
        println!("Sendspin command line checks: {ran} passed");
    }
    pub(super) fn text(bytes: &[u8]) -> String {
        String::from_utf8_lossy(bytes).into_owned()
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
    /// Ends a spawned command if its test fails before the command exits.
    pub(super) struct Player(pub(super) Option<Child>);
    impl Drop for Player {
        fn drop(&mut self) {
            if let Some(mut child) = self.0.take() {
                let _ = child.kill();
                // A failed test shows what its command printed.
                if let Ok(output) = child.wait_with_output() {
                    println!("{}{}", text(&output.stdout), text(&output.stderr));
                }
            }
        }
    }
    impl Player {
        pub(super) fn exited(&mut self) -> bool {
            self.0.as_mut().unwrap().try_wait().unwrap().is_some()
        }
        /// Waits for the command with a deadline, so a hung command fails the test.
        pub(super) fn finish(self) -> Output {
            let output = self.finish_unprinted();
            println!("{}{}", text(&output.stdout), text(&output.stderr));
            output
        }
        /// Waits as `finish` does. Keeps output that holds a secret out of the test log.
        pub(super) fn finish_unprinted(mut self) -> Output {
            let deadline = Instant::now() + DEADLINE;
            while !self.exited() {
                assert!(Instant::now() < deadline, "the command did not exit");
                std::thread::sleep(Duration::from_millis(10));
            }
            self.0.take().unwrap().wait_with_output().unwrap()
        }
    }

    /// One private ALSA capture device, one credential fixture, and the listener of the test server.
    pub(super) struct Bench {
        endpoint: String,
        pub(super) directory: PathBuf,
        pub(super) listener: TcpListener,
        pub(super) key: String,
    }
    impl Bench {
        pub(super) fn new() -> Self {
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
            // The transport refuses loopback pins, so the peer listens on a private interface.
            let socket = UdpSocket::bind("0.0.0.0:0").unwrap();
            socket.connect("192.0.2.1:9").unwrap();
            let interface = socket.local_addr().unwrap().ip();
            assert!(matches!(interface, IpAddr::V4(ip) if ip.is_private()));
            println!("Sendspin command artifacts: {}", directory.display());
            let public = earph_sendspin::noise::static_public_key(&peer::SERVER_PRIVATE).unwrap();
            Self {
                endpoint,
                directory,
                listener: TcpListener::bind((interface, 0)).unwrap(),
                key: URL_SAFE_NO_PAD.encode(public),
            }
        }
        pub(super) fn url(&self) -> String {
            url_of(&self.listener)
        }
        pub(super) fn earph(&self, arguments: &[&str]) -> Player {
            let child = Command::new(env!("CARGO_BIN_EXE_earph"))
                .args(arguments)
                .env("EARPH_RUNTIME", self.directory.join("rt"))
                .env("ALSA_CONFIG_PATH", self.directory.join("alsa.conf"))
                .env_remove("EARPH_OUTPUT")
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap();
            Player(Some(child))
        }
        /// Runs `earph sendspin` with the fixture credential store, the capture output, and 0 dB.
        pub(super) fn sendspin(&self, target: &[&str]) -> Player {
            self.sendspin_with("owner", target)
        }
        /// Runs `earph sendspin` against one named case of the synthetic credential helper.
        pub(super) fn sendspin_with(&self, case: &str, target: &[&str]) -> Player {
            self.sendspin_sized(case, target, ("480", "1920"))
        }
        /// As `sendspin_with`, with these period and buffer frames.
        fn sendspin_sized(
            &self,
            case: &str,
            target: &[&str],
            (period, buffer): (&str, &str),
        ) -> Player {
            let helper = std::env::current_exe().unwrap();
            let store = self.directory.join("store");
            let address = format!("fixture:{case}:{}", store.display());
            let lock = store.join(format!("{case}.lock"));
            let fixed = [
                "--output",
                &self.endpoint,
                "--volume",
                "0",
                "--period",
                period,
                "--buffer",
                buffer,
                "--credential-helper",
                helper.to_str().unwrap(),
                "--credential-store",
                &address,
                "--credential-lock",
                lock.to_str().unwrap(),
            ];
            self.earph(&[&["sendspin"], target, &fixed].concat())
        }
        /// The bytes of the document that the synthetic helper holds for one case.
        pub(super) fn stored_bytes(&self, case: &str) -> Option<Vec<u8>> {
            let path = self
                .directory
                .join("store")
                .join(format!("{case}-document"));
            let bytes = fs::read(path).ok()?;
            Some(serde_json::from_slice(&bytes).unwrap())
        }
        pub(super) fn stored(
            &self,
            case: &str,
        ) -> Option<earph_sendspin::credentials::CommittedCredentials> {
            let bytes = self.stored_bytes(case)?;
            // A failure here must not print the document.
            earph_sendspin::credentials::CommittedCredentials::decode_secret(&bytes).ok()
        }
        /// True when the helper received a write for this case.
        pub(super) fn write_issued(&self, case: &str) -> bool {
            self.directory
                .join("store")
                .join(format!("{case}-commit"))
                .exists()
        }
        pub(super) fn state(&self) -> Value {
            // The Engine answers a repeated request ID with its first receipt.
            static NEXT: AtomicU64 = AtomicU64::new(0);
            let id = format!("test-state-{}", NEXT.fetch_add(1, Ordering::Relaxed));
            let bytes = json!({"schema_version":1,"request_id":id,"zone_id":"main",
                "owner_id":null,"session_id":null,"expected_revision":null,"payload":{"method":"state.get"}})
            .to_string();
            let reply = earph_engine::request(&self.directory.join("rt"), bytes.as_bytes());
            let reply: Value = serde_json::from_slice(&reply.expect("the Engine answers")).unwrap();
            reply["receipt"]["result"]["value"].clone()
        }
        /// Serves the peer's clock replies until the Engine reports the wanted fact.
        pub(super) fn serve(
            &self,
            peer: &mut peer::PlayerPeer,
            what: &str,
            done: impl Fn(&Value) -> bool,
        ) {
            let mut checked = Instant::now();
            peer.serve_until(what, || {
                // An IPC round trip per poll would starve the peer's clock replies.
                if checked.elapsed() < Duration::from_millis(20) {
                    return false;
                }
                checked = Instant::now();
                done(&self.state())
            });
        }
        /// Polls the Engine without a peer until it reports the wanted fact.
        pub(super) fn wait(&self, what: &str, done: impl Fn(&Value) -> bool) -> Value {
            let deadline = Instant::now() + DEADLINE;
            loop {
                let state = self.state();
                if done(&state) {
                    return state;
                }
                assert!(Instant::now() < deadline, "deadline: {what}: {state}");
                std::thread::sleep(Duration::from_millis(10));
            }
        }
        /// Runs a second `earph` to its end while the peer keeps answering the first one.
        pub(super) fn meanwhile(&self, peer: &mut peer::PlayerPeer, mut second: Player) -> Output {
            peer.serve_until("a second command exits", || second.exited());
            second.finish()
        }
        /// Waits for the command to connect. The peer's accept blocks, so a command that exits early fails here first.
        pub(super) fn await_connection(&self, player: &mut Player) {
            await_connection_on(&self.listener, player);
        }
        /// Starts the command, connects the peer, and streams the pattern once the command unmuted.
        fn streaming(&self) -> (Player, peer::PlayerPeer, u64) {
            self.streaming_with(&[])
        }
        /// As `streaming`, with these further options of `earph sendspin`.
        fn streaming_with(&self, options: &[&str]) -> (Player, peer::PlayerPeer, u64) {
            let (url, key) = (self.url(), self.key.clone());
            let target = [&["--server", &url, "--server-key", &key], options].concat();
            let mut player = self.sendspin(&target);
            self.await_connection(&mut player);
            let mut peer = peer::PlayerPeer::accept(&self.listener);
            let frames = self.stream_pattern(&mut peer);
            (player, peer, frames)
        }
        /// Activates the player and streams the pattern once the command unmuted. Returns the sent frames.
        pub(super) fn stream_pattern(&self, peer: &mut peer::PlayerPeer) -> u64 {
            peer.activate_player();
            self.serve(peer, "the command unmutes", |state| state["muted"] == false);
            peer.start_stream();
            let sent = [vec![0; PREAMBLE_FRAMES * 4], pattern()].concat();
            let first = peer.server_now_us() + 200_000;
            for (index, chunk) in sent.chunks(CHUNK_FRAMES * 4).enumerate() {
                peer.send_chunk(first + index as i64 * 25_000, chunk);
                // The transport ends a connection that holds more than 32 undrained events.
                let paced = Instant::now() + Duration::from_millis(5);
                peer.serve_until("chunk pacing", || Instant::now() >= paced);
            }
            let frames = (sent.len() / 4) as u64;
            self.serve(peer, "the output accepts every sent frame", |state| {
                state["sendspin_playback"]["submitted_frames"].as_u64() >= Some(frames)
            });
            frames
        }
        /// Checks that the capture holds silence, then exactly the sent pattern, then only silence.
        /// The output runs on idle silence while the stream waits 200 ms for its anchor.
        pub(super) fn capture_is_exact(&self) {
            // Nothing else writes this output.
            let capture = fs::read(self.directory.join("capture.pcm")).unwrap();
            let pattern = pattern();
            // The first and the last pattern byte are nonzero.
            let audible = capture.iter().position(|byte| *byte != 0).unwrap();
            let last = capture.iter().rposition(|byte| *byte != 0).unwrap();
            let silence = audible - PREAMBLE_FRAMES * 4;
            println!("idle and anchor silence: {} frames", silence / 4);
            assert!(
                silence.is_multiple_of(4) && silence < 48000 * 4,
                "idle and anchor silence: {silence} bytes"
            );
            assert!(
                capture[audible..=last] == pattern,
                "captured {} bytes after {audible} zeros; sent {}",
                last + 1 - audible,
                pattern.len()
            );
        }
        pub(super) fn no_engine_remains(&self) {
            let status = self.earph(&["status"]).finish();
            assert_eq!(status.status.code(), Some(3));
            assert!(text(&status.stderr).contains("no Engine is running"));
        }
    }
    impl Drop for Bench {
        fn drop(&mut self) {
            // Keep artifacts for a failed test. A passing test frees its capture.
            if !std::thread::panicking() {
                let _ = fs::remove_dir_all(&self.directory);
            }
        }
    }
    fn url_of(listener: &TcpListener) -> String {
        let address = listener.local_addr().unwrap();
        format!("ws://{}:{}/sendspin", address.ip(), address.port())
    }
    fn await_connection_on(listener: &TcpListener, player: &mut Player) {
        listener.set_nonblocking(true).unwrap();
        let deadline = Instant::now() + DEADLINE;
        while listener.peek_pending().is_none() {
            assert!(!player.exited(), "the command exited before it connected");
            assert!(Instant::now() < deadline, "the command never connected");
            std::thread::sleep(Duration::from_millis(5));
        }
        listener.set_nonblocking(false).unwrap();
    }
    fn interrupt(player: &Player) {
        rustix::process::kill_process(
            rustix::process::Pid::from_child(player.0.as_ref().unwrap()),
            rustix::process::Signal::INT,
        )
        .unwrap();
    }
    fn reconnecting(state: &Value) -> bool {
        state["sendspin_playback"]["phase"] == "reconnecting"
    }
    fn accepted(state: &Value) -> bool {
        state["sendspin_playback"]["phase"] == "awaiting_stream"
    }
    /// Starts the command, connects the peer, and waits until the server knows the player.
    fn accepted_player(bench: &Bench) -> (Player, peer::PlayerPeer) {
        let mut player = bench.sendspin(&["--server", &bench.url(), "--server-key", &bench.key]);
        bench.await_connection(&mut player);
        let mut peer = peer::PlayerPeer::accept(&bench.listener);
        peer.activate_player();
        bench.serve(&mut peer, "the server knows the player", accepted);
        (player, peer)
    }
    /// Accepts one connection and answers its WebSocket upgrade with this HTTP status.
    fn answer_upgrade(listener: &TcpListener, status: &str) {
        use std::io::{Read, Write};
        let (mut stream, _) = listener.accept().unwrap();
        stream.set_read_timeout(Some(DEADLINE)).unwrap();
        assert!(stream.read(&mut [0; 4096]).unwrap() > 0);
        stream
            .write_all(format!("HTTP/1.1 {status}\r\nContent-Length: 0\r\n\r\n").as_bytes())
            .unwrap();
    }
    pub(super) trait Pending {
        fn peek_pending(&self) -> Option<()>;
    }
    impl Pending for TcpListener {
        /// Reports a waiting connection without accepting it.
        fn peek_pending(&self) -> Option<()> {
            let mut pending = [rustix::event::PollFd::new(
                self,
                rustix::event::PollFlags::IN,
            )];
            let none = rustix::event::Timespec::try_from(Duration::ZERO).unwrap();
            (rustix::event::poll(&mut pending, Some(&none)).unwrap() == 1).then_some(())
        }
    }

    fn plays_the_stream_shows_status_and_ends_on_a_stop() {
        let bench = Bench::new();
        let (player, mut peer, frames) = bench.streaming();
        let status = bench.meanwhile(&mut peer, bench.earph(&["status", "--json"]));
        let state: Value = serde_json::from_slice(&status.stdout).unwrap();
        assert_eq!(state["source"], "sendspin");
        assert_eq!(state["transport"], "playing");
        assert_eq!(state["audible_position_frames"], Value::Null);
        let playback = &state["sendspin_playback"];
        assert_eq!(playback["timing"]["qualification"], "unqualified");
        assert!(playback["submitted_frames"].as_u64() >= Some(frames));
        assert_eq!(
            state["playback"]["audible_source_position_frames"],
            Value::Null
        );
        let plain = text(&bench.meanwhile(&mut peer, bench.earph(&["status"])).stdout);
        assert!(
            plain.contains("playing") && plain.contains("sync unqualified"),
            "{plain}"
        );
        // The server comes only from launch configuration, so a second command cannot attach.
        let target = ["--server", &bench.url(), "--server-key", &bench.key];
        let second = bench.meanwhile(&mut peer, bench.sendspin(&target));
        assert_eq!(second.status.code(), Some(2));
        let refusal = text(&second.stderr);
        assert!(refusal.contains("already runs"), "{refusal}");
        assert!(!refusal.contains(&bench.key));
        peer.end_stream();
        bench.serve(&mut peer, "the stream end returns to buffering", |state| {
            state["transport"] == "buffering"
        });
        // The stop cancels the connection, so the peer has nothing left to answer.
        let stop = bench.earph(&["stop"]).finish();
        assert_eq!(stop.status.code(), Some(0), "{}", text(&stop.stderr));
        let output = player.finish();
        assert_eq!(output.status.code(), Some(0));
        let stdout = text(&output.stdout);
        assert!(
            stdout.contains(&format!("output   {}", bench.endpoint)),
            "{stdout}"
        );
        assert!(stdout.contains("sync unqualified"), "{stdout}");
        assert!(!stdout.contains("audible"), "{stdout}");
        let last = stdout.lines().last().unwrap();
        assert!(last.starts_with("result   ended"), "{last}");
        bench.capture_is_exact();
        bench.no_engine_remains();
    }
    fn refuses_bad_arguments_before_it_starts_anything() {
        let bench = Bench::new();
        let url = bench.url();
        let cases: [(&[&str], &str); 4] = [
            (&["--server-key", &bench.key], "--server is needed"),
            (
                &[
                    "--server",
                    "wss://10.1.2.3:8927/sendspin",
                    "--server-key",
                    &bench.key,
                ],
                "wss",
            ),
            (
                &[
                    "--server",
                    "ws://127.0.0.1:8927/sendspin",
                    "--server-key",
                    &bench.key,
                ],
                "loopback",
            ),
            (
                &["--server", &url, "--server-key", "not-a-server-key!"],
                "--server-key",
            ),
        ];
        for (target, problem) in cases {
            let output = bench.sendspin(target).finish();
            let refusal = text(&output.stderr);
            assert_eq!(output.status.code(), Some(2), "{target:?}: {refusal}");
            assert!(refusal.contains(problem), "{target:?}: {refusal}");
            assert!(!refusal.contains(&bench.key) && !refusal.contains("not-a-server-key!"));
            assert!(!bench.directory.join("rt").exists(), "{target:?} started");
        }
    }
    fn a_wrong_server_key_fails_without_audio() {
        let bench = Bench::new();
        let wrong = URL_SAFE_NO_PAD.encode([22; 32]);
        let output = bench
            .sendspin(&["--server", &bench.url(), "--server-key", &wrong])
            .finish();
        let failure = text(&output.stderr);
        assert_eq!(output.status.code(), Some(1), "{failure}");
        assert!(failure.contains("denied") && failure.contains("--server-key"));
        assert!(!failure.contains(&wrong), "{failure}");
        assert!(
            bench.listener.peek_pending().is_none(),
            "a denied start opens no connection"
        );
        let capture = fs::read(bench.directory.join("capture.pcm")).unwrap_or_default();
        assert!(capture.is_empty(), "a denied start writes no audio");
        bench.no_engine_remains();
    }
    /// The server closes cleanly once and drops its socket once. The same session plays after each.
    fn reconnects_after_the_server_drops_and_plays_again() {
        let bench = Bench::new();
        let (mut player, mut peer, frames) = bench.streaming();
        let session = bench.state()["session_id"].clone();
        for reconnects in 1..=2 {
            if reconnects == 1 {
                peer.close();
            } else {
                peer.abandon();
            }
            let lost = bench.wait("the lost server shows as reconnecting", reconnecting);
            assert_eq!(lost["transport"], "buffering", "{lost}");
            assert_eq!(lost["session_id"], session);
            assert_eq!(lost["error"], Value::Null);
            assert_eq!(lost["muted"], false, "a lost server changes no mute");
            assert_eq!(lost["sendspin_playback"]["reconnects"], reconnects - 1);
            assert!(
                !lost["sendspin_playback"]["timing"]["anchored"]
                    .as_bool()
                    .unwrap()
            );
            bench.await_connection(&mut player);
            // The new connection authenticates with the stored identity and declares its state again.
            peer = peer::PlayerPeer::accept(&bench.listener);
            // The pattern anchors on this connection's own stream start.
            assert_eq!(bench.stream_pattern(&mut peer), frames);
            let status = bench.meanwhile(&mut peer, bench.earph(&["status", "--json"]));
            let state: Value = serde_json::from_slice(&status.stdout).unwrap();
            assert_eq!(state["session_id"], session);
            assert_eq!(state["transport"], "playing");
            let playback = &state["sendspin_playback"];
            assert_eq!(playback["phase"], "streaming");
            assert_eq!(playback["reconnects"], reconnects);
            assert_eq!(playback["reconnect_attempts"], 0, "{playback}");
            assert_eq!(playback["last_end"], lost["sendspin_playback"]["last_end"]);
            assert_eq!(playback["timing"]["anchors"], 1, "{playback}");
        }
        let plain = text(&bench.meanwhile(&mut peer, bench.earph(&["status"])).stdout);
        assert!(plain.contains("reconnects 2"), "{plain}");
        peer.end_stream();
        bench.serve(&mut peer, "the stream end returns to buffering", |state| {
            state["transport"] == "buffering"
        });
        // The stop cancels the connection, so the peer has nothing left to answer.
        let stop = bench.earph(&["stop"]).finish();
        assert_eq!(stop.status.code(), Some(0), "{}", text(&stop.stderr));
        let output = player.finish();
        assert_eq!(output.status.code(), Some(0));
        let stdout = text(&output.stdout);
        assert!(stdout.contains("lost the server, retrying"), "{stdout}");
        assert!(stdout.lines().last().unwrap().starts_with("result   ended"));
        // The file device truncates on open, so this capture holds the last connection's audio.
        bench.capture_is_exact();
        bench.no_engine_remains();
    }
    /// The returned server fails authentication. A retry cannot heal that, so the command fails as a first denial does.
    fn a_refused_authentication_ends_the_reconnect() {
        let bench = Bench::new();
        let (mut player, peer, _) = bench.streaming();
        peer.abandon();
        bench.await_connection(&mut player);
        peer::PlayerPeer::fail_authentication(&bench.listener);
        let output = player.finish();
        let failure = text(&output.stderr);
        assert_eq!(output.status.code(), Some(1), "{failure}");
        assert!(failure.contains("AUTH_DENIED"), "{failure}");
        assert!(text(&output.stdout).contains("lost the server, retrying"));
        assert!(
            bench.listener.peek_pending().is_none(),
            "a refused authentication opens no further connection"
        );
        bench.no_engine_remains();
    }
    /// The server drops its pairing with `server/unpair`, as the pinned server does. No retry can heal that.
    fn a_server_that_unpairs_the_player_ends_the_command_without_a_retry() {
        let bench = Bench::new();
        let (player, mut peer) = accepted_player(&bench);
        peer.unpair();
        // The pinned server waits five seconds for this goodbye.
        assert_eq!(peer.await_goodbye(), json!({"reason":"unpaired"}));
        peer.serve_to_close("the unpaired player closes its connection");
        let output = player.finish();
        let failure = text(&output.stderr);
        assert_eq!(output.status.code(), Some(1), "{failure}");
        assert!(
            failure.contains("unpaired this player") && failure.contains("AUTH_DENIED"),
            "{failure}"
        );
        assert!(failure.contains("earph sendspin pair"), "{failure}");
        assert!(!text(&output.stdout).contains("lost the server"));
        assert!(
            bench.listener.peek_pending().is_none(),
            "an unpaired player opens no further connection"
        );
        bench.no_engine_remains();
    }
    /// The returned server answers the upgrade with HTTP 403. The player sends no HTTP credential,
    /// so no later attempt can change that answer.
    fn an_upgrade_refused_with_403_ends_the_reconnect() {
        let bench = Bench::new();
        let (mut player, peer) = accepted_player(&bench);
        peer.abandon();
        bench.await_connection(&mut player);
        answer_upgrade(&bench.listener, "403 Forbidden");
        let output = player.finish();
        let failure = text(&output.stderr);
        assert_eq!(output.status.code(), Some(1), "{failure}");
        assert!(
            failure.contains("HTTP 403") && failure.contains("AUTH_DENIED"),
            "{failure}"
        );
        assert!(text(&output.stdout).contains("lost the server, retrying"));
        assert!(
            bench.listener.peek_pending().is_none(),
            "a refused upgrade opens no further connection"
        );
        bench.no_engine_remains();
    }
    /// A close, an HTTP 503, and a dropped socket can all come from a server that restarts.
    /// The command keeps retrying, and the state shows the last end and the attempts.
    fn a_retried_server_shows_its_last_end_and_the_attempt_count() {
        let bench = Bench::new();
        let (mut player, peer) = accepted_player(&bench);
        let playback = |state: &Value| state["sendspin_playback"].clone();
        let before = playback(&bench.state());
        assert_eq!(before["last_end"], Value::Null, "{before}");
        assert_eq!(before["reconnect_attempts"], 0, "{before}");
        peer.close();
        let lost = playback(&bench.wait("the closed server shows as lost", reconnecting));
        assert_eq!(lost["last_end"], "peer_closed", "{lost}");
        assert_eq!(
            lost["last_end_code"],
            Value::Null,
            "the peer sent no close code"
        );
        bench.await_connection(&mut player);
        answer_upgrade(&bench.listener, "503 Service Unavailable");
        let refused = bench.wait("the failed upgrade shows", |state| {
            state["sendspin_playback"]["last_end"] == "upgrade_failed"
        });
        let refused = playback(&refused);
        assert_eq!(refused["phase"], "reconnecting", "{refused}");
        assert_eq!(refused["last_end_code"], 503, "{refused}");
        assert_eq!(refused["reconnect_attempts"], 1, "{refused}");
        bench.await_connection(&mut player);
        drop(bench.listener.accept().unwrap());
        let dropped = bench.wait("the dropped attempt shows", |state| {
            state["sendspin_playback"]["last_end_code"].is_null()
                && state["sendspin_playback"]["reconnect_attempts"] == 2
        });
        let dropped = playback(&dropped);
        assert_eq!(dropped["phase"], "reconnecting", "{dropped}");
        let plain = text(&bench.earph(&["status"]).finish().stdout);
        assert!(
            plain.contains("lost the server, retrying") && plain.contains("attempt 2"),
            "{plain}"
        );
        // The server returns. The attempts start again, and the last end stays readable.
        bench.await_connection(&mut player);
        let mut peer = peer::PlayerPeer::accept(&bench.listener);
        peer.activate_player();
        bench.serve(&mut peer, "the server knows the player again", accepted);
        let restored = playback(&bench.state());
        assert_eq!(restored["reconnects"], 1, "{restored}");
        assert_eq!(restored["reconnect_attempts"], 0, "{restored}");
        assert!(!restored["last_end"].is_null(), "{restored}");
        // The stop cancels the connection, so the peer has nothing left to answer.
        let stop = bench.earph(&["stop"]).finish();
        assert_eq!(stop.status.code(), Some(0), "{}", text(&stop.stderr));
        assert_eq!(player.finish().status.code(), Some(0));
        bench.no_engine_remains();
    }
    /// A network that fails without a reset leaves an open socket that says nothing.
    /// The player must notice that within seconds, and it must keep a server that only answers late.
    fn a_silent_server_is_lost_within_seconds_and_a_slow_one_is_kept() {
        let bench = Bench::new();
        let (player, mut peer) = accepted_player(&bench);
        // A slow server reads its socket once a second, so each of its answers is up to a second late.
        // This phase lasts longer than the bound for a silent server.
        for _ in 0..7 {
            std::thread::sleep(Duration::from_secs(1));
            let served = Instant::now() + Duration::from_millis(50);
            peer.serve_until("a slow server answers", || Instant::now() >= served);
        }
        let kept = bench.state()["sendspin_playback"].clone();
        assert_eq!(kept["phase"], "awaiting_stream", "{kept}");
        assert_eq!(kept["reconnects"], 0, "{kept}");
        assert_eq!(kept["last_end"], Value::Null, "{kept}");
        // The peer keeps its socket open and reads nothing more, as a pulled cable looks to the player.
        let silent = Instant::now();
        let lost = bench.wait("the silent server shows as lost", reconnecting);
        let noticed = silent.elapsed();
        println!("the silent server was noticed after {noticed:?}");
        assert!(
            noticed < Duration::from_secs(7),
            "the player noticed the silent server after {noticed:?}"
        );
        assert_eq!(lost["sendspin_playback"]["last_end"], "deadline", "{lost}");
        interrupt(&player);
        assert_eq!(player.finish().status.code(), Some(130));
        drop(peer);
        bench.no_engine_remains();
    }
    /// An ALSA output holds up to its whole buffer at a full clear, and the declared lead time must cover that.
    fn an_alsa_buffer_longer_than_the_declared_lead_is_refused_before_any_connection() {
        let bench = Bench::new();
        let target = ["--server", &bench.url(), "--server-key", &bench.key];
        let output = bench
            .sendspin_sized("owner", &target, ("960", "7680"))
            .finish();
        let refusal = text(&output.stderr);
        assert_eq!(output.status.code(), Some(2), "{refusal}");
        assert!(
            refusal.contains("--buffer") && refusal.contains("7200"),
            "{refusal}"
        );
        assert!(
            bench.listener.peek_pending().is_none(),
            "a refused buffer opens no connection"
        );
        bench.no_engine_remains();
    }
    /// The server accepts the player and drops it at once, three times.
    /// A short connection must not reset the delay, or the command would retry every 250 ms forever.
    fn a_server_that_accepts_and_drops_at_once_sees_growing_delays() {
        let bench = Bench::new();
        let mut player = bench.sendspin(&["--server", &bench.url(), "--server-key", &bench.key]);
        let accepted = |state: &Value| state["sendspin_playback"]["phase"] == "awaiting_stream";
        for delay in [0, 250, 500, 1000] {
            let dropped = Instant::now();
            bench.await_connection(&mut player);
            let waited = dropped.elapsed();
            // The first connection follows no drop. Each later one waits at least its delay.
            assert!(
                waited >= Duration::from_millis(delay),
                "the attempt came after {waited:?}, before its {delay} ms delay"
            );
            let mut peer = peer::PlayerPeer::accept(&bench.listener);
            peer.activate_player();
            bench.serve(&mut peer, "the server knows the player", accepted);
            peer.abandon();
        }
        let lost = bench.wait("the lost server shows as reconnecting", reconnecting);
        assert_eq!(lost["sendspin_playback"]["reconnects"], 3);
        interrupt(&player);
        let output = player.finish();
        assert_eq!(output.status.code(), Some(130));
        bench.no_engine_remains();
    }
    /// The server closes cleanly before it activates the player role, so it never knew this player.
    fn a_clean_close_before_the_server_accepts_the_player_ends_without_a_retry() {
        let bench = Bench::new();
        let target = ["--server", &bench.url(), "--server-key", &bench.key];
        let mut player = bench.sendspin(&target);
        bench.await_connection(&mut player);
        // The peer authenticates the client and sends only an idle activation.
        peer::PlayerPeer::accept(&bench.listener).close();
        let output = player.finish();
        assert_eq!(output.status.code(), Some(0), "{}", text(&output.stderr));
        let stdout = text(&output.stdout);
        assert!(!stdout.contains("lost the server"), "{stdout}");
        let last = stdout.lines().last().unwrap();
        assert!(last.starts_with("result   ended"), "{last}");
        assert!(
            bench.listener.peek_pending().is_none(),
            "a server that never knew this player gets no second connection"
        );
        let mut player = bench.sendspin(&[&target[..], &["--json"]].concat());
        bench.await_connection(&mut player);
        peer::PlayerPeer::accept(&bench.listener).close();
        let output = player.finish();
        assert_eq!(output.status.code(), Some(0), "{}", text(&output.stderr));
        let last: Value =
            serde_json::from_str(text(&output.stdout).lines().last().unwrap()).unwrap();
        assert_eq!(last, json!({"phase":"ended","end":"peer_closed"}));
        bench.no_engine_remains();
    }
    /// The server drops every new connection at once, so the delay between attempts doubles.
    fn an_interrupt_during_the_reconnect_delay_exits_at_once() {
        let bench = Bench::new();
        let mut player = bench.sendspin(&["--server", &bench.url(), "--server-key", &bench.key]);
        bench.await_connection(&mut player);
        let mut peer = peer::PlayerPeer::accept(&bench.listener);
        peer.activate_player();
        bench.serve(&mut peer, "the command unmutes", |state| {
            state["muted"] == false
        });
        peer.abandon();
        // Four attempts fail after delays of 250 ms, 500 ms, 1 s, and 2 s.
        for _ in 0..4 {
            bench.await_connection(&mut player);
            drop(bench.listener.accept().unwrap());
        }
        // The fifth attempt waits 4 s, twice the exit bound below. A blocking wait fails that bound.
        std::thread::sleep(Duration::from_millis(500));
        let state = bench.state();
        assert!(reconnecting(&state), "{state}");
        assert_eq!(state["sendspin_playback"]["reconnects"], 0);
        assert!(!player.exited(), "a dropped connection is retried");
        assert!(bench.listener.peek_pending().is_none());
        let asked = Instant::now();
        interrupt(&player);
        let output = player.finish();
        assert!(
            asked.elapsed() < Duration::from_secs(2),
            "{:?}",
            asked.elapsed()
        );
        assert_eq!(output.status.code(), Some(130));
        assert!(text(&output.stdout).contains("result   interrupted"));
        bench.no_engine_remains();
    }
    fn an_interrupt_stops_the_stream_and_the_engine() {
        let bench = Bench::new();
        let (player, _peer, _) = bench.streaming();
        interrupt(&player);
        let output = player.finish();
        assert_eq!(output.status.code(), Some(130));
        assert!(text(&output.stdout).contains("result   interrupted"));
        bench.no_engine_remains();
    }
    fn pause_stops_the_stream_and_ends_the_command() {
        let bench = Bench::new();
        let (player, mut peer, _) = bench.streaming();
        let mute = bench.meanwhile(&mut peer, bench.earph(&["mute"]));
        assert_eq!(mute.status.code(), Some(0), "{}", text(&mute.stderr));
        let status = text(&bench.meanwhile(&mut peer, bench.earph(&["status"])).stdout);
        assert!(status.contains("muted"), "{status}");
        for arguments in [&["resume"][..], &["seek", "10"]] {
            let refused = bench.meanwhile(&mut peer, bench.earph(arguments));
            let refusal = text(&refused.stderr);
            assert_eq!(refused.status.code(), Some(1), "{arguments:?}: {refusal}");
            let message = format!("{} is not supported for a Sendspin stream", arguments[0]);
            assert!(refusal.contains(&message), "{arguments:?}: {refusal}");
        }
        assert_eq!(bench.state()["transport"], "playing");
        // The pause cancels the connection, so the peer has nothing left to answer.
        let pause = bench.earph(&["pause"]).finish();
        assert_eq!(pause.status.code(), Some(0), "{}", text(&pause.stderr));
        assert!(text(&pause.stdout).contains("stopped (a Sendspin stream cannot pause)"));
        let output = player.finish();
        assert_eq!(output.status.code(), Some(0));
        assert!(text(&output.stdout).contains("result   ended"));
        bench.no_engine_remains();
    }
    fn transport_verbs_go_to_the_server_and_stop_stays_local() {
        let bench = Bench::new();
        let (player, mut peer, _) = bench.streaming_with(&["--controller"]);
        assert_eq!(
            *peer.declared_roles(),
            json!(["player@v1", "controller@v1", "metadata@v1", "artwork@v1"])
        );
        let mute = bench.meanwhile(&mut peer, bench.earph(&["mute"]));
        assert_eq!(mute.status.code(), Some(0), "{}", text(&mute.stderr));
        let status = text(&bench.meanwhile(&mut peer, bench.earph(&["status"])).stdout);
        assert!(status.contains("muted"), "{status}");
        // The server has offered no command, so each verb is refused and the stream plays on.
        let verbs = [
            (&["pause"][..], json!({"command":"pause"})),
            (&["resume"], json!({"command":"play"})),
            (&["next"], json!({"command":"next"})),
            (&["previous"], json!({"command":"previous"})),
            (
                &["seek", "1:05"],
                json!({"command":"seek","position_ms":65_000}),
            ),
        ];
        let refused = |peer: &mut peer::PlayerPeer, arguments: &[&str], reason: &str| {
            let refused = bench.meanwhile(peer, bench.earph(arguments));
            let refusal = text(&refused.stderr);
            assert_eq!(refused.status.code(), Some(1), "{arguments:?}: {refusal}");
            assert!(refusal.contains(reason), "{arguments:?}: {refusal}");
        };
        for (arguments, command) in &verbs {
            let reason = format!(
                "the Sendspin server does not offer {} now",
                command["command"]
            );
            refused(&mut peer, arguments, &reason.replace('"', ""));
        }
        assert_eq!(bench.state()["transport"], "playing");
        // The server activates the controller role and offers its commands. Each verb then reaches it.
        peer.activate_roles(json!(["player@v1", "controller@v1"]));
        peer.controller_state(&["play", "pause", "next", "previous", "seek"], Some(90_000));
        bench.serve(&mut peer, "the Engine shows the offer", |state| {
            state["sendspin_playback"]["upstream"]["seek_max_ms"] == 90_000
        });
        for (arguments, command) in &verbs {
            let sent = bench.meanwhile(&mut peer, bench.earph(arguments));
            assert_eq!(sent.status.code(), Some(0), "{}", text(&sent.stderr));
            let name = command["command"].as_str().unwrap();
            let done = format!("queued {name} for the Sendspin server");
            assert!(text(&sent.stdout).contains(&done), "{arguments:?}");
            assert_eq!(peer.await_command(), *command);
        }
        refused(
            &mut peer,
            &["seek", "1:31"],
            "the Sendspin server seeks up to 1:30",
        );
        let status = text(&bench.meanwhile(&mut peer, bench.earph(&["status"])).stdout);
        let takes = "server takes play, pause, next, previous, seek";
        assert!(status.contains(takes), "{status}");
        // No verb ended the session. The stop is local and ends it without the server.
        assert_eq!(bench.state()["source"], "sendspin");
        let stop = bench.earph(&["stop"]).finish();
        assert_eq!(stop.status.code(), Some(0), "{}", text(&stop.stderr));
        let output = player.finish();
        assert_eq!(output.status.code(), Some(0));
        assert!(text(&output.stdout).contains("result   ended"));
        bench.no_engine_remains();
    }
    /// A restored filter graph keeps the Engine muted until a controller activates that graph.
    fn a_refused_unmute_says_why_the_stream_stays_silent() {
        let bench = Bench::new();
        let runtime = bench.directory.join("rt");
        fs::DirBuilder::new()
            .mode(0o700)
            .recursive(true)
            .create(&runtime)
            .unwrap();
        let port = json!({"domain":"pcm","sample_rate_hz":48000,"channels":"stereo",
            "precision":"float64","max_quantum_frames":64});
        let volume = json!({"software_cap_db":0.0,"hardware_cap_db":null});
        let checkpoint = json!({"schema_version":1,"revision":3,
            "queue":{"entries":[],"selected":null,"counter":0},
            "volume_policy":volume,"local_volume_policy":volume,"configured_profile":null,
            "output":null,"profile_catalog":[],"profile_associations":[],
            "graph_intent":{
                "graph":{"schema_version":1,"nodes":[
                    {"id":"input","kind":{"kind":"input"},"format":port},
                    {"id":"output","kind":{"kind":"output"},"format":port}],
                    "edges":[{"from":"input","to":"output","from_port":0,"to_port":0}],"output":"output"},
                "processing":{"kind":"float64","quantization":"round_ties_away_saturate_no_dither"}}});
        let file = runtime.join("queue.json");
        fs::write(&file, checkpoint.to_string()).unwrap();
        fs::set_permissions(&file, fs::Permissions::from_mode(0o600)).unwrap();
        for json in [false, true] {
            let (url, key) = (bench.url(), bench.key.clone());
            let target = ["--server", &url, "--server-key", &key, "--json"];
            let mut player = bench.sendspin(&target[..if json { 5 } else { 4 }]);
            bench.await_connection(&mut player);
            let mut peer = peer::PlayerPeer::accept(&bench.listener);
            peer.activate_player();
            let started = Instant::now();
            peer.serve_until("the refusal persists", || {
                started.elapsed() > Duration::from_secs(4)
            });
            if json {
                // A healed connection keeps its earlier end, which must not explain the later stop.
                peer.close();
                bench.wait("the lost server shows as reconnecting", reconnecting);
                bench.await_connection(&mut player);
                peer = peer::PlayerPeer::accept(&bench.listener);
                peer.activate_player();
                bench.serve(&mut peer, "the player returns", |state| {
                    state["sendspin_playback"]["phase"] == "awaiting_stream"
                });
                assert_eq!(
                    bench.state()["sendspin_playback"]["last_end"],
                    "peer_closed"
                );
            }
            let stop = bench.earph(&["stop"]).finish();
            assert_eq!(stop.status.code(), Some(0), "{}", text(&stop.stderr));
            let output = player.finish();
            let (stdout, stderr) = (text(&output.stdout), text(&output.stderr));
            let shown = if json { &stdout } else { &stderr };
            assert_eq!(
                shown
                    .matches("prepare and activate the configured graph")
                    .count(),
                1,
                "{stdout}{stderr}"
            );
            if json {
                let blocked = stdout
                    .lines()
                    .map(|line| serde_json::from_str::<Value>(line).unwrap())
                    .find(|record| !record["muted_reason"].is_null())
                    .unwrap();
                assert!(blocked["phase"].is_string(), "{blocked}");
                let last: Value = serde_json::from_str(stdout.lines().last().unwrap()).unwrap();
                assert_eq!(last, json!({"phase":"ended","end":null}));
            }
        }
        bench.no_engine_remains();
    }
    fn stop_from_another_terminal_ends_the_command() {
        let bench = Bench::new();
        let (player, _peer, _) = bench.streaming();
        let stop = bench.earph(&["stop"]).finish();
        assert_eq!(stop.status.code(), Some(0), "{}", text(&stop.stderr));
        assert!(text(&stop.stdout).contains("stopped"));
        let output = player.finish();
        assert_eq!(output.status.code(), Some(0));
        assert!(text(&output.stdout).contains("result   ended"));
        bench.no_engine_remains();
    }
    fn an_unavailable_output_names_the_output_recovery() {
        let mut bench = Bench::new();
        bench.endpoint = "unplugged-test-dac".to_owned();
        let output = bench
            .sendspin(&["--server", &bench.url(), "--server-key", &bench.key])
            .finish();
        let reason = text(&output.stderr);
        assert_eq!(output.status.code(), Some(1), "{reason}");
        assert!(reason.contains("DEVICE_UNAVAILABLE"), "{reason}");
        assert!(
            reason.contains("earph devices") && reason.contains("--output"),
            "{reason}"
        );
        bench.no_engine_remains();
    }

    fn a_temporary_status_read_failure_keeps_the_stream_running() {
        let bench = Bench::new();
        let (player, mut peer, _) = bench.streaming();
        let before = bench.state();
        let runtime = bench.directory.join("rt");
        let moved = bench.directory.join("temporarily-moved");
        fs::rename(&runtime, &moved).unwrap();
        let restore = Instant::now() + Duration::from_millis(750);
        peer.serve_until("serve the stream while status is unavailable", || {
            Instant::now() >= restore
        });
        fs::rename(&moved, &runtime).unwrap();
        let after = bench.state();
        assert_eq!(after["owner_id"], before["owner_id"]);
        assert_eq!(after["session_id"], before["session_id"]);
        assert_eq!(after["transport"], "playing");

        // A live command must still handle the listener’s interrupt.
        interrupt(&player);
        let output = player.finish();
        assert_eq!(output.status.code(), Some(130), "{}", text(&output.stderr));
        assert!(text(&output.stdout).contains("result   interrupted"));
        assert!(!text(&output.stdout).contains("the Engine stopped"));
        bench.no_engine_remains();
    }

    fn a_persistent_status_failure_reports_the_local_error() {
        let bench = Bench::new();
        let (player, _peer, _) = bench.streaming();
        let runtime = bench.directory.join("rt");
        let moved = bench.directory.join("temporarily-moved");
        fs::rename(&runtime, &moved).unwrap();
        let output = player.finish();
        fs::rename(&moved, &runtime).unwrap();
        assert_eq!(output.status.code(), Some(3));
        assert!(text(&output.stderr).contains("could not read Sendspin playback status"));
        assert!(!text(&output.stdout).contains("the Engine stopped"));
        bench.no_engine_remains();
    }

    fn interrupt_while_status_is_unavailable_reports_cleanup() {
        let bench = Bench::new();
        let (player, _peer, _) = bench.streaming();
        let runtime = bench.directory.join("rt");
        let moved = bench.directory.join("temporarily-moved");
        fs::rename(&runtime, &moved).unwrap();
        interrupt(&player);
        let output = player.finish();
        fs::rename(&moved, &runtime).unwrap();
        assert_eq!(output.status.code(), Some(130));
        assert!(text(&output.stdout).contains("result   interrupted"));
        assert!(text(&output.stderr).contains("could not confirm Engine shutdown"));
        bench.no_engine_remains();
    }

    fn quit_from_another_terminal_ends_the_command() {
        let bench = Bench::new();
        let (player, _peer, _) = bench.streaming();
        let quit = bench.earph(&["quit"]).finish();
        assert_eq!(quit.status.code(), Some(0), "{}", text(&quit.stderr));
        assert_eq!(text(&quit.stdout).trim(), "Engine shutdown requested");
        let output = player.finish();
        assert_eq!(output.status.code(), Some(0), "{}", text(&output.stderr));
        assert!(text(&output.stdout).contains("result   ended"));
        bench.no_engine_remains();
    }
}
