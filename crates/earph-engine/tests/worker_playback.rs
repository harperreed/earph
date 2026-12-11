// ABOUTME: Tests reservation, fault, and pause behavior through real private IPC.
// ABOUTME: Uses isolated child processes with generated media and ALSA file-to-null routes.
#![cfg(target_os = "linux")]
#[path = "support/alsa_fixture.rs"]
mod alsa_fixture;
#[allow(dead_code)]
#[path = "../../earph-media/tests/support/dsd.rs"]
mod dsd_containers;
mod support;
use earph_core::{control::*, ids::*};
use earph_engine::{EngineOwner, request};
use serde_json::{Value, json};
use std::{
    cell::Cell,
    fs,
    path::{Path, PathBuf},
    process::Command as Process,
    thread,
    time::{Duration, Instant},
};

fn isolated(name: &str, diagnostic: Option<&str>) -> bool {
    if std::env::var("EARPH_WORKER_TEST_CHILD").as_deref() == Ok(name) {
        return false;
    }
    let directory = earph_test::directory();
    let config = directory.join("alsa.conf");
    let capture = directory.join("capture.pcm");
    let capture_name = alsa_fixture::endpoint(&directory, "capture");
    let reopen_name = alsa_fixture::endpoint(&directory, "reopen");
    let held_name = alsa_fixture::endpoint(&directory, "held");
    let full_name = alsa_fixture::endpoint(&directory, "full");
    // The file device truncates on each open. Without truncation each later open of `reopen`
    // writes its own numbered file, so a test reads the audio of every output open apart.
    fs::write(&config, format!("pcm.null {{ type null }}\npcm.{capture_name} {{ type file slave.pcm null file \"{}\" format raw }}\npcm.{reopen_name} {{ type file slave.pcm null file \"{}\" format raw truncate false }}\npcm.{held_name} {{ type file slave.pcm null file \"{}\" format raw }}\npcm.{full_name} {{ type file slave.pcm null file \"/dev/full\" format raw }}\n", capture.display(), directory.join("open.pcm").display(), directory.join("held.pcm").display())).unwrap();
    let output = Process::new(std::env::current_exe().unwrap())
        .args(["--exact", name, "--nocapture"])
        .env("EARPH_WORKER_TEST_CHILD", name)
        .env("EARPH_WORKER_TEST_ARTIFACTS", &directory)
        .env("ALSA_CONFIG_PATH", config)
        .output()
        .unwrap();
    fs::write(directory.join("test.stdout"), &output.stdout).unwrap();
    fs::write(directory.join("test.stderr"), &output.stderr).unwrap();
    assert!(
        output.status.success(),
        "{} / {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    if let Some(diagnostic) = diagnostic {
        assert!(String::from_utf8_lossy(&output.stderr).contains(diagnostic));
    }
    true
}
fn artifacts() -> PathBuf {
    std::env::var_os("EARPH_WORKER_TEST_ARTIFACTS")
        .unwrap()
        .into()
}
fn wave(path: &Path, rate: u32, frames: usize, origin: usize) -> Vec<u8> {
    wave_bits(path, rate, 24, frames, origin)
}
fn wave_bits(path: &Path, rate: u32, bits: u16, frames: usize, origin: usize) -> Vec<u8> {
    let width = usize::from(bits / 8);
    let mut payload = Vec::new();
    for scalar in origin * 2..(origin + frames) * 2 {
        let value = ((scalar as i64 * 17 + 19) % 16777216 - 8388608) as i32;
        payload.extend(&(value >> (24 - bits)).to_le_bytes()[..width]);
    }
    let mut bytes = Vec::new();
    bytes.extend(b"RIFF");
    bytes.extend((36 + payload.len() as u32).to_le_bytes());
    bytes.extend(b"WAVEfmt ");
    bytes.extend(16_u32.to_le_bytes());
    bytes.extend(1_u16.to_le_bytes());
    bytes.extend(2_u16.to_le_bytes());
    bytes.extend(rate.to_le_bytes());
    bytes.extend((rate * 2 * width as u32).to_le_bytes());
    bytes.extend((2 * width as u16).to_le_bytes());
    bytes.extend(bits.to_le_bytes());
    bytes.extend(b"data");
    bytes.extend((payload.len() as u32).to_le_bytes());
    bytes.extend(&payload);
    fs::write(path, bytes).unwrap();
    payload
}
struct Controller {
    runtime: PathBuf,
    next: Cell<u64>,
}
impl Controller {
    fn id(&self) -> RequestId {
        let n = self.next.get();
        self.next.set(n + 1);
        RequestId::new(format!("worker-{n}")).unwrap()
    }
    fn state(&self) -> Value {
        self.query(Command::State)["receipt"]["result"]["value"].clone()
    }
    fn query(&self, payload: Command) -> Value {
        let command = CommandEnvelope {
            schema_version: 1,
            request_id: self.id(),
            zone_id: ZoneId::new("main").unwrap(),
            owner_id: None,
            session_id: None,
            expected_revision: None,
            payload,
        };
        self.exchange(&command)
    }
    fn send(&self, payload: Command) -> Value {
        let state = self.state();
        let session_id = if matches!(payload, Command::Start { .. }) {
            Some(SessionId::new("native-session").unwrap())
        } else {
            serde_json::from_value(state["session_id"].clone()).unwrap()
        };
        let command = CommandEnvelope {
            schema_version: 1,
            request_id: self.id(),
            zone_id: ZoneId::new("main").unwrap(),
            owner_id: serde_json::from_value(state["owner_id"].clone()).unwrap(),
            session_id,
            expected_revision: state["revision"].as_u64(),
            payload,
        };
        self.exchange(&command)
    }
    fn exchange(&self, command: &CommandEnvelope) -> Value {
        let bytes = serde_json::to_vec(command).unwrap();
        let reply = request(&self.runtime, &bytes).unwrap_or_else(|error| {
            let payload = serde_json::to_value(&command.payload).unwrap();
            let method = payload["method"].as_str().unwrap();
            panic!(
                "{method} {} (expected revision {:?}): {error}",
                command.request_id.as_str(),
                command.expected_revision
            )
        });
        serde_json::from_slice(&reply).unwrap()
    }
    fn apply(&self, payload: Command) {
        let reply = self.send(payload);
        assert_eq!(reply["receipt"]["status"], "applied", "{reply}");
    }
    fn wait(&self, condition: impl Fn(&Value) -> bool) -> Value {
        let deadline = Instant::now() + Duration::from_secs(15);
        loop {
            let state = self.state();
            if condition(&state) {
                return state;
            }
            assert!(Instant::now() < deadline, "{state}");
            thread::sleep(Duration::from_millis(2));
        }
    }
    fn queue(&self) -> Value {
        self.query(Command::QueueGet {
            offset: 0,
            limit: 64,
        })["receipt"]["result"]["value"]
            .clone()
    }
    fn append(&self, path: &Path) {
        self.apply(Command::QueueAppend {
            path: path.to_str().unwrap().into(),
        });
    }
    fn start(&self) {
        let reply = self.send(Command::Start {
            source: SourceKind::LocalFile,
            device_id: DeviceId::new("native").unwrap(),
            takeover: false,
            seekable: true,
        });
        assert_eq!(reply["receipt"]["status"], "accepted", "{reply}");
    }
}
fn host(
    endpoint: &str,
) -> (
    Controller,
    thread::JoinHandle<Result<(), earph_core::EngineError>>,
) {
    host_with_policy(
        endpoint,
        earph_core::safety::FidelityPolicy::StrictPreservation,
    )
}
fn host_with_policy(
    endpoint: &str,
    fidelity: earph_core::safety::FidelityPolicy,
) -> (
    Controller,
    thread::JoinHandle<Result<(), earph_core::EngineError>>,
) {
    let runtime = support::runtime();
    let owner = EngineOwner::bind(&runtime).unwrap();
    let join = thread::spawn(move || owner.serve());
    let controller = Controller {
        runtime,
        next: Cell::new(0),
    };
    controller.apply(serde_json::from_value(json!({"method":"output.select","output":{"backend":"alsa","route":"system","endpoint":alsa_fixture::endpoint(&artifacts(), endpoint),"device_id":"native","profile_id":"native-profile","period_frames":64,"buffer_frames":256,"volume_mode":"fixed","fidelity":fidelity}})).unwrap());
    controller.apply(Command::VolumeSet {
        millidecibels: 0,
        ramp_frames: 0,
    });
    controller.apply(Command::OutputConsent {
        device_id: DeviceId::new("native").unwrap(),
        profile_id: ProfileId::new("native-profile").unwrap(),
    });
    controller.apply(Command::FixedArm {
        device_id: DeviceId::new("native").unwrap(),
        profile_id: ProfileId::new("native-profile").unwrap(),
    });
    (controller, join)
}

