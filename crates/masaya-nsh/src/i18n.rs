//! Every fixed text the app shows, in Spanish and English. [`text`] matches every key with every
//! locale, so a missing translation does not compile. The wording comes from the removed Electron
//! app's `src/shared/i18n/messages.ts` where it had the same text, so users see the words they
//! already know.
//!
//! The language follows the `language` setting; `system` picks Spanish when the first macOS
//! preferred language is Spanish and English otherwise (Electron's `resolveLocale`).

use std::sync::atomic::{AtomicU8, Ordering};

pub use masaya_core::Locale;

use crate::settings::{Language, Settings, SettingsHub};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Key {
    DevicesTitle,
    Loading,
    EmptyTitle,
    EmptyHint,
    Refresh,
    AdbNotFound,
    ListFailed,
    Retry,
    StatusDevice,
    StatusOffline,
    StatusUnauthorized,
    StatusUnknown,
    HintUnauthorized,
    HintReconnect,
    MirrorStarting,
    MirrorFailed,
    MirrorReconnectFailed,
    MirrorNoVideo,
    MirrorReconnecting,
    Mirroring,
    Close,
    MirrorGaveUpHint,
    MirrorVideoHint,
    MenuDevices,
    ToolbarLabel,
    ToolbarVolumeUp,
    ToolbarVolumeDown,
    ToolbarPower,
    ToolbarRotate,
    ToolbarFullScreen,
    NavigationLabel,
    NavigationBack,
    NavigationHome,
    NavigationRecents,
    MirrorNotSent,
    MenuAbout,
    MenuHide,
    MenuHideOthers,
    MenuShowAll,
    MenuQuit,
    MenuEdit,
    MenuUndo,
    MenuRedo,
    MenuCut,
    MenuCopy,
    MenuPaste,
    MenuSelectAll,
    MenuDevice,
    MenuRefresh,
    MenuRotate,
    MenuVolumeUp,
    MenuVolumeDown,
    MenuPower,
    MenuBack,
    MenuHome,
    MenuRecents,
    MenuAlwaysOnTop,
    MenuShowClicks,
    MenuNavigationBar,
    MenuAudio,
    MenuView,
    MenuFullScreen,
    MenuWindow,
    MenuMinimize,
    MenuClose,
    MenuBringAllToFront,
    MenuExitFullScreen,
    ToolbarInstallApk,
    ApkOnlyApk,
    ApkNotFound,
    ApkInstalling,
    ApkInstalled,
    ToolbarCapture,
    MenuCapture,
    CaptureNotReady,
    CaptureFailed,
    CaptureTitle,
    Cancel,
    Copy,
    SaveEllipsis,
    Copied,
    SaveScreenshotTitle,
    SaveCancelled,
    ScreenshotSaved,
    ToolbarRecord,
    ToolbarStopRecording,
    MenuRecord,
    Recording,
    RecordingLimit,
    SaveRecordingTitle,
    VideoSaved,
    RecordingSaveFailed,
    MakingGif,
    GifSaved,
    RecordingEmpty,
    ConnectWifi,
    WifiTitle,
    WifiIntro,
    WifiShowQr,
    WifiQrLabel,
    WifiStep1,
    WifiStep2,
    WifiWaiting,
    WifiCancelled,
    WifiQrFailed,
    Disconnect,
    ConnectionEmulator,
    AdbMissingTitle,
    AdbDownload,
    AdbChoose,
    AdbChooseTitle,
    SettingsTitle,
    MenuSettings,
    SectionWindow,
    SettingNavigationBar,
    SettingAlwaysOnTop,
    SettingShowClicks,
    HintShowClicks,
    SettingCaptureAction,
    CapturePreview,
    CaptureToClipboard,
    CaptureToFile,
    SettingRecordingFormat,
    FormatVideo,
    FormatGif,
    SettingLanguage,
    LanguageSystem,
    SectionQuality,
    Presets,
    PresetBalanced,
    PresetHigh,
    PresetMaximum,
    SettingMaxSize,
    SettingBitRate,
    SettingCodec,
    CodecH264,
    CodecH265,
    HintVideoRestarts,
    SectionDevice,
    SettingAudio,
    HintAudio,
    SettingClipboard,
    SettingShowTouches,
    HintShowTouches,
    SettingStayAwake,
    DeviceSettingsReadFailed,
    DeviceSettingsWriteFailed,
    SectionSupport,
    DiagnosticsCopy,
    DiagnosticsHint,
    CopiedShort,
    DiagnosticsCopyFailed,
    OpenLogs,
    Open,
    OpenLogsFailed,
    ResetDefaults,
    HintH265Unsupported,
}

