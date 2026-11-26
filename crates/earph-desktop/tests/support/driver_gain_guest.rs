// ABOUTME: Clicks the real safety form against the resident owner in the private virtual USB guest.
// ABOUTME: Checks exact receipt replay, replacement, driver-reported gain and removal while muted.
use super::super::{GuiApp, GuiController, UiIntent};
use crate::{Presentation, TransportView};
use eframe::egui::{self, accesskit};
use std::{
    fs,
    path::Path,
    thread,
    time::{Duration, Instant},
};

fn until(app: &mut GuiApp, condition: impl Fn(&GuiController) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(8);
    while !condition(&app.controller) {
        assert!(
            Instant::now() < deadline,
            "{:?}: {}",
            app.controller.error(),
            app.controller.driver_gain_text()
        );
        app.controller.tick(Instant::now());
        thread::sleep(Duration::from_millis(4));
    }
}
fn draw(
    app: &mut GuiApp,
    context: &egui::Context,
    events: Vec<egui::Event>,
) -> accesskit::TreeUpdate {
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
fn full_tree(app: &mut GuiApp) -> (egui::Context, accesskit::TreeUpdate) {
    let context = egui::Context::default();
    context.enable_accesskit();
    let tree = draw(app, &context, vec![]);
    (context, tree)
}
fn named(tree: &accesskit::TreeUpdate, label: &str) -> (accesskit::NodeId, bool) {
    let (id, node) = tree
        .nodes
        .iter()
        .find(|(_, n)| {
            n.role() != accesskit::Role::TextRun && n.label().or_else(|| n.value()) == Some(label)
        })
        .unwrap_or_else(|| panic!("missing painted widget: {label}"));
    (*id, node.is_disabled())
}
fn click(app: &mut GuiApp, label: &str) {
    let (context, tree) = full_tree(app);
    let (id, disabled) = named(&tree, label);
    assert!(!disabled, "{label} disabled");
    draw(
        app,
        &context,
        vec![egui::Event::AccessKitActionRequest(
            accesskit::ActionRequest {
                action: accesskit::Action::Click,
                target_tree: tree.tree_id,
                target_node: id,
                data: None,
            },
        )],
    );
}
fn painted(app: &mut GuiApp, text: &str, enabled: bool) {
    let (_, tree) = full_tree(app);
    named(&tree, text);
    assert_eq!(!named(&tree, "Read driver gain").1, enabled);
    println!("PAINTED {text}");
}
fn gain_requests(controller: &GuiController) -> Vec<(String, Presentation)> {
    controller
        .receipts()
        .filter(|r| {
            matches!(
                r.request.envelope().payload,
                earph_core::control::Command::DevicesEvidence {
                    action: earph_core::devices::DeviceEvidenceAction::ObserveDriverGain { .. },
                    ..
                }
            )
        })
        .map(|r| {
            (
                r.request.envelope().request_id.as_str().to_owned(),
                r.presentation,
            )
        })
        .collect()
}

#[test]
#[ignore = "requires the private two-DAC owner guest and its helper gate"]
fn click_samples_only_the_observed_open_and_hides_retired_gain() {
    assert!(Path::new("/gain-helper").is_file());
    assert_eq!(std::env::var("HOME").unwrap(), "/tmp/private");
    let hold = Path::new("/tmp/private/hold");
    let entered = Path::new("/tmp/private/entered");
    let mut gui = GuiController::new();
    gui.handle(UiIntent::Attach {
        runtime: "/tmp/private/runtime".into(),
    });
    let mut app = GuiApp::new(gui);
    until(&mut app, GuiController::driver_gain_available);
    click(&mut app, "Signal Path / Recovery");
    painted(&mut app, "Sampled driver gain unknown", true);
    click(&mut app, "Read diagnostic signal path");
    until(&mut app, |g| g.diagnostics.signal_path.is_some());
    let path_read = app
        .controller
        .diagnostics
        .signal_path
        .as_ref()
        .unwrap()
        .1
        .clone();
    click(&mut app, "Output / Safety");
    painted(&mut app, "Sampled driver gain unknown", true);
    assert!(gain_requests(&app.controller).is_empty());
    let original = std::sync::Arc::new(app.controller.state().unwrap().clone());
    fs::write(hold, []).unwrap();
    click(&mut app, "Read driver gain");
    until(&mut app, |g| {
        entered.exists()
            && gain_requests(g)
                .first()
                .is_some_and(|r| r.1 == Presentation::Accepted)
    });
    let first = gain_requests(&app.controller)[0].0.clone();
    painted(&mut app, "Driver gain read pending", false);
    fs::remove_file(hold).unwrap();
    until(&mut app, |g| {
        g.driver_gain_available()
            && g.driver_gain_text()
                .contains("left -50 centidB, right -50 centidB, playback switch enabled")
    });
    let read = app.controller.driver_gain_text();
    let submitted = app
        .controller
        .receipts()
        .find(|r| r.request.envelope().request_id.as_str() == first)
        .unwrap();
    let Some(Ok(crate::Reply::Receipt(reply))) = submitted.outcome else {
        panic!("missing terminal receipt")
    };
    let Some(crate::ResultView::DeviceDriverGain(gain)) = &reply.result else {
        panic!("missing driver sample")
    };
    assert!(read.ends_with(&format!(
        "(ALSA USB mixer, owner monotonic time {} ns)",
        gain.completed_monotonic_ns
    )));
    assert!(gain.completed_monotonic_ns > path_read.binding.monotonic_ns);
    println!(
        "OWNER_TIMES signal_path_ns={} driver_completed_ns={}",
        path_read.binding.monotonic_ns, gain.completed_monotonic_ns
    );
    painted(&mut app, &read, true);
    click(&mut app, "Signal Path / Recovery");
    painted(&mut app, &read, true);
    assert_eq!(
        app.controller
            .diagnostics
            .signal_path
            .as_ref()
            .unwrap()
            .1
            .binding,
        path_read.binding
    );
    assert_eq!(
        gain_requests(&app.controller),
        [(first, Presentation::Applied)]
    );
    assert!(app.controller.state().unwrap().muted);

    app.controller.handle(UiIntent::Stop);
    until(&mut app, |g| {
        g.state()
            .is_some_and(|s| s.transport == TransportView::Idle)
    });
    painted(&mut app, "Previous driver gain sample is stale", false);
    fs::write("/tmp/private/gui-stopped", []).unwrap();
    until(&mut app, GuiController::driver_gain_available);
    painted(&mut app, "Previous driver gain sample is stale", true);
    app.controller
        .handle(UiIntent::ReadDriverGain { basis: original });
    assert!(
        app.controller
            .error()
            .is_some_and(|e| e.contains("Refresh the selected open direct ALSA output"))
    );
    assert_eq!(gain_requests(&app.controller).len(), 1);

    fs::remove_file(entered).unwrap();
    fs::write(hold, []).unwrap();
    click(&mut app, "Read driver gain");
    until(&mut app, |g| {
        entered.exists()
            && gain_requests(g)
                .last()
                .is_some_and(|r| r.1 == Presentation::Accepted)
    });
    println!("OBSERVE_UNPLUG_NOW");
    until(&mut app, |_| {
        !Path::new("/sys/class/sound/pcmC0D0p").exists()
    });
    fs::remove_file(hold).unwrap();
    until(&mut app, |g| {
        g.driver_gain_text()
            .starts_with("Sampled driver gain unknown (ALSA USB mixer, owner monotonic time")
    });
    let unavailable = app.controller.driver_gain_text();
    let enabled = app.controller.driver_gain_available();
    painted(&mut app, &unavailable, enabled);
    assert_eq!(gain_requests(&app.controller).len(), 2);
    assert!(app.controller.state().unwrap().muted);
}
