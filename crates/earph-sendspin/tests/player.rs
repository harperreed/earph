// ABOUTME: Exercises typed player messages through real framing and reassembly.
// ABOUTME: Checks fixed PCM contracts without sockets, native output, or admission claims.
use earph_sendspin::{decode_player_audio_body, message::*, player::*, timing::MAX_TIME_US};
use serde_json::{Value, json};

fn wire(id: u8, body: Vec<u8>) -> Complete {
    let limits = MessageLimits {
        record_plaintext_bytes: 17,
        ..MessageLimits::default()
    };
    let mut outgoing = Outgoing::new(id, body, limits).unwrap();
    let mut reader = Reassembler::new(limits);
    let mut complete = None;
    let mut stamp = 100;
    while let Some(record) = outgoing.next_record() {
        complete = reader
            .push(&record, ReceiveStamp::new(stamp).unwrap())
            .unwrap();
        stamp += 1;
    }
    complete.unwrap()
}
fn message(kind: &str, payload: Value) -> Complete {
    wire(
        0,
        serde_json::to_vec(&json!({"type":kind,"payload":payload})).unwrap(),
    )
}
fn start() -> Value {
    json!({"server_transmitted":1,"player":{"codec":"pcm","sample_rate":48000,"channels":2,"bit_depth":16,"unknown":true},"unknown":true})
}

#[test]
fn support_and_state_encode_exact_fixed_format_and_empty_commands() {
    let support = PlayerSupport::new(1048576).unwrap().to_value();
    assert_eq!(
        support,
        json!({"supported_formats":[{"codec":"pcm","sample_rate":48000,"channels":2,"bit_depth":16}],"buffer_capacity":1048576})
    );
    assert!(PlayerSupport::new(1048577).is_err());
    assert!(PlayerSupport::new(0).is_err());
    let state = PlayerState::new(100, 7, 9).unwrap().to_value();
    assert_eq!(
        state,
        json!({"output_delay_ms":100,"required_lead_time_ms":7,"min_buffer_ms":9,"supported_commands":[]})
    );
    assert!(PlayerState::new(5001, 0, 0).is_err());
    assert!(PlayerState::new(0, 0, 5001).is_err());
}

#[test]
fn lifecycle_roundtrip_validates_active_known_fields_and_ignores_inactive_objects() {
    let complete = message("stream/start", start());
    assert!(matches!(
        PlayerEvent::decode(&complete, true).unwrap(),
        Some(PlayerEvent::Start {
            format: StreamFormat::PCM,
            server_transmitted_us: 1,
            ..
        })
    ));
    for key in ["codec", "sample_rate", "channels", "bit_depth"] {
        let mut payload = start();
        payload["player"].as_object_mut().unwrap().remove(key);
        assert_eq!(
            PlayerEvent::decode(&message("stream/start", payload), true).unwrap_err(),
            PlayerError::Malformed
        );
    }
    for field in [
        json!({"codec":"flac","sample_rate":48000,"channels":2,"bit_depth":16}),
        json!({"codec":"pcm","sample_rate":48000.0,"channels":2,"bit_depth":16}),
        json!({"codec":"pcm","sample_rate":48000,"channels":2,"bit_depth":16,"codec_header":null}),
    ] {
        let complete = message(
            "stream/start",
            json!({"server_transmitted":1,"player":field}),
        );
        assert!(PlayerEvent::decode(&complete, true).is_err());
        assert!(PlayerEvent::decode(&complete, false).unwrap().is_none());
    }
    for bad in [json!(1.0), json!(MAX_TIME_US + 1), json!(null)] {
        assert!(
            PlayerEvent::decode(
                &message(
                    "stream/start",
                    json!({"server_transmitted":bad,"player":false})
                ),
                false
            )
            .is_err()
        );
    }
    let partial = message(
        "stream/clear",
        json!({"server_transmitted":2,"from_timestamp":3,"roles":["player"],"extra":42}),
    );
    assert!(matches!(
        PlayerEvent::decode(&partial, true).unwrap(),
        Some(PlayerEvent::Clear {
            from_timestamp_us: Some(3),
            ..
        })
    ));
    let full = message("stream/clear", json!({"server_transmitted":2}));
    assert!(matches!(
        PlayerEvent::decode(&full, true).unwrap(),
        Some(PlayerEvent::Clear {
            from_timestamp_us: None,
            ..
        })
    ));
    let end = message("stream/end", json!({}));
    assert!(matches!(
        PlayerEvent::decode(&end, true).unwrap(),
        Some(PlayerEvent::End { .. })
    ));
    assert!(
        PlayerEvent::decode(&message("server/command", json!({"player":false})), true)
            .unwrap()
            .is_none()
    );
}

