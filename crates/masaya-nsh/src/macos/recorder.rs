//! A recording's packets, written on a thread of its own: the pump hands them to a
//! [`Recorder`] (a sink of the registry) and goes on with the video at once, so writing or
//! decoding never delays what the mirror shows.

use std::path::PathBuf;
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

use tokio::sync::oneshot;

use crate::media::End;
use crate::mirror::gop::Frame;
use crate::mirror::sink::FrameSink;

/// Writes one recording's file, on the recording's thread.
pub trait Writer: Send {
    /// A codec configuration arrived; `Some` when it ends the recording.
    fn configure(&mut self, config: &[u8]) -> Option<End>;
    /// A frame arrived; `Some` when the recording is over.
    fn frame(&mut self, frame: &Frame) -> Option<End>;
    /// Closes the file: where it is, `None` when nothing was recorded, or why it failed.
    fn finish(self: Box<Self>) -> Result<Option<PathBuf>, String>;
}

enum Packet {
    Configure(Vec<u8>),
    Frame(Frame),
}

/// The registry's side of a recording: forwards each packet to the recording's thread.
pub struct Recorder {
    packets: Mutex<Option<Sender<Packet>>>,
}

impl Recorder {
    fn send(&self, packet: Packet) {
        let packets = self
            .packets
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(packets) = packets.as_ref() {
            let _ = packets.send(packet);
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

impl FrameSink for Recorder {
    fn configure(&self, config: &[u8]) {
        self.send(Packet::Configure(config.to_vec()));
    }

    fn frame(&self, data: &[u8], keyframe: bool, pts: u64) {
        self.send(Packet::Frame(Frame {
            data: data.into(),
            keyframe,
            pts,
        }));
    }
}

/// A recording running on its own thread.
pub struct Recording {
    pub recorder: Arc<Recorder>,
    /// The first reason the writer gave to end (a new stream, the limit, a failure).
    pub ended: oneshot::Receiver<End>,
    /// The writer's [`Writer::finish`], once [`Recorder::close`] was called.
    pub finished: oneshot::Receiver<Result<Option<PathBuf>, String>>,
}

/// Starts the thread that hands every packet to `writer`.
pub fn start(mut writer: Box<dyn Writer>) -> std::io::Result<Recording> {
    let (packets, received) = mpsc::channel();
    let (end, ended) = oneshot::channel();
    let (done, finished) = oneshot::channel();
    std::thread::Builder::new()
        .name("masaya-recording".to_owned())
        .spawn(move || {
            let mut end = Some(end);
            for packet in received {
                let ends = match packet {
                    Packet::Configure(config) => writer.configure(&config),
                    Packet::Frame(frame) => writer.frame(&frame),
                };
                if let Some(why) = ends
                    && let Some(end) = end.take()
                {
                    let _ = end.send(why);
                }
            }
            let _ = done.send(writer.finish());
        })?;
    Ok(Recording {
        recorder: Arc::new(Recorder {
            packets: Mutex::new(Some(packets)),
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
