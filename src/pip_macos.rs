//! macOS system Picture in Picture (AVKit + AVSampleBufferDisplayLayer, macOS 12+).
//!
//! The mpv render thread produces SDR IOSurface-backed `CVPixelBuffer`s (32BGRA). Each frame is
//! wrapped in a `CMSampleBuffer` timed for the moment mpv wants it on screen and enqueued into an
//! `AVSampleBufferDisplayLayer`. The layer lives in an offscreen borderless `NSWindow` sized to
//! the video: AVKit sizes the PiP video renderer from the layer's visible bounds, so a tiny or
//! clipped host would produce a 0-pixel PiP render target. An `AVPictureInPictureController`
//! built with `AVPictureInPictureControllerContentSource` presents that layer in the system PiP
//! window; its playback delegate forwards play/pause, skip and timeline queries to `State`
//! through `crate::pip`.
//!
//! The AVKit classes are called through the Objective-C runtime (`msg_send!`) because Splice
//! does not link an AVKit binding crate; CoreMedia types/functions come from `objc2-core-media`.

#![allow(unsafe_code)]

use crate::pip::Info;
use block2::DynBlock;
use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject};
use objc2::runtime::Bool;
use objc2::{ClassType, MainThreadMarker, define_class, msg_send, sel};
use objc2_core_foundation::CFRetained;
use objc2_core_media::{
    CMClock, CMSampleBuffer, CMSampleTimingInfo, CMTime, CMTimeRange,
    CMTimebase, CMVideoDimensions, CMVideoFormatDescription,
    kCMTimeInvalid, kCMTimePositiveInfinity,
};
use objc2_core_video::{CVImageBuffer, CVPixelBufferGetHeight, CVPixelBufferGetWidth};
use objc2_foundation::{NSObject, NSRect, NSSize, NSString};
use std::cell::{Cell, RefCell};
use std::ffi::{c_char, c_void};
use std::ptr::{self, NonNull};
use std::sync::Mutex;
use std::sync::Once;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, Ordering};

#[link(name = "AVKit", kind = "framework")]
unsafe extern "C" {}

#[link(name = "AVFoundation", kind = "framework")]
unsafe extern "C" {}

#[link(name = "CoreMedia", kind = "framework")]
unsafe extern "C" {}

unsafe extern "C" {
    fn CMTimebaseCreateWithSourceClock(
        allocator: *const c_void,
        source_clock: *const CMClock,
        timebase_out: *mut *mut CMTimebase,
    ) -> i32;
    fn dispatch_async_f(
        queue: *const c_void,
        context: *mut c_void,
        work: extern "C" fn(*mut c_void),
    );
    fn dispatch_after_f(
        when: u64,
        queue: *const c_void,
        context: *mut c_void,
        work: extern "C" fn(*mut c_void),
    );
    fn dispatch_time(when: u64, delta: i64) -> u64;
    static _dispatch_main_q: c_void;
    fn objc_getProtocol(name: *const c_char) -> *mut c_void;
    fn class_addProtocol(cls: *mut c_void, protocol: *mut c_void) -> bool;
    fn object_getClassName(obj: *mut AnyObject) -> *const c_char;
}

// ── Shared state between the UI thread, AVKit's delegates and the mpv render thread ────

static INFO: Mutex<Info> = Mutex::new(Info {
    time: 0.0, duration: 0.0, paused: false, seek: None, loaded: false,
    width: 0, height: 0,
});

/// Whether a PiP session exists (including one still waiting for its first frame to start).
static ACTIVE: AtomicBool = AtomicBool::new(false);
/// Whether AVKit has actually entered the PiP window lifecycle (WillStart..DidStop).
static RUNNING: AtomicBool = AtomicBool::new(false);
/// Set once a frame was enqueued; starts the controller on the main thread.
static START_PENDING: AtomicBool = AtomicBool::new(false);
/// 1 when the app itself requested the stop (leaving via the player/stop/shutdown).
static STOP_INTENT: AtomicU8 = AtomicU8::new(0);
/// Set when the user presses the PiP window's restore button.
static RESTORE_REQUESTED: AtomicBool = AtomicBool::new(false);
/// How many times the pending start retried waiting for `isPictureInPicturePossible`.
static START_ATTEMPTS: AtomicU32 = AtomicU32::new(0);

/// Timestamps are in microseconds.
const SCALE: i32 = 1_000_000;

fn cm(secs: f64) -> CMTime { unsafe { CMTime::new((secs * SCALE as f64).round() as i64, SCALE) } }

/// How far the clock may sit from mpv's position before it is set again. While playing, the
/// clock advances on its own and frames are placed by their display time, so an offset below
/// this (mpv's audio buffer catching up with a new speed) only shows as a slightly early or
/// late scrubber.
const MAX_DRIFT: f64 = 0.25;

/// How long after its due time each frame is shown. mpv only hands a frame over once the one
/// before it is due, which at high frame rates leaves less time than rendering takes. A fixed
/// delay keeps the frames evenly spaced, and is too short to notice against the sound.
const DISPLAY_DELAY: f64 = 0.025;

