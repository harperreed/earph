// ABOUTME: Owns local file and codec work on bounded current and successor decoder lanes.
// ABOUTME: Delivers ordered packets and retains their storage until the renderer releases it.
use super::*;
use std::sync::mpsc::TrySendError;

pub(super) use crate::local_decode_budget::STORAGE_BYTES;
use crate::local_decode_budget::{LaneBudget, PACKET_BYTES, PACKETS, STACK_BYTES};

pub(super) const LANE_WAIT: Duration = Duration::from_secs(1);
pub(super) const OCCUPIED: EngineError = EngineError::new(
    ErrorCode::SourceBusy,
    "local decoder lane is still occupied",
);
const CANCELLED: EngineError =
    EngineError::new(ErrorCode::OperationCancelled, "local source was cancelled");
const BUDGET: EngineError = EngineError::new(
    ErrorCode::ResourceBudgetExceeded,
    "local decoder handoff exceeds its budget",
);

#[derive(Debug)]
pub(super) struct Ready {
    pub format: PcmFormat,
    pub total_frames: u64,
    pub first: Option<Arc<PcmBlock>>,
    pub cover: Option<Arc<earph_core::queue::TrackCover>>,
    pub labels: Option<Arc<earph_core::queue::LocalTrackLabels>>,
}

pub(super) enum Poll {
    Pending,
    Block(Arc<PcmBlock>),
    End,
}

enum Reply {
    Ready(Ready),
    Sought(Result<(), EngineError>),
    Block(Arc<PcmBlock>),
    End,
    Failed(EngineError),
}

pub(super) enum Input {
    Entry(Arc<QueueEntry>),
    #[cfg(test)]
    Path(String),
}
impl From<Arc<QueueEntry>> for Input {
    fn from(entry: Arc<QueueEntry>) -> Self {
        Self::Entry(entry)
    }
}
#[cfg(test)]
impl From<String> for Input {
    fn from(path: String) -> Self {
        Self::Path(path)
    }
}
impl Input {
    fn path(&self) -> &Path {
        match self {
            Self::Entry(entry) => Path::new(&entry.path),
            #[cfg(test)]
            Self::Path(path) => Path::new(path),
        }
    }
}

// Wake even if the decoder exits while owning an admitted seek.
struct SeekWake(thread::Thread);

impl Drop for SeekWake {
    fn drop(&mut self) {
        self.0.unpark();
    }
}

struct Seek {
    frame: u64,
    epochs: Epochs,
    renderer: SeekWake,
    #[cfg(test)]
    gate: Option<Box<ReadGate>>,
}

struct Job {
    input: Input,
    epochs: Epochs,
    source_cancel: Arc<AtomicBool>,
    #[cfg(test)]
    gate: Option<ReadGate>,
}

#[derive(Default)]
struct TrackMetadata {
    cover: Option<Arc<earph_core::queue::TrackCover>>,
    labels: Option<Arc<earph_core::queue::LocalTrackLabels>>,
}

impl Job {
    fn live(&self, retired: &AtomicBool) -> bool {
        !retired.load(Ordering::Acquire) && !self.source_cancel.load(Ordering::Acquire)
    }

    fn decode(
        &self,
        held: &mut Vec<Arc<PcmBlock>>,
        metadata: &mut TrackMetadata,
        retired: &AtomicBool,
        output: &SyncSender<Reply>,
        seeks: &Receiver<Seek>,
    ) {
        if !self.live(retired) {
            return;
        }
        #[cfg(test)]
        if let Some(gate) = &self.gate {
            gate.enter();
        }
        let mut file = match LocalFile::open(self.input.path(), self.epochs) {
            Ok(file) => file,
            Err(err) => {
                let _ = output.try_send(Reply::Failed(err));
                return;
            }
        };
        let first = match packet(&mut file, held) {
            Ok(block) => block,
            Err(err) => {
                let _ = output.try_send(Reply::Failed(err));
                return;
            }
        };
        let labels = file.track_labels();
        metadata.labels =
            (labels.title.is_some() || labels.artist.is_some()).then(|| Arc::new(labels.clone()));
        metadata.cover = file.take_cover().map(Arc::new);
        let mut reply = Some(Reply::Ready(Ready {
            format: file.format(),
            total_frames: file.total_frames(),
            first,
            cover: metadata.cover.clone(),
            labels: metadata.labels.clone(),
        }));
        let mut finished = false;
        let mut seek_waiter = None;
        while self.live(retired) {
            if let Ok(seek) = seeks.try_recv() {
                #[cfg(test)]
                if let Some(gate) = seek.gate {
                    gate.enter();
                }
                seek_waiter = Some(seek.renderer);
                let result = file.seek(seek.frame, seek.epochs);
                finished = result.is_err();
                reply = Some(Reply::Sought(result));
            }
            if let Some(message) = reply.take() {
                match output.try_send(message) {
                    Ok(()) => drop(seek_waiter.take()),
                    Err(TrySendError::Full(message)) => reply = Some(message),
                    Err(TrySendError::Disconnected(_)) => break,
                }
            }
            held.retain(|block| Arc::strong_count(block) > 1);
            if reply.is_none() && !finished && held.len() < PACKETS {
                reply = Some(match packet(&mut file, held) {
                    Ok(Some(block)) => Reply::Block(block),
                    Ok(None) => {
                        finished = true;
                        Reply::End
                    }
                    Err(error) => {
                        finished = true;
                        Reply::Failed(error)
                    }
                });
            } else {
                // Taking a reply, seeking or dropping the reader wakes this lane.
                thread::park();
            }
        }
    }
}

