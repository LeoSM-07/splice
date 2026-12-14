//! Capture mode for the release video (`scripts/release-video`), debug builds only.
//!
//! The video is rendered by Rune's headless recorder (`--video`/`--out` with `--fps 120`, a
//! `--script` and `--settle`), which steps a virtual clock exactly 1/120 s a frame. Headless
//! scenes already run their loads inline, so the app's own springs are captured frame-exact.
//! `SPLICE_CAPTURE=1` adds what a long, scripted take needs on top of that:
//!
//! - [`Instant`]: the player's timers (controls hiding, the skip prompt, scrub throttling) read
//!   Rune's logical clock instead of the wall clock, so they run at the take's speed;
//! - [`settled`]: before each frame Rune waits until nothing the app started is still on its way
//!   (requests, image loads, a debounced search, the player's next video frame), so an answer
//!   lands on the same frame however long it took for real;
//! - the player holds mpv paused and steps it to `start + virtual time` every frame
//!   (`playback::capture_step`) instead of letting it play on the wall clock;
//! - every profile's avatar is loaded with the scene ([`preload`]).
//!
//! Outside capture mode (and in release builds) all of it is inert.

use std::ops::{Add, AddAssign, Sub, SubAssign};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicI64, AtomicU64, AtomicUsize, Ordering};
use std::time::Duration;

/// Whether this run is a release-video capture (`SPLICE_CAPTURE` set, debug build).
pub fn active() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| cfg!(debug_assertions) && std::env::var_os("SPLICE_CAPTURE").is_some())
}

/// Rune's logical clock (seconds), as the last `poll` saw it.
static CLOCK: AtomicU64 = AtomicU64::new(0);
/// Background work started and not yet applied.
static WORK: AtomicUsize = AtomicUsize::new(0);
/// Last frame number announced to the director (the release video's progress bar).
static ANNOUNCED: AtomicI64 = AtomicI64::new(-1);

/// Records the logical clock `poll` was given, and tells the director which capture frame the
/// app has reached (`director.py` counts these lines for its progress bar).
pub fn set_clock(clock: f64) {
    if !active() { return; }
    CLOCK.store(clock.to_bits(), Ordering::Relaxed);
    let frame = (clock * 120.0).round() as i64;
    if frame != ANNOUNCED.swap(frame, Ordering::Relaxed) {
        eprintln!("splice-capture: frame {frame}");
    }
}

pub fn clock() -> f64 { f64::from_bits(CLOCK.load(Ordering::Relaxed)) }

/// A piece of background work a captured frame waits for: counted from [`work`] until dropped,
/// which is after its answer is applied when it moves into the `AppHandle::update` closure.
pub struct Work(bool);

pub fn work() -> Work {
    let on = active();
    if on { WORK.fetch_add(1, Ordering::SeqCst); }
    Work(on)
}

impl Drop for Work {
    fn drop(&mut self) {
        if self.0 { WORK.fetch_sub(1, Ordering::SeqCst); }
    }
}

/// `App::settle_ready`'s predicate in capture mode: nothing the app started is still pending.
pub fn settled(s: &crate::State) -> bool {
    WORK.load(Ordering::SeqCst) == 0
        && !s.search_busy()
        && !s.filters.busy()
        && s.images_idle()
        && crate::playback::capture_ready(s)
}

/// The wall clock, or in capture mode Rune's logical clock (from the moment the process first
/// asked). The player's modules use it in place of `rune::time::Instant`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Instant(rune::time::Instant);

fn base() -> rune::time::Instant {
    static BASE: OnceLock<rune::time::Instant> = OnceLock::new();
    *BASE.get_or_init(rune::time::Instant::now)
}

impl Instant {
    pub fn now() -> Instant {
        if active() { Instant(base() + Duration::from_secs_f64(clock().max(0.0))) } else { Instant(rune::time::Instant::now()) }
    }
    pub fn elapsed(&self) -> Duration { Instant::now().saturating_duration_since(*self) }
    pub fn saturating_duration_since(&self, earlier: Instant) -> Duration { self.0.saturating_duration_since(earlier.0) }
    pub fn duration_since(&self, earlier: Instant) -> Duration { self.saturating_duration_since(earlier) }
    pub fn checked_add(&self, d: Duration) -> Option<Instant> { self.0.checked_add(d).map(Instant) }
    pub fn checked_sub(&self, d: Duration) -> Option<Instant> { self.0.checked_sub(d).map(Instant) }
}

impl Add<Duration> for Instant {
    type Output = Instant;
    fn add(self, d: Duration) -> Instant { Instant(self.0 + d) }
}
impl Sub<Duration> for Instant {
    type Output = Instant;
    fn sub(self, d: Duration) -> Instant { Instant(self.0 - d) }
}
impl Sub<Instant> for Instant {
    type Output = Duration;
    fn sub(self, other: Instant) -> Duration { self.saturating_duration_since(other) }
}
impl AddAssign<Duration> for Instant {
    fn add_assign(&mut self, d: Duration) { self.0 += d; }
}
impl SubAssign<Duration> for Instant {
    fn sub_assign(&mut self, d: Duration) { self.0 -= d; }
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
