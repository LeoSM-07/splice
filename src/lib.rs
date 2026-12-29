mod admin;
mod admin_pages;
mod admin_pages_more;
#[cfg(not(target_os = "ios"))]
mod audio_modes;
mod card_menu;
mod changelog;
mod dialog_modal;
mod edition;
#[cfg(all(splice_dev, target_os = "macos"))]
mod fs_soak;
mod filters;
mod hubs;
// Downloads (files on disk, offline playback, the Downloads page) are the macOS app's. The web
// and iOS builds have none of it: the modules are compiled out there and the shared UI asks
// [`DOWNLOADS`] before it offers any of it.
#[cfg(not(any(target_arch = "wasm32", target_os = "ios")))]
mod downloads;
#[cfg(not(any(target_arch = "wasm32", target_os = "ios")))]
mod downloads_view;
#[cfg(not(any(target_arch = "wasm32", target_os = "ios")))]
mod smart_downloads;
#[cfg(not(any(target_arch = "wasm32", target_os = "ios")))]
mod local_trickplay;
mod icons;
mod images;
mod item_actions;
mod labs;
mod menu;
#[cfg(not(any(target_arch = "wasm32", target_os = "ios")))]
mod mpv;
mod notices;
mod now_playing;
// Picture in Picture: shared toggling/state plus the macOS AVKit backend. The web build
// uses the browser's native PiP on its <video>; iOS has no PiP here, so it compiles neither.
#[cfg(not(target_os = "ios"))]
mod pip;
#[cfg(target_os = "ios")]
#[path = "pip_ios.rs"]
mod pip;
#[cfg(target_os = "macos")]
mod pip_macos;
mod paths;
mod perf_hud;
// macOS plays through libmpv (`playback.rs`), iOS through AVKit (`playback_ios.rs`), the web
// through the browser's `<video>` (`playback_web.rs`). The player screen is shared by macOS and
// web; iOS has its own native chrome.
#[cfg_attr(target_arch = "wasm32", path = "playback_web.rs")]
#[cfg_attr(target_os = "ios", path = "playback_ios.rs")]
mod playback;
#[cfg(not(target_os = "ios"))]
mod player_icons;
#[cfg(not(target_os = "ios"))]
mod player_view;
mod popover;
mod profiles;
mod selection;
mod servers;
mod segmented;
mod settings;
mod skip_segments;
mod subtitle_search;
mod switch;
mod toast;
mod trickplay;
#[cfg_attr(any(target_arch = "wasm32", target_os = "ios"), path = "update_web.rs")]
mod update;
mod view;
mod watch_stats;
// Watch Together (SyncPlay) host wiring and dialog. Desktop and web players only.
#[cfg(not(target_os = "ios"))]
mod watch;
// The iOS edition's native UI (bottom tabs, push navigation, sheets). Desktop and web keep
// `view.rs`; this module only exists when building for iOS.
#[cfg(target_os = "ios")]
mod ios;

pub(crate) use splice_core::{api, cache, http, playback_session, player_api, player_state, series_prefs, sleep_timer, store, task};

use api::{Episode, Info, Item, Library, Season, Session};
use rune::{App, AppHandle, AppSpec, ColorScheme, Image, ImageCache, TextEdit, Waker};
use rune::time::Instant;
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;
use std::time::Duration;

/// The edition's product name, as the window title (and the Jellyfin device profile) shows it.
pub(crate) use edition::APP_NAME;

/// Whether this build has downloads at all: the Downloads page, the download controls, offline
/// playback. Downloads are the macOS app's (files on disk, threads, `ureq`); the web and iOS
/// builds compile them out, so shared UI that only refers to the tab, its glyph or its commands
/// skips them through this one flag rather than a `cfg` per call site.
pub(crate) const DOWNLOADS: bool = cfg!(not(any(target_arch = "wasm32", target_os = "ios")));

/// The app's appearance, forced dark for now. Every light-mode path (the theme, the `dark`/`light`
/// branches, the light palette) stays in the code; flip this back to `ColorScheme::System` to
/// match the system theme again, in one place.
pub(crate) const APPEARANCE: ColorScheme = ColorScheme::Dark;

/// The palette the view should draw with: `Some(dark)` when [`APPEARANCE`] forces one, or `None`
/// to follow `Cx::system_dark()`. Headless runs resolve their own `--theme` into `system_dark`,
/// so they always follow it and keep rendering light when asked.
pub(crate) fn forced_dark() -> Option<bool> {
    if rune::tooling::headless_run().is_some() { return None; }
    match APPEARANCE {
        ColorScheme::Dark => Some(true),
        ColorScheme::Light => Some(false),
        ColorScheme::System => None,
    }
}

pub enum Load<T> { Loading, Ready(T), Failed(String) }

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Tab { Home, Movies, Shows, Downloads }

/// The pages on ⌘1…, in the nav's order. The web and iOS builds have no Downloads page, so no ⌘4.
#[cfg(not(any(target_arch = "wasm32", target_os = "ios")))]
const TAB_SHORTCUTS: [Tab; 4] = [Tab::Home, Tab::Movies, Tab::Shows, Tab::Downloads];
#[cfg(any(target_arch = "wasm32", target_os = "ios"))]
const TAB_SHORTCUTS: [Tab; 3] = [Tab::Home, Tab::Movies, Tab::Shows];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Screen {
    Server,
    Login,
    Main,
    Profiles,
    Settings,
    /// The iOS shell's phone-native server manager. The desktop's standalone screen is gone:
    /// its content lives in Settings > Accounts.
    #[cfg(target_os = "ios")]
    Servers,
}

pub type Rows = Vec<(String, Vec<Item>)>;

pub struct Grid { pub items: Vec<Item>, pub total: usize, pub more: Option<Load<()>>, pub query: String }

#[derive(serde::Serialize, serde::Deserialize)]
pub(crate) struct GridCache { pub(crate) items: Vec<Item>, pub(crate) total: usize }

/// The open detail page: a movie or series, laid over the browse view (which stays mounted,
/// so its scroll position survives Back).
pub struct Detail {
    pub id: String,
    pub info: Load<Info>,
    /// `info` is only what the card knew (title, poster, backdrop) until the item arrives.
    pub partial: bool,
    pub seasons: Option<Load<Vec<Season>>>,
    pub season: Option<String>,
    /// The season shown before the picked one, kept (dimmed) until the picked one arrives.
    pub prev_season: Option<String>,
    /// The overview opened past its four lines.
    pub overview_open: bool,
    /// +1 when the picked season comes after the one before it, -1 before: the side the new
    /// list slides in from.
    pub season_dir: f32,
    /// Whether the next alignment of the season picker scrolls smoothly (a season picked in the
    /// control) rather than jumping there (the page opening, or the picker resizing).
    pub season_scroll_animate: bool,
    /// The season picker's scroll viewport width last aligned to, so layout-only moves (the page
    /// scrolling vertically) don't re-centre while the picker keeps its width.
    pub season_scroll_w: Option<f32>,
    /// Season to pick once seasons arrive (an episode opened from Home).
    want_season: Option<String>,
    pub episodes: HashMap<String, Load<Vec<Episode>>>,
    /// The bottom "More Like This" row, fetched with the page.
    pub similar: Load<Vec<Item>>,
    /// The card this item was opened from, when a card opened it: its page (a Home row's title,
    /// or `grid/{library}`) and the card's own item id. The card's picture and this page's poster
    /// share a shared-element id made from both, so an item shown in two rows — or two episodes
    /// of one series in one row (the page opens their series) — gives no two cards the same id.
    /// `None` (search, a "Go to" row, a related card) means no card is the source, and the poster
    /// simply enters by itself.
    pub from: Option<CardSource>,
}

/// Where a detail page was opened from: the page the card sat on and the card's own item id.
#[derive(Clone, Debug)]
pub struct CardSource {
    pub page: String,
    pub card: String,
}

/// A page layered over the browse view. The stack stays mounted so Back returns to the exact page
/// it left (scroll included) and shared-element handovers can run between two layers.
pub enum Overlay {
    Item(Box<Detail>),
    Person(hubs::PersonPage),
    Hub(hubs::HubPage),
}

/// How long a poster handover is still *in the air*. The picture looks landed after ~0.3 s, but
/// Rune keeps a matched flight raised above the whole window (outside every clip and above every
/// later sibling, a full-screen page included) until its screen path ends — measured at ~0.6 s,
/// the spring's settle tail. Opening a page inside that tail paints the old poster over the new
/// page (it then sits there, at rest, until the path ends), so those opens go plain: the
/// `matched` id is dropped and the running flight is landed in the same commit (`open_from`).
const PLAQUE_SETTLE: Duration = Duration::from_millis(750);

/// Whether a poster handover started recently enough to still be lifted.
fn plaque_busy(s: &State) -> bool {
    s.plaque.is_some_and(|t| t.elapsed() < PLAQUE_SETTLE)
}

/// Folds the detail page away. A close whose handover would retarget one still in flight (a
/// rapid open then close, or two pages in a row) drops the stored source first, so the poster's
/// last render carries no `matched` id and the close is a normal transition. The same goes for a
/// poster the reader has scrolled out of the viewport: it has no shared id to fly back from, and
/// starting the flight at its off-screen rect would send the card in from above the window.
fn plaque_close(s: &mut State) {
    let flying = s.top_item().is_some_and(|d| d.from.is_some());
    if flying {
        if plaque_busy(s) || !s.plaque_onscreen {
            if let Some(d) = s.top_item_mut() { d.from = None; }
        } else {
            s.plaque = Some(Instant::now());
        }
    }
}

/// The query and answer shared by the ⌘K palette and the titlebar search: optimistic (local
/// matches show at once), debounced, latest wins. The last answer that landed is kept (dimmed)
/// while a newer one is on its way, so the list never jumps.
pub struct Search {
    pub query: TextEdit,
    /// The last answer that landed, and the term it was for.
    pub hits: Option<Result<Vec<Item>, String>>,
    pub hits_term: String,
    pub waiting: bool,
}

impl Search {
    fn new() -> Self {
        Search { query: TextEdit::new(""), hits: None, hits_term: String::new(), waiting: false }
    }

    pub fn term(&self) -> String { self.query.text.trim().to_string() }

    /// The query changed: ask the server (after a pause in typing), keeping what's shown
    /// meanwhile. Below `MIN_QUERY` there is nothing to ask for.
    pub fn changed(&mut self, session: Option<Session>, latest: &mut rune::Latest<(String, Result<Vec<Item>, String>)>) {
        let term = self.term();
        if term.chars().count() < MIN_QUERY {
            self.waiting = false;
            self.hits = None;
            self.hits_term.clear();
            latest.cancel();
            return;
        }
        let Some(session) = session else { return };
        self.waiting = true;
        latest.request(term, move |t: String| { let r = api::search(&session, &t); (t, r) });
    }

    /// An answer landed: take it when it still matches what's typed. Returns the items to ask
    /// images for.
    fn landed(&mut self, term: String, result: Result<Vec<Item>, String>) -> Option<Vec<Item>> {
        if self.term() != term { return None; }
        let items = result.as_ref().ok().cloned();
        self.hits = Some(result);
        self.hits_term = term;
        self.waiting = false;
        items
    }

    pub fn cancel(&mut self, latest: &mut rune::Latest<(String, Result<Vec<Item>, String>)>) {
        self.waiting = false;
        latest.cancel();
    }
}

/// Which list the ⌘K palette shows: the ordinary commands and search, or the Developer Tools
/// page pushed from its root row.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PalettePage { Root, Developer }

/// The ⌘K palette: pages and commands, and what the shared search finds.
pub struct Palette {
    pub search: Search,
    /// The highlighted row.
    pub sel: usize,
    pub page: PalettePage,
}

/// The titlebar search's popover: where it sits open, and its highlighted result.
#[derive(Default)]
pub struct NavSearch {
    pub search: Search,
    pub sel: usize,
    pub open: bool,
}

impl Default for Search {
    fn default() -> Self { Search::new() }
}

/// Timestamped, private full-screen diagnostics under `SPLICE_DEBUG` (never titles/URLs).
pub(crate) fn fs_debug(args: std::fmt::Arguments<'_>) {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    if !*ON.get_or_init(|| api::env_os("SPLICE_DEBUG").is_some()) { return; }
    let ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0u128, |d| d.as_millis());
    eprintln!("splice: fs {}.{:03} {args}", ms / 1000, ms % 1000);
}

/// Searches start at two characters: one matches half the library.
pub(crate) const MIN_QUERY: usize = 2;

/// The element keys the titlebar search and its collapsed-window popover field answer to. The
/// popover anchors to the search pill's whole box (`NAV_FIELD`), so its trailing edge lines up
/// with the pill's, not with the inner text area; collapsed, the pill itself is the button and
/// the popover carries the editing field (`NAV_POPOVER_INPUT`).
pub const NAV_INPUT: &str = "titlebar/search";
pub const NAV_FIELD: &str = "titlebar/search-field";
pub const NAV_POPOVER_INPUT: &str = "nav-search/input";

/// How long a fetched answer counts as fresh: revisiting within it fetches nothing.
const FRESH: Duration = Duration::from_secs(300);

/// One manual refresh of the page on screen. Its requests keep it alive; pressing Refresh again
/// while it is in flight is ignored rather than piling up more requests.
struct RefreshRound {
    id: u64,
    target: String,
    active: u32,
    launching: bool,
}

/// The window's backing scale, for asking the server for images at the pixels they show at.
static SCALE: AtomicU32 = AtomicU32::new(0x4000_0000); // 2.0
/// Records the scale the view draws at; true when it changed (images are then asked for again).
pub fn set_scale(scale: f32) -> bool { SCALE.swap(scale.max(1.0).to_bits(), Ordering::Relaxed) != scale.max(1.0).to_bits() }
pub(crate) fn scale() -> f32 { f32::from_bits(SCALE.load(Ordering::Relaxed)) }
/// Image widths come in a few coarse sizes so a resize or a different card slot still hits the
/// same cached file, while still roughly matching the pixels drawn.
pub(crate) fn bucket(px: f32) -> u32 {
    [64, 96, 160, 240, 320, 480, 640, 960, 1280, 1920, 2560].into_iter().find(|b| *b as f32 >= px).unwrap_or(2560)
}

pub struct State {
    pub screen: Screen,
    pub server_in: TextEdit,
    pub user_in: TextEdit,
    pub pass_in: TextEdit,
    pub busy: bool,
    pub error: Option<String>,
    pub server: Option<(String, String)>,
    pub session: Option<Session>,
    store: Option<cache::Store>,
    pub tab: Tab,
    pub home: Option<Load<Rows>>,
    pub libs: Option<Load<Vec<Library>>>,
    /// Picked library per kind ("movies" / "tvshows").
    pub picked: HashMap<&'static str, String>,
    pub grids: HashMap<String, Load<Grid>>,
    /// Library filter bar state: remembered filter sets, options/index, query cache and popover.
    pub filters: filters::Filters,
    /// Per library: whether its grid's scroll viewport is within ~1.5 screens of the end.
    near_end: HashMap<String, bool>,
    /// Memory caches behind the detail page, so reopening shows at once.
    infos: HashMap<String, Info>,
    /// Fresh full item DTOs from `/Users/{userId}/Items/{id}`, prefetched from context menus
    /// (also cached on disk under `item-dto-{id}`) for edit-metadata and detail pages.
    pub(crate) item_dtos: HashMap<String, serde_json::Value>,
    seasons: HashMap<String, Vec<Season>>,
    episodes: HashMap<String, Vec<Episode>>,
    similar: HashMap<String, Vec<Item>>,
    pub overlays: Vec<Overlay>,
    /// Person, studio/network and genre pages: caches, per-page filter/sort, handover state.
    pub hubs: hubs::Hubs,
    /// When the current poster handover started (see `PLAQUE_SETTLE`).
    plaque: Option<Instant>,
    /// Whether the open page's poster is in the window's viewport (see `view::hero`): the shared
    /// id is only on it while it is, so a page closed with its poster scrolled out of view has
    /// no flight to hand back and closes plainly instead of flying in from off screen.
    pub(crate) plaque_onscreen: bool,
    pub playing: Option<playback::Playing>,
    /// The real window full-screen state Rune reported for the last view (`Cx::is_full_screen`).
    /// Never set optimistically: every player full-screen UI/key decision reads this.
    pub(crate) full_screen: std::cell::Cell<bool>,
    /// Developer Tools: show the live playback info overlay over the player (this session).
    pub playback_info: bool,
    /// Developer Tools: show the performance HUD (this session, off by default).
    pub perf_hud_enabled: bool,
    /// The live handles and frame tracker behind the performance HUD.
    pub(crate) perf_hud: crate::perf_hud::PerfHud,
    pub palette: Option<Palette>,
    /// The titlebar search: its query stays when the popover closes.
    pub nav_search: NavSearch,
    /// The titlebar's measured nav/search/account layout; collapses the search pill when the
    /// centred pages control and expanded field would overlap.
    pub nav_layout: view::NavLayout,
    /// Every movie and series, lightly: the palette's local search.
    pub index: Vec<Item>,
    /// The palette's server search: debounced, latest wins.
    search: rune::Latest<(String, Result<Vec<Item>, String>)>,
    /// The card menu's Delete from server, waiting for its confirmation.
    pub confirm_delete: Option<card_menu::Target>,
    /// Multi-selection for the current page: selected ids, scope, Select mode and its dialogs.
    pub selection: selection::Selection,
    /// Extra item-action providers (collections, playlists) plugged into card/selection menus.
    pub action_providers: Vec<item_actions::Provider>,
    /// The one open in-app overlay menu (cards, downloads, player), a themed popover.
    pub menu: Option<menu::Open>,
    /// The player's Labs subtitle-search sub-panel state.
    pub subsearch: subtitle_search::Panel,
    #[cfg(not(any(target_arch = "wasm32", target_os = "ios")))]
    pub dl: downloads::Downloads,
    /// Smart Downloads / Travel mode (behind the Smart Downloads lab), per profile.
    #[cfg(not(any(target_arch = "wasm32", target_os = "ios")))]
    pub smart: smart_downloads::Smart,
    /// The server didn't answer the last request: cached pages show, with a small indicator.
    pub offline: bool,
    /// The foot of the window's one notice (offline, back online).
    pub toast: toast::Notices,
    /// The last manual update check, shown in the ⌘K palette.
    pub updates: update::Updates,
    /// The "What's new" sheet, when it's open (by itself after an update, or from the palette).
    pub whats_new: Option<changelog::Open>,
    /// Labs flags (experimental features), persisted per installation.
    labs: labs::Labs,
    /// Where to return when the server answers again: the page the person was on when the
    /// connection dropped (None when that was Downloads).
    offline_return: Option<Tab>,
    waker: Option<Waker>,
    /// Decoded images by URL, kept for the session: going back never re-decodes.
    pub images: HashMap<String, Image>,
    /// When each cached resource was last fetched this session.
    fresh: HashMap<String, Instant>,
    /// The latest request issued for each cache key, so a superseded answer is dropped.
    req_seq: HashMap<String, u64>,
    next_req: u64,
    /// The manual refresh in flight, if any.
    refresh: Option<RefreshRound>,
    next_refresh: u64,
    /// A Home fetch is on its way (see `refresh_home`: only one at a time).
    home_refreshing: bool,
    /// Home was asked to refresh again while one was in flight: run it when that lands.
    home_again: bool,
    /// Bumped on sign-out so late answers from the old session are dropped.
    pub(crate) generation: u64,
    /// Headless scenes run network work inline instead of on threads.
    pub(crate) sync: bool,
    pub(crate) handle: Option<AppHandle<State>>,
    cache: Option<ImageCache>,
    /// Visibility-aware image scheduler (see `images.rs`).
    watches: HashMap<String, images::Watch>,
    image_states: HashMap<String, images::ImgState>,
    image_queue: Vec<images::QueueEntry>,
    image_inflight: HashSet<String>,
    image_pins: HashMap<String, images::Pin>,
    image_seq: u64,
    #[cfg(not(target_arch = "wasm32"))]
    image_pool: Option<images::FetchPool>,
    /// Every profile signed in on the current server, and the servers this Mac knows.
    pub profiles: profiles::Profiles,
    /// The server picker and the Servers page.
    pub servers: servers::Servers,
    /// The Settings screen's section, search and notices.
    pub settings: settings::Settings,
    /// Server-admin settings: gating, cached snapshots, forms and dialogs.
    pub admin: admin::Admin,
    /// Watch stats (Labs): selected range and loaded history for the current profile.
    pub watch_stats: watch_stats::WatchUi,
    /// Watch Together (Jellyfin SyncPlay) engine, transport and dialog state.
    #[cfg(not(target_os = "ios"))]
    pub watch: watch::Watch,
    /// The About page's app icon, decoded once after the image cache exists.
    pub app_icon: Option<Image>,
    /// The account popover, when open.
    pub account: Option<profiles::Menu>,
    /// The sign-in screen is adding a profile (it has Cancel).
    pub adding: bool,
    /// Where a profile being added from Settings returns: the Settings section to reopen.
    pub adding_back: Option<settings::Section>,
    /// The sign-in screen is signing in to a server just added from the manager.
    pub adding_server: bool,
    /// "Who's watching?" shows each profile's Sign out.
    pub who_manage: bool,
    /// iOS-only UI state: the selected bottom tab, the detail stack and the open sheet. Desktop
    /// and web never touch it.
    #[cfg(target_os = "ios")]
    pub ios: ios::Ui,
}

impl State {
    /// The real window full-screen state from the last view.
    pub fn full_screen(&self) -> bool { self.full_screen.get() }

