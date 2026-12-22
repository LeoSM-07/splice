//! One drawable submission per display tick. Metal's drawable pool is not a frame clock:
//! acquisition may return immediately even with FIFO presentation enabled. The exception is a
//! frame after rest, such as the first after a key press: it draws at once (`rested`).
//!
//! On macOS 14+ (runtime-checked via `-[NSView respondsToSelector:@selector(displayLinkWithTarget:selector:)]`),
//! frame pacing and ProMotion `CAFrameRateRange` hints are unified onto a single main-run-loop
//! `NSView` `CADisplayLink` (`NSRunLoopCommonModes`), avoiding both a background `CVDisplayLink`
//! thread and a duplicate second link. On macOS 12–13 or views without an `NSView`, `CVDisplayLink`
//! remains the runtime fallback.
//!
//! When a visible window settles idle after presenting, macOS 14+ `CADisplayLink` pauses
//! immediately (`setPaused(true)`) with zero main-thread coasting wakeups and drops any ProMotion
//! vote at once, while macOS 12–13 `CVDisplayLink` coasts briefly (`LinkState::Coasting`, ~150 ms)
//! on its background thread without waking the main thread (and still drops ProMotion immediately,
//! voting only in `LinkState::Active`) so trackpad wheel deltas and steady `NativeSurface` pushes
//! resume without CoreVideo thread-restart stalls. Low Power Mode caps frame pacing
//! at 60 Hz across both built-in ProMotion panels and high-refresh external displays; thermal
//! pressure (`NSProcessInfo.thermalState`) steps pacing down automatically and active links re-poll
//! both once a second.

#[doc(hidden)] pub mod backend;
#[doc(hidden)] pub mod callback;
#[doc(hidden)] pub mod slots;
#[doc(hidden)] pub mod stats;
#[doc(hidden)] pub mod timing;

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use winit::platform::macos::MonitorHandleExtMacOS;
use winit::window::Window;

use self::backend::{NativeBackend, create_backend, host_clock_frequency, power_state};
use self::callback::{Callback, INITIAL_PERIOD_NS};
#[doc(hidden)] pub use self::stats::DisplayLinkStats;
use self::timing::millihertz_period_ns;
#[doc(hidden)] pub use super::display_link_machine::Opportunity;
use super::display_link_machine::{
    ClaimRollback, DisplayLinkCore, LinkEffect, PromotionWatchdog, PromotionWatchdogEvent,
    pacing_of, step_promotion_watchdog,
};
use super::macos::display_link_recovery::{
    AttachmentEffect, AttachmentEvent, AttachmentState, DisplayWakeObserver, WakeSignal, retry_due,
    step_attachment,
};
use super::promotion::{
    FrameRateRange, HIGH_REFRESH_THRESHOLD_HZ, ProMotionWatchdog, compute_promotion_range,
    effective_refresh_hz, hz_period_ns, is_sub_60_cap, screen_max_refresh_hz,
};
use crate::time::Instant;

static NEXT_DISPLAY_LINK_ID: AtomicU64 = AtomicU64::new(1);

#[allow(unsafe_code)]
#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    fn CGMainDisplayID() -> u32;
    fn CGDisplayIsBuiltin(display: u32) -> u32;
}

/// The screen a window is on, as display pacing sees it.
#[derive(Clone, Copy, Debug, PartialEq)]
#[doc(hidden)] pub struct PacingScreen {
    #[doc(hidden)] pub id: u32,
    #[doc(hidden)] pub max_hz: Option<f64>,
    /// `CGMainDisplayID()`: the display with the menu bar.
    #[doc(hidden)] pub primary: bool,
    #[doc(hidden)] pub builtin: bool,
}

/// The window's current `NSScreen`, or `None` while it is on no screen.
#[allow(unsafe_code)]
#[doc(hidden)] pub fn pacing_screen(window: &Window) -> Option<PacingScreen> {
    let screen = super::macos::ns_window(window)?.screen()?;
    let id = super::macos::geometry::rune_screen_id(&screen);
    if id == 0 {
        return None;
    }
    let max_hz = screen.maximum_frames_per_second().filter(|&fps| fps > 0).map(|fps| fps as f64);
    // SAFETY: `CGMainDisplayID` and `CGDisplayIsBuiltin` are thread-safe CoreGraphics queries
    // with no preconditions; an unknown display id answers `false`.
    let (primary, builtin) = unsafe { (CGMainDisplayID() == id, CGDisplayIsBuiltin(id) != 0) };
    Some(PacingScreen { id, max_hz, primary, builtin })
}