impl Key {
    /// Every key, for tests that walk the whole catalog.
    pub const ALL: [Key; 157] = [
        Key::DevicesTitle,
        Key::Loading,
        Key::EmptyTitle,
        Key::EmptyHint,
        Key::Refresh,
        Key::AdbNotFound,
        Key::ListFailed,
        Key::Retry,
        Key::StatusDevice,
        Key::StatusOffline,
        Key::StatusUnauthorized,
        Key::StatusUnknown,
        Key::HintUnauthorized,
        Key::HintReconnect,
        Key::MirrorStarting,
        Key::MirrorFailed,
        Key::MirrorReconnectFailed,
        Key::MirrorNoVideo,
        Key::MirrorReconnecting,
        Key::Mirroring,
        Key::Close,
        Key::MirrorGaveUpHint,
        Key::MirrorVideoHint,
        Key::MenuDevices,
        Key::ToolbarLabel,
        Key::ToolbarVolumeUp,
        Key::ToolbarVolumeDown,
        Key::ToolbarPower,
        Key::ToolbarRotate,
        Key::ToolbarFullScreen,
        Key::NavigationLabel,
        Key::NavigationBack,
        Key::NavigationHome,
        Key::NavigationRecents,
        Key::MirrorNotSent,
        Key::MenuAbout,
        Key::MenuHide,
        Key::MenuHideOthers,
        Key::MenuShowAll,
        Key::MenuQuit,
        Key::MenuEdit,
        Key::MenuUndo,
        Key::MenuRedo,
        Key::MenuCut,
        Key::MenuCopy,
        Key::MenuPaste,
        Key::MenuSelectAll,
        Key::MenuDevice,
        Key::MenuRefresh,
        Key::MenuRotate,
        Key::MenuVolumeUp,
        Key::MenuVolumeDown,
        Key::MenuPower,
        Key::MenuBack,
        Key::MenuHome,
        Key::MenuRecents,
        Key::MenuAlwaysOnTop,
        Key::MenuShowClicks,
        Key::MenuNavigationBar,
        Key::MenuAudio,
        Key::MenuView,
        Key::MenuFullScreen,
        Key::MenuWindow,
        Key::MenuMinimize,
        Key::MenuClose,
        Key::MenuBringAllToFront,
        Key::MenuExitFullScreen,
        Key::ToolbarInstallApk,
        Key::ApkOnlyApk,
        Key::ApkNotFound,
        Key::ApkInstalling,
        Key::ApkInstalled,
        Key::ToolbarCapture,
        Key::MenuCapture,
        Key::CaptureNotReady,
        Key::CaptureFailed,
        Key::CaptureTitle,
        Key::Cancel,
        Key::Copy,
        Key::SaveEllipsis,
        Key::Copied,
        Key::SaveScreenshotTitle,
        Key::SaveCancelled,
        Key::ScreenshotSaved,
        Key::ToolbarRecord,
        Key::ToolbarStopRecording,
        Key::MenuRecord,
        Key::Recording,
        Key::RecordingLimit,
        Key::SaveRecordingTitle,
        Key::VideoSaved,
        Key::RecordingSaveFailed,
        Key::MakingGif,
        Key::GifSaved,
        Key::RecordingEmpty,
        Key::ConnectWifi,
        Key::WifiTitle,
        Key::WifiIntro,
        Key::WifiShowQr,
        Key::WifiQrLabel,
        Key::WifiStep1,
        Key::WifiStep2,
        Key::WifiWaiting,
        Key::WifiCancelled,
        Key::WifiQrFailed,
        Key::Disconnect,
        Key::ConnectionEmulator,
        Key::AdbMissingTitle,
        Key::AdbDownload,
        Key::AdbChoose,
        Key::AdbChooseTitle,
        Key::SettingsTitle,
        Key::MenuSettings,
        Key::SectionWindow,
        Key::SettingNavigationBar,
        Key::SettingAlwaysOnTop,
        Key::SettingShowClicks,
        Key::HintShowClicks,
        Key::SettingCaptureAction,
        Key::CapturePreview,
        Key::CaptureToClipboard,
        Key::CaptureToFile,
        Key::SettingRecordingFormat,
        Key::FormatVideo,
        Key::FormatGif,
        Key::SettingLanguage,
        Key::LanguageSystem,
        Key::SectionQuality,
        Key::Presets,
        Key::PresetBalanced,
        Key::PresetHigh,
        Key::PresetMaximum,
        Key::SettingMaxSize,
        Key::SettingBitRate,
        Key::SettingCodec,
        Key::CodecH264,
        Key::CodecH265,
        Key::HintVideoRestarts,
        Key::SectionDevice,
        Key::SettingAudio,
        Key::HintAudio,
        Key::SettingClipboard,
        Key::SettingShowTouches,
        Key::HintShowTouches,
        Key::SettingStayAwake,
        Key::DeviceSettingsReadFailed,
        Key::DeviceSettingsWriteFailed,
        Key::SectionSupport,
        Key::DiagnosticsCopy,
        Key::DiagnosticsHint,
        Key::CopiedShort,
        Key::DiagnosticsCopyFailed,
        Key::OpenLogs,
        Key::Open,
        Key::OpenLogsFailed,
        Key::ResetDefaults,
        Key::HintH265Unsupported,
    ];
}

