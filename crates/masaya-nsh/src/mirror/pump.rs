//! Forwards a session's video to its view until the phone stops sending. Runs on a tokio worker
//! (`nsh_core::background`), never on the engine thread.

use masaya_core::scrcpy::VideoCodecId;
use masaya_core::scrcpy::session::PacketReader;
use masaya_core::scrcpy::stream::MediaPacket;

use super::codec::{Codec, CodecConfig};
use super::gop::Frame;
use super::sink::Registry;

/// Hands one packet of a `codec` stream to the view of `key`.
pub fn deliver(registry: &Registry, key: &str, codec: Codec, packet: MediaPacket) {
    match packet {
        MediaPacket::Configuration { data } => {
            registry.configure(key, &CodecConfig { codec, data });
        }
        MediaPacket::Data {
            keyframe,
            pts,
            data,
        } => registry.frame(
            key,
            Frame {
                data: data.into(),
                keyframe,
                pts,
            },
        ),
    }
}

/// Reads a stream of `codec` (as its header said) until it ends. `None` when the phone closed it
/// cleanly, else why it broke or why it cannot be shown.
pub async fn pump(
    mut reader: PacketReader,
    codec: VideoCodecId,
    registry: &Registry,
    key: &str,
) -> Option<String> {
    let Some(codec) = Codec::from_stream(codec) else {
        return Some(format!(
            "the phone sends {codec:?} video, which Masaya cannot show"
        ));
    };
    loop {
        match reader.next().await {
            Ok(Some(packet)) => deliver(registry, key, codec, packet),
            Ok(None) => return None,
            Err(error) => return Some(error.to_string()),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::test_support::Seen;

    #[test]
    fn configuration_with_its_codec_and_frames_go_to_their_view() {
        let registry = Registry::default();
        registry.open("k");
        let view = Arc::new(Seen::default());
        registry.attach("k", view.clone());
        deliver(
            &registry,
            "k",
            Codec::H265,
            MediaPacket::Configuration { data: vec![0; 4] },
        );
        deliver(
            &registry,
            "k",
            Codec::H265,
            MediaPacket::Data {
                keyframe: true,
                pts: 1,
                data: vec![0; 9],
            },
        );
        assert_eq!(view.calls(), ["config H265 4", "frame 9 true 1"]);
    }
}
