//! The player: starting playback, mpv events, commands from controls and keys, and the
//! Playing / Progress / Stopped reports that keep Jellyfin's resume points right.

use crate::api::{self, Playback};
use crate::audio_modes::{self, Mode, Modes};
use crate::mpv::{self, Event, Snapshot};
use crate::player_api::{self as papi, Meta, QueueEp};
use crate::player_state::{self as pstate, Notice, PlaybackInfoState, PlaybackStats, TranscodeState};
use crate::skip_segments as seg;
use crate::State;
use rune::time::Instant;
use rune::{Key, KeyEvent, NativeSurface, Tx, WakeKey};
use serde_json::json;
use std::time::Duration;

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
    /// Target of the newest queued seek, until the decoder lands there.
    seek_target: Option<f64>,
    /// Optimistic Watch Together target while its seek request is in flight.
    watch_preview: Option<(f64, Instant)>,
    pub error: Option<String>,
    /// Seek bar / volume being dragged, in seconds / percent.
    pub scrub: Option<f64>,
    pub vol_scrub: Option<f64>,
    /// Last pointer move or key: the controls hide 3 s after it while playing.
    pub active: Instant,
    /// Keyboard focus is inside the player; keep the controls up while it is.
    pub keyboard_focus: bool,
    /// A single click waiting out the double-click window before it pauses (None if cancelled).
    pending_click: Option<Instant>,
    /// Picture in Picture is showing the system PiP window; the player screen is hidden
    /// and the library underneath is usable.
    pub pip: bool,
    /// Whether the window was already full screen when this player session opened. Closing a
    /// player that opened on a pre-existing full-screen window keeps that full screen; one opened
    /// windowed owns any full screen it enters and leaves it on close.
    pub opened_full_screen: bool,
    /// Favourite flag, chapters and trickplay, once fetched.
    pub meta: Option<Meta>,
    pub favorite: bool,
    /// The series' episodes (empty for a movie, or until they arrive).
    pub queue: Vec<QueueEp>,
    /// The queue was explicitly built (Play/Shuffle/Add to queue) rather than only the current
    /// series' episodes, so a late series-episode fetch must not replace it.
    pub queue_custom: bool,
    pub queue_open: bool,
    /// The chapters drawer is open.
    pub chapters_open: bool,
    /// Pointer over the seek bar: (x, bar width) in points.
    pub hover: Option<(f32, f32)>,
    /// Where a drag on the seek bar is: (x, bar width).
    pub drag: Option<(f32, f32)>,
    /// The speed pill: the speed it announced and when it was last pressed.
    pub speed_notice: Option<Notice<f64>>,
    /// The subtitles "C" pill ("Subtitles: English", "Subtitles off", "No subtitles").
    pub sub_notice: Option<Notice<String>>,
    /// The audio-mode pill: what changed ("Night mode on") and when.
    pub mode_notice: Option<Notice<&'static str>>,
    /// The transcode badge's hover card state and latest live session info.
    pub transcode_state: TranscodeState,
    /// The developer Tools playback info overlay's latest decoder sample.
    pub info: PlaybackInfoState,
    /// The mpv `af` chain last applied (Labs audio modes), so it is only reset when it changes.
    audio_af: String,
    last_scrub_seek: Instant,
    /// Trickplay sheets asked for, oldest first (a few are kept decoded).
    pub(crate) sheets: Vec<String>,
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
    /// The server's subtitle delivery has been applied (external tracks added, pick selected).
    subs_applied: bool,
    /// Logical subtitle state: false while the next subtitle track stays selected in mpv but
    /// hidden, so the UI, preferences and reports treat subtitles as off.
    subs_on: bool,
    /// The logical active subtitle track (visible when subs_on).
    sub_track: Option<i64>,
    /// mpv's primary subtitle selection slot (the sid property).
    sub_primary: Option<i64>,
    /// mpv's secondary subtitle selection slot; preloaded hidden for a smooth menu switch.
    sub_secondary: Option<i64>,
    /// mpv chose the primary subtitle track itself at open (sid=auto); adopt it from the first
    /// snapshot that lists tracks.
    auto_sub: bool,
    /// Whether the mpv auto-selected track should be visible when adopted.
    auto_sub_visible: bool,
    /// Pending sub-add ... select request (external subtitle) and the state to restore on failure.
    pending_external: Option<PendingExternal>,
    /// Provider names for subtitles downloaded in this playback (stream index → provider),
    /// used only to disambiguate menu labels.
    subtitle_providers: std::collections::HashMap<i64, String>,
    /// Media segments (Labs): Skip Intro / Recap / Credits and the next-episode countdown.
    pub skip: seg::Skip,
    /// Remembered per-series/per-movie audio, subtitle and speed choices (Labs).
    pub prefs: crate::series_prefs::Session,
    /// Sleep timer: countdown, fade and restored volume for this player session.
    pub sleep: crate::sleep_timer::Timer,
    /// Labs watch stats: records watched seconds locally while that lab is on.
    pub watch: crate::watch_stats::Recorder,
}

impl Playing {
    /// Playing a downloaded file from disk, so there is no second quality to offer.
    pub fn local(&self) -> bool { self.local }

    pub fn controls_visible(&self) -> bool {
        self.keyboard_focus
            || self.snap.paused || self.player.is_none() || self.error.is_some() || self.scrub.is_some()
            || self.queue_open || self.chapters_open || self.hover.is_some() || self.active.elapsed() < Duration::from_secs(3)
    }

    fn active_preview(&self) -> Option<f64> {
        self.watch_preview.filter(|(_, at)| at.elapsed() < Duration::from_secs(2)).map(|(t, _)| t)
    }

    /// Shows a Watch Together seek target while its request is in flight, so rapid presses add up.
    pub fn preview_seek(&mut self, t: f64) {
        self.watch_preview = Some((t, Instant::now()));
        self.snap.time = t;
    }

    pub fn clear_preview(&mut self) { self.watch_preview = None; }

    fn preview_target(&self) -> Option<f64> { self.active_preview() }

    /// Where a seek in progress is heading.
    #[cfg(target_os = "macos")]
    pub fn seeking(&self) -> Option<f64> { self.active_preview().or(self.seek_target) }

    /// Time the player is heading for while seeks are queued, otherwise the decoder's time.
    pub fn display_time(&self) -> f64 {
        self.active_preview().or(self.seek_target).unwrap_or(self.snap.time)
    }

    pub fn position(&self) -> f64 { self.scrub.unwrap_or_else(|| self.display_time()) }

    fn apply_snapshot(&mut self, mut snap: Snapshot) {
        if self.auto_sub && !snap.tracks.is_empty() {
            let (primary, secondary) = selected_sub_slots(&snap);
            self.sub_primary = primary;
            self.sub_secondary = secondary;
            if self.auto_sub_visible && primary.is_some() {
                self.subs_on = true;
                self.sub_track = primary;
            } else {
                self.subs_on = false;
                self.sub_track = None;
            }
            self.auto_sub = false;
        }
        refresh_sub_selection(self, &mut snap);
        self.snap = snap;
    }

    fn finish_external(&mut self, snap: Snapshot, failure: bool) {
        let Some(pending) = self.pending_external.take() else { return };
        let time = self.active_preview().or(self.seek_target);
        self.apply_snapshot(snap);
        if let Some(t) = time { self.snap.time = t; }
        let new_id = if failure {
            None
        } else {
            let streams = pending.downloaded.as_ref()
                .map(|d| d.new_pb.streams.as_slice())
                .or_else(|| self.pb.as_ref().map(|pb| pb.streams.as_slice()));
            let mapped = streams.and_then(|ss| {
                let stream = ss.iter().find(|s| s.index == pending.stream_index && s.kind.eq_ignore_ascii_case("Subtitle"))?;
                let expected_external = external_subtitles(ss).len();
                let actual_external = self.snap.tracks.iter().filter(|t| t.kind == "sub" && t.external).count();
                if expected_external != actual_external { return None; }
                mpv_subtitle_track(ss, &self.snap.tracks, stream)
            }).filter(|id| !pending.before_ids.contains(id));
            mapped.or_else(|| {
                let candidates: Vec<i64> = self.snap.tracks.iter()
                    .filter(|t| t.kind == "sub" && t.external && !pending.before_ids.contains(&t.id))
                    .map(|t| t.id)
                    .collect();
                candidates.iter().rev()
                    .find(|id| self.snap.tracks.iter().any(|t| t.id == **id && t.title.as_deref() == Some(pending.label.as_str())))
                    .copied()
                    .or_else(|| candidates.last().copied())
            })
        };
        if let Some(id) = new_id {
            let should_show = pending.requested_show || (pending.auto_show && !pending.touched);
            if should_show {
                let item_id = self.item_id.clone();
                self.sub_primary = Some(id);
                if self.sub_secondary == Some(id) { self.sub_secondary = None; }
                self.sub_track = Some(id);
                self.subs_on = true;
                refresh_sub_selection_now(self);
                if let Some(m) = &self.player {
                    m.set("sid", &id.to_string());
                    m.set("secondary-sub-visibility", "no");
                    m.set("sub-visibility", "yes");
                }
                if pending.requested_show {
                    papi::remember_subtitle(&item_id, id);
                    let stream = pending.downloaded.as_ref().map(|d| d.stream.clone())
                        .or_else(|| self.pb.as_ref().and_then(|pb| pb.streams.iter()
                            .find(|s| s.index == pending.stream_index && s.kind.eq_ignore_ascii_case("Subtitle"))
                            .cloned()));
                    if let Some(s) = stream { self.prefs.record_sub_stream(&s); }
                }
                if pending.announce || pending.requested_show {
                    self.sub_notice = Some(Notice::new(format!("Subtitles: {}", pending.label)));
                }
            } else if !pending.touched && !self.subs_on {
                self.sub_primary = Some(id);
                if self.sub_secondary == Some(id) { self.sub_secondary = None; }
                self.sub_track = None;
                self.subs_on = false;
                refresh_sub_selection_now(self);
                if let Some(m) = &self.player {
                    m.set("sid", &id.to_string());
                    m.set("sub-visibility", "no");
                    m.set("secondary-sub-visibility", "no");
                }
            }
        } else if pending.requested_show {
            let item_id = self.item_id.clone();
            let tracks = self.subtitle_tracks();
            match papi::subtitle_toggle(&tracks, papi::last_subtitle(&item_id), preferred_subtitle_id(self)) {
                papi::SubtitleToggle::NoTracks => {
                    hide_subtitles(self);
                    self.sub_notice = Some(Notice::new("No subtitles".into()));
                }
                papi::SubtitleToggle::Off { .. } => {
                    hide_subtitles(self);
                    self.prefs.record_subtitle(crate::series_prefs::SubPref::Off);
                }
                papi::SubtitleToggle::On { id, label } => {
                    show_subtitle_track(self, id);
                    papi::remember_subtitle(&item_id, id);
                    if let Some(t) = self.snap.tracks.iter().find(|t| t.kind == "sub" && t.id == id).cloned() {
                        self.prefs.record_sub_track(&t);
                    }
                    self.sub_notice = Some(Notice::new(format!("Subtitles: {label}")));
                }
            }
        }
        if !failure && let Some(d) = pending.downloaded {
            if !pending.touched {
                self.prefs.record_sub_stream(&d.stream);
            }
            if let Some(pb) = &mut self.pb {
                pb.streams = d.new_pb.streams;
                pb.default_subtitle = Some(d.stream_index);
            }
            self.subtitle_providers.clear();
            if !d.provider.is_empty() {
                self.subtitle_providers.insert(d.stream_index, d.provider);
            }
        }
    }

    fn cmd(&mut self, args: &[&str]) {
        if args.first() == Some(&"seek") {
            let target = self.player.as_ref().and_then(|p| p.seek(args));
            if let Some(t) = target {
                self.seek_target = Some(t);
                self.snap.time = t;
            }
        } else if let Some(p) = &self.player {
            p.command(args);
        }
    }

    /// Where the current item sits in `queue`.
    pub fn queue_index(&self) -> Option<usize> { self.queue.iter().position(|e| e.id == self.item_id) }
    pub fn prev(&self) -> Option<&QueueEp> { self.queue_index().and_then(|i| i.checked_sub(1)).and_then(|i| self.queue.get(i)) }
    pub fn next(&self) -> Option<&QueueEp> { self.queue_index().and_then(|i| self.queue.get(i + 1)) }

    /// The chapter playing at `secs`, if the item has chapters.
    pub fn chapter_at(&self, secs: f64) -> Option<&str> {
        let ch = &self.meta.as_ref()?.chapters;
        crate::trickplay::chapter_at(ch, secs).map(|c| c.name.as_str()).filter(|n| !n.is_empty())
    }

    /// The player's subtitle menu rows: clean labels from Jellyfin's stream metadata, with
    /// duplicates removed and same-language tracks disambiguated without ever showing a URL.
    pub fn subtitle_tracks(&self) -> Vec<papi::SubTrack> {
        let streams = self.pb.as_ref().map(|pb| pb.streams.as_slice()).unwrap_or(&[]);
        let subs: Vec<&crate::player_state::Track> = self.snap.tracks.iter().filter(|t| t.kind == "sub").collect();
        let mapped: Vec<Option<&api::MediaStream>> = subs.iter()
            .map(|t| subtitle_index(streams, &self.snap.tracks, t)
                .and_then(|i| streams.iter().find(|s| s.index == i)))
            .collect();
        papi::subtitle_rows(subs.into_iter().zip(mapped), &self.subtitle_providers)
    }

    /// Direct play, direct stream (repackaging) or transcode, refined by the live session once
    /// polled.
    pub fn play_method(&self) -> api::PlayMethod {
        self.pb.as_ref().map_or(api::PlayMethod::DirectPlay, |pb| self.transcode_state.method(pb))
    }

    /// The badge text and hover card copy for a converted/repackaged stream; `None` for direct play.
    pub fn transcode_details(&self) -> Option<papi::TranscodeDetails> {
        let pb = self.pb.as_ref()?;
        let q = quality(self.quality);
        let cap = (q.bits != 0).then_some(q.short);
        self.transcode_state.details(pb, cap)
    }

