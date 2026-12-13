//! Profiles: every user signed in on the saved server, each with its own token, and the one
//! that's active. Switching is instant: the profile's cache (`cache::Store` is per
//! server+user) shows at once and refreshes behind it; a playing video stops first, its stop
//! reported with the old profile's token.
//!
//! Stored in `profiles.json` in the support directory, readable by this user only (0600, its
//! directory 0700). Not the Keychain: the app is ad-hoc signed, so every new build is another
//! identity to the Keychain and would ask for the login password at launch.

use crate::api::{self, Session};
use crate::popover::{self, Nav};
use crate::view::Ui;
use crate::{Load, Screen, State, open_tab};
use rune::tok::TextStyle;
use rune::{Align, Color, El, Icon, KeyEvent, Side, Spring, SpringPair, SurfaceFit, TextEdit, Transition, Tx, col, el, row, text};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Profile {
    pub user_id: String,
    pub name: String,
    pub image_tag: Option<String>,
    pub token: String,
    pub device_id: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Profiles {
    pub server: String,
    pub server_name: String,
    pub list: Vec<Profile>,
    /// The profile in use; none after it signed out while others remain ("Who's watching?").
    pub active: Option<String>,
}

fn file() -> PathBuf { api::support_dir().join("profiles.json") }

impl Profiles {
    /// `profiles.json`, else the single session saved before profiles (then removed: it held
    /// the token in a file anyone could read).
    pub fn load() -> Profiles {
        if let Some(p) = std::fs::read(file()).ok().and_then(|b| serde_json::from_slice(&b).ok()) { return p; }
        let Some(old) = api::load_session() else { return Profiles::default() };
        let mut p = Profiles { server: old.server.clone(), server_name: old.server_name.clone(), ..Default::default() };
        if let Some(token) = old.token.clone() {
            p.list.push(Profile { user_id: old.user_id.clone(), name: old.user_name.clone(), image_tag: None, token, device_id: old.device_id.clone() });
            p.active = Some(old.user_id);
        }
        p.save();
        let _ = std::fs::remove_file(api::support_dir().join("session.json"));
        p
    }

    /// Written to a temp file created 0600, then renamed over the old one.
    pub fn save(&self) {
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
        let path = file();
        let dir = path.parent().unwrap();
        let _ = std::fs::create_dir_all(dir);
        let _ = std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700));
        let tmp = path.with_extension(format!("tmp{}", std::process::id()));
        let _ = std::fs::remove_file(&tmp);
        let Ok(mut f) = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&tmp) else { return };
        let ok = std::io::Write::write_all(&mut f, &serde_json::to_vec_pretty(self).unwrap_or_default()).is_ok();
        drop(f);
        if ok { let _ = std::fs::rename(&tmp, &path); } else { let _ = std::fs::remove_file(&tmp); }
    }

    pub fn get(&self, user_id: &str) -> Option<&Profile> { self.list.iter().find(|p| p.user_id == user_id) }

    pub fn session(&self, user_id: &str) -> Option<Session> {
        let p = self.get(user_id)?;
        Some(Session {
            server: self.server.clone(), server_name: self.server_name.clone(), device_id: p.device_id.clone(),
            token: Some(p.token.clone()), user_id: p.user_id.clone(), user_name: p.name.clone(),
        })
    }

    pub fn active_session(&self) -> Option<Session> { self.session(self.active.as_deref()?) }
}

// ── Avatars ──────────────────────────────────────────────────────────────────────────

/// The avatar's URL (one size for every place it shows), when the user has one.
fn avatar_url(s: &State, p: &Profile) -> Option<String> {
    let tag = p.image_tag.as_deref()?;
    Some(api::user_image_url(&s.profiles.server, &p.user_id, tag, crate::bucket(96.0 * crate::scale())))
}

/// Queues every profile's avatar (already decoded or asked for ones are skipped).
pub fn want_avatars(s: &mut State) {
    let urls = s.profiles.list.iter().filter_map(|p| avatar_url(s, p)).collect();
    s.want_urls(urls, false);
}

fn initials(name: &str) -> String {
    let mut out: String = name.split_whitespace().take(2).filter_map(|w| w.chars().next()).flat_map(char::to_uppercase).collect();
    if out.is_empty() { out = "?".into(); }
    out
}

