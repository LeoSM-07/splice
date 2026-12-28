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
use std::io::{Read, Seek};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// Whether playback is advancing and at what speed, kept by the event thread as mpv reports it.
struct Transport { running: AtomicBool, speed: AtomicU64 }

impl Transport {
    fn new() -> Transport { Transport { running: AtomicBool::new(false), speed: AtomicU64::new(1f64.to_bits()) } }
    fn running(&self) -> bool { self.running.load(Ordering::SeqCst) }
    fn speed(&self) -> f64 { f64::from_bits(self.speed.load(Ordering::SeqCst)) }
}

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
    /// A tagged asynchronous command finished, with a fresh snapshot.
    CommandReply { id: u64, error: Option<String>, snapshot: Snapshot },
    /// The file ended: `true` at its natural end, `false` on an error.
    Ended { eof: bool, error: Option<String> },
}

const TRACKED_COMMAND: u64 = 1 << 63;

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
    /// Next reply_userdata for commands that report back through Event::CommandReply.
    next_command: AtomicU64,
    pub surface: NativeSurface,
}

pub struct Options {
    pub url: String,
    pub start: f64,
    /// Use libavformat's demuxer instead of mpv's native one. Required for H.264 Matroska:
    /// the native demuxer supplies first_packet and vd_lavc probes it into a VideoToolbox
    /// session that avcodec_flush_buffers cannot flush, including on every decoder reinit.
    pub lavf: bool,
    /// Select this subtitle track (mpv subtitle track id) before the file opens; None selects
    /// none. Preselecting at open avoids a refresh seek later when subtitles are first shown.
    pub sub_sid: Option<i64>,
    /// Whether subtitles are visible from the start.
    pub sub_visible: bool,
    /// Let mpv choose the initial subtitle track (for local downloads with sidecar subtitle files).
    pub sub_auto: bool,
    /// A second preloaded subtitle track (mpv subtitle track id) kept selected hidden for a
    /// fast menu switch between the two most likely tracks.
    pub secondary_sid: Option<i64>,
    pub title: String,
    /// Tests: no audio device at all.
    pub silent: bool,
    /// External subtitle files to load beside the video (saved with a download).
    pub sub_files: Vec<String>,
    /// Initial volume (0–100), set before mpv starts audio.
    pub volume: f64,
    /// Initial muted state, set before mpv starts audio.
    pub muted: bool,
    /// Initial playback speed, set before the file opens so the first frame and audio are
    /// already at the remembered rate.
    pub speed: f64,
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

const SEEK_SETTLE: Duration = Duration::from_millis(50);
const SEEK_TIMEOUT: Duration = Duration::from_secs(8);

#[derive(Clone)]
struct SeekRequest {
    target: f64,
    /// Seek flags with the mode normalized to absolute (e.g. "absolute+exact").
    flags: String,
}

#[derive(Clone, Copy)]
enum SeekPhase {
    Idle,
    Seeking { id: u64, deadline: Instant, seen_seeking: bool, accepted: bool },
}

struct SeekState {
    /// Next fallback threshold to set; starts at 2 because mpv's default is 3.
    toggle: bool,
    /// Start position from the playback options, used for relative seeks before load.
    start: f64,
    loaded: bool,
    /// Playback started once; seeks before this are queued instead of rejected by mpv.
    ready: bool,
    phase: SeekPhase,
    /// Effective target of the seek currently sent to mpv (seconds).
    active_target: Option<f64>,
    /// Latest queued request, already merged with any earlier queued request.
    pending: Option<SeekRequest>,
    next_id: u64,
    /// A failed seek needs a UI reset (emitted as a completed-seek snapshot).
    report: bool,
    /// Do not recreate the decoder again until this settle time after a seek ends.
    cooldown: Option<Instant>,
    /// A final seek completion was already reported, so ignore the restart right after it.
    quiet_restart_until: Option<Instant>,
    /// Last observed decoder is software (no VideoToolbox session to rebuild on seeks).
    software_decoding: bool,
}

impl SeekState {
    fn new(start: f64) -> SeekState {
        SeekState {
            toggle: false, start, loaded: false, ready: false, phase: SeekPhase::Idle,
            active_target: None, pending: None, next_id: 1, report: false,
            cooldown: None, quiet_restart_until: None, software_decoding: false,
        }
    }
}

fn send_async(mpv: &Handle, userdata: u64, args: &[&str]) -> i32 {
    let owned: Vec<CString> = args.iter().map(|a| cstr(a)).collect();
    let mut ptrs: Vec<*const std::ffi::c_char> = owned.iter().map(|c| c.as_ptr()).collect();
    ptrs.push(std::ptr::null());
    unsafe { mpv_command_async(mpv.0, userdata, ptrs.as_mut_ptr()) }
}

fn finish_seek(st: &mut SeekState) {
    st.active_target = None;
    st.phase = SeekPhase::Idle;
    st.cooldown = Some(Instant::now() + SEEK_SETTLE);
}

fn send_request(mpv: &Handle, st: &mut SeekState, req: SeekRequest) -> bool {
    // Only a hardware decoder has a VideoToolbox session to recreate; with software decoding
    // there is no stale hardware DPB, and toggling the fallback option would just make mpv
    // retry an unavailable hardware decoder on every seek.
    if !st.software_decoding {
        let value = if st.toggle { "3" } else { "2" };
        st.toggle = !st.toggle;
        let _ = send_async(mpv, 0, &["set", "hwdec-software-fallback", value]);
    }
    let id = st.next_id;
    st.next_id = st.next_id.wrapping_add(1);
    let target = format!("{:.3}", req.target);
    let rc = send_async(mpv, id, &["seek", target.as_str(), req.flags.as_str()]);
    if rc < 0 {
        st.active_target = None;
        st.phase = SeekPhase::Idle;
        st.cooldown = Some(Instant::now() + SEEK_SETTLE);
        if st.pending.is_none() { st.report = true; }
        return false;
    }
    st.active_target = Some(req.target);
    st.phase = SeekPhase::Seeking { id, deadline: Instant::now() + SEEK_TIMEOUT, seen_seeking: false, accepted: false };
    st.quiet_restart_until = None;
    true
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
        if opts.lavf { set("demuxer", "lavf"); }
        set("sub-auto", "no");
        set("sub-visibility", if opts.sub_visible { "yes" } else { "no" });
        match opts.sub_sid {
            Some(id) => { set("sid", &id.to_string()); }
            None if opts.sub_auto => { set("sid", "auto"); }
            None => { set("sid", "no"); }
        }
        match opts.secondary_sid {
            Some(id) => { set("secondary-sid", &id.to_string()); }
            None => { set("secondary-sid", "no"); }
        }
        set("secondary-sub-visibility", "no");
        set("secondary-sub-ass-override", "scale");
        set("secondary-sub-pos", "100");
        set("secondary-sub-scale", "1");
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
        if opts.speed > 0.0 && (opts.speed - 1.0).abs() > 0.001 {
            set("speed", &format!("{:.4}", opts.speed));
        }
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
        unsafe { mpv_observe_property(raw, 0, cstr("core-idle").as_ptr(), MPV_FORMAT_FLAG) };

        let quit = Arc::new(AtomicBool::new(false));
        let wake_render = Arc::new((Mutex::new(false), Condvar::new()));
        let output_hdr = Arc::new(AtomicBool::new(false));
        let redraw = Arc::new(AtomicBool::new(false));
        let transport = Arc::new(Transport::new());
        let (ready_tx, ready_rx) = std::sync::mpsc::channel::<Result<(), String>>();
        let render = {
            let (mpv, quit, wake, surface, output_hdr, redraw, transport) =
                (mpv.clone(), quit.clone(), wake_render.clone(), surface.clone(), output_hdr.clone(), redraw.clone(), transport.clone());
            std::thread::Builder::new().name("mpv-render".into())
                .spawn(move || render_thread(mpv, quit, wake, surface, output_hdr, redraw, transport, ready_tx)).map_err(|e| e.to_string())?
        };
        if let Err(e) = ready_rx.recv().unwrap_or_else(|_| Err("mpv render thread exited".into())) {
            quit.store(true, Ordering::SeqCst);
            let _ = render.join();
            unsafe { mpv_terminate_destroy(raw) };
            return Err(e);
        }
        let seek_state = Arc::new(Mutex::new(SeekState::new(opts.start)));
        let events = {
            let (mpv, quit, seeks) = (mpv.clone(), quit.clone(), seek_state.clone());
            std::thread::Builder::new().name("mpv-events".into())
                .spawn(move || event_thread(mpv, quit, seeks, transport, on_event)).map_err(|e| e.to_string())?
        };
        let player = Player { mpv, quit, render: Some(render), events: Some(events), wake_render, output_hdr, redraw, seek_state,
            next_command: AtomicU64::new(0), surface };
        player.command(&["loadfile", &opts.url, "replace"]);
        Ok(player)
    }