    /// Records the window's real full-screen state from `Cx::is_full_screen`, logging changes
    /// under `SPLICE_DEBUG`.
    pub(crate) fn sync_full_screen(&self, full_screen: bool) {
        let was = self.full_screen.replace(full_screen);
        if was != full_screen {
            fs_debug(format_args!("view state full_screen={full_screen} (was {was})"));
        }
    }

    /// Whether the player screen is covering the app right now. While Picture in Picture
    /// is showing the library stays usable even though `playing` is still alive.
    pub fn player_visible(&self) -> bool {
        #[cfg(not(target_os = "ios"))]
        { self.playing.as_ref().is_some_and(|p| !p.pip) }
        #[cfg(target_os = "ios")]
        { self.playing.is_some() }
    }

    /// Whether any page is layered over the browse view.
    pub fn has_overlay(&self) -> bool { !self.overlays.is_empty() }
    /// The topmost page when it is an item (movie/series) detail page.
    pub fn top_item(&self) -> Option<&Detail> {
        match self.overlays.last() { Some(Overlay::Item(d)) => Some(d), _ => None }
    }
    pub fn top_item_mut(&mut self) -> Option<&mut Detail> {
        match self.overlays.last_mut() { Some(Overlay::Item(d)) => Some(d), _ => None }
    }
    /// An item page anywhere in the stack, by id.
    pub fn item_page(&self, id: &str) -> Option<&Detail> {
        self.overlays.iter().rev().find_map(|o| match o { Overlay::Item(d) if d.id == id => Some(d.as_ref()), _ => None })
    }
    pub fn item_page_mut(&mut self, id: &str) -> Option<&mut Detail> {
        self.overlays.iter_mut().rev().find_map(|o| match o { Overlay::Item(d) if d.id == id => Some(d.as_mut()), _ => None })
    }

    fn new(handle: Option<AppHandle<State>>) -> Self {
        Self::new_with_hud(handle, crate::perf_hud::PerfHud::new())
    }

    fn new_with_hud(handle: Option<AppHandle<State>>, perf_hud: crate::perf_hud::PerfHud) -> Self {
        let profiles = profiles::Profiles::load();
        let mut s = State {
            screen: Screen::Server,
            server_in: TextEdit::new(""),
            user_in: TextEdit::new(""),
            pass_in: TextEdit::new(""),
            busy: false,
            error: None,
            server: None,
            session: None,
            store: None,
            tab: Tab::Home,
            home: None,
            libs: None,
            picked: HashMap::new(),
            grids: HashMap::new(),
            filters: filters::Filters::new(),
            near_end: HashMap::new(),
            infos: HashMap::new(),
            item_dtos: HashMap::new(),
            seasons: HashMap::new(),
            episodes: HashMap::new(),
            similar: HashMap::new(),
            overlays: Vec::new(),
            hubs: hubs::Hubs::default(),
            plaque: None,
            plaque_onscreen: false,
            playing: None,
            full_screen: std::cell::Cell::new(false),
            playback_info: false,
            perf_hud_enabled: false,
            perf_hud,
            palette: None,
            nav_search: NavSearch::default(),
            nav_layout: view::NavLayout::default(),
            index: Vec::new(),
            search: rune::Latest::default().debounce(Duration::from_millis(200)),
            confirm_delete: None,
            selection: selection::Selection::default(),
            action_providers: item_actions::providers(),
            menu: None,
            subsearch: subtitle_search::Panel::default(),
            #[cfg(not(any(target_arch = "wasm32", target_os = "ios")))]
            dl: downloads::Downloads::default(),
            #[cfg(not(any(target_arch = "wasm32", target_os = "ios")))]
            smart: smart_downloads::Smart::default(),
            offline: false,
            toast: toast::Notices::default(),
            updates: update::Updates::load(),
            whats_new: changelog::launch(),
            labs: labs::Labs::load(),
            offline_return: None,
            waker: None,
            images: HashMap::new(),
            fresh: HashMap::new(),
            req_seq: HashMap::new(),
            next_req: 0,
            refresh: None,
            next_refresh: 0,
            home_refreshing: false,
            home_again: false,
            generation: 0,
            sync: handle.is_none(),
            handle,
            cache: None,
            watches: HashMap::new(),
            image_states: HashMap::new(),
            image_queue: Vec::new(),
            image_inflight: HashSet::new(),
            image_pins: HashMap::new(),
            image_seq: 0,
            #[cfg(not(target_arch = "wasm32"))]
            image_pool: None,
            profiles,
            servers: servers::Servers::default(),
            settings: settings::Settings::default(),
            admin: admin::Admin::default(),
            watch_stats: watch_stats::WatchUi::default(),
            #[cfg(not(target_os = "ios"))]
            watch: watch::Watch::default(),
            app_icon: None,
            account: None,
            adding: false,
            adding_back: None,
            adding_server: false,
            who_manage: false,
            #[cfg(target_os = "ios")]
            ios: ios::Ui::default(),
        };
        if let Some(v) = s.profiles.current() {
            let (url, name, active, any) = (v.url.clone(), v.name.clone(), v.active_session(), !v.list.is_empty());
            s.server_in = TextEdit::new(&url);
            s.server = Some((url, name));
            if let Some(saved) = active {
                s.user_in = TextEdit::new(&saved.user_name);
                s.set_session(saved);
                // The first frame shows the last Home this user saw.
                if let Some(rows) = s.store.as_ref().and_then(|st| st.read::<Rows>("home")) {
                    s.home = Some(Load::Ready(rows));
                }
            } else if any {
                // Several profiles and none chosen: "Who's watching?".
                s.screen = Screen::Profiles;
            } else {
                s.screen = Screen::Login;
            }
        }
        if s.session.is_some() { crate::admin::on_profile_changed(&mut s); }
        s
    }

    fn set_session(&mut self, session: Session) {
        #[cfg(not(target_os = "ios"))]
        if self.watch.session_key != watch::key_for(&session) && self.watch.engine.is_some() {
            watch::reset(self, false);
        }
        self.store = Some(cache::Store::new(&session.server, &session.user_id));
        self.server = Some((session.server.clone(), session.server_name.clone()));
        self.server_in = TextEdit::new(&session.server);
        self.session = Some(session);
        self.screen = Screen::Main;
        #[cfg(not(any(target_arch = "wasm32", target_os = "ios")))]
        downloads::open(self);
    }

