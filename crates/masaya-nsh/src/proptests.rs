//! Properties of the app's pure parts: the video codec repackaging, input, the clipboard sync,
//! settings on disk, what a recording keeps, the audio timeline and the log's redaction. Each
//! guards a bug that once shipped, or a rule the phone or the file format holds the app to.

use std::collections::HashSet;
use std::sync::Arc;
use std::time::{Duration, Instant};

use masaya_core::scrcpy::ControlMessage;
use masaya_core::scrcpy::control::{MAX_TEXT_BYTES, key_action, motion};
use proptest::prelude::*;
use serde_json::{Map, Value};

use crate::clipboard::{self, ClipboardSync, MacText};
use crate::input::android::{keycode, meta};
use crate::input::events::{Geometry, InputEvent, InputTranslator};
use crate::input::keys::{self, KeyAction, Modifiers};
use crate::input::mapping::{VideoSize, ViewSize, map_point};
use crate::logging::redact_home;
use crate::media::{self, End, GifTimeline, Sample, Segment, Step};
use crate::mirror::audio::{MIN_LEAD, Pcm, Timeline};
use crate::mirror::codec::{
    Codec, CodecConfig, CodecError, ParameterSets, split_annexb, to_length_prefixed,
};
use crate::mirror::gop::{self, Frame, Gop};
use crate::qr::QrModules;
use crate::settings::test_dir::TempDir;
use crate::settings::{
    CaptureAction, Language, MirrorSettings, RecordingFormat, Settings, SettingsHub,
};

fn codec() -> impl Strategy<Value = Codec> {
    prop_oneof![Just(Codec::H264), Just(Codec::H265)]
}

/// A NAL unit as an encoder writes it: emulation prevention keeps `00 00 0x` (x ≤ 3) out of
/// it, and it never ends in a zero byte.
fn nal_unit(codec: Codec, nal_type: Option<u8>) -> impl Strategy<Value = Vec<u8>> {
    proptest::collection::vec(any::<u8>(), 2..40).prop_map(move |mut unit| {
        let kind = nal_type.unwrap_or(unit[0] & 0x1f);
        match codec {
            Codec::H264 => unit[0] = (unit[0] & 0x60) | (kind & 0x1f),
            Codec::H265 => {
                let kind = nal_type.unwrap_or((unit[0] >> 1) & 0x3f);
                unit[0] = (kind & 0x3f) << 1;
                unit[1] = 1;
            }
        }
        let mut escaped = Vec::with_capacity(unit.len() + 8);
        for byte in unit {
            if escaped.len() >= 2 && escaped[escaped.len() - 2..] == [0, 0] && byte <= 3 {
                escaped.push(3);
            }
            escaped.push(byte);
        }
        if escaped.last() == Some(&0) {
            escaped.push(0x80);
        }
        escaped
    })
}

fn annexb(units: &[Vec<u8>], long_start_codes: &[bool]) -> Vec<u8> {
    let mut stream = Vec::new();
    for (unit, long) in units.iter().zip(long_start_codes.iter().cycle()) {
        if *long {
            stream.push(0);
        }
        stream.extend_from_slice(&[0, 0, 1]);
        stream.extend_from_slice(unit);
    }
    stream
}

fn length_prefixed_units(mut avcc: &[u8]) -> Vec<&[u8]> {
    let mut units = Vec::new();
    while !avcc.is_empty() {
        let len = u32::from_be_bytes(avcc[..4].try_into().unwrap()) as usize;
        units.push(&avcc[4..4 + len]);
        avcc = &avcc[4 + len..];
    }
    units
}

fn stream_units() -> impl Strategy<Value = (Codec, Vec<Vec<u8>>, Vec<bool>)> {
    codec().prop_flat_map(|codec| {
        (
            Just(codec),
            proptest::collection::vec(nal_unit(codec, None), 1..8),
            proptest::collection::vec(any::<bool>(), 1..4),
        )
    })
}

fn nal_kind(codec: Codec, unit: &[u8]) -> u8 {
    match codec {
        Codec::H264 => unit[0] & 0x1f,
        Codec::H265 => (unit[0] >> 1) & 0x3f,
    }
}

fn is_out_of_band(codec: Codec, kind: u8) -> bool {
    match codec {
        Codec::H264 => matches!(kind, 7..=9),
        Codec::H265 => (32..=35).contains(&kind),
    }
}

