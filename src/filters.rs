//! The library filter bar (Movies and Shows): dropdown chips built on the shared popover
//! surface, multi-select lists, the sort control, and the query layer behind them.
//!
//! Filters the server can express (genres, decades as `Years`, content ratings, minimum
//! community score, watched/favourites, studios, series status, 4K/HD) travel as `/Items` query
//! parameters, so paging stays server-side. Length and HDR (and any mixed quality selection)
//! are evaluated against a lightweight per-library index (ids + RunTimeTicks + video streams +
//! studios) fetched once; those filter sets fetch the server-filtered set in chunks, apply the
//! client predicate and page locally. Random order is fetched once and shuffled locally so its
//! pages never duplicate or skip titles.
//!
//! Queries are debounced (latest wins), keep the previous grid visible while loading, and are
//! cached per filter set for the session. Filters/sort are remembered per library id and reset
//! when the profile changes (`State::clear` calls [`Filters::reset`]).

use crate::api::{self, Item, Library, LibraryFacets, LibIndex};
use crate::popover;
use crate::view::{self, Ui};
use crate::{Grid, GridCache, Load, State, Tab};
use rune::tok::TextStyle;
use rune::{Align, AutoComplete, Color, Cursor, El, HasPopup, Icon, Key, KeyEvent, ScrollSpec, Side, Spring, SpringPair, TextEdit, Transition, Tx, col, el, icon, row, text, text_input};
use rune_kit_core::glyphs::{CHECK, CHEVRON_DOWN, CLOSE, STAR, STAR_FILLED};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

const FILTER_LABEL: TextStyle = TextStyle::new(12.5, 400.0);
const ROW_LABEL: TextStyle = TextStyle::new(13.5, 400.0);
const HEAD_LABEL: TextStyle = TextStyle::new(11.5, 600.0);
const HINT_LABEL: TextStyle = TextStyle::new(11.5, 400.0);
const POPOVER_W: f32 = 220.0;
const LIST_MAX_H: f32 = 320.0;
const GRID_MOVE: Spring = Spring::new(0.24, 0.08);
const POPOVER_HOVER: Spring = Spring::new(0.12, 0.0);

