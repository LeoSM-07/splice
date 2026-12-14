//! Downloads and offline playback.
//!
//! The original file is downloaded as is (`/Videos/{id}/stream?static=true`, no conversion;
//! mpv plays anything), into `downloads/<server+user>/` under the support directory:
//!
//! - `index.json`: what's downloaded or on its way (`Entry`), with what the Downloads page and
//!   the player need offline (titles, numbers, image tags, the media source, the local resume).
//! - `<id>.<ext>` once complete, `<id>.<ext>.part` while downloading. A `.part` file's length
//!   is where the download resumes (HTTP `Range`), after a pause, a failure or a relaunch.
//! - `<id>.<index>.<lang>.<ext>`: external text subtitles, fetched first (they're small).
//! - `pending.json`: playback positions reached while the server was unreachable, reported
//!   (Playing, then Stopped) once it's back.
//!
//! Artwork for downloaded items is copied to `downloads/art/<blake3(url)>`, outside the image
//! cache's size cap, and the image loaders fall back to it.
//!
//! Two downloads run at once, each on its own thread; the rest wait in order. Workers post
//! progress to the UI thread at most four times a second.

use crate::api::{self, Episode, Info, Season, Session};
use crate::State;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::io::{Read, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const CONCURRENT: usize = 2;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Status { Queued, Downloading, Paused, Failed, Done }

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Entry {
    pub id: String,
    /// "Movie" or "Episode".
    pub kind: String,
    /// The movie's title, or the episode's.
    pub title: String,
    pub series_id: Option<String>,
    pub series: String,
    pub season_id: Option<String>,
    pub season: Option<u64>,
    pub number: Option<u64>,
    pub year: String,
    pub runtime: Option<String>,
    pub overview: String,
    /// The movie's or the series' poster; an episode's still.
    pub poster: Option<(String, String)>,
    pub still: Option<(String, String)>,
    pub backdrop: Option<(String, String)>,
    pub logo: Option<(String, String)>,
    pub file: Option<String>,
    pub media_source_id: Option<String>,
    pub subs: Vec<String>,
    pub total: u64,
    pub done: u64,
    pub status: Status,
    pub error: Option<String>,
    /// Seconds, where local playback last stopped.
    pub resume: f64,
    pub added: u64,
    /// Artwork URLs copied for offline use.
    #[serde(default)]
    pub art: Vec<String>,
}

impl Entry {
    pub fn fraction(&self) -> f64 {
        if self.status == Status::Done { 1.0 } else if self.total > 0 { (self.done as f64 / self.total as f64).min(1.0) } else { 0.0 }
    }
    /// "S1:E2" for an episode.
    pub fn code(&self) -> String {
        match (self.season, self.number) {
            (Some(a), Some(b)) => format!("S{a}:E{b}"),
            (_, Some(b)) => format!("E{b}"),
            _ => String::new(),
        }
    }
}

/// A playback position reached offline, waiting to be reported.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Pending { pub item_id: String, pub media_source_id: String, pub ticks: i64, pub at: u64 }

/// The delete confirmation, while it's open.
pub struct Confirm { pub ids: Vec<String>, pub title: String, pub detail: String }

#[derive(Default)]
pub struct Downloads {
    dir: Option<PathBuf>,
    pub entries: Vec<Entry>,
    /// Bytes per second, for those downloading.
    pub speed: HashMap<String, f64>,
    /// Running workers: a token (stale messages are dropped) and their stop flag.
    running: HashMap<String, (u64, Arc<AtomicBool>)>,
    pub pending: Vec<Pending>,
    pub confirm: Option<Confirm>,
    /// The manual Refresh (offline) is waiting for the server's answer.
    pub checking: bool,
    last_save: Option<Instant>,
    flushing: bool,
}

impl Downloads {
    pub fn get(&self, id: &str) -> Option<&Entry> { self.entries.iter().find(|e| e.id == id) }
    fn get_mut(&mut self, id: &str) -> Option<&mut Entry> { self.entries.iter_mut().find(|e| e.id == id) }

    /// A download is queued or writing: an update must not restart the app under it.
    pub fn working(&self) -> bool {
        !self.running.is_empty() || self.entries.iter().any(|e| matches!(e.status, Status::Queued | Status::Downloading))
    }

    /// The complete file on disk, for a finished download.
    pub fn file(&self, id: &str) -> Option<PathBuf> {
        let e = self.get(id).filter(|e| e.status == Status::Done)?;
        let path = self.dir.as_ref()?.join(e.file.as_ref()?);
        path.exists().then_some(path)
    }

    pub fn disk_bytes(&self) -> u64 { self.entries.iter().map(|e| if e.status == Status::Done { e.total } else { e.done }).sum() }

    fn save(&mut self) {
        self.last_save = Some(Instant::now());
        let Some(dir) = &self.dir else { return };
        let _ = std::fs::create_dir_all(dir);
        write_atomic(&dir.join("index.json"), &serde_json::to_vec_pretty(&self.entries).unwrap_or_default());
        write_atomic(&dir.join("pending.json"), &serde_json::to_vec_pretty(&self.pending).unwrap_or_default());
    }

    /// Progress is saved every few seconds at most (the `.part` file's length is the truth).
    fn save_soon(&mut self) {
        if self.last_save.is_none_or(|t| t.elapsed() > Duration::from_secs(5)) { self.save(); }
    }

    fn stop(&mut self, id: &str) {
        if let Some((_, flag)) = self.running.remove(id) { flag.store(true, Ordering::Relaxed); }
        self.speed.remove(id);
    }
}

fn write_atomic(path: &std::path::Path, bytes: &[u8]) {
    let tmp = path.with_extension(format!("tmp{}", std::process::id()));
    if std::fs::write(&tmp, bytes).is_ok() { let _ = std::fs::rename(tmp, path); }
}

fn now() -> u64 { std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0) }

