//! Shared iOS widgets: the phone-sized type scale, navigation bars, big touch targets, poster
//! cards, avatars and the loading/error states. Deliberately not the desktop `view::Ui`: the
//! desktop draws 150 pt posters in an inset panel with a titlebar, this draws 44 pt controls in a
//! safe-area-aware stack.

use crate::api::{self, Item};
use crate::profiles::Profile;
use crate::view;
use crate::State;
use rune::tok::{self, TextStyle, Theme};
use rune::{Color, El, Icon, ScrollSpec, SurfaceFit, Transition, col, el, icon, row, text};

/// A page's vertical scroll viewport, keyed `key`; give it a bounded height (`h_full`, or
/// `grow(1.0).min_h(0.0)` in a column).
///
/// It is a `col()` on purpose. On an `el()` (a row) the content column sits on the row's cross
/// axis and is stretched to exactly the viewport's height; its rows overflow that box, and Rune
/// measures a viewport's scroll range from its children's boxes, not their overflow, so the range
/// stays 0 and a drag never scrolls. See "Rune gaps" in docs/ios.md.
pub fn vscroll(key: impl Into<String>) -> El {
    col().key(key.into()).w_full().scroll(ScrollSpec::default())
}

/// iOS type scale (points): a large title, a section title, body, and captions.
pub const LARGE: TextStyle = TextStyle::new(34.0, 700.0);
pub const TITLE: TextStyle = TextStyle::new(22.0, 650.0);
pub const SECTION: TextStyle = TextStyle::new(20.0, 650.0);
pub const BODY: TextStyle = TextStyle::new(16.0, 400.0);
pub const BODY_STRONG: TextStyle = TextStyle::new(16.0, 600.0);
pub const SMALL: TextStyle = TextStyle::new(13.0, 400.0);
pub const CAPTION: TextStyle = TextStyle::new(11.5, 500.0);

/// The navigation bar's content height, below the status-bar inset.
pub const NAV_H: f32 = 44.0;
/// Minimum touch target (Apple HIG).
pub const HIT: f32 = 44.0;
/// The page's horizontal margin.
pub const MARGIN: f32 = 16.0;

/// Everything the iOS view needs from the window, resolved once per frame.
pub struct Frame {
    pub t: Theme,
    pub dark: bool,
    pub w: f32,
    pub h: f32,
    pub top: f32,
    pub right: f32,
    /// Bottom chrome: the home-indicator safe area, or the native tab bar's measured height
    /// (which already includes the home indicator) while the bar is on screen. Pages add this as
    /// trailing content padding so the last row can scroll clear of the glass.
    pub bottom: f32,
    pub left: f32,
    pub keyboard: f32,
    pub reduced: bool,
}

impl Frame {
    pub fn accent(&self) -> Color { tok::accent(0, self.dark) }
    pub fn danger(&self) -> Color { if self.dark { Color::srgb(0xff6b6b) } else { Color::srgb(0xd92d20) } }
    pub fn online(&self) -> Color { if self.dark { Color::srgb(0x3fb950) } else { Color::srgb(0x1a7f37) } }
    /// Width inside the page margins.
    pub fn content_w(&self) -> f32 { (self.w - self.left - self.right - 2.0 * MARGIN).max(0.0) }
    pub fn keyboard_pad(&self) -> f32 { self.bottom.max(self.keyboard) }
}

pub fn springs() -> rune::SpringPair {
    rune::SpringPair::new(rune::Spring::new(0.28, 0.86), rune::Spring::new(0.22, 0.9))
}

/// The iOS navigation-bar push/pop: the incoming page slides in from the trailing edge over the
/// outgoing one, which leaves to the leading edge on a pop.
pub fn push_transition(u: &Frame, dir: f32) -> Transition {
    if u.reduced {
        return Transition::opacity().springs(springs());
    }
    Transition::offset(u.w * dir, 0.0).combined(Transition::opacity()).springs(springs())
}

pub fn fade() -> Transition {
    Transition::opacity().springs(view::springs())
}

// ── Chrome ─────────────────────────────────────────────────────────────────────────────

