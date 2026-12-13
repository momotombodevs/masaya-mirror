//! Every fixed text the app shows, in Spanish and English. One table lists each [`Key`] with both
//! texts, so a key without a translation does not compile.
//!
//! The language follows the `language` setting; `system` picks Spanish when the first macOS
//! preferred language is Spanish and English otherwise.

use std::sync::atomic::{AtomicU8, Ordering};

pub use masaya_core::Locale;

use crate::settings::{Language, Settings};

/// Builds [`Key`], [`text`] and (for tests) `Key::ALL` from one line per key: its Spanish text,
/// then its English one.
macro_rules! texts {
    ($($(#[$doc:meta])* $key:ident => $es:literal, $en:literal;)*) => {
        /// A fixed text of the app.
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        pub enum Key {
            $($(#[$doc])* $key,)*
        }

        impl Key {
            #[cfg(test)]
            const ALL: &[Key] = &[$(Key::$key,)*];
        }

        /// The text of `key` in `locale`.
        pub fn text(key: Key, locale: Locale) -> &'static str {
            match (key, locale) {
                $(
                    (Key::$key, Locale::Es) => $es,
                    (Key::$key, Locale::En) => $en,
                )*
            }
        }
    };
}

texts! {
    Devices => "Dispositivos", "Devices";
    Loading => "Buscando dispositivos…", "Looking for devices…";
    EmptyTitle => "Sin dispositivos", "No devices";
    EmptyHint => "Conecta un teléfono por USB o por Wi-Fi.", "Connect a phone over USB or Wi-Fi.";
    Refresh => "Actualizar", "Refresh";
    AdbNotFound =>
        "Masaya usa adb (Android platform-tools) para hablar con el teléfono. Instálalo con `brew install android-platform-tools` o descárgalo, o elige el que ya tienes, y pulsa Reintentar.",
        "Masaya uses adb (Android platform-tools) to talk to your phone. Install it with `brew install android-platform-tools` or download it, or pick the one you already have, and press Try again.";
    ListFailed => "No se pudo cargar la lista de dispositivos.", "Could not load the device list.";
    Retry => "Reintentar", "Try again";
    StatusDevice => "Conectado", "Connected";
    StatusOffline => "Desconectado", "Offline";
    StatusUnauthorized => "Sin autorizar", "Unauthorized";
    StatusUnknown => "Desconocido", "Unknown";
    HintUnauthorized =>
        "Desbloquea el teléfono y toca Permitir en el aviso de depuración USB",
        "Unlock the phone and tap Allow on the USB debugging prompt";
    HintReconnect =>
        "Desconecta y vuelve a conectar el cable USB",
        "Unplug the USB cable and plug it back in";
    MirrorStarting => "Conectando con el teléfono…", "Connecting to the phone…";
    MirrorFailed => "No se pudo iniciar la duplicación.", "Could not start mirroring.";
    MirrorReconnectFailed =>
        "No se pudo reconectar con el dispositivo.",
        "Could not reconnect to the device.";
    MirrorNoVideo =>
        "No se pudo mostrar el video del teléfono.",
        "Could not show the phone's video.";
    MirrorReconnecting => "Conexión perdida. Reconectando…", "Connection lost. Reconnecting…";
    /// The badge of a phone whose mirror window is open.
    Mirroring => "Duplicando", "Mirroring";
    Close => "Cerrar", "Close";
    MirrorGaveUpHint =>
        "Revisa el cable USB y pulsa Reintentar.",
        "Check the USB cable and press Try again.";
    MirrorVideoHint =>
        "Las teclas y los clics van al teléfono. Escape es Atrás. Comando W cierra la ventana.",
        "Keys and clicks go to the phone. Escape is Back. Command W closes the window.";
    /// What the screen reader calls the toolbar.
    ToolbarLabel => "Controles del teléfono", "Phone controls";
    ToolbarVolumeUp => "Subir volumen", "Volume up";
    ToolbarVolumeDown => "Bajar volumen", "Volume down";
    ToolbarPower => "Botón de encendido", "Power button";
    ToolbarRotate => "Girar pantalla", "Rotate screen";
    ToolbarFullScreen => "Pantalla completa", "Full screen";
    NavigationLabel => "Navegación del dispositivo", "Device navigation";
    Back => "Atrás", "Back";
    Home => "Inicio", "Home";
    NavigationRecents => "Apps recientes", "Recent apps";
    /// The toolbar's status when a press found no session.
    MirrorNotSent =>
        "No se envió: el teléfono no está conectado.",
        "Not sent: the phone isn't connected.";
    MenuAbout => "Acerca de Masaya", "About Masaya";
    MenuHide => "Ocultar Masaya", "Hide Masaya";
    MenuHideOthers => "Ocultar otros", "Hide Others";
    MenuShowAll => "Mostrar todo", "Show All";
    MenuQuit => "Salir de Masaya", "Quit Masaya";
    MenuEdit => "Edición", "Edit";
    MenuUndo => "Deshacer", "Undo";
    MenuRedo => "Rehacer", "Redo";
    MenuCut => "Cortar", "Cut";
    Copy => "Copiar", "Copy";
    MenuPaste => "Pegar", "Paste";
    MenuSelectAll => "Seleccionar todo", "Select All";
    Device => "Dispositivo", "Device";
    MenuRefresh => "Actualizar lista", "Refresh List";
    MenuRotate => "Girar pantalla", "Rotate Screen";
    MenuVolumeUp => "Subir volumen", "Volume Up";
    MenuVolumeDown => "Bajar volumen", "Volume Down";
    MenuPower => "Botón de encendido", "Power Button";
    MenuRecents => "Apps recientes", "Recent Apps";
    MenuAlwaysOnTop => "Mantener encima", "Always on Top";
    MenuShowClicks => "Mostrar clics", "Show Clicks";
    MenuNavigationBar => "Barra de navegación", "Navigation Bar";
    MenuAudio => "Audio del dispositivo", "Device Audio";
    MenuView => "Ver", "View";
    MenuFullScreen => "Entrar en pantalla completa", "Enter Full Screen";
    Window => "Ventana", "Window";
    MenuMinimize => "Minimizar", "Minimize";
    MenuBringAllToFront => "Traer todo al frente", "Bring All to Front";
    /// The View item while the key window is in full screen.
    MenuExitFullScreen => "Salir de pantalla completa", "Exit Full Screen";
    ToolbarInstallApk => "Instalar APK", "Install APK";
    ApkOnlyApk => "Solo se pueden instalar archivos .apk.", "Only .apk files can be installed.";
    ApkNotFound => "No se encontró el archivo.", "File not found.";
    ApkInstalling => "Instalando…", "Installing…";
    ApkInstalled => "APK instalado", "APK installed";
    ToolbarCapture => "Capturar pantalla", "Take screenshot";
    MenuCapture => "Capturar pantalla", "Take Screenshot";
    CaptureNotReady => "Aún no hay imagen", "No image yet";
    CaptureFailed => "No se pudo tomar la captura", "Could not take the screenshot";
    CaptureTitle => "Captura", "Screenshot";
    Cancel => "Cancelar", "Cancel";
    SaveEllipsis => "Guardar…", "Save…";
    Copied => "Copiado al portapapeles", "Copied to clipboard";
    SaveScreenshotTitle => "Guardar captura", "Save screenshot";
    SaveCancelled => "Guardado cancelado", "Save cancelled";
    ScreenshotSaved => "Captura guardada", "Screenshot saved";
    Record => "Grabar", "Record";
    ToolbarStopRecording => "Detener grabación", "Stop recording";
    Recording => "Grabando", "Recording";
    RecordingLimit => "Límite de grabación alcanzado", "Recording limit reached";
    SaveRecordingTitle => "Guardar grabación", "Save recording";
    VideoSaved => "Video guardado", "Video saved";
    RecordingSaveFailed => "No se pudo guardar la grabación", "Could not save the recording";
    MakingGif => "Creando GIF…", "Making GIF…";
    GifSaved => "GIF guardado", "GIF saved";
    RecordingEmpty => "No se grabó nada", "Nothing was recorded";
    ConnectWifi => "Conectar por Wi-Fi…", "Connect over Wi-Fi…";
    WifiTitle => "Conectar por Wi-Fi", "Connect over Wi-Fi";
    WifiIntro =>
        "Vincula el teléfono escaneando un código QR. El teléfono y este equipo deben estar en la misma red Wi-Fi.",
        "Pair the phone by scanning a QR code. The phone and this computer must be on the same Wi-Fi network.";
    WifiShowQr => "Mostrar código QR", "Show QR code";
    WifiQrLabel => "Código QR para vincular el teléfono", "QR code to pair the phone";
    WifiStep1 =>
        "1. En el teléfono, abre «Opciones de desarrollador» → «Depuración inalámbrica».",
        "1. On the phone, open Developer options → Wireless debugging.";
    WifiStep2 =>
        "2. Toca «Vincular dispositivo con código QR» y escanea este código.",
        "2. Tap \"Pair device with QR code\" and scan this code.";
    WifiWaiting => "Esperando al teléfono…", "Waiting for the phone…";
    WifiCancelled => "Vinculación cancelada.", "Pairing cancelled.";
    WifiQrFailed => "No se pudo crear el código QR.", "Could not make the QR code.";
    Disconnect => "Desconectar", "Disconnect";
    ConnectionEmulator => "Emulador", "Emulator";
    AdbMissingTitle => "Falta adb", "adb not found";
    AdbDownload => "Descargar platform-tools", "Download platform-tools";
    AdbChoose => "Elegir adb…", "Choose adb…";
    AdbChooseTitle => "Elegir adb", "Choose adb";
    SettingsTitle => "Ajustes", "Settings";
    MenuSettings => "Ajustes…", "Settings…";
    SettingNavigationBar => "Barra de navegación", "Navigation bar";
    SettingAlwaysOnTop => "Siempre visible", "Always on top";
    SettingShowClicks => "Mostrar clics en la ventana", "Show clicks in the window";
    HintShowClicks => "No sale en las grabaciones.", "Not included in recordings.";
    SettingCaptureAction => "Al tomar una captura", "When taking a screenshot";
    CapturePreview => "Mostrar vista previa", "Show preview";
    CaptureToClipboard => "Copiar al portapapeles", "Copy to clipboard";
    CaptureToFile => "Guardar en un archivo", "Save to a file";
    SettingRecordingFormat => "Formato de grabación", "Recording format";
    FormatVideo => "Video (MP4)", "MP4 video";
    FormatGif => "GIF animado", "Animated GIF";
    SettingLanguage => "Idioma", "Language";
    LanguageSystem => "Automático", "Automatic";
    SectionQuality => "Calidad de imagen", "Image quality";
    Presets => "Preajustes", "Presets";
    PresetBalanced => "Equilibrada", "Balanced";
    PresetHigh => "Alta", "High";
    PresetMaximum => "Máxima", "Maximum";
    SettingMaxSize => "Resolución máxima", "Maximum resolution";
    SettingBitRate => "Velocidad de datos", "Bit rate";
    SettingCodec => "Códec de video", "Video codec";
    CodecH264 => "H.264 (más compatible)", "H.264 (most compatible)";
    CodecH265 => "H.265 (menos datos)", "H.265 (less data)";
    HintVideoRestarts =>
        "Al cambiarlo, el espejo se vuelve a conectar.",
        "Changing it reconnects the mirror.";
    SettingAudio => "Audio del dispositivo", "Device audio";
    HintAudio => "Android 11 o superior.", "Android 11 or newer.";
    SettingClipboard => "Portapapeles compartido", "Shared clipboard";
    SettingShowTouches => "Mostrar toques", "Show touches";
    HintShowTouches => "Sale en las grabaciones.", "Shows in recordings.";
    SettingStayAwake => "Mantener pantalla encendida", "Stay awake";
    DeviceSettingsReadFailed =>
        "No se pudieron leer los ajustes del teléfono.",
        "Could not read the phone's settings.";
    DeviceSettingsWriteFailed =>
        "No se pudo cambiar el ajuste en el teléfono.",
        "Could not change the setting on the phone.";
    SectionSupport => "Soporte", "Support";
    DiagnosticsCopy => "Copiar diagnóstico", "Copy diagnostics";
    DiagnosticsHint =>
        "Versiones, teléfonos y registro reciente, para reportar un problema.",
        "Versions, phones and the recent log, for reporting a problem.";
    CopiedShort => "Copiado", "Copied";
    DiagnosticsCopyFailed => "No se pudo copiar el diagnóstico.", "Could not copy the diagnostics.";
    OpenLogs => "Abrir carpeta de logs", "Open logs folder";
    Open => "Abrir", "Open";
    OpenLogsFailed => "No se pudo abrir la carpeta de logs.", "Could not open the logs folder.";
    ResetDefaults => "Restablecer valores", "Reset to defaults";
    HintH265Unsupported =>
        "Este Mac no decodifica H.265 por hardware: se usa H.264.",
        "This Mac cannot decode H.265 in hardware: H.264 is used.";
}

/// The text of `key` in the app's language.
pub fn t(key: Key) -> &'static str {
    text(key, locale())
}

/// The label of the button that disconnects the Wi-Fi phone `name`.
pub(crate) fn disconnect_label(name: &str) -> String {
    match locale() {
        Locale::Es => format!("Desconectar {name}"),
        Locale::En => format!("Disconnect {name}"),
    }
}

/// The screen reader's label of the video.
pub(crate) fn mirror_label(name: &str) -> String {
    match locale() {
        Locale::Es => format!("Pantalla de {name}"),
        Locale::En => format!("{name} screen"),
    }
}

/// Announced when the stream of `name` drops and the reconnect starts.
pub(crate) fn reconnecting_announcement(name: &str) -> String {
    match locale() {
        Locale::Es => format!("Se perdió la conexión con {name}. Reconectando…"),
        Locale::En => format!("Lost connection to {name}. Reconnecting…"),
    }
}

/// Announced when the reconnect to `name` gives up.
pub(crate) fn gave_up_announcement(name: &str) -> String {
    match locale() {
        Locale::Es => format!("No se pudo reconectar con {name}."),
        Locale::En => format!("Could not reconnect to {name}."),
    }
}

/// Which reconnect attempt runs: "Intento 3 de 12".
pub(crate) fn reconnect_attempt(attempt: usize, max: usize) -> String {
    match locale() {
        Locale::Es => format!("Intento {attempt} de {max}"),
        Locale::En => format!("Attempt {attempt} of {max}"),
    }
}

/// The screen reader's label of a phone that opens.
pub(crate) fn open_label(name: &str) -> String {
    match locale() {
        Locale::Es => format!("Abrir {name}"),
        Locale::En => format!("Open {name}"),
    }
}

/// The screen reader's label of a phone whose mirror window is open: pressing it shows the
/// window.
pub(crate) fn mirroring_label(name: &str) -> String {
    match locale() {
        Locale::Es => format!("Mostrar ventana de {name}, duplicando"),
        Locale::En => format!("Show {name}'s window, mirroring"),
    }
}

/// Announced when a mirror window starts connecting.
pub(crate) fn mirror_connecting_announcement(name: &str) -> String {
    match locale() {
        Locale::Es => format!("Conectando con {name}"),
        Locale::En => format!("Connecting to {name}"),
    }
}

/// Announced once the video shows.
pub(crate) fn mirror_live_announcement(name: &str) -> String {
    match locale() {
        Locale::Es => format!("Espejo de {name} activo. Escape es Atrás."),
        Locale::En => format!("{name}'s mirror is live. Escape is Back."),
    }
}

/// What the screen reader announces when the list shows `count` phones.
pub(crate) fn devices_announcement(count: usize) -> String {
    match (count, locale()) {
        (1, Locale::Es) => "1 dispositivo".to_owned(),
        (count, Locale::Es) => format!("{count} dispositivos"),
        (1, Locale::En) => "1 device".to_owned(),
        (count, Locale::En) => format!("{count} devices"),
    }
}

/// The language to show: the one picked, or the system's. `system_language` is a BCP 47 tag
/// like `"es-NI"`; any language other than Spanish gets English.
fn resolve_locale(preference: Language, system_language: &str) -> Locale {
    match preference {
        Language::Es => Locale::Es,
        Language::En => Locale::En,
        Language::System if system_language.to_ascii_lowercase().starts_with("es") => Locale::Es,
        Language::System => Locale::En,
    }
}

/// The first of the user's preferred languages in macOS (`NSLocale.preferredLanguages`), or an
/// empty string when there is none.
#[cfg(target_os = "macos")]
fn system_language() -> String {
    objc2_foundation::NSLocale::preferredLanguages()
        .firstObject()
        .map(|language| language.to_string())
        .unwrap_or_default()
}

#[cfg(not(target_os = "macos"))]
fn system_language() -> String {
    String::new()
}

const UNRESOLVED: u8 = 0;
const SPANISH: u8 = 1;
const ENGLISH: u8 = 2;

static CURRENT: AtomicU8 = AtomicU8::new(UNRESOLVED);

fn encode(locale: Locale) -> u8 {
    match locale {
        Locale::Es => SPANISH,
        Locale::En => ENGLISH,
    }
}

fn decode(value: u8) -> Option<Locale> {
    match value {
        SPANISH => Some(Locale::Es),
        ENGLISH => Some(Locale::En),
        _ => None,
    }
}

/// The app's language. Resolved from the saved settings and the system language on first use;
/// from then on it follows changes of the `language` setting. Screens read their texts when they
/// render: the parts that show text render again on a change ([`crate::screens::ui::live_locale`]),
/// and the menu bar is built again.
pub(crate) fn locale() -> Locale {
    if let Some(locale) = decode(CURRENT.load(Ordering::Acquire)) {
        return locale;
    }
    let resolved = initial_locale();
    match CURRENT.compare_exchange(
        UNRESOLVED,
        encode(resolved),
        Ordering::AcqRel,
        Ordering::Acquire,
    ) {
        // Only the first resolution subscribes, so the observer is registered once.
        Ok(_) => {
            follow_settings();
            resolved
        }
        // Another thread resolved it, or `set_locale` ran, first: theirs stands.
        Err(current) => decode(current).unwrap_or(resolved),
    }
}

/// Changes the app's language for the texts read from now on. Called before the first
/// [`locale`] (tests do), it also stops the language from following the settings.
pub fn set_locale(locale: Locale) {
    CURRENT.store(encode(locale), Ordering::Release);
}

/// The language `settings` asks for on this Mac.
pub(crate) fn locale_for(settings: &Settings) -> Locale {
    resolve_locale(settings.language, &system_language())
}

#[cfg(not(test))]
fn initial_locale() -> Locale {
    crate::settings::SettingsHub::global().with_settings(locale_for)
}

#[cfg(not(test))]
fn follow_settings() {
    crate::settings::SettingsHub::global().observe(|settings| set_locale(locale_for(settings)));
}

/// Unit tests never read the user's settings: they see the default language, Spanish.
#[cfg(test)]
fn initial_locale() -> Locale {
    Locale::default()
}

#[cfg(test)]
fn follow_settings() {}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::*;

    #[test]
    fn the_language_is_the_one_picked_or_the_systems() {
        for spanish in ["es-NI", "es", "ES-419"] {
            assert_eq!(resolve_locale(Language::System, spanish), Locale::Es);
        }
        for other in ["en-US", "fr-FR", "pt-BR", ""] {
            assert_eq!(resolve_locale(Language::System, other), Locale::En);
        }
        assert_eq!(resolve_locale(Language::Es, "en-US"), Locale::Es);
        assert_eq!(resolve_locale(Language::En, "es-NI"), Locale::En);
        let english = Settings {
            language: Language::En,
            ..Settings::default()
        };
        assert_eq!(locale_for(&english), Locale::En);
    }

    #[test]
    fn every_key_has_a_spanish_text_and_its_english_translation() {
        for key in Key::ALL.iter().copied() {
            let (es, en) = (text(key, Locale::Es), text(key, Locale::En));
            assert!(!es.trim().is_empty() && !en.trim().is_empty(), "{key:?}");
            assert_ne!(es, en, "{key:?}");
        }
    }

    /// Where one screen shows several texts at once, each must be told apart.
    #[test]
    fn statuses_and_buttons_are_told_apart() {
        let groups = [
            &[
                Key::StatusDevice,
                Key::StatusOffline,
                Key::StatusUnauthorized,
                Key::StatusUnknown,
            ][..],
            &[Key::Refresh, Key::Retry, Key::Close][..],
            &[Key::Mirroring, Key::StatusDevice, Key::StatusOffline][..],
            &[
                Key::ToolbarVolumeUp,
                Key::ToolbarVolumeDown,
                Key::ToolbarPower,
                Key::ToolbarRotate,
                Key::ToolbarFullScreen,
                Key::Back,
                Key::Home,
                Key::NavigationRecents,
                Key::Close,
            ][..],
        ];
        for locale in [Locale::Es, Locale::En] {
            for group in groups {
                let texts: HashSet<&str> = group.iter().map(|key| text(*key, locale)).collect();
                assert_eq!(texts.len(), group.len(), "{group:?} in {locale:?}");
            }
        }
    }

    #[test]
    fn the_retry_button_named_in_the_hints_exists() {
        for locale in [Locale::Es, Locale::En] {
            assert!(text(Key::AdbNotFound, locale).contains(text(Key::Retry, locale)));
            assert!(text(Key::MirrorGaveUpHint, locale).contains(text(Key::Retry, locale)));
        }
    }

    #[test]
    fn texts_with_a_parameter_fill_it_in() {
        assert_eq!(mirror_label("Pixel 8"), "Pantalla de Pixel 8");
        assert_eq!(disconnect_label("Pixel 8"), "Desconectar Pixel 8");
        assert_eq!(reconnect_attempt(3, 12), "Intento 3 de 12");
        assert_eq!(devices_announcement(1), "1 dispositivo");
        assert_eq!(devices_announcement(3), "3 dispositivos");
        assert!(reconnecting_announcement("Pixel 8").contains("Pixel 8"));
        assert!(gave_up_announcement("Pixel 8").contains("Pixel 8"));
    }

    #[test]
    fn unit_tests_default_to_spanish() {
        assert_eq!(locale(), Locale::Es);
        assert_eq!(t(Key::Retry), "Reintentar");
    }
}
