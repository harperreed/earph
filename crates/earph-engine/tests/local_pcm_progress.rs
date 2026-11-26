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

    progress.publish(|| (epochs, latest));
    progress.invalidate();
    assert!(progress.take().is_none());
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

    let prior_owned = sample(&next, Some(&next), 17).into_observation(None).into();
    progress.publish(|| (epochs, prior_owned));
    progress.invalidate();
    let (_, after_owned) =
        tracked(|| progress.publish_pcm(epochs, || sample(&next, Some(&next), 18)));
    assert_eq!(
        [after_retirement, after_reset, after_owned],
        [AllocationCounts::default(); 3]
    );
}
