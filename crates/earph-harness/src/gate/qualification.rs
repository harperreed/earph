// ABOUTME: Checks the recorded execution and files behind a complete release claim.
// ABOUTME: Resolves artifact paths at the declaring record and lockfiles at the tested commit.
use crate::{read_bounded, sha256};
use serde_json::Value;
use std::{collections::BTreeSet, path::Path, process::Command};

const MAX_ARTIFACT_BYTES: usize = 64 * 1024 * 1024;

fn text(value: &Value) -> bool {
    value.as_str().is_some_and(|s| !s.trim().is_empty())
}

fn stated(value: &Value) -> bool {
    match value {
        Value::String(_) => text(value),
        Value::Array(values) => !values.is_empty() && values.iter().all(stated),
        Value::Object(values) => !values.is_empty() && values.values().any(stated),
        Value::Bool(_) | Value::Number(_) => true,
        Value::Null => false,
    }
}

fn hex(value: &str, lengths: &[usize]) -> bool {
    lengths.contains(&value.len()) && value.bytes().all(|b| b.is_ascii_hexdigit())
}

fn digest(value: &Value) -> bool {
    value.as_str().is_some_and(|s| hex(s, &[64]))
}

fn time_order(record: &Value) -> Option<bool> {
    let start = record["started_at"].as_str()?;
    let finish = record["finished_at"].as_str()?;
    if record["timestamp_unit"] == "unix_nanoseconds" {
        return Some(start.parse::<u128>().ok()? <= finish.parse::<u128>().ok()?);
    }
    Some(utc_time(start)? <= utc_time(finish)?)
}

// Calendar date and UTC time with an optional fractional second.
fn utc_time(s: &str) -> Option<([u32; 6], u32)> {
    let s = s.strip_suffix('Z').or_else(|| s.strip_suffix("+00:00"))?;
    let (date, clock) = s.split_once('T')?;
    let (seconds, fraction) = clock.split_once('.').unwrap_or((clock, ""));
    let number = |s: &str, width| {
        (s.len() == width && s.bytes().all(|b| b.is_ascii_digit()))
            .then(|| s.parse::<u32>().ok())
            .flatten()
    };
    let [year, month, day]: [&str; 3] = date.split('-').collect::<Vec<_>>().try_into().ok()?;
    let [hour, minute, second]: [&str; 3] =
        seconds.split(':').collect::<Vec<_>>().try_into().ok()?;
    let parts = [
        number(year, 4)?,
        number(month, 2)?,
        number(day, 2)?,
        number(hour, 2)?,
        number(minute, 2)?,
        number(second, 2)?,
    ];
    let [year, month, day, hour, minute, second] = parts;
    let leap = year.is_multiple_of(4) && (!year.is_multiple_of(100) || year.is_multiple_of(400));
    let days = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if leap => 29,
        2 => 28,
        _ => return None,
    };
    if !(1..=days).contains(&day)
        || hour > 23
        || minute > 59
        || second > 59
        || fraction.len() > 9
        || (clock.contains('.') && fraction.is_empty())
    {
        return None;
    }
    let nanos = if fraction.is_empty() {
        0
    } else {
        number(fraction, fraction.len())? * 10u32.pow(9 - fraction.len() as u32)
    };
    Some((parts, nanos))
}

fn source_commit(record: &Value) -> Option<&str> {
    record
        .get("commit")
        .or_else(|| record.get("source_commit"))?
        .as_str()
}

fn execution(record: &Value) -> Result<(), String> {
    if !source_commit(record).is_some_and(|v| hex(v, &[40, 64])) {
        return Err("missing or invalid commit".into());
    }
    for key in ["build_id", "dependency_lock_sha256"] {
        if !digest(&record[key]) {
            return Err(format!("missing or invalid {key}"));
        }
    }
    if !text(&record["harness_version"]) {
        return Err("missing harness_version".into());
    }
    for key in ["expected_result", "observed_result"] {
        if !stated(&record[key]) {
            return Err(format!("missing or empty {key}"));
        }
    }
    let result = &record["observed_result"];
    if result == false
        || result["pass"] == false
        || result["passed"] == false
        || matches!(
            result["status"].as_str(),
            Some("fail" | "failed" | "blocked" | "not_run" | "partial")
        )
    {
        return Err("observed_result reports an unsuccessful run".into());
    }
    if !text(&record["command"])
        && !record["command"]
            .as_array()
            .is_some_and(|a| !a.is_empty() && a.iter().all(text))
    {
        return Err("missing or empty test command".into());
    }
    if time_order(record) != Some(true) {
        return Err("missing or invalid execution timestamps".into());
    }
    let env = &record["environment"];
    for (key, alternate) in [
        ("os", "os"),
        ("architecture", "arch"),
        ("backend", "output"),
        ("device_identity", "output"),
    ] {
        if !text(&env[key]) && !text(&env[alternate]) {
            return Err(format!("missing environment.{key}"));
        }
    }
    if !text(&env["os_version"])
        && !env["os"].as_str().is_some_and(|s| {
            s.split_whitespace()
                .skip(1)
                .any(|part| part.starts_with(|c: char| c.is_ascii_digit()))
        })
    {
        return Err("missing environment.os_version".into());
    }
    if (env["physical_output"] == true || env["hardware_output"] == true)
        && (!text(&env["measurement_boundary"]) || !stated(&record["procedure"]))
    {
        return Err("missing physical measurement boundary or procedure".into());
    }
    let fixture = &record["fixture_sha256"];
    if !digest(fixture)
        && !fixture
            .as_array()
            .is_some_and(|a| !a.is_empty() && a.iter().all(digest))
    {
        return Err("missing or invalid fixture_sha256".into());
    }
    if record
        .get("graph_sha256")
        .is_none_or(|v| !v.is_null() && !digest(v))
    {
        return Err("missing or invalid graph_sha256".into());
    }
    Ok(())
}

