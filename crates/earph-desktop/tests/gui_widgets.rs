// ABOUTME: Checks the product widget tree and local themes without claiming native AX proof.
// ABOUTME: Keeps real-window and platform accessibility validation in the native harness.
use earph_desktop::gui::{GuiApp, GuiController};
use eframe::egui;
mod common;
#[path = "gui_receipt_fixture/mod.rs"]
mod receipt_fixture;
use common::*;
use earph_desktop::gui::UiIntent;
use std::{
    thread,
    time::{Duration, Instant},
};

#[test]
fn request_widgets_keep_user_actions_visible_without_internal_poll_rows() {
    use earph_core::control::Command;
    let owner = Owner::start();
    let transport = receipt_fixture::ReceiptTransport::observation(owner.runtime.clone());
    let mut controller = GuiController::new();
    controller.handle(UiIntent::Attach {
        runtime: transport.runtime.to_str().unwrap().into(),
    });
    let deadline = Instant::now() + Duration::from_secs(10);
    while !controller.connected() || controller.busy() {
        controller.tick(Instant::now());
        assert!(Instant::now() < deadline);
        thread::sleep(Duration::from_millis(1));
    }
    controller.handle(UiIntent::QueueEdit {
        basis: std::sync::Arc::new(controller.state().unwrap().clone()),
        command: Command::QueueAppend {
            path: "/owned-visible-action.wav".into(),
        },
    });
    while controller.busy() || controller.queue().unwrap().entries.len() != 1 {
        controller.tick(Instant::now());
        assert!(Instant::now() < deadline);
        thread::sleep(Duration::from_millis(1));
    }
    let action_id = controller
        .receipts()
        .find(|r| matches!(r.request.envelope().payload, Command::QueueAppend { .. }))
        .unwrap()
        .request
        .envelope()
        .request_id
        .as_str()
        .to_owned();
    transport.hold_next_state();
    controller.handle(UiIntent::Refresh);
    while !transport.state_held() {
        controller.tick(Instant::now());
        assert!(Instant::now() < deadline);
        thread::sleep(Duration::from_millis(1));
    }
    let poll_id = controller
        .receipts()
        .find(|r| r.in_flight && matches!(r.request.envelope().payload, Command::State))
        .unwrap()
        .request
        .envelope()
        .request_id
        .as_str()
        .to_owned();
    let context = egui::Context::default();
    context.enable_accesskit();
    let mut app = GuiApp::new(controller);
    let tree = draw_frame(&context, &mut app, vec![]);
    transport.release_state();
    assert!(tree.nodes.iter().any(|(_, node)| {
        node.label()
            .is_some_and(|label| label.starts_with(&action_id))
    }));
    assert!(
        !tree.nodes.iter().any(|(_, node)| node
            .label()
            .is_some_and(|label| label.starts_with(&poll_id))),
        "internal polling added a changing user receipt row"
    );
}

#[test]
fn uncertain_snapshot_receipts_stay_visible_for_exact_reconciliation() {
    let owner = Owner::start();
    let proxy = proxy::Proxy::drop_first_state(owner.runtime.clone());
    let mut controller = GuiController::new();
    controller.handle(UiIntent::Attach {
        runtime: proxy.runtime.to_str().unwrap().into(),
    });
    let deadline = Instant::now() + Duration::from_secs(10);
    let id = loop {
        controller.tick(Instant::now());
        if let Some(record) = controller
            .receipts()
            .find(|r| r.presentation == earph_desktop::Presentation::Uncertain)
        {
            break record.request.envelope().request_id.as_str().to_owned();
        }
        assert!(Instant::now() < deadline);
        thread::sleep(Duration::from_millis(1));
    };
    let context = egui::Context::default();
    context.enable_accesskit();
    let mut app = GuiApp::new(controller);
    let tree = draw_frame(&context, &mut app, vec![]);
    assert!(
        tree.nodes
            .iter()
            .any(|(_, node)| node.label().is_some_and(|label| label.starts_with(&id))),
        "uncertain observation lost its visible reconciliation receipt"
    );
}

