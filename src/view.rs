//! The whole UI, laid out as Anomaly's Rune apps (Crypt) lay theirs out: the titlebar carries
//! the window's context on the left, a centred segmented control for the pages and the
//! account menu on the right; the page sits in an inset panel; a floating "Search or jump to"
//! bar at the foot opens the ⌘K palette. Colours come from Rune's light/dark `tok::theme` and
//! rune-kit's `Kit`, following the system appearance. Pages, the detail page, the palette and
//! the player come and go on short critically damped springs (no bounce).

use crate::api::{Episode, Info, Item};
use crate::icons;
use crate::{Detail, Grid, Load, Screen, State, Tab};
use rune::tok::{self, TextStyle, Theme};
use rune::{Color, Cx, El, Icon, PopupItem, PopupMenu, ScrollSpec, Spring, SpringPair, SurfaceFit, Transition, Tx, col, el, icon, row, text, text_input};
use rune_kit_core::{IconButton, Kit, SegmentedControl};

const BODY: TextStyle = TextStyle::new(14.0, 400.0);
const SMALL: TextStyle = TextStyle::new(12.5, 400.0);
const STRONG: TextStyle = TextStyle::new(14.0, 600.0);
const H1: TextStyle = TextStyle::new(26.0, 700.0);
const H2: TextStyle = TextStyle::new(18.0, 650.0);
const HERO: TextStyle = TextStyle::new(38.0, 750.0);

pub const BAR_H: f32 = 52.0;
/// The inset panel's margin from the window and its corners.
const INSET: f32 = 8.0;
const PANEL_R: f32 = 12.0;
const PAD: f32 = 24.0;
const POSTER_W: f32 = 150.0;
const GAP: f32 = 20.0;

/// Fast, no bounce: enters in 0.22 s, leaves a little quicker.
fn springs() -> SpringPair { SpringPair::new(Spring::new(0.22, 0.0), Spring::new(0.17, 0.0)) }
fn page_transition() -> Transition { Transition::opacity().combined(Transition::offset(0.0, 6.0)).springs(springs()) }
fn sheet_transition() -> Transition { Transition::opacity().combined(Transition::offset(28.0, 0.0)).springs(springs()) }
fn pop_transition() -> Transition { Transition::opacity().combined(Transition::scale(0.98)).springs(springs()) }

/// The theme plus what the view needs from the window.
struct Ui { t: Theme, k: Kit, dark: bool, w: f32, h: f32 }

impl Ui {
    fn danger(&self) -> Color { if self.dark { Color::srgb(0xff6b6b) } else { Color::srgb(0xd92d20) } }
    fn accent(&self) -> Color { tok::accent(0, self.dark) }
}

pub fn view(s: &State, cx: &mut Cx<State>) -> El {
    let dark = cx.system_dark();
    let (w, h) = cx.window_size();
    if crate::set_scale(cx.env().scale) { s.scale_changed(); }
    let ui = Ui { t: tok::theme(dark), k: Kit::neutral(dark), dark, w, h };
    let lead = cx.chrome_insets().leading;
    let page = match s.screen {
        Screen::Server | Screen::Login => setup(s, &ui),
        Screen::Main => main(s, &ui, lead),
    };
    // The player covers the window; what's under it stays mounted (scroll positions survive).
    let mut root = el().w_full().h_full().fill(ui.t.bg).child(if s.playing.is_some() { page.inert() } else { page });
    if let Some(p) = &s.playing {
        root = root.child(crate::player_view::player(p, lead).transition(pop_transition()));
    }
    root
}

/// A label with an optional leading glyph, in `c`.
fn labelled(glyph: Option<&'static Icon>, label: &str, font: TextStyle, c: Color) -> El {
    let mut r = row().gap(7.0).items_center();
    if let Some(g) = glyph { r = r.child(icon(g, 14.0).color(c).a11y_hidden()); }
    r.child(text(label).font(font).color(c))
}

fn button(ui: &Ui, key: &str, label: &str, primary: bool) -> El { button_icon(ui, key, None, label, primary) }

