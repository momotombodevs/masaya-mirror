//! Android's `KeyEvent` key codes and meta-state bits, which scrcpy's control messages carry as
//! they are. The key and motion actions are `masaya_core::scrcpy::control`'s.

/// `KeyEvent.KEYCODE_*`.
pub mod keycode {
    pub(crate) const HOME: u32 = 3;
    pub(crate) const BACK: u32 = 4;
    pub(crate) const DIGIT_0: u32 = 7;
    pub(crate) const DPAD_UP: u32 = 19;
    pub(crate) const DPAD_DOWN: u32 = 20;
    pub(crate) const DPAD_LEFT: u32 = 21;
    pub(crate) const DPAD_RIGHT: u32 = 22;
    pub(crate) const VOLUME_UP: u32 = 24;
    pub(crate) const VOLUME_DOWN: u32 = 25;
    pub(crate) const POWER: u32 = 26;
    pub const A: u32 = 29;
    pub(crate) const V: u32 = 50;
    pub(crate) const TAB: u32 = 61;
    pub(crate) const SPACE: u32 = 62;
    pub(crate) const ENTER: u32 = 66;
    pub(crate) const DEL: u32 = 67;
    pub(crate) const FORWARD_DEL: u32 = 112;
    pub(crate) const APP_SWITCH: u32 = 187;
}

/// `KeyEvent.META_*` bits. The modifiers a key is sent with are the `_ON` bit and the left
/// side's; a key is read as carrying one when it has any of that modifier's bits.
pub mod meta {
    pub(crate) const SHIFT: u32 = 0x01 | 0x40;
    pub(crate) const ALT: u32 = 0x02 | 0x10;
    pub(crate) const CTRL: u32 = 0x1000 | 0x2000;
    pub(crate) const META: u32 = 0x10000 | 0x20000;
    /// `META_CTRL_ON`, `META_CTRL_LEFT_ON` and `META_CTRL_RIGHT_ON`.
    pub(crate) const ANY_CTRL: u32 = 0x7000;
    /// `META_META_ON`, `META_META_LEFT_ON` and `META_META_RIGHT_ON`: ⌘ on the Mac.
    pub(crate) const ANY_META: u32 = 0x70000;
}
