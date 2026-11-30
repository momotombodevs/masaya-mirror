//! Plays the phone's audio: PCM sample buffers on an `AVSampleBufferAudioRenderer`, whose clock
//! is an `AVSampleBufferRenderSynchronizer` running from the moment the player starts.
//! [`Timeline`] decides when each packet plays.
//!
//! The AVFoundation objects live on a thread of their own, fed through a bounded channel: the
//! pump never waits on them, and dropping the [`AudioPlayer`] (the session stopped, the stream
//! ended, the window closed) ends the thread, which stops the sound.

use std::ffi::c_void;
use std::ptr::{self, NonNull};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender, TrySendError};

use objc2::rc::Retained;
use objc2::runtime::ProtocolObject;
use objc2_av_foundation::{
    AVQueuedSampleBufferRendering, AVQueuedSampleBufferRenderingStatus,
    AVSampleBufferAudioRenderer, AVSampleBufferRenderSynchronizer,
};
use objc2_core_audio_types::{
    AudioStreamBasicDescription, kAudioFormatFlagIsPacked, kAudioFormatFlagIsSignedInteger,
    kAudioFormatLinearPCM,
};
use objc2_core_foundation::CFRetained;
use objc2_core_media::{
    CMAudioFormatDescriptionCreate, CMBlockBuffer, CMFormatDescription, CMSampleBuffer,
    CMSampleTimingInfo, CMTime, CMTimeFlags, kCMBlockBufferAssureMemoryNowFlag,
};
use thiserror::Error;

use super::mirror_view::NoNap;
use crate::mirror::audio::{
    AudioOutput, BITS_PER_SAMPLE, BYTES_PER_FRAME, CHANNELS, Pcm, Place, READ_FRAMES, SAMPLE_RATE,
    Timeline, frames_at,
};

/// Packets waiting for the player's thread: about 0.3 s of the server's reads. A fuller
/// channel means the thread is stuck, and the packet is dropped.
const WAITING_PACKETS: usize = SAMPLE_RATE as usize * 3 / 10 / READ_FRAMES;
/// How many times a session's renderer is replaced after it failed, before the audio stops.
const MAX_REBUILDS: u32 = 3;

#[derive(Debug, Error)]
enum PlayError {
    #[error("{call} failed with status {status}")]
    CoreMedia { call: &'static str, status: i32 },
    #[error("the audio renderer failed")]
    RendererFailed,
}

fn check(call: &'static str, status: i32) -> Result<(), PlayError> {
    if status == 0 {
        Ok(())
    } else {
        Err(PlayError::CoreMedia { call, status })
    }
}

/// A session's audio output. Dropping it stops the sound.
pub struct AudioPlayer {
    packets: SyncSender<Pcm>,
    gone: AtomicBool,
}

impl AudioPlayer {
    pub fn start() -> Self {
        let (packets, waiting) = mpsc::sync_channel(WAITING_PACKETS);
        if let Err(error) = std::thread::Builder::new()
            .name("masaya-audio".into())
            .spawn(move || run(waiting))
        {
            log::warn!("mirror: no audio, its thread did not start: {error}");
        }
        Self {
            packets,
            gone: AtomicBool::new(false),
        }
    }
}

impl AudioOutput for AudioPlayer {
    fn play(&self, pcm: Pcm) {
        match self.packets.try_send(pcm) {
            Ok(()) => {}
            Err(TrySendError::Full(_)) => {
                log::debug!("mirror: audio player behind, packet dropped");
            }
            Err(TrySendError::Disconnected(_)) => {
                if !self.gone.swap(true, Ordering::Relaxed) {
                    log::warn!("mirror: audio player gone, the rest of the audio is dropped");
                }
            }
        }
    }
}

fn run(waiting: Receiver<Pcm>) {
    let _no_nap = NoNap::begin();
    if let Err(error) = play_all(&waiting) {
        log::warn!("mirror: audio stopped: {error}");
    }
}

fn play_all(waiting: &Receiver<Pcm>) -> Result<(), PlayError> {
    let mut renderer = Renderer::new()?;
    let mut rebuilds = 0;
    while let Ok(pcm) = waiting.recv() {
        match renderer.play(&pcm) {
            Err(PlayError::RendererFailed) if rebuilds < MAX_REBUILDS => {
                rebuilds += 1;
                log::warn!(
                    "mirror: audio renderer failed, starting a new one ({rebuilds}/{MAX_REBUILDS})"
                );
                renderer = Renderer::new()?;
            }
            result => result?,
        }
    }
    Ok(())
}

struct Renderer {
    renderer: Retained<AVSampleBufferAudioRenderer>,
    synchronizer: Retained<AVSampleBufferRenderSynchronizer>,
    format: CFRetained<CMFormatDescription>,
    timeline: Timeline,
}

impl Renderer {
    fn new() -> Result<Self, PlayError> {
        let format = pcm_format()?;
        // SAFETY: plain object creation and configuration; both stay on this thread.
        let (renderer, synchronizer) = unsafe {
            let renderer = AVSampleBufferAudioRenderer::new();
            let synchronizer = AVSampleBufferRenderSynchronizer::new();
            // The clock runs from now whether audio is queued or not: `Timeline` keeps the lead.
            synchronizer.setDelaysRateChangeUntilHasSufficientMediaData(false);
            synchronizer.addRenderer(ProtocolObject::from_ref(&*renderer));
            synchronizer.setRate_time(1.0, clock_time(0));
            (renderer, synchronizer)
        };
        Ok(Self {
            renderer,
            synchronizer,
            format,
            timeline: Timeline::default(),
        })
    }

