// ABOUTME: Exercises the product Play action through a real owner and private software capture.
// ABOUTME: Verifies automatic preparation, explicit consent, cancellation, and exact request ownership.
#![cfg(target_os = "linux")]
#[path = "../../earph-media/tests/support/album.rs"]
mod album;
mod common;
#[allow(dead_code)]
#[path = "../../earph-media/tests/support/dsd.rs"]
mod dsd_containers;
use common::{process::ProcessOwner, unique};
use earph_core::{
    control::{Command, OutputBackend, OutputConfiguration, OutputRoute},
    ids::{DeviceId, ProfileId},
    safety::{FidelityPolicy, VolumeMode},
};
use earph_desktop::{
    Presentation, TransportView,
    gui::{GuiController, UiIntent},
};
use std::{
    fs,
    io::{Read, Write},
    path::PathBuf,
    sync::Arc,
    thread,
    time::{Duration, Instant},
};

#[track_caller]
fn until(gui: &mut GuiController, predicate: impl Fn(&GuiController) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(12);
    loop {
        gui.tick(Instant::now());
        if predicate(gui) {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "Play deadline: {:?}; uncertain {:?}; {:?}",
            gui.error(),
            common::uncertain_receipts(gui),
            gui.state()
        );
        thread::sleep(Duration::from_millis(2));
    }
}
#[track_caller]
fn settle(gui: &mut GuiController) {
    until(gui, |g| g.queue_edit_available() && !g.busy());
}
#[track_caller]
fn edit(gui: &mut GuiController, command: Command) {
    settle(gui);
    gui.handle(UiIntent::ControlEdit {
        basis: Arc::new(gui.state().unwrap().clone()),
        command,
    });
    assert!(gui.error().is_none(), "{:?}", gui.error());
    settle(gui);
}
struct Playback {
    owner: ProcessOwner,
    _proxy: Option<common::proxy::Proxy>,
    _consumer: Option<PacedCapture>,
    gui: GuiController,
    capture: PathBuf,
    frames: u32,
}
struct PacedCapture {
    wake: Option<fs::File>,
    join: Option<thread::JoinHandle<()>>,
}
impl PacedCapture {
    fn start(fifo: &std::path::Path, capture: PathBuf) -> Self {
        assert!(
            std::process::Command::new("/usr/bin/mkfifo")
                .arg(fifo)
                .status()
                .unwrap()
                .success()
        );
        let wake = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(fifo)
            .unwrap();
        let mut reader = fs::File::open(fifo).unwrap();
        let join = thread::spawn(move || {
            let mut output = fs::File::create(capture).unwrap();
            let mut bytes = [0u8; 256];
            loop {
                let count = reader.read(&mut bytes).unwrap();
                if count == 0 {
                    break;
                }
                output.write_all(&bytes[..count]).unwrap();
                thread::sleep(Duration::from_millis(2));
            }
        });
        Self {
            wake: Some(wake),
            join: Some(join),
        }
    }
}
impl Drop for PacedCapture {
    fn drop(&mut self) {
        self.wake.take();
        if self.join.take().unwrap().join().is_err() && !thread::panicking() {
            panic!("Private capture consumer failed");
        }
    }
}
fn stereo_tone(frames: u32, left: i16) -> Vec<u8> {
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
        wav.extend_from_slice(&left.to_le_bytes());
        wav.extend_from_slice(&(-left).to_le_bytes());
    }
    wav
}

impl Playback {
    fn new(consent: bool) -> Self {
        Self::with_frames(consent, 48000)
    }
    fn with_frames(consent: bool, frames: u32) -> Self {
        Self::with_capture(consent, frames, frames > 48000)
    }
    fn with_capture(consent: bool, frames: u32, use_fifo: bool) -> Self {
        let directory = earph_test::directory();
        let config = directory.join("alsa.conf");
        let capture = directory.join("capture.pcm");
        // A private FIFO gives long-source tests bounded native backpressure.
        // Its reader keeps native progress observable without assuming null-device timing.
        let fifo = directory.join("capture.fifo");
        let consumer = use_fifo.then(|| PacedCapture::start(&fifo, capture.clone()));
        let destination = if consumer.is_some() { &fifo } else { &capture };
        let endpoint = unique();
        fs::write(&config, format!("pcm.null {{ type null }}\npcm.{endpoint} {{ type file slave.pcm null file \"{}\" format raw }}\n", destination.display())).unwrap();
        let source = directory.join("tone.wav");
        let wav = stereo_tone(frames, 1000);
        fs::write(&source, wav).unwrap();
        let owner = ProcessOwner::with_configuration(Some(&config));
        let proxy = (frames > 48000).then(|| common::proxy::Proxy::forward(owner.runtime.clone()));
        let runtime = proxy
            .as_ref()
            .map_or(&owner.runtime, |proxy| &proxy.runtime);
        if proxy.is_some() {
            println!("Real owner relay artifacts: {}", runtime.display());
        }
        let mut gui = GuiController::new();
        gui.handle(UiIntent::Attach {
            runtime: runtime.to_str().unwrap().into(),
        });
        settle(&mut gui);
        let output = OutputConfiguration {
            backend: OutputBackend::Alsa,
            route: OutputRoute::System,
            endpoint,
            device_id: DeviceId::new("product-play-capture").unwrap(),
            profile_id: ProfileId::new("product-play-profile").unwrap(),
            period_frames: 64,
            buffer_frames: 256,
            volume_mode: VolumeMode::Software,
            fidelity: FidelityPolicy::CompatibleConversion,
        };
        edit(
            &mut gui,
            Command::OutputSelect {
                output: output.clone(),
            },
        );
        if consent {
            edit(
                &mut gui,
                Command::OutputConsent {
                    device_id: output.device_id,
                    profile_id: output.profile_id,
                },
            );
        }
        gui.handle(UiIntent::QueueEdit {
            basis: Arc::new(gui.state().unwrap().clone()),
            command: Command::QueueAppend {
                path: source.to_str().unwrap().into(),
            },
        });
        settle(&mut gui);
        assert!(gui.queue().unwrap().selected.is_none());
        Self {
            owner,
            _proxy: proxy,
            _consumer: consumer,
            gui,
            capture,
            frames,
        }
    }
    fn play(&mut self) {
        self.gui.handle(UiIntent::PlayLocal {
            basis: Arc::new(self.gui.state().unwrap().clone()),
            takeover: false,
            entry_id: None,
        });
    }
    fn close(&mut self) {
        self.gui.handle(UiIntent::CloseController);
        until(&mut self.gui, GuiController::ready_to_close);
        self.owner.stop().unwrap();
    }
}

#[test]
fn active_cover_reaches_the_native_bridge_and_the_queue_texture_and_clears_on_stop() {
    let mut p = Playback::new(true);
    let entry = p.gui.queue().unwrap().entries[0].clone();
    fs::write(&entry.path, album::flac_with_large_cover()).unwrap();
    p.gui.handle(UiIntent::QueueEdit {
        basis: Arc::new(p.gui.state().unwrap().clone()),
        command: Command::QueueSelect {
            id: Some(entry.id.clone()),
        },
    });
    settle(&mut p.gui);
    p.gui.handle(UiIntent::StartLocal {
        basis: Arc::new(p.gui.state().unwrap().clone()),
        takeover: false,
    });
    until(&mut p.gui, |gui| gui.queue_cover().is_some());
    let cover = p.gui.queue_cover().unwrap();
    assert_eq!(cover.entry_id, entry.id);
    let rgba = cover.image.pixels().unwrap();
    let mut ui = common::widgets::view_frame(p.owner.runtime.to_str().unwrap(), "Queue");
    let pixels_match = ui.textures_delta.set.values().flatten().any(|delta| {
        let eframe::egui::epaint::ImageData::Color(image) = &delta.image;
        image.size == [96, 96]
            && image
                .pixels
                .iter()
                .zip(rgba.as_chunks::<4>().0)
                .all(|(rendered, expected)| &rendered.to_array() == expected)
    });
    ui.textures_delta.clear();
    assert!(
        pixels_match,
        "the real Queue texture must contain every captured cover pixel"
    );
    let bridge = earph_desktop::gui::NativeController::new();
    bridge
        .send(
            serde_json::json!({"version":1,"kind":"attach","runtime":p.owner.runtime}).to_string(),
        )
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    let native = loop {
        let snap: serde_json::Value = serde_json::from_str(&bridge.tick().unwrap()).unwrap();
        if snap["queue_cover"].is_object() {
            break snap;
        }
        assert!(
            Instant::now() < deadline,
            "native bridge must expose the active cover"
        );
        thread::sleep(Duration::from_millis(10));
    };
    assert_eq!(native["queue_cover"]["entry_id"], entry.id.as_str());
    assert_eq!(native["queue_cover"]["rgba"], cover.image.rgba.as_ref());
    assert!(native["queue_cover"].get("detail_png").is_none());
    // Exercise this bridge with either the shipping owner or a previous owner executable.
    let client =
        earph_desktop::OwnerClient::attach(p.owner.runtime.to_str().unwrap().into()).unwrap();
    let request = common::query(Command::QueueCover {
        include_detail: true,
    });
    let id = native["queue_cover"]["detail_id"].as_u64();
    match client.request(&request).unwrap() {
        earph_desktop::Reply::Receipt(read) => {
            let Some(earph_desktop::ResultView::QueueCover(read)) = read.result else {
                panic!("expected an applied cover read")
            };
            let expected = read.cover.unwrap();
            let detail = expected.image.detail_png.as_ref().unwrap();
            assert_eq!(cover.image.detail_png.as_ref(), Some(detail));
            assert_eq!(
                bridge.cover_detail(id.unwrap()).unwrap().as_ref(),
                Some(detail)
            );
        }
        earph_desktop::Reply::OwnerError(reply) => {
            assert_eq!(reply.error.code, earph_core::ErrorCode::AssetInvalid);
            assert_eq!(reply.error.message, "invalid command document");
            assert!(id.is_none() && cover.image.detail_png.is_none());
        }
    }
    let next_tick = bridge.tick().unwrap();
    assert!(!next_tick.contains("detail_png"));
    let next: serde_json::Value = serde_json::from_str(&next_tick).unwrap();
    assert_eq!(next["queue_cover"]["detail_id"].as_u64(), id);
    fs::write(
        p.owner.artifacts.join("native-cover.json"),
        serde_json::to_vec(&native).unwrap(),
    )
    .unwrap();
    p.gui.handle(UiIntent::Stop);
    until(&mut p.gui, |gui| {
        gui.state().is_some_and(|state| state.source.is_none()) && gui.queue_cover().is_none()
    });
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let snap: serde_json::Value = serde_json::from_str(&bridge.tick().unwrap()).unwrap();
        if snap["state"]["source"].is_null() && snap["queue_cover"].is_null() {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "the stopped bridge must clear its cover"
        );
        thread::sleep(Duration::from_millis(10));
    }
    if let Some(id) = id {
        assert!(bridge.cover_detail(id).unwrap().is_none());
    }
    p.close();
}

