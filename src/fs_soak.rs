//! Dev-only full-screen soak test (`SPLICE_FS_SOAK=<cycles>`).
//!
//! Compiled only into `SPLICE_EDITION=dev` macOS builds. It drives the player's real full-screen
//! request/close/jump APIs from the app's own UI update loop (no synthetic input) and logs
//! progress/heartbeats to `SPLICE_FS_SOAK_LOG` for the external laptop test script.
#![allow(unsafe_code)]

use crate::State;
use rune::{AppHandle, Tx};
use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

static SOAK: OnceLock<Mutex<Soak>> = OnceLock::new();
static PENDING: AtomicBool = AtomicBool::new(false);
static FINISHED: AtomicBool = AtomicBool::new(false);

const ITEM: &str = "s1-1-1";

pub fn init(handle: AppHandle<State>) {
    let Ok(spec) = std::env::var("SPLICE_FS_SOAK") else { return };
    if spec.is_empty() || spec == "0" { return; }
    let total = spec.parse::<usize>().unwrap_or(100).clamp(1, 500);
    let settle_ms = std::env::var("SPLICE_FS_SOAK_SETTLE_MS").ok().and_then(|v| v.parse().ok()).unwrap_or(700u64);
    let timeout_ms = std::env::var("SPLICE_FS_SOAK_TIMEOUT_MS").ok().and_then(|v| v.parse().ok()).unwrap_or(5000u64);
    let trigger_ms = std::env::var("SPLICE_FS_SOAK_TRIGGER_MS").ok().and_then(|v| v.parse().ok()).unwrap_or(70u64);
    let log_path = std::env::var_os("SPLICE_FS_SOAK_LOG").map(PathBuf::from);
    let file = log_path.as_ref().and_then(|p| OpenOptions::new().create(true).append(true).open(p).ok());
    let mut soak = Soak {
        total,
        cycle: 0,
        scenario: scenario_for(0),
        phase: Phase::Boot,
        log: Log { file, path: log_path },
        failures: 0,
        settle: Duration::from_millis(settle_ms),
        timeout: Duration::from_millis(timeout_ms),
        trigger: Duration::from_millis(trigger_ms),
        last_hb: Instant::now(),
        prev_item: None,
        play_requested: false,
        cleanup_requested: false,
        cleanup_at: None,
        error_reported: false,
        dirty: false,
    };
    soak.log.line(format_args!("START cycles={total} settle={settle_ms}ms timeout={timeout_ms}ms trigger={trigger_ms}ms"));
    let _ = SOAK.set(Mutex::new(soak));

    std::thread::Builder::new().name("splice-fs-soak".into()).spawn(move || {
        // Let the window, first frame and on_ready setup settle before booting the session.
        std::thread::sleep(Duration::from_millis(900));
        while !FINISHED.load(Ordering::Acquire) {
            if PENDING.swap(true, Ordering::AcqRel) {
                std::thread::sleep(Duration::from_millis(20));
                continue;
            }
            let h = handle.clone();
            h.update_if(move |s, tx| {
                let mut dirty = false;
                if let Some(soak) = SOAK.get() {
                    let mut soak = soak.lock().unwrap_or_else(|e| e.into_inner());
                    dirty = soak.step(s, tx);
                }
                PENDING.store(false, Ordering::Release);
                dirty
            });
            std::thread::sleep(Duration::from_millis(25));
        }
    }).ok();
}

