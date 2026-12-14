//! The server picker and the Servers page.
//!
//! "Who's watching?" carries a trigger in place of the plain server name: a green dot, "Server
//! <name>" and a chevron. It opens the app's in-app popover — one row per known server (dot, name,
//! an "Offline" subtitle when the host doesn't answer, a check on the one in use), then
//! "Manage servers…" — and picking a row switches to it. "Manage servers…" opens the Servers
//! page, a full-window screen that slides in over "Who's watching?": a card per server with Add
//! (the existing connect/sign-in flow), Rename and Remove (behind a confirmation; the last server
//! can't go), and Back to the screen it was opened from.

use crate::api;
use crate::icons;
use crate::popover::{self, Nav};
use crate::profiles;
use crate::view::{BODY, SMALL, STRONG, Ui, button_icon};
use crate::{Screen, State};
use rune::tok::TextStyle;
use rune::{Align, Color, El, KeyEvent, Side, Spring, TextEdit, Transition, Tx, col, el, icon, row, text, text_input};
use rune_kit_core::{Button, ButtonVariant};
use std::collections::HashMap;
use rune::time::Instant;
use std::time::Duration;

pub const TRIGGER: &str = "server/trigger";
const MENU: &str = "server/menu";
const SCRIM: &str = "server/scrim";
/// A picker row's height: one line, or a line and its subtitle.
const ROW_H: f32 = 28.0;
const ROW_H_SUB: f32 = 40.0;
const LABEL: TextStyle = TextStyle::new(13.0, 400.0).lh(16.0).tracking(-0.04);

/// Whether a server answered the last time it was checked. Kept in memory only: it is about the
/// network now, not something to trust from last launch.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Reach {
    #[default]
    Unknown,
    Checking,
    Online,
    Offline,
}

/// The open server picker: which row is lit (pointer or arrow keys), none at first.
pub struct Menu { pub lit: Option<usize> }

/// Everything the picker and Servers page hold. A plain struct on `State` (never an `Option`), so
/// the address and rename fields keep their text across the frames they're shown in.
pub struct Servers {
    pub menu: Option<Menu>,
    /// The Add server form in Settings is open.
    pub add_open: bool,
    /// The address being added, and the connection's state.
    pub add: TextEdit,
    pub busy: bool,
    pub error: Option<String>,
    /// A server whose Remove is awaiting confirmation.
    pub confirm_remove: Option<String>,
    /// The server being renamed, and the name typed so far.
    pub renaming: Option<String>,
    pub rename_in: TextEdit,
    /// The server whose address is being edited, the address typed so far, and why Save refused.
    pub editing_url: Option<String>,
    pub url_in: TextEdit,
    pub edit_error: Option<String>,
    /// Reachability by server URL, and when it was last checked.
    pub reach: HashMap<String, Reach>,
    pub checked: HashMap<String, Instant>,
}

impl Default for Servers {
    fn default() -> Self {
        Servers {
            menu: None, add_open: false,
            add: TextEdit::new(""), busy: false, error: None,
            confirm_remove: None, renaming: None, rename_in: TextEdit::new(""),
            editing_url: None, url_in: TextEdit::new(""), edit_error: None,
            reach: HashMap::new(), checked: HashMap::new(),
        }
    }
}

/// The online dot's green in both themes.
fn green(ui: &Ui) -> Color { if ui.dark { Color::srgb(0x3fb950) } else { Color::srgb(0x1a7f37) } }

pub fn dot(ui: &Ui, reach: Reach) -> El {
    let c = match reach {
        Reach::Online => green(ui),
        Reach::Offline => ui.danger(),
        Reach::Checking | Reach::Unknown => ui.t.text_secondary.alpha(0.55),
    };
    el().size(8.0, 8.0).radius(4.0).fill(c).a11y_hidden()
}

/// The dot in a slot exactly one text line tall, so it centres on a row's first line rather than
/// on a two-line name + URL block.
pub fn dot_slot(ui: &Ui, reach: Reach) -> El {
    el().w(8.0).h(18.0).center().child(dot(ui, reach))
}

/// The current server is online unless the app went offline; others use what the probe found.
pub fn reach(s: &State, url: &str) -> Reach {
    if s.profiles.current.as_deref() == Some(url) {
        if s.offline { Reach::Offline } else { Reach::Online }
    } else {
        s.servers.reach.get(url).copied().unwrap_or(Reach::Unknown)
    }
}