/// A large title and its trailing controls, at the top of a page's scroll view (iOS large-title
/// style: it scrolls away with the content).
pub fn large_header(u: &Frame, title: &str, trailing: Option<El>) -> El {
    row().w_full().px(MARGIN).pt(8.0).pb(4.0).items_center().gap(8.0)
        .child(text(title).font(LARGE).color(u.t.text).grow(1.0).shrink().min_w(0.0).truncate())
        .children(trailing)
}

/// The compact navigation bar over a pushed page: back chevron, centred title, trailing control.
pub fn nav_bar(u: &Frame, title: &str, trailing: Option<El>) -> El {
    row().w_full().h(NAV_H).px(4.0).gap(4.0).items_center()
        .fill(u.t.bg)
        .border_sides([0.0, 0.0, 1.0, 0.0], u.t.separator)
        .child(el().size(HIT, HIT).center().role("button").label("Back").focusable(true)
            .on_press(|s: &mut State, tx: &mut rune::Tx| crate::ios::back(s, tx))
            .child(icon(&crate::icons::CHEVRON_LEFT, 24.0).color(u.accent())))
        .child(text(title).font(BODY_STRONG).color(u.t.text).grow(1.0).shrink().min_w(0.0).truncate().center())
        .child(trailing.unwrap_or_else(|| el().size(HIT, HIT)))
}

pub fn icon_button(u: &Frame, key: &str, glyph: &'static Icon, label: &str) -> El {
    el().key(key).size(HIT, HIT).radius(10.0).center()
        .role("button").label(label).help(label).focusable(true)
        .hover_fill(u.t.hover)
        .child(icon(glyph, 23.0).color(u.t.text).a11y_hidden())
}

/// A 44 pt square with a text glyph, for "•••" and other non-vector affordances.
pub fn glyph_button(u: &Frame, key: &str, glyph: &str, label: &str) -> El {
    el().key(key).size(HIT, HIT).radius(10.0).center()
        .role("button").label(label).help(label).focusable(true)
        .hover_fill(u.t.hover)
        .child(text(glyph).font(TextStyle::new(17.0, 700.0)).color(u.t.text).a11y_hidden())
}

/// A filled, full-width primary action: the tint colour of this platform, white ink.
pub fn primary(u: &Frame, key: &str, label: &str, enabled: bool) -> El {
    el().key(key).w_full().h(50.0).radius(12.0).center()
        .role("button").label(label).focusable(enabled)
        .fill(if enabled { u.accent() } else { u.t.control_track })
        .child(text(label).font(BODY_STRONG).color(if enabled { Color::srgb(0xffffff) } else { u.t.text_secondary }))
}

pub fn secondary(u: &Frame, key: &str, label: &str) -> El {
    el().key(key).w_full().h(48.0).radius(12.0).center()
        .role("button").label(label).focusable(true)
        .fill(u.t.control_track)
        .child(text(label).font(BODY).color(u.t.text))
}

/// A row in a sheet or settings list: 52 pt, label on the left, optional trailing detail/check.
pub fn list_row(u: &Frame, key: &str, label: &str, detail: Option<&str>, danger: bool) -> El {
    row().key(key).w_full().min_h(52.0).px(18.0).gap(10.0).items_center()
        .role("button").label(label).focusable(true)
        .hover_fill(u.t.hover)
        .child(text(label).font(BODY).color(if danger { u.danger() } else { u.t.text }).grow(1.0).truncate())
        .children(detail.map(|d| text(d).font(SMALL).color(u.t.text_secondary).a11y_hidden()))
}

pub fn separator(u: &Frame) -> El { el().w_full().h(1.0).fill(u.t.separator) }

pub fn field(edit: &rune::TextEdit, placeholder: &str, secure: bool) -> El {
    let mut f = rune::text_input(edit, TextStyle::new(17.0, 400.0))
        .label(placeholder).placeholder(placeholder, Color::srgb(0x8e8e93))
        .single_line().w_full().h(50.0).px(14.0).align_y(rune::Align::Center).radius(10.0);
    if secure { f = f.secure(); }
    f
}

