//! Properties of what the core parses and encodes: adb's listings, the pairing QR, scrcpy's
//! control messages and the packets and messages the phone sends back. Each guards a bug that
//! once shipped, or a rule the phone or adb holds the app to, over every input instead of a few.

use proptest::prelude::*;
use tokio::io::AsyncRead;

use crate::adb::device::is_wifi_device_id;
use crate::adb::device::{parse_adb_devices_output, parse_mdns_services, MdnsKind};
use crate::adb::device_name::{friendly_model_name, parse_device_name, DEVICE_NAME_PROPS};
use crate::adb::pairing::{find_connect, PairingCode};
use crate::adb::DeviceStatus;
use crate::scrcpy::control::{
    key_action, motion, read_device_message, DeviceMessage, EncodeError, MAX_CLIPBOARD_BYTES,
    MAX_TEXT_BYTES,
};
use crate::scrcpy::options::{launch_command, server_args, Scid};
use crate::scrcpy::stream::{read_audio_header, read_packet, read_video_header, PTS_CONFIG};
use crate::scrcpy::{ControlMessage, MediaPacket, MirrorOptions, VideoCodec};

fn block_on<T>(future: impl std::future::Future<Output = T>) -> T {
    tokio::runtime::Builder::new_current_thread()
        .build()
        .expect("a current-thread runtime")
        .block_on(future)
}

fn device_messages(bytes: &[u8]) -> (Vec<DeviceMessage>, bool) {
    block_on(async {
        let mut reader = bytes;
        let mut messages = Vec::new();
        loop {
            match read_device_message(&mut reader).await {
                Ok(Some(message)) => messages.push(message),
                Ok(None) => return (messages, true),
                Err(_) => return (messages, false),
            }
        }
    })
}

fn packets(mut reader: impl AsyncRead + Unpin) -> (Vec<MediaPacket>, bool) {
    block_on(async {
        let mut packets = Vec::new();
        loop {
            match read_packet(&mut reader).await {
                Ok(Some(packet)) => packets.push(packet),
                Ok(None) => return (packets, true),
                Err(_) => return (packets, false),
            }
        }
    })
}

const STATES: [(&str, DeviceStatus); 11] = [
    ("device", DeviceStatus::Device),
    ("offline", DeviceStatus::Offline),
    ("unauthorized", DeviceStatus::Unauthorized),
    ("authorizing", DeviceStatus::Unknown),
    ("connecting", DeviceStatus::Unknown),
    ("recovery", DeviceStatus::Unknown),
    ("sideload", DeviceStatus::Unknown),
    ("rescue", DeviceStatus::Unknown),
    ("bootloader", DeviceStatus::Unknown),
    ("host", DeviceStatus::Unknown),
    (
        "no permissions (user in plugdev group; are your udev rules wrong?)",
        DeviceStatus::Unknown,
    ),
];

#[derive(Debug, Clone)]
struct ListedDevice {
    id: String,
    state: usize,
    model: Option<String>,
    product: Option<String>,
    usb: bool,
    gap: String,
}

fn listed_device() -> impl Strategy<Value = ListedDevice> {
    (
        "[A-Za-z0-9][A-Za-z0-9._:-]{0,24}",
        0..STATES.len(),
        proptest::option::of("[A-Za-z0-9_]{1,12}"),
        proptest::option::of("[A-Za-z0-9_]{1,12}"),
        any::<bool>(),
        "[ \t]{1,12}",
    )
        .prop_map(|(id, state, model, product, usb, gap)| ListedDevice {
            id,
            state,
            model,
            product,
            usb,
            gap,
        })
}

fn listing_line(device: &ListedDevice) -> String {
    let mut line = format!("{}{}{}", device.id, device.gap, STATES[device.state].0);
    if device.usb {
        line.push_str(" usb:1-1");
    }
    if let Some(product) = &device.product {
        line.push_str(&format!(" product:{product}"));
    }
    if let Some(model) = &device.model {
        line.push_str(&format!(" model:{model} device:x"));
    }
    line.push_str(" transport_id:3");
    line
}

