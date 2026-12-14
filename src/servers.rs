//! The server picker and the manage-servers dialog.
//!
//! "Who's watching?" carries a trigger in place of the plain server name: a green dot, "Server
//! <name>" and a chevron. It opens the app's in-app popover — one row per known server (dot, name,
//! an "Offline" subtitle when the host doesn't answer, a check on the one in use), then
//! "Manage servers…" — and picking a row switches to it. The manager lists the same servers with
//! Add (the existing connect/sign-in flow), Rename and Remove (behind a confirmation; the last
//! server can't go).

use crate::api;
use crate::icons;
use crate::popover::{self, Nav};
use crate::profiles;
use crate::view::{BODY, SMALL, STRONG, Ui};
use crate::{Screen, State};
use rune::tok::TextStyle;
use rune::{Align, Color, El, KeyEvent, Side, Spring, TextEdit, Transition, Tx, col, el, icon, row, text, text_input};
use rune_kit_core::{Button, ButtonVariant, Dialog};
use std::collections::HashMap;
use rune::time::Instant;
use std::time::Duration;

pub const TRIGGER: &str = "server/trigger";
const MENU: &str = "server/menu";
const SCRIM: &str = "server/scrim";
/// A picker row's height: one line, or a line and its subtitle.
const ROW_H: f32 = 36.0;
const ROW_H_SUB: f32 = 48.0;
const LABEL: TextStyle = TextStyle::new(13.5, 450.0);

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

/// Everything the picker and manager hold. A plain struct on `State` (never an `Option`), so the
/// address and rename fields keep their text across the frames they're shown in.
pub struct Servers {
    pub menu: Option<Menu>,
    /// The manager dialog is open.
    pub manage: bool,
    /// The address being added, and the connection's state.
    pub add: TextEdit,
    pub busy: bool,
    pub error: Option<String>,
    /// A server whose Remove is awaiting confirmation.
    pub confirm_remove: Option<String>,
    /// The server being renamed, and the name typed so far.
    pub renaming: Option<String>,
    pub rename_in: TextEdit,
    /// Reachability by server URL, and when it was last checked.
    pub reach: HashMap<String, Reach>,
    pub checked: HashMap<String, Instant>,
}

impl Default for Servers {
    fn default() -> Self {
        Servers {
            menu: None, manage: false, add: TextEdit::new(""), busy: false, error: None,
            confirm_remove: None, renaming: None, rename_in: TextEdit::new(""),
            reach: HashMap::new(), checked: HashMap::new(),
        }
    }
}

/// The online dot's green in both themes.
fn green(ui: &Ui) -> Color { if ui.dark { Color::srgb(0x3fb950) } else { Color::srgb(0x1a7f37) } }

fn dot(ui: &Ui, reach: Reach) -> El {
    let c = match reach {
        Reach::Online => green(ui),
        Reach::Offline => ui.danger(),
        Reach::Checking | Reach::Unknown => ui.t.text_secondary.alpha(0.55),
    };
    el().size(8.0, 8.0).radius(4.0).fill(c).a11y_hidden()
}

/// The current server is online unless the app went offline; others use what the probe found.
fn reach_of(s: &State, url: &str) -> Reach {
    if s.profiles.current.as_deref() == Some(url) {
        if s.offline { Reach::Offline } else { Reach::Online }
    } else {
        s.servers.reach.get(url).copied().unwrap_or(Reach::Unknown)
    }
}

fn subtitle(s: &State, url: &str) -> Option<&'static str> {
    match reach_of(s, url) {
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
        // "Manage servers…"
        s.servers.menu = None;
        open_manage(s);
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
        let reach = reach_of(s, &v.url);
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
        move |s: &mut State, _: &mut Tx| open_manage(s));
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
        .child(text(name.to_owned()).font(LABEL).color(t.text).truncate());
    if let Some(sub) = sub {
        ink = ink.child(text(sub.to_owned()).font(TextStyle::new(11.5, 400.0)).color(ui.danger()).truncate());
    }
    let mut r = row().key(key).role("menuitem").label(format!("Server {name}")).h(if sub.is_some() { ROW_H_SUB } else { ROW_H })
        .mx(popover::INSET).px(popover::ROW_PX).gap(10.0).items_center().radius(popover::ROW_R)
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
        .child(dot(ui, reach))
        .child(ink);
    if current { r = r.child(icon(&icons::CHECK, 15.0).color(t.text_secondary).a11y_hidden()); }
    r
}