#[test]
fn failed_dsd_append_recovers_to_pcm_under_strict_preservation() {
    verify_mixed_recovery(
        "failed_dsd_append_recovers_to_pcm_under_strict_preservation",
        earph_core::safety::FidelityPolicy::StrictPreservation,
    );
}

#[test]
fn failed_dsd_append_recovers_to_pcm_under_compatible_conversion() {
    verify_mixed_recovery(
        "failed_dsd_append_recovers_to_pcm_under_compatible_conversion",
        earph_core::safety::FidelityPolicy::CompatibleConversion,
    );
}

fn verify_mixed_recovery(name: &str, fidelity: earph_core::safety::FidelityPolicy) {
    if isolated(name, None) {
        return;
    }
    let directory = artifacts();
    let dsd = directory.join("first.dff");
    fs::write(&dsd, dsd_containers::dff(&[0x69; 248], 2_822_400)).unwrap();
    let pcm = directory.join("second.wav");
    let expected = wave(&pcm, 48_000, 1_031, 9);
    let (c, join) = host_with_policy("capture", fidelity);
    c.append(&dsd);
    c.start();
    c.wait(|s| s["transport"] == "buffering" && s["dsd_playback"].is_object());
    c.append(&pcm);
    let failed = c.wait(|s| s["transport"] == "failed");
    assert_eq!(failed["error"], "FORMAT_UNSUPPORTED");
    assert_eq!(failed["muted"], true);
    assert_eq!(failed["output_consented"], false);
    let capture = directory.join("capture.pcm");
    assert!(!capture.try_exists().unwrap());

    let queue = c.queue();
    let successor = queue["entries"][1]["id"].clone();
    assert_eq!(queue["entries"][1]["status"]["code"], "FORMAT_UNSUPPORTED");
    c.apply(Command::QueueSelect {
        id: Some(serde_json::from_value(successor.clone()).unwrap()),
    });
    let device_id = DeviceId::new("native").unwrap();
    let profile_id = ProfileId::new("native-profile").unwrap();
    let start = Command::Start {
        source: SourceKind::LocalFile,
        device_id: device_id.clone(),
        takeover: true,
        seekable: true,
    };
    assert_eq!(
        c.send(start.clone())["receipt"]["error"]["code"],
        "SAFETY_POLICY_BLOCKED"
    );
    c.apply(Command::OutputConsent {
        device_id: device_id.clone(),
        profile_id: profile_id.clone(),
    });
    assert_eq!(c.send(start)["receipt"]["status"], "accepted");
    let prepared = c.wait(|s| s["transport"] == "buffering" && s["playback"].is_object());
    assert_eq!(prepared["active_entry_id"], successor);
    assert_eq!(prepared["playback"]["format"]["sample_rate_hz"], 48_000);
    assert!(prepared["dsd_playback"].is_null());
    assert!(
        prepared["epochs"]["session"].as_u64().unwrap()
            > failed["epochs"]["session"].as_u64().unwrap()
    );
    assert_eq!(prepared["muted"], true);
    assert_eq!(
        c.send(Command::Mute { muted: false })["receipt"]["error"]["code"],
        "SAFETY_POLICY_BLOCKED"
    );
    if capture.try_exists().unwrap() {
        assert!(fs::read(&capture).unwrap().is_empty());
    }
    c.apply(Command::FixedArm {
        device_id,
        profile_id,
    });
    c.apply(Command::Mute { muted: false });
    let done = c.wait(|s| s["transport"] == "idle" || s["transport"] == "failed");
    assert!(done["error"].is_null(), "{done}");
    assert_eq!(fs::read(capture).unwrap(), expected);
    assert_eq!(done["playback"]["submitted_frames"], 1_031);
    let events = c.query(Command::EventsGet {
        cursor: Some(earph_core::diagnostics::EventCursor {
            owner_id: serde_json::from_value(done["owner_id"].clone()).unwrap(),
            after_sequence: 0,
        }),
    });
    let history = events["receipt"]["result"]["value"]["report"]["events"]
        .as_array()
        .unwrap();
    let failed_event = history
        .iter()
        .position(|event| {
            event["epochs"] == failed["epochs"]
                && event["transport"] == "failed"
                && event["muted"] == true
        })
        .unwrap();
    assert!(history[failed_event + 1..].iter().any(|event| {
        event["epochs"] == prepared["epochs"]
            && event["transport"] == "buffering"
            && event["muted"] == true
    }));
    let trace = json!({
        "fidelity": fidelity, "events": history, "pcm_format": done["playback"]["backend"]["client_format"],
        "submitted_frames": done["playback"]["submitted_frames"]
    });
    fs::write(
        directory.join("recovery.json"),
        serde_json::to_vec_pretty(&trace).unwrap(),
    )
    .unwrap();
    c.apply(Command::OwnerShutdown);
    join.join().unwrap().unwrap();
}

