//! A recording's packets, written on a thread of its own: the pump hands them to a
//! [`Recorder`] (a sink of the registry) and goes on with the video at once, so writing or
//! decoding never delays what the mirror shows.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, SyncSender, TrySendError};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use tokio::sync::oneshot;

use crate::media::{End, free_name, is_stale_temp};
use crate::mirror::codec::CodecConfig;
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

    fn configure(&self, config: &CodecConfig) {
        self.send(Packet::Configure(config.clone()));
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
            if let Err(Ok(Recorded::Saved(file))) = done.send(result) {
                remove(&file);
            }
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

/// A file removed when this goes, unless it was moved away first: a recording the user did not
/// keep (cancelled, failed, or its window closed while asking where) leaves nothing behind.
#[derive(Debug)]
pub struct TempFile(PathBuf);

impl TempFile {
    pub fn new(path: PathBuf) -> Self {
        Self(path)
    }

    pub fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempFile {
    fn drop(&mut self) {
        remove(&self.0);
    }
}

fn remove(path: &Path) {
    if let Err(error) = std::fs::remove_file(path)
        && error.kind() != io::ErrorKind::NotFound
    {
        log::warn!("could not remove a temporary file: {error}");
    }
}

/// A copy of `file` in `folder` under a hidden name, so a copy across volumes never leaves a
/// half-written file under the name the user sees.
fn stage(file: &Path, folder: &Path) -> io::Result<TempFile> {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let staged = TempFile::new(folder.join(format!(
        ".masaya-partial-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    )));
    std::fs::copy(file, staged.path())?;
    Ok(staged)
}

/// Moves `file` into `folder` as `name`, or `name_2`, `name_3`… when taken: no file there is
/// ever replaced, even by another save in the same second. Where it went.
pub fn move_into(file: &Path, folder: &Path, name: &str) -> io::Result<PathBuf> {
    let mut staged: Option<TempFile> = None;
    loop {
        let target = folder.join(free_name(name, |taken| folder.join(taken).exists()));
        let source = staged.as_ref().map_or(file, TempFile::path);
        match std::fs::hard_link(source, &target) {
            Ok(()) => {
                remove(file);
                return Ok(target);
            }
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(_) if staged.is_none() => staged = Some(stage(file, folder)?),
            Err(error) => return Err(error),
        }
    }
}

/// Moves `file` to `target`, which the user picked in the save dialog and agreed to replace.
pub fn move_to(file: &Path, target: &Path) -> io::Result<()> {
    if std::fs::rename(file, target).is_ok() {
        return Ok(());
    }
    let folder = target.parent().unwrap_or(Path::new("."));
    let staged = stage(file, folder)?;
    std::fs::rename(staged.path(), target)?;
    remove(file);
    Ok(())
}

/// Removes the temporary files other runs left behind ([`is_stale_temp`]).
pub fn sweep_stale_files() {
    let Ok(entries) = std::fs::read_dir(std::env::temp_dir()) else {
        return;
    };
    let ours = std::process::id();
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let age = entry
            .metadata()
            .and_then(|metadata| metadata.modified())
            .ok()
            .and_then(|modified| modified.elapsed().ok());
        if let Some(age) = age
            && is_stale_temp(&name, ours, age)
        {
            remove(&entry.path());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::test_dir::TempDir;

    #[test]
    fn saves_into_a_folder_never_replace_a_file() {
        let dir = TempDir::new("move-into");
        let mut saved = Vec::new();
        for content in ["one", "two"] {
            let file = dir.path().join(format!("recording-{content}.tmp"));
            std::fs::write(&file, content).unwrap();
            saved.push(move_into(&file, dir.path(), "grabacion_same-second.mp4").unwrap());
            assert!(!file.exists());
        }
        assert_eq!(
            saved,
            [
                dir.path().join("grabacion_same-second.mp4"),
                dir.path().join("grabacion_same-second_2.mp4")
            ]
        );
        assert_eq!(std::fs::read_to_string(&saved[0]).unwrap(), "one");
        assert_eq!(std::fs::read_to_string(&saved[1]).unwrap(), "two");
    }

    #[test]
    fn a_save_where_the_user_said_replaces_and_leaves_no_temporary_file() {
        let dir = TempDir::new("move-to");
        let file = dir.path().join("recording.tmp");
        let target = dir.path().join("mine.mp4");
        std::fs::write(&file, "new").unwrap();
        std::fs::write(&target, "old").unwrap();
        move_to(&file, &target).unwrap();
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "new");
        assert!(!file.exists());
    }

    #[test]
    fn a_temporary_file_goes_with_its_guard() {
        let dir = TempDir::new("temp-file");
        let path = dir.path().join("recording.tmp");
        std::fs::write(&path, "x").unwrap();
        drop(TempFile::new(path.clone()));
        assert!(!path.exists());
    }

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
        let recording =
            start_queueing(Box::new(HeldAtTheFirstFrame { gate: gate.clone() }), 2).unwrap();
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
