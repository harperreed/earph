// ABOUTME: Runs the offline engine qualification tools.
// ABOUTME: Reports structured outcomes without opening physical audio devices.
use earph_core::{
    EngineError, ErrorCode,
    audio::MemoryBudget,
    diagnostics::{PlaybackTestKind, PlaybackTestOutcome, PlaybackTestResult},
    ids::Epochs,
    profiles::ProfileObjectHash,
};
use earph_harness::package::install::{self, Action};
use earph_harness::render::{self, FaultSchedule, RenderRequest};
use earph_harness::{
    atomic_json, catalog, evidence, fixture, gate, inventory, package, read_bounded, sbom,
};
use serde_json::{Value, json};
use std::{env, fs, path::Path, process::ExitCode};
#[cfg(test)]
#[path = "../tests/support/mod.rs"]
mod test_support;

struct CliFailure {
    code: ErrorCode,
    message: String,
}
impl From<String> for CliFailure {
    fn from(message: String) -> Self {
        Self {
            code: ErrorCode::AssetInvalid,
            message,
        }
    }
}
impl From<&str> for CliFailure {
    fn from(message: &str) -> Self {
        message.to_string().into()
    }
}
impl From<EngineError> for CliFailure {
    fn from(error: EngineError) -> Self {
        Self {
            code: error.code,
            message: error.message.to_string(),
        }
    }
}

fn render_file(
    path: &str,
    block_frames: &str,
    directory: &str,
    faults: Option<&str>,
) -> Result<Value, CliFailure> {
    let (manifest, input) = fixture::load_fixture(Path::new(path))?;
    let block_frames = block_frames
        .parse()
        .map_err(|_| "invalid block frame count")?;
    let faults: FaultSchedule = if let Some(path) = faults {
        serde_json::from_slice(&read_bounded(Path::new(path), 64 * 1024)?)
            .map_err(|_| "invalid fault schedule")?
    } else {
        FaultSchedule::default()
    };
    fs::create_dir(directory).map_err(|_| "capture destination must be a new directory")?;
    let fixture_frames = manifest.spec.frames;
    let schedule_bytes = serde_json::to_vec(&faults).map_err(|_| "cannot encode fault schedule")?;
    let result = render::render_pcm(
        RenderRequest {
            fixture: manifest.spec,
            block_frames,
            budget: MemoryBudget::default(),
            epochs: Epochs::default(),
            faults,
        },
        input,
    );
    let (report, error) = match result {
        Ok(report) => (report, None),
        Err(failure) => (*failure.report, Some(failure.error)),
    };
    persist_render(
        Path::new(directory),
        &report,
        manifest.payload_sha256.try_into()?,
        fixture_frames,
        block_frames,
        ProfileObjectHash::digest(&schedule_bytes),
    )?;
    if let Some(error) = error {
        return Err(error.into());
    }
    Ok(
        json!({"status":"pass","output_frames":report.output_frames,"payload_sha256":report.payload_sha256}),
    )
}

fn persist_render(
    directory: &Path,
    report: &render::RenderReport,
    fixture_sha256: ProfileObjectHash,
    fixture_frames: u64,
    block_frames: usize,
    fault_schedule_sha256: ProfileObjectHash,
) -> Result<(), CliFailure> {
    let provenance = earph_harness::build_provenance();
    let test = PlaybackTestResult {
        schema_version: 1,
        kind: PlaybackTestKind::OfflinePcmRender,
        harness_inputs_sha256: serde_json::from_value(provenance["source_inputs_sha256"].clone())
            .map_err(|_| "missing harness source digest")?,
        fixture_sha256,
        fault_schedule_sha256,
        format: report.requested_format,
        block_frames: block_frames as u64,
        fixture_frames,
        decoded_frames: report.decoded_frames,
        output_frames: report.output_frames,
        capture_sha256: report.payload_sha256.clone().try_into()?,
        outcome: report.error.map_or(PlaybackTestOutcome::Passed, |error| {
            PlaybackTestOutcome::Failed(error.code)
        }),
    };
    test.validate()?;

    fs::write(directory.join("capture.pcm"), report.capture_bytes())
        .map_err(|_| "cannot write capture")?;
    fs::write(
        directory.join("capture.sha256"),
        format!("{}\n", report.payload_sha256),
    )
    .map_err(|_| "cannot write capture hash")?;
    atomic_json(&directory.join("playback-test.json"), &test)?;
    atomic_json(&directory.join("report.json"), report)?;
    Ok(())
}

