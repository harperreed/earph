// ABOUTME: Validates exact immutable redacted preview bytes and honest evidence coverage.
// ABOUTME: Binds a digest to one safe owner cut without granting export or output authority.
use super::*;
use crate::{profiles::ProfileObjectHash, provenance::RunningBuildProvenance};
use sha2::{Digest, Sha256};
use std::sync::Arc;

pub const MAX_PREVIEW_BYTES: usize = 512 * 1024;
pub const MAX_PREVIEW_METADATA_BYTES: usize = 64 * 1024;
pub const MAX_DIAGNOSTIC_RETAINED_BYTES: usize = 8 * 1024 * 1024;
pub const DIAGNOSTIC_CANDIDATE_LIFETIME_NS: u64 = 30_000_000_000;
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlaybackTestKind {
    OfflinePcmRender,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlaybackTestOutcome {
    Passed,
    Failed(ErrorCode),
}
/// A caller-supplied result from an offline fixture render. It carries no file names or audio.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlaybackTestResult {
    pub schema_version: u32,
    pub kind: PlaybackTestKind,
    pub harness_inputs_sha256: ProfileObjectHash,
    pub fixture_sha256: ProfileObjectHash,
    pub fault_schedule_sha256: ProfileObjectHash,
    pub format: PcmFormat,
    pub block_frames: u64,
    pub fixture_frames: u64,
    pub decoded_frames: u64,
    pub output_frames: u64,
    pub capture_sha256: ProfileObjectHash,
    pub outcome: PlaybackTestOutcome,
}
impl PlaybackTestResult {
    pub fn validate(&self) -> Result<(), EngineError> {
        if self.schema_version != 1
            || self.output_frames > self.decoded_frames
            || self.decoded_frames > self.fixture_frames
            || (self.outcome == PlaybackTestOutcome::Passed
                && (self.block_frames == 0
                    || self.output_frames != self.fixture_frames
                    || self.capture_sha256 != self.fixture_sha256))
        {
            return Err(INVALID);
        }
        self.format.representation().integer_bounds()?;
        Ok(())
    }
}
/// One explicitly selected offline result. Both payloads reject fields outside their schema.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum ReviewedPlaybackTest {
    Pcm(PlaybackTestResult),
    Graph(GraphPlaybackTestResult),
}
impl ReviewedPlaybackTest {
    pub fn validate(&self) -> Result<(), EngineError> {
        match self {
            Self::Pcm(test) => test.validate(),
            Self::Graph(test) => test.validate(),
        }
    }
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TestInventory {
    NotAttached,
    ReviewedOfflineRender(Box<ReviewedPlaybackTest>),
}
impl TestInventory {
    pub fn playback_test(&self) -> Option<&ReviewedPlaybackTest> {
        match self {
            Self::NotAttached => None,
            Self::ReviewedOfflineRender(result) => Some(result),
        }
    }
    pub(super) fn validate(&self) -> Result<(), EngineError> {
        if let Some(result) = self.playback_test() {
            result.validate()?;
        }
        Ok(())
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReproductionCoverage {
    Incomplete,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MissingEvidence {
    PrivateMedia,
    AuthoredSettings,
    TestArtifacts,
    RuntimeExecutableIdentity,
    ExecutionCheckout,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OmittedCategory {
    Credentials,
    Serials,
    PrivatePaths,
    AuthoredIdentifiers,
    AuthoredText,
    Audio,
    ErrorsAndLogs,
    RouteFingerprints,
}
pub const DIAGNOSTIC_OMISSIONS: [OmittedCategory; 8] = [
    OmittedCategory::Credentials,
    OmittedCategory::Serials,
    OmittedCategory::PrivatePaths,
    OmittedCategory::AuthoredIdentifiers,
    OmittedCategory::AuthoredText,
    OmittedCategory::Audio,
    OmittedCategory::ErrorsAndLogs,
    OmittedCategory::RouteFingerprints,
];
pub const MISSING_DIAGNOSTIC_EVIDENCE: [MissingEvidence; 5] = [
    MissingEvidence::PrivateMedia,
    MissingEvidence::AuthoredSettings,
    MissingEvidence::TestArtifacts,
    MissingEvidence::RuntimeExecutableIdentity,
    MissingEvidence::ExecutionCheckout,
];
/// The operating system family that this owner binary runs on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HostOs {
    Linux,
    Macos,
    Other,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HostArchitecture {
    X86_64,
    Aarch64,
    Other,
}
/// The three leading numbers of a kernel release. The text after them never enters a report.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OsRelease {
    pub major: u32,
    pub minor: u32,
    pub patch: u32,
}
impl OsRelease {
    pub fn parse(text: &str) -> Option<Self> {
        fn number(text: &str) -> Option<u32> {
            let digits = text.bytes().take_while(u8::is_ascii_digit).count();
            (digits > 0).then(|| text[..digits].parse().ok())?
        }
        let mut parts = text.splitn(3, '.');
        let whole = |part: &str| number(part).filter(|_| part.bytes().all(|b| b.is_ascii_digit()));
        Some(Self {
            major: whole(parts.next()?)?,
            minor: whole(parts.next()?)?,
            patch: number(parts.next()?)?,
        })
    }
}
/// Where the owner runs. The compiled target and the dependency lock stay in `running_build`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DiagnosticEnvironment {
    pub os: HostOs,
    pub architecture: HostArchitecture,
    #[serde(deserialize_with = "nullable")]
    pub os_release: Option<OsRelease>,
    #[serde(deserialize_with = "nullable")]
    pub os_release_unavailable_reason: Option<UnavailableReason>,
}
impl DiagnosticEnvironment {
    /// Describes the system of the binary that contains this code.
    pub fn of_this_binary(os_release: Option<OsRelease>) -> Self {
        Self {
            os: match std::env::consts::OS {
                "linux" => HostOs::Linux,
                "macos" => HostOs::Macos,
                _ => HostOs::Other,
            },
            architecture: match std::env::consts::ARCH {
                "x86_64" => HostArchitecture::X86_64,
                "aarch64" => HostArchitecture::Aarch64,
                _ => HostArchitecture::Other,
            },
            os_release,
            os_release_unavailable_reason: os_release
                .is_none()
                .then_some(UnavailableReason::NotObserved),
        }
    }
    pub(super) fn valid(&self) -> bool {
        match self.os_release_unavailable_reason {
            None => self.os_release.is_some(),
            Some(UnavailableReason::NotObserved) => self.os_release.is_none(),
            Some(_) => false,
        }
    }
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DiagnosticBundle {
    pub schema_version: u32,
    pub policy_version: u32,
    pub cut: DiagnosticCut,
    pub signal_path: SignalPathReport,
    pub metrics: MetricsReport,
    pub history: EventsReport,
    pub running_build: RunningBuildProvenance,
    pub environment: DiagnosticEnvironment,
    pub test_inventory: TestInventory,
    pub reproduction: ReproductionCoverage,
    pub missing_evidence: [MissingEvidence; 5],
    pub omitted_categories: [OmittedCategory; 8],
}
impl DiagnosticBundle {
    pub fn validate(&self) -> Result<(), EngineError> {
        self.test_inventory.validate()?;
        self.signal_path.validate()?;
        self.metrics.validate()?;
        self.history.validate_history(MAX_DIAGNOSTIC_HISTORY)?;
        self.running_build.validate_for_engine()?;
        if self.schema_version != 1
            || self.policy_version != 1
            || self.signal_path.cut != self.cut
            || self.metrics.cut != self.cut
            || self.history.cut != self.cut
            || self.signal_path.requested.muted != self.history.snapshot.muted
            || self.signal_path.requested.software_gain_db != self.history.snapshot.software_gain_db
            || self.signal_path.requested.software_gain_zero
                != self.history.snapshot.software_gain_zero
            || self.history.has_more
            || !self.environment.valid()
            || self.missing_evidence != MISSING_DIAGNOSTIC_EVIDENCE
            || self.omitted_categories != DIAGNOSTIC_OMISSIONS
        {
            return Err(INVALID);
        }
        Ok(())
    }
    pub fn decode(bytes: &[u8]) -> Result<Self, EngineError> {
        if bytes.len() > MAX_PREVIEW_BYTES {
            return Err(BUDGET);
        }
        let bundle: Self = serde_json::from_slice(bytes).map_err(|_| INVALID)?;
        bundle.validate()?;
        Ok(bundle)
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DiagnosticDigestAlgorithm {
    Sha256,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PreviewReport {
    pub schema_version: u32,
    pub policy_version: u32,
    pub cut: DiagnosticCut,
    pub digest_algorithm: DiagnosticDigestAlgorithm,
    pub sha256: ProfileObjectHash,
    pub byte_len: usize,
    pub bytes: Arc<str>,
    pub created_monotonic_ns: u64,
    pub expires_monotonic_ns: u64,
}
pub type PreviewRead = DiagnosticRead<PreviewReport>;
impl DiagnosticReport for PreviewReport {
    const MAX_READ_BYTES: usize = 1024 * 1024;
    fn cut(&self) -> DiagnosticCut {
        self.cut
    }
    fn validate(&self) -> Result<(), EngineError> {
        if self.bytes.len() > MAX_PREVIEW_BYTES {
            return Err(BUDGET);
        }
        if self.schema_version != 1
            || self.policy_version != 1
            || self.byte_len != self.bytes.len()
            || self
                .created_monotonic_ns
                .checked_add(DIAGNOSTIC_CANDIDATE_LIFETIME_NS)
                != Some(self.expires_monotonic_ns)
            || self.sha256 != diagnostic_digest(self.bytes.as_bytes())?
            || DiagnosticBundle::decode(self.bytes.as_bytes())?.cut != self.cut
        {
            return Err(INVALID);
        }
        Ok(())
    }
}
pub(crate) fn diagnostic_digest(bytes: &[u8]) -> Result<ProfileObjectHash, EngineError> {
    ProfileObjectHash::try_from(
        Sha256::digest(bytes)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>(),
    )
}
