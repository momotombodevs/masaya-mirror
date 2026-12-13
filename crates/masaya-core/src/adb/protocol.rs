//! A client for the adb server's "smart socket" protocol (default `127.0.0.1:5037`).
//!
//! The command line is fine for one-shot commands, but scrcpy needs long-lived byte streams to the
//! phone: a shell for the server process, its video, audio and control sockets, and a file push.
//! This module speaks to the adb server directly for those.
//!
//! Every request is `{length as 4 hex digits}{payload}` and is answered with `OKAY` or with `FAIL`
//! followed by a length-prefixed message. After a `host:transport:<serial>` request, the same
//! connection talks to that device, and a second request (`shell:`, `sync:`, `localabstract:`)
//! turns it into a raw stream.

use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpStream, ToSocketAddrs};

use crate::error::AdbError;

const DEFAULT_ADB_ADDRESS: &str = "127.0.0.1:5037";
const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
/// How long the server may take to answer a request or a finished push.
const REPLY_TIMEOUT: Duration = Duration::from_secs(10);
/// `sync` DATA chunks may carry at most 64 KiB.
const SYNC_CHUNK: usize = 64 * 1024;
/// Longest `sync` failure message read; a longer length means the reply is corrupt.
const MAX_SYNC_FAIL_MESSAGE: usize = 64 * 1024;
/// Longest request the 4-hex-digit length prefix can describe.
const MAX_REQUEST: usize = 0xffff;

#[derive(Debug, Clone)]
pub struct AdbServer {
    address: String,
}

impl Default for AdbServer {
    fn default() -> Self {
        Self::new(DEFAULT_ADB_ADDRESS)
    }
}

impl AdbServer {
    pub fn new(address: impl Into<String>) -> Self {
        Self {
            address: address.into(),
        }
    }

    async fn connect(&self) -> Result<TcpStream, AdbError> {
        connect_with_timeout(&self.address).await
    }

    /// Sends one request on a fresh connection and checks the status.
    async fn request(&self, request: &str) -> Result<TcpStream, AdbError> {
        let mut stream = self.connect().await?;
        send_request(&mut stream, request).await?;
        Ok(stream)
    }

    /// Opens a connection that talks to `serial`: further requests on it go to that device.
    async fn transport(&self, serial: &str) -> Result<TcpStream, AdbError> {
        self.request(&format!("host:transport:{serial}")).await
    }

    /// Starts `command` in a shell on the device and returns the raw output stream. The command
    /// ends when the stream closes; dropping the stream stops it.
    pub(crate) async fn shell_stream(
        &self,
        serial: &str,
        command: &str,
    ) -> Result<TcpStream, AdbError> {
        let mut stream = self.transport(serial).await?;
        send_request(&mut stream, &format!("shell:{command}")).await?;
        Ok(stream)
    }

    /// Runs `command` in a shell and returns everything it printed.
    pub async fn shell(&self, serial: &str, command: &str) -> Result<String, AdbError> {
        let mut stream = self.shell_stream(serial, command).await?;
        let mut out = Vec::new();
        stream.read_to_end(&mut out).await?;
        Ok(String::from_utf8_lossy(&out).into_owned())
    }

    /// Connects to an abstract unix socket on the device (scrcpy's tunnel, in forward mode).
    pub(crate) async fn open_local_abstract(
        &self,
        serial: &str,
        name: &str,
    ) -> Result<TcpStream, AdbError> {
        let mut stream = self.transport(serial).await?;
        send_request(&mut stream, &format!("localabstract:{name}")).await?;
        Ok(stream)
    }

    /// Writes `data` to `remote_path` on the device through the sync protocol.
    pub async fn push(
        &self,
        serial: &str,
        remote_path: &str,
        data: &[u8],
        mode: u32,
        mtime: u32,
    ) -> Result<(), AdbError> {
        let mut stream = self.transport(serial).await?;
        send_request(&mut stream, "sync:").await?;

        let target = format!("{remote_path},{mode}");
        write_sync_header(&mut stream, b"SEND", target.len()).await?;
        stream.write_all(target.as_bytes()).await?;
        for chunk in data.chunks(SYNC_CHUNK) {
            write_sync_header(&mut stream, b"DATA", chunk.len()).await?;
            stream.write_all(chunk).await?;
        }
        stream.write_all(b"DONE").await?;
        stream.write_all(&mtime.to_le_bytes()).await?;
        stream.flush().await?;

        within_reply_timeout(read_sync_reply(&mut stream)).await
    }
}

