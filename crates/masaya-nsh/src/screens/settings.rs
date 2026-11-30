//! The settings panel over a mirror window's video (⌘, or the toolbar's gear). Ports
//! `SettingsPanel.tsx`: the window, image quality, the phone's own options and support. Every
//! change is saved at once; a change to the video, the audio or the clipboard reconnects the
//! mirror, as Electron's did, so it applies to the session on screen.

use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use masaya_core::adb::{DeviceSettingKey, DeviceSettings};
use masaya_core::scrcpy::VideoCodec;
use nsh_base::{SelectItem, button, select, switch, theme};
use nsh_core::prelude::*;

use crate::i18n::{Key, t};
use crate::mirror::codec::hevc_supported;
use crate::preferences::{self, QualityPreset};
use crate::screens::secondary_button;
use crate::settings::{CaptureAction, Language, RecordingFormat, Settings, SettingsHub};
use crate::source::DeviceSource;

const COPIED_FOR: Duration = Duration::from_secs(2);

/// Whether a change needs the mirror to reconnect: scrcpy reads these when the session starts.
pub fn restarts_the_mirror(before: &Settings, after: &Settings) -> bool {
    before.mirror != after.mirror
        || before.audio != after.audio
        || before.clipboard_sync != after.clipboard_sync
}

/// Puts back what Electron's "Reset to defaults" did: the window's options and the video.
/// Audio, the clipboard and the language stay as the user left them.
pub fn reset(settings: &mut Settings) {
    let defaults = Settings::default();
    settings.navigation_bar = defaults.navigation_bar;
    settings.always_on_top = defaults.always_on_top;
    settings.show_clicks = defaults.show_clicks;
    settings.capture_action = defaults.capture_action;
    settings.recording_format = defaults.recording_format;
    settings.mirror = defaults.mirror;
}

/// Saves a change to the settings.
type Save = Rc<dyn Fn(Box<dyn FnOnce(&mut Settings) + Send>)>;

/// What the panel needs from its window.
pub struct PanelContext {
    pub serial: String,
    pub source: Arc<dyn DeviceSource>,
    pub settings: Signal<Settings>,
    /// The mirror reconnects with the saved settings.
    pub restart_mirror: Rc<dyn Fn()>,
    pub on_close: Rc<dyn Fn()>,
}

fn saver(restart_mirror: Rc<dyn Fn()>) -> Save {
    let owner = Owner::current();
    Rc::new(move |change| {
        let restart_mirror = restart_mirror.clone();
        owner.run(|| {
            spawn(async move {
                match SettingsHub::global().change_async(change).await {
                    Ok((before, after)) if restarts_the_mirror(&before, &after) => {
                        log::info!("settings: the mirror reconnects with the new settings");
                        restart_mirror()
                    }
                    Ok(_) => {}
                    Err(error) => log::error!("settings: the save task failed: {error}"),
                }
            })
        });
    })
}

pub fn settings_panel(context: PanelContext) -> impl IntoElement {
    let PanelContext {
        serial,
        source,
        settings,
        restart_mirror,
        on_close,
    } = context;
    let save = saver(restart_mirror);

    view()
        .absolute()
        .inset_0()
        .bg(move || theme().background)
        .role(AccessibilityRole::Group)
        .label(t(Key::SettingsTitle))
        .child(
            view()
                .flex_row()
                .items_center()
                .justify_between()
                .px_4()
                .py_3()
                .border_b_1()
                .border_b_color(move || theme().border)
                .child(
                    text(t(Key::SettingsTitle))
                        .role(AccessibilityRole::Header)
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_size(px(16.0))
                        .text_color(move || theme().foreground),
                )
                .child(secondary_button(t(Key::Close), move || on_close())),
        )
        .child(
            scroll().flex_1().child(
                view()
                    .p_4()
                    .gap_5()
                    .child(window_section(settings, save.clone()))
                    .child(quality_section(settings, save.clone()))
                    .child(device_section(
                        settings,
                        save.clone(),
                        serial,
                        source.clone(),
                    ))
                    .child(support_section(source))
                    .child(
                        view().flex_row().child(
                            button()
                                .on_press(move || save(Box::new(reset)))
                                .px_4()
                                .py_2()
                                .rounded(move || theme().radius)
                                .border_1()
                                .border_color(move || theme().destructive)
                                .active(|s| s.opacity(0.6))
                                .child(
                                    text(t(Key::ResetDefaults))
                                        .text_color(move || theme().destructive),
                                ),
                        ),
                    ),
            ),
        )
}

