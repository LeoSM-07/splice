//! The whole UI, laid out as Anomaly's Rune apps (Crypt) lay theirs out: the titlebar carries
//! the window's context on the left, a centred segmented control for the pages and the
//! account menu on the right; the page sits in an inset panel; a floating "Search or jump to"
//! bar at the foot opens the ⌘K palette. Colours come from Rune's light/dark `tok::theme` and
//! rune-kit's `Kit`, de-tinted and stepped to OpenCode's neutral greys (see `theme`). Pages, the
//! detail page, the palette and the player come and go on short critically damped springs (no
//! bounce).

use crate::api::{Episode, Info, Item, Person};
use crate::icons;
use crate::popover;
use crate::{Detail, Grid, Load, Screen, State, Tab};
use rune::tok::{self, TextStyle, Theme};
use rune::{Align, Anim, AnimExt, AutoComplete, Color, Cx, Curve, Easing, El, HasPopup, Icon, IntersectionSpec, PixelsWrap, ScrollSpec, Side, Span, Spring, SpringPair, SurfaceFit, Transition, Tx, col, el, icon, memo, row, text, text_input};
use rune_kit_core::{IconButton, Kit, Palette, ScrollBar, ScrollBarStyle, SegmentedControl};
use std::collections::HashMap;

pub(crate) const BODY: TextStyle = TextStyle::new(14.0, 400.0);
pub(crate) const SMALL: TextStyle = TextStyle::new(12.5, 400.0);
pub(crate) const STRONG: TextStyle = TextStyle::new(14.0, 600.0);
/// Button labels: the one place medium (500) is used, matching the kit's own buttons.
pub(crate) const BUTTON: TextStyle = TextStyle::new(14.0, 500.0);
pub(crate) const H1: TextStyle = TextStyle::new(26.0, 700.0);
/// A page's title (Movies, Shows, Downloads, a Settings section): H1 scaled down a quarter.
pub(crate) const PAGE_TITLE: TextStyle = TextStyle::new(19.5, 700.0);
pub(crate) const H2: TextStyle = TextStyle::new(18.0, 600.0);
const HERO: TextStyle = TextStyle::new(38.0, 700.0);

pub const BAR_H: f32 = 52.0;
/// The titlebar's Back control. The detail page and Settings share this key: only one of them is
/// mounted at a time, and the same key keeps the same hit target and focus return.
pub(crate) const TITLEBAR_BACK: &str = "titlebar/back";
/// The expanded titlebar search field's width, and its collapsed single-icon width.
const SEARCH_FIELD_W: f32 = 176.0;
const SEARCH_ICON_W: f32 = 28.0;
/// Extra room the expanded field must win back before a collapsed field expands again. Keeps a
/// window dragged across the boundary from flickering between the field and the icon.
const NAV_SEARCH_HYSTERESIS: f32 = 16.0;

/// The titlebar nav/search layout measured from the last laid-out frame. The search field
/// collapses to its icon when the centred pages control would overlap the expanded field, using
/// the real rects of the pages control, the search box, the account button and the window's
/// traffic lights/caption buttons (which the titlebar row pads around) rather than a fixed
/// window width. Re-expanding needs `NAV_SEARCH_HYSTERESIS` points of extra clearance.
#[derive(Default)]
pub struct NavLayout {
    tabs: Option<[f32; 4]>,
    field: Option<[f32; 4]>,
    account: Option<[f32; 4]>,
    pub collapsed: bool,
    /// The titlebar Back button's width, once it has been laid out (it never changes).
    back_w: Option<f32>,
}

impl NavLayout {
    fn refresh(&mut self, tx: &mut Tx) {
        let (Some(tabs), Some(field), Some(account)) = (self.tabs, self.field, self.account) else { return; };
        // The profile button sits immediately right of the search field, separated by the row's
        // measured gap; the expanded field's right edge is anchored there whatever its current
        // width, so compare its hypothetical 176 pt left edge with the pages control's right edge.
        let gap = (account[0] - (field[0] + field[2])).max(0.0);
        let expanded_left = account[0] - gap - SEARCH_FIELD_W;
        let clearance = expanded_left - (tabs[0] + tabs[2]);
        let next = if self.collapsed { clearance < NAV_SEARCH_HYSTERESIS } else { clearance <= 0.0 };
        if next != self.collapsed {
            self.collapsed = next;
            tx.animated();
        }
    }
}
/// The inset panel's margin from the window and its corners.
pub(crate) const INSET: f32 = 8.0;
const PANEL_R: f32 = 12.0;
pub(crate) const PAD: f32 = 24.0;
const POSTER_W: f32 = 150.0;
const GAP: f32 = 20.0;

/// Fast, no bounce: enters in 0.22 s, leaves a little quicker.
pub(crate) fn springs() -> SpringPair { SpringPair::new(Spring::new(0.22, 0.0), Spring::new(0.17, 0.0)) }
/// The spring cards and rows take when they change place (a card moving between Home rows, a row
/// reflowing as cards come and go, a progress bar filling a little further): fast, no bounce.
const MOVE: Spring = Spring::new(0.22, 0.0);
/// The poster's flight into (and out of) a detail page: a little slower than the sheet's own
/// crossfade, so the picture is seen to travel rather than snap into place.
const FLY: Spring = Spring::new(0.3, 0.0);
pub(crate) fn fly_spring() -> Spring { FLY }
/// A page enters by lifting a few points and fading. Deliberately scale-free: a scale needs an
/// anchor, and when a keyed page is replaced that anchor can belong to the element that just
/// left — it then appears to grow out of that element's corner instead of its own centre.
fn page_transition(ui: &Ui) -> Transition {
    if ui.reduced { Transition::opacity().springs(springs()) }
    else { Transition::opacity().combined(Transition::offset(0.0, 6.0)).springs(springs()) }
}
/// The detail sheet enters as a plain crossfade. It used to lift in from the right, but its big
/// hero image is then carried by that transform while its blurs and backdrops fade in underneath
/// it; a crossfade keeps the hero perfectly still (the page's no-movement-while-loading rule).
pub(crate) fn sheet_transition() -> Transition { Transition::opacity().springs(springs()) }
/// The entrance for in-app popups: a crossfade and a small scale, on the shared spring.
pub(crate) fn pop_transition(ui: &Ui) -> Transition {
    if ui.reduced { Transition::opacity().springs(springs()) }
    else { Transition::opacity().combined(Transition::scale(0.98)).springs(springs()) }
}
/// Layout springs jump when the system asks to reduce motion.
fn move_spring(ui: &Ui) -> Spring { if ui.reduced { Spring::NONE } else { MOVE } }

/// Rune's `tok::theme` is a blue-grey (chroma 0.004–0.008). Keep every lightness and alpha but
/// drop the chroma, so the app reads as the neutral gray of the OpenCode / Crypt theme instead.
/// Accents are made separately with `tok::accent`, so progress and watched marks keep their hue.
fn neutral(c: Color) -> Color {
    let [l, _, _, a] = c.to_oklab();
    Color::from_oklab([l, 0.0, 0.0, a])
}

pub(crate) fn theme(dark: bool) -> Theme {
    let t = tok::theme(dark);
    // OpenCode's two-step greys: an almost-black root (window, titlebar band and, through
    // `layer_01`/`bg_deep`, the season control's recessed track) under a lifted content surface
    // (the inset panel and cards). Light mode is the same pair flipped in lightness.
    let (bg, card) = if dark {
        (Color::srgb(0x080808), Color::srgb(0x161616))
    } else {
        (Color::srgb(0xebebeb), Color::srgb(0xf5f5f5))
    };
    Theme {
        bg, card, card_border: neutral(t.card_border),
        text: neutral(t.text), text_secondary: neutral(t.text_secondary),
        separator: neutral(t.separator), control_track: neutral(t.control_track),
        control_off: neutral(t.control_off),
        // The segmented control's selected pill: an explicit opaque OpenCode grey step
        // (#242424), clearly above the #161616 card fill.
        indicator: if dark { Color::srgb(0x242424) } else { Color::srgb(0xf5f5f5) },
        knob: neutral(t.knob), hover: neutral(t.hover), press: neutral(t.press),
        // These are already achromatic; just carry them over.
        shadow: t.shadow, shadow_soft: t.shadow_soft, edge: t.edge, knob_shadow: t.knob_shadow,
    }
}

/// `Kit::neutral` is built from the same tinted `tok::theme`, so point its greys at the neutral
/// theme above as well. Accent, focus, danger and the state colours stay exactly as the kit set
/// them; only the backgrounds, inks and borders are de-tinted.
pub(crate) fn kit(dark: bool, t: &Theme) -> Kit {
    let mut k = Kit::neutral(dark);
    let Palette { page, bg_base, bg_deep, layer_01, layer_02, layer_03, layer_04,
        bg_inverse, bg_contrast, bg_button_neutral, bg_icon_button_contrast,
        text_base, text_muted, text_faint, text_inverse, text_contrast,
        icon_base, icon_muted, icon_faint, icon_inverse, icon_contrast,
        border_muted, border_base, border_strong, hover, pressed,
        surface_base, surface_weak, surface_hover, surface_raised, surface_raised_base,
        surface_raised_hover, surface_float, surface_disabled, border_weak, border_hover,
        text_strong, text_weak, text_invert_strong, icon_weaker,
        std_border, std_icon, std_icon_invert, std_icon_strong, std_text, .. } = &mut k.c;
    *page = t.bg;
    // The kit's segmented indicator paints `bg_base`; use the dedicated pill token rather than
    // the content card so the selected segment reads clearly on the titlebar and recessed tracks.
    *bg_base = t.indicator;
    *bg_deep = t.bg;
    *layer_01 = t.bg;
    *layer_02 = t.control_track;
    *layer_03 = t.control_off;
    *layer_04 = t.indicator;
    *bg_inverse = t.text;
    *bg_contrast = t.text;
    *bg_button_neutral = t.card;
    *bg_icon_button_contrast = t.text;
    *text_base = t.text;
    *text_muted = t.text_secondary;
    // Faint text still clears WCAG AA (4.5:1) on every dark card; 0.8 over #242424 was 4.49.
    *text_faint = t.text_secondary.alpha(0.85);
    *text_inverse = t.card;
    *text_contrast = t.card;
    *icon_base = t.text;
    *icon_muted = t.text_secondary;
    *icon_faint = t.text_secondary.alpha(0.75);
    *icon_inverse = t.card;
    *icon_contrast = t.card;
    *border_muted = t.separator;
    *border_base = t.card_border;
    *border_strong = t.separator;
    *hover = t.hover;
    *pressed = t.press;
    *surface_base = t.control_track;
    *surface_weak = t.control_track;
    *surface_hover = t.hover;
    *surface_raised = t.card;
    *surface_raised_base = t.card;
    *surface_raised_hover = t.hover;
    *surface_float = t.text;
    *surface_disabled = t.control_track;
    *border_weak = t.separator;
    *border_hover = t.card_border;
    *text_strong = t.text;
    *text_weak = t.text_secondary;
    *text_invert_strong = t.card;
    *icon_weaker = t.text_secondary;
    *std_border = t.card_border;
    *std_icon = t.text_secondary;
    *std_icon_invert = t.card;
    *std_icon_strong = t.text;
    *std_text = t.text;
    k
}

/// The width of the default keyboard focus ring and of the inset rings drawn inside clipped
/// controls and scroll viewports. The default ring sits just outside the control's box; inside
/// a scroll/clip container that clips the ring at the edges, the same width and focus colour
/// are drawn flush inside the control instead, so the full outline stays visible.
pub(crate) const FOCUS_RING_W: f32 = 3.0;

/// Inset focus rings for controls that live flush against a scroll viewport or clip edge.
pub(crate) trait FocusInset {
    /// Draw this control's keyboard-only focus ring flush inside its border box, in the window's
    /// focus colour (the same width and colour as Rune's default ring), so a scroll viewport or
    /// rounded card clip cannot cut its sides off.
    fn focus_inset(self, ui: &Ui) -> Self;
}

impl FocusInset for El {
    fn focus_inset(self, ui: &Ui) -> Self {
        inset_focus_ring(self, ui.focus)
    }
}

/// [`FocusInset::focus_inset`] with the focus colour already at hand (for closures that cannot
/// borrow `Ui` past the frame, such as virtual-row builders).
pub(crate) fn inset_focus_ring(el: El, focus: Color) -> El {
    el.focus_ring(FOCUS_RING_W, -FOCUS_RING_W, focus)
}

/// The theme plus what the view needs from the window.
#[derive(Clone)]
pub(crate) struct Ui {
    pub t: Theme,
    pub k: Kit,
    pub dark: bool,
    pub w: f32,
    pub h: f32,
    pub reduced: bool,
    /// The window's keyboard focus-ring colour (`Cx::focus_color`).
    pub focus: Color,
}

impl Ui {
    pub fn danger(&self) -> Color { if self.dark { Color::srgb(0xff6b6b) } else { Color::srgb(0xd92d20) } }
    pub fn accent(&self) -> Color { tok::accent(0, self.dark) }
    /// A soft top-lit rim for the app's inset content panels: a faint highlight along the top
    /// edge that fades down the sides into the panel fill, so the bottom edge nearly vanishes.
    pub fn panel_rim(&self, e: El) -> El {
        let top = if self.dark { Color::srgb(0x2f2f2f) } else { Color::srgb(0xffffff) };
        e.border_gradient(1.0, top, self.t.card)
    }
}

/// The gold of a rating star (#F2B01D), the same ink in both themes.
pub(crate) fn gold() -> Color { Color::srgb(0xF2B01D) }
/// The warm, slightly desaturated red of a filled favourite heart (#E5484D): the gold's
/// counterpart, readable on the player's dark controls and in the light theme's menus.
pub(crate) fn heart_red() -> Color { Color::srgb(0xE5484D) }
/// The green of a fresh connection (#6AD586): the back-online glyph's ink, beside the gold.
pub(crate) fn online_green() -> Color { Color::srgb(0x6AD586) }

pub fn view(s: &State, cx: &mut Cx<State>) -> El {
    #[cfg(not(any(target_arch = "wasm32", target_os = "ios")))]
    crate::mpv::set_display_headroom(cx.edr_headroom());
    crate::images::begin_view();
    // Keyboard conventions across the piece: Return activates the focused control as Space does,
    // Tab moves into popovers with `focus_return`, Option-Tab always walks every control on
    // macOS, and Tab into a scrolled view starts at its first visible stop. On the web edition
    // focus behaves like a page's: pressable controls are Tab stops and take focus on click.
    cx.press_on_return();
    cx.focus_into_popovers();
    cx.tab_into_view();
    #[cfg(target_os = "macos")]
    cx.option_tab();
    #[cfg(target_arch = "wasm32")]
    cx.web_focus();
    // `APPEARANCE` forces dark for now (see `main::forced_dark`); everything below still has
    // both palettes, so returning `None` here restores system matching.
    let dark = crate::forced_dark().unwrap_or_else(|| cx.system_dark());
    let full_screen = cx.is_full_screen();
    s.sync_full_screen(full_screen);
    let (w, h) = cx.window_size();
    crate::images::set_viewport(w, h);
    if crate::set_scale(cx.env().scale) { s.scale_changed(); }
    let reduced = cx.is_reduced_motion();
    let t = theme(dark);
    let ui = Ui { k: kit(dark, &t), t, dark, w, h, reduced, focus: cx.focus_color() };
    let lead = cx.chrome_insets().leading;
    // How much room the titlebar's title has before the centred pages control. Measured from
    // last frame's layout (the control and the title both exist then), so it follows the window
    // width and the back chevron coming or going; the first frame uses a conservative estimate.
    //
    // The title's own left edge is the titlebar row's padding, plus the Back button and the
    // row's gap while it shows. Reading the title's rect instead made every open and Back re-run
    // the whole view inside its commit (the chevron moves the title, so the read moved), so it's
    // computed; only the Back button's width is learned from layout, once, the first time it shows.
    let back_shown = s.screen == Screen::Settings || s.has_overlay();
    let title_pad = 16f32.max(lead + 10.0);
    let title_x = match (back_shown, s.nav_layout.back_w) {
        (false, _) => Some(title_pad),
        (true, Some(back_w)) => Some(title_pad + back_w + 10.0),
        (true, None) => cx.layout("titlebar/title").map(|r| r[0]),
    };
    let title_room = match (cx.layout("titlebar/tabs"), title_x) {
        (Some(tabs), Some(title_x)) => (tabs[0] - title_x - 16.0).max(48.0),
        _ => (w / 2.0 - 220.0).max(80.0),
    };
    let page = match s.screen {
        Screen::Server | Screen::Login => setup(s, &ui),
        // Settings lives under the main shell's titlebar: the back button and the two-line
        // title animate in exactly as they do for a detail page.
        Screen::Main | Screen::Settings => main(s, &ui, lead, title_room),
        Screen::Profiles => crate::profiles::who(s, &ui),
        // Only the iOS shell has this screen; `view` is compiled there too but never mounted.
        #[cfg(target_os = "ios")]
        Screen::Servers => el(),
    };
    // The player covers the window; what's under it stays mounted (scroll positions survive).
    let player_visible = s.player_visible();
    let mut root = el().w_full().h_full().fill(ui.t.bg).child(if player_visible { page.inert() } else { page });
    #[cfg(not(target_os = "ios"))]
    if let Some(p) = &s.playing
        && player_visible
    {
        root = root.child(crate::player_view::player(s, p, lead, full_screen, &ui).transition(pop_transition(&ui)));
    }
    // Picture in Picture's ⌘K palette over the player (only the PiP command is offered
    // there), drawn above the player like the palette is above the page on the other screens.
    #[cfg(not(target_os = "ios"))]
    if s.palette.is_some() && player_visible && crate::pip::supported() {
        root = root.child(palette(s, &ui));
    }
    // Developer Tools: the performance HUD (top-right corner, pointer-transparent except its
    // reset control). Mounted only while its session toggle is on.
    if let Some(hud) = crate::perf_hud::layer(s, &ui) { root = root.child(hud); }
    let mut layer = Vec::new();
    // The library filter bar's popover (scrim + anchored panel), built on the shared popover
    // surface like the menus below it.
    layer.extend(crate::filters::overlay(s, &ui));
    // The Downloads page's Smart Downloads settings popover.
    #[cfg(not(any(target_arch = "wasm32", target_os = "ios")))]
    crate::smart_downloads::overlay(s, &ui, &mut layer);
    // Every context menu (cards, downloads, the player's) is one in-app popover, not a native
    // one: its scrim and surface sit above the page, below any confirmation it asks for.
    crate::menu::render(s, &ui, &mut layer);
    // The Labs subtitle-search sub-panel nests beside the player's Subtitles submenu.
    #[cfg(not(target_os = "ios"))]
    layer.extend(crate::subtitle_search::overlay(s, &ui));
    // The server picker on "Who's watching?" (the Servers page itself is a screen, not a layer).
    layer.extend(crate::servers::menu(s, &ui));
    #[cfg(not(any(target_arch = "wasm32", target_os = "ios")))]
    crate::downloads_view::confirm(s, &ui, &mut layer);
    // Travel mode's plan dialog (only ever open when the Smart Downloads lab is on).
    #[cfg(not(any(target_arch = "wasm32", target_os = "ios")))]
    if crate::labs::enabled(s, crate::labs::Lab::SmartDownloads) {
        crate::smart_downloads::dialog(s, &ui, &mut layer);
    }
    crate::card_menu::confirm(s, &ui, &mut layer);
    // Selection-owned dialogs: bulk/admin delete confirmation, edit metadata, identify, add-to.
    crate::selection::dialogs(s, &ui, &mut layer);
    // The About pane's third-party notices dialog sits over the page, below What's New.
    crate::settings::dialog(s, &ui, &mut layer);
    // The "What's new" sheet is the last layer: it opens by itself after an update, and nothing
    // should draw over it.
    crate::changelog::dialog(s, &ui, &mut layer);
    for e in layer { root = root.child(e); }
    root
}

