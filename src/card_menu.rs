//! Right-click menus on cards (Home rows, library grids) and episode rows, and the "…" menu on a
//! detail page: play or resume, go to the show / season / page, watched and favourite marks,
//! Remove from Continue Watching / reset progress, Download / its pause, resume or delete, and
//! Delete from server behind a confirmation dialog.
//!
//! The menu is an in-app popover, not a native one: a themed surface on a window-sized scrim,
//! built from Rune `El`s. It opens at the pointer, grows in on the app's popup spring, follows the
//! pointer and the arrow keys, picks with Return, and closes on Escape or a press outside. An
//! action changes what's on screen at once, then the server is told and the affected cached
//! answers refetch in the background.

use crate::api::{self, Episode, Info, Item};
#[cfg(not(any(target_arch = "wasm32", target_os = "ios")))]
use crate::downloads::{self as dl, Status};
use crate::icons;
use crate::popover;
use crate::{Load, State, Tab};
use rune::{Align, El, PointerPress, Side, Tx, Vec2, row};
use rune_kit_core::{Button, ButtonVariant};
use rune_kit_core::glyphs::{CIRCLE_CHECK, CLOCK, EYE_OFF, INFO, MINUS};
use serde_json::json;

pub const CONTINUE_WATCHING: &str = "Continue Watching";

/// Where the menu opens, which decides a few of its items.
#[derive(Clone, PartialEq, Eq)]
pub enum Place {
    /// A card in a Home row or a grid; `true` in Continue Watching.
    Card(bool),
    /// An episode row on its series' page (already there, so no "Go to").
    Episode,
    /// A card on a collection's page: offers "Remove from collection".
    Collection(String),
    /// The item's own detail page: Play / Resume and Download already sit in its action row,
    /// and nothing there should navigate to the page the person is already looking at.
    Detail,
    /// A person page's "…" menu: favourite and external links only (no watch state).
    Person,
}

/// What a menu acts on: a card's item or an episode row.
#[derive(Clone)]
pub struct Target {
    pub id: String,
    pub kind: String,
    /// The player's title and subtitle.
    pub title: String,
    pub sub: String,
    pub played: bool,
    pub favorite: bool,
    pub position: f64,
    pub can_delete: bool,
    /// The card, for the "Go to" items.
    pub(crate) item: Option<Item>,
    /// An episode row's series and season, which its download needs.
    #[cfg_attr(any(target_arch = "wasm32", target_os = "ios"), allow(dead_code))]
    pub(crate) series: Option<(Info, Option<String>, Episode)>,
    /// The full info of a detail page's item, for the Add to collection/playlist pickers.
    info: Option<Info>,
    /// External links shown on a person page's menu: (label, url).
    links: Vec<(&'static str, String)>,
}

impl Target {
    pub fn item(it: &Item) -> Target {
        Target {
            id: it.id.clone(), kind: it.kind.clone(), title: it.title.clone(), sub: it.sub.clone(),
            played: it.played, favorite: it.favorite, position: it.position, can_delete: it.can_delete,
            item: Some(it.clone()), series: None, info: None, links: Vec::new(),
        }
    }

    pub fn episode(e: &Episode, info: &Info, season_id: Option<String>) -> Target {
        Target {
            id: e.id.clone(), kind: "Episode".into(), title: info.title.clone(), sub: e.title.clone(),
            played: e.played, favorite: e.favorite, position: e.resume, can_delete: e.can_delete, item: None,
            series: Some((info.clone(), season_id, e.clone())), info: Some(info.clone()), links: Vec::new(),
        }
    }

    /// The item a detail page itself shows. It carries no card: the page is already open, so
    /// none of the menu's navigation rows apply.
    pub fn detail(info: &Info) -> Target {
        Target {
            id: info.id.clone(), kind: info.kind.clone(), title: info.title.clone(), sub: info.year.clone(),
            played: info.played, favorite: info.favorite, position: info.resume, can_delete: info.can_delete,
            item: None, series: None, info: Some(info.clone()), links: Vec::new(),
        }
    }

    /// A person's own actions: favourite (the page has the button too) and external links.
    pub fn person(info: &api::PersonInfo) -> Target {
        let mut links = Vec::new();
        if let Some(imdb) = &info.imdb { links.push(("Open on IMDb", format!("https://www.imdb.com/name/{imdb}/"))); }
        if let Some(tmdb) = &info.tmdb { links.push(("Open on TMDB", format!("https://www.themoviedb.org/person/{tmdb}"))); }
        Target {
            id: info.id.clone(), kind: "Person".into(), title: info.name.clone(), sub: String::new(),
            played: false, favorite: info.favorite, position: 0.0, can_delete: false, item: None, series: None, info: None, links,
        }
    }

