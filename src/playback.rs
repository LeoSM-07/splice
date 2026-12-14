//! The player: starting playback, mpv events, commands from controls and keys, and the
//! Playing / Progress / Stopped reports that keep Jellyfin's resume points right.

use crate::api::{self, Playback};
use crate::mpv::{self, Event, Snapshot};
use crate::player_api::{self as papi, Meta, QueueEp};
use crate::skip_segments as seg;
use crate::State;
use rune::{Key, KeyEvent, NativeSurface, Tx, WakeKey};
use serde_json::json;
use std::time::{Duration, Instant};

pub struct Playing {
    instance: u64,
    pub item_id: String,
    pub title: String,
    pub subtitle: String,
    resume: f64,
    pub surface: NativeSurface,
    pub player: Option<mpv::Player>,
    pb: Option<Playback>,
    pub snap: Snapshot,
    pub error: Option<String>,
    /// Seek bar / volume being dragged, in seconds / percent.
    pub scrub: Option<f64>,
    pub vol_scrub: Option<f64>,
    /// Last pointer move or key: the controls hide 3 s after it while playing.
    pub active: Instant,
    pub full_screen: bool,
    /// Favourite flag, chapters and trickplay, once fetched.
    pub meta: Option<Meta>,
    pub favorite: bool,
    /// The series' episodes (empty for a movie, or until they arrive).
    pub queue: Vec<QueueEp>,
    pub queue_open: bool,
    /// Pointer over the seek bar: (x, bar width) in points.
    pub hover: Option<(f32, f32)>,
    /// Where a drag on the seek bar is: (x, bar width).
    pub drag: Option<(f32, f32)>,
    /// The speed pill: the speed it announced and when it was last pressed. It leaves itself
    /// after [`SPEED_NOTICE`].
    pub speed_notice: Option<(f64, Instant)>,
    last_scrub_seek: Instant,
    /// Trickplay sheets asked for, oldest first (a few are kept decoded).
    sheets: Vec<String>,
    started: bool,
    last_report: Instant,
    last_paused: bool,
    /// Playing a downloaded file: positions are kept with the download, and reported later
    /// when the server can't be reached.
    local: bool,
    /// The server is transcoding to HLS rather than sending the original file.
    pub transcode: bool,
    /// The streaming cap this playback asked for, in bits/s (0 for Auto).
    pub quality: u32,
    /// Media segments (Labs): Skip Intro / Recap / Credits and the next-episode countdown.
    pub skip: seg::Skip,
}

impl Playing {
    /// Playing a downloaded file from disk, so there is no second quality to offer.
    pub fn local(&self) -> bool { self.local }

    pub fn controls_visible(&self) -> bool {
        self.snap.paused || self.player.is_none() || self.error.is_some() || self.scrub.is_some()
            || self.queue_open || self.hover.is_some() || self.active.elapsed() < Duration::from_secs(3)
    }

    pub fn position(&self) -> f64 { self.scrub.unwrap_or(self.snap.time) }

    fn cmd(&self, args: &[&str]) {
        if let Some(p) = &self.player { p.command(args); }
    }

    /// Where the current item sits in `queue`.
    pub fn queue_index(&self) -> Option<usize> { self.queue.iter().position(|e| e.id == self.item_id) }
    pub fn prev(&self) -> Option<&QueueEp> { self.queue_index().and_then(|i| i.checked_sub(1)).and_then(|i| self.queue.get(i)) }
    pub fn next(&self) -> Option<&QueueEp> { self.queue_index().and_then(|i| self.queue.get(i + 1)) }

    /// The chapter playing at `secs`, if the item has chapters.
    pub fn chapter_at(&self, secs: f64) -> Option<&str> {
        let ch = &self.meta.as_ref()?.chapters;
        ch.iter().rev().find(|c| c.0 <= secs + 0.01).map(|c| c.1.as_str()).filter(|n| !n.is_empty())
    }
}

// ── Preferences: skip lengths and subtitle look, kept across launches ───────────────

#[derive(Clone, Copy, Debug, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Prefs {
    pub skip_back: u32,
    pub skip_forward: u32,
    /// mpv's `sub-scale`.
    pub sub_scale: f64,
    /// mpv's `sub-pos` (100 is the bottom).
    pub sub_pos: u32,
    /// The streaming cap, in bits/s (0 is Auto: the original, uncapped).
    pub quality: u32,
    /// Labs (skip segments): jump over intros / recaps on their own.
    pub auto_skip_intro: bool,
    pub auto_skip_recap: bool,
    /// Labs: play the next episode when an episode's credits segment starts (after a countdown).
    pub play_next_on_credits: bool,
}

impl Default for Prefs {
    fn default() -> Self {
        Prefs {
            skip_back: 10, skip_forward: 30, sub_scale: 1.0, sub_pos: 100, quality: 0,
            auto_skip_intro: false, auto_skip_recap: false, play_next_on_credits: true,
        }
    }
}

