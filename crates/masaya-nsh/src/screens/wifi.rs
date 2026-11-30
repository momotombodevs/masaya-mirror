//! The Wi-Fi panel over the device list: pair a phone by scanning a QR. Ports
//! `WifiConnectDialog.tsx` and `QrPairingPanel.tsx`; the pairing itself is
//! [`masaya_core::adb::pairing`].

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;

use masaya_core::adb::pairing::PairingCode;
use nsh_base::{button, theme};
use nsh_core::element::ImageSrc;
use nsh_core::prelude::*;
use tokio::task::AbortHandle;

use crate::i18n::{Key, t};
use crate::source::DeviceSource;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Pairing {
    Idle,
    /// The QR (an SVG document) shows and the phone has not paired yet.
    Waiting {
        qr: String,
    },
}

/// How the last pairing ended, under the panel's action.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    Done(String),
    Failed(String),
}

#[cfg(target_os = "macos")]
fn new_pairing() -> Option<(PairingCode, String)> {
    let code = PairingCode::generate(crate::macos::qr::random_below);
    let qr = crate::macos::qr::qr_modules(&code.qr_payload())?.svg();
    Some((code, qr))
}

#[cfg(not(target_os = "macos"))]
fn new_pairing() -> Option<(PairingCode, String)> {
    None
}

/// The panel, over whatever is under it. `on_paired` runs when a phone paired (the list
/// refreshes); `on_close` when the user closes it. Closing it cancels a pairing in progress.
pub fn wifi_panel(
    source: Arc<dyn DeviceSource>,
    on_paired: Rc<dyn Fn()>,
    on_close: Rc<dyn Fn()>,
) -> impl IntoElement {
    let pairing = signal(Pairing::Idle);
    let outcome = signal(None::<Outcome>);
    let in_flight: Rc<RefCell<Option<AbortHandle>>> = Rc::new(RefCell::new(None));
    // Bumped by each start and cancel: a pairing whose generation passed is dropped.
    let generation = Rc::new(Cell::new(0u64));
    let cancel_in_flight = {
        let (in_flight, generation) = (in_flight.clone(), generation.clone());
        move || {
            generation.set(generation.get().wrapping_add(1));
            if let Some(handle) = in_flight.borrow_mut().take() {
                handle.abort();
            }
        }
    };
    cleanup(cancel_in_flight.clone());
    {
        let on_close = on_close.clone();
        on_key("escape", move |_| on_close());
    }

    let owner = Owner::current();
    let start = {
        let (in_flight, generation) = (in_flight.clone(), generation.clone());
        move || {
            generation.set(generation.get().wrapping_add(1));
            let mine = generation.get();
            outcome.set(None);
            let Some((code, qr)) = new_pairing() else {
                outcome.set(Some(Outcome::Failed(t(Key::WifiQrFailed).to_owned())));
                return;
            };
            pairing.set(Pairing::Waiting { qr });
            announce_for_accessibility(t(Key::WifiWaiting).to_owned());
            let pair = source.clone().pair_by_qr(code);
            let (in_flight, generation, on_paired) =
                (in_flight.clone(), generation.clone(), on_paired.clone());
            owner.run(|| {
                spawn(async move {
                    if generation.get() != mine {
                        return;
                    }
                    let handle = background(pair);
                    *in_flight.borrow_mut() = Some(handle.abort_handle());
                    let joined = handle.await;
                    in_flight.borrow_mut().take();
                    if generation.get() != mine {
                        return;
                    }
                    let ended = match joined {
                        Ok(Ok(message)) => {
                            on_paired();
                            Outcome::Done(message)
                        }
                        Ok(Err(message)) => Outcome::Failed(message),
                        Err(error) if error.is_cancelled() => return,
                        Err(error) => {
                            log::error!("wifi pairing task failed: {error}");
                            Outcome::Failed(t(Key::WifiCancelled).to_owned())
                        }
                    };
                    announce_for_accessibility(match &ended {
                        Outcome::Done(message) | Outcome::Failed(message) => message.clone(),
                    });
                    pairing.set(Pairing::Idle);
                    outcome.set(Some(ended));
                })
            });
        }
    };
    let cancel = move || {
        cancel_in_flight();
        pairing.set(Pairing::Idle);
        outcome.set(Some(Outcome::Done(t(Key::WifiCancelled).to_owned())));
    };

    let waiting = computed(move || matches!(pairing.get(), Pairing::Waiting { .. }));
    view()
        .absolute()
        .inset_0()
        .items_center()
        .justify_center()
        .p_6()
        .bg(rgba(0x0000_0066))
        .child(
            view()
                .role(AccessibilityRole::Group)
                .label(t(Key::WifiTitle))
                .w(px(380.0))
                .max_w(relative(1.0))
                .p_5()
                .gap_3()
                .rounded(move || theme().radius)
                .border_1()
                .border_color(move || theme().border)
                .bg(move || theme().card)
                .child(
                    text(t(Key::WifiTitle))
                        .role(AccessibilityRole::Header)
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_size(px(16.0))
                        .text_color(move || theme().card_foreground),
                )
                .child(dynamic(move || {
                    if waiting.get() {
                        waiting_for_phone(pairing, cancel.clone()).into_element()
                    } else {
                        intro(start.clone()).into_element()
                    }
                }))
                .child(when(
                    move || outcome.with(Option::is_some),
                    move || outcome_line(outcome),
                ))
                .child(
                    view()
                        .flex_row()
                        .justify_end()
                        .child(secondary_button(t(Key::Close), move || on_close())),
                ),
        )
}

