//! Where the phones and their mirrors come from. The screens only see [`DeviceSource`], so tests
//! drive every state with a fake and the app uses adb and scrcpy.

use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::{Arc, Once};
use std::time::Duration;

use crate::diagnostics::Report;
use masaya_core::adb::pairing::{PairingCode, PairingTiming, pair_by_qr};
use masaya_core::adb::{AdbCli, AdbServer, AndroidDevice, DeviceSettingKey, DeviceSettings};
use masaya_core::scrcpy::options::SERVER_VERSION;
use masaya_core::scrcpy::{MirrorOptions, ScrcpySession, StartConfig, VideoCodec};
use masaya_core::{AdbError, ErrorCode, Locale, Msg};

use crate::mirror::codec::hevc_supported;
use crate::mirror::server;
use crate::settings::{Settings, SettingsHub};

/// `adb start-server` can take a while the first time; it also tells early when adb is missing.
const START_SERVER_TIMEOUT: Duration = Duration::from_secs(15);

/// Why the list could not be read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoadError {
    /// `Some(AdbNotFound)` when there is no adb to run: the screen tells how to install it.
    pub code: Option<ErrorCode>,
    /// The detail, meant for the user ([`AdbError::user_message`]).
    pub detail: String,
}

impl LoadError {
    pub fn from_adb(error: &AdbError, locale: Locale) -> Self {
        Self {
            code: matches!(error, AdbError::NotFound).then_some(ErrorCode::AdbNotFound),
            detail: error.user_message(locale),
        }
    }

    /// Any other failure, with its detail.
    pub fn other(detail: impl Into<String>) -> Self {
        Self {
            code: None,
            detail: detail.into(),
        }
    }
}

/// A list of phones, or why it could not be read.
pub type DevicesResult = Result<Vec<AndroidDevice>, LoadError>;

/// The future of one load. `Send`, so it runs off the engine thread (`nsh_core::background`).
pub type DevicesFuture = Pin<Box<dyn Future<Output = DevicesResult> + Send>>;

/// A started mirror, or the text to show the user.
pub type MirrorResult = Result<ScrcpySession, String>;

/// The future of a mirror start. `Send`: it runs off the engine thread.
pub type MirrorFuture = Pin<Box<dyn Future<Output = MirrorResult> + Send>>;

/// The future of an APK install: `Err` holds the text to show the user. `Send`: it runs off the
/// engine thread.
pub type InstallFuture = Pin<Box<dyn Future<Output = Result<(), String>> + Send>>;

/// What adb said, for the user, or why it failed.
pub type MessageResult = Result<String, String>;

/// The future of a network command (pair, disconnect). `Send`: it runs off the engine thread.
pub type MessageFuture = Pin<Box<dyn Future<Output = MessageResult> + Send>>;

/// The future of a check, `Err` with the text to show.
pub type CheckFuture = Pin<Box<dyn Future<Output = Result<(), String>> + Send>>;

/// The future of reading the phone's developer options, `Err` with the text to show.
pub type DeviceSettingsFuture =
    Pin<Box<dyn Future<Output = Result<DeviceSettings, String>> + Send>>;

pub trait DeviceSource: Send + Sync + 'static {
    /// Lists the phones. `start_server` is true on the first load and on a retry, when adb may
    /// not be running yet; the 2 s refreshes skip it.
    fn list(self: Arc<Self>, start_server: bool) -> DevicesFuture;

    /// Starts mirroring the phone `serial`: pushes and starts the scrcpy server, connects video
    /// and control.
    fn start_mirror(self: Arc<Self>, serial: String) -> MirrorFuture;

    /// Installs (or reinstalls) the APK at `path` on the phone `serial`. `path` passed
    /// [`crate::apk::check`].
    fn install_apk(self: Arc<Self>, serial: String, path: PathBuf) -> InstallFuture;

    /// The diagnostic report ([`crate::diagnostics`]): versions, adb, the phones and the log.
    fn diagnostics(self: Arc<Self>) -> MessageFuture;

    /// Reads Show touches and Stay awake on the phone `serial`.
    fn device_settings(self: Arc<Self>, serial: String) -> DeviceSettingsFuture;

    /// Turns `key` on or off on the phone `serial`.
    fn set_device_setting(
        self: Arc<Self>,
        serial: String,
        key: DeviceSettingKey,
        enabled: bool,
    ) -> CheckFuture;

    /// Waits for the phone that scans the QR of `code`, pairs with it and connects to it.
    /// Dropping the future cancels the pairing.
    fn pair_by_qr(self: Arc<Self>, code: PairingCode) -> MessageFuture;

    /// Disconnects the Wi-Fi phone `id`.
    fn disconnect(self: Arc<Self>, id: String) -> MessageFuture;

    /// Uses the adb at `path` from now on, once it proves to be adb, and remembers it.
    fn use_adb(self: Arc<Self>, path: PathBuf) -> CheckFuture;
}