proptest! {
    #[test]
    fn any_bytes_repackage_or_fail_without_panicking(codec in codec(), data in proptest::collection::vec(any::<u8>(), 0..256)) {
        let _ = split_annexb(&data);
        let mut out = vec![9; 3];
        if to_length_prefixed(codec, &data, &mut out).is_ok() {
            let units = length_prefixed_units(&out);
            prop_assert!(!units.is_empty());
            prop_assert!(units.iter().all(|unit| !unit.is_empty()));
        }
        let _ = ParameterSets::from_config(&CodecConfig { codec, data });
    }

    #[test]
    fn annexb_splits_back_into_the_units_it_was_made_of((_, units, long) in stream_units()) {
        let stream = annexb(&units, &long);
        let split = split_annexb(&stream).unwrap();
        prop_assert_eq!(split, units.iter().map(Vec::as_slice).collect::<Vec<_>>());
    }

    #[test]
    fn a_frame_becomes_its_units_after_their_lengths((codec, units, long) in stream_units()) {
        let mut out = Vec::new();
        let result = to_length_prefixed(codec, &annexb(&units, &long), &mut out);
        let kept: Vec<&[u8]> = units
            .iter()
            .map(Vec::as_slice)
            .filter(|unit| !is_out_of_band(codec, nal_kind(codec, unit)))
            .collect();
        if kept.is_empty() {
            prop_assert_eq!(result, Err(CodecError::Empty));
        } else {
            prop_assert_eq!(result, Ok(()));
            prop_assert_eq!(out.len(), kept.iter().map(|unit| 4 + unit.len()).sum::<usize>());
            prop_assert_eq!(length_prefixed_units(&out), kept);
        }
    }

    #[test]
    fn a_configuration_gives_its_first_parameter_set_of_each_kind(
        (codec, sets, others, order) in codec().prop_flat_map(|codec| {
            let kinds: &[u8] = match codec { Codec::H264 => &[7, 8], Codec::H265 => &[32, 33, 34] };
            let sets: Vec<_> = kinds
                .iter()
                .map(|&kind| proptest::collection::vec(nal_unit(codec, Some(kind)), 1..3)
                    .prop_map(|mut units| {
                        for unit in &mut units {
                            unit.resize(unit.len().max(16), 0x55);
                        }
                        units
                    }))
                .collect();
            (Just(codec), sets, proptest::collection::vec(nal_unit(codec, Some(1)), 0..3), any::<prop::sample::Index>())
        }),
    ) {
        let mut units: Vec<Vec<u8>> = sets.iter().flatten().cloned().collect();
        units.extend(others);
        let rotate = order.index(units.len());
        units.rotate_left(rotate);
        let expected: Vec<&[u8]> = sets
            .iter()
            .map(|of_kind| {
                units
                    .iter()
                    .find(|unit| of_kind.contains(unit))
                    .map(Vec::as_slice)
                    .unwrap()
            })
            .collect();
        let config = CodecConfig { codec, data: annexb(&units, &[true, false]) };
        let parsed = ParameterSets::from_config(&config).unwrap();
        prop_assert_eq!(parsed.units(), expected);
    }
}

fn geometry() -> impl Strategy<Value = Geometry> {
    (
        1.0f64..3000.0,
        1.0f64..3000.0,
        1u32..=8192,
        1u32..=8192,
        any::<bool>(),
    )
        .prop_map(
            |(width, height, video_width, video_height, flipped)| Geometry {
                view: ViewSize { width, height },
                video: VideoSize {
                    width: video_width,
                    height: video_height,
                },
                flipped,
            },
        )
}

fn coordinate(extent: f64) -> impl Strategy<Value = f64> {
    prop_oneof![
        8 => (-0.3f64..1.3).prop_map(move |share| share * extent),
        1 => Just(f64::NAN),
        1 => Just(f64::INFINITY),
        1 => Just(-1.0e12),
    ]
}

proptest! {
    #[test]
    fn every_point_maps_inside_the_phone_or_within_reach(
        (geometry, x, y) in geometry().prop_flat_map(|geometry| {
            (Just(geometry), coordinate(geometry.view.width), coordinate(geometry.view.height))
        }),
        captured in any::<bool>(),
    ) {
        let Some((px, py)) = map_point((x, y), geometry.view, geometry.video, geometry.flipped, captured) else {
            prop_assert!(!captured || !x.is_finite() || !y.is_finite());
            return Ok(());
        };
        if captured {
            prop_assert!((-10_000..=10_000).contains(&px) && (-10_000..=10_000).contains(&py));
        } else {
            prop_assert!(px >= 0 && (px as u32) < geometry.video.width, "{} of {}", px, geometry.video.width);
            prop_assert!(py >= 0 && (py as u32) < geometry.video.height, "{} of {}", py, geometry.video.height);
        }
    }

    #[test]
    fn the_far_corner_of_the_video_is_the_phone_s_last_pixel(geometry in geometry(), inset in 1.0e-6f64..0.4) {
        let (view, video) = (geometry.view, geometry.video);
        let scale = (view.width / f64::from(video.width)).min(view.height / f64::from(video.height));
        let right = (view.width + f64::from(video.width) * scale) / 2.0 - inset * scale;
        let bottom = (view.height + f64::from(video.height) * scale) / 2.0 - inset * scale;
        let corner = map_point((right, bottom), view, video, true, false);
        prop_assert_eq!(corner, Some((video.width as i32 - 1, video.height as i32 - 1)));
    }

    #[test]
    fn the_centre_of_the_view_is_the_centre_of_the_phone(geometry in geometry()) {
        let centre = (geometry.view.width / 2.0, geometry.view.height / 2.0);
        let (px, py) = map_point(centre, geometry.view, geometry.video, geometry.flipped, false).unwrap();
        prop_assert!((i64::from(px) - i64::from(geometry.video.width / 2)).abs() <= 1);
        prop_assert!((i64::from(py) - i64::from(geometry.video.height / 2)).abs() <= 1);
    }
}

