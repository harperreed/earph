// ABOUTME: Prepares one graph candidate from captured session facts outside playback.
// ABOUTME: Retires every owned graph on its bounded preparation thread.
use crate::assets;
use crate::render::{PreparedRender, RenderError, RenderResources};
use earph_core::{
    EngineError, ErrorCode,
    audio::{MemoryBudget, PcmFormat, PcmRepresentation},
    control::{OutputBackend, OutputConfiguration, OutputRoute},
    graph::{GraphProcessingRequest, NodeKind, PreservationDecision},
    graph_control::{
        GraphBinding, GraphDiagnostic, GraphIntent, GraphJobRequest, GraphPreview,
        GraphResidentUsage, GraphTransition, SignalTransformation,
    },
    ids::{Epochs, NodeId, RequestId},
    safety::{FidelityPolicy, OutputContext, SampleDomain, VolumeMode},
    session::{ObservedStreamFormat, SessionSnapshot},
};
use earph_dsp::{CompileContext, CompiledPlan, GraphBudget, GraphError, ProcessingPolicy};
use sha2::{Digest, Sha256};
use std::{
    io::Write,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
        mpsc::{self, Receiver, SyncSender, TryRecvError, TrySendError},
    },
    thread::{self, JoinHandle},
    time::Instant,
};

const LIMIT: u64 = 256 * 1024 * 1024;
// Covers bounded compiler maps, canonical serialization, hashes, and preview construction.
const PREPARATION_SCRATCH: u64 = 4 * 1024 * 1024;
// Covers 128 compiled/runtime nodes, 256 inputs, IDs, and preview transformations.
const METADATA_ALLOWANCE: u64 = earph_core::graph_control::GRAPH_PREVIEW_RETENTION_BYTES as u64;
const BUSY: EngineError = EngineError::new(
    ErrorCode::SourceBusy,
    "graph preparation or retirement owns the candidate slot",
);
const RESOURCE: EngineError = EngineError::new(
    ErrorCode::ResourceBudgetExceeded,
    "aggregate graph storage exceeds admission",
);
const STALE: EngineError = EngineError::new(
    ErrorCode::StaleSession,
    "captured graph facts differ from the job binding",
);
const CANCELLED: EngineError = EngineError::new(
    ErrorCode::OperationCancelled,
    "graph preparation was cancelled",
);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ServiceResources {
    pub resident_bytes: u64,
    pub pending_retirements: usize,
    pub preparing_or_candidate: bool,
}
#[derive(Default)]
struct Accounting {
    resident: AtomicU64,
    retiring: AtomicUsize,
    owners: AtomicUsize,
    candidate: AtomicBool,
}

#[derive(Clone)]
pub struct GraphCancellation(Arc<AtomicBool>);
impl GraphCancellation {
    pub fn cancel(&self) {
        self.0.store(true, Ordering::Release);
    }
}

pub struct GraphCompletion {
    sendspin: Option<SendspinGraphInput>,
    pub request_id: RequestId,
    pub binding: GraphBinding,
    pub result: Result<GraphSuccess, GraphDiagnostic>,
}
pub struct GraphSuccess {
    pub preview: Arc<GraphPreview>,
    pub pipeline: Option<PreparedPipeline>,
}

struct Payload {
    sendspin: Option<SendspinGraphInput>,
    preview: Arc<GraphPreview>,
    _intent: Arc<GraphIntent>,
    mode: Mode,
}
struct CompiledPreview {
    diagnostic_nodes: Option<Arc<[earph_core::diagnostics::DiagnosticNode]>>,
    kernel_hash: String,
    implementation_version: String,
    timing: earph_core::graph_control::GraphTiming,
    preservation: PreservationDecision,
    transformations: Vec<earph_core::graph::Transformation>,
    bounds: Vec<f64>,
    resources: GraphResidentUsage,
}
enum Mode {
    Integer {
        _plan: Box<CompiledPlan>,
        epochs: Epochs,
    },
    Float64(Box<PreparedRender>),
    Streaming(Box<crate::stream_render::PreparedStreamRender>),
}

/// This owner never frees graph storage on the playback worker.
pub struct PreparedPipeline {
    payload: Option<Box<Payload>>,
    handoff: Arc<ReturnSlot>,
    candidate: bool,
}
impl PreparedPipeline {
    pub(crate) fn sendspin_restarted(&self) -> bool {
        self.payload
            .as_ref()
            .and_then(|p| p.sendspin.as_ref())
            .is_some_and(|bound| !bound.current())
    }
    pub(crate) fn matches_sendspin(&self, generation: &Arc<AtomicU64>) -> bool {
        self.payload
            .as_ref()
            .and_then(|p| p.sendspin.as_ref())
            .is_some_and(|bound| Arc::ptr_eq(&bound.generation, generation) && bound.current())
    }
    pub fn preview(&self) -> &Arc<GraphPreview> {
        &self.payload.as_ref().expect("owned pipeline").preview
    }
    pub fn binding(&self) -> &GraphBinding {
        &self.preview().binding
    }
    pub fn resources(&self) -> GraphResidentUsage {
        self.preview().resources
    }
    pub fn render(&self) -> Option<&PreparedRender> {
        match &self.payload.as_ref().expect("owned pipeline").mode {
            Mode::Float64(render) => Some(render),
            Mode::Integer { .. } | Mode::Streaming(_) => None,
        }
    }
    pub fn render_mut(&mut self) -> Option<&mut PreparedRender> {
        match &mut self.payload.as_mut().expect("owned pipeline").mode {
            Mode::Float64(render) => Some(render),
            Mode::Integer { .. } | Mode::Streaming(_) => None,
        }
    }
    pub fn stream_render(&self) -> Option<&crate::stream_render::PreparedStreamRender> {
        match &self.payload.as_ref().expect("owned pipeline").mode {
            Mode::Streaming(render) => Some(render),
            Mode::Integer { .. } | Mode::Float64(_) => None,
        }
    }
    pub fn stream_render_mut(&mut self) -> Option<&mut crate::stream_render::PreparedStreamRender> {
        match &mut self.payload.as_mut().expect("owned pipeline").mode {
            Mode::Streaming(render) => Some(render),
            Mode::Integer { .. } | Mode::Float64(_) => None,
        }
    }
    /// Call only when the worker installs this candidate at its muted boundary.
    pub fn activate(mut self) -> Self {
        if self.candidate {
            self.candidate = false;
            self.handoff
                .accounting
                .candidate
                .store(false, Ordering::Release);
        }
        self
    }
    pub fn reset(&mut self, epochs: Epochs) -> Result<(), RenderError> {
        match &mut self.payload.as_mut().expect("owned pipeline").mode {
            Mode::Float64(render) => render.reset(epochs),
            Mode::Streaming(render) => render.reset(epochs).map_err(Into::into),
            Mode::Integer {
                epochs: current, ..
            } => {
                if epochs.session != current.session || epochs.stream <= current.stream {
                    return Err(STALE.into());
                }
                *current = epochs;
                Ok(())
            }
        }
    }
}
impl Drop for PreparedPipeline {
    fn drop(&mut self) {
        let Some(mut payload) = self.payload.take() else {
            return;
        };
        if let Mode::Float64(render) = &mut payload.mode {
            render.cancel();
        }
        // Streaming kernels share source cancellation; retire them by off-thread ownership release.
        self.handoff
            .accounting
            .retiring
            .fetch_add(1, Ordering::AcqRel);
        let retired = Retired {
            payload,
            candidate: self.candidate,
        };
        // Only this pipeline can publish to its reserved slot. Preparation owns the other reference.
        *self
            .handoff
            .value
            .try_lock()
            .expect("exclusive retirement publisher") = Some(retired);
        self.handoff.thread.unpark();
    }
}

