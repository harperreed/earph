// ABOUTME: Pins one owner discovery receipt and settles it without changing playback intent.
// ABOUTME: Admits bounded immutable results through the shared command replay history.
use super::*;
use crate::devices::*;

type Record = Arc<(CommandEnvelope, Receipt)>;
#[derive(Clone)]
struct Pending {
    job: DeviceQueryJob,
    exercise: Option<AlsaExercise>,
    record: Option<Record>,
}
#[derive(Clone, Default)]
pub(super) struct DeviceControl {
    backend: Option<OutputBackend>,
    pending: Option<Pending>,
}

impl Session {
    pub fn enable_device_discovery(&mut self, backend: OutputBackend) {
        self.devices.backend = Some(backend);
    }
    pub fn device_query_job(&self) -> Option<DeviceQueryJob> {
        self.devices.pending.as_ref().map(|p| p.job.clone())
    }
    pub fn device_query_exercise(&self, job: &DeviceQueryJob) -> Option<AlsaExercise> {
        self.devices
            .pending
            .as_ref()
            .filter(|pending| &pending.job == job)
            .and_then(|pending| pending.exercise)
    }
    pub(super) fn device_capabilities(&self) -> DeviceCapabilities {
        DeviceCapabilities::new(self.devices.backend.into_iter().collect())
    }
    pub(super) fn device_evidence_capabilities(&self) -> DeviceEvidenceCapabilities {
        DeviceEvidenceCapabilities {
            backends: self.devices.backend.into_iter().collect(),
            actions: [DeviceEvidenceAction::Record, DeviceEvidenceAction::Compare],
            level: DeviceEvidenceLevel::Advertised,
        }
    }
    pub(super) fn device_receipt(&self, request: &RequestId) -> Option<&Record> {
        self.devices
            .pending
            .as_ref()
            .filter(|p| &p.job.request_id == request)
            .and_then(|p| p.record.as_ref())
    }
    pub(super) fn retain_device_record(&mut self, record: Record) {
        if let Some(pending) = &mut self.devices.pending
            && pending.job.request_id == record.0.request_id
        {
            pending.record = Some(record);
        }
    }
    pub(super) fn current_opened_output(
        &self,
        query: &DeviceQuery,
        route: OutputRoute,
    ) -> Option<Arc<OpenedOutputObservation>> {
        let output = self.state.output.as_ref()?;
        if output.backend != query.backend
            || output.route != route
            || query.endpoint.as_deref() != Some(output.endpoint.as_str())
            || self.graph_activation().is_some()
        {
            return None;
        }
        let negotiation = OpenedNegotiation::capture(self.observed_profile_device().ok()?)?;
        let epochs = self.state.epochs;
        let device_epoch = self.state.device_epoch;
        let binding_sha256 = OpenedOutputObservation::binding(
            self.state.owner_id.as_ref()?,
            self.state.session_id.as_ref()?,
            epochs,
            device_epoch,
        );
        Some(Arc::new(OpenedOutputObservation {
            binding_sha256,
            epochs,
            device_epoch,
            negotiation,
        }))
    }
    pub(super) fn admit_device_query(
        &mut self,
        command: &CommandEnvelope,
    ) -> Result<ReceiptStatus, EngineError> {
        if command.owner_id.is_some() && command.owner_id != self.state.owner_id {
            return Err(STALE);
        }
        if self.state.shutdown_requested {
            return Err(STATE);
        }
        let action = match &command.payload {
            Command::DevicesEvidence { action, .. } => {
                let live = action.record_device_epoch().is_some()
                    || matches!(action, DeviceEvidenceAction::ObserveDriverGain { .. });
                if command.owner_id.is_none()
                    || (live
                        && (command.session_id.is_none()
                            || command.session_id != self.state.session_id))
                    || (!live && command.session_id.is_some())
                {
                    return Err(STALE);
                }
                if (live || *action == DeviceEvidenceAction::Record)
                    && command.expected_revision != Some(self.state.revision)
                {
                    return Err(EngineError::new(
                        ErrorCode::StaleRevision,
                        "refresh expected revision",
                    ));
                }
                Some(*action)
            }
            _ => None,
        };
        let query = match &command.payload {
            Command::DevicesList { backend } => DeviceQuery {
                backend: *backend,
                endpoint: None,
            },
            Command::DevicesInspect { backend, endpoint }
            | Command::DevicesEvidence {
                backend, endpoint, ..
            } => DeviceQuery {
                backend: *backend,
                endpoint: Some(endpoint.clone()),
            },
            _ => return Err(DEVICE_INVALID),
        };
        query.validate()?;
        if self.devices.backend != Some(query.backend) {
            return Err(EngineError::new(
                ErrorCode::CapabilityUnsupported,
                "owner has no configured discovery helper for this backend",
            ));
        }
        if self.devices.pending.is_some() {
            return Err(EngineError::new(
                ErrorCode::SourceBusy,
                "a device query is still active or retiring",
            ));
        }
        if let Some(DeviceEvidenceAction::ObserveDriverGain {
            expected_epochs,
            expected_device_epoch,
        }) = action
        {
            if expected_epochs != self.state.epochs
                || expected_device_epoch != self.state.device_epoch
            {
                return Err(STALE);
            }
            let selected = self.state.output.as_ref().ok_or(DEVICE_INVALID)?;
            if selected.backend != query.backend
                || query.endpoint.as_deref() != Some(selected.endpoint.as_str())
            {
                return Err(STALE);
            }
            if selected.backend != OutputBackend::Alsa
                || selected.route != crate::control::OutputRoute::DirectHardware
            {
                return Err(EngineError::new(
                    ErrorCode::CapabilityUnsupported,
                    "driver gain readback requires a direct ALSA PCM",
                ));
            }
        }
        let opened = action
            .and_then(DeviceEvidenceAction::opened_route)
            .and_then(|route| self.current_opened_output(&query, route));
        if matches!(action, Some(DeviceEvidenceAction::ObserveDriverGain { .. }))
            && opened.is_none()
        {
            return Err(EngineError::new(
                ErrorCode::DeviceUnavailable,
                "driver gain requires a current open local PCM",
            ));
        }
        let exercised = action.is_some_and(DeviceEvidenceAction::exercised);
        if exercised && query.backend != OutputBackend::Alsa {
            return Err(EngineError::new(
                ErrorCode::CapabilityUnsupported,
                "exercised evidence requires an ALSA client progress observation",
            ));
        }
        let exercise = if exercised
            && self.state.transport == TransportState::Playing
            && self.state.output_consented
            && !self.state.muted
        {
            opened
                .as_deref()
                .zip(self.state.observation.pcm())
                .and_then(|(output, pcm)| {
                    AlsaExercise::capture(
                        output,
                        pcm.submitted_frames,
                        pcm.consumed_frames,
                        pcm.consumption_basis,
                        pcm.load.underruns,
                    )
                })
        } else {
            None
        };
        if let Some(epoch) = action.and_then(DeviceEvidenceAction::record_device_epoch) {
            if epoch != self.state.device_epoch {
                return Err(STALE);
            }
            if opened.is_none() || (exercised && exercise.is_none()) {
                return Err(EngineError::new(
                    ErrorCode::DeviceUnavailable,
                    "selected local PCM output lacks the required native observation",
                ));
            }
        }
        loop {
            let retained: usize = self
                .receipts
                .iter()
                .filter_map(|record| match &record.1.result {
                    Some(QueryResult::DeviceDriverGain(_)) => Some(size_of::<DeviceDriverGain>()),
                    Some(QueryResult::Devices(result)) => Some(result.retained_bytes),
                    Some(QueryResult::DeviceEvidence(_)) => Some(size_of::<DeviceEvidenceRead>()),
                    Some(QueryResult::MeasuredDeviceEvidence(_)) => {
                        Some(size_of::<MeasuredDeviceRead>())
                    }
                    Some(QueryResult::OpenedDeviceEvidence(_)) => {
                        Some(size_of::<OpenedDeviceRead>())
                    }
                    Some(QueryResult::ExercisedDeviceEvidence(_)) => {
                        Some(size_of::<ExercisedDeviceRead>())
                    }
                    _ => None,
                })
                .sum();
            if retained
                .checked_add(MAX_DEVICE_RESULT_BYTES)
                .is_some_and(|bytes| bytes <= MAX_RETAINED_DEVICE_BYTES)
            {
                break;
            }
            let index = self
                .receipts
                .iter()
                .position(|record| {
                    matches!(
                        record.1.result,
                        Some(
                            QueryResult::Devices(_)
                                | QueryResult::DeviceDriverGain(_)
                                | QueryResult::DeviceEvidence(_)
                                | QueryResult::MeasuredDeviceEvidence(_)
                                | QueryResult::OpenedDeviceEvidence(_)
                                | QueryResult::ExercisedDeviceEvidence(_)
                        )
                    )
                })
                .ok_or(DEVICE_BUDGET)?;
            self.receipts.remove(index);
        }
        self.devices.pending = Some(Pending {
            job: DeviceQueryJob {
                request_id: command.request_id.clone(),
                owner_id: self.state.owner_id.clone().ok_or(STALE)?,
                query,
                evidence_action: action,
                opened,
            },
            exercise,
            record: None,
        });
        Ok(ReceiptStatus::Accepted)
    }
    pub fn complete_device_query(
        &mut self,
        job: &DeviceQueryJob,
        now_ns: u64,
        observation: DeviceObservation,
    ) -> Result<(), EngineError> {
        let pending = self.devices.pending.as_ref().ok_or(STALE)?;
        if pending.job != *job || self.state.owner_id.as_ref() != Some(&job.owner_id) {
            return Err(STALE);
        }
        let retained = observation.retained_capacity_bytes(&job.query)?;
        let result = DeviceQueryResult {
            owner_id: job.owner_id.clone(),
            backend: job.query.backend,
            completed_monotonic_ns: now_ns,
            read_boundary: job.query.backend.into(),
            retained_bytes: retained - size_of::<DeviceObservation>()
                + size_of::<DeviceQueryResult>()
                + job.owner_id.capacity_bytes(),
            observation,
        };
        if result.retained_bytes > MAX_DEVICE_RESULT_BYTES {
            return Err(DEVICE_BUDGET);
        }
        let (status, error) = match &result.observation {
            DeviceObservation::Failed { error, .. } => (
                if error.code == ErrorCode::OperationCancelled {
                    ReceiptStatus::Cancelled
                } else {
                    ReceiptStatus::Failed
                },
                Some(EngineError::new(
                    error.code,
                    "read-only device query failed",
                )),
            ),
            _ => (ReceiptStatus::Applied, None),
        };
        self.settle_device_read(job, status, error, QueryResult::Devices(Arc::new(result)))
    }