fn section(title: Key) -> View {
    view().gap_2().child(
        text(t(title))
            .role(AccessibilityRole::Header)
            .font_weight(FontWeight::SEMIBOLD)
            .text_size(px(13.0))
            .text_color(move || theme().muted_foreground),
    )
}

fn row(label: Key, hint: Option<Key>, control: AnyElement) -> impl IntoElement {
    view()
        .flex_row()
        .items_center()
        .justify_between()
        .gap_3()
        .py_1()
        .child(
            view()
                .flex_1()
                .min_w(px(0.0))
                .gap(px(2.0))
                .child(text(t(label)).text_color(move || theme().foreground))
                .child(when(
                    move || hint.is_some(),
                    move || {
                        text(hint.map(t).unwrap_or_default())
                            .text_size(px(12.0))
                            .text_color(move || theme().muted_foreground)
                    },
                )),
        )
        .child(view().flex_shrink_0().child(control))
}

fn toggle(
    label: Key,
    checked: impl Fn() -> bool + 'static,
    disabled: impl Fn() -> bool + 'static,
    on_change: impl Fn(bool) + 'static,
) -> AnyElement {
    switch()
        .accessibility_label(t(label))
        .checked(checked)
        .disabled(disabled)
        .on_change(move |on: &bool| on_change(*on))
        .track_class("w-9 h-5 rounded-full bg-muted checked:bg-primary disabled:opacity-40 justify-center px-0.5")
        .thumb_class("w-4 h-4 rounded-full bg-background shadow checked:translate-x-4")
        .into_element()
}

fn setting_switch(
    settings: Signal<Settings>,
    save: Save,
    label: Key,
    hint: Option<Key>,
    read: fn(&Settings) -> bool,
    write: fn(&mut Settings, bool),
) -> impl IntoElement {
    row(
        label,
        hint,
        toggle(
            label,
            move || settings.with(read),
            || false,
            move |on| save(Box::new(move |settings| write(settings, on))),
        ),
    )
}

fn choice(
    label: Key,
    items: impl Fn() -> Vec<SelectItem> + 'static,
    value: impl Fn() -> String + 'static,
    on_change: impl Fn(&str) + 'static,
) -> AnyElement {
    let items = Rc::new(items);
    let value = Rc::new(value);
    let chosen = {
        let (items, value) = (items.clone(), value.clone());
        move || {
            let value = value();
            items()
                .into_iter()
                .find(|item| *item.value == *value)
                .map(|item| item.title.to_string())
                .unwrap_or(value)
        }
    };
    let trigger = view()
        .flex_row()
        .items_center()
        .justify_between()
        .gap_2()
        .min_w(px(180.0))
        .px_3()
        .py(px(6.0))
        .rounded(move || theme().radius)
        .border_1()
        .border_color(move || theme().border)
        .bg(move || theme().background)
        .child(
            text(chosen)
                .truncate()
                .text_size(px(13.0))
                .text_color(move || theme().foreground),
        )
        .child(
            text("⌄")
                .text_size(px(12.0))
                .text_color(move || theme().muted_foreground),
        );
    select()
        .accessibility_label(t(label))
        .items(move || items())
        .value(move || SharedString::from(value()))
        .on_change(move |value: &Option<SharedString>| {
            if let Some(value) = value {
                on_change(value);
            }
        })
        .trigger(trigger)
        .popup_class("rounded-md border border-border bg-popover p-1")
        .item_class("px-3 py-1.5 rounded-sm focus:bg-accent selected:font-medium")
        .into_element()
}

