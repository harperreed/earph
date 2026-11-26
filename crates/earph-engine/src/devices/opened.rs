// ABOUTME: Persists bounded native negotiation receipts independently of advertised endpoint hints.
// ABOUTME: Compares an immutable observation captured by the owner without calling native discovery.
use super::*;

const OPENED: &str = "opened-device-evidence.json";
const EXERCISED: &str = "exercised-device-evidence.json";

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Ledger {
    schema_version: u8,
    records: Vec<NativeRecord>,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(untagged)]
enum NativeRecord {
    Exercised(ExercisedDeviceRecord),
    Opened(OpenedDeviceRecord),
}
impl NativeRecord {
    fn device(&self) -> &OpenedDeviceRecord {
        match self {
            Self::Opened(r) => r,
            Self::Exercised(r) => &r.device,
        }
    }
    fn valid_for(&self, level: DeviceEvidenceLevel) -> bool {
        match self {
            Self::Opened(r) => level == DeviceEvidenceLevel::Opened && r.valid(),
            Self::Exercised(r) => level == DeviceEvidenceLevel::Exercised && r.valid(),
        }
    }
}
fn result(
    exercised: bool,
    reason: EvidenceReason,
    record: Option<NativeRecord>,
) -> Result<DeviceRead, EngineError> {
    let freshness = reason.freshness();
    if exercised {
        let record = match record {
            Some(NativeRecord::Exercised(record)) => Some(record),
            None => None,
            _ => return Err(INVALID),
        };
        Ok(DeviceRead::Exercised(Box::new(ExercisedDeviceRead {
            freshness,
            reason,
            record,
        })))
    } else {
        let record = match record {
            Some(NativeRecord::Opened(record)) => Some(record),
            None => None,
            _ => return Err(INVALID),
        };
        Ok(DeviceRead::Opened(Box::new(OpenedDeviceRead {
            freshness,
            reason,
            record,
        })))
    }
}

pub(super) fn inspect(
    directory: &Path,
    job: &DeviceQueryJob,
    exercise: Option<AlsaExercise>,
) -> Result<DeviceRead, EngineError> {
    let action = job.evidence_action.ok_or(INVALID)?;
    let route = action.opened_route().ok_or(INVALID)?;
    let (name, level, matching) = if action.exercised() {
        (
            EXERCISED,
            DeviceEvidenceLevel::Exercised,
            EvidenceReason::ExerciseMatches,
        )
    } else {
        (
            OPENED,
            DeviceEvidenceLevel::Opened,
            EvidenceReason::NegotiationMatches,
        )
    };
    let endpoint = job.query.endpoint.as_deref().ok_or(INVALID)?;
    let key = DeviceEvidenceRecord::endpoint_digest(job.query.backend, endpoint);
    let current = job.opened.as_deref();
    let format = match action {
        DeviceEvidenceAction::RecordOpened { .. }
        | DeviceEvidenceAction::RecordExercised { .. } => {
            current.ok_or(INVALID)?.negotiation.format_digest()
        }
        DeviceEvidenceAction::CompareOpened { format_sha256, .. }
        | DeviceEvidenceAction::CompareExercised { format_sha256, .. } => format_sha256,
        _ => return Err(INVALID),
    };
    let mut ledger = match crate::runtime::read(&directory.join(name), evidence::MAX_BYTES)? {
        Some(bytes) => serde_json::from_slice::<Ledger>(&bytes).map_err(|_| INVALID)?,
        None => Ledger {
            schema_version: 1,
            records: Vec::new(),
        },
    };
    let key_of = |r: &NativeRecord| {
        let d = r.device();
        (d.endpoint_sha256, d.route, d.format_sha256)
    };
    if ledger.schema_version != 1
        || ledger.records.len() > evidence::MAX_RECORDS
        || ledger.records.iter().enumerate().any(|(i, r)| {
            !r.valid_for(level)
                || ledger.records[..i]
                    .iter()
                    .any(|prior| key_of(r) == key_of(prior))
        })
    {
        return Err(INVALID);
    }
    let index = ledger
        .records
        .iter()
        .position(|r| key_of(r) == (key, route, format));
    // The owner produced the negotiation. Embedded hosts can configure a separate discovery executable.
    let environment = crate::build_provenance()
        .record
        .as_ref()
        .and_then(|producer| {
            let producer = serde_json::to_vec(producer).ok()?;
            evidence::environment(&producer)
        });
    if matches!(
        action,
        DeviceEvidenceAction::CompareOpened { .. } | DeviceEvidenceAction::CompareExercised { .. }
    ) {
        let record = index.map(|i| ledger.records[i].clone());
        let reason = match (&record, environment, current) {
            (None, _, _) => EvidenceReason::NoRecord,
            (Some(r), Some(env), _) if r.device().environment_sha256 != env => {
                EvidenceReason::EnvironmentChanged
            }
            (Some(r), Some(_), Some(live)) if live.negotiation.format_digest() == format => {
                if live.negotiation != r.device().observation.negotiation {
                    EvidenceReason::NegotiationChanged
                } else if matches!(r, NativeRecord::Exercised(e) if !e.matches_live(live, exercise))
                {
                    EvidenceReason::IncompleteObservation
                } else {
                    matching
                }
            }
            _ => EvidenceReason::IncompleteObservation,
        };
        return result(action.exercised(), reason, record);
    }
    let device = OpenedDeviceRecord {
        level: DeviceEvidenceLevel::Opened,
        backend: job.query.backend,
        endpoint_sha256: key,
        route,
        format_sha256: format,
        environment_sha256: environment.ok_or(EngineError::new(
            ErrorCode::DeviceUnavailable,
            "opened evidence requires the owner build and backend environment",
        ))?,
        observed_at_unix_ms: evidence::now_ms()?,
        observation: current.ok_or(INVALID)?.clone(),
    };
    let record = if action.exercised() {
        NativeRecord::Exercised(ExercisedDeviceRecord {
            level,
            device,
            exercise: exercise.ok_or(INVALID)?,
        })
    } else {
        NativeRecord::Opened(device)
    };
    if !record.valid_for(level) {
        return Err(INVALID);
    }
    match index {
        Some(i) => ledger.records[i] = record.clone(),
        None if ledger.records.len() < evidence::MAX_RECORDS => ledger.records.push(record.clone()),
        None => return Err(DEVICE_BUDGET),
    }
    let bytes = serde_json::to_vec(&ledger).map_err(|_| INVALID)?;
    if bytes.len() > evidence::MAX_BYTES {
        return Err(DEVICE_BUDGET);
    }
    crate::runtime::write_atomic(directory, name, job.owner_id.as_str(), &bytes)?;
    result(action.exercised(), matching, Some(record))
}