#[test]
fn disconnected_window_exposes_labeled_connect_actions_without_playback_controls() {
    let context = egui::Context::default();
    context.enable_accesskit();
    let mut app = GuiApp::new(GuiController::new());
    let mut output = context.run_ui(egui::RawInput::default(), |ui| app.draw(ui));
    output.textures_delta.clear();
    let tree = output.platform_output.accesskit_update.unwrap();
    let labels: Vec<_> = tree
        .nodes
        .iter()
        .filter_map(|(_, node)| node.label().or_else(|| node.value()))
        .collect();
    for label in [
        "Runtime directory",
        "Owner executable",
        "Attach",
        "Start local engine",
        "Quit",
    ] {
        assert!(
            labels.contains(&label),
            "missing accessible label: {label}; {labels:?}"
        );
    }
    assert!(
        !labels
            .iter()
            .any(|label| *label == "Unmute" || *label == "Play")
    );
    assert!(!output.shapes.is_empty());
    for name in ["Runtime directory", "Owner executable"] {
        let label_id = named(&tree, name);
        assert!(
            tree.nodes
                .iter()
                .any(|(_, n)| n.labelled_by().contains(&label_id)),
            "missing field label association for {name} at {label_id:?}"
        );
    }
}

fn draw_frame(
    context: &egui::Context,
    app: &mut GuiApp,
    events: Vec<egui::Event>,
) -> egui::accesskit::TreeUpdate {
    let mut output = context.run_ui(
        egui::RawInput {
            events,
            ..Default::default()
        },
        |ui| app.draw(ui),
    );
    output.textures_delta.clear();
    output.platform_output.accesskit_update.unwrap()
}
fn named(tree: &egui::accesskit::TreeUpdate, name: &str) -> egui::accesskit::NodeId {
    tree.nodes
        .iter()
        .find(|(_, node)| {
            node.role() != egui::accesskit::Role::TextRun
                && node.label().or_else(|| node.value()) == Some(name)
        })
        .unwrap_or_else(|| panic!("missing widget {name}"))
        .0
}
fn action(
    tree: &egui::accesskit::TreeUpdate,
    target: egui::accesskit::NodeId,
    action: egui::accesskit::Action,
    data: Option<egui::accesskit::ActionData>,
) -> egui::Event {
    egui::Event::AccessKitActionRequest(egui::accesskit::ActionRequest {
        action,
        target_tree: tree.tree_id,
        target_node: target,
        data,
    })
}

#[test]
fn queue_shows_track_names_and_reveals_their_exact_details_on_request() {
    use earph_core::{control::Command, ids::RequestId};
    use earph_desktop::Request;
    let owner = Owner::start();
    let path = owner.runtime.join("Night train.flac");
    let append = Request::mutation(
        RequestId::new(unique()).unwrap(),
        &owner.state(),
        Command::QueueAppend {
            path: path.to_str().unwrap().into(),
        },
    )
    .unwrap();
    owner.client().request(&append).unwrap();
    let mut controller = GuiController::new();
    controller.handle(UiIntent::Attach {
        runtime: owner.runtime.to_str().unwrap().into(),
    });
    let deadline = Instant::now() + Duration::from_secs(8);
    while !controller.queue_edit_available() {
        controller.tick(Instant::now());
        assert!(Instant::now() < deadline);
        thread::sleep(Duration::from_millis(2));
    }
    let entry_id = controller.queue().unwrap().entries[0].id.clone();
    let context = egui::Context::default();
    context.enable_accesskit();
    let mut app = GuiApp::new(controller);
    let first = draw_frame(&context, &mut app, vec![]);
    let click = |tree: &egui::accesskit::TreeUpdate, label| {
        action(
            tree,
            named(tree, label),
            egui::accesskit::Action::Click,
            None,
        )
    };
    let queue = draw_frame(&context, &mut app, vec![click(&first, "Queue")]);
    named(&queue, "1. Night train.flac");
    named(&queue, "Queued");
    assert!(!queue.nodes.iter().any(|(_, node)| {
        node.label().or_else(|| node.value()).is_some_and(|text| {
            text.contains(entry_id.as_str()) || text.contains(path.to_str().unwrap())
        })
    }));
    let details = draw_frame(&context, &mut app, vec![click(&queue, "Track details")]);
    named(&details, path.to_str().unwrap());
    named(&details, &format!("Queue ID: {}", entry_id.as_str()));
}