#[test]
fn changed_cover_basis_retries_the_stale_queue_read() {
    let mut p = Playback::new(true);
    let entry = p.gui.queue().unwrap().entries[0].clone();
    p.gui.handle(UiIntent::QueueEdit {
        basis: Arc::new(p.gui.state().unwrap().clone()),
        command: Command::QueueSelect { id: Some(entry.id) },
    });
    settle(&mut p.gui);
    p.gui.handle(UiIntent::StartLocal {
        basis: Arc::new(p.gui.state().unwrap().clone()),
        takeover: false,
    });
    until(&mut p.gui, |gui| {
        !gui.queue_stale()
            && gui
                .state()
                .is_some_and(|state| state.active_entry_id.is_some())
            && gui.queue().is_some_and(|queue| {
                matches!(
                    queue.entries[0].status,
                    earph_core::queue::PreparationStatus::Ready { .. }
                )
            })
    });

    // Relay the first valid page only after another listener changes its revision.
    let proxy = common::proxy::Proxy::hold_first_queue_reply(p.owner.runtime.clone());
    let mut observer = GuiController::new();
    observer.handle(UiIntent::Attach {
        runtime: proxy.runtime.to_str().unwrap().into(),
    });
    until(&mut observer, |_| proxy.entered.try_recv().is_ok());
    p.gui.handle(UiIntent::QueueEdit {
        basis: Arc::new(p.gui.state().unwrap().clone()),
        command: Command::QueueAppend { path: entry.path },
    });
    until(&mut p.gui, |gui| {
        gui.queue().is_some_and(|queue| queue.total == 2)
    });
    proxy.release();
    until(&mut observer, |gui| {
        gui.queue_stale()
            && [gui.observation_error(), gui.error()]
                .contains(&Some("Playback changed before reading the current cover"))
    });
    until(&mut observer, |gui| {
        !gui.queue_stale() && gui.queue().is_some_and(|queue| queue.total == 2)
    });
    observer.handle(UiIntent::CloseController);
    until(&mut observer, GuiController::ready_to_close);
    p.close();
}

#[test]
fn prepared_local_track_displays_embedded_title_and_artist_in_queue() {
    let mut p = Playback::new(true);
    let entry = p.gui.queue().unwrap().entries[0].clone();
    let mut wav = fs::read(&entry.path).unwrap();
    let mut info = b"INFO".to_vec();
    for (key, value) in [(b"INAM", "Signal at dawn"), (b"IART", "Night crew")] {
        info.extend(key);
        let bytes = value.as_bytes();
        info.extend_from_slice(&((bytes.len() + 1) as u32).to_le_bytes());
        info.extend_from_slice(bytes);
        info.push(0);
        if !info.len().is_multiple_of(2) {
            info.push(0);
        }
    }
    let chunk = [
        b"LIST".as_slice(),
        &(info.len() as u32).to_le_bytes(),
        &info,
    ]
    .concat();
    wav.splice(36..36, chunk);
    let size = (wav.len() - 8) as u32;
    wav[4..8].copy_from_slice(&size.to_le_bytes());
    fs::write(&entry.path, wav).unwrap();
    p.gui.handle(UiIntent::QueueEdit {
        basis: Arc::new(p.gui.state().unwrap().clone()),
        command: Command::QueueSelect { id: Some(entry.id) },
    });
    settle(&mut p.gui);
    p.gui.handle(UiIntent::StartLocal {
        basis: Arc::new(p.gui.state().unwrap().clone()),
        takeover: false,
    });
    until(&mut p.gui, |gui| {
        !gui.queue_stale()
            && gui.queue().is_some_and(|queue| {
                matches!(
                    queue.entries[0].status,
                    earph_core::queue::PreparationStatus::Ready { .. }
                )
            })
    });
    let labels = common::widgets::view_labels(p.owner.runtime.to_str().unwrap(), "Queue");
    for text in ["1. Signal at dawn", "Night crew"] {
        assert!(
            labels.iter().any(|label| label == text),
            "missing queue label {text}"
        );
    }
    p.close();
}

#[test]
fn queue_play_button_outputs_the_highlighted_track() {
    use eframe::{App, egui};
    let mut p = Playback::new(true);
    let original = &p.gui.queue().unwrap().entries[0].path;
    let mut wav = fs::read(original).unwrap();
    for frame in wav[44..].as_chunks_mut::<4>().0 {
        frame.rotate_left(2);
    }
    let selected = p.owner.artifacts.join("selected.wav");
    fs::write(&selected, wav).unwrap();
    p.gui.handle(UiIntent::QueueEdit {
        basis: Arc::new(p.gui.state().unwrap().clone()),
        command: Command::QueueAppend {
            path: selected.to_str().unwrap().into(),
        },
    });
    settle(&mut p.gui);
    let id = p.gui.queue().unwrap().entries[1].id.clone();
    p.gui.handle(UiIntent::QueueEdit {
        basis: Arc::new(p.gui.state().unwrap().clone()),
        command: Command::QueueSelect { id: Some(id) },
    });
    settle(&mut p.gui);

    let context = egui::Context::default();
    context.enable_accesskit();
    let mut app = earph_desktop::gui::GuiApp::new(std::mem::take(&mut p.gui));
    let mut frame = eframe::Frame::_new_kittest();
    let mut draw = |events| {
        let mut output = context.run_ui(
            egui::RawInput {
                events,
                ..Default::default()
            },
            |ui| app.ui(ui, &mut frame),
        );
        output.textures_delta.clear();
        output.platform_output.accesskit_update.unwrap()
    };
    let mut tree = draw(vec![]);
    for label in ["Queue", "Play"] {
        let target = tree
            .nodes
            .iter()
            .find(|(_, node)| {
                node.role() != egui::accesskit::Role::TextRun && node.label() == Some(label)
            })
            .unwrap_or_else(|| panic!("missing {label}"));
        assert!(!target.1.is_disabled(), "{label}");
        tree = draw(vec![egui::Event::AccessKitActionRequest(
            egui::accesskit::ActionRequest {
                action: egui::accesskit::Action::Click,
                target_tree: tree.tree_id,
                target_node: target.0,
                data: None,
            },
        )]);
    }
    let deadline = Instant::now() + Duration::from_secs(12);
    while fs::metadata(&p.capture).map(|m| m.len()).unwrap_or(0) < u64::from(p.frames) * 4 {
        draw(vec![]);
        assert!(
            Instant::now() < deadline,
            "Play did not produce the selected track"
        );
        thread::sleep(Duration::from_millis(4));
    }
    let pcm = fs::read(&p.capture).unwrap();
    assert_eq!(pcm.len(), p.frames as usize * 4);
    let samples: Vec<_> = pcm
        .as_chunks::<4>()
        .0
        .iter()
        .map(|s| i16::from_le_bytes([s[0], s[1]]))
        .collect();
    assert!(samples.iter().all(|s| *s <= 0) && samples.iter().any(|s| *s < 0));
    drop(app);
    p.owner.stop().unwrap();
}