proptest! {
    #[test]
    fn any_adb_devices_output_parses_without_panicking(stdout in any::<String>()) {
        for device in parse_adb_devices_output(&stdout) {
            prop_assert!(!device.id.is_empty());
            prop_assert!(!device.id.contains(char::is_whitespace));
        }
    }

    #[test]
    fn every_listed_device_is_read_back_with_its_state_model_and_product(
        devices in proptest::collection::vec(listed_device(), 0..6),
        chatter in any::<bool>(),
    ) {
        let mut stdout = String::new();
        if chatter {
            stdout.push_str("* daemon not running; starting now at tcp:5037\n* daemon started successfully\n");
        }
        stdout.push_str("List of devices attached\n");
        for device in &devices {
            stdout.push_str(&listing_line(device));
            stdout.push('\n');
        }
        stdout.push('\n');

        let parsed = parse_adb_devices_output(&stdout);
        prop_assert_eq!(parsed.len(), devices.len());
        for (parsed, listed) in parsed.iter().zip(&devices) {
            prop_assert_eq!(&parsed.id, &listed.id);
            prop_assert_eq!(parsed.status, STATES[listed.state].1);
            prop_assert_eq!(&parsed.model, &listed.model);
            prop_assert_eq!(&parsed.product, &listed.product);
        }
    }

    #[test]
    fn a_state_keyword_glued_to_more_text_is_not_a_device(
        id in "[A-Za-z0-9]{1,12}",
        state in 0..STATES.len() - 1,
        glued in "[A-Za-z0-9_:-]{1,6}",
    ) {
        let line = format!("{id} {}{glued} usb:1-1\n", STATES[state].0);
        prop_assert!(parse_adb_devices_output(&line).is_empty(), "{}", line);
    }
}

proptest! {
    /// Each address goes to adb as an argument: none may read as an option or an IPv6 literal.
    #[test]
    fn mdns_addresses_are_never_options_or_ipv6_literals(stdout in any::<String>()) {
        for service in parse_mdns_services(&stdout) {
            prop_assert!(!service.address.starts_with('-'), "{:?}", service);
            prop_assert!(!service.address.contains(['[', ']', ' ', '\t']), "{:?}", service);
            prop_assert!(is_wifi_device_id(&service.address));
        }
    }

    #[test]
    fn mdns_lines_with_a_leading_dash_or_bracket_never_survive(
        name in "[A-Za-z0-9-]{1,12}",
        pairing in any::<bool>(),
        host in "[-\\[][A-Za-z0-9.:\\]-]{0,16}",
        port in 1u32..65_536,
    ) {
        let service = if pairing { "_adb-tls-pairing._tcp." } else { "_adb-tls-connect._tcp." };
        let stdout = format!("{name}\t{service}\t{host}:{port}\n");
        prop_assert!(parse_mdns_services(&stdout).is_empty(), "{}", stdout);
    }

    #[test]
    fn well_formed_mdns_lines_are_read_back(
        name in "[A-Za-z0-9-]{1,16}",
        pairing in any::<bool>(),
        trailing_dot in any::<bool>(),
        host in "[A-Za-z0-9][A-Za-z0-9.-]{0,20}",
        port in 1u32..65_536,
    ) {
        let service = if pairing { "_adb-tls-pairing._tcp" } else { "_adb-tls-connect._tcp" };
        let dot = if trailing_dot { "." } else { "" };
        let address = format!("{host}:{port}");
        let stdout = format!("List of discovered mdns services\n{name}  {service}{dot}  {address}\n");
        let services = parse_mdns_services(&stdout);
        prop_assert_eq!(services.len(), 1);
        prop_assert_eq!(&services[0].name, &name);
        prop_assert_eq!(services[0].kind, if pairing { MdnsKind::Pairing } else { MdnsKind::Connect });
        prop_assert_eq!(&services[0].address, &address);
    }

    /// Android reads `WIFI:T:ADB;S:<name>;P:<password>;;` and unescapes `\ ; , : "`; a code
    /// never holds one, so the payload needs no escaping and reads back as generated.
    #[test]
    fn a_pairing_qr_payload_needs_no_escaping_and_reads_back(randoms in proptest::collection::vec(any::<u32>(), 1..40)) {
        let mut next = randoms.iter().cycle();
        let code = PairingCode::generate(|_| *next.next().expect("a cycle never ends"));
        for field in [&code.name, &code.password] {
            prop_assert!(!field.contains(['\\', ';', ',', ':', '"']), "{}", field);
        }
        prop_assert!(code.name.starts_with("masaya-"));
        prop_assert_eq!(code.password.chars().count(), 12);
        let payload = code.qr_payload();
        let fields = payload
            .strip_prefix("WIFI:")
            .and_then(|rest| rest.strip_suffix(";;"))
            .expect("the WIFI frame");
        let fields: Vec<&str> = fields.split(';').collect();
        let name = format!("S:{}", code.name);
        let password = format!("P:{}", code.password);
        prop_assert_eq!(fields, vec!["T:ADB", name.as_str(), password.as_str()]);
        let logged = format!("{code:?}");
        prop_assert!(!logged.contains(&code.password));
    }

    #[test]
    fn the_connect_service_found_is_on_the_pairing_host(
        hosts in proptest::collection::vec("[a-z0-9.]{1,8}", 1..6),
        pairing_host in 0usize..6,
        port in 1u32..65_536,
    ) {
        let services: Vec<_> = hosts
            .iter()
            .enumerate()
            .map(|(index, host)| crate::adb::device::MdnsService {
                name: format!("phone-{index}"),
                kind: MdnsKind::Connect,
                address: format!("{host}:{}", 30_000 + index),
            })
            .collect();
        let pairing_host = hosts.get(pairing_host).cloned().unwrap_or_else(|| "elsewhere".to_owned());
        let found = find_connect(&services, &format!("{pairing_host}:{port}"));
        match found {
            Some(service) => prop_assert_eq!(service.address.rsplit_once(':').map(|(host, _)| host), Some(pairing_host.as_str())),
            None => prop_assert!(!hosts.contains(&pairing_host)),
        }
    }
}