/// What mpv knows about a frame at the moment it is rendered.
pub struct FrameTiming {
    /// mpv's position, up to one frame away from the rendered one.
    pub position: Option<f64>,
    /// When mpv wants the frame on screen, in host clock seconds; `None` for a redraw.
    pub display_at: Option<f64>,
    /// Playback is advancing: not paused, seeking, buffering or ended.
    pub running: bool,
    pub speed: f64,
}

/// The host clock (`mach_absolute_time`), in seconds.
pub fn host_now() -> f64 { unsafe { CMClock::host_time_clock().time().seconds() } }

/// The layer, and the clock its frames and the PiP controls run on.
///
/// While playing, the timebase runs freely at the playback speed. A frame's timestamp is the
/// time the clock will show when that frame is due, so CoreMedia presents it at exactly that
/// moment. The clock is only set when playback starts, stops, changes speed or seeks.
struct Feed {
    /// Retained by the session in `OBJECTS`; only touched while `FEED` is locked and the
    /// session is alive.
    layer: usize,
    timebase: CFRetained<CMTimebase>,
    format: Option<CFRetained<CMVideoFormatDescription>>,
    width: usize,
    height: usize,
    /// The clock shows `anchor.0` at host time `anchor.1` and advances at `rate` (0 when stopped).
    anchor: (f64, f64),
    rate: f64,
    /// Target of a seek in progress. The clock waits there, and frames show as they arrive.
    seek: Option<f64>,
    /// Timestamp of the newest frame in the layer's queue.
    last: Option<f64>,
    last_display_at: f64,
}

impl Feed {
    fn time_at(&self, host: f64) -> f64 { self.anchor.0 + (host - self.anchor.1) * self.rate }

    fn set_clock(&mut self, rate: f64, time: f64, host: f64) {
        self.anchor = (time, host);
        self.rate = rate;
        unsafe { let _ = self.timebase.set_rate_and_anchor_time(rate, cm(time), cm(host)); }
    }

    /// Stops the clock at `time`, unless it already waits there.
    fn stop_at(&mut self, time: f64) {
        if self.rate == 0.0 && (self.anchor.0 - time).abs() < 0.001 { return; }
        self.set_clock(0.0, time, host_now());
        refresh_controls();
    }

    /// Discards queued frames; the one on screen stays.
    fn flush(&mut self) {
        self.last = None;
        unsafe { let _: () = msg_send![self.layer as *mut AnyObject, flush]; }
    }

    /// Follows mpv starting, stopping or changing speed. A stopped clock starts with the next
    /// frame, whose display time is known.
    fn transport(&mut self, running: bool, speed: f64) {
        if self.rate == 0.0 { return; }
        let now = host_now();
        if !running {
            // mpv has already moved on to the last frame it rendered: stop there.
            let time = self.time_at(now);
            self.stop_at(self.last.map_or(time, |last| last.max(time)));
        } else if speed != self.rate {
            // Watch Together's small corrections don't change what the controls show.
            let visible = (speed - self.rate).abs() > 0.02;
            self.set_clock(speed, self.time_at(now), now);
            if visible { refresh_controls(); }
        }
    }

    /// Picks the frame's timestamp, setting the clock first when it has to be.
    fn timestamp(&mut self, frame: &FrameTiming) -> f64 {
        self.transport(frame.running, frame.speed);
        let now = host_now();
        if frame.running && self.seek.is_none() {
            if let Some(at) = frame.display_at.map(|at| at + DISPLAY_DELAY) {
                let time = self.time_at(at);
                let position = frame.position.unwrap_or(time);
                let interval = (at - self.last_display_at).max(0.0) * self.rate;
                self.last_display_at = at;
                if self.rate == 0.0 || (time - position).abs() > MAX_DRIFT + interval {
                    self.set_clock(frame.speed, position, at);
                    refresh_controls();
                    return position;
                }
                return time;
            }
            // The current frame again (new subtitles, PiP just opened): replaces its queued copy.
            if self.rate != 0.0 {
                let time = self.time_at(now);
                return self.last.map_or(time, |last| last.max(time));
            }
        }
        let time = self.seek.or(frame.position).unwrap_or_else(|| self.time_at(now));
        self.stop_at(time);
        time
    }
}

/// Tells AVKit, on the main thread, that what the PiP controls show has changed.
fn refresh_controls() {
    static PENDING: AtomicBool = AtomicBool::new(false);
    extern "C" fn refresh(_: *mut c_void) {
        PENDING.store(false, Ordering::SeqCst);
        invalidate_controller();
    }
    if !PENDING.swap(true, Ordering::SeqCst) {
        unsafe { dispatch_async_f(&raw const _dispatch_main_q, ptr::null_mut(), refresh); }
    }
}

/// Called on mpv's event thread when playback starts, stops or changes speed.
pub fn transport(running: bool, speed: f64) {
    if let Some(feed) = FEED.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
        feed.transport(running, speed);
    }
}
static FEED: Mutex<Option<Feed>> = Mutex::new(None);

