//! MP4 recordings without re-encoding: AVAssetWriter takes the phone's H.264 or H.265 as it
//! comes (`outputSettings` nil, passthrough), stamped with the phone's presentation times. No
//! audio. H.265 goes in as `hvc1`, the parameter sets in the sample description, which is what
//! QuickTime plays.
//!
//! The file starts at the keyframe before the press, so it decodes, but its session starts at
//! the press: AVAssetWriter's edit list hides what came before. It ends at the stop, even on a
//! still screen that sent no frame since.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use block2::RcBlock;
use objc2::rc::Retained;
use objc2_av_foundation::{
    AVAssetWriter, AVAssetWriterInput, AVAssetWriterStatus, AVFileTypeMPEG4, AVMediaTypeVideo,
};
use objc2_foundation::{NSString, NSURL};

use super::coremedia::objc_try;
use super::recorder::{Recorded, Writer};
use super::sample::{Timing, VideoFormat, pts_time};
use crate::media::{End, MAX_VIDEO_BYTES, Segment, Step};
use crate::mirror::codec::CodecConfig;
use crate::mirror::gop::Frame;
use crate::tempfiles;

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
        // SAFETY: configuration of a writer and an input this thread made, before writing starts,
        // in the order AVFoundation documents.
        unsafe { input.setExpectsMediaDataInRealTime(true) };
        if !unsafe { writer.canAddInput(&input) } {
            return Err("the writer takes no input of this video's codec".to_owned());
        }
        objc_try("addInput:", || unsafe { writer.addInput(&input) }).map_err(text)?;
        if !objc_try("startWriting", || unsafe { writer.startWriting() }).map_err(text)? {
            return Err(writer_error(&writer));
        }
        let from = pts_time(self.segment.plays_from(frame.pts));
        objc_try("startSessionAtSourceTime:", || unsafe {
            writer.startSessionAtSourceTime(from)
        })
        .map_err(text)?;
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
            .map_err(text)?;
        // SAFETY: a sample of the input's format, after the session started, later than the
        // last one.
        let appended = objc_try("appendSampleBuffer:", || unsafe {
            writing.input.appendSampleBuffer(&sample)
        })
        .map_err(text)?;
        if !appended {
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

fn text(error: impl std::fmt::Display) -> String {
    error.to_string()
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

/// Stops `writing` and deletes what it wrote.
fn discard(writing: &Writing, path: &std::path::Path) {
    // SAFETY: a writer this thread owns; cancelling one that failed or completed does nothing.
    if let Err(error) = objc_try("cancelWriting", || unsafe {
        writing.writer.cancelWriting()
    }) {
        log::warn!("recording: {error}");
    }
    tempfiles::remove(path);
}

impl Writer for Mp4Writer {
    fn pressed(&mut self, pts: Option<u64>, at: Instant) {
        self.segment.pressed(pts, at);
    }

    fn configure(&mut self, config: &CodecConfig) -> Option<End> {
        if let Some(end) = self.segment.configure(&config.data, Instant::now()) {
            return Some(end);
        }
        if self.segment.wants(&config.data) {
            match VideoFormat::new(config) {
                Ok(format) => self.format = Some(format),
                Err(error) => log::warn!("recording: bad codec configuration: {error}"),
            }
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
        // SAFETY: a plain getter.
        let status = unsafe { writing.writer.status() };
        if self.failed.is_some() || status != AVAssetWriterStatus::Writing {
            let error = self
                .failed
                .clone()
                .unwrap_or_else(|| writer_error(&writing.writer));
            discard(writing, &self.path);
            return Err(error);
        }
        let end = self
            .segment
            .end_pts(now)
            .unwrap_or(0)
            .max(writing.last_pts.unwrap_or(0));
        // SAFETY: a writer this thread owns, still writing.
        let closed = objc_try("endSessionAtSourceTime:", || unsafe {
            writing.writer.endSessionAtSourceTime(pts_time(end));
            writing.input.markAsFinished();
        });
        if let Err(error) = closed {
            discard(writing, &self.path);
            return Err(error.to_string());
        }
        let (done, finished) = std::sync::mpsc::sync_channel(1);
        let handler = RcBlock::new(move || {
            let _ = done.try_send(());
        });
        // SAFETY: the block only sends on a channel, so it is sendable.
        let finishing = objc_try("finishWritingWithCompletionHandler:", || unsafe {
            writing.writer.finishWritingWithCompletionHandler(&handler)
        });
        if let Err(error) = finishing {
            discard(writing, &self.path);
            return Err(error.to_string());
        }
        if finished.recv_timeout(FINISH_TIMEOUT).is_err() {
            discard(writing, &self.path);
            return Err("closing the recording timed out".to_owned());
        }
        // SAFETY: a plain getter.
        if unsafe { writing.writer.status() } == AVAssetWriterStatus::Completed {
            Ok(Recorded::Saved(self.path.clone()))
        } else {
            tempfiles::remove(&self.path);
            Err(writer_error(&writing.writer))
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::mirror::codec::Codec;
    use crate::mirror::sink::{RecordSink, Registry};
    use crate::tempfiles::TempKind;
    use crate::test_support::{
        DELTA, MOVING_IDR, MOVING_P1, MOVING_P2, MOVING_PPS, MOVING_SPS, PPS, SPS, annexb, frame,
        h264, hevc_config, hevc_frames, keyframe,
    };

    fn written(config: &CodecConfig, frames: &[Frame]) -> Vec<u8> {
        let path = TempKind::Recording.path("mp4");
        let mut writer = Box::new(Mp4Writer::new(path.clone()));
        writer.pressed(None, Instant::now());
        assert_eq!(writer.configure(config), None);
        for frame in frames {
            assert_eq!(writer.frame(frame), None);
        }
        assert_eq!(
            writer.finish(Instant::now()),
            Ok(Recorded::Saved(path.clone()))
        );
        let bytes = std::fs::read(&path).unwrap();
        std::fs::remove_file(&path).unwrap();
        bytes
    }

    fn stream(config: CodecConfig, units: Vec<Vec<u8>>) -> (CodecConfig, Vec<Frame>) {
        let frames = units
            .into_iter()
            .enumerate()
            .map(|(index, data)| frame(data, index == 0, index as u64 * 100_000))
            .collect();
        (config, frames)
    }

    #[test]
    fn streams_are_written_from_their_first_keyframe_as_mp4s_quicktime_plays() {
        let still = (
            h264(&[SPS, PPS]),
            [frame(annexb(&[DELTA]), false, 0)]
                .into_iter()
                .chain((0..5).map(|index| keyframe(100_000 + index * 33_333)))
                .collect(),
        );
        let moving = stream(
            h264(&[MOVING_SPS, MOVING_PPS]),
            [MOVING_IDR, MOVING_P1, MOVING_P2]
                .map(|unit| annexb(&[unit]))
                .to_vec(),
        );
        let going_back_in_time = (
            h264(&[SPS, PPS]),
            vec![keyframe(200_000), keyframe(100_000), keyframe(300_000)],
        );
        let hevc = stream(hevc_config(), hevc_frames());
        let cases: [(_, (CodecConfig, Vec<Frame>)); 4] = [
            ("a still screen", still),
            ("deltas after their keyframe", moving),
            ("frames going back in time", going_back_in_time),
            ("H.265", hevc),
        ];
        for (case, (config, frames)) in cases {
            let bytes = written(&config, &frames);
            let has = |tag: &[u8]| bytes.windows(4).any(|window| window == tag);
            assert_eq!(&bytes[4..8], b"ftyp", "{case}");
            assert!(has(b"moov"), "{case}");
            match config.codec {
                Codec::H264 => assert!(has(b"avc1"), "{case}"),
                Codec::H265 => assert!(has(b"hvc1") && has(b"hvcC") && !has(b"hev1"), "{case}"),
            }
        }
    }

    #[test]
    fn a_rotation_cuts_the_recording_through_the_registry_and_keeps_it() {
        let registry = Registry::default();
        let key = crate::mirror::sink::new_key("phone");
        registry.open(&key);
        registry.configure(&key, &h264(&[SPS, PPS]));
        registry.frame(&key, keyframe(0));
        let path = TempKind::Recording.path("mp4");
        let recording =
            crate::macos::recorder::start(Box::new(Mp4Writer::new(path.clone()))).unwrap();
        let recorder: Arc<dyn RecordSink> = recording.recorder.clone();
        registry.record(&key, recorder).unwrap();
        registry.frame(&key, keyframe(33_333));
        let rotated = h264(&[&[0x67, 0x42, 0xc0, 0x1f], PPS]);
        registry.configure(&key, &rotated);
        registry.frame(&key, keyframe(66_666));
        assert_eq!(recording.ended.blocking_recv(), Ok(End::NewStream));
        recording.recorder.close();
        let finished = recording.finished.blocking_recv().unwrap();
        assert_eq!(finished, Ok(Recorded::Saved(path.clone())));
        assert_eq!(&std::fs::read(&path).unwrap()[4..8], b"ftyp");
        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn nothing_recorded_leaves_no_file() {
        let path = TempKind::Recording.path("mp4");
        let mut writer = Box::new(Mp4Writer::new(path.clone()));
        writer.configure(&h264(&[SPS, PPS]));
        writer.frame(&frame(annexb(&[DELTA]), false, 0));
        assert_eq!(writer.finish(Instant::now()), Ok(Recorded::Empty));
        assert!(!path.exists());
    }

    #[test]
    fn a_writer_that_cannot_start_or_failed_leaves_no_file_and_says_why() {
        let nowhere = std::env::temp_dir().join("masaya-no-such-folder/recording.mp4");
        let mut cannot_start = Box::new(Mp4Writer::new(nowhere.clone()));
        cannot_start.configure(&h264(&[SPS, PPS]));
        assert_eq!(cannot_start.frame(&keyframe(0)), Some(End::Failed));
        assert!(cannot_start.finish(Instant::now()).is_err());
        assert!(!nowhere.exists());

        let path = TempKind::Recording.path("mp4");
        let mut failed = Box::new(Mp4Writer::new(path.clone()));
        failed.configure(&h264(&[SPS, PPS]));
        failed.frame(&keyframe(0));
        // SAFETY: cancels the writer this test owns, as a failure inside AVFoundation would
        // stop it.
        unsafe { failed.writing.as_ref().unwrap().writer.cancelWriting() };
        assert!(failed.finish(Instant::now()).is_err());
        assert!(!path.exists());
    }
}
