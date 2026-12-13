//! One-shot adb commands through the `adb` executable.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Mutex;
use std::time::Duration;

use futures_util::future::join_all;
use tokio::process::Command;

use super::device::is_wifi_device_id;
use super::device::{
    parse_adb_devices_output, parse_mdns_services, AndroidDevice, DeviceSettingKey, DeviceSettings,
    DeviceStatus, MdnsService,
};
use super::device_name::{device_name_shell_command, friendly_model_name, parse_device_name};
use super::path::{resolve_adb_path, PathEnv};
use crate::error::AdbError;
use crate::lock;

const INSTALL_TIMEOUT: Duration = Duration::from_secs(180);
const NETWORK_TIMEOUT: Duration = Duration::from_secs(20);
const DEVICE_NAME_TIMEOUT: Duration = Duration::from_secs(5);
const VERSION_TIMEOUT: Duration = Duration::from_secs(5);

/// Last non-empty line, which is where adb puts its verdict.
fn last_line(text: &str) -> &str {
    text.trim().lines().next_back().map_or("", str::trim)
}

fn verdict_or(output: &str, silent: AdbError) -> AdbError {
    match last_line(output) {
        "" => silent,
        verdict => AdbError::Failed(verdict.to_owned()),
    }
}

#[derive(Debug)]
pub struct AdbCli {
    env: PathEnv,
    path: Mutex<AdbPath>,
    /// Marketing names by device id. The list refreshes every few seconds, so each phone is asked
    /// once per connection; failed lookups are dropped and retried on the next refresh.
    device_names: Mutex<HashMap<String, Option<String>>>,
}

/// The `adb` the user picked and the lookup made for that pick, under one lock so a lookup that
/// finishes after the pick changed cannot cache its stale answer.
#[derive(Debug, Default)]
struct AdbPath {
    custom: Option<PathBuf>,
    resolved: Option<PathBuf>,
}

impl Default for AdbCli {
    fn default() -> Self {
        Self::with_env(PathEnv::from_process())
    }
}

impl AdbCli {
    fn with_env(env: PathEnv) -> Self {
        Self {
            env,
            path: Mutex::default(),
            device_names: Mutex::new(HashMap::new()),
        }
    }

    /// Sets (or clears) the `adb` the user picked in the app and forgets the cached lookup.
    pub fn set_custom_path(&self, custom: Option<PathBuf>) {
        *lock(&self.path) = AdbPath {
            custom,
            resolved: None,
        };
    }

    pub async fn executable_path(&self) -> Option<PathBuf> {
        let custom = {
            let path = lock(&self.path);
            if let Some(found) = &path.resolved {
                return Some(found.clone());
            }
            path.custom.clone()
        };
        let found = resolve_adb_path(self.env.clone(), custom.clone()).await;
        let mut path = lock(&self.path);
        if path.custom == custom {
            path.resolved.clone_from(&found);
        }
        found
    }

    /// Runs `adb version` on a candidate executable to be sure it really is adb.
    pub async fn verify_executable(candidate: &Path) -> bool {
        run_executable(candidate, &["version"], None, VERSION_TIMEOUT)
            .await
            .map(|out| out.to_lowercase().contains("android debug bridge"))
            .unwrap_or(false)
    }

    /// Runs adb and returns stdout and stderr together, trimmed.
    pub async fn run(&self, args: &[&str], timeout: Duration) -> Result<String, AdbError> {
        self.run_with_input(args, None, timeout).await
    }

    async fn run_with_input(
        &self,
        args: &[&str],
        input: Option<&str>,
        timeout: Duration,
    ) -> Result<String, AdbError> {
        let path = self.executable_path().await.ok_or(AdbError::NotFound)?;
        run_executable(&path, args, input, timeout).await
    }

    pub async fn version(&self) -> Result<String, AdbError> {
        self.run(&["version"], VERSION_TIMEOUT).await
    }

    /// mDNS lets adb find phones without typing an address. Some adb builds or networks lack it.
    pub(crate) async fn check_mdns(&self) -> Result<(), AdbError> {
        let out = self.run(&["mdns", "check"], NETWORK_TIMEOUT).await?;
        let lower = out.to_lowercase();
        if lower.contains("mdns daemon version")
            && !lower.contains("unavailable")
            && !lower.contains("error")
        {
            Ok(())
        } else {
            Err(AdbError::MdnsUnsupported)
        }
    }

