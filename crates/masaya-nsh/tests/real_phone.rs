//! The video path against a real phone: scrcpy session, packets, H.264 or H.265 → CoreMedia →
//! the display layer's renderer, a screenshot and an MP4. Needs a phone with USB debugging and
//! `adb`:
//!
//! ```sh
//! MASAYA_TEST_SERIAL=$(adb get-serialno) cargo test -p masaya-nsh --test real_phone -- --ignored
//! ```
#![cfg(target_os = "macos")]

mod common;

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use masaya_core::adb::AdbServer;
use masaya_core::scrcpy::options::Scid;
use masaya_core::scrcpy::{VideoCodec, VideoCodecId};
use masaya_nsh::input::events::{Geometry, InputEvent, InputTranslator};
use masaya_nsh::input::mapping::{VideoSize, ViewSize};
use masaya_nsh::macos::frames::screenshot;
use masaya_nsh::macos::layer_sink::LayerSink;
use masaya_nsh::macos::mp4::Mp4Writer;
use masaya_nsh::macos::recorder::{self, Recorded};
use masaya_nsh::mirror::codec::{CodecConfig, hevc_supported};
use masaya_nsh::mirror::control::forward_in_order;
use masaya_nsh::mirror::gop::Frame;
use masaya_nsh::mirror::leftovers::{self, Ledger};
use masaya_nsh::mirror::pump::pump;
use masaya_nsh::mirror::sink::{FrameSink, RecordSink, Registry, new_key};
use masaya_nsh::settings::{SETTINGS_PATH_ENV, Settings, SettingsHub};
use masaya_nsh::source::{AdbSource, DeviceSource};
use masaya_nsh::tempfiles::TempKind;
use objc2_av_foundation::AVSampleBufferDisplayLayer;

/// How long the stream settles before the input, and how long it is watched after.
const SETTLE: Duration = Duration::from_secs(2);
const WATCH: Duration = Duration::from_secs(3);

/// Counts the packets while handing them to the sink.
struct Counting {
    inner: Arc<LayerSink>,
    packets: AtomicU64,
}

impl FrameSink for Counting {
    fn configure(&self, config: &CodecConfig) {
        self.packets.fetch_add(1, Ordering::Relaxed);
        self.inner.configure(config);
    }
    fn frame(&self, frame: &Frame) {
        self.packets.fetch_add(1, Ordering::Relaxed);
        self.inner.frame(frame);
    }
}

