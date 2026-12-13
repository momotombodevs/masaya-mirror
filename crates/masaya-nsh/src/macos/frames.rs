//! Pictures of the stream: VideoToolbox decodes its frames into BGRA pixel buffers (scaled when
//! asked), and ImageIO writes them as PNG. The display layer decodes inside AVFoundation and
//! hands nothing back, so screenshots and GIFs decode the stream themselves.

use std::ptr::{self, NonNull};
use std::sync::{Arc, Mutex};

use block2::RcBlock;
use objc2_core_foundation::{
    CFData, CFDictionary, CFMutableData, CFNumber, CFRetained, CFString, CFType,
};
use objc2_core_graphics::{
    CGBitmapInfo, CGColorRenderingIntent, CGColorSpace, CGDataProvider, CGImage, CGImageAlphaInfo,
    CGImageByteOrderInfo,
};
use objc2_core_media::CMTime;
use objc2_core_video::{
    CVImageBuffer, CVPixelBuffer, CVPixelBufferGetBaseAddress, CVPixelBufferGetBytesPerRow,
    CVPixelBufferGetHeight, CVPixelBufferGetWidth, CVPixelBufferLockBaseAddress,
    CVPixelBufferLockFlags, CVPixelBufferUnlockBaseAddress, kCVPixelBufferHeightKey,
    kCVPixelBufferPixelFormatTypeKey, kCVPixelBufferWidthKey, kCVPixelFormatType_32BGRA,
};
use objc2_foundation::{NSData, NSDataBase64EncodingOptions, NSTimeZone};
use objc2_image_io::CGImageDestination;
use objc2_video_toolbox::{
    VTCreateCGImageFromCVPixelBuffer, VTDecodeFrameFlags, VTDecodeInfoFlags, VTDecompressionSession,
};

use super::coremedia::{self, CmError, check};
use super::sample::{SampleError, Timing, VideoFormat, pts_time};
use crate::lock::LockExt;
use crate::media::fit_within;
use crate::mirror::codec::CodecConfig;
use crate::mirror::sink::Snapshot;

/// Decodes one stream's frames into pictures, one call at a time.
pub(crate) struct FrameDecoder {
    session: CFRetained<VTDecompressionSession>,
    format: VideoFormat,
    size: (u32, u32),
    /// One length-prefixed frame buffer, reused for every frame.
    scratch: Vec<u8>,
}

/// SAFETY: a decompression session may be used from any thread; `&mut self` keeps its calls
/// from running at the same time.
unsafe impl Send for FrameDecoder {}

/// A decoded picture, kept by the decoder's output.
pub(crate) struct Picture(pub CFRetained<CVPixelBuffer>);

/// SAFETY: a pixel buffer the decoder is done with is only read.
unsafe impl Send for Picture {}

impl FrameDecoder {
    /// A decoder of the stream `config` describes, giving pictures that fit `max_edge`
    /// (VideoToolbox scales them down) or at the stream's own size.
    pub(crate) fn new(config: &CodecConfig, max_edge: Option<u32>) -> Result<Self, SampleError> {
        let format = VideoFormat::new(config)?;
        let stream = format.size();
        let stream = (stream.width, stream.height);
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
        let session = coremedia::create("VTDecompressionSessionCreate", |out| {
            // SAFETY: a valid video format description and attributes of CoreVideo's keys; no
            // callback record (frames are decoded with an output handler).
            unsafe {
                VTDecompressionSession::create(
                    None,
                    format.description(),
                    None,
                    Some(attributes.as_ref()),
                    ptr::null(),
                    out,
                )
            }
        })?;
        Ok(Self {
            session,
            format,
            size,
            scratch: Vec::new(),
        })
    }

    pub(crate) fn picture_size(&self) -> (u32, u32) {
        self.size
    }

    /// Decodes one frame (Annex-B) presented at `pts` (microseconds): its picture, or `None`
    /// when the decoder dropped it.
    pub(crate) fn decode(&mut self, data: &[u8], pts: u64) -> Result<Option<Picture>, SampleError> {
        let sample =
            self.format
                .sample(data, &mut self.scratch, Timing::Presented(pts_time(pts)))?;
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
                        *decoded.lock_ok() = Some(picture);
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
        let picture = out.lock_ok().take();
        Ok(picture)
    }
}

impl Drop for FrameDecoder {
    fn drop(&mut self) {
        // SAFETY: the session is ours and is not used after this.
        unsafe { self.session.invalidate() };
    }
}

pub(crate) fn to_cg_image(picture: &Picture) -> Result<CFRetained<CGImage>, CmError> {
    coremedia::create("VTCreateCGImageFromCVPixelBuffer", |out| {
        // SAFETY: a valid pixel buffer.
        unsafe { VTCreateCGImageFromCVPixelBuffer(&picture.0, None, out) }
    })
}