#[test]
fn audio_body_uses_one_borrowed_header_and_rejects_geometry_before_allocation() {
    for frames in [0, 1, 7200] {
        let mut body = 123_i64.to_be_bytes().to_vec();
        body.extend_from_slice(&u32::MAX.to_be_bytes());
        body.extend(std::iter::repeat_n([0, 128, 255, 127], frames).flatten());
        let complete = wire(4, body);
        let borrowed =
            decode_player_audio_body(complete.id, &complete.body, MAX_CHUNK_WIRE_BYTES).unwrap();
        assert!(std::ptr::eq(
            borrowed.payload.as_ptr(),
            complete.body[12..].as_ptr()
        ));
        let event = PlayerEvent::decode(&complete, true).unwrap().unwrap();
        let PlayerEvent::Audio { frame, arrival } = event else {
            panic!("audio expected")
        };
        assert_eq!(frame.payload.len(), frames * 4);
        assert_eq!(arrival, complete.arrival);
    }
    for bytes in [1, 2, 3, 28804] {
        let mut body = vec![0; 12];
        body.extend(vec![0; bytes]);
        assert!(PlayerEvent::decode(&wire(4, body), true).is_err());
    }
    for bytes in 0..12 {
        let complete = wire(4, vec![0; bytes]);
        assert!(PlayerEvent::decode(&complete, true).is_err());
        assert!(PlayerEvent::decode(&complete, false).unwrap().is_none());
    }
    let mut body = (MAX_TIME_US + 1).to_be_bytes().to_vec();
    body.extend_from_slice(&0_u32.to_be_bytes());
    assert_eq!(
        PlayerEvent::decode(&wire(4, body), true).unwrap_err(),
        PlayerError::NumericRange
    );
}

