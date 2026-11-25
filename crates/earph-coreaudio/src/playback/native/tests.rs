// ABOUTME: Invokes the real SDK callback ABI against owned AudioBufferList memory.
// ABOUTME: Proves delivery and safe silence without registering or starting hardware.
use super::*;
use objc2_core_audio_types::AudioBuffer;
use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

thread_local! {
    static HEAP: Cell<(bool, usize, usize)> = const { Cell::new((false,0,0)) };
}
struct TrackedAllocator;
// SAFETY: The allocator delegates every pointer and layout unchanged to System.
unsafe impl GlobalAlloc for TrackedAllocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let _ = HEAP.try_with(|heap| {
            let (enabled, allocations, frees) = heap.get();
            heap.set((enabled, allocations + usize::from(enabled), frees));
        });
        // SAFETY: Preserve the caller's valid allocation layout.
        unsafe { System.alloc(layout) }
    }
    unsafe fn dealloc(&self, pointer: *mut u8, layout: Layout) {
        let _ = HEAP.try_with(|heap| {
            let (enabled, allocations, frees) = heap.get();
            heap.set((enabled, allocations, frees + usize::from(enabled)));
        });
        // SAFETY: Forward the original pointer and layout to its owning allocator.
        unsafe { System.dealloc(pointer, layout) }
    }
}
#[global_allocator]
static ALLOCATOR: TrackedAllocator = TrackedAllocator;

fn without_heap(operation: impl FnOnce()) {
    HEAP.with(|heap| heap.set((true, 0, 0)));
    operation();
    let (_, allocations, frees) = HEAP.with(|heap| heap.replace((false, 0, 0)));
    assert_eq!(
        (allocations, frees),
        (0, 0),
        "callback allocated or freed storage"
    );
}

#[test]
fn actual_ring_audio_storage_is_observable_without_sdk_calls_or_heap_work() {
    for (route, bytes) in [
        (PlaybackRoute::StrictInteger, 24),
        (PlaybackRoute::Float32Compatibility, 32),
    ] {
        let producer = super::super::tests::producer(route);
        without_heap(|| assert_eq!(producer.ring.audio_storage_bytes().unwrap(), bytes));
    }
}

fn call(context: &mut Context, output: &mut AudioBufferList) {
    let mut stamp: AudioTimeStamp = unsafe { std::mem::zeroed() };
    call_at(context, output, &mut stamp);
}
fn call_at(context: &mut Context, output: &mut AudioBufferList, output_stamp: &mut AudioTimeStamp) {
    let mut stamp: AudioTimeStamp = unsafe { std::mem::zeroed() };
    let mut input = AudioBufferList {
        mNumberBuffers: 0,
        mBuffers: [AudioBuffer {
            mNumberChannels: 0,
            mDataByteSize: 0,
            mData: std::ptr::null_mut(),
        }],
    };
    // SAFETY: Each pointer addresses owned SDK storage for this synchronous callback invocation.
    without_heap(|| {
        // SAFETY: Every pointer targets owned SDK memory until this callback returns.
        unsafe {
            callback(
                1,
                NonNull::from(&mut stamp),
                NonNull::from(&mut input),
                NonNull::from(&mut stamp),
                NonNull::from(output),
                NonNull::from(output_stamp),
                std::ptr::from_mut(context).cast(),
            );
        }
    });
}

