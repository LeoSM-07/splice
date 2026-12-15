//! Playback on iOS: Jellyfin's side of it (`PlaybackInfo` with an AVFoundation device profile,
//! the resume point, the Playing / Progress / Stopped reports and the next episode) around the
//! system player in `ios::player` (`AVPlayerViewController`).
//!
//! The desktop's `playback.rs` drives libmpv and draws its own controls in Rune. Here the
//! controls are AVKit's, so this module only starts, watches and stops: a main-queue tick reads
//! the player twice a second and turns what it sees into the desktop's reports, at the desktop's
//! cadence (Playing once started, Progress on pause/unpause and every 10 s, Stopped with the
//! position when the player closes).
//!
//! **Why the player state isn't in `State`.** Rune's iOS driver drains `Handle::update`s from
//! its display link, which stops while Rune's view is out of the window: under a full-screen
//! controller, and in the background with Picture in Picture. Playback has to keep reporting
//! then, so the session lives in a main-thread thread-local driven by GCD
//! (`player::every` / `player::on_main`). `State::playing` is only a marker that a playback is
//! up (the shell skips Home refreshes under it); clearing it, the error notice and the refresh
//! of resume points go through `Handle::update` and land when Rune's view is back on screen,
//! which is when they're seen.

use crate::api::{self, Playback, Session};
use crate::ios::player::{self, Snap};
use crate::player_api::{self as papi, QueueEp};
use crate::skip_segments as seg;
use crate::State;
use rune::time::Instant;
use rune::{AppHandle, KeyEvent, Tx};
use serde_json::json;
use std::cell::RefCell;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

/// `State`'s marker: a playback is up (on screen or in Picture in Picture).
pub struct Playing {
    #[allow(dead_code)]
    pub item_id: String,
}

/// One playback, owned by the main thread.
struct Active {
    instance: u64,
    item_id: String,
    title: String,
    subtitle: String,
    /// Where to start, in seconds.
    resume: f64,
    session: Session,
    handle: AppHandle<State>,
    pb: Option<Playback>,
    snap: Snap,
    /// Sought to `resume` and told to play.
    begun: bool,
    /// Reached the resume point: reports may go out from here on.
    started: bool,
    last_report: Instant,
    last_paused: bool,
    /// The series' episodes (empty for a movie, or until they arrive), for the next episode.
    queue: Vec<QueueEp>,
    /// Labs (skip segments) is on for this playback.
    lab: bool,
    /// Media segments: auto-skip intros/recaps and play on when the credits start.
    skip: seg::Skip,
    /// Remembered per-series/per-movie choices (Labs; audio/subtitles only on iOS).
    prefs: crate::series_prefs::Session,
}

impl Active {
    fn next(&self) -> Option<&QueueEp> {
        let i = self.queue.iter().position(|e| e.id == self.item_id)?;
        self.queue.get(i + 1)
    }
}

thread_local! {
    static CURRENT: RefCell<Option<Active>> = const { RefCell::new(None) };
}

fn with<R>(instance: u64, f: impl FnOnce(&mut Active) -> R) -> Option<R> {
    CURRENT.with(|c| c.borrow_mut().as_mut().filter(|p| p.instance == instance).map(f))
}

static INSTANCE: AtomicU64 = AtomicU64::new(1);

/// How often the tick reads the player.
const TICK: f64 = 0.5;
/// Progress reports while playing, as on the desktop.
const REPORT_EVERY: Duration = Duration::from_secs(10);

fn debug() -> bool { api::env_os("SPLICE_DEBUG").is_some() }

/// Plays `item_id` from `resume` seconds: presents the player at once (black, with AVKit's
/// spinner), asks the server how to play it, then loads the stream.
pub fn play(s: &mut State, item_id: String, title: String, subtitle: String, resume: f64) {
    let (Some(session), Some(handle)) = (s.session.clone(), s.handle.clone()) else { return };
    let lab = seg::enabled(s);
    let choices = crate::labs::enabled(s, crate::labs::Lab::SeriesChoices);
    if !start(session, handle, item_id.clone(), title, subtitle, resume, lab, choices, None) {
        crate::toast::play_failed(s);
        return;
    }
    s.playing = Some(Playing { item_id });
}

