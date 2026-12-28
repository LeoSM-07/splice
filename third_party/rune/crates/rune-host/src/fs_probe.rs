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

/// A model of WindowServer keeping the drawables of a window AppKit ordered out, for a Mac whose
/// screen is locked: nothing is composited there and AppKit refuses every transition. While
/// "out", presented handlers wait, and `nextDrawable` waits up to its documented second for a
/// drawable that can't come back. It checks Rune's side only, not the system's behaviour.
#[derive(Default)]
struct Model {
    on: bool,
    out: bool,
    held: Vec<Box<dyn FnOnce() + Send>>,
}

static MODEL: Mutex<Model> = Mutex::new(Model { on: false, out: false, held: Vec::new() });
static BACK: std::sync::Condvar = std::sync::Condvar::new();

/// Turns the model on.
pub fn model() { MODEL.lock().unwrap_or_else(|e| e.into_inner()).on = true; }

/// The modelled window left the screen, or came back and gives its drawables back.
pub fn model_out(out: bool) {
    let held = {
        let mut m = MODEL.lock().unwrap_or_else(|e| e.into_inner());
        m.out = out;
        if out { Vec::new() } else { std::mem::take(&mut m.held) }
    };
    BACK.notify_all();
    for land in held { land(); }
}

/// Runs a presented handler's work now, or once the modelled window is back.
pub(crate) fn land(work: Box<dyn FnOnce() + Send>) {
    {
        let mut m = MODEL.lock().unwrap_or_else(|e| e.into_inner());
        if m.on && m.out {
            m.held.push(work);
            return;
        }
    }
    work();
}

/// Whether `nextDrawable` gets one of `max` drawables, after the wait it would take.
pub(crate) fn model_gives(max: usize) -> bool {
    let m = MODEL.lock().unwrap_or_else(|e| e.into_inner());
    if !m.on { return true; }
    let (m, _) = BACK
        .wait_timeout_while(m, std::time::Duration::from_secs(1), |m| m.out && m.held.len() + 1 >= max)
        .unwrap_or_else(|e| e.into_inner());
    !(m.out && m.held.len() + 1 >= max)
}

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
