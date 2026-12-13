//! Failures of anything that talks to adb.

use std::io;

use crate::i18n::{Locale, Msg};

#[derive(Debug, thiserror::Error)]
pub enum AdbError {
    /// No usable `adb` executable. The app offers to install or pick one.
    #[error("adb not found")]
    NotFound,
    /// A command did not answer in time.
    #[error("adb timed out")]
    TimedOut,
    /// This adb or this network cannot discover phones over mDNS.
    #[error("mDNS is not available")]
    MdnsUnsupported,
    /// No phone scanned the pairing QR in time.
    #[error("no phone scanned the pairing code")]
    PairingTimeout,
    /// `adb pair` failed without saying why.
    #[error("pairing failed")]
    PairFailed,
    /// `adb connect` failed without saying why.
    #[error("connecting failed")]
    ConnectFailed,
    /// `adb install` failed without saying why.
    #[error("installing failed")]
    InstallFailed,
    /// Only phones connected over the network (`host:port`) can be disconnected.
    #[error("not a Wi-Fi device")]
    NotWifi,
    /// adb (or the device) answered with an error: its own words, shown as they are.
    #[error("{0}")]
    Failed(String),
    #[error(transparent)]
    Io(#[from] io::Error),
}

impl AdbError {
    /// The text shown to the user, in their language.
    pub fn user_message(&self, locale: Locale) -> String {
        let msg = match self {
            Self::NotFound => Msg::AdbNotFound,
            Self::TimedOut => Msg::AdbTimeout,
            Self::MdnsUnsupported => Msg::MdnsUnsupported,
            Self::PairingTimeout => Msg::PairingTimeout,
            Self::PairFailed => Msg::PairFailed,
            Self::ConnectFailed => Msg::ConnectFailed,
            Self::InstallFailed => Msg::InstallFailed,
            Self::NotWifi => Msg::WifiOnlyDisconnect,
            Self::Failed(message) if !message.is_empty() => return message.clone(),
            Self::Failed(_) => Msg::AdbUnknown,
            Self::Io(error) => return error.to_string(),
        };
        msg.text(locale)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adbs_own_words_are_shown_as_they_are_and_silence_is_the_unknown_message() {
        assert_eq!(
            AdbError::Failed("failed to connect".into()).user_message(Locale::En),
            "failed to connect"
        );
        assert_eq!(
            AdbError::Failed(String::new()).user_message(Locale::En),
            "Could not run adb."
        );
    }
}