    /// Transcode reasons from `PlaybackInfo` plus the live session, for the info overlay.
    pub fn transcode_reasons(&self) -> Vec<String> {
        let mut out = self.pb.as_ref().map(|pb| pb.transcode_info.reasons.clone()).unwrap_or_default();
        if let Some(live) = &self.transcode_state.live {
            for r in &live.reasons {
                if !out.contains(r) { out.push(r.clone()); }
            }
        }
        out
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
    /// Labs audio modes: speech-band / centre-channel emphasis.
    pub dialogue_boost: bool,
    /// Labs audio modes: compression + loudness normalisation.
    pub night_mode: bool,
    /// Labs (skip segments): jump over intros on their own.
    pub auto_skip_intro: bool,
    /// What to do with recap and preview segments. `None` falls back to the old "Skip recaps and
    /// previews" lab flag on first launch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recap_mode: Option<seg::RecapMode>,
    /// Play the next episode when an episode's credits segment starts (after a countdown).
    pub play_next_on_credits: bool,
    /// Show trickplay thumbnails while scrubbing. `None` until saved, then falls back to the old
    /// trickplay lab flag so an enabled lab carries over.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scrub_previews: Option<bool>,
    /// Show chapter marks on the timeline and the chapters list.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chapter_marks: Option<bool>,
    /// Remember audio, subtitle and speed choices per show. On by default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remember_choices: Option<bool>,
    /// Marks the one-time migration that turned `remember_choices` on for files saved before it
    /// was on by default; a later `false` is the person's own choice and sticks.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub remember_choices_migrated: bool,
    /// Show the Up Next card when an episode reaches its credits. On by default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub up_next_card: Option<bool>,
    /// Record watch sessions and show the Watch stats page. Off by default; `None` falls back
    /// to the old watch-stats lab flag.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub watch_stats: Option<bool>,
    /// Show the Sleep Timer in the player's settings menu. On by default; off hides it and
    /// cancels any running timer.
    pub sleep_timer: bool,
    /// Playback volume (0–100), global across player sessions and restarts.
    pub volume: f64,
    /// Muted state, global across player sessions and restarts.
    pub muted: bool,
}

impl Default for Prefs {
    fn default() -> Self {
        Prefs {
            skip_back: 10, skip_forward: 30, sub_scale: 1.0, sub_pos: 100, quality: 0,
            dialogue_boost: false, night_mode: false,
            auto_skip_intro: false, recap_mode: None, play_next_on_credits: true,
            scrub_previews: None, chapter_marks: None, remember_choices: None,
            remember_choices_migrated: false,
            up_next_card: None, watch_stats: None,
            sleep_timer: true, volume: 100.0, muted: false,
        }
    }
}

impl Prefs {
    pub fn show_scrub_previews(&self) -> bool { self.scrub_previews.unwrap_or(false) }
    pub fn show_chapter_marks(&self) -> bool { self.chapter_marks.unwrap_or(false) }
    pub fn remember_choices(&self) -> bool {
        crate::series_prefs::resolve_remember_choices(self.remember_choices, self.remember_choices_migrated)
    }
    pub fn show_up_next_card(&self) -> bool { self.up_next_card.unwrap_or(true) }
    pub fn watch_stats_enabled(&self) -> bool { self.watch_stats.unwrap_or(false) }
    pub fn recap_mode(&self) -> seg::RecapMode { self.recap_mode.unwrap_or(seg::RecapMode::Button) }
    /// Whether any skip-segments behaviour is switched on (the server setup warning follows this).
    pub fn skip_active(&self) -> bool {
        self.auto_skip_intro || self.recap_mode() != seg::RecapMode::Off || self.play_next_on_credits
    }
}

/// Fills preference fields that never had a saved value from the old Lab flags, so users who had
/// a lab enabled keep it enabled after promotion.
fn resolve_legacy(p: &mut Prefs) {
    if p.scrub_previews.is_none() || p.chapter_marks.is_none() {
        let on = crate::labs::legacy_on("trickplay");
        if p.scrub_previews.is_none() { p.scrub_previews = Some(on); }
        if p.chapter_marks.is_none() { p.chapter_marks = Some(on); }
    }
    if !p.remember_choices_migrated {
        p.remember_choices = Some(true);
        p.remember_choices_migrated = true;
    } else if p.remember_choices.is_none() {
        p.remember_choices = Some(true);
    }
    if p.up_next_card.is_none() {
        // Up Next is a normal setting now and on by default; an old enabled lab stays on.
        p.up_next_card = Some(true);
    }
    if p.watch_stats.is_none() {
        p.watch_stats = Some(crate::labs::legacy_on("watch-stats"));
    }
    if p.recap_mode.is_none() {
        // The old lab showed a countdown chip with Cancel (whether or not the old instant
        // "Auto-skip recaps" toggle was on); with the lab off, default to the Skip button.
        p.recap_mode = Some(if crate::labs::legacy_on("skip-recaps-previews") {
            seg::RecapMode::Auto
        } else {
            seg::RecapMode::Button
        });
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
        let mut p: Prefs = std::fs::read(prefs_path()).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        let migrate = p.recap_mode.is_none() || p.up_next_card.is_none() || p.watch_stats.is_none()
            || !p.remember_choices_migrated || p.remember_choices.is_none();
        resolve_legacy(&mut p);
        if migrate { save_prefs(&p); }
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
    with(s, |pl| { apply_sub_prefs(pl, &p); apply_audio_modes(pl, &p); });
    if !p.sleep_timer { clear_sleep(s); }
    crate::now_playing::sync(s);
    save_prefs(&p);
}

fn save_prefs(p: &Prefs) {
    let p = *p;
    std::thread::spawn(move || write_prefs(&p));
}

fn write_prefs(p: &Prefs) {
    let path = prefs_path();
    let _ = std::fs::create_dir_all(path.parent().unwrap());
    let _ = std::fs::write(path, serde_json::to_vec_pretty(p).unwrap_or_default());
}

/// Coalesces rapid volume / mute changes (held arrow keys) into one write of the latest prefs.
static VOLUME_SAVE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

fn save_prefs_soon() {
    let generation = VOLUME_SAVE.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(200));
        if VOLUME_SAVE.load(std::sync::atomic::Ordering::SeqCst) == generation {
            write_prefs(&prefs());
        }
    });
}

pub fn apply_sub_prefs(p: &Playing, prefs: &Prefs) {
    if let Some(m) = &p.player {
        m.set("sub-scale", &format!("{}", prefs.sub_scale));
        m.set("sub-pos", &prefs.sub_pos.to_string());
        m.set("secondary-sub-scale", &format!("{}", prefs.sub_scale));
        m.set("secondary-sub-pos", &prefs.sub_pos.to_string());
    }
}

/// Rebuilds the mpv `af` chain from the saved toggles and the source's channel layout; the `af`
/// property changes live, without restarting playback. With both toggles off the chain is empty,
/// which clears any filters a running player had.
fn apply_audio_modes(p: &mut Playing, prefs: &Prefs) {
    let modes = Modes { dialogue: prefs.dialogue_boost, night: prefs.night_mode };
    let target = if !modes.any() {
        String::new()
    } else {
        let known = p.player.as_ref()
            .and_then(|m| m.get("audio-params/channel-count"))
            .and_then(|v| v.parse::<u32>().ok())
            .or_else(|| p.snap.tracks.iter().find(|t| t.kind == "audio" && t.selected)
                .and_then(|t| t.channels).map(|c| c as u32));
        // Wait for the file's audio parameters before choosing the stereo or surround chain, so a
        // 5.1 track doesn't briefly get the stereo EQ; once loaded, fall back to stereo.
        if known.is_none() && !p.snap.loaded { return; }
        audio_modes::mpv_af(modes, known.unwrap_or(2))
    };
    if target == p.audio_af { return; }
    if let Some(m) = &p.player { m.set("af", &target); }
    p.audio_af = target;
}

/// Whether this edition can apply the Labs audio modes (macOS via mpv, web via Web Audio).
pub fn audio_modes_supported() -> bool { true }

/// Flips one Labs audio toggle, persists it and applies it to the current playback live.
pub fn toggle_audio_mode(s: &mut State, mode: Mode) {
    let p = prefs();
    let on = match mode { Mode::Dialogue => !p.dialogue_boost, Mode::Night => !p.night_mode };
    set_prefs(s, |p| match mode { Mode::Dialogue => p.dialogue_boost = on, Mode::Night => p.night_mode = on });
    with(s, |p| p.mode_notice = Some(Notice::new(audio_modes::notice(mode, on))));
}

static INSTANCE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

/// Plays `item_id` from `resume` seconds: from its download when there is one.
pub fn play(s: &mut State, item_id: String, title: String, subtitle: String, resume: f64) {
    start(s, item_id, title, subtitle, resume, None, None, None, crate::series_prefs::ChoiceHint::Unknown, None, crate::sleep_timer::Timer::default());
}

/// [`play`], with what the caller already knows about the item's series or movie bucket so
/// remembered choices can be loaded before the file opens.
pub fn play_with_hint(s: &mut State, item_id: String, title: String, subtitle: String, resume: f64, hint: crate::series_prefs::ChoiceHint) {
    start(s, item_id, title, subtitle, resume, None, None, None, hint, None, crate::sleep_timer::Timer::default());
}

/// The bucket a queue entry can be hinted into without guessing: movies resolve to their own
/// item, episodes with a known series to that show, and an unknown episode's series waits for
/// its metadata. Only the automatic show queue may inherit the currently playing series.
fn queue_hint(ep: &QueueEp, current_series: Option<&str>, custom_queue: bool) -> crate::series_prefs::ChoiceHint {
    use crate::series_prefs::ChoiceHint;
    if !ep.is_episode { return ChoiceHint::Item; }
    if let Some(series) = &ep.series_id { return ChoiceHint::Series(series.clone()); }
    if !custom_queue && let Some(series) = current_series {
        return ChoiceHint::Series(series.to_string());
    }
    ChoiceHint::Unknown
}

/// One item in a multi-item play/shuffle/queue action.
#[derive(Clone)]
pub struct PlayEntry {
    pub id: String,
    pub title: String,
    pub subtitle: String,
    pub resume: f64,
    pub queue: QueueEp,
}

/// Plays several items in order (or shuffled): the first starts now and the rest wait in the
/// player's queue, which keeps its own entries when the series-episode fetch arrives.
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
    let first = entries[0].clone();
    let queue: Vec<QueueEp> = entries.iter().map(|e| e.queue.clone()).collect();
    let hint = queue_hint(&first.queue, None, true);
    start(s, first.id.clone(), first.title.clone(), first.subtitle.clone(), first.resume, None, None, None, hint, None, crate::sleep_timer::Timer::default());
    if let Some(p) = s.playing.as_mut() {
        p.queue = queue;
        p.queue_custom = true;
    }
    crate::now_playing::sync(s);
}

/// Inserts entries after the current item (Play next) or appends them to the queue. Returns
/// whether a player was open to queue into.
pub fn queue_add(s: &mut State, entries: Vec<QueueEp>, play_next: bool) -> bool {
    if entries.is_empty() { return false; }
    let Some(p) = s.playing.as_mut() else { return false; };
    let mut fresh: Vec<QueueEp> = entries.into_iter().filter(|e| p.queue.iter().all(|q| q.id != e.id)).collect();
    if fresh.is_empty() { return true; }
    if play_next {
        let at = p.queue_index().map(|i| i + 1).unwrap_or(p.queue.len());
        let mut tail = p.queue.split_off(at);
        p.queue.append(&mut fresh);
        p.queue.append(&mut tail);
    } else {
        p.queue.append(&mut fresh);
    }
    p.queue_custom = true;
    crate::now_playing::sync(s);
    true
}

/// Whether the player currently has a queue to add to.
pub fn has_queue(s: &State) -> bool { s.playing.is_some() }

