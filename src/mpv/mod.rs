//! libmpv playing into a Rune `NativeSurface`.
//!
//! mpv decodes (any container/codec, VideoToolbox hardware decoding where it can) and renders
//! each frame with its OpenGL renderer into an IOSurface-backed `CVPixelBuffer` from a pool.
//! The buffer goes to Rune zero-copy (`NativeSurface::push`), which draws it in its Metal pass;
//! the pool reuses a buffer once Rune has finished reading it.
//!
//! Three threads: the UI (commands, properties), a render thread that owns the CGL context and
//! mpv's render context, and an event thread that turns mpv events into `Snapshot`s.

mod ffi;
pub(crate) mod thumb;

use ffi::*;
use rune::NativeSurface;
use serde::Deserialize;
use std::collections::HashMap;
use std::ffi::{CStr, CString, c_void};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;

/// The mpv client handle. libmpv's client API is thread-safe.
struct Handle(*mut mpv_handle);
unsafe impl Send for Handle {}
unsafe impl Sync for Handle {}

// The track and snapshot shapes are shared with the browser player (`player_state`), so the
// player screen draws both without knowing which decoder filled them in.
pub use crate::player_state::{Snapshot, Track};

pub enum Event {
    Changed(Snapshot),
    /// A seek finished (playback restarted at the new position).
    Seeked(Snapshot),
    /// The file ended: `true` at its natural end, `false` on an error.
    Ended { eof: bool, error: Option<String> },
}

pub struct Player {
    mpv: Arc<Handle>,
    quit: Arc<AtomicBool>,
    render: Option<JoinHandle<()>>,
    events: Option<JoinHandle<()>>,
    wake_render: Arc<(Mutex<bool>, Condvar)>,
    /// Published by the render thread: whether the presentation surface is a true HDR/EDR
    /// target (16-bit float PQ/HLG) rather than the 8-bit SDR surface mpv tone-maps into.
    output_hdr: Arc<AtomicBool>,
    pub surface: NativeSurface,
}

pub struct Options {
    pub url: String,
    pub start: f64,
    pub title: String,
    /// Tests: no audio device at all.
    pub silent: bool,
    /// External subtitle files to load beside the video (saved with a download).
    pub sub_files: Vec<String>,
    /// Initial volume (0–100), set before mpv starts audio.
    pub volume: f64,
    /// Initial muted state, set before mpv starts audio.
    pub muted: bool,
}

fn cstr(s: &str) -> CString { CString::new(s).unwrap_or_default() }

fn error(code: i32) -> String {
    unsafe { CStr::from_ptr(mpv_error_string(code)) }.to_string_lossy().into_owned()
}