/// The one server header shared by the Servers and Accounts panes: same padding, dot column,
/// name/URL type and line spacing, and the same "Current" badge. `i` is the card's index, which
/// anchors the "…" menu.
pub fn server_header(s: &State, ui: &Ui, i: usize, v: &profiles::Server) -> El {
    let t = &ui.t;
    let current = s.profiles.current.as_deref() == Some(v.url.as_str());
    let url = v.url.clone();
    let name = v.name.clone();
    row().key(format!("server/header/{url}")).w_full().px(16.0).py(14.0).gap(11.0).items_start()
        .child(dot_slot(ui, reach(s, &url)))
        .child(col().gap(3.0).grow(1.0).shrink().min_w(0.0)
            .child(text(v.name.as_str()).font(STRONG).color(t.text).truncate())
            .child(text(url.as_str()).font(SMALL).color(t.text_secondary).truncate()))
        .children(current.then(|| current_badge(ui)))
        .child(more(ui, format!("servers/{i}/more"), &name)
            .on_press(move |s: &mut State, tx: &mut Tx| open_card_menu(s, tx, i, &url, &name)))
}

/// The one "Current" badge both panes use.
pub fn current_badge(ui: &Ui) -> El {
    el().h(20.0).px(8.0).center().radius(10.0).fill(ui.t.control_off)
        .child(text("Current").font(TextStyle::new(11.25, 500.0)).color(ui.t.text_secondary))
}

fn subtitle(s: &State, url: &str) -> Option<&'static str> {
    match reach(s, url) {
        Reach::Offline => Some("Offline"),
        _ => None,
    }
}

/// Asks the servers this Mac knows, besides the one in use, whether they answer. Answers land on
/// the UI thread; a URL checked in the last 30 s isn't asked again.
pub fn refresh_reach(s: &mut State) {
    let urls: Vec<String> = s.profiles.servers.iter().map(|v| v.url.clone()).collect();
    for url in urls {
        if s.profiles.current.as_deref() == Some(url.as_str()) {
            s.servers.reach.insert(url, if s.offline { Reach::Offline } else { Reach::Online });
            continue;
        }
        let fresh = s.servers.checked.get(&url).is_some_and(|t| t.elapsed() < Duration::from_secs(30));
        if fresh || s.servers.reach.get(&url) == Some(&Reach::Checking) { continue; }
        s.servers.reach.insert(url.clone(), Reach::Checking);
        s.servers.checked.insert(url.clone(), Instant::now());
        let Some(h) = s.handle.clone() else {
            // Headless scenes answer inline.
            let ok = api::check_server(&url).is_ok();
            s.servers.reach.insert(url, if ok { Reach::Online } else { Reach::Offline });
            continue;
        };
        crate::task::spawn("server-reach", move || {
            let ok = api::check_server(&url).is_ok();
            h.update(move |s, tx| {
                tx.instant();
                s.servers.reach.insert(url, if ok { Reach::Online } else { Reach::Offline });
            });
        });
    }
}

// ── The trigger and its menu ─────────────────────────────────────────────────────────

pub fn trigger(s: &State, ui: &Ui) -> El {
    let name = s.profiles.server_name();
    let open = s.servers.menu.is_some();
    let reach = if s.offline { Reach::Offline } else { Reach::Online };
    row().key(TRIGGER).role("button").label(format!("Server: {name}")).expanded(open).focusable(true)
        .h(28.0).px(9.0).gap(7.0).items_center().radius(7.0).cursor(rune::Cursor::Pointer)
        .fill(if open { ui.t.control_track } else { Color::TRANSPARENT })
        .hover_fill(ui.t.control_track)
        .on_press(|s: &mut State, tx: &mut Tx| toggle(s, tx))
        .child(dot(ui, reach))
        .child(text(format!("Server {name}")).font(TextStyle::new(12.5, 500.0)).color(ui.t.text).truncate().max_w(240.0))
        .child(icon(&icons::CHEVRON_DOWN, 12.0).color(ui.t.text_secondary).a11y_hidden())
}