fn button_icon(ui: &Ui, key: &str, glyph: Option<&'static Icon>, label: &str, primary: bool) -> El {
    let t = &ui.t;
    el().key(key).role("button").label(label).focusable(true).h(38.0).px(18.0).center().radius(8.0)
        .fill(if primary { t.text } else { t.control_off })
        .hover_fill(if primary { t.text.alpha(0.85) } else { t.control_track })
        .cursor(rune::Cursor::Pointer)
        .child(labelled(glyph, label, STRONG, if primary { t.bg } else { t.text }))
}

fn chip(ui: &Ui, key: String, label: &str, on: bool) -> El {
    let t = &ui.t;
    el().key(key).role("tab").label(label).checked(on).focusable(true)
        .h(28.0).px(12.0).center().radius(14.0)
        .fill(if on { t.text } else { t.control_off })
        .child(text(label).font(SMALL).color(if on { t.bg } else { t.text }))
}

fn input(ui: &Ui, key: &str, edit: &rune::TextEdit, placeholder: &str) -> El {
    text_input(edit, BODY).key(key).label(placeholder).placeholder(placeholder, ui.t.text_secondary).color(ui.t.text)
        .single_line().w_full().h(40.0).px(12.0).align_y(rune::Align::Center).radius(8.0).fill(ui.t.control_off)
}

/// A picture from `images` once decoded, else `fallback` centred on a placeholder.
fn picture(s: &State, ui: &Ui, url: Option<String>, fallback: &str) -> El {
    let img = url.and_then(|u| s.images.get(&u));
    let base = el().fill(ui.t.control_track).center();
    match img {
        Some(img) if img.is_ready() => base.pixels_fit(img.pixels(), SurfaceFit::Fill),
        _ => base.child(text(fallback.chars().next().map(String::from).unwrap_or_default())
            .font(H1).color(ui.t.text_secondary)),
    }
}

// ── Setup ────────────────────────────────────────────────────────────────────────────

fn setup(s: &State, ui: &Ui) -> El {
    let t = &ui.t;
    let mut card = col().w(380.0).gap(14.0).padding(28.0).radius(14.0).fill(t.card).border(1.0, t.card_border)
        .child(text("Playa").font(H1).color(t.text));
    match s.screen {
        Screen::Server => {
            card = card
                .child(text("Enter the address of your Jellyfin server.").font(BODY).color(t.text_secondary).wrap())
                .child(input(ui, "server", &s.server_in, "http://192.168.1.10:8096")
                    .on_edit(|s: &mut State| &mut s.server_in)
                    .on_submit(|s: &mut State, _| crate::connect(s)))
                .child(button(ui, "connect", if s.busy { "Connecting…" } else { "Continue" }, true)
                    .on_press(|s: &mut State| crate::connect(s)));
        }
        _ => {
            let name = s.server.as_ref().map(|(url, name)| format!("{name} · {url}")).unwrap_or_default();
            card = card
                .child(text(format!("Sign in to {name}")).font(BODY).color(t.text_secondary).wrap())
                .child(input(ui, "user", &s.user_in, "Username")
                    .on_edit(|s: &mut State| &mut s.user_in)
                    .on_submit(|s: &mut State, _| crate::sign_in(s)))
                // Secure fields must be `.single_line()`: a multi-line one swallows Return.
                .child(input(ui, "password", &s.pass_in, "Password").secure()
                    .on_edit(|s: &mut State| &mut s.pass_in)
                    .on_submit(|s: &mut State, _| crate::sign_in(s)))
                .child(button(ui, "sign-in", if s.busy { "Signing in…" } else { "Sign in" }, true)
                    .on_press(|s: &mut State| crate::sign_in(s)))
                .child(text("Change server").key("change-server").role("link").font(SMALL).color(t.text_secondary)
                    .self_center().on_press(|s: &mut State| crate::change_server(s)));
        }
    }
    if let Some(e) = &s.error {
        card = card.child(text(e.as_str()).key("error").font(SMALL).color(ui.danger()).wrap());
    }
    // The whole backdrop moves the window; the card's controls keep their presses.
    col().w_full().h_full().center().window_drag().child(card)
}