#[test]
#[ignore = "needs a phone: set MASAYA_TEST_SERIAL"]
fn a_real_phone_streams_frames_and_follows_a_tap_and_a_swipe() {
    common::isolate();
    let Ok(serial) = std::env::var("MASAYA_TEST_SERIAL") else {
        panic!("set MASAYA_TEST_SERIAL to the phone's serial (adb get-serialno)");
    };
    let runtime = tokio::runtime::Runtime::new().expect("a runtime");
    // SAFETY: plain object creation; the layer is never shown.
    let layer = unsafe { AVSampleBufferDisplayLayer::new() };
    let sink = Arc::new(LayerSink::new(unsafe { layer.sampleBufferRenderer() }));
    let counting = Arc::new(Counting {
        inner: sink.clone(),
        packets: AtomicU64::new(0),
    });

    let report = runtime.block_on(async {
        let source = Arc::new(AdbSource::default());
        let started = Instant::now();
        let mut session = source
            .start_mirror(serial)
            .await
            .expect("the mirror starts");
        let start_time = started.elapsed();
        let video = VideoSize {
            width: session.video.width,
            height: session.video.height,
        };
        let codec = session.video.codec;
        let reader = session.take_video().expect("a video stream");

        let registry = Arc::new(Registry::default());
        let key = new_key("phone");
        registry.open(&key);
        registry.attach(&key, counting.clone() as Arc<dyn FrameSink>);
        let (pump_registry, pump_key) = (registry.clone(), key.clone());
        let pumping =
            tokio::spawn(async move { pump(reader, codec, &pump_registry, &pump_key).await });

        tokio::time::sleep(SETTLE).await;
        let before = counting.packets.load(Ordering::Relaxed);

        // The input path the view uses: events → translator → one ordered channel → control.
        let (sender, messages) = tokio::sync::mpsc::unbounded_channel();
        let control = session.control();
        let sent = Arc::new(AtomicU64::new(0));
        let sent_count = sent.clone();
        let forwarding = tokio::spawn(forward_in_order(messages, move |message| {
            let (control, sent_count) = (control.clone(), sent_count.clone());
            async move {
                let ok = control.send(&message).await.is_ok();
                if ok {
                    sent_count.fetch_add(1, Ordering::Relaxed);
                }
                ok
            }
        }));
        // A view the size of the video, flipped: view points are phone pixels.
        let geometry = Geometry {
            view: ViewSize {
                width: f64::from(video.width),
                height: f64::from(video.height),
            },
            video,
            flipped: true,
        };
        let (w, h) = (f64::from(video.width), f64::from(video.height));
        let mut translator = InputTranslator::default();
        let mut send = |event: InputEvent| {
            sender
                .send(translator.translate(&event, geometry))
                .expect("the input task runs");
        };
        // A tap on the status bar, then a swipe down from the top (the notification shade).
        send(InputEvent::MouseDown { x: w / 2.0, y: 4.0 });
        send(InputEvent::MouseUp { x: w / 2.0, y: 4.0 });
        tokio::time::sleep(Duration::from_millis(300)).await;
        send(InputEvent::MouseDown { x: w / 2.0, y: 4.0 });
        for step in 1..=10 {
            let y = 4.0 + (h * 0.6 - 4.0) * f64::from(step) / 10.0;
            send(InputEvent::MouseDragged { x: w / 2.0, y });
            tokio::time::sleep(Duration::from_millis(16)).await;
        }
        send(InputEvent::MouseUp {
            x: w / 2.0,
            y: h * 0.6,
        });
        tokio::time::sleep(WATCH).await;
        let after = counting.packets.load(Ordering::Relaxed);
        // Close the shade again with Back (the right button).
        send(InputEvent::RightMouseDown);
        tokio::time::sleep(Duration::from_millis(500)).await;

        let server_exited = *session.exited().borrow();
        let still_pumping = !pumping.is_finished();
        drop(sender);
        let _ = forwarding.await;
        leftovers::shutdown(session).await;
        pumping.abort();
        (
            start_time,
            video,
            before,
            after,
            sent.load(Ordering::Relaxed),
            server_exited,
            still_pumping,
        )
    });

    let (start, video, before, after, sent, server_exited, still_pumping) = report;
    let stats = sink.stats();
    eprintln!(
        "start {start:?}, video {video:?}, packets before input {before}, after {after}, \
         input messages sent {sent}, {stats:?}"
    );
    assert!(stats.configurations >= 1, "the codec configuration arrived");
    assert!(
        stats.enqueued >= 1,
        "at least the first keyframe reached the renderer"
    );
    assert!(!sink.failed(), "the renderer decoded what it got");
    assert_eq!(stats.renderer_failures, 0);
    // tap (2) + swipe (1 down, 10 moves, 1 up) + back (2)
    assert_eq!(sent, 16, "every input message reached the control socket");
    assert!(
        !server_exited && still_pumping,
        "the session stayed alive through the input"
    );
    assert!(
        after > before,
        "the screen changed after the input: new frames arrived"
    );
}

#[test]
#[ignore = "needs a phone: set MASAYA_TEST_SERIAL"]
fn a_real_phone_asked_for_h265_streams_it_to_the_view_a_screenshot_and_an_mp4() {
    common::isolate();
    let Ok(serial) = std::env::var("MASAYA_TEST_SERIAL") else {
        panic!("set MASAYA_TEST_SERIAL to the phone's serial (adb get-serialno)");
    };
    assert!(hevc_supported(), "this Mac decodes H.265 in hardware");
    let mut settings = Settings::default();
    settings.mirror.video_codec = VideoCodec::H265;
    let source = Arc::new(AdbSource::with_settings(SettingsHub::in_memory(settings)));
    let runtime = tokio::runtime::Runtime::new().expect("a runtime");
    // SAFETY: plain object creation; the layer is never shown.
    let layer = unsafe { AVSampleBufferDisplayLayer::new() };
    let sink = Arc::new(LayerSink::new(unsafe { layer.sampleBufferRenderer() }));
    let path = TempKind::Recording.path("mp4");
    let recording = recorder::start(Box::new(Mp4Writer::new(path.clone()))).expect("a recording");

    let (codec, png, recorded) = runtime.block_on(async {
        let mut session = source
            .start_mirror(serial)
            .await
            .expect("the mirror starts");
        let codec = session.video.codec;
        let reader = session.take_video().expect("a video stream");
        let registry = Arc::new(Registry::default());
        let key = new_key("phone");
        registry.open(&key);
        registry.attach(&key, sink.clone() as Arc<dyn FrameSink>);
        registry
            .record(&key, recording.recorder.clone() as Arc<dyn RecordSink>)
            .expect("the session is open");
        let (pump_registry, pump_key) = (registry.clone(), key.clone());
        let pumping =
            tokio::spawn(async move { pump(reader, codec, &pump_registry, &pump_key).await });
        tokio::time::sleep(SETTLE + WATCH).await;

        let snapshot = registry.snapshot(&key).expect("a keyframe arrived");
        let png = screenshot(&snapshot).map_err(|error| format!("{error:?}"));
        recording.recorder.close();
        let recorded = recording.finished.await.expect("the recording finished");
        leftovers::shutdown(session).await;
        pumping.abort();
        (codec, png, recorded)
    });

    let stats = sink.stats();
    eprintln!("codec {codec:?}, {stats:?}, recorded {recorded:?}");
    assert_eq!(codec, VideoCodecId::H265, "the phone sent H.265");
    assert!(stats.configurations >= 1, "the codec configuration arrived");
    assert!(
        stats.enqueued >= 1,
        "the first keyframe reached the renderer"
    );
    assert_eq!(stats.invalid, 0);
    assert!(!sink.failed(), "the renderer decoded what it got");
    assert_eq!(stats.renderer_failures, 0);
    assert!(png.expect("a screenshot").starts_with(b"\x89PNG\r\n\x1a\n"));
    assert_eq!(recorded, Ok(Recorded::Saved(path.clone())));
    let mp4 = std::fs::read(&path).expect("the mp4");
    std::fs::remove_file(&path).ok();
    assert!(mp4.windows(4).any(|window| window == b"hvc1"));
}