fn packet(
    file: &mut LocalFile,
    held: &mut Vec<Arc<PcmBlock>>,
) -> Result<Option<Arc<PcmBlock>>, EngineError> {
    let Some(block) = file.next_block()? else {
        return Ok(None);
    };
    if block
        .header()
        .format
        .storage_bytes(block.capacity_frames() as u64)?
        > PACKET_BYTES
    {
        return Err(BUDGET);
    }
    let block = Arc::new(block);
    held.push(block.clone());
    Ok(Some(block))
}

enum Work {
    Decode(Job),
    Dsd(dsd_reader::Job, dsd_reader::Producer),
    Classify(String, SyncSender<Result<bool, EngineError>>),
}

struct Lane {
    jobs: SyncSender<Work>,
    thread: thread::Thread,
    busy: Arc<AtomicBool>,
    retired: Arc<AtomicBool>,
    replies: Arc<Mutex<Receiver<Reply>>>,
    seeks: SyncSender<Seek>,
}

impl Lane {
    fn new() -> Result<Self, EngineError> {
        let budget = LaneBudget::reserve()?;
        let (jobs, receive) = mpsc::sync_channel::<Work>(1);
        let busy = Arc::new(AtomicBool::new(false));
        let occupied = busy.clone();
        let (output, replies) = mpsc::sync_channel(PACKETS);
        let replies = Arc::new(Mutex::new(replies));
        let stale_replies = replies.clone();
        let (seeks, requests) = mpsc::sync_channel(1);
        let retired = Arc::new(AtomicBool::new(false));
        let reader_retired = retired.clone();
        let join = thread::Builder::new()
            .name("earph-pcm-decode".into())
            .stack_size(STACK_BYTES)
            .spawn(move || {
                // An uninterruptible filesystem read retains its own permit until this thread exits.
                let _budget = budget;
                let mut held = Vec::with_capacity(PACKETS);
                let mut dsd_payloads = None;
                for work in receive {
                    match work {
                        Work::Dsd(job, mailbox) => {
                            job.run(
                                dsd_payloads.get_or_insert_with(dsd_reader::Payloads::new),
                                &mailbox.0,
                            );
                        }
                        Work::Classify(path, result) => {
                            let _ = result.try_send(earph_media::is_dsd(Path::new(&path)));
                        }
                        Work::Decode(job) => {
                            // Keep discarded Ready metadata alive until the reader retires.
                            let mut metadata = TrackMetadata::default();
                            job.decode(
                                &mut held,
                                &mut metadata,
                                &reader_retired,
                                &output,
                                &requests,
                            );
                            // A failure can arrive while the owner still needs its terminal reply.
                            // The next job may use the mailbox only after this reader releases it.
                            while !reader_retired.load(Ordering::Acquire) {
                                thread::park();
                            }
                            stale_replies
                                .lock()
                                .expect("retired decoder mailbox")
                                .try_iter()
                                .for_each(drop);
                            requests.try_iter().for_each(drop);
                            while held.iter().any(|block| Arc::strong_count(block) > 1) {
                                thread::park_timeout(Duration::from_millis(1));
                            }
                            held.clear();
                        }
                    }
                    occupied.store(false, Ordering::Release);
                }
            })
            .map_err(|_| BUDGET)?;
        // Closing the sender terminates an idle lane. Never join a filesystem call on owner teardown.
        Ok(Self {
            jobs,
            thread: join.thread().clone(),
            busy,
            retired,
            replies,
            seeks,
        })
    }

