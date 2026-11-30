//! The device list's states and the mirror screen, headless, with a scripted device source in
//! place of adb and a recorder in place of the mirror windows.

mod common;

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use masaya_core::adb::pairing::PairingCode;
use masaya_core::adb::{AndroidDevice, DeviceSettingKey, DeviceSettings, DeviceStatus};
use masaya_nsh::i18n::{Key, t};
use masaya_nsh::mirror::actions::PhoneAction;
use masaya_nsh::settings::SettingsHub;
use masaya_nsh::source::{
    CheckFuture, DeviceSettingsFuture, DeviceSource, DevicesFuture, DevicesResult, InstallFuture,
    LoadError, MessageFuture, MessageResult, MirrorFuture,
};
use masaya_nsh::windows::{MirrorRequest, OpenMirrors, PhoneRef, WindowEvent, WindowHost};
use nsh_core::Command;
use nsh_core::desktop::{DesktopCommand, WindowLevel};
use nsh_core::prelude::*;
use nsh_engine::{EngineConfig, Root};
use nsh_testing::Headless;
use tokio::sync::Notify;

type Respond = dyn Fn(usize, bool) -> DevicesResult + Send + Sync;

/// Answers each load from `respond(call index, start_server)`. The first load can be held until
/// the test releases it.
struct Script {
    respond: Box<Respond>,
    calls: Mutex<Vec<bool>>,
    /// The serials a mirror was started for. Every start fails: there is no phone in a test.
    mirrors: Mutex<Vec<String>>,
    hold_first: Option<Arc<Notify>>,
    /// How a pairing ends; `None`: it never does (until cancelled).
    pairing: Option<MessageResult>,
    /// The names of the pairing codes shown, and the phones disconnected.
    paired: Mutex<Vec<String>>,
    disconnected: Mutex<Vec<String>>,
}

impl Script {
    fn new(respond: impl Fn(usize, bool) -> DevicesResult + Send + Sync + 'static) -> Self {
        Self {
            respond: Box::new(respond),
            calls: Mutex::new(Vec::new()),
            hold_first: None,
            mirrors: Mutex::new(Vec::new()),
            pairing: None,
            paired: Mutex::new(Vec::new()),
            disconnected: Mutex::new(Vec::new()),
        }
    }

    fn calls(&self) -> Vec<bool> {
        self.calls.lock().expect("calls").clone()
    }
}

impl DeviceSource for Script {
    fn start_mirror(self: Arc<Self>, serial: String) -> MirrorFuture {
        Box::pin(async move {
            self.mirrors.lock().expect("mirrors").push(serial);
            Err("Sin teléfono de prueba".to_owned())
        })
    }

    fn install_apk(self: Arc<Self>, _serial: String, _path: PathBuf) -> InstallFuture {
        Box::pin(async { Err("Sin teléfono de prueba".to_owned()) })
    }

    fn list(self: Arc<Self>, start_server: bool) -> DevicesFuture {
        Box::pin(async move {
            let index = {
                let mut calls = self.calls.lock().expect("calls");
                calls.push(start_server);
                calls.len() - 1
            };
            if index == 0
                && let Some(gate) = &self.hold_first
            {
                gate.notified().await;
            }
            (self.respond)(index, start_server)
        })
    }

    fn pair_by_qr(self: Arc<Self>, code: PairingCode) -> MessageFuture {
        Box::pin(async move {
            self.paired.lock().expect("paired").push(code.name);
            match self.pairing.clone() {
                Some(result) => result,
                None => std::future::pending().await,
            }
        })
    }

    fn disconnect(self: Arc<Self>, id: String) -> MessageFuture {
        Box::pin(async move {
            self.disconnected.lock().expect("disconnected").push(id);
            Err("Sin red de prueba".to_owned())
        })
    }

    fn diagnostics(self: Arc<Self>) -> MessageFuture {
        Box::pin(async { Ok("Masaya diagnostic report".to_owned()) })
    }

