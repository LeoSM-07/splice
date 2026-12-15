//! Watch stats (Labs): a small, calm page about what you've watched over this week, month or
//! year.
//!
//! Jellyfin core only keeps each item's last-played date and play count, so the page has two
//! sources:
//! - Sessions Splice plays while the lab is on are recorded locally (item, series, start, end,
//!   seconds actually watched) in a compact JSON list per server+user (`watch/<hash>.json` in
//!   the support directory, or `localStorage` on the web). Recording is hooked into the player's
//!   own progress and stop reporting; nothing is written while the lab is off.
//! - Jellyfin's user data (`/Users/{id}/Items?Filters=IsPlayed…`) backfills the rest
//!   approximately from `LastPlayedDate`, `PlayCount` and runtimes, labelled as estimated. If
//!   the server has the Playback Reporting plugin, its exact history is read instead
//!   (`/Plugins` + `/user_usage_stats/submit_custom_query`).
//!
//! Turning the lab off hides the page and entry points and stops recording, but keeps the
//! recorded file intact. "Clear watch history" drops this device's recorded sessions only.

use crate::api::{self, Session};
use crate::labs::{self, Lab};
use crate::player_api::Meta;
use crate::store;
use crate::view::{SMALL, Ui};
use crate::State;
use rune::time::Instant;
use rune::tok::TextStyle;
use rune::{Color, Cursor, El, GrowthSpec, Link, Span, Transition, Tx, col, el, rich, row, text};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};

const ROW: TextStyle = TextStyle::new(13.0, 400.0);
const ACTION: TextStyle = TextStyle::new(13.0, 500.0);
const GROUP: TextStyle = TextStyle::new(11.0, 600.0);
const BIG: TextStyle = TextStyle::new(24.0, 400.0).tracking(-0.02);
const TINY: TextStyle = TextStyle::new(10.5, 400.0);
fn accent() -> Color { Color::srgb(0x4392f7) }

// ── Lab gate ─────────────────────────────────────────────────────────────────────────

pub fn enabled(s: &State) -> bool { labs::enabled(s, Lab::WatchStats) }

// ── Ranges ────────────────────────────────────────────────────────────────────────────

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Range { Week, Month, Year }

impl Range {
    pub const ALL: [Range; 3] = [Range::Week, Range::Month, Range::Year];

    pub fn key(self) -> &'static str {
        match self { Range::Week => "week", Range::Month => "month", Range::Year => "year" }
    }
    pub fn label(self) -> &'static str {
        match self { Range::Week => "This week", Range::Month => "This month", Range::Year => "This year" }
    }
}

// ── Local recording ───────────────────────────────────────────────────────────────────

/// One locally recorded playback session. `start`/`end` are Unix seconds; `seconds` is the
/// amount of media actually played (seeks and pauses don't count).
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PlayRecord {
    pub item_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub series_id: Option<String>,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub episode: String,
    #[serde(default)]
    pub kind: String,
    pub start: i64,
    pub end: i64,
    pub seconds: f64,
}

struct Active {
    server: String,
    user_id: String,
    item_id: String,
    start: i64,
    watched: f64,
    last_time: Option<f64>,
    last_wall: Instant,
}

/// Per-playback recorder embedded in the player. Empty when the lab is off, so an off lab does
/// no work and writes nothing.
#[derive(Default)]
pub struct Recorder {
    active: Option<Active>,
}

impl Recorder {
    pub fn begin(s: &State, session: &Session, item_id: &str) -> Self {
        if !enabled(s) { return Recorder::default(); }
        Recorder {
            active: Some(Active {
                server: session.server.clone(),
                user_id: session.user_id.clone(),
                item_id: item_id.to_string(),
                start: now_unix(),
                watched: 0.0,
                last_time: None,
                last_wall: Instant::now(),
            }),
        }
    }

    /// Feeds a player snapshot. `seek` resets the progress baseline without counting the jump;
    /// jumps without an explicit event are also rejected by the plausibility check below.
    pub fn observe(&mut self, time: f64, paused: bool, started: bool, seek: bool) {
        let Some(a) = self.active.as_mut() else { return };
        let now = Instant::now();
        if !started || paused {
            a.last_time = None;
            a.last_wall = now;
            return;
        }
        if seek {
            a.last_time = Some(time);
            a.last_wall = now;
            return;
        }
        if let Some(prev) = a.last_time {
            let media = time - prev;
            let wall = now.duration_since(a.last_wall).as_secs_f64().max(0.0);
            // Continuous forward progress only; a seek or a clock jump is not watched time.
            if media > 0.0 && media <= 15.0 && media <= wall * 4.0 + 1.0 {
                a.watched += media;
            }
        }
        a.last_time = Some(time);
        a.last_wall = now;
    }

    /// Writes the session when the player stops, if the lab is still on and something was
    /// actually watched.
    pub fn finish(self, s: &State, meta: Option<&Meta>, title: &str, subtitle: &str) {
        let Some(a) = self.active else { return };
        if !enabled(s) || a.watched < 1.0 { return; }
        let (kind, title, episode, series_id) = match meta {
            Some(m) => {
                let is_ep = m.kind == "Episode";
                let title = if is_ep {
                    m.series_name.clone().filter(|n| !n.is_empty()).unwrap_or_else(|| m.name.clone())
                } else {
                    m.name.clone()
                };
                (m.kind.clone(), title, if is_ep { m.name.clone() } else { String::new() }, m.series_id.clone())
            }
            None => {
                let is_ep = subtitle.contains(":E");
                let kind = if is_ep { "Episode" } else { "Movie" };
                (kind.to_string(), title.to_string(), if is_ep { subtitle.to_string() } else { String::new() }, None)
            }
        };
        let record = PlayRecord {
            item_id: a.item_id,
            series_id,
            title,
            episode,
            kind,
            start: a.start,
            end: now_unix().max(a.start),
            seconds: a.watched,
        };
        append_record(&a.server, &a.user_id, record);
    }
}

fn store_key(server: &str, user_id: &str) -> String {
    let id = blake3::hash(format!("{server}\n{user_id}").as_bytes()).to_hex();
    format!("watch/{}.json", &id[..16])
}

fn load_records(server: &str, user_id: &str) -> Vec<PlayRecord> {
    store::read(&store_key(server, user_id))
        .and_then(|b| serde_json::from_slice::<Vec<PlayRecord>>(&b).ok())
        .unwrap_or_default()
}

fn append_record(server: &str, user_id: &str, record: PlayRecord) {
    let key = store_key(server, user_id);
    let mut list: Vec<PlayRecord> = store::read(&key)
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default();
    // A quality/track restart stops and immediately starts the same item: fold it into one
    // session instead of counting the episode twice.
    if let Some(last) = list.last_mut()
        && last.item_id == record.item_id
        && (record.start - last.end).abs() <= 120
        && record.start + 120 >= last.start
    {
        last.end = last.end.max(record.end);
        last.seconds += record.seconds;
        if last.title.is_empty() { last.title = record.title; }
        if last.episode.is_empty() { last.episode = record.episode; }
        if last.kind.is_empty() { last.kind = record.kind; }
        if last.series_id.is_none() { last.series_id = record.series_id; }
    } else {
        list.push(record);
    }
    if list.len() > 5000 {
        let drop = list.len() - 5000;
        list.drain(0..drop);
    }
    if let Ok(bytes) = serde_json::to_vec(&list) { store::write(&key, &bytes); }
}

fn clear_history(s: &mut State) {
    if !enabled(s) { return; }
    let Some(session) = s.session.clone() else { return };
    store::remove(&store_key(&session.server, &session.user_id));
    s.watch_stats.cleared = true;
    refresh(s);
}

// ── Time helpers ──────────────────────────────────────────────────────────────────────