#[test]
fn dropping_files_and_a_folder_appends_their_tracks_in_order_without_starting_audio() {
    check_drop(ImportChange::None);
}

#[test]
fn dropping_music_tolerates_an_applied_volume_edit_between_items() {
    check_drop(ImportChange::ChangeVolume);
}

#[test]
fn dropping_music_stops_after_the_owner_refuses_a_moved_folder() {
    check_drop(ImportChange::MoveFolder);
}

#[test]
fn dropping_music_stops_after_a_lost_append_receipt() {
    check_drop(ImportChange::LoseReply);
}

#[derive(Clone, Copy, PartialEq)]
enum ImportChange {
    None,
    ChangeVolume,
    MoveFolder,
    LoseReply,
}

fn check_drop(change: ImportChange) {
    use earph_core::control::Command;
    use eframe::App;
    use std::{
        fs,
        path::{Path, PathBuf},
        sync::Arc,
    };
    #[derive(Debug)]
    struct LocalDrop(PathBuf);
    impl egui::DroppedFile for LocalDrop {
        fn path(&self) -> &Path {
            &self.0
        }
        fn bytes(&self) -> Result<Vec<u8>, String> {
            panic!("Queue imports use paths")
        }
    }
    let owner = Owner::start();
    let proxy = (change == ImportChange::LoseReply)
        .then(|| proxy::Proxy::drop_first_append(owner.runtime.clone()));
    let folder = owner.runtime.join("album");
    fs::create_dir(&folder).unwrap();
    let expected = [
        owner.runtime.join("first.wav"),
        folder.join("second.flac"),
        owner.runtime.join("third.aiff"),
    ];
    for path in &expected {
        fs::write(path, []).unwrap();
    }
    let mut controller = GuiController::new();
    controller.handle(UiIntent::Attach {
        runtime: proxy
            .as_ref()
            .map_or(&owner.runtime, |p| &p.runtime)
            .to_str()
            .unwrap()
            .into(),
    });
    let deadline = Instant::now() + Duration::from_secs(8);
    while !controller.queue_edit_available() {
        controller.tick(Instant::now());
        assert!(Instant::now() < deadline);
        thread::sleep(Duration::from_millis(2));
    }
    let context = egui::Context::default();
    context.enable_accesskit();
    let mut app = GuiApp::new(controller);
    let first = draw_frame(&context, &mut app, vec![]);
    let open = action(
        &first,
        named(&first, "Queue"),
        egui::accesskit::Action::Click,
        None,
    );
    draw_frame(&context, &mut app, vec![open]);

    let mut input = egui::RawInput {
        dropped_files: [expected[0].clone(), folder.clone(), expected[2].clone()]
            .into_iter()
            .map(|path| Arc::new(LocalDrop(path)) as egui::DroppedFileHandle)
            .collect(),
        ..Default::default()
    };
    let mut frame = eframe::Frame::_new_kittest();
    let client = owner.client();
    let mut changed = false;
    loop {
        let mut rendered = context.run_ui(std::mem::take(&mut input), |ui| app.ui(ui, &mut frame));
        rendered.textures_delta.clear();
        let earph_desktop::Reply::Receipt(receipt) = client
            .request(&query(Command::QueueGet {
                offset: 0,
                limit: 16,
            }))
            .unwrap()
        else {
            panic!("queue receipt");
        };
        let Some(earph_desktop::ResultView::Queue(queue)) = receipt.result else {
            panic!("queue");
        };
        if queue.total == 1 && !changed {
            match change {
                ImportChange::ChangeVolume => {
                    let request = earph_desktop::Request::mutation(
                        earph_core::ids::RequestId::new(unique()).unwrap(),
                        &owner.state(),
                        Command::VolumeCaps {
                            software_millidecibels: -3000,
                            hardware_millidecibels: None,
                        },
                    )
                    .unwrap();
                    assert!(matches!(client.request(&request).unwrap(),
                        earph_desktop::Reply::Receipt(r) if r.status == earph_desktop::ReplyStatus::Applied));
                }
                ImportChange::MoveFolder => {
                    fs::rename(&folder, owner.runtime.join("moved")).unwrap()
                }
                _ => {}
            }
            changed = true;
        }
        if matches!(change, ImportChange::MoveFolder | ImportChange::LoseReply) {
            let error_visible = rendered
                .platform_output
                .accesskit_update
                .as_ref()
                .is_some_and(|tree| {
                    tree.nodes.iter().any(|(_, node)| {
                        node.label().or_else(|| node.value()).is_some_and(|s| {
                            s.contains("Queue import stopped")
                                || s.contains("Remaining dropped paths")
                                || s.contains("last dropped path")
                        })
                    })
                });
            if error_visible {
                assert_eq!(queue.total, 1, "The last path must remain unsubmitted");
                assert_eq!(Path::new(&queue.entries[0].path), expected[0]);
                break;
            }
        } else if queue.total == expected.len() {
            let actual: Vec<_> = queue
                .entries
                .iter()
                .map(|entry| Path::new(&entry.path))
                .collect();
            assert_eq!(actual, expected);
            break;
        }
        assert!(
            Instant::now() < deadline,
            "The queue contains {} of the dropped tracks",
            queue.total
        );
        thread::sleep(Duration::from_millis(20));
    }
    let state = owner.state();
    assert!(state.session_id.is_none() && state.muted && !state.output_consented);
}

