// ABOUTME: Reads one admitted DSD file on the owner's bounded local decoder lanes.
// ABOUTME: Publishes source metadata and ordered packets without blocking the rendering owner.
use super::*;
use earph_core::dop::DsdSourceFormat;
use earph_media::dsd::{DecodedDsdFrame, DsdFile};

pub(super) enum Packet {
    Pending,
    Frame(DecodedDsdFrame),
    End,
}

enum Reply {
    Ready(DsdSourceFormat, u64, Option<DecodedDsdFrame>),
    Frame(DecodedDsdFrame),
    End,
    Failed(EngineError),
}

pub(super) struct Job {
    entry: QueueEntry,
    epochs: Epochs,
    position: Option<u64>,
    limit: usize,
    cancel: Arc<AtomicBool>,
    replies: SyncSender<Reply>,
    #[cfg(test)]
    gate: Option<local_decode::ReadGate>,
}

impl Job {
    pub(super) fn run(self) {
        if let Err(error) = self.decode() {
            let _ = self.replies.send(Reply::Failed(error));
        }
    }

    fn decode(&self) -> Result<(), EngineError> {
        #[cfg(test)]
        if let Some(gate) = &self.gate {
            gate.enter();
        }
        if self.cancel.load(Ordering::Acquire) {
            return Err(dsd::CANCELLED);
        }
        let path = Path::new(&self.entry.path);
        if !earph_media::is_dsd(path)? {
            return Err(dsd::INCOMPATIBLE);
        }
        let mut file = DsdFile::open(path, self.epochs, MemoryBudget::default())?;
        let format =
            DsdSourceFormat::new(file.bit_rate_hz(), earph_core::audio::ChannelLayout::Stereo)?;
        let first = if let Some(position) = self.position {
            file.seek(position, self.epochs)?;
            file.next_block(self.limit)?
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
            let Some(frame) = file.next_block(self.limit)? else {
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
    replies: Option<Receiver<Reply>>,
    first: Option<DecodedDsdFrame>,
    ended: bool,
}

pub(super) struct Opening {
    pub(super) entry: QueueEntry,
    job: Option<Box<Job>>,
    reader: Option<Reader>,
    deadline: Option<Instant>,
}

impl Opening {
    pub(super) fn new(
        entry: QueueEntry,
        epochs: Epochs,
        cancel: Arc<AtomicBool>,
        limit: usize,
        position: Option<u64>,
    ) -> Self {
        // Two queued source blocks plus one decoder-side in-flight block fit one local lane.
        let (send, receive) = mpsc::sync_channel(2);
        Self {
            job: Some(Box::new(Job {
                entry: entry.clone(),
                epochs,
                position,
                limit,
                cancel,
                replies: send,
                #[cfg(test)]
                gate: None,
            })),
            reader: Some(Reader {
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
        self.replies.take();
        self.first = None;
        self.ended = true;
    }
}
