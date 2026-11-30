//! What the mirror saves, apart from how it writes it: the names (ports `capture.handlers.ts`:
//! a screenshot is `captura_<stamp>.png`, a recording `grabacion_<stamp>.mp4` or `.gif`, stamped
//! with the local date and time) and when a recording starts and ends ([`Segment`]).

use std::time::{SystemTime, UNIX_EPOCH};

/// A video recording stops at this size and is saved as usual (`MAX_RECORDING_BYTES`).
pub const MAX_VIDEO_BYTES: u64 = 128 * 1024 * 1024;

/// Why a recording ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum End {
    /// The user stopped it.
    Stopped,
    /// The stream changed (the phone rotated): what was recorded is saved.
    NewStream,
    /// It reached its size limit.
    Limit,
    /// The stream ended or the window closed.
    Gone,
    /// Writing failed.
    Failed,
}

/// What a recording does with the next frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    /// Nothing written yet and this is not a keyframe: it would not decode.
    Skip,
    /// The first frame, a keyframe: the file starts at it.
    Start,
    Write,
    /// The recording is over.
    End(End),
}

/// One stream's worth of a recording: it starts at a keyframe, ends when the stream changes or
/// it would pass `max_bytes`, and takes nothing after it ended.
#[derive(Debug)]
pub struct Segment {
    config: Option<Vec<u8>>,
    started: bool,
    bytes: u64,
    max_bytes: u64,
    ended: Option<End>,
}

impl Segment {
    pub fn new(max_bytes: u64) -> Self {
        Self {
            config: None,
            started: false,
            bytes: 0,
            max_bytes,
            ended: None,
        }
    }

    /// A codec configuration arrived: `Some` when it ends the recording (a different stream
    /// once frames were written). Before that, the newest configuration is the one recorded.
    pub fn configure(&mut self, config: &[u8]) -> Option<End> {
        if self.ended.is_some() {
            return None;
        }
        if self.config.as_deref() == Some(config) {
            return None;
        }
        if self.started {
            return self.end(End::NewStream);
        }
        self.config = Some(config.to_vec());
        None
    }

    /// The configuration recorded.
    pub fn config(&self) -> Option<&[u8]> {
        self.config.as_deref()
    }

    /// A frame of `len` bytes arrived.
    pub fn frame(&mut self, len: usize, keyframe: bool) -> Step {
        if self.ended.is_some() || self.config.is_none() {
            return Step::Skip;
        }
        if self.bytes + len as u64 > self.max_bytes {
            return self.end(End::Limit).map_or(Step::Skip, Step::End);
        }
        let step = match (self.started, keyframe) {
            (false, false) => return Step::Skip,
            (false, true) => Step::Start,
            (true, _) => Step::Write,
        };
        self.started = true;
        self.bytes += len as u64;
        step
    }

    /// Ends it for `why`, unless it ended already: the first reason is the one that counts.
    pub fn end(&mut self, why: End) -> Option<End> {
        if self.ended.is_some() {
            return None;
        }
        self.ended = Some(why);
        Some(why)
    }

    /// Whether anything was written.
    pub fn started(&self) -> bool {
        self.started
    }
}

/// Longest edge of a GIF's frames: a phone screen becomes about 224×480. Never upscaled.
pub const GIF_MAX_EDGE: u32 = 480;
/// A GIF keeps a picture every 100 ms of the phone's time (10 fps).
const GIF_INTERVAL_US: u64 = 100_000;
/// 30 s at 10 fps: longer GIFs make files and encoding times unreasonable.
pub const GIF_MAX_FRAMES: usize = 300;
/// The GIF stops once its frames take this much raw (RGBA), whatever the screen's shape.
pub const GIF_MAX_BYTES: u64 = 96 * 1024 * 1024;
const GIF_MIN_DELAY_MS: u64 = 20;
const GIF_LAST_DELAY_MS: u64 = 100;

/// `width`×`height` scaled to fit `max_edge` (never up), keeping its shape.
pub fn fit_within(width: u32, height: u32, max_edge: u32) -> (u32, u32) {
    let longest = width.max(height);
    if longest <= max_edge || longest == 0 {
        return (width, height);
    }
    let scale = f64::from(max_edge) / f64::from(longest);
    let fit = |side: u32| ((f64::from(side) * scale).round() as u32).max(1);
    (fit(width), fit(height))
}

