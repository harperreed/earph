// ABOUTME: Exchanges player actions and observations with the desktop controller over private pipes.
// ABOUTME: Keeps reads and writes off the UI thread and retains only the latest observation.
use crate::model::{Action, OutputDevice, OutputSetup, Player, Track};
use serde_json::{Value, json};
use std::{
    io::{BufRead, BufReader, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{Arc, Mutex, mpsc},
    thread,
    time::Duration,
};

fn uncertain_add(snapshot: &Value) -> Option<&str> {
    if snapshot["flags"]["attached"] != true || !snapshot["state"]["owner_id"].is_string() {
        return None;
    }
    snapshot["receipts"].as_array()?.iter().find(|r| {
        matches!(
            r["method"].as_str(),
            Some("queue.append" | "queue.append_directory")
        ) && r["presentation"] == "uncertain"
            && r["owner_changed"] == false
            && r["in_flight"] == false
    })?["request_id"]
        .as_str()
}

fn initial_request(
    attach: Option<String>,
    runtime: Option<PathBuf>,
    home: Option<PathBuf>,
    bridge: &Path,
) -> std::io::Result<Value> {
    if let Some(runtime) = attach {
        return Ok(json!({"version":1, "kind":"attach", "runtime":runtime}));
    }
    let runtime = runtime
        .or_else(|| home.map(|home| home.join(".earph")))
        .ok_or_else(|| std::io::Error::other("Set EARPH_RUNTIME to a private runtime directory"))?;
    let executable = std::path::absolute(bridge)?.with_file_name("earph-engine");
    Ok(json!({
        "version":1, "kind":"launch",
        "runtime":serde_json::to_value(runtime)?,
        "executable":serde_json::to_value(executable)?,
    }))
}

pub struct Engine {
    actions: Option<mpsc::SyncSender<Value>>,
    finished: mpsc::Receiver<()>,
    latest: Arc<Mutex<Option<Result<Value, String>>>>,
    snapshot: Value,
}

impl Engine {
    pub fn attach(runtime: String, bridge: PathBuf) -> Self {
        Self::connect(Some(runtime), bridge)
    }

    pub fn launch(bridge: PathBuf) -> Self {
        Self::connect(None, bridge)
    }

    fn connect(attach: Option<String>, bridge: PathBuf) -> Self {
        let (actions, requests) = mpsc::sync_channel(1);
        let (done, finished) = mpsc::channel();
        let latest = Arc::new(Mutex::new(None));
        let observations = latest.clone();
        thread::spawn(move || {
            let run = || -> std::io::Result<()> {
                let first = initial_request(
                    attach,
                    std::env::var_os("EARPH_RUNTIME").map(PathBuf::from),
                    std::env::home_dir(),
                    &bridge,
                )?;
                let mut child = Command::new(&bridge)
                    .stdin(Stdio::piped())
                    .stdout(Stdio::piped())
                    .spawn()
                    .map_err(|e| std::io::Error::other(format!("{}: {e}", bridge.display())))?;
                let result = (|| {
                    let mut input = child.stdin.take().unwrap();
                    let mut output = BufReader::new(child.stdout.take().unwrap());
                    let mut action = first;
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
        player.uncertain_add = uncertain_add(&snapshot).map(str::to_owned);
        player.queue_edit_available = snapshot["flags"]["queue_edit_available"] == true;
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
        let setup = output_setup(&snapshot);
        // Discover once the owner is ready, including after a queue selection.
        let discover_when_ready = player.output_open
            && snapshot["error"].is_null()
            && setup.can_edit
            && snapshot["discovery"]["owner_id"] != state["owner_id"]
            && (!player.output_setup.can_edit
                || self.snapshot["state"]["owner_id"] != state["owner_id"]
                || self.snapshot["state"]["revision"] != state["revision"]);
        player.output_setup = setup;
        player.observed_output = player.output_setup.selected.as_deref().map(|endpoint| {
            let mut label = player
                .output_setup
                .devices
                .iter()
                .find(|device| device.endpoint == endpoint)
                .map_or(endpoint, |device| device.name.as_str())
                .to_owned();
            if state["output_consented"] != true {
                label.push_str(" · choose in Output");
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
        let status = if player.uncertain_add.is_some() {
            snapshot["bridge_error"]
                .as_str()
                .or_else(|| snapshot["observation_error"].as_str())
                .or_else(|| snapshot["error"].as_str())
                .unwrap_or("Earph couldn’t confirm the add.")
        } else {
            [
                "bridge_error",
                "error",
                "observation_error",
                "playback_action_status",
            ]
            .iter()
            .find_map(|key| snapshot[*key].as_str())
            .unwrap_or("Connecting to engine")
        };
        player.engine_status = Some(status.to_owned());
        self.snapshot = snapshot;
        if discover_when_ready && let Err(error) = self.discover_outputs() {
            player.output_setup.notice = error;
        }
        true
    }

    /// True while the controller process gives no state.
    pub fn lost(&self) -> bool {
        self.snapshot["bridge_error"].is_string()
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

    /// The current owner snapshot supplies each fact independently; the queue only names the active entry.
    pub(crate) fn signal_rows(&self) -> Vec<(&'static str, String)> {
        let snapshot = &self.snapshot;
        let state = &snapshot["state"];
        if snapshot["flags"]["connected"] != true || state["owner_id"].as_str().is_none() {
            return vec![("Signal", "Waiting for the audio engine".into())];
        }
        if state["session_id"].as_str().is_none() || state["source"].is_null() {
            return vec![("Source", "No active source".into())];
        }
        if !matches!(
            state["transport"].as_str(),
            Some("playing" | "buffering" | "draining")
        ) {
            return vec![("Output", "No active output reading".into())];
        }
        let active = state["active_entry_id"].as_str();
        let local = state["source"] == "local_file";
        let source = match state["source"].as_str() {
            Some("local_file") => active
                .filter(|_| snapshot["flags"]["queue_stale"] != true)
                .and_then(|id| entries(snapshot).iter().find(|row| row["id"] == id))
                .and_then(|row| row["path"].as_str())
                .and_then(|path| Path::new(path).file_name())
                .and_then(|name| name.to_str())
                .unwrap_or("Local file"),
            Some("sendspin") => "Sendspin",
            Some("http_flac") => "Network stream",
            _ => "Unknown",
        };
        let mut rows = vec![("Source", source.to_owned())];
        let playback =
            if local && active.is_some() && state["playback"]["source_entry_id"].as_str() == active
            {
                &state["playback"]
            } else if state["source"] == "http_flac" {
                &state["network_playback"]
            } else {
                &Value::Null
            };
        if let Some(format) = signal_format(&playback["format"]) {
            rows.push(("Source PCM", format));
        }
        let graph = &playback["processing"];
        let processing = if graph["graph_hash"].is_string() {
            graph["latency_frames"].as_u64().map_or_else(
                || "Active graph · total delay unknown".into(),
                |frames| format!("Active graph · calculated delay {frames} frames"),
            )
        } else if playback.is_object() && playback.get("processing").is_some() {
            "No active DSP graph".into()
        } else {
            "Unknown".into()
        };
        rows.push(("Processing", processing));
        let backend = &playback["backend"];
        if let Some(format) = signal_format(&backend["client_format"]) {
            let api = match backend["backend"].as_str() {
                Some("alsa") => "ALSA",
                Some("core_audio") => "Core Audio",
                _ => "Audio",
            };
            rows.push(("Output client", format!("{api} · {format}")));
        } else {
            rows.push(("Output", "No current reading".into()));
        }
        rows.push((
            "Device format",
            signal_format(&backend["device_format"]).unwrap_or_else(|| "Unknown".into()),
        ));
        rows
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

    pub(crate) fn retry_add(&self, id: &str) -> Result<(), String> {
        if uncertain_add(&self.snapshot) != Some(id) {
            return Err("This add request is no longer available to retry.".into());
        }
        self.send(json!({"kind":"reconcile","request_id":id}))
    }

    pub fn discover_outputs(&self) -> Result<(), String> {
        self.send(json!({"kind":"discover", "backend":native_backend(), "endpoint":null}))
    }

    pub fn select_output(&self, player: &Player, endpoint: &str) -> Result<(), String> {
        if !player.output_setup.can_edit
            || !player
                .output_setup
                .devices
                .iter()
                .any(|device| device.endpoint == endpoint)
        {
            return Err("This output is unavailable. Refresh the list and choose again.".into());
        }
        let current = &self.snapshot["state"]["output"];
        let output = if current["endpoint"] == endpoint
            && current["backend"] == native_backend()
            && current["route"] == "system"
            && current["volume_mode"] == "software"
        {
            current.clone()
        } else {
            json!({
                "backend":native_backend(), "endpoint":endpoint, "route":"system",
                "device_id":"player-output", "profile_id":"listening", "period_frames":64,
                "buffer_frames":if cfg!(target_os = "macos") { 4096 } else { 256 },
                "volume_mode":"software", "fidelity":"compatible_conversion"
            })
        };
        self.send(
            json!({"kind":"control_edit","basis_token":self.snapshot["basis_token"],
            "command":{"method":"output.choose","output":output}}),
        )
    }

    fn select_track(&self, index: usize) -> Result<(), String> {
        if self.snapshot["flags"]["queue_edit_available"] != true {
            return Err("The queue changed. Choose the track again.".into());
        }
        let entry = entries(&self.snapshot)
            .get(index)
            .and_then(|entry| entry["id"].as_str())
            .ok_or("Choose an available track.")?;
        self.send(
            json!({"kind":"queue_edit","basis_token":self.snapshot["queue_basis_token"],
            "command":{"method":"queue.select","id":entry}}),
        )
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
            Action::RefreshOutputs => self.discover_outputs(),
            Action::PlayPause if player.playing => self.send(json!({"kind":"control_edit","basis_token":token,"command":{"method":"sessions.pause"}})),
            Action::PlayPause => play(player.current),
            Action::PlayTrack(i) if player.needs_output() => self.select_track(i),
            Action::PlayTrack(i) => play(Some(i)),
            Action::Next => play(player.current.and_then(|i| i.checked_add(1))),
            Action::Previous => play(player.current.map(|i|i.saturating_sub(1))),
            Action::SetVolume(_) if player.uncertain_add.is_some() => Err("Retry the unconfirmed add before changing volume.".into()),
            Action::SetVolume(segment) => self.send(json!({"kind":"set_volume","basis_token":token,"millidecibels":(i32::from(segment)-8)*4000,"ramp_frames":960})),
            _=>return None,
        })
    }
}

fn native_backend() -> &'static str {
    if cfg!(target_os = "macos") {
        "core_audio"
    } else {
        "alsa"
    }
}

fn output_setup(snapshot: &Value) -> OutputSetup {
    let state = &snapshot["state"];
    if snapshot["flags"]["connected"] != true {
        return OutputSetup {
            notice: snapshot["bridge_error"]
                .as_str()
                .or(snapshot["error"].as_str())
                .unwrap_or("Connecting to the audio engine…")
                .into(),
            ..Default::default()
        };
    }
    let discovery = &snapshot["discovery"];
    let observed = state["owner_id"].is_string()
        && discovery["owner_id"] == state["owner_id"]
        && discovery["backend"] == native_backend();
    let observation = &discovery["observation"];
    let backends = snapshot["capabilities"]["devices"]["backends"].as_array();
    let discoverable =
        backends.is_some_and(|backends| backends.iter().any(|backend| backend == native_backend()));
    let can_edit = discoverable && snapshot["flags"]["control_edit_available"] == true;
    let selected = state["output"]["endpoint"].as_str().map(str::to_owned);
    let mut setup = OutputSetup {
        selected,
        can_edit,
        approved: state["output_consented"] == true,
        ..Default::default()
    };
    if observed
        && observation["kind"] == "list"
        && let Some(devices) = observation["devices"].as_array()
    {
        for device in devices {
            let selection = &device["selection"];
            let Some(endpoint) = selection["endpoint"].as_str() else {
                continue;
            };
            if selection["backend"] != native_backend() || device["endpoint"] != endpoint {
                continue;
            }
            let name = device["display_name"]
                .as_str()
                .or_else(|| device["description"].as_str())
                .and_then(|text| text.lines().find(|line| !line.trim().is_empty()))
                .map(str::trim)
                .unwrap_or(endpoint);
            setup.devices.push(OutputDevice {
                endpoint: endpoint.into(),
                name: name.into(),
            });
        }
        if observation["complete"] == false {
            setup.notice = "Some outputs could not be listed. Refresh to retry.".into();
        } else if setup.devices.is_empty() {
            setup.notice = "No outputs found. Connect speakers or headphones and refresh.".into();
        }
    } else if observed && observation["kind"] == "failed" {
        setup.notice = observation["error"]["message"]
            .as_str()
            .unwrap_or("Could not list outputs. Refresh to retry.")
            .into();
    } else if backends.is_some() && !discoverable {
        setup.notice = "This engine cannot list local audio outputs.".into();
    } else {
        setup.notice = "Finding outputs…".into();
    }
    if let Some(error) = snapshot["error"].as_str() {
        setup.notice = error.to_owned();
    }
    setup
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

fn signal_format(format: &Value) -> Option<String> {
    let hz = format["sample_rate_hz"].as_f64()?;
    let layout = match &format["channels"] {
        v if v == "stereo" || v == 2 => "stereo".into(),
        v if v == "mono" || v == 1 => "mono".into(),
        v => format!("{} channels", v.as_u64()?),
    };
    let representation = match format["representation"].as_str()? {
        "signed16" => "16-bit",
        "signed24" => "24-bit",
        "signed32" => "32-bit",
        "float32" => "Float32",
        "float64" => "Float64",
        _ => return None,
    };
    Some(format!("{hz} Hz · {layout} · {representation}"))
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
    fn an_unconfirmed_add_preserves_specific_controller_errors_and_its_retry() {
        let mut engine = Engine {
            actions: None,
            finished: mpsc::channel().1,
            latest: Default::default(),
            snapshot: Value::Null,
        };
        let mut player = Player::empty();
        let snapshot = json!({
            "state":{"owner_id":"owner"}, "flags":{"attached":true},
            "receipts":[{"method":"queue.append","presentation":"uncertain","request_id":"file",
                         "owner_changed":false,"in_flight":false}],
        });
        for (key, message) in [
            (
                "observation_error",
                "The queue changed while reading its pages",
            ),
            ("error", "Couldn’t change output"),
            ("bridge_error", "Engine controller exited"),
        ] {
            let mut observation = snapshot.clone();
            if key == "observation_error" {
                observation["error"] = json!("Request Uncertain; inspect its retained receipt");
            }
            observation[key] = json!(message);
            *engine.latest.lock().unwrap() = Some(Ok(observation));
            assert!(engine.observe(&mut player));
            assert_eq!(player.engine_status.as_deref(), Some(message));
            assert_eq!(player.uncertain_add.as_deref(), Some("file"));
        }
    }

    #[test]
    fn retry_only_submits_the_rendered_unconfirmed_add() {
        let (actions, requests) = mpsc::sync_channel(1);
        let mut engine = Engine {
            actions: Some(actions),
            finished: mpsc::channel().1,
            latest: Default::default(),
            snapshot: json!({
                "flags":{"attached":true,"connected":false}, "state":{"owner_id":"owner"},
                "receipts":[{"method":"queue.append_directory","presentation":"uncertain",
                    "request_id":"album","owner_changed":false,"in_flight":false}]
            }),
        };
        engine.retry_add("album").unwrap();
        assert_eq!(
            requests.try_recv().unwrap(),
            json!({"version":1,"kind":"reconcile","request_id":"album"})
        );
        for (field, changed) in [
            ("request_id", json!("later")),
            ("method", json!("volume.set_guarded")),
            ("owner_changed", json!(true)),
            ("in_flight", json!(true)),
            ("presentation", json!("applied")),
        ] {
            let saved = std::mem::replace(&mut engine.snapshot["receipts"][0][field], changed);
            assert!(engine.retry_add("album").is_err());
            assert!(requests.try_recv().is_err());
            engine.snapshot["receipts"][0][field] = saved;
        }
    }

    #[test]
    fn a_terminal_transport_cannot_present_the_last_pcm_backend_as_open() {
        let state: Value = serde_json::from_str(include_str!(
            "../../../macos/Tests/fixtures/listener-signal-state.json"
        ))
        .unwrap();
        let mut engine = Engine {
            actions: None,
            finished: mpsc::channel().1,
            latest: Default::default(),
            snapshot: json!({"state":state,"flags":{"connected":true}}),
        };
        assert!(
            engine
                .signal_rows()
                .iter()
                .any(|(label, value)| *label == "Output client"
                    && value.contains("ALSA")
                    && value.contains("48000 Hz"))
        );
        for transport in ["failed", "suspended", "reconfiguring"] {
            engine.snapshot["state"]["transport"] = json!(transport);
            assert!(
                engine
                    .signal_rows()
                    .iter()
                    .all(|(label, _)| *label != "Output client")
            );
        }
    }

    #[test]
    fn a_normal_launch_uses_the_private_runtime_and_packaged_engine() {
        let bridge = Path::new("/app/earph-player-bridge");
        let first = |configured: Option<&str>| {
            initial_request(
                None,
                configured.map(PathBuf::from),
                Some("/home/listener".into()),
                bridge,
            )
            .unwrap()
        };
        assert_eq!(
            first(None),
            json!({"version":1, "kind":"launch",
            "runtime":"/home/listener/.earph", "executable":"/app/earph-engine"})
        );
        assert_eq!(first(Some("/tmp/preview"))["runtime"], "/tmp/preview");
    }

    #[test]
    fn explicit_attach_uses_only_the_named_runtime() {
        let request = initial_request(
            Some("/tmp/owner".into()),
            Some("/tmp/preview".into()),
            None,
            Path::new("/app/bridge"),
        )
        .unwrap();
        assert_eq!(
            request,
            json!({"version":1, "kind":"attach", "runtime":"/tmp/owner"})
        );
    }

    #[test]
    fn output_discovery_uses_only_selectable_endpoints_from_the_observed_owner() {
        let mut snapshot = json!({
            "flags":{"connected":true,"control_edit_available":true},
            "capabilities":{"devices":{"backends":[native_backend()]}},
            "state":{"owner_id":"current"},
            "discovery":{"owner_id":"current","backend":native_backend(),"observation":{
                "kind":"list", "complete":false, "devices":[
                    {"endpoint":"one","description":"Speakers\nDevice details","selection":{"backend":native_backend(),"endpoint":"one"}},
                    {"endpoint":"two","display_name":"Headphones","selection":null},
                    {"endpoint":"three","selection":{"backend":native_backend(),"endpoint":"changed"}}
                ]
            }}
        });
        let setup = output_setup(&snapshot);
        assert_eq!(
            setup.devices,
            [OutputDevice {
                endpoint: "one".into(),
                name: "Speakers".into()
            }]
        );
        assert!(setup.notice.contains("Some outputs"));
        assert!(setup.can_edit);
        let caps = snapshot["capabilities"].take();
        assert!(!output_setup(&snapshot).can_edit);
        snapshot["capabilities"] = caps;
        snapshot["discovery"]["owner_id"] = json!("previous");
        assert!(output_setup(&snapshot).devices.is_empty());
        snapshot["discovery"]["owner_id"] = json!("current");
        snapshot["state"]["output"] = json!({"endpoint":"one"});
        snapshot["state"]["output_consented"] = json!(true);
        snapshot["flags"]["connected"] = json!(false);
        let disconnected = output_setup(&snapshot);
        assert!(disconnected.devices.is_empty());
        assert!(disconnected.selected.is_none());
        assert!(!disconnected.approved && !disconnected.can_edit);
    }

    #[test]
    fn choosing_an_output_once_uses_the_rendered_endpoint_and_owner_basis() {
        let (actions, requests) = mpsc::sync_channel(2);
        let mut engine = Engine {
            actions: Some(actions),
            finished: mpsc::channel().1,
            latest: Default::default(),
            snapshot: json!({
                "basis_token":"playing", "flags":{"connected":true,"control_edit_available":true},
            "capabilities":{"devices":{"backends":[native_backend()]}},
                "state":{"owner_id":"owner","transport":"playing"},
                "discovery":{"owner_id":"owner","backend":native_backend(),"observation":{
                    "kind":"list","complete":true,"devices":[{"endpoint":"sink","selection":{"backend":native_backend(),"endpoint":"sink"}}]
                }}
            }),
        };
        let mut player = Player::empty();
        player.output_setup = output_setup(&engine.snapshot);
        assert!(engine.select_output(&player, "removed").is_err());
        engine.select_output(&player, "sink").unwrap();
        let choose = requests.try_recv().unwrap();
        assert_eq!(choose["kind"], "control_edit");
        assert_eq!(choose["basis_token"], "playing");
        assert_eq!(choose["command"]["method"], "output.choose");
        assert_eq!(choose["command"]["output"]["endpoint"], "sink");
        assert!(requests.try_recv().is_err());

        engine.snapshot["basis_token"] = json!("restored");
        engine.snapshot["state"]["output"] = json!({"backend":native_backend(),"endpoint":"sink","device_id":"restored-device","profile_id":"restored-profile",
            "route":"system","period_frames":128,"buffer_frames":2048,"volume_mode":"software","fidelity":"compatible_conversion"});
        player.output_setup = output_setup(&engine.snapshot);
        engine.select_output(&player, "sink").unwrap();
        let restored = requests.try_recv().unwrap();
        assert_eq!(restored["basis_token"], "restored");
        assert_eq!(restored["command"]["method"], "output.choose");
        assert_eq!(
            restored["command"]["output"],
            engine.snapshot["state"]["output"]
        );
        assert!(requests.try_recv().is_err());
    }

    #[test]
    fn the_output_palette_shows_why_the_owner_refused_a_device() {
        let snapshot = json!({
            "flags":{"connected":true,"control_edit_available":true},
            "capabilities":{"devices":{"backends":[native_backend()]}},
            "state":{"owner_id":"owner"},
            "error":"Headphones disconnected. Select an available output."
        });
        assert_eq!(
            output_setup(&snapshot).notice,
            snapshot["error"].as_str().unwrap()
        );
    }

    #[test]
    fn unapproved_track_click_selects_the_row_before_discovering_outputs() {
        let (actions, requests) = mpsc::sync_channel(3);
        let snapshot = json!({
            "flags":{"connected":true,"control_edit_available":true,"queue_edit_available":true},
            "capabilities":{"devices":{"backends":[native_backend()]}},
            "state":{"owner_id":"owner","revision":4},
            "queue":{"selected":"first","entries":[{"id":"first"},{"id":"second"}]},
            "basis_token":"observed-state", "queue_basis_token":"observed-queue"
        });
        let mut engine = Engine {
            actions: Some(actions),
            finished: mpsc::channel().1,
            latest: Default::default(),
            snapshot: Value::Null,
        };
        let mut player = Player::empty();
        *engine.latest.lock().unwrap() = Some(Ok(snapshot.clone()));
        assert!(engine.observe(&mut player));
        assert!(player.needs_output());
        engine
            .transport(Action::PlayTrack(1), &player)
            .unwrap()
            .unwrap();
        assert_eq!(
            requests.try_recv().unwrap(),
            json!({
                "version":1,"kind":"queue_edit","basis_token":"observed-queue",
                "command":{"method":"queue.select","id":"second"}
            })
        );
        assert_eq!(player.current, Some(0));
        assert!(requests.try_recv().is_err());
        player.output_open = true;
        let mut selected = snapshot;
        selected["queue"]["selected"] = json!("second");
        selected["state"]["revision"] = json!(5);
        *engine.latest.lock().unwrap() = Some(Ok(selected));
        assert!(engine.observe(&mut player));
        assert_eq!(player.current, Some(1));
        assert_eq!(requests.try_recv().unwrap()["kind"], "discover");
        assert!(requests.try_recv().is_err());
    }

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