fn characters() -> impl Strategy<Value = String> {
    prop_oneof![
        Just(String::new()),
        Just("a".to_owned()),
        Just("V".to_owned()),
        Just("é".to_owned()),
        Just("€".to_owned()),
        Just("@".to_owned()),
        Just("\r".to_owned()),
        Just("\u{1b}".to_owned()),
        Just("\u{F702}".to_owned()),
        Just("ab".to_owned()),
        any::<char>().prop_map(String::from),
    ]
}

fn flags() -> impl Strategy<Value = u64> {
    (any::<[bool; 4]>(), any::<u64>(), any::<bool>()).prop_map(|(bits, noise, noisy)| {
        let mut flags = if noisy { noise } else { 0 };
        for (index, on) in bits.into_iter().enumerate() {
            if on {
                flags |= 1 << (17 + index);
            }
        }
        flags
    })
}

#[derive(Debug, Clone)]
enum InputStep {
    Event(InputEvent),
    Blur,
}

fn input_step(geometry: Geometry) -> impl Strategy<Value = InputStep> {
    let point = move || {
        (
            coordinate(geometry.view.width),
            coordinate(geometry.view.height),
        )
    };
    prop_oneof![
        3 => point().prop_map(|(x, y)| InputStep::Event(InputEvent::MouseDown { x, y })),
        4 => point().prop_map(|(x, y)| InputStep::Event(InputEvent::MouseDragged { x, y })),
        3 => point().prop_map(|(x, y)| InputStep::Event(InputEvent::MouseUp { x, y })),
        1 => Just(InputStep::Event(InputEvent::RightMouseDown)),
        1 => Just(InputStep::Event(InputEvent::OtherMouseDown)),
        2 => (point(), any::<f64>(), any::<f64>(), any::<bool>()).prop_map(|((x, y), delta_x, delta_y, precise)| {
            InputStep::Event(InputEvent::Scroll { x, y, delta_x, delta_y, precise })
        }),
        4 => (any::<bool>(), any::<bool>(), 0u16..0x80, characters(), flags()).prop_map(
            |(down, repeat, key_code, characters, flags)| {
                InputStep::Event(InputEvent::Key { down, repeat, key_code, characters, flags })
            },
        ),
        2 => ".{0,200}".prop_map(|text| InputStep::Event(InputEvent::Text(text))),
        1 => Just(InputStep::Blur),
    ]
}

proptest! {
    #[test]
    fn input_never_leaves_a_finger_or_a_key_down(
        (geometry, steps) in geometry().prop_flat_map(|geometry| {
            (Just(geometry), proptest::collection::vec(input_step(geometry), 0..40))
        }),
    ) {
        let mut translator = InputTranslator::default();
        let mut sent = Vec::new();
        for step in steps.iter().chain([&InputStep::Blur]) {
            let messages = match step {
                InputStep::Event(event) => translator.translate(event, geometry),
                InputStep::Blur => translator.release_all(),
            };
            sent.extend(messages);
        }
        let mut finger_down = false;
        let mut keys_down = HashSet::new();
        for message in &sent {
            prop_assert_eq!(message.validate(), Ok(()), "{:?}", message);
            match message {
                ControlMessage::Touch { action, .. } => {
                    prop_assert!(*action == motion::DOWN || finger_down, "{:?} before a press", message);
                    finger_down = *action != motion::UP;
                }
                ControlMessage::Key { action, key_code, .. } if *action == key_action::DOWN => {
                    keys_down.insert(*key_code);
                }
                ControlMessage::Key { key_code, .. } => {
                    keys_down.remove(key_code);
                }
                _ => {}
            }
        }
        prop_assert!(!finger_down, "a finger stays down");
        prop_assert!(keys_down.is_empty(), "keys stay down: {:?}", keys_down);
    }

    #[test]
    fn composed_text_goes_whole_in_pieces_scrcpy_takes(text in proptest::collection::vec(any::<char>(), 0..400).prop_map(String::from_iter)) {
        let messages = InputTranslator::default().translate(&InputEvent::Text(text.clone()), Geometry::none());
        let mut joined = String::new();
        for message in &messages {
            prop_assert_eq!(message.validate(), Ok(()));
            let ControlMessage::Text { text } = message else { panic!("{message:?}") };
            prop_assert!(text.len() <= MAX_TEXT_BYTES);
            joined.push_str(text);
        }
        prop_assert_eq!(joined, text);
    }

    #[test]
    fn a_key_is_printable_text_or_a_key_code_the_core_accepts(key_code in prop_oneof![0u16..0x80, any::<u16>()], characters in characters(), flags in flags()) {
        let modifiers = Modifiers::from_flags(flags);
        let printable = characters.chars().count() == 1
            && characters.chars().all(|c| !c.is_control() && !('\u{F700}'..='\u{F8FF}').contains(&c));
        let resolved = keys::resolve(key_code, &characters, modifiers);
        if printable && !modifiers.control && !modifiers.command {
            prop_assert_eq!(&resolved, &Some(KeyAction::Text(characters.clone())));
        }
        match resolved {
            Some(KeyAction::Text(text)) => {
                prop_assert!(printable && !modifiers.control && !modifiers.command);
                prop_assert_eq!(&text, &characters);
                prop_assert_eq!(ControlMessage::Text { text }.validate(), Ok(()));
            }
            Some(KeyAction::KeyCode { key_code, meta_state }) => {
                prop_assert!(!characters.is_empty());
                prop_assert!(!printable || modifiers.control || modifiers.command);
                let message = ControlMessage::Key { action: key_action::DOWN, key_code, repeat: 0, meta_state };
                prop_assert_eq!(message.validate(), Ok(()));
            }
            None => prop_assert!(characters.is_empty() || keys::android_keycode(key_code).is_none()),
        }
    }

    #[test]
    fn only_command_v_alone_is_taken_before_the_menu(unmodified in characters(), flags in flags()) {
        let modifiers = Modifiers::from_flags(flags);
        let expected = modifiers.command && !modifiers.control && !modifiers.option
            && (unmodified == "v" || unmodified == "V");
        prop_assert_eq!(keys::is_command_paste(&unmodified, flags), expected);
    }
}

