// ABOUTME: Verifies bounded PCM ownership and ordered stream lifecycle decisions.
// ABOUTME: Exercises real wire producers without pretending to observe an audio device.
use earph_sendspin::{message::*, player::*, timing::*};
use serde_json::json;

fn binding() -> PlayerBinding {
    PlayerBinding::new(Binding::new([9; 32], 4, 2), 7, 8)
}
fn timeline(limits: TimelineLimits) -> PlayerTimeline {
    let mut t = PlayerTimeline::new(binding(), limits);
    t.set_participation(true, true).unwrap();
    t
}
fn deliver(
    t: &mut PlayerTimeline,
    kind: &str,
    payload: serde_json::Value,
) -> Result<TimelineAction, PlayerError> {
    let body = serde_json::to_vec(&json!({"type":kind,"payload":payload})).unwrap();
    let mut producer = Outgoing::new(0, body, MessageLimits::default()).unwrap();
    let complete = Reassembler::new(MessageLimits::default())
        .push(
            &producer.next_record().unwrap(),
            ReceiveStamp::new(100).unwrap(),
        )
        .unwrap()
        .unwrap();
    t.apply(
        PlayerEvent::decode(&complete, true).unwrap().unwrap(),
        binding(),
        true,
        None,
    )
}
fn start(t: &mut PlayerTimeline) {
    deliver(t,"stream/start",json!({"server_transmitted":1,"player":{"codec":"pcm","sample_rate":48000,"channels":2,"bit_depth":16}})).unwrap();
}
fn audio(
    t: &mut PlayerTimeline,
    timestamp: i64,
    frames: usize,
) -> Result<TimelineAction, PlayerError> {
    let mut body = timestamp.to_be_bytes().to_vec();
    body.extend_from_slice(&1_u32.to_be_bytes());
    body.extend(std::iter::repeat_n([0, 128, 255, 127], frames).flatten());
    let mut producer = Outgoing::new(4, body, MessageLimits::default()).unwrap();
    let complete = Reassembler::new(MessageLimits::default())
        .push(
            &producer.next_record().unwrap(),
            ReceiveStamp::new(100).unwrap(),
        )
        .unwrap()
        .unwrap();
    t.apply(
        PlayerEvent::decode(&complete, true).unwrap().unwrap(),
        binding(),
        true,
        None,
    )
}

#[test]
fn same_format_start_retains_pcm_and_end_clears_without_finishing() {
    let mut t = timeline(TimelineLimits::default());
    start(&mut t);
    audio(&mut t, 1000, 1).unwrap();
    let before = t.usage();
    let generation = t.generation();
    start(&mut t);
    assert_eq!(t.usage(), before);
    assert_eq!(t.generation(), generation);
    let chunk = t.take_chunk().unwrap();
    assert_eq!(chunk.samples(), &[i16::MIN, i16::MAX]);
    assert_eq!(chunk.format(), StreamFormat::PCM);
    assert_eq!(chunk.original_frames(), 1);
    assert_eq!(chunk.arrival().microseconds(), 100);
    assert_eq!(t.usage().allocated_frames, 1);
    assert!(!format!("{chunk:?}").contains("-32768"));
    assert!(matches!(
        deliver(&mut t, "stream/end", json!({})).unwrap(),
        TimelineAction::Ended
    ));
    assert!(!t.is_current(&chunk));
    assert_eq!(t.usage().allocated_frames, 1);
    t.release_chunk(chunk).unwrap();
    assert_eq!(t.usage(), TimelineUsage::default());
    assert_eq!(
        audio(&mut t, 2000, 1).unwrap_err(),
        PlayerError::InactiveStream
    );
    start(&mut t);
    assert_ne!(t.generation(), generation);
}

#[test]
fn full_clear_retains_format_and_keeps_transferred_allocation_charged() {
    let mut t = timeline(TimelineLimits::new(1000, 10, 4).unwrap());
    start(&mut t);
    audio(&mut t, 1000, 3).unwrap();
    let chunk = t.take_chunk().unwrap();
    audio(&mut t, 2000, 3).unwrap();
    deliver(&mut t, "stream/clear", json!({"server_transmitted":2})).unwrap();
    assert_eq!(t.format(), Some(StreamFormat::PCM));
    assert_eq!(t.usage().wire_bytes, 0);
    assert_eq!(t.usage().allocated_frames, 3);
    assert!(!t.is_current(&chunk));
    audio(&mut t, 3000, 7).unwrap();
    assert_eq!(
        audio(&mut t, 4000, 1).unwrap_err(),
        PlayerError::LocalBudget
    );
    t.release_chunk(chunk).unwrap();
    audio(&mut t, 4000, 1).unwrap();
}