#[test]
fn generated_dsf_prepares_as_dsd_without_qualifying_or_writing_the_endpoint() {
    if isolated(
        "generated_dsf_prepares_as_dsd_without_qualifying_or_writing_the_endpoint",
        None,
    ) {
        return;
    }
    let directory = artifacts();
    let source = directory.join("typed-source.data");
    fs::write(
        &source,
        dsd_containers::dsf(&[0xa5, 0x5a, 0x69, 0x96], 1, 2_822_400, b""),
    )
    .unwrap();
    let (c, join) = host("capture");
    c.append(&source);
    c.start();
    let state = c.wait(|s| s["transport"] == "buffering" || s["transport"] == "failed");
    let status = Process::new(env!("CARGO_BIN_EXE_earph"))
        .arg("--runtime")
        .arg(&c.runtime)
        .arg("status")
        .output()
        .unwrap();
    let queue = c.queue();
    let unmute = c.send(Command::Mute { muted: false });
    assert_eq!(unmute["receipt"]["status"], "rejected", "{unmute}");
    assert_eq!(unmute["receipt"]["error"]["code"], "SAFETY_POLICY_BLOCKED");
    assert_eq!(
        unmute["receipt"]["error"]["message"],
        "This version of Earph can't play DSD yet."
    );
    let seek = c.send(
        serde_json::from_value(json!({"method":"transport.seek_dsd","position_bits":16})).unwrap(),
    );
    assert_eq!(seek["receipt"]["status"], "accepted", "{seek}");
    let ended = c.wait(|s| s["transport"] == "idle" || s["transport"] == "failed");
    let shutdown = c.send(Command::OwnerShutdown);
    join.join().unwrap().unwrap();
    assert_eq!(shutdown["receipt"]["status"], "applied", "{shutdown}");
    assert_eq!(state["transport"], "buffering", "{state}; queue={queue}");
    assert!(
        status.status.success(),
        "{}",
        String::from_utf8_lossy(&status.stderr)
    );
    let display = String::from_utf8(status.stdout).unwrap();
    assert!(
        display.contains("DSD source 0:00 / 0:00  audible unknown"),
        "{display}"
    );
    assert!(state["playback"].is_null(), "{state}");
    assert_eq!(
        state["dsd_playback"]["source_format"]["bit_rate_hz"],
        2_822_400
    );
    assert_eq!(state["dsd_playback"]["qualification"], "unverified");
    assert_eq!(
        queue["entries"][0]["status"]["state"], "dsd_ready",
        "{queue}"
    );
    assert_eq!(
        ended["dsd_playback"]["completion_basis"], "source_submitted",
        "{ended}"
    );
    assert!(
        fs::read(directory.join("capture.pcm"))
            .unwrap_or_default()
            .is_empty()
    );
}

#[test]
fn friendly_seek_moves_the_muted_dsd_source_in_bits() {
    if isolated("friendly_seek_moves_the_muted_dsd_source_in_bits", None) {
        return;
    }
    let directory = artifacts();
    let source = directory.join("two-seconds.dff");
    let rate = 2_822_400;
    fs::write(
        &source,
        dsd_containers::dff(&vec![0x69; rate as usize / 2], rate),
    )
    .unwrap();
    check_muted_seek(
        &source,
        "dsd_playback",
        "source_position_bits",
        u64::from(rate),
    );
}

#[test]
fn friendly_seek_moves_the_muted_pcm_source_in_frames() {
    if isolated("friendly_seek_moves_the_muted_pcm_source_in_frames", None) {
        return;
    }
    let source = artifacts().join("two-seconds.wav");
    wave(&source, 48_000, 96_000, 0);
    check_muted_seek(&source, "playback", "source_position_frames", 48_000);
}

