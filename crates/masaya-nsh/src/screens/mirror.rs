//! The mirror of one phone, the root of its own window ([`MirrorWindow`]): the toolbar, the
//! video in the `masaya.mirror` native view, the navigation bar, and the screens of a failed
//! start or a reconnect. What it does over time (open, attach, reconnect) is the controller's
//! ([`super::controller`]).

use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

use masaya_core::scrcpy::ScrcpySession;
use nsh_base::theme;
use nsh_core::desktop::WindowLevel;
use nsh_core::element::desktop::{set_level, toggle_full_screen};
use nsh_core::prelude::*;
use serde_json::json;

use crate::i18n::{self, Key, t};
use crate::mirror::{actions, sink};
use crate::reconnect::Reconnect;
use crate::screens::capture::Captures;
use crate::screens::controller::{Mirror, Opener};
use crate::screens::install::Installer;
use crate::screens::overlays::{StatusLine, reconnecting_overlay};
use crate::screens::recording::Recordings;
use crate::screens::settings::{PanelContext, settings_panel};
use crate::screens::toolbar::{Busy, ToolbarAction, mirror_toolbar, navigation_bar};
use crate::screens::ui::{self, Problem};
use crate::settings::SettingsHub;
use crate::source::{AdbSource, DeviceSource};
use crate::state::{MirrorKind, MirrorView};
use crate::windows::{MirrorRequest, OpenMirrors, PhoneRef, WindowEvent};

/// The window a mirror screen is the root of, as its [`MirrorRequest`] asked for it. Flat: NSH
/// props are plain values.
#[derive(Clone, PartialEq, Props)]
pub(crate) struct MirrorWindowProps {
    pub serial: String,
    pub label: String,
    pub generation: u64,
}

impl From<MirrorRequest> for MirrorWindowProps {
    fn from(request: MirrorRequest) -> Self {
        let MirrorRequest {
            phone: PhoneRef { serial, label },
            generation,
        } = request;
        Self {
            serial,
            label,
            generation,
        }
    }
}

/// A mirror window's root: its phone, through adb.
#[component]
pub(crate) fn MirrorWindow(props: MirrorWindowProps) -> impl IntoElement {
    let source: Arc<dyn DeviceSource> = Arc::new(AdbSource::default());
    let MirrorWindowProps {
        serial,
        label,
        generation,
    } = props;
    let window = MirrorRequest {
        phone: PhoneRef { serial, label },
        generation,
    };
    mirror_screen(source, window, OpenMirrors::global().clone())
}

/// The native view that shows the video (registered by `main.rs` on macOS).
pub(crate) const MIRROR_COMPONENT: &str = "masaya.mirror";

