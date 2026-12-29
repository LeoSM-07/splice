//! A pushed detail page: backdrop hero with the poster and title, play, overview, seasons and
//! episodes, cast and "More Like This". Playback is stubbed on iOS, so Play/Resume and episode
//! taps raise the shared "not available" notice; long-press on an episode opens its action sheet.

use super::ui::{self, BODY, BODY_STRONG, CAPTION, MARGIN, SMALL};
use super::Sheet;
use crate::api::{Episode, Info, Item, Person};
use crate::icons;
use crate::{Detail, Load, State};
use rune::{col, el, icon, row, text, El, TextStyle};

const HERO_H: f32 = 268.0;
const POSTER_W: f32 = 96.0;
const STILL_W: f32 = 128.0;
const STILL_H: f32 = 72.0;

pub fn view(s: &State, u: &ui::Frame, d: &Detail) -> El {
    let title = match &d.info { Load::Ready(i) => i.title.clone(), _ => String::new() };
    let target = match &d.info {
        Load::Ready(info) => Some(crate::card_menu::Target::item(&item(info))),
        _ => None,
    };
    let more = target.map(|t| ui::glyph_button(u, "ios/detail/more", "•••", "More")
        .on_press(move |s: &mut State| s.ios.sheet = Some(Sheet::DetailActions(t.clone()))));
    let mut body = col().w_full().gap(0.0);
    match &d.info {
        Load::Loading => body = body.child(ui::status(u, "Loading…", false, None)),
        Load::Failed(e) => body = body.child(ui::status(u, e, true, Some(crate::retry_detail))),
        Load::Ready(info) => {
            body = body
                .child(hero(s, u, d, info))
                .child(actions(s, u, d, info));
            if !info.overview.is_empty() {
                body = body.child(overview(s, u, d, info));
            }
            if info.kind == "Series" {
                body = body.child(episodes(s, u, d, info));
            }
            body = body.child(cast(s, u, info));
            body = body.child(similar(s, u, d));
        }
    }
    body = body.child(el().h(32.0 + u.bottom));
    col().key("ios/detail").w_full().h_full().fill(u.t.bg)
        .child(col().w_full().pt(u.top).pl(u.left).pr(u.right).child(ui::nav_bar(u, &title, more)))
        .child(ui::vscroll("ios/detail/scroll").grow(1.0).min_h(0.0).on_scroll_offset(|pos| crate::images::note_scroll_y(pos.offset[1])).child(body))
}

fn item(info: &Info) -> Item {
    Item {
        id: info.id.clone(), kind: info.kind.clone(), title: info.title.clone(), year: info.year.clone(),
        image: info.poster.clone(), backdrop: info.backdrop.clone(), logo: info.logo.clone(),
        image_hash: info.poster_hash.clone(), backdrop_hash: info.backdrop_hash.clone(), ..Default::default()
    }
}

fn meta(info: &Info, d: &Detail) -> String {
    let mut out = Vec::new();
    if !info.year.is_empty() { out.push(info.year.clone()); }
    if let Some(r) = &info.rating { out.push(r.clone()); }
    if let Some(r) = &info.runtime { out.push(r.clone()); }
    if let Some(Load::Ready(list)) = &d.seasons {
        out.push(if list.len() == 1 { "1 season".into() } else { format!("{} seasons", list.len()) });
    }
    if let Some(score) = info.score { out.push(format!("★ {score:.1}")); }
    out.join("  ·  ")
}

fn hero(s: &State, u: &ui::Frame, d: &Detail, info: &Info) -> El {
    let backdrop = ui::backdrop(s, u, format!("ios/detail/{}/backdrop", info.id), s.backdrop_url_w(info.backdrop.as_ref(), u.w), info.backdrop_hash.as_ref(), &info.title, u.w, HERO_H);
    // Carry the opaque end of the scrim past the band's bottom edge so a fractional scroll or
    // pixel offset cannot show the backdrop through an anti-aliased boundary row.
    let bleed = crate::view::HERO_SCRIM_BLEED;
    let scrim_stop = HERO_H / (HERO_H + bleed);
    let scrim = el().key("ios/detail/scrim").pin(Some(0.0), Some(0.0), Some(0.0), Some(-bleed))
        .linear_gradient(std::f32::consts::PI, [
            (0.0, u.t.bg.alpha(0.0)),
            (0.5 * scrim_stop, u.t.bg.alpha(0.35)),
            (scrim_stop, u.t.bg),
            (1.0, u.t.bg),
        ]);
    let mut poster = ui::picture(s, u, format!("ios/detail/{}/poster", info.id), s.poster_url_w(info.poster.as_ref(), POSTER_W), info.poster_hash.as_ref(), &info.title, POSTER_W, POSTER_W * 1.5, 10.0);
    poster = poster.key("ios/detail/poster");
    let meta = meta(info, d);
    let genres = info.genres.join(", ");
    let text_block = col().gap(4.0).grow(1.0).shrink().min_w(0.0)
        .child(text(info.title.as_str()).font(ui::TITLE).color(u.t.text).max_lines(3).wrap())
        .children((!meta.is_empty()).then(|| text(meta).font(CAPTION).color(u.t.text_secondary).max_lines(2).wrap()))
        .children((!genres.is_empty()).then(|| text(genres).font(CAPTION).color(u.t.text_secondary).max_lines(2).wrap()));
    el().key("ios/detail/hero").w_full().h(HERO_H).fill(u.t.control_track)
        .child(backdrop)
        .child(scrim)
        .child(row().w_full().pin(Some(MARGIN), None, Some(MARGIN), Some(12.0)).gap(14.0).items_end()
            .child(poster)
            .child(text_block))
}

