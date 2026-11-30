//! Which files can be installed on the phone (ports `apk.handlers.ts`): a path picked in the
//! open dialog or dropped on the mirror is checked here before adb sees it.

use std::path::Path;

use crate::i18n::Key;

/// Why a path is not installed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NotAnApk {
    /// Not an absolute path to a regular `.apk` file.
    Refused,
    /// Nothing could be read at the path.
    Missing,
}

impl NotAnApk {
    /// What the toolbar says.
    pub fn message(self) -> Key {
        match self {
            Self::Refused => Key::ApkOnlyApk,
            Self::Missing => Key::ApkNotFound,
        }
    }
}

/// Whether `path` is an absolute path to a regular file ending in `.apk` (any case).
pub fn check(path: &Path) -> Result<(), NotAnApk> {
    let apk = path
        .extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("apk"));
    if !path.is_absolute() || !apk {
        return Err(NotAnApk::Refused);
    }
    let metadata = std::fs::metadata(path).map_err(|_| NotAnApk::Missing)?;
    if metadata.is_file() {
        Ok(())
    } else {
        Err(NotAnApk::Refused)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::test_dir::TempDir;

    #[test]
    fn an_absolute_apk_file_in_any_case_is_installed() {
        let dir = TempDir::new("apk");
        for name in ["app.apk", "APP.APK", "con espacios.Apk"] {
            let path = dir.path().join(name);
            std::fs::write(&path, b"PK").unwrap();
            assert_eq!(check(&path), Ok(()), "{name}");
        }
    }

    #[test]
    fn other_files_folders_and_relative_paths_are_refused() {
        let dir = TempDir::new("apk");
        let text = dir.path().join("notes.txt");
        std::fs::write(&text, b"hola").unwrap();
        let folder = dir.path().join("folder.apk");
        std::fs::create_dir(&folder).unwrap();
        assert_eq!(check(&text), Err(NotAnApk::Refused));
        assert_eq!(check(&folder), Err(NotAnApk::Refused));
        assert_eq!(check(Path::new("app.apk")), Err(NotAnApk::Refused));
        assert_eq!(check(Path::new("/")), Err(NotAnApk::Refused));
    }

    #[test]
    fn a_missing_apk_is_not_found() {
        let dir = TempDir::new("apk");
        assert_eq!(check(&dir.path().join("gone.apk")), Err(NotAnApk::Missing));
    }
}
