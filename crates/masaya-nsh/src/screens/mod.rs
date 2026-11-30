pub mod capture;
pub mod controller;
pub mod devices;
pub mod mirror;
pub mod recording;
pub mod settings;
pub mod toolbar;
pub mod wifi;

use nsh_base::{button, theme};
use nsh_core::prelude::*;

use crate::i18n::{Locale, locale_for};
use crate::settings::{Settings, SettingsHub};

/// The settings as a signal of this window's engine: it follows every change, whichever window
/// (or the menu) made it.
pub fn live_settings(hub: &SettingsHub) -> Signal<Settings> {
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

/// A bordered button for the action next to the main one.
pub fn secondary_button(label: &'static str, on_press: impl Fn() + 'static) -> AnyElement {
    button()
        .on_press(on_press)
        .px_4()
        .py_2()
        .rounded(move || theme().radius)
        .border_1()
        .border_color(move || theme().border)
        .active(|s| s.opacity(0.6))
        .child(text(label).text_color(move || theme().foreground))
        .into_element()
}

/// The app's language in this window: what shows text redraws when it changes.
pub fn live_locale(settings: Signal<Settings>) -> Memo<Locale> {
    computed(move || settings.with(locale_for))
}
