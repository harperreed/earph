// ABOUTME: Runs one `earph play`: approve the named output, queue the files, start, and follow playback.
// ABOUTME: Stops what it started on interruption or failure, and removes its own queue entries.
use crate::{
    Arguments, decibel_text, device_name, devices,
    link::{Failure, Link, Outcome, SetupRevision, Target, text},
    progress_line,
};
use serde_json::{Value, json};
use std::{
    io::{IsTerminal, Write},
    sync::atomic::{AtomicBool, Ordering},
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

pub const INTERRUPTED: u8 = 130;
/// At or below this level, quiet music is inaudible on laptop speakers.
const QUIET_DB: f64 = -30.0;

pub fn run(arguments: &Arguments, interrupted: &AtomicBool) -> Outcome<u8> {
    if arguments.positional.is_empty() {
        return Err(Failure::usage("usage: earph play FILE... [--output NAME]"));
    }
    let mut files = Vec::new();
    for file in &arguments.positional {
        let path = std::fs::canonicalize(file)
            .map_err(|error| Failure::usage(format!("cannot read {file}: {error}")))?;
        files.push(
            path.to_str()
                .ok_or_else(|| Failure::usage(format!("{file} is not a UTF-8 path")))?
                .to_owned(),
        );
    }
    let mut link = Link::open(&arguments.runtime, true)?;
    let mut setup = SetupRevision::from_state(&link.state()?)?;
    let mut entries = Vec::new();
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_nanos());
    let session = format!("cli-session-{:x}-{nanos:x}", std::process::id());
    let result = play(
        &mut link,
        &mut setup,
        arguments,
        &files,
        &session,
        &mut entries,
        interrupted,
    );
    if result.is_err() {
        stop_own(&mut link, &session);
    }
    for entry in &entries {
        let _ = link.mutate_for_owner(
            json!({"method": "queue.remove", "id": entry}),
            Target::None,
            Some(setup.owner()),
        );
    }
    let closed = link.close();
    let code = result?;
    closed?;
    Ok(code)
}

/// Leaves nothing playing that this command started. Another session is not ours to stop.
pub fn stop_own(link: &mut Link, session: &str) {
    let ours = |link: &mut Link| {
        link.state()
            .is_ok_and(|state| state["session_id"] == session && !idle(&state))
    };
    if ours(link) {
        let _ = link.mutate(json!({"method": "sessions.stop"}), Target::Exact(session));
        let deadline = Instant::now() + Duration::from_secs(5);
        while ours(link) && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(50));
        }
    }
}
fn idle(state: &Value) -> bool {
    state["session_id"].is_null()
        || matches!(
            state["transport"].as_str(),
            Some("idle" | "failed" | "suspended")
        )
}
pub fn queue(link: &mut Link) -> Outcome<Vec<Value>> {
    read_queue(|offset| {
        link.query_receipt(json!({"method":"queue.get","offset":offset,"limit":64}))
    })
}

fn read_queue(mut fetch: impl FnMut(usize) -> Outcome<Value>) -> Outcome<Vec<Value>> {
    let mut entries = Vec::new();
    let mut previous_rejected_offset = usize::MAX;
    loop {
        let offset = entries.len();
        let mut receipt = fetch(offset)?;
        if offset > 0
            && offset < previous_rejected_offset
            && receipt["status"] == "rejected"
            && receipt["error"]["code"] == "ASSET_INVALID"
        {
            let first = fetch(0)?;
            // Only restart when a fresh page proves removals invalidated this offset.
            // Successively smaller offsets bound retries during concurrent edits.
            if first["status"] == "applied"
                && first["result"]["value"]["total"]
                    .as_u64()
                    .is_some_and(|total| total < offset as u64)
            {
                previous_rejected_offset = offset;
                entries.clear();
                receipt = first;
            }
        }
        let page = Link::query_value(receipt)?;
        match page["entries"].as_array() {
            Some(more) if !more.is_empty() => entries.extend(more.iter().cloned()),
            _ => return Ok(entries),
        }
        if page["total"] == entries.len() {
            return Ok(entries);
        }
    }
}