#[test]
fn partial_clear_keeps_straddling_whole_chunk_and_trims_replacement_by_rational_endpoint() {
    let mut t = timeline(TimelineLimits::default());
    start(&mut t);
    audio(&mut t, 1000, 480).unwrap();
    audio(&mut t, 11000, 480).unwrap();
    let event = PlayerEvent::Clear {
        server_transmitted_us: 2,
        from_timestamp_us: Some(11000),
        arrival: ReceiveStamp::new(100).unwrap(),
    };
    let result = t
        .apply(
            event,
            binding(),
            true,
            Some(ServerPosition::new(11500, 1).unwrap()),
        )
        .unwrap();
    assert!(matches!(
        result,
        TimelineAction::Cleared(ClearOutcome {
            cutoff: CutoffEvidence::RetainedChunk,
            ..
        })
    ));
    audio(&mut t, 11000, 100).unwrap();
    let kept = t.take_chunk().unwrap();
    assert_eq!(kept.original_frames(), 480);
    assert_eq!(kept.samples().len(), 960);
    t.release_chunk(kept).unwrap();
    let replacement = t.take_chunk().unwrap();
    assert_eq!(replacement.server_timestamp_us(), 11000);
    assert_eq!(replacement.trimmed_frames(), 25);
    assert_eq!(replacement.frames(), 75);
    assert_eq!(
        replacement.position(),
        ServerPosition::new(11000, 25).unwrap()
    );
    t.release_chunk(replacement).unwrap();
    // An earlier chunk crosses the cutoff. Keep all of its samples.
    let mut t = timeline(TimelineLimits::default());
    start(&mut t);
    audio(&mut t, 1000, 480).unwrap();
    let event = PlayerEvent::Clear {
        server_transmitted_us: 2,
        from_timestamp_us: Some(5000),
        arrival: ReceiveStamp::new(100).unwrap(),
    };
    let result = t.apply(event, binding(), true, None).unwrap();
    assert!(matches!(
        result,
        TimelineAction::Cleared(ClearOutcome {
            cutoff: CutoffEvidence::NotRetained,
            ..
        })
    ));
    audio(&mut t, 5000, 480).unwrap();
    let kept = t.take_chunk().unwrap();
    assert_eq!(kept.frames(), 480);
    t.release_chunk(kept).unwrap();
    let replacement = t.take_chunk().unwrap();
    assert_eq!(replacement.trimmed_frames(), 288);
}

#[test]
fn protocol_history_and_allocation_have_independent_exact_release() {
    let mut t = timeline(TimelineLimits::new(34, 2, 2).unwrap());
    start(&mut t);
    audio(&mut t, 1000, 1).unwrap();
    let chunk = t.take_chunk().unwrap();
    t.release_chunk(chunk).unwrap();
    assert_eq!(t.usage().allocated_frames, 0);
    assert_eq!(t.usage().wire_bytes, 17);
    audio(&mut t, 2000, 1).unwrap();
    assert_eq!(
        audio(&mut t, 3000, 1).unwrap_err(),
        PlayerError::LocalBudget
    );
    t.advance_server_time(ServerPosition::new(1020, 0).unwrap(), 0)
        .unwrap();
    assert_eq!(t.usage().wire_bytes, 34);
    t.advance_server_time(ServerPosition::new(1021, 0).unwrap(), 0)
        .unwrap();
    assert_eq!(t.usage().wire_bytes, 17);
    audio(&mut t, 3000, 1).unwrap();
    assert_eq!(t.usage().allocated_frames, 2);
    t.advance_server_time(ServerPosition::new(5000, 0).unwrap(), 0)
        .unwrap();
    assert_eq!(t.usage().wire_bytes, 0);
    assert_eq!(t.usage().allocated_frames, 2);
    assert_eq!(
        audio(&mut t, 6000, 1).unwrap_err(),
        PlayerError::LocalBudget
    );
}

#[test]
fn tiny_chunks_use_cumulative_rational_positions_and_reject_real_overlap() {
    let mut t = timeline(TimelineLimits::default());
    start(&mut t);
    for timestamp in [1000, 1020, 1041, 1062, 1083, 1104] {
        audio(&mut t, timestamp, 1).unwrap();
    }
    assert_eq!(audio(&mut t, 1104, 1).unwrap_err(), PlayerError::Overlap);
    for frame in 0..6 {
        let chunk = t.take_chunk().unwrap();
        assert_eq!(chunk.position(), ServerPosition::new(1000, frame).unwrap());
        t.release_chunk(chunk).unwrap();
    }
}