#[cfg(target_arch = "wasm32")]
fn now_unix() -> i64 { (js_sys::Date::now() / 1000.0) as i64 }
#[cfg(not(target_arch = "wasm32"))]
fn now_unix() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64).unwrap_or(0)
}

#[derive(Clone, Copy)]
struct Parts { year: i32, month: u32, day: u32, hour: u32, min: u32, sec: u32, wday: u32 }

#[cfg(not(target_arch = "wasm32"))]
fn parts(ts: i64) -> Parts {
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    let t = ts as libc::time_t;
    unsafe { libc::localtime_r(&t, &mut tm); }
    Parts {
        year: tm.tm_year + 1900,
        month: (tm.tm_mon + 1) as u32,
        day: tm.tm_mday as u32,
        hour: tm.tm_hour as u32,
        min: tm.tm_min as u32,
        sec: tm.tm_sec as u32,
        wday: tm.tm_wday as u32,
    }
}

#[cfg(target_arch = "wasm32")]
fn parts(ts: i64) -> Parts {
    let d = js_sys::Date::new(&wasm_bindgen::JsValue::from_f64((ts as f64) * 1000.0));
    Parts {
        year: d.get_full_year() as i32,
        month: d.get_month() as u32 + 1,
        day: d.get_date() as u32,
        hour: d.get_hours() as u32,
        min: d.get_minutes() as u32,
        sec: d.get_seconds() as u32,
        wday: d.get_day() as u32,
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn local_offset(ts: i64) -> i64 {
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    let t = ts as libc::time_t;
    unsafe { libc::localtime_r(&t, &mut tm); }
    tm.tm_gmtoff as i64
}

#[cfg(target_arch = "wasm32")]
fn local_offset(ts: i64) -> i64 {
    let d = js_sys::Date::new(&wasm_bindgen::JsValue::from_f64((ts as f64) * 1000.0));
    -((d.get_timezone_offset() as i64) * 60)
}

fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

fn local_to_unix(y: i32, m: u32, d: u32, hh: u32, mi: u32, ss: u32) -> i64 {
    let wall = days_from_civil(y as i64, m as i64, d as i64) * 86400
        + hh as i64 * 3600 + mi as i64 * 60 + ss as i64;
    let ts = wall - local_offset(wall);
    wall - local_offset(ts)
}

fn day_of(ts: i64) -> i64 {
    let p = parts(ts);
    days_from_civil(p.year as i64, p.month as i64, p.day as i64)
}

fn day_start(ts: i64) -> i64 {
    let p = parts(ts);
    ts - (p.hour as i64 * 3600 + p.min as i64 * 60 + p.sec as i64)
}

fn is_leap(y: i32) -> bool { (y % 4 == 0 && y % 100 != 0) || y % 400 == 0 }

fn days_in_month(y: i32, m: u32) -> u32 {
    match m {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => if is_leap(y) { 29 } else { 28 },
        _ => 30,
    }
}

const MONTHS_SHORT: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
const WEEKDAYS: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];

fn range_bounds(range: Range, now: i64) -> (i64, i64) {
    let p = parts(now);
    match range {
        Range::Week => {
            let since_mon = ((p.wday + 6) % 7) as i64;
            (day_start(now) - since_mon * 86400, now)
        }
        Range::Month => (local_to_unix(p.year, p.month, 1, 0, 0, 0), now),
        Range::Year => (local_to_unix(p.year, 1, 1, 0, 0, 0), now),
    }
}

fn split_offset(raw: &str) -> Option<(&str, i64)> {
    let pos = raw.rfind(['+', '-'])?;
    if pos == 0 { return None; }
    let (time, off) = raw.split_at(pos);
    let sign = if off.starts_with('-') { -1 } else { 1 };
    let digits: String = off.chars().skip(1).filter(|c| *c != ':').collect();
    if digits.len() != 4 { return None; }
    let hh: i64 = digits[..2].parse().ok()?;
    let mm: i64 = digits[2..4].parse().ok()?;
    Some((time, sign * (hh * 3600 + mm * 60)))
}

fn parse_iso_time(raw: &str) -> Option<i64> {
    let s = raw.trim();
    if s.is_empty() { return None; }
    if let Ok(n) = s.parse::<i64>() {
        if n > 1_000_000_000_000 { return Some(n / 1000); }
        if n > 1_000_000_000 { return Some(n); }
    }
    let (date, rest) = s.split_once('T').or_else(|| s.split_once(' '))?;
    let mut d = date.split('-');
    let y: i32 = d.next()?.parse().ok()?;
    let m: u32 = d.next()?.parse().ok()?;
    let day: u32 = d.next()?.parse().ok()?;
    let mut time = rest;
    let mut kind = 0i64; // 0 local wall, 1 UTC
    let mut offset = 0i64;
    let trimmed = time.trim_end_matches(['Z', 'z']);
    if trimmed.len() != time.len() {
        time = trimmed;
        kind = 1;
    } else if let Some((t, o)) = split_offset(time) {
        time = t;
        offset = o;
        kind = 2;
    }
    let mut tp = time.split(':');
    let hh: u32 = tp.next()?.parse().ok()?;
    let mi: u32 = tp.next()?.parse().ok()?;
    let ss: u32 = tp.next().unwrap_or("0").split('.').next().unwrap_or("0").parse().unwrap_or(0);
    let wall = days_from_civil(y as i64, m as i64, day as i64) * 86400
        + hh as i64 * 3600 + mi as i64 * 60 + ss as i64;
    Some(match kind {
        1 => wall,
        2 => wall - offset,
        _ => local_to_unix(y, m, day, hh, mi, ss),
    })
}

fn format_hours(secs: f64) -> String {
    if !secs.is_finite() || secs <= 0.0 { return "0m".into(); }
    let mins = (secs / 60.0).round() as i64;
    if mins <= 0 { return "<1m".into(); }
    if mins < 60 { return format!("{mins}m"); }
    let h = mins / 60;
    let m = mins % 60;
    if m == 0 { format!("{h}h") } else { format!("{h}h {m}m") }
}

// ── Jellyfin / plugin data ────────────────────────────────────────────────────────────

#[derive(Clone, Debug, Default)]
struct MediaMeta {
    id: String,
    kind: String,
    title: String,
    series_id: Option<String>,
    episode_title: String,
    poster: Option<(String, String)>,
    poster_hash: Option<String>,
    genres: Vec<String>,
    runtime: f64,
    last_played: Option<i64>,
    play_count: u32,
}

#[derive(Clone, Debug)]
struct RawEvent {
    item_id: String,
    ts: i64,
    seconds: f64,
    kind: String,
    name: String,
}

#[derive(Default)]
struct RawData {
    metas: HashMap<String, MediaMeta>,
    plugin_events: Vec<RawEvent>,
    plugin_used: bool,
    /// Admin-only core playback start/stop entries from `/System/ActivityLog/Entries`.
    activity_events: Vec<RawEvent>,
    local: Vec<PlayRecord>,
    history_error: Option<String>,
    offline: bool,
}

fn parse_meta(v: &Value) -> Option<MediaMeta> {
    let id = v["Id"].as_str().filter(|s| !s.is_empty())?.to_string();
    let kind = v["Type"].as_str().unwrap_or_default().to_string();
    if kind != "Episode" && kind != "Movie" { return None; }
    let is_ep = kind == "Episode";
    let name = v["Name"].as_str().unwrap_or_default().to_string();
    let series_name = v["SeriesName"].as_str().filter(|s| !s.is_empty()).map(String::from);
    let series_id = v["SeriesId"].as_str().filter(|s| !s.is_empty()).map(String::from);
    let title = if is_ep { series_name.unwrap_or_else(|| name.clone()) } else { name.clone() };
    let episode_title = if is_ep { name.clone() } else { String::new() };
    let own_tag = v["ImageTags"]["Primary"].as_str();
    let series_tag = v["SeriesPrimaryImageTag"].as_str();
    let blur = |tag: &str| v["ImageBlurHashes"]["Primary"][tag].as_str().map(String::from);
    let (poster, poster_hash) = if is_ep {
        match (series_id.as_ref(), series_tag) {
            (Some(sid), Some(tag)) => (Some((sid.clone(), tag.to_string())), blur(tag)),
            _ => match own_tag {
                Some(tag) => (Some((id.clone(), tag.to_string())), blur(tag)),
                None => (None, None),
            },
        }
    } else {
        match own_tag {
            Some(tag) => (Some((id.clone(), tag.to_string())), blur(tag)),
            None => (None, None),
        }
    };
    let genres = v["Genres"].as_array().map(|a| {
        a.iter().filter_map(|x| x.as_str().filter(|s| !s.is_empty()).map(String::from)).collect()
    }).unwrap_or_default();
    let runtime = v["RunTimeTicks"].as_u64().or_else(|| v["RunTimeTicks"].as_f64().map(|x| x as u64))
        .unwrap_or(0) as f64 / 10_000_000.0;
    let ud = &v["UserData"];
    let last_played = ud["LastPlayedDate"].as_str().and_then(parse_iso_time);
    let play_count = ud["PlayCount"].as_u64().map(|n| n as u32)
        .unwrap_or(if ud["Played"].as_bool().unwrap_or(false) { 1 } else { 0 });
    Some(MediaMeta { id, kind, title, series_id, episode_title, poster, poster_hash, genres, runtime, last_played, play_count })
}

fn plugin_events(session: &Session) -> Result<Vec<RawEvent>, String> {
    let uid = session.user_id.replace('\'', "''");
    let sql = format!(
        "SELECT DateCreated, ItemId, ItemType, ItemName, PlayDuration FROM PlaybackActivity WHERE UserId = '{uid}'"
    );
    let v: Value = crate::http::post(&format!("{}/user_usage_stats/submit_custom_query", session.server))
        .set("Authorization", &api::auth(&session.device_id, session.token.as_deref()))
        .send_json(json!({ "CustomQueryString": sql, "ReplaceUserId": false }))
        .map_err(api::describe)?
        .into_json().map_err(|e| e.to_string())?;
    let cols: Vec<String> = v.get("colums").or_else(|| v.get("columns"))
        .and_then(|x| x.as_array())
        .map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect())
        .unwrap_or_default();
    if cols.is_empty() { return Ok(Vec::new()); }
    let idx = |name: &str| cols.iter().position(|c| c.eq_ignore_ascii_case(name));
    let (Some(di), Some(ii), Some(ti), Some(ni), Some(pi)) =
        (idx("DateCreated"), idx("ItemId"), idx("ItemType"), idx("ItemName"), idx("PlayDuration"))
    else {
        return Ok(Vec::new());
    };
    let rows = v["results"].as_array().cloned().unwrap_or_default();
    let mut out = Vec::new();
    for row in &rows {
        let Some(r) = row.as_array() else { continue };
        let sval = |i: usize| -> String {
            match r.get(i) {
                Some(Value::String(s)) => s.clone(),
                Some(other) => other.as_str().map(str::to_string).unwrap_or_else(|| other.to_string()),
                None => String::new(),
            }
        };
        let Some(ts) = parse_iso_time(&sval(di)) else { continue };
        let item_id = sval(ii);
        if item_id.is_empty() { continue; }
        let kind = sval(ti);
        if !kind.eq_ignore_ascii_case("Episode") && !kind.eq_ignore_ascii_case("Movie") { continue; }
        let seconds = r.get(pi).and_then(|v| {
            v.as_f64().or_else(|| v.as_str().and_then(|s| s.parse::<f64>().ok()))
        }).unwrap_or(0.0);
        if seconds <= 0.0 { continue; }
        out.push(RawEvent { item_id, ts, seconds, kind, name: sval(ni) });
    }
    Ok(out)
}

