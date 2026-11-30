//! Recording a mirror: the record button starts and stops it, as an MP4 or a GIF as the `recordingFormat` setting says, and the user picks where the file goes.
//! It also ends, and is saved the same way, when the phone rotates, at its size limit and when
//! the stream drops. A window that closes while recording saves it without asking, in the
//! folder last saved to (or the Desktop).

use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

use nsh_core::prelude::*;
use tokio::sync::oneshot;

use crate::i18n::{Key, t};
use crate::macos::frames::utc_offset;
use crate::macos::gif::GifWriter;
use crate::macos::mp4::Mp4Writer;
use crate::macos::recorder::{self, Recorded, Recorder, Writer, save_in_background};
use crate::media::{End, Saved, stamp_now};
use crate::mirror::sink::{self, RecordSink, SessionKey};
use crate::screens::capture::ask_where;
use crate::screens::overlays::StatusLine;
use crate::settings::{RecordingFormat, SettingsHub};
use crate::tempfiles::{TempFile, TempKind, move_into, move_to};

type Finished = oneshot::Receiver<Result<Recorded, String>>;

/// What the status line says as a recording stops, before its file is saved.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StopStatus {
    /// Until the save is done.
    Hold(Key),
    Show(Key),
}

/// A GIF still has to be made; a video says when it hit the limit. A full GIF just ends.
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
    key: SessionKey,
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
                Ok(Ok(Recorded::Saved(file))) => TempFile::new(file),
                Ok(Ok(Recorded::Empty)) => return,
                Ok(Err(error)) => return log::warn!("recording: not saved on close: {error}"),
                Err(_) => return log::warn!("recording: its thread ended without a file"),
            };
            let Some(folder) = default_folder() else {
                return log::warn!("recording: no folder to save it to on close");
            };
            let name = saved.file_name(&stamp_now(utc_offset()));
            match move_into(file.path(), &folder, &name) {
                Ok(_) => log::info!("recording: saved as its window closed"),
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

/// A window's recording (see the module docs).
#[derive(Clone)]
pub(crate) struct Recordings {
    active: Rc<RefCell<Option<Active>>>,
    on: Signal<bool>,
    next_id: Rc<Cell<u64>>,
    owner: Owner,
    status: StatusLine,
}

impl Recordings {
    /// Under the current owner (call it while the screen's component runs).
    pub(crate) fn new(status: StatusLine) -> Self {
        Self {
            active: Rc::default(),
            on: signal(false),
            next_id: Rc::default(),
            owner: Owner::current(),
            status,
        }
    }

    pub(crate) fn is_recording(&self) -> Signal<bool> {
        self.on
    }

    /// Stops the recording running, or starts one of the session of `key` as `format`.
    pub(crate) fn toggle(&self, key: Option<SessionKey>, format: RecordingFormat) {
        if self.active.borrow().is_some() {
            return self.stop(End::Stopped);
        }
        if let Some(key) = key {
            self.start(key, format);
        }
    }

    /// The session shown is `key` now (`None` while there is none): a recording of another one
    /// ends.
    pub(crate) fn follow_session(&self, key: Option<&SessionKey>) {
        let other = self
            .active
            .borrow()
            .as_ref()
            .is_some_and(|active| Some(&active.key) != key);
        if other {
            self.stop(End::Gone);
        }
    }

    fn start(&self, key: SessionKey, format: RecordingFormat) {
        let (saved, writer): (Saved, Box<dyn Writer>) = match format {
            RecordingFormat::Video => (
                Saved::Video,
                Box::new(Mp4Writer::new(TempKind::Recording.path("mp4"))),
            ),
            RecordingFormat::Gif => (
                Saved::Gif,
                Box::new(GifWriter::new(TempKind::Recording.path("gif"))),
            ),
        };
        let recording = match recorder::start(writer) {
            Ok(recording) => recording,
            Err(error) => {
                log::error!("recording: could not start: {error}");
                return self.status.show(t(Key::RecordingSaveFailed));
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
        self.status.hold(t(Key::Recording));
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
            Some(StopStatus::Hold(key)) => self.status.hold(t(key)),
            Some(StopStatus::Show(key)) => self.status.show(t(key)),
            None => {}
        }
        let Some(finished) = finished else { return };
        let this = self.clone();
        self.owner.run(|| {
            spawn(async move {
                match finished.await {
                    Ok(Ok(Recorded::Saved(file))) => this.save(TempFile::new(file), saved).await,
                    Ok(Ok(Recorded::Empty)) => this.status.show(t(Key::RecordingEmpty)),
                    Ok(Err(error)) => {
                        log::warn!("recording: could not be closed: {error}");
                        this.status.show(t(Key::RecordingSaveFailed));
                    }
                    Err(_) => {
                        log::error!("recording: its thread ended without a file");
                        this.status.show(t(Key::RecordingSaveFailed));
                    }
                }
            })
        });
    }

    /// Asks where the recorded `file` goes and moves it there; cancelling (or the window
    /// closing meanwhile) drops it quietly.
    async fn save(&self, file: TempFile, saved: Saved) {
        let Some(target) = ask_where(saved, Key::SaveRecordingTitle).await else {
            drop(blocking(move || drop(file)));
            return self.status.clear();
        };
        let message = match blocking(move || move_to(file.path(), &target)).await {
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
        self.status.show(t(message));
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
    use crate::screens::test_support::{
        one_at_a_time, recorded_status, shown, wait_for_status, wait_until,
    };
    use crate::settings::test_dir::TempDir;
    use crate::test_support::{PPS, SPS, h264, keyframe};

    static KEY: Mutex<Option<SessionKey>> = Mutex::new(None);
    static FORMAT: Mutex<RecordingFormat> = Mutex::new(RecordingFormat::Video);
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
                    let recordings = Recordings::new(recorded_status());
                    let (dropped, recording) = (recordings.clone(), recordings.is_recording());
                    view()
                        .child(text(move || format!("grabando {}", recording.get())))
                        .child(
                            button()
                                .on_press(move || {
                                    let key = KEY.lock().unwrap().clone();
                                    recordings.toggle(key, *FORMAT.lock().unwrap())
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

    fn start(
        serial: &str,
        format: RecordingFormat,
    ) -> (Headless, std::sync::MutexGuard<'static, ()>) {
        let started = start_without_frames(serial, format);
        sink::registry().frame(&test_key(), keyframe(0));
        started
    }

    /// The key of the session the test screen records.
    fn test_key() -> SessionKey {
        KEY.lock().unwrap().clone().expect("a test started")
    }

    fn start_without_frames(
        serial: &str,
        format: RecordingFormat,
    ) -> (Headless, std::sync::MutexGuard<'static, ()>) {
        let guard = one_at_a_time();
        let key = sink::new_key(serial);
        sink::registry().open(&key);
        sink::registry().configure(&key, &h264(&[SPS, PPS]));
        *KEY.lock().unwrap() = Some(key);
        *FORMAT.lock().unwrap() = format;
        let mut app = Headless::start(EngineConfig::new(Root::of::<TestScreen>())).unwrap();
        app.wait_for(RECORD).unwrap();
        (app, guard)
    }

    fn pump_frames_after_the_start() {
        let key = test_key();
        for index in 1..=5 {
            sink::registry().frame(&key, keyframe(index * 33_333));
        }
    }

    fn is_mp4(path: &std::path::Path) -> bool {
        std::fs::read(path).is_ok_and(|bytes| bytes.len() > 8 && &bytes[4..8] == b"ftyp")
    }

    #[test]
    fn a_stopped_recording_is_saved_where_the_user_says_even_of_a_still_screen() {
        let (mut app, _guard) = start("recording-test-stop", RecordingFormat::Video);
        let dir = TempDir::new("recording");
        let moving = dir.path().join("moving.mp4");
        app.on_pick_save_path(Some(moving.clone())).unwrap();
        app.press(RECORD).unwrap();
        app.wait_for("grabando true").unwrap();
        assert!(shown().contains(&t(Key::Recording).to_owned()));
        pump_frames_after_the_start();
        app.press(RECORD).unwrap();
        wait_for_status(&mut app, t(Key::VideoSaved));
        assert!(is_mp4(&moving));
        app.wait_for("grabando false").unwrap();

        let still = dir.path().join("still.mp4");
        app.on_pick_save_path(Some(still.clone())).unwrap();
        app.press(RECORD).unwrap();
        app.wait_for("grabando true").unwrap();
        app.idle(Duration::from_millis(100)).unwrap();
        app.press(RECORD).unwrap();
        app.wait_for("grabando false").unwrap();
        assert!(wait_until(&mut app, |_| is_mp4(&still)));
    }

    #[test]
    fn a_gif_is_made_then_saved() {
        let (mut app, _guard) = start("recording-test-gif", RecordingFormat::Gif);
        let dir = TempDir::new("recording");
        let target = dir.path().join("mine.gif");
        app.on_pick_save_path(Some(target.clone())).unwrap();
        app.press(RECORD).unwrap();
        app.wait_for("grabando true").unwrap();
        pump_frames_after_the_start();
        app.press(RECORD).unwrap();
        wait_for_status(&mut app, t(Key::GifSaved));
        let shown = shown();
        let making = shown.iter().position(|shown| shown == t(Key::MakingGif));
        let saved = shown.iter().position(|shown| shown == t(Key::GifSaved));
        assert!(making.is_some() && making < saved, "{shown:?}");
        assert!(std::fs::read(&target).unwrap().starts_with(b"GIF8"));
    }

    #[test]
    fn a_recording_of_a_stream_that_never_showed_a_frame_says_so_and_saves_nothing() {
        let (mut app, _guard) = start_without_frames("recording-test-empty", RecordingFormat::Gif);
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
        let (mut app, _guard) = start("recording-test-drop", RecordingFormat::Video);
        let dir = TempDir::new("recording");
        let target = dir.path().join("dropped.mp4");
        app.on_pick_save_path(Some(target.clone())).unwrap();
        app.press(RECORD).unwrap();
        pump_frames_after_the_start();
        app.press(DROP_STREAM).unwrap();
        wait_for_status(&mut app, t(Key::VideoSaved));
        assert!(is_mp4(&target));
    }

    #[test]
    fn a_window_closed_while_recording_saves_it_in_the_last_folder() {
        let (mut app, _guard) = start("recording-test-close", RecordingFormat::Video);
        let dir = TempDir::new("recording");
        let folder = dir.path().to_string_lossy().into_owned();
        SettingsHub::global().update(|settings| settings.save_directory = Some(folder));
        app.press(RECORD).unwrap();
        app.wait_for("grabando true").unwrap();
        pump_frames_after_the_start();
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
