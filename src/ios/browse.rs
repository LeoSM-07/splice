//! The browse pages: Home's shelves, the Movies and Shows grids and the Search page. These are
//! phone layouts: three-ish columns, 44 pt targets, no hover-only affordances, and long-press for
//! item actions. The bottom bar itself is UIKit (`tab_bar.rs`), not drawn here.

use super::ui::{self, BODY_STRONG, HIT, MARGIN, SMALL};
use super::Sheet;
use crate::api::Library;
use crate::icons;
use crate::{Grid, Load, State, Tab as BrowseTab};
use rune::{col, el, icon, row, text, El, TextStyle};

/// The poster width for a three-column-phone shelf or grid.
fn card_w(u: &ui::Frame) -> f32 { ((u.content_w() - 24.0) / 3.0).round().clamp(96.0, 132.0) }

fn kind(tab: BrowseTab) -> &'static str { if tab == BrowseTab::Movies { "movies" } else { "tvshows" } }

pub fn home(s: &State, u: &ui::Frame) -> El {
    let avatar = s.session.as_ref()
        .and_then(|x| s.profiles.get(&x.user_id))
        .map(|p| {
            el().key("ios/account").size(HIT, HIT).radius(22.0).center()
                .role("button").label("Account").focusable(true)
                .on_press(|s: &mut State| s.ios.sheet = Some(Sheet::Account))
                .child(ui::avatar(s, u, p, 32.0))
        });
    let trailing = row().gap(4.0).items_center()
        .child(super::selection::select_button(s, u, "ios/home/select", crate::selection::HOME_SCOPE))
        .children(avatar);
    let mut body = col().w_full().gap(2.0)
        .child(ui::large_header(u, "Home", Some(trailing)))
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
                    .child(ui::poster_shelf(s, u, title, items, w, crate::selection::HOME_SCOPE));
            }
        }
    }
    body = body.child(el().h(24.0 + u.bottom));
    ui::vscroll("ios/home").h_full().on_scroll_offset(|pos| crate::images::note_scroll_y(pos.offset[1])).child(body)
}