#[test]
fn listening_status_keeps_controls_visible_and_reveals_the_exact_owner_on_request() {
    let owner = Owner::start();
    let mut controller = GuiController::new();
    controller.handle(UiIntent::Attach {
        runtime: owner.runtime.to_str().unwrap().into(),
    });
    let deadline = Instant::now() + Duration::from_secs(8);
    while !controller.queue_edit_available() {
        controller.tick(Instant::now());
        assert!(Instant::now() < deadline);
        thread::sleep(Duration::from_millis(2));
    }
    let owner_id = owner.state().owner_id.unwrap();
    let has_owner = |tree: &egui::accesskit::TreeUpdate| {
        tree.nodes.iter().any(|(_, node)| {
            node.label()
                .or_else(|| node.value())
                .is_some_and(|s| s.starts_with("Owner: ") && s.contains(owner_id.as_str()))
        })
    };
    let context = egui::Context::default();
    context.enable_accesskit();
    let mut app = GuiApp::new(controller);
    let first = draw_frame(&context, &mut app, vec![]);
    assert!(
        !has_owner(&first),
        "The listening view exposes internal IDs"
    );
    for control in ["Add a track to play", "Mute", "Stop"] {
        named(&first, control);
    }
    let click = action(
        &first,
        named(&first, "Playback details"),
        egui::accesskit::Action::Click,
        None,
    );
    let open = draw_frame(&context, &mut app, vec![click]);
    assert!(has_owner(&open));
    let click = action(
        &open,
        named(&open, "Queue"),
        egui::accesskit::Action::Click,
        None,
    );
    let queue = draw_frame(&context, &mut app, vec![click]);
    let play = named(&queue, "Play");
    assert!(
        queue
            .nodes
            .iter()
            .find(|(id, _)| *id == play)
            .unwrap()
            .1
            .is_disabled()
    );
}

