//! Server admin settings: gating, cached snapshots and the write paths behind the 13 Server pages.
//!
//! Everything here is only shown when the active profile's cached `/Users/Me` says
//! `Policy.IsAdministrator`. Pages load lazily, keep a per-server/user snapshot on disk so the
//! next visit renders immediately, and revalidate behind it (the same cache-then-revalidate model
//! as the server hints). Edits always GET the fresh server object, change only the one field and
//! POST the whole object back, so other fields are never clobbered.

use crate::api::Session;
use crate::settings;
use crate::switch;
use crate::view::{Ui, SMALL};
use crate::{Screen, State};
use rune::{Align, Color, El, GrowthSpec, HasPopup, Icon, Link, ScrollSpec, Side, Span, Spring, TextEdit, Transition, Tx, col, el, icon, row, text, text_input};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};

// ── Pages ───────────────────────────────────────────────────────────────────────────

#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum AdminPage { Overview, General, Users, Libraries, Playback, Devices, Plugins, Tasks, Networking, ApiKeys, Backups, Logs, LiveTv }

impl AdminPage {
    pub const ALL: [AdminPage; 13] = [
        AdminPage::Overview, AdminPage::General, AdminPage::Users, AdminPage::Libraries,
        AdminPage::Playback, AdminPage::Devices, AdminPage::Plugins, AdminPage::Tasks,
        AdminPage::Networking, AdminPage::ApiKeys, AdminPage::Backups, AdminPage::Logs,
        AdminPage::LiveTv,
    ];

    pub fn key(self) -> &'static str {
        match self {
            AdminPage::Overview => "admin-overview",
            AdminPage::General => "admin-general",
            AdminPage::Users => "admin-users",
            AdminPage::Libraries => "admin-libraries",
            AdminPage::Playback => "admin-playback",
            AdminPage::Devices => "admin-devices",
            AdminPage::Plugins => "admin-plugins",
            AdminPage::Tasks => "admin-tasks",
            AdminPage::Networking => "admin-networking",
            AdminPage::ApiKeys => "admin-api-keys",
            AdminPage::Backups => "admin-backups",
            AdminPage::Logs => "admin-logs",
            AdminPage::LiveTv => "admin-livetv",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            AdminPage::Overview => "Overview",
            AdminPage::General => "General",
            AdminPage::Users => "Users",
            AdminPage::Libraries => "Libraries",
            AdminPage::Playback => "Playback & Transcoding",
            AdminPage::Devices => "Devices & Activity",
            AdminPage::Plugins => "Plugins",
            AdminPage::Tasks => "Scheduled Tasks",
            AdminPage::Networking => "Networking",
            AdminPage::ApiKeys => "API Keys",
            AdminPage::Backups => "Backups",
            AdminPage::Logs => "Logs",
            AdminPage::LiveTv => "Live TV & DVR",
        }
    }

    pub fn subtitle(self) -> &'static str {
        match self {
            AdminPage::Overview => "Server status, sessions, running tasks and controls.",
            AdminPage::General => "Server identity, paths, Quick Connect, performance and branding.",
            AdminPage::Users => "People on this server, their access, limits and passwords.",
            AdminPage::Libraries => "Libraries, display, metadata and NFO options.",
            AdminPage::Playback => "Transcoding, resume behaviour, streaming and trickplay.",
            AdminPage::Devices => "Devices that have connected and the server activity log.",
            AdminPage::Plugins => "Installed plugins, the catalogue and repositories.",
            AdminPage::Tasks => "Scheduled tasks, their triggers and run state.",
            AdminPage::Networking => "Ports, HTTPS, base URL, proxies and remote access.",
            AdminPage::ApiKeys => "Keys apps use to reach this server.",
            AdminPage::Backups => "Server backups and restore.",
            AdminPage::Logs => "Server log files and slow-response warnings.",
            AdminPage::LiveTv => "Tuners, guide providers, recordings and post-processing.",
        }
    }

    pub fn keywords(self) -> &'static str {
        match self {
            AdminPage::Overview => "server admin overview status version sessions running tasks activity drives restart shutdown count items",
            AdminPage::General => "server admin general identity name language cache metadata paths quick connect fanout image encoding branding css disclaimer splash",
            AdminPage::Users => "server admin users people accounts profile access parental control password delete add administrator",
            AdminPage::Libraries => "server admin libraries media folders display metadata nfo scan refresh remove options",
            AdminPage::Playback => "server admin playback transcoding resume streaming trickplay hardware acceleration codec hevc av1 crf tonemapping",
            AdminPage::Devices => "server admin devices activity log sessions delete device custom name",
            AdminPage::Plugins => "server admin plugins catalog catalogue packages repositories install uninstall enable disable",
            AdminPage::Tasks => "server admin scheduled tasks triggers run stop interval daily weekly startup",
            AdminPage::Networking => "server admin networking ports https http base url proxy proxies remote access ipv4 ipv6 upnp discovery certificate",
            AdminPage::ApiKeys => "server admin api keys tokens create revoke",
            AdminPage::Backups => "server admin backups create restore database metadata subtitles trickplay",
            AdminPage::Logs => "server admin logs files viewer slow response warning retention",
            AdminPage::LiveTv => "server admin live tv dvr tuners providers guide recordings",
        }
    }

    pub fn icon(self) -> &'static Icon {
        match self {
            AdminPage::Overview => &crate::icons::SERVER,
            AdminPage::General => &crate::icons::SLIDERS,
            AdminPage::Users => &crate::icons::USER,
            AdminPage::Libraries => &crate::icons::FILM,
            AdminPage::Playback => &crate::icons::PLAY_OUTLINE,
            AdminPage::Devices => &crate::icons::TV,
            AdminPage::Plugins => &crate::icons::SPARKLES,
            AdminPage::Tasks => &crate::icons::REFRESH,
            AdminPage::Networking => &crate::icons::LINK,
            AdminPage::ApiKeys => &crate::icons::WRENCH,
            AdminPage::Backups => &crate::icons::STORAGE,
            AdminPage::Logs => &crate::icons::INFO,
            AdminPage::LiveTv => &crate::icons::TV,
        }
    }

    pub(crate) fn loader_key(self) -> &'static str { self.key() }
}

// ── Cache & state ───────────────────────────────────────────────────────────────────

#[derive(Clone, Serialize, Deserialize)]
struct Snapshot { at: i64, value: Value }

#[derive(Clone, Copy, Default, Serialize, Deserialize)]
struct Hint { #[serde(default)] value: Option<bool>, #[serde(default)] at: i64 }

#[derive(Clone, Default, Serialize, Deserialize)]
struct CacheFile {
    #[serde(default)]
    snapshots: HashMap<String, Snapshot>,
    #[serde(default)]
    admins: HashMap<String, Hint>,
    #[serde(default)]
    live_tv: HashMap<String, Hint>,
    /// Last server-reported `HasPendingRestart`, per server URL, so the top-of-page restart
    /// notice renders on the first frame when a page opens and revalidates behind it.
    #[serde(default)]
    pending_restart: HashMap<String, Hint>,
}

const CACHE_FILE: &str = "admin-cache.json";

pub struct LogView { pub lines: Vec<String>, pub error: Option<String> }

#[derive(Clone, Debug)]
pub enum ConfirmTarget {
    RestartServer,
    ShutdownServer,
    DeleteUser { id: String, name: String },
    DeleteLibrary { name: String },
    DeleteDevice { id: String, name: String },
    DeleteAllDevices,
    RevokeApiKey { key: String, app: String },
    UninstallPlugin { id: String, version: String, name: String },
    RestoreBackup { archive: String, date: String },
    CancelTask { id: String, name: String },
    RemoveTrigger { task: String, index: usize, name: String },
    RemoveSchedule { user: String, index: usize },
    RemoveRepository { url: String, name: String },
    RemoveSplash,
    DeleteTuner { id: String, name: String },
    DeleteListingProvider { id: String, name: String },
}

pub struct Admin {
    loaded: bool,
    cache: CacheFile,
    pub key: String,
    pub is_admin: Option<bool>,
    pub live_tv: Option<bool>,
    identity_fresh: bool,
    fresh: HashSet<String>,
    pub errors: HashMap<String, String>,
    pub busy: HashSet<String>,
    inputs: HashMap<String, TextEdit>,
    /// Inputs changed in a form and not yet saved or cancelled; a web update waits for these.
    dirty: HashSet<String>,
    empty_input: TextEdit,
    /// Generic selected tab per page (`page.key()` -> index).
    pub tabs: HashMap<String, usize>,
    /// The side the last tab switch came from (`page.key()` -> +1 later, -1 earlier), so the
    /// incoming sub-page slides in from the newly picked tab's side.
    tab_dirs: HashMap<String, f32>,
    pub users_detail: Option<String>,
    pub user_tab: usize,
    /// The side the last user-detail tab switch came from (+1 later, -1 earlier).
    user_tab_dir: f32,
    pub user_prefs: bool,
    pub library_detail: Option<String>,
    pub task_detail: Option<String>,
    pub log_open: Option<String>,
    pub log_page: usize,
    pub log_data: HashMap<String, LogView>,
    log_fresh: HashSet<String>,
    pub confirm: Option<ConfirmTarget>,
    pub revealed: Option<(String, String)>,
    pub activity_severity: Option<String>,
    pub activity_page: usize,
    pub adding_user: bool,
    pub adding_key: bool,
    pub adding_repo: bool,
    pub adding_tuner: bool,
    pub adding_provider: bool,
    pub backup_opts: HashMap<String, bool>,
    pub backup_info: Option<String>,
    pub logs_list_page: usize,
    pub creating_backup: bool,
    pub session_msg: Option<String>,
    pub status: Option<String>,
    pub restarting: Option<String>,
    pub last_page: Option<AdminPage>,
}

impl Default for Admin {
    fn default() -> Self {
        Admin {
            loaded: false, cache: CacheFile::default(), key: String::new(), is_admin: None, live_tv: None,
            identity_fresh: false, fresh: HashSet::new(), errors: HashMap::new(), busy: HashSet::new(),
            inputs: HashMap::new(), dirty: HashSet::new(), empty_input: TextEdit::new(""), tabs: HashMap::new(),
            tab_dirs: HashMap::new(), users_detail: None, user_tab: 0, user_tab_dir: 1.0,
            user_prefs: false, library_detail: None, task_detail: None,
            log_open: None, log_page: 0, log_data: HashMap::new(), log_fresh: HashSet::new(),
            confirm: None, revealed: None, activity_severity: None, activity_page: 0,
            adding_user: false, adding_key: false, adding_repo: false, adding_tuner: false, adding_provider: false,
            backup_opts: HashMap::new(), backup_info: None, logs_list_page: 0,
            creating_backup: false, session_msg: None, status: None, restarting: None, last_page: None,
        }
    }
}

impl Admin {
    pub fn input(&self, key: &str) -> &TextEdit {
        self.inputs.get(key).unwrap_or(&self.empty_input)
    }

    pub fn input_mut(&mut self, key: &str) -> &mut TextEdit {
        self.dirty.insert(key.to_string());
        self.inputs.entry(key.to_string()).or_insert_with(|| TextEdit::new(""))
    }

    pub fn seed_input(&mut self, key: &str, value: &str) {
        if !self.inputs.contains_key(key) {
            self.inputs.insert(key.to_string(), TextEdit::new(value));
            self.dirty.remove(key);
        }
    }

    pub fn set_input(&mut self, key: &str, value: &str) {
        self.inputs.insert(key.to_string(), TextEdit::new(value));
        self.dirty.remove(key);
    }

    pub fn clear_form(&mut self, key: &str) {
        self.inputs.insert(key.to_string(), TextEdit::new(""));
        self.dirty.remove(key);
    }

    /// Whether any form field has input not yet saved or cancelled. The plugin search box filters
    /// a list rather than holding form data, so it does not block an update.
    pub fn has_dirty_input(&self) -> bool {
        self.dirty.iter().any(|key| key != "plugin-search")
    }

    pub fn tab(&self, page: AdminPage) -> usize { *self.tabs.get(page.key()).unwrap_or(&0) }

    pub fn set_tab(&mut self, page: AdminPage, tab: usize) {
        let old = self.tab(page);
        if tab != old {
            self.tab_dirs.insert(page.key().to_string(), if tab > old { 1.0 } else { -1.0 });
        }
        self.tabs.insert(page.key().to_string(), tab);
    }

    /// The side the last switch on `page` came from: +1 for a later tab, -1 for an earlier one.
    pub fn tab_dir(&self, page: AdminPage) -> f32 { *self.tab_dirs.get(page.key()).unwrap_or(&1.0) }

    pub fn set_user_tab(&mut self, tab: usize) {
        if tab != self.user_tab {
            self.user_tab_dir = if tab > self.user_tab { 1.0 } else { -1.0 };
        }
        self.user_tab = tab;
    }

    pub fn user_tab_dir(&self) -> f32 { self.user_tab_dir }

    pub fn error(&self, key: &str) -> Option<&str> { self.errors.get(key).map(String::as_str) }
}

fn now() -> i64 {
    #[cfg(target_arch = "wasm32")]
    { (js_sys::Date::now() / 1000.0) as i64 }
    #[cfg(not(target_arch = "wasm32"))]
    { std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0) }
}

fn token_key(s: &State) -> String {
    s.session.as_ref().map(settings::hint_key).unwrap_or_default()
}

fn snap_key(s: &State, name: &str) -> Option<String> {
    let k = token_key(s);
    if k.is_empty() { None } else { Some(format!("{k}|{name}")) }
}

fn ensure_loaded(s: &mut State) {
    if s.admin.loaded { return; }
    s.admin.loaded = true;
    if let Some(bytes) = crate::store::read(CACHE_FILE)
        && let Ok(c) = serde_json::from_slice(&bytes)
    {
        s.admin.cache = c;
    }
}

fn persist(s: &State) {
    if let Ok(bytes) = serde_json::to_vec(&s.admin.cache) {
        crate::store::write(CACHE_FILE, &bytes);
    }
}

pub fn snapshot<'a>(s: &'a State, name: &str) -> Option<&'a Value> {
    let key = snap_key(s, name)?;
    s.admin.cache.snapshots.get(&key).map(|x| &x.value)
}