fn check_muted_seek(source: &Path, kind: &str, position: &str, rate: u64) {
    let directory = artifacts();
    let (controller, owner) = host("capture");
    controller.append(source);
    controller.start();
    controller.wait(|state| state[kind].is_object());
    let seek = |position| {
        Process::new(env!("CARGO_BIN_EXE_earph"))
            .arg("--runtime")
            .arg(&controller.runtime)
            .args(["seek", position])
            .output()
            .unwrap()
    };
    let moved = seek("1");
    assert!(
        moved.status.success(),
        "{}",
        String::from_utf8_lossy(&moved.stderr)
    );
    let at_one = controller.state();
    assert_eq!(at_one[kind][position], rate);
    assert_eq!(at_one["muted"], true);
    if kind == "dsd_playback" {
        assert_eq!(at_one[kind]["total_source_bits"], 2 * rate);
        assert!(at_one[kind]["output"].is_null());
    }
    let beyond = seek("3");
    assert_eq!(beyond.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&beyond.stderr).contains("this file ends at 0:02"));
    assert_eq!(controller.state()["epochs"], at_one["epochs"]);
    controller.send(Command::OwnerShutdown);
    owner.join().unwrap().unwrap();
    let capture = directory.join("capture.pcm");
    if kind == "dsd_playback" {
        assert!(!capture.try_exists().unwrap());
    } else {
        assert_eq!(fs::metadata(capture).unwrap().len(), 0);
    }
}

#[test]
fn muted_dsd_shutdown_accepts_retirement_before_the_owner_exits() {
    if isolated(
        "muted_dsd_shutdown_accepts_retirement_before_the_owner_exits",
        None,
    ) {
        return;
    }
    let directory = artifacts();
    let source = directory.join("source.dff");
    fs::write(
        &source,
        dsd_containers::dff(&[0x69, 0x96, 0xa5, 0x5a], 2_822_400),
    )
    .unwrap();
    let (c, join) = host("capture");
    c.append(&source);
    c.start();
    c.wait(|state| state["dsd_playback"].is_object());
    let reply = c.send(Command::OwnerShutdown);
    join.join().unwrap().unwrap();
    assert_eq!(reply["receipt"]["status"], "accepted", "{reply}");
    assert!(
        fs::read(directory.join("capture.pcm"))
            .unwrap_or_default()
            .is_empty()
    );
}

#[test]
fn exact_software_zero_is_distinct_from_finite_minus_120_db_in_real_signed24_capture() {
    if isolated(
        "exact_software_zero_is_distinct_from_finite_minus_120_db_in_real_signed24_capture",
        None,
    ) {
        return;
    }
    let directory = artifacts();
    let source = directory.join("nonzero-signed24.wav");
    wave(&source, 48000, 4096, 0);
    for zero in [false, true] {
        let (c, join) = host("capture");
        c.apply(serde_json::from_value(json!({"method":"output.select","output":{"backend":"alsa","route":"system","endpoint":alsa_fixture::endpoint(&directory, "capture"),"device_id":"native","profile_id":"native-profile","period_frames":64,"buffer_frames":256,"volume_mode":"software","fidelity":"compatible_conversion"}})).unwrap());
        c.apply(Command::OutputConsent {
            device_id: DeviceId::new("native").unwrap(),
            profile_id: ProfileId::new("native-profile").unwrap(),
        });
        c.apply(Command::VolumeSet {
            millidecibels: -120000,
            ramp_frames: 0,
        });
        if zero {
            c.apply(Command::VolumeSilence);
        }
        c.append(&source);
        c.start();
        c.wait(|state| state["transport"] == "buffering");
        c.apply(Command::Mute { muted: false });
        let state = c.wait(|state| state["transport"] == "idle" || state["transport"] == "failed");
        assert!(state["error"].is_null(), "{state}");
        assert_eq!(state["software_gain_zero"], zero);
        assert_eq!(state["software_gain_db"], -120.0);
        assert_eq!(state["playback"]["source_position_frames"], 4096);
        let captured = fs::read(directory.join("capture.pcm")).unwrap();
        assert_eq!(captured.len(), 4096 * 6);
        assert_eq!(captured.iter().all(|sample| *sample == 0), zero);
        fs::write(
            directory.join(if zero {
                "exact-zero.pcm"
            } else {
                "finite-minus120.pcm"
            }),
            captured,
        )
        .unwrap();
        c.apply(Command::OwnerShutdown);
        join.join().unwrap().unwrap();
    }
}

#[test]
fn factory_defaults_reaches_the_live_worker_before_finite_playback_resumes() {
    if isolated(
        "factory_defaults_reaches_the_live_worker_before_finite_playback_resumes",
        None,
    ) {
        return;
    }
    let directory = artifacts();
    let source = directory.join("factory-source.wav");
    let original = wave(&source, 48000, 300000, 0);
    let (c, join) = host("capture");
    c.apply(serde_json::from_value(json!({"method":"output.select","output":{"backend":"alsa","route":"system","endpoint":alsa_fixture::endpoint(&directory, "capture"),"device_id":"native","profile_id":"native-profile","period_frames":64,"buffer_frames":256,"volume_mode":"software","fidelity":"compatible_conversion"}})).unwrap());
    c.apply(Command::OutputConsent {
        device_id: DeviceId::new("native").unwrap(),
        profile_id: ProfileId::new("native-profile").unwrap(),
    });
    c.append(&source);
    c.start();
    c.wait(|state| state["transport"] == "buffering");
    c.apply(Command::Mute { muted: false });
    c.wait(|state| {
        state["transport"] == "playing"
            && state["playback"]["submitted_frames"].as_u64().unwrap_or(0) > 0
    });
    let before = c.state();
    c.apply(Command::VolumeFactoryDefaults);
    let muted = c.wait(|state| state["transport"] == "buffering" && state["muted"] == true);
    assert_eq!(muted["software_gain_db"], -40.0);
    assert_eq!(muted["software_gain_zero"], false);
    assert_eq!(muted["source"], before["source"]);
    assert_eq!(muted["session_id"], before["session_id"]);
    assert_eq!(muted["output_consented"], before["output_consented"]);
    let capture = directory.join("capture.pcm");
    let prefix = fs::read(&capture).unwrap();
    assert!(!prefix.is_empty() && prefix.len() < original.len());
    assert_eq!(prefix, original[..prefix.len()]);
    c.apply(Command::Mute { muted: false });
    let done = c.wait(|state| state["transport"] == "idle" || state["transport"] == "failed");
    assert!(done["error"].is_null(), "{done}");
    let captured = fs::read(capture).unwrap();
    assert_eq!(captured.len(), original.len());
    assert_eq!(captured[..prefix.len()], prefix);
    for (actual, raw) in captured[prefix.len()..]
        .as_chunks::<3>()
        .0
        .iter()
        .zip(original[prefix.len()..].as_chunks::<3>().0)
    {
        let mut bytes = [0_u8; 4];
        bytes[..3].copy_from_slice(raw);
        bytes[3] = if raw[2] & 0x80 == 0 { 0 } else { 255 };
        let attenuated = (f64::from(i32::from_le_bytes(bytes)) * 0.01).round() as i32;
        assert_eq!(actual, &attenuated.to_le_bytes()[..3]);
    }
    c.apply(Command::OwnerShutdown);
    join.join().unwrap().unwrap();
}