static SORT_ICON: Icon = Icon {
    name: "splice-sort",
    view: 16.0,
    body: r#"<path d="M2.5 4.25H8.5M2.5 8H6.5M2.5 11.75H4.5M11.5 3.25V12.75M11.5 12.75L9.25 10.5M11.5 12.75L13.75 10.5" stroke="currentColor" stroke-width="1.25" fill="none" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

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
    fn matches(self, secs: u64) -> bool {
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
    fn matches(self, row: &api::IndexRow) -> bool {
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

    fn signature(&self) -> String {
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
    fn wire(self) -> &'static str {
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
    fn wire(self) -> &'static str { match self { SortDir::Asc => "Ascending", SortDir::Desc => "Descending" } }
    pub fn from_id(id: &str) -> Option<SortDir> { SortDir::ALL.into_iter().find(|d| d.id() == id) }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Sort { pub key: SortKey, pub dir: SortDir }

impl Sort {
    pub fn is_default(&self) -> bool { self.key == SortKey::Title && self.dir == SortDir::Asc }
    fn signature(&self) -> String { format!("{}:{}", self.key.id(), self.dir.id()) }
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

fn query_key(lib_id: &str, lf: &LibraryFilters) -> String {
    format!("{lib_id}\x1e{}\x1e{}", lf.filter.signature(), lf.sort.signature())
}

fn default_key(lib_id: &str) -> String { query_key(lib_id, &LibraryFilters::default()) }

fn is_fresh(s: &State, key: &str) -> bool {
    let fresh_key = format!("query:{key}");
    s.fresh.get(&fresh_key).is_some_and(|t| t.elapsed() < crate::FRESH)
}

fn sorted_ratings<'a>(ratings: impl IntoIterator<Item = &'a String>) -> Vec<String> {
    let mut out: Vec<String> = ratings.into_iter().cloned().collect();
    out.sort_by(|a, b| rating_rank(a).cmp(&rating_rank(b)).then_with(|| a.to_lowercase().cmp(&b.to_lowercase())));
    out
}

fn rating_rank(r: &str) -> (u8, String) {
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
struct ClientFilter { lengths: Vec<LengthBucket>, qualities: Vec<Quality> }

impl ClientFilter {
    fn is_empty(&self) -> bool { self.lengths.is_empty() && self.qualities.is_empty() }
    fn matches(&self, row: Option<&api::IndexRow>) -> bool {
        if self.is_empty() { return true; }
        let Some(row) = row else { return false; };
        if !self.lengths.is_empty() && !self.lengths.iter().any(|b| b.matches(row.runtime)) { return false; }
        if !self.qualities.is_empty() && !self.qualities.iter().any(|q| q.matches(row)) { return false; }
        true
    }
}

struct Plan { params: api::LibraryQuery, client: ClientFilter, full_fetch: bool, shuffle: bool }

/// Maps the filter set onto Jellyfin `/Items` parameters plus the small client-side predicate.
fn plan_for(f: &FilterSet, sort: Sort) -> Plan {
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

struct Loaded { items: Vec<Item>, total: usize, full: bool }

fn shuffle_deterministic(items: &mut [Item], key: &str) {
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

fn run_plan(session: &api::Session, lib: &Library, lf: &LibraryFilters, key: &str, limit: usize, index: Option<Arc<LibIndex>>) -> Result<Loaded, String> {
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

struct Req {
    session: api::Session,
    lib: Library,
    lf: LibraryFilters,
    key: String,
    lib_id: String,
    limit: usize,
    index: Option<Arc<LibIndex>>,
}

pub struct Answer {
    lib_id: String,
    key: String,
    lf: LibraryFilters,
    limit: usize,
    result: Result<Loaded, String>,
}

fn run_req(req: Req) -> Answer {
    let result = run_plan(&req.session, &req.lib, &req.lf, &req.key, req.limit, req.index);
    Answer { lib_id: req.lib_id, key: req.key, lf: req.lf, limit: req.limit, result }
}

#[derive(Clone)]
struct Cached {
    lf: LibraryFilters,
    items: Vec<Item>,
    total: usize,
    /// The whole filtered result list for client-paginated queries (runtime/HDR/random).
    all: Option<Vec<Item>>,
    #[allow(dead_code)]
    complete: bool,
}

/// Session state for the filter bar and its queries.
pub struct Filters {
    by_lib: HashMap<String, LibraryFilters>,
    facets: HashMap<String, Load<LibraryFacets>>,
    index: HashMap<String, Load<Arc<LibIndex>>>,
    /// Studios per library, most-used first, derived from the index.
    studios: HashMap<String, Vec<String>>,
    cache: HashMap<String, Cached>,
    base_totals: HashMap<String, usize>,
    /// Library whose filter query is on its way, with its query key and whether to dim the grid.
    loading: HashMap<String, (String, bool)>,
    /// Filter sets waiting for the library index (a client-side filter needs it).
    deferred: HashMap<String, (Library, LibraryFilters)>,
    open: Option<Panel>,
    search: TextEdit,
    lit: Option<usize>,
    latest: rune::Latest<Answer>,
}

impl Default for Filters { fn default() -> Self { Self::new() } }

impl Filters {
    pub fn new() -> Self {
        Filters {
            by_lib: HashMap::new(),
            facets: HashMap::new(),
            index: HashMap::new(),
            studios: HashMap::new(),
            cache: HashMap::new(),
            base_totals: HashMap::new(),
            loading: HashMap::new(),
            deferred: HashMap::new(),
            open: None,
            search: TextEdit::new(""),
            lit: None,
            latest: rune::Latest::default().debounce(Duration::from_millis(140)),
        }
    }

    pub fn set_waker(&self, waker: rune::Waker) { self.latest.set_waker(waker); }

    /// Profile switch / sign-out: forget every library's filters, caches and pending query.
    pub fn reset(&mut self) {
        self.latest.cancel();
        self.by_lib.clear();
        self.facets.clear();
        self.index.clear();
        self.studios.clear();
        self.cache.clear();
        self.base_totals.clear();
        self.loading.clear();
        self.deferred.clear();
        self.open = None;
        self.search = TextEdit::new("");
        self.lit = None;
    }

    /// Close the open popover without touching any filter or its focus (navigation).
    pub fn close_ui(&mut self) {
        self.open = None;
        self.search = TextEdit::new("");
        self.lit = None;
    }

    pub fn for_lib(&self, id: &str) -> LibraryFilters {
        self.by_lib.get(id).cloned().unwrap_or_default()
    }

    pub fn for_lib_mut(&mut self, id: &str) -> &mut LibraryFilters {
        self.by_lib.entry(id.to_string()).or_default()
    }

    pub fn is_active(&self, id: &str) -> bool { self.by_lib.get(id).is_some_and(|l| l.is_active()) }

    pub fn base_total(&self, id: &str) -> Option<usize> { self.base_totals.get(id).copied() }

    pub fn is_dim_loading(&self, id: &str) -> bool {
        self.loading.get(id).is_some_and(|(_, dim)| *dim)
    }

    fn index_ready(&self, id: &str) -> bool { matches!(self.index.get(id), Some(Load::Ready(_))) }
    fn index_failed(&self, id: &str) -> bool { matches!(self.index.get(id), Some(Load::Failed(_))) }

    pub fn take_answer(&self) -> Option<Answer> { self.latest.take() }

    pub fn facets_state(&self, id: &str) -> Option<&Load<LibraryFacets>> { self.facets.get(id) }
    pub fn index_state(&self, id: &str) -> Option<&Load<Arc<LibIndex>>> { self.index.get(id) }

    /// Patches copies of items kept in the per-filter-set caches (watched/favourite marks).
    pub fn patch_cached(&mut self, f: &mut impl FnMut(&mut Item)) {
        for c in self.cache.values_mut() {
            c.items.iter_mut().for_each(&mut *f);
            if let Some(all) = c.all.as_mut() { all.iter_mut().for_each(&mut *f); }
        }
    }
}

/// A server mutation (favourite, watched, progress, delete) landed: every cached filter set
/// might now have different membership or marks. Drop all of them and the pending filter
/// request so the next query for any filter set comes from the server.
pub fn invalidate(s: &mut State) {
    s.filters.latest.cancel();
    s.filters.cache.clear();
    s.filters.loading.clear();
    s.filters.deferred.clear();
    if let Some(store) = s.store.as_ref() {
        let mut ids: HashSet<String> = s.grids.keys().cloned().collect();
        if let Some(Load::Ready(libs)) = &s.libs {
            ids.extend(libs.iter().map(|l| l.id.clone()));
        }
        for id in ids { store.remove(&format!("grid-{id}")); }
    }
}

fn build_studio_list(ix: &LibIndex) -> Vec<String> {
    let mut counts: HashMap<&str, usize> = HashMap::new();
    for row in ix.rows.values() {
        for s in &row.studios { *counts.entry(s.as_str()).or_default() += 1; }
    }
    let mut list: Vec<(&str, usize)> = counts.into_iter().collect();
    list.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.to_lowercase().cmp(&b.0.to_lowercase())));
    list.into_iter().map(|(s, _)| s.to_string()).collect()
}

/// Loads a library's filter options (facets) and lightweight index, from disk first and then
/// refreshed in the background, exactly like the rest of the app's caches.
pub fn ensure(s: &mut State, lib: &Library, force: bool) {
    let id = lib.id.clone();
    let fkey = format!("filters-{id}");
    if !matches!(s.filters.facets.get(&id), Some(Load::Ready(_))) {
        if let Some(c) = s.cached::<LibraryFacets>(&fkey) {
            s.filters.facets.insert(id.clone(), Load::Ready(c));
        } else if s.filters.facets.get(&id).is_none() {
            s.filters.facets.insert(id.clone(), Load::Loading);
        }
    }
    let (lf, fid) = (lib.clone(), id.clone());
    s.revalidate(fkey, force, move |ss| api::library_facets(ss, &lf), move |s, r| match r {
        Ok(f) => { s.filters.facets.insert(fid.clone(), Load::Ready(f)); }
        Err(e) => if !matches!(s.filters.facets.get(&fid), Some(Load::Ready(_))) {
            s.filters.facets.insert(fid.clone(), Load::Failed(e));
        },
    });

    let ikey = format!("libindex-{id}");
    if !matches!(s.filters.index.get(&id), Some(Load::Ready(_))) {
        if let Some(c) = s.cached::<LibIndex>(&ikey) {
            let total = c.rows.len();
            s.filters.base_totals.entry(id.clone()).or_insert(total);
            s.filters.studios.insert(id.clone(), build_studio_list(&c));
            s.filters.index.insert(id.clone(), Load::Ready(Arc::new(c)));
        } else if s.filters.index.get(&id).is_none() {
            s.filters.index.insert(id.clone(), Load::Loading);
        }
    }
    let (il, iid) = (lib.clone(), id.clone());
    s.revalidate(ikey, force, move |ss| api::library_index(ss, &il), move |s, r| match r {
        Ok(ix) => {
            s.filters.base_totals.insert(iid.clone(), ix.rows.len());
            s.filters.studios.insert(iid.clone(), build_studio_list(&ix));
            s.filters.index.insert(iid.clone(), Load::Ready(Arc::new(ix)));
            index_ready(s, &iid);
        }
        Err(e) => if !matches!(s.filters.index.get(&iid), Some(Load::Ready(_))) {
            s.filters.index.insert(iid.clone(), Load::Failed(e));
            s.filters.deferred.remove(&iid);
            if s.filters.loading.get(&iid).is_some_and(|(_, dim)| *dim) { s.filters.loading.remove(&iid); }
        },
    });
}

fn index_ready(s: &mut State, id: &str) {
    let Some((lib, lf)) = s.filters.deferred.remove(id) else { return };
    if s.filters.for_lib(id) != lf { return; }
    let key = query_key(id, &lf);
    if s.filters.cache.contains_key(&key) {
        if is_current_lib(s, id) && install_cached(s, &lib, &lf, &key) { crate::keep_filling(s, id); }
        return;
    }
    if s.sync {
        fetch_now(s, &lib, lf, key, api::page(), true);
    } else {
        schedule_latest(s, &lib, &lf, &key);
    }
}

fn is_current_lib(s: &State, lib_id: &str) -> bool {
    s.screen == crate::Screen::Main
        && matches!(s.tab, Tab::Movies | Tab::Shows)
        && crate::current_library(s).is_some_and(|l| l.id == lib_id)
}

fn install_cached(s: &mut State, lib: &Library, lf: &LibraryFilters, key: &str) -> bool {
    let Some(c) = s.filters.cache.get(key) else { return false };
    let items = c.items.clone();
    let total = c.total;
    if lf.filter.is_empty() { s.filters.base_totals.insert(lib.id.clone(), total.max(items.len())); }
    s.want_images(&items);
    s.grids.insert(lib.id.clone(), Load::Ready(Grid { items, total, more: None, query: key.to_string() }));
    s.touch_search_data();
    true
}

/// The prepared cache/grid form of a query answer. Server-paged answers replace the grid with
/// the freshly fetched prefix — never appending an old tail: an item that no longer matches
/// (a removed favourite, an unwatched/watched change) can sit exactly there, and carrying it
/// over kept it in both the visible grid and its cached filter set.
struct Prepared {
    cache_items: Vec<Item>,
    grid_items: Vec<Item>,
    total: usize,
    complete: bool,
    full: Option<Vec<Item>>,
}

fn prepare_loaded(loaded: Loaded, existing_len: usize, limit: usize) -> Prepared {
    if loaded.full {
        let full = loaded.items;
        let total = full.len();
        let want = if existing_len > 0 { existing_len.max(limit).min(total) } else { limit.min(total) };
        let prefix = full[..want].to_vec();
        let complete = want >= total;
        Prepared { cache_items: prefix.clone(), grid_items: prefix, total, complete, full: Some(full) }
    } else {
        let items = loaded.items;
        let total = loaded.total.max(items.len());
        let complete = items.len() >= total;
        Prepared { cache_items: items.clone(), grid_items: items, total, complete, full: None }
    }
}

fn apply_loaded(s: &mut State, lib_id: &str, lf: &LibraryFilters, key: &str, loaded: Loaded, limit: usize) -> bool {
    let existing_len = match s.grids.get(lib_id) {
        Some(Load::Ready(g)) if g.query == key => g.items.len(),
        _ => 0,
    };
    let prepared = prepare_loaded(loaded, existing_len, limit);
    let Prepared { cache_items, grid_items, total, complete, full } = prepared;
    s.filters.cache.insert(key.to_string(), Cached { lf: lf.clone(), items: cache_items.clone(), total, all: full, complete });
    s.fresh.insert(format!("query:{key}"), rune::time::Instant::now());
    if lf.filter.is_empty() { s.filters.base_totals.insert(lib_id.to_string(), total); }

    // Keep the default, unfiltered grid on disk as before (fast launch, stale-while-revalidate).
    if key == default_key(lib_id) && s.filters.cache.get(key).is_some_and(|c| c.all.is_none()) {
        if let Some(store) = s.store.clone() {
            let disk_key = format!("grid-{lib_id}");
            let snap = GridCache { items: cache_items, total };
            crate::task::spawn("cache", move || store.write(&disk_key, &snap));
        }
    }

    let mut changed = false;
    if is_current_lib(s, lib_id) {
        let cur_key = query_key(lib_id, &s.filters.for_lib(lib_id));
        if cur_key == key {
            s.want_images(&grid_items);
            s.grids.insert(lib_id.to_string(), Load::Ready(Grid { items: grid_items, total, more: None, query: key.to_string() }));
            s.touch_search_data();
            crate::keep_filling(s, lib_id);
            changed = true;
        }
    }
    changed
}

fn schedule_latest(s: &mut State, lib: &Library, lf: &LibraryFilters, key: &str) {
    let plan = plan_for(&lf.filter, lf.sort);
    let index = if plan.client.is_empty() { None } else {
        match s.filters.index.get(&lib.id) { Some(Load::Ready(arc)) => Some(arc.clone()), _ => None }
    };
    if !plan.client.is_empty() && index.is_none() {
        s.filters.deferred.insert(lib.id.clone(), (lib.clone(), lf.clone()));
        return;
    }
    let Some(session) = s.session.clone() else { return };
    s.filters.loading.insert(lib.id.clone(), (key.to_string(), true));
    let req = Req { session, lib: lib.clone(), lf: lf.clone(), key: key.to_string(), lib_id: lib.id.clone(), limit: api::page(), index };
    s.filters.latest.request(req, run_req);
}

fn fetch_now(s: &mut State, lib: &Library, lf: LibraryFilters, key: String, limit: usize, dim: bool) {
    let plan = plan_for(&lf.filter, lf.sort);
    let index = if plan.client.is_empty() { None } else {
        match s.filters.index.get(&lib.id) { Some(Load::Ready(arc)) => Some(arc.clone()), _ => None }
    };
    if !plan.client.is_empty() && index.is_none() {
        if s.filters.index_failed(&lib.id) {
            if !matches!(s.grids.get(&lib.id), Some(Load::Ready(_))) {
                s.grids.insert(lib.id.clone(), Load::Failed("Couldn't load this library's filters.".into()));
            }
        } else {
            s.filters.deferred.insert(lib.id.clone(), (lib.clone(), lf));
        }
        return;
    }
    let Some(session) = s.session.clone() else { return };
    let (lib_id, lib2, lf2, key2) = (lib.id.clone(), lib.clone(), lf.clone(), key.clone());
    s.filters.loading.insert(lib_id.clone(), (key.clone(), dim));
    let (work_lib, work_lf, work_key) = (lib2.clone(), lf2.clone(), key2.clone());
    s.run(move || run_plan(&session, &work_lib, &work_lf, &work_key, limit, index), move |s, r| {
        if s.filters.loading.get(&lib_id).is_some_and(|(k, _)| k == &key2) { s.filters.loading.remove(&lib_id); }
        match r {
            Ok(loaded) => { apply_loaded(s, &lib_id, &lf2, &key2, loaded, limit); }
            Err(e) => {
                s.fresh.remove(&format!("query:{key2}"));
                if is_current_lib(s, &lib_id) && query_key(&lib_id, &s.filters.for_lib(&lib_id)) == key2 {
                    let same_ready = matches!(s.grids.get(&lib_id), Some(Load::Ready(g)) if g.query == key2);
                    if !same_ready {
                        s.grids.insert(lib_id.clone(), Load::Failed(e));
                        s.touch_search_data();
                    }
                }
            }
        }
    });
}

/// Player-visible entry points ─────────────────────────────────────────────────────────

/// Loads (or revalidates) the grid for the library's remembered filters, showing a cached
/// filter set at once and fetching another in the background.
pub fn load(s: &mut State, lib: &Library, force: bool) {
    let lib_id = lib.id.clone();
    let lf = s.filters.for_lib(&lib_id);
    let key = query_key(&lib_id, &lf);
    if force {
        let prefix = format!("{lib_id}\x1e");
        s.filters.cache.retain(|k, _| !k.starts_with(&prefix));
        let fresh_prefix = format!("query:{prefix}");
        s.fresh.retain(|k, _| !k.starts_with(&fresh_prefix));
        s.filters.loading.remove(&lib_id);
        s.filters.deferred.remove(&lib_id);
        s.filters.latest.cancel();
        // A filtered refresh doesn't rewrite the default grid cache; drop it rather than leave
        // a stale default grid (watched/favourite marks) for the next launch.
        if key != default_key(&lib_id) && let Some(store) = s.store.as_ref() {
            store.remove(&format!("grid-{lib_id}"));
        }
    }
    let disk_key = format!("grid-{lib_id}");
    if key == default_key(&lib_id) && !s.filters.cache.contains_key(&key) && !force {
        if let Some(c) = s.cached::<GridCache>(&disk_key) {
            let total = c.total.max(c.items.len());
            let complete = c.items.len() >= total;
            s.filters.base_totals.entry(lib_id.clone()).or_insert(total);
            s.filters.cache.insert(key.clone(), Cached { lf: lf.clone(), items: c.items, total, all: None, complete });
        }
    }
    let matching = matches!(s.grids.get(&lib_id), Some(Load::Ready(g)) if g.query == key);
    let has_ready = matches!(s.grids.get(&lib_id), Some(Load::Ready(_)));
    if !matching {
        if s.filters.cache.contains_key(&key) {
            install_cached(s, lib, &lf, &key);
        } else if !has_ready {
            s.grids.insert(lib_id.clone(), Load::Loading);
        }
    }
    if !force && is_fresh(s, &key) { return; }
    let shown = match s.grids.get(&lib_id) {
        Some(Load::Ready(g)) if g.query == key => g.items.len(),
        _ => 0,
    };
    let limit = shown.max(api::page());
    fetch_now(s, lib, lf, key, limit, false);
}

/// A filter or sort changed in the UI: use the cached result for that filter set at once, or
/// debounce a new query while the previous grid stays visible.
pub fn changed(s: &mut State, lib: &Library, tx: &mut Tx) {
    let lib_id = lib.id.clone();
    let lf = s.filters.for_lib(&lib_id);
    let key = query_key(&lib_id, &lf);
    tx.scroll_to_instant(format!("scroll/{lib_id}"), 0.0, 0.0);
    if s.filters.cache.contains_key(&key) {
        s.filters.latest.cancel();
        s.filters.loading.remove(&lib_id);
        s.filters.deferred.remove(&lib_id);
        if install_cached(s, lib, &lf, &key) {
            crate::keep_filling(s, &lib_id);
        }
        return;
    }
    let plan = plan_for(&lf.filter, lf.sort);
    if !plan.client.is_empty() && !s.filters.index_ready(&lib_id) {
        if !s.filters.index_failed(&lib_id) {
            s.filters.deferred.insert(lib_id.clone(), (lib.clone(), lf));
        }
        return;
    }
    if s.sync {
        s.filters.latest.cancel();
        s.filters.loading.remove(&lib_id);
        s.filters.deferred.remove(&lib_id);
        fetch_now(s, lib, lf, key, api::page(), true);
        return;
    }
    schedule_latest(s, lib, &lf, &key);
}

/// A debounced filter answer landed in `poll`. Installs it when it is still for the current
/// library and filter set, animating the grid.
pub fn poll_answer(s: &mut State, ans: Answer) -> bool {
    if s.filters.loading.get(&ans.lib_id).is_some_and(|(k, _)| k == &ans.key) {
        s.filters.loading.remove(&ans.lib_id);
    }
    match ans.result {
        Ok(loaded) => apply_loaded(s, &ans.lib_id, &ans.lf, &ans.key, loaded, ans.limit),
        Err(e) => {
            s.fresh.remove(&format!("query:{}", ans.key));
            if is_current_lib(s, &ans.lib_id) && query_key(&ans.lib_id, &s.filters.for_lib(&ans.lib_id)) == ans.key {
                let same_ready = matches!(s.grids.get(&ans.lib_id), Some(Load::Ready(g)) if g.query == ans.key);
                if !same_ready {
                    s.grids.insert(ans.lib_id.clone(), Load::Failed(e));
                    return true;
                }
            }
            false
        }
    }
}

/// Page the current grid: server-side for ordinary filter sets, a slice from the cached full
/// list for client-evaluated ones (runtime/HDR/random).
pub fn load_more(s: &mut State) {
    if s.offline { return; }
    let Some(lib) = crate::current_library(s) else { return };
    let lib_id = lib.id.clone();
    let (key, start) = match s.grids.get(&lib_id) {
        Some(Load::Ready(g)) => {
            if matches!(g.more, Some(Load::Loading) | Some(Load::Failed(_))) || g.items.len() >= g.total { return; }
            (g.query.clone(), g.items.len())
        }
        _ => return,
    };
    let limit = api::page();
    if let Some(entry) = s.filters.cache.get(&key) && entry.all.is_some() {
        let all = entry.all.as_ref().unwrap();
        if start >= all.len() {
            if let Some(Load::Ready(g)) = s.grids.get_mut(&lib_id) { g.total = start; g.more = None; }
            crate::keep_filling(s, &lib_id);
            return;
        }
        let slice = all[start..(start + limit).min(all.len())].to_vec();
        let (lib2, key2) = (lib_id.clone(), key.clone());
        if let Some(Load::Ready(g)) = s.grids.get_mut(&lib_id) { g.more = Some(Load::Loading); }
        s.run(move || Ok::<_, String>(slice), move |s, r| {
            let Ok(slice) = r else { return };
            let (snap_items, snap_total) = {
                if !matches!(s.grids.get(&lib2), Some(Load::Ready(g)) if g.query == key2) { return; }
                let Some(Load::Ready(g)) = s.grids.get_mut(&lib2) else { return };
                let seen: HashSet<String> = g.items.iter().map(|i| i.id.clone()).collect();
                let add: Vec<Item> = slice.into_iter().filter(|i| !seen.contains(&i.id)).collect();
                g.items.extend(add);
                g.more = None;
                (g.items.clone(), g.total)
            };
            s.touch_search_data();
            if let Some(c) = s.filters.cache.get_mut(&key2) {
                let all_len = c.all.as_ref().map_or(0, |a| a.len());
                if all_len > 0 {
                    let want = snap_items.len().min(all_len);
                    if let Some(all) = c.all.as_ref() { c.items = all[..want].to_vec(); }
                    c.total = snap_total.max(c.total);
                    c.complete = want >= all_len;
                }
            }
            crate::keep_filling(s, &lib2);
        });
        return;
    }
    let Some(session) = s.session.clone() else { return };
    let lf = s.filters.cache.get(&key).map(|c| c.lf.clone()).unwrap_or_else(|| s.filters.for_lib(&lib_id));
    let plan = plan_for(&lf.filter, lf.sort);
    if plan.full_fetch {
        // A client-evaluated query with no cached list yet: refetch it completely.
        fetch_now(s, &lib, lf, key, limit, false);
        return;
    }
    let params = plan.params;
    if let Some(Load::Ready(g)) = s.grids.get_mut(&lib_id) { g.more = Some(Load::Loading); }
    let (lib2, key2) = (lib.clone(), key.clone());
    let work_lib = lib2.clone();
    s.run(move || api::library_items(&session, &work_lib, &params, start, limit), move |s, r| {
        if !matches!(s.grids.get(&lib2.id), Some(Load::Ready(g)) if g.query == key2) { return; }
        match r {
            Ok((items, total)) => {
                s.want_images(&items);
                let (snap_items, snap_total) = {
                    let Some(Load::Ready(g)) = s.grids.get_mut(&lib2.id) else { return };
                    let seen: HashSet<String> = g.items.iter().map(|i| i.id.clone()).collect();
                    let add: Vec<Item> = items.into_iter().filter(|i| !seen.contains(&i.id)).collect();
                    g.items.extend(add);
                    g.total = if g.items.len() < total { total } else { g.items.len() };
                    g.more = None;
                    (g.items.clone(), g.total)
                };
                s.touch_search_data();
                if let Some(c) = s.filters.cache.get_mut(&key2) {
                    c.items = snap_items.clone();
                    c.total = snap_total;
                    c.complete = snap_items.len() >= snap_total;
                }
                if key2 == default_key(&lib2.id) && s.filters.cache.get(&key2).is_some_and(|c| c.all.is_none()) {
                    if let Some(store) = s.store.clone() {
                        let disk_key = format!("grid-{}", lib2.id);
                        let snap = GridCache { items: snap_items, total: snap_total };
                        crate::task::spawn("cache", move || store.write(&disk_key, &snap));
                    }
                }
            }
            Err(e) => {
                if let Some(Load::Ready(g)) = s.grids.get_mut(&lib2.id) { g.more = Some(Load::Failed(e)); }
                return;
            }
        }
        crate::keep_filling(s, &lib2.id);
    });
}

// ── Filter bar UI ────────────────────────────────────────────────────────────────────

#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum Panel { Genre, Decade, Rating, Length, Quality, Watched, Studio, Status, Sort }

impl Panel {
    pub fn id(self) -> &'static str {
        match self {
            Panel::Genre => "genre", Panel::Decade => "decade", Panel::Rating => "rating",
            Panel::Length => "length", Panel::Quality => "quality", Panel::Watched => "watched",
            Panel::Studio => "studio", Panel::Status => "status", Panel::Sort => "sort",
        }
    }
    pub fn title(self) -> &'static str {
        match self {
            Panel::Genre => "Genre", Panel::Decade => "Decade", Panel::Rating => "Rating",
            Panel::Length => "Length", Panel::Quality => "Quality", Panel::Watched => "Watched",
            Panel::Studio => "Studio", Panel::Status => "Status", Panel::Sort => "Sort",
        }
    }
    fn anchor_key(self) -> String {
        match self { Panel::Sort => "filter/sort".into(), _ => format!("filter/chip/{}", self.id()) }
    }
    fn width(self) -> f32 {
        match self {
            Panel::Genre | Panel::Studio | Panel::Rating => 272.0,
            Panel::Sort => 236.0,
            Panel::Decade => 184.0,
            _ => POPOVER_W,
        }
    }
    fn searchable(self) -> bool { matches!(self, Panel::Genre | Panel::Studio) }
}

fn open_panel(s: &mut State, tx: &mut Tx, lib: Library, panel: Panel) {
    if s.filters.open == Some(panel) {
        close(s, tx);
        return;
    }
    s.filters.open = Some(panel);
    s.filters.search = TextEdit::new("");
    s.filters.lit = None;
    popover::opening(tx);
    let focus = if panel.searchable() { "filter/search" } else { "filter/popover" };
    tx.focus_when_shown(focus, false);
    ensure(s, &lib, false);
}

fn close(s: &mut State, tx: &mut Tx) {
    let Some(panel) = s.filters.open.take() else { return };
    s.filters.search = TextEdit::new("");
    s.filters.lit = None;
    popover::closing(tx);
    tx.return_focus(panel.anchor_key(), false);
}

fn clear_panel(s: &mut State, tx: &mut Tx, lib: &Library, panel: Panel) {
    {
        let f = &mut s.filters.for_lib_mut(&lib.id).filter;
        match panel {
            Panel::Genre => f.genres.clear(),
            Panel::Decade => f.decades.clear(),
            Panel::Rating => { f.content_ratings.clear(); f.min_score = None; }
            Panel::Length => f.lengths.clear(),
            Panel::Quality => f.qualities.clear(),
            Panel::Watched => f.watched = None,
            Panel::Studio => f.studios.clear(),
            Panel::Status => f.statuses.clear(),
            Panel::Sort => {}
        }
    }
    changed(s, lib, tx);
    tx.animated();
}

fn clear_all(s: &mut State, tx: &mut Tx, lib: &Library) {
    s.filters.for_lib_mut(&lib.id).filter = FilterSet::default();
    changed(s, lib, tx);
    tx.animated();
}

fn group_active(f: &FilterSet, panel: Panel) -> bool {
    match panel {
        Panel::Genre => !f.genres.is_empty(),
        Panel::Decade => !f.decades.is_empty(),
        Panel::Rating => !f.content_ratings.is_empty() || f.min_score.is_some(),
        Panel::Length => !f.lengths.is_empty(),
        Panel::Quality => !f.qualities.is_empty(),
        Panel::Watched => f.watched.is_some(),
        Panel::Studio => !f.studios.is_empty(),
        Panel::Status => !f.statuses.is_empty(),
        Panel::Sort => false,
    }
}

fn toggle_set<T: Ord>(set: &mut BTreeSet<T>, value: T) {
    if !set.remove(&value) { set.insert(value); }
}

fn toggle_opt(s: &mut State, tx: &mut Tx, lib: &Library, panel: Panel, id: &str) {
    {
        let lf = s.filters.for_lib_mut(&lib.id);
        if panel == Panel::Sort {
            if let Some(k) = id.strip_prefix("sort:").and_then(SortKey::from_id) {
                lf.sort.key = k;
            } else if let Some(d) = id.strip_prefix("dir:").and_then(SortDir::from_id) {
                lf.sort.dir = d;
            }
        } else {
            let f = &mut lf.filter;
            match panel {
                Panel::Genre => if let Some(name) = id.strip_prefix("g:") { toggle_set(&mut f.genres, name.to_string()); },
                Panel::Decade => if let Some(y) = id.strip_prefix("d:").and_then(|x| x.parse::<u32>().ok()) { toggle_set(&mut f.decades, y); },
                Panel::Rating => {
                    if let Some(v) = id.strip_prefix("score:").and_then(|x| x.parse::<u8>().ok()) {
                        f.min_score = if f.min_score == Some(v) { None } else { Some(v) };
                    } else if let Some(r) = id.strip_prefix("rated:") {
                        toggle_set(&mut f.content_ratings, r.to_string());
                    }
                }
                Panel::Length => if let Some(b) = id.strip_prefix("len:").and_then(|x| LengthBucket::ALL.into_iter().find(|b| b.id() == x)) { toggle_set(&mut f.lengths, b); },
                Panel::Quality => if let Some(q) = id.strip_prefix("q:").and_then(|x| Quality::ALL.into_iter().find(|q| q.id() == x)) { toggle_set(&mut f.qualities, q); },
                Panel::Watched => if let Some(w) = id.strip_prefix("w:").and_then(|x| WatchedState::ALL.into_iter().find(|w| w.id() == x)) {
                    f.watched = if f.watched == Some(w) { None } else { Some(w) };
                },
                Panel::Studio => if let Some(name) = id.strip_prefix("st:") { toggle_set(&mut f.studios, name.to_string()); },
                Panel::Status => if let Some(st) = id.strip_prefix("s:").and_then(|x| SeriesStatus::ALL.into_iter().find(|s| s.id() == x)) { toggle_set(&mut f.statuses, st); },
                Panel::Sort => {}
            }
        }
    }
    changed(s, lib, tx);
    tx.animated();
}

fn summary_list(labels: &[String], default: &str) -> String {
    match labels.len() {
        0 => default.to_string(),
        1 => labels[0].clone(),
        2 => format!("{}, {}", labels[0], labels[1]),
        n => format!("{} +{}", labels[0], n - 1),
    }
}

/// (chip label, active, accessible selected text)
fn panel_summary(panel: Panel, lf: &LibraryFilters) -> (String, bool, String) {
    let f = &lf.filter;
    match panel {
        Panel::Genre => {
            let labels: Vec<String> = f.genres.iter().cloned().collect();
            (summary_list(&labels, "Genre"), !labels.is_empty(), labels.join(", "))
        }
        Panel::Decade => {
            let labels: Vec<String> = f.decades.iter().rev().map(|d| format!("{d}s")).collect();
            (summary_list(&labels, "Decade"), !labels.is_empty(), labels.join(", "))
        }
        Panel::Rating => {
            let score = f.min_score.map(|s| format!("{s}+"));
            let ratings: Vec<String> = sorted_ratings(f.content_ratings.iter());
            let rsum = if ratings.is_empty() { None } else { Some(summary_list(&ratings, "")) };
            let label = match (&score, &rsum) {
                (Some(a), Some(b)) => format!("{a} · {b}"),
                (Some(a), None) => a.clone(),
                (None, Some(b)) => b.clone(),
                (None, None) => "Rating".into(),
            };
            let active = score.is_some() || !ratings.is_empty();
            let full = match (&score, &ratings) {
                (Some(a), r) if !r.is_empty() => format!("{a}, {}", r.join(", ")),
                (Some(a), _) => a.clone(),
                (None, r) => r.join(", "),
            };
            (label, active, full)
        }
        Panel::Length => {
            let short: Vec<String> = LengthBucket::ALL.iter().filter(|b| f.lengths.contains(b)).map(|b| b.short().to_string()).collect();
            let full: Vec<String> = LengthBucket::ALL.iter().filter(|b| f.lengths.contains(b)).map(|b| b.label().to_string()).collect();
            (summary_list(&short, "Length"), !short.is_empty(), full.join(", "))
        }
        Panel::Quality => {
            let labels: Vec<String> = Quality::ALL.iter().filter(|q| f.qualities.contains(q)).map(|q| q.label().to_string()).collect();
            (summary_list(&labels, "Quality"), !labels.is_empty(), labels.join(", "))
        }
        Panel::Watched => {
            let label = f.watched.map(|w| w.label().to_string());
            (label.clone().unwrap_or_else(|| "Watched".into()), label.is_some(), label.unwrap_or_default())
        }
        Panel::Studio => {
            let labels: Vec<String> = f.studios.iter().cloned().collect();
            (summary_list(&labels, "Studio"), !labels.is_empty(), labels.join(", "))
        }
        Panel::Status => {
            let labels: Vec<String> = SeriesStatus::ALL.iter().filter(|s| f.statuses.contains(s)).map(|s| s.label().to_string()).collect();
            (summary_list(&labels, "Status"), !labels.is_empty(), labels.join(", "))
        }
        Panel::Sort => {
            let s = lf.sort.summary();
            (s.clone(), !lf.sort.is_default(), s)
        }
    }
}

fn filter_chip(ui: &Ui, lib: &Library, lf: &LibraryFilters, panel: Panel) -> El {
    let t = &ui.t;
    let (label, active, full) = panel_summary(panel, lf);
    let (bg, ink) = if active { (t.text, t.bg) } else { (t.control_track, t.text) };
    let chev = if active { t.bg.alpha(0.65) } else { t.text_secondary };
    let (lib_open, lib_clear) = (lib.clone(), lib.clone());
    let access = if active { format!("{} filter, {} selected", panel.title(), full) } else { format!("{} filter", panel.title()) };
    let trigger = row().key(panel.anchor_key()).role("button").label(access).has_popup(HasPopup::Menu).focusable(true)
        .h(30.0).pl(11.0).pr(if active { 4.0 } else { 9.0 }).gap(5.0).items_center()
        .cursor(Cursor::Pointer)
        .child(text(label).font(FILTER_LABEL).color(ink).max_w(190.0).truncate())
        .child(icon(&CHEVRON_DOWN, 12.0).color(chev).a11y_hidden())
        .on_press(move |s: &mut State, tx: &mut Tx| open_panel(s, tx, lib_open.clone(), panel));
    let mut outer = row().key(format!("filters/chip/{}/box", panel.id())).h(30.0).radius(15.0).items_center()
        .fill(bg).hover_fill(if active { t.text.alpha(0.9) } else { t.hover })
        .motion(if ui.reduced { Spring::NONE } else { Spring::new(0.18, 0.0) })
        .child(trigger);
    if active {
        let clear_label = format!("Clear {} filter", panel.title());
        outer = outer.child(el().key(format!("filter/clear/{}", panel.id())).role("button").label(clear_label.clone()).help(clear_label)
            .focusable(true).size(22.0, 22.0).mr(4.0).center().radius(11.0)
            .cursor(Cursor::Pointer)
            .on_press(move |s: &mut State, tx: &mut Tx| clear_panel(s, tx, &lib_clear, panel))
            .child(icon(&CLOSE, 11.0).color(ink).a11y_hidden()));
    }
    outer
}

fn favorites_chip(ui: &Ui, lib: &Library, lf: &LibraryFilters) -> El {
    let t = &ui.t;
    let active = lf.filter.favorites;
    let (bg, ink) = if active { (t.text, t.bg) } else { (t.control_track, t.text) };
    let (lib_toggle, lib_clear) = (lib.clone(), lib.clone());
    let trigger = row().key("filter/chip/favorites").role("button")
        .label(if active { "Favorites filter, active" } else { "Favorites filter" }).focusable(true).checked(active)
        .h(30.0).pl(10.0).pr(if active { 4.0 } else { 11.0 }).gap(5.0).items_center()
        .cursor(Cursor::Pointer)
        .child(icon(if active { &STAR_FILLED } else { &STAR }, 13.0).color(if active { ink } else { t.text_secondary }).a11y_hidden())
        .child(text("Favorites").font(FILTER_LABEL).color(ink))
        .on_press(move |s: &mut State, tx: &mut Tx| {
            let now = !s.filters.for_lib(&lib_toggle.id).filter.favorites;
            s.filters.for_lib_mut(&lib_toggle.id).filter.favorites = now;
            changed(s, &lib_toggle, tx);
            tx.animated();
        });
    let mut outer = row().key("filters/chip/favorites/box").h(30.0).radius(15.0).items_center()
        .fill(bg).hover_fill(if active { t.text.alpha(0.9) } else { t.hover })
        .motion(if ui.reduced { Spring::NONE } else { Spring::new(0.18, 0.0) })
        .child(trigger);
    if active {
        outer = outer.child(el().key("filter/clear/favorites").role("button").label("Clear favorites filter").help("Clear favorites filter")
            .focusable(true).size(22.0, 22.0).mr(4.0).center().radius(11.0)
            .cursor(Cursor::Pointer)
            .on_press(move |s: &mut State, tx: &mut Tx| {
                s.filters.for_lib_mut(&lib_clear.id).filter.favorites = false;
                changed(s, &lib_clear, tx);
                tx.animated();
            })
            .child(icon(&CLOSE, 11.0).color(ink).a11y_hidden()));
    }
    outer
}

fn sort_button(ui: &Ui, lib: &Library, lf: &LibraryFilters) -> El {
    let t = &ui.t;
    let active = !lf.sort.is_default();
    let label = lf.sort.summary();
    let lib_open = lib.clone();
    let trigger = row().key("filter/sort").role("button").label(format!("{label}, choose sort order")).has_popup(HasPopup::Menu).focusable(true)
        .h_full().px(10.0).gap(6.0).items_center().cursor(Cursor::Pointer)
        .child(icon(&SORT_ICON, 14.0).color(if active { t.text } else { t.text_secondary }).a11y_hidden())
        .child(text(label).font(FILTER_LABEL).color(t.text))
        .child(icon(&CHEVRON_DOWN, 12.0).color(t.text_secondary).a11y_hidden())
        .on_press(move |s: &mut State, tx: &mut Tx| open_panel(s, tx, lib_open.clone(), Panel::Sort));
    row().key("filters/sort/box").h(30.0).radius(8.0).items_center().fill(Color::TRANSPARENT)
        .border(1.0, t.separator).hover_fill(t.hover)
        .child(trigger)
}

/// The row between the library header and the poster grid: filter chips on the left, a
/// distinct ghost sort control right-aligned.
pub fn bar(s: &State, ui: &Ui, lib: &Library) -> El {
    let lf = s.filters.for_lib(&lib.id);
    let movies = lib.kind == "movies";
    let mut chips = row().key("filters/chips").gap(8.0).flex_wrap().items_center().grow(1.0).min_w(0.0);
    chips = chips.child(filter_chip(ui, lib, &lf, Panel::Genre))
        .child(filter_chip(ui, lib, &lf, Panel::Decade))
        .child(filter_chip(ui, lib, &lf, Panel::Rating));
    if !movies {
        chips = chips.child(filter_chip(ui, lib, &lf, Panel::Status));
    }
    if movies {
        chips = chips.child(filter_chip(ui, lib, &lf, Panel::Length))
            .child(filter_chip(ui, lib, &lf, Panel::Quality));
    }
    chips = chips.child(filter_chip(ui, lib, &lf, Panel::Watched))
        .child(favorites_chip(ui, lib, &lf))
        .child(filter_chip(ui, lib, &lf, Panel::Studio));
    if lf.is_active() {
        let lib_clear = lib.clone();
        chips = chips.child(text("Clear all").key("filters/clear-all").role("button").label("Clear all filters").focusable(true)
            .font(TextStyle::new(12.5, 500.0)).color(ui.t.text_secondary).px(8.0).py(6.0).radius(6.0)
            .hover_fill(ui.t.hover).cursor(Cursor::Pointer)
            .on_press(move |s: &mut State, tx: &mut Tx| clear_all(s, tx, &lib_clear)));
    }
    row().key("filters/bar").w_full().gap(12.0).items_start()
        .child(chips)
        .child(sort_button(ui, lib, &lf))
}

/// Shown when a filter set matches nothing.
pub fn empty(_s: &State, ui: &Ui, lib: &Library) -> El {
    let lib_clear = lib.clone();
    col().w_full().py(36.0).gap(14.0).center()
        .child(text("No titles match these filters.").font(view::BODY).color(ui.t.text_secondary))
        .child(el().key("filters/empty-clear").h(32.0).px(14.0).center().radius(8.0)
            .fill(ui.t.control_off).hover_fill(ui.t.control_track)
            .role("button").label("Clear filters").focusable(true).cursor(Cursor::Pointer)
            .on_press(move |s: &mut State, tx: &mut Tx| clear_all(s, tx, &lib_clear))
            .child(text("Clear filters").font(view::BUTTON).color(ui.t.text)))
}

// ── Popover ──────────────────────────────────────────────────────────────────────────

struct OptRow {
    id: String,
    label: String,
    checked: bool,
    radio: bool,
    header: Option<&'static str>,
}

struct PanelData {
    rows: Vec<OptRow>,
    status: Option<&'static str>,
}

fn matches_query(label: &str, q: &str) -> bool {
    if q.is_empty() { return true; }
    label.to_lowercase().contains(&q.to_lowercase())
}

fn panel_data(s: &State, lib: &Library, lf: &LibraryFilters, panel: Panel) -> PanelData {
    let q = s.filters.search.text.trim();
    let f = &lf.filter;
    match panel {
        Panel::Genre => match s.filters.facets.get(&lib.id) {
            Some(Load::Ready(fac)) => {
                let mut genres = fac.genres.clone();
                genres.sort_by_key(|g| g.to_lowercase());
                let rows: Vec<OptRow> = genres.into_iter().filter(|g| matches_query(g, q)).map(|g| OptRow {
                    checked: f.genres.contains(&g), id: format!("g:{g}"), label: g, radio: false, header: None,
                }).collect();
                let status = if rows.is_empty() { Some(if q.is_empty() { "No genres." } else { "No matches." }) } else { None };
                PanelData { rows, status }
            }
            Some(Load::Failed(_)) => PanelData { rows: vec![], status: Some("Couldn't load genres.") },
            _ => PanelData { rows: vec![], status: Some("Loading…") },
        },
        Panel::Studio => match s.filters.index.get(&lib.id) {
            Some(Load::Ready(_)) => {
                let list = s.filters.studios.get(&lib.id).cloned().unwrap_or_default();
                let rows: Vec<OptRow> = list.into_iter().filter(|st| matches_query(st, q)).map(|st| OptRow {
                    checked: f.studios.contains(&st), id: format!("st:{st}"), label: st, radio: false, header: None,
                }).collect();
                let status = if rows.is_empty() { Some(if q.is_empty() { "No studios." } else { "No matches." }) } else { None };
                PanelData { rows, status }
            }
            Some(Load::Failed(_)) => PanelData { rows: vec![], status: Some("Couldn't load studios.") },
            _ => PanelData { rows: vec![], status: Some("Loading…") },
        },
        Panel::Decade => match s.filters.facets.get(&lib.id) {
            Some(Load::Ready(fac)) => {
                let decades: BTreeSet<u32> = fac.years.iter().map(|y| (y / 10) * 10).collect();
                let rows: Vec<OptRow> = decades.into_iter().rev().map(|d| OptRow {
                    checked: f.decades.contains(&d), id: format!("d:{d}"), label: format!("{d}s"), radio: false, header: None,
                }).collect();
                let status = if rows.is_empty() { Some("No years.") } else { None };
                PanelData { rows, status }
            }
            Some(Load::Failed(_)) => PanelData { rows: vec![], status: Some("Couldn't load years.") },
            _ => PanelData { rows: vec![], status: Some("Loading…") },
        },
        Panel::Rating => {
            let mut rows: Vec<OptRow> = [9u8, 8, 7].into_iter().map(|v| OptRow {
                id: format!("score:{v}"), label: format!("{v}+"), checked: f.min_score == Some(v), radio: true,
                header: (v == 9).then_some("Community score"),
            }).collect();
            let mut status = None;
            match s.filters.facets.get(&lib.id) {
                Some(Load::Ready(fac)) => {
                    let ratings = sorted_ratings(fac.official_ratings.iter());
                    for (i, r) in ratings.into_iter().enumerate() {
                        rows.push(OptRow {
                            checked: f.content_ratings.contains(&r), id: format!("rated:{r}"), label: r, radio: false,
                            header: (i == 0).then_some("Content rating"),
                        });
                    }
                }
                Some(Load::Failed(_)) => status = Some("Couldn't load content ratings."),
                _ => status = Some("Loading content ratings…"),
            }
            PanelData { rows, status }
        }
        Panel::Length => PanelData {
            rows: LengthBucket::ALL.iter().map(|b| OptRow {
                id: format!("len:{}", b.id()), label: b.label().into(), checked: f.lengths.contains(b), radio: false, header: None,
            }).collect(),
            status: None,
        },
        Panel::Quality => PanelData {
            rows: Quality::ALL.iter().map(|q| OptRow {
                id: format!("q:{}", q.id()), label: q.label().into(), checked: f.qualities.contains(q), radio: false, header: None,
            }).collect(),
            status: None,
        },
        Panel::Watched => PanelData {
            rows: WatchedState::ALL.iter().map(|w| OptRow {
                id: format!("w:{}", w.id()), label: w.label().into(), checked: f.watched == Some(*w), radio: true, header: None,
            }).collect(),
            status: None,
        },
        Panel::Status => PanelData {
            rows: SeriesStatus::ALL.iter().map(|st| OptRow {
                id: format!("s:{}", st.id()), label: st.label().into(), checked: f.statuses.contains(st), radio: false, header: None,
            }).collect(),
            status: None,
        },
        Panel::Sort => {
            let mut rows: Vec<OptRow> = SortKey::ALL.iter().map(|k| OptRow {
                id: format!("sort:{}", k.id()), label: k.label().into(), checked: lf.sort.key == *k, radio: true,
                header: (*k == SortKey::Title).then_some("Sort by"),
            }).collect();
            if lf.sort.key != SortKey::Random {
                for d in SortDir::ALL {
                    rows.push(OptRow {
                        id: format!("dir:{}", d.id()), label: d.label().into(), checked: lf.sort.dir == d, radio: true,
                        header: (d == SortDir::Asc).then_some("Order"),
                    });
                }
            }
            PanelData { rows, status: None }
        }
    }
}

fn row_key(panel: Panel, id: &str) -> String { format!("filter/opt/{}/{}", panel.id(), id) }

fn move_lit(s: &mut State, tx: &mut Tx, step: i64) {
    let Some(panel) = s.filters.open else { return };
    let Some(lib) = crate::current_library(s) else { return };
    let lf = s.filters.for_lib(&lib.id);
    let data = panel_data(s, &lib, &lf, panel);
    let n = data.rows.len();
    if n == 0 { return; }
    let next = popover::cycle(n, s.filters.lit.filter(|i| *i < n), step);
    s.filters.lit = Some(next);
    tx.instant();
    tx.scroll_into_view(row_key(panel, &data.rows[next].id));
}

fn toggle_from_lit(s: &mut State, tx: &mut Tx) {
    let Some(panel) = s.filters.open else { return };
    let Some(lib) = crate::current_library(s) else { return };
    let lf = s.filters.for_lib(&lib.id);
    let data = panel_data(s, &lib, &lf, panel);
    if data.rows.is_empty() { return; }
    let picked = s.filters.lit.filter(|i| *i < data.rows.len())
        .or_else(|| (0..data.rows.len()).find(|&i| tx.is_hovered(&row_key(panel, &data.rows[i].id))))
        .unwrap_or(0);
    let id = data.rows[picked].id.clone();
    s.filters.lit = Some(picked);
    toggle_opt(s, tx, &lib, panel, &id);
}

fn search_query_mut(s: &mut State) -> &mut TextEdit { &mut s.filters.search }

fn search_changed(s: &mut State, tx: &mut Tx) {
    s.filters.lit = Some(0);
    tx.instant();
}

fn search_key(s: &mut State, ev: &KeyEvent, tx: &mut Tx) -> bool {
    let plain = !ev.mods.alt && !ev.mods.cmd && !ev.mods.shift;
    match &ev.key {
        Key::Down if plain => { move_lit(s, tx, 1); true }
        Key::Up if plain => { move_lit(s, tx, -1); true }
        Key::Enter => { toggle_from_lit(s, tx); true }
        Key::Escape => { close(s, tx); true }
        Key::Tab => { close(s, tx); true }
        Key::Text(t) if t == " " => false,
        _ => false,
    }
}

fn popover_key(s: &mut State, ev: &KeyEvent, tx: &mut Tx) -> bool {
    let plain = !ev.mods.alt && !ev.mods.cmd && !ev.mods.shift;
    match &ev.key {
        Key::Down if plain => { move_lit(s, tx, 1); true }
        Key::Up if plain => { move_lit(s, tx, -1); true }
        Key::Enter => { toggle_from_lit(s, tx); true }
        Key::Text(t) if t == " " => { toggle_from_lit(s, tx); true }
        Key::Escape => { close(s, tx); true }
        Key::Tab => { close(s, tx); true }
        _ => false,
    }
}

fn control(ui: &Ui, checked: bool, radio: bool) -> El {
    let t = &ui.t;
    let base = el().size(16.0, 16.0).shrink().center();
    if checked {
        if radio {
            base.radius(8.0).fill(t.text).child(el().size(6.0, 6.0).radius(3.0).fill(t.bg))
        } else {
            base.radius(4.5).fill(t.text).child(icon(&CHECK, 12.0).color(t.bg).a11y_hidden())
        }
    } else if radio {
        base.radius(8.0).border(1.5, t.text_secondary.alpha(0.55))
    } else {
        base.radius(4.5).border(1.5, t.text_secondary.alpha(0.55))
    }
}

fn panel_body(s: &State, ui: &Ui, lib: &Library, lf: &LibraryFilters, panel: Panel) -> El {
    let t = &ui.t;
    let data = panel_data(s, lib, lf, panel);
    let selected_row = s.filters.lit.filter(|i| *i < data.rows.len()).map(|i| row_key(panel, &data.rows[i].id));
    let mut body = col().w_full();
    if panel.searchable() {
        let mut search = text_input(&s.filters.search, TextStyle::new(13.5, 400.0)).key("filter/search")
            .role("combobox").auto_complete(AutoComplete::List).expanded(true)
            .label("Search").placeholder(if panel == Panel::Genre { "Search genres" } else { "Search studios" }, t.text_secondary)
            .color(t.text).single_line().grow(1.0).shrink().min_w(0.0).h(30.0).align_y(Align::Center)
            .select_all_on_focus(true)
            .on_edit(search_query_mut)
            .on_input_change(|s: &mut State, tx: &mut Tx| search_changed(s, tx))
            .on_input_key(|s: &mut State, ev: &KeyEvent, tx: &mut Tx| search_key(s, ev, tx));
        if let Some(key) = selected_row.clone() { search = search.active_descendant(key); }
        body = body.child(
            row().w_full().h(38.0).px(10.0).gap(8.0).items_center()
                .child(icon(&crate::icons::SEARCH, 14.0).color(t.text_secondary).a11y_hidden())
                .child(search),
        );
    }
    let mut list = col().key("filter/list").w_full().py(3.0);
    for (i, row_data) in data.rows.iter().enumerate() {
        if let Some(h) = row_data.header {
            list = list.child(text(h).key(format!("filter/head/{}/{}", panel.id(), h))
                .font(HEAD_LABEL).color(t.text_secondary).px(12.0).pt(8.0).pb(4.0));
        }
        let key = row_key(panel, &row_data.id);
        let lit = s.filters.lit == Some(i);
        let id = row_data.id.clone();
        let lib_press = lib.clone();
        let mut r = row().key(key).role(if row_data.radio { "menuitemradio" } else { "menuitemcheckbox" })
            .label(row_data.label.as_str()).checked(row_data.checked)
            .h(popover::ROW_H).mx(popover::INSET).px(popover::ROW_PX).gap(10.0).items_center()
            .radius(popover::ROW_R).cursor(Cursor::Pointer)
            .fill(if lit { popover::hover_bg(t) } else { Color::TRANSPARENT })
            .hover_fill(popover::hover_bg(t)).transition(Transition::none())
            .on_press(move |s: &mut State, tx: &mut Tx| toggle_opt(s, tx, &lib_press, panel, &id))
            .child(control(ui, row_data.checked, row_data.radio))
            .child(text(row_data.label.as_str()).font(ROW_LABEL).color(t.text).grow(1.0).shrink().min_w(0.0).truncate());
        if !ui.reduced { r = r.hover_motion(POPOVER_HOVER, POPOVER_HOVER); }
        list = list.child(r);
    }
    if let Some(status) = data.status {
        list = list.child(text(status).key("filter/status").font(HINT_LABEL).color(t.text_secondary).px(12.0).py(8.0));
    }
    // A column viewport: Rune measures a vertical scroll range from a column child's own
    // height, not a row's, so the list scrolls by wheel/trackpad while the search field above
    // stays put.
    let list_scroll = col().key("filter/scroll").w_full().max_h(LIST_MAX_H).scroll(ScrollSpec::default()).child(list);
    body = body.child(list_scroll);
    // Keep only a quiet, right-aligned Clear for a group with a selection (no divider, no hint).
    if panel != Panel::Sort && group_active(&lf.filter, panel) {
        let lib_clear = lib.clone();
        body = body.child(
            row().w_full().justify_end().px(9.0).pt(1.0).pb(5.0)
                .child(row().key(format!("filter/cleargroup/{}", panel.id())).role("link")
                    .label(format!("Clear {}", panel.title())).focusable(true)
                    .px(8.0).py(3.0).radius(5.0).cursor(Cursor::Pointer)
                    .hover_fill(popover::hover_bg(t))
                    .on_press(move |s: &mut State, tx: &mut Tx| clear_panel(s, tx, &lib_clear, panel))
                    .child(text("Clear").font(TextStyle::new(11.5, 500.0)).color(t.text_secondary))),
        );
    }
    body
}

/// The popover layer (window scrim + anchored panel), mounted above the page like the menus.
pub fn overlay(s: &State, ui: &Ui) -> Vec<El> {
    let Some(panel) = s.filters.open else { return Vec::new() };
    let Some(lib) = crate::current_library(s) else { return Vec::new() };
    let lf = s.filters.for_lib(&lib.id);
    let t = &ui.t;
    let mut layer = Vec::with_capacity(2);
    layer.push(popover::scrim("filter/scrim", close));
    let mut surface = popover::surface::<State>(&ui.k, t, "filter/popover", panel.title(), panel.width())
        .preserve_focus_on_press(true)
        .focusable(true)
        .on_key(popover_key)
        .on_escape(close)
        .child(panel_body(s, ui, &lib, &lf, panel));
    if !panel.searchable() {
        let data = panel_data(s, &lib, &lf, panel);
        if let Some(key) = s.filters.lit.filter(|i| *i < data.rows.len()).map(|i| row_key(panel, &data.rows[i].id)) {
            surface = surface.active_descendant(key);
        }
    }
    let anchor = panel.anchor_key();
    let align = if panel == Panel::Sort { Align::End } else { Align::Start };
    let placed = if ui.reduced {
        surface.anchored_fit(anchor, Side::Bottom, align, 6.0).anchored_round()
    } else {
        popover::place(surface, &anchor, Side::Bottom, align, 6.0)
    };
    layer.push(placed);
    layer
}

/// Animation for grid cards entering/leaving a filter change. `None` (instant) under Reduce
/// Motion, which Rune also uses to jump layout travel instead of gliding.
pub fn poster_motion(ui: &Ui) -> Transition {
    if ui.reduced { Transition::none() }
    else { Transition::opacity().combined(Transition::scale(0.96)).springs(SpringPair::new(Spring::new(0.24, 0.08), Spring::new(0.18, 0.0))) }
}

pub fn grid_move_motion(ui: &Ui) -> Spring { if ui.reduced { Spring::NONE } else { GRID_MOVE } }


#[cfg(test)]
mod tests {
    use super::*;

    fn lf() -> LibraryFilters { LibraryFilters::default() }

    #[test]
    fn runtime_buckets_meet_at_the_edges() {
        assert!(LengthBucket::Short.matches(89 * 60 + 59));
        assert!(!LengthBucket::Short.matches(90 * 60));
        assert!(LengthBucket::Medium.matches(90 * 60));
        assert!(LengthBucket::Medium.matches(120 * 60));
        assert!(!LengthBucket::Medium.matches(120 * 60 + 1));
        assert!(LengthBucket::Long.matches(120 * 60 + 1));
        assert!(!LengthBucket::Short.matches(0));
    }

    #[test]
    fn genre_search_is_a_substring_not_a_subsequence() {
        assert!(matches_query("Horror", "hor"));
        assert!(matches_query("Horror", "ORR"));
        assert!(!matches_query("History", "hor"));
        assert!(!matches_query("Thriller", "hor"));
        assert!(matches_query("Science Fiction", ""));
    }

    #[test]
    fn summary_is_compact_for_single_pair_and_many() {
        assert_eq!(summary_list(&[], "Genre"), "Genre");
        assert_eq!(summary_list(&["Comedy".into()], "Genre"), "Comedy");
        assert_eq!(summary_list(&["Comedy".into(), "Horror".into()], "Genre"), "Comedy, Horror");
        assert_eq!(summary_list(&["Comedy".into(), "Drama".into(), "Horror".into()], "Genre"), "Comedy +2");
    }

    #[test]
    fn plan_maps_filters_to_query_params_and_client_predicates() {
        let mut f = FilterSet::default();
        f.genres.insert("Comedy".into());
        f.genres.insert("Horror".into());
        f.decades.insert(2020);
        f.decades.insert(1990);
        f.content_ratings.insert("R".into());
        f.min_score = Some(8);
        f.watched = Some(WatchedState::InProgress);
        f.favorites = true;
        f.studios.insert("A24".into());
        f.statuses.insert(SeriesStatus::Continuing);
        let plan = plan_for(&f, Sort { key: SortKey::Rating, dir: SortDir::Desc });
        assert_eq!(plan.params.genres, vec!["Comedy".to_string(), "Horror".to_string()]);
        assert_eq!(plan.params.years, vec![1990, 1991, 1992, 1993, 1994, 1995, 1996, 1997, 1998, 1999, 2020, 2021, 2022, 2023, 2024, 2025, 2026, 2027, 2028, 2029]);
        assert_eq!(plan.params.official_ratings, vec!["R".to_string()]);
        assert_eq!(plan.params.min_community_rating, Some(8));
        assert_eq!(plan.params.filters, vec!["IsResumable"]);
        assert_eq!(plan.params.is_favorite, Some(true));
        assert_eq!(plan.params.studios, vec!["A24".to_string()]);
        assert_eq!(plan.params.series_status, vec!["Continuing"]);
        assert_eq!(plan.params.sort_by, "CommunityRating");
        assert_eq!(plan.params.sort_order, "Descending");
        assert!(!plan.full_fetch);
    }

    #[test]
    fn quality_maps_to_server_params_until_hdr_needs_the_index() {
        let mut f = FilterSet::default();
        f.qualities.insert(Quality::FourK);
        let p = plan_for(&f, Sort::default());
        assert_eq!(p.params.is_4k, Some(true));
        assert!(p.client.qualities.is_empty());

        f.qualities.insert(Quality::Hd);
        let p = plan_for(&f, Sort::default());
        assert_eq!(p.params.is_hd, Some(true));
        assert_eq!(p.params.is_4k, None);
        assert!(p.client.qualities.is_empty());

        f.qualities.insert(Quality::Hdr);
        let p = plan_for(&f, Sort::default());
        assert_eq!(p.params.is_hd, None);
        assert_eq!(p.params.is_4k, None);
        assert_eq!(p.client.qualities, vec![Quality::FourK, Quality::Hd, Quality::Hdr]);
        assert!(p.full_fetch);
    }

    #[test]
    fn client_predicate_ors_lengths_and_qualities() {
        let mut f = FilterSet::default();
        f.lengths.insert(LengthBucket::Short);
        f.lengths.insert(LengthBucket::Long);
        f.qualities.insert(Quality::FourK);
        f.qualities.insert(Quality::Hdr);
        f.qualities.insert(Quality::Hd);
        let p = plan_for(&f, Sort::default());
        let hd_long = api::IndexRow { runtime: 150 * 60, height: 720, hdr: false, ..Default::default() };
        assert!(p.client.matches(Some(&hd_long)), "long HD matches both OR groups");
        let medium = api::IndexRow { runtime: 100 * 60, height: 720, hdr: false, ..Default::default() };
        assert!(!p.client.matches(Some(&medium)), "90-120 is in neither selected length bucket");
        let hdr = api::IndexRow { runtime: 70 * 60, height: 1080, hdr: true, ..Default::default() };
        assert!(p.client.matches(Some(&hdr)), "short HDR matches length and the quality OR");
        let sd_short = api::IndexRow { runtime: 70 * 60, height: 480, hdr: false, ..Default::default() };
        assert!(!p.client.matches(Some(&sd_short)), "short SD matches length but no quality");
        assert!(!p.client.matches(None));
    }

    #[test]
    fn watched_maps_to_jellyfin_params() {
        let mut f = FilterSet::default();
        f.watched = Some(WatchedState::Unwatched);
        assert_eq!(plan_for(&f, Sort::default()).params.filters, vec!["IsUnplayed"]);
        f.watched = Some(WatchedState::Watched);
        assert_eq!(plan_for(&f, Sort::default()).params.is_played, Some(true));
        f.watched = None;
        assert!(plan_for(&f, Sort::default()).params.filters.is_empty());
        assert_eq!(plan_for(&f, Sort::default()).params.is_played, None);
    }

    #[test]
    fn random_fetches_once_and_shuffles_stably() {
        let lf = LibraryFilters { filter: FilterSet::default(), sort: Sort { key: SortKey::Random, dir: SortDir::Asc } };
        let p = plan_for(&lf.filter, lf.sort);
        assert!(p.full_fetch && p.shuffle);
        assert_eq!(p.params.sort_by, "SortName");
        let mut a: Vec<Item> = (0..20).map(|i| Item { id: format!("{i}"), ..Default::default() }).collect();
        let mut b = a.clone();
        shuffle_deterministic(&mut a, "key");
        shuffle_deterministic(&mut b, "key");
        assert_eq!(a.iter().map(|i| &i.id).collect::<Vec<_>>(), b.iter().map(|i| &i.id).collect::<Vec<_>>());
        let mut original: Vec<Item> = (0..20).map(|i| Item { id: format!("{i}"), ..Default::default() }).collect();
        original.sort_by_key(|i| i.id.clone());
        let same = original.iter().zip(a.iter()).all(|(x, y)| x.id == y.id);
        assert!(!same, "shuffle should actually move items");
    }

    #[test]
    fn panel_summaries_are_compact_and_rated_ones_sort_sensibly() {
        let mut f = FilterSet::default();
        f.genres.insert("Comedy".into());
        f.genres.insert("Horror".into());
        let lf = LibraryFilters { filter: f.clone(), sort: Sort::default() };
        assert_eq!(panel_summary(Panel::Genre, &lf).0, "Comedy, Horror");
        f.genres.insert("Drama".into());
        let lf = LibraryFilters { filter: f, sort: Sort::default() };
        assert_eq!(panel_summary(Panel::Genre, &lf).0, "Comedy +2");
        let mut r = FilterSet::default();
        r.content_ratings.insert("R".into());
        r.content_ratings.insert("G".into());
        r.content_ratings.insert("PG-13".into());
        assert_eq!(sorted_ratings(r.content_ratings.iter()), vec!["G".to_string(), "PG-13".to_string(), "R".to_string()]);
        r.min_score = Some(8);
        let lf = LibraryFilters { filter: r, sort: Sort::default() };
        let (label, active, full) = panel_summary(Panel::Rating, &lf);
        assert!(active);
        assert_eq!(label, "8+ · G +2");
        assert_eq!(full, "8+, G, PG-13, R");
    }

    #[test]
    fn refresh_drops_removed_tail_items_instead_of_resurrecting_them() {
        let mk = |id: &str, favorite: bool| Item { id: id.into(), favorite, ..Default::default() };
        // Old Favorites grid had 4 items [a, b, c, d] (d was the removed favourite and sat at the
        // tail). The fresh server answer has 3 items [a, b, c].
        let old = vec![mk("a", true), mk("b", true), mk("c", true), mk("d", true)];
        let loaded = Loaded { items: vec![mk("a", true), mk("b", true), mk("c", true)], total: 3, full: false };
        let p = prepare_loaded(loaded, old.len(), 100);
        assert_eq!(p.grid_items.iter().map(|i| i.id.as_str()).collect::<Vec<_>>(), vec!["a", "b", "c"]);
        assert_eq!(p.total, 3);
        assert!(p.complete);
        // Same when the fresh answer is shorter than the old grid for a full/client query.
        let loaded = Loaded { items: vec![mk("a", true), mk("b", true), mk("c", true)], total: 3, full: true };
        let p = prepare_loaded(loaded, old.len(), 100);
        assert_eq!(p.grid_items.iter().map(|i| i.id.as_str()).collect::<Vec<_>>(), vec!["a", "b", "c"]);
        assert_eq!(p.total, 3);
    }

    #[test]
    fn sort_defaults_to_title_ascending_and_labels_direction() {
        assert!(Sort::default().is_default());
        assert_eq!(Sort::default().summary(), "Sort: Title");
        let desc = Sort { key: SortKey::Rating, dir: SortDir::Desc };
        assert_eq!(desc.summary(), "Sort: Rating ↓");
        assert_eq!(Sort { key: SortKey::Random, ..Default::default() }.summary(), "Sort: Random");
        assert_eq!(SortKey::from_id("release-date"), Some(SortKey::ReleaseDate));
        assert_eq!(SortDir::from_id("desc"), Some(SortDir::Desc));
    }
}
