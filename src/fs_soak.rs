//! Dev-only full-screen soak test (`SPLICE_FS_SOAK=<cycles>`).
//!
//! Compiled only into `SPLICE_EDITION=dev` macOS builds. It drives the player's real full-screen
//! request/close/jump APIs from the app's own UI update loop (no synthetic OS input), observes
//! AppKit's full-screen notifications, and logs progress/heartbeats to `SPLICE_FS_SOAK_LOG`
//! for the external laptop test script.
#![allow(unsafe_code)]

use crate::State;
use block2::RcBlock;
use objc2::msg_send;
use objc2::runtime::{AnyClass, AnyObject, Bool};
use objc2_foundation::NSRect;
use rune::{AppHandle, Tx};
use std::collections::BTreeMap;
use std::ffi::{CString, c_char};
use std::fs::{File, OpenOptions};
use std::io::Write;
use std::ptr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

static SOAK: OnceLock<Mutex<Soak>> = OnceLock::new();
static PENDING: AtomicBool = AtomicBool::new(false);
static FINISHED: AtomicBool = AtomicBool::new(false);

const ITEM: &str = "s1-1-1";
const DELAYS_MS: [u64; 6] = [0, 20, 100, 350, 800, 1500];
const RAPID_GRACE: Duration = Duration::from_millis(500);

pub fn init(handle: AppHandle<State>) {
    let Ok(spec) = std::env::var("SPLICE_FS_SOAK") else { return };
    if spec.is_empty() || spec == "0" { return; }
    let total = spec.parse::<usize>().unwrap_or(100).clamp(1, 500);
    let settle_ms = std::env::var("SPLICE_FS_SOAK_SETTLE_MS").ok().and_then(|v| v.parse().ok()).unwrap_or(250u64);
    let timeout_ms = std::env::var("SPLICE_FS_SOAK_TIMEOUT_MS").ok().and_then(|v| v.parse().ok()).unwrap_or(8000u64);
    let log_path = std::env::var_os("SPLICE_FS_SOAK_LOG").map(PathBuf::from);
    let file = log_path.as_ref().and_then(|p| OpenOptions::new().create(true).append(true).open(p).ok());
    let mut soak = Soak {
        total,
        cycle: 0,
        scenario: scenario_for(0),
        delay: delay_for(0),
        phase: Phase::Boot { since: Instant::now() },
        log: Log { file, path: log_path },
        failures: 0,
        settle: Duration::from_millis(settle_ms),
        timeout: Duration::from_millis(timeout_ms),
        last_hb: Instant::now(),
        prev_item: None,
        play_requested: false,
        error_reported: false,
        dirty: false,
        runs: [0; 6],
        fails: [0; 6],
        fail_kinds: BTreeMap::new(),
    };
    soak.log.line(format_args!(
        "START cycles={total} settle={settle_ms}ms timeout={timeout_ms}ms delays_ms={:?}",
        DELAYS_MS
    ));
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
    const PATTERN: [Scenario; 8] = [
        Scenario::Normal,
        Scenario::RapidEnterCancel,
        Scenario::RapidExitCancel,
        Scenario::StopDuringExit,
        Scenario::NextDuringExit,
        Scenario::Roundtrip,
        Scenario::RapidEnterCancel,
        Scenario::RapidExitCancel,
    ];
    PATTERN[cycle % PATTERN.len()]
}