/// Whether a readable `/Plugins` answer includes the official Playback Reporting plugin.
fn plugins_have_reporting(v: &Value) -> Option<bool> {
    let list = v.as_array()?;
    Some(list.iter().any(|p| {
        let active = p["Status"].as_str().is_none_or(|s| s.eq_ignore_ascii_case("Active"));
        active && p["Name"].as_str().is_some_and(|n| n.to_lowercase().contains("playback report"))
    }))
}

/// Whether the server appears to lack Playback Reporting. `None` when `/Plugins` can't be read
/// (a non-admin user or offline): the UI then shows no warning rather than guessing.
pub fn detect_server_missing(session: &Session) -> Option<bool> {
    let v = api::get(session, "/Plugins").ok()?;
    Some(!plugins_have_reporting(&v)?)
}

pub const REPORTING_HINT: &str = "Stats are estimated because Playback Reporting isn't installed on your Jellyfin server. Install it from Dashboard › Plugins › Catalog. Plugin page";
pub const PLUGIN_PAGE_LABEL: &str = "Plugin page";
pub const PLUGIN_PAGE_URL: &str = "https://jellyfin.org/docs/general/server/plugins/index.html#playback-reporting";

fn reporting_hint_widget(ui: &Ui, color: Color) -> El {
    let start = REPORTING_HINT.rfind(PLUGIN_PAGE_LABEL).unwrap_or(REPORTING_HINT.len());
    let span = Span::new(start, start + PLUGIN_PAGE_LABEL.len()).color(ui.accent()).underline(ui.accent());
    rich(REPORTING_HINT, vec![span]).font(SMALL).color(color).wrap()
        .focus_visible_within_ring(1.5, 2.0, ui.accent())
        .link(Link::new(start..start + PLUGIN_PAGE_LABEL.len(), PLUGIN_PAGE_URL).href(PLUGIN_PAGE_URL))
        .on_link(|_: &mut State, url: &str, tx: &mut Tx| { let _ = tx.open_url(url); })
}

/// Hint used inside the Labs warning row (same warning tone as the skip/trickplay hints).
pub fn labs_hint_widget(ui: &Ui) -> El {
    reporting_hint_widget(ui, ui.k.c.warning.fg)
}

/// Asks the server whether Playback Reporting is missing and caches the answer per account.
/// Renders the persisted answer immediately (no warning before the first-ever check), then
/// revalidates in the background each time the page or Labs row opens.
pub fn refresh_server_hint(s: &mut crate::State) {
    if !enabled(s) { s.settings.reporting_hint = None; return; }
    let Some(session) = s.session.clone() else { s.settings.reporting_hint = None; return; };
    crate::settings::refresh_bool_hint(s, crate::settings::BoolHint::Reporting, "reporting-check", session,
        |session| detect_server_missing(session));
}

/// A background revalidation changed the Playback Reporting answer. If Watch stats is open,
/// reload its data on the new source: installing the plugin switches from estimated history to
/// the plugin's exact events (and removes the warning); losing it switches back.
pub fn on_reporting_changed(s: &mut crate::State, old: Option<bool>, new: Option<bool>) {
    if old == new || !enabled(s) { return; }
    if s.screen != crate::Screen::Settings || s.settings.section != crate::settings::Section::WatchStats { return; }
    let source_changed = old == Some(false) || new == Some(false);
    if source_changed { refresh(s); }
}

