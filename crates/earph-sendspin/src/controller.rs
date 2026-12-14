// ABOUTME: Defines the controller role messages that carry transport commands to the server.
// ABOUTME: Builds only commands that the specification defines, and reads which ones the server offers.
use crate::{
    message::{Complete, Envelope},
    session::ApplicationMessage,
};
use serde_json::{Value, json};
use std::fmt;

/// The role that a client lists in `supported_roles` to send these commands. It has no support object.
pub const ROLE: &str = "controller@v1";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ControllerError {
    Malformed,
}
impl fmt::Display for ControllerError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Sendspin controller {self:?}")
    }
}
impl std::error::Error for ControllerError {}

/// A transport command for the group that this client plays in.
/// The specification defines more commands; this client sends only these.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ControllerCommand {
    Play,
    Pause,
    Stop,
    Next,
    Previous,
    /// An absolute position in the current track.
    Seek {
        position_ms: u64,
    },
    Shuffle,
    Unshuffle,
    RepeatOff,
    RepeatOne,
    RepeatAll,
}
/// The command names in the order that an offer lists them.
const NAMES: [&str; 11] = [
    "play",
    "pause",
    "stop",
    "next",
    "previous",
    "seek",
    "shuffle",
    "unshuffle",
    "repeat_off",
    "repeat_one",
    "repeat_all",
];
impl ControllerCommand {
    fn index(self) -> usize {
        match self {
            Self::Play => 0,
            Self::Pause => 1,
            Self::Stop => 2,
            Self::Next => 3,
            Self::Previous => 4,
            Self::Seek { .. } => 5,
            Self::Shuffle => 6,
            Self::Unshuffle => 7,
            Self::RepeatOff => 8,
            Self::RepeatOne => 9,
            Self::RepeatAll => 10,
        }
    }
    /// The `command` value of the specification.
    pub fn name(self) -> &'static str {
        NAMES[self.index()]
    }
    /// The `client/command` that carries this command. Only a seek has a parameter.
    pub fn message(self) -> ApplicationMessage {
        let mut controller = json!({"command":self.name()});
        if let Self::Seek { position_ms } = self {
            controller["position_ms"] = json!(position_ms);
        }
        ApplicationMessage::json("client/command", json!({"controller":controller}))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RepeatMode {
    Off,
    One,
    All,
}

/// The server reports its queue modes separately from the commands it accepts.
/// The default offers nothing, as a connection without a controller state does.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ControllerState {
    offered: u16,
    seek_max_ms: Option<u64>,
    pub shuffle: Option<bool>,
    pub repeat: Option<RepeatMode>,
}
impl ControllerState {
    /// Reads the controller object of a `server/state`.
    /// `None` is another message or a state without that object, which leaves the state as it was.
    /// A null is the empty offer: older servers clear the state of a removed role that way.
    /// An error is an object that this client cannot read. The role is optional, so the caller
    /// then takes the empty offer and keeps its connection.
    pub fn decode(complete: &Complete) -> Option<Result<Self, ControllerError>> {
        if complete.id != 0 {
            return None;
        }
        let envelope = Envelope::parse(&complete.body).ok()?;
        if envelope.kind != "server/state" {
            return None;
        }
        let controller = envelope.payload.get("controller")?;
        if controller.is_null() {
            return Some(Ok(Self::default()));
        }
        Some(Self::read(controller))
    }
    /// A name that this client never sends is skipped, as the specification asks for unknown values.
    /// A seek counts only with its `seek_max_ms`, because the server ignores a position outside that range.
    fn read(controller: &Value) -> Result<Self, ControllerError> {
        let listed = controller
            .get("supported_commands")
            .and_then(Value::as_array)
            .ok_or(ControllerError::Malformed)?;
        let mut offered = 0;
        for name in listed {
            let name = name.as_str().ok_or(ControllerError::Malformed)?;
            if let Some(index) = NAMES.iter().position(|known| *known == name) {
                offered |= 1 << index;
            }
        }
        let seek = 1 << ControllerCommand::Seek { position_ms: 0 }.index();
        let seek_max_ms = controller
            .get("seek_max_ms")
            .and_then(Value::as_u64)
            .filter(|_| offered & seek != 0);
        if seek_max_ms.is_none() {
            offered &= !seek;
        }
        Ok(Self {
            offered,
            seek_max_ms,
            shuffle: controller.get("shuffle").and_then(Value::as_bool),
            repeat: match controller.get("repeat").and_then(Value::as_str) {
                Some("off") => Some(RepeatMode::Off),
                Some("one") => Some(RepeatMode::One),
                Some("all") => Some(RepeatMode::All),
                _ => None,
            },
        })
    }
    /// Whether the server takes this command now. A seek must lie inside the declared range.
    pub fn offers(self, command: ControllerCommand) -> bool {
        self.offered & (1 << command.index()) != 0
            && match command {
                ControllerCommand::Seek { position_ms } => {
                    self.seek_max_ms.is_some_and(|max| position_ms <= max)
                }
                _ => true,
            }
    }
    /// The offered command names.
    pub fn names(self) -> impl Iterator<Item = &'static str> {
        NAMES
            .into_iter()
            .enumerate()
            .filter(move |(index, _)| self.offered & (1 << index) != 0)
            .map(|(_, name)| name)
    }
    /// The largest position that a seek may name. `None` while the server offers no seek.
    pub fn seek_max_ms(self) -> Option<u64> {
        self.seek_max_ms
    }
}
