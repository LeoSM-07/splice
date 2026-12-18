//! Splice's shared, UI-free core: Jellyfin API client, auth/profile/server model, caching,
//! playback policy, skip segments, trickplay, per-show preferences and feature flags.
//!
//! The Rune desktop/web/iOS app and the native Swift apps link this crate through thin adapters
//! (or `splice-ffi` for UniFFI). No Rune UI types live here; on wasm32 `rune-core` supplies the
//! task fiber that lets the blocking HTTP API await `fetch`.

pub mod api;
pub mod cache;
pub mod config;
pub mod filters;
pub mod hints;
#[cfg_attr(target_arch = "wasm32", path = "http_web.rs")]
pub mod http;
pub mod images;
pub mod labs;
pub mod paths;
pub mod player_api;
pub mod player_state;
pub mod playback_session;
pub mod profiles;
pub mod servers;
pub mod series_prefs;
pub mod skip_segments;
pub mod sleep_timer;
pub mod store;
pub mod task;
pub mod time;
pub mod trickplay;
pub mod watch_stats;
pub mod watch_together;