/// Presses the open page's Play/Resume button (debug start positions).
#[cfg(debug_assertions)]
pub fn press_play(s: &mut State) {
    let Some(d) = s.top_item() else { return };
    let Load::Ready(info) = &d.info else { return };
    let (id, title, sub, resume) = play_target(d, info);
    crate::playback::play(s, id, title, sub, resume);
}

fn play_target(d: &Detail, info: &Info) -> (String, String, String, f64) {
    if info.kind == "Series" {
        let (shown, _) = shown_episodes(d);
        if let Some(e) = shown.and_then(|eps| {
            eps.iter().find(|e| !e.played && e.resume > 0.0)
                .or_else(|| eps.iter().find(|e| !e.played))
                .or_else(|| eps.first())
        }) {
            let sub = match (e.season, e.number) {
                (Some(a), Some(b)) => format!("S{a}:E{b}"),
                (_, Some(b)) => format!("E{b}"),
                _ => String::new(),
            };
            return (e.id.clone(), info.title.clone(), format!("{} {sub}", e.title), if e.played { 0.0 } else { e.resume });
        }
    }
    (info.id.clone(), info.title.clone(), info.year.clone(), info.resume)
}

fn actions(s: &State, u: &ui::Frame, d: &Detail, info: &Info) -> El {
    let (id, title, sub, resume) = play_target(d, info);
    let label = if resume > 0.0 { format!("Resume from {}", crate::playback::clock(resume)) } else { "Play".to_string() };
    let target = crate::card_menu::Target::item(&item(info));
    let _ = s;
    row().key("ios/detail/actions").w_full().px(MARGIN).pt(16.0).gap(10.0).instant_changes()
        .child(el().key("ios/detail/play").h(50.0).grow(1.0).radius(12.0).center()
            .role("button").label(label.as_str()).focusable(true)
            .fill(u.t.text)
            .on_press(move |s: &mut State| crate::playback::play(s, id.clone(), title.clone(), sub.clone(), resume))
            .child(row().gap(8.0).center()
                .child(icon(&icons::PLAY, 17.0).color(u.t.bg).a11y_hidden())
                .child(text(label.as_str()).font(BODY_STRONG).color(u.t.bg).max_lines(1).truncate())))
        .child(el().key("ios/detail/more2").size(50.0, 50.0).radius(12.0).center()
            .role("button").label("More").focusable(true).fill(u.t.control_track)
            .on_press(move |s: &mut State| s.ios.sheet = Some(Sheet::DetailActions(target.clone())))
            .child(text("•••").font(TextStyle::new(17.0, 700.0)).color(u.t.text)))
}

fn overview(s: &State, u: &ui::Frame, d: &Detail, info: &Info) -> El {
    let _ = s;
    let long = info.overview.len() > 360;
    let mut txt = text(info.overview.as_str()).font(BODY).color(u.t.text).wrap();
    if !d.overview_open { txt = txt.max_lines(4); }
    let mut c = col().w_full().px(MARGIN).pt(18.0).gap(8.0).child(txt);
    if long {
        c = c.child(el().key("ios/detail/overview-toggle").h(36.0).center().role("button")
            .label(if d.overview_open { "Show less" } else { "Show more" }).focusable(true)
            .on_press(|s: &mut State| crate::toggle_overview(s))
            .child(text(if d.overview_open { "Show less" } else { "Show more" })
                .font(TextStyle::new(15.0, 550.0)).color(u.accent())));
    }
    c
}

