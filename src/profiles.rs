//! Profiles and servers: every server this Mac knows, the users signed in on each with their own
//! token, and the profile last in use per server. Switching is instant: the profile's cache
//! (`cache::Store` is per server+user) shows at once and refreshes behind it; a playing video
//! stops first, its stop reported with the old profile's token.
//!
//! Stored in `profiles.json` in the support directory, readable by this user only (0600, its
//! directory 0700). Not the Keychain: the app is ad-hoc signed, so every new build is another
//! identity to the Keychain and would ask for the login password at launch.
//!
//! The file is a list of servers. Before servers were a list it was one server's fields; that
//! shape (and the even older `session.json`) is migrated on load, so an existing install opens
//! on the same server with no user action.

use crate::api::{self, Session};
use crate::popover::{self, Nav};
use crate::view::Ui;
use crate::{Load, Screen, State, open_tab};
use rune::tok::TextStyle;
use rune::{Align, Color, Drag, El, HasPopup, Icon, KeyEvent, Phase, Side, Spring, SpringPair, SurfaceFit, TextEdit, Transition, Tx, col, el, row, text};
use serde::{Deserialize, Serialize};
use serde_json::Value;
#[cfg(not(target_arch = "wasm32"))]
use std::path::PathBuf;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Profile {
    pub user_id: String,
    pub name: String,
    pub image_tag: Option<String>,
    pub token: String,
    pub device_id: String,
}

/// One known server: its address, the name it reports, the profiles signed in on it and the one
/// last in use.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Server {
    pub url: String,
    pub name: String,
    #[serde(default)]
    pub list: Vec<Profile>,
    #[serde(default)]
    pub active: Option<String>,
}

impl Server {
    pub fn get(&self, user_id: &str) -> Option<&Profile> { self.list.iter().find(|p| p.user_id == user_id) }

    pub fn session(&self, user_id: &str) -> Option<Session> {
        let p = self.get(user_id)?;
        Some(Session {
            server: self.url.clone(), server_name: self.name.clone(), device_id: p.device_id.clone(),
            token: Some(p.token.clone()), user_id: p.user_id.clone(), user_name: p.name.clone(),
            auto_play: true,
        })
    }

    pub fn active_session(&self) -> Option<Session> { self.session(self.active.as_deref()?) }
}

/// Every server this Mac knows, and the one in use. Each server keeps its own list of profiles,
/// so switching never mixes tokens and each keeps its last active profile.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Profiles {
    #[serde(default)]
    pub servers: Vec<Server>,
    /// The address of the server in use.
    #[serde(default)]
    pub current: Option<String>,
}

/// `profiles.json` before servers were a list: one server and its profiles, flat.
#[derive(Deserialize)]
struct Legacy {
    #[serde(default)]
    server: String,
    #[serde(default)]
    server_name: String,
    #[serde(default)]
    list: Vec<Profile>,
    #[serde(default)]
    active: Option<String>,
}

#[cfg(not(target_arch = "wasm32"))]
fn file() -> PathBuf { api::support_dir().join("profiles.json") }

impl Profiles {
    /// `profiles.json` in either shape, else the single session saved before profiles (then
    /// removed: it held the token in a file anyone could read). Migrating writes the new shape.
    /// A file this app can't read is left untouched (nothing is ever overwritten half-understood).
    pub fn load() -> Profiles {
        let existing = crate::store::read("profiles.json");
        let (mut p, readable) = match &existing {
            Some(b) => match serde_json::from_slice::<Value>(b) {
                Ok(v) if v.get("servers").is_some() => match serde_json::from_value::<Profiles>(v) {
                    Ok(p) => (p, true),
                    Err(_) => (Profiles::default(), false),
                },
                Ok(v) => match serde_json::from_value::<Legacy>(v) {
                    // The flat, single-server file.
                    Ok(old) => (Profiles::from_legacy(old), true),
                    Err(_) => (Profiles::default(), false),
                },
                Err(_) => (Profiles::default(), false),
            },
            None => (Profiles::default(), false),
        };
        let mut had_session = false;
        if p.servers.is_empty() && let Some(old) = api::load_session() {
            p.merge_session(old);
            had_session = true;
        }
        p.normalize();
        // A file this app can't read is never overwritten: migrating into a fresh one is only
        // safe when there was no file, or when the file was understood.
        if readable || existing.is_none() { p.save(); }
        // The pre-profiles session file held a token in a world-readable file: drop it once its
        // server is in `profiles.json`.
        if readable || (had_session && existing.is_none()) {
            crate::store::remove("session.json");
        }
        p
    }