fn scenario_for(cycle: usize) -> Scenario {
    match cycle % 6 {
        0 | 1 => Scenario::Normal,
        2 => Scenario::RapidEnterCancel,
        3 => Scenario::RapidExitCancel,
        4 => Scenario::StopDuringExit,
        _ => Scenario::NextDuringExit,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Scenario {
    Normal,
    RapidEnterCancel,
    RapidExitCancel,
    StopDuringExit,
    NextDuringExit,
}

impl Scenario {
    fn label(self) -> &'static str {
        match self {
            Self::Normal => "normal",
            Self::RapidEnterCancel => "rapid-enter-cancel",
            Self::RapidExitCancel => "rapid-exit-cancel",
            Self::StopDuringExit => "stop-during-exit",
            Self::NextDuringExit => "next-during-exit",
        }
    }
}

#[derive(Clone, Copy)]
enum Phase {
    Boot,
    Prepare { since: Instant },
    Entering { since: Instant, scenario: Scenario },
    SettleFull { until: Instant, scenario: Scenario },
    RapidEnterWait { since: Instant, second_at: Instant, second_sent: bool, settle_until: Option<Instant> },
    RapidExitWait { since: Instant, second_at: Instant, second_sent: bool, settle_until: Option<Instant> },
    Exiting { since: Instant, scenario: Scenario, triggered: bool },
    SettleWindowed { until: Instant, scenario: Scenario },
    Hold { until: Instant },
    Done,
}

struct Log {
    file: Option<File>,
    path: Option<PathBuf>,
}

struct Soak {
    total: usize,
    cycle: usize,
    scenario: Scenario,
    phase: Phase,
    log: Log,
    failures: usize,
    settle: Duration,
    timeout: Duration,
    trigger: Duration,
    last_hb: Instant,
    prev_item: Option<String>,
    play_requested: bool,
    cleanup_requested: bool,
    cleanup_at: Option<Instant>,
    error_reported: bool,
    dirty: bool,
}

impl Log {
    fn line(&mut self, args: std::fmt::Arguments<'_>) {
        let ms = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0u128, |d| d.as_millis());
        let line = format!("FS_SOAK {}.{:03} {args}\n", ms / 1000, ms % 1000);
        if let Some(f) = self.file.as_mut() {
            let _ = f.write_all(line.as_bytes());
            let _ = f.flush();
        } else if let Some(path) = self.path.as_ref() {
            if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(path) {
                let _ = f.write_all(line.as_bytes());
            }
        } else {
            eprint!("{line}");
        }
    }
}

fn epoch_ms() -> u128 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis())
}

impl Soak {
    fn heartbeat(&mut self, now: Instant, tag: &str, playing: &str) {
        if now.duration_since(self.last_hb) < Duration::from_millis(350) { return; }
        self.last_hb = now;
        let cycle = self.cycle;
        let scenario = self.scenario.label();
        let full = app_full_screen();
        let total = self.total;
        self.log.line(format_args!("HB unix_ms={} cycle={cycle}/{total} scenario={scenario} phase={tag} app_full={full} playing={playing}", epoch_ms()));
    }

    fn stuck(&mut self, tx: &mut Tx, msg: &str) {
        let cycle = self.cycle;
        let scenario = self.scenario.label();
        let phase = self.phase_label();
        let full = app_full_screen();
        let total = self.total;
        self.log.line(format_args!("STUCK cycle={cycle}/{total} scenario={scenario} phase={phase} app_full={full} {msg}"));
        self.phase = Phase::Hold { until: Instant::now() + Duration::from_secs(30) };
        let _ = tx;
    }

    fn fail(&mut self, msg: &str) {
        self.failures += 1;
        let cycle = self.cycle;
        let scenario = self.scenario.label();
        let total = self.total;
        self.log.line(format_args!("FAIL cycle={cycle}/{total} scenario={scenario} {msg}"));
    }

