//! macOS system Picture in Picture (AVKit + AVSampleBufferDisplayLayer, macOS 12+).
//!
//! The mpv render thread produces SDR IOSurface-backed `CVPixelBuffer`s (32BGRA). Each frame is
//! wrapped in a `CMSampleBuffer` with its media presentation time and enqueued into an
//! `AVSampleBufferDisplayLayer` hosted in a 1×1 hidden Rune `NativeView` in the window. An
//! `AVPictureInPictureController` built with `AVPictureInPictureControllerContentSource`
//! presents that layer in the system PiP window; its playback delegate forwards play/pause,
//! skip and timeline queries to `State` through `crate::pip`.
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
use objc2_foundation::{NSObject, NSRect};
use std::cell::RefCell;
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
}

// ── Shared state between the UI thread, AVKit's delegates and the mpv render thread ────

static INFO: Mutex<Info> = Mutex::new(Info {
    time: 0.0, duration: 0.0, paused: false, speed: 1.0, loaded: false, buffering: false,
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

struct Feed {
    /// Retained by the session in `OBJECTS`; only touched while `FEED` is locked and the
    /// session is alive.
    layer: usize,
    timebase: CFRetained<CMTimebase>,
    format: Option<CFRetained<CMVideoFormatDescription>>,
    width: usize,
    height: usize,
    last_time: f64,
    enqueued: bool,
}

static FEED: Mutex<Option<Feed>> = Mutex::new(None);

struct Objects {
    controller: Retained<AnyObject>,
    _source: Retained<AnyObject>,
    layer: Retained<AnyObject>,
    _delegate: Retained<AnyObject>,
    #[allow(dead_code)]
    timebase: CFRetained<CMTimebase>,
}

thread_local! {
    static OBJECTS: RefCell<Option<Objects>> = const { RefCell::new(None) };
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
                let layer = as_ptr(&obj.layer);
                let _: () = msg_send![layer, removeFromSuperlayer];
            }
            // Dropping obj releases controller, source, delegate, layer and timebase on the
            // main thread after the layer is detached.
        }
    });
}

// ── Delegate object (AVPictureInPictureControllerDelegate + sample buffer playback) ────

