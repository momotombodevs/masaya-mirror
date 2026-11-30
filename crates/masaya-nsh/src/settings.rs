//! The user's settings in `~/Library/Application Support/Masaya/settings.json`: camelCase keys,
//! the same file earlier versions of Masaya wrote.
//!
//! - A field that is missing or has a bad value falls back to its default; the others are kept.
//! - Keys this version does not know are kept and written back, so a newer version's settings
//!   survive a trip through an older one.
//! - Every write goes to a temp file beside `settings.json` and is renamed over it, so a crash
//!   never leaves half a file.
//! - A file that exists but cannot be read or parsed is copied to `settings.json.bak` before the
//!   first save replaces it.
//!
//! [`SettingsHub`] is the one copy the whole process shares: every window reads it and can
//! subscribe to its changes.

use std::io::{self, Write as _};
use std::os::unix::fs::{OpenOptionsExt as _, PermissionsExt as _};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

use masaya_core::scrcpy::{MirrorOptions, VideoCodec};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use tokio::sync::watch;

use crate::lock::LockExt;

const MIN_MAX_SIZE: u32 = 256;
const MAX_MAX_SIZE: u32 = 8192;
const MIN_BIT_RATE: u32 = 1_000_000;
const MAX_BIT_RATE: u32 = 100_000_000;

/// What happens right after taking a screenshot.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CaptureAction {
    #[default]
    Preview,
    Copy,
    Save,
}

impl CaptureAction {
    pub(crate) const ALL: [Self; 3] = [Self::Preview, Self::Copy, Self::Save];
}

/// What the record button produces.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RecordingFormat {
    #[default]
    Video,
    Gif,
}

impl RecordingFormat {
    pub(crate) const ALL: [Self; 2] = [Self::Video, Self::Gif];
}

/// The language the user picked: a fixed one, or the system's.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Language {
    #[default]
    System,
    Es,
    En,
}

impl Language {
    pub(crate) const ALL: [Self; 3] = [Self::System, Self::Es, Self::En];
}

/// The video settings a mirror starts with.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MirrorSettings {
    pub max_size: u32,
    pub video_bit_rate: u32,
    pub video_codec: VideoCodec,
    /// Keys of `mirror` this version does not know, written back untouched.
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl Default for MirrorSettings {
    fn default() -> Self {
        let options = MirrorOptions::default();
        Self {
            max_size: options.max_size,
            video_bit_rate: options.video_bit_rate,
            video_codec: options.video_codec,
            extra: Map::new(),
        }
    }
}

/// Everything `settings.json` holds.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Settings {
    pub mirror: MirrorSettings,
    /// Back, Home and Recents under the screen.
    pub navigation_bar: bool,
    pub always_on_top: bool,
    /// Draws a dot in the mirror window where the mouse touches the screen.
    pub show_clicks: bool,
    pub capture_action: CaptureAction,
    pub recording_format: RecordingFormat,
    /// Plays the device audio (Android 11 or newer).
    pub audio: bool,
    /// Keeps the computer and device clipboards equal.
    pub clipboard_sync: bool,
    pub language: Language,
    /// The adb the user picked, when it is not the one on `PATH`.
    pub adb_path: Option<String>,
    /// Where screenshots and recordings are saved, when the user picked a folder.
    pub save_directory: Option<String>,
    /// Keys this version does not know, written back untouched.
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl Default for Settings {
    fn default() -> Self {
        let options = MirrorOptions::default();
        Self {
            mirror: MirrorSettings::default(),
            navigation_bar: true,
            always_on_top: false,
            show_clicks: true,
            capture_action: CaptureAction::default(),
            recording_format: RecordingFormat::default(),
            audio: options.audio_enabled,
            clipboard_sync: options.clipboard_sync,
            language: Language::default(),
            adb_path: None,
            save_directory: None,
            extra: Map::new(),
        }
    }
}

/// A setting that is on or off: the menu's check marks and the settings panel's switches.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum BoolSetting {
    NavigationBar,
    AlwaysOnTop,
    ShowClicks,
    /// The phone's audio, from the next mirror that starts.
    Audio,
    ClipboardSync,
}