/// A `d` pt circle: the user's picture, else their initials on a neutral disc.
pub fn avatar(s: &State, ui: &Ui, p: &Profile, d: f32) -> El {
    let img = avatar_url(s, p).and_then(|u| s.images.get(&u)).filter(|i| i.is_ready());
    let base = el().size(d, d).radius(d / 2.0).clip_rounded(d / 2.0).fill(ui.t.control_track).center().a11y_hidden();
    match img {
        Some(img) => base.pixels_fit(img.pixels(), SurfaceFit::Fill),
        None => base.child(text(initials(&p.name)).font(TextStyle::new((d * 0.38).round(), 600.0)).color(ui.t.text_secondary)),
    }
}

// ── Signing in, switching, signing out ───────────────────────────────────────────────

/// A sign-in succeeded: the user becomes (or stays) a profile on this server and the active one.
pub fn signed_in(s: &mut State, session: Session) {
    let profile = Profile {
        user_id: session.user_id.clone(), name: session.user_name.clone(), image_tag: None,
        token: session.token.clone().unwrap_or_default(), device_id: session.device_id.clone(),
    };
    if s.profiles.server != session.server {
        // Another server: its profiles replace this one's (one server at a time).
        s.profiles = Profiles { server: session.server.clone(), server_name: session.server_name.clone(), ..Default::default() };
    }
    let tag = s.profiles.get(&profile.user_id).and_then(|p| p.image_tag.clone());
    s.profiles.list.retain(|p| p.user_id != profile.user_id);
    s.profiles.list.push(Profile { image_tag: tag, ..profile });
    s.profiles.active = Some(session.user_id.clone());
    s.profiles.save();
    s.adding = false;
    s.who_manage = false;
    s.pass_in = TextEdit::new("");
    activate(s, session);
}

/// Makes `session` the one in use: what the last one loaded goes, this one's cache shows.
fn activate(s: &mut State, session: Session) {
    crate::clear(s);
    s.set_session(session);
    let tab = s.tab;
    open_tab(s, tab);
    crate::load_index(s);
    refresh_me(s);
}

/// The profile's name and avatar may have changed on the server: fetched behind what shows.
fn refresh_me(s: &mut State) {
    let Some(session) = s.session.clone() else { return };
    let id = session.user_id.clone();
    s.run(move || api::me(&session), move |s, r| {
        let Ok((name, tag)) = r else { return };
        let Some(p) = s.profiles.list.iter_mut().find(|p| p.user_id == id) else { return };
        if p.name != name || p.image_tag != tag {
            p.name = name.clone();
            p.image_tag = tag;
            s.profiles.save();
            if let Some(x) = s.session.as_mut().filter(|x| x.user_id == id) { x.user_name = name; }
        }
        want_avatars(s);
    });
}

/// Switches to `user_id`: a playing video stops (and reports so) first.
pub fn switch(s: &mut State, user_id: &str, tx: Option<&mut Tx>) {
    s.account = None;
    s.who_manage = false;
    if s.screen == Screen::Main && s.session.as_ref().is_some_and(|x| x.user_id == user_id) { return; }
    let Some(session) = s.profiles.session(user_id) else { return };
    crate::playback::stop(s, tx);
    s.profiles.active = Some(user_id.to_string());
    s.profiles.save();
    activate(s, session);
}

/// Revokes the profile's token on the server and forgets it here. Signing out the active one
/// leads to "Who's watching?" when others remain, else to sign-in.
pub fn sign_out(s: &mut State, user_id: &str, tx: Option<&mut Tx>) {
    s.account = None;
    if let Some(session) = s.profiles.session(user_id) {
        std::thread::spawn(move || api::sign_out(&session));
    }
    let name = s.profiles.get(user_id).map(|p| p.name.clone()).unwrap_or_default();
    s.profiles.list.retain(|p| p.user_id != user_id);
    let was_active = s.session.as_ref().is_some_and(|x| x.user_id == user_id) || s.profiles.active.as_deref() == Some(user_id);
    if was_active { s.profiles.active = None; }
    s.profiles.save();
    if !was_active { return; }
    crate::playback::stop(s, tx);
    crate::clear(s);
    s.session = None;
    // Signing out from "Who's watching?" must not drop its manage mode: the point of the screen
    // is to sign several profiles out in a row. Manage mode is only meaningless once nobody is
    // left, where the sign-in form takes over; elsewhere the caller's mode is kept (and a
    // palette sign-out, which was never in manage mode, still lands on the switcher).
    if s.profiles.list.is_empty() {
        s.who_manage = false;
        s.user_in = TextEdit::new(&name);
        s.screen = Screen::Login;
    } else {
        s.screen = Screen::Profiles;
    }
}