fn put_snapshot(s: &mut State, name: &str, value: Value) {
    let Some(key) = snap_key(s, name) else { return };
    s.admin.cache.snapshots.insert(key, Snapshot { at: now(), value });
    persist(s);
}

pub fn put_snapshot_pub(s: &mut State, name: &str, value: Value) { put_snapshot(s, name, value); }

pub static NULL: Value = Value::Null;

pub fn root<'a>(v: &'a Value, name: &str) -> &'a Value {
    v.get(name).unwrap_or(&NULL)
}

pub fn page_root<'a>(s: &'a State, page: AdminPage, root_name: &str) -> &'a Value {
    snapshot(s, page.loader_key()).map(|v| root(v, root_name)).unwrap_or(&NULL)
}

// ── HTTP helpers ────────────────────────────────────────────────────────────────────

#[derive(Clone, Debug)]
pub struct AdminError { pub status: Option<u16>, pub message: String }

impl AdminError {
    fn transport(message: String) -> Self { AdminError { status: None, message } }
    pub fn status(code: u16) -> Self { AdminError { status: Some(code), message: format!("The server answered {code}.") } }
}

pub fn friendly(e: &AdminError) -> String {
    match e.status {
        Some(401) => "Your session expired. Sign in again to continue.".into(),
        Some(403) => "This account doesn't have permission to do that.".into(),
        Some(404) => "The server couldn't find that.".into(),
        Some(400) => "The server didn't accept that value.".into(),
        Some(409) => "That conflicts with something else on the server.".into(),
        Some(code) => format!("The server answered {code}. Try again in a moment."),
        None => "Couldn't reach the server. Check that it's running and try again.".into(),
    }
}

fn map_http(e: crate::http::Error) -> AdminError {
    match e {
        crate::http::Error::Status(code) => AdminError::status(code),
        crate::http::Error::Transport(t) => AdminError::transport(t),
        #[cfg(target_arch = "wasm32")]
        crate::http::Error::Timeout(_) => AdminError::transport("timeout".into()),
    }
}

fn request(session: &Session, method: &str, path: &str, body: Option<&Value>) -> Result<crate::http::Response, AdminError> {
    let req = crate::http::request(method, &format!("{}{path}", session.server))
        .set("Authorization", &crate::api::auth(&session.device_id, session.token.as_deref()));
    match body {
        Some(b) => req.send_json(b),
        None => req.call(),
    }.map_err(map_http)
}

pub fn get(session: &Session, path: &str) -> Result<Value, AdminError> {
    let resp = request(session, "GET", path, None)?;
    let bytes = resp.into_bytes().map_err(AdminError::transport)?;
    if bytes.is_empty() { return Ok(Value::Null); }
    serde_json::from_slice(&bytes).map_err(|e| AdminError::transport(format!("bad json: {e}").into()))
}

pub fn get_text(session: &Session, path: &str) -> Result<String, AdminError> {
    let resp = request(session, "GET", path, None)?;
    let bytes = resp.into_bytes().map_err(AdminError::transport)?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

pub fn send(session: &Session, method: &str, path: &str, body: Option<&Value>) -> Result<Value, AdminError> {
    let resp = request(session, method, path, body)?;
    let bytes = resp.into_bytes().map_err(AdminError::transport)?;
    if bytes.is_empty() { return Ok(Value::Null); }
    Ok(serde_json::from_slice(&bytes).unwrap_or(Value::Null))
}

fn get_opt(session: &Session, path: &str) -> Value {
    get(session, path).unwrap_or(Value::Null)
}

pub fn urlencode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(b as char),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

fn task<T: Send + 'static>(
    s: &mut State,
    name: &'static str,
    work: impl FnOnce(&Session) -> T + Send + 'static,
    done: impl FnOnce(&mut State, Option<&mut Tx>, T) + Send + 'static,
) {
    let Some(session) = s.session.clone() else { return };
    let generation = s.generation;
    if let (Some(h), false) = (s.handle.clone(), s.sync) {
        crate::task::spawn(name, move || {
            let r = work(&session);
            let _ = h.update(move |s, mut tx| {
                if s.generation == generation {
                    done(s, Some(&mut tx), r);
                    tx.animated();
                }
            });
        });
    } else if s.sync {
        let r = work(&session);
        done(s, None, r);
    } else {
        crate::task::spawn(name, move || { let _ = work(&session); });
    }
}

/// Runs a server write in the background with a shared busy/error slot per row.
pub fn mutate<F, D>(s: &mut State, busy_key: &str, error_key: &str, work: F, done: D) -> bool
where
    F: FnOnce(&Session) -> Result<Value, AdminError> + Send + 'static,
    D: FnOnce(&mut State, Result<Value, AdminError>) + Send + 'static,
{
    if s.admin.busy.contains(busy_key) { return false; }
    if s.session.is_none() { return false; }
    s.admin.busy.insert(busy_key.to_string());
    s.admin.errors.remove(error_key);
    let busy = busy_key.to_string();
    let err_key = error_key.to_string();
    task(s, "admin-action", work, move |s, _tx, r| {
        s.admin.busy.remove(&busy);
        match &r {
            Ok(_) => { s.admin.errors.remove(&err_key); }
            Err(e) => { s.admin.errors.insert(err_key.clone(), friendly(e)); }
        }
        done(s, r);
    });
    true
}

// ── Gating ──────────────────────────────────────────────────────────────────────────

pub fn lab_on(s: &State) -> bool { crate::labs::enabled(s, crate::labs::Lab::ServerAdmin) }

pub fn is_admin(s: &State) -> bool { s.admin.is_admin == Some(true) }

pub fn is_allowed(s: &State) -> bool { is_admin(s) && lab_on(s) }

pub fn allowed(s: &State, page: AdminPage) -> bool {
    is_allowed(s) && (page != AdminPage::LiveTv || s.admin.live_tv == Some(true))
}

fn sync_current(s: &mut State) {
    let key = token_key(s);
    if s.admin.key == key { return; }
    s.admin.is_admin = s.admin.cache.admins.get(&key).and_then(|h| h.value);
    s.admin.live_tv = s.admin.cache.live_tv.get(&key).and_then(|h| h.value);
    s.admin.key = key;
    s.admin.errors.clear();
    s.admin.busy.clear();
    s.admin.fresh.clear();
    s.admin.users_detail = None;
    s.admin.user_prefs = false;
    s.admin.library_detail = None;
    s.admin.task_detail = None;
    s.admin.log_open = None;
    s.admin.log_data.clear();
    s.admin.confirm = None;
    s.admin.revealed = None;
    s.admin.adding_user = false;
    s.admin.adding_key = false;
    s.admin.adding_repo = false;
    s.admin.adding_tuner = false;
    s.admin.adding_provider = false;
    s.admin.backup_info = None;
    s.admin.logs_list_page = 0;
    s.admin.creating_backup = false;
    s.admin.session_msg = None;
    s.admin.status = None;
    s.admin.restarting = None;
    s.admin.last_page = None;
}

fn live_tv_configured(info: &Value, cfg: &Value) -> bool {
    let enabled = info["IsEnabled"].as_bool().unwrap_or(false);
    let tuners = info["Services"].as_array().is_some_and(|services| services.iter().any(|s| {
        s["Tuners"].as_array().is_some_and(|t| !t.is_empty())
    }));
    let hosts = cfg["TunerHosts"].as_array().is_some_and(|a| !a.is_empty());
    let providers = cfg["ListingProviders"].as_array().is_some_and(|a| !a.is_empty());
    enabled && (tuners || hosts || providers)
}

fn fallback_if_hidden(s: &mut State) {
    #[cfg(not(target_os = "ios"))]
    if s.screen == Screen::Settings {
        if let settings::Section::Admin(p) = s.settings.section {
            if !allowed(s, p) {
                s.settings.section = settings::Section::Profile;
                s.settings.query = TextEdit::new("");
                s.admin.confirm = None;
                s.admin.users_detail = None;
                s.admin.library_detail = None;
                s.admin.task_detail = None;
                s.admin.log_open = None;
                s.admin.backup_info = None;
                s.admin.status = None;
                s.admin.restarting = None;
            }
        }
    }

    if !lab_on(s) {
        s.admin.confirm = None;
        s.admin.backup_info = None;
        s.admin.status = None;
        s.admin.restarting = None;
    }
}

/// Re-reads `/Users/Me` (and Live TV availability when admin) behind the cached answer.
pub fn refresh_identity(s: &mut State) {
    ensure_loaded(s);
    sync_current(s);
    // Admin metadata actions don't require the Server administration lab, so the identity
    // check runs whenever a profile is active; the lab only decides whether admin pages show.
    if s.session.is_none() || s.admin.identity_fresh { return; }
    s.admin.identity_fresh = true;
    let key = s.admin.key.clone();
    let live_tv_lab = lab_on(s);
    task(s, "admin-identity", move |session| {
        let admin = match get(session, "/Users/Me") {
            Ok(v) => {
                let is_admin = v.get("Policy").and_then(|p| p.get("IsAdministrator")).and_then(Value::as_bool).unwrap_or(false);
                Some((true, is_admin))
            }
            Err(e) if matches!(e.status, Some(401 | 403)) => Some((true, false)),
            Err(_) => None,
        };
        let live = if !live_tv_lab {
            None
        } else if admin.is_some_and(|(_, a)| a) {
            let info = get(session, "/LiveTv/Info").ok();
            let cfg = get(session, "/System/Configuration/livetv").ok();
            match (info, cfg) {
                (Some(i), Some(c)) => Some(live_tv_configured(&i, &c)),
                (Some(i), None) => Some(live_tv_configured(&i, &json!({}))),
                _ => None,
            }
        } else { Some(false) };
        (key, admin, live)
    }, |s, tx, (key, admin, live)| {
        s.admin.identity_fresh = false;
        let mut changed = false;
        if let Some((ok, is_admin)) = admin {
            if ok {
                s.admin.cache.admins.insert(key.clone(), Hint { value: Some(is_admin), at: now() });
            }
            if let Some(l) = live {
                s.admin.cache.live_tv.insert(key.clone(), Hint { value: Some(l), at: now() });
            }
            persist(s);
        }
        if s.admin.key == key {
            if let Some((_, is_admin)) = admin {
                if s.admin.is_admin != Some(is_admin) { s.admin.is_admin = Some(is_admin); changed = true; }
            }
            if let Some(l) = live {
                if s.admin.live_tv != Some(l) { s.admin.live_tv = Some(l); changed = true; }
            }
            if changed {
                fallback_if_hidden(s);
                if let Some(tx) = tx { tx.animated(); }
            }
        }
    });
}

pub fn on_settings_open(s: &mut State) {
    ensure_loaded(s);
    refresh_identity(s);
    fallback_if_hidden(s);
}

pub fn on_profile_changed(s: &mut State) {
    ensure_loaded(s);
    sync_current(s);
    fallback_if_hidden(s);
    refresh_identity(s);
}

/// Turning the Server administration lab off hides every admin page and clears its transient
/// state; turning it back on rechecks identity and availability.
pub fn on_lab_changed(s: &mut State) {
    if lab_on(s) { refresh_identity(s); return; }
    s.admin.confirm = None;
    s.admin.backup_info = None;
    s.admin.status = None;
    s.admin.restarting = None;
    s.admin.users_detail = None;
    s.admin.user_prefs = false;
    s.admin.library_detail = None;
    s.admin.task_detail = None;
    s.admin.log_open = None;
    fallback_if_hidden(s);
}

pub fn on_close(s: &mut State) {
    s.admin.confirm = None;
    s.admin.status = None;
}

// ── Page loading ────────────────────────────────────────────────────────────────────

fn load_page(session: &Session, page: AdminPage) -> Result<Value, AdminError> {
    match page {
        AdminPage::Overview => Ok(json!({
            "counts": get_opt(session, "/Items/Counts"),
            "tasks": get_opt(session, "/ScheduledTasks"),
            "sessions": get_opt(session, "/Sessions"),
            "activity": get_opt(session, "/System/ActivityLog/Entries?startIndex=0&limit=8"),
            "drives": get_opt(session, "/Environment/Drives"),
            "storage": get_opt(session, "/System/Info/Storage"),
        })),
        AdminPage::General => Ok(json!({
            "config": get(session, "/System/Configuration")?,
            "branding": get_opt(session, "/Branding/Configuration"),
            "loc": get_opt(session, "/Localization/Options"),
        })),
        AdminPage::Users => Ok(json!({
            "users": get(session, "/Users")?,
            "providers": get_opt(session, "/Auth/Providers"),
            "reset_providers": get_opt(session, "/Auth/PasswordResetProviders"),
            "folders": get_opt(session, "/Library/MediaFolders"),
            "virtual_folders": get_opt(session, "/Library/VirtualFolders"),
            "channels": get_opt(session, "/Channels"),
            "devices": get_opt(session, "/Devices"),
            "ratings": get_opt(session, "/Localization/ParentalRatings"),
            "loc": get_opt(session, "/Localization/Options"),
            "countries": get_opt(session, "/Localization/Countries"),
        })),
        AdminPage::Libraries => Ok(json!({
            "folders": get(session, "/Library/VirtualFolders")?,
            "config": get_opt(session, "/System/Configuration"),
            "metadata": get_opt(session, "/System/Configuration/metadata"),
            "xbmc": get_opt(session, "/System/Configuration/xbmcmetadata"),
            "loc": get_opt(session, "/Localization/Options"),
            "countries": get_opt(session, "/Localization/Countries"),
            "users": get_opt(session, "/Users"),
        })),
        AdminPage::Playback => Ok(json!({
            "config": get_opt(session, "/System/Configuration"),
            "encoding": get(session, "/System/Configuration/encoding")?,
        })),
        AdminPage::Devices => Ok(json!({
            "devices": get(session, "/Devices")?,
            "activity": get_opt(session, "/System/ActivityLog/Entries?startIndex=0&limit=50"),
            "folders": get_opt(session, "/Library/MediaFolders"),
            "virtual_folders": get_opt(session, "/Library/VirtualFolders"),
            "users": get_opt(session, "/Users"),
        })),
        AdminPage::Plugins => Ok(json!({
            "installed": get(session, "/Plugins")?,
            "packages": get_opt(session, "/Packages"),
            "repos": get_opt(session, "/Repositories"),
        })),
        AdminPage::Tasks => Ok(json!({
            "tasks": get(session, "/ScheduledTasks")?,
        })),
        AdminPage::Networking => Ok(json!({
            "network": get(session, "/System/Configuration/network")?,
        })),
        AdminPage::ApiKeys => Ok(json!({
            "keys": get(session, "/Auth/Keys")?,
        })),
        AdminPage::Backups => Ok(json!({
            "backups": get(session, "/Backup")?,
        })),
        AdminPage::Logs => Ok(json!({
            "logs": get(session, "/System/Logs")?,
            "config": get_opt(session, "/System/Configuration"),
        })),
        AdminPage::LiveTv => Ok(json!({
            "info": get_opt(session, "/LiveTv/Info"),
            "config": get(session, "/System/Configuration/livetv")?,
            "tuner_types": get_opt(session, "/LiveTv/TunerHosts/Types"),
            "listing_default": get_opt(session, "/LiveTv/ListingProviders/Default"),
            "folders": get_opt(session, "/Library/MediaFolders"),
        })),
    }
}

