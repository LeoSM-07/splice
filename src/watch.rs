//! Watch Together (Jellyfin SyncPlay) host wiring and anchored player popover.
//!
//! Sync logic lives in `splice_core::watch_together`: the pure engine emits HTTP/player effects.
//! This module runs those effects against the real transport and player, keeps the cached
//! human status, and draws:
//! - the bottom-toolbar two-person button (accent + participant badge in a group),
//! - the top-bar status pill (in a group only),
//! - the anchored popover above the toolbar button (start party / join list / in-group view),
//! - the opt-in developer diagnostics overlay (⌘K → Watch Together diagnostics).

use crate::api::{self, Session};
use crate::player_state::Snapshot;
use crate::popover;
use crate::view::Ui;
use crate::State;
use rune::tok::TextStyle;
use rune::{Align, Color, Cursor, El, HasPopup, ScrollSpec, Side, Spring, Transition, Tx, col, el, icon, row, text};
use rune_kit_core::{Button, ButtonVariant};
use splice_core::watch_together::{
    self as wt, Effect, Engine, EngineConfig, GroupRow, HttpRequest, Identity, PersonInfo,
    PlayerCommand, PlayerReport, Status, SyncHealth, WatchEvent,
};
pub use splice_core::watch_together::{UiLabel, UiLabelKind};
use std::cell::Cell;
use std::collections::VecDeque;
use std::time::Duration;

const WAKE: rune::WakeKey = rune::WakeKey::new(0x7761_7463_6877_6131);
const DIAG_KEY: &str = "watch-diag";
/// Matches the account popover's width; rows use the shared context-menu metrics from popover.rs.
const POPOVER_W: f32 = 272.0;
#[cfg(target_arch = "wasm32")]
const WEB_WS_ID: u32 = 1;

thread_local! {
    /// True while the engine swaps the player to another group item: `playback::stop`
    /// runs internally during the switch and must not make us leave the group.
    static SWITCHING: Cell<bool> = const { Cell::new(false) };
}