struct ReturnSlot {
    value: Mutex<Option<Retired>>,
    thread: thread::Thread,
    accounting: Arc<Accounting>,
}

struct Retirement {
    mailbox: Arc<Mailbox>,
    thread: thread::Thread,
    accounting: Arc<Accounting>,
}
#[derive(Clone)]
pub(crate) struct SendspinGraphInput {
    pub format: PcmFormat,
    pub backend: Arc<earph_core::session::BackendObservation>,
    pub generation: Arc<AtomicU64>,
    pub observed_generation: u64,
    /// Reserved transport and decoded-timeline storage, excluding the output and period.
    pub source_bytes: u64,
    pub max_processing_delay_frames: u64,
}

impl SendspinGraphInput {
    pub(crate) fn current(&self) -> bool {
        self.observed_generation != u64::MAX
            && self.generation.load(Ordering::Acquire) == self.observed_generation
    }
}

struct Job {
    sendspin: Option<SendspinGraphInput>,
    request: GraphJobRequest,
    snapshot: Box<SessionSnapshot>,
    cancellation: GraphCancellation,
    source_cancel: Arc<AtomicBool>,
    retirement: Arc<Retirement>,
    started: Instant,
}
struct Retired {
    payload: Box<Payload>,
    candidate: bool,
}
#[derive(Default)]
struct MailboxState {
    pending: Option<Job>,
    retired: [Option<Arc<ReturnSlot>>; 2],
    shutdown: bool,
}
#[derive(Default)]
struct Mailbox {
    state: Mutex<MailboxState>,
}

impl MailboxState {
    fn take_retired(&mut self) -> Option<Retired> {
        self.retired.iter_mut().find_map(|slot| {
            // A publisher may still be returning from unpark. Keep its slot alive until it releases it.
            let retired = Arc::get_mut(slot.as_mut()?)?
                .value
                .get_mut()
                .unwrap_or_else(|error| error.into_inner())
                .take()?;
            *slot = None;
            Some(retired)
        })
    }
}

pub struct GraphService {
    join: Option<JoinHandle<()>>,
    retirement: Arc<Retirement>,
    completions: Receiver<GraphCompletion>,
    cancellation: Option<GraphCancellation>,
}
impl GraphService {
    pub fn spawn(asset_store: Option<PathBuf>) -> Result<Self, EngineError> {
        let (completions_tx, completions) = mpsc::sync_channel(1);
        let accounting = Arc::new(Accounting::default());
        let mailbox = Arc::new(Mailbox::default());
        let worker_accounting = accounting.clone();
        let worker_mailbox = mailbox.clone();
        let join = thread::Builder::new()
            .name("earph-graph-preparation".into())
            .spawn(move || {
                run(
                    worker_mailbox,
                    completions_tx,
                    worker_accounting,
                    asset_store,
                )
            })
            .map_err(|_| {
                EngineError::new(
                    ErrorCode::DeviceUnavailable,
                    "graph preparation thread is unavailable",
                )
            })?;
        let thread = join.thread().clone();
        Ok(Self {
            retirement: Arc::new(Retirement {
                mailbox,
                thread,
                accounting,
            }),
            join: Some(join),
            completions,
            cancellation: None,
        })
    }
    pub fn resources(&self) -> ServiceResources {
        let accounting = &self.retirement.accounting;
        ServiceResources {
            resident_bytes: accounting.resident.load(Ordering::Acquire),
            pending_retirements: accounting.retiring.load(Ordering::Acquire),
            preparing_or_candidate: accounting.candidate.load(Ordering::Acquire),
        }
    }
    #[cfg(test)]
    pub fn submit(
        &mut self,
        request: GraphJobRequest,
        snapshot: SessionSnapshot,
        source_cancel: Arc<AtomicBool>,
    ) -> Result<GraphCancellation, EngineError> {
        self.submit_with_input(request, snapshot, source_cancel, None)
    }