#[test]
fn a_state_with_volume_declares_both_commands_and_reports_both_values() {
    let state = PlayerState::new(0, 150, 200).unwrap();
    assert_eq!(
        state.with_volume(Volume::new(40).unwrap(), true).to_value(),
        json!({"volume":40,"muted":true,"output_delay_ms":0,"required_lead_time_ms":150,"min_buffer_ms":200,"supported_commands":["volume","mute"]})
    );
    assert!(Volume::new(101).is_err());
    assert_eq!(Volume::FULL.get(), 100);
}
/// The specification gives the curve: amplitude = (volume / 100)^1.5.
#[test]
fn volume_maps_to_the_amplitude_curve_of_the_specification() {
    let amplitude = |volume: u8| Volume::new(volume).unwrap().amplitude();
    assert_eq!(amplitude(100), 1.0);
    assert_eq!(amplitude(0), 0.0);
    assert!((amplitude(50) - 0.5_f64.powf(1.5)).abs() < 1e-12);
    assert!((amplitude(25) - 0.125).abs() < 1e-12);
    for volume in 1..=100 {
        assert!(amplitude(volume) > amplitude(volume - 1), "{volume}");
        assert!(amplitude(volume) <= 1.0, "{volume}");
    }
}
#[test]
fn player_commands_decode_volume_and_mute_and_ignore_what_the_player_never_offered() {
    let command =
        |player: Value| PlayerCommand::decode(&message("server/command", json!({"player":player})));
    assert_eq!(
        command(json!({"command":"volume","volume":0,"unknown":1})),
        Ok(Some(PlayerCommand::Volume(Volume::new(0).unwrap())))
    );
    assert_eq!(
        command(json!({"command":"volume","volume":100})),
        Ok(Some(PlayerCommand::Volume(Volume::FULL)))
    );
    assert_eq!(
        command(json!({"command":"mute","mute":true})),
        Ok(Some(PlayerCommand::Mute(true)))
    );
    assert_eq!(
        command(json!({"command":"mute","mute":false})),
        Ok(Some(PlayerCommand::Mute(false)))
    );
    // The player never offers this command, so it ignores it and leaves the value unvalidated.
    assert_eq!(
        command(json!({"command":"set_output_delay","output_delay_ms":9000})),
        Ok(None)
    );
    assert_eq!(command(json!({"command":"dance"})), Ok(None));
    // A command for another role, and another message, are no player command.
    let other = message("server/command", json!({"source":{"command":"start"}}));
    assert_eq!(PlayerCommand::decode(&other), Ok(None));
    assert_eq!(
        PlayerCommand::decode(&message("stream/end", json!({}))),
        Ok(None)
    );
    assert_eq!(PlayerCommand::decode(&wire(4, vec![0; 17])), Ok(None));
}
/// The specification makes a value outside a fixed range a protocol error that closes the connection.
#[test]
fn a_player_command_outside_its_range_or_shape_is_an_error() {
    let command =
        |player: Value| PlayerCommand::decode(&message("server/command", json!({"player":player})));
    for volume in [json!(101), json!(-1), json!(1_i64 << 40)] {
        assert_eq!(
            command(json!({"command":"volume","volume":volume})),
            Err(PlayerError::NumericRange),
            "{volume}"
        );
    }
    for player in [
        json!({"command":"volume"}),
        json!({"command":"volume","volume":"50"}),
        json!({"command":"volume","volume":50.5}),
        json!({"command":"mute"}),
        json!({"command":"mute","mute":1}),
        json!({"command":7}),
        json!({}),
        json!(false),
    ] {
        assert_eq!(
            command(player.clone()),
            Err(PlayerError::Malformed),
            "{player}"
        );
    }
}

#[test]
fn actual_peer_pcm24_stream_start_retains_precision() {
    let payload = json!({"server_transmitted": 500, "player": {
        "codec": "pcm", "sample_rate": 48000, "channels": 2, "bit_depth": 24
    }});
    let complete = message("stream/start", payload.clone());
    let Some(PlayerEvent::Start { format, .. }) = PlayerEvent::decode(&complete, true).unwrap()
    else {
        panic!("expected a PCM stream start");
    };
    assert_eq!(format.to_value(), payload["player"]);
}

#[test]
fn packed_pcm_checks_the_current_stream_width_and_the_same_frame_limit() {
    let support = PlayerSupport::new(262144).unwrap();
    assert!(!support.supports(StreamFormat::PCM24));
    assert_eq!(
        support.with_pcm24().to_value()["supported_formats"],
        json!([StreamFormat::PCM.to_value(), StreamFormat::PCM24.to_value()])
    );
    let pinned = support.only(StreamFormat::PCM24);
    assert_eq!(
        pinned.to_value()["supported_formats"],
        json!([StreamFormat::PCM24.to_value()])
    );
    assert!(!pinned.supports(StreamFormat::PCM));
    let packed = |bytes: usize| {
        let mut body = 123_i64.to_be_bytes().to_vec();
        body.extend(u32::MAX.to_be_bytes());
        body.resize(12 + bytes, 0);
        wire(4, body)
    };
    let one = packed(6);
    assert!(PlayerEvent::decode_for_stream(&one, true, StreamFormat::PCM24).is_ok());
    assert_eq!(
        PlayerEvent::decode_for_stream(&one, true, StreamFormat::PCM).unwrap_err(),
        PlayerError::IncompleteFrame
    );
    let short = packed(5);
    assert_eq!(
        PlayerEvent::decode_for_stream(&short, true, StreamFormat::PCM24).unwrap_err(),
        PlayerError::IncompleteFrame
    );
    assert!(PlayerEvent::decode_for_stream(&packed(7200 * 6), true, StreamFormat::PCM24).is_ok());
    assert!(PlayerEvent::decode_for_stream(&packed(7201 * 6), true, StreamFormat::PCM24).is_err());
}
