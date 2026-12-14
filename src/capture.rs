//! Capture mode for the release video (`scripts/release-video`), debug builds only.
//!
//! The video is rendered by Rune's headless recorder (`--video`/`--out` with `--fps 120` and a
//! `--script`), which steps a virtual clock exactly 1/120 s a frame. Headless scenes already run
//! their loads inline, so the app's own springs are captured frame-exact. `SPLICE_CAPTURE=1`
//! adds what a long, scripted take needs on top of that:
//!
//! - the player steps mpv in lockstep with the virtual clock (`playback`) instead of letting it
//!   play on the wall clock.
//!
//! None of this exists in release builds.

/// Whether this run is a release-video capture (`SPLICE_CAPTURE` set, debug build).
pub fn active() -> bool {
    cfg!(debug_assertions) && std::env::var_os("SPLICE_CAPTURE").is_some()
}

/// After a scene signs in: loads what headless scenes otherwise leave to the views' watchers,
/// here every profile's avatar at each size the titlebar, its menu and Settings draw it.
pub fn preload(s: &mut crate::State) {
    if !active() { return; }
    let mut urls = Vec::new();
    for p in s.profiles.list() {
        for d in [26.0, 28.0, 32.0, 96.0] {
            urls.extend(crate::profiles::avatar_url(s, p, d));
        }
    }
    s.want_urls(urls, false);
}
