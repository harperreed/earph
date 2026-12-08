// ABOUTME: Retains bounded private receipts from explicit non-emitting device inspections.
// ABOUTME: Compares only advertised properties and environment information that the owner observed.
use super::*;
use earph_core::profiles::ProfileObjectHash;
use std::time::{SystemTime, UNIX_EPOCH};

const NAME: &str = "device-evidence.json";
pub(super) const MAX_RECORDS: usize = 64;
pub(super) const MAX_BYTES: usize = 64 * 1024;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Ledger {
    schema_version: u8,
    records: Vec<DeviceEvidenceRecord>,
}

fn system_file(path: &str) -> Option<ProfileObjectHash> {
    let mut bytes = Vec::new();
    File::open(path)
        .ok()?
        .take(MAX_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    (!bytes.is_empty() && bytes.len() <= MAX_BYTES).then(|| ProfileObjectHash::digest(&bytes))
}

// The ALSA version is a library query. Fixed system files contain version information only.
pub(super) fn environment(producer: &[u8]) -> Option<ProfileObjectHash> {
    #[cfg(target_os = "linux")]
    let versions = (
        system_file("/proc/sys/kernel/osrelease")?,
        earph_alsa::library_version(),
    );
    #[cfg(target_os = "macos")]
    let versions = (
        system_file("/System/Library/CoreServices/SystemVersion.plist")?,
        system_file("/System/Library/Frameworks/CoreAudio.framework/Resources/Info.plist")?,
    );
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    {
        Some(ProfileObjectHash::digest(
            &serde_json::to_vec(&(
                std::env::consts::OS,
                std::env::consts::ARCH,
                versions,
                producer,
            ))
            .ok()?,
        ))
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    None
}

fn properties_hash(
    advertisement: &DeviceSummary,
    properties: Option<&DeviceProperties>,
) -> Result<ProfileObjectHash, EngineError> {
    // Native object IDs and hog-owner PIDs change between opens. They are not capability evidence.
    let properties = properties.map(|p| {
        let streams: Vec<_> = p
            .output_streams
            .iter()
            .map(|s| {
                (
                    &s.physical,
                    &s.virtual_format,
                    s.physical_settable,
                    s.virtual_settable,
                    &s.available_physical,
                    &s.available_virtual,
                )
            })
            .collect();
        (
            p.alive,
            p.nominal_rate_hz,
            p.nominal_rate_settable,
            p.buffer_frames,
            &p.buffer_frame_range,
            p.hog_mode_settable,
            streams,
        )
    });
    let bytes = serde_json::to_vec(&(advertisement, properties)).map_err(|_| INVALID)?;
    Ok(ProfileObjectHash::digest(&bytes))
}

pub(super) fn inspect(
    directory: &Path,
    helper: &[u8; 32],
    job: &DeviceQueryJob,
    action: DeviceEvidenceAction,
    observation: &DeviceObservation,
) -> Result<DeviceEvidenceRead, EngineError> {
    let clock = now_ms()?;
    apply(
        directory,
        job,
        action,
        observation,
        environment(helper),
        clock,
    )
}

pub(super) fn now_ms() -> Result<u64, EngineError> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|d| u64::try_from(d.as_millis()).ok())
        .ok_or(IO)
}