    fn device_settings(self: Arc<Self>, _serial: String) -> DeviceSettingsFuture {
        Box::pin(async {
            Ok(DeviceSettings {
                show_touches: false,
                stay_awake: true,
            })
        })
    }

    fn set_device_setting(
        self: Arc<Self>,
        _serial: String,
        _key: DeviceSettingKey,
        _enabled: bool,
    ) -> CheckFuture {
        Box::pin(async { Ok(()) })
    }

    fn use_adb(self: Arc<Self>, _path: std::path::PathBuf) -> CheckFuture {
        Box::pin(async { Err("No es adb".to_owned()) })
    }
}

/// Records the mirror windows the list asks for, in place of real windows.
#[derive(Default)]
struct Windows {
    opened: Mutex<Vec<MirrorRequest>>,
    focused: Mutex<Vec<String>>,
    closed: Mutex<Vec<(String, u64)>>,
}

impl Windows {
    /// Waits for the screen to have asked `count` times for its window to close.
    fn wait_for_closes(&self, app: &mut Headless, count: usize) -> Vec<(String, u64)> {
        common::wait_until(app, |_| self.closed.lock().expect("closed").len() >= count);
        self.closed.lock().expect("closed").clone()
    }
}

impl WindowHost for Windows {
    fn open(&self, _mirrors: OpenMirrors, request: MirrorRequest) {
        self.opened.lock().expect("opened").push(request);
    }

    fn focus(&self, serial: &str) {
        self.focused
            .lock()
            .expect("focused")
            .push(serial.to_owned());
    }

    fn close(&self, serial: &str, generation: u64) {
        self.closed
            .lock()
            .expect("closed")
            .push((serial.to_owned(), generation));
    }
}

/// What a test hands the root the engine builds on its own thread.
struct Next {
    script: Arc<Script>,
    mirrors: OpenMirrors,
}

/// The test's source and windows, handed to the root the engine builds on its own thread.
static NEXT: Mutex<Option<Next>> = Mutex::new(None);

/// Tests run in parallel and share `NEXT`, so each one waits until its root took it.
static START: Mutex<()> = Mutex::new(());

/// The list refreshes this often in a test, so a test never waits for the app's 2 s.
const REFRESH_EVERY: Duration = Duration::from_millis(100);

#[component]
fn TestApp() -> impl IntoElement {
    let next = NEXT.lock().expect("next").take();
    let next = next.expect("the test sets a source");
    masaya_nsh::shell(next.script, next.mirrors, REFRESH_EVERY)
}

/// The window of phone `A1`, the Pixel 8, made under `generation`.
fn pixel_8(generation: u64) -> MirrorRequest {
    MirrorRequest {
        phone: PhoneRef {
            serial: "A1".into(),
            label: "Pixel 8".into(),
        },
        generation,
    }
}

/// A mirror window's screen for phone `A1`, its window opened under generation 1, hearing its
/// window's events as a real window's screen does.
#[component]
fn TestMirror() -> impl IntoElement {
    let next = NEXT.lock().expect("next").take();
    let next = next.expect("the test sets a source");
    let mirrors = next.mirrors;
    mirrors.open_or_focus("A1", "Pixel 8");
    masaya_nsh::screens::mirror::mirror_screen(next.script, pixel_8(1), mirrors)
}

struct Started {
    app: Headless,
    script: Arc<Script>,
    mirrors: OpenMirrors,
    windows: Arc<Windows>,
}

/// `first` is a key, not its text: reading a text before `isolate` would read the user's settings.
fn start_root(script: Script, root: Root, first: Key) -> Started {
    common::isolate();
    let script = Arc::new(script);
    let windows = Arc::new(Windows::default());
    let mirrors = OpenMirrors::new(Some(windows.clone()));
    let _one_at_a_time = START
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    *NEXT.lock().expect("next") = Some(Next {
        script: script.clone(),
        mirrors: mirrors.clone(),
    });
    let mut app = Headless::start(EngineConfig::new(root)).expect("the app starts");
    // Once the first state shows, the root took what the test handed it.
    app.wait_for(t(first))
        .expect("the root shows its first state");
    assert!(NEXT.lock().expect("next").is_none());
    Started {
        app,
        script,
        mirrors,
        windows,
    }
}