#[test]
fn one_play_starts_the_first_unselected_file_and_unmutes_once_after_preparation() {
    let mut p = Playback::new(true);
    assert!(p.gui.play_local_available());
    p.play();
    assert!(p.gui.error().is_none(), "{:?}", p.gui.error());
    until(&mut p.gui, |g| {
        !g.play_local_pending()
            && g.receipts().any(|r| {
                matches!(r.request.envelope().payload, Command::Mute { muted: false })
                    && r.presentation == Presentation::Applied
            })
    });
    until(&mut p.gui, |g| {
        g.state()
            .is_some_and(|s| s.transport == TransportView::Idle)
    });
    let pcm = fs::read(&p.capture).unwrap();
    assert_eq!(pcm.len(), p.frames as usize * 4);
    assert!(pcm.iter().any(|b| *b != 0));
    assert_eq!(
        p.gui
            .receipts()
            .filter(|r| matches!(r.request.envelope().payload, Command::Start { .. }))
            .count(),
        1
    );
    assert_eq!(
        p.gui
            .receipts()
            .filter(|r| matches!(r.request.envelope().payload, Command::Mute { muted: false }))
            .count(),
        1
    );
    p.close();
}

#[test]
fn play_never_supplies_output_consent() {
    let mut p = Playback::new(false);
    assert!(!p.gui.play_local_available());
    p.play();
    assert!(p.gui.error().is_some());
    assert!(!p.gui.play_local_pending());
    assert!(!p.gui.receipts().any(|r| matches!(
        r.request.envelope().payload,
        Command::Start { .. } | Command::OutputConsent { .. }
    )));
    assert!(!p.capture.exists());
    p.close();
}

#[test]
fn a_rejected_output_edit_explains_why_the_active_route_stayed_put() {
    let mut p = Playback::with_frames(true, 48000 * 30);
    p.play();
    until(&mut p.gui, |g| {
        g.control_edit_available()
            && g.state()
                .is_some_and(|s| s.transport == TransportView::Playing && !s.muted)
    });
    let state = p.gui.state().unwrap().clone();
    let mut output = state.output.clone().unwrap();
    output.endpoint = unique();
    p.gui.handle(UiIntent::ControlEdit {
        basis: Arc::new(state.clone()),
        command: Command::OutputSelect { output },
    });
    until(&mut p.gui, |g| g.action_error().is_some());
    assert!(
        p.gui
            .action_error()
            .unwrap()
            .contains("stop the active session before changing the output"),
        "{:?}",
        p.gui.action_error()
    );
    assert_eq!(p.gui.state().unwrap().output, state.output);
    p.close();
}

#[test]
fn mute_cancels_play_before_the_start_preflight_completes() {
    let mut p = Playback::new(true);
    p.play();
    p.gui.handle(UiIntent::Mute);
    until(&mut p.gui, |g| !g.busy());
    assert!(!p.gui.play_local_pending());
    assert!(
        !p.gui
            .receipts()
            .any(|r| matches!(r.request.envelope().payload, Command::Mute { muted: false }))
    );
    assert!(!p.capture.exists());
    p.close();
}

#[test]
fn stop_cancels_an_accepted_start_even_before_its_source_is_observed() {
    let mut p = Playback::new(true);
    p.play();
    until(&mut p.gui, |g| {
        g.receipts().any(|r| {
            matches!(r.request.envelope().payload, Command::Start { .. })
                && r.presentation == Presentation::Accepted
                && !r.in_flight
        })
    });
    p.gui.handle(UiIntent::Stop);
    until(&mut p.gui, |g| {
        !g.busy()
            && g.state()
                .is_some_and(|s| s.session_id.is_none() && s.transport == TransportView::Idle)
    });
    assert!(!p.gui.play_local_pending());
    assert!(
        !p.gui
            .receipts()
            .any(|r| matches!(r.request.envelope().payload, Command::Mute { muted: false }))
    );
    assert_eq!(fs::metadata(&p.capture).map(|m| m.len()).unwrap_or(0), 0);
    p.close();
}

#[test]
fn failed_output_open_shows_recovery_without_selecting_or_approving_another_output() {
    let mut p = Playback::new(false);
    let mut output = p.gui.state().unwrap().output.clone().unwrap();
    output.endpoint = "absent-from-private-alsa-config".into();
    edit(
        &mut p.gui,
        Command::OutputSelect {
            output: output.clone(),
        },
    );
    edit(
        &mut p.gui,
        Command::OutputConsent {
            device_id: output.device_id.clone(),
            profile_id: output.profile_id.clone(),
        },
    );
    p.play();
    until(&mut p.gui, |g| {
        g.state()
            .is_some_and(|state| state.transport == TransportView::Failed)
    });
    let failed = p.gui.state().unwrap();
    assert!(failed.muted);
    assert!(!failed.output_consented);
    assert_eq!(failed.output.as_ref(), Some(&output));

    let native = earph_desktop::gui::NativeController::new();
    native
        .send(
            serde_json::json!({"version":1,"kind":"attach","runtime":p.owner.runtime}).to_string(),
        )
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(8);
    loop {
        let read: serde_json::Value = serde_json::from_str(&native.tick().unwrap()).unwrap();
        if read["flags"]["connected"] == true && read["state"]["transport"] == "failed" {
            let guidance = read["output_recovery"]
                .as_str()
                .expect("output recovery choices");
            assert!(guidance.contains("another output"), "{guidance}");
            assert!(guidance.contains("approve"), "{guidance}");
            break;
        }
        assert!(Instant::now() < deadline, "{read}");
        thread::sleep(Duration::from_millis(4));
    }
    assert_eq!(fs::metadata(&p.capture).map(|m| m.len()).unwrap_or(0), 0);
    drop(native);
    p.close();
}

#[test]
fn missing_source_fails_without_an_unmute_or_a_generic_receipt_message() {
    let mut p = Playback::new(true);
    p.gui.handle(UiIntent::QueueEdit {
        basis: Arc::new(p.gui.state().unwrap().clone()),
        command: Command::QueueAppend {
            path: p
                .owner
                .artifacts
                .join("missing.wav")
                .to_str()
                .unwrap()
                .into(),
        },
    });
    settle(&mut p.gui);
    let selected = p.gui.queue().unwrap().entries.last().unwrap().id.clone();
    p.gui.handle(UiIntent::QueueEdit {
        basis: Arc::new(p.gui.state().unwrap().clone()),
        command: Command::QueueSelect { id: Some(selected) },
    });
    settle(&mut p.gui);
    p.play();
    // Let the owner finish opening the missing file before the desktop observes its next reply.
    until(&mut p.gui, |g| {
        g.receipts()
            .any(|record| matches!(record.request.envelope().payload, Command::Start { .. }))
    });
    let client =
        earph_desktop::OwnerClient::attach(p.owner.runtime.to_str().unwrap().to_owned()).unwrap();
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        let earph_desktop::Reply::Receipt(reply) =
            client.request(&common::query(Command::State)).unwrap()
        else {
            panic!("missing owner state")
        };
        if reply.state().unwrap().transport == TransportView::Failed {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "owner did not report the missing file"
        );
        thread::sleep(Duration::from_millis(2));
    }
    until(&mut p.gui, |g| {
        !g.play_local_pending() && g.error().is_some()
    });
    let message = p.gui.error().unwrap();
    assert!(message.contains("File not found"), "{message}");
    let labels = common::widgets::view_labels(p.owner.runtime.to_str().unwrap(), "Queue");
    assert!(labels.iter().any(|label| label.ends_with(". missing.wav")));
    assert!(
        labels
            .iter()
            .any(|label| label == "Couldn’t read this file")
    );
    assert!(
        !p.gui
            .receipts()
            .any(|r| matches!(r.request.envelope().payload, Command::Mute { muted: false }))
    );
    assert_eq!(fs::metadata(&p.capture).map(|m| m.len()).unwrap_or(0), 0);
    p.close();
}

#[test]
fn another_controller_changing_selection_before_start_cannot_start_its_track() {
    preflight_must_keep_the_clicked_track(false);
}

#[test]
fn another_controller_changing_selection_after_select_cannot_start_its_track() {
    preflight_must_keep_the_clicked_track(true);
}

fn preflight_must_keep_the_clicked_track(after_select: bool) {
    let mut p = Playback::new(true);
    let first = p.gui.queue().unwrap().entries[0].clone();
    p.gui.handle(UiIntent::QueueEdit {
        basis: Arc::new(p.gui.state().unwrap().clone()),
        command: Command::QueueAppend {
            path: first.path.clone(),
        },
    });
    settle(&mut p.gui);
    let rendered = Arc::new(p.gui.state().unwrap().clone());
    let other = p.gui.queue().unwrap().entries[1].id.clone();
    let second_controller =
        earph_desktop::OwnerClient::attach(p.owner.runtime.to_str().unwrap().into()).unwrap();
    let click = || UiIntent::PlayLocal {
        basis: rendered.clone(),
        takeover: false,
        entry_id: Some(if after_select {
            other.clone()
        } else {
            first.id.clone()
        }),
    };
    if after_select {
        p.gui.handle(click());
        until(&mut p.gui, |gui| {
            gui.receipts().any(|r| matches!(
            &r.request.envelope().payload, Command::QueueSelect { id: Some(id) } if *id == other
        ))
        });
    }
    let deadline = Instant::now() + Duration::from_secs(8);
    let state = loop {
        let earph_desktop::Reply::Receipt(r) = second_controller
            .request(&common::query(Command::State))
            .unwrap()
        else {
            panic!("state receipt");
        };
        let Some(earph_desktop::ResultView::State(state)) = r.result else {
            panic!("owner state");
        };
        if !after_select || state.revision > rendered.revision {
            break state;
        }
        assert!(Instant::now() < deadline);
        thread::sleep(Duration::from_millis(1));
    };
    let select = earph_desktop::Request::mutation(
        earph_core::ids::RequestId::new(unique()).unwrap(),
        &state,
        Command::QueueSelect {
            id: Some(if after_select {
                first.id.clone()
            } else {
                other.clone()
            }),
        },
    )
    .unwrap();
    assert!(
        matches!(second_controller.request(&select).unwrap(), earph_desktop::Reply::Receipt(r) if r.status == earph_desktop::ReplyStatus::Applied)
    );
    if !after_select {
        p.gui.handle(click());
    }
    until(&mut p.gui, |gui| {
        !gui.play_local_pending() && gui.error().is_some()
    });
    assert!(
        !p.gui
            .receipts()
            .any(|r| matches!(r.request.envelope().payload, Command::Start { .. })),
        "Opened the other controller’s selection"
    );
    assert!(!p.capture.exists());
    p.close();
}