/// [`play`], asking for a particular subtitle stream up front (headless tests).
pub fn play_sub(s: &mut State, item_id: String, title: String, subtitle: String, resume: f64, sub: i64) {
    start(s, item_id, title, subtitle, resume, None, Some(sub), None, crate::series_prefs::ChoiceHint::Unknown, None, crate::sleep_timer::Timer::default());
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
    hint: crate::series_prefs::ChoiceHint,
    seed: Option<Vec<seg::Segment>>,
    mut sleep: crate::sleep_timer::Timer,
) {
    if s.playing.is_some() { stop(s, None); }
    // A restart (next episode, quality or track change) keeps the sleep countdown, but the new
    // decoder starts at its own volume, so there is no old fade left to restore.
    sleep.carry();
    let Some(session) = s.session.clone() else { return };
    let local = crate::downloads::local(s, &item_id);
    let local_path = local.as_ref().map(|(p, _, _)| std::path::PathBuf::from(p));
    let offline = s.offline;
    // Offline there is no server to ask: the download's own index supplies the item's synopsis
    // and the other downloaded episodes of its series as the queue.
    let offline_entry = (offline && local_path.is_some()).then(|| s.dl.get(&item_id).cloned()).flatten();
    let resume = crate::downloads::resume_for(s, &item_id).unwrap_or(resume);
    let gp = prefs();
    let cap = quality(gp.quality);
    let surface = NativeSurface::new();
    if let Some(w) = &s.waker { surface.set_waker(w.clone()); }
    let instance = INSTANCE.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let lab = seg::enabled(s);
    let seeded = seed.is_some();
    let skip = seed.map(seg::Skip::seeded).unwrap_or_default();
    let choices = prefs().remember_choices();
    let mut prefs = crate::series_prefs::Session::new(choices, &session, &item_id, &title);
    prefs.apply_hint(hint);
    let watch = crate::watch_stats::Recorder::begin(crate::watch_stats::enabled(s), &session, &item_id);
    let opened_full_screen = s.full_screen();
    crate::fs_debug(format_args!("player open full_screen={opened_full_screen}"));
    s.playing = Some(Playing {
        instance, item_id: item_id.clone(), title, subtitle, resume, surface, player: None, pb: None,
        snap: Snapshot { paused: false, speed: 1.0, volume: gp.volume, muted: gp.muted, ..Default::default() },
        seek_target: None,
        watch_preview: None,
        error: None, scrub: None, vol_scrub: None, active: Instant::now(), keyboard_focus: false, pending_click: None, pip: false,
        opened_full_screen,
        meta: None, favorite: false, queue: Vec::new(), queue_custom: false, queue_open: false, chapters_open: false, hover: None, drag: None,
        speed_notice: None, sub_notice: None, mode_notice: None,
        transcode_state: TranscodeState::default(), info: PlaybackInfoState::default(), audio_af: String::new(),
        last_scrub_seek: Instant::now(), sheets: Vec::new(),        started: false, last_report: Instant::now(), last_paused: false, local: local.is_some(),
        transcode: false, quality: cap.bits, subs_applied: false,
        subs_on: false, sub_track: None, sub_primary: None, sub_secondary: None,
        auto_sub: false, auto_sub_visible: false, pending_external: None,
        subtitle_providers: std::collections::HashMap::new(), skip, prefs, sleep, watch,
    });
    crate::now_playing::sync(s);
    if lab && !seeded { load_segments(s, instance, item_id.clone()); }
    // Offline local playback has nobody to ask: the local trickplay cache and the download's
    // saved metadata and series downloads are all it needs.
    if local_path.is_none() || !offline {
        load_meta(s, instance, item_id.clone(), lab, local_path.clone());
    } else if let Some(entry) = offline_entry {
        let series = entry.series_id.clone();
        let meta = crate::downloads::offline_meta(&entry);
        let queue = series.as_deref().map(|series| crate::downloads::offline_queue(s, series)).unwrap_or_default();
        if let Some(p) = s.playing.as_mut() {
            p.meta = Some(meta);
            if !queue.is_empty() && queue.iter().any(|e| e.id == p.item_id) { p.queue = queue; }
            if !entry.kind.eq_ignore_ascii_case("Episode") {
                p.prefs.resolve(None);
            } else if let Some(series) = series {
                p.prefs.resolve(Some(series));
            }
        }
    }
    if let Some((path, media_source_id, subs)) = local {
        if api::env_os("SPLICE_DEBUG").is_some() { eprintln!("splice: playing from disk {path}"); }
        let tp_item = item_id.clone();
        let pb = Playback {
            item_id, url: path, media_source_id,
            play_session_id: format!("splice-{instance}-{}", std::process::id()),
            transcode: false, play_method: api::PlayMethod::DirectPlay,
            transcode_info: api::TranscodeInfo::default(),
            streams: Vec::new(), default_audio: None, default_subtitle: None,
        };
        begin(s, instance, Ok(pb), subs, local_path.clone());
        if let Some(lp) = &local_path {
            crate::local_trickplay::start(s, instance, &tp_item, lp, resume);
        }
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
        h.update(move |s, _| begin(s, instance, r, vec![], None));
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
    let (queue, custom, open, opened_full_screen) = (p.queue.clone(), p.queue_custom, p.queue_open, p.opened_full_screen);
    let (audio, sub) = picks(p);
    let source = p.pb.as_ref().map(|pb| pb.media_source_id.clone());
    let choices = p.prefs.clone();
    let sleep = p.sleep;
    if api::env_os("SPLICE_DEBUG").is_some() { eprintln!("splice: quality {} at {at:.1}s", quality(bits).name); }
    start(s, item_id, title, subtitle, at, audio, sub, source, crate::series_prefs::ChoiceHint::Unknown, None, sleep);
    if let Some(n) = s.playing.as_mut() {
        n.queue = queue;
        n.queue_custom = custom;
        n.queue_open = open;
        n.opened_full_screen = opened_full_screen;
        n.prefs = choices;
        n.prefs.restarted(true);
    }
}

/// Applies the remembered series/movie choices to mpv once its tracks are known (Labs). Speed
/// applies as soon as the player is up; audio/subtitle track selection waits for mpv's track list
/// and picks a track by language/flags/title, never by stream index.
fn apply_show_prefs(p: &mut Playing) {
    if p.player.is_none() { return; }
    if p.prefs.needs_speed()
        && let Some(v) = p.prefs.pref_snapshot().and_then(|pr| pr.speed)
    {
        p.snap.speed = v;
        if let Some(m) = &p.player { m.set("speed", &format!("{v}")); }
        if api::env_os("SPLICE_DEBUG").is_some() { eprintln!("splice: applied remembered speed {v}"); }
        p.prefs.mark_speed();
    }
    if p.snap.loaded && !p.snap.tracks.is_empty()
        && (p.prefs.needs_audio() || p.prefs.needs_subtitle())
        && let Some(pref) = p.prefs.pref_snapshot().cloned()
    {
        if p.prefs.needs_audio() {
            if let Some(ap) = &pref.audio
                && let Some(id) = crate::series_prefs::pick_audio(&p.snap.tracks, ap)
            {
                if let Some(m) = &p.player { m.set("aid", &id.to_string()); }
                if api::env_os("SPLICE_DEBUG").is_some() { eprintln!("splice: applied remembered audio track {id}"); }
            }
            p.prefs.mark_audio();
        }
        if p.prefs.needs_subtitle() {
            if let Some(sp) = &pref.subtitle {
                match crate::series_prefs::pick_sub(&p.snap.tracks, sp) {
                    crate::series_prefs::SubPick::Off => {
                        hide_subtitles(p);
                        if api::env_os("SPLICE_DEBUG").is_some() { eprintln!("splice: applied remembered subtitles off"); }
                    }
                    crate::series_prefs::SubPick::Track(id) => {
                        show_subtitle_track(p, id);
                        if api::env_os("SPLICE_DEBUG").is_some() { eprintln!("splice: applied remembered subtitle track {id}"); }
                    }
                    crate::series_prefs::SubPick::Unmatched => {}
                }
            }
            p.prefs.mark_subtitle();
        }
    }
}

/// The Jellyfin indices of the audio and subtitle mpv has selected, matched against the media
/// source's streams. A subtitle is carried over whatever its format: the desktop asks the server
/// to extract or hand it over rather than burn it in, so bitmap tracks survive a quality change.
fn picks(p: &Playing) -> (Option<i64>, Option<i64>) {
    let Some(pb) = &p.pb else { return (None, None) };
    let audio = p.snap.tracks.iter().find(|t| t.kind == "audio" && t.selected)
        .and_then(|t| track_index(&pb.streams, "audio", t));
    let sub = p.snap.tracks.iter().find(|t| t.kind == "sub" && t.selected)
        .and_then(|t| subtitle_index(&pb.streams, &p.snap.tracks, t));
    (audio, sub)
}

/// How closely a media source stream matches a decoder track: the two only share language,
/// title and codec.
fn stream_track_score(s: &api::MediaStream, track: &mpv::Track) -> i32 {
    let norm = |s: &str| s.trim().to_lowercase();
    let lang = track.lang.as_deref().map(norm).filter(|s| !s.is_empty());
    let title = track.title.as_deref().map(norm).filter(|s| !s.is_empty());
    let codec = track.codec.as_deref().map(norm);
    let mut n = 0;
    let sl = s.language.as_deref().map(norm).unwrap_or_default();
    if let Some(l) = &lang && !sl.is_empty() && (sl == *l || sl.starts_with(l.as_str()) || l.starts_with(&sl)) { n += 3; }
    let st = s.title.as_deref().map(norm).unwrap_or_default();
    if let Some(t) = &title && !st.is_empty() && (st == *t || st.contains(t.as_str()) || t.contains(&st)) { n += 2; }
    if let Some(c) = &codec && s.codec.as_deref().is_some_and(|sc| norm(sc) == *c) { n += 1; }
    n
}

/// A subtitle stream the server serves as a file (`DeliveryMethod: External` with a URL).
fn external_subtitle(s: &api::MediaStream) -> bool {
    s.kind.eq_ignore_ascii_case("Subtitle")
        && s.delivery.as_deref().is_some_and(|d| d.eq_ignore_ascii_case("External"))
        && s.delivery_url.is_some()
}

fn external_subtitles(streams: &[api::MediaStream]) -> Vec<&api::MediaStream> {
    streams.iter().filter(|s| external_subtitle(s)).collect()
}

/// An embedded Jellyfin subtitle stream's mpv track: by `ff-index` (the FFmpeg stream index
/// Jellyfin's `Index` comes from), then by the streams' relative order, then by metadata.
fn embedded_subtitle_track<'a>(
    tracks: &'a [mpv::Track],
    streams: &[api::MediaStream],
    stream: &api::MediaStream,
) -> Option<&'a mpv::Track> {
    let subs: Vec<&mpv::Track> = tracks.iter().filter(|t| t.kind == "sub" && !t.external).collect();
    if let Some(t) = subs.iter().find(|t| t.ff_index == Some(stream.index)) { return Some(*t); }
    let embedded: Vec<&api::MediaStream> = streams.iter()
        .filter(|s| s.kind.eq_ignore_ascii_case("Subtitle") && !external_subtitle(s))
        .collect();
    if let Some(t) = embedded.iter().position(|s| s.index == stream.index).and_then(|i| subs.get(i)) {
        return Some(*t);
    }
    let norm = |s: &str| s.trim().to_lowercase();
    let lang = stream.language.as_deref().map(norm).filter(|s| !s.is_empty());
    let title = stream.title.as_deref().map(norm).filter(|s| !s.is_empty());
    let codec = stream.codec.as_deref().map(norm);
    let mut best: Option<(i32, &mpv::Track)> = None;
    let mut tied = false;
    for t in subs {
        let mut n = 0;
        let tl = t.lang.as_deref().map(norm).unwrap_or_default();
        if let Some(l) = &lang && !tl.is_empty() && (tl == *l || tl.starts_with(l.as_str()) || l.starts_with(&tl)) { n += 3; }
        let tt = t.title.as_deref().map(norm).unwrap_or_default();
        if let Some(s) = &title && !tt.is_empty() && (tt == *s || tt.contains(s.as_str()) || s.contains(&tt)) { n += 2; }
        if let Some(c) = &codec && t.codec.as_deref().is_some_and(|tc| norm(tc) == *c) { n += 1; }
        match best {
            Some((b, _)) if n == b => tied = true,
            Some((b, _)) if n < b => continue,
            _ => { best = Some((n, t)); tied = false; }
        }
    }
    match best {
        Some((n, t)) if n > 0 && !tied => Some(t),
        _ => None,
    }
}

/// The Jellyfin subtitle index behind one of mpv's subtitle tracks. External files are added in
/// Jellyfin's order, so their track order maps back to the `External` streams; embedded tracks
/// map by `ff-index`/order/metadata.
fn subtitle_index(streams: &[api::MediaStream], tracks: &[mpv::Track], track: &mpv::Track) -> Option<i64> {
    if track.external {
        let external = external_subtitles(streams);
        let pos = tracks.iter().filter(|t| t.kind == "sub" && t.external).position(|t| t.id == track.id)?;
        return external.get(pos).map(|s| s.index);
    }
    let embedded: Vec<&api::MediaStream> = streams.iter()
        .filter(|s| s.kind.eq_ignore_ascii_case("Subtitle") && !external_subtitle(s))
        .collect();
    if let Some(i) = track.ff_index {
        if let Some(s) = embedded.iter().find(|s| s.index == i) { return Some(s.index); }
    }
    if let Some(i) = tracks.iter().filter(|t| t.kind == "sub" && !t.external).position(|t| t.id == track.id)
        && let Some(s) = embedded.get(i)
    {
        return Some(s.index);
    }
    track_index(streams, "subtitle", track)
}

#[derive(Clone, Copy)]
enum SubtitleChoice {
    Off,
    Stream(i64),
}

/// Rewrites the snapshot's subtitle selected flags from the logical state, so every menu, notice,
/// report and info display sees a hidden preloaded track as off.
fn refresh_sub_selection(p: &Playing, snap: &mut Snapshot) {
    for t in &mut snap.tracks {
        if t.kind == "sub" {
            t.selected = p.subs_on && Some(t.id) == p.sub_track;
        }
    }
}

fn selected_sub_slots(snap: &Snapshot) -> (Option<i64>, Option<i64>) {
    let mut primary = None;
    let mut secondary = None;
    for t in &snap.tracks {
        if t.kind != "sub" || !t.selected { continue; }
        match t.main_selection {
            Some(0) => primary = Some(t.id),
            Some(1) => secondary = Some(t.id),
            _ => {
                if primary.is_none() { primary = Some(t.id); }
                else if secondary.is_none() { secondary = Some(t.id); }
            }
        }
    }
    (primary, secondary)
}

fn refresh_sub_selection_now(p: &mut Playing) {
    let (on, track) = (p.subs_on, p.sub_track);
    for t in &mut p.snap.tracks {
        if t.kind == "sub" { t.selected = on && Some(t.id) == track; }
    }
}

fn note_subtitle_override(p: &mut Playing) {
    if let Some(pending) = &mut p.pending_external {
        pending.touched = true;
        pending.requested_show = false;
    }
}

fn show_subtitle_track(p: &mut Playing, id: i64) {
    note_subtitle_override(p);
    p.auto_sub = false;
    if !p.snap.tracks.iter().any(|t| t.kind == "sub" && t.id == id) {
        if p.sub_primary == Some(id) { p.sub_primary = None; }
        if p.sub_secondary == Some(id) { p.sub_secondary = None; }
        p.sub_track = None;
        p.subs_on = false;
        refresh_sub_selection_now(p);
        hide_subtitles(p);
        return;
    }
    if p.sub_primary != Some(id) && p.sub_secondary == Some(id) {
        p.sub_track = Some(id);
        p.subs_on = true;
        refresh_sub_selection_now(p);
        if let Some(m) = &p.player {
            m.set("sub-visibility", "no");
            m.set("secondary-sub-visibility", "yes");
        }
        return;
    }
    let changed = p.sub_primary != Some(id);
    p.sub_primary = Some(id);
    if p.sub_secondary == Some(id) { p.sub_secondary = None; }
    p.sub_track = Some(id);
    p.subs_on = true;
    refresh_sub_selection_now(p);
    if let Some(m) = &p.player {
        if changed { m.set("sid", &id.to_string()); }
        m.set("secondary-sub-visibility", "no");
        m.set("sub-visibility", "yes");
    }
}

fn hide_subtitles(p: &mut Playing) {
    note_subtitle_override(p);
    p.subs_on = false;
    refresh_sub_selection_now(p);
    if let Some(m) = &p.player {
        m.set("sub-visibility", "no");
        m.set("secondary-sub-visibility", "no");
    }
}

