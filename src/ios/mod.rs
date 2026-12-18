//! Splice for iOS: a native phone shell around the shared data layer.
//!
//! The web and macOS editions keep the desktop layout in `view.rs`. iOS does not shrink that
//! layout down: it gets its own bottom tabs (Home / Movies / Shows / Search / Profile), a
//! navigation stack with iOS-style push/pop and an edge-swipe back, safe areas, 44 pt targets,
//! phone-sized poster grids, and bottom sheets where the desktop uses popovers. The API, cache,
//! profiles, servers and search pipeline are the shared modules; only the UI is forked here.
//!
//! The tab bar is a real UIKit `UITabBar` hosted next to Rune's `CAMetalLayer` view (see
//! `tab_bar.rs` and `host.rs`), not a Rune-drawn strip: iOS 26+ draws it as a Liquid Glass
//! capsule that Rune's content scrolls behind, and UIKit owns its selection animation, haptics,
//! SF Symbols, Dynamic Type and accessibility. Rune keeps the selected tab, and the bar follows
//! state changes made in Rust.
//!
//! Video plays in the system player (`player.rs`, AVKit) driven by `playback_ios.rs`, presented
//! through the same UIKit host (`host::present`), so the tab bar sits under it and returns when
//! it closes. There are no downloads: the macOS download modules are not built here.

mod account;
mod browse;
mod detail;
pub(crate) mod host;
pub mod player;
mod selection;
mod sheet;
mod setup;
mod tab_bar;
mod ui;

use crate::api::Item;
use crate::{App, AppSpec, ColorScheme, Load, Screen, State, Tab as BrowseTab};
use rune::{el, row, text, Cx, El, Phase, SwipeEdge, Transition, Tx};

/// The bottom tabs. Search and Profile are iOS-only screens; Home, Movies and Shows map onto
/// the shared `crate::Tab` and its loaders.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Tab {
    #[default]
    Home,
    Movies,
    Shows,
    Search,
    Profile,
}

impl Tab {
    fn browse(self) -> Option<BrowseTab> {
        match self {
            Tab::Home => Some(BrowseTab::Home),
            Tab::Movies => Some(BrowseTab::Movies),
            Tab::Shows => Some(BrowseTab::Shows),
            Tab::Search | Tab::Profile => None,
        }
    }

    /// Position in the native bar. Keep in step with `tab_bar::TABS` and `from_index`.
    fn index(self) -> usize {
        match self {
            Tab::Home => 0,
            Tab::Movies => 1,
            Tab::Shows => 2,
            Tab::Search => 3,
            Tab::Profile => 4,
        }
    }

    fn from_index(index: usize) -> Option<Self> {
        match index {
            0 => Some(Tab::Home),
            1 => Some(Tab::Movies),
            2 => Some(Tab::Shows),
            3 => Some(Tab::Search),
            4 => Some(Tab::Profile),
            _ => None,
        }
    }
}

/// A sheet presented over the whole app, sliding up from the bottom: item actions, the account
/// switcher, the server picker and the small server forms.
#[derive(Clone)]
pub enum Sheet {
    Actions(crate::card_menu::Target),
    DetailActions(crate::card_menu::Target),
    Bulk(Vec<crate::card_menu::Target>),
    Account,
    Servers,
    AddServer,
    RenameServer(String),
    RemoveServer(String),
}

/// iOS UI state that has no desktop equivalent. Shared `State` keeps the data; this keeps where
/// the phone is: the selected tab, the pushed detail trail and the open sheet.
pub struct Ui {
    pub tab: Tab,
    /// The detail pages below the current one, oldest first; the current page is the shared
    /// `State::detail`. Popping one re-opens the page before it.
    pub details: Vec<Item>,
    /// +1 for a push (new page from the trailing edge), -1 for a pop.
    pub detail_dir: f32,
    pub sheet: Option<Sheet>,
}

impl Default for Ui {
    fn default() -> Self {
        Ui { tab: Tab::Home, details: Vec::new(), detail_dir: 1.0, sheet: None }
    }
}

// ── Navigation ─────────────────────────────────────────────────────────────────────────

fn item_from_info(info: &crate::api::Info) -> Item {
    Item {
        id: info.id.clone(), kind: info.kind.clone(), title: info.title.clone(), year: info.year.clone(),
        image: info.poster.clone(), backdrop: info.backdrop.clone(), logo: info.logo.clone(),
        image_hash: info.poster_hash.clone(), backdrop_hash: info.backdrop_hash.clone(), ..Default::default()
    }
}

