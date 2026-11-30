//! The mirror view's [`FrameSink`]: scrcpy's packets as sample buffers for the display layer's
//! renderer, which decodes them with VideoToolbox (in hardware on Apple Silicon) and draws each
//! frame as soon as it arrives.

use std::ffi::c_void;
use std::sync::{Arc, Mutex, MutexGuard};

use objc2::rc::Retained;
use objc2_av_foundation::{
    AVQueuedSampleBufferRendering, AVQueuedSampleBufferRenderingStatus, AVSampleBufferVideoRenderer,
};
use objc2_core_foundation::{CFArray, CFDictionary, CFMutableDictionary, kCFBooleanTrue};
use objc2_core_media::{CMSampleBuffer, kCMSampleAttachmentKey_DisplayImmediately};

use super::coremedia::objc_try;
use super::sample::{Timing, VideoFormat};
use crate::input::mapping::{SharedSize, VideoSize};
use crate::lock::LockExt;
use crate::mirror::codec::CodecConfig;
use crate::mirror::gop::Frame;
use crate::mirror::sink::FrameSink;

/// The layer's renderer, used from the pump's thread.
///
/// SAFETY: Apple documents `sampleBufferRenderer` (macOS 14+) as the way to "safely enqueue
/// sample buffers from a background thread". It lives only in [`Decoder`], behind
/// [`LayerSink`]'s `Mutex`, so no two calls run at the same time. The layer itself stays with the
/// view on the main thread.
struct SendRenderer(Retained<AVSampleBufferVideoRenderer>);

unsafe impl Send for SendRenderer {}

/// The format of the current parameter sets.
///
/// SAFETY: a `CMFormatDescription` is an immutable CoreFoundation object, safe to share.
struct SendFormat(VideoFormat);

unsafe impl Send for SendFormat {}

struct Decoder {
    renderer: SendRenderer,
    format: Option<SendFormat>,
    /// One length-prefixed frame buffer, reused for every frame.
    scratch: Vec<u8>,
    /// Frames before a keyframe cannot be decoded after a new configuration.
    waiting_for_keyframe: bool,
    stats: SinkStats,
}

/// What a sink did with the packets it got: for logs and tests.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SinkStats {
    pub configurations: u64,
    pub enqueued: u64,
    /// Dropped while waiting for a keyframe, before a configuration, because the renderer was
    /// behind, or because they could not be turned into a sample buffer.
    pub dropped: u64,
    /// Times the renderer had failed and was flushed.
    pub renderer_failures: u64,
    /// Frames that could not be marked to show at once (they still show, maybe later).
    pub unmarked: u64,
    /// Frames that could not be turned into a sample buffer, or that the renderer refused.
    pub invalid: u64,
}

/// Logs the 1st, 2nd, 4th, 8th… occurrence: a problem on every frame would flood the log.
fn worth_logging(count: u64) -> bool {
    count.is_power_of_two()
}

/// Hears the video's new size, on the pump's thread.
type SizeListener = Box<dyn Fn(VideoSize) + Send + Sync>;

/// Turns scrcpy's packets into sample buffers for the layer.
pub struct LayerSink {
    decoder: Mutex<Decoder>,
    /// The video's size from the current configuration: the view maps its input through it,
    /// and it changes when the phone rotates.
    video_size: Arc<SharedSize>,
    /// Told when the size changes: the window fits itself to the video.
    size_listener: Mutex<Option<SizeListener>>,
}

impl LayerSink {
    /// A sink feeding `renderer` (a display layer's `sampleBufferRenderer`).
    pub fn new(renderer: Retained<AVSampleBufferVideoRenderer>) -> Self {
        Self {
            decoder: Mutex::new(Decoder {
                renderer: SendRenderer(renderer),
                format: None,
                scratch: Vec::new(),
                waiting_for_keyframe: true,
                stats: SinkStats::default(),
            }),
            video_size: Arc::default(),
            size_listener: Mutex::new(None),
        }
    }

    /// Calls `listener` with the video's size each time a configuration changes it (the first
    /// one, and each rotation), until [`Self::clear_size_listener`].
    pub fn on_size_change(&self, listener: impl Fn(VideoSize) + Send + Sync + 'static) {
        *self.size_listener.lock_ok() = Some(Box::new(listener));
    }