// ── Main ─────────────────────────────────────────────────────────────────────────────

fn main(s: &State, ui: &Ui, lead: f32) -> El {
    let t = &ui.t;
    let tab_index = match s.tab { Tab::Home => 0, Tab::Movies => 1, Tab::Shows => 2 };
    let tabs = SegmentedControl::new(&["Home", "Movies", "Shows"], Some(tab_index))
        .icons(&[Some(&icons::HOME), Some(&icons::FILM), Some(&icons::TV)])
        .label("Pages")
        .as_tabs()
        .fit()
        .on_pick(|s: &mut State, i: usize, _: &mut Tx| crate::open_tab(s, [Tab::Home, Tab::Movies, Tab::Shows][i]))
        .build(&ui.k);

    // The window's context: what's open, under the app's name.
    let context = match (&s.detail, s.tab) {
        (Some(d), _) => match &d.info { Load::Ready(i) => i.title.clone(), _ => String::new() },
        (None, Tab::Home) => "Home".into(),
        (None, _) => crate::current_library(s).map(|l| l.name).unwrap_or_default(),
    };
    let user = s.session.as_ref().map(|x| format!("{} on {}", x.user_name, x.server_name)).unwrap_or_default();
    let account = IconButton::new(&icons::USER).label("Account")
        .on_press(move |_: &mut State, tx: &mut Tx| {
            let menu = PopupMenu::new()
                .item(PopupItem::new("who", user.clone()).enabled(false))
                .separator()
                .item(PopupItem::new("refresh", "Refresh"))
                .item(PopupItem::new("sign-out", "Sign Out"));
            tx.popup_menu(menu, "titlebar/account", |s: &mut State, picked, _| match picked {
                Some("refresh") => crate::refresh(s),
                Some("sign-out") => crate::sign_out(s),
                _ => {}
            });
        })
        .build(&ui.k).key("titlebar/account");

    // The band is the titlebar: it all drags the window but its controls, and starts after the
    // traffic lights. The pages' control sits in its middle, whatever is either side.
    let band = el().key("titlebar").w_full().h(BAR_H).window_drag()
        .child(row().w_full().h_full().pl(16f32.max(lead + 10.0)).pr(12.0).items_center().gap(10.0)
            .child(col().gap(1.0).shrink().min_w(0.0).max_w((ui.w / 2.0 - 140.0).max(80.0))
                .child(text("Playa").font(STRONG).color(t.text))
                .child(text(context).key("titlebar/context").font(SMALL).color(t.text_secondary).truncate()))
            .child(el().grow(1.0))
            .child(account))
        .child(row().pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0)).center().child(tabs));

    // The browse view stays mounted under an open detail page so its scroll position survives;
    // each page is keyed, so switching crossfades one into the other.
    let mut browse = match s.tab {
        Tab::Home => col().key("scroll/home").w_full().h_full().scroll(ScrollSpec::default())
            .child(home(s, ui).w_full().padding(PAD).pb(PAD + 56.0)),
        _ => library(s, ui),
    };
    if s.detail.is_some() { browse = browse.inert(); }
    let page = el().key(format!("page/{:?}", s.tab)).w_full().h_full().transition(page_transition()).child(browse);
    let mut panel = el().key("panel").grow(1.0).min_h(0.0).mx(INSET).mb(INSET).radius(PANEL_R).clip_rounded(PANEL_R)
        .fill(t.card).border(1.0, t.card_border)
        .child(page);
    if let Some(d) = &s.detail {
        panel = panel.child(detail(s, ui, d));
    }
    panel = panel.child(dock(ui));
    let mut shell = el().w_full().h_full().child(col().w_full().h_full().child(band).child(panel));
    if s.palette.is_some() {
        shell = shell.child(palette(s, ui));
    }
    shell.children(crate::card_menu::confirm_layer(s, &ui.k, t.text_secondary))
}