/// Returns what each open of the `reopen` device captured, in open order.
fn opens(directory: &Path) -> Vec<Vec<u8>> {
    let mut captures = vec![fs::read(directory.join("open.pcm")).unwrap()];
    while let Ok(next) = fs::read(directory.join(format!("open.pcm.{:04}", captures.len()))) {
        captures.push(next);
    }
    captures
}
/// Plays the queue from its first entry and returns the final state.
fn play_through(c: &Controller, sources: &[&Path]) -> Value {
    for source in sources {
        c.append(source);
    }
    c.start();
    c.wait(|state| state["transport"] == "buffering");
    c.apply(Command::Mute { muted: false });
    c.wait(|state| state["transport"] == "idle" || state["transport"] == "failed")
}

#[test]
fn a_rate_change_reconfigures_the_output_and_plays_both_tracks_exactly() {
    if isolated(
        "a_rate_change_reconfigures_the_output_and_plays_both_tracks_exactly",
        None,
    ) {
        return;
    }
    let directory = artifacts();
    let sources = [
        directory.join("first.wav"),
        directory.join("joined.wav"),
        directory.join("other.wav"),
    ];
    let joined = [
        wave(&sources[0], 44100, 500, 0),
        wave(&sources[1], 44100, 333, 500),
    ]
    .concat();
    let changed = wave(&sources[2], 48000, 700, 833);
    let (c, join) = host("reopen");
    let state = play_through(&c, &[&sources[0], &sources[1], &sources[2]]);
    assert!(state["error"].is_null(), "{state}");
    // Two opens: the 44.1 kHz tracks join on the first output, and neither output gains a frame.
    assert_eq!(opens(&directory), [joined, changed]);
    assert_eq!(
        state["playback"]["backend"]["client_format"]["sample_rate_hz"].as_f64(),
        Some(48000.0)
    );
    assert_eq!(state["playback"]["submitted_frames"], 700, "{state}");
    assert_eq!(state["playback"]["source_position_frames"], 700);
    let queue = c.queue();
    assert_eq!(
        state["playback"]["source_entry_id"],
        queue["entries"][2]["id"]
    );
    let events = c.query(Command::EventsGet {
        cursor: Some(earph_core::diagnostics::EventCursor {
            owner_id: serde_json::from_value(state["owner_id"].clone()).unwrap(),
            after_sequence: 0,
        }),
    });
    let mut transports: Vec<_> = events["receipt"]["result"]["value"]["report"]["events"]
        .as_array()
        .unwrap()
        .iter()
        .map(|event| {
            (
                event["transport"].as_str().unwrap(),
                event["muted"] == true,
                event["epochs"]["stream"].as_u64().unwrap(),
            )
        })
        .collect();
    // Events that keep the transport, such as a reservation, repeat its state.
    transports.dedup();
    let change = transports
        .iter()
        .position(|event| event.0 == "reconfiguring")
        .unwrap_or_else(|| panic!("{events}"));
    assert_eq!(
        transports[change - 1..change + 3],
        [
            ("playing", false, 0),
            ("reconfiguring", false, 1),
            ("buffering", false, 1),
            ("playing", false, 1)
        ],
        "{events}"
    );
    // The same-format join before the reopen and the playback after it advance no epoch.
    let playing = transports.iter().filter(|event| event.0 == "playing");
    assert_eq!(playing.count(), 2, "{events}");
    let reopens = transports.iter().filter(|event| event.0 == "reconfiguring");
    assert_eq!(reopens.count(), 1, "{events}");
    c.apply(Command::OwnerShutdown);
    join.join().unwrap().unwrap();
}