struct Objects {
    controller: Retained<AnyObject>,
    _source: Retained<AnyObject>,
    layer: Retained<AnyObject>,
    window: Retained<AnyObject>,
    content: Retained<AnyObject>,
    _delegate: Retained<AnyObject>,
    timebase: CFRetained<CMTimebase>,
}

thread_local! {
    static OBJECTS: RefCell<Option<Objects>> = const { RefCell::new(None) };
    /// Last `(width, height)` the PiP layer/window were sized to, main thread only.
    static APPLIED_SIZE: Cell<(usize, usize)> = const { Cell::new((0, 0)) };
    static OBSERVER_INSTALLED: Cell<bool> = const { Cell::new(false) };
}

fn as_ptr(obj: &AnyObject) -> *mut AnyObject { obj as *const AnyObject as *mut AnyObject }

/// Whether the mpv render thread should render the SDR path for PiP.
pub fn active() -> bool { ACTIVE.load(Ordering::SeqCst) }

fn clear_feed() {
    let old = FEED.lock().unwrap_or_else(|e| e.into_inner()).take();
    drop(old);
}

fn cleanup_session() {
    clear_feed();
    ACTIVE.store(false, Ordering::SeqCst);
    RUNNING.store(false, Ordering::SeqCst);
    START_PENDING.store(false, Ordering::SeqCst);
    OBJECTS.with(|o| {
        if let Some(obj) = o.borrow_mut().take() {
            unsafe {
                if let Some(center_cls) = AnyClass::get(c"NSNotificationCenter") {
                    let center: *mut AnyObject = msg_send![center_cls, defaultCenter];
                    if !center.is_null() {
                        let _: () = msg_send![center, removeObserver: as_ptr(&obj._delegate)];
                    }
                }
                let layer = as_ptr(&obj.layer);
                let _: () = msg_send![layer, removeFromSuperlayer];
                let _: () = msg_send![as_ptr(&obj.window), orderOut: ptr::null_mut::<AnyObject>()];
            }
            APPLIED_SIZE.with(|s| s.set((0, 0)));
            OBSERVER_INSTALLED.with(|c| c.set(false));
            // Dropping obj releases controller, source, delegate, layer, window and timebase on
            // the main thread after the layer is detached.
        }
    });
}

// ── Delegate object (AVPictureInPictureControllerDelegate + sample buffer playback) ────

/// Sizes the layer and its offscreen host window to the video's pixel dimensions on the main
/// thread. AVKit measures the PiP video render size from the layer's visible extent, so the host
/// must match the video rather than being a tiny placeholder.
fn resize_on_main(width: usize, height: usize) {
    let (width, height) = (width.max(1), height.max(1));
    if APPLIED_SIZE.with(|s| s.get()) == (width, height) { return; }
    let rect = NSRect {
        origin: objc2_foundation::NSPoint { x: 0.0, y: 0.0 },
        size: NSSize { width: width as f64, height: height as f64 },
    };
    OBJECTS.with(|o| {
        if let Some(obj) = o.borrow().as_ref() {
            unsafe {
                let _: () = msg_send![as_ptr(&obj.layer), setFrame: rect];
                let _: () = msg_send![as_ptr(&obj.layer), setBounds: rect];
                let _: () = msg_send![as_ptr(&obj.content), setFrame: rect];
                let _: () = msg_send![as_ptr(&obj.window), setContentSize: NSSize { width: width as f64, height: height as f64 }];
            }
            APPLIED_SIZE.with(|s| s.set((width, height)));
        }
    });
}

fn objc_name(obj: *mut AnyObject) -> String {
    if obj.is_null() { return String::new(); }
    unsafe {
        let p = object_getClassName(obj);
        if p.is_null() { String::new() } else { std::ffi::CStr::from_ptr(p).to_string_lossy().into_owned() }
    }
}

fn find_pip_window() -> *mut AnyObject {
    unsafe {
        let Some(cls) = AnyClass::get(c"NSApplication") else { return ptr::null_mut() };
        let app: *mut AnyObject = msg_send![cls, sharedApplication];
        if app.is_null() { return ptr::null_mut(); }
        let wins: *mut AnyObject = msg_send![app, windows];
        if wins.is_null() { return ptr::null_mut(); }
        let n: usize = msg_send![wins, count];
        for i in 0..n {
            let w: *mut AnyObject = msg_send![wins, objectAtIndex: i];
            let name = objc_name(w).to_lowercase();
            if name.contains("pippanel") || name.contains("pictureinpicture") {
                return w;
            }
        }
        ptr::null_mut()
    }
}

/// Hides AVKit's broken CALayerHost mirror overlay inside the PiP panel. On macOS the
/// AVSampleBufferDisplayLayer PiP path draws an empty black `AVPictureInPictureCALayerHostView`
/// over the correctly scaled video layer; hiding it leaves only the real video.
fn hide_broken_pip_overlay(view: *mut AnyObject) {
    if view.is_null() { return; }
    unsafe {
        if objc_name(view) == "AVPictureInPictureCALayerHostView" {
            let _: () = msg_send![view, setHidden: Bool::YES];
        }
        let subviews: *mut AnyObject = msg_send![view, subviews];
        if !subviews.is_null() {
            let count: usize = msg_send![subviews, count];
            for i in 0..count {
                let sv: *mut AnyObject = msg_send![subviews, objectAtIndex: i];
                hide_broken_pip_overlay(sv);
            }
        }
    }
}

