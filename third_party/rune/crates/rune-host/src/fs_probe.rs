//! Dev-only record of the frames a window's Metal layer really showed (`SPLICE_EDITION=dev`).
//!
//! Splice's full-screen soak test reads it to prove that a correctly sized frame reached the
//! display after a transition: the drawable's own `presentedTime`, not a count of frames drawn.
//! Compiled out of release editions.

use std::collections::VecDeque;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

/// One drawable whose Metal presented handler ran.
#[derive(Clone, Copy, Debug)]
pub struct Shown {
    /// The drawable's size in pixels.
    pub size: (u32, u32),
    /// `MTLDrawable.presentedTime` in `CACurrentMediaTime` seconds; 0 when it was dropped
    /// without reaching the display.
    pub at: f64,
    /// When the handler ran, in the same clock.
    pub handled: f64,
}

const KEEP: usize = 512;

static ON: AtomicBool = AtomicBool::new(false);
static SHOWN: Mutex<VecDeque<Shown>> = Mutex::new(VecDeque::new());

/// Starts recording. Off until the soak test asks.
pub fn enable() { ON.store(true, Ordering::Release); }

pub(crate) fn enabled() -> bool { ON.load(Ordering::Acquire) }

pub(crate) fn record(shown: Shown) {
    let mut all = SHOWN.lock().unwrap_or_else(|e| e.into_inner());
    if all.len() >= KEEP { all.pop_front(); }
    all.push_back(shown);
}

/// The recorded drawables whose handler ran at or after `since`, oldest first.
pub fn since(since: f64) -> Vec<Shown> {
    let all = SHOWN.lock().unwrap_or_else(|e| e.into_inner());
    all.iter().filter(|s| s.handled >= since).copied().collect()
}
