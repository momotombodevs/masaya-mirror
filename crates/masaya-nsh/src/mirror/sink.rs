//! Where a mirror's video goes: the view that shows it registers a [`FrameSink`] under the
//! session's key, and the pump hands each packet to it. Pump and view live on different threads
//! (a tokio worker and AppKit's main thread), so the registry is shared and locked briefly.
//!
//! A session's slot exists from [`Registry::open`] to [`Registry::close`]: a late packet or a
//! late view of a closed session finds nothing and recreates nothing. The last codec
//! configuration is kept per session: a view that attaches (or re-attaches) after it arrived can
//! still decode. So are the frames since the last keyframe ([`Gop`]), which a screenshot decodes
//! and a recording starts from.
//!
//! A recording is a second sink of the session ([`Registry::record`]). It is fed on the pump's
//! thread from the packet after it was asked for: first the configuration and the frames since
//! the last keyframe, then each packet after the view's.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};

use tokio::sync::mpsc::UnboundedSender;

use crate::clipboard::ClipboardSync;
use crate::mirror::control::InputBatch;
use crate::mirror::gop::{Frame, Gop};

/// The echo guard of a session whose clipboard syncs, shared by the view (the Mac's text going
/// to the phone) and the screen (the phone's text coming to the Mac).
pub type SharedClipboard = Arc<Mutex<ClipboardSync>>;

/// What shows a mirror's frames. Called from the pump's thread.
pub trait FrameSink: Send + Sync {
    /// A codec configuration (SPS/PPS, Annex-B). Comes first, and again when the stream changes
    /// (the phone rotated).
    fn configure(&self, config: &[u8]);
    /// One frame (Annex-B), with the phone's presentation time in microseconds.
    fn frame(&self, data: &[u8], keyframe: bool, pts: u64);
}

/// What a screenshot decodes: the stream's configuration and its frames from the last keyframe.
#[derive(Debug, Clone)]
pub struct Snapshot {
    pub config: Vec<u8>,
    /// A keyframe first; never empty.
    pub frames: Vec<Frame>,
}

#[derive(Default)]
struct Slot {
    sink: Option<Arc<dyn FrameSink>>,
    config: Option<Vec<u8>>,
    gop: Gop,
    recorder: Option<Arc<dyn FrameSink>>,
    /// A recorder asked for, fed from the next packet on.
    pending: Option<Arc<dyn FrameSink>>,
    /// Where the view sends its input, in order ([`crate::mirror::control`]).
    input: Option<UnboundedSender<InputBatch>>,
    /// Set while the session syncs the clipboard.
    clipboard: Option<SharedClipboard>,
}

/// Mirrors by session key.
#[derive(Default)]
pub struct Registry {
    slots: Mutex<HashMap<String, Slot>>,
}

impl Registry {
    fn slots(&self) -> MutexGuard<'_, HashMap<String, Slot>> {
        // A panic while holding the lock leaves plain data behind: keep using it.
        self.slots
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// The session of `key` started: its view, packets and input can find each other.
    pub fn open(&self, key: &str) {
        self.slots().entry(key.to_owned()).or_default();
    }

    /// The view of `key` attached: frames go to `sink` from now on. Nothing for a session that
    /// is not open.
    pub fn attach(&self, key: &str, sink: Arc<dyn FrameSink>) {
        let config = {
            let mut slots = self.slots();
            let Some(slot) = slots.get_mut(key) else {
                return;
            };
            slot.sink = Some(sink.clone());
            slot.config.clone()
        };
        if let Some(config) = config {
            sink.configure(&config);
        }
    }

    /// The view went. Only `sink` is removed: a newer view of the same key stays.
    pub fn detach(&self, key: &str, sink: &Arc<dyn FrameSink>) {
        let mut slots = self.slots();
        if let Some(slot) = slots.get_mut(key)
            && slot
                .sink
                .as_ref()
                .is_some_and(|current| Arc::ptr_eq(current, sink))
        {
            slot.sink = None;
        }
    }

    /// The session of `key` takes input on `sender`.
    pub fn set_input(&self, key: &str, sender: UnboundedSender<InputBatch>) {
        if let Some(slot) = self.slots().get_mut(key) {
            slot.input = Some(sender);
        }
    }

    /// Where the view of `key` sends its input, once the session takes it.
    pub fn input(&self, key: &str) -> Option<UnboundedSender<InputBatch>> {
        self.slots().get(key).and_then(|slot| slot.input.clone())
    }

    /// The session of `key` keeps the clipboards equal through `clipboard`.
    pub fn set_clipboard(&self, key: &str, clipboard: SharedClipboard) {
        if let Some(slot) = self.slots().get_mut(key) {
            slot.clipboard = Some(clipboard);
        }
    }

    /// The clipboard guard of the session of `key`, when it syncs the clipboard.
    pub fn clipboard(&self, key: &str) -> Option<SharedClipboard> {
        self.slots()
            .get(key)
            .and_then(|slot| slot.clipboard.clone())
    }

    /// Whether the session of `key` is open.
    pub fn is_open(&self, key: &str) -> bool {
        self.slots().contains_key(key)
    }

