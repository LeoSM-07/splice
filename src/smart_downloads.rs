//! Smart Downloads and Travel mode (macOS downloads, behind the Smart Downloads lab).
//!
//! Smart Downloads keeps the next N unwatched episodes (1–5, default 2) of shows you opt in to
//! (or, with the global default on, shows you're watching) downloaded. It syncs on launch, on a
//! ~15 minute tick, and right after playback ends or an item is marked watched. Watched episodes
//! of a smart show are deleted locally (even if downloaded by hand, as the show is smart-managed);
//! manual downloads of other shows are never touched. Automatic sync can wait for AC power.
//! Settings live in `smart.json` beside the profile's downloads index, so they're per profile.
//!
//! Travel mode ("Fill for travel…") builds a download plan from the server in priority order —
//! Continue Watching, next episodes of in-progress shows, favourites, recent additions — and
//! queues the items that fit the chosen budget through the existing download queue/worker.
//! Sizes are the server-reported MediaSource `Size`, or bitrate × runtime for transcoded
//! (reduced-quality) downloads.

use crate::api::{self, Episode, Info, Item};
use crate::downloads::{self as dl, Entry, Status};
use crate::labs::{self, Lab};
use crate::view::{BODY, SMALL, STRONG, Ui};
use crate::State;
use rune::tok::TextStyle;
use rune::{Cursor, El, Side, Tx, col, el, icon, row, text};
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

/// The open "Fill for travel…" dialog.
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
}