/// The floating bar at the panel's foot: "Search or jump to…" with ⌘K, the way into the palette.
fn dock(ui: &Ui) -> El {
    let t = &ui.t;
    let ask = row().key("dock/ask").role("button").label("Search or jump to").focusable(true)
        .w(300.0).h(34.0).pl(12.0).pr(8.0).gap(9.0).items_center().radius(10.0)
        .fill(t.bg).border(1.0, t.card_border).shadow(6.0, 18.0, t.shadow_soft)
        .hover_fill(t.control_track).cursor(rune::Cursor::Pointer)
        .child(icon(&icons::SEARCH, 14.0).color(t.text_secondary))
        .child(text("Search or jump to…").font(SMALL).color(t.text_secondary).grow(1.0))
        .child(el().px(6.0).h(20.0).center().radius(5.0).fill(t.control_off)
            .child(text("⌘K").font(SMALL).color(t.text_secondary)))
        .on_press(|s: &mut State, tx: &mut Tx| crate::toggle_palette(s, tx));
    row().key("dock").pin(Some(0.0), None, Some(0.0), Some(14.0)).center().child(ask)
}

/// The ⌘K palette: a field and what matches, at the window's top.
fn palette(s: &State, ui: &Ui) -> El {
    let t = &ui.t;
    let Some(p) = &s.palette else { return el() };
    let results = crate::palette_results(s);
    let field = text_input(&p.query, BODY).key("palette/input").label("Search or jump to")
        .placeholder("Search titles, or jump to a page…", t.text_secondary).color(t.text)
        .single_line().grow(1.0).h(40.0).align_y(rune::Align::Center)
        .on_edit(|s: &mut State| &mut s.palette.as_mut().unwrap().query)
        .on_submit(|s: &mut State, tx: &mut Tx| crate::palette_pick(s, 0, tx));
    let mut list = col().w_full().gap(2.0).py(6.0);
    for (i, (label, hint, _)) in results.iter().enumerate() {
        let glyph: &'static Icon = match hint.as_str() { "Page" => match label.as_str() { "Home" => &icons::HOME, "Movies" => &icons::FILM, _ => &icons::TV },
            "Movie" => &icons::FILM, "Show" => &icons::TV, _ => &icons::REFRESH };
        list = list.child(row().key(format!("palette/{i}/{label}")).role("option").label(label.as_str()).focusable(true)
            .w_full().h(34.0).px(10.0).gap(10.0).items_center().radius(8.0)
            .fill(if i == 0 { t.control_track } else { Color::TRANSPARENT }).hover_fill(t.control_off)
            .child(icon(glyph, 14.0).color(t.text_secondary))
            .child(text(label.as_str()).font(BODY).color(t.text).grow(1.0).truncate())
            .child(text(hint.as_str()).font(SMALL).color(t.text_secondary))
            .on_press(move |s: &mut State, tx: &mut Tx| crate::palette_pick(s, i, tx)));
    }
    if results.is_empty() {
        list = list.child(text("No matches in what's loaded.").font(SMALL).color(t.text_secondary).px(10.0).py(8.0));
    }
    let card = col().key("palette/card").w(520.0).radius(14.0).fill(t.card).border(1.0, t.card_border)
        .shadow(18.0, 48.0, t.shadow).clip_rounded(14.0)
        .child(row().w_full().px(14.0).gap(10.0).items_center().border_sides([0.0, 0.0, 1.0, 0.0], t.separator)
            .child(icon(&icons::SEARCH, 16.0).color(t.text_secondary)).child(field))
        .child(col().w_full().px(6.0).max_h(ui.h * 0.5).scroll(ScrollSpec::default()).child(list));
    // A press outside closes it; Escape too.
    el().key("palette").pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0)).fill(Color::srgb(0).alpha(if ui.dark { 0.35 } else { 0.12 }))
        .transition(pop_transition())
        .on_press(|s: &mut State| s.palette = None)
        .on_escape(|s: &mut State, _: &mut Tx| s.palette = None)
        .child(row().w_full().pt(BAR_H + 40.0).justify_center().child(card.on_press(|_: &mut State| {})))
}