fn mirror_options(settings: &Settings) -> MirrorOptions {
    options_for(settings, hevc_supported())
}

/// The saved settings, with H.264 instead of a saved H.265 when the Mac cannot decode H.265 in
/// hardware (`hevc_decodes`). The saved codec stays on disk.
fn options_for(settings: &Settings, hevc_decodes: bool) -> MirrorOptions {
    let saved = settings.mirror_options();
    let video_codec = match saved.video_codec {
        VideoCodec::H265 if !hevc_decodes => {
            static WARNED: Once = Once::new();
            WARNED.call_once(|| {
                log::warn!("mirror: this Mac does not decode H.265 in hardware; asking for H.264");
            });
            VideoCodec::H264
        }
        codec => codec,
    };
    MirrorOptions {
        video_codec,
        ..saved
    }
}

/// "macOS 15.1 aarch64", from `sw_vers`.
fn system_description() -> String {
    let version = std::process::Command::new("/usr/bin/sw_vers")
        .arg("-productVersion")
        .output()
        .ok()
        .map(|output| String::from_utf8_lossy(&output.stdout).trim().to_owned())
        .filter(|version| !version.is_empty())
        .unwrap_or_else(|| "?".to_owned());
    format!("macOS {version} {}", std::env::consts::ARCH)
}

/// The phones adb sees, through the `adb` executable.
pub struct AdbSource {
    adb: AdbCli,
    settings: SettingsHub,
}

impl AdbSource {
    /// With the app's settings ([`SettingsHub::global`]).
    pub fn new(locale: Locale) -> Self {
        Self::with_settings(locale, SettingsHub::global().clone())
    }

    /// With the adb the user picked, if they did.
    pub fn with_settings(locale: Locale, settings: SettingsHub) -> Self {
        let adb = AdbCli::new(locale);
        adb.set_custom_path(settings.with_settings(|s| s.adb_path.clone().map(PathBuf::from)));
        Self { adb, settings }
    }
}

impl DeviceSource for AdbSource {
    fn list(self: Arc<Self>, start_server: bool) -> DevicesFuture {
        Box::pin(async move {
            let locale = self.adb.locale();
            if start_server {
                self.adb
                    .run(&["start-server"], START_SERVER_TIMEOUT)
                    .await
                    .map_err(|error| LoadError::from_adb(&error, locale))?;
            }
            self.adb
                .list_devices()
                .await
                .map_err(|error| LoadError::from_adb(&error, locale))
        })
    }

    fn start_mirror(self: Arc<Self>, serial: String) -> MirrorFuture {
        Box::pin(async move {
            let locale = self.adb.locale();
            // `adb start-server` also tells early when adb is missing.
            self.adb
                .run(&["start-server"], START_SERVER_TIMEOUT)
                .await
                .map_err(|error| error.user_message(locale))?;
            let jar = server::server_jar()
                .map_err(|path| Msg::ScrcpyMissing(&path.to_string_lossy()).text(locale))?;
            // Read at each start, so a changed setting applies to the next mirror.
            let options = self.settings.with_settings(mirror_options);
            ScrcpySession::start(
                &AdbServer::default(),
                &serial,
                &jar,
                &options,
                StartConfig::default(),
            )
            .await
            .map_err(|error| error.user_message(locale))
        })
    }

    fn diagnostics(self: Arc<Self>) -> MessageFuture {
        Box::pin(async move {
            let home = std::env::var("HOME").unwrap_or_default();
            let log = crate::logging::log_directory(&home)
                .and_then(|folder| std::fs::read_to_string(folder.join("nsh.log")).ok())
                .unwrap_or_default();
            let report = Report {
                generated: crate::logging::iso_utc(std::time::SystemTime::now()),
                app_version: env!("CARGO_PKG_VERSION").to_owned(),
                scrcpy_version: SERVER_VERSION.to_owned(),
                system: system_description(),
                language: match crate::i18n::locale() {
                    Locale::Es => "es",
                    Locale::En => "en",
                }
                .to_owned(),
                adb_path: self
                    .adb
                    .executable_path()
                    .await
                    .map(|path| path.to_string_lossy().into_owned()),
                adb_version: self
                    .adb
                    .version()
                    .await
                    .map_err(|error| error.user_message(Locale::En)),
                devices: self
                    .adb
                    .list_devices()
                    .await
                    .map_err(|error| error.user_message(Locale::En)),
                log,
            };
            Ok(report.render(&home))
        })
    }

