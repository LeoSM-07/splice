//! Process-wide core configuration injected by the host app.
//!
//! The desktop/web Rune shell sets the app name to its edition string and the storage root to
//! its `support_dir()`; native Swift callers pass their bundle's name and Application Support
//! directory once at launch. Paths are never guessed from the host platform by the core itself.

use std::sync::OnceLock;

static APP_NAME: OnceLock<String> = OnceLock::new();

/// Sets the product name Jellyfin reports as the client device name (and the device profile's
/// `Name`). The first call wins; later calls are ignored.
pub fn set_app_name(name: impl Into<String>) {
    let _ = APP_NAME.set(name.into());
}

/// The configured app name, or a generic fallback for standalone core use/tests.
pub fn app_name() -> String {
    APP_NAME.get().cloned().unwrap_or_else(|| "Splice".into())
}