fn status(ui: &Ui, msg: &str, error: bool, retry: fn(&mut State)) -> El {
    let mut c = col().w_full().py(60.0).gap(14.0).center()
        .child(text(msg).font(BODY).color(if error { ui.danger() } else { ui.t.text_secondary }).wrap());
    if error {
        c = c.child(button(ui, "retry", "Try again", false).on_press(move |s: &mut State| retry(s)));
    }
    c
}

fn home(s: &State, ui: &Ui) -> El {
    let rows = match &s.home {
        None | Some(Load::Loading) => return status(ui, "Loading…", false, crate::retry),
        Some(Load::Failed(e)) => return status(ui, e, true, crate::retry),
        Some(Load::Ready(rows)) => rows,
    };
    if rows.iter().all(|r| r.1.is_empty()) {
        return status(ui, "Nothing here yet.", false, crate::retry);
    }
    let mut c = col().gap(32.0);
    for (title, items) in rows.iter().filter(|r| !r.1.is_empty()) {
        let strip = items.iter().fold(row().gap(16.0), |r, it| r.child(poster(s, ui, title, it, POSTER_W)));
        c = c.child(col().w_full().gap(12.0)
            .child(text(title.as_str()).font(H2).color(ui.t.text))
            .child(el().key(format!("row/{title}")).w_full().scroll_x().child(strip)));
    }
    c
}

fn library(s: &State, ui: &Ui) -> El {
    let shell = |key: String, body: El| col().key(key).w_full().h_full().scroll(ScrollSpec::default()).child(body.w_full().padding(PAD).pb(PAD + 56.0));
    let kind = crate::kind(s.tab);
    match &s.libs {
        None | Some(Load::Loading) => return shell(format!("scroll/{kind}"), status(ui, "Loading…", false, crate::retry)),
        Some(Load::Failed(e)) => return shell(format!("scroll/{kind}"), status(ui, e, true, crate::retry)),
        Some(Load::Ready(_)) => {}
    }
    let libs = crate::libraries_for(s, s.tab);
    let Some(current) = crate::current_library(s) else {
        let msg = if s.tab == Tab::Movies { "No movie libraries." } else { "No TV libraries." };
        return shell(format!("scroll/{kind}"), status(ui, msg, false, crate::retry));
    };
    let mut c = col().gap(18.0);
    if libs.len() > 1 {
        c = c.child(libs.iter().fold(row().gap(8.0).flex_wrap(), |r, l| {
            let id = l.id.clone();
            r.child(chip(ui, format!("lib/{}", l.id), &l.name, l.id == current.id)
                .on_press(move |s: &mut State| crate::pick_library(s, id.clone())))
        }));
    }
    let body = match s.grids.get(&current.id) {
        None | Some(Load::Loading) => c.child(status(ui, "Loading…", false, crate::retry)),
        Some(Load::Failed(e)) => c.child(status(ui, e, true, crate::retry)),
        Some(Load::Ready(g)) => c.child(grid(s, ui, &current, g)),
    };
    // One viewport per library, so each reports its own distance from the end. Within ~1.5
    // screens of it, the next page loads.
    let id = current.id.clone();
    shell(format!("scroll/{}", current.id), body)
        .on_scroll_tail_gap(ui.h * 1.5, move |s: &mut State, far| crate::near_end(s, id.clone(), !far))
}

fn grid(s: &State, ui: &Ui, lib: &crate::api::Library, g: &Grid) -> El {
    // Auto-fill columns: as many ≥150 pt columns as fit, cards stretched to fill the row.
    let avail = ui.w - 2.0 * (PAD + INSET);
    let cols = ((avail + GAP) / (POSTER_W + GAP)).floor().max(2.0);
    let card_w = ((avail - (cols - 1.0) * GAP) / cols).floor();
    let posters = g.items.iter().fold(row().w_full().gap(GAP).flex_wrap(), |r, it| r.child(poster(s, ui, &lib.id, it, card_w)));
    let mut c = col().w_full().gap(20.0)
        .child(text(format!("{} · {} titles", lib.name, g.total)).font(SMALL).color(ui.t.text_secondary));
    if g.items.is_empty() {
        return c.child(status(ui, "This library is empty.", false, crate::retry));
    }
    c = c.child(posters);
    if g.items.len() < g.total {
        let tail = match &g.more {
            Some(Load::Failed(e)) => row().gap(12.0).items_center()
                .child(text(format!("Couldn't load more: {e}")).font(SMALL).color(ui.danger()))
                .child(button(ui, "more-retry", "Retry", false).h(30.0).on_press(|s: &mut State| crate::retry_more(s))),
            _ => row().child(text("Loading…").font(SMALL).color(ui.t.text_secondary)),
        };
        c = c.child(tail.key("grid-tail").self_center().py(12.0));
    }
    c
}

