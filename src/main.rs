mod api;
mod mpv;
mod playback;
mod player_view;
mod view;

use api::{Episode, Info, Item, Library, Season, Session};
use rune::{App, AppHandle, AppSpec, Image, ImageCache, TextEdit, Waker};
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, mpsc};

pub enum Load<T> { Loading, Ready(T), Failed(String) }

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Tab { Home, Movies, Shows }

#[derive(PartialEq, Eq)]
pub enum Screen { Server, Login, Main }

pub struct Grid { pub items: Vec<Item>, pub total: usize, pub more: Option<Load<()>> }

/// The open detail page: a movie or series, laid over the browse view (which stays mounted,
/// so its scroll position survives Back).
pub struct Detail {
    pub id: String,
    pub info: Load<Info>,
    pub seasons: Option<Load<Vec<Season>>>,
    pub season: Option<String>,
    /// Season to pick once seasons arrive (an episode opened from Home).
    want_season: Option<String>,
    pub episodes: HashMap<String, Load<Vec<Episode>>>,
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
    pub tab: Tab,
    pub home: Option<Load<Vec<(&'static str, Vec<Item>)>>>,
    pub libs: Option<Load<Vec<Library>>>,
    /// Picked library per kind ("movies" / "tvshows").
    pub picked: HashMap<&'static str, String>,
    pub grids: HashMap<String, Load<Grid>>,
    /// Per library: whether its grid's scroll viewport is within ~1.5 screens of the end.
    near_end: HashMap<String, bool>,
    pub detail: Option<Detail>,
    pub playing: Option<playback::Playing>,
    waker: Option<Waker>,
    pub images: HashMap<String, Image>,
    /// Bumped on sign-out so late answers from the old session are dropped.
    generation: u64,
    /// Headless scenes run network work inline instead of on threads.
    sync: bool,
    handle: Option<AppHandle<State>>,
    cache: Option<ImageCache>,
    image_jobs: Option<mpsc::Sender<(u64, String, String)>>,
    requested: HashSet<String>,
}

impl State {
    fn new(handle: Option<AppHandle<State>>) -> Self {
        let saved = api::load_session();
        let mut s = State {
            screen: Screen::Server,
            server_in: TextEdit::new(""),
            user_in: TextEdit::new(""),
            pass_in: TextEdit::new(""),
            busy: false,
            error: None,
            server: None,
            session: None,
            tab: Tab::Home,
            home: None,
            libs: None,
            picked: HashMap::new(),
            grids: HashMap::new(),
            near_end: HashMap::new(),
            detail: None,
            playing: None,
            waker: None,
            images: HashMap::new(),
            generation: 0,
            sync: handle.is_none(),
            handle,
            cache: None,
            image_jobs: None,
            requested: HashSet::new(),
        };
        if let Some(saved) = saved {
            s.server_in = TextEdit::new(&saved.server);
            s.server = Some((saved.server.clone(), saved.server_name.clone()));
            s.user_in = TextEdit::new(&saved.user_name);
            if saved.token.is_some() {
                s.session = Some(saved);
                s.screen = Screen::Main;
            } else {
                s.screen = Screen::Login;
            }
        }
        s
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
                std::thread::spawn(move || {
                    let r = work();
                    h.update(move |s, _| if s.generation == generation { done(s, r) });
                });
            }
            _ => done(self, work()),
        }
    }

    fn image_cache(&mut self, waker: Option<Waker>) -> &ImageCache {
        self.cache.get_or_insert_with(|| ImageCache::new(waker.unwrap_or_else(|| Arc::new(|| {}))))
    }

    /// Queues posters for `items` on a small fetch pool; each lands in `images` when decoded.
    fn want_images(&mut self, items: &[Item]) {
        let urls = items.iter().filter_map(|it| self.image_url("Primary", it.image.as_ref(), 300)).collect();
        self.want_urls(urls);
    }

    /// The URL an image is fetched from and keyed by in `images`.
    pub fn image_url(&self, kind: &str, image: Option<&(String, String)>, width: u32) -> Option<String> {
        Some(api::image_url(self.session.as_ref()?, kind, image?, width))
    }

    fn want_urls(&mut self, urls: Vec<String>) {
        for url in urls {
            let key = url.clone();
            if !self.requested.insert(key.clone()) { continue; }
            if self.sync {
                if let Ok(b) = api::bytes(&url) {
                    let img = self.image_cache(None).load(b);
                    let _ = img.wait();
                    self.images.insert(key, img);
                }
            } else if let Some(tx) = &self.image_jobs {
                let _ = tx.send((self.generation, key, url));
            }
        }
    }

    fn start_image_pool(&mut self) {
        let Some(h) = self.handle.clone() else { return };
        let (tx, rx) = mpsc::channel::<(u64, String, String)>();
        let rx = Arc::new(Mutex::new(rx));
        for _ in 0..6 {
            let (rx, h) = (rx.clone(), h.clone());
            std::thread::spawn(move || loop {
                let Ok((generation, key, url)) = rx.lock().unwrap().recv() else { return };
                let Ok(b) = api::bytes(&url) else { continue };
                h.update(move |s, _| {
                    if s.generation != generation { return; }
                    let img = s.image_cache(None).load(b);
                    s.images.insert(key, img);
                });
            });
        }
        self.image_jobs = Some(tx);
    }
}