fn label(device: &Value) -> String {
    format!("{}  [{}]", device_name(device), text(&device["endpoint"]))
}
/// Picks the output that `name` describes: an exact endpoint, or one name that contains it.
fn choose(link: &mut Link, name: &str) -> Outcome<String> {
    let listed = devices(link)?;
    if listed.iter().any(|device| device["endpoint"] == name) {
        return Ok(name.to_owned());
    }
    let wanted = name.to_lowercase();
    let matches: Vec<_> = listed
        .iter()
        .filter(|device| {
            !device["selection"].is_null() && label(device).to_lowercase().contains(&wanted)
        })
        .collect();
    match matches.as_slice() {
        [device] => Ok(text(&device["endpoint"])),
        // ALSA accepts configured names that its hint list omits.
        [] if cfg!(target_os = "linux") => Ok(name.to_owned()),
        [] => Err(Failure::usage(format!(
            "no output matches `{name}`; run `earph devices`"
        ))),
        several => Err(Failure::usage(format!(
            "`{name}` matches several outputs; be more specific:\n{}",
            several
                .iter()
                .map(|device| format!("  {}", label(device)))
                .collect::<Vec<_>>()
                .join("\n")
        ))),
    }
}
/// Picks the output when the user named none: the only one this computer lists.
fn only_output(link: &mut Link) -> Outcome<String> {
    let listed = devices(link)?;
    let selectable: Vec<_> = listed
        .iter()
        .filter(|device| !device["selection"].is_null())
        .collect();
    match selectable.as_slice() {
        [device] => Ok(text(&device["endpoint"])),
        [] => Err(Failure::usage(
            "no output is listed; name one with --output NAME",
        )),
        several => Err(Failure::usage(format!(
            "name the output to play through with --output NAME\nSet EARPH_OUTPUT to name it once per shell. The outputs are:\n{}",
            several
                .iter()
                .map(|device| format!("  {}", label(device)))
                .collect::<Vec<_>>()
                .join("\n")
        ))),
    }
}
/// True when a command without an output name keeps the output that the Engine already approved.
/// `--period` and `--buffer` then change nothing.
pub fn keeps_output(named: &Option<String>, state: &Value) -> bool {
    named.is_none() && !state["output"].is_null() && state["output_consented"] == true
}
pub fn prepare_output(
    link: &mut Link,
    setup: &mut SetupRevision,
    arguments: &Arguments,
    state: &Value,
) -> Outcome<()> {
    let endpoint = match &arguments.output {
        Some(name) if name.trim().is_empty() => {
            return Err(Failure::usage("--output needs an output name"));
        }
        Some(name) if arguments.exact_output => {
            if !devices(link)?
                .iter()
                .any(|device| device["endpoint"] == name.as_str() && !device["selection"].is_null())
            {
                return Err(Failure::usage(
                    "the selected exact output is unavailable; choose a listed output",
                ));
            }
            name.to_owned()
        }
        Some(name) => choose(link, name)?,
        None if keeps_output(&arguments.output, state) => return Ok(()),
        None => only_output(link)?,
    };
    let output = json!({
        "backend": crate::backend(),
        "route": "system",
        "endpoint": endpoint,
        "device_id": "cli-output",
        "profile_id": "listening",
        "period_frames": arguments.period.unwrap_or(64),
        // The Mac system queue feeds too slowly below this size; see gotchas.md.
        "buffer_frames": arguments.buffer.unwrap_or(if cfg!(target_os = "macos") { 4096 } else { 256 }),
        "volume_mode": "software",
        "fidelity": "compatible_conversion",
    });
    if state["output"] != output {
        setup.apply(
            link,
            json!({"method": "output.select", "output": output}),
            None,
        )?;
    } else if state["output_consented"] == true {
        return Ok(());
    }
    setup.apply(
        link,
        json!({"method": "output.consent", "device_id": "cli-output", "profile_id": "listening"}),
        None,
    )?;
    Ok(())
}

