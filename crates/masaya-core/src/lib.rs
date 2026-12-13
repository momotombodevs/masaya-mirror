//! Masaya core: everything that talks to a phone, with no UI or windowing dependencies.
//!
//! Desktop shells are thin layers over this crate. Keeping the core free of UI code lets it be
//! compiled and tested anywhere, including CI machines without windowing libraries.

#![warn(unreachable_pub)]

pub mod adb;
pub mod error;
pub mod i18n;
pub mod scrcpy;

#[cfg(test)]
mod proptests;
#[cfg(test)]
mod testing;

pub use error::AdbError;
pub use i18n::{Locale, Msg};

/// The data behind the lock, even when a thread panicked holding it: the core only replaces or
/// pushes whole values under its locks, so the data is never left half-written.
fn lock<T>(mutex: &std::sync::Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}