    pub(crate) fn submit_with_input(
        &mut self,
        request: GraphJobRequest,
        snapshot: SessionSnapshot,
        source_cancel: Arc<AtomicBool>,
        sendspin: Option<SendspinGraphInput>,
    ) -> Result<GraphCancellation, EngineError> {
        if source_cancel.load(Ordering::Acquire) {
            return Err(CANCELLED);
        }
        let accounting = &self.retirement.accounting;
        if accounting.retiring.load(Ordering::Acquire) != 0
            || accounting.owners.load(Ordering::Acquire) >= 2
            || accounting
                .candidate
                .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                .is_err()
        {
            return Err(BUSY);
        }
        let cancellation = GraphCancellation(Arc::new(AtomicBool::new(false)));
        let mut state = self
            .retirement
            .mailbox
            .state
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        state.pending = Some(Job {
            sendspin,
            request,
            snapshot: Box::new(snapshot),
            cancellation: cancellation.clone(),
            source_cancel,
            retirement: self.retirement.clone(),
            started: Instant::now(),
        });
        self.cancellation = Some(cancellation.clone());
        self.retirement.thread.unpark();
        Ok(cancellation)
    }
    pub fn try_completion(&mut self) -> Option<GraphCompletion> {
        match self.completions.try_recv() {
            Ok(mut completion) => {
                if completion.result.is_ok()
                    && completion
                        .sendspin
                        .as_ref()
                        .is_some_and(|input| !input.current())
                {
                    completion.result = Err(STALE.into());
                } else if let Ok(success) = &mut completion.result
                    && let Some(pipeline) = &mut success.pipeline
                {
                    pipeline.payload.as_mut().expect("owned pipeline").sendspin =
                        completion.sendspin.take();
                }
                self.cancellation = None;
                if completion.result.as_ref().is_err()
                    || completion
                        .result
                        .as_ref()
                        .is_ok_and(|success| success.pipeline.is_none())
                {
                    self.retirement
                        .accounting
                        .candidate
                        .store(false, Ordering::Release);
                }
                Some(completion)
            }
            Err(TryRecvError::Empty | TryRecvError::Disconnected) => None,
        }
    }
}
impl Drop for GraphService {
    fn drop(&mut self) {
        if let Some(cancellation) = self.cancellation.take() {
            cancellation.cancel();
            // Wait for the bounded stage to finish before releasing shutdown ownership.
            if let Ok(completion) = self.completions.recv() {
                drop(completion);
            }
        }
        while let Ok(completion) = self.completions.try_recv() {
            drop(completion);
        }
        {
            let mut state = self
                .retirement
                .mailbox
                .state
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            state.shutdown = true;
            self.retirement.thread.unpark();
        }
        let accounting = &self.retirement.accounting;
        // If an external pipeline remains, its reserved receiver keeps preparation alive.
        // Its renderer can retire the final graph without joining the executor.
        if accounting.owners.load(Ordering::Acquire) == 0
            && let Some(join) = self.join.take()
        {
            let _ = join.join();
        }
    }
}
fn run(
    mailbox: Arc<Mailbox>,
    completions: SyncSender<GraphCompletion>,
    accounting: Arc<Accounting>,
    asset_store: Option<PathBuf>,
) {
    loop {
        let mut state = mailbox
            .state
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        if let Some(retired) = state.take_retired() {
            drop(state);
            retire(retired, &accounting);
            continue;
        }
        if let Some(job) = state.pending.take() {
            drop(state);
            let request_id = job.request.request_id.clone();
            let binding = job.request.binding.clone();
            // Contain compiler panics so the one retirement executor remains alive.
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                prepare(&job, asset_store.as_deref())
            }))
            .unwrap_or_else(|_| {
                Err(EngineError::new(ErrorCode::OutputFault, "graph preparation panicked").into())
            });
            let completion = GraphCompletion {
                sendspin: job.sendspin,
                request_id,
                binding,
                result,
            };
            if let Err(error) = completions.try_send(completion) {
                match error {
                    TrySendError::Full(completion) | TrySendError::Disconnected(completion) => {
                        drop(completion)
                    }
                };
                accounting.candidate.store(false, Ordering::Release);
            }
            continue;
        }
        if state.shutdown && accounting.owners.load(Ordering::Acquire) == 0 {
            return;
        }
        let publisher_releasing = accounting.retiring.load(Ordering::Acquire) != 0;
        drop(state);
        if publisher_releasing {
            // The executor observed the wake before the renderer released its final reference.
            thread::park_timeout(std::time::Duration::from_millis(1));
        } else {
            thread::park();
        }
    }
}
fn retire(retired: Retired, accounting: &Accounting) {
    let bytes = retired.payload.preview.resources.pipeline_bytes;
    drop(retired.payload);
    accounting.resident.fetch_sub(bytes, Ordering::AcqRel);
    accounting.owners.fetch_sub(1, Ordering::AcqRel);
    if retired.candidate {
        accounting.candidate.store(false, Ordering::Release);
    }
    accounting.retiring.fetch_sub(1, Ordering::AcqRel);
}

enum PreparationPurpose<'a> {
    CurrentOutput,
    MutedProfileApplication(&'a SessionSnapshot),
}

