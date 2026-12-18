//! Multi-selection for item grids and lists, its selection bar and context menus, and the bulk
//! actions behind them.
//!
//! Selection is scoped to the page/list it started on (Home, a library grid, a season's episode
//! list, a detail page's recommendations, or the search results). ⌘-click toggles, Shift-click
//! selects a range, ⌘A selects everything in the current list and Escape clears it. An explicit
//! Select mode (the Select button, a touch long-press, or the iOS bar) turns a plain tap/click into
//! a toggle. Right-clicking a selection opens the same in-app popover menu as a single card, with
//! rows built for the whole selection.
//!
//! Bulk writes are optimistic: the UI changes at once, requests run with bounded concurrency, and
//! failed items are rolled back (or refetched) with a short partial-failure notice.

use crate::api::{self, Episode, Info, Item, Session};
use crate::card_menu::{self, Marks, Place, Target};
use crate::icons;
use crate::popover;
use crate::view::Ui;
use crate::{Load, State, Tab};
use rune::{Color, El, Spring, SpringPair, Transition, Tx, Vec2, col, el, row, text};
use rune_kit_core::glyphs::{CIRCLE_CHECK, CLOCK, EYE_OFF, INFO, MINUS};
use rune_kit_core::{Button, ButtonVariant};
use serde_json::{Value, json};
use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};

/// Set from the view each frame so selection colour crossfades respect Reduce Motion.
static REDUCED_MOTION: AtomicBool = AtomicBool::new(false);

pub fn note_reduced_motion(reduced: bool) { REDUCED_MOTION.store(reduced, Ordering::Relaxed); }

fn color_spring() -> Spring {
    if REDUCED_MOTION.load(Ordering::Relaxed) { Spring::NONE } else { Spring::new(0.16, 0.0) }
}

/// An animated selection commit: a short, no-bounce colour crossfade (instant with Reduce Motion).
pub fn animate_selection(tx: &mut Tx) {
    tx.animated();
    tx.color_motion(color_spring());
}

pub const HOME_SCOPE: &str = "home";
pub const SEARCH_SCOPE: &str = "search";

pub fn grid_scope(lib: &str) -> String { format!("grid::{lib}") }
pub fn episodes_scope(series: &str, season: &str) -> String { format!("episodes::{series}::{season}") }
pub fn similar_scope(id: &str) -> String { format!("similar::{id}") }

/// What a modifier-click does.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Modifier { Toggle, Range }

/// The selection state for the current page.
pub struct Selection {
    pub scope: String,
    /// Explicit Select mode (touch / the Select button): plain clicks toggle instead of opening.
    pub mode: bool,
    pub ids: Vec<String>,
    pub anchor: Option<String>,
    pub dialogs: Dialogs,
}

impl Default for Selection {
    fn default() -> Self {
        Selection { scope: String::new(), mode: false, ids: Vec::new(), anchor: None, dialogs: Dialogs::default() }
    }
}

impl Selection {
    /// Whether anything is selected.
    pub fn active(&self) -> bool { !self.ids.is_empty() }
    pub fn count(&self) -> usize { self.ids.len() }
    pub fn has(&self, id: &str) -> bool { self.ids.iter().any(|x| x == id) }
    pub fn in_scope(&self, scope: &str, id: &str) -> bool { self.scope == scope && self.has(id) }
    /// Selected cards draw the accent ring and check; unselected cards keep their normal look.
    pub fn shows_affordance(&self, scope: &str, id: &str) -> bool { self.in_scope(scope, id) }
    pub fn dialogs_open(&self) -> bool { self.dialogs.any() }
}

/// Open dialogs owned by selection/metadata actions.
pub struct Dialogs {
    pub delete: Option<DeleteConfirm>,
    pub edit: Option<EditMeta>,
    pub identify: Option<Identify>,
}

impl Default for Dialogs {
    fn default() -> Self { Dialogs { delete: None, edit: None, identify: None } }
}

impl Dialogs {
    fn any(&self) -> bool { self.delete.is_some() || self.edit.is_some() || self.identify.is_some() }
}

pub struct DeleteConfirm { pub targets: Vec<Target> }

pub struct EditMeta {
    pub id: String,
    pub display: String,
    pub name: rune::TextEdit,
    pub overview: rune::TextEdit,
    pub year: rune::TextEdit,
    /// The values last populated (from the card/cache or the fresh DTO). A field whose live
    /// text still equals its seed has not been touched by the user and may be revalidated.
    pub name_seed: String,
    pub overview_seed: String,
    pub year_seed: String,
    pub name_known: bool,
    pub overview_known: bool,
    pub year_known: bool,
    /// The full item DTO has arrived from the network this session (ready to POST).
    pub fresh: bool,
    pub busy: bool,
    pub save_waiting: bool,
    pub error: Option<String>,
}

pub struct RemoteMatch { pub value: Value, pub name: String, pub detail: String, pub overview: String }

pub struct Identify {
    pub id: String,
    pub kind: String,
    pub display: String,
    pub name: rune::TextEdit,
    pub results: Option<Result<Vec<RemoteMatch>, String>>,
    pub busy: bool,
    pub error: Option<String>,
}

// ── Scope order and targets ──────────────────────────────────────────────────────────

/// The item ids in `scope`, in the order they are shown.
pub fn order(s: &State, scope: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut push = |id: &str| if !out.iter().any(|x: &String| x == id) { out.push(id.to_string()); };
    if scope == HOME_SCOPE {
        if let Some(Load::Ready(rows)) = &s.home {
            for row in rows { for it in row.items() { push(&it.id); } }
        }
    } else if scope == SEARCH_SCOPE {
        for it in search_items(s) { push(&it.id); }
    } else if let Some(lib) = scope.strip_prefix("grid::") {
        if let Some(Load::Ready(g)) = s.grids.get(lib) { for it in &g.items { push(&it.id); } }
    } else if let Some(rest) = scope.strip_prefix("episodes::") {
        if let Some((series, season)) = rest.split_once("::") {
            for id in episode_ids(s, series, season) { push(&id); }
        }
    } else if let Some(id) = scope.strip_prefix("similar::") {
        if let Some(d) = s.item_page(id)
            && let Load::Ready(list) = &d.similar
        {
            for it in list { push(&it.id); }
        }
    }
    out
}

fn episode_list(s: &State, series: &str, season: &str) -> Option<Vec<Episode>> {
    if let Some(d) = s.item_page(series)
        && let Some(Load::Ready(eps)) = d.episodes.get(season)
    {
        return Some(eps.clone());
    }
    s.episodes.get(season).cloned()
}

fn episode_ids(s: &State, series: &str, season: &str) -> Vec<String> {
    episode_list(s, series, season).map(|eps| eps.into_iter().map(|e| e.id).collect()).unwrap_or_default()
}

fn push_unique(out: &mut Vec<Item>, it: Item) {
    if !out.iter().any(|x| x.id == it.id) { out.push(it); }
}

fn search_items(s: &State) -> Vec<Item> {
    let mut out: Vec<Item> = Vec::new();
    let rows = if s.palette.is_some() { crate::palette_results(s) } else { crate::nav_results(s) };
    for p in rows {
        if let crate::Pick::Item(it) = p.pick { push_unique(&mut out, it); }
    }
    if out.is_empty() {
        // Between a query change and its answer, fall back to the last hits and the local index.
        let hits = if let Some(p) = &s.palette { &p.search.hits } else { &s.nav_search.search.hits };
        if let Some(Ok(list)) = hits { for it in list { push_unique(&mut out, it.clone()); } }
    }
    out
}

fn find_item(s: &State, scope: &str, id: &str) -> Option<Item> {
    if scope == HOME_SCOPE {
        if let Some(Load::Ready(rows)) = &s.home {
            for row in rows { if let Some(it) = row.items().iter().find(|i| i.id == id) { return Some(it.clone()); } }
        }
    } else if let Some(lib) = scope.strip_prefix("grid::") {
        if let Some(Load::Ready(g)) = s.grids.get(lib) && let Some(it) = g.items.iter().find(|i| i.id == id) { return Some(it.clone()); }
    } else if let Some(sim) = scope.strip_prefix("similar::") {
        if let Some(d) = s.item_page(sim)
            && let Load::Ready(list) = &d.similar && let Some(it) = list.iter().find(|i| i.id == id) { return Some(it.clone()); }
    }
    None
}