impl BoolSetting {
    pub(crate) fn is_on(self, settings: &Settings) -> bool {
        match self {
            Self::NavigationBar => settings.navigation_bar,
            Self::AlwaysOnTop => settings.always_on_top,
            Self::ShowClicks => settings.show_clicks,
            Self::Audio => settings.audio,
            Self::ClipboardSync => settings.clipboard_sync,
        }
    }

    pub(crate) fn set(self, settings: &mut Settings, on: bool) {
        let field = match self {
            Self::NavigationBar => &mut settings.navigation_bar,
            Self::AlwaysOnTop => &mut settings.always_on_top,
            Self::ShowClicks => &mut settings.show_clicks,
            Self::Audio => &mut settings.audio,
            Self::ClipboardSync => &mut settings.clipboard_sync,
        };
        *field = on;
    }

    /// Turns it the other way.
    pub(crate) fn flip(self, settings: &mut Settings) {
        self.set(settings, !self.is_on(settings));
    }
}

impl Settings {
    /// Lenient, for a file on disk: keeps every valid field and falls back to the default for
    /// the rest. Anything that is not a JSON object gives the defaults.
    fn from_json(raw: &Value) -> Self {
        let defaults = Self::default();
        let Some(raw) = raw.as_object() else {
            return defaults;
        };
        let known = defaults.to_json();
        Self {
            mirror: parse_mirror(raw.get("mirror")),
            navigation_bar: field(raw, "navigationBar").unwrap_or(defaults.navigation_bar),
            always_on_top: field(raw, "alwaysOnTop").unwrap_or(defaults.always_on_top),
            show_clicks: field(raw, "showClicks").unwrap_or(defaults.show_clicks),
            capture_action: field(raw, "captureAction").unwrap_or(defaults.capture_action),
            recording_format: field(raw, "recordingFormat").unwrap_or(defaults.recording_format),
            audio: field(raw, "audio").unwrap_or(defaults.audio),
            clipboard_sync: field(raw, "clipboardSync").unwrap_or(defaults.clipboard_sync),
            language: field(raw, "language").unwrap_or(defaults.language),
            adb_path: non_empty_string(raw.get("adbPath")),
            save_directory: non_empty_string(raw.get("saveDirectory")),
            extra: raw
                .iter()
                .filter(|(key, _)| known.get(key.as_str()).is_none())
                .map(|(key, value)| (key.clone(), value.clone()))
                .collect(),
        }
    }

    fn to_json(&self) -> Value {
        // Only plain fields and a JSON map: serializing cannot fail.
        serde_json::to_value(self).unwrap_or_else(|_| Value::Object(Map::new()))
    }

    /// The same settings with every out-of-range value back at its default, as if read from disk.
    fn sanitized(&self) -> Self {
        Self::from_json(&self.to_json())
    }

    /// What scrcpy is asked for, from the saved video settings.
    pub(crate) fn mirror_options(&self) -> MirrorOptions {
        MirrorOptions {
            max_size: self.mirror.max_size,
            video_bit_rate: self.mirror.video_bit_rate,
            video_codec: self.mirror.video_codec,
            audio_enabled: self.audio,
            clipboard_sync: self.clipboard_sync,
        }
    }
}

/// The value of `key`, when it is there and of the right type.
fn field<T: DeserializeOwned>(raw: &Map<String, Value>, key: &str) -> Option<T> {
    T::deserialize(raw.get(key)?).ok()
}

fn integer_in_range(value: Option<&Value>, min: u32, max: u32) -> Option<u32> {
    // `as_u64` is `None` for negative and fractional numbers (`1920.5`).
    let value = value?.as_u64()?;
    u32::try_from(value)
        .ok()
        .filter(|value| (min..=max).contains(value))
}

