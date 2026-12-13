//! Range checks for control messages: a message is checked here before it becomes bytes for the
//! phone.

use super::control::{key_action, motion, ControlMessage, MAX_TEXT_BYTES};

const MAX_VIDEO_DIMENSION: i32 = 10_000;
const MAX_ANDROID_BUTTON_MASK: u32 = 0xffff;
const MAX_ANDROID_KEYCODE: u32 = 400;
const MAX_KEY_REPEAT: u32 = 100;
const MAX_META_STATE: u32 = 0xff_ffff;
/// Largest scroll, in notches, a single message may carry.
const MAX_SCROLL_NOTCHES: f32 = 10.0;

/// Names the first field that is out of range, without its value: a text message's content is
/// what the user typed and must not end up in logs.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("invalid {0}")]
pub struct Invalid(pub &'static str);

fn within(ok: bool, field: &'static str) -> Result<(), Invalid> {
    if ok {
        Ok(())
    } else {
        Err(Invalid(field))
    }
}

fn pointer(x: i32, y: i32, width: u16, height: u16, buttons: u32) -> Result<(), Invalid> {
    // A captured drag keeps reporting past the screen edge, so a pointer can be negative.
    // Rejecting it would drop the release and leave a finger held on the phone.
    let reach = -MAX_VIDEO_DIMENSION..=MAX_VIDEO_DIMENSION;
    within(reach.contains(&x), "pointerX")?;
    within(reach.contains(&y), "pointerY")?;
    within(
        (1..=MAX_VIDEO_DIMENSION).contains(&i32::from(width)),
        "videoWidth",
    )?;
    within(
        (1..=MAX_VIDEO_DIMENSION).contains(&i32::from(height)),
        "videoHeight",
    )?;
    within(buttons <= MAX_ANDROID_BUTTON_MASK, "buttons")
}

impl ControlMessage {
    pub fn validate(&self) -> Result<(), Invalid> {
        match self {
            Self::Touch {
                action,
                pointer_id: _,
                pointer_x,
                pointer_y,
                video_width,
                video_height,
                pressure,
                buttons,
                action_button,
            } => {
                pointer(
                    *pointer_x,
                    *pointer_y,
                    *video_width,
                    *video_height,
                    *buttons,
                )?;
                within(*action <= motion::MOVE, "action")?;
                within((0.0..=1.0).contains(pressure), "pressure")?;
                within(*action_button <= MAX_ANDROID_BUTTON_MASK, "actionButton")
            }
            Self::Scroll {
                pointer_x,
                pointer_y,
                video_width,
                video_height,
                scroll_x,
                scroll_y,
                buttons,
            } => {
                pointer(
                    *pointer_x,
                    *pointer_y,
                    *video_width,
                    *video_height,
                    *buttons,
                )?;
                let notches = -MAX_SCROLL_NOTCHES..=MAX_SCROLL_NOTCHES;
                within(notches.contains(scroll_x), "scrollX")?;
                within(notches.contains(scroll_y), "scrollY")
            }
            Self::Key {
                action,
                key_code,
                repeat,
                meta_state,
            } => {
                within(*action <= key_action::UP, "action")?;
                within(*key_code <= MAX_ANDROID_KEYCODE, "keyCode")?;
                within(*repeat <= MAX_KEY_REPEAT, "repeat")?;
                within(*meta_state <= MAX_META_STATE, "metaState")
            }
            Self::Text { text } => {
                within(!text.is_empty(), "text")?;
                within(text.len() <= MAX_TEXT_BYTES, "text")
            }
            // Encoding checks the clipboard's size.
            Self::Rotate | Self::SetClipboard { .. } => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::touch;

    macro_rules! touch_with {
        ($($field:ident: $value:expr),+) => {{
            let mut message = touch(motion::DOWN);
            if let ControlMessage::Touch { $($field,)+ .. } = &mut message {
                $(*$field = $value;)+
            }
            message
        }};
    }

    fn scroll(scroll_y: f32) -> ControlMessage {
        ControlMessage::Scroll {
            pointer_x: 1,
            pointer_y: 1,
            video_width: 100,
            video_height: 100,
            scroll_x: 0.0,
            scroll_y,
            buttons: 0,
        }
    }

    fn key(key_code: u32, repeat: u32) -> ControlMessage {
        ControlMessage::Key {
            action: key_action::DOWN,
            key_code,
            repeat,
            meta_state: 0,
        }
    }

    fn text(text: &str) -> ControlMessage {
        ControlMessage::Text {
            text: text.to_owned(),
        }
    }

    #[test]
    fn a_pointer_dragged_past_the_edge_is_still_accepted() {
        assert_eq!(touch(motion::DOWN).validate(), Ok(()));
        assert_eq!(
            touch_with!(pointer_x: -50, pointer_y: 3000).validate(),
            Ok(())
        );
    }

    #[test]
    fn out_of_range_touch_fields_name_the_culprit() {
        for (message, field) in [
            (touch_with!(pointer_x: 10_001), "pointerX"),
            (touch_with!(pointer_y: -10_001), "pointerY"),
            (touch_with!(video_width: 0), "videoWidth"),
            (touch_with!(video_height: 10_001), "videoHeight"),
            (touch_with!(action: motion::MOVE + 1), "action"),
            (touch_with!(pressure: 1.5), "pressure"),
            (touch_with!(buttons: 0x1_0000), "buttons"),
            (touch_with!(action_button: 0x1_0000), "actionButton"),
        ] {
            assert_eq!(message.validate(), Err(Invalid(field)), "{field}");
        }
    }

    #[test]
    fn scroll_is_limited_to_ten_notches() {
        assert_eq!(scroll(10.0).validate(), Ok(()));
        assert_eq!(scroll(-0.5).validate(), Ok(()));
        assert_eq!(scroll(10.5).validate(), Err(Invalid("scrollY")));
    }

    #[test]
    fn keys_are_range_checked() {
        assert_eq!(key(400, 100).validate(), Ok(()));
        assert_eq!(key(401, 0).validate(), Err(Invalid("keyCode")));
        assert_eq!(key(4, 101).validate(), Err(Invalid("repeat")));
    }

    #[test]
    fn text_must_be_non_empty_and_fit_the_server_limit() {
        assert_eq!(text("hola").validate(), Ok(()));
        assert_eq!(text("").validate(), Err(Invalid("text")));
        // 2 bytes per "ñ" plus a 3-byte "€": 151 characters, 303 bytes.
        let long = "ñ".repeat(150) + "€";
        assert!(long.len() > MAX_TEXT_BYTES);
        assert_eq!(text(&long).validate(), Err(Invalid("text")));
    }
}
