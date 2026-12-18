//! Update checks on the web and iOS. The desktop updater verifies signed GitHub release archives
//! and swaps a macOS bundle; a page is updated by reloading it onto the new deployment, and an
//! App Store build by the store.
//!
//! On the web, `update_web.js` notices a new deployed build (via `/version.json` and a new
//! service worker), and this module turns that into either a quiet reload when the app is idle or
//! the same persistent "Splice X is ready" toast the desktop updater uses. A page is never
//! reloaded while something is playing or a settings form has unsaved input.

use crate::State;
use rune::Tx;
#[cfg(target_arch = "wasm32")]
use rune::WakeKey;
#[cfg(target_arch = "wasm32")]
use std::time::Duration;

#[cfg(target_arch = "wasm32")]
#[wasm_bindgen::prelude::wasm_bindgen(module = "/src/update_web.js")]
extern "C" {
    #[wasm_bindgen::prelude::wasm_bindgen(js_name = updateReady)]
    fn js_update_ready() -> String;
    #[wasm_bindgen::prelude::wasm_bindgen(js_name = updateReload)]
    fn js_update_reload();
    #[wasm_bindgen::prelude::wasm_bindgen(js_name = updateDismiss)]
    fn js_update_dismiss(build: &str);
    #[wasm_bindgen::prelude::wasm_bindgen(js_name = updateHidden)]
    fn js_update_hidden() -> bool;
}

#[derive(Clone, Debug, Default)]
pub enum Check {
    #[default]
    Idle,
}

#[derive(Default)]
pub struct Updates {
    pub state: Check,
    pub automatic: bool,
    pub auto_note: Option<String>,
    pub dismissed: bool,
    pub restart_note: Option<String>,
    /// The new build a quiet reload already happened for (or that was dismissed), so it is only
    /// acted on once per open page.
    #[cfg(target_arch = "wasm32")]
    resolved_build: Option<String>,
    /// The new build whose update toast was shown while busy.
    #[cfg(target_arch = "wasm32")]
    shown_build: Option<String>,
    /// A reload was requested; stop acting until the page unloads.
    #[cfg(target_arch = "wasm32")]
    reloading: bool,
}

impl Updates {
    pub fn load() -> Self { Self::default() }

    /// The second line of the palette's "Check for Updates…" row.
    pub fn info(&self) -> String {
        if cfg!(target_os = "ios") { "Not available on iOS".into() } else { "Not available on the web".into() }
    }
}

pub fn enabled() -> bool { false }

pub fn check(_s: &mut State, _tx: &mut Tx) {}
#[cfg(not(target_arch = "wasm32"))]
#[allow(dead_code)]
pub fn install(_s: &mut State, _tx: &mut Tx) {}
#[cfg(target_arch = "wasm32")]
pub fn install(s: &mut State, tx: &mut Tx) {
    if s.updates.reloading { return; }
    s.updates.reloading = true;
    s.updates.restart_note = None;
    js_update_reload();
    tx.animated();
}
pub fn auto_launch(_s: &mut State, _tx: &mut Tx) {}
#[allow(dead_code)]
pub fn apply_staged_on_launch() {}
#[allow(dead_code)]
pub fn set_automatic(_s: &mut State, _on: bool) {}

/// Called from the update toast's dismiss button on the web: remember the dismissal for this
/// build so the next tick does not bring the notice back (until a newer release).
#[cfg(target_arch = "wasm32")]
pub fn dismiss_web(s: &mut State) {
    if let Some(build) = s.updates.shown_build.clone() {
        js_update_dismiss(&build);
        s.updates.resolved_build = Some(build);
    }
}

/// Whether a reload would interrupt something the person would rather keep: playback, a settings
/// (including server-admin) form with unsaved input, or an edit/confirm in flight.
#[cfg(target_arch = "wasm32")]
fn busy(s: &State) -> bool {
    use crate::Screen;
    if s.playing.is_some() { return true; }
    if !matches!(s.screen, Screen::Main | Screen::Settings) { return true; }
    if s.busy || s.adding || s.adding_server { return true; }
    if s.servers.busy { return true; }
    if !s.admin.busy.is_empty() { return true; }
    if s.settings.confirm_forget_all || s.admin.confirm.is_some()
        || s.servers.confirm_remove.is_some() || s.confirm_delete.is_some()
        || s.selection.dialogs_open()
    {
        return true;
    }
    if s.admin.has_dirty_input() { return true; }
    if s.servers.renaming.is_some() || s.servers.editing_url.is_some() { return true; }
    if s.servers.add_open && !s.servers.add.text.trim().is_empty() { return true; }
    false
}

#[cfg(target_arch = "wasm32")]
pub fn tick(s: &mut State, tx: &mut Tx) -> bool {
    // Poll the browser module's update state. The JS side does the network check on a timer and
    // on visibility change; this only turns a ready build into a quiet reload or the toast.
    const WAKE: WakeKey = WakeKey::new(0x7370_6c69_6365_7970);
    tx.wake_after_key(WAKE, Duration::from_secs(2));
    if s.updates.reloading { return false; }
    let raw = js_update_ready();
    if raw.is_empty() { return false; }
    let Ok(info) = serde_json::from_str::<serde_json::Value>(&raw) else { return false };
    let build = info.get("build").and_then(|v| v.as_str()).unwrap_or("");
    if build.is_empty() { return false; }
    if s.updates.resolved_build.as_deref() == Some(build) { return false; }
    if info.get("dismissed").and_then(|v| v.as_bool()).unwrap_or(false) {
        s.updates.resolved_build = Some(build.to_string());
        return false;
    }
    let version = info.get("version").and_then(|v| v.as_str())
        .filter(|v| !v.is_empty()).unwrap_or(env!("CARGO_PKG_VERSION")).to_string();
    let blocked = info.get("blocked").and_then(|v| v.as_bool()).unwrap_or(false);
    let busy = blocked || busy(s);
    if !busy {
        if s.updates.shown_build.as_deref() == Some(build) && !js_update_hidden() {
            // The update toast is up because the app was busy; leave the choice to Refresh (or
            // quietly reload once the tab is hidden again).
            return false;
        }
        s.updates.resolved_build = Some(build.to_string());
        s.updates.reloading = true;
        s.updates.restart_note = None;
        js_update_reload();
        return true;
    }
    if s.updates.shown_build.as_deref() == Some(build) { return false; }
    if s.toast.current.is_some() { return false; }
    s.updates.shown_build = Some(build.to_string());
    s.updates.dismissed = false;
    crate::toast::update_ready(s, version);
    tx.animated();
    true
}

#[cfg(not(target_arch = "wasm32"))]
#[allow(dead_code)]
pub fn tick(_s: &mut State, _tx: &mut Tx) -> bool { false }
