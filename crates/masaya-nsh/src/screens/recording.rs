//! Recording a mirror (ports `useRecording.ts`): the record button starts and stops it, as an
//! MP4 or a GIF as the `recordingFormat` setting says, and the user picks where the file goes.
//! It also ends, and is saved the same way, when the phone rotates, at its size limit and when
//! the stream drops. A window that closes while recording saves it without asking, in the
//! folder last saved to (or the Desktop).

use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

use nsh_core::prelude::*;
use tokio::sync::oneshot;

use crate::i18n::{Key, t};
use crate::macos::frames::utc_offset;
use crate::macos::gif::GifWriter;
use crate::macos::mp4::Mp4Writer;
use crate::macos::recorder::{self, Recorded, Recorder, Writer, save_in_background, temp_path};
use crate::media::{End, Saved, stamp_now};
use crate::mirror::sink::{self, RecordSink};
use crate::screens::capture::ask_where;
use crate::settings::{RecordingFormat, SettingsHub};

/// How the toolbar's status line is told what happens.
#[derive(Clone)]
pub struct Status {
    /// A passing message.
    pub show: Rc<dyn Fn(&str)>,
    /// A message that stays until the next one.
    pub hold: Rc<dyn Fn(&str)>,
    /// No message.
    pub clear: Rc<dyn Fn()>,
}

type Finished = oneshot::Receiver<Result<Recorded, String>>;

/// What the status line says as a recording stops, before its file is saved.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StopStatus {
    /// Until the save is done.
    Hold(Key),
    Show(Key),
}

/// A GIF still has to be made; a video says when it hit the limit. A full GIF just ends, as it
/// did in Electron.
fn status_after_stop(saved: Saved, why: End) -> Option<StopStatus> {
    match (saved, why) {
        (Saved::Gif, _) => Some(StopStatus::Hold(Key::MakingGif)),
        (_, End::Limit) => Some(StopStatus::Show(Key::RecordingLimit)),
        _ => None,
    }
}

/// The recording running, fed by the session of `key`.
struct Active {
    id: u64,
    key: String,
    saved: Saved,
    recorder: Arc<Recorder>,
    /// Taken by the stop that saves it; still here when the window closes.
    finished: Option<Finished>,
}

impl Active {
    /// No more frames: the file closes, and this says where it is.
    fn close(&mut self) -> Option<Finished> {
        let recorder: Arc<dyn RecordSink> = self.recorder.clone();
        sink::registry().stop_recording(&self.key, &recorder);
        self.recorder.close();
        self.finished.take()
    }
}

impl Drop for Active {
    /// The window closed while recording: what was recorded is kept.
    fn drop(&mut self) {
        let Some(finished) = self.close() else {
            return;
        };
        let saved = self.saved;
        save_in_background(move || {
            let file = match finished.blocking_recv() {
                Ok(Ok(Recorded::Saved(file))) => file,
                Ok(Ok(Recorded::Empty)) => return,
                Ok(Err(error)) => return log::warn!("recording: not saved on close: {error}"),
                Err(_) => return log::warn!("recording: its thread ended without a file"),
            };
            let Some(folder) = default_folder() else {
                return log::warn!("recording: no folder to save it to on close");
            };
            let target = folder.join(saved.file_name(&stamp_now(utc_offset())));
            match move_file(&file, &target) {
                Ok(()) => log::info!("recording: saved as its window closed"),
                Err(error) => log::warn!("recording: not saved on close: {error}"),
            }
        });
    }
}

/// The folder last saved to, or the Desktop.
fn default_folder() -> Option<PathBuf> {
    let saved = SettingsHub::global()
        .with_settings(|settings| settings.save_directory.clone())
        .map(PathBuf::from)
        .filter(|folder| folder.is_dir());
    saved.or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join("Desktop")))
}

/// Moves `from` to `to`, copying when they are on different volumes.
fn move_file(from: &Path, to: &Path) -> std::io::Result<()> {
    if std::fs::rename(from, to).is_ok() {
        return Ok(());
    }
    std::fs::copy(from, to)?;
    std::fs::remove_file(from)
}

/// A window's recording (see the module docs).
#[derive(Clone)]
pub struct Recordings {
    active: Rc<RefCell<Option<Active>>>,
    on: Signal<bool>,
    next_id: Rc<Cell<u64>>,
    owner: Owner,
    status: Status,
}