pub fn toggle(s: &mut State, tx: &mut Tx) {
    if s.servers.menu.take().is_some() {
        popover::closing(tx);
        tx.return_focus(TRIGGER, false);
        return;
    }
    refresh_reach(s);
    s.servers.menu = Some(Menu { lit: None });
    popover::opening(tx);
    tx.focus_when_shown(MENU, false);
}

fn close(s: &mut State, tx: &mut Tx) {
    s.servers.menu = None;
    popover::closing(tx);
    tx.return_focus(TRIGGER, false);
}

fn rows(s: &State) -> Vec<String> {
    let mut out: Vec<String> = s.profiles.servers.iter().map(|v| v.url.clone()).collect();
    out.push(String::new()); // "Manage servers…"
    out
}

pub fn on_key(s: &mut State, ev: &KeyEvent, tx: &mut Tx) -> bool {
    let Some(nav) = popover::nav(ev) else { return false };
    let len = rows(s).len();
    let lit = s.servers.menu.as_ref().and_then(|m| m.lit);
    match nav {
        Nav::Step(step) => {
            tx.instant();
            if let Some(m) = s.servers.menu.as_mut() { m.lit = Some(popover::cycle(len, lit, step)); }
        }
        Nav::Choose => {
            let Some(i) = lit else { return false };
            pick(s, i, tx);
        }
        Nav::Close => close(s, tx),
        Nav::Leave => {
            s.servers.menu = None;
            popover::closing(tx);
        }
    }
    true
}

fn pick(s: &mut State, i: usize, tx: &mut Tx) {
    let Some(url) = s.profiles.servers.get(i).map(|v| v.url.clone()) else {
        // "Manage servers…" is the Settings Servers section now.
        s.servers.menu = None;
        crate::settings::open_at(s, crate::settings::Section::Servers);
        tx.instant();
        tx.focus_when_shown(crate::view::TITLEBAR_BACK, false);
        return;
    };
    // The trigger's pressed fill is a colour change: land it at once while the page moves on its
    // spring like any other switch.
    tx.color_motion(Spring::NONE);
    s.servers.menu = None;
    tx.return_focus(TRIGGER, false);
    profiles::switch_server(s, &url, Some(tx));
}

pub fn menu(s: &State, ui: &Ui) -> Vec<El> {
    let Some(m) = &s.servers.menu else { return vec![] };
    let t = &ui.t;
    let mut body = col().w_full();
    let n = s.profiles.servers.len();
    for (i, v) in s.profiles.servers.iter().enumerate() {
        let current = s.profiles.current.as_deref() == Some(v.url.as_str());
        let reach = reach(s, &v.url);
        let sub = subtitle(s, &v.url);
        let hover_key = format!("server/row/{i}");
        body = body.child(server_row(ui, hover_key, i, &v.name, sub, reach, current, m.lit == Some(i)));
    }
    body = body.child(popover::divider(t));
    // "Manage servers…" sits on its own under the list, the way the account menu sets its one
    // management row apart.
    let manage_lit = m.lit == Some(n);
    let mut manage = popover::option(t, format!("server/row/{n}"), "Manage servers…",
        Some(popover::glyph(&icons::SERVER, t.text_secondary)), manage_lit, None,
        move |s: &mut State, tx: &mut Tx| {
            s.servers.menu = None;
            crate::settings::open_at(s, crate::settings::Section::Servers);
            tx.instant();
            tx.focus_when_shown(crate::view::TITLEBAR_BACK, false);
        });
    // The pointer's highlight is the row's own hover fill; this only retires a keyboard choice
    // so the two never show on different rows.
    if m.lit.is_some() {
        manage = manage.on_hover_change(move |s: &mut State, inside, tx: &mut Tx| {
            let Some(m) = s.servers.menu.as_mut() else { return };
            if inside && m.lit.is_some() {
                m.lit = None;
                tx.instant();
            } else {
                tx.live_only();
            }
        });
    }
    body = body.child(manage);

    let surface = popover::surface::<State>(&ui.k, t, MENU, "Servers", 280.0).focusable(true)
        .on_key(on_key)
        .on_escape(close)
        .transition(Transition::none())
        .child(body);
    vec![
        popover::scrim(SCRIM, close),
        surface.anchored_fit(TRIGGER.to_owned(), Side::Bottom, Align::Center, 8.0).anchored_round(),
    ]
}