fn shown_episodes(d: &Detail) -> (Option<&Vec<Episode>>, bool) {
    let ready = |id: &Option<String>| match id.as_ref().and_then(|id| d.episodes.get(id)) {
        Some(Load::Ready(e)) => Some(e), _ => None,
    };
    match ready(&d.season) {
        Some(e) => (Some(e), false),
        None => (ready(&d.prev_season), true),
    }
}

fn episodes(s: &State, u: &ui::Frame, d: &Detail, info: &Info) -> El {
    let sel = d.season.as_ref().map(|season| {
        super::selection::select_button(s, u, "ios/detail/select", &crate::selection::episodes_scope(&info.id, season))
    });
    let mut c = col().w_full().gap(0.0)
        .child(ui::section_header(u, "Episodes", sel));
    if let Some(Load::Ready(list)) = &d.seasons && !list.is_empty() {
        let row = list.iter().fold(row().gap(8.0), |r, season| {
            let id = season.id.clone();
            r.child(ui::chip(u, format!("ios/season/{}", season.id), &season.name, d.season.as_deref() == Some(season.id.as_str()))
                .on_press(move |s: &mut State| crate::pick_season(s, id.clone(), false)))
        });
        c = c.child(el().w_full().scroll_x().child(row.px(MARGIN).pb(12.0)));
    }
    let (shown, stale) = shown_episodes(d);
    let failed = d.season.as_ref().and_then(|id| d.episodes.get(id)).and_then(|l| match l {
        Load::Failed(e) => Some(e.clone()), _ => None,
    });
    if let Some(e) = failed {
        return c.child(ui::status(u, &e, true, Some(crate::retry_detail)));
    }
    match shown {
        Some(list) if list.is_empty() => c = c.child(ui::status(u, "No episodes.", false, None)),
        Some(list) => {
            let mut list_el = col().w_full().gap(10.0).px(MARGIN);
            if stale { list_el = list_el.opacity(0.5).inert(); }
            for e in list {
                list_el = list_el.child(episode(s, u, e, info, d.season.clone()));
            }
            c = c.child(list_el);
        }
        None => {
            c = c.child((0..3).fold(col().w_full().gap(10.0).px(MARGIN), |c, i| {
                c.child(el().key(format!("ios/episode/wait/{i}")).w_full().h(88.0).radius(10.0).fill(u.t.control_track))
            }));
        }
    }
    c
}

fn episode(s: &State, u: &ui::Frame, e: &Episode, info: &Info, season_id: Option<String>) -> El {
    let target = crate::card_menu::Target::episode(e, info, season_id.clone());
    let sel_scope = crate::selection::episodes_scope(&info.id, season_id.as_deref().unwrap_or(""));
    let selected = s.selection.in_scope(&sel_scope, &e.id);
    let show_badge = s.selection.shows_affordance(&sel_scope, &e.id);
    let (id, title, name, resume) = (e.id.clone(), info.title.clone(), e.title.clone(), if e.played { 0.0 } else { e.resume });
    let mut still = ui::picture(s, u, format!("ios/episode/{}", e.id), s.still_url_w(e.still.as_ref(), STILL_W), e.still_hash.as_ref(), &e.title, STILL_W, STILL_H, 8.0);
    if let Some(p) = e.progress.filter(|_| !e.played) {
        still = still
            .child(el().pin(Some(0.0), None, Some(0.0), Some(0.0)).h(3.0).fill(u.t.edge))
            .child(el().pin(Some(0.0), None, None, Some(0.0)).h(3.0).w(STILL_W * p as f32).fill(u.accent()));
    }
    if selected { still = still.child(super::selection::ring(u, STILL_W, STILL_H, 8.0)); }
    if show_badge { still = still.child(super::selection::card_badge(u, selected)); }
    let number = match e.number {
        Some(n) => format!("{n}. {}", e.title),
        None => e.title.clone(),
    };
    let mut sub = e.runtime.clone().unwrap_or_default();
    if e.played {
        sub = if sub.is_empty() { "Watched".into() } else { format!("{sub} · Watched") };
    } else if let Some(p) = e.progress {
        sub = if sub.is_empty() { format!("{}% watched", (p * 100.0).round()) } else { format!("{sub} · {}% watched", (p * 100.0).round()) };
    }
    let (scope_plain, id_plain) = (sel_scope.clone(), e.id.clone());
    let (scope_toggle, id_toggle) = (sel_scope.clone(), e.id.clone());
    let (scope_range, id_range) = (sel_scope.clone(), e.id.clone());
    let (scope_range_add, id_range_add) = (sel_scope.clone(), e.id.clone());
    let (scope_long, id_long) = (sel_scope, e.id.clone());
    row().key(format!("ios/episode/{}", e.id)).w_full().min_h(STILL_H + 16.0).padding(8.0).gap(12.0)
        .radius(10.0).fill(if selected { u.t.control_track } else { rune::Color::TRANSPARENT }).hover_fill(u.t.hover)
        .role("button").label(e.title.as_str()).focusable(true)
        .on_press(move |s: &mut State, tx: &mut rune::Tx| {
            if crate::selection::click_plain(s, &scope_plain, &id_plain, tx) { return; }
            crate::playback::play(s, id.clone(), title.clone(), name.clone(), resume);
        })
        .on_press_with(rune::Mods::CMD, move |s: &mut State, tx: &mut rune::Tx| crate::selection::click_modified(s, &scope_toggle, &id_toggle, crate::selection::Modifier::Toggle, tx))
        .on_press_with(rune::Mods::SHIFT, move |s: &mut State, tx: &mut rune::Tx| crate::selection::click_modified(s, &scope_range, &id_range, crate::selection::Modifier::Range, tx))
        .on_press_with(rune::Mods::CMD.union(rune::Mods::SHIFT), move |s: &mut State, tx: &mut rune::Tx| crate::selection::click_modified(s, &scope_range_add, &id_range_add, crate::selection::Modifier::Range, tx))
        .on_long_press(move |s: &mut State, _: rune::PointerEvent, tx: &mut rune::Tx| crate::selection::long_press(s, &scope_long, &id_long, tx))
        .long_press_pointer_kinds([rune::PointerKind::Touch, rune::PointerKind::Pen])
        .on_secondary_press(move |s: &mut State, _: rune::PointerPress, _: &mut rune::Tx| {
            s.ios.sheet = Some(Sheet::Actions(target.clone()));
        })
        .child(still)
        .child(col().gap(3.0).grow(1.0).shrink().min_w(0.0)
            .child(text(number).font(TextStyle::new(15.0, 600.0)).color(u.t.text).max_lines(2).wrap())
            .children((!sub.is_empty()).then(|| text(sub).font(CAPTION).color(u.t.text_secondary).truncate()))
            .children((!e.overview.is_empty()).then(|| text(e.overview.as_str()).font(SMALL).color(u.t.text_secondary).max_lines(2).wrap())))
}

