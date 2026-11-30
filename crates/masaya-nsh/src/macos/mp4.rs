//! MP4 recordings without re-encoding: AVAssetWriter takes the phone's H.264 as it comes
//! (`outputSettings` nil, passthrough), stamped with the phone's presentation times. No audio.

use std::path::{Path, PathBuf};
use std::time::Duration;

use block2::RcBlock;
use objc2::rc::Retained;
use objc2_av_foundation::{
    AVAssetWriter, AVAssetWriterInput, AVAssetWriterStatus, AVFileTypeMPEG4, AVMediaTypeVideo,
};
use objc2_core_foundation::CFRetained;
use objc2_core_media::CMFormatDescription;
use objc2_foundation::{NSString, NSURL};

use super::recorder::Writer;
use super::sample::{format_description, pts_time, sample_buffer};
use crate::media::{End, MAX_VIDEO_BYTES, Segment, Step};
use crate::mirror::gop::Frame;
use crate::mirror::h264;

/// How long closing the file may take.
const FINISH_TIMEOUT: Duration = Duration::from_secs(15);

/// The writer and its one video input, from the first keyframe on.
struct Writing {
    writer: Retained<AVAssetWriter>,
    input: Retained<AVAssetWriterInput>,
}

/// Records the stream to an MP4 file at `path`.
pub struct Mp4Writer {
    path: PathBuf,
    segment: Segment,
    format: Option<CFRetained<CMFormatDescription>>,
    writing: Option<Writing>,
    /// The writer was not ready for a frame: deltas wait for the next keyframe.
    waiting_for_keyframe: bool,
    avcc: Vec<u8>,
}

/// SAFETY: the writer is made, used and finished only on its recording's thread
/// ([`super::recorder::start`]); it moves there before any AVFoundation object exists.
unsafe impl Send for Mp4Writer {}

impl Mp4Writer {
    /// A recording to `path`, a file that does not exist yet.
    pub fn new(path: PathBuf) -> Self {
        Self {
            path,
            segment: Segment::new(MAX_VIDEO_BYTES),
            format: None,
            writing: None,
            waiting_for_keyframe: false,
            avcc: Vec::new(),
        }
    }

    fn start(&mut self, frame: &Frame) -> Result<(), String> {
        let format = self.format.as_ref().ok_or("no format description")?;
        let url = NSURL::fileURLWithPath(&NSString::from_str(&self.path.to_string_lossy()));
        // SAFETY: AVFoundation's constants; a file URL to a file that does not exist.
        let (file_type, media_type) = unsafe { (AVFileTypeMPEG4, AVMediaTypeVideo) };
        let (file_type, media_type) = file_type.zip(media_type).ok_or("no AVFoundation types")?;
        // SAFETY: as above.
        let writer = unsafe { AVAssetWriter::assetWriterWithURL_fileType_error(&url, file_type) }
            .map_err(|error| error.localizedDescription().to_string())?;
        // SAFETY: no output settings (passthrough) and the stream's format description as the
        // hint, which an MP4 passthrough needs.
        let input = unsafe {
            AVAssetWriterInput::assetWriterInputWithMediaType_outputSettings_sourceFormatHint(
                media_type,
                None,
                Some(format),
            )
        };
        // SAFETY: plain configuration before writing starts.
        unsafe {
            input.setExpectsMediaDataInRealTime(true);
            if !writer.canAddInput(&input) {
                return Err("the writer takes no H.264 input".to_owned());
            }
            writer.addInput(&input);
            if !writer.startWriting() {
                return Err(writer_error(&writer));
            }
            writer.startSessionAtSourceTime(pts_time(frame.pts));
        }
        self.writing = Some(Writing { writer, input });
        Ok(())
    }

    fn append(&mut self, frame: &Frame) -> Result<(), String> {
        let (Some(writing), Some(format)) = (&self.writing, &self.format) else {
            return Err("not writing".to_owned());
        };
        if self.waiting_for_keyframe && !frame.keyframe {
            return Ok(());
        }
        // SAFETY: a writing input.
        if !unsafe { writing.input.isReadyForMoreMediaData() } {
            self.waiting_for_keyframe = true;
            return Ok(());
        }
        h264::to_avcc(&frame.data, &mut self.avcc).map_err(|error| error.to_string())?;
        let sample = sample_buffer(&self.avcc, format, Some(pts_time(frame.pts)))
            .map_err(|error| error.to_string())?;
        // SAFETY: a sample of the input's format, after the session started.
        if !unsafe { writing.input.appendSampleBuffer(&sample) } {
            return Err(writer_error(&writing.writer));
        }
        self.waiting_for_keyframe = false;
        Ok(())
    }

