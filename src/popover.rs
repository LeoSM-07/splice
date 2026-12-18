//! The app's popover, built as OpenCode's Rune app builds every menu and picker
//! (`opencode-ui/src/popover`): one surface (raised fill, the kit's floating elevation, corners
//! concentric with a row's highlight), anchored to its trigger's key on a side, flipped and
//! kept inside the window (`anchored_fit`) at whole points (`anchored_round`); it grows out of
//! the trigger in 0.12 s with no bounce and is gone in the frame it closes. A window-sized
//! scrim under it closes it on a press outside; Escape closes it wherever focus is. A row's
//! highlight in the pointer's wake is its own hover fill — a paint-only track, so crossing rows
//! never rebuilds the menu — and the arrow keys light the row they chose; Return picks it; Tab
//! leaves.
//!
//! The host keeps which row the keys chose and the open-submenu path, and passes them in; this
//! module only draws and maps keys.

use rune::tok::{TextStyle, Theme};
use rune::{Align, Color, El, HasPopup, Icon, Key, KeyEvent, Shadow, Side, Spring, SpringPair, Transition, Tx, Vec2, col, el, icon, row, text};
use rune_kit_core::Kit;
use rune_kit_core::glyphs::{CHECK, CHEVRON_RIGHT};

/// From the surface's edge to a row's highlight, and the panel's padding above the first row and
/// below the last (opencode's `menu-v2`: 2 pt inset, 28 pt rows, 4 pt row corners, 6 pt surface
/// corners, 12 pt before the label and 6 pt after the row's end).
pub const INSET: f32 = 2.0;
pub const ROW_R: f32 = 4.0;
pub const ROW_H: f32 = 28.0;
/// The surface's corner radius (a row's is `SURFACE_R - INSET`, concentric).
pub const SURFACE_R: f32 = 6.0;
/// A row's leading and trailing padding, between its highlight and its icon/label.
pub const ROW_PX: f32 = 12.0;
pub const ROW_PR: f32 = 6.0;
/// A separator block's height: a 1 pt hairline with 4 pt above and below.
pub const SEP_H: f32 = 9.0;
/// The quiet count line at the top of a multi-selection menu ("4 items").
pub const HEADER_H: f32 = 24.0;
/// The gap between a row's icon, label and trailing mark; and the icon sizes.
pub const GAP: f32 = 8.0;
pub const GLYPH: f32 = 16.0;
/// The gap between an element anchor and its popover. The player toolbar popovers (subtitles,
/// settings and Watch Together) all use this same gap above their toolbar buttons.
pub const TOOLBAR_GAP: f32 = 6.0;
const CHECK_W: f32 = 16.0;
const CHEVRON_W: f32 = 16.0;
/// The widest a menu grows to fit its longest row before labels truncate.
const MAX_W: f32 = 360.0;
/// OpenCode's row type (`opencode-ui/src/style.rs:17`, `UI`): 13 pt Inter on a 16 pt line with
/// -0.04 tracking. Splice keeps its app-wide Regular (400) menu row weight (`agent/text-weights`
/// rule: menus are 400; OpenCode's variable Inter asks for 440); the size is OpenCode's 13 pt.
pub const LABEL: TextStyle = TextStyle::new(13.0, 400.0).lh(16.0).tracking(-0.04);

fn is_dark(t: &Theme) -> bool { t.bg.to_oklab()[0] < 0.5 }

/// OpenCode's `menu-v2` surface palette (`opencode-ui/src/palette.rs:514-536` resolving
/// `apps/desktop/assets/theme.json`): panel fill `background-bg-layer-01` (dark `grey-1000`
/// #242424, light `grey-100` #fafafa), text `text-text-base` (dark `grey-100` #fafafa, light
/// `grey-1100` #161616), hover `row_active` (dark `alpha-light-10`, light
/// `overlay-simple-overlay-hover` = `alpha-dark-4`) and separator `border-border-muted` (dark
/// `alpha-light-8`, light `alpha-dark-8`). Kept local to the menus so the rest of the app's
/// theme is free.
pub fn menu_bg(t: &Theme) -> Color { if is_dark(t) { Color::srgb(0x242424) } else { Color::srgb(0xfafafa) } }
pub fn menu_text(t: &Theme) -> Color { if is_dark(t) { Color::srgb(0xfafafa) } else { Color::srgb(0x161616) } }
pub fn hover_bg(t: &Theme) -> Color {
    if is_dark(t) { Color::srgba(0xffffff1a) } else { Color::srgba(0x0000000a) }
}
pub fn sep_color(t: &Theme) -> Color {
    if is_dark(t) { Color::srgba(0xffffff14) } else { Color::srgba(0x00000014) }
}