/// The saved video settings, or the defaults when one of them is missing or out of range. Keys
/// of a newer version are kept either way.
fn parse_mirror(value: Option<&Value>) -> MirrorSettings {
    let Some(value) = value.and_then(Value::as_object) else {
        return MirrorSettings::default();
    };
    let known = || {
        Some(MirrorSettings {
            max_size: integer_in_range(value.get("maxSize"), MIN_MAX_SIZE, MAX_MAX_SIZE)?,
            video_bit_rate: integer_in_range(
                value.get("videoBitRate"),
                MIN_BIT_RATE,
                MAX_BIT_RATE,
            )?,
            video_codec: field(value, "videoCodec")?,
            extra: Map::new(),
        })
    };
    let mut mirror = known().unwrap_or_default();
    mirror.extra = value
        .iter()
        .filter(|(key, _)| !matches!(key.as_str(), "maxSize" | "videoBitRate" | "videoCodec"))
        .map(|(key, value)| (key.clone(), value.clone()))
        .collect();
    mirror
}

fn non_empty_string(value: Option<&Value>) -> Option<String> {
    value
        .and_then(Value::as_str)
        .filter(|text| !text.is_empty())
        .map(str::to_owned)
}

/// Overrides [`default_path`] for [`SettingsHub::global`]; tests point it at a temp file.
pub const SETTINGS_PATH_ENV: &str = "MASAYA_SETTINGS_PATH";

/// `$MASAYA_SETTINGS_PATH` when set, else [`default_path`].
fn app_path() -> Option<PathBuf> {
    std::env::var_os(SETTINGS_PATH_ENV)
        .filter(|path| !path.is_empty())
        .map(PathBuf::from)
        .or_else(default_path)
}

/// `~/Library/Application Support/Masaya/settings.json`. `None` without a `$HOME`.
fn default_path() -> Option<PathBuf> {
    let home = std::env::var_os("HOME").filter(|home| !home.is_empty())?;
    Some(
        PathBuf::from(home)
            .join("Library")
            .join("Application Support")
            .join("Masaya")
            .join("settings.json"),
    )
}

/// What [`load`] found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LoadState {
    /// Read and parsed (bad fields fall back to their defaults), or no file yet.
    Fine,
    /// The file is there but could not be read or is not JSON: it must be backed up before it
    /// is replaced.
    Damaged,
}

/// Reads `path`. No file is the normal first run; anything else is logged and gives defaults.
fn load(path: &Path) -> (Settings, LoadState) {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return (Settings::default(), LoadState::Fine);
        }
        Err(error) => {
            log::error!("could not read the settings file, using defaults: {error}");
            return (Settings::default(), LoadState::Damaged);
        }
    };
    match serde_json::from_str::<Value>(&text) {
        Ok(raw) => (Settings::from_json(&raw), LoadState::Fine),
        Err(error) => {
            log::error!("the settings file is not valid JSON, using defaults: {error}");
            (Settings::default(), LoadState::Damaged)
        }
    }
}

/// `settings.json.bak` beside `path`.
fn backup_path(path: &Path) -> PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(".bak");
    path.with_file_name(name)
}

/// Mode of a settings file that did not exist before.
const NEW_FILE_MODE: u32 = 0o644;

/// Writes `settings` to `path` through a temp file in the same folder, renamed over it. The temp
/// file is private (0600) while it is written, then takes the mode of the file it replaces.
fn save(path: &Path, settings: &Settings) -> io::Result<()> {
    let dir = path.parent().unwrap_or_else(|| Path::new("."));
    std::fs::create_dir_all(dir)?;
    let mut temp_name = path.file_name().unwrap_or_default().to_os_string();
    temp_name.push(format!(".{}.tmp", std::process::id()));
    let temp = dir.join(temp_name);
    let result = (|| {
        let mut text =
            serde_json::to_string_pretty(&settings.to_json()).map_err(io::Error::other)?;
        text.push('\n');
        let mode = match std::fs::metadata(path) {
            Ok(metadata) => metadata.permissions().mode() & 0o7777,
            Err(_) => NEW_FILE_MODE,
        };
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&temp)?;
        file.write_all(text.as_bytes())?;
        file.sync_all()?;
        file.set_permissions(std::fs::Permissions::from_mode(mode))?;
        std::fs::rename(&temp, path)
    })();
    if result.is_err() {
        // Best effort: the temp file may never have been created.
        let _ = std::fs::remove_file(&temp);
    }
    result
}