fn poster(s: &State, ui: &Ui, scope: &str, it: &Item, w: f32) -> El {
    let url = s.poster_url(it.image.as_ref());
    let (card, hover, target) = (it.clone(), it.clone(), crate::card_menu::Target::item(it));
    let place = crate::card_menu::Place::Card(scope == crate::card_menu::CONTINUE_WATCHING);
    col().key(format!("poster/{scope}/{}", it.id)).role("button").label(it.title.as_str()).focusable(true)
        .w(w).gap(6.0)
        .child(marks(ui, picture(s, ui, url, &it.title).size(w, w * 1.5).radius(8.0).clip_rounded(8.0), w, it.played, it.progress))
        .child(text(it.title.as_str()).font(BODY).color(ui.t.text).truncate())
        .child(text(it.sub.as_str()).font(SMALL).color(ui.t.text_secondary).truncate())
        .cursor(rune::Cursor::Pointer)
        // The detail page's backdrop starts loading while the pointer rests on the card.
        .on_hover(move |s: &mut State| crate::prefetch(s, &hover))
        .on_press(move |s: &mut State| crate::open_item(s, &card))
        .on_secondary_press(move |_: &mut State, press: rune::PointerPress, tx: &mut Tx| crate::card_menu::open(target.clone(), place, press, tx))
}

/// A picture's progress bar (partly watched) or watched check, in its corner and foot.
fn marks(ui: &Ui, mut pic: El, w: f32, played: bool, progress: Option<f64>) -> El {
    if let Some(p) = progress.filter(|_| !played) {
        pic = pic
            .child(el().pin(Some(0.0), None, Some(0.0), Some(0.0)).h(4.0).fill(ui.t.edge))
            .child(el().pin(Some(0.0), None, None, Some(0.0)).h(4.0).w(w * p as f32).fill(ui.accent()));
    }
    if played {
        pic = pic.child(el().absolute(w - 30.0, 8.0).size(22.0, 22.0).radius(11.0).fill(ui.accent()).center()
            .label("Watched").child(icon(&icons::CHECK, 13.0).color(Color::srgb(0xffffff))));
    }
    pic
}

// ── Detail ───────────────────────────────────────────────────────────────────────────

fn detail(s: &State, ui: &Ui, d: &Detail) -> El {
    let body = match &d.info {
        Load::Loading => status(ui, "Loading…", false, crate::retry_detail),
        Load::Failed(e) => status(ui, e, true, crate::retry_detail),
        Load::Ready(info) => {
            let mut c = col().w_full().child(hero(s, ui, info));
            if info.kind == "Series" {
                c = c.child(seasons(s, ui, d));
            }
            c
        }
    };
    let back = button_icon(ui, "back", Some(&icons::CHEVRON_LEFT), "Back", false).h(32.0).px(12.0).absolute(PAD, 16.0)
        .fill(ui.t.card.alpha(0.8)).hover_fill(ui.t.card.alpha(0.95))
        .on_press(|s: &mut State| crate::close_detail(s));
    el().key(format!("detail/{}", d.id)).pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0)).fill(ui.t.card)
        .transition(sheet_transition())
        .on_escape(|s: &mut State, _: &mut Tx| crate::close_detail(s))
        .child(col().key("detail/scroll").w_full().h_full().scroll(ScrollSpec::default()).child(body.pb(40.0)))
        .child(back)
}

