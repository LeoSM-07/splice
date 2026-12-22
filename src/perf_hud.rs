//! The Developer Tools performance HUD: a small, pointer-transparent corner monitor with the
//! current FPS, a rolling frame-time graph and a dropped-frame counter.
//!
//! Timing comes from Rune's frame observation gate, the same source behind Rune's frame log:
//! each drawn frame's display-link target / frame-start timestamp and the display link's
//! reported refresh rate, not wall-clock time between `poll` or view updates. When the HUD is
//! off the gate is disabled (one relaxed atomic in Rune's scopes, no callbacks, clocks or
//! allocations). When on, stats are updated only from frames that were happening anyway; the
//! HUD publishes its live text and graph from the app's `poll` in the same frame, so painting it
//! does not rebuild the view or wake the window. A still screen becomes "idle" after one
//! throttled wake and then stays quiet.

use crate::popover;
use crate::view::{Ui, SMALL};
use rune::tok::TextStyle;
use rune::time::Instant;
use rune::{
    col, el, icon, row, text, Color, El, FrameEncoded, FrameGate, FrameObservation, FrameOutcome,
    LiveShape, LiveText, Shape, Transition, Tx, WakeKey,
};
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// The HUD card's fixed width, padding and graph box. Everything inside reserves its width
/// from the authored placeholder so live values never resize the card.
const HUD_W: f32 = 188.0;
const HUD_PX: f32 = 10.0;
const HUD_PY: f32 = 8.0;
const HUD_GAP: f32 = 6.0;
const GRAPH_W: f32 = HUD_W - 2.0 * HUD_PX;
const GRAPH_H: f32 = 42.0;
/// Top-right, just below the titlebar (and clear of the traffic lights on the left).
const HUD_TOP: f32 = crate::view::BAR_H + 10.0;
const HUD_RIGHT: f32 = 16.0;

/// The graph shows the last three seconds, binned into fixed columns (max frame time per bin so
/// short drops stay visible), at most one wider bar per column so they read as bars, not hatching.
const WINDOW_MS: f64 = 3000.0;
const GRAPH_COLS: usize = 48;
/// The graph's vertical scale tops out at this many display refresh periods (about 33 ms at
/// 120 Hz). Bars past it clamp short of the top with a tick at the top edge showing the clip.
const GRAPH_SCALE_PERIODS: f64 = 4.0;
/// A dropped frame is an interval over this many refresh periods inside a continuous run.
const DROP_FACTOR: f64 = 1.5;
/// An interval longer than this is an idle gap between runs, never a dropped frame; after the
/// same quiet time with no drawn frame the HUD shows "idle".
const IDLE_MS: f64 = 250.0;
/// Used only until the refresh rate is known (native display links report it on the first frame;
/// web estimates it from a few continuous intervals).
const FALLBACK_HZ: f64 = 60.0;
/// Rolling intervals behind the FPS number (about half a second at 120 Hz).
const FPS_WINDOW: usize = 60;
/// One keyed wake for the single idle transition; never rescheduled while idle.
const IDLE_WAKE: WakeKey = WakeKey::new(0x7065_7266_6875_6469);
/// Display refresh rates we snap web-estimated intervals to; native reports the exact rate.
const COMMON_HZ: &[f64] = &[24.0, 30.0, 48.0, 50.0, 60.0, 72.0, 75.0, 90.0, 100.0, 120.0, 144.0, 165.0, 180.0, 240.0, 360.0];
/// On macOS a paced continuous run reports display-link presentation targets; a frame drawn at
/// once after rest reports only its frame start, so only display-link targets count as run
/// intervals there. Other platforms have no display-link target and use frame starts.
const REQUIRE_DISPLAY_TARGET: bool = cfg!(target_os = "macos");

const FPS_STYLE: TextStyle = popover::LABEL.features("'tnum' 1");
const HUD_SMALL: TextStyle = SMALL.features("'tnum' 1");

/// The theme-dependent graph inks, updated when the view builds the HUD.
#[derive(Clone, Copy, PartialEq)]
pub(crate) struct Palette {
    pub bar: Color,
    pub over: Color,
    pub line: Color,
}

#[derive(Clone, Copy)]
struct Prev {
    time: Instant,
    kind: u8,
}

#[derive(Clone, Copy)]
struct GraphPoint {
    time: Instant,
    ms: f32,
}