/// Parses one installation command. Each file-level step goes to standard error as it starts.
fn installation(command: &str, arguments: &[&str]) -> Result<Value, CliFailure> {
    let (mut package, mut prefix) = (None, None);
    let mut options = install::Options {
        dry_run: false,
        stop_owner: false,
        runtime: None,
    };
    let mut rest = arguments.iter();
    while let Some(flag) = rest.next() {
        match *flag {
            "--dry-run" => options.dry_run = true,
            "--stop-owner" => options.stop_owner = true,
            "--package" | "--prefix" | "--runtime" => {
                let value = rest
                    .next()
                    .ok_or("a path must follow the flag; use --help")?;
                let value = Some(Path::new(*value));
                match *flag {
                    "--package" => package = value,
                    "--prefix" => prefix = value,
                    _ => options.runtime = value,
                }
            }
            _ => return Err("unsupported installation flag; use --help".into()),
        }
    }
    let prefix = prefix.ok_or("--prefix DIR is required; use --help")?;
    let action = match (command, package) {
        ("package-install", Some(package)) => Action::Install(package),
        ("package-upgrade", Some(package)) => Action::Upgrade(package),
        ("package-rollback", None) => Action::Rollback,
        ("package-uninstall", None) => Action::Uninstall,
        ("package-recover", None) => Action::Recover,
        _ => return Err("only install and upgrade take --package DIR; use --help".into()),
    };
    Ok(install::run(action, prefix, &options, &mut |step| {
        eprintln!("{step}")
    })?)
}