fn start(script: Script) -> (Headless, Arc<Script>) {
    let started = start_root(script, Root::of::<TestApp>(), Key::Loading);
    (started.app, started.script)
}

fn phone(id: &str, status: DeviceStatus, name: &str) -> AndroidDevice {
    AndroidDevice {
        id: id.to_owned(),
        status,
        model: None,
        product: None,
        display_name: Some(name.to_owned()),
    }
}

fn pixel() -> AndroidDevice {
    phone("A1", DeviceStatus::Device, "Pixel 8")
}

/// No phone until a load that starts adb after the first one (a retry, not a refresh); `found`
/// from then on. A refresh landing before the retry cannot make a test pass.
fn found_after_a_retry(
    found: AndroidDevice,
) -> impl Fn(usize, bool) -> DevicesResult + Send + Sync + 'static {
    let retried = AtomicBool::new(false);
    move |index, start_server| {
        if index > 0 && start_server {
            retried.store(true, Ordering::SeqCst);
        }
        if retried.load(Ordering::SeqCst) {
            Ok(vec![found.clone()])
        } else {
            Ok(Vec::new())
        }
    }
}

#[test]
fn shows_loading_then_the_empty_state_and_refreshes_on_demand() {
    let gate = Arc::new(Notify::new());
    let mut held = Script::new(found_after_a_retry(pixel()));
    held.hold_first = Some(gate.clone());
    let mut started = start_root(held, Root::of::<TestApp>(), Key::Loading);
    let app = &mut started.app;

    gate.notify_one();
    app.wait_for(t(Key::EmptyTitle)).unwrap();
    assert!(app.screen().shows(t(Key::EmptyHint)));
    app.press(t(Key::Refresh)).unwrap();
    app.wait_for("Pixel 8").unwrap();
    let starts = |script: &Script| script.calls().iter().filter(|start| **start).count();
    assert!(started.script.calls()[0], "the first load starts adb");
    assert_eq!(starts(&started.script), 2, "the refresh starts adb");

    started.mirrors.request_refresh();
    let script = started.script.clone();
    assert!(
        common::wait_until(app, move |_| starts(&script) == 3),
        "the menu's refresh starts adb"
    );
}

#[test]
fn a_missing_adb_says_how_to_install_it_and_retry_recovers() {
    let (mut app, _) = start(Script::new(|index, _| {
        if index == 0 {
            Err(LoadError {
                missing_adb: true,
                detail: "ADB no encontrado.".to_owned(),
            })
        } else {
            Ok(vec![pixel()])
        }
    }));
    app.wait_for(t(Key::AdbNotFound)).unwrap();
    for offer in [Key::AdbMissingTitle, Key::AdbDownload, Key::AdbChoose] {
        assert!(app.screen().shows(t(offer)), "{offer:?}");
    }
    app.press(t(Key::Retry)).unwrap();
    app.wait_for("Pixel 8").unwrap();
}

#[test]
fn other_errors_show_a_title_and_the_detail() {
    let (mut app, _) = start(Script::new(|_, _| Err(LoadError::other("adb no responde"))));
    app.wait_for(t(Key::ListFailed)).unwrap();
    assert!(app.screen().shows("adb no responde"));
    assert!(app.screen().shows(t(Key::Retry)));
}