pub fn in_group(s: &State) -> bool {
    s.watch.engine.as_ref().is_some_and(|e| e.in_group())
        || s.watch.status.as_ref().is_some_and(|st| st.in_group)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ToastKind { Action, Buffering, Failure }

/// The single transient player toast (remote action, buffering, failure). Coalesces into one
/// slot so rapid events replace the label with a crossfade, never stacking.
struct WatchToast {
    label: String,
    kind: ToastKind,
    sticky: bool,
    until: f64,
}

/// How long a remote pause/resume or a failure toast stays up.
const REMOTE_TOAST_MS: f64 = 1_600.0;
const FAILURE_TOAST_MS: f64 = 2_400.0;

pub struct Watch {
    pub open: bool,
    pub diag: bool,
    pub(crate) engine: Option<Engine>,
    #[cfg(not(target_arch = "wasm32"))]
    ws: Option<wt::net::WsConnection>,
    #[cfg(target_arch = "wasm32")]
    web_ws_active: bool,
    status: Option<Status>,
    pub(crate) session_key: String,
    generation: u64,
    pending_pause: Option<bool>,
    toast: Option<WatchToast>,
    pub copied_until: f64,
    /// Headless screenshot scenes keep the player chrome up even without pointer motion.
    pub scene_chrome: bool,
}

impl Default for Watch {
    fn default() -> Self {
        let diag = std::env::var_os("SPLICE_WATCH_DIAG").is_some()
            || crate::store::read(DIAG_KEY).is_some_and(|b| b == b"1");
        Watch {
            open: false,
            diag,
            engine: None,
            #[cfg(not(target_arch = "wasm32"))]
            ws: None,
            #[cfg(target_arch = "wasm32")]
            web_ws_active: false,
            status: None,
            session_key: String::new(),
            generation: 0,
            pending_pause: None,
            toast: None,
            copied_until: 0.0,
            scene_chrome: false,
        }
    }
}

pub(crate) fn key_for(session: &Session) -> String {
    format!("{}|{}|{}", session.server, session.user_id, session.device_id)
}

/// Drops all Watch Together state (called when the player closes or the profile changes).
pub fn reset(s: &mut State, leave: bool) {
    if let Some(mut engine) = s.watch.engine.take() {
        let now = wt::now_ms();
        let fx = engine.shutdown(now, leave);
        s.watch.ws_cleanup();
        pump(s, fx);
    }
    #[cfg(target_arch = "wasm32")]
    if s.watch.web_ws_active {
        wt::net::web_ws_close(WEB_WS_ID);
        s.watch.web_ws_active = false;
    }
    s.watch.open = false;
    s.watch.status = None;
    s.watch.pending_pause = None;
    s.watch.toast = None;
    s.watch.session_key.clear();
    if let Some(p) = s.playing.as_mut() { p.clear_preview(); }
}

impl Watch {
    fn ws_cleanup(&mut self) {
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(ws) = self.ws.take() {
            ws.close();
        }
    }
}

fn ensure_started(s: &mut State) {
    let Some(session) = s.session.clone() else { return };
    let key = key_for(&session);
    if s.watch.engine.is_some() && s.watch.session_key == key {
        return;
    }
    if s.watch.engine.is_some() {
        reset(s, true);
    }
    let identity = Identity {
        device_id: session.device_id.clone(),
        user_id: session.user_id.clone(),
        user_name: session.user_name.clone(),
        session_id: None,
    };
    let mut engine = Engine::new(identity, EngineConfig::default());
    let now = wt::now_ms();
    let fx = engine.start(now);
    engine.set_ui_open(s.watch.open);
    s.watch.engine = Some(engine);
    s.watch.session_key = key;
    s.watch.generation = s.generation;
    pump(s, fx);
}

pub fn open_popover(s: &mut State, tx: &mut Tx) {
    if s.watch.open {
        return;
    }
    s.watch.open = true;
    ensure_started(s);
    let now = wt::now_ms();
    if let Some(e) = s.watch.engine.as_mut() {
        e.set_ui_open(true);
        let fx = e.user_request_groups(now);
        pump(s, fx);
    }
    refresh_cache(s);
    popover::opening(tx);
    tx.animated();
    tx.focus_when_shown("watch/start", false);
}

pub fn close_popover(s: &mut State, tx: &mut Tx) {
    s.watch.open = false;
    if let Some(e) = s.watch.engine.as_mut() {
        e.set_ui_open(false);
    }
    // Keep the engine alive only while we are in a group; otherwise stop its websocket and
    // polling until the popover is opened again.
    if !in_group(s) && s.watch.engine.is_some() {
        reset(s, false);
    }
    popover::closing(tx);
    tx.return_focus("player/watch", false);
    tx.animated();
}

pub fn toggle_popover(s: &mut State, tx: &mut Tx) {
    if s.watch.open {
        close_popover(s, tx);
    } else {
        open_popover(s, tx);
    }
}

/// The player closed normally (Back, error, etc.): leave the group if we were in one.
pub fn on_player_closed(s: &mut State) {
    if SWITCHING.with(|c| c.get()) {
        return;
    }
    if s.watch.engine.is_some() {
        reset(s, true);
    }
}

pub fn create_group(s: &mut State) {
    ensure_started(s);
    let now = wt::now_ms();
    if let Some(e) = s.watch.engine.as_mut() {
        e.set_ui_open(true);
        let fx = e.user_create_group(now, "");
        pump(s, fx);
    }
    refresh_cache(s);
}

pub fn join_group(s: &mut State, group_id: String) {
    ensure_started(s);
    let now = wt::now_ms();
    if let Some(e) = s.watch.engine.as_mut() {
        e.set_ui_open(true);
        let fx = e.user_join_group(now, &group_id);
        pump(s, fx);
    }
    refresh_cache(s);
}

pub fn leave_group(s: &mut State) {
    let now = wt::now_ms();
    let fx = s.watch.engine.as_mut().map(|e| e.user_leave_group(now)).unwrap_or_default();
    pump(s, fx);
    // Leaving keeps local playback going uninterrupted; just restore normal speed.
    crate::playback::watch_set_rate(s, 1.0);
    refresh_cache(s);
}

pub fn resync_now(s: &mut State) {
    let now = wt::now_ms();
    let fx = s.watch.engine.as_mut().map(|e| e.user_resync(now)).unwrap_or_default();
    pump(s, fx);
    refresh_cache(s);
}

// ── Player interception while in a group ───────────────────────────────────────────────

pub fn toggle_pause(s: &mut State) -> bool {
    if !in_group(s) || !s.watch.engine.as_ref().is_some_and(|e| e.in_group()) {
        return false;
    }
    let paused = s.playing.as_ref().is_some_and(|p| p.snap.paused);
    let now = wt::now_ms();
    let fx = s.watch.engine.as_mut().map(|e| if paused { e.user_unpause(now) } else { e.user_pause(now) }).unwrap_or_default();
    pump(s, fx);
    true
}

pub fn seek(s: &mut State, secs: f64) -> bool {
    if !s.watch.engine.as_ref().is_some_and(|e| e.in_group()) {
        return false;
    }
    let target = secs.max(0.0);
    if let Some(p) = s.playing.as_mut() { p.preview_seek(target); }
    let now = wt::now_ms();
    let fx = s.watch.engine.as_mut().map(|e| e.user_seek(now, target)).unwrap_or_default();
    pump(s, fx);
    crate::now_playing::sync(s);
    true
}

pub fn seek_by(s: &mut State, delta: f64) -> bool {
    if !s.watch.engine.as_ref().is_some_and(|e| e.in_group()) {
        return false;
    }
    let cur = s.playing.as_ref().map(|p| p.display_time()).unwrap_or(0.0);
    let dur = s.playing.as_ref().map(|p| p.snap.duration).unwrap_or(0.0);
    seek(s, (cur + delta).clamp(0.0, dur.max(0.0)))
}

pub fn next_item(s: &mut State) -> bool {
    if !s.watch.engine.as_ref().is_some_and(|e| e.in_group()) {
        return false;
    }
    let now = wt::now_ms();
    let fx = s.watch.engine.as_mut().map(|e| e.user_next(now)).unwrap_or_default();
    pump(s, fx);
    true
}

pub fn previous_item(s: &mut State) -> bool {
    if !s.watch.engine.as_ref().is_some_and(|e| e.in_group()) {
        return false;
    }
    let now = wt::now_ms();
    let fx = s.watch.engine.as_mut().map(|e| e.user_previous(now)).unwrap_or_default();
    pump(s, fx);
    true
}

pub fn on_ended(s: &mut State) -> bool {
    if !s.watch.engine.as_ref().is_some_and(|e| e.in_group()) {
        return false;
    }
    if let Some(p) = s.playing.as_mut() {
        p.snap.paused = true;
    }
    let now = wt::now_ms();
    let fx = s.watch.engine.as_mut().map(|e| e.user_reported_ended(now)).unwrap_or_default();
    pump(s, fx);
    true
}

// ── Effect execution ────────────────────────────────────────────────────────────────────

fn pump(s: &mut State, effects: Vec<Effect>) {
    let mut queue: VecDeque<Effect> = effects.into();
    while let Some(effect) = queue.pop_front() {
        match effect {
            Effect::Http(req) => execute_http(s, req, &mut queue),
            Effect::WsConnect => {
                let Some(session) = s.session.clone() else { continue };
                let url = wt::net::ws_url(&session);
                let auth = api::auth(&session.device_id, session.token.as_deref());
                #[cfg(not(target_arch = "wasm32"))]
                {
                    if s.sync || s.handle.is_none() {
                        continue;
                    }
                    s.watch.ws_cleanup();
                    let generation = s.generation;
                    let handle = s.handle.clone();
                    let Some(h) = handle else { continue };
                    let conn = wt::net::spawn_ws(&url, &auth, move |ev| {
                        let h2 = h.clone();
                        let _ = h2.update(move |s, tx| {
                            if s.generation == generation {
                                tx.animated();
                                on_ws_event(s, ev);
                            }
                        });
                    });
                    s.watch.ws = Some(conn);
                }
                #[cfg(target_arch = "wasm32")]
                {
                    let _ = auth;
                    wt::net::web_ws_open(WEB_WS_ID, &url);
                    s.watch.web_ws_active = true;
                }
            }
            Effect::WsClose => {
                s.watch.ws_cleanup();
                #[cfg(target_arch = "wasm32")]
                if s.watch.web_ws_active {
                    wt::net::web_ws_close(WEB_WS_ID);
                    s.watch.web_ws_active = false;
                }
            }
            Effect::Player(cmd) => apply_player(s, cmd, &mut queue),
        }
    }
}

fn execute_http(s: &mut State, req: HttpRequest, queue: &mut VecDeque<Effect>) {
    let Some(session) = s.session.clone() else { return };
    if s.sync {
        let now = wt::now_ms();
        let outcome = wt::net::execute_http(&session, &req);
        let fx = s.watch.engine.as_mut().map(|e| e.on_http(now, req.id, outcome)).unwrap_or_default();
        queue.extend(fx);
        return;
    }
    let Some(handle) = s.handle.clone() else {
        crate::task::spawn("watch-http", move || {
            let _ = wt::net::execute_http(&session, &req);
        });
        return;
    };
    let generation = s.generation;
    let id = req.id;
    crate::task::spawn("watch-http", move || {
        let outcome = wt::net::execute_http(&session, &req);
        let _ = handle.update(move |s, tx| {
            if s.generation != generation {
                return;
            }
            let now = wt::now_ms();
            let fx = s.watch.engine.as_mut().map(|e| e.on_http(now, id, outcome)).unwrap_or_default();
            let had_fx = !fx.is_empty();
            if had_fx {
                pump(s, fx);
            }
            let toast_changed = refresh_cache(s);
            if had_fx || toast_changed {
                tx.animated();
            }
        });
    });
}

fn on_ws_event(s: &mut State, ev: wt::net::WsEvent) {
    let now = wt::now_ms();
    let fx = match ev {
        wt::net::WsEvent::Connected => s.watch.engine.as_mut().map(|e| e.on_ws_connected(now)).unwrap_or_default(),
        wt::net::WsEvent::Text(text) => s.watch.engine.as_mut().map(|e| e.on_ws_text(now, &text)).unwrap_or_default(),
        wt::net::WsEvent::Disconnected(reason) => s.watch.engine.as_mut().map(|e| e.on_ws_disconnected(now, Some(reason))).unwrap_or_default(),
    };
    if !fx.is_empty() {
        pump(s, fx);
    }
    refresh_cache(s);
}

fn apply_player(s: &mut State, cmd: PlayerCommand, queue: &mut VecDeque<Effect>) {
    match cmd {
        PlayerCommand::Pause => crate::playback::watch_set_paused(s, true),
        PlayerCommand::Play => crate::playback::watch_set_paused(s, false),
        PlayerCommand::Seek { position } => crate::playback::watch_seek(s, position),
        PlayerCommand::SetRate(rate) => crate::playback::watch_set_rate(s, rate),
        PlayerCommand::Stop => {
            SWITCHING.with(|c| c.set(true));
            crate::playback::stop(s, None);
            SWITCHING.with(|c| c.set(false));
            if let Some(mut engine) = s.watch.engine.take() {
                let now = wt::now_ms();
                let fx = engine.shutdown(now, false);
                s.watch.ws_cleanup();
                queue.extend(fx);
            }
            s.watch.open = false;
            s.watch.status = None;
        }
        PlayerCommand::Load { item_id, position, paused } => load_item(s, item_id, position, paused),
    }
}

fn load_item(s: &mut State, item_id: String, position: f64, paused: bool) {
    let same = s.playing.as_ref().is_some_and(|p| p.item_id == item_id);
    if same {
        crate::playback::watch_seek(s, position);
        crate::playback::watch_set_paused(s, paused);
        return;
    }
    let Some(session) = s.session.clone() else { return };
    SWITCHING.with(|c| c.set(true));
    crate::playback::play(s, item_id.clone(), "Watch Together".into(), "".into(), position.max(0.0));
    SWITCHING.with(|c| c.set(false));
    s.watch.pending_pause = Some(paused);
    let Some(handle) = s.handle.clone().filter(|_| !s.sync) else { return };
    let generation = s.generation;
    crate::task::spawn("watch-title", move || {
        let name = api::item_names(&session, std::slice::from_ref(&item_id)).ok()
            .and_then(|mut v| v.drain(..).next())
            .map(|i| i.name)
            .filter(|n| !n.is_empty());
        let Some(name) = name else { return };
        let _ = handle.update(move |s, tx| {
            if s.generation != generation { return; }
            if let Some(p) = s.playing.as_mut() {
                if p.item_id == item_id {
                    p.title = name;
                    tx.animated();
                }
            }
        });
    });
}

fn show_toast(s: &mut State, label: String, kind: ToastKind, sticky: bool, now: f64) -> bool {
    let life = match kind {
        ToastKind::Failure => FAILURE_TOAST_MS,
        ToastKind::Action | ToastKind::Buffering => REMOTE_TOAST_MS,
    };
    s.watch.toast = Some(WatchToast { label, kind, sticky, until: now + life });
    true
}

fn apply_watch_event(s: &mut State, ev: WatchEvent, now: f64) -> bool {
    match ev {
        WatchEvent::Failure(message) => show_toast(s, message, ToastKind::Failure, false, now),
        WatchEvent::Paused { who } => show_toast(
            s, who.map(|n| format!("{n} paused")).unwrap_or_else(|| "Paused".into()), ToastKind::Action, false, now),
        WatchEvent::Resumed { who } => show_toast(
            s, who.map(|n| format!("{n} resumed")).unwrap_or_else(|| "Resumed".into()), ToastKind::Action, false, now),
        WatchEvent::Buffering { who } => show_toast(
            s, who.map(|n| format!("{n} is buffering…")).unwrap_or_else(|| "Someone is buffering…".into()),
            ToastKind::Buffering, true, now),
        WatchEvent::BufferingEnded => {
            if s.watch.toast.as_ref().is_some_and(|t| t.kind == ToastKind::Buffering) {
                s.watch.toast = None;
                true
            } else {
                false
            }
        }
    }
}

fn refresh_cache(s: &mut State) -> bool {
    let now = wt::now_ms();
    let (status, events) = {
        let Some(engine) = s.watch.engine.as_mut() else { return false };
        (engine.status(now), engine.drain_events())
    };
    s.watch.status = Some(status);
    let mut changed = false;
    for ev in events {
        changed |= apply_watch_event(s, ev, now);
    }
    changed
}

// ── Per-tick driver (called from the player tick) ──────────────────────────────────────

pub fn tick(s: &mut State, tx: &mut Tx) -> bool {
    if let Some(session) = &s.session {
        if !s.watch.session_key.is_empty() && s.watch.session_key != key_for(session) {
            reset(s, false);
        }
    } else {
        return false;
    }
    let now = wt::now_ms();
    let mut changed = false;
    if s.watch.toast.as_ref().is_some_and(|t| !t.sticky && now >= t.until) {
        s.watch.toast = None;
        changed = true;
    }
    if s.watch.engine.is_none() {
        // With diagnostics on, keep the engine live while the player is open even if the
        // popover has not been opened yet (the overlay shows live clock/link/peer state).
        if s.watch.diag && !s.watch.scene_chrome && s.playing.is_some() {
            ensure_started(s);
        } else {
            return changed;
        }
    }

    #[cfg(target_arch = "wasm32")]
    if s.watch.web_ws_active {
        for ev in wt::net::web_ws_poll(WEB_WS_ID) {
            on_ws_event(s, ev);
            changed = true;
        }
    }

    if let Some(paused) = s.watch.pending_pause {
        let ready = s.playing.as_ref().is_some_and(|p| p.player.is_some());
        if ready {
            crate::playback::watch_set_paused(s, paused);
            s.watch.pending_pause = None;
            changed = true;
        }
    }

    let report = player_report(s);
    let fx = s.watch.engine.as_mut().map(|e| e.tick(now, &report)).unwrap_or_default();
    if !fx.is_empty() {
        pump(s, fx);
        changed = true;
    }
    let prev = s.watch.status.clone();
    let toast_changed = refresh_cache(s);
    if s.watch.status != prev || toast_changed {
        changed = true;
    }
    let delay = if in_group(s) { 80 } else if s.watch.open { 200 } else { 400 };
    tx.wake_after_key(WAKE, Duration::from_millis(delay));
    changed
}

fn player_report(s: &State) -> PlayerReport {
    let Some(p) = s.playing.as_ref() else { return PlayerReport::default() };
    PlayerReport {
        item_id: Some(p.item_id.clone()),
        position: p.display_time(),
        duration: p.snap.duration,
        paused: p.snap.paused,
        loaded: p.snap.loaded && p.player.is_some(),
        buffering: p.snap.buffering,
        rate: p.snap.speed.max(0.1),
        ended: false,
    }
}

// ── Palette diagnostics toggle + clipboard ─────────────────────────────────────────────

pub fn diag_enabled(s: &State) -> bool {
    s.watch.diag
}

pub fn diag_label(s: &State) -> &'static str {
    if s.watch.diag { "Hide Watch Together diagnostics" } else { "Show Watch Together diagnostics" }
}