/// Why a window's frames are paced by the clock they are.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[doc(hidden)] pub enum ClockChoice {
    /// The window's view `CADisplayLink` (macOS 14+, else the `CVDisplayLink` fallback).
    ViewLink,
    /// A `CVDisplayLink` bound to a high-refresh display that isn't the primary display.
    SecondaryHighRefresh,
    /// A `CVDisplayLink`: the ProMotion watchdog caught `CADisplayLink` below this display's
    /// rate twice.
    WatchdogCapped,
}

impl ClockChoice {
    #[doc(hidden)] pub fn prefers_cv(self) -> bool {
        self != Self::ViewLink
    }

    fn reason(self) -> &'static str {
        match self {
            Self::ViewLink => "default",
            Self::SecondaryHighRefresh => "high-refresh display that isn't primary",
            Self::WatchdogCapped => "CADisplayLink measured below the display's rate",
        }
    }
}

/// Picks the clock for a window on `screen`. On a high-refresh screen that isn't the primary
/// (menu bar) display, a window's `CADisplayLink` (from its view, window or `NSScreen` alike)
/// delivers callbacks at the primary display's 60 Hz while reporting the panel's 8.33 ms
/// `duration`, so a window on a built-in 120 Hz ProMotion panel beside a 60 Hz main monitor
/// animated at 60 Hz. A `CVDisplayLink` bound to the window's display ticks at that display's
/// own vsync. `forced_cv` is a display where the ProMotion watchdog proved the same cap on a
/// primary display. A window on no screen keeps the view link.
#[doc(hidden)] pub fn choose_clock(screen: Option<PacingScreen>, forced_cv: Option<u32>) -> ClockChoice {
    let Some(screen) = screen else { return ClockChoice::ViewLink };
    if forced_cv == Some(screen.id) {
        return ClockChoice::WatchdogCapped;
    }
    if !screen.primary && screen.max_hz.is_some_and(|hz| hz > HIGH_REFRESH_THRESHOLD_HZ) {
        return ClockChoice::SecondaryHighRefresh;
    }
    ClockChoice::ViewLink
}

/// Display-link targets of continuously paced frames sampled after a (re)binding, to record the
/// binding's real tick spacing (`crate::display_link_log`).
#[doc(hidden)] pub struct RateProbe {
    #[doc(hidden)] pub last: Option<Instant>,
    #[doc(hidden)] pub deltas: Vec<Duration>,
    /// The same for the frames' Metal presentation times (on-glass spacing).
    #[doc(hidden)] pub last_presented: Option<Instant>,
    #[doc(hidden)] pub presented: Vec<Duration>,
}

fn median_ms(deltas: &mut [Duration]) -> Option<f64> {
    if deltas.is_empty() {
        return None;
    }
    deltas.sort_unstable();
    Some(deltas[deltas.len() / 2].as_secs_f64() * 1000.0)
}

/// Frame-to-frame target spacings a `RateProbe` collects before recording the median.
const RATE_PROBE_SAMPLES: usize = 48;
/// Longer gaps between paced frames are rest, not tick spacing.
const RATE_PROBE_MAX_GAP: Duration = Duration::from_millis(40);

/// Saved pre-claim state so an unchanged quiet `DisplayTick` can release its vsync slot without
/// advancing `last_target`, shifting `CADisplayLink` phase, losing the tick/interval, or dropping
/// the prior frame's CPU measurement.
#[doc(hidden)] pub struct LastClaim {
    #[doc(hidden)] pub rollback: ClaimRollback,
    #[doc(hidden)] pub consumed: Option<(u64, u64)>,
    #[doc(hidden)] pub claimed_interval: Option<Duration>,
    #[doc(hidden)] pub ca_phase_shift: bool,
    #[doc(hidden)] pub consumed_cpu_work: Option<Duration>,
}

