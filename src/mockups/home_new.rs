//! Re-scoped Home mockups: an opinionated default Home, a tiny row-level customization
//! surface, Settings › Home, and Pin to Home from a collection page.

use super::*;
use rune::{Color, El, Icon, col, el, row, text};

static PIN: Icon = Icon { name: "mock-pin", view: 24.0, body: r#"<path d="M12 17v5M9 10.76a2 2 0 0 1-1.11 1.79l-1.78.9A2 2 0 0 0 5 15.24V16a1 1 0 0 0 1 1h12a1 1 0 0 0 1-1v-.76a2 2 0 0 0-1.11-1.79l-1.78-.9A2 2 0 0 1 15 10.76V7a1 1 0 0 1 1-1 2 2 0 0 0 0-4H8a2 2 0 0 0 0 4 1 1 0 0 1 1 1z" stroke="currentColor" stroke-width="1.8" fill="none" stroke-linecap="round" stroke-linejoin="round"/>"# };
static PIN_OFF: Icon = Icon { name: "mock-pin-off", view: 24.0, body: r#"<path d="M12 17v5M9 10.76a2 2 0 0 1-1.11 1.79l-1.78.9A2 2 0 0 0 5 15.24V16a1 1 0 0 0 1 1h12a1 1 0 0 0 1-1v-.76a2 2 0 0 0-1.11-1.79l-1.78-.9A2 2 0 0 1 15 10.76V7a1 1 0 0 1 1-1 2 2 0 0 0 0-4H8a2 2 0 0 0 0 4 1 1 0 0 1 1 1zM3 3L21 21" stroke="currentColor" stroke-width="1.8" fill="none" stroke-linecap="round" stroke-linejoin="round"/>"# };
static LOCK: Icon = Icon { name: "mock-lock", view: 24.0, body: r#"<rect x="5" y="11" width="14" height="10" rx="2.2" stroke="currentColor" stroke-width="1.8" fill="none"/><path d="M8 11V8a4 4 0 0 1 8 0v3" stroke="currentColor" stroke-width="1.8" fill="none" stroke-linecap="round"/>"# };
static SHUFFLE: Icon = Icon { name: "mock-shuffle", view: 24.0, body: r#"<path d="M16 3h5v5M4 20L21 3M21 16v5h-5M15 15l6 6M4 4l5 5" stroke="currentColor" stroke-width="1.8" fill="none" stroke-linecap="round" stroke-linejoin="round"/>"# };

// ── New-scope fixture data ──────────────────────────────────────────────────────────────────

struct MosaicShelf {
    name: &'static str,
    meta: &'static str,
    items: Vec<Item>,
}

struct NewData {
    cw: Vec<Item>,
    nextup: Vec<Item>,
    movies: Vec<Item>,
    shows: Vec<Item>,
    playlists: Vec<MosaicShelf>,
    collections: Vec<MosaicShelf>,
    a24: Vec<Item>,
    weekend: Vec<Item>,
}

fn renamed(mut it: Item, title: &'static str) -> Item {
    it.title = title.into();
    it
}

fn new_data(s: &State) -> NewData {
    let base = data(s);
    let mut cw = base.cw.clone();
    // Resume episodes carry their subtitle in this fixture; give them the series name and clean
    // episode labels so landscape cards read like real Continue Watching entries.
    if let Some(a) = cw.get_mut(0) { if a.title.is_empty() { a.title = "Severance".into(); } }
    if let Some(a) = cw.get_mut(1) { if a.title.is_empty() { a.title = "The Bear".into(); } }
    if let Some(a) = cw.get_mut(5) { if a.title == "Andor" { a.sub = "S2:E1 · One Year Later".into(); } }
    let nextup = base.nextup.clone();
    let movies: Vec<Item> = need_many(s, &[
        "Arrival", "Blade Runner 2049", "Past Lives", "Aftersun", "Drive My Car", "Paterson",
        "First Cow", "Perfect Days", "Decision to Leave", "Everything Everywhere All at Once",
        "The Zone of Interest",
    ]);
    let mut movies = movies;
    let mut dune = need(s, "Dune");
    dune = renamed(dune, "Dune: Part Two");
    dune.sub = "2024".into();
    movies.insert(2, dune);
    let shows = need_many(s, &["Severance", "The Bear", "Andor", "Dark", "Station Eleven", "Twin Peaks", "Nathan for You"]);
    let a24 = need_many(s, &["Past Lives", "Everything Everywhere All at Once", "Aftersun", "First Cow", "The Zone of Interest"]);
    let weekend = need_many(s, &["Perfect Days", "Paterson", "First Cow", "Drive My Car", "Past Lives"]);
    let playlists = vec![
        MosaicShelf { name: "Friday Night", meta: "12 titles", items: need_many(s, &["Andor", "Blade Runner 2049", "Arrival", "Past Lives"]) },
        MosaicShelf { name: "Slow Burn", meta: "9 titles", items: need_many(s, &["Severance", "Dark", "Twin Peaks", "Station Eleven"]) },
        MosaicShelf { name: "Comfort Watches", meta: "11 titles", items: need_many(s, &["The Bear", "Perfect Days", "Paterson", "Aftersun"]) },
        MosaicShelf { name: "A24 Essentials", meta: "8 titles", items: need_many(s, &["Everything Everywhere All at Once", "Past Lives", "Aftersun", "First Cow"]) },
    ];
    let collections = vec![
        MosaicShelf { name: "A24 Favorites", meta: "5 films", items: a24.clone() },
        MosaicShelf { name: "Sci-Fi Worlds", meta: "6 titles", items: need_many(s, &["Dune", "Blade Runner 2049", "Arrival", "Dark"]) },
        MosaicShelf { name: "Quiet Dramas", meta: "5 films", items: need_many(s, &["Paterson", "Perfect Days", "Drive My Car", "Past Lives"]) },
        MosaicShelf { name: "Gateway Mysteries", meta: "4 titles", items: need_many(s, &["Twin Peaks", "Dark", "Severance", "Decision to Leave"]) },
    ];
    NewData { cw, nextup, movies, shows, playlists, collections, a24, weekend }
}

fn sparse_cw(s: &State) -> Vec<Item> {
    let mut out = Vec::new();
    for (title, progress) in [("Arrival", 0.24f64), ("Past Lives", 0.08)] {
        if let Some(mut it) = find_title(s, title) {
            it.id = format!("mock-sparse-{}", it.id);
            it.progress = Some(progress);
            it.position = 600.0;
            out.push(it);
        }
    }
    out
}

// ── New cards and shelves ───────────────────────────────────────────────────────────────────

fn poster_cover_art(s: &State, ui: &Ui, it: &Item, w: f32, h: f32, r: f32) -> El {
    if let Some(img) = s.poster_url_w(it.image.as_ref(), w).as_ref().and_then(|u| s.images.get(u)).filter(|i| i.is_ready()) {
        let art = el().w(w).h(h).fill(Color::srgb(0x242424))
            .child(view::backdrop_layer(img, w, h).pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0)));
        return el().size(w, h).radius(r).clip_rounded(r).fill(ui.t.control_track).child(art);
    }
    el().size(w, h).radius(r).fill(ui.t.control_track)
}

fn mosaic_grid(s: &State, ui: &Ui, items: &[Item], w: f32, h: f32, r: f32) -> El {
    let gap = 2.0;
    let tw = ((w - gap) / 2.0).floor();
    let th = (h - gap) / 2.0;
    let tile = |i: usize| -> El {
        match items.get(i) {
            Some(it) => poster_cover_art(s, ui, it, tw, th, 0.0),
            None => el().w(tw).h(th).fill(Color::srgb(0x282828)),
        }
    };
    let rows = col().w_full().h_full().gap(gap)
        .child(row().w_full().gap(gap).child(tile(0)).child(tile(1)))
        .child(row().w_full().gap(gap).child(tile(2)).child(tile(3)));
    el().size(w, h).radius(r).clip_rounded(r).fill(Color::srgb(0x242424)).child(rows)
}

fn mosaic_card(s: &State, ui: &Ui, sh: &MosaicShelf, glyph: &'static Icon, w: f32) -> El {
    let h = (w * 1.5).round();
    let mut art = mosaic_grid(s, ui, &sh.items, w, h, 8.0);
    art = art.child(el().absolute(7.0, 7.0).size(24.0, 24.0).radius(6.0).fill(black(0.68)).center()
        .child(ic(glyph, 12.5, white(0.92))));
    col().w(w).gap(5.0)
        .child(art)
        .child(text(sh.name).font(BODY).color(ui.t.text).truncate())
        .child(text(sh.meta).font(SMALL).color(ui.t.text_secondary).truncate())
}

fn home_row_header(ui: &Ui, title: &str, hovered: bool, pinned: bool) -> El {
    let t = &ui.t;
    let mut r = row().w_full().px(24.0).h(25.0).gap(6.0).items_center();
    if pinned { r = r.child(ic(&PIN, 13.0, t.text_secondary)); }
    r = r.child(text(title).font(H2).color(t.text).shrink().truncate());
    if hovered {
        r = r.child(el().size(24.0, 24.0).radius(6.0).center().fill(Color::srgb(0x303030)).border(1.0, white(0.09))
            .child(ic(&icons::MORE, 14.0, t.text)));
    }
    r
}

fn shelf_landscape(s: &State, ui: &Ui, title: &str, items: &[Item], hovered: bool, pinned: bool, scope: &str) -> El {
    let _ = scope;
    let cards = items.iter().take(8).fold(row().gap(16.0), |r, it| r.child(landscape_card(s, ui, it, 248.0)));
    col().w_full().gap(10.0)
        .child(home_row_header(ui, title, hovered, pinned))
        .child(el().w_full().scroll_x().child(cards.px(24.0)))
}

fn shelf_posters(s: &State, ui: &Ui, scope: &str, title: &str, items: &[Item], hovered: bool, pinned: bool) -> El {
    let cards = items.iter().take(8).fold(row().gap(16.0), |r, it| r.child(poster_card(s, ui, scope, it, 150.0)));
    col().w_full().gap(10.0)
        .child(home_row_header(ui, title, hovered, pinned))
        .child(el().w_full().scroll_x().child(cards.px(24.0)))
}

fn shelf_mosaics(s: &State, ui: &Ui, title: &str, shelves: &[MosaicShelf], glyph: &'static Icon) -> El {
    let cards = shelves.iter().take(6).fold(row().gap(16.0), |r, sh| r.child(mosaic_card(s, ui, sh, glyph, 150.0)));
    col().w_full().gap(10.0)
        .child(home_row_header(ui, title, false, false))
        .child(el().w_full().scroll_x().child(cards.px(24.0)))
}

fn new_home(ui: &Ui, body: El, overlays: Vec<El>) -> El {
    desktop(ui, 0, None, panel_shell(ui).child(body), overlays)
}

// ── 1 · Default Home, rich (top of page) ────────────────────────────────────────────────────

pub(super) fn rich(s: &State, ui: &Ui) -> El {
    let nd = new_data(s);
    let body = col().w_full()
        .child(el().h(22.0))
        .child(shelf_landscape(s, ui, "Continue Watching", &nd.cw, false, false, "cw"))
        .child(el().h(24.0))
        .child(shelf_landscape(s, ui, "Next Up", &nd.nextup, false, false, "next"))
        .child(el().h(24.0))
        .child(shelf_posters(s, ui, "recent-movies", "Recently Added · Movies", &nd.movies, false, false))
        .child(el().h(24.0))
        .child(shelf_posters(s, ui, "recent-shows", "Recently Added · Shows", &nd.shows, false, false))
        .child(el().h(24.0));
    new_home(ui, body, vec![])
}

// ── 2 · Default Home, scrolled to Playlists & Collections ───────────────────────────────────

pub(super) fn scrolled(s: &State, ui: &Ui) -> El {
    let nd = new_data(s);
    let body = col().w_full()
        .child(el().h(20.0))
        .child(shelf_posters(s, ui, "recent-shows", "Recently Added · Shows", &nd.shows, false, false))
        .child(el().h(22.0))
        .child(shelf_mosaics(s, ui, "Your Playlists", &nd.playlists, &PLAYLIST))
        .child(el().h(22.0))
        .child(shelf_mosaics(s, ui, "Your Collections", &nd.collections, &COLLECTION))
        .child(el().h(20.0));
    new_home(ui, body, vec![])
}

// ── 3 · Sparse new-user Home ────────────────────────────────────────────────────────────────

pub(super) fn sparse(s: &State, ui: &Ui) -> El {
    let t = &ui.t;
    let cw = sparse_cw(s);
    let body = col().w_full()
        .child(el().h(22.0))
        .child(shelf_landscape(s, ui, "Continue Watching", &cw, false, false, "cw"))
        .child(el().h(24.0))
        .child(row().w_full().px(24.0).child(
            row().w_full().h(44.0).radius(8.0).border(1.0, white(0.07)).px(12.0).gap(9.0).items_center()
                .child(ic(&icons::INFO, 14.0, t.text_secondary))
                .child(text("More shelves will appear as your libraries fill up — Recently Added once a library has 3 titles, and Playlists & Collections when you add a few.")
                    .font(ts(12.5, 400.0)).color(t.text_secondary).wrap())
        ));
    new_home(ui, body, vec![])
}

// ── 4 · Home with one pinned row ────────────────────────────────────────────────────────────

pub(super) fn pinned(s: &State, ui: &Ui) -> El {
    let nd = new_data(s);
    let body = col().w_full()
        .child(el().h(22.0))
        .child(shelf_landscape(s, ui, "Continue Watching", &nd.cw, false, false, "cw"))
        .child(el().h(24.0))
        .child(shelf_landscape(s, ui, "Next Up", &nd.nextup, false, false, "next"))
        .child(el().h(24.0))
        .child(shelf_posters(s, ui, "pinned-a24", "A24 Favorites", &nd.a24, false, true))
        .child(el().h(24.0))
        .child(shelf_posters(s, ui, "recent-movies", "Recently Added · Movies", &nd.movies, false, false))
        .child(el().h(24.0));
    new_home(ui, body, vec![])
}

// ── 5 · Row header menu ─────────────────────────────────────────────────────────────────────

enum MRow { Normal, Active, Disabled }

fn mock_menu(ui: &Ui, w: f32, rows: Vec<El>) -> El {
    col().w(w).radius(10.0).fill(Color::srgb(0x242424)).border(1.0, Color::srgb(0x3a3a3a))
        .shadow(18.0, 44.0, black(0.55)).pt(3.0).pb(3.0).children(rows)
}

fn menu_rule() -> El {
    row().w_full().px(6.0).py(4.0).child(el().grow(1.0).h(1.0).fill(Color::srgb(0x363636)))
}

fn menu_label(ui: &Ui, label: &str) -> El {
    text(label).font(tr(10.0, 600.0, 0.6)).color(ui.t.text_secondary.alpha(0.8)).px(12.0).pt(5.0).pb(4.0)
}

fn menu_row(ui: &Ui, glyph: &'static Icon, label: &str, hint: Option<&str>, state: MRow) -> El {
    let t = &ui.t;
    let (ink, icon_ink, fill) = match state {
        MRow::Normal => (Color::srgb(0xeeeeee), t.text_secondary, Color::TRANSPARENT),
        MRow::Active => (Color::srgb(0xffffff), ui.accent(), Color::srgb(0x383838)),
        MRow::Disabled => (white(0.34), white(0.28), Color::TRANSPARENT),
    };
    row().w_full().h(32.0).px(9.0).gap(8.0).items_center().radius(6.0).fill(fill)
        .child(ic(glyph, 14.0, icon_ink))
        .child(text(label).font(ts(13.0, 400.0)).color(ink).grow(1.0).truncate())
        .children(hint.map(|h| text(h).font(ts(11.5, 400.0)).color(white(0.34))))
}

pub(super) fn row_menu(s: &State, ui: &Ui) -> El {
    let nd = new_data(s);
    let body = col().w_full()
        .child(el().h(22.0))
        .child(shelf_landscape(s, ui, "Continue Watching", &nd.cw, true, false, "cw"))
        .child(el().h(24.0))
        .child(shelf_landscape(s, ui, "Next Up", &nd.nextup, false, false, "next"))
        .child(el().h(24.0))
        .child(shelf_posters(s, ui, "recent-movies", "Recently Added · Movies", &nd.movies, false, false))
        .child(el().h(24.0))
        .child(shelf_posters(s, ui, "recent-shows", "Recently Added · Shows", &nd.shows, false, false))
        .child(el().h(24.0));
    let menu = mock_menu(ui, 252.0, vec![
        menu_label(ui, "CONTINUE WATCHING"),
        menu_row(ui, &icons::CHEVRON_UP, "Move up", Some("Always first"), MRow::Disabled),
        menu_row(ui, &icons::CHEVRON_DOWN, "Move down", None, MRow::Disabled),
        menu_row(ui, &EYE_OFF, "Hide this row", None, MRow::Normal),
        menu_rule(),
        menu_row(ui, &icons::SLIDERS, "Customize Home…", None, MRow::Normal),
    ]);
    let overlay = el().absolute(0.0, 0.0).w_full().h_full().child(el().absolute(205.0, 102.0).child(menu));
    new_home(ui, body, vec![overlay])
}
// ── 6 & 7 · Settings › Home ─────────────────────────────────────────────────────────────────

struct SetRow {
    title: &'static str,
    meta: &'static str,
    glyph: &'static Icon,
    pinned: bool,
    locked: bool,
    visible: bool,
    disabled: bool,
}

fn settings_rows(last_only: bool) -> Vec<SetRow> {
    vec![
        SetRow { title: "Continue Watching", meta: "Always first when shown · landscape cards", glyph: &CLOCK, pinned: false, locked: true, visible: !last_only, disabled: false },
        SetRow { title: "Next Up", meta: "Landscape cards · after Continue Watching", glyph: &icons::PLAY_OUTLINE, pinned: false, locked: false, visible: false, disabled: false },
        SetRow { title: "A24 Favorites", meta: "Pinned collection · 5 films · poster cards", glyph: &COLLECTION, pinned: true, locked: false, visible: !last_only, disabled: false },
        SetRow { title: "Science Fiction", meta: "Pinned genre · poster cards", glyph: &TAG, pinned: true, locked: false, visible: !last_only, disabled: false },
        SetRow { title: "Recently Added · Movies", meta: "Movies library · poster cards", glyph: &icons::FILM, pinned: false, locked: false, visible: true, disabled: last_only },
        SetRow { title: "Recently Added · Shows", meta: "Shows library · poster cards", glyph: &icons::TV, pinned: false, locked: false, visible: !last_only, disabled: false },
        SetRow { title: "Your Playlists", meta: "Mosaic covers · your playlists", glyph: &PLAYLIST, pinned: false, locked: false, visible: !last_only, disabled: false },
        SetRow { title: "Your Collections", meta: "Mosaic covers · your collections", glyph: &COLLECTION, pinned: false, locked: false, visible: !last_only, disabled: false },
    ]
}

fn setting_switch(ui: &Ui, on: bool, disabled: bool) -> El {
    let fill = if disabled {
        if on { ui.accent().alpha(0.4) } else { Color::srgb(0x282828) }
    } else if on { ui.accent() } else { Color::srgb(0x2e2e2e) };
    let track = row().w(36.0).h(20.0).padding(2.0).radius(10.0).items_center().fill(fill)
        .border(1.0, if on && !disabled { Color::TRANSPARENT } else { white(0.07) });
    let track = if on { track.justify_end() } else { track.justify_start() };
    let knob = el().size(16.0, 16.0).radius(8.0).fill(if disabled { white(0.72) } else { Color::srgb(0xffffff) });
    if disabled { track.child(knob).opacity(0.72) } else { track.child(knob) }
}

fn set_badge(ui: &Ui, label: &str, accent: bool) -> El {
    let t = &ui.t;
    let (fill, ink) = if accent { (ui.accent().alpha(0.14), ui.accent()) } else { (white(0.06), t.text_secondary) };
    el().h(18.0).px(6.0).radius(4.0).center().fill(fill)
        .child(text(label).font(ts(10.5, 600.0)).color(ink))
}

fn unpin_btn(ui: &Ui, dim: bool) -> El {
    let t = &ui.t;
    let ink = if dim { t.text_secondary.alpha(0.65) } else { t.text_secondary };
    row().h(28.0).px(8.0).radius(6.0).gap(5.0).items_center()
        .fill(white(0.025)).border(1.0, white(0.08))
        .child(ic(&PIN_OFF, 13.0, ink))
        .child(text("Unpin").font(ts(12.0, 500.0)).color(ink))
}

fn settings_row(ui: &Ui, r: &SetRow) -> El {
    let t = &ui.t;
    let ink = if r.visible { t.text } else { t.text_secondary };
    let mut title_row = row().gap(6.0).items_center()
        .child(text(r.title).font(ts(14.0, 500.0)).color(ink).truncate());
    if r.locked { title_row = title_row.child(set_badge(ui, "Always first", false)); }
    if r.pinned { title_row = title_row.child(set_badge(ui, "Pinned", true)); }
    let lead = if r.locked {
        el().w(22.0).center().child(ic(&LOCK, 14.0, if r.visible { t.text_secondary } else { t.text_secondary.alpha(0.5) }))
    } else {
        el().w(22.0).center().child(ic(&GRIP, 15.0, white(if r.visible { 0.36 } else { 0.2 })))
    };
    row().w_full().h(62.0).px(12.0).gap(10.0).items_center()
        .child(lead)
        .child(icon_tile(ui, r.glyph, 32.0, 8.0, TileTone::Neutral).opacity(if r.visible { 1.0 } else { 0.55 }))
        .child(col().gap(2.0).grow(1.0).shrink().min_w(0.0)
            .child(title_row)
            .child(text(r.meta).font(ts(11.5, 400.0)).color(if r.visible { t.text_secondary } else { t.text_secondary.alpha(0.7) }).truncate()))
        .children(r.pinned.then(|| unpin_btn(ui, !r.visible)))
        .child(setting_switch(ui, r.visible, r.disabled))
}

fn summary_chip(ui: &Ui, label: &str) -> El {
    el().h(24.0).px(9.0).radius(12.0).center().fill(Color::srgb(0x242424)).border(1.0, Color::srgb(0x2e2e2e))
        .child(text(label).font(ts(12.0, 500.0)).color(Color::srgb(0xcfcfcf)))
}

fn note_row(ui: &Ui, glyph: &'static Icon, msg: &str) -> El {
    row().w_full().gap(8.0).items_start().px(2.0)
        .child(ic(glyph, 13.0, ui.t.text_secondary.alpha(0.8)))
        .child(text(msg).font(ts(12.0, 400.0)).color(ui.t.text_secondary).wrap())
}

pub(super) fn settings_home(s: &State, ui: &Ui, last_only: bool) -> El {
    let t = &ui.t;
    let rows = settings_rows(last_only);
    let shown = rows.iter().filter(|r| r.visible).count();
    let pinned = rows.iter().filter(|r| r.pinned).count();
    let header = row().w_full().px(28.0).pt(24.0).pb(16.0).items_center().gap(14.0)
        .child(col().gap(3.0).grow(1.0).shrink().min_w(0.0)
            .child(text("Home").font(tr(22.0, 700.0, -0.015)).color(t.text))
            .child(text("Pick what appears on Home, and drag rows into the order you like. Changes save automatically.").font(SMALL).color(t.text_secondary)))
        .child(btn(ui, Some(&icons::REFRESH), "Reset to default", Btn::Secondary));
    let summary = row().w_full().h(26.0).items_center().gap(8.0)
        .child(summary_chip(ui, &format!("{} of {} shown", shown, rows.len())))
        .child(summary_chip(ui, &format!("{} of 4 pinned", pinned)))
        .child(el().grow(1.0))
        .child(text("Up to 10 rows · 4 pinned").font(ts(12.0, 400.0)).color(t.text_secondary));
    let mut list = col().w_full().radius(12.0).clip_rounded(12.0).fill(Color::srgb(0x242424)).border(1.0, Color::srgb(0x2b2b2b));
    for (i, r) in rows.iter().enumerate() {
        if i > 0 { list = list.child(el().w_full().h(1.0).fill(Color::srgb(0x2e2e2e)).mx(12.0)); }
        list = list.child(settings_row(ui, r));
    }
    let mut notes = col().w_full().gap(9.0);
    if last_only {
        notes = notes.child(row().w_full().h(38.0).px(11.0).radius(8.0).gap(8.0).items_center()
            .fill(ui.accent().alpha(0.09)).border(1.0, ui.accent().alpha(0.22))
            .child(ic(&icons::INFO, 14.0, ui.accent()))
            .child(text("At least one row stays visible on Home. Turn on another row to hide this one.").font(ts(12.5, 500.0)).color(Color::srgb(0xdbe8fb))));
    }
    notes = notes
        .child(note_row(ui, &icons::INFO, "Drag rows to reorder. Hidden rows keep their settings and can be turned back on here."))
        .child(note_row(ui, &LOCK, "Continue Watching always stays first when it is shown. Shelves with fewer than 3 items hide themselves."))
        .child(note_row(ui, &PIN, "Pin a collection, playlist or genre from its ⋯ menu. Pinned rows can be unpinned here."));
    let content = col().w_full().grow(1.0).min_h(0.0).child(
        col().w_full().items_center().px(28.0).pt(20.0).pb(26.0).child(
            col().w_full().max_w(760.0).gap(0.0)
                .child(summary)
                .child(el().h(10.0))
                .child(list)
                .child(el().h(14.0))
                .child(notes)));
    let panel = panel_shell(ui).child(col().w_full().h_full()
        .child(header)
        .child(el().w_full().h(1.0).fill(Color::srgb(0x2e2e2e)))
        .child(content));
    let body = row().w_full().h_full().fill(t.bg).pr(8.0).pb(8.0)
        .child(studio_sidebar(ui))
        .child(panel.grow(1.0).min_h(0.0).h_full());
    let overlays = if last_only {
        let tip = col().w(254.0).radius(8.0).fill(Color::srgb(0x2e2e2e)).border(1.0, Color::srgb(0x444444))
            .shadow(8.0, 24.0, black(0.5)).px(11.0).py(9.0)
            .child(text("Home needs at least one row. Show another row to turn this off.").font(ts(12.0, 400.0)).color(Color::srgb(0xededed)).wrap());
        // The tooltip hovers above the disabled toggle in the "Recently Added · Movies" row.
        vec![el().absolute(0.0, 0.0).w_full().h_full().child(el().absolute(953.0, 394.0).child(tip))]
    } else { vec![] };
    settings_window(ui, "Home", body, overlays)
}

// ── 8 & 9 · Collection page + Pin to Home menu ──────────────────────────────────────────────

fn detail_titlebar(ui: &Ui, context: &str) -> El {
    let t = &ui.t;
    let names: Vec<&str> = vec!["Home", "Movies", "Shows", "Downloads"];
    let glyphs: Vec<Option<&Icon>> = vec![Some(&icons::HOME), Some(&icons::FILM), Some(&icons::TV), Some(&icons::DOWNLOAD)];
    let tabs = SegmentedControl::new(&names, Some(1)).icons(&glyphs).label("Pages").as_tabs().fit().build(&ui.k);
    el().w_full().h(52.0)
        .child(row().w_full().h_full().pl(82.0).pr(12.0).items_center().gap(10.0)
            .child(el().size(28.0, 28.0).center().child(ic(&icons::CHEVRON_LEFT, 17.0, t.text_secondary)))
            .child(col().gap(0.0).shrink().min_w(0.0).max_w(280.0)
                .child(text("Splice").font(STRONG).color(t.text))
                .child(text(context).font(SMALL).color(t.text_secondary).truncate()))
            .child(el().grow(1.0))
            .child(search_pill(ui))
            .child(avatar(ui, "L")))
        .child(row().pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0)).justify_center().child(tabs))
}