    fn failed(&mut self, error: String) -> Option<End> {
        log::warn!("recording: writing failed: {error}");
        self.segment.end(End::Failed)
    }
}

fn writer_error(writer: &AVAssetWriter) -> String {
    // SAFETY: a plain getter.
    unsafe { writer.error() }
        .map(|error| error.localizedDescription().to_string())
        .unwrap_or_else(|| "the writer failed".to_owned())
}

impl Writer for Mp4Writer {
    fn configure(&mut self, config: &[u8]) -> Option<End> {
        if let Some(end) = self.segment.configure(config) {
            return Some(end);
        }
        if self.segment.started() || self.segment.config() != Some(config) {
            return None;
        }
        match format_description(config) {
            Ok(format) => self.format = Some(format),
            Err(error) => log::warn!("recording: bad codec configuration: {error}"),
        }
        None
    }

    fn frame(&mut self, frame: &Frame) -> Option<End> {
        let written = match self.segment.frame(frame.data.len(), frame.keyframe) {
            Step::Skip => return None,
            Step::End(end) => return Some(end),
            Step::Start => self.start(frame).and_then(|()| self.append(frame)),
            Step::Write => self.append(frame),
        };
        written.err().and_then(|error| self.failed(error))
    }

    fn finish(self: Box<Self>) -> Result<Option<PathBuf>, String> {
        let Some(writing) = &self.writing else {
            return Ok(None);
        };
        let (done, finished) = std::sync::mpsc::sync_channel(1);
        let handler = RcBlock::new(move || {
            let _ = done.try_send(());
        });
        // SAFETY: the block only sends on a channel, so it is sendable.
        unsafe {
            writing.input.markAsFinished();
            writing.writer.finishWritingWithCompletionHandler(&handler);
        }
        if finished.recv_timeout(FINISH_TIMEOUT).is_err() {
            remove(&self.path);
            return Err("closing the recording timed out".to_owned());
        }
        // SAFETY: a plain getter.
        if unsafe { writing.writer.status() } == AVAssetWriterStatus::Completed {
            Ok(Some(self.path.clone()))
        } else {
            remove(&self.path);
            Err(writer_error(&writing.writer))
        }
    }
}

fn remove(path: &Path) {
    let _ = std::fs::remove_file(path);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::macos::frames::tests::{PPS, SPS, annexb, keyframe};
    use crate::macos::recorder::temp_path;

    fn delta(pts: u64) -> Frame {
        Frame {
            data: annexb(&[&[0x41, 0x9a, 0x00, 0x01]]).into(),
            keyframe: false,
            pts,
        }
    }

    #[test]
    fn the_stream_is_written_as_an_mp4_from_its_first_keyframe() {
        let path = temp_path("mp4");
        let mut writer = Box::new(Mp4Writer::new(path.clone()));
        assert_eq!(writer.configure(&annexb(&[SPS, PPS])), None);
        assert_eq!(writer.frame(&delta(0)), None, "before a keyframe: skipped");
        for index in 0..5 {
            assert_eq!(writer.frame(&keyframe(100_000 + index * 33_333)), None);
        }
        let written = writer.finish().unwrap().unwrap();
        assert_eq!(written, path);
        let bytes = std::fs::read(&path).unwrap();
        std::fs::remove_file(&path).unwrap();
        assert_eq!(&bytes[4..8], b"ftyp");
        assert!(bytes.windows(4).any(|window| window == b"moov"));
        assert!(bytes.windows(4).any(|window| window == b"avc1"));
    }

    #[test]
    fn a_new_stream_ends_the_recording_and_what_was_written_is_kept() {
        let path = temp_path("mp4");
        let mut writer = Box::new(Mp4Writer::new(path.clone()));
        writer.configure(&annexb(&[SPS, PPS]));
        writer.frame(&keyframe(0));
        writer.frame(&keyframe(33_333));
        let other = annexb(&[&[0x67, 0x42, 0xc0, 0x1f], PPS]);
        assert_eq!(writer.configure(&other), Some(End::NewStream));
        assert_eq!(writer.frame(&keyframe(66_666)), None);
        assert!(writer.finish().unwrap().is_some());
        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn nothing_recorded_leaves_no_file() {
        let path = temp_path("mp4");
        let mut writer = Box::new(Mp4Writer::new(path.clone()));
        writer.configure(&annexb(&[SPS, PPS]));
        writer.frame(&delta(0));
        assert_eq!(writer.finish(), Ok(None));
        assert!(!path.exists());
    }
}