#[test]
fn an_unauthorized_phone_says_what_to_do_and_an_online_one_opens_its_window_once() {
    let mut started = start_root(
        Script::new(|_, _| {
            Ok(vec![
                phone("U1", DeviceStatus::Unauthorized, "Moto G"),
                pixel(),
            ])
        }),
        Root::of::<TestApp>(),
        Key::Loading,
    );
    let app = &mut started.app;
    app.wait_for(t(Key::HintUnauthorized)).unwrap();
    assert!(app.screen().shows(t(Key::StatusUnauthorized)));
    assert!(app.screen().shows(t(Key::StatusDevice)));
    // A phone that is not authorized does not open (pressing a disabled button may be refused).
    let _ = app.press("Moto G");
    assert!(started.windows.opened.lock().unwrap().is_empty());

    app.press("Pixel 8").unwrap();
    // The phone's row says its window is open, in place of its status; the list stays, it
    // never goes to loading.
    app.wait_for(t(Key::Mirroring)).unwrap();
    assert_eq!(
        app.screen()
            .texts()
            .iter()
            .filter(|text| text.trim() == t(Key::StatusDevice))
            .count(),
        0,
        "the open phone's status gave way to the badge (the other row is unauthorized)"
    );
    assert!(app.screen().shows("Moto G"));
    assert!(!app.screen().shows(t(Key::Loading)));
    assert_eq!(*started.windows.opened.lock().unwrap(), [pixel_8(1)]);

    app.press("Pixel 8").unwrap();
    let windows = started.windows.clone();
    assert!(common::wait_until(app, move |_| {
        !windows.focused.lock().unwrap().is_empty()
    }));
    assert_eq!(
        started.windows.opened.lock().unwrap().len(),
        1,
        "a second press focuses the window"
    );
    assert_eq!(*started.windows.focused.lock().unwrap(), ["A1"]);
}

#[test]
fn an_open_phone_that_went_offline_still_shows_its_window_until_it_closes() {
    let offline = Arc::new(AtomicBool::new(false));
    let went = offline.clone();
    let mut started = start_root(
        Script::new(move |_, _| {
            let status = if went.load(Ordering::SeqCst) {
                DeviceStatus::Offline
            } else {
                DeviceStatus::Device
            };
            Ok(vec![phone("A1", status, "Pixel 8")])
        }),
        Root::of::<TestApp>(),
        Key::Loading,
    );
    let app = &mut started.app;
    app.wait_for("Pixel 8").unwrap();
    app.press("Pixel 8").unwrap();
    app.wait_for(t(Key::Mirroring)).unwrap();

    // A refresh finds it offline: its row says what to do, and still shows its window.
    offline.store(true, Ordering::SeqCst);
    app.wait_for(t(Key::HintReconnect)).unwrap();
    assert!(!app.screen().shows(t(Key::Loading)));
    assert!(
        started.script.calls()[1..].iter().all(|start| !start),
        "refreshes skip start-server"
    );
    app.press("Pixel 8").unwrap();
    let windows = started.windows.clone();
    assert!(common::wait_until(app, move |_| {
        *windows.focused.lock().unwrap() == ["A1"]
    }));

    // The window closes on another thread, as a real one closes on the main thread.
    let mirrors = started.mirrors.clone();
    std::thread::spawn(move || assert!(mirrors.closed("A1", 1)))
        .join()
        .unwrap();
    app.wait_for_gone(t(Key::Mirroring), Duration::from_secs(5))
        .unwrap();
    assert!(app.screen().shows("Pixel 8"));
}

#[test]
fn a_mirror_that_cannot_start_says_why_retries_and_closes() {
    let mut started = start_root(
        Script::new(|_, _| Ok(vec![pixel()])),
        Root::of::<TestMirror>(),
        Key::MirrorStarting,
    );
    let app = &mut started.app;
    app.wait_for(t(Key::MirrorFailed)).unwrap();
    assert!(app.screen().shows("Sin teléfono de prueba"));

    assert!(
        started
            .mirrors
            .send("A1", 1, WindowEvent::Phone(PhoneAction::Rotate))
    );
    app.wait_for(t(Key::MirrorNotSent)).unwrap();
    app.wait_for_gone(t(Key::MirrorNotSent), Duration::from_secs(5))
        .unwrap();

    app.press(t(Key::Retry)).unwrap();
    let script = started.script.clone();
    assert!(common::wait_until(app, move |_| {
        script.mirrors.lock().expect("mirrors").len() >= 2
    }));
    app.wait_for(t(Key::MirrorFailed)).unwrap();
    assert_eq!(
        *started.script.mirrors.lock().expect("mirrors"),
        ["A1", "A1"]
    );

    app.press(t(Key::Close)).unwrap();
    assert_eq!(
        started.windows.wait_for_closes(app, 1),
        [("A1".to_owned(), 1)]
    );
    // No video: Escape has nothing to send to the phone, so it closes the window too.
    app.press_key("escape").unwrap();
    assert_eq!(started.windows.wait_for_closes(app, 2).len(), 2);
}