/// A server row: its dot, its name and (when it can't be reached) an "Offline" line, and a check
/// on the one in use.
#[allow(clippy::too_many_arguments)]
fn server_row(ui: &Ui, key: String, i: usize, name: &str, sub: Option<&str>, reach: Reach, current: bool, lit: bool) -> El {
    let t = &ui.t;
    let mut ink = col().gap(1.0).grow(1.0).shrink().min_w(0.0)
        .child(text(name.to_owned()).font(LABEL).color(popover::menu_text(t)).truncate());
    if let Some(sub) = sub {
        ink = ink.child(text(sub.to_owned()).font(TextStyle::new(11.5, 400.0)).color(ui.danger()).truncate());
    }
    let mut r = row().key(key).role("menuitem").label(format!("Server {name}")).h(if sub.is_some() { ROW_H_SUB } else { ROW_H })
        .mx(popover::INSET).pl(popover::ROW_PX).pr(popover::ROW_PR).gap(8.0).items_start().radius(popover::ROW_R)
        .fill(if lit { popover::hover_bg(t) } else { Color::TRANSPARENT })
        .hover_fill(popover::hover_bg(t))
        .transition(Transition::none()).cursor(rune::Cursor::Pointer)
        .on_hover_change(move |s: &mut State, inside, tx: &mut Tx| {
            let Some(m) = s.servers.menu.as_mut() else { return };
            if inside && m.lit.is_some() {
                // The pointer's highlight is the row's own hover fill; this only retires a
                // keyboard choice so the two never show on different rows.
                m.lit = None;
                tx.instant();
            } else {
                tx.live_only();
            }
        })
        .on_press(move |s: &mut State, tx: &mut Tx| pick(s, i, tx))
        .child(dot_slot(ui, reach))
        .child(ink);
    if current { r = r.child(el().h(18.0).center().child(icon(&icons::CHECK, 16.0).color(t.text_secondary).a11y_hidden())); }
    r
}

// ── Servers, iOS ────────────────────────────────────────────────────────────────────
// The desktop's standalone Servers screen is gone: its content lives in Settings. The phone
// shell keeps its own native, full-height manager (iOS `account::servers`).

/// iOS: push the phone's Servers manager.
#[cfg(target_os = "ios")]
pub fn open_manage(s: &mut State) {
    s.servers.menu = None;
    s.servers.add_open = false;
    s.servers.error = None;
    s.servers.busy = false;
    s.servers.confirm_remove = None;
    s.servers.renaming = None;
    s.servers.editing_url = None;
    s.servers.edit_error = None;
    s.servers.add = TextEdit::new("");
    s.screen = Screen::Servers;
    refresh_reach(s);
}

/// iOS: back to the profile screen the manager was pushed from.
#[cfg(target_os = "ios")]
pub fn close_manage(s: &mut State) {
    s.servers.add_open = false;
    s.servers.error = None;
    s.servers.busy = false;
    s.servers.confirm_remove = None;
    s.servers.renaming = None;
    s.servers.editing_url = None;
    s.servers.edit_error = None;
    s.screen = Screen::Profiles;
}

fn close_add(s: &mut State) {
    s.servers.add_open = false;
    s.servers.error = None;
    s.servers.busy = false;
}

/// "Add server": asks the address for its name, then hands over to the ordinary sign-in screen.
/// The server is written to `profiles.json` only once someone signs in on it.
pub fn add_begin(s: &mut State) {
    if s.servers.busy { return; }
    let url = s.servers.add.text.trim().to_string();
    if url.is_empty() { return; }
    s.servers.busy = true;
    s.servers.error = None;
    s.run(move || api::check_server(&url), |s, r| {
        s.servers.busy = false;
        match r {
            Ok((url, name)) => {
                s.server_in = TextEdit::new(&url);
                s.server = Some((url, name));
                s.adding_server = true;
                s.adding = false;
                s.user_in = TextEdit::new("");
                s.pass_in = TextEdit::new("");
                s.error = None;
                s.servers.add_open = false;
                s.servers.add = TextEdit::new("");
                s.screen = Screen::Login;
            }
            Err(e) => s.servers.error = Some(e),
        }
    });
}

