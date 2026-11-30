//! The settings panel over a mirror window's video (⌘, or the toolbar's gear): the window, image
//! quality, the phone's own options and support. Every change is saved at once; a change to the
//! video, the audio or the clipboard reconnects the mirror, so it applies to the session on
//! screen.

use std::fmt::Debug;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use masaya_core::adb::{DeviceSettingKey, DeviceSettings};
use masaya_core::scrcpy::VideoCodec;
use nsh_base::{SelectItem, button, select, switch, theme};
use nsh_core::prelude::*;

use crate::choices::{self, QualityPreset};
use crate::i18n::{Key, t};
use crate::mirror::codec::hevc_supported;
use crate::screens::ui;
use crate::settings::{
    BoolSetting, CaptureAction, Language, RecordingFormat, Settings, SettingsHub,
};
use crate::source::DeviceSource;

const COPIED_FOR: Duration = Duration::from_secs(2);

/// Whether a change needs the mirror to reconnect: scrcpy reads these when the session starts.
fn restarts_the_mirror(before: &Settings, after: &Settings) -> bool {
    before.mirror != after.mirror
        || before.audio != after.audio
        || before.clipboard_sync != after.clipboard_sync
}

/// "Reset to defaults": the window's options and the video, including video keys of a newer
/// version. Audio, the clipboard and the language stay as the user left them.
fn reset(settings: &mut Settings) {
    let defaults = Settings::default();
    settings.navigation_bar = defaults.navigation_bar;
    settings.always_on_top = defaults.always_on_top;
    settings.show_clicks = defaults.show_clicks;
    settings.capture_action = defaults.capture_action;
    settings.recording_format = defaults.recording_format;
    settings.mirror = defaults.mirror;
}

/// Saves a change to the settings, off the engine thread.
type SettingsWriter = Rc<dyn Fn(Box<dyn FnOnce(&mut Settings) + Send>)>;

/// What the panel needs from its window.
pub(crate) struct PanelContext {
    pub serial: String,
    pub source: Arc<dyn DeviceSource>,
    pub settings: Signal<Settings>,
    /// The mirror reconnects with the saved settings.
    pub restart_mirror: Rc<dyn Fn()>,
    pub on_close: Rc<dyn Fn()>,
}

fn settings_writer(restart_mirror: Rc<dyn Fn()>) -> SettingsWriter {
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

pub(crate) fn settings_panel(context: PanelContext) -> impl IntoElement {
    let PanelContext {
        serial,
        source,
        settings,
        restart_mirror,
        on_close,
    } = context;
    let save = settings_writer(restart_mirror);

    view()
        .absolute()
        .inset_0()
        .bg(move || theme().background)
        .role(AccessibilityRole::Group)
        .label(t(Key::SettingsTitle))
        .child(ui::panel_header(
            Key::SettingsTitle,
            Some(ui::secondary_button(t(Key::Close), move || on_close()).into_element()),
        ))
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
                        view()
                            .flex_row()
                            .child(ui::destructive_button(t(Key::ResetDefaults), move || {
                                save(Box::new(reset))
                            })),
                    ),
            ),
        )
}

fn section(title: Key) -> View {
    view().gap_2().child(
        text(t(title))
            .role(AccessibilityRole::Header)
            .font_weight(FontWeight::SEMIBOLD)
            .text_size(px(ui::BODY))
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
                .children(hint.map(|hint| ui::muted(t(hint)).text_size(px(ui::SMALL)))),
        )
        .child(view().flex_shrink_0().child(control))
}

/// A failure under a section, in the language of the moment it shows.
fn failure_line(failure: Signal<Option<Key>>) -> impl IntoElement {
    when(
        move || failure.with(Option::is_some),
        move || ui::error_text(move || failure.get().map(t).unwrap_or_default()),
    )
}

fn toggle(
    label: Key,
    checked: impl Fn() -> bool + 'static,
    disabled: impl Fn() -> bool + 'static,
    on_change: impl Fn(bool) + 'static,
) -> AnyElement {
    // The `checked:` and `disabled:` states have no builder methods: classes say them.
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
    save: SettingsWriter,
    label: Key,
    hint: Option<Key>,
    setting: BoolSetting,
) -> impl IntoElement {
    row(
        label,
        hint,
        toggle(
            label,
            move || settings.with(|settings| setting.is_on(settings)),
            || false,
            move |on| save(Box::new(move |settings| setting.set(settings, on))),
        ),
    )
}

