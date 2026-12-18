//! Person, studio/network and genre detail pages: their state, loading and UI.
//!
//! They sit on the same overlay stack as item detail pages (`State::overlays`), so Back returns
//! to whatever opened them (a show's cast row, a genre chip, a filmography card) with its scroll
//! position intact. Person portraits hand over from the cast headshot with Rune's matched motion.

use crate::api::{self, HubKind, HubMeta, HubResults, Item, Person, PersonInfo};
use crate::filters::{FilterSet, Sort, SortDir, SortKey, WatchedState};
use crate::icons;
use crate::view::{self, Ui, BODY, BUTTON, FOCUS_RING_W, H1, H2, SMALL};
use crate::{Load, Overlay, State};
use rune::tok::TextStyle;
use rune::{Align, Color, Cursor, El, IntersectionSpec, ScrollSpec, Side, Spring, SurfaceFit, Transition, Tx, col, el, icon, row, text};
use rune_kit_core::glyphs::{CHEVRON_DOWN, CHEVRON_RIGHT, STAR, STAR_FILLED};

const HUB_GAP: f32 = 20.0;
const HUB_CARD_W: f32 = 150.0;
const FILM_POSTER_W: f32 = 132.0;
const FILM_STILL_W: f32 = 240.0;
const FILM_STILL_H: f32 = 135.0;
const FILM_GAP: f32 = 16.0;
const FILM_MOVIES_MORE: usize = 8;
const FILM_SHOWS_MORE: usize = 8;
const FILM_EPS_MORE: usize = 6;
const PORTRAIT_W: f32 = 180.0;
const PORTRAIT_H: f32 = 270.0;
const META_H: f32 = 20.0;
const OVERVIEW_LH: f32 = 21.0;
const OVERVIEW_LINES: usize = 4;
const FACT_ROW_H: f32 = 26.0;
const LINKS_H: f32 = 28.0;
const FILTER_LABEL: TextStyle = TextStyle::new(12.5, 400.0);

#[derive(Clone, Debug)]
pub struct CastSource {
    /// The item detail page whose cast card opened the person.
    pub detail_id: String,
    /// The cast card's own key (its person id and role), for the shared-element id and focus.
    pub card_key: String,
}

pub struct PersonPage {
    pub id: String,
    pub name: String,
    pub info: Load<PersonInfo>,
    /// The page shows the card-known name/portrait while the rest loads.
    pub partial: bool,
    pub overview_open: bool,
    pub movies_open: bool,
    pub shows_open: bool,
    pub episodes_open: bool,
    pub from: Option<CastSource>,
}

pub struct HubPage {
    pub seq: u64,
    pub kind: HubKind,
    pub name: String,
    pub meta: Load<HubMeta>,
    pub results: Load<HubResults>,
    /// A newer filter/sort query is on its way; the previous results stay mounted, dimmed.
    pub loading: bool,
    pub filter: FilterSet,
    pub sort: Sort,
    /// The query the current answer belongs to (drops stale answers).
    pub query_key: String,
}

pub struct Hubs {
    next_seq: u64,
    /// When the last cast-headshot -> portrait handover started.
    pub person_fly: Option<rune::time::Instant>,
    /// Whether the open person's portrait is in the viewport (its matched id is only carried
    /// while it is, so closing a scrolled-away page doesn't fly from off screen).
    pub person_onscreen: bool,
}

impl Default for Hubs {
    fn default() -> Self {
        Hubs { next_seq: 1, person_fly: None, person_onscreen: false }
    }
}

const PLAQUE_SETTLE: std::time::Duration = std::time::Duration::from_millis(750);

fn person_busy(s: &State) -> bool {
    s.hubs.person_fly.is_some_and(|t| t.elapsed() < PLAQUE_SETTLE)
}

/// The shared-element id for a cast headshot and the person page's portrait.
pub fn cast_morph_id(who: &str, detail_id: &str, card_key: &str) -> String {
    format!("person-morph/{who}/{detail_id}/{card_key}")
}

/// Whether a person layer is currently showing this cast card's person (so the cast picture
/// turns into a placeholder while its portrait is on screen).
pub fn person_flying_from(s: &State, detail_id: &str, card_key: &str) -> bool {
    s.overlays.iter().any(|o| match o {
        Overlay::Person(p) => p.from.as_ref().is_some_and(|f| f.detail_id == detail_id && f.card_key == card_key),
        _ => false,
    })
}

fn push_person(s: &mut State, id: String, name: String, info: Load<PersonInfo>, partial: bool, from: Option<CastSource>) -> u64 {
    let seq = s.hubs.next_seq;
    s.hubs.next_seq += 1;
    let page = PersonPage { id, name, info, partial, overview_open: false, movies_open: false, shows_open: false, episodes_open: false, from };
    s.overlays.push(Overlay::Person(page));
    seq
}

/// Opens a person's page, optionally from a cast card (which hands its headshot over).
pub fn open_person(s: &mut State, p: &Person, from: Option<CastSource>, mut tx: Option<&mut rune::Tx>) {
    let busy = person_busy(s);
    let from = from.filter(|_| !busy);
    if busy && let Some(tx) = tx.as_deref_mut() { tx.settle(); }
    if from.is_some() { s.hubs.person_fly = Some(rune::time::Instant::now()); }
    s.hubs.person_onscreen = true;
    let id = p.id.clone();
    // Tapping the same person card twice shouldn't stack duplicates.
    if s.overlays.last().is_some_and(|o| matches!(o, Overlay::Person(page) if page.id == id)) { return; }
    let key = format!("person-{id}");
    let known = s.cached::<PersonInfo>(&key);
    let (info, partial) = match known {
        Some(i) => (Load::Ready(i), false),
        None => (Load::Ready(PersonInfo { id: id.clone(), name: p.name.clone(), image: p.image.clone(), ..Default::default() }), true),
    };
    let partial = partial && !s.offline;
    s.palette = None;
    s.nav_search.open = false;
    s.nav_search.search.waiting = false;
    s.menu = None;
    let seq = push_person(s, id.clone(), p.name.clone(), info, partial, from);
    if let Some(tx) = tx {
        let ring = tx.focus_visible();
        let _ = seq;
        tx.focus_when_shown(format!("person-page/{id}"), ring);
    }
    if s.offline && partial {
        if let Some(Overlay::Person(page)) = s.overlays.last_mut() {
            page.info = Load::Failed("This person isn't saved for offline.".into());
            page.partial = false;
        }
        return;
    }
    load_person(s, &id, false);
}

