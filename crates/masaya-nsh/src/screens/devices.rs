//! The device list: loading, empty, error and the phones. The state and its 2 s refresh live in
//! [`DevicesStore`], which outlives this screen.

use std::collections::BTreeSet;
use std::rc::Rc;
use std::sync::Arc;

use masaya_core::ErrorCode;
use nsh_base::{button, theme};
use nsh_core::file_dialog::OpenDialog;
use nsh_core::prelude::*;

use crate::copy;
use crate::i18n::{Key, t};
use crate::screens::secondary_button;
use crate::screens::wifi::wifi_panel;
use crate::source::DeviceSource;
use crate::state::{DeviceRow, DevicesView, ViewKind};
use crate::store::DevicesStore;

const ADB_DOWNLOAD_URL: &str = "https://developer.android.com/tools/releases/platform-tools";

/// Rows that cannot open are dimmed to this opacity.
const UNAVAILABLE_OPACITY: f32 = 0.6;

/// The list screen. `mirroring` holds the phones whose mirror window is open (their rows say
/// so); `wifi_open` shows the Wi-Fi panel over the list; `on_open` gets a phone that can be
/// mirrored (its id and label). Pairing, disconnecting and choosing adb go through `source`.
pub fn devices_screen(
    store: DevicesStore,
    source: Arc<dyn DeviceSource>,
    mirroring: Signal<BTreeSet<String>>,
    wifi_open: Signal<bool>,
    on_open: impl Fn(String, String) + 'static,
) -> impl IntoElement {
    let state = store.view();
    let kind = computed(move || state.with(DevicesView::kind));
    let on_open = Rc::new(on_open);
    let on_retry = {
        let store = store.clone();
        move || store.retry()
    };
    let show_wifi = move || wifi_open.set(true);
    let adb_failure = signal(None::<String>);
    let disconnecting = signal(BTreeSet::<String>::new());
    let owner = Owner::current();
    let on_disconnect: Rc<dyn Fn(String)> = {
        let (source, store) = (source.clone(), store.clone());
        Rc::new(move |id: String| {
            if disconnecting.with_untracked(|ids| ids.contains(&id)) {
                return;
            }
            adb_failure.set(None);
            disconnecting.update(|ids| {
                ids.insert(id.clone());
            });
            let (source, store) = (source.clone(), store.clone());
            owner.run(|| {
                spawn(async move {
                    match background(source.disconnect(id.clone())).await {
                        Ok(Ok(_)) => {}
                        Ok(Err(message)) => adb_failure.set(Some(message)),
                        Err(error) => log::error!("disconnect task failed: {error}"),
                    }
                    disconnecting.update(|ids| {
                        ids.remove(&id);
                    });
                    store.retry();
                })
            });
        })
    };
    let on_choose_adb: Rc<dyn Fn()> = {
        let (source, store) = (source.clone(), store.clone());
        Rc::new(move || {
            adb_failure.set(None);
            let (source, store) = (source.clone(), store.clone());
            owner.run(|| {
                spawn(async move {
                    let dialog = OpenDialog::files()
                        .title(t(Key::AdbChooseTitle))
                        .button_label(t(Key::AdbChoose).trim_end_matches('…'));
                    let picked = match pick_paths(dialog).await {
                        Ok(Some(paths)) => paths.into_iter().next(),
                        Ok(None) => None,
                        Err(error) => {
                            log::warn!("adb picker failed: {error}");
                            None
                        }
                    };
                    let Some(path) = picked else { return };
                    match background(source.use_adb(path)).await {
                        Ok(Ok(())) => store.retry(),
                        Ok(Err(message)) => adb_failure.set(Some(message)),
                        Err(error) => log::error!("adb check task failed: {error}"),
                    }
                })
            });
        })
    };

    // The screen reader hears each change of state (not each refresh).
    effect(move || {
        let message = match kind.get() {
            ViewKind::Loading => t(Key::Loading).to_owned(),
            ViewKind::Empty => t(Key::EmptyTitle).to_owned(),
            ViewKind::Error => t(Key::ListFailed).to_owned(),
            ViewKind::Ready => {
                copy::devices_announcement(state.with_untracked(|view| view.rows().len()))
            }
        };
        announce_for_accessibility(message);
    });

    view()
        .flex_1()
        .bg(move || theme().background)
        .child(header())
        .child(when(
            move || adb_failure.with(Option::is_some),
            move || failure_line(adb_failure),
        ))
        .child(dynamic(move || match kind.get() {
            ViewKind::Loading => centered().child(muted(t(Key::Loading))).into_element(),
            ViewKind::Empty => centered()
                .child(title(t(Key::EmptyTitle)))
                .child(muted(t(Key::EmptyHint)))
                .child(
                    view()
                        .flex_row()
                        .gap_2()
                        .child(action(t(Key::ConnectWifi), show_wifi))
                        .child(secondary_button(t(Key::Refresh), on_retry.clone())),
                )
                .into_element(),
            ViewKind::Error => {
                error_message(state, on_retry.clone(), on_choose_adb.clone()).into_element()
            }
            ViewKind::Ready => {
                let (on_open, on_disconnect) = (on_open.clone(), on_disconnect.clone());
                scroll()
                    .flex_1()
                    .child(
                        view()
                            .p_3()
                            .gap_2()
                            .child(each(
                                move || state.with(DevicesView::rows),
                                |row: &DeviceRow| row.id.clone(),
                                move |row, _| {
                                    device_row(
                                        row,
                                        mirroring,
                                        disconnecting,
                                        on_open.clone(),
                                        on_disconnect.clone(),
                                    )
                                },
                            ))
                            .child(
                                view()
                                    .items_center()
                                    .pt_2()
                                    .child(link(t(Key::ConnectWifi), show_wifi)),
                            ),
                    )
                    .into_element()
            }
        }))
        .child(when(
            move || wifi_open.get(),
            move || {
                let store = store.clone();
                wifi_panel(
                    source.clone(),
                    Rc::new(move || store.retry()),
                    Rc::new(move || wifi_open.set(false)),
                )
            },
        ))
}