pub const SKIPS: [u32; 6] = [5, 10, 15, 20, 30, 60];

// ── Streaming quality ────────────────────────────────────────────────────────────────

/// One row of the player's quality menu: a bitrate cap and, for the capped ones, the height the
/// server scales the transcode to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Quality {
    /// Bits per second; 0 is Auto (the original, no cap).
    pub bits: u32,
    /// The output height a cap asks the server to fit.
    pub height: Option<u32>,
    /// The menu's row.
    pub name: &'static str,
    /// The player bar's badge for this cap.
    pub short: &'static str,
}

pub const QUALITIES: [Quality; 6] = [
    Quality { bits: 0, height: None, name: "Auto (original)", short: "Auto" },
    Quality { bits: 20_000_000, height: None, name: "20 Mbps", short: "20 Mbps" },
    Quality { bits: 10_000_000, height: Some(1080), name: "10 Mbps 1080p", short: "1080p" },
    Quality { bits: 6_000_000, height: Some(720), name: "6 Mbps 720p", short: "720p" },
    Quality { bits: 3_000_000, height: Some(720), name: "3 Mbps 720p", short: "720p" },
    Quality { bits: 1_500_000, height: Some(480), name: "1.5 Mbps 480p", short: "480p" },
];

/// The quality whose cap is `bits`; Auto when it isn't one of [`QUALITIES`].
pub fn quality(bits: u32) -> Quality {
    QUALITIES.into_iter().find(|q| q.bits == bits).unwrap_or(QUALITIES[0])
}

static PREFS: std::sync::OnceLock<std::sync::Mutex<Prefs>> = std::sync::OnceLock::new();

fn prefs_path() -> std::path::PathBuf { api::support_dir().join("player.json") }

pub fn prefs() -> Prefs {
    *PREFS.get_or_init(|| {
        let p = std::fs::read(prefs_path()).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        std::sync::Mutex::new(p)
    }).lock().unwrap()
}

pub fn set_prefs(s: &mut State, f: impl FnOnce(&mut Prefs)) {
    prefs();
    let p = {
        let mut g = PREFS.get().unwrap().lock().unwrap();
        f(&mut g);
        *g
    };
    with(s, |pl| apply_sub_prefs(pl, &p));
    std::thread::spawn(move || {
        let path = prefs_path();
        let _ = std::fs::create_dir_all(path.parent().unwrap());
        let _ = std::fs::write(path, serde_json::to_vec_pretty(&p).unwrap_or_default());
    });
}

fn apply_sub_prefs(p: &Playing, prefs: &Prefs) {
    if let Some(m) = &p.player {
        m.set("sub-scale", &format!("{}", prefs.sub_scale));
        m.set("sub-pos", &prefs.sub_pos.to_string());
    }
}

static INSTANCE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

/// Plays `item_id` from `resume` seconds: from its download when there is one.
pub fn play(s: &mut State, item_id: String, title: String, subtitle: String, resume: f64) {
    start(s, item_id, title, subtitle, resume, None, None, None, None);
}

/// [`play`], carrying what the player already knew — the selected audio/subtitle stream indices
/// and the media source — across a restart (a quality change). `seed` holds the prefetched
/// segments of the episode being jumped to (Labs: skip segments), so it isn't fetched again.
fn start(
    s: &mut State,
    item_id: String,
    title: String,
    subtitle: String,
    resume: f64,
    audio: Option<i64>,
    sub: Option<i64>,
    source: Option<String>,
    seed: Option<Vec<seg::Segment>>,
) {
    if s.playing.is_some() { stop(s, None); }
    let Some(session) = s.session.clone() else { return };
    let local = crate::downloads::local(s, &item_id);
    let resume = crate::downloads::resume_for(s, &item_id).unwrap_or(resume);
    let cap = quality(prefs().quality);
    let surface = NativeSurface::new();
    if let Some(w) = &s.waker { surface.set_waker(w.clone()); }
    let instance = INSTANCE.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let lab = seg::enabled(s);
    let seeded = seed.is_some();
    let skip = seed.map(seg::Skip::seeded).unwrap_or_default();
    s.playing = Some(Playing {
        instance, item_id: item_id.clone(), title, subtitle, resume, surface, player: None, pb: None,
        snap: Snapshot { paused: false, speed: 1.0, volume: 100.0, ..Default::default() },
        error: None, scrub: None, vol_scrub: None, active: Instant::now(), full_screen: false,
        meta: None, favorite: false, queue: Vec::new(), queue_open: false, hover: None, drag: None,
        speed_notice: None, last_scrub_seek: Instant::now(), sheets: Vec::new(),
        started: false, last_report: Instant::now(), last_paused: false, local: local.is_some(),
        transcode: false, quality: cap.bits, skip,
    });
    if lab && !seeded { load_segments(s, instance, item_id.clone()); }
    load_meta(s, instance, item_id.clone(), lab);
    if let Some((path, media_source_id, subs)) = local {
        if api::env_os("SPLICE_DEBUG").is_some() { eprintln!("splice: playing from disk {path}"); }
        let pb = Playback {
            item_id, url: path, media_source_id,
            play_session_id: format!("splice-{instance}-{}", std::process::id()),
            transcode: false, streams: Vec::new(), default_audio: None, default_subtitle: None,
        };
        begin(s, instance, Ok(pb), subs);
        return;
    }
    let opts = api::StreamOpts {
        max_bitrate: cap.bits as u64,
        max_height: cap.height,
        start: resume,
        audio_index: audio,
        subtitle_index: sub,
        source_id: source,
    };
    let handle = s.handle.clone();
    std::thread::spawn(move || {
        if api::env_os("SPLICE_DEBUG").is_some() {
            eprintln!("splice: playback info {item_id} cap={} start={resume:.1}", opts.max_bitrate);
        }
        let r = api::playback(&session, &item_id, &opts);
        let Some(h) = handle else { return };
        h.update(move |s, _| begin(s, instance, r, vec![]));
    });
}