/// A label with an optional leading glyph, in `c`.
pub(crate) fn labelled(glyph: Option<&'static Icon>, label: &str, font: TextStyle, c: Color) -> El {
    let mut r = row().gap(7.0).items_center();
    if let Some(g) = glyph { r = r.child(icon(g, 14.0).color(c).a11y_hidden()); }
    r.child(text(label).font(font).color(c))
}

/// The titlebar's Back: the same control the detail page uses, so Settings leaves exactly the
/// way a detail page does (same place, same hit target, same ⌘[ / Esc help).
pub(crate) fn titlebar_back(ui: &Ui, on: impl Fn(&mut State, &mut Tx) + 'static) -> El {
    let enter = if ui.reduced { Transition::opacity().springs(springs()) }
        else { Transition::opacity().combined(Transition::offset(-6.0, 0.0)).springs(springs()) };
    IconButton::new(&icons::CHEVRON_LEFT).label("Back").help("Back (⌘[)")
        .on_press(on).build(&ui.k).key(TITLEBAR_BACK)
        .transition(enter)
        // `view` places the titlebar title from this width (see `title_room`). Learning it changes
        // nothing on screen: until then `view` reads the title's own rect.
        .on_layout_tx(|s: &mut State, r: [f32; 4], tx: &mut Tx| {
            if s.nav_layout.back_w != Some(r[2]) { s.nav_layout.back_w = Some(r[2]); }
            tx.live_only();
        })
}

fn button(ui: &Ui, key: &str, label: &str, primary: bool) -> El { button_icon(ui, key, None, label, primary) }

pub(crate) fn button_icon(ui: &Ui, key: &str, glyph: Option<&'static Icon>, label: &str, primary: bool) -> El {
    button_icon_tinted(ui, key, glyph, label, primary, None)
}

/// `button_icon` with the glyph in `glyph_color` (defaults to the label's ink), for toggled
/// buttons that mark their on state with a subtly accented icon.
pub(crate) fn button_icon_tinted(ui: &Ui, key: &str, glyph: Option<&'static Icon>, label: &str, primary: bool, glyph_color: Option<Color>) -> El {
    let t = &ui.t;
    let ink = if primary { t.bg } else { t.text };
    let mut words = row().gap(7.0).items_center();
    if let Some(g) = glyph {
        words = words.child(icon(g, 14.0).color(glyph_color.unwrap_or(ink)).a11y_hidden());
    }
    words = words.child(text(label).font(BUTTON).color(ink));
    el().key(key).role("button").label(label).focusable(true).h(38.0).px(18.0).center().radius(8.0)
        .fill(if primary { t.text } else { t.control_off })
        .hover_fill(if primary { t.text.alpha(0.85) } else { t.control_track })
        .cursor(rune::Cursor::Pointer)
        .child(words)
}

fn chip(ui: &Ui, key: String, label: &str, on: bool) -> El {
    let t = &ui.t;
    el().key(key).role("tab").label(label).checked(on).focusable(true)
        .h(28.0).px(12.0).center().radius(14.0)
        .fill(if on { t.text } else { t.control_off })
        .child(text(label).font(SMALL).color(if on { t.bg } else { t.text }))
}

/// The season picker's chip: a tab button, not a segmented control. The picked one is a solid
/// accent pill; the others are outlined, so the row reads clearly against the panel behind it.
fn input(ui: &Ui, key: &str, edit: &rune::TextEdit, placeholder: &str) -> El {
    text_input(edit, BODY).key(key).label(placeholder).placeholder(placeholder, ui.t.text_secondary).color(ui.t.text)
        .single_line().w_full().h(40.0).px(12.0).align_y(rune::Align::Center).radius(8.0).fill(ui.t.control_off)
}

/// A picture from `images` once decoded, else `fallback` centred on a placeholder.
/// The BlurHash `hash` as a small decoded picture, made once per hash and size and kept: it's
/// drawn the first frame a card shows, before (or without) the network. The size matters: a
/// square blur stretched to fill a wide hero crops to a thin band and appears to zoom out when
/// the real (wide) backdrop fades in, so the hero decodes at the hero's own aspect instead.
fn blur_sized(s: &State, hash: Option<&String>, w: u32, h: u32) -> Option<rune::Image> {
    thread_local! { static DECODED: std::cell::RefCell<HashMap<String, rune::Image>> = Default::default(); }
    let hash = hash?;
    let key = format!("{hash}:{w}x{h}");
    DECODED.with(|m| {
        if let Some(img) = m.borrow().get(&key) { return Some(img.clone()); }
        let rgba = blurhash::decode(hash, w, h, 1.0).ok()?;
        let img = s.decoder()?.rgba(w, h, rgba);
        if m.borrow().len() > 4000 { m.borrow_mut().clear(); }
        m.borrow_mut().insert(key, img.clone());
        Some(img)
    })
}

/// A square BlurHash for cards, posters and stills.
pub(crate) fn blur(s: &State, hash: Option<&String>) -> Option<rune::Image> { blur_sized(s, hash, 24, 24) }

/// A Jellyfin backdrop's aspect (16:9). The blur is decoded at it so the focal crop below shows
/// the same part of the placeholder as of the real picture.
pub(crate) const BACKDROP_ASPECT: f32 = 16.0 / 9.0;

/// Where the backdrop's focal point sits vertically: 0.0 is the top edge, 0.5 the centre.
///
/// The detail hero is a wide, short band (about 2:1 at the default window, wider on a large
/// screen) drawn over a 16:9 backdrop, so roughly half the picture's height is cropped away. A
/// centred crop cuts faces and heads in the upper third (the bottom is under the dark scrim
/// anyway), so the band keeps the picture anchored near its top. Not 0.0: a hard top anchor
/// wastes the band on sky and headroom.
pub(crate) const HERO_FOCAL_Y: f32 = 0.2;

/// The rect a backdrop is drawn into to cover `w` × `h` with [`HERO_FOCAL_Y`] of the image.
///
/// `El::pixels_wrap` takes an explicit rect, so it can express the fractional anchor that
/// `surface_anchor`'s `Align` (start, centre or end) cannot. The element clips what hangs out.
pub(crate) fn backdrop_rect(w: f32, h: f32, (iw, ih): (u32, u32)) -> [f32; 4] {
    let (iw, ih) = (iw as f32, ih as f32);
    if iw <= 0.0 || ih <= 0.0 || !w.is_finite() || !h.is_finite() || w <= 0.0 || h <= 0.0 {
        return [0.0, 0.0, w.max(0.0), h.max(0.0)];
    }
    let k = (w / iw).max(h / ih);
    let (dw, dh) = (iw * k, ih * k);
    [-(dw - w) * 0.5, -(dh - h) * HERO_FOCAL_Y, dw, dh]
}

/// One backdrop layer: `img` drawn to cover `w` × `h` at the hero's focal point. Pinned to its
/// stage and clipped by it, so overhanging top and bottom never paint outside the band.
pub(crate) fn backdrop_layer(img: &rune::Image, w: f32, h: f32) -> El {
    el().pixels_wrap(img.pixels(), backdrop_rect(w, h, img.pixels().size()), PixelsWrap::Extend)
}

/// How far the detail hero's scrim runs past the bottom of the image band. The image and scrim
/// share the band's bound, so at a fractional scroll or pixel offset their bottom edge only
/// partly covers the boundary pixel row: the scrim's anti-aliased half-coverage lets the bright
/// backdrop underneath show as a 1 px seam. Running the opaque end of the scrim a point past the
/// band covers that row at any offset or pixel ratio; over the page's card fill it is invisible.
pub(crate) const HERO_SCRIM_BLEED: f32 = 1.0;

/// A backdrop's BlurHash, decoded at the backdrop's own aspect (so the focal crop below matches
/// the picture that fades in over it).
pub(crate) fn backdrop_blur(s: &State, hash: Option<&String>) -> Option<rune::Image> {
    let h = (24.0 / BACKDROP_ASPECT).round() as u32;
    blur_sized(s, hash, 24, h)
}

/// How a decoded picture comes in over its placeholder: a fade, no movement.
pub(crate) fn image_fade() -> Transition { Transition::opacity().springs(SpringPair::new(Spring::new(0.3, 0.0), Spring::new(0.25, 0.0))) }

/// A picture: its BlurHash at once, the image fading in over it once decoded (a letter when
/// there's neither). `id` names its visibility watcher: the body is keyed by the URL so a URL
/// change (a resize bucket or a new image tag) mounts a fresh observer and schedules right away.
pub(crate) fn picture(s: &State, ui: &Ui, id: String, url: Option<String>, hash: Option<&String>, fallback: &str) -> El {
    let img = url.as_ref().and_then(|u| s.images.get(u)).filter(|i| i.is_ready());
    let placeholder = blur(s, hash);
    let mut body = el().pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0)).fill(ui.t.control_track).center();
    match &placeholder {
        Some(b) => body = body.child(el().key("pic/blur").pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0)).pixels_fit(b.pixels(), SurfaceFit::Fill)),
        None if img.is_none() => body = body.child(text(fallback.chars().next().map(String::from).unwrap_or_default())
            .key("pic/letter").font(H1).color(ui.t.text_secondary)),
        None => {}
    }
    if let (Some(img), Some(url)) = (img, url.clone()) {
        body = body.child(el().key(format!("pic/{url}")).pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
            .pixels_fit(img.pixels(), SurfaceFit::Fill).transition(image_fade()));
    }
    if let Some(url) = url {
        body = crate::images::attach_watch(body, &id, &[url], ui.w, ui.h);
    }
    el().child(body)
}

// ── Setup ────────────────────────────────────────────────────────────────────────────

fn setup(s: &State, ui: &Ui) -> El {
    let t = &ui.t;
    let mut card = col().w(380.0).gap(14.0).padding(28.0).radius(14.0).fill(t.card).border(1.0, t.card_border)
        .child(text(crate::edition::DISPLAY_NAME).font(H1).color(t.text));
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
                .child(text(if s.adding { format!("Add a profile on {name}") } else { format!("Sign in to {name}") }).font(BODY).color(t.text_secondary).wrap())
                .child(input(ui, "user", &s.user_in, "Username")
                    .on_edit(|s: &mut State| &mut s.user_in)
                    .on_submit(|s: &mut State, _| crate::sign_in(s)))
                // Secure fields must be `.single_line()`: a multi-line one swallows Return.
                .child(input(ui, "password", &s.pass_in, "Password").secure()
                    .on_edit(|s: &mut State| &mut s.pass_in)
                    .on_submit(|s: &mut State, _| crate::sign_in(s)))
                .child(button(ui, "sign-in", if s.busy { "Signing in…" } else { "Sign in" }, true)
                    .on_press(|s: &mut State| crate::sign_in(s)))
                .child(if s.adding || s.adding_server {
                    text("Cancel").key("cancel-add").role("link").font(SMALL).color(t.text_secondary)
                        .self_center().on_press(|s: &mut State| crate::profiles::cancel_add(s))
                } else {
                    text("Change server").key("change-server").role("link").font(SMALL).color(t.text_secondary)
                        .self_center().on_press(|s: &mut State| crate::change_server(s))
                });
        }
    }
    if let Some(e) = &s.error {
        card = card.child(text(e.as_str()).key("error").role("alert").font(SMALL).color(ui.danger()).wrap());
    }
    // The whole backdrop moves the window; the card's controls keep their presses. Keyed as its
    // own screen: signing in replaces it with Main's shell, and two unkeyed full-window columns
    // would be the same node to Rune — it would then animate that box from this small centred
    // card to the whole window, which is exactly the "page streams in from the bottom right"
    // that the keyed pages exist to avoid. Server and sign-in share the key, so connecting still
    // swaps the card's contents in place.
    col().key("screen/setup").w_full().h_full().center().window_drag().child(card)
}

// ── Main ─────────────────────────────────────────────────────────────────────────────

/// The titlebar's offline badge, with its Refresh. Offline mode belongs to downloads, so the
/// web build never has one.
#[cfg(not(any(target_arch = "wasm32", target_os = "ios")))]
fn offline_badge(s: &State, ui: &Ui) -> Option<El> { Some(crate::downloads_view::offline_badge(s, ui)) }
#[cfg(any(target_arch = "wasm32", target_os = "ios"))]
fn offline_badge(_s: &State, _ui: &Ui) -> Option<El> { None }

#[cfg(not(any(target_arch = "wasm32", target_os = "ios")))]
fn episode_download(s: &State, ui: &Ui, info: &Info, season: Option<String>, ep: &Episode) -> Option<El> {
    Some(crate::downloads_view::episode_button(s, ui, info, season, ep))
}
#[cfg(any(target_arch = "wasm32", target_os = "ios"))]
fn episode_download(_s: &State, _ui: &Ui, _info: &Info, _season: Option<String>, _ep: &Episode) -> Option<El> { None }