pub fn target_for(s: &State, scope: &str, id: &str) -> Option<Target> {
    if let Some(rest) = scope.strip_prefix("episodes::")
        && let Some((series, season)) = rest.split_once("::")
    {
        let info = match s.item_page(series).map(|d| &d.info) {
            Some(Load::Ready(i)) => Some(i.clone()),
            _ => s.infos.get(series).cloned(),
        }?;
        let e = episode_list(s, series, season)?.into_iter().find(|e| e.id == id)?;
        return Some(Target::episode(&e, &info, Some(season.to_string())));
    }
    if scope == SEARCH_SCOPE {
        if let Some(it) = search_items(s).into_iter().find(|i| i.id == id) { return Some(Target::item(&it)); }
        if let Some(it) = s.nav_search.search.hits.as_ref().and_then(|h| h.as_ref().ok()).and_then(|l| l.iter().find(|i| i.id == id)) { return Some(Target::item(it)); }
        if let Some(it) = s.index.iter().find(|i| i.id == id) { return Some(Target::item(it)); }
        return None;
    }
    find_item(s, scope, id).map(|it| Target::item(&it))
}

/// The selected targets in display order (stale ids that vanished are skipped).
pub fn targets(s: &State) -> Vec<Target> {
    let scope = s.selection.scope.as_str();
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for id in order(s, scope) {
        if s.selection.has(&id) && seen.insert(id.clone())
            && let Some(t) = target_for(s, scope, &id) { out.push(t); }
    }
    for id in &s.selection.ids {
        if seen.insert(id.clone()) && let Some(t) = target_for(s, scope, id) { out.push(t); }
    }
    out
}

fn place_for_selection(s: &State, fallback: Place) -> Place {
    let scope = s.selection.scope.as_str();
    if scope.starts_with("episodes::") { return Place::Episode; }
    if fallback == Place::Episode { return Place::Episode; }
    if scope == HOME_SCOPE {
        if let Some(Load::Ready(rows)) = &s.home {
            let in_cw = |id: &str| rows.iter().any(|row| row.title() == card_menu::CONTINUE_WATCHING && row.items().iter().any(|i| i.id == id));
            if !s.selection.ids.is_empty() && s.selection.ids.iter().all(|id| in_cw(id)) { return Place::Card(true); }
        }
    }
    Place::Card(false)
}

// ── Click and selection-mode handling ───────────────────────────────────────────────

fn reset_selection(s: &mut State) {
    s.selection.scope.clear();
    s.selection.mode = false;
    s.selection.ids.clear();
    s.selection.anchor = None;
}

/// Clears only the selection (closing no dialogs); used by the iOS bar's Done button.
#[cfg_attr(not(target_os = "ios"), allow(dead_code))]
pub fn clear_selection(s: &mut State) { reset_selection(s); }

/// Clears selection and any selection-owned dialogs (navigation, sign-out, page changes).
pub fn clear(s: &mut State) {
    reset_selection(s);
    s.selection.dialogs = Dialogs::default();
}

fn ensure_scope(s: &mut State, scope: &str) {
    if s.selection.scope != scope {
        s.selection.scope = scope.to_string();
        s.selection.ids.clear();
        s.selection.anchor = None;
    }
}

fn toggle_id(s: &mut State, id: &str) {
    if s.selection.has(id) {
        s.selection.ids.retain(|x| x != id);
    } else {
        s.selection.ids.push(id.to_string());
    }
    s.selection.anchor = Some(id.to_string());
}

fn range_select(s: &mut State, scope: &str, id: &str) {
    let ord = order(s, scope);
    let anchor = s.selection.anchor.clone().filter(|a| ord.iter().any(|x| x == a));
    let Some(clicked) = ord.iter().position(|x| x == id) else {
        toggle_id(s, id);
        return;
    };
    let (from, had_anchor) = match anchor.as_ref().and_then(|a| ord.iter().position(|x| x == a)) {
        Some(i) => (i, true),
        None => (clicked, false),
    };
    let (lo, hi) = if from <= clicked { (from, clicked) } else { (clicked, from) };
    s.selection.ids = ord[lo..=hi].to_vec();
    if !had_anchor { s.selection.anchor = Some(id.to_string()); }
}

/// A plain card/list click: Finder-style, it clears any selection and lets the normal click
/// action (open the card, play the episode) proceed.
pub fn click_plain(s: &mut State, _scope: &str, _id: &str, tx: &mut Tx) -> bool {
    if s.selection.active() {
        reset_selection(s);
        animate_selection(tx);
    }
    false
}

/// A ⌘-click (toggle) or Shift-click (range). Enters modifier selection without Select mode.
pub fn click_modified(s: &mut State, scope: &str, id: &str, modifier: Modifier, tx: &mut Tx) {
    ensure_scope(s, scope);
    match modifier {
        Modifier::Toggle => toggle_id(s, id),
        Modifier::Range => range_select(s, scope, id),
    }
    animate_selection(tx);
}

/// A touch long-press: begins Select mode with this item selected (iOS shell).
#[cfg_attr(not(target_os = "ios"), allow(dead_code))]
pub fn long_press(s: &mut State, scope: &str, id: &str, tx: &mut Tx) {
    if s.selection.scope != scope { reset_selection(s); s.selection.scope = scope.to_string(); }
    s.selection.mode = true;
    if !s.selection.has(id) { s.selection.ids.push(id.to_string()); }
    s.selection.anchor = Some(id.to_string());
    animate_selection(tx);
}

/// Toggles selection mode for the iOS Select/Done button.
#[cfg_attr(not(target_os = "ios"), allow(dead_code))]
pub fn toggle_select_mode(s: &mut State, scope: &str, tx: &mut Tx) {
    if s.selection.mode && s.selection.scope == scope {
        reset_selection(s);
    } else {
        reset_selection(s);
        s.selection.scope = scope.to_string();
        s.selection.mode = true;
    }
    animate_selection(tx);
}

fn default_scope(s: &State) -> Option<String> {
    if s.palette.is_some() || s.nav_search.open { return Some(SEARCH_SCOPE.to_string()); }
    if s.has_overlay() {
        if let Some(d) = s.top_item() {
            if let Load::Ready(info) = &d.info && info.kind == "Series" {
                return d.season.as_ref().map(|season| episodes_scope(&d.id, season));
            }
        }
        return None;
    }
    match s.tab {
        Tab::Home => Some(HOME_SCOPE.to_string()),
        Tab::Movies | Tab::Shows => crate::current_library(s).map(|l| grid_scope(&l.id)),
        Tab::Downloads => None,
    }
}

/// ⌘A: selects every item in the current list (or the existing selection's scope).
pub fn select_all_current(s: &mut State, tx: &mut Tx) -> bool {
    let scope = if s.selection.active() && !s.selection.scope.is_empty() {
        s.selection.scope.clone()
    } else if let Some(scope) = default_scope(s) {
        scope
    } else { return false; };
    let ord = order(s, &scope);
    if ord.is_empty() { return false; }
    if s.selection.scope != scope { reset_selection(s); s.selection.scope = scope.clone(); }
    s.selection.ids = ord.clone();
    s.selection.anchor = ord.first().cloned();
    animate_selection(tx);
    true
}

// ── Context menus ───────────────────────────────────────────────────────────────────

/// A right-click on a card/episode row: on a selection it opens the bulk menu; otherwise the
/// existing single-card menu (extended with the shared actions). Finder-style: right-clicking a
/// selected item opens the bulk menu for the whole selection; right-clicking an unselected item
/// first replaces the selection with just that item, then shows its single-item menu.
pub fn card_secondary(s: &mut State, target: Target, place: Place, scope: &str, press: rune::PointerPress, tx: &mut Tx) {
    let selected = s.selection.scope == scope && s.selection.has(&target.id);
    if s.selection.active() && selected {
        let ts = targets(s);
        if !ts.is_empty() {
            if ts.len() == 1 { prefetch_item(s, &ts[0].id); }
            let rows = menu_rows(s, &ts, place_for_selection(s, place));
            if !rows.is_empty() {
                let menu = popover::Menu::new("Selection", 190.0, popover::Anchor::Point(Vec2::new(press.x, press.y)), rows)
                    .instant().header(count_label(ts.len()));
                crate::menu::open(s, menu, crate::menu::Action::Selection(ts), tx);
            }
        }
        return;
    }
    // Plain right-click on an unselected item never touches the existing selection. Remember
    // which card was targeted so it can draw its neutral outline while the menu is open.
    let target_id = target.id.clone();
    crate::card_menu::open(s, target, place, press, tx);
    if s.menu.as_ref().is_some_and(|m| matches!(&m.action, crate::menu::Action::Card(t) if t.id == target_id))
        && let Some(open) = s.menu.as_mut()
    {
        open.target_card = Some((scope.to_string(), target_id));
    }
}

/// Whether the single-card menu is open on this exact card instance (an unselected card shows
/// the neutral target outline).
pub fn menu_targets_card(s: &State, scope: &str, id: &str) -> bool {
    s.menu.as_ref().and_then(|m| m.target_card.as_ref())
        .is_some_and(|(s_scope, s_id)| s_scope == scope && s_id == id)
}

fn count_label(n: usize) -> String { if n == 1 { "1 item".to_string() } else { format!("{n} items") } }