pub fn toggle_diag(s: &mut State) {
    s.watch.diag = !s.watch.diag;
    crate::store::write(DIAG_KEY, if s.watch.diag { b"1" } else { b"0" });
    if s.watch.diag && !s.watch.scene_chrome && s.playing.is_some() && s.watch.engine.is_none() {
        ensure_started(s);
    }
}

fn diagnostics_text(s: &State) -> String {
    let Some(st) = &s.watch.status else { return "Watch Together is not connected.".into() };
    let mut out = String::new();
    out.push_str("Watch Together diagnostics\n");
    out.push_str(&format!("group_state={:?} in_group={} you={} paused={} buffering={}\n", st.group_state, st.in_group, if st.paused { "paused" } else { "playing" }, st.paused, st.buffering));
    out.push_str(&format!("drift smoothed={:.0}ms raw={:.0}ms rate={:.3}x\n", st.smoothed_drift_ms, st.raw_drift_ms, st.local_rate));
    match &st.last_correction {
        Some((k, size, age)) if k == "rate" => out.push_str(&format!("last_correction=rate {size:.3}x age={age:.0}ms\n")),
        Some((k, _size, age)) if k == "rate reset" => out.push_str(&format!("last_correction=rate 1.000x age={age:.0}ms\n")),
        Some((k, size, age)) => out.push_str(&format!("last_correction={k} size={size:+.1}ms age={age:.0}ms\n")),
        None => out.push_str("last_correction=none\n"),
    }
    out.push_str(&format!("seeks={} nudges={} dropped_dupes_stale={} retries={} buffering_sent={} buffering_suppressed={}\n", st.seeks, st.nudges, st.dropped_dupes_stale, st.retries, st.buffering_reports, st.buffering_suppressed));
    out.push_str(&format!("clock_jitter=±{:.1}ms rtt={:.1}ms samples={} synced={}\n", st.clock_jitter_ms, if st.rtt_ms.is_finite() { st.rtt_ms } else { 0.0 }, st.clock_samples, st.clock_synced));
    out.push_str(&format!("ws_connected={} attempts={} label={}\n", st.ws_connected, st.ws_attempts, st.label.text));
    for p in &st.peers {
        out.push_str(&format!("peer {} in_group={} paused={} buffering={} drift={:.0}ms fresh={}\n", p.user_name, p.in_group, p.paused, p.buffering, p.drift_ms, p.fresh));
    }
    if let Some(e) = &st.error { out.push_str(&format!("error={e}\n")); }
    out
}