/// The mirror of `window`'s phone (its label names it to the screen reader), in the window
/// `mirrors` made under `window`'s generation: the screen hears that window's events (full
/// screen, the menu's actions), tells it whether the video runs, and closes it with its Close
/// buttons.
///
/// While the video shows, Escape goes to the phone as Back; without it (connecting, failed, gave
/// up) Escape closes the window. The window's close button and `⌘W` close it too.
pub fn mirror_screen(
    source: Arc<dyn DeviceSource>,
    window: MirrorRequest,
    mirrors: OpenMirrors,
) -> impl IntoElement {
    let MirrorRequest {
        phone: PhoneRef { serial, label },
        generation,
    } = window;
    let opener: Opener<ScrcpySession> = {
        let source = source.clone();
        Rc::new(move |serial| source.clone().start_mirror(serial))
    };
    let mirror = Mirror::new(opener, serial.clone(), &label, Reconnect::default());
    let state = mirror.state();
    mirror.start();

    let on_close: Rc<dyn Fn()> = {
        let (mirrors, serial) = (mirrors.clone(), serial.clone());
        Rc::new(move || mirrors.close_window(&serial, generation))
    };

    let kind = computed(move || state.with(MirrorView::kind));
    // The menu enables the phone's items only while the video runs, as the toolbar does.
    {
        let (mirrors, serial) = (mirrors.clone(), serial.clone());
        effect(move || mirrors.set_running(&serial, generation, kind.get() == MirrorKind::Running));
    }
    let running_now = computed(move || kind.get() == MirrorKind::Running);

    let settings = ui::live_settings(SettingsHub::global());
    let language = ui::live_locale(settings);
    // In full screen only the phone shows: no toolbar, no navigation bar.
    let full_screen = signal(false);
    let always_on_top = computed(move || settings.with(|settings| settings.always_on_top));
    effect(move || {
        set_level(if always_on_top.get() {
            WindowLevel::Floating
        } else {
            WindowLevel::Normal
        });
    });

    let status = StatusLine::new();
    let captures = Captures::new(status);
    let recordings = Recordings::new(status);
    {
        let recordings = recordings.clone();
        effect(move || recordings.follow_session(state.with(MirrorView::key).as_ref()));
    }
    let installer = Installer::new(source.clone(), serial.clone(), status);
    let busy = {
        let (installing, recording) = (installer.installing(), recordings.is_recording());
        computed(move || Busy {
            installing: installing.get(),
            recording: recording.get(),
        })
    };
    let settings_open = signal(false);
    let previewing = captures.previewing();
    {
        // With the video showing (or frozen while reconnecting), its view has the keyboard and
        // Escape goes to the phone; the check keeps Escape from closing the window if NSH's
        // root has it then. What is over the video takes Escape first.
        let (on_close, captures) = (on_close.clone(), captures.clone());
        on_key("escape", move |_| {
            if settings_open.get_untracked() {
                settings_open.set(false);
            } else if previewing.get_untracked() {
                captures.close_preview();
            } else if !kind.get_untracked().shows_video() {
                on_close();
            }
        });
    }

    let on_action: Rc<dyn Fn(ToolbarAction)> = {
        let (captures, installer) = (captures.clone(), installer.clone());
        Rc::new(move |action| match action {
            ToolbarAction::Phone(action) => {
                // The same ordered channel as the video's input: a press never overtakes a touch.
                let sent = state
                    .with_untracked(MirrorView::key)
                    .ok_or(actions::NotSent)
                    .and_then(|key| actions::send(sink::registry(), &key, action));
                if sent.is_err() {
                    log::warn!("mirror: {action:?} not sent, no session");
                    status.show(t(Key::MirrorNotSent));
                }
            }
            ToolbarAction::FullScreen => toggle_full_screen(),
            ToolbarAction::InstallApk => installer.pick(),
            ToolbarAction::Capture => {
                if let Some(key) = state.with_untracked(MirrorView::key) {
                    let then = settings.with_untracked(|settings| settings.capture_action);
                    captures.take(key, then);
                }
            }
            ToolbarAction::Record => {
                let format = settings.with_untracked(|settings| settings.recording_format);
                recordings.toggle(state.with_untracked(MirrorView::key), format);
            }
            ToolbarAction::Settings => settings_open.set(true),
        })
    };
    {
        // The menu's actions on this window's phone go where the toolbar's do.
        let on_action = on_action.clone();
        let mut events = mirrors.listen(&serial, generation);
        spawn(async move {
            while let Some(event) = events.recv().await {
                match event {
                    WindowEvent::FullScreen(on) => full_screen.set(on),
                    WindowEvent::Phone(action) => on_action(ToolbarAction::Phone(action)),
                    WindowEvent::Capture => on_action(ToolbarAction::Capture),
                    WindowEvent::Record => on_action(ToolbarAction::Record),
                    WindowEvent::Settings => on_action(ToolbarAction::Settings),
                }
            }
        });
    }

    let stage = Stage {
        mirror: mirror.clone(),
        state,
        video_label: i18n::mirror_label(&label),
        show_clicks: computed(move || settings.with(|settings| settings.show_clicks)),
        video_takes_input: computed(move || !previewing.get() && !settings_open.get()),
        installer,
        on_close,
    };
    view()
        .flex_1()
        .bg(move || theme().background)
        .child({
            let on_action = on_action.clone();
            dynamic(move || {
                language.get();
                if full_screen.get() {
                    return view().into_element();
                }
                mirror_toolbar(label.clone(), running_now, busy, on_action.clone()).into_element()
            })
        })
        .child(
            view()
                .flex_1()
                .child(status.pill())
                .child(stage.view(language)),
        )
        .child(dynamic(move || {
            language.get();
            if full_screen.get() || !settings.with(|settings| settings.navigation_bar) {
                return view().into_element();
            }
            navigation_bar(running_now, on_action.clone()).into_element()
        }))
        .child(captures.overlay())
        .child(dynamic(move || {
            if !settings_open.get() {
                return view().into_element();
            }
            language.get();
            let restart = mirror.clone();
            settings_panel(PanelContext {
                serial: serial.clone(),
                source: source.clone(),
                settings,
                restart_mirror: Rc::new(move || restart.start()),
                on_close: Rc::new(move || settings_open.set(false)),
            })
            .into_element()
        }))
}

