//! Throwaway design-exploration scenes for Home customization mockups.
//! Everything here is rendered by the real Rune renderer with the app's theme, kit, type and
//! icons; it is not wired to any real feature or persistence.

use crate::api::{self, Item};
use crate::icons;
use crate::view::{self, Ui, BODY, BUTTON, H1, H2, PAGE_TITLE, SMALL, STRONG};
use crate::{Load, State};
use rune::tok::TextStyle;
use rune::{Color, El, Icon, ScrollSpec, SurfaceFit, col, el, icon, row, text};
use rune_kit_core::SegmentedControl;

mod phone;
mod home_new;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Scene {
    C1Normal, C1Edit, C1Options, C1Add, C1Banner,
    C1IosNormal, C1IosEdit, C1IosOptions, C1IosAdd,
    C2Normal, C2Studio, C2Options, C2Add, C2Banner,
    C2IosNormal, C2IosStudio, C2IosOptions, C2IosAdd,
    C3Normal, C3Drawer, C3Options, C3Add, C3Banner,
    C3IosNormal, C3IosLayout, C3IosOptions, C3IosAdd,
    C1Baseline,
    // Re-scoped direction: opinionated default Home + small customization surface.
    HomeRich, HomeScrolled, HomeSparse, HomeRowMenu, HomePinned,
    SettingsHome, SettingsHomeLast, CollectionPin, CollectionPinCap,
}

impl Scene {
    fn is_ios(self) -> bool {
        matches!(self,
            Scene::C1IosNormal | Scene::C1IosEdit | Scene::C1IosOptions | Scene::C1IosAdd |
            Scene::C2IosNormal | Scene::C2IosStudio | Scene::C2IosOptions | Scene::C2IosAdd |
            Scene::C3IosNormal | Scene::C3IosLayout | Scene::C3IosOptions | Scene::C3IosAdd)
    }
}

// ── Extra inline SVG icons (16 pt box, 1.25 pt round strokes, like src/icons.rs) ────────────

macro_rules! mock_icon {
    ($id:ident, $name:literal, $body:expr) => {
        pub(super) static $id: Icon = Icon { name: $name, view: 16.0, body: $body };
    };
}