/// Set only in the child process that
/// [`a_server_left_by_a_killed_app_is_stopped_on_its_phones_next_start`] starts and kills.
const LEFTOVER_CHILD_ENV: &str = "MASAYA_TEST_LEFTOVER_CHILD";

/// The app that gets killed: starts a mirror and waits. A no-op unless the leftover test runs it.
#[test]
#[ignore = "run as a child process by the leftover test"]
fn leftover_child_starts_a_mirror_and_waits_to_be_killed() {
    if std::env::var_os(LEFTOVER_CHILD_ENV).is_none() {
        return;
    }
    assert!(
        std::env::var_os(SETTINGS_PATH_ENV).is_some(),
        "the parent's isolated settings"
    );
    let serial = std::env::var("MASAYA_TEST_SERIAL").expect("the parent's serial");
    let runtime = tokio::runtime::Runtime::new().expect("a runtime");
    runtime.block_on(async {
        let _session = Arc::new(AdbSource::default())
            .start_mirror(serial)
            .await
            .expect("the mirror starts");
        std::future::pending::<()>().await;
    });
}

#[test]
#[ignore = "needs a phone: set MASAYA_TEST_SERIAL"]
fn a_server_left_by_a_killed_app_is_stopped_on_its_phones_next_start() {
    common::isolate();
    let Ok(serial) = std::env::var("MASAYA_TEST_SERIAL") else {
        panic!("set MASAYA_TEST_SERIAL to the phone's serial (adb get-serialno)");
    };
    let ledger = Ledger::app().expect("the isolated settings have a folder");
    let runtime = tokio::runtime::Runtime::new().expect("a runtime");
    let adb = AdbServer::default();
    let runs = |scid: Scid| {
        let command = format!("pgrep -f '[s]cid={:x} ' || true", scid.id());
        let output = runtime
            .block_on(adb.shell(&serial, &command))
            .expect("adb shell");
        !output.trim().is_empty()
    };

    let mut child = std::process::Command::new(std::env::current_exe().expect("the test binary"))
        .args([
            "--exact",
            "leftover_child_starts_a_mirror_and_waits_to_be_killed",
            "--ignored",
        ])
        .env(LEFTOVER_CHILD_ENV, "1")
        .stdout(std::process::Stdio::null())
        .spawn()
        .expect("the child starts");
    let owner = child.id();
    let deadline = Instant::now() + Duration::from_secs(30);
    let left = loop {
        let entry = ledger
            .entries()
            .into_iter()
            .find(|entry| entry.owner == owner);
        if let Some(entry) = entry.filter(|entry| runs(entry.scid)) {
            break entry.scid;
        }
        assert!(Instant::now() < deadline, "the child's server never ran");
        std::thread::sleep(Duration::from_millis(200));
    };
    child.kill().expect("kill -9");
    child.wait().expect("the child ended");
    std::thread::sleep(Duration::from_secs(1));
    let survived = runs(left);

    let session = runtime
        .block_on(Arc::new(AdbSource::default()).start_mirror(serial.clone()))
        .expect("the next mirror starts");
    let entries = ledger.entries();
    let still_runs = runs(left);
    let started = session.scid;
    let new_runs = runs(started);
    runtime.block_on(leftovers::shutdown(session));
    eprintln!("the killed app's server outlived its app: {survived}");
    assert!(
        !entries.iter().any(|entry| entry.owner == owner),
        "the killed app's entry was dropped: {entries:?}"
    );
    assert!(!still_runs, "the killed app's server was stopped");
    assert!(new_runs, "the new session's server runs");
    assert!(
        !ledger.entries().iter().any(|entry| entry.scid == started),
        "the closed session's entry went"
    );
}