    fn now(&self) -> i64 {
        // SAFETY: a plain getter.
        let now = unsafe { self.synchronizer.currentTime() };
        if now.flags.contains(CMTimeFlags::Valid) {
            frames_at(now.value, now.timescale)
        } else {
            0
        }
    }

    fn play(&mut self, pcm: &Pcm) -> Result<(), PlayError> {
        if pcm.frames() == 0 {
            return Ok(());
        }
        // SAFETY: plain calls on the renderer, from the one thread that uses it.
        unsafe {
            if self.renderer.status() == AVQueuedSampleBufferRenderingStatus::Failed {
                return Err(PlayError::RendererFailed);
            }
            let now = self.now();
            let place = self.timeline.plan(now, pcm.frames());
            let at = match place {
                Place::Skip => {
                    self.timeline.played(place, now, pcm.frames());
                    return Ok(());
                }
                Place::Next(at) => at,
                Place::AfterGap(at) => {
                    log::debug!(
                        "mirror: audio starts again {} ms ahead",
                        (at - now) * 1000 / i64::from(SAMPLE_RATE)
                    );
                    at
                }
                Place::Flush(at) => {
                    log::debug!("mirror: too much audio queued, dropped");
                    self.renderer.flush();
                    at
                }
            };
            if !self.renderer.isReadyForMoreMediaData() {
                log::debug!("mirror: audio renderer full, packet dropped");
                return Ok(());
            }
            let sample = sample_buffer(pcm, &self.format, at)?;
            self.renderer.enqueueSampleBuffer(&sample);
            self.timeline.played(place, now, pcm.frames());
        }
        Ok(())
    }
}

impl Drop for Renderer {
    fn drop(&mut self) {
        // SAFETY: plain calls, on the thread that made them.
        unsafe {
            self.synchronizer.setRate(0.0);
            self.renderer.flush();
        }
    }
}

/// `frames` on the player's clock.
fn clock_time(frames: i64) -> CMTime {
    CMTime {
        value: frames,
        timescale: SAMPLE_RATE as i32,
        flags: CMTimeFlags::Valid,
        epoch: 0,
    }
}

fn pcm_format() -> Result<CFRetained<CMFormatDescription>, PlayError> {
    let asbd = AudioStreamBasicDescription {
        mSampleRate: f64::from(SAMPLE_RATE),
        mFormatID: kAudioFormatLinearPCM,
        mFormatFlags: kAudioFormatFlagIsSignedInteger | kAudioFormatFlagIsPacked,
        mBytesPerPacket: BYTES_PER_FRAME as u32,
        mFramesPerPacket: 1,
        mBytesPerFrame: BYTES_PER_FRAME as u32,
        mChannelsPerFrame: CHANNELS,
        mBitsPerChannel: BITS_PER_SAMPLE,
        mReserved: 0,
    };
    let mut out: *const CMFormatDescription = ptr::null();
    // SAFETY: `asbd` outlives the call and is copied; no layout, cookie or extensions; `out` is
    // written on success.
    let status = unsafe {
        CMAudioFormatDescriptionCreate(
            None,
            NonNull::from(&asbd),
            0,
            ptr::null(),
            0,
            ptr::null(),
            None,
            NonNull::from(&mut out),
        )
    };
    check("CMAudioFormatDescriptionCreate", status)?;
    let out = NonNull::new(out.cast_mut()).ok_or(PlayError::CoreMedia {
        call: "CMAudioFormatDescriptionCreate",
        status,
    })?;
    // SAFETY: a "Create" function: we own the reference it returned.
    Ok(unsafe { CFRetained::from_raw(out) })
}

/// One packet as a sample buffer that plays at `at` on the player's clock.
fn sample_buffer(
    pcm: &Pcm,
    format: &CMFormatDescription,
    at: i64,
) -> Result<CFRetained<CMSampleBuffer>, PlayError> {
    let bytes = pcm.bytes();
    let mut block: *mut CMBlockBuffer = ptr::null_mut();
    // SAFETY: no memory block given, so CoreMedia allocates `bytes.len()` bytes; `block` is
    // written on success.
    let status = unsafe {
        CMBlockBuffer::create_with_memory_block(
            None,
            ptr::null_mut(),
            bytes.len(),
            None,
            ptr::null(),
            0,
            bytes.len(),
            kCMBlockBufferAssureMemoryNowFlag,
            NonNull::from(&mut block),
        )
    };
    check("CMBlockBufferCreateWithMemoryBlock", status)?;
    let block = NonNull::new(block).ok_or(PlayError::CoreMedia {
        call: "CMBlockBufferCreateWithMemoryBlock",
        status,
    })?;
    // SAFETY: a "Create" function: we own the reference.
    let block = unsafe { CFRetained::from_raw(block) };
    // SAFETY: the source is the whole of `bytes`, exactly as long as the block.
    let status = unsafe {
        CMBlockBuffer::replace_data_bytes(
            NonNull::from(bytes).cast::<c_void>(),
            &block,
            0,
            bytes.len(),
        )
    };
    check("CMBlockBufferReplaceDataBytes", status)?;

    let timing = CMSampleTimingInfo {
        duration: clock_time(1),
        presentationTimeStamp: clock_time(at),
        decodeTimeStamp: CMTime {
            value: 0,
            timescale: 0,
            flags: CMTimeFlags::empty(),
            epoch: 0,
        },
    };
    let mut sample: *mut CMSampleBuffer = ptr::null_mut();
    // SAFETY: `pcm.frames()` samples (PCM frames) of `BYTES_PER_FRAME` bytes each, one timing
    // entry for all of them; `sample` is written on success.
    let status = unsafe {
        CMSampleBuffer::create_ready(
            None,
            Some(&block),
            Some(format),
            pcm.frames() as isize,
            1,
            &timing,
            1,
            &BYTES_PER_FRAME,
            NonNull::from(&mut sample),
        )
    };
    check("CMSampleBufferCreateReady", status)?;
    let sample = NonNull::new(sample).ok_or(PlayError::CoreMedia {
        call: "CMSampleBufferCreateReady",
        status,
    })?;
    // SAFETY: a "Create" function: we own the reference.
    Ok(unsafe { CFRetained::from_raw(sample) })
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;
    use crate::mirror::audio::MIN_LEAD;

    fn silence(frames: usize) -> Pcm {
        Pcm::new(vec![0; frames * BYTES_PER_FRAME]).unwrap()
    }

    #[test]
    fn packets_become_sample_buffers_the_renderer_takes_on_a_running_clock() {
        let mut renderer = Renderer::new().unwrap();
        // SAFETY: a plain setter; the test makes no sound.
        unsafe { renderer.renderer.setMuted(true) };
        for _ in 0..10 {
            renderer.play(&silence(READ_FRAMES)).unwrap();
        }
        let before = renderer.now();
        std::thread::sleep(Duration::from_millis(100));
        assert!(renderer.now() > before, "the clock runs");
        renderer.play(&silence(READ_FRAMES)).unwrap();
        // SAFETY: a plain getter.
        let status = unsafe { renderer.renderer.status() };
        assert_ne!(status, AVQueuedSampleBufferRenderingStatus::Failed);
        assert!(renderer.timeline.lead() >= MIN_LEAD);
    }
}
