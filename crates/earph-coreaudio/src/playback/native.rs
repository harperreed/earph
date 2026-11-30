// ABOUTME: Owns playback IOProc registration and bounded SDK buffer access.
// ABOUTME: Retains callback storage whenever native lifecycle completion is uncertain.
use super::*;
use objc2_core_audio as ca;
use objc2_core_audio_types::{AudioBufferList, AudioTimeStamp};
use std::{ffi::c_void, marker::PhantomData, ptr::NonNull, rc::Rc};
mod conversion;
mod timing;
mod unit;
use timing::Timing;
mod presentation;

struct Context {
    conversion: Option<conversion::LocalConversion>,
    ring: Arc<Ring>,
    channels: u32,
    timing: Timing,
    entered: AtomicBool,
    silent_host: AtomicU64,
}
unsafe extern "C-unwind" fn changed(
    _: u32,
    _: u32,
    _: NonNull<ca::AudioObjectPropertyAddress>,
    context: *mut c_void,
) -> i32 {
    if let Some(signal) = NonNull::new(context.cast::<FaultSignal>()) {
        // SAFETY: Each listener points only to one never-reused process-lifetime fault slot.
        unsafe { signal.as_ref() }.latch(OutputFaultReason::DevicePropertyChanged, None, None);
    }
    0
}
unsafe extern "C-unwind" fn callback(
    _: u32,
    _: NonNull<AudioTimeStamp>,
    _: NonNull<AudioBufferList>,
    _: NonNull<AudioTimeStamp>,
    output: NonNull<AudioBufferList>,
    output_time: NonNull<AudioTimeStamp>,
    context: *mut c_void,
) -> i32 {
    // SAFETY: The IOProc supplies each SDK buffer and the retained callback context.
    unsafe { render(output, output_time, context, None) }
}
unsafe fn render(
    mut output: NonNull<AudioBufferList>,
    output_time: NonNull<AudioTimeStamp>,
    context: *mut c_void,
    unit_frames: Option<u32>,
) -> i32 {
    let Some(context) = NonNull::new(context.cast::<Context>()) else {
        return -50;
    };
    // SAFETY: Registration retains this unique immutable context until SDK destruction succeeds.
    let context = unsafe { context.as_ref() };
    // SAFETY: The SDK supplies a writable AudioBufferList and its declared trailing buffers.
    let output = unsafe { output.as_mut() };
    if output.mNumberBuffers > 16 {
        context.ring.fail(OutputFaultReason::CallbackBufferCount);
        return -50;
    }
    // SAFETY: The SDK owns mNumberBuffers valid trailing AudioBuffers for this invocation.
    let buffers = unsafe {
        std::slice::from_raw_parts_mut(output.mBuffers.as_mut_ptr(), output.mNumberBuffers as usize)
    };
    let mut invalid = (buffers.len() != 1).then_some(OutputFaultReason::CallbackBufferCount);
    for buffer in buffers.iter_mut() {
        let size = buffer.mDataByteSize as usize;
        if size > 8192 * 8 {
            context.ring.fail(OutputFaultReason::CallbackBufferSize);
            return -50;
        }
        if size > 0 && buffer.mData.is_null() {
            context.ring.fail(OutputFaultReason::CallbackBufferPointer);
            return -50;
        }
        if unit_frames.is_some_and(|frames| {
            frames == 0 || frames > 8192 || frames as usize * context.ring.frame_bytes != size
        }) {
            invalid.get_or_insert(OutputFaultReason::CallbackBufferSize);
        }
        if buffer.mNumberChannels != context.channels {
            invalid.get_or_insert(OutputFaultReason::CallbackBufferChannels);
        }
        if size > 0 {
            // SAFETY: The SDK supplies the writable byte count. Access stays within this bounded buffer.
            unsafe { std::slice::from_raw_parts_mut(buffer.mData.cast::<u8>(), size) }.fill(0);
        }
    }
    if let Some(reason) = invalid {
        context.ring.fail(reason);
        return 0;
    }
    let buffer = &mut buffers[0];
    if buffer.mDataByteSize == 0 {
        return 0;
    }
    // SAFETY: The writable SDK allocation and bound were validated above. No references escape this invocation.
    let bytes = unsafe {
        std::slice::from_raw_parts_mut(buffer.mData.cast::<u8>(), buffer.mDataByteSize as usize)
    };
    if context
        .entered
        .compare_exchange(false, true, Ordering::Acquire, Ordering::Relaxed)
        .is_err()
    {
        context.ring.fail(OutputFaultReason::CallbackReentry);
        return 0;
    }
    let before = context.ring.consumed.load(Ordering::Acquire);
    let hardware_frames = if let Some(converter) = &context.conversion {
        // SAFETY: entered grants one render invocation exclusive access to converter state.
        unsafe { converter.render(&context.ring, bytes) }
    } else {
        context.ring.render(bytes);
        context
            .ring
            .consumed
            .load(Ordering::Acquire)
            .saturating_sub(before)
    };
    let total = context.ring.consumed.load(Ordering::Acquire);
    let enabled = context.ring.enabled.load(Ordering::Acquire);
    if !context.ring.fault.is_set() && (enabled || total != before) {
        // SAFETY: The SDK owns this output timestamp for the callback's duration.
        context.timing.record_buffer(
            unsafe { output_time.as_ref() },
            hardware_frames,
            total,
            bytes.len() / context.ring.frame_bytes,
        );
    } else if context.ring.fault.is_set() {
        bytes.fill(0);
    }
    if unit_frames.is_some() {
        // The first entirely silent output slice after the final payload bounds its device handoff.
        // SAFETY: The SDK owns this timestamp for the entire callback.
        let stamp = unsafe { output_time.as_ref() };
        if hardware_frames != 0 {
            context.silent_host.store(0, Ordering::Release);
        } else if (!enabled || context.ring.finished.load(Ordering::Acquire))
            && stamp
                .mFlags
                .contains(objc2_core_audio_types::AudioTimeStampFlags::HostTimeValid)
            && stamp.mHostTime != 0
        {
            let _ = context.silent_host.compare_exchange(
                0,
                stamp.mHostTime,
                Ordering::Release,
                Ordering::Relaxed,
            );
        }
    }
    context.entered.store(false, Ordering::Release);
    0
}

