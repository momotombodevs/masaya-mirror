//! Launching the scrcpy server on the phone.

use serde::{Deserialize, Serialize};

/// Must match the `scrcpy-server.jar` in `resources/scrcpy-server` (see `scripts/setup-scrcpy.sh`).
pub const SERVER_VERSION: &str = "3.3.3";
/// Where the jar is pushed on the device.
pub(crate) const SERVER_REMOTE_PATH: &str = "/data/local/tmp/scrcpy-server.jar";

/// Serializes as `"h264"` or `"h265"`, the value the app's settings file stores.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum VideoCodec {
    H264,
    H265,
}

impl VideoCodec {
    fn option_value(self) -> &'static str {
        match self {
            Self::H264 => "h264",
            Self::H265 => "h265",
        }
    }
}

/// What the user can tune.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MirrorOptions {
    /// Longest edge of the video, in pixels. 1920 is Full HD.
    pub max_size: u32,
    pub video_bit_rate: u32,
    pub video_codec: VideoCodec,
    pub audio_enabled: bool,
    /// Keeps the computer and device clipboards equal.
    pub clipboard_sync: bool,
}

impl Default for MirrorOptions {
    fn default() -> Self {
        Self {
            max_size: 1920,
            video_bit_rate: 16_000_000,
            video_codec: VideoCodec::H264,
            audio_enabled: false,
            clipboard_sync: true,
        }
    }
}

/// A session id: it names the server's socket and tells its process apart from other sessions'.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Scid(u32);

impl Scid {
    /// The official client's ids are 31 bits.
    pub const fn new(id: u32) -> Self {
        Self(id & 0x7fff_ffff)
    }

    pub fn random() -> Self {
        use std::hash::{BuildHasher, Hasher, RandomState};
        let mut hasher = RandomState::new().build_hasher();
        hasher.write_u128(
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |elapsed| elapsed.as_nanos()),
        );
        Self::new(hasher.finish() as u32)
    }

    pub const fn id(self) -> u32 {
        self.0
    }

    /// The abstract socket the server listens on: `scrcpy_` plus the id as 8 hex digits.
    pub(crate) fn socket_name(self) -> String {
        format!("scrcpy_{:08x}", self.0)
    }

    /// The server's first argument. It ends at a space in the launch command, which
    /// [`Self::kill_command`] relies on.
    fn server_arg(self) -> String {
        format!("scid={:x}", self.0)
    }

    /// A shell command that kills the server of this session, and only it. The `[s]` keeps
    /// `pkill -f` from matching the shell that runs it, whose own command line holds the pattern.
    pub(crate) fn kill_command(self) -> String {
        format!("pkill -f '[s]cid={:x} '", self.0)
    }
}

/// `key=value` arguments for the server. Everything is spelled out, defaults included, so a
/// change of the server's defaults cannot change what the app asks for.
///
/// The tunnel is always `forward`: the client connects to the device, which needs no reverse
/// tunnel support (and so works on every adb), and the server sends a dummy byte on the first
/// connection to say it is really listening.
pub(crate) fn server_args(scid: Scid, options: &MirrorOptions) -> Vec<String> {
    let flag = |value: bool| if value { "true" } else { "false" };
    let mut args = vec![
        scid.server_arg(),
        "log_level=info".to_owned(),
        "video=true".to_owned(),
        format!("audio={}", flag(options.audio_enabled)),
        "control=true".to_owned(),
        format!("video_codec={}", options.video_codec.option_value()),
        format!("video_bit_rate={}", options.video_bit_rate),
        format!("max_size={}", options.max_size),
        "tunnel_forward=true".to_owned(),
        "send_dummy_byte=true".to_owned(),
        "send_device_meta=true".to_owned(),
        "send_frame_meta=true".to_owned(),
        "send_codec_meta=true".to_owned(),
        format!("clipboard_autosync={}", flag(options.clipboard_sync)),
    ];
    if options.audio_enabled {
        // Uncompressed: no encoder or decoder delay, and nothing to decode on the computer.
        args.push("audio_codec=raw".to_owned());
    }
    args
}

