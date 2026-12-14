// ABOUTME: Runs `earph sendspin` as a player against the pinned Python Sendspin peer.
// ABOUTME: Checks the handshake, the declared player state, the exact capture, a clear, two stream ends, and status.
use super::{
    linux::{Bench, Player, text},
    pairing::Reaped,
    peer,
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use serde_json::{Value, json};
use std::{
    fs,
    io::{BufRead, BufReader, Lines, Write},
    process::{ChildStdin, ChildStdout, Command, Stdio},
};

/// The silence that leads each played pattern, so a gain ramp never touches the pattern.
const PREAMBLE_FRAMES: u64 = 4800;
/// The head start that the server gives each played pattern.
const LEAD_US: i64 = 300_000;

/// The pinned Python peer as a server: line commands in, one JSON stage per line out.
struct Server {
    child: Reaped,
    commands: Option<ChildStdin>,
    stages: Lines<BufReader<ChildStdout>>,
}
impl Server {
    fn stage(&mut self, name: &str) -> Value {
        let line = self.stages.next().expect("the Python peer ended early");
        let value: Value = serde_json::from_str(&line.unwrap()).unwrap();
        assert_eq!(value["stage"], name, "inspect python-stderr.log");
        value
    }
    /// Sends one command and returns the stage that confirms it.
    fn command(&mut self, command: Value, confirmed: &str) -> Value {
        let commands = self.commands.as_mut().unwrap();
        writeln!(commands, "{command}").unwrap();
        commands.flush().unwrap();
        self.stage(confirmed)
    }
    /// Sends silence and then one pattern, stamped `lead_us` ahead on the server clock.
    fn audio(&mut self, first_frame: u16, frames: u16, preamble_frames: u64, lead_us: i64) {
        let sent = self.command(
            json!({"command":"audio","first_frame":first_frame,"frames":frames,
                "preamble_frames":preamble_frames,"lead_us":lead_us}),
            "sent",
        );
        assert_eq!(sent["frames"], preamble_frames + u64::from(frames));
    }
}

/// The frames of the pattern that the Python peer sends for the same range.
fn pattern(first_frame: u16, frames: u16) -> Vec<u8> {
    (first_frame..first_frame + frames)
        .flat_map(|frame| {
            let left = (frame + 1).to_le_bytes();
            let right = (!frame).to_le_bytes();
            [left[0], left[1], right[0], right[1]]
        })
        .collect()
}
/// The frames that the output accepted from received chunks: no idle silence and no scheduler silence.
fn audio_frames(state: &Value) -> u64 {
    let playback = &state["sendspin_playback"];
    let count = |value: &Value| value.as_u64().unwrap();
    count(&playback["submitted_frames"])
        - count(&playback["timing"]["idle_silence_frames"])
        - count(&playback["timing"]["inserted_silence_frames"])
}
fn status(bench: &Bench) -> Value {
    let output = bench.earph(&["status", "--json"]).finish();
    assert_eq!(output.status.code(), Some(0), "{}", text(&output.stderr));
    serde_json::from_slice(&output.stdout).unwrap()
}

/// Sends one upstream command to the owner over IPC, as a controller without a verb for it does.
fn upstream(bench: &Bench, command: &str) {
    let state = status(bench);
    let envelope = json!({"schema_version":1,"request_id":format!("upstream-{command}"),"zone_id":"main",
        "owner_id":state["owner_id"],"session_id":state["session_id"],"expected_revision":state["revision"],
        "payload":{"method":"sources.sendspin.command","command":command}});
    let reply = earph_engine::request(&bench.directory.join("rt"), envelope.to_string().as_bytes());
    let reply: Value = serde_json::from_slice(&reply.expect("the Engine answers")).unwrap();
    assert_eq!(reply["receipt"]["status"], "applied", "{reply}");
}

/// Starts the pinned Python peer as the server and `earph sendspin` with these further options.
/// Returns after the strict pinned handshake accepted the player and the pinned model read its hello.
fn serve(bench: &Bench, options: &[&str]) -> (Server, Player, Value) {
    let launcher = std::env::var_os("EARPH_SENDSPIN_PEER")
        .expect("set EARPH_SENDSPIN_PEER to the pinned Python peer launcher");
    let interface = bench.listener.local_addr().unwrap().ip();
    let mut child = Reaped(
        Command::new(launcher)
            .arg(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/tests/support/sendspin_player_server.py"
            ))
            .arg(interface.to_string())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(fs::File::create(bench.directory.join("python-stderr.log")).unwrap())
            .spawn()
            .unwrap(),
    );
    let stages = BufReader::new(child.0.stdout.take().unwrap()).lines();
    let mut server = Server {
        commands: child.0.stdin.take(),
        child,
        stages,
    };
    // The peer takes the server side of the synthetic pairing record that the credential fixture holds.
    let hex = |bytes: &[u8]| -> String { bytes.iter().map(|byte| format!("{byte:02x}")).collect() };
    let client = earph_sendspin::noise::static_public_key(&peer::CLIENT_PRIVATE).unwrap();
    let ready = server.command(
        json!({"server_private":hex(&peer::SERVER_PRIVATE),"psk":hex(&peer::RECORD_PSK),
            "client_id":URL_SAFE_NO_PAD.encode(client)}),
        "ready",
    );
    assert_eq!(ready["server_id"], bench.key.as_str());
    assert_eq!(ready["source_hashes"].as_object().unwrap().len(), 13);
    let url = format!("ws://{interface}:{}/sendspin", ready["port"]);
    let target = [&["--server", &url, "--server-key", &bench.key], options].concat();
    let player = bench.sendspin(&target);

    let hello = server.stage("hello");
    assert_eq!(
        hello["formats"],
        json!([["pcm", 2, 48000, 16], ["pcm", 2, 48000, 24]])
    );
    assert!(hello["buffer_capacity"].as_u64() > Some(0));
    assert_eq!(
        hello["flagged"],
        json!([]),
        "the pinned model flags the hello"
    );
    (server, player, hello)
}