#[test]
fn signal_path_keeps_missing_playback_facts_unknown_after_real_owner_observation() {
    let owner = Owner::start();
    let before = owner.state();
    let labels = widgets::signal_path_labels(owner.runtime.to_str().unwrap());
    for expected in [
        "Playback observation: unavailable",
        "Backend format: unknown",
        "Native device identity: unknown",
        "Output activity: unavailable",
    ] {
        assert!(
            labels.iter().any(|label| label == expected),
            "missing observed fact: {expected}; {labels:?}"
        );
    }
    let after = owner.state();
    assert_eq!(after.revision, before.revision);
    assert_eq!(after.epochs, before.epochs);
    assert!(after.muted && !after.output_consented && after.playback.is_none());
}

#[test]
fn fixed_output_arming_is_read_explicitly_and_invalidated_by_an_owner_revision() {
    use earph_core::{control::Command, ids::RequestId};
    let owner = Owner::start();
    let apply = |payload| {
        let command: Command = serde_json::from_value(payload).unwrap();
        let request = earph_desktop::Request::mutation(
            RequestId::new(unique()).unwrap(),
            &owner.state(),
            command,
        )
        .unwrap();
        let reply = owner.client().request(&request).unwrap();
        assert!(
            matches!(reply, earph_desktop::Reply::Receipt(ref r) if r.status == earph_desktop::ReplyStatus::Applied)
        );
    };
    apply(serde_json::json!({"method":"output.select","output":{
        "backend":"alsa","route":"system","endpoint":"unopened-arming-fixture","device_id":"dac","profile_id":"phones",
        "period_frames":64,"buffer_frames":256,"volume_mode":"fixed","fidelity":"strict_preservation"
    }}));
    apply(serde_json::json!({"method":"output.consent","device_id":"dac","profile_id":"phones"}));
    let mut controller = GuiController::new();
    controller.handle(UiIntent::Attach {
        runtime: owner.runtime.to_str().unwrap().into(),
    });
    let deadline = Instant::now() + Duration::from_secs(10);
    while !controller.connected() || controller.busy() {
        controller.tick(Instant::now());
        assert!(Instant::now() < deadline);
        thread::sleep(Duration::from_millis(2));
    }
    let context = egui::Context::default();
    context.enable_accesskit();
    let mut app = GuiApp::new(controller);
    let mut frame = eframe::Frame::_new_kittest();
    let mut draw = |events| {
        let mut output = context.run_ui(
            egui::RawInput {
                events,
                ..Default::default()
            },
            |ui| {
                eframe::App::ui(&mut app, ui, &mut frame);
            },
        );
        output.textures_delta.clear();
        output.platform_output.accesskit_update.unwrap()
    };
    let mut tree = draw(vec![]);
    let click = |tree: &egui::accesskit::TreeUpdate, label| {
        action(
            tree,
            named(tree, label),
            egui::accesskit::Action::Click,
            None,
        )
    };
    tree = draw(vec![click(&tree, "Output / Safety")]);
    named(&tree, "Fixed output arming is unknown.");
    for (button, expected) in [
        (
            "Read fixed arming",
            "The owner last reported this fixed output as unarmed.",
        ),
        (
            "Arm current fixed output",
            "Fixed output arming is unknown.",
        ),
        (
            "Read fixed arming",
            "The owner last reported this fixed output as armed.",
        ),
    ] {
        tree = draw(vec![click(&tree, button)]);
        while !tree
            .nodes
            .iter()
            .any(|(_, node)| node.label().or_else(|| node.value()) == Some(expected))
        {
            assert!(Instant::now() < deadline, "missing {expected}");
            thread::sleep(Duration::from_millis(2));
            tree = draw(vec![]);
        }
    }
    assert!(owner.state().muted && owner.state().playback.is_none());
}

