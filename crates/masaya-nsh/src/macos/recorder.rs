//! A recording's packets, written on a thread of its own: the pump hands them to a
//! [`Recorder`] (a sink of the registry) and goes on with the video at once, so writing or
//! decoding never delays what the mirror shows.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::{Duration, Instant};

use tokio::sync::oneshot;

use crate::lock::LockExt;
use crate::media::End;
use crate::mirror::codec::CodecConfig;
use crate::mirror::gop::{self, Frame};
use crate::mirror::sink::RecordSink;
use crate::tempfiles;

/// Video waiting for the recording's thread at most (about 30 s at the default 16 Mbit/s, and
/// more than the keyframe's backlog a recording starts with): past it the thread fell behind (a
/// slow disk) and the recording fails rather than holding the stream in memory.
const MAX_QUEUED_BYTES: usize = 64 * 1024 * 1024;
const _: () = assert!(gop::MAX_BYTES < MAX_QUEUED_BYTES);

/// What a recording left.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Recorded {
    Saved(PathBuf),
    /// Nothing was recorded (no keyframe came): no file.
    Empty,
}

/// Writes one recording's file, on the recording's thread.
pub trait Writer: Send {
    /// Record was pressed at `at`, while the newest frame shown was presented at `pts`.
    fn pressed(&mut self, pts: Option<u64>, at: Instant);
    /// `Some` when it ends the recording.
    fn configure(&mut self, config: &CodecConfig) -> Option<End>;
    /// `Some` when the recording is over.
    fn frame(&mut self, frame: &Frame) -> Option<End>;
    /// Closes the file as of `now`; a failed recording leaves no file.
    fn finish(self: Box<Self>, now: Instant) -> Result<Recorded, String>;
}

enum Packet {
    Pressed(Option<u64>, Instant),
    Configure(CodecConfig),
    Frame(Frame),
}

/// The registry's side of a recording: forwards each packet to the recording's thread.
pub struct Recorder {
    packets: Mutex<Option<Sender<Packet>>>,
    /// The bytes of the frames sent and not written yet.
    queued: Arc<AtomicUsize>,
    max_queued: usize,
    behind: Arc<AtomicBool>,
}

impl Recorder {
    fn send(&self, packet: Packet, bytes: usize) {
        let mut packets = self.packets.lock_ok();
        let Some(sender) = packets.as_ref() else {
            return;
        };
        if self.queued.fetch_add(bytes, Ordering::Relaxed) + bytes > self.max_queued {
            self.behind.store(true, Ordering::Relaxed);
            packets.take();
            return;
        }
        let _ = sender.send(packet);
    }

    /// No more packets: the writer finishes its file.
    pub fn close(&self) {
        self.packets.lock_ok().take();
    }
}

impl RecordSink for Recorder {
    fn pressed(&self, pts: Option<u64>) {
        self.send(Packet::Pressed(pts, Instant::now()), 0);
    }

    fn configure(&self, config: &CodecConfig) {
        self.send(Packet::Configure(config.clone()), 0);
    }

    fn frame(&self, frame: &Frame) {
        self.send(Packet::Frame(frame.clone()), frame.data.len());
    }
}

/// A recording running on its own thread.
pub struct Recording {
    pub recorder: Arc<Recorder>,
    /// The first reason the writer gave to end (a new stream, the limit, a failure).
    pub ended: oneshot::Receiver<End>,
    /// The writer's [`Writer::finish`], once [`Recorder::close`] was called.
    pub finished: oneshot::Receiver<Result<Recorded, String>>,
}

/// Starts the thread that hands every packet to `writer`.
pub fn start(writer: Box<dyn Writer>) -> std::io::Result<Recording> {
    start_queueing(writer, MAX_QUEUED_BYTES)
}