/// "Manage profiles", from the account popover: straight into "Who's watching?" in its manage
/// mode (each profile offers Sign out). There is no edit toggle on that screen; leaving it is
/// done with Back, or by picking/adding a profile.
pub fn manage(s: &mut State, tx: Option<&mut Tx>) {
    s.account = None;
    crate::playback::stop(s, tx);
    s.who_manage = true;
    s.screen = Screen::Profiles;
    want_avatars(s);
}

/// "Add profile": sign-in for another user on this server; Cancel comes back. Only reachable
/// from the "Who's watching?" screen, never from the account menu.
pub fn add(s: &mut State, tx: Option<&mut Tx>) {
    s.account = None;
    crate::playback::stop(s, tx);
    // Leave `who_manage` alone: the sign-in screen ignores it, and Cancel returns to the mode the
    // user left ("Who's watching?" is the only way in, in either mode).
    s.adding = true;
    s.error = None;
    s.user_in = TextEdit::new("");
    s.pass_in = TextEdit::new("");
    s.screen = Screen::Login;
}

/// Cancel on the add-profile sign-in goes back to "Who's watching?" (the only place Add is
/// offered), in whatever mode it was left in — `add` keeps `who_manage`, so no need to guess.
pub fn cancel_add(s: &mut State) {
    s.adding = false;
    s.error = None;
    s.screen = Screen::Profiles;
}

// ── The account popover ──────────────────────────────────────────────────────────────

/// The open popover: which row is lit (by the pointer or the arrow keys), none at first.
pub struct Menu { pub lit: Option<usize> }

#[derive(Clone)]
enum Entry { Switch(String), Who }

/// The menu is just the other profiles and "Manage profiles". Adding, signing out and
/// refreshing all live elsewhere: adding on the "Who's watching?" screen, signing out in its
/// manage mode, and Refresh in the ⌘K palette.
fn entries(s: &State) -> Vec<Entry> {
    let me = s.session.as_ref().map(|x| x.user_id.clone()).unwrap_or_default();
    let mut out: Vec<Entry> = s.profiles.list.iter().filter(|p| p.user_id != me).map(|p| Entry::Switch(p.user_id.clone())).collect();
    out.push(Entry::Who);
    out
}

/// Picking a row is an ordinary animated commit, not an instant one: both rows replace the whole
/// page, and an instant commit mounts the new page with no entrance (or, worse, forces one out of
/// an element Rune never settled). The popover itself still vanishes in this frame because its
/// surface and scrim both use `Transition::none`.
fn pick(s: &mut State, e: Entry, tx: &mut Tx) {
    // The trigger's pressed fill is a colour change: let it land at once, as closing did, while
    // the page transition still runs on its spring.
    tx.color_motion(Spring::NONE);
    s.account = None;
    match e {
        Entry::Switch(id) => switch(s, &id, Some(tx)),
        Entry::Who => manage(s, Some(tx)),
    }
}

const TRIGGER: &str = "titlebar/account";
const MENU: &str = "account/menu";

pub fn toggle(s: &mut State, tx: &mut Tx) {
    if s.account.take().is_some() {
        popover::closing(tx);
        return;
    }
    want_avatars(s);
    s.account = Some(Menu { lit: None });
    popover::opening(tx);
    // Focus moves onto the surface (no ring), so its keys work; nothing is lit until the
    // pointer or an arrow lights a row.
    tx.focus_when_shown(MENU, false);
}

fn close(s: &mut State, tx: &mut Tx) {
    s.account = None;
    popover::closing(tx);
    tx.return_focus(TRIGGER, false);
}

fn on_key(s: &mut State, ev: &KeyEvent, tx: &mut Tx) -> bool {
    let Some(nav) = popover::nav(ev) else { return false };
    let list = entries(s);
    let Some(m) = s.account.as_mut() else { return false };
    match nav {
        Nav::Step(step) => { tx.instant(); m.lit = Some(popover::cycle(list.len(), m.lit, step)); }
        Nav::Choose => match m.lit.and_then(|i| list.get(i).cloned()) {
            Some(e) => pick(s, e, tx),
            None => return false,
        },
        Nav::Close => close(s, tx),
        Nav::Leave => { s.account = None; popover::closing(tx); }
    }
    true
}