#[test]
fn zero_frames_unavailable_audio_and_cancellation_stay_bounded() {
    let mut t = timeline(TimelineLimits::new(26, 1, 2).unwrap());
    start(&mut t);
    assert!(matches!(
        audio(&mut t, 1000, 0).unwrap(),
        TimelineAction::NoAudio
    ));
    assert!(t.take_chunk().is_none());
    assert_eq!(t.usage().wire_bytes, 13);
    audio(&mut t, 1000, 0).unwrap();
    assert_eq!(
        audio(&mut t, 1000, 0).unwrap_err(),
        PlayerError::LocalBudget
    );
    t.cancel().unwrap();
    assert_eq!(t.usage(), TimelineUsage::default());
    t.set_participation(true, true).unwrap();
    start(&mut t);
    let event = PlayerEvent::Audio {
        frame: earph_sendspin::PlayerAudioFrame {
            server_timestamp_us: 1000,
            send_ahead_us: 1,
            payload: &[0; 4],
        },
        arrival: ReceiveStamp::new(100).unwrap(),
    };
    assert!(matches!(
        t.apply(event, binding(), false, None).unwrap(),
        TimelineAction::Discarded
    ));
    assert_eq!(t.usage().allocated_frames, 0);
    assert_eq!(t.usage().wire_bytes, 17);
    let generation = t.generation();
    t.set_participation(false, true).unwrap();
    assert_ne!(t.generation(), generation);
    assert_eq!(t.usage(), TimelineUsage::default());
    assert!(TimelineLimits::new(1048577, 1, 1).is_err());
    assert!(TimelineLimits::new(1, 262145, 1).is_err());
    assert!(TimelineLimits::new(1, 1, 513).is_err());
    assert_eq!(
        t.apply(
            PlayerEvent::End {
                arrival: ReceiveStamp::new(100).unwrap()
            },
            PlayerBinding::new(Binding::new([8; 32], 4, 2), 7, 8),
            false,
            None
        )
        .unwrap_err(),
        PlayerError::BindingMismatch
    );
}

#[test]
fn completion_accounting_uses_original_timestamp_after_subframe_grid_alignment() {
    let mut t = timeline(TimelineLimits::default());
    start(&mut t);
    audio(&mut t, 1000, 1).unwrap();
    audio(&mut t, 1020, 1).unwrap();
    for _ in 0..2 {
        let chunk = t.take_chunk().unwrap();
        t.release_chunk(chunk).unwrap();
    }
    // Original completion is 1020 + 20 5/6 us, although render position starts at 1020 5/6.
    t.advance_server_time(ServerPosition::new(1041, 0).unwrap(), 0)
        .unwrap();
    assert_eq!(t.usage(), TimelineUsage::default());
}

#[test]
fn successive_partial_clears_preserve_known_irretractable_audio() {
    let mut t = timeline(TimelineLimits::default());
    start(&mut t);
    audio(&mut t, 1000, 1).unwrap();
    let clear = PlayerEvent::Clear {
        server_transmitted_us: 1,
        from_timestamp_us: Some(1000),
        arrival: ReceiveStamp::new(100).unwrap(),
    };
    t.apply(
        clear,
        binding(),
        true,
        Some(ServerPosition::new(2000, 0).unwrap()),
    )
    .unwrap();
    t.apply(clear, binding(), true, None).unwrap();
    assert_eq!(audio(&mut t, 1000, 1).unwrap(), TimelineAction::NoAudio);
    assert!(t.take_chunk().is_none());
}

#[test]
fn fixed_connection_delay_protects_released_accounting() {
    let mut t = timeline(TimelineLimits::default());
    start(&mut t);
    audio(&mut t, 1000, 1).unwrap();
    t.advance_server_time(ServerPosition::new(500, 0).unwrap(), 100)
        .unwrap();
    assert!(
        t.advance_server_time(ServerPosition::new(600, 0).unwrap(), 0)
            .is_err()
    );
}

#[test]
fn server_clock_order_protects_released_accounting() {
    let mut t = timeline(TimelineLimits::default());
    start(&mut t);
    audio(&mut t, 1000, 1).unwrap();
    t.advance_server_time(ServerPosition::new(500, 0).unwrap(), 100)
        .unwrap();
    assert!(
        t.advance_server_time(ServerPosition::new(499, 0).unwrap(), 100)
            .is_err()
    );
}

