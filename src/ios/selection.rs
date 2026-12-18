//! The phone's Select mode chrome: badges on cards/rows, the floating selection bar above the tab
//! bar, and the bulk-actions sheet (in `sheet.rs`). Selection state and actions are shared with the
//! desktop/web shell in `crate::selection`.

use super::ui::{self, Frame, HIT};
use crate::icons;
use crate::selection;
use crate::State;
use rune::tok::TextStyle;
use rune::{Color, El, Transition, Tx, el, icon, row, text};
use rune_kit_core::glyphs::{CIRCLE_CHECK, EYE_OFF};

pub fn springs() -> rune::SpringPair {
    rune::SpringPair::new(rune::Spring::new(0.18, 0.0), rune::Spring::new(0.14, 0.0))
}

pub fn badge(u: &Frame, selected: bool, size: f32) -> El {
    let mut b = el().key("selection-check").size(size, size).radius(size / 2.0)
        .fill(if selected { u.accent() } else { Color::srgb(0).alpha(0.55) }).center()
        .border(if selected { 0.0 } else { 1.5 }, Color::srgb(0xffffff).alpha(0.8))
        .transition(Transition::opacity().combined(Transition::scale(0.85)).springs(springs()))
        .inert().a11y_hidden();
    if selected { b = b.child(icon(&icons::CHECK, (size * 0.58).round()).color(Color::srgb(0xffffff))); }
    b
}

pub fn card_badge(u: &Frame, selected: bool) -> El {
    el().key("selection-badge").absolute(8.0, 8.0).child(badge(u, selected, 22.0))
}

pub fn search_badge(u: &Frame, selected: bool) -> El {
    el().key("selection-badge").absolute(-4.0, -4.0).child(badge(u, selected, 18.0))
}

pub fn ring(u: &Frame, w: f32, h: f32, radius: f32) -> El {
    el().key("selection-ring").absolute(0.0, 0.0).size(w, h).radius(radius).border(2.0, u.accent())
        .transition(Transition::opacity().springs(springs())).inert().a11y_hidden()
}

fn bar_button(u: &Frame, key: &str, glyph: Option<&'static rune::Icon>, words: Option<&str>, label: &str, enabled: bool, press: impl Fn(&mut State, &mut Tx) + 'static) -> El {
    let ink = if enabled { u.t.text } else { u.t.text_secondary.alpha(0.45) };
    let mut b = el().key(key).role("button").label(label.to_owned()).help(label.to_owned())
        .size(if words.is_some() { HIT } else { 40.0 }, 40.0).center().radius(10.0)
        .fill(Color::TRANSPARENT).cursor(if enabled { rune::Cursor::Pointer } else { rune::Cursor::Default });
    if enabled { b = b.focusable(true).hover_fill(u.t.hover).on_press(press); } else { b = b.focusable(false).aria_disabled(true); }
    if let Some(g) = glyph { b = b.child(icon(g, 19.0).color(ink).a11y_hidden()); }
    if let Some(w) = words { b = b.child(text(w).font(TextStyle::new(13.0, 550.0)).color(ink)); }
    b
}

fn act(action: &'static str) -> impl Fn(&mut State, &mut Tx) + 'static {
    move |s: &mut State, tx: &mut Tx| {
        let ts = selection::targets(s);
        let _ = selection::pick(s, &ts, action, tx);
    }
}

/// The floating iOS selection bar, above the tab bar/keyboard. It is an overlay, so entering or
/// leaving Select mode never reflows the page.
pub fn bar(s: &State, u: &Frame) -> Option<El> {
    if !s.selection.active() || s.player_visible() { return None; }
    let ts = selection::targets(s);
    let n = s.selection.ids.len();
    let playable = ts.iter().filter(|t| crate::card_menu::playable(&t.kind)).count();
    let all_played = !ts.is_empty() && ts.iter().all(|t| t.played);
    let all_fav = !ts.is_empty() && ts.iter().all(|t| t.favorite);
    let has_items = !ts.is_empty();
    let label = if n == 0 { "Select items".to_string() } else if n == 1 { "1 selected".to_string() } else { format!("{n} selected") };
    let content = row().w_full().h(52.0).px(6.0).gap(1.0).items_center()
        .child(bar_button(u, "ios/selection/done", None, Some("Done"), "Done selecting", true, |s, tx| {
            selection::clear_selection(s);
            tx.animated();
        }))
        .child(text(label).font(TextStyle::new(14.0, 600.0)).color(u.t.text).grow(1.0).shrink().min_w(0.0).truncate().px(4.0))
        .child(bar_button(u, "ios/selection/all", None, Some("All"), "Select all", true, |s, tx| { let _ = selection::select_all_current(s, tx); }))
        .child(bar_button(u, "ios/selection/play", Some(&icons::PLAY), None, "Play", has_items && playable > 0, act("play")))
        .child(bar_button(u, "ios/selection/watched", Some(if all_played { &EYE_OFF } else { &CIRCLE_CHECK }), None, if all_played { "Mark as unwatched" } else { "Mark as watched" }, has_items, act(if all_played { "unwatched" } else { "watched" })))
        .child(bar_button(u, "ios/selection/favorite", Some(if all_fav { &icons::STAR } else { &icons::STAR_FILLED }), None, if all_fav { "Remove from favorites" } else { "Add to favorites" }, has_items, act(if all_fav { "unfavorite" } else { "favorite" })))
        .child(bar_button(u, "ios/selection/more", Some(&icons::MORE), None, "More actions…", has_items, |s, _tx| {
            let ts = selection::targets(s);
            if !ts.is_empty() { s.ios.sheet = Some(super::Sheet::Bulk(ts)); }
        }));
    let w = ((u.w - 2.0 * 8.0).max(280.0)).min(392.0);
    let x = ((u.w - w) / 2.0).max(8.0);
    let bottom = u.bottom.max(u.keyboard) + 8.0;
    let pill = el().w_full().radius(16.0).fill(u.t.card).border(1.0, u.t.card_border)
        .shadow(18.0, 36.0, u.t.shadow).clip_rounded(16.0).child(content);
    let open = if u.reduced { Transition::opacity() } else { Transition::opacity().combined(Transition::offset(0.0, -6.0)).springs(springs()) };
    Some(el().key("ios/selection/bar").pin(None, None, Some(x), Some(bottom)).w(w).transition(open).child(pill))
}

/// A visible Select / Done text button for iOS page headers and section headers.
pub fn select_button(s: &State, u: &Frame, key: &str, scope: &str) -> El {
    let scope = scope.to_string();
    let active = s.selection.scope == scope && s.selection.active();
    let label = if active { "Done" } else { "Select" };
    ui::text_action(u, key, label, u.accent())
        .on_press(move |s: &mut State, tx: &mut Tx| selection::toggle_select_mode(s, &scope, tx))
}