fn locked_source(root: &Path, record: &Value) -> Result<(), String> {
    let commit = source_commit(record).ok_or("missing commit")?;
    let object = format!("{commit}:Cargo.lock");
    let git = |args: &[&str]| -> Result<Vec<u8>, String> {
        let result = Command::new("git")
            .arg("--no-replace-objects")
            .args(args)
            .current_dir(root)
            .output()
            .map_err(|_| "cannot read recorded Git source")?;
        result
            .status
            .success()
            .then_some(result.stdout)
            .ok_or_else(|| "cannot read Cargo.lock at recorded commit".into())
    };
    if git(&["cat-file", "-t", commit])? != b"commit\n" {
        return Err("source identity is not a commit".into());
    }
    let size = git(&["cat-file", "-s", &object])?;
    if !std::str::from_utf8(&size)
        .ok()
        .and_then(|n| n.trim().parse::<usize>().ok())
        .is_some_and(|len| len <= 2 * 1024 * 1024)
    {
        return Err("unreadable or excessive recorded lockfile".into());
    }
    if sha256(&git(&["cat-file", "blob", &object])?) != record["dependency_lock_sha256"] {
        return Err("Cargo.lock digest differs at recorded commit".into());
    }
    Ok(())
}

fn artifacts(root: &Path, file: &Path, record: &Value) -> Result<(), String> {
    let mut names = BTreeSet::new();
    let mut total = 0usize;
    let mut check = |path: &str, expected: &Value, bytes: Option<&Value>| -> Result<(), String> {
        if Path::new(path).is_absolute() || path.is_empty() || !digest(expected) {
            return Err(format!("invalid artifact reference: {path}"));
        }
        let resolved = file
            .parent()
            .unwrap_or(root)
            .join(path)
            .canonicalize()
            .map_err(|_| format!("missing artifact: {path}"))?;
        if !resolved.starts_with(root) || resolved == file || !names.insert(resolved.clone()) {
            return Err(format!(
                "escaping, self-referencing or duplicate artifact: {path}"
            ));
        }
        if names.len() > 512 {
            return Err("too many artifacts".into());
        }
        let data = read_bounded(&resolved, MAX_ARTIFACT_BYTES - total)
            .map_err(|reason| format!("{path}: {reason}"))?;
        total += data.len();
        if bytes.is_some_and(|n| n.as_u64() != Some(data.len() as u64))
            || *expected != sha256(&data)
        {
            return Err(format!("artifact size or hash mismatch: {path}"));
        }
        Ok(())
    };
    for key in ["artifacts", "linked_evidence"] {
        match record.get(key) {
            None => {}
            Some(Value::Array(entries)) => {
                for entry in entries {
                    let path = entry["path"].as_str().ok_or("missing artifact path")?;
                    check(path, &entry["sha256"], entry.get("bytes"))?;
                }
            }
            // Some earlier renders recorded an object mapping filenames to digests.
            Some(Value::Object(entries)) if key == "artifacts" => {
                for (path, hash) in entries {
                    check(path, hash, None)?;
                }
            }
            _ => return Err(format!("invalid {key} inventory")),
        }
    }
    if names.is_empty() {
        return Err("no artifact paths and hashes to verify".into());
    }
    Ok(())
}

pub(super) fn verify(root: &Path, file: &Path, record: &Value) -> Result<(), String> {
    execution(record)?;
    locked_source(root, record)?;
    if record["command"].as_array().is_some_and(|args| {
        args.first().is_some_and(|v| v == "earph-harness")
            && args.get(1).is_some_and(|v| v == "qualify")
    }) {
        crate::evidence::validate(
            record,
            file.parent().ok_or("missing qualification directory")?,
        )?;
    }
    artifacts(root, file, record)
}