// ── Actions ──────────────────────────────────────────────────────────────────────────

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
            Ok(session) => {
                api::save_session(&session);
                s.session = Some(session);
                s.pass_in = TextEdit::new("");
                s.screen = Screen::Main;
                open_tab(s, Tab::Home);
            }
            Err(e) => s.error = Some(e),
        }
    });
}

pub fn sign_out(s: &mut State) {
    playback::stop(s, None);
    let Some(mut session) = s.session.take() else { return };
    let old = session.clone();
    std::thread::spawn(move || api::sign_out(&old));
    session.token = None;
    api::save_session(&session);
    s.generation += 1;
    s.home = None;
    s.libs = None;
    s.grids.clear();
    s.near_end.clear();
    s.detail = None;
    s.picked.clear();
    s.images.clear();
    s.requested.clear();
    s.tab = Tab::Home;
    s.error = None;
    s.screen = Screen::Login;
}

pub fn change_server(s: &mut State) {
    s.error = None;
    s.screen = Screen::Server;
}

pub fn open_tab(s: &mut State, tab: Tab) {
    s.tab = tab;
    s.detail = None;
    let Some(session) = s.session.clone() else { return };
    match tab {
        Tab::Home => {
            if matches!(s.home, Some(Load::Ready(_)) | Some(Load::Loading)) { return; }
            s.home = Some(Load::Loading);
            s.run(move || api::home(&session), |s, r| {
                if let Ok(rows) = &r {
                    let all: Vec<Item> = rows.iter().flat_map(|r| r.1.iter().cloned()).collect();
                    s.want_images(&all);
                }
                s.home = Some(r.map_or_else(Load::Failed, Load::Ready));
            });
        }
        Tab::Movies | Tab::Shows => {
            match &s.libs {
                Some(Load::Ready(_)) => load_grid(s),
                Some(Load::Loading) => {}
                _ => {
                    s.libs = Some(Load::Loading);
                    s.run(move || api::libraries(&session), |s, r| {
                        s.libs = Some(r.map_or_else(Load::Failed, Load::Ready));
                        load_grid(s);
                    });
                }
            }
        }
    }
}

pub fn retry(s: &mut State) {
    match s.tab {
        Tab::Home => s.home = None,
        _ => {
            if matches!(s.libs, Some(Load::Failed(_))) { s.libs = None; }
            if let Some(lib) = current_library(s) {
                if matches!(s.grids.get(&lib.id), Some(Load::Failed(_))) { s.grids.remove(&lib.id); }
            }
        }
    }
    open_tab(s, s.tab);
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
    load_grid(s);
}