fn clipboard_text() -> impl Strategy<Value = String> {
    prop_oneof![Just(String::new()), "[a-c]{1,2}", ".{1,20}"]
}

#[derive(Debug, Clone)]
enum ClipboardEvent {
    Phone(String),
    Mac(String),
    Paste(String),
    Forget,
}

fn v_key(action: u8, meta_state: u32) -> ControlMessage {
    ControlMessage::Key {
        action,
        key_code: keycode::V,
        repeat: 0,
        meta_state,
    }
}

proptest! {
    #[test]
    fn a_clipboard_text_never_bounces_back(copies in proptest::collection::vec(
        prop_oneof![
            clipboard_text().prop_map(ClipboardEvent::Phone),
            clipboard_text().prop_map(ClipboardEvent::Mac),
            clipboard_text().prop_map(ClipboardEvent::Paste),
            Just(ClipboardEvent::Forget),
        ],
        0..20,
    )) {
        let mut sync = ClipboardSync::default();
        for copy in copies {
            match copy {
                ClipboardEvent::Phone(text) => {
                    if sync.phone_copied(text.clone()).is_some() {
                        prop_assert_eq!(sync.mac_copied(text), None);
                    }
                }
                ClipboardEvent::Mac(text) => {
                    if sync.mac_copied(text.clone()).is_some() {
                        prop_assert_eq!(sync.phone_copied(text), None);
                    }
                }
                ClipboardEvent::Paste(text) => {
                    let message = sync.paste_on_phone(text.clone());
                    prop_assert_eq!(message.is_some(), !text.is_empty());
                    if let Some(message) = message {
                        prop_assert_eq!(message.encode().map(|_| ()), Ok(()));
                        prop_assert_eq!(sync.phone_copied(text), None);
                    }
                }
                ClipboardEvent::Forget => sync.forget(),
            }
        }
    }

    #[test]
    fn command_v_becomes_a_paste_of_the_mac_s_text(
        mac_text in clipboard_text(),
        private in any::<bool>(),
        batch in proptest::collection::vec(
            (prop_oneof![Just(key_action::DOWN), Just(key_action::UP)],
             prop_oneof![Just(0), Just(meta::META), Just(meta::CTRL), Just(meta::SHIFT), Just(meta::META | meta::SHIFT)]),
            1..4,
        ),
    ) {
        let batch: Vec<ControlMessage> = batch.into_iter().map(|(action, meta_state)| v_key(action, meta_state)).collect();
        let (input, mut sent) = tokio::sync::mpsc::unbounded_channel();
        let guard = crate::mirror::sink::SharedClipboard::default();
        let types = if private { vec!["org.nspasteboard.ConcealedType".to_owned()] } else { Vec::new() };
        let mac = || Some(MacText { text: mac_text.clone(), types: types.clone() });
        clipboard::send(&input, Some(&guard), mac, batch.clone());
        let delivered = sent.try_recv().unwrap_or_default();

        let command_v = |message: &ControlMessage| matches!(message, ControlMessage::Key { meta_state, .. } if meta_state & meta::ANY_META != 0);
        prop_assert!(!delivered.iter().any(command_v), "⌘V reached the phone: {:?}", delivered);
        let command_v_down = batch.iter().any(|message| command_v(message) && matches!(message, ControlMessage::Key { action: key_action::DOWN, .. }));
        let ctrl_v_down = batch.iter().any(|message| matches!(message, ControlMessage::Key { action: key_action::DOWN, meta_state, .. } if meta_state & meta::ANY_CTRL != 0));
        let first = delivered.first();
        if command_v_down && !mac_text.is_empty() {
            prop_assert_eq!(first, Some(&ControlMessage::SetClipboard { text: mac_text.clone(), paste: true, sequence: 0 }));
        } else if !batch.iter().any(command_v) && ctrl_v_down && !mac_text.is_empty() {
            prop_assert_eq!(first, Some(&ControlMessage::SetClipboard { text: mac_text.clone(), paste: false, sequence: 0 }));
        }
    }

    #[test]
    fn private_text_is_never_offered_on_its_own(text in ".{1,20}", kind in 0usize..3) {
        let types = ["org.nspasteboard.ConcealedType", "org.nspasteboard.TransientType", "org.nspasteboard.AutoGeneratedType"];
        let (input, mut sent) = tokio::sync::mpsc::unbounded_channel();
        let guard = crate::mirror::sink::SharedClipboard::default();
        clipboard::offer(&input, Some(&guard), || Some(MacText { text, types: vec!["public.utf8-plain-text".to_owned(), types[kind].to_owned()] }));
        prop_assert!(sent.try_recv().is_err());
    }
}