pub fn section(u: &Frame, title: &str) -> El {
    text(title).font(SECTION).color(u.t.text).px(MARGIN).pt(20.0).pb(6.0)
}

pub fn chip(u: &Frame, key: String, label: &str, on: bool) -> El {
    el().key(key).h(36.0).px(15.0).center().radius(18.0)
        .role("tab").label(label).checked(on).focusable(true)
        .fill(if on { u.t.text } else { u.t.control_track })
        .child(text(label).font(TextStyle::new(14.0, 550.0)).color(if on { u.t.bg } else { u.t.text }))
}

pub fn status(u: &Frame, message: &str, error: bool, retry: Option<fn(&mut State)>) -> El {
    let mut c = col().role(if error { "alert" } else { "status" }).w_full().py(56.0).px(MARGIN).gap(16.0).center()
        .child(text(message).font(BODY).color(if error { u.danger() } else { u.t.text_secondary }).wrap().center());
    if let Some(retry) = retry {
        c = c.child(el().h(44.0).px(20.0).center().radius(12.0).fill(u.t.control_track)
            .role("button").label("Try again").focusable(true)
            .on_press(move |s: &mut State| retry(s))
            .child(text("Try again").font(BODY_STRONG).color(u.t.text)));
    }
    c
}

// ── Pictures ────────────────────────────────────────────────────────────────────────────

fn image_fade() -> Transition {
    Transition::opacity().springs(rune::SpringPair::new(rune::Spring::new(0.3, 0.0), rune::Spring::new(0.25, 0.0)))
}

/// A picture from `s.images`, with its BlurHash underneath while it arrives. `fallback` is the
/// letter drawn when there is neither. `id` names its visibility watcher; see the desktop
/// `view::picture`.
pub fn picture(s: &State, u: &Frame, id: String, url: Option<String>, hash: Option<&String>, fallback: &str, w: f32, h: f32, radius: f32) -> El {
    let ready = url.as_ref().and_then(|u| s.images.get(u)).filter(|i| i.is_ready());
    let ready = ready.filter(|i| {
        // A width/height of one pixel is a fixture or a broken image, not a poster: don't smear
        // it over the whole card (the BlurHash or letter placeholder reads better).
        let (w, h) = i.pixels().size();
        w > 2 && h > 2
    });
    let blur = view::blur(s, hash);
    let mut body = el().pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0)).w_full().h_full().fill(u.t.control_track).center();
    match &blur {
        Some(b) => body = body.child(el().key("pic/blur").pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0)).pixels_fit(b.pixels(), SurfaceFit::Fill)),
        None if ready.is_none() => body = body.child(text(fallback.chars().next().map(String::from).unwrap_or_default())
            .key("pic/letter").font(TITLE).color(u.t.text_secondary)),
        None => {}
    }
    if let (Some(img), Some(url)) = (ready, url.clone()) {
        body = body.child(el().key(format!("pic/{url}")).pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
            .pixels_fit(img.pixels(), SurfaceFit::Fill).transition(image_fade()));
    }
    if let Some(url) = url {
        body = crate::images::attach_watch(body, &id, &[url], u.w, u.h);
    }
    el().size(w, h).radius(radius).clip_rounded(radius).child(body)
}

