//! What the mirror saves, apart from how it writes it: the names (ports `capture.handlers.ts`:
//! a screenshot is `captura_<stamp>.png`, a recording `grabacion_<stamp>.mp4` or `.gif`, stamped
//! with the local date and time) and what a recording holds ([`Segment`], [`GifTimeline`]).
//!
//! A recording holds what the phone showed from the moment record was pressed. The frames from
//! the last keyframe up to that moment are written too, because the frames after them only
//! decode from there, but they are not part of what plays.

use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// A video recording stops at this size and is saved as usual.
pub const MAX_VIDEO_BYTES: u64 = 128 * 1024 * 1024;

/// Why a recording ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum End {
    Stopped,
    /// The stream changed (the phone rotated): what was recorded is saved.
    NewStream,
    Limit,
    /// The stream ended or the window closed.
    Gone,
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

/// The phone's presentation time (microseconds) at an instant of the Mac's. A still screen
/// sends no frames, so the phone's time of a later instant (a recording's end) comes from this.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Clock {
    pub pts: u64,
    pub at: Instant,
}

impl Clock {
    pub fn pts_at(&self, when: Instant) -> u64 {
        let elapsed = when.saturating_duration_since(self.at).as_micros();
        self.pts
            .saturating_add(u64::try_from(elapsed).unwrap_or(u64::MAX))
    }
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
    pressed: Option<u64>,
    clock: Option<Clock>,
    ended_at: Option<Instant>,
}

impl Segment {
    pub fn new(max_bytes: u64) -> Self {
        Self {
            config: None,
            started: false,
            bytes: 0,
            max_bytes,
            ended: None,
            pressed: None,
            clock: None,
            ended_at: None,
        }
    }

    /// Record was pressed at `at`, while the newest frame shown was presented at `pts` (`None`:
    /// no frame yet, so everything recorded comes after the press).
    pub fn pressed(&mut self, pts: Option<u64>, at: Instant) {
        self.pressed = pts;
        if let Some(pts) = pts {
            self.clock = Some(Clock { pts, at });
        }
    }

    /// The presentation time the recording plays from, once known: the press, or the first
    /// frame written when that came later.
    pub fn plays_from(&self, first_written: u64) -> u64 {
        self.pressed
            .map_or(first_written, |pressed| pressed.max(first_written))
    }

    /// A codec configuration arrived at `at`: `Some` when it ends the recording (a different
    /// stream once frames were written). Before that, the newest configuration is the one
    /// recorded.
    pub fn configure(&mut self, config: &[u8], at: Instant) -> Option<End> {
        if self.ended.is_some() || self.config.as_deref() == Some(config) {
            return None;
        }
        if self.started {
            return self.end(End::NewStream, at);
        }
        self.config = Some(config.to_vec());
        None
    }

    /// The configuration recorded.
    pub fn config(&self) -> Option<&[u8]> {
        self.config.as_deref()
    }

    /// A frame of `len` bytes presented at `pts` arrived at `at`.
    pub fn frame(&mut self, len: usize, keyframe: bool, pts: u64, at: Instant) -> Step {
        if self.ended.is_some() || self.config.is_none() {
            return Step::Skip;
        }
        if self.bytes + len as u64 > self.max_bytes {
            return self.end(End::Limit, at).map_or(Step::Skip, Step::End);
        }
        let step = match (self.started, keyframe) {
            (false, false) => return Step::Skip,
            (false, true) => Step::Start,
            (true, _) => Step::Write,
        };
        self.started = true;
        self.bytes += len as u64;
        if self.clock.is_none() {
            self.clock = Some(Clock { pts, at });
        }
        step
    }

    /// Ends it for `why` at `at`, unless it ended already: the first reason is the one that
    /// counts.
    pub fn end(&mut self, why: End, at: Instant) -> Option<End> {
        if self.ended.is_some() {
            return None;
        }
        self.ended = Some(why);
        self.ended_at = Some(at);
        Some(why)
    }

    /// Whether it ended for `why`.
    pub fn ended(&self, why: End) -> bool {
        self.ended == Some(why)
    }

    /// Whether anything was written.
    pub fn started(&self) -> bool {
        self.started
    }