/// The process's settings, shared by every window. Cloning shares the same settings.
#[derive(Clone)]
pub struct SettingsHub {
    inner: Arc<HubInner>,
}

/// Called synchronously after each change, with the new settings.
type Observer = Box<dyn Fn(&Settings) + Send + Sync>;

struct HubInner {
    /// `None`: kept in memory only (no `$HOME`, or a test).
    path: Option<PathBuf>,
    sender: watch::Sender<Settings>,
    /// One read-modify-write at a time, so two windows cannot lose each other's change.
    writing: Mutex<WriteState>,
    observers: Mutex<Vec<Observer>>,
}

struct WriteState {
    /// The file on disk could not be read: copy it to `.bak` before replacing it.
    backup_pending: bool,
}

impl SettingsHub {
    /// Loads `path` (defaults when it is missing or unreadable) and saves every change to it.
    pub fn open(path: PathBuf) -> Self {
        let (settings, state) = load(&path);
        Self::with(Some(path), settings, state == LoadState::Damaged)
    }

    /// Settings that are never saved.
    pub fn in_memory(settings: Settings) -> Self {
        Self::with(None, settings, false)
    }

    fn with(path: Option<PathBuf>, settings: Settings, backup_pending: bool) -> Self {
        Self {
            inner: Arc::new(HubInner {
                path,
                sender: watch::Sender::new(settings),
                writing: Mutex::new(WriteState { backup_pending }),
                observers: Mutex::new(Vec::new()),
            }),
        }
    }

    /// The app's settings, from [`app_path`], loaded on first use. Unit tests get settings in
    /// memory, so they never touch the user's file.
    pub fn global() -> &'static SettingsHub {
        static GLOBAL: OnceLock<SettingsHub> = OnceLock::new();
        GLOBAL.get_or_init(|| {
            if cfg!(test) {
                return Self::in_memory(Settings::default());
            }
            match app_path() {
                Some(path) => Self::open(path),
                None => {
                    log::warn!("no $HOME: settings are not saved");
                    Self::in_memory(Settings::default())
                }
            }
        })
    }

    /// The file the settings are saved to; `None` in memory.
    pub fn path(&self) -> Option<&Path> {
        self.inner.path.as_deref()
    }

    pub fn get(&self) -> Settings {
        self.inner.sender.borrow().clone()
    }

    /// Reads one value without cloning the whole settings. Holds a read lock while `read` runs:
    /// calling [`SettingsHub::update`] from inside `read` deadlocks.
    pub fn with_settings<T>(&self, read: impl FnOnce(&Settings) -> T) -> T {
        read(&self.inner.sender.borrow())
    }

    /// Notified on every change, from any window.
    pub(crate) fn subscribe(&self) -> watch::Receiver<Settings> {
        self.inner.sender.subscribe()
    }

    /// Runs `observer` on each change, before the subscribers hear of it (so the app's language
    /// is already the new one when windows redraw), on the thread that made it. It runs inside
    /// [`SettingsHub::update`]: it must be quick and must not call `update` (that deadlocks).
    pub(crate) fn observe(&self, observer: impl Fn(&Settings) + Send + Sync + 'static) {
        self.inner.observers.lock_ok().push(Box::new(observer));
    }

    /// Changes the settings, saves them and tells the subscribers. Out-of-range values go back to
    /// their defaults. A failed save is logged and the change stays in memory for this run.
    ///
    /// Blocking: it writes (and fsyncs) the file, so call it off the UI thread, or use
    /// [`SettingsHub::change_async`]. `change` runs under the hub's write lock: calling `update`
    /// from inside it, or from inside [`SettingsHub::with_settings`], deadlocks.
    pub fn update(&self, change: impl FnOnce(&mut Settings)) -> Settings {
        self.change(change).1
    }

    /// [`SettingsHub::update`], also giving back the settings it changed: both read under the same
    /// lock, so two changes at once never both see the old value.
    pub(crate) fn change(&self, change: impl FnOnce(&mut Settings)) -> (Settings, Settings) {
        let mut writing = self.inner.writing.lock_ok();
        let before = self.get();
        let mut next = before.clone();
        change(&mut next);
        let next = next.sanitized();
        if next == before {
            return (before, next);
        }
        if let Some(path) = &self.inner.path {
            save_with_backup(&mut writing, path, &next);
        }
        for observer in self.inner.observers.lock_ok().iter() {
            observer(&next);
        }
        self.inner.sender.send_replace(next.clone());
        (before, next)
    }

    /// [`SettingsHub::change`] on Tokio's blocking pool.
    pub(crate) async fn change_async(
        &self,
        change: impl FnOnce(&mut Settings) + Send + 'static,
    ) -> Result<(Settings, Settings), tokio::task::JoinError> {
        let hub = self.clone();
        tokio::task::spawn_blocking(move || hub.change(change)).await
    }
}