/// Forgets the server, after the row's confirmation. Removing the one in use moves to the first
/// remaining one; files already downloaded stay on disk (the web build has none).
pub fn remove(s: &mut State, url: &str) {
    s.servers.confirm_remove = None;
    if s.servers.renaming.as_deref() == Some(url) { s.servers.renaming = None; }
    if s.servers.editing_url.as_deref() == Some(url) { s.servers.editing_url = None; }
    let was_current = s.profiles.current.as_deref() == Some(url);
    let next = s.profiles.servers.iter().find(|v| v.url != url).map(|v| v.url.clone());
    if !s.profiles.remove(url) { return; }
    s.profiles.save();
    s.servers.reach.remove(url);
    s.servers.checked.remove(url);
    if s.profiles.servers.is_empty() {
        // The last server is gone: the ordinary first-run "add a server" screen takes over.
        crate::playback::stop(s, None);
        crate::clear(s);
        s.session = None;
        s.server = None;
        s.server_in = TextEdit::new("");
        s.user_in = TextEdit::new("");
        s.pass_in = TextEdit::new("");
        s.profiles.current = None;
        s.screen = Screen::Server;
        return;
    }
    #[cfg(target_os = "ios")]
    {
        if was_current && let Some(next) = next { profiles::switch_server(s, &next, None); }
        return;
    }
    #[cfg(not(target_os = "ios"))]
    {
        if was_current && let Some(next) = next { profiles::switch_server(s, &next, None); }
        // Removing a server is a Settings > Servers action, so Settings stays where it was.
        s.screen = Screen::Settings;
        crate::settings::open_at(s, crate::settings::Section::Servers);
    }
}

pub fn start_rename(s: &mut State, url: &str) {
    let Some(v) = s.profiles.servers.iter().find(|v| v.url == url) else { return };
    s.servers.renaming = Some(url.to_string());
    s.servers.rename_in = TextEdit::new(&v.name);
}

pub fn finish_rename(s: &mut State) {
    let Some(url) = s.servers.renaming.clone() else { return };
    let name = s.servers.rename_in.text.trim().to_string();
    if name.is_empty() { return; }
    let Some(name) = s.profiles.rename(&url, &name) else { return };
    s.servers.renaming = None;
    s.profiles.save();
    if s.profiles.current.as_deref() == Some(url.as_str()) {
        s.server = Some((url.clone(), name.clone()));
        if let Some(x) = s.session.as_mut().filter(|x| x.server == url) { x.server_name = name; }
    }
}

/// "Edit URL": the server moved (a new LAN address, a proxy in front of it). The profiles and
/// their tokens stay; requests from now on go to the new address.
pub fn start_edit_url(s: &mut State, url: &str) {
    let Some(v) = s.profiles.servers.iter().find(|v| v.url == url) else { return };
    s.servers.editing_url = Some(url.to_string());
    s.servers.url_in = TextEdit::new(&v.url);
    s.servers.edit_error = None;
}

pub fn finish_edit_url(s: &mut State) {
    let Some(old) = s.servers.editing_url.clone() else { return };
    let url = s.servers.url_in.text.trim().trim_end_matches('/').to_string();
    if url.is_empty() { return; }
    let Some(name) = s.profiles.servers.iter().find(|v| v.url == old).map(|v| v.name.clone()) else { return };
    if !s.profiles.set_url(&old, &url) {
        s.servers.edit_error = Some("That address already belongs to another server.".into());
        return;
    }
    s.profiles.save();
    s.servers.editing_url = None;
    s.servers.edit_error = None;
    s.servers.reach.remove(&old);
    s.servers.checked.remove(&old);
    if s.profiles.current.as_deref() == Some(url.as_str()) {
        s.server = Some((url.clone(), name));
        s.server_in = TextEdit::new(&url);
        if let Some(x) = s.session.as_mut().filter(|x| x.server == old) { x.server = url; }
    }
}

