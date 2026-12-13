//! The whole UI: setup card, top nav, poster rows and grids. Black, white, neutral grays.

use crate::api::Item;
use crate::{Grid, Load, Screen, State, Tab};
use rune::tok::TextStyle;
use rune::{Color, Cx, El, ScrollSpec, SurfaceFit, col, el, row, text, text_input};

fn bg() -> Color { Color::srgb(0x000000) }
fn fg() -> Color { Color::srgb(0xffffff) }
fn dim() -> Color { Color::srgb(0x9a9a9a) }
fn faint() -> Color { Color::srgb(0x5c5c5c) }
fn panel() -> Color { Color::srgb(0x161616) }
fn field() -> Color { Color::srgb(0x1f1f1f) }
fn danger() -> Color { Color::srgb(0xff6b6b) }

const BODY: TextStyle = TextStyle::new(14.0, 400.0);
const SMALL: TextStyle = TextStyle::new(12.5, 400.0);
const STRONG: TextStyle = TextStyle::new(14.0, 600.0);
const H1: TextStyle = TextStyle::new(26.0, 700.0);
const H2: TextStyle = TextStyle::new(18.0, 650.0);

const POSTER_W: f32 = 150.0;
const POSTER_H: f32 = 225.0;

pub fn view(s: &State, _cx: &mut Cx<State>) -> El {
    let page = match s.screen {
        Screen::Server | Screen::Login => setup(s),
        Screen::Main => main(s),
    };
    col().w_full().h_full().fill(bg()).child(page)
}

fn button(key: &str, label: &str, primary: bool) -> El {
    el().key(key).role("button").label(label).focusable(true).h(38.0).px(18.0).center().radius(8.0)
        .fill(if primary { fg() } else { field() })
        .hover_fill(if primary { Color::srgb(0xdddddd) } else { Color::srgb(0x2a2a2a) })
        .child(text(label).font(STRONG).color(if primary { bg() } else { fg() }))
}

fn input(key: &str, edit: &rune::TextEdit, placeholder: &str) -> El {
    text_input(edit, BODY).key(key).label(placeholder).placeholder(placeholder, faint()).color(fg())
        .single_line().w_full().h(40.0).px(12.0).align_y(rune::Align::Center).radius(8.0).fill(field())
}

// ── Setup ────────────────────────────────────────────────────────────────────────────

fn setup(s: &State) -> El {
    let mut card = col().w(380.0).gap(14.0).padding(28.0).radius(14.0).fill(panel())
        .child(text("Playa").font(H1).color(fg()));
    match s.screen {
        Screen::Server => {
            card = card
                .child(text("Enter the address of your Jellyfin server.").font(BODY).color(dim()).wrap())
                .child(input("server", &s.server_in, "http://192.168.1.10:8096")
                    .on_edit(|s: &mut State| &mut s.server_in)
                    .on_submit(|s: &mut State, _| crate::connect(s)))
                .child(button("connect", if s.busy { "Connecting…" } else { "Continue" }, true)
                    .on_press(|s: &mut State| crate::connect(s)));
        }
        _ => {
            let name = s.server.as_ref().map(|(url, name)| format!("{name} · {url}")).unwrap_or_default();
            card = card
                .child(text(format!("Sign in to {name}")).font(BODY).color(dim()).wrap())
                .child(input("user", &s.user_in, "Username")
                    .on_edit(|s: &mut State| &mut s.user_in)
                    .on_submit(|s: &mut State, _| crate::sign_in(s)))
                .child(input("password", &s.pass_in, "Password").secure()
                    .on_edit(|s: &mut State| &mut s.pass_in)
                    .on_submit(|s: &mut State, _| crate::sign_in(s)))
                .child(button("sign-in", if s.busy { "Signing in…" } else { "Sign in" }, true)
                    .on_press(|s: &mut State| crate::sign_in(s)))
                .child(text("Change server").key("change-server").role("link").font(SMALL).color(dim())
                    .self_center().on_press(|s: &mut State| crate::change_server(s)));
        }
    }
    if let Some(e) = &s.error {
        card = card.child(text(e.as_str()).key("error").font(SMALL).color(danger()).wrap());
    }
    col().w_full().h_full().center().child(card)
}

// ── Main ─────────────────────────────────────────────────────────────────────────────

fn main(s: &State) -> El {
    let tab = |t: Tab, label: &str| {
        let on = s.tab == t;
        el().key(format!("tab/{label}")).role("tab").label(label).checked(on).focusable(true)
            .h(32.0).px(14.0).center().radius(16.0)
            .fill(if on { Color::srgb(0x262626) } else { bg() })
            .hover_fill(Color::srgb(0x1c1c1c))
            .child(text(label).font(STRONG).color(if on { fg() } else { dim() }))
            .on_press(move |s: &mut State, tx: &mut rune::Tx| { tx.instant(); crate::open_tab(s, t) })
    };
    let user = s.session.as_ref().map(|x| x.user_name.clone()).unwrap_or_default();
    let header = row().w_full().h(56.0).px(24.0).gap(6.0).items_center()
        .border_sides([0.0, 0.0, 1.0, 0.0], Color::srgb(0x1a1a1a))
        .child(text("Playa").font(H2).color(fg()).mr(18.0))
        .child(tab(Tab::Home, "Home"))
        .child(tab(Tab::Movies, "Movies"))
        .child(tab(Tab::Shows, "Shows"))
        .child(el().grow(1.0))
        .child(text(user).font(SMALL).color(dim()).mr(10.0))
        .child(button("sign-out", "Sign out", false).h(30.0).px(12.0)
            .on_press(|s: &mut State| crate::sign_out(s)));
    let body = match s.tab {
        Tab::Home => home(s),
        _ => library(s),
    };
    col().w_full().h_full().child(header)
        .child(col().key(format!("scroll/{}", crate::kind(s.tab))).w_full().grow(1.0).min_h(0.0)
            .scroll(ScrollSpec::default()).child(body.w_full().padding(24.0)))
}