    pub fn command(&self, args: &[&str]) {
        let _ = send_async(&self.mpv, 0, args);
    }

    /// Runs a command asynchronously and reports its completion through Event::CommandReply.
    pub fn command_tracked(&self, args: &[&str]) -> u64 {
        let id = TRACKED_COMMAND | self.next_command.fetch_add(1, Ordering::Relaxed);
        let _ = send_async(&self.mpv, id, args);
        id
    }

    /// Seeks, recreating the video decoder (and its VideoToolbox session) immediately before
    /// the seek. FFmpeg's VideoToolbox hwaccel has no `flush` callback, so
    /// `avcodec_flush_buffers` (and mpv's seek/decoder reset) only clears libavcodec's
    /// software DPB. On open-GOP streams whose keyframes are non-IDR recovery points, the new
    /// GOP can then collide with stale references in the hardware session and show corrupted
    /// blocks until the next keyframe. Changing an option with mpv's UPDATE_HWDEC flag makes
    /// mpv run `reinit` on the decoder; the two values are equivalent fallback thresholds,
    /// alternated so mpv always sees a change. Seeks that arrive while one is still running are
    /// merged and sent after it finishes (and settles), because reinitializing the decoder
    /// mid-seek makes VideoToolbox fail and fall back to software. Consecutive relative seeks
    /// add up, while absolute seeks replace the queued target. Returns the resulting absolute
    /// target in seconds for optimistic playback UI.
    pub fn seek(&self, args: &[&str]) -> Option<f64> {
        let raw: f64 = args.get(1)?.parse().ok()?;
        if !raw.is_finite() { return None; }
        let flags = args.get(2).copied().unwrap_or("");
        let now_pos = get(&self.mpv, "time-pos").and_then(|s| s.parse::<f64>().ok()).filter(|v| v.is_finite());
        let duration = get(&self.mpv, "duration").and_then(|s| s.parse::<f64>().ok()).filter(|v| v.is_finite() && *v > 0.0);
        let tokens: Vec<&str> = flags.split('+').filter(|s| !s.is_empty()).collect();
        let relative = tokens.iter().any(|t| matches!(*t, "relative" | "relative-percent"));
        let percent = tokens.iter().any(|t| matches!(*t, "relative-percent" | "absolute-percent"));
        let mut st = self.seek_state.lock().unwrap();
        let target = if relative {
            let base = if let Some(p) = &st.pending {
                p.target
            } else if matches!(st.phase, SeekPhase::Seeking { .. }) {
                st.active_target.unwrap_or_else(|| now_pos.unwrap_or(st.start))
            } else if st.ready {
                now_pos.unwrap_or(st.start)
            } else {
                st.start
            };
            base + if percent { duration.unwrap_or(0.0) * raw / 100.0 } else { raw }
        } else if percent {
            duration.unwrap_or(0.0) * raw / 100.0
        } else {
            raw
        };
        let target = match duration {
            Some(d) => target.clamp(0.0, d),
            None => target.max(0.0),
        };
        let mut normalized = String::from("absolute");
        for t in tokens.iter().filter(|t| !matches!(**t, "relative" | "absolute" | "relative-percent" | "absolute-percent")) {
            normalized.push('+');
            normalized.push_str(t);
        }
        let req = SeekRequest { target, flags: normalized };
        let now = Instant::now();
        let ready = matches!(st.phase, SeekPhase::Idle) && st.loaded && st.ready
            && st.cooldown.is_none_or(|t| now >= t);
        if ready {
            st.pending = None;
            st.cooldown = None;
            send_request(&self.mpv, &mut st, req);
        } else {
            st.pending = Some(req);
        }
        if st.report { unsafe { mpv_wakeup(self.mpv.0) }; }
        Some(target)
    }