fn prepare(job: &Job, asset_store: Option<&Path>) -> Result<GraphSuccess, GraphDiagnostic> {
    let Job {
        request,
        snapshot,
        source_cancel,
        cancellation,
        retirement,
        started,
        sendspin,
    } = job;
    let snapshot = snapshot.as_ref();
    let check = || -> Result<(), GraphDiagnostic> {
        let elapsed = u64::try_from(started.elapsed().as_nanos()).unwrap_or(u64::MAX);
        if cancellation.0.load(Ordering::Acquire) || source_cancel.load(Ordering::Acquire) {
            return Err(CANCELLED.into());
        }
        if sendspin.as_ref().is_some_and(|input| !input.current()) {
            return Err(STALE.into());
        }
        if snapshot
            .monotonic_ns
            .checked_add(elapsed)
            .is_none_or(|now| now >= request.deadline_monotonic_ns)
        {
            return Err(EngineError::new(
                ErrorCode::OperationCancelled,
                "graph preparation deadline expired",
            )
            .into());
        }
        Ok(())
    };
    check()?;
    if snapshot.owner_id.as_ref() != Some(&request.binding.owner_id)
        || snapshot.session_id.as_ref() != Some(&request.binding.session_id)
        || snapshot.epochs != request.binding.epochs
        || snapshot.device_epoch != request.binding.device_epoch
        || snapshot.revision != request.binding.expected_revision
    {
        return Err(STALE.into());
    }
    let purpose = if request.profile_application.is_some() {
        PreparationPurpose::MutedProfileApplication(snapshot)
    } else {
        PreparationPurpose::CurrentOutput
    };
    let prospective;
    let snapshot = if let Some(application) = &request.profile_application {
        application.validate().map_err(GraphDiagnostic::from)?;
        if snapshot.source != Some(application.source) {
            return Err(STALE.into());
        }
        let backend = match application.source {
            earph_core::control::SourceKind::Sendspin => {
                sendspin.as_ref().map(|input| input.backend.as_ref())
            }
            _ => snapshot.observation.pcm().and_then(|p| p.backend.as_ref()),
        }
        .ok_or(EngineError::new(
            ErrorCode::DeviceUnavailable,
            "profile preparation requires an observed open backend",
        ))?;
        if snapshot.output.as_ref().is_none_or(|o| {
            o.volume_mode != application.volume_mode || o.fidelity != application.fidelity
        }) || application.device_identity_sha256 != backend.core_audio_identity()
            || application.software_gain_db
                != snapshot
                    .software_gain_db
                    .min(application.effective_policy.software_cap_db())
        {
            return Err(STALE.into());
        }
        if application.volume_mode == VolumeMode::Fixed
            && (snapshot.software_gain_db != 0.0 || snapshot.gain_ramp_frames != 0)
        {
            return Err(EngineError::new(
                ErrorCode::SafetyPolicyBlocked,
                "fixed profile preparation requires current unity gain and zero ramp",
            )
            .into());
        }
        prospective = {
            let mut state = snapshot.clone();
            state.volume_policy = application.effective_policy.clone();
            state.software_gain_db = application.software_gain_db;
            state
        };
        &prospective
    } else {
        snapshot
    };
    request
        .intent
        .graph
        .validate_structure()
        .map_err(GraphDiagnostic::from)?;
    let output = snapshot.output.as_ref().ok_or(STALE)?;
    output.validate().map_err(GraphDiagnostic::from)?;
    if snapshot.software_gain_zero {
        snapshot
            .volume_policy
            .validate_software_zero(output.volume_mode, SampleDomain::Pcm, output.fidelity)
            .map_err(GraphDiagnostic::from)?;
    }
    if output.fidelity == FidelityPolicy::StrictPreservation && snapshot.gain_ramp_frames != 0 {
        return Err(EngineError::new(
            ErrorCode::FidelityPolicyConflict,
            "strict output cannot apply a software gain ramp",
        )
        .into());
    }
    let (source, playback_backend) =
        if snapshot.source == Some(earph_core::control::SourceKind::Sendspin) {
            let observed = snapshot.observation.sendspin().ok_or(STALE)?;
            let input = sendspin.as_ref().ok_or(STALE)?;
            if observed.received_format.format != Some(input.format)
                || observed.output_format.format != Some(input.format)
            {
                return Err(STALE.into());
            }
            (input.format, Some(input.backend.as_ref().clone()))
        } else {
            playback_facts(snapshot)?
        };
    let native = requested_native_format(source, output, request, playback_backend.as_ref())?;
    if sendspin.is_some() && native != source {
        return Err(EngineError::new(
            ErrorCode::FormatUnsupported,
            "this profile would change the live Sendspin output format",
        )
        .into());
    }
    if let Some(backend) = &playback_backend
        && (backend.backend != output.backend
            || std::iter::once(&backend.client_format)
                .chain(backend.device_format.iter())
                .any(|format| {
                    !format.sample_rate_hz.is_finite()
                        || format.sample_rate_hz <= 0.0
                        || format.channels == 0
                }))
    {
        return Err(EngineError::new(
            ErrorCode::FormatUnsupported,
            "captured native backend evidence is invalid",
        )
        .into());
    }
    source
        .representation()
        .integer_bounds()
        .map_err(GraphDiagnostic::from)?;
    if !snapshot.output_consented {
        return Err(EngineError::new(
            ErrorCode::SafetyPolicyBlocked,
            "output consent is required for graph preparation",
        )
        .into());
    }
    match purpose {
        PreparationPurpose::CurrentOutput => snapshot.volume_policy.validate_unmute(
            &OutputContext {
                device_id: output.device_id.clone(),
                profile_id: output.profile_id.clone(),
            },
            output.volume_mode,
            SampleDomain::Pcm,
            output.fidelity,
            snapshot.software_gain_db,
            None,
        ),
        PreparationPurpose::MutedProfileApplication(current) => {
            current.volume_policy.validate_profile_preparation(
                &OutputContext {
                    device_id: output.device_id.clone(),
                    profile_id: output.profile_id.clone(),
                },
                output.volume_mode,
                output.fidelity,
                current.software_gain_db,
                &snapshot.volume_policy,
                snapshot.software_gain_db,
            )
        }
    }
    .map_err(GraphDiagnostic::from)?;
    let quantum = output.period_frames as usize;
    let float = matches!(
        request.intent.processing,
        GraphProcessingRequest::Float64 { .. }
    );
    let streaming = snapshot.source == Some(earph_core::control::SourceKind::HttpFlac)
        || request
            .intent
            .graph
            .nodes
            .iter()
            .any(|n| matches!(n.kind, NodeKind::Src { .. }));
    if !float
        && request.intent.graph.nodes.iter().any(|n| {
            matches!(
                n.kind,
                NodeKind::Peq { .. } | NodeKind::Convolution { .. } | NodeKind::Src { .. }
            )
        })
    {
        return Err(EngineError::new(
            ErrorCode::FidelityPolicyConflict,
            "integer routes cannot admit filter processing",
        )
        .into());
    }
    if float && output.fidelity == FidelityPolicy::StrictPreservation {
        return Err(EngineError::new(
            ErrorCode::FidelityPolicyConflict,
            "float graph processing conflicts with strict preservation",
        )
        .into());
    }
    let processing_input = PcmFormat::new(
        source.sample_rate_hz(),
        source.channels(),
        if float {
            PcmRepresentation::Float64
        } else {
            source.representation()
        },
    )
    .map_err(GraphDiagnostic::from)?;
    let processing_output = PcmFormat::new(
        native.sample_rate_hz(),
        native.channels(),
        if float {
            PcmRepresentation::Float64
        } else {
            native.representation()
        },
    )
    .map_err(GraphDiagnostic::from)?;
    let intent_bytes = intent_capacity(&request.intent)?;
    let metadata = METADATA_ALLOWANCE
        .checked_add(intent_bytes)
        .ok_or(RESOURCE)?;
    // Session-owned profile history can grow while compilation and receipt staging overlap.
    // Keep that shared allowance outside per-pipeline residency to avoid charging every pipeline.
    if snapshot.profile_storage_bytes > earph_core::profile_control::MAX_PROFILE_STORAGE_BYTES {
        return Err(RESOURCE.into());
    }
    let profile_retention = if snapshot.profile_storage_bytes == 0 {
        0
    } else {
        earph_core::profile_control::MAX_PROFILE_STORAGE_BYTES
            .checked_mul(2)
            .ok_or(RESOURCE)?
    };
    let host_input = if float {
        processing_input
            .storage_bytes(quantum as u64)
            .map_err(GraphDiagnostic::from)? as u64
    } else {
        0
    };
    let host_output = if float {
        processing_output
            .storage_bytes(quantum as u64)
            .map_err(GraphDiagnostic::from)? as u64
    } else {
        0
    };
    let native_period = if float {
        native
            .storage_bytes(quantum as u64)
            .map_err(GraphDiagnostic::from)? as u64
    } else {
        0
    };
    let native_period = if streaming {
        native_period.checked_mul(2).ok_or(RESOURCE)?
    } else {
        native_period
    };
    let stream_bridge = if streaming {
        Some(
            crate::stream_render::StreamRenderConfig {
                input_format: source,
                native_format: native,
                period_frames: quantum,
                queue_frames: output.buffer_frames as usize,
                epochs: request.binding.epochs,
                budget_bytes: LIMIT,
            }
            .bridge_resources(quantum)
            .map_err(GraphDiagnostic::from)?,
        )
    } else {
        None
    };
    let existing = retirement.accounting.resident.load(Ordering::Acquire);
    let current_backend_bytes = playback_backend
        .as_ref()
        .map_or(0, |b| b.audio_storage_bytes);
    let current_native = request.active_native_format.unwrap_or(source);
    // Both native wrappers retain their Rust-owned staging across stop while opening a replacement.
    let mut backend_audio_bytes =
        replacement_staging_bytes(output, current_backend_bytes, current_native, native)
            .ok_or(RESOURCE)?;
    if playback_backend
        .as_ref()
        .is_some_and(|b| b.measurement_boundary == "audio_unit_client_and_observed_device_formats")
    {
        // A newly capped profile or a different output rate may require AudioQueue's second PCM ring.
        backend_audio_bytes = backend_audio_bytes.checked_mul(2).ok_or(RESOURCE)?;
    }
    let backend_audio_peak_bytes = if native != current_native
        || output.backend == earph_core::control::OutputBackend::CoreAudio
    {
        // Core Audio suspension first reopens the old format before a target change.
        let overlapping = if output.backend == earph_core::control::OutputBackend::CoreAudio {
            current_backend_bytes.max(backend_audio_bytes)
        } else {
            backend_audio_bytes
        };
        current_backend_bytes
            .checked_add(overlapping)
            .ok_or(RESOURCE)?
    } else {
        backend_audio_bytes
    };
    let period_bytes = source
        .storage_bytes(quantum as u64)
        .map_err(GraphDiagnostic::from)? as u64;
    let existing_route_bytes = sum(&[
        period_bytes,
        sendspin.as_ref().map_or(0, |input| input.source_bytes),
    ])?;
    let asset_admission =
        assets::GraphAssets::inspect(&request.intent.graph).map_err(GraphDiagnostic::from)?;
    let asset_scratch = asset_admission.scratch_bytes();
    let bridge_bytes = match stream_bridge {
        Some(bridge) => bridge.bridge_bytes,
        None => sum(&[host_input, host_output, native_period])?,
    };
    let fixed = sum(&[
        existing,
        backend_audio_peak_bytes,
        existing_route_bytes,
        metadata,
        bridge_bytes,
        profile_retention,
        if streaming { 0 } else { PREPARATION_SCRATCH },
        asset_scratch,
    ])?;
    let engine_limit = crate::local_decode_budget::graph_allowance(
        LIMIT,
        snapshot.source == Some(earph_core::control::SourceKind::LocalFile),
    );
    let profile = request.profile_application.as_ref().map(|a| &a.latency);
    let preparation_room = |used| {
        graph_memory_remaining(
            used,
            engine_limit,
            profile.map(|p| p.max_preparation_bytes),
            PROFILE_PREPARATION,
        )
    };
    let resident_room = |used| {
        graph_memory_remaining(
            used,
            engine_limit,
            profile.map(|p| p.max_resident_bytes),
            PROFILE_RESIDENT,
        )
    };
    let steady_fixed = sum(&[
        backend_audio_bytes,
        existing_route_bytes,
        metadata,
        bridge_bytes,
    ])?;
    let preparation_allowance = preparation_room(fixed)?;
    let resident_allowance = resident_room(steady_fixed)?;
    let limits = GraphMemoryLimits {
        resident: resident_allowance,
        preparation: preparation_allowance,
    };
    let engine = GraphMemoryLimits {
        resident: engine_limit - steady_fixed,
        preparation: engine_limit - fixed,
    };
    let compiler_error = |failure| diagnostic(limits.explain(engine, failure));
    let kernel_allowance = limits.buffers();
    let resolved = asset_admission
        .resolve(asset_store, kernel_allowance, || {
            check().map_err(|e| e.error())
        })
        .map_err(|error| {
            let required =
                earph_dsp::RequiredGraphMemory::Resident(asset_admission.declared_bytes());
            GraphDiagnostic::from(limits.profile_error(engine, required).unwrap_or(error))
        })?;
    check()?;
    let latency_ceiling = request
        .profile_application
        .as_ref()
        .and_then(|a| a.latency.max_latency_frames);
    let context = CompileContext {
        input_format: processing_input,
        output_format: processing_output,
        quantum_frames: quantum,
        policy: if float {
            ProcessingPolicy::AllowProcessing
        } else {
            ProcessingPolicy::StrictPreservation
        },
        budget: GraphBudget {
            max_buffer_bytes: kernel_allowance,
            max_latency_frames: latency_ceiling.unwrap_or(u64::MAX),
            ..GraphBudget::default()
        },
    };
    if let Some(bridge) = stream_bridge {
        let plan = earph_dsp::compile_stream_with_admission(
            &request.intent.graph,
            &context,
            &resolved,
            earph_dsp::stream::StreamBudget {
                max_resident_bytes: kernel_allowance,
                max_preparation_bytes: preparation_allowance,
                ..earph_dsp::stream::StreamBudget::default()
            },
        )
        .map_err(compiler_error)?;
        check()?;
        check_src_latency(
            latency_ceiling,
            plan.transformations()
                .iter()
                .find_map(|change| match change {
                    earph_core::graph::Transformation::Src { node } => Some(node),
                    _ => None,
                }),
        )?;
        let resources = plan.resources();
        let aggregate_peak_bytes = sum(&[fixed, resources.preparation_peak_bytes])?;
        let pipeline_bytes = sum(&[metadata, bridge.bridge_bytes, resources.resident_bytes])?;
        preparation_room(aggregate_peak_bytes)?;
        resident_room(sum(&[steady_fixed, resources.resident_bytes])?)?;
        let bridge_remainder = bridge
            .bridge_bytes
            .checked_sub(sum(&[host_input, host_output, native_period])?)
            .ok_or(RESOURCE)?;
        let mut preview = prepared_preview(
            CompiledPreview {
                diagnostic_nodes: None,
                kernel_hash: plan.content_hash().into(),
                implementation_version: plan.implementation_version().into(),
                timing: earph_core::graph_control::GraphTiming::Streaming {
                    stages: plan.stage_metadata(),
                },
                preservation: PreservationDecision::ProcessFloat64,
                transformations: plan.transformations().to_vec(),
                bounds: plan.output_peak_bounds().to_vec(),
                resources: GraphResidentUsage {
                    backend_audio_bytes,
                    backend_audio_peak_bytes,
                    stream_bridge_bytes: sum(&[
                        resources.fifo_bytes,
                        resources.staging_bytes,
                        bridge_remainder,
                    ])?,
                    kernel_audio_bytes: resources.kernel_bytes,
                    host_input_bytes: host_input,
                    host_output_bytes: host_output,
                    native_period_bytes: native_period,
                    metadata_bytes: sum(&[metadata, resources.metadata_bytes])?,
                    pipeline_bytes,
                    aggregate_peak_bytes,
                },
            },
            request,
            snapshot,
            context,
            source,
            native,
            playback_backend,
        )?;
        check()?;
        if request.validate_only {
            return Ok(GraphSuccess {
                preview,
                pipeline: None,
            });
        }
        let render_peak = sum(&[resources.preparation_peak_bytes, bridge.bridge_bytes])?;
        let render = crate::stream_render::PreparedStreamRender::prepare(
            plan.into_stream_plan(),
            crate::stream_render::StreamRenderConfig {
                input_format: source,
                native_format: native,
                period_frames: quantum,
                queue_frames: output.buffer_frames as usize,
                epochs: request.binding.epochs,
                budget_bytes: render_peak,
            },
            source_cancel.clone(),
        )
        .map_err(GraphDiagnostic::from)?;
        if sum(&[render.resources().resident_bytes, metadata])? != pipeline_bytes
            || render.resources().preparation_peak_bytes != render_peak
        {
            return Err(RESOURCE.into());
        }
        if let earph_core::graph_control::GraphTiming::Streaming { stages } =
            &mut Arc::make_mut(&mut preview).timing
        {
            for (index, stage) in Arc::make_mut(stages).iter_mut().enumerate() {
                if let earph_core::graph_control::CompiledStreamStageKind::Src {
                    truncated_library_output_delay_frames,
                    ..
                } = &mut stage.kind
                {
                    let actual = render.stream().src_metadata(index).ok_or(RESOURCE)?;
                    *truncated_library_output_delay_frames =
                        Some(u64::try_from(actual.truncated_output_delay).map_err(|_| RESOURCE)?);
                }
            }
        }
        check()?;
        return retained_pipeline(
            preview,
            request,
            Mode::Streaming(Box::new(render)),
            retirement,
        );
    }
    let plan = earph_dsp::compile_with_asset_admission(&request.intent.graph, &context, &resolved)
        .map_err(compiler_error)?;
    check()?;
    if sendspin
        .as_ref()
        .is_some_and(|input| plan.latency_frames() > input.max_processing_delay_frames)
    {
        return Err(EngineError::new(
            ErrorCode::ResourceBudgetExceeded,
            "graph and device latency exceed the Sendspin server buffer",
        )
        .into());
    }
    if !float
        && (plan.preservation() != PreservationDecision::RetainInteger
            || !plan.transformations().is_empty())
    {
        return Err(EngineError::new(
            ErrorCode::FidelityPolicyConflict,
            "integer bypass requires strict integer preservation",
        )
        .into());
    }
    if !float
        && plan
            .schedule()
            .iter()
            .any(|node| matches!(node.kind(), NodeKind::Meter))
    {
        return Err(EngineError::new(
            ErrorCode::CapabilityUnsupported,
            "integer graph metering is not implemented",
        )
        .into());
    }
    let kernel_bytes = if float {
        plan.resources().buffer_bytes
    } else {
        0
    };
    let pipeline_bytes = sum(&[
        kernel_bytes,
        host_input,
        host_output,
        native_period,
        metadata,
    ])?;
    let aggregate_peak_bytes = sum(&[
        existing,
        backend_audio_peak_bytes,
        existing_route_bytes,
        pipeline_bytes,
        PREPARATION_SCRATCH,
        asset_scratch,
        profile_retention,
        plan.preparation_scratch_bytes(),
    ])?;
    preparation_room(aggregate_peak_bytes)?;
    resident_room(sum(&[
        backend_audio_bytes,
        existing_route_bytes,
        pipeline_bytes,
    ])?)?;
    let preview = prepared_preview(
        CompiledPreview {
            diagnostic_nodes: Some(plan.diagnostic_nodes().into()),
            kernel_hash: plan.content_hash().into(),
            implementation_version: plan.implementation_version().into(),
            timing: earph_core::graph_control::GraphTiming::SameRate {
                latency_frames: plan.latency_frames(),
                tail_frames: plan.tail_frames(),
                tail_policy: if plan.bounded_iir_truncation() {
                    earph_core::graph_control::GraphTailPolicy::BoundedIirTruncation
                } else {
                    earph_core::graph_control::GraphTailPolicy::AuthoredFiniteSupport
                },
                terminal_output_bounds: plan.terminal_output_bounds().to_vec(),
                node_tails: plan
                    .schedule()
                    .iter()
                    .filter(|n| {
                        matches!(
                            n.kind(),
                            NodeKind::Peq { .. } | NodeKind::Convolution { .. }
                        )
                    })
                    .map(|n| earph_core::graph_control::FilterTailObservation {
                        node: n.id().clone(),
                        channels: n.format().channels,
                        horizon_frames: n.tail_frames(),
                        terminal_output_bounds: n.terminal_output_bounds().to_vec(),
                    })
                    .collect(),
            },
            preservation: plan.preservation(),
            transformations: plan.transformations().to_vec(),
            resources: GraphResidentUsage {
                backend_audio_bytes,
                backend_audio_peak_bytes,
                stream_bridge_bytes: 0,
                kernel_audio_bytes: kernel_bytes,
                host_input_bytes: host_input,
                host_output_bytes: host_output,
                native_period_bytes: native_period,
                metadata_bytes: metadata,
                pipeline_bytes,
                aggregate_peak_bytes,
            },
            bounds: plan.output_peak_bounds().to_vec(),
        },
        request,
        snapshot,
        context,
        source,
        native,
        playback_backend,
    )?;
    check()?;
    if request.validate_only {
        return Ok(GraphSuccess {
            preview,
            pipeline: None,
        });
    }
    let mode = if float {
        let resources = RenderResources::required(&plan, native).map_err(render_diagnostic)?;
        if resources.audio_payload_bytes as u64
            != sum(&[kernel_bytes, host_input, host_output, native_period])?
        {
            return Err(RESOURCE.into());
        }
        Mode::Float64(Box::new(
            PreparedRender::prepare(
                plan,
                source,
                native,
                request.binding.epochs,
                MemoryBudget::new(resources.audio_payload_bytes).map_err(GraphDiagnostic::from)?,
            )
            .map_err(render_diagnostic)?,
        ))
    } else {
        Mode::Integer {
            _plan: Box::new(plan),
            epochs: request.binding.epochs,
        }
    };
    check()?;
    retained_pipeline(preview, request, mode, retirement)
}
fn retained_pipeline(
    preview: Arc<GraphPreview>,
    request: &GraphJobRequest,
    mode: Mode,
    retirement: &Arc<Retirement>,
) -> Result<GraphSuccess, GraphDiagnostic> {
    let value = Mutex::new(None);
    // Initialize any platform lock storage on preparation. Only the one publisher calls try_lock.
    drop(value.try_lock().expect("new graph retirement slot"));
    let handoff = Arc::new(ReturnSlot {
        value,
        thread: retirement.thread.clone(),
        accounting: retirement.accounting.clone(),
    });
    {
        let mut state = retirement
            .mailbox
            .state
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let slot = state
            .retired
            .iter_mut()
            .find(|slot| slot.is_none())
            .ok_or(BUSY)?;
        *slot = Some(handoff.clone());
    }
    let pipeline_bytes = preview.resources.pipeline_bytes;
    let payload = Box::new(Payload {
        sendspin: None,
        preview: preview.clone(),
        _intent: request.intent.clone(),
        mode,
    });
    retirement
        .accounting
        .resident
        .fetch_add(pipeline_bytes, Ordering::AcqRel);
    retirement.accounting.owners.fetch_add(1, Ordering::AcqRel);
    Ok(GraphSuccess {
        preview,
        pipeline: Some(PreparedPipeline {
            payload: Some(payload),
            handoff,
            candidate: true,
        }),
    })
}
fn requested_native_format(
    source: PcmFormat,
    output: &earph_core::control::OutputConfiguration,
    request: &GraphJobRequest,
    backend: Option<&earph_core::session::BackendObservation>,
) -> Result<PcmFormat, GraphDiagnostic> {
    // Both native adapters consume this integer PcmBlock format. SDK client
    // formats can differ, and remain explicit evidence in the semantic hash.
    let target = request
        .profile_application
        .as_ref()
        .and_then(|p| p.exact_pcm_target);
    let native = target.unwrap_or(source);
    let quantizer_target = match request.intent.processing {
        GraphProcessingRequest::Float64 {
            output_representation,
            ..
        } => output_representation,
        GraphProcessingRequest::IntegerBypass => None,
    };
    if quantizer_target
        .is_some_and(|width| width != native.representation() || width.integer_bounds().is_err())
    {
        return Err(EngineError::new(
            ErrorCode::FormatUnsupported,
            "graph quantizer sample representation differs from the selected native output",
        )
        .into());
    }
    if let Some(target) = target {
        if output.fidelity == FidelityPolicy::StrictPreservation && source != target {
            return Err(EngineError::new(
                ErrorCode::FidelityPolicyConflict,
                "strict preservation requires the exact PCM target to match the source",
            )
            .into());
        }
        if target.representation().integer_bounds().is_err() {
            return Err(EngineError::new(ErrorCode::FormatUnsupported,
                "the native output adapter cannot submit the exact PCM target sample representation").into());
        }
        if output.backend == earph_core::control::OutputBackend::CoreAudio
            && output.route == earph_core::control::OutputRoute::System
        {
            return Err(EngineError::new(
                ErrorCode::FormatUnsupported,
                "Core Audio System uses a Float32 client and cannot open this exact PCM representation",
            ).into());
        }
        let graph = &request.intent.graph;
        let port = graph
            .nodes
            .iter()
            .find(|node| node.id == graph.output)
            .ok_or(STALE)?
            .format;
        let mismatch = if port.sample_rate_hz != target.sample_rate_hz() {
            Some("authored graph output sample rate differs from the exact PCM target")
        } else if port.channels != target.channels() {
            Some("authored graph output channel layout differs from the exact PCM target")
        } else if (matches!(
            request.intent.processing,
            GraphProcessingRequest::IntegerBypass
        ) && port.precision != target.representation())
            || (source.representation() != target.representation()
                && quantizer_target != Some(target.representation()))
        {
            Some("authored graph output sample representation differs from the exact PCM target")
        } else {
            None
        };
        if let Some(message) = mismatch {
            return Err(EngineError::new(ErrorCode::FormatUnsupported, message).into());
        }
        // The present native observation can substantiate an unchanged adapter request.
        // An explicitly different graph output is negotiated during muted activation.
        if request.active_native_format.unwrap_or(source) == target {
            backend
                .ok_or(STALE)?
                .verify_exact_pcm_target(output.route, target)?;
        }
    }
    Ok(native)
}