fn main(s: &State, ui: &Ui, lead: f32, title_room: f32) -> El {
    let t = &ui.t;
    let settings = s.screen == Screen::Settings;
    // With the tabs hidden, keep the title's measured room stable across frames.
    let title_room = if settings { (ui.w - 260.0).max(120.0) } else { title_room };
    // Offline the app is just Downloads: one segment, no dead Home / Movies / Shows tabs. (The
    // web build has no downloads, so it never goes offline.)
    let tabs = if crate::DOWNLOADS && s.offline {
        SegmentedControl::new(&["Downloads"], Some(0))
            .icons(&[Some(&icons::DOWNLOAD)])
            .label("Page")
            .as_tabs()
            .fit()
            .on_pick(|s: &mut State, _: usize, _: &mut Tx| crate::open_tab(s, Tab::Downloads))
            .build(&ui.k)
    } else {
        // The web build has no Downloads page: the nav and the ⌘1… shortcuts are its three pages.
        let mut names: Vec<&str> = vec!["Home", "Movies", "Shows"];
        let mut glyphs: Vec<Option<&Icon>> = vec![Some(&icons::HOME), Some(&icons::FILM), Some(&icons::TV)];
        let mut pages: Vec<Tab> = vec![Tab::Home, Tab::Movies, Tab::Shows];
        if crate::DOWNLOADS {
            names.push("Downloads");
            glyphs.push(Some(&icons::DOWNLOAD));
            pages.push(Tab::Downloads);
        }
        let tab_index = pages.iter().position(|tab| *tab == s.tab).unwrap_or(0);
        SegmentedControl::new(&names, Some(tab_index))
            .icons(&glyphs)
            .label("Pages")
            .as_tabs()
            .fit()
            .on_pick(move |s: &mut State, i: usize, _: &mut Tx| if let Some(tab) = pages.get(i) { crate::open_tab(s, *tab) })
            .build(&ui.k)
    };

    // The window's context: a detail page's title, or the open Settings section. The pages carry
    // their own big titles and needn't repeat them here.
    let context = if settings {
        s.settings.section.label().to_string()
    } else {
        match s.overlays.last() {
            Some(crate::Overlay::Item(d)) => match &d.info { Load::Ready(i) => i.title.clone(), _ => String::new() },
            Some(crate::Overlay::Person(p)) => p.name.clone(),
            Some(crate::Overlay::Hub(h)) => h.name.clone(),
            None => String::new(),
        }
    };
    let has_context = settings || !context.is_empty();
    // The account button opens the profile switcher (`profiles::menu`).
    let account = crate::profiles::trigger(s, ui).on_layout_tx(|s: &mut State, r: [f32; 4], tx: &mut Tx| {
        s.nav_layout.account = Some(r);
        s.nav_layout.refresh(tx);
    });
    // The same Back control for a detail page and for Settings. Settings closes on the app's
    // normal spring, so its back + two-line title leave exactly as they arrived.
    let back = if settings {
        Some(crate::view::titlebar_back(ui, |s: &mut State, tx: &mut Tx| {
            crate::settings::close(s);
            tx.animated();
            let ring = tx.focus_visible();
            tx.focus_when_shown("titlebar/account", ring);
        }))
    } else if s.has_overlay() {
        Some(crate::view::titlebar_back(ui, |s: &mut State, _: &mut Tx| crate::close_detail(s)))
    } else {
        None
    };

    // The band is the titlebar: it all drags the window but its controls, and starts after the
    // traffic lights. The pages' control sits in its middle, whatever is either side. Settings
    // owns the band (back + title only), so its entrance is the detail page's entrance.
    let mut band = el().key("titlebar").w_full().h(BAR_H).window_drag()
        // Every child keeps one key, so the chevron coming or going only slides the title over
        // (its layout spring) and never re-creates it; only the subtitle's words crossfade.
        .child(row().key("titlebar/row").w_full().h_full().pl(16f32.max(lead + 10.0)).pr(12.0).items_center().gap(10.0)
            .children(back)
            // Alone, the app's name centres in the bar; with a detail page's title under it the
            // column is centred as a block, so the name rises. The context line comes and goes
            // as a child, and the column's layout spring glides the change.
            .child(col().key("titlebar/title").gap(1.0).shrink().min_w(0.0).max_w(title_room)
                .justify_center()
                .motion(if ui.reduced { Spring::NONE } else { Spring::new(0.22, 0.0) })
                .child_exit(Transition::opacity().springs(springs()))
                .child(text(crate::edition::DISPLAY_NAME).key("titlebar/app").font(STRONG).color(t.text))
                .children(has_context.then(|| el().key("titlebar/context").w_full().h(16.0)
                    .transition(Transition::opacity().springs(springs()))
                    .child(if settings {
                        // Section switches inside Settings change this one line in place; only
                        // opening and closing animate the title block.
                        text(context.as_str()).font(SMALL).color(t.text_secondary).truncate()
                    } else {
                        swap(format!("titlebar/context/{context}"), text(context.as_str()).font(SMALL).color(t.text_secondary).truncate())
                    }))))
            .child(el().key("titlebar/spacer").grow(1.0))
            .children((!settings).then(|| offline_badge(s, ui)).flatten())
            .children((!settings).then(|| nav_search(s, ui)))
            .children((!settings).then(|| account)));
    if !settings {
        let tabs = el().key("titlebar/tabs").child(tabs)
            .on_layout_tx(|s: &mut State, r: [f32; 4], tx: &mut Tx| {
                s.nav_layout.tabs = Some(r);
                s.nav_layout.refresh(tx);
            });
        band = band.child(row().pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0)).center().child(tabs));
    }

    // The browse view stays mounted under an open detail page so its scroll position survives;
    // each page is keyed, so switching crossfades one into the other.
    let mut browse = match s.tab {
        // The rows bare the page's left/right inset themselves (so they can bleed to the panel
        // edges); only the top and bottom inset stays on the page.
        Tab::Home => crate::images::with_root("scroll/home", || page_scroll(ui, col().key("scroll/home").w_full().h_full().scroll(ScrollSpec::default()).scroll_margin(4.0)
            .on_scroll_offset(|pos| crate::images::note_scroll_y(pos.offset[1]))
            .child(home(s, ui).w_full().py(PAD)))),
        #[cfg(not(any(target_arch = "wasm32", target_os = "ios")))]
        Tab::Downloads => crate::images::with_root("scroll/downloads", || page_scroll(ui, col().key("scroll/downloads").w_full().h_full().scroll(ScrollSpec::default()).scroll_margin(4.0)
            .on_scroll_offset(|pos| crate::images::note_scroll_y(pos.offset[1]))
            .child(crate::downloads_view::page(s, ui).w_full().padding(PAD)))),
        _ => {
            let root = format!("scroll/{}", crate::kind(s.tab));
            crate::images::with_root(&root, || library(s, ui))
        }
    };
    if s.has_overlay() || settings { browse = browse.inert(); }
    // Key the page by the signed-in user too. Switching profiles keeps the tab, so with only the
    // tab in the key Rune treats it as the same page and just swaps its contents: no entrance.
    // A new key makes the old page leave and the new Home play its transition again. `page_transition`
    // is scale-free (a fade and a 6 pt lift), so nothing here pivots on an element's corner.
    // The browse page is part of the page stack too: pushing a page fades it out quickly (the
    // first ~40% of the handover), and Back fades it back in under the departing page.
    let show_browse = !s.has_overlay();
    let browse_fade: Anim = if ui.reduced {
        Anim::INSTANT
    } else if show_browse {
        Curve::tween(0.16, Easing::EASE_OUT).into()
    } else {
        Curve::tween(0.10, Easing::EASE_OUT).into()
    };
    let page = el().key(format!("page/{:?}/{}", s.tab, s.session.as_ref().map(|x| x.user_id.as_str()).unwrap_or_default()))
        .w_full().h_full().opacity(if show_browse { 1.0 } else { 0.0 }).opacity_motion(browse_fade)
        .transition(page_transition(ui)).enter_in_instant().child(browse);
    let mut panel = ui.panel_rim(el().key("panel").grow(1.0).min_h(0.0).mx(INSET).mb(INSET).radius(PANEL_R).clip_rounded(PANEL_R)
        .fill(t.card)
        .on_background_press(|s: &mut State, tx: &mut Tx| {
            if s.selection.active() { crate::selection::clear_selection(s); tx.animated(); }
        }))
        .child(page);
    let top = s.overlays.len().saturating_sub(1);
    for (i, overlay) in s.overlays.iter().enumerate() {
        let layer = match overlay {
            crate::Overlay::Item(d) => crate::images::with_boost(0, || crate::images::with_root("detail/scroll", || detail(s, ui, d))),
            crate::Overlay::Person(p) => crate::images::with_boost(0, || crate::images::with_root("person/scroll", || crate::hubs::person_view(s, ui, p))),
            crate::Overlay::Hub(h) => crate::images::with_boost(1, || crate::images::with_root("hub/scroll", || crate::hubs::hub_view(s, ui, h))),
        };
        let active = i == top && !settings && !s.player_visible();
        // The page underneath fades out quickly on a push (the first ~40% of the handover) and
        // the page arriving fades in after it; on Back the departing page fades out first too.
        let fade: Anim = if ui.reduced {
            Anim::INSTANT
        } else if active {
            Curve::tween(0.16, Easing::EASE_OUT).into()
        } else {
            Curve::tween(0.10, Easing::EASE_OUT).into()
        };
        let mut wrapper = el().key(format!("overlay/{i}")).pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
            .opacity(if active { 1.0 } else { 0.0 })
            .opacity_motion(fade);
        wrapper = if active {
            if ui.reduced {
                wrapper.transition(sheet_transition())
            } else {
                let enter = Curve::tween(0.16, Easing::EASE_OUT).delay(0.18);
                let exit = Curve::tween(0.10, Easing::EASE_OUT);
                wrapper.transition(Transition::opacity()).transition_motion(enter, exit)
            }
        } else {
            wrapper.transition(Transition::none()).inert()
        };
        panel = panel.child(wrapper.child(layer));
    }
    // The shell appears at once and only the keyed page animates. Left on the default fade, a
    // shell that mounts (coming back from "Who's watching?" or sign-in) faded the whole window —
    // titlebar, tabs and all — which read as the entire page animating in rather than its content.
    // Its own key keeps it a distinct node from the sign-in card it replaces, so it mounts at its
    // full rect instead of riding that card's box out to the window's edges.
    let mut shell = el().key("screen/main").w_full().h_full().transition(Transition::none())
        .child(col().w_full().h_full().child(band).child(panel));
    // Settings fills the window below the same titlebar. It mounts plainly; the titlebar's back
    // and context carry the only entrance, identical to the detail page's.
    if settings {
        shell = shell.child(crate::settings::page(s, ui)
            .absolute(0.0, BAR_H).w_full().h(ui.h - BAR_H).transition(Transition::none()));
    }
    // The bottom-right notice sits over the page, under the palette, the search popover and
    // the account menu (each added below).
    shell = shell.child(crate::toast::layer(s, ui));
    if s.palette.is_some() && !s.player_visible() {
        shell = shell.child(palette(s, ui));
    }
    // The titlebar search's results float under the field, over an invisible scrim that closes
    // them on a press anywhere else (the palette and this never open together).
    if s.nav_search.open {
        shell = shell.child(popover::scrim("nav-search/scrim", |s: &mut State, _: &mut Tx| {
            s.nav_search.open = false;
            s.nav_search.search.cancel(&mut s.search);
            crate::selection::clear(s);
        }));
        shell = shell.child(nav_search_popover(s, ui));
    }
    shell.children(crate::profiles::menu(s, ui))
}

/// The titlebar search, at the end beside the account button: a small field ("Search", ⌘F)
/// whose results float in a popover under it, or just its glyph when the centred pages control
/// would run into the field. The outer box keeps one key so the pill's width springs down to the
/// icon and back instead of swapping elements; collapsed, the box itself is the focusable search
/// button and the popover carries the field.
fn nav_search(s: &State, ui: &Ui) -> El {
    let t = &ui.t;
    let collapsed = s.nav_layout.collapsed;
    let fade = if ui.reduced { Transition::none() } else { Transition::opacity().springs(springs()) };
    let mut box_ = row().key(crate::NAV_FIELD)
        .w(if collapsed { SEARCH_ICON_W } else { SEARCH_FIELD_W }).h(28.0).radius(7.0)
        .border(1.0, t.card_border).fill(t.control_track).hover_fill(t.control_off).clip_rounded(7.0)
        .frame_motion(if ui.reduced { Anim::INSTANT } else { MOVE.into() })
        .focus_visible_within_ring(FOCUS_RING_W, -FOCUS_RING_W, ui.focus)
        .items_center();
    if collapsed {
        box_ = box_.role("button").label("Search (⌘F)").help("Search (⌘F)")
            .focusable(true).press_on_return().cursor(rune::Cursor::Pointer)
            .on_press(|s: &mut State, tx: &mut Tx| crate::focus_nav_search(s, tx, false))
            .child(row().key("titlebar/search-glyph").w_full().h_full().center().transition(fade)
                .child(icon(&icons::SEARCH, 13.0).color(t.text_secondary).a11y_hidden()));
    } else {
        let selected = s.nav_search.open.then(|| crate::nav_results(s)).and_then(|rows| rows.get(s.nav_search.sel).map(|r| format!("nav-search/row/{}", r.key)));
        let mut input = text_input(&s.nav_search.search.query, SMALL).key(crate::NAV_INPUT).label("Search")
            .role("combobox").has_popup(HasPopup::Listbox).auto_complete(AutoComplete::List).expanded(s.nav_search.open)
            .placeholder("Search", t.text_secondary).color(t.text)
            .single_line().grow(1.0).shrink().min_w(0.0).h(26.0).align_y(rune::Align::Center)
            .select_all_on_focus(true)
            .on_edit(|s: &mut State| &mut s.nav_search.search.query)
            // Typing lands at once in Rune unless asked; the rows it adds and drops should move.
            .on_input_change(|s: &mut State, tx: &mut Tx| { tx.animated(); crate::nav_query_changed(s) })
            .on_input_key(|s: &mut State, ev: &rune::KeyEvent, tx: &mut Tx| crate::nav_on_input_key(s, ev, tx))
            .on_focus_change(|s: &mut State, focused: bool, _: &mut Tx| crate::nav_focus_changed(s, focused));
        if let Some(key) = selected { input = input.active_descendant(key); }
        box_ = box_.role("search")
            .on_background_press(|s: &mut State, tx: &mut Tx| crate::focus_nav_search(s, tx, false))
            .child(row().key("titlebar/search-field-content").w(SEARCH_FIELD_W - 2.0).h_full().pl(9.0).pr(5.0).gap(6.0).items_center().transition(fade)
                .child(icon(&icons::SEARCH, 13.0).color(t.text_secondary).a11y_hidden())
                .child(input)
                .child(el().px(5.0).h(18.0).center().radius(4.0).fill(t.control_off)
                    .child(text("⌘F").font(TextStyle::new(11.0, 400.0)).color(t.text_secondary).a11y_hidden())));
    }
    box_.on_layout_tx(|s: &mut State, r: [f32; 4], tx: &mut Tx| {
        s.nav_layout.field = Some(r);
        s.nav_layout.refresh(tx);
    })
}

/// The titlebar search's results: a raised surface anchored under the field (or its glyph), at
/// the window's top right. Collapsed, the field rides inside it. A scrim under it (in `main`)
/// closes it on a press elsewhere.
fn nav_search_popover(s: &State, ui: &Ui) -> El {
    let t = &ui.t;
    let n = &s.nav_search;
    let term = n.search.term();
    let results = crate::nav_results(s);
    let has_items = !results.is_empty();
    let searching = term.chars().count() >= crate::MIN_QUERY;
    let note = if !searching {
        Some(swap(format!("nav-search/typing/{term}"), text("Keep typing to search…").font(SMALL).color(t.text_secondary).px(10.0).py(10.0)))
    } else {
        search_note(ui, &n.search, has_items, &term, "nav-search", s.offline)
    };
    let dim = n.search.waiting && n.search.hits.is_some() && !has_items;
    // Surface inset (2) + top pad (4) + header pad (8) + glyph offset (2) matches the 16 pt
    // left inset (6 + 10), and later group headers sit 6 pt further down to keep the same gap.
    let rows = result_rows(s, ui, &results, n.sel, "nav-search", crate::nav_hover, crate::nav_pick, dim, note, 4.0, 6.0);

    let selected = results.get(n.sel).map(|r| format!("nav-search/row/{}", r.key));
    let field = s.nav_layout.collapsed.then(|| {
        let mut input = text_input(&n.search.query, BODY).key(crate::NAV_POPOVER_INPUT).label("Search")
            .role("combobox").has_popup(HasPopup::Listbox).auto_complete(AutoComplete::List).expanded(true)
            .placeholder(if crate::DOWNLOADS && s.offline { "Search your downloads…" } else { "Search movies and shows…" }, t.text_secondary).color(t.text)
            .single_line().grow(1.0).h(28.0).align_y(rune::Align::Center)
            .select_all_on_focus(true)
            .on_edit(|s: &mut State| &mut s.nav_search.search.query)
            .on_input_change(|s: &mut State, tx: &mut Tx| { tx.animated(); crate::nav_query_changed(s) })
            .on_input_key(|s: &mut State, ev: &rune::KeyEvent, tx: &mut Tx| crate::nav_on_input_key(s, ev, tx))
            .on_focus_change(|s: &mut State, focused: bool, _: &mut Tx| crate::nav_focus_changed(s, focused));
        if let Some(key) = selected.clone() { input = input.active_descendant(key); }
        row().key("nav-search/field").w_full().px(10.0).py(8.0).gap(8.0).items_center()
            .border_sides([0.0, 0.0, 1.0, 0.0], t.separator)
            .child(icon(&icons::SEARCH, 14.0).color(t.text_secondary).a11y_hidden())
            .child(input)
    });

    let body = col().w_full().px(6.0).pt(0.0).pb(6.0).max_h(ui.h * 0.55).scroll(ScrollSpec::default()).scroll_margin(4.0).child(rows);
    // The surface keeps the field focused on a press anywhere inside it, so a result's click
    // reaches its release (`on_press`) instead of blurring the field and unmounting the popover
    // first. The scrim under it still takes presses outside.
    let card = popover::surface::<State>(&ui.k, t, "nav-search/card", "Search results", 440.0)
        .role("dialog").preserve_focus_on_press(true);
    let card = match field {
        Some(field) => card.child(field).child(el().w_full().h(1.0).fill(t.separator)).child(body),
        None => card.child(body),
    };
    // Align the popover's trailing edge with the search pill's (collapsed, the glyph's) trailing
    // edge. The pill keeps one key whether expanded or collapsed, so it is the anchor both ways;
    // anchoring to its outer box rather than its text area puts the panel flush with the box the
    // user sees.
    let anchor = crate::NAV_FIELD;
    if ui.reduced {
        card.anchored_fit(anchor.to_owned(), Side::Bottom, Align::End, 6.0).anchored_round()
    } else {
        popover::place(card, anchor, Side::Bottom, Align::End, 6.0)
    }
}

