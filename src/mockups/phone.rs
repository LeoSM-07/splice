//! Phone-sized (iOS) mockups, drawn as Rune views inside a 390×844 pt phone frame.
//! These are rough design prototypes: the real iOS shell's tab bar and sheets are native UIKit,
//! so the mockup draws its own approximations of that chrome.

use super::*;
use rune::{Align, El, Icon, ScrollSpec, col, el, icon, row, text};

const PHONE_W: f32 = 390.0;
const PHONE_H: f32 = 844.0;
const MARGIN: f32 = 16.0;
const HIT: f32 = 44.0;
const TAB_H: f32 = 83.0;

static IOS_BATTERY: Icon = Icon { name: "mock-ios-battery", view: 24.0, body: r#"<rect x="1.5" y="7" width="19" height="10" rx="3" stroke="currentColor" stroke-width="1.2" fill="none" opacity="0.45"/><rect x="3.3" y="8.8" width="14.6" height="6.4" rx="1.6" fill="currentColor"/><path d="M22.3 10.4V13.6" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" opacity="0.45"/>"# };

fn ios_toggle(ui: &Ui, on: bool) -> El {
    let track = row().w(46.0).h(28.0).padding(2.0).radius(14.0).items_center()
        .fill(if on { ui.accent() } else { Color::srgb(0x39393d) });
    let track = if on { track.justify_end() } else { track.justify_start() };
    track.child(el().size(24.0, 24.0).radius(12.0).fill(Color::srgb(0xffffff)).shadow(1.0, 3.0, black(0.3)))
}

fn status_bar() -> El {
    row().w_full().h(46.0).px(26.0).items_center()
        .child(text("9:41").font(ts(15.5, 600.0)).color(Color::srgb(0xffffff)).grow(1.0))
        .child(row().gap(5.0).items_center()
            .child(ic(&SIGNAL, 15.0, Color::srgb(0xffffff)))
            .child(ic(&WIFI, 15.0, Color::srgb(0xffffff)))
            .child(ic(&IOS_BATTERY, 25.0, Color::srgb(0xffffff))))
}

fn home_indicator() -> El {
    el().w(134.0).h(5.0).radius(2.5).fill(white(0.9))
}

fn tab_bar(ui: &Ui, selected: usize) -> El {
    let t = &ui.t;
    let items: [(&str, &'static Icon); 5] = [
        ("Home", &icons::HOME), ("Movies", &icons::FILM), ("Shows", &icons::TV), ("Search", &icons::SEARCH), ("Profile", &icons::USER),
    ];
    let mut r = row().w_full().h(49.0).px(4.0);
    for (i, (label, glyph)) in items.iter().enumerate() {
        let ink = if i == selected { ui.accent() } else { Color::srgb(0xa4a4a4) };
        r = r.child(col().grow(1.0).items_center().gap(3.0)
            .child(ic(glyph, 22.0, ink))
            .child(text(*label).font(ts(10.5, 500.0)).color(ink)));
    }
    col().w_full().h(TAB_H).fill(Color::srgb(0x0b0b0b))
        .child(el().w_full().h(0.5).fill(white(0.1)))
        .child(r)
        .child(el().grow(1.0).w_full().center().child(home_indicator()))
}

fn avatar_circle(name: &str) -> El {
    el().size(32.0, 32.0).radius(16.0).fill(Color::srgb(0x2a2a2a)).center()
        .child(text(name).font(ts(12.0, 600.0)).color(Color::srgb(0xd8d8d8)))
}

fn large_header(ui: &Ui, title: &str, trailing: Vec<El>) -> El {
    row().w_full().px(MARGIN).pt(4.0).pb(8.0).items_center().gap(8.0)
        .child(text(title).font(ts(34.0, 700.0)).color(ui.t.text).grow(1.0).shrink().min_w(0.0))
        .children(trailing)
}

fn nav_bar(ui: &Ui, title: &str, left: Option<El>, right: Option<El>) -> El {
    let t = &ui.t;
    let side = |e: Option<El>| -> El {
        el().w(72.0).h(HIT).items_center().child(e.unwrap_or_else(|| el().size(1.0, 1.0)))
    };
    row().w_full().h(46.0).px(6.0).items_center()
        .child(side(left).justify_start())
        .child(text(title).font(ts(17.0, 600.0)).color(t.text).grow(1.0).shrink().min_w(0.0).center())
        .child(side(right).justify_end())
}

fn back_button(ui: &Ui) -> El {
    el().size(HIT, 40.0).center().child(ic(&icons::CHEVRON_LEFT, 24.0, ui.accent()))
}

fn done_text(ui: &Ui, label: &str) -> El {
    el().h(HIT).px(10.0).center().child(text(label).font(ts(16.0, 600.0)).color(ui.accent()))
}

fn plain_text_action(ui: &Ui, label: &str) -> El {
    el().h(34.0).px(8.0).center().child(text(label).font(ts(15.0, 500.0)).color(ui.accent()))
}

fn glass_chip(ui: &Ui, glyph: &'static Icon, label: &str, accent: bool) -> El {
    let ink = if accent { ui.accent() } else { ui.t.text };
    row().h(34.0).radius(17.0).fill(Color::srgb(0x242424)).border(1.0, white(0.08)).px(12.0).gap(6.0).items_center()
        .child(ic(glyph, 13.5, ink))
        .child(text(label).font(ts(14.0, 500.0)).color(ink))
}

fn section_label(ui: &Ui, title: &str) -> El {
    row().w_full().px(MARGIN + 4.0).pt(20.0).pb(8.0).items_center()
        .child(text(title).font(tr(11.5, 600.0, 0.5)).color(ui.t.text_secondary).grow(1.0))
}

fn group(ui: &Ui, rows: Vec<El>) -> El {
    let mut c = col().w_full().radius(12.0).clip_rounded(12.0).fill(Color::srgb(0x242424)).border(1.0, Color::srgb(0x2b2b2b));
    for (i, r) in rows.into_iter().enumerate() {
        if i > 0 { c = c.child(el().w_full().h(1.0).fill(Color::srgb(0x2e2e2e)).ml(14.0)); }
        c = c.child(r);
    }
    c
}

fn home_panel(ui: &Ui, children: El) -> El {
    col().w_full().px(MARGIN).child(children)
}

fn chevron_right(ui: &Ui) -> El { ic(&CHEVRON_RIGHT, 15.0, ui.t.text_secondary.alpha(0.6)) }

fn ios_hero(s: &State, ui: &Ui, it: &Item, w: f32, h: f32) -> El {
    let art = backdrop_art(s, ui, it, w, h, 14.0);
    let left = el().pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .linear_gradient(std::f32::consts::FRAC_PI_2, [(0.0, black(0.86)), (0.42, black(0.56)), (0.78, black(0.12)), (1.0, black(0.0))]);
    let bottom = el().pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .linear_gradient(std::f32::consts::PI, [(0.0, black(0.0)), (0.55, black(0.06)), (1.0, black(0.72))]);
    let dots = row().gap(4.0).items_center()
        .child(el().w(14.0).h(3.5).radius(1.75).fill(white(0.95)))
        .child(el().size(3.5, 3.5).radius(1.75).fill(white(0.45)))
        .child(el().size(3.5, 3.5).radius(1.75).fill(white(0.45)));
    el().size(w, h).radius(14.0).clip_rounded(14.0).fill(ui.t.control_track)
        .child(art).child(left).child(bottom)
        .child(el().pin(Some(16.0), None, None, Some(14.0)).child(
            col().gap(5.0)
                .child(row().gap(6.0).items_center()
                    .child(el().h(18.0).px(6.0).radius(4.0).center().fill(ui.accent())
                        .child(text("FEATURED").font(tr(8.5, 700.0, 0.6)).color(Color::srgb(0xffffff))))
                    .child(text("Sci-Fi · 2h 46m").font(ts(11.0, 500.0)).color(white(0.84))))
                .child(text(it.title.as_str()).font(ts(25.0, 700.0)).color(Color::srgb(0xffffff)))
                .child(row().gap(7.0).items_center().pt(2.0)
                    .child(el().h(30.0).px(12.0).radius(8.0).center().fill(white(0.94))
                        .child(row().gap(5.0).items_center().child(ic(&icons::PLAY, 10.0, ui.t.card)).child(text("Play").font(ts(12.5, 600.0)).color(ui.t.card))))
                    .child(el().h(30.0).px(11.0).radius(8.0).center().fill(Color::srgb(0x121212).alpha(0.7)).border(1.0, white(0.14))
                        .child(text("More info").font(ts(12.5, 500.0)).color(white(0.94)))))))
        .child(el().pin(None, None, Some(16.0), Some(16.0)).child(dots))
}

fn ios_landscape_card(s: &State, ui: &Ui, it: &Item, w: f32) -> El {
    let h = (w * 9.0 / 16.0).round();
    let art = backdrop_art(s, ui, it, w, h, 10.0);
    col().w(w).gap(5.0)
        .child(art)
        .child(text(it.title.as_str()).font(ts(14.0, 600.0)).color(ui.t.text).max_lines(1).wrap())
        .child(text(it.sub.as_str()).font(ts(11.5, 500.0)).color(ui.t.text_secondary).max_lines(1).wrap())
}

fn ios_poster_card(s: &State, ui: &Ui, it: &Item, w: f32) -> El {
    let mut art = poster_art(s, ui, it, w, 10.0);
    if let Some(p) = it.progress.filter(|_| !it.played) {
        art = art
            .child(el().pin(Some(0.0), None, Some(0.0), Some(0.0)).h(3.0).fill(ui.t.edge))
            .child(el().pin(Some(0.0), None, None, Some(0.0)).h(3.0).w(w * p as f32).fill(ui.accent()));
    }
    if it.played {
        art = art.child(el().absolute(w - 26.0, 8.0).size(18.0, 18.0).radius(9.0).fill(ui.accent()).center()
            .child(ic(&icons::CHECK, 11.0, Color::srgb(0xffffff))));
    }
    col().w(w).gap(5.0)
        .child(art)
        .child(text(it.title.as_str()).font(ts(14.0, 600.0)).color(ui.t.text).max_lines(2).wrap())
        .child(text(it.sub.as_str()).font(ts(11.5, 500.0)).color(ui.t.text_secondary).truncate())
}

fn ios_shelf(s: &State, ui: &Ui, sh: &Shelf, card_w: f32, show_more: bool) -> El {
    let head = row().w_full().px(MARGIN).pt(22.0).pb(10.0).items_center().gap(8.0)
        .child(text(sh.title).font(ts(20.0, 700.0)).color(ui.t.text).grow(1.0).shrink().min_w(0.0).truncate())
        .children(show_more.then(|| icon(&icons::MORE, 20.0).color(ui.t.text_secondary).a11y_hidden()));
    let strip = match sh.style {
        Style::Landscape => {
            let r = sh.items.iter().take(5).fold(row().gap(12.0), |r, it| r.child(ios_landscape_card(s, ui, it, card_w)));
            el().w_full().scroll_x().child(r.pl(MARGIN).pr(MARGIN))
        }
        _ => {
            let r = sh.items.iter().take(6).fold(row().gap(12.0), |r, it| r.child(ios_poster_card(s, ui, it, card_w)));
            el().w_full().scroll_x().child(r.pl(MARGIN).pr(MARGIN))
        }
    };
    col().w_full().child(head).child(strip)
}

/// The iOS Home page (normal mode) with a trailing entry control.
fn ios_home_screen(s: &State, ui: &Ui, entry: Entry) -> El {
    let d = data(s);
    let shs = shelves(&d);
    let trailing: Vec<El> = match entry {
        Entry::InlineEdit => vec![glass_chip(ui, &icons::PENCIL, "Edit", false), avatar_circle("L")],
        Entry::CustomizeIcon => vec![
            el().size(36.0, 36.0).radius(18.0).center().fill(Color::srgb(0x242424)).border(1.0, white(0.08))
                .child(ic(&icons::SLIDERS, 16.0, ui.t.text)),
            avatar_circle("L"),
        ],
        Entry::None => vec![avatar_circle("L")],
    };
    let content = col().w_full().gap(0.0)
        .child(large_header(ui, "Home", trailing))
        .child(home_panel(ui, ios_hero(s, ui, &d.hero, PHONE_W - 2.0 * MARGIN, 174.0)))
        .child(el().h(2.0))
        .child(ios_shelf(s, ui, &shs[0], 110.0, true))
        .child(ios_shelf(s, ui, &shs[1], 222.0, true))
        .child(el().h(24.0));
    col().w_full().h_full().fill(ui.t.bg)
        .child(status_bar())
        .child(col().w_full().grow(1.0).min_h(0.0).scroll(ScrollSpec::default()).child(content))
        .child(tab_bar(ui, 0))
}

#[derive(Clone, Copy)]
enum Entry { InlineEdit, CustomizeIcon, None }

// ── C1 phone scenes ─────────────────────────────────────────────────────────────────────────

pub(super) fn c1_normal(s: &State, ui: &Ui) -> El { ios_home_screen(s, ui, Entry::InlineEdit) }

fn group_row_grip(ui: &Ui) -> El { ic(&GRIP, 18.0, white(0.28)) }

fn edit_list_row(ui: &Ui, sh: &Shelf, show_toggle: bool) -> El {
    let t = &ui.t;
    let mut title_row = row().gap(6.0).items_center()
        .child(text(sh.title).font(ts(15.5, 500.0)).color(if sh.visible { t.text } else { t.text_secondary }).truncate());
    if !sh.visible {
        title_row = title_row.child(el().h(19.0).px(6.0).radius(5.0).center().fill(white(0.07))
            .child(text("Hidden").font(ts(10.5, 600.0)).color(t.text_secondary)));
    }
    let mut r = row().w_full().min_h(58.0).px(12.0).gap(11.0).items_center()
        .child(if show_toggle { ios_toggle(ui, sh.visible) } else { icon(&EYE, 19.0).color(if sh.visible { t.text_secondary } else { t.text_secondary.alpha(0.45) }).a11y_hidden() })
        .child(col().gap(2.0).grow(1.0).shrink().min_w(0.0)
            .child(title_row)
            .child(text(format!("{} · {} items", sh.style.label(), sh.count)).font(ts(12.0, 400.0)).color(t.text_secondary).truncate()))
        .child(ic(&icons::MORE, 18.0, t.text_secondary.alpha(0.8)))
        .child(group_row_grip(ui));
    if !sh.visible { r = r.opacity(0.65); }
    r
}

fn banner_group_row(s: &State, ui: &Ui, hero: &Item) -> El {
    let t = &ui.t;
    row().w_full().h(74.0).px(12.0).gap(12.0).items_center()
        .child(backdrop_art(s, ui, hero, 90.0, 52.0, 8.0))
        .child(col().gap(2.0).grow(1.0).shrink().min_w(0.0)
            .child(text("Hero banner").font(ts(15.5, 500.0)).color(t.text))
            .child(text(format!("{} · Featured title", hero.title)).font(ts(12.5, 400.0)).color(t.text_secondary).truncate()))
        .child(chevron_right(ui))
}

fn c1_edit_screen(s: &State, ui: &Ui) -> El {
    let t = &ui.t;
    let d = data(s);
    let shs = shelves(&d);
    let shown = shs.iter().filter(|x| x.visible).count();
    let hidden = shs.len() - shown;
    let mut list = col().w_full().gap(0.0);
    for (i, sh) in shs.iter().enumerate() {
        if i > 0 { list = list.child(el().w_full().h(1.0).fill(Color::srgb(0x2e2e2e)).ml(14.0)); }
        list = list.child(edit_list_row(ui, sh, true));
    }
    let add = row().w_full().min_h(54.0).px(14.0).gap(11.0).items_center()
        .child(el().size(28.0, 28.0).radius(14.0).center().fill(ui.accent().alpha(0.16)).child(ic(&PLUS, 14.0, ui.accent())))
        .child(text("Add a row").font(ts(16.0, 500.0)).color(t.text));
    let body = col().w_full().gap(0.0)
        .child(section_label(ui, "BANNER"))
        .child(home_panel(ui, group(ui, vec![banner_group_row(s, ui, &d.hero)])))
        .child(row().w_full().px(MARGIN + 4.0).pt(22.0).pb(8.0).items_center()
            .child(text("SECTIONS").font(tr(11.5, 600.0, 0.5)).color(t.text_secondary).grow(1.0))
            .child(text(format!("{} shown · {} hidden", shown, hidden)).font(ts(11.5, 500.0)).color(t.text_secondary)))
        .child(home_panel(ui, group(ui, vec![list])))
        .child(el().h(16.0))
        .child(home_panel(ui, group(ui, vec![add])))
        .child(text("Drag to reorder. Tap a row for options. Changes save to your Jellyfin profile.")
            .font(ts(12.0, 400.0)).color(t.text_secondary).px(MARGIN + 6.0).pt(14.0).wrap());
    col().w_full().h_full().fill(t.bg)
        .child(status_bar())
        .child(nav_bar(ui, "Edit Home", None, Some(done_text(ui, "Done"))))
        .child(el().w_full().h(0.5).fill(white(0.1)))
        .child(col().w_full().grow(1.0).min_h(0.0).child(body))
        .child(col().w_full().h(36.0).center().child(home_indicator()))
}

pub(super) fn c1_edit(s: &State, ui: &Ui) -> El { c1_edit_screen(s, ui) }

struct SheetFrame { base: El, top: f32 }

fn sheet_layer(ui: &Ui, base: El, top: f32, content: El) -> El {
    let t = &ui.t;
    let sheet_h = PHONE_H - top + 28.0;
    let sheet = col().w_full().h(sheet_h).radius(24.0).clip_rounded(24.0).fill(Color::srgb(0x161616))
        .child(el().w_full().h(18.0).center().child(el().w(36.0).h(4.5).radius(2.25).fill(white(0.26))))
        .child(content);
    let layer = el().absolute(0.0, 0.0).w_full().h_full().child(base).child(scrim(0.62))
        .child(el().absolute(0.0, top).w_full().child(sheet));
    layer.key("phone-sheet")
}

fn sheet_grabber_ok(ui: &Ui) -> El {
    el().w_full().h(18.0).center().child(el().w(36.0).h(4.5).radius(2.25).fill(white(0.26)))
}

fn ios_full_width_segmented(ui: &Ui, labels: &[&str], selected: usize) -> El {
    let mut r = row().w_full().padding(3.0).radius(11.0).fill(Color::srgb(0x0b0b0b)).gap(2.0);
    for (i, label) in labels.iter().enumerate() {
        let on = i == selected;
        r = r.child(el().grow(1.0).h(34.0).radius(9.0).center()
            .fill(if on { Color::srgb(0x2c2c2c) } else { Color::TRANSPARENT })
            .border(1.0, if on { white(0.08) } else { Color::TRANSPARENT })
            .child(text(*label).font(ts(13.5, if on { 600.0 } else { 500.0 })).color(if on { ui.t.text } else { ui.t.text_secondary })));
    }
    r
}

fn ios_field(ui: &Ui, value: &str) -> El {
    row().w_full().h(46.0).radius(10.0).fill(Color::srgb(0x242424)).border(1.0, white(0.06)).px(13.0).items_center()
        .child(text(value).font(ts(16.0, 400.0)).color(ui.t.text).grow(1.0).truncate())
}

fn ios_toggle_row(ui: &Ui, title: &str, detail: &str, on: bool) -> El {
    row().w_full().min_h(62.0).px(14.0).py(8.0).gap(12.0).items_center()
        .child(col().gap(2.0).grow(1.0).shrink().min_w(0.0)
            .child(text(title).font(ts(15.5, 400.0)).color(ui.t.text))
            .child(text(detail).font(ts(12.0, 400.0)).color(ui.t.text_secondary).truncate()))
        .child(ios_toggle(ui, on))
}

fn ios_sheet_header(ui: &Ui, title: &str, left: Option<El>, right: Option<El>) -> El {
    let mut r = row().w_full().h(46.0).px(8.0).items_center();
    r = r.child(el().w(70.0).h(HIT).center().children(left));
    r = r.child(text(title).font(ts(17.0, 600.0)).color(ui.t.text).grow(1.0).center());
    r = r.child(el().w(70.0).h(HIT).center().children(right));
    col().w_full().child(r).child(el().w_full().h(0.5).fill(white(0.09)))
}

fn options_sheet(s: &State, ui: &Ui, base: El, left: El, title: &str, top: f32) -> El {
    let t = &ui.t;
    let d = data(s);
    let shs = shelves(&d);
    let sh = &shs[0];

    let mini_poster = |it: &Item| -> El {
        let mut art = poster_art(s, ui, it, 62.0, 8.0);
        if let Some(p) = it.progress { art = art.child(el().pin(Some(0.0), None, None, Some(0.0)).h(3.0).w(62.0 * p as f32).fill(ui.accent())); }
        art
    };
    let preview = row().w_full().gap(9.0).padding(12.0)
        .children(d.cw.iter().take(3).map(|it| mini_poster(it)));
    let preview_card = home_panel(ui, el().w_full().radius(12.0).fill(Color::srgb(0x202020)).border(1.0, white(0.05)).child(preview));
    let body = col().w_full().gap(0.0)
        .child(el().h(12.0))
        .child(preview_card)
        .child(el().h(18.0))
        .child(home_panel(ui, col().w_full().gap(7.0)
            .child(field_label(ui, "TITLE"))
            .child(ios_field(ui, sh.title))))
        .child(el().h(16.0))
        .child(home_panel(ui, col().w_full().gap(7.0)
            .child(field_label(ui, "CARD STYLE"))
            .child(ios_full_width_segmented(ui, &["Poster", "Landscape", "Compact"], 0))))
        .child(el().h(16.0))
        .child(home_panel(ui, col().w_full().gap(7.0)
            .child(field_label(ui, "ITEMS"))
            .child(ios_full_width_segmented(ui, &["10", "20", "30"], 0))
            .child(text("Shown per row before scrolling.").font(ts(12.0, 400.0)).color(t.text_secondary).px(4.0).pt(2.0))))
        .child(el().h(18.0))
        .child(home_panel(ui, group(ui, vec![
            ios_toggle_row(ui, "Hide watched items", "Leave out films and episodes you've finished", true),
            ios_toggle_row(ui, "Show on Home", "Turn off to keep this row without deleting it", true),
        ])))
        .child(el().h(18.0))
        .child(home_panel(ui, group(ui, vec![
            row().w_full().h(52.0).center().child(row().gap(7.0).items_center()
                .child(ic(&icons::TRASH, 15.0, ui.danger()))
                .child(text("Remove row").font(ts(15.5, 500.0)).color(ui.danger())))
        ])))
        .child(el().h(36.0));
    let content = col().w_full().gap(0.0)
        .child(ios_sheet_header(ui, title, Some(left), Some(done_text(ui, "Done"))))
        .child(body);
    sheet_layer(ui, base, top, content)
}

pub(super) fn c1_options(s: &State, ui: &Ui) -> El {
    let close = el().size(HIT, 40.0).center().child(ic(&CLOSE, 17.0, ui.t.text_secondary));
    options_sheet(s, ui, c1_edit_screen(s, ui), close, "Row options", 64.0)
}

fn add_picker_row(ui: &Ui, glyph: &'static Icon, title: &str, detail: &str, accent: bool) -> El {
    let t = &ui.t;
    row().w_full().min_h(53.0).px(12.0).gap(11.0).items_center()
        .child(icon_tile(ui, glyph, 32.0, 8.0, if accent { TileTone::Accent } else { TileTone::Neutral }))
        .child(col().gap(2.0).grow(1.0).shrink().min_w(0.0)
            .child(text(title).font(ts(15.0, 500.0)).color(t.text).truncate())
            .child(text(detail).font(ts(12.0, 400.0)).color(t.text_secondary).truncate()))
        .child(el().size(28.0, 28.0).radius(14.0).center().fill(if accent { ui.accent() } else { white(0.09) })
            .child(ic(if accent { &CHECK_SMALL } else { &PLUS }, 13.0, if accent { ui.accent() } else { t.text })))
}

fn sheet_section_label(ui: &Ui, title: &str) -> El {
    row().w_full().px(MARGIN + 4.0).pt(12.0).pb(6.0).items_center()
        .child(text(title).font(tr(11.5, 600.0, 0.5)).color(ui.t.text_secondary).grow(1.0))
}

fn add_sheet(s: &State, ui: &Ui, base: El, left: El, title: &str, top: f32) -> El {
    let t = &ui.t;
    let search = row().w_full().h(40.0).radius(10.0).fill(Color::srgb(0x242424)).border(1.0, white(0.06)).px(12.0).gap(8.0).items_center()
        .child(ic(&icons::SEARCH, 15.0, t.text_secondary))
        .child(text("Find a row type").font(ts(15.0, 400.0)).color(t.text_secondary));
    let chips = row().gap(8.0).px(MARGIN).child(
        ["For you", "Smart", "Library", "Collections"].iter().enumerate().fold(row().gap(8.0), |r, (i, label)| {
            let on = i == 0;
            r.child(el().h(34.0).px(13.0).radius(17.0).center()
                .fill(if on { t.text } else { Color::srgb(0x242424) })
                .child(text(*label).font(ts(13.5, if on { 600.0 } else { 500.0 })).color(if on { t.bg } else { t.text })))
        }));
    let smart_rows = vec![
        add_picker_row(ui, &CLOCK, "Continue Watching", "In-progress films and episodes", false),
        add_picker_row(ui, &icons::PLAY_OUTLINE, "Next Up", "Next episodes from your shows", false),
        add_picker_row(ui, &PLUS, "Recently Added", "Newest across your libraries", true),
        add_picker_row(ui, &HEART, "Favorites", "Everything you've hearted", false),
        add_picker_row(ui, &SPARKLES, "Because you watched Severance", "Sci-fi and thrillers like it", false),
    ];
    let lib_rows = vec![
        add_picker_row(ui, &TAG, "Genre · Science Fiction", "From your libraries", false),
        add_picker_row(ui, &COLLECTION, "Collection · A24 Favorites", "A Jellyfin collection", false),
        add_picker_row(ui, &PLAYLIST, "Playlist · Friday Night", "A Jellyfin playlist", false),
        add_picker_row(ui, &BUILDING, "Studio · A24", "Studio or network", false),
    ];
    let body = col().w_full().gap(0.0)
        .child(el().h(10.0))
        .child(home_panel(ui, search))
        .child(el().h(10.0))
        .child(el().w_full().scroll_x().child(chips))
        .child(sheet_section_label(ui, "SMART ROWS"))
        .child(home_panel(ui, group(ui, smart_rows)))
        .child(sheet_section_label(ui, "FROM YOUR LIBRARIES"))
        .child(home_panel(ui, group(ui, lib_rows)))
        .child(el().h(12.0))
        .child(home_panel(ui, group(ui, vec![add_picker_row(ui, &FILTER, "Custom smart filter", "Stack genres, years and runtime", true)])))
        .child(el().h(24.0));
    let content = col().w_full().gap(0.0)
        .child(ios_sheet_header(ui, title, Some(left), None))
        .child(body);
    sheet_layer(ui, base, top, content)
}

pub(super) fn c1_add(s: &State, ui: &Ui) -> El {
    let close = el().size(HIT, 40.0).center().child(ic(&CLOSE, 17.0, ui.t.text_secondary));
    add_sheet(s, ui, c1_edit_screen(s, ui), close, "Add a Row", 20.0)
}

// ── Concept 2 phone scenes: Home Studio as a pushed page ────────────────────────────────────

fn studio_mini_preview(s: &State, ui: &Ui) -> El {
    let t = &ui.t;
    let d = data(s);
    let shs = shelves(&d);
    let fw = 358.0;
    let top = row().w_full().h(24.0).px(9.0).gap(4.0).items_center().fill(Color::srgb(0x080808))
        .child(el().size(4.0, 4.0).radius(2.0).fill(white(0.2)))
        .child(el().size(4.0, 4.0).radius(2.0).fill(white(0.2)))
        .child(el().size(4.0, 4.0).radius(2.0).fill(white(0.2)))
        .child(text("Splice").font(ts(9.5, 600.0)).color(t.text).pl(3.0))
        .child(el().grow(1.0))
        .child(el().w(46.0).h(12.0).radius(4.0).fill(white(0.06)));
    let cw = shs[0].items.iter().take(4).fold(row().gap(6.0), |r, it| r.child(poster_art(s, ui, it, 38.0, 4.0)));
    let next = shs[1].items.iter().take(2).fold(row().gap(6.0), |r, it| r.child(backdrop_art(s, ui, it, 82.0, 46.0, 4.0)));
    el().w(fw).radius(12.0).clip_rounded(12.0).fill(Color::srgb(0x101010)).border(1.0, Color::srgb(0x2e2e2e))
        .child(col().w_full()
            .child(top)
            .child(col().w_full().px(9.0).pt(8.0).pb(9.0).gap(7.0)
                .child(mini_hero(s, ui, &d.hero, fw - 18.0, 74.0))
                .child(row().gap(6.0).items_end()
                    .child(col().gap(4.0).shrink().min_w(0.0)
                        .child(text("Continue Watching").font(ts(9.5, 600.0)).color(t.text))
                        .child(cw))
                    .child(col().gap(4.0).grow(1.0).shrink().min_w(0.0)
                        .child(text("Next Up").font(ts(9.5, 600.0)).color(t.text))
                        .child(next)))))
}

fn studio_ios_row(ui: &Ui, sh: &Shelf, compact: bool) -> El {
    let t = &ui.t;
    let h = if compact { 50.0 } else { 58.0 };
    let mut title_row = row().gap(6.0).items_center()
        .child(text(sh.title).font(ts(15.0, 500.0)).color(if sh.visible { t.text } else { t.text_secondary }).truncate());
    if !sh.visible {
        title_row = title_row.child(el().h(18.0).px(6.0).radius(5.0).center().fill(white(0.07))
            .child(text("Hidden").font(ts(10.5, 600.0)).color(t.text_secondary)));
    }
    let mut r = row().w_full().min_h(h).px(12.0).gap(10.0).items_center()
        .child(ios_toggle(ui, sh.visible))
        .child(col().gap(2.0).grow(1.0).shrink().min_w(0.0)
            .child(title_row)
            .child(text(format!("{} · {} items", sh.style.label(), sh.count)).font(ts(11.5, 400.0)).color(t.text_secondary).truncate()))
        .child(ic(&icons::MORE, 17.0, t.text_secondary.alpha(0.8)))
        .child(ic(&GRIP, 17.0, white(0.28)));
    if !sh.visible { r = r.opacity(0.65); }
    r
}

fn studio_ios_page(s: &State, ui: &Ui) -> El {
    let t = &ui.t;
    let d = data(s);
    let shs = shelves(&d);
    let shown = shs.iter().filter(|x| x.visible).count();
    let hidden = shs.len() - shown;
    let mut list = col().w_full().gap(0.0);
    for (i, sh) in shs.iter().enumerate() {
        if i > 0 { list = list.child(el().w_full().h(1.0).fill(Color::srgb(0x2e2e2e)).ml(12.0)); }
        list = list.child(studio_ios_row(ui, sh, true));
    }
    let add = row().w_full().min_h(48.0).px(12.0).gap(10.0).items_center()
        .child(el().size(26.0, 26.0).radius(13.0).center().fill(ui.accent().alpha(0.16)).child(ic(&PLUS, 13.0, ui.accent())))
        .child(text("Add a row").font(ts(15.5, 500.0)).color(t.text).grow(1.0))
        .child(text("Smart, library, custom").font(ts(12.0, 400.0)).color(t.text_secondary));
    let body = col().w_full().gap(0.0)
        .child(row().w_full().px(MARGIN + 4.0).pt(14.0).pb(6.0).items_center()
            .child(text("LIVE PREVIEW").font(tr(11.5, 600.0, 0.5)).color(t.text_secondary).grow(1.0))
            .child(text("Updates as you edit").font(ts(11.5, 400.0)).color(t.text_secondary)))
        .child(home_panel(ui, studio_mini_preview(s, ui)))
        .child(row().w_full().px(MARGIN + 4.0).pt(10.0).gap(7.0).items_start()
            .child(ic(&CHECK_SMALL, 12.0, ui.accent()).pt(1.0))
            .child(text("Saved to leo's Jellyfin profile and follows you to other devices.").font(ts(11.5, 400.0)).color(t.text_secondary).wrap()))
        .child(section_label(ui, "BANNER"))
        .child(home_panel(ui, group(ui, vec![banner_group_row(s, ui, &d.hero)])))
        .child(row().w_full().px(MARGIN + 4.0).pt(16.0).pb(6.0).items_center()
            .child(text("SECTIONS").font(tr(11.5, 600.0, 0.5)).color(t.text_secondary).grow(1.0))
            .child(text(format!("{} shown · {} hidden", shown, hidden)).font(ts(11.5, 500.0)).color(t.text_secondary)))
        .child(home_panel(ui, group(ui, vec![list])))
        .child(el().h(10.0))
        .child(home_panel(ui, group(ui, vec![add])))
        .child(text("Drag to reorder. Tap a row for options.").font(ts(12.0, 400.0)).color(t.text_secondary).px(MARGIN + 6.0).pt(12.0).wrap())
        .child(el().h(24.0));
    col().w_full().h_full().fill(t.bg)
        .child(status_bar())
        .child(nav_bar(ui, "Home", Some(back_button(ui)), Some(done_text(ui, "Done"))))
        .child(el().w_full().h(0.5).fill(white(0.1)))
        .child(col().w_full().grow(1.0).min_h(0.0).scroll(ScrollSpec::default()).child(body))
}

pub(super) fn c2_normal(s: &State, ui: &Ui) -> El { ios_home_screen(s, ui, Entry::None) }
pub(super) fn c2_studio(s: &State, ui: &Ui) -> El { studio_ios_page(s, ui) }
pub(super) fn c2_options(s: &State, ui: &Ui) -> El {
    options_sheet(s, ui, studio_ios_page(s, ui), back_button(ui), "Row options", 72.0)
}
pub(super) fn c2_add(s: &State, ui: &Ui) -> El {
    let close = el().size(HIT, 40.0).center().child(ic(&CLOSE, 17.0, ui.t.text_secondary));
    add_sheet(s, ui, studio_ios_page(s, ui), close, "Add a Row", 24.0)
}

// ── Concept 3 phone scenes: the bottom sheet ────────────────────────────────────────────────

fn drawer_ios_row(ui: &Ui, sh: &Shelf) -> El {
    let t = &ui.t;
    let title_ink = if sh.visible { t.text } else { t.text_secondary };
    let mut r = row().w_full().min_h(56.0).px(10.0).gap(9.0).items_center()
        .child(ic(&GRIP, 16.0, white(0.32)))
        .child(icon_tile(ui, sh.glyph, 30.0, 8.0, TileTone::Neutral))
        .child(col().gap(2.0).grow(1.0).shrink().min_w(0.0)
            .child(row().gap(6.0).items_center()
                .child(text(sh.title).font(ts(14.5, 500.0)).color(title_ink).truncate())
                .children((!sh.visible).then(|| el().h(17.0).px(5.0).radius(4.0).center().fill(white(0.07))
                    .child(text("Hidden").font(ts(10.0, 600.0)).color(t.text_secondary)))))
            .child(text(format!("{} · {} items", sh.style.label(), sh.count)).font(ts(11.5, 400.0)).color(t.text_secondary).truncate()))
        .child(ic(if sh.visible { &EYE } else { &EYE_OFF }, 18.0, if sh.visible { t.text_secondary } else { t.text_secondary.alpha(0.45) }))
        .child(ic(&CHEVRON_RIGHT, 13.0, t.text_secondary.alpha(0.55)));
    if !sh.visible { r = r.opacity(0.62); }
    r
}

fn drawer_ios_layout(s: &State, ui: &Ui) -> El {
    let t = &ui.t;
    let d = data(s);
    let shs = shelves(&d);
    let shown = shs.iter().filter(|x| x.visible).count();
    let hidden = shs.len() - shown;
    let close = el().size(HIT, 40.0).center().child(ic(&CLOSE, 17.0, t.text_secondary));
    let mut list = col().w_full().gap(0.0);
    for (i, sh) in shs.iter().enumerate() {
        if i > 0 { list = list.child(el().w_full().h(1.0).fill(Color::srgb(0x2e2e2e)).ml(10.0)); }
        list = list.child(drawer_ios_row(ui, sh));
    }
    let banner = row().w_full().min_h(64.0).px(10.0).gap(10.0).items_center()
        .child(backdrop_art(s, ui, &d.hero, 78.0, 44.0, 7.0))
        .child(col().gap(2.0).grow(1.0).shrink().min_w(0.0)
            .child(text("Hero banner").font(ts(15.0, 500.0)).color(t.text))
            .child(text(format!("{} · Featured title", d.hero.title)).font(ts(12.0, 400.0)).color(t.text_secondary).truncate()))
        .child(chevron_right(ui));
    let add = row().w_full().min_h(50.0).px(12.0).gap(10.0).items_center()
        .child(el().size(26.0, 26.0).radius(13.0).center().fill(ui.accent().alpha(0.16)).child(ic(&PLUS, 13.0, ui.accent())))
        .child(text("Add a row").font(ts(15.5, 500.0)).color(t.text).grow(1.0))
        .child(text("Smart, library, custom").font(ts(12.0, 400.0)).color(t.text_secondary));
    let body = col().w_full().gap(0.0)
        .child(el().h(8.0))
        .child(home_panel(ui, group(ui, vec![banner])))
        .child(row().w_full().px(MARGIN + 4.0).pt(16.0).pb(6.0).items_center()
            .child(text("ROWS").font(tr(11.5, 600.0, 0.5)).color(t.text_secondary).grow(1.0))
            .child(text(format!("{} shown · {} hidden", shown, hidden)).font(ts(11.5, 500.0)).color(t.text_secondary)))
        .child(home_panel(ui, group(ui, vec![list])))
        .child(el().h(10.0))
        .child(home_panel(ui, group(ui, vec![add])))
        .child(row().w_full().px(MARGIN + 4.0).pt(12.0).gap(7.0).items_start()
            .child(ic(&CHECK_SMALL, 12.0, ui.accent()).pt(1.0))
            .child(text("Synced to leo's Jellyfin profile. Drag to reorder; tap a row for options.").font(ts(11.5, 400.0)).color(t.text_secondary).wrap()))
        .child(el().h(24.0));
    let content = col().w_full().gap(0.0)
        .child(ios_sheet_header(ui, "Customize Home", Some(close), Some(done_text(ui, "Done"))))
        .child(body);
    sheet_layer(ui, ios_home_screen(s, ui, Entry::CustomizeIcon), 86.0, content)
}

pub(super) fn c3_normal(s: &State, ui: &Ui) -> El { ios_home_screen(s, ui, Entry::CustomizeIcon) }
pub(super) fn c3_layout(s: &State, ui: &Ui) -> El { drawer_ios_layout(s, ui) }
pub(super) fn c3_options(s: &State, ui: &Ui) -> El {
    options_sheet(s, ui, ios_home_screen(s, ui, Entry::CustomizeIcon), back_button(ui), "Continue Watching", 54.0)
}
pub(super) fn c3_add(s: &State, ui: &Ui) -> El {
    let close = el().size(HIT, 40.0).center().child(ic(&CLOSE, 17.0, ui.t.text_secondary));
    add_sheet(s, ui, ios_home_screen(s, ui, Entry::CustomizeIcon), close, "Add a Row", 20.0)
}