//! The app's modal dialog chrome, shared by Third-party notices and What's New: a dimmed
//! window-sized backdrop, a centred panel on the shared popover surface (#242424, hairline ring,
//! elevation, rounded corners), a header with title, muted subtitle and close ×, a full-width
//! divider, a scrollable body with consistent padding, and an optional footer action row under
//! its own divider. Backdrop press, × and Escape all call the owner's close handler.

use crate::popover;
use crate::view::Ui;
use crate::State;
use rune::{Color, El, ScrollSpec, TextStyle, Tx, col, el, row, text};

pub struct Modal<'a> {
    pub key: &'a str,
    pub title: String,
    pub subtitle: Option<String>,
    pub width: f32,
    pub max_height: f32,
    pub body: El,
    pub footer: Option<El>,
    pub on_close: fn(&mut State, &mut Tx),
}

const TITLE: TextStyle = TextStyle::new(15.0, 600.0);
const SUBTITLE: TextStyle = TextStyle::new(12.0, 400.0);

pub fn build(ui: &Ui, m: Modal<'_>) -> El {
    let t = &ui.t;
    let w = m.width.min((ui.w - 48.0).max(320.0));
    let max_h = m.max_height.min((ui.h - 48.0).max(240.0));
    let close = el().key(format!("{}/close", m.key)).role("button").label("Close").help("Close (Esc)").focusable(true)
        .size(28.0, 28.0).center().radius(7.0).hover_fill(t.control_off).cursor(rune::Cursor::Pointer)
        .on_press(m.on_close)
        .child(text("×").font(TextStyle::new(20.0, 400.0)).color(t.text_secondary));
    let mut title_col = col().gap(4.0).grow(1.0).shrink().min_w(0.0)
        .child(text(m.title.clone()).font(TITLE).color(t.text));
    if let Some(subtitle) = &m.subtitle {
        title_col = title_col.child(text(subtitle.clone()).font(SUBTITLE).color(t.text_secondary).wrap());
    }
    // A lone title line sits centred against the close button; with a subtitle the button stays
    // level with the title instead of drifting down towards the subtitle.
    let head = row().w_full().px(24.0).pt(20.0).pb(14.0).gap(16.0);
    let head = if m.subtitle.is_none() { head.items_center() } else { head.items_start() };
    let head = head.child(title_col).child(close);
    let divider = || el().w_full().h(1.0).fill(t.separator);
    let footer_h = if m.footer.is_some() { 64.0 } else { 0.0 };
    let chrome = 80.0 + footer_h;
    // The body's selectable texts share one selection group, so a drag can run across a
    // changelog's bullets or a notice's licence and detail lines. Headers and buttons stay
    // outside it.
    let body = col().w_full().max_h((max_h - chrome).max(120.0)).scroll(ScrollSpec::default()).scroll_margin(4.0)
        .child(m.body.selection_group(true).w_full().px(24.0).pt(20.0).pb(28.0));
    let mut surface = popover::surface::<State>(&ui.k, t, m.key, &m.title, w)
        .role("dialog").max_h(max_h).focusable(true).modal_tx(true, m.on_close).on_escape(m.on_close)
        .child(head).child(divider()).child(body);
    if let Some(footer) = m.footer {
        surface = surface.child(divider()).child(row().w_full().px(24.0).py(14.0).gap(10.0).justify_end().child(footer));
    }
    el().key(format!("{}/backdrop", m.key)).role("presentation").pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .fill(Color::srgb(0).alpha(0.45))
        .on_background_press(m.on_close)
        .on_escape(m.on_close)
        .child(row().w_full().h_full().center().child(surface))
}