    fn from_legacy(old: Legacy) -> Profiles {
        let mut p = Profiles::default();
        if !old.server.is_empty() {
            p.current = Some(old.server.clone());
            p.servers.push(Server { url: old.server, name: old.server_name, list: old.list, active: old.active });
        }
        p
    }

    fn merge_session(&mut self, old: Session) {
        if old.server.is_empty() { return; }
        let mut server = Server { url: old.server.clone(), name: old.server_name, ..Default::default() };
        if let Some(token) = old.token {
            server.list.push(Profile { user_id: old.user_id.clone(), name: old.user_name, image_tag: None, token, device_id: old.device_id });
            server.active = Some(old.user_id);
        }
        self.servers.push(server);
        self.current = Some(old.server);
    }

    /// A valid `current` (the first server when it's missing or names one that's gone) and no
    /// duplicate addresses.
    fn normalize(&mut self) {
        let mut seen: Vec<String> = Vec::new();
        self.servers.retain(|v| !v.url.is_empty() && seen.iter().all(|u| u != &v.url) && { seen.push(v.url.clone()); true });
        for v in &mut self.servers {
            // A profile signed out in one place left the other's pointer dangling.
            if v.active.as_ref().is_some_and(|a| v.get(a).is_none()) { v.active = None; }
        }
        if self.current.as_ref().is_none_or(|c| !self.servers.iter().any(|v| &v.url == c)) {
            self.current = self.servers.first().map(|v| v.url.clone());
        }
    }

    pub fn current(&self) -> Option<&Server> {
        let c = self.current.as_deref()?;
        self.servers.iter().find(|v| v.url == c)
    }

    pub fn current_mut(&mut self) -> Option<&mut Server> {
        let c = self.current.clone()?;
        self.servers.iter_mut().find(|v| v.url == c)
    }

    pub fn url(&self) -> &str { self.current().map(|v| v.url.as_str()).unwrap_or("") }
    pub fn server_name(&self) -> &str { self.current().map(|v| v.name.as_str()).unwrap_or("") }
    pub fn list(&self) -> &[Profile] { self.current().map(|v| v.list.as_slice()).unwrap_or(&[]) }
    pub fn active(&self) -> Option<&str> { self.current().and_then(|v| v.active.as_deref()) }

    pub fn get(&self, user_id: &str) -> Option<&Profile> { self.current()?.get(user_id) }

    /// The current server's `user_id` session.
    pub fn session(&self, user_id: &str) -> Option<Session> { self.current()?.session(user_id) }

    pub fn active_session(&self) -> Option<Session> { self.current()?.active_session() }

    /// Makes sure `url` is a known server (named `name`), makes it the one in use and returns it.
    pub fn ensure(&mut self, url: &str, name: &str) -> &mut Server {
        match self.servers.iter_mut().find(|v| v.url == url) {
            Some(v) => v.name = name.to_string(),
            None => self.servers.push(Server { url: url.into(), name: name.into(), ..Default::default() }),
        }
        self.current = Some(url.into());
        self.servers.iter_mut().find(|v| v.url == url).expect("just ensured")
    }

    /// Forgets `url`. When it was the one in use, `current` is cleared (the caller picks the next
    /// server through `switch_server`, or goes to first-run setup when none remain).
    pub fn remove(&mut self, url: &str) -> bool {
        let before = self.servers.len();
        self.servers.retain(|v| v.url != url);
        if self.servers.len() == before { return false; }
        if self.current.as_deref() == Some(url) { self.current = None; }
        true
    }

    /// Renames the server at `url` and returns the new name when it was found.
    pub fn rename(&mut self, url: &str, name: &str) -> Option<String> {
        let name = name.trim();
        if name.is_empty() { return None; }
        let v = self.servers.iter_mut().find(|v| v.url == url)?;
        v.name = name.to_string();
        Some(v.name.clone())
    }

