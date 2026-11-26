// ABOUTME: Counts publisher allocations and frees in the actual local PCM progress slot.
// ABOUTME: Checks that the host receives only the newest sample with precise track identities.
#[path = "support/allocations.rs"]
mod allocations;
#[path = "../src/worker/local_progress.rs"]
mod local_progress;

use allocations::{AllocationCounts, tracked};
use earph_core::{
    audio::{ChannelLayout, PcmFormat, PcmRepresentation},
    control::OutputBackend,
    ids::{Epochs, QueueEntryId},
    queue::{PreparationStatus, QueueEntry},
    session::{BackendObservation, PlaybackLoad, PreservationState},
};
use local_progress::{LocalProgress, PcmProgress};
use std::sync::Arc;

fn track(id: &str) -> Arc<QueueEntry> {
    Arc::new(QueueEntry {
        id: QueueEntryId::new(id).unwrap(),
        path: "fixture.wav".into(),
        status: PreparationStatus::Unprepared,
    })
}

fn sample(source: &Arc<QueueEntry>, audible: Option<&Arc<QueueEntry>>, n: u64) -> PcmProgress {
    let format =
        PcmFormat::new(48_000, ChannelLayout::Stereo, PcmRepresentation::Signed24).unwrap();
    PcmProgress {
        processing: None,
        source: (&source.id).into(),
        source_position: n + 16,
        audible: audible.map(|entry| ((&entry.id).into(), n)),
        format,
        submitted_frames: n + 8,
        consumed_frames: Some(n + 2),
        backend_delay_frames: Some(6),
        consumption_basis: "fixture counter",
        output_activity: None,
        load: PlaybackLoad::unsupported(),
        input_peak: Some(0.125),
        output_peak: Some(0.25),
        modified: true,
        backend: BackendObservation {
            backend: OutputBackend::Alsa,
            device_identity_sha256: None,
            audio_storage_bytes: 768,
            client_format: format.into(),
            device_format: None,
            measurement_boundary: "fixture output",
            preservation: PreservationState::Unverified,
        },
    }
}

#[test]
fn available_plain_pcm_publication_and_unread_overwrite_do_not_allocate_or_free() {
    let progress = LocalProgress::default();
    #[cfg(target_os = "linux")]
    progress
        .native_generation
        .store(7, std::sync::atomic::Ordering::Release);
    let entry = track(&"é".repeat(64));
    let old = track("previously-submitted");
    let epochs = Epochs {
        session: 7,
        stream: 3,
    };
    let (_, first) = tracked(|| progress.publish_pcm(epochs, || sample(&entry, Some(&entry), 5)));
    let (_, overwrite) = tracked(|| progress.publish_pcm(epochs, || sample(&entry, Some(&old), 9)));
    let (received_epochs, observation) = progress.take().unwrap();
    assert_eq!(received_epochs, epochs);
    let pcm = observation.pcm().unwrap();
    assert_eq!(pcm.source_entry_id, entry.id);
    assert_eq!(pcm.audible_entry_id.as_ref(), Some(&old.id));
    assert_eq!(pcm.source_position_frames, 25);
    assert_eq!(pcm.audible_source_position_frames, Some(9));
    assert_eq!((pcm.submitted_frames, pcm.consumed_frames), (17, Some(11)));
    assert_eq!(pcm.backend_delay_frames, Some(6));
    assert_eq!(pcm.consumption_basis, "fixture counter");
    assert_eq!((pcm.input_peak, pcm.output_peak), (Some(0.125), Some(0.25)));
    assert!(pcm.modified);
    assert!(pcm.processing.is_none());
    assert_eq!(pcm.load, PlaybackLoad::unsupported());
    let backend = pcm.backend.as_ref().unwrap();
    assert_eq!(backend.client_format, pcm.format.into());
    assert_eq!(backend.audio_storage_bytes, 768);
    assert_eq!(backend.measurement_boundary, "fixture output");
    assert!(progress.take().is_none());

    let (_, after_take) = tracked(|| progress.publish_pcm(epochs, || sample(&entry, None, 12)));
    let latest = progress.take().unwrap().1;
    assert_eq!(latest.pcm().unwrap().audible_entry_id, None);
    assert_eq!(latest.pcm().unwrap().audible_source_position_frames, None);

    progress.publish_pcm(epochs, || sample(&entry, None, 12));
    progress.invalidate();
    assert!(progress.take().is_none());
    // Publishing or invalidating telemetry leaves the open output generation alone.
    #[cfg(target_os = "linux")]
    assert_eq!(
        progress
            .native_generation
            .load(std::sync::atomic::Ordering::Acquire),
        7
    );
    assert_eq!(
        [first, overwrite, after_take],
        [AllocationCounts::default(); 3]
    );
}