fn install_pip_frame_observer(content: *mut AnyObject) {
    if OBSERVER_INSTALLED.with(|c| c.get()) { return; }
    let Some(delegate) = OBJECTS.with(|o| o.borrow().as_ref().map(|obj| as_ptr(&obj._delegate) as usize)) else { return };
    let Some(center_cls) = AnyClass::get(c"NSNotificationCenter") else { return };
    unsafe {
        let _: () = msg_send![content, setPostsFrameChangedNotifications: Bool::YES];
        let center: *mut AnyObject = msg_send![center_cls, defaultCenter];
        if center.is_null() { return; }
        let name = NSString::from_str("NSViewFrameDidChangeNotification");
        let _: () = msg_send![center, addObserver: delegate as *mut AnyObject, selector: sel!(pipFrameChanged:), name: &*name, object: content];
        OBSERVER_INSTALLED.with(|c| c.set(true));
    }
}

/// Keeps the source sample-buffer window/layer in step with the system PiP panel. AVKit's
/// macOS PiP mirrors the sample-buffer layer 1:1, so the source must match the PiP content's
/// pixel size for the video to fill it (otherwise only the bottom-left crop is visible).
/// Returns whether a PiP panel exists and was configured.
fn configure_pip_window() -> bool {
    unsafe {
        let pip_window = find_pip_window();
        if pip_window.is_null() { return false; }
        let content: *mut AnyObject = msg_send![pip_window, contentView];
        if content.is_null() { return false; }
        hide_broken_pip_overlay(content);
        install_pip_frame_observer(content);

        let bounds: NSRect = msg_send![content, bounds];
        let pip_scale: f64 = msg_send![pip_window, backingScaleFactor];
        let Some((src_scale, src_window, src_content, src_layer)) = OBJECTS.with(|o| {
            o.borrow().as_ref().map(|obj| {
                let s: f64 = msg_send![as_ptr(&obj.window), backingScaleFactor];
                (s, as_ptr(&obj.window), as_ptr(&obj.content), as_ptr(&obj.layer))
            })
        }) else { return true };
        if bounds.size.width <= 0.0 || bounds.size.height <= 0.0 { return true; }
        if !src_scale.is_finite() || src_scale <= 0.0 || !pip_scale.is_finite() || pip_scale <= 0.0 { return true; }
        let ratio = pip_scale / src_scale;
        let width = bounds.size.width * ratio;
        let height = bounds.size.height * ratio;
        let key = (width.round().max(1.0) as usize, height.round().max(1.0) as usize);
        if APPLIED_SIZE.with(|s| s.get()) == key { return true; }
        let rect = NSRect {
            origin: objc2_foundation::NSPoint { x: 0.0, y: 0.0 },
            size: NSSize { width, height },
        };
        let _: () = msg_send![src_window, setContentSize: NSSize { width, height }];
        let _: () = msg_send![src_content, setFrame: rect];
        let _: () = msg_send![src_layer, setFrame: rect];
        let _: () = msg_send![src_layer, setBounds: rect];
        let _: () = msg_send![src_layer, setContentsScale: src_scale];
        APPLIED_SIZE.with(|s| s.set(key));
        true
    }
}

extern "C" fn configure_on_main(_: *mut c_void) { configure_pip_window(); }

fn invalidate_controller() {
    OBJECTS.with(|o| {
        if let Some(obj) = o.borrow().as_ref() {
            unsafe { let _: () = msg_send![as_ptr(&obj.controller), invalidatePlaybackState]; }
        }
    });
}

