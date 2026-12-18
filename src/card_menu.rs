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
use rune_kit_core::{Button, ButtonVariant, Dialog, Kit};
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
    item: Option<Item>,
    /// An episode row's series and season, which its download needs.
    #[cfg_attr(any(target_arch = "wasm32", target_os = "ios"), allow(dead_code))]
    series: Option<(Info, Option<String>, Episode)>,
    /// The full info of a detail page's item, for the Add to collection/playlist pickers.
    info: Option<Info>,
}

impl Target {
    pub fn item(it: &Item) -> Target {
        Target {
            id: it.id.clone(), kind: it.kind.clone(), title: it.title.clone(), sub: it.sub.clone(),
            played: it.played, favorite: it.favorite, position: it.position, can_delete: it.can_delete,
            item: Some(it.clone()), series: None, info: None,
        }
    }

    pub fn episode(e: &Episode, info: &Info, season_id: Option<String>) -> Target {
        Target {
            id: e.id.clone(), kind: "Episode".into(), title: info.title.clone(), sub: e.title.clone(),
            played: e.played, favorite: e.favorite, position: e.resume, can_delete: e.can_delete, item: None,
            series: Some((info.clone(), season_id, e.clone())), info: Some(info.clone()),
        }
    }

    /// The item a detail page itself shows. It carries no card: the page is already open, so
    /// none of the menu's navigation rows apply.
    pub fn detail(info: &Info) -> Target {
        Target {
            id: info.id.clone(), kind: info.kind.clone(), title: info.title.clone(), sub: info.year.clone(),
            played: info.played, favorite: info.favorite, position: info.resume, can_delete: info.can_delete,
            item: None, series: None, info: Some(info.clone()),
        }
    }

    /// The display name, for the delete dialog.
    pub fn name(&self) -> String {
        if self.kind == "Episode" && !self.sub.is_empty() { self.sub.clone() } else { self.title.clone() }
    }

    /// The item(s) the Add to collection/playlist pickers act on. Card menus already carry
    /// the card; an episode row or a detail page fills the same fields from what it knows.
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
}

fn playable(kind: &str) -> bool { matches!(kind, "Movie" | "Episode" | "Video" | "MusicVideo") }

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

/// The menu's rows, in the same order (and groups) as the old native menu had. `group` separates
/// a row from the one before with a hairline in the shared menu renderer.
fn items(t: &Target, place: Place, downloading: Vec<popover::Item>) -> Vec<popover::Item> {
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

    // Collection and playlist membership: the same pickers the detail page's "…" menu opens.
    let mut lists = vec![
        popover::Item::new("add-collection", "Add to collection…").glyph(&icons::COLLECTION),
        popover::Item::new("add-playlist", "Add to playlist…").glyph(&icons::LIST),
    ];
    if matches!(place, Place::Collection(_)) {
        lists.push(popover::Item::new("remove-from-collection", "Remove from collection").glyph(&MINUS));
    }

    // The action row already has the detail page's own Download control.
    let downloading = if detail { Vec::new() } else { downloading };
    // This Mac's copy, as it stands (none of it in the web build).
    let del = if t.can_delete { vec![popover::Item::new("delete", "Delete from server…").glyph(&icons::TRASH).danger()] } else { vec![] };

    let mut out = Vec::new();
    let mut group = 0;
    for group_items in [play, go, lists, marks, downloading, del] {
        if group_items.is_empty() { continue; }
        out.extend(group_items.into_iter().map(|r| r.group(group)));
        group += 1;
    }
    out
}

/// Opens the menu at the pointer (an `on_secondary_press` handler calls this).
pub fn open(s: &mut State, t: Target, place: Place, press: PointerPress, tx: &mut Tx) {
    let rows = items(&t, place.clone(), download_rows(s, &t));
    if rows.is_empty() { return; }
    let menu = popover::Menu::new("Menu", 160.0, popover::Anchor::Point(Vec2::new(press.x, press.y)), rows).instant();
    let action = if matches!(place, Place::Collection(_)) { crate::menu::Action::CardIn(t, place) } else { crate::menu::Action::Card(t) };
    crate::menu::open(s, menu, action, tx);
}