fn collection_action(ui: &Ui, glyph: &'static Icon, label: &str, primary: bool) -> El {
    let t = &ui.t;
    let ink = if primary { t.card } else { t.text };
    row().h(36.0).px(15.0).radius(8.0).gap(7.0).items_center()
        .fill(if primary { t.text } else { Color::srgb(0x2a2a2a) })
        .border(1.0, if primary { Color::TRANSPARENT } else { white(0.06) })
        .child(ic(glyph, 13.5, ink))
        .child(text(label).font(ts(13.5, 500.0)).color(ink))
}

fn collection_page(
    s: &State, ui: &Ui, title: &str, meta: &str, desc: &str,
    items: &[Item], cover: &[Item], menu: El, menu_w: f32,
) -> El {
    let t = &ui.t;
    let title_col = col().gap(5.0).grow(1.0).shrink().min_w(0.0)
        .child(text("COLLECTION").font(tr(11.0, 700.0, 1.0)).color(ui.accent()))
        .child(text(title).font(tr(34.0, 700.0, -0.02)).color(t.text))
        .child(text(meta).font(ts(13.0, 400.0)).color(t.text_secondary))
        .child(el().h(3.0))
        .child(text(desc).font(ts(14.0, 400.0)).color(Color::srgb(0xc8c8c8)).max_w(620.0).wrap().max_lines(2));
    let header = row().w_full().gap(22.0).items_center()
        .child(mosaic_grid(s, ui, cover, 164.0, 164.0, 12.0))
        .child(title_col);
    let dots = el().size(36.0, 36.0).radius(8.0).center().fill(Color::srgb(0x353535)).border(1.0, white(0.16))
        .child(ic(&icons::MORE, 16.0, t.text));
    let actions = row().w_full().items_center().gap(8.0)
        .child(collection_action(ui, &icons::PLAY, "Play all", true))
        .child(collection_action(ui, &SHUFFLE, "Shuffle", false))
        .child(el().grow(1.0))
        .child(dots);
    let cards = items.iter().fold(row().gap(16.0), |r, it| r.child(poster_card(s, ui, &format!("collection-{title}"), it, 150.0)));
    let grid_head = row().w_full().gap(10.0).items_center()
        .child(text("In this collection").font(ts(18.0, 600.0)).color(t.text))
        .child(text(format!("{} titles", items.len())).font(SMALL).color(t.text_secondary));
    let content = col().w_full().px(24.0).pt(22.0).pb(24.0).gap(0.0)
        .child(header)
        .child(el().h(20.0))
        .child(divider(ui))
        .child(el().h(16.0))
        .child(actions)
        .child(el().h(22.0))
        .child(grid_head)
        .child(el().h(12.0))
        .child(cards);
    let menu_x = 1408.0 - menu_w;
    let overlay = el().absolute(0.0, 0.0).w_full().h_full().child(el().absolute(menu_x, 316.0).child(menu));
    col().w_full().h_full().fill(t.bg)
        .child(detail_titlebar(ui, title))
        .child(panel_shell(ui).child(content).grow(1.0).min_h(0.0).mx(8.0).mb(8.0))
        .child(overlay)
}