#[test]
fn independent_descriptor_and_sample_limits_refuse_without_consuming_other_credits() {
    let mut t = timeline(TimelineLimits::new(1000, 10, 1).unwrap());
    start(&mut t);
    audio(&mut t, 1000, 1).unwrap();
    let usage = t.usage();
    assert_eq!(
        audio(&mut t, 2000, 1).unwrap_err(),
        PlayerError::LocalBudget
    );
    assert_eq!(t.usage(), usage);
    let mut t = timeline(TimelineLimits::new(1000, 1, 10).unwrap());
    start(&mut t);
    audio(&mut t, 1000, 1).unwrap();
    let usage = t.usage();
    assert_eq!(
        audio(&mut t, 2000, 1).unwrap_err(),
        PlayerError::LocalBudget
    );
    assert_eq!(t.usage(), usage);
    let chunk = t.take_chunk().unwrap();
    t.release_chunk(chunk).unwrap();
    audio(&mut t, 2000, 1).unwrap();
    assert_eq!(t.usage().wire_bytes, 34);
    assert_eq!(
        ServerPosition::new(MAX_TIME_US, 1).unwrap_err(),
        PlayerError::NumericRange
    );
}

#[test]
fn partial_clear_revokes_selected_transferred_chunks_but_keeps_prior_chunks_current() {
    let mut t = timeline(TimelineLimits::default());
    start(&mut t);
    audio(&mut t, 1000, 10).unwrap();
    let prior = t.take_chunk().unwrap();
    audio(&mut t, 2000, 10).unwrap();
    let removed = t.take_chunk().unwrap();
    deliver(
        &mut t,
        "stream/clear",
        json!({"server_transmitted":1,"from_timestamp":2000}),
    )
    .unwrap();
    assert!(t.is_current(&prior));
    assert!(!t.is_current(&removed));
    assert_eq!(t.usage().allocated_frames, 20);
    assert_eq!(t.usage().wire_bytes, 53);
    t.release_chunk(removed).unwrap();
    t.release_chunk(prior).unwrap();
    assert_eq!(t.usage().allocated_frames, 0);
    assert_eq!(t.usage().wire_bytes, 53);
    t.advance_server_time(ServerPosition::new(2000, 0).unwrap(), 0)
        .unwrap();
    assert_eq!(t.usage(), TimelineUsage::default());
}

#[test]
fn descriptor_storage_is_bounded_and_observable_for_downstream_preparation() {
    let mut t = timeline(TimelineLimits::new(1000, 10, 2).unwrap());
    let metadata = t.metadata_capacity_bytes();
    assert!(metadata > 0);
    start(&mut t);
    audio(&mut t, 1000, 1).unwrap();
    audio(&mut t, 2000, 1).unwrap();
    assert_eq!(t.metadata_capacity_bytes(), metadata);
    t.cancel().unwrap();
    assert_eq!(t.metadata_capacity_bytes(), metadata);
}

#[test]
fn zero_frames_beyond_clear_floor_cannot_erase_irretractable_audio() {
    let mut t = timeline(TimelineLimits::new(1000, 10, 3).unwrap());
    start(&mut t);
    audio(&mut t, 1000, 1).unwrap();
    let clear = PlayerEvent::Clear {
        server_transmitted_us: 1,
        from_timestamp_us: Some(1000),
        arrival: ReceiveStamp::new(100).unwrap(),
    };
    t.apply(
        clear,
        binding(),
        true,
        Some(ServerPosition::new(2000, 0).unwrap()),
    )
    .unwrap();
    assert_eq!(audio(&mut t, 3000, 0).unwrap(), TimelineAction::NoAudio);
    assert_eq!(t.usage().wire_bytes, 13);
    assert_eq!(t.usage().allocated_frames, 0);
    assert_eq!(audio(&mut t, 1000, 1).unwrap(), TimelineAction::NoAudio);
    assert!(t.take_chunk().is_none());
    assert_eq!(t.usage().wire_bytes, 30);
    audio(&mut t, 3000, 0).unwrap();
    assert_eq!(
        audio(&mut t, 3000, 0).unwrap_err(),
        PlayerError::LocalBudget
    );
}