    /// The session ended: forget it.
    pub fn close(&self, key: &str) {
        self.slots().remove(key);
    }

    pub fn configure(&self, key: &str, config: &[u8]) {
        let (sink, recorder) = {
            let mut slots = self.slots();
            let Some(slot) = slots.get_mut(key) else {
                return;
            };
            slot.config = Some(config.to_vec());
            slot.gop.clear();
            if let Some(pending) = slot.pending.take() {
                slot.recorder = Some(pending);
            }
            (slot.sink.clone(), slot.recorder.clone())
        };
        // Outside the lock: decoding must not hold up the view attaching.
        for sink in [sink, recorder].into_iter().flatten() {
            sink.configure(config);
        }
    }

    /// Hands a frame to the view, or drops it while none is attached; and to the recorder.
    pub fn frame(&self, key: &str, frame: Frame) {
        let (sink, recording) = {
            let mut slots = self.slots();
            let Some(slot) = slots.get_mut(key) else {
                return;
            };
            slot.gop.push(frame.clone());
            let recording = match slot.pending.take() {
                Some(pending) => {
                    slot.recorder = Some(pending.clone());
                    let kept = slot.gop.frames();
                    let frames = if kept
                        .last()
                        .is_some_and(|last| Arc::ptr_eq(&last.data, &frame.data))
                    {
                        kept.to_vec()
                    } else {
                        vec![frame.clone()]
                    };
                    Some((pending, slot.config.clone(), frames))
                }
                None => slot
                    .recorder
                    .clone()
                    .map(|recorder| (recorder, None, vec![frame.clone()])),
            };
            (slot.sink.clone(), recording)
        };
        if let Some(sink) = sink {
            sink.frame(&frame.data, frame.keyframe, frame.pts);
        }
        if let Some((recorder, config, frames)) = recording {
            if let Some(config) = config {
                recorder.configure(&config);
            }
            for frame in frames {
                recorder.frame(&frame.data, frame.keyframe, frame.pts);
            }
        }
    }

    /// Feeds `recorder` the stream of `key` from its next packet on, starting with the
    /// configuration and the frames since the last keyframe. Whether the session is open.
    pub fn record(&self, key: &str, recorder: Arc<dyn FrameSink>) -> bool {
        match self.slots().get_mut(key) {
            Some(slot) => {
                slot.pending = Some(recorder);
                true
            }
            None => false,
        }
    }

    /// Stops feeding `recorder`.
    pub fn stop_recording(&self, key: &str, recorder: &Arc<dyn FrameSink>) {
        if let Some(slot) = self.slots().get_mut(key) {
            for held in [&mut slot.pending, &mut slot.recorder] {
                if held
                    .as_ref()
                    .is_some_and(|current| Arc::ptr_eq(current, recorder))
                {
                    *held = None;
                }
            }
        }
    }

    /// What a screenshot of `key` decodes; `None` before the first keyframe.
    pub fn snapshot(&self, key: &str) -> Option<Snapshot> {
        let slots = self.slots();
        let slot = slots.get(key)?;
        let config = slot.config.clone()?;
        let frames = slot.gop.frames();
        (!frames.is_empty()).then(|| Snapshot {
            config,
            frames: frames.to_vec(),
        })
    }
}

/// The process's registry: the pump and the views find each other through it.
pub fn registry() -> &'static Registry {
    static REGISTRY: OnceLock<Registry> = OnceLock::new();
    REGISTRY.get_or_init(Registry::default)
}

/// A key no other session had, so a late frame of an old session never reaches a new view.
pub fn new_key(serial: &str) -> String {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    format!("{serial}#{}", NEXT.fetch_add(1, Ordering::Relaxed))
}

#[cfg(test)]
mod tests {
    use masaya_core::scrcpy::ControlMessage;

    use super::*;

    #[derive(Default)]
    struct Recorder {
        seen: Mutex<Vec<String>>,
    }

    impl FrameSink for Recorder {
        fn configure(&self, config: &[u8]) {
            self.seen
                .lock()
                .unwrap()
                .push(format!("config {}", config.len()));
        }
        fn frame(&self, data: &[u8], keyframe: bool, pts: u64) {
            self.seen
                .lock()
                .unwrap()
                .push(format!("frame {} {keyframe} {pts}", data.len()));
        }
    }

    fn seen(recorder: &Recorder) -> Vec<String> {
        recorder.seen.lock().unwrap().clone()
    }

    fn frame(len: usize, keyframe: bool, pts: u64) -> Frame {
        Frame {
            data: vec![0; len].into(),
            keyframe,
            pts,
        }
    }

    #[test]
    fn frames_reach_the_attached_view() {
        let registry = Registry::default();
        registry.open("a");
        let recorder = Arc::new(Recorder::default());
        registry.attach("a", recorder.clone());
        registry.configure("a", &[1, 2]);
        registry.frame("a", frame(3, true, 7));
        registry.frame("b", frame(1, false, 8));
        assert_eq!(seen(&recorder), ["config 2", "frame 3 true 7"]);
    }