impl Recordings {
    /// Under the current owner (call it while the screen's component runs).
    pub fn new(status: Status) -> Self {
        Self {
            active: Rc::default(),
            on: signal(false),
            next_id: Rc::default(),
            owner: Owner::current(),
            status,
        }
    }

    pub fn is_recording(&self) -> Signal<bool> {
        self.on
    }

    /// Stops the recording running, or starts one of the session of `key` as `format`.
    pub fn toggle(&self, key: Option<String>, format: RecordingFormat) {
        if self.active.borrow().is_some() {
            return self.stop(End::Stopped);
        }
        if let Some(key) = key {
            self.start(key, format);
        }
    }

    /// The session shown is `key` now (`None` while there is none): a recording of another one
    /// ends.
    pub fn follow_session(&self, key: Option<&str>) {
        let other = self
            .active
            .borrow()
            .as_ref()
            .is_some_and(|active| Some(active.key.as_str()) != key);
        if other {
            self.stop(End::Gone);
        }
    }

    fn start(&self, key: String, format: RecordingFormat) {
        let (saved, writer): (Saved, Box<dyn Writer>) = match format {
            RecordingFormat::Video => (Saved::Video, Box::new(Mp4Writer::new(temp_path("mp4")))),
            RecordingFormat::Gif => (Saved::Gif, Box::new(GifWriter::new(temp_path("gif")))),
        };
        let recording = match recorder::start(writer) {
            Ok(recording) => recording,
            Err(error) => {
                log::error!("recording: could not start: {error}");
                return (self.status.show)(t(Key::RecordingSaveFailed));
            }
        };
        let recorder::Recording {
            recorder,
            ended,
            finished,
        } = recording;
        if sink::registry().record(&key, recorder.clone()).is_err() {
            log::warn!("recording: the session ended before it started");
            recorder.close();
            return;
        }
        let id = self.next_id.get() + 1;
        self.next_id.set(id);
        *self.active.borrow_mut() = Some(Active {
            id,
            key,
            saved,
            recorder,
            finished: Some(finished),
        });
        self.on.set(true);
        (self.status.hold)(t(Key::Recording));
        let this = self.clone();
        self.owner.run(|| {
            spawn(async move {
                if let Ok(why) = ended.await {
                    this.stop_if(id, why);
                }
            })
        });
    }

    fn stop_if(&self, id: u64, why: End) {
        let current = self
            .active
            .borrow()
            .as_ref()
            .is_some_and(|active| active.id == id);
        if current {
            self.stop(why);
        }
    }

    /// Ends the recording running for `why`, and saves it where the user says.
    fn stop(&self, why: End) {
        let Some(mut active) = self.active.borrow_mut().take() else {
            return;
        };
        let finished = active.close();
        let saved = active.saved;
        self.on.set(false);
        if why == End::Failed {
            log::warn!("recording: ended by a failure");
        }
        match status_after_stop(saved, why) {
            Some(StopStatus::Hold(key)) => (self.status.hold)(t(key)),
            Some(StopStatus::Show(key)) => (self.status.show)(t(key)),
            None => {}
        }
        let Some(finished) = finished else { return };
        let this = self.clone();
        self.owner.run(|| {
            spawn(async move {
                match finished.await {
                    Ok(Ok(Recorded::Saved(file))) => this.save(file, saved).await,
                    Ok(Ok(Recorded::Empty)) => (this.status.show)(t(Key::RecordingEmpty)),
                    Ok(Err(error)) => {
                        log::warn!("recording: could not be closed: {error}");
                        (this.status.show)(t(Key::RecordingSaveFailed));
                    }
                    Err(_) => {
                        log::error!("recording: its thread ended without a file");
                        (this.status.show)(t(Key::RecordingSaveFailed));
                    }
                }
            })
        });
    }