/// The text of `key` in `locale`.
pub fn text(key: Key, locale: Locale) -> &'static str {
    use Locale::{En, Es};
    match (key, locale) {
        (Key::DevicesTitle, Es) => "Dispositivos",
        (Key::DevicesTitle, En) => "Devices",
        (Key::Loading, Es) => "Buscando dispositivos…",
        (Key::Loading, En) => "Looking for devices…",
        // devices.none
        (Key::EmptyTitle, Es) => "Sin dispositivos",
        (Key::EmptyTitle, En) => "No devices",
        (Key::EmptyHint, Es) => "Conecta un teléfono por USB o por Wi-Fi.",
        (Key::EmptyHint, En) => "Connect a phone over USB or Wi-Fi.",
        (Key::Refresh, Es) => "Actualizar",
        (Key::Refresh, En) => "Refresh",
        (Key::AdbNotFound, Es) => {
            "Masaya usa adb (Android platform-tools) para hablar con el teléfono. Instálalo con `brew install android-platform-tools` o descárgalo, o elige el que ya tienes, y pulsa Reintentar."
        }
        (Key::AdbNotFound, En) => {
            "Masaya uses adb (Android platform-tools) to talk to your phone. Install it with `brew install android-platform-tools` or download it, or pick the one you already have, and press Try again."
        }
        // devices.loadFailed
        (Key::ListFailed, Es) => "No se pudo cargar la lista de dispositivos.",
        (Key::ListFailed, En) => "Could not load the device list.",
        // common.retry
        (Key::Retry, Es) => "Reintentar",
        (Key::Retry, En) => "Try again",
        // devices.status.*
        (Key::StatusDevice, Es) => "Conectado",
        (Key::StatusDevice, En) => "Connected",
        (Key::StatusOffline, Es) => "Desconectado",
        (Key::StatusOffline, En) => "Offline",
        (Key::StatusUnauthorized, Es) => "Sin autorizar",
        (Key::StatusUnauthorized, En) => "Unauthorized",
        (Key::StatusUnknown, Es) => "Desconocido",
        (Key::StatusUnknown, En) => "Unknown",
        (Key::HintUnauthorized, Es) => {
            "Desbloquea el teléfono y toca Permitir en el aviso de depuración USB"
        }
        (Key::HintUnauthorized, En) => "Unlock the phone and tap Allow on the USB debugging prompt",
        (Key::HintReconnect, Es) => "Desconecta y vuelve a conectar el cable USB",
        (Key::HintReconnect, En) => "Unplug the USB cable and plug it back in",
        (Key::MirrorStarting, Es) => "Conectando con el teléfono…",
        (Key::MirrorStarting, En) => "Connecting to the phone…",
        // main.mirrorStartFailed
        (Key::MirrorFailed, Es) => "No se pudo iniciar la duplicación.",
        (Key::MirrorFailed, En) => "Could not start mirroring.",
        // mirror.reconnectFailed
        (Key::MirrorReconnectFailed, Es) => "No se pudo reconectar con el dispositivo.",
        (Key::MirrorReconnectFailed, En) => "Could not reconnect to the device.",
        (Key::MirrorNoVideo, Es) => "No se pudo mostrar el video del teléfono.",
        (Key::MirrorNoVideo, En) => "Could not show the phone's video.",
        // mirror.reconnecting
        (Key::MirrorReconnecting, Es) => "Conexión perdida. Reconectando…",
        (Key::MirrorReconnecting, En) => "Connection lost. Reconnecting…",
        // The badge of a phone whose mirror window is open (devices.mirroring).
        (Key::Mirroring, Es) => "Duplicando",
        (Key::Mirroring, En) => "Mirroring",
        (Key::Close, Es) => "Cerrar",
        (Key::Close, En) => "Close",
        (Key::MirrorGaveUpHint, Es) => "Revisa el cable USB y pulsa Reintentar.",
        (Key::MirrorGaveUpHint, En) => "Check the USB cable and press Try again.",
        (Key::MirrorVideoHint, Es) => {
            "Las teclas y los clics van al teléfono. Escape es Atrás. Comando W cierra la ventana."
        }
        (Key::MirrorVideoHint, En) => {
            "Keys and clicks go to the phone. Escape is Back. Command W closes the window."
        }
        // The Window menu's item that shows the list again.
        (Key::MenuDevices, Es) => "Dispositivos",
        (Key::MenuDevices, En) => "Devices",
        // What the screen reader calls the toolbar.
        (Key::ToolbarLabel, Es) => "Controles del teléfono",
        (Key::ToolbarLabel, En) => "Phone controls",
        // toolbar.*
        (Key::ToolbarVolumeUp, Es) => "Subir volumen",
        (Key::ToolbarVolumeUp, En) => "Volume up",
        (Key::ToolbarVolumeDown, Es) => "Bajar volumen",
        (Key::ToolbarVolumeDown, En) => "Volume down",
        (Key::ToolbarPower, Es) => "Botón de encendido",
        (Key::ToolbarPower, En) => "Power button",
        (Key::ToolbarRotate, Es) => "Girar pantalla",
        (Key::ToolbarRotate, En) => "Rotate screen",
        (Key::ToolbarFullScreen, Es) => "Pantalla completa",
        (Key::ToolbarFullScreen, En) => "Full screen",
        // nav.*
        (Key::NavigationLabel, Es) => "Navegación del dispositivo",
        (Key::NavigationLabel, En) => "Device navigation",
        (Key::NavigationBack, Es) => "Atrás",
        (Key::NavigationBack, En) => "Back",
        (Key::NavigationHome, Es) => "Inicio",
        (Key::NavigationHome, En) => "Home",
        (Key::NavigationRecents, Es) => "Apps recientes",
        (Key::NavigationRecents, En) => "Recent apps",
        // The toolbar's status when a press found no session.
        (Key::MirrorNotSent, Es) => "No se envió: el teléfono no está conectado.",
        (Key::MirrorNotSent, En) => "Not sent: the phone isn't connected.",
        // The menu bar (menu.*).
        (Key::MenuAbout, Es) => "Acerca de Masaya",
        (Key::MenuAbout, En) => "About Masaya",
        (Key::MenuHide, Es) => "Ocultar Masaya",
        (Key::MenuHide, En) => "Hide Masaya",
        (Key::MenuHideOthers, Es) => "Ocultar otros",
        (Key::MenuHideOthers, En) => "Hide Others",
        (Key::MenuShowAll, Es) => "Mostrar todo",
        (Key::MenuShowAll, En) => "Show All",
        (Key::MenuQuit, Es) => "Salir de Masaya",
        (Key::MenuQuit, En) => "Quit Masaya",
        (Key::MenuEdit, Es) => "Edición",
        (Key::MenuEdit, En) => "Edit",
        (Key::MenuUndo, Es) => "Deshacer",
        (Key::MenuUndo, En) => "Undo",
        (Key::MenuRedo, Es) => "Rehacer",
        (Key::MenuRedo, En) => "Redo",
        (Key::MenuCut, Es) => "Cortar",
        (Key::MenuCut, En) => "Cut",
        (Key::MenuCopy, Es) => "Copiar",
        (Key::MenuCopy, En) => "Copy",
        (Key::MenuPaste, Es) => "Pegar",
        (Key::MenuPaste, En) => "Paste",
        (Key::MenuSelectAll, Es) => "Seleccionar todo",
        (Key::MenuSelectAll, En) => "Select All",
        (Key::MenuDevice, Es) => "Dispositivo",
        (Key::MenuDevice, En) => "Device",
        (Key::MenuRefresh, Es) => "Actualizar lista",
        (Key::MenuRefresh, En) => "Refresh List",
        (Key::MenuRotate, Es) => "Girar pantalla",
        (Key::MenuRotate, En) => "Rotate Screen",
        (Key::MenuVolumeUp, Es) => "Subir volumen",
        (Key::MenuVolumeUp, En) => "Volume Up",
        (Key::MenuVolumeDown, Es) => "Bajar volumen",
        (Key::MenuVolumeDown, En) => "Volume Down",
        (Key::MenuPower, Es) => "Botón de encendido",
        (Key::MenuPower, En) => "Power Button",
        (Key::MenuBack, Es) => "Atrás",
        (Key::MenuBack, En) => "Back",
        (Key::MenuHome, Es) => "Inicio",
        (Key::MenuHome, En) => "Home",
        (Key::MenuRecents, Es) => "Apps recientes",
        (Key::MenuRecents, En) => "Recent Apps",
        (Key::MenuAlwaysOnTop, Es) => "Mantener encima",
        (Key::MenuAlwaysOnTop, En) => "Always on Top",
        (Key::MenuShowClicks, Es) => "Mostrar clics",
        (Key::MenuShowClicks, En) => "Show Clicks",
        (Key::MenuNavigationBar, Es) => "Barra de navegación",
        (Key::MenuNavigationBar, En) => "Navigation Bar",
        (Key::MenuAudio, Es) => "Audio del dispositivo",
        (Key::MenuAudio, En) => "Device Audio",
        (Key::MenuView, Es) => "Ver",
        (Key::MenuView, En) => "View",
        (Key::MenuFullScreen, Es) => "Entrar en pantalla completa",
        (Key::MenuFullScreen, En) => "Enter Full Screen",
        (Key::MenuWindow, Es) => "Ventana",
        (Key::MenuWindow, En) => "Window",
        (Key::MenuMinimize, Es) => "Minimizar",
        (Key::MenuMinimize, En) => "Minimize",
        (Key::MenuClose, Es) => "Cerrar",
        (Key::MenuClose, En) => "Close",
        (Key::MenuBringAllToFront, Es) => "Traer todo al frente",
        (Key::MenuBringAllToFront, En) => "Bring All to Front",
        // The View item while the key window is in full screen.
        (Key::MenuExitFullScreen, Es) => "Salir de pantalla completa",
        (Key::MenuExitFullScreen, En) => "Exit Full Screen",
        (Key::ToolbarInstallApk, Es) => "Instalar APK",
        (Key::ToolbarInstallApk, En) => "Install APK",
        (Key::ApkOnlyApk, Es) => "Solo se pueden instalar archivos .apk.",
        (Key::ApkOnlyApk, En) => "Only .apk files can be installed.",
        (Key::ApkNotFound, Es) => "No se encontró el archivo.",
        (Key::ApkNotFound, En) => "File not found.",
        (Key::ApkInstalling, Es) => "Instalando…",
        (Key::ApkInstalling, En) => "Installing…",
        (Key::ApkInstalled, Es) => "APK instalado",
        (Key::ApkInstalled, En) => "APK installed",
        (Key::ToolbarCapture, Es) => "Capturar pantalla",
        (Key::ToolbarCapture, En) => "Take screenshot",
        (Key::MenuCapture, Es) => "Capturar pantalla",
        (Key::MenuCapture, En) => "Take Screenshot",
        (Key::CaptureNotReady, Es) => "Aún no hay imagen",
        (Key::CaptureNotReady, En) => "No image yet",
        (Key::CaptureFailed, Es) => "No se pudo tomar la captura",
        (Key::CaptureFailed, En) => "Could not take the screenshot",
        (Key::CaptureTitle, Es) => "Captura",
        (Key::CaptureTitle, En) => "Screenshot",
        (Key::Cancel, Es) => "Cancelar",
        (Key::Cancel, En) => "Cancel",
        (Key::Copy, Es) => "Copiar",
        (Key::Copy, En) => "Copy",
        (Key::SaveEllipsis, Es) => "Guardar…",
        (Key::SaveEllipsis, En) => "Save…",
        (Key::Copied, Es) => "Copiado al portapapeles",
        (Key::Copied, En) => "Copied to clipboard",
        (Key::SaveScreenshotTitle, Es) => "Guardar captura",
        (Key::SaveScreenshotTitle, En) => "Save screenshot",
        (Key::SaveCancelled, Es) => "Guardado cancelado",
        (Key::SaveCancelled, En) => "Save cancelled",
        (Key::ScreenshotSaved, Es) => "Captura guardada",
        (Key::ScreenshotSaved, En) => "Screenshot saved",
        (Key::ToolbarRecord, Es) => "Grabar",
        (Key::ToolbarRecord, En) => "Record",
        (Key::ToolbarStopRecording, Es) => "Detener grabación",
        (Key::ToolbarStopRecording, En) => "Stop recording",
        (Key::MenuRecord, Es) => "Grabar",
        (Key::MenuRecord, En) => "Record",
        (Key::Recording, Es) => "Grabando",
        (Key::Recording, En) => "Recording",
        (Key::RecordingLimit, Es) => "Límite de grabación alcanzado",
        (Key::RecordingLimit, En) => "Recording limit reached",
        (Key::SaveRecordingTitle, Es) => "Guardar grabación",
        (Key::SaveRecordingTitle, En) => "Save recording",
        (Key::VideoSaved, Es) => "Video guardado",
        (Key::VideoSaved, En) => "Video saved",
        (Key::RecordingSaveFailed, Es) => "No se pudo guardar la grabación",
        (Key::RecordingSaveFailed, En) => "Could not save the recording",
        (Key::MakingGif, Es) => "Creando GIF…",
        (Key::MakingGif, En) => "Making GIF…",
        (Key::GifSaved, Es) => "GIF guardado",
        (Key::GifSaved, En) => "GIF saved",
        (Key::RecordingEmpty, Es) => "No se grabó nada",
        (Key::RecordingEmpty, En) => "Nothing was recorded",
        (Key::ConnectWifi, Es) => "Conectar por Wi-Fi…",
        (Key::ConnectWifi, En) => "Connect over Wi-Fi…",
        (Key::WifiTitle, Es) => "Conectar por Wi-Fi",
        (Key::WifiTitle, En) => "Connect over Wi-Fi",
        (Key::WifiIntro, Es) => {
            "Vincula el teléfono escaneando un código QR. El teléfono y este equipo deben estar en la misma red Wi-Fi."
        }
        (Key::WifiIntro, En) => {
            "Pair the phone by scanning a QR code. The phone and this computer must be on the same Wi-Fi network."
        }
        (Key::WifiShowQr, Es) => "Mostrar código QR",
        (Key::WifiShowQr, En) => "Show QR code",
        (Key::WifiQrLabel, Es) => "Código QR para vincular el teléfono",
        (Key::WifiQrLabel, En) => "QR code to pair the phone",
        (Key::WifiStep1, Es) => {
            "1. En el teléfono, abre «Opciones de desarrollador» → «Depuración inalámbrica»."
        }
        (Key::WifiStep1, En) => "1. On the phone, open Developer options → Wireless debugging.",
        (Key::WifiStep2, Es) => {
            "2. Toca «Vincular dispositivo con código QR» y escanea este código."
        }
        (Key::WifiStep2, En) => "2. Tap \"Pair device with QR code\" and scan this code.",
        (Key::WifiWaiting, Es) => "Esperando al teléfono…",
        (Key::WifiWaiting, En) => "Waiting for the phone…",
        (Key::WifiCancelled, Es) => "Vinculación cancelada.",
        (Key::WifiCancelled, En) => "Pairing cancelled.",
        (Key::WifiQrFailed, Es) => "No se pudo crear el código QR.",
        (Key::WifiQrFailed, En) => "Could not make the QR code.",
        (Key::Disconnect, Es) => "Desconectar",
        (Key::Disconnect, En) => "Disconnect",
        (Key::ConnectionEmulator, Es) => "Emulador",
        (Key::ConnectionEmulator, En) => "Emulator",
        (Key::AdbMissingTitle, Es) => "Falta adb",
        (Key::AdbMissingTitle, En) => "adb not found",
        (Key::AdbDownload, Es) => "Descargar platform-tools",
        (Key::AdbDownload, En) => "Download platform-tools",
        (Key::AdbChoose, Es) => "Elegir adb…",
        (Key::AdbChoose, En) => "Choose adb…",
        (Key::AdbChooseTitle, Es) => "Elegir adb",
        (Key::AdbChooseTitle, En) => "Choose adb",
        (Key::SettingsTitle, Es) => "Ajustes",
        (Key::SettingsTitle, En) => "Settings",
        (Key::MenuSettings, Es) => "Ajustes…",
        (Key::MenuSettings, En) => "Settings…",
        (Key::SectionWindow, Es) => "Ventana",
        (Key::SectionWindow, En) => "Window",
        (Key::SettingNavigationBar, Es) => "Barra de navegación",
        (Key::SettingNavigationBar, En) => "Navigation bar",
        (Key::SettingAlwaysOnTop, Es) => "Siempre visible",
        (Key::SettingAlwaysOnTop, En) => "Always on top",
        (Key::SettingShowClicks, Es) => "Mostrar clics en la ventana",
        (Key::SettingShowClicks, En) => "Show clicks in the window",
        (Key::HintShowClicks, Es) => "No sale en las grabaciones.",
        (Key::HintShowClicks, En) => "Not included in recordings.",
        (Key::SettingCaptureAction, Es) => "Al tomar una captura",
        (Key::SettingCaptureAction, En) => "When taking a screenshot",
        (Key::CapturePreview, Es) => "Mostrar vista previa",
        (Key::CapturePreview, En) => "Show preview",
        (Key::CaptureToClipboard, Es) => "Copiar al portapapeles",
        (Key::CaptureToClipboard, En) => "Copy to clipboard",
        (Key::CaptureToFile, Es) => "Guardar en un archivo",
        (Key::CaptureToFile, En) => "Save to a file",
        (Key::SettingRecordingFormat, Es) => "Formato de grabación",
        (Key::SettingRecordingFormat, En) => "Recording format",
        (Key::FormatVideo, Es) => "Video (MP4)",
        (Key::FormatVideo, En) => "MP4 video",
        (Key::FormatGif, Es) => "GIF animado",
        (Key::FormatGif, En) => "Animated GIF",
        (Key::SettingLanguage, Es) => "Idioma",
        (Key::SettingLanguage, En) => "Language",
        (Key::LanguageSystem, Es) => "Automático",
        (Key::LanguageSystem, En) => "Automatic",
        (Key::SectionQuality, Es) => "Calidad de imagen",
        (Key::SectionQuality, En) => "Image quality",
        (Key::Presets, Es) => "Preajustes",
        (Key::Presets, En) => "Presets",
        (Key::PresetBalanced, Es) => "Equilibrada",
        (Key::PresetBalanced, En) => "Balanced",
        (Key::PresetHigh, Es) => "Alta",
        (Key::PresetHigh, En) => "High",
        (Key::PresetMaximum, Es) => "Máxima",
        (Key::PresetMaximum, En) => "Maximum",
        (Key::SettingMaxSize, Es) => "Resolución máxima",
        (Key::SettingMaxSize, En) => "Maximum resolution",
        (Key::SettingBitRate, Es) => "Velocidad de datos",
        (Key::SettingBitRate, En) => "Bit rate",
        (Key::SettingCodec, Es) => "Códec de video",
        (Key::SettingCodec, En) => "Video codec",
        (Key::CodecH264, Es) => "H.264 (más compatible)",
        (Key::CodecH264, En) => "H.264 (most compatible)",
        (Key::CodecH265, Es) => "H.265 (menos datos)",
        (Key::CodecH265, En) => "H.265 (less data)",
        (Key::HintVideoRestarts, Es) => "Al cambiarlo, el espejo se vuelve a conectar.",
        (Key::HintVideoRestarts, En) => "Changing it reconnects the mirror.",
        (Key::SectionDevice, Es) => "Dispositivo",
        (Key::SectionDevice, En) => "Device",
        (Key::SettingAudio, Es) => "Audio del dispositivo",
        (Key::SettingAudio, En) => "Device audio",
        (Key::HintAudio, Es) => "Android 11 o superior.",
        (Key::HintAudio, En) => "Android 11 or newer.",
        (Key::SettingClipboard, Es) => "Portapapeles compartido",
        (Key::SettingClipboard, En) => "Shared clipboard",
        (Key::SettingShowTouches, Es) => "Mostrar toques",
        (Key::SettingShowTouches, En) => "Show touches",
        (Key::HintShowTouches, Es) => "Sale en las grabaciones.",
        (Key::HintShowTouches, En) => "Shows in recordings.",
        (Key::SettingStayAwake, Es) => "Mantener pantalla encendida",
        (Key::SettingStayAwake, En) => "Stay awake",
        (Key::DeviceSettingsReadFailed, Es) => "No se pudieron leer los ajustes del teléfono.",
        (Key::DeviceSettingsReadFailed, En) => "Could not read the phone's settings.",
        (Key::DeviceSettingsWriteFailed, Es) => "No se pudo cambiar el ajuste en el teléfono.",
        (Key::DeviceSettingsWriteFailed, En) => "Could not change the setting on the phone.",
        (Key::SectionSupport, Es) => "Soporte",
        (Key::SectionSupport, En) => "Support",
        (Key::DiagnosticsCopy, Es) => "Copiar diagnóstico",
        (Key::DiagnosticsCopy, En) => "Copy diagnostics",
        (Key::DiagnosticsHint, Es) => {
            "Versiones, teléfonos y registro reciente, para reportar un problema."
        }
        (Key::DiagnosticsHint, En) => {
            "Versions, phones and the recent log, for reporting a problem."
        }
        (Key::CopiedShort, Es) => "Copiado",
        (Key::CopiedShort, En) => "Copied",
        (Key::DiagnosticsCopyFailed, Es) => "No se pudo copiar el diagnóstico.",
        (Key::DiagnosticsCopyFailed, En) => "Could not copy the diagnostics.",
        (Key::OpenLogs, Es) => "Abrir carpeta de logs",
        (Key::OpenLogs, En) => "Open logs folder",
        (Key::Open, Es) => "Abrir",
        (Key::Open, En) => "Open",
        (Key::OpenLogsFailed, Es) => "No se pudo abrir la carpeta de logs.",
        (Key::OpenLogsFailed, En) => "Could not open the logs folder.",
        (Key::ResetDefaults, Es) => "Restablecer valores",
        (Key::ResetDefaults, En) => "Reset to defaults",
        (Key::HintH265Unsupported, Es) => {
            "Este Mac no decodifica H.265 por hardware: se usa H.264."
        }
        (Key::HintH265Unsupported, En) => {
            "This Mac cannot decode H.265 in hardware: H.264 is used."
        }
    }
}

