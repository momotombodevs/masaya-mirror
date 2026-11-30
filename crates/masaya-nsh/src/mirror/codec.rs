//! H.264 and H.265 from scrcpy (Annex-B: NAL units after `00 00 01` / `00 00 00 01` start codes)
//! into what VideoToolbox and `AVSampleBufferDisplayLayer` take: the parameter sets for the format
//! description (SPS and PPS; VPS, SPS and PPS for H.265), and each frame with every NAL unit after
//! its length as a 4-byte big-endian number (AVCC / HVCC).
//!
//! The codec comes from the video socket's header, never from the bytes. The bytes inside a NAL
//! unit, emulation-prevention bytes included, are copied as they are. Malformed input is an
//! error, never a panic: it comes from the phone.

use masaya_core::scrcpy::VideoCodecId;
use thiserror::Error;

pub const H264_NAL_SPS: u8 = 7;
pub const H264_NAL_PPS: u8 = 8;
pub const H264_NAL_AUD: u8 = 9;
pub const H265_NAL_VPS: u8 = 32;
pub const H265_NAL_SPS: u8 = 33;
pub const H265_NAL_PPS: u8 = 34;
pub const H265_NAL_AUD: u8 = 35;

/// An H.264 SPS shorter than this lacks the profile, constraints and level the format needs.
const MIN_H264_SPS_LEN: usize = 4;
/// An H.265 SPS shorter than this lacks its `profile_tier_level`: the 2-byte header, 4 bits of
/// ids and counts, then 12 bytes.
const MIN_H265_SPS_LEN: usize = 15;

/// A video codec the mirror decodes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Codec {
    H264,
    H265,
}

impl Codec {
    /// The codec the stream's header names, `None` for one the mirror cannot decode (AV1).
    pub fn from_stream(id: VideoCodecId) -> Option<Self> {
        match id {
            VideoCodecId::H264 => Some(Self::H264),
            VideoCodecId::H265 => Some(Self::H265),
            VideoCodecId::Av1 => None,
        }
    }

    /// `nal_unit_type` of `unit`: the low five bits of H.264's 1-byte header, bits 1 to 6 of
    /// H.265's 2-byte one. `None` for a unit shorter than its header.
    pub fn nal_type(self, unit: &[u8]) -> Option<u8> {
        match self {
            Self::H264 => unit.first().map(|header| header & 0x1f),
            Self::H265 => (unit.len() >= 2).then(|| (unit[0] >> 1) & 0x3f),
        }
    }

    /// Units a frame carries that the format description already holds, or that only mark
    /// where a frame starts.
    fn is_out_of_band(self, nal_type: u8) -> bool {
        match self {
            Self::H264 => matches!(nal_type, H264_NAL_SPS | H264_NAL_PPS | H264_NAL_AUD),
            Self::H265 => (H265_NAL_VPS..=H265_NAL_AUD).contains(&nal_type),
        }
    }
}

/// A stream's codec configuration packet (Annex-B), with the codec of the stream it describes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CodecConfig {
    pub codec: Codec,
    pub data: Vec<u8>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum CodecError {
    #[error("no start code in the packet")]
    NoStartCode,
    #[error("the packet has no NAL unit to decode")]
    Empty,
    #[error("the codec configuration has no VPS")]
    MissingVps,
    #[error("the codec configuration has no SPS")]
    MissingSps,
    #[error("the codec configuration has no PPS")]
    MissingPps,
    #[error("the SPS is truncated")]
    TruncatedSps,
    #[error("a NAL unit is larger than 4 GiB")]
    TooLarge,
}

