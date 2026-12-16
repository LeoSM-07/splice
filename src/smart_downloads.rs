//! Smart Downloads and Travel mode (macOS downloads, behind the Smart Downloads lab).
//!
//! Smart Downloads keeps the next N unwatched episodes (1–5, default 2) of shows you opt in to
//! (or, with the global default on, shows you're watching) downloaded. It syncs on launch, on a
//! ~15 minute tick, and right after playback ends or an item is marked watched. Watched episodes
//! of a smart show are deleted locally (even if downloaded by hand, as the show is smart-managed);
//! manual downloads of other shows are never touched. Automatic sync can wait for AC power.
//! Settings live in `smart.json` beside the profile's downloads index, so they're per profile.
//!
//! Travel mode ("Download for a trip…") builds a download plan from the server in priority order —
//! Continue Watching, next episodes of in-progress shows, favourites, recent additions — and
//! queues the items that fit the chosen budget through the existing download queue/worker.
//! Sizes are the server-reported MediaSource `Size`, or bitrate × runtime for transcoded
//! (reduced-quality) downloads.

use crate::api::{self, Episode, Info, Item};
use crate::downloads::{self as dl, Entry, Status};
use crate::labs::{self, Lab};
use crate::popover;
use crate::view::{BODY, SMALL, Ui};
use crate::State;
use rune::tok::TextStyle;
use rune::{Align, Color, Cursor, El, ScrollSpec, Side, Tx, col, el, icon, row, text};
use rune_kit_core::{Button, ButtonVariant, Dialog};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{Duration, Instant};

const TICK: Duration = Duration::from_secs(15 * 60);
/// Automatic (non-forced) syncs wait a few seconds between triggers.
const DEBOUNCE: Duration = Duration::from_secs(6);
const DEFAULT_KEEP: u32 = 2;

fn default_keep() -> u32 { DEFAULT_KEEP }
fn default_true() -> bool { true }

/// A show's Smart Downloads rule. Absent from `shows` means "follow the global default"; a rule
/// with `enabled: false` is a show the person turned off (it stays off even when the default is on).
#[derive(Clone, Debug, Serialize, Deserialize, Default)]
pub struct ShowRule {
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub enabled: bool,
}

/// The per-profile Smart Downloads / Travel settings, saved in `smart.json`.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Settings {
    /// Global default: smart-download shows you're watching automatically (until turned off per show).
    #[serde(default)]
    pub default_on: bool,
    /// How many upcoming unwatched episodes to keep (1–5).
    #[serde(default = "default_keep")]
    pub keep: u32,
    /// Only sync while the Mac is on AC power (battery/metered connections skip automatic sync).
    #[serde(default = "default_true")]
    pub only_power: bool,
    /// Per-show rules, keyed by series id.
    #[serde(default)]
    pub shows: HashMap<String, ShowRule>,
}

impl Default for Settings {
    fn default() -> Self {
        Settings { default_on: false, keep: DEFAULT_KEEP, only_power: true, shows: HashMap::new() }
    }
}

impl Settings {
    pub fn keep_count(&self) -> usize { self.keep.clamp(1, 5) as usize }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Quality { Original, P1080, P720, P480 }

impl Quality {
    pub const ALL: [Quality; 4] = [Quality::Original, Quality::P1080, Quality::P720, Quality::P480];
    pub fn label(self) -> &'static str {
        match self { Quality::Original => "Original", Quality::P1080 => "1080p", Quality::P720 => "720p", Quality::P480 => "480p" }
    }
    pub fn height(self) -> Option<u32> {
        match self { Quality::Original => None, Quality::P1080 => Some(1080), Quality::P720 => Some(720), Quality::P480 => Some(480) }
    }
    pub fn bitrate(self) -> Option<u64> {
        self.height().map(api::quality_bitrate)
    }
}

pub const BUDGETS: [u32; 4] = [5, 10, 20, 50];

#[derive(Clone)]
pub struct PlanItem {
    pub entry: Entry,
    pub size: u64,
    pub group: &'static str,
}

/// A travel plan shown before anything is queued.
#[derive(Clone)]
pub struct Plan {
    pub items: Vec<PlanItem>,
    pub total: u64,
    pub budget: u64,
    pub budget_gb: u32,
    pub candidates: usize,
    pub truncated: bool,
    pub quality: Quality,
}

impl Plan {
    pub fn summary(&self) -> String {
        format!("{} {} · {}", self.items.len(), if self.items.len() == 1 { "item" } else { "items" }, dl::size(self.total))
    }
    /// (group, count, bytes) in priority order.
    pub fn groups(&self) -> Vec<(&'static str, usize, u64)> {
        let mut out: Vec<(&'static str, usize, u64)> = Vec::new();
        for it in &self.items {
            match out.iter_mut().find(|g| g.0 == it.group) {
                Some(g) => { g.1 += 1; g.2 += it.size; }
                None => out.push((it.group, 1, it.size)),
            }
        }
        out
    }
}

#[derive(Clone)]
pub enum Stage {
    Config,
    Working,
    Plan,
    Failed(String),
}

/// The open "Download for a trip…" dialog.
pub struct Travel {
    pub budget_gb: u32,
    pub quality: Quality,
    pub stage: Stage,
    pub plan: Option<Plan>,
}

pub struct Smart {
    pub settings: Settings,
    pub syncing: bool,
    pub last_sync: Option<Instant>,
    pub last_tick: Option<Instant>,
    pub message: Option<String>,
    pub travel: Option<Travel>,
    /// Whether the header button's Smart Downloads popover is open.
    pub panel_open: bool,
}

impl Default for Smart {
    fn default() -> Self {
        Smart { settings: Settings::default(), syncing: false, last_sync: None, last_tick: None, message: None, travel: None, panel_open: false }
    }
}

fn smart_path(s: &State) -> Option<PathBuf> { s.dl.dir().map(|d| d.join("smart.json")) }

fn save_settings(s: &State) {
    let Some(path) = smart_path(s) else { return };
    let bytes = serde_json::to_vec_pretty(&s.smart.settings).unwrap_or_default();
    let tmp = path.with_extension("json.tmp");
    if std::fs::write(&tmp, &bytes).is_ok() {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600));
        }
        let _ = std::fs::rename(&tmp, &path);
    }
}