/// Ends every profile's session on `url` and forgets them here, keeping the server itself. The
/// tokens are revoked on their way out. Signing out the server in use leaves Settings for the
/// sign-in screen, since there is no profile left to browse with.
pub fn sign_out_all(s: &mut State, url: &str, tx: &mut Tx) {
    let Some(v) = s.profiles.servers.iter().find(|v| v.url == url) else { return };
    let sessions: Vec<_> = v.list.iter().filter_map(|p| v.session(&p.user_id)).collect();
    for session in sessions {
        crate::task::spawn("sign-out", move || api::sign_out(&session));
    }
    if let Some(v) = s.profiles.servers.iter_mut().find(|v| v.url == url) {
        v.list.clear();
        v.active = None;
    }
    s.profiles.save();
    s.servers.confirm_remove = None;
    if s.profiles.current.as_deref() != Some(url) { return; }
    crate::playback::stop(s, Some(tx));
    crate::clear(s);
    s.session = None;
    s.user_in = TextEdit::new("");
    s.pass_in = TextEdit::new("");
    s.screen = if s.profiles.list().is_empty() { Screen::Login } else { Screen::Profiles };
}

fn field(ui: &Ui, key: &str, edit: &TextEdit, placeholder: &str) -> El {
    text_input(edit, BODY).key(key).label(placeholder).placeholder(placeholder, ui.t.text_secondary).color(ui.t.text)
        .single_line().h(36.0).px(10.0).align_y(rune::Align::Center).radius(8.0).fill(ui.t.control_off)
}

/// The add form opens under the header on the page's own spring, lifting into place as it fades.
fn form_transition() -> Transition {
    Transition::opacity().combined(Transition::offset(0.0, -6.0)).springs(crate::view::springs())
}

/// The page's "Add server": a form row in place, not a dialog. It asks the address for its name,
/// then the ordinary sign-in screen takes over.
pub fn add_form(s: &State, ui: &Ui) -> El {
    let t = &ui.t;
    let mut panel = col().key("servers/add-panel").w_full().gap(10.0).padding(16.0).radius(12.0)
        .fill(t.card).border(1.0, t.card_border).transition(form_transition())
        .child(text("Add a server").font(STRONG).color(t.text))
        .child(row().w_full().gap(8.0).items_center()
            .child(field(ui, "servers/add", &s.servers.add, "http://192.168.1.10:8096").grow(1.0)
                .on_edit(|s: &mut State| &mut s.servers.add)
                .on_submit(|s: &mut State, _| add_begin(s)))
            .child(Button::new(if s.servers.busy { "Connecting…" } else { "Add server" }).variant(ButtonVariant::Contrast)
                .disabled(s.servers.busy || s.servers.add.text.trim().is_empty())
                .on_press(|s: &mut State| add_begin(s)).build(&ui.k).key("servers/add/button"))
            .child(Button::new("Cancel").variant(ButtonVariant::Ghost)
                .on_press(|s: &mut State, tx: &mut Tx| {
                    close_add(s);
                    tx.focus_when_shown("servers/add-open", false);
                }).build(&ui.k).key("servers/add/cancel")));
    if let Some(e) = &s.servers.error {
        panel = panel.child(text(e.as_str()).key("servers/error").font(SMALL).color(ui.danger()).wrap());
    }
    panel
}

/// The card menu's picks ("Rename", "Edit URL", "Sign out all", "Remove Server…"), dispatched by
/// `crate::menu`.
pub fn pick_menu(s: &mut State, url: &str, id: &str, tx: &mut Tx) {
    match id {
        "rename" => {
            start_rename(s, url);
            let at = s.profiles.servers.iter().position(|v| v.url == url);
            if let Some(i) = at { tx.focus_when_shown(format!("servers/rename/{i}"), false); }
        }
        "edit-url" => {
            start_edit_url(s, url);
            let at = s.profiles.servers.iter().position(|v| v.url == url);
            if let Some(i) = at { tx.focus_when_shown(format!("servers/url/{i}"), false); }
        }
        "sign-out-all" => sign_out_all(s, url, tx),
        "remove" => {
            s.servers.confirm_remove = Some(url.to_string());
            let at = s.profiles.servers.iter().position(|v| v.url == url);
            if let Some(i) = at { tx.focus_when_shown(format!("servers/confirm/{i}/cancel"), false); }
        }
        _ => {}
    }
}