/// A picture copied out of the decoder's buffer (BGRA, rows packed): holding it keeps none of
/// VideoToolbox's buffers, which a GIF of hundreds of frames would otherwise pin.
pub(crate) struct Bitmap {
    width: usize,
    height: usize,
    bytes: Vec<u8>,
}

impl Bitmap {
    pub(crate) fn copy(picture: &Picture) -> Result<Self, CmError> {
        let buffer = &picture.0;
        // SAFETY: a valid pixel buffer, unlocked below with the same flags.
        let status =
            unsafe { CVPixelBufferLockBaseAddress(buffer, CVPixelBufferLockFlags::ReadOnly) };
        check("CVPixelBufferLockBaseAddress", status)?;
        let (width, height) = (
            CVPixelBufferGetWidth(buffer),
            CVPixelBufferGetHeight(buffer),
        );
        let stride = CVPixelBufferGetBytesPerRow(buffer);
        let base = CVPixelBufferGetBaseAddress(buffer).cast::<u8>();
        let row = width * 4;
        let mut bytes = Vec::with_capacity(row * height);
        if !base.is_null() && stride >= row {
            for line in 0..height {
                // SAFETY: the buffer is locked, BGRA (4 bytes a pixel, as the decoder was asked),
                // `height` rows of `stride` bytes from `base`, each holding `row` bytes.
                bytes.extend_from_slice(unsafe {
                    std::slice::from_raw_parts(base.add(line * stride), row)
                });
            }
        }
        // SAFETY: locked above with these flags.
        unsafe { CVPixelBufferUnlockBaseAddress(buffer, CVPixelBufferLockFlags::ReadOnly) };
        if bytes.len() != row * height {
            return Err(CmError::Failed("CVPixelBufferGetBaseAddress"));
        }
        Ok(Self {
            width,
            height,
            bytes,
        })
    }

    pub(crate) fn to_cg_image(&self) -> Result<CFRetained<CGImage>, CmError> {
        let data = CFData::from_bytes(&self.bytes);
        let provider = CGDataProvider::with_cf_data(Some(&data))
            .ok_or(CmError::Failed("CGDataProviderCreate"))?;
        let space = CGColorSpace::new_device_rgb().ok_or(CmError::Failed("CGColorSpaceCreate"))?;
        let info =
            CGBitmapInfo(CGImageAlphaInfo::NoneSkipFirst.0 | CGImageByteOrderInfo::Order32Little.0);
        // SAFETY: `bytes` holds `height` packed rows of `width` BGRA pixels, which this layout
        // (32-bit little-endian, alpha first and ignored) describes.
        unsafe {
            CGImage::new(
                self.width,
                self.height,
                8,
                32,
                self.width * 4,
                Some(&space),
                info,
                Some(&provider),
                ptr::null(),
                false,
                CGColorRenderingIntent::RenderingIntentDefault,
            )
        }
        .ok_or(CmError::Failed("CGImageCreate"))
    }
}

/// ImageIO properties of a file or of one of its images.
pub(crate) type Properties = CFRetained<CFDictionary<CFString, CFType>>;

