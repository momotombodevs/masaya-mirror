//! Starting a mirror session: push the server, launch it, connect its sockets and hand back the
//! streams. Closing it hangs up on the server and kills its process on the phone.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use tokio::io::{AsyncReadExt, BufReader};
use tokio::net::tcp::OwnedReadHalf;
use tokio::net::TcpStream;
use tokio::sync::{mpsc, watch};
use tokio::task::JoinHandle;

use super::control::{read_device_message, DeviceMessage};
use super::options::{launch_command, MirrorOptions, Scid, SERVER_REMOTE_PATH};
use super::stream::{read_audio_header, read_video_header, AudioCodec, AudioHeader, VideoCodecId};
use crate::adb::protocol::AdbServer;
use crate::error::AdbError;
use crate::i18n::{Locale, Msg};
use crate::lock;

mod control_handle;
mod reader;
mod server;

use control_handle::MAX_PENDING_CONTROLS;
pub use control_handle::{ControlError, ControlHandle, SendOutcome};
pub use reader::PacketReader;
pub use server::kill_server;

use control_handle::write_controls;
use reader::reader_of;
use server::{spawn_output_drain, Kill, Server};

/// How long the server may take to send a stream's header once every socket is open.
const HEADER_TIMEOUT: Duration = Duration::from_secs(10);
const DUMMY_BYTE_TIMEOUT: Duration = Duration::from_secs(10);
/// A socket that closes often does so just before the server process ends: how long to wait
/// for that end, so the user sees the server's last words rather than an end of file.
const EXIT_GRACE: Duration = Duration::from_millis(500);
/// A regular file with `rw-r--r--`, as `adb push` creates.
const JAR_MODE: u32 = 0o100_644;

#[derive(Debug, Clone, Copy)]
pub struct StartConfig {
    /// How many times to try connecting while the server is still starting.
    pub connect_attempts: u32,
    pub connect_delay: Duration,
    /// How long the whole start may take, from the push to the last header.
    pub timeout: Duration,
    /// The session id. Random when `None`.
    pub scid: Option<Scid>,
}