    /// Asks where the recorded `file` goes and moves it there; cancelling drops it quietly.
    async fn save(&self, file: PathBuf, saved: Saved) {
        let Some(target) = ask_where(saved, Key::SaveRecordingTitle).await else {
            drop(blocking(move || std::fs::remove_file(file)));
            return (self.status.clear)();
        };
        let message = match blocking(move || move_file(&file, &target)).await {
            Ok(Ok(())) if saved == Saved::Gif => Key::GifSaved,
            Ok(Ok(())) => Key::VideoSaved,
            Ok(Err(error)) => {
                log::warn!("recording: could not be saved: {error}");
                Key::RecordingSaveFailed
            }
            Err(error) => {
                log::error!("recording: the save task failed: {error}");
                Key::RecordingSaveFailed
            }
        };
        (self.status.show)(t(message));
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;
    use std::time::Duration;

    use nsh_base::button;
    use nsh_engine::{EngineConfig, Root};
    use nsh_testing::Headless;

    use super::*;
    use crate::macos::frames::tests::{PPS, SPS, annexb, keyframe};
    use crate::settings::test_dir::TempDir;

    static SHOWN: Mutex<Vec<String>> = Mutex::new(Vec::new());
    static KEY: Mutex<String> = Mutex::new(String::new());
    static FORMAT: Mutex<RecordingFormat> = Mutex::new(RecordingFormat::Video);
    static START: Mutex<()> = Mutex::new(());
    const RECORD: &str = "Grabar (prueba)";
    const DROP_STREAM: &str = "Cortar (prueba)";
    const CLOSE: &str = "Cerrar (prueba)";

    #[component]
    fn TestScreen() -> impl IntoElement {
        let open = signal(true);
        view()
            .child(when(
                move || open.get(),
                move || {
                    let shown = |message: &str| SHOWN.lock().unwrap().push(message.to_owned());
                    let recordings = Recordings::new(Status {
                        show: Rc::new(shown),
                        hold: Rc::new(shown),
                        clear: Rc::new(|| {}),
                    });
                    let (dropped, recording) = (recordings.clone(), recordings.is_recording());
                    view()
                        .child(text(move || format!("grabando {}", recording.get())))
                        .child(
                            button()
                                .on_press(move || {
                                    let key = KEY.lock().unwrap().clone();
                                    recordings.toggle(Some(key), *FORMAT.lock().unwrap())
                                })
                                .child(text(RECORD)),
                        )
                        .child(
                            button()
                                .on_press(move || dropped.follow_session(None))
                                .child(text(DROP_STREAM)),
                        )
                },
            ))
            .child(
                button()
                    .on_press(move || open.set(false))
                    .child(text(CLOSE)),
            )
    }

    fn start(key: &str) -> (Headless, std::sync::MutexGuard<'static, ()>) {
        let started = start_without_frames(key);
        sink::registry().frame(key, keyframe(0));
        started
    }

    fn start_without_frames(key: &str) -> (Headless, std::sync::MutexGuard<'static, ()>) {
        let guard = START
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        SHOWN.lock().unwrap().clear();
        *KEY.lock().unwrap() = key.to_owned();
        *FORMAT.lock().unwrap() = RecordingFormat::Video;
        sink::registry().open(key);
        sink::registry().configure(key, &annexb(&[SPS, PPS]));
        let mut app = Headless::start(EngineConfig::new(Root::of::<TestScreen>())).unwrap();
        app.wait_for(RECORD).unwrap();
        (app, guard)
    }

    fn pump_frames_after_the_start(key: &str) {
        for index in 1..=5 {
            sink::registry().frame(key, keyframe(index * 33_333));
        }
    }

    fn wait_for_status(app: &mut Headless, expected: &str) {
        for _ in 0..300 {
            if SHOWN.lock().unwrap().iter().any(|shown| shown == expected) {
                return;
            }
            app.idle(Duration::from_millis(10)).unwrap();
        }
        panic!("never shown: {expected}; shown {:?}", SHOWN.lock().unwrap());
    }

    fn is_mp4(path: &Path) -> bool {
        std::fs::read(path).is_ok_and(|bytes| bytes.len() > 8 && &bytes[4..8] == b"ftyp")
    }

    #[test]
    fn a_stopped_recording_is_saved_where_the_user_says() {
        let (mut app, _guard) = start("recording-test#stop");
        let dir = TempDir::new("recording");
        let target = dir.path().join("mine.mp4");
        app.on_pick_save_path(Some(target.clone())).unwrap();
        app.press(RECORD).unwrap();
        app.wait_for("grabando true").unwrap();
        assert!(
            SHOWN
                .lock()
                .unwrap()
                .contains(&t(Key::Recording).to_owned())
        );
        pump_frames_after_the_start("recording-test#stop");
        app.press(RECORD).unwrap();
        wait_for_status(&mut app, t(Key::VideoSaved));
        assert!(is_mp4(&target));
        app.wait_for("grabando false").unwrap();
    }

    #[test]
    fn a_gif_is_made_then_saved() {
        let (mut app, _guard) = start("recording-test#gif");
        *FORMAT.lock().unwrap() = RecordingFormat::Gif;
        let dir = TempDir::new("recording");
        let target = dir.path().join("mine.gif");
        app.on_pick_save_path(Some(target.clone())).unwrap();
        app.press(RECORD).unwrap();
        app.wait_for("grabando true").unwrap();
        pump_frames_after_the_start("recording-test#gif");
        app.press(RECORD).unwrap();
        wait_for_status(&mut app, t(Key::GifSaved));
        let shown = SHOWN.lock().unwrap().clone();
        let making = shown.iter().position(|shown| shown == t(Key::MakingGif));
        let saved = shown.iter().position(|shown| shown == t(Key::GifSaved));
        assert!(making.is_some() && making < saved, "{shown:?}");
        assert!(std::fs::read(&target).unwrap().starts_with(b"GIF8"));
    }

    #[test]
    fn a_still_screen_records_what_it_showed_at_the_press() {
        let (mut app, _guard) = start("recording-test#still");
        let dir = TempDir::new("recording");
        let target = dir.path().join("still.mp4");
        app.on_pick_save_path(Some(target.clone())).unwrap();
        app.press(RECORD).unwrap();
        app.wait_for("grabando true").unwrap();
        app.idle(Duration::from_millis(100)).unwrap();
        app.press(RECORD).unwrap();
        wait_for_status(&mut app, t(Key::VideoSaved));
        assert!(is_mp4(&target));
    }

    #[test]
    fn a_recording_of_a_stream_that_never_showed_a_frame_says_so_and_saves_nothing() {
        let (mut app, _guard) = start_without_frames("recording-test#empty");
        *FORMAT.lock().unwrap() = RecordingFormat::Gif;
        let dir = TempDir::new("recording");
        app.on_pick_save_path(Some(dir.path().join("never.gif")))
            .unwrap();
        app.press(RECORD).unwrap();
        app.wait_for("grabando true").unwrap();
        app.press(RECORD).unwrap();
        wait_for_status(&mut app, t(Key::RecordingEmpty));
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
    }

    #[test]
    fn a_gif_is_being_made_and_a_full_video_says_so_when_they_stop() {
        use StopStatus::{Hold, Show};
        for why in [End::Stopped, End::Limit, End::NewStream] {
            assert_eq!(
                status_after_stop(Saved::Gif, why),
                Some(Hold(Key::MakingGif))
            );
        }
        assert_eq!(
            status_after_stop(Saved::Video, End::Limit),
            Some(Show(Key::RecordingLimit))
        );
        assert_eq!(status_after_stop(Saved::Video, End::Stopped), None);
    }

    #[test]
    fn the_stream_dropping_ends_the_recording_and_saves_it() {
        let (mut app, _guard) = start("recording-test#drop");
        let dir = TempDir::new("recording");
        let target = dir.path().join("dropped.mp4");
        app.on_pick_save_path(Some(target.clone())).unwrap();
        app.press(RECORD).unwrap();
        pump_frames_after_the_start("recording-test#drop");
        app.press(DROP_STREAM).unwrap();
        wait_for_status(&mut app, t(Key::VideoSaved));
        assert!(is_mp4(&target));
    }

    #[test]
    fn a_window_closed_while_recording_saves_it_in_the_last_folder() {
        let (mut app, _guard) = start("recording-test#close");
        let dir = TempDir::new("recording");
        let folder = dir.path().to_string_lossy().into_owned();
        SettingsHub::global().update(|settings| settings.save_directory = Some(folder));
        app.press(RECORD).unwrap();
        app.wait_for("grabando true").unwrap();
        pump_frames_after_the_start("recording-test#close");
        app.press(CLOSE).unwrap();
        app.wait_for_gone("grabando", Duration::from_secs(5))
            .unwrap();
        recorder::wait_for_saves(Duration::from_secs(10));
        let saved: Vec<PathBuf> = std::fs::read_dir(dir.path())
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .collect();
        assert_eq!(saved.len(), 1, "{saved:?}");
        let name = saved[0].file_name().unwrap().to_string_lossy().into_owned();
        assert!(
            name.starts_with("grabacion_") && name.ends_with(".mp4"),
            "{name}"
        );
        assert!(is_mp4(&saved[0]));
    }
}
