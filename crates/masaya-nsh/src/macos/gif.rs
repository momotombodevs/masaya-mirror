//! GIF recordings: VideoToolbox decodes every frame of the stream at most 480 px on its longest
//! edge, the [`GifTimeline`] keeps one every 100 ms from the press on, each copied into a
//! [`Bitmap`], and ImageIO writes them as a GIF that loops forever once the recording stops.

use std::path::PathBuf;
use std::time::Instant;

use objc2_core_foundation::{CFDictionary, CFNumber, CFRetained, CFString, CFType};
use objc2_image_io::{
    kCGImagePropertyGIFDelayTime, kCGImagePropertyGIFDictionary, kCGImagePropertyGIFLoopCount,
    kCGImagePropertyGIFUnclampedDelayTime,
};

use super::frames::{Bitmap, FrameDecoder, Properties, encode};
use super::recorder::{Recorded, Writer};
use crate::media::{End, GIF_MAX_EDGE, GifTimeline, Sample, Segment, Step};
use crate::mirror::codec::CodecConfig;
use crate::mirror::gop::Frame;

/// Records the stream as a GIF at `path`.
pub struct GifWriter {
    path: PathBuf,
    segment: Segment,
    decoder: Option<FrameDecoder>,
    timeline: GifTimeline,
    frames: Vec<Bitmap>,
    failed: Option<String>,
    undecoded: u64,
}

impl GifWriter {
    /// A recording to `path`, written when it finishes.
    pub fn new(path: PathBuf) -> Self {
        Self {
            path,
            segment: Segment::new(u64::MAX),
            decoder: None,
            timeline: GifTimeline::default(),
            frames: Vec::new(),
            failed: None,
            undecoded: 0,
        }
    }

    fn keep(&mut self, frame: &Frame) -> Result<Option<End>, String> {
        let decoder = self.decoder.as_mut().ok_or("no decoder")?;
        let picture = match decoder.decode(&frame.data, frame.pts) {
            Ok(Some(picture)) => picture,
            Ok(None) => return Ok(None),
            Err(error) => {
                self.undecoded += 1;
                if self.undecoded.is_power_of_two() {
                    log::warn!(
                        "gif: a frame did not decode: {error} ({} so far)",
                        self.undecoded
                    );
                }
                return Ok(None);
            }
        };
        let (width, height) = decoder.picture_size();
        let raw_bytes = u64::from(width) * u64::from(height) * 4;
        let Sample::Take { last } = self.timeline.offer(frame.pts, raw_bytes) else {
            return Ok(None);
        };
        self.frames
            .push(Bitmap::copy(&picture).map_err(|error| error.to_string())?);
        Ok(last
            .then(|| self.segment.end(End::Limit, Instant::now()))
            .flatten())
    }