fn cast(s: &State, u: &ui::Frame, info: &Info) -> El {
    let rank = |p: &Person| match p.kind.as_str() { "Actor" => 0, "Director" => 1, "Writer" => 2, _ => 3 };
    let mut people: Vec<&Person> = info.people.iter().collect();
    people.sort_by_key(|p| rank(p));
    people.truncate(20);
    if people.is_empty() { return el(); }
    let strip = people.iter().fold(row().gap(14.0), |r, p| {
        let sub = p.role.as_deref().filter(|r| !r.is_empty()).or_else(|| (!p.kind.is_empty()).then_some(p.kind.as_str())).unwrap_or("");
        r.child(col().key(format!("ios/cast/{}:{}", p.id, sub)).w(92.0).gap(4.0).items_center()
            .child(ui::picture(s, u, format!("ios/cast/{}/{}", info.id, p.id), s.avatar_url_w(p.image.as_ref(), 64.0), None, &p.name, 64.0, 64.0, 32.0))
            .child(text(p.name.as_str()).font(SMALL).color(u.t.text).max_lines(2).wrap().center())
            .children((!sub.is_empty()).then(|| text(sub).font(CAPTION).color(u.t.text_secondary).max_lines(1).truncate().center())))
    });
    col().w_full().child(ui::section_header(u, "Cast & Crew", None))
        .child(el().w_full().scroll_x().child(strip.pl(MARGIN).pr(MARGIN).pb(8.0)))
}

fn similar(s: &State, u: &ui::Frame, d: &Detail) -> El {
    if s.offline { return el(); }
    let list = match &d.similar {
        Load::Ready(list) if list.is_empty() => return el(),
        Load::Ready(list) => list,
        Load::Loading => return el(),
        Load::Failed(_) => return el(),
    };
    let w = ((u.content_w() - 24.0) / 3.0).round().clamp(96.0, 132.0);
    let sel_scope = crate::selection::similar_scope(&d.id);
    let mut strip = row().gap(12.0);
    for it in list {
        strip = strip.child(ui::poster(s, u, &format!("similar/{}", d.id), it, w, &sel_scope, true));
    }
    col().w_full().child(ui::section_header(u, "More Like This", None))
        .child(el().w_full().scroll_x().child(strip.pl(MARGIN).pr(MARGIN).pb(8.0)))
}