fn person_page_mut<'a>(s: &'a mut State, id: &str) -> Option<&'a mut PersonPage> {
    s.overlays.iter_mut().rev().find_map(|o| match o {
        Overlay::Person(p) if p.id == id => Some(p),
        _ => None,
    })
}

pub fn load_person(s: &mut State, id: &str, force: bool) {
    let key = format!("person-{id}");
    let fetch = id.to_string();
    let fetch_id = id.to_string();
    s.revalidate(key, force, move |ss| api::person(ss, &fetch), move |s, r| match r {
        Ok(info) => {
            want_person_images(s, &info);
            if let Some(p) = person_page_mut(s, &fetch_id) {
                if p.partial || !matches!(&p.info, Load::Ready(old) if *old == info) {
                    p.info = Load::Ready(info);
                }
                p.partial = false;
            }
        }
        Err(e) => {
            if let Some(p) = person_page_mut(s, &fetch_id) && p.partial {
                p.info = Load::Failed(e);
                p.partial = false;
            }
        }
    });
}

fn want_person_images(s: &mut State, info: &PersonInfo) {
    if !s.sync { return; }
    let mut urls = Vec::new();
    if let Some(u) = s.poster_url_w(info.image.as_ref(), PORTRAIT_W) { urls.push(u); }
    s.want_urls(urls, true);
    let items: Vec<Item> = info.movies.iter().chain(info.shows.iter()).chain(info.episodes.iter()).cloned().collect();
    s.want_images(&items);
    let stills: Vec<String> = info.episodes.iter().filter_map(|e| s.still_url_w(e.still.as_ref(), FILM_STILL_W)).collect();
    s.want_urls(stills, false);
}

pub fn toggle_person_overview(s: &mut State, id: &str) {
    if let Some(p) = person_page_mut(s, id) { p.overview_open = !p.overview_open; }
}

fn toggle_person_section(s: &mut State, id: &str, section: usize) {
    if let Some(p) = person_page_mut(s, id) {
        match section {
            0 => p.movies_open = !p.movies_open,
            1 => p.shows_open = !p.shows_open,
            _ => p.episodes_open = !p.episodes_open,
        }
    }
}

pub fn retry_person(s: &mut State) {
    let Some(id) = s.overlays.iter().rev().find_map(|o| match o {
        Overlay::Person(p) => Some(p.id.clone()),
        _ => None,
    }) else { return };
    s.fresh.remove(&format!("person-{id}"));
    if let Some(p) = person_page_mut(s, &id) {
        p.info = Load::Loading;
        p.partial = false;
    }
    load_person(s, &id, true);
}

/// Closes the top person page, deciding whether the cast headshot handover can fly back.
pub fn close_person(s: &mut State) {
    let can_fly = !person_busy(s) && s.hubs.person_onscreen;
    let has_from = matches!(s.overlays.last(), Some(Overlay::Person(p)) if p.from.is_some());
    if !has_from { return; }
    if can_fly {
        s.hubs.person_fly = Some(rune::time::Instant::now());
    } else if let Some(Overlay::Person(p)) = s.overlays.last_mut() {
        p.from = None;
    }
}

/// Toggles a person's favorite mark optimistically and tells the server.
pub fn set_person_favorite(s: &mut State, id: &str, fav: bool) {
    for o in s.overlays.iter_mut() {
        if let Overlay::Person(p) = o && p.id == id {
            if let Load::Ready(info) = &mut p.info { info.favorite = fav; }
        }
    }
    let Some(session) = s.session.clone() else { return };
    let path = format!("/UserFavoriteItems/{id}");
    s.run(move || api::send(&session, if fav { "POST" } else { "DELETE" }, &path, None), |s, r| {
        if let Err(e) = r { eprintln!("splice: {e}"); }
        s.fresh.clear();
        crate::filters::invalidate(s);
        crate::load_home(s, true);
        if s.tab != crate::Tab::Home { crate::load_grid(s, true); }
    });
}

// ── Hubs (genre / studio / network) ──────────────────────────────────────────────────

fn hub_query_key(kind: HubKind, name: &str, filter: &FilterSet, sort: &Sort) -> String {
    let watched = filter.watched.map(|w| w.id()).unwrap_or("");
    format!("hub-{}-{}-{}-{}-{}-{}", kind.id(), name, sort.signature(), watched, filter.favorites, filter.genres.len())
}

pub fn open_hub(s: &mut State, kind: HubKind, name: String, tx: Option<&mut rune::Tx>) {
    let seq = s.hubs.next_seq;
    s.hubs.next_seq += 1;
    let filter = FilterSet::default();
    let sort = Sort::default();
    let query_key = hub_query_key(kind, &name, &filter, &sort);
    let meta_key = format!("hub-meta-{}-{name}", kind.collection());
    let meta = s.cached::<HubMeta>(&meta_key).map(Load::Ready).unwrap_or(Load::Loading);
    let results = s.cached::<HubResults>(&query_key).map(Load::Ready).unwrap_or(Load::Loading);
    s.palette = None;
    s.nav_search.open = false;
    s.nav_search.search.waiting = false;
    s.menu = None;
    s.overlays.push(Overlay::Hub(HubPage { seq, kind, name, meta, results, loading: false, filter, sort, query_key }));
    if let Some(tx) = tx {
        let ring = tx.focus_visible();
        tx.focus_when_shown(format!("hub-page/{seq}"), ring);
    }
    load_hub_meta(s, seq, false);
    load_hub_results(s, seq, false);
}

fn hub_page(s: &State, seq: u64) -> Option<&HubPage> {
    s.overlays.iter().rev().find_map(|o| match o { Overlay::Hub(h) if h.seq == seq => Some(h), _ => None })
}

fn hub_page_mut(s: &mut State, seq: u64) -> Option<&mut HubPage> {
    s.overlays.iter_mut().rev().find_map(|o| match o { Overlay::Hub(h) if h.seq == seq => Some(h), _ => None })
}