    pub fn set(&self, name: &str, value: &str) {
        // Asynchronous so a busy core (demuxing, seeking) never blocks the UI thread; the client
        // API copies both strings before returning.
        let name = cstr(name);
        let value = cstr(value);
        let mut ptr = value.as_ptr() as *mut std::ffi::c_char;
        unsafe {
            mpv_set_property_async(
                self.mpv.0, 0, name.as_ptr(), MPV_FORMAT_STRING,
                (&mut ptr as *mut *mut std::ffi::c_char).cast(),
            );
        }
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

fn read_ebml_vint<R: std::io::Read>(r: &mut R, id: bool) -> std::io::Result<Option<(u64, bool)>> {
    let mut first = [0u8; 1];
    if r.read(&mut first)? == 0 { return Ok(None); }
    let b = first[0];
    if b == 0 { return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "invalid EBML vint")); }
    let len = b.leading_zeros() as usize + 1;
    if len > 8 || (id && len > 4) {
        return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "EBML vint too long"));
    }
    let mut val = if id {
        b as u64
    } else {
        let mask = if len == 8 { 0 } else { (1u8 << (8 - len)) - 1 };
        (b & mask) as u64
    };
    for _ in 1..len {
        let mut byte = [0u8; 1];
        r.read_exact(&mut byte)?;
        val = (val << 8) | byte[0] as u64;
    }
    let unknown = !id && val == ((1u64 << (7 * len)) - 1);
    Ok(Some((val, unknown)))
}