/// Paired `VideoPlayback` / `VideoPlaybackStopped` entries from Jellyfin's activity log, for an
/// admin user. Core's log keeps start/stop times (no duration): we pair them per item, filtered
/// to this user, and treat the interval as the play's duration (estimated: pauses count).
fn activity_events(session: &Session) -> Result<Vec<RawEvent>, String> {
    let year_start = range_bounds(Range::Year, now_unix()).0;
    let p = parts(year_start - 8 * 86400);
    let min_date = format!("{:04}-{:02}-{:02}T00%3A00%3A00Z", p.year, p.month, p.day);
    let mut items: Vec<Value> = Vec::new();
    let mut start = 0usize;
    loop {
        let path = format!("/System/ActivityLog/Entries?startIndex={start}&limit=5000&minDate={min_date}&hasUserId=true");
        let v = api::get(session, &path)?;
        let list = v["Items"].as_array().cloned().unwrap_or_default();
        let total = v["TotalRecordCount"].as_u64().unwrap_or(list.len() as u64) as usize;
        let n = list.len();
        items.extend(list);
        start += n;
        if n == 0 || start >= total || start >= 20000 { break; }
    }
    let mut rows: Vec<(i64, i64, String, String, String)> = Vec::new();
    for it in &items {
        let typ = it["Type"].as_str().unwrap_or("");
        if typ != "VideoPlayback" && typ != "VideoPlaybackStopped" { continue; }
        let user = it["UserId"].as_str().unwrap_or_default();
        if !user.is_empty() && user != session.user_id { continue; }
        let Some(ts) = it["Date"].as_str().and_then(parse_iso_time) else { continue };
        let item_id = it["ItemId"].as_str().unwrap_or_default().to_string();
        if item_id.is_empty() { continue; }
        let id = it["Id"].as_i64().unwrap_or(0);
        let name = it["Name"].as_str().unwrap_or_default().to_string();
        rows.push((ts, id, typ.to_string(), item_id, name));
    }
    rows.sort_by_key(|r| (r.0, r.1));
    let mut open: HashMap<String, i64> = HashMap::new();
    let mut out: Vec<RawEvent> = Vec::new();
    for (ts, _, typ, item_id, name) in rows {
        if typ == "VideoPlayback" {
            open.insert(item_id, ts);
        } else if let Some(begin) = open.remove(&item_id) {
            let secs = (ts - begin).max(0) as f64;
            if secs >= 1.0 {
                out.push(RawEvent { item_id, ts: begin, seconds: secs, kind: String::new(), name });
            }
        }
    }
    // A still-open play (or one whose stop fell outside the log) gets its runtime filled in by
    // compute() when seconds is 0.
    for (item_id, begin) in open {
        out.push(RawEvent { item_id, ts: begin, seconds: 0.0, kind: String::new(), name: String::new() });
    }
    Ok(out)
}

fn fetch_data(session: &Session, offline: bool, plugin_missing: Option<bool>) -> Result<RawData, String> {
    let local = load_records(&session.server, &session.user_id);
    if offline {
        return Ok(RawData { local, offline: true, ..Default::default() });
    }
    let mut raw = RawData { local, ..Default::default() };

    let played = api::get(session, &format!(
        "/Users/{}/Items?Filters=IsPlayed&Recursive=true&Fields=UserData,RunTimeTicks,SeriesId,Genres,SeriesName&SortBy=DatePlayed",
        session.user_id
    ));
    match played {
        Ok(v) => {
            let list = v.get("Items").unwrap_or(&v).as_array().cloned().unwrap_or_default();
            for it in &list {
                if let Some(meta) = parse_meta(it) { raw.metas.insert(meta.id.clone(), meta); }
            }
        }
        Err(e) => raw.history_error = Some(e),
    }

    let has_plugin = plugin_missing.map(|missing| !missing);
    if has_plugin == Some(true) {
        match plugin_events(session) {
            Ok(evs) => {
                raw.plugin_used = true;
                raw.plugin_events = evs;
            }
            Err(e) => {
                if api::env_os("SPLICE_DEBUG").is_some() { eprintln!("splice: playback reporting: {e}"); }
            }
        }
    }
    if !raw.plugin_used
        && let Ok(evs) = activity_events(session)
    {
        raw.activity_events = evs;
    }

    // Metadata for local or plugin items Jellyfin didn't list as played (in-progress, or
    // played before the plugin's own filters caught up).
    let cutoff = now_unix() - 400 * 86400;
    let mut missing: Vec<String> = Vec::new();
    let want = |id: &str, missing: &mut Vec<String>| {
        if !raw.metas.contains_key(id) && !missing.iter().any(|x| x == id) { missing.push(id.to_string()); }
    };
    for e in &raw.plugin_events { want(&e.item_id, &mut missing); }
    for e in &raw.activity_events { want(&e.item_id, &mut missing); }
    for r in &raw.local { if r.start >= cutoff { want(&r.item_id, &mut missing); } }
    for chunk in missing.chunks(80) {
        let path = format!(
            "/Items?userId={}&Ids={}&Recursive=true&Fields=Genres,RunTimeTicks,SeriesId,SeriesName&EnableUserData=false",
            session.user_id, chunk.join(",")
        );
        if let Ok(v) = api::get(session, &path) {
            let list = v.get("Items").unwrap_or(&v).as_array().cloned().unwrap_or_default();
            for it in &list {
                if let Some(meta) = parse_meta(it) { raw.metas.insert(meta.id.clone(), meta); }
            }
        }
    }

    if raw.metas.is_empty() && !raw.plugin_used && raw.local.is_empty()
        && let Some(e) = raw.history_error.take()
    {
        return Err(e);
    }
    Ok(raw)
}

// ── Computing one range ───────────────────────────────────────────────────────────────

#[derive(Clone, Debug)]
struct EvMeta {
    kind: String,
    title: String,
    episode_title: String,
    series_id: Option<String>,
    series_key: String,
    poster: Option<(String, String)>,
    poster_hash: Option<String>,
    genres: Vec<String>,
}

impl EvMeta {
    fn from_meta(m: &MediaMeta) -> Self {
        EvMeta {
            kind: m.kind.clone(),
            title: m.title.clone(),
            episode_title: m.episode_title.clone(),
            series_id: m.series_id.clone(),
            series_key: m.series_id.clone().unwrap_or_else(|| format!("title:{}", m.title.to_lowercase())),
            poster: m.poster.clone(),
            poster_hash: m.poster_hash.clone(),
            genres: m.genres.clone(),
        }
    }
    fn is_episode(&self) -> bool {
        self.kind.eq_ignore_ascii_case("Episode")
            || (self.kind.is_empty() && (self.series_id.is_some() || !self.episode_title.is_empty()))
    }
}

#[derive(Clone)]
struct Ev {
    item_id: String,
    ts: i64,
    seconds: f64,
    meta: EvMeta,
}

fn resolve_meta(raw: &RawData, item_id: &str, fallback_kind: &str, fallback_name: &str, rec: Option<&PlayRecord>) -> EvMeta {
    if let Some(m) = raw.metas.get(item_id) {
        let mut em = EvMeta::from_meta(m);
        if em.kind.is_empty() { em.kind = fallback_kind.to_string(); }
        if em.title.is_empty() { em.title = fallback_name.to_string(); }
        return em;
    }
    let kind = rec.map(|r| if !r.kind.is_empty() {
        r.kind.clone()
    } else if r.series_id.is_some() || !r.episode.is_empty() {
        "Episode".to_string()
    } else {
        fallback_kind.to_string()
    }).unwrap_or_else(|| fallback_kind.to_string());
    let title = rec.map(|r| if !r.title.is_empty() { r.title.clone() } else { fallback_name.to_string() })
        .filter(|t| !t.is_empty())
        .unwrap_or_else(|| fallback_name.to_string());
    let episode_title = rec.map(|r| r.episode.clone()).unwrap_or_default();
    let series_id = rec.and_then(|r| r.series_id.clone());
    let series_key = series_id.clone().unwrap_or_else(|| format!("title:{}", title.to_lowercase()));
    EvMeta { kind, title, episode_title, series_id, series_key, poster: None, poster_hash: None, genres: Vec::new() }
}

#[derive(Clone)]
struct Bucket { label: String, secs: f64 }

#[derive(Clone)]
struct ShowStat {
    title: String,
    poster: Option<(String, String)>,
    poster_hash: Option<String>,
    seconds: f64,
    episodes: usize,
}

#[derive(Clone)]
struct GenreStat { name: String, seconds: f64, ratio: f32 }