proptest! {
    #[test]
    fn any_model_or_getprop_output_names_a_phone_without_panicking(text in any::<String>()) {
        let _ = friendly_model_name(&text);
        if let Some(name) = parse_device_name(&text) {
            prop_assert!(!name.is_empty());
        }
    }

    #[test]
    fn a_samsung_code_names_the_same_phone_however_it_is_spelled(
        letter in "[A-Za-z]",
        digits in "[0-9]{3}",
        suffix in "[A-Za-z0-9]{0,3}",
    ) {
        let dash = friendly_model_name(&format!("SM-{letter}{digits}{suffix}"));
        let underscore = friendly_model_name(&format!("sm_{}{digits}", letter.to_lowercase()));
        if dash.starts_with("Galaxy") {
            prop_assert_eq!(dash, underscore);
        }
    }

    #[test]
    fn the_first_property_with_a_value_names_the_phone(
        values in proptest::collection::vec(proptest::option::of("[A-Za-z][A-Za-z0-9 ]{0,10}[A-Za-z0-9]"), DEVICE_NAME_PROPS.len()),
    ) {
        let stdout: String = DEVICE_NAME_PROPS
            .iter()
            .zip(&values)
            .map(|(prop, value)| format!("{prop}={}\n", value.as_deref().unwrap_or("")))
            .collect();
        let expected = values.iter().flatten().next().map(|value| friendly_model_name(value));
        prop_assert_eq!(parse_device_name(&stdout), expected);
    }
}

fn touch_message() -> impl Strategy<Value = ControlMessage> {
    (
        0u8..=motion::MOVE,
        any::<i64>(),
        -10_000i32..=10_000,
        -10_000i32..=10_000,
        1u16..=10_000,
        1u16..=10_000,
        0.0f32..=1.0,
        0u32..=0xffff,
        0u32..=0xffff,
    )
        .prop_map(
            |(
                action,
                pointer_id,
                pointer_x,
                pointer_y,
                video_width,
                video_height,
                pressure,
                buttons,
                action_button,
            )| {
                ControlMessage::Touch {
                    action,
                    pointer_id,
                    pointer_x,
                    pointer_y,
                    video_width,
                    video_height,
                    pressure,
                    buttons,
                    action_button,
                }
            },
        )
}

fn scroll_message() -> impl Strategy<Value = ControlMessage> {
    (
        -10_000i32..=10_000,
        -10_000i32..=10_000,
        1u16..=10_000,
        1u16..=10_000,
        -10.0f32..=10.0,
        -10.0f32..=10.0,
        0u32..=0xffff,
    )
        .prop_map(
            |(pointer_x, pointer_y, video_width, video_height, scroll_x, scroll_y, buttons)| {
                ControlMessage::Scroll {
                    pointer_x,
                    pointer_y,
                    video_width,
                    video_height,
                    scroll_x,
                    scroll_y,
                    buttons,
                }
            },
        )
}

fn key_message() -> impl Strategy<Value = ControlMessage> {
    (
        0u8..=key_action::UP,
        0u32..=400,
        0u32..=100,
        0u32..=0xff_ffff,
    )
        .prop_map(
            |(action, key_code, repeat, meta_state)| ControlMessage::Key {
                action,
                key_code,
                repeat,
                meta_state,
            },
        )
}