    pub(crate) async fn list_mdns_services(&self) -> Result<Vec<MdnsService>, AdbError> {
        let out = self.run(&["mdns", "services"], NETWORK_TIMEOUT).await?;
        Ok(parse_mdns_services(&out))
    }

    /// The code goes on adb's standard input, so it never shows in the process list, and only
    /// adb's verdict is ever reported.
    pub async fn pair(&self, address: &str, code: &str) -> Result<(), AdbError> {
        let out = self
            .run_with_input(&["pair", address], Some(code), NETWORK_TIMEOUT)
            .await?;
        if out.to_lowercase().contains("successfully paired") {
            return Ok(());
        }
        Err(verdict_or(&out, AdbError::PairFailed))
    }

    pub async fn connect(&self, address: &str) -> Result<(), AdbError> {
        let out = self.run(&["connect", address], NETWORK_TIMEOUT).await?;
        let verdict = last_line(&out).to_lowercase();
        if verdict.starts_with("connected") || verdict.starts_with("already connected") {
            return Ok(());
        }
        Err(verdict_or(&out, AdbError::ConnectFailed))
    }

    pub async fn disconnect(&self, address: &str) -> Result<(), AdbError> {
        if !is_wifi_device_id(address) {
            return Err(AdbError::NotWifi);
        }
        self.run(&["disconnect", address], NETWORK_TIMEOUT)
            .await
            .map(|_| ())
    }

    /// Reads the developer options the settings screen shows. Both are plain `settings get` calls.
    pub async fn device_settings(&self, device_id: &str) -> Result<DeviceSettings, AdbError> {
        let get = |key: DeviceSettingKey| {
            let (table, name) = (key.table(), key.name());
            async move {
                self.run(
                    &["-s", device_id, "shell", "settings", "get", table, name],
                    NETWORK_TIMEOUT,
                )
                .await
            }
        };
        let (touches, awake) = tokio::join!(
            get(DeviceSettingKey::ShowTouches),
            get(DeviceSettingKey::StayAwake)
        );
        let (touches, awake) = (touches?, awake?);
        Ok(DeviceSettings {
            show_touches: touches.trim() == "1",
            // 0 is off; any other bitmask (USB, AC, wireless) keeps the screen on while charging.
            stay_awake: !matches!(awake.trim(), "" | "0" | "null"),
        })
    }

    pub async fn set_device_setting(
        &self,
        device_id: &str,
        key: DeviceSettingKey,
        enabled: bool,
    ) -> Result<(), AdbError> {
        let value = if enabled { key.on_value() } else { "0" };
        self.run(
            &[
                "-s",
                device_id,
                "shell",
                "settings",
                "put",
                key.table(),
                key.name(),
                value,
            ],
            NETWORK_TIMEOUT,
        )
        .await
        .map(|_| ())
    }

    pub async fn install_apk(&self, device_id: &str, apk_path: &Path) -> Result<(), AdbError> {
        let apk = apk_path.to_string_lossy();
        let out = self
            .run(
                &["-s", device_id, "install", "-r", "-t", &apk],
                INSTALL_TIMEOUT,
            )
            .await?;
        if out.lines().any(|line| line.starts_with("Success")) {
            Ok(())
        } else {
            Err(verdict_or(&out, AdbError::InstallFailed))
        }
    }

    /// Lists the attached phones, with the name people know each one by.
    pub async fn list_devices(&self) -> Result<Vec<AndroidDevice>, AdbError> {
        let out = self.run(&["devices", "-l"], NETWORK_TIMEOUT).await?;
        let mut devices = parse_adb_devices_output(&out);

        lock(&self.device_names).retain(|id, _| devices.iter().any(|device| &device.id == id));

        let names = join_all(devices.iter().map(|device| self.look_up_name(device))).await;
        for (device, name) in devices.iter_mut().zip(names) {
            device.display_name = name.or_else(|| device.model.as_deref().map(friendly_model_name));
        }
        Ok(devices)
    }

    /// Reads the phone's marketing name once; only a phone that is online can answer.
    async fn look_up_name(&self, device: &AndroidDevice) -> Option<String> {
        if let Some(cached) = lock(&self.device_names).get(&device.id) {
            return cached.clone();
        }
        if device.status != DeviceStatus::Device {
            return None;
        }
        let command = device_name_shell_command();
        let answer = self
            .run(&["-s", &device.id, "shell", &command], DEVICE_NAME_TIMEOUT)
            .await;
        // A phone that has just come online may not answer yet; ask again on the next refresh.
        let output = answer.ok()?;
        let name = parse_device_name(&output);
        lock(&self.device_names).insert(device.id.clone(), name.clone());
        name
    }
}

