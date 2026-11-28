// ABOUTME: Exercises profile and DSP forms through actual renderer accessibility actions.
// ABOUTME: Keeps these pure draft checks separate from real-owner and native qualification.
mod common;
use earph_desktop::gui::{GuiApp, GuiController, UiIntent};
use eframe::egui;

fn draw(
    context: &egui::Context,
    app: &mut GuiApp,
    events: Vec<egui::Event>,
) -> egui::accesskit::TreeUpdate {
    let mut output = context.run_ui(
        egui::RawInput {
            events,
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1600.0, 7000.0),
            )),
            ..Default::default()
        },
        |ui| eframe::App::ui(app, ui, &mut eframe::Frame::_new_kittest()),
    );
    output.textures_delta.clear();
    output.platform_output.accesskit_update.unwrap()
}
fn named(tree: &egui::accesskit::TreeUpdate, label: &str) -> egui::accesskit::NodeId {
    tree.nodes
        .iter()
        .find(|(_, n)| {
            n.role() != egui::accesskit::Role::TextRun
                && n.label().or_else(|| n.value()) == Some(label)
        })
        .unwrap_or_else(|| panic!("missing widget {label}"))
        .0
}
fn click(tree: &egui::accesskit::TreeUpdate, target: egui::accesskit::NodeId) -> egui::Event {
    egui::Event::AccessKitActionRequest(egui::accesskit::ActionRequest {
        action: egui::accesskit::Action::Click,
        target_tree: tree.tree_id,
        target_node: target,
        data: None,
    })
}

#[test]
fn profile_editor_exposes_labeled_draft_and_separate_owner_actions_without_attachment() {
    let context = egui::Context::default();
    context.enable_accesskit();
    let mut app = GuiApp::new(GuiController::new());
    let tree = draw(&context, &mut app, vec![]);
    let event = click(&tree, named(&tree, "Profiles / DSP"));
    let tree = draw(&context, &mut app, vec![event]);
    for label in [
        "Profile ID",
        "Profile name",
        "Profile configured device ID",
        "Requested exact PCM rate (Hz, optional)",
        "Manual listening setup",
        "Profile software cap (millidecibels)",
        "Profile hardware cap (millidecibels, optional)",
        "Profile resident byte limit",
        "Profile preparation byte limit",
        "Frame limit (required to activate Low Latency)",
        "GraphIntent JSON",
    ] {
        let id = named(&tree, label);
        assert!(
            tree.nodes
                .iter()
                .any(|(_, n)| n.labelled_by().contains(&id)),
            "unlabeled input {label}"
        );
    }
    for label in [
        "Requested layout",
        "Mono",
        "Stereo",
        "Requested PCM representation",
        "Signed 16-bit",
        "Signed 24-bit",
        "Signed 32-bit",
        "Float 64-bit",
    ] {
        named(&tree, label);
    }
    for action in [
        "Refresh profiles",
        "Load selected profile into draft",
        "Create profile",
        "Update selected profile",
        "Find profile for output",
        "Resolve with selected profile",
        "Inspect graph",
        "Validate against current source",
        "Prepare graph",
        "Commit prepared graph",
        "Prepare selected profile",
        "Apply prepared profile",
    ] {
        let id = named(&tree, action);
        assert!(
            tree.nodes
                .iter()
                .find(|(node, _)| *node == id)
                .unwrap()
                .1
                .is_disabled(),
            "disconnected owner action enabled: {action}"
        );
    }
    for label in [
        "Selected saved reference (local choice): none",
        "Correction source and provenance",
        "Packages and associations",
        "Accept raw edits",
        "Reconciled preparations remain receipt history. Use a fresh explicit Prepare before activation. The owner may retain its earlier candidate until expiry or a context change.",
    ] {
        named(&tree, label);
    }
}

