mod api;
#[cfg(not(target_os = "ios"))]
mod audio_modes;
mod cache;
mod card_menu;
mod changelog;
mod edition;
// Downloads (files on disk, offline playback, the Downloads page) are the macOS app's. The web
// and iOS builds have none of it: the modules are compiled out there and the shared UI asks
// [`DOWNLOADS`] before it offers any of it.
#[cfg(not(any(target_arch = "wasm32", target_os = "ios")))]
mod downloads;
#[cfg(not(any(target_arch = "wasm32", target_os = "ios")))]
mod downloads_view;
#[cfg(not(any(target_arch = "wasm32", target_os = "ios")))]
mod smart_downloads;
#[cfg_attr(target_arch = "wasm32", path = "http_web.rs")]
mod http;
mod icons;
mod images;
mod labs;
mod menu;
#[cfg(not(any(target_arch = "wasm32", target_os = "ios")))]
mod mpv;
mod notices;
// macOS plays through libmpv (`playback.rs`), iOS through AVKit (`playback_ios.rs`), the web
// through the browser's `<video>` (`playback_web.rs`). The player screen is shared by macOS and
// web; iOS has its own native chrome.
#[cfg_attr(target_arch = "wasm32", path = "playback_web.rs")]
#[cfg_attr(target_os = "ios", path = "playback_ios.rs")]
mod playback;
mod player_api;
#[cfg(not(target_os = "ios"))]
mod player_icons;
mod player_state;
#[cfg(not(target_os = "ios"))]
mod player_view;
mod popover;
mod profiles;
mod series_prefs;
mod servers;
mod settings;
mod skip_segments;
mod store;
mod switch;
mod task;
mod toast;
mod trickplay;
#[cfg_attr(any(target_arch = "wasm32", target_os = "ios"), path = "update_web.rs")]
mod update;
mod view;
// The iOS edition's native UI (bottom tabs, push navigation, sheets). Desktop and web keep
// `view.rs`; this module only exists when building for iOS.
#[cfg(target_os = "ios")]
mod ios;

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

pub struct Grid { pub items: Vec<Item>, pub total: usize, pub more: Option<Load<()>> }

#[derive(serde::Serialize, serde::Deserialize)]
struct GridCache { items: Vec<Item>, total: usize }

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
    let flying = s.detail.as_ref().is_some_and(|d| d.from.is_some());
    if flying {
        if plaque_busy(s) || !s.plaque_onscreen {
            if let Some(d) = s.detail.as_mut() { d.from = None; }
        } else {
            s.plaque = Some(Instant::now());
        }
    }
    s.detail = None;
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

/// Searches start at two characters: one matches half the library.
pub(crate) const MIN_QUERY: usize = 2;

/// The element keys the titlebar search and its narrow-window popover field answer to. The
/// popover anchors to the field's whole box (`NAV_FIELD`), so its trailing edge lines up with
/// the field's, not with the inner text area; narrow, the glyph button is its own anchor.
pub const NAV_INPUT: &str = "titlebar/search";
pub const NAV_FIELD: &str = "titlebar/search-field";
pub const NAV_POPOVER_INPUT: &str = "nav-search/input";

