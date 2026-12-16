//! Pure library filter/sort model and query execution for Jellyfin `/Items`.
//! Shared by the Rune filter bar and native clients; UI state stays in the app crate.

use crate::api::{self, Item, Library, LibIndex};
use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;

// ── Filter model ─────────────────────────────────────────────────────────────────────

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub enum LengthBucket { Short, Medium, Long }

impl std::fmt::Display for LengthBucket {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result { f.write_str(self.id()) }
}

impl LengthBucket {
    pub const ALL: [LengthBucket; 3] = [LengthBucket::Short, LengthBucket::Medium, LengthBucket::Long];
    pub fn id(self) -> &'static str {
        match self { LengthBucket::Short => "short", LengthBucket::Medium => "medium", LengthBucket::Long => "long" }
    }
    pub fn label(self) -> &'static str {
        match self { LengthBucket::Short => "Under 90 min", LengthBucket::Medium => "90–120 min", LengthBucket::Long => "2 h+" }
    }
    pub fn short(self) -> &'static str {
        match self { LengthBucket::Short => "Under 90m", LengthBucket::Medium => "90–120m", LengthBucket::Long => "2h+" }
    }
    pub fn matches(self, secs: u64) -> bool {
        const M: u64 = 60;
        match self {
            LengthBucket::Short => secs > 0 && secs < 90 * M,
            LengthBucket::Medium => (90 * M..=120 * M).contains(&secs),
            LengthBucket::Long => secs > 120 * M,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub enum Quality { FourK, Hd, Hdr }

impl std::fmt::Display for Quality {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result { f.write_str(self.id()) }
}

impl Quality {
    pub const ALL: [Quality; 3] = [Quality::FourK, Quality::Hd, Quality::Hdr];
    pub fn id(self) -> &'static str {
        match self { Quality::FourK => "4k", Quality::Hd => "hd", Quality::Hdr => "hdr" }
    }
    pub fn label(self) -> &'static str {
        match self { Quality::FourK => "4K", Quality::Hd => "HD", Quality::Hdr => "HDR" }
    }
    pub fn matches(self, row: &api::IndexRow) -> bool {
        match self {
            Quality::FourK => row.height >= 2160,
            Quality::Hd => row.height >= 720,
            Quality::Hdr => row.hdr,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub enum WatchedState { Unwatched, InProgress, Watched }

impl std::fmt::Display for WatchedState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result { f.write_str(self.id()) }
}

impl WatchedState {
    pub const ALL: [WatchedState; 3] = [WatchedState::Unwatched, WatchedState::InProgress, WatchedState::Watched];
    pub fn id(self) -> &'static str {
        match self { WatchedState::Unwatched => "unwatched", WatchedState::InProgress => "inprogress", WatchedState::Watched => "watched" }
    }
    pub fn label(self) -> &'static str {
        match self { WatchedState::Unwatched => "Unwatched", WatchedState::InProgress => "In progress", WatchedState::Watched => "Watched" }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub enum SeriesStatus { Continuing, Ended }

impl std::fmt::Display for SeriesStatus {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result { f.write_str(self.id()) }
}

impl SeriesStatus {
    pub const ALL: [SeriesStatus; 2] = [SeriesStatus::Continuing, SeriesStatus::Ended];
    pub fn id(self) -> &'static str {
        match self { SeriesStatus::Continuing => "continuing", SeriesStatus::Ended => "ended" }
    }
    pub fn label(self) -> &'static str {
        match self { SeriesStatus::Continuing => "Continuing", SeriesStatus::Ended => "Ended" }
    }
    pub fn wire(self) -> &'static str {
        match self { SeriesStatus::Continuing => "Continuing", SeriesStatus::Ended => "Ended" }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FilterSet {
    pub genres: BTreeSet<String>,
    /// Decades: 2020 means 2019..2030 in Jellyfin's `Years` param (2020..=2029).
    pub decades: BTreeSet<u32>,
    pub content_ratings: BTreeSet<String>,
    /// Minimum community score: one of 7, 8 or 9.
    pub min_score: Option<u8>,
    pub lengths: BTreeSet<LengthBucket>,
    pub watched: Option<WatchedState>,
    pub favorites: bool,
    pub qualities: BTreeSet<Quality>,
    pub studios: BTreeSet<String>,
    pub statuses: BTreeSet<SeriesStatus>,
}

fn join_set<T: std::fmt::Display>(set: &BTreeSet<T>) -> String {
    let mut out = String::new();
    for (i, v) in set.iter().enumerate() {
        if i > 0 { out.push('\u{1f}'); }
        out.push_str(&v.to_string());
    }
    out
}

impl FilterSet {
    pub fn is_empty(&self) -> bool {
        self.genres.is_empty() && self.decades.is_empty() && self.content_ratings.is_empty()
            && self.min_score.is_none() && self.lengths.is_empty() && self.watched.is_none()
            && !self.favorites && self.qualities.is_empty() && self.studios.is_empty() && self.statuses.is_empty()
    }

    pub fn signature(&self) -> String {
        format!(
            "g={}|d={}|r={}|s={}|l={}|w={}|f={}|q={}|st={}|ss={}",
            join_set(&self.genres),
            join_set(&self.decades),
            join_set(&self.content_ratings),
            self.min_score.map(|v| v.to_string()).unwrap_or_default(),
            join_set(&self.lengths),
            self.watched.map(|w| w.id().to_string()).unwrap_or_default(),
            self.favorites,
            join_set(&self.qualities),
            join_set(&self.studios),
            join_set(&self.statuses),
        )
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum SortKey { #[default] Title, DateAdded, ReleaseDate, Rating, Runtime, Random }

impl SortKey {
    pub const ALL: [SortKey; 6] = [SortKey::Title, SortKey::DateAdded, SortKey::ReleaseDate, SortKey::Rating, SortKey::Runtime, SortKey::Random];
    pub fn id(self) -> &'static str {
        match self { SortKey::Title => "title", SortKey::DateAdded => "date-added", SortKey::ReleaseDate => "release-date", SortKey::Rating => "rating", SortKey::Runtime => "runtime", SortKey::Random => "random" }
    }
    pub fn label(self) -> &'static str {
        match self { SortKey::Title => "Title", SortKey::DateAdded => "Date added", SortKey::ReleaseDate => "Release date", SortKey::Rating => "Rating", SortKey::Runtime => "Runtime", SortKey::Random => "Random" }
    }
    pub fn wire(self) -> &'static str {
        match self { SortKey::Title => "SortName", SortKey::DateAdded => "DateCreated", SortKey::ReleaseDate => "PremiereDate", SortKey::Rating => "CommunityRating", SortKey::Runtime => "Runtime", SortKey::Random => "SortName" }
    }
    pub fn from_id(id: &str) -> Option<SortKey> { SortKey::ALL.into_iter().find(|k| k.id() == id) }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum SortDir { #[default] Asc, Desc }

impl SortDir {
    pub const ALL: [SortDir; 2] = [SortDir::Asc, SortDir::Desc];
    pub fn id(self) -> &'static str { match self { SortDir::Asc => "asc", SortDir::Desc => "desc" } }
    pub fn label(self) -> &'static str { match self { SortDir::Asc => "Ascending", SortDir::Desc => "Descending" } }
    pub fn wire(self) -> &'static str { match self { SortDir::Asc => "Ascending", SortDir::Desc => "Descending" } }
    pub fn from_id(id: &str) -> Option<SortDir> { SortDir::ALL.into_iter().find(|d| d.id() == id) }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Sort { pub key: SortKey, pub dir: SortDir }

impl Sort {
    pub fn is_default(&self) -> bool { self.key == SortKey::Title && self.dir == SortDir::Asc }
    pub fn signature(&self) -> String { format!("{}:{}", self.key.id(), self.dir.id()) }
    pub fn summary(&self) -> String {
        if self.key == SortKey::Random { "Sort: Random".into() }
        else if self.dir == SortDir::Desc { format!("Sort: {} ↓", self.key.label()) }
        else { format!("Sort: {}", self.key.label()) }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LibraryFilters { pub filter: FilterSet, pub sort: Sort }

impl LibraryFilters {
    pub fn is_active(&self) -> bool { !self.filter.is_empty() }
}

pub fn query_key(lib_id: &str, lf: &LibraryFilters) -> String {
    format!("{lib_id}\x1e{}\x1e{}", lf.filter.signature(), lf.sort.signature())
}

pub fn default_key(lib_id: &str) -> String { query_key(lib_id, &LibraryFilters::default()) }


pub fn sorted_ratings<'a>(ratings: impl IntoIterator<Item = &'a String>) -> Vec<String> {
    let mut out: Vec<String> = ratings.into_iter().cloned().collect();
    out.sort_by(|a, b| rating_rank(a).cmp(&rating_rank(b)).then_with(|| a.to_lowercase().cmp(&b.to_lowercase())));
    out
}

pub fn rating_rank(r: &str) -> (u8, String) {
    let key = r.to_ascii_uppercase();
    let rank = match key.as_str() {
        "G" | "TV-G" | "TV-Y" => 0,
        "PG" | "TV-PG" | "TV-Y7" => 1,
        "PG-13" | "TV-14" => 2,
        "R" | "NC-17" | "TV-MA" => 3,
        "UNRATED" | "NR" | "NOT RATED" => 8,
        k if k.starts_with("TV-") => 2,
        _ => 5,
    };
    (rank, key)
}

// ── Query planning and execution ─────────────────────────────────────────────────────

#[derive(Clone, Debug, Default)]
pub struct ClientFilter { pub lengths: Vec<LengthBucket>, pub qualities: Vec<Quality> }

impl ClientFilter {
    pub fn is_empty(&self) -> bool { self.lengths.is_empty() && self.qualities.is_empty() }
    pub fn matches(&self, row: Option<&api::IndexRow>) -> bool {
        if self.is_empty() { return true; }
        let Some(row) = row else { return false; };
        if !self.lengths.is_empty() && !self.lengths.iter().any(|b| b.matches(row.runtime)) { return false; }
        if !self.qualities.is_empty() && !self.qualities.iter().any(|q| q.matches(row)) { return false; }
        true
    }
}

pub struct Plan { pub params: api::LibraryQuery, pub client: ClientFilter, pub full_fetch: bool, pub shuffle: bool }

/// Maps the filter set onto Jellyfin `/Items` parameters plus the small client-side predicate.
pub fn plan_for(f: &FilterSet, sort: Sort) -> Plan {
    let mut params = api::LibraryQuery {
        genres: f.genres.iter().cloned().collect(),
        official_ratings: f.content_ratings.iter().cloned().collect(),
        min_community_rating: f.min_score,
        studios: f.studios.iter().cloned().collect(),
        series_status: f.statuses.iter().map(|s| s.wire()).collect(),
        sort_by: sort.key.wire(),
        sort_order: sort.dir.wire(),
        ..Default::default()
    };
    let mut years = BTreeSet::new();
    for d in &f.decades {
        for y in *d..*d + 10 { years.insert(y); }
    }
    params.years = years.into_iter().collect();
    if let Some(w) = f.watched {
        match w {
            WatchedState::Unwatched => params.filters.push("IsUnplayed"),
            WatchedState::InProgress => params.filters.push("IsResumable"),
            WatchedState::Watched => params.is_played = Some(true),
        }
    }
    if f.favorites { params.is_favorite = Some(true); }
    let mut client = ClientFilter { lengths: f.lengths.iter().copied().collect(), qualities: Vec::new() };
    if !f.qualities.is_empty() {
        if f.qualities.contains(&Quality::Hdr) {
            // HDR has no `/Items` filter; evaluate the whole quality group locally so OR
            // semantics stay exact (4K OR HDR, …).
            client.qualities = f.qualities.iter().copied().collect();
        } else if f.qualities.contains(&Quality::Hd) {
            // HD (>= 720p) already includes 4K, so 4K OR HD is HD.
            params.is_hd = Some(true);
        } else if f.qualities.contains(&Quality::FourK) {
            params.is_4k = Some(true);
        }
    }
    let shuffle = sort.key == SortKey::Random;
    let full_fetch = !client.is_empty() || shuffle;
    Plan { params, client, full_fetch, shuffle }
}

pub struct Loaded { pub items: Vec<Item>, pub total: usize, pub full: bool }

pub fn shuffle_deterministic(items: &mut [Item], key: &str) {
    let digest = blake3::hash(key.as_bytes());
    let bytes = digest.as_bytes();
    let mut state = u64::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3], bytes[4], bytes[5], bytes[6], bytes[7]]) | 1;
    for i in (1..items.len()).rev() {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        let j = (state as usize) % (i + 1);
        items.swap(i, j);
    }
}

pub fn run_plan(session: &api::Session, lib: &Library, lf: &LibraryFilters, key: &str, limit: usize, index: Option<Arc<LibIndex>>) -> Result<Loaded, String> {
    let plan = plan_for(&lf.filter, lf.sort);
    if !plan.full_fetch {
        let (items, total) = api::library_items(session, lib, &plan.params, 0, limit)?;
        return Ok(Loaded { items, total, full: false });
    }
    if !plan.client.is_empty() && index.is_none() {
        return Err("Couldn't evaluate this filter without the library index.".into());
    }
    let mut all: Vec<Item> = Vec::new();
    let mut start = 0usize;
    const CHUNK: usize = 500;
    loop {
        let (items, total) = api::library_items(session, lib, &plan.params, start, CHUNK)?;
        if items.is_empty() { break; }
        let got = items.len();
        for it in items {
            let row = index.as_ref().and_then(|ix| ix.rows.get(&it.id));
            if plan.client.matches(row) { all.push(it); }
        }
        start += got;
        if start >= total || got < CHUNK { break; }
    }
    if plan.shuffle { shuffle_deterministic(&mut all, key); }
    let total = all.len();
    Ok(Loaded { items: all, total, full: true })
}

pub struct Req {
    pub session: api::Session,
    pub lib: Library,
    pub lf: LibraryFilters,
    pub key: String,
    pub lib_id: String,
    pub limit: usize,
    pub index: Option<Arc<LibIndex>>,
}

pub struct Answer {
    pub lib_id: String,
    pub key: String,
    pub lf: LibraryFilters,
    pub limit: usize,
    pub result: Result<Loaded, String>,
}

pub fn run_req(req: Req) -> Answer {
    let result = run_plan(&req.session, &req.lib, &req.lf, &req.key, req.limit, req.index);
    Answer { lib_id: req.lib_id, key: req.key, lf: req.lf, limit: req.limit, result }
}


pub fn build_studio_list(ix: &LibIndex) -> Vec<String> {
    let mut counts: HashMap<&str, usize> = HashMap::new();
    for row in ix.rows.values() {
        for s in &row.studios { *counts.entry(s.as_str()).or_default() += 1; }
    }
    let mut list: Vec<(&str, usize)> = counts.into_iter().collect();
    list.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.to_lowercase().cmp(&b.0.to_lowercase())));
    list.into_iter().map(|(s, _)| s.to_string()).collect()
}