fn top_hub(s: &State) -> Option<(u64, HubKind, String)> {
    s.overlays.iter().rev().find_map(|o| match o {
        Overlay::Hub(h) => Some((h.seq, h.kind, h.name.clone())),
        _ => None,
    })
}

fn load_hub_meta(s: &mut State, seq: u64, force: bool) {
    let Some(h) = hub_page(s, seq) else { return };
    let (kind, name) = (h.kind, h.name.clone());
    let meta_key = format!("hub-meta-{}-{name}", kind.collection());
    if let Some(cached) = s.cached::<HubMeta>(&meta_key) {
        if let Some(h) = hub_page_mut(s, seq) {
            if !matches!(&h.meta, Load::Ready(old) if *old == cached) { h.meta = Load::Ready(cached); }
        }
    }
    let fetch_name = name.clone();
    s.revalidate(meta_key, force, move |ss| Ok::<_, String>(api::hub_meta(ss, kind, &fetch_name)), move |s, r| {
        if let Ok(meta) = r {
            if let Some(h) = hub_page_mut(s, seq) {
                if !matches!(&h.meta, Load::Ready(old) if *old == meta) { h.meta = Load::Ready(meta); }
            }
        }
    });
}

fn want_hub_images(s: &mut State, res: &HubResults) {
    let items: Vec<Item> = res.movies.iter().chain(res.shows.iter()).cloned().collect();
    s.want_images(&items);
}

fn load_hub_results(s: &mut State, seq: u64, force: bool) {
    let Some(h) = hub_page(s, seq) else { return };
    let (kind, name, sort, watched, favorites, query_key) = (
        h.kind, h.name.clone(), h.sort, h.filter.watched, h.filter.favorites, h.query_key.clone(),
    );
    if let Some(cached) = s.cached::<HubResults>(&query_key) {
        want_hub_images(s, &cached);
        if let Some(h) = hub_page_mut(s, seq) { h.results = Load::Ready(cached); }
    }
    if let Some(h) = hub_page_mut(s, seq) {
        if !matches!(h.results, Load::Ready(_)) { h.results = Load::Loading; }
        h.loading = true;
    }
    let fetch_name = name.clone();
    let key_for_answer = query_key.clone();
    s.revalidate(query_key, force, move |ss| api::hub_items(ss, kind, &fetch_name, sort, watched, favorites), move |s, r| {
        let Some(h) = hub_page_mut(s, seq) else { return };
        if h.query_key != key_for_answer { return; }
        h.loading = false;
        match r {
            Ok(res) => {
                want_hub_images(s, &res);
                if let Some(h) = hub_page_mut(s, seq) {
                    if !matches!(&h.results, Load::Ready(old) if *old == res) { h.results = Load::Ready(res); }
                }
            }
            Err(e) => {
                if let Some(h) = hub_page_mut(s, seq) {
                    if !matches!(h.results, Load::Ready(_)) { h.results = Load::Failed(e); }
                }
            }
        }
    });
}

fn reload_hub(s: &mut State, seq: u64, force: bool) {
    let Some((kind, name, filter, sort, query_key)) = hub_page(s, seq).map(|h| {
        let key = hub_query_key(h.kind, &h.name, &h.filter, &h.sort);
        (h.kind, h.name.clone(), h.filter.clone(), h.sort, key)
    }) else { return };
    let _ = (kind, name, filter, sort);
    if let Some(h) = hub_page_mut(s, seq) {
        h.loading = true;
        h.query_key = query_key.clone();
        if !matches!(h.results, Load::Ready(_)) { h.results = Load::Loading; }
    }
    if force { s.fresh.remove(&query_key); }
    load_hub_results(s, seq, force);
}

pub fn retry_hub(s: &mut State) {
    let Some((seq, kind, name)) = top_hub(s) else { return };
    let meta_key = format!("hub-meta-{}-{name}", kind.collection());
    s.fresh.remove(&meta_key);
    if let Some(h) = hub_page_mut(s, seq) { h.meta = Load::Loading; }
    load_hub_meta(s, seq, true);
    if let Some(h) = hub_page_mut(s, seq) {
        if matches!(h.results, Load::Failed(_)) { h.results = Load::Loading; }
    }
    reload_hub(s, seq, true);
}

/// Picks an item from a hub page's sort or watched menu.
pub fn pick_menu(s: &mut State, id: &str, tx: &mut Tx) {
    let Some((seq, _, _)) = top_hub(s) else { return };
    let Some(h) = hub_page_mut(s, seq) else { return };
    if let Some(key) = id.strip_prefix("sort:").and_then(SortKey::from_id) { h.sort.key = key; }
    else if let Some(dir) = id.strip_prefix("dir:").and_then(SortDir::from_id) { h.sort.dir = dir; }
    else if id == "w:any" { h.filter.watched = None; }
    else if let Some(w) = id.strip_prefix("w:").and_then(|x| WatchedState::ALL.into_iter().find(|w| w.id() == x)) { h.filter.watched = Some(w); }
    else { return; }
    tx.animated();
    reload_hub(s, seq, true);
}

pub fn toggle_hub_favorites(s: &mut State, tx: &mut Tx) {
    let Some((seq, _, _)) = top_hub(s) else { return };
    if let Some(h) = hub_page_mut(s, seq) { h.filter.favorites = !h.filter.favorites; }
    tx.animated();
    reload_hub(s, seq, true);
}

pub fn clear_hub_filters(s: &mut State, tx: &mut Tx) {
    let Some((seq, _, _)) = top_hub(s) else { return };
    if let Some(h) = hub_page_mut(s, seq) { h.filter = FilterSet::default(); }
    tx.animated();
    reload_hub(s, seq, true);
}