#[test]
fn a_stale_play_basis_never_starts_a_source() {
    let mut p = Playback::new(true);
    let basis = Arc::new(p.gui.state().unwrap().clone());
    edit(
        &mut p.gui,
        Command::VolumeCaps {
            software_millidecibels: -30000,
            hardware_millidecibels: None,
        },
    );
    p.gui.handle(UiIntent::PlayLocal {
        basis,
        takeover: false,
        entry_id: None,
    });
    assert!(p.gui.error().is_some());
    assert!(!p.gui.play_local_pending());
    assert!(
        !p.gui
            .receipts()
            .any(|r| matches!(r.request.envelope().payload, Command::Start { .. }))
    );
    p.close();
}

#[test]
fn play_resumes_the_active_track_after_the_queue_advances() {
    let mut p = Playback::with_frames(true, 48000 * 60);
    let first = p.gui.queue().unwrap().entries[0].clone();
    let second_path = PathBuf::from(&first.path).with_file_name("second.wav");
    fs::copy(&first.path, &second_path).unwrap();
    let mut first_wav = fs::read(&first.path).unwrap();
    first_wav.truncate(44 + 64 * 4);
    first_wav[4..8].copy_from_slice(&(36u32 + 64 * 4).to_le_bytes());
    first_wav[40..44].copy_from_slice(&(64u32 * 4).to_le_bytes());
    fs::write(&first.path, first_wav).unwrap();
    for command in [
        Command::QueueAppend {
            path: second_path.to_str().unwrap().into(),
        },
        Command::QueueSelect {
            id: Some(first.id.clone()),
        },
    ] {
        p.gui.handle(UiIntent::QueueEdit {
            basis: Arc::new(p.gui.state().unwrap().clone()),
            command,
        });
        settle(&mut p.gui);
    }
    let second = p.gui.queue().unwrap().entries[1].id.clone();
    p.play();
    until(&mut p.gui, |g| {
        !g.play_local_pending()
            && g.state().is_some_and(|s| {
                s.transport == TransportView::Playing && s.active_entry_id.as_ref() == Some(&second)
            })
    });
    assert_eq!(p.gui.queue().unwrap().selected.as_ref(), Some(&first.id));
    let session = p.gui.state().unwrap().session_id.clone();
    edit(&mut p.gui, Command::Pause);
    p.play();
    until(&mut p.gui, |g| {
        !g.play_local_pending()
            && g.state()
                .is_some_and(|s| s.transport == TransportView::Playing)
    });
    assert_eq!(
        p.gui.state().unwrap().session_id,
        session,
        "Resume restarted an earlier queue selection"
    );
    assert_eq!(
        p.gui.state().unwrap().active_entry_id.as_ref(),
        Some(&second)
    );
    assert_eq!(
        p.gui
            .receipts()
            .filter(|r| matches!(r.request.envelope().payload, Command::Start { .. }))
            .count(),
        1
    );
    until(&mut p.gui, |g| {
        g.receipts().any(|r| {
            matches!(r.request.envelope().payload, Command::Resume)
                && r.presentation == Presentation::Applied
        })
    });
    p.gui.handle(UiIntent::Stop);
    until(&mut p.gui, |g| {
        !g.busy()
            && g.state()
                .is_some_and(|s| s.transport == TransportView::Idle)
    });
    p.close();
}

#[test]
fn repeated_play_does_not_restart_and_play_resumes_the_same_paused_entry() {
    let mut p = Playback::with_frames(true, 48000 * 60);
    p.play();
    until(&mut p.gui, |g| {
        !g.play_local_pending()
            && g.state()
                .is_some_and(|s| s.transport == TransportView::Playing)
    });
    settle(&mut p.gui);
    let session = p.gui.state().unwrap().session_id.clone();
    p.play();
    assert!(!p.gui.play_local_pending());
    assert_eq!(
        p.gui
            .receipts()
            .filter(|r| matches!(r.request.envelope().payload, Command::Start { .. }))
            .count(),
        1
    );
    edit(&mut p.gui, Command::Pause);
    until(&mut p.gui, |g| {
        g.state()
            .is_some_and(|s| s.transport == TransportView::Paused)
            && !g.busy()
    });
    p.play();
    until(&mut p.gui, |g| {
        !g.play_local_pending()
            && g.state()
                .is_some_and(|s| s.transport == TransportView::Playing)
    });
    assert_eq!(p.gui.state().unwrap().session_id, session);
    assert_eq!(
        p.gui
            .receipts()
            .filter(|r| matches!(r.request.envelope().payload, Command::Start { .. }))
            .count(),
        1
    );
    assert_eq!(
        p.gui
            .receipts()
            .filter(|r| matches!(r.request.envelope().payload, Command::Resume))
            .count(),
        1
    );
    p.gui.handle(UiIntent::Stop);
    until(&mut p.gui, |g| {
        !g.busy()
            && g.state()
                .is_some_and(|s| s.transport == TransportView::Idle)
    });
    p.close();
}

#[test]
fn play_on_a_different_local_entry_replaces_the_muted_preparation_without_a_takeover_checkbox() {
    let mut p = Playback::new(true);
    let first = p.gui.queue().unwrap().entries[0].clone();
    p.gui.handle(UiIntent::QueueEdit {
        basis: Arc::new(p.gui.state().unwrap().clone()),
        command: Command::QueueSelect {
            id: Some(first.id.clone()),
        },
    });
    settle(&mut p.gui);
    p.gui.handle(UiIntent::StartLocal {
        basis: Arc::new(p.gui.state().unwrap().clone()),
        takeover: false,
    });
    until(&mut p.gui, |g| {
        g.state()
            .is_some_and(|s| s.muted && s.playback.as_ref().is_some_and(|p| p.backend.is_some()))
            && !g.busy()
    });
    settle(&mut p.gui);
    p.gui.handle(UiIntent::QueueEdit {
        basis: Arc::new(p.gui.state().unwrap().clone()),
        command: Command::QueueAppend { path: first.path },
    });
    assert!(p.gui.error().is_none(), "{:?}", p.gui.error());
    settle(&mut p.gui);
    assert_eq!(p.gui.queue().unwrap().entries.len(), 2);
    let second = p.gui.queue().unwrap().entries.last().unwrap().id.clone();
    let old_session = p.gui.state().unwrap().session_id.clone();
    p.gui.handle(UiIntent::PlayLocal {
        basis: Arc::new(p.gui.state().unwrap().clone()),
        takeover: false,
        entry_id: Some(second.clone()),
    });
    until(&mut p.gui, |g| {
        !g.play_local_pending()
            && g.receipts().any(|r| {
                matches!(r.request.envelope().payload, Command::Mute { muted: false })
                    && r.presentation == Presentation::Applied
            })
    });
    until(&mut p.gui, |g| {
        g.state()
            .is_some_and(|s| s.transport == TransportView::Idle)
    });
    let starts: Vec<_> = p
        .gui
        .receipts()
        .filter(|r| matches!(r.request.envelope().payload, Command::Start { .. }))
        .collect();
    assert_eq!(starts.len(), 2);
    assert!(
        starts.iter().any(
            |r| matches!(r.request.envelope().payload, Command::Start { .. })
                && r.request.envelope().session_id != old_session
        ),
        "Replacement requests: {:?}",
        starts
            .iter()
            .map(|r| (
                &r.request.envelope().payload,
                &r.request.envelope().session_id
            ))
            .collect::<Vec<_>>()
    );
    assert_eq!(
        p.gui
            .state()
            .unwrap()
            .playback
            .as_ref()
            .unwrap()
            .source_entry_id,
        second
    );
    assert_eq!(
        fs::metadata(&p.capture).unwrap().len(),
        u64::from(p.frames) * 4
    );
    p.close();
}