impl Player {
    /// Starts playing `opts.url`; `on_event` runs on the event thread.
    pub fn start(opts: Options, surface: NativeSurface, on_event: impl Fn(Event) + Send + 'static) -> Result<Player, String> {
        let raw = unsafe { mpv_create() };
        if raw.is_null() { return Err("Couldn't start mpv.".into()); }
        let mpv = Arc::new(Handle(raw));
        let set = |k: &str, v: &str| unsafe { mpv_set_option_string(raw, cstr(k).as_ptr(), cstr(v).as_ptr()) };
        set("vo", "libmpv");
        set("hwdec", "auto-safe");
        set("keep-open", "yes");
        set("idle", "yes");
        set("input-default-bindings", "no");
        set("input-vo-keyboard", "no");
        set("osc", "no");
        set("terminal", "no");
        set("cache", "yes");
        set("demuxer-max-bytes", "150MiB");
        set("sub-auto", "no");
        set("audio-display", "no");
        set("force-media-title", &opts.title);
        set("user-agent", "Splice");
        // The IOSurface we render into is 8-bit SDR, so HDR video is tone-mapped on the GPU
        // rather than passed through: mpv reads the HDR10/HLG metadata and rolls the highlights
        // into range with a gentle desaturation instead of clipping them.
        set("hdr-tone-mapping", "yes");
        set("tone-mapping", "mobius");
        set("tone-mapping-param", "0.4");
        set("tone-mapping-desaturate", "0.5");
        set("volume", &format!("{:.0}", opts.volume));
        set("mute", if opts.muted { "yes" } else { "no" });
        if opts.silent {
            set("ao", "null");
            set("mute", "yes");
            set("volume", "0");
        }
        if !opts.sub_files.is_empty() { set("sub-files", &opts.sub_files.join(":")); }
        if opts.start > 1.0 { set("start", &format!("{:.3}", opts.start)); }
        let rc = unsafe { mpv_initialize(raw) };
        if rc < 0 { unsafe { mpv_terminate_destroy(raw) }; return Err(format!("mpv: {}", error(rc))); }

        for name in ["time-pos", "duration", "pause", "volume", "mute", "speed", "track-list", "paused-for-cache", "seeking", "demuxer-cache-state", "video-params", "video-out-params"] {
            unsafe { mpv_observe_property(raw, 0, cstr(name).as_ptr(), MPV_FORMAT_NONE) };
        }

        let quit = Arc::new(AtomicBool::new(false));
        let wake_render = Arc::new((Mutex::new(false), Condvar::new()));
        let output_hdr = Arc::new(AtomicBool::new(false));
        let (ready_tx, ready_rx) = std::sync::mpsc::channel::<Result<(), String>>();
        let render = {
            let (mpv, quit, wake, surface, output_hdr) = (mpv.clone(), quit.clone(), wake_render.clone(), surface.clone(), output_hdr.clone());
            std::thread::Builder::new().name("mpv-render".into())
                .spawn(move || render_thread(mpv, quit, wake, surface, output_hdr, ready_tx)).map_err(|e| e.to_string())?
        };
        if let Err(e) = ready_rx.recv().unwrap_or_else(|_| Err("mpv render thread exited".into())) {
            quit.store(true, Ordering::SeqCst);
            let _ = render.join();
            unsafe { mpv_terminate_destroy(raw) };
            return Err(e);
        }
        let events = {
            let (mpv, quit) = (mpv.clone(), quit.clone());
            std::thread::Builder::new().name("mpv-events".into())
                .spawn(move || event_thread(mpv, quit, on_event)).map_err(|e| e.to_string())?
        };
        let player = Player { mpv, quit, render: Some(render), events: Some(events), wake_render, output_hdr, surface };
        player.command(&["loadfile", &opts.url, "replace"]);
        Ok(player)
    }

    pub fn command(&self, args: &[&str]) {
        let owned: Vec<CString> = args.iter().map(|a| cstr(a)).collect();
        let mut ptrs: Vec<*const std::ffi::c_char> = owned.iter().map(|c| c.as_ptr()).collect();
        ptrs.push(std::ptr::null());
        unsafe { mpv_command_async(self.mpv.0, 0, ptrs.as_mut_ptr()) };
    }

    pub fn set(&self, name: &str, value: &str) {
        unsafe { mpv_set_property_string(self.mpv.0, cstr(name).as_ptr(), cstr(value).as_ptr()) };
    }

    pub fn get(&self, name: &str) -> Option<String> { get(&self.mpv, name) }

    /// Whether the renderer is currently presenting to an HDR/EDR surface. Renderer-agnostic:
    /// the render thread publishes what its output target actually supports.
    pub fn output_hdr(&self) -> bool { self.output_hdr.load(Ordering::Relaxed) }
}

impl Drop for Player {
    fn drop(&mut self) {
        self.quit.store(true, Ordering::SeqCst);
        // The render context has to go before the client handle.
        {
            let (lock, cv) = &*self.wake_render;
            *lock.lock().unwrap() = true;
            cv.notify_all();
        }
        if let Some(t) = self.render.take() { let _ = t.join(); }
        unsafe { mpv_wakeup(self.mpv.0) };
        if let Some(t) = self.events.take() { let _ = t.join(); }
        unsafe { mpv_terminate_destroy(self.mpv.0) };
        self.surface.clear();
    }
}

fn get(mpv: &Handle, name: &str) -> Option<String> {
    let p = unsafe { mpv_get_property_string(mpv.0, cstr(name).as_ptr()) };
    if p.is_null() { return None; }
    let s = unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned();
    unsafe { mpv_free(p.cast()) };
    Some(s)
}

/// One `seekable-ranges` entry of mpv's `demuxer-cache-state`: a region of the demuxer cache that
/// can be read (and cached-seeking into) at once.
#[derive(Deserialize)]
struct SeekableRange {
    start: f64,
    end: f64,
}

#[derive(Deserialize)]
struct CacheState {
    #[serde(default, rename = "seekable-ranges")]
    ranges: Vec<SeekableRange>,
}

