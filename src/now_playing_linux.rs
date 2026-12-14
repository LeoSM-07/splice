//! Linux Now Playing: an MPRIS 2.2 player over the session D-Bus (`org.mpris.MediaPlayer2` and
//! `org.mpris.MediaPlayer2.Player`), plus display-sleep inhibition through Rune's process-wide
//! `KeepAwakeGuard`.
//!
//! Media keys and desktop media widgets (GNOME Shell, KDE Plasma, `playerctl`, lock screens)
//! speak MPRIS. The D-Bus worker runs on its own thread with `async-io`; if there is no session
//! bus (containers, headless runs, SSH without a session) setup fails quietly and every entry
//! point stays a no-op, so playback and the rest of the app never depend on it.

use super::Presentation;
use crate::State;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex};
use std::time::Instant;
use zbus::object_server::SignalEmitter;
use zbus::zvariant::{OwnedObjectPath, Value};

const BUS_NAME: &str = "org.mpris.MediaPlayer2.splice";
const PATH: &str = "/org/mpris/MediaPlayer2";
const PLAYER_IFACE: &str = "org.mpris.MediaPlayer2.Player";

static HANDLE: Mutex<Option<rune::AppHandle<State>>> = Mutex::new(None);

/// The state MPRIS property getters read, and the content of `PropertiesChanged` signals.
struct Props {
    status: &'static str,
    metadata: HashMap<String, Value<'static>>,
    rate: f64,
    can_go_next: bool,
    can_go_previous: bool,
    can_play: bool,
    can_pause: bool,
    can_seek: bool,
    duration: f64,
    /// Elapsed seconds at `position_at`.
    elapsed: f64,
    position_at: Instant,
    /// `mpris:trackid` as a string, for `SetPosition`'s track-id check.
    track_id: String,
}

impl Props {
    fn new() -> Self {
        Props {
            status: "Stopped",
            metadata: HashMap::new(),
            rate: 1.0,
            can_go_next: false,
            can_go_previous: false,
            can_play: false,
            can_pause: false,
            can_seek: false,
            duration: 0.0,
            elapsed: 0.0,
            position_at: Instant::now(),
            track_id: String::new(),
        }
    }

    fn position_secs(&self) -> f64 {
        let mut t = self.elapsed;
        if self.status == "Playing" && self.rate > 0.0 {
            t += self.position_at.elapsed().as_secs_f64() * self.rate;
        }
        if self.duration > 0.0 { t = t.min(self.duration); }
        t.max(0.0)
    }

    fn position_us(&self) -> i64 { (self.position_secs() * 1e6).round() as i64 }
}

static PROPS: LazyLock<Mutex<Props>> = LazyLock::new(|| Mutex::new(Props::new()));

fn props() -> std::sync::MutexGuard<'static, Props> {
    PROPS.lock().unwrap_or_else(|e| e.into_inner())
}

fn with_props<T>(f: impl FnOnce(&Props) -> T) -> T {
    f(&props())
}

// ── Artwork ─────────────────────────────────────────────────────────────────────────────

struct Artwork {
    url: Option<String>,
    attempted: Option<String>,
    path: Option<PathBuf>,
}

static ARTWORK: Mutex<Artwork> = Mutex::new(Artwork { url: None, attempted: None, path: None });

fn artwork_cache_dir() -> PathBuf {
    let base = std::env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .unwrap_or_else(|| PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".cache"));
    base.join("splice/artwork")
}

fn artwork_path(url: &str, bytes: &[u8]) -> PathBuf {
    let ext = if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        "png"
    } else if bytes.starts_with(&[0xff, 0xd8]) {
        "jpg"
    } else if bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP") {
        "webp"
    } else {
        "img"
    };
    let name = blake3::hash(url.as_bytes()).to_hex();
    artwork_cache_dir().join(format!("{name}.{ext}"))
}

fn write_artwork(url: &str, bytes: &[u8]) -> Option<PathBuf> {
    let path = artwork_path(url, bytes);
    if path.is_file() { return Some(path); }
    std::fs::create_dir_all(path.parent()?).ok()?;
    let tmp = path.with_extension(format!("tmp{}", std::process::id()));
    std::fs::write(&tmp, bytes).ok()?;
    if std::fs::rename(&tmp, &path).is_err() {
        let _ = std::fs::remove_file(&tmp);
        return None;
    }
    Some(path)
}