fn root() -> PathBuf { api::support_dir().join("downloads") }

/// Shows the downloads folder in Finder, creating it first so there's always something to show.
pub fn reveal_in_finder() {
    let dir = root();
    let _ = std::fs::create_dir_all(&dir);
    let _ = std::process::Command::new("open").arg(dir).spawn();
}

fn user_dir(s: &Session) -> PathBuf {
    let id = blake3::hash(format!("{}\n{}", s.server, s.user_id).as_bytes()).to_hex();
    root().join(&id[..16])
}

fn art_path(url: &str) -> PathBuf { root().join("art").join(blake3::hash(url.as_bytes()).to_hex().as_str()) }

/// Saved artwork for `url`, when it belongs to a download.
pub fn art_get(url: &str) -> Option<Vec<u8>> { std::fs::read(art_path(url)).ok() }

// ── Offline ───────────────────────────────────────────────────────────────────────────

static OFFLINE: AtomicBool = AtomicBool::new(false);
/// One probe at a time: the retry loop and the manual Refresh never overlap.
static PROBING: AtomicBool = AtomicBool::new(false);
static SERVER: Mutex<String> = Mutex::new(String::new());

/// Notes whether the server answers. Going offline swaps the app to its offline shell (Downloads
/// only, where the person was kept for coming back); coming back online restores the full app,
/// reports what was watched offline, restarts queued downloads and refreshes the page.
pub fn set_offline(s: &mut State, offline: bool) {
    // Only the signed-in main screen has a shell to swap; a failed sign-in on the login screen
    // must not arm offline mode for a later, successful one.
    if offline && s.screen != crate::Screen::Main { return; }
    if s.offline == offline { return; }
    s.offline = offline;
    OFFLINE.store(offline, Ordering::Relaxed);
    if api::env_os("SPLICE_DEBUG").is_some() { eprintln!("splice: offline={offline}"); }
    if offline {
        crate::toast::dropped(s);
        // The offline shell: Downloads is the only page. Remember where to return to, and fold
        // whatever overlay was open (a detail page, a search) so no server-backed page shows.
        s.offline_return = (s.tab != crate::Tab::Downloads).then_some(s.tab);
        s.tab = crate::Tab::Downloads;
        crate::plaque_close(s);
        s.palette = None;
        s.nav_search.open = false;
        s.nav_search.search.waiting = false;
        s.nav_search.search.hits = None;
        s.nav_search.search.hits_term.clear();
        s.search.cancel();
        // Card and download menus act on the server; the shell starts them closed.
        s.menu = None;
        s.confirm_delete = None;
        s.dl.confirm = None;
    } else {
        crate::toast::restored(s);
        s.dl.checking = false;
        // Restore the page the person was on when the connection dropped (Downloads if that was
        // already the page), with the full tab set back.
        s.tab = s.offline_return.take().unwrap_or(crate::Tab::Downloads);
        // A detail page opened while offline was built from the downloads; it goes back to the
        // server's seasons and episodes now that it can.
        if s.detail.is_some() { crate::reopen_detail(s); }
        flush(s);
        pump(s);
        crate::refresh(s);
    }
}

