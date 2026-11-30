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

use super::sample::{SampleError, Timing, VideoFormat, check, pts_time};
use crate::media::fit_within;
use crate::mirror::codec::CodecConfig;
use crate::mirror::sink::Snapshot;

/// Decodes one stream's frames into pictures, one call at a time.
pub struct FrameDecoder {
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
pub struct Picture(pub CFRetained<CVPixelBuffer>);

/// SAFETY: a pixel buffer the decoder is done with is only read.
unsafe impl Send for Picture {}

impl FrameDecoder {
    /// A decoder of the stream `config` describes, giving pictures that fit `max_edge`
    /// (VideoToolbox scales them down) or at the stream's own size.
    pub fn new(config: &CodecConfig, max_edge: Option<u32>) -> Result<Self, SampleError> {
        let format = VideoFormat::new(config)?;
        let stream = format.dimensions();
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
        // SAFETY: a valid video format description and attributes of CoreVideo's keys; no
        // callback record (frames are decoded with an output handler); `session` is written on
        // success.
        let status = unsafe {
            VTDecompressionSession::create(
                None,
                format.description(),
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
            scratch: Vec::new(),
        })
    }

    pub fn picture_size(&self) -> (u32, u32) {
        self.size
    }

    /// Decodes one frame (Annex-B) presented at `pts` (microseconds): its picture, or `None`
    /// when the decoder dropped it.
    pub fn decode(&mut self, data: &[u8], pts: u64) -> Result<Option<Picture>, SampleError> {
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

pub fn to_cg_image(picture: &Picture) -> Result<CFRetained<CGImage>, SampleError> {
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

/// A picture copied out of the decoder's buffer (BGRA, rows packed): holding it keeps none of
/// VideoToolbox's buffers, which a GIF of hundreds of frames would otherwise pin.
pub struct Bitmap {
    width: usize,
    height: usize,
    bytes: Vec<u8>,
}

impl Bitmap {
    pub fn copy(picture: &Picture) -> Result<Self, SampleError> {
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
            return Err(SampleError::CoreMedia {
                call: "CVPixelBufferGetBaseAddress",
                status: -1,
            });
        }
        Ok(Self {
            width,
            height,
            bytes,
        })
    }

    pub fn len(&self) -> usize {
        self.bytes.len()
    }

    pub fn is_empty(&self) -> bool {
        self.bytes.is_empty()
    }

    pub fn to_cg_image(&self) -> Result<CFRetained<CGImage>, SampleError> {
        let failed = |call| SampleError::CoreMedia { call, status: -1 };
        let data = CFData::from_bytes(&self.bytes);
        let provider =
            CGDataProvider::with_cf_data(Some(&data)).ok_or(failed("CGDataProviderCreate"))?;
        let space = CGColorSpace::new_device_rgb().ok_or(failed("CGColorSpaceCreate"))?;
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
        .ok_or(failed("CGImageCreate"))
    }
}

/// ImageIO properties of a file or of one of its images.
pub type Properties = CFRetained<CFDictionary<CFString, CFType>>;

/// Writes `count` images with ImageIO as one file of the type `uti` (`public.png`,
/// `com.compuserve.gif`): `properties` of the file, and of each image beside it. Each image is
/// made as it is added.
pub fn encode(
    uti: &'static str,
    properties: Option<&CFDictionary<CFString, CFType>>,
    count: usize,
    images: impl Iterator<Item = Result<(CFRetained<CGImage>, Option<Properties>), SampleError>>,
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
    let destination = unsafe { CGImageDestination::with_data(&data, &uti, count, None) }.ok_or(
        SampleError::CoreMedia {
            call: "CGImageDestinationCreateWithData",
            status: -1,
        },
    )?;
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
        return Err(failed);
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
    let image = to_cg_image(&picture).map_err(ScreenshotError::Failed)?;
    encode("public.png", None, 1, std::iter::once(Ok((image, None))))
        .map_err(ScreenshotError::Failed)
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
    use crate::mirror::codec::Codec;
    use crate::mirror::codec::fixtures::{hevc_config, hevc_frames};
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

    // ffmpeg's `testsrc` at 32×32 through x264 baseline: a keyframe and two P-frames, so delta
    // frames really decode from it.
    pub const MOVING_SPS: &[u8] = &[
        0x67, 0x42, 0xc0, 0x0a, 0xd9, 0x09, 0x6c, 0x04, 0x40, 0x00, 0x00, 0x03, 0x00, 0x40, 0x00,
        0x00, 0x05, 0x03, 0xc4, 0x89, 0x92,
    ];
    pub const MOVING_PPS: &[u8] = &[0x68, 0xcb, 0x83, 0xcb, 0x20];
    pub const MOVING_IDR: &[u8] = &[
        0x65, 0x88, 0x84, 0x19, 0xfb, 0x14, 0x42, 0xc0, 0x1f, 0x8d, 0x8a, 0x00, 0x02, 0x02, 0x30,
        0x00, 0xcd, 0xb6, 0xf9, 0x4d, 0x80, 0x01, 0x00, 0x02, 0x9b, 0x22, 0x4c, 0x6f, 0x73, 0x27,
        0xbf, 0xff, 0x8b, 0x00, 0x7e, 0xdb, 0x94, 0x11, 0x5e, 0x0f, 0x02, 0x31, 0x4d, 0x96, 0xe8,
        0xbc, 0x08, 0x59, 0xb8, 0xdc, 0xec, 0xcd, 0x5c, 0x7f, 0xb0, 0x38, 0x70, 0x30, 0x00, 0x80,
        0x38, 0x10, 0x10, 0x00, 0x16, 0x30, 0x0b, 0x00, 0x46, 0xc2, 0x75, 0xeb, 0x42, 0x61, 0xcb,
        0x2f, 0x1c, 0xd6, 0x88, 0xb8, 0x6c, 0x17, 0x0d, 0x80, 0x00, 0xf9, 0x8d, 0x1a, 0x46, 0x70,
        0x7b, 0x11, 0x1f, 0xcd, 0x8a, 0x6c, 0x3e, 0xfc, 0x2f, 0xb5, 0xcf, 0x08, 0x02, 0x02, 0x30,
        0x20, 0x08, 0x08, 0xc7, 0xf4, 0x3f, 0xa4, 0xa3, 0xa3, 0xc0, 0x10, 0xa7, 0x85, 0x4b, 0x46,
        0x4e, 0x01, 0xb8, 0xfc, 0x31, 0x5c, 0x4c, 0x98, 0x12, 0xed, 0x00, 0x00, 0x07, 0xa0, 0xae,
        0xbb, 0x75, 0x60, 0x37, 0xe0, 0x02, 0xcc, 0xb2, 0xf3, 0x29, 0x80, 0xbe, 0xed, 0xbb, 0x3b,
        0x22, 0x85, 0x56, 0x4b, 0x6b, 0x1f, 0xff, 0xd5, 0xdd, 0x40, 0xc0, 0x00, 0x58, 0x01, 0xc0,
        0x00, 0x40, 0xb4, 0x20, 0x00, 0x24, 0x70, 0x0a, 0x45, 0x7a, 0x16, 0x94, 0x62, 0x16, 0x7d,
        0x46, 0xbe, 0x22, 0x5b, 0xd7, 0x17, 0x0d, 0x82, 0xe1, 0xb1, 0x70, 0xd0, 0x78, 0xb8, 0x5e,
        0x41, 0x13, 0x6d, 0x84, 0xf2, 0x7c, 0x80, 0x59, 0x17, 0x27, 0xf8, 0xb0, 0x10, 0x11, 0x81,
        0x00, 0x40, 0x46, 0x21, 0x0f, 0xf5, 0x10, 0xd8, 0xfe, 0x00, 0x2e, 0x40, 0x77, 0x9c, 0x65,
        0x72, 0xbd, 0xa7, 0xab, 0xde, 0x4c, 0x01, 0xa8, 0x13, 0x80, 0x53, 0x00, 0x74, 0xec, 0x10,
        0x92, 0x12, 0xfc, 0x03, 0x1d, 0x99, 0x5d, 0x84, 0xec, 0xdf, 0xf0, 0x7a, 0xe2, 0x7e, 0x35,
        0x85, 0x32, 0xa7, 0xd0, 0x79, 0x20, 0x20, 0xf2, 0xc1, 0x08, 0x00, 0x08, 0x08, 0x20, 0x00,
        0x50, 0x80, 0x00, 0x40, 0x57, 0x80, 0x03, 0x56, 0x6d, 0x00, 0x88, 0x1a, 0x20, 0x30, 0xdd,
        0x02, 0x58, 0x9a, 0x70, 0x80, 0xab, 0x4f, 0xdc, 0x00, 0x97, 0xb0, 0xe0, 0xd2, 0x51, 0xfe,
        0xbf, 0x01, 0x2a, 0x68, 0x99, 0x14, 0x40, 0x0c, 0x29, 0xff, 0x7f, 0x88, 0x02, 0x0c, 0x42,
        0xc2, 0x1c, 0x70, 0x01, 0x58, 0x5f, 0x1d, 0xcc, 0x22, 0xdf, 0x27, 0xab, 0xc0, 0xc0, 0x08,
        0xa8, 0x03, 0xe0, 0x1d, 0x01, 0xab, 0x4e, 0x26, 0x60, 0xe0, 0x23, 0x18, 0x6b, 0x06, 0x59,
        0x3d, 0xe5, 0x45, 0x20, 0x18, 0xe1, 0x3c, 0x94, 0xc2, 0x75, 0x33, 0x9d, 0x0f, 0x11, 0x9c,
        0x34, 0xb0, 0x40, 0x00, 0x80, 0x0a, 0xe0, 0x60, 0x49, 0x26, 0xdd, 0xc1, 0x8c, 0xcd, 0xb7,
        0x01, 0x80, 0x6b, 0xef, 0xc6, 0x31, 0x65, 0x88, 0x1b, 0xa6, 0x03, 0xba, 0x4b, 0x4e, 0x40,
        0x3c, 0xa0, 0x1f, 0x54, 0x3a, 0x9b, 0xa8, 0x91, 0x4d, 0x18, 0x65, 0xa0,
    ];
    pub const MOVING_P1: &[u8] = &[
        0x41, 0x9a, 0x38, 0x3b, 0xbe, 0x08, 0xe2, 0xe2, 0xde, 0x51, 0x2a, 0xf0, 0x51, 0x15, 0xb6,
        0xf1, 0xca, 0x5f, 0x30, 0x99, 0x40,
    ];
    pub const MOVING_P2: &[u8] = &[
        0x41, 0x9a, 0x54, 0x04, 0xbb, 0xf0, 0xc4, 0x5c, 0x8c, 0x86, 0x32, 0xdb, 0xae, 0x01, 0xc0,
        0x17, 0x0d, 0xbe, 0x6f, 0xc4, 0x3a, 0x3f, 0xdf, 0x0d, 0xc5, 0x67, 0x64, 0xf7, 0x8b, 0x18,
        0x0d, 0xc6, 0x39, 0xdf, 0xf0,
    ];

    pub fn annexb(units: &[&[u8]]) -> Vec<u8> {
        let mut out = Vec::new();
        for unit in units {
            out.extend_from_slice(&[0, 0, 0, 1]);
            out.extend_from_slice(unit);
        }
        out
    }

    pub fn h264(units: &[&[u8]]) -> CodecConfig {
        CodecConfig {
            codec: Codec::H264,
            data: annexb(units),
        }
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
        let mut decoder = FrameDecoder::new(&h264(&[SPS, PPS]), Some(32)).unwrap();
        assert_eq!(decoder.picture_size(), (32, 32));
        let picture = decoder.decode(&annexb(&[IDR]), 0).unwrap().unwrap();
        let image = to_cg_image(&picture).unwrap();
        assert_eq!(
            (CGImage::width(Some(&image)), CGImage::height(Some(&image))),
            (32, 32)
        );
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
            assert_eq!(
                (CGImage::width(Some(&image)), CGImage::height(Some(&image))),
                (64, 64)
            );
        }
    }

    #[test]
    fn an_h265_screenshot_is_a_png() {
        let frames = hevc_frames()
            .into_iter()
            .enumerate()
            .map(|(index, data)| Frame {
                data: data.into(),
                keyframe: index == 0,
                pts: index as u64 * 33_333,
            })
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
        assert_eq!(bitmap.len(), 32 * 32 * 4);
        let image = bitmap.to_cg_image().unwrap();
        assert_eq!(
            (CGImage::width(Some(&image)), CGImage::height(Some(&image))),
            (32, 32)
        );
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
            config: h264(&[PPS]),
            frames: vec![keyframe(0)],
        };
        assert!(matches!(
            screenshot(&bad_config),
            Err(ScreenshotError::Failed(_))
        ));
    }
}