/// How many seconds the demuxer cache holds *contiguously* ahead of `time`: the end of the
/// seekable range the playhead is in, past `time`. mpv may keep several ranges after seeking
/// around, so the range is picked rather than taking the furthest buffered timestamp (which
/// would span the gaps between them).
fn buffered_ahead(mpv: &Handle, time: f64) -> f64 {
    let Some(state) = get(mpv, "demuxer-cache-state").and_then(|j| serde_json::from_str::<CacheState>(&j).ok()) else {
        return 0.0;
    };
    // The reader may start a hair after the resume point: a quarter second of slack counts as
    // "at the playhead", while a stale range behind it does not.
    let end = state.ranges.into_iter()
        .filter(|r| r.start <= time + 0.25 && r.end > time)
        .map(|r| r.end)
        .reduce(f64::max);
    end.map_or(0.0, |end| (end - time).max(0.0))
}

fn snapshot(mpv: &Handle) -> Snapshot {
    let num = |k: &str| get(mpv, k).and_then(|v| v.parse::<f64>().ok());
    let flag = |k: &str| get(mpv, k).is_some_and(|v| v == "yes");
    let time = num("time-pos").unwrap_or(0.0);
    Snapshot {
        time,
        duration: num("duration").unwrap_or(0.0),
        paused: flag("pause"),
        volume: num("volume").unwrap_or(100.0),
        muted: flag("mute"),
        speed: num("speed").unwrap_or(1.0),
        buffering: flag("paused-for-cache") || flag("seeking"),
        buffered: buffered_ahead(mpv, time),
        tracks: get(mpv, "track-list").and_then(|j| serde_json::from_str(&j).ok()).unwrap_or_default(),
        loaded: num("duration").is_some(),
        hdr: video_params_hdr(mpv),
    }
}

/// Whether mpv's decoded `video-params` describe an HDR source: PQ/HLG transfer, BT.2020
/// primaries, or HDR peak-luma metadata.
fn video_params_hdr(mpv: &Handle) -> bool {
    let Some(vp) = get(mpv, "video-params").and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok()) else {
        return false;
    };
    let gamma = vp["gamma"].as_str().unwrap_or("");
    let primaries = vp["primaries"].as_str().unwrap_or("");
    let peak = vp.get("max-cll").is_some_and(|v| !v.is_null() && v.as_str().is_none_or(|s| !s.is_empty()))
        || vp["max-luma"].as_f64().is_some_and(|v| v > 203.0)
        || vp["sig-peak"].as_f64().is_some_and(|v| v > 1.0);
    crate::player_state::source_hdr_label("", None, None, false, None, gamma, primaries, peak).0
}

fn event_thread(mpv: Arc<Handle>, quit: Arc<AtomicBool>, on_event: impl Fn(Event)) {
    let mut last_sent = std::time::Instant::now() - std::time::Duration::from_secs(1);
    let mut dirty = false;
    while !quit.load(Ordering::SeqCst) {
        let ev = unsafe { &*mpv_wait_event(mpv.0, 0.25) };
        match ev.event_id {
            MPV_EVENT_SHUTDOWN => break,
            MPV_EVENT_PROPERTY_CHANGE | MPV_EVENT_FILE_LOADED => dirty = true,
            MPV_EVENT_PLAYBACK_RESTART => { on_event(Event::Seeked(snapshot(&mpv))); dirty = false; last_sent = std::time::Instant::now(); }
            MPV_EVENT_END_FILE => {
                let end = unsafe { &*(ev.data as *const mpv_event_end_file) };
                let error = (end.reason == MPV_END_FILE_REASON_ERROR).then(|| error(end.error));
                on_event(Event::Ended { eof: end.reason == MPV_END_FILE_REASON_EOF, error });
            }
            _ => {}
        }
        // keep-open: the natural end parks paused on the last frame with eof-reached.
        if dirty && get(&mpv, "eof-reached").is_some_and(|v| v == "yes") {
            on_event(Event::Ended { eof: true, error: None });
            dirty = false;
            continue;
        }
        // time-pos changes every frame; the UI needs a few updates a second.
        if dirty && last_sent.elapsed().as_millis() >= 200 {
            on_event(Event::Changed(snapshot(&mpv)));
            dirty = false;
            last_sent = std::time::Instant::now();
        }
    }
}

// ── Rendering ────────────────────────────────────────────────────────────────────────

unsafe extern "C" fn get_proc_address(ctx: *mut c_void, name: *const std::ffi::c_char) -> *mut c_void {
    unsafe { dlsym(ctx, name) }
}

unsafe extern "C" fn on_update(ctx: *mut c_void) {
    let wake = unsafe { &*(ctx as *const (Mutex<bool>, Condvar)) };
    *wake.0.lock().unwrap() = true;
    wake.1.notify_one();
}

struct Target { tex: u32, fbo: u32 }