/// A wide, short backdrop band (the pushed detail page's hero): the picture covers the band but
/// is anchored at the desktop hero's focal point rather than centred, so faces in the backdrop's
/// upper third are not cropped away. Its BlurHash, decoded at the same aspect, sits underneath.
pub fn backdrop(s: &State, u: &Frame, id: String, url: Option<String>, hash: Option<&String>, fallback: &str, w: f32, h: f32) -> El {
    let watch_url = url.clone();
    let ready = url.as_ref().and_then(|u| s.images.get(u)).filter(|i| i.is_ready());
    let ready = ready.filter(|i| {
        // A fixture's 1×1 image is not a backdrop: leave the blur or letter showing.
        let (w, h) = i.pixels().size();
        w > 2 && h > 2
    });
    let blur = crate::view::backdrop_blur(s, hash);
    let mut base = el().size(w, h).fill(u.t.control_track);
    match &blur {
        Some(b) => base = base.child(crate::view::backdrop_layer(b, w, h)
            .key("pic/blur").pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))),
        None if ready.is_none() => base = base.child(text(fallback.chars().next().map(String::from).unwrap_or_default())
            .key("pic/letter").font(TITLE).color(u.t.text_secondary)),
        None => {}
    }
    if let (Some(img), Some(url)) = (ready, url) {
        base = base.child(crate::view::backdrop_layer(img, w, h)
            .key(format!("pic/{url}")).pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0)).transition(image_fade()));
    }
    // Schedule the backdrop through the same visibility watcher and priority queue as every other
    // picture: it loads when the hero is on screen, at the width it is drawn.
    match watch_url {
        Some(url) => crate::images::attach_watch(base, &id, &[url], u.w, u.h),
        None => base,
    }
}

/// A poster card: 2:3 art, a progress bar and watched mark, title and subtitle. The whole card is
/// one 44+ pt target; a long press starts Select mode, a right-click opens its action sheet.
pub fn poster(s: &State, u: &Frame, ctx: &str, it: &Item, w: f32, sel_scope: &str, related: bool) -> El {
    let h = (w * 1.5).round();
    let target = crate::card_menu::Target::item(it);
    let card = it.clone();
    let selected = s.selection.in_scope(sel_scope, &it.id);
    let show_badge = s.selection.shows_affordance(sel_scope, &it.id);
    let mut art = picture(s, u, format!("ios/poster/{ctx}/{}", it.id), s.poster_url_w(it.image.as_ref(), w), it.image_hash.as_ref(), &it.title, w, h, 10.0);
    if let Some(p) = it.progress.filter(|_| !it.played) {
        art = art
            .child(el().pin(Some(0.0), None, Some(0.0), Some(0.0)).h(3.0).fill(u.t.edge))
            .child(el().pin(Some(0.0), None, None, Some(0.0)).h(3.0).w(w * p as f32).fill(u.accent()));
    }
    if it.played {
        art = art.child(el().absolute(w - 26.0, 8.0).size(18.0, 18.0).radius(9.0).fill(u.accent()).center()
            .label("Watched").child(icon(&crate::icons::CHECK, 11.0).color(Color::srgb(0xffffff))));
    }
    if selected { art = art.child(super::selection::ring(u, w, h, 10.0)); }
    if show_badge { art = art.child(super::selection::card_badge(u, selected)); }
    let (scope_plain, id_plain) = (sel_scope.to_string(), it.id.clone());
    let (scope_toggle, id_toggle) = (sel_scope.to_string(), it.id.clone());
    let (scope_range, id_range) = (sel_scope.to_string(), it.id.clone());
    let (scope_range_add, id_range_add) = (sel_scope.to_string(), it.id.clone());
    let target_sec = target.clone();
    let (scope_long, id_long) = (sel_scope.to_string(), it.id.clone());
    col().key(format!("ios/poster/{}", it.id)).w(w).gap(5.0)
        .role("button").label(it.title.as_str()).focusable(true)
        .on_press(move |s: &mut State, tx: &mut rune::Tx| {
            if crate::selection::click_plain(s, &scope_plain, &id_plain, tx) { return; }
            if related { crate::ios::open_related(s, &card); } else { crate::ios::open_detail(s, &card); }
        })
        .on_press_with(rune::Mods::CMD, move |s: &mut State, tx: &mut rune::Tx| crate::selection::click_modified(s, &scope_toggle, &id_toggle, crate::selection::Modifier::Toggle, tx))
        .on_press_with(rune::Mods::SHIFT, move |s: &mut State, tx: &mut rune::Tx| crate::selection::click_modified(s, &scope_range, &id_range, crate::selection::Modifier::Range, tx))
        .on_press_with(rune::Mods::CMD.union(rune::Mods::SHIFT), move |s: &mut State, tx: &mut rune::Tx| crate::selection::click_modified(s, &scope_range_add, &id_range_add, crate::selection::Modifier::Range, tx))
        .on_long_press(move |s: &mut State, _: rune::PointerEvent, tx: &mut rune::Tx| crate::selection::long_press(s, &scope_long, &id_long, tx))
        .long_press_pointer_kinds([rune::PointerKind::Touch, rune::PointerKind::Pen])
        .on_secondary_press(move |s: &mut State, _: rune::PointerPress, _: &mut rune::Tx| {
            s.ios.sheet = Some(crate::ios::Sheet::Actions(target_sec.clone()));
        })
        .child(art)
        .child(text(it.title.as_str()).font(TextStyle::new(14.0, 550.0)).color(u.t.text).max_lines(2).wrap())
        .child(text(it.sub.as_str()).font(CAPTION).color(u.t.text_secondary).truncate())
}

