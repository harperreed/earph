// ABOUTME: Reads one admitted DSD file on the owner's bounded local decoder lanes.
// ABOUTME: Publishes source metadata and ordered packets without blocking the rendering owner.
use super::*;
use earph_core::dop::DsdSourceFormat;
use earph_media::dsd::{DecodedDsdFrame, DsdFile};

// Every issued frame carries one of the lane's three payload credits, even past EOF.
pub(super) struct Frame {
    data: DecodedDsdFrame,
    returns: SyncSender<Vec<u8>>,
    decoder: thread::Thread,
}

impl std::ops::Deref for Frame {
    type Target = DecodedDsdFrame;
    fn deref(&self) -> &Self::Target {
        &self.data
    }
}
impl Drop for Frame {
    fn drop(&mut self) {
        let payload = std::mem::take(&mut self.data.block.payload);
        // This frame owns one reserved return slot. Only its decoder reclaims the payload.
        let sent = self.returns.try_send(payload);
        debug_assert!(sent.is_ok(), "a borrowed DSD payload lost its return slot");
        self.decoder.unpark();
    }
}

pub(super) struct Payloads {
    send: SyncSender<Vec<u8>>,
    returned: Receiver<Vec<u8>>,
    outstanding: usize,
}

impl Payloads {
    pub(super) fn new() -> Self {
        let (send, returned) = mpsc::sync_channel(crate::local_decode_budget::PACKETS);
        Self {
            send,
            returned,
            outstanding: 0,
        }
    }
    fn read(
        &mut self,
        job: &Job,
        mailbox: &Mailbox,
        file: &mut DsdFile,
    ) -> Result<Option<Frame>, EngineError> {
        while self.outstanding == crate::local_decode_budget::PACKETS {
            job.check_live(mailbox)?;
            if !self.reclaim() {
                thread::park();
            }
        }
        job.check_live(mailbox)?;
        Ok(file.next_block(job.limit)?.map(|data| {
            self.outstanding += 1;
            Frame {
                data,
                returns: self.send.clone(),
                decoder: thread::current(),
            }
        }))
    }
    fn reclaim(&mut self) -> bool {
        if let Ok(payload) = self.returned.try_recv() {
            drop(payload);
            self.outstanding -= 1;
            true
        } else {
            false
        }
    }
}

pub(super) enum Packet {
    Pending,
    Frame(Frame),
    End,
}

enum Reply {
    Ready(DsdSourceFormat, u64, Option<Frame>),
    Frame(Frame),
    End,
    Failed(EngineError),
}

// Two live readers and two decoder jobs can independently retain different mailboxes.
const MAILBOXES: usize = 4;
pub(super) const MAILBOX_BYTES: usize = MAILBOXES * (size_of::<Mailbox>() + 2 * size_of::<usize>());

pub(super) struct Mailboxes([Arc<Mailbox>; MAILBOXES]);

impl Mailboxes {
    pub(super) fn new() -> Self {
        Self(std::array::from_fn(|_| {
            let replies = Mutex::new([None, None]);
            drop(replies.try_lock().expect("new DSD mailbox is idle"));
            Arc::new(Mailbox {
                retired: AtomicBool::new(false),
                disconnected: AtomicBool::new(false),
                replies,
            })
        }))
    }
    fn available(&mut self) -> Option<Arc<Mailbox>> {
        self.0.iter_mut().find_map(|slot| {
            let idle = Arc::get_mut(slot)?;
            // A completed decoder has reclaimed every issued payload. An abandoned
            // header, End or error can still be present after its reader has left.
            *idle.replies.get_mut().expect("idle DSD mailbox") = [None, None];
            *idle.retired.get_mut() = false;
            *idle.disconnected.get_mut() = false;
            Some(slot.clone())
        })
    }
}

// The submitted work owns this guard, including when a decoder unwinds.
pub(super) struct Producer(pub(super) Arc<Mailbox>);

impl Drop for Producer {
    fn drop(&mut self) {
        self.0.disconnected.store(true, Ordering::Release);
    }
}

