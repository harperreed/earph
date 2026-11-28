// ABOUTME: Describes the built-in public graph playback test and its observed digital result.
// ABOUTME: Validates the result against the fixed fixture independently of the listener's live signal path.
use super::*;
use crate::{profiles::ProfileObjectHash, provenance::RunningBuildProvenance};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PublicGraphFixture {
    BranchImpulseV1,
}

/// A literal replay command for the public fixture. The caller cannot supply shell text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum PublicGraphReplay {
    #[serde(
        rename = "earph-engine render-graph --playback-test branch-impulse-v1 --output earph-graph-test"
    )]
    BranchImpulseV1,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GraphTestOutcome {
    Passed,
    Mismatch,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GraphPlaybackTestResult {
    pub schema_version: u32,
    pub fixture: PublicGraphFixture,
    pub replay_command: PublicGraphReplay,
    pub fixture_sha256: ProfileObjectHash,
    pub compiled_graph_sha256: ProfileObjectHash,
    pub producer_build: std::sync::Arc<RunningBuildProvenance>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub producer_environment: Option<DiagnosticEnvironment>,
    pub fixture_frames: u64,
    pub output_frames: u64,
    pub capture_sha256: ProfileObjectHash,
    pub outcome: GraphTestOutcome,
}
impl GraphPlaybackTestResult {
    pub fn observed_outcome(&self) -> GraphTestOutcome {
        if self.fixture_frames == 8
            && self.output_frames == 11
            && self.compiled_graph_sha256.as_str()
                == "a86cff3c968c2bba328062faf3e7f285cc2c1122e05bcaffbde0bdd74abe80d3"
            && self.capture_sha256.as_str()
                == "fdf728c12b2f5852464fd43431f9ecf998c84ed7b07490e567c77cc9c590945b"
        {
            GraphTestOutcome::Passed
        } else {
            GraphTestOutcome::Mismatch
        }
    }
    pub fn validate(&self) -> Result<(), EngineError> {
        self.producer_build.validate_for_engine()?;
        if self.schema_version != 1
            || self.producer_environment.is_some_and(|env| !env.valid())
            || self.fixture_sha256.as_str()
                != "fe97f1729dd54f7d2c9be8f346717a7d4300520e8550a0de8ad30d589358699a"
            || self.outcome != self.observed_outcome()
        {
            return Err(INVALID);
        }
        Ok(())
    }
}
