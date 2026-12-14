//! Splice for iOS: a native phone shell around the shared data layer.
//!
//! The web and macOS editions keep the desktop layout in `view.rs`. iOS does not shrink that
//! layout down: it gets its own bottom tab bar (Home / Movies / Shows / Search / Profile), a
//! navigation stack with iOS-style push/pop and an edge-swipe back, safe areas, 44 pt targets,
//! phone-sized poster grids, and bottom sheets where the desktop uses popovers. The API, cache,
//! profiles, servers and search pipeline are the shared modules; only the UI is forked here.
//!
//! No video and no downloads: `playback_web.rs` (the "not available" stub) and `downloads_web.rs`
//! are compiled for iOS as well, so every Play press shows a notice and no download UI is built.

mod account;
mod browse;
mod detail;
mod sheet;
mod setup;
mod ui;

use crate::api::Item;
use crate::{App, AppSpec, ColorScheme, Cx, El, Load, Screen, State, Tab as BrowseTab};
use rune::{el, row, text, Phase, SwipeEdge, Transition, Tx};
use ui::Ui;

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
}

/// A sheet presented over the whole app, sliding up from the bottom: item actions, the account
/// switcher, the server picker and the small server forms.
#[derive(Clone)]
pub enum Sheet {
    Actions(crate::card_menu::Target),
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

/// Opens a card's detail page from the browse pages or search. Starts a fresh trail.
pub fn open_detail(s: &mut State, it: &Item) {
    if s.detail.is_some() { return open_related(s, it); }
    s.ios.sheet = None;
    s.ios.details.clear();
    s.ios.details.push(it.clone());
    s.ios.detail_dir = 1.0;
    crate::open_item(s, it);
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
    s.ios.details.push(it.clone());
    s.ios.detail_dir = 1.0;
    crate::open_item(s, it);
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
            crate::open_item(s, &prev);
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
    tx.haptic(rune::Haptic::Selection);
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
            s.image_cache(Some(waker));
            s.start_image_pool();
            if let Some(h) = s.handle.clone() { crate::downloads::start_probe(h); }
            #[cfg(not(target_arch = "wasm32"))]
            std::thread::spawn(crate::cache::trim_images);
        }),
        scenes: &[],
        ..AppSpec::new(crate::APP_NAME, (393.0, 852.0), || unreachable!(), view)
    };
    let app = App::new(spec).color_scheme(ColorScheme::System);
    let handle = app.handle();
    let ready = handle.clone();
    app.init(move || State::new(Some(handle)))
        .on_ready(move |_| ready.update(|s, _| {
            if s.tab == BrowseTab::Downloads { s.tab = BrowseTab::Home; }
            crate::profiles::want_avatars(s);
            if s.screen == Screen::Main {
                match s.tab {
                    BrowseTab::Home => crate::load_home(s, false),
                    _ => crate::load_libs(s, false),
                }
                crate::load_index(s);
            }
        }))
        .on_focus(|s, focused, tx| {
            if !focused { return; }
            if s.offline { tx.animated(); crate::downloads::check_now(s); } else { crate::refresh_home(s) }
        })
        // Hardware/back-gesture fallback. The left-edge swipe itself is driven in `view`.
        .on_back_gesture(|s, ev, tx| {
            if ev.is_commit() { back(s, tx); true } else { false }
        })
        .run();
}

pub fn view(s: &State, cx: &mut Cx<State>) -> El {
    let dark = cx.system_dark();
    let (w, h) = cx.window_size();
    if crate::set_scale(cx.env().scale) { s.scale_changed(); }
    let [top, right, bottom, left] = cx.safe_area();
    let u = Ui {
        t: crate::view::theme(dark), dark, w, h, top, right, bottom, left,
        keyboard: cx.keyboard_inset(), reduced: cx.is_reduced_motion(),
    };
    let page = match s.screen {
        Screen::Server | Screen::Login => setup::view(s, &u),
        Screen::Main => main(s, &u),
        Screen::Profiles => account::who(s, &u),
        Screen::Servers => account::servers(s, &u),
    };
    let mut root = el().key(format!("ios/screen/{:?}", s.screen)).w_full().h_full().fill(u.t.bg).child(page);
    root = root.child(sheet::layer(s, &u));
    if let Some(toast) = toast(s, &u) { root = root.child(toast); }
    // The iOS edge-swipe back: a touch starting in the left 24 pt strip that travels right pops
    // the open detail page (or dismisses the sheet). The host defers the system's own edge
    // gesture (see Rune's `on_edge_drag` docs), so this can own it.
    root.on_edge_drag(SwipeEdge::Left, 24.0, |s: &mut State, d: &mut rune::Drag, tx: &mut Tx| {
        if d.phase == Phase::Up && !d.cancelled() && (d.dx > 72.0 || d.velocity()[0] > 450.0) {
            back(s, tx);
        }
    })
}

fn main(s: &State, u: &Ui) -> El {
    let has_detail = s.detail.is_some();
    let tab_h = if has_detail { 0.0 } else { ui::TAB_H + u.bottom };
    let who = s.session.as_ref().map(|x| x.user_id.as_str()).unwrap_or_default();
    let page = match s.ios.tab {
        Tab::Home => browse::home(s, u),
        Tab::Movies => browse::library(s, u, BrowseTab::Movies),
        Tab::Shows => browse::library(s, u, BrowseTab::Shows),
        Tab::Search => browse::search(s, u),
        Tab::Profile => account::profile(s, u),
    };
    let content = el().key(format!("ios/page/{:?}/{who}", s.ios.tab))
        .pin(Some(u.left), Some(u.top), Some(u.right), Some(tab_h))
        .transition(ui::fade())
        .child(page);
    let mut root = el().key("ios/main").w_full().h_full().fill(u.t.bg).child(content);
    if !has_detail { root = root.child(browse::tab_bar(s, u)); }
    // The detail layer stays mounted so a closing page can play its exit transition over the
    // browse page; the page itself is keyed by item, so a related title replaces it with a push.
    let mut layer = el().key("ios/detail-layer").pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0));
    if let Some(d) = &s.detail {
        let dir = s.ios.detail_dir;
        layer = layer.child(
            detail::view(s, u, d)
                .key(format!("ios/detail/{}", d.id))
                .transition(Transition::asymmetric(ui::push_transition(u, dir), ui::push_transition(u, -dir))),
        );
    }
    root = root.child(layer);
    root
}

fn toast(s: &State, u: &Ui) -> Option<El> {
    let t = s.toast.current.as_ref()?;
    let color = match t.kind {
        crate::toast::Kind::Offline => u.danger(),
        crate::toast::Kind::Online => u.online(),
        _ => u.t.text_secondary,
    };
    Some(el().key(format!("ios/toast/{}", t.kind.label()))
        .pin(None, None, Some(ui::TAB_H + u.bottom + 10.0), Some(16.0))
        .h(44.0).px(16.0).radius(22.0).center()
        .fill(u.t.card).border(1.0, u.t.card_border)
        .shadow(10.0, 24.0, u.t.shadow)
        .transition(ui::fade())
        .inert()
        .child(row().gap(9.0).items_center()
            .child(rune::icon(t.kind.glyph(), 17.0).color(color).a11y_hidden())
            .child(text(t.kind.label()).font(ui::SMALL).color(u.t.text))))
}
