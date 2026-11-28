// ABOUTME: Runs the public branch-alignment playback test through the offline file renderer.
// ABOUTME: Saves a typed shareable result only after observing the complete digital capture.
use super::*;
use earph_core::{
    diagnostics::{
        DiagnosticEnvironment, GraphPlaybackTestResult, GraphTestOutcome, PublicGraphFixture,
        PublicGraphReplay,
    },
    profiles::ProfileObjectHash,
};

const IMPULSE: &[u8] = include_bytes!("../../../docs/evidence/dsp/offline-20261124/impulse.wav");
const GRAPH: &[u8] =
    include_bytes!("../../../docs/evidence/dsp/offline-20261124/branch-merge.graph.json");

pub fn run_public_graph_test(output: &Path) -> Result<GraphPlaybackTestResult, EngineError> {
    let options = RenderGraphOptions {
        graph: GRAPH,
        inputs: vec![IMPULSE],
        output: output.to_owned(),
        runtime: None,
        sample_format: PcmRepresentation::Signed16,
        gain_db: 0.0,
        ramp_frames: 0,
        quantum_frames: 64,
    };
    let report = render_sources(
        &options,
        |bytes| decode_graph(bytes),
        |bytes, epochs| LocalFile::from_embedded(bytes, epochs),
    );
    if report.status != "pass" {
        return Err(match report.error {
            Some(OfflineRenderError::Engine { error, .. }) => error,
            _ => EngineError::new(
                ErrorCode::OutputFault,
                "public graph playback test did not complete",
            ),
        });
    }
    let mut result = GraphPlaybackTestResult {
        schema_version: 1,
        fixture: PublicGraphFixture::BranchImpulseV1,
        replay_command: PublicGraphReplay::BranchImpulseV1,
        fixture_sha256: ProfileObjectHash::digest(IMPULSE),
        compiled_graph_sha256: report.graph_hash.ok_or(IO)?.try_into()?,
        producer_build: crate::build_provenance(),
        producer_environment: Some(DiagnosticEnvironment::of_this_binary(
            crate::host_os_release(),
        )),
        fixture_frames: report.source_frames,
        output_frames: report.capture_frames.ok_or(IO)?,
        capture_sha256: report.capture_sha256.ok_or(IO)?.try_into()?,
        outcome: GraphTestOutcome::Mismatch,
    };
    result.outcome = result.observed_outcome();
    result.validate()?;
    let mut file = OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(output.join("playback-test.json"))
        .map_err(|_| IO)?;
    write_json_report(&result, &mut file)?;
    file.sync_all()
        .and_then(|_| File::open(output)?.sync_all())
        .map_err(|_| IO)?;
    Ok(result)
}