#[derive(Clone)]
struct BingeStat {
    title: String,
    poster: Option<(String, String)>,
    poster_hash: Option<String>,
    count: usize,
    day_label: String,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Source { Plugin, Estimated, Local }

impl Source {
    fn note(self, raw: &RawData, local_count: usize, session: Option<&Session>) -> String {
        let server = session.map(|x| x.server_name.as_str()).filter(|n| !n.is_empty()).unwrap_or("your server");
        let mut out = match self {
            Source::Plugin if local_count > 0 => format!("From Playback Reporting on {server}, plus offline Splice sessions"),
            Source::Plugin => format!("From Playback Reporting on {server}"),
            Source::Estimated if local_count > 0 => "Estimated from your Jellyfin history, plus sessions recorded in Splice".to_string(),
            Source::Estimated => "Estimated from your Jellyfin history".to_string(),
            Source::Local => "Recorded by Splice on this device".to_string(),
        };
        if raw.offline { out.push_str(" · offline"); }
        if let Some(e) = &raw.history_error { out.push_str(&format!(" · Jellyfin history unavailable ({e})")); }
        out
    }
}

struct Stats {
    watched: f64,
    episodes: usize,
    movies: usize,
    shows: Vec<ShowStat>,
    genres: Vec<GenreStat>,
    binge: Option<BingeStat>,
    buckets: Vec<Bucket>,
    source: Source,
    local_count: usize,
}

fn compute(raw: &RawData, range: Range, now: i64) -> Stats {
    let (start, end) = range_bounds(range, now);
    let in_range = |ts: i64| ts >= start && ts <= end + 60;
    let mut events: Vec<Ev> = Vec::new();
    let mut approx_count = 0usize;
    let mut local_count = 0usize;

    if raw.plugin_used {
        // Playback Reporting records every client's plays with durations: use it for all numbers.
        for e in &raw.plugin_events {
            if !in_range(e.ts) { continue; }
            let meta = resolve_meta(raw, &e.item_id, &e.kind, &e.name, None);
            events.push(Ev { item_id: e.item_id.clone(), ts: e.ts, seconds: e.seconds, meta });
        }
        // Local sessions only supplement plays the plugin never saw (offline downloads, etc.);
        // anything the server also recorded is skipped to avoid double counting.
        for r in &raw.local {
            if r.start < start || r.start > end + 60 || r.seconds <= 0.0 { continue; }
            let covered = raw.plugin_events.iter().any(|e| {
                e.item_id == r.item_id && e.ts >= r.start - 600 && e.ts <= r.end + 600
            });
            if covered { continue; }
            let meta = resolve_meta(raw, &r.item_id, &r.kind, &r.title, Some(r));
            events.push(Ev { item_id: r.item_id.clone(), ts: r.start, seconds: r.seconds, meta });
            local_count += 1;
        }
    } else {
        let mut local_in_range: Vec<&PlayRecord> = Vec::new();
        let mut covered_items: HashSet<String> = HashSet::new();
        for r in &raw.local {
            if r.start < start || r.start > end + 60 || r.seconds <= 0.0 { continue; }
            let meta = resolve_meta(raw, &r.item_id, &r.kind, &r.title, Some(r));
            events.push(Ev { item_id: r.item_id.clone(), ts: r.start, seconds: r.seconds, meta });
            local_in_range.push(r);
            covered_items.insert(r.item_id.clone());
            local_count += 1;
        }
        let mut server_count = 0usize;
        // Admin-only activity log: playback start/stop pairs, all clients. Pair duration is
        // estimated playback time (pauses count) but far better than a flat runtime guess.
        for e in &raw.activity_events {
            if !in_range(e.ts) { continue; }
            let covered = local_in_range.iter().any(|r| {
                r.item_id == e.item_id && e.ts >= r.start - 600 && e.ts <= r.end + 600
            });
            if covered { continue; }
            let meta = resolve_meta(raw, &e.item_id, &e.kind, &e.name, None);
            let secs = if e.seconds > 0.0 {
                e.seconds
            } else {
                raw.metas.get(&e.item_id).map(|m| m.runtime).unwrap_or(0.0)
            };
            if secs <= 0.0 { continue; }
            covered_items.insert(e.item_id.clone());
            events.push(Ev { item_id: e.item_id.clone(), ts: e.ts, seconds: secs, meta });
            server_count += 1;
        }
        approx_count = server_count;
        // Core UserData fills in items the activity log doesn't cover (older plays, non-admin,
        // or no stop entry): PlayCount plays attributed to LastPlayedDate at full runtime.
        for m in raw.metas.values() {
            if m.play_count == 0 || covered_items.contains(&m.id) { continue; }
            let Some(last) = m.last_played else { continue };
            if !in_range(last) { continue; }
            let meta = EvMeta::from_meta(m);
            for _ in 0..m.play_count {
                events.push(Ev {
                    item_id: m.id.clone(),
                    ts: last,
                    seconds: m.runtime.max(0.0),
                    meta: meta.clone(),
                });
                approx_count += 1;
            }
        }
    }

    let watched: f64 = events.iter().map(|e| e.seconds).sum();
    let episodes = events.iter().filter(|e| e.meta.is_episode()).count();
    let movies = events.iter().filter(|e| !e.meta.is_episode()).count();

    let mut shows_map: HashMap<String, ShowStat> = HashMap::new();
    for e in &events {
        if !e.meta.is_episode() { continue; }
        let entry = shows_map.entry(e.meta.series_key.clone()).or_insert_with(|| ShowStat {
            title: e.meta.title.clone(),
            poster: e.meta.poster.clone(),
            poster_hash: e.meta.poster_hash.clone(),
            seconds: 0.0,
            episodes: 0,
        });
        entry.seconds += e.seconds;
        entry.episodes += 1;
        if entry.poster.is_none() { entry.poster = e.meta.poster.clone(); }
        if entry.poster_hash.is_none() { entry.poster_hash = e.meta.poster_hash.clone(); }
        if entry.title.is_empty() { entry.title = e.meta.title.clone(); }
    }
    let mut shows: Vec<ShowStat> = shows_map.into_values().collect();
    shows.sort_by(|a, b| {
        b.seconds.partial_cmp(&a.seconds).unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| b.episodes.cmp(&a.episodes))
            .then_with(|| a.title.to_lowercase().cmp(&b.title.to_lowercase()))
    });
    shows.truncate(5);