/// A card's "…" menu model: the shared in-app menu, anchored under its trigger. A server with
/// nobody signed in has no Sign out all; Remove is always available, including for the last one.
pub fn card_menu(s: &State, i: usize, url: &str, name: &str) -> popover::Menu {
    let has_profiles = s.profiles.servers.iter().find(|v| v.url == url).is_some_and(|v| !v.list.is_empty());
    let mut rows = vec![
        popover::Item::new("rename", "Rename").glyph(&icons::PENCIL),
        popover::Item::new("edit-url", "Edit URL…").glyph(&icons::LINK),
    ];
    let mut group = 0;
    if has_profiles {
        group += 1;
        rows.push(popover::Item::new("sign-out-all", "Sign out all accounts").glyph(&icons::USER).group(group));
    }
    rows.push(popover::Item::new("remove", "Remove Server…").glyph(&icons::TRASH).danger().group(group.max(1)));
    popover::Menu::new(name, 236.0,
        popover::Anchor::Element { key: format!("servers/{i}/more"), side: Side::Bottom, align: Align::End }, rows)
}

/// Opens the card menu in a headless scene (no pointer, no animation).
pub fn open_card_menu_headless(s: &mut State, i: usize, url: &str, name: &str) {
    let menu = card_menu(s, i, url, name);
    s.menu = Some(crate::menu::Open { menu, action: crate::menu::Action::Server { url: url.to_string() } });
}

fn open_card_menu(s: &mut State, tx: &mut Tx, i: usize, url: &str, name: &str) {
    let menu = card_menu(s, i, url, name);
    crate::menu::open(s, menu, crate::menu::Action::Server { url: url.to_string() }, tx);
}

fn more(ui: &Ui, key: String, name: &str) -> El {
    el().key(key).role("button").label(format!("Options for {name}")).focusable(true)
        .size(30.0, 30.0).center().radius(8.0).hover_fill(ui.t.control_off).cursor(rune::Cursor::Pointer)
        .child(icon(&icons::MORE, 16.0).color(ui.t.text_secondary).a11y_hidden())
}