/// The NAL units of an Annex-B stream, without their start codes or the zero bytes that pad
/// them. Bytes before the first start code are ignored; empty units are skipped.
pub fn split_annexb(data: &[u8]) -> Result<Vec<&[u8]>, CodecError> {
    let mut starts = Vec::new();
    let mut i = 0;
    while i + 3 <= data.len() {
        if data[i] == 0 && data[i + 1] == 0 && data[i + 2] == 1 {
            starts.push(i);
            i += 3;
        } else {
            i += 1;
        }
    }
    if starts.is_empty() {
        return Err(CodecError::NoStartCode);
    }

    let mut units = Vec::with_capacity(starts.len());
    for (index, &start) in starts.iter().enumerate() {
        let begin = start + 3;
        let end = starts.get(index + 1).copied().unwrap_or(data.len());
        // A 4-byte start code's leading zero and trailing_zero_8bits end up here: drop them.
        let unit = trim_trailing_zeros(&data[begin..end]);
        if !unit.is_empty() {
            units.push(unit);
        }
    }
    Ok(units)
}

fn trim_trailing_zeros(unit: &[u8]) -> &[u8] {
    let len = unit
        .iter()
        .rposition(|&byte| byte != 0)
        .map_or(0, |last| last + 1);
    &unit[..len]
}

/// The parameter sets of a stream, from scrcpy's codec configuration packet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ParameterSets {
    H264 {
        sps: Vec<u8>,
        pps: Vec<u8>,
    },
    H265 {
        vps: Vec<u8>,
        sps: Vec<u8>,
        pps: Vec<u8>,
    },
}

impl ParameterSets {
    /// The first parameter set of each kind in the configuration packet.
    pub fn from_config(config: &CodecConfig) -> Result<Self, CodecError> {
        let codec = config.codec;
        let units = split_annexb(&config.data)?;
        let find = |kind, missing| {
            units
                .iter()
                .find(|unit| codec.nal_type(unit) == Some(kind))
                .map(|unit| unit.to_vec())
                .ok_or(missing)
        };
        match codec {
            Codec::H264 => {
                let sps = find(H264_NAL_SPS, CodecError::MissingSps)?;
                if sps.len() < MIN_H264_SPS_LEN {
                    return Err(CodecError::TruncatedSps);
                }
                let pps = find(H264_NAL_PPS, CodecError::MissingPps)?;
                Ok(Self::H264 { sps, pps })
            }
            Codec::H265 => {
                let vps = find(H265_NAL_VPS, CodecError::MissingVps)?;
                let sps = find(H265_NAL_SPS, CodecError::MissingSps)?;
                if sps.len() < MIN_H265_SPS_LEN {
                    return Err(CodecError::TruncatedSps);
                }
                let pps = find(H265_NAL_PPS, CodecError::MissingPps)?;
                Ok(Self::H265 { vps, sps, pps })
            }
        }
    }

    /// The sets in the order CoreMedia takes them, none empty.
    pub fn units(&self) -> Vec<&[u8]> {
        match self {
            Self::H264 { sps, pps } => vec![sps, pps],
            Self::H265 { vps, sps, pps } => vec![vps, sps, pps],
        }
    }
}

/// Writes the frame in `annexb` to `out` (cleared first, so one buffer serves every frame) with
/// each NAL unit after its length. Access unit delimiters and repeated parameter sets are
/// dropped: the format description already carries the parameter sets, and a new configuration
/// packet replaces it.
pub fn to_length_prefixed(
    codec: Codec,
    annexb: &[u8],
    out: &mut Vec<u8>,
) -> Result<(), CodecError> {
    out.clear();
    for unit in split_annexb(annexb)? {
        if codec
            .nal_type(unit)
            .is_some_and(|kind| codec.is_out_of_band(kind))
        {
            continue;
        }
        let len = u32::try_from(unit.len()).map_err(|_| CodecError::TooLarge)?;
        out.extend_from_slice(&len.to_be_bytes());
        out.extend_from_slice(unit);
    }
    if out.is_empty() {
        return Err(CodecError::Empty);
    }
    Ok(())
}

