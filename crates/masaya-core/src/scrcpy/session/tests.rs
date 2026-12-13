use super::*;
use crate::scrcpy::control::{motion, ControlMessage, EncodeError};
use crate::scrcpy::stream::fixtures::{audio_header, packet, video_header};
use crate::scrcpy::stream::{MediaPacket, PTS_CONFIG, PTS_KEYFRAME};
use crate::testing::{touch, MockAdb, MockAdbBuilder, ScratchDir};

const SCID: Scid = Scid::new(0xabcd);
const SOCKET: &str = "scrcpy_0000abcd";

fn config() -> StartConfig {
    StartConfig {
        connect_attempts: 30,
        connect_delay: Duration::from_millis(10),
        timeout: Duration::from_secs(10),
        scid: Some(SCID),
    }
}

async fn wait_until(what: &str, done: impl Fn() -> bool) {
    for _ in 0..200 {
        if done() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("{what} never happened");
}

fn killed(mock: &MockAdb) -> bool {
    mock.requests()
        .contains(&format!("shell:{}", SCID.kill_command()))
}

fn jar() -> (ScratchDir, PathBuf) {
    let dir = ScratchDir::new("jar");
    let jar = dir.file("scrcpy-server.jar", "fake jar contents", false);
    (dir, jar)
}

/// Video socket: dummy byte, header, then two packets.
fn video_socket() -> Vec<u8> {
    let mut bytes = vec![0u8];
    bytes.extend(video_header("Pixel 8", VideoCodecId::H264, 1080, 2400));
    bytes.extend(packet(PTS_CONFIG, &[0, 0, 0, 1, 0x67]));
    bytes.extend(packet(PTS_KEYFRAME | 33, &[0, 0, 0, 1, 0x65]));
    bytes
}

fn base(options: &MirrorOptions) -> MockAdbBuilder {
    MockAdb::new()
        .running_shell(
            &launch_command(SCID, options),
            "[server] INFO: Device: Pixel 8\n",
        )
        // Like the real server: the video header only once every socket is connected.
        .accept_all_before_sending(SOCKET)
}

#[tokio::test]
async fn starts_video_and_control_and_streams_packets() {
    let options = MirrorOptions::default();
    let mock = base(&options)
        .abstract_socket(SOCKET, &video_socket())
        // The control socket opens with a clipboard message from the phone.
        .abstract_socket(SOCKET, &[0, 0, 0, 0, 2, b'o', b'k'])
        .start()
        .await;
    let (_dir, jar) = jar();

    let mut session = ScrcpySession::start(
        &AdbServer::new(mock.address()),
        "R5CT",
        &jar,
        &options,
        config(),
    )
    .await
    .unwrap();

    assert_eq!(session.video.codec, VideoCodecId::H264);
    assert_eq!(session.scid, SCID);
    assert_eq!((session.video.width, session.video.height), (1080, 2400));
    assert_eq!(session.video.device_name.as_deref(), Some("Pixel 8"));
    assert!(session.audio.is_none());

    // The server jar was pushed where the launch command expects it.
    let pushed = mock.pushed();
    assert_eq!(pushed[0].0, "/data/local/tmp/scrcpy-server.jar,33188");
    assert_eq!(pushed[0].1, b"fake jar contents");

    let mut video = session.take_video().unwrap();
    assert_eq!(
        video.next().await.unwrap(),
        Some(MediaPacket::Configuration {
            data: vec![0, 0, 0, 1, 0x67]
        })
    );
    assert_eq!(
        video.next().await.unwrap(),
        Some(MediaPacket::Data {
            keyframe: true,
            pts: 33,
            data: vec![0, 0, 0, 1, 0x65]
        })
    );

    let mut clipboard = session.take_clipboard().unwrap();
    assert_eq!(clipboard.recv().await.as_deref(), Some("ok"));

    // No socket was hung up while the session runs: a half-closed video socket makes the
    // real server stop streaming.
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert!(
        mock.closed_sockets().is_empty(),
        "{:?}",
        mock.closed_sockets()
    );

    // Control messages reach the phone, in order.
    let control = session.control();
    control.send(&ControlMessage::Rotate).await.unwrap();
    control
        .send(&ControlMessage::Key {
            action: 0,
            key_code: 4,
            repeat: 0,
            meta_state: 0,
        })
        .await
        .unwrap();
    mock.wait_for_received(SOCKET, 15).await;
    assert_eq!(
        mock.received(SOCKET),
        [&[11u8][..], &[0, 0, 0, 0, 0, 4, 0, 0, 0, 0, 0, 0, 0, 0][..]].concat()
    );
}

#[tokio::test]
async fn connects_audio_between_video_and_control_when_asked() {
    let options = MirrorOptions {
        audio_enabled: true,
        ..MirrorOptions::default()
    };
    let mut audio = audio_header(AudioCodec::Opus);
    audio.extend(packet(PTS_CONFIG, &[1, 2]));
    let mock = base(&options)
        .abstract_socket(SOCKET, &video_socket())
        .abstract_socket(SOCKET, &audio)
        .abstract_socket(SOCKET, &[])
        .start()
        .await;
    let (_dir, jar) = jar();

    let mut session = ScrcpySession::start(
        &AdbServer::new(mock.address()),
        "R5CT",
        &jar,
        &options,
        config(),
    )
    .await
    .unwrap();

    assert_eq!(
        session.audio,
        Some(AudioInfo {
            codec: AudioCodec::Opus
        })
    );
    let mut audio = session.take_audio().unwrap();
    assert_eq!(
        audio.next().await.unwrap(),
        Some(MediaPacket::Configuration { data: vec![1, 2] })
    );
    assert!(
        mock.closed_sockets().is_empty(),
        "{:?}",
        mock.closed_sockets()
    );
}

#[tokio::test]
async fn a_phone_that_cannot_capture_audio_still_mirrors() {
    let options = MirrorOptions {
        audio_enabled: true,
        ..MirrorOptions::default()
    };
    let mock = base(&options)
        .abstract_socket(SOCKET, &video_socket())
        .abstract_socket(SOCKET, &[0, 0, 0, 1]) // audio errored
        .abstract_socket(SOCKET, &[])
        .start()
        .await;
    let (_dir, jar) = jar();
    let session = ScrcpySession::start(
        &AdbServer::new(mock.address()),
        "R5CT",
        &jar,
        &options,
        config(),
    )
    .await
    .unwrap();
    assert!(session.audio.is_none());
}

#[tokio::test]
async fn keeps_trying_while_the_server_boots() {
    let options = MirrorOptions::default();
    let mock = base(&options)
        .refuse_first(SOCKET, 5)
        .abstract_socket(SOCKET, &video_socket())
        .abstract_socket(SOCKET, &[])
        .start()
        .await;
    let (_dir, jar) = jar();
    let session = ScrcpySession::start(
        &AdbServer::new(mock.address()),
        "R5CT",
        &jar,
        &options,
        config(),
    )
    .await
    .unwrap();
    assert_eq!(session.video.width, 1080);
}

#[tokio::test]
async fn a_server_that_dies_before_sending_the_header_is_reported() {
    let options = MirrorOptions::default();
    // The sockets open (video with its dummy byte) but no header comes before the server
    // process ends.
    let mock = MockAdb::new()
        .shell_ending_after(
            &launch_command(SCID, &options),
            "[server] ERROR: Encoder not found\n",
            Duration::from_millis(200),
        )
        .abstract_socket(SOCKET, &[0])
        .abstract_socket(SOCKET, &[])
        .start()
        .await;
    let (_dir, jar) = jar();
    let error = ScrcpySession::start(
        &AdbServer::new(mock.address()),
        "R5CT",
        &jar,
        &options,
        config(),
    )
    .await
    .err()
    .expect("start must fail");
    match &error {
        SessionError::ServerExited { output } => {
            assert_eq!(output, &["[server] ERROR: Encoder not found"]);
        }
        other => panic!("unexpected: {other:?}"),
    }
}

#[tokio::test]
async fn dropping_a_start_in_progress_stops_the_server() {
    let options = MirrorOptions::default();
    let command = launch_command(SCID, &options);
    // The header never comes: the start waits until it is dropped.
    let mock = MockAdb::new()
        .running_shell(&command, "")
        .abstract_socket(SOCKET, &[0])
        .abstract_socket(SOCKET, &[])
        .start()
        .await;
    let (_dir, jar) = jar();
    let address = mock.address();
    let start = tokio::spawn(async move {
        let _ = ScrcpySession::start(
            &AdbServer::new(address),
            "R5CT",
            &jar,
            &MirrorOptions::default(),
            config(),
        )
        .await;
    });
    tokio::time::sleep(Duration::from_millis(200)).await;
    start.abort();
    wait_until("the hang-up", || mock.closed_shells().contains(&command)).await;
    wait_until("the kill", || killed(&mock)).await;
    assert_eq!(mock.closed_shells(), [command]);
}

#[tokio::test]
async fn a_start_that_takes_too_long_gives_up_and_stops_the_server() {
    let options = MirrorOptions::default();
    let command = launch_command(SCID, &options);
    // The server accepts the video socket but never sends its dummy byte.
    let mock = base(&options).abstract_socket(SOCKET, &[]).start().await;
    let (_dir, jar) = jar();
    let error = ScrcpySession::start(
        &AdbServer::new(mock.address()),
        "R5CT",
        &jar,
        &options,
        StartConfig {
            timeout: Duration::from_millis(300),
            ..config()
        },
    )
    .await
    .err()
    .expect("start must fail");
    assert!(matches!(error, SessionError::ConnectFailed), "{error:?}");
    wait_until("the hang-up", || mock.closed_shells().contains(&command)).await;
    wait_until("the kill", || killed(&mock)).await;
}

#[tokio::test]
async fn a_server_that_dies_is_reported_with_its_last_output() {
    let options = MirrorOptions::default();
    // The command ends at once and nothing ever listens.
    let mock = MockAdb::new()
        .shell(
            &launch_command(SCID, &options),
            "[server] ERROR: Could not open video stream\n",
        )
        .start()
        .await;
    let (_dir, jar) = jar();
    let error = ScrcpySession::start(
        &AdbServer::new(mock.address()),
        "R5CT",
        &jar,
        &options,
        config(),
    )
    .await
    .err()
    .expect("start must fail");
    match &error {
        SessionError::ServerExited { output } => {
            assert_eq!(output, &["[server] ERROR: Could not open video stream"]);
        }
        other => panic!("unexpected: {other:?}"),
    }
    assert_eq!(
        error.user_message(Locale::En),
        "scrcpy server exited prematurely: [server] ERROR: Could not open video stream"
    );
}

#[tokio::test]
async fn a_missing_jar_names_the_path_it_expected() {
    let mock = MockAdb::new().start().await;
    let missing = PathBuf::from("/nonexistent/scrcpy-server.jar");
    let error = ScrcpySession::start(
        &AdbServer::new(mock.address()),
        "R5CT",
        &missing,
        &MirrorOptions::default(),
        config(),
    )
    .await
    .err()
    .expect("start must fail");
    assert!(matches!(&error, SessionError::ServerMissing(path) if path == &missing));
    assert_eq!(
        error.user_message(Locale::Es),
        "Falta scrcpy-server. Ejecuta `./scripts/setup-scrcpy.sh`. Ruta: /nonexistent/scrcpy-server.jar"
    );
    assert!(mock.pushed().is_empty(), "nothing is pushed without a jar");
}

#[tokio::test]
async fn the_session_signals_when_the_server_ends_by_itself() {
    let options = MirrorOptions::default();
    let mock = MockAdb::new()
        .shell_ending_after(
            &launch_command(SCID, &options),
            "[server] INFO: Device: Pixel 8\n",
            Duration::from_millis(250),
        )
        .abstract_socket(SOCKET, &video_socket())
        .abstract_socket(SOCKET, &[])
        .start()
        .await;
    let (_dir, jar) = jar();
    let session = ScrcpySession::start(
        &AdbServer::new(mock.address()),
        "R5CT",
        &jar,
        &options,
        config(),
    )
    .await
    .unwrap();

    let mut exited = session.exited();
    assert!(
        !*exited.borrow(),
        "the server is still running right after the start"
    );
    tokio::time::timeout(Duration::from_secs(3), exited.wait_for(|ended| *ended))
        .await
        .expect("the session must notice the server ended")
        .unwrap();
}

#[tokio::test]
async fn shutting_the_session_down_hangs_up_and_kills_the_server() {
    let options = MirrorOptions::default();
    let command = launch_command(SCID, &options);
    let mock = base(&options)
        .abstract_socket(SOCKET, &video_socket())
        .abstract_socket(SOCKET, &[])
        .start()
        .await;
    let (_dir, jar) = jar();
    let session = ScrcpySession::start(
        &AdbServer::new(mock.address()),
        "R5CT",
        &jar,
        &options,
        config(),
    )
    .await
    .unwrap();
    assert!(
        mock.closed_shells().is_empty() && !killed(&mock),
        "the server runs while the session lives"
    );

    session.shutdown().await;

    assert!(killed(&mock), "the server was killed");
    wait_until("the hang-up", || mock.closed_shells().contains(&command)).await;
}

#[tokio::test]
async fn dropping_the_session_kills_the_server_in_the_background() {
    let options = MirrorOptions::default();
    let mock = base(&options)
        .abstract_socket(SOCKET, &video_socket())
        .abstract_socket(SOCKET, &[])
        .start()
        .await;
    let (_dir, jar) = jar();
    let session = ScrcpySession::start(
        &AdbServer::new(mock.address()),
        "R5CT",
        &jar,
        &options,
        config(),
    )
    .await
    .unwrap();
    drop(session);
    wait_until("the kill", || killed(&mock)).await;
}

#[tokio::test]
async fn pointer_moves_are_dropped_when_the_device_is_behind_but_presses_wait() {
    // Nobody drains the queue, like a device that stopped reading.
    let (tx, mut rx) = mpsc::channel(2);
    let handle = ControlHandle { tx };

    assert_eq!(
        handle.send(&touch(motion::MOVE)).await,
        Ok(SendOutcome::Sent)
    );
    assert_eq!(
        handle.send(&touch(motion::MOVE)).await,
        Ok(SendOutcome::Sent)
    );
    assert_eq!(
        handle.send(&touch(motion::MOVE)).await,
        Ok(SendOutcome::Dropped)
    );

    // A press is never dropped: it waits for room.
    let waiting = tokio::spawn({
        let handle = handle.clone();
        async move { handle.send(&touch(motion::UP)).await }
    });
    tokio::time::sleep(Duration::from_millis(30)).await;
    assert!(
        !waiting.is_finished(),
        "a release must wait, not be dropped"
    );
    rx.recv().await.unwrap();
    assert_eq!(waiting.await.unwrap(), Ok(SendOutcome::Sent));
}

#[tokio::test]
async fn sending_after_the_connection_closed_is_an_error() {
    let (tx, rx) = mpsc::channel(1);
    drop(rx);
    let handle = ControlHandle { tx };
    assert_eq!(
        handle.send(&ControlMessage::Rotate).await,
        Err(ControlError::Closed)
    );
    assert_eq!(
        handle.send(&touch(motion::MOVE)).await,
        Err(ControlError::Closed)
    );
}

#[tokio::test]
async fn oversized_text_is_rejected_before_it_is_queued() {
    let (tx, mut rx) = mpsc::channel(1);
    let handle = ControlHandle { tx };
    let result = handle
        .send(&ControlMessage::Text {
            text: "x".repeat(301),
        })
        .await;
    assert_eq!(result, Err(ControlError::Encode(EncodeError::TextTooLong)));
    assert!(rx.try_recv().is_err());
}