impl Default for Smart {
    fn default() -> Self {
        Smart { settings: Settings::default(), syncing: false, last_sync: None, last_tick: None, message: None, travel: None }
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

/// Whether this device is on AC power (cached briefly; missing tools/sysfs count as on power).
fn on_power() -> bool {
    static CACHE: Mutex<Option<(Instant, bool)>> = Mutex::new(None);
    if let Ok(g) = CACHE.lock()
        && let Some((at, v)) = *g
        && at.elapsed() < Duration::from_secs(20)
    {
        return v;
    }
    let ok = power_now();
    if let Ok(mut g) = CACHE.lock() { *g = Some((Instant::now(), ok)); }
    ok
}

#[cfg(target_os = "macos")]
fn power_now() -> bool {
    std::process::Command::new("pmset").args(["-g", "batt"]).output()
        .map(|o| String::from_utf8_lossy(&o.stdout).contains("AC Power")).unwrap_or(true)
}

/// Linux: read `/sys/class/power_supply`. An online mains adapter is AC power; a laptop with
/// only batteries counts as on power while one is charging or full, and on battery otherwise.
/// No power supplies at all (desktop/VM) stays on power.
#[cfg(target_os = "linux")]
fn power_now() -> bool {
    let Ok(entries) = std::fs::read_dir("/sys/class/power_supply") else { return true };
    let mut has_battery = false;
    let mut battery_discharging = false;
    let mut mains_online = false;
    let mut any_mains = false;
    for entry in entries.flatten() {
        let dir = entry.path();
        let kind = std::fs::read_to_string(dir.join("type")).unwrap_or_default();
        match kind.trim() {
            "Mains" | "USB" | "AC" => {
                any_mains = true;
                if std::fs::read_to_string(dir.join("online")).is_ok_and(|v| v.trim() == "1") {
                    mains_online = true;
                }
            }
            "Battery" => {
                has_battery = true;
                // Charging/Full/Not charging (and an unreadable status) mean external power;
                // only an explicit Discharging battery means we're on battery.
                if std::fs::read_to_string(dir.join("status")).is_ok_and(|s| s.trim() == "Discharging") {
                    battery_discharging = true;
                }
            }
            _ => {}
        }
    }
    if mains_online {
        true
    } else if has_battery {
        !battery_discharging
    } else if any_mains {
        false
    } else {
        true
    }
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn power_now() -> bool { true }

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

/// Picks a row from the Smart Downloads settings menu (global or a show's).
pub fn pick_menu(s: &mut State, series: Option<&str>, id: &str) {
    match id {
        "default" => {
            s.smart.settings.default_on = !s.smart.settings.default_on;
            save_settings(s);
            if s.smart.settings.default_on {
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
        "power" => {
            s.smart.settings.only_power = !s.smart.settings.only_power;
            save_settings(s);
            request_sync(s, true);
        }
        "show-on" | "show-off" => if let Some(sid) = series {
            let title = s.smart.settings.shows.get(sid).map(|r| r.title.clone()).unwrap_or_default();
            let title = if title.is_empty() {
                s.dl.entries.iter().find(|e| e.series_id.as_deref() == Some(sid)).map(|e| e.series.clone()).unwrap_or_default()
            } else { title };
            set_show(s, sid, &title, id == "show-on");
        },
        x if x.starts_with("keep-") => {
            if let Ok(n) = x.trim_start_matches("keep-").parse::<u32>() {
                s.smart.settings.keep = n.clamp(1, 5);
                save_settings(s);
                request_sync(s, true);
            }
        }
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

// ── UI: Downloads page smart section, menus and travel dialog ─────────────────────────

const PILL: TextStyle = TextStyle::new(10.5, 600.0);
const HINT: TextStyle = TextStyle::new(12.0, 400.0);

/// A small "Smart" pill, shown on smart-downloaded entries and smart-managed shows.
pub fn smart_pill(ui: &Ui) -> El {
    row().h(18.0).px(6.0).items_center().radius(9.0).fill(ui.t.control_track).a11y_hidden()
        .child(text("Smart").font(PILL).color(ui.accent()))
}

/// The global Smart Downloads settings popover rows.
pub fn global_menu_rows(s: &State) -> Vec<crate::popover::Item> {
    let st = &s.smart.settings;
    let mut rows = vec![
        crate::popover::Item::new("default", "Shows I'm watching").checked(st.default_on).group(0),
        crate::popover::Item::new("power", "Only sync on power").checked(st.only_power).group(1),
    ];
    let keeps: Vec<crate::popover::Item> = (1..=5u32)
        .map(|n| crate::popover::Item::new(format!("keep-{n}"), format!("{n} {}", if n == 1 { "episode" } else { "episodes" })).checked(st.keep == n))
        .collect();
    rows.push(crate::popover::Item::new("keep", format!("Keep next {}", st.keep_count()),).group(2).submenu(keeps));
    rows
}

pub fn show_menu_rows(s: &State, series_id: &str) -> Vec<crate::popover::Item> {
    let on = show_on(s, series_id);
    vec![
        if on { crate::popover::Item::new("show-off", "Turn off Smart Downloads") }
        else { crate::popover::Item::new("show-on", "Smart-download this show") },
    ]
}

/// Opens the global Smart Downloads menu anchored to the Downloads page's header button.
pub fn open_global_menu(s: &mut State, tx: &mut Tx, anchor: &str) {
    let menu = crate::popover::Menu::new("Smart Downloads", 250.0,
        crate::popover::Anchor::Element { key: anchor.to_owned(), side: Side::Bottom, align: rune::Align::End },
        global_menu_rows(s)).instant();
    crate::menu::open(s, menu, crate::menu::Action::Smart { series: None }, tx);
}

/// Opens a show's Smart Downloads menu anchored to its header control on the Downloads page.
pub fn open_show_menu(s: &mut State, tx: &mut Tx, anchor: &str, series_id: &str) {
    let rows = show_menu_rows(s, series_id);
    let menu = crate::popover::Menu::new("Smart Downloads", 240.0,
        crate::popover::Anchor::Element { key: anchor.to_owned(), side: Side::Bottom, align: rune::Align::Start },
        rows).instant();
    crate::menu::open(s, menu, crate::menu::Action::Smart { series: Some(series_id.to_string()) }, tx);
}

/// The Small "Smart Downloads" summary and managed-shows section on the Downloads page.
pub fn page_section(s: &State, ui: &Ui) -> El {
    let t = &ui.t;
    let st = &s.smart.settings;
    let shows = enabled_shows(s);
    let head = row().w_full().gap(10.0).items_center()
        .child(text("Smart Downloads").font(crate::view::H2).color(t.text));
    let mut sub = format!("Keeps the next {} unwatched {} · {}", st.keep_count(),
        if st.keep_count() == 1 { "episode" } else { "episodes" },
        if st.only_power { "syncs on power" } else { "syncs whenever online" });
    if let Some(m) = &s.smart.message { sub.push_str(&format!(" · {m}")); }
    if st.default_on { sub.push_str(" · on for shows you're watching"); }
    let mut body = col().w_full().gap(8.0).padding(14.0).radius(10.0).fill(t.control_track)
        .child(head.child(el().grow(1.0))
            .child(row().gap(6.0).items_center()
                .child(if s.smart.syncing { text("Syncing…").font(HINT).color(t.text_secondary) } else { el() })
                .child(pill_button(ui, "downloads/smart-global", "Manage", false, |s, tx| {
                    open_global_menu(s, tx, "downloads/smart-global");
                }))))
        .child(text(sub).font(SMALL).color(t.text_secondary).wrap());
    if shows.is_empty() {
        body = body.child(text("Turn it on for a show from its page, or turn on “Shows I'm watching” to keep up with everything you're watching.")
            .font(HINT).color(t.text_secondary).wrap());
    } else {
        for (id, title) in shows {
            let (sid, name) = (id.clone(), title.clone());
            body = body.child(row().key(format!("downloads/smart-show/{id}")).w_full().gap(8.0).items_center()
                .child(smart_pill(ui))
                .child(text(title).font(BODY).color(t.text).truncate().grow(1.0).shrink().min_w(0.0))
                .child(pill_button(ui, &format!("downloads/smart-show/{id}/off"), "Turn off", false, move |s, _| {
                    set_show(s, &sid, &name, false);
                })));
        }
    }
    body
}

/// A compact pill-shaped action button used in the Downloads page's smart surfaces.
pub fn pill_button(ui: &Ui, key: &str, label: &str, primary: bool, press: impl Fn(&mut State, &mut Tx) + 'static) -> El {
    let t = &ui.t;
    let (fill, ink) = if primary { (t.text, t.bg) } else { (t.control_off, t.text) };
    el().key(key.to_owned()).role("button").label(label.to_owned()).help(label.to_owned()).focusable(true)
        .h(28.0).px(11.0).center().radius(8.0).fill(fill).hover_fill(if primary { t.text.alpha(0.85) } else { t.hover })
        .cursor(Cursor::Pointer)
        .child(text(label.to_owned()).font(TextStyle::new(12.5, if primary { 600.0 } else { 500.0 })).color(ink))
        .on_press(press)
}

/// The Smart Downloads opt-in control on a show's detail page.
pub fn detail_button(s: &State, ui: &Ui, info: &Info) -> El {
    let on = show_on(s, &info.id);
    let label = if on { format!("Smart · Next {}", s.smart.settings.keep_count()) } else { "Smart Downloads".to_string() };
    let help = if on {
        "Smart Downloads is on for this show: watched episodes are removed and the next unwatched one downloaded"
    } else {
        "Keep the next unwatched episodes downloaded and remove them after you watch them"
    };
    let (id, title) = (info.id.clone(), info.title.clone());
    let t = &ui.t;
    el().key("detail/smart").role("button").label(label.clone()).help(help).focusable(true)
        .h(32.0).px(14.0).gap(7.0).items_center().center().radius(8.0)
        .fill(if on { t.control_track } else { t.control_off })
        .hover_fill(if on { t.hover } else { t.control_track }).cursor(Cursor::Pointer)
        .child(icon(if on { &crate::icons::CHECK } else { &crate::icons::DOWNLOAD }, 13.0).color(if on { ui.accent() } else { t.text_secondary }).a11y_hidden())
        .child(text(label).font(STRONG).color(if on { t.text } else { t.text_secondary }))
        .on_press(move |s: &mut State| toggle_show(s, &id, &title))
}

fn choice_pill(ui: &Ui, key: String, label: &str, selected: bool, press: impl Fn(&mut State) + 'static) -> El {
    let t = &ui.t;
    el().key(key).role("button").label(label.to_owned()).focusable(true)
        .h(32.0).px(13.0).center().radius(8.0)
        .fill(if selected { t.text } else { t.control_off })
        .hover_fill(if selected { t.text.alpha(0.9) } else { t.hover })
        .cursor(Cursor::Pointer)
        .child(text(label.to_owned()).font(TextStyle::new(13.0, if selected { 600.0 } else { 450.0 }))
            .color(if selected { t.bg } else { t.text }))
        .on_press(move |s: &mut State, _: &mut Tx| press(s))
}

/// The "Fill for travel…" dialog: budget/quality picker, then the computed plan with a confirm.
pub fn dialog(s: &State, ui: &Ui, layer: &mut Vec<El>) {
    let Some(travel) = &s.smart.travel else { return };
    let t = &ui.t;
    let mut d = Dialog::new("travel/dialog", "Fill for travel")
        .width(520.0).fit().open(true).body_padded(true)
        .on_close(|s: &mut State| close_travel(s));
    let footer;
    match &travel.stage {
        Stage::Config => {
            let mut body = col().w_full().gap(14.0);
            body = body.child(text("Queues downloads in priority order — Continue Watching, next episodes of shows in progress, favourites, then recent additions — until the size budget is reached.")
                .font(SMALL).color(t.text_secondary).wrap());
            body = body.child(text("Size budget").font(TextStyle::new(12.5, 600.0)).color(t.text));
            let mut budgets = row().w_full().gap(8.0);
            for gb in BUDGETS {
                budgets = budgets.child(choice_pill(ui, format!("travel/budget/{gb}"), &format!("{gb} GB"), travel.budget_gb == gb, move |s| {
                    if let Some(tr) = s.smart.travel.as_mut() { tr.budget_gb = gb; tr.plan = None; tr.stage = Stage::Config; }
                }));
            }
            body = body.child(budgets);
            body = body.child(text("Quality").font(TextStyle::new(12.5, 600.0)).color(t.text));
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
                .font(TextStyle::new(20.0, 650.0)).color(t.text));
            body = body.child(text(format!("{} budget · {} of {} candidates fit{}", format!("{} GB", plan.budget_gb),
                plan.items.len(), plan.candidates, if plan.truncated { " · budget reached" } else { "" }))
                .font(SMALL).color(t.text_secondary).wrap());
            for (group, count, bytes) in plan.groups() {
                body = body.child(row().w_full().gap(8.0).items_center()
                    .child(text(group).font(TextStyle::new(12.5, 550.0)).color(t.text).grow(1.0))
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