define_class!(
    #[unsafe(super(NSObject))]
    #[name = "SplicePiPDelegate"]
    struct Delegate;

    impl Delegate {
        #[unsafe(method(pipFrameChanged:))]
        fn pip_frame_changed(&self, _note: &AnyObject) {
            configure_pip_window();
        }

        #[unsafe(method(pictureInPictureControllerWillStartPictureInPicture:))]
        fn will_start(&self, _controller: &AnyObject) {
            RUNNING.store(true, Ordering::SeqCst);
            START_PENDING.store(false, Ordering::SeqCst);
            crate::pip::on_started();
        }

        #[unsafe(method(pictureInPictureControllerDidStartPictureInPicture:))]
        fn did_start(&self, _controller: &AnyObject) {
            RUNNING.store(true, Ordering::SeqCst);
            configure_pip_window();
            unsafe {
                let when = dispatch_time(0, 60_000_000);
                dispatch_after_f(when, &raw const _dispatch_main_q, ptr::null_mut(), configure_on_main);
                let when = dispatch_time(0, 250_000_000);
                dispatch_after_f(when, &raw const _dispatch_main_q, ptr::null_mut(), configure_on_main);
            }
            crate::pip::on_started();
        }

        #[unsafe(method(pictureInPictureController:failedToStartPictureInPictureWithError:))]
        fn failed_to_start(&self, _controller: &AnyObject, error: &AnyObject) {
            let msg = unsafe {
                let desc: *mut AnyObject = msg_send![error, localizedDescription];
                if desc.is_null() {
                    "couldn't start".to_string()
                } else {
                    let s: *mut objc2_foundation::NSString = desc.cast();
                    (*s).to_string()
                }
            };
            cleanup_session();
            crate::pip::on_failed(&msg);
        }

        #[unsafe(method(pictureInPictureControllerWillStopPictureInPicture:))]
        fn will_stop(&self, _controller: &AnyObject) {}

        #[unsafe(method(pictureInPictureControllerDidStopPictureInPicture:))]
        fn did_stop(&self, _controller: &AnyObject) {
            let intent = STOP_INTENT.swap(0, Ordering::SeqCst);
            let restored = RESTORE_REQUESTED.swap(false, Ordering::SeqCst);
            cleanup_session();
            if intent != 0 { return; }
            if restored {
                // Render a fresh frame on the normal (HDR when applicable) path now that PiP
                // has fully stopped.
                crate::pip::on_restore();
                return;
            }
            // The user closed the PiP window with its close button: stop playback.
            crate::pip::on_closed();
        }

        #[unsafe(method(pictureInPictureController:restoreUserInterfaceForPictureInPictureStopWithCompletionHandler:))]
        fn restore_ui(&self, _controller: &AnyObject, completion: &DynBlock<dyn Fn(Bool)>) {
            // A stop we requested ourselves (leaving PiP from the app, lab off, playback
            // stopping) already restored the UI or is tearing playback down; nothing to do.
            if STOP_INTENT.load(Ordering::SeqCst) == 1 {
                completion.call((Bool::YES,));
                return;
            }
            RESTORE_REQUESTED.store(true, Ordering::SeqCst);
            // Bring the app (and its window) forward with the player screen restored.
            unsafe {
                let cls = AnyClass::get(c"NSApplication");
                if let Some(cls) = cls {
                    let app: *mut AnyObject = msg_send![cls, sharedApplication];
                    if !app.is_null() {
                        let _: () = msg_send![app, activateIgnoringOtherApps: Bool::YES];
                    }
                }
            }
            crate::pip::on_restore();
            completion.call((Bool::YES,));
        }

        #[unsafe(method(pictureInPictureController:setPlaying:))]
        fn set_playing(&self, _controller: &AnyObject, playing: Bool) {
            let playing = playing.as_bool();
            INFO.lock().unwrap_or_else(|e| e.into_inner()).paused = !playing;
            invalidate_controller();
            crate::pip::on_set_playing(playing);
        }

        #[unsafe(method(pictureInPictureControllerTimeRangeForPlayback:))]
        fn time_range(&self, _controller: &AnyObject) -> CMTimeRange {
            let info = *INFO.lock().unwrap_or_else(|e| e.into_inner());
            let tb_now = OBJECTS.with(|o| {
                o.borrow().as_ref().map(|x| unsafe { x.timebase.time().seconds() }).unwrap_or(0.0)
            });
            let start = unsafe { CMTime::new(0, 600) };
            if info.duration > 0.0 && info.duration.is_finite() {
                let mut end = info.duration;
                if tb_now.is_finite() { end = end.max(tb_now + 0.05); }
                unsafe { CMTimeRange::new(start, CMTime::with_seconds(end, 600)) }
            } else {
                let dur = unsafe { kCMTimePositiveInfinity };
                unsafe { CMTimeRange::new(start, dur) }
            }
        }

        #[unsafe(method(pictureInPictureControllerIsPlaybackPaused:))]
        fn is_paused(&self, _controller: &AnyObject) -> Bool {
            let info = *INFO.lock().unwrap_or_else(|e| e.into_inner());
            Bool::new(info.paused || !info.loaded)
        }

        #[unsafe(method(pictureInPictureController:didTransitionToRenderSize:))]
        fn did_transition(&self, _controller: &AnyObject, _size: CMVideoDimensions) {
            configure_pip_window();
        }

        #[unsafe(method(pictureInPictureController:skipByInterval:completionHandler:))]
        fn skip(&self, _controller: &AnyObject, interval: CMTime, completion: &DynBlock<dyn Fn()>) {
            let secs = unsafe { interval.seconds() };
            if secs.is_finite() { crate::pip::on_skip(secs); }
            completion.call(());
        }
    }
);

/// Adds the AVKit delegate protocol conformances to the dynamically defined class once.
pub fn init() {
    static PROTOCOLS: Once = Once::new();
    PROTOCOLS.call_once(|| unsafe {
        let cls = Delegate::class() as *const AnyClass as *mut c_void;
        for name in [
            c"AVPictureInPictureControllerDelegate",
            c"AVPictureInPictureSampleBufferPlaybackDelegate",
        ] {
            let proto = objc_getProtocol(name.as_ptr());
            if !proto.is_null() { class_addProtocol(cls, proto); }
        }
    });
}

// ── Starting / stopping ─────────────────────────────────────────────────────────────────

