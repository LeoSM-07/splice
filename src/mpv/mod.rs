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
use rune::native_surface::{ColorGamut, ColorInfo, Matrix, Transfer};
use serde::Deserialize;
use std::collections::HashMap;
use std::ffi::{CStr, CString, c_void};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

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
    /// Published by the render thread: whether frames are currently presented to a true
    /// HDR/EDR target (16-bit float PQ/BT.2020) rather than the 8-bit SDR surface.
    output_hdr: Arc<AtomicBool>,
    /// Set when a paused/steady surface should be re-rendered into a fresh frame (Picture in Picture).
    redraw: Arc<AtomicBool>,
    /// Serializes seeks and recreates the decoder (and its VideoToolbox session) before each one;
    /// see `seek`.
    seek_state: Arc<Mutex<SeekState>>,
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

// The window's display EDR headroom, kept fresh by the UI thread from Rune's `EdrHeadroom`
// (view reads and `App::on_edr_headroom`), and sampled by the mpv render thread per frame.
// `1.0f32` is `0x3f80_0000`.
static DISPLAY_EDR_CURRENT: AtomicU32 = AtomicU32::new(0x3f80_0000);
static DISPLAY_EDR_POTENTIAL: AtomicU32 = AtomicU32::new(0x3f80_0000);

/// Records the hosting display's EDR headroom for the video renderer: `current` drives Rune's
/// SurfaceRenderer tone mapping (in the Rune patch) and `potential` decides whether this display
/// is HDR-capable enough to hand real PQ/BT.2020 frames to it (SDR-only displays stay on the
/// tone-mapped 8-bit path).
pub fn set_display_headroom(headroom: rune::EdrHeadroom) {
    let h = headroom.sanitized();
    DISPLAY_EDR_CURRENT.store(h.current.to_bits(), Ordering::Relaxed);
    DISPLAY_EDR_POTENTIAL.store(h.potential.to_bits(), Ordering::Relaxed);
}

fn display_hdr_capable() -> bool {
    let current = f32::from_bits(DISPLAY_EDR_CURRENT.load(Ordering::Relaxed));
    let potential = f32::from_bits(DISPLAY_EDR_POTENTIAL.load(Ordering::Relaxed));
    current > 1.01 || potential > 1.01
}

struct SeekState {
    /// Next fallback threshold to set; starts at 2 because mpv's default is 3.
    toggle: bool,
    in_flight: bool,
    pending: Option<Vec<String>>,
    /// When to send a queued seek after the previous one finished (lets the decoder settle).
    send_at: Option<Instant>,
}

impl SeekState {
    fn new() -> SeekState {
        SeekState { toggle: false, in_flight: false, pending: None, send_at: None }
    }
}

fn send_async(mpv: &Handle, args: &[&str]) {
    let owned: Vec<CString> = args.iter().map(|a| cstr(a)).collect();
    let mut ptrs: Vec<*const std::ffi::c_char> = owned.iter().map(|c| c.as_ptr()).collect();
    ptrs.push(std::ptr::null());
    unsafe { mpv_command_async(mpv.0, 0, ptrs.as_mut_ptr()) };
}

fn send_seek(mpv: &Handle, st: &mut SeekState, args: &[String]) {
    let value = if st.toggle { "3" } else { "2" };
    st.toggle = !st.toggle;
    send_async(mpv, &["set", "hwdec-software-fallback", value]);
    let refs: Vec<&str> = args.iter().map(String::as_str).collect();
    send_async(mpv, &refs);
}