#[test]
fn output_widgets_label_drafts_and_keep_each_signal_action_explicit() {
    let owner = Owner::start();
    let mut controller = GuiController::new();
    controller.handle(UiIntent::Attach {
        runtime: owner.runtime.to_str().unwrap().into(),
    });
    let deadline = Instant::now() + Duration::from_secs(10);
    while !controller.connected() || controller.busy() {
        controller.tick(Instant::now());
        assert!(Instant::now() < deadline);
        thread::sleep(Duration::from_millis(1));
    }
    let context = egui::Context::default();
    context.enable_accesskit();
    let mut app = GuiApp::new(controller);
    let tree = draw_frame(&context, &mut app, vec![]);
    let click = action(
        &tree,
        named(&tree, "Output / Safety"),
        egui::accesskit::Action::Click,
        None,
    );
    let tree = draw_frame(&context, &mut app, vec![click]);
    for label in [
        "Endpoint",
        "Configured device ID",
        "Configured profile ID",
        "Period frames",
        "Buffer frames",
        "Software level (millidecibels)",
        "Ramp frames",
        "Software cap (millidecibels)",
        "Hardware cap (millidecibels, optional)",
        "Source frame",
    ] {
        let id = named(&tree, label);
        assert!(
            tree.nodes
                .iter()
                .any(|(_, n)| n.labelled_by().contains(&id)),
            "field lacks accessible label: {label}"
        );
    }
    for label in [
        "Select output",
        "Approve current output",
        "Set independent caps",
        "Set software level",
        "Arm current fixed output",
        "Start selected local queue",
        "Pause",
        "Resume",
        "Seek to source frame",
        "Unmute current output",
        "Mute",
        "Stop",
        "Refresh devices",
        "Inspect endpoint",
    ] {
        named(&tree, label);
    }
    for text in [
        "Hardware volume control is unavailable.",
        "Sampled driver gain unknown",
        "Selected output intent: none",
        "Opened backend: unknown",
        "Consent observed: false",
    ] {
        named(&tree, text);
    }
    assert!(owner.state().muted && owner.state().output.is_none());
}

#[test]
fn editable_output_widgets_capture_exact_draft_and_safety_cancels_the_unsent_action() {
    let owner = Owner::start();
    let transport = receipt_fixture::ReceiptTransport::observation(owner.runtime.clone());
    let mut controller = GuiController::new();
    controller.handle(UiIntent::Attach {
        runtime: transport.runtime.to_str().unwrap().into(),
    });
    let deadline = Instant::now() + Duration::from_secs(10);
    while !controller.connected() || controller.busy() {
        controller.tick(Instant::now());
        assert!(Instant::now() < deadline);
        thread::sleep(Duration::from_millis(1));
    }
    transport.hold_next_state();
    controller.handle(UiIntent::Refresh);
    while !transport.state_held() {
        controller.tick(Instant::now());
        assert!(Instant::now() < deadline);
        thread::sleep(Duration::from_millis(1));
    }
    let context = egui::Context::default();
    context.enable_accesskit();
    let mut app = GuiApp::new(controller);
    let mut tree = draw_frame(&context, &mut app, vec![]);
    let click = action(
        &tree,
        named(&tree, "Output / Safety"),
        egui::accesskit::Action::Click,
        None,
    );
    tree = draw_frame(&context, &mut app, vec![click]);
    let click = action(
        &tree,
        named(&tree, "ALSA"),
        egui::accesskit::Action::Click,
        None,
    );
    tree = draw_frame(&context, &mut app, vec![click]);
    for (label, value) in [
        ("Endpoint", "owned-exact-endpoint"),
        ("Configured device ID", "local-device"),
        ("Configured profile ID", "local-profile"),
        ("Period frames", "128"),
        ("Buffer frames", "512"),
    ] {
        let label_id = named(&tree, label);
        let entry = tree
            .nodes
            .iter()
            .find(|(_, n)| n.labelled_by().contains(&label_id))
            .unwrap()
            .0;
        let set = action(
            &tree,
            entry,
            egui::accesskit::Action::SetValue,
            Some(egui::accesskit::ActionData::Value(value.into())),
        );
        tree = draw_frame(&context, &mut app, vec![set]);
    }
    let click = action(
        &tree,
        named(&tree, "Select output"),
        egui::accesskit::Action::Click,
        None,
    );
    draw_frame(&context, &mut app, vec![click]);
    tree = draw_frame(&context, &mut app, vec![]);
    assert!(
        tree.nodes
            .iter()
            .filter_map(|(_, n)| n.label().or_else(|| n.value()))
            .any(|s| s.contains("not sent")
                && s.contains("owned-exact-endpoint")
                && s.contains("local-profile")
                && s.contains("period_frames: 128"))
    );
    for label in [
        "Select output",
        "Set software level",
        "Set independent caps",
    ] {
        let id = named(&tree, label);
        assert!(
            tree.nodes
                .iter()
                .find(|(n, _)| *n == id)
                .unwrap()
                .1
                .is_disabled()
        );
    }
    let click = action(
        &tree,
        named(&tree, "Mute"),
        egui::accesskit::Action::Click,
        None,
    );
    draw_frame(&context, &mut app, vec![click]);
    transport.release_state();
    assert!(owner.state().muted && owner.state().output.is_none());
}

