//! Android's numbers that scrcpy's control messages carry as they are: `KeyEvent` key codes,
//! actions and meta-state bits, and `MotionEvent` actions.

/// `KeyEvent.KEYCODE_*`.
pub mod keycode {
    pub const HOME: u32 = 3;
    pub const BACK: u32 = 4;
    pub const DIGIT_0: u32 = 7;
    pub const DPAD_UP: u32 = 19;
    pub const DPAD_DOWN: u32 = 20;
    pub const DPAD_LEFT: u32 = 21;
    pub const DPAD_RIGHT: u32 = 22;
    pub const VOLUME_UP: u32 = 24;
    pub const VOLUME_DOWN: u32 = 25;
    pub const POWER: u32 = 26;
    pub const A: u32 = 29;
    pub const V: u32 = 50;
    pub const TAB: u32 = 61;
    pub const SPACE: u32 = 62;
    pub const ENTER: u32 = 66;
    pub const DEL: u32 = 67;
    pub const FORWARD_DEL: u32 = 112;
    pub const APP_SWITCH: u32 = 187;
}

/// `KeyEvent.META_*` bits. The modifiers a key is sent with are the `_ON` bit and the left
/// side's; a key is read as carrying one when it has any of that modifier's bits.
pub mod meta {
    pub const SHIFT: u32 = 0x01 | 0x40;
    pub const ALT: u32 = 0x02 | 0x10;
    pub const CTRL: u32 = 0x1000 | 0x2000;
    pub const META: u32 = 0x10000 | 0x20000;
    /// `META_CTRL_ON`, `META_CTRL_LEFT_ON` and `META_CTRL_RIGHT_ON`.
    pub const ANY_CTRL: u32 = 0x7000;
    /// `META_META_ON`, `META_META_LEFT_ON` and `META_META_RIGHT_ON`: ⌘ on the Mac.
    pub const ANY_META: u32 = 0x70000;
}

/// `KeyEvent.ACTION_DOWN` and `ACTION_UP`.
pub const KEY_DOWN: u8 = 0;
pub const KEY_UP: u8 = 1;

/// `MotionEvent.ACTION_DOWN`, `ACTION_UP` and `ACTION_MOVE`.
pub const MOTION_DOWN: u8 = 0;
pub const MOTION_UP: u8 = 1;
pub const MOTION_MOVE: u8 = 2;