/// The menu surface's floating elevation, OpenCode's `--v2-elevation-floating` tokens
/// (`opencode-ui/src/palette.rs:590-611`, `elevation(&c, dark, 8.0)`): two soft dark drops (far
/// 8/16 lift and near 4/8 drop), a half-point ring and, in dark only, a half-point top highlight
/// at y = -0.5. Colors are the exact theme tokens: dark `alpha-dark-30`, `alpha-light-16`,
/// `alpha-light-6`; light `alpha-dark-4`, `alpha-dark-8`, `alpha-dark-12`. No full border: the
/// ring is sub-pixel and reads as a faint top edge, sides barely there, and the drops drawing
/// after it dim the sides and bottom further, as in OpenCode.
pub fn menu_elevation(t: &Theme) -> [Shadow; 4] {
    let drop = |y: f32, blur: f32, color: Color| Shadow { y, blur, color, ..Shadow::default() };
    if is_dark(t) {
        [
            drop(8.0, 16.0, Color::srgba(0x0000004d)),
            drop(4.0, 8.0, Color::srgba(0x0000004d)),
            Shadow { spread: 0.5, color: Color::srgba(0xffffff29), ..Shadow::default() },
            Shadow { y: -0.5, color: Color::srgba(0xffffff0f), ..Shadow::default() },
        ]
    } else {
        [
            drop(8.0, 16.0, Color::srgba(0x0000000a)),
            drop(4.0, 8.0, Color::srgba(0x00000014)),
            Shadow { spread: 0.5, color: Color::srgba(0x0000001f), ..Shadow::default() },
            Shadow::default(),
        ]
    }
}

/// The surface: OpenCode's #242424 panel with its floating elevation and 6 pt corners. No self
/// clip: Rune clips outer shadows to `clip_rounded`, so the rounded fill stays unclipped (its
/// rows are inset and need no clip). Rows carry their own inset (`line`), so the separators can
/// run the full width. Presses on its own empty space stop here, so they don't reach the scrim.
pub fn surface<S: 'static>(k: &Kit, t: &Theme, key: &str, label: &str, w: f32) -> El {
    let e = col().key(key.to_owned()).role("menu").label(label.to_owned()).w(w).pt(INSET).pb(INSET)
        .radius(SURFACE_R).fill(menu_bg(t))
        .on_press(|_: &mut S| {});
    k.elevate(e, &menu_elevation(t))
}

/// The width a menu panel needs for its longest row, at least `min` and at most a sensible cap:
/// icon, label, check/chevron and the row's padding and surface inset, rounded up so subpixel
/// advances never trigger a needless truncation.
pub fn fit_width(rows: &[Item], min: f32) -> f32 {
    let w = rows.iter().map(|item| {
        let mut row = 2.0 * INSET + ROW_PX + ROW_PR;
        if item.glyph.is_some() { row += GLYPH + GAP; }
        row += rune::text::measure(&item.label, &[], LABEL, None).0;
        if item.checked { row += GAP + CHECK_W; }
        if !item.submenu.is_empty() { row += GAP + CHEVRON_W; }
        row
    }).fold(min, f32::max);
    (w + 4.0).ceil().min(MAX_W)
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
/// It carries no transition, so it is gone the frame its popover closes however that commit runs
/// (`Transition::none`, not the default 0.24 s fade a bare scrim would leave over the page).
pub fn scrim<S: 'static>(key: &str, close: impl Fn(&mut S, &mut Tx) + 'static) -> El {
    el().key(key.to_owned()).role("presentation").absolute(0.0, 0.0).w_full().h_full().focusable(false)
        .transition(Transition::none())
        // A press on the scrim dismisses; it is not a control of its own (no unnamed button in
        // the accessibility tree, no web-focus Tab stop).
        .on_background_press(move |s: &mut S, tx: &mut Tx| { tx.instant(); close(s, tx); })
}

/// A commit that opens a popover: it plays its entrance, but colours (the trigger's pressed
/// fill) change at once.
pub fn opening(tx: &mut Tx) { tx.color_motion(Spring::NONE); }

/// A commit that closes one: gone in this frame. A pick that edits the page behind the menu asks
/// for [`Tx::animated`] *after* this (the menu's surface carries no transition, so it still goes
/// in that frame while the page moves on its springs).
pub fn closing(tx: &mut Tx) { tx.instant(); }