pub fn copy_diagnostics(s: &mut State) {
    let text = diagnostics_text(s);
    s.watch.copied_until = wt::now_ms() + 1_600.0;
    #[cfg(not(target_arch = "wasm32"))]
    {
        std::thread::spawn(move || {
            use std::io::Write;
            if let Ok(mut child) = std::process::Command::new("pbcopy").stdin(std::process::Stdio::piped()).spawn() {
                if let Some(mut stdin) = child.stdin.take() {
                    let _ = stdin.write_all(text.as_bytes());
                }
                let _ = child.wait();
            }
        });
    }
    #[cfg(target_arch = "wasm32")]
    {
        js_watch_copy(&text);
    }
}

#[cfg(target_arch = "wasm32")]
#[wasm_bindgen::prelude::wasm_bindgen(inline_js = "export function watchCopy(text) { try { navigator.clipboard.writeText(text); } catch (e) {} }")]
extern "C" {
    #[wasm_bindgen::prelude::wasm_bindgen(js_name = watchCopy)]
    fn js_watch_copy(text: &str);
}

// ── UI: toolbar button + status pill ────────────────────────────────────────────────────

fn status_of(s: &State) -> Option<&Status> {
    s.watch.status.as_ref()
}

pub fn toolbar_button(s: &State, _ui: &Ui) -> El {
    let st = status_of(s);
    let active = st.is_some_and(|st| st.in_group);
    let count = st.map(|st| st.participants.len().max(1)).unwrap_or(1);
    let mut b = row().key("player/watch").role("button").label("Watch Together").help("Watch Together")
        .help_above().focusable(true).w(40.0).h(40.0).center().radius(20.0).cursor(Cursor::Pointer)
        .hover_fill(Color::srgb(0xffffff).alpha(0.14)).press_fill(Color::srgb(0xffffff).alpha(0.22))
        .has_popup(HasPopup::Menu).expanded(s.watch.open)
        .on_press(|s: &mut State, tx: &mut Tx| toggle_popover(s, tx))
        .child(icon(&crate::player_icons::WATCH_TOGETHER, 22.0).color(Color::srgb(0xffffff)).a11y_hidden());
    if active {
        b = b.child(el().pin(None, Some(3.0), Some(3.0), None).size(14.0, 14.0).radius(7.0).center()
            .fill(Color::srgb(0xffffff))
            .child(text(format!("{count}")).font(TextStyle::new(9.5, 600.0)).color(Color::srgb(0x000000))));
    }
    b
}

