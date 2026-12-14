//! The browse pages: Home's shelves, the Movies and Shows grids, the Search page, and the bottom
//! tab bar that ties them together. These are phone layouts: three-ish columns, 44 pt targets,
//! no hover-only affordances, and long-press for item actions.

use super::ui::{self, BODY_STRONG, HIT, MARGIN, SMALL, TAB_H};
use super::{Sheet, Tab};
use crate::api::Library;
use crate::icons;
use crate::{Grid, Load, State, Tab as BrowseTab};
use rune::{col, el, icon, row, text, El, ScrollSpec, TextStyle};

/// The poster width for a three-column-phone shelf or grid.
fn card_w(u: &ui::Frame) -> f32 { ((u.content_w() - 24.0) / 3.0).round().clamp(96.0, 132.0) }

fn kind(tab: BrowseTab) -> &'static str { if tab == BrowseTab::Movies { "movies" } else { "tvshows" } }

pub fn tab_bar(s: &State, u: &ui::Frame) -> El {
    let tabs: [(Tab, &str, &'static rune::Icon); 5] = [
        (Tab::Home, "Home", &icons::HOME),
        (Tab::Movies, "Movies", &icons::FILM),
        (Tab::Shows, "Shows", &icons::TV),
        (Tab::Search, "Search", &icons::SEARCH),
        (Tab::Profile, "Profile", &icons::USER),
    ];
    let item_w = (u.w - u.left - u.right) / tabs.len() as f32;
    let items = tabs.iter().fold(row().w_full().h(TAB_H), |r, (tab, label, glyph)| {
        let on = s.ios.tab == *tab;
        let color = if on { u.accent() } else { u.t.text_secondary };
        let tab = *tab;
        r.child(col().key(format!("ios/tab/{:?}", tab)).w(item_w).h(TAB_H).center().gap(2.0)
            .role("tab").label(*label).checked(on).focusable(true)
            .on_press(move |s: &mut State, tx: &mut rune::Tx| crate::ios::select_tab(s, tab, tx))
            .child(icon(glyph, 24.0).color(color).a11y_hidden())
            .child(text(*label).font(TextStyle::new(10.5, 500.0)).color(color)))
    });
    col().key("ios/tabbar").w_full().h(TAB_H + u.bottom).pb(u.bottom).pl(u.left).pr(u.right)
        .fill(u.t.bg).border_sides([1.0, 0.0, 0.0, 0.0], ui::hairline(u))
        .child(items)
        .pin(Some(0.0), None, Some(0.0), Some(0.0))
}

pub fn home(s: &State, u: &ui::Frame) -> El {
    let avatar = s.session.as_ref()
        .and_then(|x| s.profiles.get(&x.user_id))
        .map(|p| {
            el().key("ios/account").size(HIT, HIT).radius(22.0).center()
                .role("button").label("Account").focusable(true)
                .on_press(|s: &mut State| s.ios.sheet = Some(Sheet::Account))
                .child(ui::avatar(s, u, p, 32.0))
        });
    let mut body = col().w_full().gap(2.0)
        .child(ui::large_header(u, "Home", avatar))
        .child(el().h(4.0));
    match &s.home {
        None | Some(Load::Loading) => {
            body = body.child((0..3).fold(col().w_full().gap(26.0), |c, i| c.child(
                col().w_full().gap(10.0).pt(18.0)
                    .child(el().w(MARGIN + 130.0).h(20.0).radius(6.0).fill(u.t.control_track).ml(MARGIN))
                    .child(row().gap(12.0).pl(MARGIN).children((0..3).map(|j| el()
                        .key(format!("ios/home/wait/{i}/{j}")).w(card_w(u)).h(card_w(u) * 1.5)
                        .radius(10.0).fill(u.t.control_track)))))));
        }
        Some(Load::Failed(e)) => body = body.child(ui::status(u, e, true, Some(crate::retry))),
        Some(Load::Ready(rows)) if rows.iter().all(|r| r.1.is_empty()) =>
            body = body.child(ui::status(u, "Nothing here yet. Add libraries in Jellyfin, or refresh.", false, Some(crate::retry))),
        Some(Load::Ready(rows)) => {
            let w = card_w(u);
            for (title, items) in rows.iter().filter(|r| !r.1.is_empty()) {
                body = body
                    .child(ui::section_header(u, title, None))
                    .child(ui::poster_shelf(s, u, items, w));
            }
            body = body.child(el().h(24.0));
        }
    }
    el().key("ios/home").w_full().h_full().scroll(ScrollSpec::default()).child(body)
}

pub fn library(s: &State, u: &ui::Frame, tab: BrowseTab) -> El {
    let title = if tab == BrowseTab::Movies { "Movies" } else { "Shows" };
    let refresh = Some(ui::icon_button(u, "ios/library/refresh", &icons::REFRESH, "Refresh")
        .on_press(|s: &mut State, _: &mut rune::Tx| crate::refresh(s)));
    if s.tab != tab {
        // The tab handler normally opens the shared page first; if a launch or profile switch
        // landed elsewhere, don't read the wrong library list.
        return col().w_full().h_full().child(ui::large_header(u, title, refresh))
            .child(ui::status(u, "This page is loading…", false, None));
    }
    let libs = crate::libraries_for(s, tab);
    let current: Option<Library> = crate::current_library(s);
    let mut body = col().w_full().child(ui::large_header(u, title, refresh));
    if libs.len() > 1 {
        let chips = libs.iter().fold(row().w_full().gap(8.0).px(MARGIN).py(8.0), |r, l| {
            let id = l.id.clone();
            r.child(ui::chip(u, format!("ios/lib/{}", l.id), &l.name, current.as_ref().is_some_and(|c| c.id == l.id))
                .on_press(move |s: &mut State| crate::pick_library(s, id.clone())))
        });
        body = body.child(el().w_full().scroll_x().child(chips));
    }
    match (&s.libs, &current) {
        (None | Some(Load::Loading), _) => body = body.child(ui::status(u, "Loading…", false, None)),
        (Some(Load::Failed(e)), _) => body = body.child(ui::status(u, e, true, Some(crate::retry))),
        (Some(Load::Ready(_)), None) => {
            let msg = if tab == BrowseTab::Movies { "No movie libraries." } else { "No TV libraries." };
            body = body.child(ui::status(u, msg, false, Some(crate::retry)));
        }
        (Some(Load::Ready(_)), Some(lib)) => match s.grids.get(&lib.id) {
            None | Some(Load::Loading) => body = body.child(ui::status(u, "Loading…", false, None)),
            Some(Load::Failed(e)) => body = body.child(ui::status(u, e, true, Some(crate::retry))),
            Some(Load::Ready(g)) => body = body.child(grid(s, u, &lib, g)),
        },
    }
    body = body.child(el().h(24.0 + u.bottom));
    let lib_id = current.map(|l| l.id);
    let mut scroll = el().key(format!("ios/scroll/{}", kind(tab))).w_full().h_full().scroll(ScrollSpec::default()).child(body);
    if let Some(id) = lib_id {
        scroll = scroll.on_scroll_tail_gap(600.0, move |s: &mut State, far| crate::near_end(s, id.clone(), !far));
    }
    scroll
}

fn grid(s: &State, u: &ui::Frame, _lib: &Library, g: &Grid) -> El {
    let gap = 12.0;
    let avail = (u.w - u.left - u.right - 2.0 * MARGIN).max(100.0);
    let cols = (((avail + gap) / (108.0 + gap)).floor() as usize).max(2);
    let w = ((avail - gap * (cols.saturating_sub(1)) as f32) / cols as f32).floor();
    let mut c = col().w_full().gap(0.0)
        .child(text(format!("{} {}", g.total, if g.total == 1 { "title" } else { "titles" }))
            .font(SMALL).color(u.t.text_secondary).px(MARGIN).pb(10.0));
    if g.items.is_empty() {
        return c.child(ui::status(u, "This library is empty.", false, Some(crate::retry)));
    }
    let cards = g.items.iter().fold(row().w_full().gap(gap).flex_wrap(), |r, it| r.child(ui::poster(s, u, it, w)));
    c = c.child(cards.px(MARGIN));
    if g.items.len() < g.total {
        let tail = match &g.more {
            Some(Load::Failed(e)) => col().gap(8.0).center()
                .child(text(format!("Couldn't load more: {e}")).font(SMALL).color(u.danger()).center().wrap())
                .child(el().h(40.0).px(16.0).center().radius(10.0).fill(u.t.control_track)
                    .role("button").label("Retry").focusable(true)
                    .on_press(|s: &mut State| crate::retry_more(s))
                    .child(text("Retry").font(SMALL).color(u.t.text))),
            _ => row().center().child(text("Loading…").font(SMALL).color(u.t.text_secondary)),
        };
        c = c.child(tail.key("ios/grid-tail").py(16.0));
    }
    c
}

pub fn search(s: &State, u: &ui::Frame) -> El {
    let field = row().key("ios/search/field").w_full().h(44.0).px(12.0).gap(8.0).items_center()
        .radius(10.0).fill(u.t.control_track)
        .child(icon(&icons::SEARCH, 17.0).color(u.t.text_secondary).a11y_hidden())
        .child(rune::text_input(&s.nav_search.search.query, TextStyle::new(17.0, 400.0))
            .key("ios/search/input").label("Search")
            .placeholder("Movies and shows", u.t.text_secondary).color(u.t.text)
            .single_line().grow(1.0).h(42.0).align_y(rune::Align::Center)
            .select_all_on_focus(true)
            .on_edit(|s: &mut State| &mut s.nav_search.search.query)
            .on_input_change(|s: &mut State, tx: &mut rune::Tx| { tx.animated(); crate::nav_query_changed(s); }));
    let mut body = col().w_full().child(ui::large_header(u, "Search", None))
        .child(field.px(MARGIN).pb(10.0));
    let term = s.nav_search.search.term();
    if term.chars().count() < crate::MIN_QUERY {
        body = body.child(ui::status(u, "Search your library for movies and shows.", false, None));
    } else {
        let rows = crate::nav_results(s);
        if rows.is_empty() {
            let msg = match (&s.nav_search.search.hits, s.nav_search.search.waiting) {
                (None, true) => "Searching…".to_string(),
                (Some(Err(_)), _) => "Couldn't search right now.".to_string(),
                (Some(Ok(_)), _) => format!("No results for “{}”", s.nav_search.search.hits_term),
                _ => "Searching…".to_string(),
            };
            body = body.child(ui::status(u, &msg, matches!(s.nav_search.search.hits, Some(Err(_))), None));
        } else {
            let mut list = col().w_full();
            let mut group = "";
            for r in rows.into_iter() {
                if r.group != group {
                    group = r.group;
                    list = list.child(text(group).font(TextStyle::new(12.0, 600.0)).color(u.t.text_secondary)
                        .px(MARGIN).pt(16.0).pb(4.0));
                }
                let url = s.poster_url(r.image.as_ref());
                let label = r.label.clone();
                let info = r.info.clone();
                let hash = r.hash.clone();
                let title = r.label.clone();
                let pick = r.pick;
                list = list.child(row().key(format!("ios/search/{}", r.key)).w_full().min_h(86.0)
                    .px(MARGIN).py(7.0).gap(12.0).items_center()
                    .role("button").label(title.as_str()).focusable(true)
                    .hover_fill(u.t.hover)
                    .on_press(move |s: &mut State| if let crate::Pick::Item(it) = &pick { crate::ios::open_detail(s, it); })
                    .child(ui::picture(s, u, url, hash.as_ref(), &label, 52.0, 78.0, 8.0))
                    .child(col().gap(4.0).grow(1.0).shrink().min_w(0.0)
                        .child(text(label).font(BODY_STRONG).color(u.t.text).truncate())
                        .child(text(info).font(SMALL).color(u.t.text_secondary).truncate())));
            }
            body = body.child(list);
        }
    }
    body = body.child(el().h(24.0 + u.bottom.max(u.keyboard)));
    el().key("ios/search").w_full().h_full().scroll(ScrollSpec::default()).child(body)
}