/// [`play`] without `State`: also how the next episode starts, from the tick.
fn start(
    session: Session, handle: AppHandle<State>, item_id: String, title: String, subtitle: String,
    resume: f64, lab: bool, choices: bool, seed: Option<Vec<seg::Segment>>,
) -> bool {
    // Another item while one plays (the next episode): report the old one and keep the
    // controller that's on screen.
    let had = CURRENT.with(|c| c.borrow().is_some());
    if had { finish(true); }
    if !player::open() { return false; }
    let instance = INSTANCE.fetch_add(1, Ordering::Relaxed);
    if debug() { eprintln!("splice: play {item_id} from {resume:.1}s"); }
    let seeded = seed.is_some();
    let skip = seed.map(seg::Skip::seeded).unwrap_or_default();
    let prefs = crate::series_prefs::Session::new(choices, &session, &item_id, &title);
    CURRENT.with(|c| *c.borrow_mut() = Some(Active {
        instance, item_id: item_id.clone(), title, subtitle, resume, session: session.clone(), handle,
        pb: None, snap: Snap::default(), begun: false, started: false,
        last_report: Instant::now(), last_paused: false, queue: Vec::new(), lab, skip, prefs,
    }));
    let opts = api::StreamOpts { start: resume, ..Default::default() };
    std::thread::spawn(move || {
        // The item's metadata first: its SeriesId decides which remembered choices apply.
        let meta = papi::meta(&session, &item_id).ok();
        let series = meta.as_ref().and_then(|m| m.series_id.clone());
        let r = api::playback(&session, &item_id, &opts);
        let art = r.as_ref().ok().and_then(|_| artwork(&session, &item_id));
        let update_series = series.clone();
        player::on_main(move || {
            with(instance, |p| { p.prefs.resolve(update_series); });
            begin(instance, r, art);
        });
        if lab && !seeded {
            // Labs: fetch the item's media segments once.
            let segs = seg::fetch(&session, &item_id, 0.0);
            player::on_main(move || { with(instance, |p| p.skip.set_segments(segs)); });
        }
        // The series' episodes, for playing on into the next one.
        let Some(series) = series else { return };
        if let Ok(eps) = papi::series_episodes(&session, &series) {
            let next = lab.then(|| {
                eps.iter().position(|e| e.id == item_id).and_then(|i| eps.get(i + 1)).cloned()
            }).flatten();
            if let Some(ep) = next {
                let segs = seg::fetch(&session, &ep.id, 0.0);
                player::on_main(move || { with(instance, |p| p.skip.prefetch(ep.id.clone(), segs)); });
            }
            player::on_main(move || { with(instance, |p| p.queue = eps); });
        }
    });
    player::every(TICK, move || {
        // Tick while this playback is the current one.
        with(instance, |_| ()).is_some() && { watch(instance); true }
    });
    true
}

/// The item's poster for Now Playing, best-effort.
fn artwork(s: &Session, item: &str) -> Option<Vec<u8>> {
    let url = format!("{}/Items/{item}/Images/Primary?fillWidth=600&quality=85", s.server);
    let bytes = crate::http::get(&url).call().ok()?.into_bytes().ok()?;
    (bytes.len() > 64).then_some(bytes)
}

/// `PlaybackInfo` answered: load the stream, or close the player and say why.
fn begin(instance: u64, r: Result<Playback, String>, art: Option<Vec<u8>>) {
    let failed = with(instance, |p| match r {
        Ok(pb) => {
            if debug() { eprintln!("splice: {} {}", if pb.transcode { "transcode" } else { "direct" }, pb.url); }
            let meta = player::Meta { title: &p.title, subtitle: &p.subtitle, artwork: art };
            let loaded = player::load(&pb.url, &meta);
            p.pb = Some(pb);
            (!loaded).then(|| "The stream's address isn't valid.".to_string())
        }
        Err(e) => Some(e),
    }).flatten();
    if let Some(e) = failed { fail(&e); }
}