#[test]
fn replacement_period_does_not_reclaim_retired_progress_or_cleared_spans() {
    let progress = LocalProgress::default();
    let epochs = Epochs {
        session: 9,
        stream: 2,
    };
    let next = track("next");
    let old = track("retired");
    progress.publish_pcm(epochs, || sample(&old, Some(&old), 4));
    progress.invalidate();
    drop(old);
    let (_, after_retirement) =
        tracked(|| progress.publish_pcm(epochs, || sample(&next, Some(&next), 1)));

    let old_span = track("no-longer-in-span-history");
    progress.publish_pcm(epochs, || sample(&next, Some(&old_span), 7));
    drop(old_span);
    let (_, after_reset) =
        tracked(|| progress.publish_pcm(epochs, || sample(&next, Some(&next), 12)));

    let retired_dsd = track("replaced-dsd");
    progress.publish_dsd(epochs, dsd_sample(&retired_dsd.id, epochs, 16));
    drop(retired_dsd);
    progress.invalidate();
    let (_, after_dsd) =
        tracked(|| progress.publish_pcm(epochs, || sample(&next, Some(&next), 18)));
    assert_eq!(
        [after_retirement, after_reset, after_dsd],
        [AllocationCounts::default(); 3]
    );
}

#[test]
fn graph_progress_keeps_the_exact_hash_failure_node_timing_and_boundary() {
    use earph_core::{
        graph_control::PlaybackTiming, ids::NodeId, session::StreamingReplacementBoundary,
    };
    use local_progress::ProcessingProgress;
    let slot = LocalProgress::default();
    let entry = track("source");
    let node = NodeId::new("é".repeat(64)).unwrap();
    let hash = "a0".repeat(32);
    let epochs = Epochs {
        session: 1,
        stream: 3,
    };
    let boundary = Arc::new(StreamingReplacementBoundary {
        source_entry_id: entry.id.clone(),
        source_position_frames: 124,
        source_epochs: Epochs {
            session: 1,
            stream: 2,
        },
        discarded_output_frames: 7,
    });
    let publish = |n| {
        slot.publish_pcm(epochs, || {
            let mut pcm = sample(&entry, Some(&entry), n);
            pcm.processing = Some(ProcessingProgress {
                graph_hash: hash.as_str().into(),
                failure_node: Some(node.as_str().into()),
                timing: PlaybackTiming::SameRate {
                    latency_frames: 12,
                    tail_frames: 30,
                },
                resident_bytes: 2048,
                audio_payload_bytes: Some(512),
                streaming: None,
                source_boundary: Some(boundary.clone()),
                saturation_count: n,
                graph_peak: Some(0.75),
                prequantization_peak: Some(0.6),
            });
            pcm
        })
    };
    let (_, first) = tracked(|| publish(24));
    let (_, overwritten) = tracked(|| publish(27));
    let (actual_epochs, observation) = slot.take().unwrap();
    assert_eq!(actual_epochs, epochs);
    let processing = observation.pcm().unwrap().processing.as_ref().unwrap();
    assert_eq!(processing.graph_hash, hash);
    assert_eq!(processing.failure_node.as_ref(), Some(&node));
    assert_eq!(
        processing.timing,
        PlaybackTiming::SameRate {
            latency_frames: 12,
            tail_frames: 30
        }
    );
    assert_eq!(processing.resident_bytes, 2048);
    assert_eq!(processing.audio_payload_bytes, Some(512));
    assert_eq!(processing.saturation_count, 27);
    assert_eq!(processing.graph_peak, Some(0.75));
    assert_eq!(processing.prequantization_peak, Some(0.6));
    assert!(Arc::ptr_eq(
        processing.source_boundary.as_ref().unwrap(),
        &boundary
    ));
    assert!(processing.streaming.is_none());
    assert_eq!([first, overwritten], [AllocationCounts::default(); 2]);
}

fn dsd_sample(
    id: &QueueEntryId,
    epochs: Epochs,
    position: u64,
) -> earph_core::dop::DsdPlaybackObservation {
    use earph_core::dop::{
        DopCarrierFormat, DsdPlaybackObservation, DsdQualification, DsdSourceFormat,
    };
    let format = DsdSourceFormat::new(2_822_400, ChannelLayout::Stereo).unwrap();
    DsdPlaybackObservation {
        source_format: format,
        total_source_bits: 512,
        source_entry_id: id.clone(),
        source_position_bits: position,
        decoded_position_bits: position + 16,
        source_epochs: epochs,
        carrier_format: DopCarrierFormat::from_source(format),
        output: None,
        last_boundary: None,
        qualification: DsdQualification::Unverified,
        completion_basis: None,
    }
}

#[test]
fn dsd_publication_preserves_the_latest_position_without_boxing_on_the_worker() {
    use earph_core::session::LocalPlaybackObservation;
    let progress = LocalProgress::default();
    let entry = track("live-dsd");
    let epochs = Epochs {
        session: 3,
        stream: 7,
    };
    let observation = |position| dsd_sample(&entry.id, epochs, position);
    let (_, first) = tracked(|| progress.publish_dsd(epochs, observation(16)));
    let (_, overwrite) = tracked(|| progress.publish_dsd(epochs, observation(32)));
    let (received_epochs, received) = progress.take().unwrap();
    assert_eq!(received_epochs, epochs);
    let LocalPlaybackObservation::Dsd(received) = received else {
        panic!("expected a DSD observation");
    };
    assert_eq!(*received, observation(32));
    assert!(progress.take().is_none());
    assert_eq!([first, overwrite], [AllocationCounts::default(); 2]);
}
