//! The player: starting playback, mpv events, commands from controls and keys, and the
//! Playing / Progress / Stopped reports that keep Jellyfin's resume points right.

use crate::api::{self, Playback};
use crate::mpv::{self, Event, Snapshot};
use crate::State;
use rune::{Key, KeyEvent, NativeSurface, Tx};
use serde_json::json;
use std::time::{Duration, Instant};

pub struct Playing {
    instance: u64,
    pub title: String,
    pub subtitle: String,
    resume: f64,
    pub surface: NativeSurface,
    pub player: Option<mpv::Player>,
    pb: Option<Playback>,
    pub snap: Snapshot,
    pub error: Option<String>,
    /// Seek bar / volume being dragged, in seconds / percent.
    pub scrub: Option<f64>,
    pub vol_scrub: Option<f64>,
    /// Last pointer move or key: the controls hide 3 s after it while playing.
    pub active: Instant,
    pub full_screen: bool,
    started: bool,
    last_report: Instant,
    last_paused: bool,
}

impl Playing {
    pub fn controls_visible(&self) -> bool {
        self.snap.paused || self.player.is_none() || self.error.is_some() || self.scrub.is_some()
            || self.active.elapsed() < Duration::from_secs(3)
    }

    pub fn position(&self) -> f64 { self.scrub.unwrap_or(self.snap.time) }

    fn cmd(&self, args: &[&str]) {
        if let Some(p) = &self.player { p.command(args); }
    }
}

static INSTANCE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

/// Plays `item_id` from `resume` seconds.
pub fn play(s: &mut State, item_id: String, title: String, subtitle: String, resume: f64) {
    if s.playing.is_some() { stop(s, None); }
    let Some(session) = s.session.clone() else { return };
    let surface = NativeSurface::new();
    if let Some(w) = &s.waker { surface.set_waker(w.clone()); }
    let instance = INSTANCE.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    s.playing = Some(Playing {
        instance, title, subtitle, resume, surface, player: None, pb: None,
        snap: Snapshot { paused: false, speed: 1.0, volume: 100.0, ..Default::default() },
        error: None, scrub: None, vol_scrub: None, active: Instant::now(), full_screen: false,
        started: false, last_report: Instant::now(), last_paused: false,
    });
    let handle = s.handle.clone();
    std::thread::spawn(move || {
        let r = api::playback(&session, &item_id);
        let Some(h) = handle else { return };
        h.clone().update(move |s, _| {
            let Some(p) = s.playing.as_mut().filter(|p| p.instance == instance) else { return };
            match r {
                Err(e) => p.error = Some(e),
                Ok(pb) => {
                    let opts = mpv::Options {
                        url: pb.url.clone(),
                        start: p.resume,
                        title: p.title.clone(),
                        silent: std::env::var_os("PLAYA_TEST_SILENT").is_some(),
                    };
                    let events = h.clone();
                    let started = mpv::Player::start(opts, p.surface.clone(), move |ev| {
                        events.update(move |s, tx| on_event(s, instance, ev, tx));
                    });
                    match started {
                        Ok(player) => { p.player = Some(player); p.pb = Some(pb); }
                        Err(e) => p.error = Some(e),
                    }
                }
            }
        });
    });
}

fn on_event(s: &mut State, instance: u64, ev: Event, tx: &mut Tx) {
    let Some(p) = s.playing.as_mut().filter(|p| p.instance == instance) else { return };
    match ev {
        Event::Changed(snap) => {
            if std::env::var_os("PLAYA_DEBUG").is_some() {
                eprintln!("playa: t={:.2}/{:.1} paused={} tracks={}", snap.time, snap.duration, snap.paused, snap.tracks.len());
            }
            p.snap = snap;
            let what = if !p.started && p.snap.loaded {
                p.started = true;
                Some(("Playing", None))
            } else if p.started && p.snap.paused != p.last_paused {
                Some(("Playing/Progress", Some(if p.snap.paused { "pause" } else { "unpause" })))
            } else if p.started && p.last_report.elapsed() >= Duration::from_secs(10) {
                Some(("Playing/Progress", Some("timeupdate")))
            } else {
                None
            };
            if let Some((path, event)) = what { report(s, path, event); }
        }
        Event::Seeked(snap) => {
            p.snap = snap;
            if p.started { report(s, "Playing/Progress", Some("timeupdate")); }
        }
        Event::Ended { eof: true, .. } => {
            if p.snap.duration > 0.0 { p.snap.time = p.snap.duration; }
            stop(s, Some(tx));
        }
        Event::Ended { eof: false, error } => {
            p.error = Some(error.unwrap_or_else(|| "Playback stopped.".into()));
        }
    }
}

/// Sends a report in the background with the current position.
fn report(s: &mut State, path: &'static str, event: Option<&str>) {
    let (Some(p), Some(session)) = (s.playing.as_mut(), s.session.clone()) else { return };
    let Some(pb) = &p.pb else { return };
    p.last_report = Instant::now();
    p.last_paused = p.snap.paused;
    let mut body = json!({
        "ItemId": pb.item_id,
        "MediaSourceId": pb.media_source_id,
        "PlaySessionId": pb.play_session_id,
        "PositionTicks": (p.snap.time * 10_000_000.0) as i64,
        "IsPaused": p.snap.paused,
        "IsMuted": p.snap.muted,
        "VolumeLevel": p.snap.volume.round() as i64,
        "PlaybackRate": p.snap.speed,
        "PlayMethod": "DirectPlay",
        "CanSeek": true,
    });
    if let Some(e) = event { body["EventName"] = json!(e); }
    std::thread::spawn(move || {
        if std::env::var_os("PLAYA_DEBUG").is_some() { eprintln!("playa: report {path} {}", body["PositionTicks"]); }
        if let Err(e) = api::report(&session, path, body) { eprintln!("playa: report {path}: {e}"); }
    });
}