/// What sits below the rows: placeholders on the first search, else what there is to say. Shared
/// by the palette and the titlebar popover, so both read the same. Offline the search only looks
/// through downloads, and says so when nothing there matches.
fn search_note(ui: &Ui, q: &crate::Search, has_items: bool, term: &str, prefix: &str, offline: bool) -> Option<El> {
    let t = &ui.t;
    let searching = term.chars().count() >= crate::MIN_QUERY;
    match (&q.hits, q.waiting) {
        _ if has_items => None,
        _ if offline && crate::DOWNLOADS && searching =>
            Some(swap(format!("{prefix}/offline/none"), text("Nothing downloaded matches").font(SMALL).color(t.text_secondary).px(10.0).py(10.0))),
        (None, true) => Some(swap(format!("{prefix}/skeleton"), (0..3).fold(col().w_full(), |c, i| c.child(
            row().key(format!("{prefix}/skeleton/{i}")).h(PALETTE_ROW_H).px(10.0).gap(11.0).items_center()
                .child(bar(ui, 26.0, 39.0).radius(4.0))
                .child(col().gap(7.0).child(bar(ui, if i == 1 { 150.0 } else { 210.0 }, 11.0)).child(bar(ui, 70.0, 9.0))))))),
        (Some(Err(_)), false) if searching => Some(swap(format!("{prefix}/error"), text("Couldn’t search right now.").font(SMALL).color(ui.danger()).px(10.0).py(10.0))),
        (Some(Ok(_)), false) if searching =>
            Some(swap(format!("{prefix}/none/{}", q.hits_term), text(format!("No results for “{}”", q.hits_term)).font(SMALL).color(t.text_secondary).px(10.0).py(10.0))),
        _ => None,
    }
}

/// The result list shared by both searches: headers where the group changes, rows keyed by what
/// they show so the ones that stay slide to their new places, and the highlight where `sel` is
/// (with instant frame motion, so moving the selection never slides it between rows).
/// `hover` and `pick` are the owner's (palette or popover) handlers.
#[allow(clippy::too_many_arguments)]
fn result_rows(
    s: &State, ui: &Ui, results: &[crate::Row], sel: usize, prefix: &str,
    hover: fn(&mut State, usize), pick: fn(&mut State, usize, &mut Tx),
    dim: bool, note: Option<El>, top_pad: f32, group_gap: f32,
) -> El {
    let t = &ui.t;
    let mut list = col().key(format!("{prefix}/list")).role("listbox").label("Results").w_full();
    let (mut y, mut hl_y, mut group) = (0.0f32, None, "");
    for (i, r) in results.iter().enumerate() {
        if r.group != group {
            group = r.group;
            let gap = if y > 0.0 { group_gap } else { 0.0 };
            let head_h = PALETTE_HEAD_H + gap;
            list = list.child(swap(format!("{prefix}/head/{group}"), el().h(head_h).px(10.0).pt(8.0 + gap)
                .child(text(group).font(TextStyle::new(11.5, 600.0)).color(t.text_secondary))));
            y += head_h;
        }
        if i == sel { hl_y = Some(y); }
        let thumb: El = match &r.pick {
            crate::Pick::Item(_) => picture(s, ui, format!("{prefix}/{}", r.key), s.poster_url_w(r.image.as_ref(), 26.0), r.hash.as_ref(), &r.label).size(26.0, 39.0).radius(4.0).clip_rounded(4.0),
            crate::Pick::Tab(tab) => el().size(26.0, 26.0).center().child(icon(match tab { Tab::Home => &icons::HOME, Tab::Movies => &icons::FILM, Tab::Shows => &icons::TV, Tab::Downloads => &icons::DOWNLOAD }, 15.0).color(t.text_secondary)),
            // A profile shows the same avatar (or initials) as the account menu.
            crate::Pick::Profile(id) => s.profiles.get(id).map_or_else(|| el().size(26.0, 26.0),
                |p| crate::profiles::avatar(s, ui, p, 26.0)),
            crate::Pick::Settings => el().size(26.0, 26.0).center().child(icon(&icons::GEAR, 15.0).color(t.text_secondary)),
            crate::Pick::WatchStats => el().size(26.0, 26.0).center().child(icon(&icons::CHART, 15.0).color(t.text_secondary)),
            crate::Pick::WhatsNew => el().size(26.0, 26.0).center().child(icon(&icons::SPARKLES, 15.0).color(t.text_secondary)),
            crate::Pick::SignOut => el().size(26.0, 26.0).center().child(icon(&icons::SIGN_OUT, 15.0).color(t.text_secondary)),
            crate::Pick::Developer => el().size(26.0, 26.0).center().child(icon(&icons::WRENCH, 15.0).color(t.text_secondary)),
            crate::Pick::ClearCache => el().size(26.0, 26.0).center().child(icon(&icons::TRASH, 15.0).color(t.text_secondary)),
            crate::Pick::PlaybackInfo => el().size(26.0, 26.0).center().child(icon(&icons::INFO, 15.0).color(t.text_secondary)),
            crate::Pick::PerfHud => el().size(26.0, 26.0).center().child(icon(&icons::CHART, 15.0).color(t.text_secondary)),
            _ => el().size(26.0, 26.0).center().child(icon(&icons::REFRESH, 15.0).color(t.text_secondary)),
        };
        let item_opt = match &r.pick { crate::Pick::Item(it) => Some(it.clone()), _ => None };
        let sel_item = item_opt.as_ref().is_some_and(|it| s.selection.in_scope(crate::selection::SEARCH_SCOPE, &it.id));
        let mut row_el = row().role("option").label(r.label.as_str()).checked(i == sel)
            .w_full().h(PALETTE_ROW_H).px(10.0).gap(11.0).items_center().radius(8.0)
            .fill(if sel_item { crate::selection::selection_tint(ui) } else { Color::TRANSPARENT })
            .child(thumb)
            .child(col().gap(2.0).grow(1.0).shrink().min_w(0.0)
                .child(text(r.label.as_str()).font(BODY).color(t.text).truncate())
                .child(text(r.info.as_str()).font(SMALL).color(t.text_secondary).truncate()));
        // Once selected, hover/press stay in the blue selection family instead of falling back to
        // the gray state colours; unselected rows keep their existing palette highlight.
        if sel_item {
            row_el = row_el
                .hover_fill(crate::selection::selection_hover_tint(ui))
                .press_fill(crate::selection::selection_press_tint(ui));
        }
        // A command that can't run here ("Check for Updates…" with no feed) still explains
        // itself, dimmed, but neither hovers nor picks.
        if r.enabled {
            row_el = row_el.cursor(rune::Cursor::Pointer)
                .on_hover(move |s: &mut State| hover(s, i));
            if let Some(item) = item_opt {
                let id = item.id.clone();
                let (scope_plain, id_plain) = (crate::selection::SEARCH_SCOPE.to_string(), id.clone());
                let (scope_toggle, id_toggle) = (crate::selection::SEARCH_SCOPE.to_string(), id.clone());
                let (scope_range, id_range) = (crate::selection::SEARCH_SCOPE.to_string(), id.clone());
                let (scope_range_add, id_range_add) = (crate::selection::SEARCH_SCOPE.to_string(), id.clone());
                let (scope_sec, target_sec) = (crate::selection::SEARCH_SCOPE.to_string(), crate::card_menu::Target::item(&item));
                row_el = row_el
                    .on_press(move |s: &mut State, tx: &mut Tx| {
                        if crate::selection::click_plain(s, &scope_plain, &id_plain, tx) { return; }
                        pick(s, i, tx);
                    })
                    .on_press_with(rune::Mods::CMD, move |s: &mut State, tx: &mut Tx| crate::selection::click_modified(s, &scope_toggle, &id_toggle, crate::selection::Modifier::Toggle, tx))
                    .on_press_with(rune::Mods::SHIFT, move |s: &mut State, tx: &mut Tx| crate::selection::click_modified(s, &scope_range, &id_range, crate::selection::Modifier::Range, tx))
                    .on_press_with(rune::Mods::CMD.union(rune::Mods::SHIFT), move |s: &mut State, tx: &mut Tx| crate::selection::click_modified(s, &scope_range_add, &id_range_add, crate::selection::Modifier::Range, tx))
                    .on_secondary_press(move |s: &mut State, press: rune::PointerPress, tx: &mut Tx| crate::selection::card_secondary(s, target_sec.clone(), crate::card_menu::Place::Card(false), &scope_sec, press, tx));
            } else {
                row_el = row_el.on_press(move |s: &mut State, tx: &mut Tx| pick(s, i, tx));
            }
        } else {
            row_el = row_el.opacity(0.45).aria_disabled(true);
        }
        list = list.child(swap(format!("{prefix}/row/{}", r.key), row_el));
        y += PALETTE_ROW_H;
    }
    // Last results stay, dimmed, until the newer ones land.
    if dim { list = list.opacity(0.5); }
    let mut rows = el().w_full().pt(top_pad).pb(6.0);
    if let Some(y) = hl_y {
        // The highlight snaps straight to the selected row: its own frame motion is instant, so
        // arrow keys and hover never slide it across the rows between.
        rows = rows.child(el().key(format!("{prefix}/highlight")).absolute(0.0, y + top_pad).w_full().h(PALETTE_ROW_H).radius(8.0).fill(t.control_track).frame_motion(Anim::INSTANT));
    }
    rows.child(col().w_full().child(list).children(note))
}

const PALETTE_ROW_H: f32 = 46.0;
const PALETTE_HEAD_H: f32 = 26.0;

/// The ⌘K palette: the field, then rows grouped Go to / Movies / Shows. Rows are keyed by what
/// they show, so as results change the ones that stay slide to their new places, new ones fade
/// in and gone ones fade out; the card's height follows on the same spring, and the highlight
/// lands immediately on the chosen row. While a search is on its way the last results stay, dimmed.
fn palette(s: &State, ui: &Ui) -> El {
    let t = &ui.t;
    let Some(p) = &s.palette else { return el() };
    let dev = p.page == crate::PalettePage::Developer;
    let results = crate::palette_results(s);
    let term = p.search.term();
    let selected = results.get(p.sel).map(|r| format!("palette/row/{}", r.key));
    let mut field_el = text_input(&p.search.query, BODY).key("palette/input")
        .label(if dev { "Search developer tools" } else { "Search" })
        .role("combobox").has_popup(HasPopup::Listbox).auto_complete(AutoComplete::List).expanded(true)
        .placeholder(if dev {
            "Refresh or clear cache…"
        } else if crate::DOWNLOADS && s.offline {
            "Search your downloads or profiles, or jump to a page…"
        } else {
            "Search movies, shows and profiles, or jump to a page…"
        }, t.text_secondary).color(t.text)
        .single_line().grow(1.0).h(44.0).align_y(rune::Align::Center)
        .on_edit(|s: &mut State| &mut s.palette.as_mut().unwrap().search.query)
        // Typing lands at once in Rune unless asked; the rows it adds and drops should move.
        .on_input_change(|s: &mut State, tx: &mut Tx| { tx.animated(); crate::palette_query_changed(s) })
        .on_input_key(|s: &mut State, ev: &rune::KeyEvent, tx: &mut Tx| match ev.key {
            rune::Key::Down => { crate::palette_move(s, 1); true }
            rune::Key::Up => { crate::palette_move(s, -1); true }
            rune::Key::Escape => { crate::palette_back(s, tx); true }
            // On the Developer Tools page, Backspace on an empty query pops back to the root.
            rune::Key::Backspace if s.palette.as_ref().is_some_and(|p| {
                p.page == crate::PalettePage::Developer && p.search.query.text.is_empty()
            }) => { crate::palette_back(s, tx); true }
            _ => false,
        })
        .on_submit(|s: &mut State, tx: &mut Tx| {
            let sel = s.palette.as_ref().map_or(0, |p| p.sel);
            crate::palette_pick(s, sel, tx)
        });
    if let Some(key) = selected { field_el = field_el.active_descendant(key); }

    // Local matches show at once; only a stale server answer with nothing local dims.
    // Profiles count as matches: a name that only hits a profile must not also read "No results".
    let has_items = results.iter().any(|r| matches!(r.pick, crate::Pick::Item(_) | crate::Pick::Profile(_)));
    let note = search_note(ui, &p.search, has_items, &term, "palette", s.offline);
    let dim = p.search.waiting && p.search.hits.is_some() && !has_items;
    let rows = result_rows(s, ui, &results, p.sel, "palette", crate::palette_hover, crate::palette_pick, dim, note, 6.0, 0.0);

    let back = el().key("palette/back").role("button").label("Back").help("Back (Esc)").focusable(true)
        .size(28.0, 28.0).center().radius(7.0).hover_fill(t.control_off).cursor(rune::Cursor::Pointer)
        .on_press(|s: &mut State, tx: &mut Tx| crate::palette_back(s, tx))
        .child(icon(&icons::CHEVRON_LEFT, 14.0).color(t.text_secondary).a11y_hidden());
    let mut head = row().w_full().px(14.0).gap(10.0).items_center().border_sides([0.0, 0.0, 1.0, 0.0], t.separator);
    head = if dev {
        head.child(back)
            .child(text("Developer Tools").font(TextStyle::new(13.0, 600.0)).color(t.text).shrink())
    } else {
        head.child(icon(&icons::SEARCH, 16.0).color(t.text_secondary))
    };
    head = head.child(field_el)
        .child(el().px(6.0).h(20.0).center().radius(5.0).fill(t.control_off).child(text("esc").font(TextStyle::new(11.0, 400.0)).color(t.text_secondary)));

    // The card is a modal dialog anchored at the top: it traps Tab, makes the page under it
    // inert to keyboard and assistive technology, and a press outside or Escape goes back a
    // palette level (closing the root); closing hands focus back to where it was.
    let card = col().key("palette/card").role("dialog").label(if dev { "Developer Tools" } else { "Search" })
        .modal_tx(true, |s: &mut State, tx: &mut Tx| crate::palette_back(s, tx))
        .w(560.0).radius(14.0).fill(t.card).border(1.0, t.card_border)
        .shadow(18.0, 48.0, t.shadow).clip_rounded(14.0)
        .child(head)
        .child(col().w_full().px(6.0).max_h(ui.h * 0.6).scroll(ScrollSpec::default()).scroll_margin(4.0).child(rows));
    el().key("palette").role("presentation").pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .fill(Color::srgb(0).alpha(if ui.dark { 0.35 } else { 0.12 }))
        .transition(pop_transition(ui))
        // Top-aligned, so the card is as tall as its rows and grows and shrinks with them.
        .child(row().w_full().pt(BAR_H + 30.0).justify_center().items_start().child(card))
}

/// A failed load; offline, a quiet note instead of an error.
pub(crate) fn failed(s: &State, ui: &Ui, e: &str, retry: fn(&mut State)) -> El {
    if s.offline { status(ui, "You're offline. This page will load when the server is back.", false, retry) } else { status(ui, e, true, retry) }
}

pub(crate) fn status(ui: &Ui, msg: &str, error: bool, retry: fn(&mut State)) -> El {
    let mut c = col().role("status").w_full().py(60.0).gap(14.0).center()
        .child(text(msg).font(BODY).color(if error { ui.danger() } else { ui.t.text_secondary }).wrap());
    if error {
        c = c.child(button(ui, "retry", "Try again", false).on_press(move |s: &mut State| retry(s)));
    }
    c
}

/// A full Home page of muted placeholders, at the rows' own sizes: nothing says "Loading" and
/// the cached rows that replace it land in the same shape.
fn home_skeleton(ui: &Ui) -> El {
    let t = &ui.t;
    let mut c = col().key("home/skeleton").gap(32.0).transition(Transition::none());
    for i in 0..3 {
        let strip = (0..6).fold(row().gap(16.0), |r, k| r.child(
            col().key(format!("home/skeleton/{i}/{k}")).w(POSTER_W).gap(6.0)
                .child(el().size(POSTER_W, POSTER_W * 1.5).radius(8.0).fill(t.control_track))
                .child(row().h(20.0).items_center().child(bar(ui, POSTER_W * 0.82, 11.0)))
                .child(row().h(18.0).items_center().child(bar(ui, POSTER_W * 0.5, 9.0)))));
        c = c.child(col().key(format!("home/skeleton/row/{i}")).w_full().gap(12.0)
            .child(row().h(25.0).px(PAD).items_center().child(bar(ui, 124.0, 15.0)))
            .child(el().key(format!("home/skeleton/strip/{i}")).w_full().scroll_x().child(strip.px(PAD))));
    }
    c.instant_entrances()
}

fn home(s: &State, ui: &Ui) -> El {
    // The loading/empty note and the rows are separate keyed nodes: an unkeyed note in the same
    // slot as the rows would lend its centred rect to the first row, which would then slide in
    // from the middle of the page.
    let rows = match &s.home {
        None | Some(Load::Loading) => return home_skeleton(ui),
        Some(Load::Failed(e)) => return failed(s, ui, e, crate::retry).key("home/status").transition(Transition::none()),
        Some(Load::Ready(rows)) => rows,
    };
    if rows.iter().all(|r| r.1.is_empty()) {
        return status(ui, "Nothing here yet.", false, crate::retry).key("home/status").transition(Transition::none());
    }
    // Shared-element ids carry the signed-in user. Within one user's Home a revalidated row can
    // then still fly a card to its new place, but a *profile switch* replaces the whole page: the
    // outgoing user's `item/u1/…` cards cannot match the incoming `item/u2/…` ones, so the new
    // Home does not assemble itself out of the old profile's card positions (which read as the
    // page streaming in from wherever those cards sat — often the bottom right).
    let who = s.session.as_ref().map(|x| x.user_id.as_str()).unwrap_or_default();
    let motion = move_spring(ui);
    let mut c = col().key("home/rows").gap(32.0).motion(motion);
    // Each row is its own page scope for the poster↔detail handover (`poster`), so an item in two
    // rows is two ids and the one pressed is the one that flies.
    for (title, items) in rows.iter().filter(|r| !r.1.is_empty()) {
        let page = format!("row/{title}");
        let strip = items.iter().fold(row().gap(16.0), |r, it| r.child(
            poster(s, ui, title, it, POSTER_W, Some(&page), crate::selection::HOME_SCOPE).matched(format!("item/{who}/{}", it.id))));
        // Full-bleed like the detail page's shelves: the viewport spans the panel edge to edge
        // and the strip carries the page inset itself, so the first card lines up with the row
        // title at rest and the row scrolls out under both edges instead of clipping inside it.
        c = c.child(col().key(format!("rowcol/{title}")).w_full().gap(12.0).motion(motion)
            .child(text(title.as_str()).font(H2).color(ui.t.text).px(PAD))
            .child(el().key(format!("row/{title}")).w_full().scroll_x().child(strip.px(PAD).py(6.0))));
    }
    c
}

