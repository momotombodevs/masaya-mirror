//! The names of what the mirror saves (ports `capture.handlers.ts`): a screenshot is
//! `captura_<stamp>.png`, a recording `grabacion_<stamp>.mp4` or `.gif`, stamped with the local
//! date and time.

use std::time::{SystemTime, UNIX_EPOCH};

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