fn filter_chip(ui: &Ui, key: &str, label: String, active: bool, on_press: impl Fn(&mut State, &mut Tx) + 'static) -> El {
    let t = &ui.t;
    let (bg, ink) = if active { (t.text, t.bg) } else { (t.control_track, t.text) };
    let chev = if active { t.bg.alpha(0.65) } else { t.text_secondary };
    let trigger = row().key(key.to_owned()).role("button").label(label.clone()).has_popup(rune::HasPopup::Menu).focusable(true)
        .h(30.0).pl(11.0).pr(9.0).gap(5.0).items_center().radius(15.0).no_focus_ring().cursor(Cursor::Pointer)
        .child(text(label).font(FILTER_LABEL).color(ink).max_w(190.0).truncate())
        .child(icon(&CHEVRON_DOWN, 12.0).color(chev).a11y_hidden())
        .on_press(move |s: &mut State, tx: &mut Tx| on_press(s, tx));
    row().key(format!("{key}/box")).h(30.0).radius(15.0).items_center().fill(bg)
        .hover_fill(if active { t.text.alpha(0.9) } else { t.hover })
        .focus_ring_for(key.to_owned(), FOCUS_RING_W, 0.0, ui.focus)
        .motion(if ui.reduced { Spring::NONE } else { Spring::new(0.18, 0.0) })
        .child(trigger)
}

fn hub_filter_bar(_s: &State, ui: &Ui, h: &HubPage, seq: u64) -> El {
    let t = &ui.t;
    let sort = h.sort;
    let watched = h.filter.watched;
    let fav = h.filter.favorites;
    let active = watched.is_some() || fav;
    let sort_label = sort.summary();
    let sort_active = !sort.is_default();
    let sort_btn = row().key("hub/filter/sort/box").h(30.0).radius(8.0).items_center().fill(Color::TRANSPARENT)
        .border(1.0, t.separator).hover_fill(t.hover)
        .child(row().key("hub/filter/sort").role("button").label(format!("{sort_label}, choose sort order"))
            .has_popup(rune::HasPopup::Menu).focusable(true).h_full().px(10.0).gap(6.0).items_center().radius(8.0).cursor(Cursor::Pointer)
            .child(icon(&icons::SLIDERS, 13.0).color(if sort_active { t.text } else { t.text_secondary }).a11y_hidden())
            .child(text(sort_label).font(FILTER_LABEL).color(t.text))
            .child(icon(&CHEVRON_DOWN, 12.0).color(t.text_secondary).a11y_hidden())
            .on_press(move |s: &mut State, tx: &mut Tx| {
                let Some(page) = hub_page(s, seq) else { return };
                let mut rows: Vec<crate::popover::Item> = SortKey::ALL.iter().map(|k| {
                    crate::popover::Item::new(format!("sort:{}", k.id()), k.label()).checked(k == &page.sort.key).group(0)
                }).collect();
                for d in SortDir::ALL {
                    rows.push(crate::popover::Item::new(format!("dir:{}", d.id()), d.label()).checked(d == page.sort.dir).group(1));
                }
                let menu = crate::popover::Menu::new("Sort", 236.0,
                    crate::popover::Anchor::Element { key: "hub/filter/sort".into(), side: Side::Bottom, align: Align::Start }, rows);
                crate::menu::open(s, menu, crate::menu::Action::Hub, tx);
            }));
    let w_label = watched.map(|w| w.label().to_string()).unwrap_or_else(|| "Watched".into());
    let watched_chip = filter_chip(ui, "hub/filter/watched", w_label, watched.is_some(), move |s, tx| {
        let Some(page) = hub_page(s, seq) else { return };
        let w = page.filter.watched;
        let mut rows = vec![crate::popover::Item::new("w:any", "All").checked(w.is_none()).group(0)];
        for state in WatchedState::ALL {
            rows.push(crate::popover::Item::new(format!("w:{}", state.id()), state.label()).checked(w == Some(state)).group(1));
        }
        let menu = crate::popover::Menu::new("Watched", 200.0,
            crate::popover::Anchor::Element { key: "hub/filter/watched".into(), side: Side::Bottom, align: Align::Start }, rows);
        crate::menu::open(s, menu, crate::menu::Action::Hub, tx);
    });
    let fav_chip = el().key("hub/filter/favorites").role("button")
        .label(if fav { "Favorites filter, active" } else { "Favorites filter" }).focusable(true).checked(fav)
        .h(30.0).px(11.0).gap(5.0).items_center().center().radius(15.0).cursor(Cursor::Pointer)
        .fill(if fav { t.text } else { t.control_track })
        .hover_fill(if fav { t.text.alpha(0.9) } else { t.hover })
        .child(icon(if fav { &STAR_FILLED } else { &STAR }, 13.0).color(if fav { t.bg } else { t.text_secondary }).a11y_hidden())
        .child(text("Favorites").font(FILTER_LABEL).color(if fav { t.bg } else { t.text }))
        .on_press(move |s: &mut State, tx: &mut Tx| toggle_hub_favorites(s, tx));
    let mut chips = row().key("hub/filter/chips").gap(8.0).items_center().grow(1.0).min_w(0.0)
        .child(watched_chip).child(fav_chip);
    if active {
        chips = chips.child(text("Clear all").key("hub/filter/clear").role("button").label("Clear all filters").focusable(true)
            .font(FILTER_LABEL).color(t.text_secondary).px(8.0).py(6.0).radius(6.0).hover_fill(t.hover).cursor(Cursor::Pointer)
            .on_press(move |s: &mut State, tx: &mut Tx| clear_hub_filters(s, tx)));
    }
    row().key("hub/filter/bar").w_full().gap(12.0).items_center().child(chips).child(sort_btn)
}

// ── Shared little pieces ──────────────────────────────────────────────────────────────

fn date_parts(iso: &str) -> Option<(i32, u32, u32)> {
    let d = iso.get(0..10)?;
    let mut it = d.split('-');
    let y: i32 = it.next()?.parse().ok()?;
    let m: u32 = it.next()?.parse().ok()?;
    let day: u32 = it.next()?.parse().ok()?;
    ((1..=12).contains(&m) && (1..=31).contains(&day)).then_some((y, m, day))
}

fn civil_from_days(z: i64) -> (i32, u32, u32) {
    let z = z + 719468;
    let era = if z >= 0 { z } else { z - 146096 } / 146097;
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe as i32 + era as i32 * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = (mp + if mp < 10 { 3 } else { -9 }) as u32;
    (y + if m <= 2 { 1 } else { 0 }, m, d)
}