fn text_within_limit() -> impl Strategy<Value = String> {
    proptest::collection::vec(any::<char>(), 1..80).prop_map(|chars| {
        let mut text = String::new();
        for character in chars {
            if text.len() + character.len_utf8() > MAX_TEXT_BYTES {
                break;
            }
            text.push(character);
        }
        text
    })
}

fn valid_message() -> impl Strategy<Value = ControlMessage> {
    prop_oneof![
        touch_message(),
        scroll_message(),
        key_message(),
        text_within_limit().prop_map(|text| ControlMessage::Text { text }),
        Just(ControlMessage::Rotate),
        (".{0,64}", any::<bool>(), any::<u64>()).prop_map(|(text, paste, sequence)| {
            ControlMessage::SetClipboard {
                text,
                paste,
                sequence,
            }
        }),
    ]
}

fn be_u32(bytes: &[u8]) -> u32 {
    u32::from_be_bytes(bytes.try_into().expect("four bytes"))
}

fn be_u16(bytes: &[u8]) -> u16 {
    u16::from_be_bytes(bytes.try_into().expect("two bytes"))
}

proptest! {
    #[test]
    fn a_valid_message_encodes_to_its_type_s_size(message in valid_message()) {
        prop_assert_eq!(message.validate(), Ok(()));
        let bytes = message.encode().expect("a valid message encodes");
        let expected = match &message {
            ControlMessage::Touch { .. } => 32,
            ControlMessage::Scroll { .. } => 21,
            ControlMessage::Key { .. } => 14,
            ControlMessage::Text { text } => 5 + text.len(),
            ControlMessage::Rotate => 1,
            ControlMessage::SetClipboard { text, .. } => 14 + text.len(),
        };
        prop_assert_eq!(bytes.len(), expected);
    }

    /// A drag past the screen edge reports negative points; dropping one would leave a finger
    /// held down on the phone (a shipped bug). They pass the checks and keep their sign.
    #[test]
    fn a_touch_carries_its_fields_as_scrcpy_reads_them(message in touch_message()) {
        prop_assert_eq!(message.validate(), Ok(()));
        let ControlMessage::Touch { action, pointer_id, pointer_x, pointer_y, video_width, video_height, buttons, action_button, .. } = message else {
            unreachable!()
        };
        let bytes = message.encode().unwrap();
        prop_assert_eq!(bytes[0], 2);
        prop_assert_eq!(bytes[1], action);
        prop_assert_eq!(i64::from_be_bytes(bytes[2..10].try_into().unwrap()), pointer_id);
        prop_assert_eq!(be_u32(&bytes[10..14]) as i32, pointer_x);
        prop_assert_eq!(be_u32(&bytes[14..18]) as i32, pointer_y);
        prop_assert_eq!(be_u16(&bytes[18..20]), video_width);
        prop_assert_eq!(be_u16(&bytes[20..22]), video_height);
        prop_assert_eq!(be_u32(&bytes[24..28]), action_button);
        prop_assert_eq!(be_u32(&bytes[28..32]), buttons);
    }

    #[test]
    fn pressure_is_monotonic_and_clamped(a in any::<f32>(), b in any::<f32>()) {
        let pressure = |value: f32| {
            let mut message = crate::testing::touch(motion::DOWN);
            if let ControlMessage::Touch { pressure, .. } = &mut message {
                *pressure = value;
            }
            be_u16(&message.encode().unwrap()[22..24])
        };
        prop_assert_eq!(pressure(0.0), 0);
        prop_assert_eq!(pressure(1.0), 0xffff);
        if a.is_finite() && b.is_finite() && a <= b {
            prop_assert!(pressure(a) <= pressure(b), "{} -> {}, {} -> {}", a, pressure(a), b, pressure(b));
        }
    }

    #[test]
    fn scroll_keeps_its_direction(message in scroll_message()) {
        let ControlMessage::Scroll { scroll_x, scroll_y, .. } = message else { unreachable!() };
        let bytes = message.encode().unwrap();
        let x = i16::from_be_bytes([bytes[13], bytes[14]]);
        let y = i16::from_be_bytes([bytes[15], bytes[16]]);
        for (notches, fixed) in [(scroll_x, x), (scroll_y, y)] {
            prop_assert!(notches.signum() == f32::from(fixed).signum() || fixed == 0, "{} -> {}", notches, fixed);
        }
    }

    #[test]
    fn text_goes_as_its_utf8_bytes_up_to_the_limit(text in proptest::collection::vec(any::<char>(), 1..200).prop_map(String::from_iter)) {
        let message = ControlMessage::Text { text: text.clone() };
        if text.len() <= MAX_TEXT_BYTES {
            prop_assert_eq!(message.validate(), Ok(()));
            let bytes = message.encode().unwrap();
            prop_assert_eq!(be_u32(&bytes[1..5]) as usize, text.len());
            prop_assert_eq!(&bytes[5..], text.as_bytes());
        } else {
            prop_assert!(message.validate().is_err());
            prop_assert_eq!(message.encode(), Err(EncodeError::TextTooLong));
        }
    }

    #[test]
    fn a_clipboard_encodes_up_to_its_limit_and_no_further(extra in 0usize..64, over in any::<bool>()) {
        let len = if over { MAX_CLIPBOARD_BYTES + 1 + extra } else { MAX_CLIPBOARD_BYTES - extra };
        let message = ControlMessage::SetClipboard { text: "a".repeat(len), paste: true, sequence: 7 };
        match message.encode() {
            Ok(bytes) => {
                prop_assert!(!over);
                prop_assert_eq!(bytes.len(), 14 + len);
                prop_assert_eq!(bytes[9], 1);
                prop_assert_eq!(be_u32(&bytes[10..14]) as usize, len);
            }
            Err(error) => {
                prop_assert!(over);
                prop_assert_eq!(error, EncodeError::ClipboardTooLong);
            }
        }
    }

    #[test]
    fn checking_any_touch_or_scroll_never_panics(
        action in any::<u8>(), x in any::<i32>(), y in any::<i32>(), width in any::<u16>(),
        height in any::<u16>(), value in any::<f32>(), buttons in any::<u32>(),
    ) {
        let touch = ControlMessage::Touch {
            action, pointer_id: -1, pointer_x: x, pointer_y: y, video_width: width,
            video_height: height, pressure: value, buttons, action_button: buttons,
        };
        let scroll = ControlMessage::Scroll {
            pointer_x: x, pointer_y: y, video_width: width, video_height: height,
            scroll_x: value, scroll_y: value, buttons,
        };
        for message in [touch, scroll] {
            if message.validate().is_ok() {
                prop_assert!(message.encode().is_ok());
            }
        }
    }
}