    /// Drops the listener, on the caller's thread: the view clears it on the main thread, so
    /// what the listener holds of the view is never released on the pump's thread.
    pub fn clear_size_listener(&self) {
        self.size_listener.lock_ok().take();
    }

    /// The video's size as the stream describes it, shared with the view.
    pub fn video_size(&self) -> Arc<SharedSize> {
        self.video_size.clone()
    }

    pub fn stats(&self) -> SinkStats {
        self.decoder().stats
    }

    /// The renderer's status: `Failed` after a frame it could not decode.
    pub fn failed(&self) -> bool {
        let decoder = self.decoder();
        // SAFETY: a plain getter, behind the decoder's lock.
        let status = unsafe { decoder.renderer.0.status() };
        status == AVQueuedSampleBufferRenderingStatus::Failed
    }

    fn decoder(&self) -> MutexGuard<'_, Decoder> {
        self.decoder.lock_ok()
    }
}

impl FrameSink for LayerSink {
    fn configure(&self, config: &CodecConfig) {
        let mut decoder = self.decoder();
        match VideoFormat::new(config) {
            Ok(format) => {
                let size = format.size();
                if self.video_size.set(size)
                    && let Some(listener) = self.size_listener.lock_ok().as_ref()
                {
                    listener(size);
                }
                decoder.format = Some(SendFormat(format));
                decoder.stats.configurations += 1;
                decoder.waiting_for_keyframe = true;
                // A new stream (the phone rotated): drop what was queued for the old one.
                // SAFETY: a plain call, behind the decoder's lock.
                unsafe { decoder.renderer.0.flush() };
            }
            Err(error) => log::warn!("mirror: bad codec configuration: {error}"),
        }
    }

    fn frame(&self, frame: &Frame) {
        let mut decoder = self.decoder();
        let keyframe = frame.keyframe;
        if decoder.waiting_for_keyframe && !keyframe {
            decoder.stats.dropped += 1;
            return;
        }
        let Some(format) = decoder.format.as_ref().map(|format| format.0.clone()) else {
            decoder.stats.dropped += 1;
            return;
        };
        let mut scratch = std::mem::take(&mut decoder.scratch);
        let result = format.sample(&frame.data, &mut scratch, Timing::Immediate);
        decoder.scratch = scratch;
        let sample = match result {
            Ok(sample) => sample,
            Err(error) => return decoder.invalid(&error),
        };
        if !display_immediately(&sample) {
            decoder.stats.unmarked += 1;
            if worth_logging(decoder.stats.unmarked) {
                log::warn!(
                    "mirror: could not mark a frame to show at once ({} so far)",
                    decoder.stats.unmarked
                );
            }
        }
        let renderer = decoder.renderer.0.clone();
        // SAFETY (this block): plain calls on the renderer, behind the decoder's lock.
        // After a decode error the renderer stops until flushed.
        if unsafe { renderer.status() } == AVQueuedSampleBufferRenderingStatus::Failed {
            log::warn!("mirror: the video renderer failed; flushing");
            unsafe { renderer.flush() };
            decoder.stats.renderer_failures += 1;
            if !keyframe {
                decoder.waiting_for_keyframe = true;
                decoder.stats.dropped += 1;
                return;
            }
        }
        // A renderer that is behind gets no more deltas: they would queue up latency. The next
        // keyframe starts it again.
        if !keyframe && !unsafe { renderer.isReadyForMoreMediaData() } {
            decoder.waiting_for_keyframe = true;
            decoder.stats.dropped += 1;
            return;
        }
        let enqueued = objc_try("enqueueSampleBuffer:", || unsafe {
            renderer.enqueueSampleBuffer(&sample)
        });
        match enqueued {
            Ok(()) => {
                decoder.waiting_for_keyframe = false;
                decoder.stats.enqueued += 1;
            }
            Err(error) => {
                decoder.waiting_for_keyframe = true;
                decoder.invalid(&error);
            }
        }
    }
}

impl Decoder {
    fn invalid(&mut self, error: &dyn std::fmt::Display) {
        self.stats.dropped += 1;
        self.stats.invalid += 1;
        if worth_logging(self.stats.invalid) {
            log::warn!(
                "mirror: frame dropped: {error} ({} so far)",
                self.stats.invalid
            );
        }
    }
}