#[test]
fn operator_can_find_a_profile_for_the_output_after_choosing_a_manual_profile() {
    use std::time::{Duration, Instant};
    let owner = common::Owner::start();
    let mut gui = GuiController::new();
    gui.handle(UiIntent::Attach {
        runtime: owner.runtime.to_string_lossy().into_owned(),
    });
    let until = |gui: &mut GuiController, ready: fn(&GuiController) -> bool| {
        let deadline = Instant::now() + Duration::from_secs(8);
        while !ready(gui) {
            gui.tick(Instant::now());
            assert!(Instant::now() < deadline, "{:?}", gui.error());
            std::thread::sleep(Duration::from_millis(2));
        }
    };
    until(&mut gui, |g| g.connected() && !g.busy());
    gui.handle(UiIntent::ProfileAction {
        basis: std::sync::Arc::new(gui.state().unwrap().clone()),
        command: common::profile_payload(),
    });
    until(&mut gui, |g| !g.busy() && g.profile_record().is_some());
    let hash = gui.profile_record().unwrap().profile_sha256;
    let row = format!(
        "Owned desktop intent · desktop-profile · revision 1 · {}",
        hash.as_str()
    );
    let context = egui::Context::default();
    context.enable_accesskit();
    let mut app = GuiApp::new(gui);
    let mut tree = draw(&context, &mut app, vec![]);
    let mut press = |label: &str, expected: &str| {
        let deadline = Instant::now() + Duration::from_secs(8);
        let target = loop {
            tree = draw(&context, &mut app, vec![]);
            if let Some((id, _)) = tree.nodes.iter().find(|(_, node)| {
                !node.is_disabled()
                    && node.supports_action(egui::accesskit::Action::Click)
                    && node.label().or_else(|| node.value()) == Some(label)
            }) {
                break *id;
            }
            assert!(Instant::now() < deadline, "missing enabled widget {label}");
            std::thread::sleep(Duration::from_millis(3));
        };
        let action = click(&tree, target);
        tree = draw(&context, &mut app, vec![action]);
        let deadline = Instant::now() + Duration::from_secs(8);
        while !tree.nodes.iter().any(|(_, n)| {
            n.label()
                .or_else(|| n.value())
                .is_some_and(|s| s.contains(expected))
        }) {
            if Instant::now() >= deadline {
                let relevant: Vec<_> = tree
                    .nodes
                    .iter()
                    .filter_map(|(_, n)| n.label().or_else(|| n.value()))
                    .filter(|s| {
                        s.contains("Selected saved")
                            || s.contains("Resolution requests")
                            || s.contains("Profile draft error")
                    })
                    .collect();
                panic!("after {label}, missing {expected}: {relevant:?}");
            }
            std::thread::sleep(Duration::from_millis(3));
            tree = draw(&context, &mut app, vec![]);
        }
    };
    press("Profiles / DSP", "Refresh profiles");
    press("Refresh profiles", &row);
    press(
        &row,
        "Selected saved reference (local choice): desktop-profile",
    );
    press(
        "Get selected profile",
        "Observed saved profile: desktop-profile",
    );
    press("Load selected profile into draft", "offline");
    press("Resolve with selected profile", "reason: Manual");
    press("Find profile for output", "reason: NoVerifiedMatch");
    let state = owner.state();
    assert!(state.muted && !state.output_consented && state.output.is_none());
}

#[test]
fn sendspin_draft_shows_its_selected_source() {
    let context = egui::Context::default();
    context.enable_accesskit();
    let mut app = GuiApp::new(GuiController::new());
    let tree = draw(&context, &mut app, vec![]);
    let event = click(&tree, named(&tree, "Profiles / DSP"));
    let tree = draw(&context, &mut app, vec![event]);
    let event = click(&tree, named(&tree, "Sendspin"));
    draw(&context, &mut app, vec![event]);
    let tree = draw(&context, &mut app, vec![]);
    named(
        &tree,
        "Keep the stream’s sample rate and choose 64-bit floating-point processing.",
    );
    assert!(!tree.nodes.iter().any(|(_, node)| {
        node.label().or_else(|| node.value()) == Some("Profile source policy: LocalFile")
    }));
}