/// Opens the selection menu at a window point with no animation, for headless scenes.
pub fn open_headless(s: &mut State, at: Vec2) {
    let ts = targets(s);
    if ts.is_empty() { return; }
    let rows = menu_rows(s, &ts, place_for_selection(s, Place::Card(false)));
    if rows.is_empty() { return; }
    let menu = popover::Menu::new("Selection", 190.0, popover::Anchor::Point(at), rows).instant().header(count_label(ts.len()));
    s.menu = Some(crate::menu::Open { menu, action: crate::menu::Action::Selection(ts), target_card: None });
}

pub fn identifiable(kind: &str) -> bool {
    matches!(kind, "Movie" | "Series" | "BoxSet" | "MusicVideo")
}

fn push_group(out: &mut Vec<popover::Item>, group: &mut usize, items: Vec<popover::Item>) {
    if items.is_empty() { return; }
    let g = *group;
    out.extend(items.into_iter().map(|r| r.group(g)));
    *group += 1;
}

fn push_extra(out: &mut Vec<popover::Item>, extra: Vec<popover::Item>, group: &mut usize) {
    if extra.is_empty() { return; }
    let mut prev = extra.first().map(|r| r.group);
    for (i, r) in extra.into_iter().enumerate() {
        if i > 0 && Some(r.group) != prev { *group += 1; }
        prev = Some(r.group);
        out.push(r.group(*group));
    }
    *group += 1;
}

/// The menu rows for acting on one or many selected targets.
pub fn menu_rows(s: &State, targets: &[Target], place: Place) -> Vec<popover::Item> {
    let n = targets.len();
    let single = n == 1;
    let playable: Vec<&Target> = targets.iter().filter(|t| card_menu::playable(&t.kind)).collect();
    let all_played = !targets.is_empty() && targets.iter().all(|t| t.played);
    let all_fav = !targets.is_empty() && targets.iter().all(|t| t.favorite);
    let mut out = Vec::new();
    let mut group = 0;

    // Play / Shuffle / queue
    let mut play = Vec::new();
    if !playable.is_empty() {
        if single {
            let t = &targets[0];
            let resume = if t.played { 0.0 } else { t.position };
            if resume > 0.0 {
                play.push(popover::Item::new("play", format!("Resume from {}", crate::playback::clock(resume))).glyph(&CLOCK));
                play.push(popover::Item::new("restart", "Play from beginning").glyph(&icons::REFRESH));
            } else {
                play.push(popover::Item::new("play", "Play").glyph(&icons::PLAY));
            }
        } else {
            play.push(popover::Item::new("play", format!("Play {} items", playable.len())).glyph(&icons::PLAY));
            play.push(popover::Item::new("shuffle", "Shuffle").glyph(&icons::SHUFFLE));
        }
        if crate::playback::has_queue(s) {
            play.push(popover::Item::new("play-next", "Play next").glyph(&icons::PLAY_NEXT));
            play.push(popover::Item::new("add-queue", "Add to queue").glyph(&icons::LIST_PLUS));
        }
    }
    push_group(&mut out, &mut group, play);

    // Go to show / season / details
    let mut go = Vec::new();
    if place != Place::Episode && let Some(first) = targets.first() && let Some(it) = first.item_ref() {
        if it.kind == "Episode" {
            let series = it.series_id.clone();
            let same_series = targets.iter().all(|t| t.item_ref().and_then(|i| i.series_id.as_ref()) == series.as_ref());
            if same_series && let Some(sid) = &series {
                let _ = sid;
                go.push(popover::Item::new("show", "Go to show").glyph(&icons::TV));
                let season_id = it.season_id.clone();
                if season_id.is_some() && targets.iter().all(|t| t.item_ref().and_then(|i| i.season_id.as_ref()) == season_id.as_ref()) {
                    let name = it.season_name.clone().unwrap_or_else(|| "season".into());
                    go.push(popover::Item::new("season", format!("Go to {name}")).glyph(&icons::FILM));
                }
            }
        } else if single && matches!(it.kind.as_str(), "Movie" | "Series") {
            go.push(popover::Item::new("details", "Go to details").glyph(&INFO));
        }
    }
    push_group(&mut out, &mut group, go);

    // Watched, Favorite
    let mut marks = vec![
        if all_played { popover::Item::new("unwatched", "Mark as unwatched").glyph(&EYE_OFF) }
        else { popover::Item::new("watched", "Mark as watched").glyph(&CIRCLE_CHECK) },
        if all_fav { popover::Item::new("unfavorite", "Remove from favorites").glyph(&icons::STAR) }
        else { popover::Item::new("favorite", "Add to favorites").glyph(&icons::STAR_FILLED) },
    ];
    if place == Place::Card(true) || (place == Place::Detail && playable.iter().any(|t| card_menu::playable(&t.kind))) {
        marks.push(popover::Item::new("remove-resume", if place == Place::Detail { "Reset progress" } else { "Remove from Continue Watching" }).glyph(&MINUS));
    }
    push_group(&mut out, &mut group, marks);

    // Provider rows (collections/playlists) sit above Download.
    push_extra(&mut out, crate::item_actions::rows(s, targets), &mut group);

    // Downloads (desktop only)
    #[cfg(not(any(target_arch = "wasm32", target_os = "ios")))]
    {
        let mut dl = Vec::new();
        let missing = playable.iter().filter(|t| s.dl.get(&t.id).is_none()).count();
        let existing = targets.iter().filter(|t| s.dl.get(&t.id).is_some()).count();
        if missing > 0 {
            dl.push(popover::Item::new("download", if missing == 1 { "Download".to_string() } else { format!("Download {missing} items") }).glyph(&icons::DOWNLOAD));
        }
        if existing > 0 {
            dl.push(popover::Item::new("remove-download", if existing == 1 { "Remove download…".to_string() } else { format!("Remove {existing} downloads…") }).glyph(&icons::TRASH).danger());
        }
        push_group(&mut out, &mut group, dl);
    }

    // TODO: re-add Copy link when deep linking exists.

    // Server admin metadata actions are gated behind the Server administration lab and admin
    // identity (the same check as the Server > Admin pages).
    if crate::admin::is_allowed(s) {
        let mut admin = vec![
            popover::Item::new("refresh-metadata", if single { "Refresh metadata".to_string() } else { format!("Refresh metadata for {n} items") }).glyph(&icons::REFRESH),
        ];
        if single {
            let t = &targets[0];
            if identifiable(&t.kind) { admin.push(popover::Item::new("identify", "Identify…").glyph(&icons::SEARCH)); }
            admin.push(popover::Item::new("edit-metadata", "Edit metadata…").glyph(&icons::PENCIL));
        }
        push_group(&mut out, &mut group, admin);
    }
    // Delete is ungated by lab/role as before the selection feature; the server's CanDelete and
    // the confirmation dialog guard it.
    if !targets.is_empty() && targets.iter().all(|t| t.can_delete) {
        push_group(&mut out, &mut group, vec![
            popover::Item::new("delete", if single { "Delete from server…".to_string() } else { format!("Delete {n} items from server…") }).glyph(&icons::TRASH).danger(),
        ]);
    }
    out
}

/// Menu rows for the current selection, choosing the place from its scope (iOS sheet helper).
#[cfg_attr(not(target_os = "ios"), allow(dead_code))]
pub fn menu_rows_for_selection(s: &State, targets: &[Target]) -> Vec<popover::Item> {
    menu_rows(s, targets, place_for_selection(s, Place::Card(false)))
}

// ── Picking an action ───────────────────────────────────────────────────────────────

/// Runs a picked menu/bar action for `targets`. Returns `true` when handled.
pub fn pick(s: &mut State, targets: &[Target], id: &str, tx: &mut Tx) -> bool {
    if targets.is_empty() { return false; }
    tx.animated();
    match id {
        "play" => { play_targets(s, targets, false, false); true }
        "restart" | "play-restart" => { play_targets(s, targets, false, true); true }
        "shuffle" => { play_targets(s, targets, true, false); true }
        "play-next" => { queue_targets(s, targets, true); true }
        "add-queue" => { queue_targets(s, targets, false); true }
        "watched" | "unwatched" => { mark_played(s, targets, id == "watched"); true }
        "favorite" | "unfavorite" => { mark_favorite(s, targets, id == "favorite"); true }
        "remove-resume" => { reset_resume(s, targets); true }
        "show" | "season" | "details" => { go_to(s, targets, id, tx); true }
        "download" => { download_targets(s, targets); true }
        "remove-download" | "delete-download" => { remove_downloads(s, targets); true }
        "refresh-metadata" => { refresh_metadata(s, targets); true }
        "edit-metadata" => { open_edit(s, targets); true }
        "identify" => { open_identify(s, targets); true }
        "delete" => { open_delete(s, targets); true }
        _ => crate::item_actions::pick(s, targets, id, tx),
    }
}