/// Saves, first copying a damaged file to `.bak` (overwriting an older backup). Without a backup
/// the file is not replaced: the change stays in memory and the backup is retried on the next
/// change.
fn save_with_backup(writing: &mut WriteState, path: &Path, settings: &Settings) {
    if writing.backup_pending {
        let backup = backup_path(path);
        match std::fs::copy(path, &backup) {
            Ok(_) => {
                log::warn!("kept the unreadable settings file as {}", backup.display());
                writing.backup_pending = false;
            }
            // Gone since it was read: nothing left to keep.
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                writing.backup_pending = false;
            }
            Err(error) => {
                log::error!("could not back up the unreadable settings file, not saving: {error}");
                return;
            }
        }
    }
    if let Err(error) = save(path, settings) {
        log::error!("could not save the settings file: {error}");
    }
}

#[cfg(test)]
pub(crate) mod test_dir {
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicU32, Ordering};

    /// A fresh folder under the system temp folder, removed when dropped.
    pub(crate) struct TempDir(PathBuf);

    impl TempDir {
        pub(crate) fn new(prefix: &str) -> Self {
            static NEXT: AtomicU32 = AtomicU32::new(0);
            let path = std::env::temp_dir().join(format!(
                "{prefix}-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            let _ = std::fs::remove_dir_all(&path);
            std::fs::create_dir_all(&path).unwrap();
            Self(path)
        }

        pub(crate) fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::test_dir::TempDir;
    use super::*;

    fn read_dir(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    fn read_json(path: &Path) -> Value {
        serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
    }

    const EVERY_FIELD_CHANGED: &str = r#"{
  "mirror": {
    "maxSize": 2560,
    "videoBitRate": 32000000,
    "videoCodec": "h265"
  },
  "navigationBar": false,
  "alwaysOnTop": true,
  "showClicks": false,
  "captureAction": "copy",
  "recordingFormat": "gif",
  "audio": true,
  "clipboardSync": false,
  "language": "en",
  "adbPath": "/opt/adb",
  "saveDirectory": "/Users/qa/Captures",
  "windowBounds": { "x": 10, "y": 20 }
}"#;

    #[test]
    fn defaults_match_the_mirror_options_and_are_written_whole() {
        let settings = Settings::default();
        assert_eq!(settings.mirror_options(), MirrorOptions::default());
        assert!(settings.navigation_bar && !settings.always_on_top && settings.show_clicks);
        assert_eq!(settings.capture_action, CaptureAction::Preview);
        assert_eq!(settings.recording_format, RecordingFormat::Video);
        assert_eq!(settings.language, Language::System);
        let written = settings.to_json();
        assert_eq!(written["adbPath"], Value::Null);
        assert_eq!(
            written["mirror"],
            json!({ "maxSize": 1920, "videoBitRate": 16_000_000, "videoCodec": "h264" })
        );
    }

    #[test]
    fn reads_every_field_of_a_saved_file_and_writes_it_back_unchanged() {
        let raw: Value = serde_json::from_str(EVERY_FIELD_CHANGED).unwrap();
        let settings = Settings::from_json(&raw);
        let mut extra = Map::new();
        extra.insert("windowBounds".to_owned(), json!({ "x": 10, "y": 20 }));
        assert_eq!(
            settings,
            Settings {
                mirror: MirrorSettings {
                    max_size: 2560,
                    video_bit_rate: 32_000_000,
                    video_codec: VideoCodec::H265,
                    extra: Map::new(),
                },
                navigation_bar: false,
                always_on_top: true,
                show_clicks: false,
                capture_action: CaptureAction::Copy,
                recording_format: RecordingFormat::Gif,
                audio: true,
                clipboard_sync: false,
                language: Language::En,
                adb_path: Some("/opt/adb".to_owned()),
                save_directory: Some("/Users/qa/Captures".to_owned()),
                extra,
            }
        );
        assert_eq!(settings.to_json(), raw);
    }

    #[test]
    fn keeps_valid_fields_and_drops_invalid_ones() {
        for not_an_object in [Value::Null, json!(7), json!("navigationBar")] {
            assert_eq!(Settings::from_json(&not_an_object), Settings::default());
        }
        let settings = Settings::from_json(&json!({
            "navigationBar": false,
            "alwaysOnTop": "yes",
            "captureAction": "explode",
            "language": "fr",
            "mirror": { "maxSize": 10, "videoBitRate": 8_000_000, "videoCodec": "h264" },
            "adbPath": 42,
            "saveDirectory": "",
            "extra": true,
        }));
        let mut expected = Settings {
            navigation_bar: false,
            ..Settings::default()
        };
        expected.extra.insert("extra".to_owned(), json!(true));
        assert_eq!(settings, expected);
    }

    #[test]
    fn rejects_out_of_range_or_incomplete_video_settings() {
        let mirror = json!({ "maxSize": 1920, "videoBitRate": 16_000_000, "videoCodec": "h264" });
        let with = |key: &str, value: Value| {
            let mut mirror = mirror.clone();
            mirror[key] = value;
            Settings::from_json(&json!({ "mirror": mirror })).mirror
        };
        let defaults = MirrorSettings::default();
        assert_eq!(with("maxSize", json!(1280)).max_size, 1280);
        assert_eq!(with("maxSize", json!(100)), defaults);
        assert_eq!(with("maxSize", json!(1920.5)), defaults);
        assert_eq!(with("maxSize", json!(-1920)), defaults);
        assert_eq!(with("videoBitRate", json!(500_000_000)), defaults);
        assert_eq!(with("videoCodec", json!("vp9")), defaults);
        assert_eq!(
            Settings::from_json(&json!({ "mirror": { "maxSize": 1280 } })).mirror,
            defaults
        );
    }

    #[test]
    fn video_settings_of_a_newer_version_are_written_back() {
        let mirror = json!({
            "maxSize": 1920, "videoBitRate": 16_000_000, "videoCodec": "h264", "maxFps": 60,
        });
        let settings = Settings::from_json(&json!({ "mirror": mirror }));
        assert_eq!(settings.mirror.extra.get("maxFps"), Some(&json!(60)));
        assert_eq!(settings.to_json()["mirror"], mirror);

        let broken = json!({ "maxSize": 10, "maxFps": 60 });
        let settings = Settings::from_json(&json!({ "mirror": broken }));
        assert_eq!(settings.mirror.max_size, MirrorSettings::default().max_size);
        assert_eq!(settings.mirror.extra.get("maxFps"), Some(&json!(60)));
    }

    #[test]
    fn starts_with_defaults_when_there_is_no_file() {
        let dir = TempDir::new("masaya-settings");
        let hub = SettingsHub::open(dir.path().join("nested").join("settings.json"));
        assert_eq!(hub.get(), Settings::default());
        // Reading never writes.
        assert!(!dir.path().join("nested").exists());
    }

    #[test]
    fn persists_changes_across_instances_creating_the_folder() {
        let dir = TempDir::new("masaya-settings");
        let path = dir.path().join("nested").join("settings.json");
        let hub = SettingsHub::open(path.clone());
        hub.update(|settings| {
            settings.mirror.video_codec = VideoCodec::H265;
            settings.navigation_bar = false;
            settings.adb_path = Some("/opt/adb".to_owned());
        });
        let reloaded = SettingsHub::open(path);
        assert_eq!(reloaded.get(), hub.get());
        assert_eq!(reloaded.get().mirror.video_codec, VideoCodec::H265);
    }

    #[test]
    fn a_corrupt_file_gives_defaults_and_is_backed_up_once_before_the_first_save() {
        let dir = TempDir::new("masaya-settings");
        let path = dir.path().join("settings.json");
        let backup = dir.path().join("settings.json.bak");
        std::fs::write(&backup, "an older backup").unwrap();
        std::fs::write(&path, "{not json").unwrap();
        let hub = SettingsHub::open(path.clone());
        assert_eq!(hub.get(), Settings::default());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "{not json");

        hub.update(|settings| settings.always_on_top = true);
        assert_eq!(std::fs::read_to_string(&backup).unwrap(), "{not json");
        assert_eq!(read_json(&path)["alwaysOnTop"], json!(true));

        // Only once: the next save does not back up the good file over the damaged one.
        hub.update(|settings| settings.always_on_top = false);
        assert_eq!(std::fs::read_to_string(&backup).unwrap(), "{not json");
        assert_eq!(read_dir(dir.path()), ["settings.json", "settings.json.bak"]);
    }

    #[test]
    fn an_unreadable_file_is_backed_up_before_the_first_save() {
        let dir = TempDir::new("masaya-settings");
        let path = dir.path().join("settings.json");
        // Not UTF-8: `read_to_string` fails with something other than NotFound.
        std::fs::write(&path, [0xff, 0xfe, 0x00]).unwrap();
        let hub = SettingsHub::open(path.clone());
        assert_eq!(hub.get(), Settings::default());

        hub.update(|settings| settings.show_clicks = false);
        assert_eq!(
            std::fs::read(backup_path(&path)).unwrap(),
            [0xff, 0xfe, 0x00]
        );
        assert_eq!(read_json(&path)["showClicks"], json!(false));
    }

    #[test]
    fn a_change_keeps_unknown_keys_and_the_other_fields_on_disk() {
        let dir = TempDir::new("masaya-settings");
        let path = dir.path().join("settings.json");
        std::fs::write(
            &path,
            r#"{"alwaysOnTop": true, "windowBounds": {"x": 1}, "language": "es"}"#,
        )
        .unwrap();
        let hub = SettingsHub::open(path.clone());
        hub.update(|settings| settings.capture_action = CaptureAction::Save);

        let written = read_json(&path);
        assert_eq!(written["captureAction"], json!("save"));
        assert_eq!(written["alwaysOnTop"], json!(true));
        assert_eq!(written["language"], json!("es"));
        assert_eq!(written["windowBounds"], json!({ "x": 1 }));
    }

    #[test]
    fn a_good_file_is_replaced_through_a_temp_file_that_does_not_stay() {
        let dir = TempDir::new("masaya-settings");
        let path = dir.path().join("settings.json");
        std::fs::write(&path, r#"{"alwaysOnTop": true}"#).unwrap();
        SettingsHub::open(path.clone()).update(|settings| settings.navigation_bar = false);
        assert_eq!(read_dir(dir.path()), ["settings.json"]);
        assert_eq!(read_json(&path)["navigationBar"], json!(false));
    }

    #[test]
    fn a_new_file_is_0644_and_a_replaced_one_keeps_its_mode() {
        let dir = TempDir::new("masaya-settings");
        let path = dir.path().join("settings.json");
        let mode = |path: &Path| std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
        save(&path, &Settings::default()).unwrap();
        assert_eq!(mode(&path), 0o644);

        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
        save(&path, &Settings::default()).unwrap();
        assert_eq!(mode(&path), 0o600);
    }

    #[test]
    fn cleans_up_its_temp_file_when_the_rename_fails() {
        let dir = TempDir::new("masaya-settings");
        let path = dir.path().join("settings.json");
        // A folder where the file belongs makes the rename fail after the temp file was written.
        std::fs::create_dir_all(&path).unwrap();
        assert!(save(&path, &Settings::default()).is_err());
        assert_eq!(read_dir(dir.path()), ["settings.json"]);
    }

    #[test]
    fn keeps_working_in_memory_when_the_file_cannot_be_written() {
        let dir = TempDir::new("masaya-settings");
        let blocker = dir.path().join("blocker");
        std::fs::write(&blocker, "a file, not a folder").unwrap();
        let hub = SettingsHub::open(blocker.join("settings.json"));
        hub.update(|settings| settings.navigation_bar = false);
        assert!(!hub.get().navigation_bar);
    }

    #[test]
    fn a_change_gives_back_what_it_changed_from_with_bad_values_reset() {
        let hub = SettingsHub::in_memory(Settings::default());
        let (before, after) = hub.change(|settings| settings.mirror.max_size = 1280);
        assert_eq!(before.mirror.max_size, MirrorSettings::default().max_size);
        assert_eq!(after.mirror.max_size, 1280);
        let (before, after) = hub.change(|settings| settings.mirror.max_size = 1280);
        assert_eq!(before, after, "no change: both are the saved settings");
        let (_, after) = hub.change(|settings| {
            settings.mirror.max_size = 10;
            settings.adb_path = Some(String::new());
        });
        assert_eq!(after, Settings::default());
    }

    #[test]
    fn observers_run_before_subscribers_hear_of_each_change() {
        let hub = SettingsHub::in_memory(Settings::default());
        let other_window = hub.clone();
        let mut changes = other_window.subscribe();
        let seen = Arc::new(Mutex::new(Vec::new()));
        {
            let (seen, hub) = (seen.clone(), hub.clone());
            hub.clone().observe(move |settings| {
                assert_ne!(
                    hub.get().language,
                    settings.language,
                    "subscribers hear of it after the observers"
                );
                seen.lock().unwrap().push(settings.language);
            });
        }
        hub.update(|settings| settings.language = Language::En);
        assert!(changes.has_changed().unwrap());
        assert_eq!(changes.borrow_and_update().language, Language::En);
        // A change to the same value is not a change.
        hub.update(|settings| settings.language = Language::En);
        assert!(!changes.has_changed().unwrap());
        hub.update(|settings| settings.language = Language::Es);
        assert_eq!(*seen.lock().unwrap(), [Language::En, Language::Es]);
    }

    #[test]
    fn unit_tests_never_use_the_users_file() {
        assert_eq!(SettingsHub::global().path(), None);
    }

    #[test]
    fn concurrent_updates_from_several_windows_all_land() {
        let dir = TempDir::new("masaya-settings");
        let path = dir.path().join("settings.json");
        let hub = SettingsHub::open(path.clone());
        let threads: Vec<_> = (0..4)
            .map(|index| {
                let hub = hub.clone();
                std::thread::spawn(move || {
                    hub.update(|settings| {
                        settings
                            .extra
                            .insert(format!("window{index}"), json!(index));
                    });
                })
            })
            .collect();
        for thread in threads {
            thread.join().unwrap();
        }
        let written = read_json(&path);
        for index in 0..4 {
            assert_eq!(written[format!("window{index}")], json!(index));
        }
    }

    #[test]
    fn a_bool_setting_flips_only_its_own_field() {
        for setting in [
            BoolSetting::NavigationBar,
            BoolSetting::AlwaysOnTop,
            BoolSetting::ShowClicks,
            BoolSetting::Audio,
            BoolSetting::ClipboardSync,
        ] {
            let mut settings = Settings::default();
            let was = setting.is_on(&settings);
            setting.flip(&mut settings);
            assert_eq!(setting.is_on(&settings), !was, "{setting:?}");
            setting.set(&mut settings, was);
            assert_eq!(settings, Settings::default(), "{setting:?}");
        }
    }
}