fn playback_facts(
    snapshot: &SessionSnapshot,
) -> Result<(PcmFormat, Option<earph_core::session::BackendObservation>), GraphDiagnostic> {
    if snapshot.source == Some(earph_core::control::SourceKind::HttpFlac) {
        let playback = snapshot.observation.network().ok_or(STALE)?;
        Ok((playback.format, playback.backend.clone()))
    } else {
        let playback = snapshot.observation.pcm().ok_or(STALE)?;
        Ok((playback.format, playback.backend.clone()))
    }
}
fn prepared_preview(
    compiled: CompiledPreview,
    request: &GraphJobRequest,
    snapshot: &SessionSnapshot,
    context: CompileContext,
    source: PcmFormat,
    native: PcmFormat,
    playback_backend: Option<earph_core::session::BackendObservation>,
) -> Result<Arc<GraphPreview>, GraphDiagnostic> {
    let maximum = compiled.bounds.iter().copied().fold(1.0_f64, f64::max);
    let mut transformations: Vec<_> = compiled
        .transformations
        .into_iter()
        .map(|transformation| SignalTransformation::Kernel { transformation })
        .collect();
    if let GraphProcessingRequest::Float64 { quantization, .. } = request.intent.processing {
        transformations.insert(0, SignalTransformation::IntegerToFloat64);
        transformations.push(SignalTransformation::SoftwareVolume);
        transformations.push(SignalTransformation::Quantization {
            policy: quantization,
        });
    } else if snapshot.software_gain_zero
        || snapshot.software_gain_db != 0.0
        || snapshot.gain_ramp_frames != 0
    {
        transformations.push(SignalTransformation::SoftwareVolume);
    }
    if let Some(backend) = &playback_backend
        && request.active_native_format.unwrap_or(source) == native
        && backend.client_format.representation != ObservedStreamFormat::from(native).representation
    {
        transformations.push(SignalTransformation::BackendAdapterConversion {
            client_representation: backend.client_format.representation,
        });
    }
    let preview = Arc::new(GraphPreview {
        diagnostic_nodes: compiled.diagnostic_nodes,
        profile_application: request.profile_application.clone(),
        backend: playback_backend.clone(),
        graph_hash: activation_hash(
            &compiled.kernel_hash,
            context.quantum_frames,
            request,
            snapshot,
            source,
            native,
            playback_backend.as_ref(),
        )?,
        kernel_hash: compiled.kernel_hash,
        implementation_version: compiled.implementation_version,
        binding: request.binding.clone(),
        source_format: source,
        native_output_format: native,
        processing_input_format: context.input_format,
        processing_output_format: context.output_format,
        quantum_frames: context.quantum_frames,
        timing: compiled.timing,
        preservation: compiled.preservation,
        transformations,
        resources: compiled.resources,
        channel_peak_bounds: compiled.bounds,
        required_headroom_db: 20.0 * maximum.log10(),
        transition: GraphTransition::MutedRebuffer,
    });
    preview.validate().map_err(GraphDiagnostic::from)?;
    if !request.validate_only {
        preview
            .validate_headroom(
                snapshot.software_gain_db,
                snapshot.volume_policy.software_cap_db(),
            )
            .map_err(GraphDiagnostic::from)?;
    }
    Ok(preview)
}
pub(crate) fn check_src_latency(
    ceiling: Option<u64>,
    first_src: Option<&NodeId>,
) -> Result<(), GraphDiagnostic> {
    // SRC has per-stage timing, but no aggregate latency to compare to a profile ceiling.
    if ceiling.is_some()
        && let Some(node) = first_src
    {
        return Err(GraphDiagnostic {
            code: ErrorCode::CapabilityUnsupported,
            message: "aggregate SRC latency cannot satisfy a finite latency ceiling",
            node: Some(node.clone()),
            edge: None,
        });
    }
    Ok(())
}
pub(crate) const PROFILE_PREPARATION: EngineError = EngineError::new(
    ErrorCode::ResourceBudgetExceeded,
    "preparing the graph exceeds this profile's preparation memory limit",
);
const PROFILE_RESIDENT: EngineError = EngineError::new(
    ErrorCode::ResourceBudgetExceeded,
    "the graph exceeds this profile's resident memory limit",
);

