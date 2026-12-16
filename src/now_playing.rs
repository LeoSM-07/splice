//! System media integration for playback: keeping the display awake while video is actually
//! playing, and publishing what is playing to the OS's Now Playing surface (Control Center, the
//! menu-bar widget, the lock screen, hardware media keys, AirPods and the Touch Bar on macOS; the
//! Media Session API on the web).
//!
//! The player files (`playback.rs`, `playback_web.rs`) only call [`sync`] when their state
//! changes, [`closed`] when the player goes away and [`tick`] for the buffering-grace deadline.
//! Everything platform-specific lives behind small backends:
//!
//! - **macOS**: an IOKit `PreventUserIdleDisplaySleep` power assertion (libmpv's
//!   `stop-screensaver` doesn't work for render-API embedding, which is why the display kept
//!   dimming) and MediaPlayer's `MPNowPlayingInfoCenter` + `MPRemoteCommandCenter`.
//! - **Web**: the Screen Wake Lock API and `navigator.mediaSession` (driven from
//!   `playback_web.js`; remote commands route back into Rune's state through an app-handle
//!   callback).
//! - **iOS**: AVPlayer/AVPlayerViewController already prevent idle sleep and update Now Playing
//!   from the player's external metadata (see `ios/player.rs`); this module is a no-op there.

use crate::State;
use rune::Tx;

/// How long a buffering stall may hold the display awake before the hold is dropped. Short
/// hiccups and seek refills keep the screen on; a stream that has genuinely stalled stops
/// pretending to play.
pub const BUFFERING_GRACE: std::time::Duration = std::time::Duration::from_secs(2);

/// The reason string macOS shows in `pmset -g assertions` beside the power assertion.
#[cfg(target_os = "macos")]
pub const ASSERTION_REASON: &str = "Splice is playing video";

/// One key per deadline, so the buffering-grace wake replaces only its own pending wake.
#[cfg(not(target_os = "ios"))]
const WAKE_KEY: rune::WakeKey = rune::WakeKey::new(0x6e6f_7770_6c61_7969);

// ── Shared state and the current playback's presentation ────────────────────────────────

#[cfg(not(target_os = "ios"))]
#[derive(Clone, Debug, PartialEq)]
struct Presentation {
    item_id: String,
    title: String,
    /// Artist-style line: the series name for an episode, the item's subtitle/year for a film.
    artist: String,
    /// Album-style line: "S1:E2" for an episode.
    album: String,
    is_episode: bool,
    season: Option<u64>,
    number: Option<u64>,
    duration: f64,
    elapsed: f64,
    speed: f64,
    paused: bool,
    loaded: bool,
    buffering: bool,
    error: bool,
    has_prev: bool,
    has_next: bool,
    queue_index: Option<usize>,
    queue_len: usize,
    skip_back: u32,
    skip_forward: u32,
    artwork_url: Option<String>,
    /// Whether the backend has usable artwork for `artwork_url` right now (macOS loads it from
    /// the app's image cache; a later arrival republishes the info).
    artwork_ready: bool,
}

#[cfg(not(target_os = "ios"))]
impl Presentation {
    /// Playback is wanted (loaded, not paused, no error): the rate and state Now Playing shows.
    fn can_play(&self) -> bool { self.loaded && !self.paused && !self.error }

    /// Actually playing now: loaded, not paused, not buffering/refilling, no error. This is the
    /// condition for holding the display awake.
    #[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
    fn actively_playing(&self) -> bool { self.can_play() && !self.buffering }

    /// Playback rate to advertise: 0 while paused/error, the player's speed while running.
    fn rate(&self) -> f64 { if self.can_play() { self.speed.max(0.0) } else { 0.0 } }

    /// Whether the published metadata differs from `other` (elapsed time is deliberately left
    /// out: it is advanced by the OS from elapsed+rate, and only a seek/discontinuity republishes).
    fn same_publication(&self, other: &Presentation) -> bool {
        self.item_id == other.item_id
            && self.title == other.title
            && self.artist == other.artist
            && self.album == other.album
            && self.is_episode == other.is_episode
            && self.season == other.season
            && self.number == other.number
            && self.duration == other.duration
            && self.speed == other.speed
            && self.paused == other.paused
            && self.loaded == other.loaded
            && self.error == other.error
            && self.has_prev == other.has_prev
            && self.has_next == other.has_next
            && self.queue_index == other.queue_index
            && self.queue_len == other.queue_len
            && self.skip_back == other.skip_back
            && self.skip_forward == other.skip_forward
            && self.artwork_url == other.artwork_url
            && self.artwork_ready == other.artwork_ready
    }
}

#[cfg(not(target_os = "ios"))]
struct Published {
    pres: Presentation,
    at: rune::time::Instant,
}

#[cfg(not(target_os = "ios"))]
struct Shared {
    /// Whether the platform hold (IOKit assertion / wake lock) is currently requested.
    wake_held: bool,
    /// When a buffering stall began while a hold was held.
    buffering_since: Option<rune::time::Instant>,
    /// Deadline of the buffering grace, for [`tick`] to schedule a wake.
    wake_at: Option<rune::time::Instant>,
    last: Option<Published>,
}

#[cfg(not(target_os = "ios"))]
impl Shared {
    const fn new() -> Self {
        Shared { wake_held: false, buffering_since: None, wake_at: None, last: None }
    }
}

#[cfg(not(target_os = "ios"))]
static SHARED: std::sync::Mutex<Shared> = std::sync::Mutex::new(Shared::new());

#[cfg(not(target_os = "ios"))]
fn shared() -> std::sync::MutexGuard<'static, Shared> {
    SHARED.lock().unwrap_or_else(|e| e.into_inner())
}