/// Spawns `executable`, writes `input` to its standard input, and waits for it, killing it when
/// the timeout expires.
async fn run_executable(
    executable: &Path,
    args: &[&str],
    input: Option<&str>,
    timeout: Duration,
) -> Result<String, AdbError> {
    let mut child = Command::new(executable)
        .args(args)
        .stdin(if input.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(|error| match error.kind() {
            std::io::ErrorKind::NotFound => AdbError::NotFound,
            _ => AdbError::Io(error),
        })?;
    if let (Some(input), Some(mut stdin)) = (input, child.stdin.take()) {
        use tokio::io::AsyncWriteExt;
        stdin.write_all(format!("{input}\n").as_bytes()).await?;
    }

    let output = tokio::time::timeout(timeout, child.wait_with_output())
        .await
        .map_err(|_| AdbError::TimedOut)??;

    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    if output.status.success() {
        Ok(format!("{stdout}\n{stderr}").trim().to_owned())
    } else {
        let message = stderr.trim();
        Err(AdbError::Failed(if message.is_empty() {
            stdout.trim().to_owned()
        } else {
            message.to_owned()
        }))
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::testing::ScratchDir;

    /// A fake `adb`: a shell script whose `case` body decides what each command prints.
    fn fake_adb(body: &str) -> (ScratchDir, PathBuf) {
        let dir = ScratchDir::new("cli");
        let script = dir.file("adb", &script_text(body), true);
        (dir, script)
    }

    fn script_text(body: &str) -> String {
        format!("#!/bin/sh\ncase \"$*\" in\n{body}\nesac\n")
    }

    fn cli_with(script: &Path) -> AdbCli {
        let cli = AdbCli::with_env(PathEnv::default());
        cli.set_custom_path(Some(script.to_path_buf()));
        cli
    }

    #[tokio::test]
    async fn spawning_a_missing_executable_is_reported_as_adb_not_found() {
        let result = run_executable(
            Path::new("/nonexistent/adb"),
            &["version"],
            None,
            Duration::from_secs(1),
        )
        .await;
        assert!(matches!(result, Err(AdbError::NotFound)), "{result:?}");
    }

    #[tokio::test]
    async fn a_path_picked_while_a_lookup_runs_is_not_overwritten_by_it() {
        use std::future::Future;
        use std::task::{Context, Waker};

        let dir = ScratchDir::new("cli-race");
        let old = dir.file("old-adb", "#!/bin/sh\n", true);
        let new = dir.file("new-adb", "#!/bin/sh\n", true);
        for _ in 0..100 {
            let cli = AdbCli::with_env(PathEnv::default());
            cli.set_custom_path(Some(old.clone()));
            let mut lookup = Box::pin(cli.executable_path());
            if lookup
                .as_mut()
                .poll(&mut Context::from_waker(Waker::noop()))
                .is_ready()
            {
                continue;
            }
            cli.set_custom_path(Some(new.clone()));
            assert_eq!(lookup.await, Some(old.clone()));
            assert_eq!(cli.executable_path().await, Some(new));
            return;
        }
        panic!("the lookup never waited on the disk");
    }

    #[tokio::test]
    async fn lists_devices_with_marketing_names_and_caches_them() {
        let (_dir, script) = fake_adb(
            r#"
"devices -l") printf 'List of devices attached\nR5CT device usb:1 model:SM_S918B\nZZ offline\n';;
"-s R5CT shell for p in"*) printf 'ro.product.marketname=Masaya Test Phone\nro.product.model=SM-S918B\n';;
*) echo "unexpected: $*" >&2; exit 1;;"#,
        );
        let cli = cli_with(&script);
        let devices = cli.list_devices().await.unwrap();
        assert_eq!(devices.len(), 2);
        // The marketing name comes from the phone, not from the model code in the listing.
        assert_eq!(
            devices[0].display_name.as_deref(),
            Some("Masaya Test Phone")
        );
        // An offline phone cannot answer; its (absent) model gives no name either.
        assert_eq!(devices[1].display_name, None);

        // Break the name lookup: the cached name must still be served.
        std::fs::write(
            &script,
            script_text(
                r#""devices -l") printf 'R5CT device model:SM_S918B\n';;
*) exit 1;;"#,
            ),
        )
        .unwrap();
        let again = cli.list_devices().await.unwrap();
        assert_eq!(again[0].display_name.as_deref(), Some("Masaya Test Phone"));
    }

    #[tokio::test]
    async fn connect_reads_adbs_verdict() {
        let (_dir, script) = fake_adb(
            r#"
"connect 10.0.0.2:5555") echo "connected to 10.0.0.2:5555";;
"connect 10.0.0.3:5555") echo "already connected to 10.0.0.3:5555";;
"connect 10.0.0.4:5555") echo "failed to connect to '10.0.0.4:5555': Connection refused";;
"connect 10.0.0.5:5555") ;;
*) exit 1;;"#,
        );
        let cli = cli_with(&script);
        cli.connect("10.0.0.2:5555").await.unwrap();
        cli.connect("10.0.0.3:5555").await.unwrap();
        match cli.connect("10.0.0.4:5555").await {
            Err(AdbError::Failed(message)) => assert!(message.starts_with("failed to connect")),
            other => panic!("unexpected: {other:?}"),
        }
        assert!(matches!(
            cli.connect("10.0.0.5:5555").await,
            Err(AdbError::ConnectFailed)
        ));
        assert!(matches!(
            cli.disconnect("R5CT").await,
            Err(AdbError::NotWifi)
        ));
    }

    #[tokio::test]
    async fn pair_sends_the_code_on_stdin_and_never_echoes_it() {
        let (_dir, script) = fake_adb(
            r#"
"pair 10.0.0.2:4000")
  printf "Enter pairing code: "
  read code
  case "$code" in
    123456) echo "Successfully paired to 10.0.0.2:4000 [guid=adb-x]";;
    *) echo "Failed: Wrong password or connection was dropped";;
  esac;;