/// Leaves the player: reports where it stopped and refreshes resume points.
pub fn stop(s: &mut State, tx: Option<&mut Tx>) {
    let Some(mut p) = s.playing.take() else { return };
    if p.full_screen && let Some(tx) = tx { tx.set_full_screen(false); }
    let (session, player) = (s.session.clone(), p.player.take());
    let stopped = match (&p.pb, p.started) {
        (Some(pb), true) => Some(json!({
            "ItemId": pb.item_id,
            "MediaSourceId": pb.media_source_id,
            "PlaySessionId": pb.play_session_id,
            "PositionTicks": (p.snap.time * 10_000_000.0) as i64,
        })),
        _ => None,
    };
    let handle = s.handle.clone();
    // Tearing mpv down joins its threads; keep that off the UI thread.
    std::thread::spawn(move || {
        drop(player);
        if let (Some(session), Some(body)) = (session, stopped) {
            if let Err(e) = api::report(&session, "Playing/Stopped", body) { eprintln!("playa: report stopped: {e}"); }
            if let Some(h) = handle { h.update(|s, _| crate::refresh_after_playback(s)); }
        }
    });
}

// ── Commands ─────────────────────────────────────────────────────────────────────────

fn with(s: &mut State, f: impl FnOnce(&mut Playing)) {
    if let Some(p) = s.playing.as_mut() { p.active = Instant::now(); f(p); }
}

pub fn toggle_pause(s: &mut State) { with(s, |p| { p.snap.paused = !p.snap.paused; p.cmd(&["cycle", "pause"]) }) }
pub fn seek_by(s: &mut State, secs: f64) { with(s, |p| p.cmd(&["seek", &format!("{secs}"), "relative+exact"])) }
pub fn seek_to(s: &mut State, secs: f64) {
    with(s, |p| { p.snap.time = secs; p.cmd(&["seek", &format!("{secs:.3}"), "absolute+exact"]) })
}
pub fn set_volume(s: &mut State, v: f64) {
    with(s, |p| {
        let v = v.clamp(0.0, 100.0);
        p.snap.volume = v;
        if let Some(m) = &p.player { m.set("volume", &format!("{v:.0}")); if v > 0.0 { m.set("mute", "no"); } }
    })
}
pub fn toggle_mute(s: &mut State) { with(s, |p| { p.snap.muted = !p.snap.muted; p.cmd(&["cycle", "mute"]) }) }
pub fn set_speed(s: &mut State, v: f64) {
    with(s, |p| {
        let v = (v * 100.0).round() / 100.0;
        let v = v.clamp(0.5, 3.0);
        p.snap.speed = v;
        if let Some(m) = &p.player { m.set("speed", &format!("{v}")); }
    })
}
/// `kind` is "aid" or "sid"; `id` "no" turns subtitles off.
pub fn set_track(s: &mut State, kind: &str, id: &str) {
    let (kind, id) = (kind.to_string(), id.to_string());
    with(s, move |p| if let Some(m) = &p.player { m.set(&kind, &id) })
}
pub fn poke(s: &mut State) {
    if let Some(p) = s.playing.as_mut() { p.active = Instant::now(); }
}
pub fn toggle_full_screen(s: &mut State, tx: &mut Tx) {
    with(s, |p| { p.full_screen = !p.full_screen; tx.set_full_screen(p.full_screen) })
}

/// Speeds step by 0.5× (menu, S and D); R goes back to 1×.
pub const SPEEDS: [f64; 6] = [0.5, 1.0, 1.5, 2.0, 2.5, 3.0];

/// Player keys: Space, ←/→ (±10 s), ↑/↓ (volume), F, M, S/D (speed ∓0.5×), R (1×), Escape.
pub fn on_key(s: &mut State, ev: &KeyEvent, tx: &mut Tx) -> bool {
    if std::env::var_os("PLAYA_DEBUG").is_some() { eprintln!("playa: key {:?}", ev.key); }
    if s.playing.is_none() || ev.mods.cmd || ev.mods.ctrl { return false; }
    let speed = s.playing.as_ref().map_or(1.0, |p| p.snap.speed);
    let volume = s.playing.as_ref().map_or(100.0, |p| p.snap.volume);
    match &ev.key {
        Key::Text(t) if t == " " => toggle_pause(s),
        Key::Left => seek_by(s, -10.0),
        Key::Right => seek_by(s, if ev.mods.shift { 30.0 } else { 10.0 }),
        Key::Up => set_volume(s, volume + 5.0),
        Key::Down => set_volume(s, volume - 5.0),
        Key::Escape => {
            if s.playing.as_ref().is_some_and(|p| p.full_screen) { toggle_full_screen(s, tx); } else { stop(s, Some(tx)); }
        }
        Key::Text(t) => match t.to_lowercase().as_str() {
            "f" => toggle_full_screen(s, tx),
            "m" => toggle_mute(s),
            "s" => set_speed(s, speed - 0.5),
            "d" => set_speed(s, speed + 0.5),
            "r" => set_speed(s, 1.0),
            _ => return false,
        },
        _ => return false,
    }
    tx.instant();
    true
}

pub fn clock(secs: f64) -> String {
    let t = secs.max(0.0) as u64;
    if t >= 3600 { format!("{}:{:02}:{:02}", t / 3600, t / 60 % 60, t % 60) } else { format!("{}:{:02}", t / 60, t % 60) }
}
