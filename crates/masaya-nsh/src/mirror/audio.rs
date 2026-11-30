//! The phone's audio, apart from how it sounds: scrcpy's raw PCM (`audio_codec=raw`) checked
//! into whole frames, and [`Timeline`], which decides when each packet plays so the audio stays
//! a few tens of milliseconds behind the phone.
//!
//! Times are counted in frames (1/48000 s) on the player's clock. The phone's timestamps are not
//! used: its packets are played back to back, and the queue ahead of the clock is what is kept
//! in bounds, which also absorbs the drift between the two clocks.

use std::future::Future;

use masaya_core::AdbError;
use masaya_core::scrcpy::session::PacketReader;
use masaya_core::scrcpy::stream::MediaPacket;
use thiserror::Error;

/// scrcpy's raw audio: 48 kHz, two interleaved 16-bit little-endian channels.
pub const SAMPLE_RATE: u32 = 48_000;
pub const CHANNELS: u32 = 2;
pub const BITS_PER_SAMPLE: u32 = 16;
pub const BYTES_PER_FRAME: usize = (CHANNELS * BITS_PER_SAMPLE / 8) as usize;
/// What the server reads at a time: 5 ms.
pub const READ_FRAMES: usize = 240;
/// A packet longer than a second of audio is not one the server sends.
const MAX_PACKET_BYTES: usize = SAMPLE_RATE as usize * BYTES_PER_FRAME;

const fn ms(millis: i64) -> i64 {
    millis * SAMPLE_RATE as i64 / 1000
}

/// How far ahead of the clock playback starts, and again after the queue ran dry.
pub const MIN_LEAD: i64 = ms(40);
/// Each time the queue runs dry the lead grows by this, up to [`MAX_LEAD`]: a network that
/// stalls often gets a little more cushion instead of a gap every time.
const LEAD_STEP: i64 = ms(20);
const MAX_LEAD: i64 = ms(160);
/// After this long without the queue running dry, the lead comes down a step.
const DECAY_AFTER: i64 = ms(5_000);
/// A packet due sooner than this would reach the output late: it counts as a dry queue.
const MIN_AHEAD: i64 = ms(10);
/// More than this queued (a burst after a stall, or the phone's clock running faster) is
/// dropped, back to the lead.
pub const MAX_QUEUED: i64 = ms(250);
const _: () = assert!(MAX_LEAD < MAX_QUEUED);

#[derive(Debug, Error, PartialEq, Eq)]
pub enum AudioError {
    #[error("audio packet of {0} bytes is not whole 16-bit stereo frames")]
    PartialFrame(usize),
    #[error("audio packet of {0} bytes is longer than a second")]
    TooLong(usize),
}

/// A packet of whole PCM frames, at most a second long.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pcm(Vec<u8>);

impl Pcm {
    pub fn new(data: Vec<u8>) -> Result<Self, AudioError> {
        if data.len() > MAX_PACKET_BYTES {
            return Err(AudioError::TooLong(data.len()));
        }
        if !data.len().is_multiple_of(BYTES_PER_FRAME) {
            return Err(AudioError::PartialFrame(data.len()));
        }
        Ok(Self(data))
    }

    pub fn bytes(&self) -> &[u8] {
        &self.0
    }

    pub fn frames(&self) -> i64 {
        (self.0.len() / BYTES_PER_FRAME) as i64
    }
}

/// What to do with a packet on the player's clock.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Place {
    /// Play it right after the previous packet.
    Next(i64),
    /// The first packet, or the queue ran dry: a short silence, then this.
    AfterGap(i64),
    /// Too much was queued: drop it, then play this.
    Flush(i64),
    /// The lead came down: this packet is dropped to shorten the queue.
    Skip,
}

impl Place {
    pub fn at(self) -> Option<i64> {
        match self {
            Self::Next(at) | Self::AfterGap(at) | Self::Flush(at) => Some(at),
            Self::Skip => None,
        }
    }
}

/// [`Timeline::plan`] says where a packet goes; [`Timeline::played`] records it once the
/// player took it, so a packet the player refused changes nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Timeline {
    /// When the frame after the last packet plays. `None` before the first packet.
    next: Option<i64>,
    lead: i64,
    /// When the lead last changed.
    since: i64,
    /// Frames still to drop since the lead came down.
    trim: i64,
}

impl Default for Timeline {
    fn default() -> Self {
        Self {
            next: None,
            lead: MIN_LEAD,
            since: 0,
            trim: 0,
        }
    }
}

