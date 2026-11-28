// ABOUTME: Add an allocation window to a private copy of the actual PCM command worker.
// ABOUTME: Bound it by command dequeue and successful delivery of the matching host event.
import fs from 'node:fs'
import path from 'node:path'

const crate = path.join(process.argv[2], 'crates/earph-engine')

function replaceOnce(file, from, to) {
  const name = path.join(crate, file)
  const source = fs.readFileSync(name, 'utf8')
  if (source.split(from).length !== 2) {
    throw new Error('Measurement anchor changed in ' + file)
  }
  fs.writeFileSync(name, source.replace(from, to))
}

replaceOnce('src/worker.rs', '            queued.fetch_sub(1, Ordering::AcqRel);', `            match &action {
                Action::Seek { .. } => earph_step_allocations::worker_start("seek"),
                Action::ActivateGraph { .. } => earph_step_allocations::worker_start("graph"),
                _ => {}
            }
            queued.fetch_sub(1, Ordering::AcqRel);`)
replaceOnce('src/worker/event_delivery.rs', '            match self.host.try_send(event) {\n                Ok(()) => {}', `            let end = match &event {
                Event::Paused { .. } => "seek",
                Event::GraphActivated(_) => "graph",
                _ => "",
            };
            match self.host.try_send(event) {
                Ok(()) => earph_step_allocations::worker_finish(end), `)
fs.appendFileSync(path.join(crate, 'tests/support/allocations.rs'), `
thread_local! {
    static WORKER_OPERATION: Cell<Option<&'static str>> = const { Cell::new(None) };
}
pub fn worker_start(label: &'static str) {
    assert!(WORKER_OPERATION.replace(Some(label)).is_none());
    COUNTS.with(|v| v.set(AllocationCounts::default()));
    TRACKING.with(|v| v.set(true));
}
pub fn worker_finish(label: &str) {
    if WORKER_OPERATION.get() == Some(label) {
        TRACKING.with(|v| v.set(false));
        WORKER_OPERATION.set(None);
        let counts = COUNTS.with(Cell::get);
        eprintln!("WORKER {label} allocations={} frees={}",counts.allocations, counts.frees);
    }
}
`)
fs.appendFileSync(path.join(crate, 'src/worker/tests/local_seek.rs'), `
#[test]
fn measure_plain_seek_acknowledgements() {
    let (mut worker, mut state, entries, _) = muted_worker_for_seek();
    for target in [17, 29] {
        state.snapshot.epochs = state.snapshot.epochs.next_stream().unwrap();
        worker.send(Action::Seek { settings: state.clone(), position: target }).unwrap();
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            match worker.events.recv_timeout(deadline.saturating_duration_since(Instant::now())).unwrap() {
                Event::Paused { epochs, observation } => {
                    assert_eq!(epochs, state.snapshot.epochs);
                    assert_eq!(observation.entry_id(), &entries[0].id);
                    assert_eq!(observation.pcm().unwrap().source_position_frames, target);
                    break;
                }
                Event::Failed { error, .. } => panic!("seek failed: {error:?}"),
                _ => {}
            }
        }
    }
}
`)