pub fn start(info: Info) -> Result<(), String> {
    if MainThreadMarker::new().is_none() {
        return Err("Picture in Picture must start on the main thread.".into());
    }
    if OBJECTS.with(|o| o.borrow().is_some()) {
        return Err("Picture in Picture is already running or closing.".into());
    }
    let ctrl_cls = AnyClass::get(c"AVPictureInPictureController")
        .ok_or_else(|| "Picture in Picture needs macOS 12 or later.".to_string())?;
    let src_cls = AnyClass::get(c"AVPictureInPictureControllerContentSource")
        .ok_or_else(|| "Picture in Picture needs macOS 12 or later.".to_string())?;
    unsafe {
        let supported: Bool = msg_send![ctrl_cls, isPictureInPictureSupported];
        if !supported.as_bool() {
            return Err("This Mac does not support Picture in Picture.".into());
        }
        let has_init: Bool = msg_send![ctrl_cls, instancesRespondToSelector: sel!(initWithContentSource:)];
        if !has_init.as_bool() {
            return Err("Picture in Picture needs macOS 12 or later.".into());
        }
    }
    init();

    *INFO.lock().unwrap_or_else(|e| e.into_inner()) = info;

    // Timebase: the media clock the sample-buffer layer and PiP scrubber interpret timestamps
    // against. It waits at the current position until the first frame starts it.
    let timebase = unsafe {
        let clock = CMClock::host_time_clock();
        let mut raw: *mut CMTimebase = ptr::null_mut();
        let rc = CMTimebaseCreateWithSourceClock(ptr::null(), CFRetained::as_ptr(&clock).as_ptr(), &mut raw);
        if rc != 0 || raw.is_null() {
            return Err(format!("Could not create the PiP clock (OSStatus {rc})."));
        }
        let tb = CFRetained::from_raw(NonNull::new(raw).unwrap());
        let _ = tb.set_time(cm(info.time));
        tb
    };

    let size = if info.width > 0 && info.height > 0 {
        (usize::try_from(info.width).unwrap_or(1280).min(3840), usize::try_from(info.height).unwrap_or(720).min(3840))
    } else {
        (1280, 720)
    };

    // AVSampleBufferDisplayLayer in a borderless offscreen window sized to the video. AVKit
    // requires the layer to be in a window hierarchy and sizes the PiP renderer to the layer's
    // visible bounds; the window sits far off every screen so nothing shows in the app window.
    let (layer, content): (Retained<AnyObject>, Retained<AnyObject>) = unsafe {
        let cls = AnyClass::get(c"AVSampleBufferDisplayLayer")
            .ok_or_else(|| "AVSampleBufferDisplayLayer is unavailable.".to_string())?;
        let alloc: *mut AnyObject = msg_send![cls, alloc];
        let raw: *mut AnyObject = msg_send![alloc, init];
        let layer = Retained::from_raw(raw)
            .ok_or_else(|| "Could not create the PiP display layer.".to_string())?;
        let _: () = msg_send![as_ptr(&layer), setControlTimebase: CFRetained::as_ptr(&timebase).as_ptr()];
        let gravity = NSString::from_str("AVLayerVideoGravityResizeAspect");
        let _: () = msg_send![as_ptr(&layer), setVideoGravity: &*gravity];
        let _: () = msg_send![as_ptr(&layer), setContentsScale: 1.0f64];
        if let Some(ns_color_cls) = AnyClass::get(c"NSColor") {
            let black: *mut AnyObject = msg_send![ns_color_cls, blackColor];
            if !black.is_null() {
                let cg: *mut AnyObject = msg_send![black, CGColor];
                let _: () = msg_send![as_ptr(&layer), setBackgroundColor: cg];
            }
        }

        let view_cls = AnyClass::get(c"NSView")
            .ok_or_else(|| "Could not create the PiP host view.".to_string())?;
        let rect = NSRect {
            origin: objc2_foundation::NSPoint { x: 0.0, y: 0.0 },
            size: NSSize { width: size.0 as f64, height: size.1 as f64 },
        };
        let content_alloc: *mut AnyObject = msg_send![view_cls, alloc];
        let content = Retained::from_raw(msg_send![content_alloc, initWithFrame: rect])
            .ok_or_else(|| "Could not create the PiP host view.".to_string())?;
        let _: () = msg_send![as_ptr(&content), setWantsLayer: Bool::YES];
        let parent: *mut AnyObject = msg_send![as_ptr(&content), layer];
        if parent.is_null() {
            return Err("The PiP host view has no layer.".into());
        }
        let _: () = msg_send![as_ptr(&layer), setFrame: rect];
        let _: () = msg_send![as_ptr(&layer), setBounds: rect];
        let _: () = msg_send![parent, addSublayer: as_ptr(&layer)];

        (layer, content)
    };

    // Delegate.
    let delegate: Retained<AnyObject> = unsafe {
        let alloc: *mut AnyObject = msg_send![Delegate::class(), alloc];
        let raw: *mut AnyObject = msg_send![alloc, init];
        Retained::from_raw(raw).ok_or_else(|| "Could not create the PiP delegate.".to_string())?
    };

    // Content source and controller.
    let (source, controller): (Retained<AnyObject>, Retained<AnyObject>) = unsafe {
        let s_alloc: *mut AnyObject = msg_send![src_cls, alloc];
        let s_raw: *mut AnyObject = msg_send![s_alloc,
            initWithSampleBufferDisplayLayer: as_ptr(&layer),
            playbackDelegate: as_ptr(&delegate)];
        let source = Retained::from_raw(s_raw)
            .ok_or_else(|| "Could not create the PiP content source.".to_string())?;
        let c_alloc: *mut AnyObject = msg_send![ctrl_cls, alloc];
        let c_raw: *mut AnyObject = msg_send![c_alloc, initWithContentSource: as_ptr(&source)];
        let controller = Retained::from_raw(c_raw)
            .ok_or_else(|| "Could not create the PiP controller.".to_string())?;
        let _: () = msg_send![as_ptr(&controller), setDelegate: as_ptr(&delegate)];
        (source, controller)
    };

    // Created after the controller succeeds so a failed start never leaves an ordered window.
    let window: Retained<AnyObject> = unsafe {
        let win_cls = AnyClass::get(c"NSWindow")
            .ok_or_else(|| "Could not create the PiP host window.".to_string())?;
        let frame = NSRect {
            origin: objc2_foundation::NSPoint { x: -20_000.0, y: -20_000.0 },
            size: NSSize { width: size.0 as f64, height: size.1 as f64 },
        };
        let win_alloc: *mut AnyObject = msg_send![win_cls, alloc];
        let window = Retained::from_raw(msg_send![win_alloc,
            initWithContentRect: frame,
            styleMask: 0u64,
            backing: 2i64,
            defer: Bool::NO])
            .ok_or_else(|| "Could not create the PiP host window.".to_string())?;
        let _: () = msg_send![as_ptr(&window), setContentView: as_ptr(&content)];
        let _: () = msg_send![as_ptr(&window), setReleasedWhenClosed: Bool::NO];
        let _: () = msg_send![as_ptr(&window), setIgnoresMouseEvents: Bool::YES];
        let _: () = msg_send![as_ptr(&window), setHasShadow: Bool::NO];
        let _: () = msg_send![as_ptr(&window), orderFront: ptr::null_mut::<AnyObject>()];
        window
    };

    OBJECTS.with(|o| {
        *o.borrow_mut() = Some(Objects {
            controller,
            _source: source,
            layer: Retained::clone(&layer),
            window,
            content,
            _delegate: delegate,
            timebase: timebase.clone(),
        });
        APPLIED_SIZE.with(|s| s.set(size));
    });

    STOP_INTENT.store(0, Ordering::SeqCst);
    RESTORE_REQUESTED.store(false, Ordering::SeqCst);
    RUNNING.store(false, Ordering::SeqCst);
    START_ATTEMPTS.store(0, Ordering::SeqCst);
    START_PENDING.store(true, Ordering::SeqCst);
    ACTIVE.store(true, Ordering::SeqCst);
    // `OBJECTS` owns the layer; `FEED` is always cleared before `OBJECTS` is dropped.
    let layer_ptr = as_ptr(&layer) as usize;
    drop(layer);
    *FEED.lock().unwrap_or_else(|e| e.into_inner()) = Some(Feed {
        layer: layer_ptr,
        timebase,
        format: None,
        width: 0,
        height: 0,
        anchor: (info.time, host_now()),
        rate: 0.0,
        seek: None,
        last: None,
        last_display_at: 0.0,
    });
    Ok(())
}