/// A horizontal shelf of poster cards, edge to edge with the page margin inside the strip.
pub fn poster_shelf(s: &State, u: &Frame, ctx: &str, items: &[Item], w: f32, sel_scope: &str) -> El {
    el().w_full().scroll_x().child(
        items.iter().fold(row().gap(12.0), |r, it| r.child(poster(s, u, ctx, it, w, sel_scope, false))).pl(MARGIN).pr(MARGIN),
    )
}

pub fn avatar(s: &State, u: &Frame, p: &Profile, d: f32) -> El {
    let url = p.image_tag.as_ref().and_then(|tag| {
        let server = s.profiles.current().map(|v| v.url.as_str()).unwrap_or_default();
        (!server.is_empty()).then(|| api::user_image_url(server, &p.user_id, tag, crate::bucket(d * crate::scale())))
    });
    let img = url.as_ref().and_then(|x| s.images.get(x)).filter(|i| i.is_ready());
    let mut body = el().pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0)).w_full().h_full()
        .radius(d / 2.0).clip_rounded(d / 2.0).fill(u.t.control_track).center();
    match img {
        Some(img) => body = body.pixels_fit(img.pixels(), SurfaceFit::Fill),
        None => body = body.child(text(initials(&p.name)).font(TextStyle::new((d * 0.36).round(), 600.0)).color(u.t.text_secondary)),
    }
    if let Some(url) = url {
        body = crate::images::attach_watch(body, &format!("ios/avatar/{}/{}", p.user_id, d.round() as u32), &[url], u.w, u.h);
    }
    el().size(d, d).radius(d / 2.0).clip_rounded(d / 2.0).a11y_hidden().child(body)
}

pub fn initials(name: &str) -> String {
    let mut out: String = name.split_whitespace().take(2).filter_map(|w| w.chars().next()).flat_map(char::to_uppercase).collect();
    if out.is_empty() { out = "?".into(); }
    out
}

/// A section header with an optional trailing action ("See All", "Refresh").
pub fn section_header(u: &Frame, title: &str, trailing: Option<El>) -> El {
    row().w_full().px(MARGIN).pt(22.0).pb(10.0).items_center().gap(8.0)
        .child(text(title).font(SECTION).color(u.t.text).grow(1.0).truncate())
        .children(trailing)
}

/// A text-only trailing action for a section header, 44 pt tall for touch.
pub fn text_action(u: &Frame, key: &str, label: &str, color: Color) -> El {
    el().key(key).h(HIT).px(4.0).center().role("button").label(label).focusable(true).hover_fill(u.t.hover)
        .child(text(label).font(TextStyle::new(15.0, 500.0)).color(color))
}

/// A bottom-sheet action row: 56 pt, 18 pt side padding, an optional icon.
pub fn action_row(u: &Frame, key: &str, label: &str, glyph: Option<&'static Icon>, danger: bool) -> El {
    let color = if danger { u.danger() } else { u.t.text };
    row().key(key).w_full().min_h(56.0).px(18.0).gap(14.0).items_center()
        .role("button").label(label).focusable(true)
        .hover_fill(u.t.hover)
        .children(glyph.map(|g| icon(g, 20.0).color(color).a11y_hidden()))
        .child(text(label).font(BODY).color(color).grow(1.0).truncate())
}