fn load_named(session: &Session, name: &str) -> Result<Value, AdminError> {
    if let Some(id) = name.strip_prefix("system") { let _ = id; }
    if name == "system" {
        return get(session, "/System/Info");
    }
    if let Some(id) = name.strip_prefix("user|") {
        return get(session, &format!("/Users/{}", urlencode(id)));
    }
    Err(AdminError::transport("unknown snapshot".into()))
}

fn ensure_named(s: &mut State, name: &'static str, loader: fn(&Session, &str) -> Result<Value, AdminError>) {
    if !lab_on(s) { return; }
    let Some(key) = snap_key(s, name) else { return };
    if s.admin.fresh.contains(&key) { return; }
    if s.session.is_none() { return; }
    s.admin.fresh.insert(key.clone());
    let name_owned = name.to_string();
    let key2 = key.clone();
    let is_system = name == "system";
    task(s, "admin-load", move |session| loader(session, &name_owned), move |s, tx, r| {
        s.admin.fresh.remove(&key2);
        if s.admin.key.is_empty() { return; }
        let prefix = format!("{}|", s.admin.key);
        let is_current = key2.starts_with(&prefix);
        match r {
            Ok(v) => {
                if is_system
                    && let Some(pending) = v.get("HasPendingRestart").and_then(Value::as_bool)
                    && let Some(server) = s.session.as_ref().map(|x| x.server.clone())
                {
                    s.admin.cache.pending_restart.insert(server, Hint { value: Some(pending), at: now() });
                }
                s.admin.cache.snapshots.insert(key2.clone(), Snapshot { at: now(), value: v });
                persist(s);
                s.admin.errors.remove(&key2);
                if is_current && lab_on(s) {
                    if let Some(page) = s.admin.last_page { prepare_inputs(s, page); }
                    if let Some(tx) = tx { tx.animated(); }
                }
            }
            Err(e) => {
                s.admin.errors.insert(key2.clone(), friendly(&e));
                if is_current { if let Some(tx) = tx { tx.animated(); } }
            }
        }
    });
}

fn ensure_page(s: &mut State, page: AdminPage) {
    if !lab_on(s) { return; }
    let Some(key) = snap_key(s, page.loader_key()) else { return };
    if s.admin.fresh.contains(&key) { return; }
    s.admin.fresh.insert(key.clone());
    let key2 = key.clone();
    task(s, "admin-page", move |session| load_page(session, page), move |s, tx, r| {
        s.admin.fresh.remove(&key2);
        if s.admin.key.is_empty() { return; }
        let is_current = key2.starts_with(&format!("{}|", s.admin.key));
        match r {
            Ok(v) => {
                s.admin.cache.snapshots.insert(key2.clone(), Snapshot { at: now(), value: v });
                persist(s);
                s.admin.errors.remove(&key2);
                if is_current && lab_on(s) {
                    if let Some(p) = s.admin.last_page { prepare_inputs(s, p); }
                    if let Some(tx) = tx { tx.animated(); }
                }
            }
            Err(e) => {
                s.admin.errors.insert(key2.clone(), friendly(&e));
                if is_current { if let Some(tx) = tx { tx.animated(); } }
            }
        }
    });
}

pub fn ensure_system(s: &mut State) {
    ensure_named(s, "system", |session, _| get(session, "/System/Info"));
}

fn ensure_user(s: &mut State, user_id: &str) {
    let name: &'static str = Box::leak(format!("user|{user_id}").into_boxed_str());
    ensure_named(s, name, |session, n| {
        let id = n.strip_prefix("user|").unwrap_or("");
        get(session, &format!("/Users/{}", urlencode(id)))
    });
}

pub fn ensure_user_public(s: &mut State, user_id: &str) { ensure_user(s, user_id); }

pub fn ensure_task(s: &mut State, task_id: &str) {
    let name: &'static str = Box::leak(format!("task|{task_id}").into_boxed_str());
    ensure_named(s, name, |session, n| {
        let id = n.strip_prefix("task|").unwrap_or("");
        get(session, &format!("/ScheduledTasks/{}", urlencode(id)))
    });
}

pub fn prepare_public(s: &mut State, page: AdminPage) { prepare_inputs(s, page); }

pub fn ensure_page_reload(s: &mut State, page: AdminPage) {
    if let Some(key) = snap_key(s, page.loader_key()) { s.admin.fresh.remove(&key); }
    if page == AdminPage::Overview || page == AdminPage::Users || page == AdminPage::Libraries || page == AdminPage::Playback || page == AdminPage::Devices || page == AdminPage::Plugins || page == AdminPage::Tasks || page == AdminPage::Networking || page == AdminPage::ApiKeys || page == AdminPage::Backups || page == AdminPage::Logs || page == AdminPage::LiveTv {
        ensure_page(s, page);
    }
}

pub fn open_page(s: &mut State, page: AdminPage) {
    ensure_loaded(s);
    sync_current(s);
    if !allowed(s, page) { return; }
    if s.admin.last_page != Some(page) {
        s.admin.last_page = Some(page);
        s.admin.confirm = None;
        s.admin.revealed = None;
        s.admin.status = None;
        s.admin.session_msg = None;
        s.admin.task_detail = None;
        if page == AdminPage::Users { s.admin.users_detail = None; s.admin.user_prefs = false; }
        if page == AdminPage::Libraries { s.admin.library_detail = None; }
        if page == AdminPage::Logs { s.admin.log_open = None; }
    }
    // Revalidate the restart status with the page so a server-side pending restart change is
    // picked up quietly; the cached answer already rendered on the first frame.
    if let Some(key) = snap_key(s, "system") { s.admin.fresh.remove(&key); }
    ensure_system(s);
    ensure_page(s, page);
    if page == AdminPage::Users {
        if s.admin.user_prefs {
            if let Some(id) = s.admin.users_detail.clone() { ensure_user(s, &id); }
        } else if let Some(id) = s.admin.users_detail.clone() {
            ensure_user(s, &id);
        }
    }
    prepare_inputs(s, page);
}

fn prepare_inputs(s: &mut State, page: AdminPage) {
    match page {
        AdminPage::LiveTv => {
            let cfg = page_root(s, page, "config").clone();
            let info = page_root(s, page, "info").clone();
            let _ = info;
            if cfg.is_object() {
                seed_num(&mut s.admin, "livetv-guide-days", jnum(&cfg, "GuideDays"));
                seed_num(&mut s.admin, "livetv-pre-padding", jnum(&cfg, "PrePaddingSeconds"));
                seed_num(&mut s.admin, "livetv-post-padding", jnum(&cfg, "PostPaddingSeconds"));
                s.admin.seed_input("livetv-post-args", &jstr(&cfg, "RecordingPostProcessorArguments"));
            }
            let types = page_root(s, page, "tuner_types").clone();
            if let Some(first) = types.as_array().and_then(|a| a.first()) {
                let id = { let i = jstr(first, "Id"); if i.is_empty() { jstr(first, "Name") } else { i } };
                s.admin.seed_input("livetv-tuner-type", &id);
            }
        }
        AdminPage::Tasks => {
            s.admin.seed_input("trigger-type", "Interval");
            s.admin.seed_input("trigger-day", "Monday");
        }
        AdminPage::Backups => {
            for (key, default_on) in [("Database", true), ("Metadata", true), ("Subtitles", false), ("Trickplay", false)] {
                s.admin.backup_opts.entry(key.to_string()).or_insert(default_on);
            }
        }
        AdminPage::General => {
            let cfg = page_root(s, page, "config").clone();
            let b = page_root(s, page, "branding").clone();
            if cfg.is_object() {
                let name = jstr(&cfg, "ServerName");
                s.admin.seed_input("general-server-name", &name);
                seed_num(&mut s.admin, "general-fanout", jnum(&cfg, "LibraryScanFanoutConcurrency"));
                seed_num(&mut s.admin, "general-image-limit", jnum(&cfg, "ParallelImageEncodingLimit"));
            }
            if b.is_object() {
                s.admin.seed_input("general-css", &jstr(&b, "CustomCss"));
                s.admin.seed_input("general-disclaimer", &jstr(&b, "LoginDisclaimer"));
            }
        }
        AdminPage::Users => {
            if let Some(id) = s.admin.users_detail.clone() {
                seed_user_inputs(s, &id);
            }
        }
        AdminPage::Logs => {
            let cfg = page_root(s, page, "config").clone();
            if cfg.is_object() {
                seed_num(&mut s.admin, "logs-threshold", jnum(&cfg, "SlowResponseThresholdMs"));
                seed_num(&mut s.admin, "logs-log-retention", jnum(&cfg, "LogFileRetentionDays"));
                seed_num(&mut s.admin, "logs-activity-retention", jnum(&cfg, "ActivityLogRetentionDays"));
            }
        }
        AdminPage::Networking => {
            let net = page_root(s, page, "network").clone();
            if net.is_object() {
                for (key, field) in [
                    ("net-cert-path", "CertificatePath"), ("net-cert-password", "CertificatePassword"),
                    ("net-base-url", "BaseUrl"), ("net-internal-http", "InternalHttpPort"),
                    ("net-internal-https", "InternalHttpsPort"), ("net-public-http", "PublicHttpPort"),
                    ("net-public-https", "PublicHttpsPort"),
                ] {
                    let v = match field {
                        "CertificatePath" | "CertificatePassword" | "BaseUrl" => jstr(&net, field),
                        _ => jnum(&net, field).to_string(),
                    };
                    s.admin.seed_input(key, &v);
                }
            }
        }
        AdminPage::Playback => {
            let cfg = page_root(s, page, "config").clone();
            let enc = page_root(s, page, "encoding").clone();
            let tp = cfg.get("TrickplayOptions").cloned().unwrap_or(Value::Null);
            for (key, v) in [
                ("playback-h264-crf", jnum(&enc, "H264Crf")),
                ("playback-h265-crf", jnum(&enc, "H265Crf")),
                ("playback-threads", jnum(&enc, "EncodingThreadCount")),
                ("playback-muxing", jnum(&enc, "MaxMuxingQueueSize")),
                ("playback-downmix-boost", jnum(&enc, "DownMixAudioBoost")),
                ("playback-throttle-delay", jnum(&enc, "ThrottleDelaySeconds")),
                ("playback-segment-keep", jnum(&enc, "SegmentKeepSeconds")),
                ("playback-tonemap-peak", jnum(&enc, "TonemappingPeak")),
                ("playback-tonemap-desat", jnum(&enc, "TonemappingDesat")),
                ("playback-tonemap-param", jnum(&enc, "TonemappingParam")),
                ("playback-vpp-brightness", jnum(&enc, "VppTonemappingBrightness")),
                ("playback-vpp-contrast", jnum(&enc, "VppTonemappingContrast")),
                ("playback-min-resume", jnum(&cfg, "MinResumePct")),
                ("playback-max-resume", jnum(&cfg, "MaxResumePct")),
                ("playback-min-duration", jnum(&cfg, "MinResumeDurationSeconds")),
                ("playback-min-audio-resume", jnum(&cfg, "MinAudiobookResume")),
                ("playback-max-audio-resume", jnum(&cfg, "MaxAudiobookResume")),
                ("playback-tp-interval", jnum(&tp, "Interval")),
                ("playback-tp-tile-w", jnum(&tp, "TileWidth")),
                ("playback-tp-tile-h", jnum(&tp, "TileHeight")),
                ("playback-tp-qscale", jnum(&tp, "Qscale")),
                ("playback-tp-jpeg", jnum(&tp, "JpegQuality")),
                ("playback-tp-threads", jnum(&tp, "ProcessThreads")),
            ] { seed_num(&mut s.admin, key, v); }
            let limit = jnum(&cfg, "RemoteClientBitrateLimit");
            let text = if limit > 0 { format!("{}", limit as f64 / 1_000_000.0) } else { "0".into() };
            s.admin.seed_input("playback-remote-limit", &text);
        }
        AdminPage::Libraries => {
            let cfg = page_root(s, page, "config").clone();
            if cfg.is_object() { seed_num(&mut s.admin, "libraries-dummy-chapter", jnum(&cfg, "DummyChapterDuration")); }
            if let Some(lib) = s.admin.library_detail.clone() {
                let folders = page_root(s, page, "folders").clone();
                if let Some(f) = find_folder(&folders, &lib, &lib) {
                    let opts = f.get("LibraryOptions").cloned().unwrap_or(Value::Null);
                    s.admin.seed_input(&format!("lib-refresh-{lib}"), &jnum(&opts, "AutomaticRefreshIntervalDays").to_string());
                    s.admin.seed_input(&format!("lib-season-zero-{lib}"), &jstr(&opts, "SeasonZeroDisplayName"));
                }
            }
        }
        _ => {}
    }
}

fn seed_num(a: &mut Admin, key: &str, n: i64) {
    a.seed_input(key, &n.to_string());
}