    /// Runs `work` off the UI thread, then `done` back on it — unless the session changed.
    fn run<T: Send + 'static>(
        &mut self,
        work: impl FnOnce() -> Result<T, String> + Send + 'static,
        done: impl FnOnce(&mut State, Result<T, String>) + Send + 'static,
    ) {
        let generation = self.generation;
        match (&self.handle, self.sync) {
            (Some(h), false) => {
                let h = h.clone();
                crate::task::spawn("request", move || {
                    let r = work();
                    // Background answers swap in on their springs (Rune lands commits no input
                    // caused at once unless asked).
                    h.update(move |s, tx| {
                        tx.animated();
                        if s.generation == generation {
                            note_reach(s, &r);
                            done(s, r)
                        }
                    });
                });
            }
            // Headless without a handle and not inline (the switch scene): the work runs, its
            // answer is dropped, so only what the cache had shows.
            (None, false) => { crate::task::spawn("request", move || { let _ = work(); }); }
            _ => { let r = work(); note_reach(self, &r); done(self, r) }
        }
    }

    fn cached<T: serde::de::DeserializeOwned>(&self, key: &str) -> Option<T> { self.store.as_ref()?.read(key) }

    /// Starts a request and records it as the latest for `key`, returning its sequence number.
    pub(crate) fn begin_req(&mut self, key: &str) -> u64 {
        self.next_req += 1;
        let seq = self.next_req;
        self.req_seq.insert(key.to_string(), seq);
        seq
    }

    /// Whether `seq` is still the latest request issued for `key`. Entries stay after a request
    /// lands so an older, slower answer can still tell it was superseded.
    pub(crate) fn req_is_current(&self, key: &str, seq: u64) -> bool {
        self.req_seq.get(key) == Some(&seq)
    }

    /// Registers a request with the manual refresh in flight, if any.
    pub(crate) fn track_refresh(&mut self) -> Option<u64> {
        let r = self.refresh.as_mut()?;
        r.active += 1;
        Some(r.id)
    }

    /// Stale-while-revalidate: fetches `key` in the background (writing it to disk there) unless
    /// it was fetched in the last few minutes, then hands the answer to `apply`. Returns whether
    /// a fetch was actually started.
    fn revalidate<T: serde::Serialize + Send + 'static>(
        &mut self,
        key: String,
        force: bool,
        fetch: impl FnOnce(&Session) -> Result<T, String> + Send + 'static,
        apply: impl FnOnce(&mut State, Result<T, String>) + Send + 'static,
    ) -> bool {
        // Offline, everything server-backed comes from what's already here; the shell holds
        // Downloads, and coming back online refreshes the page.
        if self.offline { return false; }
        if !force && self.fresh.get(&key).is_some_and(|t| t.elapsed() < FRESH) { return false; }
        let (Some(session), Some(store)) = (self.session.clone(), self.store.clone()) else { return false };
        self.fresh.insert(key.clone(), Instant::now());
        let seq = self.begin_req(&key);
        let op = self.track_refresh();
        let k = key.clone();
        self.run(move || {
            let v = fetch(&session)?;
            store.write(&k, &v);
            Ok(v)
        }, move |s, r| {
            // Drop this answer only when a newer request for the same key was really issued;
            // an answer still on its way when a manual refresh starts must land and settle its
            // page.
            if s.req_is_current(&key, seq) {
                match &r {
                    Err(e) => { s.fresh.remove(&key); if api::unreachable(e) { set_offline(s, true); } }
                    Ok(_) => set_offline(s, false),
                }
                apply(s, r);
            }
            if let Some(id) = op { finish_refresh_op(s, id); }
        });
        true
    }

    /// The view's scale changed (first frame, or the window moved to another display). In normal
    /// async rendering the rebuilt view gives every watcher a new URL (the sizes include the
    /// scale), so its fresh observer nodes request the right-size images on their own. Headless
    /// scenes still fetch the canonical URLs up front.
    pub fn scale_changed(&self) {
        if !self.sync { return; }
        let Some(h) = &self.handle else { return };
        h.update(|s, _| {
            let mut items: Vec<Item> = match &s.home { Some(Load::Ready(rows)) => rows.iter().flat_map(|r| r.1.iter().cloned()).collect(), _ => vec![] };
            for g in s.grids.values() { if let Load::Ready(g) = g { items.extend(g.items.iter().cloned()); } }
            s.want_images(&items);
            let mut infos = Vec::new();
            let mut similar = Vec::new();
            let mut eps: Vec<Episode> = Vec::new();
            for o in &s.overlays {
                if let Overlay::Item(d) = o {
                    if let Load::Ready(i) = &d.info { infos.push(i.clone()); }
                    if let Load::Ready(l) = &d.similar { similar.extend(l.iter().cloned()); }
                    eps.extend(d.episodes.values().filter_map(|e| match e { Load::Ready(v) => Some(v.clone()), _ => None }).flatten());
                }
            }
            for i in &infos { want_hero(s, i); }
            if !similar.is_empty() { s.want_images(&similar); }
            let urls = eps.iter().filter_map(|e| s.still_url(e.still.as_ref())).collect();
            s.want_urls(urls, false);
        });
    }

    /// The decoder pictures go through (BlurHash placeholders too, from the view).
    pub fn decoder(&self) -> Option<&ImageCache> { self.cache.as_ref() }

    fn image_cache(&mut self, waker: Option<Waker>) -> &ImageCache {
        self.cache.get_or_insert_with(|| ImageCache::new(waker.unwrap_or_else(|| Arc::new(|| {}))))
    }

    /// Create the image decoder cache with a waker that pumps the scheduler and asks Rune to
    /// rebuild the view when an image finishes decoding. A decoded `Image` only mounts its
    /// `<image>` element once `view` has seen `is_ready()` turn true, so the decode completion
    /// has to be a state update (not just a repaint wake), or every image that lands between
    /// other state changes waits to appear until the next unrelated commit.
    fn init_image_cache(&mut self, base: Waker) {
        let handle = self.handle.clone();
        let waker: Waker = Arc::new(move || {
            base();
            if let Some(h) = &handle {
                h.update(|s, tx| {
                    s.pump_images();
                    tx.animated();
                });
            }
        });
        self.cache = Some(ImageCache::new(waker));
    }

    // ── Image URLs, sized for the screen ────────────────────────────────────────────────

    /// The URL an image is fetched from and keyed by in `images`. `width`/`height` are in
    /// device pixels already bucketed by the caller.
    pub fn image_url(&self, kind: &str, image: Option<&(String, String)>, width: u32, height: u32, quality: u32) -> Option<String> {
        Some(api::image_url(self.session.as_ref()?, kind, image?, width, height, quality))
    }
    /// A 2:3 poster drawn `width_pt` points wide: the bucket is the on-screen width times the
    /// window's backing scale, so the server sends the pixels the display actually uses.
    pub fn poster_url_w(&self, image: Option<&(String, String)>, width_pt: f32) -> Option<String> {
        let w = bucket(width_pt * scale());
        let h = (w as f32 * 1.5).round() as u32;
        self.image_url("Primary", image, w, h, api::QUALITY_POSTER)
    }
    pub fn poster_url(&self, image: Option<&(String, String)>) -> Option<String> { self.poster_url_w(image, 150.0) }
    pub fn still_url_w(&self, image: Option<&(String, String)>, width_pt: f32) -> Option<String> {
        let w = bucket(width_pt * scale());
        let h = (w as f32 * 9.0 / 16.0).round() as u32;
        self.image_url("Primary", image, w, h, api::QUALITY_STILL)
    }
    pub fn still_url(&self, image: Option<&(String, String)>) -> Option<String> { self.still_url_w(image, 240.0) }
    pub fn logo_url_w(&self, image: Option<&(String, String)>, width_pt: f32) -> Option<String> {
        // Logos have varying aspect: fit the width, no forced height.
        self.image_url("Logo", image, bucket(width_pt * scale()), 0, api::QUALITY_LOGO)
    }
    pub fn logo_url(&self, image: Option<&(String, String)>) -> Option<String> { self.logo_url_w(image, 360.0) }
    /// A 16:9 backdrop drawn `width_pt` points wide.
    pub fn backdrop_url_w(&self, image: Option<&(String, String)>, width_pt: f32) -> Option<String> {
        let w = bucket(width_pt * scale());
        let h = (w as f32 * 9.0 / 16.0).round() as u32;
        self.image_url("Backdrop", image, w, h, api::QUALITY_BACKDROP)
    }
    pub fn backdrop_url(&self, image: Option<&(String, String)>) -> Option<String> {
        self.backdrop_url_w(image, images::viewport_w())
    }
    /// A small backdrop that arrives first and stands in until the full one is decoded.
    pub fn backdrop_low_url(&self, image: Option<&(String, String)>) -> Option<String> {
        self.image_url("Backdrop", image, 480, 270, api::QUALITY_LOW)
    }
    /// A square avatar (Jellyfin's Primary image for a person) drawn `width_pt` across.
    pub fn avatar_url_w(&self, image: Option<&(String, String)>, width_pt: f32) -> Option<String> {
        let px = bucket(width_pt * scale());
        self.image_url("Primary", image, px, px, api::QUALITY_AVATAR)
    }
    pub fn avatar_url(&self, image: Option<&(String, String)>) -> Option<String> { self.avatar_url_w(image, 76.0) }
    /// A genre/studio page's logo or backdrop at `width_pt` wide.
    pub fn hub_image_url_w(&self, hub: api::HubKind, kind: &str, image: Option<&(String, String)>, width_pt: f32, height_pt: f32) -> Option<String> {
        let w = bucket(width_pt * scale());
        let h = if height_pt > 0.0 { (height_pt * scale()).round() as u32 } else { 0 };
        let quality = if kind == "Logo" { api::QUALITY_LOGO } else { api::QUALITY_BACKDROP };
        Some(api::hub_image_url(self.session.as_ref()?, hub, kind, image?, w, h, quality))
    }

    /// Loads `items`' posters immediately in headless scenes. Normal async rendering lets the
    /// views' visibility watchers request exactly what is on screen (or next to it).
    fn want_images(&mut self, items: &[Item]) {
        if !self.sync { return; }
        let urls = items.iter().filter_map(|it| self.poster_url(it.image.as_ref())).collect();
        self.want_urls(urls, false);
    }

    /// Loads the round avatars of an item's people in headless scenes.
    fn want_people(&mut self, people: &[api::Person]) {
        if !self.sync { return; }
        let urls = people.iter().filter_map(|p| self.avatar_url(p.image.as_ref())).collect();
        self.want_urls(urls, false);
    }

    /// Headless scenes run fetches inline (there is no frame loop for the scheduler); normal
    /// async rendering is driven by `images::attach_watch` and `images::request_images`.
    #[cfg(not(target_arch = "wasm32"))]
    fn want_urls(&mut self, urls: Vec<String>, _hero: bool) {
        if !self.sync { return; }
        for url in urls {
            if self.images.contains_key(&url) || self.image_states.contains_key(&url) { continue; }
            let bytes = if is_local_trickplay_url(&url) {
                local_trickplay_image(&url)
            } else {
                cache::image_get(&url).or_else(|| downloaded_art(&url)).or_else(|| {
                    let b = api::bytes(&url).ok()?;
                    cache::image_put(&url, &b);
                    Some(b)
                })
            };
            if let Some(b) = bytes {
                let img = self.image_cache(None).load(b);
                let _ = img.wait();
                self.images.insert(url.clone(), img);
            }
            self.image_seq += 1;
            self.image_states.insert(url, images::ImgState::Done);
        }
    }

    #[cfg(target_arch = "wasm32")]
    fn want_urls(&mut self, urls: Vec<String>, _hero: bool) {
        if !self.sync { return; }
        for url in urls {
            if self.images.contains_key(&url) || self.image_states.contains_key(&url) { continue; }
            let img = self.image_cache(None).url(&url, 320.0, scale());
            let _ = img.wait();
            self.images.insert(url.clone(), img);
            self.image_states.insert(url, images::ImgState::Done);
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn start_image_pool(&mut self) {
        if self.image_pool.is_some() { return; }
        let Some(h) = self.handle.clone() else { return };
        self.image_pool = Some(images::FetchPool::start(images::MAX_IMAGE_FETCHES, h));
    }

    #[cfg(target_arch = "wasm32")]
    fn start_image_pool(&mut self) {}
}

/// Every answer from the server is a connection report: one that couldn't reach it drops the
/// app into the offline shell at once, rather than waiting for the retry probe's next turn.
fn note_reach<T>(s: &mut State, r: &Result<T, String>) {
    if let Err(e) = r && api::unreachable(e) && s.screen == Screen::Main && s.session.is_some() {
        set_offline(s, true);
    }
}

// ── The connection hooks downloads own ───────────────────────────────────────────────
// Offline mode exists to browse what's downloaded and to report what was watched offline, so it
// belongs to downloads. The web build has no downloads and can therefore never go offline: these
// are the few hooks the shared code calls, as no-ops there, so that code needs no `cfg` of its own.

/// The server stopped (or started) answering: swap to the offline shell or back.
#[cfg(not(any(target_arch = "wasm32", target_os = "ios")))]
fn set_offline(s: &mut State, offline: bool) { downloads::set_offline(s, offline); }
#[cfg(any(target_arch = "wasm32", target_os = "ios"))]
fn set_offline(_s: &mut State, _offline: bool) {}

/// The manual Refresh while offline: ask the server whether it's back.
#[cfg(not(any(target_arch = "wasm32", target_os = "ios")))]
fn check_now(s: &mut State) { downloads::check_now(s); }
#[cfg(any(target_arch = "wasm32", target_os = "ios"))]
fn check_now(_s: &mut State) {}

/// Artwork cached beside a download (macOS only). The web and iOS builds have no downloads, so
/// there is no such cache to look in.
#[cfg(not(any(target_arch = "wasm32", target_os = "ios")))]
fn downloaded_art(url: &str) -> Option<Vec<u8>> { downloads::art_get(url) }
#[cfg(target_os = "ios")]
fn downloaded_art(_url: &str) -> Option<Vec<u8>> { None }

/// Locally generated trickplay frames (desktop downloads): read from disk, never fetched.
fn is_local_trickplay_url(url: &str) -> bool { url.starts_with(trickplay::LOCAL_SCHEME) }
#[cfg(not(any(target_arch = "wasm32", target_os = "ios")))]
pub(crate) fn local_trickplay_image(url: &str) -> Option<Vec<u8>> { local_trickplay::image_get(url) }
#[cfg(any(target_arch = "wasm32", target_os = "ios"))]
pub(crate) fn local_trickplay_image(_url: &str) -> Option<Vec<u8>> { None }

/// `SPLICE_DEBUG`: counts image loads from disk vs. network.
fn debug_count(disk: bool) {
    static DISK: AtomicU32 = AtomicU32::new(0);
    static NET: AtomicU32 = AtomicU32::new(0);
    if api::env_os("SPLICE_DEBUG").is_none() { return; }
    let (d, n) = if disk { (DISK.fetch_add(1, Ordering::Relaxed) + 1, NET.load(Ordering::Relaxed)) }
        else { (DISK.load(Ordering::Relaxed), NET.fetch_add(1, Ordering::Relaxed) + 1) };
    eprintln!("splice: images from disk {d}, from network {n}");
}

// ── Sign in ──────────────────────────────────────────────────────────────────────────

pub fn connect(s: &mut State) {
    if s.busy || s.server_in.text.trim().is_empty() { return; }
    let url = s.server_in.text.clone();
    s.busy = true;
    s.error = None;
    s.run(move || api::check_server(&url), |s, r| {
        s.busy = false;
        match r {
            Ok(server) => { s.server = Some(server); s.screen = Screen::Login; }
            Err(e) => s.error = Some(e),
        }
    });
}

pub fn sign_in(s: &mut State) {
    let Some((server, name)) = s.server.clone() else { return };
    if s.busy || s.user_in.text.trim().is_empty() { return; }
    let (user, pw) = (s.user_in.text.trim().to_string(), s.pass_in.text.clone());
    s.busy = true;
    s.error = None;
    s.run(move || api::sign_in(&server, &name, &user, &pw), |s, r| {
        s.busy = false;
        match r {
            Ok(session) => profiles::signed_in(s, session),
            Err(e) => s.error = Some(e),
        }
    });
}

/// Signs the active profile out (the others stay).
pub fn sign_out(s: &mut State) {
    let Some(id) = s.session.as_ref().map(|x| x.user_id.clone()) else { return };
    profiles::sign_out(s, &id, None);
}

/// Drops everything the active profile loaded and its answers still on their way. Decoded
/// images stay: they're keyed by URL, the same for every profile.
pub(crate) fn clear(s: &mut State) {
    #[cfg(not(any(target_arch = "wasm32", target_os = "ios")))]
    downloads::close(s);
    s.index.clear();
    s.generation += 1;
    s.store = None;
    s.home = None;
    s.libs = None;
    s.grids.clear();
    s.filters.reset();
    s.near_end.clear();
    s.infos.clear();
    s.item_dtos.clear();
    s.seasons.clear();
    s.episodes.clear();
    s.similar.clear();
    s.fresh.clear();
    s.req_seq.clear();
    s.refresh = None;
    // A fetch from the old profile will be dropped by its generation, never clearing this gate.
    s.home_refreshing = false;
    s.home_again = false;
    s.overlays.clear();
    s.hubs = hubs::Hubs::default();
    s.plaque = None;
    s.palette = None;
    s.nav_search = NavSearch::default();
    s.search.cancel();
    s.confirm_delete = None;
    s.selection = selection::Selection::default();
    s.menu = None;
    s.picked.clear();
    s.reset_images();
    s.account = None;
    s.adding_back = None;
    s.settings.notices = false;
    s.settings.saved_open = false;
    s.settings.confirm_forget_all = false;
    s.settings.saved_names_loading = false;
    s.watch_stats.reset();
    s.servers.menu = None;
    s.servers.add_open = false;
    s.servers.confirm_remove = None;
    s.servers.renaming = None;
    s.error = None;
}

pub fn change_server(s: &mut State) {
    s.error = None;
    s.servers.add_open = false;
    s.screen = Screen::Server;
}

// ── Browsing ─────────────────────────────────────────────────────────────────────────

pub fn open_tab(s: &mut State, tab: Tab) {
    // Offline, Downloads is the whole app: a tab shortcut or a stray pick can't leave the shell.
    let tab = if crate::DOWNLOADS && s.offline { Tab::Downloads } else { tab };
    s.tab = tab;
    selection::clear(s);
    s.filters.close_ui();
    plaque_close(s);
    s.overlays.clear();
    s.palette = None;
    s.filters.close_ui();
    s.nav_search.open = false;
    s.nav_search.search.waiting = false;
    if s.session.is_none() { return; }
    match tab {
        Tab::Home => refresh_home(s),
        Tab::Movies | Tab::Shows => load_libs(s, false),
        Tab::Downloads => {
            #[cfg(not(any(target_arch = "wasm32", target_os = "ios")))]
            {
                let urls = s.dl.entries.iter().flat_map(|e| [s.poster_url(e.poster.as_ref()), s.still_url(e.still.as_ref())]).flatten().collect();
                s.want_urls(urls, false);
            }
        }
    }
}

/// One request belonging to the current manual refresh finished (or was dropped).
pub(crate) fn finish_refresh_op(s: &mut State, id: u64) {
    let clear = if let Some(r) = s.refresh.as_mut() {
        if r.id == id {
            r.active = r.active.saturating_sub(1);
            !r.launching && r.active == 0
        } else { false }
    } else { false };
    if clear { s.refresh = None; }
}

/// Forces Home's rows to revalidate, keeping what's shown mounted until the answer lands. Every
/// way Home reappears (a closed detail page, the player closing, the Home tab, the window coming
/// back from the background, a profile switch) goes through here, so the rows never stay stale.
/// One fetch at a time: a call while one is in flight queues a single follow-up instead of piling
/// up when the user bounces between pages quickly.
pub fn refresh_home(s: &mut State) {
    if s.offline { return; }
    if s.screen != Screen::Main || s.tab != Tab::Home || s.has_overlay() || s.player_visible() { return; }
    if s.session.is_none() || s.store.is_none() { return; }
    s.fresh.remove("home");
    load_home(s, true);
}

fn load_home(s: &mut State, force: bool) {
    if s.offline { return; }
    if !matches!(s.home, Some(Load::Ready(_))) {
        s.home = Some(match s.cached::<Rows>("home") { Some(rows) => Load::Ready(rows), None => Load::Loading });
    }
    if let Some(Load::Ready(rows)) = &s.home {
        let all: Vec<Item> = rows.iter().flat_map(|r| r.1.iter().cloned()).collect();
        s.want_images(&all);
    }
    // Cards move between rows by item id (see `poster` in the view); swapping the whole `Rows`
    // in one commit lets Rune match them and fly them to their new place.
    if s.home_refreshing {
        // A forced caller (a reappearance) wants the latest state, not this fetch's; run once
        // more when it lands. A non-forced one can use the answer already on its way.
        s.home_again |= force;
        return;
    }
    s.home_refreshing = true;
    let started = s.revalidate("home".into(), force, api::home, |s, r| {
        s.home_refreshing = false;
        match r {
            Ok(rows) => {
                let all: Vec<Item> = rows.iter().flat_map(|r| r.1.iter().cloned()).collect();
                s.want_images(&all);
                // Swap in only what changed, so an unchanged Home doesn't redraw.
                if !matches!(&s.home, Some(Load::Ready(old)) if *old == rows) { s.home = Some(Load::Ready(rows)); }
            }
            Err(e) => if !matches!(s.home, Some(Load::Ready(_))) { s.home = Some(Load::Failed(e)) },
        }
        if std::mem::take(&mut s.home_again) { refresh_home(s); }
    });
    // Nothing was started (already fresh for a non-forced call, or no session/store): let the
    // next reappearance try, and don't leave the one-fetch gate closed.
    if !started { s.home_refreshing = false; }
}

fn load_libs(s: &mut State, force: bool) {
    if s.offline { return; }
    if !matches!(s.libs, Some(Load::Ready(_))) {
        s.libs = Some(match s.cached::<Vec<Library>>("views") { Some(l) => Load::Ready(l), None => Load::Loading });
    }
    load_grid(s, false);
    s.revalidate("views".into(), force, api::libraries, |s, r| match r {
        Ok(libs) => {
            if !matches!(&s.libs, Some(Load::Ready(old)) if *old == libs) { s.libs = Some(Load::Ready(libs)); }
            load_grid(s, false);
        }
        Err(e) => if !matches!(s.libs, Some(Load::Ready(_))) { s.libs = Some(Load::Failed(e)) },
    });
}

pub fn retry(s: &mut State) {
    match s.tab {
        Tab::Home => { s.home = None; load_home(s, true); }
        Tab::Downloads => {}
        _ => {
            if matches!(s.libs, Some(Load::Failed(_))) { s.libs = None; }
            if let Some(lib) = current_library(s) {
                if matches!(s.grids.get(&lib.id), Some(Load::Failed(_))) { s.grids.remove(&lib.id); }
            }
            load_libs(s, true);
        }
    }
}

/// Refetches the page on screen (the palette/Developer Tools Refresh and ⌘R). Offline, that means
/// asking the server whether it's back — the same probe the titlebar's Refresh runs. The current
/// overlay page (item, person or hub) is refreshed in place; without one, the current tab is.
/// Everything else fetched earlier is marked stale so the next visit revalidates normally.
pub fn refresh(s: &mut State) {
    if s.offline {
        check_now(s);
        return;
    }
    let target = match s.overlays.last() {
        Some(Overlay::Item(d)) => format!("item:{}", d.id),
        Some(Overlay::Person(p)) => format!("person:{}", p.id),
        Some(Overlay::Hub(h)) => format!("hub:{}", h.seq),
        None => match s.tab {
            Tab::Home => "home".into(),
            Tab::Downloads => "downloads".into(),
            Tab::Movies | Tab::Shows => format!("grid:{:?}:{}", s.tab, current_library(s).map(|l| l.id).unwrap_or_default()),
        },
    };
    if s.refresh.as_ref().is_some_and(|r| r.target == target && r.active > 0) { return; }
    s.fresh.clear();
    crate::filters::mark_stale(s);
    s.next_refresh += 1;
    let round = s.next_refresh;
    s.refresh = Some(RefreshRound { id: round, target, active: 0, launching: true });
    match s.overlays.last() {
        Some(Overlay::Item(_)) => refresh_detail(s),
        Some(Overlay::Person(p)) => {
            let id = p.id.clone();
            hubs::load_person(s, &id, true);
        }
        Some(Overlay::Hub(h)) => {
            let seq = h.seq;
            hubs::refresh_hub(s, seq);
        }
        None => match s.tab {
            Tab::Home => load_home(s, true),
            Tab::Downloads => {}
            _ => refresh_library(s),
        },
    }
    if let Some(r) = s.refresh.as_mut() {
        r.launching = false;
        if r.active == 0 { s.refresh = None; }
    }
}

/// Manual Refresh on Movies/Shows: revalidate the library list and the current grid once, with
/// whatever filters and sort are active. If the libraries were still loading, the grid follows
/// once they arrive.
fn refresh_library(s: &mut State) {
    if s.offline { return; }
    if !matches!(s.libs, Some(Load::Ready(_))) {
        s.libs = Some(match s.cached::<Vec<Library>>("views") { Some(l) => Load::Ready(l), None => Load::Loading });
    }
    load_grid(s, true);
    s.revalidate("views".into(), true, api::libraries, |s, r| match r {
        Ok(libs) => {
            let before = current_library(s).map(|l| l.id);
            if !matches!(&s.libs, Some(Load::Ready(old)) if *old == libs) { s.libs = Some(Load::Ready(libs)); }
            let after = current_library(s).map(|l| l.id);
            if after.is_some() && before != after { load_grid(s, false); }
        }
        Err(e) => if !matches!(&s.libs, Some(Load::Ready(_))) { s.libs = Some(Load::Failed(e)); },
    });
}

/// "Clear Cache" from the palette's Developer Tools: drops the on-disk API/JSON and image
/// caches and the decoded copies in memory, then refetches the current page. `profiles.json`,
/// the downloads folder and the app's own settings are untouched.
pub fn clear_caches(s: &mut State) {
    cache::clear_disk();
    s.images.clear();
    s.reset_images();
    s.fresh.clear();
    s.refresh = None;
    s.index.clear();
    s.infos.clear();
    s.item_dtos.clear();
    s.seasons.clear();
    s.episodes.clear();
    s.similar.clear();
    s.home = None;
    s.libs = None;
    s.grids.clear();
    s.near_end.clear();
    load_index(s);
    refresh(s);
}

pub fn kind(tab: Tab) -> &'static str { if tab == Tab::Movies { "movies" } else { "tvshows" } }

pub fn libraries_for(s: &State, tab: Tab) -> Vec<Library> {
    match &s.libs {
        Some(Load::Ready(l)) => l.iter().filter(|l| l.kind == kind(tab)).cloned().collect(),
        _ => vec![],
    }
}

pub fn current_library(s: &State) -> Option<Library> {
    let libs = libraries_for(s, s.tab);
    let picked = s.picked.get(kind(s.tab));
    let named = if s.tab == Tab::Movies { "Movies" } else { "Shows" };
    libs.iter().find(|l| Some(&l.id) == picked)
        .or_else(|| libs.iter().find(|l| l.name == named))
        .or(libs.first()).cloned()
}

pub fn pick_library(s: &mut State, id: String) {
    selection::clear(s);
    s.filters.close_ui();
    s.picked.insert(kind(s.tab), id);
    load_grid(s, false);
}

/// The current library's grid: filter options/index, memory cache, else disk, then refreshed as
/// far as it was scrolled.
fn load_grid(s: &mut State, force: bool) {
    if s.offline { return; }
    let Some(lib) = current_library(s) else { return };
    #[cfg(not(target_os = "ios"))]
    crate::filters::ensure(s, &lib, force);
    crate::filters::load(s, &lib, force);
}

/// The grid's viewport reports whether its end is near; near means fetch the next page.
pub fn near_end(s: &mut State, lib: String, near: bool) {
    s.near_end.insert(lib.clone(), near);
    keep_filling(s, &lib);
}

/// After a page lands the viewport may still be near the end (it only reports changes), so
/// keep fetching until it isn't or the library runs out.
fn keep_filling(s: &mut State, lib: &str) {
    let current = current_library(s).is_some_and(|l| l.id == lib);
    if current && s.near_end.get(lib) == Some(&true) && !s.has_overlay() {
        load_more(s);
    }
}

pub fn load_more(s: &mut State) {
    crate::filters::load_more(s);
}

pub fn retry_more(s: &mut State) {
    let Some(lib) = current_library(s) else { return };
    if let Some(Load::Ready(g)) = s.grids.get_mut(&lib.id) { g.more = None; }
    load_more(s);
}

// ── Detail page ──────────────────────────────────────────────────────────────────────

/// Starts fetching what a card's detail page shows first (hovering a card calls this). Low
/// priority: anything actually on screen still wins while the pointer rests on a card.
pub fn prefetch(s: &mut State, it: &Item) {
    let urls = [s.backdrop_low_url(it.backdrop.as_ref()), s.backdrop_url(it.backdrop.as_ref()), s.logo_url(it.logo.as_ref())];
    s.request_images(urls.into_iter().flatten(), images::TIER_PREFETCH);
}

/// What a card already knows, shown until the item itself arrives.
fn seed(it: &Item, id: &str) -> Info {
    let series = matches!(it.kind.as_str(), "Episode" | "Season" | "Series");
    Info {
        id: id.into(),
        kind: if series { "Series".into() } else { it.kind.clone() },
        title: it.title.clone(),
        year: if it.kind == "Episode" { String::new() } else { it.year.clone() },
        rating: None, score: None, runtime: None, genres: vec![], overview: String::new(),
        poster: it.image.clone(), backdrop: it.backdrop.clone(), logo: it.logo.clone(), resume: 0.0,
        played: it.played, favorite: it.favorite, can_delete: it.can_delete,
        poster_hash: it.image_hash.clone(), backdrop_hash: it.backdrop_hash.clone(), people: vec![], studios: vec![],
    }
}

/// Opens a card: movies and series as themselves, an episode or season as its series.
pub fn open_item(s: &mut State, it: &Item, tx: Option<&mut rune::Tx>) { open_from(s, it, None, tx) }

/// As `open_item`, for a card on a page: `from` names that page and the exact card (their page
/// and item id), so that one card's picture flies into this page's poster and back (`poster`,
/// `plaque_id`). Every other way into a page (search, a "Go to" row, a related card) passes
/// `None` and the poster enters by itself.
///
/// A handover started moments ago is still lifted above the window (see `PLAQUE_SETTLE`), so a
/// page opened inside that tail lands it first (`tx.settle` ends every running screen path in
/// this commit, and `landing` also skips matching) and opens without a handover. Otherwise the
/// old poster would be left flying — and, once landed, sitting — over the page just opened.
pub fn open_from(s: &mut State, it: &Item, from: Option<CardSource>, mut tx: Option<&mut rune::Tx>) {
    let busy = plaque_busy(s);
    let from = from.filter(|_| !busy);
    s.plaque = from.as_ref().map(|_| Instant::now());
    if busy && let Some(tx) = tx.as_deref_mut() { tx.settle(); }
    // A page opens at the top, where its poster is on screen; the view's intersection observer
    // corrects this if the window is small enough that it isn't.
    s.plaque_onscreen = true;
    let (id, want_season) = match it.kind.as_str() {
        "Episode" => (it.series_id.clone().unwrap_or_else(|| it.id.clone()), it.season_id.clone()),
        "Season" => (it.series_id.clone().unwrap_or_else(|| it.id.clone()), Some(it.id.clone())),
        _ => (it.id.clone(), None),
    };
    selection::clear(s);
    s.palette = None;
    s.nav_search.open = false;
    s.nav_search.search.waiting = false;
    prefetch(s, it);
    let key = format!("info-{id}");
    let known = s.infos.get(&id).cloned().or_else(|| s.cached::<Info>(&key));
    let (info, partial) = match known {
        Some(i) => (i, false),
        None if !it.title.is_empty() => (seed(it, &id), true),
        None => (seed(it, &id), true),
    };
    // Offline nothing further arrives: what the card (or the download) knew is the page.
    let partial = partial && !s.offline;
    let series = info.kind == "Series";
    if !partial {
        if !s.offline { s.infos.insert(id.clone(), info.clone()); }
        want_hero(s, &info);
    }
    // Opening an item from a card while the same item is already on top just returns to it.
    if matches!(s.overlays.last(), Some(Overlay::Item(d)) if d.id == id) { return; }
    let page = Detail { id: id.clone(), info: Load::Ready(info), partial, seasons: None, season: None, prev_season: None, overview_open: false, season_dir: 1.0, season_scroll_animate: false, season_scroll_w: None, want_season, episodes: HashMap::new(), similar: Load::Loading, from };
    s.overlays.push(Overlay::Item(Box::new(page)));
    if series { load_seasons(s, false); }
    load_similar(s, false);
    // Keyboard focus moves with the page: the detail sheet itself takes focus (announcing its
    // title), and Tab then reaches its actions and episodes in order.
    if let Some(tx) = tx {
        let ring = tx.focus_visible();
        tx.focus_when_shown(format!("detail/{id}"), ring);
    }
    load_info(s, &id, false);
}

/// Fetches (or force-refreshes) an item page's info. Keeps the shown page until the answer
/// lands, and only changes it when the server's item differs.
fn load_info(s: &mut State, id: &str, force: bool) {
    let key = format!("info-{id}");
    let id = id.to_string();
    let fetch = id.clone();
    s.revalidate(key, force, move |ss| api::info(ss, &fetch), move |s, r| {
        if let Ok(i) = &r { s.infos.insert(id.clone(), i.clone()); want_hero(s, i); }
        let Some(d) = s.item_page_mut(&id) else { return };
        match r {
            Ok(i) => {
                let was_series = matches!(&d.info, Load::Ready(old) if old.kind == "Series");
                if d.partial || !matches!(&d.info, Load::Ready(old) if *old == i) { d.info = Load::Ready(i.clone()); }
                d.partial = false;
                if i.kind == "Series" && (!was_series || d.seasons.is_none()) { load_seasons(s, false); }
            }
            // Offline, what the card (or the download) knew stands in.
            Err(e) if d.partial && api::unreachable(&e) => d.partial = false,
            Err(e) => if d.partial { d.info = Load::Failed(e) },
        }
    });
}

/// Manual Refresh on a detail page: info, similar, the selected season's episodes and the
/// seasons list all refetch forced, in place. Other seasons are stale (the caller cleared the
/// freshness marks) and refetch when next picked; the current season stays picked even if the
/// seasons answer removes another season.
fn refresh_detail(s: &mut State) {
    let Some(d) = s.top_item() else { return };
    let id = d.id.clone();
    let season = d.season.clone();
    load_info(s, &id, true);
    load_similar(s, true);
    // Episodes before seasons: in the synchronous scene mode load_seasons can choose a new
    // season when the picked one disappeared, and that final choice must win.
    if let Some(season) = season { pick_season(s, season, true); }
    let series = s.top_item().is_some_and(|d| matches!(&d.info, Load::Ready(i) if i.kind == "Series") || d.seasons.is_some() || d.season.is_some());
    if series { load_seasons(s, true); }
}

fn want_hero(s: &mut State, i: &Info) {
    if !s.sync { return; }
    let urls = [s.backdrop_low_url(i.backdrop.as_ref()), s.backdrop_url(i.backdrop.as_ref()), s.logo_url(i.logo.as_ref())];
    s.want_urls(urls.into_iter().flatten().collect(), true);
    let poster = s.poster_url(i.poster.as_ref());
    s.want_urls(poster.into_iter().collect(), false);
    s.want_people(&i.people);
}

fn load_seasons(s: &mut State, force: bool) {
    let Some(id) = s.top_item().map(|d| d.id.clone()) else { return };
    // Offline the picker is the downloads: only seasons with a downloaded episode, never the
    // server's list nor a stale cached one. (The web build has no downloads, so no offline.)
    #[cfg(not(any(target_arch = "wasm32", target_os = "ios")))]
    if s.offline {
        let list = downloads::seasons(s, &id);
        set_seasons(s, &id, list, false);
        return;
    }
    let key = format!("seasons-{id}");
    if !force {
        let known = s.seasons.get(&id).cloned().or_else(|| s.cached::<Vec<Season>>(&key));
        if let Some(list) = known { set_seasons(s, &id, list, false); }
        else if let Some(d) = s.item_page_mut(&id) { d.seasons = Some(Load::Loading); }
    } else if let Some(d) = s.item_page_mut(&id) && d.seasons.is_none() {
        d.seasons = Some(Load::Loading);
    }
    let fetch = id.clone();
    s.revalidate(key, force, move |ss| api::seasons(ss, &fetch), move |s, r| match r {
        Ok(list) => set_seasons(s, &id, list, force),
        Err(e) => if let Some(d) = s.item_page_mut(&id) && !matches!(d.seasons, Some(Load::Ready(_))) {
            d.seasons = Some(Load::Failed(e));
        },
    });
}

fn set_seasons(s: &mut State, series: &str, list: Vec<Season>, force: bool) {
    // Offline the list is the downloads' and stands in for nothing else: it must not be what an
    // online page reads back first.
    if !s.offline { s.seasons.insert(series.to_string(), list.clone()); }
    let want = {
        let Some(d) = s.item_page_mut(series) else { return };
        if !matches!(&d.seasons, Some(Load::Ready(old)) if *old == list) { d.seasons = Some(Load::Ready(list.clone())); }
        d.want_season.take()
    };
    let current = s.item_page(series).and_then(|d| d.season.clone());
    let keep = current.clone().filter(|id| list.iter().any(|x| &x.id == id));
    let season = keep.or_else(|| list.iter().find(|x| Some(&x.id) == want.as_ref()).map(|x| x.id.clone())).or_else(|| list.first().map(|x| x.id.clone()));
    let Some(season) = season else { return };
    let changed = current.as_deref() != Some(season.as_str());
    // A forced seasons refresh keeps the picked season (whose episodes refresh_detail already
    // forces); only a newly chosen season needs its episodes fetched here. The normal path
    // keeps its old behavior of letting pick_season decide.
    if !force || changed { pick_season(s, season, force); }
}

pub fn pick_season(s: &mut State, season: String, force: bool) {
    let Some(d) = s.top_item_mut() else { return };
    if let (Some(old), Some(Load::Ready(list))) = (d.season.as_ref(), d.seasons.as_ref()) && *old != season {
        let at = |id: &str| list.iter().position(|x| x.id == id);
        d.season_dir = if at(&season) >= at(old) { 1.0 } else { -1.0 };
    }
    if d.season.as_ref() != Some(&season) && d.season.as_ref().is_some_and(|old| matches!(d.episodes.get(old), Some(Load::Ready(_)))) {
        d.prev_season = d.season.clone();
    }
    d.season = Some(season.clone());
    let id = d.id.clone();
    // Offline the list is what was downloaded for this season, never the server's or the cache's.
    #[cfg(not(any(target_arch = "wasm32", target_os = "ios")))]
    if s.offline {
        let eps = downloads::episodes(s, &id, &season);
        set_episodes(s, &id, &season, eps);
        return;
    }
    let key = format!("episodes-{season}");
    let page_ready = s.item_page(&id).is_some_and(|d| matches!(d.episodes.get(&season), Some(Load::Ready(_))));
    if !(force && page_ready) {
        let known = s.episodes.get(&season).cloned().or_else(|| s.cached::<Vec<Episode>>(&key));
        match known {
            Some(eps) => set_episodes(s, &id, &season, eps),
            None => if let Some(d) = s.item_page_mut(&id) && !matches!(d.episodes.get(&season), Some(Load::Ready(_))) {
                d.episodes.insert(season.clone(), Load::Loading);
            },
        }
    }
    let (fetch_id, fetch_season) = (id.clone(), season.clone());
    s.revalidate(key, force, move |ss| api::episodes(ss, &fetch_id, &fetch_season), move |s, r| match r {
        Ok(eps) => set_episodes(s, &id, &season, eps),
        Err(e) => if let Some(d) = s.item_page_mut(&id) && !matches!(d.episodes.get(&season), Some(Load::Ready(_))) {
            d.episodes.insert(season, Load::Failed(e));
        },
    });
}

fn set_episodes(s: &mut State, series: &str, season: &str, eps: Vec<Episode>) {
    let urls = eps.iter().filter_map(|e| s.still_url(e.still.as_ref())).collect();
    s.want_urls(urls, false);
    // Offline these are the downloads, which the online page must refetch rather than reuse.
    if !s.offline { s.episodes.insert(season.to_string(), eps.clone()); }
    let Some(d) = s.item_page_mut(series) else { return };
    if !matches!(d.episodes.get(season), Some(Load::Ready(old)) if *old == eps) {
        d.episodes.insert(season.to_string(), Load::Ready(eps));
    }
}

/// The bottom "More Like This" row: cached first, refreshed in the background.
fn load_similar(s: &mut State, force: bool) {
    let Some(id) = s.top_item().map(|d| d.id.clone()) else { return };
    let key = format!("similar-{id}");
    let known = s.similar.get(&id).cloned().or_else(|| s.cached::<Vec<Item>>(&key));
    let offline = s.offline;
    let page_ready = s.item_page(&id).is_some_and(|d| matches!(d.similar, Load::Ready(_)));
    if !(force && page_ready) {
        if let Some(list) = known { set_similar(s, &id, list); }
        else if let Some(d) = s.item_page_mut(&id) { d.similar = if offline { Load::Failed("Recommendations aren't saved for offline.".into()) } else { Load::Loading }; }
    }
    let fetch = id.clone();
    s.revalidate(key, force, move |ss| api::similar(ss, &fetch), move |s, r| match r {
        Ok(list) => set_similar(s, &id, list),
        Err(e) => if let Some(d) = s.item_page_mut(&id) && !matches!(d.similar, Load::Ready(_)) {
            d.similar = Load::Failed(e);
        },
    });
}

fn set_similar(s: &mut State, id: &str, list: Vec<Item>) {
    s.want_images(&list);
    s.similar.insert(id.to_string(), list.clone());
    let Some(d) = s.item_page_mut(id) else { return };
    if !matches!(&d.similar, Load::Ready(old) if *old == list) { d.similar = Load::Ready(list); }
}

/// Try the recommendations row again after a failed load.
pub fn retry_similar(s: &mut State) {
    let Some(d) = s.top_item() else { return };
    let (id, failed) = (d.id.clone(), matches!(d.similar, Load::Failed(_)));
    if !failed { return; }
    s.fresh.remove(&format!("similar-{id}"));
    load_similar(s, true);
}

pub fn retry_detail(s: &mut State) {
    let Some(d) = s.top_item() else { return };
    let (info_failed, seasons_failed, id, season) =
        (matches!(d.info, Load::Failed(_)), matches!(d.seasons, Some(Load::Failed(_))), d.id.clone(), d.season.clone());
    if info_failed {
        s.fresh.remove(&format!("info-{id}"));
        let it = Item { id, ..Default::default() };
        s.overlays.pop();
        open_item(s, &it, None);
    } else if seasons_failed {
        load_seasons(s, true);
    } else if let Some(season) = season {
        s.fresh.remove(&format!("episodes-{season}"));
        pick_season(s, season, true);
    }
}

/// Back online with a detail page open: its seasons and episodes were the downloads' (an
/// offline-only view), so the page is opened again from the item itself — cached info first,
/// then the server's own seasons and recommendations.
pub fn reopen_detail(s: &mut State) {
    let Some(d) = s.top_item() else { return };
    let (id, kind) = (d.id.clone(), match &d.info { Load::Ready(i) => i.kind.clone(), _ => "Series".into() });
    let it = match &d.info {
        Load::Ready(i) => Item {
            id, kind, title: i.title.clone(), year: i.year.clone(), image: i.poster.clone(),
            backdrop: i.backdrop.clone(), logo: i.logo.clone(), image_hash: i.poster_hash.clone(),
            backdrop_hash: i.backdrop_hash.clone(), ..Default::default()
        },
        _ => Item { id, ..Default::default() },
    };
    // The page stays where it was opened from, so its poster still flies back to that card.
    let from = d.from.clone();
    s.overlays.pop();
    open_from(s, &it, from, None);
}

/// After the player closes: Continue Watching, Next Up and resume points have moved, so those
/// refetch now (in the background, the screen keeps what it shows until they land).
pub fn refresh_after_playback(s: &mut State) {
    #[cfg(not(any(target_arch = "wasm32", target_os = "ios")))]
    crate::smart_downloads::after_playback(s);
    refresh_home(s);
    let Some(d) = s.top_item() else { return };
    let (id, season) = (d.id.clone(), d.season.clone());
    s.fresh.remove(&format!("info-{id}"));
    let fetch = id.clone();
    s.revalidate(format!("info-{id}"), true, move |ss| api::info(ss, &fetch), move |s, r| {
        if let Ok(info) = r {
            s.infos.insert(id.clone(), info.clone());
            if let Some(d) = s.item_page_mut(&id) { d.info = Load::Ready(info); }
        }
    });
    if let Some(season) = season {
        s.fresh.remove(&format!("episodes-{season}"));
        pick_season(s, season, true);
    }
}

pub fn toggle_overview(s: &mut State) {
    if let Some(d) = s.top_item_mut() { d.overview_open = !d.overview_open; }
}

/// Closes the top layered page: an item, person or hub detail pops back to the page beneath it
/// (the browse view when it was the first layer).
pub fn close_detail(s: &mut State) {
    match s.overlays.last() {
        Some(Overlay::Item(_)) => plaque_close(s),
        Some(Overlay::Person(_)) => hubs::close_person(s),
        Some(Overlay::Hub(_)) | None => {}
    }
    s.overlays.pop();
    s.menu = None;
    selection::clear(s);
    refresh_home(s);
}

/// The library index the palette searches locally: from disk at once, refreshed in the background.
fn load_index(s: &mut State) {
    if s.offline { return; }
    if s.index.is_empty() && let Some(ix) = s.cached::<Vec<Item>>("index") { s.index = ix; }
    s.revalidate("index".into(), false, api::index, |s, r| if let Ok(ix) = r { s.index = ix; });
}

// ── Search: the ⌘K palette and the titlebar field ────────────────────────────────────

pub fn toggle_palette(s: &mut State, tx: &mut rune::Tx) {
    // The player keeps the palette closed, except that the Picture in Picture command
    // is reachable over it (the palette then offers only that command).
    if s.screen != Screen::Main || (s.player_visible() && !crate::pip::supported()) { return; }
    selection::clear(s);
    if s.palette.take().is_none() {
        // Only one search is open at a time; the titlebar field keeps its query for later.
        s.nav_search.open = false;
        s.nav_search.search.cancel(&mut s.search);
        s.palette = Some(Palette { search: Search::new(), sel: 0, page: PalettePage::Root });
        tx.focus_when_shown("palette/input", false);
    } else {
        if let Some(p) = s.palette.as_mut() { p.search.cancel(&mut s.search); }
    }
}

/// Focuses the titlebar search, opening its popover when there is something to show; with
/// `select`, ⌘F's ask, it also selects what the field holds. Below the width where the field
/// fits, the popover carries the field. A click into the field passes `false`, so it keeps its
/// caret where clicked even when already focused.
pub fn focus_nav_search(s: &mut State, tx: &mut rune::Tx, select: bool) {
    if s.screen != Screen::Main || s.playing.is_some() { return; }
    if !s.nav_search.open { selection::clear(s); }
    // The palette and the titlebar search never share the keyboard: taking the titlebar's
    // closes the palette's (and drops its search, if any was on its way).
    if s.palette.take().is_some() { s.search.cancel(); }
    if s.nav_layout.collapsed {
        s.nav_search.open = true;
        if select && tx.focused() == Some(NAV_POPOVER_INPUT) {
            let len = s.nav_search.search.query.text.len();
            s.nav_search.search.query.set_selection(0, len);
        }
        tx.focus_when_shown(NAV_POPOVER_INPUT, false);
        return;
    }
    s.nav_search.open = !s.nav_search.search.term().is_empty();
    // Already focused: `focus` changes nothing, so select the text here.
    if select && tx.focused() == Some(NAV_INPUT) {
        let len = s.nav_search.search.query.text.len();
        s.nav_search.search.query.set_selection(0, len);
    }
    tx.focus(NAV_INPUT, false);
}

/// The titlebar query changed: keep the popover open while there is a query (or while the
/// popover holds the field), then ask the shared search pipeline.
pub fn nav_query_changed(s: &mut State) {
    let session = if s.offline { None } else { s.session.clone() };
    let empty = s.nav_search.search.term().is_empty();
    s.nav_search.open = !empty || s.nav_layout.collapsed;
    s.nav_search.search.changed(session, &mut s.search);
    s.nav_search.sel = default_selection(&nav_results(s));
}

/// The titlebar field gained or lost focus: show results for what it already holds, and close
/// the popover when it leaves.
pub fn nav_focus_changed(s: &mut State, focused: bool) {
    if focused {
        if !s.nav_search.search.term().is_empty() { s.nav_search.open = true; }
    } else if s.nav_search.open {
        // Only while its popover is the search in charge: a blur as the ⌘K palette takes over
        // must not cancel the palette's own query.
        s.nav_search.open = false;
        s.nav_search.search.cancel(&mut s.search);
    }
}

/// Keys while a nav search field has focus. Fields of their own (a dialog's) never come here.
pub fn nav_on_input_key(s: &mut State, ev: &rune::KeyEvent, tx: &mut rune::Tx) -> bool {
    if !s.nav_search.open { return false; }
    let plain = !ev.mods.alt && !ev.mods.cmd && !ev.mods.shift;
    match &ev.key {
        rune::Key::Down if plain => nav_move(s, 1),
        rune::Key::Up if plain => nav_move(s, -1),
        rune::Key::Enter => {
            let sel = s.nav_search.sel;
            nav_pick(s, sel, tx);
        }
        rune::Key::Escape => {
            s.nav_search.open = false;
            s.nav_search.search.cancel(&mut s.search);
            // Collapsed, the field lives in the popover: hand focus back to the pill's button.
            if s.nav_layout.collapsed { tx.focus(NAV_FIELD, false); }
        }
        _ => return false,
    }
    true
}

/// The palette's query changed: same pipeline, same optimistic rows. The Developer Tools page
/// only filters its two local rows, so it never asks the server.
pub fn palette_query_changed(s: &mut State) {
    let session = if s.offline { None } else { s.session.clone() };
    let Some(p) = s.palette.as_mut() else { return };
    p.sel = 0;
    if p.page == PalettePage::Developer {
        p.search.hits = None;
        p.search.waiting = false;
        s.search.cancel();
        return;
    }
    p.search.changed(session, &mut s.search);
    let sel = default_selection(&palette_results(s));
    if let Some(p) = s.palette.as_mut() { p.sel = sel; }
}

/// Pushes the palette's Developer Tools page. The swap is an instant commit: no slide, no
/// crossfade and no shared node with the root list to morph through.
pub fn palette_push_dev(s: &mut State, tx: &mut rune::Tx) {
    let Some(p) = s.palette.as_mut() else { return };
    p.page = PalettePage::Developer;
    p.search = Search::new();
    p.sel = 0;
    s.search.cancel();
    tx.instant();
    tx.focus_when_shown("palette/input", false);
}

/// Back one level in the palette: Developer Tools → root, root → closed. Backspace on an empty
/// query and Escape both use this, so Escape on the subpage never closes the whole palette.
pub fn palette_back(s: &mut State, tx: &mut rune::Tx) {
    if s.palette.as_ref().is_some_and(|p| p.page == PalettePage::Developer) {
        if let Some(p) = s.palette.as_mut() {
            p.page = PalettePage::Root;
            p.search = Search::new();
            p.sel = 0;
        }
        s.search.cancel();
        tx.instant();
        tx.focus_when_shown("palette/input", false);
    } else {
        s.palette = None;
        s.search.cancel();
        tx.instant();
    }
}

/// `poll`: a search answer landed, or a notice's timer came due.
fn poll(s: &mut State, _: f64, tx: &mut rune::Tx) -> bool {
    // Publish the performance HUD's live text/graph on this frame (off: one bool check).
    crate::perf_hud::tick(s, tx);
    // The toast's own deadlines and the player's speed pill both expire on the app clock.
    let mut changed = toast::tick(s, tx);
    #[cfg(not(target_os = "ios"))]
    { changed |= update::tick(s, tx); }
    changed |= playback::tick(s, tx);
    #[cfg(not(any(target_arch = "wasm32", target_os = "ios")))]
    { changed |= crate::smart_downloads::tick(s, tx); }
    if let Some(ans) = s.filters.take_answer() {
        if crate::filters::poll_answer(s, ans) {
            tx.animated();
            changed = true;
        }
    }    let Some((term, result)) = s.search.take() else { return changed };
    // A search that couldn't reach the server is an outage noticed immediately: the shell swaps
    // to Downloads (and either search closes) on the same animated commit.
    if matches!(&result, Err(e) if api::unreachable(e)) {
        tx.animated();
        set_offline(s, true);
        // Offline mode changed what the view shows (tabs, page, badge): let it rebuild.
        return true;
    }
    tx.animated();
    let images = if let Some(p) = s.palette.as_mut() {
        if p.search.term() != term { return changed; }
        p.search.landed(term, result)
    } else if s.nav_search.open {
        if s.nav_search.search.term() != term { return changed; }
        s.nav_search.search.landed(term, result)
    } else {
        return changed;
    };
    // The freshly fused list can put a better match first: highlight the best row overall.
    if s.palette.is_some() {
        let sel = default_selection(&palette_results(s));
        if let Some(p) = s.palette.as_mut() { p.sel = sel; }
    } else if s.nav_search.open {
        s.nav_search.sel = default_selection(&nav_results(s));
    }
    if let Some(items) = images { s.want_images(&items); }
    true
}

pub enum Pick { Tab(Tab), Item(Item), Refresh, ClearCache, PlaybackInfo, PerfHud, WatchDiag, Developer, SignOut, Profile(String), CheckUpdates, WhatsNew, Settings, WatchStats, PictureInPicture }

/// One row of the palette.
pub struct Row { pub key: String, pub group: &'static str, pub label: String, pub info: String, pub image: Option<(String, String)>, pub hash: Option<String>, pub pick: Pick, pub enabled: bool, pub score: i32 }

/// Fold one character to its plain lowercase form, so matching ignores case and the accents
/// (é, ü, ł…) titles carry. Only the Latin ranges titles actually use are folded; anything else
/// passes through.
fn fold(c: char) -> char {
    match c {
        'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' | 'ā' | 'ă' | 'ą' => 'a',
        'ç' | 'ć' | 'č' => 'c',
        'ď' | 'đ' => 'd',
        'è' | 'é' | 'ê' | 'ë' | 'ē' | 'ĕ' | 'ė' | 'ę' | 'ě' => 'e',
        'ğ' | 'ĝ' | 'ġ' | 'ģ' => 'g',
        'ĥ' | 'ħ' => 'h',
        'ì' | 'í' | 'î' | 'ï' | 'ī' | 'ĭ' | 'į' | 'ı' => 'i',
        'ĵ' => 'j',
        'ķ' => 'k',
        'ĺ' | 'ļ' | 'ľ' | 'ł' => 'l',
        'ñ' | 'ń' | 'ņ' | 'ň' => 'n',
        'ò' | 'ó' | 'ô' | 'õ' | 'ö' | 'ø' | 'ō' | 'ŏ' | 'ő' => 'o',
        'ŕ' | 'ŗ' | 'ř' => 'r',
        'ś' | 'š' | 'ş' | 'ș' => 's',
        'ţ' | 'ť' | 'ț' => 't',
        'ù' | 'ú' | 'û' | 'ü' | 'ū' | 'ŭ' | 'ů' | 'ű' | 'ų' => 'u',
        'ŵ' => 'w',
        'ý' | 'ÿ' | 'ŷ' => 'y',
        'ź' | 'ż' | 'ž' => 'z',
        'æ' => 'a',
        'œ' => 'o',
        'ß' => 's',
        _ => c,
    }
}

/// The form both sides of a match are compared in: lowercase, folded, accents and punctuation
/// dropped; "&" reads as "and", apostrophes join ("What's" → "whats"), everything else splits
/// words. Spaces are single and trimmed, so word boundaries can be trusted.
fn normalize(s: &str) -> String {
    let mut out = String::new();
    for raw in s.chars().flat_map(char::to_lowercase) {
        if matches!(raw, '\'' | '’' | '‘' | '`' | 'ʼ') { continue; }
        if matches!(raw as u32, 0x0300..=0x036F) { continue; }
        if raw == '&' {
            out.push_str(" and ");
            continue;
        }
        let expanded = match raw { 'æ' => "ae", 'œ' => "oe", 'ß' => "ss", 'ĳ' => "ij", _ => "" };
        if !expanded.is_empty() {
            out.push_str(expanded);
            continue;
        }
        let c = fold(raw);
        if c.is_alphanumeric() { out.push(c); } else { out.push(' '); }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The title without a leading article ("the bear" → Some("bear")), when something follows it.
fn strip_article(t: &str) -> Option<&str> {
    t.strip_prefix("the ").map(str::trim_start).filter(|rest| !rest.is_empty())
}

/// Score tiers keep the ranking legible across types: a real title match always beats a weaker
/// kind of match, and only the faintest fuzzy match sits at the bottom.
const TIER_EXACT: i32 = 10_000;
const TIER_PREFIX: i32 = 8_000;
const TIER_TOKENS: i32 = 6_500;
const TIER_SUBSTRING: i32 = 5_000;
const TIER_TYPO: i32 = 3_000;
const TIER_SUBSEQ_CAP: i32 = 1_900;
const YEAR_TIER: i32 = 2_200;
const KIND_TIER: i32 = 1_100;
const SERVER_TIER: i32 = 500;
const SERVER_RANK_MAX: i32 = 20;
/// The most any popularity/user-data/recency tie-break can add: never enough to cross a tier.
const MAX_BOOST: i32 = 100;

/// Score of `q` being a prefix of `t` (the tail after it is already stripped). Ending on a word
/// boundary and leaving a short tail score higher than cutting through a word or a long title.
fn prefix_score(t: &str, q: &str, offset: i32) -> Option<i32> {
    let rest = t.strip_prefix(q)?;
    let boundary = rest.is_empty() || rest.starts_with(' ');
    let tail = rest.chars().count() as i32;
    Some(TIER_PREFIX + offset + if boundary { 150 } else { 0 } - (tail / 2).min(40))
}

/// All query tokens match distinct title words as prefixes or whole words, in any order. Returns
/// the best bonus over every assignment: exact words, order, adjacency and a match from word one.
fn token_prefix_bonus(q_tokens: &[&str], t_tokens: &[&str]) -> Option<i32> {
    if q_tokens.is_empty() || q_tokens.len() > t_tokens.len() { return None; }
    fn dfs(qi: usize, q_tokens: &[&str], t_tokens: &[&str], used: &mut [bool], picks: &mut Vec<usize>) -> Option<i32> {
        if qi == q_tokens.len() {
            let exact = picks.iter().enumerate().filter(|&(i, at)| t_tokens[*at] == q_tokens[i]).count() as i32;
            let increasing = picks.windows(2).all(|w| w[0] < w[1]);
            let contiguous = increasing && picks.windows(2).all(|w| w[1] == w[0] + 1);
            let mut bonus = exact * 25;
            if picks.len() > 1 && increasing { bonus += 180; }
            if picks.len() > 1 && contiguous { bonus += 120; }
            if picks[0] == 0 { bonus += 40; }
            return Some(bonus);
        }
        let tok = q_tokens[qi];
        let mut best: Option<i32> = None;
        for (i, word) in t_tokens.iter().enumerate() {
            if used[i] || !word.starts_with(tok) { continue; }
            used[i] = true;
            picks.push(i);
            if let Some(b) = dfs(qi + 1, q_tokens, t_tokens, used, picks) {
                best = Some(best.map_or(b, |cur: i32| cur.max(b)));
            }
            picks.pop();
            used[i] = false;
        }
        best
    }
    let mut used = vec![false; t_tokens.len()];
    let mut picks = Vec::with_capacity(q_tokens.len());
    dfs(0, q_tokens, t_tokens, &mut used, &mut picks)
}

fn token_match_score(q_tokens: &[&str], t_tokens: &[&str]) -> Option<i32> {
    let bonus = token_prefix_bonus(q_tokens, t_tokens)?;
    let extra = (t_tokens.len() - q_tokens.len()).min(20) as i32;
    Some(TIER_TOKENS + bonus - extra * 8)
}

/// `q` appears contiguously inside `t`, not at the start. A word-start match and an early one
/// rank a little above one buried in a long word or title.
fn substring_score(t: &str, q: &str) -> Option<i32> {
    let pos = t.find(q)?;
    let at_word_start = pos == 0 || t[..pos].chars().next_back() == Some(' ');
    let before = t[..pos].chars().count() as i32;
    let after = t[pos + q.len()..].chars().count() as i32;
    Some(TIER_SUBSTRING + if at_word_start { 120 } else { 0 } - before.min(24) * 2 - (after / 10).min(30))
}

/// Restricted (optimal string alignment) Damerau-Levenshtein distance: a substitution, insertion,
/// deletion or adjacent transposition each cost one edit. `None` once it exceeds `max`.
fn edit_distance(a: &[char], b: &[char], max: usize) -> Option<usize> {
    let (la, lb) = (a.len(), b.len());
    if la.abs_diff(lb) > max { return None; }
    if la == 0 { return (lb <= max).then_some(lb); }
    if lb == 0 { return (la <= max).then_some(la); }
    let mut prev2 = vec![0usize; lb + 1];
    let mut prev: Vec<usize> = (0..=lb).collect();
    let mut cur = vec![0usize; lb + 1];
    for i in 1..=la {
        cur[0] = i;
        for j in 1..=lb {
            let cost = usize::from(a[i - 1] != b[j - 1]);
            let mut v = (prev[j] + 1).min(cur[j - 1] + 1).min(prev[j - 1] + cost);
            if i > 1 && j > 1 && a[i - 1] == b[j - 2] && a[i - 2] == b[j - 1] {
                v = v.min(prev2[j - 2] + 1);
            }
            cur[j] = v;
        }
        std::mem::swap(&mut prev2, &mut prev);
        std::mem::swap(&mut prev, &mut cur);
    }
    let d = prev[lb];
    (d <= max).then_some(d)
}

/// Every query token is within the typo budget of a distinct title word (some may only need a
/// word prefix); total cost is the sum of edits, so a two-word phrase gets one slip overall.
fn token_typo_score(q_tokens: &[&str], t_tokens: &[&str], budget: usize) -> Option<i32> {
    if q_tokens.is_empty() || q_tokens.len() > t_tokens.len() { return None; }
    let q_chars: Vec<Vec<char>> = q_tokens.iter().map(|s| s.chars().collect()).collect();
    let t_chars: Vec<Vec<char>> = t_tokens.iter().map(|s| s.chars().collect()).collect();
    #[allow(clippy::too_many_arguments)]
    fn dfs(qi: usize, q_tokens: &[&str], t_tokens: &[&str], q_chars: &[Vec<char>], t_chars: &[Vec<char>],
           budget: usize, used: &mut [bool], picks: &mut Vec<usize>, cost: usize) -> Option<(usize, i32)> {
        if qi == q_tokens.len() {
            let exact = picks.iter().enumerate().filter(|&(i, at)| t_tokens[*at] == q_tokens[i]).count() as i32;
            let increasing = picks.windows(2).all(|w| w[0] < w[1]);
            let contiguous = increasing && picks.windows(2).all(|w| w[1] == w[0] + 1);
            let mut bonus = exact * 25;
            if picks.len() > 1 && increasing { bonus += 120; }
            if picks.len() > 1 && contiguous { bonus += 80; }
            if picks[0] == 0 { bonus += 40; }
            return Some((cost, bonus));
        }
        let mut best: Option<(usize, i32)> = None;
        for (i, word) in t_tokens.iter().enumerate() {
            if used[i] { continue; }
            let extra = if word.starts_with(q_tokens[qi]) {
                0
            } else {
                match edit_distance(&q_chars[qi], &t_chars[i], budget.saturating_sub(cost)) {
                    Some(d) => d,
                    None => continue,
                }
            };
            if cost + extra > budget { continue; }
            used[i] = true;
            picks.push(i);
            if let Some((c, b)) = dfs(qi + 1, q_tokens, t_tokens, q_chars, t_chars, budget, used, picks, cost + extra) {
                let better = best.is_none_or(|(bc, bb)| c < bc || (c == bc && b > bb));
                if better { best = Some((c, b)); }
            }
            picks.pop();
            used[i] = false;
        }
        best
    }
    let mut used = vec![false; t_tokens.len()];
    let mut picks = Vec::with_capacity(q_tokens.len());
    let (cost, bonus) = dfs(0, q_tokens, t_tokens, &q_chars, &t_chars, budget, &mut used, &mut picks, 0)?;
    let extra = (t_tokens.len() - q_tokens.len()).min(20) as i32;
    Some(TIER_TYPO - cost.saturating_sub(1) as i32 * 500 + bonus.min(60) - extra * 2)
}

/// Last-resort subsequence match: every query character in order with gaps allowed, strongly
/// penalized and capped below the typo tier. Word starts and runs soften the penalty a little.
fn subsequence_score(t: &str, q: &str) -> Option<i32> {
    let need: Vec<char> = q.chars().filter(|c| !c.is_whitespace()).collect();
    if need.is_empty() { return None; }
    let hay: Vec<char> = t.chars().collect();
    let (mut at, mut prev, mut score) = (0usize, None::<usize>, 900i32);
    for &want in &need {
        let mut i = at;
        while i < hay.len() && hay[i] != want { i += 1; }
        if i == hay.len() { return None; }
        at = i + 1;
        let boundary = i == 0 || hay[i - 1] == ' ';
        if i == 0 { score += 100; } else if boundary { score += 25; }
        match prev {
            Some(p) if p + 1 == i => score += 30,
            Some(p) => score -= ((i - p - 1).min(10) as i32) * 8,
            None if i > 0 => score -= (i.min(10) as i32) * 6,
            None => {}
        }
        prev = Some(i);
    }
    let hay_len = hay.iter().filter(|c| !c.is_whitespace()).count().max(1);
    score -= (hay_len.saturating_sub(need.len()).min(60) / 2) as i32;
    Some(score.clamp(500, TIER_SUBSEQ_CAP))
}

/// How well `needle` matches `haystack` as a title, higher is better, `None` when it doesn't.
/// Case-, accent- and punctuation-insensitive, and tiered: exact > prefix of the title (or of
/// the title without "The") > every query word matching a title word prefix in any order >
/// substring > bounded typo repair > scattered subsequence. Palette commands, profile names and
/// every movie/show title use this same scorer, so cross-type ordering is one scale.
pub(crate) fn title_score(title: &str, query: &str) -> Option<i32> {
    if query.trim().is_empty() { return Some(0); }
    let t = normalize(title);
    let q = normalize(query);
    if t.is_empty() || q.is_empty() { return None; }
    if t == q { return Some(TIER_EXACT); }
    let core = strip_article(&t);
    if let Some(core) = core && core == q { return Some(TIER_EXACT - 200); }

    // Prefix of the full title, or of the title with its article stripped ("bear" → "The Bear").
    let mut best: Option<i32> = prefix_score(&t, &q, 0);
    if let Some(core) = core {
        if let Some(s) = prefix_score(core, &q, -100) { best = Some(best.map_or(s, |b| b.max(s))); }
    }
    if best.is_some() { return best; }

    let q_tokens: Vec<&str> = q.split(' ').collect();
    let t_tokens: Vec<&str> = t.split(' ').collect();
    if let Some(s) = token_match_score(&q_tokens, &t_tokens) { return Some(s); }
    if let Some(s) = substring_score(&t, &q) { return Some(s); }

    // Typo repair: one edit on a short query, up to two on a longer one; never on 2–3 letters.
    let q_len = q.chars().filter(|c| !c.is_whitespace()).count();
    let budget = if q_len < 4 { 0 } else if q_len < 8 { 1 } else { 2 };
    if budget > 0 {
        let q_chars: Vec<char> = q.chars().collect();
        let t_chars: Vec<char> = t.chars().collect();
        let mut typo: Option<i32> = None;
        let mut consider = |s: i32| typo = Some(typo.map_or(s, |b: i32| b.max(s)));
        if let Some(d) = edit_distance(&q_chars, &t_chars, budget) {
            consider(TIER_TYPO - d.saturating_sub(1) as i32 * 500 - (t_chars.len().saturating_sub(q_chars.len()).min(40) / 8) as i32);
        }
        if let Some(core) = core {
            let core_chars: Vec<char> = core.chars().collect();
            if let Some(d) = edit_distance(&q_chars, &core_chars, budget) {
                consider(TIER_TYPO - d.saturating_sub(1) as i32 * 500 - 40);
            }
        }
        if let Some(s) = token_typo_score(&q_tokens, &t_tokens, budget) { consider(s); }
        if typo.is_some() { return typo; }
    }
    subsequence_score(&t, &q)
}

/// The old name, kept for the palette commands, profiles and Settings search: the same title
/// scorer, so an exact command still beats a fuzzy match and there is only one ranking scale.
pub(crate) fn fuzzy_score(haystack: &str, needle: &str) -> Option<i32> {
    title_score(haystack, needle)
}

fn kind_words(kind: &str) -> &'static str {
    match kind { "Movie" => "movie film", "Series" => "show series tv", _ => "" }
}

fn kind_label(kind: &str) -> &'static str {
    match kind { "Series" => "Show", "Movie" => "Movie", _ => "" }
}

fn start_year(year: &str) -> Option<i32> {
    let digits: String = year.chars().skip_while(|c| !c.is_ascii_digit()).take(4).collect();
    (digits.len() == 4).then(|| digits.parse().ok()).flatten()
}

/// A modest tie-break from what the user already likes/watches and how new the title is.
/// Bounded by `MAX_BOOST` so it can only order equal-quality matches, never cross a score tier.
fn item_boost(it: &Item) -> i32 {
    let mut boost = 0;
    if it.favorite { boost += 50; }
    if it.played { boost += 15; }
    if it.position > 0.0 || it.progress.is_some() { boost += 30; }
    if let Some(y) = start_year(&it.year) {
        let age = (2026 - y).clamp(0, 30);
        boost += (30 - age) / 2;
    }
    boost.min(MAX_BOOST)
}

/// How well a movie or show matches `q`: title (or original title, slightly lower), then year,
/// then kind ("movie", "show") as weak fallbacks. Title tiers sit thousands of points above the
/// fallbacks and above every other type's fuzzy match, so cross-type order stays honest.
fn item_score(it: &Item, q: &str) -> Option<i32> {
    let mut title = title_score(&it.title, q);
    if !it.original.is_empty() {
        if let Some(s) = title_score(&it.original, q) {
            let s = s - 250;
            title = Some(title.map_or(s, |b| b.max(s)));
        }
    }
    let boost = item_boost(it);
    if let Some(s) = title { return Some(s + boost); }
    if !it.year.is_empty() && let Some(s) = title_score(&it.year, q).filter(|s| *s >= TIER_SUBSTRING) {
        return Some(YEAR_TIER + (s / 8).clamp(0, 300) + boost);
    }
    let kinds = kind_words(&it.kind);
    if !kinds.is_empty() && let Some(s) = title_score(kinds, q).filter(|s| *s >= TIER_TOKENS) {
        return Some(KIND_TIER + (s / 8).clamp(0, 300) + boost);
    }
    None
}

/// Where Jellyfin's own search put a hit: earlier hints break ties and add a few points to
/// server answers, always inside the boost budget so a weak server hit cannot climb tiers.
fn server_rank_bonus(rank: usize) -> i32 {
    (SERVER_RANK_MAX - rank.min(SERVER_RANK_MAX as usize) as i32).max(0)
}

/// Fold the server's copy of a local item into it: keep the local entry (already indexed with
/// its poster), but carry over the user data and any missing details the server answered with.
fn merge_item(target: &mut Item, extra: &Item) {
    if target.image.is_none() { target.image = extra.image.clone(); }
    if target.image_hash.is_none() { target.image_hash = extra.image_hash.clone(); }
    if target.backdrop.is_none() { target.backdrop = extra.backdrop.clone(); }
    if target.backdrop_hash.is_none() { target.backdrop_hash = extra.backdrop_hash.clone(); }
    if target.logo.is_none() { target.logo = extra.logo.clone(); }
    if target.original.is_empty() { target.original = extra.original.clone(); }
    if target.year.is_empty() { target.year = extra.year.clone(); }
    if target.sub.is_empty() { target.sub = extra.sub.clone(); }
    target.favorite |= extra.favorite;
    target.played |= extra.played;
    if target.position <= 0.0 { target.position = extra.position; }
    if target.progress.is_none() { target.progress = extra.progress; }
    if !target.can_delete { target.can_delete = extra.can_delete; }
}

/// Best first, then by title and year: the one order both search surfaces use.
fn sort_matches(found: &mut [(i32, Item)]) {
    found.sort_by(|a, b| {
        b.0.cmp(&a.0)
            .then_with(|| a.1.title.to_lowercase().cmp(&b.1.title.to_lowercase()))
            .then_with(|| a.1.year.cmp(&b.1.year))
            .then_with(|| a.1.id.cmp(&b.1.id))
    });
}

/// The local library items a search looks through: the library index, then anything loaded
/// (Home rows, grids, opened items).
fn local_item_refs(s: &State) -> Vec<&Item> {
    let home: Vec<&Item> = match &s.home { Some(Load::Ready(rows)) => rows.iter().flat_map(|r| r.1.iter()).collect(), _ => Vec::new() };
    let grids = s.grids.values().filter_map(|g| match g { Load::Ready(g) => Some(g.items.iter()), _ => None }).flatten();
    s.index.iter().chain(grids).chain(home).collect()
}

/// Fuse local and server matches on one scale: both are scored by `item_score`, duplicates by id
/// are merged (local poster + server user data, best score), and a server-only hit Jellyfin found
/// through an actor or keyword survives low as a suggestion. Sorted best first.
fn rank_items<'a>(q: &str, local: impl IntoIterator<Item = &'a Item>, server: &[Item]) -> Vec<(i32, Item)> {
    let mut server_first: HashMap<&str, (usize, &Item)> = HashMap::new();
    for (rank, h) in server.iter().enumerate() {
        if h.kind != "Movie" && h.kind != "Series" { continue; }
        server_first.entry(h.id.as_str()).or_insert((rank, h));
    }
    let mut seen: HashSet<&str> = HashSet::new();
    let mut found: Vec<(i32, Item)> = Vec::new();
    for it in local {
        if it.kind != "Movie" && it.kind != "Series" { continue; }
        if !seen.insert(it.id.as_str()) { continue; }
        if let Some(&(rank, hit)) = server_first.get(it.id.as_str()) {
            let mut merged = it.clone();
            merge_item(&mut merged, hit);
            let hint = server_rank_bonus(rank);
            let score = item_score(&merged, q).map_or(SERVER_TIER + hint, |s| s + hint);
            found.push((score, merged));
        } else if let Some(score) = item_score(it, q) {
            found.push((score, it.clone()));
        }
    }
    for (rank, h) in server.iter().enumerate() {
        if h.kind != "Movie" && h.kind != "Series" { continue; }
        if seen.contains(h.id.as_str()) { continue; }
        if server_first.get(h.id.as_str()).is_some_and(|(first, _)| *first != rank) { continue; }
        let hint = server_rank_bonus(rank);
        let score = item_score(h, q).map_or(SERVER_TIER + hint, |s| s + hint);
        found.push((score, h.clone()));
    }
    sort_matches(&mut found);
    found
}

/// The downloaded items the offline searches look through: each movie, and one show per series
/// with downloaded episodes (matching how Downloads groups them).
#[cfg(not(any(target_arch = "wasm32", target_os = "ios")))]
fn downloaded_items(s: &State) -> Vec<Item> {
    let mut out: Vec<Item> = Vec::new();
    let mut seen: HashMap<String, usize> = HashMap::new();
    for e in &s.dl.entries {
        if e.kind == "Episode" {
            let id = e.series_id.clone().unwrap_or_else(|| e.id.clone());
            let title = if e.series.is_empty() { e.title.clone() } else { e.series.clone() };
            match seen.get(&id) {
                // One row per show: later episodes' titles join its match text, so searching an
                // episode's name still finds the show it's downloaded from.
                Some(&at) => {
                    let it = &mut out[at];
                    if !it.original.is_empty() { it.original.push(' '); }
                    it.original.push_str(&e.title);
                }
                None => {
                    seen.insert(id.clone(), out.len());
                    out.push(Item { id, kind: "Series".into(), title, sub: String::new(), year: e.year.clone(),
                        image: e.poster.clone(), backdrop: e.backdrop.clone(), logo: e.logo.clone(),
                        original: e.title.clone(), ..Default::default() });
                }
            }
        } else {
            if seen.contains_key(&e.id) { continue; }
            seen.insert(e.id.clone(), out.len());
            out.push(Item { id: e.id.clone(), kind: "Movie".into(), title: e.title.clone(), sub: e.year.clone(),
                year: e.year.clone(), image: e.poster.clone(), backdrop: e.backdrop.clone(), logo: e.logo.clone(),
                ..Default::default() });
        }
    }
    out
}

/// At most this many movie/show rows in "Best matches"; the dropdown scrolls, and deeper hits
/// are almost always the weak fuzzy ones.
const MAX_ITEM_ROWS: usize = 12;
const ITEM_GROUP: &str = "Best matches";

/// Movies and shows as one best-first "Best matches" list, each subtitle naming its type
/// ("2013–2017 · Show"). The top row is therefore the default highlight for Enter.
fn item_result_rows(ranked: Vec<(i32, Item)>) -> Vec<Row> {
    ranked.into_iter().take(MAX_ITEM_ROWS).map(|(score, it)| {
        let what = kind_label(&it.kind);
        let info = if it.year.is_empty() { what.to_string() } else if what.is_empty() { it.year.clone() } else { format!("{} · {what}", it.year) };
        Row {
            key: format!("item/{}", it.id), group: ITEM_GROUP, label: it.title.clone(), info,
            image: it.image.clone(), hash: it.image_hash.clone(), pick: Pick::Item(it), enabled: true, score,
        }
    }).collect()
}

/// The movies and shows matching `q`: local matches at once, the server's answers fused in when
/// they land, deduped by id and reordered on the same score scale. The same rows feed both
/// searches. Offline, only downloaded titles are searched, never the server.
fn item_rows(s: &State, q: &str, hits: &Option<Result<Vec<Item>, String>>) -> Vec<Row> {
    let server: &[Item] = if s.offline { &[] } else { match hits { Some(Ok(v)) => v.as_slice(), _ => &[] } };
    #[cfg(not(any(target_arch = "wasm32", target_os = "ios")))]
    let ranked = if s.offline {
        let downloaded = downloaded_items(s);
        rank_items(q, downloaded.iter(), server)
    } else {
        rank_items(q, local_item_refs(s), server)
    };
    #[cfg(any(target_arch = "wasm32", target_os = "ios"))]
    let ranked = rank_items(q, local_item_refs(s), server);
    item_result_rows(ranked)
}

/// Which row Enter should open first: the highest-scoring enabled row, earliest on a tie. With
/// one flat best-first item list, the best movie or show — not just the first movie — is
/// selected even when commands or profiles sit above it in the palette.
pub(crate) fn default_selection(rows: &[Row]) -> usize {
    let mut best: Option<(usize, i32)> = None;
    for (i, r) in rows.iter().enumerate() {
        if !r.enabled { continue; }
        if best.is_none_or(|(_, score)| r.score > score) { best = Some((i, r.score)); }
    }
    best.map_or(0, |(i, _)| i)
}

/// Commands first when the query names them (all of them when it's empty), then movies and
/// shows from the shared search.
pub fn palette_results(s: &State) -> Vec<Row> {
    let Some(p) = &s.palette else { return vec![] };
    let q = p.search.term().to_lowercase();
    if p.page == PalettePage::Developer { return developer_rows(&q, s.playback_info, s.perf_hud_enabled, crate::watch::diag_enabled(s)); }
    // Over the player the only command is Picture in Picture.
    if s.player_visible() {
        let mut rows = Vec::new();
        if crate::pip::supported() && s.playing.is_some()
            && (q.is_empty() || fuzzy_score("Picture in Picture", &q).is_some())
        {
            rows.push(Row {
                key: "cmd/Picture in Picture".into(), group: "Go to", label: "Picture in Picture".into(),
                info: "Player".into(), image: None, hash: None, pick: Pick::PictureInPicture, enabled: true, score: 0,
            });
        }
        let diag_label = crate::watch::diag_label(s);
        if q.is_empty() || fuzzy_score(diag_label, &q).is_some() || fuzzy_score("Watch Together diagnostics", &q).is_some() {
            rows.push(Row {
                key: "cmd/Watch Together diagnostics".into(), group: "Developer Tools", label: diag_label.into(),
                info: "Player overlay".into(), image: None, hash: None, pick: Pick::WatchDiag, enabled: true, score: 0,
            });
        }
        return rows;
    }
    let mut out: Vec<Row> = Vec::new();
    // Offline, only Downloads is a page (Refresh checks the server, Sign Out still works).
    let mut commands: Vec<(&'static str, Pick)> = Vec::new();
    if !s.offline {
        commands.extend([
            ("Home", Pick::Tab(Tab::Home)),
            ("Movies", Pick::Tab(Tab::Movies)),
            ("Shows", Pick::Tab(Tab::Shows)),
        ]);
    }
    // Downloads are the desktop's; the web build has no page for them to open.
    #[cfg(not(any(target_arch = "wasm32", target_os = "ios")))]
    commands.push(("Downloads", Pick::Tab(Tab::Downloads)));
    commands.extend([
        ("What's New…", Pick::WhatsNew),
        ("Settings…", Pick::Settings),
        ("Developer Tools", Pick::Developer),
    ]);
    // Picture in Picture: offered whenever something is playing.
    if crate::pip::supported() && s.playing.is_some() {
        let label = if s.playing.as_ref().is_some_and(|p| p.pip) {
            "Exit Picture in Picture"
        } else {
            "Picture in Picture"
        };
        commands.push((label, Pick::PictureInPicture));
    }
    if crate::watch_stats::enabled(s) {
        commands.push(("Watch stats", Pick::WatchStats));
    }
    // Dev builds have no updater at all, so they do not even offer the row.
    if !edition::DEV {
        commands.push(("Check for Updates…", Pick::CheckUpdates));
    }
    commands.push(("Sign Out", Pick::SignOut));
    let updates = update::enabled();
    // Commands rank by the same fuzzy score as everything else; empty, they keep their order.
    let mut ranked: Vec<(i32, &'static str, Pick)> = Vec::new();
    for (label, pick) in commands {
        let score = if q.is_empty() { Some(0) } else { fuzzy_score(label, &q) };
        let Some(score) = score else { continue };
        ranked.push((score, label, pick));
    }
    // The Developer Tools page's actions stay reachable from the root by name, with a subtitle
    // naming where they live. They are not part of the empty root list.
    if !q.is_empty() {
        let info_label = playback_info_label(s.playback_info);
        let hud_label = perf_hud_label(s.perf_hud_enabled);
        let wd_label = crate::watch::diag_label(s);
        for (label, pick) in [("Refresh", Pick::Refresh), ("Clear Cache", Pick::ClearCache), (info_label, Pick::PlaybackInfo), (hud_label, Pick::PerfHud), (wd_label, Pick::WatchDiag)] {
            if let Some(score) = fuzzy_score(label, &q) { ranked.push((score, label, pick)); }
        }
    }
    if !q.is_empty() {
        ranked.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(b.1)));
    }
    for (score, label, pick) in ranked {
        let info = match &pick {
            Pick::Tab(_) => "Page".to_owned(),
            Pick::CheckUpdates if updates => s.updates.info(),
            Pick::CheckUpdates => "No update feed".to_owned(),
            Pick::WhatsNew => "Release notes".to_owned(),
            Pick::Settings => "Accounts".to_owned(),
            Pick::WatchStats => "Watch history".to_owned(),
            Pick::Developer => "Refresh, clear cache, overlays".to_owned(),
            Pick::Refresh | Pick::ClearCache | Pick::PlaybackInfo | Pick::PerfHud | Pick::WatchDiag => "Developer Tools".to_owned(),
            Pick::PictureInPicture => "Player".to_owned(),
            _ => "Command".to_owned(),
        };
        // The update row still says what it would do, dimmed, when no feed is configured.
        let enabled = !matches!(pick, Pick::CheckUpdates) || updates;
        out.push(Row { key: format!("cmd/{label}"), group: "Go to", label: label.into(), info, image: None, hash: None, pick, enabled, score });
    }
    // The signed-in profiles: local, so they are listed at once (empty query too) and never wait
    // on the server. The one in use is marked; picking another is the account menu's switch.
    let me = s.session.as_ref().map(|x| x.user_id.as_str());
    // Stored order (the one dragged on "Who's watching?") decides ties and the empty query.
    let mut found: Vec<(i32, usize, &profiles::Profile)> = s.profiles.list().iter().enumerate()
        .filter_map(|(at, p)| Some((if q.is_empty() { 0 } else { fuzzy_score(&p.name, &q)? }, at, p)))
        .collect();
    if q.is_empty() {
        found.sort_by_key(|(_, at, _)| *at);
    } else {
        found.sort_by(|a, b| b.0.cmp(&a.0)
            .then_with(|| a.2.name.to_lowercase().cmp(&b.2.name.to_lowercase()))
            .then_with(|| a.1.cmp(&b.1)));
    }
    for (score, _, p) in found {
        let current = me == Some(p.user_id.as_str()) || (me.is_none() && s.profiles.active() == Some(p.user_id.as_str()));
        out.push(Row {
            key: format!("profile/{}", p.user_id), group: "Profiles", label: p.name.clone(),
            info: if current { "Current profile" } else { "Profile" }.into(),
            image: None, hash: None, pick: Pick::Profile(p.user_id.clone()), enabled: true, score,
        });
    }
    if q.chars().count() < MIN_QUERY { return out; }
    out.extend(item_rows(s, &q, &p.search.hits));
    out
}

/// The playback info toggle's row label, reflecting the current state.
fn playback_info_label(on: bool) -> &'static str {
    if on { "Hide playback info" } else { "Show playback info" }
}

