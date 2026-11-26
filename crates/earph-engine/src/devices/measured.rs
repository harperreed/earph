// ABOUTME: Verifies an operator-reviewed external digital capture against a device-bound reference.
// ABOUTME: Stores only measurements and digests and never opens audio endpoints or retains capture paths.
use super::*;
use earph_core::{audio::PcmFormat, profiles::ProfileObjectHash as Hash};
use serde_json::{Value, json};
use std::ffi::OsString;

const NAME: &str = "measured-device-evidence.json";
const INVALID_CAPTURE: EngineError = EngineError::new(
    ErrorCode::AssetInvalid,
    "capture or review differs from the device-bound digital reference",
);
const USAGE: &str = "measure-capture reference|preview|record --runtime DIR --binding OPENED_BINDING_SHA256 --format FORMAT_SHA256 --capture-point POINT [--wav NEW_WAV | --pcm CAPTURE_RAW [--reviewed-digital-loopback REVIEW_SHA256]]. The operator verifies the independent digital capture point and connection. These commands never start playback.";

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Ledger {
    schema_version: u8,
    records: Vec<MeasuredDeviceRecord>,
}
fn ledger(dir: &Path) -> Result<Ledger, EngineError> {
    let Some(bytes) = crate::runtime::read(&dir.join(NAME), evidence::MAX_BYTES)? else {
        return Ok(Ledger {
            schema_version: 1,
            records: vec![],
        });
    };
    let value: Ledger = serde_json::from_slice(&bytes).map_err(|_| INVALID_CAPTURE)?;
    if value.schema_version != 1
        || value.records.len() > evidence::MAX_RECORDS
        || value.records.iter().enumerate().any(|(i, r)| {
            !r.valid()
                || value.records[..i]
                    .iter()
                    .any(|p| p.review_sha256 == r.review_sha256)
        })
    {
        return Err(INVALID_CAPTURE);
    }
    Ok(value)
}

pub(super) fn compare(
    directory: &Path,
    job: &DeviceQueryJob,
    route: earph_core::control::OutputRoute,
    id: Hash,
) -> Result<DeviceRead, EngineError> {
    let endpoint = job.query.endpoint.as_ref().ok_or(INVALID_CAPTURE)?;
    let endpoint = DeviceEvidenceRecord::endpoint_digest(job.query.backend, endpoint);
    let record = ledger(directory)?.records.into_iter().find(|r| {
        let old = &r.binding.opened;
        r.review_sha256 == id
            && old.endpoint_sha256 == endpoint
            && old.backend == job.query.backend
            && old.route == route
    });
    let reason = if let Some(r) = &record {
        let expected = reference(&r.binding, r.binding.format()?);
        if Hash::digest(&expected) != r.reference_sha256 {
            return Err(INVALID_CAPTURE);
        }
        r.comparison_reason(opened::environment(), job.opened.as_deref())
    } else {
        EvidenceReason::NoRecord
    };
    Ok(DeviceRead::Measured(Box::new(MeasuredDeviceRead {
        freshness: reason.freshness(),
        reason,
        record,
    })))
}

fn external_path(directory: &Path, path: &Path) -> Result<PathBuf, EngineError> {
    if !path.is_absolute() {
        return Err(INVALID_CAPTURE);
    }
    let parent = path
        .parent()
        .ok_or(INVALID_CAPTURE)?
        .canonicalize()
        .map_err(|_| INVALID_CAPTURE)?;
    if parent.starts_with(directory) {
        return Err(EngineError::new(
            ErrorCode::AuthDenied,
            "reference and recording must stay outside the Earph runtime",
        ));
    }
    Ok(parent.join(path.file_name().ok_or(INVALID_CAPTURE)?))
}

fn reference(binding: &CaptureBinding, format: PcmFormat) -> Vec<u8> {
    let seed = binding.digest();
    let width = format.representation().bytes();
    let channels = format.channels().count();
    let mut payload = Vec::with_capacity(MEASUREMENT_FRAMES as usize * width * channels);
    for frame in 0..MEASUREMENT_FRAMES {
        let mut hash = Sha256::new();
        hash.update(seed.as_str());
        hash.update(frame.to_le_bytes());
        let bits = hash.finalize();
        for ch in 0..channels {
            let start = ch * 4;
            let sample = i32::from_le_bytes(bits[start..start + 4].try_into().unwrap())
                >> (32 - width * 8 + 10);
            payload.extend_from_slice(&sample.to_le_bytes()[..width]);
        }
    }
    payload
}