fn intro(start: impl Fn() + 'static) -> impl IntoElement {
    view()
        .gap_3()
        .child(text(t(Key::WifiIntro)).text_color(move || theme().muted_foreground))
        .child(
            view().flex_row().child(
                button()
                    .on_press(start)
                    .px_4()
                    .py_2()
                    .rounded(move || theme().radius)
                    .bg(move || theme().primary)
                    .active(|s| s.opacity(0.6))
                    .child(text(t(Key::WifiShowQr)).text_color(move || theme().primary_foreground)),
            ),
        )
}

fn waiting_for_phone(pairing: Signal<Pairing>, cancel: impl Fn() + 'static) -> impl IntoElement {
    let qr = pairing.with_untracked(|pairing| match pairing {
        Pairing::Waiting { qr } => qr.clone(),
        Pairing::Idle => String::new(),
    });
    view()
        .gap_3()
        .child(
            view().items_center().child(
                svg(ImageSrc::svg_markup(&qr))
                    .role(AccessibilityRole::Image)
                    .label(t(Key::WifiQrLabel))
                    .w(px(176.0))
                    .h(px(176.0)),
            ),
        )
        .child(step(t(Key::WifiStep1)))
        .child(step(t(Key::WifiStep2)))
        .child(
            view()
                .flex_row()
                .items_center()
                .justify_between()
                .gap_2()
                .child(
                    text(t(Key::WifiWaiting))
                        .text_size(px(12.0))
                        .text_color(move || theme().muted_foreground),
                )
                .child(secondary_button(t(Key::Cancel), cancel)),
        )
}

fn step(words: &'static str) -> impl IntoElement {
    text(words)
        .text_size(px(13.0))
        .text_color(move || theme().card_foreground)
}

fn outcome_line(outcome: Signal<Option<Outcome>>) -> impl IntoElement {
    let failed = move || outcome.with(|outcome| matches!(outcome, Some(Outcome::Failed(_))));
    text(move || {
        outcome.with(|outcome| match outcome {
            Some(Outcome::Done(message) | Outcome::Failed(message)) => message.clone(),
            None => String::new(),
        })
    })
    .role(AccessibilityRole::Alert)
    .text_size(px(13.0))
    .text_color(move || {
        let theme = theme();
        if failed() {
            theme.destructive
        } else {
            theme.color("success").unwrap_or(theme.chart_2)
        }
    })
}

fn secondary_button(label: &'static str, on_press: impl Fn() + 'static) -> impl IntoElement {
    button()
        .on_press(on_press)
        .px_4()
        .py_2()
        .rounded(move || theme().radius)
        .border_1()
        .border_color(move || theme().border)
        .active(|s| s.opacity(0.6))
        .child(text(label).text_color(move || theme().foreground))
}