fn play_entry(t: &Target, restart: bool) -> Option<crate::playback::PlayEntry> {
    if !card_menu::playable(&t.kind) { return None; }
    let resume = if restart || t.played { 0.0 } else { t.position };
    let (queue_title, parent, subtitle) = if t.kind == "Episode" {
        (t.sub.clone(), Some(t.title.clone()), Some(t.sub.clone()))
    } else {
        (t.title.clone(), Some(t.title.clone()), Some(t.sub.clone()))
    };
    Some(crate::playback::PlayEntry {
        id: t.id.clone(), title: t.title.clone(), subtitle: t.sub.clone(), resume,
        queue: crate::player_api::QueueEp {
            id: t.id.clone(), season: None, number: None, title: queue_title,
            still: t.image(), played: t.played, progress: t.progress(), resume: t.position,
            runtime: 0.0, parent, subtitle,
        },
    })
}

fn play_targets(s: &mut State, targets: &[Target], shuffle: bool, restart: bool) {
    let entries: Vec<crate::playback::PlayEntry> = targets.iter().filter_map(|t| play_entry(t, restart)).collect();
    if entries.is_empty() { return; }
    crate::playback::play_many(s, entries, shuffle);
    reset_selection(s);
}

fn queue_targets(s: &mut State, targets: &[Target], play_next: bool) {
    let entries: Vec<crate::player_api::QueueEp> = targets.iter().filter_map(|t| play_entry(t, false)).map(|e| e.queue).collect();
    if entries.is_empty() { return; }
    let n = entries.len();
    if crate::playback::queue_add(s, entries, play_next) {
        crate::toast::action(s, match (play_next, n) {
            (true, 1) => "Playing next".to_string(),
            (true, _) => format!("Playing {n} items next"),
            (false, 1) => "Added to queue".to_string(),
            (false, _) => format!("Added {n} items to the queue"),
        });
    }
}

fn go_to(s: &mut State, targets: &[Target], id: &str, tx: &mut Tx) {
    let Some(first) = targets.first() else { return };
    let Some(it) = first.item_ref() else { return };
    match id {
        "show" => {
            let series = Item {
                id: it.series_id.clone().unwrap_or_default(), kind: "Series".into(), title: it.title.clone(),
                image: it.image.clone(), backdrop: it.backdrop.clone(), logo: it.logo.clone(), ..Default::default()
            };
            crate::open_item(s, &series, Some(tx));
        }
        "season" | "details" => crate::open_item(s, it, Some(tx)),
        _ => {}
    }
}


// ── Optimistic bulk actions with rollback ───────────────────────────────────────────

fn spawn_bulk<T, R>(
    s: &mut State,
    items: Vec<T>,
    limit: usize,
    work: impl Fn(&Session, &T) -> Result<R, String> + Send + Sync + 'static,
    done: impl FnOnce(&mut State, Vec<(T, Result<R, String>)>) + Send + 'static,
) where
    T: Send + 'static,
    R: Send + 'static,
{
    let Some(session) = s.session.clone() else { return; };
    if items.is_empty() { return; }
    s.run(move || -> Result<Vec<(T, Result<R, String>)>, String> {
        Ok(map_concurrent(&session, items, &work, limit))
    }, move |s, r| {
        if let Ok(results) = r { done(s, results); }
    });
}

#[cfg(not(target_arch = "wasm32"))]
fn map_concurrent<T, R, F>(session: &Session, items: Vec<T>, work: &F, limit: usize) -> Vec<(T, Result<R, String>)>
where
    T: Send,
    R: Send,
    F: Fn(&Session, &T) -> Result<R, String> + Sync,
{
    let total = items.len();
    if total == 0 { return Vec::new(); }
    let workers = limit.clamp(1, total);
    if workers == 1 {
        return items.into_iter().map(|t| { let r = work(session, &t); (t, r) }).collect();
    }
    use std::collections::VecDeque;
    use std::sync::Mutex;
    let queue = Mutex::new(items.into_iter().enumerate().collect::<VecDeque<_>>());
    let results = Mutex::new(Vec::with_capacity(total));
    std::thread::scope(|scope| {
        for _ in 0..workers {
            scope.spawn(|| loop {
                let next = queue.lock().ok().and_then(|mut q| q.pop_front());
                let Some((i, item)) = next else { break; };
                let r = work(session, &item);
                if let Ok(mut out) = results.lock() { out.push((i, item, r)); }
            });
        }
    });
    let mut out = results.into_inner().unwrap_or_default();
    out.sort_by_key(|(i, _, _)| *i);
    out.into_iter().map(|(_, item, r)| (item, r)).collect()
}

#[cfg(target_arch = "wasm32")]
fn map_concurrent<T, R, F>(session: &Session, items: Vec<T>, work: &F, _limit: usize) -> Vec<(T, Result<R, String>)>
where
    T: Send,
    R: Send,
    F: Fn(&Session, &T) -> Result<R, String>,
{
    items.into_iter().map(|t| { let r = work(session, &t); (t, r) }).collect()
}

fn bulk_result(s: &mut State, done: usize, total: usize, all_ok: String, partial: String, all_fail: String) {
    if done >= total {
        crate::toast::action(s, all_ok);
    } else if done == 0 {
        crate::toast::action_failed(s, all_fail);
    } else {
        crate::toast::action_failed(s, partial);
    }
}

fn mark_played(s: &mut State, targets: &[Target], played: bool) {
    let ids: Vec<String> = targets.iter().map(|t| t.id.clone()).collect();
    if ids.is_empty() { return; }
    let olds: Vec<(String, Option<Marks>)> = ids.iter().map(|id| (id.clone(), card_menu::marks_of(s, id))).collect();
    for id in &ids {
        card_menu::patch(s, id, |p| { p.played = played; p.position = 0.0; p.progress = None; });
        if played { card_menu::drop_from_resume(s, id); }
    }
    let n = ids.len();
    let method = if played { "POST" } else { "DELETE" };
    spawn_bulk(s, ids, 4,
        move |session, id| api::send(session, method, &format!("/UserPlayedItems/{id}"), None),
        move |s, results| {
            let mut failed = 0usize;
            for (id, r) in &results {
                if let Err(e) = r {
                    failed += 1;
                    eprintln!("splice: mark played {id}: {e}");
                    if let Some(old) = olds.iter().find(|(x, _)| x == id).and_then(|(_, m)| *m) {
                        card_menu::apply_marks(s, id, old);
                    }
                }
            }
            let done = n - failed;
            let (ok, partial, all_fail) = if played {
                (if n == 1 { "Marked as watched".to_string() } else { format!("Marked {n} as watched") },
                 format!("Marked {done} of {n} as watched; {failed} failed"),
                 if n == 1 { "Couldn't mark it as watched".to_string() } else { format!("Couldn't mark {n} as watched") })
            } else {
                (if n == 1 { "Marked as unwatched".to_string() } else { format!("Marked {n} as unwatched") },
                 format!("Marked {done} of {n} as unwatched; {failed} failed"),
                 if n == 1 { "Couldn't mark it as unwatched".to_string() } else { format!("Couldn't mark {n} as unwatched") })
            };
            bulk_result(s, done, n, ok, partial, all_fail);
            card_menu::refresh_after_write(s);
        });
}

fn mark_favorite(s: &mut State, targets: &[Target], fav: bool) {
    let ids: Vec<String> = targets.iter().map(|t| t.id.clone()).collect();
    if ids.is_empty() { return; }
    let olds: Vec<(String, Option<Marks>)> = ids.iter().map(|id| (id.clone(), card_menu::marks_of(s, id))).collect();
    for id in &ids { card_menu::patch(s, id, |p| p.favorite = fav); }
    let n = ids.len();
    let method = if fav { "POST" } else { "DELETE" };
    spawn_bulk(s, ids, 4,
        move |session, id| api::send(session, method, &format!("/UserFavoriteItems/{id}"), None),
        move |s, results| {
            let mut failed = 0usize;
            for (id, r) in &results {
                if let Err(e) = r {
                    failed += 1;
                    eprintln!("splice: favorite {id}: {e}");
                    if let Some(old) = olds.iter().find(|(x, _)| x == id).and_then(|(_, m)| *m) {
                        card_menu::apply_marks(s, id, old);
                    }
                }
            }
            let done = n - failed;
            let (ok, partial, all_fail) = if fav {
                (if n == 1 { "Added to favorites".to_string() } else { format!("Added {n} to favorites") },
                 format!("Added {done} of {n} to favorites; {failed} failed"),
                 if n == 1 { "Couldn't add it to favorites".to_string() } else { format!("Couldn't add {n} to favorites") })
            } else {
                (if n == 1 { "Removed from favorites".to_string() } else { format!("Removed {n} from favorites") },
                 format!("Removed {done} of {n} from favorites; {failed} failed"),
                 if n == 1 { "Couldn't remove it from favorites".to_string() } else { format!("Couldn't remove {n} from favorites") })
            };
            bulk_result(s, done, n, ok, partial, all_fail);
            card_menu::refresh_after_write(s);
        });
}

