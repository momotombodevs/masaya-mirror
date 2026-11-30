//! Screenshots of a mirror (ports `useCapture.ts` and `CapturePreviewDialog.tsx`): a PNG of the
//! video at the stream's size, without the click circles, then copied, saved or previewed as the
//! `captureAction` setting says. The preview closes only once a copy or a save went through.
//!
//! [`ask_where`] is the save dialog recordings use too.

use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

use nsh_base::{button, theme};
use nsh_core::file_dialog::{FileFilter, SaveDialog};
use nsh_core::prelude::*;

use crate::i18n::{Key, t};
use crate::macos::frames::{self, ScreenshotError};
use crate::macos::recorder::TempFile;
use crate::media::{Saved, stamp_now};
use crate::mirror::sink;
use crate::settings::{CaptureAction, SettingsHub};

/// A screenshot taken: its PNG, and a copy on disk the preview shows.
#[derive(Clone)]
struct Shot {
    png: Arc<Vec<u8>>,
    file: Option<Arc<TempFile>>,
}

impl PartialEq for Shot {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.png, &other.png)
    }
}

/// A window's screenshots: what is previewed, and whether a copy or save is running.
#[derive(Clone)]
pub struct Captures {
    preview: Signal<Option<Shot>>,
    busy: Signal<bool>,
    owner: Owner,
    show_status: Rc<dyn Fn(&str)>,
}

impl Captures {
    /// Under the current owner (call it while the screen's component runs); `show_status` shows
    /// a passing message in the toolbar.
    pub fn new(show_status: Rc<dyn Fn(&str)>) -> Self {
        Self {
            preview: signal(None),
            busy: signal(false),
            owner: Owner::current(),
            show_status,
        }
    }

    /// Whether a screenshot is previewed: the video takes no input meanwhile.
    pub fn previewing(&self) -> Memo<bool> {
        let preview = self.preview;
        computed(move || preview.with(Option::is_some))
    }

    /// Closes the preview without copying or saving.
    pub fn close_preview(&self) {
        self.preview.set(None);
    }

    /// Takes a screenshot of the session of `key` and does `then` with it. One at a time: a
    /// second press while one is taken, saved or previewed does nothing.
    pub fn take(&self, key: String, then: CaptureAction) {
        if self.busy.get_untracked() || self.preview.with_untracked(Option::is_some) {
            return;
        }
        self.busy.set(true);
        let this = self.clone();
        self.owner.run(|| {
            spawn(async move {
                match screenshot(key).await {
                    Ok(png) => {
                        let shot = Shot { png, file: None };
                        match then {
                            CaptureAction::Copy => drop(this.deliver(shot, Deliver::Copy).await),
                            CaptureAction::Save => drop(this.deliver(shot, Deliver::Save).await),
                            CaptureAction::Preview => this.preview(shot).await,
                        }
                    }
                    Err(message) => (this.show_status)(message),
                }
                this.busy.set(false);
            })
        });
    }

    /// Writes the PNG where the preview's image can load it, and shows the preview.
    async fn preview(&self, shot: Shot) {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "masaya-capture-{}-{}.png",
            std::process::id(),
            NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        let png = shot.png.clone();
        let written = {
            let path = path.clone();
            blocking(move || std::fs::write(path, &*png)).await
        };
        match written {
            Ok(Ok(())) => self.preview.set(Some(Shot {
                file: Some(Arc::new(TempFile::new(path))),
                ..shot
            })),
            Ok(Err(error)) => {
                log::warn!("screenshot: the preview could not be written: {error}");
                (self.show_status)(t(Key::CaptureFailed));
            }
            Err(error) => {
                log::error!("screenshot: the preview task failed: {error}");
                (self.show_status)(t(Key::CaptureFailed));
            }
        }
    }

    /// Copies or saves the previewed screenshot; the preview closes once it went through.
    fn deliver_preview(&self, how: Deliver) {
        let Some(shot) = self.preview.get_untracked() else {
            return;
        };
        if self.busy.get_untracked() {
            return;
        }
        self.busy.set(true);
        let this = self.clone();
        self.owner.run(|| {
            spawn(async move {
                let delivered = this.deliver(shot, how).await;
                this.busy.set(false);
                if delivered.is_ok() {
                    this.preview.set(None);
                }
            })
        });
    }

    /// Copies or saves `shot` and shows how it went: `Ok` once it went through.
    async fn deliver(&self, shot: Shot, how: Deliver) -> Result<String, String> {
        let delivered = match how {
            Deliver::Copy => {
                set_clipboard_image(frames::png_data_uri(&shot.png));
                Ok(t(Key::Copied).to_owned())
            }
            Deliver::Save => save_png(shot.png).await,
        };
        let (Ok(message) | Err(message)) = &delivered;
        (self.show_status)(message);
        delivered
    }

