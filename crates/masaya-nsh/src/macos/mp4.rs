//! MP4 recordings without re-encoding: AVAssetWriter takes the phone's H.264 or H.265 as it
//! comes (`outputSettings` nil, passthrough), stamped with the phone's presentation times. No
//! audio. H.265 goes in as `hvc1`, the parameter sets in the sample description, which is what
//! QuickTime plays.
//!
//! The file starts at the keyframe before the press, so it decodes, but its session starts at
//! the press: AVAssetWriter's edit list hides what came before. It ends at the stop, even on a
//! still screen that sent no frame since.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use block2::RcBlock;
use objc2::rc::Retained;
use objc2_av_foundation::{
    AVAssetWriter, AVAssetWriterInput, AVAssetWriterStatus, AVFileTypeMPEG4, AVMediaTypeVideo,
};
use objc2_foundation::{NSString, NSURL};

use super::recorder::{Recorded, Writer};
use super::sample::{Timing, VideoFormat, pts_time};
use crate::media::{End, MAX_VIDEO_BYTES, Segment, Step};
use crate::mirror::codec::CodecConfig;
use crate::mirror::gop::Frame;

const FINISH_TIMEOUT: Duration = Duration::from_secs(15);
/// How long a frame waits for the writer to take more before deltas wait for a keyframe: the
/// backlog arrives all at once when recording starts.
const READY_TIMEOUT: Duration = Duration::from_millis(200);

struct Writing {
    writer: Retained<AVAssetWriter>,
    input: Retained<AVAssetWriterInput>,
    /// The presentation time of the last sample appended: samples must go forward.
    last_pts: Option<u64>,
}

/// Records the stream to an MP4 file at `path`.
pub struct Mp4Writer {
    path: PathBuf,
    segment: Segment,
    format: Option<VideoFormat>,
    writing: Option<Writing>,
    waiting_for_keyframe: bool,
    failed: Option<String>,
    scratch: Vec<u8>,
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
            failed: None,
            scratch: Vec::new(),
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
                Some(format.description()),
            )
        };
        // SAFETY: plain configuration before writing starts.
        unsafe {
            input.setExpectsMediaDataInRealTime(true);
            if !writer.canAddInput(&input) {
                return Err("the writer takes no input of this video's codec".to_owned());
            }
            writer.addInput(&input);
            if !writer.startWriting() {
                return Err(writer_error(&writer));
            }
            writer.startSessionAtSourceTime(pts_time(self.segment.plays_from(frame.pts)));
        }
        self.writing = Some(Writing {
            writer,
            input,
            last_pts: None,
        });
        Ok(())
    }

    fn append(&mut self, frame: &Frame) -> Result<(), String> {
        let (Some(writing), Some(format)) = (&mut self.writing, &self.format) else {
            return Err("not writing".to_owned());
        };
        let behind = writing.last_pts.is_some_and(|last| frame.pts <= last);
        if behind || (self.waiting_for_keyframe && !frame.keyframe) {
            self.waiting_for_keyframe |= behind;
            return Ok(());
        }
        if !wait_until_ready(&writing.input) {
            self.waiting_for_keyframe = true;
            return Ok(());
        }
        let sample = format
            .sample(
                &frame.data,
                &mut self.scratch,
                Timing::Presented(pts_time(frame.pts)),
            )
            .map_err(|error| error.to_string())?;
        // SAFETY: a sample of the input's format, after the session started, later than the
        // last one.
        if !unsafe { writing.input.appendSampleBuffer(&sample) } {
            return Err(writer_error(&writing.writer));
        }
        writing.last_pts = Some(frame.pts);
        self.waiting_for_keyframe = false;
        Ok(())
    }

    fn fail(&mut self, error: String) -> Option<End> {
        log::warn!("recording: writing failed: {error}");
        self.failed = Some(error);
        self.segment.end(End::Failed, Instant::now())
    }
}