#[test]
fn owned_samples_move_once_while_the_chunk_keeps_metadata_and_release_credits() {
    let mut t = timeline(TimelineLimits::new(1000, 10, 3).unwrap());
    start(&mut t);
    audio(&mut t, 1000, 2).unwrap();
    let mut chunk = t.take_chunk().unwrap();
    let pointer = chunk.samples().as_ptr();
    let usage = t.usage();
    let position = chunk.position();
    let end = chunk.end_position();
    let revision = chunk.format_revision();
    let storage = chunk.take_samples().unwrap();
    assert_eq!(storage.as_ptr(), pointer);
    assert_eq!(storage, &[i16::MIN, i16::MAX, i16::MIN, i16::MAX]);
    assert!(chunk.take_samples().is_none());
    assert!(chunk.samples().is_empty());
    assert_eq!(chunk.frames(), 2);
    assert_eq!(chunk.original_frames(), 2);
    assert_eq!(chunk.trimmed_frames(), 0);
    assert_eq!(chunk.position(), position);
    assert_eq!(chunk.end_position(), end);
    assert_eq!(chunk.format_revision(), revision);
    assert_eq!(chunk.server_timestamp_us(), 1000);
    assert_eq!(chunk.wire_bytes(), 21);
    assert_eq!(chunk.arrival().microseconds(), 100);
    assert_eq!(t.usage(), usage);
    assert!(t.is_current(&chunk));
    let foreign = PlayerTimeline::new(
        PlayerBinding::new(binding().clock(), 7, 9),
        TimelineLimits::default(),
    );
    assert!(!foreign.is_current(&chunk));
    t.advance_server_time(ServerPosition::new(2000, 0).unwrap(), 0)
        .unwrap();
    assert_eq!(t.usage().wire_bytes, 0);
    assert_eq!(t.usage().allocated_frames, 2);
    drop(storage);
    t.release_chunk(chunk).unwrap();
    assert_eq!(t.usage(), TimelineUsage::default());
}

#[test]
fn moved_storage_keeps_credits_and_identity_through_partial_full_clear_and_cancel() {
    for operation in ["partial", "full", "cancel"] {
        let mut t = timeline(TimelineLimits::new(1000, 2, 3).unwrap());
        start(&mut t);
        audio(&mut t, 1000, 2).unwrap();
        let mut chunk = t.take_chunk().unwrap();
        let storage = chunk.take_samples().unwrap();
        let old_binding = chunk.binding();
        let old_generation = chunk.generation();
        match operation {
            "partial" => {
                deliver(
                    &mut t,
                    "stream/clear",
                    json!({"server_transmitted":1,"from_timestamp":1000}),
                )
                .unwrap();
            }
            "full" => {
                deliver(&mut t, "stream/clear", json!({"server_transmitted":1})).unwrap();
            }
            _ => {
                t.cancel().unwrap();
            }
        }
        assert!(!t.is_current(&chunk));
        assert_eq!(chunk.binding(), old_binding);
        assert_eq!(chunk.generation(), old_generation);
        assert_ne!(t.generation(), old_generation);
        assert_eq!(t.usage().allocated_frames, 2);
        assert_eq!(t.usage().allocated_bytes, storage.capacity() * 2);
        assert_eq!(t.usage().wire_bytes, 0);
        assert_eq!(t.usage().descriptors, 1);
        if operation == "cancel" {
            t.set_participation(true, true).unwrap();
            start(&mut t);
        }
        assert_eq!(
            audio(&mut t, 3000, 1).unwrap_err(),
            PlayerError::LocalBudget
        );
        drop(storage);
        t.release_chunk(chunk).unwrap();
        assert_eq!(t.usage(), TimelineUsage::default());
        audio(&mut t, 3000, 1).unwrap();
    }
}

#[path = "../../earph-engine/tests/support/allocations.rs"]
mod allocations;

#[test]
fn repeated_decoded_chunks_read_and_return_their_storage_without_heap_traffic() {
    let frames = 1_200;
    let mut timeline = timeline(TimelineLimits::new(20_000, frames * 2, 2).unwrap());
    start(&mut timeline);
    let first = [0x01, 0x80, 0xfe, 0x7f].repeat(frames);
    let second = [0x17, 0x00, 0xcd, 0xff].repeat(frames);
    let arrival = ReceiveStamp::new(100).unwrap();
    let mut timestamp = 1_000;
    let mut batch = |bytes: &[u8], expected: [i16; 2]| {
        for _ in 0..2 {
            let event = PlayerEvent::Audio {
                frame: earph_sendspin::PlayerAudioFrame {
                    server_timestamp_us: timestamp,
                    send_ahead_us: 150_000,
                    payload: bytes,
                },
                arrival,
            };
            assert_eq!(
                timeline.apply(event, binding(), true, None).unwrap(),
                TimelineAction::Queued
            );
            timestamp += 25_000;
        }
        for _ in 0..2 {
            let chunk = timeline.take_chunk().unwrap();
            assert_eq!(chunk.samples().len(), 2 * frames);
            assert!(
                chunk
                    .samples()
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .all(|pair| *pair == expected)
            );
            timeline.release_chunk(chunk).unwrap();
        }
        assert_eq!(timeline.usage().allocated_bytes, 0);
        assert_eq!(timeline.usage().wire_bytes, 2 * (4 * frames + 13));
        timeline
            .advance_server_time(ServerPosition::new(timestamp, 0).unwrap(), 0)
            .unwrap();
        assert_eq!(timeline.usage(), TimelineUsage::default());
    };
    batch(&first, [-32_767, 32_766]);
    let (_, counts) = allocations::tracked(|| batch(&second, [23, -51]));
    assert_eq!(counts, allocations::AllocationCounts::default());
}