async fn connect_with_timeout(address: impl ToSocketAddrs) -> Result<TcpStream, AdbError> {
    let stream = tokio::time::timeout(CONNECT_TIMEOUT, TcpStream::connect(address))
        .await
        .map_err(|_| AdbError::TimedOut)?
        .map_err(|error| AdbError::Failed(format!("Could not reach the adb server: {error}")))?;
    stream.set_nodelay(true)?;
    Ok(stream)
}

async fn write_sync_header(
    stream: &mut TcpStream,
    id: &[u8; 4],
    len: usize,
) -> Result<(), AdbError> {
    let len = u32::try_from(len)
        .map_err(|_| AdbError::Failed(format!("sync payload of {len} bytes is too long")))?;
    stream.write_all(id).await?;
    stream.write_all(&len.to_le_bytes()).await?;
    Ok(())
}

async fn within_reply_timeout<T>(
    reply: impl std::future::Future<Output = Result<T, AdbError>>,
) -> Result<T, AdbError> {
    tokio::time::timeout(REPLY_TIMEOUT, reply)
        .await
        .map_err(|_| AdbError::TimedOut)?
}

/// The answer to a finished push: `OKAY`, or `FAIL` and a message whose length is little-endian.
async fn read_sync_reply(stream: &mut TcpStream) -> Result<(), AdbError> {
    let mut id = [0u8; 4];
    let mut len = [0u8; 4];
    stream.read_exact(&mut id).await?;
    stream.read_exact(&mut len).await?;
    match &id {
        b"OKAY" => Ok(()),
        b"FAIL" => {
            let len = (u32::from_le_bytes(len) as usize).min(MAX_SYNC_FAIL_MESSAGE);
            let mut message = vec![0u8; len];
            stream.read_exact(&mut message).await?;
            Err(AdbError::Failed(
                String::from_utf8_lossy(&message).into_owned(),
            ))
        }
        other => Err(AdbError::Failed(format!(
            "unexpected sync reply: {}",
            String::from_utf8_lossy(other)
        ))),
    }
}

/// Sends `request` and waits for the server's `OKAY`.
async fn send_request(stream: &mut TcpStream, request: &str) -> Result<(), AdbError> {
    let prefix = length_prefix(request.len()).ok_or_else(|| {
        AdbError::Failed(format!(
            "adb request of {} bytes is too long",
            request.len()
        ))
    })?;
    let mut frame = Vec::with_capacity(prefix.len() + request.len());
    frame.extend_from_slice(&prefix);
    frame.extend_from_slice(request.as_bytes());
    stream.write_all(&frame).await?;
    stream.flush().await?;
    within_reply_timeout(read_status(stream)).await
}

async fn read_status(stream: &mut TcpStream) -> Result<(), AdbError> {
    let mut status = [0u8; 4];
    stream.read_exact(&mut status).await?;
    match &status {
        b"OKAY" => Ok(()),
        b"FAIL" => {
            let message = read_length_prefixed(stream).await?;
            Err(AdbError::Failed(
                String::from_utf8_lossy(&message).into_owned(),
            ))
        }
        other => Err(AdbError::Failed(format!(
            "unexpected adb reply: {}",
            String::from_utf8_lossy(other)
        ))),
    }
}

/// `len` as the 4 lowercase hex digits that start a request, or `None` when it does not fit.
fn length_prefix(len: usize) -> Option<[u8; 4]> {
    if len > MAX_REQUEST {
        return None;
    }
    let hex = |shift: usize| b"0123456789abcdef"[(len >> shift) & 0xf];
    Some([hex(12), hex(8), hex(4), hex(0)])
}

fn parse_length_prefix(digits: [u8; 4]) -> Option<usize> {
    digits.iter().try_fold(0, |len, digit| {
        let value = char::from(*digit).to_digit(16)?;
        Some(len << 4 | value as usize)
    })
}