pub fn status_pill(s: &State, ui: &Ui) -> Option<El> {
    let st = status_of(s)?;
    if !st.in_group { return None; }
    let label = if st.label.text.is_empty() { "Watching together".to_string() } else { st.label.text.clone() };
    let kind = st.label.kind;
    let dot = match kind {
        UiLabelKind::WatchingTogether => crate::view::online_green(),
        UiLabelKind::CatchingUp | UiLabelKind::WaitingFor | UiLabelKind::Reconnecting => crate::view::gold(),
        UiLabelKind::None => crate::view::online_green(),
    };
    Some(row().key("player/watch-pill").role("status").label(label.clone())
        .h(40.0).px(14.0).gap(8.0).items_center().radius(20.0).inert()
        // Content-sized and right-anchored: the pill and its contents spring their layout as
        // the width grows or shrinks leftward, alongside the label crossfade.
        .motion(if ui.reduced { Spring::NONE } else { Spring::new(0.22, 0.0) })
        .fill(Color::srgb(0xffffff).alpha(0.1))
        .child(el().size(8.0, 8.0).radius(4.0).fill(dot).a11y_hidden())
        .child(text(label.clone()).key(format!("watch-pill-text/{kind:?}/{label}")).font(TextStyle::new(12.5, 400.0))
            .color(Color::srgb(0xffffff)).a11y_hidden()
            .transition(Transition::opacity().springs(rune::SpringPair::new(Spring::new(0.16, 0.0), Spring::new(0.16, 0.0)))))
    )
}

// ── UI: anchored popover (same surface/row metrics as the context menus) ───────────────

fn person_avatar(s: &State, ui: &Ui, person: &PersonInfo, size: f32) -> El {
    let mut uid = person.user_id.clone();
    let mut tag = person.image_tag.clone();
    if let Some(sess) = &s.session {
        if sess.user_name.eq_ignore_ascii_case(&person.name) {
            if uid.is_none() { uid = Some(sess.user_id.clone()); }
            if tag.is_none() {
                tag = s.profiles.list().iter().find(|p| p.user_id == sess.user_id).and_then(|p| p.image_tag.clone());
            }
        }
    }
    crate::profiles::user_avatar(s, ui, &person.name, uid.as_deref(), tag.as_deref(), size)
}

fn people_of_group(g: &GroupRow) -> Vec<PersonInfo> {
    if !g.people.is_empty() {
        g.people.clone()
    } else {
        g.participants.iter().map(|n| PersonInfo { name: n.clone(), user_id: None, image_tag: None }).collect()
    }
}