/// Whether this Mac decodes H.265 in hardware, so the phone may be asked for it.
#[cfg(target_os = "macos")]
pub use crate::macos::sample::hevc_supported;

/// Whether this Mac decodes H.265 in hardware: never off macOS.
#[cfg(not(target_os = "macos"))]
pub fn hevc_supported() -> bool {
    false
}

#[cfg(test)]
pub(crate) mod fixtures {
    use super::{Codec, CodecConfig, split_annexb};

    /// ffmpeg's `testsrc` at 64×64 through x265 (Main, 4:2:0, no B-frames): VPS, SPS, PPS, an
    /// IDR and two P-frames, one NAL unit each.
    pub const HEVC_64: &[u8] = include_bytes!("../../tests/fixtures/testsrc-64x64.h265");

    /// The fixture's NAL units, in order.
    pub fn hevc_units() -> Vec<&'static [u8]> {
        split_annexb(HEVC_64).expect("the fixture is Annex-B")
    }

    /// The fixture's frames (IDR, P, P), each as the Annex-B packet scrcpy sends.
    pub fn hevc_frames() -> Vec<Vec<u8>> {
        hevc_units()[3..]
            .iter()
            .map(|unit| annexb(&[unit]))
            .collect()
    }

    /// The fixture's configuration packet: VPS, SPS and PPS.
    pub fn hevc_config() -> CodecConfig {
        CodecConfig {
            codec: Codec::H265,
            data: annexb(&hevc_units()[..3]),
        }
    }

    pub fn annexb(units: &[&[u8]]) -> Vec<u8> {
        let mut out = Vec::new();
        for unit in units {
            out.extend_from_slice(&[0, 0, 0, 1]);
            out.extend_from_slice(unit);
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::fixtures::{HEVC_64, hevc_config, hevc_units};
    use super::*;

    const SPS: &[u8] = &[0x67, 0x42, 0xc0, 0x1f, 0xda, 0x01];
    const PPS: &[u8] = &[0x68, 0xce, 0x3c, 0x80];
    const IDR: &[u8] = &[0x65, 0x88, 0x84, 0x00, 0x00, 0x03, 0x01, 0x21];
    const AUD: &[u8] = &[0x09, 0xf0];
    const HEVC_AUD: &[u8] = &[0x46, 0x01, 0x10];

    fn annexb(units: &[&[u8]], four_byte: bool) -> Vec<u8> {
        let mut out = Vec::new();
        for unit in units {
            if four_byte {
                out.push(0);
            }
            out.extend_from_slice(&[0, 0, 1]);
            out.extend_from_slice(unit);
        }
        out
    }

    fn h264(units: &[&[u8]]) -> CodecConfig {
        CodecConfig {
            codec: Codec::H264,
            data: annexb(units, true),
        }
    }

    fn h265(units: &[&[u8]]) -> CodecConfig {
        CodecConfig {
            codec: Codec::H265,
            data: annexb(units, true),
        }
    }

    #[test]
    fn splits_three_and_four_byte_start_codes() {
        for four_byte in [false, true] {
            let data = annexb(&[SPS, PPS, IDR], four_byte);
            assert_eq!(split_annexb(&data).unwrap(), vec![SPS, PPS, IDR]);
        }
        let mut mixed = annexb(&[SPS], true);
        mixed.extend(annexb(&[PPS], false));
        assert_eq!(split_annexb(&mixed).unwrap(), vec![SPS, PPS]);
    }

    #[test]
    fn drops_trailing_zero_bytes_and_empty_units() {
        let mut data = annexb(&[SPS], true);
        data.extend_from_slice(&[0, 0, 0]);
        data.extend(annexb(&[PPS], true));
        data.extend_from_slice(&[0, 0, 1, 0, 0, 1]);
        data.extend_from_slice(&[0, 0]);
        assert_eq!(split_annexb(&data).unwrap(), vec![SPS, PPS]);
    }

    #[test]
    fn keeps_emulation_prevention_bytes() {
        // `00 00 03 01` inside the IDR is not a start code and stays as it is.
        let data = annexb(&[IDR], true);
        assert_eq!(split_annexb(&data).unwrap(), vec![IDR]);
    }

    #[test]
    fn input_without_a_start_code_is_an_error() {
        assert_eq!(split_annexb(&[]), Err(CodecError::NoStartCode));
        assert_eq!(split_annexb(&[0, 0]), Err(CodecError::NoStartCode));
        assert_eq!(split_annexb(&[0x65, 1, 2, 3]), Err(CodecError::NoStartCode));
    }

    #[test]
    fn reads_the_nal_type_of_each_codec() {
        assert_eq!(Codec::H264.nal_type(SPS), Some(H264_NAL_SPS));
        assert_eq!(Codec::H264.nal_type(PPS), Some(H264_NAL_PPS));
        assert_eq!(Codec::H264.nal_type(IDR), Some(5));
        assert_eq!(Codec::H264.nal_type(&[]), None);

        let kinds: Vec<_> = hevc_units()
            .iter()
            .map(|unit| Codec::H265.nal_type(unit))
            .collect();
        let (idr_n_lp, trail_r) = (Some(20), Some(1));
        assert_eq!(
            kinds,
            [
                Some(H265_NAL_VPS),
                Some(H265_NAL_SPS),
                Some(H265_NAL_PPS),
                idr_n_lp,
                trail_r,
                trail_r
            ]
        );
        assert_eq!(Codec::H265.nal_type(HEVC_AUD), Some(H265_NAL_AUD));
        assert_eq!(Codec::H265.nal_type(&[0x40]), None);
    }

    #[test]
    fn the_codec_comes_from_the_streams_header() {
        assert_eq!(Codec::from_stream(VideoCodecId::H264), Some(Codec::H264));
        assert_eq!(Codec::from_stream(VideoCodecId::H265), Some(Codec::H265));
        assert_eq!(Codec::from_stream(VideoCodecId::Av1), None);
    }

    #[test]
    fn h264_parameter_sets_come_from_the_config_packet() {
        assert_eq!(
            ParameterSets::from_config(&h264(&[SPS, PPS])).unwrap(),
            ParameterSets::H264 {
                sps: SPS.to_vec(),
                pps: PPS.to_vec()
            }
        );
    }

    #[test]
    fn an_h264_config_without_sps_or_pps_or_with_a_short_sps_is_an_error() {
        let parse = |config: CodecConfig| ParameterSets::from_config(&config);
        assert_eq!(parse(h264(&[PPS])), Err(CodecError::MissingSps));
        assert_eq!(parse(h264(&[SPS])), Err(CodecError::MissingPps));
        assert_eq!(
            parse(h264(&[&[0x67, 0x42], PPS])),
            Err(CodecError::TruncatedSps)
        );
        assert_eq!(parse(h264(&[])), Err(CodecError::NoStartCode));
    }

    #[test]
    fn h265_parameter_sets_come_from_a_real_config_packet_in_coremedias_order() {
        let units = hevc_units();
        let sets = ParameterSets::from_config(&hevc_config()).unwrap();
        assert_eq!(
            sets,
            ParameterSets::H265 {
                vps: units[0].to_vec(),
                sps: units[1].to_vec(),
                pps: units[2].to_vec(),
            }
        );
        assert_eq!(sets.units(), &units[..3]);
    }

    #[test]
    fn an_h265_config_missing_a_set_or_with_a_short_sps_is_an_error() {
        let units = hevc_units();
        let (vps, sps, pps) = (units[0], units[1], units[2]);
        let parse = |config: CodecConfig| ParameterSets::from_config(&config);
        assert_eq!(parse(h265(&[sps, pps])), Err(CodecError::MissingVps));
        assert_eq!(parse(h265(&[vps, pps])), Err(CodecError::MissingSps));
        assert_eq!(parse(h265(&[vps, sps])), Err(CodecError::MissingPps));
        assert_eq!(
            parse(h265(&[vps, &sps[..MIN_H265_SPS_LEN - 1], pps])),
            Err(CodecError::TruncatedSps)
        );
        let h264_sets_read_as_h265 = h265(&[SPS, PPS]);
        assert_eq!(parse(h264_sets_read_as_h265), Err(CodecError::MissingVps));
        assert_eq!(parse(h265(&[])), Err(CodecError::NoStartCode));
    }

    #[test]
    fn truncated_or_garbled_h265_never_panics() {
        for end in 0..=HEVC_64.len() {
            let config = CodecConfig {
                codec: Codec::H265,
                data: HEVC_64[..end].to_vec(),
            };
            let _ = ParameterSets::from_config(&config);
            let _ = to_length_prefixed(Codec::H265, &HEVC_64[..end], &mut Vec::new());
        }
        let one_byte_units = annexb(&[&[0x40], &[0x42], &[0x44]], true);
        let config = CodecConfig {
            codec: Codec::H265,
            data: one_byte_units.clone(),
        };
        assert_eq!(
            ParameterSets::from_config(&config),
            Err(CodecError::MissingVps)
        );
        let mut out = Vec::new();
        to_length_prefixed(Codec::H265, &one_byte_units, &mut out).unwrap();
        assert_eq!(out.len(), 3 * 5);
    }

    #[test]
    fn avcc_prefixes_each_unit_with_its_length() {
        let slice: &[u8] = &[0x41, 0x9a, 0x00];
        let mut out = vec![0xff; 3]; // a reused buffer is cleared
        to_length_prefixed(Codec::H264, &annexb(&[IDR, slice], true), &mut out).unwrap();
        let mut expected = vec![0, 0, 0, IDR.len() as u8];
        expected.extend_from_slice(IDR);
        // The slice's trailing zero is padding, so it is trimmed.
        expected.extend_from_slice(&[0, 0, 0, 2, 0x41, 0x9a]);
        assert_eq!(out, expected);
    }

    #[test]
    fn avcc_drops_delimiters_and_parameter_sets() {
        let mut out = Vec::new();
        to_length_prefixed(Codec::H264, &annexb(&[AUD, SPS, PPS, IDR], false), &mut out).unwrap();
        let mut expected = vec![0, 0, 0, IDR.len() as u8];
        expected.extend_from_slice(IDR);
        assert_eq!(out, expected);
    }

    #[test]
    fn hvcc_keeps_the_slices_and_drops_delimiters_and_parameter_sets() {
        let units = hevc_units();
        let idr = units[3];
        let mut packet = annexb(&[HEVC_AUD], true);
        packet.extend_from_slice(HEVC_64);
        let mut out = Vec::new();
        to_length_prefixed(Codec::H265, &packet, &mut out).unwrap();
        let mut expected = Vec::new();
        for slice in [idr, units[4], units[5]] {
            expected.extend_from_slice(&(slice.len() as u32).to_be_bytes());
            expected.extend_from_slice(slice);
        }
        assert_eq!(out, expected);
    }

    #[test]
    fn nothing_to_decode_is_an_error() {
        let mut out = Vec::new();
        assert_eq!(
            to_length_prefixed(Codec::H264, &[], &mut out),
            Err(CodecError::NoStartCode)
        );
        assert_eq!(
            to_length_prefixed(Codec::H264, &annexb(&[AUD], true), &mut out),
            Err(CodecError::Empty)
        );
        assert_eq!(
            to_length_prefixed(Codec::H264, &[0, 0, 0, 1], &mut out),
            Err(CodecError::Empty)
        );
        let config = hevc_config();
        assert_eq!(
            to_length_prefixed(Codec::H265, &config.data, &mut out),
            Err(CodecError::Empty)
        );
    }
}