#[test]
fn absolute_volume_uses_current_progress_revision_and_preserves_mute() {
    let mut p = Playback::with_frames(true, 48000 * 60);
    p.play();
    until(&mut p.gui, |g| {
        !g.play_local_pending()
            && g.state()
                .is_some_and(|s| s.transport == TransportView::Playing && !s.muted)
    });
    let basis = Arc::new(p.gui.state().unwrap().clone());
    let submitted = basis.playback.as_ref().unwrap().submitted_frames;
    until(&mut p.gui, |g| {
        g.state().is_some_and(|s| {
            s.playback
                .as_ref()
                .is_some_and(|p| p.submitted_frames > submitted)
        })
    });
    edit(
        &mut p.gui,
        Command::VolumeSet {
            millidecibels: -35000,
            ramp_frames: 64,
        },
    );
    assert!(p.gui.state().unwrap().revision > basis.revision);
    assert_eq!(p.gui.state().unwrap().epochs, basis.epochs);
    assert!(p.gui.volume_edit_available());
    p.gui.handle(UiIntent::SetVolume {
        basis,
        millidecibels: -25000,
        ramp_frames: 64,
    });
    until(&mut p.gui, |g| {
        !g.busy()
            && g.receipts().any(|r| {
                matches!(
                    r.request.envelope().payload,
                    Command::VolumeSet {
                        millidecibels: -25000,
                        ..
                    } | Command::VolumeSetGuarded {
                        millidecibels: -25000,
                        ..
                    }
                ) && r.presentation == Presentation::Applied
            })
    });
    assert!(!p.gui.state().unwrap().muted);
    until(&mut p.gui, |g| {
        g.state().is_some_and(|s| s.software_gain_db == -25.0)
    });
    let before_mute = p.gui.state().unwrap().revision;
    p.gui.handle(UiIntent::Mute);
    until(&mut p.gui, |g| {
        g.state()
            .is_some_and(|s| s.muted && s.revision > before_mute)
            && g.volume_edit_available()
    });
    let basis = Arc::new(p.gui.state().unwrap().clone());
    p.gui.handle(UiIntent::SetVolume {
        basis,
        millidecibels: -26000,
        ramp_frames: 64,
    });
    until(&mut p.gui, |g| {
        !g.busy()
            && g.state()
                .is_some_and(|s| s.muted && s.software_gain_db == -26.0)
    });
    p.gui.handle(UiIntent::Stop);
    until(&mut p.gui, |g| {
        !g.busy()
            && g.state()
                .is_some_and(|s| s.transport == TransportView::Idle)
    });
    p.close();
}

#[test]
fn absolute_volume_never_retargets_a_stopped_source_or_a_changed_policy() {
    let mut p = Playback::with_frames(true, 48000 * 60);
    p.play();
    until(&mut p.gui, |g| {
        !g.play_local_pending()
            && g.state()
                .is_some_and(|s| s.transport == TransportView::Playing && !s.muted)
    });
    let basis = Arc::new(p.gui.state().unwrap().clone());
    p.gui.handle(UiIntent::Mute);
    until(&mut p.gui, |g| {
        g.state()
            .is_some_and(|s| s.muted && s.revision > basis.revision)
            && g.volume_edit_available()
    });
    p.gui.handle(UiIntent::SetVolume {
        basis,
        millidecibels: -24000,
        ramp_frames: 64,
    });
    until(&mut p.gui, |g| !g.busy());
    assert!(
        p.gui.error().is_some(),
        "Pre-Mute volume gesture was not cancelled"
    );
    assert!(!p.gui.receipts().any(|r| matches!(
        r.request.envelope().payload,
        Command::VolumeSet {
            millidecibels: -24000,
            ..
        } | Command::VolumeSetGuarded {
            millidecibels: -24000,
            ..
        }
    )));
    let basis = Arc::new(p.gui.state().unwrap().clone());
    p.gui.handle(UiIntent::Stop);
    until(&mut p.gui, |g| {
        !g.busy()
            && g.state()
                .is_some_and(|s| s.transport == TransportView::Idle)
    });
    p.gui.handle(UiIntent::SetVolume {
        basis,
        millidecibels: -25000,
        ramp_frames: 64,
    });
    until(&mut p.gui, |g| !g.busy() && g.error().is_some());
    assert!(!p.gui.receipts().any(|r| matches!(
        r.request.envelope().payload,
        Command::VolumeSet {
            millidecibels: -25000,
            ..
        } | Command::VolumeSetGuarded {
            millidecibels: -25000,
            ..
        }
    )));
    settle(&mut p.gui);
    let basis = Arc::new(p.gui.state().unwrap().clone());
    edit(
        &mut p.gui,
        Command::VolumeCaps {
            software_millidecibels: -30000,
            hardware_millidecibels: None,
        },
    );
    p.gui.handle(UiIntent::SetVolume {
        basis,
        millidecibels: -35000,
        ramp_frames: 64,
    });
    until(&mut p.gui, |g| !g.busy() && g.error().is_some());
    assert!(!p.gui.receipts().any(|r| matches!(
        r.request.envelope().payload,
        Command::VolumeSet {
            millidecibels: -35000,
            ..
        } | Command::VolumeSetGuarded {
            millidecibels: -35000,
            ..
        }
    )));
    settle(&mut p.gui);
    let basis = Arc::new(p.gui.state().unwrap().clone());
    let mut output = basis.output.clone().unwrap();
    output.device_id = DeviceId::new("different-output").unwrap();
    edit(&mut p.gui, Command::OutputSelect { output });
    p.gui.handle(UiIntent::SetVolume {
        basis,
        millidecibels: -36000,
        ramp_frames: 64,
    });
    assert!(p.gui.error().is_some());
    assert!(!p.gui.receipts().any(|r| matches!(
        r.request.envelope().payload,
        Command::VolumeSet {
            millidecibels: -36000,
            ..
        } | Command::VolumeSetGuarded {
            millidecibels: -36000,
            ..
        }
    )));
    assert!(!p.gui.state().unwrap().output_consented);
    p.close();
}

#[test]
fn live_local_replacement_accepts_progress_but_not_an_unknown_draft_entry() {
    let mut p = Playback::with_frames(true, 48000 * 60);
    let path = p.gui.queue().unwrap().entries[0].path.clone();
    p.gui.handle(UiIntent::QueueEdit {
        basis: Arc::new(p.gui.state().unwrap().clone()),
        command: Command::QueueAppend { path },
    });
    settle(&mut p.gui);
    let second = p.gui.queue().unwrap().entries[1].id.clone();
    p.play();
    until(&mut p.gui, |g| {
        !g.play_local_pending()
            && g.state()
                .is_some_and(|s| s.transport == TransportView::Playing && !s.muted)
    });
    let basis = Arc::new(p.gui.state().unwrap().clone());
    let old_session = basis.session_id.clone();
    let submitted = basis.playback.as_ref().unwrap().submitted_frames;
    until(&mut p.gui, |g| {
        g.play_local_available()
            && g.state().is_some_and(|s| {
                s.playback
                    .as_ref()
                    .is_some_and(|p| p.submitted_frames > submitted)
            })
    });
    let current = p.gui.state().unwrap().active_entry_id.clone();
    p.gui.handle(UiIntent::QueueEdit {
        basis: Arc::new(p.gui.state().unwrap().clone()),
        command: Command::QueueSelect { id: current },
    });
    settle(&mut p.gui);
    assert!(p.gui.state().unwrap().revision > basis.revision);
    p.gui.handle(UiIntent::PlayLocal {
        basis: basis.clone(),
        takeover: false,
        entry_id: Some(earph_core::ids::QueueEntryId::new("absent-entry").unwrap()),
    });
    assert!(
        p.gui
            .error()
            .unwrap()
            .contains("no longer in the current queue")
    );
    assert!(!p.gui.play_local_pending());
    p.gui.handle(UiIntent::PlayLocal {
        basis,
        takeover: false,
        entry_id: Some(second.clone()),
    });
    until(&mut p.gui, |g| {
        !g.play_local_pending()
            && g.state().is_some_and(|s| {
                s.active_entry_id.as_ref() == Some(&second)
                    && s.session_id != old_session
                    && s.transport == TransportView::Playing
                    && !s.muted
            })
    });
    p.gui.handle(UiIntent::Stop);
    until(&mut p.gui, |g| {
        !g.busy()
            && g.state()
                .is_some_and(|s| s.transport == TransportView::Idle)
    });
    p.close();
}

#[test]
fn mute_during_local_replacement_stop_cancels_the_next_start() {
    let mut p = Playback::with_frames(true, 48000 * 60);
    let path = p.gui.queue().unwrap().entries[0].path.clone();
    p.gui.handle(UiIntent::QueueEdit {
        basis: Arc::new(p.gui.state().unwrap().clone()),
        command: Command::QueueAppend { path },
    });
    settle(&mut p.gui);
    let second = p.gui.queue().unwrap().entries[1].id.clone();
    p.play();
    until(&mut p.gui, |g| {
        g.play_local_available()
            && g.state()
                .is_some_and(|s| s.transport == TransportView::Playing && !s.muted)
    });
    let old_session = p.gui.state().unwrap().session_id.clone();
    p.gui.handle(UiIntent::PlayLocal {
        basis: Arc::new(p.gui.state().unwrap().clone()),
        takeover: false,
        entry_id: Some(second),
    });
    until(&mut p.gui, |g| {
        g.receipts()
            .any(|r| matches!(r.request.envelope().payload, Command::Stop))
    });
    p.gui.handle(UiIntent::Mute);
    until(&mut p.gui, |g| {
        !g.busy()
            && g.state()
                .is_some_and(|s| s.transport == TransportView::Idle)
    });
    assert!(!p.gui.play_local_pending());
    assert!(!p.gui.receipts().any(|r| matches!(
        r.request.envelope().payload,
        Command::Start { .. }
    ) && r.request.envelope().session_id != old_session));
    assert!(
        !p.gui
            .receipts()
            .any(|r| matches!(r.request.envelope().payload, Command::QueueSelect { .. }))
    );
    p.close();
}