struct Pool { pool: CVPixelBufferPoolRef, w: i32, h: i32, targets: HashMap<u32, Target> }

impl Pool {
    unsafe fn new(w: i32, h: i32) -> Option<Pool> {
        unsafe {
            let num = |v: i32| CFNumberCreate(std::ptr::null(), kCFNumberSInt32Type, (&v as *const i32).cast());
            let empty = CFDictionaryCreate(std::ptr::null(), std::ptr::null(), std::ptr::null(), 0,
                &kCFTypeDictionaryKeyCallBacks as *const c_void, &kCFTypeDictionaryValueCallBacks as *const c_void);
            let keys = [kCVPixelBufferPixelFormatTypeKey, kCVPixelBufferWidthKey, kCVPixelBufferHeightKey,
                kCVPixelBufferIOSurfacePropertiesKey, kCVPixelBufferOpenGLCompatibilityKey, kCVPixelBufferMetalCompatibilityKey];
            let vals = [num(kCVPixelFormatType_32BGRA as i32), num(w), num(h), empty, kCFBooleanTrue, kCFBooleanTrue];
            let attrs = CFDictionaryCreate(std::ptr::null(), keys.as_ptr(), vals.as_ptr(), keys.len() as isize,
                &kCFTypeDictionaryKeyCallBacks as *const c_void, &kCFTypeDictionaryValueCallBacks as *const c_void);
            for v in &vals[..4] { CFRelease(*v); }
            let mut pool = std::ptr::null_mut();
            let rc = CVPixelBufferPoolCreate(std::ptr::null(), std::ptr::null(), attrs, &mut pool);
            CFRelease(attrs);
            (rc == 0 && !pool.is_null()).then(|| Pool { pool, w, h, targets: HashMap::new() })
        }
    }

    unsafe fn drop_gl(&mut self) {
        for t in self.targets.values() {
            unsafe { glDeleteFramebuffers(1, &t.fbo); glDeleteTextures(1, &t.tex); }
        }
        self.targets.clear();
        unsafe { CVPixelBufferPoolRelease(self.pool) };
    }
}