/// One action row: an optional lead (an icon or a small avatar), the label, lit when the keys or
/// an open submenu chose it. The pointer's highlight is the row's own hover track (see [`line`]).
pub fn option<S: 'static>(
    t: &Theme,
    key: String,
    label: &str,
    lead: Option<El>,
    lit: bool,
    danger: Option<Color>,
    pick: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let mut row = Line::new(label);
    if let Some(lead) = lead { row = row.lead(lead); }
    line(t, key, row, lit, danger, pick)
}

/// A row's glyph, muted (or in the row's danger ink).
pub fn glyph(g: &'static Icon, c: Color) -> El { icon(g, GLYPH).color(c).a11y_hidden() }

/// What a generic menu row shows beside its label: a leading glyph, a check mark when it's the
/// current choice, and a chevron when it opens a submenu.
pub struct Line<'a> {
    pub label: &'a str,
    pub lead: Option<El>,
    pub checked: bool,
    pub submenu: bool,
    /// Quiet trailing text (a status such as "Paused") in the secondary text colour.
    pub trailing: Option<String>,
    /// The curve the pointer's highlight moves on. `None` keeps the framework's default: it
    /// lights at once and fades out over 0.1 s (Reduce Motion's cut).
    pub hover_spring: Option<Spring>,
}

impl<'a> Line<'a> {
    pub fn new(label: &'a str) -> Self {
        Line { label, lead: None, checked: false, submenu: false, trailing: None, hover_spring: None }
    }
    pub fn lead(mut self, lead: El) -> Self { self.lead = Some(lead); self }
    pub fn trailing(mut self, text: impl Into<String>) -> Self { self.trailing = Some(text.into()); self }
    pub fn checked(mut self, on: bool) -> Self { self.checked = on; self }
    pub fn submenu(mut self, on: bool) -> Self { self.submenu = on; self }
    pub fn hover_spring(mut self, spring: Spring) -> Self { self.hover_spring = Some(spring); self }
}

/// One action row with the generic menu's decorations, picked on a press.
///
/// The pointer's highlight is the row's own hover fill, a paint-only track: moving over rows
/// moves paint, never a view commit, so a menu answers the pointer without rebuilding itself.
/// `lit` is the row the keys chose (or the parent of an open submenu); the two fills are the same
/// colour, so whichever is showing reads as one highlight.
pub fn line<S: 'static>(
    t: &Theme,
    key: String,
    line: Line,
    lit: bool,
    danger: Option<Color>,
    pick: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let ink = danger.unwrap_or(menu_text(t));
    // Inset from the panel edge (`mx`) so the highlight's rounding sits inside the surface's;
    // the row stretches to the remaining width in the menu's column.
    let mut r = row().key(key).role("menuitem").label(line.label.to_owned()).h(ROW_H).mx(INSET).pl(ROW_PX).pr(ROW_PR).gap(GAP).items_center()
        .radius(ROW_R).fill(if lit { hover_bg(t) } else { Color::TRANSPARENT })
        .hover_fill(hover_bg(t))
        .transition(Transition::none())
        .cursor(rune::Cursor::Pointer)
        .on_press(pick)
        .children(line.lead)
        .child(text(line.label.to_owned()).font(LABEL).color(ink).grow(1.0).shrink().min_w(0.0).truncate());
    if let Some(trail) = &line.trailing {
        r = r.child(text(trail.clone()).font(TextStyle::new(12.0, 400.0)).color(t.text_secondary));
    }
    if let Some(spring) = line.hover_spring { r = r.hover_motion(spring, spring); }
    if line.checked { r = r.checked(true).child(icon(&CHECK, CHECK_W).color(if lit { t.text } else { t.text_secondary }).a11y_hidden()); }
    if line.submenu { r = r.has_popup(HasPopup::Menu).child(icon(&CHEVRON_RIGHT, CHEVRON_W).color(t.text_secondary).a11y_hidden()); }
    r
}

/// A non-interactive context-menu-style row (same metrics as [`line`], no hover/press): used
/// for quiet information rows such as a watch-party participant.
pub fn static_line(t: &Theme, key: String, line: Line) -> El {
    let mut r = row().key(key).role("listitem").label(line.label.to_owned()).h(ROW_H).mx(INSET).pl(ROW_PX).pr(ROW_PR).gap(GAP).items_center()
        .radius(ROW_R).fill(Color::TRANSPARENT).transition(Transition::none())
        .children(line.lead)
        .child(text(line.label.to_owned()).font(LABEL).color(menu_text(t)).grow(1.0).shrink().min_w(0.0).truncate());
    if let Some(trail) = &line.trailing {
        r = r.child(text(trail.clone()).font(TextStyle::new(12.0, 400.0)).color(t.text_secondary));
    }
    r
}