#[test]
#[cfg(target_os = "linux")]
fn discovery_widgets_disambiguate_exact_endpoints_and_copy_only_selection_intent() {
    use common::process::ProcessOwner;
    use earph_core::control::OutputBackend;
    let artifacts = std::path::PathBuf::from("/tmp").join(unique());
    std::fs::create_dir(&artifacts).unwrap();
    let config = artifacts.join("alsa.conf");
    std::fs::write(&config, "ctl.hw { @args [ CARD ] @args.CARD { type string } type hw card $CARD }\npcm.null { type null hint { show on description \"Owned duplicate label\" } }\npcm.owned_other { type null hint { show on description \"Owned duplicate label\" } }\n").unwrap();
    let mut owner = ProcessOwner::with_configuration(Some(&config));
    let transport = receipt_fixture::ReceiptTransport::observation(owner.runtime.clone());
    let mut controller = GuiController::new();
    controller.handle(UiIntent::Attach {
        runtime: transport.runtime.to_str().unwrap().into(),
    });
    let deadline = Instant::now() + Duration::from_secs(15);
    while !controller.connected() || controller.busy() {
        controller.tick(Instant::now());
        assert!(Instant::now() < deadline);
        thread::sleep(Duration::from_millis(1));
    }
    controller.handle(UiIntent::Discover {
        backend: OutputBackend::Alsa,
        endpoint: None,
    });
    while controller.discovery().is_none() || controller.busy() {
        controller.tick(Instant::now());
        assert!(Instant::now() < deadline, "{:?}", controller.error());
        thread::sleep(Duration::from_millis(1));
    }
    let context = egui::Context::default();
    context.enable_accesskit();
    let mut app = GuiApp::new(controller);
    let tree = draw_frame(&context, &mut app, vec![]);
    let click = action(
        &tree,
        named(&tree, "Output / Safety"),
        egui::accesskit::Action::Click,
        None,
    );
    let mut tree = draw_frame(&context, &mut app, vec![click]);
    for expected in ["Exact endpoint: null", "Exact endpoint: owned_other"] {
        named(&tree, expected);
    }
    let click = action(
        &tree,
        named(&tree, "Core Audio"),
        egui::accesskit::Action::Click,
        None,
    );
    tree = draw_frame(&context, &mut app, vec![click]);
    let inspect = named(&tree, "Inspect this endpoint");
    assert!(
        !tree
            .nodes
            .iter()
            .find(|(id, _)| *id == inspect)
            .unwrap()
            .1
            .is_disabled(),
        "inventory inspection used the unrelated draft backend"
    );
    let label = named(&tree, "Configured profile ID");
    let entry = tree
        .nodes
        .iter()
        .find(|(_, n)| n.labelled_by().contains(&label))
        .unwrap()
        .0;
    let set = action(
        &tree,
        entry,
        egui::accesskit::Action::SetValue,
        Some(egui::accesskit::ActionData::Value(
            "retained-profile-draft".into(),
        )),
    );
    tree = draw_frame(&context, &mut app, vec![set]);
    let click = action(
        &tree,
        named(&tree, "Copy backend and endpoint to draft"),
        egui::accesskit::Action::Click,
        None,
    );
    tree = draw_frame(&context, &mut app, vec![click]);
    let label = named(&tree, "Endpoint");
    let copied = tree
        .nodes
        .iter()
        .find(|(_, n)| n.labelled_by().contains(&label))
        .unwrap()
        .1
        .value()
        .unwrap();
    assert!(["null", "owned_other"].contains(&copied));
    let label = named(&tree, "Configured profile ID");
    assert_eq!(
        tree.nodes
            .iter()
            .find(|(_, n)| n.labelled_by().contains(&label))
            .unwrap()
            .1
            .value(),
        Some("retained-profile-draft")
    );
    assert!(transport.frames.lock().unwrap().iter().all(|b| {
        serde_json::from_slice::<earph_core::control::CommandEnvelope>(b)
            .unwrap()
            .payload
            .is_query()
    }));
    drop(app);
    owner.stop().unwrap();
}