/// Changes the streaming cap; a stream that is already playing restarts at the same position
/// with the new cap (the queue, its panel and full screen stay, as when the queue jumps). A
/// downloaded file is played as is, so only the preference changes for it.
pub fn set_quality(s: &mut State, bits: u32) {
    if prefs().quality == bits { return; }
    set_prefs(s, |p| p.quality = bits);
    let Some(p) = s.playing.as_ref() else { return };
    // Downloads are the files themselves, and a server that isn't answering can't start a
    // stream: only the preference changes for those.
    if p.local || s.offline { return; }
    let (item_id, title, subtitle) = (p.item_id.clone(), p.title.clone(), p.subtitle.clone());
    let at = if p.snap.loaded { p.snap.time } else { p.resume };
    let (queue, open, full) = (p.queue.clone(), p.queue_open, p.full_screen);
    let (audio, sub) = picks(p);
    let source = p.pb.as_ref().map(|pb| pb.media_source_id.clone());
    if api::env_os("SPLICE_DEBUG").is_some() { eprintln!("splice: quality {} at {at:.1}s", quality(bits).name); }
    start(s, item_id, title, subtitle, at, audio, sub, source, None);
    if let Some(n) = s.playing.as_mut() {
        n.queue = queue;
        n.queue_open = open;
        n.full_screen = full;
    }
}

/// The Jellyfin indices of the audio and subtitle mpv has selected, matched against the media
/// source's streams (best-effort by language, title and codec). Only a text subtitle is carried
/// over: the server can burn that into the transcode, while bitmap subtitles would be dropped.
fn picks(p: &Playing) -> (Option<i64>, Option<i64>) {
    let Some(pb) = &p.pb else { return (None, None) };
    let audio = p.snap.tracks.iter().find(|t| t.kind == "audio" && t.selected)
        .and_then(|t| track_index(&pb.streams, "audio", t));
    let sub = p.snap.tracks.iter().find(|t| t.kind == "sub" && t.selected)
        .and_then(|t| track_index(&pb.streams, "subtitle", t))
        .filter(|i| pb.streams.iter().any(|s| s.index == *i && s.text));
    (audio, sub)
}

/// mpv's selected track as a Jellyfin stream index. The two only share language, title and
/// codec, so a unique best match is required when a source has several streams of a kind.
fn track_index(streams: &[api::MediaStream], kind: &str, track: &mpv::Track) -> Option<i64> {
    let same: Vec<&api::MediaStream> = streams.iter().filter(|s| s.kind.eq_ignore_ascii_case(kind)).collect();
    if let [only] = same[..] { return Some(only.index); }
    let norm = |s: &str| s.trim().to_lowercase();
    let lang = track.lang.as_deref().map(norm).filter(|s| !s.is_empty());
    let title = track.title.as_deref().map(norm).filter(|s| !s.is_empty());
    let codec = track.codec.as_deref().map(norm);
    let score = |s: &api::MediaStream| {
        let mut n = 0;
        let sl = s.language.as_deref().map(norm).unwrap_or_default();
        if let Some(l) = &lang && !sl.is_empty() && (sl == *l || sl.starts_with(l.as_str()) || l.starts_with(&sl)) { n += 3; }
        let st = s.title.as_deref().map(norm).unwrap_or_default();
        if let Some(t) = &title && !st.is_empty() && (st == *t || st.contains(t.as_str()) || t.contains(&st)) { n += 2; }
        if let Some(c) = &codec && s.codec.as_deref().is_some_and(|sc| norm(sc) == *c) { n += 1; }
        n
    };
    let mut best: Option<(i32, i64)> = None;
    let mut tied = false;
    for s in same {
        let n = score(s);
        match best {
            Some((b, _)) if n == b => tied = true,
            Some((b, _)) if n < b => continue,
            _ => { best = Some((n, s.index)); tied = false; }
        }
    }
    match best {
        Some((n, i)) if n > 0 && !tied => Some(i),
        _ => None,
    }
}

