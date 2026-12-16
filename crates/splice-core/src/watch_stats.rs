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
use crate::player_api::Meta;
use crate::store;
use crate::time::Instant;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};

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
    enabled: bool,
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
    pub fn begin(enabled: bool, session: &Session, item_id: &str) -> Self {
        if !enabled { return Recorder::default(); }
        Recorder {
            active: Some(Active {
                enabled,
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
    pub fn finish(self, meta: Option<&Meta>, title: &str, subtitle: &str) {
        let Some(a) = self.active else { return };
        if !a.enabled || a.watched < 1.0 { return; }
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

/// Drops this device's locally recorded sessions for one server+user.
pub fn clear_records(server: &str, user_id: &str) {
    store::remove(&store_key(server, user_id));
}

/// Replaces the locally recorded sessions for one server+user (used by headless scenes).
pub fn save_records(server: &str, user_id: &str, records: &[PlayRecord]) {
    if let Ok(bytes) = serde_json::to_vec(records) {
        store::write(&store_key(server, user_id), &bytes);
    }
}

// ── Time helpers ──────────────────────────────────────────────────────────────────────

#[cfg(target_arch = "wasm32")]
pub fn now_unix() -> i64 { (js_sys::Date::now() / 1000.0) as i64 }
#[cfg(not(target_arch = "wasm32"))]
pub fn now_unix() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64).unwrap_or(0)
}

#[derive(Clone, Copy)]
pub struct Parts { pub year: i32, pub month: u32, pub day: u32, pub hour: u32, pub min: u32, pub sec: u32, pub wday: u32 }

#[cfg(not(target_arch = "wasm32"))]
pub fn parts(ts: i64) -> Parts {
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
pub fn parts(ts: i64) -> Parts {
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
pub fn local_offset(ts: i64) -> i64 {
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    let t = ts as libc::time_t;
    unsafe { libc::localtime_r(&t, &mut tm); }
    tm.tm_gmtoff as i64
}

#[cfg(target_arch = "wasm32")]
pub fn local_offset(ts: i64) -> i64 {
    let d = js_sys::Date::new(&wasm_bindgen::JsValue::from_f64((ts as f64) * 1000.0));
    -((d.get_timezone_offset() as i64) * 60)
}

pub fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

pub fn local_to_unix(y: i32, m: u32, d: u32, hh: u32, mi: u32, ss: u32) -> i64 {
    let wall = days_from_civil(y as i64, m as i64, d as i64) * 86400
        + hh as i64 * 3600 + mi as i64 * 60 + ss as i64;
    let ts = wall - local_offset(wall);
    wall - local_offset(ts)
}

pub fn day_of(ts: i64) -> i64 {
    let p = parts(ts);
    days_from_civil(p.year as i64, p.month as i64, p.day as i64)
}

pub fn day_start(ts: i64) -> i64 {
    let p = parts(ts);
    ts - (p.hour as i64 * 3600 + p.min as i64 * 60 + p.sec as i64)
}

pub fn is_leap(y: i32) -> bool { (y % 4 == 0 && y % 100 != 0) || y % 400 == 0 }

pub fn days_in_month(y: i32, m: u32) -> u32 {
    match m {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => if is_leap(y) { 29 } else { 28 },
        _ => 30,
    }
}

pub const MONTHS_SHORT: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
pub const WEEKDAYS: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];

pub fn range_bounds(range: Range, now: i64) -> (i64, i64) {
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

pub fn split_offset(raw: &str) -> Option<(&str, i64)> {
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

pub fn parse_iso_time(raw: &str) -> Option<i64> {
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

pub fn format_hours(secs: f64) -> String {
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
pub struct MediaMeta {
    pub id: String,
    pub kind: String,
    pub title: String,
    pub series_id: Option<String>,
    pub episode_title: String,
    pub poster: Option<(String, String)>,
    pub poster_hash: Option<String>,
    pub genres: Vec<String>,
    pub runtime: f64,
    pub last_played: Option<i64>,
    pub play_count: u32,
}

#[derive(Clone, Debug)]
pub struct RawEvent {
    pub item_id: String,
    pub ts: i64,
    pub seconds: f64,
    pub kind: String,
    pub name: String,
}

#[derive(Default)]
pub struct RawData {
    pub metas: HashMap<String, MediaMeta>,
    pub plugin_events: Vec<RawEvent>,
    pub plugin_used: bool,
    /// Admin-only core playback start/stop entries from `/System/ActivityLog/Entries`.
    pub activity_events: Vec<RawEvent>,
    pub local: Vec<PlayRecord>,
    pub history_error: Option<String>,
    pub offline: bool,
}

pub fn parse_meta(v: &Value) -> Option<MediaMeta> {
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

pub fn fetch_data(session: &Session, offline: bool, plugin_missing: Option<bool>) -> Result<RawData, String> {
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

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Bucket { pub label: String, pub secs: f64 }

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ShowStat {
    pub title: String,
    pub poster: Option<(String, String)>,
    pub poster_hash: Option<String>,
    pub seconds: f64,
    pub episodes: usize,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct GenreStat { pub name: String, pub seconds: f64, pub ratio: f32 }

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct BingeStat {
    pub title: String,
    pub poster: Option<(String, String)>,
    pub poster_hash: Option<String>,
    pub count: usize,
    pub day_label: String,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub enum Source { Plugin, Estimated, Local }

impl Source {
    pub fn note(self, raw: &RawData, local_count: usize, session: Option<&Session>) -> String {
        let server = session.map(|x| x.server_name.as_str());
        self.note_parts(local_count, server, raw.offline, raw.history_error.as_deref())
    }

    pub fn note_parts(self, local_count: usize, server: Option<&str>, offline: bool, history_error: Option<&str>) -> String {
        let server = server.filter(|n| !n.is_empty()).unwrap_or("your server");
        let mut out = match self {
            Source::Plugin if local_count > 0 => format!("From Playback Reporting on {server}, plus offline Splice sessions"),
            Source::Plugin => format!("From Playback Reporting on {server}"),
            Source::Estimated if local_count > 0 => "Estimated from your Jellyfin history, plus sessions recorded in Splice".to_string(),
            Source::Estimated => "Estimated from your Jellyfin history".to_string(),
            Source::Local => "Recorded by Splice on this device".to_string(),
        };
        if offline { out.push_str(" · offline"); }
        if let Some(e) = history_error { out.push_str(&format!(" · Jellyfin history unavailable ({e})")); }
        out
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Stats {
    pub watched: f64,
    pub episodes: usize,
    pub movies: usize,
    pub shows: Vec<ShowStat>,
    pub genres: Vec<GenreStat>,
    pub binge: Option<BingeStat>,
    pub buckets: Vec<Bucket>,
    pub source: Source,
    pub local_count: usize,
}

pub fn compute(raw: &RawData, range: Range, now: i64) -> Stats {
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


// ── Persisted per-account stats cache ─────────────────────────────────────────────────

/// The last computed stats for one range, kept per server+user in the app store so the page
/// renders them on the first frame when it opens, then revalidates in the background.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CachedStats {
    pub stats: Stats,
    #[serde(default)]
    pub offline: bool,
    #[serde(default)]
    pub history_error: Option<String>,
}

fn cache_file_key(server: &str, user_id: &str) -> String {
    let id = blake3::hash(format!("{server}\n{user_id}").as_bytes()).to_hex();
    format!("watch-stats/{}.json", &id[..16])
}

/// Loads an account's stats cache (week/month/year together) from the app store.
pub fn load_cached_stats(server: &str, user_id: &str) -> HashMap<String, CachedStats> {
    let file = cache_file_key(server, user_id);
    store::read(&file)
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

/// Saves an account's stats cache to the app store.
pub fn save_cached_stats(server: &str, user_id: &str, cache: &HashMap<String, CachedStats>) {
    let file = cache_file_key(server, user_id);
    if let Ok(bytes) = serde_json::to_vec(cache) {
        store::write(&file, &bytes);
    }
}

/// Computes every range from fresh raw data in one go, so switching ranges and the next visit
/// are instant.
pub fn cached_ranges(raw: &RawData, now: i64) -> HashMap<String, CachedStats> {
    let mut cache = HashMap::new();
    for range in Range::ALL {
        let stats = compute(raw, range, now);
        cache.insert(range.key().to_string(), CachedStats {
            stats,
            offline: raw.offline,
            history_error: raw.history_error.clone(),
        });
    }
    cache
}
