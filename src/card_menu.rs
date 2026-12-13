//! Right-click menus on cards (Home rows, library grids) and episode rows: play or resume, go to
//! the show / season / page, watched and favourite marks, Remove from Continue Watching, and
//! Download / its pause, resume or delete, and Delete from server behind a confirmation dialog.
//!
//! The menu is an in-app popover, not a native one: a themed surface on a window-sized scrim,
//! built from Rune `El`s. It opens at the pointer, grows in on the app's popup spring, follows the
//! pointer and the arrow keys, picks with Return, and closes on Escape or a press outside. An
//! action changes what's on screen at once, then the server is told and the affected cached
//! answers refetch in the background.

use crate::api::{self, Episode, Info, Item};
use crate::downloads::{self as dl, Status};
use crate::icons;
use crate::popover::{self, Nav};
use crate::view::{Ui, pop_transition};
use crate::{Load, State, Tab};
use rune::{El, Icon, KeyEvent, PointerPress, Tx, Vec2, col, row};
use rune_kit_core::{Button, ButtonVariant, Dialog, Kit};
use rune_kit_core::glyphs::{CIRCLE_CHECK, CLOCK, EYE_OFF, INFO, MINUS, STAR, STAR_FILLED};
use serde_json::json;

pub const CONTINUE_WATCHING: &str = "Continue Watching";

const MENU: &str = "card/menu";
const SCRIM: &str = "card/scrim";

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
    /// An episode row's series and season, which its download needs.
    series: Option<(Info, Option<String>, Episode)>,
}

impl Target {
    pub fn item(it: &Item) -> Target {
        Target {
            id: it.id.clone(), kind: it.kind.clone(), title: it.title.clone(), sub: it.sub.clone(),
            played: it.played, favorite: it.favorite, position: it.position, can_delete: it.can_delete,
            item: Some(it.clone()), series: None,
        }
    }

    pub fn episode(e: &Episode, info: &Info, season_id: Option<String>) -> Target {
        Target {
            id: e.id.clone(), kind: "Episode".into(), title: info.title.clone(), sub: e.title.clone(),
            played: e.played, favorite: e.favorite, position: e.resume, can_delete: e.can_delete, item: None,
            series: Some((info.clone(), season_id, e.clone())),
        }
    }

    /// The display name, for the delete dialog.
    pub fn name(&self) -> String {
        if self.kind == "Episode" && !self.sub.is_empty() { self.sub.clone() } else { self.title.clone() }
    }
}

fn playable(kind: &str) -> bool { matches!(kind, "Movie" | "Episode" | "Video" | "MusicVideo") }

/// One row of the popover. `group` separates it from the group before with a hairline.
struct Row {
    id: &'static str,
    label: String,
    glyph: &'static Icon,
    danger: bool,
    group: usize,
}

impl Row {
    fn new(id: &'static str, label: impl Into<String>, glyph: &'static Icon) -> Self {
        Row { id, label: label.into(), glyph, danger: false, group: 0 }
    }
    fn danger(mut self) -> Self { self.danger = true; self }
}

/// The open menu: what it acts on, where it opened and which row is lit (by pointer or keys).
pub struct Open {
    target: Target,
    place: Place,
    at: Vec2,
    lit: Option<usize>,
}

/// The menu's rows, in the same order (and groups) as the old native menu had.
fn rows(t: &Target, place: Place, download: Option<Status>) -> Vec<Row> {
    let resume = if t.played { 0.0 } else { t.position };
    let play = if !playable(&t.kind) { vec![] } else if resume > 0.0 {
        vec![
            Row::new("play", format!("Resume from {}", crate::playback::clock(resume)), &CLOCK),
            Row::new("restart", "Play from beginning", &icons::REFRESH),
        ]
    } else {
        vec![Row::new("play", "Play", &icons::PLAY)]
    };

    let mut go = vec![];
    if let (Some(it), false) = (&t.item, place == Place::Episode) {
        if it.kind == "Episode" {
            if it.series_id.is_some() { go.push(Row::new("show", "Go to show", &icons::TV)); }
            if it.season_id.is_some() {
                let season = it.season_name.clone().unwrap_or_else(|| "season".into());
                go.push(Row::new("season", format!("Go to {season}"), &icons::FILM));
            }
        } else if matches!(it.kind.as_str(), "Movie" | "Series") {
            go.push(Row::new("details", "Go to details", &INFO));
        }
    }

    let mut marks = vec![
        if t.played { Row::new("unwatched", "Mark as unwatched", &EYE_OFF) }
        else { Row::new("watched", "Mark as watched", &CIRCLE_CHECK) },
        if t.favorite { Row::new("unfavorite", "Remove from favorites", &STAR) }
        else { Row::new("favorite", "Add to favorites", &STAR_FILLED) },
    ];
    if place == Place::Card(true) {
        marks.push(Row::new("remove-resume", "Remove from Continue Watching", &MINUS));
    }

    // This Mac's copy, as it stands.
    let trash = || Row::new("delete-download", "Delete download", &icons::TRASH).danger();
    let downloading = if !playable(&t.kind) { vec![] } else { match download {
        None => vec![Row::new("download", "Download", &icons::DOWNLOAD)],
        Some(Status::Queued | Status::Downloading) => vec![Row::new("pause-download", "Pause download", &icons::PAUSE), trash()],
        Some(Status::Paused) => vec![Row::new("resume-download", "Resume download", &icons::REFRESH), trash()],
        Some(Status::Failed) => vec![Row::new("resume-download", "Retry download", &icons::REFRESH), trash()],
        Some(Status::Done) => vec![trash()],
    } };

    let del = if t.can_delete { vec![Row::new("delete", "Delete from server…", &icons::TRASH).danger()] } else { vec![] };

    let mut out = Vec::new();
    let mut group = 0;
    for items in [play, go, marks, downloading, del] {
        if items.is_empty() { continue; }
        out.extend(items.into_iter().map(|mut r| { r.group = group; r }));
        group += 1;
    }
    out
}

