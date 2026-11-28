// ABOUTME: Retains ordered worker transitions while the host's bounded FIFO is full.
// ABOUTME: Reserves storage for the in-flight source turn, its close and admitted safety commands.
use super::*;
use std::sync::mpsc::TrySendError;

pub(super) const EXHAUSTED: EngineError = EngineError::new(
    ErrorCode::ResourceBudgetExceeded,
    "playback stopped because the host lifecycle queue is full",
);
// DSD preparation describes up to 256 queue entries in one turn. A closed source can
// publish up to four transitions per command. Cover the prior commands, one
// racing admission, the safety reserve below, and the source teardown.
const RESERVE: usize = 256 + 4 * (2 * COMMANDS + 1) + 16;
const OPEN: usize = usize::MAX;

pub(super) struct Admission {
    slots: AtomicUsize,
    generation: std::sync::atomic::AtomicU64,
}
impl Admission {
    pub(super) fn new() -> Self {
        Self {
            slots: AtomicUsize::new(OPEN),
            generation: 0.into(),
        }
    }
    pub(super) fn hold(&self) {
        if self
            .slots
            .compare_exchange(OPEN, COMMANDS, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
        {
            self.generation.fetch_add(1, Ordering::Release);
        }
    }
    pub(super) fn generation(&self) -> u64 {
        self.generation.load(Ordering::Acquire)
    }
    pub(super) fn resume(&self) {
        self.slots.store(OPEN, Ordering::Release);
    }
    pub(super) fn allows(&self, reserved: bool, count: usize) -> bool {
        let slots = self.slots.load(Ordering::Acquire);
        slots == OPEN || (reserved && slots >= count)
    }
    pub(super) fn admit(&self, reserved: bool) -> Result<(), EngineError> {
        let mut slots = self.slots.load(Ordering::Acquire);
        while slots != OPEN {
            if !reserved {
                return Err(EXHAUSTED);
            }
            if slots == 0 {
                return Err(BUSY);
            }
            match self.slots.compare_exchange_weak(
                slots,
                slots - 1,
                Ordering::AcqRel,
                Ordering::Acquire,
            ) {
                Ok(_) => return Ok(()),
                Err(actual) => slots = actual,
            }
        }
        Ok(())
    }
}

/// Shutdown transfers the unread head and bounded channel before closing the primary sender.
type ShutdownTail = Arc<Mutex<Option<(Option<Event>, Receiver<Event>)>>>;

pub(crate) struct HostEvents {
    primary: Receiver<Event>,
    tail: ShutdownTail,
}
impl HostEvents {
    pub(super) fn new(primary: Receiver<Event>) -> Self {
        Self {
            primary,
            tail: Arc::default(),
        }
    }
    fn materialize(event: Event) -> Event {
        match event {
            Event::NetworkProgress(sample, ticket) => {
                Event::Network(sample.into_event(), Some(ticket))
            }
            other => other,
        }
    }
    fn next_tail(&self) -> Result<Event, TryRecvError> {
        let mut tail = self.tail.lock().map_err(|_| TryRecvError::Disconnected)?;
        let (head, rest) = tail.as_mut().ok_or(TryRecvError::Disconnected)?;
        head.take().map_or_else(|| rest.try_recv(), Ok)
    }
    pub(crate) fn try_recv(&self) -> Result<Event, TryRecvError> {
        match self.primary.try_recv() {
            Err(TryRecvError::Disconnected) => self.next_tail(),
            result => result,
        }
        .map(Self::materialize)
    }
    #[cfg(test)]
    pub(crate) fn recv_timeout(&self, wait: Duration) -> Result<Event, mpsc::RecvTimeoutError> {
        match self.primary.recv_timeout(wait) {
            Err(mpsc::RecvTimeoutError::Disconnected) => self
                .next_tail()
                .map_err(|_| mpsc::RecvTimeoutError::Disconnected),
            result => result,
        }
        .map(Self::materialize)
    }
}
pub(super) struct Delivery {
    host: SyncSender<Event>,
    staged: Receiver<Event>,
    tail: ShutdownTail,
    front: Option<Event>,
    pub(super) blocked: bool,
    pub(super) stopped: bool,
}
impl Delivery {
    pub(super) fn channel(capacity: usize) -> (HostEvents, (SyncSender<Event>, Self)) {
        let (host, receiver) = mpsc::sync_channel(capacity);
        let host_events = HostEvents::new(receiver);
        let tail = host_events.tail.clone();
        let (sender, staged) = mpsc::sync_channel(RESERVE);
        (
            host_events,
            (
                sender,
                Self {
                    host,
                    staged,
                    tail,
                    front: None,
                    blocked: false,
                    stopped: false,
                },
            ),
        )
    }
    pub(super) fn finish(self) {
        *self.tail.lock().expect("private event tail") = Some((self.front, self.staged));
    }
    /// Returns false only after the host released its receiver. A failed send retains ownership.
    pub(super) fn flush(&mut self, admission: &Admission) -> bool {
        while let Some(event) = self.front.take().or_else(|| self.staged.try_recv().ok()) {
            match self.host.try_send(event) {
                Ok(()) => {}
                Err(TrySendError::Full(
                    Event::NetworkProgress(_, _) | Event::Network(_, Some(_)),
                )) => {}
                Err(TrySendError::Full(event)) => {
                    self.front = Some(event);
                    self.blocked = true;
                    admission.hold();
                    return true;
                }
                Err(TrySendError::Disconnected(_)) => return false,
            }
        }
        if self.blocked {
            admission.resume();
        }
        self.blocked = false;
        self.stopped = false;
        true
    }
}
