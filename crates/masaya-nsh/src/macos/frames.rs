//! Pictures of the stream: VideoToolbox decodes its frames into BGRA pixel buffers (scaled when
//! asked), and ImageIO writes them as PNG. The display layer decodes inside AVFoundation and
//! hands nothing back, so screenshots and GIFs decode the stream themselves.

use std::ptr::{self, NonNull};
use std::sync::{Arc, Mutex};

use block2::RcBlock;
use objc2_core_foundation::{CFDictionary, CFMutableData, CFNumber, CFRetained, CFString, CFType};
use objc2_core_graphics::CGImage;
use objc2_core_media::{CMFormatDescription, CMTime, CMVideoFormatDescriptionGetDimensions};
use objc2_core_video::{
    CVImageBuffer, CVPixelBuffer, kCVPixelBufferHeightKey, kCVPixelBufferPixelFormatTypeKey,
    kCVPixelBufferWidthKey, kCVPixelFormatType_32BGRA,
};
use objc2_foundation::{NSData, NSDataBase64EncodingOptions, NSTimeZone};
use objc2_image_io::CGImageDestination;
use objc2_video_toolbox::{
    VTCreateCGImageFromCVPixelBuffer, VTDecodeFrameFlags, VTDecodeInfoFlags, VTDecompressionSession,
};

use super::sample::{SampleError, check, format_description, pts_time, sample_buffer};
use crate::media::fit_within;
use crate::mirror::h264;
use crate::mirror::sink::Snapshot;

/// Decodes one stream's frames into pictures, one call at a time.
pub struct FrameDecoder {
    session: CFRetained<VTDecompressionSession>,
    format: CFRetained<CMFormatDescription>,
    /// The pictures' size.
    size: (u32, u32),
    /// One AVCC buffer, reused for every frame.
    avcc: Vec<u8>,
}

/// SAFETY: a decompression session may be used from any thread; `&mut self` keeps its calls
/// from running at the same time.
unsafe impl Send for FrameDecoder {}

/// A decoded picture, kept by the decoder's output.
pub struct Picture(pub CFRetained<CVPixelBuffer>);

/// SAFETY: a pixel buffer the decoder is done with is only read.
unsafe impl Send for Picture {}

impl FrameDecoder {
    /// A decoder of the stream `config` describes, giving pictures that fit `max_edge`
    /// (VideoToolbox scales them down) or at the stream's own size.
    pub fn new(config: &[u8], max_edge: Option<u32>) -> Result<Self, SampleError> {
        let format = format_description(config)?;
        // SAFETY: a valid H.264 format description.
        let stream = unsafe { CMVideoFormatDescriptionGetDimensions(&format) };
        let stream = (stream.width.max(0) as u32, stream.height.max(0) as u32);
        let size = max_edge.map_or(stream, |edge| fit_within(stream.0, stream.1, edge));
        // SAFETY: constants CoreVideo defines.
        let keys: [&CFString; 3] = unsafe {
            [
                kCVPixelBufferPixelFormatTypeKey,
                kCVPixelBufferWidthKey,
                kCVPixelBufferHeightKey,
            ]
        };
        let values = [
            CFNumber::new_i32(kCVPixelFormatType_32BGRA as i32),
            CFNumber::new_i32(size.0 as i32),
            CFNumber::new_i32(size.1 as i32),
        ];
        let values = values.each_ref().map(|value| &**value);
        let attributes = CFDictionary::from_slices(&keys, &values);
        let mut session: *mut VTDecompressionSession = ptr::null_mut();
        // SAFETY: a valid H.264 format description and attributes of CoreVideo's keys; no
        // callback record (frames are decoded with an output handler); `session` is written on
        // success.
        let status = unsafe {
            VTDecompressionSession::create(
                None,
                &format,
                None,
                Some(attributes.as_ref()),
                ptr::null(),
                NonNull::from(&mut session),
            )
        };
        check("VTDecompressionSessionCreate", status)?;
        let session = NonNull::new(session).ok_or(SampleError::CoreMedia {
            call: "VTDecompressionSessionCreate",
            status,
        })?;
        Ok(Self {
            // SAFETY: a "Create" function: we own the reference.
            session: unsafe { CFRetained::from_raw(session) },
            format,
            size,
            avcc: Vec::new(),
        })
    }

    /// The size of the pictures it gives.
    pub fn picture_size(&self) -> (u32, u32) {
        self.size
    }