/// Starts mpv on what `play` found to play.
fn begin(s: &mut State, instance: u64, r: Result<Playback, String>, sub_files: Vec<String>) {
    let Some(h) = s.handle.clone() else { return };
    // Couldn't reach the server for the stream: notice the outage behind the player too.
    if matches!(&r, Err(e) if api::unreachable(e)) { crate::downloads::set_offline(s, true); }
    let Some(p) = s.playing.as_mut().filter(|p| p.instance == instance) else { return };
    match r {
        Err(e) => p.error = Some(e),
        Ok(pb) => {
            let opts = mpv::Options {
                url: pb.url.clone(),
                start: p.resume,
                title: p.title.clone(),
                silent: api::env_os("SPLICE_TEST_SILENT").is_some(),
                sub_files,
            };
            let started = mpv::Player::start(opts, p.surface.clone(), move |ev| {
                h.update(move |s, tx| on_event(s, instance, ev, tx));
            });
            match started {
                Ok(player) => {
                    p.player = Some(player);
                    p.transcode = pb.transcode;
                    p.pb = Some(pb);
                    apply_sub_prefs(p, &prefs());
                }
                Err(e) => p.error = Some(e),
            }
        }
    }
}


/// Labs: fetches the item's media segments once, as playback starts.
fn load_segments(s: &mut State, instance: u64, item_id: String) {
    let (Some(session), Some(h)) = (s.session.clone(), s.handle.clone()) else { return };
    std::thread::spawn(move || {
        let segs = seg::fetch(&session, &item_id, 0.0);
        if api::env_os("SPLICE_DEBUG").is_some() { eprintln!("splice: segments {item_id}: {segs:?}"); }
        let _ = h.update(move |s, _| {
            let Some(p) = s.playing.as_mut().filter(|p| p.instance == instance) else { return };
            p.skip.set_segments(segs);
            skip_observe(s);
        });
    });
}

/// Fetches the item's favourite flag, chapters and trickplay, then the series' episodes.
fn load_meta(s: &mut State, instance: u64, item_id: String, lab: bool) {
    let (Some(session), Some(h)) = (s.session.clone(), s.handle.clone()) else { return };
    std::thread::spawn(move || {
        let meta = match papi::meta(&session, &item_id) {
            Ok(m) => m,
            Err(e) => { eprintln!("splice: item meta: {e}"); return; }
        };
        let series = meta.series_id.clone();
        h.update(move |s, _| {
            let Some(p) = s.playing.as_mut().filter(|p| p.instance == instance) else { return };
            p.favorite = meta.favorite;
            p.meta = Some(meta);
        });
        let Some(series) = series else { return };
        match papi::series_episodes(&session, &series) {
            Ok(eps) => {
                // Labs: prefetch the next queued episode's segments while this one plays.
                let next = lab.then(|| {
                    eps.iter().position(|e| e.id == item_id).and_then(|i| eps.get(i + 1)).cloned()
                }).flatten();
                if let Some(ep) = next {
                    let segs = seg::fetch(&session, &ep.id, 0.0);
                    if api::env_os("SPLICE_DEBUG").is_some() { eprintln!("splice: next segments {}: {segs:?}", ep.id); }
                    let h2 = h.clone();
                    let _ = h2.update(move |s, _| {
                        let Some(p) = s.playing.as_mut().filter(|p| p.instance == instance) else { return };
                        p.skip.prefetch(ep.id.clone(), segs);
                    });
                }
                h.update(move |s, _| {
                    let urls = eps.iter().filter_map(|e| s.still_url(e.still.as_ref())).collect();
                    s.want_urls(urls, false);
                    {
                        let Some(p) = s.playing.as_mut().filter(|p| p.instance == instance) else { return };
                        if p.queue != eps { p.queue = eps; }
                    }
                    // The queue just arrived: the credits may now know there's a next episode.
                    if lab { skip_observe(s); }
                });
            }
            Err(e) => eprintln!("splice: series episodes: {e}"),
        }
    });
}

/// Plays another episode of the queue, keeping the queue, its panel and full screen.
pub fn jump(s: &mut State, id: &str) {
    let lab = seg::enabled(s);
    let found = {
        let Some(p) = s.playing.as_mut() else { return };
        if p.item_id == id { return; }
        let Some(ep) = p.queue.iter().find(|e| e.id == id).cloned() else { return };
        let seed = if lab { p.skip.take_prefetched(&ep.id) } else { None };
        Some((ep, p.queue.clone(), p.queue_open, p.full_screen, p.title.clone(), seed))
    };
    let Some((ep, queue, open, full, title, seed)) = found else { return };
    let resume = if ep.played { 0.0 } else { ep.resume };
    start(s, ep.id.clone(), title, ep.title.clone(), resume, None, None, None, seed);
    if let Some(n) = s.playing.as_mut() {
        n.queue = queue;
        n.queue_open = open;
        n.full_screen = full;
    }
}