fn device_message() -> impl Strategy<Value = (Vec<u8>, Option<DeviceMessage>)> {
    prop_oneof![
        ".{0,40}".prop_map(|text: String| {
            let mut bytes = vec![0];
            bytes.extend_from_slice(&(text.len() as u32).to_be_bytes());
            bytes.extend_from_slice(text.as_bytes());
            (bytes, Some(DeviceMessage::Clipboard(text)))
        }),
        any::<u64>().prop_map(|sequence| {
            let mut bytes = vec![1];
            bytes.extend_from_slice(&sequence.to_be_bytes());
            (bytes, Some(DeviceMessage::ClipboardAck(sequence)))
        }),
        (any::<u16>(), proptest::collection::vec(any::<u8>(), 0..32)).prop_map(|(id, data)| {
            let mut bytes = vec![2];
            bytes.extend_from_slice(&id.to_be_bytes());
            bytes.extend_from_slice(&(data.len() as u16).to_be_bytes());
            bytes.extend_from_slice(&data);
            (bytes, None)
        }),
    ]
}

proptest! {
    #[test]
    fn any_bytes_from_the_phone_read_without_panicking(bytes in proptest::collection::vec(any::<u8>(), 0..256)) {
        let _ = device_messages(&bytes);
        let _ = packets(bytes.as_slice());
        block_on(async {
            let _ = read_video_header(&mut bytes.as_slice(), true).await;
            let _ = read_video_header(&mut bytes.as_slice(), false).await;
            let _ = read_audio_header(&mut bytes.as_slice()).await;
        });
    }

    #[test]
    fn device_messages_read_back_in_order(messages in proptest::collection::vec(device_message(), 0..8)) {
        let bytes: Vec<u8> = messages.iter().flat_map(|(bytes, _)| bytes.clone()).collect();
        let expected: Vec<DeviceMessage> = messages.into_iter().filter_map(|(_, message)| message).collect();
        let (read, clean_end) = device_messages(&bytes);
        prop_assert!(clean_end);
        prop_assert_eq!(read, expected);
    }

    /// A corrupt length is refused before anything that size is allocated or awaited.
    #[test]
    fn a_clipboard_longer_than_a_mebibyte_is_refused(len in (1u32 << 20) + 1..=u32::MAX) {
        let mut bytes = vec![0];
        bytes.extend_from_slice(&len.to_be_bytes());
        let (read, clean_end) = device_messages(&bytes);
        prop_assert!(read.is_empty());
        prop_assert!(!clean_end);
    }

    #[test]
    fn media_packets_read_back_in_order(
        sent in proptest::collection::vec(
            (any::<bool>(), any::<bool>(), 0u64..(1 << 62), proptest::collection::vec(any::<u8>(), 0..64)),
            0..8,
        ),
    ) {
        let mut bytes = Vec::new();
        let mut expected = Vec::new();
        for (config, keyframe, pts, data) in sent {
            let mut header = pts;
            if config {
                header |= PTS_CONFIG;
                expected.push(MediaPacket::Configuration { data: data.clone() });
            } else {
                if keyframe {
                    header |= crate::scrcpy::stream::PTS_KEYFRAME;
                }
                expected.push(MediaPacket::Data { keyframe, pts, data: data.clone() });
            }
            bytes.extend_from_slice(&header.to_be_bytes());
            bytes.extend_from_slice(&(data.len() as u32).to_be_bytes());
            bytes.extend_from_slice(&data);
        }
        let (read, clean_end) = packets(bytes.as_slice());
        prop_assert!(clean_end);
        prop_assert_eq!(read, expected);
    }

    #[test]
    fn a_packet_longer_than_64_mib_is_refused(len in (64u32 << 20) + 1..=u32::MAX, pts in any::<u64>()) {
        let mut bytes = pts.to_be_bytes().to_vec();
        bytes.extend_from_slice(&len.to_be_bytes());
        let (read, clean_end) = packets(bytes.as_slice());
        prop_assert!(read.is_empty());
        prop_assert!(!clean_end);
    }
}

