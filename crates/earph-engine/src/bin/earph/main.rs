// ABOUTME: Plays local files through the Engine from one command and reports what happened.
// ABOUTME: Gives people and test scripts a small, direct way to exercise real playback.
#![forbid(unsafe_code)]
mod discovery;
mod link;
mod pairing;
mod play;
mod sendspin;
use earph_engine::sendspin_launch;

use link::{Failure, Link, Outcome, Target, text};
use serde_json::{Value, json};
use std::{
    path::PathBuf,
    process::ExitCode,
    sync::{Arc, atomic::AtomicBool},
    time::Duration,
};

const USAGE: &str = "\
usage: earph [--runtime DIRECTORY] COMMAND

  play FILE... [--output NAME] [--volume DB] [--period FRAMES] [--buffer FRAMES] [--replace-queue]
                 Play files in order, print progress, and exit when playback ends.
                 --replace-queue stops current playback and replaces the queue.
                 Exit status: 0 finished or stopped, 1 playback failed, 130 interrupted.
  sendspin --server ws://IP:PORT/PATH [--server-key KEY] [--output NAME] [--volume DB]
                 [--credential-helper PATH] [--credential-store STORE] [--credential-lock PATH]
                 [--correct-drift] [--controller]
                 Start an Engine for one Sendspin server and play what it sends.
                 --endpoint ID uses an exact output endpoint. --json emits connection transitions.
                 --listener-mute on|off restores the listener’s mute choice at stream preparation.
                 EARPH_SENDSPIN_NAME sets the public room name during pairing and playback.
                 Without --server-key, use the one server that this player is paired with.
                 Timing is best effort: the status line says `sync unqualified`.
                 The player measures drift against the server clock and changes no frame.
                 --correct-drift lets it drop and repeat single frames to follow that clock.
                 No capture has qualified that correction, and a strict output refuses it.
                 --controller declares the controller role, so pause, resume, next, previous,
                 and seek can go to the server when offered. The role is off by default.
                 The address must be numeric. Loopback, 100.64.0.0/10, and wss are refused.
                 Exit status: 0 ended, 1 failed, 130 interrupted.
  sendspin discover --interface INDEX
                 List candidate server URLs on one interface. Pair with a chosen URL separately.
  sendspin paired --json  List saved public server keys.
  sendspin init  Create this player's Sendspin identity in an empty credential store.
  sendspin token Print the pairing token. It is a permanent secret for the server's player setup.
  sendspin pair --server ws://IP:PORT/PATH [--timeout SECONDS]
                 Wait for the server to pair, store its record, and print the server key.
                 These three take the same --credential options as sendspin.
  devices [--json]  List outputs. Any part of a name selects one with --output.
  status [--json]  Show what the Engine is doing.
  pause | resume | stop | mute | unmute
                 Stop, mute, and unmute always act here, whether or not a server answers.
                 A Sendspin stream cannot pause, resume, or seek here: pause stops it.
                 With `sendspin --controller`, pause, resume, and seek go to the server instead.
  next | previous
                 Ask the server of a `sendspin --controller` stream to skip.
                 The local queue has no such command.
  volume DB      Set the volume, for example: earph volume -30
  seek POSITION  Jump to SECONDS or M:SS in the playing file, or ask the Sendspin server to.
                 A server takes only the commands that it offers; `status` lists them.
  quit           Stop playback and the Engine.

Naming an output with --output (or EARPH_OUTPUT) approves audio on that output.
Without a name, play uses the only listed output. It refuses to pick between several.
The volume changes only when you pass --volume. A new Engine starts at -40 dB.
The runtime directory defaults to EARPH_RUNTIME, then ~/.earph-cli.
`play` starts an Engine when none runs there and stops that Engine when it exits.";

