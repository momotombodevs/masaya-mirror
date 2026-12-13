//! A window's passing status message: shown, then gone after [`STATUS_TIMEOUT`]. Plain state:
//! the screen runs the timer and hands back the token it got, so a timer started for an older
//! message never clears a newer one.

use std::time::Duration;

/// How long a message stays.
pub(crate) const STATUS_TIMEOUT: Duration = Duration::from_millis(2500);

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct StatusMessage {
    message: Option<String>,
    /// Bumped by every show and clear.
    token: u64,
}

impl StatusMessage {
    /// Shows `message`, replacing the one shown. Clear it with [`Self::expire`] and the token
    /// returned once [`STATUS_TIMEOUT`] passed.
    pub(crate) fn show(&mut self, message: impl Into<String>) -> u64 {
        self.token = self.token.wrapping_add(1);
        self.message = Some(message.into());
        self.token
    }

    /// The time of the message shown under `token` is up: it goes, unless another message (or a
    /// clear) came since. Whether it went.
    pub(crate) fn expire(&mut self, token: u64) -> bool {
        if token != self.token || self.message.is_none() {
            return false;
        }
        self.message = None;
        true
    }

    /// Clears the message at once.
    pub(crate) fn clear(&mut self) {
        self.token = self.token.wrapping_add(1);
        self.message = None;
    }

    /// The message shown, empty for none.
    pub(crate) fn text(&self) -> String {
        self.message.clone().unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shows_a_message_and_clears_it_after_a_while() {
        let mut status = StatusMessage::default();
        let token = status.show("Grabando");
        assert_eq!(status.text(), "Grabando");
        assert!(status.expire(token));
        assert_eq!(status.text(), "");
    }

    #[test]
    fn a_clear_or_a_newer_message_outlives_the_older_ones_timer() {
        let mut status = StatusMessage::default();
        let first = status.show("Instalando…");
        status.clear();
        assert_eq!(status.text(), "");

        let second = status.show("Otro");
        assert!(!status.expire(first));
        assert_eq!(status.text(), "Otro");
        let third = status.show("Dos");
        assert!(!status.expire(second));
        assert_eq!(status.text(), "Dos");
        assert!(status.expire(third));
        assert!(!status.expire(third));
        assert_eq!(status.text(), "");
    }
}