/// The item whose detail page a card opens: an episode or season card opens its series, so the
/// trail stores the series rather than the episode (otherwise Back would reopen the series from
/// the episode forever).
fn page_item(it: &Item) -> Item {
    match it.kind.as_str() {
        "Episode" | "Season" => Item {
            id: it.series_id.clone().unwrap_or_else(|| it.id.clone()),
            kind: "Series".into(),
            title: it.title.clone(),
            image: it.image.clone(),
            backdrop: it.backdrop.clone(),
            logo: it.logo.clone(),
            image_hash: it.image_hash.clone(),
            backdrop_hash: it.backdrop_hash.clone(),
            ..Default::default()
        },
        _ => it.clone(),
    }
}

/// Opens a card's detail page from the browse pages or search. Starts a fresh trail.
pub fn open_detail(s: &mut State, it: &Item) {
    if s.detail.is_some() { return open_related(s, it); }
    s.ios.sheet = None;
    s.ios.details.clear();
    s.ios.details.push(page_item(it));
    s.ios.detail_dir = 1.0;
    crate::open_item(s, it, None);
}

/// Opens a "More Like This" card (or any item from an already-open detail page), keeping the
/// page before it in the trail so Back returns there.
pub fn open_related(s: &mut State, it: &Item) {
    s.ios.sheet = None;
    if let Some(d) = s.detail.as_ref() && s.ios.details.last().is_none_or(|last| last.id != d.id)
        && let Load::Ready(info) = &d.info
    {
        s.ios.details.push(item_from_info(info));
    }
    s.ios.details.push(page_item(it));
    s.ios.detail_dir = 1.0;
    crate::open_item(s, it, None);
}

/// Back: a sheet first, then the detail page (restoring the one before it), then a full-screen
/// subpage. Called by the nav bar's chevron and the left-edge swipe.
pub fn back(s: &mut State, tx: &mut Tx) {
    if s.ios.sheet.take().is_some() {
        tx.animated();
        return;
    }
    if s.detail.is_some() {
        s.ios.detail_dir = -1.0;
        let current = s.detail.as_ref().map(|d| d.id.clone());
        if s.ios.details.last().is_some_and(|it| Some(it.id.as_str()) == current.as_deref()) {
            s.ios.details.pop();
        }
        if let Some(prev) = s.ios.details.last().cloned() {
            crate::open_item(s, &prev, None);
        } else {
            s.ios.details.clear();
            crate::close_detail(s);
        }
        tx.animated();
        return;
    }
    if s.screen == Screen::Servers {
        crate::servers::close_manage(s);
        tx.animated();
    } else if s.screen == Screen::Profiles && s.session.is_some() {
        s.screen = Screen::Main;
        tx.animated();
    }
}

/// Selects a bottom tab. Home/Movies/Shows go through the shared tab loaders; Search starts the
/// shared nav-search pipeline; Profile just switches the visible page.
pub fn select_tab(s: &mut State, tab: Tab, tx: &mut Tx) {
    crate::selection::clear(s);
    if s.ios.tab == tab {
        // Re-selecting a tab: Home refreshes, search focuses nothing new.
        if let Some(browse) = tab.browse() { crate::open_tab(s, browse); }
        return;
    }
    if s.ios.tab == Tab::Search {
        s.nav_search.open = false;
        s.nav_search.search.cancel(&mut s.search);
    }
    s.ios.tab = tab;
    s.ios.sheet = None;
    // The native tab bar plays UIKit's own selection haptic; no extra Rune haptic here. Animate
    // the page swap so a tap in the bar feels the same as one in a native app.
    tx.animated();
    match tab {
        Tab::Home | Tab::Movies | Tab::Shows => crate::open_tab(s, tab.browse().unwrap_or(BrowseTab::Home)),
        Tab::Search => {
            s.nav_search.open = true;
            if !s.nav_search.search.term().is_empty() { crate::nav_query_changed(s); }
        }
        Tab::Profile => {}
    }
}

// ── The app ────────────────────────────────────────────────────────────────────────────

