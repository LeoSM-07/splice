//! The app's popover, built as OpenCode's Rune app builds every menu and picker
//! (`opencode-ui/src/popover`): one surface (raised fill, the kit's floating elevation, corners
//! concentric with a row's highlight), anchored to its trigger's key on a side, flipped and
//! kept inside the window (`anchored_fit`) at whole points (`anchored_round`); it grows out of
//! the trigger in 0.12 s with no bounce and is gone in the frame it closes. A window-sized
//! scrim under it closes it on a press outside; Escape closes it wherever focus is. The lit
//! row follows the pointer at once and the arrow keys; Return picks it; Tab leaves.
//!
//! The host keeps which row is lit and passes it in; this module only draws and maps keys.

use rune::tok::{TextStyle, Theme};
use rune::{Align, Color, El, Icon, Key, KeyEvent, Side, Spring, SpringPair, Transition, Tx, Vec2, col, el, icon, row, text};
use rune_kit_core::Kit;

/// From the surface's edge to a row's highlight.
pub const INSET: f32 = 4.0;
pub const ROW_R: f32 = 6.0;
pub const ROW_H: f32 = 32.0;
const LABEL: TextStyle = TextStyle::new(13.5, 450.0);

/// A fill a step away from the panel it floats over, in the theme's own neutral grey. The panel
/// is filled with `card`, so a menu filled with plain `card` has no edge against it; lifting it
/// (dark) or dropping it a shade (light) is what makes the surface read as raised.
fn raised_fill(t: &Theme, dark: bool) -> Color {
    let [l, _, _, a] = t.card.to_oklab();
    let step = if dark { 0.07 } else { -0.035 };
    Color::from_oklab([(l + step).clamp(0.0, 1.0), 0.0, 0.0, a])
}

/// The surface: raised fill, a definite hairline, floating elevation plus a deeper shadow, and
/// corners of the inset plus a row's so the highlight sits concentric in it. Presses on its own
/// empty space stop here, so they don't reach the scrim under it.
pub fn surface<S: 'static>(k: &Kit, t: &Theme, key: &str, label: &str, w: f32) -> El {
    let e = col().key(key.to_owned()).role("menu").label(label.to_owned()).w(w).padding(INSET)
        .radius(INSET + ROW_R).fill(raised_fill(t, k.dark)).border(1.0, t.text.alpha(0.12))
        .shadow(8.0, 24.0, t.shadow).clip_rounded(INSET + ROW_R)
        .on_press(|_: &mut S| {});
    k.elevate(e, &k.elevation.floating)
}

/// The point of a popover on `side` of its trigger nearest the trigger, in unit coordinates:
/// where it grows from.
fn origin(side: Side, align: Align) -> Vec2 {
    let cross = match align { Align::Start => 0.0, Align::Center => 0.5, Align::End => 1.0 };
    match side {
        Side::Top => Vec2::new(cross, 1.0),
        Side::Bottom => Vec2::new(cross, 0.0),
        Side::Left => Vec2::new(1.0, cross),
        Side::Right => Vec2::new(0.0, cross),
    }
}

/// Puts `surface` on `side` of the element keyed `anchor`, `gap` away: grows from the trigger
/// (0.96 → 1, fading in, 0.12 s critically damped) and leaves at once.
pub fn place(surface: El, anchor: &str, side: Side, align: Align, gap: f32) -> El {
    let open = Transition::scale_anchor(0.96, origin(side, align)).combined(Transition::opacity());
    surface
        .transition(Transition::asymmetric(open, Transition::identity()).springs(SpringPair::new(Spring::new(0.12, 0.0), Spring::NONE)))
        .anchored_fit(anchor.to_owned(), side, align, gap)
        .anchored_round()
}

/// A window-sized layer under the popover (mount it just before): a press outside closes it.
pub fn scrim<S: 'static>(key: &str, close: impl Fn(&mut S, &mut Tx) + 'static) -> El {
    el().key(key.to_owned()).absolute(0.0, 0.0).w_full().h_full().focusable(false)
        .on_press(move |s: &mut S, tx: &mut Tx| { tx.instant(); close(s, tx); })
}

/// A commit that opens a popover: it plays its entrance, but colours (the trigger's pressed
/// fill) change at once.
pub fn opening(tx: &mut Tx) { tx.color_motion(Spring::NONE); }

/// A commit that closes one: gone in this frame.
pub fn closing(tx: &mut Tx) { tx.instant(); }

/// One action row: an optional lead (an icon or a small avatar), the label, lit when the
/// pointer or the keys chose it. `hover` hears the pointer coming in (`true`) and leaving.
#[allow(clippy::too_many_arguments)]
pub fn option<S: 'static>(
    t: &Theme,
    key: String,
    label: &str,
    lead: Option<El>,
    lit: bool,
    danger: Option<Color>,
    hover: impl Fn(&mut S, bool) + 'static,
    pick: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let ink = danger.unwrap_or(t.text);
    row().key(key).role("menuitem").label(label.to_owned()).w_full().h(ROW_H).px(8.0).gap(10.0).items_center()
        .radius(ROW_R).fill(if lit { t.control_track } else { Color::TRANSPARENT })
        .transition(Transition::none())
        .cursor(rune::Cursor::Pointer)
        // Not `on_hover`: its commit would animate the highlight's fill from row to row.
        .on_hover_change(move |s: &mut S, inside, tx: &mut Tx| { tx.instant(); hover(s, inside); })
        .on_press(pick)
        .children(lead)
        .child(text(label.to_owned()).font(LABEL).color(ink).grow(1.0).shrink().min_w(0.0).truncate())
}

/// A row's 16 pt glyph, muted (or in the row's danger ink).
pub fn glyph(g: &'static Icon, c: Color) -> El { icon(g, 16.0).color(c).a11y_hidden() }

/// A full-width hairline between groups, with the inset's room around it.
pub fn divider(t: &Theme) -> El {
    el().w_full().py(INSET).child(rune::hairline(t.separator).w_full())
}

/// What a key asks an open popover to do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Nav { Step(i64), Choose, Close, Leave }

/// ↑ ↓ move, Return or Space picks, Escape closes, Tab leaves.
pub fn nav(ev: &KeyEvent) -> Option<Nav> {
    let plain = !ev.mods.alt && !ev.mods.cmd && !ev.mods.shift;
    match &ev.key {
        Key::Down if plain => Some(Nav::Step(1)),
        Key::Up if plain => Some(Nav::Step(-1)),
        Key::Enter => Some(Nav::Choose),
        Key::Text(t) if t == " " => Some(Nav::Choose),
        Key::Escape => Some(Nav::Close),
        Key::Tab => Some(Nav::Leave),
        _ => None,
    }
}

/// The index `step` from `at` (from before the first, when none), wrapping around `len`.
pub fn cycle(len: usize, at: Option<usize>, step: i64) -> usize {
    match at {
        None if step < 0 => len - 1,
        None => 0,
        Some(i) => (i as i64 + step).rem_euclid(len as i64) as usize,
    }
}
