//! Which phones have a mirror window open, shared by every window of the process.
//!
//! Each window runs its own NSH engine on its own thread, so this state lives at process level
//! (`Arc<Mutex>` and a `watch` channel), as [`crate::mirror::sink::registry`] does. The list asks
//! [`OpenMirrors::open_or_focus`] when a phone is clicked; a [`WindowHost`] (the macOS one in
//! `macos/windows.rs`, a fake one in tests) makes or focuses the window, and tells
//! [`OpenMirrors::closed`] when it goes.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};

use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio::sync::watch;

use crate::lock::LockExt;
use crate::mirror::actions::PhoneAction;

/// The phone a mirror window shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PhoneRef {
    pub serial: String,
    /// The phone's name, which titles its window.
    pub label: String,
}

/// A mirror window to make.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MirrorRequest {
    pub phone: PhoneRef,
    /// Tells this window's close from the close of an earlier window of the same phone.
    pub generation: u64,
}

/// Makes and focuses mirror windows. Called on whatever thread clicked (the list's engine
/// thread): an implementation hops to the main thread itself.
pub trait WindowHost: Send + Sync {
    /// Makes the window of `request`. When it closes, or cannot be made, the host calls
    /// [`OpenMirrors::closed`] on `mirrors` with the request's serial and generation.
    fn open(&self, mirrors: OpenMirrors, request: MirrorRequest);
    /// Brings the window of `serial` to the front.
    fn focus(&self, serial: &str);
    /// Closes the window of `serial` made under `generation`, as its close button does (a newer
    /// window of the same phone stays).
    fn close(&self, serial: &str, generation: u64);
}

/// What [`OpenMirrors::open_or_focus`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Opened {
    /// A new window was asked for, under this generation.
    New { generation: u64 },
    /// The phone already had one: it was brought to the front.
    Focused,
}

/// What a mirror window's host tells its screen, which runs on the window's own engine thread.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WindowEvent {
    /// The window entered (`true`) or left full screen.
    FullScreen(bool),
    /// The menu asked for this on the window's phone (the window is key).
    Phone(PhoneAction),
    /// The menu asked for a screenshot (the window is key).
    Capture,
    /// The menu asked to start or stop recording (the window is key).
    Record,
    /// The menu asked for the settings panel (the window is key).
    Settings,
}

#[derive(Default)]
struct State {
    /// The generation of each open phone's window.
    open: BTreeMap<String, u64>,
    next_generation: u64,
    /// Where each open window's screen hears its [`WindowEvent`]s, with the window's generation.
    listeners: BTreeMap<String, (u64, UnboundedSender<WindowEvent>)>,
    /// The open windows whose video runs now (the menu enables the phone's items for them).
    running: BTreeSet<String>,
}

/// The phones with a mirror window open (see the module docs). Cheap to clone: clones share it.
#[derive(Clone)]
pub struct OpenMirrors {
    state: Arc<Mutex<State>>,
    serials: Arc<watch::Sender<BTreeSet<String>>>,
    /// Bumped by each refresh the menu asks for: the list loads again.
    refreshes: Arc<watch::Sender<u64>>,
    /// Bumped by each Device > Connect over Wi-Fi: the list shows its Wi-Fi panel.
    wifi: Arc<watch::Sender<u64>>,
    host: Option<Arc<dyn WindowHost>>,
}

impl OpenMirrors {
    /// No window open. `host` makes the windows; without one, only the bookkeeping runs.
    pub fn new(host: Option<Arc<dyn WindowHost>>) -> Self {
        Self {
            state: Arc::default(),
            serials: Arc::new(watch::Sender::new(BTreeSet::new())),
            refreshes: Arc::new(watch::Sender::new(0)),
            wifi: Arc::new(watch::Sender::new(0)),
            host,
        }
    }

