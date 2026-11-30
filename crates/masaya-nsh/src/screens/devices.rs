//! The device list: loading, empty, error and the phones. The state and its 2 s refresh live in
//! [`DevicesStore`], which outlives this screen.

use std::collections::BTreeSet;
use std::rc::Rc;
use std::sync::Arc;

use masaya_core::ErrorCode;
use nsh_base::{button, theme};
use nsh_core::file_dialog::OpenDialog;
use nsh_core::prelude::*;

use crate::i18n::{self, Key, t};
use crate::screens::ui::{self, Problem};
use crate::screens::wifi::wifi_panel;
use crate::source::DeviceSource;
use crate::state::{DeviceRow, DevicesKind, DevicesView};
use crate::store::DevicesStore;

const ADB_DOWNLOAD_URL: &str = "https://developer.android.com/tools/releases/platform-tools";

/// Rows that cannot open are dimmed to this opacity.
const UNAVAILABLE_OPACITY: f32 = 0.6;

/// The list screen. `mirroring` holds the phones whose mirror window is open (their rows say
/// so); `wifi_open` shows the Wi-Fi panel over the list; `on_open` gets a phone that can be
/// mirrored. Pairing, disconnecting and choosing adb go through `source`.
pub fn devices_screen(
    store: DevicesStore,
    source: Arc<dyn DeviceSource>,
    mirroring: Signal<BTreeSet<String>>,
    wifi_open: Signal<bool>,
    on_open: impl Fn(&DeviceRow) + 'static,
) -> impl IntoElement {
    let state = store.view();
    let kind = computed(move || state.with(DevicesView::kind));
    let on_open: Rc<dyn Fn(&DeviceRow)> = Rc::new(on_open);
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
            DevicesKind::Loading => t(Key::Loading).to_owned(),
            DevicesKind::Empty => t(Key::EmptyTitle).to_owned(),
            DevicesKind::Error => t(Key::ListFailed).to_owned(),
            DevicesKind::Ready => {
                i18n::devices_announcement(state.with_untracked(|view| view.rows().len()))
            }
        };
        announce_for_accessibility(message);
    });
    on_key("escape", move |_| {
        if wifi_open.get_untracked() {
            wifi_open.set(false);
        }
    });

    view()
        .flex_1()
        .bg(move || theme().background)
        .child(ui::panel_header(Key::Devices, None))
        .child(when(
            move || adb_failure.with(Option::is_some),
            move || {
                view().px_4().pt_3().child(ui::error_text(move || {
                    adb_failure.with(|failure| failure.clone().unwrap_or_default())
                }))
            },
        ))
        .child(dynamic(move || match kind.get() {
            DevicesKind::Loading => ui::centered()
                .child(ui::muted(t(Key::Loading)))
                .into_element(),
            DevicesKind::Empty => ui::centered()
                .child(ui::title(Key::EmptyTitle).text_center())
                .child(ui::muted(t(Key::EmptyHint)).text_center())
                .child(ui::actions([
                    ui::primary_button(t(Key::ConnectWifi), show_wifi).into_element(),
                    ui::secondary_button(t(Key::Refresh), on_retry.clone()).into_element(),
                ]))
                .into_element(),
            DevicesKind::Error => {
                list_problem(state, on_retry.clone(), on_choose_adb.clone()).into_element()
            }
            DevicesKind::Ready => {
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
                                    .child(ui::link_button(t(Key::ConnectWifi), show_wifi)),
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

/// A missing adb offers to download it or pick one; any other failure shows a fixed title and
/// adb's detail. Both can try again.
fn list_problem(
    state: Signal<DevicesView>,
    on_retry: impl Fn() + Clone + 'static,
    on_choose_adb: Rc<dyn Fn()>,
) -> impl IntoElement {
    let error = computed(move || state.with(DevicesView::error));
    let missing_adb = computed(move || {
        error.with(|error| matches!(error, Some(e) if e.code == Some(ErrorCode::AdbNotFound)))
    });
    dynamic(move || {
        let problem = if missing_adb.get() {
            let on_choose_adb = on_choose_adb.clone();
            Problem {
                title: Key::AdbMissingTitle,
                detail: computed(String::new),
                hint: Some(Key::AdbNotFound),
                alert: true,
                actions: vec![
                    ui::primary_button(t(Key::AdbDownload), || {
                        drop(open_url(ADB_DOWNLOAD_URL));
                    })
                    .into_element(),
                    ui::secondary_button(t(Key::AdbChoose), move || on_choose_adb()).into_element(),
                    ui::secondary_button(t(Key::Retry), on_retry.clone()).into_element(),
                ],
            }
        } else {
            Problem {
                title: Key::ListFailed,
                detail: computed(move || {
                    error.with(|error| error.as_ref().map(|e| e.detail.clone()).unwrap_or_default())
                }),
                hint: None,
                alert: true,
                actions: vec![ui::primary_button(t(Key::Retry), on_retry.clone()).into_element()],
            }
        };
        ui::problem(problem).into_element()
    })
}

/// A phone. Its bindings follow the row, so a phone that becomes authorized turns openable in
/// place, and one whose window opens or closes says so in place.
fn device_row(
    row: ReadSignal<DeviceRow>,
    mirroring: Signal<BTreeSet<String>>,
    disconnecting: Signal<BTreeSet<String>>,
    on_open: Rc<dyn Fn(&DeviceRow)>,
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
                ui::secondary_button(t(Key::Disconnect), move || {
                    on_disconnect(row.with_untracked(|row| row.id.clone()))
                })
                .accessibility_label(move || {
                    Some(SharedString::from(row.with(DeviceRow::disconnect_label)))
                })
                .disabled(pending)
                .flex_shrink_0()
            },
        ))
}

fn open_button(
    row: ReadSignal<DeviceRow>,
    mirroring: Signal<BTreeSet<String>>,
    on_open: Rc<dyn Fn(&DeviceRow)>,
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
                row.with(DeviceRow::mirroring_label)
            } else {
                row.with(DeviceRow::accessibility_label)
            }))
        })
        .on_press(move || {
            if pressable() {
                row.with_untracked(|row| on_open(row));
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
        .hover(|s| s.bg(theme().accent))
        .active(|s| s.bg(theme().muted))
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
                        ui::muted(move || row.with(DeviceRow::status_text)).text_size(px(ui::SMALL))
                    },
                )),
        )
        .child(when(
            move || row.with(|row| row.show_id),
            move || {
                text(move || row.with(|row| row.id.clone()))
                    .number_of_lines(1)
                    .text_size(px(ui::CAPTION))
                    .text_color(move || theme().muted_foreground.opacity(0.7))
            },
        ))
        .child(when(
            move || row.with(|row| row.hint().is_some()),
            move || {
                ui::muted(move || row.with(|row| row.hint().unwrap_or_default()))
                    .text_size(px(ui::SMALL))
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
            ui::muted(move || row.with(|row| row.connection().text())).text_size(px(ui::CAPTION)),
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
        .child(view().size(px(6.0)).rounded_full().bg(ui::success_color))
        .child(
            text(t(Key::Mirroring))
                .text_size(px(ui::CAPTION))
                .font_weight(FontWeight::MEDIUM)
                .text_color(move || theme().foreground),
        )
}