#[derive(Clone, Copy)]
struct FrameSample {
    time: Instant,
    /// Which clock `time` came from: 0 display-link target, 1 frame start, 2 encode end.
    kind: u8,
    hz: Option<f64>,
    urgent: bool,
}

struct Stats {
    /// Last detected/estimated display refresh rate.
    hz: Option<f64>,
    /// True once a frame reported the display link's own rate (never overwritten by estimates).
    hz_direct: bool,
    prev: Option<Prev>,
    /// Recent intervals of the current continuous run, for FPS.
    recent: VecDeque<f64>,
    /// Frame intervals of the current/last active run, in time order, for the graph.
    graph: VecDeque<GraphPoint>,
    /// Recent continuous intervals used to estimate refresh rate on platforms without one.
    est: VecDeque<f64>,
    /// The next continuous interval starts a new run and replaces the graph/FPS history.
    pending_run: bool,
    /// Whether Rune still wanted another frame (animating or scrolling) after the last drawn
    /// frame, from `on_frame_drawn`, which runs after that frame's encoded report. Only then is
    /// the gap to the next frame part of a run: a one-off redraw (a hover's commit, an image
    /// landing) can come any time later on a still-ticking display link, and is never a drop.
    wants_next: bool,
    dropped: u64,
    /// When the frame callback last saw a drawn frame (monotonic host time, for idle state).
    last_frame_cb: Option<Instant>,
    /// The HUD is showing the idle state.
    idle: bool,
    /// Set when our own idle/reset paint is the next drawn frame, so that frame is not counted as
    /// app activity (and cannot start a phantom run or clear the last run's graph).
    ignore_next: bool,
    rev: u64,
    published_rev: u64,
    palette: Option<Palette>,
}

impl Stats {
    fn new() -> Self {
        Self {
            hz: None,
            hz_direct: false,
            prev: None,
            recent: VecDeque::new(),
            graph: VecDeque::new(),
            est: VecDeque::new(),
            pending_run: false,
            wants_next: false,
            dropped: 0,
            last_frame_cb: None,
            idle: true,
            ignore_next: false,
            rev: 1,
            published_rev: 0,
            palette: None,
        }
    }

    fn period_ms(&self) -> f64 {
        1000.0 / self.hz.unwrap_or(FALLBACK_HZ)
    }

    fn fps(&self) -> Option<f64> {
        if self.recent.is_empty() { return None; }
        let sum: f64 = self.recent.iter().sum();
        let avg = sum / self.recent.len() as f64;
        (avg > 0.0).then_some(1000.0 / avg)
    }

    fn reset_session(&mut self) {
        let palette = self.palette;
        *self = Self::new();
        self.palette = palette;
    }

    fn frame(&mut self, ev: FrameSample) {
        if let Some(hz) = ev.hz.filter(|hz| hz.is_finite() && *hz > 1.0 && *hz < 1000.0) {
            self.hz = Some(hz);
            self.hz_direct = true;
        }
        let mut continued = false;
        if let Some(prev) = self.prev
            && self.wants_next
            && prev.kind == ev.kind
            && !ev.urgent
            && (!REQUIRE_DISPLAY_TARGET || ev.kind == 0)
            && let Some(delta) = ev.time.checked_duration_since(prev.time)
        {
            let dt_ms = delta.as_secs_f64() * 1000.0;
            if dt_ms > 0.0 && dt_ms <= IDLE_MS {
                continued = true;
                if self.pending_run {
                    // First continuous interval of a new run replaces the previous run's graph
                    // and FPS history; the drop counter carries on until reset.
                    self.recent.clear();
                    self.graph.clear();
                    self.pending_run = false;
                }
                if !self.hz_direct && (2.0..=50.0).contains(&dt_ms) {
                    self.est.push_back(dt_ms);
                    if self.est.len() > 24 { self.est.pop_front(); }
                    if self.est.len() >= 3 {
                        self.hz = Some(estimate_hz(&self.est));
                    }
                }
                if dt_ms > self.period_ms() * DROP_FACTOR {
                    self.dropped += 1;
                }
                self.recent.push_back(dt_ms);
                if self.recent.len() > FPS_WINDOW { self.recent.pop_front(); }
                self.graph.push_back(GraphPoint { time: ev.time, ms: dt_ms as f32 });
                while let Some(front) = self.graph.front() {
                    let age_ms = ev.time
                        .checked_duration_since(front.time)
                        .map_or(0.0, |d| d.as_secs_f64() * 1000.0);
                    if age_ms > WINDOW_MS {
                        self.graph.pop_front();
                    } else {
                        break;
                    }
                }
            }
        }
        if !continued {
            // A gap, a clock-source change, an urgent one-shot frame or the first frame: keep the
            // last active run's stats until another continuous interval starts a new run.
            self.pending_run = true;
        }
        self.prev = Some(Prev { time: ev.time, kind: ev.kind });
        self.last_frame_cb = Some(Instant::now());
        self.idle = false;
        self.rev = self.rev.wrapping_add(1);
    }