/// Holds the worker in the reopen for a format change, applies `control`, then lets it finish.
fn control_during_a_reopen(control: &str) {
    let directory = artifacts();
    let (first, other) = (directory.join("first.wav"), directory.join("other.wav"));
    let played = wave(&first, 44100, 500, 0);
    let expected = wave(&other, 48000, 500, 500);
    let (c, join) = host("held");
    c.append(&first);
    c.append(&other);
    c.start();
    c.wait(|state| state["transport"] == "buffering");
    // The open output keeps its file under another name. The next open meets a FIFO with no
    // reader and blocks there until this test opens one.
    let held = directory.join("held.pcm");
    fs::hard_link(&held, directory.join("first.pcm")).unwrap();
    let fifo = directory.join("fifo");
    rustix::fs::mkfifoat(rustix::fs::CWD, &fifo, rustix::fs::Mode::RWXU).unwrap();
    fs::rename(fifo, &held).unwrap();
    c.apply(Command::Mute { muted: false });
    let closed = c.wait(|state| state["transport"] == "reconfiguring");
    assert_eq!(fs::read(directory.join("first.pcm")).unwrap(), played);
    // The closed output's counters leave with its epoch.
    assert_eq!(closed["epochs"]["stream"], 1, "{closed}");
    assert!(closed["playback"].is_null(), "{closed}");
    assert!(closed["audible_position_frames"].is_null(), "{closed}");
    match control {
        "pause" => c.apply(Command::Pause),
        "mute" => c.apply(Command::Mute { muted: true }),
        _ => {
            let seek = c.send(Command::Seek { position_frames: 1 });
            assert_eq!(seek["receipt"]["status"], "rejected", "{seek}");
            assert_eq!(seek["receipt"]["error"]["code"], "CAPABILITY_UNSUPPORTED");
        }
    }
    let mut reader = fs::File::open(&held).unwrap();
    if control != "seek" {
        // The control holds the new track at its start, in the epoch of the new output.
        let settled = c.wait(|state| {
            !state["playback"].is_null()
                && state["transport"]
                    == if control == "pause" {
                        "paused"
                    } else {
                        "buffering"
                    }
        });
        assert_eq!(settled["epochs"]["stream"], 1, "{settled}");
        assert_eq!(settled["playback"]["submitted_frames"], 0, "{settled}");
        assert_eq!(settled["playback"]["source_position_frames"], 0);
        assert_eq!(settled["playback"]["format"]["sample_rate_hz"], 48000);
        assert_eq!(settled["muted"], control == "mute");
        assert_eq!(settled["active_entry_id"], c.queue()["entries"][1]["id"]);
        if control == "pause" {
            assert_eq!(c.send(Command::Resume)["receipt"]["status"], "accepted");
        } else {
            c.apply(Command::Mute { muted: false });
        }
    }
    let done = c.wait(|state| state["transport"] == "idle" || state["transport"] == "failed");
    assert!(done["error"].is_null(), "{done}");
    assert_eq!(done["playback"]["submitted_frames"], 500, "{done}");
    c.apply(Command::OwnerShutdown);
    join.join().unwrap().unwrap();
    let mut captured = Vec::new();
    std::io::Read::read_to_end(&mut reader, &mut captured).unwrap();
    assert_eq!(captured, expected);
}

#[test]
fn a_pause_during_a_reopen_holds_the_new_track_in_the_new_epoch() {
    if !isolated(
        "a_pause_during_a_reopen_holds_the_new_track_in_the_new_epoch",
        None,
    ) {
        control_during_a_reopen("pause");
    }
}

#[test]
fn a_mute_during_a_reopen_holds_the_new_track_in_the_new_epoch() {
    if !isolated(
        "a_mute_during_a_reopen_holds_the_new_track_in_the_new_epoch",
        None,
    ) {
        control_during_a_reopen("mute");
    }
}

#[test]
fn a_seek_during_a_reopen_is_refused_and_the_queue_continues() {
    if !isolated(
        "a_seek_during_a_reopen_is_refused_and_the_queue_continues",
        None,
    ) {
        control_during_a_reopen("seek");
    }
}

#[test]
fn a_sample_width_change_reconfigures_the_output_and_plays_both_tracks_exactly() {
    if isolated(
        "a_sample_width_change_reconfigures_the_output_and_plays_both_tracks_exactly",
        None,
    ) {
        return;
    }
    let directory = artifacts();
    let (narrow, wide) = (directory.join("narrow.wav"), directory.join("wide.wav"));
    let expected = [
        wave_bits(&narrow, 48000, 16, 500, 0),
        wave(&wide, 48000, 500, 500),
    ];
    let (c, join) = host("reopen");
    let state = play_through(&c, &[&narrow, &wide]);
    assert!(state["error"].is_null(), "{state}");
    assert_eq!(opens(&directory), expected);
    assert_eq!(
        state["playback"]["backend"]["client_format"]["representation"],
        "signed24"
    );
    c.apply(Command::OwnerShutdown);
    join.join().unwrap().unwrap();
}

#[test]
fn the_software_level_survives_an_output_reconfiguration() {
    if isolated(
        "the_software_level_survives_an_output_reconfiguration",
        None,
    ) {
        return;
    }
    let directory = artifacts();
    let (first, other) = (directory.join("first.wav"), directory.join("other.wav"));
    let original = [wave(&first, 44100, 500, 0), wave(&other, 48000, 500, 500)].concat();
    let (c, join) = host("reopen");
    c.apply(serde_json::from_value(json!({"method":"output.select","output":{"backend":"alsa","route":"system","endpoint":alsa_fixture::endpoint(&directory, "reopen"),"device_id":"native","profile_id":"native-profile","period_frames":64,"buffer_frames":256,"volume_mode":"software","fidelity":"compatible_conversion"}})).unwrap());
    c.apply(Command::OutputConsent {
        device_id: DeviceId::new("native").unwrap(),
        profile_id: ProfileId::new("native-profile").unwrap(),
    });
    c.apply(Command::VolumeSet {
        millidecibels: -40000,
        ramp_frames: 0,
    });
    let state = play_through(&c, &[&first, &other]);
    assert!(state["error"].is_null(), "{state}");
    assert_eq!(state["software_gain_db"], -40.0);
    let captured = opens(&directory).concat();
    assert_eq!(captured.len(), original.len());
    for (actual, raw) in captured
        .as_chunks::<3>()
        .0
        .iter()
        .zip(original.as_chunks::<3>().0)
    {
        let extension = if raw[2] & 0x80 == 0 { 0 } else { 255 };
        let source = i32::from_le_bytes([raw[0], raw[1], raw[2], extension]);
        let attenuated = (f64::from(source) * 0.01).round() as i32;
        assert_eq!(actual, &attenuated.to_le_bytes()[..3]);
    }
    c.apply(Command::OwnerShutdown);
    join.join().unwrap().unwrap();
}

