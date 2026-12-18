//! Watch Together (Jellyfin SyncPlay) UI and host wiring.
//!
//! The sync logic lives in `splice_core::watch_together`: a pure engine that emits HTTP and
//! player effects. This module owns the app-side runtime: it executes those effects against
//! the Jellyfin transport and the desktop/web player, feeds the decoder snapshot back in, and
//! draws the Watch Together dialog (create/join/leave, participants, health, resync).

use crate::api::{self, Session};
use crate::dialog_modal::{self, Modal};
use crate::player_state::Snapshot;
use crate::view::Ui;
use crate::State;
use rune::tok::TextStyle;
use rune::{Color, El, ScrollSpec, TextEdit, Tx, col, el, row, text, text_input};
use rune_kit_core::{Button, ButtonVariant};
use splice_core::watch_together::{
    self as wt, Effect, Engine, EngineConfig, GroupInfo, HttpRequest, Identity, PlayerCommand,
    PlayerReport, Status, SyncHealth,
};
use std::cell::Cell;
use std::collections::VecDeque;
use std::time::Duration;

const WAKE: rune::WakeKey = rune::WakeKey::new(0x7761_7463_6877_6131);
#[cfg(target_arch = "wasm32")]
const WEB_WS_ID: u32 = 1;

thread_local! {
    /// True while the engine swaps the player to another group item: `playback::stop`
    /// runs internally during the switch and must not make us leave the group.
    static SWITCHING: Cell<bool> = const { Cell::new(false) };
}

pub fn in_group(s: &State) -> bool {
    s.watch.engine.as_ref().is_some_and(|e| e.in_group())
}

pub struct Watch {
    pub open: bool,
    pub name_in: TextEdit,
    pub(crate) engine: Option<Engine>,
    #[cfg(not(target_arch = "wasm32"))]
    ws: Option<wt::net::WsConnection>,
    #[cfg(target_arch = "wasm32")]
    web_ws_active: bool,
    status: Option<Status>,
    groups: Vec<GroupInfo>,
    groups_loading: bool,
    pub(crate) session_key: String,
    generation: u64,
    /// A Load requested paused playback; apply it once the decoder exists.
    pending_pause: Option<bool>,
}