/// How long a fetched answer counts as fresh: revisiting within it fetches nothing.
const FRESH: Duration = Duration::from_secs(300);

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
    /// Per library: whether its grid's scroll viewport is within ~1.5 screens of the end.
    near_end: HashMap<String, bool>,
    /// Memory caches behind the detail page, so reopening shows at once.
    infos: HashMap<String, Info>,
    seasons: HashMap<String, Vec<Season>>,
    episodes: HashMap<String, Vec<Episode>>,
    similar: HashMap<String, Vec<Item>>,
    pub detail: Option<Detail>,
    /// When the current poster handover started (see `PLAQUE_SETTLE`).
    plaque: Option<Instant>,
    /// Whether the open page's poster is in the window's viewport (see `view::hero`): the shared
    /// id is only on it while it is, so a page closed with its poster scrolled out of view has
    /// no flight to hand back and closes plainly instead of flying in from off screen.
    pub(crate) plaque_onscreen: bool,
    pub playing: Option<playback::Playing>,
    pub palette: Option<Palette>,
    /// The titlebar search: its query stays when the popover closes.
    pub nav_search: NavSearch,
    /// Every movie and series, lightly: the palette's local search.
    pub index: Vec<Item>,
    /// The palette's server search: debounced, latest wins.
    search: rune::Latest<(String, Result<Vec<Item>, String>)>,
    /// The card menu's Delete from server, waiting for its confirmation.
    pub confirm_delete: Option<card_menu::Target>,
    /// The one open in-app overlay menu (cards, downloads, player), a themed popover.
    pub menu: Option<menu::Open>,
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
    /// A Home fetch is on its way (see `refresh_home`: only one at a time).
    home_refreshing: bool,
    /// Home was asked to refresh again while one was in flight: run it when that lands.
    home_again: bool,
    /// Bumped on sign-out so late answers from the old session are dropped.
    generation: u64,
    /// Headless scenes run network work inline instead of on threads.
    sync: bool,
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
    fn new(handle: Option<AppHandle<State>>) -> Self {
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
            near_end: HashMap::new(),
            infos: HashMap::new(),
            seasons: HashMap::new(),
            episodes: HashMap::new(),
            similar: HashMap::new(),
            detail: None,
            plaque: None,
            plaque_onscreen: false,
            playing: None,
            palette: None,
            nav_search: NavSearch::default(),
            index: Vec::new(),
            search: rune::Latest::default().debounce(Duration::from_millis(200)),
            confirm_delete: None,
            menu: None,
            #[cfg(not(any(target_arch = "wasm32", target_os = "ios")))]
            dl: downloads::Downloads::default(),
            #[cfg(not(any(target_arch = "wasm32", target_os = "ios")))]
            smart: smart_downloads::Smart::default(),
            offline: false,
            toast: toast::Notices::default(),
            updates: update::Updates::default(),
            whats_new: changelog::launch(),
            labs: labs::Labs::load(),
            offline_return: None,
            waker: None,
            images: HashMap::new(),
            fresh: HashMap::new(),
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
        s
    }

    fn set_session(&mut self, session: Session) {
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
        let k = key.clone();
        self.run(move || {
            let v = fetch(&session)?;
            store.write(&k, &v);
            Ok(v)
        }, move |s, r| {
            match &r {
                Err(e) => { s.fresh.remove(&key); if api::unreachable(e) { set_offline(s, true); } }
                Ok(_) => set_offline(s, false),
            }
            apply(s, r)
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
            let info = s.detail.as_ref().and_then(|d| match &d.info { Load::Ready(i) => Some(i.clone()), _ => None });
            if let Some(i) = info { want_hero(s, &i); }
            let similar = s.detail.as_ref().and_then(|d| match &d.similar { Load::Ready(l) => Some(l.clone()), _ => None });
            if let Some(list) = similar { s.want_images(&list); }
            let eps: Vec<Episode> = s.detail.as_ref().map(|d| d.episodes.values().filter_map(|e| match e { Load::Ready(v) => Some(v.clone()), _ => None }).flatten().collect()).unwrap_or_default();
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
            let bytes = cache::image_get(&url).or_else(|| downloaded_art(&url)).or_else(|| {
                let b = api::bytes(&url).ok()?;
                cache::image_put(&url, &b);
                Some(b)
            });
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
    s.near_end.clear();
    s.infos.clear();
    s.seasons.clear();
    s.episodes.clear();
    s.similar.clear();
    s.fresh.clear();
    // A fetch from the old profile will be dropped by its generation, never clearing this gate.
    s.home_refreshing = false;
    s.home_again = false;
    s.detail = None;
    s.plaque = None;
    s.palette = None;
    s.nav_search = NavSearch::default();
    s.search.cancel();
    s.confirm_delete = None;
    s.menu = None;
    s.picked.clear();
    s.reset_images();
    s.account = None;
    s.adding_back = None;
    s.settings.notices = false;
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
    plaque_close(s);
    s.palette = None;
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

/// Forces Home's rows to revalidate, keeping what's shown mounted until the answer lands. Every
/// way Home reappears (a closed detail page, the player closing, the Home tab, the window coming
/// back from the background, a profile switch) goes through here, so the rows never stay stale.
/// One fetch at a time: a call while one is in flight queues a single follow-up instead of piling
/// up when the user bounces between pages quickly.
pub fn refresh_home(s: &mut State) {
    if s.offline { return; }
    if s.screen != Screen::Main || s.tab != Tab::Home || s.detail.is_some() || s.playing.is_some() { return; }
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

/// Refetches what's on screen now (the menu's Refresh). Offline, that means asking the server
/// whether it's back — the same probe the titlebar's Refresh runs.
pub fn refresh(s: &mut State) {
    if s.offline {
        check_now(s);
        return;
    }
    match s.tab {
        Tab::Home => load_home(s, true),
        Tab::Downloads => {}
        _ => { load_libs(s, true); load_grid(s, true); }
    }
}

/// "Clear Cache" from the palette's Developer Tools: drops the on-disk API/JSON and image
/// caches and the decoded copies in memory, then refetches the current page. `profiles.json`,
/// the downloads folder and the app's own settings are untouched.
pub fn clear_caches(s: &mut State) {
    cache::clear_disk();
    s.images.clear();
    s.reset_images();
    s.fresh.clear();
    s.index.clear();
    s.infos.clear();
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
    s.picked.insert(kind(s.tab), id);
    load_grid(s, false);
}

/// The current library's grid: memory, else disk, then refreshed as far as it was scrolled.
fn load_grid(s: &mut State, force: bool) {
    if s.offline { return; }
    let Some(lib) = current_library(s) else { return };
    let id = lib.id.clone();
    let key = format!("grid-{id}");
    if !matches!(s.grids.get(&id), Some(Load::Ready(_))) {
        let cached = s.cached::<GridCache>(&key);
        if let Some(c) = &cached { s.want_images(&c.items); }
        s.grids.insert(id.clone(), match cached {
            Some(c) => Load::Ready(Grid { items: c.items, total: c.total, more: None }),
            None => Load::Loading,
        });
    }
    // Not while a page is on its way: the two answers would race.
    if let Some(Load::Ready(g)) = s.grids.get(&id) && matches!(g.more, Some(Load::Loading)) { return; }
    let shown = match s.grids.get(&id) { Some(Load::Ready(g)) => g.items.len(), _ => 0 };
    let limit = shown.max(api::page());
    s.revalidate(key, force, move |ss| {
        let (items, total) = api::library_page(ss, &lib, 0, limit)?;
        Ok(GridCache { items, total })
    }, move |s, r| {
        match r {
            Ok(fresh) => {
                s.want_images(&fresh.items);
                match s.grids.get_mut(&id) {
                    Some(Load::Ready(g)) => {
                        // Keep pages that arrived while this was on its way.
                        let seen: HashSet<&str> = fresh.items.iter().map(|i| i.id.as_str()).collect();
                        let tail: Vec<Item> = g.items.iter().skip(fresh.items.len()).filter(|i| !seen.contains(i.id.as_str())).cloned().collect();
                        let mut items = fresh.items;
                        items.extend(tail);
                        if items != g.items || g.total != fresh.total.max(items.len()) {
                            g.total = fresh.total.max(items.len());
                            g.items = items;
                        }
                    }
                    _ => { s.grids.insert(id.clone(), Load::Ready(Grid { total: fresh.total, items: fresh.items, more: None })); }
                }
            }
            Err(e) => if !matches!(s.grids.get(&id), Some(Load::Ready(_))) { s.grids.insert(id.clone(), Load::Failed(e)); },
        }
        keep_filling(s, &id);
    });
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
    if current && s.near_end.get(lib) == Some(&true) && s.detail.is_none() {
        load_more(s);
    }
}

pub fn load_more(s: &mut State) {
    if s.offline { return; }
    let (Some(lib), Some(session)) = (current_library(s), s.session.clone()) else { return };
    let Some(Load::Ready(g)) = s.grids.get_mut(&lib.id) else { return };
    // A failed page waits for its Retry press instead of refetching on every report.
    if matches!(g.more, Some(Load::Loading) | Some(Load::Failed(_))) || g.items.len() >= g.total { return; }
    g.more = Some(Load::Loading);
    let (start, id) = (g.items.len(), lib.id.clone());
    s.run(move || api::library_page(&session, &lib, start, 0), move |s, r| {
        if let Ok((items, _)) = &r { s.want_images(items); }
        let store = s.store.clone();
        let Some(Load::Ready(g)) = s.grids.get_mut(&id) else { return };
        match r {
            Ok((items, total)) => {
                // Skip anything already shown if the library shifted between pages.
                let seen: HashSet<String> = g.items.iter().map(|i| i.id.clone()).collect();
                g.items.extend(items.into_iter().filter(|i| !seen.contains(&i.id)));
                g.total = if g.items.len() < total { total } else { g.items.len() };
                g.more = None;
                // The next launch shows as much as was scrolled to.
                if let Some(store) = store {
                    let snap = GridCache { items: g.items.clone(), total: g.total };
                    let key = format!("grid-{id}");
                    crate::task::spawn("cache", move || store.write(&key, &snap));
                }
            }
            Err(e) => { g.more = Some(Load::Failed(e)); return; }
        }
        keep_filling(s, &id);
    });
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
        poster_hash: it.image_hash.clone(), backdrop_hash: it.backdrop_hash.clone(), people: vec![],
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
pub fn open_from(s: &mut State, it: &Item, from: Option<CardSource>, tx: Option<&mut rune::Tx>) {
    let busy = plaque_busy(s);
    let from = from.filter(|_| !busy);
    s.plaque = from.as_ref().map(|_| Instant::now());
    if busy && let Some(tx) = tx { tx.settle(); }
    // A page opens at the top, where its poster is on screen; the view's intersection observer
    // corrects this if the window is small enough that it isn't.
    s.plaque_onscreen = true;
    let (id, want_season) = match it.kind.as_str() {
        "Episode" => (it.series_id.clone().unwrap_or_else(|| it.id.clone()), it.season_id.clone()),
        "Season" => (it.series_id.clone().unwrap_or_else(|| it.id.clone()), Some(it.id.clone())),
        _ => (it.id.clone(), None),
    };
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
    s.detail = Some(Detail { id: id.clone(), info: Load::Ready(info), partial, seasons: None, season: None, prev_season: None, overview_open: false, season_dir: 1.0, want_season, episodes: HashMap::new(), similar: Load::Loading, from });
    if series { load_seasons(s, false); }
    load_similar(s, false);
    let fetch = id.clone();
    s.revalidate(key, false, move |ss| api::info(ss, &fetch), move |s, r| {
        if let Ok(i) = &r { s.infos.insert(id.clone(), i.clone()); want_hero(s, i); }
        let Some(d) = s.detail.as_mut().filter(|d| d.id == id) else { return };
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

fn want_hero(s: &mut State, i: &Info) {
    if !s.sync { return; }
    let urls = [s.backdrop_low_url(i.backdrop.as_ref()), s.backdrop_url(i.backdrop.as_ref()), s.logo_url(i.logo.as_ref())];
    s.want_urls(urls.into_iter().flatten().collect(), true);
    let poster = s.poster_url(i.poster.as_ref());
    s.want_urls(poster.into_iter().collect(), false);
    s.want_people(&i.people);
}

fn load_seasons(s: &mut State, force: bool) {
    let Some(d) = s.detail.as_ref() else { return };
    let id = d.id.clone();
    // Offline the picker is the downloads: only seasons with a downloaded episode, never the
    // server's list nor a stale cached one. (The web build has no downloads, so no offline.)
    #[cfg(not(any(target_arch = "wasm32", target_os = "ios")))]
    if s.offline {
        let list = downloads::seasons(s, &id);
        set_seasons(s, &id, list);
        return;
    }
    let key = format!("seasons-{id}");
    let known = s.seasons.get(&id).cloned().or_else(|| s.cached::<Vec<Season>>(&key));
    if let Some(list) = known { set_seasons(s, &id, list); }
    else if let Some(d) = s.detail.as_mut() { d.seasons = Some(Load::Loading); }
    let fetch = id.clone();
    s.revalidate(key, force, move |ss| api::seasons(ss, &fetch), move |s, r| match r {
        Ok(list) => set_seasons(s, &id, list),
        Err(e) => if let Some(d) = s.detail.as_mut().filter(|d| d.id == id && !matches!(d.seasons, Some(Load::Ready(_)))) {
            d.seasons = Some(Load::Failed(e));
        },
    });
}

fn set_seasons(s: &mut State, series: &str, list: Vec<Season>) {
    // Offline the list is the downloads' and stands in for nothing else: it must not be what an
    // online page reads back first.
    if !s.offline { s.seasons.insert(series.to_string(), list.clone()); }
    let Some(d) = s.detail.as_mut().filter(|d| d.id == series) else { return };
    if !matches!(&d.seasons, Some(Load::Ready(old)) if *old == list) { d.seasons = Some(Load::Ready(list.clone())); }
    let keep = d.season.clone().filter(|id| list.iter().any(|x| &x.id == id));
    let want = d.want_season.take();
    let season = keep.or_else(|| list.iter().find(|x| Some(&x.id) == want.as_ref()).map(|x| x.id.clone())).or(list.first().map(|x| x.id.clone()));
    if let Some(season) = season { pick_season(s, season); }
}

pub fn pick_season(s: &mut State, season: String) {
    let Some(d) = s.detail.as_mut() else { return };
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
    let known = s.episodes.get(&season).cloned().or_else(|| s.cached::<Vec<Episode>>(&key));
    match known {
        Some(eps) => set_episodes(s, &id, &season, eps),
        None => if let Some(d) = s.detail.as_mut() && !matches!(d.episodes.get(&season), Some(Load::Ready(_))) {
            d.episodes.insert(season.clone(), Load::Loading);
        },
    }
    let (fetch_id, fetch_season) = (id.clone(), season.clone());
    s.revalidate(key, false, move |ss| api::episodes(ss, &fetch_id, &fetch_season), move |s, r| match r {
        Ok(eps) => set_episodes(s, &id, &season, eps),
        Err(e) => if let Some(d) = s.detail.as_mut().filter(|d| d.id == id) && !matches!(d.episodes.get(&season), Some(Load::Ready(_))) {
            d.episodes.insert(season, Load::Failed(e));
        },
    });
}

fn set_episodes(s: &mut State, series: &str, season: &str, eps: Vec<Episode>) {
    let urls = eps.iter().filter_map(|e| s.still_url(e.still.as_ref())).collect();
    s.want_urls(urls, false);
    // Offline these are the downloads, which the online page must refetch rather than reuse.
    if !s.offline { s.episodes.insert(season.to_string(), eps.clone()); }
    let Some(d) = s.detail.as_mut().filter(|d| d.id == series) else { return };
    if !matches!(d.episodes.get(season), Some(Load::Ready(old)) if *old == eps) {
        d.episodes.insert(season.to_string(), Load::Ready(eps));
    }
}

/// The bottom "More Like This" row: cached first, refreshed in the background.
fn load_similar(s: &mut State, force: bool) {
    let Some(d) = s.detail.as_ref() else { return };
    let id = d.id.clone();
    let key = format!("similar-{id}");
    let known = s.similar.get(&id).cloned().or_else(|| s.cached::<Vec<Item>>(&key));
    let offline = s.offline;
    if let Some(list) = known { set_similar(s, &id, list); }
    else if let Some(d) = s.detail.as_mut() { d.similar = if offline { Load::Failed("Recommendations aren't saved for offline.".into()) } else { Load::Loading }; }
    let fetch = id.clone();
    s.revalidate(key, force, move |ss| api::similar(ss, &fetch), move |s, r| match r {
        Ok(list) => set_similar(s, &id, list),
        Err(e) => if let Some(d) = s.detail.as_mut().filter(|d| d.id == id && !matches!(d.similar, Load::Ready(_))) {
            d.similar = Load::Failed(e);
        },
    });
}

fn set_similar(s: &mut State, id: &str, list: Vec<Item>) {
    s.want_images(&list);
    s.similar.insert(id.to_string(), list.clone());
    let Some(d) = s.detail.as_mut().filter(|d| d.id == id) else { return };
    if !matches!(&d.similar, Load::Ready(old) if *old == list) { d.similar = Load::Ready(list); }
}

/// Try the recommendations row again after a failed load.
pub fn retry_similar(s: &mut State) {
    let Some(d) = s.detail.as_ref() else { return };
    let (id, failed) = (d.id.clone(), matches!(d.similar, Load::Failed(_)));
    if !failed { return; }
    s.fresh.remove(&format!("similar-{id}"));
    load_similar(s, true);
}

pub fn retry_detail(s: &mut State) {
    let Some(d) = &s.detail else { return };
    let (info_failed, seasons_failed, id, season) =
        (matches!(d.info, Load::Failed(_)), matches!(d.seasons, Some(Load::Failed(_))), d.id.clone(), d.season.clone());
    if info_failed {
        s.fresh.remove(&format!("info-{id}"));
        let it = Item { id, ..Default::default() };
        open_item(s, &it, None);
    } else if seasons_failed {
        load_seasons(s, true);
    } else if let Some(season) = season {
        s.fresh.remove(&format!("episodes-{season}"));
        pick_season(s, season);
    }
}

/// Back online with a detail page open: its seasons and episodes were the downloads' (an
/// offline-only view), so the page is opened again from the item itself — cached info first,
/// then the server's own seasons and recommendations.
pub fn reopen_detail(s: &mut State) {
    let Some(d) = s.detail.as_ref() else { return };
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
    open_from(s, &it, from, None);
}

/// After the player closes: Continue Watching, Next Up and resume points have moved, so those
/// refetch now (in the background, the screen keeps what it shows until they land).
pub fn refresh_after_playback(s: &mut State) {
    #[cfg(not(any(target_arch = "wasm32", target_os = "ios")))]
    crate::smart_downloads::after_playback(s);
    refresh_home(s);
    let Some(d) = s.detail.as_ref() else { return };
    let (id, season) = (d.id.clone(), d.season.clone());
    s.fresh.remove(&format!("info-{id}"));
    let fetch = id.clone();
    s.revalidate(format!("info-{id}"), true, move |ss| api::info(ss, &fetch), move |s, r| {
        if let Ok(info) = r {
            s.infos.insert(id.clone(), info.clone());
            if let Some(d) = s.detail.as_mut().filter(|d| d.id == id) { d.info = Load::Ready(info); }
        }
    });
    if let Some(season) = season {
        s.fresh.remove(&format!("episodes-{season}"));
        pick_season(s, season);
    }
}

pub fn toggle_overview(s: &mut State) {
    if let Some(d) = s.detail.as_mut() { d.overview_open = !d.overview_open; }
}

pub fn close_detail(s: &mut State) {
    plaque_close(s);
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
    if s.screen != Screen::Main || s.playing.is_some() { return; }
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
    // The palette and the titlebar search never share the keyboard: taking the titlebar's
    // closes the palette's (and drops its search, if any was on its way).
    if s.palette.take().is_some() { s.search.cancel(); }
    if crate::view::nav_narrow() {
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
    s.nav_search.sel = 0;
    s.nav_search.open = !empty || crate::view::nav_narrow();
    s.nav_search.search.changed(session, &mut s.search);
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
            // Narrow, the field lives in the popover: hand focus back to its glyph.
            if crate::view::nav_narrow() { tx.focus(NAV_INPUT, false); }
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
    // The toast's own deadlines and the player's speed pill both expire on the app clock.
    let mut changed = toast::tick(s, tx);
    changed |= playback::tick(s, tx);
    #[cfg(not(any(target_arch = "wasm32", target_os = "ios")))]
    { changed |= crate::smart_downloads::tick(s, tx); }
    let Some((term, result)) = s.search.take() else { return changed };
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
        let items = p.search.landed(term, result);
        p.sel = 0;
        items
    } else if s.nav_search.open {
        if s.nav_search.search.term() != term { return changed; }
        let items = s.nav_search.search.landed(term, result);
        s.nav_search.sel = 0;
        items
    } else {
        return changed;
    };
    if let Some(items) = images { s.want_images(&items); }
    true
}

pub enum Pick { Tab(Tab), Item(Item), Refresh, ClearCache, Developer, SignOut, Profile(String), CheckUpdates, WhatsNew, Settings }

/// One row of the palette.
pub struct Row { pub key: String, pub group: &'static str, pub label: String, pub info: String, pub image: Option<(String, String)>, pub hash: Option<String>, pub pick: Pick, pub enabled: bool }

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

/// The form both sides of a match are compared in: lowercase, folded, combining marks dropped.
fn normalize(s: &str) -> Vec<char> {
    s.chars()
        .flat_map(char::to_lowercase)
        .map(fold)
        .filter(|c| !matches!(*c as u32, 0x0300..=0x036F))
        .collect()
}

/// One greedy subsequence pass over already-normalized text: the score of matching every `needle`
/// character in order, or `None` if one is missing.
fn score_subsequence(h: &[char], n: &[char]) -> Option<i32> {
    if n.is_empty() { return Some(0); }
    if n.len() > h.len() { return None; }

    let (mut score, mut from, mut prev) = (0i32, 0usize, None::<usize>);
    for &want in n {
        let mut at = from;
        while at < h.len() && h[at] != want { at += 1; }
        if at == h.len() { return None; }
        from = at + 1;

        let boundary = at == 0 || !h[at - 1].is_alphanumeric();
        let mut s = 8;
        if at == 0 { s += 40; } else if boundary { s += 18; }
        match prev {
            Some(p) if p + 1 == at => s += 24,
            Some(p) => s -= ((at - p - 1).min(8) as i32) * 3,
            None if at > 0 => s -= (at.min(8) as i32) * 4,
            None => {}
        }
        score += s;
        prev = Some(at);
    }

    // Prefer an exact or contiguous match over one spread across the title, and a tighter title
    // over a longer one that happens to contain the same letters.
    if h.len() == n.len() && h == n { score += 60; }
    else if h.starts_with(n) { score += 36; }
    else if h.windows(n.len()).any(|w| w == n) { score += 18; }
    score -= (h.len().saturating_sub(n.len()).min(40) / 4) as i32;
    Some(score)
}

/// What one typo costs, in score: enough that a genuine match for the same query comes first.
const TYPO_PENALTY: i32 = 150;

/// The forgiving pass, tried only when the plain subsequence fails: one slip of the finger.
/// Either two adjacent characters arrive swapped ("mdoern" for "modern"), or one character is
/// wrong or extra ("moddern"), which dropping it repairs in both cases. Each candidate is scored
/// like a normal match and then penalized, capped at zero so a repaired typo never outranks a
/// plain one; the best repair wins.
fn score_typo(h: &[char], n: &[char]) -> Option<i32> {
    // A slip on a one- or two-letter query would erase most of it and match half the library.
    if n.len() < 3 || h.len() + 1 < n.len() { return None; }
    let mut best: Option<i32> = None;
    let mut consider = |s: i32| {
        let s = (s - TYPO_PENALTY).min(0);
        best = Some(best.map_or(s, |b| b.max(s)));
    };
    for i in 0..n.len() - 1 {
        if n[i] == n[i + 1] { continue; }
        let mut swapped = n.to_vec();
        swapped.swap(i, i + 1);
        if let Some(s) = score_subsequence(h, &swapped).filter(|s| *s > 40) { consider(s); }
    }
    for i in 0..n.len() {
        let mut dropped = n.to_vec();
        dropped.remove(i);
        if let Some(s) = score_subsequence(h, &dropped).filter(|s| *s > 40) { consider(s); }
    }
    best
}

/// How well `needle` matches `haystack`, higher is better, `None` when it doesn't. Case- and
/// diacritic-insensitive, and a *subsequence*: characters in order with gaps allowed, so "leo"
/// finds "Léo", "letitia" finds "Laetitia" and "mdfly" finds "Modern Family". Bonuses for a prefix
/// match, matches at word boundaries and consecutive runs; penalties for gaps and leading skips.
/// The greedy pass is linear in the haystack per needle character; only if it fails does the
/// typo pass run, so ordinary matches stay cheap and rank ahead of repaired ones.
pub(crate) fn fuzzy_score(haystack: &str, needle: &str) -> Option<i32> {
    let h = normalize(haystack);
    let n = normalize(needle);
    if n.is_empty() { return Some(0); }
    score_subsequence(&h, &n).or_else(|| score_typo(&h, &n))
}

/// Score tiers keep the ranking legible: a title match beats a year match, which beats a kind
/// ("movie", "show") match, which beats a server-only suggestion.
const TITLE_TIER: i32 = 10_000;
const YEAR_TIER: i32 = 2_000;
const KIND_TIER: i32 = 1_000;
const SERVER_TIER: i32 = 100;

fn kind_words(kind: &str) -> &'static str {
    match kind { "Movie" => "movie film", "Series" => "show series tv", _ => "" }
}

/// How well a movie or show matches `q`: title (or original title), then year, then kind.
fn item_score(it: &Item, q: &str) -> Option<i32> {
    if let Some(s) = fuzzy_score(&it.title, q) { return Some(TITLE_TIER + s); }
    if !it.original.is_empty() && let Some(s) = fuzzy_score(&it.original, q) { return Some(TITLE_TIER + s - 24); }
    if !it.year.is_empty() && let Some(s) = fuzzy_score(&it.year, q) { return Some(YEAR_TIER + s.min(400)); }
    let kinds = kind_words(&it.kind);
    if !kinds.is_empty() && let Some(s) = fuzzy_score(kinds, q).filter(|s| *s >= 40) { return Some(KIND_TIER + s.min(400)); }
    None
}

/// A hit only the server knows (Jellyfin matched an actor, say, or its index is wider): keep it,
/// low, scored by how well its title fits or whether it plainly contains the query.
fn server_score(it: &Item, q: &str) -> i32 {
    let contains = !q.is_empty() && it.title.to_lowercase().contains(q);
    SERVER_TIER + fuzzy_score(&it.title, q).map_or(0, |s| (s / 8).clamp(0, 80)) + i32::from(contains) * 30
}

/// Best first, then by title: the one order both search surfaces use.
fn sort_matches(found: &mut [(i32, Item)]) {
    found.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.title.to_lowercase().cmp(&b.1.title.to_lowercase())));
}

/// What's already known locally matching `q`: the library index, then anything loaded (Home
/// rows, grids, opened items), best matches first.
fn local_matches(s: &State, q: &str) -> Vec<(i32, Item)> {
    let mut seen = HashSet::new();
    let home = match &s.home { Some(Load::Ready(rows)) => rows.iter().flat_map(|r| r.1.iter()).collect::<Vec<_>>(), _ => vec![] };
    let grids = s.grids.values().filter_map(|g| match g { Load::Ready(g) => Some(g.items.iter()), _ => None }).flatten();
    let mut found: Vec<(i32, Item)> = s.index.iter().chain(grids).chain(home)
        .filter(|it| it.kind == "Movie" || it.kind == "Series")
        .filter_map(|it| Some((item_score(it, q)?, it.clone())))
        .filter(|(_, it)| seen.insert(it.id.clone()))
        .collect();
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

/// What's downloaded matching `q`, best matches first, fuzzily like the online index (title, year,
/// kind). Offline, this is the whole search index: no server request is made.
#[cfg(not(any(target_arch = "wasm32", target_os = "ios")))]
fn downloaded_matches(s: &State, q: &str) -> Vec<(i32, Item)> {
    let mut found: Vec<(i32, Item)> = downloaded_items(s).into_iter()
        .filter_map(|it| Some((item_score(&it, q)?, it)))
        .collect();
    sort_matches(&mut found);
    found
}

/// The movies and shows matching `q`: local matches at once, the server's extra answers after
/// them when they land, so what's shown keeps its place. The same rows feed both searches.
/// Offline, only downloaded titles are asked (`downloaded_matches`), never the server.
fn item_rows(s: &State, q: &str, hits: &Option<Result<Vec<Item>, String>>) -> Vec<Row> {
    // Offline, only downloaded titles are asked (`downloaded_matches`), never the server. The
    // web build has no downloads and never goes offline.
    #[cfg(not(any(target_arch = "wasm32", target_os = "ios")))]
    let mut items = if s.offline { downloaded_matches(s, q) } else { local_matches(s, q) };
    #[cfg(any(target_arch = "wasm32", target_os = "ios"))]
    let mut items = local_matches(s, q);
    if !s.offline && let Some(Ok(hits)) = hits {
        let have: HashSet<String> = items.iter().map(|(_, i)| i.id.clone()).collect();
        for h in hits {
            if have.contains(&h.id) || (h.kind != "Movie" && h.kind != "Series") { continue; }
            items.push((server_score(h, q), h.clone()));
        }
    }
    sort_matches(&mut items);
    let mut out = Vec::new();
    for (group, kind, what) in [("Movies", "Movie", "Movie"), ("Shows", "Series", "Show")] {
        for (_, it) in items.iter().filter(|(_, i)| i.kind == kind).take(6) {
            let info = if it.year.is_empty() { what.to_string() } else { format!("{} · {what}", it.year) };
            out.push(Row { key: format!("item/{}", it.id), group, label: it.title.clone(), info, image: it.image.clone(),
                hash: it.image_hash.clone(), pick: Pick::Item(it.clone()), enabled: true });
        }
    }
    out
}

/// Commands first when the query names them (all of them when it's empty), then movies and
/// shows from the shared search.
pub fn palette_results(s: &State) -> Vec<Row> {
    let Some(p) = &s.palette else { return vec![] };
    let q = p.search.term().to_lowercase();
    if p.page == PalettePage::Developer { return developer_rows(&q); }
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
        for (label, pick) in [("Refresh", Pick::Refresh), ("Clear Cache", Pick::ClearCache)] {
            if let Some(score) = fuzzy_score(label, &q) { ranked.push((score, label, pick)); }
        }
    }
    if !q.is_empty() {
        ranked.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(b.1)));
    }
    for (_, label, pick) in ranked {
        let info = match &pick {
            Pick::Tab(_) => "Page".to_owned(),
            Pick::CheckUpdates if updates => s.updates.info(),
            Pick::CheckUpdates => "No update feed".to_owned(),
            Pick::WhatsNew => "Release notes".to_owned(),
            Pick::Settings => "Accounts".to_owned(),
            Pick::Developer => "Refresh, clear cache".to_owned(),
            Pick::Refresh | Pick::ClearCache => "Developer Tools".to_owned(),
            _ => "Command".to_owned(),
        };
        // The update row still says what it would do, dimmed, when no feed is configured.
        let enabled = !matches!(pick, Pick::CheckUpdates) || updates;
        out.push(Row { key: format!("cmd/{label}"), group: "Go to", label: label.into(), info, image: None, hash: None, pick, enabled });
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
    for (_, _, p) in found {
        let current = me == Some(p.user_id.as_str()) || (me.is_none() && s.profiles.active() == Some(p.user_id.as_str()));
        out.push(Row {
            key: format!("profile/{}", p.user_id), group: "Profiles", label: p.name.clone(),
            info: if current { "Current profile" } else { "Profile" }.into(),
            image: None, hash: None, pick: Pick::Profile(p.user_id.clone()), enabled: true,
        });
    }
    if q.chars().count() < MIN_QUERY { return out; }
    out.extend(item_rows(s, &q, &p.search.hits));
    out
}

/// The Developer Tools page's rows: Refresh and Clear Cache, filtered by the query while the
/// palette sits on that page.
fn developer_rows(q: &str) -> Vec<Row> {
    let rows = [
        ("Refresh", "Refetch this page", "dev/refresh", Pick::Refresh),
        ("Clear Cache", "Image and API caches", "dev/clear-cache", Pick::ClearCache),
    ];
    rows.into_iter()
        .filter(|(label, _, _, _)| q.is_empty() || fuzzy_score(label, q).is_some())
        .map(|(label, info, key, pick)| Row {
            key: key.into(), group: "Developer Tools", label: label.into(), info: info.into(),
            image: None, hash: None, pick, enabled: true,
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
        Pick::SignOut => sign_out(s),
        // The same path the account menu takes, so the palette closes over a normal switch.
        Pick::Profile(id) => profiles::switch(s, &id, Some(tx)),
        Pick::WhatsNew => changelog::open(s),
        Pick::Settings => settings::open_on(s, settings::Section::Accounts, Some(tx)),
        Pick::Developer | Pick::CheckUpdates => {}
    }
    let _ = tx;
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

/// App keys: ⌘K (palette), ⌘F (titlebar search), ⌘1–4 (pages), then the player's. Plain keys
/// belong to a focused text field, so typing never reaches the app's shortcuts.
fn on_key(s: &mut State, ev: &rune::KeyEvent, tx: &mut rune::Tx) -> bool {
    // The "What's new" sheet is modal: its Continue button and Escape handle the keys, and no app
    // shortcut (⌘K, a page jump) should reach the page under it.
    if s.whats_new.is_some() && !tx.text_focused() { return false; }
    // The third-party notices dialog is modal too; its surface owns Escape and the backdrop.
    if s.settings.notices && !tx.text_focused() { return false; }
    match ev.key {
        rune::Key::Command('k') => { toggle_palette(s, tx); return true; }
        // ⌘, opens Settings from anywhere in the signed-in app.
        rune::Key::Command(',') if s.session.is_some() && s.playing.is_none() && s.whats_new.is_none() => {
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
    if tx.text_focused() { return false; }
    // Settings' Back: Escape and ⌘[ leave it, exactly as they leave a detail page. A focused
    // field keeps its own Escape (the search, a card's rename), and an open card menu closes
    // first.
    if s.screen == Screen::Settings && s.menu.is_none()
        && matches!(ev.key, rune::Key::Escape | rune::Key::Command('[')) {
        settings::close(s);
        tx.animated();
        return true;
    }
    match ev.key {
        // ⌘[ goes back: out of the player, else off the detail page.
        rune::Key::Command('[') if s.playing.is_some() => { playback::stop(s, Some(tx)); return true; }
        rune::Key::Command('[') if s.detail.is_some() => { close_detail(s); return true; }
        rune::Key::Command(c @ '1'..='4') if s.screen == Screen::Main && s.playing.is_none() => {
            // The page shortcuts, in the nav's order. The web build has no Downloads page, so
            // its ⌘4 has nothing to open and falls through.
            if let Some(tab) = TAB_SHORTCUTS.get((c as u8 - b'1') as usize) { open_tab(s, *tab); return true; }
        }
        _ => {}
    }
    playback::on_key(s, ev, tx)
}

// ── Headless scenes: sign in to the test server inline so `--snap` shows real data ────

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

fn run_app() {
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
            s.init_image_cache(waker);
            // The About page's icon: decoded once, at the size it shows at. A headless run waits
            // for it so a snapshot never catches the placeholder.
            let icon = s.image_cache(None).load_scaled(include_bytes!("../macos/AppIcon-1024.png").as_slice(), 92.0, scale());
            #[cfg(not(target_arch = "wasm32"))]
            let _ = icon.wait();
            s.app_icon = Some(icon);
            s.start_image_pool();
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
            ("movies", |s| { scene_session(s); open_tab(s, Tab::Movies); }),
            ("shows", |s| { scene_session(s); open_tab(s, Tab::Shows); }),
            ("detail-movie", |s| {
                scene_session(s);
                open_tab(s, Tab::Movies);
                let f9 = match s.grids.values().next() { Some(Load::Ready(g)) => g.items.iter().find(|i| i.title == "F9").cloned(), _ => None };
                if let Some(it) = f9 { open_item(s, &it, None); }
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
                s.detail = Some(Detail {
                    id: id.into(), info: Load::Ready(info), partial: false,
                    seasons: Some(Load::Ready(seasons)), season: Some(season), prev_season: None,
                    overview_open: false, season_dir: 1.0, want_season: None,
                    episodes: episodes_by_season, similar: Load::Ready(Vec::new()), from: None,
                });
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
        ],
        ..AppSpec::new(APP_NAME, (1100.0, 760.0), || unreachable!(), view::view)
    };
    // Draw the top nav as the titlebar: the traffic lights sit over it and the nav keeps clear
    // of them through `Cx::chrome_insets`. `APPEARANCE` also pins the native appearance, so the
    // titlebar, traffic lights and native menus share the palette the view draws with.
    let app = App::new(spec).color_scheme(APPEARANCE).titlebar(rune::Titlebar::new(view::BAR_H));
    let handle = app.handle();
    let ready = handle.clone();
    app.init(move || State::new(Some(handle)))
        // After the first frame: load (or revalidate) the current page, leaving open overlays be.
        .on_ready(move |_| ready.update(|s, _| {
            profiles::want_avatars(s);
            if s.screen == Screen::Main {
                match s.tab { Tab::Home => load_home(s, false), _ => load_libs(s, false) }
                load_index(s);
            }
        }))
        // Coming back to the window from another app: offline, ask at once whether the server is
        // back; online, Home may have changed underneath (resume points, newly added titles).
        // Coalesced by `refresh_home`, and ignored while a detail page or the player covers Home.
        .on_focus(|s, focused, tx| {
            if !focused { return; }
            if s.offline { tx.animated(); check_now(s); } else { refresh_home(s) }
        })
        .run();
}
// ── Entry points ─────────────────────────────────────────────────────────────────────

/// Native entry: `main.rs` calls this.
#[cfg(not(target_arch = "wasm32"))]
pub fn start() { run_app(); }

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
    use super::fuzzy_score;

    #[test]
    fn accents_fold() {
        for (name, query) in [("Léo", "leo"), ("José", "jose"), ("Café", "cafe"), ("Amélie", "amelie"), ("Łukasz", "lukasz")] {
            assert!(fuzzy_score(name, query).is_some(), "{query:?} should find {name:?}");
        }
    }

    #[test]
    fn subsequence_skips_letters() {
        for (name, query) in [("Laetitia", "letitia"), ("Modern Family", "mdfly"), ("Gilmore Girls", "gg")] {
            assert!(fuzzy_score(name, query).is_some(), "{query:?} should find {name:?}");
        }
    }

    #[test]
    fn one_typo_is_repaired() {
        for (name, query) in [("Modern", "mdoern"), ("Modern Family", "moddern"), ("Laetitia", "aletitia")] {
            assert!(fuzzy_score(name, query).is_some(), "{query:?} should still find {name:?}");
        }
    }

    #[test]
    fn genuine_matches_rank_above_typos() {
        let exact = fuzzy_score("Modern", "modern").unwrap();
        let typo = fuzzy_score("Modern", "mdoern").unwrap();
        assert!(exact > typo, "exact {exact} should beat typo {typo}");
    }

    #[test]
    fn no_typo_pass_on_short_or_absent() {
        assert_eq!(fuzzy_score("Modern", "mz"), None);
        assert_eq!(fuzzy_score("Modern Family", "zzz"), None);
        assert_eq!(fuzzy_score("Modern", ""), Some(0));
    }
}