#[derive(Clone, Copy)]
pub(crate) struct GraphMemoryLimits {
    pub resident: u64,
    pub preparation: u64,
}
impl GraphMemoryLimits {
    pub(crate) fn buffers(self) -> u64 {
        self.resident.min(self.preparation)
    }
    fn exceeded(self, required: earph_dsp::RequiredGraphMemory) -> Option<EngineError> {
        use earph_dsp::RequiredGraphMemory::{Preparation, Resident};
        match required {
            Preparation(n) | Resident(n) if n > self.preparation => Some(PROFILE_PREPARATION),
            Resident(n) if n > self.resident => Some(PROFILE_RESIDENT),
            _ => None,
        }
    }
    pub(crate) fn profile_error(
        self,
        engine: Self,
        required: earph_dsp::RequiredGraphMemory,
    ) -> Option<EngineError> {
        if engine.exceeded(required).is_some() {
            return None;
        }
        self.exceeded(required)
    }
    pub(crate) fn explain(
        self,
        engine: Self,
        failure: earph_dsp::GraphAdmissionError,
    ) -> GraphError {
        let mut diagnostic = *failure.diagnostic;
        if let Some(reason) = failure
            .required_memory
            .and_then(|n| self.profile_error(engine, n))
        {
            diagnostic.message = reason.message;
        }
        diagnostic
    }
}