fn wav(format: PcmFormat, payload: &[u8]) -> Result<Vec<u8>, EngineError> {
    let channels = format.channels().count() as u16;
    let width = format.representation().bytes() as u16;
    let frame = channels * width;
    let rate = format.sample_rate_hz();
    let bytes_per_second = rate.checked_mul(u32::from(frame)).ok_or(INVALID_CAPTURE)?;
    let size = u32::try_from(payload.len()).map_err(|_| DEVICE_BUDGET)?;
    let mut out = Vec::with_capacity(payload.len() + 45);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + size + (size % 2)).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&channels.to_le_bytes());
    out.extend_from_slice(&rate.to_le_bytes());
    out.extend_from_slice(&bytes_per_second.to_le_bytes());
    out.extend_from_slice(&frame.to_le_bytes());
    out.extend_from_slice(&(width * 8).to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&size.to_le_bytes());
    out.extend_from_slice(payload);
    if size % 2 != 0 {
        out.push(0)
    }
    Ok(out)
}

// A digest binds approval to this recording revision without retaining its name or metadata.
fn file_revision(meta: &fs::Metadata) -> Hash {
    let facts = (
        meta.dev(),
        meta.ino(),
        meta.len(),
        meta.mtime(),
        meta.mtime_nsec(),
        meta.ctime(),
        meta.ctime_nsec(),
    );
    Hash::digest(
        &serde_json::to_vec(&("earph-capture-revision/1", facts)).expect("integer file metadata"),
    )
}

fn check_external_capture(path: &Path, expected: &[u8]) -> Result<(Hash, Hash), EngineError> {
    use rustix::fs::{Mode, OFlags, open};
    let prior = fs::symlink_metadata(path).map_err(|_| INVALID_CAPTURE)?;
    if !prior.is_file() || prior.nlink() != 1 || prior.len() != expected.len() as u64 {
        return Err(INVALID_CAPTURE);
    }
    let revision = file_revision(&prior);
    let file = File::from(
        open(
            path,
            OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
            Mode::empty(),
        )
        .map_err(|_| INVALID_CAPTURE)?,
    );
    let meta = file.metadata().map_err(|_| INVALID_CAPTURE)?;
    if !meta.is_file() || meta.nlink() != 1 || file_revision(&meta) != revision {
        return Err(INVALID_CAPTURE);
    }
    let mut bytes = Vec::with_capacity(expected.len() + 1);
    (&file)
        .take(expected.len() as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| INVALID_CAPTURE)?;
    let opened_after = file.metadata().map_err(|_| INVALID_CAPTURE)?;
    let after = fs::symlink_metadata(path).map_err(|_| INVALID_CAPTURE)?;
    if bytes != expected
        || opened_after.nlink() != 1
        || file_revision(&opened_after) != revision
        || !after.is_file()
        || after.nlink() != 1
        || file_revision(&after) != revision
    {
        return Err(INVALID_CAPTURE);
    }
    Ok((Hash::digest(&bytes), revision))
}