/// True while a probe is in flight (`check_now` and the retry loop share it).
fn probing() -> bool { PROBING.swap(true, Ordering::SeqCst) }

/// Asks the server right now (the manual Refresh, or the window regaining focus), showing the
/// badge's checking state until the answer lands. One check at a time; the answer always clears
/// the one-check gate, even if the profile changed while it was on its way.
pub fn check_now(s: &mut State) {
    if !s.offline || s.dl.checking { return; }
    let Some(session) = s.session.clone() else { return };
    if probing() { return; }
    s.dl.checking = true;
    let Some(h) = s.handle.clone() else {
        // Headless: ask inline.
        let back = api::check_server(&session.server).is_ok();
        PROBING.store(false, Ordering::SeqCst);
        s.dl.checking = false;
        if back { set_offline(s, false); }
        return;
    };
    std::thread::spawn(move || {
        let back = api::check_server(&session.server).is_ok();
        h.update(move |s, tx| {
            PROBING.store(false, Ordering::SeqCst);
            s.dl.checking = false;
            if back && s.offline {
                tx.animated();
                set_offline(s, false);
            }
        });
    });
}

/// While offline, asks the server every few seconds whether it's back.
pub fn start_probe(h: rune::AppHandle<State>) {
    std::thread::spawn(move || loop {
        std::thread::sleep(Duration::from_secs(4));
        if !OFFLINE.load(Ordering::Relaxed) { continue; }
        if probing() { continue; }
        let server = SERVER.lock().unwrap().clone();
        let back = !server.is_empty() && api::check_server(&server).is_ok();
        PROBING.store(false, Ordering::SeqCst);
        if back {
            // Animated, like any other background answer: Downloads gives way to the page the
            // person was on without a flash.
            h.update(|s, tx| { tx.animated(); set_offline(s, false); });
        }
    });
}