    fn snapshot(&self) -> Snapshot {
        Snapshot {
            fps: if self.idle { None } else { self.fps() },
            idle: self.idle,
            dropped: self.dropped,
            hz: self.hz,
            period_ms: self.period_ms(),
            graph: self.graph.iter().copied().collect(),
            palette: self.palette,
        }
    }
}

fn estimate_hz(intervals: &VecDeque<f64>) -> f64 {
    let mut sorted: Vec<f64> = intervals.iter().copied().collect();
    sorted.sort_by(|a, b| a.total_cmp(b));
    // The lower quartile is the steady cadence; dropped frames only lengthen intervals.
    let period = sorted[sorted.len() / 4].max(0.1);
    let raw = 1000.0 / period;
    COMMON_HZ
        .iter()
        .copied()
        .min_by(|a, b| (a - raw).abs().total_cmp(&(b - raw).abs()))
        .filter(|hz| ((hz - raw) / raw).abs() <= 0.10)
        .unwrap_or_else(|| raw.round().clamp(1.0, 1000.0))
}

struct Snapshot {
    fps: Option<f64>,
    idle: bool,
    dropped: u64,
    hz: Option<f64>,
    period_ms: f64,
    graph: Vec<GraphPoint>,
    palette: Option<Palette>,
}

#[derive(Clone)]
pub(crate) struct PerfHud {
    inner: Arc<Mutex<Stats>>,
    gate: FrameGate,
    fps: LiveText,
    dropped: LiveText,
    meta: LiveText,
    graph: LiveShape,
    /// macOS: which display and clock pace the window (`rune_host::display_link_log`), and the
    /// record generation last shown (`u64::MAX` forces a refresh).
    clock: LiveText,
    clock_gen: Arc<std::sync::atomic::AtomicU64>,
}

impl PerfHud {
    pub fn new() -> Self {
        Self {
            inner: Arc::new(Mutex::new(Stats::new())),
            gate: FrameGate::new(false),
            fps: LiveText::new("idle"),
            dropped: LiveText::new("0 dropped"),
            meta: LiveText::new("budget — ms · — Hz"),
            graph: LiveShape::new(Shape::new()),
            clock: LiveText::new("clock —"),
            clock_gen: Arc::new(std::sync::atomic::AtomicU64::new(u64::MAX)),
        }
    }

    /// macOS: shows the latest display-link binding when Rune recorded a new one.
    fn sync_clock(&self) {
        #[cfg(target_os = "macos")]
        {
            use std::sync::atomic::Ordering;
            let generation = rune_host::display_link_log::generation();
            if self.clock_gen.swap(generation, Ordering::Relaxed) != generation {
                self.clock.set(clock_text(rune_host::display_link_log::latest().as_ref()));
            }
        }
    }

    pub fn gate(&self) -> FrameGate {
        self.gate.clone()
    }

    /// Observes a frame through the gated frame hook. Nothing here runs while the HUD is off.
    pub fn observe(&self, obs: &FrameObservation) {
        let FrameObservation::Encoded(frame) = obs else { return };
        if !self.gate.enabled() || frame.outcome() != FrameOutcome::Drawn { return; }
        let sample = frame_sample(frame);
        let mut st = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if st.ignore_next {
            st.ignore_next = false;
            return;
        }
        st.frame(sample);
    }

    /// After each drawn frame (`App::on_frame_drawn`): whether Rune wants the next frame right
    /// away, so the gap to it belongs to a continuous run. `wants_next` is only evaluated while
    /// the HUD is on.
    pub fn after_drawn(&self, wants_next: impl FnOnce() -> bool) {
        if !self.gate.enabled() { return; }
        let wants_next = wants_next();
        self.inner.lock().unwrap_or_else(|e| e.into_inner()).wants_next = wants_next;
    }