/// The performance HUD toggle's row label, reflecting the current state.
fn perf_hud_label(on: bool) -> &'static str {
    if on { "Hide performance HUD" } else { "Show performance HUD" }
}

/// The Developer Tools page's rows: Refresh, Clear Cache and the overlay toggles, filtered
/// by the query while the palette sits on that page.
fn developer_rows(q: &str, info_on: bool, perf_hud_on: bool, watch_diag: bool) -> Vec<Row> {
    let watch_label = if watch_diag { "Hide Watch Together diagnostics" } else { "Show Watch Together diagnostics" };
    let rows = [
        ("Refresh", "Refetch this page", "dev/refresh", Pick::Refresh),
        ("Clear Cache", "Image and API caches", "dev/clear-cache", Pick::ClearCache),
        (playback_info_label(info_on), "Player stats overlay", "dev/playback-info", Pick::PlaybackInfo),
        (perf_hud_label(perf_hud_on), "FPS, frame graph, drops", "dev/perf-hud", Pick::PerfHud),
        (watch_label, "Watch Together overlay", "dev/watch-diag", Pick::WatchDiag),
    ];
    rows.into_iter()
        .filter_map(|(label, info, key, pick)| {
            let score = if q.is_empty() { 0 } else { fuzzy_score(label, q)? };
            Some(Row {
                key: key.into(), group: "Developer Tools", label: label.into(), info: info.into(),
                image: None, hash: None, pick, enabled: true, score,
            })
        })
        .collect()
}