    fn submit(&self, pending: &mut Option<Work>) -> Result<bool, EngineError> {
        if self
            .busy
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return Ok(false);
        }
        self.retired.store(false, Ordering::Release);
        let work = pending.take().expect("submitting a pending file job");
        if self.jobs.try_send(work).is_err() {
            // Only the receiving lane releases its busy flag, after removing this one job.
            self.busy.store(false, Ordering::Release);
            return Err(FAILED);
        }
        Ok(true)
    }
}

pub(super) struct Decoders([Lane; 2]);

impl Decoders {
    pub fn new() -> Result<Arc<Self>, EngineError> {
        Ok(Arc::new(Self([Lane::new()?, Lane::new()?])))
    }

    pub(super) fn try_dsd(
        &self,
        job: &mut Option<dsd_reader::Job>,
        mailbox: Arc<dsd_reader::Mailbox>,
    ) -> Result<Option<thread::Thread>, EngineError> {
        let mut work = job
            .take()
            .map(|job| Work::Dsd(job, dsd_reader::Producer(mailbox)));
        for lane in &self.0 {
            if lane.submit(&mut work)? {
                return Ok(Some(lane.thread.clone()));
            }
        }
        if let Some(Work::Dsd(pending, _)) = work {
            *job = Some(pending);
        }
        Ok(None)
    }

    pub fn available(&self, cancel: &AtomicBool) -> Result<usize, EngineError> {
        let deadline = Instant::now() + LANE_WAIT;
        loop {
            if cancel.load(Ordering::Acquire) {
                return Err(CANCELLED);
            }
            if let Some(index) = self
                .0
                .iter()
                .position(|lane| !lane.busy.load(Ordering::Acquire))
            {
                return Ok(index);
            }
            if Instant::now() >= deadline {
                return Err(OCCUPIED);
            }
            thread::sleep(Duration::from_millis(1));
        }
    }