/// Whether a buffering-grace deadline is armed (lets `tick` return without touching the lock on
/// ordinary frames).
#[cfg(not(target_os = "ios"))]
static WAKE_PENDING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Reads what the player screen is showing into the system-facing presentation.
#[cfg(not(target_os = "ios"))]
fn presentation(s: &State) -> Option<Presentation> {
    let p = s.playing.as_ref()?;
    let snap = &p.snap;
    let queue_index = p.queue_index();
    let ep = p.meta.as_ref().filter(|m| m.kind.eq_ignore_ascii_case("Episode"))
        .map(|m| {
            let queued = queue_index.and_then(|i| p.queue.get(i));
            (m.name.as_str(), m.series_name.as_deref(), m.season.or(queued.and_then(|e| e.season)),
             m.number.or(queued.and_then(|e| e.number)), m.image.as_ref().or(queued.and_then(|e| e.still.as_ref())))
        })
        .or_else(|| {
            let i = queue_index?;
            let e = p.queue.get(i)?;
            Some((e.title.as_str(), None, e.season, e.number, e.still.as_ref()))
        });
    let (title, artist, album, is_episode, season, number, image) = if let Some((name, series_name, season, number, image)) = ep {
        let title = if name.is_empty() { p.subtitle.clone() } else { name.to_string() };
        let series = series_name.filter(|s| !s.is_empty()).map(String::from)
            .or_else(|| (p.title != title && !p.title.is_empty()).then(|| p.title.clone()))
            .unwrap_or_default();
        let se = match (season, number) {
            (Some(a), Some(b)) => format!("S{a}:E{b}"),
            (None, Some(b)) => format!("E{b}"),
            _ => String::new(),
        };
        let artist = match (series.is_empty(), se.is_empty()) {
            (false, false) => format!("{series} · {se}"),
            (false, true) => series,
            (true, false) => se.clone(),
            (true, true) => p.subtitle.clone(),
        };
        (title, artist, se, true, season, number, image)
    } else {
        let (title, image) = match p.meta.as_ref() {
            Some(m) => (if m.name.is_empty() { p.title.clone() } else { m.name.clone() }, m.image.as_ref()),
            None => (p.title.clone(), None),
        };
        (title, p.subtitle.clone(), String::new(), false, None, None, image)
    };
    // Now Playing artwork at a fixed, sensible resolution rather than the on-screen card size:
    // 16:9 episode stills (640x360) and 2:3 movie posters (480x720). `prepare_artwork` reads the
    // image cache first and fetches this URL once when it isn't cached yet.
    let artwork_url = if image.is_some() {
        if is_episode {
            s.image_url("Primary", image, 640, 360, crate::api::QUALITY_STILL)
        } else {
            s.image_url("Primary", image, 480, 720, crate::api::QUALITY_POSTER)
        }
    } else { None };
    let prefs = crate::playback::prefs();
    let error = p.error.is_some();
    let loaded = snap.loaded && !error;
    let mut elapsed = snap.time.max(0.0);
    if snap.duration > 0.0 { elapsed = elapsed.min(snap.duration); }
    Some(Presentation {
        item_id: p.item_id.clone(),
        title,
        artist,
        album,
        is_episode,
        season,
        number,
        duration: snap.duration.max(0.0),
        elapsed,
        speed: snap.speed,
        paused: snap.paused,
        loaded,
        buffering: snap.buffering,
        error,
        has_prev: p.prev().is_some(),
        has_next: p.next().is_some(),
        queue_index,
        queue_len: p.queue.len(),
        skip_back: prefs.skip_back,
        skip_forward: prefs.skip_forward,
        artwork_url,
        artwork_ready: false,
    })
}

// ── Public hooks called by the player modules and the app shell ─────────────────────────

/// App startup: remembers the app handle for remote commands (and installs macOS command
/// handlers). Called once from `run_desktop` after the handle exists.
pub fn init(handle: rune::AppHandle<State>) {
    #[cfg(target_os = "macos")]
    mac::init(handle);
    #[cfg(target_os = "windows")]
    win::init(handle);
    #[cfg(target_arch = "wasm32")]
    web::init(handle);
    #[cfg(not(any(target_os = "macos", target_os = "windows", target_arch = "wasm32", target_os = "ios")))]
    let _ = handle;
}

/// Pushes the current player state to the platform: acquires/releases the display-sleep hold
/// and republishes Now Playing metadata when something meaningful changed (play, pause, seek,
/// rate, item, artwork, queue availability). Cheap to call on every player state change; the
/// elapsed time is only sent when it jumps (a seek) or the state changes, never every frame.
pub fn sync(s: &mut State) {
    #[cfg(not(target_os = "ios"))]
    {
        let mut pres = presentation(s);
        #[cfg(target_os = "macos")]
        mac::prepare_artwork(&mut pres);
        #[cfg(target_os = "windows")]
        win::prepare_artwork(&mut pres);
        #[cfg(target_arch = "wasm32")]
        if let Some(p) = &mut pres { p.artwork_ready = p.artwork_url.is_some(); }

        let now = rune::time::Instant::now();
        let mut st = shared();

        // Display sleep / wake lock: held only while actively playing, with a short grace for
        // buffering stalls that began while the hold was already held.
        let can = pres.as_ref().is_some_and(Presentation::can_play);
        let buffering = pres.as_ref().is_some_and(|p| p.buffering);
        let (desired, wake_at) = if pres.is_none() {
            (false, None)
        } else if can && !buffering {
            (true, None)
        } else if can && buffering && st.wake_held {
            let since = *st.buffering_since.get_or_insert(now);
            let until = since + BUFFERING_GRACE;
            if now < until { (true, Some(until)) } else { (false, None) }
        } else {
            (false, None)
        };
        if !can || !buffering { st.buffering_since = None; }
        st.wake_at = wake_at;
        WAKE_PENDING.store(wake_at.is_some(), std::sync::atomic::Ordering::Relaxed);
        let wake_call = if desired != st.wake_held { Some(desired) } else { None };

        // Now Playing publication: metadata/state changes, plus a discontinuity over 1.5 s (a
        // seek or a clock jump the extrapolated elapsed time can't explain).
        let publish = match &pres {
            Some(p) => match &st.last {
                Some(last) => {
                    if !last.pres.same_publication(p) {
                        true
                    } else {
                        let expected = last.pres.elapsed + last.pres.rate() * now.saturating_duration_since(last.at).as_secs_f64();
                        (p.elapsed - expected).abs() > 1.5
                    }
                }
                None => true,
            },
            None => st.last.is_some(),
        };
        let to_publish = if publish {
            st.last = pres.as_ref().map(|p| Published { pres: p.clone(), at: now });
            Some(pres.clone())
        } else {
            None
        };
        drop(st);

        if let Some(desired) = wake_call {
            let actual = platform_wake(desired);
            shared().wake_held = if desired { actual } else { false };
        }
        if let Some(p) = to_publish {
            platform_publish(p.as_ref());
        }
    }
}

/// Schedules (or fires) the buffering-grace deadline. Runs from the player's `poll`/tick.
pub fn tick(s: &mut State, tx: &mut Tx) {
    #[cfg(not(target_os = "ios"))]
    {
        if !WAKE_PENDING.load(std::sync::atomic::Ordering::Relaxed) { return; }
        let at = shared().wake_at;
        let Some(at) = at else {
            WAKE_PENDING.store(false, std::sync::atomic::Ordering::Relaxed);
            return;
        };
        let now = rune::time::Instant::now();
        if now >= at { sync(s); }
        if let Some(at) = shared().wake_at {
            let now = rune::time::Instant::now();
            if at > now { tx.wake_after_key(WAKE_KEY, at - now); }
        }
    }
    #[cfg(target_os = "ios")]
    let _ = (s, tx);
}