fn seed_user_inputs(s: &mut State, user_id: &str) {
    let name = format!("user|{user_id}");
    let user = snapshot(s, &name).cloned().unwrap_or(Value::Null);
    if !user.is_object() { return; }
    s.admin.seed_input(&format!("user-name-{user_id}"), &jstr(&user, "Name"));
    let policy = user.get("Policy").cloned().unwrap_or(Value::Null);
    let key = format!("user-bitrate-{user_id}");
    let v = jnum(&policy, "RemoteClientBitrateLimit");
    let text = if v > 0 { format!("{}", v as f64 / 1_000_000.0) } else { "0".into() };
    s.admin.seed_input(&key, &text);
    seed_num(&mut s.admin, &format!("user-sessions-{user_id}"), jnum(&policy, "MaxActiveSessions"));
    seed_num(&mut s.admin, &format!("user-login-attempts-{user_id}"), jnum(&policy, "LoginAttemptsBeforeLockout"));
}

// ── Value helpers ───────────────────────────────────────────────────────────────────

pub fn jbool(v: &Value, k: &str) -> bool { v.get(k).and_then(Value::as_bool).unwrap_or(false) }
pub fn jstr(v: &Value, k: &str) -> String { v.get(k).and_then(Value::as_str).unwrap_or("").to_string() }
pub fn jnum(v: &Value, k: &str) -> i64 {
    v.get(k).and_then(|x| x.as_i64().or_else(|| x.as_f64().map(|f| f as i64))).unwrap_or(0)
}
pub fn jarr(v: &Value, k: &str) -> Vec<Value> {
    v.get(k).and_then(Value::as_array).cloned().unwrap_or_default()
}
pub fn jstrs(v: &Value, k: &str) -> Vec<String> {
    jarr(v, k).into_iter().filter_map(|x| x.as_str().map(String::from)).collect()
}
pub fn jstr_vec(v: &Value) -> Vec<String> {
    v.as_array().cloned().unwrap_or_default().into_iter().filter_map(|x| x.as_str().map(String::from)).collect()
}

fn get_path<'a>(mut v: &'a Value, path: &str) -> Option<&'a Value> {
    for seg in path.split('.') { v = v.get(seg)?; }
    Some(v)
}

fn set_path(v: &mut Value, path: &str, new: Value) -> bool {
    let segs: Vec<&str> = path.split('.').collect();
    let mut cur = v;
    for seg in &segs[..segs.len().saturating_sub(1)] {
        if !cur.is_object() { *cur = json!({}); }
        if cur.get(*seg).is_none() || !cur[*seg].is_object() {
            cur[*seg] = json!({});
        }
        cur = cur.get_mut(*seg).unwrap();
    }
    if let Some(last) = segs.last() {
        if !cur.is_object() { *cur = json!({}); }
        cur[*last] = new;
        true
    } else { false }
}

/// Reads a config field from a page snapshot: snapshot root key + dot path.
pub fn snap_field<'a>(s: &'a State, page: AdminPage, snap: &str, field: &str) -> &'a Value {
    let p = page_root(s, page, snap);
    get_path(p, field).unwrap_or(&NULL)
}

fn snapshot_field_mut<'a>(page_val: &'a mut Value, snap: &str, field: &str) -> Option<&'a mut Value> {
    let root = page_val.get_mut(snap)?;
    let segs: Vec<&str> = field.split('.').collect();
    let mut cur = root;
    for seg in &segs[..segs.len().saturating_sub(1)] {
        if !cur.is_object() { return None; }
        cur = cur.get_mut(*seg)?;
    }
    let last = segs.last()?;
    if !cur.is_object() { return None; }
    if !cur.get(*last).is_some_and(Value::is_object) && field.contains('.') {
        cur[*last] = json!({});
    }
    cur.get_mut(*last)
}

// ── Edit targets ────────────────────────────────────────────────────────────────────

#[derive(Clone, Copy)]
pub struct CfgTarget {
    pub page: AdminPage,
    pub snap: &'static str,
    pub get: &'static str,
    pub post: &'static str,
    pub field: &'static str,
}

impl CfgTarget {
    pub fn key(&self) -> String { format!("{}::{}::{}", self.page.key(), self.snap, self.field) }
    pub fn error_key(&self) -> String { format!("row/cfg::{}", self.key()) }
    fn busy_key(&self) -> String { format!("cfg-busy::{}::{}", self.page.key(), self.post) }
}