fn today_date() -> (i32, u32, u32) {
    #[cfg(target_arch = "wasm32")]
    let days = (js_sys::Date::now() / 86_400_000.0) as i64;
    #[cfg(not(target_arch = "wasm32"))]
    let days = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| (d.as_secs() / 86400) as i64).unwrap_or(0);
    civil_from_days(days)
}

fn pretty_date(iso: &str) -> Option<String> {
    let (y, m, d) = date_parts(iso)?;
    const MONTHS: [&str; 12] = ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"];
    Some(format!("{} {}, {}", MONTHS[(m - 1) as usize], d, y))
}

fn age_on(birth: (i32, u32, u32), day: (i32, u32, u32)) -> i32 {
    let mut age = day.0 - birth.0;
    if (day.1, day.2) < (birth.1, birth.2) { age -= 1; }
    age.max(0)
}

fn fact_row(ui: &Ui, label: &'static str, value: String) -> El {
    let t = &ui.t;
    row().h(FACT_ROW_H).gap(10.0).items_center()
        .child(text(label).font(SMALL).color(t.text_secondary).w(84.0))
        .child(text(value).font(BODY).color(t.text).grow(1.0).shrink().min_w(0.0).truncate())
}

fn fact_row_placeholder(ui: &Ui, label: &'static str, w: f32) -> El {
    row().h(FACT_ROW_H).gap(10.0).items_center()
        .child(text(label).font(SMALL).color(ui.t.text_secondary).w(84.0))
        .child(view::bar(ui, w, 10.0))
}

fn link_chip(ui: &Ui, key: String, label: &'static str, url: String) -> El {
    let t = &ui.t;
    el().key(key).role("link").label(label).help(url.clone()).focusable(true).h(26.0).px(10.0).gap(6.0).center()
        .radius(7.0).fill(t.control_track).hover_fill(t.hover).cursor(Cursor::Pointer)
        .child(icon(&icons::LINK, 12.0).color(t.text_secondary).a11y_hidden())
        .child(text(label).font(SMALL).color(t.text))
        .on_press(move |_: &mut State, tx: &mut Tx| { let _ = tx.open_url(&url); })
}

fn section_button(ui: &Ui, key: String, label: &'static str, on_press: impl Fn(&mut State) + 'static) -> El {
    let t = &ui.t;
    el().key(key).role("button").label(label).focusable(true).h(28.0).px(12.0).center().radius(8.0)
        .fill(t.control_off).hover_fill(t.control_track).cursor(Cursor::Pointer)
        .child(text(label).font(BUTTON).color(t.text))
        .on_press(move |s: &mut State| on_press(s))
}

// ── Person page UI ────────────────────────────────────────────────────────────────────

pub fn person_view(s: &State, ui: &Ui, p: &PersonPage) -> El {
    let t = &ui.t;
    let who = s.session.as_ref().map(|x| x.user_id.as_str()).unwrap_or_default();
    let label = match &p.info { Load::Ready(i) => i.name.clone(), _ => p.name.clone() };
    let mut root = el().key(format!("person-page/{}", p.id)).role("region").label(label)
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0)).fill(t.card)
        .focusable(true).tab_index(-1).no_focus_ring().transition(Transition::none());
    if let Some(from) = &p.from { root = root.focus_return(from.card_key.clone()); }
    let root = if s.screen == crate::Screen::Main && !s.player_visible() {
        root.on_escape(|s: &mut State, _: &mut Tx| crate::close_detail(s))
    } else { root.inert() };
    let body = match &p.info {
        Load::Loading => view::status(ui, "Couldn't load this person.", true, retry_person)
            .key("person/status").transition(Transition::none()),
        Load::Failed(e) => view::failed(s, ui, e, retry_person)
            .key("person/failed").transition(Transition::none()),
        Load::Ready(info) => person_body(s, ui, p, info, who),
    };
    root.child(col().key(format!("person-scroll/{}", p.id)).w_full().h_full().scroll(ScrollSpec::default()).scroll_margin(4.0)
        .on_scroll_offset(|pos| crate::images::note_scroll_y(pos.offset[1]))
        .child(body.pb(40.0)))
}

fn person_actions(s: &State, ui: &Ui, p: &PersonPage, info: &PersonInfo) -> El {
    let t = &ui.t;
    let _ = s;
    let fav = info.favorite;
    let label = if fav { "Remove from favorites" } else { "Add to favorites" };
    let id = info.id.clone();
    let fav_btn = el().key("person/favorite").role("button").label(label).focusable(!p.partial)
        .h(40.0).px(14.0).gap(8.0).center().radius(8.0)
        .fill(if fav { t.text } else { t.control_off })
        .hover_fill(if fav { t.text.alpha(0.85) } else { t.control_track })
        .cursor(Cursor::Pointer)
        .child(icon(if fav { &STAR_FILLED } else { &STAR }, 16.0).color(if fav { t.bg } else { t.text }).a11y_hidden())
        .child(text(if fav { "In favorites" } else { "Favorite" }).font(BUTTON).color(if fav { t.bg } else { t.text }))
        .on_press(move |s: &mut State, _: &mut Tx| set_person_favorite(s, &id, !fav));
    let target = crate::card_menu::Target::person(info);
    let more = el().key("person/more").role("button").label("More actions").help("More actions").focusable(!p.partial)
        .size(40.0, 40.0).center().radius(8.0).fill(t.control_off).hover_fill(t.control_track).cursor(Cursor::Pointer)
        .child(icon(&icons::MORE, 16.0).color(t.text).a11y_hidden())
        .on_press(move |s: &mut State, tx: &mut Tx| crate::card_menu::open_person_button(s, target.clone(), "person/more", tx));
    row().key("person/actions").gap(8.0).items_center().instant_changes().child(fav_btn).child(more)
}