pub fn play_prev(s: &mut State) {
    if let Some(id) = s.playing.as_ref().and_then(|p| p.prev()).map(|e| e.id.clone()) { jump(s, &id); }
}
pub fn play_next(s: &mut State) {
    if let Some(id) = s.playing.as_ref().and_then(|p| p.next()).map(|e| e.id.clone()) { jump(s, &id); }
}

pub fn toggle_queue(s: &mut State, tx: &mut Tx) {
    with(s, |p| p.queue_open = !p.queue_open);
    // Opening lands on the current episode, with the earlier ones above the viewport.
    if let Some(p) = s.playing.as_ref().filter(|p| p.queue_open)
        && let Some(i) = p.queue_index()
    {
        tx.scroll_key_to(format!("player/queue/{}", p.queue[i].id), 0.0);
    }
}

/// Flips the favourite flag at once and on the server; a failure puts it back.
pub fn toggle_favorite(s: &mut State) {
    let (Some(p), Some(session), Some(h)) = (s.playing.as_mut(), s.session.clone(), s.handle.clone()) else { return };
    p.favorite = !p.favorite;
    let (id, on, instance) = (p.item_id.clone(), p.favorite, p.instance);
    std::thread::spawn(move || {
        if let Err(e) = papi::set_favorite(&session, &id, on) {
            eprintln!("splice: favourite: {e}");
            h.update(move |s, _| if let Some(p) = s.playing.as_mut().filter(|p| p.instance == instance) { p.favorite = !on });
        }
    });
}

/// The pointer over the seek bar (`None` when it leaves); asks for the trickplay sheet under it.
pub fn hover_seek(s: &mut State, at: Option<(f32, f32)>) {
    let Some(p) = s.playing.as_mut() else { return };
    p.hover = at;
    p.active = Instant::now();
    let Some((x, w)) = p.drag.or(at) else { return };
    let secs = (x / w.max(1.0)).clamp(0.0, 1.0) as f64 * p.snap.duration;
    want_sheet(s, secs);
}

/// The trickplay sheet for `secs`, keeping the three most recently used decoded.
fn want_sheet(s: &mut State, secs: f64) {
    let Some(url) = sheet_url(s, secs) else { return };
    let Some(p) = s.playing.as_mut() else { return };
    if p.sheets.last() == Some(&url) { return; }
    p.sheets.retain(|u| *u != url);
    p.sheets.push(url.clone());
    let old: Vec<String> = if p.sheets.len() > 3 { p.sheets.drain(..p.sheets.len() - 3).collect() } else { vec![] };
    for u in old { s.images.remove(&u); s.requested.remove(&u); }
    s.want_urls(vec![url], true);
}

pub fn sheet_url(s: &State, secs: f64) -> Option<String> {
    let p = s.playing.as_ref()?;
    let tp = p.meta.as_ref()?.trickplay.as_ref()?;
    Some(papi::trickplay_url(s.session.as_ref()?, &p.item_id, tp, tp.locate(secs).0))
}

/// A drag on the seek bar: previews where it is (seeking to keyframes every ~120 ms so the
/// picture follows), and seeks exactly on release.
pub fn drag_seek(s: &mut State, x: f32, w: f32, up: bool, cancelled: bool) {
    let Some(p) = s.playing.as_mut() else { return };
    let at = (x / w.max(1.0)).clamp(0.0, 1.0) as f64 * p.snap.duration;
    p.active = Instant::now();
    if up {
        p.scrub = None;
        p.drag = None;
        if !cancelled { seek_to(s, at); }
        return;
    }
    p.scrub = Some(at);
    p.drag = Some((x, w));
    if p.last_scrub_seek.elapsed() >= Duration::from_millis(120) {
        p.last_scrub_seek = Instant::now();
        p.cmd(&["seek", &format!("{at:.3}"), "absolute+keyframes"]);
    }
    want_sheet(s, at);
}

fn on_event(s: &mut State, instance: u64, ev: Event, tx: &mut Tx) {
    let Some(p) = s.playing.as_mut().filter(|p| p.instance == instance) else { return };
    match ev {
        Event::Changed(snap) => {
            if api::env_os("SPLICE_DEBUG").is_some() {
                eprintln!("splice: t={:.2}/{:.1} paused={} tracks={}", snap.time, snap.duration, snap.paused, snap.tracks.len());
            }
            p.snap = snap;
            let what = if !p.started && p.snap.loaded {
                p.started = true;
                Some(("Playing", None))
            } else if p.started && p.snap.paused != p.last_paused {
                Some(("Playing/Progress", Some(if p.snap.paused { "pause" } else { "unpause" })))
            } else if p.started && p.last_report.elapsed() >= Duration::from_secs(10) {
                Some(("Playing/Progress", Some("timeupdate")))
            } else {
                None
            };
            if let Some((path, event)) = what { report(s, path, event); }
            skip_observe(s);
        }
        Event::Seeked(snap) => {
            p.snap = snap;
            if p.started { report(s, "Playing/Progress", Some("timeupdate")); }
            skip_observe(s);
        }
        Event::Ended { eof: true, .. } => {
            if p.snap.duration > 0.0 { p.snap.time = p.snap.duration; }
            stop(s, Some(tx));
        }
        Event::Ended { eof: false, error } => {
            p.error = Some(error.unwrap_or_else(|| "Playback stopped.".into()));
        }
    }
}

