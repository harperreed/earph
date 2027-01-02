// ABOUTME: Reproduces a queue fence race against a real owner and subsequent automatic recovery.
// ABOUTME: Keeps recovered background warnings separate from retained foreground failures.
mod common;
use common::*;
use earph_core::control::Command;
use earph_desktop::{
    Request,
    gui::{GuiController, UiIntent},
};
use std::{
    thread,
    time::{Duration, Instant},
};

fn until(gui: &mut GuiController, predicate: impl Fn(&GuiController) -> bool) {
    tick_until(gui, Instant::now, predicate);
}

fn tick_until(
    gui: &mut GuiController,
    clock: impl Fn() -> Instant,
    predicate: impl Fn(&GuiController) -> bool,
) {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        gui.tick(clock());
        if predicate(gui) {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "observation timed out: {:?}",
            gui.error()
        );
        thread::sleep(Duration::from_millis(1));
    }
}
fn append(owner: &Owner, path: &str) {
    owner
        .client()
        .request(
            &Request::mutation(
                earph_core::ids::RequestId::new(unique()).unwrap(),
                &owner.state(),
                Command::QueueAppend { path: path.into() },
            )
            .unwrap(),
        )
        .unwrap();
}

#[test]
fn successful_fenced_refresh_clears_its_recovered_background_warning() {
    let owner = Owner::start();
    let proxy = proxy::Proxy::hold_first_queue_reply(owner.runtime.clone());
    let mut gui = GuiController::new();
    gui.handle(UiIntent::Attach {
        runtime: proxy.runtime.to_str().unwrap().into(),
    });
    until(&mut gui, |_| proxy.entered.try_recv().is_ok());
    append(&owner, "/owned-observation-race.wav");
    proxy.release();
    let now = Instant::now();
    tick_until(
        &mut gui,
        || now,
        |g| g.error().is_some_and(|e| e.contains("changed during read")),
    );
    assert!(gui.queue_stale());
    assert!(
        gui.busy(),
        "a changed final fence must start a fresh read immediately"
    );
    tick_until(
        &mut gui,
        || now,
        |g| !g.busy() && !g.queue_stale() && g.queue().is_some_and(|q| q.entries.len() == 1),
    );
    assert!(
        gui.error().is_none(),
        "successful automatic queue adoption retained its old warning: {:?}",
        gui.error()
    );
}

#[test]
fn successful_background_refresh_does_not_clear_an_unrelated_foreground_error() {
    let owner = Owner::start();
    let mut gui = GuiController::new();
    gui.handle(UiIntent::Attach {
        runtime: owner.runtime.to_str().unwrap().into(),
    });
    until(&mut gui, |g| g.connected() && !g.busy());
    gui.handle(UiIntent::ControlEdit {
        basis: std::sync::Arc::new(gui.state().unwrap().clone()),
        command: Command::OwnerShutdown,
    });
    let error = gui.error().unwrap().to_owned();
    let before = gui.observed_at().unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    while gui.observed_at().unwrap() == before || gui.busy() {
        gui.tick(Instant::now());
        assert!(Instant::now() < deadline);
        thread::sleep(Duration::from_millis(1));
    }
    assert_eq!(gui.error(), Some(error.as_str()));
}

#[test]
fn revised_queue_page_retries_once_and_never_rebases_a_waiting_edit() {
    let owner = Owner::start();
    let proxy = proxy::Proxy::forward(owner.runtime.clone());
    let mut gui = GuiController::new();
    gui.handle(UiIntent::Attach {
        runtime: proxy.runtime.to_str().unwrap().into(),
    });
    until(&mut gui, |g| g.queue_edit_available() && !g.busy());
    let old_basis = std::sync::Arc::new(gui.queue_basis().unwrap().clone());
    proxy.hold_next_state_reply();
    gui.handle(UiIntent::Refresh);
    let now = Instant::now();
    tick_until(&mut gui, || now, |_| proxy.entered.try_recv().is_ok());
    gui.handle(UiIntent::QueueEdit {
        basis: old_basis,
        command: Command::QueueAppend {
            path: "/stale.wav".into(),
        },
    });
    assert!(gui.queue_edit_pending());
    append(&owner, "/first.wav");
    proxy.release();
    tick_until(&mut gui, || now, |g| g.observation_error().is_some());
    assert!(gui.queue_stale());
    assert!(!gui.queue_edit_available());
    assert!(
        !gui.queue_edit_pending(),
        "the queued edit kept its old revision"
    );
    assert!(
        gui.error()
            .unwrap()
            .starts_with("Add to queue was not sent"),
        "{:?}",
        gui.error()
    );
    assert!(
        gui.busy(),
        "a changed page must start a fresh read immediately"
    );

    // The retry's real state reply must predate the second external append.
    // Withhold the next UI tick until that reply was produced.
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        let frames = proxy.frames.lock().unwrap();
        let (index, last) = frames.iter().enumerate().next_back().unwrap();
        let request: serde_json::Value = serde_json::from_slice(last).unwrap();
        if request["payload"]["method"] == "state.get"
            && proxy
                .runtime
                .join(format!("reply-{}.json", index + 1))
                .exists()
        {
            break;
        }
        drop(frames);
        assert!(Instant::now() < deadline, "missing retry state reply");
        thread::sleep(Duration::from_millis(1));
    }
    append(&owner, "/second.wav");
    tick_until(&mut gui, || now, |g| !g.busy());
    assert!(gui.queue_stale());
    let requests = proxy.frames.lock().unwrap().len();
    gui.tick(now + Duration::from_millis(499));
    assert!(
        !gui.busy(),
        "another change must retain the observation backoff"
    );
    assert_eq!(proxy.frames.lock().unwrap().len(), requests);
    tick_until(
        &mut gui,
        || now + Duration::from_millis(500),
        |g| !g.queue_stale(),
    );
    let queue = gui.queue().unwrap();
    assert_eq!(
        queue
            .entries
            .iter()
            .map(|entry| entry.path.as_str())
            .collect::<Vec<_>>(),
        ["/first.wav", "/second.wav"]
    );
    assert_eq!(owner.state().revision, 2);
}