fn person_bio(_s: &State, ui: &Ui, p: &PersonPage, info: &PersonInfo) -> El {
    let t = &ui.t;
    let reserved = OVERVIEW_LH * OVERVIEW_LINES as f32;
    let id = p.id.clone();
    let mut boxed = el().key("person/bio").w_full();
    if p.partial {
        boxed = boxed.h(reserved);
    } else if p.overview_open {
        boxed = boxed.min_h(reserved);
    }
    let content = if p.partial {
        let mut lines = col().gap(OVERVIEW_LH - 10.0).pt(5.0);
        for w in [0.95f32, 0.92, 0.96, 0.6] { lines = lines.child(view::bar(ui, 560.0 * w, 10.0)); }
        view::swap("person/bio/wait".into(), lines)
    } else {
        let copy = if info.overview.is_empty() { "No biography available.".to_string() } else { info.overview.clone() };
        let mut txt = text(copy.as_str()).font(BODY.lh(OVERVIEW_LH)).color(if info.overview.is_empty() { t.text_secondary } else { t.text }).wrap().w_full()
            .selectable(true).selection_color(t.text.alpha(0.22));
        if !p.overview_open { txt = txt.max_lines(OVERVIEW_LINES); }
        view::swap(format!("person/bio/{}", info.overview.len()), txt)
    };
    let mut c = col().w_full().gap(2.0).child(boxed.child(content));
    if p.partial {
        c = c.child(row().h(22.0));
    } else if info.overview.len() > 380 {
        let label = if p.overview_open { "Show less" } else { "Show more" };
        c = c.child(row().h(22.0).items_center().child(text(label).key("person/bio/more").role("button").label(label).focusable(true)
            .cursor(Cursor::Pointer).font(SMALL).color(t.text_secondary).hover_brightness(1.25)
            .on_press(move |s: &mut State| toggle_person_overview(s, &id))));
    }
    c
}

fn person_facts(_s: &State, ui: &Ui, p: &PersonPage, info: &PersonInfo) -> El {
    let today = today_date();
    let born = info.birth_date.as_deref().and_then(date_parts);
    let died = info.death_date.as_deref().and_then(date_parts);
    let mut list = col().w_full();
    if p.partial {
        list = list.child(fact_row_placeholder(ui, "Born", 210.0))
            .child(fact_row_placeholder(ui, "Birthplace", 160.0));
    } else {
        if let (Some(b), Some(date)) = (born, info.birth_date.as_deref().and_then(pretty_date)) {
            let age = age_on(b, died.unwrap_or(today));
            list = list.child(fact_row(ui, "Born", format!("{date} ({age} years old)")));
        }
        if let (Some(d), Some(date)) = (died, info.death_date.as_deref().and_then(pretty_date)) {
            let age = born.map(|b| age_on(b, d)).unwrap_or(0);
            list = list.child(fact_row(ui, "Died", format!("{date} (aged {age})")));
        }
        if let Some(place) = &info.birth_place {
            list = list.child(fact_row(ui, "Birthplace", place.clone()));
        }
    }
    list
}

fn person_links(ui: &Ui, p: &PersonPage, info: &PersonInfo) -> El {
    let mut links = row().h(LINKS_H).gap(8.0).items_center();
    if p.partial {
        links = links.child(view::bar(ui, 64.0, 20.0)).child(view::bar(ui, 64.0, 20.0));
    } else {
        if let Some(imdb) = &info.imdb {
            links = links.child(link_chip(ui, "person/link/imdb".into(), "IMDb", format!("https://www.imdb.com/name/{imdb}/")));
        }
        if let Some(tmdb) = &info.tmdb {
            links = links.child(link_chip(ui, "person/link/tmdb".into(), "TMDB", format!("https://www.themoviedb.org/person/{tmdb}")));
        }
    }
    links
}

fn person_header(s: &State, ui: &Ui, p: &PersonPage, info: &PersonInfo, who: &str) -> El {
    let t = &ui.t;
    let url = s.poster_url_w(info.image.as_ref(), PORTRAIT_W);
    let mut portrait = view::picture(s, ui, format!("person/{}/portrait", p.id), url, None, &info.name)
        .key("person/portrait").size(PORTRAIT_W, PORTRAIT_H).radius(10.0).clip_rounded(10.0)
        .shadow(10.0, 26.0, t.shadow);
    if let Some(from) = &p.from {
        let id = cast_morph_id(who, &from.detail_id, &from.card_key);
        if s.hubs.person_onscreen {
            portrait = portrait.matched(id).matched_motion(if ui.reduced { Spring::NONE } else { view::fly_spring() });
        }
        portrait = portrait.on_intersection(IntersectionSpec::new(), |s: &mut State, e, _| s.hubs.person_onscreen = e.is_intersecting);
    }
    let name = view::swap("person/title/text".into(), text(info.name.as_str()).font(H1).color(t.text).wrap().max_lines(2).truncate());
    let lifetime = if p.partial {
        view::swap("person/lifetime/wait".into(), view::bar(ui, 96.0, 10.0))
    } else {
        let born = info.birth_date.as_deref().and_then(date_parts).map(|d| d.0);
        let died = info.death_date.as_deref().and_then(date_parts).map(|d| d.0);
        let label = match (born, died) {
            (Some(b), Some(d)) => format!("{b}–{d}"),
            (Some(b), None) => format!("{b}–"),
            (None, Some(d)) => format!("–{d}"),
            _ => String::new(),
        };
        if label.is_empty() { el() } else {
            view::swap(format!("person/lifetime/{label}"), text(label).font(BODY).color(t.text_secondary).truncate())
        }
    };
    let lifetime_line = el().key("person/lifetime").w_full().h(META_H).items_center().child(lifetime);
    let right = col().key("person/info").grow(1.0).shrink().min_w(0.0).max_w(720.0)
        .child(name)
        .child(lifetime_line)
        .child(col().pt(14.0).child(person_actions(s, ui, p, info)))
        .child(col().w_full().pt(14.0).child(person_bio(s, ui, p, info)))
        .child(col().w_full().pt(10.0).child(person_facts(s, ui, p, info)))
        .child(col().w_full().pt(6.0).child(person_links(ui, p, info)));
    row().key("person/header").w_full().px(32.0).pt(28.0).pb(8.0).gap(28.0).items_start()
        .child(portrait).child(right)
}
fn film_card(s: &State, ui: &Ui, section: usize, it: &Item, w: f32, landscape: bool) -> El {
    let t = &ui.t;
    let (art_w, art_h) = if landscape { (w, FILM_STILL_H) } else { (w, w * 1.5) };
    let url = if landscape {
        s.still_url_w(it.still.as_ref().or(it.image.as_ref()), art_w)
    } else {
        s.poster_url_w(it.image.as_ref(), art_w)
    };
    let hash = if landscape { it.still_hash.as_ref().or(it.image_hash.as_ref()) } else { it.image_hash.as_ref() };
    let fallback = if landscape { it.sub.as_str() } else { it.title.as_str() };
    let art = view::picture(s, ui, format!("film/{section}/{}/{}", it.id, landscape), url, hash, fallback)
        .size(art_w, art_h).radius(8.0).clip_rounded(8.0);
    let art = view::marks(ui, art, art_w, it.played, it.progress);
    let sub = if landscape { it.sub.clone() } else { it.year.clone() };
    let card = it.clone();
    let hover = it.clone();
    let target = crate::card_menu::Target::item(it);
    let card_label = format!("{} — {}", it.title, if it.played { "watched" } else { "unwatched" });
    let mut c = col().key(format!("film/{section}/{}", it.id)).role("button").label(card_label).focusable(true)
        .w(w).gap(6.0).cursor(Cursor::Pointer)
        .on_hover(move |s: &mut State| crate::prefetch(s, &hover))
        .on_press(move |s: &mut State, tx: &mut Tx| crate::open_from(s, &card, None, Some(tx)))
        .on_secondary_press(move |s: &mut State, press: rune::PointerPress, tx: &mut Tx| {
            crate::card_menu::open(s, target.clone(), crate::card_menu::Place::Card(false), press, tx)
        })
        .child(art)
        .child(text(it.title.as_str()).font(BODY).color(t.text).truncate());
    if !sub.is_empty() {
        c = c.child(text(sub.as_str()).font(SMALL).color(t.text_secondary).truncate());
    }
    c.child(el().absolute(0.0, 0.0).size(art_w, art_h).radius(8.0)
        .focus_ring(FOCUS_RING_W, -FOCUS_RING_W, ui.focus).inert().a11y_hidden())
}