impl Default for Watch {
    fn default() -> Self {
        Watch {
            open: false,
            name_in: TextEdit::new(""),
            engine: None,
            #[cfg(not(target_arch = "wasm32"))]
            ws: None,
            #[cfg(target_arch = "wasm32")]
            web_ws_active: false,
            status: None,
            groups: Vec::new(),
            groups_loading: false,
            session_key: String::new(),
            generation: 0,
            pending_pause: None,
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
    {
        if s.watch.web_ws_active {
            wt::net::web_ws_close(WEB_WS_ID);
            s.watch.web_ws_active = false;
        }
    }
    s.watch.open = false;
    s.watch.status = None;
    s.watch.groups.clear();
    s.watch.groups_loading = false;
    s.watch.pending_pause = None;
    s.watch.session_key.clear();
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
    // A different profile/session took over.
    if s.watch.engine.is_some() {
        reset(s, true);
    }
    let identity = Identity {
        device_id: session.device_id.clone(),
        user_name: session.user_name.clone(),
        session_id: None,
    };
    let mut engine = Engine::new(identity, EngineConfig::default());
    let now = wt::now_ms();
    let fx = engine.start(now);
    s.watch.engine = Some(engine);
    s.watch.session_key = key;
    s.watch.generation = s.generation;
    pump(s, fx);
}

pub fn open(s: &mut State, tx: &mut Tx) {
    s.watch.open = true;
    ensure_started(s);
    let now = wt::now_ms();
    let fx = s.watch.engine.as_mut().map(|e| e.user_request_groups(now)).unwrap_or_default();
    pump(s, fx);
    refresh_cache(s);
    tx.animated();
    tx.focus_when_shown("watch/name", false);
}

pub fn close_modal(s: &mut State, tx: &mut Tx) {
    s.watch.open = false;
    tx.animated();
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
    let name = s.watch.name_in.text.trim().to_string();
    s.watch.name_in = TextEdit::new("");
    ensure_started(s);
    let now = wt::now_ms();
    let fx = s.watch.engine.as_mut().map(|e| e.user_create_group(now, &name)).unwrap_or_default();
    pump(s, fx);
    refresh_cache(s);
}

pub fn join_group(s: &mut State, group_id: String) {
    ensure_started(s);
    let now = wt::now_ms();
    let fx = s.watch.engine.as_mut().map(|e| e.user_join_group(now, &group_id)).unwrap_or_default();
    pump(s, fx);
    refresh_cache(s);
}

pub fn leave_group(s: &mut State) {
    let now = wt::now_ms();
    let fx = s.watch.engine.as_mut().map(|e| e.user_leave_group(now)).unwrap_or_default();
    pump(s, fx);
    // Restore normal playback speed if a drift nudge was active.
    crate::playback::watch_set_rate(s, 1.0);
    refresh_cache(s);
}

pub fn resync_now(s: &mut State) {
    let now = wt::now_ms();
    let fx = s.watch.engine.as_mut().map(|e| e.user_resync(now)).unwrap_or_default();
    pump(s, fx);
    refresh_cache(s);
}

pub fn refresh_groups(s: &mut State) {
    let now = wt::now_ms();
    let fx = s.watch.engine.as_mut().map(|e| e.user_request_groups(now)).unwrap_or_default();
    pump(s, fx);
    refresh_cache(s);
}

// ── Player interception while in a group ───────────────────────────────────────────────

pub fn toggle_pause(s: &mut State) -> bool {
    if !in_group(s) {
        return false;
    }
    let paused = s.playing.as_ref().is_some_and(|p| p.snap.paused);
    let now = wt::now_ms();
    let fx = s.watch.engine.as_mut().map(|e| if paused { e.user_unpause(now) } else { e.user_pause(now) }).unwrap_or_default();
    pump(s, fx);
    true
}

pub fn seek(s: &mut State, secs: f64) -> bool {
    if !in_group(s) {
        return false;
    }
    let now = wt::now_ms();
    let fx = s.watch.engine.as_mut().map(|e| e.user_seek(now, secs)).unwrap_or_default();
    pump(s, fx);
    true
}

pub fn seek_by(s: &mut State, delta: f64) -> bool {
    if !in_group(s) {
        return false;
    }
    let cur = s.playing.as_ref().map(|p| p.snap.time).unwrap_or(0.0);
    let dur = s.playing.as_ref().map(|p| p.snap.duration).unwrap_or(0.0);
    seek(s, (cur + delta).clamp(0.0, dur.max(0.0)))
}

pub fn next_item(s: &mut State) -> bool {
    if !in_group(s) {
        return false;
    }
    let now = wt::now_ms();
    let fx = s.watch.engine.as_mut().map(|e| e.user_next(now)).unwrap_or_default();
    pump(s, fx);
    true
}

pub fn previous_item(s: &mut State) -> bool {
    if !in_group(s) {
        return false;
    }
    let now = wt::now_ms();
    let fx = s.watch.engine.as_mut().map(|e| e.user_previous(now)).unwrap_or_default();
    pump(s, fx);
    true
}

pub fn on_ended(s: &mut State) -> bool {
    if !in_group(s) {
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
                {
                    if s.watch.web_ws_active {
                        wt::net::web_ws_close(WEB_WS_ID);
                        s.watch.web_ws_active = false;
                    }
                }
            }
            Effect::Player(cmd) => apply_player(s, cmd, &mut queue),
        }
    }
}