/// Clears the smart flag from every entry (lab off / turned off): the files stay as normal
/// downloads and are no longer managed or labelled "Smart".
fn demote_smart(s: &mut State) -> bool {
    let mut changed = false;
    for e in &mut s.dl.entries {
        if e.smart { e.smart = false; changed = true; }
    }
    if changed { dl::persist(s); }
    changed
}

fn lab_on(s: &State) -> bool { labs::enabled(s, Lab::SmartDownloads) }

/// Loads this profile's settings, then (when the lab is on) starts the launch sync. With the lab
/// off, existing smart downloads become ordinary downloads.
pub fn open(s: &mut State) {
    s.smart = Smart::default();
    if let Some(path) = smart_path(s)
        && let Ok(bytes) = std::fs::read(path)
        && let Ok(settings) = serde_json::from_slice::<Settings>(&bytes)
    {
        s.smart.settings = settings;
    }
    if !lab_on(s) {
        demote_smart(s);
        return;
    }
    request_sync(s, true);
}

pub fn close(s: &mut State) { s.smart = Smart::default(); }

/// Called from the app's poll on every frame: every ~15 minutes triggers a sync, and if the lab
/// was switched off while smart downloads exist their files become ordinary downloads.
pub fn tick(s: &mut State, tx: &mut Tx) -> bool {
    if !lab_on(s) {
        let changed = demote_smart(s);
        s.smart.travel = None;
        if changed { tx.animated(); }
        return changed;
    }
    if s.screen != crate::Screen::Main || s.offline { return false; }
    if s.smart.last_tick.is_none_or(|t| t.elapsed() >= TICK) {
        s.smart.last_tick = Some(Instant::now());
        request_sync(s, false);
    }
    false
}

/// After playback ends / an item is marked watched: sync now (the watched episode goes, the next
/// unwatched one is fetched).
pub fn after_playback(s: &mut State) {
    if !lab_on(s) { return; }
    request_sync(s, true);
}

/// Whether the computer is on AC power (cached briefly; a failed query counts as on power).
#[cfg(target_os = "windows")]
fn on_power() -> bool {
    static CACHE: Mutex<Option<(Instant, bool)>> = Mutex::new(None);
    if let Ok(g) = CACHE.lock()
        && let Some((at, v)) = *g
        && at.elapsed() < Duration::from_secs(20)
    {
        return v;
    }
    let ok = {
        use windows_sys::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
        let mut status: SYSTEM_POWER_STATUS = unsafe { std::mem::zeroed() };
        // SAFETY: `status` is a valid out-pointer for the call.
        let got = unsafe { GetSystemPowerStatus(&mut status) } != 0;
        // ACLineStatus: 0 = offline (battery), 1 = online (AC), 255 = unknown.
        if got && status.ACLineStatus != 255 { status.ACLineStatus == 1 } else { true }
    };
    if let Ok(mut g) = CACHE.lock() { *g = Some((Instant::now(), ok)); }
    ok
}

/// Whether the computer is on AC power (cached briefly; `pmset` missing counts as on power).
#[cfg(not(target_os = "windows"))]
fn on_power() -> bool {
    static CACHE: Mutex<Option<(Instant, bool)>> = Mutex::new(None);
    if let Ok(g) = CACHE.lock()
        && let Some((at, v)) = *g
        && at.elapsed() < Duration::from_secs(20)
    {
        return v;
    }
    let ok = std::process::Command::new("pmset").args(["-g", "batt"]).output()
        .map(|o| String::from_utf8_lossy(&o.stdout).contains("AC Power")).unwrap_or(true);
    if let Ok(mut g) = CACHE.lock() { *g = Some((Instant::now(), ok)); }
    ok
}

// ── Settings / show rules ─────────────────────────────────────────────────────────────

pub fn show_on(s: &State, series_id: &str) -> bool {
    match s.smart.settings.shows.get(series_id) {
        Some(r) => r.enabled,
        None => s.smart.settings.default_on,
    }
}

/// The shows Smart Downloads is managing (explicit rules on, plus shows with smart entries).
pub fn enabled_shows(s: &State) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    let mut add = |id: &str, title: &str| {
        if !out.iter().any(|x| x.0 == id) { out.push((id.to_string(), title.to_string())); }
    };
    for (id, rule) in &s.smart.settings.shows {
        if rule.enabled { add(id, if rule.title.is_empty() { id } else { &rule.title }); }
    }
    for e in &s.dl.entries {
        if !e.smart { continue; }
        if let Some(id) = &e.series_id
            && s.smart.settings.shows.get(id).is_none_or(|r| r.enabled)
        {
            add(id, if e.series.is_empty() { id } else { &e.series });
        }
    }
    out.sort_by(|a, b| a.1.to_lowercase().cmp(&b.1.to_lowercase()));
    out
}

/// Turns Smart Downloads on/off for one show. Turning it off leaves finished smart downloads as
/// ordinary downloads and cancels any smart downloads of the show still queued.
pub fn set_show(s: &mut State, series_id: &str, title: &str, on: bool) {
    if !lab_on(s) { return; }
    let rule = s.smart.settings.shows.entry(series_id.to_string()).or_default();
    rule.enabled = on;
    if !title.is_empty() { rule.title = title.to_string(); }
    save_settings(s);
    if !on {
        let cancel: Vec<String> = s.dl.entries.iter()
            .filter(|e| e.series_id.as_deref() == Some(series_id) && e.smart && e.status != Status::Done)
            .map(|e| e.id.clone()).collect();
        for e in &mut s.dl.entries {
            if e.series_id.as_deref() == Some(series_id) && e.smart && e.status == Status::Done {
                e.smart = false;
            }
        }
        dl::persist(s);
        if !cancel.is_empty() { dl::remove(s, &cancel); }
        s.smart.message = Some("Smart Downloads is off for this show".into());
    } else {
        request_sync(s, true);
    }
}