    /// Moves the server at `old` to `new`. Refused when `new` is empty or already another
    /// server's address; the caller saves. The profiles and their tokens are untouched.
    pub fn set_url(&mut self, old: &str, new: &str) -> bool {
        let new = new.trim().trim_end_matches('/');
        if new.is_empty() || old == new || self.servers.iter().any(|v| v.url == new) { return false; }
        if !self.servers.iter().any(|v| v.url == old) { return false; }
        let was_current = self.current.as_deref() == Some(old);
        if let Some(v) = self.servers.iter_mut().find(|v| v.url == old) { v.url = new.to_string(); }
        if was_current { self.current = Some(new.to_string()); }
        true
    }

    /// Written to a temp file created 0600, then renamed over the old one. A browser has no file
    /// modes; `localStorage` in `store` stands in for the file.
    #[cfg(not(target_arch = "wasm32"))]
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

    #[cfg(target_arch = "wasm32")]
    pub fn save(&self) {
        crate::store::write("profiles.json", &serde_json::to_vec_pretty(self).unwrap_or_default());
    }
}

// ── Avatars ──────────────────────────────────────────────────────────────────────────

/// The avatar's URL sized for a `d` pt circle, when the user has one.
pub(crate) fn avatar_url(s: &State, p: &Profile, d: f32) -> Option<String> {
    avatar_url_on(p, s.profiles.url(), d)
}

/// As `avatar_url`, for a profile on any known server (the Accounts page lists them all).
fn avatar_url_on(p: &Profile, server: &str, d: f32) -> Option<String> {
    let tag = p.image_tag.as_deref()?;
    let px = crate::bucket(d * crate::scale());
    Some(api::user_image_url(server, &p.user_id, tag, px))
}

/// Queues every profile's avatar in headless scenes; normal async rendering requests each
/// avatar from its visible element's watcher (so it is right-sized and visibility-prioritised).
pub fn want_avatars(s: &mut State) {
    if !s.sync { return; }
    let urls = s.profiles.list().iter().filter_map(|p| avatar_url(s, p, 96.0)).collect();
    s.want_urls(urls, false);
}

/// Queues the avatars of every profile on every server (the Accounts page).
pub fn want_all_avatars(s: &mut State) {
    let mut urls = Vec::new();
    for server in &s.profiles.servers {
        urls.extend(server.list.iter().filter_map(|p| avatar_url_on(p, &server.url, 96.0)));
    }
    s.want_urls(urls, false);
}

fn initials(name: &str) -> String {
    let mut out: String = name.split_whitespace().take(2).filter_map(|w| w.chars().next()).flat_map(char::to_uppercase).collect();
    if out.is_empty() { out = "?".into(); }
    out
}

/// A `d` pt circle: the user's picture, else their initials on a neutral disc.
pub fn avatar(s: &State, ui: &Ui, p: &Profile, d: f32) -> El {
    avatar_for(s, ui, p, s.profiles.url(), d)
}

/// As `avatar`, for a profile on any known server.
pub fn avatar_for(s: &State, ui: &Ui, p: &Profile, server: &str, d: f32) -> El {
    let url = avatar_url_on(p, server, d);
    let img = url.as_ref().and_then(|u| s.images.get(u)).filter(|i| i.is_ready());
    let mut body = el().pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0)).w_full().h_full()
        .radius(d / 2.0).clip_rounded(d / 2.0).fill(ui.t.control_track).center();
    match img {
        Some(img) => body = body.pixels_fit(img.pixels(), SurfaceFit::Fill),
        None => body = body.child(text(initials(&p.name)).font(TextStyle::new((d * 0.38).round(), 600.0)).color(ui.t.text_secondary)),
    }
    if let Some(url) = url {
        body = crate::images::attach_watch(body, &format!("avatar/{}/{}", p.user_id, d.round() as u32), &[url], ui.w, ui.h);
    }
    el().size(d, d).radius(d / 2.0).clip_rounded(d / 2.0).a11y_hidden().child(body)
}

// ── Signing in, switching, signing out ───────────────────────────────────────────────