fn load_grid(s: &mut State) {
    let (Some(lib), Some(session)) = (current_library(s), s.session.clone()) else { return };
    if s.grids.contains_key(&lib.id) { return; }
    s.grids.insert(lib.id.clone(), Load::Loading);
    let id = lib.id.clone();
    s.run(move || api::library_page(&session, &lib, 0), move |s, r| {
        if let Ok((items, _)) = &r { s.want_images(items); }
        s.grids.insert(id.clone(), r.map_or_else(Load::Failed, |(items, total)| Load::Ready(Grid { items, total, more: None })));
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
    let (Some(lib), Some(session)) = (current_library(s), s.session.clone()) else { return };
    let Some(Load::Ready(g)) = s.grids.get_mut(&lib.id) else { return };
    // A failed page waits for its Retry press instead of refetching on every report.
    if matches!(g.more, Some(Load::Loading) | Some(Load::Failed(_))) || g.items.len() >= g.total { return; }
    g.more = Some(Load::Loading);
    let (start, id) = (g.items.len(), lib.id.clone());
    s.run(move || api::library_page(&session, &lib, start), move |s, r| {
        if let Ok((items, _)) = &r { s.want_images(items); }
        let Some(Load::Ready(g)) = s.grids.get_mut(&id) else { return };
        match r {
            Ok((items, total)) => {
                // Skip anything already shown if the library shifted between pages.
                let seen: HashSet<String> = g.items.iter().map(|i| i.id.clone()).collect();
                g.items.extend(items.into_iter().filter(|i| !seen.contains(&i.id)));
                g.total = if g.items.len() < total { total } else { g.items.len() };
                g.more = None;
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

/// Opens a card: movies and series as themselves, an episode or season as its series.
pub fn open_item(s: &mut State, it: &Item) {
    let (id, want_season) = match it.kind.as_str() {
        "Episode" => (it.series_id.clone().unwrap_or_else(|| it.id.clone()), it.season_id.clone()),
        "Season" => (it.series_id.clone().unwrap_or_else(|| it.id.clone()), Some(it.id.clone())),
        _ => (it.id.clone(), None),
    };
    let Some(session) = s.session.clone() else { return };
    s.detail = Some(Detail { id: id.clone(), info: Load::Loading, seasons: None, season: None, want_season, episodes: HashMap::new() });
    let fetch = id.clone();
    s.run(move || api::info(&session, &fetch), move |s, r| {
        if s.detail.as_ref().is_none_or(|d| d.id != id) { return; }
        let series = matches!(&r, Ok(i) if i.kind == "Series");
        if let Ok(i) = &r {
            let urls = [
                s.image_url("Backdrop", i.backdrop.as_ref(), 1600),
                s.image_url("Logo", i.logo.as_ref(), 800),
                s.image_url("Primary", i.poster.as_ref(), 300),
            ];
            s.want_urls(urls.into_iter().flatten().collect());
        }
        if let Some(d) = s.detail.as_mut() { d.info = r.map_or_else(Load::Failed, Load::Ready); }
        if series { load_seasons(s); }
    });
}

fn load_seasons(s: &mut State) {
    let (Some(d), Some(session)) = (s.detail.as_mut(), s.session.clone()) else { return };
    d.seasons = Some(Load::Loading);
    let id = d.id.clone();
    s.run({ let id = id.clone(); move || api::seasons(&session, &id) }, move |s, r| {
        let Some(d) = s.detail.as_mut().filter(|d| d.id == id) else { return };
        if let Ok(list) = &r {
            let want = d.want_season.take();
            d.season = list.iter().find(|x| Some(&x.id) == want.as_ref()).or(list.first()).map(|x| x.id.clone());
        }
        d.seasons = Some(r.map_or_else(Load::Failed, Load::Ready));
        if let Some(season) = s.detail.as_ref().and_then(|d| d.season.clone()) { pick_season(s, season); }
    });
}

pub fn pick_season(s: &mut State, season: String) {
    let (Some(d), Some(session)) = (s.detail.as_mut(), s.session.clone()) else { return };
    d.season = Some(season.clone());
    if matches!(d.episodes.get(&season), Some(Load::Ready(_) | Load::Loading)) { return; }
    d.episodes.insert(season.clone(), Load::Loading);
    let id = d.id.clone();
    s.run({ let (id, season) = (id.clone(), season.clone()); move || api::episodes(&session, &id, &season) }, move |s, r| {
        if let Ok(eps) = &r {
            let urls = eps.iter().filter_map(|e| s.image_url("Primary", e.still.as_ref(), 480)).collect();
            s.want_urls(urls);
        }
        let Some(d) = s.detail.as_mut().filter(|d| d.id == id) else { return };
        d.episodes.insert(season, r.map_or_else(Load::Failed, Load::Ready));
    });
}

pub fn retry_detail(s: &mut State) {
    let Some(d) = &s.detail else { return };
    let (info_failed, seasons_failed, id, season) =
        (matches!(d.info, Load::Failed(_)), matches!(d.seasons, Some(Load::Failed(_))), d.id.clone(), d.season.clone());
    if info_failed {
        let it = Item { id, kind: String::new(), series_id: None, season_id: None, title: String::new(), sub: String::new(), image: None };
        open_item(s, &it);
    } else if seasons_failed {
        load_seasons(s);
    } else if let Some(season) = season {
        if let Some(d) = s.detail.as_mut() { d.episodes.remove(&season); }
        pick_season(s, season);
    }
}

/// After the player closes: Continue Watching, Next Up and resume points have moved.
pub fn refresh_after_playback(s: &mut State) {
    s.home = None;
    let Some(d) = s.detail.as_ref() else {
        if s.tab == Tab::Home && s.playing.is_none() { open_tab(s, Tab::Home); }
        return;
    };
    let (id, season) = (d.id.clone(), d.season.clone());
    if let Some(session) = s.session.clone() {
        let fetch = id.clone();
        s.run(move || api::info(&session, &fetch), move |s, r| {
            if let (Some(d), Ok(info)) = (s.detail.as_mut().filter(|d| d.id == id), r) { d.info = Load::Ready(info); }
        });
    }
    if let Some(season) = season {
        if let Some(d) = s.detail.as_mut() { d.episodes.remove(&season); }
        pick_season(s, season);
    }
}

pub fn close_detail(s: &mut State) {
    s.detail = None;
}

// ── Headless scenes: sign in to the test server inline so `--snap` shows real data ────

fn scene_session(s: &mut State) {
    s.sync = true;
    let server = std::env::var("PLAYA_TEST_SERVER").unwrap_or_else(|_| "http://127.0.0.1:18097".into());
    s.server_in = TextEdit::new(&server);
    connect(s);
    s.user_in = TextEdit::new("leo");
    s.pass_in = TextEdit::new("pw");
    sign_in(s);
}

fn main() {
    let spec = AppSpec::<State> {
        min_size: Some((520.0, 400.0)),
        on_key: Some(playback::on_key),
        setup: Some(|s, waker| {
            s.waker = Some(waker.clone());
            s.image_cache(Some(waker));
            s.start_image_pool();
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
            ("movies", |s| { scene_session(s); open_tab(s, Tab::Movies); }),
            ("shows", |s| { scene_session(s); open_tab(s, Tab::Shows); }),
            ("detail-movie", |s| {
                scene_session(s);
                open_tab(s, Tab::Movies);
                let f9 = match s.grids.values().next() { Some(Load::Ready(g)) => g.items.iter().find(|i| i.title == "F9").cloned(), _ => None };
                if let Some(it) = f9 { open_item(s, &it); }
            }),
            ("detail-episode", |s| {
                scene_session(s);
                let ep = match &s.home { Some(Load::Ready(rows)) => rows[1].1.first().cloned(), _ => None };
                if let Some(it) = ep { open_item(s, &it); }
            }),
            // Plays the first Continue Watching item: run with --realtime and PLAYA_TEST_SILENT=1.
            ("play", |s| {
                scene_session(s);
                s.sync = false;
                // PLAYA_TEST_ITEM / PLAYA_TEST_START pick the item and start point.
                let first = match &s.home { Some(Load::Ready(rows)) => rows.iter().find_map(|r| r.1.first().cloned()), _ => None };
                let id = std::env::var("PLAYA_TEST_ITEM").ok().or(first.map(|i| i.id));
                let start = std::env::var("PLAYA_TEST_START").ok().and_then(|v| v.parse().ok()).unwrap_or(0.0);
                if let Some(id) = id { playback::play(s, id, "Test".into(), String::new(), start); }
            }),
            ("paged", |s| {
                scene_session(s);
                open_tab(s, Tab::Movies);
                if let Some(l) = libraries_for(s, Tab::Movies).into_iter().find(|l| l.name == "Movies") {
                    pick_library(s, l.id);
                }
                load_more(s);
            }),
        ],
        ..AppSpec::new("Playa", (1100.0, 760.0), || unreachable!(), view::view)
    };
    // Draw the top nav as the titlebar: the traffic lights sit over it and the nav keeps clear
    // of them through `Cx::chrome_insets`.
    let app = App::new(spec).titlebar(rune::Titlebar::new(56.0));
    let handle = app.handle();
    let ready = handle.clone();
    app.init(move || State::new(Some(handle)))
        .on_ready(move |_| ready.update(|s, _| if s.screen == Screen::Main { open_tab(s, s.tab) }))
        .run();
}
