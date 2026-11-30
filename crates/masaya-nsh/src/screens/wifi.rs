//! The Wi-Fi panel over the device list: pair a phone by scanning a QR. The pairing itself is
//! [`masaya_core::adb::pairing`].

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;

use masaya_core::Msg;
use masaya_core::adb::pairing::PairingCode;
use nsh_base::theme;
use nsh_core::element::ImageSrc;
use nsh_core::prelude::*;
use tokio::task::AbortHandle;

use crate::i18n::{self, Key, t};
use crate::screens::ui;
use crate::source::DeviceSource;

/// How the last pairing ended, under the panel's action.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Outcome {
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
/// refreshes); `on_close` when the user closes it (its Close button, or a press beside it). Closing
/// it cancels a pairing in progress.
pub(crate) fn wifi_panel(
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
    let card = ui::dialog(Key::WifiTitle)
        .w(px(380.0))
        .max_w(relative(1.0))
        .child(ui::title(Key::WifiTitle))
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
        .child({
            let on_close = on_close.clone();
            view()
                .flex_row()
                .justify_end()
                .child(ui::secondary_button(t(Key::Close), move || on_close()))
        });
    ui::modal(move || on_close(), card)
}

fn intro(start: impl Fn() + 'static) -> impl IntoElement {
    view().gap_3().child(ui::muted(t(Key::WifiIntro))).child(
        view()
            .flex_row()
            .child(ui::primary_button(t(Key::WifiShowQr), start)),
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
                .child(ui::muted(t(Key::WifiWaiting)).text_size(px(ui::SMALL)))
                .child(ui::secondary_button(t(Key::Cancel), cancel)),
        )
}

fn step(words: &'static str) -> impl IntoElement {
    text(words)
        .text_size(px(ui::BODY))
        .text_color(move || theme().card_foreground)
}

/// Announced when it changes (`wifi_panel` does), so it has no alert role of its own.
fn outcome_line(outcome: Signal<Option<Outcome>>) -> impl IntoElement {
    text(move || outcome.with(|outcome| outcome.as_ref().map(Outcome::text).unwrap_or_default()))
        .text_size(px(ui::BODY))
        .text_color(move || {
            outcome.with(|outcome| match outcome {
                Some(Outcome::Failed(_)) => theme().destructive,
                Some(Outcome::Done(_)) => ui::success_color(),
                Some(Outcome::Cancelled) | None => theme().muted_foreground,
            })
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_current_pairing_keeps_its_task() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        let task = || {
            runtime.block_on(async { tokio::spawn(std::future::pending::<()>()).abort_handle() })
        };
        let current = CurrentPairing::default();
        let first = current.stop();
        current.run(first, task());
        let second = current.stop();
        current.run(second, task());

        let late = task();
        current.run(first, late.clone());
        current.finished(first);
        assert!(
            current.task.borrow().is_some(),
            "the second pairing stays cancellable"
        );
        runtime.block_on(async {
            for _ in 0..10 {
                tokio::task::yield_now().await;
            }
        });
        assert!(
            late.is_finished(),
            "a stale pairing's task is aborted at once"
        );

        current.finished(second);
        assert!(current.task.borrow().is_none());
    }
}