    let mut genre_map: HashMap<String, f64> = HashMap::new();
    for e in &events {
        let n = e.meta.genres.len();
        if n == 0 { continue; }
        for g in &e.meta.genres {
            *genre_map.entry(g.clone()).or_default() += e.seconds / n as f64;
        }
    }
    let mut genre_vec: Vec<(String, f64)> = genre_map.into_iter().collect();
    genre_vec.sort_by(|a, b| {
        b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| a.0.to_lowercase().cmp(&b.0.to_lowercase()))
    });
    genre_vec.truncate(5);
    let genre_max = genre_vec.first().map(|x| x.1).unwrap_or(0.0);
    let genres = genre_vec.into_iter().map(|(name, seconds)| GenreStat {
        name,
        seconds,
        ratio: if genre_max > 0.0 { (seconds / genre_max).clamp(0.0, 1.0) as f32 } else { 0.0 },
    }).collect();

    struct BingeAcc {
        title: String,
        poster: Option<(String, String)>,
        poster_hash: Option<String>,
        day_key: i64,
        day_ts: i64,
        items: HashSet<String>,
    }
    let mut binges: HashMap<(String, i64), BingeAcc> = HashMap::new();
    for e in &events {
        if !e.meta.is_episode() { continue; }
        let dk = day_of(e.ts);
        let entry = binges.entry((e.meta.series_key.clone(), dk)).or_insert_with(|| BingeAcc {
            title: e.meta.title.clone(),
            poster: e.meta.poster.clone(),
            poster_hash: e.meta.poster_hash.clone(),
            day_key: dk,
            day_ts: e.ts,
            items: HashSet::new(),
        });
        entry.items.insert(e.item_id.clone());
    }
    let binge = binges.into_values().max_by(|a, b| {
        a.items.len().cmp(&b.items.len()).then_with(|| a.day_key.cmp(&b.day_key))
    }).map(|b| {
        let p = parts(b.day_ts);
        let day_label = format!("{} {}", MONTHS_SHORT[(p.month as usize).saturating_sub(1).min(11)], p.day);
        BingeStat {
            title: b.title,
            poster: b.poster,
            poster_hash: b.poster_hash,
            count: b.items.len(),
            day_label,
        }
    });

    let p_now = parts(now);
    let buckets: Vec<Bucket> = match range {
        Range::Week => {
            let start_day = day_of(start);
            let mut vals = vec![0.0f64; 7];
            for e in &events {
                let k = (day_of(e.ts) - start_day).clamp(0, 6) as usize;
                vals[k] += e.seconds;
            }
            vals.into_iter().enumerate().map(|(i, secs)| Bucket { label: WEEKDAYS[i].to_string(), secs }).collect()
        }
        Range::Month => {
            let days = days_in_month(p_now.year, p_now.month) as usize;
            let mut vals = vec![0.0f64; days];
            for e in &events {
                let q = parts(e.ts);
                if q.year == p_now.year && q.month == p_now.month {
                    let idx = (q.day as usize).saturating_sub(1);
                    if idx < vals.len() { vals[idx] += e.seconds; }
                }
            }
            vals.into_iter().enumerate().map(|(i, secs)| {
                let day = i + 1;
                let label = if day == 1 || day == days || day % 5 == 0 { day.to_string() } else { String::new() };
                Bucket { label, secs }
            }).collect()
        }
        Range::Year => {
            let mut vals = vec![0.0f64; 12];
            for e in &events {
                let q = parts(e.ts);
                if q.year == p_now.year {
                    let idx = (q.month as usize).saturating_sub(1);
                    if idx < 12 { vals[idx] += e.seconds; }
                }
            }
            vals.into_iter().enumerate().map(|(i, secs)| Bucket { label: MONTHS_SHORT[i].to_string(), secs }).collect()
        }
    };

    let source = if raw.plugin_used {
        Source::Plugin
    } else if raw.offline || (raw.history_error.is_some() && approx_count == 0 && local_count > 0) {
        Source::Local
    } else if approx_count == 0 && local_count > 0 {
        Source::Local
    } else {
        Source::Estimated
    };

    Stats { watched, episodes, movies, shows, genres, binge, buckets, source, local_count }
}

// ── State and loading ─────────────────────────────────────────────────────────────────

enum LoadState {
    Idle,
    Loading,
    Ready(Box<RawData>),
    Failed(String),
}

pub struct WatchUi {
    pub range: Range,
    load: LoadState,
    key: String,
    seq: u64,
    cleared: bool,
}

impl Default for WatchUi {
    fn default() -> Self {
        WatchUi { range: Range::Week, load: LoadState::Idle, key: String::new(), seq: 0, cleared: false }
    }
}

impl WatchUi {
    pub fn reset(&mut self) { *self = WatchUi::default(); }
}

pub fn on_open(s: &mut State) {
    if !enabled(s) { return; }
    s.watch_stats.cleared = false;
    refresh_server_hint(s);
    refresh(s);
}

pub fn refresh(s: &mut State) {
    if !enabled(s) {
        s.watch_stats.load = LoadState::Idle;
        return;
    }
    let Some(session) = s.session.clone() else { return };
    let key = format!("{}|{}", session.server, session.user_id);
    let offline = s.offline;
    let plugin_missing = s.settings.reporting_hint;
    let seq = s.watch_stats.seq.wrapping_add(1);
    s.watch_stats.seq = seq;
    s.watch_stats.key = key.clone();
    s.watch_stats.load = LoadState::Loading;
    let work = session.clone();
    s.run(move || fetch_data(&work, offline, plugin_missing), move |s, r| {
        if s.watch_stats.seq != seq || s.watch_stats.key != key || !enabled(s) { return; }
        s.watch_stats.load = match r {
            Ok(data) => LoadState::Ready(Box::new(data)),
            Err(e) => LoadState::Failed(e),
        };
    });
}

pub fn set_range(s: &mut State, range: Range) {
    if !enabled(s) { return; }
    s.watch_stats.range = range;
}

// ── Drawing ───────────────────────────────────────────────────────────────────────────

fn is_dark(ui: &Ui) -> bool { ui.dark }

fn card_fill(ui: &Ui) -> Color { crate::popover::menu_bg(&ui.t) }

fn card_border(ui: &Ui) -> Color {
    if is_dark(ui) { Color::srgb(0x2b2b2b) } else { ui.t.card_border }
}

fn divider(ui: &Ui) -> Color {
    if is_dark(ui) { Color::srgb(0x2e2e2e) } else { ui.t.separator }
}

fn card(ui: &Ui, children: Vec<El>) -> El {
    let mut c = col().w_full().radius(12.0).clip_rounded(12.0)
        .fill(card_fill(ui)).border(1.0, card_border(ui));
    for (i, child) in children.into_iter().enumerate() {
        if i > 0 {
            let key = match child.key_ref() {
                Some(k) => format!("stats-divider/{k}"),
                None => format!("stats-divider/{i}"),
            };
            c = c.child(el().key(key).w_full().h(1.0).fill(divider(ui)).mx(18.0));
        }
        c = c.child(child);
    }
    c
}

fn section(ui: &Ui, title: &str, body: El) -> El {
    col().key(format!("stats/section/{title}")).w_full().gap(8.0)
        .child(text(title.to_owned()).key(format!("stats/heading/{title}")).font(GROUP).color(ui.t.text_secondary).px(2.0))
        .child(body)
}

fn range_bar(s: &State, ui: &Ui) -> El {
    let t = &ui.t;
    let mut track = row().key("stats/range").gap(2.0).padding(3.0).radius(9.0)
        .fill(if is_dark(ui) { Color::srgb(0x1c1c1c) } else { t.control_track })
        .border(1.0, card_border(ui));
    for r in Range::ALL {
        let on = s.watch_stats.range == r;
        let fill = if on {
            if is_dark(ui) { Color::srgb(0x3a3a3a) } else { Color::WHITE }
        } else { Color::TRANSPARENT };
        track = track.child(
            el().key(format!("stats/range/{}", r.key())).role("tab").label(r.label()).checked(on).focusable(true)
                .h(26.0).px(14.0).center().radius(6.0).fill(fill)
                .hover_fill(if on { fill } else { t.control_off })
                .cursor(Cursor::Pointer)
                .on_press(move |s: &mut State, tx: &mut Tx| {
                    if s.watch_stats.range == r { return; }
                    set_range(s, r);
                    tx.animated();
                })
                .child(text(r.label()).font(ROW)
                    .color(if on { t.text } else { t.text_secondary }))
        );
    }
    row().key("stats/range-row").w_full().items_center().gap(12.0).child(track)
}

fn stat_cell(ui: &Ui, label: &str, value: &str) -> El {
    let t = &ui.t;
    col().key(format!("stats/stat/{label}")).grow(1.0).shrink().min_w(0.0).px(18.0).py(16.0).gap(3.0)
        .child(text(value.to_owned()).key(format!("stats/stat-value/{label}")).font(BIG).color(t.text))
        .child(text(label.to_owned()).font(SMALL).color(t.text_secondary))
}

fn summary_card(ui: &Ui, st: &Stats) -> El {
    row().key("stats/summary").w_full().radius(12.0).clip_rounded(12.0)
        .fill(card_fill(ui)).border(1.0, card_border(ui))
        .child(stat_cell(ui, "Watched", &format_hours(st.watched)))
        .child(el().w(1.0).h(54.0).fill(divider(ui)))
        .child(stat_cell(ui, "Episodes", &st.episodes.to_string()))
        .child(el().w(1.0).h(54.0).fill(divider(ui)))
        .child(stat_cell(ui, "Movies", &st.movies.to_string()))
}