/// The shell command that starts the server, as the official client does: `CLASSPATH` in the
/// environment and `app_process` with a dummy parent directory.
pub(crate) fn launch_command(scid: Scid, options: &MirrorOptions) -> String {
    let args = server_args(scid, options).join(" ");
    format!(
        "CLASSPATH={SERVER_REMOTE_PATH} app_process / com.genymobile.scrcpy.Server {SERVER_VERSION} {args}"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn session_ids_are_31_bits_and_name_the_socket_with_eight_hex_digits() {
        assert_eq!(Scid::new(0xabcd).socket_name(), "scrcpy_0000abcd");
        assert_eq!(Scid::new(u32::MAX).socket_name(), "scrcpy_7fffffff");
    }

    #[test]
    fn the_kill_pattern_matches_this_servers_command_line_and_not_its_own() {
        let scid = Scid::new(0xabcd);
        let launch = launch_command(scid, &MirrorOptions::default());
        let kill = scid.kill_command();
        assert_eq!(kill, "pkill -f '[s]cid=abcd '");
        let pattern = "scid=abcd ";
        assert!(launch.contains(pattern));
        assert!(!kill.contains(pattern));
        assert!(!launch_command(Scid::new(0xabcde), &MirrorOptions::default()).contains(pattern));
    }

    #[test]
    fn the_launch_command_names_its_scid_once_and_ends_it_at_a_space_for_every_choice() {
        for scid in [0, 1, 0xabcd, 0x7fff_ffff, u32::MAX].map(Scid::new) {
            for video_codec in [VideoCodec::H264, VideoCodec::H265] {
                for (audio_enabled, clipboard_sync) in
                    [(false, false), (false, true), (true, false), (true, true)]
                {
                    for (max_size, video_bit_rate) in [(0, 0), (u32::MAX, u32::MAX)] {
                        let options = MirrorOptions {
                            max_size,
                            video_bit_rate,
                            video_codec,
                            audio_enabled,
                            clipboard_sync,
                        };
                        let launch = launch_command(scid, &options);
                        assert_eq!(launch.matches("scid=").count(), 1, "{launch}");
                        assert!(launch.contains(&format!("scid={:x} ", scid.id())));
                    }
                }
            }
        }
    }

    #[test]
    fn launch_command_carries_the_version_and_every_option() {
        let command = launch_command(Scid::new(0xabcd), &MirrorOptions::default());
        assert!(!command.contains("audio_codec"));
        assert!(command.starts_with(
            "CLASSPATH=/data/local/tmp/scrcpy-server.jar app_process / com.genymobile.scrcpy.Server 3.3.3 "
        ));
        for expected in [
            "scid=abcd",
            "audio=false",
            "control=true",
            "video_codec=h264",
            "video_bit_rate=16000000",
            "max_size=1920",
            "tunnel_forward=true",
            "send_dummy_byte=true",
            "send_device_meta=true",
            "send_frame_meta=true",
            "send_codec_meta=true",
            "clipboard_autosync=true",
        ] {
            assert!(
                command.contains(expected),
                "missing {expected} in {command}"
            );
        }
    }

    #[test]
    fn user_choices_change_the_matching_arguments() {
        let options = MirrorOptions {
            max_size: 1280,
            video_bit_rate: 8_000_000,
            video_codec: VideoCodec::H265,
            audio_enabled: true,
            clipboard_sync: false,
        };
        let args = server_args(Scid::new(1), &options);
        assert!(args.contains(&"video_codec=h265".to_owned()));
        assert!(args.contains(&"audio=true".to_owned()));
        assert!(args.contains(&"audio_codec=raw".to_owned()));
        assert!(args.contains(&"clipboard_autosync=false".to_owned()));
        assert!(args.contains(&"max_size=1280".to_owned()));
        assert!(args.contains(&"video_bit_rate=8000000".to_owned()));
    }

    #[test]
    fn no_argument_contains_whitespace_that_would_split_the_shell_command() {
        let args = server_args(Scid::new(1), &MirrorOptions::default());
        assert!(args.iter().all(|arg| !arg.contains(char::is_whitespace)));
    }
}
