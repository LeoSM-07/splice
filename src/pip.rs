//! Picture in Picture (desktop macOS system PiP and browser native PiP).
//!
//! Desktop uses AVKit's `AVPictureInPictureController` with an `AVSampleBufferDisplayLayer`
//! content source (macOS 12+), fed the SDR `CVPixelBuffer`s the mpv render thread already
//! produces. While PiP is on, mpv is asked to tone-map HDR sources into 8-bit BGRA so the layer
//! gets a format it supports; normal playback returns to the HDR path when PiP ends. The web
//! edition calls the browser's `requestPictureInPicture` on its `<video>` element.
//!
//! Available wherever the platform supports it: macOS and the web. Unsupported platforms hide
//! the player control. The player screen is hidden while system PiP is showing (`Playing::pip`),
//! leaving the library usable underneath; restoring returns to the player and closing stops
//! playback.

use crate::State;
use rune::Tx;

/// Whether Picture in Picture is supported on this platform.
pub fn supported() -> bool { cfg!(any(target_os = "macos", target_arch = "wasm32")) }

/// What the system PiP controller's delegates report. The clock doesn't use it: the player's
/// snapshots are too old for that, so it follows mpv directly (see `pip_macos`).
#[cfg(target_os = "macos")]
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Info {
    /// Position when PiP opens; not kept current afterwards.
    pub time: f64,
    pub duration: f64,
    pub paused: bool,
    /// Where a seek in progress is heading.
    pub seek: Option<f64>,
    pub loaded: bool,
    /// Video display dimensions, used to size the PiP host layer.
    pub width: u32,
    pub height: u32,
}

#[cfg(target_os = "macos")]
fn info(s: &State) -> Option<Info> {
    let p = s.playing.as_ref()?;
    Some(Info {
        time: p.snap.time.max(0.0),
        duration: p.snap.duration.max(0.0),
        paused: p.snap.paused,
        seek: p.seeking(),
        loaded: p.snap.loaded && p.player.is_some(),
        width: 0,
        height: 0,
    })
}

/// The app handle used by the macOS PiP delegate callbacks to reach `State` on the UI thread.
#[cfg(target_os = "macos")]
static HANDLE: std::sync::Mutex<Option<rune::AppHandle<State>>> = std::sync::Mutex::new(None);

/// Installs the platform hook called by AVKit's delegate (macOS) or the browser's PiP events
/// (web). Safe to call once at startup, like `now_playing::init`.
pub fn init(handle: rune::AppHandle<State>) {
    #[cfg(target_os = "macos")]
    {
        *HANDLE.lock().unwrap_or_else(|e| e.into_inner()) = Some(handle);
    }
    #[cfg(target_arch = "wasm32")]
    { web::init(handle); }
    #[cfg(not(any(target_os = "macos", target_arch = "wasm32")))]
    let _ = handle;
}

/// Runs a state update on the Rune UI thread from a system PiP callback (macOS).
#[cfg(target_os = "macos")]
pub(crate) fn with_state(f: impl FnOnce(&mut State, &mut Tx) + Send + 'static) {
    let handle = HANDLE.lock().unwrap_or_else(|e| e.into_inner()).clone();
    if let Some(h) = handle { h.update(f); }
}

/// Toggles Picture in Picture: enters system PiP from the player, or leaves it back to the
/// full player when already in PiP.
pub fn toggle(s: &mut State, tx: &mut Tx) {
    if !supported() { return; }
    if s.playing.is_none() { return; }
    if s.playing.as_ref().is_some_and(|p| p.pip) {
        #[cfg(target_arch = "wasm32")]
        let id = s.playing.as_ref().and_then(|p| p.player.as_ref()).map(|w| w.id.clone());
        if let Some(p) = s.playing.as_mut() { p.pip = false; }
        #[cfg(target_os = "macos")]
        crate::pip_macos::stop();
        #[cfg(target_arch = "wasm32")]
        if let Some(id) = id { web::exit(&id); }
        request_redraw(s);
        tx.animated();
        return;
    }
    #[cfg(target_os = "macos")]
    {
        let Some(mut i) = info(s) else { return };
        // Prefer mpv's live clock over the last 200 ms snapshot for the PiP timeline origin.
        if let Some(m) = s.playing.as_ref().and_then(|p| p.player.as_ref()) {
            if let Some(t) = m.get("time-pos").and_then(|v| v.parse::<f64>().ok()).filter(|v| v.is_finite() && *v >= 0.0) {
                i.time = t;
            }
            if let Some(d) = m.get("duration").and_then(|v| v.parse::<f64>().ok()).filter(|v| v.is_finite() && *v > 0.0) {
                i.duration = d;
            }
            if let Some(w) = m.get("dwidth").and_then(|v| v.parse::<f64>().ok()).filter(|v| v.is_finite() && *v > 0.0) {
                i.width = w as u32;
            }
            if let Some(h) = m.get("dheight").and_then(|v| v.parse::<f64>().ok()).filter(|v| v.is_finite() && *v > 0.0) {
                i.height = h as u32;
            }
        }
        match crate::pip_macos::start(i) {
            Ok(()) => request_redraw(s),
            Err(e) => eprintln!("splice: picture in picture: {e}"),
        }
    }
    #[cfg(target_arch = "wasm32")]
    {
        if let Some(id) = s.playing.as_ref().and_then(|p| p.player.as_ref()).map(|w| w.id.clone()) {
            web::enter(&id);
        }
    }
    #[cfg(not(any(target_os = "macos", target_arch = "wasm32")))]
    { let _ = tx; }
}

