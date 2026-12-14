//! A scripted scroll and frame/memory probe for measuring the phone grids on a device.
//!
//! Dev builds only (`SPLICE_EDITION=dev`), and only when launched with `SPLICE_PERF` set, e.g.
//!
//! ```sh
//! xcrun devicectl device process launch --console --terminate-existing --device <udid> \
//!   --environment-variables '{"SPLICE_PERF":"scroll","SPLICE_PERF_SPEED":"3000"}' app.splice.ios.dev
//! ```
//!
//! It opens Movies, scrolls the grid at a constant speed (points per second) to the end of the
//! library and back to the top `SPLICE_PERF_CYCLES` times (default 2), and every two seconds
//! prints one `PERF` line to stderr: frames, frame-interval percentiles, how many intervals
//! missed a 120 Hz vsync, the process's physical footprint (what jetsam counts), the memory left
//! before the jetsam limit, decoded image count and bytes, and Rune's GPU image texture bytes.
//! A last `PERF total` line summarises the whole run. `SPLICE_PERF=idle` only logs (scroll by
//! hand).
//!
//! The frame clock is the one Rune hands `poll` at the start of each frame, so an interval of
//! 16.7 ms at 120 Hz is one dropped frame. Nothing here runs unless the variable is set.

use std::cell::{Cell, RefCell};

use crate::{Load, State, Tab as BrowseTab};

#[derive(Default)]
struct Probe {
    mode: Mode,
    speed: f32,
    cycles_left: u32,
    started: Option<f64>,
    last: Option<f64>,
    y: f32,
    dir: f32,
    /// Seconds the viewport has sat at its end while asked to go further.
    stuck: f64,
    window: Vec<f64>,
    all: Vec<f64>,
    window_start: f64,
    peak_footprint: u64,
    done: bool,
}

