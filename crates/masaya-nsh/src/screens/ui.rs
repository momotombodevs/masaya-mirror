//! The pieces every screen is built from, so the app has one look: text sizes, buttons, the
//! scrim and card of a dialog, a panel's header and the screen of a failure. It also holds the
//! signals a window's screens follow: the settings and the app's language.

use nsh_base::{ButtonElement, button, theme};
use nsh_core::element::ImageSrc;
use nsh_core::prelude::*;

use crate::i18n::{Key, Locale, locale_for, t};
use crate::settings::{Settings, SettingsHub};

/// Text sizes, in points, from a chip's caption to a window's title.
pub(crate) const CAPTION: f32 = 11.0;
pub(crate) const SMALL: f32 = 12.0;
pub(crate) const BODY: f32 = 13.0;
const HEADING: f32 = 16.0;

/// How dark the scrim under a dialog or over the video is: black at 60%.
const SCRIM: u32 = 0x0000_0099;

/// A Lucide-style chevron, for a select's trigger.
pub(crate) const CHEVRON_DOWN: &str = r#"<path d="m6 9 6 6 6-6"/>"#;

/// Starts `task` under `owner`, so it is cancelled with the owner (the window, or its screen).
pub(crate) fn spawn_owned(owner: Owner, task: impl Future<Output = ()> + 'static) {
    owner.run(|| spawn(task));
}

/// The settings as a signal of this window's engine: it follows every change, whichever window
/// (or the menu) made it.
pub(crate) fn live_settings(hub: &SettingsHub) -> Signal<Settings> {
    // Subscribed before the first read, so a change in between is not missed.
    let mut changes = hub.subscribe();
    let settings = signal(changes.borrow_and_update().clone());
    spawn(async move {
        while changes.changed().await.is_ok() {
            let next = changes.borrow_and_update().clone();
            settings.set(next);
        }
    });
    settings
}

/// The app's language in this window: what shows text redraws when it changes.
pub(crate) fn live_locale(settings: Signal<Settings>) -> Memo<Locale> {
    computed(move || settings.with(locale_for))
}

/// The green of a success: an app theme may name one, else chart 2 (nsh-base has no token).
pub(crate) fn success_color() -> AdaptiveColor {
    let theme = theme();
    theme.color("success").unwrap_or(theme.chart_2)
}

/// A screen's content in the middle of what is left of the window.
pub(crate) fn centered() -> View {
    view()
        .flex_1()
        .items_center()
        .justify_center()
        .gap_3()
        .p_6()
}

/// The title of a screen or a dialog, a header for screen readers.
pub(crate) fn title(key: Key) -> Text {
    text(t(key))
        .role(AccessibilityRole::Header)
        .font_weight(FontWeight::SEMIBOLD)
        .text_size(px(HEADING))
        .text_color(move || theme().foreground)
}

/// Text that explains, in the quieter color.
pub(crate) fn muted(content: impl IntoReactive<SharedString>) -> Text {
    text(content).text_color(move || theme().muted_foreground)
}

/// A failure the user should see at once, read out as an alert.
pub(crate) fn error_text(content: impl IntoReactive<SharedString>) -> Text {
    text(content)
        .role(AccessibilityRole::Alert)
        .text_size(px(SMALL))
        .text_color(move || theme().destructive)
}

/// A screen's or a panel's bar at the top: its title, and `trailing` (a Close button) at the end.
pub(crate) fn panel_header(key: Key, trailing: Option<AnyElement>) -> View {
    let header = view()
        .flex_row()
        .items_center()
        .justify_between()
        .gap_3()
        .px_4()
        .py_3()
        .border_b_1()
        .border_b_color(move || theme().border)
        .child(title(key));
    match trailing {
        Some(trailing) => header.child(trailing),
        None => header,
    }
}

fn button_base(on_press: impl Fn() + 'static) -> ButtonElement {
    button()
        .on_press(on_press)
        .px_4()
        .py_2()
        .rounded(move || theme().radius)
        .active(|s| s.opacity(0.6))
        .disabled_style(|s| s.opacity(0.5))
}

/// The main action of a screen or a dialog.
pub(crate) fn primary_button(
    label: impl IntoReactive<SharedString>,
    on_press: impl Fn() + 'static,
) -> ButtonElement {
    button_base(on_press)
        .bg(move || theme().primary)
        .child(text(label).text_color(move || theme().primary_foreground))
}