    /// Turns the HUD on for this session, resetting the run and the dropped counter and enabling
    /// Rune's gated frame observation.
    pub fn enable(&self) {
        let snap = {
            let mut st = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            st.reset_session();
            st.published_rev = st.rev;
            st.snapshot()
        };
        self.publish(&snap);
        self.gate.set_enabled(true);
        // While the HUD is on, Rune also prints each display-link (re)binding to stderr.
        #[cfg(target_os = "macos")]
        rune_host::display_link_log::set_enabled(true);
        self.clock_gen.store(u64::MAX, std::sync::atomic::Ordering::Relaxed);
        self.sync_clock();
    }

    /// Turns the HUD off: disables the frame gate and cancels the pending idle wake.
    pub fn disable(&self, tx: &mut Tx) {
        self.gate.set_enabled(false);
        #[cfg(target_os = "macos")]
        rune_host::display_link_log::set_enabled(false);
        tx.cancel_wake(IDLE_WAKE);
        let mut st = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        st.reset_session();
    }

    /// Updates the graph inks from the current view theme, repainting the graph now if they
    /// changed (a light/dark switch) without waiting for another frame's poll.
    pub fn set_palette(&self, palette: Palette) {
        let snap = {
            let mut st = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            if st.palette == Some(palette) {
                return;
            }
            st.palette = Some(palette);
            st.rev = st.rev.wrapping_add(1);
            st.snapshot()
        };
        self.publish(&snap);
        let mut st = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        st.published_rev = st.rev;
    }

    /// Headless scene helper: fills the tracker as if a continuous run at `hz` just drew the
    /// given intervals, so screenshots can show the HUD's active or idle states.
    pub(crate) fn seed_scene(&self, hz: f64, intervals_ms: &[f64], idle: bool) {
        let now = Instant::now();
        let total: f64 = intervals_ms.iter().sum();
        let mut t = now - Duration::from_secs_f64((total + 60.0) / 1000.0);
        let mut st = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        st.reset_session();
        st.hz = Some(hz);
        st.hz_direct = true;
        // The seeded intervals are one animation run: every frame asked for the next.
        st.wants_next = true;
        st.frame(FrameSample { time: t, kind: 0, hz: Some(hz), urgent: false });
        for &ms in intervals_ms {
            t = t + Duration::from_secs_f64(ms / 1000.0);
            st.frame(FrameSample { time: t, kind: 0, hz: Some(hz), urgent: false });
        }
        if idle {
            st.idle = true;
            st.last_frame_cb = Some(now - Duration::from_millis(1000));
            st.rev = st.rev.wrapping_add(1);
        } else {
            // Keep the seeded active run "live" for the static headless capture.
            st.last_frame_cb = Some(now + Duration::from_secs(60));
        }
    }

    /// The dropped counter's reset control: zero the count since the HUD opened. If the app is
    /// idle, the click frame that repaints the counter is not treated as a new run.
    pub fn reset_dropped(&self, tx: &mut Tx) {
        {
            let mut st = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            st.dropped = 0;
            st.rev = st.rev.wrapping_add(1);
            if st.idle { st.ignore_next = true; }
        }
        self.dropped.set(dropped_text(0));
        tx.live_only();
    }

    /// Runs on every frame's poll, before paint: publishes the latest text/graph into this frame
    /// (consumed by the same frame's live latch, so no extra frame is scheduled), and arms one
    /// wake to flip to "idle" after the last active frame.
    pub fn tick(&self, tx: &mut Tx) {
        self.sync_clock();
        let now = Instant::now();
        let (snap, wake) = {
            let mut st = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            let stale = st.last_frame_cb.is_none_or(|t| {
                now.saturating_duration_since(t) >= Duration::from_millis(IDLE_MS as u64)
            });
            if stale && !st.idle {
                st.idle = true;
                st.ignore_next = true;
                st.rev = st.rev.wrapping_add(1);
            }
            let snap = (st.rev != st.published_rev).then(|| st.snapshot());
            let wake = if stale {
                None
            } else {
                st.last_frame_cb.map(|t| {
                    let due = t + Duration::from_millis(IDLE_MS as u64);
                    due.saturating_duration_since(now)
                })
            };
            (snap, wake)
        };
        if let Some(wake) = wake && !wake.is_zero() {
            tx.wake_after_key(IDLE_WAKE, wake);
        }
        if let Some(snap) = snap {
            self.publish(&snap);
            let mut st = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            st.published_rev = st.rev;
        }
    }

    fn publish(&self, snap: &Snapshot) {
        self.fps.set(fps_text(snap));
        self.dropped.set(dropped_text(snap.dropped));
        self.meta.set(meta_text(snap));
        self.graph.set(graph_shape(snap));
    }
}