    /// Decodes one frame (Annex-B) presented at `pts` (microseconds): its picture, or `None`
    /// when the decoder dropped it.
    pub fn decode(&mut self, data: &[u8], pts: u64) -> Result<Option<Picture>, SampleError> {
        h264::to_avcc(data, &mut self.avcc)?;
        let sample = sample_buffer(&self.avcc, &self.format, Some(pts_time(pts)))?;
        let out: Arc<Mutex<Option<Picture>>> = Arc::default();
        let decoded = out.clone();
        let handler: RcBlock<dyn Fn(i32, VTDecodeInfoFlags, *mut CVImageBuffer, CMTime, CMTime)> =
            RcBlock::new(
                move |status: i32,
                      _flags: VTDecodeInfoFlags,
                      buffer: *mut CVImageBuffer,
                      _pts: CMTime,
                      _duration: CMTime| {
                    if status != 0 {
                        return;
                    }
                    if let Some(buffer) = NonNull::new(buffer) {
                        // SAFETY: VideoToolbox passes a valid buffer for the call; retaining it
                        // keeps it past the call.
                        let picture = Picture(unsafe { CFRetained::retain(buffer) });
                        *decoded
                            .lock()
                            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(picture);
                    }
                },
            );
        // SAFETY: no asynchronous or temporal flags, so the handler runs before the call
        // returns; the sample and the block outlive the call.
        let status = unsafe {
            self.session.decode_frame_with_output_handler(
                &sample,
                VTDecodeFrameFlags(0),
                ptr::null_mut(),
                RcBlock::as_ptr(&handler),
            )
        };
        check("VTDecompressionSessionDecodeFrame", status)?;
        let picture = out
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .take();
        Ok(picture)
    }
}

impl Drop for FrameDecoder {
    fn drop(&mut self) {
        // SAFETY: the session is ours and is not used after this.
        unsafe { self.session.invalidate() };
    }
}

/// A picture as an image.
pub fn image(picture: &Picture) -> Result<CFRetained<CGImage>, SampleError> {
    let mut image: *mut CGImage = ptr::null_mut();
    // SAFETY: a valid pixel buffer; `image` is written on success.
    let status =
        unsafe { VTCreateCGImageFromCVPixelBuffer(&picture.0, None, NonNull::from(&mut image)) };
    check("VTCreateCGImageFromCVPixelBuffer", status)?;
    let image = NonNull::new(image).ok_or(SampleError::CoreMedia {
        call: "VTCreateCGImageFromCVPixelBuffer",
        status,
    })?;
    // SAFETY: a "Create" function: we own the reference.
    Ok(unsafe { CFRetained::from_raw(image) })
}

/// ImageIO properties of a file or of one of its images.
pub type Properties = CFRetained<CFDictionary<CFString, CFType>>;

/// Writes `images` with ImageIO as one file of the type `uti` (`public.png`,
/// `com.compuserve.gif`): `properties` of the file, and of each image beside it.
pub fn encode(
    uti: &'static str,
    properties: Option<&CFDictionary<CFString, CFType>>,
    images: &[(CFRetained<CGImage>, Option<Properties>)],
) -> Result<Vec<u8>, SampleError> {
    let failed = SampleError::CoreMedia {
        call: "CGImageDestination",
        status: -1,
    };
    let data = CFMutableData::new(None, 0).ok_or(SampleError::CoreMedia {
        call: "CFDataCreateMutable",
        status: -1,
    })?;
    let uti = CFString::from_static_str(uti);
    // SAFETY: a mutable data to write into and a known image type.
    let destination = unsafe { CGImageDestination::with_data(&data, &uti, images.len(), None) }
        .ok_or(SampleError::CoreMedia {
            call: "CGImageDestinationCreateWithData",
            status: -1,
        })?;
    // SAFETY: dictionaries of ImageIO's property keys, and valid images.
    unsafe {
        if let Some(properties) = properties {
            destination.set_properties(Some(properties.as_ref()));
        }
        for (image, properties) in images {
            destination.add_image(
                image,
                properties.as_deref().map(|properties| properties.as_ref()),
            );
        }
        if !destination.finalize() {
            return Err(failed);
        }
    }
    Ok(data.to_vec())
}

/// Why a screenshot was not taken.
#[derive(Debug)]
pub enum ScreenshotError {
    /// The video has not shown a frame yet.
    NoImage,
    Failed(SampleError),
}

