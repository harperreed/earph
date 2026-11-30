// ABOUTME: Binds a device-rate Float32 output unit to the listener's selected device.
// ABOUTME: Reads back the actual client format before registering the bounded render callback.
use super::*;
use objc2_audio_toolbox as au;
use objc2_core_audio_types::AudioStreamBasicDescription;

pub(super) struct OutputUnit {
    unit: au::AudioUnit,
    pub(super) client: crate::StreamFormat,
}
unsafe extern "C-unwind" fn callback(
    context: NonNull<c_void>,
    _: NonNull<au::AudioUnitRenderActionFlags>,
    stamp: NonNull<AudioTimeStamp>,
    bus: u32,
    frames: u32,
    buffers: *mut AudioBufferList,
) -> i32 {
    let Some(output) = NonNull::new(buffers).filter(|_| bus == 0) else {
        // SAFETY: The registered context remains live until successful disposal.
        unsafe { context.cast::<Context>().as_ref() }
            .ring
            .fail(OutputFaultReason::CallbackBufferPointer);
        return -50;
    };
    // SAFETY: The AU supplies the writable output bus, frame extent, timestamp and registered context.
    unsafe { render(output, stamp, context.as_ptr(), Some(frames)) }
}
impl OutputUnit {
    pub(super) fn prepare(
        request: &OutputRequest,
        device: &DeviceSnapshot,
        context: Box<Context>,
    ) -> Result<Option<(Self, Box<Context>)>, CoreAudioError> {
        let mut description = au::AudioComponentDescription {
            componentType: au::kAudioUnitType_Output,
            componentSubType: au::kAudioUnitSubType_HALOutput,
            componentManufacturer: au::kAudioUnitManufacturer_Apple,
            componentFlags: 0,
            componentFlagsMask: 0,
        };
        // SAFETY: The SDK reads a complete component description. No device IO starts here.
        let component = unsafe {
            au::AudioComponentFindNext(std::ptr::null_mut(), NonNull::from(&mut description))
        };
        if component.is_null() {
            return Ok(None);
        }
        let mut unit = std::ptr::null_mut();
        // SAFETY: The matched component is live. The SDK initializes the owned instance pointer.
        let status = unsafe { au::AudioComponentInstanceNew(component, NonNull::from(&mut unit)) };
        if status != 0 || unit.is_null() {
            if !unit.is_null() {
                dispose_unstarted(unit, context)?;
            }
            return Ok(None);
        }
        let client = match configure(unit, request, device, &context) {
            Ok(Some(client)) => client,
            result => {
                dispose_unstarted(unit, context)?;
                return result.map(|_| None);
            }
        };
        Ok(Some((Self { unit, client }, context)))
    }
    pub(super) fn start(&self) -> i32 {
        // SAFETY: This initialized unit belongs exclusively to its registration.
        unsafe { au::AudioOutputUnitStart(self.unit) }
    }
    pub(super) fn stop(&self) -> i32 {
        // SAFETY: Only the started unit owned by this registration is stopped.
        unsafe { au::AudioOutputUnitStop(self.unit) }
    }
    pub(super) fn dispose(&self) -> i32 {
        // SAFETY: Registration stopped its own unit before destroying it.
        unsafe { au::AudioComponentInstanceDispose(self.unit) }
    }
}
fn dispose_unstarted(unit: au::AudioUnit, context: Box<Context>) -> Result<(), CoreAudioError> {
    // SAFETY: No start has occurred. Disposal retires the private instance.
    let status = unsafe { au::AudioComponentInstanceDispose(unit) };
    if status == 0 {
        return Ok(());
    }
    // Keep every pointer supplied to the SDK live when disposal cannot be confirmed.
    Box::leak(context);
    Err(CoreAudioError::native(
        "unstarted output unit disposal failed",
        status,
    ))
}
fn configure(
    unit: au::AudioUnit,
    request: &OutputRequest,
    device: &DeviceSnapshot,
    context: &Context,
) -> Result<Option<crate::StreamFormat>, CoreAudioError> {
    let channels = request.format.channels().count() as u32;
    let expected = AudioStreamBasicDescription {
        mSampleRate: device.nominal_rate_hz,
        mFormatID: u32::from_be_bytes(*b"lpcm"),
        mFormatFlags: 9,
        mBytesPerPacket: channels * 4,
        mFramesPerPacket: 1,
        mBytesPerFrame: channels * 4,
        mChannelsPerFrame: channels,
        mBitsPerChannel: 32,
        mReserved: 0,
    };
    const GLOBAL: u32 = au::kAudioUnitScope_Global;
    const INPUT: u32 = au::kAudioUnitScope_Input;
    if set(
        unit,
        au::kAudioOutputUnitProperty_CurrentDevice,
        GLOBAL,
        &device.object_id,
    ) != 0
        || set(unit, au::kAudioUnitProperty_StreamFormat, INPUT, &expected) != 0
    {
        return Ok(None);
    }
    let maximum = context
        .conversion
        .as_ref()
        .map_or(request.ring_frames.min(8192), |converter| {
            converter.maximum_slice
        });
    let mut slice = 0_u32;
    if !get(
        unit,
        au::kAudioUnitProperty_MaximumFramesPerSlice,
        GLOBAL,
        &mut slice,
    ) || (slice > maximum
        && set(
            unit,
            au::kAudioUnitProperty_MaximumFramesPerSlice,
            GLOBAL,
            &maximum,
        ) != 0)
    {
        return Ok(None);
    }
    let cb = au::AURenderCallbackStruct {
        inputProc: Some(callback),
        inputProcRefCon: std::ptr::from_ref(context).cast_mut().cast(),
    };
    if set(unit, au::kAudioUnitProperty_SetRenderCallback, INPUT, &cb) != 0 {
        return Ok(None);
    }
    // SAFETY: The selected device, complete client format and retained callback are configured.
    if unsafe { au::AudioUnitInitialize(unit) } != 0 {
        return Ok(None);
    }
    let mut bound = 0u32;
    if !get(
        unit,
        au::kAudioOutputUnitProperty_CurrentDevice,
        GLOBAL,
        &mut bound,
    ) || bound != device.object_id
    {
        return Err(error(
            ErrorCode::DeviceUnavailable,
            "cannot verify selected output unit device",
        ));
    }
    if !get(
        unit,
        au::kAudioUnitProperty_MaximumFramesPerSlice,
        GLOBAL,
        &mut slice,
    ) || !(1..=maximum).contains(&slice)
    {
        return Ok(None);
    }
    let mut actual = expected;
    let mut hardware = expected;
    if !get(
        unit,
        au::kAudioUnitProperty_StreamFormat,
        INPUT,
        &mut actual,
    ) || !get(
        unit,
        au::kAudioUnitProperty_StreamFormat,
        au::kAudioUnitScope_Output,
        &mut hardware,
    ) || hardware.mSampleRate != expected.mSampleRate
        || hardware.mChannelsPerFrame != channels
    {
        return Ok(None);
    }
    let client = crate::native::format(actual)?;
    let expected = crate::native::format(expected)?;
    Ok((client == expected).then_some(client))
}
fn set<T>(unit: au::AudioUnit, id: u32, scope: u32, value: &T) -> i32 {
    // SAFETY: Each caller selects the SDK's specified type for this property and bus.
    unsafe {
        au::AudioUnitSetProperty(
            unit,
            id,
            scope,
            0,
            std::ptr::from_ref(value).cast(),
            size_of::<T>() as u32,
        )
    }
}
fn get<T>(unit: au::AudioUnit, id: u32, scope: u32, value: &mut T) -> bool {
    let mut size = size_of::<T>() as u32;
    // SAFETY: Each caller supplies initialized writable storage of the SDK's expected type.
    unsafe {
        au::AudioUnitGetProperty(
            unit,
            id,
            scope,
            0,
            NonNull::from(value).cast(),
            NonNull::from(&mut size),
        ) == 0
            && size == size_of::<T>() as u32
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::playback::tests::{
        allocations::{AllocationCounts, tracked},
        block, producer,
    };
    use objc2_core_audio_types::{AudioBuffer, AudioTimeStampFlags};

    #[test]
    fn output_unit_acknowledges_only_a_whole_silent_slice_and_preserves_the_exact_cut() {
        let mut producer = producer(PlaybackRoute::Float32Compatibility);
        producer
            .write(&block(0, &[1000, -1000, 2000, -2000]), 0, 2)
            .unwrap();
        let context = Context {
            conversion: None,
            ring: producer.ring.clone(),
            channels: 2,
            timing: Timing::new(),
            entered: AtomicBool::new(false),
            silent_host: AtomicU64::new(0),
        };
        let ptr = NonNull::from(&context).cast();
        // SAFETY: All fields contain plain numeric values and the SDK accepts zero timestamps.
        let mut stamp: AudioTimeStamp = unsafe { std::mem::zeroed() };
        stamp.mFlags = AudioTimeStampFlags::SampleHostTimeValid;
        let mut flags = au::AudioUnitRenderActionFlags::empty();
        let mut pcm = [0_f32; 2];
        let mut output = AudioBufferList {
            mNumberBuffers: 1,
            mBuffers: [AudioBuffer {
                mNumberChannels: 2,
                mDataByteSize: 8,
                mData: pcm.as_mut_ptr().cast(),
            }],
        };
        for (enabled, host, delivered, quiet_since, first) in [
            (true, 10, 1, 0, 1000.0),
            (false, 11, 1, 11, 0.0),
            (false, 12, 1, 11, 0.0),
            (true, 13, 2, 0, 2000.0),
            (true, 14, 2, 14, 0.0),
        ] {
            context.ring.enabled.store(enabled, Ordering::Release);
            if host == 14 {
                context.ring.finished.store(true, Ordering::Release);
            }
            stamp.mHostTime = host;
            stamp.mSampleTime = host as f64;
            let (status, allocations) = tracked(|| {
                // SAFETY: All pointers refer to owned live SDK values for this synchronous call.
                unsafe {
                    callback(
                        ptr,
                        NonNull::from(&mut flags),
                        NonNull::from(&mut stamp),
                        0,
                        1,
                        &mut output,
                    )
                }
            });
            assert_eq!(status, 0);
            assert_eq!(allocations, AllocationCounts::default());
            assert_eq!(f64::from(pcm[0]) * 8388608., first);
            assert_eq!(context.ring.consumed.load(Ordering::Acquire), delivered);
            assert_eq!(context.silent_host.load(Ordering::Acquire), quiet_since);
        }
        // SAFETY: The data buffer spans one frame. Its size must reject the declared two frames.
        unsafe {
            callback(
                ptr,
                NonNull::from(&mut flags),
                NonNull::from(&mut stamp),
                0,
                2,
                &mut output,
            );
        }
        assert_eq!(
            context.ring.fault.detail().unwrap().reason,
            OutputFaultReason::CallbackBufferSize
        );
    }
}