fn people_of_status(st: &Status) -> Vec<PersonInfo> {
    if !st.people.is_empty() {
        st.people.clone()
    } else {
        st.participants.iter().map(|n| PersonInfo { name: n.clone(), user_id: None, image_tag: None }).collect()
    }
}

/// At most two avatars, overlapping like a small stack. Every row reserves the same slot,
/// sized for two overlapping avatars, so single-avatar rows keep their text aligned.
fn stacked_avatars(s: &State, ui: &Ui, people: &[PersonInfo], size: f32) -> El {
    let t = &ui.t;
    let overlap = size * 0.35;
    let slot = size * 2.0 - overlap;
    let mut r = row().w(slot).h(size).items_center();
    if let Some(p) = people.first() {
        r = r.child(person_avatar(s, ui, p, size));
    }
    if let Some(p) = people.get(1) {
        let ring = popover::menu_bg(t);
        r = r.child(el().size(size, size).radius(size / 2.0).center().fill(ring).ml(-overlap)
            .child(person_avatar(s, ui, p, size - 3.0)));
    }
    r
}

fn join_row(s: &State, ui: &Ui, g: &GroupRow) -> El {
    let t = &ui.t;
    let gid = g.group_id.clone();
    let names = if g.participants.is_empty() { "No one yet".to_string() } else { g.participants.join(", ") };
    let line2 = if g.subtitle.is_empty() { names.clone() } else { format!("{names} · {}", g.subtitle) };
    let people = people_of_group(g);
    let content = row().w_full().items_center().gap(8.0)
        .child(stacked_avatars(s, ui, &people, 20.0))
        .child(col().gap(1.0).grow(1.0).shrink().min_w(0.0)
            .child(text(g.title.as_str()).font(popover::LABEL).color(popover::menu_text(t)).truncate())
            .child(text(line2.clone()).font(TextStyle::new(11.5, 400.0)).color(t.text_secondary).truncate()))
        .child(icon(if g.paused { &crate::player_icons::PAUSE } else { &crate::player_icons::PLAY }, 12.0)
            .color(t.text_secondary).a11y_hidden());
    let motion = if ui.reduced { Spring::NONE } else { Spring::new(0.22, 0.0) };
    let presence = if ui.reduced { Transition::none() } else {
        Transition::opacity().springs(rune::SpringPair::new(Spring::new(0.22, 0.0), Spring::new(0.17, 0.0)))
    };
    popover::custom_row(t, format!("watch/join/{gid}"), format!("Join {} — {}. {}", g.group_name, g.title, line2), content, 42.0,
        move |s: &mut State, tx: &mut Tx| { join_group(s, gid.clone()); tx.instant(); })
        .motion(motion).transition(presence)
}

fn start_row(ui: &Ui) -> El {
    let t = &ui.t;
    let line = popover::Line::new("Start a watch party")
        .lead(popover::glyph(&crate::player_icons::WATCH_TOGETHER, t.text_secondary));
    popover::line(t, "watch/start".into(), line, false, None, |s: &mut State, tx: &mut Tx| {
        create_group(s);
        tx.instant();
    })
}

fn leave_row(ui: &Ui) -> El {
    let t = &ui.t;
    popover::option(t, "watch/leave".into(), "Leave watch party",
        Some(popover::glyph(&crate::icons::SIGN_OUT, t.text_secondary)), false, None,
        |s: &mut State, tx: &mut Tx| { leave_group(s); close_popover(s, tx); })
}

fn empty_row(ui: &Ui) -> El {
    let t = &ui.t;
    row().key("watch/empty").role("note").h(popover::ROW_H).mx(popover::INSET).pl(popover::ROW_PX).pr(popover::ROW_PR)
        .gap(popover::GAP).items_center()
        .child(el().w(popover::GLYPH))
        .child(text("No one else is watching").font(popover::LABEL).color(t.text_secondary))
}

fn loading_row(show_spinner: bool) -> El {
    let mut r = row().key("watch/loading").h(popover::ROW_H).mx(popover::INSET).pl(popover::ROW_PX).pr(popover::ROW_PR)
        .items_center();
    if show_spinner {
        r = r.child(crate::player_view::spinner());
    }
    r
}

pub fn popover_overlay(s: &State, ui: &Ui) -> Option<El> {
    if !s.watch.open { return None; }
    let t = &ui.t;
    let st = s.watch.status.clone();
    let in_group = st.as_ref().is_some_and(|x| x.in_group);
    let mut body = col().w_full();
    let motion = if ui.reduced { Spring::NONE } else { Spring::new(0.22, 0.0) };

    if !in_group {
        body = body.child(start_row(ui));
        let groups = st.as_ref().map(|st| st.groups.clone()).unwrap_or_default();
        let (loaded, loading, spinner) = st.as_ref()
            .map(|st| (st.groups_loaded, st.groups_loading, st.groups_spinner))
            .unwrap_or((false, false, false));
        if !groups.is_empty() {
            body = body.child(popover::divider(t));
            let mut rows = col().key("watch/groups").w_full().max_h(252.0).scroll(ScrollSpec::default()).motion(motion);
            for g in &groups {
                rows = rows.child(join_row(s, ui, g));
            }
            body = body.child(rows);
        } else if !loaded && loading {
            body = body.child(loading_row(spinner));
        } else {
            body = body.child(empty_row(ui));
        }
    } else if let Some(st) = &st {
        let people = people_of_status(st);
        for (i, person) in people.iter().enumerate() {
            let is_me = s.session.as_ref().is_some_and(|sess| sess.user_name.eq_ignore_ascii_case(&person.name));
            let peer = st.peers.iter().find(|p| p.in_group && p.fresh && p.user_name.eq_ignore_ascii_case(&person.name));
            let quiet_state: Option<&'static str> = if is_me {
                if st.buffering { Some("Buffering…") } else if st.paused { Some("Paused") } else { None }
            } else if let Some(p) = peer {
                if p.buffering { Some("Buffering…") } else if p.paused { Some("Paused") } else { None }
            } else if st.group_state == splice_core::watch_together::protocol::GroupState::Paused {
                Some("Paused")
            } else {
                None
            };
            let label = if is_me { format!("{} (you)", person.name) } else { person.name.clone() };
            let mut line = popover::Line::new(&label).lead(person_avatar(s, ui, person, 20.0));
            if let Some(text_state) = quiet_state { line = line.trailing(text_state); }
            body = body.child(popover::static_line(t, format!("watch/person/{i}"), line));
        }
        body = body.child(popover::divider(t));
        body = body.child(leave_row(ui));
    }

    let surface = popover::surface::<State>(&ui.k, t, "watch/popover", "Watch Together", POPOVER_W)
        .focusable(true).on_escape(close_popover)
        .motion(motion)
        .child(body);
    let placed = if ui.reduced {
        surface.anchored_fit("player/watch".to_owned(), Side::Top, Align::End, popover::TOOLBAR_GAP).anchored_round()
    } else {
        popover::place(surface, "player/watch", Side::Top, Align::End, popover::TOOLBAR_GAP)
    };
    Some(popover::scrim::<State>("watch/scrim", close_popover).child(placed))
}