enum Handle {
    IoProc(ca::AudioDeviceIOProcID),
    Unit(unit::OutputUnit),
}
pub(super) struct Registration {
    device: u32,
    handle: Handle,
    context: Option<Box<Context>>,
    started: bool,
    closed: bool,
    terminal: Option<CoreAudioError>,
    listeners: Vec<(u32, ca::AudioObjectPropertyAddress)>,
    _owner: PhantomData<Rc<()>>,
}
impl Registration {
    pub(super) fn new(
        device: u32,
        stream: u32,
        ring: Arc<Ring>,
        channels: u32,
    ) -> Result<Self, CoreAudioError> {
        let context = Box::new(Context {
            conversion: None,
            ring,
            channels,
            timing: Timing::new(),
            entered: AtomicBool::new(false),
            silent_host: AtomicU64::new(0),
        });
        let mut id = None;
        // SAFETY: The static callback uses this unique owned context until checked destruction.
        let status = unsafe {
            ca::AudioDeviceCreateIOProcID(
                device,
                Some(callback),
                std::ptr::from_ref(context.as_ref()).cast_mut().cast(),
                NonNull::from(&mut id),
            )
        };
        if status != 0 || id.is_none() {
            // SDK failure can leave registration outcome uncertain. Never release potentially referenced data.
            Box::leak(context);
            return Err(if status != 0 {
                CoreAudioError::native(
                    "playback registration failed; callback context retained until process exit",
                    status,
                )
            } else {
                error(
                    ErrorCode::InternalFault,
                    "SDK returned no playback registration; callback context retained",
                )
            });
        }
        Self::register(device, stream, context, Handle::IoProc(id))
    }
    pub(super) fn local(
        request: &OutputRequest,
        device: &DeviceSnapshot,
        ring: Arc<Ring>,
    ) -> Result<Option<Self>, CoreAudioError> {
        let conversion = if device.nominal_rate_hz != f64::from(request.format.sample_rate_hz()) {
            let Some(converter) = conversion::LocalConversion::new(
                ring.clone(),
                request.format.sample_rate_hz(),
                device.nominal_rate_hz as u32,
            ) else {
                return Ok(None);
            };
            if converter.maximum_slice < device.buffer_frames {
                return Ok(None);
            }
            Some(converter)
        } else {
            None
        };
        let context = Box::new(Context {
            conversion,
            ring,
            channels: request.format.channels().count() as u32,
            timing: Timing::new(),
            entered: AtomicBool::new(false),
            silent_host: AtomicU64::new(0),
        });
        let Some((unit, context)) = unit::OutputUnit::prepare(request, device, context)? else {
            return Ok(None);
        };
        Self::register(
            device.object_id,
            device.output_streams[0].object_id,
            context,
            Handle::Unit(unit),
        )
        .map(Some)
    }
    pub(super) fn audio_storage_bytes(&self) -> u64 {
        self.context
            .as_ref()
            .and_then(|ctx| ctx.conversion.as_ref())
            .map_or(0, |converter| converter.storage_bytes)
    }
    pub(super) fn unit_format(&self) -> Option<&crate::StreamFormat> {
        match &self.handle {
            Handle::Unit(unit) => Some(&unit.client),
            Handle::IoProc(_) => None,
        }
    }
    fn register(
        device: u32,
        stream: u32,
        context: Box<Context>,
        handle: Handle,
    ) -> Result<Self, CoreAudioError> {
        let mut registration = Self {
            device,
            handle,
            context: Some(context),
            started: false,
            closed: false,
            terminal: None,
            listeners: Vec::with_capacity(6),
            _owner: PhantomData,
        };
        for (object, selector, scope) in [
            (
                device,
                ca::kAudioDevicePropertyDeviceIsAlive,
                ca::kAudioObjectPropertyScopeGlobal,
            ),
            (
                device,
                ca::kAudioDevicePropertyNominalSampleRate,
                ca::kAudioObjectPropertyScopeGlobal,
            ),
            (
                device,
                ca::kAudioDevicePropertyBufferFrameSize,
                ca::kAudioObjectPropertyScopeGlobal,
            ),
            (
                device,
                ca::kAudioDevicePropertyStreams,
                ca::kAudioObjectPropertyScopeOutput,
            ),
            (
                stream,
                ca::kAudioStreamPropertyPhysicalFormat,
                ca::kAudioObjectPropertyScopeGlobal,
            ),
            (
                stream,
                ca::kAudioStreamPropertyVirtualFormat,
                ca::kAudioObjectPropertyScopeGlobal,
            ),
        ] {
            let mut address = ca::AudioObjectPropertyAddress {
                mSelector: selector,
                mScope: scope,
                mElement: ca::kAudioObjectPropertyElementMain,
            };
            let context = registration
                .context
                .as_ref()
                .expect("live registration owns context");
            // SAFETY: This listener references only its never-reused process-lifetime fault slot.
            let status = unsafe {
                ca::AudioObjectAddPropertyListener(
                    object,
                    NonNull::from(&mut address),
                    Some(changed),
                    std::ptr::from_ref(context.ring.fault).cast_mut().cast(),
                )
            };
            if status != 0 {
                return Err(registration.fail(
                    OutputFaultReason::NativeListenerRegistration,
                    "Core Audio listener registration uncertain; callback context retained",
                    status,
                ));
            }
            registration.listeners.push((object, address));
        }
        Ok(registration)
    }
    fn check(&self) -> Result<(), CoreAudioError> {
        if let Some(error) = self.terminal {
            return Err(error);
        }
        if self.closed {
            return Err(error(
                ErrorCode::OutputFault,
                "callback registration is closed",
            ));
        }
        Ok(())
    }
    fn fail(
        &mut self,
        reason: OutputFaultReason,
        message: &'static str,
        status: i32,
    ) -> CoreAudioError {
        let mut error = CoreAudioError::native(message, status);
        error.code = ErrorCode::OutputFault;
        self.terminal = Some(error);
        self.context
            .as_ref()
            .expect("live registration owns context")
            .ring
            .fail(reason);
        error
    }
    pub(super) fn start(&mut self) -> Result<(), CoreAudioError> {
        self.check()?;
        self.context
            .as_ref()
            .expect("live registration owns context")
            .timing
            .invalidate()?;
        if matches!(self.handle, Handle::Unit(_)) {
            self.context
                .as_ref()
                .expect("live registration owns context")
                .silent_host
                .store(0, Ordering::Release);
        }
        if self.started {
            // A converted AUHAL continues handing off silence while the source is held.
            return Ok(());
        }
        // SAFETY: This guard owns the live registration and context. The caller checks explicit permission first.
        let status = unsafe {
            match &self.handle {
                Handle::IoProc(id) => ca::AudioDeviceStart(self.device, *id),
                Handle::Unit(unit) => unit.start(),
            }
        };
        if status != 0 {
            return Err(self.fail(
                OutputFaultReason::NativeStart,
                "Core Audio start outcome uncertain; callback context retained",
                status,
            ));
        }
        self.started = true;
        Ok(())
    }
    fn silent_slice_reached(&self) -> bool {
        let context = self
            .context
            .as_ref()
            .expect("live registration owns context");
        let host = context.silent_host.load(Ordering::Acquire);
        // SAFETY: This process-wide monotonic clock query has no pointer arguments.
        host != 0 && unsafe { ca::AudioGetCurrentHostTime() } >= host
    }
    pub(super) fn pause(&mut self) -> Result<(), CoreAudioError> {
        if matches!(self.handle, Handle::Unit(_)) && self.started {
            let deadline = std::time::Instant::now() + std::time::Duration::from_millis(500);
            while !self.silent_slice_reached() {
                if self.context.as_ref().unwrap().ring.fault.is_set()
                    || std::time::Instant::now() >= deadline
                {
                    return Err(error(
                        ErrorCode::OutputFault,
                        "The Mac output could not confirm where playback stopped.",
                    ));
                }
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
            if self.context.as_ref().unwrap().conversion.is_some() {
                return Ok(());
            }
        }
        self.stop()
    }
    pub(super) fn stop(&mut self) -> Result<(), CoreAudioError> {
        if self.closed {
            return Ok(());
        }
        self.check()?;
        if self.started {
            // SAFETY: Stop only this guard's registration, never a null/global hardware registration.
            let status = unsafe {
                match &self.handle {
                    Handle::IoProc(id) => ca::AudioDeviceStop(self.device, *id),
                    Handle::Unit(unit) => unit.stop(),
                }
            };
            if status != 0 {
                return Err(self.fail(
                    OutputFaultReason::NativeStop,
                    "Core Audio stop outcome uncertain; callback context retained",
                    status,
                ));
            }
            self.started = false;
            self.context
                .as_ref()
                .expect("live registration owns context")
                .timing
                .invalidate()?;
        }
        Ok(())
    }
    pub(super) fn callback_timing(&self) -> CallbackTiming {
        self.context
            .as_ref()
            .expect("registration retains context until drop")
            .timing
            .snapshot()
    }
    pub(super) fn scheduled_output_complete(
        &self,
        submitted: u64,
    ) -> Result<Option<bool>, CoreAudioError> {
        self.check()?;
        if !self.started {
            return Ok(None);
        }
        if matches!(self.handle, Handle::Unit(_)) {
            return Ok(Some(self.silent_slice_reached()));
        }
        let observation = self
            .context
            .as_ref()
            .expect("live registration owns context")
            .timing
            .observation();
        let Some(payload) = observation.payload else {
            return Ok(None);
        };
        presentation::complete(self.device, payload, submitted)
    }
    pub(super) fn close(&mut self) -> Result<(), CoreAudioError> {
        if self.closed {
            return Ok(());
        }
        self.stop()?;
        while let Some((object, mut address)) = self.listeners.pop() {
            let context = self
                .context
                .as_ref()
                .expect("live registration owns context");
            // SAFETY: The exact listener uses a static fault slot that outlives uncertain removal.
            let status = unsafe {
                ca::AudioObjectRemovePropertyListener(
                    object,
                    NonNull::from(&mut address),
                    Some(changed),
                    std::ptr::from_ref(context.ring.fault).cast_mut().cast(),
                )
            };
            if status != 0 {
                return Err(self.fail(
                    OutputFaultReason::NativeListenerRemoval,
                    "Core Audio listener removal uncertain; callback context retained",
                    status,
                ));
            }
        }
        // SAFETY: SDK stop completed, or this registration was never started. This guard owns the exact ID.
        let status = unsafe {
            match &self.handle {
                Handle::IoProc(id) => ca::AudioDeviceDestroyIOProcID(self.device, *id),
                Handle::Unit(unit) => unit.dispose(),
            }
        };
        if status != 0 {
            return Err(self.fail(
                OutputFaultReason::NativeDestruction,
                "Core Audio destruction outcome uncertain; callback context retained",
                status,
            ));
        }
        self.closed = true;
        Ok(())
    }
}
impl Drop for Registration {
    fn drop(&mut self) {
        if let Some(context) = &self.context {
            context.ring.enabled.store(false, Ordering::Release);
        }
        if self.close().is_err()
            && let Some(context) = self.context.take()
        {
            Box::leak(context);
        }
    }
}
#[cfg(test)]
mod tests;