pub fn toggle_show(s: &mut State, series_id: &str, title: &str) {
    let on = !show_on(s, series_id);
    set_show(s, series_id, title, on);
}

/// Global default: smart-download the shows currently being watched (until turned off per show).
pub fn set_default(s: &mut State, on: bool) {
    if s.smart.settings.default_on == on { return; }
    s.smart.settings.default_on = on;
    save_settings(s);
    if on {
        request_sync(s, true);
    } else {
        // Shows that were only on through the default stop being managed.
        let implicit: Vec<(String, String)> = enabled_shows(s).into_iter()
            .filter(|(id, _)| s.smart.settings.shows.get(id).is_none_or(|r| !r.enabled))
            .collect();
        for (id, title) in implicit { set_show(s, &id, &title, false); }
        s.smart.message = None;
    }
}

pub fn set_only_power(s: &mut State, on: bool) {
    if s.smart.settings.only_power == on { return; }
    s.smart.settings.only_power = on;
    save_settings(s);
    request_sync(s, true);
}

pub fn set_keep(s: &mut State, n: u32) {
    let n = n.clamp(1, 5);
    if s.smart.settings.keep == n { return; }
    s.smart.settings.keep = n;
    save_settings(s);
    request_sync(s, true);
}

/// Picks a row from a show's Smart Downloads menu.
pub fn pick_menu(s: &mut State, series: Option<&str>, id: &str) {
    match id {
        "show-on" | "show-off" => if let Some(sid) = series {
            let title = s.smart.settings.shows.get(sid).map(|r| r.title.clone()).unwrap_or_default();
            let title = if title.is_empty() {
                s.dl.entries.iter().find(|e| e.series_id.as_deref() == Some(sid)).map(|e| e.series.clone()).unwrap_or_default()
            } else { title };
            set_show(s, sid, &title, id == "show-on");
        },
        _ => {}
    }
}

// ── Sync ───────────────────────────────────────────────────────────────────────────────

struct Have { id: String, series_id: Option<String>, smart: bool }

struct Outcome {
    add: Vec<Entry>,
    remove: Vec<String>,
    shows: usize,
}

/// Starts a sync if the lab is on, we're online and something is managed. Automatic calls are
/// debounced; `force` is used for launch, menu changes and playback ending.
pub fn request_sync(s: &mut State, force: bool) {
    if !lab_on(s) || s.offline || s.smart.syncing { return; }
    let Some(session) = s.session.clone() else { return };
    let settings = s.smart.settings.clone();
    let managed = settings.default_on
        || settings.shows.values().any(|r| r.enabled)
        || s.dl.entries.iter().any(|e| e.smart);
    if !managed {
        s.smart.message = None;
        return;
    }
    if !force && s.smart.last_sync.is_some_and(|t| t.elapsed() < DEBOUNCE) { return; }
    if settings.only_power && !on_power() {
        s.smart.message = Some("Paused on battery · syncs when on power".into());
        return;
    }
    s.smart.syncing = true;
    s.smart.last_sync = Some(Instant::now());
    let have: Vec<Have> = s.dl.entries.iter()
        .map(|e| Have { id: e.id.clone(), series_id: e.series_id.clone(), smart: e.smart })
        .collect();
    s.run(move || sync_work(&session, &settings, &have), |s, r| {
        s.smart.syncing = false;
        match r {
            Ok(out) => apply_sync(s, out),
            Err(e) => {
                if api::unreachable(&e) { dl::set_offline(s, true); }
                s.smart.message = Some(format!("Couldn't sync: {e}"));
            }
        }
    });
}

fn apply_sync(s: &mut State, out: Outcome) {
    if !lab_on(s) { demote_smart(s); return; }
    if !out.remove.is_empty() { dl::remove(s, &out.remove); }
    if !out.add.is_empty() { dl::add(s, out.add); }
    s.smart.message = if out.shows == 0 {
        None
    } else {
        Some(format!("Up to date · {} {}", out.shows, if out.shows == 1 { "show" } else { "shows" }))
    };
}

