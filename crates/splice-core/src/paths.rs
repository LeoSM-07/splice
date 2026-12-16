//! The storage root for the core's persisted files and caches.
//!
//! Hosts inject this (`config::set_storage_root` / `paths::set_storage_root`) before the first
//! API/store call: the Rune shell passes its macOS/iOS `support_dir()`, Swift passes its app
//! sandbox/App Group Application Support folder. For standalone core use (unit tests, tools)
//! `SPLICE_HOME` is honoured, otherwise a private temp directory is used.

use std::path::PathBuf;
use std::sync::RwLock;

static ROOT: RwLock<Option<PathBuf>> = RwLock::new(None);

/// Sets the directory under which `cache/`, `images/`, `profiles.json`, `labs.json` etc. live.
pub fn set_storage_root(path: impl Into<PathBuf>) {
    if let Ok(mut root) = ROOT.write() {
        *root = Some(path.into());
    }
}

/// The configured storage root (or `SPLICE_HOME`, or a temp directory for standalone use).
pub fn storage_root() -> PathBuf {
    if let Ok(root) = ROOT.read()
        && let Some(path) = root.as_ref()
    {
        return path.clone();
    }
    if let Some(home) = std::env::var_os("SPLICE_HOME") {
        return PathBuf::from(home);
    }
    std::env::temp_dir().join("splice-core")
}