#[derive(Clone, Debug)]
pub struct PolicyTarget { pub user: String, pub field: &'static str }

impl PolicyTarget {
    pub fn key(&self) -> String { format!("policy::{}::{}", self.user, self.field) }
    pub fn error_key(&self) -> String { format!("row/policy::{}::{}", self.user, self.field) }
    fn busy_key(&self) -> String { format!("policy-busy::{}", self.user) }
}

#[derive(Clone, Debug)]
pub struct LibTarget { pub lib_id: String, pub lib_name: String, pub field: &'static str }

impl LibTarget {
    pub fn key(&self) -> String { format!("lib::{}::{}", self.lib_id, self.field) }
    pub fn error_key(&self) -> String { format!("row/lib::{}::{}", self.lib_id, self.field) }
    fn busy_key(&self) -> String { format!("lib-busy::{}", self.lib_id) }
}

fn pick_id<T: ToString>(encode: impl FnOnce() -> String, value: T) -> String {
    format!("admin\u{1f}{}\u{1f}{}", encode(), value.to_string())
}

pub fn cfg_select_item(ui: &Ui, target: CfgTarget, value: &str, label: &str, checked: bool) -> crate::popover::Item {
    let _ = ui;
    let enc = format!("cfg\u{1f}{}\u{1f}{}\u{1f}{}\u{1f}{}\u{1f}{}",
        target.page.key(), target.snap, target.get, target.post, target.field);
    crate::popover::Item::new(pick_id(|| enc, enc_val(value)), label.to_string()).checked(checked)
}

fn enc_val(v: &str) -> String { v.replace('\u{1f}', " ").replace('|', "/") }

pub fn pick_menu(s: &mut State, rest: &str, tx: &mut Tx) {
    if pick_apply(s, rest) { tx.animated(); }
}

pub fn pick_apply(s: &mut State, rest: &str) -> bool {
    let parts: Vec<&str> = rest.split('\u{1f}').collect();
    match parts.first().copied() {
        Some("cfg") if parts.len() >= 7 => {
            let page = match parts[1] {
                "admin-general" => AdminPage::General,
                "admin-users" => AdminPage::Users,
                "admin-libraries" => AdminPage::Libraries,
                "admin-playback" => AdminPage::Playback,
                "admin-networking" => AdminPage::Networking,
                "admin-logs" => AdminPage::Logs,
                "admin-livetv" => AdminPage::LiveTv,
                _ => return false,
            };
            let target = CfgTarget { page, snap: leak(parts[2]), get: leak(parts[3]), post: leak(parts[4]), field: leak(parts[5]) };
            let value = parts[6].to_string();
            apply_cfg_string(s, target, &value);
            true
        }
        Some("policy") if parts.len() >= 4 => {
            let user = parts[1].to_string();
            let field = leak(parts[2]);
            let value = parts[3].to_string();
            apply_policy_string(s, &user, field, &value);
            true
        }
        Some("libopt") if parts.len() >= 5 => {
            let lib_id = parts[1].to_string();
            let lib_name = parts[2].to_string();
            let field = leak(parts[3]);
            let value = parts[4].to_string();
            apply_libopt_string(s, &lib_id, &lib_name, field, &value);
            true
        }
        Some("userconfig") if parts.len() >= 4 => {
            let uid = parts[1].to_string();
            let field = leak(parts[2]);
            let value = parts[3].to_string();
            apply_user_config(s, &uid, field, json!(value));
            true
        }
        Some("schedday") if parts.len() >= 3 => {
            s.admin.set_input("schedule-day", parts[2]);
            true
        }
        Some("triggerday") if parts.len() >= 2 => {
            s.admin.set_input("trigger-day", parts[1]);
            true
        }
        Some("livetv-tuner-type") if parts.len() >= 2 => {
            s.admin.set_input("livetv-tuner-type", parts[1]);
            true
        }
        Some("livetv-provider-type") if parts.len() >= 2 => {
            s.admin.set_input("livetv-provider-type", parts[1]);
            true
        }
        _ => false,
    }
}

fn leak(s: &str) -> &'static str {
    Box::leak(s.to_string().into_boxed_str())
}

pub fn pick_id_pub(encode: impl FnOnce() -> String, value: &str) -> String {
    format!("admin\u{1f}{}\u{1f}{}", encode(), enc_val(value))
}

pub fn item_pick(prefix: &str, value: impl Into<String>) -> String {
    format!("admin\u{1f}{prefix}\u{1f}{}", value.into())
}

pub fn item_value(id: &str) -> &str { id.rsplit('\u{1f}').next().unwrap_or("") }

fn apply_cfg_string(s: &mut State, target: CfgTarget, raw: &str) {
    let current = snap_field(s, target.page, target.snap, target.field).clone();
    let value = if current.is_boolean() {
        json!(raw == "true" || raw == "1")
    } else if current.is_number() && raw.parse::<i64>().is_ok() {
        json!(raw.parse::<i64>().unwrap())
    } else if current.is_null() && (raw == "true" || raw == "false") {
        json!(raw == "true")
    } else if current.is_null() && raw.parse::<i64>().is_ok() && target.field != "UICulture" && target.field != "PreferredMetadataLanguage" && target.field != "MetadataCountryCode" {
        json!(raw.parse::<i64>().unwrap())
    } else {
        json!(raw)
    };
    apply_cfg(s, target, value);
}

pub fn apply_cfg_bool(s: &mut State, target: CfgTarget, value: bool) {
    apply_cfg(s, target, json!(value));
}

pub fn apply_cfg_num(s: &mut State, target: CfgTarget, value: i64) {
    apply_cfg(s, target, json!(value));
}

pub fn apply_cfg_text(s: &mut State, target: CfgTarget, value: String) {
    apply_cfg(s, target, json!(value));
}

pub fn apply_cfg(s: &mut State, target: CfgTarget, value: Value) {
    let page_key = target.page.loader_key();
    let snap_name = page_key;
    if s.admin.busy.contains(&target.busy_key()) { return; }
    let old = snap_field(s, target.page, target.snap, target.field).clone();
    // Optimistic update of the cached snapshot.
    if let Some(page_val) = s.admin.cache.snapshots.get_mut(&match snap_key(s, snap_name) { Some(k) => k, None => return }) {
        if let Some(slot) = snapshot_field_mut(&mut page_val.value, target.snap, target.field) {
            *slot = value.clone();
        }
        persist(s);
    }
    let busy_key = target.busy_key();
    let error_key = target.error_key();
    let field = target.field.to_string();
    let field_work = field.clone();
    let get_path = target.get.to_string();
    let post_path = target.post.to_string();
    let value2 = value.clone();
    let old2 = old.clone();
    let snap = target.snap.to_string();
    let page2 = target.page;
    let target_key = target.key();
    let started = mutate(s, &busy_key, &error_key, move |session| {
        let mut fresh = get(session, &get_path)?;
        if !fresh.is_object() { return Err(AdminError::transport("unexpected server answer".into())); }
        set_path(&mut fresh, &field_work, value2);
        send(session, "POST", &post_path, Some(&fresh))?;
        Ok(fresh)
    }, move |s, r| {
        let key = match snap_key(s, snap_name) { Some(k) => k, None => return };
        match r {
            Ok(fresh) => {
                if let Some(page_val) = s.admin.cache.snapshots.get_mut(&key) {
                    if let Some(root) = page_val.value.get_mut(&sheet_snap(&snap)) {
                        *root = fresh;
                        persist(s);
                    }
                }
                if target_key.starts_with(&format!("{}::", page2.key())) {
                    sync_text_input(s, page2, &snap, &field, &value);
                            }
            }
            Err(e) => {
                let _ = &e;
                if let Some(page_val) = s.admin.cache.snapshots.get_mut(&key) {
                    if let Some(slot) = snapshot_field_mut(&mut page_val.value, &snap, &field) {
                        *slot = old2;
                        persist(s);
                    }
                }
            }
        }
    });
    let _ = started;
}

fn sheet_snap(s: &str) -> String { s.to_string() }

fn sync_text_input(s: &mut State, page: AdminPage, snap: &str, field: &str, value: &Value) {
    let _ = page;
    let input_key = match (snap, field) {
        ("config", "ServerName") => Some("general-server-name"),
        ("config", "LibraryScanFanoutConcurrency") => Some("general-fanout"),
        ("config", "ParallelImageEncodingLimit") => Some("general-image-limit"),
        ("config", "SlowResponseThresholdMs") => Some("logs-threshold"),
        ("config", "LogFileRetentionDays") => Some("logs-log-retention"),
        ("config", "ActivityLogRetentionDays") => Some("logs-activity-retention"),
        ("branding", "CustomCss") => Some("general-css"),
        ("branding", "LoginDisclaimer") => Some("general-disclaimer"),
        ("network", "BaseUrl") => Some("net-base-url"),
        ("network", "CertificatePath") => Some("net-cert-path"),
        ("network", "CertificatePassword") => Some("net-cert-password"),
        ("network", "InternalHttpPort") => Some("net-internal-http"),
        ("network", "InternalHttpsPort") => Some("net-internal-https"),
        ("network", "PublicHttpPort") => Some("net-public-http"),
        ("network", "PublicHttpsPort") => Some("net-public-https"),
        _ => None,
    };
    if let Some(k) = input_key {
        let text = match value { Value::String(t) => t.clone(), other => other.to_string() };
        s.admin.set_input(k, &text);
    }
}

pub fn apply_cfg_list(s: &mut State, target: CfgTarget, list: Vec<String>) {
    apply_cfg(s, target, json!(list));
}

// ── User policy targets ─────────────────────────────────────────────────────────────

fn update_user_local(s: &mut State, user_id: &str, user: &Value) {
    // Update the Users list snapshot.
    let users_key = match snap_key(s, AdminPage::Users.loader_key()) { Some(k) => k, None => return };
    if let Some(snap) = s.admin.cache.snapshots.get_mut(&users_key) {
        if let Some(arr) = snap.value.get_mut("users").and_then(Value::as_array_mut) {
            for u in arr.iter_mut() {
                if u.get("Id").and_then(Value::as_str) == Some(user_id) { *u = user.clone(); }
            }
        }
    }
    let name = format!("user|{user_id}");
    if let Some(k) = snap_key(s, &name) {
        if let Some(snap) = s.admin.cache.snapshots.get_mut(&k) {
            snap.value = user.clone();
        }
    }
    persist(s);
}

pub fn apply_policy(s: &mut State, target: PolicyTarget, value: Value) {
    let user_id = target.user.clone();
    let field = target.field.to_string();
    let error_key = target.error_key();
    let busy_key = target.busy_key();
    if s.admin.busy.contains(&busy_key) { return; }
    let old = {
        let user = snapshot(s, &format!("user|{user_id}")).cloned().unwrap_or(Value::Null);
        let policy = user.get("Policy").cloned().unwrap_or(Value::Null);
        policy.get(&field).cloned().unwrap_or(Value::Null)
    };
    // optimistic
    let mut local_user = snapshot(s, &format!("user|{user_id}")).cloned().unwrap_or(Value::Null);
    if local_user.is_object() {
        if !local_user.get("Policy").is_some_and(Value::is_object) { local_user["Policy"] = json!({}); }
        local_user["Policy"][&field] = value.clone();
        update_user_local(s, &user_id, &local_user);
    }
    let uid = user_id.clone();
    let uid_work = uid.clone();
    let field2 = field.clone();
    let value2 = value.clone();
    let started = mutate(s, &busy_key, &error_key, move |session| {
        let mut user = get(session, &format!("/Users/{}", urlencode(&uid_work)))?;
        if !user.get("Policy").is_some_and(Value::is_object) { return Err(AdminError::transport("user has no policy".into())); }
        set_path(&mut user["Policy"], &field2, value2.clone());
        let policy = user["Policy"].clone();
        send(session, "POST", &format!("/Users/{}/Policy", urlencode(&uid_work)), Some(&policy))?;
        Ok(user)
    }, move |s, r| {
        match r {
            Ok(user) => {
                update_user_local(s, &uid, &user);
                sync_policy_input(s, &uid, &field, &value);
                if field == "IsAdministrator" && s.session.as_ref().is_some_and(|x| x.user_id == uid) {
                    refresh_identity(s);
                }
            }
            Err(_) => {
                let mut user = snapshot(s, &format!("user|{uid}")).cloned().unwrap_or(Value::Null);
                if user.is_object() && user.get("Policy").is_some_and(Value::is_object) {
                    user["Policy"][&field] = old;
                    update_user_local(s, &uid, &user);
                }
            }
        }
    });
    let _ = started;
}

fn sync_policy_input(s: &mut State, uid: &str, field: &str, value: &Value) {
    match field {
        "RemoteClientBitrateLimit" => {
            let mbps = match value.as_f64() {
                Some(v) if v > 0.0 => format!("{}", v / 1_000_000.0),
                _ => "0".into(),
            };
            s.admin.set_input(&format!("user-bitrate-{uid}"), &mbps);
        }
        "MaxActiveSessions" => s.admin.set_input(&format!("user-sessions-{uid}"), &value.as_i64().unwrap_or(0).to_string()),
        "LoginAttemptsBeforeLockout" => s.admin.set_input(&format!("user-login-attempts-{uid}"), &value.as_i64().unwrap_or(-1).to_string()),
        _ => {}
    }
}

fn apply_policy_string(s: &mut State, user_id: &str, field: &'static str, raw: &str) {
    if field == "MaxParentalRating" {
        let value = if raw.is_empty() { Value::Null } else { json!(raw.parse::<i64>().unwrap_or(0)) };
        apply_policy(s, PolicyTarget { user: user_id.to_string(), field }, value);
        return;
    }
    let current = {
        let user = snapshot(s, &format!("user|{user_id}")).cloned().unwrap_or(Value::Null);
        user.get("Policy").and_then(|p| p.get(field)).cloned().unwrap_or(Value::Null)
    };
    let value = if current.is_boolean() {
        json!(raw == "true" || raw == "1")
    } else if field == "RemoteClientBitrateLimit" {
        let mbps = raw.trim().trim_end_matches("Mbps").trim().parse::<f64>().unwrap_or(0.0);
        json!((mbps.max(0.0) * 1_000_000.0).round() as i64)
    } else if field == "MaxActiveSessions" || field == "LoginAttemptsBeforeLockout" {
        json!(raw.trim().parse::<i64>().unwrap_or(0))
    } else if current.is_null() && (raw == "true" || raw == "false") && field != "AuthenticationProviderId" && field != "PasswordResetProviderId" && field != "SyncPlayAccess" {
        json!(raw == "true")
    } else if current.is_null() && field == "MaxParentalRating" {
        if raw.is_empty() { Value::Null } else { json!(raw.parse::<i64>().unwrap_or(0)) }
    } else {
        json!(raw)
    };
    let value = if field == "MaxParentalRating" && raw.is_empty() { Value::Null } else { value };
    apply_policy(s, PolicyTarget { user: user_id.to_string(), field }, value);
}

pub fn apply_policy_bool(s: &mut State, user_id: &str, field: &'static str, value: bool) {
    apply_policy(s, PolicyTarget { user: user_id.to_string(), field }, json!(value));
}

pub fn apply_policy_text(s: &mut State, user_id: &str, field: &'static str, raw: String) {
    apply_policy_string(s, user_id, field, &raw);
}

pub fn apply_policy_list(s: &mut State, user_id: &str, field: &'static str, list: Vec<String>) {
    let value = json!(list);
    // For list fields we replace the whole array; preserve whatever type the array carries.
    apply_policy(s, PolicyTarget { user: user_id.to_string(), field }, value);
}

pub fn toggle_policy_list_item(s: &mut State, user_id: &str, field: &'static str, item: &str, add: bool) {
    let user = snapshot(s, &format!("user|{user_id}")).cloned().unwrap_or(Value::Null);
    let policy = user.get("Policy").cloned().unwrap_or(Value::Null);
    let mut list = jstrs(&policy, field);
    if add {
        if !list.iter().any(|x| x == item) { list.push(item.to_string()); }
    } else {
        list.retain(|x| x != item);
    }
    apply_policy(s, PolicyTarget { user: user_id.to_string(), field }, json!(list));
}

pub fn apply_policy_schedules(s: &mut State, user_id: &str, schedules: Value) {
    apply_policy(s, PolicyTarget { user: user_id.to_string(), field: "AccessSchedules" }, schedules);
}

pub fn apply_user_name(s: &mut State, user_id: &str, name: String) {
    let uid = user_id.to_string();
    let error_key = format!("user-name-{uid}");
    let busy_key = format!("user-name-busy-{uid}");
    let old = snapshot(s, &format!("user|{uid}")).cloned().unwrap_or(Value::Null);
    let mut optimistic = old.clone();
    if optimistic.is_object() {
        optimistic["Name"] = json!(name);
        update_user_local(s, &uid, &optimistic);
    }
    let name2 = name.clone();
    let uid_work = uid.clone();
    mutate(s, &busy_key, &error_key, move |session| {
        let mut user = get(session, &format!("/Users/{}", urlencode(&uid_work)))?;
        user["Name"] = json!(name2);
        send(session, "POST", &format!("/Users?userId={}", urlencode(&uid_work)), Some(&user))?;
        Ok(user)
    }, move |s, r| {
        match r {
            Ok(user) => {
                update_user_local(s, &uid, &user);
                s.admin.set_input(&format!("user-name-{uid}"), &jstr(&user, "Name"));
            }
            Err(_) => {
                update_user_local(s, &uid, &old);
            }
        }
    });
}

pub fn apply_user_config(s: &mut State, user_id: &str, field: &'static str, value: Value) {
    let uid = user_id.to_string();
    let error_key = format!("row/admin/user/config/{field}");
    let busy_key = format!("user-config-busy-{uid}");
    let old = snapshot(s, &format!("user|{uid}")).cloned().unwrap_or(Value::Null);
    let mut optimistic = old.clone();
    if optimistic.is_object() {
        if !optimistic.get("Configuration").is_some_and(Value::is_object) { optimistic["Configuration"] = json!({}); }
        optimistic["Configuration"][field] = value.clone();
        update_user_local(s, &uid, &optimistic);
    }
    let value2 = value.clone();
    let uid_work = uid.clone();
    mutate(s, &busy_key, &error_key, move |session| {
        let mut user = get(session, &format!("/Users/{}", urlencode(&uid_work)))?;
        if !user.get("Configuration").is_some_and(Value::is_object) { user["Configuration"] = json!({}); }
        user["Configuration"][field] = value2.clone();
        send(session, "POST", &format!("/Users?userId={}", urlencode(&uid_work)), Some(&user))?;
        Ok(user)
    }, move |s, r| {
        match r {
            Ok(user) => update_user_local(s, &uid, &user),
            Err(_) => update_user_local(s, &uid, &old),
        }
    });
}

pub fn apply_library_rename(s: &mut State, old_name: String, new_name: String) {
    if new_name.trim().is_empty() { return; }
    let error_key = "row/library-rename".to_string();
    mutate(s, "library-rename", &error_key, move |session| {
        let new_name = new_name.trim().to_string();
        admin_rename(session, &old_name, &new_name)?;
        Ok(Value::Null)
    }, |s, r| { if r.is_ok() { ensure_page_reload(s, AdminPage::Libraries); } });
}

fn admin_rename(session: &Session, old_name: &str, new_name: &str) -> Result<(), AdminError> {
    send(session, "POST", &format!("/Library/VirtualFolders/Name?name={}&newName={}&refreshLibrary=true", urlencode(old_name), urlencode(new_name)), None)?;
    Ok(())
}

// ── Library options targets ─────────────────────────────────────────────────────────

pub fn apply_libopt(s: &mut State, target: LibTarget, value: Value) {
    let lib_id = target.lib_id.clone();
    let lib_name = target.lib_name.clone();
    let field = target.field.to_string();
    let error_key = target.error_key();
    let busy_key = target.busy_key();
    if s.admin.busy.contains(&busy_key) { return; }
    let old = {
        let folders = page_root(s, AdminPage::Libraries, "folders").clone();
        find_folder(&folders, &lib_id, &lib_name).and_then(|f| get_path(f.get("LibraryOptions").unwrap_or(&NULL), &field).cloned()).unwrap_or(Value::Null)
    };
    let mut local_folders = page_root(s, AdminPage::Libraries, "folders").clone();
    if let Some(f) = find_folder_mut(&mut local_folders, &lib_id, &lib_name) {
        if let Some(opts) = f.get_mut("LibraryOptions") {
            set_path(opts, &field, value.clone());
        }
    }
    put_snapshot(s, AdminPage::Libraries.loader_key(), {
        let mut p = snapshot(s, AdminPage::Libraries.loader_key()).cloned().unwrap_or(json!({}));
        p["folders"] = local_folders.clone();
        p
    });
    let id2 = lib_id.clone();
    let name2 = lib_name.clone();
    let field2 = field.clone();
    let value2 = value.clone();
    mutate(s, &busy_key, &error_key, move |session| {
        let mut folders = get(session, "/Library/VirtualFolders")?;
        let (id_for_post, folder_name, opts_val) = {
            let Some(f) = find_folder_mut(&mut folders, &id2, &name2) else {
                return Err(AdminError::status(404));
            };
            let opts = f.get_mut("LibraryOptions").ok_or_else(|| AdminError::transport("no options".into()))?;
            set_path(opts, &field2, value2.clone());
            let opts_val = opts.clone();
            let folder_id = f.get("ItemId").and_then(Value::as_str).unwrap_or("").to_string();
            let folder_name = f.get("Name").and_then(Value::as_str).unwrap_or("").to_string();
            let id_for_post = if folder_id.is_empty() { folder_name.clone() } else { folder_id };
            (id_for_post, folder_name, opts_val)
        };
        send(session, "POST", "/Library/VirtualFolders/LibraryOptions", Some(&json!({"Id": id_for_post, "LibraryOptions": opts_val})))?;
        Ok(json!({"folders": folders, "id": id_for_post, "name": folder_name}))
    }, move |s, r| {
        match r {
            Ok(v) => {
                let mut p = snapshot(s, AdminPage::Libraries.loader_key()).cloned().unwrap_or(json!({}));
                p["folders"] = v["folders"].clone();
                put_snapshot(s, AdminPage::Libraries.loader_key(), p);
            }
            Err(_) => {
                let mut p = snapshot(s, AdminPage::Libraries.loader_key()).cloned().unwrap_or(json!({}));
                if let Some(f) = find_folder_mut(&mut p["folders"], &lib_id, &lib_name) {
                    if let Some(opts) = f.get_mut("LibraryOptions") {
                        set_path(opts, &field, old);
                    }
                }
                put_snapshot(s, AdminPage::Libraries.loader_key(), p);
            }
        }
    });
}

fn apply_libopt_string(s: &mut State, lib_id: &str, lib_name: &str, field: &'static str, raw: &str) {
    let old = {
        let folders = page_root(s, AdminPage::Libraries, "folders").clone();
        find_folder(&folders, lib_id, lib_name).and_then(|f| get_path(f.get("LibraryOptions").unwrap_or(&NULL), field).cloned()).unwrap_or(Value::Null)
    };
    let value = if old.is_boolean() {
        json!(raw == "true" || raw == "1")
    } else if old.is_number() || field == "AutomaticRefreshIntervalDays" {
        json!(raw.trim().parse::<i64>().unwrap_or(0))
    } else if old.is_string() {
        json!(raw)
    } else if old.is_null() && field == "AllowEmbeddedSubtitles" {
        json!(raw)
    } else {
        json!(raw)
    };
    apply_libopt(s, LibTarget { lib_id: lib_id.to_string(), lib_name: lib_name.to_string(), field }, value);
}

pub fn apply_libopt_bool(s: &mut State, lib_id: &str, lib_name: &str, field: &'static str, value: bool) {
    apply_libopt(s, LibTarget { lib_id: lib_id.to_string(), lib_name: lib_name.to_string(), field }, json!(value));
}

pub fn apply_libopt_text(s: &mut State, lib_id: &str, lib_name: &str, field: &'static str, raw: String) {
    apply_libopt_string(s, lib_id, lib_name, field, &raw);
}

pub fn apply_libopt_list(s: &mut State, lib_id: &str, lib_name: &str, field: &'static str, list: Vec<String>) {
    apply_libopt(s, LibTarget { lib_id: lib_id.to_string(), lib_name: lib_name.to_string(), field }, json!(list));
}

fn find_folder<'a>(folders: &'a Value, id: &str, name: &str) -> Option<&'a Value> {
    folders.as_array()?.iter().find(|f| {
        f.get("ItemId").and_then(Value::as_str) == Some(id)
            || f.get("Name").and_then(Value::as_str) == Some(name)
    })
}