/// The page viewport, with the thin overlay scroll bar the pages share on its right edge, as
/// `@opencode/ui`'s ScrollView draws one: a 4 pt pill inset from the panel's edge, up while the
/// page scrolls or the pointer is over it, wider and brighter under the pointer, faded out when
/// idle. Only the thumb takes presses, so a card under the bar still opens.
fn page_scroll(ui: &Ui, viewport: El) -> El {
    let bar = ScrollBarStyle::scroll_view(&ui.k)
        .thumb(ui.t.separator)
        .thumb_hover(ui.t.text_secondary.alpha(0.6));
    viewport.scroll_bar_styled(bar)
}

/// Muted poster cards filling the same auto-fill grid as the real library, so a grid that has
/// no cached page yet never shows a "Loading" screen or moves its header and columns when the
/// first page lands.
pub(crate) fn poster_grid_skeleton(ui: &Ui, key: &str, rows: usize) -> El {
    let t = &ui.t;
    let avail = ui.w - 2.0 * (PAD + INSET);
    let cols = ((avail + GAP) / (POSTER_W + GAP)).floor().max(2.0);
    let card_w = ((avail - (cols - 1.0) * GAP) / cols).floor();
    let mut cards = row().key(format!("grid/skeleton-cards/{key}")).w_full().gap(GAP).flex_wrap();
    let count = (cols as usize * rows).max(6);
    for i in 0..count {
        cards = cards.child(col().key(format!("grid/skeleton/{key}/{i}")).w(card_w).gap(6.0)
            .child(el().size(card_w, card_w * 1.5).radius(8.0).fill(t.control_track))
            .child(row().h(20.0).items_center().child(bar(ui, card_w * 0.84, 11.0)))
            .child(row().h(18.0).items_center().child(bar(ui, card_w * 0.5, 9.0))));
    }
    col().key(format!("grid/loading/{key}")).w_full().gap(20.0)
        .transition(Transition::none()).instant_entrances().child(cards)
}

fn library_page_skeleton(ui: &Ui) -> El {
    let t = &ui.t;
    col().key("library/skeleton").w_full().gap(20.0).transition(Transition::none()).instant_entrances()
        .child(col().key("library/skeleton/header").w_full().gap(15.0)
            .child(col().gap(3.0)
                .child(row().h(25.0).items_center().child(bar(ui, 172.0, 18.0)))
                .child(row().h(18.0).items_center().child(bar(ui, 84.0, 10.0))))
            .child(row().gap(8.0).items_center()
                .children((0..4).map(|i| el().key(format!("library/skeleton/filter/{i}")).h(30.0)
                    .w(if i == 0 { 126.0 } else { 82.0 }).radius(8.0).fill(t.control_track)))))
        .child(poster_grid_skeleton(ui, "library", 2))
}

fn library(s: &State, ui: &Ui) -> El {
    let shell = |key: String, body: El| col().key(key).w_full().h_full().scroll(ScrollSpec::default()).scroll_margin(4.0)
        .on_scroll_offset(|pos| crate::images::note_scroll_y(pos.offset[1]))
        .child(body.w_full().padding(PAD));
    let kind = crate::kind(s.tab);
    match &s.libs {
        None | Some(Load::Loading) => return shell(format!("scroll/{kind}"), library_page_skeleton(ui)),
        Some(Load::Failed(e)) => return shell(format!("scroll/{kind}"),
            failed(s, ui, e, crate::retry).key("library/status").transition(Transition::none())),
        Some(Load::Ready(_)) => {}
    }
    let libs = crate::libraries_for(s, s.tab);
    let Some(current) = crate::current_library(s) else {
        let msg = if s.tab == Tab::Movies { "No movie libraries." } else { "No TV libraries." };
        return shell(format!("scroll/{kind}"),
            status(ui, msg, false, crate::retry).key("library/status").transition(Transition::none()));
    };
    let mut c = col().gap(18.0);
    if libs.len() > 1 {
        c = c.child(libs.iter().fold(row().gap(8.0).flex_wrap(), |r, l| {
            let id = l.id.clone();
            r.child(chip(ui, format!("lib/{}", l.id), &l.name, l.id == current.id)
                .on_press(move |s: &mut State| crate::pick_library(s, id.clone())))
        }));
    }
    // The page header (title + count + filter bar) is one stable keyed node outside the
    // loading/failed/grid branch. If it sat inside the branch, Rune would reuse the centred
    // "Loading…" column's node for the grid and spring the header from that rect to the top-left.
    let lf = s.filters.for_lib(&current.id);
    let active = lf.is_active();
    let count = match s.grids.get(&current.id) {
        Some(Load::Ready(g)) => {
            let all_total = s.filters.base_total(&current.id).unwrap_or(g.total).max(g.total);
            if active {
                format!("{} of {} {}", g.total, all_total, if all_total == 1 { "title" } else { "titles" })
            } else {
                format!("{} {}", g.total, if g.total == 1 { "title" } else { "titles" })
            }
        }
        // Keep the count line's height reserved until the grid lands, so the header and filter
        // bar never move when the number arrives.
        _ => "\u{00a0}".to_string(),
    };
    let head = col().gap(3.0)
        .child(text(current.name.as_str()).font(PAGE_TITLE).color(ui.t.text))
        .child(swap(format!("grid/count/{}/{}", current.id, count), text(count.as_str()).font(SMALL).color(ui.t.text_secondary)));
    let header = col().key(format!("grid/header/{}", current.id)).w_full().gap(15.0)
        .transition(Transition::none())
        .child(head)
        .child(crate::filters::bar(s, ui, &current));
    // Each state below the header is its own keyed node, so a status never lends its layout to
    // the grid that replaces it.
    let body = match s.grids.get(&current.id) {
        None | Some(Load::Loading) => poster_grid_skeleton(ui, &current.id, 2),
        Some(Load::Failed(e)) => failed(s, ui, e, crate::retry).key(format!("grid/failed/{}", current.id)),
        Some(Load::Ready(g)) => grid(s, ui, &current, g),
    };
    c = c.child(col().key(format!("grid/{}", current.id)).w_full().gap(20.0).child(header).child(body));
    // One viewport per library, so each reports its own distance from the end. Within ~1.5
    // screens of it, the next page loads.
    let id = current.id.clone();
    page_scroll(ui, shell(format!("scroll/{}", current.id), c)
        .on_scroll_tail_gap(ui.h * 1.5, move |s: &mut State, far| crate::near_end(s, id.clone(), !far)))
}

/// Everything a grid card reads from State, hashed into its memo version so the card rebuilds
/// exactly when what it shows (or what its handlers act on) changes.
fn card_version(s: &State, ui: &Ui, scope: &str, it: &Item, card_w: f32, page: &str, sel_scope: &str) -> u64 {
    fn bytes(h: &mut u64, bytes: &[u8]) {
        for &b in bytes { *h ^= u64::from(b); *h = h.wrapping_mul(0x100000001b3); }
    }
    fn mix(h: &mut u64, v: u64) { *h ^= v; *h = h.wrapping_mul(0x100000001b3); }
    fn str_opt(h: &mut u64, v: Option<&String>) {
        mix(h, v.is_some() as u64);
        if let Some(s) = v { bytes(h, s.as_bytes()); }
    }
    fn pair_opt(h: &mut u64, v: Option<&(String, String)>) {
        mix(h, v.is_some() as u64);
        if let Some((a, b)) = v { bytes(h, a.as_bytes()); mix(h, 1); bytes(h, b.as_bytes()); }
    }
    let mut h = 0xcbf29ce484222325u64;
    bytes(&mut h, scope.as_bytes());
    bytes(&mut h, page.as_bytes());
    bytes(&mut h, sel_scope.as_bytes());
    bytes(&mut h, &card_w.to_bits().to_le_bytes());
    mix(&mut h, (ui.dark as u64) | ((ui.reduced as u64) << 1));
    bytes(&mut h, &ui.w.to_bits().to_le_bytes());
    bytes(&mut h, &ui.h.to_bits().to_le_bytes());
    for c in ui.focus.to_oklab() { bytes(&mut h, &c.to_bits().to_le_bytes()); }
    bytes(&mut h, s.session.as_ref().map(|x| x.user_id.as_str()).unwrap_or("").as_bytes());
    bytes(&mut h, s.session.as_ref().map(|x| x.server.as_str()).unwrap_or("").as_bytes());
    bytes(&mut h, &crate::scale().to_bits().to_le_bytes());
    mix(&mut h, s.offline as u64);
    bytes(&mut h, it.id.as_bytes());
    bytes(&mut h, it.kind.as_bytes());
    bytes(&mut h, it.title.as_bytes());
    bytes(&mut h, it.sub.as_bytes());
    pair_opt(&mut h, it.image.as_ref());
    pair_opt(&mut h, it.backdrop.as_ref());
    pair_opt(&mut h, it.logo.as_ref());
    bytes(&mut h, it.year.as_bytes());
    mix(&mut h, (it.played as u64) | ((it.favorite as u64) << 1)
        | ((it.can_delete as u64) << 2) | ((it.progress.is_some() as u64) << 3));
    bytes(&mut h, &it.position.to_bits().to_le_bytes());
    if let Some(p) = it.progress { bytes(&mut h, &p.to_bits().to_le_bytes()); }
    str_opt(&mut h, it.season_name.as_ref());
    str_opt(&mut h, it.image_hash.as_ref());
    str_opt(&mut h, it.backdrop_hash.as_ref());
    bytes(&mut h, it.original.as_bytes());
    str_opt(&mut h, it.series_id.as_ref());
    str_opt(&mut h, it.season_id.as_ref());
    pair_opt(&mut h, it.still.as_ref());
    str_opt(&mut h, it.still_hash.as_ref());
    let url = s.poster_url_w(it.image.as_ref(), card_w);
    let ready = url.as_ref().is_some_and(|u| s.images.get(u).is_some_and(|i| i.is_ready()));
    mix(&mut h, ready as u64);
    if let Some(u) = url { bytes(&mut h, u.as_bytes()); }
    let selected = s.selection.in_scope(sel_scope, &it.id);
    let targeted = !selected && crate::selection::menu_targets_card(s, sel_scope, &it.id);
    mix(&mut h, ((selected as u64) << 30) | ((targeted as u64) << 31));
    let flying = s.overlays.iter().any(|o| match o {
        crate::Overlay::Item(d) => d.from.as_ref().is_some_and(|f| f.page == page && f.card == it.id),
        _ => false,
    });
    mix(&mut h, (flying as u64) << 32);
    h
}

fn grid(s: &State, ui: &Ui, lib: &crate::api::Library, g: &Grid) -> El {
    // Auto-fill columns: as many ≥150 pt columns as fit, cards stretched to fill the row.
    let avail = ui.w - 2.0 * (PAD + INSET);
    let cols = ((avail + GAP) / (POSTER_W + GAP)).floor().max(2.0);
    let card_w = ((avail - (cols - 1.0) * GAP) / cols).floor();
    // The page is this grid's page scope for the poster↔detail handover (`poster`); a library
    // switch changes it, so the new grid's cards never match the old page's poster.
    let page = format!("grid/{}", lib.id);
    let sel_scope = crate::selection::grid_scope(&lib.id);
    // The grid is virtualized: a 500-title page mounts only the rows in view plus overscan
    // instead of ~2,000 nodes, so image arrivals, detail pages and fades commit in well under a
    // 120 Hz frame instead of re-building and re-laying out every card. Rows keep the same
    // keyed cards and motion as before; scrolling remounts cells through Rune's fast path.
    // A card's natural height: poster art, two 6 pt gaps, the title's 1 pt top/bottom padding
    // and one line each of BODY and SMALL (both truncate to a single line). Keep this exact so
    // it matches the live card height and the row gap stays GAP.
    let title_h = rune::text::measure("Ag", &[], BODY, None).1;
    let sub_h = rune::text::measure("Ag", &[], SMALL, None).1;
    let card_h = card_w * 1.5 + 6.0 + (title_h + 2.0) + 6.0 + sub_h;
    let ui_owned = ui.clone();
    let lib_key = lib.id.clone();
    let lib_key2 = lib.id.clone();
    let page_key = page.clone();
    let sel_key = sel_scope.clone();
    let count = g.items.len();
    // The row keys are the item ids, so their hash tells Rune when the keys can have changed:
    // otherwise every commit (an image arriving, a detail page opening) formatted every row's key
    // to compare it with the last commit's.
    let keys_version = {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        lib.id.hash(&mut h);
        for it in &g.items { it.id.hash(&mut h); }
        h.finish()
    };
    let grid_el = col().key(format!("grid/posters/{}", lib.id)).w_full().gap(GAP)
        .virtual_rows_version(keys_version)
        .virtual_grid_cols(cols as usize)
        .virtual_grid(count, (card_w, card_h),
            move |s: &State, i| {
                match s.grids.get(&lib_key) {
                    Some(Load::Ready(gg)) => gg.items.get(i)
                        .map(|it| format!("poster/{}", it.id))
                        .unwrap_or_else(|| format!("poster/i{i}")).into(),
                    _ => format!("poster/i{i}").into(),
                }
            },
            move |s: &State, i| {
                let Some(it) = s.grids.get(&lib_key2).and_then(|gl| match gl {
                    Load::Ready(gg) => gg.items.get(i),
                    _ => None,
                }) else { return el() };
                let version = card_version(s, &ui_owned, &lib_key2, it, card_w, &page_key, &sel_key);
                // A memo hit skips the card builder (and its image watcher), so keep the card's
                // watcher active explicitly: otherwise the image scheduler prunes it on the next
                // frame and drops the poster while it is still decoding.
                crate::images::mark_active(&format!("card/{}/{}", page_key, it.id));
                // The memo id is the card's own key: focus_return on Back and the card's
                // shared-element handoff address it as "poster/{id}", as before virtualization.
                memo(format!("poster/{}", it.id), version, || {
                    poster(s, &ui_owned, &lib_key2, it, card_w, Some(&page_key), &sel_key)
                        .motion(crate::filters::grid_move_motion(&ui_owned))
                        .reflow_motion(crate::filters::grid_move_motion(&ui_owned))
                        .transition(crate::filters::poster_motion(&ui_owned))
                })
            })
        .child_exit(crate::filters::poster_motion(ui));
    let active = s.filters.for_lib(&lib.id).is_active();
    let mut c = col().key(format!("grid/results/{}", lib.id)).w_full().gap(20.0);
    // Keep the grid row mounted when a filter leaves nothing, so departing cards play their
    // exit while the empty note fades in. The previous results stay visible (dimmed) while a
    // debounced query is on its way.
    let dim = s.filters.is_dim_loading(&lib.id);
    let body = el().key(format!("grid/body/{}", lib.id)).w_full().opacity(if dim { 0.55 } else { 1.0 })
        .transition(Transition::opacity().springs(springs()))
        .child(grid_el);
    if g.items.is_empty() {
        c = c.child(body);
        return c.child(if active { crate::filters::empty(s, ui, lib).key(format!("grid/empty/{}", lib.id)) } else {
            status(ui, "This library is empty.", false, crate::retry).key(format!("grid/empty/{}", lib.id))
        });
    }
    c = c.child(body);
    if g.items.len() < g.total {
        let tail = match &g.more {
            Some(Load::Failed(e)) => row().gap(12.0).items_center()
                .child(text(format!("Couldn't load more: {e}")).font(SMALL).color(ui.danger()))
                .child(button(ui, "more-retry", "Retry", false).h(30.0).on_press(|s: &mut State| crate::retry_more(s))),
            _ => row().child(text("Loading…").font(SMALL).color(ui.t.text_secondary)),
        };
        c = c.child(tail.key(format!("grid-tail/{}", lib.id)).self_center().py(12.0));
    }
    c
}

/// The shared-element id a card's picture and its detail page's poster both carry:
/// `plaque/{user}/{page}/{card}`, where `page` is the row or library the card sits on and `card`
/// is the card's own item id (not the page's: an episode card opens its series, whose poster it
/// shares). Scoped by user like Home's card ids, so switching profiles never hands a poster
/// across, and by page and card, so a tab or library switch, the same title in two rows, or two
/// episodes of one series in a row are never one handover.
fn plaque_id(who: &str, page: &str, card: &str) -> String { format!("plaque/{who}/{page}/{card}") }