/// Percent-encodes a filesystem path for a `file://` URI (`mpris:artUrl`).
fn file_uri(path: &Path) -> String {
    let mut out = String::from("file://");
    for b in path.to_string_lossy().as_bytes() {
        if b.is_ascii_alphanumeric() || b"-._~/".contains(b) {
            out.push(*b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// Loads the item's artwork from the app's image cache (or asks for it once over the network),
/// writes it to the XDG cache and records whether it is ready so its arrival republishes.
pub(super) fn prepare_artwork(pres: &mut Option<Presentation>) {
    let Some(p) = pres.as_mut() else { return };
    let Some(url) = p.artwork_url.clone() else {
        let mut a = ARTWORK.lock().unwrap_or_else(|e| e.into_inner());
        a.url = None;
        a.attempted = None;
        a.path = None;
        p.artwork_ready = false;
        return;
    };
    let debug = crate::api::env_os("SPLICE_DEBUG").is_some();
    let mut fetch = None;
    {
        let mut a = ARTWORK.lock().unwrap_or_else(|e| e.into_inner());
        if a.url.as_deref() != Some(url.as_str()) {
            a.url = Some(url.clone());
            a.attempted = None;
            a.path = None;
        }
        if a.path.as_ref().is_none_or(|path| !path.is_file()) {
            if let Some(bytes) = crate::cache::image_get(&url).or_else(|| crate::downloads::art_get(&url)) {
                if debug { eprintln!("splice: artwork cache hit {url} {} bytes", bytes.len()); }
                a.path = write_artwork(&url, &bytes);
            } else if a.attempted.as_deref() != Some(url.as_str()) {
                a.attempted = Some(url.clone());
                fetch = Some(url.clone());
            }
        }
        p.artwork_ready = a.path.as_ref().is_some_and(|path| path.is_file());
    }
    if let Some(url) = fetch {
        if debug { eprintln!("splice: artwork cache miss {url}, fetching"); }
        let handle = HANDLE.lock().unwrap_or_else(|e| e.into_inner()).clone();
        std::thread::spawn(move || match crate::api::bytes(&url) {
            Ok(bytes) => {
                if debug { eprintln!("splice: artwork fetched {url} {} bytes", bytes.len()); }
                crate::cache::image_put(&url, &bytes);
                // Write now so the republish finds the bytes cached.
                let _ = write_artwork(&url, &bytes);
                if let Some(h) = handle {
                    h.update(|s, _| super::sync(s));
                }
            }
            Err(e) => if debug { eprintln!("splice: artwork fetch failed {url}: {e}"); },
        });
    }
}

// ── Publication ─────────────────────────────────────────────────────────────────────────

enum Signal {
    Changed(Vec<&'static str>),
    Seeked(i64),
}

static SIGNALS: Mutex<Option<async_channel::Sender<Signal>>> = Mutex::new(None);

fn send(signal: Signal) {
    let guard = SIGNALS.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(tx) = guard.as_ref() {
        let _ = tx.try_send(signal);
    }
}

fn track_id(item_id: &str) -> OwnedObjectPath {
    let mut safe: String = item_id
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '_' { c } else { '_' })
        .collect();
    if safe.is_empty() { safe.push_str("none"); }
    OwnedObjectPath::try_from(format!("/org/splice/track/{safe}"))
        .unwrap_or_else(|_| OwnedObjectPath::try_from("/org/splice/track/none").expect("valid path"))
}

fn metadata(p: &Presentation, track: &OwnedObjectPath, artwork: Option<&Path>) -> HashMap<String, Value<'static>> {
    let mut m = HashMap::new();
    m.insert("mpris:trackid".to_owned(), Value::from(track.clone()));
    m.insert("xesam:title".to_owned(), Value::from(p.title.clone()));
    if !p.artist.is_empty() {
        m.insert("xesam:artist".to_owned(), Value::from(vec![p.artist.clone()]));
    }
    if !p.album.is_empty() {
        m.insert("xesam:album".to_owned(), Value::from(p.album.clone()));
    }
    if p.duration > 0.0 {
        m.insert("mpris:length".to_owned(), Value::from((p.duration * 1e6).round() as i64));
    }
    if let Some(path) = artwork {
        m.insert("mpris:artUrl".to_owned(), Value::from(file_uri(path)));
    }
    m
}

fn bool_changed(changed: &mut Vec<&'static str>, name: &'static str, old: bool, new: bool) {
    if old != new { changed.push(name); }
}

/// Publishes the current playback to MPRIS, or clears it for `None`.
pub(super) fn publish(p: Option<&Presentation>) {
    let now = Instant::now();
    let mut guard = props();
    let old = std::mem::replace(&mut *guard, Props::new());
    let old_position = old.position_secs();
    let old_track = old.track_id.clone();
    let mut changed: Vec<&'static str> = Vec::new();
    let mut seeked: Option<i64> = None;

    let new = if let Some(p) = p {
        let track = track_id(&p.item_id);
        let artwork = if p.artwork_ready {
            ARTWORK.lock().unwrap_or_else(|e| e.into_inner()).path.clone()
        } else {
            None
        };
        let status = if p.can_play() {
            "Playing"
        } else if p.error {
            "Stopped"
        } else {
            "Paused"
        };
        let loaded = p.loaded && !p.error;
        let metadata = metadata(p, &track, artwork.as_deref());
        let rate = if loaded { p.speed.max(0.5) } else { 1.0 };
        let new = Props {
            status,
            metadata,
            rate,
            can_go_next: p.has_next,
            can_go_previous: p.has_prev,
            can_play: loaded,
            can_pause: loaded,
            can_seek: loaded && p.duration > 0.0,
            duration: p.duration.max(0.0),
            elapsed: p.elapsed,
            position_at: now,
            track_id: track.to_string(),
        };
        if old.status != new.status { changed.push("PlaybackStatus"); }
        if old.metadata != new.metadata { changed.push("Metadata"); }
        if (old.rate - new.rate).abs() > f64::EPSILON { changed.push("Rate"); }
        bool_changed(&mut changed, "CanGoNext", old.can_go_next, new.can_go_next);
        bool_changed(&mut changed, "CanGoPrevious", old.can_go_previous, new.can_go_previous);
        bool_changed(&mut changed, "CanPlay", old.can_play, new.can_play);
        bool_changed(&mut changed, "CanPause", old.can_pause, new.can_pause);
        bool_changed(&mut changed, "CanSeek", old.can_seek, new.can_seek);
        // Same item and a position jump larger than the extrapolated clock explains: a seek.
        if !old_track.is_empty() && old_track == new.track_id && new.duration > 0.0
            && (new.elapsed - old_position).abs() > 1.5
        {
            seeked = Some((new.elapsed * 1e6).round() as i64);
        }
        new
    } else {
        let new = Props::new();
        if old.status != new.status { changed.push("PlaybackStatus"); }
        if old.metadata != new.metadata { changed.push("Metadata"); }
        if (old.rate - new.rate).abs() > f64::EPSILON { changed.push("Rate"); }
        bool_changed(&mut changed, "CanGoNext", old.can_go_next, new.can_go_next);
        bool_changed(&mut changed, "CanGoPrevious", old.can_go_previous, new.can_go_previous);
        bool_changed(&mut changed, "CanPlay", old.can_play, new.can_play);
        bool_changed(&mut changed, "CanPause", old.can_pause, new.can_pause);
        bool_changed(&mut changed, "CanSeek", old.can_seek, new.can_seek);
        new
    };
    *guard = new;
    drop(guard);

    if !changed.is_empty() { send(Signal::Changed(changed)); }
    if let Some(pos) = seeked { send(Signal::Seeked(pos)); }
}

/// Clears the player when it closes without a preceding publication.
pub(super) fn clear() {
    let mut guard = props();
    let old = std::mem::replace(&mut *guard, Props::new());
    let new = &*guard;
    let mut changed = Vec::new();
    if old.status != new.status { changed.push("PlaybackStatus"); }
    if old.metadata != new.metadata { changed.push("Metadata"); }
    if (old.rate - new.rate).abs() > f64::EPSILON { changed.push("Rate"); }
    bool_changed(&mut changed, "CanGoNext", old.can_go_next, new.can_go_next);
    bool_changed(&mut changed, "CanGoPrevious", old.can_go_previous, new.can_go_previous);
    bool_changed(&mut changed, "CanPlay", old.can_play, new.can_play);
    bool_changed(&mut changed, "CanPause", old.can_pause, new.can_pause);
    bool_changed(&mut changed, "CanSeek", old.can_seek, new.can_seek);
    drop(guard);
    if !changed.is_empty() { send(Signal::Changed(changed)); }
    let mut a = ARTWORK.lock().unwrap_or_else(|e| e.into_inner());
    a.url = None;
    a.attempted = None;
    a.path = None;
}

// ── Display sleep hold ──────────────────────────────────────────────────────────────────

static WAKE: Mutex<Option<rune::KeepAwakeGuard>> = Mutex::new(None);

pub(super) fn set_wake(desired: bool) -> bool {
    let mut guard = WAKE.lock().unwrap_or_else(|e| e.into_inner());
    if !desired {
        *guard = None;
        return false;
    }
    if guard.is_some() { return true; }
    match rune::KeepAwakeGuard::display(super::ASSERTION_REASON) {
        Ok(g) => {
            *guard = Some(g);
            true
        }
        Err(e) => {
            if crate::api::env_os("SPLICE_DEBUG").is_some() {
                eprintln!("splice: keep awake failed: {e}");
            }
            false
        }
    }
}

// ── MPRIS D-Bus objects ─────────────────────────────────────────────────────────────────

struct MediaPlayer2;

#[zbus::interface(name = "org.mpris.MediaPlayer2")]
impl MediaPlayer2 {
    #[zbus(property)]
    fn identity(&self) -> &'static str { crate::edition::DISPLAY_NAME }
    #[zbus(property)]
    fn desktop_entry(&self) -> &'static str { "app.splice.desktop" }
    #[zbus(property)]
    fn can_quit(&self) -> bool { false }
    #[zbus(property)]
    fn can_raise(&self) -> bool { false }
    #[zbus(property)]
    fn has_track_list(&self) -> bool { false }
    #[zbus(property)]
    fn supported_uri_schemes(&self) -> Vec<String> { Vec::new() }
    #[zbus(property)]
    fn supported_mime_types(&self) -> Vec<String> { Vec::new() }

    fn raise(&self) {}
    fn quit(&self) {}
}

/// Routes a media command into the app on its UI thread.
fn remote(name: &'static str, value: f64) {
    let Some(handle) = HANDLE.lock().unwrap_or_else(|e| e.into_inner()).clone() else { return };
    handle.update(move |s, tx| {
        if crate::api::env_os("SPLICE_DEBUG").is_some() {
            eprintln!("splice: remote command {} {:.1}", name, value);
        }
        if name == "stop" {
            crate::playback::stop(s, Some(tx));
        } else {
            super::handle_remote(s, &name, value, tx);
        }
    });
}

struct Player;

#[zbus::interface(name = "org.mpris.MediaPlayer2.Player")]
impl Player {
    fn next(&self) { remote("nexttrack", 0.0); }
    fn previous(&self) { remote("previoustrack", 0.0); }
    fn pause(&self) { remote("pause", 0.0); }
    fn play_pause(&self) { remote("toggleplaypause", 0.0); }
    fn stop(&self) { remote("stop", 0.0); }
    fn play(&self) { remote("play", 0.0); }
    fn open_uri(&self, _uri: String) {}

    fn seek(&self, offset: i64) {
        let (current, duration) = with_props(|p| (p.position_secs(), p.duration));
        let target = current + offset as f64 / 1e6;
        let target = if duration > 0.0 { target.clamp(0.0, duration) } else { target.max(0.0) };
        remote("seekto", target);
        send(Signal::Seeked((target * 1e6).round() as i64));
    }

    fn set_position(&self, track_id: OwnedObjectPath, position: i64) {
        let current = with_props(|p| (p.track_id.clone(), p.duration));
        if !current.0.is_empty() && track_id.as_str() != current.0 { return; }
        let target = position.max(0) as f64 / 1e6;
        let target = if current.1 > 0.0 { target.min(current.1) } else { target };
        remote("seekto", target);
        send(Signal::Seeked((target * 1e6).round() as i64));
    }

    #[zbus(property)]
    fn playback_status(&self) -> &'static str { with_props(|p| p.status) }
    #[zbus(property)]
    fn metadata(&self) -> HashMap<String, Value<'static>> { with_props(|p| p.metadata.clone()) }
    #[zbus(property)]
    fn rate(&self) -> f64 { with_props(|p| p.rate) }
    #[zbus(property)]
    fn minimum_rate(&self) -> f64 { 0.5 }
    #[zbus(property)]
    fn maximum_rate(&self) -> f64 { 3.0 }
    #[zbus(property)]
    fn position(&self) -> i64 { with_props(|p| p.position_us()) }
    #[zbus(property)]
    fn can_go_next(&self) -> bool { with_props(|p| p.can_go_next) }
    #[zbus(property)]
    fn can_go_previous(&self) -> bool { with_props(|p| p.can_go_previous) }
    #[zbus(property)]
    fn can_play(&self) -> bool { with_props(|p| p.can_play) }
    #[zbus(property)]
    fn can_pause(&self) -> bool { with_props(|p| p.can_pause) }
    #[zbus(property)]
    fn can_seek(&self) -> bool { with_props(|p| p.can_seek) }
    #[zbus(property)]
    fn can_control(&self) -> bool { true }
    #[zbus(property)]
    fn loop_status(&self) -> &'static str { "None" }
    #[zbus(property)]
    fn shuffle(&self) -> bool { false }
    #[zbus(property)]
    fn volume(&self) -> f64 { 1.0 }
}

// ── D-Bus worker ────────────────────────────────────────────────────────────────────────

async fn emit_changed(emitter: &SignalEmitter<'_>, names: &[&'static str]) {
    let changed: HashMap<&str, Value<'static>> = with_props(|p| {
        let mut changed = HashMap::new();
        for name in names {
            match *name {
                "PlaybackStatus" => { changed.insert("PlaybackStatus", Value::from(p.status)); }
                "Metadata" => { changed.insert("Metadata", Value::from(p.metadata.clone())); }
                "Rate" => { changed.insert("Rate", Value::from(p.rate)); }
                "CanGoNext" => { changed.insert("CanGoNext", Value::from(p.can_go_next)); }
                "CanGoPrevious" => { changed.insert("CanGoPrevious", Value::from(p.can_go_previous)); }
                "CanPlay" => { changed.insert("CanPlay", Value::from(p.can_play)); }
                "CanPause" => { changed.insert("CanPause", Value::from(p.can_pause)); }
                "CanSeek" => { changed.insert("CanSeek", Value::from(p.can_seek)); }
                _ => {}
            }
        }
        changed
    });
    if changed.is_empty() { return; }
    let body = (PLAYER_IFACE, changed, Vec::<&str>::new());
    let _ = emitter.emit("org.freedesktop.DBus.Properties", "PropertiesChanged", &body).await;
}