/// The titlebar popover's rows: movies and shows only, from the shared search.
pub fn nav_results(s: &State) -> Vec<Row> {
    let q = s.nav_search.search.term().to_lowercase();
    if q.chars().count() < MIN_QUERY { return Vec::new(); }
    item_rows(s, &q, &s.nav_search.search.hits)
}

pub fn palette_move(s: &mut State, by: i32) {
    let n = palette_results(s).len();
    if let Some(p) = s.palette.as_mut() && n > 0 {
        p.sel = (p.sel as i32 + by).rem_euclid(n as i32) as usize;
    }
}

pub fn palette_hover(s: &mut State, i: usize) {
    if let Some(p) = s.palette.as_mut() { p.sel = i; }
}

pub fn nav_move(s: &mut State, by: i32) {
    let n = nav_results(s).len();
    if n > 0 {
        s.nav_search.sel = (s.nav_search.sel as i32 + by).rem_euclid(n as i32) as usize;
    }
}

pub fn nav_hover(s: &mut State, i: usize) {
    s.nav_search.sel = i;
}

/// Closes whichever search is open and runs a picked row.
fn choose(s: &mut State, pick: Pick, tx: &mut rune::Tx) {
    // A check keeps the palette open, so its row can show Checking…, then the answer.
    if matches!(pick, Pick::CheckUpdates) {
        #[cfg(not(any(target_arch = "wasm32", target_os = "ios")))]
        match s.updates.state {
            update::Check::Ready(_) => update::install(s, tx),
            _ => update::check(s, tx),
        }
        #[cfg(any(target_arch = "wasm32", target_os = "ios"))]
        update::check(s, tx);
        return;
    }
    // Developer Tools opens its own page in the palette; it does not close it.
    if matches!(pick, Pick::Developer) {
        palette_push_dev(s, tx);
        return;
    }
    s.palette = None;
    s.nav_search.open = false;
    s.nav_search.search.cancel(&mut s.search);
    match pick {
        Pick::Tab(t) => open_tab(s, t),
        Pick::Item(it) => open_item(s, &it, Some(tx)),
        Pick::Refresh => refresh(s),
        Pick::ClearCache => clear_caches(s),
        Pick::PlaybackInfo => toggle_playback_info(s),
        Pick::PerfHud => toggle_perf_hud(s, tx),
        Pick::WatchDiag => crate::watch::toggle_diag(s),
        Pick::SignOut => sign_out(s),
        // The same path the account menu takes, so the palette closes over a normal switch.
        Pick::Profile(id) => profiles::switch(s, &id, Some(tx)),
        Pick::WhatsNew => changelog::open(s),
        Pick::Settings => settings::open_on(s, settings::Section::Accounts, Some(tx)),
        Pick::WatchStats => settings::open_on(s, settings::Section::WatchStats, Some(tx)),
        Pick::PictureInPicture => crate::pip::toggle(s, tx),
        Pick::Developer | Pick::CheckUpdates => {}
    }
}

