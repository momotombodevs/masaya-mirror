//! Keeping macOS from napping the app while it mirrors a phone.

use objc2::rc::Retained;
use objc2::runtime::{NSObjectProtocol, ProtocolObject};
use objc2_foundation::{NSActivityOptions, NSProcessInfo, NSString};

/// Holds off App Nap while it lives. App Nap throttles a process whose windows are covered: after
/// about 40 s behind other windows the control writer woke up only every ~100 ms, input reached
/// the phone in bursts and it drew at ~50 fps instead of ~118.
pub(super) struct NoNap(Retained<ProtocolObject<dyn NSObjectProtocol>>);

impl NoNap {
    pub(super) fn begin() -> Self {
        let info = NSProcessInfo::processInfo();
        Self(info.beginActivityWithOptions_reason(
            NSActivityOptions::UserInitiatedAllowingIdleSystemSleep
                | NSActivityOptions::LatencyCritical,
            &NSString::from_str("Mirroring a phone"),
        ))
    }
}

impl Drop for NoNap {
    fn drop(&mut self) {
        // SAFETY: the token is the one `beginActivityWithOptions:reason:` returned, ended once.
        unsafe { NSProcessInfo::processInfo().endActivity(&self.0) };
    }
}
