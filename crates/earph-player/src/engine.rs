// ABOUTME: Exchanges player actions and observations with the desktop controller over private pipes.
// ABOUTME: Keeps reads and writes off the UI thread and retains only the latest observation.
use crate::model::{Action, Player, Track};
use serde_json::{Value, json};
use std::{
    io::{BufRead, BufReader, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{Arc, Mutex, mpsc},
    thread,
    time::Duration,
};

pub struct Engine {
    actions: Option<mpsc::SyncSender<Value>>,
    finished: mpsc::Receiver<()>,
    latest: Arc<Mutex<Option<Result<Value, String>>>>,
    snapshot: Value,
}

impl Engine {
    pub fn attach(runtime: String, bridge: PathBuf) -> Self {
        let (actions, requests) = mpsc::sync_channel(1);
        let (done, finished) = mpsc::channel();
        let latest = Arc::new(Mutex::new(None));
        let observations = latest.clone();
        thread::spawn(move || {
            let run = || -> std::io::Result<()> {
                let mut child = Command::new(&bridge)
                    .stdin(Stdio::piped())
                    .stdout(Stdio::piped())
                    .spawn()
                    .map_err(|e| std::io::Error::other(format!("{}: {e}", bridge.display())))?;
                let result = (|| {
                    let mut input = child.stdin.take().unwrap();
                    let mut output = BufReader::new(child.stdout.take().unwrap());
                    let mut action = json!({"version":1,"kind":"attach","runtime":runtime});
                    loop {
                        writeln!(input, "{action}")?;
                        input.flush()?;
                        let mut line = String::new();
                        if output.read_line(&mut line)? == 0 {
                            return Err(std::io::Error::other("Engine controller exited"));
                        }
                        let snapshot = serde_json::from_str(&line)?;
                        *observations.lock().unwrap() = Some(Ok(snapshot));
                        match requests.recv_timeout(Duration::from_millis(95)) {
                            Ok(request) => action = request,
                            Err(mpsc::RecvTimeoutError::Timeout) => action = Value::Null,
                            Err(mpsc::RecvTimeoutError::Disconnected) => return Ok(()),
                        }
                    }
                })();
                let exit = child.wait()?;
                if !exit.success() {
                    return Err(std::io::Error::other(format!(
                        "Engine controller exited with {exit}"
                    )));
                }
                result
            };
            if let Err(error) = run() {
                *observations.lock().unwrap() = Some(Err(error.to_string()));
            }
            drop(done);
        });
        Self {
            actions: Some(actions),
            finished,
            latest,
            snapshot: Value::Null,
        }
    }

    pub fn observe(&mut self, player: &mut Player) -> bool {
        let Some(update) = self.latest.lock().unwrap().take() else {
            return false;
        };
        let snapshot = match update {
            Ok(value) => value,
            Err(error) => json!({"bridge_error":error}),
        };
        let state = &snapshot["state"];
        let active = state["active_entry_id"]
            .as_str()
            .or(snapshot["queue"]["selected"].as_str());
        let mut current = None;
        let mut position = 0;
        player.queue = entries(&snapshot)
            .iter()
            .enumerate()
            .map(|(index, entry)| {
                let status = &entry["status"];
                let rate = status["format"]["sample_rate_hz"]
                    .as_u64()
                    .or(status["format"]["bit_rate_hz"].as_u64())
                    .unwrap_or(0);
                let seconds = |n: &Value| {
                    n.as_u64()
                        .unwrap_or(0)
                        .checked_div(rate)
                        .unwrap_or(0)
                        .min(u64::from(u32::MAX)) as u32
                };
                if active.is_some() && entry["id"].as_str() == active {
                    current = Some(index);
                    position = seconds(&state["playback"]["audible_source_position_frames"]);
                }
                let path = Path::new(entry["path"].as_str().unwrap_or(""));
                Track {
                    title: path
                        .file_name()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .into_owned(),
                    artist: String::new(),
                    album: String::new(),
                    format: status["state"].as_str().unwrap_or("").into(),
                    seconds: seconds(if status["state"] == "dsd_ready" {
                        &status["total_source_bits"]
                    } else {
                        &status["total_frames"]
                    }),
                }
            })
            .collect();
        player.current = current.or_else(|| (!player.queue.is_empty()).then_some(0));
        player.engine_context = Some(self_context(&snapshot));
        player.position_known = state["playback"]["audible_entry_id"].is_string()
            && state["playback"]["audible_entry_id"] == state["active_entry_id"]
            && state["playback"]["audible_source_position_frames"].is_u64();
        player.position_seconds = position;
        player.playing = state["source"] == "local_file" && state["transport"] == "playing";
        player.transport_available = if player.playing {
            snapshot["flags"]["control_edit_available"] == true
        } else {
            snapshot["flags"]["play_local_available"] == true
        };
        player.observed_output = state["output"]["endpoint"].as_str().map(|endpoint| {
            let mut label = endpoint.to_owned();
            if state["output_consented"] != true {
                label.push_str(" · approval needed");
            }
            if state["muted"] == true {
                label.push_str(" · muted");
            }
            if let Some(gain) = state["software_gain_db"].as_f64()
                && state["output"]["volume_mode"] == "software"
            {
                label.push_str(&format!(" · {gain:.1} dB"));
            }
            label
        });
        player.volume = state["software_gain_db"]
            .as_f64()
            .map_or(0, |db| (8.0 + db / 4.0).round().clamp(0.0, 8.0) as u8);
        player.engine_status = Some(
            [
                "bridge_error",
                "error",
                "observation_error",
                "playback_action_status",
            ]
            .iter()
            .find_map(|key| snapshot[*key].as_str())
            .unwrap_or("Connecting to engine")
            .to_owned(),
        );
        self.snapshot = snapshot;
        true
    }

    pub fn shutdown(&mut self) {
        self.actions.take();
        let _ = self.finished.recv_timeout(Duration::from_secs(5));
    }

    pub fn seek(&self, fraction: f32) -> Result<(), String> {
        let s = &self.snapshot;
        let bounds = &s["flags"]["seek_bounds"];
        if s["state"]["source"] != "local_file"
            || bounds["entry_id"].is_null()
            || bounds["entry_id"] != s["state"]["active_entry_id"]
        {
            return Err("This track has no observed PCM seek bounds".into());
        }
        let total = bounds["total_frames"]
            .as_u64()
            .filter(|&n| n > 0)
            .ok_or("No seek bounds")?;
        let frame = ((f64::from(fraction.clamp(0.0, 1.0)) * total as f64) as u64).min(total - 1);
        self.send(json!({"kind":"control_edit","basis_token":s["basis_token"],"command":{"method":"sessions.seek","position_frames":frame}}))
    }

    fn send(&self, mut action: Value) -> Result<(), String> {
        action["version"] = json!(1);
        self.actions
            .as_ref()
            .ok_or("Player is closing")?
            .try_send(action)
            .map_err(|e| format!("Engine action unavailable: {e}"))
    }

    pub fn queue_context(&self) -> Value {
        self_context(&self.snapshot)
    }

    pub fn add(&self, path: &Path, directory: bool, context: &Value) -> Result<(), String> {
        if &self.queue_context() != context
            || self.snapshot["flags"]["queue_edit_available"] != true
        {
            return Err("Queue changed or is unavailable. Choose the file again.".into());
        }
        let path = path
            .to_str()
            .ok_or("This engine requires UTF-8 file paths")?;
        self.send(json!({"kind":"queue_edit","basis_token":self.snapshot["queue_basis_token"],
            "command":{"method":if directory {"queue.append_directory"} else {"queue.append"},"path":path}}))
    }

    pub fn transport(&self, action: Action, player: &Player) -> Option<Result<(), String>> {
        let s = &self.snapshot;
        let token = &s["basis_token"];
        let play = |index: Option<usize>| {
            let id = index
                .and_then(|i| entries(s).get(i))
                .and_then(|entry| entry["id"].as_str())
                .ok_or("No track selected")?;
            self.send(
                json!({"kind":"play_local","basis_token":token,"takeover":false,"entry_id":id}),
            )
        };
        Some(match action {
            Action::PlayPause if player.playing => self.send(json!({"kind":"control_edit","basis_token":token,"command":{"method":"sessions.pause"}})),
            Action::PlayPause => play(player.current),
            Action::PlayTrack(i) => play(Some(i)),
            Action::Next => play(player.current.and_then(|i| i.checked_add(1))),
            Action::Previous => play(player.current.map(|i|i.saturating_sub(1))),
            Action::SetVolume(segment) => self.send(json!({"kind":"set_volume","basis_token":token,"millidecibels":(i32::from(segment)-8)*4000,"ramp_frames":960})),
            _=>return None,
        })
    }
}
fn self_context(snapshot: &Value) -> Value {
    let state = &snapshot["state"];
    json!([
        state["owner_id"],
        state["revision"],
        state["session_id"],
        state["active_entry_id"]
    ])
}

fn entries(snapshot: &Value) -> &[Value] {
    snapshot["queue"]["entries"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn pcm_seek_uses_the_observed_bounds_and_rendered_basis() {
        let (actions, requests) = mpsc::sync_channel(1);
        let engine = Engine {
            actions: Some(actions),
            finished: mpsc::channel().1,
            latest: Default::default(),
            snapshot: json!({"basis_token":"state:37","state":{"source":"local_file","active_entry_id":"entry"},"flags":{"seek_bounds":{"entry_id":"entry","total_frames":48000}}}),
        };
        engine.seek(0.25).unwrap();
        assert_eq!(
            requests.recv().unwrap(),
            json!({"version":1,"kind":"control_edit","basis_token":"state:37","command":{"method":"sessions.seek","position_frames":12000}})
        );
    }
}