#[test]
fn a_geometry_change_reclaims_spares_and_revoked_storage_returns_without_reuse() {
    let mut t = timeline(TimelineLimits::new(1000, 10, 3).unwrap());
    start(&mut t);
    audio(&mut t, 1000, 5).unwrap();
    audio(&mut t, 2000, 5).unwrap();
    let first = t.take_chunk().unwrap();
    let second = t.take_chunk().unwrap();
    t.release_chunk(first).unwrap();
    t.release_chunk(second).unwrap();
    t.advance_server_time(ServerPosition::new(3000, 0).unwrap(), 0)
        .unwrap();

    // A full-budget replacement must remain admissible after smaller buffers return.
    let payload = [0; 40];
    let event = PlayerEvent::Audio {
        frame: earph_sendspin::PlayerAudioFrame {
            server_timestamp_us: 4000,
            send_ahead_us: 150_000,
            payload: &payload,
        },
        arrival: ReceiveStamp::new(100).unwrap(),
    };
    let (result, resize) = allocations::tracked(|| t.apply(event, binding(), true, None));
    assert_eq!(result.unwrap(), TimelineAction::Queued);
    assert_eq!(
        resize,
        allocations::AllocationCounts {
            allocations: 1,
            frees: 2
        }
    );
    let last = t.take_chunk().unwrap();
    t.cancel().unwrap();
    assert_eq!(t.usage().allocated_frames, 10);
    let (release, cancelled) = allocations::tracked(|| t.release_chunk(last));
    release.unwrap();
    assert_eq!(
        cancelled,
        allocations::AllocationCounts {
            allocations: 0,
            frees: 1
        }
    );
    assert_eq!(t.usage(), TimelineUsage::default());
}

#[test]
fn same_binding_timelines_only_accept_their_own_leases() {
    let mut small = timeline(TimelineLimits::new(1000, 1, 2).unwrap());
    let mut large = timeline(TimelineLimits::new(1000, 100, 2).unwrap());
    start(&mut small);
    start(&mut large);
    audio(&mut small, 1000, 1).unwrap();
    audio(&mut large, 1000, 100).unwrap();
    let local = small.take_chunk().unwrap();
    let foreign = large.take_chunk().unwrap();
    let usage = small.usage();
    assert_eq!(small.release_chunk(foreign), Err(PlayerError::UnknownChunk));
    assert_eq!(small.usage(), usage);
    assert!(small.is_current(&local));
    assert!(!large.is_current(&local));
    small.release_chunk(local).unwrap();
    assert_eq!(small.usage().allocated_frames, 0);
}

fn render_audio(
    t: &mut RendererTimeline,
    time: i64,
    data: &[u8],
) -> Result<TimelineAction, PlayerError> {
    t.apply(
        PlayerEvent::Audio {
            frame: earph_sendspin::PlayerAudioFrame {
                server_timestamp_us: time,
                send_ahead_us: 150_000,
                payload: data,
            },
            arrival: ReceiveStamp::new(100).unwrap(),
        },
        binding(),
        true,
        None,
    )
}

fn render_timeline(frames: usize) -> RendererTimeline {
    let mut timeline =
        RendererTimeline::prepare(binding(), TimelineLimits::new(1000, frames, 8).unwrap())
            .unwrap();
    timeline.set_participation(true, true).unwrap();
    renderer_start(&mut timeline, StreamFormat::PCM);
    timeline
}

fn renderer_start(timeline: &mut RendererTimeline, format: StreamFormat) {
    timeline
        .apply(
            PlayerEvent::Start {
                server_transmitted_us: 0,
                format,
                arrival: ReceiveStamp::new(100).unwrap(),
            },
            binding(),
            true,
            None,
        )
        .unwrap();
}