#[doc(hidden)] pub struct DisplayLink {
    #[doc(hidden)] pub id: u64,
    #[doc(hidden)] pub observers: Option<DisplayWakeObserver>,
    #[doc(hidden)] pub backend: Option<NativeBackend>,
    // Stable heap allocation; `CVDisplayLink` is always stopped, callback-detached, and dropped
    // before `callback` is freed, and `CaDisplayLinkTarget` shares only this atomic-only `Arc`.
    #[doc(hidden)] pub callback: Arc<Callback>,
    #[doc(hidden)] pub wake_signal: Arc<WakeSignal>,
    #[doc(hidden)] pub attachment: AttachmentState,
    #[doc(hidden)] pub core: DisplayLinkCore,
    #[doc(hidden)] pub display: Option<u32>,
    #[doc(hidden)] pub screen_max_hz: Option<f64>,
    #[doc(hidden)] pub last_power_check: Option<Instant>,
    /// Saved rollback for the most recent `next_frame_with_retry` claim so an unchanged quiet
    /// `DisplayTick` can release the vsync slot without advancing `last_target` or losing the tick
    /// or its delivered interval.
    #[doc(hidden)] pub last_claim: Option<LastClaim>,
    /// True only once the host explicitly configures/updates window focus (`with_focused` or
    /// `set_focused`), keeping unfocused non-activating overlays out of watchdog rebuilds.
    #[doc(hidden)] pub focus_tracked: bool,
    #[doc(hidden)] pub watchdog: PromotionWatchdog,
    #[doc(hidden)] pub watchdog_origin: Instant,
    /// Previous `(callback_seq, target_or_fired_secs)` sample used to measure actual inter-callback
    /// cadence; cleared on pause, stop, detach, and rebuild so resume gaps are never counted.
    #[doc(hidden)] pub prev_watchdog_tick: Option<(u64, f64)>,
    #[doc(hidden)] pub stats: DisplayLinkStats,
    #[doc(hidden)] pub cadence_watchdog: ProMotionWatchdog,
    #[doc(hidden)] pub last_cpu_work: Option<Duration>,
    #[doc(hidden)] pub ca_phase_shift: bool,
    #[doc(hidden)] pub last_tick_interval: Option<Duration>,
    #[doc(hidden)] pub unclaimed_tick_interval: Option<(u64, Duration)>,
    /// The clock the current backend was created for (see [`choose_clock`]); a window moving
    /// to a screen that wants the other clock rebuilds the link.
    #[doc(hidden)] pub clock: ClockChoice,
    /// A display where the ProMotion watchdog caught `CADisplayLink` capped twice.
    #[doc(hidden)] pub forced_cv: Option<u32>,
    /// Watchdog rebuilds of a `CADisplayLink` in a row on one display: `(display, count)`.
    #[doc(hidden)] pub ca_watchdog_rebuilds: (u32, u8),
    /// The binding recorded for the current display, with its rate probe while it measures.
    #[doc(hidden)] pub binding: Option<crate::display_link_log::Binding>,
    #[doc(hidden)] pub rate_probe: Option<RateProbe>,
}

static CREATE_FAILED: AtomicBool = AtomicBool::new(false);
/// The last creation or `start()` failure's CoreVideo status (cleared once one succeeds), and when it failed.
#[doc(hidden)] pub static LAST_FAILURE: Mutex<Option<(i32, Instant)>> = Mutex::new(None);

fn record_failure(what: &str, status: i32, now: Instant) {
    if !CREATE_FAILED.swap(true, Ordering::Relaxed) {
        eprintln!("display link {what} failed: {status}");
    }
    *crate::sync::lock_unpoisoned(&LAST_FAILURE) = Some((status, now));
}

fn clear_failure() {
    if CREATE_FAILED.swap(false, Ordering::Relaxed) {
        eprintln!("display link created once a display woke");
    }
    *crate::sync::lock_unpoisoned(&LAST_FAILURE) = None;
}

/// Why the last display link couldn't be made or started, while no creation has succeeded since.
#[doc(hidden)] pub fn failure() -> Option<i32> {
    crate::sync::lock_unpoisoned(&LAST_FAILURE).map(|(status, _)| status)
}

/// Whether `window`'s current screen reports a fixed refresh interval (`minimumRefreshInterval ==
/// maximumRefreshInterval`, macOS 12+); unknown or variable-refresh screens return `false`.
fn screen_is_fixed_refresh(window: &Window) -> bool {
    let Some(screen) = super::macos::ns_window(window).and_then(|win| win.screen()) else {
        return false;
    };
    let (Some(min), Some(max)) = (
        screen.minimum_refresh_interval(),
        screen.maximum_refresh_interval(),
    ) else {
        return false;
    };
    min.is_finite() && max.is_finite() && min > 0.0 && (min - max).abs() <= 1e-9
}