fn chart_card(ui: &Ui, range: Range, buckets: &[Bucket]) -> El {
    let t = &ui.t;
    let max = buckets.iter().map(|b| b.secs).fold(0.0f64, f64::max);
    let title = match range {
        Range::Week => "Watch time by day",
        Range::Month => "Watch time by day",
        Range::Year => "Watch time by month",
    };
    let gap = if buckets.len() > 16 { 2.0 } else { 4.0 };
    let chart_h = 88.0f32;
    let mut bars = row().key("stats/chart/bars").w_full().h(chart_h).items_end().gap(gap);
    let mut labels = row().key("stats/chart/labels").w_full().h(14.0).gap(gap);
    for (i, b) in buckets.iter().enumerate() {
        let h = if max > 0.0 && b.secs > 0.0 {
            ((b.secs / max) as f32 * (chart_h - 3.0)).max(2.0)
        } else { 0.0 };
        let name = if b.label.is_empty() { (i + 1).to_string() } else { b.label.clone() };
        bars = bars.child(
            col().key(format!("stats/chart/bar/{i}")).grow(1.0).shrink().min_w(0.0).h_full()
                .justify_end().items_center()
                .child(el().w_full().h(h).radius(2.0).fill(accent())
                    .help(format!("{name}: {}", format_hours(b.secs))))
        );
        labels = labels.child(
            el().key(format!("stats/chart/label/{i}")).grow(1.0).shrink().min_w(0.0).center()
                .child(text(b.label.clone()).font(TINY).color(t.text_secondary))
        );
    }
    let head = row().key("stats/chart/head").w_full().px(18.0).pt(14.0).pb(10.0).gap(10.0).items_center()
        .child(text(title).font(ROW).color(t.text).grow(1.0).shrink().min_w(0.0))
        .children((max > 0.0).then(|| text(format!("Peak {}", format_hours(max))).font(SMALL).color(t.text_secondary)));
    let body = col().key("stats/chart/body").w_full().px(18.0).pt(6.0).pb(14.0).gap(6.0)
        .child(bars)
        .child(el().w_full().h(1.0).fill(divider(ui)))
        .child(labels);
    card(ui, vec![head, body])
}

fn poster_el(s: &State, ui: &Ui, key: String, poster: &Option<(String, String)>, hash: &Option<String>, title: &str, w: f32) -> El {
    let url = s.poster_url_w(poster.as_ref(), w);
    crate::view::picture(s, ui, key.clone(), url, hash.as_ref(), title)
        .key(format!("{key}/pic")).size(w, w * 1.5).radius(5.0).clip_rounded(5.0)
}

fn shows_card(s: &State, ui: &Ui, st: &Stats) -> El {
    let t = &ui.t;
    let rows: Vec<El> = if st.shows.is_empty() {
        vec![row().key("stats/shows/empty").w_full().px(18.0).py(14.0)
            .child(text("No episodes watched in this period.").font(SMALL).color(t.text_secondary))]
    } else {
        st.shows.iter().enumerate().map(|(i, show)| {
            row().key(format!("stats/show/{i}")).w_full().px(18.0).py(10.0).gap(12.0).items_center()
                .child(poster_el(s, ui, format!("stats/show-poster/{i}"), &show.poster, &show.poster_hash, &show.title, 34.0))
                .child(col().gap(2.0).grow(1.0).shrink().min_w(0.0)
                    .child(text(show.title.clone()).font(ROW).color(t.text).truncate())
                    .child(text(format!("{} {} · {}", show.episodes, if show.episodes == 1 { "episode" } else { "episodes" }, format_hours(show.seconds)))
                        .font(SMALL).color(t.text_secondary).truncate()))
        }).collect()
    };
    section(ui, "Top shows", card(ui, rows))
}

fn genres_card(ui: &Ui, st: &Stats) -> El {
    let t = &ui.t;
    let rows: Vec<El> = if st.genres.is_empty() {
        vec![row().key("stats/genres/empty").w_full().px(18.0).py(14.0)
            .child(text("Genres will appear here once you've watched something.").font(SMALL).color(t.text_secondary).wrap())]
    } else {
        st.genres.iter().enumerate().map(|(i, g)| {
            let ratio = g.ratio.clamp(0.02, 1.0);
            let mut bar = row().w_full().h(4.0).radius(2.0).clip_rounded(2.0).fill(t.control_track)
                .child(el().grow(ratio).h_full().fill(accent().alpha(0.78)));
            if ratio < 1.0 { bar = bar.child(el().grow(1.0 - ratio).h_full()); }
            col().key(format!("stats/genre/{i}")).w_full().px(18.0).py(10.0).gap(7.0)
                .child(row().w_full().items_center().gap(10.0)
                    .child(text(g.name.clone()).font(ROW).color(t.text).grow(1.0).shrink().min_w(0.0).truncate())
                    .child(text(format_hours(g.seconds)).font(SMALL).color(t.text_secondary)))
                .child(bar)
        }).collect()
    };
    section(ui, "Top genres", card(ui, rows))
}

fn binge_card(s: &State, ui: &Ui, st: &Stats) -> El {
    let t = &ui.t;
    let row_content = match &st.binge {
        Some(b) => row().key("stats/binge").w_full().px(18.0).py(12.0).gap(12.0).items_center()
            .child(poster_el(s, ui, "stats/binge-poster".into(), &b.poster, &b.poster_hash, &b.title, 38.0))
            .child(col().gap(3.0).grow(1.0).shrink().min_w(0.0)
                .child(text(b.title.clone()).font(ROW).color(t.text).truncate())
                .child(text(format!("{} {} on {}", b.count, if b.count == 1 { "episode" } else { "episodes" }, b.day_label))
                    .font(SMALL).color(t.text_secondary).wrap())),
        None => row().key("stats/binge").w_full().px(18.0).py(14.0)
            .child(text("No episodes watched in this period.").font(SMALL).color(t.text_secondary)),
    };
    section(ui, "Longest binge", card(ui, vec![row_content]))
}

fn loading_card(ui: &Ui) -> El {
    card(ui, vec![row().key("stats/loading").w_full().px(18.0).py(18.0)
        .child(text("Loading watch history…").font(SMALL).color(ui.t.text_secondary))])
        .key("stats/loading-card").transition(Transition::opacity().springs(crate::view::springs()))
}

fn error_card(s: &State, ui: &Ui, error: &str) -> El {
    let t = &ui.t;
    let _ = s;
    let retry = text("Retry").key("stats/retry").role("button").label("Retry").focusable(true)
        .font(ACTION).color(accent()).cursor(Cursor::Pointer).hover_brightness(1.2)
        .on_press(|s: &mut State, tx: &mut Tx| { refresh(s); tx.animated(); });
    card(ui, vec![
        row().key("stats/error").w_full().px(18.0).py(16.0).gap(14.0).items_center()
            .child(col().gap(3.0).grow(1.0).shrink().min_w(0.0)
                .child(text("Couldn't load watch history").font(ROW).color(t.text))
                .child(text(error.to_owned()).font(SMALL).color(t.text_secondary).wrap()))
            .child(retry),
    ]).key("stats/error-card").transition(Transition::opacity().springs(crate::view::springs()))
}