pub(super) struct Mailbox {
    disconnected: AtomicBool,
    retired: AtomicBool,
    replies: Mutex<[Option<Reply>; 2]>,
}

impl Mailbox {
    // Only the decoder parks on a full mailbox. A read or retirement wakes it.
    fn send(&self, message: Reply) -> bool {
        loop {
            let mut replies = self.replies.lock().expect("DSD decoder mailbox");
            if self.retired.load(Ordering::Acquire) {
                return false;
            }
            if let Some(free) = replies.iter_mut().find(|entry| entry.is_none()) {
                *free = Some(message);
                return true;
            }
            drop(replies);
            thread::park();
        }
    }
    fn receive(&self) -> Result<Option<Reply>, EngineError> {
        let mut replies = match self.replies.try_lock() {
            Ok(replies) => replies,
            Err(std::sync::TryLockError::WouldBlock) => return Ok(None),
            Err(std::sync::TryLockError::Poisoned(_)) => return Err(FAILED),
        };
        let first = replies[0].take();
        replies[0] = replies[1].take();
        if first.is_none() && self.disconnected.load(Ordering::Acquire) {
            return Err(FAILED);
        }
        Ok(first)
    }
}

pub(super) struct Job {
    entry: Arc<QueueEntry>,
    epochs: Epochs,
    position: Option<u64>,
    limit: usize,
    cancel: Arc<AtomicBool>,
    #[cfg(test)]
    gate: Option<local_decode::ReadGate>,
}

impl Job {
    pub(super) fn run(self, payloads: &mut Payloads, mailbox: &Mailbox) {
        if let Err(error) = self.decode(payloads, mailbox) {
            mailbox.send(Reply::Failed(error));
        }
        while payloads.outstanding != 0 {
            if mailbox.retired.load(Ordering::Acquire) {
                // The reader never waits for this cleanup. Each unread frame returns its credit here.
                *mailbox.replies.lock().expect("retired DSD mailbox") = [None, None];
            }
            if !payloads.reclaim() {
                thread::park();
            }
        }
    }

    fn check_live(&self, mailbox: &Mailbox) -> Result<(), EngineError> {
        if mailbox.retired.load(Ordering::Acquire) || self.cancel.load(Ordering::Acquire) {
            Err(dsd::CANCELLED)
        } else {
            Ok(())
        }
    }

    fn decode(&self, payloads: &mut Payloads, mailbox: &Mailbox) -> Result<(), EngineError> {
        #[cfg(test)]
        if let Some(gate) = &self.gate {
            gate.enter();
        }
        self.check_live(mailbox)?;
        let path = Path::new(&self.entry.path);
        if !earph_media::is_dsd(path)? {
            return Err(dsd::INCOMPATIBLE);
        }
        let mut file = DsdFile::open(path, self.epochs, MemoryBudget::default())?;
        let format =
            DsdSourceFormat::new(file.bit_rate_hz(), earph_core::audio::ChannelLayout::Stereo)?;
        let first = if let Some(position) = self.position {
            file.seek(position, self.epochs)?;
            payloads.read(self, mailbox, &mut file)?
        } else {
            // Initial queue admission inspects headers without decoding unrelated payloads.
            None
        };
        let ended = first.is_none();
        if !mailbox.send(Reply::Ready(format, file.total_samples(), first)) || ended {
            return Ok(());
        }
        while !self.cancel.load(Ordering::Acquire) {
            let Some(frame) = payloads.read(self, mailbox, &mut file)? else {
                mailbox.send(Reply::End);
                break;
            };
            if !mailbox.send(Reply::Frame(frame)) {
                break;
            }
        }
        Ok(())
    }
}

pub(super) struct Reader {
    mailbox: Option<Arc<Mailbox>>,
    decoder: thread::Thread,
    first: Option<Frame>,
    ended: bool,
}

pub(super) struct Opening {
    pub(super) entry: Arc<QueueEntry>,
    job: Option<Job>,
    reader: Option<Reader>,
    deadline: Option<Instant>,
}