fn render_thread(
    mpv: Arc<Handle>,
    quit: Arc<AtomicBool>,
    wake: Arc<(Mutex<bool>, Condvar)>,
    surface: NativeSurface,
    output_hdr: Arc<AtomicBool>,
    ready: std::sync::mpsc::Sender<Result<(), String>>,
) {
    // Today's IOSurface pool is 8-bit SDR, so mpv tone-maps HDR sources into it. When the HDR
    // output path switches the pool to a 16-bit float PQ/HLG EDR surface, publish `true` here
    // (and turn off hdr-tone-mapping) so the playback info overlay reports the real output.
    output_hdr.store(false, Ordering::Relaxed);
    unsafe {
        let attrs = [kCGLPFAOpenGLProfile, kCGLOGLPVersion_3_2_Core, kCGLPFAAccelerated, kCGLPFAAllowOfflineRenderers, 0];
        let (mut pix, mut n, mut cgl) = (std::ptr::null_mut(), 0, std::ptr::null_mut());
        if CGLChoosePixelFormat(attrs.as_ptr(), &mut pix, &mut n) != 0 || pix.is_null()
            || CGLCreateContext(pix, std::ptr::null_mut(), &mut cgl) != 0 {
            let _ = ready.send(Err("No OpenGL context for video.".into()));
            return;
        }
        CGLDestroyPixelFormat(pix);
        CGLSetCurrentContext(cgl);
        let gl = dlopen(c"/System/Library/Frameworks/OpenGL.framework/OpenGL".as_ptr(), RTLD_LAZY);

        let mut init = mpv_opengl_init_params { get_proc_address, get_proc_address_ctx: gl };
        let api = c"opengl";
        let mut advanced: i32 = 1;
        let mut params = [
            mpv_render_param { type_: MPV_RENDER_PARAM_API_TYPE, data: api.as_ptr() as *mut c_void },
            mpv_render_param { type_: MPV_RENDER_PARAM_OPENGL_INIT_PARAMS, data: (&mut init as *mut _ as *mut c_void) },
            mpv_render_param { type_: MPV_RENDER_PARAM_ADVANCED_CONTROL, data: (&mut advanced as *mut i32).cast() },
            mpv_render_param { type_: MPV_RENDER_PARAM_INVALID, data: std::ptr::null_mut() },
        ];
        let mut rctx = std::ptr::null_mut();
        let rc = mpv_render_context_create(&mut rctx, mpv.0, params.as_mut_ptr());
        if rc < 0 {
            let _ = ready.send(Err(format!("mpv render: {}", error(rc))));
            CGLSetCurrentContext(std::ptr::null_mut());
            CGLDestroyContext(cgl);
            return;
        }
        mpv_render_context_set_update_callback(rctx, Some(on_update), Arc::as_ptr(&wake) as *mut c_void);
        let _ = ready.send(Ok(()));

        let mut pool: Option<Pool> = None;
        let mut frame_id: u64 = 0;
        loop {
            {
                let (lock, cv) = &*wake;
                let mut flag = lock.lock().unwrap();
                while !*flag && !quit.load(Ordering::SeqCst) {
                    flag = cv.wait_timeout(flag, std::time::Duration::from_millis(250)).unwrap().0;
                }
                *flag = false;
            }
            if quit.load(Ordering::SeqCst) { break; }
            if mpv_render_context_update(rctx) & MPV_RENDER_UPDATE_FRAME == 0 { continue; }

            // Render at the video's display size, capped at 4K width.
            let dim = |k: &str| get(&mpv, k).and_then(|v| v.parse::<i32>().ok()).unwrap_or(0);
            let (mut w, mut h) = (dim("dwidth"), dim("dheight"));
            if w <= 0 || h <= 0 {
                // No video yet (or audio only).
                continue;
            }
            if w > 3840 { h = h * 3840 / w; w = 3840; }
            w &= !1;
            h &= !1;
            if pool.as_ref().is_none_or(|p| p.w != w || p.h != h) {
                if let Some(mut p) = pool.take() { p.drop_gl(); }
                pool = Pool::new(w, h);
            }
            let Some(p) = pool.as_mut() else { continue };
            let mut pb = std::ptr::null_mut();
            if CVPixelBufferPoolCreatePixelBuffer(std::ptr::null(), p.pool, &mut pb) != 0 || pb.is_null() { continue; }
            let ios = CVPixelBufferGetIOSurface(pb);
            let id = IOSurfaceGetID(ios);
            if p.targets.len() > 8 && !p.targets.contains_key(&id) {
                for t in p.targets.values() { glDeleteFramebuffers(1, &t.fbo); glDeleteTextures(1, &t.tex); }
                p.targets.clear();
            }
            let target = p.targets.entry(id).or_insert_with(|| {
                let (mut tex, mut fbo) = (0, 0);
                glGenTextures(1, &mut tex);
                glBindTexture(GL_TEXTURE_RECTANGLE, tex);
                CGLTexImageIOSurface2D(cgl, GL_TEXTURE_RECTANGLE, GL_RGBA8, w, h, GL_BGRA, GL_UNSIGNED_INT_8_8_8_8_REV, ios, 0);
                glBindTexture(GL_TEXTURE_RECTANGLE, 0);
                glGenFramebuffers(1, &mut fbo);
                glBindFramebuffer(GL_FRAMEBUFFER, fbo);
                glFramebufferTexture2D(GL_FRAMEBUFFER, GL_COLOR_ATTACHMENT0, GL_TEXTURE_RECTANGLE, tex, 0);
                glBindFramebuffer(GL_FRAMEBUFFER, 0);
                Target { tex, fbo }
            });
            let mut fbo = mpv_opengl_fbo { fbo: target.fbo as i32, w, h, internal_format: GL_RGBA8 as i32 };
            // Drawing into an FBO, mpv's rows already land top-down as Rune reads the IOSurface.
            let mut flip: i32 = 0;
            let mut rp = [
                mpv_render_param { type_: MPV_RENDER_PARAM_OPENGL_FBO, data: (&mut fbo as *mut _ as *mut c_void) },
                mpv_render_param { type_: MPV_RENDER_PARAM_FLIP_Y, data: (&mut flip as *mut i32).cast() },
                mpv_render_param { type_: MPV_RENDER_PARAM_INVALID, data: std::ptr::null_mut() },
            ];
            mpv_render_context_render(rctx, rp.as_mut_ptr());
            // Rune reads the surface without a fence, so the writes must be done first.
            glFinish();
            frame_id += 1;
            if let Ok(buf) = rune::native_surface::macos::PixelBuffer::from_raw(pb) {
                let _ = surface.push(buf, frame_id);
            }
            CVPixelBufferRelease(pb);
            mpv_render_context_report_swap(rctx);
        }

        if let Some(mut p) = pool.take() { p.drop_gl(); }
        mpv_render_context_free(rctx);
        CGLSetCurrentContext(std::ptr::null_mut());
        CGLDestroyContext(cgl);
    }
}