/// Opens the item's own actions against the detail page's "…" button, as a dropdown from it.
/// It shares [`items`] and [`pick`] with the card menus: only the place changes what is listed.
pub fn open_button(s: &mut State, t: Target, anchor: &str, tx: &mut Tx) {
    let rows = items(&t, Place::Detail, Vec::new());
    if rows.is_empty() { return; }
    let menu = popover::Menu::new("Actions", 256.0,
        popover::Anchor::Element { key: anchor.to_owned(), side: Side::Bottom, align: Align::End }, rows);
    crate::menu::open(s, menu, crate::menu::Action::Card(t), tx);
}

/// Headless scene helper: opens the card menu fully formed at a fixed point.
pub fn open_headless(s: &mut State, t: Target, place: Place) {
    let rows = items(&t, place.clone(), Vec::new());
    if rows.is_empty() { return; }
    let menu = popover::Menu::new("Menu", 180.0, popover::Anchor::Point(Vec2::new(360.0, 240.0)), rows).instant();
    let action = if matches!(place, Place::Collection(_)) { crate::menu::Action::CardIn(t, place) } else { crate::menu::Action::Card(t) };
    s.menu = Some(crate::menu::Open { menu, action });
}

/// Headless scene helper: opens an item detail page's "…" menu against its button.
pub fn open_detail_menu_headless(s: &mut State, t: Target) {
    let rows = items(&t, Place::Detail, Vec::new());
    if rows.is_empty() { return; }
    let menu = popover::Menu::new("Actions", 256.0,
        popover::Anchor::Element { key: "detail/more".into(), side: Side::Bottom, align: Align::End }, rows);
    s.menu = Some(crate::menu::Open { menu, action: crate::menu::Action::Card(t) });
}

/// Runs the picked row's action. The menu dismisses itself in an instant commit (`menu::choose`),
/// so an action that edits the cards on screen asks for an animated commit of its own *after*
/// that: Rune matches keyed cards to their new rows and springs layouts only in an animated
/// commit, and the optimistic edit below is usually the only commit the change ever gets (the
/// server's answer normally equals it, so `load_home` leaves the rows alone). The menu's own
/// surface carries no exit transition, so it still disappears in this frame. The "Go to" rows
/// open a detail page for that same reason: an instant commit would mount it without its
/// entrance and without the card's poster flying into its poster.
pub fn pick(s: &mut State, t: &Target, id: &str, tx: &mut Tx) {
    pick_in(s, t, id, tx, None);
}

/// The same pick, knowing where the menu opened (so a card on a collection page can remove
/// itself from that collection).
pub fn pick_in(s: &mut State, t: &Target, id: &str, tx: &mut Tx, place: Option<&Place>) {
    if matches!(id, "show" | "season" | "details" | "watched" | "unwatched" | "favorite" | "unfavorite" | "remove-resume" | "add-collection" | "add-playlist" | "remove-from-collection") { tx.animated(); }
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
        "delete" => s.confirm_delete = Some(t.clone()),
        "add-collection" => crate::media_lists::open_add_picker(s, crate::media_lists::Kind::Collection, t.picker_items()),
        "add-playlist" => crate::media_lists::open_add_picker(s, crate::media_lists::Kind::Playlist, t.picker_items()),
        "remove-from-collection" => if let Some(crate::card_menu::Place::Collection(cid)) = place {
            crate::media_lists::remove_from_collection_id(s, cid, &t.id);
        },
        _ => {}
    }
}