#[test]
fn a_failed_reopen_refuses_only_the_changed_track_and_leaves_no_output_open() {
    if isolated(
        "a_failed_reopen_refuses_only_the_changed_track_and_leaves_no_output_open",
        None,
    ) {
        return;
    }
    let directory = artifacts();
    let (first, other) = (directory.join("first.wav"), directory.join("other.wav"));
    let expected = wave(&first, 44100, 500, 0);
    wave(&other, 48000, 500, 500);
    let (c, join) = host("reopen");
    c.append(&first);
    c.append(&other);
    c.start();
    c.wait(|state| state["transport"] == "buffering");
    // The first output is open. The device goes away before the next open.
    let replacement = directory.join("alsa.conf.next");
    fs::write(&replacement, "pcm.null { type null }\n").unwrap();
    fs::rename(replacement, directory.join("alsa.conf")).unwrap();
    c.apply(Command::Mute { muted: false });
    let state = c.wait(|state| state["transport"] == "idle" || state["transport"] == "failed");
    assert_eq!(state["transport"], "failed", "{state}");
    assert_eq!(state["error"], "DEVICE_UNAVAILABLE", "{state}");
    assert_eq!(state["muted"], true);
    assert_eq!(state["output_consented"], false);
    let queue = c.queue();
    assert_eq!(queue["entries"][0]["status"]["state"], "ready", "{queue}");
    assert_eq!(queue["entries"][1]["status"]["code"], "DEVICE_UNAVAILABLE");
    assert_eq!(opens(&directory), [expected]);
    c.apply(Command::OwnerShutdown);
    join.join().unwrap().unwrap();
}

#[test]
fn a_bad_later_entry_fails_at_its_turn_after_the_earlier_track_plays_completely() {
    if isolated(
        "a_bad_later_entry_fails_at_its_turn_after_the_earlier_track_plays_completely",
        None,
    ) {
        return;
    }
    let directory = artifacts();
    let (first, broken) = (directory.join("first.wav"), directory.join("broken.wav"));
    let expected = wave(&first, 48000, 500, 0);
    fs::write(&broken, b"RIFF this is no audio file").unwrap();
    let (c, join) = host("capture");
    let state = play_through(&c, &[&first, &broken]);
    assert_eq!(state["transport"], "failed", "{state}");
    let queue = c.queue();
    assert_eq!(queue["entries"][0]["status"]["state"], "ready", "{queue}");
    assert_eq!(queue["entries"][1]["status"]["state"], "failed", "{queue}");
    assert_eq!(queue["entries"][1]["status"]["code"], state["error"]);
    assert_eq!(fs::read(directory.join("capture.pcm")).unwrap(), expected);
    c.apply(Command::OwnerShutdown);
    join.join().unwrap().unwrap();
}

#[test]
fn reserved_next_is_protected_and_farther_reorder_changes_the_actual_capture() {
    if isolated(
        "reserved_next_is_protected_and_farther_reorder_changes_the_actual_capture",
        None,
    ) {
        return;
    }
    let directory = artifacts();
    let (c, join) = host("capture");
    let mut payloads = Vec::new();
    for i in 0..4 {
        let path = directory.join(format!("track-{i}.wav"));
        payloads.push(wave(&path, 48000, 127 + i, i * 1000));
        c.append(&path);
    }
    c.start();
    c.wait(|state| state["transport"] == "buffering");
    let queue = c.queue();
    let next: QueueEntryId = serde_json::from_value(queue["entries"][1]["id"].clone()).unwrap();
    assert_eq!(
        c.state()["reserved_next_entry_id"],
        queue["entries"][1]["id"]
    );
    let reply = c.send(Command::QueueRemove { id: next });
    assert_eq!(reply["receipt"]["error"]["code"], "SOURCE_BUSY");
    let farther = serde_json::from_value(queue["entries"][3]["id"].clone()).unwrap();
    c.apply(Command::QueueMove {
        id: farther,
        new_index: 2,
    });
    c.apply(Command::Mute { muted: false });
    let state = c.wait(|state| state["transport"] == "idle" || state["transport"] == "failed");
    assert!(state["error"].is_null(), "{state}");
    assert_eq!(
        state["playback"]["backend"]["client_format"]["representation"],
        "signed24"
    );
    assert_eq!(
        state["playback"]["backend"]["client_format"]["sample_rate_hz"].as_f64(),
        Some(48000.0)
    );
    assert!(state["playback"]["backend"]["device_format"].is_null());
    assert_eq!(state["playback"]["backend"]["preservation"], "unverified");
    let expected = [
        payloads[0].as_slice(),
        payloads[1].as_slice(),
        payloads[3].as_slice(),
        payloads[2].as_slice(),
    ]
    .concat();
    assert_eq!(fs::read(directory.join("capture.pcm")).unwrap(), expected);
    let first = serde_json::from_value(queue["entries"][0]["id"].clone()).unwrap();
    c.apply(Command::QueueRemove { id: first });
    c.apply(Command::OwnerShutdown);
    join.join().unwrap().unwrap();
}

#[test]
fn native_write_failure_stops_the_worker_and_revokes_output_consent() {
    if isolated(
        "native_write_failure_stops_the_worker_and_revokes_output_consent",
        Some("write failed"),
    ) {
        return;
    }
    let directory = artifacts();
    let source = directory.join("source.wav");
    wave(&source, 48000, 8199, 0);
    let (c, join) = host("full");
    c.append(&source);
    c.start();
    c.wait(|state| state["transport"] == "buffering");
    c.apply(Command::Mute { muted: false });
    let state = c.wait(|state| state["transport"] == "failed");
    assert_eq!(state["error"], "OUTPUT_FAULT");
    assert!(state["playback"]["consumed_frames"].is_null(), "{state}");
    assert!(
        state["playback"]["backend_delay_frames"].is_null(),
        "{state}"
    );
    assert_eq!(state["output_consented"], false);
    assert_eq!(state["muted"], true);
    let reply = c.send(Command::Mute { muted: false });
    assert_eq!(reply["receipt"]["error"]["code"], "SAFETY_POLICY_BLOCKED");
    c.apply(Command::OwnerShutdown);
    join.join().unwrap().unwrap();
}

