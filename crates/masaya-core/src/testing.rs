//! Test helpers: a fake adb server that speaks enough of the smart-socket protocol to exercise the
//! client and the scrcpy session with no phone and no `adb` binary, scratch directories, and a
//! touch message.

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

use crate::scrcpy::ControlMessage;

/// A fresh, empty directory under the system's temporary folder, removed when dropped.
pub(crate) struct ScratchDir(PathBuf);

impl ScratchDir {
    pub(crate) fn new(label: &str) -> Self {
        static COUNTER: AtomicU32 = AtomicU32::new(0);
        let path = std::env::temp_dir().join(format!(
            "masaya-{label}-{}-{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }

    pub(crate) fn path(&self) -> &Path {
        &self.0
    }

    pub(crate) fn file(&self, name: &str, contents: &str, executable: bool) -> PathBuf {
        let path = self.0.join(name);
        std::fs::write(&path, contents).unwrap();
        #[cfg(unix)]
        if executable {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        path
    }
}

impl Drop for ScratchDir {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.0).ok();
    }
}

pub(crate) fn touch(action: u8) -> ControlMessage {
    ControlMessage::Touch {
        action,
        pointer_id: -1,
        pointer_x: 540,
        pointer_y: 960,
        video_width: 1080,
        video_height: 1920,
        pressure: 1.0,
        buttons: 1,
        action_button: 0,
    }
}

#[derive(Default)]
struct Script {
    /// Output of `shell:<command>`, keyed by the command. The command ends right after it.
    shells: HashMap<String, Vec<u8>>,
    /// Like `shells`, but the command keeps running until the client hangs up.
    running_shells: HashMap<String, (Vec<u8>, Option<Duration>)>,
    /// What each connection to a `localabstract:<name>` socket sends as soon as it opens. The
    /// first connection gets the first entry, and so on, like the server accepting in order.
    sockets: Mutex<HashMap<String, VecDeque<Vec<u8>>>>,
    /// Connections to a socket that are refused before it starts to work (the server is booting).
    refusals: Mutex<HashMap<String, u32>>,
    /// Sockets that behave like the real scrcpy server: the first connection gets its first byte
    /// (the dummy byte) at once and the rest only once every scripted connection is open, as the
    /// server sends the device meta and codec header after accepting video, audio and control.
    accept_all_first: Mutex<Vec<String>>,
    /// Connections opened so far, by socket name.
    connections: Mutex<HashMap<String, usize>>,
}

#[derive(Default)]
struct Recorded {
    /// `(path,mode)` and contents of every sync push.
    pushed: Vec<(String, Vec<u8>)>,
    /// Bytes the client wrote to each abstract socket.
    received: HashMap<String, Vec<u8>>,
    /// Every request the server saw, in order.
    requests: Vec<String>,
    /// Commands whose client hung up while they were still running.
    closed_shells: Vec<String>,
    /// Abstract sockets whose client stopped writing (shut down or closed its end), once each.
    closed_sockets: Vec<String>,
}

pub(crate) struct MockAdbBuilder {
    script: Script,
}

pub(crate) struct MockAdb {
    address: String,
    recorded: Arc<Mutex<Recorded>>,
}

impl MockAdb {
    #[allow(clippy::new_ret_no_self)]
    pub(crate) fn new() -> MockAdbBuilder {
        MockAdbBuilder {
            script: Script::default(),
        }
    }

    pub(crate) fn address(&self) -> String {
        self.address.clone()
    }

    pub(crate) fn pushed(&self) -> Vec<(String, Vec<u8>)> {
        self.recorded.lock().unwrap().pushed.clone()
    }

    pub(crate) fn received(&self, socket: &str) -> Vec<u8> {
        self.recorded
            .lock()
            .unwrap()
            .received
            .get(socket)
            .cloned()
            .unwrap_or_default()
    }

    /// Connections to abstract sockets whose client shut down its writing side or closed.
    pub(crate) fn closed_sockets(&self) -> Vec<String> {
        self.recorded.lock().unwrap().closed_sockets.clone()
    }

    /// Commands that were still running when their client hung up.
    pub(crate) fn closed_shells(&self) -> Vec<String> {
        self.recorded.lock().unwrap().closed_shells.clone()
    }

    pub(crate) fn requests(&self) -> Vec<String> {
        self.recorded.lock().unwrap().requests.clone()
    }

    /// Waits until at least `len` bytes arrived on `socket` (or fails after two seconds).
    pub(crate) async fn wait_for_received(&self, socket: &str, len: usize) {
        for _ in 0..200 {
            if self.received(socket).len() >= len {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!(
            "socket {socket} received {} of {len} bytes",
            self.received(socket).len()
        );
    }
}

impl MockAdbBuilder {
    pub(crate) fn shell(mut self, command: &str, output: &str) -> Self {
        self.script
            .shells
            .insert(command.to_owned(), output.as_bytes().to_vec());
        self
    }

    /// A command that keeps running after printing `banner`, until the client closes it.
    pub(crate) fn running_shell(mut self, command: &str, banner: &str) -> Self {
        self.script
            .running_shells
            .insert(command.to_owned(), (banner.as_bytes().to_vec(), None));
        self
    }

    /// A command that prints `banner`, runs for `lifetime` and then ends by itself.
    pub(crate) fn shell_ending_after(
        mut self,
        command: &str,
        banner: &str,
        lifetime: Duration,
    ) -> Self {
        self.script.running_shells.insert(
            command.to_owned(),
            (banner.as_bytes().to_vec(), Some(lifetime)),
        );
        self
    }

    /// Adds one connection to `name`; call it again for the next connection.
    pub(crate) fn abstract_socket(self, name: &str, greeting: &[u8]) -> Self {
        self.script
            .sockets
            .lock()
            .unwrap()
            .entry(name.to_owned())
            .or_default()
            .push_back(greeting.to_vec());
        self
    }

    /// The first connection to `name` gets its greeting past the first byte only once every
    /// scripted connection to `name` is open (see `Script::accept_all_first`).
    pub(crate) fn accept_all_before_sending(self, name: &str) -> Self {
        self.script
            .accept_all_first
            .lock()
            .unwrap()
            .push(name.to_owned());
        self
    }

    /// Refuses the first `count` connections to `name`, as when the server is still starting.
    pub(crate) fn refuse_first(self, name: &str, count: u32) -> Self {
        self.script
            .refusals
            .lock()
            .unwrap()
            .insert(name.to_owned(), count);
        self
    }

    pub(crate) async fn start(self) -> MockAdb {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap().to_string();
        let script = Arc::new(self.script);
        let recorded = Arc::new(Mutex::new(Recorded::default()));
        let (script_for_task, recorded_for_task) = (script.clone(), recorded.clone());
        tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                let (script, recorded) = (script_for_task.clone(), recorded_for_task.clone());
                tokio::spawn(async move {
                    let _ = serve(stream, &script, &recorded).await;
                });
            }
        });
        MockAdb { address, recorded }
    }
}

async fn read_request(stream: &mut TcpStream) -> std::io::Result<String> {
    let mut len_hex = [0u8; 4];
    stream.read_exact(&mut len_hex).await?;
    let len = usize::from_str_radix(std::str::from_utf8(&len_hex).unwrap(), 16).unwrap();
    let mut payload = vec![0u8; len];
    stream.read_exact(&mut payload).await?;
    Ok(String::from_utf8(payload).unwrap())
}

async fn fail(stream: &mut TcpStream, message: &str) -> std::io::Result<()> {
    stream
        .write_all(format!("FAIL{:04x}{message}", message.len()).as_bytes())
        .await
}

async fn serve(
    mut stream: TcpStream,
    script: &Script,
    recorded: &Mutex<Recorded>,
) -> std::io::Result<()> {
    let mut device: Option<String> = None;
    loop {
        let request = read_request(&mut stream).await?;
        recorded.lock().unwrap().requests.push(request.clone());

        if let Some(serial) = request.strip_prefix("host:transport:") {
            if serial == "NOPE" {
                return fail(&mut stream, &format!("device '{serial}' not found")).await;
            }
            device = Some(serial.to_owned());
            stream.write_all(b"OKAY").await?;
            continue;
        }
        if device.is_none() {
            return fail(&mut stream, "no transport selected").await;
        }
        if let Some(command) = request.strip_prefix("shell:") {
            if let Some((banner, lifetime)) = script.running_shells.get(command) {
                stream.write_all(b"OKAY").await?;
                stream.write_all(banner).await?;
                let hang_up = async {
                    let mut sink = [0u8; 64];
                    while stream.read(&mut sink).await? > 0 {}
                    Ok::<_, std::io::Error>(())
                };
                match lifetime {
                    // Ends by itself, like a server whose phone was unplugged.
                    Some(lifetime) => {
                        let _ = tokio::time::timeout(*lifetime, hang_up).await;
                    }
                    None => {
                        hang_up.await?;
                    }
                }
                recorded
                    .lock()
                    .unwrap()
                    .closed_shells
                    .push(command.to_owned());
                return Ok(());
            }
            match script.shells.get(command) {
                Some(output) => {
                    stream.write_all(b"OKAY").await?;
                    stream.write_all(output).await?;
                }
                None => return fail(&mut stream, &format!("unscripted shell: {command}")).await,
            }
            return Ok(());
        }
        if let Some(name) = request.strip_prefix("localabstract:") {
            let refused = {
                let mut refusals = script.refusals.lock().unwrap();
                match refusals.get_mut(name) {
                    Some(left) if *left > 0 => {
                        *left -= 1;
                        true
                    }
                    _ => false,
                }
            };
            if refused {
                return fail(&mut stream, "closed").await;
            }
            let greeting = script
                .sockets
                .lock()
                .unwrap()
                .get_mut(name)
                .and_then(VecDeque::pop_front);
            // Only the first connection to a held socket waits for the others.
            let first = {
                let mut connections = script.connections.lock().unwrap();
                let opened = connections.entry(name.to_owned()).or_default();
                *opened += 1;
                *opened == 1
                    && script
                        .accept_all_first
                        .lock()
                        .unwrap()
                        .iter()
                        .any(|held| held == name)
            };
            let Some(greeting) = greeting else {
                return fail(&mut stream, &format!("unscripted socket: {name}")).await;
            };
            stream.write_all(b"OKAY").await?;
            if first && !greeting.is_empty() {
                stream.write_all(&greeting[..1]).await?;
                loop {
                    let open = script
                        .sockets
                        .lock()
                        .unwrap()
                        .get(name)
                        .is_none_or(VecDeque::is_empty);
                    if open {
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
                stream.write_all(&greeting[1..]).await?;
            } else {
                stream.write_all(&greeting).await?;
            }
            let mut buffer = [0u8; 4096];
            loop {
                let read = stream.read(&mut buffer).await?;
                if read == 0 {
                    recorded
                        .lock()
                        .unwrap()
                        .closed_sockets
                        .push(name.to_owned());
                    return Ok(());
                }
                recorded
                    .lock()
                    .unwrap()
                    .received
                    .entry(name.to_owned())
                    .or_default()
                    .extend_from_slice(&buffer[..read]);
            }
        }
        if request == "sync:" {
            stream.write_all(b"OKAY").await?;
            return serve_sync(&mut stream, recorded).await;
        }
        return fail(&mut stream, &format!("unsupported request: {request}")).await;
    }
}

async fn serve_sync(stream: &mut TcpStream, recorded: &Mutex<Recorded>) -> std::io::Result<()> {
    let mut id = [0u8; 4];
    let mut len = [0u8; 4];
    stream.read_exact(&mut id).await?;
    stream.read_exact(&mut len).await?;
    assert_eq!(&id, b"SEND");
    let mut target = vec![0u8; u32::from_le_bytes(len) as usize];
    stream.read_exact(&mut target).await?;

    let mut contents = Vec::new();
    loop {
        stream.read_exact(&mut id).await?;
        stream.read_exact(&mut len).await?;
        match &id {
            b"DATA" => {
                let mut chunk = vec![0u8; u32::from_le_bytes(len) as usize];
                stream.read_exact(&mut chunk).await?;
                contents.extend_from_slice(&chunk);
            }
            b"DONE" => break,
            other => panic!("unexpected sync id {other:?}"),
        }
    }
    recorded
        .lock()
        .unwrap()
        .pushed
        .push((String::from_utf8(target).unwrap(), contents));
    stream.write_all(b"OKAY\0\0\0\0").await
}