fn status(msg: &str, error: bool) -> El {
    let mut c = col().w_full().py(60.0).gap(14.0).center()
        .child(text(msg).font(BODY).color(if error { danger() } else { dim() }).wrap());
    if error {
        c = c.child(button("retry", "Try again", false).on_press(|s: &mut State| crate::retry(s)));
    }
    c
}

fn home(s: &State) -> El {
    let rows = match &s.home {
        None | Some(Load::Loading) => return status("Loading…", false),
        Some(Load::Failed(e)) => return status(e, true),
        Some(Load::Ready(rows)) => rows,
    };
    let mut c = col().gap(32.0);
    for (title, items) in rows.iter().filter(|r| !r.1.is_empty()) {
        let strip = items.iter().fold(row().gap(16.0), |r, it| r.child(poster(s, title, it)));
        c = c.child(col().w_full().gap(12.0)
            .child(text(*title).font(H2).color(fg()))
            .child(el().key(format!("row/{title}")).w_full().scroll_x().child(strip)));
    }
    if rows.iter().all(|r| r.1.is_empty()) {
        return status("Nothing here yet.", false);
    }
    c
}

fn library(s: &State) -> El {
    match &s.libs {
        None | Some(Load::Loading) => return status("Loading…", false),
        Some(Load::Failed(e)) => return status(e, true),
        Some(Load::Ready(_)) => {}
    }
    let libs = crate::libraries_for(s, s.tab);
    let Some(current) = crate::current_library(s) else {
        return status(if s.tab == Tab::Movies { "No movie libraries." } else { "No TV libraries." }, false);
    };
    let mut c = col().gap(18.0);
    if libs.len() > 1 {
        c = c.child(libs.iter().fold(row().gap(8.0).flex_wrap(), |r, l| {
            let on = l.id == current.id;
            let id = l.id.clone();
            r.child(el().key(format!("lib/{}", l.id)).role("tab").label(l.name.as_str()).checked(on).focusable(true)
                .h(28.0).px(12.0).center().radius(14.0)
                .fill(if on { fg() } else { field() })
                .child(text(l.name.as_str()).font(SMALL).color(if on { bg() } else { fg() }))
                .on_press(move |s: &mut State, tx: &mut rune::Tx| { tx.instant(); crate::pick_library(s, id.clone()) }))
        }));
    }
    match s.grids.get(&current.id) {
        None | Some(Load::Loading) => c.child(status("Loading…", false)),
        Some(Load::Failed(e)) => c.child(status(e, true)),
        Some(Load::Ready(g)) => c.child(grid(s, &current, g)),
    }
}

fn grid(s: &State, lib: &crate::api::Library, g: &Grid) -> El {
    let posters = g.items.iter().fold(row().w_full().gap(20.0).flex_wrap(), |r, it| r.child(poster(s, &lib.id, it)));
    let mut c = col().w_full().gap(20.0)
        .child(text(format!("{} · {} of {}", lib.name, g.items.len(), g.total)).font(SMALL).color(dim()));
    if g.items.is_empty() {
        return c.child(status("This library is empty.", false));
    }
    c = c.child(posters);
    if g.items.len() < g.total {
        let label = match &g.more {
            Some(Load::Loading) => "Loading…".to_string(),
            Some(Load::Failed(e)) => format!("{e} Try again"),
            _ => format!("Load more ({} left)", g.total - g.items.len()),
        };
        c = c.child(button("load-more", &label, false).self_center()
            .on_press(|s: &mut State| crate::load_more(s)));
    }
    c
}

fn poster(s: &State, scope: &str, it: &Item) -> El {
    let img = it.image.as_ref().and_then(|(id, tag)| s.images.get(&format!("{id}:{tag}")));
    let mut art = el().size(POSTER_W, POSTER_H).radius(8.0).clip_rounded(8.0).fill(panel()).center();
    match img {
        Some(img) if img.is_ready() => art = art.pixels_fit(img.pixels(), SurfaceFit::Fill),
        _ => art = art.child(text(it.title.chars().next().map(String::from).unwrap_or_default())
            .font(H1).color(faint())),
    }
    col().key(format!("poster/{scope}/{}", it.id)).w(POSTER_W).gap(6.0)
        .child(art)
        .child(text(it.title.as_str()).font(BODY).color(fg()).truncate())
        .child(text(it.sub.as_str()).font(SMALL).color(dim()).truncate())
}