/// Estimate the replacement adapter's staging from its current allocation and the native frame widths.
pub(crate) fn replacement_staging_bytes(
    config: &OutputConfiguration,
    current_bytes: u64,
    current: PcmFormat,
    replacement: PcmFormat,
) -> Option<u64> {
    if current == replacement {
        return Some(current_bytes);
    }
    let frame_bytes = |format: PcmFormat| {
        let width =
            if config.backend == OutputBackend::CoreAudio && config.route == OutputRoute::System {
                4 // AudioQueue consumes Float32 on this route.
            } else {
                format.representation().bytes()
            };
        (format.channels().count() * width) as u64
    };
    Some(
        current_bytes
            .checked_mul(frame_bytes(replacement))?
            .div_ceil(frame_bytes(current)),
    )
}

fn graph_memory_remaining(
    used: u64,
    engine_limit: u64,
    profile_limit: Option<u64>,
    profile_error: EngineError,
) -> Result<u64, EngineError> {
    let engine_room = engine_limit.checked_sub(used).ok_or(RESOURCE)?;
    let Some(profile_limit) = profile_limit else {
        return Ok(engine_room);
    };
    let profile_room = profile_limit.checked_sub(used).ok_or(profile_error)?;
    Ok(engine_room.min(profile_room))
}