/// A card. `page` is the page the card sits on (a Home row's title, or `grid/{library}`) and
/// names the shared-element id its picture shares with the item's detail poster; `None` for a
/// card that must not own one (the rows on a detail page share the tree with its own poster).
pub(crate) fn poster(s: &State, ui: &Ui, scope: &str, it: &Item, w: f32, page: Option<&str>, sel_scope: &str) -> El {
    let url = s.poster_url_w(it.image.as_ref(), w);
    card(s, ui, scope, it, w, w * 1.5, page, sel_scope, url, it.image_hash.as_ref(), &it.title, &it.title, &it.sub)
}

/// A landscape card (an episode's own still) sharing the same shared-element handover path as a
/// poster card: the source rectangle, matched id and hover/menu behaviour live in [`card`] only.
pub(crate) fn landscape_poster(s: &State, ui: &Ui, scope: &str, it: &Item, w: f32, page: Option<&str>, sel_scope: &str) -> El {
    let h = (w * 9.0 / 16.0).round();
    let url = s.still_url_w(it.still.as_ref().or(it.image.as_ref()), w);
    let hash = it.still_hash.as_ref().or(it.image_hash.as_ref());
    card(s, ui, scope, it, w, h, page, sel_scope, url, hash, &it.sub, &it.title, &it.sub)
}

#[allow(clippy::too_many_arguments)]
fn card(s: &State, ui: &Ui, scope: &str, it: &Item, w: f32, art_h: f32, page: Option<&str>, sel_scope: &str,
        url: Option<String>, hash: Option<&String>, fallback: &str, title: &str, sub: &str) -> El {
    let (card, hover, target) = (it.clone(), it.clone(), crate::card_menu::Target::item(it));
    let place = crate::card_menu::Place::Card(scope == crate::card_menu::CONTINUE_WATCHING);
    let selected = s.selection.in_scope(sel_scope, &it.id);
    let who = s.session.as_ref().map(|x| x.user_id.as_str()).unwrap_or_default();
    // Every card with a page scope (Home rows, library grids, genre/studio and person pages)
    // owns a plaque id scoped by that page and its own item id. While its detail page is on top
    // of the stack the source card keeps a transparent placeholder of the same size where its
    // picture was: that leaves the matched id to the detail page's poster and keeps the card's
    // text from collapsing under the fade, without painting a surface behind the flying poster.
    // Back mounts the picture again and the same handover reverses.
    let plaque = page.map(|page| plaque_id(who, page, &it.id));
    let flying = page.is_some_and(|page| s.overlays.iter().any(|o| match o {
        crate::Overlay::Item(d) => d.from.as_ref().is_some_and(|f| f.page == page && f.card == it.id),
        _ => false,
    }));
    let art = if flying {
        el().key(format!("plaque-gap/{}", it.id)).size(w, art_h)
    } else {
        let pic = picture(s, ui, format!("card/{}/{}", page.unwrap_or(scope), it.id), url, hash, fallback)
            .key(format!("plaque-pic/{}", it.id)).size(w, art_h).radius(8.0).clip_rounded(8.0)
            // Rune takes a flight's curve from the element that *arrives*: closing, that is this
            // picture, so it names the same spring the page's poster does. On the default reflow
            // spring the return is slower and stays lifted longer (`PLAQUE_SETTLE`).
            .matched_motion(if ui.reduced { Spring::NONE } else { FLY });
        match plaque { Some(id) => pic.matched(id), None => pic }
    };
    let source = page.map(|page| crate::CardSource { page: page.to_string(), card: it.id.clone() });
    let art = marks(ui, art, w, it.played, it.progress);
    let targeted = !selected && crate::selection::menu_targets_card(s, sel_scope, &it.id);
    let ring = crate::selection::outset_ring(ui, w, art_h, 8.0, selected, targeted);
    let title_w = (rune::text::measure(title, &[], BODY, None).0 + 12.0).min(w + 12.0);
    let title_el = row().key("poster/title").w_full().items_center()
        .child(el().key("poster-title").ml(-6.0).w(title_w).px(6.0).py(1.0)
            .child(text(title).font(BODY).color(ui.t.text).truncate()));
    let (scope_plain, id_plain) = (sel_scope.to_string(), it.id.clone());
    let (scope_toggle, id_toggle) = (sel_scope.to_string(), it.id.clone());
    let (scope_range, id_range) = (sel_scope.to_string(), it.id.clone());
    let (scope_range_add, id_range_add) = (sel_scope.to_string(), it.id.clone());
    let (scope_sec, target_sec) = (sel_scope.to_string(), target.clone());
    // Keyed by item id (never by row), so the same episode keeps one identity when it moves from
    // Next Up to Continue Watching. `home` adds the matching id that flies it between rows.
    col().key(format!("poster/{}", it.id)).motion(move_spring(ui))
        .role("button").label(title.trim()).focusable(true)
        .w(w).gap(6.0)
        .child(art)
        .child(ring)
        .child(title_el)
        .child(text(sub).key("poster/sub").font(SMALL).color(ui.t.text_secondary).truncate())
        .cursor(rune::Cursor::Pointer)
        // The detail page's backdrop starts loading while the pointer rests on the card.
        .on_hover(move |s: &mut State| crate::prefetch(s, &hover))
        .on_press(move |s: &mut State, tx: &mut Tx| {
            if crate::selection::click_plain(s, &scope_plain, &id_plain, tx) { return; }
            crate::open_from(s, &card, source.clone(), Some(tx))
        })
        .on_press_with(rune::Mods::CMD, move |s: &mut State, tx: &mut Tx| crate::selection::click_modified(s, &scope_toggle, &id_toggle, crate::selection::Modifier::Toggle, tx))
        .on_press_with(rune::Mods::SHIFT, move |s: &mut State, tx: &mut Tx| crate::selection::click_modified(s, &scope_range, &id_range, crate::selection::Modifier::Range, tx))
        .on_press_with(rune::Mods::CMD.union(rune::Mods::SHIFT), move |s: &mut State, tx: &mut Tx| crate::selection::click_modified(s, &scope_range_add, &id_range_add, crate::selection::Modifier::Range, tx))
        .on_secondary_press(move |s: &mut State, press: rune::PointerPress, tx: &mut Tx| crate::selection::card_secondary(s, target_sec.clone(), place, &scope_sec, press, tx))
        // A shelf viewport is exactly as tall as its cards, so the default outside ring is cut
        // top and bottom (and at the edges while a shelf scrolls). Draw the ring inset on the
        // poster art instead: a visual child painted last, so the picture never covers it and
        // the card's text keeps its focus look untouched.
        .child(el().absolute(0.0, 0.0).size(w, art_h).radius(8.0)
            .focus_ring(FOCUS_RING_W, -FOCUS_RING_W, ui.focus).inert().a11y_hidden())
}
/// A picture's progress bar (partly watched) or watched check, in its corner and foot.
pub(crate) fn marks(ui: &Ui, mut pic: El, w: f32, played: bool, progress: Option<f64>) -> El {
    if let Some(p) = progress.filter(|_| !played) {
        pic = pic
            .child(el().pin(Some(0.0), None, Some(0.0), Some(0.0)).h(4.0).fill(ui.t.edge))
            .child(el().pin(Some(0.0), None, None, Some(0.0)).h(4.0).w(w * p as f32).motion(move_spring(ui)).fill(ui.accent()));
    }
    if played {
        pic = pic.child(el().absolute(w - 30.0, 8.0).size(22.0, 22.0).radius(11.0).fill(ui.accent()).center()
            .label("Watched").child(icon(&icons::CHECK, 13.0).color(Color::srgb(0xffffff))));
    }
    pic
}

// ── Detail ───────────────────────────────────────────────────────────────────────────
//
// Nothing on this page moves while it loads: every block has its final size from the first
// frame (hero, title box, metadata and genre lines, a four-line overview, the Play button, the
// season picker, episode rows), and only what's inside crossfades when it arrives or changes.

const TITLE_BOX_H: f32 = 110.0;
const META_H: f32 = 20.0;
const GENRES_H: f32 = 26.0;
const OVERVIEW_LH: f32 = 21.0;
const OVERVIEW_LINES: usize = 4;
const PLAY_W: f32 = 300.0;
const PLAY_H: f32 = 40.0;
/// The action row's "…" button: square, the Download button's height and corner.
const MORE_KEY: &str = "detail/more";
const MORE_SIZE: f32 = 40.0;
const STILL_W: f32 = 240.0;
const STILL_H: f32 = 135.0;
const EP_ROW_H: f32 = STILL_H + 12.0;
/// Recommended posters and cast cards keep their size from the first frame, so the rows below
/// the episodes never shift while they load.
const REC_W: f32 = 132.0;
const REC_H: f32 = 246.0;
const CAST_W: f32 = 108.0;
const CAST_D: f32 = 76.0;

/// A crossfade between whatever `key` names: a new key fades in where the old one fades out.
pub(crate) fn swap(key: String, e: El) -> El {
    e.key(key).transition(Transition::opacity().springs(springs()))
}

/// A grey bar standing in for a line of text.
pub(crate) fn bar(ui: &Ui, w: f32, h: f32) -> El { el().w(w).h(h).radius(h / 2.0).fill(ui.t.control_track) }

fn detail(s: &State, ui: &Ui, d: &Detail) -> El {
    // The loading note and the detail body are separate keyed nodes, so the status's centred
    // rect is never reused for the page's top-aligned hero.
    let body = match &d.info {
        Load::Loading => status(ui, "Loading…", false, crate::retry_detail)
            .key("detail/status").transition(Transition::none()),
        Load::Failed(e) => failed(s, ui, e, crate::retry_detail)
            .key("detail/failed").transition(Transition::none()),
        Load::Ready(info) => {
            let mut c = col().key(format!("detail/body/{}", d.id)).w_full().child(hero(s, ui, d, info));
            if info.kind == "Series" {
                c = c.child(seasons(s, ui, d, info));
            }
            c.child(cast(s, ui, info)).child(recommendations(s, ui, d))
        }
    };
    let detail_label = match &d.info { Load::Ready(i) => i.title.clone(), _ => "Details".to_string() };
    let mut detail = el().key(format!("detail/{}", d.id)).role("region").label(detail_label)
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0)).fill(ui.t.card)
        // Focusable only for programmatic focus (Tab skips it), so opening a card announces the
        // page; closing returns focus to the card it was opened from.
        .focusable(true).tab_index(-1).no_focus_ring()
        .transition(Transition::none());
    if let Some(from) = &d.from {
        detail = detail.focus_return(format!("poster/{}", from.card));
    }
    // Settings and the player are drawn over the detail page, which stays mounted underneath so
    // it returns intact. Only the visible page may claim Escape; otherwise it would close the
    // show behind Settings or the player instead of that surface.
    let detail = if s.screen == Screen::Main && !s.player_visible() {
        detail.on_escape(|s: &mut State, _: &mut Tx| crate::close_detail(s))
    } else {
        detail.inert()
    };
    detail
        .child(col().key("detail/scroll").w_full().h_full().scroll(ScrollSpec::default()).scroll_margin(4.0)
            .on_scroll_offset(|pos| crate::images::note_scroll_y(pos.offset[1]))
            .child(body.pb(40.0)))
}

/// A labelled, horizontally scrolling shelf. The viewport spans the page edge to edge and the
/// strip carries the 32 pt inset itself, so the first card starts exactly on the title's left
/// edge at rest, the row scrolls out under both panel edges, and the scroll origin is never
/// in doubt. It takes the cards' natural height, so every section keeps the same 28 pt spacing
/// (no reserved scrollbar/hover room as layout).
fn shelf(ui: &Ui, key: &str, label: &str, body: El) -> El {
    col().w_full().pt(28.0).gap(12.0)
        .child(text(label).font(H2).color(ui.t.text).px(32.0))
        .child(el().key(format!("detail/{key}/row")).w_full().scroll_x().child(body.px(32.0)))
}

/// The bottom "More Like This" row: the same poster cards as Home, with their hover prefetch
/// and right-click menu. Grey stand-ins hold the row's height only while the server answers.
fn recommendations(s: &State, ui: &Ui, d: &Detail) -> El {
    let t = &ui.t;
    // It's a server-side shelf of other titles, and offline there are no other titles: leave it
    // out rather than put a note or an error on the page.
    if s.offline { return el(); }
    // One poster card's natural height, the same formula as the library grid: art, two 6 pt
    // gaps, the title's 1 pt padding and a single line each of BODY and SMALL (both truncate).
    let title_h = rune::text::measure("Ag", &[], BODY, None).1;
    let sub_h = rune::text::measure("Ag", &[], SMALL, None).1;
    let rec_h = REC_W * 1.5 + 6.0 + (title_h + 2.0) + 6.0 + sub_h;
    let placeholders = || (0..6).fold(row().gap(16.0), |r, i| {
        r.child(col().key(format!("similar/wait/{i}")).w(REC_W).h(rec_h).gap(6.0)
            .child(el().size(REC_W, REC_W * 1.5).radius(8.0).fill(t.control_track))
            .child(bar(ui, REC_W * 0.85, 10.0))
            .child(bar(ui, REC_W * 0.5, 9.0)))
    });
    let (key, strip) = match &d.similar {
        Load::Failed(e) => ("failed".to_string(), row().w_full().min_h(REC_H).gap(10.0).items_center()
            .child(text(format!("Couldn't load recommendations: {e}")).font(SMALL).color(ui.danger()))
            .child(button(ui, "similar-retry", "Retry", false).h(30.0).on_press(|s: &mut State| crate::retry_similar(s)))),
        Load::Loading => ("wait".to_string(), placeholders()),
        Load::Ready(list) if list.is_empty() => return el(),
        Load::Ready(list) => {
            // The shelf is horizontally virtualized: only the cards in the horizontal viewport
            // plus overscan mount, so opening a detail page (or jumping to the bottom) mounts
            // real cards immediately without building all 24 cards at once. Scrolling the strip
            // remounts its cards through Rune's fast path.
            let count = list.len();
            let detail_id = d.id.clone();
            let detail_key = detail_id.clone();
            let ui_owned = ui.clone();
            let sel_scope = crate::selection::similar_scope(&d.id);
            let sel_key = sel_scope.clone();
            let strip = row().key("similar/cols").h(rec_h).gap(16.0).px(32.0)
                .virtual_overscan(0.5, 0.25)
                .virtual_cols(count, REC_W,
                    move |s: &State, i| {
                        match s.item_page(&detail_key).map(|d| &d.similar) {
                            Some(Load::Ready(list)) => list.get(i)
                                .map(|it| format!("poster/{}", it.id))
                                .unwrap_or_else(|| format!("poster/i{i}")).into(),
                            _ => format!("poster/i{i}").into(),
                        }
                    },
                    move |s: &State, i| {
                        let Some(it) = s.item_page(&detail_id).and_then(|d| match &d.similar {
                            Load::Ready(list) => list.get(i),
                            _ => None,
                        }) else { return el() };
                        poster(s, &ui_owned, "similar", it, REC_W, None, &sel_key)
                    });
            (format!("list-{}-{}", list.len(), list.first().map(|i| i.id.as_str()).unwrap_or_default()), strip)
        }
    };
    shelf(ui, "similar", "More Like This", swap(format!("similar/{key}"), strip))
}

/// The bottom "Cast & Crew" row, from the item's `People`: actors first, then directors,
/// writers and the rest, in Jellyfin's order.
fn cast(s: &State, ui: &Ui, info: &Info) -> El {
    let rank = |p: &Person| match p.kind.as_str() { "Actor" => 0, "Director" => 1, "Writer" => 2, _ => 3 };
    let mut people: Vec<&Person> = info.people.iter().collect();
    people.sort_by_key(|p| rank(p));
    people.truncate(24);
    if people.is_empty() { return el(); }
    let strip = people.iter().fold(row().gap(14.0), |r, p| r.child(person_card(s, ui, p, &info.id)));
    shelf(ui, "cast", "Cast & Crew", swap("cast/list".into(), strip))
}

/// A round avatar with the person's initial when Jellyfin has no picture, their name and role.
/// Pressing it opens the person page, handing the headshot over to the page's portrait.
fn person_card(s: &State, ui: &Ui, p: &Person, detail_id: &str) -> El {
    let t = &ui.t;
    let key = format!("cast/{}:{}", p.id, p.role.as_deref().unwrap_or_default());
    let who = s.session.as_ref().map(|x| x.user_id.as_str()).unwrap_or_default();
    let flying = crate::hubs::person_flying_from(s, detail_id, &key);
    let pic = if flying {
        // Same transparent placeholder as a card's picture: the portrait flies over, so the
        // source slot must keep its size without painting a surface behind it.
        el().key(format!("cast-gap/{key}")).size(CAST_D, CAST_D)
    } else {
        let morph = crate::hubs::cast_morph_id(who, detail_id, &key);
        picture(s, ui, format!("person/{key}"), s.avatar_url_w(p.image.as_ref(), CAST_D), None, &p.name)
            .key(format!("cast-pic/{key}"))
            .size(CAST_D, CAST_D).radius(CAST_D / 2.0).clip_rounded(CAST_D / 2.0)
            .matched(morph).matched_motion(if ui.reduced { Spring::NONE } else { FLY })
    };
    let target = p.clone();
    let detail = detail_id.to_string();
    let card_key = key.clone();
    let mut c = col().key(key.clone()).role("button").label(p.name.as_str()).focusable(true)
        .w(CAST_W).gap(6.0).items_center().cursor(rune::Cursor::Pointer)
        .hover_brightness(1.12)
        .focus_ring(FOCUS_RING_W, -FOCUS_RING_W, ui.focus)
        .on_press(move |s: &mut State, tx: &mut Tx| {
            let from = crate::hubs::CastSource { detail_id: detail.clone(), card_key: card_key.clone() };
            crate::hubs::open_person(s, &target, Some(from), Some(tx));
        });
    c = c.child(pic);
    c = c.child(text(p.name.as_str()).font(SMALL).color(t.text).wrap().max_lines(2).center());
    let sub = p.role.as_deref().filter(|r| !r.is_empty())
        .or_else(|| (!p.kind.is_empty()).then_some(p.kind.as_str()));
    if let Some(sub) = sub {
        c = c.child(text(sub).font(SMALL).color(t.text_secondary).wrap().max_lines(2).center());
    }
    c
}

