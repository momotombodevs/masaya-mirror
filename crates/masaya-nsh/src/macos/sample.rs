//! scrcpy's H.264 and H.265 as CoreMedia objects: the format of a configuration and a sample
//! buffer per frame. The display layer, the screenshot's decoder and the MP4 writer all start
//! from these.

use std::ptr::NonNull;

use objc2_core_foundation::CFRetained;
use objc2_core_media::{
    CMFormatDescription, CMSampleBuffer, CMSampleTimingInfo, CMTime,
    CMVideoFormatDescriptionCreateFromH264ParameterSets,
    CMVideoFormatDescriptionCreateFromHEVCParameterSets, CMVideoFormatDescriptionGetDimensions,
    kCMTimeInvalid, kCMVideoCodecType_HEVC,
};
use objc2_video_toolbox::VTIsHardwareDecodeSupported;
use thiserror::Error;

use super::coremedia::{self, CmError};
use crate::input::mapping::VideoSize;
use crate::mirror::codec::{Codec, CodecConfig, CodecError, ParameterSets, to_length_prefixed};

#[derive(Debug, Error)]
pub enum SampleError {
    #[error(transparent)]
    Codec(#[from] CodecError),
    #[error(transparent)]
    CoreMedia(#[from] CmError),
}

/// The phone's presentation time (microseconds) as a `CMTime`.
pub(crate) fn pts_time(pts: u64) -> CMTime {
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
pub(crate) struct VideoFormat {
    codec: Codec,
    description: CFRetained<CMFormatDescription>,
}

impl VideoFormat {
    pub(crate) fn new(config: &CodecConfig) -> Result<Self, SampleError> {
        let sets = ParameterSets::from_config(config)?;
        let units = sets.units();
        let pointers: Vec<NonNull<u8>> = units.iter().map(|unit| NonNull::from(&unit[0])).collect();
        let sizes: Vec<usize> = units.iter().map(|unit| unit.len()).collect();
        let description = match config.codec {
            Codec::H264 => coremedia::create(
                "CMVideoFormatDescriptionCreateFromH264ParameterSets",
                // SAFETY: the SPS and the PPS, both non-empty (`units` says so), outliving the
                // call.
                |out| unsafe {
                    CMVideoFormatDescriptionCreateFromH264ParameterSets(
                        None,
                        pointers.len(),
                        NonNull::from(&pointers[0]),
                        NonNull::from(&sizes[0]),
                        4,
                        out.cast(),
                    )
                },
            ),
            Codec::H265 => coremedia::create(
                "CMVideoFormatDescriptionCreateFromHEVCParameterSets",
                // SAFETY: the VPS, the SPS and the PPS, all non-empty (`units` says so),
                // outliving the call; no extensions.
                |out| unsafe {
                    CMVideoFormatDescriptionCreateFromHEVCParameterSets(
                        None,
                        pointers.len(),
                        NonNull::from(&pointers[0]),
                        NonNull::from(&sizes[0]),
                        4,
                        None,
                        out.cast(),
                    )
                },
            ),
        }?;
        Ok(Self {
            codec: config.codec,
            description,
        })
    }

    pub(crate) fn description(&self) -> &CMFormatDescription {
        &self.description
    }

    /// The picture's size, as the parameter sets give it.
    pub(crate) fn size(&self) -> VideoSize {
        // SAFETY: a valid video format description.
        let size = unsafe { CMVideoFormatDescriptionGetDimensions(&self.description) };
        VideoSize {
            width: size.width.max(0) as u32,
            height: size.height.max(0) as u32,
        }
    }

    /// One frame (Annex-B) of this stream as a sample buffer shown as `timing` says. `scratch`
    /// holds the length-prefixed frame during the call, so one buffer serves every frame.
    pub(crate) fn sample(
        &self,
        annexb: &[u8],
        scratch: &mut Vec<u8>,
        timing: Timing,
    ) -> Result<CFRetained<CMSampleBuffer>, SampleError> {
        to_length_prefixed(self.codec, annexb, scratch)?;
        // Decoded in the order presented, as scrcpy's own recorder writes them (`dts = pts`):
        // the phone's encoder sends no B-frames.
        let timing = match timing {
            Timing::Presented(pts) => Some(CMSampleTimingInfo {
                // SAFETY: a constant CoreMedia defines.
                duration: unsafe { kCMTimeInvalid },
                presentationTimeStamp: pts,
                decodeTimeStamp: pts,
            }),
            Timing::Immediate => None,
        };
        Ok(coremedia::sample_buffer(
            scratch,
            &self.description,
            1,
            scratch.len(),
            timing,
        )?)
    }
}

/// When a sample shows.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Timing {
    /// At the phone's presentation time, as a file or a decoder needs.
    Presented(CMTime),
    /// As soon as it is decoded: the mirror wants the newest frame now, and the phone's timing
    /// would only add latency.
    Immediate,
}