impl Opening {
    pub(super) fn new(
        entry: Arc<QueueEntry>,
        epochs: Epochs,
        cancel: Arc<AtomicBool>,
        limit: usize,
        position: Option<u64>,
    ) -> Self {
        Self {
            job: Some(Job {
                entry: entry.clone(),
                epochs,
                position,
                limit,
                cancel,
                #[cfg(test)]
                gate: None,
            }),
            reader: None,
            entry,
            deadline: None,
        }
    }

    #[cfg(all(test, target_os = "linux"))]
    pub(super) fn hold_open(&mut self) -> local_decode::HeldRead {
        let (gate, endpoints) = local_decode::ReadGate::pair();
        self.job.as_mut().expect("pending DSD reader").gate = Some(gate);
        endpoints
    }
    pub(super) fn poll(
        &mut self,
        pool: &local_decode::Decoders,
        mailboxes: &mut Mailboxes,
        cancel: &AtomicBool,
    ) -> Result<Option<(Reader, DsdSourceFormat, u64)>, EngineError> {
        if cancel.load(Ordering::Acquire) {
            return Err(dsd::CANCELLED);
        }
        if self.job.is_some()
            && let Some(slot) = mailboxes.available()
            && let Some(decoder) = pool.try_dsd(&mut self.job, slot.clone())?
        {
            self.reader = Some(Reader::new(slot, decoder));
        }
        if self.job.is_some() {
            let deadline = self
                .deadline
                .get_or_insert_with(|| Instant::now() + local_decode::LANE_WAIT);
            return if Instant::now() >= *deadline {
                Err(local_decode::OCCUPIED)
            } else {
                Ok(None)
            };
        }
        let reader = self.reader.as_ref().ok_or(FAILED)?;
        match reader.receive()? {
            None => Ok(None),
            Some(Reply::Ready(format, total, first)) => {
                let mut reader = self.reader.take().ok_or(FAILED)?;
                reader.ended = first.is_none();
                reader.first = first;
                Ok(Some((reader, format, total)))
            }
            Some(Reply::Failed(error)) => Err(error),
            _ => Err(FAILED),
        }
    }
}

impl Reader {
    fn new(mailbox: Arc<Mailbox>, decoder: thread::Thread) -> Self {
        Self {
            mailbox: Some(mailbox),
            decoder,
            first: None,
            ended: false,
        }
    }
    fn receive(&self) -> Result<Option<Reply>, EngineError> {
        let reply = self.mailbox.as_ref().ok_or(FAILED)?.receive()?;
        if reply.is_some() {
            self.decoder.unpark();
        }
        Ok(reply)
    }
    pub(super) fn next(&mut self) -> Result<Packet, EngineError> {
        if let Some(frame) = self.first.take() {
            return Ok(Packet::Frame(frame));
        }
        if self.ended {
            return Ok(Packet::End);
        }
        match self.receive()? {
            None => Ok(Packet::Pending),
            Some(Reply::Frame(frame)) => Ok(Packet::Frame(frame)),
            Some(Reply::End) => {
                self.ended = true;
                Ok(Packet::End)
            }
            Some(Reply::Failed(error)) => Err(error),
            _ => Err(FAILED),
        }
    }
    pub(super) fn cancel(&mut self) {
        if let Some(mailbox) = self.mailbox.take() {
            mailbox.retired.store(true, Ordering::Release);
            self.decoder.unpark();
        }
        self.first = None;
        self.ended = true;
    }
}

impl Drop for Reader {
    fn drop(&mut self) {
        self.cancel();
    }
}

#[cfg(test)]
mod mailbox_tests {
    use super::*;

    #[test]
    fn a_lost_producer_reports_failure_after_queued_replies() {
        for queued in [false, true] {
            let mut slots = Mailboxes::new();
            let mailbox = slots.available().unwrap();
            let producer = Producer(mailbox.clone());
            if queued {
                assert!(producer.0.send(Reply::End));
            }
            drop(producer);
            if queued {
                assert!(matches!(mailbox.receive(), Ok(Some(Reply::End))));
            }
            assert!(matches!(mailbox.receive(), Err(FAILED)));
        }
    }