    /// The display name, for the delete dialog.
    pub fn name(&self) -> String {
        if self.kind == "Episode" && !self.sub.is_empty() { self.sub.clone() } else { self.title.clone() }
    }

    /// The item(s) the Add to collection/playlist provider acts on. Card menus carry the
    /// card; an episode row or detail page fills the same fields from what it knows.
    pub fn picker_items(&self) -> Vec<Item> {
        if let Some(it) = &self.item { return vec![it.clone()]; }
        if let Some((info, _, e)) = &self.series {
            return vec![Item {
                id: e.id.clone(), kind: "Episode".into(), title: info.title.clone(), sub: e.title.clone(),
                image: e.still.clone().or_else(|| info.poster.clone()), image_hash: e.still_hash.clone(),
                backdrop: info.backdrop.clone(), backdrop_hash: info.backdrop_hash.clone(),
                year: info.year.clone(), runtime_secs: 0.0, ..Default::default()
            }];
        }
        if let Some(info) = &self.info {
            return vec![Item {
                id: info.id.clone(), kind: info.kind.clone(), title: info.title.clone(), year: info.year.clone(),
                image: info.poster.clone(), image_hash: info.poster_hash.clone(),
                backdrop: info.backdrop.clone(), backdrop_hash: info.backdrop_hash.clone(),
                ..Default::default()
            }];
        }
        vec![Item { id: self.id.clone(), kind: self.kind.clone(), title: self.title.clone(), sub: self.sub.clone(), ..Default::default() }]
    }

    /// The item a card or detail target carries, for "Go to" and link/copy actions.
    pub fn item_ref(&self) -> Option<&Item> { self.item.as_ref() }

    /// The episode row a target carries, when it came from a season list.
    pub fn episode_ref(&self) -> Option<&Episode> { self.series.as_ref().map(|(_, _, e)| e) }

    /// The image the queue and history rows show for this target.
    pub fn image(&self) -> Option<(String, String)> {
        self.series.as_ref().and_then(|(_, _, e)| e.still.clone()).or_else(|| self.item.as_ref().and_then(|i| i.image.clone()))
    }