    #[test]
    fn a_late_view_still_gets_the_configuration() {
        let registry = Registry::default();
        registry.open("a");
        registry.configure("a", &[1, 2, 3]);
        registry.frame("a", frame(1, true, 0)); // nobody to show it
        let recorder = Arc::new(Recorder::default());
        registry.attach("a", recorder.clone());
        assert_eq!(seen(&recorder), ["config 3"]);
    }

    #[test]
    fn detaching_an_old_view_keeps_the_new_one() {
        let registry = Registry::default();
        registry.open("a");
        let old: Arc<dyn FrameSink> = Arc::new(Recorder::default());
        let new = Arc::new(Recorder::default());
        registry.attach("a", old.clone());
        registry.attach("a", new.clone());
        registry.detach("a", &old);
        registry.frame("a", frame(1, false, 5));
        assert_eq!(seen(&new), ["frame 1 false 5"]);
    }

    #[test]
    fn a_closed_session_drops_its_frames() {
        let registry = Registry::default();
        registry.open("a");
        let recorder = Arc::new(Recorder::default());
        registry.attach("a", recorder.clone());
        registry.close("a");
        registry.frame("a", frame(1, true, 0));
        assert!(seen(&recorder).is_empty());
    }

    #[test]
    fn the_view_finds_the_sessions_input_until_it_closes() {
        let registry = Registry::default();
        registry.open("a");
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        registry.set_input("a", tx);
        let input = registry.input("a").unwrap();
        input.send(vec![ControlMessage::Rotate]).unwrap();
        assert_eq!(rx.try_recv().unwrap(), [ControlMessage::Rotate]);
        registry.close("a");
        assert!(registry.input("a").is_none());
    }

    #[test]
    fn the_view_finds_the_clipboard_only_of_a_session_that_syncs_it() {
        let registry = Registry::default();
        registry.open("a");
        assert!(registry.clipboard("a").is_none());
        registry.set_clipboard("a", SharedClipboard::default());
        assert!(registry.clipboard("a").is_some());
        registry.close("a");
        assert!(registry.clipboard("a").is_none());
    }

    #[test]
    fn a_closed_session_is_not_recreated_by_late_packets_or_views() {
        let registry = Registry::default();
        registry.open("a");
        registry.close("a");
        registry.configure("a", &[1]);
        let recorder = Arc::new(Recorder::default());
        registry.attach("a", recorder.clone());
        registry.frame("a", frame(1, true, 0));
        assert!(seen(&recorder).is_empty());
        assert!(registry.slots().is_empty());
    }

    #[test]
    fn a_snapshot_starts_at_the_last_keyframe_of_the_current_stream() {
        let registry = Registry::default();
        registry.open("a");
        assert!(registry.snapshot("a").is_none());
        registry.configure("a", &[1]);
        registry.frame("a", frame(1, false, 1));
        assert!(registry.snapshot("a").is_none(), "no keyframe yet");
        registry.frame("a", frame(4, true, 2));
        registry.frame("a", frame(2, false, 3));
        let snapshot = registry.snapshot("a").unwrap();
        assert_eq!(snapshot.config, [1]);
        let pts: Vec<u64> = snapshot.frames.iter().map(|frame| frame.pts).collect();
        assert_eq!(pts, [2, 3]);
        // The phone rotated: the old frames do not decode with the new configuration.
        registry.configure("a", &[2]);
        assert!(registry.snapshot("a").is_none());
    }

    #[test]
    fn a_recording_starts_from_the_last_keyframe_then_follows_the_stream() {
        let registry = Registry::default();
        registry.open("a");
        registry.configure("a", &[7]);
        registry.frame("a", frame(4, true, 1));
        registry.frame("a", frame(2, false, 2));
        let recorder = Arc::new(Recorder::default());
        assert!(registry.record("a", recorder.clone()));
        assert!(seen(&recorder).is_empty(), "fed from the next packet");
        registry.frame("a", frame(3, false, 3));
        registry.frame("a", frame(5, false, 4));
        assert_eq!(
            seen(&recorder),
            [
                "config 1",
                "frame 4 true 1",
                "frame 2 false 2",
                "frame 3 false 3",
                "frame 5 false 4"
            ]
        );
        let as_sink: Arc<dyn FrameSink> = recorder.clone();
        registry.stop_recording("a", &as_sink);
        registry.frame("a", frame(6, false, 5));
        assert_eq!(seen(&recorder).len(), 5);
    }

    #[test]
    fn a_recording_asked_for_before_a_new_stream_starts_with_it() {
        let registry = Registry::default();
        registry.open("a");
        registry.configure("a", &[1]);
        registry.frame("a", frame(4, true, 1));
        let recorder = Arc::new(Recorder::default());
        registry.record("a", recorder.clone());
        registry.configure("a", &[2, 2]);
        registry.frame("a", frame(9, true, 2));
        assert_eq!(seen(&recorder), ["config 2", "frame 9 true 2"]);
        assert!(!registry.record("closed", recorder));
    }

    #[test]
    fn keys_are_unique() {
        assert_ne!(new_key("x"), new_key("x"));
    }
}
