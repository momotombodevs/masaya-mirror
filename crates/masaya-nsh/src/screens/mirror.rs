//! The mirror of one phone, the root of its own window ([`MirrorWindow`]): the toolbar, the
//! video in the `masaya.mirror` native view, the navigation bar, and the screens of a failed
//! start or a reconnect. What it does over time (open, attach, reconnect) is the controller's
//! ([`super::controller`]).

use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

use masaya_core::Msg;
use masaya_core::scrcpy::ScrcpySession;
use nsh_base::{button, theme};
use nsh_core::desktop::WindowLevel;
use nsh_core::element::desktop::{set_level, toggle_full_screen};
use nsh_core::file_dialog::{FileFilter, OpenDialog};
use nsh_core::prelude::*;
use serde_json::json;

use crate::apk;
use crate::copy;
use crate::i18n::{self, Key, t};
use crate::mirror::{actions, sink};
use crate::reconnect::Reconnect;
use crate::screens::capture::Captures;
use crate::screens::controller::{Mirror, Opener};
use crate::screens::recording::{Recordings, Status};
use crate::screens::settings::{PanelContext, settings_panel};
use crate::screens::toolbar::{Busy, ToolbarAction, mirror_toolbar, navigation_bar};
use crate::screens::{live_locale, live_settings};
use crate::settings::SettingsHub;
use crate::source::{AdbSource, DeviceSource};
use crate::state::{MirrorKind, MirrorView};
use crate::status::{STATUS_TIMEOUT, StatusMessage};
use crate::windows::{OpenMirrors, WindowEvent};

/// The phone a mirror window shows.
#[derive(Clone, PartialEq, Props)]
pub struct MirrorWindowProps {
    pub serial: String,
    /// The phone's name, which titles the window.
    pub label: String,
    /// The window's generation ([`crate::windows::MirrorRequest`]), so closing it from the
    /// screen never closes a newer window of the same phone.
    pub generation: u64,
}

/// A mirror window's root: the phone of `serial`, through adb.
#[component]
pub fn MirrorWindow(props: MirrorWindowProps) -> impl IntoElement {
    let source: Arc<dyn DeviceSource> = Arc::new(AdbSource::new(i18n::locale()));
    let MirrorWindowProps {
        serial,
        label,
        generation,
    } = props;
    mirror_screen(
        source,
        serial,
        label,
        OpenMirrors::global().clone(),
        generation,
    )
}

/// The native view that shows the video (registered by `main.rs` on macOS).
pub const MIRROR_COMPONENT: &str = "masaya.mirror";