fn clear_stopped_queue(
    link: &mut Link,
    setup: &mut SetupRevision,
    session_epoch: &Value,
    existing: Vec<Value>,
    mut read_queue: impl FnMut(&mut Link) -> Outcome<Vec<Value>>,
) -> Outcome<()> {
    let changed =
        || Failure::engine("the queue or Engine changed while replacing the earlier playback");
    let mut remaining = std::collections::VecDeque::from(existing);
    let mut rejected = None;
    loop {
        let state = link.state()?;
        let snapshot = SetupRevision::from_state(&state)?;
        let delta = snapshot
            .revision()
            .checked_sub(setup.revision())
            .ok_or_else(changed)?;
        if snapshot.owner() != setup.owner()
            || !state["session_id"].is_null()
            || state["epochs"]["session"] != *session_epoch
            || delta > remaining.len() as u64
        {
            return Err(changed());
        }
        let current = read_queue(link);
        let after = link.state()?;
        if after["owner_id"] != state["owner_id"] {
            return Err(changed());
        }
        if after["revision"] != state["revision"] {
            // A removal during a paged read needs a fresh snapshot. Each permitted removal costs one revision.
            continue;
        }
        let current = current?;
        // Original entries may disappear in any order. A different edit consumes an extra
        // revision or changes the order or identity of a surviving entry.
        let mut approved = remaining.iter();
        if remaining.len().checked_sub(current.len()).map(|n| n as u64) != Some(delta)
            || !current
                .iter()
                .all(|entry| approved.any(|old| old["id"] == entry["id"]))
        {
            return Err(changed());
        }
        if delta == 0
            && let Some(error) = rejected
        {
            return Err(error);
        }
        *setup = snapshot;
        remaining = current.into();
        while let Some(entry) = remaining.front() {
            match setup.apply(
                link,
                json!({"method":"queue.remove","id":entry["id"]}),
                None,
            ) {
                Ok(_) => {
                    remaining.pop_front();
                }
                Err(error) => {
                    rejected = Some(error);
                    break;
                }
            }
        }
        if remaining.is_empty() {
            return Ok(());
        }
    }
}

fn play(
    link: &mut Link,
    setup: &mut SetupRevision,
    arguments: &Arguments,
    files: &[String],
    session: &str,
    entries: &mut Vec<Value>,
    interrupted: &AtomicBool,
) -> Outcome<u8> {
    let existing = queue(link)?;
    let incumbent = setup.state(link)?;
    let busy = !idle(&incumbent);
    if (busy || !existing.is_empty()) && !arguments.replace_queue {
        return Err(Failure::usage(format!(
            "the Engine at {} {}; pass --replace-queue to stop that and replace its queue",
            link.runtime().display(),
            if busy {
                "is already playing".to_owned()
            } else {
                format!("already holds {} queued files", existing.len())
            }
        )));
    }
    if busy {
        let id = incumbent["session_id"]
            .as_str()
            .ok_or_else(|| Failure::engine("active playback has no session identifier"))?;
        setup.stop_session(link, id)?;
        let settled = link.wait(
            Duration::from_secs(10),
            "the earlier playback to stop",
            |link| {
                let state = link.state()?;
                if state["owner_id"] != incumbent["owner_id"]
                    || state["epochs"]["session"] != incumbent["epochs"]["session"]
                    || (!state["session_id"].is_null() && state["session_id"] != id)
                {
                    return Err(Failure::engine(
                        "another session replaced the earlier playback",
                    ));
                }
                Ok(idle(&state).then_some(state))
            },
        )?;
        clear_stopped_queue(link, setup, &settled["epochs"]["session"], existing, queue)?;
    } else {
        for entry in existing {
            setup.apply(
                link,
                json!({"method":"queue.remove","id":entry["id"]}),
                None,
            )?;
        }
    }
    let state = setup.state(link)?;
    prepare_output(link, setup, arguments, &state)?;
    if let Some(millidecibels) = arguments.volume_millidecibels {
        setup.apply(
            link,
            json!({"method":"volume.set","millidecibels":millidecibels,"ramp_frames":960}),
            None,
        )?;
    }
    for file in files {
        if interrupted.load(Ordering::Acquire) {
            return Ok(INTERRUPTED);
        }
        setup.append_file(link, file, interrupted)?;
        // Only this append could put an entry at this position at the acknowledged revision.
        let offset = entries.len();
        let page = link.query(json!({"method":"queue.get","offset":offset,"limit":1}))?;
        setup.state(link)?;
        let entry = &page["entries"][0];
        if page["total"] != offset + 1 || entry["path"] != file.as_str() || !entry["id"].is_string()
        {
            return Err(Failure::engine(
                "cannot identify the queue entry added by this player",
            ));
        }
        entries.push(entry["id"].clone());
    }
    if interrupted.load(Ordering::Acquire) {
        return Ok(INTERRUPTED);
    }
    let first = entries
        .first()
        .ok_or_else(|| Failure::engine("the player queued no files"))?
        .clone();
    setup.apply(link, json!({"method":"queue.select","id":first}), None)?;
    let state = setup.state(link)?;
    announce_output(link, &state);
    // Failed or suspended playback may retain its ID until an explicit takeover.
    let takeover = !state["session_id"].is_null()
        && state["session_id"] == incumbent["session_id"]
        && idle(&state);
    let start_request = setup.apply(
        link,
        json!({
            "method": "sessions.start",
            "source": "local_file",
            "device_id": state["output"]["device_id"],
            "takeover": takeover,
            "seekable": true,
        }),
        Some(session),
    )?;
    let session_epoch = link.wait(
        Duration::from_secs(30),
        "the first file to prepare",
        |link| {
            let state = link.state()?;
            if interrupted.load(Ordering::Relaxed) {
                return Ok(Some(Value::Null));
            }
            if state["session_id"] != session {
                return Err(Failure::playback(
                    "another controller replaced this playback",
                ));
            }
            if state["transport"] == "failed" {
                let receipt = link.exchange(&start_request).ok();
                return Err(failed(link, &state, receipt.as_ref()));
            }
            let pcm = &state["playback"];
            let pcm_ready = pcm["source_entry_id"] == first && !pcm["backend"].is_null();
            // A prepared DSD source has no PCM backend. The owner decides whether it may unmute.
            let dsd = &state["dsd_playback"];
            let dsd_ready =
                dsd["source_entry_id"] == first && dsd["source_epochs"] == state["epochs"];
            let ready = state["transport"] == "playing"
                || state["transport"] == "buffering" && (pcm_ready || dsd_ready);
            Ok(ready.then(|| state["epochs"]["session"].clone()))
        },
    )?;
    if !session_epoch.is_null() && link.state()?["muted"] == true {
        link.mutate(
            json!({"method": "mute.set", "muted": false}),
            Target::Exact(session),
        )?;
    }
    follow(link, session, &session_epoch, interrupted)
}

