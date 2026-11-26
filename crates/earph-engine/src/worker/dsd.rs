// ABOUTME: Owns one admitted DSD reader, packer, pending carrier block, and native output.
// ABOUTME: Tracks accepted source bits and closes each native instance without PCM gain or drain.
use super::dsd_reader::{Opening, Packet, Reader};
use super::*;
use earph_core::dop::*;

const SHARED_ENTRY_BYTES: usize = size_of::<QueueEntry>() + 2 * size_of::<usize>();
const INVALID: EngineError =
    EngineError::new(ErrorCode::AssetInvalid, "invalid DSD source frontier");
pub(super) const INCOMPATIBLE: EngineError = EngineError::new(
    ErrorCode::FormatUnsupported,
    "DSD queue requires one supported source format",
);
pub(super) const CANCELLED: EngineError =
    EngineError::new(ErrorCode::OperationCancelled, "DSD source cancelled");
const UNQUALIFIED: EngineError = EngineError::new(
    ErrorCode::SafetyPolicyBlocked,
    "DSD endpoint qualification is unavailable",
);

/// No production constructor exists until concrete endpoint qualification is implemented.
pub(super) enum SubmissionAuthority {
    #[cfg(all(test, target_os = "linux"))]
    SoftwareCapture,
}
fn public_submission_authority(_: &SessionSnapshot) -> Result<SubmissionAuthority, EngineError> {
    Err(UNQUALIFIED)
}
struct Track {
    entry: Arc<QueueEntry>,
    file: Reader,
    format: DsdSourceFormat,
    total: u64,
    decoded: u64,
    sequence: u64,
}
impl Track {
    fn poll(
        opening: &mut Opening,
        source: &mut SourceFiles,
        epochs: Epochs,
        position: u64,
        events: &SyncSender<Event>,
    ) -> Result<Option<Self>, EngineError> {
        match opening.poll(&source.pool, &mut source.mailboxes, &source.cancel) {
            Ok(Some((file, format, total))) => {
                item(
                    events,
                    epochs,
                    &opening.entry.id,
                    PreparationStatus::DsdReady {
                        format,
                        total_source_bits: total,
                    },
                )?;
                Ok(Some(Self {
                    entry: opening.entry.clone(),
                    file,
                    format,
                    total,
                    decoded: position,
                    sequence: 0,
                }))
            }
            Ok(None) => Ok(None),
            Err(error) => {
                item(
                    events,
                    epochs,
                    &opening.entry.id,
                    PreparationStatus::Failed { code: error.code },
                )?;
                Err(error)
            }
        }
    }
}
struct SourceFiles {
    pool: Arc<local_decode::Decoders>,
    mailboxes: dsd_reader::Mailboxes,
    cancel: Arc<AtomicBool>,
    limit: usize,
}
impl SourceFiles {
    fn opening(&self, entry: Arc<QueueEntry>, epochs: Epochs, position: Option<u64>) -> Opening {
        Opening::new(entry, epochs, self.cancel.clone(), self.limit, position)
    }
    fn open(
        &mut self,
        entry: Arc<QueueEntry>,
        epochs: Epochs,
        position: Option<u64>,
        events: &SyncSender<Event>,
    ) -> Result<Track, EngineError> {
        let mut opening = self.opening(entry, epochs, position);
        loop {
            if let Some(track) =
                Track::poll(&mut opening, self, epochs, position.unwrap_or(0), events)?
            {
                return Ok(track);
            }
            thread::sleep(Duration::from_millis(1));
        }
    }
}
struct Pending {
    block: DopBlock,
    offset: usize,
}
impl Pending {
    fn accept(&mut self, frames: usize) -> Result<bool, EngineError> {
        let end = self.offset.checked_add(frames).ok_or(INVALID)?;
        if frames == 0 || end > self.block.frame_count() as usize {
            return Err(INVALID);
        }
        self.offset = end;
        Ok(end == self.block.frame_count() as usize)
    }
}

enum QueueAccess {
    Prepare,
    Render,
}