/// Closes the player over an error and says so.
fn fail(e: &str) {
    eprintln!("splice: playback failed: {e}");
    let handle = CURRENT.with(|c| c.borrow().as_ref().map(|p| p.handle.clone()));
    finish(false);
    if let Some(h) = handle { h.update(|s, tx| { crate::toast::play_failed(s); tx.animated(); }); }
}

/// Twice a second, on the main thread: start at the resume point, report, and notice the end,
/// an error or the user closing the player.
fn watch(instance: u64) {
    let Some(snap) = player::snapshot() else { return };
    enum Next { Nothing, Close, Fail(String), Ended, PlayNext }
    let next = with(instance, |p| {
        if debug() && (snap.paused != p.snap.paused || !p.started || snap.closed) {
            eprintln!("splice: t={:.1}/{:.1} paused={} ready={} ended={} closed={} pip={}",
                snap.time, snap.duration, snap.paused, snap.ready, snap.ended, snap.closed, snap.pip);
        }
        if snap.closed { return Next::Close; }
        if let Some(e) = snap.error.clone() { return Next::Fail(e); }
        if snap.ready && !p.begun && p.pb.is_some() {
            p.begun = true;
            if let Some(pb) = p.pb.clone() { pick_tracks(p, &pb); }
            if p.resume > 1.0 { player::seek(p.resume); }
            player::play();
            return Next::Nothing;
        }
        // Hold back until the seek has landed, so a report never sends 0 for a resume.
        if p.begun && !p.started && (p.resume <= 1.0 || snap.time >= p.resume - 5.0) {
            p.started = true;
            p.snap = snap.clone();
            #[cfg(debug_assertions)]
            debug_drive(p.snap.duration);
            report(p, "Playing", None);
            return Next::Nothing;
        }
        if !p.started { return Next::Nothing; }
        let paused_changed = snap.paused != p.last_paused;
        let ended = snap.ended;
        // A jump the clock can't explain is a seek (the scrubber, ±10 s, a chapter): report it
        // at once, as the desktop does on mpv's `Seeked`.
        let drift = (snap.time - p.snap.time).abs();
        let seeked = drift > TICK * snap.rate.abs().max(1.0) * 2.0 + 2.0;
        // A paused player sits still; a playing one moves on (keep the last good duration).
        let duration = if snap.duration > 0.0 { snap.duration } else { p.snap.duration };
        p.snap = Snap { duration, ..snap.clone() };
        if ended {
            if p.snap.duration > 0.0 { p.snap.time = p.snap.duration; }
            return Next::Ended;
        }
        if paused_changed {
            report(p, "Playing/Progress", Some(if p.snap.paused { "pause" } else { "unpause" }));
        } else if seeked || p.last_report.elapsed() >= REPORT_EVERY {
            report(p, "Playing/Progress", Some("timeupdate"));
        }
        // Labs: skip segments (AVKit has no iOS skip button — contextualActions is tvOS and
        // visionOS only — so only the preferences' auto-skip and play-next act here).
        if p.lab {
            let now = Instant::now();
            let next_id = p.next().map(|e| e.id.clone());
            if let Some(seg::Action::Seek(at)) = p.skip.observe(p.snap.time, p.snap.duration, seg::saved_flags(), next_id.as_deref(), now) {
                player::seek(at);
            }
            let t = p.skip.tick(now, p.snap.duration, true);
            if t.next { return Next::PlayNext; }
        }
        Next::Nothing
    });
    match next {
        Some(Next::Close) => {
            if debug() { eprintln!("splice: player closed"); }
            finish(false);
        }
        Some(Next::Fail(e)) => fail(&e),
        Some(Next::Ended) => { player::clear_ended(); play_on(instance); }
        Some(Next::PlayNext) => play_on(instance),
        _ => {}
    }
}