/// The text of `key` in the app's language.
pub fn t(key: Key) -> &'static str {
    text(key, locale())
}

/// The label of the button that disconnects the Wi-Fi phone `name`.
pub fn disconnect_label(name: &str, locale: Locale) -> String {
    match locale {
        Locale::Es => format!("Desconectar {name}"),
        Locale::En => format!("Disconnect {name}"),
    }
}

/// The screen reader's label of the video.
pub fn mirror_label(name: &str, locale: Locale) -> String {
    match locale {
        Locale::Es => format!("Pantalla de {name}"),
        Locale::En => format!("{name} screen"),
    }
}

/// Announced when the stream of `name` drops and the reconnect starts.
pub fn reconnecting_announcement(name: &str, locale: Locale) -> String {
    match locale {
        Locale::Es => format!("Se perdió la conexión con {name}. Reconectando…"),
        Locale::En => format!("Lost connection to {name}. Reconnecting…"),
    }
}

/// Announced when the reconnect to `name` gives up.
pub fn gave_up_announcement(name: &str, locale: Locale) -> String {
    match locale {
        Locale::Es => format!("No se pudo reconectar con {name}."),
        Locale::En => format!("Could not reconnect to {name}."),
    }
}

/// Which reconnect attempt runs (`mirror.reconnectAttempt`).
pub fn reconnect_attempt(attempt: usize, max: usize, locale: Locale) -> String {
    match locale {
        Locale::Es => format!("Intento {attempt} de {max}"),
        Locale::En => format!("Attempt {attempt} of {max}"),
    }
}