#[test]
fn sdk_output_timestamps_require_valid_flags_and_are_invalidated_between_starts() {
    use objc2_core_audio_types::AudioTimeStampFlags;
    let producer = super::super::tests::producer(PlaybackRoute::StrictInteger);
    producer.ring.enabled.store(true, Ordering::Release);
    producer.ring.finished.store(true, Ordering::Release);
    let mut context = Context {
        ring: producer.ring.clone(),
        channels: 2,
        timing: Timing::new(),
        entered: AtomicBool::new(false),
    };
    let mut bytes = [0_u8; 6];
    let mut output = AudioBufferList {
        mNumberBuffers: 1,
        mBuffers: [AudioBuffer {
            mNumberChannels: 2,
            mDataByteSize: 6,
            mData: bytes.as_mut_ptr().cast(),
        }],
    };
    // SAFETY: The SDK timestamp contains only numeric fields and accepts zero initialization.
    let mut stamp: AudioTimeStamp = unsafe { std::mem::zeroed() };
    stamp.mHostTime = 123456789;
    stamp.mSampleTime = 512.0;
    stamp.mFlags = AudioTimeStampFlags::SampleHostTimeValid;
    call_at(&mut context, &mut output, &mut stamp);
    assert_eq!(
        context.timing.snapshot().output_host_time_ticks,
        Some(123456789)
    );
    assert_eq!(
        context.timing.snapshot().output_sample_time_frames,
        Some(512.0)
    );
    context.timing.invalidate().unwrap();
    let invalidated = context.timing.snapshot();
    assert_eq!(invalidated.generation, 1);
    assert_eq!(invalidated.output_host_time_ticks, None);
    assert_eq!(invalidated.output_sample_time_frames, None);
    stamp.mFlags = AudioTimeStampFlags::NothingValid;
    call_at(&mut context, &mut output, &mut stamp);
    assert_eq!(context.timing.snapshot().output_host_time_ticks, None);
    stamp.mFlags = AudioTimeStampFlags::SampleHostTimeValid;
    stamp.mSampleTime = f64::NAN;
    call_at(&mut context, &mut output, &mut stamp);
    assert_eq!(
        context.timing.snapshot().output_host_time_ticks,
        Some(123456789)
    );
    assert_eq!(context.timing.snapshot().output_sample_time_frames, None);
}

#[test]
fn only_the_current_generation_last_payload_buffer_controls_scheduled_completion() {
    use objc2_core_audio_types::AudioTimeStampFlags;
    let timing = Timing::new();
    // SAFETY: The SDK timestamp contains only numeric fields and accepts zero initialization.
    let mut stamp: AudioTimeStamp = unsafe { std::mem::zeroed() };
    stamp.mHostTime = 10000;
    stamp.mSampleTime = 1024.0;
    stamp.mFlags = AudioTimeStampFlags::SampleHostTimeValid;
    without_heap(|| timing.record_buffer(&stamp, 16, 16, 512));
    let first = timing.observation().payload.unwrap();
    assert_eq!(first.delivered_frames, 16);
    assert_eq!(first.end_sample_frames, 1536.0);
    stamp.mSampleTime = 1536.0;
    stamp.mHostTime = 20000;
    timing.record_buffer(&stamp, 0, 16, 512);
    assert_eq!(
        timing.observation().payload.unwrap().start.sample_frames,
        1024.0
    );
    timing.invalidate().unwrap();
    assert!(timing.observation().payload.is_none());
    timing.record_buffer(&stamp, 0, 16, 512);
    assert!(timing.observation().payload.is_none());
    timing.record_buffer(&stamp, 8, 24, 512);
    assert_eq!(timing.observation().payload.unwrap().delivered_frames, 24);
    stamp.mFlags = AudioTimeStampFlags::SampleTimeValid;
    timing.record_buffer(&stamp, 8, 32, 512);
    assert!(timing.observation().payload.is_none());
}

