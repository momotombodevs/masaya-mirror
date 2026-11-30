//! The media sockets, read packet by packet.

use tokio::io::BufReader;
use tokio::net::tcp::{OwnedReadHalf, OwnedWriteHalf};
use tokio::net::TcpStream;

use crate::error::AdbError;
use crate::scrcpy::stream::{read_packet, MediaPacket};

/// Reads packets off one of the media sockets.
pub struct PacketReader {
    inner: BufReader<OwnedReadHalf>,
    /// Never written, only kept: dropping a write half shuts the socket down for writing, adb
    /// then closes the device's end and the server stops streaming.
    _write: OwnedWriteHalf,
}

impl PacketReader {
    /// The next packet, or `None` when the device closed the stream.
    pub async fn next(&mut self) -> Result<Option<MediaPacket>, AdbError> {
        read_packet(&mut self.inner).await
    }
}

pub(super) fn reader_of(stream: TcpStream) -> PacketReader {
    let (read, write) = stream.into_split();
    PacketReader {
        inner: BufReader::with_capacity(256 * 1024, read),
        _write: write,
    }
}
