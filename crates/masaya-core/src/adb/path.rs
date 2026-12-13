//! Finding the `adb` executable.
//!
//! GUI apps often miss the shell's PATH entries, so besides `PATH` the lookup also tries the usual
//! Android SDK and Homebrew locations on macOS.

use std::ffi::OsString;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

const ADB: &str = "adb";
const SYSTEM_BIN_DIRS: [&str; 2] = ["/opt/homebrew/bin", "/usr/local/bin"];

/// The environment a lookup reads, so it can be tested without touching the real one.
#[derive(Debug, Clone, Default)]
pub(super) struct PathEnv {
    pub adb_path: Option<OsString>,
    pub android_home: Option<OsString>,
    pub android_sdk_root: Option<OsString>,
    pub home: Option<PathBuf>,
    pub path: Option<OsString>,
}

impl PathEnv {
    pub(super) fn from_process() -> Self {
        Self {
            adb_path: std::env::var_os("ADB_PATH"),
            android_home: std::env::var_os("ANDROID_HOME"),
            android_sdk_root: std::env::var_os("ANDROID_SDK_ROOT"),
            home: std::env::home_dir(),
            path: std::env::var_os("PATH"),
        }
    }

    fn sdk_roots(&self) -> impl Iterator<Item = PathBuf> + '_ {
        self.android_home
            .iter()
            .chain(&self.android_sdk_root)
            .map(PathBuf::from)
            .chain(
                self.home
                    .iter()
                    .map(|home| home.join("Library").join("Android").join("sdk")),
            )
    }
}

/// `ADB_PATH` may point at the executable, its folder, or an SDK root.
fn to_adb_executable(candidate: &Path) -> PathBuf {
    match candidate.file_name().and_then(|name| name.to_str()) {
        Some(ADB) => candidate.to_path_buf(),
        Some("platform-tools") => candidate.join(ADB),
        _ => candidate.join("platform-tools").join(ADB),
    }
}

/// Every place `adb` may live, most specific first and without repeats. `custom` (chosen by the
/// user in the app) wins over `ADB_PATH` and the usual locations.
fn candidate_paths(env: &PathEnv, custom: Option<&Path>) -> Vec<PathBuf> {
    let dirs = env
        .sdk_roots()
        .map(|root| root.join("platform-tools"))
        .chain(env.path.iter().flat_map(std::env::split_paths))
        .chain(SYSTEM_BIN_DIRS.iter().map(PathBuf::from))
        .filter(|dir| !dir.as_os_str().is_empty())
        .map(|dir| dir.join(ADB));

    let mut seen = std::collections::HashSet::new();
    custom
        .map(Path::to_path_buf)
        .into_iter()
        .chain(
            env.adb_path
                .iter()
                .map(|path| to_adb_executable(Path::new(path))),
        )
        .chain(dirs)
        .filter(|candidate| seen.insert(candidate.clone()))
        .collect()
}

fn is_executable_file(path: &Path) -> bool {
    std::fs::metadata(path)
        .map(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
        .unwrap_or(false)
}

/// The first candidate that exists and can run, or `None` when `adb` is not installed.
pub(super) async fn resolve_adb_path(env: PathEnv, custom: Option<PathBuf>) -> Option<PathBuf> {
    // Probing the disk blocks, so it runs off the async threads.
    tokio::task::spawn_blocking(move || {
        candidate_paths(&env, custom.as_deref())
            .into_iter()
            .find(|candidate| is_executable_file(candidate))
    })
    .await
    .ok()
    .flatten()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::ScratchDir;

    #[test]
    fn custom_path_comes_first_then_adb_path_then_sdk_then_path_then_system_dirs() {
        let env = PathEnv {
            adb_path: Some("/sdk".into()),
            android_home: Some("/android-home".into()),
            home: Some(PathBuf::from("/Users/ana")),
            path: Some(OsString::from("/opt/tools:/usr/local/bin")),
            ..PathEnv::default()
        };
        let candidates = candidate_paths(&env, Some(Path::new("/picked/adb")));
        assert_eq!(
            candidates,
            [
                "/picked/adb",
                "/sdk/platform-tools/adb",
                "/android-home/platform-tools/adb",
                "/Users/ana/Library/Android/sdk/platform-tools/adb",
                "/opt/tools/adb",
                "/usr/local/bin/adb",
                "/opt/homebrew/bin/adb",
            ]
            .map(PathBuf::from)
        );
    }

    #[test]
    fn adb_path_may_name_the_executable_its_folder_or_an_sdk_root() {
        for (adb_path, expected) in [
            ("/x/adb", "/x/adb"),
            ("/x/platform-tools", "/x/platform-tools/adb"),
            ("/x/sdk", "/x/sdk/platform-tools/adb"),
        ] {
            assert_eq!(to_adb_executable(Path::new(adb_path)), Path::new(expected));
        }
    }

    #[tokio::test]
    async fn resolves_the_first_executable_candidate() {
        let dir = ScratchDir::new("path");
        let plain = dir.file("not-exec", "x", false);
        let exec = dir.file("adb", "#!/bin/sh\n", true);
        let env = PathEnv {
            path: Some(dir.path().into()),
            ..PathEnv::default()
        };
        assert_eq!(
            resolve_adb_path(env.clone(), None).await,
            Some(exec.clone())
        );
        // A custom path that is not executable is skipped.
        assert_eq!(resolve_adb_path(env, Some(plain)).await, Some(exec));
    }
}