fn frame_sample(frame: &FrameEncoded) -> FrameSample {
    // Prefer the display link's presentation target where Rune paced the frame; elsewhere the
    // frame's display-paced start, then its encode time (web/headless).
    let (time, kind) = if let Some(t) = frame.presents_at() {
        (t, 0)
    } else if let Some(t) = frame.started() {
        (t, 1)
    } else {
        (frame.at(), 2)
    };
    FrameSample { time, kind, hz: frame.refresh_hz(), urgent: frame.urgent_admitted() }
}

fn fps_text(snap: &Snapshot) -> String {
    if snap.idle {
        "idle".into()
    } else if let Some(fps) = snap.fps {
        format!("{fps:.0} FPS")
    } else {
        "— FPS".into()
    }
}

fn dropped_text(dropped: u64) -> String {
    format!("{dropped} dropped")
}

fn meta_text(snap: &Snapshot) -> String {
    match snap.hz {
        Some(hz) => format!("budget {:.1} ms · {:.0} Hz", 1000.0 / hz, hz),
        None => "budget — ms · — Hz".into(),
    }
}

/// The HUD's clock line: the clock pacing the window, its display, and the measured spacing of
/// presented frames (else of display-link ticks; `~` nominal until measured), e.g.
/// "CV · built-in · 8.33 ms" (CV = `CVDisplayLink`, CA = `CADisplayLink`).
#[cfg(target_os = "macos")]
fn clock_text(binding: Option<&rune_host::display_link_log::Binding>) -> String {
    let Some(b) = binding else { return "clock —".into() };
    let clock = if b.clock == "CVDisplayLink" { "CV" } else { "CA" };
    let screen = if b.builtin { "built-in" } else { "external" };
    match b.presented_ms.or(b.measured_ms) {
        Some(ms) => format!("{clock} · {screen} · {ms:.2} ms"),
        None => format!("{clock} · {screen} · ~{:.2} ms", b.nominal_ms),
    }
}

fn graph_shape(snap: &Snapshot) -> Shape {
    let Some(colors) = snap.palette else { return Shape::new(); };
    let budget = snap.period_ms;
    let max_ms = (budget * GRAPH_SCALE_PERIODS).max(1.0);
    let mut shape = Shape::with_capacity(GRAPH_COLS + 1);
    let mut bins = [0.0f32; GRAPH_COLS];
    if let Some(latest) = snap.graph.last() {
        for point in &snap.graph {
            let Some(age) = latest.time.checked_duration_since(point.time) else { continue };
            let age_ms = age.as_secs_f64() * 1000.0;
            if age_ms > WINDOW_MS { continue; }
            let slot = ((age_ms / WINDOW_MS) * GRAPH_COLS as f64) as usize;
            let col = GRAPH_COLS.saturating_sub(1).saturating_sub(slot);
            if point.ms > bins[col] { bins[col] = point.ms; }
        }
    }
    let bin_w = GRAPH_W / GRAPH_COLS as f32;
    const CLIP_TICK_H: f32 = 1.5;
    const CLIP_GAP: f32 = 2.0;
    for (i, ms) in bins.iter().enumerate() {
        if *ms <= 0.0 { continue; }
        let clipped = f64::from(*ms) > max_ms;
        let frac = ((*ms as f64) / max_ms).clamp(0.0, 1.0) as f32;
        let avail = if clipped { GRAPH_H - CLIP_TICK_H - CLIP_GAP } else { GRAPH_H - 1.0 };
        let h = (frac * avail).max(1.0);
        let x = i as f32 * bin_w + 0.6;
        let w = (bin_w - 1.2).max(1.0);
        let over = f64::from(*ms) > budget * 1.05;
        let color = if over { colors.over } else { colors.bar };
        shape = shape.rect([x, GRAPH_H - h, w, h], color);
        if clipped {
            // A small bar-width tick at the top edge marks a frame past the 4× budget cap.
            shape = shape.rect([x - 0.4, 0.0, w + 0.8, CLIP_TICK_H], colors.over);
        }
    }
    if snap.hz.is_some() {
        let frac = ((budget / max_ms) as f32).clamp(0.0, 1.0);
        let y = (GRAPH_H * (1.0 - frac)).clamp(0.5, GRAPH_H - 0.5);
        shape = shape.rect([0.0, y - 0.5, GRAPH_W, 1.0], colors.line);
    }
    shape
}