fn window_section(settings: Signal<Settings>, save: Save) -> impl IntoElement {
    let capture = {
        let save = save.clone();
        choice(
            Key::SettingCaptureAction,
            || {
                vec![
                    SelectItem::new("preview", t(Key::CapturePreview)),
                    SelectItem::new("copy", t(Key::CaptureToClipboard)),
                    SelectItem::new("save", t(Key::CaptureToFile)),
                ]
            },
            move || {
                settings
                    .with(|settings| match settings.capture_action {
                        CaptureAction::Preview => "preview",
                        CaptureAction::Copy => "copy",
                        CaptureAction::Save => "save",
                    })
                    .to_owned()
            },
            move |value| {
                let action = match value {
                    "copy" => CaptureAction::Copy,
                    "save" => CaptureAction::Save,
                    _ => CaptureAction::Preview,
                };
                save(Box::new(move |settings| settings.capture_action = action));
            },
        )
    };
    let format = {
        let save = save.clone();
        choice(
            Key::SettingRecordingFormat,
            || {
                vec![
                    SelectItem::new("video", t(Key::FormatVideo)),
                    SelectItem::new("gif", t(Key::FormatGif)),
                ]
            },
            move || {
                settings
                    .with(|settings| match settings.recording_format {
                        RecordingFormat::Video => "video",
                        RecordingFormat::Gif => "gif",
                    })
                    .to_owned()
            },
            move |value| {
                let format = if value == "gif" {
                    RecordingFormat::Gif
                } else {
                    RecordingFormat::Video
                };
                save(Box::new(move |settings| settings.recording_format = format));
            },
        )
    };
    let language = {
        let save = save.clone();
        choice(
            Key::SettingLanguage,
            || {
                vec![
                    SelectItem::new("system", t(Key::LanguageSystem)),
                    SelectItem::new("es", "Español"),
                    SelectItem::new("en", "English"),
                ]
            },
            move || {
                settings
                    .with(|settings| match settings.language {
                        Language::System => "system",
                        Language::Es => "es",
                        Language::En => "en",
                    })
                    .to_owned()
            },
            move |value| {
                let language = match value {
                    "es" => Language::Es,
                    "en" => Language::En,
                    _ => Language::System,
                };
                save(Box::new(move |settings| settings.language = language));
            },
        )
    };
    section(Key::SectionWindow)
        .child(setting_switch(
            settings,
            save.clone(),
            Key::SettingNavigationBar,
            None,
            |s| s.navigation_bar,
            |s, on| s.navigation_bar = on,
        ))
        .child(setting_switch(
            settings,
            save.clone(),
            Key::SettingAlwaysOnTop,
            None,
            |s| s.always_on_top,
            |s, on| s.always_on_top = on,
        ))
        .child(setting_switch(
            settings,
            save,
            Key::SettingShowClicks,
            Some(Key::HintShowClicks),
            |s| s.show_clicks,
            |s, on| s.show_clicks = on,
        ))
        .child(row(Key::SettingCaptureAction, None, capture))
        .child(row(Key::SettingRecordingFormat, None, format))
        .child(row(Key::SettingLanguage, None, language))
}

fn preset_button(settings: Signal<Settings>, save: Save, preset: QualityPreset) -> AnyElement {
    let label = t(match preset {
        QualityPreset::Balanced => Key::PresetBalanced,
        QualityPreset::High => Key::PresetHigh,
        QualityPreset::Maximum => Key::PresetMaximum,
    });
    let active =
        move || settings.with(|settings| QualityPreset::of(&settings.mirror)) == Some(preset);
    button()
        .accessibility_label(label)
        .selected(active)
        .on_press(move || {
            let (max_size, bit_rate) = preset.values();
            save(Box::new(move |settings| {
                settings.mirror.max_size = max_size;
                settings.mirror.video_bit_rate = bit_rate;
            }));
        })
        .px_3()
        .py_1()
        .rounded(move || theme().radius)
        .border_1()
        .border_color(move || theme().border)
        .bg(move || {
            if active() {
                theme().primary
            } else {
                theme().background
            }
        })
        .active(|s| s.opacity(0.6))
        .child(text(label).text_color(move || {
            if active() {
                theme().primary_foreground
            } else {
                theme().foreground
            }
        }))
        .into_element()
}