/// The player closed (stop, end of item, error, episode change, sign-out): clear Now Playing,
/// disable remote commands and release the display-sleep hold immediately.
pub fn closed(_s: &mut State) {
    #[cfg(not(target_os = "ios"))]
    {
        let mut st = shared();
        let had_wake = st.wake_held;
        let had_info = st.last.is_some();
        st.wake_held = false;
        st.buffering_since = None;
        st.wake_at = None;
        st.last = None;
        WAKE_PENDING.store(false, std::sync::atomic::Ordering::Relaxed);
        drop(st);
        if had_wake { let _ = platform_wake(false); }
        if had_info { platform_publish(None); }
        else { platform_close(); }
        #[cfg(target_os = "macos")]
        mac::clear_artwork();
        #[cfg(target_os = "windows")]
        win::clear_artwork();
    }
}

/// App quit: the same as [`closed`], called from Rune's `on_quit` hook before the process exits.
pub fn shutdown(s: &mut State) { closed(s); }

/// Routes a hardware/media-key command into the app state. Called by the macOS command handlers
/// (on the main queue) and by the web Media Session handlers through the app handle.
#[cfg(not(target_os = "ios"))]
pub fn handle_remote(s: &mut State, name: &str, value: f64, tx: &mut Tx) {
    let Some(paused) = s.playing.as_ref().map(|p| p.snap.paused) else { return };
    let playing = s.playing.is_some();
    match name {
        "play" => { if paused { crate::playback::toggle_pause(s); } }
        "pause" => { if !paused { crate::playback::toggle_pause(s); } }
        "toggleplaypause" | "toggle" => { if playing { crate::playback::toggle_pause(s); } }
        "skipforward" | "seekforward" => {
            let n = crate::playback::prefs().skip_forward as f64;
            crate::playback::seek_by(s, n);
        }
        "skipbackward" | "seekbackward" => {
            let n = crate::playback::prefs().skip_back as f64;
            crate::playback::seek_by(s, -n);
        }
        "seekto" | "changeposition" => {
            let dur = s.playing.as_ref().map_or(0.0, |p| p.snap.duration.max(0.0));
            let at = if dur > 0.0 { value.clamp(0.0, dur) } else { value.max(0.0) };
            crate::playback::seek_to(s, at);
        }
        "nexttrack" | "next" => crate::playback::play_next(s),
        "previoustrack" | "previous" => crate::playback::play_prev(s),
        _ => {}
    }
    tx.instant();
    sync(s);
}

// ── Platform dispatch ───────────────────────────────────────────────────────────────────

/// Requests (`true`) or releases (`false`) the display-sleep hold; returns whether the hold is
/// now actually held.
#[cfg(not(target_os = "ios"))]
fn platform_wake(desired: bool) -> bool {
    #[cfg(target_os = "macos")]
    { mac::set_wake(desired) }
    #[cfg(target_os = "windows")]
    { win::set_wake(desired) }
    #[cfg(target_arch = "wasm32")]
    { web::set_wake(desired); desired }
    #[cfg(not(any(target_os = "macos", target_os = "windows", target_arch = "wasm32")))]
    { let _ = desired; false }
}

/// Publishes the Now Playing info, or clears it when `None` (also disables remote commands on
/// close).
#[cfg(not(target_os = "ios"))]
fn platform_publish(p: Option<&Presentation>) {
    #[cfg(target_os = "macos")]
    mac::publish(p);
    #[cfg(target_os = "windows")]
    win::publish(p);
    #[cfg(target_arch = "wasm32")]
    web::publish(p);
    #[cfg(not(any(target_os = "macos", target_os = "windows", target_arch = "wasm32")))]
    let _ = p;
}

/// Called when the player closes without a prior publication (still disables remote commands).
#[cfg(not(target_os = "ios"))]
fn platform_close() {
    #[cfg(target_os = "macos")]
    mac::close_only();
    #[cfg(target_os = "windows")]
    win::close_only();
}

// ── Web backend: Media Session + Screen Wake Lock, driven from playback_web.js ──────────

#[cfg(target_arch = "wasm32")]
mod web {
    use super::Presentation;
    use crate::State;
    use wasm_bindgen::{JsCast, JsValue};

    #[wasm_bindgen::prelude::wasm_bindgen(module = "/src/playback_web.js")]
    extern "C" {
        #[wasm_bindgen::prelude::wasm_bindgen(js_name = nowPlayingUpdate)]
        fn js_update(info: &str);
        #[wasm_bindgen::prelude::wasm_bindgen(js_name = nowPlayingClear)]
        fn js_clear();
        #[wasm_bindgen::prelude::wasm_bindgen(js_name = nowPlayingWake)]
        fn js_wake(want: bool);
        #[wasm_bindgen::prelude::wasm_bindgen(js_name = nowPlayingSetCommandHook)]
        fn js_set_hook(callback: &JsValue);
    }

    pub fn init(handle: rune::AppHandle<State>) {
        let cb = wasm_bindgen::closure::Closure::<dyn FnMut(String, f64)>::new(move |name: String, value: f64| {
            let h = handle.clone();
            h.update(move |s, tx| super::handle_remote(s, &name, value, tx));
        });
        js_set_hook(cb.as_ref().unchecked_ref());
        cb.forget();
    }

    pub fn set_wake(want: bool) { js_wake(want); }

    pub fn publish(p: Option<&Presentation>) {
        let Some(p) = p else { js_clear(); return };
        let info = serde_json::json!({
            "itemId": p.item_id,
            "title": p.title,
            "artist": p.artist,
            "album": p.album,
            "isEpisode": p.is_episode,
            "season": p.season,
            "number": p.number,
            "duration": p.duration,
            "position": p.elapsed,
            "rate": p.rate(),
            "paused": p.paused,
            "playing": p.actively_playing(),
            "hasPrev": p.has_prev,
            "hasNext": p.has_next,
            "queueIndex": p.queue_index,
            "queueCount": p.queue_len,
            "skipBack": p.skip_back,
            "skipForward": p.skip_forward,
            "artworkUrl": p.artwork_url,
        });
        js_update(&info.to_string());
    }
}

// ── macOS backend: IOKit power assertion + MediaPlayer Now Playing / remote commands ────

