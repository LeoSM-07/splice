//! Watch Together (Jellyfin SyncPlay) in a UI-free core module.
//!
//! The engine in [`engine`] is a pure state machine: it takes monotonic timestamps, player
//! snapshots, HTTP/WebSocket results and produces [`Effect`]s (HTTP calls, player commands).
//! It never touches the network or the decoder itself, so it can be driven by the real
//! Jellyfin transport in [`net`] or by a simulated network in tests.

pub mod clock;
pub mod engine;
pub mod net;
pub mod protocol;

pub use engine::{
    Effect, Engine, EngineConfig, GroupRow, GroupInfo, HttpKind, HttpRequest, Identity,
    PeerStatus, PersonInfo, PlayerCommand, PlayerReport, Status, SyncHealth, UiLabel, UiLabelKind,
    WatchEvent,
};

/// Reference epoch for the engine's monotonic local clock, in milliseconds.
///
/// Native targets use a process-wide `Instant`; the browser uses `performance.now()` so wall
/// clock changes cannot move scheduled commands. The engine itself only ever compares values
/// from this same clock, so tests can pass a virtual clock instead.
pub fn now_ms() -> f64 {
    #[cfg(not(target_arch = "wasm32"))]
    {
        use std::sync::OnceLock;
        use std::time::Instant;
        static START: OnceLock<Instant> = OnceLock::new();
        START.get_or_init(Instant::now).elapsed().as_secs_f64() * 1000.0
    }
    #[cfg(target_arch = "wasm32")]
    {
        // performance.now() is monotonic, unlike Date.now(); the engine mixes this clock with
        // server UTC only through ClockSync's measured offset, never directly.
        watch_now()
    }
}

#[cfg(target_arch = "wasm32")]
#[wasm_bindgen::prelude::wasm_bindgen(inline_js = "export function spliceWatchNow() { return typeof performance !== 'undefined' ? performance.now() : Date.now(); }")]
extern "C" {
    #[wasm_bindgen::prelude::wasm_bindgen(js_name = spliceWatchNow)]
    fn watch_now() -> f64;
}