pub struct Arguments {
    pub runtime: PathBuf,
    pub command: String,
    pub positional: Vec<String>,
    pub output: Option<String>,
    pub exact_output: bool,
    pub listener_keep_muted: Option<bool>,
    pub volume_millidecibels: Option<i64>,
    pub period: Option<u64>,
    pub buffer: Option<u64>,
    pub replace_queue: bool,
    /// Lets a Sendspin stream drop and repeat frames to follow the server clock.
    pub correct_drift: bool,
    /// Declares the Sendspin controller role, which carries transport commands to the server.
    pub controller: bool,
    pub json: bool,
    pub server: Option<String>,
    pub browse_interface: Option<i32>,
    pub server_key: Option<String>,
    pub credential_helper: Option<String>,
    pub credential_store: Option<String>,
    pub credential_lock: Option<String>,
    /// How long `sendspin pair` waits for the server.
    pub timeout: Option<Duration>,
}

fn decibels(value: &str) -> Outcome<i64> {
    let decibels: f64 = value
        .parse()
        .map_err(|_| Failure::usage(format!("volume must be a number of dB, not `{value}`")))?;
    if !(-120.0..=0.0).contains(&decibels) {
        return Err(Failure::usage("volume must be between -120 and 0 dB"));
    }
    Ok((decibels * 1000.0).round() as i64)
}
/// Reads a position as whole seconds or as minutes and seconds.
fn seconds(value: &str) -> Outcome<u64> {
    let (minutes, seconds) = value.rsplit_once(':').unwrap_or(("0", value));
    match (minutes.parse::<u64>(), seconds.parse::<u64>()) {
        (Ok(minutes), Ok(seconds)) => Ok(minutes.saturating_mul(60).saturating_add(seconds)),
        _ => Err(Failure::usage(format!(
            "a position is SECONDS or M:SS, not `{value}`"
        ))),
    }
}
fn parse(raw: impl Iterator<Item = std::ffi::OsString>) -> Outcome<Arguments> {
    let mut raw = raw.map(|argument| {
        argument
            .into_string()
            .map_err(|_| Failure::usage("command arguments and file paths must be valid UTF-8"))
    });
    let mut runtime = earph_engine::default_player_runtime();
    let mut arguments = Arguments {
        runtime: PathBuf::new(),
        command: String::new(),
        positional: Vec::new(),
        output: std::env::var("EARPH_OUTPUT")
            .ok()
            .filter(|name| !name.is_empty()),
        exact_output: false,
        listener_keep_muted: None,
        volume_millidecibels: None,
        period: None,
        buffer: None,
        replace_queue: false,
        correct_drift: false,
        controller: false,
        json: false,
        server: None,
        browse_interface: None,
        server_key: None,
        credential_helper: None,
        credential_store: None,
        credential_lock: None,
        timeout: None,
    };
    let mut options_ended = false;
    while let Some(argument) = raw.next().transpose()? {
        let mut value = |name: &str| {
            raw.next()
                .transpose()?
                .ok_or_else(|| Failure::usage(format!("{name} needs a value")))
        };
        let frames = |name: &str, value: String| {
            value
                .parse::<u64>()
                .map_err(|_| Failure::usage(format!("{name} must be a whole number of frames")))
        };
        match argument.as_str() {
            _ if options_ended => arguments.positional.push(argument),
            "--" => options_ended = true,
            "--runtime" => runtime = Some(PathBuf::from(value("--runtime")?)),
            "--output" | "-o" => {
                arguments.output = Some(value("--output")?);
                arguments.exact_output = false;
            }
            "--endpoint" => {
                arguments.output = Some(value("--endpoint")?);
                arguments.exact_output = true;
            }
            "--volume" | "-v" => {
                arguments.volume_millidecibels = Some(decibels(&value("--volume")?)?)
            }
            "--listener-mute" => {
                arguments.listener_keep_muted = Some(match value("--listener-mute")?.as_str() {
                    "on" => true,
                    "off" => false,
                    _ => return Err(Failure::usage("--listener-mute takes on or off")),
                });
            }
            "--period" => arguments.period = Some(frames("--period", value("--period")?)?),
            "--buffer" => arguments.buffer = Some(frames("--buffer", value("--buffer")?)?),
            "--interface" => {
                let index = raw
                    .next()
                    .transpose()?
                    .and_then(|v| v.parse::<i32>().ok())
                    .filter(|v| *v > 0);
                if index.is_none() || arguments.browse_interface.is_some() {
                    return Err(Failure::usage(
                        "--interface needs one positive interface index",
                    ));
                }
                arguments.browse_interface = index;
            }
            "--server" => arguments.server = Some(value("--server")?),
            "--server-key" => arguments.server_key = Some(value("--server-key")?),
            "--credential-helper" => {
                arguments.credential_helper = Some(value("--credential-helper")?)
            }
            "--credential-store" => arguments.credential_store = Some(value("--credential-store")?),
            "--credential-lock" => arguments.credential_lock = Some(value("--credential-lock")?),
            "--timeout" => {
                let seconds = value("--timeout")?.parse::<u64>().ok();
                let seconds = seconds.filter(|seconds| (1..=3600).contains(seconds));
                arguments.timeout = Some(Duration::from_secs(seconds.ok_or_else(|| {
                    Failure::usage("--timeout must be a whole number of seconds from 1 to 3600")
                })?));
            }
            "--replace-queue" => arguments.replace_queue = true,
            "--correct-drift" => arguments.correct_drift = true,
            "--controller" => arguments.controller = true,
            "--json" => arguments.json = true,
            "--help" | "-h" => arguments.command = "help".into(),
            // A negative number is a value, as in `earph volume -30`.
            _ if argument.starts_with('-') && argument.parse::<f64>().is_err() => {
                return Err(Failure::usage(format!("unknown option {argument}")));
            }
            _ if arguments.command.is_empty() => arguments.command = argument,
            _ => arguments.positional.push(argument),
        }
    }
    if arguments.browse_interface.is_some()
        && !(arguments.command == "sendspin" && arguments.positional.as_slice() == ["discover"])
    {
        return Err(Failure::usage(
            "--interface applies only to sendspin discover",
        ));
    }
    arguments.runtime =
        runtime.ok_or_else(|| Failure::usage("set EARPH_RUNTIME or pass --runtime"))?;
    if !arguments.runtime.is_absolute() {
        arguments.runtime = std::env::current_dir()
            .map_err(|error| Failure::usage(format!("cannot resolve the runtime: {error}")))?
            .join(&arguments.runtime);
    }
    Ok(arguments)
}