/// Selects the remembered audio/subtitle choice for this series (Labs) when it matches one of
/// the item's streams, else the server-picked defaults (`DefaultAudioStreamIndex` /
/// `DefaultSubtitleStreamIndex`), through AVMediaSelection. Burned-in subtitles need nothing,
/// and AVKit's own menus change either afterwards (those manual choices aren't recorded on iOS).
fn pick_tracks(p: &mut Active, pb: &Playback) {
    let stream = |i: Option<i64>| i.and_then(|i| pb.streams.iter().find(|s| s.index == i));
    let remember = p.prefs.enabled() && p.prefs.is_resolved();
    let pref = p.prefs.pref_snapshot().cloned().unwrap_or_default();
    let mut applied = false;
    let mut audio_done = false;
    if remember && let Some(ap) = &pref.audio {
        if let Some(i) = crate::series_prefs::pick_audio_stream(&pb.streams, ap) {
            if let Some(a) = stream(Some(i)) {
                let ok = player::select(player::Media::Audio, a.language.as_deref(), a.title.as_deref());
                if debug() { eprintln!("splice: audio (remembered) {:?} {:?}: {ok}", a.language, a.title); }
                applied |= ok;
                audio_done = ok;
            }
        }
    }
    let audios = pb.streams.iter().filter(|s| s.kind == "Audio").count();
    if !audio_done && audios > 1 && let Some(a) = stream(pb.default_audio) {
        let ok = player::select(player::Media::Audio, a.language.as_deref(), a.title.as_deref());
        if debug() { eprintln!("splice: audio {:?} {:?}: {ok}", a.language, a.title); }
    }
    let mut sub_done = false;
    if remember && let Some(sp) = &pref.subtitle {
        match crate::series_prefs::pick_sub_stream(&pb.streams, sp) {
            crate::series_prefs::SubPick::Off => {
                let ok = player::deselect(player::Media::Subtitles);
                if debug() { eprintln!("splice: subtitles off: {ok}"); }
                applied |= ok;
                sub_done = true;
            }
            crate::series_prefs::SubPick::Track(i) => {
                if let Some(s) = stream(Some(i))
                    && matches!(s.delivery.as_deref(), None | Some("Hls") | Some("Embed"))
                {
                    let ok = player::select(player::Media::Subtitles, s.language.as_deref(), s.title.as_deref());
                    if debug() { eprintln!("splice: subtitles (remembered) {:?} {:?}: {ok}", s.language, s.title); }
                    applied |= ok;
                    sub_done = ok;
                }
            }
            crate::series_prefs::SubPick::Unmatched => {}
        }
    }
    if !sub_done && let Some(s) = stream(pb.default_subtitle)
        && matches!(s.delivery.as_deref(), None | Some("Hls") | Some("Embed"))
    {
        let ok = player::select(player::Media::Subtitles, s.language.as_deref(), s.title.as_deref());
        if debug() { eprintln!("splice: subtitles {:?} {:?}: {ok}", s.language, s.title); }
    }
    if remember && p.prefs.needs_tracks() {
        p.prefs.mark_tracks();
        p.prefs.maybe_pill(applied);
    }
}

/// Debug builds, for the headless simulator (no touch driver): once, after the first playback
/// starts, `SPLICE_IOS_SEEK=<secs>` seeks there (negative counts from the end, to reach the next
/// episode), and `SPLICE_IOS_CLOSE_AFTER=<secs>` later dismisses the player as its Done button
/// would.
#[cfg(debug_assertions)]
fn debug_drive(duration: f64) {
    static ONCE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if ONCE.swap(true, Ordering::Relaxed) { return; }
    let num = |k: &str| std::env::var(k).ok().and_then(|v| v.parse::<f64>().ok());
    if let Some(at) = num("SPLICE_IOS_SEEK") {
        let at = if at < 0.0 { duration + at } else { at };
        player::every(2.0, move || { player::seek(at); false });
    }
    if let Some(after) = num("SPLICE_IOS_CLOSE_AFTER") {
        player::every(after, || { player::dismiss(); false });
    }
}

/// The item played to its end: the next episode in the same player, or close it.
fn play_on(instance: u64) {
    let next = with(instance, |p| {
        if !p.session.auto_play { return None; }
        let next = p.next().cloned()?;
        let seed = p.skip.take_prefetched(&next.id);
        Some((next, p.session.clone(), p.handle.clone(), p.title.clone(), p.queue.clone(), p.lab, p.prefs.enabled(), seed))
    }).flatten();
    let Some((next, session, handle, title, queue, lab, choices, seed)) = next else {
        finish(false);
        return;
    };
    let resume = if next.played { 0.0 } else { next.resume };
    let id = next.id.clone();
    if start(session, handle.clone(), id.clone(), title, episode_line(&next), resume, lab, choices, seed) {
        CURRENT.with(|c| if let Some(p) = c.borrow_mut().as_mut() { p.queue = queue });
        handle.update(move |s, _| if let Some(p) = s.playing.as_mut() { p.item_id = id });
    } else {
        finish(false);
    }
}