    /// The process's windows: on macOS they are real `NSWindow`s.
    pub fn global() -> &'static OpenMirrors {
        static GLOBAL: OnceLock<OpenMirrors> = OnceLock::new();
        GLOBAL.get_or_init(|| {
            #[cfg(target_os = "macos")]
            let host: Option<Arc<dyn WindowHost>> =
                Some(Arc::new(crate::macos::windows::MacWindows));
            #[cfg(not(target_os = "macos"))]
            let host: Option<Arc<dyn WindowHost>> = None;
            OpenMirrors::new(host)
        })
    }

    /// Opens the mirror of `serial`, or brings its window to the front when it has one: a double
    /// click never opens two.
    pub fn open_or_focus(&self, serial: &str, label: &str) -> Opened {
        let opened = {
            let mut state = self.state();
            // A click while the phone's window is closing (its close not reported yet) focuses
            // nothing: the window is going. The close arrives right after, and the next click
            // opens a new one.
            if state.open.contains_key(serial) {
                Opened::Focused
            } else {
                state.next_generation += 1;
                let generation = state.next_generation;
                state.open.insert(serial.to_owned(), generation);
                self.publish(&state);
                Opened::New { generation }
            }
        };
        // Outside the lock: a host may call back (a window that cannot be made closes at once).
        if let Some(host) = &self.host {
            match opened {
                Opened::New { generation } => host.open(
                    self.clone(),
                    MirrorRequest {
                        phone: PhoneRef {
                            serial: serial.to_owned(),
                            label: label.to_owned(),
                        },
                        generation,
                    },
                ),
                Opened::Focused => host.focus(serial),
            }
        }
        opened
    }

    /// The window of `serial` made under `generation` closed. A close of an older window (one
    /// whose phone was opened again since) changes nothing. Whether it was the open one.
    pub fn closed(&self, serial: &str, generation: u64) -> bool {
        let mut state = self.state();
        if state.open.get(serial) != Some(&generation) {
            return false;
        }
        state.open.remove(serial);
        state.listeners.remove(serial);
        state.running.remove(serial);
        self.publish(&state);
        true
    }

    /// The screen of the window of `serial` made under `generation` hears its events on the
    /// receiver returned, until the window closes. A newer listen replaces it. A window that is
    /// not the open one of its phone (it closed, or a newer one opened) hears nothing.
    pub(crate) fn listen(&self, serial: &str, generation: u64) -> UnboundedReceiver<WindowEvent> {
        let (sender, receiver) = unbounded_channel();
        let mut state = self.state();
        if state.open.get(serial) == Some(&generation) {
            state
                .listeners
                .insert(serial.to_owned(), (generation, sender));
        }
        receiver
    }

    /// The video of the window of `serial` made under `generation` runs (`true`) or not.
    pub(crate) fn set_running(&self, serial: &str, generation: u64, running: bool) {
        let mut state = self.state();
        if state.open.get(serial) != Some(&generation) {
            return;
        }
        if running {
            state.running.insert(serial.to_owned());
        } else {
            state.running.remove(serial);
        }
    }

    /// Whether the video of the window of `serial` made under `generation` runs.
    pub(crate) fn is_running(&self, serial: &str, generation: u64) -> bool {
        let state = self.state();
        state.open.get(serial) == Some(&generation) && state.running.contains(serial)
    }

    /// Tells the screen of the window of `serial` made under `generation` about `event`. Whether
    /// a screen heard it.
    pub fn send(&self, serial: &str, generation: u64, event: WindowEvent) -> bool {
        let state = self.state();
        match state.listeners.get(serial) {
            Some((listening, sender)) if *listening == generation => sender.send(event).is_ok(),
            _ => false,
        }
    }

    /// Asks the host to close the window of `serial` made under `generation` (the screen's
    /// Close button, or Escape without video). Its close then reports [`Self::closed`].
    pub(crate) fn close_window(&self, serial: &str, generation: u64) {
        if self.state().open.get(serial) != Some(&generation) {
            return;
        }
        if let Some(host) = &self.host {
            host.close(serial, generation);
        }
    }

    #[cfg(test)]
    pub(crate) fn is_open(&self, serial: &str) -> bool {
        self.state().open.contains_key(serial)
    }

    /// The open phones now.
    pub fn serials(&self) -> BTreeSet<String> {
        self.serials.borrow().clone()
    }

    /// The open phones, each time they change.
    pub(crate) fn subscribe(&self) -> watch::Receiver<BTreeSet<String>> {
        self.serials.subscribe()
    }

    /// Device > Refresh List: the list loads the phones again, whichever window is key.
    pub fn request_refresh(&self) {
        self.refreshes
            .send_modify(|count| *count = count.wrapping_add(1));
    }

    /// Each refresh asked for from now on.
    pub(crate) fn refresh_requests(&self) -> watch::Receiver<u64> {
        self.refreshes.subscribe()
    }

    /// Device > Connect over Wi-Fi, from whichever window is key.
    pub fn request_wifi(&self) {
        self.wifi
            .send_modify(|count| *count = count.wrapping_add(1));
    }

    /// Each Wi-Fi panel asked for from now on.
    pub(crate) fn wifi_requests(&self) -> watch::Receiver<u64> {
        self.wifi.subscribe()
    }

    fn publish(&self, state: &State) {
        let serials: BTreeSet<String> = state.open.keys().cloned().collect();
        self.serials.send_if_modified(|current| {
            let changed = *current != serials;
            *current = serials;
            changed
        });
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock_ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct Recorder {
        opened: Mutex<Vec<MirrorRequest>>,
        focused: Mutex<Vec<String>>,
        closed: Mutex<Vec<(String, u64)>>,
    }

    impl WindowHost for Recorder {
        fn open(&self, _mirrors: OpenMirrors, request: MirrorRequest) {
            self.opened.lock().unwrap().push(request);
        }

        fn focus(&self, serial: &str) {
            self.focused.lock().unwrap().push(serial.to_owned());
        }

        fn close(&self, serial: &str, generation: u64) {
            self.closed
                .lock()
                .unwrap()
                .push((serial.to_owned(), generation));
        }
    }

    fn with_recorder() -> (OpenMirrors, Arc<Recorder>) {
        let recorder = Arc::new(Recorder::default());
        (OpenMirrors::new(Some(recorder.clone())), recorder)
    }

    #[test]
    fn a_second_open_of_the_same_phone_focuses_its_window() {
        let (mirrors, host) = with_recorder();
        assert_eq!(
            mirrors.open_or_focus("A1", "Pixel 8"),
            Opened::New { generation: 1 }
        );
        assert_eq!(mirrors.open_or_focus("A1", "Pixel 8"), Opened::Focused);
        assert_eq!(
            *host.opened.lock().unwrap(),
            [MirrorRequest {
                phone: PhoneRef {
                    serial: "A1".into(),
                    label: "Pixel 8".into(),
                },
                generation: 1
            }]
        );
        assert_eq!(*host.focused.lock().unwrap(), ["A1"]);

        mirrors.open_or_focus("B2", "Galaxy S23");
        assert!(mirrors.is_open("A1") && mirrors.is_open("B2"));
        assert_eq!(host.opened.lock().unwrap().len(), 2);
        assert_eq!(
            mirrors.serials().into_iter().collect::<Vec<_>>(),
            ["A1", "B2"]
        );
    }

    #[test]
    fn a_closed_window_opens_again_under_a_new_generation() {
        let (mirrors, host) = with_recorder();
        mirrors.open_or_focus("A1", "Pixel 8");
        assert!(mirrors.closed("A1", 1));
        assert!(!mirrors.is_open("A1"));
        assert_eq!(
            mirrors.open_or_focus("A1", "Pixel 8"),
            Opened::New { generation: 2 }
        );
        assert_eq!(host.opened.lock().unwrap().len(), 2);
    }

    #[test]
    fn a_stale_close_leaves_the_newer_window_open() {
        let (mirrors, _) = with_recorder();
        mirrors.open_or_focus("A1", "Pixel 8");
        mirrors.closed("A1", 1);
        mirrors.open_or_focus("A1", "Pixel 8");
        // The first window's close arrives late, or twice.
        assert!(!mirrors.closed("A1", 1));
        assert!(mirrors.is_open("A1"));
        // A phone that was never opened.
        assert!(!mirrors.closed("Z9", 1));
    }

    #[test]
    fn subscribers_see_each_change_once() {
        let (mirrors, _) = with_recorder();
        let mut serials = mirrors.subscribe();
        assert!(!serials.has_changed().unwrap());

        mirrors.open_or_focus("A1", "Pixel 8");
        assert!(serials.has_changed().unwrap());
        assert!(serials.borrow_and_update().contains("A1"));

        // Focusing changes nothing; neither does a stale close.
        mirrors.open_or_focus("A1", "Pixel 8");
        mirrors.closed("A1", 7);
        assert!(!serials.has_changed().unwrap());

        mirrors.closed("A1", 1);
        assert!(serials.has_changed().unwrap());
        assert!(serials.borrow_and_update().is_empty());
    }

    #[test]
    fn without_a_host_only_the_bookkeeping_runs() {
        let mirrors = OpenMirrors::new(None);
        assert_eq!(
            mirrors.open_or_focus("A1", "Pixel 8"),
            Opened::New { generation: 1 }
        );
        assert!(mirrors.is_open("A1"));
    }

    #[test]
    fn window_events_reach_only_the_screen_of_that_window() {
        let (mirrors, _) = with_recorder();
        mirrors.open_or_focus("A1", "Pixel 8");
        let mut events = mirrors.listen("A1", 1);
        assert!(mirrors.send("A1", 1, WindowEvent::FullScreen(true)));
        assert_eq!(events.try_recv().unwrap(), WindowEvent::FullScreen(true));
        // An older window's event, or another phone's, goes nowhere.
        assert!(!mirrors.send("A1", 0, WindowEvent::FullScreen(false)));
        assert!(!mirrors.send("B2", 1, WindowEvent::FullScreen(false)));
        // Once the window closed, its screen hears nothing more.
        mirrors.closed("A1", 1);
        assert!(!mirrors.send("A1", 1, WindowEvent::FullScreen(false)));
        assert!(events.try_recv().is_err());

        mirrors.open_or_focus("A1", "Pixel 8");
        let mut stale = mirrors.listen("A1", 1);
        assert!(!mirrors.send("A1", 1, WindowEvent::FullScreen(true)));
        assert!(stale.try_recv().is_err(), "an older window cannot listen");
        let mut never = mirrors.listen("Z9", 1);
        assert!(never.try_recv().is_err());
    }

    #[test]
    fn the_running_state_belongs_to_the_open_window() {
        let (mirrors, _) = with_recorder();
        mirrors.open_or_focus("A1", "Pixel 8");
        assert!(!mirrors.is_running("A1", 1));
        mirrors.set_running("A1", 1, true);
        assert!(mirrors.is_running("A1", 1));
        // An older window's report changes nothing.
        mirrors.set_running("A1", 0, false);
        assert!(mirrors.is_running("A1", 1));
        mirrors.set_running("A1", 1, false);
        assert!(!mirrors.is_running("A1", 1));
        // A closed window forgets it.
        mirrors.set_running("A1", 1, true);
        mirrors.closed("A1", 1);
        mirrors.open_or_focus("A1", "Pixel 8");
        assert!(!mirrors.is_running("A1", 2));
    }

    #[test]
    fn closing_from_the_screen_targets_only_its_own_window() {
        let (mirrors, host) = with_recorder();
        mirrors.open_or_focus("A1", "Pixel 8");
        mirrors.closed("A1", 1);
        mirrors.open_or_focus("A1", "Pixel 8");
        // The first window's screen asks late: the newer window stays.
        mirrors.close_window("A1", 1);
        mirrors.close_window("A1", 2);
        assert_eq!(*host.closed.lock().unwrap(), [("A1".to_owned(), 2)]);
    }
}