    /// The presentation time it ends at: when it ended, or `now` if it runs still.
    pub fn end_pts(&self, now: Instant) -> Option<u64> {
        self.clock
            .map(|clock| clock.pts_at(self.ended_at.unwrap_or(now)))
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
const GIF_MIN_DELAY: Duration = Duration::from_millis(20);
const GIF_LAST_DELAY: Duration = Duration::from_millis(100);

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
    /// Pictures presented before this (the backlog before the press) are not kept.
    from: Option<u64>,
    /// The presentation time of each frame kept, in microseconds.
    taken: Vec<u64>,
    bytes: u64,
}

impl GifTimeline {
    /// Keeps pictures presented at `from` and after.
    pub fn from(from: Option<u64>) -> Self {
        Self {
            from,
            ..Self::default()
        }
    }

    /// A picture presented at `pts`, `raw_bytes` big as RGBA.
    pub fn offer(&mut self, pts: u64, raw_bytes: u64) -> Sample {
        let early = self.from.is_some_and(|from| pts < from);
        let full = self.taken.len() >= GIF_MAX_FRAMES || self.bytes >= GIF_MAX_BYTES;
        let soon = self
            .taken
            .last()
            .is_some_and(|last| pts.saturating_sub(*last) < GIF_INTERVAL_US);
        if early || full || soon {
            return Sample::Skip;
        }
        self.taken.push(pts);
        self.bytes += raw_bytes;
        Sample::Take {
            last: self.taken.len() >= GIF_MAX_FRAMES || self.bytes >= GIF_MAX_BYTES,
        }
    }