/// A select of one setting: `options` (from the settings, so a value saved by hand can join
/// them), each shown as `name` says, `read` from and `write` to the settings.
fn choice<T: Copy + PartialEq + Debug + Send + 'static>(
    settings: Signal<Settings>,
    save: SettingsWriter,
    label: Key,
    options: impl Fn(&Settings) -> Vec<T> + 'static,
    name: fn(T) -> String,
    read: fn(&Settings) -> T,
    write: fn(&mut Settings, T),
) -> AnyElement {
    let options = Rc::new(options);
    let id = |option: T| format!("{option:?}");
    let items = {
        let options = options.clone();
        move || {
            settings
                .with(|settings| options(settings))
                .into_iter()
                .map(|option| SelectItem::new(id(option), name(option)))
                .collect::<Vec<_>>()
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
            text(move || settings.with(|settings| name(read(settings))))
                .truncate()
                .text_size(px(ui::BODY))
                .text_color(move || theme().foreground),
        )
        .child(ui::icon(ui::CHEVRON_DOWN, 14.0, move || {
            theme().muted_foreground
        }));
    // The popup's item states (`focus:`, `selected:`) have no builder methods: classes say them.
    select()
        .accessibility_label(t(label))
        .items(items)
        .value(move || SharedString::from(settings.with(|settings| id(read(settings)))))
        .on_change(move |value: &Option<SharedString>| {
            let picked = settings.with_untracked(|settings| {
                options(settings)
                    .into_iter()
                    .find(|option| Some(id(*option).as_str()) == value.as_deref())
            });
            if let Some(picked) = picked {
                save(Box::new(move |settings| write(settings, picked)));
            }
        })
        .trigger(trigger)
        .popup_class("rounded-md border border-border bg-popover p-1")
        .item_class("px-3 py-1.5 rounded-sm focus:bg-accent selected:font-medium")
        .into_element()
}

fn window_section(settings: Signal<Settings>, save: SettingsWriter) -> impl IntoElement {
    let capture = choice(
        settings,
        save.clone(),
        Key::SettingCaptureAction,
        |_| CaptureAction::ALL.to_vec(),
        |action| {
            t(match action {
                CaptureAction::Preview => Key::CapturePreview,
                CaptureAction::Copy => Key::CaptureToClipboard,
                CaptureAction::Save => Key::CaptureToFile,
            })
            .to_owned()
        },
        |settings| settings.capture_action,
        |settings, action| settings.capture_action = action,
    );
    let format = choice(
        settings,
        save.clone(),
        Key::SettingRecordingFormat,
        |_| RecordingFormat::ALL.to_vec(),
        |format| {
            t(match format {
                RecordingFormat::Video => Key::FormatVideo,
                RecordingFormat::Gif => Key::FormatGif,
            })
            .to_owned()
        },
        |settings| settings.recording_format,
        |settings, format| settings.recording_format = format,
    );
    let language = choice(
        settings,
        save.clone(),
        Key::SettingLanguage,
        |_| Language::ALL.to_vec(),
        |language| {
            match language {
                Language::System => t(Key::LanguageSystem),
                Language::Es => "Español",
                Language::En => "English",
            }
            .to_owned()
        },
        |settings| settings.language,
        |settings, language| settings.language = language,
    );
    let switch =
        |label, hint, setting| setting_switch(settings, save.clone(), label, hint, setting);
    section(Key::Window)
        .child(switch(
            Key::SettingNavigationBar,
            None,
            BoolSetting::NavigationBar,
        ))
        .child(switch(
            Key::SettingAlwaysOnTop,
            None,
            BoolSetting::AlwaysOnTop,
        ))
        .child(switch(
            Key::SettingShowClicks,
            Some(Key::HintShowClicks),
            BoolSetting::ShowClicks,
        ))
        .child(row(Key::SettingCaptureAction, None, capture))
        .child(row(Key::SettingRecordingFormat, None, format))
        .child(row(Key::SettingLanguage, None, language))
}

fn preset_button(
    settings: Signal<Settings>,
    save: SettingsWriter,
    preset: QualityPreset,
) -> AnyElement {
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

fn quality_section(settings: Signal<Settings>, save: SettingsWriter) -> impl IntoElement {
    let presets = view()
        .flex_row()
        .gap_2()
        .children(
            QualityPreset::ALL
                .into_iter()
                .map(|preset| preset_button(settings, save.clone(), preset)),
        )
        .into_element();
    let size = choice(
        settings,
        save.clone(),
        Key::SettingMaxSize,
        |settings| choices::with_current(&choices::MAX_SIZES, settings.mirror.max_size),
        choices::size_label,
        |settings| settings.mirror.max_size,
        |settings, size| settings.mirror.max_size = size,
    );
    let bit_rate = choice(
        settings,
        save.clone(),
        Key::SettingBitRate,
        |settings| choices::bit_rates(settings.mirror.video_bit_rate),
        choices::bit_rate_label,
        |settings| settings.mirror.video_bit_rate,
        |settings, rate| settings.mirror.video_bit_rate = rate,
    );
    let hevc = hevc_supported();
    let codec = choice(
        settings,
        save,
        Key::SettingCodec,
        move |_| {
            let mut codecs = vec![VideoCodec::H264];
            if hevc {
                codecs.push(VideoCodec::H265);
            }
            codecs
        },
        |codec| {
            t(match codec {
                VideoCodec::H264 => Key::CodecH264,
                VideoCodec::H265 => Key::CodecH265,
            })
            .to_owned()
        },
        |settings| settings.mirror.video_codec,
        |settings, codec| settings.mirror.video_codec = codec,
    );
    section(Key::SectionQuality)
        .child(ui::muted(t(Key::HintVideoRestarts)).text_size(px(ui::SMALL)))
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
    save: SettingsWriter,
    serial: String,
    source: Arc<dyn DeviceSource>,
) -> impl IntoElement {
    let phone = signal(None::<DeviceSettings>);
    let failure = signal(None::<Key>);
    let owner = Owner::current();
    {
        let (source, serial) = (source.clone(), serial.clone());
        spawn(async move {
            match background(source.device_settings(serial)).await {
                Ok(Ok(read)) => phone.set(Some(read)),
                Ok(Err(error)) => {
                    log::warn!("settings: phone settings not read: {error}");
                    failure.set(Some(Key::DeviceSettingsReadFailed));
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
                        failure.set(Some(Key::DeviceSettingsWriteFailed));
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
    let switch =
        |label, hint, setting| setting_switch(settings, save.clone(), label, hint, setting);
    section(Key::Device)
        .child(switch(
            Key::SettingAudio,
            Some(Key::HintAudio),
            BoolSetting::Audio,
        ))
        .child(switch(
            Key::SettingClipboard,
            None,
            BoolSetting::ClipboardSync,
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
        .child(failure_line(failure))
}

fn support_section(source: Arc<dyn DeviceSource>) -> impl IntoElement {
    let copied = signal(false);
    let copying = signal(false);
    let failure = signal(None::<Key>);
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
                        failure.set(Some(Key::DiagnosticsCopyFailed));
                    }
                    Err(error) => {
                        log::error!("diagnostics: the report task failed: {error}");
                        failure.set(Some(Key::DiagnosticsCopyFailed));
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
                    failure.set(Some(Key::OpenLogsFailed));
                }
            })
        });
    };
    let copy_label = move || {
        t(if copied.get() {
            Key::CopiedShort
        } else {
            Key::Copy
        })
    };
    section(Key::SectionSupport)
        .child(row(
            Key::DiagnosticsCopy,
            Some(Key::DiagnosticsHint),
            ui::secondary_button(copy_label, copy_report)
                .disabled(move || copying.get() || copied.get())
                .into_element(),
        ))
        .child(row(
            Key::OpenLogs,
            None,
            ui::secondary_button(t(Key::Open), open_logs).into_element(),
        ))
        .child(failure_line(failure))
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
        settings
            .mirror
            .extra
            .insert("maxFps".to_owned(), serde_json::json!(60));
        reset(&mut settings);
        let defaults = Settings::default();
        assert_eq!(settings.mirror, defaults.mirror);
        assert!(settings.navigation_bar && !settings.always_on_top);
        assert!(settings.audio && !settings.clipboard_sync);
        assert_eq!(settings.language, Language::En);
    }
}