#[test]
fn queue_widgets_accept_one_action_during_observation_and_show_local_waiting() {
    let owner = Owner::start();
    let transport = receipt_fixture::ReceiptTransport::observation(owner.runtime.clone());
    let mut controller = GuiController::new();
    controller.handle(UiIntent::Attach {
        runtime: transport.runtime.to_str().unwrap().into(),
    });
    let deadline = Instant::now() + Duration::from_secs(10);
    while !controller.connected() || controller.queue().is_none() || controller.busy() {
        controller.tick(Instant::now());
        assert!(Instant::now() < deadline);
        thread::sleep(Duration::from_millis(1));
    }
    transport.hold_next_state();
    controller.handle(UiIntent::Refresh);
    while !transport.state_held() {
        controller.tick(Instant::now());
        assert!(Instant::now() < deadline);
        thread::sleep(Duration::from_millis(1));
    }
    let context = egui::Context::default();
    context.enable_accesskit();
    let mut app = GuiApp::new(controller);
    let tree = draw_frame(&context, &mut app, vec![]);
    let click = action(
        &tree,
        named(&tree, "Queue"),
        egui::accesskit::Action::Click,
        None,
    );
    let tree = draw_frame(&context, &mut app, vec![click]);
    for name in ["Add file", "Add folder"] {
        let id = named(&tree, name);
        assert!(
            !tree
                .nodes
                .iter()
                .find(|(node, _)| *node == id)
                .unwrap()
                .1
                .is_disabled(),
            "background observation disabled {name}"
        );
    }
    let label = named(&tree, "File path");
    let entry = tree
        .nodes
        .iter()
        .find(|(_, node)| node.labelled_by().contains(&label))
        .expect("File path label must name its entry")
        .0;
    let value = action(
        &tree,
        entry,
        egui::accesskit::Action::SetValue,
        Some(egui::accesskit::ActionData::Value(
            "/widget-waiting.wav".into(),
        )),
    );
    let tree = draw_frame(&context, &mut app, vec![value]);
    let click = action(
        &tree,
        named(&tree, "Add file"),
        egui::accesskit::Action::Click,
        None,
    );
    draw_frame(&context, &mut app, vec![click]);
    let tree = draw_frame(&context, &mut app, vec![]);
    assert!(
        tree.nodes
            .iter()
            .filter_map(|(_, node)| node.label().or_else(|| node.value()))
            .any(|text| text.contains("waiting")
                && text.contains("not sent")
                && text.contains("/widget-waiting.wav"))
    );
    for name in ["Add file", "Add folder"] {
        let id = named(&tree, name);
        assert!(
            tree.nodes
                .iter()
                .find(|(node, _)| *node == id)
                .unwrap()
                .1
                .is_disabled(),
            "waiting edit left another action enabled"
        );
    }
    for name in ["Mute", "Stop"] {
        let id = named(&tree, name);
        assert!(
            !tree
                .nodes
                .iter()
                .find(|(node, _)| *node == id)
                .unwrap()
                .1
                .is_disabled()
        );
    }
    transport.release_state();
}