/// A sign-in succeeded: the user becomes (or stays) a profile on that server and the active one,
/// and that server becomes the one in use.
pub fn signed_in(s: &mut State, session: Session) {
    let profile = Profile {
        user_id: session.user_id.clone(), name: session.user_name.clone(), image_tag: None,
        token: session.token.clone().unwrap_or_default(), device_id: session.device_id.clone(),
    };
    #[cfg(not(target_os = "ios"))]
    let back = if s.adding_server { Some(crate::settings::Section::Accounts) } else { s.adding_back.take() };
    let (url, uid) = (session.server.clone(), session.user_id.clone());
    let entry = s.profiles.ensure(&url, &session.server_name);
    let tag = entry.get(&uid).and_then(|p| p.image_tag.clone());
    entry.list.retain(|p| p.user_id != uid);
    entry.list.push(Profile { image_tag: tag, ..profile });
    entry.active = Some(uid);
    s.profiles.save();
    s.adding = false;
    #[cfg(not(target_os = "ios"))]
    {
        s.adding_back = None;
    }
    s.adding_server = false;
    s.who_manage = false;
    s.servers.add_open = false;
    s.pass_in = TextEdit::new("");
    s.server = Some((session.server.clone(), session.server_name.clone()));
    s.server_in = TextEdit::new(&session.server);
    #[cfg(target_os = "ios")]
    {
        s.ios.tab = crate::ios::Tab::Home;
        s.ios.details.clear();
        s.ios.sheet = None;
    }
    activate(s, session);
    // Adding a server/account from Settings returns to the pane it started from.
    #[cfg(not(target_os = "ios"))]
    if let Some(section) = back { crate::settings::reopen(s, section); }
}

/// Makes `session` the one in use: what the last one loaded goes, this one's cache shows.
fn activate(s: &mut State, session: Session) {
    crate::clear(s);
    s.set_session(session);
    #[cfg(target_os = "ios")]
    {
        // A profile switch always lands on Home; the iOS tab and the shared tab must agree or
        // Home would mount without its rows being loaded.
        s.tab = crate::Tab::Home;
        s.ios.tab = crate::ios::Tab::Home;
        s.ios.details.clear();
        s.ios.sheet = None;
    }
    let tab = s.tab;
    open_tab(s, tab);
    crate::load_index(s);
    refresh_me(s);
    want_avatars(s);
}

/// Switches to another known server: a playing video stops (and reports so) first, then the new
/// server's last active profile opens, else its "Who's watching?" (or sign-in when it has none).
pub fn switch_server(s: &mut State, url: &str, tx: Option<&mut Tx>) {
    if s.profiles.current.as_deref() == Some(url) { return; }
    let Some(server) = s.profiles.servers.iter().find(|v| v.url == url) else { return };
    let (name, active) = (server.name.clone(), server.active_session());
    crate::playback::stop(s, tx);
    s.profiles.current = Some(url.to_string());
    s.profiles.save();
    s.server = Some((url.to_string(), name));
    s.server_in = TextEdit::new(url);
    // Land on the new server's Home (its active profile) rather than whatever page of the last
    // server was open.
    s.tab = crate::Tab::Home;
    s.account = None;
    s.who_manage = false;
    s.adding = false;
    s.adding_server = false;
    s.servers.add_open = false;
    s.servers.menu = None;
    s.error = None;
    match active {
        Some(session) => activate(s, session),
        None => {
            crate::clear(s);
            s.session = None;
            s.user_in = TextEdit::new("");
            s.pass_in = TextEdit::new("");
            s.screen = if s.profiles.list().is_empty() { Screen::Login } else { Screen::Profiles };
            want_avatars(s);
        }
    }
}

/// The profile's name and avatar may have changed on the server: fetched behind what shows.
fn refresh_me(s: &mut State) {
    let Some(session) = s.session.clone() else { return };
    let (id, url) = (session.user_id.clone(), session.server.clone());
    s.run(move || api::me(&session), move |s, r| {
        let Ok((name, tag)) = r else { return };
        let Some(p) = s.profiles.current_mut().filter(|v| v.url == url).and_then(|v| v.list.iter_mut().find(|p| p.user_id == id)) else { return };
        if p.name != name || p.image_tag != tag {
            p.name = name.clone();
            p.image_tag = tag;
            s.profiles.save();
            if let Some(x) = s.session.as_mut().filter(|x| x.user_id == id) { x.user_name = name; }
        }
        want_avatars(s);
    });
}