fn start_queueing(mut writer: Box<dyn Writer>, max_queued: usize) -> std::io::Result<Recording> {
    let (packets, received) = mpsc::channel();
    let (end, ended) = oneshot::channel();
    let (done, finished) = oneshot::channel();
    let behind = Arc::new(AtomicBool::new(false));
    let queued = Arc::new(AtomicUsize::new(0));
    let fell_behind = behind.clone();
    let written = queued.clone();
    std::thread::Builder::new()
        .name("masaya-recording".to_owned())
        .spawn(move || {
            let mut end = Some(end);
            for packet in received {
                let ends = match packet {
                    Packet::Pressed(pts, at) => {
                        writer.pressed(pts, at);
                        None
                    }
                    Packet::Configure(config) => writer.configure(&config),
                    Packet::Frame(frame) => {
                        let ends = writer.frame(&frame);
                        written.fetch_sub(frame.data.len(), Ordering::Relaxed);
                        ends
                    }
                };
                if let Some(why) = ends
                    && let Some(end) = end.take()
                {
                    let _ = end.send(why);
                }
            }
            let finished = writer.finish(Instant::now());
            let result = if fell_behind.load(Ordering::Relaxed) {
                if let Some(end) = end.take() {
                    let _ = end.send(End::Failed);
                }
                if let Ok(Recorded::Saved(file)) = finished {
                    tempfiles::remove(&file);
                }
                Err("the recording fell behind the stream".to_owned())
            } else {
                finished
            };
            if let Err(Ok(Recorded::Saved(file))) = done.send(result) {
                tempfiles::remove(&file);
            }
        })?;
    Ok(Recording {
        recorder: Arc::new(Recorder {
            packets: Mutex::new(Some(packets)),
            queued,
            max_queued,
            behind,
        }),
        ended,
        finished,
    })
}

/// Recordings being saved after their window closed: quitting waits for them.
static SAVING: (Mutex<usize>, Condvar) = (Mutex::new(0), Condvar::new());

/// One recording counted in [`SAVING`] until this goes, even if its save panics.
struct Saving;

impl Saving {
    fn count(change: impl FnOnce(&mut usize)) {
        let (count, changed) = &SAVING;
        change(&mut count.lock_ok());
        changed.notify_all();
    }

    fn begin() -> Self {
        Self::count(|count| *count += 1);
        Self
    }
}

impl Drop for Saving {
    fn drop(&mut self) {
        Self::count(|count| *count -= 1);
    }
}

/// Runs `save` on a thread of its own, counted until it is done ([`wait_for_saves`]).
pub(crate) fn save_in_background(save: impl FnOnce() + Send + 'static) {
    let saving = Saving::begin();
    let spawned = std::thread::Builder::new()
        .name("masaya-recording-save".to_owned())
        .spawn(move || {
            let _saving = saving;
            save();
        });
    if let Err(error) = spawned {
        log::error!("recording: could not start saving: {error}");
    }
}

/// Waits, at most `timeout`, for the recordings being saved.
pub fn wait_for_saves(timeout: Duration) {
    let (count, changed) = &SAVING;
    let (count, waited) = changed
        .wait_timeout_while(count.lock_ok(), timeout, |count| *count > 0)
        .unwrap_or_else(PoisonError::into_inner);
    if waited.timed_out() {
        log::warn!("quitting with {} recording(s) still being saved", *count);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::frame;

    struct HeldAtTheFirstFrame {
        gate: Arc<(Mutex<bool>, Condvar)>,
    }

    impl Writer for HeldAtTheFirstFrame {
        fn pressed(&mut self, _pts: Option<u64>, _at: Instant) {}
        fn configure(&mut self, _config: &CodecConfig) -> Option<End> {
            None
        }
        fn frame(&mut self, _frame: &Frame) -> Option<End> {
            let (open, opened) = &*self.gate;
            let open = open.lock().unwrap();
            drop(opened.wait_while(open, |open| !*open).unwrap());
            None
        }
        fn finish(self: Box<Self>, _now: Instant) -> Result<Recorded, String> {
            Ok(Recorded::Empty)
        }
    }

    #[test]
    fn a_recording_that_falls_behind_fails_instead_of_piling_up_frames() {
        let gate = Arc::new((Mutex::new(false), Condvar::new()));
        let one_kib = 1024;
        let recording = start_queueing(
            Box::new(HeldAtTheFirstFrame { gate: gate.clone() }),
            2 * one_kib,
        )
        .unwrap();
        let kib_frame = frame(vec![0; one_kib], true, 0);
        for _ in 0..10 {
            recording.recorder.frame(&kib_frame);
        }
        *gate.0.lock().unwrap() = true;
        gate.1.notify_all();
        recording.recorder.close();
        assert_eq!(recording.ended.blocking_recv(), Ok(End::Failed));
        assert!(recording.finished.blocking_recv().unwrap().is_err());
    }

    #[test]
    fn quitting_waits_for_a_save_even_one_that_panicked() {
        let timeout = Duration::from_secs(5);
        let started = Instant::now();
        save_in_background(|| panic!("a save that breaks"));
        wait_for_saves(timeout);
        assert!(started.elapsed() < timeout);
    }
}
