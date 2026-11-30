//! What shows over a mirror's video: the passing status message and the reconnect in progress.

use std::rc::Rc;

use nsh_base::{button, theme};
use nsh_core::prelude::*;

use crate::i18n::{self, Key, t};
use crate::screens::ui;
use crate::state::MirrorView;
use crate::status::{STATUS_TIMEOUT, StatusMessage};

/// A window's status line: a message for the user and the screen reader, shown in a pill over
/// the video. Cheap to copy; made under the screen's owner, its timers live as long as it.
#[derive(Clone, Copy)]
pub(crate) struct StatusLine {
    message: Signal<StatusMessage>,
    owner: Owner,
}

impl StatusLine {
    /// Under the current owner (call it while the screen's component runs).
    pub(crate) fn new() -> Self {
        Self {
            message: signal(StatusMessage::default()),
            owner: Owner::current(),
        }
    }

    /// Shows `message` for a while, unless another replaces it.
    pub(crate) fn show(self, message: &str) {
        announce_for_accessibility(message.to_owned());
        let mut token = 0;
        self.message.update(|status| token = status.show(message));
        self.owner.run(|| {
            spawn(async move {
                timer(STATUS_TIMEOUT).await;
                self.message.update(|status| {
                    status.expire(token);
                });
            })
        });
    }

    /// Shows `message` until the next one.
    pub(crate) fn hold(self, message: &str) {
        announce_for_accessibility(message.to_owned());
        self.message.update(|status| {
            status.show(message);
        });
    }

    pub(crate) fn clear(self) {
        self.message.update(StatusMessage::clear);
    }

    /// The message shown, empty for none.
    pub(crate) fn text(self) -> String {
        self.message.with(StatusMessage::text)
    }

    /// The pill at the top of the stage, over the video: it shows at any window width, where the
    /// toolbar's buttons leave no room.
    pub(crate) fn pill(self) -> impl IntoElement {
        let message = move || self.text();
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
                                .text_size(px(ui::SMALL))
                                .text_color(move || theme().popover_foreground),
                        )
                },
            ))
    }
}

/// Over the video's last frame while the stream comes back: what happened, which attempt runs,
/// and a way to close the window instead of waiting.
pub(crate) fn reconnecting_overlay(
    state: Signal<MirrorView>,
    on_close: Rc<dyn Fn()>,
) -> impl IntoElement {
    ui::scrim()
        .items_center()
        .justify_center()
        .gap_3()
        .p_6()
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
                        i18n::reconnect_attempt(*attempt, *max)
                    }
                    _ => String::new(),
                })
            })
            .text_center()
            .text_size(px(ui::SMALL))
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
