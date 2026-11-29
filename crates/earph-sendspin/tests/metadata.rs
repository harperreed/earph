// ABOUTME: Checks the track title and artist supplied by authenticated Sendspin state.
// ABOUTME: Exercises replacement, optional fields and the UTF-8 byte limit.
use earph_sendspin::metadata::TrackTimeline;
use earph_sendspin::{message::Envelope, metadata::MetadataUpdate};
use serde_json::{Value, json};

fn state(payload: Value) -> Envelope {
    Envelope::parse(&serde_json::to_vec(&json!({"type":"server/state","payload":payload})).unwrap())
        .unwrap()
}

#[test]
fn reads_only_the_current_state_object_and_preserves_plain_text() {
    let data = state(
        json!({"controller":{}, "metadata":{"timestamp":1234,"title":"A < B","artist":"Múm","album":"Álbum","artwork_url":"https://example.invalid/unused"}}),
    );
    let update = MetadataUpdate::decode(&data).unwrap().unwrap();
    assert_eq!(update.timestamp_us, 1234);
    assert_eq!(update.title.as_deref(), Some("A < B"));
    assert_eq!(update.artist.as_deref(), Some("Múm"));
    assert_eq!(update.album.as_deref(), Some("Álbum"));
    assert!(MetadataUpdate::decode(&state(json!({"controller":{}}))).is_none());
    let empty = MetadataUpdate::decode(&state(json!({"metadata":{"timestamp":2345}})))
        .unwrap()
        .unwrap();
    assert!(empty.title.is_none() && empty.artist.is_none());
}

#[test]
fn scheduled_track_switch_replaces_old_titles_and_freezes_paused_time() {
    let update = |timestamp, name, position, duration, speed| {
        MetadataUpdate::decode(&state(json!({"metadata":{
        "timestamp":timestamp,"title":name,"progress":{"track_progress":position,"track_duration":duration,"playback_speed":speed}
    }}))).unwrap().unwrap()
    };
    let mut clock = TrackTimeline::default();
    clock.receive(
        update(1_000_000, "First", 1000, 2000, 1000),
        Some(1_000_000),
    );
    assert_eq!(
        clock.current().unwrap().position_ms(Some(1_900_000)),
        Some(1900)
    );
    assert_eq!(
        clock.current().unwrap().position_ms(Some(5_000_000)),
        Some(2000)
    );
    clock.receive(update(3_000_000, "Dropped", 0, 2000, 1000), Some(1_900_000));
    clock.receive(update(4_000_000, "Next", 0, 0, 0), Some(2_000_000));
    clock.advance(Some(3_500_000));
    assert_eq!(clock.current().unwrap().title.as_deref(), Some("First"));
    clock.advance(Some(4_000_000));
    let next = clock.current().unwrap();
    assert_eq!(next.title.as_deref(), Some("Next"));
    assert_eq!(next.position_ms(Some(10_000_000)), Some(0));
}

#[test]
fn the_first_scheduled_track_waits_for_a_clock_estimate_and_its_own_timestamp() {
    let mut timeline = TrackTimeline::default();
    for (timestamp, title) in [(1000, "Superseded"), (2000, "Scheduled")] {
        let update = MetadataUpdate::decode(&state(
            json!({"metadata":{"timestamp":timestamp,"title":title}}),
        ))
        .unwrap()
        .unwrap();
        timeline.receive(update, None);
        assert!(timeline.current().is_none());
    }
    timeline.advance(Some(1999));
    assert!(timeline.current().is_none());
    timeline.advance(Some(2000));
    assert_eq!(
        timeline.current().unwrap().title.as_deref(),
        Some("Scheduled")
    );
}

#[test]
fn long_utf8_text_keeps_the_rest_of_the_state_and_stops_at_a_full_character() {
    let long = format!("{}🎷", "x".repeat(253));
    let update = MetadataUpdate::decode(&state(json!({"metadata":{
        "timestamp":50, "title":"Short", "artist":long, "album":"ß".repeat(200),
        "progress":{"track_progress":34,"track_duration":500,"playback_speed":0}
    }})))
    .unwrap()
    .unwrap();
    assert_eq!(update.title.as_deref(), Some("Short"));
    assert_eq!(update.artist.as_deref(), Some("x".repeat(253).as_str()));
    assert_eq!(update.album.as_deref(), Some("ß".repeat(127).as_str()));
    assert_eq!(update.position_ms(Some(550)), Some(34));
}