fn with_timebase(f: impl FnOnce(&CMTimebase)) {
    OBJECTS.with(|o| {
        if let Some(obj) = o.borrow().as_ref() { f(&obj.timebase); }
    });
}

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
        #[unsafe(method(pictureInPictureControllerWillStartPictureInPicture:))]
        fn will_start(&self, _controller: &AnyObject) {
            RUNNING.store(true, Ordering::SeqCst);
            START_PENDING.store(false, Ordering::SeqCst);
            crate::pip::on_started();
        }

        #[unsafe(method(pictureInPictureControllerDidStartPictureInPicture:))]
        fn did_start(&self, _controller: &AnyObject) {
            RUNNING.store(true, Ordering::SeqCst);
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
            let info = *INFO.lock().unwrap_or_else(|e| e.into_inner());
            let mut now = info.time;
            with_timebase(|tb| unsafe {
                let t = tb.time().seconds();
                if t.is_finite() && t >= 0.0 { now = t; }
            });
            {
                let mut i = INFO.lock().unwrap_or_else(|e| e.into_inner());
                i.paused = !playing;
                i.time = now;
            }
            with_timebase(|tb| unsafe {
                let _ = tb.set_time(CMTime::with_seconds(now, 600));
                let _ = tb.set_rate(if playing { info.speed } else { 0.0 });
            });
            invalidate_controller();
            crate::pip::on_set_playing(playing);
        }

        #[unsafe(method(pictureInPictureControllerTimeRangeForPlayback:))]
        fn time_range(&self, _controller: &AnyObject) -> CMTimeRange {
            let info = *INFO.lock().unwrap_or_else(|e| e.into_inner());
            let tb_now = OBJECTS.with(|o| {
                o.borrow().as_ref().map(|x| unsafe { x.timebase.time().seconds() }).unwrap_or(info.time)
            });
            let start = unsafe { CMTime::new(0, 600) };
            if info.duration > 0.0 && info.duration.is_finite() {
                let mut end = info.duration;
                if tb_now.is_finite() { end = end.max(tb_now + 0.05); }
                end = end.max(info.time + 0.05);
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
        fn did_transition(&self, _controller: &AnyObject, _size: CMVideoDimensions) {}

        #[unsafe(method(pictureInPictureController:skipByInterval:completionHandler:))]
        fn skip(&self, _controller: &AnyObject, interval: CMTime, completion: &DynBlock<dyn Fn()>) {
            let secs = unsafe { interval.seconds() };
            let info = *INFO.lock().unwrap_or_else(|e| e.into_inner());
            let max = if info.duration > 0.0 { info.duration } else { f64::MAX };
            let target = (info.time + if secs.is_finite() { secs } else { 0.0 }).clamp(0.0, max);
            {
                let mut i = INFO.lock().unwrap_or_else(|e| e.into_inner());
                i.time = target;
            }
            with_timebase(|tb| unsafe {
                let _ = tb.set_time(CMTime::with_seconds(target, 600));
            });
            OBJECTS.with(|o| {
                if let Some(obj) = o.borrow().as_ref() {
                    unsafe {
                        let _: () = msg_send![as_ptr(&obj.layer), flush];
                        let _: () = msg_send![as_ptr(&obj.controller), invalidatePlaybackState];
                    }
                }
            });
            crate::pip::on_seek_to(target);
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
    let view_ptr = crate::pip::host_view_ptr()
        .ok_or_else(|| "Picture in Picture is not ready yet (no window view).".to_string())?;
    init();

    *INFO.lock().unwrap_or_else(|e| e.into_inner()) = info;

    // Timebase: the media clock the sample-buffer layer and PiP scrubber interpret timestamps
    // against. It runs at the playback rate while playing and stops when paused.
    let timebase = unsafe {
        let clock = CMClock::host_time_clock();
        let mut raw: *mut CMTimebase = ptr::null_mut();
        let rc = CMTimebaseCreateWithSourceClock(ptr::null(), CFRetained::as_ptr(&clock).as_ptr(), &mut raw);
        if rc != 0 || raw.is_null() {
            return Err(format!("Could not create the PiP clock (OSStatus {rc})."));
        }
        let tb = CFRetained::from_raw(NonNull::new(raw).unwrap());
        let rate = if info.paused || !info.loaded || info.buffering { 0.0 } else { info.speed };
        let _ = tb.set_time(CMTime::with_seconds(info.time, 600));
        let _ = tb.set_rate(rate);
        tb
    };

    // AVSampleBufferDisplayLayer, attached to the host view's layer.
    let layer: Retained<AnyObject> = unsafe {
        let cls = AnyClass::get(c"AVSampleBufferDisplayLayer")
            .ok_or_else(|| "AVSampleBufferDisplayLayer is unavailable.".to_string())?;
        let alloc: *mut AnyObject = msg_send![cls, alloc];
        let raw: *mut AnyObject = msg_send![alloc, init];
        let layer = Retained::from_raw(raw)
            .ok_or_else(|| "Could not create the PiP display layer.".to_string())?;
        let _: () = msg_send![as_ptr(&layer), setControlTimebase: CFRetained::as_ptr(&timebase).as_ptr()];
        let view = &*(view_ptr as *const AnyObject);
        let _: () = msg_send![view, setWantsLayer: Bool::YES];
        let parent: *mut AnyObject = msg_send![view, layer];
        if parent.is_null() {
            return Err("The PiP host view has no layer.".into());
        }
        let bounds: NSRect = msg_send![view, bounds];
        let _: () = msg_send![as_ptr(&layer), setFrame: bounds];
        let _: () = msg_send![parent, addSublayer: as_ptr(&layer)];
        layer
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

    OBJECTS.with(|o| {
        *o.borrow_mut() = Some(Objects {
            controller,
            _source: source,
            layer: Retained::clone(&layer),
            _delegate: delegate,
            timebase: timebase.clone(),
        });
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
        last_time: info.time,
        enqueued: false,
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
pub fn submit(pb: *mut c_void, time_hint: Option<f64>) {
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
    let Some(format) = feed.format.as_ref() else { return; };
    let layer = feed.layer as *mut AnyObject;

    unsafe {
        let status: i64 = msg_send![layer, status];
        if status == 2 {
            let _: () = msg_send![layer, flush];
        }
        let ready: Bool = msg_send![layer, isReadyForMoreMediaData];
        // The first frame is always accepted; once buffering starts, drop frames while the
        // layer is full rather than building an unbounded queue.
        if !ready.as_bool() && feed.enqueued { return; }
    }

    let mut time = time_hint.unwrap_or(feed.last_time);
    if !time.is_finite() { time = feed.last_time; }
    time = time.max(0.0);

    // A jump in presentation time (seek or restart): move the control timebase there and drop
    // frames queued for the old position.
    let tb_now = unsafe { feed.timebase.time().seconds() };
    if tb_now.is_finite() && (time - tb_now).abs() > 0.75 {
        unsafe {
            let _ = feed.timebase.set_time(CMTime::with_seconds(time, 600));
            let _: () = msg_send![layer, flush];
        }
    }

    let mut timing = CMSampleTimingInfo {
        duration: unsafe { CMTime::new(1, 30) },
        presentationTimeStamp: unsafe { CMTime::with_seconds(time, 600) },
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
    unsafe {
        let _: () = msg_send![layer, enqueueSampleBuffer: CFRetained::as_ptr(&sb).as_ptr()];
    }
    feed.last_time = time;
    feed.enqueued = true;

    if START_PENDING.swap(false, Ordering::SeqCst) {
        unsafe {
            dispatch_async_f(&raw const _dispatch_main_q, ptr::null_mut(), start_on_main);
        }
    }
}

// ── State sync (UI thread) ──────────────────────────────────────────────────────────────

/// Updates the shared playback snapshot and keeps the layer's control timebase in step with
/// the player (play/pause, speed, seeks and duration changes), telling AVKit to refresh its UI.
pub fn sync(info: Info) {
    let prev = {
        let mut i = INFO.lock().unwrap_or_else(|e| e.into_inner());
        let prev = *i;
        *i = info;
        prev
    };
    let timebase = OBJECTS.with(|o| o.borrow().as_ref().map(|x| x.timebase.clone()));
    let Some(tb) = timebase else { return; };
    let now = unsafe { tb.time().seconds() };
    let want_rate = if info.paused || !info.loaded || info.buffering { 0.0 } else { info.speed };
    let state_changed = prev.paused != info.paused
        || prev.loaded != info.loaded
        || prev.buffering != info.buffering
        || prev.speed != info.speed;
    let drift = if now.is_finite() { (now - info.time).abs() } else { 0.0 };
    let seeked = drift > 0.5;
    let resync = drift > 0.15;
    let duration_changed = prev.duration != info.duration;

    if want_rate == 0.0 {
        if state_changed || resync {
            unsafe {
                let _ = tb.set_time(CMTime::with_seconds(info.time.max(0.0), 600));
                let _ = tb.set_rate(0.0);
            }
        }
    } else if state_changed || resync {
        unsafe {
            let _ = tb.set_time(CMTime::with_seconds(info.time.max(0.0), 600));
            let _ = tb.set_rate(want_rate);
        }
    }
    if seeked {
        OBJECTS.with(|o| {
            if let Some(obj) = o.borrow().as_ref() {
                unsafe { let _: () = msg_send![as_ptr(&obj.layer), flush]; }
            }
        });
    }
    if state_changed || seeked || resync || duration_changed {
        invalidate_controller();
    }
}