impl Timeline {
    /// Where a packet of `frames` frames goes, the clock being at `now`.
    pub fn plan(&self, now: i64, frames: i64) -> Place {
        match self.next {
            None => Place::AfterGap(now + self.lead),
            Some(next) if next - now < MIN_AHEAD => {
                Place::AfterGap(now + (self.lead + LEAD_STEP).min(MAX_LEAD))
            }
            Some(next) if next + frames - now > MAX_QUEUED => Place::Flush(now + self.lead),
            Some(_) if self.trim >= frames => Place::Skip,
            Some(next) => Place::Next(next),
        }
    }

    /// The player took the packet `plan` placed.
    pub fn played(&mut self, place: Place, now: i64, frames: i64) {
        match place {
            Place::Skip => self.trim -= frames,
            Place::Next(at) => {
                self.next = Some(at + frames);
                if self.lead > MIN_LEAD && now - self.since >= DECAY_AFTER {
                    self.lead -= LEAD_STEP;
                    self.trim += LEAD_STEP;
                    self.since = now;
                }
            }
            Place::AfterGap(at) | Place::Flush(at) => {
                self.next = Some(at + frames);
                self.lead = at - now;
                self.since = now;
                self.trim = 0;
            }
        }
    }

    pub fn lead(&self) -> i64 {
        self.lead
    }
}

/// A time of `value / timescale` seconds (a `CMTime`) in frames. Zero for a timescale that
/// cannot be one.
pub fn frames_at(value: i64, timescale: i32) -> i64 {
    if timescale <= 0 {
        return 0;
    }
    (i128::from(value) * i128::from(SAMPLE_RATE) / i128::from(timescale)) as i64
}

/// What plays the audio. Called from the pump's thread; must not block.
pub trait AudioOutput: Send {
    fn play(&self, pcm: Pcm);
}

/// Where the pump reads packets: the session's audio socket, or a script in tests.
pub trait Packets: Send {
    fn next(&mut self) -> impl Future<Output = Result<Option<MediaPacket>, AdbError>> + Send;
}

impl Packets for PacketReader {
    fn next(&mut self) -> impl Future<Output = Result<Option<MediaPacket>, AdbError>> + Send {
        PacketReader::next(self)
    }
}

/// Hands one packet to the output. Raw PCM has no codec configuration, so one is ignored.
pub fn deliver(output: &impl AudioOutput, packet: MediaPacket) -> Result<(), AudioError> {
    match packet {
        MediaPacket::Configuration { .. } => Ok(()),
        MediaPacket::Data { data, .. } if data.is_empty() => Ok(()),
        MediaPacket::Data { data, .. } => {
            output.play(Pcm::new(data)?);
            Ok(())
        }
    }
}

/// Plays the stream until it ends. A bad packet is skipped, so the socket keeps being read and
/// the server never stalls on it; whatever happens here, the video goes on.
pub async fn pump(mut packets: impl Packets, output: impl AudioOutput) {
    let mut bad = 0u64;
    loop {
        match packets.next().await {
            Ok(Some(packet)) => {
                if let Err(error) = deliver(&output, packet) {
                    if bad == 0 {
                        log::warn!("mirror: audio packet skipped: {error}");
                    }
                    bad += 1;
                }
            }
            Ok(None) => {
                log::info!("mirror: audio ended ({bad} bad packets)");
                return;
            }
            Err(error) => {
                log::warn!("mirror: audio stream broke: {error}");
                return;
            }
        }
    }
}