/// The mirror of `serial` (`label` names it to the screen reader), in the window `mirrors` made
/// under `generation`: the screen hears that window's events (full screen, the menu's actions),
/// tells it whether the video runs, and closes it with its Close buttons.
///
/// While the video shows, Escape goes to the phone as Back; without it (connecting, failed, gave
/// up) Escape closes the window. The window's close button and `⌘W` close it too.
pub fn mirror_screen(
    source: Arc<dyn DeviceSource>,
    serial: String,
    label: String,
    mirrors: OpenMirrors,
    generation: u64,
) -> impl IntoElement {
    let installer = source.clone();
    let panel_source = source.clone();
    let opener: Opener<ScrcpySession> = Rc::new(move |serial| source.clone().start_mirror(serial));
    let mirror = Mirror::new(opener, serial.clone(), &label, Reconnect::default());
    let state = mirror.state();
    mirror.start();
    let restart = mirror.clone();

    let events = mirrors.listen(&serial, generation);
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
    // Running and reconnecting share one branch: the video's view stays, on its last frame.
    let branch = computed(move || {
        let kind = kind.get();
        if kind.shows_video() {
            MirrorKind::Running
        } else {
            kind
        }
    });
    let video_label = copy::mirror_label(&label);

    let settings = live_settings(SettingsHub::global());
    let language = live_locale(settings);
    // In full screen only the phone shows: no toolbar, no navigation bar (as Electron's).
    let full_screen = signal(false);
    // Always on top floats this window above the others; every window follows the setting.
    let always_on_top = computed(move || settings.with(|settings| settings.always_on_top));
    effect(move || {
        set_level(if always_on_top.get() {
            WindowLevel::Floating
        } else {
            WindowLevel::Normal
        });
    });
    let show_clicks = computed(move || settings.with(|settings| settings.show_clicks));
    let running_now = computed(move || kind.get() == MirrorKind::Running);
    let status = signal(StatusMessage::default());
    // Tasks are started from buttons and events whose branch goes when the state changes: they
    // run under the screen's owner, so they live as long as the screen.
    let owner = Owner::current();
    // A passing message in the toolbar (and for the screen reader), gone after a while unless
    // another replaced it.
    let show_status = move |message: &str| {
        announce_for_accessibility(message.to_owned());
        let mut token = 0;
        status.update(|status| token = status.show(message));
        owner.run(|| {
            spawn(async move {
                timer(STATUS_TIMEOUT).await;
                status.update(|status| {
                    status.expire(token);
                });
            })
        });
    };
    let hold_status = move |message: &str| {
        announce_for_accessibility(message.to_owned());
        status.update(|status| {
            status.show(message);
        });
    };
    let captures = Captures::new(Rc::new(show_status));
    let previewing = captures.previewing();
    let settings_open = signal(false);
    let video_takes_input = computed(move || !previewing.get() && !settings_open.get());
    {
        // With the video showing (or frozen while reconnecting), its view has the keyboard and
        // Escape goes to the phone; the check keeps Escape from closing the window if NSH's
        // root has it then. A screenshot's preview takes the keyboard from the video, and
        // Escape closes it.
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
    let recordings = Recordings::new(Status {
        show: Rc::new(show_status),
        hold: Rc::new(hold_status),
        clear: Rc::new(move || status.update(StatusMessage::clear)),
    });
    {
        let recordings = recordings.clone();
        effect(move || recordings.follow_session(state.with(MirrorView::key).as_deref()));
    }
    let recording = recordings.is_recording();
    let installing = signal(false);
    let busy = computed(move || Busy {
        installing: installing.get(),
        recording: recording.get(),
    });
    let install: Rc<dyn Fn(PathBuf)> = {
        let serial = serial.clone();
        Rc::new(move |path: PathBuf| {
            if installing.get_untracked() {
                return;
            }
            if let Err(refused) = apk::check(&path) {
                show_status(t(refused.message()));
                return;
            }
            installing.set(true);
            hold_status(t(Key::ApkInstalling));
            let task = installer.clone().install_apk(serial.clone(), path);
            owner.run(|| {
                spawn(async move {
                    let message = match background(task).await {
                        Ok(Ok(())) => t(Key::ApkInstalled).to_owned(),
                        Ok(Err(message)) => message,
                        Err(error) => {
                            log::error!("apk install task failed: {error}");
                            Msg::InstallFailed.text(i18n::locale())
                        }
                    };
                    installing.set(false);
                    show_status(&message);
                })
            });
        })
    };
    let pick_apk = {
        let install = install.clone();
        move || {
            let install = install.clone();
            owner.run(|| {
                spawn(async move {
                    let dialog = OpenDialog::files()
                        .filter(FileFilter::new("APK", ["apk"]))
                        .title(t(Key::ToolbarInstallApk))
                        .button_label(t(Key::ToolbarInstallApk));
                    match pick_paths(dialog).await {
                        Ok(Some(paths)) => {
                            if let Some(path) = paths.into_iter().next() {
                                install(path);
                            }
                        }
                        Ok(None) => {}
                        Err(error) => log::warn!("apk: the open dialog did not show: {error}"),
                    }
                })
            });
        }
    };
    let overlay = captures.overlay();
    let on_action: Rc<dyn Fn(ToolbarAction)> = Rc::new(move |action| match action {
        ToolbarAction::Phone(action) => {
            // The same ordered channel as the video's input: a press never overtakes a touch.
            let sent = state
                .with_untracked(MirrorView::key)
                .ok_or(actions::NotSent)
                .and_then(|key| actions::send(sink::registry(), &key, action));
            if sent.is_err() {
                log::warn!("mirror: {action:?} not sent, no session");
                show_status(t(Key::MirrorNotSent));
            }
        }
        ToolbarAction::FullScreen => toggle_full_screen(),
        ToolbarAction::InstallApk => pick_apk(),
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
    });
    {
        // The menu's actions on this window's phone go where the toolbar's do.
        let on_action = on_action.clone();
        let mut events = events;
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

    view()
        .flex_1()
        .bg(move || theme().background)
        .child({
            let on_action = on_action.clone();
            let label = label.clone();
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
                .child(status_pill(status))
                .child(dynamic(move || {
                    let branch = branch.get();
                    // The video's own view is never rebuilt: only the screens around it follow the
                    // language.
                    if !branch.shows_video() {
                        language.get();
                    }
                    match branch {
                        MirrorKind::Starting => centered()
                            .child(muted(t(Key::MirrorStarting)))
                            .into_element(),
                        MirrorKind::Failed => {
                            let mirror = mirror.clone();
                            problem(
                                state,
                                Problem {
                                    title: t(Key::MirrorFailed),
                                    hint: None,
                                    action: t(Key::Retry),
                                    // Nothing else says it: the alert does.
                                    alert: true,
                                },
                                move || mirror.start(),
                                on_close.clone(),
                            )
                            .into_element()
                        }
                        MirrorKind::GaveUp => {
                            let mirror = mirror.clone();
                            problem(
                                state,
                                Problem {
                                    title: t(Key::MirrorReconnectFailed),
                                    hint: Some(t(Key::MirrorGaveUpHint)),
                                    action: t(Key::Retry),
                                    // The controller announces it, with the phone's name.
                                    alert: false,
                                },
                                move || mirror.reconnect_again(),
                                on_close.clone(),
                            )
                            .into_element()
                        }
                        MirrorKind::Running | MirrorKind::Reconnecting => {
                            let attach = mirror.clone();
                            let on_close = on_close.clone();
                            let install = install.clone();
                            view()
                                .flex_1()
                                .child(
                                    native(MIRROR_COMPONENT)
                                        .prop("session", move || json!(state.with(MirrorView::key)))
                                        .prop("showClicks", move || json!(show_clicks.get()))
                                        .prop("inputEnabled", move || {
                                            json!(video_takes_input.get())
                                        })
                                        // Reactive: NSH's environment updates it when the system's
                                        // Reduce Motion changes.
                                        .prop("reduceMotion", move || json!(reduce_motion()))
                                        .on_native_event(move |event: &NativeEvent| {
                                            match &*event.name {
                                                "attached" => {
                                                    if let Some(key) =
                                                        event.data["session"].as_str()
                                                    {
                                                        attach.attached(key);
                                                    }
                                                }
                                                "fileDropped" => {
                                                    if let Some(path) = event.data["path"].as_str()
                                                    {
                                                        install(PathBuf::from(path));
                                                    }
                                                }
                                                _ => {}
                                            }
                                        })
                                        .role(AccessibilityRole::Group)
                                        .label(video_label.clone())
                                        .hint(t(Key::MirrorVideoHint))
                                        .flex_1()
                                        .bg(black()),
                                )
                                .child(when(
                                    move || kind.get() == MirrorKind::Reconnecting,
                                    move || reconnecting_overlay(state, on_close.clone()),
                                ))
                                .into_element()
                        }
                    }
                })),
        )
        .child(dynamic(move || {
            language.get();
            if full_screen.get() || !settings.with(|settings| settings.navigation_bar) {
                return view().into_element();
            }
            navigation_bar(running_now, on_action.clone()).into_element()
        }))
        .child(overlay)
        .child(dynamic(move || {
            if !settings_open.get() {
                return view().into_element();
            }
            language.get();
            let restart = restart.clone();
            settings_panel(PanelContext {
                serial: serial.clone(),
                source: panel_source.clone(),
                settings,
                restart_mirror: Rc::new(move || restart.start()),
                on_close: Rc::new(move || settings_open.set(false)),
            })
            .into_element()
        }))
}

/// The passing message (saved, copied, installing…) in a pill at the top of the stage, over the
/// video: it shows at any window width, where the toolbar's buttons leave no room.
fn status_pill(status: Signal<StatusMessage>) -> impl IntoElement {
    let message = move || status.with(StatusMessage::text);
    view()
        .absolute()
        .top(px(8.0))
        .left(px(0.0))
        .right(px(0.0))
        .items_center()
        .z_index(10)
        .child(when(
            move || !message().is_empty(),
            move || {
                view()
                    .max_w(relative(0.9))
                    .px_3()
                    .py_1()
                    .rounded_full()
                    .bg(move || theme().popover)
                    .border_1()
                    .border_color(move || theme().border)
                    .child(
                        text(message)
                            .role(AccessibilityRole::Text)
                            .truncate()
                            .text_size(px(12.0))
                            .text_color(move || theme().popover_foreground),
                    )
            },
        ))
}

/// Over the video's last frame while the stream comes back: what happened, which attempt runs,
/// and a way to close the window instead of waiting.
fn reconnecting_overlay(state: Signal<MirrorView>, on_close: Rc<dyn Fn()>) -> impl IntoElement {
    view()
        .absolute()
        .inset_0()
        .items_center()
        .justify_center()
        .gap_3()
        .p_6()
        .bg(rgba(0x0000_0099))
        .role(AccessibilityRole::Group)
        .label(t(Key::MirrorReconnecting))
        .child(
            text(t(Key::MirrorReconnecting))
                .text_center()
                .text_color(white()),
        )
        .child(
            text(move || {
                state.with(|view| match view {
                    MirrorView::Reconnecting { attempt, max } => {
                        copy::reconnect_attempt(*attempt, *max)
                    }
                    _ => String::new(),
                })
            })
            .text_center()
            .text_size(px(12.0))
            .text_color(white()),
        )
        .child(
            button()
                .on_press(move || on_close())
                .px_4()
                .py_2()
                .rounded(move || theme().radius)
                .border_1()
                .border_color(white())
                .active(|s| s.opacity(0.6))
                .child(text(t(Key::Close)).text_color(white())),
        )
}

fn centered() -> View {
    view()
        .flex_1()
        .items_center()
        .justify_center()
        .gap_3()
        .p_6()
}

fn muted(copy: &'static str) -> Text {
    text(copy)
        .text_center()
        .text_color(move || theme().muted_foreground)
}

/// The words of a failure or an end.
struct Problem {
    title: &'static str,
    /// What to do about it, under adb's or the stream's detail.
    hint: Option<&'static str>,
    /// The main action: try again.
    action: &'static str,
    /// Screen readers hear it as an alert (when nothing announces it already).
    alert: bool,
}

/// A failure or an end: what happened, adb's or the stream's detail, what to do, how to try
/// again, and a way to close the window.
fn problem(
    state: Signal<MirrorView>,
    words: Problem,
    on_press: impl Fn() + 'static,
    on_close: Rc<dyn Fn()>,
) -> impl IntoElement {
    let Problem {
        title,
        hint,
        action,
        alert,
    } = words;
    let mut screen = centered();
    if alert {
        screen = screen.role(AccessibilityRole::Alert);
    }
    screen
        .child(
            text(title)
                .text_center()
                .text_color(move || theme().destructive),
        )
        .child(when(
            move || state.with(|view| !view.detail().is_empty()),
            move || {
                text(move || state.with(MirrorView::detail))
                    .text_center()
                    .text_size(px(12.0))
                    .text_color(move || theme().muted_foreground)
            },
        ))
        .child(when(
            move || hint.is_some(),
            move || muted(hint.unwrap_or_default()),
        ))
        .child(
            view()
                .flex_row()
                .gap_2()
                .child(
                    button()
                        .on_press(on_press)
                        .px_4()
                        .py_2()
                        .rounded(move || theme().radius)
                        .bg(move || theme().primary)
                        .active(|s| s.opacity(0.6))
                        .child(text(action).text_color(move || theme().primary_foreground)),
                )
                .child(
                    button()
                        .on_press(move || on_close())
                        .px_4()
                        .py_2()
                        .rounded(move || theme().radius)
                        .border_1()
                        .border_color(move || theme().border)
                        .active(|s| s.opacity(0.6))
                        .child(text(t(Key::Close)).text_color(move || theme().foreground)),
                ),
        )
}