fn read_ebml_uint<R: std::io::Read>(r: &mut R, len: u64) -> Option<u64> {
    if len > 8 { return None; }
    let mut v = 0u64;
    for _ in 0..len {
        let mut b = [0u8; 1];
        r.read_exact(&mut b).ok()?;
        v = (v << 8) | b[0] as u64;
    }
    Some(v)
}

fn matroska_track_h264<R: std::io::Read + std::io::Seek>(r: &mut R, end: u64) -> Option<bool> {
    let mut kind = None;
    let mut codec = None;
    loop {
        let pos = r.stream_position().ok()?;
        if pos >= end { break; }
        let (id, _) = read_ebml_vint(r, true).ok()??;
        let (size, unknown) = read_ebml_vint(r, false).ok()??;
        if unknown { return None; }
        let start = r.stream_position().ok()?;
        let stop = start.checked_add(size)?;
        if stop > end { return None; }
        match id {
            0x83 => kind = read_ebml_uint(r, size),
            0x86 => {
                if size > 64 { return None; }
                let mut buf = vec![0u8; size as usize];
                r.read_exact(&mut buf).ok()?;
                codec = Some(String::from_utf8_lossy(&buf).trim_end_matches('\0').to_string());
            }
            _ => {}
        }
        r.seek(std::io::SeekFrom::Start(stop)).ok()?;
    }
    if kind == Some(1) {
        Some(codec? == "V_MPEG4/ISO/AVC")
    } else {
        Some(false)
    }
}

fn matroska_tracks_h264<R: std::io::Read + std::io::Seek>(r: &mut R, end: u64) -> Option<bool> {
    loop {
        let pos = r.stream_position().ok()?;
        if pos >= end { return Some(false); }
        let (id, _) = read_ebml_vint(r, true).ok()??;
        let (size, unknown) = read_ebml_vint(r, false).ok()??;
        if unknown { return None; }
        let start = r.stream_position().ok()?;
        let stop = start.checked_add(size)?;
        if stop > end { return None; }
        if id == 0xAE && matroska_track_h264(r, stop)? {
            return Some(true);
        }
        r.seek(std::io::SeekFrom::Start(stop)).ok()?;
    }
}