/// The title bar's account button: the active profile's avatar in a ring that lights on hover.
pub fn trigger(s: &State, ui: &Ui) -> El {
    let p = s.session.as_ref().and_then(|x| s.profiles.get(&x.user_id).cloned()).unwrap_or_else(|| Profile {
        user_id: String::new(), name: s.session.as_ref().map(|x| x.user_name.clone()).unwrap_or_default(),
        image_tag: None, token: String::new(), device_id: String::new(),
    });
    let open = s.account.is_some();
    el().key(TRIGGER).role("button").label(format!("Account: {}", p.name)).expanded(open).focusable(true)
        .size(32.0, 32.0).radius(16.0).center().cursor(rune::Cursor::Pointer)
        .fill(if open { ui.t.control_track } else { Color::TRANSPARENT }).hover_fill(ui.t.control_track)
        .on_press(|s: &mut State, tx: &mut Tx| toggle(s, tx))
        .child(avatar(s, ui, &p, 26.0))
}

/// The scrim and the popover under the account button, when open.
pub fn menu(s: &State, ui: &Ui) -> Vec<El> {
    let Some(m) = &s.account else { return vec![] };
    let Some(session) = &s.session else { return vec![] };
    let t = &ui.t;
    let me = s.profiles.get(&session.user_id).cloned();
    let list = entries(s);
    let muted = t.text_secondary;

    let header = row().key("account/header").w_full().px(8.0).pt(8.0).pb(10.0).gap(12.0).items_center()
        .children(me.as_ref().map(|p| avatar(s, ui, p, 40.0)))
        .child(col().gap(2.0).grow(1.0).shrink().min_w(0.0)
            .child(text(session.user_name.as_str()).font(TextStyle::new(14.0, 600.0)).color(t.text).truncate())
            .child(text(session.server_name.as_str()).font(TextStyle::new(12.0, 400.0)).color(muted).truncate()));
    let mut body = col().w_full().child(header).child(popover::divider(t));

    let others = list.iter().filter(|e| matches!(e, Entry::Switch(_))).count();
    if others > 0 {
        body = body.child(text("Switch to").font(TextStyle::new(11.5, 500.0)).color(muted).px(8.0).pt(4.0).pb(4.0));
    }
    for (i, e) in list.iter().enumerate() {
        // One group of profiles, then a divider and "Manage profiles" on its own.
        if i == others && others > 0 { body = body.child(popover::divider(t)); }
        let (label, lead): (String, El) = match e {
            Entry::Switch(id) => {
                let p = s.profiles.get(id).cloned().unwrap();
                (p.name.clone(), avatar(s, ui, &p, 22.0))
            }
            Entry::Who => ("Manage profiles".into(), popover::glyph(&PEOPLE, muted)),
        };
        let e = e.clone();
        body = body.child(popover::option(t, format!("account/row/{i}"), &label, Some(lead), m.lit == Some(i), None,
            move |s: &mut State, inside| if let Some(m) = s.account.as_mut() {
                if inside { m.lit = Some(i) } else if m.lit == Some(i) { m.lit = None }
            },
            move |s: &mut State, tx: &mut Tx| pick(s, e.clone(), tx)));
    }

    let surface = popover::surface::<State>(&ui.k, t, MENU, "Account", 272.0).focusable(true)
        .on_key(on_key)
        .on_escape(|s: &mut State, tx: &mut Tx| close(s, tx))
        .child(body);
    vec![
        popover::scrim("account/scrim", |s: &mut State, _: &mut Tx| s.account = None),
        popover::place(surface, TRIGGER, Side::Bottom, Align::End, 6.0),
    ]
}

// ── Who's watching? ──────────────────────────────────────────────────────────────────

/// The screen fades and lifts in a few points. No scale: a scale pivots on an anchor, and a
/// keyed node can still carry the one belonging to the element it replaced, which is what made it
/// appear to grow out of a corner. A fade and a straight vertical offset need no anchor.
fn springs() -> SpringPair { SpringPair::new(Spring::new(0.22, 0.0), Spring::new(0.17, 0.0)) }
fn who_transition() -> Transition { Transition::opacity().combined(Transition::offset(0.0, 6.0)).springs(springs()) }

/// A tile leaving: it fades while sinking 12 pt, and does not scale. Its *parent* must not move
/// either — the grid keeps a fixed width below, so removing a tile never re-centres the row and
/// drags the departing tile sideways (that read as a slide to the bottom-right).
fn tile_exit() -> Transition { Transition::opacity().combined(Transition::offset(0.0, 12.0)).springs(springs()) }