pub fn run() {
    let spec = AppSpec::<State> {
        min_size: Some((320.0, 480.0)),
        poll: Some(crate::poll),
        setup: Some(|s, waker| {
            s.waker = Some(waker.clone());
            s.search.set_waker(waker.clone());
            s.filters.set_waker(waker.clone());
            s.init_image_cache(waker);            s.start_image_pool();
            #[cfg(not(target_arch = "wasm32"))]
            std::thread::spawn(crate::cache::trim_images);
        }),
        scenes: &[],
        ..AppSpec::new(crate::APP_NAME, (393.0, 852.0), || unreachable!(), view)
    };
    let app = App::new(spec).color_scheme(ColorScheme::System).tab_visits_controls(true);
    let handle = app.handle();
    tab_bar::set_app_handle(handle.clone());
    let ready = handle.clone();
    app.init(move || State::new(Some(handle)))
        .on_ready(move |_| {
            // The window is up now. Hop off the current Rune frame before touching the UIKit
            // hierarchy (the container reparents RuneView), then ask Rune for a frame so the
            // measured tab bar inset and the selected item are applied.
            tab_bar::install_soon();
            ready.update(|s, _| {
                if s.tab == BrowseTab::Downloads { s.tab = BrowseTab::Home; }
                crate::profiles::want_avatars(s);
                if s.screen == Screen::Main {
                    match s.tab {
                        BrowseTab::Home => crate::load_home(s, false),
                        _ => crate::load_libs(s, false),
                    }
                    crate::load_index(s);
                }
                #[cfg(debug_assertions)]
                debug_start(s);
            });
        })
        .on_focus(|s, focused, tx| {
            if !focused { return; }
            // iOS has no downloads, so it never goes offline and always refreshes from the server.
            let _ = tx;
            crate::refresh_home(s)
        })
        // Hardware/back-gesture fallback. The left-edge swipe itself is driven in `view`.
        .on_back_gesture(|s, ev, tx| {
            if ev.is_commit() { back(s, tx); true } else { false }
        })
        .run();
}

/// Debug-only start positions for simulator screenshots and manual UI work. Launch with e.g.
/// `SIMCTL_CHILD_SPLICE_IOS_START=detail-show xcrun simctl launch …`; release builds never see
/// it. The same idea as the desktop's `--scene`, but iOS has no headless renderer.
#[cfg(debug_assertions)]
fn debug_start(s: &mut State) {
    let Ok(scene) = std::env::var("SPLICE_IOS_START") else { return };
    // Load synchronously so the first frame is the finished screen.
    s.sync = true;
    match scene.as_str() {
        "movies" => { s.ios.tab = Tab::Movies; crate::open_tab(s, BrowseTab::Movies); }
        "selection" => {
            s.ios.tab = Tab::Movies;
            crate::open_tab(s, BrowseTab::Movies);
            let _ = crate::selection::seed_grid_selection(s, 3);
        }
        "selection-menu" => {
            s.ios.tab = Tab::Movies;
            crate::open_tab(s, BrowseTab::Movies);
            let _ = crate::selection::seed_grid_selection(s, 3);
            let ts = crate::selection::targets(s);
            if !ts.is_empty() { s.ios.sheet = Some(Sheet::Bulk(ts)); }
        }
        "shows" => { s.ios.tab = Tab::Shows; crate::open_tab(s, BrowseTab::Shows); }
        "search" => {
            s.ios.tab = Tab::Search;
            s.nav_search.search.query = rune::TextEdit::new("the");
            s.nav_search.open = true;
            crate::nav_query_changed(s);
        }
        "profile" => s.ios.tab = Tab::Profile,
        "account" => { s.ios.tab = Tab::Profile; s.ios.sheet = Some(Sheet::Account); }
        "servers" => { s.ios.tab = Tab::Profile; crate::servers::open_manage(s); }
        "add-server" => { s.ios.tab = Tab::Profile; crate::servers::open_manage(s); s.ios.sheet = Some(Sheet::AddServer); }
        "notice" => crate::toast::play_failed(s),
        "who" => s.screen = Screen::Profiles,
        "actions" => {
            let tab = BrowseTab::Shows;
            s.ios.tab = Tab::Shows;
            crate::open_tab(s, tab);
            let item = s.grids.values().find_map(|g| match g {
                Load::Ready(g) => g.items.iter().find(|i| i.kind == "Series").cloned(),
                _ => None,
            });
            if let Some(it) = item {
                open_detail(s, &it);
                if let Some(d) = s.detail.as_ref() && let Load::Ready(info) = &d.info {
                    let target = d.season.as_ref().and_then(|season| d.episodes.get(season)).and_then(|l| match l {
                        Load::Ready(eps) => eps.first().map(|e| crate::card_menu::Target::episode(e, info, d.season.clone())),
                        _ => None,
                    }).unwrap_or_else(|| crate::card_menu::Target::item(&item_from_info(info)));
                    s.ios.sheet = Some(Sheet::Actions(target));
                }
            }
        }
        // `play:<movie or series id>`: open its page and press Play/Resume, as a tap would.
        // `SPLICE_IOS_SEEK` / `SPLICE_IOS_CLOSE_AFTER` (see `playback_ios.rs`) drive it further.
        id if id.starts_with("play:") => {
            let id = &id["play:".len()..];
            for (tab, ios_tab) in [(BrowseTab::Movies, Tab::Movies), (BrowseTab::Shows, Tab::Shows)] {
                s.ios.tab = ios_tab;
                crate::open_tab(s, tab);
                let item = s.grids.values().find_map(|g| match g {
                    Load::Ready(g) => g.items.iter().find(|i| i.id == id).cloned(),
                    _ => None,
                });
                if let Some(it) = item {
                    open_detail(s, &it);
                    detail::press_play(s);
                    break;
                }
            }
        }
        "detail-movie" | "detail-show" => {
            let tab = if scene == "detail-movie" { BrowseTab::Movies } else { BrowseTab::Shows };
            s.ios.tab = if tab == BrowseTab::Movies { Tab::Movies } else { Tab::Shows };
            crate::open_tab(s, tab);
            let wanted = if tab == BrowseTab::Movies { "Movie" } else { "Series" };
            let item = s.grids.values().find_map(|g| match g {
                Load::Ready(g) => g.items.iter().find(|i| i.kind == wanted).cloned(),
                _ => None,
            }).or_else(|| match &s.home {
                Some(Load::Ready(rows)) => rows.iter().flat_map(|r| r.1.iter()).find(|i| i.kind == wanted).cloned(),
                _ => None,
            });
            if let Some(it) = item { open_detail(s, &it); }
        }
        _ => {}
    }
    // The screen is loaded; let later work go back to the normal background path.
    s.sync = false;
}