fn backend() -> &'static str {
    if cfg!(target_os = "macos") {
        "core_audio"
    } else {
        "alsa"
    }
}
/// Reads the device list. The Engine answers the same request again once discovery finishes.
pub fn devices(link: &mut Link) -> Outcome<Vec<Value>> {
    let state = link.state()?;
    let envelope = link.envelope(
        state["owner_id"].as_str(),
        None,
        None,
        json!({"method": "devices.list", "backend": backend()}),
    );
    let mut receipt = link.wait(Duration::from_secs(10), "the device list", |link| {
        let receipt = link.exchange(&envelope)?;
        Ok((receipt["status"] != "accepted").then_some(receipt))
    })?;
    if receipt["status"] != "applied" {
        return Err(Failure::engine(format!(
            "cannot list devices: {} ({})",
            text(&receipt["error"]["message"]),
            text(&receipt["error"]["code"])
        )));
    }
    match receipt["result"]["value"]["observation"]["devices"].take() {
        Value::Array(devices) => Ok(devices),
        _ => Err(Failure::engine("the Engine returned no device list")),
    }
}
pub fn device_name(device: &Value) -> String {
    ["display_name", "description"]
        .iter()
        .find_map(|key| device[key].as_str())
        .unwrap_or_default()
        .lines()
        .next()
        .unwrap_or_default()
        .to_owned()
}
pub fn decibel_text(value: &Value) -> String {
    value
        .as_f64()
        .map_or_else(|| "unknown".into(), |decibels| format!("{decibels:.1} dB"))
}
pub fn clock(frames: u64, rate: u64) -> String {
    let seconds = frames.checked_div(rate).unwrap_or(0);
    format!("{}:{:02}", seconds / 60, seconds % 60)
}
/// One line that describes the transport, position, and formats.
pub fn progress_line(state: &Value, total_frames: Option<u64>) -> String {
    let dsd = &state["dsd_playback"];
    if dsd.is_object() {
        let rate = dsd["source_format"]["bit_rate_hz"].as_u64();
        let position = dsd["source_position_bits"].as_u64();
        let total = dsd["total_source_bits"].as_u64();
        let same_track = state["active_entry_id"].is_null()
            || state["active_entry_id"] == dsd["source_entry_id"];
        let mut line = format!("{:<9} ", text(&state["transport"]));
        match (same_track, rate.filter(|rate| *rate > 0), position, total) {
            (true, Some(rate), Some(position), Some(total)) => {
                line.push_str(&format!(
                    "DSD source {} / {}  audible unknown",
                    clock(position, rate),
                    clock(total, rate)
                ));
            }
            _ => line.push_str("position unknown"),
        }
        if state["muted"] == true {
            line.push_str("  muted");
        }
        return line;
    }
    // The owner can announce the next queue entry before its first playback observation.
    let playback = if state["active_entry_id"].is_string()
        && state["active_entry_id"] != state["playback"]["source_entry_id"]
    {
        &Value::Null
    } else {
        &state["playback"]
    };
    let rate = playback["format"]["sample_rate_hz"].as_u64().unwrap_or(0);
    let audible = playback["audible_source_position_frames"].as_u64();
    let audible_entry = playback["audible_entry_id"].as_str();
    let source_entry = playback["source_entry_id"].as_str();
    let audible_for_track =
        audible.filter(|_| audible_entry.is_some() && audible_entry == source_entry);
    let position = audible_for_track
        .map(|frames| ("audible estimate", frames))
        .or_else(|| {
            playback["source_position_frames"]
                .as_u64()
                .map(|frames| ("source", frames))
        });
    let mut line = format!("{:<9} ", text(&state["transport"]));
    if let Some((basis, frames)) = position.filter(|_| rate > 0) {
        line.push_str(&format!("{basis} {}", clock(frames, rate)));
        if let Some(total) = total_frames {
            line.push_str(&format!(" / {}", clock(total, rate)));
        }
        if audible_for_track.is_none() {
            if audible.is_some() && audible_entry.is_some() && source_entry.is_some() {
                line.push_str("  audible on another track");
            } else {
                line.push_str("  audible unknown");
            }
        }
    } else {
        line.push_str("position unknown");
    }
    // Core Audio reports its device rate as a fraction.
    let device_rate = playback["backend"]["device_format"]["sample_rate_hz"]
        .as_f64()
        .map(|rate| rate.round() as u64);
    match device_rate {
        Some(device) if rate != 0 && device != rate => {
            line.push_str(&format!("  {rate} Hz -> {device} Hz"))
        }
        _ if rate != 0 => line.push_str(&format!("  {rate} Hz")),
        _ => {}
    }
    line.push_str(&format!("  {}", decibel_text(&state["software_gain_db"])));
    if state["muted"] == true {
        line.push_str("  muted");
    }
    line
}