    /// How long each frame kept shows: until the next one (at least 20 ms), and the last one
    /// until `end` (a presentation time; at least 100 ms), so a still screen lasts as long as
    /// it was recorded.
    pub fn delays(&self, end: Option<u64>) -> Vec<Duration> {
        let between = |from: u64, to: u64| Duration::from_micros(to.saturating_sub(from));
        let mut delays: Vec<Duration> = self
            .taken
            .windows(2)
            .map(|pair| between(pair[0], pair[1]).max(GIF_MIN_DELAY))
            .collect();
        if let Some(last) = self.taken.last() {
            let held = end.map_or(Duration::ZERO, |end| between(*last, end));
            delays.push(held.max(GIF_LAST_DELAY));
        }
        delays
    }
}

/// `name`, or `name_2`, `name_3`… before its extension: the first one `taken` says is free.
pub fn free_name(name: &str, taken: impl Fn(&str) -> bool) -> String {
    if !taken(name) {
        return name.to_owned();
    }
    let (stem, extension) = match name.rsplit_once('.') {
        Some((stem, extension)) if !stem.is_empty() => (stem, format!(".{extension}")),
        _ => (name, String::new()),
    };
    (2..)
        .map(|number| format!("{stem}_{number}{extension}"))
        .find(|candidate| !taken(candidate))
        .unwrap_or_default()
}

/// The temporary files of a screenshot preview or a recording start with these, then the
/// process id.
pub const TEMP_PREFIXES: [&str; 2] = ["masaya-capture-", "masaya-recording-"];
/// Another process's temporary file this old was left behind (the app crashed or was killed):
/// no preview or recording lasts that long.
pub const STALE_AFTER: Duration = Duration::from_secs(12 * 60 * 60);

/// Whether the temporary file `name`, last written `age` ago, was left behind by another run.
pub fn is_stale_temp(name: &str, our_pid: u32, age: Duration) -> bool {
    let Some(rest) = TEMP_PREFIXES
        .iter()
        .find_map(|prefix| name.strip_prefix(prefix))
    else {
        return false;
    };
    let pid = rest
        .split(['-', '.'])
        .next()
        .and_then(|pid| pid.parse::<u32>().ok());
    pid.is_some_and(|pid| pid != our_pid) && age >= STALE_AFTER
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

    fn ms(millis: u64) -> Duration {
        Duration::from_millis(millis)
    }

    #[test]
    fn a_segment_starts_at_a_keyframe_of_the_newest_configuration() {
        let now = Instant::now();
        let mut segment = Segment::new(100);
        let no_configuration = segment.frame(10, true, 0, now);
        assert_eq!(no_configuration, Step::Skip);
        assert_eq!(segment.configure(b"a", now), None);
        let nothing_written_yet = segment.configure(b"b", now);
        assert_eq!(nothing_written_yet, None);
        assert_eq!(segment.config(), Some(&b"b"[..]));
        assert_eq!(segment.frame(10, false, 1, now), Step::Skip);
        assert!(!segment.started());
        assert_eq!(segment.frame(10, true, 2, now), Step::Start);
        assert_eq!(segment.frame(10, false, 3, now), Step::Write);
        assert_eq!(segment.frame(10, true, 4, now), Step::Write);
        assert!(segment.started());
    }

    #[test]
    fn a_new_stream_ends_it_but_the_same_one_again_does_not() {
        let now = Instant::now();
        let mut segment = Segment::new(100);
        segment.configure(b"a", now);
        segment.frame(10, true, 0, now);
        assert_eq!(segment.configure(b"a", now), None);
        assert_eq!(segment.configure(b"b", now), Some(End::NewStream));
        assert_eq!(segment.frame(10, true, 1, now), Step::Skip);
        assert_eq!(segment.configure(b"c", now), None);
        assert!(segment.ended(End::NewStream));
    }

    #[test]
    fn the_limit_ends_it_before_the_frame_that_would_pass_it() {
        let now = Instant::now();
        let mut segment = Segment::new(25);
        segment.configure(b"a", now);
        assert_eq!(segment.frame(10, true, 0, now), Step::Start);
        assert_eq!(segment.frame(15, false, 1, now), Step::Write);
        assert_eq!(segment.frame(1, false, 2, now), Step::End(End::Limit));
        assert_eq!(segment.frame(1, false, 3, now), Step::Skip);
        let first_reason_counts = segment.end(End::Stopped, now);
        assert_eq!(first_reason_counts, None);
    }

    #[test]
    fn it_plays_from_the_press_and_lasts_as_long_as_it_ran_on_a_still_screen() {
        let pressed_at = Instant::now();
        let mut segment = Segment::new(100);
        segment.pressed(Some(5_000_000), pressed_at);
        segment.configure(b"a", pressed_at);
        segment.frame(10, true, 4_000_000, pressed_at);
        assert_eq!(segment.plays_from(4_000_000), 5_000_000);
        assert_eq!(segment.end_pts(pressed_at + ms(3000)), Some(8_000_000));
        segment.end(End::NewStream, pressed_at + ms(1000));
        assert_eq!(segment.end_pts(pressed_at + ms(3000)), Some(6_000_000));
    }

    #[test]
    fn without_a_frame_at_the_press_it_plays_from_the_first_one_written() {
        let start = Instant::now();
        let mut segment = Segment::new(100);
        segment.pressed(None, start);
        assert_eq!(segment.end_pts(start), None, "nothing written");
        segment.configure(b"a", start);
        segment.frame(10, true, 7_000_000, start + ms(500));
        assert_eq!(segment.plays_from(7_000_000), 7_000_000);
        assert_eq!(segment.end_pts(start + ms(1500)), Some(8_000_000));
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
        assert_eq!(timeline.delays(None), [ms(100), ms(250), ms(100)]);
        assert_eq!(
            timeline.delays(Some(1_400_000)),
            [ms(100), ms(250), ms(100)]
        );
        let still_until = 3_350_000;
        assert_eq!(
            timeline.delays(Some(still_until)),
            [ms(100), ms(250), ms(2000)]
        );
        assert!(GifTimeline::default().delays(Some(1)).is_empty());
    }

    #[test]
    fn a_gif_starts_at_the_picture_shown_at_the_press() {
        let mut timeline = GifTimeline::from(Some(2_000_000));
        assert_eq!(timeline.offer(1_900_000, 1), Sample::Skip);
        assert_eq!(timeline.offer(2_000_000, 1), Sample::Take { last: false });
        assert_eq!(timeline.delays(Some(2_000_000)), [ms(100)]);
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
    fn a_name_taken_gets_a_number() {
        let taken = ["clip.mp4", "clip_2.mp4", "notes"];
        let is_taken = |name: &str| taken.contains(&name);
        assert_eq!(free_name("new.mp4", is_taken), "new.mp4");
        assert_eq!(free_name("clip.mp4", is_taken), "clip_3.mp4");
        assert_eq!(free_name("notes", is_taken), "notes_2");
    }

    #[test]
    fn only_old_temporary_files_of_other_runs_are_stale() {
        let old = STALE_AFTER + Duration::from_secs(1);
        assert!(is_stale_temp("masaya-recording-41-0.mp4", 7, old));
        assert!(is_stale_temp("masaya-capture-41-3.png", 7, old));
        assert!(!is_stale_temp("masaya-recording-7-0.mp4", 7, old), "ours");
        assert!(!is_stale_temp(
            "masaya-recording-41-0.mp4",
            7,
            Duration::from_secs(60)
        ));
        assert!(!is_stale_temp("other-41-0.mp4", 7, old));
        assert!(!is_stale_temp("masaya-recording-x-0.mp4", 7, old));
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