fn sync_work(session: &api::Session, settings: &Settings, have: &[Have]) -> Result<Outcome, String> {
    let keep = settings.keep_count();
    let mut show_ids: Vec<String> = Vec::new();
    let add_show = |id: &str, show_ids: &mut Vec<String>| {
        if !show_ids.iter().any(|x| x == id) { show_ids.push(id.to_string()); }
    };
    // Explicitly enabled shows.
    for (id, rule) in &settings.shows {
        if rule.enabled { add_show(id, &mut show_ids); }
    }
    // Shows that already have smart downloads (unless explicitly turned off).
    for e in have {
        if e.smart && let Some(sid) = &e.series_id
            && settings.shows.get(sid).is_none_or(|r| r.enabled)
        {
            add_show(sid, &mut show_ids);
        }
    }
    // Global default: the shows currently being watched (Continue Watching / Next Up).
    if settings.default_on {
        let rows = api::home(session)?;
        for (title, items) in rows.iter().take(2) {
            if title == "Recently Added" { continue; }
            for it in items {
                if let Some(sid) = &it.series_id
                    && settings.shows.get(sid).is_none_or(|r| r.enabled)
                {
                    add_show(sid, &mut show_ids);
                }
            }
        }
    }

    let mut outcome = Outcome { add: Vec::new(), remove: Vec::new(), shows: 0 };
    for sid in &show_ids {
        let info = match api::info(session, sid) {
            Ok(i) => i,
            Err(e) if api::unreachable(&e) => return Err(e),
            Err(_) => continue,
        };
        let seasons = match api::seasons(session, sid) {
            Ok(v) => v,
            Err(e) if api::unreachable(&e) => return Err(e),
            Err(_) => continue,
        };
        let mut eps: Vec<(String, Episode)> = Vec::new();
        let mut ok = true;
        for season in &seasons {
            match api::episodes(session, sid, &season.id) {
                Ok(list) => for e in list { eps.push((season.id.clone(), e)); },
                Err(e) if api::unreachable(&e) => return Err(e),
                Err(_) => ok = false,
            }
        }
        if !ok && eps.is_empty() { continue; }
        eps.sort_by_key(|(_, e)| (e.season.unwrap_or(0), e.number.unwrap_or(0)));
        outcome.shows += 1;

        let wanted: Vec<&(String, Episode)> = eps.iter().filter(|(_, e)| !e.played).take(keep).collect();
        let wanted_ids: HashSet<&str> = wanted.iter().map(|(_, e)| e.id.as_str()).collect();
        let played_ids: HashSet<&str> = eps.iter().filter(|(_, e)| e.played).map(|(_, e)| e.id.as_str()).collect();
        let known_ids: HashSet<&str> = eps.iter().map(|(_, e)| e.id.as_str()).collect();

        // Watched episodes of a smart show go, even manual ones; smart downloads beyond the
        // next N go too. Manual downloads of unwatched episodes are left alone.
        for e in have {
            if e.series_id.as_deref() != Some(sid.as_str()) { continue; }
            if played_ids.contains(e.id.as_str()) {
                outcome.remove.push(e.id.clone());
            } else if e.smart && known_ids.contains(e.id.as_str()) && !wanted_ids.contains(e.id.as_str()) {
                outcome.remove.push(e.id.clone());
            }
        }
        for (season_id, ep) in wanted {
            let present = have.iter().any(|e| e.id == ep.id && !outcome.remove.contains(&e.id));
            if present { continue; }
            let mut entry = dl::episode(&info, Some(season_id.clone()), ep);
            entry.smart = true;
            outcome.add.push(entry);
        }
    }
    Ok(outcome)
}

// ── Travel mode ────────────────────────────────────────────────────────────────────────

pub fn open_travel(s: &mut State) {
    if !lab_on(s) { return; }
    s.smart.panel_open = false;
    s.smart.travel = Some(Travel { budget_gb: 10, quality: Quality::Original, stage: Stage::Config, plan: None });
}

pub fn close_travel(s: &mut State) { s.smart.travel = None; }

/// Re-computes the plan against the server for the dialog's current budget/quality.
pub fn preview_plan(s: &mut State) {
    let Some(travel) = s.smart.travel.as_mut() else { return };
    let (budget_gb, quality) = (travel.budget_gb, travel.quality);
    travel.plan = None;
    let Some(session) = s.session.clone() else {
        travel.stage = Stage::Failed("Sign in to plan downloads.".into());
        return;
    };
    if s.offline {
        travel.stage = Stage::Failed("Connect to the server to plan a trip.".into());
        return;
    }
    travel.stage = Stage::Working;
    let have: HashSet<String> = s.dl.entries.iter().map(|e| e.id.clone()).collect();
    s.run(move || build_plan(&session, budget_gb, quality, &have), |s, r| {
        if let Err(e) = &r
            && api::unreachable(e) { dl::set_offline(s, true); }
        let Some(travel) = s.smart.travel.as_mut() else { return };
        match r {
            Ok(plan) => { travel.plan = Some(plan); travel.stage = Stage::Plan; }
            Err(e) => travel.stage = Stage::Failed(e),
        }
    });
}

/// Queues the confirmed plan through the existing download queue, then closes the dialog.
pub fn start_travel(s: &mut State) {
    let Some(travel) = s.smart.travel.take() else { return };
    let Some(plan) = travel.plan else { return };
    let entries: Vec<Entry> = plan.items.into_iter().map(|it| it.entry).collect();
    if !entries.is_empty() { dl::add(s, entries); }
}

#[derive(Clone)]
enum Cand {
    Movie(String),
    Episode { series_id: String, episode_id: String },
}

struct SeriesCache {
    info: HashMap<String, Info>,
    eps: HashMap<String, Vec<(String, Episode)>>,
}

impl SeriesCache {
    fn new() -> Self { SeriesCache { info: HashMap::new(), eps: HashMap::new() } }

    fn info(&mut self, session: &api::Session, id: &str) -> Result<Info, String> {
        if let Some(i) = self.info.get(id) { return Ok(i.clone()); }
        let i = api::info(session, id)?;
        self.info.insert(id.to_string(), i.clone());
        Ok(i)
    }

    fn episodes(&mut self, session: &api::Session, id: &str) -> Result<Vec<(String, Episode)>, String> {
        if let Some(list) = self.eps.get(id) { return Ok(list.clone()); }
        let seasons = api::seasons(session, id)?;
        let mut out: Vec<(String, Episode)> = Vec::new();
        for season in seasons {
            for e in api::episodes(session, id, &season.id)? {
                out.push((season.id.clone(), e));
            }
        }
        out.sort_by_key(|(_, e)| (e.season.unwrap_or(0), e.number.unwrap_or(0)));
        self.eps.insert(id.to_string(), out.clone());
        Ok(out)
    }

    /// The next episode of a show to watch: after an in-progress episode if there is one, else
    /// the first unwatched episode.
    fn next_episode(&mut self, session: &api::Session, id: &str) -> Result<Option<(String, Episode)>, String> {
        let eps = self.episodes(session, id)?;
        let in_progress = eps.iter().position(|(_, e)| !e.played && (e.resume > 0.0 || e.progress.unwrap_or(0.0) > 0.0));
        let next = match in_progress {
            Some(i) => eps.iter().skip(i + 1).find(|(_, e)| !e.played),
            None => eps.iter().find(|(_, e)| !e.played),
        };
        Ok(next.cloned())
    }

    fn find(&mut self, session: &api::Session, series_id: &str, episode_id: &str) -> Result<Option<(String, Episode)>, String> {
        Ok(self.episodes(session, series_id)?.into_iter().find(|(_, e)| e.id == episode_id))
    }
}

