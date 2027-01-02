// ABOUTME: Runs one `earph sendspin`: host an Engine for one Sendspin server and play what that server sends.
// ABOUTME: Checks the server address and key before it starts anything, and labels the timing unqualified.
use crate::sendspin_launch;
use crate::{
    Arguments, clock, decibel_text,
    link::{Failure, Link, Outcome, SetupRevision, Target, text},
    pairing,
    play::{INTERRUPTED, announce_output, keeps_output, prepare_output, stop_own},
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use earph_engine::{
    SendspinConfiguration,
    sendspin_credentials::StoreConfiguration,
    sendspin_schedule::{REQUIRED_LEAD_TIME_MS, unbounded_buffer_limit_frames},
};
use serde_json::{Value, json};
use std::{
    io::{IsTerminal, Write},
    net::IpAddr,
    sync::atomic::{AtomicBool, Ordering},
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

const USAGE: &str = "usage: earph sendspin --server ws://IP:PORT/PATH [--server-key KEY] [--output NAME] [--volume DB] [--correct-drift] [--controller]\n       earph sendspin init | token | pair --server ws://IP:PORT/PATH";
/// This player offers one format: 48 kHz, stereo, 16-bit.
const RATE: u64 = 48000;
const STATUS_INTERVAL: Duration = Duration::from_millis(200);
const STATUS_READ_GRACE: Duration = Duration::from_secs(3);
fn launch_error(error: earph_core::EngineError) -> Failure {
    if error.code == earph_core::ErrorCode::InternalFault {
        Failure::engine(error.message)
    } else {
        Failure::usage(error.message)
    }
}
pub fn address(server: &str) -> Outcome<IpAddr> {
    sendspin_launch::address(server).map_err(launch_error)
}
/// Encodes a public key in the form that `--server-key` accepts.
pub fn encode_key(key: &[u8; 32]) -> String {
    URL_SAFE_NO_PAD.encode(key)
}
/// Names the credential helper, the native store, and the store's lock file.
pub fn store(arguments: &Arguments) -> Outcome<StoreConfiguration> {
    sendspin_launch::store(
        &arguments.runtime,
        arguments.credential_helper.as_deref(),
        arguments.credential_store.as_deref(),
        arguments.credential_lock.as_deref(),
    )
    .map_err(launch_error)
}

pub fn run(arguments: &Arguments, interrupted: &AtomicBool) -> Outcome<u8> {
    match arguments.positional.as_slice() {
        [] => {}
        [step] if step == "discover" => {
            return crate::discovery::run(arguments.browse_interface, interrupted);
        }
        [step] if step == "paired" && arguments.json => {
            sendspin_launch::setup_runtime(&arguments.runtime).map_err(launch_error)?;
            let keys = sendspin_launch::saved_server_keys(store(arguments)?, interrupted)
                .map_err(Failure::playback)?;
            println!("{}", json!(keys));
            return Ok(0);
        }
        [step] if step == "init" => return pairing::init(arguments),
        [step] if step == "token" => return pairing::token(arguments),
        [step] if step == "pair-code" => return pairing::code::run(arguments, interrupted),
        [step] if step == "pair" => return pairing::pair(arguments, interrupted),
        _ => return Err(Failure::usage(USAGE)),
    }
    let Some(server) = &arguments.server else {
        return Err(Failure::usage(format!("--server is needed\n{USAGE}")));
    };
    let pinned_address = address(server)?;
    let server_public_key = match arguments.server_key.as_deref() {
        // No message repeats the key.
        Some(encoded) => sendspin_launch::public_key(encoded).map_err(launch_error)?,
        None => pairing::only_server(arguments)?,
    };
    let credentials = store(arguments)?;
    let mut link = Link::open_sendspin(
        &arguments.runtime,
        SendspinConfiguration {
            server_url: server.clone(),
            pinned_address,
            server_public_key,
            credentials,
        },
    )?;
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_nanos());
    let session = format!("cli-sendspin-{:x}-{nanos:x}", std::process::id());
    let result = stream(&mut link, arguments, &session, interrupted);
    if result.is_err() && link.hosted() {
        stop_own(&mut link, &session);
    }
    let closed = link.close();
    let code = result?;
    if code == INTERRUPTED {
        if let Err(failure) = closed {
            eprintln!(
                "earph: could not confirm Engine shutdown after interrupt: {}",
                failure.message
            );
        }
    } else {
        closed?;
    }
    Ok(code)
}

fn stream(
    link: &mut Link,
    arguments: &Arguments,
    session: &str,
    interrupted: &AtomicBool,
) -> Outcome<u8> {
    let state = link.state()?;
    let kept = keeps_output(&arguments.output, &state);
    let mut setup = SetupRevision::from_state(&state)?;
    prepare_output(link, &mut setup, arguments, &state)?;
    if let Some(millidecibels) = arguments.volume_millidecibels {
        setup.apply(
            link,
            json!({"method": "volume.set", "millidecibels": millidecibels, "ramp_frames": 960}),
            None,
        )?;
    }
    let state = setup.state(link)?;
    check_buffer(&state["output"], kept)?;
    if !arguments.json {
        announce_output(link, &state);
    }
    setup.apply(
        link,
        json!({
            "method": "sources.sendspin.start",
            "device_id": state["output"]["device_id"],
            "drift_correction": arguments.correct_drift,
            "controller": arguments.controller,
            "listener_keep_muted": arguments.listener_keep_muted,
        }),
        Some(session),
    )?;
    let terminal = std::io::stdout().is_terminal();
    let finish = |line: &str| {
        if terminal && !line.is_empty() {
            println!();
        }
    };
    let (mut line, mut shown) = (String::new(), None);
    let mut earlier_end = Value::Null;
    // `--listener-mute` leaves the mute with the Engine.
    let mut unmute = arguments
        .listener_keep_muted
        .is_none()
        .then(Unmute::default);
    let mut first_missing_read = None;
    loop {
        if interrupted.load(Ordering::Relaxed) {
            finish(&line);
            stop_own(link, session);
            if !arguments.json {
                println!("result   interrupted");
            }
            return Ok(INTERRUPTED);
        }
        let started = Instant::now();
        let state = match link.state() {
            Ok(state) => {
                first_missing_read = None;
                state
            }
            Err(failure) => {
                if interrupted.load(Ordering::Relaxed) {
                    continue;
                }
                if link.reap_finished_host()? {
                    finish(&line);
                    if arguments.json {
                        println!("{}", json!({"phase":"ended","end":"engine_stopped"}));
                    } else {
                        println!("result   ended: the Engine stopped");
                    }
                    return Ok(0);
                }
                if first_missing_read.get_or_insert(started).elapsed() >= STATUS_READ_GRACE {
                    finish(&line);
                    return Err(Failure::engine(format!(
                        "could not read Sendspin playback status: {}",
                        failure.message
                    )));
                }
                thread::sleep(STATUS_INTERVAL);
                continue;
            }
        };
        if state["session_id"] == session {
            earlier_end = state["sendspin_playback"]["last_end"].clone();
            // The session starts muted. The Engine allows the unmute once the server knows this player.
            let prepared = matches!(state["transport"].as_str(), Some("buffering" | "playing"));
            if prepared && let Some(pending) = &mut unmute {
                match link.mutate(
                    json!({"method": "mute.set", "muted": false}),
                    Target::Exact(session),
                ) {
                    Ok(_) => unmute = None,
                    Err(failure) => {
                        if pending.refused(Instant::now()) {
                            finish(&line);
                            if arguments.json {
                                println!(
                                    "{}",
                                    json!({"phase":state["sendspin_playback"]["phase"],"transport":state["transport"],"muted_reason":failure.message})
                                );
                            }
                            eprintln!("earph: still muted: {}", failure.message);
                        }
                    }
                }
            }
            line = status_line(&state);
            let change = Some((phase(&state), state["muted"] == true));
            if arguments.json {
                if change != shown {
                    println!(
                        "{}",
                        json!({"phase":state["sendspin_playback"]["phase"],"transport":state["transport"]})
                    );
                }
            } else if terminal {
                print!("\r{line}\x1b[K");
                let _ = std::io::stdout().flush();
            } else if change != shown {
                println!("{line}");
            }
            shown = change;
        } else if state["session_id"].is_null() {
            finish(&line);
            if state["transport"] == "failed" {
                let code = text(&state["error"]);
                if arguments.json {
                    println!(
                        "{}",
                        json!({"phase":"failed","error":code,"end":state["sendspin_playback"]["last_end"]})
                    );
                }
                if recovery_required(link) {
                    return Err(Failure::playback(
                        "the credential store did not confirm an operation, which may have timed out. This command must restart, so run it again; if it fails the same way, the store needs recovery, and Earph has no recovery command yet",
                    ));
                }
                return Err(failure(&code, &state["sendspin_playback"]));
            }
            if arguments.json {
                // The Engine keeps the end of an earlier connection, which does not explain this one.
                let end = Some(&state["sendspin_playback"]["last_end"])
                    .filter(|end| **end != earlier_end);
                println!("{}", json!({"phase":"ended","end":end}));
            } else {
                println!(
                    "result   ended: another command stopped the stream, or the server closed the connection before it knew this player"
                );
            }
            return Ok(0);
        } else {
            finish(&line);
            return Err(Failure::playback(
                "another controller replaced this playback",
            ));
        }
        thread::sleep(STATUS_INTERVAL);
    }
}

/// An unmute that the Engine has not accepted yet. The Engine refuses it briefly while a stream starts.
#[derive(Default)]
struct Unmute {
    refused_since: Option<Instant>,
    told: bool,
}
impl Unmute {
    /// Records one refusal. Returns true once, when the refusals have lasted too long to be a start.
    fn refused(&mut self, now: Instant) -> bool {
        let since = *self.refused_since.get_or_insert(now);
        let tell = !self.told && now.duration_since(since) >= Duration::from_secs(2);
        self.told |= tell;
        tell
    }
}
/// Refuses an ALSA buffer that holds more audio than the lead time that this player declares.
/// A track change leaves the audio in that buffer to play on, and the Engine starts no Sendspin source for it.
/// `kept` says that the command kept the Engine's approved output, so its `--buffer` changed nothing.
fn check_buffer(output: &Value, kept: bool) -> Outcome<()> {
    let limit = unbounded_buffer_limit_frames(RATE as u32);
    let frames = output["buffer_frames"].as_u64().unwrap_or(0);
    if output["backend"] != "alsa" || frames <= limit {
        return Ok(());
    }
    let fix = if kept {
        format!(
            "The Engine keeps its approved output, and --buffer alone does not change it. Pass --output NAME together with --buffer {limit} or less"
        )
    } else {
        format!("Use --buffer {limit} or less")
    };
    Err(Failure::usage(format!(
        "the output buffer of {frames} frames is too long for a Sendspin stream. A track change leaves the audio in that buffer to play on, and this player declares {REQUIRED_LEAD_TIME_MS} ms for it. {fix}"
    )))
}
/// Reads the Engine's credential recovery fact once the failed connection has retired.
/// The Engine sets that fact when it retires the connection, shortly after the failure shows.
fn recovery_required(link: &mut Link) -> bool {
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        let Ok(sendspin) = link.query(json!({"method": "sources.sendspin.get"})) else {
            return false;
        };
        if sendspin["phase"] == "disconnected" || Instant::now() >= deadline {
            return sendspin["credential_recovery_required"] == true;
        }
        thread::sleep(Duration::from_millis(20));
    }
}
/// Explains a failed stream and, for a credential problem, what to do next.
/// The closed observation identifies a failed output setup or a refusal from the server.
fn failure(code: &str, playback: &Value) -> Failure {
    if playback["failure_stage"] == "output_prepare" {
        return Failure::playback(format!(
            "could not open the selected audio output ({code}). Run `earph devices` and choose a connected output with `--output NAME`."
        ));
    }
    let status = playback["last_end_code"].as_u64().unwrap_or(0);
    Failure::playback(match (code, playback["last_end"].as_str()) {
        ("AUTH_DENIED", Some("unpaired")) => "the server unpaired this player (AUTH_DENIED). The stored pairing with that server no longer works. Pair again with `earph sendspin pair --server ws://IP:PORT/PATH`".to_owned(),
        ("AUTH_DENIED", Some("upgrade_refused")) => format!(
            "the server address refused the connection with HTTP {status} (AUTH_DENIED). This player sends no HTTP credential, so a retry cannot change that answer. Check --server, and what stands in front of the server"
        ),
        _ => failure_by_code(code),
    })
}
fn failure_by_code(code: &str) -> String {
    match code {
        "AUTH_REQUIRED" => "no Sendspin identity is stored in the credential store (AUTH_REQUIRED). Run `earph sendspin init`, then pair; see PLAYER-CLI.md".to_owned(),
        "AUTH_DENIED" => "access was denied (AUTH_DENIED). Unlock the credential store, then check that --server-key names the server this player is paired with".to_owned(),
        "ASSET_INVALID" => "the connection failed (ASSET_INVALID): the server did not answer, or it sent something this player refuses".to_owned(),
        _ => format!(
            "the Sendspin stream failed: {code}\nCheck Engine stderr for a `backend_fault` line with native detail."
        ),
    }
}
/// Says why the latest connection or attempt ended, for a server that the Engine retries.
fn last_end(playback: &Value) -> Option<String> {
    let code = playback["last_end_code"].as_u64();
    Some(match (playback["last_end"].as_str()?, code) {
        ("peer_closed", Some(code)) => format!("the server closed the connection, code {code}"),
        ("peer_closed", None) => "the server closed the connection".to_owned(),
        ("lost", _) => "the connection broke".to_owned(),
        ("connect_failed", _) => "the server accepted no connection".to_owned(),
        ("upgrade_failed", Some(status)) => format!("the server answered HTTP {status}"),
        ("upgrade_failed", None) => "the WebSocket upgrade failed".to_owned(),
        ("deadline", _) => "the server stopped answering".to_owned(),
        _ => return None,
    })
}
/// The refusal for a control that a live stream cannot honor.
pub fn unsupported(command: &str) -> Failure {
    Failure::playback(format!(
        "{command} is not supported for a Sendspin stream; use mute or stop"
    ))
}
/// Whether a Sendspin stream plays whose session declared the controller role.
pub fn controlled(state: &Value) -> bool {
    state["source"] == "sendspin" && state["sendspin_playback"]["upstream"]["controller"] == true
}
/// The commands that the server of the stream takes upstream now.
fn offered(state: &Value) -> Vec<&str> {
    let commands = state["sendspin_playback"]["upstream"]["commands"].as_array();
    let names = commands.into_iter().flatten();
    names.filter_map(Value::as_str).collect()
}
/// Sends one transport command to the server that owns the queue of the stream.
/// The local queue takes none of these, and the Engine checks the server's offer again.
pub fn upstream(
    link: &mut Link,
    state: &Value,
    command: &str,
    position_ms: Option<u64>,
) -> Outcome<u8> {
    if !controlled(state) {
        return Err(Failure::playback(format!(
            "{command} goes to a Sendspin server, and no stream of `earph sendspin --controller` is active"
        )));
    }
    let offered = offered(state);
    if !offered.contains(&command) {
        let offer = match offered.is_empty() {
            true => "no command".to_owned(),
            false => offered.join(", "),
        };
        return Err(Failure::playback(format!(
            "the Sendspin server does not offer {command} now; it offers {offer}. `earph stop` ends the stream"
        )));
    }
    let limit = state["sendspin_playback"]["upstream"]["seek_max_ms"].as_u64();
    if let (Some(position), Some(limit)) = (position_ms, limit)
        && position > limit
    {
        return Err(Failure::playback(format!(
            "the Sendspin server seeks up to {}",
            clock(limit / 1000, 1)
        )));
    }
    let mut payload = json!({"method": "sources.sendspin.command", "command": command});
    if let Some(position) = position_ms {
        payload["position_ms"] = json!(position);
    }
    link.mutate(payload, Target::Current)?;
    // The Engine admitted the command. The offer can still change before the socket takes it,
    // and the protocol has no reply, so this claims neither a send nor an effect.
    println!("queued {command} for the Sendspin server");
    Ok(0)
}
fn phase(state: &Value) -> &'static str {
    match (
        state["transport"].as_str(),
        state["sendspin_playback"]["phase"].as_str(),
    ) {
        (Some("playing"), _) => "playing",
        // The Engine connects again by itself, with a growing delay between attempts.
        (_, Some("reconnecting")) => "lost the server, retrying",
        (_, Some("awaiting_stream")) => "waiting for the server to start a stream",
        _ => "connecting",
    }
}
/// One line: the phase, the audio handed to the output, the volume, the server's volume and mute, the timing label, and any reconnects.
/// While the Engine retries a lost server, the line adds the attempt and why the last one ended.
/// It shows no audible position, because nothing measures one.
/// Idle silence only keeps the output running, so it stays out of the audio count.
pub fn status_line(state: &Value) -> String {
    let playback = &state["sendspin_playback"];
    let count = |value: &Value| value.as_u64().unwrap_or(0);
    let scheduled = count(&playback["submitted_frames"])
        .saturating_sub(count(&playback["timing"]["idle_silence_frames"]));
    let mut line = format!(
        "{}  {} sent to the output  {}",
        phase(state),
        clock(scheduled, RATE),
        decibel_text(&state["software_gain_db"])
    );
    if state["muted"] == true {
        line.push_str("  muted");
    }
    // The server's own stage only attenuates behind that volume. Full volume without mute changes nothing.
    if let Some(volume) = playback["server_volume"]
        .as_u64()
        .filter(|volume| *volume < 100)
    {
        line.push_str(&format!("  server volume {volume}"));
    }
    if playback["server_muted"] == true {
        line.push_str("  server muted");
    }
    let offered = offered(state);
    if !offered.is_empty() {
        line.push_str(&format!("  server takes {}", offered.join(", ")));
    }
    line.push_str("  sync unqualified");
    if let Some(error) = playback["timing"]["start_error_us"].as_i64() {
        line.push_str(&format!("  start error {:+.1} ms", error as f64 / 1000.0));
    }
    // The drift is the move of the filtered error since the anchor. The mode says whether frames change for it.
    if let (Some(drift), Some(mode)) = (
        playback["timing"]["drift_error_us"].as_i64(),
        playback["timing"]["drift_mode"].as_str(),
    ) {
        line.push_str(&format!(
            "  drift {:+.2} ms ({mode})",
            drift as f64 / 1000.0
        ));
    }
    let reconnects = count(&playback["reconnects"]);
    if reconnects > 0 {
        line.push_str(&format!("  reconnects {reconnects}"));
    }
    if playback["phase"] == "reconnecting" {
        let attempts = count(&playback["reconnect_attempts"]);
        if attempts > 0 {
            line.push_str(&format!("  attempt {attempts}"));
        }
        if let Some(end) = last_end(playback) {
            line.push_str(&format!("  last end: {end}"));
        }
    }
    line
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_status_line_counts_scheduled_audio_and_leaves_idle_silence_out() {
        // Three seconds reached the output. One of them was idle silence.
        let state = json!({
            "transport": "playing",
            "software_gain_db": 0.0,
            "muted": false,
            "sendspin_playback": {
                "phase": "streaming",
                "submitted_frames": 144_000,
                "timing": {"idle_silence_frames": 48_000, "start_error_us": -1_500},
            },
        });
        let line = status_line(&state);
        assert!(
            line.starts_with("playing  0:02 sent to the output"),
            "{line}"
        );
        assert!(
            line.ends_with("sync unqualified  start error -1.5 ms"),
            "{line}"
        );
    }
    #[test]
    fn the_status_line_shows_the_drift_and_whether_frames_change_for_it() {
        let state = |timing: Value| {
            json!({
                "transport": "playing",
                "software_gain_db": 0.0,
                "muted": false,
                "sendspin_playback": {"phase": "streaming", "submitted_frames": 48_000, "timing": timing},
            })
        };
        let measuring = status_line(&state(
            json!({"drift_error_us": -1_250, "drift_mode": "measuring"}),
        ));
        assert!(
            measuring.ends_with("sync unqualified  drift -1.25 ms (measuring)"),
            "{measuring}"
        );
        let correcting = status_line(&state(
            json!({"drift_error_us": 310, "drift_mode": "correcting"}),
        ));
        assert!(
            correcting.ends_with("drift +0.31 ms (correcting)"),
            "{correcting}"
        );
        // No baseline yet: the line shows no drift.
        let unknown = status_line(&state(
            json!({"drift_error_us": null, "drift_mode": "measuring"}),
        ));
        assert!(unknown.ends_with("sync unqualified"), "{unknown}");
    }

    #[test]
    fn the_status_line_shows_a_server_stage_that_attenuates_and_hides_a_full_one() {
        let mut state = json!({
            "transport": "playing",
            "software_gain_db": -10.0,
            "muted": false,
            "sendspin_playback": {
                "phase": "streaming",
                "submitted_frames": 0,
                "server_volume": 100,
                "server_muted": false,
                "timing": {"idle_silence_frames": 0, "start_error_us": null},
            },
        });
        assert!(
            !status_line(&state).contains("server"),
            "{}",
            status_line(&state)
        );
        state["sendspin_playback"]["server_volume"] = json!(35);
        let line = status_line(&state);
        assert!(
            line.contains("-10.0 dB  server volume 35  sync unqualified"),
            "{line}"
        );
        state["sendspin_playback"]["server_muted"] = json!(true);
        let line = status_line(&state);
        assert!(
            line.contains("server volume 35  server muted  sync"),
            "{line}"
        );
        // Earph's own mute stays a separate word.
        state["muted"] = json!(true);
        let line = status_line(&state);
        assert!(
            line.contains("  muted  server volume 35  server muted  sync"),
            "{line}"
        );
    }
    #[test]
    fn the_status_line_names_a_lost_server_and_counts_reconnects() {
        let mut state = json!({
            "transport": "buffering",
            "software_gain_db": 0.0,
            "muted": false,
            "sendspin_playback": {
                "phase": "reconnecting",
                "submitted_frames": 0,
                "reconnects": 0,
                "timing": {"idle_silence_frames": 0, "start_error_us": null},
            },
        });
        let line = status_line(&state);
        assert!(line.starts_with("lost the server, retrying  "), "{line}");
        assert!(!line.contains("reconnects"), "{line}");
        state["transport"] = json!("playing");
        state["sendspin_playback"]["phase"] = json!("streaming");
        state["sendspin_playback"]["reconnects"] = json!(2);
        let line = status_line(&state);
        assert!(line.starts_with("playing  "), "{line}");
        assert!(line.ends_with("sync unqualified  reconnects 2"), "{line}");
    }
    #[test]
    fn the_status_line_shows_the_attempt_and_the_last_end_only_while_it_retries() {
        let mut state = json!({
            "transport": "buffering",
            "software_gain_db": 0.0,
            "muted": false,
            "sendspin_playback": {
                "phase": "reconnecting",
                "submitted_frames": 0,
                "reconnects": 1,
                "reconnect_attempts": 3,
                "last_end": "upgrade_failed",
                "last_end_code": 503,
                "timing": {"idle_silence_frames": 0, "start_error_us": null},
            },
        });
        let line = status_line(&state);
        assert!(
            line.ends_with("reconnects 1  attempt 3  last end: the server answered HTTP 503"),
            "{line}"
        );
        for (end, code, text) in [
            (
                "peer_closed",
                json!(1000),
                "the server closed the connection, code 1000",
            ),
            (
                "peer_closed",
                json!(null),
                "the server closed the connection",
            ),
            ("lost", json!(null), "the connection broke"),
            (
                "connect_failed",
                json!(null),
                "the server accepted no connection",
            ),
            (
                "upgrade_failed",
                json!(null),
                "the WebSocket upgrade failed",
            ),
            ("deadline", json!(null), "the server stopped answering"),
        ] {
            state["sendspin_playback"]["last_end"] = json!(end);
            state["sendspin_playback"]["last_end_code"] = code;
            let line = status_line(&state);
            assert!(line.ends_with(&format!("last end: {text}")), "{line}");
        }
        // A restored connection keeps its last end in the state. The line shows it no more.
        state["sendspin_playback"]["phase"] = json!("awaiting_stream");
        state["sendspin_playback"]["reconnect_attempts"] = json!(0);
        let line = status_line(&state);
        assert!(line.ends_with("sync unqualified  reconnects 1"), "{line}");
    }
    #[test]
    fn an_alsa_buffer_beyond_the_declared_lead_time_is_refused_with_the_limit() {
        let output =
            |backend: &str, frames: u64| json!({"backend": backend, "buffer_frames": frames});
        assert!(check_buffer(&output("alsa", 256), false).is_ok());
        assert!(check_buffer(&output("alsa", 7200), false).is_ok());
        let refusal = check_buffer(&output("alsa", 7201), false).unwrap_err();
        assert_eq!(refusal.exit, 2);
        assert!(
            refusal.message.contains("7201 frames")
                && refusal.message.ends_with("Use --buffer 7200 or less"),
            "{}",
            refusal.message
        );
        // The worker bounds what a Core Audio output holds, whatever its buffer.
        assert!(check_buffer(&output("core_audio", 16384), false).is_ok());
    }
    /// Without `--output` the command keeps an approved output, and `--buffer` then changes nothing.
    #[test]
    fn a_kept_output_with_a_long_buffer_gets_a_hint_that_works() {
        assert!(check_buffer(&json!({"backend": "alsa", "buffer_frames": 256}), true).is_ok());
        let refusal =
            check_buffer(&json!({"backend": "alsa", "buffer_frames": 9600}), true).unwrap_err();
        assert_eq!(refusal.exit, 2);
        assert!(
            refusal.message.contains("9600 frames"),
            "{}",
            refusal.message
        );
        assert!(
            refusal.message.ends_with(
                "The Engine keeps its approved output, and --buffer alone does not change it. Pass --output NAME together with --buffer 7200 or less"
            ),
            "{}",
            refusal.message
        );
    }
    #[test]
    fn only_a_command_without_an_output_name_keeps_an_approved_output() {
        let approved = json!({"output": {"backend": "alsa"}, "output_consented": true});
        assert!(keeps_output(&None, &approved));
        assert!(!keeps_output(&Some("headphones".into()), &approved));
        let unapproved = json!({"output": {"backend": "alsa"}, "output_consented": false});
        assert!(!keeps_output(&None, &unapproved));
        assert!(!keeps_output(&None, &json!({"output": null})));
    }
    #[test]
    fn a_refusal_by_the_server_gets_its_own_failure_text() {
        let text = |code: &str, playback: Value| failure(code, &playback).message;
        let unpaired = text("AUTH_DENIED", json!({"last_end": "unpaired"}));
        assert!(unpaired.contains("unpaired this player"), "{unpaired}");
        assert!(unpaired.contains("earph sendspin pair"), "{unpaired}");
        let refused = text(
            "AUTH_DENIED",
            json!({"last_end": "upgrade_refused", "last_end_code": 403}),
        );
        assert!(refused.contains("HTTP 403"), "{refused}");
        // Every other denial keeps the general advice.
        let denied = text("AUTH_DENIED", json!({"last_end": "lost"}));
        assert!(denied.contains("--server-key"), "{denied}");
        let denied = text("AUTH_DENIED", Value::Null);
        assert!(denied.contains("--server-key"), "{denied}");
    }
}