fn settings() -> impl Strategy<Value = Settings> {
    let mirror_extra = proptest::collection::btree_map("[a-z][A-Za-z0-9]{0,8}", json_value(), 0..3)
        .prop_map(|extra| {
            extra
                .into_iter()
                .filter(|(key, _)| {
                    !matches!(key.as_str(), "maxSize" | "videoBitRate" | "videoCodec")
                })
                .collect::<Map<String, Value>>()
        });
    let mirror = (
        256u32..=8192,
        1_000_000u32..=100_000_000,
        any::<bool>(),
        mirror_extra,
    )
        .prop_map(|(max_size, video_bit_rate, h265, extra)| MirrorSettings {
            max_size,
            video_bit_rate,
            video_codec: if h265 {
                masaya_core::scrcpy::VideoCodec::H265
            } else {
                masaya_core::scrcpy::VideoCodec::H264
            },
            extra,
        });
    let extra = proptest::collection::btree_map("[a-z][A-Za-z0-9]{0,8}", json_value(), 0..4)
        .prop_map(|extra| {
            let known = serde_json::to_value(Settings::default()).unwrap();
            extra
                .into_iter()
                .filter(|(key, _)| known.get(key).is_none())
                .collect::<Map<String, Value>>()
        });
    (
        mirror,
        any::<[bool; 5]>(),
        prop::sample::select(CaptureAction::ALL.to_vec()),
        prop::sample::select(RecordingFormat::ALL.to_vec()),
        prop::sample::select(Language::ALL.to_vec()),
        proptest::option::of(".{1,30}"),
        proptest::option::of(".{1,30}"),
        extra,
    )
        .prop_map(
            |(
                mirror,
                flags,
                capture_action,
                recording_format,
                language,
                adb_path,
                save_directory,
                extra,
            )| Settings {
                mirror,
                navigation_bar: flags[0],
                always_on_top: flags[1],
                show_clicks: flags[2],
                capture_action,
                recording_format,
                audio: flags[3],
                clipboard_sync: flags[4],
                language,
                adb_path,
                save_directory,
                extra,
            },
        )
}

fn finite_float() -> impl Strategy<Value = f64> {
    any::<f64>().prop_filter("JSON holds no NaN or infinity", |value| value.is_finite())
}

fn json_value() -> impl Strategy<Value = Value> {
    let leaf = prop_oneof![
        Just(Value::Null),
        any::<bool>().prop_map(Value::from),
        any::<i64>().prop_map(Value::from),
        any::<u32>().prop_map(Value::from),
        finite_float().prop_map(Value::from),
        ".{0,12}".prop_map(Value::from),
        prop_oneof![
            Just("h264"),
            Just("h265"),
            Just("gif"),
            Just("save"),
            Just("es")
        ]
        .prop_map(Value::from),
    ];
    leaf.prop_recursive(3, 24, 4, |inner| {
        prop_oneof![
            proptest::collection::vec(inner.clone(), 0..4).prop_map(Value::Array),
            proptest::collection::btree_map(
                prop_oneof![
                    ".{0,8}",
                    prop::sample::select(vec![
                        "mirror",
                        "maxSize",
                        "videoBitRate",
                        "videoCodec",
                        "navigationBar",
                        "audio",
                        "captureAction",
                        "language",
                        "adbPath",
                        "saveDirectory",
                    ])
                    .prop_map(str::to_owned)
                ],
                inner,
                0..5,
            )
            .prop_map(|map| Value::Object(map.into_iter().collect())),
        ]
    })
}

fn open(text: &[u8]) -> (TempDir, SettingsHub) {
    let dir = TempDir::new("masaya-settings-prop");
    let path = dir.path().join("settings.json");
    std::fs::write(&path, text).unwrap();
    let hub = SettingsHub::open(path);
    (dir, hub)
}