/// Prints the output and the volume, with a hint when that volume is hard to hear.
pub fn announce_output(link: &mut Link, state: &Value) {
    let endpoint = &state["output"]["endpoint"];
    // The identifier alone can be an opaque address. Name the output as the device list does.
    let named = devices(link).ok().and_then(|listed| {
        listed
            .iter()
            .find(|device| &device["endpoint"] == endpoint && !device_name(device).is_empty())
            .map(label)
    });
    println!(
        "output   {}  volume {}",
        named.unwrap_or_else(|| text(endpoint)),
        decibel_text(&state["software_gain_db"])
    );
    if state["software_gain_db"]
        .as_f64()
        .is_some_and(|decibels| decibels <= QUIET_DB)
    {
        println!(
            "hint     this volume is quiet; if you hear nothing, pass --volume DB or run `earph volume DB`"
        );
    }
}

/// Names a track only if it uniquely explains the failure in the observed queue.
fn failed_track(link: &mut Link, state: &Value) -> Option<Value> {
    let basis = SetupRevision::from_state(state).ok()?;
    let entries = queue(link).ok()?;
    basis.state(link).ok()?;
    let mut matching = entries.into_iter().filter(|entry| {
        entry["status"]["state"] == "failed" && entry["status"]["code"] == state["error"]
    });
    let entry = matching.next()?;
    matching.next().is_none().then_some(entry)
}

/// Uses the decoder's reason when the start failed, or the queue's failure code for a later track.
fn failed(link: &mut Link, state: &Value, start_receipt: Option<&Value>) -> Failure {
    let code = &state["error"];
    let detail = start_receipt
        .filter(|receipt| receipt["status"] == "failed" && receipt["error"]["code"] == *code)
        .and_then(|receipt| receipt["error"]["message"].as_str());
    let reason = detail.unwrap_or_else(|| match code.as_str() {
        Some("ASSET_INVALID") => {
            "Earph couldn't read this file. Check its location or try a fresh copy."
        }
        Some("FORMAT_UNSUPPORTED") => {
            "Earph can't play this format here. Try a compatible version of the track."
        }
        Some("FIDELITY_POLICY_CONFLICT") => {
            "The track conflicts with your playback settings. Choose a compatible profile."
        }
        Some("DEVICE_UNAVAILABLE" | "OUTPUT_FAULT") => {
            "Check the selected output. Reconnect it or choose another output."
        }
        _ => "Check Engine stderr for the failure details.",
    });
    let context = failed_track(link, state).map_or_else(
        || "playback failed".to_owned(),
        |entry| format!("cannot play {}", text(&entry["path"])),
    );
    Failure::playback(format!("{context}: {reason} ({})", text(code)))
}