fn local_seek_request(state: &Value, seconds: u64, total: Option<u64>) -> Outcome<Value> {
    if state["session_id"].is_null() {
        return Err(Failure::playback("nothing is playing"));
    }
    if state["source"] != "local_file" || state["seekable"] != true {
        return Err(Failure::playback("this source does not support local seek"));
    }
    let dsd = state["dsd_playback"].is_object();
    let (observation, rate, total) = if dsd {
        let observation = &state["dsd_playback"];
        (
            observation,
            observation["source_format"]["bit_rate_hz"].as_u64(),
            observation["total_source_bits"].as_u64(),
        )
    } else {
        let observation = &state["playback"];
        (
            observation,
            observation["format"]["sample_rate_hz"].as_u64(),
            total,
        )
    };
    if !state["active_entry_id"].is_string()
        || observation["source_entry_id"] != state["active_entry_id"]
    {
        return Err(Failure::playback(
            "waiting for the current track's seek position",
        ));
    }
    let rate = rate
        .filter(|r| *r > 0)
        .ok_or_else(|| Failure::playback("the source rate is unknown"))?;
    let position = seconds
        .checked_mul(rate)
        .ok_or_else(|| Failure::playback("seek position is too large"))?;
    if let Some(total) = total.filter(|total| position >= *total) {
        return Err(Failure::playback(format!(
            "this file ends at {}",
            clock(total, rate)
        )));
    }
    let position = if dsd {
        earph_core::control::LocalSeekPosition::DsdBits(position)
    } else {
        earph_core::control::LocalSeekPosition::PcmFrames(position)
    };
    Ok(
        json!({"method":"transport.seek_entry","entry_id":state["active_entry_id"],"position":position}),
    )
}