fn delay_for(cycle: usize) -> Duration {
    let i = (cycle / 8 + cycle) % DELAYS_MS.len();
    Duration::from_millis(DELAYS_MS[i])
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Scenario {
    Normal,
    RapidEnterCancel,
    RapidExitCancel,
    StopDuringExit,
    NextDuringExit,
    Roundtrip,
}

impl Scenario {
    const ALL: [Scenario; 6] = [
        Self::Normal,
        Self::RapidEnterCancel,
        Self::RapidExitCancel,
        Self::StopDuringExit,
        Self::NextDuringExit,
        Self::Roundtrip,
    ];
    fn index(self) -> usize {
        match self {
            Self::Normal => 0,
            Self::RapidEnterCancel => 1,
            Self::RapidExitCancel => 2,
            Self::StopDuringExit => 3,
            Self::NextDuringExit => 4,
            Self::Roundtrip => 5,
        }
    }
    fn label(self) -> &'static str {
        match self {
            Self::Normal => "normal",
            Self::RapidEnterCancel => "rapid-enter-cancel",
            Self::RapidExitCancel => "rapid-exit-cancel",
            Self::StopDuringExit => "stop-during-exit",
            Self::NextDuringExit => "next-during-exit",
            Self::Roundtrip => "exit-enter-roundtrip",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum WindowedCheck {
    Normal,
    Stop,
    Next,
    RapidEnterCancel,
    RapidExitCleanup,
    RoundtripFinal,
}

#[derive(Clone, Copy)]
enum Phase {
    Boot { since: Instant },
    Prepare { since: Instant },
    CleanupExit { since: Instant, started: bool, base_seq: u64 },
    Entering { since: Instant, base_seq: u64 },
    SettleFull { until: Instant },
    Exiting { since: Instant, base_seq: u64, triggered: bool },
    RapidEnterWait { since: Instant, second_at: Instant, second_sent: bool, second_sent_at: Option<Instant>, second_base_seq: u64 },
    RapidExitWait { since: Instant, second_at: Instant, second_sent: bool, second_sent_at: Option<Instant>, second_base_seq: u64 },
    CleanupAfterFull { since: Instant, base_seq: u64 },
    RoundtripWait { since: Instant, second_at: Instant, second_sent: bool, second_sent_at: Option<Instant>, second_base_seq: u64 },
    RoundtripFinalExit { since: Instant, base_seq: u64 },
    SettleWindowed { until: Instant, check: WindowedCheck },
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
    delay: Duration,
    phase: Phase,
    log: Log,
    failures: usize,
    settle: Duration,
    timeout: Duration,
    last_hb: Instant,
    prev_item: Option<String>,
    play_requested: bool,
    error_reported: bool,
    dirty: bool,
    runs: [usize; 6],
    fails: [usize; 6],
    fail_kinds: BTreeMap<&'static str, usize>,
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

fn hook_fs_debug(args: std::fmt::Arguments<'_>) {
    let ms = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0u128, |d| d.as_millis());
    eprintln!("splice: fs {}.{:03} hook {args}", ms / 1000, ms % 1000);
}

fn log_hook_toggle(cycle: usize, _s: &State, detail: &'static str) {
    hook_fs_debug(format_args!(
        "request toggle_full_screen source=hook hook_cycle={cycle} detail={detail} window_full={}",
        app_full_screen()
    ));
}

fn log_hook_set(cycle: usize, _s: &State, on: bool, detail: &'static str) {
    hook_fs_debug(format_args!(
        "request set_full_screen={on} source=hook hook_cycle={cycle} detail={detail} window_full={}",
        app_full_screen()
    ));
}

impl Soak {
    fn heartbeat(&mut self, now: Instant, tag: &str, playing: &str) {
        if now.duration_since(self.last_hb) < Duration::from_millis(350) { return; }
        self.last_hb = now;
        let cycle = self.cycle;
        let scenario = self.scenario.label();
        let total = self.total;
        let delay_ms = self.delay.as_millis();
        let style_full = app_full_screen();
        let (pending, known, seq) = proto_snapshot();
        self.log.line(format_args!(
            "HB unix_ms={} cycle={cycle}/{total} scenario={scenario} delay_ms={delay_ms} phase={tag} window_full={style_full} app_full={known} pending={pending:?} seq={seq} playing={playing}",
            epoch_ms()
        ));
    }

    fn log_summary(&mut self) {
        let mut lines = Vec::new();
        for s in Scenario::ALL {
            let i = s.index();
            if self.runs[i] > 0 || self.fails[i] > 0 {
                lines.push(format!("SUMMARY scenario={} runs={} fails={}", s.label(), self.runs[i], self.fails[i]));
            }
        }
        for (kind, count) in &self.fail_kinds {
            lines.push(format!("FAILKIND kind={kind} count={count}"));
        }
        for line in lines {
            self.log.line(format_args!("{line}"));
        }
    }

    fn stuck(&mut self, msg: &str) {
        self.log_summary();
        let cycle = self.cycle;
        let scenario = self.scenario.label();
        let phase = self.phase_label();
        let full = app_full_screen();
        let total = self.total;
        self.log.line(format_args!(
            "STUCK cycle={cycle}/{total} scenario={scenario} phase={phase} window_full={full} failures={} {msg}",
            self.failures
        ));
        self.phase = Phase::Hold { until: Instant::now() + Duration::from_secs(30) };
    }

    fn fail_kind(&mut self, kind: &'static str, msg: String) {
        self.failures += 1;
        self.fails[self.scenario.index()] += 1;
        *self.fail_kinds.entry(kind).or_insert(0) += 1;
        let cycle = self.cycle;
        let scenario = self.scenario.label();
        let total = self.total;
        self.log.line(format_args!(
            "FAIL cycle={cycle}/{total} scenario={scenario} kind={kind} {msg}"
        ));
    }

    fn phase_label(&self) -> &'static str {
        match self.phase {
            Phase::Boot { .. } => "boot",
            Phase::Prepare { .. } => "prepare",
            Phase::CleanupExit { .. } => "cleanup-exit",
            Phase::Entering { .. } => "entering",
            Phase::SettleFull { .. } => "settle-full",
            Phase::Exiting { .. } => "exiting",
            Phase::RapidEnterWait { .. } => "rapid-enter-wait",
            Phase::RapidExitWait { .. } => "rapid-exit-wait",
            Phase::CleanupAfterFull { .. } => "cleanup-after-full",
            Phase::RoundtripWait { .. } => "roundtrip-wait",
            Phase::RoundtripFinalExit { .. } => "roundtrip-final-exit",
            Phase::SettleWindowed { .. } => "settle-windowed",
            Phase::Hold { .. } => "hold-stuck",
            Phase::Done => "done",
        }
    }

    fn ensure_player(&mut self, s: &mut State, _tx: &mut Tx, since: Instant, now: Instant) -> bool {
        if s.session.is_none() {
            if now.duration_since(since) > Duration::from_secs(15) {
                self.stuck("test sign-in/session did not become ready");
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
                self.stuck("player did not open/load");
            }
            return false;
        }
        let ready = match s.playing.as_ref() {
            None => false,
            Some(p) => {
                if let Some(e) = &p.error {
                    if !self.error_reported {
                        self.error_reported = true;
                        self.fail_kind("player-error", format!("player error (details omitted, {} bytes)", e.len()));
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
                self.stuck("player did not finish loading / populate queue");
            }
            return false;
        }
        if let Some(p) = s.playing.as_ref()
            && p.snap.time > 180.0
        {
            self.dirty = true;
            crate::playback::seek_to(s, 0.0);
        }
        true
    }

    fn verify_window(&mut self, expected_full: bool, context: &'static str) -> bool {
        let mut ok = true;
        let (pending, known, _seq, win_addr) = proto_snapshot_window();
        if pending.is_some() {
            self.fail_kind("unsettled", format!("{context}: transition still pending {pending:?}"));
            ok = false;
        }
        if known != expected_full {
            self.fail_kind(
                "app-state",
                format!("{context}: expected_full={expected_full} app_full={known}"),
            );
            ok = false;
        }
        let win = win_addr as *mut AnyObject;
        if win.is_null() {
            self.fail_kind("no-window", format!("{context}: main window missing"));
            return false;
        }
        unsafe {
            let mask: u64 = msg_send![win, styleMask];
            let style_full = mask & (1u64 << 14) != 0;
            if style_full != expected_full {
                self.fail_kind(
                    "style-mask",
                    format!("{context}: expected_full={expected_full} style_full={style_full} styleMask={mask:#x}"),
                );
                ok = false;
            }
            let frame: NSRect = msg_send![win, frame];
            let screen: *mut AnyObject = msg_send![win, screen];
            if screen.is_null() {
                self.fail_kind("screen", format!("{context}: window.screen is nil"));
                ok = false;
            } else {
                let sf: NSRect = msg_send![screen, frame];
                let vf: NSRect = msg_send![screen, visibleFrame];
                let covers = frame.size.width >= sf.size.width - 2.0
                    && frame.size.height >= vf.size.height - 2.0;
                if covers != expected_full {
                    self.fail_kind(
                        "frame",
                        format!(
                            "{context}: expected_full={expected_full} covers={covers} frame=({:.1},{:.1},{:.1},{:.1}) screen=({:.1},{:.1},{:.1},{:.1}) visible=({:.1},{:.1},{:.1},{:.1})",
                            frame.origin.x, frame.origin.y, frame.size.width, frame.size.height,
                            sf.origin.x, sf.origin.y, sf.size.width, sf.size.height,
                            vf.origin.x, vf.origin.y, vf.size.width, vf.size.height,
                        ),
                    );
                    ok = false;
                }
            }
            let on_space: Bool = msg_send![win, isOnActiveSpace];
            if !on_space.as_bool() {
                self.fail_kind("active-space", format!("{context}: isOnActiveSpace=false"));
                ok = false;
            }
            let key: Bool = msg_send![win, isKeyWindow];
            if !key.as_bool() {
                self.fail_kind("key", format!("{context}: isKeyWindow=false"));
                ok = false;
            }
            let visible: Bool = msg_send![win, isVisible];
            if !visible.as_bool() {
                self.fail_kind("visible", format!("{context}: isVisible=false"));
                ok = false;
            }
            let mini: Bool = msg_send![win, isMiniaturized];
            if mini.as_bool() {
                self.fail_kind("minimized", format!("{context}: isMiniaturized=true"));
                ok = false;
            }
        }
        if ok {
            self.log.line(format_args!(
                "cycle={} scenario={} window-check ok context={context} expected_full={expected_full}",
                self.cycle, self.scenario.label()
            ));
        }
        ok
    }

    fn check_input(&mut self, s: &mut State, tx: &mut Tx) {
        let Some(before) = s.playing.as_ref().map(|p| p.snap.paused) else {
            self.fail_kind("input", "no player for input-event check".into());
            return;
        };
        hook_fs_debug(format_args!(
            "synthetic input check source=hook key=space phase=press hook_cycle={}", self.cycle
        ));
        let ev = rune::KeyEvent { key: rune::Key::Text(" ".into()), mods: rune::Mods::NONE };
        let handled = crate::on_key(s, &ev, tx);
        let after = s.playing.as_ref().map(|p| p.snap.paused);
        if handled && after == Some(!before) {
            hook_fs_debug(format_args!(
                "synthetic input check source=hook key=space phase=restore hook_cycle={}", self.cycle
            ));
            let ev2 = rune::KeyEvent { key: rune::Key::Text(" ".into()), mods: rune::Mods::NONE };
            let _ = crate::on_key(s, &ev2, tx);
            self.log.line(format_args!(
                "cycle={} scenario={} input-event handled space key toggled paused {}->{}",
                self.cycle, self.scenario.label(), before, !before
            ));
        } else {
            self.fail_kind(
                "input",
                format!("space key through app on_key not handled: handled={handled} paused {before}->{after:?}"),
            );
        }
    }

    fn finish_cycle(&mut self, tx: &mut Tx) {
        self.runs[self.scenario.index()] += 1;
        self.cycle += 1;
        self.play_requested = false;
        self.error_reported = false;
        if self.cycle >= self.total {
            self.log_summary();
            let (cycles, failures) = (self.cycle, self.failures);
            self.log.line(format_args!("DONE cycles={cycles} failures={failures}"));
            self.phase = Phase::Done;
            FINISHED.store(true, Ordering::Release);
            tx.quit();
        } else {
            self.scenario = scenario_for(self.cycle);
            self.delay = delay_for(self.cycle);
            self.prev_item = None;
            self.phase = Phase::Prepare { since: Instant::now() };
        }
    }

    fn step(&mut self, s: &mut State, tx: &mut Tx) -> bool {
        let now = Instant::now();
        self.dirty = false;
        for err in take_proto_errors() {
            self.fail_kind("protocol", err);
        }
        let tag = self.phase_label();
        let playing_id = s.playing.as_ref().map_or("none", |p| p.item_id.as_str()).to_string();
        self.heartbeat(now, tag, &playing_id);

        match self.phase {
            Phase::Boot { since } => {
                let win = main_window();
                if win.is_null() {
                    if now.duration_since(since) > Duration::from_secs(10) {
                        self.stuck("main window did not appear");
                    }
                    return self.dirty;
                }
                if !ensure_observers(win) {
                    if now.duration_since(since) > Duration::from_secs(10) {
                        self.stuck("could not install AppKit full-screen observers");
                    }
                    return self.dirty;
                }
                unsafe {
                    let app_cls = AnyClass::get(c"NSApplication").unwrap_or_else(|| unreachable!());
                    let app: *mut AnyObject = msg_send![app_cls, sharedApplication];
                    if !app.is_null() {
                        let _: () = msg_send![app, activateIgnoringOtherApps: Bool::YES];
                    }
                    let _: () = msg_send![win, makeKeyAndOrderFront: ptr::null_mut::<AnyObject>()];
                }
                self.dirty = true;
                crate::scene_session(s);
                s.sync = false;
                let (pending, known, seq, _) = proto_snapshot_window();
                self.log.line(format_args!(
                    "boot session screen={:?} cycles={} protocol_full={known} pending={pending:?} seq={seq}",
                    s.screen, self.total
                ));
                self.phase = Phase::Prepare { since: now };
            }
            Phase::Prepare { since } => {
                let (pending, known, seq, _) = proto_snapshot_window();
                if pending.is_some() {
                    if now.duration_since(since) > self.timeout {
                        self.stuck("previous transition still pending at cycle start");
                    }
                    return self.dirty;
                }
                let style_full = app_full_screen();
                if known != style_full {
                    if now.duration_since(since) > self.timeout {
                        self.stuck("protocol state and live style mask disagree at cycle start");
                    }
                    return self.dirty;
                }
                if known || style_full {
                    self.log.line(format_args!("cycle={} cleanup request exit", self.cycle));
                    let base_seq = seq;
                    self.phase = Phase::CleanupExit { since: now, started: false, base_seq };
                    return self.dirty;
                }
                if !self.ensure_player(s, tx, since, now) { return self.dirty; }
                let delay_ms = self.delay.as_millis();
                self.log.line(format_args!(
                    "cycle={} scenario={} delay_ms={delay_ms} request enter",
                    self.cycle, self.scenario.label()
                ));
                let base_seq = seq;
                self.dirty = true;
                log_hook_toggle(self.cycle, s, "prepare-enter");
                crate::playback::toggle_full_screen(s, tx);
                match self.scenario {
                    Scenario::RapidEnterCancel => {
                        self.phase = Phase::RapidEnterWait {
                            since: now,
                            second_at: now + self.delay,
                            second_sent: false,
                            second_sent_at: None,
                            second_base_seq: 0,
                        };
                    }
                    _ => {
                        self.phase = Phase::Entering { since: now, base_seq };
                    }
                }
            }
            Phase::CleanupExit { since, started, base_seq } => {
                if !started {
                    self.log.line(format_args!("cycle={} cleanup dispatch exit", self.cycle));
                    self.dirty = true;
                    log_hook_set(self.cycle, s, false, "cleanup-exit");
                    tx.set_full_screen(false);
                    self.phase = Phase::CleanupExit { since, started: true, base_seq };
                    return self.dirty;
                }
                let (pending, known, seq, _) = proto_snapshot_window();
                if pending.is_none() && !known && seq > base_seq {
                    self.log.line(format_args!("cycle={} cleanup exit reached windowed", self.cycle));
                    self.phase = Phase::Prepare { since: now };
                } else if now.duration_since(since) > self.timeout {
                    self.stuck("cleanup exit did not leave full screen");
                }
            }
            Phase::Entering { since, base_seq } => {
                let (pending, known, seq, _) = proto_snapshot_window();
                if pending.is_none() && known && seq > base_seq {
                    self.log.line(format_args!(
                        "cycle={} scenario={} full reached (settled)",
                        self.cycle, self.scenario.label()
                    ));
                    self.phase = Phase::SettleFull { until: now + self.settle };
                } else if now.duration_since(since) > self.timeout {
                    self.stuck("enter timeout (no settled DidEnter)");
                }
            }
            Phase::SettleFull { until } => {
                if now < until { return self.dirty; }
                self.verify_window(true, "settle-full");
                let (_, _, seq, _) = proto_snapshot_window();
                match self.scenario {
                    Scenario::Normal | Scenario::StopDuringExit | Scenario::NextDuringExit => {
                        self.prev_item = s.playing.as_ref().map(|p| p.item_id.clone());
                        self.log.line(format_args!(
                            "cycle={} scenario={} request exit",
                            self.cycle, self.scenario.label()
                        ));
                        self.dirty = true;
                        log_hook_toggle(self.cycle, s, "normal-or-stop-exit");
                        crate::playback::toggle_full_screen(s, tx);
                        let triggered = self.scenario == Scenario::Normal;
                        self.phase = Phase::Exiting { since: now, base_seq: seq, triggered };
                    }
                    Scenario::RapidExitCancel => {
                        self.log.line(format_args!(
                            "cycle={} scenario={} request exit (rapid first)",
                            self.cycle, self.scenario.label()
                        ));
                        self.dirty = true;
                        log_hook_toggle(self.cycle, s, "rapid-exit-first");
                        crate::playback::toggle_full_screen(s, tx);
                        self.phase = Phase::RapidExitWait {
                            since: now,
                            second_at: now + self.delay,
                            second_sent: false,
                            second_sent_at: None,
                            second_base_seq: 0,
                        };
                    }
                    Scenario::Roundtrip => {
                        self.log.line(format_args!(
                            "cycle={} scenario={} request exit (roundtrip first)",
                            self.cycle, self.scenario.label()
                        ));
                        self.dirty = true;
                        log_hook_toggle(self.cycle, s, "roundtrip-first-exit");
                        crate::playback::toggle_full_screen(s, tx);
                        self.phase = Phase::RoundtripWait {
                            since: now,
                            second_at: now + self.delay,
                            second_sent: false,
                            second_sent_at: None,
                            second_base_seq: 0,
                        };
                    }
                    Scenario::RapidEnterCancel => {
                        self.phase = Phase::SettleWindowed {
                            until: now + self.settle,
                            check: WindowedCheck::RapidEnterCancel,
                        };
                    }
                }
            }
            Phase::Exiting { since, base_seq, triggered } => {
                let mut triggered = triggered;
                if !triggered && now >= since + self.delay {
                    triggered = true;
                    self.phase = Phase::Exiting { since, base_seq, triggered };
                    match self.scenario {
                        Scenario::StopDuringExit => {
                            self.log.line(format_args!(
                                "cycle={} scenario={} stop during exit",
                                self.cycle, self.scenario.label()
                            ));
                            self.dirty = true;
                            crate::playback::stop(s, Some(tx));
                        }
                        Scenario::NextDuringExit => {
                            self.log.line(format_args!(
                                "cycle={} scenario={} play_next during exit",
                                self.cycle, self.scenario.label()
                            ));
                            self.dirty = true;
                            crate::playback::play_next(s);
                        }
                        _ => {}
                    }
                }
                if triggered {
                    let (pending, known, seq, _) = proto_snapshot_window();
                    if pending.is_none() && !known && seq > base_seq {
                        let check = match self.scenario {
                            Scenario::StopDuringExit => WindowedCheck::Stop,
                            Scenario::NextDuringExit => WindowedCheck::Next,
                            _ => WindowedCheck::Normal,
                        };
                        self.phase = Phase::SettleWindowed { until: now + self.settle, check };
                    } else if now.duration_since(since) > self.timeout {
                        self.stuck("exit timeout (no settled DidExit)");
                    }
                } else if now.duration_since(since) > self.timeout {
                    self.stuck("exit trigger delayed");
                }
            }
            Phase::RapidEnterWait { since, second_at, second_sent, second_sent_at, second_base_seq } => {
                let (pending, known, seq, _) = proto_snapshot_window();
                if !second_sent {
                    if now >= second_at {
                        self.log.line(format_args!(
                            "cycle={} scenario={} request exit (rapid second)",
                            self.cycle, self.scenario.label()
                        ));
                        self.dirty = true;
                        log_hook_toggle(self.cycle, s, "rapid-enter-cancel-second-exit");
                        crate::playback::toggle_full_screen(s, tx);
                        self.phase = Phase::RapidEnterWait {
                            since,
                            second_at,
                            second_sent: true,
                            second_sent_at: Some(now),
                            second_base_seq: seq,
                        };
                    } else if now.duration_since(since) > self.timeout {
                        self.stuck("rapid enter-cancel timed out before second request");
                    }
                    return self.dirty;
                }
                let sent_at = second_sent_at.unwrap_or(now);
                let settled_windowed = pending.is_none()
                    && !known
                    && (seq > second_base_seq || now.duration_since(sent_at) >= RAPID_GRACE);
                let quiescent = now.duration_since(proto_last_event().unwrap_or(now)) >= RAPID_GRACE;
                if settled_windowed {
                    self.phase = Phase::SettleWindowed {
                        until: now + self.settle,
                        check: WindowedCheck::RapidEnterCancel,
                    };
                } else if pending.is_none() && known && quiescent {
                    // Recoverable wrong final state: AppKit settled in full screen and the exit
                    // request never produced a transition. Count it and continue.
                    self.fail_kind("final-state", "rapid enter-cancel ended full screen".into());
                    self.finish_cycle(tx);
                } else if now.duration_since(since) > self.timeout {
                    self.stuck("rapid enter-cancel timeout");
                }
            }
            Phase::RapidExitWait { since, second_at, second_sent, second_sent_at, second_base_seq } => {
                let (pending, known, seq, _) = proto_snapshot_window();
                if !second_sent {
                    if now >= second_at {
                        self.log.line(format_args!(
                            "cycle={} scenario={} request enter (rapid second)",
                            self.cycle, self.scenario.label()
                        ));
                        self.dirty = true;
                        log_hook_toggle(self.cycle, s, "rapid-exit-cancel-second-enter");
                        crate::playback::toggle_full_screen(s, tx);
                        self.phase = Phase::RapidExitWait {
                            since,
                            second_at,
                            second_sent: true,
                            second_sent_at: Some(now),
                            second_base_seq: seq,
                        };
                    } else if now.duration_since(since) > self.timeout {
                        self.stuck("rapid exit-cancel timed out before second request");
                    }
                    return self.dirty;
                }
                let sent_at = second_sent_at.unwrap_or(now);
                let settled_full = pending.is_none()
                    && known
                    && (seq > second_base_seq || now.duration_since(sent_at) >= RAPID_GRACE);
                let quiescent = now.duration_since(proto_last_event().unwrap_or(now)) >= RAPID_GRACE;
                if settled_full {
                    self.verify_window(true, "rapid-exit-full");
                    self.log.line(format_args!(
                        "cycle={} scenario={} reached full; cleanup request exit",
                        self.cycle, self.scenario.label()
                    ));
                    let base_seq = seq;
                    self.dirty = true;
                    log_hook_set(self.cycle, s, false, "rapid-exit-cleanup");
                    tx.set_full_screen(false);
                    self.phase = Phase::CleanupAfterFull { since: now, base_seq };
                } else if pending.is_none() && !known && quiescent {
                    self.fail_kind("final-state", "rapid exit-cancel ended windowed".into());
                    self.finish_cycle(tx);
                } else if now.duration_since(since) > self.timeout {
                    self.stuck("rapid exit-cancel timeout");
                }
            }
            Phase::CleanupAfterFull { since, base_seq } => {
                let (pending, known, seq, _) = proto_snapshot_window();
                if pending.is_none() && !known && seq > base_seq {
                    self.phase = Phase::SettleWindowed {
                        until: now + self.settle,
                        check: WindowedCheck::RapidExitCleanup,
                    };
                } else if now.duration_since(since) > self.timeout {
                    self.stuck("rapid exit-cancel cleanup exit timeout");
                }
            }
            Phase::RoundtripWait { since, second_at, second_sent, second_sent_at, second_base_seq } => {
                let (pending, known, seq, _) = proto_snapshot_window();
                if !second_sent {
                    if now >= second_at {
                        self.log.line(format_args!(
                            "cycle={} scenario={} request enter (roundtrip second)",
                            self.cycle, self.scenario.label()
                        ));
                        self.dirty = true;
                        log_hook_toggle(self.cycle, s, "roundtrip-second-enter");
                        crate::playback::toggle_full_screen(s, tx);
                        self.phase = Phase::RoundtripWait {
                            since,
                            second_at,
                            second_sent: true,
                            second_sent_at: Some(now),
                            second_base_seq: seq,
                        };
                    } else if now.duration_since(since) > self.timeout {
                        self.stuck("roundtrip timed out before second request");
                    }
                    return self.dirty;
                }
                let sent_at = second_sent_at.unwrap_or(now);
                let settled_full = pending.is_none()
                    && known
                    && (seq > second_base_seq || now.duration_since(sent_at) >= RAPID_GRACE);
                let quiescent = now.duration_since(proto_last_event().unwrap_or(now)) >= RAPID_GRACE;
                if settled_full {
                    self.verify_window(true, "roundtrip-full");
                    self.check_input(s, tx);
                    self.log.line(format_args!(
                        "cycle={} scenario={} reached full; request exit (roundtrip back)",
                        self.cycle, self.scenario.label()
                    ));
                    let base_seq = seq;
                    self.dirty = true;
                    log_hook_toggle(self.cycle, s, "roundtrip-back-exit");
                    crate::playback::toggle_full_screen(s, tx);
                    self.phase = Phase::RoundtripFinalExit { since: now, base_seq };
                } else if pending.is_none() && !known && quiescent {
                    self.fail_kind("final-state", "exit-enter-roundtrip ended windowed".into());
                    self.finish_cycle(tx);
                } else if now.duration_since(since) > self.timeout {
                    self.stuck("roundtrip timeout waiting for settled full");
                }
            }
            Phase::RoundtripFinalExit { since, base_seq } => {
                let (pending, known, seq, _) = proto_snapshot_window();
                if pending.is_none() && !known && seq > base_seq {
                    self.phase = Phase::SettleWindowed {
                        until: now + self.settle,
                        check: WindowedCheck::RoundtripFinal,
                    };
                } else if now.duration_since(since) > self.timeout {
                    self.stuck("roundtrip final exit timeout");
                }
            }
            Phase::SettleWindowed { until, check } => {
                if now < until { return self.dirty; }
                self.verify_window(false, "settle-windowed");
                match check {
                    WindowedCheck::Normal => {
                        if s.playing.is_none() {
                            self.fail_kind("player", "normal exit unexpectedly closed the player".into());
                        } else {
                            self.log.line(format_args!(
                                "cycle={} scenario={} ok",
                                self.cycle, self.scenario.label()
                            ));
                        }
                    }
                    WindowedCheck::Stop => {
                        if s.playing.is_some() {
                            self.fail_kind("player", "stop during exit left a playing session".into());
                        } else {
                            self.log.line(format_args!(
                                "cycle={} scenario={} ok (player closed)",
                                self.cycle, self.scenario.label()
                            ));
                        }
                    }
                    WindowedCheck::Next => {
                        let changed = s.playing.as_ref().is_some_and(|p| {
                            self.prev_item.as_deref() != Some(p.item_id.as_str())
                        });
                        if changed {
                            self.log.line(format_args!(
                                "cycle={} scenario={} ok (next episode)",
                                self.cycle, self.scenario.label()
                            ));
                        } else {
                            self.fail_kind("player", "next episode during exit did not change the playing item".into());
                        }
                    }
                    WindowedCheck::RapidEnterCancel => {
                        if s.playing.is_some() {
                            self.log.line(format_args!(
                                "cycle={} scenario={} ok (windowed)",
                                self.cycle, self.scenario.label()
                            ));
                        } else {
                            self.fail_kind("player", "rapid enter-cancel closed the player".into());
                        }
                    }
                    WindowedCheck::RapidExitCleanup => {
                        if s.playing.is_some() {
                            self.log.line(format_args!(
                                "cycle={} scenario={} ok (full then cleanup windowed)",
                                self.cycle, self.scenario.label()
                            ));
                        } else {
                            self.fail_kind("player", "rapid exit-cancel cleanup closed the player".into());
                        }
                    }
                    WindowedCheck::RoundtripFinal => {
                        if s.playing.is_some() {
                            self.log.line(format_args!(
                                "cycle={} scenario={} ok",
                                self.cycle, self.scenario.label()
                            ));
                        } else {
                            self.fail_kind("player", "roundtrip closed the player".into());
                        }
                    }
                }
                self.finish_cycle(tx);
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

// ── AppKit window state + callback protocol observer ─────────────────────────────────

unsafe extern "C" {
    fn object_getClassName(obj: *mut AnyObject) -> *const c_char;
}

fn objc_name(obj: *mut AnyObject) -> String {
    if obj.is_null() { return String::new(); }
    unsafe {
        let p = object_getClassName(obj);
        if p.is_null() { String::new() } else { std::ffi::CStr::from_ptr(p).to_string_lossy().into_owned() }
    }
}

fn main_window() -> *mut AnyObject {
    unsafe {
        let Some(cls) = AnyClass::get(c"NSApplication") else { return ptr::null_mut(); };
        let app: *mut AnyObject = msg_send![cls, sharedApplication];
        if app.is_null() { return ptr::null_mut(); }
        let wins: *mut AnyObject = msg_send![app, windows];
        if wins.is_null() { return ptr::null_mut(); }
        let n: usize = msg_send![wins, count];
        let mut fallback: *mut AnyObject = ptr::null_mut();
        for i in 0..n {
            let w: *mut AnyObject = msg_send![wins, objectAtIndex: i];
            if w.is_null() { continue; }
            let visible: Bool = msg_send![w, isVisible];
            if !visible.as_bool() { continue; }
            let name = objc_name(w);
            if name.contains("RuneWindow") { return w; }
            if fallback.is_null() { fallback = w; }
        }
        fallback
    }
}

fn app_full_screen() -> bool {
    let win = main_window();
    if win.is_null() { return false; }
    unsafe {
        let mask: u64 = msg_send![win, styleMask];
        mask & (1u64 << 14) != 0 // NSWindowStyleMaskFullScreen
    }
}

#[derive(Default)]
struct Proto {
    installed: bool,
    window: usize,
    pending: Option<&'static str>,
    known_full: bool,
    seq: u64,
    last_event_at: Option<Instant>,
    errors: Vec<String>,
}

static PROTO: OnceLock<Mutex<Proto>> = OnceLock::new();

fn proto() -> &'static Mutex<Proto> {
    PROTO.get_or_init(|| Mutex::new(Proto::default()))
}

fn proto_snapshot() -> (Option<&'static str>, bool, u64) {
    let p = proto().lock().unwrap_or_else(|e| e.into_inner());
    (p.pending, p.known_full, p.seq)
}

fn proto_snapshot_window() -> (Option<&'static str>, bool, u64, usize) {
    let p = proto().lock().unwrap_or_else(|e| e.into_inner());
    (p.pending, p.known_full, p.seq, p.window)
}

fn proto_last_event() -> Option<Instant> {
    let p = proto().lock().unwrap_or_else(|e| e.into_inner());
    p.last_event_at
}

fn take_proto_errors() -> Vec<String> {
    let mut p = proto().lock().unwrap_or_else(|e| e.into_inner());
    std::mem::take(&mut p.errors)
}

fn proto_notify(kind: &'static str) {
    let mut p = proto().lock().unwrap_or_else(|e| e.into_inner());
    if !p.installed { return; }
    p.last_event_at = Some(Instant::now());
    match kind {
        "WillEnter" => {
            if let Some(prev) = p.pending {
                p.errors.push(format!("WillEnter arrived before previous {prev} transition Did/Fail callback"));
            }
            p.pending = Some("enter");
        }
        "WillExit" => {
            if let Some(prev) = p.pending {
                p.errors.push(format!("WillExit arrived before previous {prev} transition Did/Fail callback"));
            }
            p.pending = Some("exit");
        }
        "DidEnter" => {
            if p.pending != Some("enter") {
                let pending = p.pending;
                p.errors.push(format!("DidEnter with pending={pending:?}"));
                return;
            }
            p.pending = None;
            p.known_full = true;
            p.seq += 1;
        }
        "DidExit" => {
            if p.pending != Some("exit") {
                let pending = p.pending;
                p.errors.push(format!("DidExit with pending={pending:?}"));
                return;
            }
            p.pending = None;
            p.known_full = false;
            p.seq += 1;
        }
        "FailEnter" => {
            if let Some(prev) = p.pending
                && prev != "enter"
            {
                p.errors.push(format!("FailEnter with pending={prev}"));
            }
            p.pending = None;
            p.known_full = false;
            p.seq += 1;
        }
        "FailExit" => {
            if let Some(prev) = p.pending
                && prev != "exit"
            {
                p.errors.push(format!("FailExit with pending={prev}"));
            }
            p.pending = None;
            p.known_full = true;
            p.seq += 1;
        }
        _ => {}
    }
}

fn ensure_observers(win: *mut AnyObject) -> bool {
    let mut p = proto().lock().unwrap_or_else(|e| e.into_inner());
    if p.installed { return p.window == win as usize; }
    let Some(center_cls) = AnyClass::get(c"NSNotificationCenter") else { return false; };
    let Some(str_cls) = AnyClass::get(c"NSString") else { return false; };
    let center: *mut AnyObject = unsafe { msg_send![center_cls, defaultCenter] };
    if center.is_null() { return false; }
    let events: [(&str, &'static str); 6] = [
        ("NSWindowWillEnterFullScreenNotification", "WillEnter"),
        ("NSWindowDidEnterFullScreenNotification", "DidEnter"),
        ("NSWindowWillExitFullScreenNotification", "WillExit"),
        ("NSWindowDidExitFullScreenNotification", "DidExit"),
        ("RuneWindowDidFailToEnterFullScreenNotification", "FailEnter"),
        ("RuneWindowDidFailToExitFullScreenNotification", "FailExit"),
    ];
    for (name, kind) in events {
        let cname = match CString::new(name) { Ok(s) => s, Err(_) => return false };
        let ns_name: *mut AnyObject = unsafe {
            msg_send![str_cls, stringWithUTF8String: cname.as_ptr()]
        };
        if ns_name.is_null() { return false; }
        let block: RcBlock<dyn Fn(*mut AnyObject)> = RcBlock::new(move |_note: *mut AnyObject| {
            proto_notify(kind);
        });
        let token: *mut AnyObject = unsafe {
            msg_send![
                center,
                addObserverForName: ns_name,
                object: win,
                queue: ptr::null_mut::<AnyObject>(),
                usingBlock: &*block
            ]
        };
        if token.is_null() { return false; }
        // Keep the returned observer token alive for the process lifetime. The observer center
        // copies the block; the hook is installed only in dev builds and runs to app exit.
        unsafe { let _: *mut AnyObject = msg_send![token, retain]; }
    }
    let mask: u64 = unsafe { msg_send![win, styleMask] };
    p.window = win as usize;
    p.pending = None;
    p.known_full = mask & (1u64 << 14) != 0;
    p.seq = 0;
    p.last_event_at = None;
    p.installed = true;
    true
}

use std::path::PathBuf;
