// ABOUTME: Runs the real `earph` player binary against a private ALSA capture device.
// ABOUTME: Checks finished, refused, failed, stopped, and interrupted playback by exit status and output.
#![cfg(target_os = "linux")]
#[path = "support/alsa_fixture.rs"]
mod alsa_fixture;
use std::{
    ffi::OsStr,
    fs,
    io::Read,
    net::Shutdown,
    os::{
        fd::OwnedFd,
        unix::{fs::DirBuilderExt, net::UnixStream},
    },
    path::PathBuf,
    process::{Child, Command, Output, Stdio},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

struct Bench {
    directory: PathBuf,
    endpoint: String,
    capture: PathBuf,
    pacer: Option<Pacer>,
}
impl Bench {
    /// `paced` drains stereo PCM at playback speed.
    fn new(paced: bool) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let directory = PathBuf::from("/tmp").join(format!(
            "ep-{:x}-{:x}-{:x}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        // The Engine refuses a runtime below a group-writable directory.
        fs::DirBuilder::new()
            .mode(0o700)
            .create(&directory)
            .unwrap();
        let endpoint = alsa_fixture::endpoint(&directory, "earph_capture");
        let capture = directory.join("capture.pcm");
        let bench = Self {
            directory,
            endpoint,
            capture,
            pacer: paced.then(Pacer::start),
        };
        fs::write(
            bench.directory.join("alsa.conf"),
            format!(
                "pcm.null {{ type null }}\npcm.{} {{ type file slave.pcm null file {} format raw }}\n",
                bench.endpoint, bench.alsa_file()
            ),
        )
        .unwrap();
        println!("Player bench artifacts: {}", bench.directory.display());
        bench
    }
    fn alsa_file(&self) -> String {
        if self.pacer.is_some() {
            // ALSA's file plugin accepts an inherited descriptor as an integer.
            "0".into()
        } else {
            format!("\"{}\"", self.capture.display())
        }
    }
    fn command(&self, program: impl AsRef<OsStr>) -> Command {
        let mut command = Command::new(program);
        if let Some(pacer) = &self.pacer {
            command.stdin(OwnedFd::from(pacer.output.try_clone().unwrap()));
        }
        command
    }
    /// Makes ALSA list exactly these outputs. Each writes the bench sink.
    fn list_outputs(&self, names: &[&str]) {
        let mut config = "pcm.null { type null }\n".to_owned();
        for name in names {
            let endpoint = alsa_fixture::endpoint(&self.directory, name);
            config.push_str(&format!(
                "pcm.{endpoint} {{ type file slave.pcm null file {} format raw hint {{ show on description \"Desk {name}\" }} }}\n",
                self.alsa_file()
            ));
        }
        fs::write(self.directory.join("alsa.conf"), config).unwrap();
    }
    fn tone(&self, name: &str, frames: u32) -> PathBuf {
        self.tone_at(name, frames, 1000)
    }
    fn tone_at(&self, name: &str, frames: u32, level: i16) -> PathBuf {
        let mut wav = [
            b"RIFF".as_slice(),
            &(36 + frames * 4).to_le_bytes(),
            b"WAVEfmt ",
            &16u32.to_le_bytes(),
            &1u16.to_le_bytes(),
            &2u16.to_le_bytes(),
            &48000u32.to_le_bytes(),
            &192000u32.to_le_bytes(),
            &4u16.to_le_bytes(),
            &16u16.to_le_bytes(),
            b"data",
            &(frames * 4).to_le_bytes(),
        ]
        .concat();
        for _ in 0..frames {
            wav.extend_from_slice(&level.to_le_bytes());
            wav.extend_from_slice(&(-level).to_le_bytes());
        }
        let path = self.directory.join(name);
        fs::write(&path, wav).unwrap();
        path
    }
    fn earph(&self) -> Command {
        let mut command = self.command(env!("CARGO_BIN_EXE_earph"));
        command
            .env("EARPH_RUNTIME", self.directory.join("rt"))
            .env("ALSA_CONFIG_PATH", self.directory.join("alsa.conf"))
            .env_remove("EARPH_OUTPUT");
        command
    }
    fn run(&self, arguments: &[&str]) -> Output {
        self.earph().args(arguments).output().unwrap()
    }
    fn succeed(&self, command: &str) {
        let output = self.run(&[command]);
        assert_eq!(
            output.status.code(),
            Some(0),
            "{command}: {} {}",
            text(&output.stdout),
            text(&output.stderr)
        );
    }
    fn owner(&self) -> Player {
        let engine = Player(Some(
            self.command(env!("CARGO_BIN_EXE_earph-engine"))
                .args(["owner", "--runtime"])
                .arg(self.directory.join("rt"))
                .env("ALSA_CONFIG_PATH", self.directory.join("alsa.conf"))
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap(),
        ));
        let deadline = Instant::now() + Duration::from_secs(10);
        while self.run(&["status"]).status.code() != Some(0) {
            assert!(Instant::now() < deadline, "the Engine never answered");
            thread::sleep(Duration::from_millis(20));
        }
        engine
    }
    fn spawn(&self, arguments: &[&str]) -> Player {
        Player(Some(
            self.earph()
                .args(arguments)
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap(),
        ))
    }
    /// Waits until another `earph status` reports the wanted transport.
    fn until_status(&self, wanted: &str) {
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            let status = self.run(&["status"]);
            if text(&status.stdout).contains(wanted) {
                return;
            }
            assert!(
                Instant::now() < deadline,
                "status never showed {wanted}: {} {}",
                text(&status.stdout),
                text(&status.stderr)
            );
            thread::sleep(Duration::from_millis(50));
        }
    }
}
/// Drains a private socket at 48 kHz stereo 16-bit speed.
struct Pacer {
    output: UnixStream,
    stop: Arc<AtomicBool>,
    join: Option<thread::JoinHandle<()>>,
}
impl Pacer {
    fn start() -> Self {
        let (mut reader, writer) = UnixStream::pair().unwrap();
        reader.shutdown(Shutdown::Write).unwrap();
        reader.set_nonblocking(true).unwrap();
        // The ALSA file plugin blocks on a full FIFO until the reader frees a whole pipe page.
        // A bounded socket lets the same PCM clock release space in smaller steps.
        rustix::net::sockopt::set_socket_send_buffer_size(&writer, 4096).unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let stopping = stop.clone();
        let join = thread::spawn(move || {
            const TICK_MS: usize = 4;
            let mut buffer = [0; 48 * 2 * 2 * TICK_MS];
            while !stopping.load(Ordering::Acquire) {
                let _ = reader.read(&mut buffer);
                thread::sleep(Duration::from_millis(TICK_MS as u64));
            }
        });
        Self {
            output: writer,
            stop,
            join: Some(join),
        }
    }
}
impl Drop for Pacer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        self.join.take().unwrap().join().unwrap();
    }
}
fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}
/// Ends a spawned player if its test fails before the player exits.
struct Player(Option<Child>);
impl Drop for Player {
    fn drop(&mut self) {
        if let Some(mut child) = self.0.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}
impl Drop for Bench {
    fn drop(&mut self) {
        // Keep artifacts for a failed test. A passing test frees its large sources.
        if !thread::panicking() {
            let _ = fs::remove_dir_all(&self.directory);
        }
    }
}
fn finish(mut player: Player) -> Output {
    let output = player.0.take().unwrap().wait_with_output().unwrap();
    println!("{}{}", text(&output.stdout), text(&output.stderr));
    output
}

#[test]
fn explicit_runtime_works_without_a_home_or_default_runtime() {
    let bench = Bench::new(false);
    let engine = bench.owner();
    let output = bench
        .earph()
        .env_remove("HOME")
        .env_remove("EARPH_RUNTIME")
        .arg("--runtime")
        .arg(bench.directory.join("rt"))
        .arg("status")
        .output()
        .unwrap();
    bench.succeed("quit");
    assert!(finish(engine).status.success());
    assert!(output.status.success(), "{}", text(&output.stderr));
}

#[test]
fn play_sends_every_frame_in_order_then_stops_its_engine() {
    let bench = Bench::new(false);
    let first = bench.tone("first.wav", 24000);
    let second = bench.tone_at("second.wav", 12000, 2000);
    let output = bench.run(&[
        "play",
        first.to_str().unwrap(),
        second.to_str().unwrap(),
        "--output",
        &bench.endpoint,
    ]);
    assert_eq!(
        output.status.code(),
        Some(0),
        "{} {}",
        text(&output.stdout),
        text(&output.stderr)
    );
    let stdout = text(&output.stdout);
    assert!(stdout.contains("result   finished"), "{stdout}");
    let pcm = fs::read(&bench.capture).unwrap();
    assert_eq!(pcm.len(), (24000 + 12000) * 4);
    // The second file is twice as loud, so the capture shows the order.
    let peak = |bytes: &[u8]| {
        bytes
            .as_chunks::<2>()
            .0
            .iter()
            .map(|sample| i16::from_le_bytes(*sample).unsigned_abs())
            .max()
            .unwrap()
    };
    let (first_half, second_half) = pcm.split_at(24000 * 4);
    assert!(peak(first_half) > 0 && peak(second_half) > peak(first_half));
    let status = bench.run(&["status"]);
    assert_eq!(status.status.code(), Some(3));
    assert!(text(&status.stderr).contains("no Engine is running"));
    // The command removed its own entries, so the next run needs no flag.
    let again = bench.run(&["play", first.to_str().unwrap(), "-o", &bench.endpoint]);
    assert_eq!(again.status.code(), Some(0), "{}", text(&again.stderr));
}

#[test]
fn play_without_a_named_output_refuses_and_sends_no_audio() {
    let bench = Bench::new(false);
    let tone = bench.tone("tone.wav", 4800);
    let output = bench.run(&["play", tone.to_str().unwrap()]);
    assert_eq!(output.status.code(), Some(2));
    assert!(text(&output.stderr).contains("--output"));
    assert!(!bench.capture.exists());
}

#[test]
fn play_without_a_named_output_uses_the_only_listed_output() {
    let bench = Bench::new(false);
    let tone = bench.tone("tone.wav", 4800);
    bench.list_outputs(&["only_output"]);
    let output = bench.run(&["play", tone.to_str().unwrap()]);
    assert_eq!(output.status.code(), Some(0), "{}", text(&output.stderr));
    let printed = text(&output.stdout);
    // The line names the output as the device list does, not by its identifier alone.
    assert!(
        printed.contains(&format!(
            "output   Desk only_output  [{}]",
            alsa_fixture::endpoint(&bench.directory, "only_output")
        )),
        "{printed}"
    );
    assert!(
        printed.contains("hint     this volume is quiet"),
        "{printed}"
    );
    assert!(printed.contains("result   finished"), "{printed}");
    assert!(fs::metadata(&bench.capture).unwrap().len() > 0);
}

#[test]
fn play_without_a_named_output_refuses_to_pick_between_several() {
    let bench = Bench::new(false);
    let tone = bench.tone("tone.wav", 4800);
    bench.list_outputs(&["first_output", "second_output"]);
    let output = bench.run(&["play", tone.to_str().unwrap()]);
    assert_eq!(output.status.code(), Some(2));
    let refusal = text(&output.stderr);
    assert!(
        refusal.contains("first_output") && refusal.contains("second_output"),
        "{refusal}"
    );
    assert!(!bench.capture.exists());
}

#[test]
fn unreadable_and_invalid_files_fail_with_distinct_statuses() {
    let bench = Bench::new(false);
    use std::os::unix::{ffi::OsStrExt, fs::symlink};
    let raw_path = bench.directory.join(OsStr::from_bytes(b"track-\xff.wav"));
    fs::write(&raw_path, b"fixture").unwrap();
    let link = bench.directory.join("linked-track.wav");
    symlink(&raw_path, &link).unwrap();
    for path in [&raw_path, &link] {
        let result = bench.earph().arg("play").arg(path).output().unwrap();
        assert_eq!(result.status.code(), Some(2), "{}", text(&result.stderr));
        assert!(text(&result.stderr).contains("UTF-8"));
        assert!(!bench.directory.join("rt").exists());
    }
    let missing = bench.run(&["play", "/nonexistent/earph.wav", "-o", &bench.endpoint]);
    assert_eq!(missing.status.code(), Some(2));
    let garbage = bench.directory.join("garbage.wav");
    fs::write(&garbage, b"this is not audio").unwrap();
    let invalid = bench.run(&["play", garbage.to_str().unwrap(), "-o", &bench.endpoint]);
    assert_eq!(invalid.status.code(), Some(1), "{}", text(&invalid.stderr));
    let message = text(&invalid.stderr);
    assert!(message.contains("garbage.wav"), "{message}");
    assert!(
        message.contains("Try a copy in one of those formats.")
            && message.contains("FORMAT_UNSUPPORTED"),
        "{message}"
    );
    assert!(!bench.capture.exists());
    // A rejected file leaves nothing behind that blocks the next play.
    let tone = bench.tone("tone.wav", 4800);
    let next = bench.run(&["play", tone.to_str().unwrap(), "-o", &bench.endpoint]);
    assert_eq!(next.status.code(), Some(0), "{}", text(&next.stderr));
    let empty = bench.run(&["play", tone.to_str().unwrap(), "--output", ""]);
    assert_eq!(empty.status.code(), Some(2));
}

#[test]
fn later_unreadable_track_names_the_file_and_how_to_recover() {
    let bench = Bench::new(false);
    let first = bench.tone("first.wav", 4800);
    let truncated = bench.directory.join("truncated.wav");
    fs::write(&truncated, b"RI").unwrap();
    let failed = bench.run(&[
        "play",
        first.to_str().unwrap(),
        truncated.to_str().unwrap(),
        "-o",
        &bench.endpoint,
    ]);
    let message = text(&failed.stderr);
    assert_eq!(failed.status.code(), Some(1), "{message}");
    assert!(
        message.contains("truncated.wav") && message.contains("ASSET_INVALID"),
        "{message}"
    );
    assert!(message.contains("try a fresh copy"), "{message}");
}

#[test]
fn another_terminal_can_watch_pause_and_stop_a_running_play() {
    let bench = Bench::new(true);
    let tone = bench.tone("long.wav", 48000 * 60);
    let play = bench.spawn(&[
        "play",
        tone.to_str().unwrap(),
        "-o",
        &bench.endpoint,
        "-v",
        "-50",
    ]);
    bench.until_status("playing");
    let status = text(&bench.run(&["status"]).stdout);
    assert!(
        status.contains("long.wav")
            && status.contains("-50.0 dB")
            && (status.contains("audible estimate 0:") || status.contains("source 0:")),
        "{status}"
    );
    bench.succeed("pause");
    bench.until_status("paused");
    bench.succeed("resume");
    bench.until_status("playing");
    bench.succeed("stop");
    let output = finish(play);
    assert_eq!(output.status.code(), Some(0));
    assert!(text(&output.stdout).contains("result   stopped"));
}

#[test]
fn interrupting_play_stops_audio_and_the_engine() {
    let bench = Bench::new(true);
    let tone = bench.tone("long.wav", 48000 * 60);
    let play = bench.spawn(&["play", tone.to_str().unwrap(), "-o", &bench.endpoint]);
    bench.until_status("playing");
    rustix::process::kill_process(
        rustix::process::Pid::from_child(play.0.as_ref().unwrap()),
        rustix::process::Signal::INT,
    )
    .unwrap();
    let output = finish(play);
    assert_eq!(output.status.code(), Some(130));
    assert!(text(&output.stdout).contains("result   interrupted"));
    assert_eq!(bench.run(&["status"]).status.code(), Some(3));
}

#[test]
fn interrupting_a_replaced_player_leaves_its_successor_playing() {
    let bench = Bench::new(true);
    let engine = bench.owner();
    let old = bench.tone("old.wav", 48000 * 30);
    let new = bench.tone("successor.wav", 48000 * 30);
    let log = bench.directory.join("old-player.log");
    let first = Player(Some(
        bench
            .earph()
            .args(["play", old.to_str().unwrap(), "-o", &bench.endpoint])
            .stdout(fs::File::create(&log).unwrap())
            .spawn()
            .unwrap(),
    ));
    let deadline = Instant::now() + Duration::from_secs(10);
    while !fs::read_to_string(&log)
        .unwrap()
        .lines()
        .any(|line| line.starts_with("track    "))
    {
        assert!(
            Instant::now() < deadline,
            "old player never followed its session"
        );
        thread::sleep(Duration::from_millis(5));
    }
    let pid = rustix::process::Pid::from_child(first.0.as_ref().unwrap());
    rustix::process::kill_process(pid, rustix::process::Signal::STOP).unwrap();
    let second = bench.spawn(&[
        "play",
        new.to_str().unwrap(),
        "-o",
        &bench.endpoint,
        "--replace-queue",
    ]);
    bench.until_status("successor.wav");
    bench.until_status("playing");
    rustix::process::kill_process(pid, rustix::process::Signal::INT).unwrap();
    rustix::process::kill_process(pid, rustix::process::Signal::CONT).unwrap();
    assert_eq!(finish(first).status.code(), Some(130));
    let status = text(&bench.run(&["status"]).stdout);
    assert!(
        status.contains("playing") && status.contains("successor.wav"),
        "{status}"
    );
    bench.succeed("stop");
    assert!(finish(second).status.success());
    bench.succeed("quit");
    assert!(finish(engine).status.success());
}

#[test]
fn devices_lists_outputs_without_a_running_engine() {
    let bench = Bench::new(false);
    let output = bench.run(&["devices"]);
    assert_eq!(output.status.code(), Some(0), "{}", text(&output.stderr));
    assert_eq!(bench.run(&["status"]).status.code(), Some(3));
}

#[test]
fn a_second_play_never_disturbs_running_playback_without_the_replace_flag() {
    let bench = Bench::new(true);
    let long = bench.tone("long.wav", 48000 * 60);
    let short = bench.tone_at("short.wav", 4800, 2000);
    let first = bench.spawn(&["play", long.to_str().unwrap(), "-o", &bench.endpoint]);
    bench.until_status("playing");
    let refused = bench.run(&["play", short.to_str().unwrap(), "-o", &bench.endpoint]);
    assert_eq!(refused.status.code(), Some(2));
    assert!(text(&refused.stderr).contains("--replace-queue"));
    let status = text(&bench.run(&["status"]).stdout);
    assert!(
        status.contains("playing") && status.contains("long.wav"),
        "{status}"
    );
    bench.succeed("stop");
    let output = finish(first);
    assert_eq!(output.status.code(), Some(0));
    assert!(text(&output.stdout).contains("result   stopped"));
    // The first play stopped its own Engine, so the same command now plays.
    let next = bench.run(&["play", short.to_str().unwrap(), "-o", &bench.endpoint]);
    assert_eq!(next.status.code(), Some(0), "{}", text(&next.stderr));
}

#[test]
fn transport_commands_without_playback_say_so() {
    let bench = Bench::new(true);
    let long = bench.tone("long.wav", 48000 * 60);
    let play = bench.spawn(&["play", long.to_str().unwrap(), "-o", &bench.endpoint]);
    bench.until_status("playing");
    bench.succeed("stop");
    // The hosting play may still be shutting its Engine down; either answer is a refusal.
    let pause = bench.run(&["pause"]);
    assert!(
        matches!(pause.status.code(), Some(1 | 3)),
        "{:?}",
        pause.status
    );
    finish(play);
}

#[test]
fn play_uses_a_running_engine_and_replaces_its_playback_only_on_request() {
    let bench = Bench::new(true);
    let long = bench.tone("long.wav", 48000 * 60);
    let short = bench.tone_at("short.wav", 4800, 2000);
    let engine = bench.owner();
    let first = bench.spawn(&["play", long.to_str().unwrap(), "-o", &bench.endpoint]);
    bench.until_status("playing");
    let replaced = bench.run(&[
        "play",
        short.to_str().unwrap(),
        "-o",
        &bench.endpoint,
        "--replace-queue",
    ]);
    assert_eq!(
        replaced.status.code(),
        Some(0),
        "{} {}",
        text(&replaced.stdout),
        text(&replaced.stderr)
    );
    assert!(text(&replaced.stdout).contains("result   finished"));
    // The first play sees its session end, or sees the new session, depending on timing.
    let output = finish(first);
    let stopped =
        output.status.code() == Some(0) && text(&output.stdout).contains("result   stopped");
    let replaced_notice = output.status.code() == Some(1)
        && text(&output.stderr).contains("another controller replaced");
    assert!(stopped || replaced_notice, "{:?}", output.status);
    // Neither play started this Engine, so it keeps running until Quit.
    assert_eq!(bench.run(&["status"]).status.code(), Some(0));
    assert_eq!(bench.run(&["pause"]).status.code(), Some(1));
    bench.succeed("quit");
    assert!(finish(engine).status.success());
}

#[test]
fn seek_moves_running_playback_and_rejects_bad_positions() {
    let bench = Bench::new(true);
    assert_eq!(bench.run(&["seek", "soon"]).status.code(), Some(2));
    let tone = bench.tone("long.wav", 48000 * 120);
    let play = bench.spawn(&["play", tone.to_str().unwrap(), "-o", &bench.endpoint]);
    bench.until_status("playing");
    let seek = bench.run(&["seek", "1:30"]);
    assert_eq!(seek.status.code(), Some(0), "{}", text(&seek.stderr));
    assert!(text(&seek.stdout).contains("1:30"));
    bench.until_status("playing   audible estimate 1:3");
    let past = bench.run(&["seek", "500"]);
    assert_eq!(past.status.code(), Some(1), "{}", text(&past.stderr));
    bench.until_status("playing   audible estimate 1:3");
    bench.succeed("stop");
    assert_eq!(finish(play).status.code(), Some(0));
    assert_eq!(bench.run(&["seek", "10"]).status.code(), Some(3));
}

#[test]
fn play_warns_when_the_volume_is_too_low_to_hear_on_speakers() {
    let bench = Bench::new(false);
    let tone = bench.tone("tone.wav", 4800);
    let quiet = bench.run(&["play", tone.to_str().unwrap(), "-o", &bench.endpoint]);
    assert_eq!(quiet.status.code(), Some(0), "{}", text(&quiet.stderr));
    assert!(
        text(&quiet.stdout).contains("--volume"),
        "{}",
        text(&quiet.stdout)
    );
    let loud = bench.run(&[
        "play",
        tone.to_str().unwrap(),
        "-o",
        &bench.endpoint,
        "-v",
        "-20",
    ]);
    assert_eq!(loud.status.code(), Some(0), "{}", text(&loud.stderr));
    assert!(
        !text(&loud.stdout).contains("--volume"),
        "{}",
        text(&loud.stdout)
    );
}

#[test]
fn status_preserves_the_deadline_when_a_bound_owner_does_not_reply() {
    let bench = Bench::new(false);
    let _owner = earph_engine::EngineOwner::bind(&bench.directory.join("rt")).unwrap();
    let result = bench.run(&["status", "--json"]);
    assert_eq!(result.status.code(), Some(3));
    let error = text(&result.stderr);
    assert!(
        error.contains("local IPC disconnected or exceeded its deadline"),
        "{error}"
    );
    assert!(error.contains("DEVICE_UNAVAILABLE"), "{error}");
}

#[test]
fn competing_play_during_setup_keeps_its_session_gain_and_queue() {
    use std::os::unix::fs::PermissionsExt;
    const CHILD: &str = "EARPH_SETUP_FIXTURE_DIRECTORY";
    if let Some(directory) = std::env::var_os(CHILD) {
        let directory = PathBuf::from(directory);
        let helper =
            earph_engine::DeviceDiscoveryHelper::from_executable(&directory.join("helper"))
                .unwrap();
        earph_engine::EngineOwner::bind(&directory.join("rt"))
            .unwrap()
            .with_device_discovery(helper)
            .serve()
            .unwrap();
        return;
    }

    let bench = Bench::new(true);
    // Hold only the discovery child. The resident owner and its other clients remain live.
    let helper = bench.directory.join("helper");
    fs::write(
        &helper,
        r#"#!/bin/sh
dir=${0%/*}
if test -f "$dir/armed"; then
    > "$dir/reached"
    while ! test -f "$dir/released"; do sleep 0.01; done
fi
exec "$dir/engine" "$@"
"#,
    )
    .unwrap();
    fs::set_permissions(&helper, fs::Permissions::from_mode(0o700)).unwrap();
    std::os::unix::fs::symlink(
        env!("CARGO_BIN_EXE_earph-engine"),
        bench.directory.join("engine"),
    )
    .unwrap();
    let _owner = Player(Some(
        bench
            .command(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "competing_play_during_setup_keeps_its_session_gain_and_queue",
            ])
            .env(CHILD, &bench.directory)
            .env("ALSA_CONFIG_PATH", bench.directory.join("alsa.conf"))
            .stdout(Stdio::null())
            .spawn()
            .unwrap(),
    ));
    bench.until_status("idle");
    let warm = bench.tone("prime.wav", 2400);
    let ready = bench.run(&["play", warm.to_str().unwrap(), "-o", &bench.endpoint]);
    assert!(ready.status.success(), "{}", text(&ready.stderr));
    fs::write(bench.directory.join("armed"), b"").unwrap();
    let losing = bench.tone("losing.wav", 9600);
    let mut first = bench.spawn(&[
        "play",
        losing.to_str().unwrap(),
        "-o",
        &bench.endpoint,
        "--volume",
        "-41",
    ]);
    let deadline = Instant::now() + Duration::from_secs(10);
    while !bench.directory.join("reached").exists() {
        assert!(
            Instant::now() < deadline,
            "player did not reach device discovery"
        );
        thread::sleep(Duration::from_millis(5));
    }
    let first_track = bench.tone("winner.wav", 48000 * 10);
    let last_track = bench.tone("later.wav", 4800);
    let _second = bench.spawn(&[
        "play",
        first_track.to_str().unwrap(),
        last_track.to_str().unwrap(),
        "--volume",
        "-24",
    ]);
    bench.until_status("playing");
    fn read(bench: &Bench, method: &str) -> serde_json::Value {
        let payload = if method == "queue.get" {
            serde_json::json!({"method":method,"offset":0,"limit":64})
        } else {
            serde_json::json!({"method":method})
        };
        static NEXT_READ: AtomicU64 = AtomicU64::new(0);
        let envelope = serde_json::json!({"schema_version":1,"request_id":format!("read-setup-{}", NEXT_READ.fetch_add(1, Ordering::Relaxed)),"zone_id":"main","owner_id":null,"session_id":null,"expected_revision":null,"payload":payload});
        let reply = earph_engine::request(
            &bench.directory.join("rt"),
            &serde_json::to_vec(&envelope).unwrap(),
        )
        .unwrap();
        serde_json::from_slice::<serde_json::Value>(&reply).unwrap()["receipt"]["result"]["value"]
            .clone()
    }
    let winner = read(&bench, "state.get");
    let queue = read(&bench, "queue.get");
    assert_eq!(winner["software_gain_db"], -24.0);
    fs::write(bench.directory.join("released"), b"").unwrap();
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        let state = read(&bench, "state.get");
        assert_eq!(
            state["software_gain_db"], winner["software_gain_db"],
            "a competing setup changed the winner's gain"
        );
        assert_eq!(
            state["session_id"], winner["session_id"],
            "a competing setup replaced the winner"
        );
        if first.0.as_mut().unwrap().try_wait().unwrap().is_some() {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "competing player did not refuse setup"
        );
        thread::sleep(Duration::from_millis(10));
    }
    let refused = first.0.take().unwrap().wait_with_output().unwrap();
    assert_eq!(refused.status.code(), Some(3), "{}", text(&refused.stderr));
    assert!(
        text(&refused.stderr).contains("STALE_REVISION"),
        "{}",
        text(&refused.stderr)
    );
    assert_eq!(read(&bench, "queue.get"), queue);
    assert_eq!(read(&bench, "state.get")["transport"], "playing");
}

#[test]
fn play_replays_one_lost_append_receipt_and_outputs_the_track_once() {
    exercise_append_loss(AppendLoss::Once);
}

#[test]
fn play_stops_and_explains_after_a_second_lost_append_receipt() {
    exercise_append_loss(AppendLoss::Twice);
}

#[test]
fn interrupting_an_unconfirmed_append_stops_recovery() {
    exercise_append_loss(AppendLoss::Interrupted);
}

enum AppendLoss {
    Once,
    Twice,
    Interrupted,
}

fn exercise_append_loss(loss: AppendLoss) {
    use std::io::Write;
    use std::os::unix::{fs::PermissionsExt, net::UnixListener};

    fn frame(peer: &mut UnixStream) -> Vec<u8> {
        peer.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
        let mut header = [0; 4];
        peer.read_exact(&mut header).unwrap();
        let size = u32::from_be_bytes(header);
        assert!((1..=1_048_576).contains(&size));
        let mut bytes = vec![0; size as usize];
        peer.read_exact(&mut bytes).unwrap();
        [header.as_slice(), &bytes].concat()
    }

    let bench = Bench::new(false);
    bench.list_outputs(&["earph_capture"]);
    let owner = bench.owner();
    let song = bench.tone("receipt.wav", 24000);
    let runtime = bench.directory.join("rt");
    let manifest = runtime.join("endpoint.json");
    let original = fs::read(&manifest).unwrap();
    let mut endpoint: serde_json::Value = serde_json::from_slice(&original).unwrap();
    let address = runtime.join(endpoint["socket"].as_str().unwrap());
    let relay_path = runtime.join("o-append.sock");
    let relay = UnixListener::bind(&relay_path).unwrap();
    fs::set_permissions(&relay_path, fs::Permissions::from_mode(0o600)).unwrap();
    relay.set_nonblocking(true).unwrap();
    endpoint["socket"] = "o-append.sock".into();
    fs::write(&manifest, endpoint.to_string()).unwrap();

    let mut player = bench.spawn(&["play", song.to_str().unwrap(), "-o", &bench.endpoint]);
    let mut lost_append = None;
    let mut attempts = 0;
    let deadline = Instant::now() + Duration::from_secs(15);
    while player.0.as_mut().unwrap().try_wait().unwrap().is_none() {
        assert!(Instant::now() < deadline, "player did not finish setup");
        let (mut caller, _) = match relay.accept() {
            Ok(connection) => connection,
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                thread::sleep(Duration::from_millis(2));
                continue;
            }
            Err(error) => panic!("{error}"),
        };
        let request = frame(&mut caller);
        let mut upstream = UnixStream::connect(&address).unwrap();
        upstream.write_all(&request).unwrap();
        let response = frame(&mut upstream);
        let command: serde_json::Value = serde_json::from_slice(&request[4..]).unwrap();
        if command["payload"]["method"] == "queue.append" {
            attempts += 1;
            assert!(attempts <= 2, "replayed an append more than once");
            if let Some((previous, receipt)) = &lost_append {
                assert_eq!(&request, previous);
                assert_eq!(&response, receipt);
                if matches!(loss, AppendLoss::Twice) {
                    continue;
                }
            } else {
                lost_append = Some((request, response));
                if matches!(loss, AppendLoss::Interrupted) {
                    rustix::process::kill_process(
                        rustix::process::Pid::from_child(player.0.as_ref().unwrap()),
                        rustix::process::Signal::INT,
                    )
                    .unwrap();
                    // Wait until the caller abandons its read before releasing the connection.
                    assert_eq!(caller.read(&mut [0]).unwrap(), 0);
                }
                continue;
            }
        }
        caller.write_all(&response).unwrap();
    }
    let output = finish(player);
    fs::write(&manifest, original).unwrap();
    let diagnostic = text(&output.stderr);
    match loss {
        AppendLoss::Once => {
            assert_eq!(attempts, 2, "{diagnostic}");
            assert!(output.status.success(), "{diagnostic}");
            assert_eq!(fs::metadata(&bench.capture).unwrap().len(), 24000 * 4);
        }
        AppendLoss::Twice | AppendLoss::Interrupted => {
            let (expected_attempts, exit) = match loss {
                AppendLoss::Interrupted => (1, 130),
                _ => (2, 3),
            };
            assert_eq!(attempts, expected_attempts, "{diagnostic}");
            assert_eq!(output.status.code(), Some(exit), "{diagnostic}");
            assert!(diagnostic.contains("Check the queue"), "{diagnostic}");
            assert!(!bench.capture.exists());
        }
    }
    bench.succeed("quit");
    assert!(finish(owner).status.success());
}