fn quality_section(settings: Signal<Settings>, save: Save) -> impl IntoElement {
    let presets = view()
        .flex_row()
        .gap_2()
        .children(
            QualityPreset::ALL
                .into_iter()
                .map(|preset| preset_button(settings, save.clone(), preset)),
        )
        .into_element();
    let size = {
        let save = save.clone();
        choice(
            Key::SettingMaxSize,
            move || {
                let current = settings.with(|settings| settings.mirror.max_size);
                preferences::with_current(&preferences::MAX_SIZES, current)
                    .into_iter()
                    .map(|size| SelectItem::new(size.to_string(), preferences::size_label(size)))
                    .collect()
            },
            move || settings.with(|settings| settings.mirror.max_size.to_string()),
            move |value| {
                if let Ok(size) = value.parse::<u32>() {
                    save(Box::new(move |settings| settings.mirror.max_size = size));
                }
            },
        )
    };
    let bit_rate = {
        let save = save.clone();
        choice(
            Key::SettingBitRate,
            move || {
                let current = settings.with(|settings| settings.mirror.video_bit_rate);
                preferences::bit_rates(current)
                    .into_iter()
                    .map(|rate| {
                        SelectItem::new(rate.to_string(), preferences::bit_rate_label(rate))
                    })
                    .collect()
            },
            move || settings.with(|settings| settings.mirror.video_bit_rate.to_string()),
            move |value| {
                if let Ok(rate) = value.parse::<u32>() {
                    save(Box::new(move |settings| {
                        settings.mirror.video_bit_rate = rate
                    }));
                }
            },
        )
    };
    let hevc = hevc_supported();
    let codec = choice(
        Key::SettingCodec,
        move || {
            let mut codecs = vec![SelectItem::new("h264", t(Key::CodecH264))];
            if hevc {
                codecs.push(SelectItem::new("h265", t(Key::CodecH265)));
            }
            codecs
        },
        move || {
            settings
                .with(|settings| match settings.mirror.video_codec {
                    VideoCodec::H265 => "h265",
                    _ => "h264",
                })
                .to_owned()
        },
        move |value| {
            let codec = if value == "h265" {
                VideoCodec::H265
            } else {
                VideoCodec::H264
            };
            save(Box::new(move |settings| {
                settings.mirror.video_codec = codec
            }));
        },
    );
    section(Key::SectionQuality)
        .child(
            text(t(Key::HintVideoRestarts))
                .text_size(px(12.0))
                .text_color(move || theme().muted_foreground),
        )
        .child(row(Key::Presets, None, presets))
        .child(row(Key::SettingMaxSize, None, size))
        .child(row(Key::SettingBitRate, None, bit_rate))
        .child(row(
            Key::SettingCodec,
            (!hevc).then_some(Key::HintH265Unsupported),
            codec,
        ))
}

