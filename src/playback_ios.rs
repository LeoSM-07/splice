//! Playback on iOS: a thin Rune/AVKit adapter over `splice_core::playback_session`.
//!
//! The shared core owns the Jellyfin session policy: metadata + `PlaybackInfo` with the
//! AVFoundation device profile, artwork, resume point, Playing / Progress / Stopped reports,
//! skip segments, next-episode queue and remembered per-show track choices. This file keeps
//! only the Rune/AVKit glue: presenting `ios::player`, feeding it snapshots twice a second and
//! executing the core's player actions on the main thread.

use crate::api::Session;
use crate::player_api::QueueEp;
use crate::ios::player::{self, Snap};
use crate::playback_session::{
    PlaybackAction, PlaybackEvent, PlaybackOptions, PlaybackSession, PlayerSnapshot, TICK,
};
use crate::skip_segments as seg;
use crate::State;
use rune::time::Instant;
use rune::{AppHandle, KeyEvent, Tx};
use std::cell::RefCell;
use std::sync::atomic::{AtomicU64, Ordering};

/// `State`'s marker: a playback is up (on screen or in Picture In Picture).
pub struct Playing {
    #[allow(dead_code)]
    pub item_id: String,
    /// Shared UI fields kept for the legacy Rune iOS shell (no Rune PiP control / playback-info overlay).
    pub pip: bool,
    pub info: crate::player_state::PlaybackInfoState,
    pub transcode_state: crate::player_state::TranscodeState,
}

/// One playback, owned by the main thread.
struct Active {
    instance: u64,
    session: PlaybackSession,
    handle: AppHandle<State>,
}

thread_local! {
    static CURRENT: RefCell<Option<Active>> = const { RefCell::new(None) };
}

static INSTANCE: AtomicU64 = AtomicU64::new(1);

fn debug() -> bool { crate::api::env_os("SPLICE_DEBUG").is_some() }

fn options_for(s: &State) -> PlaybackOptions {
    let saved = seg::saved_flags();
    PlaybackOptions {
        skip_enabled: seg::enabled(s),
        recap_mode: saved.recap_mode,
        auto_intro: saved.auto_intro,
        next_on_credits: saved.next_on_credits,
        up_next: false,
        auto_play: true,
        countdown_blocked: false,
        remember_choices: crate::series_prefs::remembered_choices_from_disk(),
        watch_stats: false,
        max_bitrate: 0,
        max_height: None,
        audio_index: None,
        subtitle_index: None,
        source_id: None,
        device_profile: splice_core::api::default_device_profile(),
    }
}

/// Plays `item_id` from `resume` seconds: presents the player at once (black, with AVKit's
/// spinner), then lets the core fetch `PlaybackInfo` and load the stream.
pub fn play(s: &mut State, item_id: String, title: String, subtitle: String, resume: f64) {
    play_with_hint(s, item_id, title, subtitle, resume, crate::series_prefs::ChoiceHint::Unknown);
}

/// [`play`]; iOS resolves the series from the item's metadata, so the hint is not needed.
pub fn play_with_hint(s: &mut State, item_id: String, title: String, subtitle: String, resume: f64, _hint: crate::series_prefs::ChoiceHint) {
    let (Some(session), Some(handle)) = (s.session.clone(), s.handle.clone()) else { return };
    if !start(session, handle, item_id.clone(), title, subtitle, resume, options_for(s)) {
        crate::toast::play_failed(s);
        return;
    }
    s.playing = Some(Playing {
        item_id,
        pip: false,
        info: crate::player_state::PlaybackInfoState::default(),
        transcode_state: crate::player_state::TranscodeState::default(),
    });
}

fn start(
    session: Session, handle: AppHandle<State>, item_id: String, title: String, subtitle: String,
    resume: f64, options: PlaybackOptions,
) -> bool {
    // Another item while one plays (the next episode): report the old one and keep the
    // controller that's on screen.
    stop_current(true);
    if !player::open() { return false; }
    let instance = INSTANCE.fetch_add(1, Ordering::Relaxed);
    if debug() { eprintln!("splice: play {item_id} from {resume:.1}s"); }
    let core = PlaybackSession::start(session, item_id, title, subtitle, resume, options);
    CURRENT.with(|c| *c.borrow_mut() = Some(Active { instance, session: core, handle }));
    player::every(TICK, move || {
        CURRENT.with(|c| c.borrow().as_ref().is_some_and(|a| a.instance == instance)) && { watch(instance) }
    });
    true
}

/// One item in a multi-item play/shuffle action (iOS plays the first; AVKit has no queue panel).
#[derive(Clone)]
pub struct PlayEntry {
    pub id: String,
    pub title: String,
    pub subtitle: String,
    pub resume: f64,
    pub queue: QueueEp,
}