fn hero(s: &State, ui: &Ui, info: &Info) -> El {
    let t = &ui.t;
    let hero_h = if info.backdrop.is_some() { (ui.w * 9.0 / 16.0).clamp(320.0, 520.0) } else { 300.0 };
    let ready = |url: Option<String>| url.and_then(|u| s.images.get(&u)).filter(|i| i.is_ready());
    // The full backdrop, else the small one fetched first (or while hovering the card).
    let backdrop = ready(s.backdrop_url(info.backdrop.as_ref())).or_else(|| ready(s.backdrop_low_url(info.backdrop.as_ref())));
    let mut stage = el().w_full().h(hero_h).fill(t.control_track);
    if let Some(img) = backdrop {
        stage = stage.pixels_fit(img.pixels(), SurfaceFit::Fill);
    }
    let scrim = el().pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .linear_gradient(std::f32::consts::PI, [(0.0, t.card.alpha(0.0)), (0.55, t.card.alpha(0.55)), (1.0, t.card)]);

    let logo = ready(s.logo_url(info.logo.as_ref()));
    let title = match logo {
        Some(img) => el().w(360.0).h(110.0).pixels_fit(img.pixels(), SurfaceFit::Fit).surface_anchor(rune::Align::Start, rune::Align::End)
            .label(info.title.as_str()),
        None => text(info.title.as_str()).font(HERO).color(t.text).wrap().max_w(720.0),
    };
    let mut meta: Vec<String> = Vec::new();
    if !info.year.is_empty() { meta.push(info.year.clone()); }
    if let Some(r) = &info.rating { meta.push(r.clone()); }
    if let Some(r) = &info.runtime { meta.push(r.clone()); }
    if let Some(Load::Ready(list)) = s.detail.as_ref().and_then(|d| d.seasons.as_ref()) {
        meta.push(if list.len() == 1 { "1 season".into() } else { format!("{} seasons", list.len()) });
    }
    if let Some(score) = info.score { meta.push(format!("★ {score:.1}")); }

    let poster = picture(s, ui, s.poster_url(info.poster.as_ref()), &info.title)
        .size(140.0, 210.0).radius(8.0).clip_rounded(8.0);
    let mut block = col().gap(10.0).shrink().grow(1.0).child(title)
        .child(text(meta.join("  ·  ")).font(BODY).color(t.text_secondary));
    if !info.genres.is_empty() {
        block = block.child(text(info.genres.join(", ")).font(SMALL).color(t.text_secondary).truncate());
    }
    let over = row().pin(Some(32.0), None, Some(32.0), Some(24.0)).gap(24.0).items_end().child(poster).child(block);

    let mut c = col().w_full().gap(18.0).child(stage.child(scrim).child(over));
    if let Some(play) = play_button(s, ui, info) {
        c = c.child(row().px(32.0).child(play));
    }
    if !info.overview.is_empty() {
        c = c.child(text(info.overview.as_str()).font(BODY.lh(21.0)).color(t.text).wrap().max_w(820.0).px(32.0));
    }
    c
}

/// Play / Resume for a movie, or the episode to watch next in the picked season of a series.
fn play_button(s: &State, ui: &Ui, info: &Info) -> Option<El> {
    let (id, title, sub, resume, what) = if info.kind == "Series" {
        let d = s.detail.as_ref()?;
        let Some(Load::Ready(eps)) = d.season.as_ref().and_then(|id| d.episodes.get(id)) else { return None };
        let e = eps.iter().find(|e| !e.played && e.resume > 0.0)
            .or_else(|| eps.iter().find(|e| !e.played)).or(eps.first())?;
        let se = match (e.season, e.number) { (Some(a), Some(b)) => format!(" S{a}:E{b}"), (_, Some(b)) => format!(" E{b}"), _ => String::new() };
        (e.id.clone(), info.title.clone(), e.title.clone(), if e.played { 0.0 } else { e.resume }, se)
    } else {
        (info.id.clone(), info.title.clone(), info.year.clone(), info.resume, String::new())
    };
    // Until the item itself arrives the resume point isn't known.
    if s.detail.as_ref().is_some_and(|d| d.partial) { return None; }
    let label = if resume > 0.0 {
        format!("Resume{what} from {}", crate::playback::clock(resume))
    } else {
        format!("Play{what}")
    };
    Some(button_icon(ui, "play", Some(&icons::PLAY), &label, true).h(40.0).px(22.0)
        .on_press(move |s: &mut State| crate::playback::play(s, id.clone(), title.clone(), sub.clone(), resume)))
}