/// Flips the performance HUD for this session; on resets its run/counter and enables Rune's
/// gated frame observation, off disables the gate and cancels any idle wake.
fn toggle_perf_hud(s: &mut State, tx: &mut rune::Tx) {
    s.perf_hud_enabled = !s.perf_hud_enabled;
    if s.perf_hud_enabled {
        s.perf_hud.enable();
    } else {
        s.perf_hud.disable(tx);
    }
}

/// Flips the playback info overlay for this session. Turning it on refreshes the sample and the
/// live session as soon as the player ticks; turning it off stops all info polling.
fn toggle_playback_info(s: &mut State) {
    s.playback_info = !s.playback_info;
    if let Some(p) = s.playing.as_mut() {
        if s.playback_info {
            p.info.polled = None;
            p.transcode_state.info_polled = None;
        } else {
            p.transcode_state.info_wanted = false;
        }
    }
}

pub fn palette_pick(s: &mut State, index: usize, tx: &mut rune::Tx) {
    let Some(row) = palette_results(s).into_iter().nth(index) else { return };
    if !row.enabled { return; }
    choose(s, row.pick, tx);
}

pub fn nav_pick(s: &mut State, index: usize, tx: &mut rune::Tx) {
    let Some(pick) = nav_results(s).into_iter().nth(index).map(|r| r.pick) else { return };
    choose(s, pick, tx);
}

/// Whether one of the titlebar search's two fields holds the keyboard.
fn nav_focused(tx: &rune::Tx) -> bool {
    tx.focused() == Some(NAV_INPUT) || tx.focused() == Some(NAV_POPOVER_INPUT)
}

/// Which screen-level back action owns a key press, if any. The player covers the screen
/// beneath it: while it is open, Escape and ⌘[ belong to the player (closing its own menu, queue
/// or chapters first, then leaving playback), never to the hidden page underneath.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ScreenBack { Settings, Detail }

fn screen_back(
    playing: bool,
    screen: Screen,
    detail: bool,
    menu: bool,
    palette: bool,
    nav_search: bool,
    key: &rune::Key,
) -> Option<ScreenBack> {
    if playing { return None; }
    if screen == Screen::Settings && !menu
        && matches!(key, rune::Key::Escape | rune::Key::Command('[')) {
        return Some(ScreenBack::Settings);
    }
    if screen == Screen::Main && detail && !menu && !palette && !nav_search
        && *key == rune::Key::Escape {
        return Some(ScreenBack::Detail);
    }
    None
}

/// App keys: ⌘K (palette), ⌘F (titlebar search), ⌘1–4 (pages), then the player's. Plain keys
/// belong to a focused text field, so typing never reaches the app's shortcuts.
fn on_key(s: &mut State, ev: &rune::KeyEvent, tx: &mut rune::Tx) -> bool {
    // The "What's new" sheet is modal: its Continue button and Escape handle the keys, and no app
    // shortcut (⌘K, a page jump) should reach the page under it.
    if s.whats_new.is_some() && !tx.text_focused() { return false; }
    // The third-party notices dialog is modal too; its surface owns Escape and the backdrop.
    if s.settings.notices && !tx.text_focused() { return false; }
    #[cfg(not(target_os = "ios"))]
    if s.watch.open && crate::watch::on_key(s, ev, tx) { return true; }
    match ev.key {
        rune::Key::Command('k') => { toggle_palette(s, tx); return true; }
        // ⌘R refreshes the browsing page (macOS only; the browser owns Cmd/Ctrl-R on the web,
        // and the player owns the plain R key while it covers the page).
        rune::Key::Command('r') if cfg!(target_os = "macos") && s.screen == Screen::Main
            && s.session.is_some() && !s.player_visible()
            && s.whats_new.is_none() && !s.settings.notices => {
            refresh(s);
            return true;
        }
        // ⌘, opens Settings from anywhere in the signed-in app.
        rune::Key::Command(',') if s.session.is_some() && !s.player_visible() && s.whats_new.is_none() => {
            settings::open(s, Some(tx));
            return true;
        }
        // ⌘F focuses the titlebar search; a dialog's text field keeps its own keys.
        rune::Key::Command('f') if !tx.text_focused() || nav_focused(tx) => {
            focus_nav_search(s, tx, true);
            return true;
        }
        _ => {}
    }
    // ⌘A selects every item in the current list while selecting (or outside a text field). In
    // Select mode it still wins over a focused search field so a touch/keyboard selection can
    // grow to all results.
    if matches!(ev.key, rune::Key::Command('a'))
        && s.screen == Screen::Main && !s.player_visible()
        && !s.selection.dialogs_open() && s.menu.is_none()
        && (!tx.text_focused() || s.selection.mode)
        && selection::select_all_current(s, tx)
    {
        return true;
    }
    if tx.text_focused() { return false; }
    // Tab in the player wakes the auto-hidden controls before focus navigation runs, so the
    // keyboard can always reach them while playing.
    if s.player_visible() && matches!(ev.key, rune::Key::Tab) {
        playback::poke(s);
        tx.animated();
    }
    // Escape clears an active selection first; a detail page/menu/palette/search owns its own
    // Escape, and a dialog's surface closes itself.
    if matches!(ev.key, rune::Key::Escape)
        && s.screen == Screen::Main && !s.player_visible()
        && s.selection.active() && !s.selection.dialogs_open()
        && s.menu.is_none() && s.palette.is_none() && !s.nav_search.open
    {
        selection::clear(s);
        tx.animated();
        return true;
    }
    match screen_back(s.player_visible(), s.screen, s.has_overlay(), s.menu.is_some(),
        s.palette.is_some(), s.nav_search.open, &ev.key)
    {
        // Settings' Back: Escape and ⌘[ leave it, exactly as they leave a detail page. A focused
        // field keeps its own Escape (the search, a card's rename), and an open card menu closes
        // first.
        Some(ScreenBack::Settings) => {
            settings::close(s);
            tx.animated();
            let ring = tx.focus_visible();
            tx.focus_when_shown("titlebar/account", ring);
            return true;
        }
        // Escape leaves a detail page, as the titlebar's Back does (Settings owns it above, and
        // dialogs, menus and the search popover claim it before this).
        Some(ScreenBack::Detail) => {
            close_detail(s);
            tx.animated();
            return true;
        }
        None => {}
    }
    match ev.key {
        // ⌘[ goes back: out of the player, else off the detail page.
        rune::Key::Command('[') if s.player_visible() => { playback::stop(s, Some(tx)); return true; }
        rune::Key::Command('[') if s.has_overlay() => { close_detail(s); return true; }
        rune::Key::Command(c @ '1'..='4') if s.screen == Screen::Main && !s.player_visible() => {
            // The page shortcuts, in the nav's order. The web build has no Downloads page, so
            // its ⌘4 has nothing to open and falls through.
            if let Some(tab) = TAB_SHORTCUTS.get((c as u8 - b'1') as usize) { open_tab(s, *tab); return true; }
        }
        _ => {}
    }
    playback::on_key(s, ev, tx)
}

// ── Headless scenes: sign in to the test server inline so `--snap` shows real data ────

fn watch_scene_player(s: &mut State) {
    scene_session(s);
    s.sync = false;
    playback::play(s, "m1".into(), "Arrival".into(), "2016".into(), 42.0);
    // Keep the player chrome up for the screenshot (no pointer moves in headless capture).
    if let Some(p) = s.playing.as_mut() { p.keyboard_focus = true; }
}

fn scene_session(s: &mut State) {
    s.sync = true;
    let server = api::env_var("SPLICE_TEST_SERVER")
        .unwrap_or_else(|| "http://127.0.0.1:18097".into());
    s.server_in = TextEdit::new(&server);
    connect(s);
    s.user_in = TextEdit::new("leo");
    s.pass_in = TextEdit::new("pw");
    sign_in(s);
}

/// Headless HUD scenes: a seeded 120 Hz run with one 16.7 ms frame, one 25 ms frame and one
/// 50 ms frame (three dropped frames, the last clipped at the 4x budget cap with a top tick) on Home.
fn perf_hud_scene(s: &mut State, idle: bool) {
    scene_session(s);
    s.perf_hud_enabled = true;
    let period = 1000.0 / 120.0;
    let mut intervals = Vec::with_capacity(336);
    for i in 0..336 {
        intervals.push(match i {
            71 => 16.7,
            160 => 25.0,
            230 => 50.0,
            _ => period,
        });
    }
    s.perf_hud.seed_scene(120.0, &intervals, idle);
}

fn run_app() {
    crate::paths::init();
    // A verified update staged in an earlier session is applied before any window is created.
    #[cfg(not(any(target_arch = "wasm32", target_os = "ios")))]
    update::apply_staged_on_launch();
    // The iOS edition has its own native shell (bottom tabs, pushed detail pages, sheets) and a
    // plain `App` without a titlebar or traffic lights. The desktop spec stays untouched.
    #[cfg(target_os = "ios")]
    ios::run();
    #[cfg(not(target_os = "ios"))]
    run_desktop();
}

