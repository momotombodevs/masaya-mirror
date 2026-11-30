//! The scrcpy servers this Mac started, so that one left on a phone by an app killed hard (its
//! session never closed) is stopped the next time that phone mirrors.
//!
//! Each start is written to `scrcpy-servers.tsv`, next to the settings, and removed when its
//! session closes. A start first kills, on its phone, every server recorded there whose app is no
//! longer running, and drops it. A server whose app still runs (a second copy of Masaya) is never
//! touched. Two copies writing the file at the same moment may lose an entry: that server is
//! then only stopped by its own session.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use masaya_core::adb::AdbServer;
use masaya_core::scrcpy::ScrcpySession;
use masaya_core::scrcpy::options::Scid;
use masaya_core::scrcpy::session::kill_server;

use crate::lock::LockExt;
use crate::settings::SettingsHub;

const FILE_NAME: &str = "scrcpy-servers.tsv";

/// A server started on a phone: its session id and the process of the app that started it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Started {
    pub scid: Scid,
    pub owner: u32,
    pub serial: String,
}

/// One server per line: the scid in hex, the owner's process id and the serial, tab-separated.
/// A line that does not read as one is dropped.
fn parse(text: &str) -> Vec<Started> {
    text.lines()
        .filter_map(|line| {
            let mut fields = line.splitn(3, '\t');
            let scid = u32::from_str_radix(fields.next()?, 16).ok()?;
            let owner = fields
                .next()?
                .parse()
                .ok()
                .filter(|pid| (1..=i32::MAX as u32).contains(pid))?;
            let serial = fields.next().filter(|serial| is_recordable(serial))?;
            Some(Started {
                scid: Scid::new(scid),
                owner,
                serial: serial.to_owned(),
            })
        })
        .collect()
}

fn render(entries: &[Started]) -> String {
    entries
        .iter()
        .map(|entry| {
            format!(
                "{:08x}\t{}\t{}\n",
                entry.scid.id(),
                entry.owner,
                entry.serial
            )
        })
        .collect()
}

/// A serial that fits on its line.
fn is_recordable(serial: &str) -> bool {
    !serial.is_empty() && !serial.chars().any(char::is_control)
}

/// The servers of `serial` whose app is gone (`alive` says which processes run), and the rest.
fn split_stale(
    entries: Vec<Started>,
    serial: &str,
    alive: impl Fn(u32) -> bool,
) -> (Vec<Started>, Vec<Started>) {
    entries
        .into_iter()
        .partition(|entry| entry.serial == serial && !alive(entry.owner))
}

/// The file of the servers started.
pub struct Ledger {
    path: PathBuf,
}

/// Starts in this process read and write the file one at a time.
static FILE: Mutex<()> = Mutex::new(());

impl Ledger {
    /// Next to the app's settings file; `None` when the settings live only in memory.
    pub fn app() -> Option<Self> {
        let settings = SettingsHub::global().path()?;
        Some(Self::at(settings.with_file_name(FILE_NAME)))
    }