// ── UI: developer diagnostics overlay ───────────────────────────────────────────────────

pub fn diagnostics_overlay(s: &State, ui: &Ui) -> Option<El> {
    if !s.watch.diag { return None; }
    let st = s.watch.status.clone().unwrap_or_else(empty_status);
    let mono = TextStyle::new(10.5, 400.0).lh(15.0).mono();
    let faint = Color::srgb(0xffffff).alpha(0.62);
    let ink = Color::srgb(0xffffff).alpha(0.92);
    let line = |label: &'static str, value: String| row().w_full().gap(8.0)
        .child(text(label).font(mono).color(faint).w(86.0))
        .child(text(value).font(mono).color(ink).grow(1.0).shrink().min_w(0.0).truncate());
    let corr = match &st.last_correction {
        Some((k, size, age)) if k == "rate" => format!("rate → {size:.3}× · {:.1}s ago", age / 1000.0),
        Some((k, _size, age)) if k == "rate reset" => format!("rate → 1.000× · {:.1}s ago", age / 1000.0),
        Some((k, size, age)) => format!("{k} {size:+.0}ms · {:.1}s ago", age / 1000.0),
        None => "none".into(),
    };
    let peers = if st.peers.is_empty() {
        "none".to_string()
    } else {
        st.peers.iter().map(|p| format!("{} {:.0}ms{}", p.user_name, p.drift_ms, if p.buffering { " buf" } else if p.paused { " paused" } else { "" })).collect::<Vec<_>>().join(", ")
    };
    let group = format!("{:?} · you {}", st.group_state, if st.buffering { "buffering" } else if st.paused { "paused" } else { "playing" });
    let mut panel = col().key("player/watch-diag").w(352.0).gap(1.0).px(11.0).py(9.0).radius(9.0)
        .fill(Color::srgb(0x0c0c0c).alpha(0.82)).border(1.0, Color::srgb(0xffffff).alpha(0.14))
        .on_press(|_: &mut State| {});
    panel = panel.child(row().w_full().items_center().gap(8.0)
        .child(text("Watch Together · diagnostics").font(TextStyle::new(10.5, 600.0)).color(ink).grow(1.0)));
    panel = panel.child(line("group", group));
    panel = panel.child(line("drift", format!("{:.0} ms smoothed · {:.0} ms raw · {:.3}×", st.smoothed_drift_ms, st.raw_drift_ms, st.local_rate)));
    panel = panel.child(line("last fix", corr));
    panel = panel.child(line("corrections", format!("seeks {} · nudges {}", st.seeks, st.nudges)));
    panel = panel.child(line("reliability", format!("dropped {} · retries {}", st.dropped_dupes_stale, st.retries)));
    panel = panel.child(line("buffering", format!("reports {} · suppressed {}", st.buffering_reports, st.buffering_suppressed)));
    panel = panel.child(line("clock", format!("jitter ±{:.1} ms · RTT {:.1} ms", st.clock_jitter_ms, if st.rtt_ms.is_finite() { st.rtt_ms } else { 0.0 })));
    panel = panel.child(line("link", format!("{} · peers {}", if st.ws_connected { "WS connected" } else { "WS reconnecting" }, peers)));
    let now = wt::now_ms();
    let copied = now < s.watch.copied_until;
    panel = panel.child(row().w_full().gap(6.0).pt(5.0)
        .child(Button::new("Resync now").variant(ButtonVariant::Ghost)
            .on_press(|s: &mut State| resync_now(s)).build(&ui.k).key("watch/diag/resync"))
        .child(Button::new(if copied { "Copied" } else { "Copy log" }).variant(ButtonVariant::Ghost)
            .on_press(|s: &mut State| copy_diagnostics(s)).build(&ui.k).key("watch/diag/copy")));
    Some(panel.pin(Some(16.0), None, None, Some(84.0)))
}

fn empty_status() -> Status {
    Status {
        started: false, in_group: false, group_id: None, group_name: String::new(),
        group_state: splice_core::watch_together::protocol::GroupState::Idle,
        participants: Vec::new(), people: Vec::new(), peers: Vec::new(), health: SyncHealth::Idle,
        offset_ms: 0.0, rtt_ms: f64::INFINITY, clock_samples: 0, clock_synced: false,
        ws_connected: false, ws_attempts: 0, drift_ms: 0.0, rate: 1.0, paused: false,
        buffering: false, pending_requests: 0, watchdog_actions: 0, peer_repairs: 0,
        malformed: 0, error: None,
        label: UiLabel::default(), groups: Vec::new(), groups_loaded: false, groups_loading: false, groups_spinner: false,
        raw_drift_ms: 0.0, smoothed_drift_ms: 0.0,
        last_correction: None, seeks: 0, nudges: 0, dropped_dupes_stale: 0,
        retries: 0, buffering_reports: 0, buffering_suppressed: 0, clock_jitter_ms: 0.0, local_rate: 1.0,
    }
}