fn sum(terms: &[u64]) -> Result<u64, GraphDiagnostic> {
    terms.iter().try_fold(0_u64, |total, value| {
        total.checked_add(*value).ok_or_else(|| RESOURCE.into())
    })
}
fn diagnostic(error: GraphError) -> GraphDiagnostic {
    GraphDiagnostic {
        code: error.code,
        message: error.message,
        node: error.node,
        edge: error.edge,
    }
}
fn render_diagnostic(error: RenderError) -> GraphDiagnostic {
    GraphDiagnostic {
        code: error.code,
        message: error.message,
        node: None,
        edge: None,
    }
}

fn intent_capacity(intent: &GraphIntent) -> Result<u64, GraphDiagnostic> {
    let graph = &intent.graph;
    // Reject excessive retained caller capacities before allocating a compiled plan.
    if graph.nodes.capacity() > 128 || graph.edges.capacity() > 256 {
        return Err(RESOURCE.into());
    }
    for node in &graph.nodes {
        if let NodeKind::Matrix { coefficients, .. } = &node.kind
            && coefficients.capacity() > 4
        {
            return Err(RESOURCE.into());
        }
    }
    sum(&[
        size_of::<GraphIntent>() as u64,
        u64::try_from(
            graph
                .retained_capacity_bytes()
                .map_err(GraphDiagnostic::from)?,
        )
        .map_err(|_| GraphDiagnostic::from(RESOURCE))?,
    ])
}
fn activation_hash(
    kernel_hash: &str,
    quantum_frames: usize,
    request: &GraphJobRequest,
    snapshot: &SessionSnapshot,
    source: PcmFormat,
    native: PcmFormat,
    playback_backend: Option<&earph_core::session::BackendObservation>,
) -> Result<String, GraphDiagnostic> {
    struct HashWriter(Sha256);
    impl Write for HashWriter {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0.update(bytes);
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let mut writer = HashWriter(Sha256::new());
    #[derive(serde::Serialize)]
    struct BackendIdentity<'a> {
        backend: &'a earph_core::control::OutputBackend,
        device_identity_sha256: &'a Option<earph_core::profiles::ProfileObjectHash>,
        client_format: &'a ObservedStreamFormat,
        device_format: &'a Option<ObservedStreamFormat>,
        measurement_boundary: &'static str,
        preservation: &'a earph_core::session::PreservationState,
    }
    // Storage affects admission, while these existing facts define route identity.
    let backend_identity = match snapshot.source {
        Some(earph_core::control::SourceKind::Sendspin) => playback_backend,
        _ => snapshot.observation.pcm().and_then(|p| p.backend.as_ref()),
    }
    .map(|b| BackendIdentity {
        backend: &b.backend,
        device_identity_sha256: &b.device_identity_sha256,
        client_format: &b.client_format,
        device_format: &b.device_format,
        measurement_boundary: b.measurement_boundary,
        preservation: &b.preservation,
    });
    // This tuple intentionally omits binding IDs, epochs, revision, clocks, and TTL.
    // Output device/profile IDs remain because they describe the selected route.
    serde_json::to_writer(
        &mut writer,
        &(
            "earph-activation/1",
            kernel_hash,
            source,
            native,
            quantum_frames,
            snapshot.output.as_ref(),
            backend_identity,
            request.intent.processing,
            &snapshot.volume_policy,
            snapshot.software_gain_db,
            snapshot.software_gain_zero,
            snapshot.gain_ramp_frames,
            snapshot.output_consented,
            true,
        ),
    )
    .map_err(|_| {
        GraphDiagnostic::from(EngineError::new(
            ErrorCode::GraphInvalid,
            "graph activation hash serialization failed",
        ))
    })?;
    if let Some(application) = &request.profile_application {
        serde_json::to_writer(&mut writer, &("earph-profile-activation/1", application))
            .map_err(|_| GraphDiagnostic::from(RESOURCE))?;
    }
    Ok(writer
        .0
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect())
}