fn note_seek_end(seek_state: &Mutex<SeekState>) {
    let mut st = seek_state.lock().unwrap();
    if !st.in_flight || st.send_at.is_some() { return; }
    if st.pending.is_some() {
        // Give the previous seek's decoder work time to finish before reinitializing it.
        st.send_at = Some(Instant::now() + Duration::from_millis(50));
    } else {
        st.in_flight = false;
    }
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
        // Use libavformat's demuxers instead of mpv's native Matroska one. mpv's native
        // demuxer hands every H.264 track's first packet to `vd_lavc` at decoder init to probe
        // the x264 build; with VideoToolbox that decodes frame 0 into a session that
        // `avcodec_flush_buffers` never flushes (the hwaccel has no `.flush` callback), so a
        // later seek to an open-GOP recovery-point keyframe can reuse stale references and
        // corrupt frames until the next keyframe. libavformat doesn't set `first_packet`, so
        // the probe is skipped.
        set("demuxer", "lavf");
        set("sub-auto", "no");
        set("audio-display", "no");
        set("force-media-title", &opts.title);
        set("user-agent", "Splice");
        // Default (SDR target / SDR display) path: mpv tone-maps HDR sources into the 8-bit
        // sRGB IOSurface with Mobius. When an HDR source on an EDR-capable display renders into
        // the 16-bit float PQ/BT.2020 surface, render_thread switches these options to a
        // passthrough PQ target (target-trc=pq, target-prim=bt.2020).
        set("tone-mapping", "mobius");
        set("tone-mapping-param", "0.4");
        set("hdr-compute-peak", "yes");
        set("target-colorspace-hint", "no");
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

        for name in ["time-pos", "duration", "pause", "volume", "mute", "speed", "track-list", "paused-for-cache", "demuxer-cache-state", "video-params", "video-out-params"] {
            unsafe { mpv_observe_property(raw, 0, cstr(name).as_ptr(), MPV_FORMAT_NONE) };
        }
        unsafe { mpv_observe_property(raw, 0, cstr("seeking").as_ptr(), MPV_FORMAT_FLAG) };

        let quit = Arc::new(AtomicBool::new(false));
        let wake_render = Arc::new((Mutex::new(false), Condvar::new()));
        let output_hdr = Arc::new(AtomicBool::new(false));
        let redraw = Arc::new(AtomicBool::new(false));
        let (ready_tx, ready_rx) = std::sync::mpsc::channel::<Result<(), String>>();
        let render = {
            let (mpv, quit, wake, surface, output_hdr, redraw) =
                (mpv.clone(), quit.clone(), wake_render.clone(), surface.clone(), output_hdr.clone(), redraw.clone());
            std::thread::Builder::new().name("mpv-render".into())
                .spawn(move || render_thread(mpv, quit, wake, surface, output_hdr, redraw, ready_tx)).map_err(|e| e.to_string())?
        };
        if let Err(e) = ready_rx.recv().unwrap_or_else(|_| Err("mpv render thread exited".into())) {
            quit.store(true, Ordering::SeqCst);
            let _ = render.join();
            unsafe { mpv_terminate_destroy(raw) };
            return Err(e);
        }
        let seek_state = Arc::new(Mutex::new(SeekState::new()));
        let events = {
            let (mpv, quit, seeks) = (mpv.clone(), quit.clone(), seek_state.clone());
            std::thread::Builder::new().name("mpv-events".into())
                .spawn(move || event_thread(mpv, quit, seeks, on_event)).map_err(|e| e.to_string())?
        };
        let player = Player { mpv, quit, render: Some(render), events: Some(events), wake_render, output_hdr, redraw, seek_state, surface };
        player.command(&["loadfile", &opts.url, "replace"]);
        Ok(player)
    }

    pub fn command(&self, args: &[&str]) {
        send_async(&self.mpv, args);
    }

    /// Seeks, recreating the video decoder (and its VideoToolbox session) immediately before
    /// the seek. FFmpeg's VideoToolbox hwaccel has no `flush` callback, so
    /// `avcodec_flush_buffers` (and mpv's seek/decoder reset) only clears libavcodec's
    /// software DPB. On open-GOP streams whose keyframes are non-IDR recovery points, the new
    /// GOP can then collide with stale references in the hardware session and show corrupted
    /// blocks until the next keyframe. Changing an option with mpv's UPDATE_HWDEC flag makes
    /// mpv run `reinit` on the decoder; the two values are equivalent fallback thresholds,
    /// alternated so mpv always sees a change. Seeks that arrive while one is still running are
    /// queued and sent after it finishes (and settles), because reinitializing the decoder
    /// mid-seek makes VideoToolbox fail and fall back to software.
    pub fn seek(&self, args: &[&str]) {
        let mut st = self.seek_state.lock().unwrap();
        let owned: Vec<String> = args.iter().map(|a| (*a).to_string()).collect();
        if st.in_flight {
            st.pending = Some(owned);
            return;
        }
        st.in_flight = true;
        st.send_at = None;
        send_seek(&self.mpv, &mut st, &owned);
    }

    pub fn set(&self, name: &str, value: &str) {
        unsafe { mpv_set_property_string(self.mpv.0, cstr(name).as_ptr(), cstr(value).as_ptr()) };
    }

    pub fn get(&self, name: &str) -> Option<String> { get(&self.mpv, name) }

    /// Whether the renderer is currently presenting to a true HDR/EDR target (16-bit float
    /// PQ/BT.2020 surface) rather than the 8-bit SDR surface mpv tone-maps into.
    pub fn output_hdr(&self) -> bool { self.output_hdr.load(Ordering::Relaxed) }

    /// Asks the render thread to render the current frame again even when mpv has no new
    /// frame to present, so PiP gets an image immediately (even while paused).
    pub fn request_redraw(&self) {
        self.redraw.store(true, Ordering::SeqCst);
        let (lock, cv) = &*self.wake_render;
        *lock.lock().unwrap() = true;
        cv.notify_all();
    }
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