fn seasons(s: &State, ui: &Ui, d: &Detail) -> El {
    let t = &ui.t;
    let list = match &d.seasons {
        None | Some(Load::Loading) => return status(ui, "Loading seasons…", false, crate::retry_detail),
        Some(Load::Failed(e)) => return status(ui, e, true, crate::retry_detail),
        Some(Load::Ready(list)) => list,
    };
    if list.is_empty() {
        return status(ui, "No seasons.", false, crate::retry_detail);
    }
    let picker = list.iter().fold(row().gap(8.0).flex_wrap(), |r, season| {
        let id = season.id.clone();
        r.child(chip(ui, format!("season/{}", season.id), &season.name, d.season.as_ref() == Some(&season.id))
            .on_press(move |s: &mut State| crate::pick_season(s, id.clone())))
    });
    let eps = match d.season.as_ref().and_then(|id| d.episodes.get(id)) {
        None | Some(Load::Loading) => status(ui, "Loading episodes…", false, crate::retry_detail),
        Some(Load::Failed(e)) => status(ui, e, true, crate::retry_detail),
        Some(Load::Ready(eps)) if eps.is_empty() => status(ui, "No episodes.", false, crate::retry_detail),
        Some(Load::Ready(eps)) => {
            let series = match &d.info { Load::Ready(i) => i.title.clone(), _ => String::new() };
            eps.iter().fold(col().w_full().gap(18.0), |c, e| c.child(episode(s, ui, e, &series)))
        }
    };
    col().w_full().px(32.0).pt(28.0).gap(18.0)
        .child(text("Episodes").font(H2).color(t.text))
        .child(picker)
        .child(eps)
}

fn episode(s: &State, ui: &Ui, e: &Episode, series: &str) -> El {
    let t = &ui.t;
    let (w, h) = (240.0, 135.0);
    let still = marks(ui, picture(s, ui, s.still_url(e.still.as_ref()), &e.title)
        .size(w, h).radius(6.0).clip_rounded(6.0), w, e.played, e.progress);
    let title = match e.number {
        Some(n) => format!("{n}. {}", e.title),
        None => e.title.clone(),
    };
    let mut meta = e.runtime.clone().unwrap_or_default();
    if e.played { meta = if meta.is_empty() { "Watched".into() } else { format!("{meta} · Watched") }; }
    else if let Some(p) = e.progress { meta = format!("{meta} · {}% watched", (p * 100.0).round()); }
    let (id, series, name, resume) = (e.id.clone(), series.to_string(), e.title.clone(), if e.played { 0.0 } else { e.resume });
    let target = crate::card_menu::Target::episode(e, &series);
    row().key(format!("episode/{}", e.id)).role("button").label(e.title.as_str()).focusable(true).w_full().gap(16.0)
        .padding(6.0).radius(10.0).hover_fill(t.hover)
        .cursor(rune::Cursor::Pointer)
        .on_press(move |s: &mut State| crate::playback::play(s, id.clone(), series.clone(), name.clone(), resume))
        .on_secondary_press(move |_: &mut State, press: rune::PointerPress, tx: &mut Tx| crate::card_menu::open(target.clone(), crate::card_menu::Place::Episode, press, tx))
        .child(still)
        .child(col().gap(4.0).grow(1.0).shrink().min_w(0.0)
            .child(text(title).font(STRONG).color(t.text).truncate())
            .child(text(meta).font(SMALL).color(t.text_secondary))
            .child(text(e.overview.as_str()).font(SMALL.lh(18.0)).color(t.text_secondary).wrap().max_lines(3)))
}