fn card(s: &State, ui: &Ui, i: usize, v: &profiles::Server) -> El {
    let t = &ui.t;
    let url = v.url.clone();
    let current = s.profiles.current.as_deref() == Some(url.as_str());

    if s.servers.confirm_remove.as_deref() == Some(url.as_str()) {
        let u = url.clone();
        let remove_button = Button::new("Remove").variant(ButtonVariant::Danger)
            .on_press(move |s: &mut State, _: &mut Tx| remove(s, &u))
            .build(&ui.k).key(format!("servers/confirm/{i}/remove"));
        let removal_note = if crate::DOWNLOADS {
            "Its profiles are forgotten here; downloaded files stay on this Mac."
        } else {
            "Its profiles are forgotten here."
        };
        return row().key(format!("servers/confirm/{url}")).w_full().gap(12.0).items_center().padding(16.0)
            .radius(12.0).fill(t.control_off).border(1.0, t.card_border)
            .child(col().grow(1.0).shrink().min_w(0.0).gap(3.0)
                .child(text(format!("Remove “{}”?", v.name)).font(BODY).color(t.text).truncate())
                .child(text(removal_note).font(SMALL).color(t.text_secondary).wrap()))
            .child(Button::new("Cancel").variant(ButtonVariant::Ghost)
                .on_press(move |s: &mut State, tx: &mut Tx| {
                    s.servers.confirm_remove = None;
                    tx.focus_when_shown(format!("servers/{i}/more"), false);
                }).build(&ui.k).key(format!("servers/confirm/{i}/cancel")))
            .child(remove_button);
    }

    if s.servers.renaming.as_deref() == Some(url.as_str()) {
        return row().key(format!("servers/rename-row/{url}")).w_full().gap(10.0).items_center().padding(16.0)
            .radius(12.0).fill(t.card).border(1.0, t.card_border)
            .child(dot_slot(ui, reach(s, &url)))
            .child(field(ui, &format!("servers/rename/{i}"), &s.servers.rename_in, "Server name").grow(1.0)
                .on_edit(|s: &mut State| &mut s.servers.rename_in)
                .on_submit(|s: &mut State, _| finish_rename(s)))
            .child(Button::new("Save").variant(ButtonVariant::Contrast)
                .on_press(move |s: &mut State, tx: &mut Tx| {
                    finish_rename(s);
                    tx.focus_when_shown(format!("servers/{i}/more"), false);
                }).build(&ui.k).key(format!("servers/rename/{i}/save")))
            .child(Button::new("Cancel").variant(ButtonVariant::Ghost)
                .on_press(move |s: &mut State, tx: &mut Tx| {
                    s.servers.renaming = None;
                    tx.focus_when_shown(format!("servers/{i}/more"), false);
                }).build(&ui.k).key(format!("servers/rename/{i}/cancel")));
    }

    if s.servers.editing_url.as_deref() == Some(url.as_str()) {
        let mut edit = row().key(format!("servers/url-row/{url}")).w_full().gap(10.0).items_center().padding(16.0)
            .radius(12.0).fill(t.card).border(1.0, t.card_border)
            .child(dot_slot(ui, reach(s, &url)))
            .child(field(ui, &format!("servers/url/{i}"), &s.servers.url_in, "http://192.168.1.10:8096").grow(1.0)
                .on_edit(|s: &mut State| &mut s.servers.url_in)
                .on_submit(|s: &mut State, _| finish_edit_url(s)))
            .child(Button::new("Save").variant(ButtonVariant::Contrast)
                .on_press(move |s: &mut State, tx: &mut Tx| {
                    finish_edit_url(s);
                    if s.servers.editing_url.is_none() { tx.focus_when_shown(format!("servers/{i}/more"), false); }
                }).build(&ui.k).key(format!("servers/url/{i}/save")))
            .child(Button::new("Cancel").variant(ButtonVariant::Ghost)
                .on_press(move |s: &mut State, tx: &mut Tx| {
                    s.servers.editing_url = None;
                    s.servers.edit_error = None;
                    tx.focus_when_shown(format!("servers/{i}/more"), false);
                }).build(&ui.k).key(format!("servers/url/{i}/cancel")));
        if s.servers.edit_error.is_some() { edit = edit.border(1.0, ui.danger()); }
        let mut panel = col().w_full().gap(6.0).child(edit);
        if let Some(e) = &s.servers.edit_error {
            panel = panel.child(text(e.as_str()).key(format!("servers/url/{i}/error")).font(SMALL).color(ui.danger()).wrap());
        }
        return panel;
    }

    let label = if current { format!("{} — current server", v.name) } else { format!("Switch to {}", v.name) };
    let mut row = server_header(s, ui, i, v).role("button").label(label).focusable(true);
    row = row.radius(12.0).fill(t.card).border(1.0, t.card_border);
    if !current {
        let u = url.clone();
        row = row.hover_fill(t.hover).cursor(rune::Cursor::Pointer).on_press(move |s: &mut State, tx: &mut Tx| {
            tx.color_motion(Spring::NONE);
            profiles::switch_server(s, &u, Some(tx));
        });
    }
    row
}

/// The "Add server" button the Servers page and its Settings section share. It opens the form
/// in place; the ordinary sign-in screen takes over once the address answers.
pub fn add_button(ui: &Ui) -> El {
    button_icon(ui, "servers/add-open", Some(&crate::profiles::PLUS), "Add server", true)
        .h(36.0)
        .on_press(|s: &mut State, tx: &mut Tx| {
            s.servers.add_open = true;
            s.servers.error = None;
            tx.focus_when_shown("servers/add", false);
        })
}

/// One card per known server. Shared by the Servers page and its Settings section, so both show
/// the same status dots, current badge and "…" menu.
pub fn cards(s: &State, ui: &Ui) -> El {
    let n = s.profiles.servers.len();
    let mut list = col().w_full().gap(10.0);
    for (i, v) in s.profiles.servers.iter().enumerate() { list = list.child(card(s, ui, i, v)); }
    if n == 0 { list = list.child(text("No servers yet.").font(SMALL).color(ui.t.text_secondary)); }
    list
}

/// The note under the cards: what removing a server does (and that downloads aren't affected on
/// the desktop).
pub fn note(ui: &Ui) -> El {
    // Downloads are a native feature: the web build has none to keep.
    let msg = if crate::DOWNLOADS {
        "Each server keeps its own profiles. Downloads are saved on this Mac and stay if you remove a server."
    } else {
        "Each server keeps its own profiles."
    };
    text(msg).font(SMALL).color(ui.t.text_secondary).wrap()
}
