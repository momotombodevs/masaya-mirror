//! The diagnostic report "Copy diagnostics" puts on the clipboard, for a bug report. Ports
//! `diagnostic-report.ts`: plain English, whatever the app's language, so whoever reads the report
//! can, and with `$HOME` hidden in every path.

use masaya_core::adb::{AndroidDevice, DeviceStatus};

use crate::logging::redact_home;

pub const LOG_LINES: usize = 200;

/// What the report says, gathered from the app, adb and the log.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Report {
    pub generated: String,
    pub app_version: String,
    pub scrcpy_version: String,
    pub system: String,
    pub language: String,
    pub adb_path: Option<String>,
    /// `adb version`'s first lines, or why it could not run.
    pub adb_version: Result<String, String>,
    pub devices: Result<Vec<AndroidDevice>, String>,
    pub log: String,
}

fn status(status: DeviceStatus) -> &'static str {
    match status {
        DeviceStatus::Device => "device",
        DeviceStatus::Offline => "offline",
        DeviceStatus::Unauthorized => "unauthorized",
        DeviceStatus::Unknown => "unknown",
    }
}

fn last_lines(text: &str, count: usize) -> Vec<&str> {
    let lines: Vec<&str> = text.lines().collect();
    lines[lines.len().saturating_sub(count)..].to_vec()
}

impl Report {
    /// The report as text, with `home` hidden.
    pub fn render(&self, home: &str) -> String {
        let mut out = vec![
            "Masaya diagnostic report".to_owned(),
            format!("Generated: {}", self.generated),
            format!(
                "Masaya {} · scrcpy-server {} · {}",
                self.app_version, self.scrcpy_version, self.system
            ),
            format!("Language: {}", self.language),
            format!("adb: {}", self.adb_path.as_deref().unwrap_or("not found")),
        ];
        out.push(match &self.adb_version {
            Ok(version) => {
                let version: Vec<&str> = version.lines().take(2).map(str::trim).collect();
                format!("adb version: {}", version.join(" · "))
            }
            Err(error) => format!("adb version: unknown ({error})"),
        });
        out.push("Devices:".to_owned());
        match &self.devices {
            Ok(devices) if devices.is_empty() => out.push("  none".to_owned()),
            Ok(devices) => out.extend(devices.iter().map(|device| {
                format!(
                    "  - {} ({}) · {} · {}",
                    device.display_name.as_deref().unwrap_or("?"),
                    device.model.as_deref().unwrap_or("?"),
                    device.id,
                    status(device.status)
                )
            })),
            Err(error) => out.push(format!("  could not list devices: {error}")),
        }
        out.push(format!("Log (last {LOG_LINES} lines):"));
        let log = last_lines(&self.log, LOG_LINES);
        if log.is_empty() {
            out.push("  empty".to_owned());
        } else {
            out.extend(log.into_iter().map(str::to_owned));
        }
        redact_home(&out.join("\n"), home)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn report() -> Report {
        Report {
            generated: "2026-11-30T18:00:00Z".into(),
            app_version: "0.4.0".into(),
            scrcpy_version: "3.3.3".into(),
            system: "macOS 27.0 aarch64".into(),
            language: "es".into(),
            adb_path: Some("/Users/ada/Library/Android/sdk/platform-tools/adb".into()),
            adb_version: Ok(
                "Android Debug Bridge version 1.0.41\nVersion 36.0.0\nInstalled as …".into(),
            ),
            devices: Ok(vec![AndroidDevice {
                id: "R5CX10TVKZJ".into(),
                status: DeviceStatus::Device,
                model: Some("SM_S918B".into()),
                product: None,
                display_name: Some("Galaxy S23 Ultra".into()),
            }]),
            log: "one\ntwo /Users/ada/x\n".into(),
        }
    }

    #[test]
    fn the_report_lists_versions_phones_and_the_log_with_home_hidden() {
        let text = report().render("/Users/ada");
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines[0], "Masaya diagnostic report");
        assert_eq!(
            lines[2],
            "Masaya 0.4.0 · scrcpy-server 3.3.3 · macOS 27.0 aarch64"
        );
        assert_eq!(lines[4], "adb: ~/Library/Android/sdk/platform-tools/adb");
        assert_eq!(
            lines[5],
            "adb version: Android Debug Bridge version 1.0.41 · Version 36.0.0"
        );
        assert!(text.contains("  - Galaxy S23 Ultra (SM_S918B) · R5CX10TVKZJ · device"));
        assert!(text.ends_with("one\ntwo ~/x"));
        assert!(!text.contains("/Users/ada"));
    }

    #[test]
    fn missing_pieces_say_so() {
        let mut report = report();
        report.adb_path = None;
        report.adb_version = Err("adb not found".into());
        report.devices = Ok(Vec::new());
        report.log = String::new();
        let text = report.render("/Users/ada");
        assert!(text.contains("adb: not found"));
        assert!(text.contains("adb version: unknown (adb not found)"));
        assert!(text.contains("Devices:\n  none"));
        assert!(text.ends_with("Log (last 200 lines):\n  empty"));
    }

    #[test]
    fn only_the_last_lines_of_the_log_are_kept() {
        let log: String = (0..250).map(|n| format!("line {n}\n")).collect();
        let kept = last_lines(&log, LOG_LINES);
        assert_eq!(kept.len(), LOG_LINES);
        assert_eq!(kept[0], "line 50");
    }
}