/// Writes `count` images with ImageIO as one file of the type `uti` (`public.png`,
/// `com.compuserve.gif`): `properties` of the file, and of each image beside it. Each image is
/// made as it is added.
pub(crate) fn encode(
    uti: &'static str,
    properties: Option<&CFDictionary<CFString, CFType>>,
    count: usize,
    images: impl Iterator<Item = Result<(CFRetained<CGImage>, Option<Properties>), CmError>>,
) -> Result<Vec<u8>, CmError> {
    let data = CFMutableData::new(None, 0).ok_or(CmError::Failed("CFDataCreateMutable"))?;
    let uti = CFString::from_static_str(uti);
    // SAFETY: a mutable data to write into and a known image type.
    let destination = unsafe { CGImageDestination::with_data(&data, &uti, count, None) }
        .ok_or(CmError::Failed("CGImageDestinationCreateWithData"))?;
    if let Some(properties) = properties {
        // SAFETY: a dictionary of ImageIO's property keys.
        unsafe { destination.set_properties(Some(properties.as_ref())) };
    }
    for image in images {
        let (image, properties) = image?;
        // SAFETY: a valid image and a dictionary of ImageIO's property keys.
        unsafe {
            destination.add_image(
                &image,
                properties.as_deref().map(|properties| properties.as_ref()),
            );
        }
    }
    // SAFETY: every image was added.
    if !unsafe { destination.finalize() } {
        return Err(CmError::Failed("CGImageDestinationFinalize"));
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
    let failed = |error: CmError| ScreenshotError::Failed(error.into());
    let image = to_cg_image(&picture).map_err(failed)?;
    encode("public.png", None, 1, std::iter::once(Ok((image, None)))).map_err(failed)
}

/// `png` as the base64 `data:` URI NSH's `set_clipboard_image` takes.
pub(crate) fn png_data_uri(png: &[u8]) -> String {
    let base64 = NSData::with_bytes(png)
        .base64EncodedStringWithOptions(NSDataBase64EncodingOptions::empty());
    format!("data:image/png;base64,{base64}")
}

/// How many seconds the Mac's time zone is east of UTC now, for [`crate::media::stamp`].
pub(crate) fn utc_offset() -> i64 {
    NSTimeZone::localTimeZone().secondsFromGMT() as i64
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mirror::codec::Codec;
    use crate::test_support::{
        IDR, MOVING_IDR, MOVING_P1, MOVING_P2, MOVING_PPS, MOVING_SPS, PPS, SPS, annexb, frame,
        h264, hevc_config, hevc_frames, keyframe,
    };

    fn image_size(image: &CGImage) -> (usize, usize) {
        (CGImage::width(Some(image)), CGImage::height(Some(image)))
    }

    #[test]
    fn a_keyframe_decodes_to_a_picture_of_the_size_asked() {
        let mut decoder = FrameDecoder::new(&h264(&[SPS, PPS]), Some(32)).unwrap();
        assert_eq!(decoder.picture_size(), (32, 32));
        let picture = decoder.decode(&annexb(&[IDR]), 0).unwrap().unwrap();
        assert_eq!(image_size(&to_cg_image(&picture).unwrap()), (32, 32));
    }

    #[test]
    fn delta_frames_decode_from_their_keyframe() {
        let mut decoder = FrameDecoder::new(&h264(&[MOVING_SPS, MOVING_PPS]), None).unwrap();
        for unit in [MOVING_IDR, MOVING_P1, MOVING_P2] {
            assert!(decoder.decode(&annexb(&[unit]), 0).unwrap().is_some());
        }
    }

    #[test]
    fn an_h265_stream_decodes_from_its_keyframe_through_its_deltas() {
        let mut decoder = FrameDecoder::new(&hevc_config(), None).unwrap();
        assert_eq!(decoder.picture_size(), (64, 64));
        for (index, frame) in hevc_frames().iter().enumerate() {
            let picture = decoder.decode(frame, index as u64 * 33_333).unwrap();
            let image = to_cg_image(&picture.unwrap()).unwrap();
            assert_eq!(image_size(&image), (64, 64));
        }
    }

    #[test]
    fn an_h265_screenshot_is_a_png() {
        let frames = hevc_frames()
            .into_iter()
            .enumerate()
            .map(|(index, data)| frame(data, index == 0, index as u64 * 33_333))
            .collect();
        let snapshot = Snapshot {
            config: hevc_config(),
            frames,
        };
        assert!(
            screenshot(&snapshot)
                .unwrap()
                .starts_with(b"\x89PNG\r\n\x1a\n")
        );
    }

    #[test]
    fn h264_parameter_sets_tagged_as_h265_do_not_make_a_decoder() {
        let mislabeled = CodecConfig {
            codec: Codec::H265,
            data: annexb(&[SPS, PPS]),
        };
        assert!(FrameDecoder::new(&mislabeled, None).is_err());
    }

    #[test]
    fn a_bitmap_holds_the_picture_after_its_buffer_is_gone() {
        let mut decoder = FrameDecoder::new(&h264(&[SPS, PPS]), Some(32)).unwrap();
        let picture = decoder.decode(&annexb(&[IDR]), 0).unwrap().unwrap();
        let bitmap = Bitmap::copy(&picture).unwrap();
        drop((picture, decoder));
        assert_eq!(bitmap.bytes.len(), 32 * 32 * 4);
        assert_eq!(image_size(&bitmap.to_cg_image().unwrap()), (32, 32));
    }

    #[test]
    fn a_screenshot_is_a_png_of_the_newest_frame() {
        let snapshot = Snapshot {
            config: h264(&[SPS, PPS]),
            frames: vec![keyframe(0), keyframe(33_000)],
        };
        let png = screenshot(&snapshot).unwrap();
        assert!(png.starts_with(b"\x89PNG\r\n\x1a\n"));
        assert!(png_data_uri(&png).starts_with("data:image/png;base64,iVBORw0KGgo"));
    }

    #[test]
    fn frames_that_do_not_decode_leave_no_image_and_never_panic() {
        let snapshot = Snapshot {
            config: h264(&[SPS, PPS]),
            frames: vec![frame(vec![0x65, 1, 2], true, 0)],
        };
        assert!(matches!(
            screenshot(&snapshot),
            Err(ScreenshotError::NoImage)
        ));
        let bad_config = Snapshot {
            config: h264(&[PPS]),
            frames: vec![keyframe(0)],
        };
        assert!(matches!(
            screenshot(&bad_config),
            Err(ScreenshotError::Failed(_))
        ));
    }
}
