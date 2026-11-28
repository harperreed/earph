// ABOUTME: Gates the explicit fixed PCM profile inside the sole Network worker.
// ABOUTME: Tracks ordered role activation without claiming source or output readiness.
use super::DriverError;
use earph_sendspin::{
    controller,
    message::Complete,
    player::{
        MAX_CHUNK_WIRE_BYTES, PlayerCommand, PlayerEvent, PlayerState, PlayerSupport, StreamFormat,
    },
    session::ApplicationMessage,
    timing::UsableMapping,
};
use serde_json::{Value, json};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PlayerObservation {
    pub activation_generation: u64,
    pub participating: bool,
    pub state_sent: bool,
    /// Engine's declaration, after its independent source, timing, and output checks.
    pub available: bool,
}
pub(super) const PLAYER_ROLE: &str = "player@v1";
#[derive(Clone, Copy)]
pub(super) enum Profile {
    Core,
    CodeSetup,
    /// The player role, and whether the hello also declares the controller role.
    Player(PlayerSupport, bool),
}
impl Profile {
    pub fn hello(self, hello: &mut Value) -> Result<(), DriverError> {
        if !hello
            .get("supported_roles")
            .and_then(Value::as_array)
            .is_some_and(Vec::is_empty)
            || hello
                .as_object()
                .is_some_and(|h| h.keys().any(|key| key.ends_with("_support")))
        {
            return Err(DriverError::Admission);
        }
        if let Self::Player(support, controller) = self {
            hello["supported_roles"] = json!([PLAYER_ROLE]);
            hello["player@v1_support"] = support.to_value();
            if controller {
                // The controller role carries transport commands upstream. It has no support object.
                hello["supported_roles"] = json!([PLAYER_ROLE, controller::ROLE]);
            }
        }
        Ok(())
    }
    /// The server may activate any part of what the hello declared, and nothing else.
    /// The session already refused a repeated role.
    pub fn permits(self, roles: &[String], activities: &[String]) -> bool {
        if roles.is_empty() && activities.len() <= 1 {
            return activities.is_empty()
                || activities[0] == "pairing"
                || (matches!(self, Self::Player(..)) && activities[0] == "playback");
        }
        let Self::Player(_, controller) = self else {
            return false;
        };
        roles
            .iter()
            .all(|role| role == PLAYER_ROLE || (controller && role == controller::ROLE))
            && (activities.is_empty() || activities == ["playback"])
    }
}
#[derive(Clone, Copy, Debug)]
pub(super) struct StateUpdate {
    pub generation: u64,
    pub mapping: UsableMapping,
    pub state: PlayerState,
    pub available: bool,
}
/// Inline metadata is bounded by the same slots as queued and consumer-held event leases.
#[derive(Clone, Copy)]
pub(super) enum PlayerMetadata {
    Start {
        server_transmitted_us: i64,
        format: StreamFormat,
    },
    Audio,
    Clear {
        server_transmitted_us: i64,
        from_timestamp_us: Option<i64>,
    },
    End,
    /// A command that the sent player state offered.
    Command(PlayerCommand),
}
impl From<PlayerEvent<'_>> for PlayerMetadata {
    fn from(event: PlayerEvent<'_>) -> Self {
        match event {
            PlayerEvent::Start {
                server_transmitted_us,
                format,
                ..
            } => Self::Start {
                server_transmitted_us,
                format,
            },
            PlayerEvent::Audio { .. } => Self::Audio,
            PlayerEvent::Clear {
                server_transmitted_us,
                from_timestamp_us,
                ..
            } => Self::Clear {
                server_transmitted_us,
                from_timestamp_us,
            },
            PlayerEvent::End { .. } => Self::End,
        }
    }
}
impl PlayerMetadata {
    pub fn command(self) -> Option<PlayerCommand> {
        match self {
            Self::Command(command) => Some(command),
            _ => None,
        }
    }
    /// Returns the stream event. A command is none.
    pub fn borrow(self, message: &Complete) -> Option<PlayerEvent<'_>> {
        let arrival = message.arrival;
        Some(match self {
            Self::Command(_) => return None,
            Self::Start {
                server_transmitted_us,
                format,
            } => PlayerEvent::Start {
                server_transmitted_us,
                format,
                arrival,
            },
            Self::Audio => PlayerEvent::Audio {
                frame: earph_sendspin::decode_player_audio_body(
                    message.id,
                    &message.body,
                    MAX_CHUNK_WIRE_BYTES,
                )
                .expect("Network validated immutable player header"),
                arrival,
            },
            Self::Clear {
                server_transmitted_us,
                from_timestamp_us,
            } => PlayerEvent::Clear {
                server_transmitted_us,
                from_timestamp_us,
                arrival,
            },
            Self::End => PlayerEvent::End { arrival },
        })
    }
}
/// Reserve queue storage plus the largest simultaneous consumer-held metadata population.
pub(super) fn metadata_capacity_bytes(queue_capacity: usize, leases: usize) -> Option<usize> {
    queue_capacity
        .checked_add(leases)?
        .checked_mul(std::mem::size_of::<Option<PlayerMetadata>>())
}
impl StateUpdate {
    pub fn message(self) -> ApplicationMessage {
        // The specification carries `available` beside the role objects, never inside one.
        ApplicationMessage::json(
            "client/state",
            json!({"available":self.available,"player":self.state.to_value()}),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn support() -> PlayerSupport {
        PlayerSupport::new(1024).unwrap()
    }
    #[test]
    fn profile_constructs_only_the_fixed_typed_player_offer() {
        let mut hello = json!({"name":"fixture","supported_roles":[]});
        Profile::Player(support(), false).hello(&mut hello).unwrap();
        // Without the controller option the hello is what it was before that option existed.
        let plain = r#"{"name":"fixture","player@v1_support":{"buffer_capacity":1024,"supported_formats":[{"bit_depth":16,"channels":2,"codec":"pcm","sample_rate":48000}]},"supported_roles":["player@v1"]}"#;
        assert_eq!(hello.to_string(), plain);
        assert_eq!(Profile::Core.hello(&mut hello), Err(DriverError::Admission));
        let mut hello = json!({"name":"fixture","supported_roles":[]});
        Profile::Player(support(), true).hello(&mut hello).unwrap();
        let both = plain.replace(r#"["player@v1"]"#, r#"["player@v1","controller@v1"]"#);
        assert_eq!(hello.to_string(), both);
    }
    #[test]
    fn player_profile_admits_playback_removal_and_rejects_unoffered_mixed_activity() {
        let profile = Profile::Player(support(), false);
        assert!(profile.permits(&["player@v1".into()], &[]));
        assert!(profile.permits(&[], &["playback".into()]));
        assert!(!profile.permits(
            &["player@v1".into()],
            &["playback".into(), "pairing".into()]
        ));
        assert!(!Profile::Core.permits(&["player@v1".into()], &[]));
        // A role that the hello did not declare is never admitted.
        let both = ["player@v1".to_owned(), "controller@v1".to_owned()];
        assert!(!profile.permits(&both, &["playback".into()]));
        assert!(!profile.permits(&["controller@v1".into()], &["playback".into()]));
        // With the option the server may activate the controller role with the player, or alone.
        let controlled = Profile::Player(support(), true);
        assert!(controlled.permits(&both, &["playback".into()]));
        assert!(controlled.permits(&["controller@v1".into()], &["playback".into()]));
        assert!(controlled.permits(&["player@v1".into()], &["playback".into()]));
        assert!(!controlled.permits(&["metadata@v1".into()], &["playback".into()]));
        assert!(!controlled.permits(&["player@v1".into(), "metadata@v1".into()], &[]));
        assert!(!Profile::Core.permits(&["controller@v1".into()], &[]));
    }
}