    pub fn at(path: PathBuf) -> Self {
        Self { path }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn entries(&self) -> Vec<Started> {
        let _one_at_a_time = FILE.lock_ok();
        self.read()
    }

    fn read(&self) -> Vec<Started> {
        match std::fs::read_to_string(&self.path) {
            Ok(text) => parse(&text),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Vec::new(),
            Err(error) => {
                log::warn!("could not read the servers started: {error}");
                Vec::new()
            }
        }
    }

    fn write(&self, entries: &[Started]) -> io::Result<()> {
        if entries.is_empty() {
            return match std::fs::remove_file(&self.path) {
                Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
                _ => Ok(()),
            };
        }
        if let Some(folder) = self.path.parent() {
            std::fs::create_dir_all(folder)?;
        }
        let partial = self
            .path
            .with_extension(format!("{}.partial", std::process::id()));
        std::fs::write(&partial, render(entries))?;
        std::fs::rename(&partial, &self.path)
    }

    /// Runs `change` on the entries and saves them when it changed any.
    fn change<T>(&self, change: impl FnOnce(&mut Vec<Started>) -> T) -> T {
        let _one_at_a_time = FILE.lock_ok();
        let mut entries = self.read();
        let before = entries.clone();
        let result = change(&mut entries);
        if entries != before
            && let Err(error) = self.write(&entries)
        {
            log::warn!("could not save the servers started: {error}");
        }
        result
    }

    pub(crate) fn add(&self, started: Started) {
        if is_recordable(&started.serial) {
            self.change(|entries| entries.push(started));
        }
    }

    pub(crate) fn remove(&self, scid: Scid) {
        self.change(|entries| entries.retain(|entry| entry.scid != scid));
    }

    /// Drops the servers of `serial` whose app is gone (`alive` says which processes run) and
    /// returns them.
    pub(crate) fn take_stale(&self, serial: &str, alive: impl Fn(u32) -> bool) -> Vec<Scid> {
        self.change(|entries| {
            let (stale, kept) = split_stale(std::mem::take(entries), serial, alive);
            *entries = kept;
            stale.into_iter().map(|entry| entry.scid).collect()
        })
    }
}

/// Whether process `pid` runs (any user's).
pub(crate) fn process_alive(pid: u32) -> bool {
    unsafe extern "C" {
        fn kill(pid: i32, signal: i32) -> i32;
    }
    const EPERM: i32 = 1;
    let Ok(pid) = i32::try_from(pid) else {
        return false;
    };
    // SAFETY: signal 0 sends nothing: `kill` only checks that the process exists.
    unsafe { kill(pid, 0) == 0 || io::Error::last_os_error().raw_os_error() == Some(EPERM) }
}

/// The entry of a server being started. Dropped before [`Self::keep`] (the start failed or was
/// cancelled, and the session already stopped its server), it goes.
pub(crate) struct Starting {
    ledger: Option<Ledger>,
    scid: Scid,
}

impl Starting {
    /// The session started: its entry stays until [`shutdown`].
    pub(crate) fn keep(mut self) {
        self.ledger = None;
    }
}

impl Drop for Starting {
    fn drop(&mut self) {
        if let Some(ledger) = &self.ledger {
            ledger.remove(self.scid);
        }
    }
}

/// Before starting the server `scid` on `serial`: kills there the servers left by apps that are
/// gone, then records `scid` as this process's.
pub(crate) async fn begin(adb: &AdbServer, serial: &str, scid: Scid) -> Starting {
    let ledger = Ledger::app();
    if let Some(ledger) = &ledger {
        for stale in ledger.take_stale(serial, process_alive) {
            log::info!("mirror: stopping a server an earlier run left on {serial}");
            kill_server(adb, serial, stale).await;
        }
        ledger.add(Started {
            scid,
            owner: std::process::id(),
            serial: serial.to_owned(),
        });
    }
    Starting { ledger, scid }
}

/// Stops `session` and forgets its server once it is killed.
pub async fn shutdown(session: ScrcpySession) {
    let scid = session.scid;
    session.shutdown().await;
    if let Some(ledger) = Ledger::app() {
        ledger.remove(scid);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::test_dir::TempDir;

    fn started(scid: u32, owner: u32, serial: &str) -> Started {
        Started {
            scid: Scid::new(scid),
            owner,
            serial: serial.to_owned(),
        }
    }

    #[test]
    fn entries_survive_the_file_and_damaged_lines_are_dropped() {
        let entries = [
            started(0xabcd, 42, "R5CX10"),
            started(0x7fff_ffff, 7, "192.168.1.5:5555"),
        ];
        let text = render(&entries);
        assert_eq!(
            text,
            "0000abcd\t42\tR5CX10\n7fffffff\t7\t192.168.1.5:5555\n"
        );
        let damaged = format!("{text}zz\t1\tA\nabcd\t0\tA\nabcd\t-3\tA\nabcd\t9\t\nabcd\n");
        assert_eq!(parse(&damaged), entries);
    }

    #[test]
    fn only_the_phones_servers_whose_app_is_gone_are_stale() {
        let entries = vec![
            started(1, 100, "A1"),
            started(2, 200, "A1"),
            started(3, 100, "B2"),
        ];
        let alive = |pid| pid == 200;
        let (stale, kept) = split_stale(entries, "A1", alive);
        assert_eq!(stale, [started(1, 100, "A1")]);
        assert_eq!(kept, [started(2, 200, "A1"), started(3, 100, "B2")]);
    }

    #[test]
    fn the_ledger_keeps_a_started_server_until_it_is_removed_or_found_stale() {
        let dir = TempDir::new("masaya-leftovers");
        let ledger = Ledger::at(dir.path().join(FILE_NAME));
        ledger.add(started(1, 100, "A1"));
        ledger.add(started(2, 200, "A1"));
        ledger.add(started(3, 300, "bad\nserial"));
        assert_eq!(ledger.take_stale("A1", |pid| pid == 200), [Scid::new(1)]);
        assert_eq!(ledger.entries(), [started(2, 200, "A1")]);
        ledger.remove(Scid::new(2));
        assert!(ledger.entries().is_empty());
        assert!(!ledger.path().exists(), "an empty ledger leaves no file");
    }

    #[test]
    fn a_start_that_did_not_keep_its_entry_removes_it() {
        let dir = TempDir::new("masaya-leftovers");
        let ledger = Ledger::at(dir.path().join(FILE_NAME));
        ledger.add(started(1, 100, "A1"));
        drop(Starting {
            ledger: Some(Ledger::at(ledger.path().to_owned())),
            scid: Scid::new(1),
        });
        assert!(ledger.entries().is_empty());
        ledger.add(started(2, 100, "A1"));
        Starting {
            ledger: Some(Ledger::at(ledger.path().to_owned())),
            scid: Scid::new(2),
        }
        .keep();
        assert_eq!(ledger.entries(), [started(2, 100, "A1")]);
    }

    #[test]
    fn this_process_is_alive_and_a_finished_child_is_not() {
        assert!(process_alive(std::process::id()));
        let mut child = std::process::Command::new("/usr/bin/true").spawn().unwrap();
        let pid = child.id();
        child.wait().unwrap();
        assert!(!process_alive(pid));
    }
}