/// Switches to `user_id` on the current server: a playing video stops (and reports so) first.
pub fn switch(s: &mut State, user_id: &str, tx: Option<&mut Tx>) {
    s.account = None;
    s.who_manage = false;
    if s.screen == Screen::Main && s.session.as_ref().is_some_and(|x| x.user_id == user_id) { return; }
    let Some(session) = s.profiles.session(user_id) else { return };
    crate::playback::stop(s, tx);
    if let Some(v) = s.profiles.current_mut() { v.active = Some(user_id.to_string()); }
    s.profiles.save();
    activate(s, session);
}

/// Switches to `user_id` on `url`, moving servers first when it isn't the one in use. Both steps
/// are the ordinary switch paths, so playback stops and the target server's cache shows at once.
pub fn switch_to_account(s: &mut State, url: &str, user_id: &str, mut tx: Option<&mut Tx>) {
    if s.profiles.current.as_deref() != Some(url) {
        switch_server(s, url, tx.as_deref_mut());
    }
    switch(s, user_id, tx);
}

/// Signs a profile out on a server other than the one in use: its token is revoked and it leaves
/// that server's list, leaving Settings where it was. On the current server this is the ordinary
/// [`sign_out`] path.
pub fn sign_out_on(s: &mut State, url: &str, user_id: &str, tx: Option<&mut Tx>) {
    if s.profiles.current.as_deref() == Some(url) {
        sign_out(s, user_id, tx);
        return;
    }
    let Some(v) = s.profiles.servers.iter().find(|v| v.url == url) else { return };
    if let Some(session) = v.session(user_id) {
        crate::task::spawn("sign-out", move || api::sign_out(&session));
    }
    if let Some(v) = s.profiles.servers.iter_mut().find(|v| v.url == url) {
        v.list.retain(|p| p.user_id != user_id);
        if v.active.as_deref() == Some(user_id) { v.active = None; }
    }
    s.profiles.save();
}