#[cfg(target_os = "macos")]
mod mac {
    use super::Presentation;
    use block2::RcBlock;
    use objc2::rc::Retained;
    use objc2::runtime::AnyObject;
    use objc2::{AnyThread, Message};
    use objc2_core_foundation::{CFString, CGSize};
    use objc2_foundation::{NSArray, NSData, NSDictionary, NSNumber, NSString};
    use objc2_media_player::{
        MPMediaItemArtwork, MPMediaItemPropertyAlbumTitle, MPMediaItemPropertyArtist,
        MPMediaItemPropertyArtwork, MPMediaItemPropertyMediaType, MPMediaItemPropertyPlaybackDuration,
        MPMediaItemPropertyTitle, MPMediaType, MPNowPlayingInfoCenter,
        MPNowPlayingInfoPropertyDefaultPlaybackRate, MPNowPlayingInfoPropertyElapsedPlaybackTime,
        MPNowPlayingInfoPropertyMediaType, MPNowPlayingInfoPropertyPlaybackQueueCount,
        MPNowPlayingInfoPropertyPlaybackQueueIndex, MPNowPlayingInfoPropertyPlaybackRate,
        MPNowPlayingPlaybackState, MPRemoteCommand, MPRemoteCommandCenter, MPRemoteCommandEvent,
        MPRemoteCommandHandlerStatus,
    };
    use objc2_app_kit::NSImage;
    use std::cell::RefCell;
    use std::ffi::c_void;
    use std::ptr::NonNull;
    use std::sync::Mutex;

    // ── IOKit display-sleep assertion ──────────────────────────────────────────────────

    #[link(name = "IOKit", kind = "framework")]
    unsafe extern "C" {
        fn IOPMAssertionCreateWithName(
            assertion_type: *const c_void,
            assertion_level: u32,
            assertion_name: *const c_void,
            assertion_id: *mut u32,
        ) -> i32;
        fn IOPMAssertionRelease(assertion_id: u32) -> i32;
    }

    /// `kIOPMAssertionLevelOn`.
    const ASSERTION_LEVEL_ON: u32 = 255;

    static ASSERTION: Mutex<Option<u32>> = Mutex::new(None);

    fn acquire_assertion() -> bool {
        let mut held = ASSERTION.lock().unwrap_or_else(|e| e.into_inner());
        if held.is_some() { return true; }
        // `kIOPMAssertionTypePreventUserIdleDisplaySleep`'s value; the symbolic constant lives in
        // IOKit's headers as a CFString of this name.
        let kind = CFString::from_str("PreventUserIdleDisplaySleep");
        let reason = CFString::from_str(super::ASSERTION_REASON);
        let mut id: u32 = 0;
        // SAFETY: both CFStrings outlive the call, `id` is a valid writable out-pointer.
        let kr = unsafe {
            IOPMAssertionCreateWithName(
                (&*kind as *const CFString).cast(),
                ASSERTION_LEVEL_ON,
                (&*reason as *const CFString).cast(),
                &mut id,
            )
        };
        if kr == 0 {
            *held = Some(id);
            true
        } else {
            eprintln!("splice: display sleep assertion failed (IOReturn {kr})");
            false
        }
    }

    fn release_assertion() {
        let id = ASSERTION.lock().unwrap_or_else(|e| e.into_inner()).take();
        if let Some(id) = id {
            // SAFETY: `id` was returned by IOPMAssertionCreateWithName and released exactly once.
            unsafe { IOPMAssertionRelease(id); }
        }
    }

    pub fn set_wake(desired: bool) -> bool {
        if desired {
            acquire_assertion()
        } else {
            release_assertion();
            false
        }
    }

    // ── Main-thread dispatch for remote commands ──────────────────────────────────────

    unsafe extern "C" {
        static _dispatch_main_q: c_void;
        fn dispatch_async_f(queue: *const c_void, context: *mut c_void, work: extern "C" fn(*mut c_void));
    }

    static HANDLE: Mutex<Option<rune::AppHandle<crate::State>>> = Mutex::new(None);

    #[derive(Clone, Copy, Debug)]
    enum Remote {
        Play,
        Pause,
        TogglePlayPause,
        SkipForward,
        SkipBackward,
        NextTrack,
        PreviousTrack,
    }

    #[derive(Clone, Copy)]
    enum Hook {
        Fixed(Remote),
        Position,
    }