fn estimate_size(probe: &api::Probe, quality: Quality) -> u64 {
    let from_bitrate = || match (probe.bitrate, probe.runtime) {
        (Some(bps), Some(secs)) if secs > 0.0 => Some((bps as f64 * secs / 8.0) as u64),
        _ => None,
    };
    match (quality.bitrate(), probe.runtime) {
        (Some(bps), Some(secs)) if secs > 0.0 => (bps as f64 * secs / 8.0) as u64,
        _ => probe.size.or_else(from_bitrate).unwrap_or(0),
    }
}

fn build_plan(session: &api::Session, budget_gb: u32, quality: Quality, have: &HashSet<String>) -> Result<Plan, String> {
    let budget = budget_gb as u64 * 1_000_000_000;
    let home = api::home(session)?;
    let find_row = |name: &str, fallback: usize| -> Vec<Item> {
        home.iter().find(|(t, _)| t == name).or_else(|| home.get(fallback))
            .map(|(_, items)| items.clone()).unwrap_or_default()
    };
    let resume = find_row("Continue Watching", 0);
    let next_up = find_row("Next Up", 1);
    let latest = find_row("Recently Added", 2);

    let mut cache = SeriesCache::new();
    let mut cands: Vec<(Cand, &'static str)> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    let mut in_progress: Vec<String> = Vec::new();
    let add = |c: Cand, group: &'static str, cands: &mut Vec<(Cand, &'static str)>, seen: &mut HashSet<String>| {
        let id = match &c { Cand::Movie(id) => id.clone(), Cand::Episode { episode_id, .. } => episode_id.clone() };
        if have.contains(&id) || !seen.insert(id) { return; }
        cands.push((c, group));
    };

    // 1. Continue Watching.
    for it in &resume {
        match it.kind.as_str() {
            "Movie" => add(Cand::Movie(it.id.clone()), "Continue Watching", &mut cands, &mut seen),
            "Episode" => {
                if let Some(sid) = &it.series_id {
                    add(Cand::Episode { series_id: sid.clone(), episode_id: it.id.clone() }, "Continue Watching", &mut cands, &mut seen);
                    if !in_progress.contains(sid) { in_progress.push(sid.clone()); }
                }
            }
            _ => {}
        }
    }
    for it in &next_up {
        if let Some(sid) = &it.series_id
            && !in_progress.contains(sid) { in_progress.push(sid.clone()); }
    }

    // 2. Next episodes of in-progress shows.
    for sid in &in_progress {
        if let Ok(Some((_, ep))) = cache.next_episode(session, sid) {
            add(Cand::Episode { series_id: sid.clone(), episode_id: ep.id }, "Next episodes", &mut cands, &mut seen);
        }
    }

    // 3. Favourites / watchlist.
    let favs = api::favorites(session).unwrap_or_default();
    for it in &favs {
        match it.kind.as_str() {
            "Movie" => add(Cand::Movie(it.id.clone()), "Favourites", &mut cands, &mut seen),
            "Series" => if let Ok(Some((_, ep))) = cache.next_episode(session, &it.id) {
                add(Cand::Episode { series_id: it.id.clone(), episode_id: ep.id }, "Favourites", &mut cands, &mut seen);
            },
            _ => {}
        }
    }

    // 4. Recent additions.
    for it in &latest {
        match it.kind.as_str() {
            "Movie" => add(Cand::Movie(it.id.clone()), "Recently Added", &mut cands, &mut seen),
            "Series" => if let Ok(Some((_, ep))) = cache.next_episode(session, &it.id) {
                add(Cand::Episode { series_id: it.id.clone(), episode_id: ep.id }, "Recently Added", &mut cands, &mut seen);
            },
            _ => {}
        }
    }

    let candidates = cands.len();
    let mut items: Vec<PlanItem> = Vec::new();
    let mut total = 0u64;
    let mut truncated = false;
    for (cand, group) in cands {
        let mut entry = match &cand {
            Cand::Movie(id) => {
                let info = match cache.info(session, id) { Ok(i) => i, Err(e) if api::unreachable(&e) => return Err(e), Err(_) => continue };
                dl::movie(&info)
            }
            Cand::Episode { series_id, episode_id } => {
                let info = match cache.info(session, series_id) { Ok(i) => i, Err(e) if api::unreachable(&e) => return Err(e), Err(_) => continue };
                let found = match cache.find(session, series_id, episode_id) { Ok(Some(x)) => x, Ok(None) => continue, Err(e) if api::unreachable(&e) => return Err(e), Err(_) => continue };
                dl::episode(&info, Some(found.0), &found.1)
            }
        };
        let probe = match api::probe(session, &entry.id) { Ok(p) => p, Err(e) if api::unreachable(&e) => return Err(e), Err(_) => api::Probe::default() };
        let size = estimate_size(&probe, quality);
        if total + size > budget {
            truncated = true;
            break;
        }
        entry.total = size;
        entry.quality = quality.height();
        total += size;
        items.push(PlanItem { entry, size, group });
    }
    Ok(Plan { items, total, budget, budget_gb, candidates, truncated, quality })
}

// ── UI: Downloads page smart popover, menus and travel dialog ─────────────────────────

const PILL: TextStyle = TextStyle::new(10.5, 400.0);
const HINT: TextStyle = TextStyle::new(12.0, 400.0);
const ROW_TEXT: TextStyle = TextStyle::new(13.0, 400.0);
/// The trigger button's key, and the first control the popover focuses when it opens.
const TRIGGER: &str = "downloads/smart-global";
const PANEL: &str = "smartdl/panel";
const FIRST_CONTROL: &str = "smartdl/default";

/// A small "Smart" pill, shown on smart-downloaded entries and smart-managed shows.
pub fn smart_pill(ui: &Ui) -> El {
    row().h(18.0).px(6.0).items_center().radius(9.0).fill(ui.t.control_track).a11y_hidden()
        .child(text("Smart").font(PILL).color(ui.accent()))
}

