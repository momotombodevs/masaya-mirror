//! The `masaya.mirror` native view: an `NSView` hosting an `AVSampleBufferDisplayLayer`, fed by a
//! [`LayerSink`]. The layer keeps the video's aspect ratio (`resizeAspect`), the same letterbox
//! `input::mapping` maps through.
//!
//! Props: `session` (the key the screen registered the session under), `inputEnabled` (off
//! while a dialog covers the video), `showClicks` (circles where the video is clicked) and
//! `reduceMotion` (those circles only fade). Events: `attached` (`{ session }`), once the view
//! takes that session's frames; `fileDropped` (`{ path }`), the first file dropped on the video.

use std::sync::Arc;

use dispatch2::MainThreadBound;
use nsh_platform_macos::{ComponentContext, NativeComponent};
use objc2::MainThreadMarker;
use objc2::rc::{Retained, Weak};
use objc2_app_kit::NSView;
use objc2_av_foundation::{AVLayerVideoGravityResizeAspect, AVSampleBufferDisplayLayer};
use serde_json::{Value, json};

use super::activity::NoNap;
use super::input_view::MirrorNSView;
use super::layer_sink::LayerSink;
use crate::mirror::sink::{self, FrameSink, SessionKey};

/// The native view: the video, and the input that goes back to the phone
/// ([`super::input_view`]).
pub(crate) struct MirrorView {
    view: Retained<MirrorNSView>,
    sink: Arc<LayerSink>,
    context: ComponentContext,
    session: Option<SessionKey>,
    _no_nap: NoNap,
}

impl MirrorView {
    pub(crate) fn new(context: ComponentContext, mtm: MainThreadMarker) -> Self {
        // SAFETY: plain object creation and configuration on the main thread.
        let layer = unsafe { AVSampleBufferDisplayLayer::new() };
        if let Some(gravity) = unsafe { AVLayerVideoGravityResizeAspect } {
            unsafe { layer.setVideoGravity(gravity) };
        }
        let sink = Arc::new(LayerSink::new(unsafe { layer.sampleBufferRenderer() }));
        let view = MirrorNSView::new(mtm, sink.video_size());
        {
            let context = context.clone();
            view.on_file_dropped(move |path| {
                context.emit("fileDropped", json!({ "path": path.to_string_lossy() }));
            });
        }
        {
            // The listener runs on the pump's thread: the window is resized on the main one,
            // if the view is still in it.
            let weak = Arc::new(MainThreadBound::new(Weak::from_retained(&view), mtm));
            sink.on_size_change(move |size| {
                let weak = weak.clone();
                dispatch2::DispatchQueue::main().exec_async(move || {
                    let Some(mtm) = MainThreadMarker::new() else {
                        return;
                    };
                    let window = weak.get(mtm).load().and_then(|view| view.window());
                    if let Some(window) = window {
                        super::windows::fit_to_video(&window, size);
                    }
                });
            });
        }
        // A layer-hosting view: the layer is set first, then wanted, so AppKit keeps its frame
        // at the view's bounds and never draws into it.
        view.setLayer(Some(&layer));
        view.setWantsLayer(true);
        Self {
            view,
            sink,
            context,
            session: None,
            _no_nap: NoNap::begin(),
        }
    }

    fn frame_sink(&self) -> Arc<dyn FrameSink> {
        self.sink.clone()
    }

    fn detach(&mut self) {
        self.view.set_input(None, None);
        if let Some(old) = self.session.take() {
            sink::registry().detach(&old, &self.frame_sink());
        }
    }
}

impl NativeComponent for MirrorView {
    fn view(&self) -> Retained<NSView> {
        Retained::into_super(self.view.clone())
    }

    fn set_prop(&mut self, name: &str, value: Option<&Value>) {
        let on = || value.and_then(Value::as_bool).unwrap_or(false);
        match name {
            "showClicks" => return self.view.set_show_clicks(on()),
            "reduceMotion" => return self.view.set_reduce_motion(on()),
            "inputEnabled" => {
                let enabled = value.and_then(Value::as_bool).unwrap_or(true);
                return self.view.set_input_enabled(enabled);
            }
            "session" => {}
            _ => return,
        }
        let session = value.and_then(Value::as_str);
        if session == self.session.as_ref().map(SessionKey::as_str) {
            return;
        }
        self.detach();
        if let Some(key) = session.and_then(|session| sink::registry().open_key(session)) {
            sink::registry().attach(&key, self.frame_sink());
            self.view.set_input(
                sink::registry().input(&key),
                sink::registry().clipboard(&key),
            );
            self.context.emit("attached", json!({ "session": key }));
            self.session = Some(key);
        }
    }
}

impl Drop for MirrorView {
    fn drop(&mut self) {
        self.detach();
        // The sink may outlive the view on the pump's thread (the registry holds it): the
        // listener, which holds the view, goes here on the main thread.
        self.sink.clear_size_listener();
    }
}