    /// The preview dialog over the window, while a screenshot is previewed.
    pub fn overlay(&self) -> impl IntoElement + use<> {
        let this = self.clone();
        let preview = self.preview;
        when(
            move || preview.with(Option::is_some),
            move || this.clone().dialog(),
        )
    }

    fn dialog(self) -> impl IntoElement {
        let preview = self.preview;
        let busy = self.busy;
        let path = move || {
            preview.with(|shot| {
                shot.as_ref()
                    .and_then(|shot| shot.file.as_ref())
                    .map(|file| file.path().to_string_lossy().into_owned())
                    .unwrap_or_default()
            })
        };
        let (copy, save) = (self.clone(), self.clone());
        view()
            .absolute()
            .inset_0()
            .items_center()
            .justify_center()
            .p_6()
            .bg(rgba(0x0000_0099))
            .child(
                view()
                    .role(AccessibilityRole::Group)
                    .label(t(Key::CaptureTitle))
                    .w_full()
                    .flex_1()
                    .gap_3()
                    .p_4()
                    .rounded(move || theme().radius)
                    .bg(move || theme().card)
                    .border_1()
                    .border_color(move || theme().border)
                    .child(
                        text(t(Key::CaptureTitle))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(move || theme().foreground),
                    )
                    .child(
                        image(path)
                            .object_fit(ResizeMode::Contain)
                            .flex_1()
                            .min_h(px(120.0))
                            .label(t(Key::CaptureTitle)),
                    )
                    .child(
                        view()
                            .flex_row()
                            .justify_end()
                            .gap_2()
                            .child(dialog_button(t(Key::Cancel), false, busy, move || {
                                preview.set(None)
                            }))
                            .child(dialog_button(t(Key::Copy), false, busy, move || {
                                copy.deliver_preview(Deliver::Copy)
                            }))
                            .child(dialog_button(t(Key::SaveEllipsis), true, busy, move || {
                                save.deliver_preview(Deliver::Save)
                            })),
                    ),
            )
    }
}

#[derive(Debug, Clone, Copy)]
enum Deliver {
    Copy,
    Save,
}

fn dialog_button(
    label: &'static str,
    primary: bool,
    busy: Signal<bool>,
    on_press: impl Fn() + 'static,
) -> impl IntoElement {
    button()
        .disabled(move || busy.get())
        .on_press(on_press)
        .px_4()
        .py_2()
        .rounded(move || theme().radius)
        .bg(move || {
            if primary {
                theme().primary
            } else {
                theme().card
            }
        })
        .border_1()
        .border_color(move || theme().border)
        .active(|s| s.opacity(0.6))
        .disabled_style(|s| s.opacity(0.5))
        .child(text(label).text_color(move || {
            if primary {
                theme().primary_foreground
            } else {
                theme().foreground
            }
        }))
}

/// The PNG of the session of `key`, decoded off the engine thread, or the message saying why
/// there is none.
async fn screenshot(key: String) -> Result<Arc<Vec<u8>>, &'static str> {
    let taken = blocking(move || {
        let snapshot = sink::registry()
            .snapshot(&key)
            .ok_or(ScreenshotError::NoImage)?;
        frames::screenshot(&snapshot)
    })
    .await;
    match taken {
        Ok(Ok(png)) => Ok(Arc::new(png)),
        Ok(Err(ScreenshotError::NoImage)) => Err(t(Key::CaptureNotReady)),
        Ok(Err(ScreenshotError::Failed(error))) => {
            log::warn!("screenshot failed: {error}");
            Err(t(Key::CaptureFailed))
        }
        Err(error) => {
            log::error!("screenshot task failed: {error}");
            Err(t(Key::CaptureFailed))
        }
    }
}

/// Saves `png` where the user says: `Ok` with the message once saved.
async fn save_png(png: Arc<Vec<u8>>) -> Result<String, String> {
    let Some(path) = ask_where(Saved::Screenshot, Key::SaveScreenshotTitle).await else {
        return Err(t(Key::SaveCancelled).to_owned());
    };
    match blocking(move || std::fs::write(path, &*png)).await {
        Ok(Ok(())) => Ok(t(Key::ScreenshotSaved).to_owned()),
        Ok(Err(error)) => Err(error.to_string()),
        Err(error) => Err(error.to_string()),
    }
}