pub fn view(s: &State, cx: &mut Cx<State>) -> El {
    crate::images::begin_view();
    cx.press_on_return();
    cx.focus_into_popovers();
    cx.tab_into_view();
    let dark = cx.system_dark();
    let (w, h) = cx.window_size();
    crate::images::set_viewport(w, h);
    if crate::set_scale(cx.env().scale) { s.scale_changed(); }
    let [top, right, bottom, left] = cx.safe_area();
    // The bar is chrome only on the signed-in browse pages. Detail pages take the whole screen
    // (Back is in their nav bar) and a sheet dims the app behind it, so both hide the bar.
    let show_bar = s.screen == Screen::Main && s.detail.is_none() && s.ios.sheet.is_none();
    tab_bar::sync(s.ios.tab, show_bar);
    // UIKit's measured bar height includes the home indicator. Reserve it as the page's bottom
    // padding, but keep the scroll view itself full height so content paints behind the glass.
    let bottom = if show_bar { bottom.max(tab_bar::height()) } else { bottom };
    let u = ui::Frame {
        t: crate::view::theme(dark), dark, w, h, top, right, bottom, left,
        keyboard: cx.keyboard_inset(), reduced: cx.is_reduced_motion(),
    };
    let page = match s.screen {
        Screen::Server | Screen::Login => setup::view(s, &u),
        Screen::Main => main(s, &u),
        Screen::Profiles => crate::images::with_root("ios/who", || account::who(s, &u)),
        Screen::Servers => crate::images::with_root("ios/servers/scroll", || account::servers(s, &u)),
        // Settings is a desktop screen; the iOS shell has no route to it.
        Screen::Settings => el(),
    };
    let page = if s.screen == Screen::Main {
        page
    } else {
        // The pre-main screens scroll; keep their content out of a landscape notch.
        el().w_full().h_full().pl(u.left).pr(u.right).child(page)
    };
    let mut root = el().key(format!("ios/screen/{:?}", s.screen)).w_full().h_full().fill(u.t.bg).child(page);
    if let Some(bar) = selection::bar(s, &u) { root = root.child(bar); }
    root = root.child(sheet::layer(s, &u));
    if let Some(toast) = toast(s, &u) { root = root.child(toast); }
    // Selection and admin dialogs reuse the shared desktop dialog chrome (their own modal
    // layers), drawn over the sheet layer so a pick that confirms something stays visible.
    if s.screen == Screen::Main && (s.selection.dialogs_open() || s.confirm_delete.is_some()) {
        let t = crate::view::theme(dark);
        let k = crate::view::kit(dark, &t);
        let dui = crate::view::Ui { k, t, dark, w, h, reduced: u.reduced, focus: cx.focus_color() };
        let mut layer = Vec::new();
        crate::card_menu::confirm(s, &dui, &mut layer);
        crate::selection::dialogs(s, &dui, &mut layer);
        for e in layer { root = root.child(e); }
    }
    // The iOS edge-swipe back: a touch starting in the left 24 pt strip that travels right pops
    // the open detail page (or dismisses the sheet). The host defers the system's own edge
    // gesture (see Rune's `on_edge_drag` docs), so this can own it.
    root.on_edge_drag(SwipeEdge::Left, 24.0, |s: &mut State, d: &mut rune::Drag, tx: &mut Tx| {
        if d.phase == Phase::Up && !d.cancelled() && (d.dx > 72.0 || d.velocity()[0] > 450.0) {
            back(s, tx);
        }
    })
}

