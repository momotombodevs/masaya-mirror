//! Checks against a real phone. Run with the phone's serial:
//! `MASAYA_TEST_SERIAL=<serial> cargo test -p masaya-core --test real_phone -- --ignored`.

use std::path::Path;
use std::time::Duration;

use masaya_core::adb::AdbServer;
use masaya_core::scrcpy::options::Scid;
use masaya_core::scrcpy::{MirrorOptions, ScrcpySession, StartConfig};

async fn server_running(adb: &AdbServer, serial: &str, scid: u32) -> bool {
    let processes = adb.shell(serial, "ps -A -o ARGS").await.unwrap();
    processes
        .lines()
        .any(|line| line.contains("scrcpy.Server") && line.contains(&format!(" scid={scid:x} ")))
}

async fn start(adb: &AdbServer, serial: &str, scid: u32) -> ScrcpySession {
    let jar = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../resources/scrcpy-server/scrcpy-server.jar");
    let config = StartConfig {
        scid: Some(Scid::new(scid)),
        ..StartConfig::default()
    };
    let session = ScrcpySession::start(adb, serial, &jar, &MirrorOptions::default(), config)
        .await
        .expect("the mirror starts");
    assert!(server_running(adb, serial, scid).await, "the server runs");
    session
}

#[tokio::test]
#[ignore = "needs a phone: set MASAYA_TEST_SERIAL"]
async fn closing_a_session_leaves_no_server_on_the_phone() {
    let serial = std::env::var("MASAYA_TEST_SERIAL").expect("set MASAYA_TEST_SERIAL");
    let adb = AdbServer::default();
    let base = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .subsec_nanos()
        & 0x7fff_fffe;

    start(&adb, &serial, base).await.shutdown().await;
    assert!(
        !server_running(&adb, &serial, base).await,
        "shutdown killed the server"
    );

    drop(start(&adb, &serial, base ^ 1).await);
    for _ in 0..30 {
        if !server_running(&adb, &serial, base ^ 1).await {
            return;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("dropping the session left its server running");
}