/// Runs a local operator action. The live owner has no command that accepts raw capture data or a self-reported pass.
pub fn command(args: &[OsString]) -> Result<Value, EngineError> {
    if args.len() == 1 && args[0] == "--help" {
        return Ok(json!({"usage":USAGE}));
    }
    let [
        mode,
        rt,
        dir,
        bs,
        binding_key,
        fmt,
        format_key,
        cp,
        point,
        file_arg,
        path,
        rest @ ..,
    ] = args
    else {
        return Err(EngineError::new(ErrorCode::AssetInvalid, USAGE));
    };
    if rt != "--runtime" || bs != "--binding" || fmt != "--format" || cp != "--capture-point" {
        return Err(INVALID_CAPTURE);
    }
    let review = match (mode.to_str(), file_arg.to_str(), rest) {
        (Some("reference"), Some("--wav"), []) | (Some("preview"), Some("--pcm"), []) => None,
        (Some("record"), Some("--pcm"), [flag, hash]) if flag == "--reviewed-digital-loopback" => {
            Some(
                hash.to_str()
                    .ok_or(INVALID_CAPTURE)?
                    .to_owned()
                    .try_into()?,
            )
        }
        _ => return Err(EngineError::new(ErrorCode::AssetInvalid, USAGE)),
    };
    let directory = crate::runtime::directory(Path::new(dir), false)?;
    let _lock = if review.is_some() {
        Some(
            crate::runtime::OwnerLock::try_acquire(crate::runtime::open_lock(
                &directory.join("owner.lock"),
            )?)
            .map_err(|error| match error {
                std::fs::TryLockError::Error(_) => crate::runtime::IO,
                std::fs::TryLockError::WouldBlock => EngineError::new(
                    ErrorCode::SourceBusy,
                    "stop the owner before recording a reviewed measurement",
                ),
            })?,
        )
    } else {
        None
    };
    let point = point.to_str().ok_or(INVALID_CAPTURE)?;
    validate_endpoint(point)?;
    let saved = opened::saved_open(
        &directory,
        binding_key
            .to_str()
            .ok_or(INVALID_CAPTURE)?
            .to_owned()
            .try_into()?,
        format_key
            .to_str()
            .ok_or(INVALID_CAPTURE)?
            .to_owned()
            .try_into()?,
    )?;
    let binding = CaptureBinding {
        method: CaptureMethod::ReviewedDigitalLoopbackV1,
        property: MeasuredProperty::DigitalPcmPayloadEquality,
        opened: saved,
        capture_point_sha256: Hash::digest(point.as_bytes()),
    };
    let format = binding.format()?;
    let native_backend = match binding.opened.backend {
        OutputBackend::Alsa => cfg!(target_os = "linux"),
        OutputBackend::CoreAudio => cfg!(target_os = "macos"),
    };
    if !native_backend || opened::environment() != Some(binding.opened.environment_sha256) {
        return Err(EngineError::new(
            ErrorCode::StaleSession,
            "saved opening does not match the current capture environment",
        ));
    }
    let path = external_path(&directory, Path::new(path))?;
    let expected = reference(&binding, format);
    let reference_sha256 = Hash::digest(&expected);
    if mode == "reference" {
        match fs::symlink_metadata(&path) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Ok(meta) if meta.is_file() && meta.nlink() == 1 => {}
            _ => return Err(INVALID_CAPTURE),
        }
        crate::runtime::publish_immutable_file(
            &path,
            &wav(format, &expected)?,
            &mut || Ok(()),
            &mut File::sync_all,
        )?;
        return Ok(
            json!({"status":"reference_created","binding":binding,"format":format,"frames":MEASUREMENT_FRAMES,"reference_sha256":reference_sha256}),
        );
    }
    let (capture_sha256, capture_revision_sha256) = check_external_capture(&path, &expected)?;
    let review_sha256 = MeasuredDeviceRecord::review(
        &binding,
        reference_sha256,
        capture_sha256,
        capture_revision_sha256,
    );
    let Some(approved): Option<Hash> = review else {
        return Ok(
            json!({"status":"awaiting_operator_review","binding":binding,"format":format,"frames":MEASUREMENT_FRAMES,
            "reference_sha256":reference_sha256,"capture_sha256":capture_sha256,"capture_revision_sha256":capture_revision_sha256,"review_sha256":review_sha256}),
        );
    };
    if approved != review_sha256 {
        return Err(INVALID_CAPTURE);
    }
    let mut ledger = ledger(&directory)?;
    if let Some(record) = ledger
        .records
        .iter()
        .find(|r| r.review_sha256 == review_sha256)
    {
        return Ok(json!({"status":"recorded","record":record}));
    }
    if ledger.records.len() == evidence::MAX_RECORDS {
        return Err(DEVICE_BUDGET);
    }
    let record = MeasuredDeviceRecord {
        level: DeviceEvidenceLevel::Measured,
        binding,
        frames: MEASUREMENT_FRAMES,
        reference_sha256,
        capture_sha256,
        capture_revision_sha256,
        review_sha256,
        reviewed_at_unix_ms: evidence::now_ms()?,
    };
    if !record.valid() {
        return Err(INVALID_CAPTURE);
    }
    ledger.records.push(record.clone());
    let bytes = serde_json::to_vec(&ledger).map_err(|_| INVALID_CAPTURE)?;
    if bytes.len() > evidence::MAX_BYTES {
        return Err(DEVICE_BUDGET);
    }
    crate::runtime::write_atomic(&directory, NAME, review_sha256.as_str(), &bytes)?;
    Ok(json!({"status":"recorded","record":record}))
}
