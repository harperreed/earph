// ABOUTME: Exercises the controller role messages that carry transport commands to the server.
// ABOUTME: Checks the exact command objects and the offered commands, without sockets or admission.
use earph_sendspin::{controller::*, message::*};
use serde_json::{Value, json};

fn message(kind: &str, payload: Value) -> Complete {
    Complete {
        id: 0,
        body: serde_json::to_vec(&json!({"type":kind,"payload":payload})).unwrap(),
        arrival: ReceiveStamp::new(100).unwrap(),
    }
}
fn state(controller: Value) -> Option<Result<ControllerState, ControllerError>> {
    ControllerState::decode(&message("server/state", json!({"controller":controller})))
}
fn sent(command: ControllerCommand) -> Value {
    let message = command.message();
    assert_eq!(message.id, 0);
    serde_json::from_slice(&message.body).unwrap()
}

#[test]
fn each_command_encodes_the_exact_controller_object() {
    for (command, name) in [
        (ControllerCommand::Play, "play"),
        (ControllerCommand::Pause, "pause"),
        (ControllerCommand::Stop, "stop"),
        (ControllerCommand::Next, "next"),
        (ControllerCommand::Previous, "previous"),
        (ControllerCommand::Shuffle, "shuffle"),
        (ControllerCommand::Unshuffle, "unshuffle"),
        (ControllerCommand::RepeatOff, "repeat_off"),
        (ControllerCommand::RepeatOne, "repeat_one"),
        (ControllerCommand::RepeatAll, "repeat_all"),
    ] {
        assert_eq!(command.name(), name);
        assert_eq!(
            sent(command),
            json!({"type":"client/command","payload":{"controller":{"command":name}}})
        );
    }
    // Only a seek carries a position, as the specification requires.
    assert_eq!(
        sent(ControllerCommand::Seek {
            position_ms: 61_500
        }),
        json!({"type":"client/command","payload":{"controller":{"command":"seek","position_ms":61_500}}})
    );
}

#[test]
fn the_state_offers_only_the_commands_that_the_server_listed() {
    let offered = state(
        json!({"supported_commands":["play","next","volume","switch","later_command"],
        "volume":80,"muted":false,"repeat":"off","shuffle":false}),
    )
    .unwrap()
    .unwrap();
    assert!(offered.offers(ControllerCommand::Play));
    assert!(offered.offers(ControllerCommand::Next));
    for refused in [
        ControllerCommand::Pause,
        ControllerCommand::Stop,
        ControllerCommand::Previous,
        ControllerCommand::Seek { position_ms: 0 },
    ] {
        assert!(!offered.offers(refused), "{refused:?}");
    }
    // Commands that this client never sends and unknown names stay out of the offer.
    assert_eq!(offered.names().collect::<Vec<_>>(), ["play", "next"]);
    assert_eq!(offered.seek_max_ms(), None);
    assert_eq!(ControllerState::default().names().count(), 0);
}

#[test]
fn server_queue_modes_are_offered_individually() {
    let modes = [
        "shuffle",
        "unshuffle",
        "repeat_off",
        "repeat_one",
        "repeat_all",
    ];
    for name in modes {
        let offer = state(json!({"supported_commands":[name, "volume", "unknown"]}))
            .unwrap()
            .unwrap();
        assert_eq!(offer.names().collect::<Vec<_>>(), [name]);
        assert_eq!((offer.shuffle, offer.repeat), (None, None));
    }
    let unknown = state(json!({"supported_commands":["play"],"repeat":"unknown","shuffle":"true"}))
        .unwrap()
        .unwrap();
    assert_eq!((unknown.shuffle, unknown.repeat), (None, None));
    assert!(unknown.offers(ControllerCommand::Play));
    let modes = state(json!({"supported_commands":[],"repeat":"all","shuffle":true}))
        .unwrap()
        .unwrap();
    assert_eq!(
        (modes.shuffle, modes.repeat),
        (Some(true), Some(RepeatMode::All))
    );
    assert_eq!(modes.names().count(), 0);
}

#[test]
fn a_seek_needs_the_declared_range() {
    let common = json!({"volume":100,"muted":false,"repeat":"off","shuffle":false});
    let with = |extra: Value| {
        let mut controller = common.clone();
        controller
            .as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        state(controller).unwrap().unwrap()
    };
    let ranged = with(json!({"supported_commands":["seek","pause"],"seek_max_ms":180_000}));
    assert_eq!(ranged.seek_max_ms(), Some(180_000));
    assert_eq!(ranged.names().collect::<Vec<_>>(), ["pause", "seek"]);
    assert!(ranged.offers(ControllerCommand::Seek { position_ms: 0 }));
    assert!(ranged.offers(ControllerCommand::Seek {
        position_ms: 180_000
    }));
    assert!(!ranged.offers(ControllerCommand::Seek {
        position_ms: 180_001
    }));
    // The server must name the range with a seek. Without it no position can be checked.
    let unranged = with(json!({"supported_commands":["seek"]}));
    assert!(!unranged.offers(ControllerCommand::Seek { position_ms: 0 }));
    assert_eq!(unranged.names().count(), 0);
    // A range without the command offers nothing.
    let unlisted = with(json!({"supported_commands":["play"],"seek_max_ms":5}));
    assert_eq!(unlisted.seek_max_ms(), None);
}

#[test]
fn other_messages_carry_no_state_and_an_unreadable_object_offers_nothing() {
    let other = message(
        "server/command",
        json!({"controller":{"supported_commands":[]}}),
    );
    assert_eq!(ControllerState::decode(&other), None);
    // An omitted role object leaves the state as it was, as the specification says.
    let without = message("server/state", json!({"metadata":{"timestamp":1}}));
    assert_eq!(ControllerState::decode(&without), None);
    let mut audio = message(
        "server/state",
        json!({"controller":{"supported_commands":[]}}),
    );
    audio.id = 4;
    assert_eq!(ControllerState::decode(&audio), None);
    // Older servers clear the state of a removed role with a null. That offers nothing and is no fault.
    assert_eq!(state(Value::Null), Some(Ok(ControllerState::default())));
    for malformed in [
        json!({}),
        json!({"supported_commands":"play"}),
        json!({"supported_commands":["play",7]}),
        json!("play"),
    ] {
        let read = state(malformed.clone());
        assert_eq!(read, Some(Err(ControllerError::Malformed)), "{malformed}");
    }
}