fn execute_http(s: &mut State, req: HttpRequest, queue: &mut VecDeque<Effect>) {
    let Some(session) = s.session.clone() else { return };
    if s.sync || (s.handle.is_none() && s.sync) {
        // Headless scenes run inline so deterministic scripts can drive the flow.
        let now = wt::now_ms();
        let outcome = wt::net::execute_http(&session, &req);
        let fx = s.watch.engine.as_mut().map(|e| e.on_http(now, req.id, outcome)).unwrap_or_default();
        queue.extend(fx);
        return;
    }
    let Some(handle) = s.handle.clone().filter(|_| !s.sync) else {
        // No UI thread to answer on: let the request run, its answer is not needed further.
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
            if !fx.is_empty() {
                tx.animated();
                pump(s, fx);
            }
            refresh_cache(s);
        });
    });
}

fn on_ws_event(s: &mut State, ev: wt::net::WsEvent) {
    let now = wt::now_ms();
    let fx = match ev {
        wt::net::WsEvent::Connected => {
            s.watch.engine.as_mut().map(|e| e.on_ws_connected(now)).unwrap_or_default()
        }
        wt::net::WsEvent::Text(text) => {
            s.watch.engine.as_mut().map(|e| e.on_ws_text(now, &text)).unwrap_or_default()
        }
        wt::net::WsEvent::Disconnected(reason) => {
            s.watch.engine.as_mut().map(|e| e.on_ws_disconnected(now, Some(reason))).unwrap_or_default()
        }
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
        PlayerCommand::Load { item_id, position, paused } => {
            load_item(s, item_id, position, paused);
        }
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
    // Resolve the item's real title for the player chrome without blocking the switch.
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

fn refresh_cache(s: &mut State) {
    let Some(engine) = s.watch.engine.as_ref() else { return };
    let now = wt::now_ms();
    s.watch.status = Some(engine.status(now));
    let groups: Vec<GroupInfo> = engine.available_groups().to_vec();
    if s.watch.groups != groups {
        s.watch.groups = groups;
    }
    s.watch.groups_loading = engine.groups_loading();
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
    if s.watch.engine.is_none() {
        return false;
    }
    let mut changed = false;
    let now = wt::now_ms();

    #[cfg(target_arch = "wasm32")]
    if s.watch.web_ws_active {
        for ev in wt::net::web_ws_poll(WEB_WS_ID) {
            on_ws_event(s, ev);
            changed = true;
        }
    }

    // Apply a paused Load once the decoder exists.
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
    let prev_groups = s.watch.groups.clone();
    refresh_cache(s);
    if s.watch.status != prev || s.watch.groups != prev_groups {
        changed = true;
    }
    let next_ms = s.watch.engine.as_ref().and_then(|e| e.next_wake_ms(wt::now_ms()));
    let delay = next_ms.map(|n| (n - wt::now_ms()).clamp(10.0, 250.0) as u64).unwrap_or(250);
    tx.wake_after_key(WAKE, Duration::from_millis(delay));
    changed
}

fn player_report(s: &State) -> PlayerReport {
    let Some(p) = s.playing.as_ref() else { return PlayerReport::default() };
    PlayerReport {
        item_id: Some(p.item_id.clone()),
        position: p.snap.time,
        duration: p.snap.duration,
        paused: p.snap.paused,
        loaded: p.snap.loaded && p.player.is_some(),
        buffering: p.snap.buffering,
        rate: p.snap.speed.max(0.1),
        ended: false,
    }
}

// ── Dialog UI ───────────────────────────────────────────────────────────────────────────

const TITLE: TextStyle = TextStyle::new(13.0, 600.0);
const BODY: TextStyle = TextStyle::new(13.0, 400.0);
const SMALL: TextStyle = TextStyle::new(12.0, 400.0);
const TINY: TextStyle = TextStyle::new(11.0, 500.0);

pub fn button(ui: &Ui, label: &str, key: &str, variant: ButtonVariant) -> El {
    Button::new(label).variant(variant).build(&ui.k).key(key.to_owned())
}

pub fn modal(s: &State, ui: &Ui) -> Option<El> {
    if !s.watch.open { return None; }
    let t = &ui.t;
    let st = s.watch.status.clone();
    let in_group = st.as_ref().is_some_and(|x| x.in_group);
    let mut body = col().w_full().gap(12.0);

    if !in_group {
        let desc = "Watch in sync with other Splice or Jellyfin viewers on this server. Create a group from what you're watching, or join an open one.";
        body = body.child(text(desc).font(SMALL).color(t.text_secondary).wrap());
        if let Some(st) = &st {
            if let Some(err) = &st.error {
                body = body.child(text(err.as_str()).font(SMALL).color(ui.danger()).wrap());
            } else if let Some(msg) = &st.message {
                body = body.child(text(msg.as_str()).font(SMALL).color(t.text_secondary).wrap());
            }
        }
        let mut name_row = row().w_full().gap(8.0).items_center();
        let input = text_input(&s.watch.name_in, BODY).key("watch/name").label("Group name")
            .placeholder("Group name (optional)", t.text_secondary).color(t.text)
            .single_line().grow(1.0).shrink().min_w(0.0).h(34.0).px(9.0)
            .radius(7.0).fill(t.control_off).border(1.0, t.card_border)
            .on_edit(|s: &mut State| &mut s.watch.name_in);
        name_row = name_row.child(input)
            .child(button(ui, "Create group", "watch/create", ButtonVariant::Submit)
                .on_press(|s: &mut State, tx: &mut Tx| { create_group(s); tx.animated(); }));
        body = body.child(name_row);

        let mut head = row().w_full().items_center().gap(8.0)
            .child(text("Open groups").font(TITLE).color(t.text).grow(1.0));
        head = head.child(button(ui, if s.watch.groups_loading { "Refreshing…" } else { "Refresh" }, "watch/refresh", ButtonVariant::Ghost)
            .on_press(|s: &mut State, tx: &mut Tx| { refresh_groups(s); tx.animated(); }));
        body = body.child(head);
        if s.watch.groups.is_empty() {
            body = body.child(text(if s.watch.groups_loading { "Looking for groups…" } else { "No open watch groups yet." })
                .font(SMALL).color(t.text_secondary));
        } else {
            let mut list = col().w_full().gap(6.0).max_h(220.0).scroll(ScrollSpec::default());
            for g in &s.watch.groups {
                let gid = g.group_id.clone();
                let joined = g.state == splice_core::watch_together::protocol::GroupState::Idle;
                let detail = format!("{} · {}", g.state.label(), if g.participants.is_empty() { "no viewers".into() } else { g.participants.join(", ") });
                let _ = joined;
                list = list.child(row().w_full().gap(8.0).items_center().px(10.0).py(8.0).radius(8.0).fill(t.control_off)
                    .child(col().gap(2.0).grow(1.0).shrink().min_w(0.0)
                        .child(text(g.group_name.as_str()).font(BODY).color(t.text).truncate())
                        .child(text(detail).font(TINY).color(t.text_secondary).truncate()))
                    .child(button(ui, "Join", &format!("watch/join/{gid}"), ButtonVariant::Contrast)
                        .on_press(move |s: &mut State, tx: &mut Tx| { join_group(s, gid.clone()); tx.animated(); })));
            }
            body = body.child(list);
        }
        if let Some(st) = &st {
            body = body.child(health_line(ui, st));
        }
    } else if let Some(st) = &st {
        let state = st.group_state.label();
        let title = if st.group_name.is_empty() { "Watch Together" } else { st.group_name.as_str() };
        body = body.child(row().w_full().gap(8.0).items_center()
            .child(text(title).font(TITLE).color(t.text).grow(1.0).truncate())
            .child(text(state).font(TINY).color(t.text_secondary)));

        // Participants and their sync status.
        let mut people = col().w_full().gap(5.0);
        for name in &st.participants {
            let is_me = s.session.as_ref().is_some_and(|sess| sess.user_name.eq_ignore_ascii_case(name));
            let peer = st.peers.iter().find(|p| p.in_group && p.fresh && p.user_name.eq_ignore_ascii_case(name));
            let (status, color) = match peer {
                Some(p) if p.paused => ("Paused".to_string(), t.text_secondary),
                Some(p) if p.buffering => ("Buffering…".to_string(), ui.danger()),
                Some(_) => ("Playing · synced".to_string(), crate::view::online_green()),
                None if is_me => (if st.paused { "You · paused".to_string() } else { "You · playing".to_string() }, t.text_secondary),
                None => ("In group (SyncPlay client)".to_string(), t.text_secondary),
            };
            people = people.child(row().w_full().gap(8.0).items_center().px(10.0).py(6.0).radius(7.0).fill(t.control_off)
                .child(text(if is_me { format!("{name} (you)") } else { name.clone() }).font(BODY).color(t.text).grow(1.0).truncate())
                .child(text(status).font(TINY).color(color)));
        }
        // Splice peers that reported a different/no group are still useful context while offline.
        for p in st.peers.iter().filter(|p| p.fresh && !p.in_group) {
            people = people.child(row().w_full().gap(8.0).items_center().px(10.0).py(6.0).radius(7.0).fill(t.control_off)
                .child(text(format!("{} · elsewhere", p.user_name)).font(SMALL).color(t.text_secondary).grow(1.0).truncate()));
        }
        body = body.child(people);
        body = body.child(health_details(ui, st));

        if let Some(err) = &st.error {
            body = body.child(text(err.as_str()).font(SMALL).color(ui.danger()).wrap());
        } else if let Some(msg) = &st.message {
            body = body.child(text(msg.as_str()).font(SMALL).color(t.text_secondary).wrap());
        }
        body = body.child(row().w_full().gap(8.0).items_center()
            .child(button(ui, "Resync now", "watch/resync", ButtonVariant::Submit)
                .on_press(|s: &mut State, tx: &mut Tx| { resync_now(s); tx.animated(); }))
            .child(button(ui, "Leave group", "watch/leave", ButtonVariant::Danger)
                .on_press(|s: &mut State, tx: &mut Tx| { leave_group(s); tx.animated(); })));
    }

    Some(dialog_modal::build(ui, Modal {
        key: "watch/dialog",
        title: "Watch Together".into(),
        subtitle: None,
        width: 460.0,
        max_height: ui.h * 0.78,
        body,
        footer: None,
        on_close: close_modal,
    }))
}

fn health_color(ui: &Ui, h: SyncHealth) -> Color {
    match h {
        SyncHealth::Synced => crate::view::online_green(),
        SyncHealth::Adjusting | SyncHealth::Connecting => Color::srgb(0xF2B01D),
        SyncHealth::Degraded => ui.danger(),
        SyncHealth::Recovering => ui.accent(),
        SyncHealth::Idle => ui.t.text_secondary,
    }
}

/// Compact one-line sync indicator used in the dialog and the player top bar.
pub fn health_label(st: &Status) -> String {
    if !st.in_group {
        return match st.health {
            SyncHealth::Connecting => "Connecting…".into(),
            _ => "Watch Together".into(),
        };
    }
    let detail = match st.health {
        SyncHealth::Synced => "In sync",
        SyncHealth::Adjusting => "Adjusting",
        SyncHealth::Connecting => "Connecting",
        SyncHealth::Recovering => "Recovering",
        SyncHealth::Degraded => "Degraded",
        SyncHealth::Idle => "Idle",
    };
    format!("{} · {}", st.group_state.label(), detail)
}

fn health_line(ui: &Ui, st: &Status) -> El {
    let color = health_color(ui, st.health);
    let mut r = row().w_full().gap(8.0).items_center()
        .child(el().size(8.0, 8.0).radius(4.0).fill(color))
        .child(text(health_label(st)).font(SMALL).color(ui.t.text_secondary).grow(1.0));
    if st.clock_samples > 0 {
        let extra = format!("±{:.0} ms · {:.0} ms RTT", st.offset_ms, if st.rtt_ms.is_finite() { st.rtt_ms } else { 0.0 });
        r = r.child(text(extra).font(TINY).color(ui.t.text_secondary));
    }
    r
}

fn health_details(ui: &Ui, st: &Status) -> El {
    let t = &ui.t;
    let rtt = if st.rtt_ms.is_finite() { format!("{:.0} ms", st.rtt_ms) } else { "—".into() };
    let clock = if st.clock_synced { format!("Synced · offset {:+.0} ms · RTT {}", st.offset_ms, rtt) } else { format!("Syncing… ({} samples)", st.clock_samples) };
    let drift = format!("{:+.0} ms · rate {:.3}×", st.drift_ms, st.rate);
    let link = if st.ws_connected { "Connected".to_string() } else if st.ws_attempts > 0 { format!("Reconnecting (attempt {})", st.ws_attempts) } else { "Connecting…".into() };
    let mut col = col().w_full().gap(4.0).px(10.0).py(8.0).radius(8.0).fill(t.bg.alpha(0.5)).border(1.0, t.card_border);
    let line = |k: &'static str, v: String| row().w_full().gap(8.0).items_center()
        .child(text(k).font(TINY).color(t.text_secondary).w(78.0))
        .child(text(v).font(SMALL).color(t.text).grow(1.0).truncate());
    col = col.child(row().w_full().gap(8.0).items_center()
        .child(el().size(8.0, 8.0).radius(4.0).fill(health_color(ui, st.health)))
        .child(text(format!("Sync health: {}", health_label(st))).font(TITLE).color(t.text).grow(1.0)));
    col = col.child(line("Clock", clock));
    col = col.child(line("Drift", drift));
    col = col.child(line("Server link", link));
    let stats = format!(
        "{} pending · {} repairs{}",
        st.pending_requests,
        st.peer_repairs,
        if st.watchdog_actions > 0 { format!(" · {} forced resumes", st.watchdog_actions) } else { String::new() },
    );
    col = col.child(line("Recovery", stats));
    col
}

/// The player top bar's Watch Together control: a compact pill showing the live health state.
pub fn top_bar_button(s: &State, ui: &Ui) -> El {
    let st = s.watch.status.clone();
    let (label, color) = match &st {
        Some(st) if st.in_group => (health_label(st), health_color(ui, st.health)),
        _ => ("Watch Together".to_string(), ui.t.text_secondary),
    };
    let mut r = row().key("player/watch").role("button").label("Watch Together").help("Watch Together")
        .focusable(true).h(30.0).px(10.0).gap(7.0).items_center().radius(8.0).cursor(rune::Cursor::Pointer)
        .fill(Color::srgb(0xffffff).alpha(0.1)).hover_fill(Color::srgb(0xffffff).alpha(0.18))
        .on_press(|s: &mut State, tx: &mut Tx| open(s, tx))
        .child(el().size(8.0, 8.0).radius(4.0).fill(color))
        .child(text(label).font(TextStyle::new(12.5, 500.0)).color(Color::srgb(0xffffff)).a11y_hidden());
    if s.watch.open {
        r = r.fill(Color::srgb(0xffffff).alpha(0.2));
    }
    r
}

/// Snapshot helper for tests/headless scenes: a short description of the current state.
#[allow(dead_code)]
pub fn describe(s: &State) -> String {
    match &s.watch.status {
        Some(st) => format!("{} · {} · in_group={} · participants={} · ws={} · clock={:.0}ms/{:.0}ms", health_label(st), st.group_name, st.in_group, st.participants.len(), st.ws_connected, st.offset_ms, if st.rtt_ms.is_finite() { st.rtt_ms } else { 0.0 }),
        None => "closed".into(),
    }
}

// Keep unused Snapshot import meaningful for future host adapters.
#[allow(dead_code)]
fn _snapshot_placeholder(_: &Snapshot) {}
