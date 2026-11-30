//! GIF recordings: VideoToolbox decodes every frame of the stream at most 480 px on its longest
//! edge, the [`GifTimeline`] keeps one every 100 ms, and ImageIO writes them as a GIF that loops
//! forever once the recording stops.

use std::path::PathBuf;

use objc2_core_foundation::{CFDictionary, CFNumber, CFRetained, CFString, CFType};
use objc2_core_graphics::CGImage;
use objc2_image_io::{
    kCGImagePropertyGIFDelayTime, kCGImagePropertyGIFDictionary, kCGImagePropertyGIFLoopCount,
    kCGImagePropertyGIFUnclampedDelayTime,
};

use super::frames::{FrameDecoder, Properties, encode, image};
use super::recorder::Writer;
use crate::media::{End, GIF_MAX_EDGE, GifTimeline, Sample, Segment, Step};
use crate::mirror::gop::Frame;

/// Records the stream as a GIF at `path`.
pub struct GifWriter {
    path: PathBuf,
    segment: Segment,
    decoder: Option<FrameDecoder>,
    timeline: GifTimeline,
    images: Vec<CFRetained<CGImage>>,
}

/// SAFETY: the writer is made, used and finished only on its recording's thread
/// ([`super::recorder::start`]); it moves there before any image exists.
unsafe impl Send for GifWriter {}

impl GifWriter {
    /// A recording to `path`, written when it finishes.
    pub fn new(path: PathBuf) -> Self {
        Self {
            path,
            segment: Segment::new(u64::MAX),
            decoder: None,
            timeline: GifTimeline::default(),
            images: Vec::new(),
        }
    }

    fn keep(&mut self, frame: &Frame) -> Result<Option<End>, String> {
        let decoder = self.decoder.as_mut().ok_or("no decoder")?;
        let Some(picture) = decoder
            .decode(&frame.data, frame.pts)
            .map_err(|error| error.to_string())?
        else {
            return Ok(None);
        };
        let (width, height) = decoder.picture_size();
        let raw_bytes = u64::from(width) * u64::from(height) * 4;
        let Sample::Take { last } = self.timeline.offer(frame.pts, raw_bytes) else {
            return Ok(None);
        };
        self.images
            .push(image(&picture).map_err(|error| error.to_string())?);
        Ok(last.then(|| self.segment.end(End::Limit)).flatten())
    }
}

/// `{ GIF: { key: value, … } }`, as ImageIO reads a GIF's properties.
fn gif_properties(entries: &[(&CFString, CFRetained<CFNumber>)]) -> Properties {
    let keys: Vec<&CFString> = entries.iter().map(|(key, _)| *key).collect();
    let values: Vec<&CFType> = entries.iter().map(|(_, value)| value.as_ref()).collect();
    let gif = CFDictionary::<CFString, CFType>::from_slices(&keys, &values);
    // SAFETY: a constant ImageIO defines.
    let key = unsafe { kCGImagePropertyGIFDictionary };
    CFDictionary::from_slices(&[key], &[gif.as_ref()])
}

impl Writer for GifWriter {
    fn configure(&mut self, config: &[u8]) -> Option<End> {
        if let Some(end) = self.segment.configure(config) {
            return Some(end);
        }
        if self.segment.started() || self.segment.config() != Some(config) {
            return None;
        }
        match FrameDecoder::new(config, Some(GIF_MAX_EDGE)) {
            Ok(decoder) => self.decoder = Some(decoder),
            Err(error) => log::warn!("gif: bad codec configuration: {error}"),
        }
        None
    }

    fn frame(&mut self, frame: &Frame) -> Option<End> {
        match self.segment.frame(frame.data.len(), frame.keyframe) {
            Step::Skip => None,
            Step::End(end) => Some(end),
            Step::Start | Step::Write => self.keep(frame).unwrap_or_else(|error| {
                log::warn!("gif: recording failed: {error}");
                self.segment.end(End::Failed)
            }),
        }
    }

    fn finish(self: Box<Self>) -> Result<Option<PathBuf>, String> {
        if self.images.is_empty() {
            return Ok(None);
        }
        // SAFETY: constants ImageIO defines.
        let (loop_count, delay, unclamped) = unsafe {
            (
                kCGImagePropertyGIFLoopCount,
                kCGImagePropertyGIFDelayTime,
                kCGImagePropertyGIFUnclampedDelayTime,
            )
        };
        let forever = gif_properties(&[(loop_count, CFNumber::new_i32(0))]);
        let frames: Vec<(CFRetained<CGImage>, Option<Properties>)> = self
            .images
            .iter()
            .zip(self.timeline.delays_ms())
            .map(|(image, delay_ms)| {
                let seconds = delay_ms as f64 / 1000.0;
                let timing = gif_properties(&[
                    (delay, CFNumber::new_f64(seconds)),
                    (unclamped, CFNumber::new_f64(seconds)),
                ]);
                (image.clone(), Some(timing))
            })
            .collect();
        let mut gif = encode("com.compuserve.gif", Some(&forever), &frames)
            .map_err(|error| error.to_string())?;
        mark_as_gif89a(&mut gif);
        std::fs::write(&self.path, gif).map_err(|error| error.to_string())?;
        Ok(Some(self.path.clone()))
    }
}

/// ImageIO writes a `GIF87a` header even with the loop and delay extensions, which only
/// GIF89a defines; strict viewers then show the first frame alone.
fn mark_as_gif89a(gif: &mut [u8]) {
    if gif.starts_with(b"GIF87a") {
        gif[3..6].copy_from_slice(b"89a");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::macos::frames::tests::{PPS, SPS, annexb, keyframe};
    use crate::macos::recorder::temp_path;

    #[test]
    fn a_frame_every_100_ms_is_written_as_a_looping_gif() {
        let path = temp_path("gif");
        let mut writer = Box::new(GifWriter::new(path.clone()));
        assert_eq!(writer.configure(&annexb(&[SPS, PPS])), None);
        for index in 0..10 {
            assert_eq!(writer.frame(&keyframe(index * 50_000)), None);
        }
        let written = writer.finish().unwrap().unwrap();
        let bytes = std::fs::read(&written).unwrap();
        std::fs::remove_file(&written).unwrap();
        assert!(bytes.starts_with(b"GIF89a"));
        let looping = bytes
            .windows(16)
            .any(|window| window.starts_with(b"NETSCAPE2.0") && window[11..] == [3, 1, 0, 0, 0]);
        assert!(looping, "loops forever");
        let delays_cs: Vec<u16> = bytes
            .windows(6)
            .filter(|window| window[..3] == [0x21, 0xf9, 0x04])
            .map(|window| u16::from_le_bytes([window[4], window[5]]))
            .collect();
        assert_eq!(
            delays_cs,
            [10, 10, 10, 10, 10],
            "one in two frames 50 ms apart"
        );
    }

    #[test]
    fn no_frames_leave_no_gif() {
        let path = temp_path("gif");
        let mut writer = Box::new(GifWriter::new(path.clone()));
        writer.configure(&annexb(&[SPS, PPS]));
        assert_eq!(writer.finish(), Ok(None));
        assert!(!path.exists());
    }
}