#[cfg(not(target_os = "ios"))]
fn run_desktop() {
    let spec = AppSpec::<State> {
        min_size: Some((520.0, 400.0)),
        on_key: Some(on_key),
        poll: Some(poll),
        setup: Some(|s, waker| {
            s.waker = Some(waker.clone());
            s.search.set_waker(waker.clone());
            s.filters.set_waker(waker.clone());
            s.init_image_cache(waker);
            // The About page's icon: decoded once, at the size it shows at. A headless run waits
            // for it so a snapshot never catches the placeholder.
            let icon = s.image_cache(None).load_scaled(include_bytes!("../macos/AppIcon-1024.png").as_slice(), 92.0, scale());
            #[cfg(not(target_arch = "wasm32"))]
            let _ = icon.wait();
            s.app_icon = Some(icon);            s.start_image_pool();
            #[cfg(not(target_arch = "wasm32"))]
            if let Some(h) = s.handle.clone() { downloads::start_probe(h); }
            #[cfg(not(target_arch = "wasm32"))]
            std::thread::spawn(cache::trim_images);
        }),
        scenes: &[
            ("server", |s| { s.sync = true; s.session = None; s.screen = Screen::Server; }),
            ("bad-server", |s| {
                s.sync = true;
                s.session = None;
                s.screen = Screen::Server;
                s.server_in = TextEdit::new("http://127.0.0.1:1");
                connect(s);
            }),
            ("bad-password", |s| {
                s.sync = true;
                s.session = None;
                s.server_in = TextEdit::new("http://127.0.0.1:18097");
                connect(s);
                s.user_in = TextEdit::new("leo");
                s.pass_in = TextEdit::new("nope");
                sign_in(s);
            }),
            ("home", |s| scene_session(s)),
            // Profiles: leo and sam signed in (sam added from the popover), back on leo, popover open.
            ("account", |s| {
                scene_session(s);
                profiles::add(s, None);
                s.user_in = TextEdit::new("sam");
                s.pass_in = TextEdit::new("pw");
                sign_in(s);
                let leo = s.profiles.list().iter().find(|p| p.name == "leo").map(|p| p.user_id.clone());
                if let Some(id) = leo { profiles::switch(s, &id, None); }
                s.account = Some(profiles::Menu { lit: Some(0) });
                eprintln!("splice: {}", profiles::describe(s));
            }),
            // From the profiles the last scene saved: switching shows the other user's cached
            // Home at once (the network answer is dropped here, so only the cache shows).
            ("switch", |s| {
                s.sync = false;
                let other = s.profiles.list().iter()
                    .find(|p| s.profiles.active() != Some(p.user_id.as_str())).map(|p| p.user_id.clone());
                eprintln!("splice: before {}", profiles::describe(s));
                if let Some(id) = other { profiles::switch(s, &id, None); }
                eprintln!("splice: after {}", profiles::describe(s));
            }),
            ("who", |s| { s.sync = true; s.screen = Screen::Profiles; }),
            // The server picker open. "Manage servers…" now opens Settings > Accounts.
            ("server-menu", |s| {
                s.sync = true;
                s.screen = Screen::Profiles;
                servers::refresh_reach(s);
                s.servers.menu = Some(servers::Menu { lit: Some(0) });
            }),
            // What a launch shows before any network: the saved session's cached Home.
            ("cached", |s| { s.sync = true; if s.session.is_some() { s.home = s.cached::<Rows>("home").map(Load::Ready); } }),
            ("palette", |s| {
                scene_session(s);
                s.palette = Some(Palette { search: Search::new(), sel: 0, page: PalettePage::Root });
            }),
            ("palette-dev", |s| {
                scene_session(s);
                s.palette = Some(Palette { search: Search::new(), sel: 0, page: PalettePage::Developer });
            }),
            ("perf-hud", |s| perf_hud_scene(s, false)),
            ("perf-hud-idle", |s| perf_hud_scene(s, true)),
            ("perf-hud-palette", |s| {
                perf_hud_scene(s, false);
                s.palette = Some(Palette { search: Search::new(), sel: 0, page: PalettePage::Developer });
            }),
            ("movies", |s| { scene_session(s); open_tab(s, Tab::Movies); }),
            // Multi-selection screenshots: a grid with one watched title selected and a single-card
            // menu on an unselected title; a bulk selection menu; a single card's context menu;
            // delete confirm; edit metadata.
            ("selection-grid", |s| {
                scene_session(s);
                open_tab(s, Tab::Movies);
                // Aftersun is the first sorted title in the dev fixture and is marked watched, so
                // it shows the selected ring, watched badge, and selected text treatment together.
                let _ = selection::seed_grid_selection(s, 1);
                // Right-clicking Decision to Leave opens its single menu at the pointer on that
                // card without changing the selection on Aftersun. At the 1100x760 screenshot size
                // it is the fifth card in the first row (centre ~814, 301).
                let _ = selection::open_card_headless(s, 4, rune::Vec2::new(814.0, 301.0));
            }),
            ("selection-menu", |s| {
                scene_session(s);
                open_tab(s, Tab::Movies);
                crate::labs::set(s, crate::labs::Lab::ServerAdmin, true);
                s.admin.is_admin = Some(true);
                for g in s.grids.values_mut() { if let Load::Ready(g) = g { for it in &mut g.items { it.can_delete = true; } } }
                let _ = selection::seed_grid_selection(s, 4);
                selection::open_headless(s, rune::Vec2::new(350.0, 220.0));
            }),
            ("selection-card-menu", |s| {
                scene_session(s);
                open_tab(s, Tab::Movies);
                crate::labs::set(s, crate::labs::Lab::ServerAdmin, true);
                s.admin.is_admin = Some(true);
                for g in s.grids.values_mut() { if let Load::Ready(g) = g { for it in &mut g.items { it.can_delete = true; } } }
                let _ = selection::seed_grid_selection(s, 4);
                // The pointer is on Decision to Leave (the fifth first-row card, centre ~814, 301
                // at the 1100x760 screenshot size), so the menu anchors to its unselected card.
                let _ = selection::open_card_headless(s, 4, rune::Vec2::new(814.0, 301.0));
            }),
            ("selection-delete", |s| {
                scene_session(s);
                open_tab(s, Tab::Movies);
                s.admin.is_admin = Some(true);
                let _ = selection::seed_grid_selection(s, 3);
                let targets = selection::targets(s);
                if !targets.is_empty() { s.selection.dialogs.delete = Some(selection::DeleteConfirm { targets }); }
            }),
            ("selection-edit", |s| {
                scene_session(s);
                open_tab(s, Tab::Movies);
                crate::labs::set(s, crate::labs::Lab::ServerAdmin, true);
                s.admin.is_admin = Some(true);
                let _ = selection::seed_grid_selection(s, 1);
                let _ = selection::open_edit_headless(s);
            }),
            ("selection-search", |s| {
                scene_session(s);
                let items = s.session.clone().and_then(|ss| api::search(&ss, "the").ok()).unwrap_or_default();
                let mut search = Search::new();
                search.query = TextEdit::new("the");
                search.hits_term = "the".into();
                search.hits = Some(Ok(items));
                s.palette = Some(Palette { search, sel: 0, page: PalettePage::Root });
                let ids: Vec<String> = palette_results(s).into_iter()
                    .filter_map(|r| if let Pick::Item(it) = r.pick { Some(it.id) } else { None })
                    .take(2).collect();
                if !ids.is_empty() {
                    s.selection.scope = selection::SEARCH_SCOPE.into();
                    s.selection.mode = true;
                    s.selection.anchor = ids.first().cloned();
                    s.selection.ids = ids;
                }
            }),
            // The Movies grid loaded synchronously, then left on the normal async path so a
            // realtime script can exercise filter queries, debounce and the grid animation.
            ("movies-async", |s| { scene_session(s); open_tab(s, Tab::Movies); s.sync = false; }),
            // Movies loaded on the normal async path from the start: the library, paging and every
            // poster request come from background tasks and visibility watchers, not the inline
            // headless preloader. Used to catch memoized cards whose image watchers were pruned.
            ("movies-live", |s| { scene_session(s); s.sync = false; open_tab(s, Tab::Movies); }),
            ("shows", |s| { scene_session(s); open_tab(s, Tab::Shows); }),
            ("detail-movie", |s| {
                scene_session(s);
                open_tab(s, Tab::Movies);
                let f9 = match s.grids.values().next() { Some(Load::Ready(g)) => g.items.iter().find(|i| i.title == "F9").cloned(), _ => None };
                if let Some(it) = f9 { open_item(s, &it, None); }
            }),
            // A movie/show with cast, for the clickable Cast & Crew row.
            ("detail-cast", |s| {
                scene_session(s);
                open_tab(s, Tab::Movies);
                let found = match s.grids.values().next() { Some(Load::Ready(g)) => g.items.iter().find(|i| i.title == "Arrival").cloned(), _ => None };
                if let Some(it) = found { open_item(s, &it, None); }
            }),
            ("detail-show-cast", |s| {
                scene_session(s);
                open_tab(s, Tab::Shows);
                let it = Item { id: "s1".into(), kind: "Series".into(), title: "Severance".into(), ..Default::default() };
                open_item(s, &it, None);
            }),
            // People, studios and genres (dev fixture PEOPLE + Studios/Genres metadata).
            ("person", |s| {
                scene_session(s);
                let p = api::Person { id: "p3".into(), name: "Sofia Vergara".into(), ..Default::default() };
                hubs::open_person(s, &p, None, None);
            }),
            ("person-deceased", |s| {
                scene_session(s);
                let p = api::Person { id: "p4".into(), name: "Chadwick Boseman".into(), ..Default::default() };
                hubs::open_person(s, &p, None, None);
            }),
            ("studio", |s| {
                scene_session(s);
                hubs::open_hub(s, api::HubKind::Studio, "Netflix".into(), None);
            }),
            ("genre", |s| {
                scene_session(s);
                hubs::open_hub(s, api::HubKind::Genre, "Drama".into(), None);
            }),
            // A movie's page, for its action row and "…" menu (the dev fixture has no F9).
            ("detail-more", |s| {
                scene_session(s);
                open_tab(s, Tab::Movies);
                let movie = match s.grids.values().next() {
                    Some(Load::Ready(g)) => g.items.iter().find(|i| i.kind == "Movie").cloned(),
                    _ => None,
                };
                if let Some(it) = movie { open_item(s, &it, None); }
            }),
            // The same page opened from its card with the item fetch async (run with --realtime):
            // the action row from the first frame while the server's details are still arriving.
            ("detail-more-async", |s| {
                scene_session(s);
                open_tab(s, Tab::Movies);
                let movie = match s.grids.values().next() {
                    Some(Load::Ready(g)) => g.items.iter().find(|i| i.kind == "Movie").cloned(),
                    _ => None,
                };
                s.sync = false;
                if let Some(it) = movie { open_item(s, &it, None); }
            }),
            // The series of the first Next Up episode, loading for real (run with --realtime).
            ("detail-async", |s| {
                scene_session(s);
                s.sync = false;
                let ep = match &s.home { Some(Load::Ready(rows)) => rows.iter().flat_map(|r| r.1.iter()).find(|i| i.kind == "Episode").cloned(), _ => None };
                if let Some(it) = ep { open_item(s, &it, None); }
            }),
            // SPLICE_TEST_ITEM's series with its first season loaded (pick another from a script).
            ("detail-season-switch", |s| {
                scene_session(s);
                let id = api::env_var("SPLICE_TEST_ITEM").unwrap_or_default();
                let it = Item { id, kind: "Series".into(), title: "Test".into(), ..Default::default() };
                open_item(s, &it, None);
                s.sync = false;
            }),
            // A series with many seasons, built in memory (no server) so the season picker's
            // fit-and-scroll layout can be seen with a middle season picked.
            ("detail-seasons", |s| {
                s.sync = true;
                s.screen = Screen::Main;
                s.tab = Tab::Shows;
                let id = "doctor-who";
                let seasons: Vec<Season> = std::iter::once("Specials".to_string())
                    .chain((10..=20).map(|n| format!("Season {n}")))
                    .enumerate().map(|(i, name)| Season { id: format!("dw/{i}"), name }).collect();
                let picked = 6; // Season 15
                let season = seasons[picked].id.clone();
                let titles = ["The Christmas Invasion", "New Earth", "Tooth and Claw"];
                let episodes = titles.into_iter().enumerate().map(|(i, title)| Episode {
                    id: format!("{season}/{}", i + 1), number: Some(i as u64 + 1), title: title.into(),
                    runtime: Some("45 min".into()), overview: "A sample episode.".into(), still: None,
                    played: false, progress: None, resume: 0.0, season: Some(15),
                    favorite: false, can_delete: false, still_hash: None,
                }).collect();
                let info = Info {
                    id: id.into(), kind: "Series".into(), title: "Doctor Who".into(), year: "2005–2022".into(),
                    genres: vec!["Adventure".into(), "Science Fiction".into()],
                    overview: "The Doctor travels through time and space in the TARDIS.".into(), ..Default::default()
                };
                let mut episodes_by_season = HashMap::new();
                episodes_by_season.insert(season.clone(), Load::Ready(episodes));
                s.overlays.push(Overlay::Item(Box::new(Detail {
                    id: id.into(), info: Load::Ready(info), partial: false,
                    seasons: Some(Load::Ready(seasons)), season: Some(season), prev_season: None,
                    overview_open: false, season_dir: 1.0, season_scroll_animate: false, season_scroll_w: None, want_season: None,
                    episodes: episodes_by_season, similar: Load::Ready(Vec::new()), from: None,
                })));
            }),
            ("detail-episode", |s| {
                scene_session(s);
                let ep = match &s.home { Some(Load::Ready(rows)) => rows[1].1.first().cloned(), _ => None };
                if let Some(it) = ep { open_item(s, &it, None); }
            }),
            // Plays the first Continue Watching item: run with --realtime and SPLICE_TEST_SILENT=1.
            ("play", |s| {
                scene_session(s);
                s.sync = false;
                // SPLICE_TEST_INFO turns on the Developer Tools playback info overlay.
                if api::env_os("SPLICE_TEST_INFO").is_some() { s.playback_info = true; }
                // SPLICE_TEST_ITEM / SPLICE_TEST_START pick the item and start point.
                let first = match &s.home { Some(Load::Ready(rows)) => rows.iter().find_map(|r| r.1.first().cloned()), _ => None };
                let id = api::env_var("SPLICE_TEST_ITEM").or(first.map(|i| i.id));
                let start = api::env_var("SPLICE_TEST_START").and_then(|v| v.parse().ok()).unwrap_or(0.0);
                #[cfg(not(target_arch = "wasm32"))]
                let sub = api::env_var("SPLICE_TEST_SUB").and_then(|v| v.parse::<i64>().ok());
                #[cfg(target_arch = "wasm32")]
                let sub: Option<i64> = None;
                if let Some(id) = id {
                    match sub {
                        Some(sub) => {
                            #[cfg(not(target_arch = "wasm32"))]
                            playback::play_sub(s, id, "Test".into(), String::new(), start, sub);
                        }
                        None => playback::play(s, id, "Test".into(), String::new(), start),
                    }
                }
                // SPLICE_TEST_SWITCH_SUB: change to that mpv track id two seconds in, as the menu does.
                #[cfg(not(target_arch = "wasm32"))]
                if let (Some(track), Some(h)) = (api::env_var("SPLICE_TEST_SWITCH_SUB"), s.handle.clone()) {
                    crate::task::spawn("test-switch-sub", move || {
                        rune::task::sleep(Duration::from_secs(2));
                        h.update(move |s, _| { playback::set_track(s, "sid", &track); playback::poke(s); });
                    });
                }
            }),
            // Watch Together headless scenes: the player toolbar button (idle/in group), the
            // anchored popover (join list/empty/in-group), the status pill in each human state,
            // and the opt-in diagnostics overlay.
            ("watch-toolbar-idle", |s| {
                watch_scene_player(s);
                crate::watch::seed_scene(s, false, Some(crate::watch::make_status(false, &[], Default::default(), crate::watch::demo_groups(), false, false)), false);
            }),
            ("watch-toolbar-group", |s| {
                watch_scene_player(s);
                let label = crate::watch::UiLabel { kind: crate::watch::UiLabelKind::WatchingTogether, text: "Watching with Alex".into() };
                crate::watch::seed_scene(s, false, Some(crate::watch::make_status(true, &["leo", "Alex"], label, vec![], false, false)), false);
            }),
            ("watch-popover-groups", |s| {
                watch_scene_player(s);
                let mut st = crate::watch::make_status(false, &[], Default::default(), crate::watch::demo_groups(), false, false);
                st.groups_loaded = true;
                st.groups_loading = true;
                st.groups_spinner = false;
                crate::watch::seed_scene(s, true, Some(st), false);
            }),
            ("watch-popover-after-leave", |s| {
                watch_scene_player(s);
                let mut st = crate::watch::make_status(false, &[], Default::default(), vec![], false, false);
                st.groups_loaded = true;
                crate::watch::seed_scene(s, true, Some(st), false);
            }),
            ("speed-toast", |s| {
                watch_scene_player(s);
                let label = crate::watch::UiLabel { kind: crate::watch::UiLabelKind::WatchingTogether, text: "Watching with Alex".into() };
                crate::watch::seed_scene(s, false, Some(crate::watch::make_status(true, &["leo", "Alex"], label, vec![], false, false)), false);
                if let Some(p) = s.playing.as_mut() {
                    p.speed_notice = Some(crate::player_state::Notice { value: 2.0, shown: Instant::now() + Duration::from_secs(600) });
                }
            }),
            ("toast-paused", |s| {
                watch_scene_player(s);
                let label = crate::watch::UiLabel { kind: crate::watch::UiLabelKind::WatchingTogether, text: "Watching with Alex".into() };
                crate::watch::seed_scene(s, false, Some(crate::watch::make_status(true, &["leo", "Alex"], label, vec![], false, false)), false);
                crate::watch::seed_toast(s, "Alex paused", false);
            }),
            ("toast-buffering", |s| {
                watch_scene_player(s);
                let label = crate::watch::UiLabel { kind: crate::watch::UiLabelKind::WatchingTogether, text: "Watching with Alex".into() };
                crate::watch::seed_scene(s, false, Some(crate::watch::make_status(true, &["leo", "Alex"], label, vec![], false, false)), false);
                crate::watch::seed_toast(s, "Alex is buffering…", true);
            }),
            ("watch-popover-empty", |s| {
                watch_scene_player(s);
                crate::watch::seed_scene(s, true, Some(crate::watch::make_status(false, &[], Default::default(), vec![], false, false)), false);
            }),
            ("watch-popover-group", |s| {
                watch_scene_player(s);
                let label = crate::watch::UiLabel { kind: crate::watch::UiLabelKind::WatchingTogether, text: "Watching with Alex".into() };
                crate::watch::seed_scene(s, true, Some(crate::watch::make_status(true, &["leo", "Alex"], label, vec![], false, false)), false);
            }),
            ("watch-popover-group4", |s| {
                watch_scene_player(s);
                let label = crate::watch::UiLabel { kind: crate::watch::UiLabelKind::WatchingTogether, text: "4 watching".into() };
                let mut st = crate::watch::make_status(true, &["leo", "Alex", "Sam", "Priya"], label, vec![], false, false);
                if let Some(p) = st.peers.get_mut(1) { p.paused = true; }
                crate::watch::seed_scene(s, true, Some(st), false);
            }),
            ("watch-pill-watching", |s| {
                watch_scene_player(s);
                let label = crate::watch::UiLabel { kind: crate::watch::UiLabelKind::WatchingTogether, text: "Watching with Alex".into() };
                crate::watch::seed_scene(s, false, Some(crate::watch::make_status(true, &["leo", "Alex"], label, vec![], false, false)), false);
            }),
            ("watch-pill-catching", |s| {
                watch_scene_player(s);
                let label = crate::watch::UiLabel { kind: crate::watch::UiLabelKind::CatchingUp, text: "Catching up…".into() };
                crate::watch::seed_scene(s, false, Some(crate::watch::make_status(true, &["leo", "Alex"], label, vec![], false, false)), false);
            }),
            ("watch-pill-waiting", |s| {
                watch_scene_player(s);
                let label = crate::watch::UiLabel { kind: crate::watch::UiLabelKind::WaitingFor, text: "Waiting for Alex…".into() };
                crate::watch::seed_scene(s, false, Some(crate::watch::make_status(true, &["leo", "Alex"], label, vec![], false, false)), false);
            }),
            ("watch-pill-reconnecting", |s| {
                watch_scene_player(s);
                let label = crate::watch::UiLabel { kind: crate::watch::UiLabelKind::Reconnecting, text: "Reconnecting…".into() };
                crate::watch::seed_scene(s, false, Some(crate::watch::make_status(true, &["leo", "Alex"], label, vec![], false, false)), false);
            }),
            ("watch-diagnostics", |s| {
                watch_scene_player(s);
                let label = crate::watch::UiLabel { kind: crate::watch::UiLabelKind::WatchingTogether, text: "Watching with Alex".into() };
                crate::watch::seed_scene(s, false, Some(crate::watch::make_status(true, &["leo", "Alex"], label, vec![], false, false)), true);
            }),
            // The Labs subtitle-search sub-panel over the player's Settings › Subtitles menu, with
            // sample provider results (run with SPLICE_LABS=all).
            ("player-subtitle-search", |s| {
                scene_session(s);
                s.sync = false;
                playback::play(s, "m13".into(), "Subtitle Test".into(), "2024".into(), 0.0);
                crate::player_view::open_subtitle_search_scene(s);
            }),
            // Downloads SPLICE_TEST_ITEM (a movie or an episode): run with --realtime and SPLICE_DEBUG=1.
            #[cfg(not(target_arch = "wasm32"))]
            ("download", |s| {
                scene_session(s);
                s.sync = false;
                let id = api::env_var("SPLICE_TEST_ITEM").unwrap_or_default();
                let info = s.session.clone().and_then(|ss| api::info(&ss, &id).ok());
                if let Some(info) = info { downloads::add(s, vec![downloads::movie(&info)]); }
                open_tab(s, Tab::Downloads);
            }),
            // The saved session's downloads, continued (or played: SPLICE_TEST_ITEM), no sign-in.
            #[cfg(not(target_arch = "wasm32"))]
            ("downloads", |s| {
                s.sync = false;
                downloads::pump(s);
                if s.session.is_some() { s.tab = Tab::Downloads; }
                if let Some(id) = api::env_var("SPLICE_TEST_ITEM") {
                    let start = api::env_var("SPLICE_TEST_START").and_then(|v| v.parse().ok()).unwrap_or(0.0);
                    playback::play(s, id, "Test".into(), String::new(), start);
                    // SPLICE_TEST_STOP: leave the player after that many seconds (its Stopped report).
                    if let (Some(secs), Some(h)) = (api::env_var("SPLICE_TEST_STOP").and_then(|v| v.parse().ok()), s.handle.clone()) {
                        crate::task::spawn("test-stop", move || { rune::task::sleep(Duration::from_secs(secs)); h.update(|s, _| playback::stop(s, None)); });
                    }
                }
            }),
            // Smart Downloads on the Downloads page: a smart show's next episodes (Smart label)
            // beside an ordinary download, staged done for the snapshot (no worker in a scene).
            #[cfg(not(any(target_arch = "wasm32", target_os = "ios")))]
            ("smart-downloads", |s| {
                scene_session(s);
                s.sync = true;
                if let Some(session) = s.session.clone() {
                    crate::smart_downloads::set_show(s, "s1", "Severance", true);
                    if let Ok(info) = api::info(&session, "m1") {
                        downloads::add(s, vec![downloads::movie(&info)]);
                    }
                }
                for e in &mut s.dl.entries {
                    if e.status != downloads::Status::Done {
                        e.status = downloads::Status::Done;
                        let mb = if e.smart { 734_003_200 } else { 1_468_006_400 };
                        e.total = mb;
                        e.done = mb;
                    }
                }
                s.tab = Tab::Downloads;
            }),
            // The Downloads page with the Smart Downloads settings popover open.
            #[cfg(not(any(target_arch = "wasm32", target_os = "ios")))]
            ("smart-downloads-popover", |s| {
                scene_session(s);
                s.sync = true;
                if let Some(session) = s.session.clone() {
                    crate::smart_downloads::set_show(s, "s1", "Severance", true);
                    if let Ok(info) = api::info(&session, "m1") {
                        downloads::add(s, vec![downloads::movie(&info)]);
                    }
                }
                for e in &mut s.dl.entries {
                    if e.status != downloads::Status::Done {
                        e.status = downloads::Status::Done;
                        let mb = if e.smart { 734_003_200 } else { 1_468_006_400 };
                        e.total = mb;
                        e.done = mb;
                    }
                }
                s.tab = Tab::Downloads;
                s.smart.panel_open = true;
            }),
            // The "Download for a trip…" options sheet, before planning.
            #[cfg(not(any(target_arch = "wasm32", target_os = "ios")))]
            ("travel-config", |s| {
                scene_session(s);
                s.sync = true;
                open_tab(s, Tab::Downloads);
                crate::smart_downloads::open_travel(s);
            }),
            // The travel-mode plan dialog, computed against the test server.
            #[cfg(not(any(target_arch = "wasm32", target_os = "ios")))]
            ("travel-plan", |s| {
                scene_session(s);
                s.sync = true;
                open_tab(s, Tab::Downloads);
                crate::smart_downloads::open_travel(s);
                if let Some(tr) = s.smart.travel.as_mut() {
                    if let Some(v) = api::env_var("SPLICE_TRAVEL_BUDGET").and_then(|v| v.parse().ok()) { tr.budget_gb = v; }
                }
                crate::smart_downloads::preview_plan(s);
            }),
            ("paged", |s| {
                scene_session(s);
                open_tab(s, Tab::Movies);
                if let Some(l) = libraries_for(s, Tab::Movies).into_iter().find(|l| l.name == "Movies") {
                    pick_library(s, l.id);
                }
                load_more(s);
            }),
            // The "What's new" sheet over Home, with every release (the launch check shows only
            // the ones newer than the stored version).
            ("whats-new", |s| {
                scene_session(s);
                changelog::open(s);
            }),
            // Settings: About, the unified Accounts section (two servers), its "…" menu.
            ("settings-about", |s| {
                scene_session(s);
                settings::seed_demo(s);
                settings::open_at(s, settings::Section::About);
            }),
            // The picker with a profile signed in but none active: "Manage servers…" from here
            // must return to the picker on Back, not to a Home screen with no user.
            ("settings-from-picker", |s| {
                scene_session(s);
                s.sync = true;
                s.session = None;
                s.screen = Screen::Profiles;
            }),
            ("settings-accounts", |s| {
                scene_session(s);
                settings::seed_demo(s);
                settings::open_at(s, settings::Section::Accounts);
                profiles::want_all_avatars(s);
            }),
            ("settings-labs", |s| {
                scene_session(s);
                settings::open_at(s, settings::Section::Labs);
            }),
            ("settings-labs-admin-off", |s| {
                scene_session(s);
                crate::labs::set(s, crate::labs::Lab::ServerAdmin, false);
                crate::admin::on_lab_changed(s);
                settings::open_at(s, settings::Section::Labs);
            }),
            ("settings-admin-lab-off", |s| {
                scene_session(s);
                settings::open_at(s, settings::Section::Admin(admin::AdminPage::General));
                crate::labs::set(s, crate::labs::Lab::ServerAdmin, false);
                crate::admin::on_lab_changed(s);
            }),
            ("watch-stats", |s| {
                scene_session(s);
                crate::watch_stats::set_pref(s, true);
                settings::open_at(s, settings::Section::WatchStats);
                crate::watch_stats::seed_demo(s);
            }),
            ("settings-profile-watch-stats", |s| {
                scene_session(s);
                crate::watch_stats::set_pref(s, true);
                settings::open_at(s, settings::Section::Profile);
                s.settings.reporting_hint = Some(true);
            }),
            // Watch stats opened for real with async loads (run with --realtime): the cold
            // skeleton or the cached page shows first, then the server answer lands behind it.
            ("watch-stats-live", |s| {
                scene_session(s);
                s.sync = false;
                crate::watch_stats::set_pref(s, true);
                crate::watch_stats::seed_demo_records(s);
                settings::open_at(s, settings::Section::WatchStats);
            }),
            ("settings-profile", |s| {
                scene_session(s);
                settings::open_at(s, settings::Section::Profile);
            }),
            ("settings-playback", |s| {
                scene_session(s);
                settings::open_at(s, settings::Section::Playback);
                settings::seed_playback_demo(s);
            }),
            ("settings-playback-warnings", |s| {
                scene_session(s);
                settings::open_at(s, settings::Section::Playback);
                settings::seed_playback_warnings(s);
            }),
            ("settings-subtitles", |s| {
                scene_session(s);
                settings::open_at(s, settings::Section::SubtitlesAudio);
            }),
            ("settings-downloads", |s| {
                scene_session(s);
                settings::open_at(s, settings::Section::Downloads);
            }),
            ("settings-storage", |s| {
                scene_session(s);
                settings::open_at(s, settings::Section::Storage);
            }),
            ("settings-updates", |s| {
                scene_session(s);
                settings::open_at(s, settings::Section::Updates);
            }),
            ("settings-notices", |s| {
                scene_session(s);
                settings::open_at(s, settings::Section::About);
                s.settings.notices = true;
            }),
            ("settings-accounts-menu", |s| {
                scene_session(s);
                settings::seed_demo(s);
                settings::open_at(s, settings::Section::Accounts);
                servers::refresh_reach(s);
                settings::open_servers_menu(s, 0);
            }),
            ("settings-admin-nonadmin", |s| {
                s.sync = true;
                let server = api::env_var("SPLICE_TEST_SERVER").unwrap_or_else(|| "http://127.0.0.1:18097".into());
                s.server_in = TextEdit::new(&server);
                connect(s);
                s.user_in = TextEdit::new("sam");
                s.pass_in = TextEdit::new("pw");
                sign_in(s);
                settings::open_at(s, settings::Section::Profile);
            }),
            ("settings-admin-fallback", |s| {
                scene_session(s);
                settings::open_at(s, settings::Section::Admin(admin::AdminPage::General));
                s.admin.is_admin = Some(false);
            }),
            ("settings-admin-saved", |s| {
                s.sync = true;
                let page = match api::env_var("SPLICE_ADMIN_PAGE").as_deref() {
                    Some("general") => admin::AdminPage::General,
                    Some("users") => admin::AdminPage::Users,
                    Some("libraries") => admin::AdminPage::Libraries,
                    Some("playback") => admin::AdminPage::Playback,
                    Some("devices") => admin::AdminPage::Devices,
                    Some("plugins") => admin::AdminPage::Plugins,
                    Some("tasks") => admin::AdminPage::Tasks,
                    Some("networking") => admin::AdminPage::Networking,
                    Some("keys") => admin::AdminPage::ApiKeys,
                    Some("backups") => admin::AdminPage::Backups,
                    Some("logs") => admin::AdminPage::Logs,
                    Some("livetv") => admin::AdminPage::LiveTv,
                    _ => admin::AdminPage::Overview,
                };
                settings::open_at(s, settings::Section::Admin(page));
            }),
            ("settings-admin-async", |s| {
                scene_session(s);
                let page = match api::env_var("SPLICE_ADMIN_PAGE").as_deref() {
                    Some("general") => admin::AdminPage::General,
                    Some("users") => admin::AdminPage::Users,
                    Some("libraries") => admin::AdminPage::Libraries,
                    Some("playback") => admin::AdminPage::Playback,
                    Some("devices") => admin::AdminPage::Devices,
                    Some("plugins") => admin::AdminPage::Plugins,
                    Some("tasks") => admin::AdminPage::Tasks,
                    Some("networking") => admin::AdminPage::Networking,
                    Some("keys") => admin::AdminPage::ApiKeys,
                    Some("backups") => admin::AdminPage::Backups,
                    Some("logs") => admin::AdminPage::Logs,
                    Some("livetv") => admin::AdminPage::LiveTv,
                    _ => admin::AdminPage::Overview,
                };
                s.sync = false;
                settings::open_at(s, settings::Section::Admin(page));
            }),
            ("settings-admin-overview", |s| { scene_session(s); settings::open_at(s, settings::Section::Admin(admin::AdminPage::Overview)); }),
            ("settings-admin-general", |s| { scene_session(s); settings::open_at(s, settings::Section::Admin(admin::AdminPage::General)); }),
            ("settings-admin-users", |s| { scene_session(s); settings::open_at(s, settings::Section::Admin(admin::AdminPage::Users)); }),
            ("settings-admin-libraries", |s| { scene_session(s); settings::open_at(s, settings::Section::Admin(admin::AdminPage::Libraries)); }),
            ("settings-admin-playback", |s| { scene_session(s); settings::open_at(s, settings::Section::Admin(admin::AdminPage::Playback)); }),
            ("settings-admin-devices", |s| { scene_session(s); settings::open_at(s, settings::Section::Admin(admin::AdminPage::Devices)); }),
            ("settings-admin-plugins", |s| { scene_session(s); settings::open_at(s, settings::Section::Admin(admin::AdminPage::Plugins)); }),
            ("settings-admin-tasks", |s| { scene_session(s); settings::open_at(s, settings::Section::Admin(admin::AdminPage::Tasks)); }),
            ("settings-admin-networking", |s| { scene_session(s); settings::open_at(s, settings::Section::Admin(admin::AdminPage::Networking)); }),
            ("settings-admin-keys", |s| { scene_session(s); settings::open_at(s, settings::Section::Admin(admin::AdminPage::ApiKeys)); }),
            ("settings-admin-backups", |s| { scene_session(s); settings::open_at(s, settings::Section::Admin(admin::AdminPage::Backups)); }),
            ("settings-admin-logs", |s| { scene_session(s); settings::open_at(s, settings::Section::Admin(admin::AdminPage::Logs)); }),
            ("settings-admin-livetv", |s| { scene_session(s); settings::open_at(s, settings::Section::Admin(admin::AdminPage::LiveTv)); }),
            ("settings-admin-user-profile", |s| { scene_session(s); settings::open_at(s, settings::Section::Admin(admin::AdminPage::Users)); admin::scene_open_user(s, "u2", 0); }),
            ("settings-admin-user-access", |s| { scene_session(s); settings::open_at(s, settings::Section::Admin(admin::AdminPage::Users)); admin::scene_open_user(s, "u2", 1); }),
            ("settings-admin-user-parental", |s| { scene_session(s); settings::open_at(s, settings::Section::Admin(admin::AdminPage::Users)); admin::scene_open_user(s, "u2", 2); }),
            ("settings-admin-user-password", |s| { scene_session(s); settings::open_at(s, settings::Section::Admin(admin::AdminPage::Users)); admin::scene_open_user(s, "u2", 3); }),
            ("settings-admin-user-prefs", |s| { scene_session(s); settings::open_at(s, settings::Section::Admin(admin::AdminPage::Users)); admin::scene_user_prefs(s, "u2"); }),
            ("settings-admin-library-options", |s| { scene_session(s); settings::open_at(s, settings::Section::Admin(admin::AdminPage::Libraries)); admin::scene_open_library(s, "f-movies"); }),
            ("settings-admin-libraries-metadata", |s| { scene_session(s); settings::open_at(s, settings::Section::Admin(admin::AdminPage::Libraries)); admin::scene_set_tab(s, admin::AdminPage::Libraries, 2); }),
            ("settings-admin-libraries-nfo", |s| { scene_session(s); settings::open_at(s, settings::Section::Admin(admin::AdminPage::Libraries)); admin::scene_set_tab(s, admin::AdminPage::Libraries, 3); }),
            ("settings-admin-plugin-catalog", |s| { scene_session(s); settings::open_at(s, settings::Section::Admin(admin::AdminPage::Plugins)); admin::scene_set_tab(s, admin::AdminPage::Plugins, 1); }),
            ("settings-admin-plugin-repos", |s| { scene_session(s); settings::open_at(s, settings::Section::Admin(admin::AdminPage::Plugins)); admin::scene_set_tab(s, admin::AdminPage::Plugins, 2); }),
            ("settings-admin-task-detail", |s| { scene_session(s); settings::open_at(s, settings::Section::Admin(admin::AdminPage::Tasks)); admin::scene_open_task(s, "t-guide"); }),
            ("settings-admin-log-view", |s| { scene_session(s); settings::open_at(s, settings::Section::Admin(admin::AdminPage::Logs)); admin::scene_open_log(s, "log_20261215.log"); }),
            ("settings-admin-activity", |s| { scene_session(s); settings::open_at(s, settings::Section::Admin(admin::AdminPage::Devices)); admin::scene_set_tab(s, admin::AdminPage::Devices, 1); }),
            ("settings-admin-playback-resume", |s| { scene_session(s); settings::open_at(s, settings::Section::Admin(admin::AdminPage::Playback)); admin::scene_set_tab(s, admin::AdminPage::Playback, 1); }),
            ("settings-admin-playback-streaming", |s| { scene_session(s); settings::open_at(s, settings::Section::Admin(admin::AdminPage::Playback)); admin::scene_set_tab(s, admin::AdminPage::Playback, 2); }),
            ("settings-admin-playback-trickplay", |s| { scene_session(s); settings::open_at(s, settings::Section::Admin(admin::AdminPage::Playback)); admin::scene_set_tab(s, admin::AdminPage::Playback, 3); }),
        ],
        ..AppSpec::new(APP_NAME, (1100.0, 760.0), || unreachable!(), view::view)
    };
    // Draw the top nav as the titlebar: the traffic lights sit over it and the nav keeps clear
    // of them through `Cx::chrome_insets`. `APPEARANCE` also pins the native appearance, so the
    // titlebar, traffic lights and native menus share the palette the view draws with.
    // Wide-color extended-range output (Rgba16Float + EDR layer on macOS) so HDR video reaches
    // the display without tone-mapping to SDR, composited in gamma-encoded extended sRGB like
    // OpenCode's sRGB window (never linear light); see third_party/rune patches 0001 and 0002.
    // Tab always walks every control, including buttons, even when macOS "Keyboard navigation"
    // is off (AppKit's default); Option-Tab is also enabled in the view.
    // Blend the wide-color surface in gamma-encoded extended sRGB rather than linear light,
    // matching OpenCode's Rune desktop window (an 8-bit sRGB surface compositing in sRGB) and
    // OpenCode's `menu-v2` / CoreText sRGB text. Linear-light blending made light-on-dark glyphs
    // and thin light strokes heavier while washing out dark drop shadows.
    // Text smoothing: OpenCode's default `TextRenderer::Default` draws CoreText without font
    // smoothing on macOS (`FontSmoothing::Off`); elsewhere Rune's default. Rune's app default is
    // `On` on macOS, whose outline dilation made Splice's text read bold and soft.
    let app = App::new(spec).color_scheme(APPEARANCE).titlebar(rune::Titlebar::new(view::BAR_H))
        .wide_color(true).wide_color_blend(rune::WideColorBlend::Srgb)
        .retain_large_damage(true)
        .font_smoothing(if cfg!(target_os = "macos") { rune::FontSmoothing::Off } else { rune::FontSmoothing::default() })
        .tab_visits_controls(true);
    #[cfg(not(any(target_arch = "wasm32", target_os = "ios")))]
    let app = app.on_edr_headroom(|_, headroom, _| {
        crate::mpv::set_display_headroom(headroom);
        false
    });
    let perf_hud = crate::perf_hud::PerfHud::new();
    let hud_obs = perf_hud.clone();
    let app = app.on_frame_observation_when(perf_hud.gate(), move |obs| hud_obs.observe(&obs));
    // Whether each drawn frame asked for the next one, so the HUD counts drops only inside runs.
    let hud_drawn = perf_hud.clone();
    let app = app.on_frame_drawn(move |rt| hud_drawn.after_drawn(|| rt.animating() || rt.core().scrolling()));
    let handle = app.handle();
    now_playing::init(handle.clone());
    pip::init(handle.clone());
    #[cfg(all(splice_dev, target_os = "macos"))]
    crate::fs_soak::init(handle.clone());
    let ready = handle.clone();
    let hud_state = perf_hud.clone();
    app.init(move || State::new_with_hud(Some(handle), hud_state))
        // After the first frame: load (or revalidate) the current page, leaving open overlays be.
        .on_ready(move |_| {
            // The web page keeps its inline loading placeholder over the canvas until the app
            // has actually presented its first frame. Removing it here, instead of before
            // `start()`, also means a fast start gets its first frame before the placeholder is
            // ever revealed.
            #[cfg(target_arch = "wasm32")]
            if let Some(el) = web_sys::window()
                .and_then(|w| w.document())
                .and_then(|d| d.get_element_by_id("status"))
            {
                el.remove();
            }
            ready.update(|s, tx| {
                profiles::want_avatars(s);
                admin::on_profile_changed(s);
                if s.screen == Screen::Main {
                    match s.tab { Tab::Home => load_home(s, false), _ => load_libs(s, false) }
                    load_index(s);
                }
                update::auto_launch(s, tx);
            });
        })
        // Coming back to the window from another app: offline, ask at once whether the server is
        // back; online, Home may have changed underneath (resume points, newly added titles).
        // Coalesced by `refresh_home`, and ignored while a detail page or the player covers Home.
        .on_focus(|s, focused, tx| {
            if !focused { return; }
            if s.offline { tx.animated(); check_now(s); } else { refresh_home(s) }
        })
        // Releasing the display-sleep hold and clearing Now Playing before the process exits.
        .on_quit(|s, _| { pip::shutdown(); now_playing::shutdown(s) })
        .run();
}
// ── Entry points ─────────────────────────────────────────────────────────────────────