fn failure_line(failure: Signal<Option<String>>) -> impl IntoElement {
    view().px_4().pt_3().child(
        text(move || failure.with(|failure| failure.clone().unwrap_or_default()))
            .role(AccessibilityRole::Alert)
            .text_size(px(13.0))
            .text_color(move || theme().destructive),
    )
}

fn header() -> impl IntoElement {
    view()
        .p_4()
        .border_b_1()
        .border_b_color(move || theme().border)
        .child(
            text(t(Key::DevicesTitle))
                .role(AccessibilityRole::Header)
                .font_weight(FontWeight::SEMIBOLD)
                .text_size(px(18.0))
                .text_color(move || theme().foreground),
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

fn title(copy: &'static str) -> Text {
    text(copy)
        .role(AccessibilityRole::Header)
        .text_center()
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(move || theme().foreground)
}

fn muted(copy: &'static str) -> Text {
    text(copy)
        .text_center()
        .text_color(move || theme().muted_foreground)
}

/// A missing adb offers to download it or pick one; any other failure shows a fixed header and
/// adb's detail. Both can try again.
fn error_message(
    state: Signal<DevicesView>,
    on_retry: impl Fn() + Clone + 'static,
    on_choose_adb: Rc<dyn Fn()>,
) -> impl IntoElement {
    let error = computed(move || state.with(DevicesView::error));
    let missing_adb = move || {
        error.with(|error| matches!(error, Some(e) if e.code == Some(ErrorCode::AdbNotFound)))
    };
    dynamic(move || {
        if missing_adb() {
            let on_choose_adb = on_choose_adb.clone();
            centered()
                .role(AccessibilityRole::Alert)
                .child(title(t(Key::AdbMissingTitle)))
                .child(muted(t(Key::AdbNotFound)).max_w(px(420.0)))
                .child(
                    view()
                        .flex_row()
                        .flex_wrap()
                        .justify_center()
                        .gap_2()
                        .child(action(t(Key::AdbDownload), || {
                            drop(open_url(ADB_DOWNLOAD_URL));
                        }))
                        .child(secondary_button(t(Key::AdbChoose), move || on_choose_adb()))
                        .child(secondary_button(t(Key::Retry), on_retry.clone())),
                )
                .into_element()
        } else {
            centered()
                .role(AccessibilityRole::Alert)
                .child(
                    text(t(Key::ListFailed))
                        .text_center()
                        .text_color(move || theme().destructive),
                )
                .child(
                    text(move || {
                        error.with(|error| {
                            error.as_ref().map(|e| e.detail.clone()).unwrap_or_default()
                        })
                    })
                    .text_center()
                    .text_size(px(12.0))
                    .text_color(move || theme().muted_foreground),
                )
                .child(action(t(Key::Retry), on_retry.clone()))
                .into_element()
        }
    })
}

fn link(label: &'static str, on_press: impl Fn() + 'static) -> AnyElement {
    button()
        .on_press(on_press)
        .px_2()
        .py_1()
        .active(|s| s.opacity(0.6))
        .child(
            text(label)
                .text_size(px(13.0))
                .text_color(move || theme().primary),
        )
        .into_element()
}

fn action(label: &'static str, on_press: impl Fn() + 'static) -> AnyElement {
    button()
        .on_press(on_press)
        .px_4()
        .py_2()
        .rounded(move || theme().radius)
        .bg(move || theme().primary)
        .active(|s| s.opacity(0.6))
        .child(text(label).text_color(move || theme().primary_foreground))
        .into_element()
}

/// A phone. Its bindings follow the row, so a phone that becomes authorized turns openable in
/// place, and one whose window opens or closes says so in place.
fn device_row(
    row: ReadSignal<DeviceRow>,
    mirroring: Signal<BTreeSet<String>>,
    disconnecting: Signal<BTreeSet<String>>,
    on_open: Rc<dyn Fn(String, String)>,
    on_disconnect: Rc<dyn Fn(String)>,
) -> impl IntoElement {
    let pending = move || row.with(|row| disconnecting.with(|ids| ids.contains(&row.id)));
    view()
        .flex_row()
        .items_center()
        .gap_2()
        .child(open_button(row, mirroring, on_open))
        .child(when(
            move || row.with(DeviceRow::disconnectable),
            move || {
                let on_disconnect = on_disconnect.clone();
                button()
                    .accessibility_label(move || {
                        Some(SharedString::from(
                            row.with(|row| copy::disconnect_label(&row.label)),
                        ))
                    })
                    .disabled(pending)
                    .on_press(move || on_disconnect(row.with_untracked(|row| row.id.clone())))
                    .flex_shrink_0()
                    .px_3()
                    .py_2()
                    .rounded(move || theme().radius)
                    .border_1()
                    .border_color(move || theme().border)
                    .hover(|s| s.bg(theme().accent))
                    .active(|s| s.opacity(0.6))
                    .disabled_style(|s| s.opacity(0.35))
                    .child(
                        text(t(Key::Disconnect))
                            .text_size(px(12.0))
                            .text_color(move || theme().foreground),
                    )
            },
        ))
}

fn open_button(
    row: ReadSignal<DeviceRow>,
    mirroring: Signal<BTreeSet<String>>,
    on_open: Rc<dyn Fn(String, String)>,
) -> impl IntoElement {
    let openable = move || row.with(DeviceRow::openable);
    let open = move || row.with(|row| mirroring.with(|open| open.contains(&row.id)));
    // A phone whose window is open stays reachable even if it went offline: pressing it shows
    // the window.
    let pressable = move || openable() || open();
    button()
        .disabled(move || !pressable())
        .accessibility_label(move || {
            Some(SharedString::from(if open() {
                row.with(|row| copy::mirroring_label(&row.label))
            } else {
                row.with(DeviceRow::accessibility_label)
            }))
        })
        .on_press(move || {
            if pressable() {
                let row = row.get_untracked();
                let title = row.window_title();
                on_open(row.id, title);
            }
        })
        .flex_1()
        .min_w(px(0.0))
        .p_3()
        .gap_1()
        .rounded(move || theme().radius)
        .border_1()
        .border_color(move || theme().border)
        .opacity(move || {
            if pressable() {
                1.0
            } else {
                UNAVAILABLE_OPACITY
            }
        })
        .active(|s| s.bg(move || theme().muted))
        .child(
            view()
                .flex_row()
                .items_center()
                .justify_between()
                .gap_2()
                .child(
                    text(move || row.with(|row| row.label.clone()))
                        .number_of_lines(1)
                        .flex_1()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(move || {
                            if openable() {
                                theme().foreground
                            } else {
                                theme().muted_foreground
                            }
                        }),
                )
                .child(connection_chip(row))
                // An open window's badge takes the status's place.
                .child(when(open, mirroring_badge))
                .child(when(
                    move || !open(),
                    move || {
                        text(move || row.with(DeviceRow::status_text))
                            .text_size(px(12.0))
                            .text_color(move || theme().muted_foreground)
                    },
                )),
        )
        .child(when(
            move || row.with(|row| row.show_id),
            move || {
                text(move || row.with(|row| row.id.clone()))
                    .number_of_lines(1)
                    .text_size(px(11.0))
                    .text_color(move || theme().muted_foreground.opacity(0.7))
            },
        ))
        .child(when(
            move || row.with(|row| row.hint().is_some()),
            move || {
                text(move || row.with(|row| row.hint().unwrap_or_default()))
                    .text_size(px(12.0))
                    .text_color(move || theme().muted_foreground)
            },
        ))
}

fn connection_chip(row: ReadSignal<DeviceRow>) -> impl IntoElement {
    view()
        .flex_shrink_0()
        .px_2()
        .py(px(2.0))
        .rounded_full()
        .border_1()
        .border_color(move || theme().border)
        .child(
            text(move || row.with(|row| row.connection().text()))
                .text_size(px(11.0))
                .text_color(move || theme().muted_foreground),
        )
}

/// Says a phone's mirror window is open: a live dot and the word, on a muted fill.
fn mirroring_badge() -> impl IntoElement {
    view()
        .flex_row()
        .items_center()
        .gap_1()
        .flex_shrink_0()
        .px_2()
        .py(px(2.0))
        .rounded_full()
        .bg(move || theme().muted)
        .child(
            view()
                .size(px(6.0))
                .rounded_full()
                // nsh-base has no success token: an app theme may name one, else chart 2.
                .bg(move || {
                    let theme = theme();
                    theme.color("success").unwrap_or(theme.chart_2)
                }),
        )
        .child(
            text(t(Key::Mirroring))
                .text_size(px(11.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(move || theme().foreground),
        )
}