/// Reports positions reached offline: Playing then Stopped, as a short session would.
fn flush(s: &mut State) {
    if s.dl.pending.is_empty() || s.dl.flushing { return; }
    let Some(session) = s.session.clone() else { return };
    s.dl.flushing = true;
    let list = s.dl.pending.clone();
    s.run(move || {
        let mut sent = Vec::new();
        let mut unreachable = false;
        for p in list {
            let body = serde_json::json!({
                "ItemId": p.item_id, "MediaSourceId": p.media_source_id, "PositionTicks": p.ticks,
                "PlaySessionId": format!("splice-offline-{}", p.at), "PlayMethod": "DirectPlay", "CanSeek": true,
            });
            let ok = api::report(&session, "Playing", body.clone()).and_then(|_| api::report(&session, "Playing/Stopped", body));
            if api::env_os("SPLICE_DEBUG").is_some() { eprintln!("splice: offline report {} {} {:?}", p.item_id, p.ticks, ok); }
            match ok {
                Ok(()) => sent.push((p.item_id, p.at)),
                Err(e) if api::unreachable(&e) => { unreachable = true; break }
                Err(_) => sent.push((p.item_id, p.at)), // the server refused it: don't retry forever
            }
        }
        Ok((sent, unreachable))
    }, |s, r: Result<(Vec<(String, u64)>, bool), String>| {
        s.dl.flushing = false;
        let (sent, unreachable) = r.unwrap_or_default();
        // The probe sends them once the server answers again.
        if unreachable { set_offline(s, true); }
        if sent.is_empty() { return; }
        s.dl.pending.retain(|p| !sent.iter().any(|(id, at)| *id == p.item_id && *at == p.at));
        s.dl.save();
        crate::refresh_after_playback(s);
    });
}

// ── Lifecycle ─────────────────────────────────────────────────────────────────────────

/// Loads this server+user's downloads and continues any that were under way.
pub fn open(s: &mut State) {
    for (_, (_, flag)) in s.dl.running.drain() { flag.store(true, Ordering::Relaxed); }
    let Some(session) = s.session.clone() else { return };
    let dir = user_dir(&session);
    let read = |name: &str| std::fs::read(dir.join(name)).ok();
    let mut entries: Vec<Entry> = read("index.json").and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
    for e in &mut entries {
        if e.status == Status::Downloading { e.status = Status::Queued; }
        // The part file is the truth for how far a download got.
        if e.status != Status::Done && let Some(f) = &e.file {
            e.done = std::fs::metadata(dir.join(format!("{f}.part"))).map(|m| m.len()).unwrap_or(0);
        }
    }
    let pending = read("pending.json").and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
    s.dl = Downloads { dir: Some(dir), entries, pending, ..Default::default() };
    *SERVER.lock().unwrap() = session.server.clone();
    pump(s);
    flush(s);
}

/// Signing out (or switching servers) stops the workers (their files stay for the next sign-in).
pub fn close(s: &mut State) {
    for (_, (_, flag)) in s.dl.running.drain() { flag.store(true, Ordering::Relaxed); }
    s.dl = Downloads::default();
    s.offline = false;
    s.offline_return = None;
    crate::toast::clear(s);
    OFFLINE.store(false, Ordering::Relaxed);
    SERVER.lock().unwrap().clear();
}

fn blank(id: &str, kind: &str) -> Entry {
    Entry {
        id: id.into(), kind: kind.into(), title: String::new(), series_id: None, series: String::new(), season_id: None,
        season: None, number: None, year: String::new(), runtime: None, overview: String::new(), poster: None, still: None,
        backdrop: None, logo: None, file: None, media_source_id: None, subs: vec![], total: 0, done: 0,
        status: Status::Queued, error: None, resume: 0.0, added: now(), art: vec![],
    }
}

pub fn movie(info: &Info) -> Entry {
    Entry {
        title: info.title.clone(), year: info.year.clone(), runtime: info.runtime.clone(), overview: info.overview.clone(),
        poster: info.poster.clone(), backdrop: info.backdrop.clone(), logo: info.logo.clone(), resume: info.resume,
        ..blank(&info.id, "Movie")
    }
}

pub fn episode(series: &Info, season_id: Option<String>, e: &Episode) -> Entry {
    Entry {
        title: e.title.clone(), series_id: Some(series.id.clone()), series: series.title.clone(), season_id,
        season: e.season, number: e.number, year: series.year.clone(), runtime: e.runtime.clone(), overview: e.overview.clone(),
        poster: series.poster.clone(), still: e.still.clone(), backdrop: series.backdrop.clone(), logo: series.logo.clone(),
        resume: if e.played { 0.0 } else { e.resume },
        ..blank(&e.id, "Episode")
    }
}