fn film_section(s: &State, ui: &Ui, p: &PersonPage, section: usize, title: &'static str, items: &[Item], expanded: bool, limit: usize) -> El {
    let t = &ui.t;
    let id = p.id.clone();
    let landscape = section == 2;
    let w = if landscape { FILM_STILL_W } else { FILM_POSTER_W };
    let visible: Vec<Item> = if expanded { items.to_vec() } else { items.iter().take(limit).cloned().collect() };
    let more = items.len() > limit;
    let mut head = row().key(format!("person/{section}/head")).w_full().px(32.0).h(28.0).gap(10.0).items_center()
        .child(text(title).font(H2).color(t.text))
        .child(el().grow(1.0));
    if more {
        let label = if expanded { "Show less" } else { "See all" };
        head = head.child(row().key(format!("person/{section}/more")).role("button").label(label).focusable(true)
            .h(28.0).gap(4.0).items_center().cursor(Cursor::Pointer)
            .focus_ring(FOCUS_RING_W, -FOCUS_RING_W, ui.focus)
            .child(text(label).font(SMALL).color(t.text_secondary))
            .children((!expanded).then(|| icon(&CHEVRON_RIGHT, 12.0).color(t.text_secondary).a11y_hidden()))
            .on_press(move |s: &mut State| toggle_person_section(s, &id, section)));
    }
    let cards = if expanded {
        let mut grid = row().key(format!("person/{section}/grid")).w_full().px(32.0).gap(FILM_GAP).flex_wrap();
        for it in &visible { grid = grid.child(film_card(s, ui, section, it, w, landscape)); }
        grid
    } else {
        let mut strip = row().key(format!("person/{section}/strip")).gap(FILM_GAP);
        for it in &visible { strip = strip.child(film_card(s, ui, section, it, w, landscape)); }
        el().key(format!("person/{section}/row")).w_full().scroll_x().child(strip.px(32.0))
    };
    col().key(format!("person/section/{section}")).w_full().gap(12.0).child(head).child(cards)
}

fn film_skeleton_section(ui: &Ui, section: usize) -> El {
    let t = &ui.t;
    let landscape = section == 2;
    let w = if landscape { FILM_STILL_W } else { FILM_POSTER_W };
    let h = if landscape { FILM_STILL_H } else { w * 1.5 };
    let mut strip = row().gap(FILM_GAP);
    for i in 0..4 {
        strip = strip.child(col().key(format!("person/wait/{section}/{i}")).w(w).gap(6.0)
            .child(el().size(w, h).radius(8.0).fill(t.control_track))
            .child(view::bar(ui, w * 0.8, 10.0)));
    }
    col().key(format!("person/wait/section/{section}")).w_full().gap(12.0)
        .child(row().px(32.0).h(28.0).items_center().child(view::bar(ui, 92.0, 15.0)))
        .child(el().w_full().scroll_x().child(strip.px(32.0)))
}

fn person_filmography(s: &State, ui: &Ui, p: &PersonPage, info: &PersonInfo) -> El {
    if p.partial {
        return col().key("person/filmography/wait").w_full().gap(28.0).pt(18.0)
            .child(film_skeleton_section(ui, 0))
            .child(film_skeleton_section(ui, 1))
            .child(film_skeleton_section(ui, 2));
    }
    let mut c = col().key("person/filmography").w_full().gap(28.0).pt(12.0);
    if !info.movies.is_empty() {
        c = c.child(film_section(s, ui, p, 0, "Movies", &info.movies, p.movies_open, FILM_MOVIES_MORE));
    }
    if !info.shows.is_empty() {
        c = c.child(film_section(s, ui, p, 1, "Shows", &info.shows, p.shows_open, FILM_SHOWS_MORE));
    }
    if !info.episodes.is_empty() {
        c = c.child(film_section(s, ui, p, 2, "Episodes", &info.episodes, p.episodes_open, FILM_EPS_MORE));
    }
    if info.movies.is_empty() && info.shows.is_empty() && info.episodes.is_empty() {
        c = c.child(view::status(ui, "Nothing in your library yet.", false, retry_person).key("person/empty"));
    }
    c
}