    /// Partly-watched fraction, when the target knows one.
    pub fn progress(&self) -> Option<f64> {
        self.series.as_ref().and_then(|(_, _, e)| e.progress).or_else(|| self.item.as_ref().and_then(|i| i.progress))
    }
}

pub(crate) fn playable(kind: &str) -> bool { matches!(kind, "Movie" | "Episode" | "Video" | "MusicVideo") }

/// "Download", or what this Mac's copy is doing (Pause / Resume / Retry / Delete download).
#[cfg(not(any(target_arch = "wasm32", target_os = "ios")))]
fn download_rows(s: &State, t: &Target) -> Vec<popover::Item> {
    if !playable(&t.kind) { return vec![]; }
    let trash = || popover::Item::new("delete-download", "Delete download").glyph(&icons::TRASH).danger();
    match s.dl.get(&t.id).map(|e| e.status) {
        None => vec![popover::Item::new("download", "Download").glyph(&icons::DOWNLOAD)],
        Some(Status::Queued | Status::Downloading) => vec![popover::Item::new("pause-download", "Pause download").glyph(&icons::PAUSE), trash()],
        Some(Status::Paused) => vec![popover::Item::new("resume-download", "Resume download").glyph(&icons::REFRESH), trash()],
        Some(Status::Failed) => vec![popover::Item::new("resume-download", "Retry download").glyph(&icons::REFRESH), trash()],
        Some(Status::Done) => vec![trash()],
    }
}

/// The web build has no downloads, so no card offers one.
#[cfg(any(target_arch = "wasm32", target_os = "ios"))]
fn download_rows(_s: &State, _t: &Target) -> Vec<popover::Item> { Vec::new() }

/// The single-target menu rows, including extras provided by other features (collections,
/// playlists). Shared by desktop popovers, iOS action sheets and headless scenes.
pub(crate) fn menu_rows(s: &State, t: &Target, place: Place) -> Vec<popover::Item> {
    items(s, t, place, download_rows(s, t))
}

/// The menu's rows, grouped in the shared order: play, navigation, marks, provider rows
/// (collections/playlists), download, clipboard, admin metadata, then destructive Delete last.
fn items(s: &State, t: &Target, place: Place, downloading: Vec<popover::Item>) -> Vec<popover::Item> {
    if place == Place::Person {
        let fav = if t.favorite { popover::Item::new("unfavorite", "Remove from favorites").glyph(&icons::STAR) }
        else { popover::Item::new("favorite", "Add to favorites").glyph(&icons::STAR_FILLED) };
        let mut rows = vec![fav.group(0)];
        for (i, (label, _)) in t.links.iter().enumerate() {
            rows.push(popover::Item::new(format!("link:{i}"), *label).glyph(&icons::LINK).group(1));
        }
        return rows;
    }
    // The detail page's own action row already carries Play / Resume and Download, and there is
    // nowhere for "Go to" to go: its menu is only the marks and what changes the item itself.
    let detail = place == Place::Detail;
    let resume = if t.played { 0.0 } else { t.position };
    let play = if detail || !playable(&t.kind) { vec![] } else if resume > 0.0 {
        vec![
            popover::Item::new("play", format!("Resume from {}", crate::playback::clock(resume))).glyph(&CLOCK),
            popover::Item::new("restart", "Play from beginning").glyph(&icons::REFRESH),
        ]
    } else {
        vec![popover::Item::new("play", "Play").glyph(&icons::PLAY)]
    };

    let mut go = vec![];
    if !detail && let (Some(it), false) = (&t.item, place == Place::Episode) {
        if it.kind == "Episode" {
            if it.series_id.is_some() { go.push(popover::Item::new("show", "Go to show").glyph(&icons::TV)); }
            if it.season_id.is_some() {
                let season = it.season_name.clone().unwrap_or_else(|| "season".into());
                go.push(popover::Item::new("season", format!("Go to {season}")).glyph(&icons::FILM));
            }
        } else if matches!(it.kind.as_str(), "Movie" | "Series") {
            go.push(popover::Item::new("details", "Go to details").glyph(&INFO));
        }
    }

    let mut marks = vec![
        if t.played { popover::Item::new("unwatched", "Mark as unwatched").glyph(&EYE_OFF) }
        else { popover::Item::new("watched", "Mark as watched").glyph(&CIRCLE_CHECK) },
        // Filled star to add, hollow star to remove; both in the menu's normal icon ink.
        if t.favorite { popover::Item::new("unfavorite", "Remove from favorites").glyph(&icons::STAR) }
        else { popover::Item::new("favorite", "Add to favorites").glyph(&icons::STAR_FILLED) },
    ];
    // A card in Continue Watching, or a playable item's detail page, can reset the item's
    // progress (a series has no position of its own). The detail page says what the action does
    // there, without claiming the item is still in the Home row.
    if place == Place::Card(true) || (detail && playable(&t.kind)) {
        let label = if detail { "Reset progress" } else { "Remove from Continue Watching" };
        marks.push(popover::Item::new("remove-resume", label).glyph(&MINUS));
    }

    // The action row already has the detail page's own Download control.
    let downloading = if detail { Vec::new() } else { downloading };
    // TODO: re-add Copy link when deep linking exists.
    // Server metadata/edit actions are gated behind the Server administration lab and admin
    // identity (the same check as the Server > Admin pages) and guarded in `selection::pick`.
    let admin = if crate::admin::is_allowed(s) {
        let mut rows = vec![popover::Item::new("refresh-metadata", "Refresh metadata").glyph(&icons::REFRESH)];
        if crate::selection::identifiable(&t.kind) {
            rows.push(popover::Item::new("identify", "Identify…").glyph(&icons::SEARCH));
        }
        rows.push(popover::Item::new("edit-metadata", "Edit metadata…").glyph(&icons::PENCIL));
        rows
    } else { Vec::new() };
    // Delete is ungated by lab/role as it behaved before the selection feature; CanDelete and
    // the confirmation dialog guard it. It is always the last group.
    let delete = if t.can_delete {
        vec![popover::Item::new("delete", "Delete from server…").glyph(&icons::TRASH).danger()]
    } else { Vec::new() };

    let mut out = Vec::new();
    let mut group = 0;
    for group_items in [play, go, marks] {
        if group_items.is_empty() { continue; }
        out.extend(group_items.into_iter().map(|r| r.group(group)));
        group += 1;
    }
    // Provider rows (collections/playlists) sit above Download; each change of their relative
    // group starts a new hairline group.
    let mut extra = crate::item_actions::rows(s, std::slice::from_ref(t));
    if matches!(place, Place::Collection(_)) {
        extra.push(popover::Item::new("remove-from-collection", "Remove from collection").glyph(&MINUS).group(1));
    }
    if !extra.is_empty() {
        let mut prev = extra.first().map(|r| r.group);
        for (i, r) in extra.into_iter().enumerate() {
            if i > 0 && Some(r.group) != prev { group += 1; }
            prev = Some(r.group);
            out.push(r.group(group));
        }
        group += 1;
    }
    for group_items in [downloading, admin, delete] {
        if group_items.is_empty() { continue; }
        out.extend(group_items.into_iter().map(|r| r.group(group)));
        group += 1;
    }
    out
}

/// Opens the menu at the pointer (an `on_secondary_press` handler calls this).
pub fn open(s: &mut State, t: Target, place: Place, press: PointerPress, tx: &mut Tx) {
    let rows = menu_rows(s, &t, place.clone());
    if rows.is_empty() { return; }
    crate::selection::prefetch_item(s, &t.id);
    let menu = popover::Menu::new("Menu", 160.0, popover::Anchor::Point(Vec2::new(press.x, press.y)), rows).instant();
    let action = if matches!(place, Place::Collection(_)) { crate::menu::Action::CardIn(t, place) } else { crate::menu::Action::Card(t) };
    crate::menu::open(s, menu, action, tx);
}

/// Opens the item's own actions against the detail page's "…" button, as a dropdown from it.
/// It shares [`items`] and [`pick`] with the card menus: only the place changes what is listed.
pub fn open_button(s: &mut State, t: Target, anchor: &str, tx: &mut Tx) {
    let rows = items(s, &t, Place::Detail, Vec::new());
    if rows.is_empty() { return; }
    crate::selection::prefetch_item(s, &t.id);
    let menu = popover::Menu::new("Actions", 256.0,
        popover::Anchor::Element { key: anchor.to_owned(), side: Side::Bottom, align: Align::End }, rows);
    crate::menu::open(s, menu, crate::menu::Action::Card(t), tx);
}

/// Opens a person page's "…" menu against its button.
pub fn open_person_button(s: &mut State, t: Target, anchor: &str, tx: &mut Tx) {
    let rows = items(s, &t, Place::Person, Vec::new());
    if rows.is_empty() { return; }
    let menu = popover::Menu::new("Actions", 240.0,
        popover::Anchor::Element { key: anchor.to_owned(), side: Side::Bottom, align: Align::End }, rows);
    crate::menu::open(s, menu, crate::menu::Action::Card(t), tx);
}

/// Runs the picked row's action. The menu dismisses itself in an instant commit (`menu::choose`),
/// so an action that edits the cards on screen asks for an animated commit of its own *after*
/// that: Rune matches keyed cards to their new rows and springs layouts only in an animated
/// commit, and the optimistic edit below is usually the only commit the change ever gets (the
/// server's answer normally equals it, so `load_home` leaves the rows alone). The menu's own
/// surface carries no exit transition, so it still disappears in this frame. The "Go to" rows
/// open a detail page for that same reason: an instant commit would mount it without its
/// entrance and without the card's poster flying into its poster.
pub fn pick(s: &mut State, t: &Target, id: &str, tx: &mut Tx) { pick_in(s, t, id, tx, None); }

pub fn pick_in(s: &mut State, t: &Target, id: &str, tx: &mut Tx, place: Option<&Place>) {
    if let Some(i) = id.strip_prefix("link:").and_then(|x| x.parse::<usize>().ok()) {
        if let Some((_, url)) = t.links.get(i) { let _ = tx.open_url(url.as_str()); }
        return;
    }
    if matches!(id, "show" | "season" | "details" | "watched" | "unwatched" | "favorite" | "unfavorite" | "remove-resume" | "remove-from-collection") { tx.animated(); }
    if t.kind == "Person" && matches!(id, "favorite" | "unfavorite") {
        crate::hubs::set_person_favorite(s, &t.id, id == "favorite");
        return;
    }
    match id {
        "play" => crate::playback::play(s, t.id.clone(), t.title.clone(), t.sub.clone(), if t.played { 0.0 } else { t.position }),
        "restart" => crate::playback::play(s, t.id.clone(), t.title.clone(), t.sub.clone(), 0.0),
        "show" => if let Some(it) = &t.item {
            // The series itself, at its first season (as its card would open).
            let series = Item {
                id: it.series_id.clone().unwrap_or_default(), kind: "Series".into(), title: it.title.clone(),
                image: it.image.clone(), backdrop: it.backdrop.clone(), logo: it.logo.clone(), ..Default::default()
            };
            crate::open_item(s, &series, Some(tx));
        },
        "season" | "details" => if let Some(it) = &t.item { crate::open_item(s, it, Some(tx)); },
        "watched" | "unwatched" => {
            let played = id == "watched";
            patch(s, &t.id, |p| { p.played = played; p.position = 0.0; p.progress = None; });
            if played { drop_from_resume(s, &t.id); }
            let path = format!("/UserPlayedItems/{}", t.id);
            write(s, if played { "POST" } else { "DELETE" }, path, None);
        }
        "favorite" | "unfavorite" => {
            let fav = id == "favorite";
            patch(s, &t.id, |p| p.favorite = fav);
            write(s, if fav { "POST" } else { "DELETE" }, format!("/UserFavoriteItems/{}", t.id), None);
        }
        "remove-resume" => {
            // The position goes back to the start; the item isn't marked watched.
            patch(s, &t.id, |p| { p.position = 0.0; p.progress = None; });
            drop_from_resume(s, &t.id);
            write(s, "POST", format!("/UserItems/{}/UserData", t.id), Some(json!({ "PlaybackPositionTicks": 0 })));
        }
        #[cfg(not(any(target_arch = "wasm32", target_os = "ios")))]
        "download" => download(s, t),
        #[cfg(not(any(target_arch = "wasm32", target_os = "ios")))]
        "pause-download" => dl::pause(s, &t.id),
        #[cfg(not(any(target_arch = "wasm32", target_os = "ios")))]
        "resume-download" => dl::resume(s, &t.id),
        #[cfg(not(any(target_arch = "wasm32", target_os = "ios")))]
        "delete-download" => dl::ask_delete(s, vec![t.id.clone()], t.name()),
        "delete" => if crate::admin::is_admin(s) { s.confirm_delete = Some(t.clone()); },
        "remove-from-collection" => if let Some(Place::Collection(cid)) = place {
            crate::media_lists::remove_from_collection_id(s, cid, &t.id);
        },
        // Copy, metadata, identify and the collection/playlist hooks share one implementation
        // with multi-selection.
        _ => { let _ = crate::selection::pick(s, std::slice::from_ref(t), id, tx); }
    }
}

/// Queues the download. A card knows too little for the downloads list (the episode's still
/// and number, the series' page), so its details are fetched first; an episode row has them.
#[cfg(not(any(target_arch = "wasm32", target_os = "ios")))]
pub(crate) fn download_entry(session: &api::Session, t: &Target) -> Result<dl::Entry, String> {
    if let Some((info, season, e)) = &t.series { return Ok(dl::episode(info, season.clone(), e)); }
    if t.kind != "Episode" { return Ok(dl::movie(&api::info(session, &t.id)?)); }
    let series = t.item.as_ref().and_then(|i| i.series_id.clone()).ok_or("This episode has no series.")?;
    let season = t.item.as_ref().and_then(|i| i.season_id.clone()).ok_or("This episode has no season.")?;
    let info = api::info(session, &series)?;
    let eps = api::episodes(session, &series, &season)?;
    let e = eps.iter().find(|e| e.id == t.id).ok_or("The episode is gone from the server.")?;
    Ok(dl::episode(&info, Some(season), e))
}

#[cfg(not(any(target_arch = "wasm32", target_os = "ios")))]
fn download(s: &mut State, t: &Target) {
    let Some(session) = s.session.clone() else { return };
    let target = t.clone();
    s.run(move || download_entry(&session, &target), |s, r| match r {
        Ok(entry) => dl::add(s, vec![entry]),
        Err(e) => {
            eprintln!("splice: download: {e}");
            crate::toast::action_failed(s, "Couldn't start the download");
        }
    });
}

/// The confirmation's Delete: off every list now, then off the server.
pub fn confirm_delete(s: &mut State) {
    let Some(t) = s.confirm_delete.take() else { return };
    let id = t.id.clone();
    if let Some(Load::Ready(rows)) = &mut s.home {
        for row in rows.iter_mut() { if let crate::HomeRow::Items { items, .. } = row { items.retain(|i| i.id != id); } }
    }
    for g in s.grids.values_mut() {
        if let Load::Ready(g) = g {
            let before = g.items.len();
            g.items.retain(|i| i.id != id);
            g.total -= before - g.items.len();
        }
    }
    for eps in s.episodes.values_mut() { eps.retain(|e| e.id != id); }
    for o in s.overlays.iter_mut() {
        if let crate::Overlay::Item(d) = o {
            for e in d.episodes.values_mut() { if let Load::Ready(eps) = e { eps.retain(|e| e.id != id); } }
        }
    }
    if s.top_item().is_some_and(|d| d.id == id) { crate::close_detail(s); }
    write(s, "DELETE", format!("/Items/{id}"), None);
}

/// Headless scene helper: opens the card menu fully formed at a fixed point.
pub fn open_headless(s: &mut State, t: Target, place: Place) {
    let rows = menu_rows(s, &t, place.clone());
    if rows.is_empty() { return; }
    let menu = popover::Menu::new("Menu", 180.0, popover::Anchor::Point(Vec2::new(360.0, 240.0)), rows).instant();
    let action = if matches!(place, Place::Collection(_)) { crate::menu::Action::CardIn(t, place) } else { crate::menu::Action::Card(t) };
    s.menu = Some(crate::menu::Open { menu, action, target_card: None });
}

/// Headless scene helper: opens an item detail page's "…" menu against its button.
pub fn open_detail_menu_headless(s: &mut State, t: Target) {
    let rows = items(s, &t, Place::Detail, Vec::new());
    if rows.is_empty() { return; }
    let menu = popover::Menu::new("Actions", 256.0,
        popover::Anchor::Element { key: "detail/more".into(), side: Side::Bottom, align: Align::End }, rows);
    s.menu = Some(crate::menu::Open { menu, action: crate::menu::Action::Card(t), target_card: None });
}

/// The user data the menu changes, on a card or an episode row.
#[derive(Clone, Copy)]
pub(crate) struct Marks { pub played: bool, pub favorite: bool, pub position: f64, pub progress: Option<f64> }

/// The first copy of item `id`'s marks on screen, for optimistic rollback.
pub(crate) fn marks_of(s: &State, id: &str) -> Option<Marks> {
    let from_item = |i: &Item| (i.id == id).then_some(Marks { played: i.played, favorite: i.favorite, position: i.position, progress: i.progress });
    if let Some(Load::Ready(rows)) = &s.home {
        for row in rows { if let crate::HomeRow::Items { items, .. } = row { if let Some(m) = items.iter().find_map(from_item) { return Some(m); } } }
    }
    for g in s.grids.values() {
        if let Load::Ready(g) = g && let Some(m) = g.items.iter().find_map(from_item) { return Some(m); }
    }
    let from_ep = |e: &Episode| (e.id == id).then_some(Marks { played: e.played, favorite: e.favorite, position: e.resume, progress: e.progress });
    for eps in s.episodes.values() { if let Some(m) = eps.iter().find_map(from_ep) { return Some(m); } }
    for o in &s.overlays {
        if let crate::Overlay::Item(d) = o {
            for e in d.episodes.values() { if let Load::Ready(eps) = e && let Some(m) = eps.iter().find_map(from_ep) { return Some(m); } }
        }
    }
    if let Some(i) = s.infos.get(id) {
        return Some(Marks { played: i.played, favorite: i.favorite, position: i.resume, progress: None });
    }
    for o in &s.overlays {
        if let crate::Overlay::Item(d) = o && let Load::Ready(i) = &d.info && i.id == id {
            return Some(Marks { played: i.played, favorite: i.favorite, position: i.resume, progress: None });
        }
    }
    None
}

/// Puts stored marks back on every copy of `id` (a failed optimistic edit's rollback).
pub(crate) fn apply_marks(s: &mut State, id: &str, m: Marks) {
    patch(s, id, |p| {
        p.played = m.played;
        p.favorite = m.favorite;
        p.position = m.position;
        p.progress = m.progress;
    });
}

/// Applies `f` to every copy of item `id` on screen and in memory.
pub(crate) fn patch(s: &mut State, id: &str, f: impl Fn(&mut Marks)) {
    let mut on_item = |i: &mut Item| {
        if i.id != id { return; }
        let mut m = Marks { played: i.played, favorite: i.favorite, position: i.position, progress: i.progress };
        f(&mut m);
        (i.played, i.favorite, i.position, i.progress) = (m.played, m.favorite, m.position, m.progress);
    };
    if let Some(Load::Ready(rows)) = &mut s.home {
        for row in rows.iter_mut() { if let crate::HomeRow::Items { items, .. } = row { items.iter_mut().for_each(&mut on_item); } }
    }
    for g in s.grids.values_mut() {
        if let Load::Ready(g) = g { g.items.iter_mut().for_each(&mut on_item); }
    }
    s.filters.patch_cached(&mut on_item);
    let on_episode = |e: &mut Episode| {
        if e.id != id { return; }
        let mut m = Marks { played: e.played, favorite: e.favorite, position: e.resume, progress: e.progress };
        f(&mut m);
        (e.played, e.favorite, e.resume, e.progress) = (m.played, m.favorite, m.position, m.progress);
    };
    for eps in s.episodes.values_mut() { eps.iter_mut().for_each(&on_episode); }
    for o in s.overlays.iter_mut() {
        if let crate::Overlay::Item(d) = o {
            for e in d.episodes.values_mut() { if let Load::Ready(eps) = e { eps.iter_mut().for_each(&on_episode); } }
        }
    }
    // A movie's page resumes from where its card now says, and its own menu toggles the marks.
    let resume = |info: &mut api::Info| if info.id == id {
        let mut m = Marks { played: info.played, favorite: info.favorite, position: info.resume, progress: None };
        f(&mut m);
        (info.played, info.favorite, info.resume) = (m.played, m.favorite, m.position);
    };
    if let Some(i) = s.infos.get_mut(id) { resume(i); }
    for o in s.overlays.iter_mut() {
        if let crate::Overlay::Item(d) = o && let Load::Ready(i) = &mut d.info { resume(i); }
    }
}

pub(crate) fn drop_from_resume(s: &mut State, id: &str) {
    if let Some(Load::Ready(rows)) = &mut s.home {
        for row in rows.iter_mut() {
            if let crate::HomeRow::Items { title, items } = row && title == CONTINUE_WATCHING { items.retain(|i| i.id != id); }
        }
    }
}

/// Refetches everything a server write can change: Home (Continue Watching, Next Up), the open
/// page and the shown grid. Bulk actions call this once after their requests settle.
pub(crate) fn refresh_after_write(s: &mut State) {
    s.fresh.clear();
    crate::filters::invalidate(s);
    crate::load_home(s, true);
    if s.tab != Tab::Home { crate::load_grid(s, true); }
    crate::refresh_after_playback(s);
}

/// Tells the server, then refetches what it changed: Home (Continue Watching, Next Up), the
/// open page and the shown grid. Everything else refetches on its next visit.
fn write(s: &mut State, method: &'static str, path: String, body: Option<serde_json::Value>) {
    let Some(session) = s.session.clone() else { return };
    s.run(move || api::send(&session, method, &path, body), |s, r| {
        if let Err(e) = r { eprintln!("splice: {e}"); }
        refresh_after_write(s);
    });
}

/// The Delete from server confirmation, in the window's overlay layer.
pub fn confirm(s: &State, ui: &crate::view::Ui, layer: &mut Vec<El>) {
    let Some(t) = &s.confirm_delete else { return };
    let what = match t.kind.as_str() { "Series" => "the whole show, every season and episode,", "Season" => "the whole season", _ => "the file" };
    let footer = row().gap(8.0).justify_end()
        .child(Button::new("Cancel").variant(ButtonVariant::Ghost)
            .on_press(|s: &mut State| s.confirm_delete = None).build(&ui.k).key("server-delete/cancel"))
        .child(Button::new("Delete").variant(ButtonVariant::Danger)
            .on_press(|s: &mut State| confirm_delete(s)).build(&ui.k).key("server-delete/delete"));
    layer.push(crate::dialog_modal::build(ui, crate::dialog_modal::Modal {
        key: "server-delete/confirm",
        title: format!("Delete “{}” from the server?", t.name()),
        subtitle: None, width: 420.0, max_height: ui.h * 0.8,
        body: rune::text(format!("This removes {what} from the server, for everyone. It can't be undone."))
            .font(crate::view::BODY).color(ui.t.text_secondary).wrap(),
        footer: Some(footer),
        on_close: |s: &mut State, _: &mut Tx| s.confirm_delete = None,
    }));
}
