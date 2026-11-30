//! Keeps the Mac's and the phone's clipboards equal, for text (ports `clipboard-sync.ts`).
//!
//! The phone tells what it copies (scrcpy's `clipboard_autosync`); the Mac's text goes to the
//! phone when the session starts, when its window becomes key, and just before a paste key, in
//! the same batch so it lands first. [`ClipboardSync`] remembers the last text either side got,
//! so one text is not bounced back to where it came from. Clipboard contents are never logged.

use masaya_core::scrcpy::ControlMessage;
use masaya_core::scrcpy::control::MAX_CLIPBOARD_BYTES;

/// Android's `KEYCODE_V`.
const KEYCODE_V: u32 = 50;
/// Android's `ACTION_DOWN`.
const KEY_DOWN: u8 = 0;
/// Any of Android's Ctrl or Meta bits (`META_CTRL_ON`, `META_CTRL_LEFT_ON`, `META_CTRL_RIGHT_ON`,
/// `META_META_ON`, `META_META_LEFT_ON`, `META_META_RIGHT_ON`).
const CTRL_OR_META: u32 = 0x7000 | 0x70000;

/// The echo guard (see the module docs).
#[derive(Debug, Default)]
pub struct ClipboardSync {
    /// The last text the Mac gave the phone or the phone gave the Mac.
    last: Option<String>,
}

/// Text that can cross: not empty and within scrcpy's limit. Larger text is skipped.
fn crosses(text: &str) -> bool {
    !text.is_empty() && text.len() <= MAX_CLIPBOARD_BYTES
}

impl ClipboardSync {
    /// The phone copied `text`: what to put on the Mac's clipboard, unless it came from there.
    pub fn from_phone(&mut self, text: String) -> Option<String> {
        if !crosses(&text) || self.last.as_deref() == Some(text.as_str()) {
            return None;
        }
        self.last = Some(text.clone());
        Some(text)
    }

    /// The Mac's clipboard holds `text`: the message that gives it to the phone, unless the phone
    /// already has it.
    pub fn to_phone(&mut self, text: String) -> Option<ControlMessage> {
        if !crosses(&text) || self.last.as_deref() == Some(text.as_str()) {
            return None;
        }
        self.last = Some(text.clone());
        Some(ControlMessage::SetClipboard {
            text,
            paste: false,
            sequence: 0,
        })
    }

    /// A text given to the phone may not have arrived: the next one goes again.
    pub fn forget(&mut self) {
        self.last = None;
    }
}

/// Whether `messages` press Ctrl+V or Meta+V on the phone: its clipboard must be the Mac's first.
pub fn pastes(messages: &[ControlMessage]) -> bool {
    messages.iter().any(|message| {
        matches!(
            message,
            ControlMessage::Key {
                action: KEY_DOWN,
                key_code: KEYCODE_V,
                meta_state,
                ..
            } if meta_state & CTRL_OR_META != 0
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn set(text: &str) -> ControlMessage {
        ControlMessage::SetClipboard {
            text: text.to_owned(),
            paste: false,
            sequence: 0,
        }
    }

    fn key(action: u8, key_code: u32, meta_state: u32) -> ControlMessage {
        ControlMessage::Key {
            action,
            key_code,
            repeat: 0,
            meta_state,
        }
    }

    #[test]
    fn a_text_from_the_phone_is_not_sent_back() {
        let mut sync = ClipboardSync::default();
        assert_eq!(sync.from_phone("hola".into()).as_deref(), Some("hola"));
        // The window becomes key with that text on the Mac: the phone has it already.
        assert_eq!(sync.to_phone("hola".into()), None);
        assert_eq!(sync.to_phone("otro".into()), Some(set("otro")));
    }

    #[test]
    fn a_text_from_the_mac_is_not_written_back() {
        let mut sync = ClipboardSync::default();
        assert_eq!(sync.to_phone("mac".into()), Some(set("mac")));
        // scrcpy reports the phone's new clipboard: the Mac has it already.
        assert_eq!(sync.from_phone("mac".into()), None);
        assert_eq!(sync.to_phone("mac".into()), None);
    }

    #[test]
    fn after_a_failed_send_the_same_text_goes_again() {
        let mut sync = ClipboardSync::default();
        assert!(sync.to_phone("mac".into()).is_some());
        sync.forget();
        assert_eq!(sync.to_phone("mac".into()), Some(set("mac")));
    }

    #[test]
    fn empty_and_oversized_text_never_crosses() {
        let mut sync = ClipboardSync::default();
        assert_eq!(sync.to_phone(String::new()), None);
        assert_eq!(sync.from_phone(String::new()), None);
        let big = "a".repeat(MAX_CLIPBOARD_BYTES + 1);
        assert_eq!(sync.to_phone(big.clone()), None);
        assert_eq!(sync.from_phone(big), None);
        let largest = "a".repeat(MAX_CLIPBOARD_BYTES);
        assert!(sync.to_phone(largest).is_some());
    }

    #[test]
    fn ctrl_v_and_meta_v_paste_but_plain_v_and_key_up_do_not() {
        assert!(pastes(&[key(0, 50, 0x1000)]));
        assert!(pastes(&[key(0, 50, 0x10000 | 0x20000)]));
        assert!(!pastes(&[key(0, 50, 0)]));
        assert!(!pastes(&[key(1, 50, 0x1000)]));
        assert!(!pastes(&[key(0, 51, 0x1000)]));
        assert!(!pastes(&[ControlMessage::Text { text: "v".into() }]));
    }
}