// ── Manage servers ───────────────────────────────────────────────────────────────────

pub fn open_manage(s: &mut State) {
    s.servers.menu = None;
    s.servers.manage = true;
    s.servers.error = None;
    s.servers.busy = false;
    s.servers.confirm_remove = None;
    s.servers.renaming = None;
    s.servers.add = TextEdit::new("");
    refresh_reach(s);
}

pub fn close_manage(s: &mut State) {
    s.servers.manage = false;
    s.servers.error = None;
    s.servers.busy = false;
    s.servers.confirm_remove = None;
    s.servers.renaming = None;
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
                s.servers.manage = false;
                s.servers.add = TextEdit::new("");
                s.screen = Screen::Login;
            }
            Err(e) => s.servers.error = Some(e),
        }
    });
}

/// Forgets the server, after the row's confirmation. Removing the one in use moves to the first
/// remaining one; files already downloaded stay on disk.
pub fn remove(s: &mut State, url: &str) {
    s.servers.confirm_remove = None;
    if s.servers.renaming.as_deref() == Some(url) { s.servers.renaming = None; }
    let was_current = s.profiles.current.as_deref() == Some(url);
    let next = s.profiles.servers.iter().find(|v| v.url != url).map(|v| v.url.clone());
    if !s.profiles.remove(url) { return; }
    s.profiles.save();
    s.servers.reach.remove(url);
    s.servers.checked.remove(url);
    if was_current && let Some(next) = next { profiles::switch_server(s, &next, None); }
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

fn field(ui: &Ui, key: &str, edit: &TextEdit, placeholder: &str) -> El {
    text_input(edit, BODY).key(key).label(placeholder).placeholder(placeholder, ui.t.text_secondary).color(ui.t.text)
        .single_line().h(34.0).px(10.0).align_y(rune::Align::Center).radius(8.0).fill(ui.t.control_off)
}

/// The manager dialog, in the layer above the page.
pub fn dialog(s: &State, ui: &Ui, layer: &mut Vec<El>) {
    if !s.servers.manage { return; }
    let t = &ui.t;
    let n = s.profiles.servers.len();
    let mut body = col().w_full().gap(2.0);
    for (i, v) in s.profiles.servers.iter().enumerate() {
        let url = v.url.clone();
        let current = s.profiles.current.as_deref() == Some(url.as_str());
        if s.servers.confirm_remove.as_deref() == Some(url.as_str()) {
            let name = v.name.clone();
            let u = url.clone();
            body = body.child(row().key(format!("servers/confirm/{i}")).w_full().gap(12.0).items_center().padding(8.0).radius(8.0).fill(t.control_off)
                .child(col().grow(1.0).shrink().min_w(0.0).gap(2.0)
                    .child(text(format!("Remove “{name}”?")).font(BODY).color(t.text).truncate())
                    .child(text("Its profiles are forgotten here; downloaded files stay on this Mac.").font(SMALL).color(t.text_secondary).wrap()))
                .child(Button::new("Cancel").variant(ButtonVariant::Ghost)
                    .on_press(|s: &mut State| s.servers.confirm_remove = None).build(&ui.k).key(format!("servers/confirm/{i}/cancel")))
                .child(Button::new("Remove").variant(ButtonVariant::Danger)
                    .on_press(move |s: &mut State| remove(s, &u)).build(&ui.k).key(format!("servers/confirm/{i}/remove"))));
            continue;
        }
        if s.servers.renaming.as_deref() == Some(url.as_str()) {
            let field_key = format!("servers/rename/{i}");
            body = body.child(row().key(format!("servers/rename-row/{i}")).w_full().gap(8.0).items_center().padding(8.0)
                .child(dot(ui, reach_of(s, &url)))
                .child(field(ui, &field_key, &s.servers.rename_in, "Server name").grow(1.0)
                    .on_edit(|s: &mut State| &mut s.servers.rename_in)
                    .on_submit(|s: &mut State, _| finish_rename(s)))
                .child(Button::new("Save").variant(ButtonVariant::Contrast)
                    .on_press(|s: &mut State| finish_rename(s)).build(&ui.k).key(format!("servers/rename/{i}/save")))
                .child(Button::new("Cancel").variant(ButtonVariant::Ghost)
                    .on_press(|s: &mut State| s.servers.renaming = None).build(&ui.k).key(format!("servers/rename/{i}/cancel"))));
            continue;
        }
        let (r_url, r_name, name) = (url.clone(), url.clone(), v.name.clone());
        let mut actions = row().gap(4.0).items_center()
            .child(Button::new("Rename").variant(ButtonVariant::Ghost)
                .on_press(move |s: &mut State| start_rename(s, &r_name)).build(&ui.k).key(format!("servers/rename/{i}/start")))
            .child(Button::new("Remove").variant(ButtonVariant::Ghost)
                .disabled(n <= 1)
                .on_press(move |s: &mut State| s.servers.confirm_remove = Some(r_url.clone())).build(&ui.k).key(format!("servers/remove/{i}")));
        if n <= 1 { actions = actions.help("The last server can't be removed"); }
        body = body.child(row().key(format!("servers/row/{i}")).w_full().gap(10.0).items_center().padding(8.0).radius(8.0)
            .child(dot(ui, reach_of(s, &url)))
            .child(col().grow(1.0).shrink().min_w(0.0).gap(2.0)
                .child(text(name).font(STRONG).color(t.text).truncate())
                .child(text(url.as_str()).font(SMALL).color(t.text_secondary).truncate()))
            .children(current.then(|| el().h(20.0).px(8.0).center().radius(10.0).fill(t.control_off)
                .child(text("Current").font(SMALL).color(t.text_secondary))))
            .child(actions));
    }

    // The add form: the same likely address a first run asks for.
    let add_row = row().w_full().gap(8.0).items_center().pt(14.0)
        .child(field(ui, "servers/add", &s.servers.add, "http://192.168.1.10:8096").grow(1.0)
            .on_edit(|s: &mut State| &mut s.servers.add)
            .on_submit(|s: &mut State, _| add_begin(s)))
        .child(Button::new(if s.servers.busy { "Connecting…" } else { "Add server" }).variant(ButtonVariant::Contrast)
            .disabled(s.servers.busy || s.servers.add.text.trim().is_empty())
            .on_press(|s: &mut State| add_begin(s)).build(&ui.k).key("servers/add/button"));
    body = body.child(el().w_full().pt(10.0).pb(2.0).child(rune::hairline(t.separator)))
        .child(text("Add a server").font(TextStyle::new(11.5, 500.0)).color(t.text_secondary).pt(8.0).pb(2.0))
        .child(add_row);
    if let Some(e) = &s.servers.error {
        body = body.child(text(e.as_str()).key("servers/error").font(SMALL).color(ui.danger()).wrap().pt(4.0));
    }

    let done = Button::new("Done").variant(ButtonVariant::Neutral)
        .on_press(|s: &mut State| close_manage(s)).build(&ui.k).key("servers/done");
    Dialog::new("servers/manage", "Servers")
        .description("The Jellyfin servers this Mac knows. Each keeps its own profiles and downloads.")
        .width(460.0).fit().open(true).body_padded(true)
        .on_close(|s: &mut State| close_manage(s))
        .footer(row().w_full().justify_end().child(done))
        .child(body)
        .build(&ui.k, layer);
}
