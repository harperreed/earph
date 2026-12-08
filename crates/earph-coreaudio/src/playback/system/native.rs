// ABOUTME: Owns a selected-device AudioQueue and fixed source-rate Float32 buffers.
// ABOUTME: Pumps only on the worker and retains callback storage until synchronous disposal succeeds.
use super::*;
use objc2_audio_toolbox as aq;
use objc2_core_audio as ca;
use objc2_core_audio_types::{AudioStreamBasicDescription, AudioTimeStamp, AudioTimeStampFlags};
use objc2_core_foundation::{CFRetained, CFString};
use std::{
    cell::RefCell,
    ffi::c_void,
    marker::PhantomData,
    ptr::{self, NonNull},
    rc::Rc,
    sync::atomic::AtomicPtr,
};

struct Context {
    ring: Arc<Ring>,
    slots: Slots,
    buffers: Box<[AtomicPtr<aq::AudioQueueBuffer>]>,
}
enum ClockReadPurpose {
    Progress,
    Pause,
}
unsafe extern "C-unwind" fn released(
    context: *mut c_void,
    _: aq::AudioQueueRef,
    buffer: aq::AudioQueueBufferRef,
) {
    let (Some(context), Some(buffer)) = (
        NonNull::new(context.cast::<Context>()),
        NonNull::new(buffer),
    ) else {
        return;
    };
    // SAFETY: Synchronous queue disposal precedes context release. The SDK supplies its own buffer.
    let context = unsafe { context.as_ref() };
    // SAFETY: mUserData stores a checked slot index, not a dereferenced application pointer.
    let index = unsafe { buffer.as_ref() }.mUserData as usize;
    let Some(index) = index.checked_sub(1) else {
        context.ring.fail(OutputFaultReason::CallbackBufferPointer);
        return;
    };
    if context
        .buffers
        .get(index)
        .is_none_or(|p| p.load(Ordering::Acquire) != buffer.as_ptr())
    {
        context.ring.fail(OutputFaultReason::CallbackBufferPointer);
        return;
    }
    context.slots.release(index);
}
unsafe extern "C-unwind" fn device_changed(
    _: u32,
    _: u32,
    _: NonNull<ca::AudioObjectPropertyAddress>,
    context: *mut c_void,
) -> i32 {
    if let Some(signal) = NonNull::new(context.cast::<FaultSignal>()) {
        // SAFETY: Device listeners reference only a never-reused process-lifetime fault slot.
        unsafe { signal.as_ref() }.latch(OutputFaultReason::DevicePropertyChanged, None, None);
    }
    0
}

fn check_device_uid(expected: &CFString, readback: Option<&CFString>) -> Result<(), &'static str> {
    let selected = readback.ok_or("AudioQueue returned no selected UID")?;
    if selected != expected {
        return Err("AudioQueue selected UID differs from request");
    }
    Ok(())
}

