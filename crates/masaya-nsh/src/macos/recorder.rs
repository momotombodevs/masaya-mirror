//! A recording's packets, written on a thread of its own: the pump hands them to a
//! [`Recorder`] (a sink of the registry) and goes on with the video at once, so writing or
//! decoding never delays what the mirror shows.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, SyncSender, TrySendError};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use tokio::sync::oneshot;

use crate::media::End;
use crate::mirror::gop::Frame;
use crate::mirror::sink::RecordSink;

/// Packets waiting for the recording's thread at most: past them it fell behind (a slow disk)
/// and the recording fails rather than holding the stream in memory.
const MAX_QUEUED: usize = 4096;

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
    fn configure(&mut self, config: &[u8]) -> Option<End>;
    /// `Some` when the recording is over.
    fn frame(&mut self, frame: &Frame) -> Option<End>;
    /// Closes the file as of `now`; a failed recording leaves no file.
    fn finish(self: Box<Self>, now: Instant) -> Result<Recorded, String>;
}

enum Packet {
    Pressed(Option<u64>, Instant),
    Configure(Vec<u8>),
    Frame(Frame),
}

/// The registry's side of a recording: forwards each packet to the recording's thread.
pub struct Recorder {
    packets: Mutex<Option<SyncSender<Packet>>>,
    behind: Arc<AtomicBool>,
}

impl Recorder {
    fn send(&self, packet: Packet) {
        let mut packets = self
            .packets
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(sender) = packets.as_ref()
            && let Err(TrySendError::Full(_)) = sender.try_send(packet)
        {
            self.behind.store(true, Ordering::Relaxed);
            packets.take();
        }
    }

    /// No more packets: the writer finishes its file.
    pub fn close(&self) {
        self.packets
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .take();
    }
}

impl RecordSink for Recorder {
    fn pressed(&self, pts: Option<u64>) {
        self.send(Packet::Pressed(pts, Instant::now()));
    }

    fn configure(&self, config: &[u8]) {
        self.send(Packet::Configure(config.to_vec()));
    }

    fn frame(&self, frame: &Frame) {
        self.send(Packet::Frame(frame.clone()));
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
    start_queueing(writer, MAX_QUEUED)
}

fn start_queueing(mut writer: Box<dyn Writer>, queued: usize) -> std::io::Result<Recording> {
    let (packets, received) = mpsc::sync_channel(queued);
    let (end, ended) = oneshot::channel();
    let (done, finished) = oneshot::channel();
    let behind = Arc::new(AtomicBool::new(false));
    let fell_behind = behind.clone();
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
                    Packet::Frame(frame) => writer.frame(&frame),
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
                    let _ = std::fs::remove_file(file);
                }
                Err("the recording fell behind the stream".to_owned())
            } else {
                finished
            };
            let _ = done.send(result);
        })?;
    Ok(Recording {
        recorder: Arc::new(Recorder {
            packets: Mutex::new(Some(packets)),
            behind,
        }),
        ended,
        finished,
    })
}

/// Recordings being saved after their window closed: quitting waits for them.
static SAVING: (Mutex<usize>, Condvar) = (Mutex::new(0), Condvar::new());

/// Runs `save` on a thread of its own, counted until it is done ([`wait_for_saves`]).
pub fn save_in_background(save: impl FnOnce() + Send + 'static) {
    fn count_saving(change: impl FnOnce(&mut usize)) {
        let (count, changed) = &SAVING;
        change(
            &mut count
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner()),
        );
        changed.notify_all();
    }
    count_saving(|count| *count += 1);
    let spawned = std::thread::Builder::new()
        .name("masaya-recording-save".to_owned())
        .spawn(move || {
            save();
            count_saving(|count| *count -= 1);
        });
    if let Err(error) = spawned {
        log::error!("recording: could not start saving: {error}");
        count_saving(|count| *count -= 1);
    }
}

/// Waits, at most `timeout`, for the recordings being saved.
pub fn wait_for_saves(timeout: Duration) {
    let (count, changed) = &SAVING;
    let count = count
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let (count, waited) = changed
        .wait_timeout_while(count, timeout, |count| *count > 0)
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if waited.timed_out() {
        log::warn!("quitting with {} recording(s) still being saved", *count);
    }
}

/// A file in the temporary folder for a recording, named so no two recordings share one.
pub fn temp_path(extension: &str) -> PathBuf {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    std::env::temp_dir().join(format!(
        "masaya-recording-{}-{}.{extension}",
        std::process::id(),
        NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Takes every packet, and holds the thread on the first frame until told to go on.
    struct Slow {
        gate: Arc<(Mutex<bool>, Condvar)>,
    }

    impl Writer for Slow {
        fn pressed(&mut self, _pts: Option<u64>, _at: Instant) {}
        fn configure(&mut self, _config: &[u8]) -> Option<End> {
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
        let recording = start_queueing(Box::new(Slow { gate: gate.clone() }), 2).unwrap();
        let frame = Frame {
            data: vec![0].into(),
            keyframe: true,
            pts: 0,
        };
        for _ in 0..10 {
            recording.recorder.frame(&frame);
        }
        *gate.0.lock().unwrap() = true;
        gate.1.notify_all();
        recording.recorder.close();
        assert_eq!(recording.ended.blocking_recv(), Ok(End::Failed));
        assert!(recording.finished.blocking_recv().unwrap().is_err());
    }
}