/// What mpv's decoded `video-params` say about the source's dynamic range.
#[derive(Clone, Copy, Debug, Default)]
struct SourceHdr {
    hdr: bool,
    hlg: bool,
    peak_nits: Option<f32>,
}

fn source_hdr(mpv: &Handle) -> SourceHdr {
    let Some(vp) = get(mpv, "video-params").and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok()) else {
        return SourceHdr::default();
    };
    let gamma = vp["gamma"].as_str().unwrap_or("").to_ascii_lowercase();
    let primaries = vp["primaries"].as_str().unwrap_or("").to_ascii_lowercase();
    let hlg = matches!(gamma.as_str(), "hlg" | "arib-std-b67" | "bt.2100-hlg");
    let pq = matches!(gamma.as_str(), "pq" | "smpte2084" | "bt.2100-pq");
    let num = |key: &str| {
        let v = &vp[key];
        v.as_f64().or_else(|| v.as_str().and_then(|s| s.trim().parse::<f64>().ok())).filter(|n| n.is_finite())
    };
    let peak_nits = num("max-cll").filter(|v| *v > 0.0)
        .or_else(|| num("max-luma").filter(|v| *v > 0.0))
        .or_else(|| num("sig-peak").filter(|v| *v > 1.0).map(|v| v * 203.0))
        .map(|v| v as f32);
    let hdr = pq || hlg || primaries.starts_with("bt.2020") || peak_nits.is_some_and(|v| v > 203.0);
    SourceHdr { hdr, hlg, peak_nits }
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
        hdr: source_hdr(mpv).hdr,
    }
}