async fn run() -> zbus::Result<()> {
    let conn = zbus::connection::Builder::session()?
        .serve_at(PATH, MediaPlayer2)?
        .serve_at(PATH, Player)?
        .build()
        .await?;
    let reply = conn
        .request_name_with_flags(BUS_NAME, zbus::fdo::RequestNameFlags::DoNotQueue.into())
        .await?;
    match reply {
        zbus::fdo::RequestNameReply::PrimaryOwner | zbus::fdo::RequestNameReply::AlreadyOwner => {}
        _ => {
            conn.close().await.ok();
            return Ok(());
        }
    }
    let emitter = SignalEmitter::new(&conn, PATH)?;
    let (tx, rx) = async_channel::unbounded::<Signal>();
    *SIGNALS.lock().unwrap_or_else(|e| e.into_inner()) = Some(tx);
    while let Ok(signal) = rx.recv().await {
        match signal {
            Signal::Changed(names) => emit_changed(&emitter, &names).await,
            Signal::Seeked(position) => {
                let _ = emitter.emit(PLAYER_IFACE, "Seeked", &position).await;
            }
        }
    }
    Ok(())
}

pub(super) fn init(handle: rune::AppHandle<State>) {
    *HANDLE.lock().unwrap_or_else(|e| e.into_inner()) = Some(handle);
    let spawned = std::thread::Builder::new().name("splice-mpris".into()).spawn(|| {
        async_io::block_on(async {
            if let Err(e) = run().await {
                if crate::api::env_os("SPLICE_DEBUG").is_some() {
                    eprintln!("splice: MPRIS unavailable: {e}");
                }
            }
        });
    });
    if let Err(e) = spawned {
        if crate::api::env_os("SPLICE_DEBUG").is_some() {
            eprintln!("splice: couldn't start MPRIS thread: {e}");
        }
    }
}