// ── The offline detail page ───────────────────────────────────────────────────────────
//
// A show's page while offline is built from what was downloaded, never from the server or the
// episode cache: only its seasons that have a finished download, and inside them only those
// episodes. The entries carry everything a row needs (numbers, titles, runtime, still, resume).

/// The finished downloads of `series`, in playing order.
fn downloaded<'a>(s: &'a State, series: &'a str) -> impl Iterator<Item = &'a Entry> + 'a {
    s.dl.entries.iter()
        .filter(move |e| e.kind == "Episode" && e.status == Status::Done && e.series_id.as_deref() == Some(series))
}

/// A season's key on the offline page: the server's season id when the entry had one, else a
/// stable stand-in from its number (the picker only needs it to tell seasons apart).
fn season_key(e: &Entry) -> String {
    e.season_id.clone().unwrap_or_else(|| format!("season-{}", e.season.unwrap_or(0)))
}

/// The entry doesn't carry season names, so they're read from the number as Jellyfin names them.
fn season_name(e: &Entry) -> String {
    match e.season {
        Some(0) => "Specials".into(),
        Some(n) => format!("Season {n}"),
        None => "Episodes".into(),
    }
}

/// The seasons of `series` with at least one downloaded episode, in order. Empty when nothing
/// of the show was downloaded.
pub fn seasons(s: &State, series: &str) -> Vec<Season> {
    let mut list: Vec<(u64, Season)> = Vec::new();
    for e in downloaded(s, series) {
        let id = season_key(e);
        if list.iter().all(|(_, x)| x.id != id) {
            list.push((e.season.unwrap_or(0), Season { id, name: season_name(e) }));
        }
    }
    list.sort_by_key(|(n, _)| *n);
    list.into_iter().map(|(_, x)| x).collect()
}

/// One season's downloaded episodes of `series`, in order.
pub fn episodes(s: &State, series: &str, season: &str) -> Vec<Episode> {
    let mut list: Vec<&Entry> = downloaded(s, series).filter(|e| season_key(e) == season).collect();
    list.sort_by_key(|e| e.number.unwrap_or(0));
    list.into_iter().map(|e| Episode {
        id: e.id.clone(), number: e.number,
        title: if e.title.is_empty() { e.code() } else { e.title.clone() },
        runtime: e.runtime.clone(), overview: e.overview.clone(), still: e.still.clone(),
        played: false, progress: None, resume: e.resume, season: e.season,
        favorite: false, can_delete: false, still_hash: None,
    }).collect()
}

// ── Actions ───────────────────────────────────────────────────────────────────────────

/// Queues `new` (paused or failed ones already there continue), and copies their artwork.
pub fn add(s: &mut State, new: Vec<Entry>) {
    let mut art = Vec::new();
    for mut e in new {
        match s.dl.get_mut(&e.id) {
            Some(old) => if matches!(old.status, Status::Paused | Status::Failed) { old.status = Status::Queued; old.error = None; },
            None => {
                e.art = [s.poster_url(e.poster.as_ref()), s.still_url(e.still.as_ref()), s.backdrop_low_url(e.backdrop.as_ref()),
                    s.backdrop_url(e.backdrop.as_ref()), s.logo_url(e.logo.as_ref())].into_iter().flatten().collect();
                art.extend(e.art.iter().cloned());
                s.dl.entries.push(e);
            }
        }
    }
    s.dl.save();
    if !art.is_empty() {
        std::thread::spawn(move || for url in art {
            let path = art_path(&url);
            if path.exists() { continue; }
            if let Some(b) = crate::cache::image_get(&url).or_else(|| api::bytes(&url).ok()) {
                let _ = std::fs::create_dir_all(path.parent().unwrap());
                write_atomic(&path, &b);
            }
        });
    }
    pump(s);
}