/// Runs only by name, with `EARPH_SENDSPIN_PEER` set to the launcher of the pinned Python peer.
/// The session asks for the controller role. The pinned models read that hello and each command.
pub fn the_pinned_python_server_reads_the_controller_role_and_each_command() {
    let bench = Bench::new();
    let (mut server, player, hello) = serve(&bench, &["--controller"]);
    assert_eq!(
        hello["roles"],
        json!(["player@v1", "controller@v1", "metadata@v1", "artwork@v1"])
    );
    assert_eq!(server.stage("state")["available"], true);
    bench.wait("the command unmutes", |state| state["muted"] == false);
    // The pinned controller model builds the server's offer, and the pinned command model reads each command.
    let offer = json!({"command":"controller","seek_max_ms":200_000,
        "commands":["play","pause","stop","next","previous","seek","volume","switch",
            "shuffle","unshuffle","repeat_off","repeat_one","repeat_all"]});
    server.command(offer, "controller");
    bench.wait("the status shows the offer", |state| {
        state["sendspin_playback"]["upstream"]["seek_max_ms"] == 200_000
    });
    let commands = [
        (&["pause"][..], "pause", Value::Null),
        (&["resume"], "play", Value::Null),
        (&["next"], "next", Value::Null),
        (&["previous"], "previous", Value::Null),
        (&["seek", "0:42"], "seek", json!(42_000)),
        // The owner takes these over IPC. The CLI keeps Stop local and has no queue mode verbs.
        (&[], "shuffle", Value::Null),
        (&[], "unshuffle", Value::Null),
        (&[], "repeat_off", Value::Null),
        (&[], "repeat_one", Value::Null),
        (&[], "repeat_all", Value::Null),
        (&[], "stop", Value::Null),
    ];
    let count = commands.len();
    for (arguments, command, position_ms) in commands {
        if arguments.is_empty() {
            upstream(&bench, command);
        } else {
            let sent = bench.earph(arguments).finish();
            assert_eq!(sent.status.code(), Some(0), "{}", text(&sent.stderr));
        }
        assert_eq!(
            server.stage("command"),
            json!({"stage":"command","unrecognized":null,"command":command,"position_ms":position_ms})
        );
    }
    let state = status(&bench);
    assert_eq!(state["source"], "sendspin", "{state}");
    let upstream = &state["sendspin_playback"]["upstream"];
    assert_eq!(
        (&upstream["sent"], &upstream["unsent"]),
        (&json!(count), &json!(0))
    );
    let stop = bench.earph(&["stop"]).finish();
    assert_eq!(stop.status.code(), Some(0), "{}", text(&stop.stderr));
    assert_eq!(server.stage("goodbye")["reason"], "user_request");
    server.stage("closed");
    server.commands = None;
    assert!(
        server.child.0.wait().unwrap().success(),
        "inspect python-stderr.log"
    );
    let output = player.finish();
    assert_eq!(output.status.code(), Some(0), "{}", text(&output.stderr));
    bench.no_engine_remains();
}