/// Pushes the current player state to the platform PiP backend (paused flag, duration, seek
/// target). Called from the player's tick and event handling; cheap and harmless if PiP is off.
pub fn state_changed(s: &State) {
    #[cfg(target_os = "macos")]
    if let Some(i) = info(s) {
        crate::pip_macos::sync(i);
    }
    #[cfg(not(target_os = "macos"))]
    let _ = s;
}

/// Called by the player's tick: syncs playback state and stops a stray system PiP session if the
/// player went away while it was still around.
pub fn tick(s: &mut State, tx: &mut Tx) -> bool {
    #[cfg(target_os = "macos")]
    if let Some(i) = info(s) {
        crate::pip_macos::sync(i);
    }
    if s.playing.is_none() && backend_busy() {
        shutdown();
        tx.animated();
        return true;
    }
    let _ = (s, tx);
    false
}

fn backend_busy() -> bool {
    #[cfg(target_os = "macos")]
    { return crate::pip_macos::active(); }
    #[cfg(not(target_os = "macos"))]
    { false }
}

fn request_redraw(s: &State) {
    #[cfg(target_os = "macos")]
    if let Some(m) = s.playing.as_ref().and_then(|p| p.player.as_ref()) {
        m.request_redraw();
    }
    #[cfg(not(target_os = "macos"))]
    let _ = s;
}

/// Tears down any active system PiP session without touching playback state (called when
/// playback stops or the app quits).
pub fn shutdown() {
    #[cfg(target_os = "macos")]
    crate::pip_macos::stop();
}

// ── macOS PiP callbacks called from the AVKit delegate in `pip_macos.rs` ─────────────────

/// The PiP controller actually started showing the window: hide the player chrome and let the
/// library underneath be used.
#[cfg(target_os = "macos")]
pub(crate) fn on_started() {
    with_state(|s, tx| {
        if let Some(p) = s.playing.as_mut() { p.pip = true; }
        tx.animated();
    });
}

/// PiP could not start: stay on the player and make sure no session is left around.
#[cfg(target_os = "macos")]
pub(crate) fn on_failed(message: &str) {
    eprintln!("splice: picture in picture failed: {message}");
    with_state(|s, tx| {
        if let Some(p) = s.playing.as_mut() { p.pip = false; }
        tx.animated();
    });
}

/// The system asked us to restore the player UI (the PiP window's restore button).
#[cfg(target_os = "macos")]
pub(crate) fn on_restore() {
    with_state(|s, tx| {
        if let Some(p) = s.playing.as_mut() { p.pip = false; }
        if let Some(m) = s.playing.as_ref().and_then(|p| p.player.as_ref()) {
            m.request_redraw();
        }
        tx.animated();
    });
}

/// The user closed the PiP window with its close button: stop playback and return to browsing.
#[cfg(target_os = "macos")]
pub(crate) fn on_closed() {
    with_state(|s, tx| {
        crate::playback::stop(s, Some(tx));
    });
}

/// The PiP play/pause button was pressed.
#[cfg(target_os = "macos")]
pub(crate) fn on_set_playing(playing: bool) {
    with_state(move |s, tx| {
        let Some(p) = s.playing.as_ref() else { return };
        if p.snap.paused == playing { crate::playback::toggle_pause(s); }
        state_changed(s);
        tx.animated();
    });
}

/// The PiP skip buttons were pressed. A relative seek, so that quick presses add up.
#[cfg(target_os = "macos")]
pub(crate) fn on_skip(secs: f64) {
    with_state(move |s, tx| {
        if s.playing.is_none() { return; }
        crate::playback::seek_by(s, secs);
        state_changed(s);
        tx.animated();
    });
}

// ── Web backend: the browser's native PiP on the detached <video> ─────────────────────────

#[cfg(target_arch = "wasm32")]
mod web {
    use crate::State;
    use wasm_bindgen::JsCast;

    #[wasm_bindgen::prelude::wasm_bindgen(module = "/src/playback_web.js")]
    extern "C" {
        #[wasm_bindgen::prelude::wasm_bindgen(js_name = pipSetHook)]
        fn js_set_hook(callback: &wasm_bindgen::JsValue);
        #[wasm_bindgen::prelude::wasm_bindgen(js_name = videoCommand)]
        fn js_command(id: &str, name: &str, value: &str) -> String;
    }

    pub fn init(handle: rune::AppHandle<State>) {
        let cb = wasm_bindgen::closure::Closure::<dyn FnMut(String, bool)>::new(move |id: String, active: bool| {
            let h = handle.clone();
            h.update(move |s, tx| {
                let mut pause = false;
                let mut changed = false;
                if let Some(p) = s.playing.as_mut()
                    && p.player.as_ref().is_some_and(|w| w.id == id)
                {
                    if active && !p.pip {
                        p.pip = true;
                        changed = true;
                    } else if !active && p.pip {
                        // The user closed the browser's PiP window: return to the player, paused.
                        p.pip = false;
                        pause = !p.snap.paused;
                        changed = true;
                    }
                }
                if pause { crate::playback::toggle_pause(s); }
                if changed { tx.animated(); }
            });
        });
        js_set_hook(cb.as_ref().unchecked_ref());
        cb.forget();
    }

    pub fn enter(id: &str) {
        let err = js_command(id, "pip", "1");
        if !err.is_empty() { eprintln!("splice: picture in picture: {err}"); }
    }

    pub fn exit(id: &str) {
        let _ = js_command(id, "pip", "0");
    }
}