fn apply(
    directory: &Path,
    job: &DeviceQueryJob,
    action: DeviceEvidenceAction,
    observation: &DeviceObservation,
    environment: Option<ProfileObjectHash>,
    now_ms: u64,
) -> Result<DeviceEvidenceRead, EngineError> {
    let endpoint = job.query.endpoint.as_ref().ok_or(INVALID)?;
    let key = DeviceEvidenceRecord::endpoint_digest(job.query.backend, endpoint);
    let mut ledger = match crate::runtime::read(&directory.join(NAME), MAX_BYTES)? {
        Some(bytes) => serde_json::from_slice::<Ledger>(&bytes).map_err(|_| INVALID)?,
        None => Ledger {
            schema_version: 1,
            records: Vec::new(),
        },
    };
    if ledger.schema_version != 1
        || ledger.records.len() > MAX_RECORDS
        || ledger.records.iter().enumerate().any(|(i, r)| {
            r.level != DeviceEvidenceLevel::Advertised
                || r.read_boundary != DeviceReadBoundary::from(r.backend)
                || ledger.records[..i]
                    .iter()
                    .any(|other| other.endpoint_sha256 == r.endpoint_sha256)
        })
    {
        return Err(INVALID);
    }
    let index = ledger.records.iter().position(|r| r.endpoint_sha256 == key);
    let previous = index.map(|i| ledger.records[i].clone());
    let view = |reason: EvidenceReason| DeviceEvidenceRead {
        freshness: reason.freshness(),
        reason,
        record: previous.clone(),
    };
    let DeviceObservation::Inspection {
        advertisement,
        current_properties,
        complete,
        ..
    } = observation
    else {
        return Err(INVALID);
    };
    if !*complete || environment.is_none() {
        return match action {
            DeviceEvidenceAction::Compare => Ok(view(EvidenceReason::IncompleteObservation)),
            DeviceEvidenceAction::Record => Err(EngineError::new(
                ErrorCode::DeviceUnavailable,
                "complete advertisement and environment required",
            )),
            _ => Err(INVALID),
        };
    }
    let Some(advertisement) = advertisement else {
        return match action {
            DeviceEvidenceAction::Compare if previous.is_some() => {
                Ok(view(EvidenceReason::EndpointNoLongerAdvertised))
            }
            DeviceEvidenceAction::Compare => Ok(view(EvidenceReason::NoRecord)),
            DeviceEvidenceAction::Record => Err(EngineError::new(
                ErrorCode::DeviceUnavailable,
                "endpoint is not advertised",
            )),
            _ => Err(INVALID),
        };
    };
    let environment = environment.ok_or(INVALID)?;
    let observed = properties_hash(advertisement, current_properties.as_deref())?;
    if action == DeviceEvidenceAction::Compare {
        return Ok(match &previous {
            None => view(EvidenceReason::NoRecord),
            Some(r) if r.environment_sha256 != environment => {
                view(EvidenceReason::EnvironmentChanged)
            }
            Some(r) if r.observation_sha256 != observed => {
                view(EvidenceReason::AdvertisementChanged)
            }
            Some(_) => view(EvidenceReason::AdvertisementMatches),
        });
    }
    let record = DeviceEvidenceRecord {
        level: DeviceEvidenceLevel::Advertised,
        backend: job.query.backend,
        read_boundary: job.query.backend.into(),
        endpoint_sha256: key,
        observation_sha256: observed,
        environment_sha256: environment,
        observed_at_unix_ms: now_ms,
    };
    match index {
        Some(i) => ledger.records[i] = record.clone(),
        None if ledger.records.len() < MAX_RECORDS => ledger.records.push(record.clone()),
        None => return Err(DEVICE_BUDGET),
    }
    let bytes = serde_json::to_vec(&ledger).map_err(|_| INVALID)?;
    if bytes.len() > MAX_BYTES {
        return Err(DEVICE_BUDGET);
    }
    crate::runtime::write_atomic(directory, NAME, job.owner_id.as_str(), &bytes)?;
    Ok(DeviceEvidenceRead {
        freshness: EvidenceFreshness::Current,
        reason: EvidenceReason::AdvertisementMatches,
        record: Some(record),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use earph_core::ids::{OwnerId, RequestId};
    use std::os::unix::fs::DirBuilderExt;

    fn job(endpoint: &str) -> DeviceQueryJob {
        DeviceQueryJob {
            owner_id: OwnerId::new("owner").unwrap(),
            request_id: RequestId::new("inspect").unwrap(),
            query: DeviceQuery {
                backend: OutputBackend::Alsa,
                endpoint: Some(endpoint.into()),
            },
            evidence_action: Some(DeviceEvidenceAction::Record),
            opened: None,
        }
    }
    fn observation(endpoint: &str) -> DeviceObservation {
        DeviceObservation::Inspection {
            endpoint: endpoint.into(),
            advertisement: Some(DeviceSummary::advertised(
                OutputBackend::Alsa,
                endpoint.into(),
                None,
                None,
                None,
            )),
            current_properties: None,
            complete: true,
            failures: Vec::new(),
        }
    }
    fn directory() -> PathBuf {
        let suffix = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = earph_test::directory()
            .join(format!("earph-capability-{}-{suffix}", std::process::id()));
        fs::DirBuilder::new().mode(0o700).create(&dir).unwrap();
        dir
    }

    #[test]
    fn comparison_preserves_the_saved_record_for_stale_and_unknown_observations() {
        let dir = directory();
        let job = job("selected");
        let observation = observation("selected");
        let env = Some(ProfileObjectHash::digest(b"environment one"));
        let one = apply(
            &dir,
            &job,
            DeviceEvidenceAction::Record,
            &observation,
            env,
            11,
        )
        .unwrap();
        let compare = |observation, env| {
            apply(
                &dir,
                &job,
                DeviceEvidenceAction::Compare,
                observation,
                env,
                12,
            )
            .unwrap()
        };
        let changed = compare(
            &observation,
            Some(ProfileObjectHash::digest(b"environment two")),
        );
        assert_eq!(changed.freshness, EvidenceFreshness::Stale);
        assert_eq!(changed.reason, EvidenceReason::EnvironmentChanged);
        assert_eq!(changed.record, one.record);
        assert_eq!(
            compare(&observation, None).freshness,
            EvidenceFreshness::Unknown
        );
        let mut partial = observation.clone();
        let DeviceObservation::Inspection {
            complete, failures, ..
        } = &mut partial
        else {
            unreachable!()
        };
        *complete = false;
        failures.push(DeviceQueryError::from(IO));
        assert_eq!(compare(&partial, env).freshness, EvidenceFreshness::Unknown);
        assert!(apply(&dir, &job, DeviceEvidenceAction::Record, &partial, env, 12).is_err());
        let mut absent = observation.clone();
        let DeviceObservation::Inspection { advertisement, .. } = &mut absent else {
            unreachable!()
        };
        *advertisement = None;
        assert_eq!(
            compare(&absent, env).reason,
            EvidenceReason::EndpointNoLongerAdvertised
        );
        assert_eq!(compare(&observation, env), one);
    }

    #[test]
    fn storage_limit_preserves_existing_evidence_and_refuses_oversized_documents() {
        let dir = directory();
        let env = Some(ProfileObjectHash::digest(b"environment"));
        for idx in 0..MAX_RECORDS {
            let endpoint = format!("endpoint-{idx}");
            apply(
                &dir,
                &job(&endpoint),
                DeviceEvidenceAction::Record,
                &observation(&endpoint),
                env,
                1,
            )
            .unwrap();
        }
        let prior = fs::read(dir.join(NAME)).unwrap();
        let full = apply(
            &dir,
            &job("overflow"),
            DeviceEvidenceAction::Record,
            &observation("overflow"),
            env,
            1,
        );
        assert_eq!(full.unwrap_err().code, ErrorCode::ResourceBudgetExceeded);
        assert_eq!(fs::read(dir.join(NAME)).unwrap(), prior);
        apply(
            &dir,
            &job("endpoint-0"),
            DeviceEvidenceAction::Record,
            &observation("endpoint-0"),
            env,
            2,
        )
        .unwrap();
        fs::write(dir.join(NAME), vec![b' '; MAX_BYTES + 1]).unwrap();
        let oversized = apply(
            &dir,
            &job("endpoint-0"),
            DeviceEvidenceAction::Compare,
            &observation("endpoint-0"),
            env,
            3,
        );
        assert_eq!(
            oversized.unwrap_err().code,
            ErrorCode::ResourceBudgetExceeded
        );
    }
}