/// Native entry: `main.rs` calls this.
#[cfg(not(target_arch = "wasm32"))]
pub fn start() {
    // Rune's spatial-damage hint path requires a frame with no layer effects (opacity fades,
    // blurred/scaled layers); Splice animates page/overlay opacity and dims rows routinely, so
    // the hints stay unusable and building the spatial tree only adds ~4 ms to every commit on
    // a large library layout. Rune's documented opt-out keeps the retained-paint partial-damage
    // path fast. Set once before Rune starts; an explicit environment override wins.
    if std::env::var_os("RUNE_SPATIAL_NODES").is_none() {
        // SAFETY: called at process entry before Rune or Splice starts any threads.
        unsafe { std::env::set_var("RUNE_SPATIAL_NODES", "0"); }
    }
    run_app();
}

/// Browser entry. Exported with JSPI so `rune::task` work can suspend on `fetch` promises while
/// frames keep drawing; `scripts/web-build.sh` awaits it from `index.html`.
#[cfg(target_arch = "wasm32")]
#[allow(deprecated)]
#[wasm_bindgen::prelude::wasm_bindgen(jspi)]
pub fn start() {
    rune::task::start_runners();
    run_app();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn player_owns_escape_before_the_screen_beneath() {
        let esc = rune::Key::Escape;
        let back = |playing, screen, detail, menu, palette, nav_search, key| {
            screen_back(playing, screen, detail, menu, palette, nav_search, key)
        };
        // A detail page under the player never claims Escape: the player closes itself.
        assert_eq!(back(true, Screen::Main, true, false, false, false, &esc), None);
        assert_eq!(back(false, Screen::Main, true, false, false, false, &esc), Some(ScreenBack::Detail));
        // Settings under the player stands down too, for Escape and ⌘[.
        assert_eq!(back(true, Screen::Settings, false, false, false, false, &esc), None);
        assert_eq!(back(true, Screen::Settings, false, false, false, false, &rune::Key::Command('[')), None);
        assert_eq!(back(false, Screen::Settings, false, false, false, false, &esc), Some(ScreenBack::Settings));
        assert_eq!(back(false, Screen::Settings, false, false, false, false, &rune::Key::Command('[')), Some(ScreenBack::Settings));
        // Menus, the palette and the titlebar search still claim Escape first.
        assert_eq!(back(false, Screen::Main, true, true, false, false, &esc), None);
        assert_eq!(back(false, Screen::Main, true, false, true, false, &esc), None);
        assert_eq!(back(false, Screen::Main, true, false, false, true, &esc), None);
        assert_eq!(back(false, Screen::Main, true, false, false, false, &rune::Key::Command('[')), None);
    }
}