    #[test]
    fn retiring_a_full_mailbox_wakes_its_decoder_and_preserves_a_new_reader() {
        let wait = Duration::from_secs(2);
        let mut slots = Mailboxes::new();
        let mailbox = slots.available().unwrap();
        let original = Arc::as_ptr(&mailbox);
        let producer = mailbox.clone();
        let (finished, done) = mpsc::sync_channel(1);
        let (filled, ready) = mpsc::sync_channel(1);
        let decoder = thread::spawn(move || {
            assert!(producer.send(Reply::End));
            assert!(producer.send(Reply::End));
            filled.send(()).unwrap();
            finished.send(producer.send(Reply::End)).unwrap();
        });
        let mut reader = Reader::new(mailbox, decoder.thread().clone());
        ready.recv_timeout(wait).unwrap();
        let held = slots.0[0].replies.lock().unwrap();
        assert!(matches!(reader.next().unwrap(), Packet::Pending));
        drop(held);
        reader.cancel();
        assert!(!done.recv_timeout(wait).unwrap());
        decoder.join().unwrap();
        let new = slots.available().unwrap();
        assert_eq!(Arc::as_ptr(&new), original);
        reader.cancel();
        assert!(new.send(Reply::Failed(FAILED)));
        assert!(matches!(
            new.receive().unwrap(),
            Some(Reply::Failed(FAILED))
        ));
        assert!(new.receive().unwrap().is_none());
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use crate::worker::dsd_tests::{containers, fixture, isolate, thread_reads};

    #[derive(Clone, Copy)]
    enum Retirement {
        End,
        Reader,
        Source,
    }

    fn receive(reader: &Reader, wait: Duration) -> Option<Reply> {
        let deadline = Instant::now() + wait;
        loop {
            if let Some(reply) = reader.receive().unwrap() {
                return Some(reply);
            }
            if Instant::now() >= deadline {
                return None;
            }
            thread::yield_now();
        }
    }

    #[test]
    fn a_cancelled_decoder_reclaims_unread_frames_before_its_mailbox_serves_another_source() {
        let name = "worker::dsd_reader::tests::a_cancelled_decoder_reclaims_unread_frames_before_its_mailbox_serves_another_source";
        let Some(directory) = isolate(name) else {
            return;
        };
        let paths = [directory.join("a.dff"), directory.join("b.dff")];
        for (path, sample) in paths.iter().zip([0x69, 0x96]) {
            std::fs::write(path, containers::dff(&[sample; 256], 2_822_400)).unwrap();
        }
        let (settings, entries, _) = fixture(&paths, "capture");
        let cancel = Arc::new(AtomicBool::new(false));
        let make = |n: usize| {
            Opening::new(
                Arc::new(entries[n].clone()),
                settings.snapshot.epochs,
                cancel.clone(),
                2,
                Some(0),
            )
        };
        let pool = local_decode::Decoders::new().unwrap();
        let mut slots = Mailboxes::new();
        let mut a = make(0);
        let old = slots.available().unwrap();
        let address = Arc::as_ptr(&old);
        let decoder = pool.try_dsd(&mut a.job, old.clone()).unwrap().unwrap();
        let mut reader = Reader::new(old, decoder);
        let deadline = Instant::now() + Duration::from_secs(2);
        while !slots.0[0]
            .replies
            .lock()
            .unwrap()
            .iter()
            .all(Option::is_some)
        {
            assert!(
                Instant::now() < deadline,
                "first decoder did not fill the mailbox"
            );
            thread::yield_now();
        }
        reader.cancel();
        while Arc::strong_count(&slots.0[0]) != 1 {
            assert!(
                Instant::now() < deadline,
                "retired decoder still owns the full mailbox"
            );
            thread::yield_now();
        }
        let mut b = make(1);
        let mut replacement = loop {
            if let Some((reader, _, _)) = b.poll(&pool, &mut slots, &cancel).unwrap() {
                break reader;
            }
            assert!(
                Instant::now() < deadline,
                "replacement decoder did not become ready"
            );
            thread::yield_now();
        };
        assert_eq!(Arc::as_ptr(replacement.mailbox.as_ref().unwrap()), address);
        reader.cancel();
        let Packet::Frame(first) = replacement.next().unwrap() else {
            panic!("missing first B payload")
        };
        assert_eq!(first.block.payload, [0x96; 4]);
    }

    fn hold_packet(name: &str, retire: Retirement) {
        let bytes = if matches!(retire, Retirement::End) {
            4
        } else {
            256
        };
        let Some(directory) = isolate(name) else {
            return;
        };
        let wait = Duration::from_secs(2);
        let hold = Duration::from_millis(40);
        let path = directory.join(format!("source-{bytes}.dff"));
        std::fs::write(&path, containers::dff(&vec![0x69; bytes], 2_822_400)).unwrap();
        let (settings, entries, _) = fixture(&[path], "capture");
        let cancelled = Arc::new(AtomicBool::new(false));
        let mut opening = Opening::new(
            Arc::new(entries[0].clone()),
            settings.snapshot.epochs,
            cancelled.clone(),
            2,
            Some(0),
        );
        let job = opening.job.take().unwrap();
        let mut slots = Mailboxes::new();
        let mailbox = slots.available().unwrap();
        let producer = mailbox.clone();
        let (counter_send, counter_receive) = mpsc::sync_channel(1);
        let (finished, done) = mpsc::sync_channel(1);
        let (release, stay_alive) = mpsc::sync_channel::<()>(1);
        let thread = thread::spawn(move || {
            counter_send
                .send(std::fs::File::open("/proc/thread-self/io").unwrap())
                .unwrap();
            job.run(&mut Payloads::new(), &producer);
            finished.send(()).unwrap();
            let _ = stay_alive.recv_timeout(wait);
        });
        let counter = counter_receive.recv_timeout(wait).unwrap();
        let mut reader = Reader::new(mailbox, thread.thread().clone());
        let Reply::Ready(_, _, Some(first)) = receive(&reader, wait).unwrap() else {
            panic!("expected a decoded first frame");
        };
        let mut reads_at_cancel = None;
        if matches!(retire, Retirement::End) {
            assert!(matches!(receive(&reader, wait), Some(Reply::End)));
        } else {
            let Reply::Frame(second) = receive(&reader, wait).unwrap() else {
                panic!("expected the second frame");
            };
            let Reply::Frame(third) = receive(&reader, wait).unwrap() else {
                panic!("expected the third frame");
            };
            assert!(
                receive(&reader, hold).is_none(),
                "the decoder issued a fourth outstanding payload"
            );
            reads_at_cancel = Some(thread_reads(&counter));
            match retire {
                Retirement::Reader => reader.cancel(),
                Retirement::Source => cancelled.store(true, Ordering::Release),
                Retirement::End => unreachable!(),
            }
            drop((second, third));
        }
        assert!(
            matches!(
                done.recv_timeout(hold),
                Err(mpsc::RecvTimeoutError::Timeout)
            ),
            "the lane retired while the renderer still held a decoded payload"
        );
        assert_eq!(first.block.payload, [0x69; 4]);
        drop(first);
        done.recv_timeout(wait).unwrap();
        if let Some(before) = reads_at_cancel {
            let after = thread_reads(&counter);
            println!("DSD_DECODER_READS at_cancel={before} after_retirement={after}");
            assert_eq!(
                after, before,
                "started another source read after cancellation"
            );
        }
        release.send(()).unwrap();
        thread.join().unwrap();
    }

    #[test]
    fn eof_keeps_the_decoder_charged_until_the_final_payload_returns() {
        hold_packet(
            "worker::dsd_reader::tests::eof_keeps_the_decoder_charged_until_the_final_payload_returns",
            Retirement::End,
        );
    }

    #[test]
    fn cancelling_a_full_decoder_keeps_issued_payloads_within_three_slots() {
        hold_packet(
            "worker::dsd_reader::tests::cancelling_a_full_decoder_keeps_issued_payloads_within_three_slots",
            Retirement::Reader,
        );
    }
    #[test]
    fn source_cancellation_during_a_credit_wait_prevents_another_file_read() {
        hold_packet(
            "worker::dsd_reader::tests::source_cancellation_during_a_credit_wait_prevents_another_file_read",
            Retirement::Source,
        );
    }
}