#[test]
fn disconnected_state_read_waits_for_backoff_before_retry() {
    let owner = Owner::start();
    let proxy = proxy::Proxy::drop_first_state(owner.runtime.clone());
    let mut gui = GuiController::new();
    gui.handle(UiIntent::Attach {
        runtime: proxy.runtime.to_str().unwrap().into(),
    });
    let now = Instant::now();
    tick_until(&mut gui, || now, |g| g.error().is_some() && !g.busy());
    assert!(!gui.connected());
    assert!(gui.queue_stale());
    gui.tick(now + Duration::from_millis(499));
    assert!(!gui.busy());
    assert_eq!(proxy.frames.lock().unwrap().len(), 1);
    tick_until(
        &mut gui,
        || now + Duration::from_millis(500),
        |g| !g.queue_stale(),
    );
    assert!(gui.connected());
}

#[test]
fn shrinking_below_the_next_page_restarts_a_fenced_read_with_the_previous_rows_stale() {
    let owner = Owner::start();
    for entry in 0..65 {
        append(&owner, &format!("/entry-{entry}.wav"));
    }
    let proxy = proxy::Proxy::forward(owner.runtime.clone());
    let mut gui = GuiController::new();
    gui.handle(UiIntent::Attach {
        runtime: proxy.runtime.to_str().unwrap().into(),
    });
    until(&mut gui, |g| g.queue_edit_available() && !g.busy());
    let entries = &gui.queue().unwrap().entries;
    assert_eq!(entries.len(), 65);
    let remove = [entries[0].id.clone(), entries[1].id.clone()];
    let prior_requests = proxy.frames.lock().unwrap().len();

    let now = Instant::now();
    gui.handle(UiIntent::Refresh);
    tick_until(
        &mut gui,
        || now,
        |g| {
            g.receipts().any(|r| {
                r.in_flight
                    && matches!(
                        r.request.envelope().payload,
                        Command::QueueDisplay { offset: 0, .. }
                    )
            })
        },
    );
    // The owner served the old first page. Leave it queued until both removals apply.
    let first_page = proxy
        .runtime
        .join(format!("reply-{}.json", prior_requests + 2));
    let timeout = Instant::now() + Duration::from_secs(2);
    while !first_page.exists() {
        assert!(Instant::now() < timeout, "first page reply did not arrive");
        thread::sleep(Duration::from_millis(1));
    }
    for id in remove {
        owner
            .client()
            .request(
                &Request::mutation(
                    earph_core::ids::RequestId::new(unique()).unwrap(),
                    &owner.state(),
                    Command::QueueRemove { id },
                )
                .unwrap(),
            )
            .unwrap();
    }
    tick_until(
        &mut gui,
        || now,
        |g| {
            g.receipts().any(|r| {
                r.presentation == earph_desktop::Presentation::Rejected
                    && matches!(
                        r.request.envelope().payload,
                        Command::QueueDisplay { offset: 64, .. }
                    )
            })
        },
    );
    assert!(
        gui.queue_stale(),
        "old 65-entry queue remained fresh after its next page disappeared"
    );
    assert!(!gui.queue_edit_available());
    assert_eq!(gui.queue().unwrap().total, 65);
    assert!(
        gui.current_queue_display().is_none(),
        "stale rows cannot supply track labels"
    );
    assert!(
        gui.busy(),
        "the newer owner revision must trigger a fresh read"
    );
    tick_until(&mut gui, || now, |g| !g.queue_stale() && !g.busy());
    assert_eq!(gui.queue().unwrap().total, 63);
    assert_eq!(gui.current_queue_display().unwrap().queue.total, 63);
    assert_eq!(gui.queue().unwrap().entries[0].path, "/entry-2.wav");
    assert!(gui.error().is_none());
}