    fn encode(&self, now: Instant) -> Result<Vec<u8>, String> {
        // SAFETY: constants ImageIO defines.
        let (loop_count, delay, unclamped) = unsafe {
            (
                kCGImagePropertyGIFLoopCount,
                kCGImagePropertyGIFDelayTime,
                kCGImagePropertyGIFUnclampedDelayTime,
            )
        };
        let forever = gif_properties(&[(loop_count, CFNumber::new_i32(0))]);
        let delays = self.timeline.delays(self.segment.end_pts(now));
        let images = self.frames.iter().zip(delays).map(|(frame, shown)| {
            let seconds = shown.as_secs_f64();
            let timing = gif_properties(&[
                (delay, CFNumber::new_f64(seconds)),
                (unclamped, CFNumber::new_f64(seconds)),
            ]);
            Ok((frame.to_cg_image()?, Some(timing)))
        });
        let mut gif = encode(
            "com.compuserve.gif",
            Some(&forever),
            self.frames.len(),
            images,
        )
        .map_err(|error| error.to_string())?;
        mark_as_gif89a(&mut gif);
        Ok(gif)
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
    fn pressed(&mut self, pts: Option<u64>, at: Instant) {
        self.segment.pressed(pts, at);
        self.timeline = GifTimeline::from(pts);
    }

    fn configure(&mut self, config: &CodecConfig) -> Option<End> {
        if let Some(end) = self.segment.configure(&config.data, Instant::now()) {
            return Some(end);
        }
        if self.segment.started() || self.segment.config() != Some(&config.data[..]) {
            return None;
        }
        match FrameDecoder::new(config, Some(GIF_MAX_EDGE)) {
            Ok(decoder) => self.decoder = Some(decoder),
            Err(error) => log::warn!("gif: bad codec configuration: {error}"),
        }
        None
    }

    fn frame(&mut self, frame: &Frame) -> Option<End> {
        let len = frame.data.len();
        match self
            .segment
            .frame(len, frame.keyframe, frame.pts, Instant::now())
        {
            Step::Skip => None,
            Step::End(end) => Some(end),
            Step::Start | Step::Write => self.keep(frame).unwrap_or_else(|error| {
                log::warn!("gif: recording failed: {error}");
                self.failed = Some(error);
                self.segment.end(End::Failed, Instant::now())
            }),
        }
    }

    fn finish(self: Box<Self>, now: Instant) -> Result<Recorded, String> {
        if let Some(error) = self.failed {
            return Err(error);
        }
        if self.frames.is_empty() {
            return Ok(Recorded::Empty);
        }
        let gif = self.encode(now)?;
        std::fs::write(&self.path, gif).map_err(|error| error.to_string())?;
        Ok(Recorded::Saved(self.path))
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
    use std::time::Duration;

    use super::*;
    use crate::macos::frames::tests::{PPS, SPS, h264, keyframe};
    use crate::macos::recorder::temp_path;
    use crate::media::GIF_MAX_FRAMES;

    fn delays_cs(gif: &[u8]) -> Vec<u16> {
        gif.windows(6)
            .filter(|window| window[..3] == [0x21, 0xf9, 0x04])
            .map(|window| u16::from_le_bytes([window[4], window[5]]))
            .collect()
    }

    fn written(writer: Box<GifWriter>, now: Instant) -> Vec<u8> {
        let Ok(Recorded::Saved(path)) = writer.finish(now) else {
            panic!("no gif");
        };
        let bytes = std::fs::read(&path).unwrap();
        std::fs::remove_file(&path).unwrap();
        bytes
    }

    #[test]
    fn a_frame_every_100_ms_is_written_as_a_looping_gif() {
        let mut writer = Box::new(GifWriter::new(temp_path("gif")));
        writer.pressed(None, Instant::now());
        assert_eq!(writer.configure(&h264(&[SPS, PPS])), None);
        for index in 0..10 {
            assert_eq!(writer.frame(&keyframe(index * 50_000)), None);
        }
        let bytes = written(writer, Instant::now());
        assert!(bytes.starts_with(b"GIF89a"));
        let looping = bytes
            .windows(16)
            .any(|window| window.starts_with(b"NETSCAPE2.0") && window[11..] == [3, 1, 0, 0, 0]);
        assert!(looping, "loops forever");
        let one_in_two_frames_50_ms_apart = [10, 10, 10, 10, 10];
        assert_eq!(delays_cs(&bytes), one_in_two_frames_50_ms_apart);
    }

    #[test]
    fn the_gif_starts_at_the_press_and_holds_a_still_screen_until_the_stop() {
        let pressed_at = Instant::now();
        let mut writer = Box::new(GifWriter::new(temp_path("gif")));
        writer.pressed(Some(300_000), pressed_at);
        writer.configure(&h264(&[SPS, PPS]));
        for backlog in [0, 100_000, 200_000, 300_000] {
            writer.frame(&keyframe(backlog));
        }
        let stopped_at = pressed_at + Duration::from_secs(2);
        let shown_at_the_press_until_the_stop = [200];
        assert_eq!(
            delays_cs(&written(writer, stopped_at)),
            shown_at_the_press_until_the_stop
        );
    }

    #[test]
    fn the_gif_stops_by_itself_at_300_frames() {
        let mut writer = Box::new(GifWriter::new(temp_path("gif")));
        writer.pressed(None, Instant::now());
        writer.configure(&h264(&[SPS, PPS]));
        let mut ended = None;
        for index in 0..GIF_MAX_FRAMES as u64 + 10 {
            if let Some(end) = writer.frame(&keyframe(index * 100_000)) {
                ended = Some((index, end));
            }
        }
        assert_eq!(ended, Some((GIF_MAX_FRAMES as u64 - 1, End::Limit)));
        assert_eq!(
            delays_cs(&written(writer, Instant::now())).len(),
            GIF_MAX_FRAMES
        );
    }

    #[test]
    fn a_frame_that_does_not_decode_is_skipped() {
        let mut writer = Box::new(GifWriter::new(temp_path("gif")));
        writer.configure(&h264(&[SPS, PPS]));
        writer.frame(&keyframe(0));
        let broken = Frame {
            data: vec![0, 0, 0, 1, 0x41, 0xff].into(),
            keyframe: false,
            pts: 100_000,
        };
        assert_eq!(writer.frame(&broken), None);
        assert_eq!(writer.frame(&keyframe(200_000)), None);
        assert_eq!(delays_cs(&written(writer, Instant::now())).len(), 2);
    }

    #[test]
    fn no_frames_leave_no_gif() {
        let path = temp_path("gif");
        let mut writer = Box::new(GifWriter::new(path.clone()));
        writer.configure(&h264(&[SPS, PPS]));
        assert_eq!(writer.finish(Instant::now()), Ok(Recorded::Empty));
        assert!(!path.exists());
    }
}