fn preload_subtitles(p: &mut Playing, primary: Option<i64>, secondary: Option<i64>) {
    let secondary = secondary.filter(|id| Some(*id) != primary);
    let (cur_p, cur_s) = (p.sub_primary, p.sub_secondary);
    if cur_p != primary || cur_s != secondary {
        let swap = (primary.is_some() && primary == cur_s)
            || (secondary.is_some() && secondary == cur_p);
        if let Some(m) = &p.player {
            if swap {
                m.set("sid", "no");
                m.set("secondary-sid", "no");
            }
            if swap || cur_p != primary {
                match primary {
                    Some(id) => m.set("sid", &id.to_string()),
                    None => m.set("sid", "no"),
                }
            }
            if swap || cur_s != secondary {
                match secondary {
                    Some(id) => m.set("secondary-sid", &id.to_string()),
                    None => m.set("secondary-sid", "no"),
                }
            }
        }
        p.sub_primary = primary;
        p.sub_secondary = secondary;
    }
    p.subs_on = false;
    p.sub_track = None;
    p.auto_sub = false;
    refresh_sub_selection_now(p);
    if let Some(m) = &p.player {
        m.set("sub-visibility", "no");
        m.set("secondary-sub-visibility", "no");
    }
}

#[derive(Clone)]
struct PendingDownload {
    new_pb: api::Playback,
    stream_index: i64,
    provider: String,
    stream: api::MediaStream,
}

#[derive(Clone)]
struct PendingExternal {
    reply_id: u64,
    stream_index: i64,
    label: String,
    auto_show: bool,
    announce: bool,
    c_target: bool,
    requested_show: bool,
    touched: bool,
    before_ids: Vec<i64>,
    downloaded: Option<PendingDownload>,
}

fn begin_external_select(
    p: &mut Playing, url: &str, label: &str, stream_index: i64, c_target: bool,
    auto_show: bool, announce: bool, downloaded: Option<PendingDownload>,
) {
    let before_ids: Vec<i64> = p.snap.tracks.iter()
        .filter(|t| t.kind == "sub")
        .map(|t| t.id)
        .collect();
    if !p.subs_on {
        if let Some(m) = &p.player {
            m.set("sub-visibility", "no");
            m.set("secondary-sub-visibility", "no");
        }
    }
    p.auto_sub = false;
    let Some(player) = &p.player else { return };
    let reply_id = player.command_tracked(&["sub-add", url, "auto", label]);
    p.pending_external = Some(PendingExternal {
        reply_id, stream_index, label: label.to_string(), auto_show, announce,
        c_target, requested_show: false, touched: false, before_ids, downloaded,
    });
}

fn embedded_subtitle_streams(streams: &[api::MediaStream]) -> Vec<&api::MediaStream> {
    streams.iter()
        .filter(|s| s.kind.eq_ignore_ascii_case("Subtitle") && !external_subtitle(s))
        .collect()
}

fn embedded_subtitle_ordinal(streams: &[api::MediaStream], index: i64) -> Option<i64> {
    embedded_subtitle_streams(streams).iter().position(|s| s.index == index).map(|i| i as i64 + 1)
}

