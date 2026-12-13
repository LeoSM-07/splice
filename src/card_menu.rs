//! Right-click menus on cards (Home rows, library grids) and episode rows: play or resume, go to
//! the show / season / page, watched and favourite marks, Remove from Continue Watching, and
//! Delete from server behind a confirmation dialog. Menus are Rune's native pop-up menus
//! (`NSMenu` on macOS), so their glyphs are SF Symbols names.
//!
//! An action changes what's on screen at once (rows, progress, watched state), then the server
//! is told and the affected cached answers refetch in the background.

use crate::api::{self, Episode, Item};
use crate::{Load, State, Tab};
use rune::{El, PointerPress, PopupItem, PopupMenu, Tx, col, text};
use rune_kit_core::{Button, ButtonVariant, Dialog, Kit};
use serde_json::json;

pub const CONTINUE_WATCHING: &str = "Continue Watching";

/// Where the menu opens, which decides a few of its items.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Place {
    /// A card in a Home row or a grid; `true` in Continue Watching.
    Card(bool),
    /// An episode row on its series' page (already there, so no "Go to").
    Episode,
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
}

impl Target {
    pub fn item(it: &Item) -> Target {
        Target {
            id: it.id.clone(), kind: it.kind.clone(), title: it.title.clone(), sub: it.sub.clone(),
            played: it.played, favorite: it.favorite, position: it.position, can_delete: it.can_delete,
            item: Some(it.clone()),
        }
    }

    pub fn episode(e: &Episode, series: &str) -> Target {
        Target {
            id: e.id.clone(), kind: "Episode".into(), title: series.into(), sub: e.title.clone(),
            played: e.played, favorite: e.favorite, position: e.resume, can_delete: e.can_delete, item: None,
        }
    }

    /// The display name, for the delete dialog.
    pub fn name(&self) -> String {
        if self.kind == "Episode" && !self.sub.is_empty() { self.sub.clone() } else { self.title.clone() }
    }
}

fn playable(kind: &str) -> bool { matches!(kind, "Movie" | "Episode" | "Video" | "MusicVideo") }

fn menu(t: &Target, place: Place) -> PopupMenu {
    let mut m = PopupMenu::new();
    let mut groups = 0;
    let mut group = |m: PopupMenu, items: Vec<PopupItem>| {
        if items.is_empty() { return m; }
        let m = if groups > 0 { m.separator() } else { m };
        groups += 1;
        m.items(items)
    };

    let resume = if t.played { 0.0 } else { t.position };
    let play = if !playable(&t.kind) { vec![] } else if resume > 0.0 {
        vec![
            PopupItem::new("play", format!("Resume from {}", crate::playback::clock(resume))).symbol("play"),
            PopupItem::new("restart", "Play from beginning").symbol("arrow.counterclockwise"),
        ]
    } else {
        vec![PopupItem::new("play", "Play").symbol("play")]
    };
    m = group(m, play);

    let mut go = vec![];
    if let (Some(it), false) = (&t.item, place == Place::Episode) {
        if it.kind == "Episode" {
            if it.series_id.is_some() { go.push(PopupItem::new("show", "Go to show").symbol("tv")); }
            if it.season_id.is_some() {
                let season = it.season_name.clone().unwrap_or_else(|| "season".into());
                go.push(PopupItem::new("season", format!("Go to {season}")).symbol("square.stack"));
            }
        } else if matches!(it.kind.as_str(), "Movie" | "Series") {
            go.push(PopupItem::new("details", "Go to details").symbol("info.circle"));
        }
    }
    m = group(m, go);

    let mut marks = vec![
        if t.played { PopupItem::new("unwatched", "Mark as unwatched").symbol("eye.slash") }
        else { PopupItem::new("watched", "Mark as watched").symbol("checkmark.circle") },
        if t.favorite { PopupItem::new("unfavorite", "Remove from favorites").symbol("heart.slash") }
        else { PopupItem::new("favorite", "Add to favorites").symbol("heart") },
    ];
    if place == Place::Card(true) {
        marks.push(PopupItem::new("remove-resume", "Remove from Continue Watching").symbol("minus.circle"));
    }
    m = group(m, marks);

    if t.can_delete {
        m = group(m, vec![PopupItem::new("delete", "Delete from server…").symbol("trash").destructive(true)]);
    }
    m
}