mock_icon!(GRIP, "mock-grip", r#"<circle cx="5.25" cy="3.5" r="1.05" fill="currentColor"/><circle cx="10.75" cy="3.5" r="1.05" fill="currentColor"/><circle cx="5.25" cy="6.5" r="1.05" fill="currentColor"/><circle cx="10.75" cy="6.5" r="1.05" fill="currentColor"/><circle cx="5.25" cy="9.5" r="1.05" fill="currentColor"/><circle cx="10.75" cy="9.5" r="1.05" fill="currentColor"/><circle cx="5.25" cy="12.5" r="1.05" fill="currentColor"/><circle cx="10.75" cy="12.5" r="1.05" fill="currentColor"/>"#);
mock_icon!(EYE, "mock-eye", r#"<path d="M1.75 8C3.3 5.1 5.4 3.75 8 3.75C10.6 3.75 12.7 5.1 14.25 8C12.7 10.9 10.6 12.25 8 12.25C5.4 12.25 3.3 10.9 1.75 8Z" stroke="currentColor" stroke-width="1.25" fill="none" stroke-linejoin="round"/><circle cx="8" cy="8" r="2.1" stroke="currentColor" stroke-width="1.25" fill="none"/>"#);
mock_icon!(EYE_OFF, "mock-eye-off", r#"<path d="M6.1 4.05C6.7 3.85 7.35 3.75 8 3.75C10.6 3.75 12.7 5.1 14.25 8C13.72 8.98 13.1 9.78 12.38 10.38M9.95 12.05C9.32 12.18 8.67 12.25 8 12.25C5.4 12.25 3.3 10.9 1.75 8C2.32 6.94 3.02 6.1 3.82 5.46M6.5 6.5A2.12 2.12 0 0 0 9.5 9.5" stroke="currentColor" stroke-width="1.25" fill="none" stroke-linecap="round" stroke-linejoin="round"/><path d="M2.25 2.25L13.75 13.75" stroke="currentColor" stroke-width="1.25" fill="none" stroke-linecap="round"/>"#);
mock_icon!(PLUS, "mock-plus", r#"<path d="M8 3V13M3 8H13" stroke="currentColor" stroke-width="1.25" fill="none" stroke-linecap="round"/>"#);
mock_icon!(MINUS, "mock-minus", r#"<path d="M3 8H13" stroke="currentColor" stroke-width="1.25" fill="none" stroke-linecap="round"/>"#);
mock_icon!(CLOSE, "mock-close", r#"<path d="M4 4L12 12M12 4L4 12" stroke="currentColor" stroke-width="1.25" fill="none" stroke-linecap="round"/>"#);
mock_icon!(CHEVRON_RIGHT, "mock-chevron-right", r#"<path d="M6 3.75L10.25 8L6 12.25" stroke="currentColor" stroke-width="1.25" fill="none" stroke-linecap="round" stroke-linejoin="round"/>"#);
mock_icon!(IMAGE, "mock-image", r#"<rect x="2" y="3" width="12" height="10" rx="1.6" stroke="currentColor" stroke-width="1.25" fill="none"/><circle cx="5.5" cy="6.25" r="1" fill="currentColor"/><path d="M2.75 11.5L6.25 8.25L8.75 10.5L10.5 9L13.25 11.5" stroke="currentColor" stroke-width="1.25" fill="none" stroke-linecap="round" stroke-linejoin="round"/>"#);
mock_icon!(CLOCK, "mock-clock", r#"<circle cx="8" cy="8" r="5.75" stroke="currentColor" stroke-width="1.25" fill="none"/><path d="M8 4.75V8L10.25 9.5" stroke="currentColor" stroke-width="1.25" fill="none" stroke-linecap="round" stroke-linejoin="round"/>"#);
mock_icon!(HEART, "mock-heart", r#"<path d="M8 13.1C5.25 11.3 2.4 9.3 2.4 6.55C2.4 4.95 3.65 3.7 5.2 3.7C6.2 3.7 7.1 4.2 8 5.25C8.9 4.2 9.8 3.7 10.8 3.7C12.35 3.7 13.6 4.95 13.6 6.55C13.6 9.3 10.75 11.3 8 13.1Z" stroke="currentColor" stroke-width="1.25" fill="none" stroke-linejoin="round"/>"#);
mock_icon!(TAG, "mock-tag", r#"<path d="M2.25 7.9V2.9C2.25 2.54 2.54 2.25 2.9 2.25H7.9C8.08 2.25 8.25 2.32 8.38 2.44L13.55 7.6C13.82 7.87 13.82 8.3 13.55 8.57L8.57 13.55C8.3 13.82 7.87 13.82 7.6 13.55L2.44 8.38C2.32 8.25 2.25 8.08 2.25 7.9Z" stroke="currentColor" stroke-width="1.25" fill="none" stroke-linejoin="round"/><circle cx="5.2" cy="5.2" r="1" fill="currentColor"/>"#);
mock_icon!(PLAYLIST, "mock-playlist", r#"<path d="M2.5 4H9.5M2.5 8H9.5M2.5 12H6.5" stroke="currentColor" stroke-width="1.25" fill="none" stroke-linecap="round"/><path d="M10.5 9.5L13.75 11.5L10.5 13.5Z" fill="currentColor" stroke="currentColor" stroke-width="0.8" stroke-linejoin="round"/>"#);
mock_icon!(BUILDING, "mock-building", r#"<path d="M3 13.5V3.25C3 2.84 3.34 2.5 3.75 2.5H9.25C9.66 2.5 10 2.84 10 3.25V13.5M10 6.5H12.25C12.66 6.5 13 6.84 13 7.25V13.5M1.75 13.5H14.25M5.25 5.25H6.25M7.25 5.25H7.75M5.25 7.75H6.25M7.25 7.75H7.75M5.25 10.25H6.25M7.25 10.25H7.75" stroke="currentColor" stroke-width="1.25" fill="none" stroke-linecap="round" stroke-linejoin="round"/>"#);
mock_icon!(FILTER, "mock-filter", r#"<path d="M2.5 3.5H13.5L9.5 8.25V12.5L6.5 11V8.25L2.5 3.5Z" stroke="currentColor" stroke-width="1.25" fill="none" stroke-linejoin="round"/>"#);
mock_icon!(COLLECTION, "mock-collection", r#"<rect x="2.5" y="2.5" width="7.5" height="7.5" rx="1.2" stroke="currentColor" stroke-width="1.25" fill="none"/><path d="M6 6H13.5V13.5H6" stroke="currentColor" stroke-width="1.25" fill="none" stroke-linejoin="round"/>"#);
mock_icon!(ROWS, "mock-rows", r#"<rect x="2" y="2.5" width="12" height="11" rx="1.6" stroke="currentColor" stroke-width="1.25" fill="none"/><path d="M2.5 6.25H13.5M5.5 6.25V13.5" stroke="currentColor" stroke-width="1.25" fill="none"/>"#);
mock_icon!(SPARKLES, "mock-sparkles", r#"<path d="M6 2.5L7.1 5.4L10 6.5L7.1 7.6L6 10.5L4.9 7.6L2 6.5L4.9 5.4Z" stroke="currentColor" stroke-width="1.25" fill="none" stroke-linejoin="round"/><path d="M11.75 9.25L12.5 11.25L14.5 12L12.5 12.75L11.75 14.75L11 12.75L9 12L11 11.25Z" stroke="currentColor" stroke-width="1.1" fill="none" stroke-linejoin="round"/>"#);
mock_icon!(DICE, "mock-dice", r#"<rect x="2.5" y="2.5" width="11" height="11" rx="2.2" stroke="currentColor" stroke-width="1.25" fill="none"/><circle cx="5.5" cy="5.5" r="0.95" fill="currentColor"/><circle cx="10.5" cy="10.5" r="0.95" fill="currentColor"/><circle cx="8" cy="8" r="0.95" fill="currentColor"/><circle cx="10.5" cy="5.5" r="0.95" fill="currentColor"/><circle cx="5.5" cy="10.5" r="0.95" fill="currentColor"/>"#);
mock_icon!(CHECK_SMALL, "mock-check", r#"<path d="M3.25 8.25L6.5 11.5L12.75 4.75" stroke="currentColor" stroke-width="1.5" fill="none" stroke-linecap="round" stroke-linejoin="round"/>"#);
mock_icon!(SIGNAL, "mock-signal", r#"<rect x="1" y="10" width="2.4" height="4" rx="0.8" fill="currentColor"/><rect x="4.8" y="8" width="2.4" height="6" rx="0.8" fill="currentColor"/><rect x="8.6" y="5.5" width="2.4" height="8.5" rx="0.8" fill="currentColor"/><rect x="12.4" y="3" width="2.4" height="11" rx="0.8" fill="currentColor"/>"#);
mock_icon!(WIFI, "mock-wifi", r#"<path d="M8 13.2L10.2 10.7C9.05 9.7 6.95 9.7 5.8 10.7L8 13.2Z" fill="currentColor"/><path d="M3.2 7.7C6.05 5.15 9.95 5.15 12.8 7.7M1.3 5.3C5.1 1.95 10.9 1.95 14.7 5.3" stroke="currentColor" stroke-width="1.6" fill="none" stroke-linecap="round"/>"#);
mock_icon!(BATTERY, "mock-battery", r#"<rect x="1.2" y="3.5" width="19" height="9" rx="2.4" stroke="currentColor" stroke-width="1.2" fill="none" opacity="0.5"/><rect x="3" y="5.3" width="14.5" height="5.4" rx="1.2" fill="currentColor"/><path d="M21.6 6.5V9.5" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" opacity="0.5"/>"#);

// ── Small colour and type helpers ───────────────────────────────────────────────────────────

pub(super) fn black(a: f32) -> Color { Color::srgb(0).alpha(a) }
pub(super) fn white(a: f32) -> Color { Color::srgb(0xffffff).alpha(a) }

pub(super) fn ts(size: f32, weight: f32) -> TextStyle { TextStyle::new(size, weight) }
pub(super) fn tr(size: f32, weight: f32, tracking: f32) -> TextStyle { TextStyle::new(size, weight).tracking(tracking) }

pub(super) fn ic(g: &'static Icon, size: f32, color: Color) -> El { icon(g, size).color(color).a11y_hidden() }
pub(super) fn divider(ui: &Ui) -> El { el().w_full().h(1.0).fill(Color::srgb(0x2e2e2e)._alpha(ui)) }
trait ColorAlpha { fn _alpha(self, ui: &Ui) -> Color; }
impl ColorAlpha for Color { fn _alpha(self, _ui: &Ui) -> Color { self } }

pub(super) fn pill(ui: &Ui, on: bool) -> El {
    let t = &ui.t;
    let track = row().w(36.0).h(20.0).padding(2.0).items_center().radius(10.0)
        .fill(if on { ui.accent() } else { Color::srgb(0x2d2d2d) })
        .border(1.0, if on { Color::TRANSPARENT } else { white(0.07) });
    let track = if on { track.justify_end() } else { track.justify_start() };
    track.child(el().size(16.0, 16.0).radius(8.0).fill(Color::srgb(0xffffff)).shadow(1.0, 2.0, t.shadow))
}

// ── Fixture data: real dev-server items, arranged into a nice editorial Home ────────────────

pub(super) fn home_rows(s: &State) -> Vec<(String, Vec<Item>)> {
    match &s.home {
        Some(Load::Ready(rows)) => rows.clone(),
        _ => Vec::new(),
    }
}

fn home_row(s: &State, title: &str) -> Vec<Item> {
    home_rows(s).into_iter().find(|(t, _)| t == title).map(|(_, v)| v).unwrap_or_default()
}

fn find_title(s: &State, title: &str) -> Option<Item> {
    for (_, items) in home_rows(s) {
        if let Some(it) = items.into_iter().find(|it| it.title == title) { return Some(it); }
    }
    s.index.iter().find(|it| it.title == title).cloned()
}

fn need(s: &State, title: &str) -> Item {
    find_title(s, title).unwrap_or_else(|| s.index.first().cloned().unwrap_or_default())
}

fn need_many(s: &State, titles: &[&str]) -> Vec<Item> {
    titles.iter().filter_map(|t| find_title(s, t)).collect()
}

#[derive(Clone)]
pub(super) struct Data {
    pub hero: Item,
    pub cw: Vec<Item>,
    pub nextup: Vec<Item>,
    pub recent: Vec<Item>,
    pub because: Vec<Item>,
    pub a24: Vec<Item>,
    pub scifi: Vec<Item>,
}

impl Data {
    fn all(&self) -> Vec<Item> {
        let mut out = vec![self.hero.clone()];
        for v in [&self.cw, &self.nextup, &self.recent, &self.because, &self.a24, &self.scifi] {
            out.extend(v.iter().cloned());
        }
        out
    }
}

pub(super) fn data(s: &State) -> Data {
    let mut hero = need(s, "Dune");
    hero.title = "Dune: Part Two".into();
    hero.sub = "2024".into();
    hero.year = "2024".into();

    let mut cw: Vec<Item> = home_row(s, "Continue Watching");
    // A fuller in-progress shelf: reuse catalogue items with plausible resume points.
    for (title, progress) in [("Blade Runner 2049", 0.62f64), ("Past Lives", 0.38), ("Andor", 0.71)] {
        if let Some(mut a) = find_title(s, title) {
            a.id = format!("mock-cw-{}", a.id);
            a.progress = Some(progress);
            a.played = false;
            a.position = 1000.0;
            cw.push(a);
        }
    }
    let next_raw = home_row(s, "Next Up");
    let mut nextup: Vec<Item> = Vec::new();
    if let Some(first) = cw.first() {
        let mut a = first.clone();
        a.id = "mock-next-severance".into();
        a.title = "Severance".into();
        a.sub = "S2:E1 · Hello, Ms. Cobel".into();
        a.progress = None;
        a.backdrop = find_title(s, "Severance").and_then(|x| x.backdrop);
        nextup.push(a);
    }
    if let Some(second) = cw.get(1) {
        let mut a = second.clone();
        a.id = "mock-next-bear".into();
        a.title = "The Bear".into();
        a.sub = "S3:E1 · Tomorrow".into();
        a.progress = None;
        a.backdrop = find_title(s, "The Bear").and_then(|x| x.backdrop);
        nextup.push(a);
    }
    if let Some(first) = next_raw.first() {
        let mut a = first.clone();
        a.title = "Andor".into();
        a.sub = "S2:E1 · One Year Later".into();
        a.progress = None;
        a.backdrop = find_title(s, "Andor").and_then(|x| x.backdrop);
        nextup.push(a);
    }
    if let Some(mut a) = find_title(s, "Dark") {
        a.id = "mock-next-dark".into();
        a.title = "Dark".into();
        a.sub = "S1:E1 · Secrets".into();
        a.progress = None;
        nextup.push(a);
    }

    let mut recent = home_row(s, "Recently Added");
    recent.truncate(9);
    let because = need_many(s, &["Andor", "Blade Runner 2049", "Dark", "Station Eleven", "Arrival", "Twin Peaks"]);
    let a24 = need_many(s, &["Past Lives", "Everything Everywhere All at Once", "Aftersun", "First Cow", "The Zone of Interest"]);
    let mut scifi = need_many(s, &["Blade Runner 2049", "Andor", "Dark", "Arrival", "Station Eleven"]);
    scifi.push(hero.clone());
    Data { hero, cw, nextup, recent, because, a24, scifi }
}

/// Load every poster and backdrop bucket the mockup scenes can draw, synchronously, in headless runs.
pub(crate) fn setup(s: &mut State, scene: Scene) {
    s.mockup = Some(scene);
    let d = data(s);
    let mut items = d.all();
    for title in [
        "Dune", "Arrival", "Blade Runner 2049", "Past Lives", "Aftersun", "Drive My Car", "Paterson",
        "First Cow", "Perfect Days", "Decision to Leave", "Everything Everywhere All at Once",
        "The Zone of Interest", "Severance", "The Bear", "Andor", "Dark", "Station Eleven",
        "Twin Peaks", "Nathan for You",
    ] {
        if let Some(it) = find_title(s, title) { items.push(it); }
    }
    let mut urls: Vec<String> = Vec::new();
    // Poster buckets (pixels) for desktop 1x and phone 2x widths.
    let poster_sizes: &[(u32, u32)] = &[(64, 96), (96, 144), (160, 240), (240, 360), (320, 480)];
    let backdrop_sizes: &[(u32, u32)] = if scene.is_ios() {
        &[(96, 54), (160, 90), (240, 135), (480, 270), (640, 360), (960, 540)]
    } else {
        &[(96, 54), (160, 90), (240, 135), (320, 180), (480, 270), (640, 360), (960, 540), (1920, 1080)]
    };
    for it in &items {
        for &(w, h) in poster_sizes {
            if let Some(u) = s.image_url("Primary", it.image.as_ref(), w, h, api::QUALITY_POSTER) { urls.push(u); }
        }
        for &(w, h) in backdrop_sizes {
            if let Some(u) = s.image_url("Backdrop", it.backdrop.as_ref(), w, h, api::QUALITY_BACKDROP) { urls.push(u); }
        }
    }
    s.want_urls(urls, true);
}

// ── Shared desktop chrome ───────────────────────────────────────────────────────────────────

fn search_pill(ui: &Ui) -> El {
    let t = &ui.t;
    row().w(176.0).h(28.0).radius(7.0).border(1.0, t.card_border).fill(t.control_track).items_center()
        .pl(9.0).pr(5.0).gap(6.0)
        .child(ic(&icons::SEARCH, 13.0, t.text_secondary))
        .child(text("Search").font(SMALL).color(t.text_secondary).grow(1.0).shrink().min_w(0.0))
        .child(el().px(5.0).h(18.0).center().radius(4.0).fill(t.control_off)
            .child(text("⌘F").font(ts(11.0, 400.0)).color(t.text_secondary)))
}

fn avatar(ui: &Ui, letter: &str) -> El {
    let t = &ui.t;
    el().size(32.0, 32.0).center().child(
        el().size(26.0, 26.0).radius(13.0).fill(Color::srgb(0x2b2b2b)).center()
            .child(text(letter).font(ts(11.0, 600.0)).color(Color::srgb(0xd8d8d8)))
    )
}

fn titlebar(ui: &Ui, active_tab: usize, extra: Option<El>) -> El {
    let t = &ui.t;
    let names: Vec<&str> = vec!["Home", "Movies", "Shows", "Downloads"];
    let glyphs: Vec<Option<&Icon>> = vec![Some(&icons::HOME), Some(&icons::FILM), Some(&icons::TV), Some(&icons::DOWNLOAD)];
    let tabs = SegmentedControl::new(&names, Some(active_tab)).icons(&glyphs).label("Pages").as_tabs().fit().build(&ui.k);
    el().w_full().h(52.0)
        .child(row().w_full().h_full().pl(86.0).pr(12.0).items_center().gap(10.0)
            .child(text("Splice").font(STRONG).color(t.text))
            .child(el().grow(1.0))
            .children(extra)
            .child(search_pill(ui))
            .child(avatar(ui, "L")))
        .child(row().pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0)).justify_center().child(tabs))
}

fn settings_titlebar(ui: &Ui, context: &str) -> El {
    let t = &ui.t;
    el().w_full().h(52.0)
        .child(row().w_full().h_full().pl(82.0).pr(12.0).items_center().gap(10.0)
            .child(el().size(28.0, 28.0).center().child(ic(&icons::CHEVRON_LEFT, 17.0, t.text_secondary)))
            .child(col().gap(0.0).shrink().min_w(0.0)
                .child(text("Splice").font(STRONG).color(t.text))
                .child(text(context).font(SMALL).color(t.text_secondary))))
}

fn panel_shell(ui: &Ui) -> El {
    ui.panel_rim(col().w_full().h_full().radius(12.0).clip_rounded(12.0).fill(ui.t.card))
}

fn desktop(ui: &Ui, tab: usize, extra: Option<El>, panel: El, overlays: Vec<El>) -> El {
    let mut root = col().w_full().h_full().fill(ui.t.bg)
        .child(titlebar(ui, tab, extra))
        .child(panel.grow(1.0).min_h(0.0).mx(8.0).mb(8.0));
    for o in overlays { root = root.child(o); }
    root
}

fn settings_window(ui: &Ui, context: &str, body: El, overlays: Vec<El>) -> El {
    let mut root = col().w_full().h_full().fill(ui.t.bg)
        .child(settings_titlebar(ui, context))
        .child(body.grow(1.0).min_h(0.0));
    for o in overlays { root = root.child(o); }
    root
}

fn scrim(a: f32) -> El { el().absolute(0.0, 0.0).w_full().h_full().fill(black(a)) }

fn modal_layer(ui: &Ui, w: f32, body: El) -> El {
    let _ = ui;
    let card = col().w(w).radius(14.0).fill(Color::srgb(0x1e1e1e)).border(1.0, Color::srgb(0x343434))
        .shadow(24.0, 64.0, black(0.6)).clip_rounded(14.0).child(body);
    el().absolute(0.0, 0.0).w_full().h_full().center().child(card)
}

// ── Buttons, chips, cards and controls ──────────────────────────────────────────────────────

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Btn { Primary, Secondary, Ghost, SoftAccent, DangerSoft }

pub(super) fn btn(ui: &Ui, glyph: Option<&'static Icon>, label: &str, kind: Btn) -> El {
    let t = &ui.t;
    let (fill, ink, border) = match kind {
        Btn::Primary => (t.text, t.card, Color::TRANSPARENT),
        Btn::Secondary => (Color::srgb(0x2a2a2a), t.text, white(0.06)),
        Btn::Ghost => (Color::TRANSPARENT, Color::srgb(0xd0d0d0), white(0.1)),
        Btn::SoftAccent => (ui.accent().alpha(0.14), ui.accent(), ui.accent().alpha(0.3)),
        Btn::DangerSoft => (ui.danger().alpha(0.1), ui.danger(), ui.danger().alpha(0.22)),
    };
    let mut words = row().gap(6.0).items_center();
    if let Some(g) = glyph { words = words.child(ic(g, 14.0, ink)); }
    words = words.child(text(label).font(ts(13.5, 500.0)).color(ink));
    el().h(34.0).px(14.0).radius(8.0).center().fill(fill).border(1.0, border).child(words)
}

pub(super) fn btn_s(ui: &Ui, glyph: Option<&'static Icon>, label: &str, kind: Btn) -> El {
    let mut e = btn(ui, glyph, label, kind);
    e = e.h(30.0).px(11.0);
    if let Some(g) = glyph {
        let _ = g;
    }
    // Rebuild the smaller control so the glyph and text both scale down.
    let t = &ui.t;
    let (fill, ink, border) = match kind {
        Btn::Primary => (t.text, t.card, Color::TRANSPARENT),
        Btn::Secondary => (Color::srgb(0x2a2a2a), t.text, white(0.06)),
        Btn::Ghost => (Color::TRANSPARENT, Color::srgb(0xd0d0d0), white(0.1)),
        Btn::SoftAccent => (ui.accent().alpha(0.14), ui.accent(), ui.accent().alpha(0.3)),
        Btn::DangerSoft => (ui.danger().alpha(0.1), ui.danger(), ui.danger().alpha(0.22)),
    };
    let mut words = row().gap(5.0).items_center();
    if let Some(g) = glyph { words = words.child(ic(g, 12.5, ink)); }
    words = words.child(text(label).font(ts(12.5, 500.0)).color(ink));
    let _ = e;
    el().h(30.0).px(11.0).radius(7.0).center().fill(fill).border(1.0, border).child(words)
}

fn icon_btn(ui: &Ui, glyph: &'static Icon, size: f32, active: bool, subtle: bool) -> El {
    let t = &ui.t;
    let ink = if active { t.text } else if subtle { t.text_secondary.alpha(0.75) } else { t.text_secondary };
    el().size(size, size).radius(7.0).center()
        .fill(if active { Color::srgb(0x333333) } else { Color::TRANSPARENT })
        .children(active.then(|| el().size(0.0, 0.0)))
        .child(ic(glyph, 15.0, ink))
}

fn icon_tile(ui: &Ui, glyph: &'static Icon, size: f32, r: f32, tone: TileTone) -> El {
    let t = &ui.t;
    let (fill, ink) = match tone {
        TileTone::Neutral => (Color::srgb(0x303030), Color::srgb(0xd8d8d8)),
        TileTone::Accent => (ui.accent().alpha(0.16), ui.accent()),
        TileTone::Danger => (ui.danger().alpha(0.12), ui.danger()),
    };
    let _ = t;
    el().size(size, size).radius(r).center().fill(fill).child(ic(glyph, (size * 0.46).round(), ink))
}

#[derive(Clone, Copy)]
pub(super) enum TileTone { Neutral, Accent, Danger }

fn text_field(ui: &Ui, value: &str, w: f32) -> El {
    let t = &ui.t;
    el().w(w).h(36.0).radius(8.0).fill(Color::srgb(0x1c1c1c)).border(1.0, Color::srgb(0x343434))
        .items_center().pl(10.0).pr(10.0)
        .child(text(value).font(ts(13.5, 400.0)).color(t.text).truncate())
}

fn field_label(ui: &Ui, label: &str) -> El {
    text(label).font(tr(11.0, 600.0, 0.45)).color(ui.t.text_secondary).px(2.0)
}

fn recessed_picker(ui: &Ui, labels: &[&str], selected: usize) -> El {
    let mut k = ui.k.clone();
    k.c.bg_base = Color::srgb(0x2c2c2c);
    let radius = crate::segmented::track_radius(&ui.k);
    row().padding(4.0).radius(radius).clip_rounded(radius).fill(ui.t.bg)
        .child(SegmentedControl::new(labels, Some(selected)).label("Options").fit().build(&k))
}

fn wide_picker(ui: &Ui, labels: &[&str], selected: usize) -> El {
    let mut k = ui.k.clone();
    k.c.bg_base = Color::srgb(0x2c2c2c);
    let radius = crate::segmented::track_radius(&ui.k);
    let control = SegmentedControl::new(labels, Some(selected)).label("Options").fit().build(&k);
    row().w_full().padding(4.0).radius(radius).clip_rounded(radius).fill(ui.t.bg).child(el().grow(1.0).child(control))
}

// ── Artwork ─────────────────────────────────────────────────────────────────────────────────

fn try_art(s: &State, ui: &Ui, url: Option<String>, backdrop: bool, w: f32, h: f32, radius: f32) -> El {
    let ready = url.as_ref().and_then(|u| s.images.get(u)).filter(|i| i.is_ready());
    let mut art = el().w(w).h(h).fill(Color::srgb(0x242424));
    match ready {
        Some(img) if backdrop => { art = art.child(view::backdrop_layer(img, w, h).pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))); }
        Some(img) => { art = art.child(el().pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0)).pixels_fit(img.pixels(), SurfaceFit::Fill)); }
        None => {}
    }
    el().size(w, h).radius(radius).clip_rounded(radius).fill(ui.t.control_track).child(art)
}

pub(super) fn poster_art(s: &State, ui: &Ui, it: &Item, w: f32, radius: f32) -> El {
    let h = (w * 1.5).round();
    let url = s.poster_url_w(it.image.as_ref(), w);
    try_art(s, ui, url, false, w, h, radius)
}

pub(super) fn backdrop_art(s: &State, ui: &Ui, it: &Item, w: f32, h: f32, radius: f32) -> El {
    let url = s.backdrop_url_w(it.backdrop.as_ref(), w);
    if let Some(img) = url.as_ref().and_then(|u| s.images.get(u)).filter(|i| i.is_ready()) {
        let art = el().w(w).h(h).fill(Color::srgb(0x242424))
            .child(view::backdrop_layer(img, w, h).pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0)));
        return el().size(w, h).radius(radius).clip_rounded(radius).fill(ui.t.control_track).child(art);
    }
    // Episodes inherit their series' backdrop on a real server; fall back to the poster art
    // cropped to the card's shape when an item has no backdrop of its own.
    if let Some(img) = s.poster_url_w(it.image.as_ref(), w).as_ref().and_then(|u| s.images.get(u)).filter(|i| i.is_ready()) {
        let art = el().w(w).h(h).fill(Color::srgb(0x242424))
            .child(view::backdrop_layer(img, w, h).pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0)));
        return el().size(w, h).radius(radius).clip_rounded(radius).fill(ui.t.control_track).child(art);
    }
    el().size(w, h).radius(radius).clip_rounded(radius).fill(ui.t.control_track)
}

// ── Shelves and cards ───────────────────────────────────────────────────────────────────────

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Style { Poster, Landscape, Compact }
impl Style {
    fn label(self) -> &'static str { match self { Style::Poster => "Poster", Style::Landscape => "Landscape", Style::Compact => "Compact" } }
    fn idx(self) -> usize { match self { Style::Poster => 0, Style::Landscape => 1, Style::Compact => 2 } }
}

#[derive(Clone)]
pub(super) struct Shelf {
    pub title: &'static str,
    pub style: Style,
    pub count: u32,
    pub hide_watched: bool,
    pub visible: bool,
    pub glyph: &'static Icon,
    pub items: Vec<Item>,
}

impl Shelf {
    pub fn meta(&self) -> String {
        format!("{} · {} items{}", self.style.label(), self.count, if self.hide_watched { " · Hiding watched" } else { "" })
    }
    pub fn short_meta(&self) -> String {
        format!("{} · {}", self.style.label(), self.count)
    }
}

pub(super) fn shelves(d: &Data) -> Vec<Shelf> {
    vec![
        Shelf { title: "Continue Watching", style: Style::Poster, count: 12, hide_watched: false, visible: true, glyph: &CLOCK, items: d.cw.clone() },
        Shelf { title: "Next Up", style: Style::Landscape, count: 12, hide_watched: true, visible: true, glyph: &icons::PLAY_OUTLINE, items: d.nextup.clone() },
        Shelf { title: "Recently Added", style: Style::Poster, count: 20, hide_watched: true, visible: true, glyph: &PLUS, items: d.recent.clone() },
        Shelf { title: "Because You Watched Severance", style: Style::Landscape, count: 10, hide_watched: false, visible: true, glyph: &SPARKLES, items: d.because.clone() },
        Shelf { title: "A24 Favorites", style: Style::Poster, count: 10, hide_watched: false, visible: true, glyph: &HEART, items: d.a24.clone() },
        Shelf { title: "Science Fiction", style: Style::Landscape, count: 10, hide_watched: false, visible: false, glyph: &TAG, items: d.scifi.clone() },
    ]
}

fn poster_card(s: &State, ui: &Ui, scope: &str, it: &Item, w: f32) -> El {
    view::poster(s, ui, scope, it, w, None, scope)
}

fn landscape_card(s: &State, ui: &Ui, it: &Item, w: f32) -> El {
    let h = (w * 9.0 / 16.0).round();
    let mut art = backdrop_art(s, ui, it, w, h, 8.0);
    if let Some(p) = it.progress.filter(|_| !it.played) {
        art = art
            .child(el().pin(Some(0.0), None, Some(0.0), Some(0.0)).h(4.0).fill(ui.t.edge))
            .child(el().pin(Some(0.0), None, None, Some(0.0)).h(4.0).w(w * p as f32).fill(ui.accent()));
    }
    if it.played {
        art = art.child(el().absolute(w - 28.0, 8.0).size(20.0, 20.0).radius(10.0).fill(ui.accent()).center()
            .child(ic(&icons::CHECK, 12.0, Color::srgb(0xffffff))));
    }
    col().w(w).gap(6.0)
        .child(art)
        .child(text(it.title.as_str()).font(BODY).color(ui.t.text).truncate())
        .child(text(it.sub.as_str()).font(SMALL).color(ui.t.text_secondary).truncate())
}

fn compact_card(s: &State, ui: &Ui, it: &Item, w: f32) -> El {
    let t = &ui.t;
    row().w(w).gap(10.0).items_center()
        .child(poster_art(s, ui, it, 44.0, 6.0))
        .child(col().gap(3.0).grow(1.0).shrink().min_w(0.0)
            .child(text(it.title.as_str()).font(ts(13.5, 500.0)).color(t.text).truncate())
            .child(text(it.sub.as_str()).font(SMALL).color(t.text_secondary).truncate()))
}

pub(super) fn shelf_row(s: &State, ui: &Ui, sh: &Shelf, show_more: bool) -> El {
    let t = &ui.t;
    let head = row().w_full().px(24.0).h(25.0).items_center().gap(8.0)
        .child(text(sh.title).font(H2).color(t.text).grow(1.0).shrink().min_w(0.0).truncate())
        .children(show_more.then(|| icon_btn(ui, &icons::MORE, 28.0, false, true)));
    let strip = match sh.style {
        Style::Poster => {
            let r = sh.items.iter().take(8).fold(row().gap(16.0), |r, it| r.child(poster_card(s, ui, sh.title, it, 150.0)));
            el().w_full().scroll_x().child(r.px(24.0))
        }
        Style::Landscape => {
            let r = sh.items.iter().take(6).fold(row().gap(16.0), |r, it| r.child(landscape_card(s, ui, it, 256.0)));
            el().w_full().scroll_x().child(r.px(24.0))
        }
        Style::Compact => {
            let r = sh.items.iter().take(8).fold(row().gap(16.0), |r, it| r.child(compact_card(s, ui, it, 256.0)));
            el().w_full().scroll_x().child(r.px(24.0))
        }
    };
    col().w_full().gap(10.0).child(head).child(strip)
}

// ── Hero banner ─────────────────────────────────────────────────────────────────────────────

fn hero_banner(s: &State, ui: &Ui, it: &Item, w: f32, h: f32) -> El {
    let art = backdrop_art(s, ui, it, w, h, 14.0);
    let left = el().pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .linear_gradient(std::f32::consts::FRAC_PI_2, [
            (0.0, black(0.9)), (0.32, black(0.68)), (0.62, black(0.22)), (1.0, black(0.0)),
        ]);
    let bottom = el().pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .linear_gradient(std::f32::consts::PI, [
            (0.0, black(0.0)), (0.55, black(0.08)), (1.0, black(0.72)),
        ]);
    let eyebrow = row().gap(9.0).items_center()
        .child(el().h(20.0).px(8.0).radius(5.0).center().fill(ui.accent())
            .child(text("FEATURED").font(tr(10.0, 700.0, 0.7)).color(Color::srgb(0xffffff))))
        .child(text("Sci-Fi · Adventure · 2h 46m").font(ts(12.5, 500.0)).color(white(0.86)));
    let desc = "Paul Atreides unites with the Fremen to seek revenge against the conspirators who destroyed his family.";
    let play = el().h(36.0).px(16.0).radius(8.0).center().fill(ui.t.text)
        .child(row().gap(7.0).items_center()
            .child(ic(&icons::PLAY, 12.0, ui.t.card))
            .child(text("Play").font(ts(13.5, 600.0)).color(ui.t.card)));
    let more = el().h(36.0).px(14.0).radius(8.0).center().fill(Color::srgb(0x121212).alpha(0.72)).border(1.0, white(0.14))
        .child(row().gap(7.0).items_center()
            .child(ic(&icons::INFO, 14.0, white(0.92)))
            .child(text("More info").font(ts(13.5, 500.0)).color(white(0.94))));
    let dots = row().gap(5.0).items_center()
        .child(el().w(16.0).h(4.0).radius(2.0).fill(white(0.95)))
        .child(el().size(4.0, 4.0).radius(2.0).fill(white(0.45)))
        .child(el().size(4.0, 4.0).radius(2.0).fill(white(0.45)));
    let copy = col().gap(10.0)
        .child(eyebrow)
        .child(text(it.title.as_str()).font(ts(36.0, 700.0)).color(Color::srgb(0xffffff)))
        .child(text(desc).font(ts(13.5, 400.0)).color(white(0.82)).max_w(560.0).wrap().max_lines(2))
        .child(row().gap(8.0).items_center().pt(2.0).child(play).child(more));
    el().size(w, h).radius(14.0).clip_rounded(14.0).fill(ui.t.control_track)
        .child(art).child(left).child(bottom)
        .child(el().pin(Some(28.0), None, None, Some(22.0)).child(copy))
        .child(el().pin(None, None, Some(24.0), Some(22.0)).child(dots))
}

pub(super) fn mini_hero(s: &State, ui: &Ui, it: &Item, w: f32, h: f32) -> El {
    let art = backdrop_art(s, ui, it, w, h, 10.0);
    let left = el().pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .linear_gradient(std::f32::consts::FRAC_PI_2, [(0.0, black(0.86)), (0.45, black(0.5)), (0.8, black(0.08)), (1.0, black(0.0))]);
    let bottom = el().pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .linear_gradient(std::f32::consts::PI, [(0.0, black(0.0)), (0.6, black(0.05)), (1.0, black(0.62))]);
    el().size(w, h).radius(10.0).clip_rounded(10.0).fill(ui.t.control_track)
        .child(art).child(left).child(bottom)
        .child(el().pin(Some(14.0), None, None, Some(12.0)).child(
            col().gap(4.0)
                .child(text("FEATURED").font(tr(8.5, 700.0, 0.6)).color(white(0.85)))
                .child(text(it.title.as_str()).font(ts(17.0, 700.0)).color(Color::srgb(0xffffff)))
                .child(el().h(22.0).px(9.0).radius(6.0).center().fill(white(0.92))
                    .child(row().gap(4.0).items_center().child(ic(&icons::PLAY, 8.0, ui.t.card)).child(text("Play").font(ts(10.5, 600.0)).color(ui.t.card))))
        ))
}

// ── Edit rows, banner card and pickers (shared by the desktop concepts) ─────────────────────

fn edit_banner_card(s: &State, ui: &Ui, hero: &Item, h: f32) -> El {
    let t = &ui.t;
    row().w_full().h(h).radius(12.0).fill(Color::srgb(0x242424)).border(1.0, Color::srgb(0x2d2d2d))
        .px(12.0).gap(12.0).items_center()
        .child(ic(&GRIP, 16.0, white(0.35)))
        .child(backdrop_art(s, ui, hero, 124.0, 74.0, 8.0))
        .child(col().gap(3.0).grow(1.0).shrink().min_w(0.0)
            .child(row().gap(8.0).items_center()
                .child(text("Hero banner").font(ts(14.5, 600.0)).color(t.text))
                .child(el().h(19.0).px(7.0).radius(5.0).center().fill(ui.accent().alpha(0.16))
                    .child(text("BANNER").font(tr(9.5, 700.0, 0.55)).color(ui.accent()))))
            .child(text(format!("{} · Featured title", hero.title)).font(ts(12.5, 400.0)).color(t.text_secondary).truncate())
            .child(text("Shows at the top of Home, above every row.").font(ts(11.5, 400.0)).color(t.text_secondary.alpha(0.8)).truncate()))
        .child(btn_s(ui, Some(&IMAGE), "Change", Btn::Secondary))
        .child(pill(ui, true))
}

fn edit_row_card(ui: &Ui, sh: &Shelf, active: bool) -> El {
    let t = &ui.t;
    let ink = if sh.visible { t.text } else { t.text_secondary };
    let mut title_row = row().gap(7.0).items_center()
        .child(text(sh.title).font(ts(14.0, 600.0)).color(ink).truncate());
    if !sh.visible {
        title_row = title_row.child(el().h(19.0).px(7.0).radius(5.0).center().fill(white(0.07))
            .child(text("Hidden").font(ts(10.5, 600.0)).color(t.text_secondary)));
    }
    let mut r = row().w_full().h(68.0).radius(10.0)
        .fill(if active { Color::srgb(0x2a2a2a) } else { Color::srgb(0x222222) })
        .border(1.0, if active { ui.accent().alpha(0.55) } else { white(0.045) })
        .px(12.0).gap(12.0).items_center()
        .child(ic(&GRIP, 16.0, if sh.visible { white(0.42) } else { white(0.2) }))
        .child(icon_tile(ui, sh.glyph, 38.0, 9.0, TileTone::Neutral))
        .child(col().gap(3.0).grow(1.0).shrink().min_w(0.0)
            .child(title_row)
            .child(text(sh.meta()).font(ts(12.0, 400.0)).color(t.text_secondary).truncate()))
        .child(icon_btn(ui, &icons::MORE, 30.0, active, !sh.visible))
        .child(icon_btn(ui, if sh.visible { &EYE } else { &EYE_OFF }, 30.0, false, !sh.visible));
    if !sh.visible { r = r.opacity(0.72); }
    r
}

fn add_row_button(ui: &Ui, hint: bool) -> El {
    let t = &ui.t;
    let mut r = row().w_full().h(46.0).radius(10.0).fill(white(0.02)).border(1.0, white(0.1))
        .px(14.0).gap(9.0).items_center()
        .child(ic(&PLUS, 15.0, ui.accent()))
        .child(text("Add a row").font(ts(13.5, 500.0)).color(t.text));
    if hint {
        r = r.child(el().grow(1.0)).child(text("Smart rows, library picks, genres, collections, playlists, custom filters")
            .font(ts(12.0, 400.0)).color(t.text_secondary).shrink().truncate());
    }
    r
}

// ── Options popover for a row (desktop) ─────────────────────────────────────────────────────

fn toggle_setting_row(ui: &Ui, title: &str, detail: &str, on: bool) -> El {
    let t = &ui.t;
    row().w_full().gap(12.0).items_center().py(9.0)
        .child(col().gap(2.0).grow(1.0).shrink().min_w(0.0)
            .child(text(title).font(ts(13.5, 400.0)).color(t.text))
            .child(text(detail).font(ts(11.5, 400.0)).color(t.text_secondary)))
        .child(pill(ui, on))
}

fn row_options_popover(ui: &Ui, sh: &Shelf) -> El {
    let t = &ui.t;
    let head = row().w_full().items_start().gap(10.0).px(16.0).pt(14.0).pb(12.0)
        .child(icon_tile(ui, sh.glyph, 36.0, 9.0, TileTone::Accent))
        .child(col().gap(2.0).grow(1.0).shrink().min_w(0.0)
            .child(text(sh.title).font(ts(15.0, 600.0)).color(t.text).truncate())
            .child(text("Smart row · from Jellyfin").font(ts(12.0, 400.0)).color(t.text_secondary)))
        .child(ic(&CLOSE, 15.0, t.text_secondary));

    let style_labels = ["Poster", "Landscape", "Compact"];
    let count_labels = ["10", "20", "30"];
    col().w(372.0).radius(10.0).fill(Color::srgb(0x242424)).border(1.0, Color::srgb(0x363636))
        .shadow(20.0, 44.0, black(0.6))
        .child(head)
        .child(divider(ui))
        .child(col().w_full().px(16.0).pt(12.0).pb(10.0).gap(6.0)
            .child(field_label(ui, "TITLE"))
            .child(text_field(ui, sh.title, 338.0))
            .child(el().h(8.0))
            .child(field_label(ui, "CARD STYLE"))
            .child(recessed_picker(ui, &style_labels, sh.style.idx()))
            .child(el().h(8.0))
            .child(row().w_full().items_center().gap(10.0)
                .child(field_label(ui, "ITEMS"))
                .child(el().grow(1.0))
                .child(text(format!("{} per row", count_labels[0])).font(ts(11.5, 400.0)).color(t.text_secondary))
            )
            .child(recessed_picker(ui, &count_labels, 0)))
        .child(divider(ui))
        .child(col().w_full().px(16.0).pt(4.0).pb(4.0)
            .child(toggle_setting_row(ui, "Hide watched items", "Leave out films and episodes you've finished", true))
            .child(divider(ui))
            .child(toggle_setting_row(ui, "Show on Home", "Turn off to keep this row without deleting it", true)))
        .child(divider(ui))
        .child(row().w_full().px(12.0).py(8.0).items_center().gap(8.0)
            .child(el().h(32.0).px(10.0).radius(7.0).center()
                .child(row().gap(6.0).items_center()
                    .child(ic(&icons::TRASH, 13.5, ui.danger()))
                    .child(text("Remove row").font(ts(13.0, 500.0)).color(ui.danger()))))
            .child(el().grow(1.0))
            .child(text("Changes save automatically").font(ts(11.5, 400.0)).color(t.text_secondary.alpha(0.8))))
}

// ── Add-a-row dialog (shared) ───────────────────────────────────────────────────────────────

fn picker_card(ui: &Ui, glyph: &'static Icon, title: &str, detail: &str, added: bool, w: f32) -> El {
    let t = &ui.t;
    row().w(w).h(60.0).radius(10.0).fill(Color::srgb(0x262626)).border(1.0, white(0.055))
        .px(10.0).gap(10.0).items_center()
        .child(icon_tile(ui, glyph, 34.0, 8.0, TileTone::Neutral))
        .child(col().gap(2.0).grow(1.0).shrink().min_w(0.0)
            .child(text(title).font(ts(13.0, 600.0)).color(t.text).truncate())
            .child(text(detail).font(ts(11.5, 400.0)).color(t.text_secondary).truncate()))
        .child(if added {
            el().size(26.0, 26.0).radius(13.0).center().fill(ui.accent().alpha(0.18))
                .child(ic(&CHECK_SMALL, 13.0, ui.accent()))
        } else {
            el().size(26.0, 26.0).radius(13.0).center().fill(white(0.08))
                .child(ic(&PLUS, 13.0, t.text))
        })
}

fn picker_section(ui: &Ui, label: &str, body: El) -> El {
    col().w_full().gap(8.0)
        .child(text(label).font(tr(11.0, 600.0, 0.45)).color(ui.t.text_secondary).px(2.0))
        .child(body)
}

fn picker_grid3(cards: Vec<El>, col_w: f32) -> El {
    let mut rows = col().w_full().gap(10.0);
    let mut it = cards.into_iter();
    loop {
        let a = it.next();
        if a.is_none() { break; }
        let b = it.next();
        let c = it.next();
        let mut r = row().w_full().gap(10.0).items_start();
        if let Some(a) = a { r = r.child(a); }
        if let Some(b) = b { r = r.child(b); }
        if let Some(c) = c { r = r.child(c); }
        let _ = col_w;
        rows = rows.child(r);
    }
    rows
}

fn add_row_dialog(ui: &Ui, w: f32) -> El {
    let t = &ui.t;
    let inner = w - 44.0;
    let col_w = ((inner - 20.0) / 3.0).floor();
    let header = row().w_full().px(22.0).pt(18.0).pb(14.0).items_center().gap(12.0)
        .child(col().gap(3.0).grow(1.0).shrink().min_w(0.0)
            .child(text("Add a row").font(ts(19.0, 600.0)).color(t.text))
            .child(text("Pick something to show on Home. You can reorder it afterwards.").font(SMALL).color(t.text_secondary)))
        .child(row().w(196.0).h(32.0).radius(8.0).fill(Color::srgb(0x1c1c1c)).border(1.0, white(0.07))
            .px(9.0).gap(6.0).items_center()
            .child(ic(&icons::SEARCH, 13.0, t.text_secondary))
            .child(text("Find a row type").font(SMALL).color(t.text_secondary)))
        .child(icon_btn(ui, &CLOSE, 30.0, false, false));
    let tabs = row().w_full().px(22.0).items_center()
        .child(recessed_picker(ui, &["Suggested", "Library", "Collections", "Genres & studios", "Custom"], 0));
    let smart = picker_grid3(vec![
        picker_card(ui, &CLOCK, "Continue Watching", "In-progress films and episodes", false, col_w),
        picker_card(ui, &icons::PLAY_OUTLINE, "Next Up", "Up next from your shows", false, col_w),
        picker_card(ui, &PLUS, "Recently Added", "Newest in Movies and Shows", false, col_w),
        picker_card(ui, &HEART, "Favorites", "Everything you've hearted", false, col_w),
        picker_card(ui, &EYE_OFF, "Unwatched picks", "Films you haven't started yet", false, col_w),
        picker_card(ui, &DICE, "Random picks", "A different mix each time", false, col_w),
    ], col_w);
    let because = picker_grid3(vec![
        picker_card(ui, &SPARKLES, "Because you watched…", "Severance · Sci-fi thrillers", false, col_w),
        picker_card(ui, &SPARKLES, "Because you watched…", "The Bear · Kitchen dramas", false, col_w),
        picker_card(ui, &SPARKLES, "Because you watched…", "Past Lives · Quiet dramas", false, col_w),
    ], col_w);
    let library = picker_grid3(vec![
        picker_card(ui, &icons::FILM, "Recently added · Movies", "Newest in your Movie library", false, col_w),
        picker_card(ui, &icons::TV, "Recently added · Shows", "Newest in your Shows library", false, col_w),
        picker_card(ui, &TAG, "Genre · Science Fiction", "Pick any genre", false, col_w),
        picker_card(ui, &COLLECTION, "Collection · A24", "A collection from Jellyfin", false, col_w),
        picker_card(ui, &PLAYLIST, "Playlist · Friday Night", "A Jellyfin playlist, in order", false, col_w),
        picker_card(ui, &BUILDING, "Studio · A24", "Films from a studio or network", false, col_w),
    ], col_w);
    let smart_grid = col().w_full().gap(10.0).child(smart).child(because);
    let cta = row().w_full().h(52.0).radius(10.0).fill(ui.accent().alpha(0.1)).border(1.0, ui.accent().alpha(0.24))
        .px(12.0).gap(10.0).items_center()
        .child(icon_tile(ui, &FILTER, 32.0, 8.0, TileTone::Accent))
        .child(col().gap(2.0).grow(1.0).shrink().min_w(0.0)
            .child(text("Custom smart filter").font(ts(13.0, 600.0)).color(t.text))
            .child(text("Stack genres, years, ratings and runtime into your own row").font(ts(11.5, 400.0)).color(t.text_secondary).truncate()))
        .child(btn_s(ui, Some(&SPARKLES), "Open builder", Btn::SoftAccent));
    col().w_full()
        .child(header)
        .child(tabs)
        .child(divider(ui))
        .child(col().w_full().px(22.0).pt(14.0).pb(18.0).gap(14.0)
            .child(picker_section(ui, "SMART ROWS", smart_grid))
            .child(picker_section(ui, "FROM YOUR LIBRARIES", library))
            .child(cta))
}

// ── Banner chooser dialog ───────────────────────────────────────────────────────────────────

fn banner_choice(ui: &Ui, label: &str, selected: bool, w: f32, preview: Option<El>) -> El {
    let t = &ui.t;
    let art = match preview {
        Some(e) => e,
        None => el().w(w).h(104.0).radius(8.0).fill(Color::srgb(0x262626)).center().child(ic(&EYE_OFF, 22.0, t.text_secondary)),
    };
    col().w(w).gap(6.0)
        .child(el().w(w).radius(10.0).border(if selected { 2.0 } else { 1.0 }, if selected { ui.accent() } else { white(0.08) })
            .clip_rounded(10.0).child(art))
        .child(row().gap(6.0).items_center()
            .child(text(label).font(ts(12.5, if selected { 600.0 } else { 400.0 })).color(if selected { t.text } else { t.text_secondary }).truncate().grow(1.0))
            .children(selected.then(|| el().size(18.0, 18.0).radius(9.0).fill(ui.accent()).center().child(ic(&CHECK_SMALL, 11.0, Color::srgb(0xffffff))))))
}

fn banner_dialog(s: &State, ui: &Ui, d: &Data) -> El {
    let t = &ui.t;
    let w = 840.0;
    let header = row().w_full().px(22.0).pt(18.0).pb(14.0).items_center().gap(12.0)
        .child(col().gap(3.0).grow(1.0).shrink().min_w(0.0)
            .child(text("Home banner").font(ts(19.0, 600.0)).color(t.text))
            .child(text("Choose a featured title to sit above your rows.").font(SMALL).color(t.text_secondary)))
        .child(icon_btn(ui, &CLOSE, 30.0, false, false));
    let preview = backdrop_art(s, ui, &d.hero, w - 44.0, 200.0, 10.0);
    let mut hero_prev = el().w(w - 44.0).h(200.0).radius(10.0).clip_rounded(10.0).child(preview);
    let left = el().pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .linear_gradient(std::f32::consts::FRAC_PI_2, [(0.0, black(0.85)), (0.45, black(0.4)), (0.8, black(0.0))]);
    hero_prev = hero_prev.child(left).child(el().pin(Some(22.0), None, None, Some(18.0)).child(
        col().gap(5.0)
            .child(text("FEATURED").font(tr(9.5, 700.0, 0.6)).color(white(0.85)))
            .child(text(d.hero.title.as_str()).font(ts(26.0, 700.0)).color(Color::srgb(0xffffff)))
            .child(text("Sci-Fi · Adventure · 2h 46m").font(ts(12.0, 400.0)).color(white(0.8)))));
    let toggle = row().w_full().items_center().gap(12.0).py(4.0)
        .child(col().gap(2.0).grow(1.0)
            .child(text("Show a banner on Home").font(ts(13.5, 500.0)).color(t.text))
            .child(text("Off gives you a clean list of rows starting right at the top.").font(ts(12.0, 400.0)).color(t.text_secondary)))
        .child(pill(ui, true));
    let cell_w = ((w - 44.0 - 20.0) / 3.0).floor();
    let card = |it: &Item, selected: bool| -> El {
        let art = backdrop_art(s, ui, it, cell_w, 104.0, 8.0);
        let mut stack = el().w(cell_w).h(104.0).radius(8.0).clip_rounded(8.0).child(art);
        stack = stack.child(el().pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
            .linear_gradient(std::f32::consts::PI, [(0.0, black(0.0)), (0.6, black(0.1)), (1.0, black(0.75))]));
        if selected {
            stack = stack.child(el().absolute(8.0, 8.0).size(20.0, 20.0).radius(10.0).fill(ui.accent()).center()
                .child(ic(&CHECK_SMALL, 12.0, Color::srgb(0xffffff))));
        }
        stack
    };
    let choices = row().w_full().gap(10.0)
        .child(banner_choice(ui, d.hero.title.as_str(), true, cell_w, Some(card(&d.hero, true))))
        .child(banner_choice(ui, "Severance", false, cell_w, Some(card(&need(s, "Severance"), false))))
        .child(banner_choice(ui, "The Bear", false, cell_w, Some(card(&need(s, "The Bear"), false))));
    let choices2 = row().w_full().gap(10.0)
        .child(banner_choice(ui, "Andor", false, cell_w, Some(card(&need(s, "Andor"), false))))
        .child(banner_choice(ui, "Past Lives", false, cell_w, Some(card(&need(s, "Past Lives"), false))))
        .child(banner_choice(ui, "No banner", false, cell_w, None));
    col().w_full()
        .child(header)
        .child(divider(ui))
        .child(col().w_full().px(22.0).pt(16.0).pb(18.0).gap(12.0)
            .child(hero_prev)
            .child(toggle)
            .child(el().h(2.0))
            .child(field_label(ui, "FEATURED TITLE"))
            .child(choices)
            .child(choices2)
            .child(row().w_full().items_center().gap(10.0).pt(6.0)
                .child(text("The banner uses the title's Jellyfin backdrop and logo-free title.").font(ts(11.5, 400.0)).color(t.text_secondary))
                .child(el().grow(1.0))
                .child(btn(ui, None, "Done", Btn::Primary))))
}

// ── CONCEPT 1: Edit in place ────────────────────────────────────────────────────────────────

fn c1_body(s: &State, ui: &Ui, edit: bool, active_row: Option<usize>) -> El {
    let t = &ui.t;
    let d = data(s);
    let shs = shelves(&d);
    if !edit {
        let top = row().w_full().px(24.0).pt(20.0).h(52.0).items_center()
            .child(el().grow(1.0))
            .child(btn_s(ui, Some(&icons::PENCIL), "Edit Home", Btn::Secondary));
        let mut c = col().w_full()
            .child(top)
            .child(el().h(12.0))
            .child(row().w_full().px(24.0).child(hero_banner(s, ui, &d.hero, 1376.0, 228.0)))
            .child(el().h(18.0));
        for sh in shs.iter().filter(|s| s.visible).take(2) {
            c = c.child(shelf_row(s, ui, sh, true)).child(el().h(22.0));
        }
        return panel_shell(ui).child(c);
    }
    let top = row().w_full().px(24.0).pt(20.0).h(56.0).items_center().gap(10.0)
        .child(text("Editing Home").font(ts(16.0, 600.0)).color(t.text))
        .child(el().h(18.0).w(1.0).fill(white(0.12)))
        .child(text("Drag rows to reorder. Changes save as you go.").font(SMALL).color(t.text_secondary))
        .child(el().grow(1.0))
        .child(btn(ui, Some(&CHECK_SMALL), "Done", Btn::Primary));
    let mut list = col().w_full().gap(8.0);
    for (i, sh) in shs.iter().enumerate() {
        list = list.child(edit_row_card(ui, sh, active_row == Some(i)));
    }
    let visible = shs.iter().filter(|s| s.visible).count();
    let hidden = shs.len() - visible;
    let content = col().w_full().px(24.0)
        .child(top)
        .child(el().h(14.0))
        .child(edit_banner_card(s, ui, &d.hero, 112.0))
        .child(el().h(18.0))
        .child(row().w_full().px(2.0).items_center().gap(8.0)
            .child(field_label(ui, "ROWS"))
            .child(el().grow(1.0))
            .child(text(format!("{} shown · {} hidden", visible, hidden)).font(ts(11.5, 400.0)).color(t.text_secondary)))
        .child(el().h(8.0))
        .child(list)
        .child(el().h(14.0))
        .child(add_row_button(ui, true))
        .child(el().h(10.0))
        .child(text("Rows are saved to your Jellyfin profile, so they follow you to other devices.").font(ts(11.5, 400.0)).color(t.text_secondary.alpha(0.8)).px(2.0));
    panel_shell(ui).child(content)
}

fn c1_normal(s: &State, ui: &Ui) -> El {
    desktop(ui, 0, None, c1_body(s, ui, false, None), vec![])
}

fn c1_edit(s: &State, ui: &Ui) -> El {
    desktop(ui, 0, None, c1_body(s, ui, true, None), vec![])
}

fn c1_options(s: &State, ui: &Ui) -> El {
    let d = data(s);
    let shs = shelves(&d);
    let pop = el().absolute(0.0, 0.0).w_full().h_full()
        .child(el().absolute(1036.0, 330.0).child(row_options_popover(ui, &shs[0])));
    desktop(ui, 0, None, c1_body(s, ui, true, Some(0)), vec![scrim(0.26), pop])
}

fn c1_add(s: &State, ui: &Ui) -> El {
    desktop(ui, 0, None, c1_body(s, ui, true, None), vec![scrim(0.58), modal_layer(ui, 900.0, add_row_dialog(ui, 900.0))])
}

fn c1_banner(s: &State, ui: &Ui) -> El {
    let d = data(s);
    desktop(ui, 0, None, c1_body(s, ui, true, None), vec![scrim(0.6), modal_layer(ui, 840.0, banner_dialog(s, ui, &d))])
}

// ── Shared full-width segmented control (studio inspector / drawer) ─────────────────────────

fn wide_seg(ui: &Ui, labels: &[&str], selected: usize) -> El {
    let t = &ui.t;
    let mut r = row().w_full().padding(3.0).radius(10.0).fill(Color::srgb(0x0b0b0b)).gap(2.0);
    for (i, label) in labels.iter().enumerate() {
        let on = i == selected;
        r = r.child(el().grow(1.0).h(32.0).radius(8.0).center()
            .fill(if on { Color::srgb(0x2c2c2c) } else { Color::TRANSPARENT })
            .border(1.0, if on { white(0.08) } else { Color::TRANSPARENT })
            .child(text(*label).font(ts(13.0, if on { 600.0 } else { 500.0 })).color(if on { t.text } else { t.text_secondary })));
    }
    r
}

fn toggle_card_row(ui: &Ui, title: &str, detail: &str, on: bool) -> El {
    let t = &ui.t;
    row().w_full().min_h(56.0).px(14.0).py(8.0).gap(12.0).items_center()
        .child(col().gap(2.0).grow(1.0).shrink().min_w(0.0)
            .child(text(title).font(ts(13.5, 400.0)).color(t.text))
            .child(text(detail).font(ts(11.5, 400.0)).color(t.text_secondary).truncate()))
        .child(pill(ui, on))
}

fn toggle_card(ui: &Ui, a: (&str, &str, bool), b: Option<(&str, &str, bool)>) -> El {
    let mut c = col().w_full().radius(12.0).clip_rounded(12.0).fill(Color::srgb(0x242424)).border(1.0, Color::srgb(0x2b2b2b));
    c = c.child(toggle_card_row(ui, a.0, a.1, a.2));
    if let Some(b) = b {
        c = c.child(el().w_full().h(1.0).fill(Color::srgb(0x2e2e2e)).mx(14.0));
        c = c.child(toggle_card_row(ui, b.0, b.1, b.2));
    }
    c
}

// ── Studio sidebar and settings-like chrome (Concept 2) ─────────────────────────────────────

fn nav_row(ui: &Ui, glyph: &'static Icon, label: &str, selected: bool) -> El {
    let t = &ui.t;
    let ink = if selected { t.text } else { t.text_secondary };
    row().w_full().h(30.0).px(9.0).gap(9.0).radius(6.0).items_center()
        .fill(if selected { Color::srgb(0x3a3a3a) } else { Color::TRANSPARENT })
        .child(ic(glyph, 15.0, ink))
        .child(text(label).font(ts(13.0, 400.0)).color(ink).grow(1.0).truncate())
}

fn nav_group(ui: &Ui, title: &str, rows: Vec<El>) -> El {
    let mut c = col().w_full().gap(1.0)
        .child(text(title).font(ts(11.0, 600.0)).color(ui.t.text_secondary.alpha(0.8)).px(9.0).pt(12.0).pb(3.0));
    for r in rows { c = c.child(r); }
    c
}

fn studio_sidebar(ui: &Ui) -> El {
    let t = &ui.t;
    let search = row().w_full().h(32.0).pl(9.0).pr(9.0).gap(6.0).items_center().radius(7.0)
        .fill(Color::srgb(0x1c1c1c)).border(1.0, Color::srgb(0x2b2b2b))
        .child(ic(&icons::SEARCH, 13.0, t.text_secondary))
        .child(text("Search settings").font(SMALL).color(t.text_secondary));
    col().w(246.0).h_full().pl(18.0).pr(12.0).pt(12.0).pb(12.0).gap(14.0)
        .child(search)
        .child(col().w_full().gap(0.0)
            .child(nav_group(ui, "Account", vec![
                nav_row(ui, &icons::USER, "Profile", false),
                nav_row(ui, &icons::SERVER, "Accounts & Servers", false),
                nav_row(ui, &icons::HOME, "Home", true),
                nav_row(ui, &icons::CHART, "Watch stats", false),
            ]))
            .child(nav_group(ui, "Playback", vec![
                nav_row(ui, &icons::PLAY_OUTLINE, "Playback", false),
                nav_row(ui, &icons::CAPTIONS, "Subtitles & Audio", false),
                nav_row(ui, &icons::DOWNLOAD, "Downloads", false),
            ]))
            .child(nav_group(ui, "App", vec![
                nav_row(ui, &icons::STORAGE, "Storage & Cache", false),
                nav_row(ui, &icons::REFRESH, "Updates", false),
                nav_row(ui, &icons::FLASK, "Labs", false),
                nav_row(ui, &icons::INFO, "About", false),
            ])))
}

fn studio_banner_card(s: &State, ui: &Ui, hero: &Item) -> El {
    let t = &ui.t;
    row().w_full().h(112.0).radius(12.0).fill(Color::srgb(0x242424)).border(1.0, Color::srgb(0x2d2d2d))
        .px(12.0).gap(14.0).items_center()
        .child(backdrop_art(s, ui, hero, 160.0, 88.0, 8.0))
        .child(col().gap(4.0).grow(1.0).shrink().min_w(0.0)
            .child(row().gap(8.0).items_center()
                .child(text("Hero banner").font(ts(14.5, 600.0)).color(t.text))
                .child(el().h(19.0).px(7.0).radius(5.0).center().fill(ui.accent().alpha(0.16))
                    .child(text("ON").font(tr(9.5, 700.0, 0.55)).color(ui.accent()))))
            .child(text(format!("{} · Featured title", hero.title)).font(ts(12.5, 500.0)).color(Color::srgb(0xd4d4d4)).truncate())
            .child(text("Shown at the top of Home, above every row.").font(ts(11.5, 400.0)).color(t.text_secondary).truncate()))
        .child(btn_s(ui, Some(&IMAGE), "Change", Btn::Secondary))
        .child(pill(ui, true))
}

fn studio_row(ui: &Ui, sh: &Shelf, active: bool) -> El {
    let t = &ui.t;
    let mut title_row = row().gap(6.0).items_center()
        .child(text(sh.title).font(ts(14.0, if active { 600.0 } else { 500.0 })).color(if sh.visible { t.text } else { t.text_secondary }).truncate());
    if !sh.visible {
        title_row = title_row.child(el().h(18.0).px(6.0).radius(5.0).center().fill(white(0.07))
            .child(text("Hidden").font(ts(10.5, 600.0)).color(t.text_secondary)));
    }
    let mut r = row().w_full().h(56.0).px(12.0).gap(10.0).items_center()
        .fill(if active { Color::srgb(0x2c2c2c) } else { Color::TRANSPARENT })
        .child(ic(&GRIP, 15.0, white(0.36)))
        .child(icon_tile(ui, sh.glyph, 30.0, 7.0, if active { TileTone::Accent } else { TileTone::Neutral }))
        .child(col().gap(2.0).grow(1.0).shrink().min_w(0.0)
            .child(title_row)
            .child(text(sh.meta()).font(ts(11.5, 400.0)).color(t.text_secondary).truncate()))
        .child(pill(ui, sh.visible))
        .child(icon_btn(ui, &icons::MORE, 26.0, false, true));
    if !sh.visible { r = r.opacity(0.7); }
    r
}

fn studio_rows_card(ui: &Ui, shs: &[Shelf], active: Option<usize>) -> El {
    let mut c = col().w_full().radius(12.0).clip_rounded(12.0).fill(Color::srgb(0x242424)).border(1.0, Color::srgb(0x2b2b2b));
    for (i, sh) in shs.iter().enumerate() {
        if i > 0 { c = c.child(el().w_full().h(1.0).fill(Color::srgb(0x2e2e2e)).mx(12.0)); }
        c = c.child(studio_row(ui, sh, active == Some(i)));
    }
    c
}

fn studio_left(s: &State, ui: &Ui, shs: &[Shelf], active: Option<usize>) -> El {
    let t = &ui.t;
    let shown = shs.iter().filter(|x| x.visible).count();
    let hidden = shs.len() - shown;
    let d = data(s);
    let add = row().w_full().h(40.0).radius(8.0).fill(white(0.015)).border(1.0, white(0.1)).px(12.0).gap(8.0).items_center()
        .child(ic(&PLUS, 14.0, ui.accent()))
        .child(text("Add a row").font(ts(13.0, 500.0)).color(t.text).grow(1.0))
        .child(text("Smart, library, genre, collection, playlist, filter").font(ts(11.5, 400.0)).color(t.text_secondary));
    col().w(648.0).child(
        col().w_full().px(28.0).pt(22.0).pb(26.0).gap(0.0)
            .child(field_label(ui, "BANNER"))
            .child(el().h(8.0))
            .child(studio_banner_card(s, ui, &d.hero))
            .child(el().h(22.0))
            .child(row().w_full().px(2.0).items_center()
                .child(field_label(ui, "ROWS"))
                .child(el().grow(1.0))
                .child(text(format!("{} shown · {} hidden", shown, hidden)).font(ts(11.5, 400.0)).color(t.text_secondary)))
            .child(el().h(8.0))
            .child(studio_rows_card(ui, shs, active))
            .child(el().h(12.0))
            .child(add)
            .child(el().h(14.0))
            .child(row().gap(7.0).items_start().px(2.0)
                .child(ic(&icons::INFO, 13.0, t.text_secondary.alpha(0.75)))
                .child(text("Rows read straight from your Jellyfin server. Splice fills in the artwork, counts and progress.")
                    .font(ts(11.5, 400.0)).color(t.text_secondary).wrap())))
}

fn mini_preview(s: &State, ui: &Ui, d: &Data, shs: &[Shelf]) -> El {
    let t = &ui.t;
    let fw = 382.0;
    let shown: Vec<&Shelf> = shs.iter().filter(|x| x.visible).take(2).collect();
    let top = row().w_full().h(30.0).px(10.0).gap(4.0).items_center().fill(Color::srgb(0x080808))
        .child(el().size(5.0, 5.0).radius(2.5).fill(white(0.2)))
        .child(el().size(5.0, 5.0).radius(2.5).fill(white(0.2)))
        .child(el().size(5.0, 5.0).radius(2.5).fill(white(0.2)))
        .child(text("Splice").font(ts(10.0, 600.0)).color(t.text).pl(3.0))
        .child(el().grow(1.0))
        .child(el().w(52.0).h(14.0).radius(4.0).fill(white(0.06)).border(1.0, white(0.06)))
        .child(el().size(14.0, 14.0).radius(7.0).fill(Color::srgb(0x2b2b2b)));
    let mut body = col().w_full().px(12.0).pt(10.0).pb(12.0).gap(10.0)
        .child(mini_hero(s, ui, &d.hero, fw - 24.0, 128.0));
    for sh in shown {
        let inner = match sh.style {
            Style::Landscape => {
                let w = ((fw - 24.0 - 8.0) / 2.0).floor();
                let r = sh.items.iter().take(2).fold(row().gap(8.0), |r, it| {
                    let h = (w * 9.0 / 16.0).round();
                    r.child(col().w(w).gap(3.0)
                        .child(backdrop_art(s, ui, it, w, h, 6.0))
                        .child(text(it.title.as_str()).font(ts(9.5, 500.0)).color(t.text).truncate()))
                });
                r
            }
            _ => {
                let r = sh.items.iter().take(5).fold(row().gap(7.0), |r, it| r.child(poster_art(s, ui, it, 62.0, 6.0)));
                r
            }
        };
        body = body.child(col().w_full().gap(6.0)
            .child(text(sh.title).font(ts(11.0, 600.0)).color(t.text).truncate())
            .child(inner));
    }
    el().w(fw).radius(12.0).clip_rounded(12.0).fill(Color::srgb(0x101010)).border(1.0, Color::srgb(0x2e2e2e))
        .child(col().w_full().child(top).child(body))
}

fn studio_preview_col(s: &State, ui: &Ui, d: &Data, shs: &[Shelf]) -> El {
    let t = &ui.t;
    let tips = ["Drag rows to reorder", "Switch a row off to hide it, keeping its settings", "Each row keeps its own card style, count and watched rule"];
    let mut tip_list = col().w_full().gap(8.0);
    for tip in tips {
        tip_list = tip_list.child(row().w_full().gap(8.0).items_center()
            .child(el().size(4.0, 4.0).radius(2.0).fill(ui.accent().alpha(0.8)))
            .child(text(tip).font(ts(12.0, 400.0)).color(t.text_secondary).wrap()));
    }
    col().w_full().px(24.0).pt(22.0).pb(24.0).gap(0.0)
        .child(row().w_full().items_center()
            .child(field_label(ui, "LIVE PREVIEW"))
            .child(el().grow(1.0))
            .child(text("Updates as you edit").font(ts(11.5, 400.0)).color(t.text_secondary)))
        .child(el().h(10.0))
        .child(mini_preview(s, ui, d, shs))
        .child(el().h(14.0))
        .child(row().w_full().gap(8.0).items_start().px(2.0)
            .child(ic(&CHECK_SMALL, 13.0, ui.accent()))
            .child(text("Saved to leo's Jellyfin profile. Your layout follows this profile to Splice on other devices.")
                .font(ts(11.5, 400.0)).color(t.text_secondary).wrap()))
        .child(el().h(18.0))
        .child(el().w_full().h(1.0).fill(Color::srgb(0x252525)))
        .child(el().h(16.0))
        .child(tip_list)
}

fn studio_options_col(ui: &Ui, sh: &Shelf) -> El {
    let t = &ui.t;
    let header = row().w_full().items_center()
        .child(field_label(ui, "ROW OPTIONS"))
        .child(el().grow(1.0))
        .child(text("Back to preview").font(ts(11.5, 400.0)).color(t.text_secondary))
        .child(el().w(6.0))
        .child(ic(&CLOSE, 14.0, t.text_secondary));
    let head = row().w_full().gap(11.0).items_center().pt(14.0)
        .child(icon_tile(ui, sh.glyph, 38.0, 9.0, TileTone::Accent))
        .child(col().gap(2.0).grow(1.0).shrink().min_w(0.0)
            .child(text(sh.title).font(ts(16.0, 600.0)).color(t.text).truncate())
            .child(text("Smart row · from Jellyfin").font(ts(12.0, 400.0)).color(t.text_secondary)));
    col().w_full().px(24.0).pt(22.0).pb(24.0).gap(0.0)
        .child(header)
        .child(head)
        .child(el().h(14.0))
        .child(el().w_full().h(1.0).fill(Color::srgb(0x252525)))
        .child(el().h(16.0))
        .child(field_label(ui, "TITLE"))
        .child(el().h(6.0))
        .child(text_field(ui, sh.title, 100.0).w_full())
        .child(el().h(16.0))
        .child(field_label(ui, "CARD STYLE"))
        .child(el().h(6.0))
        .child(wide_seg(ui, &["Poster", "Landscape", "Compact"], sh.style.idx()))
        .child(el().h(16.0))
        .child(row().w_full().items_center()
            .child(field_label(ui, "ITEMS"))
            .child(el().grow(1.0))
            .child(text("Per row before scrolling").font(ts(11.5, 400.0)).color(t.text_secondary)))
        .child(el().h(6.0))
        .child(wide_seg(ui, &["10", "20", "30"], 0))
        .child(el().h(18.0))
        .child(toggle_card(ui, ("Hide watched items", "Leave out films and episodes you've finished", true), Some(("Show on Home", "Turn off to keep the row without deleting it", true))))
        .child(el().h(16.0))
        .child(row().w_full().h(38.0).radius(8.0).center().fill(ui.danger().alpha(0.08)).border(1.0, ui.danger().alpha(0.2))
            .child(row().gap(7.0).items_center()
                .child(ic(&icons::TRASH, 14.0, ui.danger()))
                .child(text("Remove row").font(ts(13.0, 500.0)).color(ui.danger()))))
}

fn studio_banner_choice(ui: &Ui, label: &str, selected: bool, w: f32, art: Option<El>) -> El {
    let t = &ui.t;
    let img = match art {
        Some(a) => el().w(w).h(98.0).radius(9.0).clip_rounded(9.0).border(if selected { 2.0 } else { 1.0 }, if selected { ui.accent() } else { white(0.08) }).child(a),
        None => el().w(w).h(98.0).radius(9.0).fill(Color::srgb(0x252525)).border(1.0, white(0.08)).center().child(ic(&EYE_OFF, 20.0, t.text_secondary)),
    };
    let mut caption = row().w_full().gap(6.0).items_center()
        .child(text(label).font(ts(12.5, if selected { 600.0 } else { 400.0 })).color(if selected { t.text } else { t.text_secondary }).truncate().grow(1.0));
    if selected {
        caption = caption.child(el().size(17.0, 17.0).radius(8.5).fill(ui.accent()).center().child(ic(&CHECK_SMALL, 10.0, Color::srgb(0xffffff))));
    }
    col().w(w).gap(5.0).child(img).child(caption)
}

fn studio_banner_col(s: &State, ui: &Ui, d: &Data) -> El {
    let t = &ui.t;
    let header = row().w_full().items_center()
        .child(field_label(ui, "BANNER"))
        .child(el().grow(1.0))
        .child(text("Back to preview").font(ts(11.5, 400.0)).color(t.text_secondary))
        .child(el().w(6.0))
        .child(ic(&CLOSE, 14.0, t.text_secondary));
    let cell_w = 173.0;
    let make_art = |it: &Item| -> El {
        let stack = el().w(cell_w).h(98.0).child(backdrop_art(s, ui, it, cell_w, 98.0, 0.0));
        stack.child(el().pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
            .linear_gradient(std::f32::consts::PI, [(0.0, black(0.0)), (0.55, black(0.08)), (1.0, black(0.72))]))
    };
    let grid = col().w_full().gap(10.0)
        .child(row().w_full().gap(10.0)
            .child(studio_banner_choice(ui, d.hero.title.as_str(), true, cell_w, Some(make_art(&d.hero))))
            .child(studio_banner_choice(ui, "Severance", false, cell_w, Some(make_art(&need(s, "Severance"))))))
        .child(row().w_full().gap(10.0)
            .child(studio_banner_choice(ui, "The Bear", false, cell_w, Some(make_art(&need(s, "The Bear")))))
            .child(studio_banner_choice(ui, "Andor", false, cell_w, Some(make_art(&need(s, "Andor"))))))
        .child(row().w_full().gap(10.0)
            .child(studio_banner_choice(ui, "Past Lives", false, cell_w, Some(make_art(&need(s, "Past Lives")))))
            .child(studio_banner_choice(ui, "No banner", false, cell_w, None)));
    col().w_full().px(24.0).pt(22.0).pb(24.0).gap(0.0)
        .child(header)
        .child(el().h(14.0))
        .child(mini_hero(s, ui, &d.hero, 382.0, 160.0))
        .child(el().h(10.0))
        .child(row().w_full().items_center().gap(10.0)
            .child(col().gap(2.0).grow(1.0)
                .child(text("Show a banner on Home").font(ts(13.5, 500.0)).color(t.text))
                .child(text("Off starts Home cleanly at the first row.").font(ts(11.5, 400.0)).color(t.text_secondary)))
            .child(pill(ui, true)))
        .child(el().h(14.0))
        .child(field_label(ui, "FEATURED TITLE"))
        .child(el().h(8.0))
        .child(grid)
        .child(el().h(14.0))
        .child(text("The banner uses the title's Jellyfin backdrop. No custom image to upload.").font(ts(11.5, 400.0)).color(t.text_secondary).wrap())
}

// ── Concept 2: Home Studio ──────────────────────────────────────────────────────────────────

#[derive(Clone, Copy, PartialEq, Eq)]
enum StudioMode { Layout, Options(usize), Banner }

fn studio_panel(s: &State, ui: &Ui, mode: StudioMode) -> El {
    let t = &ui.t;
    let d = data(s);
    let shs = shelves(&d);
    let active = match mode { StudioMode::Options(i) => Some(i), _ => None };
    let header = row().w_full().px(28.0).pt(24.0).pb(16.0).items_center().gap(14.0)
        .child(col().gap(3.0).grow(1.0).shrink().min_w(0.0)
            .child(text("Home").font(tr(22.0, 700.0, -0.015)).color(t.text))
            .child(text("Choose what's on your Home screen, and in what order.").font(SMALL).color(t.text_secondary)))
        .child(row().gap(6.0).items_center()
            .child(ic(&CHECK_SMALL, 13.0, ui.accent()))
            .child(text("Saved to your profile").font(ts(12.0, 400.0)).color(t.text_secondary)))
        .child(btn(ui, Some(&CHECK_SMALL), "Done", Btn::Primary));
    let right = match mode {
        StudioMode::Layout => studio_preview_col(s, ui, &d, &shs),
        StudioMode::Options(i) => studio_options_col(ui, &shs[i.min(shs.len() - 1)]),
        StudioMode::Banner => studio_banner_col(s, ui, &d),
    };
    let left = studio_left(s, ui, &shs, active);
    let content = row().w_full().grow(1.0).min_h(0.0).items_start()
        .child(left)
        .child(el().w(1.0).h_full().fill(Color::srgb(0x262626)))
        .child(el().grow(1.0).h_full().child(right));
    panel_shell(ui).child(col().w_full().h_full()
        .child(header)
        .child(el().w_full().h(1.0).fill(Color::srgb(0x2e2e2e)))
        .child(content))
}

fn c2_window(s: &State, ui: &Ui, mode: StudioMode, overlays: Vec<El>) -> El {
    let body = row().w_full().h_full().fill(ui.t.bg).pr(8.0).pb(8.0)
        .child(studio_sidebar(ui))
        .child(studio_panel(s, ui, mode).grow(1.0).min_h(0.0).h_full());
    settings_window(ui, "Home", body, overlays)
}

fn plain_home_body(s: &State, ui: &Ui) -> El {
    let d = data(s);
    let shs = shelves(&d);
    let mut c = col().w_full()
        .child(el().h(24.0))
        .child(row().w_full().px(24.0).child(hero_banner(s, ui, &d.hero, 1376.0, 236.0)))
        .child(el().h(18.0));
    for sh in shs.iter().filter(|x| x.visible).take(2) {
        c = c.child(shelf_row(s, ui, sh, true)).child(el().h(20.0));
    }
    panel_shell(ui).child(c)
}

fn sliders_entry(ui: &Ui) -> El {
    let t = &ui.t;
    el().size(28.0, 28.0).radius(7.0).border(1.0, t.card_border).fill(t.control_track).center()
        .child(ic(&icons::SLIDERS, 14.0, t.text_secondary))
}

fn c2_normal(s: &State, ui: &Ui) -> El {
    desktop(ui, 0, None, plain_home_body(s, ui), vec![])
}
fn c2_studio(s: &State, ui: &Ui) -> El { c2_window(s, ui, StudioMode::Layout, vec![]) }
fn c2_options(s: &State, ui: &Ui) -> El { c2_window(s, ui, StudioMode::Options(0), vec![]) }
fn c2_banner(s: &State, ui: &Ui) -> El { c2_window(s, ui, StudioMode::Banner, vec![]) }
fn c2_add(s: &State, ui: &Ui) -> El {
    c2_window(s, ui, StudioMode::Layout, vec![scrim(0.58), modal_layer(ui, 900.0, add_row_dialog(ui, 900.0))])
}

// ── Concept 3: Customize drawer ─────────────────────────────────────────────────────────────

fn drawer_shell(ui: &Ui, header: El, body: El, footer: El, h: f32) -> El {
    let t = &ui.t;
    let _ = t;
    col().w(408.0).radius(14.0).fill(Color::srgb(0x1e1e1e)).border(1.0, Color::srgb(0x353535))
        .shadow(22.0, 56.0, black(0.6)).clip_rounded(14.0).h(h)
        .child(header)
        .child(el().w_full().h(1.0).fill(Color::srgb(0x2f2f2f)))
        .child(col().w_full().grow(1.0).min_h(0.0).child(body))
        .child(el().w_full().h(1.0).fill(Color::srgb(0x2f2f2f)))
        .child(footer)
}

fn drawer_layer(ui: &Ui, drawer: El, h: f32) -> El {
    let _ = ui;
    el().absolute(0.0, 0.0).w_full().h_full().child(el().absolute(1024.0, 60.0).h(h).child(drawer))
}

fn drawer_header(ui: &Ui, title: &str, sub: &str, back: bool) -> El {
    let t = &ui.t;
    let lead = if back { ic(&icons::CHEVRON_LEFT, 17.0, t.text_secondary) } else { ic(&icons::SLIDERS, 16.0, ui.accent()) };
    row().w_full().px(16.0).pt(14.0).pb(13.0).gap(9.0).items_center()
        .child(el().size(26.0, 26.0).radius(7.0).center().fill(white(0.04)).child(lead))
        .child(col().gap(1.0).grow(1.0).shrink().min_w(0.0)
            .child(text(title).font(ts(15.5, 600.0)).color(t.text).truncate())
            .child(text(sub).font(ts(11.5, 400.0)).color(t.text_secondary).truncate()))
        .child(icon_btn(ui, &CLOSE, 28.0, false, false))
}

fn drawer_footer(ui: &Ui, note: &str, primary: &str, danger: bool) -> El {
    let t = &ui.t;
    let mut r = row().w_full().px(14.0).py(12.0).gap(10.0).items_center()
        .child(ic(&CHECK_SMALL, 13.0, ui.accent()))
        .child(text(note).font(ts(11.5, 400.0)).color(t.text_secondary).grow(1.0).shrink().min_w(0.0));
    if danger {
        r = r.child(btn_s(ui, Some(&icons::TRASH), "Remove row", Btn::DangerSoft));
    }
    r = r.child(btn(ui, Some(&CHECK_SMALL), primary, Btn::Primary));
    r
}

fn drawer_banner_slot(s: &State, ui: &Ui, hero: &Item) -> El {
    let t = &ui.t;
    row().w_full().h(64.0).radius(10.0).fill(Color::srgb(0x242424)).border(1.0, Color::srgb(0x2e2e2e))
        .px(10.0).gap(10.0).items_center()
        .child(backdrop_art(s, ui, hero, 76.0, 44.0, 6.0))
        .child(col().gap(2.0).grow(1.0).shrink().min_w(0.0)
            .child(text("Hero banner").font(ts(13.5, 500.0)).color(t.text))
            .child(text(hero.title.as_str()).font(ts(12.0, 400.0)).color(t.text_secondary).truncate()))
        .child(ic(&CHEVRON_RIGHT, 14.0, t.text_secondary.alpha(0.7)))
}

fn drawer_row(ui: &Ui, sh: &Shelf, active: bool) -> El {
    let t = &ui.t;
    let title_ink = if sh.visible { t.text } else { t.text_secondary };
    let mut r = row().w_full().h(58.0).px(10.0).gap(9.0).items_center()
        .fill(if active { Color::srgb(0x2c2c2c) } else { Color::TRANSPARENT })
        .child(ic(&GRIP, 15.0, white(0.34)))
        .child(icon_tile(ui, sh.glyph, 28.0, 7.0, if active { TileTone::Accent } else { TileTone::Neutral }))
        .child(col().gap(2.0).grow(1.0).shrink().min_w(0.0)
            .child(row().gap(6.0).items_center()
                .child(text(sh.title).font(ts(13.5, 500.0)).color(title_ink).truncate())
                .children((!sh.visible).then(|| el().h(17.0).px(5.0).radius(4.0).center().fill(white(0.07))
                    .child(text("Hidden").font(ts(10.0, 600.0)).color(t.text_secondary)))))
            .child(text(format!("{} · {} items", sh.style.label(), sh.count)).font(ts(11.5, 400.0)).color(t.text_secondary).truncate()))
        .child(ic(if sh.visible { &EYE } else { &EYE_OFF }, 17.0, if sh.visible { t.text_secondary } else { t.text_secondary.alpha(0.45) }))
        .child(ic(&CHEVRON_RIGHT, 13.0, t.text_secondary.alpha(0.55)));
    if !sh.visible { r = r.opacity(0.62); }
    r
}

fn drawer_rows_card(ui: &Ui, shs: &[Shelf], active: Option<usize>) -> El {
    let mut c = col().w_full().radius(10.0).clip_rounded(10.0).fill(Color::srgb(0x242424)).border(1.0, Color::srgb(0x2e2e2e));
    for (i, sh) in shs.iter().enumerate() {
        if i > 0 { c = c.child(el().w_full().h(1.0).fill(Color::srgb(0x303030)).mx(10.0)); }
        c = c.child(drawer_row(ui, sh, active == Some(i)));
    }
    c
}

fn drawer_add_button(ui: &Ui) -> El {
    let t = &ui.t;
    row().w_full().h(42.0).radius(9.0).fill(Color::srgb(0x242424)).border(1.0, Color::srgb(0x343434))
        .px(12.0).gap(8.0).items_center()
        .child(ic(&PLUS, 14.0, ui.accent()))
        .child(text("Add a row").font(ts(13.5, 500.0)).color(t.text).grow(1.0))
        .child(text("Smart, library, custom").font(ts(11.5, 400.0)).color(t.text_secondary))
}

fn drawer_layout(s: &State, ui: &Ui) -> El {
    let d = data(s);
    let shs = shelves(&d);
    let shown = shs.iter().filter(|x| x.visible).count();
    let hidden = shs.len() - shown;
    let header = drawer_header(ui, "Customize Home", "Leo · synced to this profile", false);
    let body = col().w_full().grow(1.0).px(14.0).pt(14.0).pb(12.0).gap(0.0)
        .child(drawer_banner_slot(s, ui, &d.hero))
        .child(el().h(16.0))
        .child(row().w_full().px(2.0).items_center()
            .child(field_label(ui, "ROWS"))
            .child(el().grow(1.0))
            .child(text(format!("{} shown · {} hidden", shown, hidden)).font(ts(11.5, 400.0)).color(ui.t.text_secondary)))
        .child(el().h(8.0))
        .child(drawer_rows_card(ui, &shs, None))
        .child(el().h(12.0))
        .child(drawer_add_button(ui))
        .child(el().grow(1.0));
    let footer = drawer_footer(ui, "Saved to your Jellyfin profile", "Done", false);
    drawer_shell(ui, header, body, footer, 664.0)
}

fn drawer_options(s: &State, ui: &Ui) -> El {
    let t = &ui.t;
    let _ = t;
    let d = data(s);
    let shs = shelves(&d);
    let sh = &shs[0];
    let header = drawer_header(ui, "Continue Watching", "Row options", true);
    let strip = row().w_full().gap(9.0).padding(12.0)
        .children(sh.items.iter().take(3).map(|it| {
            let mut art = poster_art(s, ui, it, 64.0, 8.0);
            if let Some(p) = it.progress { art = art.child(el().pin(Some(0.0), None, None, Some(0.0)).h(3.0).w(64.0 * p as f32).fill(ui.accent())); }
            art
        }));
    let preview = el().w_full().radius(10.0).fill(Color::srgb(0x202020)).border(1.0, white(0.05)).child(strip);
    let body = col().w_full().grow(1.0).px(14.0).pt(14.0).pb(12.0).gap(0.0)
        .child(preview)
        .child(el().h(16.0))
        .child(field_label(ui, "TITLE"))
        .child(el().h(6.0))
        .child(text_field(ui, sh.title, 100.0).w_full())
        .child(el().h(15.0))
        .child(field_label(ui, "CARD STYLE"))
        .child(el().h(6.0))
        .child(wide_seg(ui, &["Poster", "Landscape", "Compact"], 0))
        .child(el().h(15.0))
        .child(row().w_full().items_center()
            .child(field_label(ui, "ITEMS"))
            .child(el().grow(1.0))
            .child(text("Shown per row").font(ts(11.5, 400.0)).color(ui.t.text_secondary)))
        .child(el().h(6.0))
        .child(wide_seg(ui, &["10", "20", "30"], 0))
        .child(el().h(16.0))
        .child(toggle_card(ui, ("Hide watched items", "Leave out films and episodes you've finished", true), Some(("Show on Home", "Keep the row without deleting it", true))))
        .child(el().grow(1.0));
    let footer = drawer_footer(ui, "Changes save automatically", "Done", true);
    drawer_shell(ui, header, body, footer, 622.0)
}

fn drawer_banner(s: &State, ui: &Ui) -> El {
    let d = data(s);
    let header = drawer_header(ui, "Banner", "Featured at the top of Home", true);
    let cell_w = 185.0;
    let make = |it: &Item| -> El {
        let stack = el().w(cell_w).h(104.0).child(backdrop_art(s, ui, it, cell_w, 104.0, 0.0));
        stack.child(el().pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
            .linear_gradient(std::f32::consts::PI, [(0.0, black(0.0)), (0.6, black(0.08)), (1.0, black(0.72))]))
    };
    let grid = col().w_full().gap(10.0)
        .child(row().w_full().gap(10.0)
            .child(studio_banner_choice(ui, d.hero.title.as_str(), true, cell_w, Some(make(&d.hero))))
            .child(studio_banner_choice(ui, "Severance", false, cell_w, Some(make(&need(s, "Severance"))))))
        .child(row().w_full().gap(10.0)
            .child(studio_banner_choice(ui, "The Bear", false, cell_w, Some(make(&need(s, "The Bear")))))
            .child(studio_banner_choice(ui, "Andor", false, cell_w, Some(make(&need(s, "Andor"))))))
        .child(row().w_full().gap(10.0)
            .child(studio_banner_choice(ui, "Past Lives", false, cell_w, Some(make(&need(s, "Past Lives")))))
            .child(studio_banner_choice(ui, "No banner", false, cell_w, None)));
    let body = col().w_full().grow(1.0).px(14.0).pt(14.0).pb(12.0).gap(0.0)
        .child(mini_hero(s, ui, &d.hero, 380.0, 184.0))
        .child(el().h(10.0))
        .child(row().w_full().items_center().gap(10.0)
            .child(col().gap(2.0).grow(1.0)
                .child(text("Show a banner on Home").font(ts(13.5, 500.0)).color(ui.t.text))
                .child(text("Turn off to start Home at the first row.").font(ts(11.5, 400.0)).color(ui.t.text_secondary)))
            .child(pill(ui, true)))
        .child(el().h(14.0))
        .child(field_label(ui, "FEATURED TITLE"))
        .child(el().h(8.0))
        .child(grid)
        .child(el().grow(1.0));
    let footer = drawer_footer(ui, "Uses the title's Jellyfin backdrop", "Done", false);
    drawer_shell(ui, header, body, footer, 796.0)
}

fn c3_normal(s: &State, ui: &Ui) -> El {
    desktop(ui, 0, Some(sliders_entry(ui)), plain_home_body(s, ui), vec![])
}

fn c3_drawer(s: &State, ui: &Ui) -> El {
    let overlays = vec![scrim(0.5), drawer_layer(ui, drawer_layout(s, ui), 664.0)];
    desktop(ui, 0, Some(sliders_entry(ui)), plain_home_body(s, ui), overlays)
}

fn c3_options(s: &State, ui: &Ui) -> El {
    let overlays = vec![scrim(0.5), drawer_layer(ui, drawer_options(s, ui), 622.0)];
    desktop(ui, 0, Some(sliders_entry(ui)), plain_home_body(s, ui), overlays)
}

fn c3_banner(s: &State, ui: &Ui) -> El {
    let overlays = vec![scrim(0.5), drawer_layer(ui, drawer_banner(s, ui), 796.0)];
    desktop(ui, 0, Some(sliders_entry(ui)), plain_home_body(s, ui), overlays)
}

fn c3_add(s: &State, ui: &Ui) -> El {
    let overlays = vec![
        scrim(0.48), drawer_layer(ui, drawer_layout(s, ui), 664.0),
        scrim(0.5), modal_layer(ui, 900.0, add_row_dialog(ui, 900.0)),
    ];
    desktop(ui, 0, Some(sliders_entry(ui)), plain_home_body(s, ui), overlays)
}
// ── Entry point ─────────────────────────────────────────────────────────────────────────────

pub(crate) fn view(s: &State, ui: &Ui, scene: Scene) -> El {
    match scene {
        Scene::C1Normal => c1_normal(s, ui),
        Scene::C1Edit => c1_edit(s, ui),
        Scene::C1Options => c1_options(s, ui),
        Scene::C1Add => c1_add(s, ui),
        Scene::C1Banner => c1_banner(s, ui),
        Scene::C1IosNormal => phone::c1_normal(s, ui),
        Scene::C1IosEdit => phone::c1_edit(s, ui),
        Scene::C1IosOptions => phone::c1_options(s, ui),
        Scene::C1IosAdd => phone::c1_add(s, ui),
        Scene::C2Normal => c2_normal(s, ui),
        Scene::C2Studio => c2_studio(s, ui),
        Scene::C2Options => c2_options(s, ui),
        Scene::C2Add => c2_add(s, ui),
        Scene::C2Banner => c2_banner(s, ui),
        Scene::C2IosNormal => phone::c2_normal(s, ui),
        Scene::C2IosStudio => phone::c2_studio(s, ui),
        Scene::C2IosOptions => phone::c2_options(s, ui),
        Scene::C2IosAdd => phone::c2_add(s, ui),
        Scene::C3Normal => c3_normal(s, ui),
        Scene::C3Drawer => c3_drawer(s, ui),
        Scene::C3Options => c3_options(s, ui),
        Scene::C3Add => c3_add(s, ui),
        Scene::C3Banner => c3_banner(s, ui),
        Scene::C3IosNormal => phone::c3_normal(s, ui),
        Scene::C3IosLayout => phone::c3_layout(s, ui),
        Scene::C3IosOptions => phone::c3_options(s, ui),
        Scene::C3IosAdd => phone::c3_add(s, ui),
        Scene::HomeRich => home_new::rich(s, ui),
        Scene::HomeScrolled => home_new::scrolled(s, ui),
        Scene::HomeSparse => home_new::sparse(s, ui),
        Scene::HomeRowMenu => home_new::row_menu(s, ui),
        Scene::HomePinned => home_new::pinned(s, ui),
        Scene::SettingsHome => home_new::settings_home(s, ui, false),
        Scene::SettingsHomeLast => home_new::settings_home(s, ui, true),
        Scene::CollectionPin => home_new::collection_pin(s, ui, false),
        Scene::CollectionPinCap => home_new::collection_pin(s, ui, true),
        Scene::C1Baseline => baseline_placeholder(s, ui),
    }
}

fn baseline_placeholder(_s: &State, ui: &Ui) -> El {
    col().w_full().h_full().fill(ui.t.bg).center().child(text("baseline").font(BODY).color(ui.t.text_secondary))
}