#[test]
fn external_volume_policy_change_during_preparation_cancels_automatic_unmute() {
    let mut p = Playback::new(true);
    p.play();
    until(&mut p.gui, |g| {
        g.receipts()
            .any(|r| matches!(r.request.envelope().payload, Command::Start { .. }))
    });
    let client =
        earph_desktop::OwnerClient::attach(p.owner.runtime.to_str().unwrap().into()).unwrap();
    let deadline = Instant::now() + Duration::from_secs(8);
    let prepared = loop {
        let earph_desktop::Reply::Receipt(reply) =
            client.request(&common::query(Command::State)).unwrap()
        else {
            panic!("Expected real State receipt")
        };
        let state = reply.state().unwrap();
        if state.playback.as_ref().is_some_and(|p| p.backend.is_some()) {
            break state.clone();
        }
        assert!(Instant::now() < deadline);
        thread::sleep(Duration::from_millis(1));
    };
    let reply = client
        .request(
            &earph_desktop::Request::mutation(
                earph_core::ids::RequestId::new(unique()).unwrap(),
                &prepared,
                Command::VolumeCaps {
                    software_millidecibels: -10000,
                    hardware_millidecibels: None,
                },
            )
            .unwrap(),
        )
        .unwrap();
    assert!(
        matches!(reply,earph_desktop::Reply::Receipt(r) if r.status == earph_desktop::ReplyStatus::Applied)
    );
    until(&mut p.gui, |g| !g.play_local_pending());
    assert!(
        p.gui.error().is_some(),
        "Changed policy was silently adopted by product Play"
    );
    assert!(
        !p.gui
            .receipts()
            .any(|r| matches!(r.request.envelope().payload, Command::Mute { muted: false })),
        "Changed policy allowed an automatic Unmute request"
    );
    assert_eq!(fs::metadata(&p.capture).map(|m| m.len()).unwrap_or(0), 0);
    p.close();
}

#[test]
fn an_older_volume_gesture_cannot_clear_a_later_exact_silence() {
    let mut p = Playback::new(true);
    let basis = Arc::new(p.gui.state().unwrap().clone());
    let client =
        earph_desktop::OwnerClient::attach(p.owner.runtime.to_str().unwrap().into()).unwrap();
    let reply = client
        .request(
            &earph_desktop::Request::mutation(
                earph_core::ids::RequestId::new(unique()).unwrap(),
                &basis,
                Command::VolumeSilence,
            )
            .unwrap(),
        )
        .unwrap();
    assert!(
        matches!(reply, earph_desktop::Reply::Receipt(r) if r.status == earph_desktop::ReplyStatus::Applied)
    );
    p.gui.handle(UiIntent::Refresh);
    until(&mut p.gui, |g| {
        !g.busy() && g.state().is_some_and(|s| s.software_gain_zero)
    });
    assert!(p.gui.state().unwrap().software_gain_zero);
    assert_eq!(p.gui.state().unwrap().muted, basis.muted);
    assert_eq!(p.gui.state().unwrap().epochs, basis.epochs);
    p.gui.handle(UiIntent::SetVolume {
        basis,
        millidecibels: -25000,
        ramp_frames: 64,
    });
    until(&mut p.gui, |g| !g.busy());
    assert!(
        p.gui.error().is_some(),
        "An older slider gesture cleared a later exact-zero choice"
    );
    assert!(p.gui.state().unwrap().software_gain_zero);
    assert!(!p.gui.receipts().any(|r| matches!(
        r.request.envelope().payload,
        Command::VolumeSet {
            millidecibels: -25000,
            ..
        } | Command::VolumeSetGuarded {
            millidecibels: -25000,
            ..
        }
    )));
    p.close();
}

fn submit_volume_gesture(p: &mut Playback) -> Arc<earph_desktop::StateView> {
    let basis = Arc::new(p.gui.state().unwrap().clone());
    p.gui.handle(UiIntent::SetVolume {
        basis: basis.clone(),
        millidecibels: -26000,
        ramp_frames: 64,
    });
    until(&mut p.gui, |_| {
        p._proxy.as_ref().unwrap().entered.try_recv().is_ok()
    });
    basis
}

fn volume_after_preflight_safety(safety: Command) -> (Playback, Arc<earph_desktop::StateView>) {
    let mut p = Playback::with_frames(true, 48001);
    settle(&mut p.gui);
    p._proxy.as_ref().unwrap().hold_next_state_reply();
    let basis = submit_volume_gesture(&mut p);
    assert!(basis.muted);
    let proxy = p._proxy.as_ref().unwrap();
    let client =
        earph_desktop::OwnerClient::attach(p.owner.runtime.to_str().unwrap().into()).unwrap();
    let reply = client
        .request(
            &earph_desktop::Request::mutation(
                earph_core::ids::RequestId::new(unique()).unwrap(),
                &basis,
                safety,
            )
            .unwrap(),
        )
        .unwrap();
    let earph_desktop::Reply::Receipt(receipt) = reply else {
        panic!("missing actual safety receipt")
    };
    assert_eq!(receipt.status, earph_desktop::ReplyStatus::Applied);
    assert!(receipt.revision > basis.revision);
    proxy.release();
    until(&mut p.gui, |g| {
        !g.busy()
            && (g.action_error().is_some()
                || g.state().is_some_and(|s| s.software_gain_db == -26.0))
    });
    (p, basis)
}

#[test]
fn absolute_volume_applies_once_when_revision_changes_after_its_preflight() {
    let (mut p, basis) = volume_after_preflight_safety(Command::Mute { muted: true });
    assert!(p.gui.action_error().is_none(), "{:?}", p.gui.action_error());
    let state = p.gui.state().unwrap();
    assert_eq!(state.software_gain_db, -26.0);
    assert!(state.muted);
    assert_eq!(state.session_id, basis.session_id);
    let requests = p._proxy.as_ref().unwrap().frames.lock().unwrap();
    let volume = requests
        .iter()
        .map(|bytes| serde_json::from_slice::<serde_json::Value>(bytes).unwrap())
        .filter(|value| value["payload"]["method"] == "volume.set_guarded")
        .collect::<Vec<_>>();
    assert_eq!(volume.len(), 1);
    assert_eq!(volume[0]["expected_revision"], basis.revision);
    drop(requests);
    p.close();
}

#[test]
fn friendly_cli_mute_preserves_the_cap_during_a_live_gui_volume_gesture() {
    let mut p = Playback::with_frames(true, 48000 * 30);
    let cli = PathBuf::from(env!("CARGO_BIN_EXE_earph-player-bridge")).with_file_name("earph");
    let runtime = p.owner.runtime.clone();
    let run_cli = |arguments: &[&str]| {
        std::process::Command::new(&cli)
            .arg("--runtime")
            .arg(&runtime)
            .args(arguments)
            .output()
            .expect("build the friendly earph binary before running this test")
    };
    edit(
        &mut p.gui,
        Command::VolumeCaps {
            software_millidecibels: -20000,
            hardware_millidecibels: None,
        },
    );
    p.play();
    until(&mut p.gui, |g| {
        !g.play_local_pending()
            && g.volume_edit_available()
            && g.state().is_some_and(|s| {
                !s.muted
                    && s.transport == TransportView::Playing
                    && s.playback.as_ref().is_some_and(|p| p.submitted_frames > 0)
            })
            && fs::metadata(&p.capture).is_ok_and(|f| f.len() >= 256)
    });
    p._proxy.as_ref().unwrap().hold_next_guarded_volume();
    let basis = submit_volume_gesture(&mut p);
    let mute = run_cli(&["mute"]);
    p._proxy.as_ref().unwrap().release();
    assert!(
        mute.status.success(),
        "{}",
        String::from_utf8_lossy(&mute.stderr)
    );
    until(&mut p.gui, |g| {
        !g.busy() && g.action_error().is_some() && g.state().is_some_and(|s| s.muted)
    });
    let state = p.gui.state().unwrap();
    assert_eq!(state.session_id, basis.session_id);
    assert_eq!(state.software_gain_db, basis.software_gain_db);
    assert_eq!(state.volume_policy.software_cap_db, -20.0);
    assert!(
        p.gui
            .action_error()
            .unwrap()
            .contains("volume context changed")
    );
    assert!(p.gui.receipts().any(|r| {
        matches!(
            r.request.envelope().payload,
            Command::VolumeSetGuarded {
                millidecibels: -26000,
                ..
            }
        ) && r.presentation == Presentation::Rejected
    }));
    let above_cap = run_cli(&["volume", "0"]);
    assert_eq!(above_cap.status.code(), Some(3));
    assert!(String::from_utf8_lossy(&above_cap.stderr).contains("exceeds the current cap"));
    let status = run_cli(&["status", "--json"]);
    assert!(status.status.success());
    let latest: serde_json::Value = serde_json::from_slice(&status.stdout).unwrap();
    assert_eq!(latest["muted"], true);
    assert_eq!(latest["volume_policy"]["software_cap_db"], -20.0);
    assert_eq!(latest["software_gain_db"], basis.software_gain_db);
    // The file/null output reports zero device delay. The FIFO can still contain
    // bytes accepted before Mute. Compare its fully drained capture after Stop.
    assert_eq!(latest["playback"]["backend_delay_frames"], 0);
    let boundary = latest["playback"]["audible_source_position_frames"]
        .as_u64()
        .unwrap();
    assert!(boundary > 0);

    p.gui.handle(UiIntent::Stop);
    until(&mut p.gui, |g| {
        !g.busy()
            && g.state()
                .is_some_and(|s| s.muted && s.transport == TransportView::Idle)
    });
    p.close();
    drop(p._consumer.take());
    let pcm = fs::read(&p.capture).unwrap();
    assert_eq!(
        pcm.len() as u64,
        boundary * 4,
        "capture and muted ALSA position differ"
    );
    let (frames, _) = pcm.as_chunks::<4>();
    for (index, frame) in frames.iter().enumerate() {
        let left = i16::from_le_bytes([frame[0], frame[1]]);
        let right = i16::from_le_bytes([frame[2], frame[3]]);
        assert_eq!((left, right), (10, -10), "unexpected gain at frame {index}");
    }
    println!(
        "CLI mute held the GUI gain at {} dB and the cap at -20 dB; {boundary} frames, {} capture bytes after FIFO drain.",
        basis.software_gain_db,
        pcm.len()
    );
}

