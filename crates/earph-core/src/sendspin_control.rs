// ABOUTME: Defines the control-surface facts for the one Sendspin player connection.
// ABOUTME: Keeps the connection fence apart from session state so retirement can outlive a session.
use crate::{
    ErrorCode,
    ids::{Epochs, SessionId},
    sendspin_source::{SendspinSourceObservation, SendspinTransportPhase},
};
use serde::{Deserialize, Serialize, Serializer};
use std::collections::VecDeque;

/// A transport command for the server that owns the queue of a Sendspin session.
/// The controller role of the Sendspin specification defines each of them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SendspinUpstreamCommand {
    Play,
    Pause,
    Stop,
    Next,
    Previous,
    /// An absolute position in the current track. It needs `position_ms`.
    Seek,
    Shuffle,
    Unshuffle,
    RepeatOff,
    RepeatOne,
    RepeatAll,
}
impl SendspinUpstreamCommand {
    pub const ALL: [Self; 11] = [
        Self::Play,
        Self::Pause,
        Self::Stop,
        Self::Next,
        Self::Previous,
        Self::Seek,
        Self::Shuffle,
        Self::Unshuffle,
        Self::RepeatOff,
        Self::RepeatOne,
        Self::RepeatAll,
    ];
}

/// A set of upstream commands. It serializes as the list of their names.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SendspinUpstreamCommands(u16);
impl SendspinUpstreamCommands {
    pub fn insert(&mut self, command: SendspinUpstreamCommand) {
        self.0 |= 1 << command as u8;
    }
    pub fn contains(self, command: SendspinUpstreamCommand) -> bool {
        self.0 & (1 << command as u8) != 0
    }
}
impl Serialize for SendspinUpstreamCommands {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let offered = SendspinUpstreamCommand::ALL
            .into_iter()
            .filter(|command| self.contains(*command));
        serializer.collect_seq(offered)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SendspinRepeat {
    Off,
    One,
    All,
}

/// What the server of the current connection takes upstream. The Host runtime writes these facts.
/// The default is a source without a live connection: it takes nothing.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct SendspinUpstream {
    /// Whether the session declared the controller role. Without it the server takes no command at all.
    /// Core writes this fact from the start command.
    pub controller: bool,
    /// The commands that the server's latest controller state offers, of those that Earph sends.
    /// Empty while the server has not activated the controller role or has sent no state.
    pub commands: SendspinUpstreamCommands,
    /// The largest position that a seek may name. `None` while the server offers no seek.
    pub seek_max_ms: Option<u64>,
    /// Only the server confirms a mode change. A command receipt confirms admission alone.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub shuffle: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub repeat: Option<SendspinRepeat>,
    /// Admitted commands that the transport took for this connection. The protocol has no reply,
    /// so this count does not say that the server acted.
    pub sent: u64,
    /// Admitted commands that never left, because the offer or the connection changed first.
    pub unsent: u64,
    /// Controller states of the current connection that Earph could not read. Each one left the empty offer.
    pub malformed_offers: u64,
}

/// One admitted upstream command that waits for the Host runtime.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SendspinUpstreamRequest {
    pub command: SendspinUpstreamCommand,
    /// Present for a seek only.
    pub position_ms: Option<u64>,
}
/// The Host runtime takes requests on every owner loop pass, so a longer queue means a stalled owner.
pub(crate) const UPSTREAM_QUEUE: usize = 8;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SendspinPhase {
    /// No connection exists. A start is possible.
    Disconnected,
    /// The session exists. The source has not opened its output yet.
    Connecting,
    Preparing,
    AwaitingStream,
    Streaming,
    /// The server connection was lost. The Host retries it inside the same session.
    Reconnecting,
    /// The session released the connection. The Host still retires its workers.
    Closing,
}

/// The fences that every event from the current connection must carry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SendspinConnection {
    pub generation: u64,
    /// The session epochs at start. The source keeps them until it closes.
    pub epochs: Epochs,
    /// Whether the start asked for drift correction. A reconnect keeps the choice.
    pub drift_correction: bool,
    /// Whether the start asked for the controller role. A reconnect keeps the choice.
    pub controller: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SendspinSnapshot {
    /// The owner was launched with a Sendspin server configuration.
    pub configured: bool,
    pub phase: SendspinPhase,
    /// Counts starts in this owner. Zero means no start happened.
    pub connection_generation: u64,
    pub session_id: Option<SessionId>,
    pub observation: Option<SendspinSourceObservation>,
    /// Why the latest connection failed. A new start clears it.
    pub error: Option<ErrorCode>,
    /// A credential operation ended with an unknown outcome, so every start fails.
    /// Only a restarted owner clears this fact.
    pub credential_recovery_required: bool,
}