/// The subtitle stream the player will choose on the next C press or startup: remembered
/// per-series choice first, then the server's default. None means subtitles should be off.
fn preferred_subtitle_choice(p: &Playing, pb: &Playback) -> Option<SubtitleChoice> {
    if p.prefs.needs_tracks()
        && let Some(sp) = p.prefs.pref_snapshot().and_then(|pref| pref.subtitle.as_ref())
    {
        match sp {
            crate::series_prefs::SubPref::Off => return Some(SubtitleChoice::Off),
            crate::series_prefs::SubPref::Track { .. } => match crate::series_prefs::pick_sub_stream(&pb.streams, sp) {
                crate::series_prefs::SubPick::Off => return Some(SubtitleChoice::Off),
                crate::series_prefs::SubPick::Track(i) => {
                    if pb.streams.iter().any(|s| s.index == i && s.kind.eq_ignore_ascii_case("Subtitle")) {
                        return Some(SubtitleChoice::Stream(i));
                    }
                }
                crate::series_prefs::SubPick::Unmatched => {}
            }
        }
    }
    if let Some(i) = pb.default_subtitle
        && pb.streams.iter().any(|s| s.index == i && s.kind.eq_ignore_ascii_case("Subtitle"))
    {
        return Some(SubtitleChoice::Stream(i));
    }
    None
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PreloadTarget {
    Embedded(i64),
    External(i64),
}

fn predicted_preferred_id(pb: &Playback) -> Option<i64> {
    let target = pb.default_subtitle?;
    let embedded = embedded_subtitle_streams(&pb.streams);
    if let Some(pos) = embedded.iter().position(|s| s.index == target) {
        return Some(pos as i64 + 1);
    }
    let external = external_subtitles(&pb.streams);
    external.iter().position(|s| s.index == target)
        .map(|pos| (embedded.len() + pos + 1) as i64)
}

/// The subtitle track C turns on while subtitles are off, predicted from the stream metadata
/// before mpv has exposed its track list. Uses the same selection rule as the runtime toggle.
fn predicted_on_id(p: &Playing, pb: &Playback) -> Option<i64> {
    let embedded = embedded_subtitle_streams(&pb.streams).len();
    let external = external_subtitles(&pb.streams).len();
    if embedded + external == 0 { return None; }
    let ids = (1..=embedded as i64).chain((1..=external as i64).map(|i| embedded as i64 + i));
    let tracks: Vec<papi::SubTrack> = ids
        .map(|id| papi::SubTrack { id, label: String::new(), selected: false })
        .collect();
    papi::subtitle_on_choice(&tracks, papi::last_subtitle(&p.item_id), predicted_preferred_id(pb))
        .map(|t| t.id)
}

fn preload_target(p: &Playing, pb: &Playback) -> Option<PreloadTarget> {
    let embedded = embedded_subtitle_streams(&pb.streams);
    let external = external_subtitles(&pb.streams);
    let id = predicted_on_id(p, pb)?;
    if id >= 1 && (id as usize) <= embedded.len() {
        Some(PreloadTarget::Embedded(id))
    } else {
        let pos = id as usize - embedded.len() - 1;
        external.get(pos).map(|s| PreloadTarget::External(s.index))
    }
}

struct StartupSubtitles {
    visible: bool,
    primary: Option<i64>,
    secondary: Option<i64>,
    auto: bool,
}

fn pref_off_resolved(p: &Playing) -> bool {
    p.prefs.needs_tracks()
        && p.prefs.pref_snapshot().and_then(|pref| pref.subtitle.as_ref())
            .is_some_and(|sp| matches!(sp, crate::series_prefs::SubPref::Off))
}

fn subtitle_is_text(stream: &api::MediaStream) -> bool {
    if stream.text { return true; }
    matches!(
        stream.codec.as_deref().map(|c| c.trim().to_ascii_lowercase()).as_deref(),
        Some("srt" | "subrip" | "ass" | "ssa" | "vtt" | "webvtt" | "mov_text" | "ttml" | "dfxp"
            | "sub" | "microdvd" | "smi" | "sami")
    )
}

/// A second, cheap text subtitle track to preload hidden: the next text track in container
/// order after the primary candidate (wrapping). Bitmap subtitles decode continuously even while
/// hidden, so leaving a second PGS/DVD subtitle unloaded avoids paying that cost for a menu
/// switch.
fn secondary_embedded_ordinal(streams: &[api::MediaStream], primary: Option<i64>) -> Option<i64> {
    let embedded = embedded_subtitle_streams(streams);
    if embedded.len() < 2 { return None; }
    let primary_pos = primary.and_then(|p| embedded.iter().position(|s| s.index == p));
    let start = primary_pos.map_or(0, |i| i + 1);
    for offset in 0..embedded.len() {
        let pos = (start + offset) % embedded.len();
        if Some(pos) == primary_pos { continue; }
        if subtitle_is_text(embedded[pos]) { return Some(pos as i64 + 1); }
    }
    None
}

/// Startup subtitle selection. Without a remembered choice or server default, let mpv itself
/// pick the primary track (sid=auto) exactly as before: mpv chooses default and matching forced
/// tracks. A hidden second slot preloads the track C would turn on if mpv picks none. External
/// picks are selected through the pending-request path so the old track never flashes.
fn startup_subtitles(p: &Playing, pb: &Playback, sub_files: &[String]) -> StartupSubtitles {
    if pb.streams.is_empty() {
        if !sub_files.is_empty() {
            let off = pref_off_resolved(p);
            return StartupSubtitles { visible: !off, primary: None, secondary: None, auto: true };
        }
        let off = pref_off_resolved(p);
        return StartupSubtitles { visible: !off, primary: None, secondary: Some(1), auto: true };
    }
    let embedded = embedded_subtitle_streams(&pb.streams);
    match preferred_subtitle_choice(p, pb) {
        Some(SubtitleChoice::Stream(i)) => {
            let stream = pb.streams.iter().find(|s| s.index == i);
            if stream.is_some_and(external_subtitle) {
                let secondary = preload_target(p, pb)
                    .and_then(|target| match target {
                        PreloadTarget::Embedded(id) => Some(id),
                        PreloadTarget::External(_) => (!embedded.is_empty()).then_some(1),
                    });
                StartupSubtitles { visible: false, primary: None, secondary, auto: false }
            } else if let Some(ord) = embedded_subtitle_ordinal(&pb.streams, i) {
                let secondary = secondary_embedded_ordinal(&pb.streams, Some(i));
                StartupSubtitles { visible: true, primary: Some(ord), secondary, auto: false }
            } else {
                StartupSubtitles { visible: false, primary: None, secondary: None, auto: false }
            }
        }
        Some(SubtitleChoice::Off) => {
            match preload_target(p, pb) {
                Some(PreloadTarget::Embedded(id)) => {
                    let secondary = if id != 1 && embedded.len() > 1 {
                        Some(1)
                    } else {
                        let stream = embedded.get(id as usize - 1).map(|s| s.index);
                        stream.and_then(|s| secondary_embedded_ordinal(&pb.streams, Some(s)))
                    };
                    StartupSubtitles { visible: false, primary: Some(id), secondary, auto: false }
                }
                Some(PreloadTarget::External(_)) => {
                    let secondary = (!embedded.is_empty()).then_some(1);
                    StartupSubtitles { visible: false, primary: None, secondary, auto: false }
                }
                None => StartupSubtitles { visible: false, primary: None, secondary: None, auto: false },
            }
        }
        None => {
            let secondary = match preload_target(p, pb) {
                Some(PreloadTarget::Embedded(id)) => Some(id),
                Some(PreloadTarget::External(_)) => (!embedded.is_empty()).then_some(1),
                None => None,
            };
            StartupSubtitles { visible: true, primary: None, secondary, auto: true }
        }
    }
}

/// Adds every External subtitle the server offered through mpv's sub-add (the URL already
/// carries the token) and applies the effective startup subtitle state. Embedded picks were
/// selected by mpv options at open; external picks wait for their command reply before showing.
fn apply_startup_subtitles(p: &mut Playing) {
    let Some(pb) = p.pb.clone() else { return };
    let debug = api::env_os("SPLICE_DEBUG").is_some();
    let selected_stream = match preferred_subtitle_choice(p, &pb) {
        Some(SubtitleChoice::Stream(i)) => pb.streams.iter().find(|s| s.index == i).cloned(),
        _ => None,
    };
    if debug {
        if let Some(sel) = &selected_stream {
            eprintln!("splice: subtitle pick stream={} codec={:?} delivery={:?}", sel.index, sel.codec, sel.delivery);
        }
    }
    let hidden_external = if selected_stream.is_none() && !p.subs_on {
        match preload_target(p, &pb) {
            Some(PreloadTarget::External(index)) => Some(index),
            _ => None,
        }
    } else {
        None
    };
    let external: Vec<api::MediaStream> = external_subtitles(&pb.streams).into_iter().cloned().collect();
    for s in &external {
        let Some(url) = s.delivery_url.as_deref() else { continue };
        let select = selected_stream.as_ref().is_some_and(|sel| sel.index == s.index);
        let preload = hidden_external == Some(s.index);
        if debug {
            eprintln!("splice: sub-add stream={} url={} select={select} preload={preload}", s.index, api::redact_url(url));
        }
        let label = papi::subtitle_stream_label(s);
        if select {
            begin_external_select(p, url, &label, s.index, true, true, false, None);
        } else if preload {
            begin_external_select(p, url, &label, s.index, true, false, false, None);
        } else if let Some(player) = &p.player {
            player.command(&["sub-add", url, "auto", &label]);
        }
    }
    if pb.streams.is_empty() {
        return;
    }
    match selected_stream {
        Some(sel) if external_subtitle(&sel) => {}
        Some(sel) => {
            let track = embedded_subtitle_track(&p.snap.tracks, &pb.streams, &sel)
                .map(|t| t.id)
                .or_else(|| embedded_subtitle_ordinal(&pb.streams, sel.index)
                    .filter(|ord| p.snap.tracks.iter().any(|t| t.kind == "sub" && t.id == *ord)));
            if let Some(id) = track {
                if debug { eprintln!("splice: sid {} for subtitle stream {}", id, sel.index); }
                show_subtitle_track(p, id);
            } else {
                if debug {
                    eprintln!("splice: no mpv subtitle track for stream {}", sel.index);
                }
                if p.sub_primary.is_some_and(|id| !p.snap.tracks.iter().any(|t| t.kind == "sub" && t.id == id)) {
                    p.sub_primary = None;
                }
                if p.sub_secondary.is_some_and(|id| !p.snap.tracks.iter().any(|t| t.kind == "sub" && t.id == id)) {
                    p.sub_secondary = None;
                }
                p.sub_track = None;
                p.subs_on = false;
                refresh_sub_selection_now(p);
                hide_subtitles(p);
            }
        }
        None => {
            if p.pending_external.is_some() {
                p.prefs.mark_subtitle();
                return;
            }
            let plan = startup_subtitles(p, &pb, &[]);
            if plan.auto {
                if !plan.visible {
                    p.sub_track = None;
                    p.subs_on = false;
                    refresh_sub_selection_now(p);
                    hide_subtitles(p);
                }
            } else {
                preload_subtitles(p, plan.primary, plan.secondary);
            }
        }
    }
    p.prefs.mark_subtitle();
}

fn maybe_apply_subtitles(p: &mut Playing) {
    if p.subs_applied || p.snap.tracks.is_empty() || p.pb.is_none() || p.player.is_none() { return; }
    p.subs_applied = true;
    apply_startup_subtitles(p);
}

/// mpv's selected track as a Jellyfin stream index. The two only share language, title and
/// codec, so a unique best match is required when a source has several streams of a kind.
fn track_index(streams: &[api::MediaStream], kind: &str, track: &mpv::Track) -> Option<i64> {
    let same: Vec<&api::MediaStream> = streams.iter().filter(|s| s.kind.eq_ignore_ascii_case(kind)).collect();
    if let [only] = same[..] { return Some(only.index); }
    let mut best: Option<(i32, i64)> = None;
    let mut tied = false;
    for s in same {
        let n = stream_track_score(s, track);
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

/// The mpv subtitle track corresponding to a Jellyfin subtitle stream: embedded tracks match
/// by ff-index/order/metadata, external tracks by their sub-add order.
fn mpv_subtitle_track(streams: &[api::MediaStream], tracks: &[mpv::Track], stream: &api::MediaStream) -> Option<i64> {
    if external_subtitle(stream) {
        let pos = external_subtitles(streams).iter().position(|s| s.index == stream.index)?;
        return tracks.iter().filter(|t| t.kind == "sub" && t.external).nth(pos).map(|t| t.id);
    }
    embedded_subtitle_track(tracks, streams, stream).map(|t| t.id)
}

/// The mpv subtitle track corresponding to the server's default/preferred subtitle stream, when
/// one was picked (and it matches a track the decoder exposes). Uses the same stream-to-track
/// mapping as the hidden preload prediction so C and the preloaded track agree.
fn preferred_subtitle_id(p: &Playing) -> Option<i64> {
    let pb = p.pb.as_ref()?;
    let target = pb.default_subtitle?;
    let stream = pb.streams.iter().find(|s| s.index == target && s.kind.eq_ignore_ascii_case("Subtitle"))?;
    mpv_subtitle_track(&pb.streams, &p.snap.tracks, stream)
}

/// Starts mpv on what `play` found to play.
fn begin(s: &mut State, instance: u64, r: Result<Playback, String>, sub_files: Vec<String>, local_file: Option<std::path::PathBuf>) {
    let Some(h) = s.handle.clone() else { return };
    // Couldn't reach the server for the stream: notice the outage behind the player too.
    if matches!(&r, Err(e) if api::unreachable(e)) { crate::downloads::set_offline(s, true); }
    let Some(p) = s.playing.as_mut().filter(|p| p.instance == instance) else { return };
    match r {
        Err(e) => p.error = Some(e),
        Ok(pb) => {
            let gp = prefs();
            let video_codec = pb.streams.iter()
                .find(|s| s.kind.eq_ignore_ascii_case("Video"))
                .and_then(|s| s.codec.as_deref());
            let lavf = match video_codec {
                Some(codec) => codec.eq_ignore_ascii_case("h264"),
                None => local_file.as_deref().map_or(true, |path| mpv::matroska_is_h264(path)),
            };
            let subs = startup_subtitles(p, &pb, &sub_files);
            let speed = p.prefs.startup_speed();
            let opts = mpv::Options {
                url: pb.url.clone(),
                start: p.resume,
                lavf,
                sub_sid: subs.primary,
                sub_visible: subs.visible,
                sub_auto: subs.auto,
                secondary_sid: subs.secondary,
                title: p.title.clone(),
                silent: api::env_os("SPLICE_TEST_SILENT").is_some(),
                sub_files,
                volume: gp.volume,
                muted: gp.muted,
                speed: speed.unwrap_or(1.0),
            };
            let started = mpv::Player::start(opts, p.surface.clone(), move |ev| {
                h.update(move |s, tx| on_event(s, instance, ev, tx));
            });
            match started {
                Ok(player) => {
                    p.player = Some(player);
                    p.transcode = pb.transcode;
                    p.auto_sub = subs.auto;
                    p.auto_sub_visible = subs.visible;
                    if subs.auto {
                        p.subs_on = false;
                        p.sub_track = None;
                        p.sub_primary = None;
                        p.sub_secondary = subs.secondary;
                    } else {
                        p.subs_on = subs.visible;
                        p.sub_primary = subs.primary;
                        p.sub_secondary = subs.secondary;
                        p.sub_track = if subs.visible { subs.primary } else { None };
                    }
                    p.pending_external = None;
                    if api::env_os("SPLICE_DEBUG").is_some() {
                        for s in pb.streams.iter().filter(|s| s.kind.eq_ignore_ascii_case("Subtitle")) {
                            eprintln!("splice: subtitle stream {} codec={:?} delivery={:?} url={}",
                                s.index, s.codec, s.delivery,
                                s.delivery_url.as_deref().map(api::redact_url).unwrap_or_else(|| "-".into()));
                        }
                        eprintln!("splice: play {} default_subtitle={:?}",
                            if pb.transcode { "transcode" } else { "direct" }, pb.default_subtitle);
                    }
                    p.pb = Some(pb);
                    if let Some(v) = speed {
                        p.snap.speed = v;
                        if p.prefs.is_resolved() { p.prefs.mark_speed(); }
                    }
                    let prefs = prefs();
                    apply_sub_prefs(p, &prefs);
                    apply_audio_modes(p, &prefs);
                    apply_show_prefs(p);
                }
                Err(e) => p.error = Some(e),
            }
        }
    }
    crate::now_playing::sync(s);
}


// ── Local trickplay hooks ─────────────────────────────────────────────────────────────

fn hover_secs(p: &Playing) -> Option<f64> {
    let (x, w) = p.drag.or(p.hover)?;
    if p.snap.duration <= 0.0 { return None; }
    Some((x / w.max(1.0)).clamp(0.0, 1.0) as f64 * p.snap.duration)
}

fn local_trickplay_set(s: &mut State, instance: u64, item: &str, set: crate::trickplay::TrickplaySet) -> bool {
    if !prefs().show_scrub_previews() { return false; }
    let Some(p) = s.playing.as_mut().filter(|p| p.instance == instance && p.item_id == item && p.local()) else {
        return false;
    };
    p.meta.get_or_insert_with(Meta::default).trickplay = Some(set);
    true
}

/// Seeds the player's meta with a cached local trickplay set (no UI wake; called at start).
pub(crate) fn local_trickplay_seed(s: &mut State, instance: u64, item: &str, set: crate::trickplay::TrickplaySet) {
    local_trickplay_set(s, instance, item, set);
}

/// The generator worked out the item's dimensions/count: attach the set and refresh a hover tip.
pub(crate) fn local_trickplay_meta_ui(s: &mut State, tx: &mut Tx, instance: u64, item: &str, set: crate::trickplay::TrickplaySet) {
    if !local_trickplay_set(s, instance, item, set) { return; }
    let secs = s.playing.as_ref().filter(|p| p.instance == instance).and_then(hover_secs);
    if let Some(secs) = secs { crate::trickplay::want_sheet(s, secs); }
    tx.animated();
}

/// A frame was written: if the pointer is over that frame (or the next prefetch), refresh it.
pub(crate) fn local_trickplay_frame_ui(s: &mut State, tx: &mut Tx, instance: u64, item: &str, frame: u32) {
    if !prefs().show_scrub_previews() { return; }
    let Some(p) = s.playing.as_ref().filter(|p| p.instance == instance && p.item_id == item && p.local()) else { return };
    let Some(secs) = hover_secs(p) else { return };
    let Some(tp) = p.meta.as_ref().and_then(|m| m.trickplay.as_ref()).and_then(|set| set.best(crate::scale())) else { return };
    let (sheet, _, _) = tp.locate(secs);
    if frame != sheet && frame != sheet + 1 { return; }
    tx.animated();
    crate::trickplay::want_sheet(s, secs);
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
fn load_meta(s: &mut State, instance: u64, item_id: String, lab: bool, local_path: Option<std::path::PathBuf>) {
    let (Some(session), Some(h)) = (s.session.clone(), s.handle.clone()) else { return };
    let p = prefs();
    let show_previews = p.show_scrub_previews();
    let extras = show_previews || p.show_chapter_marks();
    std::thread::spawn(move || {
        let meta = match papi::meta_with(&session, &item_id, extras) {
            Ok(m) => m,
            Err(e) => { eprintln!("splice: item meta: {e}"); return; }
        };
        let series = meta.series_id.clone();
        let meta_series = series.clone();
        let meta_item = item_id.clone();
        let meta_overview = meta.overview.clone();
        h.update(move |s, _| {
            let Some(p) = s.playing.as_mut().filter(|p| p.instance == instance) else { return };
            p.favorite = meta.favorite;
            p.meta = Some(meta);
            // Keep a custom queue's entry for this item in step with its metadata, so the
            // synopsis survives jumping away and back (series queues carry it already).
            if !meta_overview.trim().is_empty()
                && let Some(e) = p.queue.iter_mut().find(|e| e.id == meta_item)
                && e.overview.trim().is_empty()
            {
                e.overview = meta_overview;
            }
            // A downloaded file uses its local thumbnails, never the server's sheets; the local
            // generator and cache stay behind the scrub previews setting.
            if show_previews && let Some(path) = local_path.as_ref() {
                let local = crate::local_trickplay::cached_set(&meta_item, path);
                if let Some(m) = &mut p.meta { m.trickplay = local; }
            }
            p.prefs.resolve(meta_series);
            apply_show_prefs(p);
            crate::trickplay::want_chapters(s);
            crate::now_playing::sync(s);
            skip_observe(s);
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
                    let urls: Vec<String> = eps.iter().filter_map(|e| s.still_url_w(e.still.as_ref(), 120.0)).collect();
                    s.request_images(urls, crate::images::TIER_BACKGROUND);
                    {
                        let Some(p) = s.playing.as_mut().filter(|p| p.instance == instance) else { return };
                        if !p.queue_custom && p.queue != eps { p.queue = eps; }
                    }
                    // The queue just arrived: the credits may now know there's a next episode.
                    if lab { skip_observe(s); }
                    crate::now_playing::sync(s);
                });
            }            Err(e) => eprintln!("splice: series episodes: {e}"),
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
        let series = p.prefs.series_id().map(str::to_string);
        let hint = queue_hint(&ep, series.as_deref(), p.queue_custom);
        Some((ep, p.queue.clone(), p.queue_custom, p.queue_open, p.opened_full_screen, p.title.clone(), hint, seed, p.sleep))
    };
    let Some((ep, queue, custom, open, opened_full_screen, title, hint, seed, sleep)) = found else { return };
    let resume = if ep.played { 0.0 } else { ep.resume };
    let (new_title, new_sub) = if let Some(sub) = &ep.subtitle {
        (ep.parent.clone().unwrap_or_else(|| ep.title.clone()), sub.clone())
    } else {
        (title, ep.title.clone())
    };
    start(s, ep.id.clone(), new_title, new_sub, resume, None, None, None, hint, seed, sleep);
    if let Some(n) = s.playing.as_mut() {
        n.queue = queue;
        n.queue_custom = custom;
        n.queue_open = open;
        n.opened_full_screen = opened_full_screen;
    }
    crate::now_playing::sync(s);
}

pub fn play_prev(s: &mut State) {
    if crate::watch::previous_item(s) { return; }
    if let Some(id) = s.playing.as_ref().and_then(|p| p.prev()).map(|e| e.id.clone()) { jump(s, &id); }
}
pub fn play_next(s: &mut State) {
    if crate::watch::next_item(s) { return; }
    if let Some(id) = s.playing.as_ref().and_then(|p| p.next()).map(|e| e.id.clone()) { jump(s, &id); }
}

pub fn toggle_queue(s: &mut State, tx: &mut Tx) {
    with(s, |p| { p.queue_open = !p.queue_open; if p.queue_open { p.chapters_open = false; } });
    let open = s.playing.as_ref().is_some_and(|p| p.queue_open);
    // Opening lands on the current episode, with the earlier ones above the viewport.
    if let Some(p) = s.playing.as_ref().filter(|p| p.queue_open)
        && let Some(i) = p.queue_index()
    {
        tx.scroll_key_to(format!("player/queue/{}", p.queue[i].id), 0.0);
    }
    if open { tx.focus_when_shown("player/queue-close", false); }
    else { tx.focus_when_shown("player/queue", false); }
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
    crate::trickplay::want_sheet(s, secs);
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
    crate::trickplay::want_sheet(s, at);
}

fn on_event(s: &mut State, instance: u64, ev: Event, tx: &mut Tx) {
    let up_next_on = prefs().show_up_next_card();
    let watch_group = crate::watch::in_group(s);
    let mut ended_in_group = false;
    let Some(p) = s.playing.as_mut().filter(|p| p.instance == instance) else { return };
    match ev {
        Event::Changed(snap) => {
            p.apply_snapshot(snap);
            if let Some(t) = p.active_preview().or(p.seek_target) { p.snap.time = t; }
            if api::env_os("SPLICE_DEBUG").is_some() {
                eprintln!("splice: t={:.2}/{:.1} paused={} tracks={}", p.snap.time, p.snap.duration, p.snap.paused, p.snap.tracks.len());
            }
            maybe_apply_subtitles(p);
            apply_audio_modes(p, &prefs());
            apply_show_prefs(p);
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
            let (wt, paused, started) = (p.snap.time, p.snap.paused, p.started);
            p.watch.observe(wt, paused, started, false);
            if let Some((path, event)) = what { report(s, path, event); }
            skip_observe(s);
        }
        Event::Seeked(snap) => {
            p.seek_target = None;
            p.apply_snapshot(snap);
            let (wt, paused, started) = (p.snap.time, p.snap.paused, p.started);
            p.watch.observe(wt, paused, started, true);
            maybe_apply_subtitles(p);
            apply_audio_modes(p, &prefs());
            if p.started { report(s, "Playing/Progress", Some("timeupdate")); }
            skip_observe(s);
        }
        Event::CommandReply { id, error, snapshot } => {
            if p.pending_external.as_ref().is_some_and(|pending| pending.reply_id == id) {
                p.finish_external(snapshot, error.is_some());
            }
        }
        Event::Ended { eof: true, .. } => {
            p.seek_target = None;
            p.watch_preview = None;
            p.auto_sub = false;
            p.pending_external = None;
            if p.snap.duration > 0.0 { p.snap.time = p.snap.duration; }
            // The sleep timer's End of episode choice parks paused at the last frame instead of
            // rolling on; one that already fired also blocks autoplay.
            let sleep_on = prefs().sleep_timer;
            let sleep_end = sleep_on && p.sleep.choice == crate::sleep_timer::Choice::EndOfEpisode && !p.sleep.fired();
            if sleep_end {
                if let Some(v) = p.sleep.mark_fired() { set_player_volume(p, v); }
                p.snap.paused = true;
                crate::now_playing::sync(s);
                return;
            }
            if sleep_on && p.sleep.fired() {
                p.snap.paused = true;
                crate::now_playing::sync(s);
                return;
            }
            // A series episode followed by another in the queue rolls on by itself, even when
            // the server has no credits markers (the segment countdown's fallback). Keep
            // watching on the Up Next card opts out of autoplay for this episode.
            let kept_watching = up_next_on && p.skip.kept_watching();
            if watch_group {
                p.snap.paused = true;
                ended_in_group = true;
            } else {
                let next = !kept_watching && s.session.as_ref().is_none_or(|sess| sess.auto_play) && p.next().is_some();
                if next {
                    play_next(s);
                } else {
                    stop(s, Some(tx));
                }
            }
        }
        Event::Ended { eof: false, error } => {
            p.seek_target = None;
            p.watch_preview = None;
            p.auto_sub = false;
            p.pending_external = None;
            p.error = Some(error.unwrap_or_else(|| "Playback stopped.".into()));
        }
    }
    if ended_in_group { crate::watch::on_ended(s); }
    crate::now_playing::sync(s);
    crate::pip::state_changed(s);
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
    #[cfg(not(target_os = "ios"))]
    crate::watch::on_player_closed(s);
    crate::pip::shutdown();
    let Some(mut p) = s.playing.take() else { return };
    crate::subtitle_search::close(s);
    crate::local_trickplay::cancel();
    crate::now_playing::closed(s);
    let watch = std::mem::take(&mut p.watch);
    watch.finish(p.meta.as_ref(), &p.title, &p.subtitle);
    for u in p.sheets.drain(..) { s.forget_image(&u); }
    // A player opened on an already-full-screen window keeps that full screen; one opened
    // windowed owns any full screen it entered while open and leaves it on close. When closing
    // windowed, still ask for windowed unconditionally: it is a host/window no-op if already
    // windowed, and it queues behind an in-flight enter so closing during the animation ends
    // windowed. Never flip a local copy: the real window state is the only source of truth.
    if p.opened_full_screen {
        crate::fs_debug(format_args!("close player keeps pre-existing full_screen (real={})", s.full_screen()));
    } else if let Some(tx) = tx {
        crate::fs_debug(format_args!("request set_full_screen=false source=stop real={}", s.full_screen()));
        tx.set_full_screen(false);
    }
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

// ── Watch Together direct controls (bypass group interception) ──────────────────────

pub fn watch_set_paused(s: &mut State, paused: bool) {
    with(s, |p| {
        if p.snap.paused != paused {
            p.snap.paused = paused;
            p.cmd(&["set", "pause", if paused { "yes" } else { "no" }]);
            if !paused { p.sleep.resume(Instant::now()); }
        }
    });
    crate::now_playing::sync(s);
}

pub fn watch_seek(s: &mut State, secs: f64) {
    with(s, |p| {
        let t = secs.max(0.0);
        if p.preview_target().is_some_and(|v| (v - t).abs() <= 0.5) { p.clear_preview(); }
        p.snap.time = t;
        p.cmd(&["seek", &format!("{t:.3}"), "absolute+exact"]);
    });
    crate::now_playing::sync(s);
}

pub fn watch_set_rate(s: &mut State, rate: f64) {
    with(s, |p| {
        let r = rate.clamp(0.25, 4.0);
        p.snap.speed = r;
        if let Some(m) = &p.player { m.set("speed", &format!("{r:.4}")); }
        // Watch Together's rate is the group's, not this profile's choice: keep a remembered
        // speed from being applied over it, but never record it.
        p.prefs.mark_speed();
    });
}

// ── Commands ─────────────────────────────────────────────────────────────────────────

fn with(s: &mut State, f: impl FnOnce(&mut Playing)) {
    if let Some(p) = s.playing.as_mut() { p.active = Instant::now(); f(p); }
}

pub fn toggle_pause(s: &mut State) {
    if crate::watch::toggle_pause(s) { return; }
    with(s, |p| {
        p.pending_click = None;
        p.snap.paused = !p.snap.paused;
        p.cmd(&["cycle", "pause"]);
        // Resuming after the sleep timer paused playback arms the same duration again.
        if !p.snap.paused { p.sleep.resume(Instant::now()); }
    });
    crate::now_playing::sync(s);
}
/// Defers the pause a single click asks for by [`pstate::CLICK_DELAY`].
pub fn click_pause(s: &mut State, tx: &mut Tx) {
    let delay = pstate::CLICK_DELAY;
    let now = Instant::now();
    let Some(p) = s.playing.as_mut() else { return };
    p.active = now;
    p.pending_click = Some(now + delay);
    tx.wake_after_key(CLICK_WAKE, delay);
    tx.instant();
}

/// A second click within the pending click's window: cancel the deferred pause and return true.
/// Returns false when there is no pending click (a lone click, or one after the window elapsed).
pub fn take_pending_click(s: &mut State, tx: &mut Tx) -> bool {
    let now = Instant::now();
    let Some(p) = s.playing.as_mut() else { return false };
    if p.pending_click.is_some_and(|at| now <= at) {
        p.pending_click = None;
        tx.cancel_wake(CLICK_WAKE);
        true
    } else {
        false
    }
}
pub fn seek_by(s: &mut State, secs: f64) {
    if crate::watch::seek_by(s, secs) { return; }
    with(s, |p| p.cmd(&["seek", &format!("{secs}"), "relative+exact"]));
    crate::now_playing::sync(s);
}
pub fn seek_to(s: &mut State, secs: f64) {
    if crate::watch::seek(s, secs) { return; }
    with(s, |p| { p.snap.time = secs; p.cmd(&["seek", &format!("{secs:.3}"), "absolute+exact"]) });
    crate::now_playing::sync(s);
}

pub fn toggle_chapters(s: &mut State, tx: &mut Tx) {
    with(s, |p| { p.chapters_open = !p.chapters_open; if p.chapters_open { p.queue_open = false; } });
    let open = s.playing.as_ref().is_some_and(|p| p.chapters_open);
    if open { tx.focus_when_shown("player/chapters-close", false); }
    else { tx.focus_when_shown("player/chapters", false); }
    crate::trickplay::want_chapters(s);
}

pub fn jump_chapter(s: &mut State, at: f64) {
    with(s, |p| p.chapters_open = false);
    seek_to(s, at);
}
/// Applies `v` (0–100) to the current playback only; does not change the saved preference.
/// Transient adjustments such as the sleep-timer fade must use this.
pub fn set_volume(s: &mut State, v: f64) {
    with(s, |p| {
        let v = v.clamp(0.0, 100.0);
        p.snap.volume = v;
        if let Some(m) = &p.player { m.set("volume", &format!("{v:.0}")); if v > 0.0 { m.set("mute", "no"); } }
    })
}

/// Sets the decoder's volume without touching the saved preference: used by the sleep timer's
/// fade and by the restore when it pauses.
fn set_player_volume(p: &mut Playing, v: f64) {
    let v = v.clamp(0.0, 100.0);
    p.snap.volume = v;
    if let Some(m) = &p.player { m.set("volume", &format!("{v:.1}")); }
}

/// Picks a sleep-timer duration (or Off) from the player's settings menu, starting or cancelling
/// the countdown. The choice is per playback session and not persisted.
pub fn set_sleep(s: &mut State, choice: crate::sleep_timer::Choice) {
    if !prefs().sleep_timer { return; }
    let now = Instant::now();
    let Some(p) = s.playing.as_mut() else { return };
    p.active = now;
    if let Some(v) = p.sleep.cancel() { set_player_volume(p, v); }
    if choice != crate::sleep_timer::Choice::Off { p.sleep.select(choice, now); }
    // The sleep timer's interplay with the Up Next countdown may have changed.
    skip_observe(s);
}

/// Turns the sleep timer off (the Sleep timer setting was switched off) and restores a fade's volume.
pub fn clear_sleep(s: &mut State) {
    let Some(p) = s.playing.as_mut() else { return };
    if let Some(v) = p.sleep.cancel() { set_player_volume(p, v); }
}

/// Seconds until the sleep timer pauses playback, if it is armed and counting. For End of
/// episode this is the time left in the current item at its current speed.
pub fn sleep_remaining(p: &Playing) -> Option<f64> {
    p.sleep.remaining_secs(Instant::now(), end_of_episode_remaining(p))
}

fn end_of_episode_remaining(p: &Playing) -> Option<f64> {
    (p.snap.loaded && p.snap.duration > 0.0)
        .then(|| ((p.snap.duration - p.snap.time).max(0.0)) / p.snap.speed.max(0.1))
}

fn sleep_end_of_episode_active(s: &State) -> bool {
    s.playing.as_ref().is_some_and(|p| {
        prefs().sleep_timer
            && p.sleep.choice == crate::sleep_timer::Choice::EndOfEpisode && p.sleep.active()
    })
}
/// A user-initiated volume change: applies it live and persists it globally.
pub fn set_volume_user(s: &mut State, v: f64) {
    let v = v.clamp(0.0, 100.0);
    set_volume(s, v);
    if s.playing.is_none() { return; }
    prefs();
    {
        let mut g = PREFS.get().unwrap().lock().unwrap();
        g.volume = v;
        if v > 0.0 { g.muted = false; }
    }
    save_prefs_soon();
}
pub fn toggle_mute(s: &mut State) {
    let muted = s.playing.as_ref().map(|p| !p.snap.muted);
    with(s, |p| { p.snap.muted = !p.snap.muted; p.cmd(&["cycle", "mute"]) });
    let Some(muted) = muted.filter(|_| s.playing.is_some()) else { return };
    prefs();
    PREFS.get().unwrap().lock().unwrap().muted = muted;
    save_prefs_soon();
}
pub fn set_speed(s: &mut State, v: f64) {
    with(s, |p| {
        let v = (v * 100.0).round() / 100.0;
        let v = v.clamp(0.5, 3.0);
        p.snap.speed = v;
        // Announce it in the video's corner; pressing again restarts the pill's timer.
        p.speed_notice = Some(Notice::new(v));
        if let Some(m) = &p.player { m.set("speed", &format!("{v}")); }
        crate::series_prefs::Session::record_speed(&mut p.prefs, v);
        if p.player.is_some() { p.prefs.mark_speed(); }
    });
    crate::now_playing::sync(s);
}
/// `kind` is "aid" or "sid"; `id` "no" turns subtitles off. Updates the track list at once so
/// the controls and the subtitles key see the choice before the decoder's next snapshot, and
/// remembers the subtitle track for this item.
pub fn set_track(s: &mut State, kind: &str, id: &str) {
    let (kind, id) = (kind.to_string(), id.to_string());
    with(s, move |p| {
        if kind == "aid" {
            if let Some(t) = p.snap.tracks.iter().find(|t| t.kind == "audio" && t.id.to_string() == id).cloned() {
                p.prefs.record_audio_track(&t);
            }
            if let Some(m) = &p.player { m.set("aid", &id); }
        } else if kind == "sid" {
            let item_id = p.item_id.clone();
            if id == "no" {
                if p.subs_on {
                    if let Some(tid) = p.sub_track {
                        papi::remember_subtitle(&item_id, tid);
                    }
                } else if let Some(t) = p.snap.tracks.iter().find(|t| t.kind == "sub" && t.selected) {
                    papi::remember_subtitle(&item_id, t.id);
                }
                p.prefs.record_subtitle(crate::series_prefs::SubPref::Off);
                hide_subtitles(p);
            } else if let Ok(tid) = id.parse::<i64>() {
                if let Some(t) = p.snap.tracks.iter().find(|t| t.kind == "sub" && t.id == tid) {
                    papi::remember_subtitle(&item_id, tid);
                    p.prefs.record_sub_track(t);
                }
                show_subtitle_track(p, tid);
            }
        }
    })
}

/// Stream request matching the current playback, plus the streams it already knows, for
/// refreshing the item's streams after a Labs subtitle-search download. The old stream list is
/// kept rather than its indices: Jellyfin renumbers every stream when a sidecar subtitle is added.
pub fn subtitle_refresh_context(s: &State) -> Option<(api::StreamOpts, Vec<api::MediaStream>)> {
    let p = s.playing.as_ref()?;
    let pb = p.pb.as_ref()?;
    let (audio, sub) = picks(p);
    let opts = api::StreamOpts {
        max_bitrate: p.quality as u64,
        max_height: quality(p.quality).height,
        start: 0.0,
        audio_index: audio,
        subtitle_index: sub,
        source_id: Some(pb.media_source_id.clone()),
    };
    Some((opts, pb.streams.clone()))
}

/// Adds the newly downloaded external subtitle to the running mpv through `sub-add` with the
/// server's delivery URL, selects it, and keeps the refreshed stream list for track mapping.
pub fn apply_downloaded_subtitle(
    s: &mut State, new_pb: api::Playback, stream: api::MediaStream, provider: &str,
) -> Result<(), String> {
    let session = s.session.clone();
    let Some(p) = s.playing.as_mut() else {
        return Err("Playback ended before the subtitle could be added.".into());
    };
    if p.item_id != new_pb.item_id {
        return Err("Playback changed before the subtitle could be added.".into());
    }
    let url = session.as_ref()
        .and_then(|session| api::subtitle_delivery_url(session, &new_pb.item_id, &new_pb.media_source_id, &stream))
        .or_else(|| stream.delivery_url.clone().filter(|u| !u.is_empty()))
        .ok_or_else(|| "The subtitle downloaded, but the player couldn't load it. Search online again in a moment.".to_string())?;
    if p.player.is_none() {
        return Err("The player isn't ready for the new subtitle yet.".into());
    }
    let label = papi::subtitle_stream_label(&stream);
    let stream_index = stream.index;
    let provider = provider.trim().to_string();
    p.active = Instant::now();
    begin_external_select(
        p, &url, &label, stream_index, false, true, true,
        Some(PendingDownload { new_pb, stream_index, provider, stream }),
    );
    Ok(())
}

/// "Forget settings for this show" from the player's settings menu: drops the remembered
/// choices and puts the current playback back to the default speed.
pub fn forget_prefs(s: &mut State) {
    with(s, |p| {
        p.prefs.forget();
        p.snap.speed = 1.0;
        if let Some(m) = &p.player { m.set("speed", "1"); }
    });
    crate::now_playing::sync(s);
}

/// The "C" key: turn the active subtitles off (remembering the track), or turn on the item's
/// last-used track, else the server's default/preferred one, else the first track available.
/// Flashes the top-left pill with the outcome, or "No subtitles" when the item has none.
pub fn toggle_subtitles(s: &mut State) {
    let Some(p) = s.playing.as_mut() else { return };
    p.active = Instant::now();
    let item_id = p.item_id.clone();
    if !p.subs_on {
        let pending = p.pending_external.as_ref().map(|pd| (pd.c_target, pd.requested_show));
        if let Some((c_target, requested_show)) = pending {
            if requested_show {
                if let Some(pd) = &mut p.pending_external {
                    pd.requested_show = false;
                }
                p.prefs.record_subtitle(crate::series_prefs::SubPref::Off);
                hide_subtitles(p);
                p.sub_notice = Some(Notice::new("Subtitles off".into()));
                return;
            }
            if c_target || p.subtitle_tracks().is_empty() {
                let Some(pd) = &mut p.pending_external else { return };
                pd.requested_show = true;
                let label = pd.label.clone();
                p.sub_notice = Some(Notice::new(format!("Subtitles: {label}")));
                return;
            }
        }
    }
    let tracks = p.subtitle_tracks();
    let action = papi::subtitle_toggle(&tracks, papi::last_subtitle(&item_id), preferred_subtitle_id(p));
    match action {
        papi::SubtitleToggle::NoTracks => {
            p.sub_notice = Some(Notice::new("No subtitles".into()));
        }
        papi::SubtitleToggle::Off { id } => {
            papi::remember_subtitle(&item_id, id);
            p.prefs.record_subtitle(crate::series_prefs::SubPref::Off);
            hide_subtitles(p);
            p.sub_notice = Some(Notice::new("Subtitles off".into()));
        }
        papi::SubtitleToggle::On { id, label } => {
            papi::remember_subtitle(&item_id, id);
            if let Some(t) = p.snap.tracks.iter().find(|t| t.kind == "sub" && t.id == id).cloned() {
                p.prefs.record_sub_track(&t);
            }
            show_subtitle_track(p, id);
            p.sub_notice = Some(Notice::new(format!("Subtitles: {label}")));
        }
    }
}

/// Hovering the Transcode / Direct stream badge opens its info card and asks for a live
/// session poll; leaving closes it and stops the polling.
pub fn hover_transcode(s: &mut State, inside: bool, tx: &mut Tx) {
    let Some(p) = s.playing.as_mut() else { return };
    if !p.transcode_state.set_open(inside) { return; }
    p.active = Instant::now();
    tx.animated();
    if inside { poll_transcode(s); }
}

/// Polls `/Sessions?deviceId=…` once for the live `TranscodingInfo`, updating the card.
/// Returns whether a synchronous (headless) poll changed the state.
fn poll_transcode(s: &mut State) -> bool {
    let Some(session) = s.session.clone() else { return false };
    let sync = s.sync;
    let handle = s.handle.clone();
    let Some(p) = s.playing.as_mut() else { return false };
    let (open, info) = (p.transcode_state.open, p.transcode_state.info_wanted);
    if (!open && !info) || p.transcode_state.in_flight { return false; }
    let Some(pb) = &p.pb else { return false };
    if pb.play_method == api::PlayMethod::DirectPlay { return false; }
    let (item_id, play_session, instance, generation) = (
        pb.item_id.clone(), pb.play_session_id.clone(), p.instance, p.transcode_state.generation,
    );
    if !sync && handle.is_none() { return false; }
    p.transcode_state.in_flight = true;
    let now = Instant::now();
    if open { p.transcode_state.polled = Some(now); }
    if info { p.transcode_state.info_polled = Some(now); }
    if sync {
        let r = api::live_transcode(&session, &item_id, &play_session);
        apply_live_transcode(s, instance, generation, r)
    } else {
        if let Some(h) = handle {
            std::thread::spawn(move || {
                let r = api::live_transcode(&session, &item_id, &play_session);
                h.update(move |s, _| { apply_live_transcode(s, instance, generation, r); });
            });
        }
        false
    }
}

fn apply_live_transcode(s: &mut State, instance: u64, generation: u32, r: Result<Option<api::LiveTranscode>, String>) -> bool {
    let Some(p) = s.playing.as_mut().filter(|p| p.instance == instance) else { return false };
    p.transcode_state.in_flight = false;
    if (!p.transcode_state.open && !p.transcode_state.info_wanted) || p.transcode_state.generation != generation { return false; }
    match r {
        Ok(Some(live)) => {
            let changed = p.transcode_state.live.as_ref() != Some(&live);
            p.transcode_state.live = Some(live);
            changed
        }
        Ok(None) => false,
        Err(e) => {
            if api::env_os("SPLICE_DEBUG").is_some() { eprintln!("splice: live transcode: {e}"); }
            false
        }
    }
}

pub fn poke(s: &mut State) {
    if let Some(p) = s.playing.as_mut() { p.active = Instant::now(); }
}

/// One key per deadline, so a new press replaces only its own pill's pending wake.
const SPEED_WAKE: WakeKey = WakeKey::new(0x7370_6c69_6365_7370);
const SUB_WAKE: WakeKey = WakeKey::new(0x7375_6274_6974_6c65);
const MODE_WAKE: WakeKey = WakeKey::new(0x6175_6469_6f6d_6f64);
/// A single click's deferred pause, armed on press and cancelled by a second click.
const CLICK_WAKE: WakeKey = WakeKey::new(0x636c_6963_6b70_6175);
const TRANSCODE_WAKE: WakeKey = WakeKey::new(0x7472_616e_7363_6f64);
const INFO_WAKE: WakeKey = WakeKey::new(0x696e_666f_6f766c79);
/// The skip prompt's fade deadline and the next-episode countdown's redraw wake.
const SKIP_WAKE: WakeKey = WakeKey::new(0x736b_6970_7365_6773);
/// The sleep timer's fade step, fade start and pause deadline.
const SLEEP_WAKE: WakeKey = WakeKey::new(0x736c_6565_7074_696d);

fn split_codec(raw: &str) -> (String, String) {
    let s = raw.trim();
    if let Some(open) = s.find(" (") {
        (s[..open].trim().to_string(), s[open + 2..].trim_end_matches(')').trim().to_string())
    } else {
        (s.to_string(), String::new())
    }
}

fn bit_depth(format: &str) -> Option<u32> {
    let f = format.to_ascii_lowercase();
    if f.is_empty() { return None; }
    if f.contains("16le") || f.contains("16be") || f.contains("p016") { return Some(16); }
    if f.contains("12le") || f.contains("12be") || f.contains("p012") { return Some(12); }
    if f.contains("10le") || f.contains("10be") || f.contains("p010") { return Some(10); }
    (f.contains("yuv") || f.contains("nv") || f.contains("rgb") || f.contains("bgr") || f.contains("gray")).then_some(8)
}

fn container_label(raw: &str) -> String {
    let s = raw.trim();
    if s.is_empty() { return String::new(); }
    let l = s.to_ascii_lowercase();
    if l.contains("matroska") { "MKV".into() }
    else if l.contains("webm") { "WebM".into() }
    else if l.contains("mpeg-ts") || l.contains("mpegts") || l.contains("mpeg ts") || l == "ts" { "MPEG-TS".into() }
    else if l.contains("mp4") || l.contains("mov") { "MP4".into() }
    else if l.contains("avi") { "AVI".into() }
    else { s.to_string() }
}

/// Samples the cheap mpv properties the playback info overlay shows. Only called while visible,
/// at most once per `PLAYBACK_INFO_POLL`.
fn sample_playback_info(p: &Playing) -> PlaybackStats {
    let Some(m) = p.player.as_ref() else { return PlaybackStats::default() };
    let num = |k: &str| m.get(k).and_then(|v| v.parse::<f64>().ok()).filter(|v| v.is_finite());
    let opt_num = |k: &str| num(k).filter(|v| *v > 0.0);
    let count = |k: &str| m.get(k).and_then(|v| v.parse::<i64>().ok()).unwrap_or(0).max(0) as u64;
    let vp: serde_json::Value = m.get("video-params")
        .and_then(|s| serde_json::from_str(&s).ok()).unwrap_or(serde_json::Value::Null);
    let ap: serde_json::Value = m.get("audio-params")
        .and_then(|s| serde_json::from_str(&s).ok()).unwrap_or(serde_json::Value::Null);
    let parsed_codec = m.get("video-codec").unwrap_or_default();
    let (video_codec, mut video_profile) = split_codec(&parsed_codec);
    let video_stream = p.pb.as_ref().and_then(|pb| pb.streams.iter()
        .find(|s| s.kind.eq_ignore_ascii_case("video")));
    if (video_profile.is_empty() || video_profile.to_ascii_lowercase().contains("coding"))
        && p.play_method() != api::PlayMethod::Transcode
        && let Some(profile) = video_stream.and_then(|s| s.profile.clone())
    {
        video_profile = profile;
    }
    if video_profile.to_ascii_lowercase().contains("coding") { video_profile.clear(); }
    let width = vp["w"].as_u64().or_else(|| vp["dw"].as_u64()).unwrap_or(0) as u32;
    let height = vp["h"].as_u64().or_else(|| vp["dh"].as_u64()).unwrap_or(0) as u32;
    let pix = vp["hw-pixelformat"].as_str().filter(|s| !s.is_empty())
        .or_else(|| vp["pixelformat"].as_str()).unwrap_or("");
    let gamma = vp["gamma"].as_str().unwrap_or("");
    let primaries = vp["primaries"].as_str().unwrap_or("");
    let mpv_peak = vp.get("max-cll").is_some_and(|v| !v.is_null() && v.as_str().is_none_or(|s| !s.is_empty()))
        || vp["max-luma"].as_f64().is_some_and(|v| v > 203.0)
        || vp["sig-peak"].as_f64().is_some_and(|v| v > 1.0);
    let (hdr, hdr_kind) = pstate::source_hdr_label(
        video_stream.and_then(|s| s.video_range.as_deref()).unwrap_or(""),
        video_stream.and_then(|s| s.dv_profile),
        video_stream.and_then(|s| s.dv_level),
        video_stream.is_some_and(|s| s.hdr10_plus),
        video_stream.and_then(|s| s.color_transfer.as_deref()),
        gamma,
        primaries,
        mpv_peak,
    );
    // What the renderer actually presents: `video-out-params` (after mpv's conversion/tone
    // mapping) plus whether the render thread's surface is an HDR/EDR target.
    let op: serde_json::Value = m.get("video-out-params")
        .and_then(|s| serde_json::from_str(&s).ok()).unwrap_or(serde_json::Value::Null);
    let out_gamma = op["gamma"].as_str().unwrap_or("").to_ascii_lowercase();
    let out_primaries = op["primaries"].as_str().unwrap_or("").to_ascii_lowercase();
    let out_pq = matches!(out_gamma.as_str(), "pq" | "smpte2084" | "bt.2100-pq")
        || (out_primaries.starts_with("bt.2020") && op["sig-peak"].as_f64().is_some_and(|v| v > 1.0));
    let out_hlg = matches!(out_gamma.as_str(), "hlg" | "arib-std-b67" | "bt.2100-hlg");
    let output = if hdr && m.output_hdr() {
        let transfer = if out_pq {
            "PQ"
        } else if out_hlg {
            "HLG"
        } else if matches!(gamma, "pq" | "smpte2084") {
            "PQ"
        } else if matches!(gamma, "hlg" | "arib-std-b67") {
            "HLG"
        } else {
            "HDR"
        };
        format!("HDR ({transfer}, EDR)")
    } else if hdr {
        "SDR (tone-mapped)".into()
    } else {
        "SDR".into()
    };
    let audio_track = p.snap.tracks.iter().find(|t| t.kind == "audio" && t.selected);
    let audio_codec = m.get("audio-codec-name").filter(|s| !s.is_empty())
        .or_else(|| audio_track.and_then(|t| t.codec.clone())).unwrap_or_default();
    let audio_channels = ap["channel-count"].as_u64()
        .or_else(|| ap["channel-count"].as_str().and_then(|v| v.parse().ok()))
        .map(|v| v as u32)
        .or_else(|| audio_track.and_then(|t| t.channels).map(|c| c as u32));
    let audio_layout = ap["channel-layout"].as_str().unwrap_or_default().to_string();
    let hwdec = m.get("hwdec-current").filter(|s| !s.is_empty()).unwrap_or_else(|| "no".into());
    let hw = hwdec != "no" && !hwdec.is_empty();
    let video_bitrate = opt_num("video-bitrate");
    let audio_bitrate = opt_num("audio-bitrate");
    let current_bitrate = (video_bitrate.is_some() || audio_bitrate.is_some())
        .then(|| video_bitrate.unwrap_or(0.0) + audio_bitrate.unwrap_or(0.0))
        .filter(|v| *v > 0.0);
    let container_raw = m.get("file-format").filter(|s| !s.trim().is_empty())
        .or_else(|| p.pb.as_ref().map(|pb| pb.transcode_info.source_container.clone()).filter(|s| !s.is_empty()))
        .unwrap_or_default();
    let fps = num("container-fps").filter(|v| *v > 0.0)
        .or_else(|| opt_num("estimated-vf-fps")).unwrap_or(0.0);
    let cache_secs = num("demuxer-cache-duration").filter(|v| *v >= 0.0).unwrap_or(p.snap.buffered);
    PlaybackStats {
        container: container_label(&container_raw),
        video_codec,
        video_profile,
        width,
        height,
        fps,
        vf_fps: opt_num("estimated-vf-fps"),
        bit_depth: bit_depth(pix),
        hdr,
        hdr_kind,
        output,
        video_bitrate,
        audio_codec,
        audio_channels,
        audio_layout,
        hwdec,
        renderer: if hw { "Metal zero-copy".into() } else { "Metal (SW)".into() },
        frame_drops: count("frame-drop-count"),
        decoder_drops: count("decoder-frame-drop-count"),
        delayed_frames: count("vo-delayed-frame-count"),
        cache_secs,
        current_bitrate,
    }
}

/// Runs on every `poll`: keeps the audio filters in step with the Labs flag (clearing `af` when
/// the lab is switched off), retires the speed, subtitles and audio-mode pills once their time
/// is up (their exit transitions fade out on the animated commit), advances the skip prompt's
/// fade and next-episode countdown, asks the runtime for wakes at those deadlines, and polls the
/// live transcode session only while its card is open.
pub fn tick(s: &mut State, tx: &mut Tx) -> bool {
    crate::now_playing::tick(s, tx);
    let mut changed = crate::pip::tick(s, tx);
    let sleep_on = prefs().sleep_timer;
    let lab = seg::enabled(s);
    let up_next_on = prefs().show_up_next_card();
    let up_next_blocked = up_next_on && up_next_countdown_blocked(s);
    let now = Instant::now();
    let info_on = s.playback_info;
    let mut next = false;
    let mut skip_wake = None;
    let mut skip_seek = None;
    let mut sleep_wake = None;
    let mut info_wake = None;
    let mut info_due = false;
    let mut poll_now = false;
    let mut pause_now = false;
    if let Some(p) = s.playing.as_mut() {
        if let Some(at) = p.pending_click {
            if now >= at {
                p.pending_click = None;
                pause_now = true;
            } else {
                tx.wake_after_key(CLICK_WAKE, at.saturating_duration_since(now));
            }
        }
        apply_audio_modes(p, &prefs());
        let (speed_left, speed_retired) = pstate::tick_notice(&mut p.speed_notice, pstate::SPEED_NOTICE, now);
        if speed_retired { changed = true; } else if let Some(d) = speed_left { tx.wake_after_key(SPEED_WAKE, d); }
        let (sub_left, sub_retired) = pstate::tick_notice(&mut p.sub_notice, pstate::SUB_NOTICE, now);
        if sub_retired { changed = true; } else if let Some(d) = sub_left { tx.wake_after_key(SUB_WAKE, d); }
        let (mode_left, mode_retired) = pstate::tick_notice(&mut p.mode_notice, pstate::MODE_NOTICE, now);
        if mode_retired { changed = true; } else if let Some(d) = mode_left { tx.wake_after_key(MODE_WAKE, d); }
        p.transcode_state.info_wanted = info_on && p.play_method() != api::PlayMethod::DirectPlay;
        poll_now = p.transcode_state.poll_due(now) || p.transcode_state.info_poll_due(now);
        if p.transcode_state.open && !p.transcode_state.in_flight && !poll_now
            && let Some(due) = p.transcode_state.polled.map(|t| t + pstate::TRANSCODE_POLL)
        {
            tx.wake_after_key(TRANSCODE_WAKE, due.saturating_duration_since(now));
        }
        if info_on {
            if p.info.due(now) { info_due = true; }
            info_wake = Some(p.info.polled.map_or(Duration::ZERO, |t| {
                (t + pstate::PLAYBACK_INFO_POLL).saturating_duration_since(now)
            }));
        }
        if lab {
            if up_next_blocked { p.skip.suppress_countdown(); }
            let (duration, chrome) = (p.snap.duration, p.controls_visible());
            let t = p.skip.tick(now, duration, chrome);
            changed |= t.changed;
            next = t.next;
            skip_seek = t.seek;
            skip_wake = t.wake;
        }
        if sleep_on {
            let end_remaining = end_of_episode_remaining(p);
            let cur_volume = p.snap.volume;
            let step = p.sleep.tick(now, cur_volume, end_remaining);
            if let Some(v) = step.set_volume {
                if (p.snap.volume - v).abs() > 0.005 { changed = true; }
                set_player_volume(p, v);
            }
            if step.fire {
                if !p.snap.paused {
                    p.snap.paused = true;
                    p.cmd(&["set", "pause", "yes"]);
                }
                changed = true;
            }
            sleep_wake = step.wake;
        }
    }
    if let Some(wake) = sleep_wake { tx.wake_after_key(SLEEP_WAKE, wake); }
    if let Some(wake) = info_wake { tx.wake_after_key(INFO_WAKE, wake); }
    if info_due {
        if let Some(p) = s.playing.as_mut() {
            let stats = sample_playback_info(p);
            if p.info.mark(now, stats) { changed = true; }
        }
    }
    if let Some(wake) = skip_wake { tx.wake_after_key(SKIP_WAKE, wake); }
    if pause_now {
        toggle_pause(s);
        changed = true;
    }
    if let Some(at) = skip_seek {
        seek_to(s, at);
        changed = true;
    }
    if next && !sleep_end_of_episode_active(s) && !(up_next_on && up_next_countdown_blocked(s)) {
        play_next(s);
        changed = true;
    }
    changed |= crate::watch::tick(s, tx);
    if changed { tx.animated(); }
    if poll_now {
        changed |= poll_transcode(s);
        if changed { tx.animated(); }
        let interval = if s.playing.as_ref().is_some_and(|p| p.transcode_state.open) {
            pstate::TRANSCODE_POLL
        } else {
            pstate::PLAYBACK_INFO_SESSION_POLL
        };
        tx.wake_after_key(TRANSCODE_WAKE, interval);
    }
    changed
}

fn toggle_full_screen_impl(s: &mut State, tx: &mut Tx) {
    if s.playing.is_none() { return; }
    with(s, |p| p.active = Instant::now());
    tx.toggle_full_screen();
}

/// Toggle full screen from a known UI/event source so the debug log names who asked.
pub fn toggle_full_screen_from(s: &mut State, tx: &mut Tx, source: &'static str) {
    if s.playing.is_none() { return; }
    crate::fs_debug(format_args!("request toggle_full_screen source={source} real={}", s.full_screen()));
    toggle_full_screen_impl(s, tx);
}

/// Silent compatibility wrapper for callers that log their own source (the dev soak hook,
/// which also compiles against 0.8.3's playback API).
pub fn toggle_full_screen(s: &mut State, tx: &mut Tx) { toggle_full_screen_impl(s, tx); }

pub fn request_set_full_screen(s: &State, tx: &mut Tx, on: bool, source: &'static str) {
    crate::fs_debug(format_args!("request set_full_screen={on} source={source} real={}", s.full_screen()));
    tx.set_full_screen(on);
}

// ── Labs: skip segments ──────────────────────────────────────────────────────────────

fn skip_flags(s: &State, recap_auto: bool, recap_known: bool) -> seg::Flags {
    let p = prefs();
    seg::Flags {
        auto_intro: p.auto_skip_intro,
        recap_mode: p.recap_mode(),
        next_on_credits: p.play_next_on_credits,
        recap_auto, recap_known,
        up_next: p.show_up_next_card(),
        auto_play: s.session.as_ref().is_none_or(|sess| sess.auto_play),
        countdown_blocked: up_next_countdown_blocked(s),
    }
}

/// The Labs Up Next countdown is suppressed when the sleep timer is "End of episode" or will
/// fire before the next episode could start (the countdown is ten seconds).
fn up_next_countdown_blocked(s: &State) -> bool {
    if !prefs().sleep_timer { return false; }
    let Some(p) = s.playing.as_ref() else { return false };
    if !p.sleep.active() { return false; }
    match p.sleep.choice {
        crate::sleep_timer::Choice::EndOfEpisode => true,
        _ => sleep_remaining(p).is_some_and(|rem| rem <= seg::COUNTDOWN),
    }
}

fn up_next_active(s: &State) -> bool {
    prefs().show_up_next_card() && s.playing.as_ref().is_some_and(|p| p.skip.up_next_active())
}

/// Feeds the playhead to the segment state; seeks over an auto-skipped intro, or starts
/// the next episode when the credits countdown runs out.
fn skip_observe(s: &mut State) {
    if !seg::enabled(s) { return; }
    let (recap_auto, recap_known) = s.playing.as_ref()
        .map(|p| (p.prefs.auto_skip_recaps(), p.prefs.is_resolved()))
        .unwrap_or((false, false));
    let flags = skip_flags(s, recap_auto, recap_known);
    let action = {
        let Some(p) = s.playing.as_mut() else { return };
        let next = p.next().map(|e| e.id.clone());
        let (time, duration) = (p.snap.time, p.snap.duration);
        p.skip.observe(time, duration, flags, next.as_deref(), Instant::now())
    };
    match action {
        Some(seg::Action::Seek(at)) => seek_to(s, at),
        Some(seg::Action::Next) if !sleep_end_of_episode_active(s) => play_next(s),
        _ => {}
    }
}

/// Cancels a running recap/preview auto-skip countdown: remembers "don't auto-skip recaps for
/// this show" in the per-show prefs and leaves the manual Skip button up. Returns true when a
/// countdown was cancelled.
pub fn cancel_recap_auto(s: &mut State) -> bool {
    let Some(p) = s.playing.as_mut() else { return false };
    if !p.skip.cancel_recap_auto(Instant::now()) { return false; }
    p.prefs.record_recap_manual();
    true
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

/// "Keep watching" on the Labs Up Next card (or Escape): dismiss the card, with no
/// autoplay for this episode.
pub fn keep_watching(s: &mut State) {
    if let Some(p) = s.playing.as_mut() { p.skip.dismiss_credits(); }
}

/// Return/Enter while the prompt is up: skips the offered segment, or plays the next episode
/// when the Next Episode card or Labs Up Next card is showing.
pub fn activate_prompt(s: &mut State) -> bool {
    let up_next = up_next_active(s) && s.playing.as_ref().is_some_and(|p| p.next().is_some());
    if up_next { play_next(s); return true; }
    let counting = {
        let Some(p) = s.playing.as_mut() else { return false };
        p.skip.counting_down()
    };
    if counting { play_next(s); return true; }
    let at = {
        let Some(p) = s.playing.as_mut() else { return false };
        // The Return shortcut skips the offered segment even after its button has faded out,
        // while the segment is still the active prompt.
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

/// Player keys: Space, ←/→ (the skip lengths), ↑/↓ (volume), F, M, C (subtitles), S/D (speed
/// ∓0.5×), R (1×), Q (queue), Shift+N/P (next/previous), Escape. Plain keys never fire while a
/// text field holds focus.
pub fn on_key(s: &mut State, ev: &KeyEvent, tx: &mut Tx) -> bool {
    if api::env_os("SPLICE_DEBUG").is_some() { eprintln!("splice: key {:?}", ev.key); }
    if s.playing.is_none() || ev.mods.cmd || ev.mods.ctrl || tx.text_focused() { return false; }
    // While system PiP is showing, the player screen is hidden and the library has the
    // keyboard; the only player shortcut left is P to leave PiP back to the full player.
    if s.playing.as_ref().is_some_and(|p| p.pip) {
        if let Key::Text(t) = &ev.key
            && !ev.mods.shift && t.eq_ignore_ascii_case("p")
            && crate::pip::supported()
        {
            crate::pip::toggle(s, tx);
            tx.instant();
            return true;
        }
        return false;
    }
    let speed = s.playing.as_ref().map_or(1.0, |p| p.snap.speed);
    let volume = s.playing.as_ref().map_or(100.0, |p| p.snap.volume);
    let chapters = crate::trickplay::has_chapters(s);
    match &ev.key {
        Key::Text(t) if t == " " => toggle_pause(s),
        Key::Left if chapters && ev.mods.shift => { crate::trickplay::step_chapter(s, false); }
        Key::Right if chapters && ev.mods.shift => { crate::trickplay::step_chapter(s, true); }
        Key::PageUp if chapters => { crate::trickplay::step_chapter(s, false); }
        Key::PageDown if chapters => { crate::trickplay::step_chapter(s, true); }
        Key::Left => seek_by(s, -(prefs().skip_back as f64)),
        Key::Right => seek_by(s, prefs().skip_forward as f64),
        Key::Up => set_volume_user(s, volume + 5.0),
        Key::Down => set_volume_user(s, volume - 5.0),
        Key::Escape if s.playing.as_ref().is_some_and(|p| p.queue_open) => toggle_queue(s, tx),
        Key::Escape if s.playing.as_ref().is_some_and(|p| p.chapters_open) => toggle_chapters(s, tx),
        Key::Escape if up_next_active(s) => {
            tx.animated();
            keep_watching(s);
            let ring = tx.focus_visible();
            tx.focus_when_shown("player/play", ring);
            return true;
        }
        Key::Escape if seg::enabled(s) && cancel_recap_auto(s) => {
            if tx.focused() == Some("player/recap-cancel") { tx.focus_when_shown("player/skip", false); }
        }
        Key::Escape => {
            let opened_full_screen = s.playing.as_ref().is_some_and(|p| p.opened_full_screen);
            if s.full_screen() && !opened_full_screen {
                crate::fs_debug(format_args!("key Escape full_screen=true owned -> exit full screen"));
                with(s, |p| p.active = Instant::now());
                request_set_full_screen(s, tx, false, "escape");
            } else {
                crate::fs_debug(format_args!(
                    "key Escape full_screen={} opened_full_screen={opened_full_screen} -> close player",
                    s.full_screen(),
                ));
                stop(s, Some(tx));
            }
        }
        Key::Enter if seg::enabled(s) && crate::player_view::return_owns_player(tx) && activate_prompt(s) => {}
        Key::Text(t) => match t.to_lowercase().as_str() {
            "f" => toggle_full_screen_from(s, tx, "key"),
            "m" => toggle_mute(s),
            "c" => toggle_subtitles(s),
            "s" => set_speed(s, speed - 0.5),
            "d" => set_speed(s, speed + 0.5),
            "r" => set_speed(s, 1.0),
            "q" => toggle_queue(s, tx),
            "p" if !ev.mods.shift && crate::pip::supported() => crate::pip::toggle(s, tx),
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