fn pin_menu_enabled(ui: &Ui) -> El {
    let t = &ui.t;
    mock_menu(ui, 272.0, vec![
        menu_row(ui, &PIN, "Pin to Home", None, MRow::Active),
        menu_rule(),
        menu_row(ui, &icons::PLAY, "Play all", None, MRow::Normal),
        menu_row(ui, &PLAYLIST, "Add to playlist…", None, MRow::Normal),
        menu_row(ui, &icons::PENCIL, "Edit collection", None, MRow::Normal),
        menu_rule(),
        col().w_full().px(11.0).pt(1.0).pb(5.0)
            .child(text("Pinned rows appear after Next Up. Reorder or unpin them in Settings › Home.").font(ts(11.5, 400.0)).color(t.text_secondary).wrap()),
    ])
}

fn pin_menu_capped(ui: &Ui) -> El {
    let t = &ui.t;
    mock_menu(ui, 296.0, vec![
        menu_row(ui, &PIN, "Pin to Home", Some("4 of 4 pinned"), MRow::Disabled),
        col().w_full().px(11.0).pt(1.0).pb(7.0)
            .child(text("Home can show up to 4 pinned rows. Unpin one to add this.").font(ts(12.0, 400.0)).color(t.text_secondary).wrap()),
        menu_rule(),
        menu_row(ui, &icons::SLIDERS, "Manage pinned rows…", None, MRow::Normal),
    ])
}

pub(super) fn collection_pin(s: &State, ui: &Ui, capped: bool) -> El {
    let nd = new_data(s);
    if !capped {
        let cover: Vec<Item> = nd.a24.iter().take(4).cloned().collect();
        collection_page(
            s, ui, "A24 Favorites", "5 films · 2022–2023 · 10h 14m",
            "Quiet, strange and unforgettable — our favourite A24 films, together in one place and made to be watched in any order.",
            &nd.a24, &cover, pin_menu_enabled(ui), 272.0,
        )
    } else {
        let cover: Vec<Item> = nd.weekend.iter().take(4).cloned().collect();
        collection_page(
            s, ui, "Weekend Classics", "5 films · 2016–2023 · 9h 42m",
            "Slow films for a Sunday with nowhere to be: long walks, small rooms and perfect days.",
            &nd.weekend, &cover, pin_menu_capped(ui), 296.0,
        )
    }
}