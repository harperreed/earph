// ABOUTME: Converts continuous local Float32 audio at the selected device's rate.
// ABOUTME: Keeps source progress and converter history intact across silent hardware callbacks.

use super::*;
use objc2_audio_toolbox as au;
use objc2_core_audio_types::{
    AudioBuffer, AudioStreamBasicDescription, AudioStreamPacketDescription,
};
use std::cell::UnsafeCell;

pub(super) struct LocalConversion {
    state: UnsafeCell<Converter>,
    pub(super) storage_bytes: u64,
    pub(super) maximum_slice: u32,
}
struct Converter {
    handle: au::AudioConverterRef,
    input: Input,
    source_rate: u32,
    device_rate: u32,
    emitted: u64,
    drained: bool,
}
struct Input {
    ring: Arc<Ring>,
    samples: Box<[f32]>,
}
impl LocalConversion {
    pub(super) fn new(ring: Arc<Ring>, source_rate: u32, device_rate: u32) -> Option<Self> {
        let channels = (ring.frame_bytes / size_of::<f32>()) as u32;
        let mut source = AudioStreamBasicDescription {
            mSampleRate: f64::from(source_rate),
            mFormatID: u32::from_be_bytes(*b"lpcm"),
            mFormatFlags: 9,
            mBytesPerPacket: channels * 4,
            mFramesPerPacket: 1,
            mBytesPerFrame: channels * 4,
            mChannelsPerFrame: channels,
            mBitsPerChannel: 32,
            mReserved: 0,
        };
        let mut device = source;
        device.mSampleRate = f64::from(device_rate);
        let mut handle = std::ptr::null_mut();
        // SAFETY: These descriptions contain packed interleaved Float32 PCM. Creation starts no IO.
        let status = unsafe {
            au::AudioConverterNew(
                NonNull::from(&mut source),
                NonNull::from(&mut device),
                NonNull::from(&mut handle),
            )
        };
        if status != 0 || handle.is_null() {
            return None;
        }
        // The SDK may call the input procedure repeatedly within one fill.
        let storage_frames = ring.capacity.min(1024);
        let samples = vec![0.0; storage_frames as usize * channels as usize].into_boxed_slice();
        let storage_bytes = (samples.len() * size_of::<f32>()) as u64;
        // The SDK's sizing property includes filter lookahead and packet rounding for these rates.
        let mut output_bytes = (ring.capacity * ring.frame_bytes as u64) as u32;
        let mut size = size_of_val(&output_bytes) as u32;
        // SAFETY: This read/write property takes one UInt32 byte count and starts no IO.
        let status = unsafe {
            au::AudioConverterGetProperty(
                handle,
                au::kAudioConverterPropertyCalculateOutputBufferSize,
                NonNull::from(&mut size),
                NonNull::from(&mut output_bytes).cast(),
            )
        };
        let maximum_slice = if status == 0 && size == size_of_val(&output_bytes) as u32 {
            (output_bytes / ring.frame_bytes as u32).min(8192)
        } else {
            0
        };
        Some(Self {
            state: UnsafeCell::new(Converter {
                handle,
                input: Input { ring, samples },
                source_rate,
                device_rate,
                emitted: 0,
                drained: false,
            }),
            storage_bytes,
            maximum_slice,
        })
    }
    /// Caller owns the render guard. The hardware buffer has already been validated and cleared.
    pub(super) unsafe fn render(&self, ring: &Ring, bytes: &mut [u8]) -> u64 {
        ring.callbacks.fetch_add(1, Ordering::Relaxed);
        if !ring.enabled.load(Ordering::Acquire) || ring.fault.is_set() {
            return 0;
        }
        // SAFETY: The enclosing callback guard grants exclusive access, including the synchronous SDK input callback.
        let converter = unsafe { &mut *self.state.get() };
        if converter.drained {
            return 0;
        }
        let mut frames = (bytes.len() / ring.frame_bytes) as u32;
        let mut output = AudioBufferList {
            mNumberBuffers: 1,
            mBuffers: [AudioBuffer {
                mNumberChannels: (ring.frame_bytes / 4) as u32,
                mDataByteSize: bytes.len() as u32,
                mData: bytes.as_mut_ptr().cast(),
            }],
        };
        // SAFETY: The validated destination and exclusive input state live throughout this synchronous fill.
        let status = unsafe {
            au::AudioConverterFillComplexBufferRealtimeSafe(
                converter.handle,
                Some(pull),
                std::ptr::from_mut(&mut converter.input).cast(),
                NonNull::from(&mut frames),
                NonNull::from(&mut output),
                std::ptr::null_mut(),
            )
        };
        if status != 0 || frames as usize > bytes.len() / ring.frame_bytes {
            ring.fail(OutputFaultReason::NativeConversion);
            bytes.fill(0);
            return 0;
        }
        converter.emitted += u64::from(frames);
        let read = ring.read.load(Ordering::Acquire);
        let consumed = if frames == 0
            && ring.finished.load(Ordering::Acquire)
            && read == ring.write.load(Ordering::Acquire)
        {
            converter.drained = true;
            read
        } else {
            let mapped = u128::from(converter.emitted) * u128::from(converter.source_rate)
                / u128::from(converter.device_rate);
            mapped.min(u128::from(read)) as u64
        };
        ring.consumed.store(consumed, Ordering::Release);
        u64::from(frames)
    }
}
impl Drop for Converter {
    fn drop(&mut self) {
        // SAFETY: The unit has released its callback or never registered it. The converter owns no device.
        unsafe { au::AudioConverterDispose(self.handle) };
    }
}
unsafe extern "C-unwind" fn pull(
    _: au::AudioConverterRef,
    mut count: NonNull<u32>,
    mut list: NonNull<AudioBufferList>,
    _: *mut *mut AudioStreamPacketDescription,
    input: *mut c_void,
) -> i32 {
    // SAFETY: render passes its own unique input state for this synchronous conversion only.
    let input = unsafe { &mut *input.cast::<Input>() };
    let ring = &input.ring;
    // SAFETY: The converter supplies writable packet count and space for one interleaved buffer.
    let (count, list) = unsafe { (count.as_mut(), list.as_mut()) };
    let read = ring.read.load(Ordering::Relaxed);
    let finished = ring.finished.load(Ordering::Acquire);
    let write = ring.write.load(Ordering::Acquire);
    let Some(available) = write.checked_sub(read).filter(|n| *n <= ring.capacity) else {
        ring.fail(OutputFaultReason::RingCursorInvalid);
        return -50;
    };
    if *count > 0 && available == 0 && !finished {
        ring.fail_with_frames(
            OutputFaultReason::RingUnderrun,
            Some(u64::from(*count)),
            Some(0),
        );
        return -50;
    }
    let size = size_of_val(&*input.samples);
    let frames = available
        .min(u64::from(*count))
        .min((size / ring.frame_bytes) as u64);
    let nbytes = frames as usize * ring.frame_bytes;
    // SAFETY: The aligned staging allocation is exclusively owned by this invocation. The SDK releases
    // the preceding input span before requesting another and never writes the returned samples.
    let bytes =
        unsafe { std::slice::from_raw_parts_mut(input.samples.as_mut_ptr().cast::<u8>(), nbytes) };
    ring.copy_input(bytes, read, frames);
    *count = frames as u32;
    list.mNumberBuffers = 1;
    list.mBuffers[0] = AudioBuffer {
        mNumberChannels: (ring.frame_bytes / 4) as u32,
        mDataByteSize: nbytes as u32,
        mData: if frames == 0 {
            std::ptr::null_mut()
        } else {
            input.samples.as_mut_ptr().cast()
        },
    };
    0
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::playback::{Ordering, Ring};
    use std::sync::Arc;

    #[test]
    fn hardware_slice_reserves_input_for_sdk_filter_lookahead() {
        let make = |frames| {
            LocalConversion::new(
                Arc::new(Ring::new(frames, 8, None).unwrap()),
                48_000,
                44_100,
            )
            .unwrap()
        };
        assert_eq!(make(2).maximum_slice, 0);
        assert!((512..2048).contains(&make(2048).maximum_slice));
    }

    fn captured(source: u32, output: u32, frames: usize, hold: bool) -> Vec<u8> {
        let ring = Arc::new(Ring::new(frames as u32, 4, None).unwrap());
        for (i, sample) in ring.bytes.as_chunks::<4>().0.iter().enumerate() {
            let value = ((i % 67) as f32 / 67.0 - 0.5).to_ne_bytes();
            for (cell, byte) in sample.iter().zip(value) {
                cell.store(byte, Ordering::Relaxed);
            }
        }
        ring.write.store(frames as u64, Ordering::Release);
        ring.finished.store(true, Ordering::Release);
        ring.enabled.store(true, Ordering::Release);
        let converter = LocalConversion::new(ring.clone(), source, output).unwrap();
        let mut result = Vec::new();
        let mut buffer = vec![0u8; 127 * 4];
        for slice in 0..100 {
            if hold && slice == 3 {
                let consumed = ring.consumed.load(Ordering::Acquire);
                let pulled = ring.read.load(Ordering::Acquire);
                ring.enabled.store(false, Ordering::Release);
                buffer.fill(0);
                // SAFETY: This single test thread owns the simulated callback sequence.
                assert_eq!(unsafe { converter.render(&ring, &mut buffer) }, 0);
                assert!(buffer.iter().all(|&byte| byte == 0));
                assert_eq!(ring.consumed.load(Ordering::Acquire), consumed);
                assert_eq!(ring.read.load(Ordering::Acquire), pulled);
                ring.enabled.store(true, Ordering::Release);
            }
            buffer.fill(0);
            // SAFETY: This single test thread owns the simulated callback sequence.
            let (n, allocations) = crate::playback::tests::allocations::tracked(|| unsafe {
                converter.render(&ring, &mut buffer)
            });
            assert_eq!(allocations, Default::default());
            assert!(!ring.fault.is_set(), "{:?}", ring.fault.detail());
            result.extend_from_slice(&buffer[..n as usize * 4]);
            if n == 0 {
                break;
            }
        }
        assert_eq!(ring.consumed.load(Ordering::Acquire), frames as u64);
        result
    }
    #[test]
    fn a_hold_preserves_each_device_sample_and_drains_partial_slices_at_both_rates() {
        for (source, output) in [(44_100, 48_000), (48_000, 44_100)] {
            for frames in [17, 4095] {
                let straight = captured(source, output, frames, false);
                assert!(straight.iter().any(|v| *v != 0));
                let ideal = frames as f64 * f64::from(output) / f64::from(source);
                assert!((straight.len() as f64 / 4.0 - ideal).abs() <= 1.0);
                assert_eq!(straight, captured(source, output, frames, true));
            }
        }
    }
}