fn mirror_options() -> impl Strategy<Value = MirrorOptions> {
    (
        any::<u32>(),
        any::<u32>(),
        any::<bool>(),
        any::<bool>(),
        any::<bool>(),
    )
        .prop_map(
            |(max_size, video_bit_rate, h265, audio_enabled, clipboard_sync)| MirrorOptions {
                max_size,
                video_bit_rate,
                video_codec: if h265 {
                    VideoCodec::H265
                } else {
                    VideoCodec::H264
                },
                audio_enabled,
                clipboard_sync,
            },
        )
}

proptest! {
    /// Every argument is one `key=value` word: the launch command is split at spaces.
    #[test]
    fn server_arguments_are_single_words_and_raw_audio_follows_audio(id in any::<u32>(), options in mirror_options()) {
        let args = server_args(Scid::new(id), &options);
        let mut keys = std::collections::HashSet::new();
        for arg in &args {
            prop_assert!(!arg.contains(char::is_whitespace), "{}", arg);
            let (key, value) = arg.split_once('=').expect("key=value");
            prop_assert!(!value.is_empty());
            prop_assert!(keys.insert(key.to_owned()), "{} twice", key);
        }
        prop_assert_eq!(args.contains(&"audio_codec=raw".to_owned()), options.audio_enabled);
    }

    #[test]
    fn a_session_s_kill_pattern_matches_only_its_own_server(
        (a, b) in any::<u32>().prop_flat_map(|a| (Just(a), prop_oneof![any::<u32>(), (0u32..16).prop_map(move |digit| a.wrapping_shl(4) | digit), Just(a >> 4)])),
        options in mirror_options(),
    ) {
        let (a, b) = (Scid::new(a), Scid::new(b));
        prop_assert!(a.id() < 1 << 31);
        prop_assert_eq!(a.socket_name().len(), "scrcpy_".len() + 8);
        let kill = a.kill_command();
        let pattern = kill
            .strip_prefix("pkill -f '[s]")
            .and_then(|rest| rest.strip_suffix('\''))
            .map(|rest| format!("s{rest}"))
            .expect("pkill -f '[s]…'");
        prop_assert!(launch_command(a, &options).contains(&pattern));
        prop_assert_eq!(launch_command(b, &options).contains(&pattern), a == b);
        prop_assert!(!kill.contains(&pattern), "the shell running pkill would match itself");
    }
}