pub fn pause(s: &mut State, id: &str) {
    s.dl.stop(id);
    if let Some(e) = s.dl.get_mut(id) && matches!(e.status, Status::Queued | Status::Downloading) { e.status = Status::Paused; }
    s.dl.save();
    pump(s);
}

pub fn resume(s: &mut State, id: &str) {
    if let Some(e) = s.dl.get_mut(id) && matches!(e.status, Status::Paused | Status::Failed) {
        e.status = Status::Queued;
        e.error = None;
    }
    s.dl.save();
    pump(s);
}

/// Opens the confirmation before deleting `ids`.
pub fn ask_delete(s: &mut State, ids: Vec<String>, title: String) {
    let done = ids.iter().filter(|id| s.dl.get(id).is_some_and(|e| e.status == Status::Done)).count();
    let detail = if done == 0 { "The partly downloaded file will be removed.".into() }
        else if ids.len() == 1 { "It will be removed from this Mac. You can download it again later.".into() }
        else { format!("{} files will be removed from this Mac. You can download them again later.", ids.len()) };
    s.dl.confirm = Some(Confirm { ids, title, detail });
}

pub fn delete(s: &mut State, ids: &[String]) {
    s.dl.confirm = None;
    let dir = s.dl.dir.clone();
    for id in ids {
        s.dl.stop(id);
        let Some(pos) = s.dl.entries.iter().position(|e| &e.id == id) else { continue };
        let e = s.dl.entries.remove(pos);
        if let Some(dir) = &dir {
            let mut files: Vec<String> = e.subs.clone();
            if let Some(f) = &e.file { files.push(f.clone()); files.push(format!("{f}.part")); }
            for f in files { let _ = std::fs::remove_file(dir.join(f)); }
        }
        let kept: HashSet<&String> = s.dl.entries.iter().flat_map(|e| e.art.iter()).collect();
        for url in e.art.iter().filter(|u| !kept.contains(u)) { let _ = std::fs::remove_file(art_path(url)); }
    }
    s.dl.save();
    pump(s);
}

/// Starts queued downloads while fewer than two run.
pub fn pump(s: &mut State) {
    if s.offline || s.handle.is_none() || s.sync { return; }
    while s.dl.running.len() < CONCURRENT {
        let Some(id) = s.dl.entries.iter().find(|e| e.status == Status::Queued && !s.dl.running.contains_key(&e.id)).map(|e| e.id.clone()) else { break };
        start(s, &id);
    }
}

static TOKEN: AtomicU64 = AtomicU64::new(1);

enum Msg {
    Meta { file: String, media_source_id: String, total: u64, subs: Vec<String> },
    Progress { done: u64, total: u64, speed: f64 },
    Finished,
    Failed { error: String, offline: bool },
}

fn start(s: &mut State, id: &str) {
    let (Some(session), Some(dir), Some(h)) = (s.session.clone(), s.dl.dir.clone(), s.handle.clone()) else { return };
    let Some(e) = s.dl.get_mut(id) else { return };
    e.status = Status::Downloading;
    e.error = None;
    let entry = e.clone();
    let token = TOKEN.fetch_add(1, Ordering::Relaxed);
    let flag = Arc::new(AtomicBool::new(false));
    s.dl.running.insert(id.to_string(), (token, flag.clone()));
    let id = id.to_string();
    std::thread::Builder::new().name("download".into()).spawn(move || {
        let send = |m: Msg| { let id = id.clone(); h.update(move |s, tx| on_msg(s, tx, &id, token, m)); };
        if let Err((error, offline)) = work(&session, &dir, entry, &flag, &send) {
            if !flag.load(Ordering::Relaxed) { send(Msg::Failed { error, offline }); }
        }
    }).ok();
}