pub fn show_menu_rows(s: &State, series_id: &str) -> Vec<crate::popover::Item> {
    let on = show_on(s, series_id);
    vec![
        if on { crate::popover::Item::new("show-off", "Turn off Smart Downloads") }
        else { crate::popover::Item::new("show-on", "Smart-download this show") },
    ]
}

/// Opens (or closes) the global Smart Downloads popover anchored to the Downloads page's header
/// button. Focus lands on its first control; Escape or a press outside closes it and returns focus
/// to the button.
pub fn toggle_global(s: &mut State, tx: &mut Tx) {
    if s.smart.panel_open {
        close_global(s, tx);
        return;
    }
    if !lab_on(s) || s.offline { return; }
    s.smart.panel_open = true;
    popover::opening(tx);
    let ring = tx.focus_visible();
    tx.focus_when_shown(FIRST_CONTROL, ring);
}

pub fn close_global(s: &mut State, tx: &mut Tx) {
    if !s.smart.panel_open { return; }
    s.smart.panel_open = false;
    popover::closing(tx);
    let ring = tx.focus_visible();
    tx.return_focus(TRIGGER, ring);
}

/// Opens a show's Smart Downloads menu anchored to its header control on the Downloads page.
pub fn open_show_menu(s: &mut State, tx: &mut Tx, anchor: &str, series_id: &str) {
    let rows = show_menu_rows(s, series_id);
    let menu = crate::popover::Menu::new("Smart Downloads", 240.0,
        crate::popover::Anchor::Element { key: anchor.to_owned(), side: Side::Bottom, align: Align::Start },
        rows).instant();
    crate::menu::open(s, menu, crate::menu::Action::Smart { series: Some(series_id.to_string()) }, tx);
}

fn setting_row(ui: &Ui, key: &str, title: &str, detail: &str, control: El) -> El {
    let t = &ui.t;
    row().key(key.to_owned()).w_full().px(popover::ROW_PX).py(10.0).gap(14.0).items_center()
        .child(col().gap(3.0).grow(1.0).shrink().min_w(0.0)
            .child(text(title.to_owned()).font(ROW_TEXT).color(popover::menu_text(t)).wrap())
            .child(text(detail.to_owned()).font(ROW_TEXT).color(t.text_secondary).wrap()))
        .child(control)
}

/// The 1–5 episode count as a compact segmented picker beside its setting row.
fn keep_control(ui: &Ui, current: u32) -> El {
    let t = &ui.t;
    let mut seg = row().key("smartdl/keep").gap(2.0).padding(2.0).radius(8.0).fill(t.control_track).items_center();
    for n in 1..=5u32 {
        let selected = current == n;
        let label = format!("{n} {}", if n == 1 { "episode" } else { "episodes" });
        let b = el().key(format!("smartdl/keep/{n}")).role("radio").label(label).checked(selected).focusable(true)
            .size(25.0, 25.0).center().radius(6.0).cursor(Cursor::Pointer)
            .fill(if selected { popover::menu_text(t) } else { Color::TRANSPARENT })
            .hover_fill(if selected { popover::menu_text(t).alpha(0.9) } else { popover::hover_bg(t) })
            .on_press(move |s: &mut State, tx: &mut Tx| { set_keep(s, n); tx.animated(); })
            .child(text(n.to_string()).font(TextStyle::new(12.8, 400.0))
                .color(if selected { popover::menu_bg(t) } else { t.text_secondary }));
        seg = seg.child(b);
    }
    seg
}

fn status_text(s: &State, shows: &[(String, String)]) -> String {
    let status = if s.smart.syncing {
        "Syncing…".to_string()
    } else if let Some(m) = &s.smart.message {
        if m.starts_with("Up to date") { "Up to date".to_string() } else { m.clone() }
    } else if shows.is_empty() {
        "Off".to_string()
    } else {
        "Up to date".to_string()
    };
    if shows.is_empty() { status }
    else { format!("{status} · {} {}", shows.len(), if shows.len() == 1 { "show" } else { "shows" }) }
}