/// Whether a local file is a Matroska container with an H.264 video track. Unparseable
/// Matroska headers answer true (use libavformat's demuxer, the safe choice). Other containers
/// answer false: mpv's native Matroska demuxer is the one that sets first_packet.
pub fn matroska_is_h264(path: &std::path::Path) -> bool {
    let Ok(file) = std::fs::File::open(path) else { return false; };
    let mut r = std::io::BufReader::new(file);
    let Ok(Some((id, _))) = read_ebml_vint(&mut r, true) else { return false; };
    if id != 0x1A45DFA3 { return false; }
    let Ok(Some((size, unknown))) = read_ebml_vint(&mut r, false) else { return true; };
    if unknown || size > 1 << 20 { return true; }
    if r.seek(std::io::SeekFrom::Current(size as i64)).is_err() { return true; }
    loop {
        let Ok(Some((id, _))) = read_ebml_vint(&mut r, true) else { return true; };
        if id == 0x1F43B675 { return true; }
        let Ok(Some((size, unknown))) = read_ebml_vint(&mut r, false) else { return true; };
        if id == 0x18538067 { continue; }
        if unknown { return true; }
        if id == 0x1654AE6B {
            let Ok(start) = r.stream_position() else { return true; };
            let Some(end) = start.checked_add(size) else { return true; };
            return matroska_tracks_h264(&mut r, end).unwrap_or(true);
        }
        if r.seek(std::io::SeekFrom::Current(size as i64)).is_err() { return true; }
    }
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

fn event_thread(mpv: Arc<Handle>, quit: Arc<AtomicBool>, seek_state: Arc<Mutex<SeekState>>, transport: Arc<Transport>, on_event: impl Fn(Event)) {
    let mut last_sent = Instant::now() - Duration::from_secs(1);
    let mut dirty = false;
    while !quit.load(Ordering::SeqCst) {
        let timeout = {
            let st = seek_state.lock().unwrap();
            let now = Instant::now();
            let mut t = Duration::from_millis(250);
            match st.phase {
                SeekPhase::Seeking { deadline, .. } => t = t.min(deadline.saturating_duration_since(now)),
                SeekPhase::Idle if st.pending.is_some() && st.ready => {
                    t = match st.cooldown {
                        Some(due) => t.min(due.saturating_duration_since(now)),
                        None => Duration::ZERO,
                    };
                }
                SeekPhase::Idle => {}
            }
            t
        };
        let ev = unsafe { &*mpv_wait_event(mpv.0, timeout.as_secs_f64()) };
        let mut emit_seeked = false;
        let mut command_reply: Option<(u64, Option<String>)> = None;
        match ev.event_id {
            MPV_EVENT_SHUTDOWN => break,
            MPV_EVENT_PROPERTY_CHANGE => {
                let p = unsafe { &*(ev.data as *const mpv_event_property) };
                let name = if p.name.is_null() { &b""[..] } else { unsafe { CStr::from_ptr(p.name) }.to_bytes() };
                let flag = (p.format == MPV_FORMAT_FLAG && !p.data.is_null())
                    .then(|| unsafe { *(p.data as *const std::ffi::c_int) } != 0);
                // Not part of the snapshot, so it doesn't ask for a new one.
                dirty |= name != b"core-idle";
                if matches!(name, b"core-idle" | b"speed") {
                    if let Some(idle) = flag { transport.running.store(!idle, Ordering::SeqCst); }
                    if name == b"speed" && let Some(v) = get(&mpv, "speed").and_then(|v| v.parse::<f64>().ok()).filter(|v| *v > 0.0) {
                        transport.speed.store(v.to_bits(), Ordering::SeqCst);
                    }
                    #[cfg(target_os = "macos")]
                    crate::pip_macos::transport(transport.running(), transport.speed());
                }
                if name == b"seeking" && let Some(seeking) = flag {
                    let mut st = seek_state.lock().unwrap();
                    if let SeekPhase::Seeking { seen_seeking, accepted, .. } = &mut st.phase {
                        if seeking {
                            *seen_seeking = true;
                        } else if *seen_seeking || *accepted {
                            let final_seek = st.pending.is_none();
                            finish_seek(&mut st);
                            if final_seek {
                                st.report = true;
                                st.quiet_restart_until = Some(Instant::now() + Duration::from_millis(150));
                            }
                        }
                    }
                }
            }
            MPV_EVENT_FILE_LOADED => {
                dirty = true;
                seek_state.lock().unwrap().loaded = true;
            }
            MPV_EVENT_COMMAND_REPLY => {
                {
                    let mut st = seek_state.lock().unwrap();
                    if let SeekPhase::Seeking { id, seen_seeking, .. } = st.phase {
                        if id == ev.reply_userdata && (ev.reply_userdata & TRACKED_COMMAND) == 0 {
                            if ev.error < 0 {
                                let final_seek = st.pending.is_none();
                                finish_seek(&mut st);
                                if final_seek { st.report = true; }
                            } else {
                                st.phase = SeekPhase::Seeking {
                                    id, deadline: Instant::now() + SEEK_TIMEOUT, seen_seeking, accepted: true,
                                };
                            }
                        }
                    }
                }
                if ev.reply_userdata & TRACKED_COMMAND != 0 {
                    command_reply = Some((ev.reply_userdata, (ev.error < 0).then(|| error(ev.error))));
                }
            }
            MPV_EVENT_PLAYBACK_RESTART => {
                let mut st = seek_state.lock().unwrap();
                st.ready = true;
                // Only trust the decoder type when settled: mid-seek reinitialization can
                // transiently report "no" before the hardware decoder is rebuilt.
                if matches!(st.phase, SeekPhase::Idle) && st.pending.is_none() {
                    if let Some(hw) = get(&mpv, "hwdec-current") {
                        st.software_decoding = hw == "no";
                    }
                }
                let now = Instant::now();
                let quiet = st.quiet_restart_until.is_some_and(|until| now < until);
                if st.quiet_restart_until.is_some_and(|until| now >= until) {
                    st.quiet_restart_until = None;
                }
                if !quiet {
                    if let SeekPhase::Seeking { seen_seeking, accepted, .. } = st.phase {
                        if (seen_seeking || accepted) && get(&mpv, "seeking").is_some_and(|v| v == "no") {
                            let final_seek = st.pending.is_none();
                            finish_seek(&mut st);
                            if final_seek { emit_seeked = true; }
                        }
                    } else if matches!(st.phase, SeekPhase::Idle) && st.pending.is_none() && !st.report {
                        emit_seeked = true;
                    }
                }
            }
            MPV_EVENT_END_FILE => {
                let end = unsafe { &*(ev.data as *const mpv_event_end_file) };
                let error = (end.reason == MPV_END_FILE_REASON_ERROR).then(|| error(end.error));
                {
                    let mut st = seek_state.lock().unwrap();
                    st.phase = SeekPhase::Idle;
                    st.active_target = None;
                    st.pending = None;
                    st.report = false;
                    st.cooldown = None;
                    st.quiet_restart_until = None;
                    st.ready = false;
                    st.loaded = false;
                }
                on_event(Event::Ended { eof: end.reason == MPV_END_FILE_REASON_EOF, error });
            }
            _ => {}
        }
        if emit_seeked {
            on_event(Event::Seeked(snapshot(&mpv)));
            dirty = false;
            last_sent = Instant::now();
        }
        if let Some((id, error)) = command_reply {
            on_event(Event::CommandReply { id, error, snapshot: snapshot(&mpv) });
        }
        // Timers, deferred sends and timeout recovery.
        let mut report_now = false;
        {
            let mut st = seek_state.lock().unwrap();
            let now = Instant::now();
            match st.phase {
                SeekPhase::Seeking { deadline, .. } if now >= deadline => {
                    let final_seek = st.pending.is_none();
                    finish_seek(&mut st);
                    if final_seek { report_now = true; }
                }
                SeekPhase::Idle => {
                    if st.ready && st.pending.is_some() && st.cooldown.is_none_or(|t| now >= t) {
                        let req = st.pending.take().unwrap();
                        st.cooldown = None;
                        send_request(&mpv, &mut st, req);
                    }
                    if st.pending.is_none() && st.cooldown.is_some_and(|t| now >= t) {
                        st.cooldown = None;
                    }
                }
                _ => {}
            }
            if st.quiet_restart_until.is_some_and(|until| now >= until) {
                st.quiet_restart_until = None;
            }
            if st.report && matches!(st.phase, SeekPhase::Idle) && st.pending.is_none() {
                st.report = false;
                report_now = true;
            }
        }
        if report_now {
            on_event(Event::Seeked(snapshot(&mpv)));
            dirty = false;
            last_sent = Instant::now();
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
            last_sent = Instant::now();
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

/// Seconds between mpv's clock and the host clock. Both tick at the same rate, so it is read once:
/// from the closest of a few pairs, in case the thread is interrupted between two reads.
#[cfg(target_os = "macos")]
fn host_clock_offset(mpv: &Handle) -> f64 {
    (0..5).map(|_| {
        let before = crate::pip_macos::host_now();
        let time = unsafe { mpv_get_time_ns(mpv.0) } as f64 / 1e9;
        let after = crate::pip_macos::host_now();
        (after - before, (before + after) / 2.0 - time)
    }).min_by(|a, b| a.0.total_cmp(&b.0)).map_or(0.0, |(_, offset)| offset)
}

/// A frame's target time in seconds on mpv's clock. mpv documents microseconds but returns
/// nanoseconds (as of 0.42); should that be corrected, only the right unit lands close to `now`.
#[cfg(target_os = "macos")]
fn frame_seconds(target: i64, now_ns: i64) -> f64 {
    let (now, ns, us) = (now_ns as f64 / 1e9, target as f64 / 1e9, target as f64 / 1e6);
    if (ns - now).abs() <= (us - now).abs() { ns } else { us }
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
    transport: Arc<Transport>,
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
        #[cfg(target_os = "macos")]
        let mut clock_offset: Option<f64> = None;
        #[cfg(not(target_os = "macos"))]
        let _ = &transport;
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
            // mpv hands each frame over a little early. Normal playback waits here until the frame
            // is due; the PiP layer gets it right away with that time, and does the waiting.
            #[cfg(target_os = "macos")]
            let pip_frame = pip_on.then(|| {
                let mut info = mpv_render_frame_info::default();
                mpv_render_context_get_info(rctx, mpv_render_param {
                    type_: MPV_RENDER_PARAM_NEXT_FRAME_INFO, data: (&mut info as *mut mpv_render_frame_info).cast(),
                });
                crate::pip_macos::FrameTiming {
                    position: get(&mpv, "time-pos").and_then(|v| v.parse::<f64>().ok()).filter(|v| v.is_finite()),
                    display_at: (info.target_time != 0).then(|| {
                        frame_seconds(info.target_time, mpv_get_time_ns(mpv.0))
                            + *clock_offset.get_or_insert_with(|| host_clock_offset(&mpv))
                    }),
                    running: transport.running(),
                    speed: transport.speed(),
                }
            });
            let mut block: i32 = !pip_on as i32;
            let mut rp = [
                mpv_render_param { type_: MPV_RENDER_PARAM_OPENGL_FBO, data: (&mut fbo as *mut _ as *mut c_void) },
                mpv_render_param { type_: MPV_RENDER_PARAM_FLIP_Y, data: (&mut flip as *mut i32).cast() },
                mpv_render_param { type_: MPV_RENDER_PARAM_BLOCK_FOR_TARGET_TIME, data: (&mut block as *mut i32).cast() },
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
            if let Some(frame) = &pip_frame { crate::pip_macos::submit(pb, frame); }
            CVPixelBufferRelease(pb);
            mpv_render_context_report_swap(rctx);
        }

        if let Some(mut p) = pool.take() { p.drop_gl(); }
        mpv_render_context_free(rctx);
        CGLSetCurrentContext(std::ptr::null_mut());
        CGLDestroyContext(cgl);
    }
}