/// Reads a payload that starts with its length as 4 hex digits.
async fn read_length_prefixed(stream: &mut TcpStream) -> Result<Vec<u8>, AdbError> {
    let mut len_hex = [0u8; 4];
    stream.read_exact(&mut len_hex).await?;
    let len = parse_length_prefix(len_hex)
        .ok_or_else(|| AdbError::Failed("adb sent a malformed length".into()))?;
    let mut payload = vec![0u8; len];
    stream.read_exact(&mut payload).await?;
    Ok(payload)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::MockAdb;

    #[tokio::test]
    async fn shell_returns_everything_the_command_printed() {
        let mock = MockAdb::new().shell("echo hi", "hi\nthere\n").start().await;
        let out = AdbServer::new(mock.address())
            .shell("R5CT", "echo hi")
            .await
            .unwrap();
        assert_eq!(out, "hi\nthere\n");
    }

    #[tokio::test]
    async fn a_failing_request_surfaces_the_servers_message() {
        let mock = MockAdb::new().start().await;
        let error = AdbServer::new(mock.address())
            .shell("NOPE", "id")
            .await
            .unwrap_err();
        assert!(
            matches!(&error, AdbError::Failed(m) if m.contains("device 'NOPE' not found")),
            "{error:?}"
        );
    }

    #[tokio::test]
    async fn pushes_a_file_in_sync_chunks() {
        let mock = MockAdb::new().start().await;
        // Bigger than one 64 KiB chunk, so the chunking path runs.
        let data: Vec<u8> = (0..150_000u32).map(|n| (n % 251) as u8).collect();
        AdbServer::new(mock.address())
            .push(
                "R5CT",
                "/data/local/tmp/scrcpy-server.jar",
                &data,
                0o100_644,
                1,
            )
            .await
            .unwrap();
        let pushed = mock.pushed();
        assert_eq!(pushed.len(), 1);
        assert_eq!(pushed[0].0, "/data/local/tmp/scrcpy-server.jar,33188");
        assert_eq!(pushed[0].1, data);
    }

    #[tokio::test]
    async fn opens_an_abstract_socket_that_carries_bytes_both_ways() {
        let mock = MockAdb::new()
            .abstract_socket("scrcpy_0000abcd", b"\x00hello")
            .start()
            .await;
        let mut stream = AdbServer::new(mock.address())
            .open_local_abstract("R5CT", "scrcpy_0000abcd")
            .await
            .unwrap();
        let mut greeting = [0u8; 6];
        stream.read_exact(&mut greeting).await.unwrap();
        assert_eq!(&greeting, b"\x00hello");
        stream.write_all(b"ping").await.unwrap();
        stream.shutdown().await.unwrap();
        mock.wait_for_received("scrcpy_0000abcd", 4).await;
        assert_eq!(mock.received("scrcpy_0000abcd"), b"ping");
    }

    #[test]
    fn every_length_that_fits_four_hex_digits_round_trips_and_no_other_does() {
        for len in 0..=MAX_REQUEST {
            let prefix = length_prefix(len).unwrap();
            assert_eq!(prefix, *format!("{len:04x}").as_bytes());
            assert_eq!(parse_length_prefix(prefix), Some(len));
        }
        for len in [MAX_REQUEST + 1, 0x10_0000, usize::MAX] {
            assert_eq!(length_prefix(len), None, "{len}");
        }
    }

    #[test]
    fn only_four_hex_digits_parse_as_a_length() {
        let alphabet = b"09afAF+- gx\0\xff";
        for a in alphabet {
            for b in alphabet {
                for c in alphabet {
                    for d in alphabet {
                        let digits = [*a, *b, *c, *d];
                        let all_hex = digits.iter().all(u8::is_ascii_hexdigit);
                        assert_eq!(parse_length_prefix(digits).is_some(), all_hex, "{digits:?}");
                    }
                }
            }
        }
    }

    #[tokio::test]
    async fn a_request_too_long_for_the_length_prefix_is_refused() {
        let mock = MockAdb::new().start().await;
        let command = "x".repeat(MAX_REQUEST);
        let error = AdbServer::new(mock.address())
            .shell("R5CT", &command)
            .await
            .unwrap_err();
        assert!(
            matches!(&error, AdbError::Failed(m) if m.contains("too long")),
            "{error:?}"
        );
    }

    #[tokio::test]
    async fn an_unreachable_server_is_a_clear_failure() {
        // Port 1 on localhost is closed.
        let error = AdbServer::new("127.0.0.1:1")
            .shell("R5CT", "id")
            .await
            .unwrap_err();
        assert!(
            matches!(&error, AdbError::Failed(m) if m.starts_with("Could not reach the adb server")),
            "{error:?}"
        );
    }
}