/// A small clickable genre/studio chip in the detail hero.
fn hero_chip(ui: &Ui, key: String, label: &str, glyph: Option<&'static Icon>, on_press: impl Fn(&mut State, &mut Tx) + 'static) -> El {
    let t = &ui.t;
    row().key(key).role("button").label(label).focusable(true).h(24.0).px(9.0).gap(5.0).items_center()
        .radius(7.0).fill(t.control_track).hover_fill(t.hover).cursor(rune::Cursor::Pointer)
        .focus_ring(FOCUS_RING_W, -FOCUS_RING_W, ui.focus)
        .children(glyph.map(|g| icon(g, 11.0).color(t.text_secondary).a11y_hidden()))
        .child(text(label).font(SMALL).color(t.text))
        .on_press(move |s: &mut State, tx: &mut Tx| on_press(s, tx))
}

fn hero(s: &State, ui: &Ui, d: &Detail, info: &Info) -> El {
    let t = &ui.t;
    // The same height whether or not a backdrop exists or has arrived.
    let hero_h = (ui.w * 9.0 / 16.0).clamp(320.0, 520.0);
    // The page sits in the inset panel: the hero runs its full width, not the window's.
    let hero_w = (ui.w - 2.0 * INSET).max(0.0);
    let ready = |url: Option<String>| url.and_then(|u| s.images.get(&u)).filter(|i| i.is_ready());
    // The full backdrop, else the small one fetched first (or while hovering the card).
    let full = s.backdrop_url_w(info.backdrop.as_ref(), ui.w);
    let low = s.backdrop_low_url(info.backdrop.as_ref());
    let logo = s.logo_url_w(info.logo.as_ref(), 360.0);
    let hero_urls: Vec<String> = [low.clone(), full.clone(), logo.clone()].into_iter().flatten().collect();
    let mut stage = el().key("detail/hero").w_full().h(hero_h).fill(t.control_track);
    // BlurHash, then the small backdrop, then the full one: each fades in over the last. The
    // blur decodes at the backdrop's own aspect and takes the same focal crop as the pictures
    // arriving over it, so the crossfade stays a crossfade (no apparent zoom or vertical jump).
    if let Some(b) = backdrop_blur(s, info.backdrop_hash.as_ref()) {
        stage = stage.child(backdrop_layer(&b, hero_w, hero_h)
            .key("hero/blur").pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0)));
    }
    // Each stage is its own element, pinned to the same box and cropped the same way, so the
    // small and full backdrops crossfade in place: the small one stays under the full one until
    // it fades out, and neither ever changes size or position.
    for (stage_key, url) in [("hero/low", low), ("hero/full", full)] {
        if let Some(img) = ready(url.clone()) {
            let url = url.unwrap_or_default();
            stage = stage.child(backdrop_layer(img, hero_w, hero_h)
                .key(format!("{stage_key}/{url}")).pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0)).transition(image_fade()));
        }
    }
    // The same visibility watcher and priority queue as every other picture: the hero's low,
    // full and logo images are scheduled when the hero is on screen, at the right sizes.
    let stage = if hero_urls.is_empty() { stage } else {
        crate::images::attach_watch(stage, &format!("detail/{}/hero", d.id), &hero_urls, ui.w, ui.h)
    };
    // The scrim and the poster/title row are keyed: the blurred, small and full backdrops mount
    // between them over the first frames, and unkeyed children are matched by position, so the
    // scrim would be handed an image layer's `image_fade()` transition (and an image layer the
    // scrim's gradient) each time one arrives — the dark gradient then appears to fade and
    // flicker a few times as the page opens. Keys keep every painting layer on its own node.
    // The gradient's stops stay mapped to the image band's own height; only the final stop is
    // carried through the extra bleed below it, so the opaque end is unchanged.
    let scrim_stop = hero_h / (hero_h + HERO_SCRIM_BLEED);
    let scrim = el().key("hero/scrim").pin(Some(0.0), Some(0.0), Some(0.0), Some(-HERO_SCRIM_BLEED))
        .transition(Transition::none())
        .linear_gradient(std::f32::consts::PI, [
            (0.0, t.card.alpha(0.0)),
            (0.55 * scrim_stop, t.card.alpha(0.55)),
            (scrim_stop, t.card),
            (1.0, t.card),
        ]);

    // Title box: the logo once decoded, else the name, in a box of one height.
    let title = match ready(logo) {
        Some(img) => swap("title/logo".into(), el().w(360.0).h(TITLE_BOX_H).pixels_fit(img.pixels(), SurfaceFit::Fit)
            .surface_anchor(rune::Align::Start, rune::Align::End).label(info.title.as_str())),
        None => swap("title/text".into(), text(info.title.as_str()).font(HERO).color(t.text).wrap().max_lines(2).max_w(720.0)),
    };
    let title_box = col().key("detail/title").w_full().h(TITLE_BOX_H).justify_end().child(title);

    let mut meta: Vec<String> = Vec::new();
    if !info.year.is_empty() { meta.push(info.year.clone()); }
    if let Some(r) = &info.rating { meta.push(r.clone()); }
    if let Some(r) = &info.runtime { meta.push(r.clone()); }
    if let Some(Load::Ready(list)) = &d.seasons {
        meta.push(if list.len() == 1 { "1 season".into() } else { format!("{} seasons", list.len()) });
    }
    // The community rating ends the line: only its "★" is gold, the digits and the rest stay
    // secondary. One text, so it still truncates as a whole, with the gold span over the glyph
    // alone (never the score); the space after it is the text's own, so no gap is added.
    let mut meta = meta.join("  ·  ");
    let star_span = info.score.map(|score| {
        if !meta.is_empty() { meta.push_str("  ·  "); }
        let at = meta.len();
        meta.push('★');
        let span = Span::new(at, meta.len()).color(gold());
        meta.push_str(&format!(" {score:.1}"));
        span
    });
    let meta_line = el().key("detail/meta").w_full().h(META_H).items_center().child(if d.partial && meta.is_empty() {
        swap("meta/wait".into(), bar(ui, 160.0, 10.0))
    } else {
        let mut line = text(meta.as_str()).font(BODY).color(t.text_secondary).truncate();
        if let Some(span) = star_span { line = line.spans([span]); }
        swap(format!("meta/{meta}"), line)
    });
    let genre_line = el().key("detail/genres").w_full().h(GENRES_H).items_center().child(if d.partial {
        swap("genres/wait".into(), bar(ui, 110.0, 10.0))
    } else if info.genres.is_empty() && info.studios.is_empty() {
        el()
    } else {
        let mut chips = row().gap(6.0).items_center();
        for g in &info.genres {
            let name = g.clone();
            chips = chips.child(hero_chip(ui, format!("genre/{g}"), g, None, move |s, tx| {
                crate::hubs::open_hub(s, crate::api::HubKind::Genre, name.clone(), Some(tx));
            }));
        }
        let hub_kind = if info.kind == "Series" { crate::api::HubKind::Network } else { crate::api::HubKind::Studio };
        let studio_glyph = if info.kind == "Series" { &icons::TV } else { &icons::FILM };
        for st in &info.studios {
            let name = st.clone();
            chips = chips.child(hero_chip(ui, format!("studio/{st}"), st, Some(studio_glyph), move |s, tx| {
                crate::hubs::open_hub(s, hub_kind, name.clone(), Some(tx));
            }));
        }
        let key = format!("genres/{}/{}", info.genres.join("|"), info.studios.join("|"));
        swap(key, el().w_full().h(GENRES_H).scroll_x().child(chips))
    });

    // The card picture with the same id has just left the page behind this one (`poster` draws
    // its grey fill there while this page is open), so Rune starts this poster exactly where that
    // picture was and springs it here — and, closing, hands it back to the card the same way.
    // Both are 2:3 and radius 8, so there is no corner or crop pop at either end.
    let who = s.session.as_ref().map(|x| x.user_id.as_str()).unwrap_or_default();
    // Key the poster to the exact card that opened the page: for an episode that is the episode
    // card's id, even though this page is its series (the card shows the series poster too).
    let plaque = match &d.from {
        Some(from) => plaque_id(who, &from.page, &from.card),
        None => plaque_id(who, "-", &d.id),
    };
    let poster = picture(s, ui, format!("detail/{}/poster", d.id), s.poster_url_w(info.poster.as_ref(), 140.0), info.poster_hash.as_ref(), &info.title)
        .key("detail/poster")
        .size(140.0, 210.0).radius(8.0).clip_rounded(8.0)
        // The shared id lives on the poster only while it is in the viewport. Scrolled out of
        // view, the last frame before a close carries no id (this observer re-runs the view on
        // the crossing), so going back has no partner to fly from and the page just crossfades;
        // starting a flight from the poster's off-screen rect is what sent the card in from
        // above the window. A partly visible poster still intersects, so it still flies.
        .on_intersection(IntersectionSpec::new(), |s: &mut State, e, _| s.plaque_onscreen = e.is_intersecting);
    let poster = if s.plaque_onscreen { poster.matched(plaque).matched_motion(if ui.reduced { Spring::NONE } else { FLY }) } else { poster };
    let block = col().gap(10.0).shrink().grow(1.0).min_w(0.0).child(title_box).child(meta_line).child(genre_line);
    let over = row().key("hero/over").pin(Some(32.0), None, Some(32.0), Some(24.0)).gap(24.0).items_end().child(poster).child(block);

    col().w_full().gap(18.0)
        .child(stage.child(scrim).child(over))
        // Every button is mounted from the first frame at its final width, and nothing in the
        // row animates its layout: the Download button waits disabled while the item's details
        // (or the connection) arrive, so "…" never slides to make room for it.
        .child(row().key("detail/actions").px(32.0).gap(10.0).items_center().instant_changes()
            .child(play_button(s, ui, d, info))
            .children({
                #[cfg(not(any(target_arch = "wasm32", target_os = "ios")))]
                let b = (info.kind != "Series").then(|| crate::downloads_view::movie_button(s, ui, info, !d.partial && !s.offline));
                #[cfg(any(target_arch = "wasm32", target_os = "ios"))]
                let b = None;
                b
            })
            .child(more_button(ui, info)))
        .child(overview(s, ui, d, info))
}

/// Four lines tall whatever is known: grey lines until the text arrives, then the text,
/// clamped and selectable (drag, double-click, ⌘C). "Show more"/"Show less" below the paragraph
/// opens the rest (the only time the page below it moves); the paragraph itself is not a click
/// target, so selecting a word never toggles it. Offline an unsaved overview isn't waited for:
/// the block is left out.
fn overview(s: &State, ui: &Ui, d: &Detail, info: &Info) -> El {
    let t = &ui.t;
    if s.offline && info.overview.is_empty() { return el(); }
    let reserved = OVERVIEW_LH * OVERVIEW_LINES as f32;
    let mut boxed = el().key("detail/overview").w_full().max_w(820.0 + 64.0).px(32.0);
    if d.partial {
        boxed = boxed.h(reserved);
    } else if d.overview_open {
        boxed = boxed.min_h(reserved);
    }
    let content = if d.partial {
        let mut lines = col().gap(OVERVIEW_LH - 10.0).pt(5.0);
        for w in [0.95f32, 0.9, 0.97, 0.6] { lines = lines.child(bar(ui, 700.0 * w, 10.0)); }
        swap("overview/wait".into(), lines)
    } else {
        let mut txt = text(info.overview.as_str()).font(BODY.lh(OVERVIEW_LH)).color(t.text).wrap().w_full()
            .selectable(true).selection_color(t.text.alpha(0.22));
        if !d.overview_open { txt = txt.max_lines(OVERVIEW_LINES); }
        swap(format!("overview/{}", info.overview.len()), txt)
    };
    let mut c = col().w_full().max_w(820.0 + 64.0).gap(6.0).child(boxed.child(content));
    // Long enough to be clamped: offer the rest as its own button, so the selectable paragraph
    // keeps the I-beam and a click on it never presses anything.
    if !d.partial && info.overview.len() > 380 {
        let label = if d.overview_open { "Show less" } else { "Show more" };
        c = c.child(row().px(32.0).child(text(label).key("detail/overview/more")
            .role("button").label(label).focusable(true).cursor(rune::Cursor::Pointer)
            .font(SMALL).color(t.text_secondary).hover_brightness(1.25)
            .on_press(|s: &mut State| crate::toggle_overview(s))));
    }
    c
}

/// Play / Resume, always there at one size: greyed while what it would play isn't known yet
/// (the item, or the picked season's episodes), its words crossfading when they change.
fn play_button(_s: &State, ui: &Ui, d: &Detail, info: &Info) -> El {
    let t = &ui.t;
    let target = if info.kind == "Series" {
        let (eps, stale) = shown_episodes(d);
        eps.and_then(|eps| {
            let e = eps.iter().find(|e| !e.played && e.resume > 0.0).or_else(|| eps.iter().find(|e| !e.played)).or(eps.first())?;
            let se = match (e.season, e.number) { (Some(a), Some(b)) => format!(" S{a}:E{b}"), (_, Some(b)) => format!(" E{b}"), _ => String::new() };
            Some((e.id.clone(), info.title.clone(), e.title.clone(), if e.played { 0.0 } else { e.resume }, se, stale))
        })
    } else {
        Some((info.id.clone(), info.title.clone(), info.year.clone(), info.resume, String::new(), d.partial))
    };
    let label = match &target {
        Some((_, _, _, resume, what, _)) if *resume > 0.0 => format!("Resume{what} from {}", crate::playback::clock(*resume)),
        Some((_, _, _, _, what, _)) => format!("Play{what}"),
        None => "Play".into(),
    };
    let enabled = matches!(&target, Some(t) if !t.5);
    let words = swap(format!("play/{label}"), labelled(Some(&icons::PLAY), &label, BUTTON, t.bg).max_w(PLAY_W - 28.0));
    let b = el().key("play").role("button").label(label.as_str()).focusable(enabled)
        .w(PLAY_W).h(PLAY_H).center().radius(8.0)
        .fill(if enabled { t.text } else { t.text.alpha(0.35) })
        .child(words);
    let hint = match info.kind.as_str() {
        "Series" => crate::series_prefs::ChoiceHint::Series(info.id.clone()),
        "Episode" => crate::series_prefs::ChoiceHint::Unknown,
        _ => crate::series_prefs::ChoiceHint::Item,
    };
    match target.filter(|_| enabled) {
        Some((id, title, sub, resume, _, _)) => b.hover_fill(t.text.alpha(0.85)).cursor(rune::Cursor::Pointer)
            .on_press(move |s: &mut State| crate::playback::play_with_hint(s, id.clone(), title.clone(), sub.clone(), resume, hint.clone())),
        None => b,
    }
}

/// The item's own actions as a dropdown: the square "…" after the last action button, in the
/// Download button's fill, height and corner. The menu shares the cards' rows and actions, with
/// the card-only navigation and the action row's own Play / Download left out.
fn more_button(ui: &Ui, info: &Info) -> El {
    let t = &ui.t;
    let target = crate::card_menu::Target::detail(info);
    el().key(MORE_KEY).role("button").label("More actions").help("More actions").focusable(true)
        .size(MORE_SIZE, MORE_SIZE).center().radius(8.0)
        .fill(t.control_off).hover_fill(t.control_track).cursor(rune::Cursor::Pointer)
        .child(icon(&icons::MORE, 16.0).color(t.text).a11y_hidden())
        .on_press(move |s: &mut State, tx: &mut Tx| crate::card_menu::open_button(s, target.clone(), MORE_KEY, tx))
}

/// The picked season's episodes, or — while they load — the season shown before (stale).
fn shown_episodes(d: &Detail) -> (Option<&Vec<Episode>>, bool) {
    let ready = |id: &Option<String>| match id.as_ref().and_then(|id| d.episodes.get(id)) { Some(Load::Ready(e)) => Some(e), _ => None };
    match ready(&d.season) {
        Some(e) => (Some(e), false),
        None => (ready(&d.prev_season), true),
    }
}

/// The kit's inner scroll viewport key for the season picker (`SegmentedControl` keys its
/// chevroned viewport `segments` inside `ScrollOverflow`'s `segments-overflow` wrapper, under
/// this picker's `seasons/list` swap), scoped so it never resolves the titlebar tabs' own
/// `segments` viewport.
const SEASON_SCROLL_KEY: &str = "seasons/list/segments-overflow/segments";