fn person_body(s: &State, ui: &Ui, p: &PersonPage, info: &PersonInfo, who: &str) -> El {
    col().key(format!("person/body/{}", p.id)).w_full()
        .child(person_header(s, ui, p, info, who))
        .child(person_filmography(s, ui, p, info))
}

// ── Hub page UI ───────────────────────────────────────────────────────────────────────

pub fn hub_view(s: &State, ui: &Ui, h: &HubPage) -> El {
    let t = &ui.t;
    let root = el().key(format!("hub-page/{}", h.seq)).role("region").label(h.name.clone())
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0)).fill(t.card)
        .focusable(true).tab_index(-1).no_focus_ring().transition(Transition::none());
    let root = if s.screen == crate::Screen::Main && !s.player_visible() {
        root.on_escape(|s: &mut State, _: &mut Tx| crate::close_detail(s))
    } else { root.inert() };
    root.child(col().key(format!("hub-scroll/{}", h.seq)).w_full().h_full().scroll(ScrollSpec::default()).scroll_margin(4.0)
        .on_scroll_offset(|pos| crate::images::note_scroll_y(pos.offset[1]))
        .child(hub_body(s, ui, h).pb(40.0)))
}

fn hub_header(_s: &State, ui: &Ui, h: &HubPage) -> El {
    let t = &ui.t;
    let counts = match &h.results {
        Load::Ready(r) => {
            let mut parts = Vec::new();
            let mn = r.movie_total.max(r.movies.len());
            let sn = r.show_total.max(r.shows.len());
            if mn > 0 { parts.push(format!("{mn} {}", if mn == 1 { "movie" } else { "movies" })); }
            if sn > 0 { parts.push(format!("{sn} {}", if sn == 1 { "show" } else { "shows" })); }
            if parts.is_empty() { "No titles".into() } else { parts.join("  ·  ") }
        }
        _ => String::new(),
    };
    let counts_el = if matches!(h.results, Load::Ready(_)) {
        view::swap(format!("hub/counts/{}", counts), text(counts.as_str()).font(SMALL).color(t.text_secondary).truncate())
    } else {
        view::swap("hub/counts/wait".into(), view::bar(ui, 120.0, 10.0))
    };
    col().key(format!("hub/{}/header", h.seq)).w_full().px(view::PAD).pt(24.0).gap(4.0)
        .child(text(h.name.as_str()).key(format!("hub/{}/title", h.seq)).font(H1).color(t.text).truncate())
        .child(el().h(META_H).items_center().child(counts_el))
}
fn hub_section(s: &State, ui: &Ui, h: &HubPage, title: &'static str, items: &[Item], kind_scope: &str) -> El {
    let t = &ui.t;
    let avail = (ui.w - 2.0 * (view::PAD + view::INSET)).max(0.0);
    let cols = ((avail + HUB_GAP) / (HUB_CARD_W + HUB_GAP)).floor().max(2.0);
    let card_w = ((avail - (cols - 1.0) * HUB_GAP) / cols).floor().max(96.0);
    let scope = format!("hub/{}/{}/{kind_scope}", h.kind.id(), h.name);
    let mut grid = row().key(format!("hub/{kind_scope}/grid")).w_full().gap(HUB_GAP).flex_wrap()
        .motion(if ui.reduced { Spring::NONE } else { Spring::new(0.22, 0.0) });
    for it in items {
        grid = grid.child(view::poster(s, ui, &scope, it, card_w, None, ""));
    }
    col().key(format!("hub/{kind_scope}/section")).w_full().gap(14.0).px(view::PAD)
        .child(row().gap(8.0).items_center()
            .child(text(title).font(H2).color(t.text))
            .child(text(format!("{}", items.len())).font(SMALL).color(t.text_secondary)))
        .child(grid)
}

fn hub_body(s: &State, ui: &Ui, h: &HubPage) -> El {
    let t = &ui.t;
    let mut c = col().key(format!("hub/body/{}", h.seq)).w_full().child(hub_header(s, ui, h));
    c = c.child(row().px(view::PAD).pt(14.0).child(hub_filter_bar(s, ui, h, h.seq)));
    let dim = h.loading && matches!(h.results, Load::Ready(_));
    let results = match &h.results {
        Load::Loading => view::poster_grid_skeleton(ui, &format!("hub/{}", h.seq), 2).px(view::PAD).pt(16.0),
        Load::Failed(e) => view::failed(s, ui, e, retry_hub).key(format!("hub/failed/{}", h.seq)).pt(18.0),
        Load::Ready(r) => {
            let mut sections = col().key(format!("hub/sections/{}", h.seq)).w_full().gap(28.0).pt(16.0)
                .opacity(if dim { 0.55 } else { 1.0 })
                .transition(Transition::opacity().springs(view::springs()));
            if !r.movies.is_empty() {
                sections = sections.child(hub_section(s, ui, h, "Movies", &r.movies, "movies"));
            }
            if !r.shows.is_empty() {
                sections = sections.child(hub_section(s, ui, h, "Shows", &r.shows, "shows"));
            }
            if r.movies.is_empty() && r.shows.is_empty() {
                sections = sections.child(if h.filter.is_empty() {
                    view::status(ui, "Nothing in your library yet.", false, retry_hub).key("hub/empty")
                } else {
                    let seq = h.seq;
                    col().key("hub/empty-filtered").w_full().py(36.0).gap(14.0).center()
                        .child(text("No titles match these filters.").font(BODY).color(t.text_secondary))
                        .child(section_button(ui, "hub/empty-clear".into(), "Clear filters", move |s| {
                            if let Some(page) = hub_page_mut(s, seq) { page.filter = FilterSet::default(); }
                            reload_hub(s, seq, true);
                        }))
                });
            }
            sections
        }
    };
    c.child(results)
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_dates_and_ages_on_birthdays() {
        assert_eq!(date_parts("2020-08-28T00:00:00Z"), Some((2020, 8, 28)));
        assert_eq!(pretty_date("1976-11-29T00:00:00Z").as_deref(), Some("November 29, 1976"));
        assert_eq!(age_on((1972, 7, 10), (2026, 7, 10)), 54);
        assert_eq!(age_on((1972, 7, 10), (2026, 7, 9)), 53);
        assert_eq!(age_on((1976, 11, 29), (2020, 8, 28)), 43);
    }
}