fn show_devices(link: &mut Link) -> Outcome<()> {
    let selected = link.state()?["output"]["endpoint"].take();
    for device in devices(link)? {
        let mark = if device["endpoint"] == selected {
            "*"
        } else {
            " "
        };
        let problem = device["selection_error"]
            .as_str()
            .map(|error| format!("  (unavailable: {error})"))
            .unwrap_or_default();
        println!(
            "{mark} {}  [{}]{problem}",
            device_name(&device),
            text(&device["endpoint"])
        );
    }
    Ok(())
}
fn show_status(link: &mut Link, json: bool) -> Outcome<()> {
    let state = link.state()?;
    if json {
        println!("{state}");
        return Ok(());
    }
    println!(
        "engine   {}  {}",
        text(&state["owner_id"]),
        link.runtime().display()
    );
    match state["output"]["endpoint"].as_str() {
        Some(endpoint) => println!(
            "output   {endpoint}  {}",
            if state["output_consented"] == true {
                "approved"
            } else {
                "not approved"
            }
        ),
        None => println!("output   none selected"),
    }
    println!(
        "volume   {} (limit {})",
        decibel_text(&state["software_gain_db"]),
        decibel_text(&state["volume_policy"]["software_cap_db"])
    );
    if state["source"] == "sendspin" {
        println!("source   Sendspin");
        println!("state    {}", sendspin::status_line(&state));
    } else {
        let queue = link.query(json!({"method": "queue.get", "offset": 0, "limit": 64}))?;
        let active = queue["entries"].as_array().and_then(|entries| {
            entries
                .iter()
                .find(|entry| entry["id"] == state["active_entry_id"])
        });
        if let Some(entry) = active {
            println!("track    {}", text(&entry["path"]));
        }
        println!(
            "state    {}",
            progress_line(
                &state,
                active.and_then(|entry| entry["status"]["total_frames"].as_u64())
            )
        );
    }
    if !state["error"].is_null() {
        println!("error    {}", text(&state["error"]));
    }
    Ok(())
}