/// The PNG of the newest frame of `snapshot`, at the stream's size: its keyframe and the
/// deltas after it are decoded, as the layer did.
pub fn screenshot(snapshot: &Snapshot) -> Result<Vec<u8>, ScreenshotError> {
    let mut decoder = FrameDecoder::new(&snapshot.config, None).map_err(ScreenshotError::Failed)?;
    let mut newest = None;
    for frame in &snapshot.frames {
        match decoder.decode(&frame.data, frame.pts) {
            Ok(Some(picture)) => newest = Some(picture),
            Ok(None) => {}
            Err(error) => log::warn!("screenshot: a frame did not decode: {error}"),
        }
    }
    let picture = newest.ok_or(ScreenshotError::NoImage)?;
    let image = image(&picture).map_err(ScreenshotError::Failed)?;
    encode("public.png", None, &[(image, None)]).map_err(ScreenshotError::Failed)
}

/// `png` as the base64 `data:` URI NSH's `set_clipboard_image` takes.
pub fn png_data_uri(png: &[u8]) -> String {
    let base64 = NSData::with_bytes(png)
        .base64EncodedStringWithOptions(NSDataBase64EncodingOptions::empty());
    format!("data:image/png;base64,{base64}")
}

/// How many seconds the Mac's time zone is east of UTC now, for [`crate::media::stamp`].
pub fn utc_offset() -> i64 {
    NSTimeZone::localTimeZone().secondsFromGMT() as i64
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::mirror::gop::Frame;

    /// A real 64×64 baseline stream (x264), as in `mirror_view`'s tests.
    pub const SPS: &[u8] = &[
        0x67, 0x42, 0xc0, 0x0a, 0xdc, 0x42, 0x6c, 0x04, 0x40, 0x00, 0x00, 0x03, 0x00, 0x40, 0x00,
        0x00, 0x03, 0x00, 0x83, 0xc4, 0x89, 0xe0,
    ];
    pub const PPS: &[u8] = &[0x68, 0xce, 0x0f, 0x2c, 0x80];
    pub const IDR: &[u8] = &[
        0x65, 0x88, 0x84, 0x04, 0xbc, 0x98, 0xa0, 0x00, 0x38, 0xa3, 0x27, 0x27, 0x27, 0x5d, 0x75,
        0xd7, 0x5d, 0x75, 0xd7, 0x5d, 0x75, 0xd7, 0x80,
    ];

    pub fn annexb(units: &[&[u8]]) -> Vec<u8> {
        let mut out = Vec::new();
        for unit in units {
            out.extend_from_slice(&[0, 0, 0, 1]);
            out.extend_from_slice(unit);
        }
        out
    }

    pub fn keyframe(pts: u64) -> Frame {
        Frame {
            data: annexb(&[IDR]).into(),
            keyframe: true,
            pts,
        }
    }

    #[test]
    fn a_keyframe_decodes_to_a_picture_of_the_size_asked() {
        let mut decoder = FrameDecoder::new(&annexb(&[SPS, PPS]), Some(32)).unwrap();
        assert_eq!(decoder.picture_size(), (32, 32));
        let picture = decoder.decode(&annexb(&[IDR]), 0).unwrap().unwrap();
        let image = image(&picture).unwrap();
        assert_eq!(
            (CGImage::width(Some(&image)), CGImage::height(Some(&image))),
            (32, 32)
        );
    }

    #[test]
    fn a_screenshot_is_a_png_of_the_newest_frame() {
        let snapshot = Snapshot {
            config: annexb(&[SPS, PPS]),
            frames: vec![keyframe(0), keyframe(33_000)],
        };
        let png = screenshot(&snapshot).unwrap();
        assert!(png.starts_with(b"\x89PNG\r\n\x1a\n"));
        assert!(png_data_uri(&png).starts_with("data:image/png;base64,iVBORw0KGgo"));
    }

    #[test]
    fn frames_that_do_not_decode_leave_no_image_and_never_panic() {
        let snapshot = Snapshot {
            config: annexb(&[SPS, PPS]),
            frames: vec![Frame {
                data: vec![0x65, 1, 2].into(),
                keyframe: true,
                pts: 0,
            }],
        };
        assert!(matches!(
            screenshot(&snapshot),
            Err(ScreenshotError::NoImage)
        ));
        let bad_config = Snapshot {
            config: annexb(&[PPS]),
            frames: vec![keyframe(0)],
        };
        assert!(matches!(
            screenshot(&bad_config),
            Err(ScreenshotError::Failed(_))
        ));
    }
}