#[test]
fn overlapping_sdk_callbacks_fault_without_publishing_delivery_or_timestamps() {
    let mut producer = super::super::tests::producer(PlaybackRoute::StrictInteger);
    producer
        .write(&super::super::tests::block(0, &[123, -123]), 0, 1)
        .unwrap();
    producer.ring.enabled.store(true, Ordering::Release);
    let mut context = Context {
        ring: producer.ring.clone(),
        channels: 2,
        timing: Timing::new(),
        entered: AtomicBool::new(true),
    };
    let mut bytes = [255_u8; 6];
    let mut output = AudioBufferList {
        mNumberBuffers: 1,
        mBuffers: [AudioBuffer {
            mNumberChannels: 2,
            mDataByteSize: 6,
            mData: bytes.as_mut_ptr().cast(),
        }],
    };
    call(&mut context, &mut output);
    assert_eq!(bytes, [0; 6]);
    assert_eq!(producer.ring.consumed.load(Ordering::Acquire), 0);
    assert_eq!(
        producer.ring.fault.detail().unwrap().reason,
        OutputFaultReason::CallbackReentry
    );
    assert!(context.timing.observation().payload.is_none());
}
#[test]
fn sdk_callback_delivers_owned_frames_and_silences_after_underflow() {
    let mut producer = super::super::tests::producer(PlaybackRoute::StrictInteger);
    producer
        .write(&super::super::tests::block(0, &[1, -1, 2, -2]), 0, 2)
        .unwrap();
    let mut context = Context {
        ring: producer.ring.clone(),
        channels: 2,
        timing: Timing::new(),
        entered: AtomicBool::new(false),
    };
    context.ring.enabled.store(true, Ordering::Release);
    let mut bytes = [255_u8; 12];
    let mut output = Box::new(AudioBufferList {
        mNumberBuffers: 1,
        mBuffers: [AudioBuffer {
            mNumberChannels: 2,
            mDataByteSize: 12,
            mData: bytes.as_mut_ptr().cast(),
        }],
    });
    call(&mut context, output.as_mut());
    assert_eq!(bytes, [1, 0, 0, 255, 255, 255, 2, 0, 0, 254, 255, 255]);
    call(&mut context, output.as_mut());
    assert_eq!(bytes, [0; 12]);
    assert_eq!(producer.ring.consumed.load(Ordering::Acquire), 2);
    assert_eq!(
        producer.ring.fault.detail(),
        Some(OutputFaultDetail {
            reason: OutputFaultReason::RingUnderrun,
            requested_frames: Some(2),
            queued_frames: Some(0),
        })
    );
    let first = producer.ring.fault.detail();
    let mut address = ca::AudioObjectPropertyAddress {
        mSelector: ca::kAudioDevicePropertyNominalSampleRate,
        mScope: ca::kAudioObjectPropertyScopeGlobal,
        mElement: ca::kAudioObjectPropertyElementMain,
    };
    without_heap(|| {
        // SAFETY: The listener points to its static fault slot during this synchronous invocation.
        unsafe {
            changed(
                1,
                1,
                NonNull::from(&mut address),
                std::ptr::from_ref(context.ring.fault).cast_mut().cast(),
            );
        }
    });
    assert_eq!(producer.ring.fault.detail(), first);
}

#[test]
fn sdk_callback_shape_errors_retain_their_actual_first_reason() {
    for (count, size, channels, null_data, expected) in [
        (0, 12, 2, false, OutputFaultReason::CallbackBufferCount),
        (17, 12, 2, false, OutputFaultReason::CallbackBufferCount),
        (
            1,
            8192 * 8 + 1,
            2,
            false,
            OutputFaultReason::CallbackBufferSize,
        ),
        (1, 12, 2, true, OutputFaultReason::CallbackBufferPointer),
        (1, 12, 1, false, OutputFaultReason::CallbackBufferChannels),
        (1, 1, 2, false, OutputFaultReason::CallbackBufferSize),
    ] {
        let producer = super::super::tests::producer(PlaybackRoute::StrictInteger);
        producer.ring.enabled.store(true, Ordering::Release);
        let mut context = Context {
            ring: producer.ring.clone(),
            channels: 2,
            timing: Timing::new(),
            entered: AtomicBool::new(false),
        };
        let mut bytes = [255_u8; 12];
        let mut output = AudioBufferList {
            mNumberBuffers: count,
            mBuffers: [AudioBuffer {
                mNumberChannels: channels,
                mDataByteSize: size,
                mData: if null_data {
                    std::ptr::null_mut()
                } else {
                    bytes.as_mut_ptr().cast()
                },
            }],
        };
        call(&mut context, &mut output);
        assert_eq!(producer.ring.fault.detail().unwrap().reason, expected);
        assert_eq!(producer.ring.consumed.load(Ordering::Acquire), 0);
    }
}
#[test]
fn sdk_callback_rejects_planar_or_changed_channels_with_silence() {
    let producer = super::super::tests::producer(PlaybackRoute::StrictInteger);
    let mut context = Context {
        ring: producer.ring.clone(),
        channels: 2,
        timing: Timing::new(),
        entered: AtomicBool::new(false),
    };
    context.ring.enabled.store(true, Ordering::Release);
    let mut bytes = [255_u8; 12];
    let mut output = Box::new(AudioBufferList {
        mNumberBuffers: 1,
        mBuffers: [AudioBuffer {
            mNumberChannels: 1,
            mDataByteSize: 12,
            mData: bytes.as_mut_ptr().cast(),
        }],
    });
    call(&mut context, output.as_mut());
    assert_eq!(bytes, [0; 12]);
    assert_eq!(
        producer.ring.fault.detail().unwrap().reason,
        OutputFaultReason::CallbackBufferChannels
    );
}