/// "S1:E2 · Title", the line under the series name.
fn episode_line(e: &QueueEp) -> String {
    match (e.season, e.number) {
        (Some(s), Some(n)) => format!("S{s}:E{n} · {}", e.title),
        _ => e.title.clone(),
    }
}

/// Sends a report in the background with the current position.
fn report(p: &mut Active, path: &'static str, event: Option<&str>) {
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
        "VolumeLevel": p.snap.volume as i64,
        "PlaybackRate": if p.snap.paused { 1.0 } else { p.snap.rate.max(0.1) },
        "PlayMethod": if pb.transcode { "Transcode" } else { "DirectPlay" },
        "CanSeek": true,
    });
    if let Some(e) = event { body["EventName"] = json!(e); }
    let session = p.session.clone();
    std::thread::spawn(move || {
        if debug() { eprintln!("splice: report {path} {}", body["PositionTicks"]); }
        if let Err(e) = api::report(&session, path, body) { eprintln!("splice: report {path}: {e}"); }
    });
}

/// Leaves the player (signing out, switching profile): reports where it stopped and closes it.
pub fn stop(s: &mut State, _tx: Option<&mut Tx>) {
    s.playing = None;
    finish(false);
}

/// Ends the current playback: the Stopped report (and the HLS job's end) in the background,
/// then a refresh of resume points. `keep_open` leaves the controller up for the next item.
fn finish(keep_open: bool) {
    let Some(p) = CURRENT.with(|c| c.borrow_mut().take()) else {
        if !keep_open { player::close(); }
        return;
    };
    if !keep_open { player::close(); }
    let encoding = p.pb.as_ref().filter(|pb| pb.transcode).map(|pb| pb.play_session_id.clone());
    let stopped = match (&p.pb, p.started) {
        (Some(pb), true) => Some(json!({
            "ItemId": pb.item_id,
            "MediaSourceId": pb.media_source_id,
            "PlaySessionId": pb.play_session_id,
            "PositionTicks": (p.snap.time * 10_000_000.0) as i64,
        })),
        _ => None,
    };
    let (session, handle) = (p.session, p.handle);
    std::thread::spawn(move || {
        if let Some(ps) = encoding { api::stop_transcode(&session, &ps); }
        if let Some(body) = stopped {
            if debug() { eprintln!("splice: report Playing/Stopped {}", body["PositionTicks"]); }
            if let Err(e) = api::report(&session, "Playing/Stopped", body) { eprintln!("splice: report stopped: {e}"); }
        }
        // Continue Watching, Next Up and the open page's progress bars. Runs once Rune's view is
        // back on screen.
        handle.update(move |s, tx| {
            // (Unless another playback has started since.)
            if !keep_open && CURRENT.with(|c| c.borrow().is_none()) { s.playing = None; }
            crate::refresh_after_playback(s);
            tx.animated();
        });
    });
}

pub fn poke(_s: &mut State) {}

/// The desktop player's `poll` work (its speed pill); AVKit draws its own controls.
pub fn tick(_s: &mut State, _tx: &mut Tx) -> bool { false }

/// The system player has its own audio and subtitle menus; nothing in Rune's UI picks tracks.
pub fn set_track(_s: &mut State, _kind: &str, _id: &str) {}

/// AVKit takes the hardware keyboard while it's up.
pub fn on_key(_s: &mut State, _ev: &KeyEvent, _tx: &mut Tx) -> bool { false }

pub fn clock(secs: f64) -> String {
    let t = secs.max(0.0) as u64;
    if t >= 3600 { format!("{}:{:02}:{:02}", t / 3600, t / 60 % 60, t % 60) } else { format!("{}:{:02}", t / 60, t % 60) }
}