pub fn play_many(s: &mut State, mut entries: Vec<PlayEntry>, shuffle: bool) {
    if entries.is_empty() { return; }
    if shuffle && entries.len() > 1 {
        let seed = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos() as u64).unwrap_or(0x9e3779b97f4a7c15) ^ entries.len() as u64;
        let mut x = seed | 1;
        for i in (1..entries.len()).rev() {
            x ^= x << 13; x ^= x >> 7; x ^= x << 17;
            let j = (x as usize) % (i + 1);
            entries.swap(i, j);
        }
    }
    let first = entries.remove(0);
    play(s, first.id, first.title, first.subtitle, first.resume);
}

pub fn queue_add(_s: &mut State, _entries: Vec<QueueEp>, _play_next: bool) -> bool { false }
pub fn has_queue(_s: &State) -> bool { false }

/// Reports and closes whichever playback is current (`keep_open` leaves the controller up for a
/// new item). The core sends the Stopped report / stops the HLS job in the background.
fn stop_current(keep_open: bool) {
    let Some(mut active) = CURRENT.with(|c| c.borrow_mut().take()) else {
        if !keep_open { player::close(); }
        return;
    };
    let snap = player::snapshot().map(snapshot);
    let _ = active.session.stop(snap);
    if !keep_open {
        player::close();
        let handle = active.handle.clone();
        let _ = handle.update(|s, tx| {
            if s.playing.is_some() { s.playing = None; }
            crate::refresh_after_playback(s);
            tx.animated();
        });
    }
}

fn snapshot(s: Snap) -> PlayerSnapshot {
    PlayerSnapshot {
        time: s.time, duration: s.duration, paused: s.paused, muted: s.muted,
        volume: s.volume, rate: s.rate, ready: s.ready, ended: s.ended,
        closed: s.closed, pip: s.pip, error: s.error,
    }
}

/// Twice a second, on the main thread: feed the player snapshot to the core and execute its
/// actions/events on AVKit.
fn watch(instance: u64) -> bool {
    let Some(snap) = player::snapshot() else { return true };
    let core_snap = snapshot(snap.clone());
    let output = CURRENT.with(|c| {
        let mut c = c.borrow_mut();
        let Some(a) = c.as_mut().filter(|a| a.instance == instance) else { return None };
        let out = a.session.tick(Some(core_snap), Instant::now());
        let item = a.session.item_id().to_string();
        Some((out, item))
    });
    let Some((out, item)) = output else { return false };
    let mut close_after = false;
    let mut failed = false;
    for event in &out.events {
        match event {
            PlaybackEvent::Ready(info) => {
                if debug() { eprintln!("splice: ready {} {}", info.item_id, crate::api::redact_url(&info.url)); }
                let meta = player::Meta {
                    title: &info.title, subtitle: &info.subtitle, artwork: info.artwork.clone(),
                };
                if !player::load(&info.url, &meta) {
                    eprintln!("splice: playback failed: The stream's address isn't valid.");
                    failed = true;
                }
            }
            PlaybackEvent::Failed(e) => {
                eprintln!("splice: playback failed: {e}");
                failed = true;
            }
            PlaybackEvent::LoadingNext { .. } => {}
            PlaybackEvent::Closed => close_after = true,
        }
    }
    for action in &out.actions {
        match action {
            PlaybackAction::Seek(at) => player::seek(*at),
            PlaybackAction::Play => player::play(),
            PlaybackAction::Pause => {}
            PlaybackAction::SelectAudio { language, title, .. } =>
                { let _ = player::select(player::Media::Audio, language.as_deref(), title.as_deref()); }
            PlaybackAction::SelectSubtitle { language, title, .. } =>
                { let _ = player::select(player::Media::Subtitles, language.as_deref(), title.as_deref()); }
            PlaybackAction::DisableSubtitles => { let _ = player::deselect(player::Media::Subtitles); }
            PlaybackAction::ClearEnded => player::clear_ended(),
            PlaybackAction::Close => close_after = true,
        }
    }
    if !failed && snap.duration.is_finite() && snap.duration > 0.0 {
        #[cfg(debug_assertions)]
        debug_drive(snap.duration);
    }
    // Keep the marker's item id current as episodes advance.
    if let Some(a) = CURRENT.with(|c| c.borrow().as_ref().filter(|a| a.instance == instance).map(|a| (a.session.item_id().to_string(), a.handle.clone()))) {
        if a.0 != item {
            let id = a.0;
            let _ = a.1.update(move |s, _| if let Some(p) = s.playing.as_mut() { p.item_id = id });
        }
    }
    if failed || close_after {
        if let Some(active) = CURRENT.with(|c| c.borrow_mut().take()) {
            if failed { player::close(); }
            let handle = active.handle;
            let _ = handle.update(move |s, tx| {
                if failed { crate::toast::play_failed(s); }
                s.playing = None;
                crate::refresh_after_playback(s);
                tx.animated();
            });
        }
        return false;
    }
    true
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

/// Leaves the player (signing out, switching profile): reports where it stopped and closes it.
pub fn stop(s: &mut State, _tx: Option<&mut Tx>) {
    s.playing = None;
    stop_current(false);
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