#[derive(Default, PartialEq, Clone, Copy)]
enum Mode { #[default] Off, Idle, Scroll }

thread_local! {
    static PROBE: RefCell<Probe> = RefCell::new(Probe::default());
    static POS: Cell<(f32, f32)> = const { Cell::new((0.0, 0.0)) };
}

/// The Movies scroll viewport's key (see `browse::library`).
pub const SCROLL_KEY: &str = "ios/scroll/movies";

pub fn init() {
    if !crate::edition::DEV { return; }
    let Ok(mode) = std::env::var("SPLICE_PERF") else { return };
    let env = |k: &str, d: f32| std::env::var(k).ok().and_then(|v| v.parse().ok()).unwrap_or(d);
    PROBE.with(|p| {
        let mut p = p.borrow_mut();
        p.mode = if mode == "idle" { Mode::Idle } else { Mode::Scroll };
        p.speed = env("SPLICE_PERF_SPEED", 3000.0);
        p.cycles_left = env("SPLICE_PERF_CYCLES", 2.0) as u32;
        p.dir = 1.0;
    });
    eprintln!("PERF start mode={mode}");
}

pub fn active() -> bool { PROBE.with(|p| p.borrow().mode != Mode::Off) }

/// The Movies viewport's `on_scroll_offset`: where it really is, and how far it can go.
pub fn observe(at: rune::ScrollPos) { POS.with(|c| c.set((at.offset[1], at.max[1]))); }

/// Runs from the app's `poll` at the start of every frame.
pub fn tick(s: &mut State, now: f64, tx: &mut rune::Tx) -> bool {
    let mode = PROBE.with(|p| p.borrow().mode);
    if mode == Mode::Off { return false; }
    let mut changed = false;
    if mode == Mode::Scroll && s.ios.tab != super::Tab::Movies && s.screen == crate::Screen::Main {
        super::select_tab(s, super::Tab::Movies, tx);
        changed = true;
    }
    let ready = s.tab == BrowseTab::Movies && crate::current_library(s)
        .and_then(|l| s.grids.get(&l.id))
        .is_some_and(|g| matches!(g, Load::Ready(_)));
    let (items, total) = crate::current_library(s).and_then(|l| match s.grids.get(&l.id) {
        Some(Load::Ready(g)) => Some((g.items.len(), g.total)),
        _ => None,
    }).unwrap_or((0, 0));
    let (offset, max) = POS.with(|c| c.get());
    let mut report = None;
    PROBE.with(|p| {
        let mut p = p.borrow_mut();
        if p.done { return; }
        if mode == Mode::Scroll && !ready { p.last = None; return; }
        let started = *p.started.get_or_insert(now);
        if p.window_start == 0.0 { p.window_start = now; }
        if let Some(last) = p.last {
            let dt = now - last;
            // A gap over a second is the app pausing (a sheet, the background), not a frame.
            if dt > 0.0 && dt < 1.0 { p.window.push(dt); p.all.push(dt); }
            if mode == Mode::Scroll {
                let step = (p.speed as f64 * dt.min(0.05)) as f32;
                p.y = (p.y + step * p.dir).max(0.0);
                let complete = items >= total;
                if p.dir > 0.0 && p.y > max + 2.0 {
                    p.y = p.y.min(max + 2.0);
                    if complete && offset >= max - 1.0 { p.stuck += dt; } else { p.stuck = 0.0; }
                    if p.stuck > 0.5 { p.dir = -1.0; p.stuck = 0.0; eprintln!("PERF turn at end y={offset:.0} items={items}"); }
                } else if p.dir < 0.0 && p.y <= 0.0 {
                    p.cycles_left = p.cycles_left.saturating_sub(1);
                    eprintln!("PERF back at top, cycles left {}", p.cycles_left);
                    if p.cycles_left == 0 { p.done = true; } else { p.dir = 1.0; }
                }
            }
        }
        p.last = Some(now);
        let fp = footprint();
        p.peak_footprint = p.peak_footprint.max(fp);
        if now - p.window_start >= 2.0 || p.done {
            let w = std::mem::take(&mut p.window);
            report = Some(format!("PERF t={:.0}s y={offset:.0}/{max:.0} items={items}/{total} {}", now - started, line(&w, fp, p.peak_footprint, s)));
            p.window_start = now;
        }
        if p.done {
            let all = std::mem::take(&mut p.all);
            eprintln!("PERF total {}", line(&all, fp, p.peak_footprint, s));
        }
    });
    if let Some(r) = report { eprintln!("{r}"); }
    let (y, scrolling) = PROBE.with(|p| { let p = p.borrow(); (p.y, p.mode == Mode::Scroll && !p.done && p.started.is_some()) });
    if scrolling {
        tx.scroll_to_instant(SCROLL_KEY, 0.0, y);
    }
    if !PROBE.with(|p| p.borrow().done) {
        // Keep frames coming even when nothing else moves.
        tx.wake_at(now);
    }
    changed
}

fn line(dts: &[f64], fp: u64, peak: u64, s: &State) -> String {
    let mut v: Vec<f64> = dts.iter().map(|d| d * 1000.0).collect();
    v.sort_by(|a, b| a.total_cmp(b));
    let pct = |q: f64| if v.is_empty() { 0.0 } else { v[((v.len() - 1) as f64 * q).round() as usize] };
    let span: f64 = v.iter().sum();
    // At 120 Hz a frame is 8.33 ms; anything past 1.5 frames missed at least one vsync. The
    // number of vsyncs missed is the interval in frames, less one.
    let missed: u64 = v.iter().map(|ms| ((ms / 8.333).round() as u64).saturating_sub(1)).sum();
    let hitches = v.iter().filter(|ms| **ms > 12.5).count();
    let decoded: u64 = s.images.values().map(|i| i.decoded_bytes() as u64).sum();
    let gpu = rune::ImageCache::gpu_stats();
    format!(
        "frames={} fps={:.1} p50={:.1} p95={:.1} p99={:.1} max={:.1}ms hitches={} missed_vsyncs={} footprint={}MB peak={}MB avail={}MB images={} decoded={}MB gpu_img={}MB",
        v.len(), if span > 0.0 { v.len() as f64 * 1000.0 / span } else { 0.0 },
        pct(0.5), pct(0.95), pct(0.99), v.last().copied().unwrap_or(0.0), hitches, missed,
        fp >> 20, peak >> 20, available() >> 20, s.images.len(), decoded >> 20,
        (gpu.resident_bytes + gpu.volatile_bytes + gpu.tail_bytes + gpu.unmanaged_bytes) >> 20,
    )
}

unsafe extern "C" {
    static mach_task_self_: u32;
    fn task_info(task: u32, flavor: i32, info: *mut u64, count: *mut u32) -> i32;
    fn os_proc_available_memory() -> usize;
}

/// The process's physical footprint (`task_vm_info.phys_footprint`): what jetsam compares with
/// the app's memory limit.
pub fn footprint() -> u64 {
    const TASK_VM_INFO: i32 = 22;
    let mut buf = [0u64; 64];
    let mut count = (std::mem::size_of_val(&buf) / 4) as u32;
    // SAFETY: `task_info` writes at most `count` natural_t words into `buf`, which holds them.
    let kr = unsafe { task_info(mach_task_self_, TASK_VM_INFO, buf.as_mut_ptr(), &mut count) };
    // phys_footprint follows 18 64-bit fields (and two 32-bit ones packed as one) in task_vm_info.
    if kr == 0 { buf[18] } else { 0 }
}

/// Bytes the process can still allocate before jetsam ends it.
pub fn available() -> u64 {
    // SAFETY: a plain libsystem query with no arguments (iOS 13+).
    unsafe { os_proc_available_memory() as u64 }
}