#[test]
fn pause_of_running_output_resumes_from_its_real_consumed_cursor() {
    if isolated(
        "pause_of_running_output_resumes_from_its_real_consumed_cursor",
        None,
    ) {
        return;
    }
    let directory = artifacts();
    let source = directory.join("source.wav");
    let original = wave(&source, 48000, 300000, 0);
    let (c, join) = host("capture");
    c.append(&source);
    c.start();
    c.wait(|state| state["transport"] == "buffering");
    c.apply(Command::Mute { muted: false });
    c.wait(|state| {
        state["transport"] == "playing"
            && state["playback"]["submitted_frames"].as_u64().unwrap_or(0) > 0
    });
    let pause = c.send(Command::Pause);
    assert_eq!(pause["receipt"]["status"], "accepted", "{pause}");
    let paused = c.wait(|state| state["transport"] == "paused" && state["operation"].is_null());
    let cursor = paused["playback"]["audible_source_position_frames"]
        .as_u64()
        .unwrap();
    assert!(cursor > 0 && cursor < 300000, "{paused}");
    assert_eq!(paused["playback"]["consumed_frames"], 0);
    assert_eq!(
        paused["playback"]["consumption_basis"],
        "alsa_client_estimate"
    );
    thread::sleep(Duration::from_millis(10));
    assert_eq!(
        c.state()["playback"]["audible_source_position_frames"],
        cursor
    );
    let resumed = c.send(Command::Resume);
    assert_eq!(resumed["receipt"]["status"], "accepted");
    let state = c.wait(|state| state["transport"] == "idle" || state["transport"] == "failed");
    assert!(state["error"].is_null(), "{state}");
    assert_eq!(fs::read(directory.join("capture.pcm")).unwrap(), original);
    c.apply(Command::OwnerShutdown);
    join.join().unwrap().unwrap();
}

#[test]
fn seeking_to_eof_finishes_without_emitting_a_replacement_frame() {
    if isolated(
        "seeking_to_eof_finishes_without_emitting_a_replacement_frame",
        None,
    ) {
        return;
    }
    let directory = artifacts();
    let source = directory.join("source.wav");
    wave(&source, 48000, 64, 0);
    let (c, join) = host("capture");
    c.append(&source);
    c.start();
    c.wait(|state| state["transport"] == "buffering");
    assert_eq!(c.send(Command::Pause)["receipt"]["status"], "accepted");
    c.wait(|state| state["transport"] == "paused" && state["operation"].is_null());
    assert_eq!(
        c.send(Command::Seek {
            position_frames: 64
        })["receipt"]["status"],
        "accepted"
    );
    c.wait(|state| state["transport"] == "paused" && state["operation"].is_null());
    c.apply(Command::Mute { muted: false });
    assert_eq!(c.send(Command::Resume)["receipt"]["status"], "accepted");
    let state = c.wait(|state| state["transport"] == "idle" || state["transport"] == "failed");
    assert!(state["error"].is_null(), "{state}");
    assert_eq!(state["playback"]["submitted_frames"], 0);
    assert!(fs::read(directory.join("capture.pcm")).unwrap().is_empty());
    c.apply(Command::OwnerShutdown);
    join.join().unwrap().unwrap();
}

#[test]
fn stopping_running_output_waits_for_native_close_and_preserves_the_written_prefix() {
    if isolated(
        "stopping_running_output_waits_for_native_close_and_preserves_the_written_prefix",
        None,
    ) {
        return;
    }
    let directory = artifacts();
    let source = directory.join("source.wav");
    let original = wave(&source, 48000, 300000, 0);
    let (c, join) = host("capture");
    c.append(&source);
    c.start();
    c.wait(|state| state["transport"] == "buffering");
    c.apply(Command::Mute { muted: false });
    c.wait(|state| state["transport"] == "playing");
    let stop = c.send(Command::Stop);
    assert_eq!(stop["receipt"]["status"], "accepted", "{stop}");
    let stopped = c.wait(|state| state["transport"] == "idle" && state["operation"].is_null());
    let frames = stopped["playback"]["submitted_frames"].as_u64().unwrap() as usize;
    let capture = directory.join("capture.pcm");
    let bytes = fs::read(&capture).unwrap();
    assert_eq!(bytes.len(), frames * 6);
    assert_eq!(bytes, original[..frames * 6]);
    assert!(frames > 0 && frames < 300000);
    thread::sleep(Duration::from_millis(10));
    assert_eq!(fs::read(capture).unwrap(), bytes);
    let first = serde_json::from_value(c.queue()["entries"][0]["id"].clone()).unwrap();
    c.apply(Command::QueueRemove { id: first });
    c.apply(Command::OwnerShutdown);
    join.join().unwrap().unwrap();
}

#[test]
fn cli_reports_the_owners_dsd_refusal_after_preparation() {
    if isolated("cli_reports_the_owners_dsd_refusal_after_preparation", None) {
        return;
    }
    let directory = artifacts();
    let song = directory.join("typed-source.data");
    fs::write(
        &song,
        dsd_containers::dsf(&[0xa5, 0x5a, 0x69, 0x96], 1, 2_822_400, b""),
    )
    .unwrap();
    let (owner, join) = host("capture");
    let result = Process::new(env!("CARGO_BIN_EXE_earph"))
        .arg("--runtime")
        .arg(&owner.runtime)
        .arg("play")
        .arg(song)
        .env_remove("EARPH_OUTPUT")
        .output()
        .unwrap();
    assert_eq!(result.status.code(), Some(3));
    let message = String::from_utf8(result.stderr).unwrap();
    assert!(message.contains("SAFETY_POLICY_BLOCKED"), "{message}");
    assert!(
        message.contains(earph_core::dop::DSD_PLAYBACK_UNAVAILABLE.message),
        "{message}"
    );
    assert_eq!(owner.queue()["total"], 0);
    assert!(!directory.join("capture.pcm").exists());
    owner.apply(Command::OwnerShutdown);
    join.join().unwrap().unwrap();
}