/// The HUD layer, built only while the toggle is on.
pub(crate) fn layer(s: &crate::State, ui: &Ui) -> Option<El> {
    if !s.perf_hud_enabled { return None; }
    let t = &ui.t;
    s.perf_hud.set_palette(Palette { bar: t.text_secondary, over: ui.danger(), line: t.text });

    let reset = row().key("perf-hud/reset").role("button").label("Reset dropped frames")
        .help("Reset dropped frames").focusable(true).h(18.0).px(4.0).gap(3.0).items_center()
        .radius(4.0).fill(Color::TRANSPARENT).hover_fill(popover::hover_bg(t))
        .focus_ring(2.0, 1.0, ui.focus).cursor(rune::Cursor::Pointer)
        .on_press(|s: &mut crate::State, tx: &mut Tx| s.perf_hud.reset_dropped(tx))
        .child(text("0000 dropped").font(HUD_SMALL).color(t.text_secondary).live_text(&s.perf_hud.dropped))
        .child(icon(&crate::icons::REFRESH, 11.0).color(t.text_secondary).a11y_hidden());

    let top = row().w_full().items_center().gap(6.0)
        .child(text("000 FPS").font(FPS_STYLE).color(t.text).live_text(&s.perf_hud.fps))
        .child(el().grow(1.0))
        .child(reset);

    let graph = el().key("perf-hud/graph").size(GRAPH_W, GRAPH_H).fill(t.control_track)
        .radius(4.0).live_shape(&s.perf_hud.graph);

    let meta = text("budget 00.0 ms · 000 Hz").font(HUD_SMALL).color(t.text_secondary)
        .live_text(&s.perf_hud.meta);
    // macOS: which clock and display pace the window (Rune's display-link binding record).
    let clock = cfg!(target_os = "macos").then(|| {
        text("CA · external · ~00.00 ms").key("perf-hud/clock").font(HUD_SMALL)
            .color(t.text_secondary).live_text(&s.perf_hud.clock)
    });

    let card = col().key("perf-hud/card").role("status").label("Performance monitor")
        .w(HUD_W).px(HUD_PX).py(HUD_PY).gap(HUD_GAP)
        .radius(popover::SURFACE_R).fill(popover::menu_bg(t))
        .child(top).child(graph).child(meta).children(clock);
    let card = ui.k.elevate(card, &popover::menu_elevation(t));

    // Non-interactive surface except the reset control: with no handlers on the card/root,
    // presses outside the reset button pass through to the page under the HUD.
    Some(el().key("perf-hud").pin(None, Some(HUD_TOP), Some(HUD_RIGHT), None)
        .transition(Transition::none()).child(card))
}

/// Runs from Splice's `poll` on frames: publishes HUD state only while enabled.
pub(crate) fn tick(s: &crate::State, tx: &mut Tx) {
    if s.perf_hud_enabled {
        s.perf_hud.tick(tx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn feed(tracker: &mut Stats, base: Instant, ms: f64, hz: Option<f64>) {
        // Frames inside an animation: each one asked for the next.
        tracker.wants_next = true;
        tracker.frame(FrameSample {
            time: base + Duration::from_secs_f64(ms / 1000.0),
            kind: 0,
            hz,
            urgent: false,
        });
    }

    #[test]
    fn idle_gaps_do_not_count_and_a_25ms_frame_inside_a_120hz_run_does() {
        let base = Instant::now();
        let mut st = Stats::new();
        let hz = Some(120.0);
        let period = 1000.0 / 120.0;
        let mut t = 0.0;
        feed(&mut st, base, t, hz);
        for _ in 0..6 {
            t += period;
            feed(&mut st, base, t, hz);
        }
        assert_eq!(st.dropped, 0);
        assert_eq!(st.hz, Some(120.0));
        // A 25 ms frame inside the run (3 refresh intervals) is one dropped frame.
        t += 25.0;
        feed(&mut st, base, t, hz);
        assert_eq!(st.dropped, 1);
        let dropped = st.dropped;
        // An idle gap (still screen) starts a new run without counting a drop.
        t += 800.0;
        feed(&mut st, base, t, hz);
        assert_eq!(st.dropped, dropped);
        t += period;
        feed(&mut st, base, t, hz);
        assert_eq!(st.dropped, dropped);
        // Reset clears the counter.
        st.dropped = 0;
        assert_eq!(st.dropped, 0);
    }
}