impl Default for StartConfig {
    fn default() -> Self {
        Self {
            connect_attempts: 100,
            connect_delay: Duration::from_millis(100),
            timeout: Duration::from_secs(30),
            scid: None,
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum SessionError {
    /// `scrcpy-server.jar` is not where it should be.
    #[error("scrcpy-server missing at {0}")]
    ServerMissing(PathBuf),
    /// The server process ended before the sockets were connected.
    #[error("scrcpy server exited prematurely")]
    ServerExited { output: Vec<String> },
    #[error("could not connect to the scrcpy server")]
    ConnectFailed,
    #[error(transparent)]
    Adb(#[from] AdbError),
}

impl SessionError {
    pub fn user_message(&self, locale: Locale) -> String {
        match self {
            Self::ServerMissing(path) => Msg::ScrcpyMissing(&path.to_string_lossy()).text(locale),
            Self::ServerExited { output } => {
                match output.iter().rev().find(|line| !line.trim().is_empty()) {
                    Some(line) => format!("scrcpy server exited prematurely: {}", line.trim()),
                    None => "scrcpy server exited prematurely".to_owned(),
                }
            }
            Self::ConnectFailed => Msg::MirrorStartFailed.text(locale),
            Self::Adb(error) => error.user_message(locale),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VideoInfo {
    pub device_name: Option<String>,
    pub codec: VideoCodecId,
    pub width: u32,
    pub height: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AudioInfo {
    pub codec: AudioCodec,
}

pub struct ScrcpySession {
    pub video: VideoInfo,
    /// The id of this session's server on the phone.
    pub scid: Scid,
    pub audio: Option<AudioInfo>,
    video_reader: Option<PacketReader>,
    audio_reader: Option<PacketReader>,
    control: ControlHandle,
    clipboard: Option<mpsc::UnboundedReceiver<String>>,
    server_exited: watch::Receiver<bool>,
    tasks: Vec<JoinHandle<()>>,
    server: Option<Server>,
}

impl ScrcpySession {
    /// Pushes the server, starts it and connects video, audio (if asked) and control, within
    /// [`StartConfig::timeout`].
    pub async fn start(
        adb: &AdbServer,
        serial: &str,
        server_jar: &Path,
        options: &MirrorOptions,
        config: StartConfig,
    ) -> Result<Self, SessionError> {
        tokio::time::timeout(
            config.timeout,
            Self::launch(adb, serial, server_jar, options, config),
        )
        .await
        .unwrap_or(Err(SessionError::ConnectFailed))
    }

    async fn launch(
        adb: &AdbServer,
        serial: &str,
        server_jar: &Path,
        options: &MirrorOptions,
        config: StartConfig,
    ) -> Result<Self, SessionError> {
        let jar = tokio::fs::read(server_jar)
            .await
            .map_err(|_| SessionError::ServerMissing(server_jar.to_path_buf()))?;
        let mtime = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |elapsed| elapsed.as_secs() as u32);
        adb.push(serial, SERVER_REMOTE_PATH, &jar, JAR_MODE, mtime)
            .await?;

        let scid = config.scid.unwrap_or_else(Scid::random);
        let shell = adb
            .shell_stream(serial, &launch_command(scid, options))
            .await?;

        let server_output = Arc::new(Mutex::new(VecDeque::new()));
        let (exited_tx, exited_rx) = watch::channel(false);
        // Dropped with this future when the start fails, times out or is cancelled (the user went
        // back), so no server is left running on the phone.
        let server = Server {
            drain: spawn_output_drain(shell, server_output.clone(), exited_tx),
            kill: Some(Kill {
                adb: adb.clone(),
                serial: serial.to_owned(),
                scid,
            }),
        };

        match Self::connect(
            adb,
            serial,
            &scid.socket_name(),
            options,
            config,
            &exited_rx,
        )
        .await
        {
            Ok(connected) => Ok(Self {
                video: connected.video,
                scid,
                audio: connected.audio,
                video_reader: Some(connected.video_reader),
                audio_reader: connected.audio_reader,
                control: connected.control,
                clipboard: Some(connected.clipboard),
                server_exited: exited_rx,
                tasks: connected.tasks,
                server: Some(server),
            }),
            Err(error) => {
                drop(server);
                // A server that died explains the failure better than the connection error does.
                let died = matches!(error, SessionError::ConnectFailed | SessionError::Adb(_))
                    && *exited_rx.borrow();
                Err(if died {
                    SessionError::ServerExited {
                        output: lock(&server_output).iter().cloned().collect(),
                    }
                } else {
                    error
                })
            }
        }
    }

    async fn connect(
        adb: &AdbServer,
        serial: &str,
        socket: &str,
        options: &MirrorOptions,
        config: StartConfig,
        exited: &watch::Receiver<bool>,
    ) -> Result<Connected, SessionError> {
        // The server accepts the sockets in a fixed order: video, audio, control. The first one
        // carries a dummy byte, so the client knows the server is really listening. It sends the
        // device name and the codec headers only once all of them are open, so every socket is
        // connected before any header is read (reading the video header first waits forever).
        let mut video = connect_socket(adb, serial, socket, config, exited, true).await?;
        let audio = if options.audio_enabled {
            Some(connect_socket(adb, serial, socket, config, exited, false).await?)
        } else {
            None
        };
        let control = connect_socket(adb, serial, socket, config, exited, false).await?;

        let header = read_header(read_video_header(&mut video, true), exited).await?;
        let mut audio_reader = None;
        let mut audio_info = None;
        if let Some(mut audio) = audio {
            if let AudioHeader::Codec(codec) =
                read_header(read_audio_header(&mut audio), exited).await?
            {
                audio_info = Some(AudioInfo { codec });
                audio_reader = Some(reader_of(audio));
            }
            // Disabled or errored: the phone cannot capture audio. Mirror without it.
        }

        let (control_read, control_write) = control.into_split();
        let (tx, rx) = mpsc::channel(MAX_PENDING_CONTROLS);
        let (clipboard_tx, clipboard) = mpsc::unbounded_channel();

        Ok(Connected {
            video: VideoInfo {
                device_name: header.device_name,
                codec: header.codec,
                width: header.width,
                height: header.height,
            },
            audio: audio_info,
            video_reader: reader_of(video),
            audio_reader,
            control: ControlHandle { tx },
            clipboard,
            tasks: vec![
                tokio::spawn(write_controls(control_write, rx)),
                tokio::spawn(read_device_messages(control_read, clipboard_tx)),
            ],
        })
    }

    pub fn take_video(&mut self) -> Option<PacketReader> {
        self.video_reader.take()
    }

    pub fn take_audio(&mut self) -> Option<PacketReader> {
        self.audio_reader.take()
    }

    /// Text the phone copied, when clipboard sync is on.
    pub fn take_clipboard(&mut self) -> Option<mpsc::UnboundedReceiver<String>> {
        self.clipboard.take()
    }

    pub fn control(&self) -> ControlHandle {
        self.control.clone()
    }

    /// Turns `true` when the server process ends (the phone was unplugged, or the user quit).
    pub fn exited(&self) -> watch::Receiver<bool> {
        self.server_exited.clone()
    }

    /// Stops the session: closes every socket, then kills the server on the phone, giving up
    /// after a couple of seconds when the phone does not answer. Dropping the session instead
    /// closes the sockets and kills the server in the background when a Tokio runtime is
    /// current.
    pub async fn shutdown(mut self) {
        let server = self.server.take();
        drop(self);
        if let Some(server) = server {
            server.stop().await;
        }
    }
}

impl Drop for ScrcpySession {
    fn drop(&mut self) {
        for task in &self.tasks {
            task.abort();
        }
    }
}

struct Connected {
    video: VideoInfo,
    audio: Option<AudioInfo>,
    video_reader: PacketReader,
    audio_reader: Option<PacketReader>,
    control: ControlHandle,
    clipboard: mpsc::UnboundedReceiver<String>,
    tasks: Vec<JoinHandle<()>>,
}

/// Reads a stream's header, giving up after [`HEADER_TIMEOUT`] or when the server ends. A
/// failure waits a moment for the server to end, so `start` can report why it did.
async fn read_header<T>(
    read: impl std::future::Future<Output = Result<T, AdbError>>,
    exited: &watch::Receiver<bool>,
) -> Result<T, SessionError> {
    let mut exited = exited.clone();
    let outcome = tokio::select! {
        result = tokio::time::timeout(HEADER_TIMEOUT, read) => match result {
            Ok(result) => result.map_err(SessionError::from),
            Err(_) => Err(SessionError::ConnectFailed),
        },
        _ = exited.wait_for(|ended| *ended) => Err(SessionError::ConnectFailed),
    };
    if outcome.is_err() && !*exited.borrow() {
        let _ = tokio::time::timeout(EXIT_GRACE, exited.wait_for(|ended| *ended)).await;
    }
    outcome
}

/// Connects to the server's abstract socket, retrying while it starts. With `expect_dummy`, the
/// connection only counts once the dummy byte arrives: adb accepts connections before the server
/// is listening, and then closes them.
async fn connect_socket(
    adb: &AdbServer,
    serial: &str,
    socket: &str,
    config: StartConfig,
    exited: &watch::Receiver<bool>,
    expect_dummy: bool,
) -> Result<TcpStream, SessionError> {
    let mut exited = exited.clone();
    for _ in 0..config.connect_attempts {
        if *exited.borrow() {
            return Err(SessionError::ConnectFailed);
        }
        if let Ok(mut stream) = adb.open_local_abstract(serial, socket).await {
            if !expect_dummy
                || matches!(
                    tokio::time::timeout(DUMMY_BYTE_TIMEOUT, stream.read_u8()).await,
                    Ok(Ok(_))
                )
            {
                return Ok(stream);
            }
        }
        tokio::select! {
            () = tokio::time::sleep(config.connect_delay) => {}
            _ = exited.changed() => {}
        }
    }
    Err(SessionError::ConnectFailed)
}

async fn read_device_messages(socket: OwnedReadHalf, clipboard: mpsc::UnboundedSender<String>) {
    let mut socket = BufReader::new(socket);
    while let Ok(Some(message)) = read_device_message(&mut socket).await {
        if let DeviceMessage::Clipboard(text) = message {
            if clipboard.send(text).is_err() {
                return;
            }
        }
    }
}

#[cfg(test)]
mod tests;