/// Revokes the profile's token on the server and forgets it here. Signing out the active one
/// leads to "Who's watching?" when others remain, else to sign-in.
pub fn sign_out(s: &mut State, user_id: &str, tx: Option<&mut Tx>) {
    s.account = None;
    if let Some(session) = s.profiles.session(user_id) {
        crate::task::spawn("sign-out", move || api::sign_out(&session));
    }
    let name = s.profiles.get(user_id).map(|p| p.name.clone()).unwrap_or_default();
    let was_active = s.session.as_ref().is_some_and(|x| x.user_id == user_id) || s.profiles.active() == Some(user_id);
    let empty = match s.profiles.current_mut() {
        Some(v) => {
            v.list.retain(|p| p.user_id != user_id);
            if was_active { v.active = None; }
            v.list.is_empty()
        }
        None => false,
    };
    s.profiles.save();
    if !was_active { return; }
    crate::playback::stop(s, tx);
    crate::clear(s);
    s.session = None;
    // Signing out from "Who's watching?" must not drop its manage mode: the point of the screen
    // is to sign several profiles out in a row. Manage mode is only meaningless once nobody is
    // left, where the sign-in form takes over; elsewhere the caller's mode is kept (and a
    // palette sign-out, which was never in manage mode, still lands on the switcher).
    if empty {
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
    s.adding_back = None;
    s.error = None;
    s.user_in = TextEdit::new("");
    s.pass_in = TextEdit::new("");
    s.screen = Screen::Login;
}

/// "Add account" from the Settings screen: the ordinary add-profile sign-in, with Cancel coming
/// back to the same Settings section instead of "Who's watching?".
pub fn add_from(s: &mut State, back: crate::settings::Section, tx: Option<&mut Tx>) {
    add(s, tx);
    s.adding_back = Some(back);
}

/// "Add account" under a server on the Accounts page: moves to that server first when needed,
/// then opens the ordinary add-profile sign-in, returning to Settings on Cancel.
pub fn add_on(s: &mut State, url: &str, mut tx: Option<&mut Tx>) {
    if s.profiles.current.as_deref() != Some(url) {
        if !s.profiles.servers.iter().any(|v| v.url == url) { return; }
        switch_server(s, url, tx.as_deref_mut());
    }
    add_from(s, crate::settings::Section::Accounts, tx);
}

/// Cancel on the add-profile sign-in goes back to "Who's watching?" (the only place Add is
/// offered), in whatever mode it was left in — `add` keeps `who_manage`, so no need to guess.
/// From Settings it returns there. Cancelling the sign-in of a server just added returns to
/// Settings > Accounts, on the server that was in use before.
pub fn cancel_add(s: &mut State) {
    s.adding = false;
    s.error = None;
    #[cfg(not(target_os = "ios"))]
    if let Some(section) = s.adding_back.take() {
        crate::settings::reopen(s, section);
        return;
    }
    if s.adding_server {
        s.adding_server = false;
        s.server = s.profiles.current().map(|v| (v.url.clone(), v.name.clone()));
        s.server_in = TextEdit::new(s.profiles.url());
        #[cfg(not(target_os = "ios"))]
        {
            crate::settings::reopen(s, crate::settings::Section::Accounts);
            return;
        }
        #[cfg(target_os = "ios")]
        {
            s.screen = Screen::Servers;
        }
    } else {
        s.screen = Screen::Profiles;
    }
}

// ── The account popover ──────────────────────────────────────────────────────────────

/// The open popover: which row is lit (by the pointer or the arrow keys), none at first.
pub struct Menu { pub lit: Option<usize> }

#[derive(Clone)]
enum Entry { Switch(String), Who, WatchStats, Settings }

/// The menu is just the other profiles, "Manage profiles" and "Settings…". Adding, signing out
/// and refreshing all live elsewhere: adding on the "Who's watching?" screen, signing out in its
/// manage mode, and Refresh in the ⌘K palette.
fn entries(s: &State) -> Vec<Entry> {
    let me = s.session.as_ref().map(|x| x.user_id.clone()).unwrap_or_default();
    let mut out: Vec<Entry> = s.profiles.list().iter().filter(|p| p.user_id != me).map(|p| Entry::Switch(p.user_id.clone())).collect();
    out.push(Entry::Who);
    if crate::labs::enabled(s, crate::labs::Lab::WatchStats) {
        out.push(Entry::WatchStats);
    }
    out.push(Entry::Settings);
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
        Entry::WatchStats => crate::settings::open_on(s, crate::settings::Section::WatchStats, Some(tx)),
        Entry::Settings => crate::settings::open_on(s, crate::settings::Section::Accounts, Some(tx)),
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
    el().key(TRIGGER).role("button").label(format!("Account: {}", p.name)).expanded(open).has_popup(HasPopup::Menu).focusable(true)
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
        // One group of profiles, then a divider and "Manage profiles" / "Settings…" on their own.
        if (i == others && others > 0) || matches!(e, Entry::Settings) { body = body.child(popover::divider(t)); }
        let (label, lead): (String, El) = match e {
            Entry::Switch(id) => {
                let p = s.profiles.get(id).cloned().unwrap();
                (p.name.clone(), avatar(s, ui, &p, 22.0))
            }
            Entry::Who => ("Manage profiles".into(), popover::glyph(&PEOPLE, muted)),
            Entry::WatchStats => ("Watch stats".into(), popover::glyph(&crate::icons::CHART, muted)),
            Entry::Settings => ("Settings…".into(), popover::glyph(&crate::icons::GEAR, muted)),
        };
        let e = e.clone();
        let mut row = popover::option(t, format!("account/row/{i}"), &label, Some(lead), m.lit == Some(i), None,
            move |s: &mut State, tx: &mut Tx| pick(s, e.clone(), tx));
        // The pointer's highlight is the row's own hover fill; this only retires a keyboard
        // choice so the two never show at once.
        if m.lit.is_some() {
            row = row.on_hover_change(move |s: &mut State, inside, tx: &mut Tx| {
                let Some(m) = s.account.as_mut() else { return };
                if inside && m.lit.is_some() {
                    m.lit = None;
                    tx.instant();
                } else {
                    tx.live_only();
                }
            });
        }
        body = body.child(row);
    }

    let mut surface = popover::surface::<State>(&ui.k, t, MENU, "Account", 272.0).focusable(true)
        .on_key(on_key)
        .on_escape(|s: &mut State, tx: &mut Tx| close(s, tx))
        .child(body);
    if let Some(i) = m.lit.filter(|i| *i < list.len()) {
        surface = surface.active_descendant(format!("account/row/{i}"));
    }
    let surface = if ui.reduced {
        surface.anchored_fit(TRIGGER.to_owned(), Side::Bottom, Align::End, 6.0).anchored_round()
    } else {
        popover::place(surface, TRIGGER, Side::Bottom, Align::End, 6.0)
    };
    vec![
        popover::scrim("account/scrim", |s: &mut State, _: &mut Tx| s.account = None),
        surface,
    ]
}

