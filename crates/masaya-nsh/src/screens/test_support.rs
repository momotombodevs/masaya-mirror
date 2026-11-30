//! What the screens' headless tests share: one engine at a time (they hand their root its
//! inputs through statics), the messages a status line showed, and waiting for a condition.

use std::sync::{Mutex, MutexGuard};
use std::time::Duration;

use nsh_core::prelude::*;
use nsh_testing::Headless;

use crate::screens::overlays::StatusLine;

static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());
static SHOWN: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// Held while a test's engine runs; clears what the last test's status line showed.
pub(crate) fn one_at_a_time() -> MutexGuard<'static, ()> {
    let guard = ONE_AT_A_TIME
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    SHOWN.lock().unwrap().clear();
    guard
}

/// A status line whose every message is kept for [`shown`].
pub(crate) fn recorded_status() -> StatusLine {
    let status = StatusLine::new();
    effect(move || {
        let message = status.text();
        if !message.is_empty() {
            SHOWN.lock().unwrap().push(message);
        }
    });
    status
}

/// Every message the status line showed, in order.
pub(crate) fn shown() -> Vec<String> {
    SHOWN.lock().unwrap().clone()
}

/// Waits up to 5 s for `condition`, letting the app run in between.
pub(crate) fn wait_until(app: &mut Headless, condition: impl Fn(&Headless) -> bool) -> bool {
    for _ in 0..250 {
        if condition(app) {
            return true;
        }
        app.idle(Duration::from_millis(20)).unwrap();
    }
    condition(app)
}

pub(crate) fn wait_for_status(app: &mut Headless, expected: &str) {
    let seen = wait_until(app, |_| shown().iter().any(|shown| shown == expected));
    assert!(seen, "never shown: {expected}; shown {:?}", shown());
}
