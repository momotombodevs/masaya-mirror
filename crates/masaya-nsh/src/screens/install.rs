//! Installing an APK on a mirror's phone: picked from the toolbar or dropped on the video, one at
//! a time, with how it went on the status line.

use std::path::PathBuf;
use std::sync::Arc;

use masaya_core::Msg;
use nsh_core::file_dialog::{FileFilter, OpenDialog};
use nsh_core::prelude::*;

use crate::apk;
use crate::i18n::{self, Key, t};
use crate::screens::overlays::StatusLine;
use crate::source::DeviceSource;

/// A window's APK installs (see the module docs).
#[derive(Clone)]
pub(crate) struct Installer {
    source: Arc<dyn DeviceSource>,
    serial: String,
    installing: Signal<bool>,
    status: StatusLine,
    owner: Owner,
}

impl Installer {
    /// Under the current owner (call it while the screen's component runs).
    pub(crate) fn new(source: Arc<dyn DeviceSource>, serial: String, status: StatusLine) -> Self {
        Self {
            source,
            serial,
            installing: signal(false),
            status,
            owner: Owner::current(),
        }
    }

    /// Whether an install runs now.
    pub(crate) fn installing(&self) -> Signal<bool> {
        self.installing
    }

    /// Installs the APK at `path`, unless one is being installed or it is not an APK.
    pub(crate) fn install(&self, path: PathBuf) {
        if self.installing.get_untracked() {
            return;
        }
        if let Err(refused) = apk::check(&path) {
            return self.status.show(t(refused.message()));
        }
        self.installing.set(true);
        self.status.hold(t(Key::ApkInstalling));
        let task = self.source.clone().install_apk(self.serial.clone(), path);
        let (installing, status) = (self.installing, self.status);
        self.owner.run(|| {
            spawn(async move {
                let message = match background(task).await {
                    Ok(Ok(())) => t(Key::ApkInstalled).to_owned(),
                    Ok(Err(message)) => message,
                    Err(error) => {
                        log::error!("apk install task failed: {error}");
                        Msg::InstallFailed.text(i18n::locale())
                    }
                };
                installing.set(false);
                status.show(&message);
            })
        });
    }

    /// Asks which APK to install, then installs it.
    pub(crate) fn pick(&self) {
        let this = self.clone();
        self.owner.run(|| {
            spawn(async move {
                let dialog = OpenDialog::files()
                    .filter(FileFilter::new("APK", ["apk"]))
                    .title(t(Key::ToolbarInstallApk))
                    .button_label(t(Key::ToolbarInstallApk));
                match pick_paths(dialog).await {
                    Ok(paths) => {
                        if let Some(path) = paths.into_iter().flatten().next() {
                            this.install(path);
                        }
                    }
                    Err(error) => log::warn!("apk: the open dialog did not show: {error}"),
                }
            })
        });
    }
}