// ── Keyboard handling while the popover is open ─────────────────────────────────────────

pub fn on_key(s: &mut State, ev: &rune::KeyEvent, tx: &mut Tx) -> bool {
    if !s.watch.open { return false; }
    let plain = !ev.mods.alt && !ev.mods.cmd && !ev.mods.shift;
    match &ev.key {
        rune::Key::Escape | rune::Key::Tab => {
            close_popover(s, tx);
            true
        }
        _ if plain => true,
        _ => false,
    }
}

/// Headless screenshot scenes: inject a canned status without touching the network.
pub fn seed_scene(s: &mut State, open: bool, status: Option<Status>, diag: bool) {
    s.watch.open = open;
    s.watch.scene_chrome = true;
    s.watch.status = status;
    s.watch.diag = diag;
    s.watch.toast = None;
}

/// Headless screenshot scenes: show a transient player toast label.
pub fn seed_toast(s: &mut State, label: &str, sticky: bool) {
    let now = wt::now_ms();
    s.watch.toast = Some(WatchToast { label: label.to_string(), kind: if sticky { ToastKind::Buffering } else { ToastKind::Action }, sticky, until: now + 60_000.0 });
}

/// The single transient Watch Together toast label currently visible, if any.
pub fn toast_label(s: &State) -> Option<&str> {
    s.watch.toast.as_ref().map(|t| t.label.as_str())
}

pub fn make_status(
    in_group: bool,
    participants: &[&str],
    label: UiLabel,
    groups: Vec<GroupRow>,
    paused: bool,
    buffering: bool,
) -> Status {
    let mut st = empty_status();
    st.started = true;
    st.in_group = in_group;
    st.group_id = if in_group { Some("demo-group".into()) } else { None };
    st.group_name = "Friday movie night".into();
    st.group_state = if !in_group {
        splice_core::watch_together::protocol::GroupState::Idle
    } else if paused {
        splice_core::watch_together::protocol::GroupState::Paused
    } else {
        splice_core::watch_together::protocol::GroupState::Playing
    };
    st.participants = participants.iter().map(|s| (*s).to_string()).collect();
    st.people = participants.iter().map(|name| {
        let user_id = match *name { "leo" => Some("u1".to_string()), "sam" => Some("u2".to_string()), _ => None };
        PersonInfo { name: (*name).to_string(), user_id, image_tag: None }
    }).collect();
    st.peers = participants.iter().skip(1).map(|name| wt::PeerStatus {
        user_name: (*name).to_string(), device_id: format!("demo-{name}"), in_group: true,
        paused, buffering: false, position: 42.0, heartbeat_server_ms: 0.0, score: 1, fresh: true, drift_ms: 4.0,
    }).collect();
    st.health = if in_group { SyncHealth::Synced } else { SyncHealth::Idle };
    st.label = label;
    st.groups_loaded = !groups.is_empty();
    st.groups = groups;
    st.groups_loading = false;
    st.groups_spinner = false;
    st.clock_synced = true;
    st.clock_samples = 8;
    st.clock_jitter_ms = 1.8;
    st.rtt_ms = 22.0;
    st.ws_connected = true;
    st.paused = paused;
    st.buffering = buffering;
    st.local_rate = if in_group { 1.0 } else { 1.0 };
    st.raw_drift_ms = 12.0;
    st.smoothed_drift_ms = 7.0;
    st.last_correction = if in_group { Some(("rate".into(), 0.996, 4200.0)) } else { None };
    st.seeks = if in_group { 1 } else { 0 };
    st.nudges = if in_group { 3 } else { 0 };
    st.dropped_dupes_stale = if in_group { 2 } else { 0 };
    st.retries = if in_group { 1 } else { 0 };
    st.pending_requests = if in_group { 1 } else { 0 };
    st.buffering_reports = if in_group { 0 } else { 0 };
    st.buffering_suppressed = if in_group { 2 } else { 0 };
    st
}

pub fn demo_groups() -> Vec<GroupRow> {
    let person = |name: &str| PersonInfo { name: name.into(), user_id: None, image_tag: None };
    vec![
        GroupRow {
            group_id: "demo-1".into(), group_name: "Alex's watch party".into(),
            state: splice_core::watch_together::protocol::GroupState::Playing,
            participants: vec!["Alex".into(), "Sam".into()],
            people: vec![person("Alex"), person("Sam")],
            title: "Severance".into(), subtitle: "S1E2".into(), paused: false, watching: true,
        },
        GroupRow {
            group_id: "demo-2".into(), group_name: "Movie night".into(),
            state: splice_core::watch_together::protocol::GroupState::Paused,
            participants: vec!["Priya".into()],
            people: vec![person("Priya")],
            title: "Arrival".into(), subtitle: String::new(), paused: true, watching: true,
        },
    ]
}

/// Snapshot helper for tests/headless scenes: a short description of the current state.
#[allow(dead_code)]
pub fn describe(s: &State) -> String {
    match &s.watch.status {
        Some(st) => format!("{} · {} · in_group={} · participants={} · ws={}", st.label.text, st.group_name, st.in_group, st.participants.len(), st.ws_connected),
        None => "closed".into(),
    }
}

// Keep unused Snapshot import meaningful for future host adapters.
#[allow(dead_code)]
fn _snapshot_placeholder(_: &Snapshot) {}