/// Opens the menu at the pointer (an `on_secondary_press` handler calls this).
pub fn open(t: Target, place: Place, press: PointerPress, tx: &mut Tx) {
    tx.popup_menu(menu(&t, place), press, move |s: &mut State, picked, _| {
        if let Some(id) = picked { pick(s, &t, id); }
    });
}

pub fn pick(s: &mut State, t: &Target, id: &str) {
    match id {
        "play" => crate::playback::play(s, t.id.clone(), t.title.clone(), t.sub.clone(), if t.played { 0.0 } else { t.position }),
        "restart" => crate::playback::play(s, t.id.clone(), t.title.clone(), t.sub.clone(), 0.0),
        "show" => if let Some(it) = &t.item {
            // The series itself, at its first season (as its card would open).
            let series = Item {
                id: it.series_id.clone().unwrap_or_default(), kind: "Series".into(), title: it.title.clone(),
                image: it.image.clone(), backdrop: it.backdrop.clone(), logo: it.logo.clone(), ..Default::default()
            };
            crate::open_item(s, &series);
        },
        "season" | "details" => if let Some(it) = &t.item { crate::open_item(s, it); },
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
        "delete" => s.confirm_delete = Some(t.clone()),
        _ => {}
    }
}

/// The confirmation's Delete: off every list now, then off the server.
pub fn confirm_delete(s: &mut State) {
    let Some(t) = s.confirm_delete.take() else { return };
    let id = t.id.clone();
    if let Some(Load::Ready(rows)) = &mut s.home {
        for (_, items) in rows.iter_mut() { items.retain(|i| i.id != id); }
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
        for (_, items) in rows.iter_mut() { items.iter_mut().for_each(&mut on_item); }
    }
    for g in s.grids.values_mut() {
        if let Load::Ready(g) = g { g.items.iter_mut().for_each(&mut on_item); }
    }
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
    // A movie's page resumes from where its card now says.
    let resume = |info: &mut api::Info| if info.id == id {
        let mut m = Marks { played: false, favorite: false, position: info.resume, progress: None };
        f(&mut m);
        info.resume = m.position;
    };
    if let Some(i) = s.infos.get_mut(id) { resume(i); }
    if let Some(d) = &mut s.detail && let Load::Ready(i) = &mut d.info { resume(i); }
}

fn drop_from_resume(s: &mut State, id: &str) {
    if let Some(Load::Ready(rows)) = &mut s.home {
        for (title, items) in rows.iter_mut() {
            if title == CONTINUE_WATCHING { items.retain(|i| i.id != id); }
        }
    }
}

/// Tells the server, then refetches what it changed: Home (Continue Watching, Next Up), the
/// open page and the shown grid. Everything else refetches on its next visit.
fn write(s: &mut State, method: &'static str, path: String, body: Option<serde_json::Value>) {
    let Some(session) = s.session.clone() else { return };
    s.run(move || api::send(&session, method, &path, body), |s, r| {
        if let Err(e) = r { eprintln!("playa: {e}"); }
        s.fresh.clear();
        crate::load_home(s, true);
        if s.tab != Tab::Home { crate::load_grid(s, true); }
        crate::refresh_after_playback(s);
    });
}

/// The delete confirmation, as a layer over the window (empty when it's closed).
pub fn confirm_layer(s: &State, k: &Kit, secondary: rune::Color) -> Vec<El> {
    let mut layer = Vec::new();
    let Some(t) = &s.confirm_delete else { return layer };
    let what = match t.kind.as_str() { "Series" => "the whole show, every season and episode,", "Season" => "the whole season", _ => "the file" };
    let footer = rune::row().w_full().gap(8.0).justify_end()
        .child(Button::new("Cancel").on_press(|s: &mut State| s.confirm_delete = None).build(k).key("confirm/cancel"))
        .child(Button::new("Delete").variant(ButtonVariant::Danger).on_press(|s: &mut State| confirm_delete(s)).build(k).key("confirm/delete"));
    Dialog::new("confirm-delete", format!("Delete “{}”?", t.name()))
        .open(true)
        .width(400.0)
        .fit()
        .close_button(false)
        .child(col().w_full().child(text(format!("This removes {what} from the server, for everyone. It can't be undone."))
            .font(rune::tok::TextStyle::new(13.5, 400.0)).color(secondary).wrap()))
        .footer(footer)
        .on_close(|s: &mut State| s.confirm_delete = None)
        .build(k, &mut layer);
    layer
}
