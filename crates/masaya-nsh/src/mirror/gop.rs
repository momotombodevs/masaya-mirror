//! The frames since the last keyframe of a session. A delta frame only decodes after the frames
//! before it back to a keyframe, and the phone sends a keyframe only every few seconds: a
//! screenshot or a recording that starts mid-stream starts from these.

use std::sync::Arc;

/// At most this much video is kept (about 13 s at the default 16 Mbit/s); past it the frames go
/// and none is kept until the next keyframe.
pub(crate) const MAX_BYTES: usize = 24 * 1024 * 1024;

/// One frame of the stream (Annex-B), as the phone stamped it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frame {
    pub data: Arc<[u8]>,
    pub keyframe: bool,
    /// Presentation time in microseconds.
    pub pts: u64,
}

/// The frames from the last keyframe on: empty, or a keyframe and the deltas after it.
#[derive(Debug, Default)]
pub(crate) struct Gop {
    frames: Vec<Frame>,
    bytes: usize,
}

impl Gop {
    /// A new configuration: what was kept belongs to the old stream. The frames come back, so
    /// the caller frees them after letting go of its lock.
    pub(crate) fn clear(&mut self) -> Vec<Frame> {
        self.bytes = 0;
        std::mem::take(&mut self.frames)
    }

    /// Keeps `frame` if it decodes from the frames kept; gives back the frames it no longer keeps.
    pub(crate) fn push(&mut self, frame: Frame) -> Vec<Frame> {
        let mut stale = if frame.keyframe {
            self.clear()
        } else {
            Vec::new()
        };
        let decodes = frame.keyframe || !self.frames.is_empty();
        if !decodes {
            return stale;
        }
        if self.bytes + frame.data.len() > MAX_BYTES {
            stale.extend(self.clear());
        } else {
            self.bytes += frame.data.len();
            self.frames.push(frame);
        }
        stale
    }

    pub(crate) fn frames(&self) -> &[Frame] {
        &self.frames
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(keyframe: bool, pts: u64, len: usize) -> Frame {
        Frame {
            data: vec![0; len].into(),
            keyframe,
            pts,
        }
    }

    fn pts(gop: &Gop) -> Vec<u64> {
        gop.frames().iter().map(|frame| frame.pts).collect()
    }

    #[test]
    fn keeps_the_last_keyframe_and_the_deltas_after_it() {
        let mut gop = Gop::default();
        gop.push(frame(false, 1, 10));
        assert!(gop.frames().is_empty(), "a delta before any keyframe");
        gop.push(frame(true, 2, 10));
        gop.push(frame(false, 3, 10));
        assert_eq!(pts(&gop), [2, 3]);
        gop.push(frame(true, 4, 10));
        gop.push(frame(false, 5, 10));
        assert_eq!(pts(&gop), [4, 5]);
    }

    #[test]
    fn a_new_configuration_waits_for_its_keyframe() {
        let mut gop = Gop::default();
        gop.push(frame(true, 1, 10));
        gop.clear();
        gop.push(frame(false, 2, 10));
        assert!(gop.frames().is_empty());
    }

    #[test]
    fn past_the_limit_nothing_is_kept_until_the_next_keyframe() {
        let mut gop = Gop::default();
        gop.push(frame(true, 1, MAX_BYTES / 2));
        gop.push(frame(false, 2, MAX_BYTES / 2));
        assert_eq!(pts(&gop), [1, 2]);
        gop.push(frame(false, 3, 1));
        assert!(gop.frames().is_empty());
        gop.push(frame(false, 4, 1));
        assert!(gop.frames().is_empty());
        gop.push(frame(true, 5, 1));
        assert_eq!(pts(&gop), [5]);
    }
}