#[test]
fn a_later_exact_silence_rejects_the_intercepted_volume_and_explains_why() {
    let (mut p, basis) = volume_after_preflight_safety(Command::VolumeSilence);
    assert!(
        p.gui
            .action_error()
            .unwrap()
            .contains("volume context changed"),
        "{:?}",
        p.gui.action_error()
    );
    until(&mut p.gui, |g| {
        g.state().is_some_and(|s| s.software_gain_zero)
    });
    let state = p.gui.state().unwrap();
    assert!(state.software_gain_zero);
    assert_eq!(state.software_gain_db, basis.software_gain_db);
    assert_eq!(state.muted, basis.muted);
    p.close();
}

#[test]
fn an_older_zero_gesture_cannot_clear_a_newer_repeated_silence() {
    let mut p = Playback::with_frames(true, 48001);
    let client =
        earph_desktop::OwnerClient::attach(p.owner.runtime.to_str().unwrap().into()).unwrap();
    for repeated in [false, true] {
        let request = earph_desktop::Request::mutation(
            earph_core::ids::RequestId::new(unique()).unwrap(),
            p.gui.state().unwrap(),
            Command::VolumeSilence,
        )
        .unwrap();
        let reply = client.request(&request).unwrap();
        assert!(
            matches!(reply, earph_desktop::Reply::Receipt(receipt) if receipt.status == earph_desktop::ReplyStatus::Applied)
        );
        if !repeated {
            p.gui.handle(UiIntent::Refresh);
            settle(&mut p.gui);
            assert!(p.gui.state().unwrap().software_gain_zero);
        }
    }
    let original = Arc::new(p.gui.state().unwrap().clone());
    p.gui.handle(UiIntent::SetVolume {
        basis: original.clone(),
        millidecibels: -26000,
        ramp_frames: 64,
    });
    until(&mut p.gui, |g| {
        !g.busy()
            && (g.action_error().is_some()
                || g.state().is_some_and(|s| s.software_gain_db == -26.0))
    });
    assert!(
        p.gui.action_error().is_some(),
        "An old zero-based gesture cleared a later repeated Silence"
    );
    let reply = client.request(&common::query(Command::State)).unwrap();
    let earph_desktop::Reply::Receipt(receipt) = reply else {
        panic!("missing current owner state")
    };
    let state = receipt.state().unwrap();
    assert!(state.software_gain_zero);
    assert_eq!(state.software_gain_db, original.software_gain_db);
    p.gui.handle(UiIntent::Refresh);
    settle(&mut p.gui);
    p.gui.handle(UiIntent::SetVolume {
        basis: Arc::new(p.gui.state().unwrap().clone()),
        millidecibels: -26000,
        ramp_frames: 64,
    });
    until(&mut p.gui, |g| {
        !g.busy()
            && g.state()
                .is_some_and(|s| !s.software_gain_zero && s.software_gain_db == -26.0)
    });
    assert!(p.gui.action_error().is_none(), "{:?}", p.gui.action_error());
    p.close();
}

#[test]
fn stop_after_mute_targets_the_same_source_during_native_transport_changes() {
    let mut p = Playback::with_frames(true, 48000 * 60);
    p.play();
    until(&mut p.gui, |g| {
        !g.play_local_pending()
            && g.state()
                .is_some_and(|s| s.transport == TransportView::Playing && !s.muted)
    });
    let revision = p.gui.state().unwrap().revision;
    p.gui.handle(UiIntent::Mute);
    until(&mut p.gui, |g| {
        g.state().is_some_and(|s| s.muted && s.revision > revision)
    });
    p.gui.handle(UiIntent::Stop);
    until(&mut p.gui, |g| {
        g.queue_edit_available()
            && g.state().is_some_and(|s| {
                s.transport == TransportView::Idle && s.muted && s.session_id.is_none()
            })
            && g.receipts().any(|r| {
                matches!(r.request.envelope().payload, Command::Stop)
                    && !r.in_flight
                    && !matches!(
                        r.presentation,
                        Presentation::Queued | Presentation::Accepted
                    )
            })
    });
    assert!(
        p.gui
            .receipts()
            .any(|r| matches!(r.request.envelope().payload, Command::Stop)
                && r.presentation == Presentation::Applied)
    );
    assert!(
        p.gui
            .state()
            .is_some_and(|s| s.transport == TransportView::Idle
                && s.muted
                && s.session_id.is_none())
    );
    assert!(p.gui.error().is_none(), "{:?}", p.gui.error());
    p.close();
}

#[test]
fn quit_during_playback_stops_the_source_and_the_engine_exits() {
    let mut p = Playback::with_frames(true, 48000 * 60);
    p.play();
    until(&mut p.gui, |g| {
        !g.play_local_pending()
            && g.state()
                .is_some_and(|s| s.transport == TransportView::Playing && !s.muted)
    });
    p.gui.handle(UiIntent::Quit);
    until(&mut p.gui, GuiController::ready_to_close);
    let deadline = Instant::now() + Duration::from_secs(8);
    let status = loop {
        if let Some(status) = p.owner.child.try_wait().unwrap() {
            break status;
        }
        assert!(Instant::now() < deadline, "Quit left the Engine playing");
        thread::sleep(Duration::from_millis(2));
    };
    assert!(status.success(), "Engine exit after Quit: {status}");
    assert!(
        fs::metadata(&p.capture).unwrap().len() < u64::from(p.frames) * 4,
        "the whole source played before the Engine exited"
    );
}

#[test]
#[ignore = "cross-workspace GPUI test; run the player check with --engine"]
fn gpui_transport_controls_the_software_capture_owner() {
    let mut playback = Playback::with_frames(true, 48000 * 90);
    let executable =
        std::env::var_os("EARPH_PLAYER_LIVE_TEST").expect("Run player scripts/check --engine");
    let status = std::process::Command::new(executable)
        .env("EARPH_TEST_RUNTIME", &playback.owner.runtime)
        .env(
            "EARPH_PLAYER_BRIDGE",
            env!("CARGO_BIN_EXE_earph-player-bridge"),
        )
        .args(["--ignored", "--exact", "play_pause_and_quit", "--nocapture"])
        .status()
        .unwrap();
    assert!(status.success());
    assert!(
        playback
            .owner
            .child
            .try_wait()
            .unwrap()
            .is_some_and(|s| s.success()),
        "GPUI Quit returned before owner shutdown"
    );
    assert!(
        fs::read(&playback.capture).unwrap().iter().any(|b| *b != 0),
        "no unmuted software output"
    );
}