fn event_thread(mpv: Arc<Handle>, quit: Arc<AtomicBool>, seek_state: Arc<Mutex<SeekState>>, on_event: impl Fn(Event)) {
    let mut last_sent = Instant::now() - Duration::from_secs(1);
    let mut dirty = false;
    while !quit.load(Ordering::SeqCst) {
        let timeout = {
            let st = seek_state.lock().unwrap();
            match st.send_at {
                Some(at) => at.saturating_duration_since(Instant::now()).min(Duration::from_millis(250)),
                None => Duration::from_millis(250),
            }
        };
        let ev = unsafe { &*mpv_wait_event(mpv.0, timeout.as_secs_f64()) };
        match ev.event_id {
            MPV_EVENT_SHUTDOWN => break,
            MPV_EVENT_PROPERTY_CHANGE => {
                dirty = true;
                let p = unsafe { &*(ev.data as *const mpv_event_property) };
                if !p.name.is_null()
                    && unsafe { CStr::from_ptr(p.name) }.to_bytes() == b"seeking"
                    && p.format == MPV_FORMAT_FLAG
                    && !p.data.is_null()
                    && unsafe { *(p.data as *const std::ffi::c_int) } == 0
                {
                    note_seek_end(&seek_state);
                }
            }
            MPV_EVENT_FILE_LOADED => dirty = true,
            MPV_EVENT_PLAYBACK_RESTART => {
                if get(&mpv, "seeking").is_some_and(|v| v == "no") {
                    note_seek_end(&seek_state);
                }
                on_event(Event::Seeked(snapshot(&mpv)));
                dirty = false;
                last_sent = Instant::now();
            }
            MPV_EVENT_END_FILE => {
                let end = unsafe { &*(ev.data as *const mpv_event_end_file) };
                let error = (end.reason == MPV_END_FILE_REASON_ERROR).then(|| error(end.error));
                on_event(Event::Ended { eof: end.reason == MPV_END_FILE_REASON_EOF, error });
            }
            _ => {}
        }
        {
            let mut st = seek_state.lock().unwrap();
            if let Some(at) = st.send_at {
                if Instant::now() >= at {
                    st.send_at = None;
                    if let Some(args) = st.pending.take() {
                        send_seek(&mpv, &mut st, &args);
                    } else {
                        st.in_flight = false;
                    }
                }
            }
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

struct Pool { pool: CVPixelBufferPoolRef, w: i32, h: i32, hdr: bool, targets: HashMap<u32, Target> }

impl Pool {
    unsafe fn new(w: i32, h: i32, hdr: bool) -> Option<Pool> {
        unsafe {
            let num = |v: i32| CFNumberCreate(std::ptr::null(), kCFNumberSInt32Type, (&v as *const i32).cast());
            let empty = CFDictionaryCreate(std::ptr::null(), std::ptr::null(), std::ptr::null(), 0,
                &kCFTypeDictionaryKeyCallBacks as *const c_void, &kCFTypeDictionaryValueCallBacks as *const c_void);
            let keys = [kCVPixelBufferPixelFormatTypeKey, kCVPixelBufferWidthKey, kCVPixelBufferHeightKey,
                kCVPixelBufferIOSurfacePropertiesKey, kCVPixelBufferOpenGLCompatibilityKey, kCVPixelBufferMetalCompatibilityKey];
            let pixel_format = if hdr { kCVPixelFormatType_64RGBAHalf } else { kCVPixelFormatType_32BGRA };
            let vals = [num(pixel_format as i32), num(w), num(h), empty, kCFBooleanTrue, kCFBooleanTrue];
            let attrs = CFDictionaryCreate(std::ptr::null(), keys.as_ptr(), vals.as_ptr(), keys.len() as isize,
                &kCFTypeDictionaryKeyCallBacks as *const c_void, &kCFTypeDictionaryValueCallBacks as *const c_void);
            for v in &vals[..4] { CFRelease(*v); }
            let mut pool = std::ptr::null_mut();
            let rc = CVPixelBufferPoolCreate(std::ptr::null(), std::ptr::null(), attrs, &mut pool);
            CFRelease(attrs);
            (rc == 0 && !pool.is_null()).then(|| Pool { pool, w, h, hdr, targets: HashMap::new() })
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

/// Output target currently configured on mpv: SDR tone-mapped into 8-bit, or HDR passthrough PQ
/// BT.2020 into 16-bit float. Changing it updates mpv's target options and the IOSurface pool.
#[derive(Clone, Copy, PartialEq, Eq)]
enum OutputTarget { Sdr, HdrPq, HdrHlg }

fn apply_output_target(mpv: &Handle, target: OutputTarget) {
    let set = |k: &str, v: &str| unsafe {
        mpv_set_property_string(mpv.0, cstr(k).as_ptr(), cstr(v).as_ptr());
    };
    match target {
        OutputTarget::Sdr => {
            // SDR surface or SDR-only display: tone-map HDR sources into 8-bit sRGB.
            set("target-trc", "auto");
            set("target-prim", "auto");
            set("target-peak", "auto");
            set("target-colorspace-hint", "no");
            set("tone-mapping", "mobius");
            set("tone-mapping-param", "0.4");
            set("hdr-compute-peak", "yes");
        }
        OutputTarget::HdrPq | OutputTarget::HdrHlg => {
            // EDR output: emit PQ BT.2020 RGB untouched by mpv (target peak above any source
            // peak) and let Rune's SurfaceRenderer decode PQ, apply BT.2020 -> extended linear
            // sRGB, and BT.2390 tone-map to the display's current EDR headroom.
            set("target-trc", "pq");
            set("target-prim", "bt.2020");
            set("target-peak", if target == OutputTarget::HdrHlg { "1000" } else { "10000" });
            set("target-colorspace-hint", "no");
            set("tone-mapping", "clip");
            set("hdr-compute-peak", "no");
        }
    }
}

fn render_thread(
    mpv: Arc<Handle>,
    quit: Arc<AtomicBool>,
    wake: Arc<(Mutex<bool>, Condvar)>,
    surface: NativeSurface,
    output_hdr: Arc<AtomicBool>,
    redraw: Arc<AtomicBool>,
    ready: std::sync::mpsc::Sender<Result<(), String>>,
) {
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
        let mut target_mode: Option<OutputTarget> = None;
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
            let forced = redraw.swap(false, Ordering::SeqCst);
            let updated = mpv_render_context_update(rctx) & MPV_RENDER_UPDATE_FRAME != 0;
            if !updated && !forced { continue; }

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
            // HDR sources on an EDR-capable display render into a 16-bit float PQ/BT.2020
            // surface; SDR sources (and SDR-only displays) keep the original 8-bit path.
            let src = source_hdr(&mpv);
            // Picture in Picture: AVSampleBufferDisplayLayer takes the 8-bit BGRA SDR path; while PiP is
            // active mpv tone-maps HDR sources to SDR, and normal HDR returns when it ends.
            #[cfg(target_os = "macos")]
            let pip_on = crate::pip_macos::active();
            #[cfg(not(target_os = "macos"))]
            let pip_on = false;
            let hdr_out = src.hdr && display_hdr_capable() && !pip_on;
            let mode = if hdr_out {
                if src.hlg { OutputTarget::HdrHlg } else { OutputTarget::HdrPq }
            } else {
                OutputTarget::Sdr
            };
            if target_mode != Some(mode) {
                apply_output_target(&mpv, mode);
                target_mode = Some(mode);
            }
            if pool.as_ref().is_none_or(|p| p.w != w || p.h != h || p.hdr != hdr_out) {
                if let Some(mut p) = pool.take() { p.drop_gl(); }
                pool = Pool::new(w, h, hdr_out);
            }
            let Some(p) = pool.as_mut() else {
                output_hdr.store(false, Ordering::Relaxed);
                continue;
            };
            let hdr_mode = p.hdr;
            output_hdr.store(hdr_out && hdr_mode, Ordering::Relaxed);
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
                if hdr_mode {
                    let err = CGLTexImageIOSurface2D(cgl, GL_TEXTURE_RECTANGLE, GL_RGBA16F, w, h, GL_RGBA, GL_HALF_FLOAT, ios, 0);
                    if err != 0 { eprintln!("splice: HDR IOSurface texture upload failed: {err}"); }
                } else {
                    CGLTexImageIOSurface2D(cgl, GL_TEXTURE_RECTANGLE, GL_RGBA8, w, h, GL_BGRA, GL_UNSIGNED_INT_8_8_8_8_REV, ios, 0);
                }
                glBindTexture(GL_TEXTURE_RECTANGLE, 0);
                glGenFramebuffers(1, &mut fbo);
                glBindFramebuffer(GL_FRAMEBUFFER, fbo);
                glFramebufferTexture2D(GL_FRAMEBUFFER, GL_COLOR_ATTACHMENT0, GL_TEXTURE_RECTANGLE, tex, 0);
                glBindFramebuffer(GL_FRAMEBUFFER, 0);
                Target { tex, fbo }
            });
            let internal_format = if hdr_mode { GL_RGBA16F } else { GL_RGBA8 };
            let mut fbo = mpv_opengl_fbo { fbo: target.fbo as i32, w, h, internal_format: internal_format as i32 };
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
            if let Ok(mut buf) = rune::native_surface::macos::PixelBuffer::from_raw(pb) {
                if hdr_mode {
                    // mpv rendered PQ-encoded BT.2020 RGB (target-trc=pq, target-prim=bt.2020):
                    // tag it so Rune's video shader decodes PQ and converts BT.2020 -> linear
                    // extended sRGB in its Rgba16Float EDR target.
                    buf = buf.with_color(ColorInfo {
                        matrix: Matrix::Bt2020,
                        transfer: Transfer::Pq,
                        gamut: ColorGamut::Bt2020,
                    });
                    if let Some(nits) = src.peak_nits {
                        buf = buf.with_hdr_peak_nits(nits);
                    }
                }
                let _ = surface.push(buf, frame_id);
            }
            #[cfg(target_os = "macos")]
            if pip_on && !hdr_mode {
                let time = if crate::pip_macos::active() {
                    get(&mpv, "time-pos").and_then(|v| v.parse::<f64>().ok()).filter(|v| v.is_finite())
                } else {
                    None
                };
                crate::pip_macos::submit(pb, time);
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