/// Text and time currently displayed by the paired server. Never stored in the checkpoint.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SendspinNowPlaying {
    pub title: Option<std::sync::Arc<str>>,
    pub artist: Option<std::sync::Arc<str>>,
    pub album: Option<std::sync::Arc<str>>,
    pub position_ms: Option<u64>,
    pub duration_ms: Option<u64>,
}

#[derive(Debug, Clone)]
pub(crate) struct ActiveConnection {
    pub fence: SendspinConnection,
    pub track: Option<SendspinNowPlaying>,
    pub cover: Option<std::sync::Arc<crate::queue::TrackCover>>,
    pub cover_generation: u64,
    pub session_id: SessionId,
    /// False after the session released this connection.
    pub open: bool,
    /// True after the server learned that this player is available.
    pub prepared: bool,
    /// Only the first preparation of an explicit listener Join may release startup mute.
    pub unmute_on_prepare: bool,
    pub observation: Option<SendspinSourceObservation>,
    /// Admitted upstream commands that the Host runtime has not taken yet.
    pub upstream: VecDeque<SendspinUpstreamRequest>,
    /// Commands withdrawn before the Host could count them.
    pub withdrawn: u64,
}

impl ActiveConnection {
    pub fn record(
        &mut self,
        mut observation: SendspinSourceObservation,
    ) -> SendspinSourceObservation {
        if self
            .observation
            .is_some_and(|last| last.reconnects != observation.reconnects)
        {
            self.withdrawn = 0;
        }
        let offer = &mut observation.upstream;
        let before = self.upstream.len();
        self.upstream.retain(|request| {
            offer.commands.contains(request.command) && request.position_ms <= offer.seek_max_ms
        });
        self.withdrawn = self
            .withdrawn
            .saturating_add((before - self.upstream.len()) as u64);
        offer.unsent = offer.unsent.saturating_add(self.withdrawn);
        // Host reconnect events can arrive while the worker still retires its native output.
        if observation.retained_audio_bytes.is_none() {
            observation.retained_audio_bytes =
                self.observation.and_then(|o| o.retained_audio_bytes);
        }
        self.observation = Some(observation);
        observation
    }
}

#[derive(Debug, Clone, Default)]
pub(crate) struct SendspinControl {
    pub configured: bool,
    pub generation: u64,
    pub connection: Option<ActiveConnection>,
    /// Session epoch and reason of the last failed Sendspin start or stream.
    pub error: Option<(u64, ErrorCode)>,
    pub credential_recovery_required: bool,
}
impl SendspinControl {
    pub fn phase(&self) -> SendspinPhase {
        let Some(connection) = &self.connection else {
            return SendspinPhase::Disconnected;
        };
        if !connection.open {
            return SendspinPhase::Closing;
        }
        match connection.observation.map(|observation| observation.phase) {
            None => SendspinPhase::Connecting,
            Some(SendspinTransportPhase::Preparing) => SendspinPhase::Preparing,
            Some(SendspinTransportPhase::AwaitingStream) => SendspinPhase::AwaitingStream,
            Some(SendspinTransportPhase::Streaming) => SendspinPhase::Streaming,
            Some(SendspinTransportPhase::Reconnecting) => SendspinPhase::Reconnecting,
            Some(SendspinTransportPhase::Closed) => SendspinPhase::Closing,
        }
    }
    pub fn snapshot(&self) -> SendspinSnapshot {
        SendspinSnapshot {
            configured: self.configured,
            phase: self.phase(),
            connection_generation: self.generation,
            session_id: self
                .connection
                .as_ref()
                .filter(|connection| connection.open)
                .map(|connection| connection.session_id.clone()),
            observation: self
                .connection
                .as_ref()
                .and_then(|connection| connection.observation),
            error: self.error.map(|(_, code)| code),
            credential_recovery_required: self.credential_recovery_required,
        }
    }
}