/// Whether a GIF keeps a picture.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sample {
    Skip,
    /// It becomes a frame; `last` when the GIF is full with it.
    Take {
        last: bool,
    },
}

/// Which pictures of the stream a GIF keeps and how long each shows (ports `gif-recorder.ts`).
#[derive(Debug, Default)]
pub struct GifTimeline {
    /// The presentation time of each frame kept, in microseconds.
    taken: Vec<u64>,
    bytes: u64,
}

impl GifTimeline {
    /// A picture presented at `pts`, `raw_bytes` big as RGBA.
    pub fn offer(&mut self, pts: u64, raw_bytes: u64) -> Sample {
        let full = self.taken.len() >= GIF_MAX_FRAMES || self.bytes >= GIF_MAX_BYTES;
        let soon = self
            .taken
            .last()
            .is_some_and(|last| pts.saturating_sub(*last) < GIF_INTERVAL_US);
        if full || soon {
            return Sample::Skip;
        }
        self.taken.push(pts);
        self.bytes += raw_bytes;
        Sample::Take {
            last: self.taken.len() >= GIF_MAX_FRAMES || self.bytes >= GIF_MAX_BYTES,
        }
    }

    /// How long each frame kept shows, in milliseconds: until the next one (at least 20 ms),
    /// and the last one 100 ms.
    pub fn delays_ms(&self) -> Vec<u64> {
        let mut delays: Vec<u64> = self
            .taken
            .windows(2)
            .map(|pair| ((pair[1] - pair[0]) / 1000).max(GIF_MIN_DELAY_MS))
            .collect();
        if !self.taken.is_empty() {
            delays.push(GIF_LAST_DELAY_MS);
        }
        delays
    }
}

/// What a file holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Saved {
    Screenshot,
    Video,
    Gif,
}

impl Saved {
    /// Its file extension.
    pub fn extension(self) -> &'static str {
        match self {
            Self::Screenshot => "png",
            Self::Video => "mp4",
            Self::Gif => "gif",
        }
    }

    /// The name the save dialog proposes, from a [`stamp`].
    pub fn file_name(self, stamp: &str) -> String {
        let prefix = match self {
            Self::Screenshot => "captura",
            Self::Video | Self::Gif => "grabacion",
        };
        format!("{prefix}_{stamp}.{}", self.extension())
    }
}

/// `YYYY-MM-DD_HH-mm-ss` of the instant `unix_seconds`, `utc_offset` seconds east of UTC.
pub fn stamp(unix_seconds: i64, utc_offset: i64) -> String {
    let local = unix_seconds + utc_offset;
    let (days, seconds) = (local.div_euclid(86_400), local.rem_euclid(86_400));
    let (year, month, day) = civil_date(days);
    format!(
        "{year:04}-{month:02}-{day:02}_{:02}-{:02}-{:02}",
        seconds / 3600,
        seconds / 60 % 60,
        seconds % 60
    )
}

/// The stamp of now, `utc_offset` seconds east of UTC.
pub fn stamp_now(utc_offset: i64) -> String {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs() as i64);
    stamp(now, utc_offset)
}