fn run(arguments: Arguments, interrupted: Arc<AtomicBool>) -> Outcome<u8> {
    let simple = |payload: Value, target: fn() -> Target<'static>, done: &str| {
        if !arguments.positional.is_empty() {
            return Err(Failure::usage(format!(
                "{} takes no arguments",
                arguments.command
            )));
        }
        let mut link = Link::open(&arguments.runtime, false)?;
        let transport = matches!(arguments.command.as_str(), "pause" | "resume" | "stop");
        let state = link.state()?;
        if transport && state["session_id"].is_null() {
            return Err(Failure::playback("nothing is playing"));
        }
        let sendspin = state["source"] == "sendspin";
        // The server owns a Sendspin stream. A session that declared the controller role
        // sends pause and resume to it. Stop stays local.
        if sendspin::controlled(&state) {
            match arguments.command.as_str() {
                "pause" => return sendspin::upstream(&mut link, &state, "pause", None),
                "resume" => return sendspin::upstream(&mut link, &state, "play", None),
                _ => {}
            }
        }
        if sendspin && arguments.command == "resume" {
            return Err(sendspin::unsupported("resume"));
        }
        // A live stream cannot pause, so the Engine stops a Sendspin stream on a pause.
        let done = if sendspin && arguments.command == "pause" {
            "stopped (a Sendspin stream cannot pause)"
        } else {
            done
        };
        if payload["method"] == "owner.shutdown" {
            // The Engine stops answering once it shuts down.
            link.mutate(payload, target())?;
        } else {
            link.complete(payload, target())?;
        }
        println!("{done}");
        Ok(0)
    };
    match arguments.command.as_str() {
        "" | "help" => {
            println!("{USAGE}");
            Ok(if arguments.command.is_empty() { 2 } else { 0 })
        }
        "play" => play::run(&arguments, &interrupted),
        "sendspin" => sendspin::run(&arguments, &interrupted),
        "devices" | "status" if !arguments.positional.is_empty() => Err(Failure::usage(format!(
            "{} takes no arguments",
            arguments.command
        ))),
        "devices" => {
            let mut link = Link::open(&arguments.runtime, true)?;
            let listed = if arguments.json {
                devices(&mut link).map(|items| println!("{}", json!(items)))
            } else {
                show_devices(&mut link)
            };
            link.close()?;
            listed.map(|()| 0)
        }
        "status" => {
            let mut link = Link::open(&arguments.runtime, false)?;
            show_status(&mut link, arguments.json).map(|()| 0)
        }
        "pause" => simple(
            json!({"method": "sessions.pause"}),
            || Target::Current,
            "paused",
        ),
        "resume" => simple(
            json!({"method": "sessions.resume"}),
            || Target::Current,
            "resumed",
        ),
        "stop" => simple(
            json!({"method": "sessions.stop"}),
            || Target::Current,
            "stopped",
        ),
        "mute" => simple(
            json!({"method": "mute.set", "muted": true}),
            || Target::None,
            "muted",
        ),
        "unmute" => simple(
            json!({"method": "mute.set", "muted": false}),
            || Target::None,
            "unmuted",
        ),
        "quit" => simple(
            json!({"method": "owner.shutdown"}),
            || Target::Current,
            "Engine shutdown requested",
        ),
        "next" | "previous" => {
            if !arguments.positional.is_empty() {
                return Err(Failure::usage(format!(
                    "{} takes no arguments",
                    arguments.command
                )));
            }
            let mut link = Link::open(&arguments.runtime, false)?;
            let state = link.state()?;
            sendspin::upstream(&mut link, &state, &arguments.command, None)
        }
        "seek" => {
            let [value] = arguments.positional.as_slice() else {
                return Err(Failure::usage("usage: earph seek SECONDS or M:SS"));
            };
            let seconds = seconds(value)?;
            let mut link = Link::open(&arguments.runtime, false)?;
            let state = link.state()?;
            if sendspin::controlled(&state) {
                let position = Some(seconds.saturating_mul(1000));
                return sendspin::upstream(&mut link, &state, "seek", position);
            }
            if state["source"] == "sendspin" {
                return Err(sendspin::unsupported("seek"));
            }
            let total = if state["playback"].is_object() {
                play::queue(&mut link)?
                    .iter()
                    .find(|entry| entry["id"] == state["active_entry_id"])
                    .and_then(|entry| entry["status"]["total_frames"].as_u64())
            } else {
                None
            };
            let payload = local_seek_request(&state, seconds, total)?;
            link.complete_at(&state, payload)?;
            println!("seek {}", clock(seconds, 1));
            Ok(0)
        }
        "volume" => {
            let [value] = arguments.positional.as_slice() else {
                return Err(Failure::usage("usage: earph volume DB"));
            };
            let millidecibels = decibels(value)?;
            let mut link = Link::open(&arguments.runtime, false)?;
            link.mutate(
                json!({"method": "volume.set", "millidecibels": millidecibels, "ramp_frames": 960}),
                Target::None,
            )?;
            println!(
                "volume {}",
                decibel_text(&link.state()?["software_gain_db"])
            );
            Ok(0)
        }
        other => Err(Failure::usage(format!(
            "unknown command `{other}`\n\n{USAGE}"
        ))),
    }
}