    impl Hook {
        fn name(self) -> &'static str {
            match self {
                Hook::Fixed(Remote::Play) => "play",
                Hook::Fixed(Remote::Pause) => "pause",
                Hook::Fixed(Remote::TogglePlayPause) => "toggleplaypause",
                Hook::Fixed(Remote::SkipForward) => "skipforward",
                Hook::Fixed(Remote::SkipBackward) => "skipbackward",
                Hook::Position => "changeposition",
                Hook::Fixed(Remote::NextTrack) => "nexttrack",
                Hook::Fixed(Remote::PreviousTrack) => "previoustrack",
            }
        }
    }

    fn dispatch_on_main(hook: Hook, event: NonNull<MPRemoteCommandEvent>) {
        let value = match hook {
            Hook::Position => {
                // SAFETY: MediaPlayer passes an `MPChangePlaybackPositionCommandEvent` for
                // `changePlaybackPositionCommand`; `positionTime` is its time in seconds.
                unsafe { objc2::msg_send![event.as_ptr(), positionTime] }
            }
            _ => 0.0,
        };
        let Some(handle) = HANDLE.lock().unwrap_or_else(|e| e.into_inner()).clone() else { return };
        let name = hook.name().to_string();
        struct Work {
            handle: rune::AppHandle<crate::State>,
            name: String,
            value: f64,
        }
        extern "C" fn run(ctx: *mut c_void) {
            // SAFETY: `ctx` is the box leaked in `dispatch_on_main`, reclaimed exactly once.
            let Work { handle, name, value } = *unsafe { Box::from_raw(ctx.cast::<Work>()) };
            handle.update(move |s, tx| {
                if crate::api::env_os("SPLICE_DEBUG").is_some() {
                    eprintln!("splice: remote command {} {:.1}", name, value);
                }
                super::handle_remote(s, &name, value, tx);
            });
        }
        let work = Box::new(Work { handle, name, value });
        // SAFETY: the main queue is static and `run` reclaims the box.
        unsafe { dispatch_async_f(&raw const _dispatch_main_q, Box::into_raw(work).cast(), run); }
    }

    // ── Command handlers (installed once, enabled/disabled per playback) ───────────────

    thread_local! {
        static OBJECTS: RefCell<Objects> = RefCell::new(Objects::default());
    }

    #[derive(Default)]
    struct Objects {
        tokens: Vec<(Retained<MPRemoteCommand>, Retained<AnyObject>)>,
        artwork_url: Option<String>,
        artwork_attempted: Option<String>,
        artwork_image: Option<Retained<NSImage>>,
        artwork: Option<Retained<MPMediaItemArtwork>>,
    }

    fn attach(command: &MPRemoteCommand, hook: Hook) -> Retained<AnyObject> {
        let handler = RcBlock::new(move |event: NonNull<MPRemoteCommandEvent>| -> MPRemoteCommandHandlerStatus {
            dispatch_on_main(hook, event);
            MPRemoteCommandHandlerStatus::Success
        });
        // SAFETY: `handler` has the block signature MediaPlayer expects and the command retains
        // its copy of the block.
        unsafe { command.addTargetWithHandler(&handler) }
    }

    pub fn init(handle: rune::AppHandle<crate::State>) {
        *HANDLE.lock().unwrap_or_else(|e| e.into_inner()) = Some(handle);
        OBJECTS.with(|o| {
            let mut objects = o.borrow_mut();
            if !objects.tokens.is_empty() { return; }
            // SAFETY: main-thread calls on MediaPlayer's shared command center.
            unsafe {
                let center = MPRemoteCommandCenter::sharedCommandCenter();
                let mut push = |cmd: &MPRemoteCommand, hook: Hook| {
                    let token = attach(cmd, hook);
                    objects.tokens.push((cmd.retain(), token));
                };
                let play = center.playCommand();
                push(&play, Hook::Fixed(Remote::Play));
                let pause = center.pauseCommand();
                push(&pause, Hook::Fixed(Remote::Pause));
                let toggle = center.togglePlayPauseCommand();
                push(&toggle, Hook::Fixed(Remote::TogglePlayPause));
                let forward = center.skipForwardCommand();
                push(&forward, Hook::Fixed(Remote::SkipForward));
                let backward = center.skipBackwardCommand();
                push(&backward, Hook::Fixed(Remote::SkipBackward));
                let position = center.changePlaybackPositionCommand();
                push(&position, Hook::Position);
                let next = center.nextTrackCommand();
                push(&next, Hook::Fixed(Remote::NextTrack));
                let previous = center.previousTrackCommand();
                push(&previous, Hook::Fixed(Remote::PreviousTrack));
                disable_all(&center);
            }
        });
    }

    fn disable_all(center: &MPRemoteCommandCenter) {
        // SAFETY: main-thread MediaPlayer calls.
        unsafe {
            center.playCommand().setEnabled(false);
            center.pauseCommand().setEnabled(false);
            center.togglePlayPauseCommand().setEnabled(false);
            center.skipForwardCommand().setEnabled(false);
            center.skipBackwardCommand().setEnabled(false);
            center.changePlaybackPositionCommand().setEnabled(false);
            center.nextTrackCommand().setEnabled(false);
            center.previousTrackCommand().setEnabled(false);
        }
    }

    fn set_commands(p: &Presentation) {
        // SAFETY: main-thread MediaPlayer calls.
        unsafe {
            let center = MPRemoteCommandCenter::sharedCommandCenter();
            center.playCommand().setEnabled(true);
            center.pauseCommand().setEnabled(true);
            center.togglePlayPauseCommand().setEnabled(true);
            center.skipForwardCommand().setEnabled(true);
            center.skipBackwardCommand().setEnabled(true);
            center.changePlaybackPositionCommand().setEnabled(true);
            center.nextTrackCommand().setEnabled(p.has_next);
            center.previousTrackCommand().setEnabled(p.has_prev);
            let intervals = NSArray::from_retained_slice(&[NSNumber::new_f64(p.skip_forward as f64)]);
            center.skipForwardCommand().setPreferredIntervals(&intervals);
            let intervals = NSArray::from_retained_slice(&[NSNumber::new_f64(p.skip_back as f64)]);
            center.skipBackwardCommand().setPreferredIntervals(&intervals);
        }
    }

    pub fn close_only() {
        // SAFETY: main-thread MediaPlayer calls.
        unsafe {
            let center = MPRemoteCommandCenter::sharedCommandCenter();
            disable_all(&center);
        }
    }

    // ── Artwork from the app's already-cached image ───────────────────────────────────

    fn cached_bytes(url: &str) -> Option<Vec<u8>> {
        crate::cache::image_get(url).or_else(|| crate::downloads::art_get(url))
    }

    fn make_artwork(bytes: &[u8]) -> Option<(Retained<NSImage>, Retained<MPMediaItemArtwork>)> {
        let data = NSData::with_bytes(bytes);
        // SAFETY: `NSImage` decodes the image data; nil when the bytes aren't a supported image.
        let image = NSImage::initWithData(NSImage::alloc(), &data)?;
        let size = image.size();
        let bounds = CGSize::new(size.width, size.height);
        let held = image.clone();
        let handler = RcBlock::new(move |_size: CGSize| -> NonNull<NSImage> {
            // SAFETY: `held` keeps the image alive for as long as the block (and MediaPlayer's
            // copy of it) lives.
            NonNull::from(&*held)
        });
        // SAFETY: main-thread MediaPlayer artwork creation; the block returns a live NSImage.
        let artwork = unsafe {
            MPMediaItemArtwork::initWithBoundsSize_requestHandler(
                MPMediaItemArtwork::alloc(),
                bounds,
                &handler,
            )
        };
        Some((image, artwork))
    }

    /// Loads the current item's artwork from the image cache (or asks the network for it once)
    /// and records whether it is ready on the presentation, so its arrival republishes.
    pub fn prepare_artwork(pres: &mut Option<Presentation>) {
        let Some(p) = pres.as_mut() else { return };
        let Some(url) = p.artwork_url.clone() else {
            clear_artwork();
            p.artwork_ready = false;
            return;
        };
        OBJECTS.with(|o| {
            let mut objects = o.borrow_mut();
            if objects.artwork_url.as_deref() != Some(url.as_str()) {
                objects.artwork_url = Some(url.clone());
                objects.artwork_attempted = None;
                objects.artwork_image = None;
                objects.artwork = None;
            }
            if objects.artwork.is_none() {
                let debug = crate::api::env_os("SPLICE_DEBUG").is_some();
                if let Some(bytes) = cached_bytes(&url) {
                    // A previous fetch (or the image scheduler) put the bytes on disk: decode
                    // them now, even if a fetch for this same URL was the one that landed.
                    if debug { eprintln!("splice: artwork cache hit {url} {} bytes", bytes.len()); }
                    if let Some((image, artwork)) = make_artwork(&bytes) {
                        if debug { eprintln!("splice: artwork image size {:?}", image.size()); }
                        objects.artwork_image = Some(image);
                        objects.artwork = Some(artwork);
                    } else {
                        // Undecodable bytes: remember the attempt so every sync doesn't retry.
                        objects.artwork_attempted = Some(url.clone());
                        if debug { eprintln!("splice: artwork NSImage decode failed for {url}"); }
                    }
                } else if objects.artwork_attempted.as_deref() != Some(url.as_str()) {
                    if debug { eprintln!("splice: artwork cache miss {url}, fetching"); }
                    objects.artwork_attempted = Some(url.clone());
                    let handle = HANDLE.lock().unwrap_or_else(|e| e.into_inner()).clone();
                    std::thread::spawn(move || {
                        match crate::api::bytes(&url) {
                            Ok(bytes) => {
                                if debug { eprintln!("splice: artwork fetched {url} {} bytes", bytes.len()); }
                                crate::cache::image_put(&url, &bytes);
                                if let Some(h) = handle {
                                    h.update(|s, _| crate::now_playing::sync(s));
                                }
                            }
                            Err(e) => if debug { eprintln!("splice: artwork fetch failed {url}: {e}"); },
                        }
                    });
                }
            }
            p.artwork_ready = objects.artwork.is_some();
        });
    }

    pub fn clear_artwork() {
        OBJECTS.with(|o| {
            let mut objects = o.borrow_mut();
            objects.artwork_url = None;
            objects.artwork_attempted = None;
            objects.artwork_image = None;
            objects.artwork = None;
        });
    }

    // ── Publishing Now Playing info ──────────────────────────────────────────────────────

    pub fn publish(p: Option<&Presentation>) {
        if let Some(p) = p {
            set_commands(p);
            let center = unsafe { MPNowPlayingInfoCenter::defaultCenter() };

            let rate = p.rate();
            // SAFETY: the MediaPlayer key constants are immutable framework NSStrings.
            let (strs, nums) = unsafe {
                // Strings (all copied into the dictionary).
                let mut strs: Vec<(&'static NSString, Retained<NSString>)> = Vec::new();
                strs.push((MPMediaItemPropertyTitle, NSString::from_str(&p.title)));
                if !p.artist.is_empty() {
                    strs.push((MPMediaItemPropertyArtist, NSString::from_str(&p.artist)));
                }
                if !p.album.is_empty() {
                    strs.push((MPMediaItemPropertyAlbumTitle, NSString::from_str(&p.album)));
                }

                // Numbers.
                let mut nums: Vec<(&'static NSString, Retained<NSNumber>)> = Vec::new();
                if p.duration > 0.0 {
                    nums.push((MPMediaItemPropertyPlaybackDuration, NSNumber::new_f64(p.duration)));
                }
                nums.push((MPNowPlayingInfoPropertyElapsedPlaybackTime, NSNumber::new_f64(p.elapsed)));
                nums.push((MPNowPlayingInfoPropertyPlaybackRate, NSNumber::new_f64(rate)));
                nums.push((MPNowPlayingInfoPropertyDefaultPlaybackRate, NSNumber::new_f64(1.0)));
                // Video media type: `MPMediaTypeMovie` / `MPMediaTypeTVShow` and the modern
                // `MPNowPlayingInfoPropertyMediaType` = Video.
                let media_type = if p.is_episode { MPMediaType::TVShow } else { MPMediaType::Movie };
                nums.push((MPMediaItemPropertyMediaType, NSNumber::new_u64(media_type.bits() as u64)));
                nums.push((MPNowPlayingInfoPropertyMediaType, NSNumber::new_u64(2)));
                if let Some(season) = p.season {
                    nums.push((objc2_media_player::MPMediaItemPropertyDiscNumber, NSNumber::new_u64(season)));
                }
                if let Some(number) = p.number {
                    nums.push((objc2_media_player::MPMediaItemPropertyAlbumTrackNumber, NSNumber::new_u64(number)));
                }
                if p.queue_len > 0 && let Some(index) = p.queue_index {
                    nums.push((MPNowPlayingInfoPropertyPlaybackQueueIndex, NSNumber::new_u64(index as u64)));
                    nums.push((MPNowPlayingInfoPropertyPlaybackQueueCount, NSNumber::new_u64(p.queue_len as u64)));
                }
                (strs, nums)
            };

            let artwork = OBJECTS.with(|o| o.borrow().artwork.clone());

            let mut keys: Vec<&NSString> = Vec::new();
            let mut values: Vec<&AnyObject> = Vec::new();
            for (k, v) in &strs {
                keys.push(*k);
                let v: &AnyObject = v;
                values.push(v);
            }
            for (k, v) in &nums {
                keys.push(*k);
                let v: &AnyObject = v;
                values.push(v);
            }
            if let Some(art) = &artwork {
                keys.push(unsafe { MPMediaItemPropertyArtwork });
                let v: &AnyObject = art;
                values.push(v);
            }
            let info = NSDictionary::<NSString, AnyObject>::from_slices(&keys, &values);
            let state = if p.can_play() {
                MPNowPlayingPlaybackState::Playing
            } else if p.error {
                MPNowPlayingPlaybackState::Stopped
            } else {
                MPNowPlayingPlaybackState::Paused
            };
            // SAFETY: main-thread MediaPlayer calls; `info` is a complete property dictionary.
            unsafe {
                center.setNowPlayingInfo(Some(&info));
                center.setPlaybackState(state);
            }
            if crate::api::env_os("SPLICE_DEBUG").is_some() {
                eprintln!(
                    "splice: now playing title={:?} artist={:?} album={:?} elapsed={:.1}/{:.1} rate={:.2} state={:?} prev={} next={} artwork={}",
                    p.title, p.artist, p.album, p.elapsed, p.duration, rate, state,
                    p.has_prev, p.has_next, artwork.is_some(),
                );
            }
        } else {
            // SAFETY: main-thread MediaPlayer calls.
            unsafe {
                let center = MPNowPlayingInfoCenter::defaultCenter();
                center.setNowPlayingInfo(None);
                center.setPlaybackState(MPNowPlayingPlaybackState::Stopped);
                let commands = MPRemoteCommandCenter::sharedCommandCenter();
                disable_all(&commands);
            }
        }
    }
}


// ── Windows backend: SMTC Now Playing / media keys + Rune keep-awake ───────────────────

#[cfg(target_os = "windows")]
mod win {
    use super::Presentation;
    use std::sync::Mutex;
    use windows::core::{HSTRING, factory};
    use windows::Foundation::{TimeSpan, TypedEventHandler};
    use windows::Media::{
        MediaPlaybackStatus, MediaPlaybackType, PlaybackPositionChangeRequestedEventArgs,
        SystemMediaTransportControls, SystemMediaTransportControlsButton,
        SystemMediaTransportControlsButtonPressedEventArgs,
        SystemMediaTransportControlsTimelineProperties,
    };
    use windows::Storage::Streams::{InMemoryRandomAccessStream, RandomAccessStreamReference};
    use windows::Win32::System::WinRT::ISystemMediaTransportControlsInterop;

    static HANDLE: Mutex<Option<rune::AppHandle<crate::State>>> = Mutex::new(None);

    pub fn init(handle: rune::AppHandle<crate::State>) {
        *HANDLE.lock().unwrap_or_else(|e| e.into_inner()) = Some(handle);
    }

    // ── Display-sleep hold (Rune's tested SetThreadExecutionState worker) ──────────────

    static WAKE: Mutex<Option<rune::KeepAwakeGuard>> = Mutex::new(None);

    pub fn set_wake(desired: bool) -> bool {
        let mut held = WAKE.lock().unwrap_or_else(|e| e.into_inner());
        if desired {
            if held.is_none() {
                match rune::KeepAwakeGuard::display("Splice is playing video") {
                    Ok(guard) => *held = Some(guard),
                    Err(e) => eprintln!("splice: keep awake unavailable: {e}"),
                }
            }
            held.as_ref().is_some_and(|g| g.is_active())
        } else {
            *held = None; // dropping the guard releases the hold
            false
        }
    }

    // ── Artwork from the app's already-cached image ────────────────────────────────────

    struct Artwork {
        url: Option<String>,
        attempted: Option<String>,
        reference: Option<RandomAccessStreamReference>,
        stream: Option<InMemoryRandomAccessStream>,
    }

    static ARTWORK: Mutex<Artwork> = Mutex::new(Artwork {
        url: None,
        attempted: None,
        reference: None,
        stream: None,
    });

    fn cached_bytes(url: &str) -> Option<Vec<u8>> {
        crate::cache::image_get(url).or_else(|| crate::downloads::art_get(url))
    }

    fn make_reference(bytes: &[u8]) -> Option<(RandomAccessStreamReference, InMemoryRandomAccessStream)> {
        let stream = InMemoryRandomAccessStream::new().ok()?;
        let writer = windows::Storage::Streams::DataWriter::CreateDataWriter(&stream).ok()?;
        writer.WriteBytes(bytes).ok()?;
        writer.StoreAsync().ok()?.join().ok()?;
        let _ = writer.DetachStream();
        stream.Seek(0).ok()?;
        let reference = RandomAccessStreamReference::CreateFromStream(&stream).ok()?;
        Some((reference, stream))
    }

    /// Loads the current item's artwork from the image cache (or asks the network for it once)
    /// and records whether it is ready, so its arrival republishes the SMTC metadata.
    pub fn prepare_artwork(pres: &mut Option<Presentation>) {
        let Some(p) = pres.as_mut() else { return };
        let Some(url) = p.artwork_url.clone() else {
            clear_artwork();
            p.artwork_ready = false;
            return;
        };
        let mut art = ARTWORK.lock().unwrap_or_else(|e| e.into_inner());
        if art.url.as_deref() != Some(url.as_str()) {
            art.url = Some(url.clone());
            art.attempted = None;
            art.reference = None;
            art.stream = None;
        }
        if art.reference.is_none() {
            let debug = crate::api::env_os("SPLICE_DEBUG").is_some();
            if let Some(bytes) = cached_bytes(&url) {
                if debug { eprintln!("splice: artwork cache hit {url} {} bytes", bytes.len()); }
                match make_reference(&bytes) {
                    Some((reference, stream)) => {
                        art.reference = Some(reference);
                        art.stream = Some(stream);
                    }
                    None => {
                        art.attempted = Some(url.clone());
                        if debug { eprintln!("splice: artwork stream creation failed for {url}"); }
                    }
                }
            } else if art.attempted.as_deref() != Some(url.as_str()) {
                art.attempted = Some(url.clone());
                if debug { eprintln!("splice: artwork cache miss {url}, fetching"); }
                let handle = HANDLE.lock().unwrap_or_else(|e| e.into_inner()).clone();
                let fetch_url = url.clone();
                std::thread::spawn(move || {
                    match crate::api::bytes(&fetch_url) {
                        Ok(bytes) => {
                            if debug { eprintln!("splice: artwork fetched {fetch_url} {} bytes", bytes.len()); }
                            crate::cache::image_put(&fetch_url, &bytes);
                            if let Some(h) = handle {
                                h.update(|s, _| crate::now_playing::sync(s));
                            }
                        }
                        Err(e) => if debug { eprintln!("splice: artwork fetch failed {fetch_url}: {e}"); },
                    }
                });
            }
        }
        p.artwork_ready = art.reference.is_some();
    }

    pub fn clear_artwork() {
        let mut art = ARTWORK.lock().unwrap_or_else(|e| e.into_inner());
        art.url = None;
        art.attempted = None;
        art.reference = None;
        art.stream = None;
    }

    // ── SMTC instance (created lazily once the window exists) ───────────────────────────

    struct Objects {
        smtc: Option<SystemMediaTransportControls>,
    }

    static OBJECTS: Mutex<Objects> = Mutex::new(Objects { smtc: None });

    /// Finds this process's visible top-level window (Splice has one).
    fn app_hwnd() -> Option<*mut std::ffi::c_void> {
        use windows_sys::Win32::Foundation::{HWND, LPARAM};
        use windows_sys::core::BOOL;
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            EnumWindows, GetWindowThreadProcessId, IsWindowVisible,
        };
        unsafe extern "system" fn find(hwnd: HWND, lparam: LPARAM) -> BOOL {
            // SAFETY: `lparam` is the `(pid, hwnd)` pair passed by `app_hwnd`.
            let state = unsafe { &mut *(lparam as *mut (u32, *mut std::ffi::c_void)) };
            if unsafe { IsWindowVisible(hwnd) } == 0 { return 1; }
            let mut pid = 0u32;
            unsafe { GetWindowThreadProcessId(hwnd, &mut pid) };
            if pid == state.0 {
                state.1 = hwnd;
                return 0; // stop enumeration
            }
            1
        }
        let mut state: (u32, *mut std::ffi::c_void) = (std::process::id(), std::ptr::null_mut());
        // SAFETY: `find` only writes through the valid pointer for the duration of the call.
        unsafe { EnumWindows(Some(find), (&mut state as *mut (u32, *mut std::ffi::c_void)) as isize) };
        (!state.1.is_null()).then_some(state.1)
    }

    fn dispatch(name: &'static str, value: f64) {
        let handle = HANDLE.lock().unwrap_or_else(|e| e.into_inner()).clone();
        let Some(handle) = handle else { return };
        handle.update(move |s, tx| {
            if crate::api::env_os("SPLICE_DEBUG").is_some() {
                eprintln!("splice: remote command {} {:.1}", name, value);
            }
            super::handle_remote(s, &name, value, tx);
        });
    }

    fn ensure_smtc(objects: &mut Objects) -> Option<SystemMediaTransportControls> {
        if let Some(smtc) = &objects.smtc { return Some(smtc.clone()); }
        let hwnd = app_hwnd()?;
        let interop: ISystemMediaTransportControlsInterop =
            factory::<SystemMediaTransportControls, ISystemMediaTransportControlsInterop>().ok()?;
        let window = windows::Win32::Foundation::HWND(hwnd);
        // SAFETY: `window` is a live top-level window of this process.
        let smtc: SystemMediaTransportControls = unsafe { interop.GetForWindow(window) }.ok()?;

        let buttons = TypedEventHandler::<
            SystemMediaTransportControls,
            SystemMediaTransportControlsButtonPressedEventArgs,
        >::new(|_sender, args| {
            if let Ok(args) = args.ok()
                && let Ok(button) = args.Button()
            {
                let name = if button == SystemMediaTransportControlsButton::Play {
                    Some("play")
                } else if button == SystemMediaTransportControlsButton::Pause {
                    Some("pause")
                } else if button == SystemMediaTransportControlsButton::Stop {
                    Some("toggleplaypause")
                } else if button == SystemMediaTransportControlsButton::FastForward {
                    Some("skipforward")
                } else if button == SystemMediaTransportControlsButton::Rewind {
                    Some("skipbackward")
                } else if button == SystemMediaTransportControlsButton::Next {
                    Some("nexttrack")
                } else if button == SystemMediaTransportControlsButton::Previous {
                    Some("previoustrack")
                } else {
                    None
                };
                if let Some(name) = name { dispatch(name, 0.0); }
            }
            Ok(())
        });
        let seek = TypedEventHandler::<
            SystemMediaTransportControls,
            PlaybackPositionChangeRequestedEventArgs,
        >::new(|_sender, args| {
            if let Ok(args) = args.ok()
                && let Ok(pos) = args.RequestedPlaybackPosition()
            {
                dispatch("changeposition", pos.Duration as f64 / 10_000_000.0);
            }
            Ok(())
        });
        let _ = smtc.ButtonPressed(&buttons);
        let _ = smtc.PlaybackPositionChangeRequested(&seek);
        objects.smtc = Some(smtc.clone());
        Some(smtc)
    }

    fn ticks(secs: f64) -> TimeSpan {
        TimeSpan { Duration: (secs.max(0.0) * 10_000_000.0) as i64 }
    }

    fn publish_inner(
        objects: &mut Objects,
        p: &Presentation,
        art: Option<&RandomAccessStreamReference>,
    ) -> Option<()> {
        let smtc = ensure_smtc(objects)?;
        let _ = smtc.SetIsEnabled(true);
        let status = if p.error {
            MediaPlaybackStatus::Stopped
        } else if p.can_play() {
            MediaPlaybackStatus::Playing
        } else {
            MediaPlaybackStatus::Paused
        };
        let _ = smtc.SetPlaybackStatus(status);
        let _ = smtc.SetIsPlayEnabled(true);
        let _ = smtc.SetIsPauseEnabled(true);
        let _ = smtc.SetIsNextEnabled(p.has_next);
        let _ = smtc.SetIsPreviousEnabled(p.has_prev);
        let _ = smtc.SetIsStopEnabled(false);
        let _ = smtc.SetIsFastForwardEnabled(true);
        let _ = smtc.SetIsRewindEnabled(true);
        let _ = smtc.SetPlaybackRate(if p.can_play() { p.rate() } else { 0.0 });

        if let Ok(updater) = smtc.DisplayUpdater() {
            let _ = updater.ClearAll();
            let _ = updater.SetType(MediaPlaybackType::Video);
            if let Ok(props) = updater.VideoProperties() {
                let _ = props.SetTitle(&HSTRING::from(p.title.as_str()));
                if !p.artist.is_empty() {
                    let _ = props.SetSubtitle(&HSTRING::from(p.artist.as_str()));
                }
            }
            if let Some(art) = art {
                let _ = updater.SetThumbnail(art);
            }
            let _ = updater.Update();
        }

        if let Ok(timeline) = SystemMediaTransportControlsTimelineProperties::new() {
            let total = p.duration.max(0.0);
            let _ = timeline.SetStartTime(TimeSpan { Duration: 0 });
            let _ = timeline.SetEndTime(ticks(total));
            let _ = timeline.SetMinSeekTime(TimeSpan { Duration: 0 });
            let _ = timeline.SetMaxSeekTime(ticks(total));
            let _ = timeline.SetPosition(ticks(p.elapsed));
            let _ = smtc.UpdateTimelineProperties(&timeline);
        }
        Some(())
    }

    pub fn publish(p: Option<&Presentation>) {
        let mut objects = OBJECTS.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(p) = p {
            let art = ARTWORK.lock().unwrap_or_else(|e| e.into_inner()).reference.clone();
            if publish_inner(&mut objects, p, art.as_ref()).is_none() {
                if crate::api::env_os("SPLICE_DEBUG").is_some() {
                    eprintln!("splice: SMTC unavailable (no window or WinRT failure)");
                }
            }
        } else if let Some(smtc) = objects.smtc.as_ref() {
            let _ = smtc.SetPlaybackStatus(MediaPlaybackStatus::Closed);
            if let Ok(updater) = smtc.DisplayUpdater() {
                let _ = updater.ClearAll();
                let _ = updater.Update();
            }
            let _ = smtc.SetIsEnabled(false);
        }
    }

    pub fn close_only() {
        let objects = OBJECTS.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(smtc) = objects.smtc.as_ref() {
            let _ = smtc.SetPlaybackStatus(MediaPlaybackStatus::Closed);
            let _ = smtc.SetIsEnabled(false);
        }
    }
}