fn run(args: &[String]) -> Result<Value, CliFailure> {
    match args
        .iter()
        .map(String::as_str)
        .collect::<Vec<_>>()
        .as_slice()
    {
        ["build-info"] => Ok(earph_harness::build_provenance()),
        ["package-build", "--request", request, "--output", output] => {
            package::build(
                &package::load_request(Path::new(request))?,
                Path::new(output),
            )?;
            Ok(
                json!({"status":"pass","package":output,"release":"unreleased-development-candidate","physical_output":false}),
            )
        }
        ["package-verify", "--package", output] => {
            package::verify(Path::new(output))?;
            Ok(
                json!({"status":"pass","package":output,"authenticated":false,"physical_output":false}),
            )
        }
        [
            command @ ("package-install" | "package-upgrade" | "package-rollback"
            | "package-uninstall" | "package-recover"),
            arguments @ ..,
        ] => installation(command, arguments),
        ["qualify", "--output", directory] => {
            let record = evidence::qualify(Path::new(directory))?;
            Ok(
                json!({"status":"pass","evidence_id":record["evidence_id"],"observed_result":record["observed_result"]}),
            )
        }
        ["evidence-check", "--record", path] => {
            let path = Path::new(path);
            let record = serde_json::from_slice(&read_bounded(path, 2 * 1024 * 1024)?)
                .map_err(|_| "invalid evidence document")?;
            evidence::validate(&record, path.parent().unwrap_or_else(|| Path::new(".")))?;
            Ok(json!({"status":"pass"}))
        }
        [
            "render",
            "--fixture",
            path,
            "--block-frames",
            frames,
            "--output",
            directory,
        ] => render_file(path, frames, directory, None),
        [
            "render",
            "--fixture",
            path,
            "--block-frames",
            frames,
            "--output",
            directory,
            "--faults",
            faults,
        ] => render_file(path, frames, directory, Some(faults)),
        ["fixtures", "--output", directory] => {
            let bundle = fixture::write_bundle(Path::new(directory))?;
            Ok(json!({"status":"pass","fixtures":bundle.fixtures.len()}))
        }
        ["catalog-check", "--catalog", path] => {
            let summary =
                catalog::validate_catalog(&read_bounded(Path::new(path), 2 * 1024 * 1024)?)?;
            Ok(serde_json::to_value(summary).map_err(|e| e.to_string())?)
        }
        [
            command @ ("release-gate" | "evidence-index-check"),
            "--catalog",
            catalog,
            "--index",
            index,
        ] => {
            // Index paths start at the repository root, which is the working directory.
            let catalog = read_bounded(Path::new(catalog), 2 * 1024 * 1024)?;
            let index = read_bounded(Path::new(index), 2 * 1024 * 1024)?;
            if *command == "evidence-index-check" {
                let (records, links) = gate::index_coverage(Path::new("."), &catalog, &index)?;
                return Ok(json!({"status":"pass","records":records,"links":links}));
            }
            let report = gate::evaluate(Path::new("."), &catalog, &index)?;
            eprint!("{}", report.summary_text());
            Ok(serde_json::to_value(report).map_err(|e| e.to_string())?)
        }
        ["dependency-check", "--inventory", path] => {
            let value = serde_json::from_slice(&read_bounded(Path::new(path), 2 * 1024 * 1024)?)
                .map_err(|e| e.to_string())?;
            inventory::validate(&value)?;
            Ok(json!({"status":"pass"}))
        }
        [
            "dependency-lock",
            "--output",
            path,
            "--notices",
            notices_path,
        ] => {
            let (value, notices) = inventory::snapshot()?;
            fs::write(
                path,
                serde_json::to_vec_pretty(&value).map_err(|e| e.to_string())?,
            )
            .map_err(|_| "cannot write inventory")?;
            fs::write(notices_path, notices).map_err(|_| "cannot write notices")?;
            Ok(json!({"status":"pass"}))
        }
        ["sbom", "--output", path] => {
            let bom = serde_json::to_vec_pretty(&sbom::snapshot()?).map_err(|e| e.to_string())?;
            fs::write(path, bom).map_err(|_| "cannot write bill of materials")?;
            Ok(json!({"status":"pass","format":"CycloneDX 1.6 JSON"}))
        }
        ["sbom-check", "--sbom", path] => {
            let value = serde_json::from_slice(&read_bounded(Path::new(path), 2 * 1024 * 1024)?)
                .map_err(|e| e.to_string())?;
            sbom::validate(&value)?;
            Ok(json!({"status":"pass"}))
        }
        ["--help"] => Ok(
            json!({"commands":["build-info","package-build --request PATH --output DIR","package-verify --package DIR","package-install --package DIR --prefix DIR [--dry-run] [--stop-owner] [--runtime DIR]","package-upgrade --package DIR --prefix DIR [--dry-run] [--stop-owner] [--runtime DIR]","package-rollback --prefix DIR [--dry-run] [--stop-owner] [--runtime DIR]","package-uninstall --prefix DIR [--dry-run] [--stop-owner] [--runtime DIR]","package-recover --prefix DIR [--dry-run]","catalog-check --catalog PATH","evidence-index-check --catalog PATH --index PATH","release-gate --catalog PATH --index PATH","dependency-check --inventory PATH","dependency-lock --output PATH --notices PATH","sbom --output PATH","sbom-check --sbom PATH","fixtures --output DIR","render --fixture PATH --block-frames N --output DIR [--faults PATH]","qualify --output DIR","evidence-check --record PATH"],"physical_output":false}),
        ),
        _ => Err("unsupported command or arguments; use --help".into()),
    }
}

fn main() -> ExitCode {
    match run(&env::args().skip(1).collect::<Vec<_>>()) {
        Ok(value) => {
            println!("{value}");
            // Only the release gate reports a verdict; an unready release exits 1, a broken input exits 2.
            if value["release_ready"] == false {
                ExitCode::from(1)
            } else {
                ExitCode::SUCCESS
            }
        }
        Err(error) => {
            println!(
                "{}",
                json!({"status":"fail","error":{"code":error.code,"message":error.message}})
            );
            ExitCode::from(2)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn incomplete_artifact_write_cannot_publish_a_passing_render_report() {
        let report = render::render(RenderRequest {
            fixture: fixture::qualification_specs().pop().unwrap(),
            block_frames: 64,
            budget: MemoryBudget::default(),
            epochs: Epochs::default(),
            faults: FaultSchedule::default(),
        })
        .unwrap();
        for blocked in ["capture.sha256", "playback-test.json"] {
            let directory = test_support::TestDir::new();
            fs::create_dir(directory.0.join(blocked)).unwrap();
            assert!(
                persist_render(
                    &directory.0,
                    &report,
                    report.payload_sha256.clone().try_into().unwrap(),
                    report.output_frames,
                    64,
                    ProfileObjectHash::digest(
                        &serde_json::to_vec(&FaultSchedule::default()).unwrap()
                    )
                )
                .is_err(),
                "{blocked}"
            );
            assert!(!directory.0.join("report.json").exists());
            assert!(directory.0.join("capture.pcm").is_file());
        }
    }
}