/// The screen reader's label of a phone that opens (`devices.openNamed`).
pub fn open_label(name: &str, locale: Locale) -> String {
    match locale {
        Locale::Es => format!("Abrir {name}"),
        Locale::En => format!("Open {name}"),
    }
}

/// The screen reader's label of a phone whose mirror window is open: pressing it shows the
/// window.
pub fn mirroring_label(name: &str, locale: Locale) -> String {
    match locale {
        Locale::Es => format!("Mostrar ventana de {name}, duplicando"),
        Locale::En => format!("Show {name}'s window, mirroring"),
    }
}

/// Announced when a mirror window starts connecting.
pub fn mirror_connecting_announcement(name: &str, locale: Locale) -> String {
    match locale {
        Locale::Es => format!("Conectando con {name}"),
        Locale::En => format!("Connecting to {name}"),
    }
}

/// Announced once the video shows.
pub fn mirror_live_announcement(name: &str, locale: Locale) -> String {
    match locale {
        Locale::Es => format!("Espejo de {name} activo. Escape es Atrás."),
        Locale::En => format!("{name}'s mirror is live. Escape is Back."),
    }
}

/// What the screen reader announces when the list changes state.
pub fn devices_announcement(count: usize, locale: Locale) -> String {
    match (count, locale) {
        (1, Locale::Es) => "1 dispositivo".to_owned(),
        (count, Locale::Es) => format!("{count} dispositivos"),
        (1, Locale::En) => "1 device".to_owned(),
        (count, Locale::En) => format!("{count} devices"),
    }
}