#[test]
fn packed_24_uses_the_negotiated_stride_and_shares_capacity_with_a_held_16_bit_chunk() {
    let mut timeline = render_timeline(4);
    render_audio(&mut timeline, 100, &[0xff, 0x7f, 0, 0x80]).unwrap();
    let head = timeline.take_chunk().unwrap();
    renderer_start(&mut timeline, StreamFormat::PCM24);
    let before = timeline.usage();
    assert_eq!(
        render_audio(&mut timeline, 500, &[0; 4]),
        Err(PlayerError::IncompleteFrame)
    );
    assert_eq!(timeline.usage(), before);
    render_audio(&mut timeline, 500, &[0; 12]).unwrap();
    assert_eq!(timeline.usage().allocated_frames, 3);
    assert_eq!(timeline.usage().allocated_bytes, 16);
    assert_eq!(head.format(), StreamFormat::PCM);
    assert!(
        timeline
            .frames_i32(&head, 0..1)
            .unwrap()
            .eq([[32767, -32768]])
    );
    assert!(
        timeline
            .frames(&head, 0..1)
            .unwrap()
            .copied()
            .eq([[32767, -32768]])
    );
    timeline
        .advance_server_time(ServerPosition::new(1000, 0).unwrap(), 0)
        .unwrap();
    assert_eq!(
        render_audio(&mut timeline, 1000, &[0; 6]),
        Err(PlayerError::LocalBudget)
    );
    timeline.release_chunk(head).unwrap();
    let second = timeline.take_chunk().unwrap();
    assert_eq!(second.frames(), 2);
    timeline.release_chunk(second).unwrap();
    assert_eq!(timeline.usage(), TimelineUsage::default());
}

#[test]
fn renderer_retains_each_packed_24_bit_after_trimming_and_cancellation() {
    let mut timeline = render_timeline(6);
    renderer_start(&mut timeline, StreamFormat::PCM24);
    let stamp = ReceiveStamp::new(100).unwrap();
    let samples = [
        [99, 0, 0, 99, 0, 0],
        [0, 0, 0x80, 0xff, 0xff, 0x7f],
        [0xff, 0xff, 0xff, 1, 0, 0],
        [0x56, 0x34, 0x12, 0xaa, 0xcb, 0xed],
    ];
    let (_, counts) = allocations::tracked(|| {
        timeline
            .apply(
                PlayerEvent::Clear {
                    server_transmitted_us: 0,
                    from_timestamp_us: Some(1000),
                    arrival: stamp,
                },
                binding(),
                true,
                Some(ServerPosition::new(1000, 1).unwrap()),
            )
            .unwrap();
        render_audio(&mut timeline, 1000, samples.as_flattened()).unwrap();
        let tail = timeline.take_chunk().unwrap();
        assert_eq!(tail.format(), StreamFormat::PCM24);
        assert_eq!(tail.frames(), 3);
        assert_eq!(timeline.usage().allocated_bytes, 20);
        assert!(matches!(
            timeline.frames(&tail, 0..3),
            Err(PlayerError::UnsupportedFormat)
        ));
        renderer_start(&mut timeline, StreamFormat::PCM);
        render_audio(&mut timeline, 2000, &[1, 0, 2, 0]).unwrap();
        timeline.cancel().unwrap();
        assert!(!timeline.is_current(&tail));
        assert_eq!(timeline.usage().allocated_bytes, 20);
        assert!(timeline.frames_i32(&tail, 0..3).unwrap().eq([
            [-8_388_608, 8_388_607],
            [-1, 1],
            [0x123456, -0x123456],
        ]));
        assert!(
            timeline
                .frames_i32(&tail, 2..3)
                .unwrap()
                .eq([[0x123456, -0x123456]])
        );
        assert!(matches!(
            timeline.frames_i32(&tail, 0..4),
            Err(PlayerError::NumericRange)
        ));
        timeline.release_chunk(tail).unwrap();
        assert_eq!(timeline.usage(), TimelineUsage::default());
    });
    assert_eq!(counts, allocations::AllocationCounts::default());
}

#[test]
fn owned_16_bit_timeline_refuses_a_24_bit_start_and_keeps_its_active_format() {
    let mut t = timeline(TimelineLimits::default());
    start(&mut t);
    audio(&mut t, 1000, 1).unwrap();
    let generation = t.generation();
    let result = t.apply(
        PlayerEvent::Start {
            server_transmitted_us: 1,
            format: StreamFormat::PCM24,
            arrival: ReceiveStamp::new(100).unwrap(),
        },
        binding(),
        true,
        None,
    );
    assert_eq!(result, Err(PlayerError::UnsupportedFormat));
    assert_eq!(t.generation(), generation);
    assert_eq!(t.format(), Some(StreamFormat::PCM));
    let mut head = t.take_chunk().unwrap();
    assert_eq!(head.format_revision(), 1);
    assert_eq!(head.take_samples().unwrap(), [i16::MIN, i16::MAX]);
    t.release_chunk(head).unwrap();
}