/// The save dialog for a `saved` file titled `title`, in the folder last saved to, proposing a
/// stamped name. The folder picked is remembered (`saveDirectory`). `None` when cancelled.
pub async fn ask_where(saved: Saved, title: Key) -> Option<PathBuf> {
    let extension = saved.extension();
    let mut dialog = SaveDialog::new()
        .file_name(saved.file_name(&stamp_now(frames::utc_offset())))
        .filter(FileFilter::new(extension.to_uppercase(), [extension]))
        .title(t(title));
    let folder = SettingsHub::global().with_settings(|settings| settings.save_directory.clone());
    if let Some(folder) = folder {
        dialog = dialog.directory(folder);
    }
    let path = match pick_save_path(dialog).await {
        Ok(path) => path?,
        Err(error) => {
            log::warn!("the save dialog did not show: {error}");
            return None;
        }
    };
    if let Some(folder) = path.parent() {
        let folder = folder.to_string_lossy().into_owned();
        drop(blocking(move || {
            SettingsHub::global().update(|settings| settings.save_directory = Some(folder));
        }));
    }
    Some(path)
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;
    use std::time::Duration;

    use nsh_engine::{EngineConfig, Root};
    use nsh_testing::Headless;

    use super::*;
    use crate::macos::frames::tests::{PPS, SPS, annexb, keyframe};

    static SHOWN: Mutex<Vec<String>> = Mutex::new(Vec::new());
    static START: Mutex<()> = Mutex::new(());
    const WITH_VIDEO: &str = "capture-test#video";
    const WITHOUT_VIDEO: &str = "capture-test#none";
    const TAKE: &str = "Tomar (prueba)";
    const TAKE_EARLY: &str = "Tomar sin video (prueba)";
    const TAKE_AND_SAVE_TWICE: &str = "Tomar y guardar dos veces (prueba)";

    #[component]
    fn TestScreen() -> impl IntoElement {
        let captures = Captures::new(Rc::new(|message: &str| {
            SHOWN.lock().unwrap().push(message.to_owned());
        }));
        let (early, saving, overlay) = (captures.clone(), captures.clone(), captures.overlay());
        view()
            .flex_1()
            .child(
                button()
                    .on_press(move || captures.take(WITH_VIDEO.into(), CaptureAction::Preview))
                    .child(text(TAKE)),
            )
            .child(
                button()
                    .on_press(move || early.take(WITHOUT_VIDEO.into(), CaptureAction::Preview))
                    .child(text(TAKE_EARLY)),
            )
            .child(
                button()
                    .on_press(move || {
                        saving.take(WITH_VIDEO.into(), CaptureAction::Save);
                        saving.take(WITH_VIDEO.into(), CaptureAction::Save);
                    })
                    .child(text(TAKE_AND_SAVE_TWICE)),
            )
            .child(overlay)
    }

    fn start() -> (Headless, std::sync::MutexGuard<'static, ()>) {
        let guard = START
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        SHOWN.lock().unwrap().clear();
        let registry = sink::registry();
        registry.open(WITH_VIDEO);
        registry.configure(WITH_VIDEO, &annexb(&[SPS, PPS]));
        registry.frame(WITH_VIDEO, keyframe(0));
        registry.open(WITHOUT_VIDEO);
        let mut app = Headless::start(EngineConfig::new(Root::of::<TestScreen>())).unwrap();
        app.wait_for(TAKE).unwrap();
        (app, guard)
    }

    fn wait_for_status(app: &mut Headless, expected: &str) {
        for _ in 0..200 {
            if SHOWN.lock().unwrap().iter().any(|shown| shown == expected) {
                return;
            }
            app.idle(Duration::from_millis(10)).unwrap();
        }
        panic!("never shown: {expected}; shown {:?}", SHOWN.lock().unwrap());
    }

    #[test]
    fn the_preview_shows_the_screenshot_and_closes_once_copied() {
        let (mut app, _guard) = start();
        app.press(TAKE).unwrap();
        app.wait_for_within(t(Key::SaveEllipsis), Duration::from_secs(5))
            .unwrap();
        app.press(t(Key::Copy)).unwrap();
        wait_for_status(&mut app, t(Key::Copied));
        app.wait_for_gone(t(Key::SaveEllipsis), Duration::from_secs(5))
            .unwrap();
    }

    #[test]
    fn cancel_closes_the_preview_and_says_nothing() {
        let (mut app, _guard) = start();
        app.press(TAKE).unwrap();
        app.wait_for_within(t(Key::Cancel), Duration::from_secs(5))
            .unwrap();
        app.press(t(Key::Cancel)).unwrap();
        app.wait_for_gone(t(Key::SaveEllipsis), Duration::from_secs(5))
            .unwrap();
        assert!(SHOWN.lock().unwrap().is_empty());
    }

    #[test]
    fn pressing_twice_asks_where_to_save_once() {
        let (mut app, _guard) = start();
        app.press(TAKE_AND_SAVE_TWICE).unwrap();
        wait_for_status(&mut app, t(Key::SaveCancelled));
        app.idle(Duration::from_millis(100)).unwrap();
        let cancelled = SHOWN
            .lock()
            .unwrap()
            .iter()
            .filter(|shown| *shown == t(Key::SaveCancelled))
            .count();
        assert_eq!(cancelled, 1, "one dialog");
    }

    #[test]
    fn before_the_first_frame_there_is_no_image_yet() {
        let (mut app, _guard) = start();
        app.press(TAKE_EARLY).unwrap();
        wait_for_status(&mut app, t(Key::CaptureNotReady));
        assert!(!app.screen().matches(t(Key::SaveEllipsis)).unwrap());
    }
}