fn main(s: &State, u: &ui::Frame) -> El {
    let who = s.session.as_ref().map(|x| x.user_id.as_str()).unwrap_or_default();
    let page = match s.ios.tab {
        Tab::Home => crate::images::with_root("ios/home", || browse::home(s, u)),
        Tab::Movies => crate::images::with_root("ios/scroll/movies", || browse::library(s, u, BrowseTab::Movies)),
        Tab::Shows => crate::images::with_root("ios/scroll/shows", || browse::library(s, u, BrowseTab::Shows)),
        Tab::Search => crate::images::with_root("ios/search", || browse::search(s, u)),
        Tab::Profile => crate::images::with_root("ios/profile", || account::profile(s, u)),
    };
    // Full-bleed: the page and its scroll view run to the screen edge; only their content gets
    // `u.bottom` padding, so posters and lists glide under the glass bar. The bar itself is a
    // UIKit sibling of RuneView (see `tab_bar.rs`).
    let content = el().key(format!("ios/page/{:?}/{who}", s.ios.tab))
        .pin(Some(u.left), Some(u.top), Some(u.right), Some(0.0))
        .transition(ui::fade())
        .child(page);
    let mut root = el().key("ios/main").w_full().h_full().fill(u.t.bg).child(content);
    // The detail page is a layer over the browse page (which stays mounted, so its scroll
    // position survives Back). It is only mounted while a page is open; an empty full-screen
    // layer would otherwise sit over the browse page and swallow touches.
    if let Some(d) = &s.detail {
        let dir = s.ios.detail_dir;
        let layer = el().key("ios/detail-layer").pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
            .transition(ui::fade())
            .child(
                crate::images::with_boost(0, || crate::images::with_root("ios/detail/scroll", || detail::view(s, u, d)))
                    .key(format!("ios/detail/{}", d.id))
                    .transition(Transition::asymmetric(ui::push_transition(u, dir), ui::push_transition(u, -dir))),
            );
        root = root.child(layer);
    }
    root
}

fn toast(s: &State, u: &ui::Frame) -> Option<El> {
    let t = s.toast.current.as_ref()?;
    let color = match t.kind {
        crate::toast::Kind::Offline | crate::toast::Kind::PlayFailed | crate::toast::Kind::ActionFailed => u.danger(),
        crate::toast::Kind::Online | crate::toast::Kind::Action => u.online(),
        _ => u.t.text_secondary,
    };
    let message = t.message();
    Some(el().key(format!("ios/toast/{}", t.kind.label())).role("status").label(message.clone())
        .pin(None, None, Some(16.0 + u.right), Some(u.bottom + 10.0))
        .min_h(44.0).max_w(u.w - 32.0).px(16.0).py(10.0).radius(22.0).center()
        .fill(u.t.card).border(1.0, u.t.card_border)
        .shadow(10.0, 24.0, u.t.shadow)
        .transition(ui::fade())
        .inert()
        .child(row().gap(9.0).items_center()
            .child(rune::icon(t.kind.glyph(), 17.0).color(color).a11y_hidden())
            .child(text(message).font(ui::SMALL).color(u.t.text).max_lines(2).wrap())))
}