pub fn who(s: &State, ui: &Ui) -> El {
    let t = &ui.t;
    // Manage mode is whatever the caller asked for. It survives signing the active profile out
    // (there is no session then, but the other tiles should still offer Sign out and Add), and is
    // dropped only on Back or once no profile is left. The launcher opens this screen without it.
    let manage = s.who_manage;
    let tile = |key: String, label: String, face: El| col().key(key).role("button").label(label.clone()).focusable(true)
        .w(132.0).gap(12.0).items_center().padding(10.0).radius(16.0)
        .hover_fill(t.control_off).cursor(rune::Cursor::Pointer)
        .child(face)
        .child(text(label).font(TextStyle::new(14.5, 550.0)).color(t.text).truncate().max_w(112.0));
    // A fixed width keeps the row's own box — and so the origin its children ride — still when a
    // tile comes or goes. Without it the row re-centres on every add/remove and every child,
    // including the one on its way out, slides sideways mid-fade.
    let mut grid = row().w_full().gap(12.0).flex_wrap().justify_center().max_w(720.0);
    for p in &s.profiles.list {
        let id = p.user_id.clone();
        let mut t2 = tile(format!("who/{}", p.user_id), p.name.clone(), avatar(s, ui, p, 96.0))
            .on_press(move |s: &mut State, tx: &mut Tx| switch(s, &id, Some(tx)));
        // Manage mode adds each profile's Sign out under its tile; the tile itself still
        // switches, so the screen is never a dead end.
        if manage {
            let out = p.user_id.clone();
            t2 = t2.child(text("Sign out").key(format!("who/{}/sign-out", p.user_id)).role("button").font(TextStyle::new(12.5, 500.0)).color(ui.danger())
                .on_press(move |s: &mut State, tx: &mut Tx| sign_out(s, &out, Some(tx))));
        }
        grid = grid.child(t2.transition(tile_exit()));
    }
    let plus = el().size(96.0, 96.0).radius(48.0).border(1.5, t.card_border).center()
        .child(rune::icon(&PLUS, 30.0).color(t.text_secondary));
    grid = grid.child(tile("who/add".into(), "Add profile".into(), plus).on_press(|s: &mut State, tx: &mut Tx| add(s, Some(tx))));

    let mut c = col().key("who").gap(28.0).items_center().padding(32.0)
        .child(text("Who's watching?").font(TextStyle::new(28.0, 700.0)).color(t.text))
        .child(text(s.profiles.server_name.as_str()).font(TextStyle::new(13.0, 400.0)).color(t.text_secondary))
        .child(grid);
    // No edit toggle here: "Manage profiles" in the account menu is the only way in. Back
    // leaves the screen (and manage mode) entirely, so the page is never a trap.
    if s.session.is_some() {
        c = c.child(text("Back").key("who/back").role("link").font(TextStyle::new(12.5, 400.0)).color(t.text_secondary)
            .on_press(|s: &mut State| { s.who_manage = false; s.screen = Screen::Main; }));
    }
    col().key("screen/who").w_full().h_full().center().window_drag()
        .transition(who_transition())
        .child(c)
}

/// What the headless scenes check: Home's first row title and item count, from the active cache.
pub fn describe(s: &State) -> String {
    let who = s.session.as_ref().map(|x| x.user_name.clone()).unwrap_or_default();
    match &s.home {
        Some(Load::Ready(rows)) => format!("{who}: {}", rows.iter().map(|r| format!("{} {}", r.0, r.1.len())).collect::<Vec<_>>().join(", ")),
        Some(Load::Loading) => format!("{who}: loading"),
        Some(Load::Failed(e)) => format!("{who}: failed {e}"),
        None => format!("{who}: none"),
    }
}

// ── Glyphs, drawn as `icons.rs` draws its own ────────────────────────────────────────

pub static PLUS: Icon = Icon { name: "playa-plus", view: 16.0, body: r#"<path d="M8 3V13M3 8H13" stroke="currentColor" stroke-width="1.25" fill="none" stroke-linecap="round"/>"# };
pub static PEOPLE: Icon = Icon { name: "playa-people", view: 16.0, body: r#"<circle cx="6" cy="5.75" r="2.25" stroke="currentColor" stroke-width="1.25" fill="none"/><path d="M1.75 13.25C2.25 11.25 3.75 10.1 6 10.1C8.25 10.1 9.75 11.25 10.25 13.25" stroke="currentColor" stroke-width="1.25" fill="none" stroke-linecap="round"/><path d="M10.5 3.75A2.25 2.25 0 0 1 10.5 8.25M11.75 10.25C13 10.6 13.9 11.6 14.25 13.25" stroke="currentColor" stroke-width="1.25" fill="none" stroke-linecap="round"/>"# };