pub(in crate::playback) struct Registration {
    queue: aq::AudioQueueRef,
    timeline: aq::AudioQueueTimelineRef,
    context: Option<Box<Context>>,
    client: crate::StreamFormat,
    uid: CFRetained<CFString>,
    schedule: RefCell<Schedule>,
    clock: Clock,
    readiness: Readiness,
    drain: Drain,
    priming_end: Option<f64>,
    priming_clock: Option<f64>,
    requested_at: Option<std::time::Instant>,
    started: bool,
    paused: bool,
    closed: bool,
    cancel_result: Option<Result<(), CoreAudioError>>,
    dispose_attempted: bool,
    terminal: Cell<Option<CoreAudioError>>,
    listeners: Vec<(u32, ca::AudioObjectPropertyAddress)>,
    _owner: PhantomData<Rc<()>>,
}
impl Registration {
    pub(in crate::playback) fn new(
        request: &OutputRequest,
        device: &DeviceSnapshot,
        ring: Arc<Ring>,
        epochs: Epochs,
    ) -> Result<Self, CoreAudioError> {
        let slots = Slots::new(request.ring_frames, request.buffer_frames, ring.fault);
        let buffers = slots
            .capacities
            .iter()
            .map(|_| AtomicPtr::new(ptr::null_mut()))
            .collect();
        let context = Box::new(Context {
            ring,
            slots,
            buffers,
        });
        let channels = request.format.channels().count() as u32;
        let mut asbd = AudioStreamBasicDescription {
            mSampleRate: f64::from(request.format.sample_rate_hz()),
            mFormatID: u32::from_be_bytes(*b"lpcm"),
            mFormatFlags: 9,
            mBytesPerPacket: channels * 4,
            mFramesPerPacket: 1,
            mBytesPerFrame: channels * 4,
            mChannelsPerFrame: channels,
            mBitsPerChannel: 32,
            mReserved: 0,
        };
        let mut queue = ptr::null_mut();
        // SAFETY: The ASBD is initialized. This unique context outlives successful synchronous disposal.
        let status = unsafe {
            aq::AudioQueueNewOutput(
                NonNull::from(&mut asbd),
                Some(released),
                ptr::from_ref(context.as_ref()).cast_mut().cast(),
                None,
                None,
                0,
                NonNull::from(&mut queue),
            )
        };
        if status != 0 || queue.is_null() {
            Box::leak(context);
            return Err(native_failure(
                "AudioQueue creation uncertain; callback storage retained",
                status,
            ));
        }
        let client = stream_format(&asbd);
        let mut schedule = Schedule::new(request.ring_frames, epochs);
        schedule.cycle = device_cycle_frames(
            device.buffer_frames,
            device.nominal_rate_hz,
            request.format.sample_rate_hz(),
        );
        let mut registration = Self {
            queue,
            timeline: ptr::null_mut(),
            context: Some(context),
            client,
            uid: CFString::from_str(&request.device_uid),
            schedule: RefCell::new(schedule),
            clock: Clock::new(),
            readiness: Readiness::new(),
            drain: Drain::new(),
            priming_end: None,
            priming_clock: None,
            requested_at: None,
            started: false,
            paused: false,
            closed: false,
            cancel_result: None,
            dispose_attempted: false,
            terminal: Cell::new(None),
            listeners: Vec::with_capacity(6),
            _owner: PhantomData,
        };
        // Drop synchronously disposes every partially configured queue, including all SDK buffers.
        registration.configure(device, &asbd)?;
        Ok(registration)
    }
    fn context(&self) -> &Context {
        self.context
            .as_ref()
            .expect("queue retains callback context until drop")
    }
    fn configure(
        &mut self,
        device: &DeviceSnapshot,
        expected: &AudioStreamBasicDescription,
    ) -> Result<(), CoreAudioError> {
        let mut pointer: *const CFString = &*self.uid;
        // SAFETY: CurrentDevice takes one CFString reference. The queue retains its property value.
        self.checked(
            unsafe {
                aq::AudioQueueSetProperty(
                    self.queue,
                    aq::kAudioQueueProperty_CurrentDevice,
                    NonNull::from(&mut pointer).cast(),
                    size_of::<*const CFString>() as u32,
                )
            },
            OutputFaultReason::DeviceIdentityChanged,
            "cannot bind selected AudioQueue device",
        )?;
        self.verify_uid()?;
        let actual: AudioStreamBasicDescription =
            self.property(aq::kAudioQueueProperty_StreamDescription, *expected)?;
        if actual.mSampleRate != expected.mSampleRate
            || actual.mFormatID != expected.mFormatID
            || actual.mFormatFlags != expected.mFormatFlags
            || actual.mBytesPerPacket != expected.mBytesPerPacket
            || actual.mFramesPerPacket != 1
            || actual.mBytesPerFrame != expected.mBytesPerFrame
            || actual.mChannelsPerFrame != expected.mChannelsPerFrame
            || actual.mBitsPerChannel != 32
        {
            return Err(self.fail(
                OutputFaultReason::DeviceConfigurationChanged,
                "AudioQueue changed the client PCM format",
                None,
            ));
        }
        self.client = stream_format(&actual);
        let mut timeline = ptr::null_mut();
        // SAFETY: The queue owns this timeline, and its output pointer is initialized and writable.
        self.checked(
            unsafe { aq::AudioQueueCreateTimeline(self.queue, NonNull::from(&mut timeline)) },
            OutputFaultReason::NativePresentation,
            "cannot create AudioQueue timeline",
        )?;
        self.timeline = timeline;
        if self.timeline.is_null() {
            return Err(self.fail(
                OutputFaultReason::NativePresentation,
                "AudioQueue returned no timeline",
                None,
            ));
        }
        for index in 0..self.context().slots.capacities.len() {
            let bytes = self.context().slots.capacities[index] * expected.mBytesPerFrame;
            let mut buffer = ptr::null_mut();
            // SAFETY: This queue owns each fixed allocation until disposal. The output pointer is valid.
            self.checked(
                unsafe {
                    aq::AudioQueueAllocateBuffer(self.queue, bytes, NonNull::from(&mut buffer))
                },
                OutputFaultReason::CallbackBufferPointer,
                "cannot allocate bounded AudioQueue buffer",
            )?;
            let Some(mut buffer) = NonNull::new(buffer) else {
                return Err(self.fail(
                    OutputFaultReason::CallbackBufferPointer,
                    "AudioQueue returned no buffer",
                    None,
                ));
            };
            // SAFETY: This allocated buffer has never been enqueued, and belongs exclusively to this owner.
            let native = unsafe { buffer.as_mut() };
            if native.mAudioDataBytesCapacity != bytes {
                return Err(self.fail(
                    OutputFaultReason::CallbackBufferSize,
                    "AudioQueue allocation differs from admitted capacity",
                    None,
                ));
            }
            native.mUserData = (index + 1) as *mut c_void;
            self.context().buffers[index].store(buffer.as_ptr(), Ordering::Release);
        }
        for (object, selector, scope) in [
            (
                device.object_id,
                ca::kAudioDevicePropertyDeviceIsAlive,
                ca::kAudioObjectPropertyScopeGlobal,
            ),
            (
                device.object_id,
                ca::kAudioDevicePropertyNominalSampleRate,
                ca::kAudioObjectPropertyScopeGlobal,
            ),
            (
                device.object_id,
                ca::kAudioDevicePropertyBufferFrameSize,
                ca::kAudioObjectPropertyScopeGlobal,
            ),
            (
                device.object_id,
                ca::kAudioDevicePropertyStreams,
                ca::kAudioObjectPropertyScopeOutput,
            ),
            (
                device.output_streams[0].object_id,
                ca::kAudioStreamPropertyPhysicalFormat,
                ca::kAudioObjectPropertyScopeGlobal,
            ),
            (
                device.output_streams[0].object_id,
                ca::kAudioStreamPropertyVirtualFormat,
                ca::kAudioObjectPropertyScopeGlobal,
            ),
        ] {
            let mut address = ca::AudioObjectPropertyAddress {
                mSelector: selector,
                mScope: scope,
                mElement: ca::kAudioObjectPropertyElementMain,
            };
            // SAFETY: This exact listener references a never-reused fault slot, even if removal fails.
            self.checked(
                unsafe {
                    ca::AudioObjectAddPropertyListener(
                        object,
                        NonNull::from(&mut address),
                        Some(device_changed),
                        ptr::from_ref(self.context().ring.fault).cast_mut().cast(),
                    )
                },
                OutputFaultReason::NativeListenerRegistration,
                "cannot register selected-device listener",
            )?;
            self.listeners.push((object, address));
        }
        Ok(())
    }
    fn fail(
        &self,
        reason: OutputFaultReason,
        message: &'static str,
        status: Option<i32>,
    ) -> CoreAudioError {
        self.context().ring.fail(reason);
        let failure = CoreAudioError {
            code: ErrorCode::OutputFault,
            message,
            os_status: status,
        };
        if self.terminal.get().is_none() {
            self.terminal.set(Some(failure));
        }
        failure
    }
    fn checked(
        &self,
        status: i32,
        reason: OutputFaultReason,
        message: &'static str,
    ) -> Result<(), CoreAudioError> {
        if status == 0 {
            Ok(())
        } else {
            Err(self.fail(reason, message, Some(status)))
        }
    }
    fn check(&self) -> Result<(), CoreAudioError> {
        if let Some(failure) = self.terminal.get() {
            return Err(failure);
        }
        if self.closed || self.context().ring.fault.is_set() {
            return Err(error(
                ErrorCode::OutputFault,
                "AudioQueue is closed or faulted",
            ));
        }
        Ok(())
    }
    fn property<T: Copy>(&self, key: u32, mut value: T) -> Result<T, CoreAudioError> {
        let mut size = size_of::<T>() as u32;
        // SAFETY: Every caller pairs the property with its documented output type and exact size.
        self.checked(
            unsafe {
                aq::AudioQueueGetProperty(
                    self.queue,
                    key,
                    NonNull::from(&mut value).cast(),
                    NonNull::from(&mut size),
                )
            },
            OutputFaultReason::NativePresentation,
            "cannot read AudioQueue property",
        )?;
        if size != size_of::<T>() as u32 {
            return Err(self.fail(
                OutputFaultReason::NativePresentation,
                "AudioQueue property size changed",
                None,
            ));
        }
        Ok(value)
    }
    fn verify_uid(&self) -> Result<(), CoreAudioError> {
        let pointer: *mut CFString =
            self.property(aq::kAudioQueueProperty_CurrentDevice, ptr::null_mut())?;
        // SAFETY: AudioQueueGetProperty duplicates CF objects under the Create Rule, despite its Get name.
        let readback = NonNull::new(pointer).map(|ptr| unsafe { CFRetained::from_raw(ptr) });
        check_device_uid(&self.uid, readback.as_deref())
            .map_err(|message| self.fail(OutputFaultReason::DeviceIdentityChanged, message, None))
    }
    pub(in crate::playback) fn client_format(&self) -> crate::StreamFormat {
        self.client.clone()
    }
    pub(in crate::playback) fn audio_storage_bytes(&self) -> u64 {
        if self.closed {
            return 0;
        }
        self.context()
            .slots
            .capacities
            .iter()
            .map(|frames| u64::from(*frames) * u64::from(self.client.bytes_per_frame))
            .sum()
    }
    pub(in crate::playback) fn queued_frames(&self) -> u64 {
        if self.closed {
            0
        } else {
            self.context().slots.pending()
        }
    }
    pub(in crate::playback) fn acquisition(&self) -> (u64, u64) {
        self.context().slots.acquisition()
    }
    pub(in crate::playback) fn pump(&self) -> Result<(), CoreAudioError> {
        self.stage(false)
    }
    /// Enqueues every staged frame, including a tail that fills no whole buffer.
    /// A writer calls this when it has no more frames for now, so the tail leaves with its audio.
    pub(in crate::playback) fn flush(&self) -> Result<(), CoreAudioError> {
        self.stage(true)
    }
    fn stage(&self, tail: bool) -> Result<(), CoreAudioError> {
        self.check()?;
        self.verify_uid()?;
        if !self.drain.accepts_audio() {
            return Ok(());
        }
        let ring = &self.context().ring;
        let frontier = self
            .restart_cursor_frames()?
            .unwrap_or(self.schedule.borrow().retired);
        let mut credit = enqueue_credit(self.schedule.borrow().enqueued, frontier, ring.capacity)
            .map_err(|_| {
            self.fail(
                OutputFaultReason::RingCursorInvalid,
                "AudioQueue client playback window exceeded",
                None,
            )
        })?;
        // The queue released every earlier buffer, so it has nothing left to render.
        // Only the first buffer of this pass can meet that queue: each later one follows a buffer that this pass enqueued.
        let mut dry = self.started
            && !self.paused
            && self.schedule.borrow().enqueued > 0
            && self.context().slots.pending() == 0;
        for (index, pointer) in self.context().buffers.iter().enumerate() {
            if !self.schedule.borrow().has_room() {
                break;
            }
            if self.context().slots.frames[index].load(Ordering::Acquire) != 0 {
                continue;
            }
            let Some(mut pointer) = NonNull::new(pointer.load(Ordering::Acquire)) else {
                return Err(self.fail(
                    OutputFaultReason::CallbackBufferPointer,
                    "AudioQueue slot has no buffer",
                    None,
                ));
            };
            // SAFETY: The callback's release publication returned exclusive access to this fixed buffer.
            let buffer = unsafe { pointer.as_mut() };
            // SAFETY: Allocation size was verified at preparation. No callback touches PCM or buffer metadata after release.
            let destination = unsafe {
                std::slice::from_raw_parts_mut(
                    buffer.mAudioData.as_ptr().cast::<u8>(),
                    buffer.mAudioDataBytesCapacity as usize,
                )
            };
            let count = self
                .context()
                .slots
                .fill(index, ring, destination, credit, tail)
                .map_err(|_| {
                    self.fail(
                        OutputFaultReason::RingCursorInvalid,
                        "cannot stage AudioQueue PCM",
                        None,
                    )
                })?;
            if count == 0 {
                continue;
            }
            credit -= count as u64;
            let (epochs, payload_start) = {
                let schedule = self.schedule.borrow();
                schedule
                    .admit(schedule.epochs, schedule.enqueued, count as u32)
                    .map_err(|failure| self.readiness_error(failure))?;
                (schedule.epochs, schedule.enqueued)
            };
            buffer.mAudioDataByteSize = (count * ring.frame_bytes) as u32;
            // Read the samples before the queue owns the buffer.
            let audible = audible(&destination[..count * ring.frame_bytes]);
            let first_source = self.priming_end.filter(|_| payload_start == 0);
            let requested = first_source.map(|end| {
                // The driver can acquire a device cycle ahead of the queue clock.
                // If startup ran late, schedule the first payload in a future cycle.
                end.max(
                    self.schedule.borrow().clock as f64 + 2.0 * self.schedule.borrow().cycle as f64,
                )
            });
            let actual_start = self.enqueue(pointer, requested)?;
            let mut schedule = self.schedule.borrow_mut();
            schedule
                .append_at_or_after(
                    epochs,
                    payload_start,
                    count as u32,
                    actual_start.mSampleTime,
                    actual_start.mFlags.0,
                    requested,
                )
                .map_err(|failure| self.readiness_error(failure))?;
            schedule.arrived(dry, audible);
            dry = false;
        }
        Ok(())
    }
    fn enqueue(
        &self,
        pointer: NonNull<aq::AudioQueueBuffer>,
        earliest: Option<f64>,
    ) -> Result<AudioTimeStamp, CoreAudioError> {
        // SAFETY: These structs contain numeric fields. A zero stamp has no valid fields.
        let mut actual: AudioTimeStamp = unsafe { std::mem::zeroed() };
        let mut requested = actual;
        if let Some(frame) = earliest {
            requested.mFlags = AudioTimeStampFlags::SampleTimeValid;
            requested.mSampleTime = frame;
        }
        // SAFETY: The owner filled and claimed this SDK buffer before the call.
        self.checked(
            unsafe {
                aq::AudioQueueEnqueueBufferWithParameters(
                    self.queue,
                    pointer.as_ptr(),
                    0,
                    ptr::null(),
                    0,
                    0,
                    0,
                    ptr::null(),
                    earliest.map_or(ptr::null(), |_| &requested),
                    &mut actual,
                )
            },
            OutputFaultReason::NativeStart,
            "AudioQueue enqueue failed",
        )?;
        Ok(actual)
    }
    pub(in crate::playback) fn priming_frames(&self) -> Option<u64> {
        priming_frames(self.schedule.borrow().cycle, self.context().ring.capacity)
    }
    pub(in crate::playback) fn prepare_silence(&mut self) -> Result<(), CoreAudioError> {
        self.check()?;
        self.verify_uid()?;
        let ring = &self.context().ring;
        if self.started || self.priming_end.is_some() || ring.write.load(Ordering::Acquire) != 0 {
            return Err(error(
                ErrorCode::CapabilityUnsupported,
                "silent startup requires a fresh queue and a known device cycle",
            ));
        }
        // Use at most the already allocated queue window. The device cycle is expressed at the client rate.
        let mut left = self.priming_frames().ok_or(error(
            ErrorCode::CapabilityUnsupported,
            "opened device cycle cannot fit the priming window",
        ))?;
        let mut end = 0.0;
        for (index, raw) in self.context().buffers.iter().enumerate() {
            if left == 0 {
                break;
            }
            let frames = left.min(u64::from(self.context().slots.capacities[index]));
            let mut pointer = NonNull::new(raw.load(Ordering::Acquire)).ok_or_else(|| {
                self.fail(
                    OutputFaultReason::CallbackBufferPointer,
                    "missing priming buffer",
                    None,
                )
            })?;
            self.context().slots.claim_silence(index)?;
            // SAFETY: The worker owns this never-enqueued slot; its fixed allocation holds its entire capacity.
            unsafe {
                let buf = pointer.as_mut();
                buf.mAudioDataByteSize = (frames as usize * ring.frame_bytes) as u32;
                buf.mAudioData
                    .as_ptr()
                    .cast::<u8>()
                    .write_bytes(0, buf.mAudioDataByteSize as usize);
            }
            let stamp = self.enqueue(pointer, None)?;
            if !stamp.mFlags.contains(AudioTimeStampFlags::SampleTimeValid)
                || !stamp.mSampleTime.is_finite()
                || stamp.mSampleTime < end
                || stamp.mSampleTime + frames as f64 >= 9007199254740992.0
            {
                return Err(self.fail(
                    OutputFaultReason::NativePresentation,
                    "invalid silent AudioQueue schedule",
                    None,
                ));
            }
            end = stamp.mSampleTime + frames as f64;
            left -= frames;
        }
        self.priming_end = Some(end);
        Ok(())
    }
    pub(in crate::playback) fn priming_ready(&mut self) -> Result<bool, CoreAudioError> {
        let read = self.fresh_queue_read(ClockReadPurpose::Progress)?;
        if read.restart.is_none() {
            self.priming_clock = None;
            return Ok(false);
        }
        let fresh = read
            .clock
            .filter(|r| r.flags & 1 != 0 && !r.discontinuity)
            .map(|r| f64::from_bits(r.sample_bits))
            .filter(|v| v.is_finite() && *v >= 0.0);
        let previous = std::mem::replace(&mut self.priming_clock, fresh);
        Ok(previous.zip(fresh).is_some_and(|(a, b)| b > a))
    }
    pub(in crate::playback) fn start(&mut self) -> Result<(), CoreAudioError> {
        self.check()?;
        self.verify_uid()?;
        self.pump()?;
        if self.paused {
            self.readiness.frozen_prefix.set(None);
            self.drain = Drain::new();
        }
        self.readiness.begin(self.schedule.borrow().retired);
        self.requested_at = Some(std::time::Instant::now());
        // SAFETY: The caller checked explicit permission and identity before this sole start operation.
        self.checked(
            unsafe { aq::AudioQueueStart(self.queue, ptr::null()) },
            OutputFaultReason::NativeStart,
            "AudioQueue start outcome uncertain",
        )?;
        self.started = true;
        self.paused = false;
        self.observe_running()?;
        Ok(())
    }
    fn observe_running(&self) -> Result<bool, CoreAudioError> {
        let running = queue_running(self.property(aq::kAudioQueueProperty_IsRunning, 0_u32)?);
        self.readiness.running.set(Some(running));
        self.drain.observe(running);
        Ok(running)
    }
    pub(in crate::playback) fn restart_cursor_frames(&self) -> Result<Option<u64>, CoreAudioError> {
        Ok(self.fresh_queue_read(ClockReadPurpose::Progress)?.restart)
    }
    fn native_time(&self) -> (i32, AudioTimeStamp, u8) {
        // SAFETY: AudioTimeStamp contains only numeric fields, including zero-valid timestamp flags.
        let mut timestamp: AudioTimeStamp = unsafe { std::mem::zeroed() };
        let mut discontinuity = 0;
        // SAFETY: Queue and timeline are live. The timestamp and discontinuity outputs are initialized stack values.
        let status = unsafe {
            aq::AudioQueueGetCurrentTime(
                self.queue,
                self.timeline,
                &mut timestamp,
                &mut discontinuity,
            )
        };
        (status, timestamp, discontinuity)
    }
    fn fresh_queue_read(
        &self,
        purpose: ClockReadPurpose,
    ) -> Result<FreshQueueRead, CoreAudioError> {
        self.check()?;
        if !self.started {
            return Ok(FreshQueueRead::pending(Some(0)));
        }
        if self.drain.complete() {
            return Ok(FreshQueueRead::pending(
                self.schedule
                    .borrow_mut()
                    .drain_frontier(&self.drain, self.readiness.ready.get())
                    .expect("completed drain owns its frontier"),
            ));
        }
        if let Some(frozen) = self.readiness.frozen_prefix.get() {
            return Ok(FreshQueueRead::pending(Some(frozen)));
        }
        let elapsed = self
            .requested_at
            .expect("started queue owns its request time")
            .elapsed();
        let running = self.observe_running()?;
        if let Some(frontier) = self
            .schedule
            .borrow_mut()
            .drain_frontier(&self.drain, self.readiness.ready.get())
        {
            return Ok(FreshQueueRead::pending(frontier));
        }
        if !self.paused
            && !self
                .readiness
                .before_clock(
                    running,
                    self.drain.phase.get() == DrainPhase::Running,
                    elapsed,
                )
                .map_err(|failure| self.readiness_error(failure))?
        {
            return Ok(FreshQueueRead {
                running_before: Some(running),
                ..FreshQueueRead::pending(None)
            });
        }
        self.clock.begin_read();
        let (status, timestamp, discontinuity) = self.native_time();
        let read = ClockRead {
            sample_bits: timestamp.mSampleTime.to_bits(),
            flags: timestamp.mFlags.0,
            discontinuity: discontinuity != 0,
            enqueued: self.schedule.borrow().enqueued,
        };
        if status == 0 {
            self.clock.record_read(
                timestamp.mSampleTime,
                timestamp.mFlags.0,
                discontinuity != 0,
                self.schedule.borrow().enqueued,
            );
        }
        if !self
            .readiness
            .clock_status(
                status,
                aq::kAudioQueueErr_InvalidRunState,
                elapsed,
                !self.paused,
            )
            .map_err(|failure| self.readiness_error(failure))?
        {
            return Ok(FreshQueueRead {
                running_before: Some(running),
                ..FreshQueueRead::pending(None)
            });
        }
        let sample = timestamp
            .mFlags
            .contains(AudioTimeStampFlags::SampleTimeValid)
            .then_some(timestamp.mSampleTime);
        if self
            .readiness
            .pre_origin_pending(
                sample,
                discontinuity != 0,
                self.clock.raw_last.get().is_some(),
                elapsed,
                !self.paused,
            )
            .map_err(|failure| self.readiness_error(failure))?
        {
            return Ok(FreshQueueRead {
                clock: Some(read),
                running_before: Some(running),
                ..FreshQueueRead::pending(None)
            });
        }
        if self
            .readiness
            .backward_pending(
                sample,
                self.clock.raw_last.get(),
                discontinuity != 0,
                matches!(purpose, ClockReadPurpose::Progress)
                    && self.started
                    && !self.paused
                    && running
                    && !self.context().ring.finished.load(Ordering::Acquire)
                    && self.drain.accepts_audio(),
                elapsed,
            )
            .map_err(|failure| self.readiness_error(failure))?
        {
            return Ok(FreshQueueRead {
                running_before: Some(true),
                ..FreshQueueRead::pending(Some(self.schedule.borrow().retired))
            });
        }
        let frame = self
            .clock
            .validate_read(read)
            .map_err(|failure| self.readiness_error(failure))?;
        let frame = frame
            .map(|queue_frame| {
                let mut schedule = self.schedule.borrow_mut();
                let epochs = schedule.epochs;
                schedule.retire(epochs, queue_frame)
            })
            .transpose()
            .map_err(|failure| self.readiness_error(failure))?;
        let restart = self
            .readiness
            .sample(frame, elapsed, !self.paused)
            .map_err(|failure| self.readiness_error(failure))?;
        Ok(FreshQueueRead {
            restart,
            clock: Some(read),
            running_before: Some(running),
        })
    }
    pub(in crate::playback) fn timing_observation(
        &self,
        spans: &mut [NativeEnqueueSpan],
        mut observation: TimingObservation,
    ) -> Result<TimingObservation, CoreAudioError> {
        if spans.len() < self.schedule.borrow().len {
            return Err(error(
                ErrorCode::ResourceBudgetExceeded,
                "timing span destination is too small",
            ));
        }
        let fresh = self.fresh_queue_read(ClockReadPurpose::Progress)?;
        let running_after = if fresh.clock.is_some() {
            Some(queue_running(
                self.property(aq::kAudioQueueProperty_IsRunning, 0_u32)?,
            ))
        } else {
            None
        };
        let schedule = self.schedule.borrow();
        observation.initialized_spans = schedule.copy_spans(spans)?;
        observation.enqueued_frames = Some(schedule.enqueued);
        observation.restart_prefix = fresh.restart;
        observation.running_before = fresh.running_before;
        observation.running_after = running_after;
        observation.availability = if matches!(
            self.drain.phase.get(),
            DrainPhase::Draining | DrainPhase::Complete
        ) {
            TimingAvailability::Draining
        } else if self.paused {
            TimingAvailability::Paused
        } else if !self.started {
            TimingAvailability::Prepared
        } else {
            TimingAvailability::Priming
        };
        if let Some(read) = fresh.clock {
            observation.flags = Some(read.flags);
            observation.discontinuity = Some(read.discontinuity);
            if fresh.restart.is_some()
                && fresh.running_before == Some(true)
                && running_after == Some(true)
            {
                observation.queue_sample = Some(f64::from_bits(read.sample_bits));
                observation.availability = TimingAvailability::Available;
            }
        }
        Ok(observation)
    }
    fn readiness_error(&self, failure: CoreAudioError) -> CoreAudioError {
        self.fail(
            OutputFaultReason::NativePresentation,
            failure.message,
            failure.os_status,
        )
    }
    pub(in crate::playback) fn initial_restart_cursor_pending(&self) -> bool {
        self.started
            && !self.paused
            && !self.closed
            && !self.context().ring.fault.is_set()
            && !self.drain.complete()
            && !self.readiness.ready.get()
    }
    pub(in crate::playback) fn clock_diagnostics(&self) -> QueueDiagnostics {
        let schedule = self.schedule.borrow();
        self.clock.diagnostics(QueueDiagnostics {
            running: self.readiness.running.get(),
            status: self.readiness.status.get(),
            ready: Some(self.readiness.ready.get()),
            enqueued: Some(schedule.enqueued),
            schedule: schedule.returned,
            retired: Some(schedule.retired),
            starved: Some(schedule.starved),
            ..QueueDiagnostics::default()
        })
    }
    pub(in crate::playback) fn pause(&mut self) -> Result<(), CoreAudioError> {
        self.check()?;
        let frontier = self
            .fresh_queue_read(ClockReadPurpose::Pause)?
            .restart
            .ok_or_else(|| {
                self.fail(
                    OutputFaultReason::NativePresentation,
                    "paused AudioQueue has no validated restart frontier",
                    None,
                )
            })?;
        let starting_source = self.schedule.borrow().primed_source_in_startup();
        self.drain.cancel();
        // SAFETY: Pause preserves buffers. Publish the proven running prefix only after this call succeeds.
        self.checked(
            unsafe { aq::AudioQueuePause(self.queue) },
            OutputFaultReason::NativeStop,
            "AudioQueue pause outcome uncertain",
        )?;
        self.paused = true;
        if let Some(first) = starting_source {
            // Pause can keep rendering into its synchronous call. The sample clock stops past an
            // internal fade and cannot identify the last source frame that reached the output.
            let (status, stamp, jump) = self.native_time();
            self.readiness.status.set(Some(status));
            self.clock.begin_read();
            if status == 0 {
                self.clock.record_read(
                    stamp.mSampleTime,
                    stamp.mFlags.0,
                    jump != 0,
                    self.schedule.borrow().enqueued,
                );
            }
            let still_before_source = status == 0
                && jump == 0
                && stamp.mFlags.contains(AudioTimeStampFlags::SampleTimeValid)
                && self
                    .clock
                    .raw_last
                    .get()
                    .is_some_and(|last| stamp.mSampleTime >= last)
                && stamp.mSampleTime < first;
            if !still_before_source {
                return Err(self.fail(
                    OutputFaultReason::NativePresentation,
                    "The Mac output could not confirm where playback stopped",
                    None,
                ));
            }
        }
        self.readiness.frozen_prefix.set(Some(frontier));
        Ok(())
    }
    pub(in crate::playback) fn scheduled_output_complete(
        &self,
    ) -> Result<Option<bool>, CoreAudioError> {
        self.check()?;
        self.pump()?;
        if !self.started
            || self.paused
            || !self.context().ring.finished.load(Ordering::Acquire)
            || self.context().ring.queued_frames() != 0
        {
            return Ok(None);
        }
        if self.drain.complete() {
            return Ok(Some(true));
        }
        let running = self.observe_running()?;
        if !running && self.drain.accepts_audio() {
            let elapsed = self
                .requested_at
                .expect("started queue owns its request time")
                .elapsed();
            self.readiness
                .before_clock(
                    false,
                    self.drain.phase.get() == DrainPhase::Running,
                    elapsed,
                )
                .map_err(|failure| self.readiness_error(failure))?;
            return Ok(Some(false));
        }
        if self.drain.request() {
            // SAFETY: All accepted PCM is enqueued. Request asynchronous EOF drain exactly once for this queue generation.
            self.checked(
                unsafe { aq::AudioQueueStop(self.queue, false) },
                OutputFaultReason::NativeStop,
                "AudioQueue drain outcome uncertain",
            )?;
        }
        Ok(Some(self.drain.complete()))
    }
    pub(in crate::playback) fn stop(&mut self) -> Result<(), CoreAudioError> {
        if self.closed {
            return Ok(());
        }
        if let Some(result) = self.cancel_result {
            return result;
        }
        self.drain.cancel();
        // SAFETY: Immediate stop is cancellation. Attempt it once, including when PCM was enqueued before start.
        let status = unsafe { aq::AudioQueueStop(self.queue, true) };
        let result = self.checked(
            status,
            OutputFaultReason::NativeStop,
            "AudioQueue cancellation outcome uncertain",
        );
        self.cancel_result = Some(result);
        result?;
        self.started = false;
        self.context().slots.cancel_pending();
        Ok(())
    }
    pub(in crate::playback) fn close(&mut self) -> Result<(), CoreAudioError> {
        if self.closed {
            return Ok(());
        }
        if self.dispose_attempted {
            return Err(self.terminal.get().unwrap_or(error(
                ErrorCode::OutputFault,
                "AudioQueue disposal outcome is uncertain",
            )));
        }
        // Cleanup attempts synchronous disposal even after a latched fault or failed stop.
        let mut failure = self.stop().err();
        while let Some((object, mut address)) = self.listeners.pop() {
            // SAFETY: The listener points to a process-lifetime fault slot; uncertainty never creates a dangling context.
            let status = unsafe {
                ca::AudioObjectRemovePropertyListener(
                    object,
                    NonNull::from(&mut address),
                    Some(device_changed),
                    ptr::from_ref(self.context().ring.fault).cast_mut().cast(),
                )
            };
            if status != 0 {
                failure = Some(self.fail(
                    OutputFaultReason::NativeListenerRemoval,
                    "AudioQueue device listener removal uncertain",
                    Some(status),
                ));
            }
        }
        self.dispose_attempted = true;
        // SAFETY: This worker owns the live queue. This synchronous call is never made from an SDK callback.
        let status = unsafe { aq::AudioQueueDispose(self.queue, true) };
        if status != 0 {
            return Err(self.fail(
                OutputFaultReason::NativeDestruction,
                "AudioQueue disposal uncertain; callback storage retained",
                Some(status),
            ));
        }
        self.closed = true;
        self.timeline = ptr::null_mut();
        self.context().ring.cancel();
        if let Some(failure) = failure {
            return Err(failure);
        }
        Ok(())
    }
}
impl Drop for Registration {
    fn drop(&mut self) {
        let _ = self.close();
        if !self.closed
            && let Some(context) = self.context.take()
        {
            Box::leak(context);
        }
    }
}
fn native_failure(message: &'static str, status: i32) -> CoreAudioError {
    CoreAudioError {
        code: ErrorCode::OutputFault,
        message,
        os_status: Some(status),
    }
}
fn stream_format(asbd: &AudioStreamBasicDescription) -> crate::StreamFormat {
    crate::StreamFormat {
        sample_rate_hz: asbd.mSampleRate,
        format_id: asbd.mFormatID,
        format_flags: asbd.mFormatFlags,
        bytes_per_packet: asbd.mBytesPerPacket,
        frames_per_packet: asbd.mFramesPerPacket,
        bytes_per_frame: asbd.mBytesPerFrame,
        channels_per_frame: asbd.mChannelsPerFrame,
        bits_per_channel: asbd.mBitsPerChannel,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selected_device_readback_checks_exact_identity_without_rust_heap_work() {
        use crate::playback::tests::allocations::{AllocationCounts, tracked};

        let uid = "Long device identifier with 🎧 and é";
        let expected = CFString::from_str(uid);
        for (reported, result) in [
            (Some(uid), Ok(())),
            (
                Some("Long device identifier with 🎧 and e\u{301}"),
                Err("AudioQueue selected UID differs from request"),
            ),
            (None, Err("AudioQueue returned no selected UID")),
        ] {
            let readback = reported.map(CFString::from_str);
            let (actual, counts) = tracked(|| check_device_uid(&expected, readback.as_deref()));
            assert_eq!(actual, result);
            assert_eq!(counts, AllocationCounts::default());
        }
    }

    #[test]
    fn audioqueue_release_callback_counts_only_its_registered_buffer_without_heap_work() {
        use crate::playback::tests::allocations::{AllocationCounts, tracked};

        let producer = crate::playback::tests::producer(PlaybackRoute::Float32Compatibility);
        let mut samples = [0_f32; 4];
        let mut buffer = aq::AudioQueueBuffer {
            mAudioDataBytesCapacity: size_of_val(&samples) as u32,
            mAudioData: NonNull::from(&mut samples).cast(),
            mAudioDataByteSize: size_of_val(&samples) as u32,
            mUserData: ptr::without_provenance_mut(1),
            mPacketDescriptionCapacity: 0,
            mPacketDescriptions: ptr::null(),
            mPacketDescriptionCount: 0,
        };
        let context = Context {
            ring: producer.ring.clone(),
            slots: Slots::new(2, 2, producer.ring.fault),
            buffers: Box::new([AtomicPtr::new(&mut buffer)]),
        };
        let return_buffer = |returned: &mut aq::AudioQueueBuffer| {
            let (_, counts) = tracked(|| {
                // SAFETY: Both objects live through the call. The release callback ignores the queue.
                unsafe {
                    released(
                        ptr::from_ref(&context).cast_mut().cast(),
                        ptr::null_mut(),
                        returned,
                    )
                }
            });
            assert_eq!(counts, AllocationCounts::default());
        };
        for cycle in 0..32 {
            let frames = 1 + cycle % 2;
            assert!(context.slots.claim(0, frames).unwrap());
            return_buffer(&mut buffer);
        }
        assert_eq!(context.slots.acquisition().0, 48);
        assert_eq!(context.slots.acquisition().1, 32);
        assert!(!context.ring.fault.is_set());

        // The copied SDK metadata names the same slot, but this buffer was never registered.
        assert!(context.slots.claim(0, 2).unwrap());
        let mut foreign = buffer;
        return_buffer(&mut foreign);
        assert_eq!(
            context.ring.fault.detail().unwrap().reason,
            OutputFaultReason::CallbackBufferPointer
        );
        assert_eq!(context.slots.acquisition().0, 48);
        assert_eq!(context.slots.acquisition().1, 32);
        assert!(!context.slots.claim(0, 2).unwrap());
    }

    #[test]
    fn queue_reservation_survives_uncertain_disposal_and_releases_after_confirmed_disposal() {
        for closed in [true, false] {
            let (producer, reservation) =
                crate::playback::tests::reserved_producer(PlaybackRoute::Float32Compatibility);
            let device = crate::playback::tests::device();
            let slots = Slots::new(4, 2, producer.ring.fault);
            // Disposal was already attempted. Drop must never call the SDK again.
            let registration = Registration {
                queue: ptr::null_mut(),
                timeline: ptr::null_mut(),
                context: Some(Box::new(Context {
                    ring: producer.ring.clone(),
                    slots,
                    buffers: Box::default(),
                })),
                client: device.output_streams[0].virtual_format.clone(),
                uid: CFString::from_str(&device.uid),
                schedule: RefCell::new(Schedule::new(4, Epochs::default())),
                clock: Clock::new(),
                readiness: Readiness::new(),
                drain: Drain::new(),
                priming_end: None,
                priming_clock: None,
                requested_at: None,
                started: false,
                paused: false,
                closed,
                cancel_result: None,
                dispose_attempted: true,
                terminal: Cell::new(None),
                listeners: Vec::new(),
                _owner: PhantomData,
            };
            drop(producer);
            assert!(reservation.upgrade().is_some());
            drop(registration);
            assert_eq!(reservation.upgrade().is_some(), !closed);
        }
    }
}