pub(super) struct EntrySpan {
    entry: Arc<QueueEntry>,
    total: u64,
    start_frame: u64,
    source_start: u64,
    end_frame: u64,
}
struct SourceCursor {
    entry: Arc<QueueEntry>,
    total: u64,
    position: u64,
}
pub(super) struct CloseOutcome {
    pub(super) result: Result<(), EngineError>,
    pub(super) native_stop_failed: bool,
}
pub(super) struct DsdPlayback {
    // Native output and all source resources retire before the reservation's final field.
    output: Option<output::DsdOutput>,
    current: Track,
    next: Option<Track>,
    files: SourceFiles,
    opening: Option<Opening>,
    packer: Option<DopPacker>,
    pending: Option<Pending>,
    pub(super) settings: Settings,
    pub(super) cancel: Arc<AtomicBool>,
    format: DsdSourceFormat,
    source_epochs: Epochs,
    output_epochs: Epochs,
    backend: Option<BackendObservation>,
    accepted: SourceCursor,
    spans: Vec<EntrySpan>,
    last_boundary: Option<DsdOutputBoundary>,
    finished: bool,
    started: bool,
    view: Arc<Mutex<PlanView>>,
    progress: Arc<LocalProgress>,
    reservation: QueueReservation,
}
impl Drop for DsdPlayback {
    fn drop(&mut self) {
        let _ = self.close(DsdCloseReason::Cancelled);
    }
}
impl DsdPlayback {
    #[cfg(all(test, target_os = "linux"))]
    pub(super) fn prepare(
        settings: Settings,
        entries: Vec<QueueEntry>,
        cancel: Arc<AtomicBool>,
        view: Arc<Mutex<PlanView>>,
        progress: Arc<LocalProgress>,
        events: &SyncSender<Event>,
    ) -> Result<Self, EngineError> {
        Self::prepare_with_decoders(settings, entries, cancel, view, progress, events, &mut None)
    }
    pub(super) fn prepare_with_decoders(
        settings: Settings,
        entries: Vec<QueueEntry>,
        cancel: Arc<AtomicBool>,
        view: Arc<Mutex<PlanView>>,
        progress: Arc<LocalProgress>,
        events: &SyncSender<Event>,
        decoders: &mut Option<Arc<local_decode::Decoders>>,
    ) -> Result<Self, EngineError> {
        if cancel.load(Ordering::Acquire) {
            return Err(CANCELLED);
        }
        settings.snapshot.validate_dsd_passthrough()?;
        if settings.pcm_processing {
            return Err(EngineError::new(
                ErrorCode::FidelityPolicyConflict,
                "DSD cannot prepare a PCM graph",
            ));
        }
        if settings
            .snapshot
            .output
            .as_ref()
            .is_none_or(|o| o.backend != earph_core::control::OutputBackend::Alsa)
            || !cfg!(target_os = "linux")
        {
            return Err(EngineError::new(
                ErrorCode::CapabilityUnsupported,
                "typed DSD output is unavailable on this backend",
            ));
        }
        let epochs = settings.snapshot.epochs;
        let selected = settings.snapshot.active_entry_id.as_ref().ok_or(FAILED)?;
        let index = entries
            .iter()
            .position(|e| &e.id == selected)
            .ok_or(FAILED)?;
        // The selected entry, the submitted entry and one acknowledged job on each
        // of the two decoder lanes can outlive their slots in the input vector.
        let header_entries = (entries.len() - index).min(4);
        let metadata = PlanView::storage_bytes(&entries, entries.capacity())
            .and_then(|n| n.checked_add(header_entries * SHARED_ENTRY_BYTES))
            .and_then(|n| n.checked_add(size_of::<Self>()))
            .ok_or(INVALID)? as u64;
        let spans = Vec::with_capacity(256);
        let budget = settings
            .snapshot
            .profile_storage_bytes
            .checked_add(metadata)
            .and_then(|n| n.checked_add((DSD_WORKING_BYTES + dsd_reader::MAILBOX_BYTES) as u64))
            .and_then(|n| n.checked_add(local_decode::STORAGE_BYTES))
            .and_then(|n| n.checked_add((spans.capacity() * size_of::<EntrySpan>()) as u64))
            .ok_or(INVALID)?;
        MemoryBudget::default().admit(usize::try_from(budget).map_err(|_| INVALID)?)?;
        let period = settings
            .snapshot
            .output
            .as_ref()
            .ok_or(FAILED)?
            .period_frames as usize;
        let mut files = SourceFiles {
            mailboxes: dsd_reader::Mailboxes::new(),
            pool: local_decode::Decoders::for_worker(decoders)?.clone(),
            cancel: cancel.clone(),
            limit: 4096.min(period.checked_mul(2).ok_or(INVALID)?),
        };
        let mut remaining = entries.into_iter().skip(index);
        let selected = Arc::new(remaining.next().ok_or(FAILED)?);
        let mut expected = None;
        for entry in std::iter::once(selected.clone()).chain(remaining.map(Arc::new)) {
            let track = files.open(entry, epochs, None, events)?;
            if expected.is_some_and(|format| format != track.format) {
                item(
                    events,
                    epochs,
                    &track.entry.id,
                    PreparationStatus::Failed {
                        code: INCOMPATIBLE.code,
                    },
                )?;
                return Err(INCOMPATIBLE);
            }
            expected = Some(track.format);
        }
        let current = files.open(selected, epochs, Some(0), events)?;
        let format = current.format;
        let accepted = SourceCursor {
            entry: current.entry.clone(),
            total: current.total,
            position: 0,
        };
        let mut source = Self {
            output: None,
            current,
            next: None,
            files,
            opening: None,
            packer: None,
            pending: None,
            settings,
            cancel,
            format,
            source_epochs: epochs,
            output_epochs: epochs,
            backend: None,
            accepted,
            spans,
            last_boundary: None,
            finished: false,
            started: false,
            view: view.clone(),
            progress,
            reservation: QueueReservation { view, epochs },
        };
        source.reset_stream(events)?;
        let observation = LocalPlaybackObservation::from(source.observe()?);
        emit(
            events,
            Event::Ready {
                epochs,
                observation,
            },
        )?;
        Ok(source)
    }
    pub(super) fn seek_entry(&self) -> &QueueEntryId {
        &self.accepted.entry.id
    }
    pub(super) fn epochs(&self) -> Epochs {
        self.settings.snapshot.epochs
    }
    fn stream(&self) -> DopStream {
        DopStream {
            bit_rate_hz: self.format.bit_rate_hz(),
            channels: self.format.channels(),
            epochs: self.source_epochs,
            source_sample_position: self.accepted.position,
        }
    }
    fn admit_memory(&self, adapter_bytes: u64) -> Result<(), EngineError> {
        let mut metadata = size_of::<Self>()
            .checked_add(
                self.spans
                    .capacity()
                    .checked_mul(size_of::<EntrySpan>())
                    .ok_or(INVALID)?,
            )
            .ok_or(INVALID)?;
        if let Some(observation) = self.settings.snapshot.observation.dsd() {
            metadata = metadata
                .checked_add(std::mem::size_of_val(observation))
                .and_then(|n| n.checked_add(observation.source_entry_id.capacity_bytes()))
                .and_then(|n| {
                    n.checked_add(
                        observation
                            .last_boundary
                            .as_ref()
                            .map_or(0, |boundary| boundary.source_entry_id.capacity_bytes()),
                    )
                })
                .ok_or(INVALID)?;
        }
        let entries = std::iter::once(&self.current.entry)
            .chain(self.next.iter().map(|track| &track.entry))
            .chain(std::iter::once(&self.accepted.entry))
            .chain(self.spans.iter().map(|span| &span.entry));
        for entry in entries {
            // Charge the shared allocation even when another retained span also owns it.
            metadata = metadata
                .checked_add(SHARED_ENTRY_BYTES)
                .and_then(|n| n.checked_add(entry.path.capacity()))
                .and_then(|n| n.checked_add(entry.id.capacity_bytes()))
                .ok_or(INVALID)?;
        }
        let retained = self
            .settings
            .snapshot
            .profile_storage_bytes
            .checked_add((DSD_WORKING_BYTES + dsd_reader::MAILBOX_BYTES) as u64)
            .and_then(|n| n.checked_add(local_decode::STORAGE_BYTES))
            .and_then(|n| n.checked_add(adapter_bytes))
            .and_then(|n| n.checked_add(metadata as u64))
            .ok_or(INVALID)?;
        MemoryBudget::default().admit(usize::try_from(retained).map_err(|_| INVALID)?)
    }
    fn reset_source(&mut self, events: &SyncSender<Event>) -> Result<(), EngineError> {
        if self.cancel.load(Ordering::Acquire) {
            return Err(CANCELLED);
        }
        let current = self.files.open(
            self.accepted.entry.clone(),
            self.epochs(),
            Some(self.accepted.position),
            events,
        )?;
        if current.format != self.format || current.total != self.accepted.total {
            return Err(INCOMPATIBLE);
        }
        self.current = current;
        self.reset_stream(events)
    }
    fn reset_stream(&mut self, events: &SyncSender<Event>) -> Result<(), EngineError> {
        self.source_epochs = self.epochs();
        self.output_epochs = self.epochs();
        self.packer = Some(DopPacker::new(self.stream(), MemoryBudget::default())?);
        self.pending = None;
        self.next = None;
        self.backend = None;
        self.finished = false;
        self.started = false;
        self.spans.clear();
        self.spans.push(EntrySpan {
            entry: self.current.entry.clone(),
            total: self.current.total,
            start_frame: 0,
            source_start: self.accepted.position,
            end_frame: (self.current.total - self.accepted.position) / 16,
        });
        self.prefetch(events, QueueAccess::Prepare)?;
        Ok(())
    }
    /// Returns false when the current successor is unknown because the host holds the queue view.
    fn prefetch(
        &mut self,
        events: &SyncSender<Event>,
        access: QueueAccess,
    ) -> Result<bool, EngineError> {
        if self.next.is_some() || self.finished {
            return Ok(true);
        }
        if self.opening.is_some() {
            return self.poll_opening(events);
        }
        let (next, changed) = {
            let mut view = match access {
                QueueAccess::Prepare => self.view.lock().map_err(|_| FAILED)?,
                QueueAccess::Render => match self.view.try_lock() {
                    Ok(view) => view,
                    Err(std::sync::TryLockError::WouldBlock) => return Ok(false),
                    Err(std::sync::TryLockError::Poisoned(_)) => return Err(FAILED),
                },
            };
            let next = view.following_shared(&self.current.entry.id);
            let active = &self.current.entry.id;
            let reserved = next.as_ref().map(|entry| &entry.id);
            let active_changed = view.active.as_ref() != Some(active);
            let reserved_changed = view.reserved.as_ref() != reserved;
            let epochs = self.epochs();
            let changed = active_changed || reserved_changed || view.epochs != Some(epochs);
            if active_changed {
                view.active = Some(active.clone());
            }
            if reserved_changed {
                view.reserved = reserved.cloned();
            }
            view.epochs = Some(epochs);
            self.reservation.epochs = epochs;
            (next, changed)
        };
        if changed {
            emit(
                events,
                Event::Reserved {
                    epochs: self.epochs(),
                    active: self.current.entry.id.clone(),
                    next: next.as_ref().map(|e| e.id.clone()),
                },
            )?;
        }
        if let Some(entry) = next {
            if matches!(access, QueueAccess::Prepare) {
                let track = self
                    .files
                    .open(entry, self.source_epochs, Some(0), events)?;
                self.accept_next(track, events)?;
            } else {
                self.opening = Some(self.files.opening(entry, self.source_epochs, Some(0)));
                return self.poll_opening(events);
            }
        }
        self.admit_memory(
            self.backend
                .as_ref()
                .map_or(0, |backend| backend.audio_storage_bytes),
        )?;
        Ok(true)
    }
    fn poll_opening(&mut self, events: &SyncSender<Event>) -> Result<bool, EngineError> {
        let epochs = self.epochs();
        let opening = self.opening.as_mut().ok_or(FAILED)?;
        let Some(track) = Track::poll(opening, &mut self.files, epochs, 0, events)? else {
            return Ok(false);
        };
        self.opening = None;
        self.accept_next(track, events)?;
        self.admit_memory(self.backend.as_ref().map_or(0, |b| b.audio_storage_bytes))?;
        Ok(true)
    }
    fn accept_next(&mut self, track: Track, events: &SyncSender<Event>) -> Result<(), EngineError> {
        if track.format != self.format {
            item(
                events,
                self.epochs(),
                &track.entry.id,
                PreparationStatus::Failed {
                    code: INCOMPATIBLE.code,
                },
            )?;
            return Err(INCOMPATIBLE);
        }
        self.next = Some(track);
        Ok(())
    }
    fn prefetch_at_end(&mut self, events: &SyncSender<Event>) -> Result<bool, EngineError> {
        let observed = self.prefetch(events, QueueAccess::Render)?;
        if !observed && self.settings.playing && !self.settings.snapshot.muted {
            // No carrier block is ready. Retry after one bounded interval so Stop can still run.
            thread::sleep(Duration::from_millis(1));
        }
        Ok(observed)
    }
    fn accept_cursor(&mut self, frames: u64) -> Result<(), EngineError> {
        let span = self
            .spans
            .iter()
            .find(|span| frames > span.start_frame && frames <= span.end_frame)
            .or_else(|| self.spans.first().filter(|_| frames == 0))
            .ok_or(INVALID)?;
        let position = frames
            .checked_sub(span.start_frame)
            .and_then(|n| n.checked_mul(16))
            .and_then(|n| n.checked_add(span.source_start))
            .ok_or(INVALID)?;
        if position > span.total {
            return Err(INVALID);
        }
        if self.accepted.entry.id != span.entry.id {
            self.accepted.entry.clone_from(&span.entry);
        }
        self.accepted.total = span.total;
        self.accepted.position = position;
        Ok(())
    }
    pub(super) fn failure_observation(&self) -> DsdPlaybackObservation {
        let accepted = &self.accepted;
        let decoded = if self.current.entry.id == accepted.entry.id {
            self.current.decoded.max(accepted.position)
        } else {
            accepted.total
        };
        DsdPlaybackObservation {
            source_format: self.format,
            total_source_bits: accepted.total,
            source_entry_id: accepted.entry.id.clone(),
            source_position_bits: accepted.position,
            decoded_position_bits: decoded,
            source_epochs: self.source_epochs,
            carrier_format: DopCarrierFormat::from_source(self.format),
            output: self.output.as_ref().and_then(|output| {
                self.backend.as_ref().map(|backend| DsdOutputObservation {
                    output_epochs: self.output_epochs,
                    submitted_carrier_frames: output.submitted(),
                    estimated_consumed_carrier_frames: None,
                    backend_delay_carrier_frames: None,
                    consumption_basis: "unavailable",
                    backend: backend.clone(),
                })
            }),
            last_boundary: self.last_boundary.clone(),
            qualification: DsdQualification::Unverified,
            completion_basis: self.finished.then_some(DsdCompletionBasis::SourceSubmitted),
        }
    }
    pub(super) fn observe(&mut self) -> Result<DsdPlaybackObservation, EngineError> {
        let mut observation = self.failure_observation();
        if let Some(output) = &mut self.output {
            observation.output = Some(output.observation(self.output_epochs)?);
        }
        observation.validate()?;
        Ok(observation)
    }
    pub(super) fn close(&mut self, reason: DsdCloseReason) -> Result<(), EngineError> {
        self.close_outcome(reason).result
    }
    pub(super) fn close_outcome(&mut self, reason: DsdCloseReason) -> CloseOutcome {
        // A queued control may already have closed the output and returned its failure.
        let mut native_stop_failed = self.output.is_none()
            && self
                .last_boundary
                .as_ref()
                .is_some_and(|boundary| boundary.reason == DsdCloseReason::Failed);
        let mut result = Ok(());
        if let Some(mut output) = self.output.take() {
            let submitted = output.submitted();
            result = self.accept_cursor(submitted);
            self.last_boundary = Some(DsdOutputBoundary {
                output_epochs: self.output_epochs,
                submitted_carrier_frames: submitted,
                source_entry_id: self.accepted.entry.id.clone(),
                source_position_bits: self.accepted.position,
                reason,
            });
            if let Err(error) = output.stop() {
                native_stop_failed = true;
                if let Some(boundary) = &mut self.last_boundary {
                    boundary.reason = DsdCloseReason::Failed;
                }
                result = Err(error);
            }
        }
        self.current.file.cancel();
        if let Some(next) = &mut self.next {
            next.file.cancel();
        }
        if let Some(packer) = &mut self.packer {
            packer.cancel();
        }
        self.opening = None;
        self.next = None;
        self.packer = None;
        self.pending = None;
        self.backend = None;
        CloseOutcome {
            result,
            native_stop_failed,
        }
    }
    pub(super) fn matches_settings(&self, settings: &Settings) -> bool {
        let before = &self.settings.snapshot;
        let next = &settings.snapshot;
        next.source == Some(SourceKind::LocalFile)
            && before.owner_id == next.owner_id
            && before.session_id == next.session_id
            && before.device_epoch == next.device_epoch
            && before.graph_epoch == next.graph_epoch
            && before.epochs.session == next.epochs.session
            && (before.epochs.stream == next.epochs.stream
                || before.epochs.stream.checked_add(1) == Some(next.epochs.stream))
    }
    pub(super) fn reposition(
        &mut self,
        settings: Settings,
        position: Option<u64>,
        events: &SyncSender<Event>,
    ) -> Result<(), EngineError> {
        if !self.matches_settings(&settings) {
            return Err(EngineError::new(
                ErrorCode::StaleSession,
                "DSD control belongs to another source",
            ));
        }
        if let Some(position) = position
            && (!position.is_multiple_of(16) || position > self.accepted.total)
        {
            return Err(INVALID);
        }
        self.close(if position.is_some() {
            DsdCloseReason::Seek
        } else {
            DsdCloseReason::Pause
        })?;
        self.settings = settings;
        if let Some(position) = position {
            self.accepted.position = position;
        }
        self.reset_source(events)?;
        let observation = LocalPlaybackObservation::from(self.observe()?);
        emit(
            events,
            Event::Paused {
                epochs: self.epochs(),
                observation,
            },
        )
    }
    pub(super) fn apply_settings(
        &mut self,
        settings: Settings,
        events: &SyncSender<Event>,
    ) -> Result<(), EngineError> {
        if !self.matches_settings(&settings) {
            return Err(EngineError::new(
                ErrorCode::StaleSession,
                "DSD settings belong to another source",
            ));
        }
        let closed = settings.snapshot.muted || !settings.playing;
        if closed {
            self.close(DsdCloseReason::Mute)?;
        }
        self.settings = settings;
        // Safety closure precedes refusal of a prospective incompatible cap or gain.
        self.settings.snapshot.validate_dsd_passthrough()?;
        if self.settings.pcm_processing {
            return Err(EngineError::new(
                ErrorCode::FidelityPolicyConflict,
                "DSD cannot activate PCM processing",
            ));
        }
        if closed {
            self.reset_source(events)?;
        }
        Ok(())
    }
    pub(super) fn step(&mut self, events: &SyncSender<Event>) -> Result<bool, EngineError> {
        if self.cancel.load(Ordering::Acquire) {
            self.close(DsdCloseReason::Cancelled)?;
            return Ok(true);
        }
        if self.finished {
            return Ok(true);
        }
        if let Some(finished) = self.finish_at_end(events)? {
            return Ok(finished);
        }
        if !self.settings.playing || self.settings.snapshot.muted {
            self.prefetch(events, QueueAccess::Render)?;
            return Ok(false);
        }
        let authority = public_submission_authority(&self.settings.snapshot)?;
        self.step_authorized(events, &authority)
    }
    pub(super) fn step_authorized(
        &mut self,
        events: &SyncSender<Event>,
        _authority: &SubmissionAuthority,
    ) -> Result<bool, EngineError> {
        if self.cancel.load(Ordering::Acquire) {
            self.close(DsdCloseReason::Cancelled)?;
            return Ok(true);
        }
        if self.finished {
            return Ok(true);
        }
        if let Some(finished) = self.finish_at_end(events)? {
            return Ok(finished);
        }
        if !self.settings.playing || self.settings.snapshot.muted {
            return Ok(false);
        }
        self.settings.snapshot.validate_dsd_passthrough()?;
        if self.settings.pcm_processing {
            return Err(EngineError::new(
                ErrorCode::FidelityPolicyConflict,
                "DSD cannot activate PCM processing",
            ));
        }
        self.prefetch(events, QueueAccess::Render)?;
        if self.opening.is_some() {
            // Preserve the accepted prefix until a newly reserved source passes format admission.
            thread::sleep(Duration::from_millis(1));
            return Ok(false);
        }
        if self.fill_pending(events)? {
            return Ok(true);
        }
        if self.pending.is_none() {
            return Ok(false);
        }
        if self.output.is_none() {
            if self.cancel.load(Ordering::Acquire) {
                return Err(CANCELLED);
            }
            let config = self.settings.snapshot.output.as_ref().ok_or(FAILED)?;
            let mut output = output::DsdOutput::open(config, self.stream())?;
            let observed = output.observation(self.output_epochs)?;
            self.admit_memory(observed.backend.audio_storage_bytes)?;
            self.backend = Some(observed.backend);
            self.output = Some(output);
        }

        if self.cancel.load(Ordering::Acquire) {
            self.close(DsdCloseReason::Cancelled)?;
            return Ok(true);
        }
        if let Some(pending) = &mut self.pending {
            let output = self.output.as_mut().ok_or(INVALID)?;
            match output.write(
                &pending.block,
                pending.offset,
                pending.block.frame_count() as usize - pending.offset,
            )? {
                Some(frames) => {
                    let complete = pending.accept(frames)?;
                    self.accept_cursor(self.output.as_ref().ok_or(INVALID)?.submitted())?;
                    if !self.started && frames > 0 {
                        self.started = true;
                        emit(
                            events,
                            Event::Started {
                                epochs: self.epochs(),
                            },
                        )?;
                    }
                    if complete {
                        let submitted = self.pending.take().ok_or(INVALID)?;
                        self.packer
                            .as_mut()
                            .ok_or(INVALID)?
                            .recycle_carrier(submitted.block);
                    }
                    let observation = self.observe()?;
                    self.progress.publish_dsd(self.epochs(), observation);
                }
                None => output.wait()?,
            }
        }
        Ok(false)
    }
    pub(super) fn fill_pending(&mut self, events: &SyncSender<Event>) -> Result<bool, EngineError> {
        if self.pending.is_none() {
            if self.cancel.load(Ordering::Acquire) {
                return Err(CANCELLED);
            }
            match self.current.file.next()? {
                Packet::Pending => {
                    thread::sleep(Duration::from_millis(1));
                }
                Packet::Frame(frame) => {
                    if frame.sequence != self.current.sequence
                        || frame.source_sample_position != self.current.decoded
                    {
                        return Err(INVALID);
                    }
                    let source_bits = u64::try_from(frame.block.payload.len() / 2)
                        .map_err(|_| INVALID)?
                        .checked_mul(8)
                        .ok_or(INVALID)?;
                    self.current.decoded = self
                        .current
                        .decoded
                        .checked_add(source_bits)
                        .ok_or(INVALID)?;
                    self.current.sequence = self.current.sequence.checked_add(1).ok_or(INVALID)?;
                    self.pending = self
                        .packer
                        .as_mut()
                        .ok_or(INVALID)?
                        .push(&frame.block)?
                        .map(|block| Pending { block, offset: 0 });
                }
                Packet::End => {
                    if !self.prefetch_at_end(events)? {
                        return Ok(false);
                    }
                    if let Some(next) = self.next.take() {
                        let start = self.spans.last().ok_or(INVALID)?.end_frame;
                        let end = start.checked_add(next.total / 16).ok_or(INVALID)?;
                        if self.spans.len() == 256 {
                            return Err(EngineError::new(
                                ErrorCode::ResourceBudgetExceeded,
                                "DSD entry spans exceed queue capacity",
                            ));
                        }
                        self.spans.push(EntrySpan {
                            entry: next.entry.clone(),
                            total: next.total,
                            start_frame: start,
                            source_start: 0,
                            end_frame: end,
                        });
                        self.current = next;
                        self.prefetch(events, QueueAccess::Render)?;
                        return Ok(false);
                    }
                    self.packer.as_mut().ok_or(INVALID)?.finish()?;
                    self.close(DsdCloseReason::SourceSubmitted)?;
                    self.finished = true;
                    return Ok(true);
                }
            }
        }
        Ok(false)
    }
    /// At EOF, finish or yield this step until the host publishes its queue edit.
    /// None lets a current or already reserved track continue rendering.
    fn finish_at_end(&mut self, events: &SyncSender<Event>) -> Result<Option<bool>, EngineError> {
        if self.accepted.position != self.accepted.total
            || self.current.entry.id != self.accepted.entry.id
            || self.pending.is_some()
        {
            return Ok(None);
        }
        if !self.prefetch_at_end(events)? {
            return Ok(Some(false));
        }
        if self.next.is_some() {
            return Ok(None);
        }
        match self.current.file.next()? {
            Packet::Pending => {
                thread::sleep(Duration::from_millis(1));
                return Ok(Some(false));
            }
            Packet::Frame(_) => return Err(INVALID),
            Packet::End => {}
        }
        self.packer.as_mut().ok_or(INVALID)?.finish()?;
        self.close(DsdCloseReason::SourceSubmitted)?;
        self.finished = true;
        Ok(Some(true))
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use crate::worker::dsd_tests::{containers, fixture, isolate};

    #[test]
    fn cancel_retires_a_pending_dsd_header_while_its_source_read_is_held() {
        let Some(directory) = isolate(
            "worker::dsd::tests::cancel_retires_a_pending_dsd_header_while_its_source_read_is_held",
        ) else {
            return;
        };
        let paths = [directory.join("first.dff"), directory.join("held.dff")];
        for path in &paths {
            std::fs::write(path, containers::dff(&[0x69; 1024], 2_822_400)).unwrap();
        }
        let (settings, entries, view) = fixture(&paths, "capture");
        let first = vec![entries[0].clone()];
        view.lock().unwrap().replace_entries(first.clone());
        let cancel = Arc::new(AtomicBool::new(false));
        let (events, _receiver) = mpsc::sync_channel(64);
        let mut current = DsdPlayback::prepare(
            settings,
            first,
            cancel.clone(),
            view.clone(),
            Arc::default(),
            &events,
        )
        .unwrap();
        current.settings.snapshot.muted = false;
        current
            .step_authorized(&events, &SubmissionAuthority::SoftwareCapture)
            .unwrap();
        let held = entries[1].clone();
        view.lock().unwrap().replace_entries(entries);
        let mut opening = current
            .files
            .opening(held.into(), current.epochs(), Some(0));
        let (entered, release, exited) = opening.hold_open();
        current.opening = Some(opening);
        let deadline = Instant::now() + Duration::from_secs(2);
        loop {
            assert!(Instant::now() < deadline);
            assert!(
                !current
                    .step_authorized(&events, &SubmissionAuthority::SoftwareCapture)
                    .unwrap()
            );
            if entered.try_recv().is_ok() {
                break;
            }
        }
        assert_eq!(
            current
                .observe()
                .unwrap()
                .output
                .unwrap()
                .submitted_carrier_frames,
            31
        );
        cancel.store(true, Ordering::Release);
        assert!(current.step(&events).unwrap());
        let observation = current.observe().unwrap();
        assert!(observation.output.is_none());
        assert_eq!(
            observation.last_boundary.unwrap().reason,
            DsdCloseReason::Cancelled
        );
        drop(current);
        assert!(matches!(exited.try_recv(), Err(mpsc::TryRecvError::Empty)));
        assert_eq!(
            std::fs::metadata(directory.join("capture.dop"))
                .unwrap()
                .len(),
            31 * 6
        );
        release.send(()).unwrap();
        exited.recv_timeout(Duration::from_secs(2)).unwrap();
    }

    #[test]
    fn header_scan_accounts_for_both_occupied_lanes_before_opening_a_source() {
        let Some(directory) = isolate(
            "worker::dsd::tests::header_scan_accounts_for_both_occupied_lanes_before_opening_a_source",
        ) else {
            return;
        };
        let path = directory.join("unopened.dff");
        let (mut settings, entries, view) =
            fixture(&[path.clone(), path.clone(), path.clone(), path], "capture");
        let insufficient = PlanView::storage_bytes(&entries, entries.capacity()).unwrap()
            + size_of::<DsdPlayback>()
            + 256 * size_of::<EntrySpan>()
            + DSD_WORKING_BYTES
            + dsd_reader::MAILBOX_BYTES
            + local_decode::STORAGE_BYTES as usize
            + 3 * SHARED_ENTRY_BYTES;
        settings.snapshot.profile_storage_bytes = ((256 << 20) - insufficient) as u64;
        let (events, receiver) = mpsc::sync_channel(16);
        let mut pool = None;
        let result = DsdPlayback::prepare_with_decoders(
            settings,
            entries,
            Arc::default(),
            view,
            Arc::default(),
            &events,
            &mut pool,
        );
        assert_eq!(
            result.err().unwrap().code,
            ErrorCode::ResourceBudgetExceeded
        );
        assert!(pool.is_none());
        assert!(receiver.try_iter().next().is_none());
        assert!(!directory.join("capture.dop").exists());
    }

    #[test]
    fn active_dsd_budget_includes_the_shared_queue_entry_allocation() {
        let Some(directory) = isolate(
            "worker::dsd::tests::active_dsd_budget_includes_the_shared_queue_entry_allocation",
        ) else {
            return;
        };
        let path = directory.join("one.dff");
        std::fs::write(&path, containers::dff(&[0x69; 256], 2_822_400)).unwrap();
        let (settings, entries, view) = fixture(&[path], "capture");
        let (events, _receiver) = mpsc::sync_channel(16);
        let mut owner = DsdPlayback::prepare(
            settings,
            entries,
            Arc::default(),
            view,
            Arc::default(),
            &events,
        )
        .unwrap();
        let span = &owner.spans[0];
        assert!(Arc::ptr_eq(&span.entry, &owner.current.entry));
        assert!(Arc::ptr_eq(&span.entry, &owner.accepted.entry));
        assert!(owner.settings.snapshot.observation.dsd().is_none());
        let held_text = span.entry.path.capacity() + span.entry.id.capacity_bytes();
        let inline_and_text = size_of::<DsdPlayback>()
            + owner.spans.capacity() * size_of::<EntrySpan>()
            + 3 * held_text
            + DSD_WORKING_BYTES
            + dsd_reader::MAILBOX_BYTES
            + local_decode::STORAGE_BYTES as usize;
        owner.settings.snapshot.profile_storage_bytes = ((256 << 20) - inline_and_text) as u64;
        assert_eq!(
            owner.admit_memory(0).unwrap_err().code,
            ErrorCode::ResourceBudgetExceeded
        );
        owner.settings.snapshot.profile_storage_bytes -= 1024;
        assert!(owner.admit_memory(0).is_ok());
        assert!(!directory.join("capture.dop").exists());
    }

    #[test]
    fn unmapped_cursor_with_a_successful_stop_reports_the_cursor_error() {
        let Some(directory) = isolate(
            "worker::dsd::tests::unmapped_cursor_with_a_successful_stop_reports_the_cursor_error",
        ) else {
            return;
        };
        let file = directory.join("source.dff");
        std::fs::write(&file, containers::dff(&[0x69; 256], 2_822_400)).unwrap();
        let (settings, entries, view) = fixture(&[file], "capture");
        let (events, _receiver) = mpsc::sync_channel(32);
        let mut current = DsdPlayback::prepare(
            settings,
            entries,
            Arc::default(),
            view,
            Arc::default(),
            &events,
        )
        .unwrap();
        current.settings.snapshot.muted = false;
        current
            .step_authorized(&events, &SubmissionAuthority::SoftwareCapture)
            .unwrap();
        assert_eq!(current.output.as_ref().unwrap().submitted(), 31);

        // Lose the source position mapping while the real file output is still open.
        current.spans.clear();
        let mut retirement = DsdRetirement::default();
        let mut terminal = None;
        action_failure(
            &mut Some(ActiveSource::Dsd(Box::new(current))),
            &mut None,
            &mut terminal,
            None,
            INCOMPATIBLE,
            FailureContext {
                retirement: Some(&mut retirement),
                ..FailureContext::default()
            },
            &events,
        );
        assert!(matches!(
            terminal.unwrap().outcome,
            SourceTerminalOutcome::Failed { error: INVALID, .. }
        ));
        assert!(
            retirement.failure.is_none(),
            "cursor failure misreported as a failed native stop"
        );
        assert_eq!(
            std::fs::metadata(directory.join("capture.dop"))
                .unwrap()
                .len(),
            31 * 6
        );
    }
}

#[cfg(test)]
mod pending_tests {
    use super::*;
    #[test]
    fn partial_acceptance_keeps_bytes_and_refuses_impossible_retry_counts() {
        let stream = DopStream {
            bit_rate_hz: 2_822_400,
            channels: earph_core::audio::ChannelLayout::Stereo,
            epochs: Epochs::default(),
            source_sample_position: 0,
        };
        let mut packer = DopPacker::new(stream, MemoryBudget::default()).unwrap();
        let source = earph_core::audio::DsdBlock::new(
            (1..=12).collect(),
            2_822_400,
            stream.channels,
            stream.epochs,
        )
        .unwrap();
        let mut pending = Pending {
            block: packer.push(&source).unwrap().unwrap(),
            offset: 0,
        };
        let bytes = pending.block.payload().to_vec();
        assert!(!pending.accept(1).unwrap());
        assert_eq!(pending.offset, 1);
        assert_eq!(pending.block.payload(), bytes);
        assert_eq!(
            (pending.block.sequence(), pending.block.frame_position()),
            (0, 0)
        );
        for impossible in [0, 3] {
            assert!(pending.accept(impossible).is_err());
            assert_eq!(pending.offset, 1);
            assert_eq!(pending.block.payload(), bytes);
        }
        assert!(pending.accept(2).unwrap());
        assert_eq!(pending.offset, 3);
        assert!(pending.accept(1).is_err());
    }
}