    fn device_settings(self: Arc<Self>, serial: String) -> DeviceSettingsFuture {
        Box::pin(async move {
            self.adb
                .device_settings(&serial)
                .await
                .map_err(|error| error.user_message(self.adb.locale()))
        })
    }

    fn set_device_setting(
        self: Arc<Self>,
        serial: String,
        key: DeviceSettingKey,
        enabled: bool,
    ) -> CheckFuture {
        Box::pin(async move {
            self.adb
                .set_device_setting(&serial, key, enabled)
                .await
                .map_err(|error| error.user_message(self.adb.locale()))
        })
    }

    fn install_apk(self: Arc<Self>, serial: String, path: PathBuf) -> InstallFuture {
        Box::pin(async move {
            let locale = self.adb.locale();
            self.adb
                .install_apk(&serial, &path)
                .await
                .map_err(|error| error.user_message(locale))
        })
    }

    fn pair_by_qr(self: Arc<Self>, code: PairingCode) -> MessageFuture {
        Box::pin(async move {
            let locale = self.adb.locale();
            pair_by_qr(&self.adb, &code, PairingTiming::default(), locale)
                .await
                .map(|paired| paired.message().to_owned())
                .map_err(|error| error.user_message(locale))
        })
    }

    fn disconnect(self: Arc<Self>, id: String) -> MessageFuture {
        Box::pin(async move {
            let locale = self.adb.locale();
            self.adb
                .disconnect(&id)
                .await
                .map_err(|error| error.user_message(locale))
        })
    }

    fn use_adb(self: Arc<Self>, path: PathBuf) -> CheckFuture {
        Box::pin(async move {
            if !AdbCli::verify_executable(&path).await {
                return Err(Msg::NotAdb.text(self.adb.locale()));
            }
            self.adb.set_custom_path(Some(path.clone()));
            self.settings.update(|settings| {
                settings.adb_path = Some(path.to_string_lossy().into_owned());
            });
            Ok(())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn the_adb_the_user_picked_is_the_one_that_runs() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("masaya-source-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let adb = dir.join("adb");
        std::fs::write(&adb, "#!/bin/sh\n").unwrap();
        std::fs::set_permissions(&adb, std::fs::Permissions::from_mode(0o755)).unwrap();
        let settings = SettingsHub::in_memory(Settings {
            adb_path: Some(adb.to_string_lossy().into_owned()),
            ..Settings::default()
        });
        let source = AdbSource::with_settings(Locale::Es, settings);
        let found = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap()
            .block_on(source.adb.executable_path());
        std::fs::remove_dir_all(&dir).ok();
        assert_eq!(found, Some(adb));
    }

    #[test]
    fn a_missing_adb_keeps_its_code() {
        let error = LoadError::from_adb(&AdbError::NotFound, Locale::Es);
        assert_eq!(error.code, Some(ErrorCode::AdbNotFound));
        let error = LoadError::from_adb(&AdbError::TimedOut, Locale::Es);
        assert_eq!(error.code, None);
        assert!(!error.detail.is_empty());
    }

    #[test]
    fn the_mirror_requests_the_saved_codec_when_the_mac_decodes_it() {
        let mut settings = Settings::default();
        settings.mirror.max_size = 1280;
        settings.mirror.video_bit_rate = 8_000_000;
        settings.mirror.video_codec = VideoCodec::H265;
        settings.audio = true;
        settings.clipboard_sync = false;
        let saved = MirrorOptions {
            max_size: 1280,
            video_bit_rate: 8_000_000,
            video_codec: VideoCodec::H265,
            audio_enabled: true,
            clipboard_sync: false,
        };
        assert_eq!(options_for(&settings, true), saved);
        assert_eq!(
            options_for(&settings, false),
            MirrorOptions {
                video_codec: VideoCodec::H264,
                ..saved
            }
        );
        assert_eq!(settings.mirror.video_codec, VideoCodec::H265);

        settings.mirror.video_codec = VideoCodec::H264;
        for hevc_decodes in [true, false] {
            assert_eq!(
                options_for(&settings, hevc_decodes).video_codec,
                VideoCodec::H264
            );
        }
    }

    #[test]
    fn defaults_sync_the_clipboard_without_audio() {
        assert_eq!(
            mirror_options(&Settings::default()),
            MirrorOptions {
                audio_enabled: false,
                clipboard_sync: true,
                ..MirrorOptions::default()
            }
        );
    }
}