/// What fills the window between the bars: the video, or what stands in for it.
struct Stage {
    mirror: Rc<Mirror>,
    state: Signal<MirrorView>,
    video_label: String,
    show_clicks: Memo<bool>,
    /// Nothing over the video takes the keyboard (a preview, the settings).
    video_takes_input: Memo<bool>,
    installer: Installer,
    on_close: Rc<dyn Fn()>,
}

impl Stage {
    fn view(self, language: Memo<i18n::Locale>) -> impl IntoElement {
        let state = self.state;
        let kind = computed(move || state.with(MirrorView::kind));
        // Running and reconnecting share one branch: the video's view stays, on its last frame.
        let branch = computed(move || {
            let kind = kind.get();
            if kind.shows_video() {
                MirrorKind::Running
            } else {
                kind
            }
        });
        dynamic(move || {
            let branch = branch.get();
            // The video's own view is never rebuilt: only the screens around it follow the
            // language.
            if !branch.shows_video() {
                language.get();
            }
            match branch {
                MirrorKind::Starting => ui::centered()
                    .child(ui::muted(t(Key::MirrorStarting)))
                    .into_element(),
                MirrorKind::Failed => {
                    let mirror = self.mirror.clone();
                    // Nothing else says it: the alert does.
                    self.problem(Key::MirrorFailed, None, true, move || mirror.start())
                        .into_element()
                }
                MirrorKind::GaveUp => {
                    let mirror = self.mirror.clone();
                    // The controller announces it, with the phone's name.
                    self.problem(
                        Key::MirrorReconnectFailed,
                        Some(Key::MirrorGaveUpHint),
                        false,
                        move || mirror.reconnect_again(),
                    )
                    .into_element()
                }
                MirrorKind::Running | MirrorKind::Reconnecting => self.video(kind).into_element(),
            }
        })
    }

    /// A failure or an end: what happened, adb's or the stream's detail, what to do, how to try
    /// again, and a way to close the window.
    fn problem(
        &self,
        title: Key,
        hint: Option<Key>,
        alert: bool,
        retry: impl Fn() + 'static,
    ) -> View {
        let state = self.state;
        let on_close = self.on_close.clone();
        ui::problem(Problem {
            title,
            detail: computed(move || state.with(MirrorView::detail)),
            hint,
            alert,
            actions: vec![
                ui::primary_button(t(Key::Retry), retry).into_element(),
                ui::secondary_button(t(Key::Close), move || on_close()).into_element(),
            ],
        })
    }

    fn video(&self, kind: Memo<MirrorKind>) -> View {
        let Self {
            state,
            show_clicks,
            video_takes_input,
            ..
        } = *self;
        let (attach, installer) = (self.mirror.clone(), self.installer.clone());
        let on_close = self.on_close.clone();
        view()
            .flex_1()
            .child(
                native(MIRROR_COMPONENT)
                    .prop("session", move || json!(state.with(MirrorView::key)))
                    .prop("showClicks", move || json!(show_clicks.get()))
                    .prop("inputEnabled", move || json!(video_takes_input.get()))
                    // Reactive: NSH's environment updates it when the system's Reduce Motion
                    // changes.
                    .prop("reduceMotion", move || json!(reduce_motion()))
                    .on_native_event(move |event: &NativeEvent| match &*event.name {
                        "attached" => {
                            if let Some(key) = event.data["session"].as_str() {
                                attach.attached(key);
                            }
                        }
                        "fileDropped" => {
                            if let Some(path) = event.data["path"].as_str() {
                                installer.install(PathBuf::from(path));
                            }
                        }
                        _ => {}
                    })
                    .role(AccessibilityRole::Group)
                    .label(self.video_label.clone())
                    .hint(t(Key::MirrorVideoHint))
                    .flex_1()
                    .bg(black()),
            )
            .child(when(
                move || kind.get() == MirrorKind::Reconnecting,
                move || reconnecting_overlay(state, on_close.clone()),
            ))
    }
}