    pub fn classify(&self, path: String, cancel: &AtomicBool) -> Result<bool, EngineError> {
        let lane = self.available(cancel)?;
        let (result, reply) = mpsc::sync_channel(1);
        if !self.0[lane].submit(&mut Some(Work::Classify(path, result)))? {
            return Err(OCCUPIED);
        }
        loop {
            match reply.recv_timeout(Duration::from_millis(1)) {
                Ok(outcome) => return outcome,
                Err(mpsc::RecvTimeoutError::Timeout) if cancel.load(Ordering::Acquire) => {
                    return Err(CANCELLED);
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => return Err(FAILED),
            }
        }
    }

    pub fn for_worker(slot: &mut Option<Arc<Self>>) -> Result<&Arc<Self>, EngineError> {
        match slot {
            Some(pool) => Ok(pool),
            slot @ None => Ok(slot.insert(Self::new()?)),
        }
    }
    pub fn open(
        self: &Arc<Self>,
        lane: usize,
        input: impl Into<Input>,
        epochs: Epochs,
        cancel: Arc<AtomicBool>,
    ) -> LocalReader {
        let job = Job {
            input: input.into(),
            epochs,
            source_cancel: cancel.clone(),
            #[cfg(test)]
            gate: None,
        };
        LocalReader {
            job: Some(Work::Decode(job)),
            lane_deadline: None,
            #[cfg(test)]
            seek_gate: None,
            admitted: false,
            cancel,
            ended: false,
            lane,
            pool: self.clone(),
        }
    }
}

pub(super) struct LocalReader {
    #[cfg(test)]
    seek_gate: Option<Box<ReadGate>>,
    job: Option<Work>,
    lane_deadline: Option<Instant>,
    admitted: bool,
    cancel: Arc<AtomicBool>,
    ended: bool,
    lane: usize,
    pool: Arc<Decoders>,
}

impl Drop for LocalReader {
    fn drop(&mut self) {
        if self.admitted {
            self.pool.0[self.lane]
                .retired
                .store(true, Ordering::Release);
            self.wake();
        }
    }
}

impl LocalReader {
    fn wake(&self) {
        self.pool.0[self.lane].thread.unpark();
    }
    pub fn successor(&self, entry: Arc<QueueEntry>, epochs: Epochs) -> Self {
        self.pool
            .open(1 - self.lane, entry, epochs, self.cancel.clone())
    }
    pub fn require_lane(&mut self) {
        if self.job.is_some() && self.lane_deadline.is_none() {
            self.lane_deadline = Some(Instant::now() + LANE_WAIT);
        }
    }
    fn check(&self) -> Result<(), EngineError> {
        if self.cancel.load(Ordering::Acquire) {
            Err(CANCELLED)
        } else {
            Ok(())
        }
    }
    fn receive(&self) -> Result<Option<Reply>, EngineError> {
        if !self.admitted {
            return Err(FAILED);
        }
        let reply = match self.pool.0[self.lane].replies.try_lock() {
            Ok(replies) => replies.try_recv(),
            // The decoder only locks this receiver after its old reader explicitly retires.
            Err(std::sync::TryLockError::WouldBlock) => return Ok(None),
            Err(std::sync::TryLockError::Poisoned(_)) => return Err(FAILED),
        };
        if !matches!(reply, Ok(Reply::Failed(_))) {
            self.check()?;
        }
        match reply {
            Ok(reply) => {
                self.wake();
                Ok(Some(reply))
            }
            Err(TryRecvError::Empty) => {
                self.wake();
                Ok(None)
            }
            Err(TryRecvError::Disconnected) => Err(FAILED),
        }
    }
    pub fn ready(&mut self) -> Result<Option<Ready>, EngineError> {
        if self.job.is_some() {
            self.check()?;
            if !self.pool.0[self.lane].submit(&mut self.job)? {
                if self
                    .lane_deadline
                    .is_some_and(|deadline| Instant::now() >= deadline)
                {
                    return Err(OCCUPIED);
                }
                return Ok(None);
            }
            self.admitted = true;
        }
        match self.receive()? {
            Some(Reply::Ready(info)) => Ok(Some(info)),
            Some(Reply::Failed(error)) => Err(error),
            None => Ok(None),
            _ => Err(FAILED),
        }
    }
    pub fn poll(&mut self) -> Result<Poll, EngineError> {
        if self.ended {
            return Ok(Poll::End);
        }
        match self.receive()? {
            Some(Reply::Block(block)) => Ok(Poll::Block(block)),
            Some(Reply::End) => {
                self.ended = true;
                Ok(Poll::End)
            }
            Some(Reply::Failed(error)) => Err(error),
            None => Ok(Poll::Pending),
            _ => Err(FAILED),
        }
    }
    pub fn begin_seek(&mut self, position: u64, epochs: Epochs) -> Result<(), EngineError> {
        self.check()?;
        if !self.admitted {
            return Err(FAILED);
        }
        self.pool.0[self.lane]
            .seeks
            .try_send(Seek {
                frame: position,
                epochs,
                renderer: SeekWake(thread::current()),
                #[cfg(test)]
                gate: self.seek_gate.take(),
            })
            .map_err(|_| FAILED)?;
        self.wake();
        Ok(())
    }
    pub fn poll_seek(&mut self) -> Result<bool, EngineError> {
        self.check()?;
        // Discard at most one mailbox of stale packets. Only the FIFO marker completes the seek.
        for _ in 0..=PACKETS {
            match self.receive()? {
                Some(Reply::Sought(result)) => {
                    result?;
                    self.ended = false;
                    return Ok(true);
                }
                Some(_) => {}
                None => return Ok(false),
            }
        }
        Ok(false)
    }
}

#[cfg(test)]
pub(super) type HeldRead = (Receiver<()>, SyncSender<()>, Receiver<()>);
#[cfg(test)]
pub(super) struct ReadGate {
    entered: SyncSender<()>,
    release: Receiver<()>,
    exited: SyncSender<()>,
}
#[cfg(test)]
impl ReadGate {
    pub(super) fn pair() -> (Self, HeldRead) {
        let (entered, arrived) = mpsc::sync_channel(1);
        let (release, wait) = mpsc::sync_channel(1);
        let (exited, gone) = mpsc::sync_channel(1);
        (
            Self {
                entered,
                release: wait,
                exited,
            },
            (arrived, release, gone),
        )
    }
    pub(super) fn enter(&self) {
        let _ = self.entered.send(());
        let _ = self.release.recv();
    }
}
#[cfg(test)]
impl Drop for ReadGate {
    fn drop(&mut self) {
        let _ = self.exited.send(());
    }
}
#[cfg(test)]
impl LocalReader {
    #[cfg(target_os = "linux")]
    pub(super) fn hold_next_seek(&mut self) -> HeldRead {
        let (gate, control) = ReadGate::pair();
        self.seek_gate = Some(Box::new(gate));
        control
    }

    pub fn hold_open(&mut self) -> HeldRead {
        let (gate, endpoints) = ReadGate::pair();
        let Some(Work::Decode(job)) = &mut self.job else {
            panic!("expected a pending local decoder")
        };
        job.gate = Some(gate);
        endpoints
    }
}