/// Sends a report in the background with the current position.
fn report(s: &mut State, path: &'static str, event: Option<&str>) {
    let (Some(p), Some(session)) = (s.playing.as_mut(), s.session.clone()) else { return };
    let Some(pb) = &p.pb else { return };
    p.last_report = Instant::now();
    p.last_paused = p.snap.paused;
    let mut body = json!({
        "ItemId": pb.item_id,
        "MediaSourceId": pb.media_source_id,
        "PlaySessionId": pb.play_session_id,
        "PositionTicks": (p.snap.time * 10_000_000.0) as i64,
        "IsPaused": p.snap.paused,
        "IsMuted": p.snap.muted,
        "VolumeLevel": p.snap.volume.round() as i64,
        "PlaybackRate": p.snap.speed,
        "PlayMethod": if pb.transcode { "Transcode" } else { "DirectPlay" },
        "CanSeek": true,
    });
    if let Some(e) = event { body["EventName"] = json!(e); }
    let handle = s.handle.clone();
    std::thread::spawn(move || {
        if api::env_os("SPLICE_DEBUG").is_some() { eprintln!("splice: report {path} {}", body["PositionTicks"]); }
        if let Err(e) = api::report(&session, path, body) {
            eprintln!("splice: report {path}: {e}");
            // A report that couldn't reach the server is an outage signal too; the shell swaps
            // behind the player, which keeps playing what it already has.
            if api::unreachable(&e) && let Some(h) = handle {
                h.update(|s, tx| if !s.offline { tx.animated(); crate::downloads::set_offline(s, true) });
            }
        }
    });
}

/// Leaves the player: reports where it stopped and refreshes resume points.
pub fn stop(s: &mut State, tx: Option<&mut Tx>) {
    let Some(mut p) = s.playing.take() else { return };
    for u in p.sheets.drain(..) { s.images.remove(&u); s.requested.remove(&u); }
    if p.full_screen && let Some(tx) = tx { tx.set_full_screen(false); }
    let (session, player) = (s.session.clone(), p.player.take());
    // A transcoded stream leaves an HLS job on the server: stop it, best-effort.
    let encoding = p.pb.as_ref().filter(|pb| pb.transcode).map(|pb| pb.play_session_id.clone());
    if p.local && let Some(pb) = &p.pb { crate::downloads::played(s, &pb.item_id.clone(), p.snap.time, p.snap.duration); }
    let local = p.local;
    let stopped = match (&p.pb, p.started) {
        (Some(pb), true) => Some(json!({
            "ItemId": pb.item_id,
            "MediaSourceId": pb.media_source_id,
            "PlaySessionId": pb.play_session_id,
            "PositionTicks": (p.snap.time * 10_000_000.0) as i64,
        })),
        _ => None,
    };
    let handle = s.handle.clone();
    // Tearing mpv down joins its threads; keep that off the UI thread.
    std::thread::spawn(move || {
        drop(player);
        if let (Some(session), Some(ps)) = (&session, encoding) { api::stop_transcode(session, &ps); }
        if let (Some(session), Some(body)) = (session, stopped) {
            let r = api::report(&session, "Playing/Stopped", body.clone());
            if let Err(e) = &r { eprintln!("splice: report stopped: {e}"); }
            let Some(h) = handle else { return };
            let item = body["ItemId"].as_str().unwrap_or_default().to_string();
            match r {
                Ok(()) => h.update(move |s, _| { crate::downloads::reported(s, &item); crate::refresh_after_playback(s) }),
                // Watched offline: report it when the server is back.
                Err(e) if local && api::unreachable(&e) => h.update(move |s, _| {
                    let ms = body["MediaSourceId"].as_str().unwrap_or_default().to_string();
                    crate::downloads::queue_report(s, item, ms, body["PositionTicks"].as_i64().unwrap_or(0));
                }),
                // The report didn't land (a busy server, an error): the player still closed and
                // Home reappeared, so refetch it instead of leaving it stale. If the server was
                // unreachable, the app drops into its offline shell now rather than at the probe.
                Err(e) => h.update(move |s, tx| {
                    if api::unreachable(&e) { tx.animated(); crate::downloads::set_offline(s, true); }
                    crate::refresh_after_playback(s)
                }),
            }
        }
    });
}

// ── Commands ─────────────────────────────────────────────────────────────────────────

fn with(s: &mut State, f: impl FnOnce(&mut Playing)) {
    if let Some(p) = s.playing.as_mut() { p.active = Instant::now(); f(p); }
}