/// A bordered button for the actions next to the main one.
pub(crate) fn secondary_button(
    label: impl IntoReactive<SharedString>,
    on_press: impl Fn() + 'static,
) -> ButtonElement {
    button_base(on_press)
        .border_1()
        .border_color(move || theme().border)
        .hover(|s| s.bg(theme().accent))
        .child(text(label).text_color(move || theme().foreground))
}

/// An action that loses something (settings put back to their defaults).
pub(crate) fn destructive_button(
    label: impl IntoReactive<SharedString>,
    on_press: impl Fn() + 'static,
) -> ButtonElement {
    button_base(on_press)
        .border_1()
        .border_color(move || theme().destructive)
        .child(text(label).text_color(move || theme().destructive))
}

/// An action that reads as a link: underlined text in the primary color.
pub(crate) fn link_button(
    label: impl IntoReactive<SharedString>,
    on_press: impl Fn() + 'static,
) -> ButtonElement {
    button()
        .on_press(on_press)
        .px_2()
        .py_1()
        .rounded(move || theme().radius)
        .hover(|s| s.bg(theme().accent))
        .active(|s| s.opacity(0.6))
        .child(
            text(label)
                .underline()
                .text_size(px(BODY))
                .text_color(move || theme().primary),
        )
}

/// A row of buttons, wrapping on a narrow window.
pub(crate) fn actions(buttons: impl IntoIterator<Item = AnyElement>) -> View {
    view()
        .flex_row()
        .flex_wrap()
        .justify_center()
        .gap_2()
        .children(buttons)
}

/// An icon of 24×24 strokes (`shapes`), drawn `size` points wide in the text's color.
pub(crate) fn icon(shapes: &str, size: f32, color: impl Fn() -> AdaptiveColor + 'static) -> Svg {
    svg(ImageSrc::svg_markup(&icon_markup(shapes, size)))
        .w(px(size))
        .h(px(size))
        .text_color(color)
}

/// The SVG document of an icon made of `shapes`, `size` points wide.
fn icon_markup(shapes: &str, size: f32) -> String {
    format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="{size}" height="{size}" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round">{shapes}</svg>"#
    )
}

/// Dims the whole window under what goes over it.
pub(crate) fn scrim() -> View {
    view().absolute().inset_0().bg(rgba(SCRIM))
}

/// `card` over a dimmed window; a press on the dim part calls `on_dismiss`, as Escape does.
pub(crate) fn modal(on_dismiss: impl Fn() + 'static, card: View) -> View {
    view()
        .absolute()
        .inset_0()
        .items_center()
        .justify_center()
        .p_6()
        .child(scrim().focusable(false).on_press(on_dismiss))
        .child(card)
}

/// A dialog's card, named `label` for screen readers.
pub(crate) fn dialog(label: Key) -> View {
    view()
        .role(AccessibilityRole::Group)
        .label(t(label))
        .p_5()
        .gap_3()
        .rounded(move || theme().radius)
        .border_1()
        .border_color(move || theme().border)
        .bg(move || theme().card)
}

/// What went wrong and what the user can do about it.
pub(crate) struct Problem {
    pub title: Key,
    /// adb's or the stream's own words, under the title; nothing when empty.
    pub detail: Memo<String>,
    /// What to do about it.
    pub hint: Option<Key>,
    /// Screen readers hear it as an alert (when nothing announces it already).
    pub alert: bool,
    pub actions: Vec<AnyElement>,
}

/// A failure's screen: its title, the detail, the hint and the actions, in the middle.
pub(crate) fn problem(problem: Problem) -> View {
    let Problem {
        title: key,
        detail,
        hint,
        alert,
        actions: buttons,
    } = problem;
    let mut screen = centered();
    if alert {
        screen = screen.role(AccessibilityRole::Alert);
    }
    screen
        .child(title(key).text_center())
        .child(when(
            move || detail.with(|detail| !detail.is_empty()),
            move || {
                muted(move || detail.get())
                    .text_center()
                    .text_size(px(SMALL))
            },
        ))
        .children(hint.map(|hint| muted(t(hint)).text_center().max_w(px(420.0))))
        .child(actions(buttons))
}
