//! scrcpy's H.264 as CoreMedia objects: the format description of a configuration and a sample
//! buffer per frame. The display layer, the screenshot's decoder and the MP4 writer all start
//! from these.

use std::ffi::c_void;
use std::ptr::{self, NonNull};

use objc2_core_foundation::CFRetained;
use objc2_core_media::{
    CMBlockBuffer, CMFormatDescription, CMSampleBuffer, CMSampleTimingInfo, CMTime,
    CMVideoFormatDescriptionCreateFromH264ParameterSets, kCMBlockBufferAssureMemoryNowFlag,
    kCMTimeInvalid,
};
use thiserror::Error;

use crate::mirror::h264::{H264Error, ParameterSets};

#[derive(Debug, Error)]
pub enum SampleError {
    #[error(transparent)]
    H264(#[from] H264Error),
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

/// The format description of an H.264 stream, from its SPS and PPS.
pub fn format_description(config: &[u8]) -> Result<CFRetained<CMFormatDescription>, SampleError> {
    let sets = ParameterSets::from_config(config)?;
    let pointers = [NonNull::from(&sets.sps[0]), NonNull::from(&sets.pps[0])];
    let sizes = [sets.sps.len(), sets.pps.len()];
    let mut out: *const CMFormatDescription = ptr::null();
    // SAFETY: two parameter sets, both non-empty (`from_config` checks), outliving the call;
    // `out` is written on success.
    let status = unsafe {
        CMVideoFormatDescriptionCreateFromH264ParameterSets(
            None,
            pointers.len(),
            NonNull::from(&pointers[0]),
            NonNull::from(&sizes[0]),
            4,
            NonNull::from(&mut out),
        )
    };
    check(
        "CMVideoFormatDescriptionCreateFromH264ParameterSets",
        status,
    )?;
    let out = NonNull::new(out.cast_mut()).ok_or(SampleError::CoreMedia {
        call: "CMVideoFormatDescriptionCreateFromH264ParameterSets",
        status,
    })?;
    // SAFETY: a "Create" function: we own the reference it returned.
    Ok(unsafe { CFRetained::from_raw(out) })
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

/// One AVCC frame as a sample buffer shown as `timing` says. The block buffer owns a copy of
/// `avcc`, which the caller can reuse at once.
pub fn sample_buffer(
    avcc: &[u8],
    format: &CMFormatDescription,
    timing: Timing,
) -> Result<CFRetained<CMSampleBuffer>, SampleError> {
    let mut block: *mut CMBlockBuffer = ptr::null_mut();
    // SAFETY: no memory block given, so CoreMedia allocates `avcc.len()` bytes; `block` is
    // written on success.
    let status = unsafe {
        CMBlockBuffer::create_with_memory_block(
            None,
            ptr::null_mut(),
            avcc.len(),
            None,
            ptr::null(),
            0,
            avcc.len(),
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
    // SAFETY: the block holds exactly `avcc.len()` bytes; `avcc` is non-empty (`to_avcc` checks).
    let status = unsafe {
        CMBlockBuffer::replace_data_bytes(
            NonNull::from(&avcc[0]).cast::<c_void>(),
            &block,
            0,
            avcc.len(),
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
    let size = avcc.len();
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