#[test]
fn full_screen_shows_only_the_phone() {
    let mut started = start_root(
        Script::new(|_, _| Ok(vec![pixel()])),
        Root::of::<TestMirror>(),
        Key::MirrorStarting,
    );
    let app = &mut started.app;
    let toolbar = format!("label:{}", t(Key::ToolbarLabel));
    let navigation = format!("label:{}", t(Key::NavigationLabel));
    assert!(app.screen().matches(&toolbar).unwrap());
    assert!(app.screen().matches(&navigation).unwrap());

    assert!(started.mirrors.send("A1", 1, WindowEvent::FullScreen(true)));
    app.wait_for_gone(&toolbar, Duration::from_secs(5)).unwrap();
    assert!(!app.screen().matches(&navigation).unwrap());

    assert!(
        started
            .mirrors
            .send("A1", 1, WindowEvent::FullScreen(false))
    );
    app.wait_for(&toolbar).unwrap();
    assert!(app.screen().matches(&navigation).unwrap());
}

fn sent_level(app: &Headless, level: WindowLevel) -> bool {
    app.screen()
        .sent(&Command::Desktop(Box::new(DesktopCommand::SetLevel(level))))
}

#[test]
fn the_window_floats_while_always_on_top_is_on() {
    let mut started = start_root(
        Script::new(|_, _| Ok(vec![pixel()])),
        Root::of::<TestMirror>(),
        Key::MirrorStarting,
    );
    let app = &mut started.app;
    assert!(common::wait_until(app, |app| sent_level(
        app,
        WindowLevel::Normal
    )));
    assert!(!sent_level(app, WindowLevel::Floating));

    // The menu (or another window) turns it on: this window follows. The guard turns it off
    // again even if an assertion fails, so other tests see the default.
    struct Restore;
    impl Drop for Restore {
        fn drop(&mut self) {
            SettingsHub::global().update(|settings| settings.always_on_top = false);
        }
    }
    let _restore = Restore;
    SettingsHub::global().update(|settings| settings.always_on_top = true);
    assert!(common::wait_until(app, |app| sent_level(
        app,
        WindowLevel::Floating
    )));
}

#[test]
fn pairing_over_wifi_shows_the_qr_then_adbs_verdict_and_refreshes_the_list() {
    let mut script = Script::new(found_after_a_retry(phone(
        "10.0.0.3:37123",
        DeviceStatus::Device,
        "Pixel 8",
    )));
    script.pairing = Some(Ok("Conectado a 10.0.0.3:37123.".to_owned()));
    let (mut app, source) = start(script);
    app.wait_for(t(Key::EmptyTitle)).unwrap();
    app.press(t(Key::ConnectWifi)).unwrap();
    app.wait_for(t(Key::WifiIntro)).unwrap();
    app.press(t(Key::WifiShowQr)).unwrap();
    app.wait_for("Conectado a 10.0.0.3:37123.").unwrap();
    app.wait_for("Pixel 8").unwrap();
    assert!(app.screen().shows("Wi-Fi"));
    let paired = source.paired.lock().expect("paired").clone();
    assert_eq!(paired.len(), 1);
    assert!(paired[0].starts_with("masaya-"));
    app.press(t(Key::Close)).unwrap();
    assert!(common::wait_until(&mut app, |app| !app
        .screen()
        .shows(t(Key::WifiIntro))));
}