/// Prints progress until this session ends, fails, or the user interrupts it.
fn follow(
    link: &mut Link,
    session: &str,
    session_epoch: &Value,
    interrupted: &AtomicBool,
) -> Outcome<u8> {
    // The Engine learns each file's length when it prepares that file.
    let mut queued = Vec::new();
    let terminal = std::io::stdout().is_terminal();
    let mut shown = (Value::Null, Value::Null);
    let mut line = String::new();
    let finish = |line: &str| {
        if terminal && !line.is_empty() {
            println!();
        }
    };
    loop {
        if interrupted.load(Ordering::Relaxed) {
            finish(&line);
            stop_own(link, session);
            println!("result   interrupted");
            return Ok(INTERRUPTED);
        }
        let state = link.state()?;
        if state["session_id"] == session {
            if state["transport"] == "failed" {
                finish(&line);
                return Err(failed(link, &state, None));
            }
            if state["active_entry_id"] != shown.0 {
                queued = queue(link)?;
            }
            let entry = queued
                .iter()
                .find(|entry| entry["id"] == state["active_entry_id"]);
            if state["active_entry_id"] != shown.0 {
                finish(&line);
                if let Some(entry) = entry {
                    println!("track    {}", text(&entry["path"]));
                }
            }
            line = progress_line(
                &state,
                entry.and_then(|entry| entry["status"]["total_frames"].as_u64()),
            );
            if terminal {
                print!("\r{line}\x1b[K");
                let _ = std::io::stdout().flush();
            } else if (&state["active_entry_id"], &state["transport"]) != (&shown.0, &shown.1) {
                println!("{line}");
            }
            shown = (state["active_entry_id"].clone(), state["transport"].clone());
        } else if state["session_id"].is_null() && state["epochs"]["session"] == *session_epoch {
            // The Engine keeps the final position, which shows whether the last file reached its end.
            // A failed session keeps its identity, so a cleared session ended without a fault.
            let last = queue(link)?.pop().unwrap_or_default();
            let position = state["playback"]["source_position_frames"].as_u64();
            let reached_end = state["playback"]["source_entry_id"] == last["id"]
                && position.is_some()
                && position >= last["status"]["total_frames"].as_u64();
            finish(&line);
            println!(
                "result   {}",
                if reached_end { "finished" } else { "stopped" }
            );
            return Ok(0);
        } else {
            finish(&line);
            return Err(Failure::playback(
                "another controller replaced this playback",
            ));
        }
        thread::sleep(Duration::from_millis(200));
    }
}

#[cfg(test)]
mod replacement_tests {
    use super::*;

    fn test_owner() -> (Link, std::path::PathBuf) {
        let runtime = earph_test::socket_path();
        (Link::open(&runtime, true).unwrap(), runtime)
    }

    #[test]
    fn queue_read_survives_removal_after_a_page() {
        let (mut link, runtime) = test_owner();
        for count in [1, 65] {
            let mut actor = SetupRevision::from_state(&link.state().unwrap()).unwrap();
            let album = runtime.join(format!("album-{count}"));
            std::fs::create_dir(&album).unwrap();
            for n in 0..count {
                std::fs::write(album.join(format!("track{n}.wav")), []).unwrap();
            }
            actor
                .apply(
                    &mut link,
                    json!({"method":"queue.append_directory","path":album}),
                    None,
                )
                .unwrap();
            let entries = queue(&mut link).unwrap();
            assert_eq!(entries.len(), count);
            if count == 65 {
                // The owner refuses a genuinely invalid offset even while the queue is stable.
                let failure = read_queue(|offset| {
                    let requested = if offset == 0 { 0 } else { count + 1 };
                    link.query_receipt(json!({"method":"queue.get","offset":requested,"limit":64}))
                })
                .unwrap_err();
                assert!(failure.message.contains("ASSET_INVALID"));
            }
            let mut removed = false;
            let observed = read_queue(|offset| {
                let receipt =
                    link.query_receipt(json!({"method":"queue.get","offset":offset,"limit":64}))?;
                if !removed {
                    for entry in entries.iter().take(2) {
                        actor.apply(
                            &mut link,
                            json!({"method":"queue.remove","id":entry["id"]}),
                            None,
                        )?;
                    }
                    removed = true;
                }
                Ok(receipt)
            })
            .unwrap();
            if count == 1 {
                assert_eq!(observed, entries);
            } else {
                assert_eq!(observed, entries[2..]);
            }
        }
        link.close().unwrap();
        std::fs::remove_dir_all(runtime).unwrap();
    }