fn reset_resume(s: &mut State, targets: &[Target]) {
    let ids: Vec<String> = targets.iter().map(|t| t.id.clone()).collect();
    if ids.is_empty() { return; }
    let olds: Vec<(String, Option<Marks>)> = ids.iter().map(|id| (id.clone(), card_menu::marks_of(s, id))).collect();
    for id in &ids {
        card_menu::patch(s, id, |p| { p.position = 0.0; p.progress = None; });
        card_menu::drop_from_resume(s, id);
    }
    let n = ids.len();
    spawn_bulk(s, ids, 4,
        move |session, id| api::send(session, "POST", &format!("/UserItems/{id}/UserData"), Some(json!({ "PlaybackPositionTicks": 0 }))),
        move |s, results| {
            let mut failed = 0usize;
            for (id, r) in &results {
                if let Err(e) = r {
                    failed += 1;
                    eprintln!("splice: reset progress {id}: {e}");
                    if let Some(old) = olds.iter().find(|(x, _)| x == id).and_then(|(_, m)| *m) {
                        card_menu::apply_marks(s, id, old);
                    }
                }
            }
            let done = n - failed;
            bulk_result(s, done, n,
                if n == 1 { "Progress reset".to_string() } else { format!("Reset progress for {n}") },
                format!("Reset progress for {done} of {n}; {failed} failed"),
                "Couldn't reset progress".to_string());
            card_menu::refresh_after_write(s);
        });
}

#[cfg(not(any(target_arch = "wasm32", target_os = "ios")))]
fn download_targets(s: &mut State, targets: &[Target]) {
    let todo: Vec<Target> = targets.iter()
        .filter(|t| card_menu::playable(&t.kind) && s.dl.get(&t.id).is_none())
        .cloned().collect();
    let n = todo.len();
    if n == 0 { return; }
    spawn_bulk(s, todo, 3,
        |session, t| card_menu::download_entry(session, t),
        move |s, results| {
            let mut entries = Vec::new();
            let mut failed = 0usize;
            for (_, r) in results {
                match r {
                    Ok(e) => entries.push(e),
                    Err(e) => { failed += 1; eprintln!("splice: download: {e}"); }
                }
            }
            let added = entries.len();
            if !entries.is_empty() { crate::downloads::add(s, entries); }
            if failed == 0 { crate::toast::action(s, if n == 1 { "Downloading".into() } else { format!("Downloading {n} items") }); }
            else if added == 0 { crate::toast::action_failed(s, "Couldn't start the download"); }
            else { crate::toast::action_failed(s, format!("Started {added} of {n} downloads; {failed} failed")); }
        });
}

#[cfg(any(target_arch = "wasm32", target_os = "ios"))]
fn download_targets(_s: &mut State, _targets: &[Target]) {}

#[cfg(not(any(target_arch = "wasm32", target_os = "ios")))]
fn remove_downloads(s: &mut State, targets: &[Target]) {
    let ids: Vec<String> = targets.iter().filter(|t| s.dl.get(&t.id).is_some()).map(|t| t.id.clone()).collect();
    if ids.is_empty() { return; }
    let title = if ids.len() == 1 {
        targets.iter().find(|t| s.dl.get(&t.id).is_some()).map(|t| t.name()).unwrap_or_else(|| "Download".into())
    } else { format!("{} downloads", ids.len()) };
    crate::downloads::ask_delete(s, ids, title);
}

#[cfg(any(target_arch = "wasm32", target_os = "ios"))]
fn remove_downloads(_s: &mut State, _targets: &[Target]) {}

// ── Server-admin metadata actions ───────────────────────────────────────────────────

fn refresh_metadata(s: &mut State, targets: &[Target]) {
    if !crate::admin::is_allowed(s) { return; }
    let ids: Vec<String> = targets.iter().map(|t| t.id.clone()).collect();
    let n = ids.len();
    if n == 0 { return; }
    spawn_bulk(s, ids, 4,
        |session, id| api::send(session, "POST", &format!("/Items/{id}/Refresh?metadataRefreshMode=FullRefresh&imageRefreshMode=Default&replaceAllMetadata=false&replaceAllImages=false"), None),
        move |s, results| {
            let failed = results.iter().filter(|(_, r)| r.is_err()).count();
            for (id, r) in &results { if let Err(e) = r { eprintln!("splice: refresh metadata {id}: {e}"); } }
            let done = n - failed;
            bulk_result(s, done, n,
                if n == 1 { "Refreshing metadata".to_string() } else { format!("Refreshing metadata for {n}") },
                format!("Refreshing metadata for {done} of {n}; {failed} failed"),
                if n == 1 { "Couldn't refresh metadata".to_string() } else { format!("Couldn't refresh metadata for {n}") });
            card_menu::refresh_after_write(s);
        });
}

fn dto_key(id: &str) -> String { format!("item-dto-{id}") }

/// Seeds/fetches the full item DTO (`/Users/{userId}/Items/{id}`): stale-while-revalidate against
/// the item cache, storing the fresh DTO for edit-metadata, the detail page cache and disk. Called
/// when a context menu opens so the result is normally in hand before Edit metadata is picked.
pub fn prefetch_item(s: &mut State, id: &str) {
    if id.is_empty() || s.session.is_none() { return; }
    let key = dto_key(id);
    let fetch_id = id.to_string();
    let done_id = id.to_string();
    s.revalidate(key, false,
        move |session| api::get(session, &format!("/Users/{}/Items/{}", session.user_id, fetch_id)),
        move |s, r| match r {
            Ok(v) => {
                s.item_dtos.insert(done_id.clone(), v.clone());
                // Keep the detail page cache warm too (memory and disk).
                let info = api::info_from_dto(&done_id, &v);
                if !s.offline { s.infos.insert(done_id.clone(), info.clone()); }
                if let Some(store) = &s.store { store.write(&format!("info-{done_id}"), &info); }
                if s.selection.dialogs.edit.as_ref().is_some_and(|e| e.id == done_id) {
                    apply_fresh_edit(s, &v);
                }
            }
            Err(e) => {
                eprintln!("splice: prefetch item {done_id}: {e}");
                if let Some(edit) = s.selection.dialogs.edit.as_mut().filter(|e| e.id == done_id) {
                    if edit.save_waiting || !edit.fresh {
                        edit.error = Some(e);
                        edit.busy = false;
                        edit.save_waiting = false;
                    }
                }
            }
        });
}

fn dto_fields(v: &Value) -> (String, String, String) {
    let name = v["Name"].as_str().unwrap_or_default().to_string();
    let overview = v["Overview"].as_str().unwrap_or_default().to_string();
    let year = v["ProductionYear"].as_u64().map(|y| y.to_string()).unwrap_or_default();
    (name, overview, year)
}

fn year_from_label(raw: &str) -> Option<String> {
    let head = raw.split(|c| c == '–' || c == '-').next().unwrap_or(raw).trim();
    head.parse::<u32>().ok().map(|y| y.to_string())
}

fn apply_dto_seed(edit: &mut EditMeta, v: &Value) {
    let (name, overview, year) = dto_fields(v);
    edit.name = rune::TextEdit::new(&name);
    edit.name_seed = name;
    edit.name_known = true;
    edit.overview = rune::TextEdit::new(&overview);
    edit.overview_seed = overview;
    edit.overview_known = true;
    edit.year = rune::TextEdit::new(&year);
    edit.year_seed = year;
    edit.year_known = true;
}

fn seed_edit(s: &State, t: &Target) -> EditMeta {
    let id = t.id.clone();
    let display = t.name();
    let mut name = if let Some((_, _, e)) = &t.series {
        e.title.clone()
    } else if let Some(it) = t.item_ref() {
        if it.kind == "Episode" { it.sub.rsplit(" · ").next().unwrap_or(&it.sub).to_string() }
        else { it.title.clone() }
    } else { display.clone() };
    let mut year = String::new();
    let mut year_known = false;
    let mut overview = String::new();
    let mut overview_known = false;
    if let Some(it) = t.item_ref() {
        if let Some(y) = year_from_label(&it.year) { year = y; year_known = true; }
    }
    if let Some((info, _, e)) = &t.series {
        if !year_known && let Some(y) = year_from_label(&info.year) { year = y; year_known = true; }
        overview = e.overview.clone();
        overview_known = true;
    }
    // Cached detail item (memory, the open page, or disk).
    if !year_known || !overview_known {
        let cached = s.infos.get(&id).cloned()
            .or_else(|| s.item_page(&id).filter(|d| !d.partial).and_then(|d| match &d.info { Load::Ready(i) => Some(i.clone()), _ => None }))
            .or_else(|| s.cached::<Info>(&format!("info-{id}")));
        if let Some(info) = cached {
            if name.is_empty() && !info.title.is_empty() { name = info.title.clone(); }
            if !year_known && let Some(y) = year_from_label(&info.year) { year = y; year_known = true; }
            if !overview_known { overview = info.overview.clone(); overview_known = true; }
        }
    }
    let mut edit = EditMeta {
        id: id.clone(), display, name: rune::TextEdit::new(&name), overview: rune::TextEdit::new(&overview), year: rune::TextEdit::new(&year),
        name_seed: name, overview_seed: overview, year_seed: year,
        name_known: true, overview_known, year_known,
        fresh: false, busy: false, save_waiting: false, error: None,
    };
    // Seed immediately from a cached full DTO (stale); mark fresh only when it came from the
    // network this session.
    if let Some(v) = s.item_dtos.get(&id).cloned() {
        apply_dto_seed(&mut edit, &v);
        edit.fresh = true;
    } else if let Some(v) = s.cached::<Value>(&dto_key(&id)) {
        apply_dto_seed(&mut edit, &v);
    }
    edit
}