fn on_msg(s: &mut State, tx: &mut rune::Tx, id: &str, token: u64, m: Msg) {
    if s.dl.running.get(id).is_none_or(|(t, _)| *t != token) { return; }
    let Some(e) = s.dl.get_mut(id) else { return };
    match m {
        Msg::Meta { file, media_source_id, total, subs } => {
            e.file = Some(file);
            e.media_source_id = Some(media_source_id);
            e.total = total;
            e.subs = subs;
            s.dl.save();
        }
        Msg::Progress { done, total, speed } => {
            e.done = done;
            e.total = total;
            s.dl.speed.insert(id.to_string(), speed);
            s.dl.save_soon();
        }
        Msg::Finished => {
            e.status = Status::Done;
            e.done = e.total;
            s.dl.running.remove(id);
            s.dl.speed.remove(id);
            s.dl.save();
            pump(s);
        }
        Msg::Failed { error, offline } => {
            if offline { e.status = Status::Queued; } else { e.status = Status::Failed; e.error = Some(error); }
            s.dl.running.remove(id);
            s.dl.speed.remove(id);
            s.dl.save();
            if offline { tx.animated(); set_offline(s, true); } else { pump(s); }
        }
    }
}

/// Fetches the item's subtitles, then its file from where the `.part` file ends.
fn work(session: &Session, dir: &std::path::Path, entry: Entry, stop: &AtomicBool, send: &dyn Fn(Msg)) -> Result<(), (String, bool)> {
    let fail = |e: String| { let off = api::unreachable(&e); (e, off) };
    std::fs::create_dir_all(dir).map_err(|e| (e.to_string(), false))?;
    let (file, ms, mut total) = match (&entry.file, &entry.media_source_id) {
        (Some(f), Some(ms)) => (f.clone(), ms.clone(), entry.total),
        _ => {
            let src = api::source(session, &entry.id).map_err(fail)?;
            let file = format!("{}.{}", entry.id, src.ext);
            let mut subs = Vec::new();
            for (index, ext, lang) in &src.subs {
                let name = format!("{}.{index}.{lang}.{ext}", entry.id);
                let url = api::subtitle_url(session, &entry.id, &src.media_source_id, *index, ext);
                let got = api::download_agent().get(&url).set("Authorization", &api::auth_header(session)).call()
                    .map_err(|e| fail(api::describe_error(e)))
                    .and_then(|r| { let mut b = Vec::new(); r.into_reader().read_to_end(&mut b).map(|_| b).map_err(|e| (e.to_string(), true)) });
                if let Ok(b) = got { write_atomic(&dir.join(&name), &b); subs.push(name); }
            }
            send(Msg::Meta { file: file.clone(), media_source_id: src.media_source_id.clone(), total: src.size, subs });
            (file, src.media_source_id, src.size)
        }
    };
    let part = dir.join(format!("{file}.part"));
    let finish = |total: u64| -> Result<(), (String, bool)> {
        std::fs::rename(&part, dir.join(&file)).map_err(|e| (e.to_string(), false))?;
        send(Msg::Progress { done: total, total, speed: 0.0 });
        send(Msg::Finished);
        Ok(())
    };
    let mut have = std::fs::metadata(&part).map(|m| m.len()).unwrap_or(0);
    if total > 0 && have >= total { return finish(total); }
    let req = api::download_agent().get(&api::file_url(session, &entry.id, &ms))
        .set("Authorization", &api::auth_header(session))
        .set("Range", &format!("bytes={have}-"));
    let resp = match req.call() {
        Ok(r) => r,
        // Asked from the very end: it's all there.
        Err(ureq::Error::Status(416, _)) if have > 0 => return finish(have),
        Err(e) => return Err(fail(api::describe_error(e))),
    };
    let ranged = resp.status() == 206;
    if api::env_os("SPLICE_DEBUG").is_some() { eprintln!("splice: download {} from byte {have}: {}", entry.id, resp.status()); }
    if !ranged { have = 0; }
    let len: Option<u64> = resp.header("Content-Length").and_then(|v| v.parse().ok());
    if let Some(len) = len { total = have + len; }
    let mut out = std::fs::OpenOptions::new().create(true).append(ranged).write(true).truncate(!ranged).open(&part)
        .map_err(|e| (e.to_string(), false))?;
    let mut reader = resp.into_reader();
    let mut buf = vec![0u8; 256 * 1024];
    let (mut last, mut last_bytes, mut speed) = (Instant::now(), have, 0.0f64);
    loop {
        if stop.load(Ordering::Relaxed) { let _ = out.flush(); return Ok(()); }
        let n = match reader.read(&mut buf) {
            Ok(n) => n,
            // A stalled or dropped connection: try again when the server answers.
            Err(e) => { let _ = out.flush(); return Err((format!("Couldn't reach the server ({e})."), true)); }
        };
        if n == 0 { break; }
        out.write_all(&buf[..n]).map_err(|e| (format!("Couldn't save the file ({e})."), false))?;
        have += n as u64;
        let dt = last.elapsed().as_secs_f64();
        if dt >= 0.25 {
            let now = (have - last_bytes) as f64 / dt;
            speed = if speed == 0.0 { now } else { speed * 0.6 + now * 0.4 };
            send(Msg::Progress { done: have, total: total.max(have), speed });
            (last, last_bytes) = (Instant::now(), have);
        }
    }
    out.sync_all().ok();
    drop(out);
    if total > 0 && have < total { return Err(("The download stopped early; it will continue.".into(), true)); }
    if api::env_os("SPLICE_DEBUG").is_some() { eprintln!("splice: download {} complete, {have} bytes", entry.id); }
    finish(have)
}