    fn phase_label(&self) -> &'static str {
        match self.phase {
            Phase::Boot => "boot",
            Phase::Prepare { .. } => "prepare",
            Phase::Entering { .. } => "entering",
            Phase::SettleFull { .. } => "settle-full",
            Phase::RapidEnterWait { .. } => "rapid-enter-wait",
            Phase::RapidExitWait { .. } => "rapid-exit-wait",
            Phase::Exiting { .. } => "exiting",
            Phase::SettleWindowed { .. } => "settle-windowed",
            Phase::Hold { .. } => "hold-stuck",
            Phase::Done => "done",
        }
    }

    fn ensure_player(&mut self, s: &mut State, tx: &mut Tx, since: Instant, now: Instant) -> bool {
        if s.session.is_none() {
            if now.duration_since(since) > Duration::from_secs(15) {
                self.stuck(tx, "test sign-in/session did not become ready");
            }
            return false;
        }
        let current_id = s.playing.as_ref().map(|p| p.item_id.as_str());
        let need_play = current_id != Some(ITEM);
        if need_play {
            if !self.play_requested {
                self.play_requested = true;
                let cycle = self.cycle;
                self.log.line(format_args!("cycle={cycle} open player item={ITEM}"));
                self.dirty = true;
                crate::playback::play(s, ITEM.into(), "Soak".into(), String::new(), 0.0);
            }
            if now.duration_since(since) > Duration::from_secs(15) {
                self.stuck(tx, "player did not open/load");
            }
            return false;
        }
        let ready = match s.playing.as_ref() {
            None => false,
            Some(p) => {
                if let Some(e) = &p.error {
                    if !self.error_reported {
                        self.error_reported = true;
                        self.fail(&format!("player error: {e}"));
                    }
                    return false;
                }
                let loaded = p.player.is_some() && p.snap.loaded;
                match self.scenario {
                    Scenario::NextDuringExit => loaded && p.next().is_some() && p.queue.len() > 1,
                    _ => loaded,
                }
            }
        };
        if !ready {
            if now.duration_since(since) > Duration::from_secs(15) {
                self.stuck(tx, "player did not finish loading / populate queue");
            }
            return false;
        }
        // Keep the generated test clip away from EOF during long normal cycles.
        if let Some(p) = s.playing.as_ref()
            && p.snap.time > 180.0
        {
            self.dirty = true;
            crate::playback::seek_to(s, 0.0);
        }
        true
    }

    fn advance_cycle(&mut self, tx: &mut Tx, now: Instant) {
        self.cycle += 1;
        self.play_requested = false;
        self.cleanup_requested = false;
        self.cleanup_at = None;
        self.error_reported = false;
        if self.cycle >= self.total {
            let (cycles, failures) = (self.cycle, self.failures);
            self.log.line(format_args!("DONE cycles={cycles} failures={failures}"));
            self.phase = Phase::Done;
            FINISHED.store(true, Ordering::Release);
            tx.quit();
        } else {
            self.scenario = scenario_for(self.cycle);
            self.phase = Phase::Prepare { since: now };
        }
    }

    fn step(&mut self, s: &mut State, tx: &mut Tx) -> bool {
        let now = Instant::now();
        self.dirty = false;
        let tag = self.phase_label();
        let playing_id = s.playing.as_ref().map_or("none", |p| p.item_id.as_str()).to_string();
        self.heartbeat(now, tag, &playing_id);

        match self.phase {
            Phase::Boot => {
                self.dirty = true;
                crate::scene_session(s);
                s.sync = false;
                self.scenario = scenario_for(self.cycle);
                self.log.line(format_args!("boot session screen={:?} cycles={}", s.screen, self.total));
                self.phase = Phase::Prepare { since: now };
            }
            Phase::Prepare { since } => {
                // Leave any previous full-screen state behind before opening the player, so a
                // player opened after an earlier failure never inherits a full-screen window.
                if app_full_screen() {
                    if !self.cleanup_requested {
                        self.cleanup_requested = true;
                        self.cleanup_at = Some(now);
                        self.dirty = true;
                        self.log.line(format_args!("cycle={} cleanup request exit", self.cycle));
                        tx.set_full_screen(false);
                    }
                    let at = self.cleanup_at.unwrap_or(now);
                    if now.duration_since(at) > self.timeout {
                        self.stuck(tx, "cleanup exit did not leave full screen");
                    }
                    return self.dirty;
                }
                if !self.ensure_player(s, tx, since, now) { return self.dirty; }
                self.log.line(format_args!("cycle={} scenario={} request enter", self.cycle, self.scenario.label()));
                self.dirty = true;
                crate::playback::toggle_full_screen(s, tx);
                match self.scenario {
                    Scenario::RapidEnterCancel => {
                        let at = now + Duration::from_millis(35);
                        self.phase = Phase::RapidEnterWait { since: now, second_at: at, second_sent: false, settle_until: None };
                    }
                    _ => {
                        self.phase = Phase::Entering { since: now, scenario: self.scenario };
                    }
                }
            }
            Phase::Entering { since, scenario } => {
                if app_full_screen() {
                    self.log.line(format_args!("cycle={} scenario={} full reached", self.cycle, scenario.label()));
                    self.phase = Phase::SettleFull { until: now + self.settle, scenario };
                } else if now.duration_since(since) > self.timeout {
                    self.stuck(tx, "enter timeout (AppKit still windowed)");
                }
            }
            Phase::SettleFull { until, scenario } => {
                if now < until { return self.dirty; }
                if !app_full_screen() {
                    self.fail("full screen did not remain after enter settle");
                    self.phase = Phase::SettleWindowed { until: now + self.settle, scenario };
                    return self.dirty;
                }
                match scenario {
                    Scenario::RapidExitCancel => {
                        self.log.line(format_args!("cycle={} scenario={} request exit (rapid first)", self.cycle, scenario.label()));
                        self.dirty = true;
                        crate::playback::toggle_full_screen(s, tx);
                        let at = now + Duration::from_millis(35);
                        self.phase = Phase::RapidExitWait { since: now, second_at: at, second_sent: false, settle_until: None };
                    }
                    Scenario::Normal | Scenario::StopDuringExit | Scenario::NextDuringExit => {
                        self.prev_item = s.playing.as_ref().map(|p| p.item_id.clone());
                        self.log.line(format_args!("cycle={} scenario={} request exit", self.cycle, scenario.label()));
                        self.dirty = true;
                        crate::playback::toggle_full_screen(s, tx);
                        self.phase = Phase::Exiting { since: now, scenario, triggered: scenario == Scenario::Normal };
                    }
                    Scenario::RapidEnterCancel => {
                        // Not expected: RapidEnterCancel never settles in full first.
                        self.phase = Phase::SettleWindowed { until: now + self.settle, scenario };
                    }
                }
            }
            Phase::RapidEnterWait { since, second_at, second_sent, settle_until } => {
                if !second_sent {
                    if now >= second_at {
                        self.log.line(format_args!("cycle={} scenario=rapid-enter-cancel request exit (rapid second)", self.cycle));
                        self.dirty = true;
                        crate::playback::toggle_full_screen(s, tx);
                        self.phase = Phase::RapidEnterWait {
                            since, second_at, second_sent: true,
                            settle_until: Some(now + self.settle),
                        };
                    } else if now.duration_since(since) > self.timeout {
                        self.stuck(tx, "rapid enter-cancel timed out before second request");
                    }
                } else if let Some(until) = settle_until {
                    if now >= until {
                        if app_full_screen() {
                            self.fail("rapid enter-cancel ended full screen");
                        } else {
                            self.log.line(format_args!("cycle={} scenario=rapid-enter-cancel ok (windowed)", self.cycle));
                        }
                        self.advance_cycle(tx, now);
                    } else if now.duration_since(since) > self.timeout + self.settle {
                        self.stuck(tx, "rapid enter-cancel stuck");
                    }
                }
            }
            Phase::RapidExitWait { since, second_at, second_sent, settle_until } => {
                if !second_sent {
                    if now >= second_at {
                        self.log.line(format_args!("cycle={} scenario=rapid-exit-cancel request enter (rapid second)", self.cycle));
                        self.dirty = true;
                        crate::playback::toggle_full_screen(s, tx);
                        self.phase = Phase::RapidExitWait {
                            since, second_at, second_sent: true,
                            settle_until: Some(now + self.settle + self.settle),
                        };
                    } else if now.duration_since(since) > self.timeout {
                        self.stuck(tx, "rapid exit-cancel timed out before second request");
                    }
                } else if let Some(until) = settle_until {
                    if now >= until {
                        if app_full_screen() {
                            self.log.line(format_args!("cycle={} scenario=rapid-exit-cancel ok (full)", self.cycle));
                            self.log.line(format_args!("cycle={} scenario=rapid-exit-cancel cleanup request exit", self.cycle));
                            self.dirty = true;
                            crate::playback::toggle_full_screen(s, tx);
                            // Cleanup exit; use Normal's settle-windowed cycle completion.
                            self.scenario = Scenario::Normal;
                            self.phase = Phase::Exiting { since: now, scenario: Scenario::Normal, triggered: true };
                        } else {
                            self.fail("rapid exit-cancel ended windowed");
                            self.advance_cycle(tx, now);
                        }
                    } else if now.duration_since(since) > self.timeout + self.settle * 2 {
                        self.stuck(tx, "rapid exit-cancel stuck");
                    }
                }
            }
            Phase::Exiting { since, scenario, triggered } => {
                let mut triggered = triggered;
                if !triggered && now.duration_since(since) >= self.trigger {
                    triggered = true;
                    self.phase = Phase::Exiting { since, scenario, triggered };
                    match scenario {
                        Scenario::StopDuringExit => {
                            self.log.line(format_args!("cycle={} scenario={} stop during exit", self.cycle, scenario.label()));
                            self.dirty = true;
                            crate::playback::stop(s, Some(tx));
                        }
                        Scenario::NextDuringExit => {
                            self.log.line(format_args!("cycle={} scenario={} play_next during exit", self.cycle, scenario.label()));
                            self.dirty = true;
                            crate::playback::play_next(s);
                        }
                        _ => {}
                    }
                }
                if (triggered || scenario == Scenario::Normal) && !app_full_screen() {
                    self.phase = Phase::SettleWindowed { until: now + self.settle, scenario };
                } else if now.duration_since(since) > self.timeout && (triggered || scenario == Scenario::Normal) {
                    self.stuck(tx, "exit timeout (AppKit still full screen)");
                } else if now.duration_since(since) > self.timeout + self.trigger && !triggered {
                    self.stuck(tx, "exit trigger delayed");
                }
            }
            Phase::SettleWindowed { until, scenario } => {
                if now < until { return self.dirty; }
                let full = app_full_screen();
                if full {
                    self.fail("windowed not maintained after exit settle");
                } else {
                    match scenario {
                        Scenario::StopDuringExit => {
                            if s.playing.is_some() {
                                self.fail("stop during exit left a playing session");
                            } else {
                                self.log.line(format_args!("cycle={} scenario={} ok (player closed)", self.cycle, scenario.label()));
                            }
                        }
                        Scenario::NextDuringExit => {
                            let changed = s.playing.as_ref().is_some_and(|p| {
                                self.prev_item.as_deref() != Some(p.item_id.as_str())
                            });
                            if changed {
                                self.log.line(format_args!("cycle={} scenario={} ok (next episode)", self.cycle, scenario.label()));
                            } else {
                                self.fail("next episode during exit did not change the playing item");
                            }
                        }
                        _ => {
                            if s.playing.is_none() {
                                self.fail("normal exit unexpectedly closed the player");
                            } else {
                                self.log.line(format_args!("cycle={} scenario={} ok", self.cycle, scenario.label()));
                            }
                        }
                    }
                }
                self.advance_cycle(tx, now);
            }
            Phase::Hold { until } => {
                if now >= until {
                    self.log.line(format_args!("hold expired, quitting"));
                    self.phase = Phase::Done;
                    FINISHED.store(true, Ordering::Release);
                    tx.quit();
                }
            }
            Phase::Done => {}
        }
        self.dirty
    }
}