/// Applies a fresh DTO to an open edit dialog, updating only fields the user hasn't touched.
fn apply_fresh_edit(s: &mut State, v: &Value) {
    let (fresh_name, fresh_overview, fresh_year) = dto_fields(v);
    let Some(edit) = s.selection.dialogs.edit.as_mut() else { return };
    if edit.name.text == edit.name_seed {
        edit.name = rune::TextEdit::new(&fresh_name);
        edit.name_seed = fresh_name;
    }
    edit.name_known = true;
    if edit.year.text == edit.year_seed {
        edit.year = rune::TextEdit::new(&fresh_year);
        edit.year_seed = fresh_year;
    }
    edit.year_known = true;
    if edit.overview.text == edit.overview_seed {
        edit.overview = rune::TextEdit::new(&fresh_overview);
        edit.overview_seed = fresh_overview;
    }
    edit.overview_known = true;
    edit.fresh = true;
    edit.error = None;
    let waiting = edit.save_waiting;
    edit.save_waiting = false;
    if waiting { continue_edit_save(s); }
}

fn parse_edit_year(raw: &str) -> Result<Option<u32>, String> {
    if raw.is_empty() { return Ok(None); }
    raw.parse::<u32>().map(Some).map_err(|_| "The year must be a number.".to_string())
}

fn apply_edit_error(s: &mut State, id: &str, message: String) {
    if let Some(edit) = s.selection.dialogs.edit.as_mut().filter(|e| e.id == id) {
        edit.busy = false;
        edit.save_waiting = false;
        edit.error = Some(message);
    }
}

fn continue_edit_save(s: &mut State) {
    let Some(edit) = s.selection.dialogs.edit.as_ref() else { return };
    let id = edit.id.clone();
    let name = edit.name.text.trim().to_string();
    let overview = edit.overview.text.clone();
    let year = match parse_edit_year(edit.year.text.trim()) {
        Ok(y) => y,
        Err(e) => { apply_edit_error(s, &id, e); return; }
    };
    let Some(mut dto) = s.item_dtos.get(&id).cloned() else {
        apply_edit_error(s, &id, "Couldn't load the full item from the server.".into());
        return;
    };
    let Some(obj) = dto.as_object_mut() else {
        apply_edit_error(s, &id, "The server sent an item that couldn't be edited.".into());
        return;
    };
    obj.insert("Name".into(), json!(name));
    obj.insert("Overview".into(), json!(overview));
    match year {
        Some(y) => { obj.insert("ProductionYear".into(), json!(y)); }
        None => { obj.insert("ProductionYear".into(), Value::Null); }
    }
    let Some(session) = s.session.clone() else { return };
    let posted = dto.clone();
    let (done_id, done_name, done_overview) = (id.clone(), name.clone(), overview.clone());
    let done_year = year.map(|y| y.to_string()).unwrap_or_default();
    s.run(move || api::send(&session, "POST", &format!("/Items/{id}"), Some(dto)), move |s, r| match r {
        Ok(()) => {
            s.selection.dialogs.edit = None;
            s.item_dtos.insert(done_id.clone(), posted.clone());
            if let Some(store) = &s.store { store.write(&dto_key(&done_id), &posted); }
            let info = api::info_from_dto(&done_id, &posted);
            if !s.offline {
                s.infos.insert(done_id.clone(), info.clone());
                if let Some(store) = &s.store { store.write(&format!("info-{done_id}"), &info); }
            }
            crate::toast::action(s, "Metadata saved");
            patch_metadata(s, &done_id, &done_name, &done_overview, &done_year);
            card_menu::refresh_after_write(s);
        }
        Err(e) => apply_edit_error(s, &done_id, e),
    });
}

fn open_edit(s: &mut State, targets: &[Target]) {
    if !crate::admin::is_allowed(s) || targets.len() != 1 { return; }
    let t = &targets[0];
    // Normally already started when the context menu opened; this also covers direct/headless
    // entry and retries after a failed prefetch.
    prefetch_item(s, &t.id);
    let edit = seed_edit(s, t);
    s.selection.dialogs.edit = Some(edit);
}

pub fn save_edit(s: &mut State, tx: &mut Tx) {
    let Some(edit) = s.selection.dialogs.edit.as_ref() else { return };
    if edit.busy { return; }
    let id = edit.id.clone();
    if !edit.fresh {
        if let Some(edit) = s.selection.dialogs.edit.as_mut() { edit.busy = true; edit.save_waiting = true; edit.error = None; }
        tx.animated();
        if s.offline {
            apply_edit_error(s, &id, "Couldn't reach the server.".into());
            return;
        }
        prefetch_item(s, &id);
        return;
    }
    if let Some(edit) = s.selection.dialogs.edit.as_mut() { edit.busy = true; edit.save_waiting = false; edit.error = None; }
    tx.animated();
    continue_edit_save(s);
}

fn patch_metadata(s: &mut State, id: &str, name: &str, overview: &str, year: &str) {
    let mut on_item = |i: &mut Item| if i.id == id {
        if i.kind == "Episode" { i.sub = name.to_string(); } else { i.title = name.to_string(); }
        if !year.is_empty() { i.year = year.to_string(); }
    };
    if let Some(Load::Ready(rows)) = &mut s.home {
        for row in rows.iter_mut() { if let crate::HomeRow::Items { items, .. } = row { items.iter_mut().for_each(&mut on_item); } }
    }
    for g in s.grids.values_mut() { if let Load::Ready(g) = g { g.items.iter_mut().for_each(&mut on_item); } }
    s.filters.patch_cached(&mut on_item);
    for it in s.index.iter_mut() { on_item(it); }
    for eps in s.episodes.values_mut() {
        for e in eps.iter_mut() { if e.id == id { e.title = name.to_string(); } }
    }
    if let Some(i) = s.infos.get_mut(id) { i.title = name.to_string(); i.overview = overview.to_string(); if !year.is_empty() { i.year = year.to_string(); } }
    for o in s.overlays.iter_mut() {
        if let crate::Overlay::Item(d) = o {
            for eps in d.episodes.values_mut() {
                if let Load::Ready(eps) = eps { for e in eps.iter_mut() { if e.id == id { e.title = name.to_string(); } } }
            }
            if d.id == id && let Load::Ready(i) = &mut d.info {
                i.title = name.to_string(); i.overview = overview.to_string(); if !year.is_empty() { i.year = year.to_string(); }
            }
        }
    }
}

fn remote_path(kind: &str) -> Option<&'static str> {
    match kind {
        "Movie" => Some("/Items/RemoteSearch/Movie"),
        "Series" => Some("/Items/RemoteSearch/Series"),
        "BoxSet" => Some("/Items/RemoteSearch/BoxSet"),
        "MusicVideo" => Some("/Items/RemoteSearch/MusicVideo"),
        _ => None,
    }
}

fn fetch_identify(s: &mut State) {
    let Some(session) = s.session.clone() else { return };
    let Some(identify) = s.selection.dialogs.identify.as_ref() else { return };
    let Some(path) = remote_path(&identify.kind) else { return; };
    let id = identify.id.clone();
    let term = identify.name.text.trim().to_string();
    if let Some(i) = s.selection.dialogs.identify.as_mut() { i.results = None; i.error = None; }
    let body_id = id.clone();
    s.run(move || {
        let body = json!({
            "ItemId": body_id,
            "SearchInfo": { "Name": term },
            "IncludeDisabledProviders": false,
        });
        let v = api::post(&session, path, body)?;
        Ok(v.as_array().cloned().unwrap_or_default().into_iter().map(|x| {
            let name = x["Name"].as_str().unwrap_or("Untitled").to_string();
            let year = x["ProductionYear"].as_u64().map(|y| y.to_string()).unwrap_or_default();
            let provider = x["SearchProviderName"].as_str().unwrap_or_default().to_string();
            let overview = x["Overview"].as_str().unwrap_or_default().chars().take(140).collect::<String>();
            let detail = [year, provider].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" · ");
            RemoteMatch { value: x, name, detail, overview }
        }).collect())
    }, move |s, r| {
        if let Some(i) = s.selection.dialogs.identify.as_mut().filter(|i| i.id == id) { i.results = Some(r); }
    });
}

