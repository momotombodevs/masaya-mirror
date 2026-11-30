//! Masaya's temporary files: a screenshot's preview and a recording live in the system's
//! temporary folder until the user keeps them, under names no two share. A run that crashed or
//! was killed leaves its files behind, and the next one sweeps them.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

/// Another process's temporary file this old was left behind: no preview or recording lasts
/// that long.
const STALE_AFTER: Duration = Duration::from_secs(12 * 60 * 60);

/// What a temporary file holds, which its name starts with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TempKind {
    Capture,
    Recording,
}

impl TempKind {
    const ALL: [Self; 2] = [Self::Capture, Self::Recording];

    fn prefix(self) -> &'static str {
        match self {
            Self::Capture => "masaya-capture-",
            Self::Recording => "masaya-recording-",
        }
    }

    /// A new path in the temporary folder: `masaya-<kind>-<pid>-<n>.<extension>`.
    pub fn path(self, extension: &str) -> PathBuf {
        std::env::temp_dir().join(format!("{}.{extension}", unique(self.prefix())))
    }
}

/// `prefix`, this process's id and a number this process never gave before.
fn unique(prefix: &str) -> String {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    format!(
        "{prefix}{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    )
}

/// A file removed when this goes, unless it was moved away first: a recording the user did not
/// keep (cancelled, failed, or its window closed while asking where) leaves nothing behind.
#[derive(Debug)]
pub(crate) struct TempFile(PathBuf);

impl TempFile {
    pub(crate) fn new(path: PathBuf) -> Self {
        Self(path)
    }

    pub(crate) fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempFile {
    fn drop(&mut self) {
        remove(&self.0);
    }
}

/// Removes `path`; one already gone is fine.
pub(crate) fn remove(path: &Path) {
    if let Err(error) = std::fs::remove_file(path)
        && error.kind() != io::ErrorKind::NotFound
    {
        log::warn!("could not remove a temporary file: {error}");
    }
}

/// A copy of `file` in `folder` under a hidden name, so a copy across volumes never leaves a
/// half-written file under the name the user sees.
fn stage(file: &Path, folder: &Path) -> io::Result<TempFile> {
    let staged = TempFile::new(folder.join(unique(".masaya-partial-")));
    std::fs::copy(file, staged.path())?;
    Ok(staged)
}

/// Moves `file` into `folder` as `name`, or `name_2`, `name_3`… when taken: no file there is
/// ever replaced, even by another save in the same second. Where it went.
pub(crate) fn move_into(file: &Path, folder: &Path, name: &str) -> io::Result<PathBuf> {
    let mut staged: Option<TempFile> = None;
    loop {
        let target = folder.join(crate::media::free_name(name, |taken| {
            std::fs::symlink_metadata(folder.join(taken)).is_ok()
        }));
        let source = staged.as_ref().map_or(file, TempFile::path);
        match std::fs::hard_link(source, &target) {
            Ok(()) => {
                remove(file);
                return Ok(target);
            }
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(_) if staged.is_none() => staged = Some(stage(file, folder)?),
            Err(error) => return Err(error),
        }
    }
}

/// Moves `file` to `target`, which the user picked in the save dialog and agreed to replace.
pub(crate) fn move_to(file: &Path, target: &Path) -> io::Result<()> {
    if std::fs::rename(file, target).is_ok() {
        return Ok(());
    }
    let folder = target.parent().unwrap_or(Path::new("."));
    let staged = stage(file, folder)?;
    std::fs::rename(staged.path(), target)?;
    remove(file);
    Ok(())
}

/// Whether the temporary file `name`, last written `age` ago, was left behind by another run.
fn is_stale(name: &str, our_pid: u32, age: Duration) -> bool {
    let Some(rest) = TempKind::ALL
        .iter()
        .find_map(|kind| name.strip_prefix(kind.prefix()))
    else {
        return false;
    };
    let pid = rest
        .split(['-', '.'])
        .next()
        .and_then(|pid| pid.parse::<u32>().ok());
    pid.is_some_and(|pid| pid != our_pid) && age >= STALE_AFTER
}

/// Removes the temporary files other runs left behind.
pub fn sweep_stale() {
    let Ok(entries) = std::fs::read_dir(std::env::temp_dir()) else {
        return;
    };
    let ours = std::process::id();
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let age = entry
            .metadata()
            .and_then(|metadata| metadata.modified())
            .ok()
            .and_then(|modified| modified.elapsed().ok());
        if let Some(age) = age
            && is_stale(&name, ours, age)
        {
            remove(&entry.path());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::test_dir::TempDir;

    #[test]
    fn names_are_unique_and_only_old_files_of_other_runs_are_stale() {
        let (first, second) = (
            TempKind::Recording.path("mp4"),
            TempKind::Recording.path("mp4"),
        );
        assert_ne!(first, second);
        let name = |path: &Path| path.file_name().unwrap().to_string_lossy().into_owned();
        let old = STALE_AFTER + Duration::from_secs(1);
        let ours = std::process::id();
        assert!(is_stale(&name(&first), ours + 1, old));
        assert!(is_stale(
            &name(&TempKind::Capture.path("png")),
            ours + 1,
            old
        ));
        assert!(!is_stale(&name(&first), ours, old), "ours");
        assert!(!is_stale(&name(&first), ours + 1, Duration::from_secs(60)));
        assert!(!is_stale("other-41-0.mp4", 7, old));
        assert!(!is_stale("masaya-recording-x-0.mp4", 7, old));
    }

    #[test]
    fn saves_into_a_folder_never_replace_a_file() {
        let dir = TempDir::new("move-into");
        let mut saved = Vec::new();
        for content in ["one", "two"] {
            let file = dir.path().join(format!("recording-{content}.tmp"));
            std::fs::write(&file, content).unwrap();
            saved.push(move_into(&file, dir.path(), "grabacion_same-second.mp4").unwrap());
            assert!(!file.exists());
        }
        assert_eq!(
            saved,
            [
                dir.path().join("grabacion_same-second.mp4"),
                dir.path().join("grabacion_same-second_2.mp4")
            ]
        );
        assert_eq!(std::fs::read_to_string(&saved[0]).unwrap(), "one");
        assert_eq!(std::fs::read_to_string(&saved[1]).unwrap(), "two");
    }

    #[test]
    fn a_dangling_link_under_the_name_is_skipped_like_any_taken_name() {
        let dir = TempDir::new("move-into-link");
        let taken = dir.path().join("grabacion.mp4");
        std::os::unix::fs::symlink(dir.path().join("gone"), &taken).unwrap();
        let file = dir.path().join("recording.tmp");
        std::fs::write(&file, "new").unwrap();
        let (sent, received) = std::sync::mpsc::channel();
        let (file_in, folder) = (file.clone(), dir.path().to_path_buf());
        std::thread::spawn(move || {
            let _ = sent.send(move_into(&file_in, &folder, "grabacion.mp4").unwrap());
        });
        let saved = received
            .recv_timeout(Duration::from_secs(5))
            .expect("move_into never returned");
        assert_eq!(saved, dir.path().join("grabacion_2.mp4"));
        assert_eq!(std::fs::read_to_string(&saved).unwrap(), "new");
        assert!(std::fs::symlink_metadata(&taken).is_ok());
    }

    #[test]
    fn a_save_where_the_user_said_replaces_and_leaves_no_temporary_file() {
        let dir = TempDir::new("move-to");
        let file = dir.path().join("recording.tmp");
        let target = dir.path().join("mine.mp4");
        std::fs::write(&file, "new").unwrap();
        std::fs::write(&target, "old").unwrap();
        move_to(&file, &target).unwrap();
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "new");
        assert!(!file.exists());
    }

    #[test]
    fn a_temporary_file_goes_with_its_guard() {
        let dir = TempDir::new("temp-file");
        let path = dir.path().join("recording.tmp");
        std::fs::write(&path, "x").unwrap();
        drop(TempFile::new(path.clone()));
        assert!(!path.exists());
    }
}