/// The matched `SegmentedControl::fit()` geometry the season picker lays out: the groove inset,
/// each equal segment's width (the widest label plus its padding), the gap between segments and
/// the total content width. Mirrors the kit's `resolve_width` + `control` for plain text segments.
fn season_segment_geometry(k: &Kit, names: &[&str]) -> (f32, f32, f32, f32) {
    let m = crate::segmented::metrics(k);
    let font = TextStyle { line_height: k.text_size(13.0), ..k.ty.ui };
    let inset = m.inset.min(m.height / 2.0);
    let seg_w = names.iter().map(|l| {
        let label = if l.is_empty() { 0.0 } else { rune::text::measure(l, &[], font, None).0 };
        2.0 * m.padding_x + label
    }).fold(0.0, f32::max);
    let n = names.len() as f32;
    let content_w = 2.0 * inset + n * seg_w + (n - 1.0).max(0.0) * m.gap;
    (inset, seg_w, m.gap, content_w)
}

/// The horizontal scroll offset that centres segment `at` in a viewport `viewport_w` wide when it
/// fits, clamped to the content's ends (so early seasons start at 0 and late ones end at max).
fn season_picker_offset(inset: f32, seg_w: f32, gap: f32, content_w: f32, n: usize, at: Option<usize>, viewport_w: f32) -> f32 {
    let Some(i) = at.filter(|&i| i < n) else { return 0.0 };
    let chip_mid = inset + i as f32 * (seg_w + gap) + seg_w * 0.5;
    let max = (content_w - viewport_w).max(0.0);
    (chip_mid - viewport_w * 0.5).clamp(0.0, max)
}

fn seasons(s: &State, ui: &Ui, d: &Detail, info: &Info) -> El {
    let t = &ui.t;
    // Offline, the seasons and episodes below come from the downloads. A show with nothing
    // downloaded says so plainly instead of showing an empty picker and page. (Not on the web:
    // there are no downloads, so the app never goes offline.)
    if crate::DOWNLOADS && s.offline {
        let empty = match &d.seasons { None => true, Some(Load::Ready(list)) => list.is_empty(), _ => false };
        if empty {
            return col().w_full().px(32.0).pt(28.0).gap(6.0)
                .child(text("No downloaded episodes").font(H2).color(t.text))
                .child(text("This show's episodes appear here when you download them; until then they're on the Downloads page.").font(SMALL).color(t.text_secondary).wrap());
        }
    }
    let track_h = crate::segmented::track_height(&ui.k);
    let picker = el().key("detail/seasons").w_full().min_h(track_h).child(match &d.seasons {
        // A bar of the control's own height, centred in the track's reserved row.
        None | Some(Load::Loading) => swap("seasons/wait".into(), row().h(track_h).items_center()
            .child(bar(ui, 92.0, track_h - 2.0 * crate::segmented::TRACK_PAD))),
        Some(Load::Failed(e)) => swap("seasons/failed".into(), row().h(track_h).gap(10.0).items_center()
            .child(text(e.as_str()).font(SMALL).color(ui.danger()))
            .child(button(ui, "seasons-retry", "Retry", false).h(26.0).on_press(|s: &mut State| crate::retry_detail(s)))),
        // The kit's segmented control on a recessed track of the window's deep background (the
        // titlebar's colour): its raised pill slides to the picked season, and the row scrolls
        // sideways to keep it in sight when there are many. The track's corners are the pill's
        // radius plus the padding, so the two roundings stay concentric.
        Some(Load::Ready(list)) => {
            let layout_id = d.id.clone();
            let names: Vec<&str> = list.iter().map(|x| x.name.as_str()).collect();
            let ids: Vec<String> = list.iter().map(|x| x.id.clone()).collect();
            let at = d.season.as_ref().and_then(|id| ids.iter().position(|x| x == id));
            let picked_id = at.and_then(|i| ids.get(i)).cloned().unwrap_or_default();
            let (inset, seg_w, gap, content_w) = season_segment_geometry(&ui.k, &names);
            let count = names.len();
            // The detail panel's picker track is the window minus the panel inset and the
            // section's 32 pt side padding; its inner scroll viewport minus the track padding.
            // The layout callback below corrects this from the real rect on first layout/resize.
            let viewport_est = (ui.w - 2.0 * (INSET + 32.0 + crate::segmented::TRACK_PAD)).max(0.0);
            let mut track = crate::segmented::picker(ui, "seasons/track", "Seasons", &names, at, false,
                move |s: &mut State, i: usize, _: &mut Tx| {
                    if let Some(id) = ids.get(i) {
                        if s.top_item().and_then(|d| d.season.as_ref()) != Some(id)
                            && let Some(d) = s.top_item_mut() {
                            d.season_scroll_animate = true;
                        }
                        crate::pick_season(s, id.clone(), false);
                    }
                });
            // Align the picked chip on mount and whenever the selection changes (an external pick,
            // or the picker opening after seasons arrive): instant on open, gliding on a pick.
            let align = el().key(format!("seasons/align/{at:?}/{picked_id}"))
                .absolute(0.0, 0.0).size(0.0, 0.0).a11y_hidden()
                .on_mount(move |s: &mut State, tx: &mut Tx| {
                    let animate = s.top_item_mut().is_some_and(|d| {
                        let a = d.season_scroll_animate;
                        d.season_scroll_animate = false;
                        a
                    });
                    let viewport_w = s.top_item().and_then(|d| d.season_scroll_w).unwrap_or(viewport_est);
                    let x = season_picker_offset(inset, seg_w, gap, content_w, count, at, viewport_w);
                    if animate {
                        tx.scroll_to(SEASON_SCROLL_KEY, x, 0.0);
                    } else {
                        tx.scroll_to_x(SEASON_SCROLL_KEY, x);
                    }
                    tx.live_only();
                });
            track = track
                .child(align)
                // A new viewport width (first layout, window resize) re-centres the picked chip
                // from the real rect; moves alone (the page scrolling) keep the user's offset.
                .on_layout_tx(move |s: &mut State, r: [f32; 4], tx: &mut Tx| {
                    let viewport_w = (r[2] - 2.0 * crate::segmented::TRACK_PAD).max(0.0);
                    let changed = s.item_page_mut(&layout_id).is_some_and(|d| {
                        let changed = d.season_scroll_w != Some(viewport_w);
                        d.season_scroll_w = Some(viewport_w);
                        changed
                    });
                    if changed {
                        let x = season_picker_offset(inset, seg_w, gap, content_w, count, at, viewport_w);
                        tx.scroll_to_x(SEASON_SCROLL_KEY, x);
                    }
                    tx.live_only();
                });
            swap("seasons/list".into(), track)
        }
    });
    let (shown, stale) = shown_episodes(d);
    let failed = match d.season.as_ref().and_then(|id| d.episodes.get(id)) { Some(Load::Failed(e)) => Some(e.clone()), _ => None };
    let (eps_key, eps) = match (shown, failed) {
        (_, Some(e)) => ("eps/failed".to_string(), col().w_full().h(EP_ROW_H).center().gap(10.0)
            .child(text(e).font(SMALL).color(ui.danger()))
            .child(button(ui, "eps-retry", "Retry", false).h(30.0).on_press(|s: &mut State| crate::retry_detail(s)))),
        (Some(list), None) if list.is_empty() => (format!("eps/empty/{}", d.season.clone().unwrap_or_default()),
            el().w_full().h(EP_ROW_H).center()
                .child(text("No episodes.").font(SMALL).color(t.text_secondary))),
        (Some(list), None) => {
            // The season before stays, dimmed and still, until the picked one arrives.
            let key = if stale { d.prev_season.clone() } else { d.season.clone() }.unwrap_or_default();
            let season = if stale { d.prev_season.clone() } else { d.season.clone() };
            let mut c = list.iter().fold(col().w_full().gap(18.0), |c, e| c.child(episode(s, ui, e, info, season.clone())));
            if stale { c = c.opacity(0.45).inert(); }
            (format!("eps/{key}"), c)
        }
        (None, None) => ("eps/wait".to_string(), (0..3).fold(col().w_full().gap(18.0), |c, i| c.child(episode_placeholder(ui, i)))),
    };
    // Downloading seasons needs the server; offline the downloaded ones are already here.
    // The web build has no downloads at all, so the control isn't offered there either.
    #[cfg(not(any(target_arch = "wasm32", target_os = "ios")))]
    let season_button = if s.offline { el() } else {
        match (&d.info, d.season.as_ref().and_then(|id| d.episodes.get(id))) {
            (Load::Ready(info), Some(Load::Ready(eps))) if !eps.is_empty() => crate::downloads_view::season_button(s, ui, info, d.season.clone(), eps),
            // No season to download (failed seasons, an empty show, or an empty season): no slot.
            (_, Some(Load::Ready(_) | Load::Failed(_))) => el(),
            (_, None) => match &d.seasons {
                Some(Load::Failed(_)) => el(),
                Some(Load::Ready(list)) if list.is_empty() => el(),
                // Still loading the seasons: hold the button's place with its disabled state
                // so the real one replaces it in place.
                _ => crate::downloads_view::season_button_disabled(ui),
            },
            // Still loading the picked season's episodes: same disabled slot.
            _ => crate::downloads_view::season_button_disabled(ui),
        }
    };
    #[cfg(any(target_arch = "wasm32", target_os = "ios"))]
    let season_button = el();
    // Smart Downloads opt-in for this show, beside Download Season (lab-gated, online only).
    #[cfg(not(any(target_arch = "wasm32", target_os = "ios")))]
    let smart_button = if s.offline || !crate::labs::enabled(s, crate::labs::Lab::SmartDownloads) {
        el()
    } else {
        crate::smart_downloads::detail_button(s, ui, info)
    };
    #[cfg(any(target_arch = "wasm32", target_os = "ios"))]
    let smart_button = el();
    // Offline the list is only what's downloaded, so the header says so: the titlebar's badge
    // without its Refresh (that stays in the titlebar and on the Downloads page).
    #[cfg(not(any(target_arch = "wasm32", target_os = "ios")))]
    let offline = s.offline.then(|| crate::downloads_view::offline_badge_only(ui).key("detail/offline")
        .label("Offline: only downloaded episodes").help("Only downloaded episodes are listed offline"));
    #[cfg(any(target_arch = "wasm32", target_os = "ios"))]
    let offline: Option<El> = None;
    col().w_full().px(32.0).pt(28.0).gap(18.0)
        .child(row().key("episodes/actions").w_full().min_h(32.0).items_center().gap(12.0).instant_changes()
            .child(text("Episodes").font(H2).color(t.text).grow(1.0))
            .child(smart_button)
            .child(season_button)
            .children(offline))
        .child(picker)
        .child(crate::segmented::swipe_page(ui, "detail/episodes", eps_key, d.season_dir, eps))
}

/// An episode row's shape, with grey where its picture and words will be.
fn episode_placeholder(ui: &Ui, i: usize) -> El {
    row().key(format!("eps/wait/{i}")).w_full().h(EP_ROW_H).padding(6.0).gap(16.0)
        .child(el().size(STILL_W, STILL_H).radius(6.0).fill(ui.t.control_track))
        .child(col().gap(10.0).pt(4.0).child(bar(ui, 220.0, 12.0)).child(bar(ui, 90.0, 9.0)).child(bar(ui, 380.0, 9.0)))
}

fn episode(s: &State, ui: &Ui, e: &Episode, info: &Info, season_id: Option<String>) -> El {
    let series = info.title.as_str();
    let t = &ui.t;
    let (w, h) = (STILL_W, STILL_H);
    let sel_scope = crate::selection::episodes_scope(&info.id, season_id.as_deref().unwrap_or(""));
    let selected = s.selection.in_scope(&sel_scope, &e.id);
    let still = marks(ui, picture(s, ui, format!("episode/{}", e.id), s.still_url_w(e.still.as_ref(), STILL_W), e.still_hash.as_ref(), &e.title)
        .size(w, h).radius(6.0).clip_rounded(6.0), w, e.played, e.progress);
    let title = match e.number {
        Some(n) => format!("{n}. {}", e.title),
        None => e.title.clone(),
    };
    let mut meta = e.runtime.clone().unwrap_or_default();
    if e.played { meta = if meta.is_empty() { "Watched".into() } else { format!("{meta} · Watched") }; }
    else if let Some(p) = e.progress { meta = format!("{meta} · {}% watched", (p * 100.0).round()); }
    let (id, series, name, resume) = (e.id.clone(), series.to_string(), e.title.clone(), if e.played { 0.0 } else { e.resume });
    let series_id = info.id.clone();
    let target = crate::card_menu::Target::episode(e, info, season_id.clone());
    let (scope_plain, id_plain) = (sel_scope.clone(), e.id.clone());
    let (scope_toggle, id_toggle) = (sel_scope.clone(), e.id.clone());
    let (scope_range, id_range) = (sel_scope.clone(), e.id.clone());
    let (scope_range_add, id_range_add) = (sel_scope.clone(), e.id.clone());
    let (scope_sec, target_sec) = (sel_scope.clone(), target.clone());
    row().key(format!("episode/{}", e.id)).role("button").label(title.as_str()).focusable(true).w_full().h(EP_ROW_H).gap(16.0)
        .padding(6.0).radius(10.0)
        .fill(if selected { crate::selection::selection_tint(ui) } else { Color::TRANSPARENT })
        .hover_fill(if selected { crate::selection::selection_hover_tint(ui) } else { t.hover })
        .press_fill(if selected { crate::selection::selection_press_tint(ui) } else { t.press })
        .focus_inset(ui)
        .cursor(rune::Cursor::Pointer)
        .on_press(move |s: &mut State, tx: &mut Tx| {
            if crate::selection::click_plain(s, &scope_plain, &id_plain, tx) { return; }
            crate::playback::play_with_hint(s, id.clone(), series.clone(), name.clone(), resume, crate::series_prefs::ChoiceHint::Series(series_id.clone()))
        })
        .on_press_with(rune::Mods::CMD, move |s: &mut State, tx: &mut Tx| crate::selection::click_modified(s, &scope_toggle, &id_toggle, crate::selection::Modifier::Toggle, tx))
        .on_press_with(rune::Mods::SHIFT, move |s: &mut State, tx: &mut Tx| crate::selection::click_modified(s, &scope_range, &id_range, crate::selection::Modifier::Range, tx))
        .on_press_with(rune::Mods::CMD.union(rune::Mods::SHIFT), move |s: &mut State, tx: &mut Tx| crate::selection::click_modified(s, &scope_range_add, &id_range_add, crate::selection::Modifier::Range, tx))
        .on_secondary_press(move |s: &mut State, press: rune::PointerPress, tx: &mut Tx| crate::selection::card_secondary(s, target_sec.clone(), crate::card_menu::Place::Episode, &scope_sec, press, tx))
        .child(still)
        .child(col().gap(4.0).grow(1.0).shrink().min_w(0.0)
            .child(text(title).font(BODY).color(t.text).truncate())
            .child(text(meta).font(SMALL).color(t.text_secondary))
            .child(text(e.overview.as_str()).font(SMALL.lh(18.0)).color(t.text_secondary).wrap().max_lines(3)))
        .children(episode_download(s, ui, info, season_id, e))
}

#[cfg(test)]
mod watcher_tests {
    use super::*;
    use rune::{Env, Runtime};

    /// A memoized grid card skips the card builder on cache hits. Its image watcher must still
    /// be reported as active for that view build, or the scheduler prunes it and drops the
    /// poster while it is still decoding (leaving the BlurHash placeholder up forever).
    #[test]
    fn memoized_grid_card_watcher_stays_active_across_view_rebuilds() {
        let mut s = State::new(None);
        s.sync = false;
        s.tab = Tab::Movies;
        s.session = Some(crate::api::Session {
            server: "http://127.0.0.1:1".into(), server_name: "Test".into(), device_id: "test".into(),
            token: Some("test".into()), user_id: "user".into(), user_name: "User".into(), auto_play: false,
        });
        let lib = crate::api::Library { id: "lib".into(), name: "Movies".into(), kind: "movies".into() };
        s.libs = Some(Load::Ready(vec![lib.clone()]));
        s.grids.insert(lib.id.clone(), Load::Ready(Grid {
            items: vec![crate::api::Item {
                id: "item".into(), kind: "Movie".into(), title: "Movie".into(),
                sub: "2026".into(), image: Some(("item".into(), "tag".into())), ..Default::default()
            }],
            total: 1, more: None, query: String::new(),
        }));
        let view = move |s: &State, _: &mut rune::Cx<State>| -> El {
            crate::images::begin_view();
            let lib = crate::current_library(s).expect("library");
            let Some(Load::Ready(g)) = s.grids.get(&lib.id) else { return el() };
            let t = theme(true);
            let ui = Ui { k: kit(true, &t), t, dark: true, w: 1100.0, h: 760.0, reduced: false, focus: Color::srgb(0x3080ff) };
            col().w_full().h_full().scroll(rune::ScrollSpec::default()).child(grid(s, &ui, &lib, g))
        };
        let mut rt = Runtime::new(s, view, (1100.0, 760.0), Env::new(true, 2.0));
        rt.frame(0.0);
        for _ in 0..4 { rt.frame(1.0 / 60.0); }
        let watch = "card/grid/lib/item";
        assert!(crate::images::active_ids().contains(watch), "first build should attach the card's image watcher");
        // Rebuild the view with an unrelated state change; the card's memo version stays the
        // same, so its builder is skipped on the cache hit.
        rt.update(|s, tx| { s.image_seq += 1; tx.animated(); });
        rt.frame(1.0 / 60.0);
        for _ in 0..3 { rt.frame(1.0 / 60.0); }
        assert!(crate::images::active_ids().contains(watch),
            "memo hit must keep the card's image watcher active so image loads are not pruned");
    }
}