pub fn page(s: &State, ui: &Ui) -> El {
    if !enabled(s) { return el(); }
    let t = &ui.t;
    let show_hint = s.settings.reporting_hint == Some(true);
    // A growth stack owns every top-level block below the range picker. Each block has a stable
    // key, so a warning or a stats section coming or going expands/collapses its own row and
    // slides the rows below from where they were, instead of reusing a neighbour's rect.
    let mut body = col().key("stats/page").w_full().gap(18.0).growth(GrowthSpec::default());
    if show_hint {
        body = body.child(card(ui, vec![
            row().key("stats/reporting-hint").w_full().px(18.0).py(14.0).items_center()
                .child(col().w_full().grow(1.0).shrink().min_w(0.0)
                    .child(reporting_hint_widget(ui, ui.k.c.warning.fg))),
        ]).key("stats/hint").transition(Transition::opacity().springs(crate::view::springs())));
    }
    body = body.child(range_bar(s, ui));
    match &s.watch_stats.load {
        LoadState::Idle | LoadState::Loading => body = body.child(loading_card(ui)),
        LoadState::Failed(e) => body = body.child(error_card(s, ui, e)),
        LoadState::Ready(raw) => {
            let now = now_unix();
            let st = compute(raw, s.watch_stats.range, now);
            body = body
                .child(summary_card(ui, &st))
                .child(section(ui, "Activity", chart_card(ui, s.watch_stats.range, &st.buckets)))
                .child(shows_card(s, ui, &st))
                .child(genres_card(ui, &st))
                .child(binge_card(s, ui, &st));

            let note = st.source.note(raw, st.local_count, s.session.as_ref());
            let clear = text("Clear watch history").key("stats/clear").role("button")
                .label("Clear watch history").help("Remove sessions Splice recorded on this device")
                .focusable(true).font(ACTION).color(ui.danger()).cursor(Cursor::Pointer)
                .hover_brightness(1.25)
                .on_press(|s: &mut State, tx: &mut Tx| { clear_history(s); tx.animated(); });
            let mut foot = row().key("stats/footer/actions").w_full().gap(12.0).items_center().child(clear);
            if s.watch_stats.cleared {
                foot = foot.child(text("Local watch history cleared. Jellyfin's own played history stays on the server.")
                    .key("stats/cleared").font(SMALL).color(t.text_secondary).wrap());
            }
            body = body.child(col().key("stats/footer").w_full().gap(10.0)
                .child(text(note).key("stats/source-note").font(SMALL).color(t.text_secondary).wrap())
                .child(foot));
        }
    }
    body
}

// ── Demo data for headless scenes ─────────────────────────────────────────────────────

/// Seeds a deterministic week of local sessions on the dev fixture (nothing is written to disk)
/// so `--scene watch-stats --snap` shows the page with posters and numbers.
fn demo_meta(id: &str, kind: &str, title: &str, series_id: Option<&str>, ep: &str, poster_id: &str,
             genres: &[&str], runtime: f64) -> MediaMeta {
    MediaMeta {
        id: id.to_string(), kind: kind.to_string(), title: title.to_string(),
        series_id: series_id.map(String::from), episode_title: ep.to_string(),
        poster: Some((poster_id.to_string(), format!("{poster_id}-tag"))), poster_hash: None,
        genres: genres.iter().map(|g| g.to_string()).collect(),
        runtime, last_played: None, play_count: 0,
    }
}

fn demo_record(local: &mut Vec<PlayRecord>, metas: &HashMap<String, MediaMeta>, item_id: &str, ts: i64, seconds: f64) {
    let m = metas.get(item_id).cloned().unwrap_or_default();
    local.push(PlayRecord {
        item_id: item_id.to_string(), series_id: m.series_id, title: m.title,
        episode: m.episode_title, kind: m.kind, start: ts, end: ts + seconds as i64, seconds,
    });
}

pub fn seed_demo(s: &mut State) {
    if !enabled(s) { return; }
    let now = now_unix();
    let (week_start, _) = range_bounds(Range::Week, now);
    let today = day_start(now);
    let mut metas: HashMap<String, MediaMeta> = HashMap::new();
    for (id, series, title, ep, genres) in [
        ("s1-1-1", "s1", "Severance", "Good News About Hell", &["Drama", "Mystery"][..]),
        ("s1-1-2", "s1", "Severance", "Half Loop", &["Drama", "Mystery"][..]),
        ("s1-1-3", "s1", "Severance", "In Perpetuity", &["Drama", "Mystery"][..]),
        ("s1-2-1", "s1", "Severance", "Hello, Ms. Cobel", &["Drama", "Mystery"][..]),
        ("s4-1-1", "s4", "Dark", "Secrets", &["Mystery", "Science Fiction"][..]),
        ("s4-1-2", "s4", "Dark", "Lies", &["Mystery", "Science Fiction"][..]),
        ("s2-1-1", "s2", "The Bear", "System", &["Drama", "Comedy"][..]),
        ("s3-1-1", "s3", "Andor", "Kassa", &["Drama", "Science Fiction"][..]),
        ("s5-1-1", "s5", "Station Eleven", "Wheel of Fire", &["Drama", "Science Fiction"][..]),
    ] {
        metas.insert(id.to_string(), demo_meta(id, "Episode", title, Some(series), ep, series, genres, 2700.0));
    }
    for (id, title, genres, runtime) in [
        ("m1", "Arrival", &["Drama", "Science Fiction"][..], 6960.0),
        ("m3", "Dune", &["Science Fiction", "Adventure"][..], 9300.0),
        ("m4", "Past Lives", &["Romance", "Drama"][..], 6300.0),
    ] {
        metas.insert(id.to_string(), demo_meta(id, "Movie", title, None, "", id, genres, runtime));
    }

    let mut local: Vec<PlayRecord> = Vec::new();
    let days_into_week = ((day_of(now) - day_of(week_start)).clamp(0, 6)) as usize;
    for i in 0..days_into_week {
        let ts = (week_start + (i as i64) * 86400 + 12 * 3600).min((now - 300).max(week_start));
        let ep = match i % 4 { 0 => "s4-1-1", 1 => "s2-1-1", 2 => "s3-1-1", _ => "s5-1-1" };
        demo_record(&mut local, &metas, ep, ts, 2700.0);
    }
    // Today: a Severance binge of four episodes plus a movie earlier in the day.
    let base = (now - 1200).max(today);
    for (i, id) in ["s1-1-1", "s1-1-2", "s1-1-3", "s1-2-1"].iter().enumerate() {
        let ts = (base - ((4 - i) as i64) * 2800).max(today);
        demo_record(&mut local, &metas, id, ts, 2700.0);
    }
    demo_record(&mut local, &metas, "m1", (base - 5 * 2800).max(today), 6960.0);
    // Earlier in the month/year for the other ranges.
    // One item only in Jellyfin's approximate UserData (no local session): exercises the
    // estimated-history path in the demo.
    if let Some(m) = metas.get_mut("m3") {
        m.last_played = Some(now - 9 * 86400);
        m.play_count = 1;
    }
    demo_record(&mut local, &metas, "s4-1-2", now - 11 * 86400, 2700.0);
    demo_record(&mut local, &metas, "m4", now - 20 * 86400, 6300.0);
    demo_record(&mut local, &metas, "s2-1-1", now - 36 * 86400, 2700.0);
    demo_record(&mut local, &metas, "s3-1-1", now - 64 * 86400, 2700.0);
    demo_record(&mut local, &metas, "s5-1-1", now - 95 * 86400, 2700.0);
    demo_record(&mut local, &metas, "m1", now - 130 * 86400, 6960.0);

    let urls: Vec<String> = {
        let mut seen: HashSet<&(String, String)> = HashSet::new();
        metas.values().filter_map(|m| m.poster.as_ref()).filter(|p| seen.insert(*p))
            .filter_map(|p| s.poster_url_w(Some(p), 34.0)).collect()
    };
    s.want_urls(urls, false);

    s.watch_stats.seq = s.watch_stats.seq.wrapping_add(1);
    s.watch_stats.range = Range::Week;
    s.watch_stats.cleared = false;
    s.settings.reporting_hint = Some(true);
    s.watch_stats.load = LoadState::Ready(Box::new(RawData {
        metas, plugin_used: false, local, ..Default::default()
    }));
}