fn main() -> ExitCode {
    let mut raw = std::env::args_os().skip(1).peekable();
    // The Engine re-runs this executable to list devices in a clean child process.
    if raw
        .peek()
        .is_some_and(|first| first == "device-query-helper")
        && raw.len() == 1
    {
        return match earph_engine::run_device_query_helper(
            &mut std::io::stdin().lock(),
            &mut std::io::stdout().lock(),
        ) {
            Ok(()) => ExitCode::SUCCESS,
            Err(_) => ExitCode::from(3),
        };
    }
    let interrupted = Arc::new(AtomicBool::new(false));
    let result = earph_media::cli_io::initialize_process()
        .and_then(|()| {
            for signal in [signal_hook::consts::SIGINT, signal_hook::consts::SIGTERM] {
                signal_hook::flag::register(signal, interrupted.clone())?;
            }
            Ok(())
        })
        .map_err(|error| Failure::engine(format!("cannot install signal handling: {error}")))
        .and_then(|()| parse(raw))
        .and_then(|arguments| run(arguments, interrupted));
    match result {
        Ok(code) => ExitCode::from(code),
        Err(failure) => {
            eprintln!("earph: {}", failure.message);
            ExitCode::from(failure.exit)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dsd_seek_uses_bits_within_the_current_entry() {
        let mut state = json!({"session_id":"session","source":"local_file","seekable":true,
            "active_entry_id":"dsf","dsd_playback":{
                "source_entry_id":"dsf","source_format":{"bit_rate_hz":2_822_400},
                "total_source_bits":5_644_800
            }
        });
        let command = local_seek_request(&state, 1, None).unwrap();
        let decoded = serde_json::from_value::<earph_core::control::Command>(command).unwrap();
        assert!(matches!(
            decoded,
            earph_core::control::Command::SeekEntry {
                entry_id, position: earph_core::control::LocalSeekPosition::DsdBits(2_822_400)
            } if entry_id.as_str() == "dsf"
        ));
        assert!(local_seek_request(&state, 3, None).is_err());
        state["active_entry_id"] = json!("next");
        assert!(local_seek_request(&state, 1, None).is_err());
    }

    #[test]
    fn dsd_progress_uses_the_accepted_source_bits_for_the_displayed_track() {
        let mut state = json!({
            "transport":"paused","active_entry_id":"dsf","muted":true,
            "dsd_playback":{
                "source_format":{"bit_rate_hz":2_822_400}, "source_entry_id":"dsf",
                "source_position_bits":2_822_400, "decoded_position_bits":5_644_800,
                "total_source_bits":8_467_200
            }
        });
        let line = progress_line(&state, Some(1));
        assert!(
            line.contains("DSD source 0:01 / 0:03  audible unknown"),
            "{line}"
        );
        assert!(line.contains("muted"));
        state["active_entry_id"] = json!("other");
        assert!(progress_line(&state, None).contains("position unknown"));
    }

    #[test]
    fn progress_identifies_audible_source_and_unknown_positions() {
        let mut state = json!({"transport":"paused","playback":{
            "format":{"sample_rate_hz":48000},"source_entry_id":"track","audible_entry_id":"track",
            "source_position_frames":144000,"audible_source_position_frames":48000
        }});
        let progress = |state: &Value| progress_line(state, Some(288000));
        assert!(progress(&state).contains("audible estimate 0:01 / 0:06"));
        state["active_entry_id"] = json!("next");
        let waiting_for_track = progress(&state);
        assert!(
            waiting_for_track.contains("position unknown"),
            "{waiting_for_track}"
        );
        assert!(!waiting_for_track.contains("48000 Hz"));
        state["active_entry_id"] = json!("track");
        state["playback"]["audible_entry_id"] = json!("earlier");
        assert!(progress(&state).contains("source 0:03 / 0:06"));
        assert!(progress(&state).contains("audible on another track"));
        state["playback"]["audible_source_position_frames"] = Value::Null;
        assert!(progress(&state).contains("audible unknown"));
        state["playback"]["source_position_frames"] = Value::Null;
        assert!(progress(&state).contains("position unknown"));
        state["playback"]["source_position_frames"] = json!(0);
        assert!(progress(&state).contains("source 0:00 / 0:06"));
        state["playback"]["format"] = Value::Null;
        let without_rate = progress(&state);
        assert!(without_rate.contains("position unknown"));
        assert!(!without_rate.contains("0:00"));
    }
}
