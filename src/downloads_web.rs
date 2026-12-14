//! Downloads on the web and iOS: a deferred feature. The page and its types stay (the desktop
//! browse UI refers to them), but nothing downloads; the web Downloads page shows an empty state
//! and the iOS UI builds no download controls at all. The native module (`downloads.rs`: two
//! worker threads, `ureq`, HTTP `Range` resume, `.part` files) is compiled out on both.

use crate::api::{Episode, Info, Season};
use crate::State;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Status { Queued, Downloading, Paused, Failed, Done }

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Entry {
    pub id: String,
    pub kind: String,
    pub title: String,
    pub series_id: Option<String>,
    pub series: String,
    pub season_id: Option<String>,
    pub season: Option<u64>,
    pub number: Option<u64>,
    pub year: String,
    pub runtime: Option<String>,
    pub overview: String,
    pub poster: Option<(String, String)>,
    pub still: Option<(String, String)>,
    pub backdrop: Option<(String, String)>,
    pub logo: Option<(String, String)>,
    pub file: Option<String>,
    pub media_source_id: Option<String>,
    pub subs: Vec<String>,
    pub total: u64,
    pub done: u64,
    pub status: Status,
    pub error: Option<String>,
    pub resume: f64,
    pub added: u64,
    pub art: Vec<String>,
}

impl Entry {
    pub fn fraction(&self) -> f64 {
        if self.status == Status::Done { 1.0 } else if self.total > 0 { (self.done as f64 / self.total as f64).min(1.0) } else { 0.0 }
    }

    pub fn code(&self) -> String {
        match (self.season, self.number) {
            (Some(a), Some(b)) => format!("S{a}:E{b}"),
            (_, Some(b)) => format!("E{b}"),
            _ => String::new(),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Pending { pub item_id: String, pub media_source_id: String, pub ticks: i64, pub at: u64 }

pub struct Confirm { pub ids: Vec<String>, pub title: String, pub detail: String }

#[derive(Default)]
pub struct Downloads {
    pub entries: Vec<Entry>,
    pub speed: HashMap<String, f64>,
    pub pending: Vec<Pending>,
    pub confirm: Option<Confirm>,
    pub checking: bool,
}

impl Downloads {
    pub fn get(&self, id: &str) -> Option<&Entry> { self.entries.iter().find(|e| e.id == id) }
    pub fn disk_bytes(&self) -> u64 { 0 }
}

fn blank(id: &str, kind: &str) -> Entry {
    Entry {
        id: id.into(), kind: kind.into(), title: String::new(), series_id: None, series: String::new(), season_id: None,
        season: None, number: None, year: String::new(), runtime: None, overview: String::new(), poster: None, still: None,
        backdrop: None, logo: None, file: None, media_source_id: None, subs: vec![], total: 0, done: 0,
        status: Status::Queued, error: None, resume: 0.0, added: 0, art: vec![],
    }
}

pub fn movie(info: &Info) -> Entry {
    Entry {
        title: info.title.clone(), year: info.year.clone(), runtime: info.runtime.clone(), overview: info.overview.clone(),
        poster: info.poster.clone(), backdrop: info.backdrop.clone(), logo: info.logo.clone(), resume: info.resume,
        ..blank(&info.id, "Movie")
    }
}

pub fn episode(series: &Info, season_id: Option<String>, e: &Episode) -> Entry {
    Entry {
        title: e.title.clone(), series_id: Some(series.id.clone()), series: series.title.clone(), season_id,
        season: e.season, number: e.number, year: series.year.clone(), runtime: e.runtime.clone(), overview: e.overview.clone(),
        poster: series.poster.clone(), still: e.still.clone(), backdrop: series.backdrop.clone(), logo: series.logo.clone(),
        resume: if e.played { 0.0 } else { e.resume },
        ..blank(&e.id, "Episode")
    }
}

// ── Not available ─────────────────────────────────────────────────────────────────────

pub fn open(_s: &mut State) {}

pub fn close(s: &mut State) {
    s.dl = Downloads::default();
    s.offline = false;
    s.offline_return = None;
    crate::toast::clear(s);
}

pub fn add(s: &mut State, _new: Vec<Entry>) { crate::toast::no_downloads(s); }

pub fn pause(_s: &mut State, _id: &str) {}
pub fn resume(_s: &mut State, _id: &str) {}
pub fn ask_delete(_s: &mut State, _ids: Vec<String>, _title: String) {}
pub fn delete(_s: &mut State, _ids: &[String]) {}
pub fn pump(_s: &mut State) {}

pub fn local(_s: &State, _id: &str) -> Option<(String, String, Vec<String>)> { None }
pub fn resume_for(_s: &State, _id: &str) -> Option<f64> { None }
pub fn played(_s: &mut State, _id: &str, _time: f64, _duration: f64) {}
pub fn queue_report(_s: &mut State, _item_id: String, _media_source_id: String, _ticks: i64) {}
pub fn reported(_s: &mut State, _item_id: &str) {}

pub fn seasons(_s: &State, _series: &str) -> Vec<Season> { Vec::new() }
pub fn episodes(_s: &State, _series: &str, _season: &str) -> Vec<Episode> { Vec::new() }

pub fn art_get(_url: &str) -> Option<Vec<u8>> { None }
pub fn reveal_in_finder() {}

/// Offline mode is a native/downloads feature; the web build stays online-only for now.
pub fn set_offline(_s: &mut State, _offline: bool) {}
pub fn check_now(_s: &mut State) {}
pub fn start_probe(_h: rune::AppHandle<State>) {}

pub fn size(bytes: u64) -> String {
    let b = bytes as f64;
    if b >= 1e9 { format!("{:.1} GB", b / 1e9) } else if b >= 1e6 { format!("{:.0} MB", b / 1e6) } else if b >= 1e3 { format!("{:.0} KB", b / 1e3) } else { format!("{bytes} B") }
}
