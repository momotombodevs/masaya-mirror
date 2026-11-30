//! The choices the settings panel offers, as plain values: the quality presets and the lists of
//! sizes and bit rates. Ports `quality.ts` from the removed Electron app.

use crate::settings::MirrorSettings;

/// A named pair of maximum size and bit rate.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QualityPreset {
    Balanced,
    High,
    Maximum,
}

impl QualityPreset {
    pub const ALL: [QualityPreset; 3] = [Self::Balanced, Self::High, Self::Maximum];

    /// Its maximum size in pixels and its bit rate in bits per second.
    pub fn values(self) -> (u32, u32) {
        match self {
            Self::Balanced => (1280, 8_000_000),
            Self::High => (1920, 16_000_000),
            Self::Maximum => (2560, 32_000_000),
        }
    }

    /// The preset `mirror` matches exactly, if any: a size or rate picked by hand matches none.
    pub fn of(mirror: &MirrorSettings) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|preset| preset.values() == (mirror.max_size, mirror.video_bit_rate))
    }
}

pub const MAX_SIZES: [u32; 6] = [720, 1024, 1280, 1920, 2560, 3840];
pub const BIT_RATES_MBPS: [u32; 6] = [2, 4, 8, 16, 32, 48];

/// `choices`, with `current` added in order when it is not one of them (a value saved by hand or
/// by an older version), so the select always shows what is in use.
pub fn with_current(choices: &[u32], current: u32) -> Vec<u32> {
    let mut all = choices.to_vec();
    if !all.contains(&current) {
        all.push(current);
        all.sort_unstable();
    }
    all
}

/// The bit rates to offer, in bits per second.
pub fn bit_rates(current: u32) -> Vec<u32> {
    let listed: Vec<u32> = BIT_RATES_MBPS.iter().map(|mbps| mbps * 1_000_000).collect();
    with_current(&listed, current)
}

/// "16 Mbps", or "2.5 Mbps" for a rate that is not a whole number of megabits.
pub fn bit_rate_label(bits_per_second: u32) -> String {
    if bits_per_second.is_multiple_of(1_000_000) {
        format!("{} Mbps", bits_per_second / 1_000_000)
    } else {
        format!("{:.1} Mbps", f64::from(bits_per_second) / 1_000_000.0)
    }
}

pub fn size_label(pixels: u32) -> String {
    format!("{pixels} px")
}

#[cfg(test)]
mod tests {
    use super::*;
    use masaya_core::scrcpy::VideoCodec;

    fn mirror(max_size: u32, video_bit_rate: u32) -> MirrorSettings {
        MirrorSettings {
            max_size,
            video_bit_rate,
            video_codec: VideoCodec::H264,
        }
    }

    #[test]
    fn a_preset_matches_only_its_exact_pair() {
        assert_eq!(
            QualityPreset::of(&mirror(1920, 16_000_000)),
            Some(QualityPreset::High)
        );
        assert_eq!(
            QualityPreset::of(&mirror(1280, 8_000_000)),
            Some(QualityPreset::Balanced)
        );
        assert_eq!(QualityPreset::of(&mirror(1920, 8_000_000)), None);
        assert_eq!(
            QualityPreset::of(&MirrorSettings::default()),
            Some(QualityPreset::High),
            "the defaults are the high preset"
        );
    }

    #[test]
    fn an_unlisted_value_joins_the_list_in_order() {
        assert_eq!(with_current(&MAX_SIZES, 1920), MAX_SIZES);
        assert_eq!(
            with_current(&MAX_SIZES, 1600),
            [720, 1024, 1280, 1600, 1920, 2560, 3840]
        );
        assert!(bit_rates(12_000_000).contains(&12_000_000));
        assert_eq!(bit_rates(16_000_000).len(), BIT_RATES_MBPS.len());
    }

    #[test]
    fn labels_read_as_the_user_expects() {
        assert_eq!(bit_rate_label(16_000_000), "16 Mbps");
        assert_eq!(bit_rate_label(2_500_000), "2.5 Mbps");
        assert_eq!(size_label(1920), "1920 px");
    }
}