fn wait_until_ready(input: &AVAssetWriterInput) -> bool {
    let deadline = Instant::now() + READY_TIMEOUT;
    // SAFETY: a plain getter of a writing input.
    while !unsafe { input.isReadyForMoreMediaData() } {
        if Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    true
}

fn writer_error(writer: &AVAssetWriter) -> String {
    // SAFETY: a plain getter.
    unsafe { writer.error() }
        .map(|error| error.localizedDescription().to_string())
        .unwrap_or_else(|| "the writer failed".to_owned())
}

impl Writer for Mp4Writer {
    fn pressed(&mut self, pts: Option<u64>, at: Instant) {
        self.segment.pressed(pts, at);
    }

    fn configure(&mut self, config: &CodecConfig) -> Option<End> {
        if let Some(end) = self.segment.configure(&config.data, Instant::now()) {
            return Some(end);
        }
        if self.segment.started() || self.segment.config() != Some(&config.data[..]) {
            return None;
        }
        match VideoFormat::new(config) {
            Ok(format) => self.format = Some(format),
            Err(error) => log::warn!("recording: bad codec configuration: {error}"),
        }
        None
    }

    fn frame(&mut self, frame: &Frame) -> Option<End> {
        let len = frame.data.len();
        let written = match self
            .segment
            .frame(len, frame.keyframe, frame.pts, Instant::now())
        {
            Step::Skip => return None,
            Step::End(end) => return Some(end),
            Step::Start => self.start(frame).and_then(|()| self.append(frame)),
            Step::Write => self.append(frame),
        };
        written.err().and_then(|error| self.fail(error))
    }

    fn finish(self: Box<Self>, now: Instant) -> Result<Recorded, String> {
        let Some(writing) = &self.writing else {
            return match self.failed {
                Some(error) => Err(error),
                None => Ok(Recorded::Empty),
            };
        };
        // SAFETY: plain getters and calls of a writer this thread owns.
        unsafe {
            if self.failed.is_some() || writing.writer.status() != AVAssetWriterStatus::Writing {
                let error = self
                    .failed
                    .clone()
                    .unwrap_or_else(|| writer_error(&writing.writer));
                writing.writer.cancelWriting();
                remove(&self.path);
                return Err(error);
            }
            let end = self
                .segment
                .end_pts(now)
                .unwrap_or(0)
                .max(writing.last_pts.unwrap_or(0));
            writing.writer.endSessionAtSourceTime(pts_time(end));
            writing.input.markAsFinished();
        }
        let (done, finished) = std::sync::mpsc::sync_channel(1);
        let handler = RcBlock::new(move || {
            let _ = done.try_send(());
        });
        // SAFETY: the block only sends on a channel, so it is sendable.
        unsafe { writing.writer.finishWritingWithCompletionHandler(&handler) };
        if finished.recv_timeout(FINISH_TIMEOUT).is_err() {
            remove(&self.path);
            return Err("closing the recording timed out".to_owned());
        }
        // SAFETY: a plain getter.
        if unsafe { writing.writer.status() } == AVAssetWriterStatus::Completed {
            Ok(Recorded::Saved(self.path.clone()))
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
    use std::sync::Arc;

    use super::*;
    use crate::macos::frames::tests::{
        MOVING_IDR, MOVING_P1, MOVING_P2, MOVING_PPS, MOVING_SPS, PPS, SPS, annexb, h264, keyframe,
    };
    use crate::macos::recorder::temp_path;
    use crate::mirror::codec::fixtures::{hevc_config, hevc_frames};

    fn delta(pts: u64) -> Frame {
        Frame {
            data: annexb(&[&[0x41, 0x9a, 0x00, 0x01]]).into(),
            keyframe: false,
            pts,
        }
    }

    fn saved(result: Result<Recorded, String>) -> PathBuf {
        match result {
            Ok(Recorded::Saved(path)) => path,
            other => panic!("not saved: {other:?}"),
        }
    }

    #[test]
    fn the_stream_is_written_as_an_mp4_from_its_first_keyframe() {
        let path = temp_path("mp4");
        let mut writer = Box::new(Mp4Writer::new(path.clone()));
        writer.pressed(None, Instant::now());
        assert_eq!(writer.configure(&h264(&[SPS, PPS])), None);
        assert_eq!(writer.frame(&delta(0)), None);
        for index in 0..5 {
            assert_eq!(writer.frame(&keyframe(100_000 + index * 33_333)), None);
        }
        let written = saved(writer.finish(Instant::now()));
        assert_eq!(written, path);
        let bytes = std::fs::read(&path).unwrap();
        std::fs::remove_file(&path).unwrap();
        assert_eq!(&bytes[4..8], b"ftyp");
        assert!(bytes.windows(4).any(|window| window == b"moov"));
        assert!(bytes.windows(4).any(|window| window == b"avc1"));
    }

    #[test]
    fn real_delta_frames_are_written_after_their_keyframe() {
        let path = temp_path("mp4");
        let mut writer = Box::new(Mp4Writer::new(path.clone()));
        writer.configure(&h264(&[MOVING_SPS, MOVING_PPS]));
        for (index, unit) in [MOVING_IDR, MOVING_P1, MOVING_P2].into_iter().enumerate() {
            let frame = Frame {
                data: annexb(&[unit]).into(),
                keyframe: index == 0,
                pts: index as u64 * 100_000,
            };
            assert_eq!(writer.frame(&frame), None);
        }
        saved(writer.finish(Instant::now()));
        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn an_h265_stream_is_written_as_hvc1() {
        let path = temp_path("mp4");
        let mut writer = Box::new(Mp4Writer::new(path.clone()));
        writer.configure(&hevc_config());
        for (index, data) in hevc_frames().into_iter().enumerate() {
            let frame = Frame {
                data: data.into(),
                keyframe: index == 0,
                pts: index as u64 * 100_000,
            };
            assert_eq!(writer.frame(&frame), None);
        }
        saved(writer.finish(Instant::now()));
        let bytes = std::fs::read(&path).unwrap();
        std::fs::remove_file(&path).unwrap();
        let has = |tag: &[u8]| bytes.windows(4).any(|window| window == tag);
        assert!(has(b"hvc1") && has(b"hvcC"));
        assert!(!has(b"hev1") && !has(b"avc1"));
    }

    #[test]
    fn a_new_stream_ends_the_recording_and_what_was_written_is_kept() {
        let path = temp_path("mp4");
        let mut writer = Box::new(Mp4Writer::new(path.clone()));
        writer.configure(&h264(&[SPS, PPS]));
        writer.frame(&keyframe(0));
        writer.frame(&keyframe(33_333));
        let other = h264(&[&[0x67, 0x42, 0xc0, 0x1f], PPS]);
        assert_eq!(writer.configure(&other), Some(End::NewStream));
        assert_eq!(writer.frame(&keyframe(66_666)), None);
        saved(writer.finish(Instant::now()));
        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn a_rotation_cuts_the_recording_through_the_registry_and_keeps_it() {
        use crate::mirror::sink::{RecordSink, Registry};
        let registry = Registry::default();
        registry.open("phone");
        registry.configure("phone", &h264(&[SPS, PPS]));
        registry.frame("phone", keyframe(0));
        let path = temp_path("mp4");
        let recording =
            crate::macos::recorder::start(Box::new(Mp4Writer::new(path.clone()))).unwrap();
        let recorder: Arc<dyn RecordSink> = recording.recorder.clone();
        registry.record("phone", recorder).unwrap();
        registry.frame("phone", keyframe(33_333));
        let rotated = h264(&[&[0x67, 0x42, 0xc0, 0x1f], PPS]);
        registry.configure("phone", &rotated);
        assert_eq!(recording.ended.blocking_recv(), Ok(End::NewStream));
        recording.recorder.close();
        let finished = recording.finished.blocking_recv().unwrap();
        assert_eq!(finished, Ok(Recorded::Saved(path.clone())));
        assert_eq!(&std::fs::read(&path).unwrap()[4..8], b"ftyp");
        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn nothing_recorded_leaves_no_file() {
        let path = temp_path("mp4");
        let mut writer = Box::new(Mp4Writer::new(path.clone()));
        writer.configure(&h264(&[SPS, PPS]));
        writer.frame(&delta(0));
        assert_eq!(writer.finish(Instant::now()), Ok(Recorded::Empty));
        assert!(!path.exists());
    }

    #[test]
    fn frames_going_back_in_time_are_skipped_not_handed_to_the_writer() {
        let path = temp_path("mp4");
        let mut writer = Box::new(Mp4Writer::new(path.clone()));
        writer.configure(&h264(&[SPS, PPS]));
        assert_eq!(writer.frame(&keyframe(200_000)), None);
        assert_eq!(writer.frame(&keyframe(100_000)), None);
        assert_eq!(writer.frame(&keyframe(300_000)), None);
        saved(writer.finish(Instant::now()));
        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn a_writer_that_failed_leaves_no_file_and_says_why() {
        let path = temp_path("mp4");
        let mut writer = Box::new(Mp4Writer::new(path.clone()));
        writer.configure(&h264(&[SPS, PPS]));
        writer.frame(&keyframe(0));
        // SAFETY: cancels the writer this test owns, as a failure inside AVFoundation would
        // stop it.
        unsafe { writer.writing.as_ref().unwrap().writer.cancelWriting() };
        assert!(writer.finish(Instant::now()).is_err());
        assert!(!path.exists());
    }

    #[test]
    fn a_writer_that_cannot_start_fails_the_recording() {
        let path = std::env::temp_dir().join("masaya-no-such-folder/recording.mp4");
        let mut writer = Box::new(Mp4Writer::new(path.clone()));
        writer.configure(&h264(&[SPS, PPS]));
        assert_eq!(writer.frame(&keyframe(0)), Some(End::Failed));
        assert!(writer.finish(Instant::now()).is_err());
        assert!(!path.exists());
    }
}
