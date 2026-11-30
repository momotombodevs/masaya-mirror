//! scrcpy's H.264 and H.265 as CoreMedia objects: the format of a configuration and a sample
//! buffer per frame. The display layer, the screenshot's decoder and the MP4 writer all start
//! from these.

use std::ffi::c_void;
use std::ptr::{self, NonNull};

use objc2_core_foundation::CFRetained;
use objc2_core_media::{
    CMBlockBuffer, CMFormatDescription, CMSampleBuffer, CMSampleTimingInfo, CMTime,
    CMVideoFormatDescriptionCreateFromH264ParameterSets,
    CMVideoFormatDescriptionCreateFromHEVCParameterSets, CMVideoFormatDescriptionGetDimensions,
    kCMBlockBufferAssureMemoryNowFlag, kCMTimeInvalid, kCMVideoCodecType_HEVC,
};
use objc2_video_toolbox::VTIsHardwareDecodeSupported;
use thiserror::Error;

use crate::mirror::codec::{Codec, CodecConfig, CodecError, ParameterSets, to_length_prefixed};

#[derive(Debug, Error)]
pub enum SampleError {
    #[error(transparent)]
    Codec(#[from] CodecError),
    #[error("{call} failed with status {status}")]
    CoreMedia { call: &'static str, status: i32 },
}

/// `Ok` for CoreMedia's `noErr`, else the call and its status.
pub fn check(call: &'static str, status: i32) -> Result<(), SampleError> {
    if status == 0 {
        Ok(())
    } else {
        Err(SampleError::CoreMedia { call, status })
    }
}

/// The phone's presentation time (microseconds) as a `CMTime`.
pub fn pts_time(pts: u64) -> CMTime {
    // SAFETY: plain value construction.
    unsafe { CMTime::new(pts.min(i64::MAX as u64) as i64, 1_000_000) }
}

/// Whether VideoToolbox decodes H.265 in hardware on this Mac.
pub fn hevc_supported() -> bool {
    // SAFETY: a plain query with one of CoreMedia's codec types.
    unsafe { VTIsHardwareDecodeSupported(kCMVideoCodecType_HEVC) }
}

/// A stream's format: its codec, and CoreMedia's description of it from its parameter sets.
#[derive(Debug, Clone)]
pub struct VideoFormat {
    codec: Codec,
    description: CFRetained<CMFormatDescription>,
}

impl VideoFormat {
    pub fn new(config: &CodecConfig) -> Result<Self, SampleError> {
        let sets = ParameterSets::from_config(config)?;
        let units = sets.units();
        let pointers: Vec<NonNull<u8>> = units.iter().map(|unit| NonNull::from(&unit[0])).collect();
        let sizes: Vec<usize> = units.iter().map(|unit| unit.len()).collect();
        let mut out: *const CMFormatDescription = ptr::null();
        let (call, status) = match config.codec {
            Codec::H264 => (
                "CMVideoFormatDescriptionCreateFromH264ParameterSets",
                // SAFETY: the SPS and the PPS, both non-empty (`units` says so), outliving the
                // call; `out` is written on success.
                unsafe {
                    CMVideoFormatDescriptionCreateFromH264ParameterSets(
                        None,
                        pointers.len(),
                        NonNull::from(&pointers[0]),
                        NonNull::from(&sizes[0]),
                        4,
                        NonNull::from(&mut out),
                    )
                },
            ),
            Codec::H265 => (
                "CMVideoFormatDescriptionCreateFromHEVCParameterSets",
                // SAFETY: the VPS, the SPS and the PPS, all non-empty (`units` says so),
                // outliving the call; no extensions; `out` is written on success.
                unsafe {
                    CMVideoFormatDescriptionCreateFromHEVCParameterSets(
                        None,
                        pointers.len(),
                        NonNull::from(&pointers[0]),
                        NonNull::from(&sizes[0]),
                        4,
                        None,
                        NonNull::from(&mut out),
                    )
                },
            ),
        };
        check(call, status)?;
        let out = NonNull::new(out.cast_mut()).ok_or(SampleError::CoreMedia { call, status })?;
        Ok(Self {
            codec: config.codec,
            // SAFETY: a "Create" function: we own the reference it returned.
            description: unsafe { CFRetained::from_raw(out) },
        })
    }

    pub fn description(&self) -> &CMFormatDescription {
        &self.description
    }

    /// The picture's width and height, as the parameter sets give them.
    pub fn dimensions(&self) -> (u32, u32) {
        // SAFETY: a valid video format description.
        let size = unsafe { CMVideoFormatDescriptionGetDimensions(&self.description) };
        (size.width.max(0) as u32, size.height.max(0) as u32)
    }

    /// One frame (Annex-B) of this stream as a sample buffer shown as `timing` says. `scratch`
    /// holds the length-prefixed frame during the call, so one buffer serves every frame.
    pub fn sample(
        &self,
        annexb: &[u8],
        scratch: &mut Vec<u8>,
        timing: Timing,
    ) -> Result<CFRetained<CMSampleBuffer>, SampleError> {
        to_length_prefixed(self.codec, annexb, scratch)?;
        sample_buffer(scratch, &self.description, timing)
    }
}

/// When a sample shows.
#[derive(Debug, Clone, Copy)]
pub enum Timing {
    /// At the phone's presentation time, as a file or a decoder needs.
    Presented(CMTime),
    /// As soon as it is decoded: the mirror wants the newest frame now, and the phone's timing
    /// would only add latency.
    Immediate,
}

/// One length-prefixed frame as a sample buffer shown as `timing` says. The block buffer owns a
/// copy of `frame`, which the caller can reuse at once.
fn sample_buffer(
    frame: &[u8],
    format: &CMFormatDescription,
    timing: Timing,
) -> Result<CFRetained<CMSampleBuffer>, SampleError> {
    let mut block: *mut CMBlockBuffer = ptr::null_mut();
    // SAFETY: no memory block given, so CoreMedia allocates `frame.len()` bytes; `block` is
    // written on success.
    let status = unsafe {
        CMBlockBuffer::create_with_memory_block(
            None,
            ptr::null_mut(),
            frame.len(),
            None,
            ptr::null(),
            0,
            frame.len(),
            kCMBlockBufferAssureMemoryNowFlag,
            NonNull::from(&mut block),
        )
    };
    check("CMBlockBufferCreateWithMemoryBlock", status)?;
    let block = NonNull::new(block).ok_or(SampleError::CoreMedia {
        call: "CMBlockBufferCreateWithMemoryBlock",
        status,
    })?;
    // SAFETY: a "Create" function: we own the reference.
    let block = unsafe { CFRetained::from_raw(block) };
    // SAFETY: the block holds exactly `frame.len()` bytes; `frame` is non-empty
    // (`to_length_prefixed` checks).
    let status = unsafe {
        CMBlockBuffer::replace_data_bytes(
            NonNull::from(&frame[0]).cast::<c_void>(),
            &block,
            0,
            frame.len(),
        )
    };
    check("CMBlockBufferReplaceDataBytes", status)?;

    // Decoded in the order presented, as scrcpy's own recorder writes them (`dts = pts`): the
    // phone's encoder sends no B-frames.
    let pts = match timing {
        Timing::Presented(pts) => Some(pts),
        Timing::Immediate => None,
    };
    let timing = pts.map(|pts| CMSampleTimingInfo {
        // SAFETY: a constant CoreMedia defines.
        duration: unsafe { kCMTimeInvalid },
        presentationTimeStamp: pts,
        decodeTimeStamp: pts,
    });
    let size = frame.len();
    let mut sample: *mut CMSampleBuffer = ptr::null_mut();
    // SAFETY: one sample of `size` bytes with one timing entry or none; `sample` is written on
    // success.
    let status = unsafe {
        CMSampleBuffer::create_ready(
            None,
            Some(&block),
            Some(format),
            1,
            usize::from(timing.is_some()) as _,
            timing.as_ref().map_or(ptr::null(), ptr::from_ref),
            1,
            &size,
            NonNull::from(&mut sample),
        )
    };
    check("CMSampleBufferCreateReady", status)?;
    let sample = NonNull::new(sample).ok_or(SampleError::CoreMedia {
        call: "CMSampleBufferCreateReady",
        status,
    })?;
    // SAFETY: a "Create" function: we own the reference.
    Ok(unsafe { CFRetained::from_raw(sample) })
}