fn open_identify(s: &mut State, targets: &[Target]) {
    if !crate::admin::is_allowed(s) || targets.len() != 1 { return; }
    let t = &targets[0];
    if !identifiable(&t.kind) { return; }
    let display = t.name();
    s.selection.dialogs.identify = Some(Identify {
        id: t.id.clone(), kind: t.kind.clone(), display: display.clone(),
        name: rune::TextEdit::new(&display), results: None, busy: false, error: None,
    });
    fetch_identify(s);
}

pub fn retry_identify(s: &mut State) { fetch_identify(s); }

pub fn apply_identify(s: &mut State, value: Value, tx: &mut Tx) {
    let Some(identify) = s.selection.dialogs.identify.as_ref().filter(|i| !i.busy) else { return };
    let Some(session) = s.session.clone() else { return };
    let id = identify.id.clone();
    if let Some(i) = s.selection.dialogs.identify.as_mut() { i.busy = true; i.error = None; }
    tx.animated();
    s.run(move || api::send(&session, "POST", &format!("/Items/RemoteSearch/Apply/{id}?replaceAllImages=true"), Some(value)), move |s, r| match r {
        Ok(()) => {
            s.selection.dialogs.identify = None;
            crate::toast::action(s, "Metadata updated");
            card_menu::refresh_after_write(s);
        }
        Err(e) => if let Some(i) = s.selection.dialogs.identify.as_mut() { i.busy = false; i.error = Some(e); },
    });
}

// ── Delete (admin-only, confirmed and clearly guarded) ──────────────────────────────

fn open_delete(s: &mut State, targets: &[Target]) {
    if targets.is_empty() { return; }
    s.selection.dialogs.delete = Some(DeleteConfirm { targets: targets.to_vec() });
}

fn remove_from_lists(s: &mut State, ids: &[String]) {
    let has = |id: &str| ids.iter().any(|x| x == id);
    if let Some(Load::Ready(rows)) = &mut s.home {
        for row in rows.iter_mut() { if let crate::HomeRow::Items { items, .. } = row { items.retain(|i| !has(&i.id)); } }
    }
    for g in s.grids.values_mut() {
        if let Load::Ready(g) = g {
            let before = g.items.len();
            g.items.retain(|i| !has(&i.id));
            g.total = g.total.saturating_sub(before - g.items.len());
        }
    }
    for eps in s.episodes.values_mut() { eps.retain(|e| !has(&e.id)); }
    let mut closed = false;
    for o in s.overlays.iter_mut() {
        if let crate::Overlay::Item(d) = o {
            for e in d.episodes.values_mut() { if let Load::Ready(eps) = e { eps.retain(|e| !has(&e.id)); } }
            if let Load::Ready(list) = &mut d.similar { list.retain(|i| !has(&i.id)); }
            if has(&d.id) { closed = true; }
        }
    }
    s.index.retain(|i| !has(&i.id));
    if closed { crate::close_detail(s); }
}

fn confirm_delete(s: &mut State) {
    let Some(confirm) = s.selection.dialogs.delete.take() else { return };
    let ids: Vec<String> = confirm.targets.iter().map(|t| t.id.clone()).collect();
    let n = ids.len();
    if n == 0 { return; }
    remove_from_lists(s, &ids);
    s.selection.ids.retain(|id| !ids.contains(id));
    if s.selection.ids.is_empty() { s.selection.anchor = None; s.selection.mode = false; s.selection.scope.clear(); }
    spawn_bulk(s, ids, 4,
        |session, id| api::send(session, "DELETE", &format!("/Items/{id}"), None),
        move |s, results| {
            let mut failed = Vec::new();
            for (id, r) in results { if let Err(e) = r { eprintln!("splice: delete {id}: {e}"); failed.push(id); } }
            let done = n - failed.len();
            bulk_result(s, done, n,
                if n == 1 { "Deleted from server".to_string() } else { format!("Deleted {n} from server") },
                format!("Deleted {done} of {n}; {} failed", failed.len()),
                if n == 1 { "Couldn't delete the item".to_string() } else { format!("Couldn't delete {n} items") });
            card_menu::refresh_after_write(s);
        });
}

// ── Selection UI: badges, Select buttons, bar ───────────────────────────────────────

pub fn short_springs() -> SpringPair {
    SpringPair::new(Spring::new(0.16, 0.0), Spring::new(0.12, 0.0))
}

/// Short, no-bounce fade for selection overlays; instant when Reduce Motion is on.
pub fn fade(ui: &Ui) -> Transition {
    Transition::opacity().springs(if ui.reduced { SpringPair::NONE } else { short_springs() })
}

/// The ring drawn outside a poster with a small transparent gap, following the poster's corner
/// radius. Selection uses the accent colour; a right-click-targeted unselected card uses the
/// neutral border/hover grey so its menu has an obvious anchor. It is always mounted and
/// absolutely positioned: state changes only change its border colour, so it never inserts a
/// node or changes the card's layout/size.
pub fn outset_ring(ui: &Ui, w: f32, h: f32, radius: f32, selected: bool, targeted: bool) -> El {
    const GAP: f32 = 2.0;
    const THICK: f32 = 3.0;
    let outset = GAP + THICK;
    let ink = if selected { ui.accent() }
        else if targeted { ui.t.control_off }
        else { ui.accent().alpha(0.0) };
    el().key("selection-ring").absolute(-outset, -outset).w(w + 2.0 * outset).h(h + 2.0 * outset)
        .radius(radius + outset).border(THICK, ink).inert().a11y_hidden()
}

/// The selected-row blue tint (episode rows, search results).
pub fn selection_tint(ui: &Ui) -> Color {
    ui.accent().alpha(if ui.dark { 0.17 } else { 0.13 })
}

/// Composites an overlay colour (e.g. the theme's hover/press wash) over a translucent base,
/// returning the resulting straight-alpha colour, so the selection tints follow the same hover /
/// press steps as the theme's gray state colours.
fn over(base: Color, overlay: Color) -> Color {
    let ha = overlay.a;
    let a = ha + base.a * (1.0 - ha);
    if a <= 0.0 { return base; }
    base.mix(overlay.alpha(1.0), ha / a).alpha(a)
}

/// Selected + hover: the selected tint with the theme's hover wash over it, one step lighter.
pub fn selection_hover_tint(ui: &Ui) -> Color { over(selection_tint(ui), ui.t.hover) }

/// Selected + pressed: the selected tint with the theme's press wash over it.
pub fn selection_press_tint(ui: &Ui) -> Color { over(selection_tint(ui), ui.t.press) }

// ── Dialogs ─────────────────────────────────────────────────────────────────────────

fn dialog_field(ui: &Ui, edit: &rune::TextEdit, placeholder: &str, multiline: bool) -> El {
    let field = rune::text_input(edit, crate::view::BODY).label(placeholder).placeholder(placeholder, ui.t.text_secondary)
        .color(ui.t.text).fill(ui.t.control_off).border(1.0, ui.t.card_border);
    if multiline {
        field.w_full().h(96.0).px(10.0).py(8.0).radius(8.0)
    } else {
        field.single_line().w_full().h(36.0).px(10.0).align_y(rune::Align::Center).radius(8.0)
    }
}