    #[test]
    fn unconfirmed_setup_error_names_the_operation_without_its_arguments() {
        let (owner, runtime) = test_owner();
        let mut link = Link::open(&runtime, false).unwrap();
        let mut setup = SetupRevision::from_state(&link.state().unwrap()).unwrap();
        owner.close().unwrap();
        let failure = setup
            .apply(
                &mut link,
                json!({"method": "output.consent", "device_id": "private-device"}),
                None,
            )
            .unwrap_err();
        assert_eq!(failure.exit, 3);
        assert!(
            failure.message.contains("output.consent"),
            "{}",
            failure.message
        );
        assert!(!failure.message.contains("private-device"));
        std::fs::remove_dir_all(runtime).unwrap();
    }

    #[test]
    fn stopped_queue_allows_only_the_approved_removals() {
        let (mut link, runtime) = test_owner();
        let mut actor = SetupRevision::from_state(&link.state().unwrap()).unwrap();
        for name in ["first.wav", "second.wav", "last.wav"] {
            actor
                .apply(
                    &mut link,
                    json!({"method":"queue.append","path":format!("/tmp/{name}")}),
                    None,
                )
                .unwrap();
        }
        let approved = queue(&mut link).unwrap();
        assert_eq!(approved.len(), 3);
        let state = link.state().unwrap();
        let mut setup = SetupRevision::from_state(&state).unwrap();
        actor
            .apply(
                &mut link,
                json!({"method":"queue.remove","id":approved[1]["id"]}),
                None,
            )
            .unwrap();
        let mut between_pages = Some(approved[2]["id"].clone());
        clear_stopped_queue(
            &mut link,
            &mut setup,
            &state["epochs"]["session"],
            approved,
            |link| {
                if let Some(id) = between_pages.take() {
                    let page = link.query(json!({"method":"queue.get","offset":0,"limit":2}))?;
                    assert_eq!(page["total"], 2);
                    actor.apply(link, json!({"method":"queue.remove","id":id}), None)?;
                    // The retiring player removed another approved entry before the next page.
                    let result = link.query(json!({"method":"queue.get","offset":2,"limit":2}));
                    assert!(result.is_err());
                    result?;
                }
                queue(link)
            },
        )
        .unwrap();
        assert!(between_pages.is_none());
        assert!(queue(&mut link).unwrap().is_empty());
        link.close().unwrap();
        std::fs::remove_dir_all(runtime).unwrap();
    }

    #[test]
    fn stopped_queue_preserves_intervening_edits_and_rejects_a_changed_session_or_owner() {
        let (mut link, runtime) = test_owner();
        let mut actor = SetupRevision::from_state(&link.state().unwrap()).unwrap();
        for name in ["first.wav", "last.wav"] {
            actor
                .apply(
                    &mut link,
                    json!({"method":"queue.append","path":format!("/tmp/{name}")}),
                    None,
                )
                .unwrap();
        }
        let entries = queue(&mut link).unwrap();
        let epoch = link.state().unwrap()["epochs"]["session"].clone();
        for edit in [
            json!({"method":"queue.reorder","id":entries[0]["id"],"new_index":1}),
            json!({"method":"queue.append","path":"/tmp/another.wav"}),
            json!({"method":"queue.select","id":entries[1]["id"]}),
        ] {
            let approved = queue(&mut link).unwrap();
            let mut setup = SetupRevision::from_state(&link.state().unwrap()).unwrap();
            actor.apply(&mut link, edit, None).unwrap();
            let changed = queue(&mut link).unwrap();
            assert!(clear_stopped_queue(&mut link, &mut setup, &epoch, approved, queue).is_err());
            assert_eq!(queue(&mut link).unwrap(), changed);
        }
        let approved = queue(&mut link).unwrap();
        let mut setup = SetupRevision::from_state(&link.state().unwrap()).unwrap();
        let different_epoch = json!(epoch.as_u64().unwrap() + 1);
        assert!(
            clear_stopped_queue(
                &mut link,
                &mut setup,
                &different_epoch,
                approved.clone(),
                queue
            )
            .is_err()
        );
        assert_eq!(queue(&mut link).unwrap(), approved);
        let (mut other, other_runtime) = test_owner();
        assert!(clear_stopped_queue(&mut other, &mut setup, &epoch, Vec::new(), queue).is_err());
        other.close().unwrap();
        link.close().unwrap();
        std::fs::remove_dir_all(other_runtime).unwrap();
        std::fs::remove_dir_all(runtime).unwrap();
    }
}