/// The Gregorian date `days` after 1970-01-01 (Howard Hinnant's `civil_from_days`).
fn civil_date(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let day_of_era = z.rem_euclid(146_097);
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let shifted_month = (5 * day_of_year + 2) / 153;
    let day = (day_of_year - (153 * shifted_month + 2) / 5 + 1) as u32;
    let month = if shifted_month < 10 {
        shifted_month + 3
    } else {
        shifted_month - 9
    } as u32;
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    (year, month, day)
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOV_30_2026_AT_15_04_05_UTC: i64 = 1_796_051_045;
    const LEAP_DAY_2024_UTC: i64 = 1_709_164_800;
    const MANAGUA: i64 = -6 * 3600;
    const TOKYO: i64 = 9 * 3600;

    #[test]
    fn stamps_read_as_the_local_date_and_time() {
        assert_eq!(stamp(0, 0), "1970-01-01_00-00-00");
        let instant = NOV_30_2026_AT_15_04_05_UTC;
        assert_eq!(stamp(instant, 0), "2026-11-30_15-04-05");
        assert_eq!(stamp(instant, MANAGUA), "2026-11-30_09-04-05");
        assert_eq!(stamp(instant, TOKYO), "2026-12-01_00-04-05");
        assert_eq!(stamp(LEAP_DAY_2024_UTC, 0), "2024-02-29_00-00-00");
    }

    #[test]
    fn a_segment_starts_at_a_keyframe_of_the_newest_configuration() {
        let mut segment = Segment::new(100);
        assert_eq!(segment.frame(10, true), Step::Skip, "no configuration yet");
        assert_eq!(segment.configure(b"a"), None);
        assert_eq!(segment.configure(b"b"), None, "nothing written yet");
        assert_eq!(segment.config(), Some(&b"b"[..]));
        assert_eq!(segment.frame(10, false), Step::Skip);
        assert!(!segment.started());
        assert_eq!(segment.frame(10, true), Step::Start);
        assert_eq!(segment.frame(10, false), Step::Write);
        assert_eq!(segment.frame(10, true), Step::Write);
        assert!(segment.started());
    }

    #[test]
    fn a_new_stream_ends_it_but_the_same_one_again_does_not() {
        let mut segment = Segment::new(100);
        segment.configure(b"a");
        segment.frame(10, true);
        assert_eq!(segment.configure(b"a"), None);
        assert_eq!(segment.configure(b"b"), Some(End::NewStream));
        assert_eq!(segment.frame(10, true), Step::Skip);
        assert_eq!(segment.configure(b"c"), None);
    }

    #[test]
    fn the_limit_ends_it_before_the_frame_that_would_pass_it() {
        let mut segment = Segment::new(25);
        segment.configure(b"a");
        assert_eq!(segment.frame(10, true), Step::Start);
        assert_eq!(segment.frame(15, false), Step::Write);
        assert_eq!(segment.frame(1, false), Step::End(End::Limit));
        assert_eq!(segment.frame(1, false), Step::Skip);
        assert_eq!(segment.end(End::Stopped), None, "the first reason counts");
    }

    #[test]
    fn gif_frames_fit_480_pixels_and_are_never_upscaled() {
        assert_eq!(fit_within(896, 1920, GIF_MAX_EDGE), (224, 480));
        assert_eq!(fit_within(1920, 1080, GIF_MAX_EDGE), (480, 270));
        assert_eq!(fit_within(320, 240, GIF_MAX_EDGE), (320, 240));
        assert_eq!(fit_within(10_000, 1, GIF_MAX_EDGE), (480, 1));
        assert_eq!(fit_within(0, 0, GIF_MAX_EDGE), (0, 0));
    }

    #[test]
    fn a_gif_keeps_a_picture_every_100_ms_and_shows_each_for_as_long_as_it_lasted() {
        let mut timeline = GifTimeline::default();
        let take = Sample::Take { last: false };
        assert_eq!(timeline.offer(1_000_000, 1), take);
        assert_eq!(timeline.offer(1_050_000, 1), Sample::Skip);
        assert_eq!(timeline.offer(1_100_000, 1), take);
        assert_eq!(timeline.offer(1_350_000, 1), take);
        assert_eq!(timeline.delays_ms(), [100, 250, 100]);
        assert_eq!(GifTimeline::default().delays_ms(), Vec::<u64>::new());
    }

    #[test]
    fn a_gif_is_full_at_300_frames_or_96_mib() {
        let mut timeline = GifTimeline::default();
        for index in 0..GIF_MAX_FRAMES as u64 - 1 {
            assert_eq!(
                timeline.offer(index * 100_000, 1),
                Sample::Take { last: false }
            );
        }
        let last = GIF_MAX_FRAMES as u64 * 100_000;
        assert_eq!(timeline.offer(last, 1), Sample::Take { last: true });
        assert_eq!(timeline.offer(last + 100_000, 1), Sample::Skip);

        let mut big = GifTimeline::default();
        assert_eq!(
            big.offer(0, GIF_MAX_BYTES / 2),
            Sample::Take { last: false }
        );
        assert_eq!(
            big.offer(100_000, GIF_MAX_BYTES / 2),
            Sample::Take { last: true }
        );
    }

    #[test]
    fn names_say_what_they_hold() {
        let stamp = "2026-11-30_09-04-05";
        assert_eq!(
            Saved::Screenshot.file_name(stamp),
            "captura_2026-11-30_09-04-05.png"
        );
        assert_eq!(
            Saved::Video.file_name(stamp),
            "grabacion_2026-11-30_09-04-05.mp4"
        );
        assert_eq!(
            Saved::Gif.file_name(stamp),
            "grabacion_2026-11-30_09-04-05.gif"
        );
    }
}