/// Draws all selection-owned dialogs into the window's overlay layer using the app's shared
/// dialog chrome (elevated #242424 surface, popover elevation, scrim, header/footer padding).
pub fn dialogs(s: &State, ui: &Ui, layer: &mut Vec<El>) {
    if !s.selection.dialogs.any() { return; }
    let t = &ui.t;

    if let Some(confirm) = &s.selection.dialogs.delete {
        let n = confirm.targets.len();
        let single = n == 1;
        let (title, desc) = if single {
            let t0 = &confirm.targets[0];
            let what = match t0.kind.as_str() { "Series" => "the whole show, every season and episode,", "Season" => "the whole season", _ => "the file" };
            (format!("Delete “{}” from the server?", t0.name()),
             format!("This removes {what} from the server, for everyone. It can't be undone."))
        } else {
            (format!("Delete {n} items from the server?"),
             format!("This permanently removes {n} items from the server, for everyone. It can't be undone."))
        };
        let footer = row().gap(8.0).justify_end()
            .child(Button::new("Cancel").variant(ButtonVariant::Ghost)
                .on_press(|s: &mut State| s.selection.dialogs.delete = None).build(&ui.k).key("selection-delete/cancel"))
            .child(Button::new("Delete").variant(ButtonVariant::Danger)
                .on_press(|s: &mut State| confirm_delete(s)).build(&ui.k).key("selection-delete/delete"));
        layer.push(crate::dialog_modal::build(ui, crate::dialog_modal::Modal {
            key: "selection-delete/confirm", title, subtitle: None,
            width: 420.0, max_height: ui.h * 0.8,
            body: text(desc).font(crate::view::BODY).color(t.text_secondary).wrap(),
            footer: Some(footer),
            on_close: |s: &mut State, _: &mut Tx| s.selection.dialogs.delete = None,
        }));
    }

    if let Some(edit) = &s.selection.dialogs.edit {
        let mut body = col().w_full().gap(12.0);
        if let Some(e) = &edit.error {
            body = body.child(text(e.as_str()).font(crate::view::SMALL).color(ui.danger()).wrap());
        }
        let title_known = edit.name_known;
        let title_input = dialog_field(ui, &edit.name, "Title", false)
            .disabled(!title_known).opacity(if title_known { 1.0 } else { 0.65 })
            .on_edit(|s: &mut State| &mut s.selection.dialogs.edit.as_mut().unwrap().name);
        body = body.child(col().key(format!("selection-edit/title/{title_known}")).w_full().gap(5.0)
            .transition(crate::selection::fade(ui))
            .child(text("Title").font(crate::view::SMALL).color(t.text_secondary))
            .child(title_input));
        let year_known = edit.year_known;
        let year_input = dialog_field(ui, &edit.year, "Year", false)
            .disabled(!year_known).opacity(if year_known { 1.0 } else { 0.65 })
            .on_edit(|s: &mut State| &mut s.selection.dialogs.edit.as_mut().unwrap().year);
        body = body.child(col().key(format!("selection-edit/year/{year_known}")).w_full().gap(5.0)
            .transition(crate::selection::fade(ui))
            .child(text("Year").font(crate::view::SMALL).color(t.text_secondary))
            .child(year_input));
        let overview_known = edit.overview_known;
        let overview_input = dialog_field(ui, &edit.overview, "Overview", true)
            .disabled(!overview_known).opacity(if overview_known { 1.0 } else { 0.65 })
            .on_edit(|s: &mut State| &mut s.selection.dialogs.edit.as_mut().unwrap().overview);
        body = body.child(col().key(format!("selection-edit/overview/{overview_known}")).w_full().gap(5.0)
            .transition(crate::selection::fade(ui))
            .child(text("Overview").font(crate::view::SMALL).color(t.text_secondary))
            .child(overview_input));
        let footer = row().gap(8.0).justify_end()
            .child(Button::new("Cancel").variant(ButtonVariant::Ghost)
                .on_press(|s: &mut State| s.selection.dialogs.edit = None).build(&ui.k).key("selection-edit/cancel"))
            .child(Button::new(if edit.busy { "Saving…" } else { "Save" }).variant(ButtonVariant::Submit)
                .disabled(edit.busy)
                .on_press(|s: &mut State, tx: &mut Tx| save_edit(s, tx)).build(&ui.k).key("selection-edit/save"));
        layer.push(crate::dialog_modal::build(ui, crate::dialog_modal::Modal {
            key: "selection-edit/dialog", title: "Edit metadata".into(),
            subtitle: Some(edit.display.clone()), width: 460.0, max_height: ui.h * 0.85,
            body, footer: Some(footer),
            on_close: |s: &mut State, _: &mut Tx| s.selection.dialogs.edit = None,
        }));
    }

    if let Some(identify) = &s.selection.dialogs.identify {
        let mut body = col().w_full().gap(12.0);
        if let Some(e) = &identify.error {
            body = body.child(text(e.as_str()).font(crate::view::SMALL).color(ui.danger()).wrap());
        }
        let query = row().w_full().gap(8.0).items_center()
            .child(el().grow(1.0).shrink().min_w(0.0).child(dialog_field(ui, &identify.name, "Title to search for", false)
                .on_edit(|s: &mut State| &mut s.selection.dialogs.identify.as_mut().unwrap().name)
                .on_submit(|s: &mut State, _: &mut Tx| fetch_identify(s))))
            .child(Button::new("Search").variant(ButtonVariant::Submit)
                .on_press(|s: &mut State, _: &mut Tx| fetch_identify(s)).build(&ui.k).key("selection-identify/search"));
        body = body.child(query);
        match &identify.results {
            None => {
                body = body.child((0..3).fold(col().w_full().gap(6.0), |c, i| c.child(
                    row().key(format!("selection-identify/wait/{i}")).w_full().h(46.0).gap(10.0).items_center().px(10.0).radius(8.0).fill(t.control_track)
                        .child(col().gap(5.0).child(el().w(180.0).h(11.0).radius(5.0).fill(t.control_track)).child(el().w(90.0).h(9.0).radius(4.0).fill(t.control_track)))
                )));
            }
            Some(Err(e)) => {
                body = body.child(col().w_full().gap(8.0)
                    .child(text(e.as_str()).font(crate::view::SMALL).color(ui.danger()).wrap())
                    .child(Button::new("Try Again").variant(ButtonVariant::Ghost)
                        .on_press(|s: &mut State, _: &mut Tx| retry_identify(s)).build(&ui.k).key("selection-identify/retry")));
            }
            Some(Ok(list)) if list.is_empty() => {
                body = body.child(text("No matches found. Try a different title.").font(crate::view::SMALL).color(t.text_secondary).wrap());
            }
            Some(Ok(list)) => {
                let mut rows = col().w_full().gap(4.0);
                for m in list {
                    let value = m.value.clone();
                    let mut r = row().key(format!("selection-identify/result/{}", m.name)).w_full().min_h(46.0).px(10.0).py(6.0).gap(10.0).items_center()
                        .role("button").label(m.name.as_str()).focusable(true).cursor(rune::Cursor::Pointer)
                        .radius(8.0).hover_fill(t.hover);
                    if !identify.busy { r = r.on_press(move |s: &mut State, tx: &mut Tx| apply_identify(s, value.clone(), tx)); }
                    r = r.child(col().gap(2.0).grow(1.0).shrink().min_w(0.0)
                        .child(text(m.name.as_str()).font(crate::view::BODY).color(t.text).truncate())
                        .children((!m.detail.is_empty()).then(|| text(m.detail.as_str()).font(crate::view::SMALL).color(t.text_secondary).truncate()))
                        .children((!m.overview.is_empty()).then(|| text(m.overview.as_str()).font(crate::view::SMALL).color(t.text_secondary).max_lines(2).wrap())));
                    rows = rows.child(r);
                }
                body = body.child(col().w_full().max_h(260.0).scroll(rune::ScrollSpec::default()).scroll_margin(4.0).child(rows));
            }
        }
        let footer = row().gap(8.0).justify_end()
            .child(Button::new("Cancel").variant(ButtonVariant::Ghost)
                .on_press(|s: &mut State| s.selection.dialogs.identify = None).build(&ui.k).key("selection-identify/cancel"));
        layer.push(crate::dialog_modal::build(ui, crate::dialog_modal::Modal {
            key: "selection-identify/dialog", title: "Identify".into(),
            subtitle: Some(identify.display.clone()), width: 480.0, max_height: ui.h * 0.85,
            body, footer: Some(footer),
            on_close: |s: &mut State, _: &mut Tx| s.selection.dialogs.identify = None,
        }));
    }
}

// ── Headless scene helpers ──────────────────────────────────────────────────────────

/// Opens the single-card context menu on the current grid's item at `index` (headless).
pub fn open_card_headless(s: &mut State, index: usize, at: Vec2) -> bool {
    let Some(lib) = crate::current_library(s) else { return false; };
    let scope = grid_scope(&lib.id);
    let Some(id) = order(s, &scope).into_iter().nth(index) else { return false; };
    let Some(target) = target_for(s, &scope, &id) else { return false; };
    let rows = card_menu::menu_rows(s, &target, Place::Card(false));
    if rows.is_empty() { return false; }
    prefetch_item(s, &target.id);
    let target_card = Some((scope.clone(), target.id.clone()));
    let menu = popover::Menu::new("Menu", 160.0, popover::Anchor::Point(at), rows).instant();
    s.menu = Some(crate::menu::Open { menu, action: crate::menu::Action::Card(target), target_card });
    true
}

/// Opens the edit-metadata dialog for the grid's first selected item (headless scenes).
pub fn open_edit_headless(s: &mut State) -> bool {
    let ts = targets(s);
    if ts.is_empty() { return false; }
    let ts = vec![ts[0].clone()];
    open_edit(s, &ts);
    s.selection.dialogs.edit.is_some()
}

/// Selects the first `count` items of the current grid (headless scenes).
pub fn seed_grid_selection(s: &mut State, count: usize) -> usize {
    let Some(lib) = crate::current_library(s) else { return 0 };
    let scope = grid_scope(&lib.id);
    let ids = order(s, &scope);
    let picked: Vec<String> = ids.into_iter().take(count).collect();
    s.selection.scope = scope;
    s.selection.ids = picked.clone();
    s.selection.anchor = picked.first().cloned();
    picked.len()
}