/// Opens the menu at the pointer (an `on_secondary_press` handler calls this).
pub fn open(s: &mut State, t: Target, place: Place, press: PointerPress, tx: &mut Tx) {
    let download = s.dl.get(&t.id).map(|e| e.status);
    if rows(&t, place, download).is_empty() { return; }
    s.card_menu = Some(Open { target: t, place, at: Vec2::new(press.x, press.y), lit: None });
    popover::opening(tx);
    // Focus moves onto the surface (no ring), so its keys work; nothing is lit until the pointer
    // or an arrow lights a row.
    tx.focus_when_shown(MENU, false);
}

fn close(s: &mut State, tx: &mut Tx) {
    s.card_menu = None;
    popover::closing(tx);
}

fn on_key(s: &mut State, ev: &KeyEvent, tx: &mut Tx) -> bool {
    let Some(nav) = popover::nav(ev) else { return false };
    let Some(m) = s.card_menu.as_ref() else { return false };
    let (target, place) = (m.target.clone(), m.place);
    let len = rows(&target, place, s.dl.get(&target.id).map(|e| e.status)).len();
    match nav {
        Nav::Step(step) => {
            tx.instant();
            if let Some(open) = s.card_menu.as_mut() { open.lit = Some(popover::cycle(len, open.lit, step)); }
        }
        Nav::Choose => {
            let Some(i) = s.card_menu.as_ref().and_then(|m| m.lit) else { return false };
            let Some(id) = rows(&target, place, s.dl.get(&target.id).map(|e| e.status)).get(i).map(|r| r.id) else { return false };
            let id = id.to_string();
            close(s, tx);
            pick(s, &target, &id);
        }
        Nav::Close | Nav::Leave => close(s, tx),
    }
    true
}

/// The menu's scrim and themed surface, in the window's overlay layer.
pub fn render(s: &State, ui: &Ui, layer: &mut Vec<El>) {
    let Some(m) = &s.card_menu else { return };
    let t = &ui.t;
    let items = rows(&m.target, m.place, s.dl.get(&m.target.id).map(|e| e.status));
    if items.is_empty() { return; }

    let w = 256.0f32;
    let groups = items.last().map(|r| r.group + 1).unwrap_or(0);
    let h = popover::INSET * 2.0 + items.len() as f32 * popover::ROW_H
        + groups.saturating_sub(1) as f32 * (popover::INSET * 2.0 + 1.0);
    // Open out of the pointer, flipped back inside the window if it's near an edge.
    let x = m.at.x.clamp(8.0, (ui.w - w - 8.0).max(8.0));
    let y = m.at.y.clamp(8.0, (ui.h - h - 8.0).max(8.0));

    let target = m.target.clone();
    let mut body = col().w_full();
    for (i, r) in items.iter().enumerate() {
        if i > 0 && r.group != items[i - 1].group { body = body.child(popover::divider(t)); }
        let ink = if r.danger { ui.danger() } else { t.text };
        let id = r.id;
        let target = target.clone();
        body = body.child(popover::option(t, format!("card-menu/row/{i}"), &r.label,
            Some(popover::glyph(r.glyph, ink)), m.lit == Some(i), r.danger.then_some(ui.danger()),
            move |s: &mut State, inside| if let Some(open) = s.card_menu.as_mut() {
                if inside { open.lit = Some(i) } else if open.lit == Some(i) { open.lit = None }
            },
            move |s: &mut State, tx: &mut Tx| {
                close(s, tx);
                pick(s, &target, id);
            }));
    }

    let mut surface = popover::surface::<State>(&ui.k, t, MENU, "Menu", w)
        .focusable(true).on_key(on_key).on_escape(close).child(body)
        .absolute(x, y);
    if !ui.reduced { surface = surface.transition(pop_transition()); }
    layer.push(popover::scrim(SCRIM, close));
    layer.push(surface);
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
        "download" => download(s, t),
        "pause-download" => dl::pause(s, &t.id),
        "resume-download" => dl::resume(s, &t.id),
        "delete-download" => dl::ask_delete(s, vec![t.id.clone()], t.name()),
        "delete" => s.confirm_delete = Some(t.clone()),
        _ => {}
    }
}

/// Queues the download. A card knows too little for the downloads list (the episode's still
/// and number, the series' page), so its details are fetched first; an episode row has them.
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
        Err(e) => eprintln!("playa: download: {e}"),
    });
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