/// Runs only by name, with `EARPH_SENDSPIN_PEER` set to the launcher of the pinned Python peer.
pub fn the_player_plays_streams_from_the_pinned_python_server() {
    let bench = Bench::new();
    let (mut server, player, hello) = serve(&bench, &[]);
    // The independent peer uses only the audio role from the default display-capable hello.
    assert_eq!(
        hello["roles"],
        json!(["player@v1", "metadata@v1", "artwork@v1"])
    );
    // The player declares its state once its clock is synchronized. The pinned model applies the server's rules.
    let state = server.stage("state");
    assert_eq!(state["available"], true, "client/state carries `available`");
    assert_eq!(
        state["player"],
        json!({"volume":100,"muted":false,"output_delay_ms":0,"required_lead_time_ms":150,
            "min_buffer_ms":200,"supported_commands":["volume","mute"],
            "legacy_state":null,"ignored_commands":null})
    );
    bench.wait("the command unmutes", |state| state["muted"] == false);

    // The pinned models build each command and read the state that reports it.
    // The stage ends at full volume again, so the capture below stays exact.
    for (command, volume, muted) in [
        (json!({"command":"volume","volume":40}), 40, false),
        (json!({"command":"mute","mute":true}), 40, true),
        (json!({"command":"volume","volume":100}), 100, true),
        (json!({"command":"mute","mute":false}), 100, false),
    ] {
        let name = command["command"].as_str().unwrap().to_owned();
        server.command(command, &name);
        let reported = server.stage("state");
        assert_eq!(reported["available"], true);
        assert_eq!(reported["player"]["volume"], volume, "{reported}");
        assert_eq!(reported["player"]["muted"], muted, "{reported}");
        assert_eq!(
            reported["player"]["supported_commands"],
            json!(["volume", "mute"])
        );
        let shown = bench.wait("the status shows the server stage", |state| {
            state["sendspin_playback"]["server_volume"] == volume
                && state["sendspin_playback"]["server_muted"] == muted
        });
        assert_eq!(
            shown["muted"], false,
            "a server command moved the Earph mute"
        );
        assert_eq!(
            shown["software_gain_db"], 0.0,
            "a server command moved the Earph volume"
        );
    }

    // First stream. The server clears audio that waits for its anchor, as it does on a track change.
    server.command(json!({"command":"start"}), "start");
    server.audio(0, 12000, 0, 2_000_000);
    server.command(json!({"command":"clear"}), "clear");
    server.audio(12000, 24000, PREAMBLE_FRAMES, LEAD_US);
    let first_stream = PREAMBLE_FRAMES + 24000;
    bench.wait("the output accepts the audio after the clear", |state| {
        audio_frames(state) >= first_stream
    });
    let state = status(&bench);
    assert_eq!(state["source"], "sendspin");
    assert_eq!(state["transport"], "playing");
    assert_eq!(state["audible_position_frames"], Value::Null);
    assert_eq!(audio_frames(&state), first_stream, "{state}");
    let playback = &state["sendspin_playback"];
    assert_eq!(playback["phase"], "streaming");
    assert_eq!(playback["reconnects"], 0);
    let timing = &playback["timing"];
    assert_eq!(timing["qualification"], "unqualified");
    assert_eq!(timing["correction"], "none");
    assert_eq!(timing["anchored"], true, "{timing}");
    assert_eq!(timing["anchors"], 1, "the cleared audio took no anchor");
    assert_eq!(timing["underruns"], 0);
    assert_eq!(timing["dropped_frames"], 0, "{timing}");
    assert!(timing["mapping_revision"].is_u64(), "{timing}");
    assert!(timing["start_error_us"].is_i64(), "{timing}");
    assert!(timing["last_error_us"].is_i64(), "{timing}");
    // The peer stamped the first chunk 300 ms ahead on its own clock. Transit takes a part of that.
    // The clock mapping is an estimate, so the lead may exceed the head start by a small error.
    let lead = timing["first_lead_us"].as_i64().unwrap();
    assert!((LEAD_US / 2..=LEAD_US + 20_000).contains(&lead), "{timing}");
    assert_eq!(timing["min_first_lead_us"], lead);
    let wait = timing["first_wait_us"].as_u64().unwrap();
    assert!(timing["max_first_wait_us"].as_u64() >= Some(wait));

    server.command(json!({"command":"end"}), "end");
    let ended = bench.wait("the stream end returns to buffering", |state| {
        state["transport"] == "buffering"
    });
    assert_eq!(ended["sendspin_playback"]["phase"], "awaiting_stream");
    assert_eq!(ended["sendspin_playback"]["timing"]["anchored"], false);

    // Second stream on the same connection. It anchors on its own first chunk.
    server.command(json!({"command":"start"}), "start");
    server.audio(40000, 12000, PREAMBLE_FRAMES, LEAD_US);
    let both_streams = first_stream + PREAMBLE_FRAMES + 12000;
    let state = bench.wait("the output accepts the second stream", |state| {
        audio_frames(state) >= both_streams
    });
    assert_eq!(audio_frames(&state), both_streams, "{state}");
    assert_eq!(state["transport"], "playing");
    let timing = &state["sendspin_playback"]["timing"];
    assert_eq!(timing["anchors"], 2, "{timing}");
    assert_eq!(timing["dropped_frames"], 0, "{timing}");
    server.command(json!({"command":"end"}), "end");
    bench.wait("the second stream end returns to buffering", |state| {
        state["transport"] == "buffering"
    });

    // The stop cancels the connection. A peer close would start a reconnect.
    let stop = bench.earph(&["stop"]).finish();
    assert_eq!(stop.status.code(), Some(0), "{}", text(&stop.stderr));
    // The player says why it leaves, and the pinned model knows that reason.
    assert_eq!(
        server.stage("goodbye"),
        json!({"stage":"goodbye","reason":"user_request","unrecognized_reason":null})
    );
    server.stage("closed");
    // The peer exits once its command input ends.
    server.commands = None;
    assert!(
        server.child.0.wait().unwrap().success(),
        "inspect python-stderr.log"
    );
    let output = player.finish();
    assert_eq!(output.status.code(), Some(0), "{}", text(&output.stderr));
    let stdout = text(&output.stdout);
    assert!(stdout.contains("sync unqualified"), "{stdout}");
    assert!(stdout.lines().last().unwrap().starts_with("result   ended"));

    // The capture holds silence and the two played patterns, in order. The cleared pattern never reached it.
    let capture = fs::read(bench.directory.join("capture.pcm")).unwrap();
    let mut rest = &capture[..];
    for (first_frame, frames) in [(12000, 24000), (40000, 12000)] {
        let played = pattern(first_frame, frames);
        let audible = rest.iter().position(|byte| *byte != 0);
        let audible = audible.expect("the capture holds every played pattern");
        assert!(audible.is_multiple_of(4) && audible >= PREAMBLE_FRAMES as usize * 4);
        assert!(
            rest[audible..].starts_with(&played),
            "the capture differs from the pattern at frame {first_frame}"
        );
        rest = &rest[audible + played.len()..];
    }
    assert!(
        rest.iter().all(|byte| *byte == 0),
        "audio follows the last played pattern"
    );
    bench.no_engine_remains();
}