/// Reads and drops every packet until the stream ends: audio that cannot play still has to
/// leave the socket, or the server could block on it.
pub async fn drain(mut packets: impl Packets) {
    while let Ok(Some(_)) = packets.next().await {}
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;
    use std::sync::{Arc, Mutex};

    use masaya_core::scrcpy::stream::read_packet;

    use super::*;

    const READ_BYTES: usize = READ_FRAMES * BYTES_PER_FRAME;
    const PACKET: i64 = READ_FRAMES as i64;

    fn place(timeline: &mut Timeline, now: i64, frames: i64) -> Place {
        let place = timeline.plan(now, frames);
        timeline.played(place, now, frames);
        place
    }

    #[test]
    fn a_packet_must_hold_whole_frames_and_at_most_a_second() {
        assert_eq!(Pcm::new(vec![0; READ_BYTES]).unwrap().frames(), PACKET);
        assert_eq!(Pcm::new(vec![]).unwrap().frames(), 0);
        assert_eq!(Pcm::new(vec![0; 6]), Err(AudioError::PartialFrame(6)));
        assert!(Pcm::new(vec![0; 192_000]).is_ok());
        assert_eq!(
            Pcm::new(vec![0; 192_004]),
            Err(AudioError::TooLong(192_004))
        );
    }

    #[test]
    fn the_first_packet_plays_one_lead_from_now_and_the_rest_follow_it() {
        let mut timeline = Timeline::default();
        assert_eq!(
            place(&mut timeline, 1_000, PACKET),
            Place::AfterGap(1_000 + MIN_LEAD)
        );
        assert_eq!(
            place(&mut timeline, 1_240, PACKET),
            Place::Next(1_240 + MIN_LEAD)
        );
        assert_eq!(
            place(&mut timeline, 1_300, PACKET),
            Place::Next(1_480 + MIN_LEAD)
        );
    }

    #[test]
    fn a_packet_the_player_refused_leaves_the_timeline_as_it_was() {
        let mut timeline = Timeline::default();
        place(&mut timeline, 0, PACKET);
        let before = timeline;
        let refused = timeline.plan(100, PACKET);
        assert_eq!(timeline, before);
        assert_eq!(timeline.plan(100, PACKET), refused);
    }

    #[test]
    fn a_dry_queue_starts_again_with_a_longer_lead_up_to_a_cap() {
        let mut timeline = Timeline::default();
        place(&mut timeline, 0, PACKET);
        let late = MIN_LEAD + 1_000;
        assert_eq!(
            place(&mut timeline, late, PACKET),
            Place::AfterGap(late + MIN_LEAD + LEAD_STEP)
        );
        let mut now = late;
        for _ in 0..20 {
            now += 10_000;
            place(&mut timeline, now, PACKET);
        }
        assert_eq!(timeline.lead(), MAX_LEAD);
    }

    #[test]
    fn a_steady_stream_brings_the_lead_back_down_by_dropping_a_step_of_audio() {
        let mut timeline = Timeline::default();
        place(&mut timeline, 0, PACKET);
        let mut now = MIN_LEAD + 1_000;
        place(&mut timeline, now, PACKET);
        assert_eq!(timeline.lead(), MIN_LEAD + LEAD_STEP);

        let mut skipped = 0;
        let mut queued = Vec::new();
        while now < 3 * DECAY_AFTER {
            now += PACKET;
            match place(&mut timeline, now, PACKET) {
                Place::Skip => skipped += 1,
                Place::Next(at) => queued.push(at - now),
                other => panic!("a steady stream only plays or trims, got {other:?}"),
            }
        }
        assert_eq!(timeline.lead(), MIN_LEAD);
        assert_eq!(skipped, LEAD_STEP / PACKET);
        assert_eq!(queued.last(), Some(&MIN_LEAD));
    }

    #[test]
    fn a_packet_due_too_soon_counts_as_a_dry_queue() {
        let mut timeline = Timeline::default();
        place(&mut timeline, 0, PACKET);
        let now = MIN_LEAD + PACKET - MIN_AHEAD + 1;
        assert!(matches!(
            place(&mut timeline, now, PACKET),
            Place::AfterGap(_)
        ));
    }

    #[test]
    fn a_burst_beyond_the_limit_is_dropped_back_to_the_lead() {
        let mut timeline = Timeline::default();
        let mut flushed = None;
        for _ in 0..100 {
            if let Place::Flush(at) = place(&mut timeline, 0, PACKET) {
                flushed = Some(at);
                break;
            }
        }
        assert_eq!(flushed, Some(MIN_LEAD));
        assert_eq!(
            place(&mut timeline, 0, PACKET),
            Place::Next(MIN_LEAD + PACKET)
        );
    }

    #[test]
    fn clock_times_become_frames() {
        assert_eq!(frames_at(1, 1), 48_000);
        assert_eq!(frames_at(500_000_000, 1_000_000_000), 24_000);
        assert!(frames_at(i64::MAX, 1_000_000_000) > 0);
        assert_eq!(frames_at(5, 0), 0);
    }

    /// Keeps what it is given and places it on a simulated clock.
    #[derive(Default)]
    struct Speaker {
        played: Mutex<Vec<u8>>,
        places: Mutex<Vec<Place>>,
        timeline: Mutex<Timeline>,
        now: Mutex<i64>,
    }

    impl AudioOutput for Arc<Speaker> {
        fn play(&self, pcm: Pcm) {
            let now = *self.now.lock().unwrap();
            let placed = place(&mut self.timeline.lock().unwrap(), now, pcm.frames());
            self.places.lock().unwrap().push(placed);
            self.played.lock().unwrap().extend_from_slice(pcm.bytes());
        }
    }

    /// A 1 kHz tone, as the phone would send it: 16-bit little-endian, both channels alike.
    fn tone(frames: usize) -> Vec<u8> {
        (0..frames)
            .flat_map(|i| {
                let phase = i as f64 * 1_000.0 / f64::from(SAMPLE_RATE);
                let sample = ((phase * std::f64::consts::TAU).sin() * 16_000.0) as i16;
                let bytes = sample.to_le_bytes();
                [bytes[0], bytes[1], bytes[0], bytes[1]]
            })
            .collect()
    }

    /// A packet as the server writes it: `pts` (with flags), length, payload.
    fn wire(pts_and_flags: u64, data: &[u8]) -> Vec<u8> {
        let mut out = pts_and_flags.to_be_bytes().to_vec();
        out.extend_from_slice(&(data.len() as u32).to_be_bytes());
        out.extend_from_slice(data);
        out
    }

    /// The server's bytes, read back as the session's socket would be.
    struct Wire(Cursor<Vec<u8>>);

    impl Packets for Wire {
        fn next(&mut self) -> impl Future<Output = Result<Option<MediaPacket>, AdbError>> + Send {
            read_packet(&mut self.0)
        }
    }

    impl Packets for &mut Wire {
        fn next(&mut self) -> impl Future<Output = Result<Option<MediaPacket>, AdbError>> + Send {
            read_packet(&mut self.0)
        }
    }

    #[tokio::test]
    async fn a_tone_off_the_wire_plays_whole_and_gapless() {
        let pcm = tone(20 * READ_FRAMES);
        let mut stream = Vec::new();
        for (index, chunk) in pcm.chunks(READ_BYTES).enumerate() {
            stream.extend(wire(index as u64 * 5_000, chunk));
        }
        let speaker = Arc::new(Speaker::default());
        let mut packets = Wire(Cursor::new(stream));
        while let Some(packet) = packets.next().await.unwrap() {
            deliver(&speaker, packet).unwrap();
            *speaker.now.lock().unwrap() += PACKET;
        }
        assert_eq!(*speaker.played.lock().unwrap(), pcm);
        let places = speaker.places.lock().unwrap();
        assert_eq!(places.len(), 20);
        assert_eq!(places[0], Place::AfterGap(MIN_LEAD));
        for (index, place) in places.iter().enumerate().skip(1) {
            assert_eq!(*place, Place::Next(MIN_LEAD + index as i64 * PACKET));
        }
    }

    #[tokio::test]
    async fn the_pump_skips_a_bad_packet_plays_the_next_and_ends_with_the_stream() {
        let good = tone(READ_FRAMES);
        let mut stream = wire(0, &[1, 2, 3]);
        stream.extend(wire(5_000, &good));
        let speaker = Arc::new(Speaker::default());
        pump(Wire(Cursor::new(stream)), speaker.clone()).await;
        assert_eq!(*speaker.played.lock().unwrap(), good);
    }

    #[tokio::test]
    async fn draining_reads_the_stream_to_its_end() {
        let mut stream = wire(0, &[1, 2, 3]);
        stream.extend(wire(5_000, &tone(READ_FRAMES)));
        let len = stream.len() as u64;
        let mut packets = Wire(Cursor::new(stream));
        drain(&mut packets).await;
        assert_eq!(packets.0.position(), len);
    }

    #[test]
    fn configuration_and_empty_packets_play_nothing_and_a_partial_frame_is_an_error() {
        let speaker = Arc::new(Speaker::default());
        deliver(&speaker, MediaPacket::Configuration { data: vec![1, 2] }).unwrap();
        let data = |data| MediaPacket::Data {
            keyframe: false,
            pts: 0,
            data,
        };
        deliver(&speaker, data(vec![])).unwrap();
        assert!(speaker.places.lock().unwrap().is_empty());
        assert_eq!(
            deliver(&speaker, data(vec![0; 3])),
            Err(AudioError::PartialFrame(3))
        );
        assert!(speaker.played.lock().unwrap().is_empty());
    }
}