// ── Playback ──────────────────────────────────────────────────────────────────────────

/// A finished download of `id`: (file path, media source, subtitle paths).
pub fn local(s: &State, id: &str) -> Option<(String, String, Vec<String>)> {
    let path = s.dl.file(id)?;
    let e = s.dl.get(id)?;
    let dir = s.dl.dir.as_ref()?;
    let subs = e.subs.iter().map(|f| dir.join(f)).filter(|p| p.exists()).map(|p| p.to_string_lossy().into_owned()).collect();
    Some((path.to_string_lossy().into_owned(), e.media_source_id.clone().unwrap_or_default(), subs))
}

/// Where to resume a downloaded item when a position from offline playback hasn't reached
/// the server yet (the server's resume point is older then).
pub fn resume_for(s: &State, id: &str) -> Option<f64> {
    s.dl.pending.iter().rev().find(|p| p.item_id == id).map(|p| p.ticks as f64 / 10_000_000.0)
}

/// Local playback stopped at `time` of `duration`: keep it with the download.
pub fn played(s: &mut State, id: &str, time: f64, duration: f64) {
    let Some(e) = s.dl.get_mut(id) else { return };
    e.resume = if duration > 0.0 && time > duration * 0.9 { 0.0 } else { time };
    s.dl.save();
}

/// The Stopped report for local playback didn't get through: send it when the server is back.
pub fn queue_report(s: &mut State, item_id: String, media_source_id: String, ticks: i64) {
    s.dl.pending.retain(|p| p.item_id != item_id);
    s.dl.pending.push(Pending { item_id, media_source_id, ticks, at: now() });
    s.dl.save();
    set_offline(s, true);
}

/// A later report got through: what was queued for the item is out of date.
pub fn reported(s: &mut State, item_id: &str) {
    let before = s.dl.pending.len();
    s.dl.pending.retain(|p| p.item_id != item_id);
    if s.dl.pending.len() != before { s.dl.save(); }
}

pub fn size(bytes: u64) -> String {
    let b = bytes as f64;
    if b >= 1e9 { format!("{:.1} GB", b / 1e9) } else if b >= 1e6 { format!("{:.0} MB", b / 1e6) } else if b >= 1e3 { format!("{:.0} KB", b / 1e3) } else { format!("{bytes} B") }
}
