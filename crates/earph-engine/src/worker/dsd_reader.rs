// ABOUTME: Reads one admitted DSD file on the owner's bounded local decoder lanes.
// ABOUTME: Publishes source metadata and ordered packets without blocking the rendering owner.
use super::*;
use earph_core::dop::DsdSourceFormat;
use earph_media::dsd::{DecodedDsdFrame, DsdFile};

// Every issued frame carries one of the lane's three payload credits, even past EOF.
pub(super) struct Frame {
    data: DecodedDsdFrame,
    returns: SyncSender<Vec<u8>>,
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
    fn read(&mut self, job: &Job, file: &mut DsdFile) -> Result<Option<Frame>, EngineError> {
        if self.outstanding == crate::local_decode_budget::PACKETS {
            self.reclaim();
        }
        // A returned credit can wake a decoder whose reader or whole source has retired.
        job.check_live()?;
        Ok(file.next_block(job.limit)?.map(|data| {
            self.outstanding += 1;
            Frame {
                data,
                returns: self.send.clone(),
            }
        }))
    }
    fn reclaim(&mut self) {
        let payload = self
            .returned
            .recv()
            .expect("the decoder owns the return sender");
        drop(payload);
        self.outstanding -= 1;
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

pub(super) struct Job {
    entry: Arc<QueueEntry>,
    epochs: Epochs,
    position: Option<u64>,
    limit: usize,
    cancel: Arc<AtomicBool>,
    retired: Arc<AtomicBool>,
    replies: SyncSender<Reply>,
    #[cfg(test)]
    gate: Option<local_decode::ReadGate>,
}

impl Job {
    pub(super) fn run(self, payloads: &mut Payloads) {
        if let Err(error) = self.decode(payloads) {
            let _ = self.replies.send(Reply::Failed(error));
        }
        drop(self.replies);
        while payloads.outstanding != 0 {
            payloads.reclaim();
        }
    }

    fn check_live(&self) -> Result<(), EngineError> {
        if self.retired.load(Ordering::Acquire) || self.cancel.load(Ordering::Acquire) {
            Err(dsd::CANCELLED)
        } else {
            Ok(())
        }
    }

    fn decode(&self, payloads: &mut Payloads) -> Result<(), EngineError> {
        #[cfg(test)]
        if let Some(gate) = &self.gate {
            gate.enter();
        }
        self.check_live()?;
        let path = Path::new(&self.entry.path);
        if !earph_media::is_dsd(path)? {
            return Err(dsd::INCOMPATIBLE);
        }
        let mut file = DsdFile::open(path, self.epochs, MemoryBudget::default())?;
        let format =
            DsdSourceFormat::new(file.bit_rate_hz(), earph_core::audio::ChannelLayout::Stereo)?;
        let first = if let Some(position) = self.position {
            file.seek(position, self.epochs)?;
            payloads.read(self, &mut file)?
        } else {
            // Initial queue admission inspects headers without decoding unrelated payloads.
            None
        };
        let ended = first.is_none();
        if self
            .replies
            .send(Reply::Ready(format, file.total_samples(), first))
            .is_err()
            || ended
        {
            return Ok(());
        }
        while !self.cancel.load(Ordering::Acquire) {
            let Some(frame) = payloads.read(self, &mut file)? else {
                let _ = self.replies.send(Reply::End);
                break;
            };
            if self.replies.send(Reply::Frame(frame)).is_err() {
                break;
            }
        }
        Ok(())
    }
}

pub(super) struct Reader {
    retired: Arc<AtomicBool>,
    replies: Option<Receiver<Reply>>,
    first: Option<Frame>,
    ended: bool,
}

pub(super) struct Opening {
    pub(super) entry: Arc<QueueEntry>,
    job: Option<Box<Job>>,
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
        // Two queued source blocks plus one decoder-side in-flight block fit one local lane.
        let (send, receive) = mpsc::sync_channel(2);
        let retired = Arc::new(AtomicBool::new(false));
        Self {
            job: Some(Box::new(Job {
                entry: entry.clone(),
                epochs,
                position,
                limit,
                cancel,
                retired: retired.clone(),
                replies: send,
                #[cfg(test)]
                gate: None,
            })),
            reader: Some(Reader {
                retired,
                replies: Some(receive),
                first: None,
                ended: false,
            }),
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
        cancel: &AtomicBool,
    ) -> Result<Option<(Reader, DsdSourceFormat, u64)>, EngineError> {
        if cancel.load(Ordering::Acquire) {
            return Err(dsd::CANCELLED);
        }
        if self.job.is_some() && !pool.try_dsd(&mut self.job)? {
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
    fn receive(&self) -> Result<Option<Reply>, EngineError> {
        match self.replies.as_ref().ok_or(FAILED)?.try_recv() {
            Ok(reply) => Ok(Some(reply)),
            Err(TryRecvError::Empty) => Ok(None),
            Err(TryRecvError::Disconnected) => Err(FAILED),
        }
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
        self.retired.store(true, Ordering::Release);
        self.replies.take();
        self.first = None;
        self.ended = true;
    }
}

impl Drop for Reader {
    fn drop(&mut self) {
        self.cancel();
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
        let mut reader = opening.reader.take().unwrap();
        let (counter_send, counter_receive) = mpsc::sync_channel(1);
        let (finished, done) = mpsc::sync_channel(1);
        let (release, stay_alive) = mpsc::sync_channel::<()>(1);
        let thread = thread::spawn(move || {
            counter_send
                .send(std::fs::File::open("/proc/thread-self/io").unwrap())
                .unwrap();
            job.run(&mut Payloads::new());
            finished.send(()).unwrap();
            let _ = stay_alive.recv_timeout(wait);
        });
        let counter = counter_receive.recv_timeout(wait).unwrap();
        let replies = reader.replies.as_ref().unwrap();
        let Reply::Ready(_, _, Some(first)) = replies.recv_timeout(wait).unwrap() else {
            panic!("expected a decoded first frame");
        };
        let mut reads_at_cancel = None;
        if matches!(retire, Retirement::End) {
            assert!(matches!(replies.recv_timeout(wait), Ok(Reply::End)));
        } else {
            let Reply::Frame(second) = replies.recv_timeout(wait).unwrap() else {
                panic!("expected the second frame");
            };
            let Reply::Frame(third) = replies.recv_timeout(wait).unwrap() else {
                panic!("expected the third frame");
            };
            assert!(
                matches!(
                    replies.recv_timeout(hold),
                    Err(mpsc::RecvTimeoutError::Timeout)
                ),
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