/// A clickable menu row with custom content (two-line watch party rows, avatar stacks): the
/// same height, insets, padding, radius and hover fill as [`line`].
pub fn custom_row<S: 'static>(
    t: &Theme,
    key: String,
    label: String,
    content: El,
    height: f32,
    pick: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    row().key(key).role("menuitem").label(label).h(height).mx(INSET).pl(ROW_PX).pr(ROW_PR).gap(GAP).items_center()
        .radius(ROW_R).fill(Color::TRANSPARENT).hover_fill(hover_bg(t)).transition(Transition::none())
        .cursor(rune::Cursor::Pointer).on_press(pick)
        .child(content.grow(1.0).shrink().min_w(0.0))
}

// ── A generic menu model ──────────────────────────────────────────────────────────────
//
// Card menus, the downloads controls and the player's subtitle/settings menus share one model:
// rows of ids and labels (optionally with a glyph, a check mark, a submenu, or danger ink) and
// where the root opens. `crate::menu` draws it with the helpers above and maps its keys.

/// A row in a generic menu.
#[derive(Clone)]
pub struct Item {
    pub id: String,
    pub label: String,
    pub glyph: Option<&'static Icon>,
    pub checked: bool,
    pub danger: bool,
    /// The glyph's own ink, over the row's text colour (a favourited heart's red).
    pub tint: Option<Color>,
    /// Rows with a different `group` than the one before get a hairline between them.
    pub group: usize,
    pub submenu: Vec<Item>,
}

impl Item {
    pub fn new(id: impl Into<String>, label: impl Into<String>) -> Self {
        Item { id: id.into(), label: label.into(), glyph: None, checked: false, danger: false, tint: None, group: 0, submenu: Vec::new() }
    }
    pub fn glyph(mut self, g: &'static Icon) -> Self { self.glyph = Some(g); self }
    pub fn tint(mut self, c: Color) -> Self { self.tint = Some(c); self }
    pub fn checked(mut self, on: bool) -> Self { self.checked = on; self }
    pub fn danger(mut self) -> Self { self.danger = true; self }
    pub fn group(mut self, group: usize) -> Self { self.group = group; self }
    pub fn submenu(mut self, rows: Vec<Item>) -> Self { self.submenu = rows; self }
}

/// Where a menu's root panel opens: at a pointer point, or on a side of an element's key (so
/// the window keeps it on screen).
#[derive(Clone)]
pub enum Anchor {
    Point(Vec2),
    Element { key: String, side: Side, align: Align },
}

/// One open menu: its root rows, where it opened, the open submenu chain and the lit row of the
/// deepest panel.
#[derive(Clone)]
pub struct Menu {
    pub label: String,
    pub width: f32,
    pub anchor: Anchor,
    pub rows: Vec<Item>,
    /// A quiet, non-interactive count line above the root rows (multi-selection menus).
    pub header: Option<String>,
    /// The row chosen at each level that opened the next panel.
    pub path: Vec<usize>,
    pub lit: Option<usize>,
    /// Whether the menu plays its popup entrance. Right-click context menus open instantly;
    /// picker-style popovers (the palette, a search field) keep the spring.
    pub animate: bool,
}

impl Menu {
    pub fn new(label: impl Into<String>, width: f32, anchor: Anchor, rows: Vec<Item>) -> Self {
        Menu { label: label.into(), width, anchor, rows, header: None, path: Vec::new(), lit: None, animate: true }
    }
    /// Open fully formed, with no entrance motion (context menus).
    pub fn instant(mut self) -> Self { self.animate = false; self }
    /// Add the quiet count line above the root rows.
    pub fn header(mut self, text: impl Into<String>) -> Self { self.header = Some(text.into()); self }
}

/// A full-width single-device-pixel hairline between groups, with 4 pt of room above and below.
/// Matches OpenCode's `menu-v2` separator (`opencode-ui/src/popup/view.rs`: `rune::hairline`
/// in `border-border-muted`, the menu's 1 pt rule box) now that menus composite in sRGB like
/// OpenCode: the translucent 8% token resolves to the authored hairline instead of being
/// amplified by linear-light blending.
pub fn divider(t: &Theme) -> El {
    el().w_full().py(4.0).child(rune::hairline(sep_color(t)).w_full())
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