// ── Who's watching? ──────────────────────────────────────────────────────────────────

/// The screen fades and lifts in a few points. No scale: a scale pivots on an anchor, and a
/// keyed node can still carry the one belonging to the element it replaced, which is what made it
/// appear to grow out of a corner. A fade and a straight vertical offset need no anchor.
fn springs() -> SpringPair { SpringPair::new(Spring::new(0.22, 0.0), Spring::new(0.17, 0.0)) }
fn who_transition(ui: &Ui) -> Transition {
    if ui.reduced { Transition::opacity().springs(springs()) }
    else { Transition::opacity().combined(Transition::offset(0.0, 6.0)).springs(springs()) }
}

/// A tile leaving: it fades while sinking 12 pt, and does not scale. Its *parent* must not move
/// either — the grid keeps a fixed width below, so removing a tile never re-centres the row and
/// drags the departing tile sideways (that read as a slide to the bottom-right).
fn tile_exit(ui: &Ui) -> Transition {
    if ui.reduced { Transition::opacity().springs(springs()) }
    else { Transition::opacity().combined(Transition::offset(0.0, 12.0)).springs(springs()) }
}

// ── Dragging tiles into a new order ──────────────────────────────────────────────────

/// A tile's width plus the row's gap: how far a slot is from the next.
const PITCH: f32 = 132.0 + 12.0;
/// Pointer travel (window points) before a press on a tile becomes a reorder instead of a click.
/// Comfortably past Rune's own click slop, so a click on a tile (or its Sign out) stays a click.
const DRAG_SLOP: f32 = 8.0;

// The reorder in flight, if any: the dragged profile's index, the slot it would drop into, and
// the pointer's travel since the press (so the tile can follow the hand). A thread-local because
// it is transient view state of this one screen, rebuilt from nothing each launch.
thread_local! {
    static REORDER: std::cell::Cell<Option<(usize, usize, f32)>> = const { std::cell::Cell::new(None) };
}

fn reordering() -> Option<(usize, usize, f32)> { REORDER.with(|c| c.get()) }

/// Moves the profile at `from` to `to` and writes `profiles.json`, so the dropdown switcher, the
/// palette's Profiles group and the next launch all list it in this order.
fn reorder(s: &mut State, from: usize, to: usize) {
    let Some(v) = s.profiles.current_mut() else { return };
    let n = v.list.len();
    if from == to || from >= n || to >= n { return; }
    let p = v.list.remove(from);
    v.list.insert(to, p);
    s.profiles.save();
}