/// The Downloads page's Smart Downloads popover: a short explanation and status, then every
/// setting as a row, then the shows currently managed.
pub fn overlay(s: &State, ui: &Ui, layer: &mut Vec<El>) {
    if !s.smart.panel_open || !lab_on(s) { return; }
    let t = &ui.t;
    let st = &s.smart.settings;
    let shows = enabled_shows(s);

    let keep = st.keep_count();
    let prose = format!("Keeps the next {keep} unwatched {} of shows you follow downloaded, so they're ready offline. It syncs at launch, every 15 minutes and after you finish an episode (waiting for AC power when “Only sync on power” is on) and removes episodes you've watched. Downloads you added by hand for other shows are never touched.", if keep == 1 { "episode" } else { "episodes" });
    let status = status_text(s, &shows);
    let failed = s.smart.message.as_deref().is_some_and(|m| m.starts_with("Couldn't"));
    let mut body = col().w_full()
        .child(col().w_full().mx(popover::INSET).px(popover::ROW_PX).pt(10.0).pb(9.0).gap(5.0)
            .child(text("Smart Downloads").font(popover::LABEL).color(popover::menu_text(t)).wrap())
            .child(text(prose).font(popover::LABEL).color(t.text_secondary).wrap())
            .child(text(status).font(popover::LABEL).color(if failed { ui.danger() } else { t.text_secondary }).wrap()))
        .child(popover::divider(t));

    let watch_switch = crate::switch::switch(ui, FIRST_CONTROL, st.default_on, "Shows I'm watching",
        |s: &mut State, on| set_default(s, on));
    let power_switch = crate::switch::switch(ui, "smartdl/power", st.only_power, "Only sync on power",
        |s: &mut State, on| set_only_power(s, on));
    let settings = col().w_full().mx(popover::INSET)
        .child(setting_row(ui, "smartdl/row/default", "Shows I'm watching",
            "Keep up with every show in Continue Watching and Next Up", watch_switch))
        .child(setting_row(ui, "smartdl/row/keep", "Episodes to keep",
            "Upcoming unwatched episodes for each show", keep_control(ui, st.keep)))
        .child(setting_row(ui, "smartdl/row/power", "Only sync on power",
            "Wait for AC power before fetching new episodes", power_switch));
    body = body.child(settings);

    if shows.is_empty() {
        body = body.child(col().w_full().mx(popover::INSET).px(popover::ROW_PX).pb(10.0)
            .child(text("Turn Smart Downloads on for a show from its page, or turn on “Shows I'm watching” to keep up with everything you're watching.")
                .font(popover::LABEL).color(t.text_secondary).wrap()));
    } else {
        let mut list = col().w_full();
        for (id, title) in &shows {
            let (sid, name) = (id.clone(), title.clone());
            let key = format!("smartdl/show/{sid}/off");
            let button = {
                let t = &ui.t;
                let (sid2, name2) = (sid.clone(), name.clone());
                el().key(key).role("button").label(format!("Turn off Smart Downloads for {name}")).focusable(true)
                    .px(7.0).py(4.0).radius(6.0).cursor(Cursor::Pointer)
                    .hover_fill(popover::hover_bg(t))
                    .on_press(move |s: &mut State, tx: &mut Tx| {
                        set_show(s, &sid2, &name2, false);
                        let ring = tx.focus_visible();
                        tx.focus_when_shown(FIRST_CONTROL, ring);
                        tx.animated();
                    })
                    .child(text("Turn off").font(TextStyle::new(12.5, 500.0)).color(t.text_secondary))
            };
            list = list.child(row().key(format!("smartdl/show/{id}")).w_full().px(popover::ROW_PX).py(7.0).gap(8.0).items_center()
                .child(smart_pill(ui))
                .child(text(title.clone()).font(ROW_TEXT).color(popover::menu_text(t)).truncate().grow(1.0).shrink().min_w(0.0))
                .child(button));
        }
        body = body.child(popover::divider(t)).child(col().w_full().mx(popover::INSET).pt(6.0).pb(4.0)
            .child(text("Shows").font(TextStyle::new(11.0, 600.0)).color(t.text_secondary).px(popover::ROW_PX).pb(4.0))
            .child(col().key("smartdl/shows").w_full().max_h(176.0).scroll(ScrollSpec::default()).scroll_margin(4.0).child(list)));
    }

    let panel = popover::surface::<State>(&ui.k, t, PANEL, "Smart Downloads", 384.0)
        .role("dialog").focusable(true)
        .modal_tx(true, close_global)
        .on_escape(close_global)
        .max_h((ui.h - 96.0).max(260.0)).scroll(ScrollSpec::default()).scroll_margin(4.0)
        .child(body);
    let placed = if ui.reduced {
        panel.anchored_fit(TRIGGER.to_owned(), Side::Bottom, Align::End, 7.0).anchored_round()
    } else {
        popover::place(panel, TRIGGER, Side::Bottom, Align::End, 7.0)
    };
    layer.push(placed);
}

/// The detail page's Auto-download button: narrower than Download Season (200) so the pair reads
/// as a clear toggle beside the action, with the same height, padding, radius and type.
const AUTO_BUTTON_W: f32 = 190.0;

/// The Smart Downloads opt-in control on a show's detail page.
pub fn detail_button(s: &State, ui: &Ui, info: &Info) -> El {
    let on = show_on(s, &info.id);
    let label = if on { "Auto-downloading" } else { "Auto-download" };
    let help = if on {
        "Auto-downloading: keeping the next episodes of this show downloaded automatically"
    } else {
        "Keep the next episodes of this show downloaded automatically"
    };
    let (id, title) = (info.id.clone(), info.title.clone());
    // Same component as Download Season (`view::button_icon_tinted`), a touch narrower so the
    // pair never shifts or outgrows its neighbour between the two states.
    crate::view::button_icon_tinted(ui, "detail/smart",
        Some(if on { &crate::icons::CHECK } else { &crate::icons::REFRESH }),
        label, false, on.then(|| ui.accent()))
        .w(AUTO_BUTTON_W).h(32.0).px(14.0).help(help).checked(on)
        .on_press(move |s: &mut State, tx: &mut Tx| { toggle_show(s, &id, &title); tx.animated(); })
}

fn choice_pill(ui: &Ui, key: String, label: &str, selected: bool, press: impl Fn(&mut State) + 'static) -> El {
    let t = &ui.t;
    el().key(key).role("button").label(label.to_owned()).checked(selected).focusable(true)
        .h(32.0).px(13.0).center().radius(8.0)
        .fill(if selected { t.text } else { t.control_off })
        .hover_fill(if selected { t.text.alpha(0.9) } else { t.hover })
        .cursor(Cursor::Pointer)
        .child(text(label.to_owned()).font(TextStyle::new(13.0, 400.0))
            .color(if selected { t.bg } else { t.text }))
        .on_press(move |s: &mut State, _: &mut Tx| press(s))
}