/// Queues the download. A card knows too little for the downloads list (the episode's still
/// and number, the series' page), so its details are fetched first; an episode row has them.
#[cfg(not(any(target_arch = "wasm32", target_os = "ios")))]
fn download(s: &mut State, t: &Target) {
    if let Some((info, season, e)) = &t.series { return dl::add(s, vec![dl::episode(info, season.clone(), e)]); }
    let Some(session) = s.session.clone() else { return };
    let (id, kind) = (t.id.clone(), t.kind.clone());
    let (series, season) = t.item.as_ref().map(|i| (i.series_id.clone(), i.season_id.clone())).unwrap_or_default();
    s.run(move || {
        if kind != "Episode" { return Ok(dl::movie(&api::info(&session, &id)?)); }
        let series = series.ok_or("This episode has no series.")?;
        let season = season.ok_or("This episode has no season.")?;
        let info = api::info(&session, &series)?;
        let eps = api::episodes(&session, &series, &season)?;
        let e = eps.iter().find(|e| e.id == id).ok_or("The episode is gone from the server.")?;
        Ok(dl::episode(&info, Some(season), e))
    }, |s, r| match r {
        Ok(entry) => dl::add(s, vec![entry]),
        Err(e) => eprintln!("splice: download: {e}"),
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
    if let Some(d) = &mut s.detail {
        for e in d.episodes.values_mut() { if let Load::Ready(eps) = e { eps.retain(|e| e.id != id); } }
    }
    if s.detail.as_ref().is_some_and(|d| d.id == id) { crate::close_detail(s); }
    write(s, "DELETE", format!("/Items/{id}"), None);
}

/// The user data the menu changes, on a card or an episode row.
struct Marks { played: bool, favorite: bool, position: f64, progress: Option<f64> }

/// Applies `f` to every copy of item `id` on screen and in memory.
fn patch(s: &mut State, id: &str, f: impl Fn(&mut Marks)) {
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
    if let Some(d) = &mut s.detail {
        for e in d.episodes.values_mut() { if let Load::Ready(eps) = e { eps.iter_mut().for_each(&on_episode); } }
    }
    // A movie's page resumes from where its card now says, and its own menu toggles the marks.
    let resume = |info: &mut api::Info| if info.id == id {
        let mut m = Marks { played: info.played, favorite: info.favorite, position: info.resume, progress: None };
        f(&mut m);
        (info.played, info.favorite, info.resume) = (m.played, m.favorite, m.position);
    };
    if let Some(i) = s.infos.get_mut(id) { resume(i); }
    if let Some(d) = &mut s.detail && let Load::Ready(i) = &mut d.info { resume(i); }
}

fn drop_from_resume(s: &mut State, id: &str) {
    if let Some(Load::Ready(rows)) = &mut s.home {
        for row in rows.iter_mut() {
            if let crate::HomeRow::Items { title, items } = row && title == CONTINUE_WATCHING { items.retain(|i| i.id != id); }
        }
    }
}

/// Tells the server, then refetches what it changed: Home (Continue Watching, Next Up), the
/// open page and the shown grid. Everything else refetches on its next visit.
fn write(s: &mut State, method: &'static str, path: String, body: Option<serde_json::Value>) {
    let Some(session) = s.session.clone() else { return };
    s.run(move || api::send(&session, method, &path, body), |s, r| {
        if let Err(e) = r { eprintln!("splice: {e}"); }
        s.fresh.clear();
        crate::filters::invalidate(s);
        crate::load_home(s, true);
        if s.tab != Tab::Home { crate::load_grid(s, true); }
        crate::refresh_after_playback(s);
    });
}

/// The Delete from server confirmation, in the window's overlay layer (as the downloads one).
pub fn confirm(s: &State, k: &Kit, layer: &mut Vec<El>) {
    let Some(t) = &s.confirm_delete else { return };
    let what = match t.kind.as_str() { "Series" => "the whole show, every season and episode,", "Season" => "the whole season", _ => "the file" };
    let actions = row().w_full().padding(16.0).gap(8.0).justify_end()
        .child(Button::new("Cancel").variant(ButtonVariant::Ghost).on_press(|s: &mut State| s.confirm_delete = None).build(k).key("server-delete/cancel"))
        .child(Button::new("Delete from Server").variant(ButtonVariant::Danger).on_press(|s: &mut State| confirm_delete(s)).build(k).key("server-delete/delete"));
    Dialog::new("server-delete/confirm", format!("Delete “{}” from the server?", t.name()))
        .description(format!("This removes {what} from the server, for everyone. It can't be undone."))
        .width(420.0).fit().open(true)
        .on_close(|s: &mut State| s.confirm_delete = None).child(actions).build(k, layer);
}