/// Stops the active PiP session at the app's request (returning to the player or stopping
/// playback); the AVKit DidStop callback finishes releasing the objects.
pub fn stop() {
    START_PENDING.store(false, Ordering::SeqCst);
    ACTIVE.store(false, Ordering::SeqCst);
    clear_feed();
    let has_session = OBJECTS.with(|o| o.borrow().is_some());
    if !has_session { return; }
    if !RUNNING.load(Ordering::SeqCst) {
        // Not started yet: AVKit will not send a DidStop.
        cleanup_session();
        return;
    }
    STOP_INTENT.store(1, Ordering::SeqCst);
    let controller = OBJECTS.with(|o| {
        o.borrow().as_ref().map(|obj| as_ptr(&obj.controller) as usize)
    });
    if let Some(ptr) = controller {
        unsafe { let _: () = msg_send![ptr as *mut AnyObject, stopPictureInPicture]; }
    }
}

// ── Frame feed from the mpv render thread ───────────────────────────────────────────────

extern "C" fn start_on_main(_: *mut c_void) {
    if !ACTIVE.load(Ordering::SeqCst) { return; }
    let size = FEED.lock().unwrap_or_else(|e| e.into_inner())
        .as_ref()
        .filter(|f| f.width > 0 && f.height > 0)
        .map(|f| (f.width, f.height));
    if !configure_pip_window() {
        if let Some((w, h)) = size { resize_on_main(w, h); }
    }
    let controller = OBJECTS.with(|o| {
        o.borrow().as_ref().map(|obj| as_ptr(&obj.controller) as usize)
    });
    let Some(ptr) = controller else { return; };
    let possible: Bool = unsafe { msg_send![ptr as *mut AnyObject, isPictureInPicturePossible] };
    if !possible.as_bool() {
        // The layer may not be ready for display yet; retry shortly (also covers a paused
        // video that has no further frames to trigger another attempt).
        if ACTIVE.load(Ordering::SeqCst) {
            if START_ATTEMPTS.fetch_add(1, Ordering::SeqCst) < 25 {
                unsafe {
                    let when = dispatch_time(0, 100_000_000);
                    dispatch_after_f(when, &raw const _dispatch_main_q, ptr::null_mut(), start_on_main);
                }
            } else {
                START_PENDING.store(true, Ordering::SeqCst);
            }
        }
        return;
    }
    unsafe { let _: () = msg_send![ptr as *mut AnyObject, startPictureInPicture]; }
}