fn find_folder_mut<'a>(folders: &'a mut Value, id: &str, name: &str) -> Option<&'a mut Value> {
    folders.as_array_mut()?.iter_mut().find(|f| {
        f.get("ItemId").and_then(Value::as_str) == Some(id)
            || f.get("Name").and_then(Value::as_str) == Some(name)
    })
}

// ── Shared rendering helpers ────────────────────────────────────────────────────────

pub fn field_row(ui: &Ui, key: impl Into<String>, title: &str, detail: &str, control: Option<El>, err: Option<&str>) -> El {
    let key: String = key.into();
    let pb = if err.is_some() { 5.0 } else { 15.0 };
    let inner = settings::setting_row_padded(ui, format!("{key}/row"), title, detail, control, pb);
    let spec = if ui.reduced { GrowthSpec { spring: Spring::NONE, ..GrowthSpec::default() } } else { GrowthSpec::default() };
    let mut c = col().key(key.clone()).w_full().growth(spec).child(inner);
    if let Some(e) = err {
        c = c.child(text(e.to_owned()).key(format!("{key}/error")).role("alert").font(SMALL)
            .color(ui.danger()).wrap().px(settings::CARD_PX).pb(15.0));
    }
    c
}

pub fn info_row(ui: &Ui, key: impl Into<String>, title: &str, detail: &str) -> El {
    field_row(ui, key, title, detail, None, None)
}

pub fn toggle(ui: &Ui, key: impl Into<String>, on: bool, label: &str, flip: impl Fn(&mut State, bool) + 'static) -> El {
    switch::switch(ui, format!("{}/switch", key.into()), on, label, flip)
}

pub fn toggle_setting(
    s: &State, ui: &Ui, key: impl Into<String>, title: &str, detail: &str, on: bool,
    flip: impl Fn(&mut State, bool) + 'static,
) -> El {
    let key: String = key.into();
    let err = s.admin.error(&format!("row/{key}")).or_else(|| s.admin.error(&key));
    let control = toggle(ui, key.clone(), on, title, flip);
    field_row(ui, key, title, detail, Some(control), err)
}

pub fn row_error_key(row_key: &str) -> String { format!("row/{row_key}") }

pub fn select_el(
    ui: &Ui, key: impl Into<String>, title: &str, current: String,
    items: Vec<crate::popover::Item>,
) -> El {
    let key = key.into();
    let anchor = key.clone();
    let menu_title = title.to_string();
    let label = format!("{title}: {current}");
    let t = &ui.t;
    row().key(key).role("button").label(label).has_popup(HasPopup::Menu).focusable(true)
        .h(32.0).min_w(190.0).max_w(230.0).pl(11.0).pr(10.0).gap(10.0).items_center().radius(8.0)
        .fill(settings::select_fill(ui)).border(1.0, settings::select_border(ui)).hover_fill(t.control_off)
        .cursor(rune::Cursor::Pointer)
        .on_press(move |s: &mut State, tx: &mut Tx| {
            let menu = crate::popover::Menu::new(menu_title.clone(), 210.0,
                crate::popover::Anchor::Element { key: anchor.clone(), side: Side::Bottom, align: Align::End },
                items.clone());
            crate::menu::open(s, menu, crate::menu::Action::SettingsPick, tx);
        })
        .child(text(current).font(settings::CONTROL).color(t.text).grow(1.0).shrink().min_w(0.0).truncate())
        .child(icon(&crate::icons::CHEVRON_DOWN, 12.0).color(t.text_secondary).a11y_hidden())
}

pub fn cfg_select_row(
    s: &State, ui: &Ui, key: impl Into<String>, title: &str, detail: &str,
    target: CfgTarget, options: Vec<(String, String)>, current_raw: &str,
) -> El {
    let key: String = key.into();
    let current_label = options.iter().find(|(v, _)| v == current_raw).map(|(_, l)| l.clone())
        .or_else(|| if current_raw.is_empty() { options.first().map(|(_, l)| l.clone()) } else { None })
        .unwrap_or_else(|| current_raw.to_string());
    let current_val = if current_raw.is_empty() { options.first().map(|(v,_)| v.clone()).unwrap_or_default() } else { current_raw.to_string() };
    let items = options.iter().map(|(v, l)| cfg_select_item(ui, target, v, l, *v == current_val)).collect();
    let control = select_el(ui, format!("{key}/select"), title, current_label.to_string(), items);
    let row_key = target.error_key();
    field_row(ui, key, title, detail, Some(control), s.admin.error(&row_key))
}

pub fn policy_select_row(
    s: &State, ui: &Ui, key: impl Into<String>, title: &str, detail: &str,
    user: &str, field: &'static str, options: Vec<(String, String)>, current_raw: &str,
) -> El {
    let key: String = key.into();
    let current_label = options.iter().find(|(v, _)| v == current_raw).map(|(_, l)| l.clone())
        .or_else(|| options.first().map(|(_, l)| l.clone())).unwrap_or_else(|| current_raw.to_string());
    let current_val = if current_raw.is_empty() { options.first().map(|(v,_)| v.clone()).unwrap_or_default() } else { current_raw.to_string() };
    let enc = format!("policy\u{1f}{}\u{1f}{}", user, field);
    let items = options.iter().map(|(v, l)| {
        crate::popover::Item::new(pick_id(|| enc.clone(), enc_val(v)), l.clone()).checked(*v == current_val)
    }).collect();
    let control = select_el(ui, format!("{key}/select"), title, current_label, items);
    let err = s.admin.error(&format!("row/policy::{}::{}", user, field));
    field_row(ui, key, title, detail, Some(control), err)
}

pub fn lib_select_row(
    s: &State, ui: &Ui, key: impl Into<String>, title: &str, detail: &str,
    lib_id: &str, lib_name: &str, field: &'static str, options: Vec<(String, String)>, current_raw: &str,
) -> El {
    let key: String = key.into();
    let current_label = options.iter().find(|(v, _)| v == current_raw).map(|(_, l)| l.clone())
        .or_else(|| options.first().map(|(_, l)| l.clone())).unwrap_or_else(|| current_raw.to_string());
    let current_val = if current_raw.is_empty() { options.first().map(|(v,_)| v.clone()).unwrap_or_default() } else { current_raw.to_string() };
    let enc = format!("libopt\u{1f}{}\u{1f}{}\u{1f}{}", lib_id, lib_name, field);
    let items = options.iter().map(|(v, l)| {
        crate::popover::Item::new(pick_id(|| enc.clone(), enc_val(v)), l.clone()).checked(*v == current_val)
    }).collect();
    let control = select_el(ui, format!("{key}/select"), title, current_label, items);
    let err = s.admin.error(&format!("row/lib::{}::{}", lib_id, field));
    field_row(ui, key, title, detail, Some(control), err)
}

/// A text setting with an input field and a Save action; Enter also saves.
pub fn text_row(
    s: &State, ui: &Ui, key: String, title: &str, detail: &str, input_key: String,
    multiline: bool, secure: bool, save: impl Fn(&mut State, String, &mut Tx) + 'static,
) -> El {
    let save = std::rc::Rc::new(save);
    let field_key = format!("input/{input_key}");
    let edit = s.admin.input(&input_key);
    let mut field = text_input(edit, settings::CONTROL).key(field_key.clone())
        .label(title).placeholder(title, ui.t.text_secondary).color(ui.t.text)
        .on_edit({
            let k = input_key.clone();
            move |s: &mut State| s.admin.input_mut(&k)
        })
        .fill(settings::select_fill(ui)).border(1.0, settings::select_border(ui));
    if secure { field = field.secure(); }
    let (field, h) = if multiline {
        (field.w(280.0).h(92.0).px(10.0).py(8.0).radius(8.0), 92.0)
    } else {
        (field.single_line().w(210.0).h(32.0).px(10.0).align_y(rune::Align::Center).radius(8.0), 32.0)
    };
    let _ = h;
    let submit_key = input_key.clone();
    let save_for_submit = save.clone();
    let field = field.on_submit(move |s: &mut State, tx: &mut Tx| {
        let v = s.admin.input(&submit_key).text.clone();
        save_for_submit(s, v, tx);
    });
    let save_key = format!("{field_key}/save");
    let save_for_press = save.clone();
    let press_input = input_key.clone();
    let action = settings::action_link(ui, save_key, "Save", ui.accent(), move |s: &mut State, tx: &mut Tx| {
        let v = s.admin.input(&press_input).text.clone();
        save_for_press(s, v, tx);
    });
    let control = row().gap(8.0).items_center().child(field).child(action);
    let err_key = format!("row/{key}");
    let err = s.admin.error(&err_key).or_else(|| s.admin.error(&key));
    let key_for_row = key.clone();
    let field_row_key = if multiline { key_for_row.clone() } else { key_for_row };
    field_row(ui, field_row_key, title, detail, Some(control), err)
}

pub fn number_row(
    s: &State, ui: &Ui, key: String, title: &str, detail: &str, input_key: String,
    save: impl Fn(&mut State, i64, &mut Tx) + 'static,
) -> El {
    let save = std::rc::Rc::new(save);
    let field_key = format!("input/{input_key}");
    let edit = s.admin.input(&input_key);
    let input_key2 = input_key.clone();
    let submit_key = input_key.clone();
    let save_submit = save.clone();
    let field = text_input(edit, settings::CONTROL).key(field_key.clone()).label(title)
        .placeholder(title, ui.t.text_secondary).color(ui.t.text)
        .on_edit(move |s: &mut State| s.admin.input_mut(&input_key2))
        .on_submit(move |s: &mut State, tx: &mut Tx| {
            let raw = s.admin.input(&submit_key).text.clone();
            let n = raw.trim().parse::<i64>().unwrap_or(-999999);
            if n != -999999 { save_submit(s, n, tx); } else { tx.animated(); }
        })
        .single_line().w(100.0).h(32.0).px(10.0).align_y(rune::Align::Center).radius(8.0)
        .fill(settings::select_fill(ui)).border(1.0, settings::select_border(ui));
    let press_input = input_key.clone();
    let save_press = save.clone();
    let action = settings::action_link(ui, format!("{field_key}/save"), "Save", ui.accent(), move |s: &mut State, tx: &mut Tx| {
        let raw = s.admin.input(&press_input).text.clone();
        match raw.trim().parse::<i64>() {
            Ok(n) => save_press(s, n, tx),
            Err(_) => { s.admin.errors.insert(format!("row/{press_input}"), "Enter a whole number.".into()); tx.animated(); }
        }
    });
    let control = row().gap(8.0).items_center().child(field).child(action);
    let err_key = format!("row/{}", input_key);
    let err = s.admin.error(&err_key).or_else(|| s.admin.error(&key));
    field_row(ui, key, title, detail, Some(control), err)
}

pub fn action_btn(
    _ui: &Ui, key: impl Into<String>, label: &str, color: Color,
    press: impl Fn(&mut State, &mut Tx) + 'static,
) -> El {
    settings::action_link(_ui, key, label, color, press)
}

/// A Settings/admin tab control: the same kit `SegmentedControl` as the show-detail season
/// picker, on the same recessed track and raised pill, with WAI-ARIA tab semantics (arrow keys
/// roving, one tab stop). `key` stays stable across tab switches so focus and the pill survive.
pub fn segmented_tabs(
    ui: &Ui, key: impl Into<String>, label: &str, tabs: &[&str], active: usize,
    on_pick: impl Fn(&mut State, usize, &mut Tx) + 'static,
) -> El {
    let selected = (active < tabs.len()).then_some(active);
    crate::segmented::picker(ui, key, label, tabs, selected, true, on_pick)
}

pub fn tab_row(ui: &Ui, prefix: &str, tabs: &[&str], active: usize, on_pick: impl Fn(&mut State, usize, &mut Tx) + 'static) -> El {
    segmented_tabs(ui, format!("{prefix}/tabs"), "Sections", tabs, active, on_pick)
}

pub fn notice(s: &State, ui: &Ui, key: &str, text_value: &str, color: Color) -> El {
    let _ = s;
    // A growth-stack row: the stack expands/collapses its height while the content below
    // slides, and this row only fades in place. No offset, so it never appears to grow out of
    // the centre; under Reduce Motion the height lands at once and only the gentle fade stays.
    row().key(key.to_string()).w_full().px(14.0).py(10.0).gap(8.0).items_center().radius(10.0)
        .fill(ui.t.control_off).border(1.0, ui.t.card_border)
        .transition(Transition::opacity().springs(crate::view::springs())).arrives_whole()
        .child(text(text_value.to_owned()).font(SMALL).color(color).wrap().grow(1.0).shrink().min_w(0.0))
}

pub fn restart_notice(s: &State, ui: &Ui) -> Option<El> {
    if !lab_on(s) { return None; }
    let server = s.session.as_ref()?.server.clone();
    let pending = s.admin.cache.pending_restart.get(&server).and_then(|h| h.value)
        .or_else(|| snapshot(s, "system").and_then(|info| info.get("HasPendingRestart").and_then(Value::as_bool)));
    if pending != Some(true) { return None; }
    let warning = ui.k.c.warning.fg;
    Some(notice(s, ui, "admin/restart-required", "Restart required — some changes take effect after the server restarts.", warning))
}

pub fn page_header_notices(s: &State, ui: &Ui) -> Vec<El> {
    let mut out = Vec::new();
    if !lab_on(s) { return out; }
    if let Some(n) = restart_notice(s, ui) { out.push(n); }
    if let Some(msg) = &s.admin.restarting {
        out.push(notice(s, ui, "admin/server-control", msg, ui.t.text_secondary));
    }
    if let Some(msg) = &s.admin.status {
        out.push(notice(s, ui, "admin/status", msg, ui.accent()));
    }
    out
}

pub fn error_text(ui: &Ui, key: impl Into<String>, msg: &str) -> El {
    text(msg.to_owned()).key(key.into()).role("alert").font(SMALL).color(ui.danger()).wrap()
}

