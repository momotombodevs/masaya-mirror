//! The Wi-Fi panel over the device list: pair a phone by scanning a QR. Ports
//! `WifiConnectDialog.tsx` and `QrPairingPanel.tsx`; the pairing itself is
//! [`masaya_core::adb::pairing`].

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;

use masaya_core::Msg;
use masaya_core::adb::pairing::PairingCode;
use nsh_base::{button, theme};
use nsh_core::element::ImageSrc;
use nsh_core::prelude::*;
use tokio::task::AbortHandle;

use crate::i18n::{self, Key, t};
use crate::screens::secondary_button;
use crate::source::DeviceSource;

/// How the last pairing ended, under the panel's action.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    Done(String),
    Cancelled,
    Failed(String),
}

impl Outcome {
    fn text(&self) -> String {
        match self {
            Self::Done(message) | Self::Failed(message) => message.clone(),
            Self::Cancelled => t(Key::WifiCancelled).to_owned(),
        }
    }
}

/// The one pairing that may run: a stale one neither shows its result nor touches the
/// current one's task.
#[derive(Clone, Default)]
struct CurrentPairing {
    generation: Rc<Cell<u64>>,
    task: Rc<RefCell<Option<AbortHandle>>>,
}

impl CurrentPairing {
    fn stop(&self) -> u64 {
        let next = self.generation.get().wrapping_add(1);
        self.generation.set(next);
        if let Some(task) = self.task.borrow_mut().take() {
            task.abort();
        }
        next
    }

    fn is_current(&self, generation: u64) -> bool {
        self.generation.get() == generation
    }

    fn run(&self, generation: u64, task: AbortHandle) {
        if self.is_current(generation) {
            *self.task.borrow_mut() = Some(task);
        } else {
            task.abort();
        }
    }

    fn finished(&self, generation: u64) {
        if self.is_current(generation) {
            self.task.borrow_mut().take();
        }
    }
}

#[cfg(target_os = "macos")]
fn new_pairing() -> Option<(PairingCode, String)> {
    let code = PairingCode::generate(crate::macos::random::random_below);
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
    let qr_to_scan = signal(None::<String>);
    let outcome = signal(None::<Outcome>);
    let current = CurrentPairing::default();
    {
        let current = current.clone();
        cleanup(move || {
            current.stop();
        });
    }
    {
        let on_close = on_close.clone();
        on_key("escape", move |_| on_close());
    }

    let owner = Owner::current();
    let start = {
        let current = current.clone();
        move || {
            let mine = current.stop();
            outcome.set(None);
            let Some((code, svg)) = new_pairing() else {
                outcome.set(Some(Outcome::Failed(t(Key::WifiQrFailed).to_owned())));
                return;
            };
            qr_to_scan.set(Some(svg));
            announce_for_accessibility(t(Key::WifiWaiting).to_owned());
            let pair = source.clone().pair_by_qr(code);
            let (current, on_paired) = (current.clone(), on_paired.clone());
            owner.run(|| {
                spawn(async move {
                    if !current.is_current(mine) {
                        return;
                    }
                    let task = background(pair);
                    current.run(mine, task.abort_handle());
                    let joined = task.await;
                    if !current.is_current(mine) {
                        return;
                    }
                    current.finished(mine);
                    let ended = match joined {
                        Ok(Ok(message)) => {
                            on_paired();
                            Outcome::Done(message)
                        }
                        Ok(Err(message)) => Outcome::Failed(message),
                        Err(error) => {
                            log::error!("wifi pairing task failed: {error}");
                            Outcome::Failed(Msg::AdbUnknown.text(i18n::locale()))
                        }
                    };
                    announce_for_accessibility(ended.text());
                    qr_to_scan.set(None);
                    outcome.set(Some(ended));
                })
            });
        }
    };
    let cancel = move || {
        current.stop();
        qr_to_scan.set(None);
        announce_for_accessibility(Outcome::Cancelled.text());
        outcome.set(Some(Outcome::Cancelled));
    };

    let waiting = computed(move || qr_to_scan.with(Option::is_some));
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
                        let svg = qr_to_scan.get_untracked().unwrap_or_default();
                        waiting_for_phone(&svg, cancel.clone()).into_element()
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

fn waiting_for_phone(qr: &str, cancel: impl Fn() + 'static) -> impl IntoElement {
    view()
        .gap_3()
        .child(
            view().items_center().child(
                svg(ImageSrc::svg_markup(qr))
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

/// Announced when it changes (`wifi_panel` does), so it has no alert role of its own.
fn outcome_line(outcome: Signal<Option<Outcome>>) -> impl IntoElement {
    text(move || outcome.with(|outcome| outcome.as_ref().map(Outcome::text).unwrap_or_default()))
        .text_size(px(13.0))
        .text_color(move || {
            let theme = theme();
            outcome.with(|outcome| match outcome {
                Some(Outcome::Failed(_)) => theme.destructive,
                Some(Outcome::Done(_)) => theme.color("success").unwrap_or(theme.chart_2),
                Some(Outcome::Cancelled) | None => theme.muted_foreground,
            })
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn task() -> AbortHandle {
        tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap()
            .block_on(async { tokio::spawn(std::future::pending::<()>()).abort_handle() })
    }

    #[test]
    fn a_stale_pairing_cannot_drop_the_current_ones_task() {
        let current = CurrentPairing::default();
        let first = current.stop();
        current.run(first, task());
        let second = current.stop();
        current.run(second, task());
        current.finished(first);
        assert!(
            current.task.borrow().is_some(),
            "the second pairing stays cancellable"
        );
        current.finished(second);
        assert!(current.task.borrow().is_none());
    }

    #[test]
    fn a_task_that_starts_after_a_stop_is_aborted_at_once() {
        let current = CurrentPairing::default();
        let first = current.stop();
        current.stop();
        let late = task();
        current.run(first, late.clone());
        assert!(current.task.borrow().is_none());
        assert!(late.is_finished() || !current.is_current(first));
    }
}