#[test]
fn renderer_accepts_five_five_then_ten_and_wraps_without_heap_traffic() {
    let mut t = render_timeline(10);
    let small = [1, 0, 255, 255].repeat(5);
    let large = [2, 0, 254, 255].repeat(10);
    let wrap = [4u8, 5, 6, 7].map(|v| [v, 0, 0xff, 0xff]).concat();
    let (_, counts) = allocations::tracked(|| {
        render_audio(&mut t, 1000, &small).unwrap();
        let head = t.take_chunk().unwrap();
        render_audio(&mut t, 2000, &small).unwrap();
        assert!(t.take_chunk().is_none());
        assert_eq!(
            render_audio(&mut t, 3000, &large[..4]),
            Err(PlayerError::LocalBudget)
        );
        t.release_chunk(head).unwrap();
        let next = t.take_chunk().unwrap();
        t.release_chunk(next).unwrap();
        render_audio(&mut t, 2200, &large).unwrap();
        let whole = t.take_chunk().unwrap();
        assert!(t.frames(&whole, 0..10).unwrap().copied().eq([[2, -2]; 10]));
        t.release_chunk(whole).unwrap();
        // The head remains live while the next packet crosses the storage boundary.
        render_audio(&mut t, 3000, &small[..12]).unwrap();
        render_audio(&mut t, 3200, &small).unwrap();
        let first = t.take_chunk().unwrap();
        t.release_chunk(first).unwrap();
        render_audio(&mut t, 3400, &wrap).unwrap();
        let middle = t.take_chunk().unwrap();
        t.release_chunk(middle).unwrap();
        let wrapped = t.take_chunk().unwrap();
        assert!(t.frames(&wrapped, 0..4).unwrap().copied().eq([
            [4, -1],
            [5, -1],
            [6, -1],
            [7, -1]
        ]));
        t.release_chunk(wrapped).unwrap();
    });
    assert_eq!(counts, allocations::AllocationCounts::default());
}

#[test]
fn renderer_clear_preserves_the_held_lease_and_compacts_an_earlier_timestamp_replacement() {
    let mut t = render_timeline(10);
    let frame = [1, 0, 255, 255];
    let repeated = [2, 0, 254, 255].repeat(10);
    let clear = |time| PlayerEvent::Clear {
        server_transmitted_us: 0,
        from_timestamp_us: Some(time),
        arrival: ReceiveStamp::new(100).unwrap(),
    };
    let (_, counts) = allocations::tracked(|| {
        render_audio(&mut t, 1000, &frame).unwrap();
        let head = t.take_chunk().unwrap();
        render_audio(&mut t, 1100, &frame).unwrap();
        t.apply(clear(1200), binding(), true, None).unwrap();
        render_audio(&mut t, 1050, &repeated).unwrap();
        // The replacement starts earlier on the wire but its retained suffix follows the middle packet.
        t.apply(clear(1100), binding(), true, None).unwrap();
        assert!(t.is_current(&head));
        assert_eq!(
            t.frames(&head, 0..1).unwrap().next().copied(),
            Some([1, -1])
        );
        t.release_chunk(head).unwrap();
        let suffix = t.take_chunk().unwrap();
        assert_eq!(suffix.frames(), 6);
        assert!(
            t.frames(&suffix, 0..6)
                .unwrap()
                .all(|pair| *pair == [2, -2])
        );
        t.cancel().unwrap();
        assert!(!t.is_current(&suffix));
        assert_eq!(t.usage().allocated_frames, 6);
        t.set_participation(true, true).unwrap();
        t.apply(
            PlayerEvent::Start {
                server_transmitted_us: 3000,
                format: StreamFormat::PCM,
                arrival: ReceiveStamp::new(100).unwrap(),
            },
            binding(),
            true,
            None,
        )
        .unwrap();
        assert_eq!(
            render_audio(&mut t, 3000, &repeated[..20]),
            Err(PlayerError::LocalBudget)
        );
        render_audio(&mut t, 3000, &repeated[..16]).unwrap();
        assert!(t.take_chunk().is_none());
        t.release_chunk(suffix).unwrap();
        let after = t.take_chunk().unwrap();
        assert!(t.frames(&after, 0..4).unwrap().copied().eq([[2, -2]; 4]));
        t.release_chunk(after).unwrap();
        t.advance_server_time(ServerPosition::new(4000, 0).unwrap(), 0)
            .unwrap();
        assert_eq!(t.usage(), TimelineUsage::default());
    });
    assert_eq!(counts, allocations::AllocationCounts::default());
}