fn loading_bar(ui: &Ui, w: f32, h: f32) -> El {
    el().w(w).h(h).radius(h / 2.0).fill(ui.t.control_track)
}

/// First-ever visit with no cached snapshot: the page's header is already drawn by Settings,
/// and the body shows the same grouped-card shape as muted rows instead of a bare "Loading…".
fn page_skeleton(ui: &Ui) -> El {
    let t = &ui.t;
    let mut c = col().key("admin/page-skeleton").w_full().gap(20.0).instant_entrances();
    for g in 0..2usize {
        let mut card = col().key(format!("admin/page-skeleton/card/{g}")).w_full().radius(12.0).clip_rounded(12.0)
            .fill(settings::card_fill(ui)).border(1.0, settings::card_border(ui));
        let rows = if g == 0 { 4 } else { 3 };
        for r in 0..rows {
            if r > 0 {
                card = card.child(el().key(format!("admin/page-skeleton/div/{g}/{r}")).w_full().h(1.0)
                    .fill(t.separator).mx(settings::CARD_PX));
            }
            card = card.child(row().key(format!("admin/page-skeleton/row/{g}/{r}")).w_full()
                .px(settings::CARD_PX).py(15.0).gap(16.0).items_center()
                .child(col().gap(7.0).grow(1.0).shrink().min_w(0.0)
                    .child(row().h(16.0).items_center().child(loading_bar(ui, if r % 2 == 0 { 172.0 } else { 146.0 }, 11.0)))
                    .child(row().h(14.0).items_center().child(loading_bar(ui, if r % 2 == 0 { 270.0 } else { 324.0 }, 9.0))))
                .child(el().size(if r % 2 == 0 { 44.0 } else { 92.0 }, 24.0).radius(12.0).fill(t.control_track)));
        }
        c = c.child(col().key(format!("admin/page-skeleton/group/{g}")).w_full().gap(8.0)
            .child(row().h(16.0).px(2.0).items_center()
                .child(loading_bar(ui, if g == 0 { 110.0 } else { 88.0 }, 11.0)))
            .child(card));
    }
    c
}

pub fn loading_or_error(ui: &Ui, s: &State, page: AdminPage) -> Option<El> {
    if snapshot(s, page.loader_key()).is_none() {
        let key = snap_key(s, page.loader_key()).and_then(|k| s.admin.errors.get(&k).cloned());
        if let Some(e) = key {
            return Some(col().key("admin/page-error").w_full().py(24.0).items_center()
                .child(text(e).font(SMALL).color(ui.t.text_secondary).wrap()));
        }
        return Some(page_skeleton(ui));
    }
    None
}

pub fn format_ticks_duration(ticks: i64) -> String {
    let secs = (ticks / 10_000_000).max(0);
    if secs >= 3600 { format!("{}h {}m", secs / 3600, (secs % 3600) / 60) }
    else if secs >= 60 { format!("{}m {}s", secs / 60, secs % 60) }
    else { format!("{secs}s") }
}

pub fn parse_iso(s: &str) -> Option<i64> {
    // Expects YYYY-MM-DDTHH:MM(:SS(.f))?(Z|±..)
    if s.len() < 16 { return None; }
    let y: i64 = s.get(0..4)?.parse().ok()?;
    let mo: i64 = s.get(5..7)?.parse().ok()?;
    let d: i64 = s.get(8..10)?.parse().ok()?;
    let h: i64 = s.get(11..13)?.parse().ok()?;
    let mi: i64 = s.get(14..16)?.parse().ok()?;
    let sec: i64 = s.get(17..19).and_then(|x| x.parse().ok()).unwrap_or(0);
    let days = days_from_civil(y, mo, d);
    Some(days * 86400 + h * 3600 + mi * 60 + sec)
}

fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

pub fn rel_time(s: &str) -> String {
    let Some(t) = parse_iso(s) else { return s.to_string(); };
    if t <= 0 { return "—".into(); }
    let diff = (now() - t).max(0);
    if diff < 60 { "just now".into() }
    else if diff < 3600 { format!("{}m ago", diff / 60) }
    else if diff < 86400 { format!("{}h ago", diff / 3600) }
    else if diff < 86400 * 30 { format!("{}d ago", diff / 86400) }
    else if s.len() >= 10 { s[..10].to_string() } else { s.to_string() }
}

pub fn short_date(s: &str) -> String {
    let Some(t) = parse_iso(s) else { return s.to_string(); };
    if t <= 0 { return "—".into(); }
    // Civil date from unix seconds (UTC).
    let days = t.div_euclid(86400);
    let secs = t.rem_euclid(86400);
    let (y, m, d) = civil_from_days(days);
    let hh = secs / 3600;
    let mm = (secs % 3600) / 60;
    format!("{y:04}-{m:02}-{d:02} {hh:02}:{mm:02}")
}

fn civil_from_days(z: i64) -> (i64, i64, i64) {
    let z = z + 719468;
    let era = if z >= 0 { z } else { z - 146096 } / 146097;
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (if m <= 2 { y + 1 } else { y }, m, d)
}

pub fn format_bytes(n: i64) -> String {
    if n <= 0 { return "0 B".into(); }
    let units = ["B", "KB", "MB", "GB", "TB"];
    let mut v = n as f64;
    let mut i = 0;
    while v >= 1024.0 && i < units.len() - 1 { v /= 1024.0; i += 1; }
    if i == 0 { format!("{n} B") } else { format!("{v:.1} {}", units[i]) }
}

// ── Dialog / confirmations ──────────────────────────────────────────────────────────

pub fn open_confirm(s: &mut State, target: ConfirmTarget, tx: &mut Tx) {
    s.admin.confirm = Some(target);
    tx.focus_when_shown("admin-confirm/cancel", false);
}

pub fn confirm_meta(c: &ConfirmTarget) -> (String, String, String, &'static str) {
    match c {
        ConfirmTarget::RestartServer => ("Restart server?".into(), "The server will stop serving for a moment and restart. Anyone watching will be disconnected.".into(), "Restart".into(), "Restart"),
        ConfirmTarget::ShutdownServer => ("Shutdown server?".into(), "The server will stop completely until it is started again on its host.".into(), "Shut Down".into(), "Shut Down"),
        ConfirmTarget::DeleteUser { name, .. } => (format!("Delete “{name}”?"), "This deletes the account and its watch state on the server. It can't be undone.".into(), "Delete User".into(), "Delete User"),
        ConfirmTarget::DeleteLibrary { name } => (format!("Remove “{name}”?"), "The library is removed from the server. Media files on disk stay where they are.".into(), "Remove".into(), "Remove"),
        ConfirmTarget::DeleteDevice { name, .. } => (format!("Delete “{name}”?"), "The device is removed from the list. It can sign in again later.".into(), "Delete".into(), "Delete"),
        ConfirmTarget::DeleteAllDevices => ("Delete all devices?".into(), "Every device is removed from the list. Devices can sign in again later.".into(), "Delete All".into(), "Delete All"),
        ConfirmTarget::RevokeApiKey { app, .. } => (format!("Revoke the key for “{app}”?"), "Apps using this key lose access immediately. This can't be undone.".into(), "Revoke".into(), "Revoke"),
        ConfirmTarget::UninstallPlugin { name, .. } => (format!("Uninstall “{name}”?"), "The plugin and its files are removed from the server. It may need a restart to disappear completely.".into(), "Uninstall".into(), "Uninstall"),
        ConfirmTarget::RestoreBackup { date, .. } => (format!("Restore backup from {date}?"), "The server restarts and replaces its current data with this backup. Changes since then are lost.".into(), "Restore".into(), "Restore"),
        ConfirmTarget::CancelTask { name, .. } => (format!("Stop “{name}”?"), "Stopping a running task may leave its work incomplete until it runs again.".into(), "Stop Task".into(), "Stop Task"),
        ConfirmTarget::RemoveTrigger { name, .. } => (format!("Remove trigger from “{name}”?"), "The task won't run on this schedule any more.".into(), "Remove".into(), "Remove"),
        ConfirmTarget::RemoveSchedule { .. } => ("Remove access schedule?".into(), "The user will no longer be limited in this time window.".into(), "Remove".into(), "Remove"),
        ConfirmTarget::RemoveRepository { name, .. } => (format!("Remove repository “{name}”?"), "Plugins from this repository won't be offered in the catalogue.".into(), "Remove".into(), "Remove"),
        ConfirmTarget::RemoveSplash => ("Remove custom splash image?".into(), "The server returns to its default splash screen.".into(), "Remove".into(), "Remove"),
        ConfirmTarget::DeleteTuner { name, .. } => (format!("Remove tuner “{name}”?"), "The tuner is removed from Live TV. You can add it again later.".into(), "Remove".into(), "Remove"),
        ConfirmTarget::DeleteListingProvider { name, .. } => (format!("Remove guide provider “{name}”?"), "The guide provider is removed from Live TV. You can add it again later.".into(), "Remove".into(), "Remove"),
    }
}

pub fn dialog(s: &State, ui: &Ui, layer: &mut Vec<El>) {
    if !is_allowed(s) { return; }
    if let Some(name) = &s.admin.backup_info {
        use rune_kit_core::{Button, ButtonVariant, Dialog};
        let backup = snapshot(s, AdminPage::Backups.loader_key()).cloned().unwrap_or(json!({}));
        let list = backup.as_array().cloned().unwrap_or_default();
        let item = list.iter().find(|b| jstr(b, "Path") == *name).cloned().unwrap_or(Value::Null);
        let opts = item.get("Options").cloned().unwrap_or(Value::Null);
        let mut contents = Vec::new();
        for (key, label) in [("Database", "Database"), ("Metadata", "Metadata"), ("Subtitles", "Subtitles"), ("Trickplay", "Trickplay")] {
            if jbool(&opts, key) { contents.push(label); }
        }
        let detail = format!(
            "Created {}\nServer version {}\nBackup engine {}\nPath {}\nContents {}",
            short_date(&jstr(&item, "DateCreated")), jstr(&item, "ServerVersion"),
            jstr(&item, "BackupEngineVersion"), jstr(&item, "Path"),
            if contents.is_empty() { "None".into() } else { contents.join(", ") }
        );
        let actions = row().w_full().padding(16.0).gap(8.0).justify_end()
            .child(Button::new("Close").variant(ButtonVariant::Ghost)
                .on_press(|s: &mut State| s.admin.backup_info = None)
                .build(&ui.k).key("admin-backup-info/close"));
        Dialog::new("admin-backup-info", "Backup info")
            .description(detail).width(460.0).fit().open(true)
            .on_close(|s: &mut State| s.admin.backup_info = None)
            .child(actions).build(&ui.k, layer);
    }
    let Some(c) = s.admin.confirm.clone() else { return };
    use rune_kit_core::{Button, ButtonVariant, Dialog};
    let (title, desc, button_label, _) = confirm_meta(&c);
    let c_ok = c.clone();
    let actions = row().w_full().padding(16.0).gap(8.0).justify_end()
        .child(Button::new("Cancel").variant(ButtonVariant::Ghost)
            .on_press(|s: &mut State, tx: &mut Tx| {
                s.admin.confirm = None;
                tx.animated();
            }).build(&ui.k).key("admin-confirm/cancel"))
        .child(Button::new(button_label).variant(ButtonVariant::Danger)
            .on_press(move |s: &mut State, tx: &mut Tx| {
                s.admin.confirm = None;
                execute_confirm(s, &c_ok);
                tx.animated();
            }).build(&ui.k).key("admin-confirm/confirm"));
    Dialog::new("admin-confirm", title)
        .description(desc)
        .width(430.0).fit().open(true)
        .on_close(|s: &mut State| s.admin.confirm = None)
        .child(actions).build(&ui.k, layer);
}