/// Called on the mpv render thread for each rendered SDR frame. Wraps the IOSurface-backed
/// pixel buffer in a timed CMSampleBuffer and enqueues it; the layer retains the buffer until
/// displayed, so the pool only recycles it afterwards.
pub fn submit(pb: *mut c_void, frame: &FrameTiming) {
    if pb.is_null() { return; }
    let mut guard = FEED.lock().unwrap_or_else(|e| e.into_inner());
    let Some(feed) = guard.as_mut() else { return; };
    let image: &CVImageBuffer = unsafe { &*(pb as *const CVImageBuffer) };
    let width = CVPixelBufferGetWidth(image);
    let height = CVPixelBufferGetHeight(image);
    if width == 0 || height == 0 { return; }
    if feed.format.is_none() || feed.width != width || feed.height != height {
        let mut fd: *const CMVideoFormatDescription = ptr::null();
        let rc = unsafe {
            objc2_core_media::CMVideoFormatDescriptionCreateForImageBuffer(
                None, image, NonNull::new(&mut fd as *mut *const CMVideoFormatDescription).unwrap(),
            )
        };
        if rc != 0 || fd.is_null() { return; }
        let fd = unsafe {
            CFRetained::<CMVideoFormatDescription>::from_raw(
                NonNull::new(fd as *mut CMVideoFormatDescription).unwrap(),
            )
        };
        feed.format = Some(fd);
        feed.width = width;
        feed.height = height;
    }
    let layer = feed.layer as *mut AnyObject;
    let status: i64 = unsafe { msg_send![layer, status] };
    if status == 2 { feed.flush(); }

    let time = feed.timestamp(frame);
    let Some(format) = feed.format.as_ref() else { return; };
    let mut timing = CMSampleTimingInfo {
        // Unknown: the source's frame rate may vary, and each frame stays up until the next.
        duration: unsafe { kCMTimeInvalid },
        presentationTimeStamp: cm(time),
        decodeTimeStamp: unsafe { kCMTimeInvalid },
    };
    let mut sb: *mut CMSampleBuffer = ptr::null_mut();
    let rc = unsafe {
        CMSampleBuffer::create_ready_with_image_buffer(
            None,
            image,
            format,
            NonNull::new(&mut timing as *mut CMSampleTimingInfo).unwrap(),
            NonNull::new(&mut sb as *mut *mut CMSampleBuffer).unwrap(),
        )
    };
    if rc != 0 || sb.is_null() { return; }
    let sb = unsafe {
        CFRetained::<CMSampleBuffer>::from_raw(NonNull::new(sb).unwrap())
    };
    // Queued frames from here on are from before a seek or a slower speed, or this frame's
    // earlier copy: this one replaces them.
    if feed.last.is_some_and(|last| last >= time) { feed.flush(); }
    // mpv hands frames over only as they fall due, so the queue stays short without asking the
    // layer whether it wants more.
    unsafe { let _: () = msg_send![layer, enqueueSampleBuffer: CFRetained::as_ptr(&sb).as_ptr()]; }
    feed.last = Some(time);

    if START_PENDING.swap(false, Ordering::SeqCst) {
        unsafe {
            dispatch_async_f(&raw const _dispatch_main_q, ptr::null_mut(), start_on_main);
        }
    }
}

// ── State sync (UI thread) ──────────────────────────────────────────────────────────────

/// Takes over what the PiP controls show from the player and holds the clock at the target of a
/// seek in progress. Play, pause, speed and position come from mpv itself (`transport`, `submit`).
pub fn sync(info: Info) {
    if OBJECTS.with(|o| o.borrow().is_none()) { return; }
    let mut size = None;
    let mut seek_moved = false;
    if let Some(feed) = FEED.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
        if feed.width > 0 && feed.height > 0 { size = Some((feed.width, feed.height)); }
        if feed.seek != info.seek {
            feed.seek = info.seek;
            if let Some(target) = info.seek {
                feed.flush();
                feed.stop_at(target);
                seek_moved = true;
            }
        }
    }
    if !configure_pip_window() {
        if let Some((w, h)) = size { resize_on_main(w, h); }
    }
    let prev = std::mem::replace(&mut *INFO.lock().unwrap_or_else(|e| e.into_inner()), info);
    if seek_moved || prev.paused != info.paused || prev.loaded != info.loaded || prev.duration != info.duration {
        invalidate_controller();
    }
}