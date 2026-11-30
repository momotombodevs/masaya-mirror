//! Forwards a session's video to its view until the phone stops sending. Runs on a tokio worker
//! (`nsh_core::background`), never on the engine thread.

use masaya_core::scrcpy::VideoCodecId;
use masaya_core::scrcpy::session::PacketReader;
use masaya_core::scrcpy::stream::MediaPacket;

use crate::metrics;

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
            Ok(Some(packet)) => {
                let arrived = metrics::enabled().then(std::time::Instant::now);
                let data = matches!(packet, MediaPacket::Data { .. });
                deliver(registry, key, codec, packet);
                if let Some(arrived) = arrived
                    && data
                {
                    metrics::packet(arrived, std::time::Instant::now());
                }
            }
            Ok(None) => return None,
            Err(error) => return Some(error.to_string()),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use super::*;
    use crate::mirror::sink::FrameSink;

    #[derive(Default)]
    struct Recorder(Mutex<Vec<(Option<Codec>, usize)>>);

    impl FrameSink for Recorder {
        fn configure(&self, config: &CodecConfig) {
            self.0
                .lock()
                .unwrap()
                .push((Some(config.codec), config.data.len()));
        }
        fn frame(&self, data: &[u8], _keyframe: bool, _pts: u64) {
            self.0.lock().unwrap().push((None, data.len()));
        }
    }

    #[test]
    fn configuration_with_its_codec_and_frames_go_to_their_view() {
        let registry = Registry::default();
        registry.open("k");
        let recorder = Arc::new(Recorder::default());
        registry.attach("k", recorder.clone());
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
        assert_eq!(
            *recorder.0.lock().unwrap(),
            [(Some(Codec::H265), 4), (None, 9)]
        );
    }
}
