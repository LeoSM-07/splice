//! Monotonic clock used by the shared state machines.
//!
//! On native targets this is `std::time::Instant`, matching what the Rune desktop/iOS apps use.
//! On the web the app's clock is Rune's virtual/frame clock (`rune_core::time::Instant`, also
//! re-exported by `rune::time`), so the core aliases that type to stay interchangeable with the
//! browser player's timers and `rune::task` scheduling.

#[cfg(not(target_arch = "wasm32"))]
pub use std::time::Instant;

#[cfg(target_arch = "wasm32")]
pub use rune_core::time::Instant;