#[test]
fn a_fractional_value_of_a_newer_version_survives_a_change() {
    let (dir, hub) = open(br#"{"zoom": -965021349.4987329}"#);
    hub.update(|settings| settings.audio = !settings.audio);
    let written: Value =
        serde_json::from_slice(&std::fs::read(dir.path().join("settings.json")).unwrap()).unwrap();
    assert_eq!(written["zoom"].as_f64(), Some(-965021349.4987329));
}

fn in_range(settings: &Settings) -> bool {
    (256..=8192).contains(&settings.mirror.max_size)
        && (1_000_000..=100_000_000).contains(&settings.mirror.video_bit_rate)
        && settings.adb_path.as_deref() != Some("")
        && settings.save_directory.as_deref() != Some("")
}

proptest! {

    #[test]
    fn any_file_contents_load_without_panicking(bytes in proptest::collection::vec(any::<u8>(), 0..200)) {
        let (_dir, hub) = open(&bytes);
        let settings = hub.get();
        prop_assert!(in_range(&settings));
        let is_object = serde_json::from_slice::<Value>(&bytes).is_ok_and(|value| value.is_object());
        if !is_object {
            prop_assert_eq!(settings, Settings::default());
        }
    }

    #[test]
    fn any_json_loads_to_settings_in_range(value in json_value()) {
        let (_dir, hub) = open(value.to_string().as_bytes());
        prop_assert!(in_range(&hub.get()));
    }

    #[test]
    fn saved_settings_load_back_unchanged(settings in settings()) {
        let (_dir, hub) = open(serde_json::to_string_pretty(&settings).unwrap().as_bytes());
        prop_assert_eq!(hub.get(), settings);
    }

    #[test]
    fn a_change_keeps_the_keys_this_version_does_not_know(settings in settings()) {
        let (dir, hub) = open(serde_json::to_string(&settings).unwrap().as_bytes());
        hub.update(|settings| settings.navigation_bar = !settings.navigation_bar);
        let written: Value = serde_json::from_slice(&std::fs::read(dir.path().join("settings.json")).unwrap()).unwrap();
        for (key, value) in &settings.extra {
            prop_assert_eq!(written.get(key), Some(value), "{} lost", key);
        }
        prop_assert_eq!(written["navigationBar"].as_bool(), Some(!settings.navigation_bar));
    }

    #[test]
    fn a_bad_value_falls_back_alone(settings in settings(), field in 0usize..9, bad in json_value()) {
        let keys = ["navigationBar", "alwaysOnTop", "showClicks", "audio", "clipboardSync", "captureAction", "recordingFormat", "language", "mirror"];
        let mut raw = serde_json::to_value(&settings).unwrap();
        raw[keys[field]] = bad;
        let (_dir, hub) = open(raw.to_string().as_bytes());
        let key = keys[field];
        let loaded = serde_json::to_value(hub.get()).unwrap();
        let mut default = serde_json::to_value(Settings::default()).unwrap();
        if let (Some(fallback), Some(bad)) = (default[key].as_object_mut(), raw[key].as_object()) {
            for (unknown, value) in bad {
                if !matches!(unknown.as_str(), "maxSize" | "videoBitRate" | "videoCodec") {
                    fallback.insert(unknown.clone(), value.clone());
                }
            }
        }
        let kept = raw[key].clone();
        prop_assert!(loaded[key] == kept || loaded[key] == default[key], "{}: {}", key, loaded[key]);
        let mut expected = serde_json::to_value(&settings).unwrap();
        expected[key] = loaded[key].clone();
        prop_assert_eq!(loaded, expected);
    }
}

proptest! {
    #[test]
    fn a_gif_frame_fits_without_upscaling(width in 1u32..20_000, height in 1u32..20_000) {
        let (w, h) = media::fit_within(width, height, media::GIF_MAX_EDGE);
        prop_assert!(w >= 1 && h >= 1);
        prop_assert!(w <= width && h <= height);
        prop_assert!(w.max(h) <= media::GIF_MAX_EDGE.max(width.max(height).min(media::GIF_MAX_EDGE)));
        if w > 1 && h > 1 {
            let skew = (f64::from(w) * f64::from(height) - f64::from(h) * f64::from(width)).abs();
            prop_assert!(skew <= 0.5 * f64::from(width + height), "{}x{} -> {}x{}", width, height, w, h);
        }
    }

    #[test]
    fn a_gif_keeps_pictures_from_the_press_until_it_is_full(
        from in proptest::option::of(0u64..2_000_000),
        gaps in proptest::collection::vec(0u64..400_000, 0..400),
        raw_bytes in 0u64..2_000_000,
        end_after in proptest::option::of(0u64..1_000_000),
    ) {
        let mut timeline = GifTimeline::from(from);
        let mut pts = 0;
        let mut taken = Vec::new();
        let mut full = false;
        for gap in gaps {
            pts += gap;
            match timeline.offer(pts, raw_bytes) {
                Sample::Take { last } => {
                    prop_assert!(!full, "a picture after the GIF was full");
                    prop_assert!(from.is_none_or(|from| pts >= from));
                    if let Some(previous) = taken.last() {
                        prop_assert!(pts - previous >= 100_000);
                    }
                    taken.push(pts);
                    full = last;
                }
                Sample::Skip => {}
            }
        }
        prop_assert!(taken.len() <= 300);
        let end = end_after.map(|after| pts + after);
        let delays = timeline.delays(end);
        prop_assert_eq!(delays.len(), taken.len());
        for (index, delay) in delays.iter().enumerate() {
            let floor = if index + 1 == delays.len() { 100 } else { 20 };
            prop_assert!(*delay >= Duration::from_millis(floor));
            if index + 1 < taken.len() {
                prop_assert_eq!(*delay, Duration::from_micros(taken[index + 1] - taken[index]).max(Duration::from_millis(20)));
            }
        }
    }
}

#[derive(Debug, Clone)]
enum Recorded {
    Configure(u8),
    Frame {
        len: usize,
        keyframe: bool,
        pts: u64,
    },
    Stop,
}

proptest! {
    #[test]
    fn a_recording_starts_at_a_keyframe_and_takes_nothing_after_it_ends(
        max_bytes in 0u64..4_000,
        pressed in proptest::option::of(0u64..1_000_000),
        events in proptest::collection::vec(prop_oneof![
            1 => (0u8..3).prop_map(Recorded::Configure),
            8 => (0usize..800, any::<bool>(), 0u64..2_000_000).prop_map(|(len, keyframe, pts)| Recorded::Frame { len, keyframe, pts }),
            1 => Just(Recorded::Stop),
        ], 0..40),
    ) {
        let at = Instant::now();
        let mut segment = Segment::new(max_bytes);
        segment.pressed(pressed, at);
        let (mut started, mut ended, mut written) = (false, None::<End>, 0u64);
        for event in events {
            match event {
                Recorded::Configure(config) => {
                    if let Some(why) = segment.configure(&[config], at) {
                        prop_assert!(ended.is_none() && started);
                        prop_assert_eq!(why, End::NewStream);
                        ended = Some(why);
                    }
                }
                Recorded::Frame { len, keyframe, pts } => match segment.frame(len, keyframe, pts, at) {
                    Step::Skip => {}
                    Step::Start => {
                        prop_assert!(!started && ended.is_none() && keyframe);
                        started = true;
                        written += len as u64;
                    }
                    Step::Write => {
                        prop_assert!(started && ended.is_none());
                        written += len as u64;
                    }
                    Step::End(why) => {
                        prop_assert!(ended.is_none());
                        prop_assert_eq!(why, End::Limit);
                        ended = Some(why);
                    }
                },
                Recorded::Stop => {
                    let first = segment.end(End::Stopped, at);
                    prop_assert_eq!(first.is_some(), ended.is_none());
                    ended = ended.or(first);
                }
            }
            prop_assert!(written <= max_bytes);
        }
        if let Some(pressed) = pressed {
            prop_assert!(segment.plays_from(0) >= pressed);
        }
    }

    #[test]
    fn a_free_name_is_never_one_taken(
        stem in "[a-z_]{1,8}",
        extension in proptest::option::of("[a-z0-9]{1,4}"),
        taken_numbers in proptest::collection::btree_set(1usize..12, 0..10),
    ) {
        let name = match &extension { Some(extension) => format!("{stem}.{extension}"), None => stem.clone() };
        let with = |number: usize| match (&extension, number) {
            (_, 1) => name.clone(),
            (Some(extension), n) => format!("{stem}_{n}.{extension}"),
            (None, n) => format!("{stem}_{n}"),
        };
        let taken: HashSet<String> = taken_numbers.iter().map(|&n| with(n)).collect();
        let free = media::free_name(&name, |candidate| taken.contains(candidate));
        prop_assert!(!taken.contains(&free));
        let first_free = (1..).find(|n| !taken_numbers.contains(n)).unwrap();
        prop_assert_eq!(free, with(first_free));
    }

    #[test]
    fn dates_follow_each_other(days in -1_000_000i64..1_000_000) {
        let (year, month, day) = media::civil_date(days);
        let next = media::civil_date(days + 1);
        prop_assert!((1..=12).contains(&month) && (1..=31).contains(&day));
        let expected = if next.2 == day + 1 {
            (year, month, day + 1)
        } else if month == 12 {
            (year + 1, 1, 1)
        } else {
            (year, month + 1, 1)
        };
        prop_assert_eq!(next, expected);
    }

    #[test]
    fn a_stamp_is_a_fixed_shape_name(seconds in 0i64..253_402_300_799, offset in -50_400i64..=50_400) {
        let stamp = media::stamp(seconds, offset);
        prop_assert_eq!(stamp.len(), 19, "{}", stamp);
        for (index, byte) in stamp.bytes().enumerate() {
            let separator = match index { 4 | 7 => Some(b'-'), 10 => Some(b'_'), 13 | 16 => Some(b'-'), _ => None };
            match separator {
                Some(separator) => prop_assert_eq!(byte, separator),
                None => prop_assert!(byte.is_ascii_digit()),
            }
        }
    }
}

fn frame(keyframe: bool, len: usize, pts: u64) -> Frame {
    Frame {
        data: Arc::from(vec![0u8; len]),
        keyframe,
        pts,
    }
}

proptest! {
    #[test]
    fn the_kept_frames_start_at_a_keyframe_and_stay_within_the_limit(
        frames in proptest::collection::vec((any::<bool>(), prop_oneof![9 => 0usize..4096, 1 => 4usize << 20..10 << 20]), 0..24),
    ) {
        let mut kept = Gop::default();
        for (pts, (keyframe, len)) in frames.into_iter().enumerate() {
            let _ = kept.push(frame(keyframe, len, pts as u64));
            let frames = kept.frames();
            prop_assert!(frames.first().is_none_or(|first| first.keyframe));
            prop_assert!(frames.iter().skip(1).all(|frame| !frame.keyframe));
            prop_assert!(frames.iter().map(|frame| frame.data.len()).sum::<usize>() <= gop::MAX_BYTES);
            prop_assert!(frames.windows(2).all(|pair| pair[0].pts < pair[1].pts));
        }
    }
}

proptest! {
    #[test]
    fn the_audio_timeline_keeps_its_lead_and_queue_in_bounds(
        packets in proptest::collection::vec((0i64..30_000, 1i64..=4_800, any::<bool>()), 0..200),
    ) {
        let mut timeline = Timeline::default();
        let mut now = 0;
        for (elapsed, frames, refused) in packets {
            now += elapsed;
            let place = timeline.plan(now, frames);
            if refused {
                continue;
            }
            timeline.played(place, now, frames);
            prop_assert!((MIN_LEAD..=7_680).contains(&timeline.lead()), "lead {}", timeline.lead());
            let at = match place {
                crate::mirror::audio::Place::Next(at)
                | crate::mirror::audio::Place::AfterGap(at)
                | crate::mirror::audio::Place::Flush(at) => at,
                crate::mirror::audio::Place::Skip => continue,
            };
            prop_assert!(at - now >= 480, "due {} frames ahead", at - now);
            prop_assert!(at + frames - now <= 12_000 + frames, "{} frames queued", at + frames - now);
        }
    }

    #[test]
    fn a_pcm_packet_is_whole_frames_and_at_most_a_second(len in 0usize..200_000) {
        match Pcm::new(vec![0; len]) {
            Ok(pcm) => {
                prop_assert!(len % 4 == 0 && len <= 192_000);
                prop_assert_eq!(pcm.frames(), (len / 4) as i64);
            }
            Err(_) => prop_assert!(len % 4 != 0 || len > 192_000),
        }
    }
}

fn account() -> impl Strategy<Value = String> {
    prop_oneof![
        "[A-Za-z0-9_.-]{1,10}",
        Just("Users".to_owned()),
        Just("a".to_owned())
    ]
}

proptest! {
    #[test]
    fn the_log_never_holds_the_home_folder(
        account in account(),
        pieces in proptest::collection::vec(prop_oneof![
            Just(Piece::Home),
            "[A-Za-z0-9_.-]{1,4}".prop_map(Piece::Longer),
            ".{0,8}".prop_map(Piece::Text),
        ], 0..10),
    ) {
        let home = format!("/Users/{account}");
        let text: String = pieces.iter().map(|piece| match piece {
            Piece::Home => home.clone(),
            Piece::Longer(more) => format!("{home}{more}"),
            Piece::Text(text) => text.clone(),
        }).collect();
        let redacted = redact_home(&text, &format!("{home}/"));
        let mut rest = redacted.as_str();
        while let Some(start) = rest.find(&home) {
            let after = &rest[start + home.len()..];
            let next = after.chars().next();
            prop_assert!(
                next.is_some_and(|next| next.is_alphanumeric() || matches!(next, '_' | '-' | '.')),
                "{:?} leaks the home in {:?}", text, redacted
            );
            rest = after;
        }
        if !text.contains(&home) {
            prop_assert_eq!(redacted, text);
        }
    }

    #[test]
    fn a_qr_bitmap_becomes_its_grid(
        width in 0usize..40,
        height in 0usize..40,
        padding in 0usize..8,
        pixels in proptest::collection::vec(any::<u8>(), 0..2_000),
    ) {
        let row_bytes = width + padding;
        let Some(modules) = QrModules::from_luma(width, height, row_bytes, &pixels) else {
            return Ok(());
        };
        let mut dark = 0;
        for y in 0..height {
            for x in 0..width {
                prop_assert_eq!(modules.is_dark(x, y), pixels[y * row_bytes + x] < 128);
                dark += usize::from(modules.is_dark(x, y));
            }
        }
        prop_assert!(!modules.is_dark(width, 0) && !modules.is_dark(0, height));
        prop_assert_eq!(modules.svg().matches('M').count(), dark);
    }
}

#[derive(Debug, Clone)]
enum Piece {
    Home,
    Longer(String),
    Text(String),
}