#[test]
fn the_menus_pairing_shows_the_steps_and_can_be_cancelled_and_escaped() {
    let mut started = start_root(
        Script::new(|_, _| Ok(vec![pixel()])),
        Root::of::<TestApp>(),
        Key::Loading,
    );
    let app = &mut started.app;
    app.wait_for("Pixel 8").unwrap();
    started.mirrors.request_wifi();
    app.wait_for(t(Key::WifiIntro)).unwrap();
    app.press(t(Key::WifiShowQr)).unwrap();
    app.wait_for(t(Key::WifiWaiting)).unwrap();
    assert!(app.screen().shows(t(Key::WifiStep1)));
    assert!(app.screen().shows(t(Key::WifiStep2)));
    app.press(t(Key::Cancel)).unwrap();
    app.wait_for(t(Key::WifiCancelled)).unwrap();
    assert!(app.screen().shows(t(Key::WifiShowQr)));
    app.press_key("escape").unwrap();
    assert!(common::wait_until(app, |app| !app
        .screen()
        .shows(t(Key::WifiIntro))));
}

#[test]
fn a_failed_pairing_says_why_and_offers_the_qr_again() {
    let mut script = Script::new(|_, _| Ok(Vec::new()));
    script.pairing = Some(Err("No se encontró el teléfono.".to_owned()));
    let (mut app, _) = start(script);
    app.wait_for(t(Key::EmptyTitle)).unwrap();
    app.press(t(Key::ConnectWifi)).unwrap();
    app.press(t(Key::WifiShowQr)).unwrap();
    app.wait_for("No se encontró el teléfono.").unwrap();
    assert!(app.screen().shows(t(Key::WifiShowQr)));
}

#[test]
fn only_wifi_phones_offer_to_disconnect_and_a_failure_says_why() {
    let (mut app, source) = start(Script::new(|_, _| {
        Ok(vec![
            phone("10.0.0.3:37123", DeviceStatus::Device, "Pixel 8"),
            phone("emulator-5554", DeviceStatus::Device, "Emu"),
        ])
    }));
    app.wait_for("Pixel 8").unwrap();
    assert!(app.screen().shows("Wi-Fi"));
    assert!(app.screen().shows(t(Key::ConnectionEmulator)));
    assert_eq!(
        app.screen()
            .texts()
            .iter()
            .filter(|text| **text == t(Key::Disconnect))
            .count(),
        1
    );
    app.press(t(Key::Disconnect)).unwrap();
    app.wait_for("Sin red de prueba").unwrap();
    assert_eq!(
        *source.disconnected.lock().expect("disconnected"),
        ["10.0.0.3:37123"]
    );
}

#[test]
fn the_toolbar_and_the_menu_open_the_settings_panel_with_every_section() {
    let mut started = start_root(
        Script::new(|_, _| Ok(vec![pixel()])),
        Root::of::<TestMirror>(),
        Key::MirrorStarting,
    );
    let app = &mut started.app;
    assert!(!app.screen().shows(t(Key::SectionQuality)));
    app.press(&format!("label:{}", t(Key::SettingsTitle)))
        .unwrap();
    app.wait_for(t(Key::Window)).unwrap();
    for section in [Key::SectionQuality, Key::Device, Key::SectionSupport] {
        assert!(app.screen().shows(t(section)), "{section:?}");
    }
    for row in [
        Key::SettingNavigationBar,
        Key::SettingCaptureAction,
        Key::SettingCodec,
        Key::SettingStayAwake,
        Key::DiagnosticsCopy,
        Key::ResetDefaults,
    ] {
        assert!(app.screen().shows(t(row)), "{row:?}");
    }
    // The failed mirror behind the panel has a Close button of its own.
    let close = format!("label:{} >> {}", t(Key::SettingsTitle), t(Key::Close));
    app.press(&close).unwrap();
    app.wait_for_gone(t(Key::SectionQuality), Duration::from_secs(5))
        .unwrap();

    assert!(started.mirrors.send("A1", 1, WindowEvent::Settings));
    app.wait_for(t(Key::SectionQuality)).unwrap();
}