pub fn toggle_pause(s: &mut State) { with(s, |p| { p.snap.paused = !p.snap.paused; p.cmd(&["cycle", "pause"]) }) }
pub fn seek_by(s: &mut State, secs: f64) { with(s, |p| p.cmd(&["seek", &format!("{secs}"), "relative+exact"])) }
pub fn seek_to(s: &mut State, secs: f64) {
    with(s, |p| { p.snap.time = secs; p.cmd(&["seek", &format!("{secs:.3}"), "absolute+exact"]) })
}
pub fn set_volume(s: &mut State, v: f64) {
    with(s, |p| {
        let v = v.clamp(0.0, 100.0);
        p.snap.volume = v;
        if let Some(m) = &p.player { m.set("volume", &format!("{v:.0}")); if v > 0.0 { m.set("mute", "no"); } }
    })
}
pub fn toggle_mute(s: &mut State) { with(s, |p| { p.snap.muted = !p.snap.muted; p.cmd(&["cycle", "mute"]) }) }
pub fn set_speed(s: &mut State, v: f64) {
    with(s, |p| {
        let v = (v * 100.0).round() / 100.0;
        let v = v.clamp(0.5, 3.0);
        p.snap.speed = v;
        // Announce it in the video's corner; pressing again restarts the pill's timer.
        p.speed_notice = Some((v, Instant::now()));
        if let Some(m) = &p.player { m.set("speed", &format!("{v}")); }
    })
}
/// `kind` is "aid" or "sid"; `id` "no" turns subtitles off.
pub fn set_track(s: &mut State, kind: &str, id: &str) {
    let (kind, id) = (kind.to_string(), id.to_string());
    with(s, move |p| if let Some(m) = &p.player { m.set(&kind, &id) })
}
pub fn poke(s: &mut State) {
    if let Some(p) = s.playing.as_mut() { p.active = Instant::now(); }
}

/// How long the speed pill stays up after a speed key before it fades away.
const SPEED_NOTICE: Duration = Duration::from_millis(750);
/// One key for the pill's expiry wake, so each press replaces the pending deadline.
const SPEED_WAKE: WakeKey = WakeKey::new(0x7370_6c69_6365_7370);
/// The skip prompt's fade deadline and the next-episode countdown's redraw wake.
const SKIP_WAKE: WakeKey = WakeKey::new(0x736b_6970_7365_6773);

/// Runs on every `poll`: retires the speed pill once its time is up (its exit transition fades
/// it out on the animated commit), advances the skip prompt's fade and next-episode countdown,
/// and asks the runtime for a wake at the next deadline. `set_speed` moves the deadline, so
/// pressing again restarts the timer; the next poll re-arms the same key.
pub fn tick(s: &mut State, tx: &mut Tx) -> bool {
    let now = Instant::now();
    let mut changed = false;
    let lab = seg::enabled(s);
    let mut next = false;
    let mut wake = None;
    if let Some(p) = s.playing.as_mut() {
        if let Some((_, shown)) = p.speed_notice {
            let due = shown + SPEED_NOTICE;
            if now >= due {
                p.speed_notice = None;
                changed = true;
            } else {
                tx.wake_after_key(SPEED_WAKE, due - now);
            }
        }
        if lab {
            let (duration, chrome) = (p.snap.duration, p.controls_visible());
            let t = p.skip.tick(now, duration, chrome);
            changed |= t.changed;
            next = t.next;
            wake = t.wake;
        }
    }
    if let Some(wake) = wake { tx.wake_after_key(SKIP_WAKE, wake); }
    if next {
        play_next(s);
        changed = true;
    }
    if changed { tx.animated(); }
    changed
}

pub fn toggle_full_screen(s: &mut State, tx: &mut Tx) {
    with(s, |p| { p.full_screen = !p.full_screen; tx.set_full_screen(p.full_screen) })
}

// ── Labs: skip segments ──────────────────────────────────────────────────────────────

fn skip_flags() -> seg::Flags {
    let p = prefs();
    seg::Flags { auto_intro: p.auto_skip_intro, auto_recap: p.auto_skip_recap, next_on_credits: p.play_next_on_credits }
}

/// Feeds the playhead to the segment state; seeks over an auto-skipped intro/recap, or starts
/// the next episode when the credits countdown runs out.
fn skip_observe(s: &mut State) {
    if !seg::enabled(s) { return; }
    let action = {
        let Some(p) = s.playing.as_mut() else { return };
        let next = p.next().map(|e| e.id.clone());
        let (time, duration) = (p.snap.time, p.snap.duration);
        p.skip.observe(time, duration, skip_flags(), next.as_deref(), Instant::now())
    };
    match action {
        Some(seg::Action::Seek(at)) => seek_to(s, at),
        Some(seg::Action::Next) => play_next(s),
        None => {}
    }
}

/// The Skip Intro / Recap / Credits button was pressed.
pub fn skip_prompt(s: &mut State) {
    let at = {
        let Some(p) = s.playing.as_mut() else { return };
        let (time, duration) = (p.snap.time, p.snap.duration);
        p.skip.skip_prompt(time, duration)
    };
    if let Some(at) = at { seek_to(s, at); }
}