/// The tile's drag: a press does nothing until the pointer travels `DRAG_SLOP`, then the tile is
/// shown in the slot it would land in (so its neighbours step aside on the layout spring) with
/// the leftover travel as an offset, and the drop writes the new order. Escape or a lost pointer
/// cancels without reordering.
fn drag_tile(s: &mut State, d: &mut Drag, tx: &mut Tx, i: usize, n: usize) {
    let slot = |dx: f32| (i as f32 + (dx / PITCH).round()).clamp(0.0, (n.max(1) - 1) as f32) as usize;
    match d.phase {
        Phase::Down => REORDER.with(|c| c.set(None)),
        Phase::Move if d.dx.abs() >= DRAG_SLOP => {
            REORDER.with(|c| c.set(Some((i, slot(d.dx), d.dx))));
            // The neighbours' moves land on their springs rather than snapping.
            tx.animated();
        }
        Phase::Up => {
            let dragged = REORDER.with(|c| c.replace(None)).is_some();
            if !dragged { return; }
            // The release can be further on than the last coalesced move: take its own travel.
            if !d.cancelled() { reorder(s, i, slot(d.dx)); }
            tx.animated();
        }
        _ => {}
    }
}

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
    let profiles = s.profiles.list();
    let n = profiles.len();
    let drag = reordering();
    // While a tile is being dragged it is drawn *already in the slot it would land in*, so the
    // tiles it passes step aside as the pointer moves; the offset below puts the bit of travel
    // that isn't a whole slot back under the hand.
    let mut order: Vec<usize> = (0..n).collect();
    if let Some((from, to, _)) = drag && from < n && to < n {
        let moved = order.remove(from);
        order.insert(to, moved);
    }
    for &i in &order {
        let p = &profiles[i];
        let id = p.user_id.clone();
        let mut t2 = tile(format!("who/{}", p.user_id), p.name.clone(), avatar(s, ui, p, 96.0))
            .on_press(move |s: &mut State, tx: &mut Tx| {
                // A press that became a drag never switches: the reorder was the gesture.
                if reordering().is_some() { return; }
                switch(s, &id, Some(tx));
            });
        if manage {
            // Only manage mode reorders: on "Who's watching?" as a switcher, a drag does nothing
            // and the tiles are plain buttons.
            t2 = t2.on_drag(move |s: &mut State, d: &mut Drag, tx: &mut Tx| drag_tile(s, d, tx, i, n));
            // Each profile's Sign out under its tile; the tile itself still switches, so the
            // screen is never a dead end.
            let out = p.user_id.clone();
            t2 = t2.child(text("Sign out").key(format!("who/{}/sign-out", p.user_id)).role("button").font(TextStyle::new(12.5, 500.0)).color(ui.danger())
                .on_press(move |s: &mut State, tx: &mut Tx| sign_out(s, &out, Some(tx))));
        }
        if let Some((from, to, dx)) = drag && from == i {
            // Lift the tile off the row (Reduce Motion keeps it flat), and carry it with the hand.
            if !ui.reduced { t2 = t2.scale(1.03).shadow(16.0, 28.0, t.shadow); }
            t2 = t2.offset((from as f32 - to as f32) * PITCH + dx, 0.0);
        }
        grid = grid.child(t2.transition(tile_exit(ui)));
    }
    let plus = el().size(96.0, 96.0).radius(48.0).border(1.5, t.card_border).center()
        .child(rune::icon(&PLUS, 30.0).color(t.text_secondary));
    grid = grid.child(tile("who/add".into(), "Add profile".into(), plus).on_press(|s: &mut State, tx: &mut Tx| add(s, Some(tx))));

    let mut c = col().key("who").gap(28.0).items_center().padding(32.0)
        .child(text("Who's watching?").font(TextStyle::new(28.0, 700.0)).color(t.text))
        .child(crate::servers::trigger(s, ui))
        .child(grid);
    // No edit toggle here: "Manage profiles" in the account menu is the only way in. Back
    // leaves the screen (and manage mode) entirely, so the page is never a trap.
    if s.session.is_some() {
        c = c.child(text("Back").key("who/back").role("link").font(TextStyle::new(12.5, 400.0)).color(t.text_secondary)
            .on_press(|s: &mut State| { s.who_manage = false; s.screen = Screen::Main; }));
    }
    col().key("screen/who").w_full().h_full().center().window_drag()
        .transition(who_transition(ui))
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

pub static PLUS: Icon = Icon { name: "splice-plus", view: 16.0, body: r#"<path d="M8 3V13M3 8H13" stroke="currentColor" stroke-width="1.25" fill="none" stroke-linecap="round"/>"# };
pub static PEOPLE: Icon = Icon { name: "splice-people", view: 16.0, body: r#"<circle cx="6" cy="5.75" r="2.25" stroke="currentColor" stroke-width="1.25" fill="none"/><path d="M1.75 13.25C2.25 11.25 3.75 10.1 6 10.1C8.25 10.1 9.75 11.25 10.25 13.25" stroke="currentColor" stroke-width="1.25" fill="none" stroke-linecap="round"/><path d="M10.5 3.75A2.25 2.25 0 0 1 10.5 8.25M11.75 10.25C13 10.6 13.9 11.6 14.25 13.25" stroke="currentColor" stroke-width="1.25" fill="none" stroke-linecap="round"/>"# };