#[test]
fn observed_device_changes_disable_callbacks_and_reject_future_submission() {
    let mut producer = super::super::tests::producer(PlaybackRoute::StrictInteger);
    let context = Context {
        ring: producer.ring.clone(),
        channels: 2,
        timing: Timing::new(),
        entered: AtomicBool::new(false),
    };
    context.ring.enabled.store(true, Ordering::Release);
    let mut address = ca::AudioObjectPropertyAddress {
        mSelector: ca::kAudioDevicePropertyNominalSampleRate,
        mScope: ca::kAudioObjectPropertyScopeGlobal,
        mElement: ca::kAudioObjectPropertyElementMain,
    };
    // SAFETY: Owned notification address and context remain live during the synchronous invocation.
    unsafe {
        changed(
            1,
            1,
            NonNull::from(&mut address),
            std::ptr::from_ref(context.ring.fault).cast_mut().cast(),
        );
    }
    assert_eq!(
        context.ring.fault.detail().unwrap().reason,
        OutputFaultReason::DevicePropertyChanged
    );
    assert_eq!(
        producer
            .write(&super::super::tests::block(0, &[1, 2]), 0, 1)
            .unwrap_err()
            .code,
        ErrorCode::OutputFault
    );
}

#[test]
fn late_notification_outlives_freed_ring_and_cannot_fault_a_new_generation() {
    let producer = super::super::tests::producer(PlaybackRoute::StrictInteger);
    let weak_ring = Arc::downgrade(&producer.ring);
    let retired = producer.ring.fault;
    let pointer = std::ptr::from_ref(retired).cast_mut().cast();
    drop(producer);
    assert!(
        weak_ring.upgrade().is_none(),
        "retired listener retained audio storage"
    );
    let mut current = super::super::tests::producer(PlaybackRoute::StrictInteger);
    let mut address = ca::AudioObjectPropertyAddress {
        mSelector: ca::kAudioDevicePropertyNominalSampleRate,
        mScope: ca::kAudioObjectPropertyScopeGlobal,
        mElement: ca::kAudioObjectPropertyElementMain,
    };
    without_heap(|| {
        // SAFETY: The retired listener references a static slot after all owned audio storage was freed.
        unsafe {
            changed(1, 1, NonNull::from(&mut address), pointer);
        }
    });
    assert_eq!(
        retired.detail().unwrap().reason,
        OutputFaultReason::DevicePropertyChanged
    );
    assert!(!current.ring.fault.is_set());
    current
        .write(&super::super::tests::block(0, &[1, 2]), 0, 1)
        .unwrap();
}

#[test]
fn hal_reservation_survives_uncertain_teardown_and_releases_after_confirmed_teardown() {
    for closed in [true, false] {
        let (producer, reservation) =
            super::super::tests::reserved_producer(PlaybackRoute::StrictInteger);
        // Both teardown outcomes were already recorded. Neither branch calls the SDK.
        let registration = Registration {
            device: 0,
            id: None,
            context: Some(Box::new(Context {
                ring: producer.ring.clone(),
                channels: 2,
                timing: Timing::new(),
                entered: AtomicBool::new(false),
            })),
            started: false,
            closed,
            terminal: Some(error(ErrorCode::OutputFault, "uncertain HAL teardown")),
            listeners: Vec::new(),
            _owner: PhantomData,
        };
        drop(producer);
        assert!(reservation.upgrade().is_some());
        drop(registration);
        assert_eq!(reservation.upgrade().is_some(), !closed);
    }
}