/// The "Download for a trip…" dialog: budget/quality picker, then the computed plan with a confirm.
pub fn dialog(s: &State, ui: &Ui, layer: &mut Vec<El>) {
    let Some(travel) = &s.smart.travel else { return };
    let t = &ui.t;
    let mut d = Dialog::new("travel/dialog", "Download for a trip")
        .width(520.0).fit().open(true).body_padded(true)
        .on_close(|s: &mut State| close_travel(s));
    let footer;
    match &travel.stage {
        Stage::Config => {
            let mut body = col().w_full().gap(14.0);
            body = body.child(text("Builds a download plan for being offline. It picks Continue Watching first, then next episodes of shows in progress, favourites and recent additions, in that order, and queues what fits in the size budget you choose. Titles already downloaded are skipped.")
                .font(SMALL).color(t.text_secondary).wrap());
            body = body.child(text("Size budget").font(TextStyle::new(12.5, 400.0)).color(t.text));
            let mut budgets = row().w_full().gap(8.0);
            for gb in BUDGETS {
                budgets = budgets.child(choice_pill(ui, format!("travel/budget/{gb}"), &format!("{gb} GB"), travel.budget_gb == gb, move |s| {
                    if let Some(tr) = s.smart.travel.as_mut() { tr.budget_gb = gb; tr.plan = None; tr.stage = Stage::Config; }
                }));
            }
            body = body.child(budgets);
            body = body.child(text("Quality").font(TextStyle::new(12.5, 400.0)).color(t.text));
            let mut qualities = row().w_full().gap(8.0);
            for q in Quality::ALL {
                qualities = qualities.child(choice_pill(ui, format!("travel/quality/{}", q.label()), q.label(), travel.quality == q, move |s| {
                    if let Some(tr) = s.smart.travel.as_mut() { tr.quality = q; tr.plan = None; tr.stage = Stage::Config; }
                }));
            }
            body = body.child(qualities);
            body = body.child(text(match travel.quality {
                Quality::Original => "Original downloads use the server-reported size. Already-downloaded titles are skipped.".to_string(),
                q => format!("{} downloads are transcoded by the server; sizes are estimates from bitrate × runtime. Already-downloaded titles are skipped.", q.label()),
            }).font(HINT).color(t.text_secondary).wrap());
            d = d.child(body);
            footer = row().w_full().gap(8.0).justify_end()
                .child(Button::new("Cancel").variant(ButtonVariant::Ghost).on_press(|s: &mut State| close_travel(s)).build(&ui.k).key("travel/cancel"))
                .child(Button::new("Show Plan").variant(ButtonVariant::Submit).press_on_return(true)
                    .on_press(|s: &mut State| preview_plan(s)).build(&ui.k).key("travel/plan").autofocus());
        }
        Stage::Working => {
            d = d.child(col().w_full().gap(8.0)
                .child(text("Planning downloads…").font(BODY).color(t.text))
                .child(text("Checking Continue Watching, in-progress shows, favourites and recent additions against the server.")
                    .font(SMALL).color(t.text_secondary).wrap()));
            footer = row().w_full().gap(8.0).justify_end()
                .child(Button::new("Cancel").variant(ButtonVariant::Ghost).on_press(|s: &mut State| close_travel(s)).build(&ui.k).key("travel/cancel"));
        }
        Stage::Failed(e) => {
            d = d.child(col().w_full().gap(8.0)
                .child(text("Couldn't plan the trip").font(BODY).color(t.text))
                .child(text(e.as_str()).font(SMALL).color(ui.danger()).wrap()));
            footer = row().w_full().gap(8.0).justify_end()
                .child(Button::new("Close").variant(ButtonVariant::Ghost).on_press(|s: &mut State| close_travel(s)).build(&ui.k).key("travel/cancel"))
                .child(Button::new("Try Again").variant(ButtonVariant::Submit).on_press(|s: &mut State| preview_plan(s)).build(&ui.k).key("travel/retry"));
        }
        Stage::Plan => {
            let Some(plan) = &travel.plan else {
                d = d.child(text("Nothing to plan.").font(SMALL).color(t.text_secondary));
                footer = row().w_full().justify_end()
                    .child(Button::new("Close").variant(ButtonVariant::Ghost).on_press(|s: &mut State| close_travel(s)).build(&ui.k).key("travel/cancel"));
                let sheet = d.footer(footer);
                sheet.build(&ui.k, layer);
                return;
            };
            let mut body = col().w_full().gap(12.0);
            body = body.child(text(plan.summary())
                .font(TextStyle::new(20.0, 600.0)).color(t.text));
            body = body.child(text(format!("{} budget · {} of {} candidates fit{}", format!("{} GB", plan.budget_gb),
                plan.items.len(), plan.candidates, if plan.truncated { " · budget reached" } else { "" }))
                .font(SMALL).color(t.text_secondary).wrap());
            for (group, count, bytes) in plan.groups() {
                body = body.child(row().w_full().gap(8.0).items_center()
                    .child(text(group).font(TextStyle::new(12.5, 600.0)).color(t.text).grow(1.0))
                    .child(text(format!("{count} · {}", dl::size(bytes))).font(HINT).color(t.text_secondary)));
            }
            if plan.quality.height().is_some() {
                body = body.child(text(format!("Sizes are {} estimates (bitrate × runtime); the server transcodes these downloads.", plan.quality.label()))
                    .font(HINT).color(t.text_secondary).wrap());
            }
            if plan.items.is_empty() {
                body = body.child(text("Nothing fits in this budget. Try a larger budget.").font(SMALL).color(t.text_secondary).wrap());
            } else {
                let mut list = col().w_full().gap(6.0).padding(10.0).radius(8.0).fill(t.control_track);
                for it in plan.items.iter().take(8) {
                    let e = &it.entry;
                    let name = if e.kind == "Episode" { format!("{} · {}", e.series, e.title) } else { e.title.clone() };
                    list = list.child(row().w_full().gap(8.0).items_center()
                        .child(text(name).font(HINT).color(t.text).truncate().grow(1.0).shrink().min_w(0.0))
                        .child(text(dl::size(it.size)).font(HINT).color(t.text_secondary)));
                }
                if plan.items.len() > 8 {
                    list = list.child(text(format!("and {} more…", plan.items.len() - 8)).font(HINT).color(t.text_secondary));
                }
                body = body.child(list);
            }
            d = d.child(body);
            let count = plan.items.len();
            footer = row().w_full().gap(8.0).justify_end()
                .child(Button::new("Back").variant(ButtonVariant::Ghost).on_press(|s: &mut State| {
                    if let Some(tr) = s.smart.travel.as_mut() { tr.stage = Stage::Config; tr.plan = None; }
                }).build(&ui.k).key("travel/back"))
                .child(Button::new(if count == 1 { "Download 1 item".to_string() } else { format!("Download {count} items") })
                    .variant(ButtonVariant::Submit).press_on_return(true)
                    .on_press(|s: &mut State| start_travel(s)).build(&ui.k).key("travel/start").autofocus());
        }
    }
    d.footer(footer).build(&ui.k, layer);
}