fn device_section(
    settings: Signal<Settings>,
    save: Save,
    serial: String,
    source: Arc<dyn DeviceSource>,
) -> impl IntoElement {
    let phone = signal(None::<DeviceSettings>);
    let failure = signal(None::<&'static str>);
    let owner = Owner::current();
    {
        let (source, serial) = (source.clone(), serial.clone());
        spawn(async move {
            match background(source.device_settings(serial)).await {
                Ok(Ok(read)) => phone.set(Some(read)),
                Ok(Err(error)) => {
                    log::warn!("settings: phone settings not read: {error}");
                    failure.set(Some(t(Key::DeviceSettingsReadFailed)));
                }
                Err(error) => log::error!("settings: the read task failed: {error}"),
            }
        });
    }
    let set_phone = Rc::new(move |key: DeviceSettingKey, on: bool| {
        let (source, serial) = (source.clone(), serial.clone());
        owner.run(|| {
            spawn(async move {
                match background(source.set_device_setting(serial, key, on)).await {
                    Ok(Ok(())) => {
                        failure.set(None);
                        phone.update(|phone| {
                            if let Some(phone) = phone {
                                match key {
                                    DeviceSettingKey::ShowTouches => phone.show_touches = on,
                                    DeviceSettingKey::StayAwake => phone.stay_awake = on,
                                }
                            }
                        });
                    }
                    Ok(Err(error)) => {
                        log::warn!("settings: phone setting not changed: {error}");
                        failure.set(Some(t(Key::DeviceSettingsWriteFailed)));
                    }
                    Err(error) => log::error!("settings: the write task failed: {error}"),
                }
            })
        });
    });
    let phone_switch = move |label: Key, hint: Option<Key>, key: DeviceSettingKey| {
        let set_phone = set_phone.clone();
        row(
            label,
            hint,
            toggle(
                label,
                move || {
                    phone.with(|phone| {
                        phone.is_some_and(|phone| match key {
                            DeviceSettingKey::ShowTouches => phone.show_touches,
                            DeviceSettingKey::StayAwake => phone.stay_awake,
                        })
                    })
                },
                move || phone.with(Option::is_none),
                move |on| set_phone(key, on),
            ),
        )
    };
    section(Key::SectionDevice)
        .child(setting_switch(
            settings,
            save.clone(),
            Key::SettingAudio,
            Some(Key::HintAudio),
            |s| s.audio,
            |s, on| s.audio = on,
        ))
        .child(setting_switch(
            settings,
            save,
            Key::SettingClipboard,
            None,
            |s| s.clipboard_sync,
            |s, on| s.clipboard_sync = on,
        ))
        .child(phone_switch(
            Key::SettingShowTouches,
            Some(Key::HintShowTouches),
            DeviceSettingKey::ShowTouches,
        ))
        .child(phone_switch(
            Key::SettingStayAwake,
            None,
            DeviceSettingKey::StayAwake,
        ))
        .child(when(
            move || failure.with(Option::is_some),
            move || {
                text(move || failure.get().unwrap_or_default())
                    .role(AccessibilityRole::Alert)
                    .text_size(px(12.0))
                    .text_color(move || theme().destructive)
            },
        ))
}

fn support_section(source: Arc<dyn DeviceSource>) -> impl IntoElement {
    let copied = signal(false);
    let copying = signal(false);
    let failure = signal(None::<&'static str>);
    let owner = Owner::current();
    let copy_report = move || {
        if copying.get_untracked() {
            return;
        }
        copying.set(true);
        failure.set(None);
        let source = source.clone();
        owner.run(|| {
            spawn(async move {
                match background(source.diagnostics()).await {
                    Ok(Ok(report)) => {
                        set_clipboard(report);
                        copied.set(true);
                        announce_for_accessibility(t(Key::CopiedShort).to_owned());
                        timer(COPIED_FOR).await;
                        copied.set(false);
                    }
                    Ok(Err(error)) => {
                        log::warn!("diagnostics: the report failed: {error}");
                        failure.set(Some(t(Key::DiagnosticsCopyFailed)));
                    }
                    Err(error) => {
                        log::error!("diagnostics: the report task failed: {error}");
                        failure.set(Some(t(Key::DiagnosticsCopyFailed)));
                    }
                }
                copying.set(false);
            })
        });
    };
    let open_logs = move || {
        failure.set(None);
        owner.run(|| {
            spawn(async move {
                let opened = background(async { open_log_folder() }).await;
                if !matches!(opened, Ok(true)) {
                    failure.set(Some(t(Key::OpenLogsFailed)));
                }
            })
        });
    };
    section(Key::SectionSupport)
        .child(row(
            Key::DiagnosticsCopy,
            Some(Key::DiagnosticsHint),
            action_button(
                move || {
                    if copied.get() {
                        t(Key::CopiedShort)
                    } else {
                        t(Key::Copy)
                    }
                },
                move || copying.get() || copied.get(),
                copy_report,
            ),
        ))
        .child(row(
            Key::OpenLogs,
            None,
            action_button(|| t(Key::Open), || false, open_logs),
        ))
        .child(when(
            move || failure.with(Option::is_some),
            move || {
                text(move || failure.get().unwrap_or_default())
                    .role(AccessibilityRole::Alert)
                    .text_size(px(12.0))
                    .text_color(move || theme().destructive)
            },
        ))
}

fn action_button(
    label: impl Fn() -> &'static str + 'static,
    disabled: impl Fn() -> bool + 'static,
    on_press: impl Fn() + 'static,
) -> AnyElement {
    button()
        .disabled(disabled)
        .on_press(on_press)
        .px_3()
        .py_1()
        .rounded(move || theme().radius)
        .border_1()
        .border_color(move || theme().border)
        .active(|s| s.opacity(0.6))
        .disabled_style(|s| s.opacity(0.5))
        .child(text(label).text_color(move || theme().foreground))
        .into_element()
}

fn open_log_folder() -> bool {
    let home = std::env::var("HOME").unwrap_or_default();
    let Some(folder) = crate::logging::log_directory(&home) else {
        return false;
    };
    if std::fs::create_dir_all(&folder).is_err() {
        return false;
    }
    std::process::Command::new("/usr/bin/open")
        .arg(&folder)
        .status()
        .is_ok_and(|status| status.success())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_what_scrcpy_reads_at_start_reconnects_the_mirror() {
        let before = Settings::default();
        let mut after = before.clone();
        after.navigation_bar = false;
        after.language = Language::En;
        after.capture_action = CaptureAction::Copy;
        assert!(!restarts_the_mirror(&before, &after));
        for change in [
            |s: &mut Settings| s.mirror.max_size = 1280,
            |s: &mut Settings| s.mirror.video_codec = VideoCodec::H265,
            |s: &mut Settings| s.audio = !s.audio,
            |s: &mut Settings| s.clipboard_sync = !s.clipboard_sync,
        ] {
            let mut after = before.clone();
            change(&mut after);
            assert!(restarts_the_mirror(&before, &after));
        }
    }

    #[test]
    fn reset_keeps_audio_clipboard_and_language() {
        let mut settings = Settings {
            navigation_bar: false,
            always_on_top: true,
            audio: true,
            clipboard_sync: false,
            language: Language::En,
            ..Settings::default()
        };
        settings.mirror.max_size = 720;
        reset(&mut settings);
        let defaults = Settings::default();
        assert_eq!(settings.mirror, defaults.mirror);
        assert!(settings.navigation_bar && !settings.always_on_top);
        assert!(settings.audio && !settings.clipboard_sync);
        assert_eq!(settings.language, Language::En);
    }
}