/// "Watch credits" on the Next Episode card: let the episode play out.
pub fn dismiss_credits(s: &mut State) {
    if let Some(p) = s.playing.as_mut() { p.skip.dismiss_credits(); }
}

/// Return/Enter while the prompt is up: skips the offered segment, or plays the next episode
/// when the Next Episode card is showing.
pub fn activate_prompt(s: &mut State) -> bool {
    let counting = {
        let Some(p) = s.playing.as_mut() else { return false };
        p.skip.counting_down()
    };
    if counting { play_next(s); return true; }
    let at = {
        let Some(p) = s.playing.as_mut() else { return false };
        let chrome = p.controls_visible();
        if !p.skip.prompt_visible(Instant::now(), chrome) { return false; }
        let (time, duration) = (p.snap.time, p.snap.duration);
        p.skip.skip_prompt(time, duration)
    };
    match at {
        Some(at) => { seek_to(s, at); true }
        None => false,
    }
}

/// Speeds step by 0.5× (menu, S and D); R goes back to 1×.
pub const SPEEDS: [f64; 6] = [0.5, 1.0, 1.5, 2.0, 2.5, 3.0];

/// Player keys: Space, ←/→ (the skip lengths), ↑/↓ (volume), F, M, S/D (speed ∓0.5×), R (1×), Escape.
pub fn on_key(s: &mut State, ev: &KeyEvent, tx: &mut Tx) -> bool {
    if api::env_os("SPLICE_DEBUG").is_some() { eprintln!("splice: key {:?}", ev.key); }
    if s.playing.is_none() || ev.mods.cmd || ev.mods.ctrl { return false; }
    let speed = s.playing.as_ref().map_or(1.0, |p| p.snap.speed);
    let volume = s.playing.as_ref().map_or(100.0, |p| p.snap.volume);
    match &ev.key {
        Key::Text(t) if t == " " => toggle_pause(s),
        Key::Left => seek_by(s, -(prefs().skip_back as f64)),
        Key::Right => seek_by(s, prefs().skip_forward as f64),
        Key::Up => set_volume(s, volume + 5.0),
        Key::Down => set_volume(s, volume - 5.0),
        Key::Escape if s.playing.as_ref().is_some_and(|p| p.queue_open) => toggle_queue(s, tx),
        Key::Escape => {
            if s.playing.as_ref().is_some_and(|p| p.full_screen) { toggle_full_screen(s, tx); } else { stop(s, Some(tx)); }
        }
        Key::Enter if seg::enabled(s) && activate_prompt(s) => {}
        Key::Text(t) => match t.to_lowercase().as_str() {
            "f" => toggle_full_screen(s, tx),
            "m" => toggle_mute(s),
            "s" => set_speed(s, speed - 0.5),
            "d" => set_speed(s, speed + 0.5),
            "r" => set_speed(s, 1.0),
            "q" => toggle_queue(s, tx),
            "n" if ev.mods.shift => play_next(s),
            "p" if ev.mods.shift => play_prev(s),
            _ => return false,
        },
        _ => return false,
    }
    tx.instant();
    true
}

pub fn clock(secs: f64) -> String {
    let t = secs.max(0.0) as u64;
    if t >= 3600 { format!("{}:{:02}:{:02}", t / 3600, t / 60 % 60, t % 60) } else { format!("{}:{:02}", t / 60, t % 60) }
}

/// The local wall-clock time `secs` from now, as "11:39 PM".
pub fn ends_at(secs: f64) -> String {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_secs_f64();
    let (h, m) = local_hm((now + secs.max(0.0)) as i64);
    format!("{}:{m:02} {}", if h % 12 == 0 { 12 } else { h % 12 }, if h < 12 { "AM" } else { "PM" })
}

#[cfg(unix)]
fn local_hm(t: i64) -> (i32, i32) {
    // `struct tm` as Darwin and glibc lay it out.
    #[repr(C)]
    struct Tm {
        sec: i32, min: i32, hour: i32, mday: i32, mon: i32, year: i32, wday: i32, yday: i32, isdst: i32,
        gmtoff: std::ffi::c_long, zone: *const std::ffi::c_char,
    }
    unsafe extern "C" { fn localtime_r(t: *const i64, out: *mut Tm) -> *mut Tm; }
    let mut tm = Tm { sec: 0, min: 0, hour: 0, mday: 0, mon: 0, year: 0, wday: 0, yday: 0, isdst: 0, gmtoff: 0, zone: std::ptr::null() };
    // SAFETY: both pointers are valid for the call; localtime_r only writes `tm`.
    if unsafe { localtime_r(&t, &mut tm) }.is_null() { return ((t / 3600 % 24) as i32, (t / 60 % 60) as i32); }
    (tm.hour, tm.min)
}

#[cfg(not(unix))]
fn local_hm(t: i64) -> (i32, i32) { ((t / 3600 % 24) as i32, (t / 60 % 60) as i32) }
