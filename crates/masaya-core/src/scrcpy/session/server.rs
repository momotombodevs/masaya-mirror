//! The server process on the phone: its output, and stopping it.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::io::AsyncReadExt;
use tokio::net::TcpStream;
use tokio::sync::watch;
use tokio::task::JoinHandle;

use crate::adb::protocol::AdbServer;
use crate::lock;
use crate::scrcpy::options::Scid;

/// How many lines of the server's output are kept to explain a failure.
const SERVER_OUTPUT_LINES: usize = 100;
/// Killing the server is best effort: the phone may be gone already.
const KILL_TIMEOUT: Duration = Duration::from_secs(2);

/// The server process on the phone, from its launch until the session closes. Dropping it hangs
/// up its shell and, when a Tokio runtime is at hand, kills the process in the background: a
/// server whose shell was cut can keep running on the phone.
pub(super) struct Server {
    /// Owns the shell connection the server runs in.
    pub(super) drain: JoinHandle<()>,
    pub(super) kill: Option<Kill>,
}

pub(super) struct Kill {
    pub(super) adb: AdbServer,
    pub(super) serial: String,
    pub(super) scid: Scid,
}

impl Kill {
    async fn run(self) {
        kill_server(&self.adb, &self.serial, self.scid).await;
    }
}

/// Kills the server of session `scid` on the phone `serial`, if it still runs. Best effort: the
/// phone may be gone, so it gives up after a couple of seconds.
pub async fn kill_server(adb: &AdbServer, serial: &str, scid: Scid) {
    let command = scid.kill_command();
    let _ = tokio::time::timeout(KILL_TIMEOUT, adb.shell(serial, &command)).await;
}

impl Server {
    pub(super) async fn stop(mut self) {
        let kill = self.kill.take();
        drop(self);
        if let Some(kill) = kill {
            kill.run().await;
        }
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.drain.abort();
        if let (Some(kill), Ok(runtime)) = (self.kill.take(), tokio::runtime::Handle::try_current())
        {
            runtime.spawn(kill.run());
        }
    }
}

/// Reads the server's output to the end, so its connection never blocks, and keeps the last
/// lines to explain a failure. Signals `exited` when the process ends.
pub(super) fn spawn_output_drain(
    mut shell: TcpStream,
    lines: Arc<Mutex<VecDeque<String>>>,
    exited: watch::Sender<bool>,
) -> JoinHandle<()> {
    tokio::spawn(async move {
        let mut pending = Vec::new();
        let mut buffer = [0u8; 4096];
        loop {
            let read = match shell.read(&mut buffer).await {
                Ok(0) | Err(_) => break,
                Ok(read) => read,
            };
            pending.extend_from_slice(&buffer[..read]);
            while let Some(newline) = pending.iter().position(|byte| *byte == b'\n') {
                let line: Vec<u8> = pending.drain(..=newline).collect();
                push_line(&lines, &line);
            }
        }
        if !pending.is_empty() {
            push_line(&lines, &pending);
        }
        let _ = exited.send(true);
    })
}

fn push_line(lines: &Mutex<VecDeque<String>>, raw: &[u8]) {
    let line = String::from_utf8_lossy(raw).trim_end().to_owned();
    let mut lines = lock(lines);
    if lines.len() == SERVER_OUTPUT_LINES {
        lines.pop_front();
    }
    lines.push_back(line);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_output_keeps_exactly_the_newest_lines_for_every_count() {
        for count in 0..=SERVER_OUTPUT_LINES * 2 + 1 {
            let lines = Mutex::new(VecDeque::new());
            for n in 0..count {
                push_line(&lines, format!("{n}\n").as_bytes());
            }
            let kept: Vec<String> = lock(&lines).iter().cloned().collect();
            let first = count.saturating_sub(SERVER_OUTPUT_LINES);
            let expected: Vec<String> = (first..count).map(|n| n.to_string()).collect();
            assert_eq!(kept, expected, "{count}");
        }
    }
}