*) exit 1;;"#,
        );
        let cli = cli_with(&script);
        cli.pair("10.0.0.2:4000", "123456").await.unwrap();
        match cli.pair("10.0.0.2:4000", "000000").await {
            Err(AdbError::Failed(message)) => assert!(!message.contains("000000")),
            other => panic!("unexpected: {other:?}"),
        }
    }

    #[tokio::test]
    async fn reads_and_writes_device_settings() {
        let (_dir, script) = fake_adb(
            r#"
"-s R5CT shell settings get system show_touches") echo 1;;
"-s R5CT shell settings get global stay_on_while_plugged_in") echo 7;;
"-s R5CT shell settings put system show_touches 0") echo "put" >> "$0.log";;
"-s R5CT shell settings put global stay_on_while_plugged_in 7") echo "put" >> "$0.log";;
*) exit 1;;"#,
        );
        let cli = cli_with(&script);
        let settings = cli.device_settings("R5CT").await.unwrap();
        assert!(settings.show_touches && settings.stay_awake);
        cli.set_device_setting("R5CT", DeviceSettingKey::ShowTouches, false)
            .await
            .unwrap();
        cli.set_device_setting("R5CT", DeviceSettingKey::StayAwake, true)
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn install_needs_the_success_line() {
        let (_dir, script) = fake_adb(
            r#"
"-s R5CT install -r -t /ok.apk") printf 'Performing Streamed Install\nSuccess\n';;
"-s R5CT install -r -t /bad.apk") printf 'Performing Streamed Install\nFailure [INSTALL_FAILED_OLDER_SDK]\n';;
*) exit 1;;"#,
        );
        let cli = cli_with(&script);
        cli.install_apk("R5CT", Path::new("/ok.apk")).await.unwrap();
        match cli.install_apk("R5CT", Path::new("/bad.apk")).await {
            Err(AdbError::Failed(message)) => assert!(message.contains("INSTALL_FAILED_OLDER_SDK")),
            other => panic!("unexpected: {other:?}"),
        }
    }

    #[tokio::test]
    async fn a_command_that_never_answers_times_out() {
        let (_dir, script) = fake_adb(r#"*) sleep 5;;"#);
        let cli = cli_with(&script);
        let result = cli.run(&["version"], Duration::from_millis(150)).await;
        assert!(matches!(result, Err(AdbError::TimedOut)));
    }

    #[tokio::test]
    async fn verify_executable_recognises_adb() {
        let (_dir, script) = fake_adb(
            r#"version) echo "Android Debug Bridge version 1.0.41";;
*) exit 1;;"#,
        );
        assert!(AdbCli::verify_executable(&script).await);
        let (_dir2, other) = fake_adb(r#"*) echo "not it";;"#);
        assert!(!AdbCli::verify_executable(&other).await);
    }
}