    pub fn complete_driver_gain(
        &mut self,
        job: &DeviceQueryJob,
        gain: Option<DriverGainLevels>,
        now_ns: u64,
    ) -> Result<(), EngineError> {
        if !matches!(
            job.evidence_action,
            Some(DeviceEvidenceAction::ObserveDriverGain { .. })
        ) {
            return Err(DEVICE_INVALID);
        }
        if self.state.shutdown_requested {
            return Err(STALE);
        }
        let opened = job.opened.as_deref().ok_or(STALE)?;
        if self
            .current_opened_output(&job.query, crate::control::OutputRoute::DirectHardware)
            .as_deref()
            != Some(opened)
        {
            return Err(STALE);
        }
        let endpoint = job.query.endpoint.as_deref().ok_or(DEVICE_INVALID)?;
        let result = DeviceDriverGain {
            endpoint_sha256: DeviceEvidenceRecord::endpoint_digest(job.query.backend, endpoint),
            binding_sha256: opened.binding_sha256,
            epochs: opened.epochs,
            device_epoch: opened.device_epoch,
            read_boundary: DriverGainBoundary::AlsaUsbMixer,
            completed_monotonic_ns: now_ns,
            gain,
        };
        self.settle_device_read(
            job,
            ReceiptStatus::Applied,
            None,
            QueryResult::DeviceDriverGain(Arc::new(result)),
        )
    }

