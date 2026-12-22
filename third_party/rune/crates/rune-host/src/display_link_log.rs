//! How each macOS window's frames are paced: the display its display link is bound to, the clock
//! (`CADisplayLink` or `CVDisplayLink`) and its rate. Recorded at every (re)binding of a window's
//! display link (creation, a move to another screen, display reconfiguration, a watchdog rebuild)
//! and again once the new binding's real tick spacing has been measured from the frames it paced.
//!
//! The latest binding is always kept (it changes only on those rare events) for an app's own
//! diagnostics, such as a performance HUD. Each record is also printed to stderr while enabled,
//! with [`set_enabled`] or the `RUNE_DISPLAY_LINK_LOG` environment variable. Other platforms never
//! record anything.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};

/// One window display-link binding.
#[derive(Clone, Debug, PartialEq)]
pub struct Binding {
    /// The `CGDirectDisplayID` of the window's screen.
    pub display: u32,
    /// Whether that display is the built-in panel.
    pub builtin: bool,
    /// Whether that display is the primary (menu bar) display, `CGMainDisplayID()`.
    pub primary: bool,
    /// `NSScreen.maximumFramesPerSecond`, when known.
    pub max_hz: Option<f64>,
    /// `"CVDisplayLink"` or `"CADisplayLink"`.
    pub clock: &'static str,
    /// Why this clock was chosen.
    pub reason: &'static str,
    /// The link's nominal frame period when bound, in milliseconds.
    pub nominal_ms: f64,
    /// The median spacing of the display-link targets of the first continuously paced frames
    /// after binding, in milliseconds, once measured.
    pub measured_ms: Option<f64>,
    /// The median spacing of those frames' Metal presentation times (on glass), in
    /// milliseconds, when the presentation times were reported.
    pub presented_ms: Option<f64>,
}

impl Binding {
    /// A one-line description for logs.
    pub fn describe(&self) -> String {
        let max = self.max_hz.map_or_else(|| "? Hz".to_owned(), |hz| format!("{hz:.0} Hz"));
        let hz = |ms: f64| format!("{ms:.2} ms ({:.0} Hz)", 1000.0 / ms);
        let measured = match (self.measured_ms, self.presented_ms) {
            (None, _) => "not measured yet".to_owned(),
            (Some(ticks), Some(shown)) => format!("ticks {}, presented {}", hz(ticks), hz(shown)),
            (Some(ticks), None) => format!("ticks {}, no presentation times", hz(ticks)),
        };
        format!(
            "display {} ({}, {}, max {max}) paced by {} ({}), nominal {:.2} ms, {measured}",
            self.display,
            if self.builtin { "built-in" } else { "external" },
            if self.primary { "primary" } else { "secondary" },
            self.clock,
            self.reason,
            self.nominal_ms,
        )
    }
}

static ENABLED: AtomicBool = AtomicBool::new(false);
static GENERATION: AtomicU64 = AtomicU64::new(0);
static LATEST: Mutex<Option<Binding>> = Mutex::new(None);

/// Prints each binding record to stderr while `on` (also on with `RUNE_DISPLAY_LINK_LOG`).
pub fn set_enabled(on: bool) {
    ENABLED.store(on, Ordering::Relaxed);
}

/// Whether binding records are printed to stderr.
pub fn enabled() -> bool {
    static ENV: OnceLock<bool> = OnceLock::new();
    ENABLED.load(Ordering::Relaxed)
        || *ENV.get_or_init(|| std::env::var_os("RUNE_DISPLAY_LINK_LOG").is_some())
}

/// Bumped on every record, so a reader can skip unchanged state with one atomic load.
pub fn generation() -> u64 {
    GENERATION.load(Ordering::Acquire)
}

/// The most recent binding of any window's display link, if one was recorded.
pub fn latest() -> Option<Binding> {
    LATEST.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

#[doc(hidden)] pub fn record(binding: Binding) {
    if enabled() {
        eprintln!("rune display link: {}", binding.describe());
    }
    *LATEST.lock().unwrap_or_else(|e| e.into_inner()) = Some(binding);
    GENERATION.fetch_add(1, Ordering::Release);
}