//! Labs: Picture in Picture (desktop macOS system PiP and browser native PiP).
//!
//! Desktop uses AVKit's `AVPictureInPictureController` with an `AVSampleBufferDisplayLayer`
//! content source (macOS 12+), fed the SDR `CVPixelBuffer`s the mpv render thread already
//! produces. While PiP is on, mpv is asked to tone-map HDR sources into 8-bit BGRA so the layer
//! gets a format it supports; normal playback returns to the HDR path when PiP ends. The web
//! edition calls the browser's `requestPictureInPicture` on its `<video>` element.
//!
//! Everything here is inert unless the [`Lab::PictureInPicture`](crate::labs::Lab::PictureInPicture)
//! lab is enabled: no AVKit objects are created and no controls are shown while it is off. The
//! player screen is hidden while system PiP is showing (`Playing::pip`), leaving the library
//! usable underneath; restoring returns to the player and closing stops playback.

use crate::labs::{self, Lab};
use crate::State;
use rune::Tx;

#[cfg(target_os = "macos")]
use std::cell::RefCell;

/// Whether the Picture in Picture lab is enabled on this install.
pub fn enabled(s: &State) -> bool { labs::enabled(s, Lab::PictureInPicture) }

/// Playback snapshot the system PiP controller's delegates and timebase work from.
#[derive(Clone, Copy, Debug, Default)]
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(crate) struct Info {
    pub time: f64,
    pub duration: f64,
    pub paused: bool,
    pub speed: f64,
    pub loaded: bool,
    pub buffering: bool,
}

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn info(s: &State) -> Option<Info> {
    let p = s.playing.as_ref()?;
    Some(Info {
        time: p.snap.time.max(0.0),
        duration: p.snap.duration.max(0.0),
        paused: p.snap.paused,
        speed: if p.snap.speed.is_finite() && p.snap.speed > 0.0 { p.snap.speed } else { 1.0 },
        loaded: p.snap.loaded && p.player.is_some(),
        buffering: p.snap.buffering,
    })
}

// The tiny 1×1 native-view host that keeps the AVSampleBufferDisplayLayer in the window
// hierarchy (macOS only). Created lazily on the UI thread and kept alive for the app's life.
#[cfg(target_os = "macos")]
thread_local! {
    static HOST: RefCell<Option<rune::NativeView>> = const { RefCell::new(None) };
}

#[cfg(target_os = "macos")]
fn host_slot() -> rune::NativeView {
    HOST.with(|h| {
        let mut h = h.borrow_mut();
        h.get_or_insert_with(rune::NativeView::new).clone()
    })
}

/// The invisible host element. Mounted in the view root while the lab is on and something is
/// playing, so it stays in the window hierarchy even while the player screen is hidden in PiP.
#[cfg(target_os = "macos")]
pub fn host_el() -> rune::El {
    let slot = host_slot();
    rune::el().key("pip/host").size(1.0, 1.0).pin(Some(0.0), None, None, Some(0.0))
        .inert().native_view(&slot)
}

/// The host container's `NSView` pointer, when Rune has attached it to the window.
#[cfg(target_os = "macos")]
pub(crate) fn host_view_ptr() -> Option<*mut std::ffi::c_void> {
    use rune::raw_window_handle::{HasWindowHandle, RawWindowHandle};
    HOST.with(|h| {
        let b = h.borrow();
        let slot = b.as_ref()?;
        if !slot.in_window() { return None; }
        let handle = slot.window_handle().ok()?;
        match handle.as_raw() {
            RawWindowHandle::AppKit(ak) => Some(ak.ns_view.as_ptr()),
            _ => None,
        }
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
    if !enabled(s) { return; }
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

/// Pushes the current player state to the platform PiP backend (timebase, paused flag, time
/// range). Called from the player's tick and event handling; cheap and harmless if PiP is off.
pub fn state_changed(s: &State) {
    #[cfg(target_os = "macos")]
    if enabled(s) && let Some(i) = info(s) {
        crate::pip_macos::sync(i);
    }
    #[cfg(not(target_os = "macos"))]
    let _ = s;
}

/// Called by the player's tick: syncs playback state and turns PiP off if the lab was disabled
/// or the player went away while a PiP session was still around.
pub fn tick(s: &mut State, tx: &mut Tx) -> bool {
    #[cfg(target_os = "macos")]
    if enabled(s) && let Some(i) = info(s) {
        crate::pip_macos::sync(i);
    }
    let active = s.playing.as_ref().is_some_and(|p| p.pip) || backend_busy();
    let mut changed = false;
    if !enabled(s) && active {
        #[cfg(target_arch = "wasm32")]
        let id = s.playing.as_ref().and_then(|p| p.player.as_ref()).map(|w| w.id.clone());
        if let Some(p) = s.playing.as_mut() { p.pip = false; }
        #[cfg(target_os = "macos")]
        crate::pip_macos::stop();
        #[cfg(target_arch = "wasm32")]
        if let Some(id) = id { web::exit(&id); }
        request_redraw(s);
        tx.animated();
        changed = true;
    }
    changed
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

/// The Labs toggle was switched off: leave PiP back to the player if it was showing.
pub fn on_lab_disabled(s: &mut State) {
    let active = s.playing.as_ref().is_some_and(|p| p.pip) || backend_busy();
    if !active { return; }
    #[cfg(target_arch = "wasm32")]
    let id = s.playing.as_ref().and_then(|p| p.player.as_ref()).map(|w| w.id.clone());
    if let Some(p) = s.playing.as_mut() { p.pip = false; }
    #[cfg(target_os = "macos")]
    crate::pip_macos::stop();
    #[cfg(target_arch = "wasm32")]
    if let Some(id) = id { web::exit(&id); }
    request_redraw(s);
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

/// The PiP skip buttons were pressed: seek to the absolute position the delegate computed.
#[cfg(target_os = "macos")]
pub(crate) fn on_seek_to(target: f64) {
    with_state(move |s, tx| {
        if s.playing.is_none() { return; }
        crate::playback::seek_to(s, target);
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
                if !crate::pip::enabled(s) { return; }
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