    pub fn complete_device_evidence(
        &mut self,
        job: &DeviceQueryJob,
        read: DeviceEvidenceRead,
    ) -> Result<(), EngineError> {
        let action = job.evidence_action.ok_or(DEVICE_INVALID)?;
        let endpoint = job.query.endpoint.as_deref().ok_or(DEVICE_INVALID)?;
        if !read.matches_query(action, job.query.backend, endpoint) {
            return Err(DEVICE_INVALID);
        }
        self.settle_device_read(
            job,
            ReceiptStatus::Applied,
            None,
            QueryResult::DeviceEvidence(Arc::new(read)),
        )
    }
    pub fn complete_opened_device_evidence(
        &mut self,
        job: &DeviceQueryJob,
        read: OpenedDeviceRead,
    ) -> Result<(), EngineError> {
        let envelope = &self
            .devices
            .pending
            .as_ref()
            .and_then(|p| p.record.as_ref())
            .ok_or(STALE)?
            .0;
        let action = job.evidence_action.ok_or(DEVICE_INVALID)?;
        if !read.matches_admission(action, job.opened.as_deref())
            || !read.matches_query(
                action,
                job.query.backend,
                job.query.endpoint.as_deref().ok_or(DEVICE_INVALID)?,
                Some(&job.owner_id),
                envelope.session_id.as_ref(),
            )
        {
            return Err(DEVICE_INVALID);
        }
        self.settle_device_read(
            job,
            ReceiptStatus::Applied,
            None,
            QueryResult::OpenedDeviceEvidence(Arc::new(read)),
        )
    }
    pub fn complete_measured_device_evidence(
        &mut self,
        job: &DeviceQueryJob,
        mut read: MeasuredDeviceRead,
    ) -> Result<(), EngineError> {
        if !read.matches(job) {
            return Err(DEVICE_INVALID);
        }
        if read.reason == EvidenceReason::MeasurementMatches {
            let record = read.record.as_ref().ok_or(DEVICE_INVALID)?;
            let opened = &record.binding.opened;
            let live = self.current_opened_output(&job.query, opened.route);
            read.reason =
                record.comparison_reason(Some(opened.environment_sha256), live.as_deref());
            read.freshness = read.reason.freshness();
        }
        self.settle_device_read(
            job,
            ReceiptStatus::Applied,
            None,
            QueryResult::MeasuredDeviceEvidence(Arc::new(read)),
        )
    }
    pub fn complete_exercised_device_evidence(
        &mut self,
        job: &DeviceQueryJob,
        read: ExercisedDeviceRead,
    ) -> Result<(), EngineError> {
        let pending = self
            .devices
            .pending
            .as_ref()
            .and_then(|p| p.record.as_ref())
            .ok_or(STALE)?;
        let action = job.evidence_action.ok_or(DEVICE_INVALID)?;
        if !read.matches_exercise_admission(
            action,
            job.opened.as_deref(),
            self.device_query_exercise(job),
        ) || !read.matches_exercise_query(
            action,
            job.query.backend,
            job.query.endpoint.as_deref().ok_or(DEVICE_INVALID)?,
            Some(&job.owner_id),
            pending.0.session_id.as_ref(),
        ) {
            return Err(DEVICE_INVALID);
        }
        self.settle_device_read(
            job,
            ReceiptStatus::Applied,
            None,
            QueryResult::ExercisedDeviceEvidence(Arc::new(read)),
        )
    }
    fn settle_device_read(
        &mut self,
        job: &DeviceQueryJob,
        status: ReceiptStatus,
        error: Option<EngineError>,
        result: QueryResult,
    ) -> Result<(), EngineError> {
        let pending = self.devices.pending.as_ref().ok_or(STALE)?;
        if pending.job != *job || self.state.owner_id.as_ref() != Some(&job.owner_id) {
            return Err(STALE);
        }
        let prior = pending.record.as_ref().ok_or(STALE)?;
        let mut updated = (**prior).clone();
        updated.1.status = status;
        updated.1.error = error;
        updated.1.result = Some(result);
        let updated = Arc::new(updated);
        if let Some(slot) = self
            .receipts
            .iter_mut()
            .find(|record| Arc::ptr_eq(record, prior))
        {
            *slot = updated;
        } else {
            if self.receipts.len() == self.limits.receipts {
                self.receipts.pop_front();
            }
            self.receipts.push_back(updated);
        }
        self.devices.pending = None;
        Ok(())
    }
    pub fn fail_device_query(
        &mut self,
        job: &DeviceQueryJob,
        now_ns: u64,
        error: EngineError,
    ) -> Result<(), EngineError> {
        self.complete_device_query(
            job,
            now_ns,
            DeviceObservation::Failed {
                error: error.into(),
                cleanup_confirmed: true,
            },
        )
    }
}