/// The language to show: the one picked, or the system's. `system_language` is a BCP 47 tag
/// like `"es-NI"`; any language other than Spanish gets English.
pub fn resolve_locale(preference: Language, system_language: &str) -> Locale {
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
pub fn system_language() -> String {
    objc2_foundation::NSLocale::preferredLanguages()
        .firstObject()
        .map(|language| language.to_string())
        .unwrap_or_default()
}

#[cfg(not(target_os = "macos"))]
pub fn system_language() -> String {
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
/// render: the parts that show text render again on a change ([`crate::screens::live_locale`]),
/// and the menu bar is built again.
pub fn locale() -> Locale {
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
pub fn locale_for(settings: &Settings) -> Locale {
    resolve_locale(settings.language, &system_language())
}

/// Keeps the app's language in step with `hub`'s `language` setting.
pub fn follow_language(hub: &SettingsHub) {
    hub.observe(|settings| set_locale(locale_for(settings)));
}

#[cfg(not(test))]
fn initial_locale() -> Locale {
    SettingsHub::global().with_settings(locale_for)
}

#[cfg(not(test))]
fn follow_settings() {
    follow_language(SettingsHub::global());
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

    /// Each key and the one after it: an exhaustive match, so a new key must be linked in here,
    /// and then [`Key::ALL`] must list it for `all_lists_every_key` to pass.
    fn next(key: Key) -> Option<Key> {
        Some(match key {
            Key::DevicesTitle => Key::Loading,
            Key::Loading => Key::EmptyTitle,
            Key::EmptyTitle => Key::EmptyHint,
            Key::EmptyHint => Key::Refresh,
            Key::Refresh => Key::AdbNotFound,
            Key::AdbNotFound => Key::ListFailed,
            Key::ListFailed => Key::Retry,
            Key::Retry => Key::StatusDevice,
            Key::StatusDevice => Key::StatusOffline,
            Key::StatusOffline => Key::StatusUnauthorized,
            Key::StatusUnauthorized => Key::StatusUnknown,
            Key::StatusUnknown => Key::HintUnauthorized,
            Key::HintUnauthorized => Key::HintReconnect,
            Key::HintReconnect => Key::MirrorStarting,
            Key::MirrorStarting => Key::MirrorFailed,
            Key::MirrorFailed => Key::MirrorReconnectFailed,
            Key::MirrorReconnectFailed => Key::MirrorNoVideo,
            Key::MirrorNoVideo => Key::MirrorReconnecting,
            Key::MirrorReconnecting => Key::Mirroring,
            Key::Mirroring => Key::Close,
            Key::Close => Key::MirrorGaveUpHint,
            Key::MirrorGaveUpHint => Key::MirrorVideoHint,
            Key::MirrorVideoHint => Key::MenuDevices,
            Key::MenuDevices => Key::ToolbarLabel,
            Key::ToolbarLabel => Key::ToolbarVolumeUp,
            Key::ToolbarVolumeUp => Key::ToolbarVolumeDown,
            Key::ToolbarVolumeDown => Key::ToolbarPower,
            Key::ToolbarPower => Key::ToolbarRotate,
            Key::ToolbarRotate => Key::ToolbarFullScreen,
            Key::ToolbarFullScreen => Key::NavigationLabel,
            Key::NavigationLabel => Key::NavigationBack,
            Key::NavigationBack => Key::NavigationHome,
            Key::NavigationHome => Key::NavigationRecents,
            Key::NavigationRecents => Key::MirrorNotSent,
            Key::MirrorNotSent => Key::MenuAbout,
            Key::MenuAbout => Key::MenuHide,
            Key::MenuHide => Key::MenuHideOthers,
            Key::MenuHideOthers => Key::MenuShowAll,
            Key::MenuShowAll => Key::MenuQuit,
            Key::MenuQuit => Key::MenuEdit,
            Key::MenuEdit => Key::MenuUndo,
            Key::MenuUndo => Key::MenuRedo,
            Key::MenuRedo => Key::MenuCut,
            Key::MenuCut => Key::MenuCopy,
            Key::MenuCopy => Key::MenuPaste,
            Key::MenuPaste => Key::MenuSelectAll,
            Key::MenuSelectAll => Key::MenuDevice,
            Key::MenuDevice => Key::MenuRefresh,
            Key::MenuRefresh => Key::MenuRotate,
            Key::MenuRotate => Key::MenuVolumeUp,
            Key::MenuVolumeUp => Key::MenuVolumeDown,
            Key::MenuVolumeDown => Key::MenuPower,
            Key::MenuPower => Key::MenuBack,
            Key::MenuBack => Key::MenuHome,
            Key::MenuHome => Key::MenuRecents,
            Key::MenuRecents => Key::MenuAlwaysOnTop,
            Key::MenuAlwaysOnTop => Key::MenuShowClicks,
            Key::MenuShowClicks => Key::MenuNavigationBar,
            Key::MenuNavigationBar => Key::MenuAudio,
            Key::MenuAudio => Key::MenuView,
            Key::MenuView => Key::MenuFullScreen,
            Key::MenuFullScreen => Key::MenuWindow,
            Key::MenuWindow => Key::MenuMinimize,
            Key::MenuMinimize => Key::MenuClose,
            Key::MenuClose => Key::MenuBringAllToFront,
            Key::MenuBringAllToFront => Key::MenuExitFullScreen,
            Key::MenuExitFullScreen => Key::ToolbarInstallApk,
            Key::ToolbarInstallApk => Key::ApkOnlyApk,
            Key::ApkOnlyApk => Key::ApkNotFound,
            Key::ApkNotFound => Key::ApkInstalling,
            Key::ApkInstalling => Key::ApkInstalled,
            Key::ApkInstalled => Key::ToolbarCapture,
            Key::ToolbarCapture => Key::MenuCapture,
            Key::MenuCapture => Key::CaptureNotReady,
            Key::CaptureNotReady => Key::CaptureFailed,
            Key::CaptureFailed => Key::CaptureTitle,
            Key::CaptureTitle => Key::Cancel,
            Key::Cancel => Key::Copy,
            Key::Copy => Key::SaveEllipsis,
            Key::SaveEllipsis => Key::Copied,
            Key::Copied => Key::SaveScreenshotTitle,
            Key::SaveScreenshotTitle => Key::SaveCancelled,
            Key::SaveCancelled => Key::ScreenshotSaved,
            Key::ScreenshotSaved => Key::ToolbarRecord,
            Key::ToolbarRecord => Key::ToolbarStopRecording,
            Key::ToolbarStopRecording => Key::MenuRecord,
            Key::MenuRecord => Key::Recording,
            Key::Recording => Key::RecordingLimit,
            Key::RecordingLimit => Key::SaveRecordingTitle,
            Key::SaveRecordingTitle => Key::VideoSaved,
            Key::VideoSaved => Key::RecordingSaveFailed,
            Key::RecordingSaveFailed => Key::MakingGif,
            Key::MakingGif => Key::GifSaved,
            Key::GifSaved => Key::RecordingEmpty,
            Key::RecordingEmpty => Key::ConnectWifi,
            Key::ConnectWifi => Key::WifiTitle,
            Key::WifiTitle => Key::WifiIntro,
            Key::WifiIntro => Key::WifiShowQr,
            Key::WifiShowQr => Key::WifiQrLabel,
            Key::WifiQrLabel => Key::WifiStep1,
            Key::WifiStep1 => Key::WifiStep2,
            Key::WifiStep2 => Key::WifiWaiting,
            Key::WifiWaiting => Key::WifiCancelled,
            Key::WifiCancelled => Key::WifiQrFailed,
            Key::WifiQrFailed => Key::Disconnect,
            Key::Disconnect => Key::ConnectionEmulator,
            Key::ConnectionEmulator => Key::AdbMissingTitle,
            Key::AdbMissingTitle => Key::AdbDownload,
            Key::AdbDownload => Key::AdbChoose,
            Key::AdbChoose => Key::AdbChooseTitle,
            Key::AdbChooseTitle => Key::SettingsTitle,
            Key::SettingsTitle => Key::MenuSettings,
            Key::MenuSettings => Key::SectionWindow,
            Key::SectionWindow => Key::SettingNavigationBar,
            Key::SettingNavigationBar => Key::SettingAlwaysOnTop,
            Key::SettingAlwaysOnTop => Key::SettingShowClicks,
            Key::SettingShowClicks => Key::HintShowClicks,
            Key::HintShowClicks => Key::SettingCaptureAction,
            Key::SettingCaptureAction => Key::CapturePreview,
            Key::CapturePreview => Key::CaptureToClipboard,
            Key::CaptureToClipboard => Key::CaptureToFile,
            Key::CaptureToFile => Key::SettingRecordingFormat,
            Key::SettingRecordingFormat => Key::FormatVideo,
            Key::FormatVideo => Key::FormatGif,
            Key::FormatGif => Key::SettingLanguage,
            Key::SettingLanguage => Key::LanguageSystem,
            Key::LanguageSystem => Key::SectionQuality,
            Key::SectionQuality => Key::Presets,
            Key::Presets => Key::PresetBalanced,
            Key::PresetBalanced => Key::PresetHigh,
            Key::PresetHigh => Key::PresetMaximum,
            Key::PresetMaximum => Key::SettingMaxSize,
            Key::SettingMaxSize => Key::SettingBitRate,
            Key::SettingBitRate => Key::SettingCodec,
            Key::SettingCodec => Key::CodecH264,
            Key::CodecH264 => Key::CodecH265,
            Key::CodecH265 => Key::HintVideoRestarts,
            Key::HintVideoRestarts => Key::SectionDevice,
            Key::SectionDevice => Key::SettingAudio,
            Key::SettingAudio => Key::HintAudio,
            Key::HintAudio => Key::SettingClipboard,
            Key::SettingClipboard => Key::SettingShowTouches,
            Key::SettingShowTouches => Key::HintShowTouches,
            Key::HintShowTouches => Key::SettingStayAwake,
            Key::SettingStayAwake => Key::DeviceSettingsReadFailed,
            Key::DeviceSettingsReadFailed => Key::DeviceSettingsWriteFailed,
            Key::DeviceSettingsWriteFailed => Key::SectionSupport,
            Key::SectionSupport => Key::DiagnosticsCopy,
            Key::DiagnosticsCopy => Key::DiagnosticsHint,
            Key::DiagnosticsHint => Key::CopiedShort,
            Key::CopiedShort => Key::DiagnosticsCopyFailed,
            Key::DiagnosticsCopyFailed => Key::OpenLogs,
            Key::OpenLogs => Key::Open,
            Key::Open => Key::OpenLogsFailed,
            Key::OpenLogsFailed => Key::ResetDefaults,
            Key::ResetDefaults => Key::HintH265Unsupported,
            Key::HintH265Unsupported => return None,
        })
    }

    #[test]
    fn all_lists_every_key() {
        let chain: Vec<Key> =
            std::iter::successors(Some(Key::DevicesTitle), |key| next(*key)).collect();
        assert_eq!(chain, Key::ALL);
    }

    #[test]
    fn system_follows_spanish_and_anything_else_is_english() {
        assert_eq!(resolve_locale(Language::System, "es-NI"), Locale::Es);
        assert_eq!(resolve_locale(Language::System, "es"), Locale::Es);
        assert_eq!(resolve_locale(Language::System, "ES-419"), Locale::Es);
        assert_eq!(resolve_locale(Language::System, "en-US"), Locale::En);
        assert_eq!(resolve_locale(Language::System, "fr-FR"), Locale::En);
        assert_eq!(resolve_locale(Language::System, "pt-BR"), Locale::En);
        assert_eq!(resolve_locale(Language::System, ""), Locale::En);
    }

    #[test]
    fn a_picked_language_ignores_the_system() {
        assert_eq!(resolve_locale(Language::Es, "en-US"), Locale::Es);
        assert_eq!(resolve_locale(Language::En, "es-NI"), Locale::En);
    }

    #[test]
    fn every_text_exists() {
        for locale in [Locale::Es, Locale::En] {
            for key in Key::ALL {
                assert!(
                    !text(key, locale).trim().is_empty(),
                    "{key:?} in {locale:?}"
                );
            }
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
            // The window's bars, all at once.
            &[
                Key::ToolbarVolumeUp,
                Key::ToolbarVolumeDown,
                Key::ToolbarPower,
                Key::ToolbarRotate,
                Key::ToolbarFullScreen,
                Key::NavigationBack,
                Key::NavigationHome,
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
    fn english_is_a_translation_not_a_copy() {
        for key in Key::ALL {
            assert_ne!(text(key, Locale::Es), text(key, Locale::En), "{key:?}");
        }
    }

    #[test]
    fn the_retry_button_named_in_the_adb_hint_exists() {
        for locale in [Locale::Es, Locale::En] {
            assert!(text(Key::AdbNotFound, locale).contains(text(Key::Retry, locale)));
            assert!(text(Key::MirrorGaveUpHint, locale).contains(text(Key::Retry, locale)));
        }
    }

    #[test]
    fn the_reconnect_announcements_name_the_phone() {
        for locale in [Locale::Es, Locale::En] {
            assert!(reconnecting_announcement("Pixel 8", locale).contains("Pixel 8"));
            assert!(gave_up_announcement("Pixel 8", locale).contains("Pixel 8"));
        }
    }

    #[test]
    fn the_reconnect_attempt_counts_up_to_its_budget() {
        assert_eq!(reconnect_attempt(3, 12, Locale::Es), "Intento 3 de 12");
        assert_eq!(reconnect_attempt(3, 12, Locale::En), "Attempt 3 of 12");
    }

    #[test]
    fn labels_fill_in_their_parameter() {
        assert_eq!(mirror_label("Pixel 8", Locale::Es), "Pantalla de Pixel 8");
        assert_eq!(mirror_label("Pixel 8", Locale::En), "Pixel 8 screen");
        assert_eq!(open_label("Pixel 8", Locale::Es), "Abrir Pixel 8");
        assert_eq!(open_label("Pixel 8", Locale::En), "Open Pixel 8");
        assert_eq!(
            disconnect_label("Pixel 8", Locale::Es),
            "Desconectar Pixel 8"
        );
        assert_eq!(
            disconnect_label("Pixel 8", Locale::En),
            "Disconnect Pixel 8"
        );
        assert_eq!(devices_announcement(1, Locale::Es), "1 dispositivo");
        assert_eq!(devices_announcement(3, Locale::Es), "3 dispositivos");
        assert_eq!(devices_announcement(1, Locale::En), "1 device");
        assert_eq!(devices_announcement(0, Locale::En), "0 devices");
        assert_eq!(
            mirroring_label("Pixel 8", Locale::Es),
            "Mostrar ventana de Pixel 8, duplicando"
        );
        assert_eq!(
            mirroring_label("Pixel 8", Locale::En),
            "Show Pixel 8's window, mirroring"
        );
        assert_eq!(
            mirror_connecting_announcement("Pixel 8", Locale::En),
            "Connecting to Pixel 8"
        );
        assert_eq!(
            mirror_live_announcement("Pixel 8", Locale::Es),
            "Espejo de Pixel 8 activo. Escape es Atrás."
        );
    }

    #[test]
    fn unit_tests_default_to_spanish() {
        assert_eq!(locale(), Locale::Es);
        assert_eq!(t(Key::Retry), "Reintentar");
    }

    #[test]
    fn a_picked_language_wins_over_the_system_in_settings() {
        let mut settings = Settings {
            language: Language::En,
            ..Settings::default()
        };
        assert_eq!(locale_for(&settings), Locale::En);
        settings.language = Language::Es;
        assert_eq!(locale_for(&settings), Locale::Es);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn the_system_language_is_a_language_tag() {
        let language = system_language();
        assert!(language.is_empty() || language.chars().next().unwrap().is_ascii_alphabetic());
    }
}