// ── AppKit actual window state (same on 0.8.3 and current Splice) ─────────────────────

unsafe extern "C" {
    fn object_getClassName(obj: *mut objc2::runtime::AnyObject) -> *const std::ffi::c_char;
}

fn objc_name(obj: *mut objc2::runtime::AnyObject) -> String {
    if obj.is_null() { return String::new(); }
    unsafe {
        let p = object_getClassName(obj);
        if p.is_null() { String::new() } else { std::ffi::CStr::from_ptr(p).to_string_lossy().into_owned() }
    }
}

fn main_window() -> *mut objc2::runtime::AnyObject {
    use objc2::msg_send;
    use objc2::runtime::{AnyClass, AnyObject};
    unsafe {
        let Some(cls) = AnyClass::get(c"NSApplication") else { return std::ptr::null_mut() };
        let app: *mut AnyObject = msg_send![cls, sharedApplication];
        if app.is_null() { return std::ptr::null_mut(); }
        let wins: *mut AnyObject = msg_send![app, windows];
        if wins.is_null() { return std::ptr::null_mut(); }
        let n: usize = msg_send![wins, count];
        let mut fallback: *mut AnyObject = std::ptr::null_mut();
        for i in 0..n {
            let w: *mut AnyObject = msg_send![wins, objectAtIndex: i];
            if w.is_null() { continue; }
            let visible: objc2::runtime::Bool = msg_send![w, isVisible];
            if !visible.as_bool() { continue; }
            let name = objc_name(w);
            if name.contains("RuneWindow") { return w; }
            if fallback.is_null() { fallback = w; }
        }
        fallback
    }
}

fn app_full_screen() -> bool {
    use objc2::msg_send;
    let win = main_window();
    if win.is_null() { return false; }
    unsafe {
        let mask: u64 = msg_send![win, styleMask];
        mask & (1u64 << 14) != 0 // NSWindowStyleMaskFullScreen
    }
}