#[test]
fn mixed_format_recovery_restarts_the_selected_pcm_muted_on_the_same_output() {
    let mut p = Playback::new(true);
    let pcm = p.gui.queue().unwrap().entries[0].clone();
    let dff = p.owner.artifacts.join("incompatible.dff");
    fs::write(&dff, dsd_containers::dff(&[0x69; 248], 2_822_400)).unwrap();
    for path in [dff.to_str().unwrap(), pcm.path.as_str()] {
        p.gui.handle(UiIntent::QueueEdit {
            basis: Arc::new(p.gui.state().unwrap().clone()),
            command: Command::QueueAppend { path: path.into() },
        });
        settle(&mut p.gui);
    }
    let replacement = p.gui.queue().unwrap().entries[2].id.clone();
    assert_ne!(replacement, pcm.id);
    p.play();
    until(&mut p.gui, |g| {
        g.state()
            .is_some_and(|s| s.transport == TransportView::Failed)
    });
    let failed = p.gui.state().unwrap().clone();
    assert_eq!(failed.error, Some(earph_core::ErrorCode::FormatUnsupported));
    assert!(failed.muted && !failed.output_consented && failed.session_id.is_some());
    assert_eq!(
        fs::metadata(&p.capture).unwrap().len(),
        u64::from(p.frames) * 4
    );
    let labels = common::widgets::signal_path_labels(p.owner.runtime.to_str().unwrap());
    assert!(
        labels
            .iter()
            .any(|s| s.contains("Stop") && s.contains("compatible track")),
        "{labels:?}"
    );

    p.gui.handle(UiIntent::Stop);
    until(&mut p.gui, |g| {
        g.state()
            .is_some_and(|s| s.transport == TransportView::Idle && s.session_id.is_none())
    });
    settle(&mut p.gui);
    p.gui.handle(UiIntent::QueueEdit {
        basis: Arc::new(p.gui.state().unwrap().clone()),
        command: Command::QueueSelect {
            id: Some(replacement.clone()),
        },
    });
    settle(&mut p.gui);
    assert_eq!(p.gui.queue().unwrap().selected.as_ref(), Some(&replacement));
    let output = failed.output.unwrap();
    edit(
        &mut p.gui,
        Command::OutputConsent {
            device_id: output.device_id.clone(),
            profile_id: output.profile_id.clone(),
        },
    );
    p.gui.handle(UiIntent::StartLocal {
        basis: Arc::new(p.gui.state().unwrap().clone()),
        takeover: false,
    });
    until(&mut p.gui, |g| {
        g.state().is_some_and(|s| {
            s.transport == TransportView::Buffering
                && s.playback.as_ref().is_some_and(|p| p.backend.is_some())
        })
    });
    let ready = p.gui.state().unwrap();
    assert_eq!(ready.output.as_ref(), Some(&output));
    assert_eq!(ready.active_entry_id.as_ref(), Some(&replacement));
    assert!(ready.session_id.is_some() && ready.session_id != failed.session_id);
    assert!(ready.epochs.session > failed.epochs.session && ready.muted && ready.output_consented);
    assert_eq!(ready.playback.as_ref().unwrap().submitted_frames, 0);
    println!(
        "FORMAT_RECOVERY {}",
        serde_json::json!({
            "failed_error": failed.error,
            "failed_revision": failed.revision,
            "failed_session_epoch": failed.epochs.session,
            "first_pcm_bytes": p.frames * 4,
            "restarted_revision": ready.revision,
            "restarted_session_epoch": ready.epochs.session,
            "selected_entry": replacement,
            "retained_endpoint": output.endpoint,
            "replacement_submitted_frames": ready.playback.as_ref().unwrap().submitted_frames,
            "muted": ready.muted,
            "output_consented": ready.output_consented,
        })
    );
    p.close();
}

#[test]
#[ignore = "cross-workspace GPUI test; run the player check with --engine"]
fn gpui_first_listen_starts_a_fresh_owner_and_plays_an_album() {
    let root = earph_test::directory();
    let album = root.join("album");
    fs::create_dir(&album).unwrap();
    let frames = 48000u32;
    fs::write(album.join("00-skip.wav"), stereo_tone(frames, -2000)).unwrap();
    fs::write(album.join("01-first.wav"), stereo_tone(frames, 10000)).unwrap();
    fs::write(album.join("02-second.wav"), stereo_tone(frames, -10000)).unwrap();
    let capture = root.join("heard.pcm");
    let config = root.join("alsa.conf");
    let endpoint = unique();
    fs::write(&config, format!(
        "pcm.null {{ type null }}\npcm.{endpoint} {{ type file slave.pcm null file \"{}\" format raw hint {{ show on description \"Album test speakers\" }} }}\n",
        capture.display()
    )).unwrap();
    let runtime = earph_test::socket_path();
    let test =
        std::env::var_os("EARPH_PLAYER_LIVE_TEST").expect("Run player scripts/check --engine");
    let status = std::process::Command::new(test)
        .env("EARPH_RUNTIME", &runtime)
        .env("EARPH_TEST_ALBUM", &album)
        .env("EARPH_TEST_CAPTURE", &capture)
        .env(
            "EARPH_PLAYER_BRIDGE",
            env!("CARGO_BIN_EXE_earph-player-bridge"),
        )
        .env("ALSA_CONFIG_PATH", config)
        .args(["--ignored", "--exact", "first_listen", "--nocapture"])
        .status()
        .unwrap();
    assert!(status.success());
    let data = fs::read(capture).unwrap();
    let track_bytes = frames as usize * 4;
    assert_eq!(data.len(), 2 * track_bytes);
    for (track, sign) in data.chunks_exact(track_bytes).zip([1i32, -1]) {
        let frame = &track[track_bytes - 4..];
        let left = i16::from_le_bytes([frame[0], frame[1]]);
        let right = i16::from_le_bytes([frame[2], frame[3]]);
        assert!(i32::from(left) * sign > 0 && i32::from(right) * sign < 0);
    }
    fs::remove_dir_all(root).unwrap();
}

#[test]
#[ignore = "cross-workspace GPUI test; run the player check with --engine"]
fn gpui_switches_to_headphones_connected_during_playback() {
    let socket = std::env::var("EARPH_TEST_PIPEWIRE_SOCKET")
        .expect("Run player scripts/check --engine for the private audio clock");
    let mut p = Playback::with_capture(true, 48000 * 30, false);
    let root = p.capture.parent().unwrap();
    let config = root.join("alsa.conf");
    let speakers = &p.gui.state().unwrap().output.as_ref().unwrap().endpoint;
    let headphones = unique();
    let pcm = |endpoint: &str, file: &str, name: &str| {
        format!(
            "pcm.{endpoint} {{ type file slave.pcm clock file \"{}\" format raw hint {{ show on description \"{name}\" }} }}\n",
            root.join(file).display()
        )
    };
    let first = format!(
        "pcm.clock {{ type pipewire server \"{socket}\" playback_node earph-test-sink }}\n{}",
        pcm(speakers, "capture.pcm", "Test speakers")
    );
    fs::write(&config, &first).unwrap();
    let plugged = root.join("with-headphones.conf");
    fs::write(
        &plugged,
        first + &pcm(&headphones, "headphones.pcm", "Test headphones"),
    )
    .unwrap();
    let headphones_pcm = root.join("headphones.pcm");
    // A restarted track would replay this positive intro into the second output.
    let mut source = stereo_tone(p.frames, -12000);
    for frame in source[44..44 + 4800 * 4].as_chunks_mut::<4>().0 {
        frame[..2].copy_from_slice(&12000_i16.to_le_bytes());
        frame[2..].copy_from_slice(&(-12000_i16).to_le_bytes());
    }
    fs::write(root.join("tone.wav"), source).unwrap();
    p.play();
    let speakers_pcm = p.capture.clone();
    until(&mut p.gui, |g| {
        !g.play_local_pending() && speakers_pcm.metadata().is_ok_and(|m| m.len() > 48000 * 4)
    });
    let executable =
        std::env::var_os("EARPH_PLAYER_LIVE_TEST").expect("Run player scripts/check --engine");
    let status = std::process::Command::new(executable)
        .env("EARPH_TEST_RUNTIME", &p.owner.runtime)
        .env(
            "EARPH_PLAYER_BRIDGE",
            env!("CARGO_BIN_EXE_earph-player-bridge"),
        )
        .env("EARPH_TEST_HEADPHONES", &headphones)
        .env("EARPH_TEST_CAPTURE", &headphones_pcm)
        .env("EARPH_TEST_ALSA_CONFIG", config)
        .env("EARPH_TEST_HOTPLUG_CONFIG", plugged)
        .args([
            "--ignored",
            "--exact",
            "switch_while_playing",
            "--nocapture",
        ])
        .status()
        .unwrap();
    assert!(status.success());
    assert!(
        p.owner
            .child
            .try_wait()
            .unwrap()
            .is_some_and(|s| s.success()),
        "GPUI Quit returned before owner shutdown"
    );
    let left_range = |bytes: &[u8]| {
        bytes
            .as_chunks::<4>()
            .0
            .iter()
            .map(|frame| i16::from_le_bytes([frame[0], frame[1]]))
            .fold((0_i16, 0_i16), |(min, max), sample| {
                (min.min(sample), max.max(sample))
            })
    };
    let speakers = left_range(&fs::read(&p.capture).unwrap());
    assert!(
        speakers.1 > 0 && speakers.0 < 0,
        "The first output must play through the intro"
    );
    let headphones = left_range(&fs::read(headphones_pcm).unwrap());
    assert!(headphones.0 < 0, "No resumed music reached the headphones");
    assert_eq!(headphones.1, 0, "Switching outputs replayed the intro");
}

#[test]
#[ignore = "cross-workspace GPUI test; run the player check with --engine"]
fn gpui_recovers_volume_after_a_lost_queue_append_reply() {
    let playback = Playback::new(true);
    let proxy = common::proxy::Proxy::drop_first_append(playback.owner.runtime.clone());
    let file = playback.gui.queue().unwrap().entries[0].path.clone();
    let test =
        std::env::var_os("EARPH_PLAYER_LIVE_TEST").expect("Run player scripts/check --engine");
    let status = std::process::Command::new(test)
        .env("EARPH_TEST_RUNTIME", &proxy.runtime)
        .env("EARPH_TEST_APPEND", file)
        .env(
            "EARPH_PLAYER_BRIDGE",
            env!("CARGO_BIN_EXE_earph-player-bridge"),
        )
        .args([
            "--ignored",
            "--exact",
            "retry_original_add_restores_volume",
            "--nocapture",
        ])
        .status()
        .unwrap();
    assert!(status.success());
    let frames = proxy.frames.lock().unwrap();
    let appends: Vec<_> = frames
        .iter()
        .filter(|frame| {
            serde_json::from_slice::<serde_json::Value>(frame).unwrap()["payload"]["method"]
                == "queue.append"
        })
        .collect();
    assert_eq!(appends.len(), 2);
    assert_eq!(appends[0], appends[1]);
}