pub fn library(s: &State, u: &ui::Frame, tab: BrowseTab) -> El {
    let title = if tab == BrowseTab::Movies { "Movies" } else { "Shows" };
    let current: Option<Library> = crate::current_library(s);
    let sel_scope = current.as_ref().map(|l| crate::selection::grid_scope(&l.id)).unwrap_or_default();
    let trailing = Some(row().gap(4.0).items_center()
        .child(super::selection::select_button(s, u, "ios/library/select", &sel_scope))
        .child(ui::icon_button(u, "ios/library/refresh", &icons::REFRESH, "Refresh")
            .on_press(|s: &mut State, _: &mut rune::Tx| crate::refresh(s))));
    if s.tab != tab {
        // The tab handler normally opens the shared page first; if a launch or profile switch
        // landed elsewhere, don't read the wrong library list.
        return col().w_full().h_full().child(ui::large_header(u, title, trailing))
            .child(ui::status(u, "This page is loading…", false, None));
    }
    let libs = crate::libraries_for(s, tab);
    let mut body = col().w_full().child(ui::large_header(u, title, trailing));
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
    let mut scroll = ui::vscroll(format!("ios/scroll/{}", kind(tab))).h_full().on_scroll_offset(|pos| crate::images::note_scroll_y(pos.offset[1])).child(body);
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
    let sel_scope = crate::selection::grid_scope(&_lib.id);
    let cards = g.items.iter().fold(row().w_full().gap(gap).flex_wrap(), |r, it| r.child(ui::poster(s, u, &_lib.id, it, w, &sel_scope, false)));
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
    let trailing = Some(super::selection::select_button(s, u, "ios/search/select", crate::selection::SEARCH_SCOPE));
    let mut body = col().w_full().child(ui::large_header(u, "Search", trailing))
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
                let url = s.poster_url_w(r.image.as_ref(), 52.0);
                let label = r.label.clone();
                let info = r.info.clone();
                let hash = r.hash.clone();
                let title = r.label.clone();
                let pick = r.pick;
                let item_opt = match &pick { crate::Pick::Item(it) => Some(it.clone()), _ => None };
                let sel_item = item_opt.as_ref().is_some_and(|it| s.selection.in_scope(crate::selection::SEARCH_SCOPE, &it.id));
                let show_badge = item_opt.as_ref().is_some_and(|it| s.selection.shows_affordance(crate::selection::SEARCH_SCOPE, &it.id));
                let thumb = ui::picture(s, u, format!("ios/search/{}", r.key), url, hash.as_ref(), &label, 52.0, 78.0, 8.0);
                let thumb = if item_opt.is_some() && show_badge {
                    el().size(52.0, 78.0).child(thumb).child(super::selection::search_badge(u, sel_item))
                } else { thumb };
                let mut row_el = row().key(format!("ios/search/{}", r.key)).w_full().min_h(86.0)
                    .px(MARGIN).py(7.0).gap(12.0).items_center()
                    .role("button").label(title.as_str()).focusable(true)
                    .hover_fill(u.t.hover);
                if let Some(item) = item_opt {
                    let id = item.id.clone();
                    let (scope_plain, id_plain) = (crate::selection::SEARCH_SCOPE.to_string(), id.clone());
                    let (scope_toggle, id_toggle) = (crate::selection::SEARCH_SCOPE.to_string(), id.clone());
                    let (scope_range, id_range) = (crate::selection::SEARCH_SCOPE.to_string(), id.clone());
                    let (scope_range_add, id_range_add) = (crate::selection::SEARCH_SCOPE.to_string(), id.clone());
                    let target = crate::card_menu::Target::item(&item);
                    let (scope_long, id_long) = (crate::selection::SEARCH_SCOPE.to_string(), id);
                    row_el = row_el
                        .on_press(move |s: &mut State, tx: &mut rune::Tx| {
                            if crate::selection::click_plain(s, &scope_plain, &id_plain, tx) { return; }
                            if let crate::Pick::Item(it) = &pick { crate::ios::open_detail(s, it); }
                        })
                        .on_press_with(rune::Mods::CMD, move |s: &mut State, tx: &mut rune::Tx| crate::selection::click_modified(s, &scope_toggle, &id_toggle, crate::selection::Modifier::Toggle, tx))
                        .on_press_with(rune::Mods::SHIFT, move |s: &mut State, tx: &mut rune::Tx| crate::selection::click_modified(s, &scope_range, &id_range, crate::selection::Modifier::Range, tx))
                        .on_press_with(rune::Mods::CMD.union(rune::Mods::SHIFT), move |s: &mut State, tx: &mut rune::Tx| crate::selection::click_modified(s, &scope_range_add, &id_range_add, crate::selection::Modifier::Range, tx))
                        .on_long_press(move |s: &mut State, _: rune::PointerEvent, tx: &mut rune::Tx| crate::selection::long_press(s, &scope_long, &id_long, tx))
                        .long_press_pointer_kinds([rune::PointerKind::Touch, rune::PointerKind::Pen])
                        .on_secondary_press(move |s: &mut State, _: rune::PointerPress, _: &mut rune::Tx| {
                            s.ios.sheet = Some(Sheet::Actions(target.clone()));
                        });
                } else {
                    row_el = row_el.on_press(move |s: &mut State| if let crate::Pick::Item(it) = &pick { crate::ios::open_detail(s, it); });
                }
                list = list.child(row_el
                    .child(thumb)
                    .child(col().gap(4.0).grow(1.0).shrink().min_w(0.0)
                        .child(text(label).font(BODY_STRONG).color(u.t.text).truncate())
                        .child(text(info).font(SMALL).color(u.t.text_secondary).truncate())));
            }
            body = body.child(list);
        }
    }
    body = body.child(el().h(24.0 + u.bottom.max(u.keyboard)));
    ui::vscroll("ios/search").h_full().on_scroll_offset(|pos| crate::images::note_scroll_y(pos.offset[1])).child(body)
}
