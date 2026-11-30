//! Runs Masaya directly on macOS (`cargo run -p masaya-nsh`).

#[cfg(target_os = "macos")]
fn main() -> impl std::process::Termination {
    use nsh_platform_macos as platform;

    // The terminal (`RUST_LOG`) and `~/Library/Logs/Masaya/nsh.log`; with metrics on, the
    // measurements' lines whatever `RUST_LOG` says.
    masaya_nsh::logging::init(masaya_nsh::metrics::enabled());
    std::thread::spawn(masaya_nsh::macos::recorder::sweep_stale_files);
    let components = platform::Components::default();
    masaya_nsh::macos::register(&components);
    // Runs once the app's loop starts, after `run_app` has made the list window and its menu,
    // which the app's localized menu replaces.
    dispatch2::DispatchQueue::main().exec_async(masaya_nsh::macos::menu::install);
    let exit = platform::run_app(
        platform::AppSource::Rust(platform::Root::of::<masaya_nsh::App>()),
        platform::AppOptions {
            title: "Masaya".to_owned(),
            app_id: masaya_nsh::APP_ID.to_owned(),
            size: (420, 800),
            components,
            // Closing the list hides it: the mirror windows stay, and the Dock brings it back.
            keep_alive_on_close: true,
            ..Default::default()
        },
    );
    shutdown();
    exit
}

/// How long quitting waits for the recordings the closing windows save.
#[cfg(target_os = "macos")]
const SAVES_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(15);

/// ⌘Q: every mirror window closes with its session, and what they were recording is saved,
/// before the process ends.
#[cfg(target_os = "macos")]
fn shutdown() {
    masaya_nsh::macos::windows::close_all();
    masaya_nsh::macos::recorder::wait_for_saves(SAVES_TIMEOUT);
}

#[cfg(not(target_os = "macos"))]
compile_error!("masaya-nsh is a macOS spike: run it on macOS 14+ (Apple Silicon).");