pub(crate) fn execute_confirm(s: &mut State, c: &ConfirmTarget) {
    match c {
        ConfirmTarget::RestartServer => {
            s.admin.restarting = Some("Restart requested. The server may be unavailable for a moment.".into());
            mutate(s, "server-restart", "row/admin-restart", |session| {
                send(session, "POST", "/System/Restart", None).map(|_| Value::Null)
            }, |s, r| {
                if let Err(e) = r {
                    if e.status.is_some() { s.admin.restarting = None; }
                } else {
                    s.admin.status = Some("Restart requested.".into());
                    ensure_system(s);
                }
            });
        }
        ConfirmTarget::ShutdownServer => {
            s.admin.restarting = Some("Shutdown requested.".into());
            mutate(s, "server-shutdown", "row/admin-shutdown", |session| {
                send(session, "POST", "/System/Shutdown", None).map(|_| Value::Null)
            }, |s, r| {
                if let Err(e) = r {
                    if e.status.is_some() { s.admin.restarting = None; }
                } else {
                    s.admin.status = Some("Shutdown requested.".into());
                }
            });
        }
        ConfirmTarget::DeleteUser { id, .. } => {
            let id = id.clone();
            mutate(s, &format!("delete-user-{id}"), "page/users", move |session| {
                send(session, "DELETE", &format!("/Users/{}", urlencode(&id)), None)
            }, |s, r| {
                if r.is_ok() {
                    if s.admin.users_detail.is_some() { s.admin.users_detail = None; s.admin.user_prefs = false; }
                    ensure_page(s, AdminPage::Users);
                }
            });
        }
        ConfirmTarget::DeleteLibrary { name } => {
            let name = name.clone();
            mutate(s, &format!("delete-lib-{name}"), "page/libraries", move |session| {
                send(session, "DELETE", &format!("/Library/VirtualFolders?name={}&refreshLibrary=true", urlencode(&name)), None)
            }, |s, r| {
                if r.is_ok() { ensure_page(s, AdminPage::Libraries); }
            });
        }
        ConfirmTarget::DeleteDevice { id, .. } => {
            let id = id.clone();
            mutate(s, &format!("delete-device-{id}"), "page/devices", move |session| {
                send(session, "DELETE", &format!("/Devices?id={}", urlencode(&id)), None)
            }, |s, r| { if r.is_ok() { ensure_page(s, AdminPage::Devices); } });
        }
        ConfirmTarget::DeleteAllDevices => {
            mutate(s, "delete-all-devices", "page/devices", |session| {
                let devices = get(session, "/Devices")?;
                let items = devices.get("Items").and_then(Value::as_array).cloned().unwrap_or_default();
                let mut first_err: Option<AdminError> = None;
                for d in items {
                    if let Some(id) = d.get("Id").and_then(Value::as_str) {
                        if let Err(e) = send(session, "DELETE", &format!("/Devices?id={}", urlencode(id)), None) {
                            if first_err.is_none() { first_err = Some(e); }
                        }
                    }
                }
                match first_err { Some(e) => Err(e), None => Ok(Value::Null) }
            }, |s, r| { if r.is_ok() { ensure_page(s, AdminPage::Devices); } });
        }
        ConfirmTarget::RevokeApiKey { key, .. } => {
            let key = key.clone();
            let key_work = key.clone();
            mutate(s, &format!("revoke-key-{key}"), "page/keys", move |session| {
                send(session, "DELETE", &format!("/Auth/Keys/{}", urlencode(&key_work)), None)
            }, move |s, r| {
                if r.is_ok() {
                    if s.admin.revealed.as_ref().is_some_and(|(_, k)| k == &key) { s.admin.revealed = None; }
                    ensure_page(s, AdminPage::ApiKeys);
                }
            });
        }
        ConfirmTarget::UninstallPlugin { id, version, .. } => {
            let id = id.clone(); let version = version.clone();
            mutate(s, &format!("uninstall-{id}"), "page/plugins", move |session| {
                send(session, "DELETE", &format!("/Plugins/{}/{}", urlencode(&id), urlencode(&version)), None)
            }, |s, r| { if r.is_ok() { ensure_page(s, AdminPage::Plugins); } });
        }
        ConfirmTarget::RestoreBackup { archive, .. } => {
            let archive = archive.clone();
            mutate(s, &format!("restore-{archive}"), "page/backups", move |session| {
                send(session, "POST", "/Backup/Restore", Some(&json!({"ArchiveFileName": archive})))
            }, |s, r| {
                if r.is_ok() {
                    s.admin.status = Some("Restore started. The server will restart.".into());
                    ensure_system(s);
                }
            });
        }
        ConfirmTarget::CancelTask { id, .. } => {
            let id = id.clone();
            mutate(s, &format!("cancel-task-{id}"), "page/tasks", move |session| {
                send(session, "DELETE", &format!("/ScheduledTasks/Running/{}", urlencode(&id)), None)
            }, |s, r| { if r.is_ok() { ensure_page(s, AdminPage::Tasks); } });
        }
        ConfirmTarget::RemoveTrigger { task, index, .. } => {
            let task = task.clone(); let index = *index;
            let task_work = task.clone();
            mutate(s, &format!("trigger-{task}"), "page/tasks", move |session| {
                let fresh = get(session, &format!("/ScheduledTasks/{}", urlencode(&task_work)))?;
                let mut triggers = fresh.get("Triggers").and_then(Value::as_array).cloned().unwrap_or_default();
                if index < triggers.len() { triggers.remove(index); } else { return Err(AdminError::status(404)); }
                send(session, "POST", &format!("/ScheduledTasks/{}/Triggers", urlencode(&task_work)), Some(&json!(triggers)))?;
                Ok(json!({"triggers": triggers}))
            }, move |s, r| {
                if let Ok(v) = r {
                    update_task_triggers(s, &task, v["triggers"].clone());
                }
            });
        }
        ConfirmTarget::RemoveSchedule { user, index } => {
            let user = user.clone(); let index = *index;
            let user_work = user.clone();
            let err_key = format!("row/policy::{}::AccessSchedules", user);
            mutate(s, &format!("schedule-{user}"), &err_key, move |session| {
                let mut fresh = get(session, &format!("/Users/{}", urlencode(&user_work)))?;
                let mut arr = fresh["Policy"]["AccessSchedules"].as_array().cloned().unwrap_or_default();
                if index < arr.len() { arr.remove(index); }
                fresh["Policy"]["AccessSchedules"] = json!(arr);
                let policy = fresh["Policy"].clone();
                send(session, "POST", &format!("/Users/{}/Policy", urlencode(&user_work)), Some(&policy))?;
                Ok(fresh)
            }, move |s, r| {
                if let Ok(u) = r { update_user_local(s, &user, &u); }
            });
        }
        ConfirmTarget::RemoveRepository { url, .. } => {
            let url = url.clone();
            mutate(s, &format!("repo-{url}"), "page/plugins", move |session| {
                let fresh = get(session, "/Repositories")?;
                let list: Vec<Value> = fresh.as_array().cloned().unwrap_or_default().into_iter()
                    .filter(|r| r.get("Url").and_then(Value::as_str) != Some(url.as_str())).collect();
                send(session, "POST", "/Repositories", Some(&json!(list)))?;
                Ok(json!(list))
            }, |s, r| {
                if let Ok(list) = r {
                    let mut p = snapshot(s, AdminPage::Plugins.loader_key()).cloned().unwrap_or(json!({}));
                    p["repos"] = list;
                    put_snapshot(s, AdminPage::Plugins.loader_key(), p);
                }
            });
        }
        ConfirmTarget::RemoveSplash => {
            mutate(s, "remove-splash", "row/general-splash", |session| {
                send(session, "DELETE", "/Branding/Splashscreen", None)
            }, |s, r| {
                if r.is_ok() { s.admin.status = Some("Custom splash image removed.".into()); }
            });
        }
        ConfirmTarget::DeleteTuner { id, .. } => {
            let id = id.clone();
            mutate(s, &format!("delete-tuner-{id}"), "page/livetv", move |session| {
                send(session, "DELETE", &format!("/LiveTv/TunerHosts?id={}", urlencode(&id)), None)
            }, |s, r| { if r.is_ok() { ensure_page_reload(s, AdminPage::LiveTv); } });
        }
        ConfirmTarget::DeleteListingProvider { id, .. } => {
            let id = id.clone();
            mutate(s, &format!("delete-provider-{id}"), "page/livetv", move |session| {
                send(session, "DELETE", &format!("/LiveTv/ListingProviders?id={}", urlencode(&id)), None)
            }, |s, r| { if r.is_ok() { ensure_page_reload(s, AdminPage::LiveTv); } });
        }
    }
}

pub fn update_task_triggers(s: &mut State, task_id: &str, triggers: Value) {
    if let Some(key) = snap_key(s, AdminPage::Tasks.loader_key()) {
        if let Some(snap) = s.admin.cache.snapshots.get_mut(&key) {
            if let Some(arr) = snap.value.get_mut("tasks").and_then(Value::as_array_mut) {
                for t in arr.iter_mut() {
                    if t.get("Id").and_then(Value::as_str) == Some(task_id) {
                        t["Triggers"] = triggers.clone();
                    }
                }
            }
        }
    }
    let name = format!("task|{task_id}");
    if let Some(key) = snap_key(s, &name) {
        if let Some(snap) = s.admin.cache.snapshots.get_mut(&key) {
            snap.value["Triggers"] = triggers;
        }
    }
    persist(s);
}

// ── Logs ────────────────────────────────────────────────────────────────────────────

pub fn open_log(s: &mut State, name: &str) {
    s.admin.log_open = Some(name.to_string());
    s.admin.log_page = 0;
    ensure_log(s, name);
}

pub fn ensure_log(s: &mut State, name: &str) {
    if s.admin.log_data.contains_key(name) || s.admin.log_fresh.contains(name) { return; }
    if s.admin.busy.contains(&format!("log-{name}")) { return; }
    if s.session.is_none() { return; }
    s.admin.log_fresh.insert(name.to_string());
    let path = format!("/System/Logs/Log?name={}", urlencode(name));
    let name2 = name.to_string();
    task(s, "admin-log", move |session| get_text(session, &path), move |s, _tx, r| {
        s.admin.log_fresh.remove(&name2);
        let view = match r {
            Ok(text) => LogView { lines: text.lines().map(String::from).collect(), error: None },
            Err(e) => LogView { lines: Vec::new(), error: Some(friendly(&e)) },
        };
        s.admin.log_data.insert(name2.clone(), view);
        s.admin.log_page = usize::MAX; // clamp to last page on render
    });
}

pub fn reload_log(s: &mut State, name: &str) {
    s.admin.log_data.remove(name);
    ensure_log(s, name);
}

// ── Edit form helpers ───────────────────────────────────────────────────────────────

pub fn begin_edit(s: &mut State, key: &str, value: &str, tx: &mut Tx) {
    s.admin.set_input(&format!("edit-{key}"), value);
    s.admin.inputs.insert(format!("edit-target"), TextEdit::new(key));
    tx.focus_when_shown(format!("input/edit-{key}"), false);
}

pub fn end_edit(s: &mut State) {
    let key = s.admin.input("edit-target").text.clone();
    s.admin.inputs.remove("edit-target");
    if !key.is_empty() { s.admin.dirty.remove(&format!("edit-{key}")); }
}

pub fn editing(s: &State, key: &str) -> bool {
    s.admin.input("edit-target").text == key
}

pub fn edit_input(s: &State, ui: &Ui, input_key: &str, placeholder: &str) -> El {
    let field_key = format!("input/{input_key}");
    let ik = input_key.to_string();
    let edit = s.admin.input(input_key);
    text_input(edit, settings::CONTROL).key(field_key).label(placeholder)
        .placeholder(placeholder, ui.t.text_secondary).color(ui.t.text)
        .on_edit(move |s: &mut State| s.admin.input_mut(&ik))
        .single_line().w(120.0).h(32.0).px(10.0).align_y(rune::Align::Center).radius(8.0)
        .fill(settings::select_fill(ui)).border(1.0, settings::select_border(ui))
}

pub fn edit_input_seeded(s: &State, ui: &Ui, input_key: &str, seed: &str, placeholder: &str) -> El {
    let _ = seed;
    edit_input(s, ui, input_key, placeholder)
}

pub fn display_edit(s: &State, ui: &Ui, key: impl Into<String>, title: &str, detail: &str, value: &str, multiline: bool, secure: bool, save: impl Fn(&mut State, String, &mut Tx) + 'static) -> El {
    let key: String = key.into();
    let edit_key = format!("edit-{key}");
    let save = std::rc::Rc::new(save);
    let field_key = format!("input/{edit_key}");
    let edit = s.admin.input(&edit_key);
    let input_k = edit_key.clone();
    let mut field = text_input(edit, settings::CONTROL).key(field_key.clone()).label(title)
        .placeholder(title, ui.t.text_secondary).color(ui.t.text)
        .on_edit(move |s: &mut State| s.admin.input_mut(&input_k))
        .fill(settings::select_fill(ui)).border(1.0, settings::select_border(ui));
    if secure { field = field.secure(); }
    let field = if multiline { field.w(280.0).h(92.0).px(10.0).py(8.0).radius(8.0) }
        else { field.single_line().w(210.0).h(32.0).px(10.0).align_y(rune::Align::Center).radius(8.0) };
    let submit_k = edit_key.clone();
    let save_submit = save.clone();
    let field = field.on_submit(move |s: &mut State, tx: &mut Tx| {
        let v = s.admin.input(&submit_k).text.clone();
        save_submit(s, v, tx);
        tx.instant();
    });
    let press_k = edit_key.clone();
    let save_press = save.clone();
    let save_btn = settings::action_link(ui, format!("{field_key}/save"), "Save", ui.accent(), move |s: &mut State, tx: &mut Tx| {
        let v = s.admin.input(&press_k).text.clone();
        save_press(s, v, tx);
        end_edit(s);
        tx.instant();
    });
    let cancel = settings::action_link(ui, format!("{field_key}/cancel"), "Cancel", ui.t.text_secondary, move |s: &mut State, tx: &mut Tx| {
        end_edit(s);
        tx.instant();
    });
    let control = row().gap(8.0).items_center().child(field).child(save_btn).child(cancel);
    let err_key = format!("row/{key}");
    let err = s.admin.error(&err_key).or_else(|| s.admin.error(&key));
    field_row(ui, key, title, detail, Some(control), err)
}

pub fn edit_button(_ui: &Ui, key: impl Into<String>, value: Option<(String, String)>, on_edit: impl Fn(&mut State, &mut Tx) + 'static) -> El {
    let key = key.into();
    let mut control = row().gap(10.0).items_center();
    if let Some((label, btn_key)) = value { control = control.child(text(label).font(SMALL).color(_ui.t.text_secondary).truncate()); let _ = btn_key; }
    control.child(settings::action_link(_ui, format!("{key}/edit"), "Edit", _ui.accent(), move |s: &mut State, tx: &mut Tx| on_edit(s, tx)))
}

// ── Content entry ───────────────────────────────────────────────────────────────────

pub fn content(s: &State, ui: &Ui, page: AdminPage) -> (String, String, Option<El>, El) {
    crate::admin_pages::content(s, ui, page)
}


// ── Headless scene helpers ──────────────────────────────────────────────────────────

pub fn scene_open_user(s: &mut State, uid: &str, tab: usize) {
    open_page(s, AdminPage::Users);
    s.admin.users_detail = Some(uid.to_string());
    s.admin.set_user_tab(tab);
    s.admin.user_prefs = false;
    s.admin.errors.clear();
    ensure_user(s, uid);
    prepare_inputs(s, AdminPage::Users);
}

pub fn scene_user_prefs(s: &mut State, uid: &str) {
    scene_open_user(s, uid, 0);
    s.admin.user_prefs = true;
    prepare_inputs(s, AdminPage::Users);
}

pub fn scene_set_tab(s: &mut State, page: AdminPage, tab: usize) {
    s.admin.set_tab(page, tab);
    prepare_inputs(s, page);
}

pub fn scene_open_library(s: &mut State, id: &str) {
    open_page(s, AdminPage::Libraries);
    s.admin.library_detail = Some(id.to_string());
    prepare_inputs(s, AdminPage::Libraries);
}

pub fn scene_open_task(s: &mut State, id: &str) {
    open_page(s, AdminPage::Tasks);
    s.admin.task_detail = Some(id.to_string());
    ensure_task(s, id);
}

pub fn scene_open_log(s: &mut State, name: &str) {
    open_page(s, AdminPage::Logs);
    open_log(s, name);
}

// Keep imports referenced that are used by pages through this module.
#[allow(dead_code)] fn _keep(_: &Icon, _: &Link, _: &Span, _: ScrollSpec, _: Spring, _: Transition, _: Color) {}