/// Marks the sample to be shown as soon as it is decoded: the phone's own timing would add
/// latency, and the mirror wants the newest frame now.
///
/// The samples carry no timing, so a sample that could not be marked still shows: the layer
/// presents untimed samples as they come. The mark makes that explicit.
fn display_immediately(sample: &CMSampleBuffer) -> bool {
    // SAFETY: the array has one mutable dictionary per sample (`true` creates it).
    unsafe {
        let Some(attachments) = sample.sample_attachments_array(true) else {
            return false;
        };
        let attachments: &CFArray = &attachments;
        if attachments.count() < 1 {
            return false;
        }
        let dictionary =
            attachments.value_at_index(0) as *const CFDictionary as *const CFMutableDictionary;
        let Some(dictionary) = dictionary.as_ref() else {
            return false;
        };
        let Some(yes) = kCFBooleanTrue else {
            return false;
        };
        CFMutableDictionary::set_value(
            Some(dictionary),
            kCMSampleAttachmentKey_DisplayImmediately as *const _ as *const c_void,
            yes as *const _ as *const c_void,
        );
        true
    }
}

#[cfg(test)]
mod tests {
    use objc2_av_foundation::AVSampleBufferDisplayLayer;

    use super::*;
    use crate::test_support::{
        DELTA, IDR, PPS, SPS, annexb, frame, h264, hevc_config, hevc_frames, keyframe,
    };

    const SIZE_64: VideoSize = VideoSize {
        width: 64,
        height: 64,
    };

    fn sink() -> LayerSink {
        // SAFETY: plain object creation; the layer is never shown.
        let layer = unsafe { AVSampleBufferDisplayLayer::new() };
        LayerSink::new(unsafe { layer.sampleBufferRenderer() })
    }

    fn delta() -> Frame {
        frame(annexb(&[DELTA]), false, 0)
    }

    #[test]
    fn frames_wait_for_a_configuration_and_then_a_keyframe() {
        let sink = sink();
        sink.frame(&keyframe(0));
        assert_eq!(
            sink.stats().dropped,
            1,
            "a keyframe before any configuration"
        );

        sink.configure(&h264(&[SPS, PPS]));
        assert_eq!(sink.stats().configurations, 1);
        assert_eq!(sink.video_size().get(), Some(SIZE_64));

        sink.frame(&delta());
        assert_eq!((sink.stats().dropped, sink.stats().enqueued), (2, 0));

        sink.frame(&keyframe(0));
        assert_eq!(sink.stats().enqueued, 1);

        // The phone rotated: a new configuration, then deltas until its keyframe.
        sink.configure(&h264(&[SPS, PPS]));
        sink.frame(&delta());
        assert_eq!((sink.stats().dropped, sink.stats().enqueued), (3, 1));
        sink.frame(&keyframe(0));
        assert_eq!(sink.stats().enqueued, 2);
    }

    #[test]
    fn an_h265_stream_reaches_the_renderer() {
        let sink = sink();
        sink.configure(&hevc_config());
        assert_eq!(sink.video_size().get(), Some(SIZE_64));
        for (index, data) in hevc_frames().into_iter().enumerate() {
            sink.frame(&frame(data, index == 0, 0));
        }
        let stats = sink.stats();
        assert_eq!((stats.enqueued, stats.invalid), (3, 0));
        assert!(!sink.failed());
    }

    #[test]
    fn the_listener_hears_each_new_size_once() {
        let sink = sink();
        let heard = Arc::new(Mutex::new(Vec::new()));
        let record = heard.clone();
        sink.on_size_change(move |size| record.lock().unwrap().push(size));
        sink.configure(&h264(&[SPS, PPS]));
        // The same stream again (a keyframe's repeat, a reconnect): no new size.
        sink.configure(&h264(&[SPS, PPS]));
        assert_eq!(*heard.lock().unwrap(), [SIZE_64]);
    }

    #[test]
    fn a_bad_configuration_or_frame_is_counted_not_fatal() {
        let sink = sink();
        let pps_without_sps = h264(&[PPS]);
        sink.configure(&pps_without_sps);
        assert_eq!(sink.stats().configurations, 0);
        sink.configure(&h264(&[SPS, PPS]));
        let without_a_start_code = frame(vec![0x65, 1, 2], true, 0);
        sink.frame(&without_a_start_code);
        assert_eq!(sink.stats().invalid, 1);
        sink.frame(&frame(annexb(&[IDR]), true, 0));
        assert_eq!(sink.stats().enqueued, 1);
    }
}