/// How a surface's frames are paced, from its display link (or the lack of one).
#[doc(hidden)] pub fn pacing(
    link: Option<&DisplayLink>,
    moving: bool,
) -> crate::frame::surface_stats::Pacing {
    let status = link
        .and_then(|l| l.attachment.failure_status())
        .or_else(failure);
    pacing_of(
        link.filter(|l| !l.is_broken())
            .map(|link| link.core.state()),
        status,
        moving,
    )
}

impl DisplayLink {
    /// True only while actively driving redraws (`LinkState::Active`); false while `Coasting` or `Stopped`.
    #[doc(hidden)] pub fn paced(&self) -> bool {
        self.core.paced()
    }

    fn synced_core(&self) -> DisplayLinkCore {
        let mut core = self.core.clone();
        core.set_period(Duration::from_nanos(
            self.callback.period_ns.load(Ordering::Relaxed),
        ));
        core
    }

    #[doc(hidden)] pub fn refresh_hz(&self) -> f64 {
        self.synced_core().refresh_hz()
    }

    fn sync_period(&mut self) {
        let ns = self.callback.period_ns.load(Ordering::Relaxed);
        self.core.set_period(Duration::from_nanos(ns));
    }

    fn desired_promotion_range(&self, active: bool, now: Instant) -> Option<FrameRateRange> {
        active
            .then(|| {
                let cap_period = self.core.cap_period_at(now);
                let hz =
                    effective_refresh_hz(self.core.hw_period(), cap_period, self.screen_max_hz);
                compute_promotion_range(hz, true, is_sub_60_cap(cap_period))
            })
            .flatten()
    }

    fn sync_promotion(&mut self, now: Instant) -> Option<FrameRateRange> {
        // Vote ProMotion and hardware sub-60 Hz `CAFrameRateRange`s strictly in `LinkState::Active`
        // (never `Coasting` or `Stopped`) so ProMotion drops immediately when motion settles.
        let active = self.core.paced();
        let desired = self.desired_promotion_range(active, now);
        if let Some(backend) = &mut self.backend {
            backend.sync_promotion(active, desired);
        }
        desired
    }

    fn reassert_promotion(&mut self, now: Instant) {
        let active = self.core.paced();
        let desired = self.desired_promotion_range(active, now);
        if let Some(backend) = &mut self.backend {
            backend.reassert_promotion(active, desired);
        }
    }

    #[doc(hidden)] pub fn reset_watchdog(&mut self) {
        let _ = step_promotion_watchdog(&mut self.watchdog, PromotionWatchdogEvent::Reset);
        self.cadence_watchdog.reset();
    }

    #[doc(hidden)] pub fn watchdog_now_ns(&self, now: Instant) -> u64 {
        u64::try_from(now.saturating_duration_since(self.watchdog_origin).as_nanos())
            .unwrap_or(u64::MAX)
    }

    /// Whether a non-zero CoreVideo status broke this handle and its `Option<DisplayLink>` slot
    /// should be cleared to `None` so `DisplayLink::retry` recreates it.
    #[doc(hidden)] pub fn is_broken(&self) -> bool {
        self.attachment.is_broken()
    }

    #[doc(hidden)] pub fn new(window: &Window, wake: crate::runtime::Waker) -> Option<Self> {
        let observer_wake = Arc::clone(&wake);
        let callback = Arc::new(Callback::new(wake, host_clock_frequency()));
        let clock = choose_clock(pacing_screen(window), None);
        let backend = match create_backend(window, &callback, clock.prefers_cv()) {
            Ok(backend) => {
                clear_failure();
                backend
            }
            Err((what, status)) => {
                record_failure(what, status, crate::time::now());
                return None;
            }
        };
        let wake_signal = Arc::new(WakeSignal::default());
        let observers = DisplayWakeObserver::new(window, Arc::clone(&wake_signal), observer_wake);
        let mut pacing = Self {
            id: NEXT_DISPLAY_LINK_ID.fetch_add(1, Ordering::Relaxed),
            observers,
            backend: Some(backend),
            callback,
            wake_signal,
            attachment: AttachmentState::Attached,
            core: DisplayLinkCore::new(Duration::from_nanos(INITIAL_PERIOD_NS)),
            display: None,
            screen_max_hz: None,
            last_power_check: None,
            last_claim: None,
            focus_tracked: false,
            watchdog: PromotionWatchdog::Idle,
            watchdog_origin: crate::time::now(),
            prev_watchdog_tick: None,
            stats: DisplayLinkStats::default(),
            cadence_watchdog: ProMotionWatchdog::new(),
            last_cpu_work: None,
            ca_phase_shift: false,
            last_tick_interval: None,
            unclaimed_tick_interval: None,
            clock,
            forced_cv: None,
            ca_watchdog_rebuilds: (0, 0),
            binding: None,
            rate_probe: None,
        };
        pacing.apply_display(window);
        Some(pacing)
    }

    /// A surface presenting without a display link (its creation or `start()` failed while the
    /// displays slept) tries again after each present, at most once per `RETRY_COOLDOWN`.
    #[doc(hidden)] pub fn retry(window: &Window, wake: crate::runtime::Waker) -> Option<Self> {
        if !retry_due(
            *crate::sync::lock_unpoisoned(&LAST_FAILURE),
            crate::time::now(),
        ) {
            return None;
        }
        Self::new(window, wake)
    }

    fn stop_backend(&mut self) {
        if let Some(backend) = &mut self.backend {
            backend.stop();
        }
    }

    fn stop_and_detach_link(&mut self) {
        if let Some(backend) = self.backend.take() {
            backend.detach();
        }
        self.callback.reset();
        self.prev_watchdog_tick = None;
        self.unclaimed_tick_interval = None;
        self.wake_signal.set_hw_running(false);
    }

    fn reset_core_for_rebuild(&mut self) {
        self.last_claim = None;
        self.prev_watchdog_tick = None;
        self.last_cpu_work = None;
        self.ca_phase_shift = false;
        self.last_tick_interval = None;
        self.unclaimed_tick_interval = None;
        self.cadence_watchdog.reset_streak();
        for effect in self.core.stop() {
            if effect == LinkEffect::StopLink {
                self.stop_backend();
            }
        }
        self.core.reset_display_drain();
    }

    fn record_attachment_failure(&mut self, what: &str, status: i32) {
        self.last_claim = None;
        self.last_tick_interval = None;
        self.unclaimed_tick_interval = None;
        let now = crate::time::now();
        for effect in step_attachment(&mut self.attachment, AttachmentEvent::Failed { status }) {
            match effect {
                AttachmentEffect::StopAndDetachLink => self.stop_and_detach_link(),
                AttachmentEffect::ResetCore => {
                    self.core.start_failed();
                    let _ = self.core.take_urgent();
                    self.core.reset_display_drain();
                }
                AttachmentEffect::RecordFailure { status } => record_failure(what, status, now),
                AttachmentEffect::ClearFailure
                | AttachmentEffect::CreateLink { .. }
                | AttachmentEffect::RestartLink => {}
            }
        }
    }

    #[doc(hidden)] pub fn detach(&mut self) {
        for effect in step_attachment(&mut self.attachment, AttachmentEvent::Detach) {
            if effect == AttachmentEffect::StopAndDetachLink {
                self.stop_and_detach_link();
            }
        }
        // Defensive guarantee: even after an unwind, no link outlives `Drop` referencing `callback`.
        self.stop_and_detach_link();
    }

    /// Unconditionally stops/detaches or invalidates the current display link and recreates it for
    /// `window` — even when `CGDirectDisplayID` and `NSView*` stay unchanged after sleep/wake.
    #[doc(hidden)] pub fn rebuild(&mut self, window: &Window) -> bool {
        self.rebuild_inner(window, true)
    }

    /// Rebuilds the native display link, optionally resetting the ProMotion cadence watchdog
    /// (`true` for external wake/display/occlusion/view rebuilds, `false` for watchdog-initiated
    /// rebuilds so cooldown and per-display rebuild budgets are preserved).
    #[doc(hidden)] pub fn rebuild_inner(&mut self, window: &Window, reset_watchdog: bool) -> bool {
        if reset_watchdog {
            self.reset_watchdog();
        }
        self.prev_watchdog_tick = None;
        let _ = self.wake_signal.take_stale();
        let was_active = self.core.paced();
        let mut create_restart = None;
        for effect in step_attachment(
            &mut self.attachment,
            AttachmentEvent::Rebuild { was_active },
        ) {
            match effect {
                AttachmentEffect::StopAndDetachLink => self.stop_and_detach_link(),
                AttachmentEffect::ResetCore => self.reset_core_for_rebuild(),
                AttachmentEffect::CreateLink { restart } => create_restart = Some(restart),
                AttachmentEffect::ClearFailure
                | AttachmentEffect::RestartLink
                | AttachmentEffect::RecordFailure { .. } => {}
            }
        }
        let Some(restart) = create_restart else {
            return self.attachment.is_attached();
        };
        let clock = choose_clock(pacing_screen(window), self.forced_cv);
        self.clock = clock;
        match create_backend(window, &self.callback, clock.prefers_cv()) {
            Ok(new_backend) => {
                self.backend = Some(new_backend);
                self.display = None;
                let mut should_restart = false;
                for effect in
                    step_attachment(&mut self.attachment, AttachmentEvent::Rebuilt { restart })
                {
                    match effect {
                        AttachmentEffect::ClearFailure => clear_failure(),
                        AttachmentEffect::RestartLink => should_restart = true,
                        AttachmentEffect::StopAndDetachLink
                        | AttachmentEffect::ResetCore
                        | AttachmentEffect::CreateLink { .. }
                        | AttachmentEffect::RecordFailure { .. } => {}
                    }
                }
                self.apply_display(window);
                if should_restart {
                    return self.start();
                }
                true
            }
            Err((what, status)) => {
                self.record_attachment_failure(what, status);
                false
            }
        }
    }

    /// AppKit monitor lookup is only needed on creation and display/visibility changes.
    fn update_display(&mut self, window: &Window) {
        if self.wake_signal.take_stale() {
            let _ = self.rebuild(window);
            return;
        }
        self.apply_display(window);
    }

    fn apply_display(&mut self, window: &Window) {
        let screen = pacing_screen(window);
        // A window on no screen (hidden, mid-reconfiguration) keeps its clock.
        let clock = if screen.is_some() { choose_clock(screen, self.forced_cv) } else { self.clock };
        if (clock != self.clock && self.attachment.is_attached())
            || self
                .backend
                .as_ref()
                .is_some_and(|b| b.ca_view_mismatch(window))
        {
            let _ = self.rebuild(window);
            return;
        }
        self.screen_max_hz = screen_max_refresh_hz(window);
        self.core.set_fixed_refresh(screen_is_fixed_refresh(window));
        let monitor = window.current_monitor();
        let display = monitor.as_ref().map(|m| m.native_id());
        let previous_display = self.display;
        let changed = display != previous_display;
        let hardware_running = self.core.hardware_running();
        let nominal = self
            .backend
            .as_mut()
            .and_then(|b| b.apply_cv_display(window, display, changed, hardware_running));
        if changed {
            self.display = display;
            self.core.reset_display_drain();
            if previous_display.is_some() {
                self.reset_watchdog();
            }
        }
        if (changed || !self.core.hardware_running())
            && let Some(ns) = nominal
                .or_else(|| {
                    monitor
                        .as_ref()
                        .and_then(|m| m.refresh_rate_millihertz())
                        .and_then(millihertz_period_ns)
                })
                .or_else(|| self.screen_max_hz.and_then(hz_period_ns))
        {
            self.callback.period_ns.store(ns, Ordering::Relaxed);
            self.core.set_period(Duration::from_nanos(ns));
        }
        if changed && let Some(screen) = screen {
            self.record_binding(screen);
        }
        self.refresh_power_state(crate::time::now());
    }

    /// Records this window's new binding (`crate::display_link_log`) and starts measuring the
    /// real spacing of the frames it paces.
    fn record_binding(&mut self, screen: PacingScreen) {
        let binding = crate::display_link_log::Binding {
            display: screen.id,
            builtin: screen.builtin,
            primary: screen.primary,
            max_hz: screen.max_hz,
            clock: if self.backend.as_ref().is_some_and(NativeBackend::is_ca) {
                "CADisplayLink"
            } else {
                "CVDisplayLink"
            },
            reason: self.clock.reason(),
            nominal_ms: self.callback.period_ns.load(Ordering::Relaxed) as f64 / 1e6,
            measured_ms: None,
            presented_ms: None,
        };
        crate::display_link_log::record(binding.clone());
        self.binding = Some(binding);
        self.rate_probe = Some(RateProbe {
            last: None,
            deltas: Vec::with_capacity(RATE_PROBE_SAMPLES),
            last_presented: None,
            presented: Vec::with_capacity(RATE_PROBE_SAMPLES),
        });
    }

    /// Feeds a paced frame's display-link target to the rate probe; records the binding's
    /// measured tick spacing (median of back-to-back paced frames) once it has enough samples.
    fn probe_rate(&mut self, target: Instant) {
        let Some(probe) = &mut self.rate_probe else { return };
        if let Some(last) = probe.last {
            let gap = target.saturating_duration_since(last);
            if !gap.is_zero() && gap <= RATE_PROBE_MAX_GAP {
                probe.deltas.push(gap);
            }
        }
        probe.last = Some(target);
        if probe.deltas.len() < RATE_PROBE_SAMPLES {
            return;
        }
        let Some(mut probe) = self.rate_probe.take() else { return };
        if let Some(binding) = &mut self.binding {
            binding.measured_ms = median_ms(&mut probe.deltas);
            binding.presented_ms = median_ms(&mut probe.presented);
            crate::display_link_log::record(binding.clone());
        }
    }

    /// Feeds a frame's Metal presentation time to the rate probe (recorded with the ticks).
    fn probe_presented(&mut self, presented_at: Instant) {
        let Some(probe) = &mut self.rate_probe else { return };
        if let Some(last) = probe.last_presented {
            let gap = presented_at.saturating_duration_since(last);
            if !gap.is_zero() && gap <= RATE_PROBE_MAX_GAP {
                probe.presented.push(gap);
            }
        }
        probe.last_presented = Some(presented_at);
    }

    /// Before a ProMotion-watchdog rebuild of a `CADisplayLink` on a high-refresh display: the
    /// second one in a row on the same display means rebuilding doesn't lift the cap, so that
    /// display is paced by a `CVDisplayLink` from this rebuild on.
    #[doc(hidden)] pub fn note_watchdog_rebuild(&mut self, window: &Window) {
        if !self.backend.as_ref().is_some_and(NativeBackend::is_ca) {
            return;
        }
        let Some(screen) = pacing_screen(window) else { return };
        if !screen.max_hz.is_some_and(|hz| hz > HIGH_REFRESH_THRESHOLD_HZ) {
            return;
        }
        let (display, count) = self.ca_watchdog_rebuilds;
        let count = if display == screen.id { count.saturating_add(1) } else { 1 };
        self.ca_watchdog_rebuilds = (screen.id, count);
        if count >= 2 {
            self.forced_cv = Some(screen.id);
        }
    }

    fn refresh_power_state(&mut self, now: Instant) {
        let (low_power, thermal) = power_state();
        self.core.set_capped(low_power);
        self.core.set_thermal(thermal);
        self.last_power_check = Some(now);
        self.sync_promotion(now);
    }

    /// Whether a frame that may draw nothing (a timer's, on a resting surface) can decide that
    /// before starting or resuming the link: it's not actively pacing, and `next_frame` would
    /// answer `Now` whenever asked from here on.
    #[doc(hidden)] pub fn defers_start(&self, now: Instant) -> bool {
        self.synced_core().defers_start(now)
    }

    /// The tick after `now`, as if the link were running.
    #[doc(hidden)] pub fn tick_after(&self, now: Instant) -> Instant {
        self.synced_core().tick_after(now)
    }

    #[doc(hidden)] pub fn with_ambient_period(mut self, period: Option<Duration>) -> Self {
        self.core.set_ambient_period(period);
        self
    }

    #[doc(hidden)] pub fn with_unfocused_period(mut self, period: Option<Duration>) -> Self {
        self.core.set_unfocused_period(period);
        self
    }

    #[doc(hidden)] pub fn with_focused(mut self, focused: bool) -> Self {
        self.focus_tracked = true;
        self.core.set_focused(focused);
        self
    }

    #[doc(hidden)] pub fn set_focused(&mut self, focused: bool) {
        let was_focused = self.focus_tracked && self.core.focused();
        self.focus_tracked = true;
        self.core.set_focused(focused);
        let now = crate::time::now();
        if focused {
            if !was_focused {
                self.reset_watchdog();
            }
            self.reassert_promotion(now);
        } else {
            self.sync_promotion(now);
        }
    }

    #[doc(hidden)] pub fn note_input(&mut self, at: Instant) {
        self.core.note_input(at);
        self.sync_promotion(at);
    }

    #[doc(hidden)] pub fn note_precise_scroll(&mut self, at: Instant, active: bool) {
        self.core.note_precise_scroll(at, active);
    }

    #[doc(hidden)] pub fn note_unphased_precise_scroll(&mut self, at: Instant) {
        self.sync_period();
        self.core.note_unphased_precise_scroll(at);
    }

    #[doc(hidden)] pub fn clear_unphased_precise_scroll(&mut self) {
        self.core.clear_unphased_precise_scroll();
    }

    #[doc(hidden)] pub fn unphased_scroll_hold_deadline(&self, now: Instant) -> Option<Instant> {
        self.core.unphased_scroll_hold_deadline(now)
    }

    #[doc(hidden)] pub fn presented(&mut self, at: Instant) {
        self.last_claim = None;
        self.core.presented(at);
        self.sync_promotion(at);
    }

    /// Records the most recent non-transactional frame's post-acquire CPU work so
    /// `ProMotionWatchdog` retains CPU-budget evidence even after `Opportunity::Now` or
    /// `Opportunity::UrgentNow` submissions that do not enter FIFO drain tracking.
    #[doc(hidden)] pub fn note_cpu_work(&mut self, cpu_work: Duration) {
        self.last_cpu_work = Some(cpu_work);
    }

    #[doc(hidden)] pub fn note_submitted(
        &mut self,
        drawable_seq: u64,
        target: Instant,
        cpu_work: Duration,
    ) {
        self.last_cpu_work = Some(cpu_work);
        self.probe_rate(target);
        let tick_interval = self.last_tick_interval.take();
        self.sync_period();
        self.core
            .note_submitted_with_interval(drawable_seq, target, cpu_work, tick_interval);
    }

    #[doc(hidden)] pub fn note_presented(&mut self, drawable_seq: u64, presented_at: Option<Instant>) {
        if let Some(at) = presented_at {
            self.probe_presented(at);
        }
        self.sync_period();
        self.core.note_presented(drawable_seq, presented_at);
    }

    #[doc(hidden)] pub fn note_transactional_frame(&mut self) {
        self.last_cpu_work = None;
        self.last_tick_interval = None;
        self.cadence_watchdog.reset_streak();
        self.core.note_transactional_frame();
        self.stats.record_transactional();
    }

    #[doc(hidden)] pub fn reset_drain(&mut self) {
        self.core.reset_drain();
    }

    #[inline]
    #[doc(hidden)] pub fn id(&self) -> u64 {
        self.id
    }

    #[inline]
    #[doc(hidden)] pub fn stats(&self) -> DisplayLinkStats {
        let mut stats = self.stats;
        stats.drain = self.core.drain_diagnostics();
        stats
    }

    #[inline]
    #[doc(hidden)] pub fn last_pacing_code(&self) -> crate::frame::stage::FramePacingCode {
        self.stats.last_pacing_code
    }

    #[inline]
    #[doc(hidden)] pub fn drain_gate_skips(
        &mut self,
        emit: impl FnMut(crate::frame::stage::FramePacingCode),
    ) {
        self.stats.drain_gate_skips(emit);
    }

    #[inline]
    #[doc(hidden)] pub fn hw_period(&self) -> Duration {
        self.synced_core().hw_period()
    }

    #[inline]
    #[doc(hidden)] pub fn effective_period_at(&self, now: Instant) -> Duration {
        self.synced_core().frame_period_at(now)
    }

    /// Exports this display link's monotonic pacing counters as a `PacingFastPathSnapshot`
    /// with zero heap allocations.
    #[allow(dead_code)]
    #[inline]
    #[doc(hidden)] pub fn pacing_snapshot(&self, now: Instant) -> crate::frame::stage::PacingFastPathSnapshot {
        let core = self.synced_core();
        self.stats()
            .to_snapshot(self.id, core.hw_period(), core.frame_period_at(now))
    }
}

impl Drop for DisplayLink {
    fn drop(&mut self) {
        drop(self.observers.take());
        self.detach();
    }
}
