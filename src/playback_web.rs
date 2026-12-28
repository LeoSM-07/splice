//! The player in a browser. A detached `<video>` decodes (the original file when the browser can
//! play it, otherwise Jellyfin's HLS through hls.js or Safari's native HLS), a small JS bridge in
//! `playback_web.js` pushes every decoded frame into a Rune `NativeSurface`, and this module maps
//! that element onto the same `Playing` state, commands and reports the desktop player uses, so
//! `player_view` draws the identical chrome on both editions. The browser does the decoding and
//! the canvas does the compositing: nothing is layered over the UI, and full screen, the
//! accessibility mirror and the menus all keep working.

use crate::api::{self, Playback};
use crate::audio_modes::{self, Mode};
use crate::player_api::{self as papi, Meta, QueueEp};
use crate::player_state::{self as pstate, Notice, PlaybackInfoState, PlaybackStats, Snapshot, Track, TranscodeState};
use crate::skip_segments as seg;
use crate::State;
use rune::time::Instant;
use rune::{Key, KeyEvent, NativeSurface, Tx, WakeKey};
use serde_json::json;
use std::sync::Mutex;
use std::sync::OnceLock;
use std::time::Duration;
use wasm_bindgen::JsValue;

#[wasm_bindgen::prelude::wasm_bindgen(module = "/src/playback_web.js")]
extern "C" {
    #[wasm_bindgen::prelude::wasm_bindgen(js_name = videoCreate)]
    fn video_create(surface_id: &str) -> String;
    #[wasm_bindgen::prelude::wasm_bindgen(js_name = videoLoad)]
    fn video_load(id: &str, url: &str, hls: bool, start: f64, speed: f64);
    #[wasm_bindgen::prelude::wasm_bindgen(js_name = videoSnapshot)]
    fn video_snapshot(id: &str) -> JsValue;
    #[wasm_bindgen::prelude::wasm_bindgen(js_name = videoInfo)]
    fn video_info(id: &str) -> JsValue;
    #[wasm_bindgen::prelude::wasm_bindgen(js_name = videoCommand)]
    fn video_command(id: &str, name: &str, value: &str) -> String;
    #[wasm_bindgen::prelude::wasm_bindgen(js_name = videoDispose)]
    fn video_dispose(id: &str);
    #[wasm_bindgen::prelude::wasm_bindgen(js_name = videoCaps)]
    fn video_caps() -> JsValue;
}

pub struct Playing {
    instance: u64,
    pub item_id: String,
    pub title: String,
    pub subtitle: String,
    /// Seconds to start at (the resume point), also after a restart.
    resume: f64,
    pub surface: NativeSurface,
    pub player: Option<WebPlayer>,
    pb: Option<Playback>,
    pub snap: Snapshot,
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
    /// Picture in Picture is showing the browser's PiP window; the player screen is hidden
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
    pub queue_custom: bool,
    pub queue_open: bool,
    /// The chapters drawer is open.
    pub chapters_open: bool,
    /// Pointer over the seek bar: (x, bar width) in points.
    pub hover: Option<(f32, f32)>,
    /// Where a drag on the seek bar is: (x, bar width).
    pub drag: Option<(f32, f32)>,
    /// The speed pill, subtitles pill, audio-mode pill and transcode hover card share the
    /// native player's state.
    pub speed_notice: Option<Notice<f64>>,
    pub sub_notice: Option<Notice<String>>,
    pub mode_notice: Option<Notice<&'static str>>,
    pub transcode_state: TranscodeState,
    /// The Developer Tools playback info overlay's latest browser/decoder sample.
    pub info: PlaybackInfoState,
    /// The Labs audio modes last sent to the browser's Web Audio graph.
    audio_applied: (bool, bool),
    last_scrub_seek: Instant,
    /// Optimistic Watch Together target while its seek request is in flight.
    watch_preview: Option<(f64, Instant)>,
    /// Trickplay sheets asked for, oldest first.
    pub(crate) sheets: Vec<String>,
    started: bool,
    last_report: Instant,
    last_paused: bool,
    /// The server is transcoding to HLS rather than sending the original file.
    pub transcode: bool,
    /// The streaming cap this playback asked for, in bits/s (0 for Auto).
    pub quality: u32,
    /// Jellyfin stream indices the play was asked for, kept across a restart.
    audio: Option<i64>,
    sub: Option<i64>,
    /// This browser has an HLS path (native, or MediaSource for hls.js).
    hls: bool,
    /// Media segments (Labs): Skip Intro / Recap / Credits and the next-episode countdown.
    pub skip: seg::Skip,
    /// Remembered per-series/per-movie audio, subtitle and speed choices (Labs).
    pub prefs: crate::series_prefs::Session,
    /// Sleep timer: countdown, fade and restored volume for this player session.
    pub sleep: crate::sleep_timer::Timer,
    /// Labs watch stats: records watched seconds locally while that lab is on.
    pub watch: crate::watch_stats::Recorder,
    /// Provider names for subtitles downloaded in this playback (stream index → provider),
    /// used only to disambiguate menu labels.
    subtitle_providers: std::collections::HashMap<i64, String>,
}

impl Playing {
    pub fn local(&self) -> bool { false }

    /// The player's subtitle menu rows: clean labels from Jellyfin's stream metadata, with
    /// duplicates removed and same-language tracks disambiguated without ever showing a URL.
    pub fn subtitle_tracks(&self) -> Vec<papi::SubTrack> {
        let streams = self.pb.as_ref().map(|pb| pb.streams.as_slice()).unwrap_or(&[]);
        let subs: Vec<&Track> = self.snap.tracks.iter().filter(|t| t.kind == "sub").collect();
        let mapped: Vec<Option<&api::MediaStream>> = subs.iter()
            .map(|t| streams.iter().find(|s| s.kind.eq_ignore_ascii_case("Subtitle") && s.index == t.id))
            .collect();
        papi::subtitle_rows(subs.into_iter().zip(mapped), &self.subtitle_providers)
    }

    pub fn controls_visible(&self) -> bool {
        self.keyboard_focus
            || self.snap.paused || self.player.is_none() || self.error.is_some() || self.scrub.is_some()
            || self.queue_open || self.chapters_open || self.hover.is_some() || self.active.elapsed() < Duration::from_secs(3)
    }

    fn active_preview(&self) -> Option<f64> {
        self.watch_preview.filter(|(_, at)| at.elapsed() < Duration::from_secs(2)).map(|(t, _)| t)
    }

    pub fn preview_seek(&mut self, t: f64) {
        self.watch_preview = Some((t, Instant::now()));
        self.snap.time = t;
    }

    pub fn clear_preview(&mut self) { self.watch_preview = None; }

    fn preview_target(&self) -> Option<f64> { self.active_preview() }

    pub fn display_time(&self) -> f64 { self.active_preview().unwrap_or(self.snap.time) }

    pub fn position(&self) -> f64 { self.scrub.unwrap_or_else(|| self.display_time()) }

    fn cmd(&self, name: &str, value: &str) {
        if let Some(p) = &self.player { p.command(name, value); }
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

/// The JS side's handle on one detached `<video>`, its frame pump, and the Rune surface the
/// frames land in.
pub struct WebPlayer {
    pub(crate) id: String,
    /// Kept so dropping the player unregisters the surface with Rune's JS bridge.
    _surface: rune::web::WebSurfaceHandle,
}

impl WebPlayer {
    fn start(surface: &NativeSurface, surface_id: &str, url: &str, hls: bool, at: f64, volume: f64, muted: bool, speed: f64) -> Result<Self, String> {
        let handle = rune::web::register_surface(surface_id, surface)?;
        let id = video_create(surface_id);
        if id.is_empty() { return Err("The browser couldn't make a video element.".into()); }
        // Apply the global volume/mute before loading so audio starts at the saved values. The
        // chosen speed is applied as the video's default rate as well, so load()/retries keep it.
        let _ = video_command(&id, "volume", &format!("{volume:.0}"));
        let _ = video_command(&id, "mute", if muted { "1" } else { "0" });
        video_load(&id, url, hls, at, speed);
        Ok(WebPlayer { id, _surface: handle })
    }

    fn snapshot(&self) -> (Snapshot, bool, Option<String>) {
        let value = video_snapshot(&self.id);
        let field = |name: &str| js_sys::Reflect::get(&value, &JsValue::from_str(name)).ok();
        let number = |name: &str| field(name).and_then(|v| v.as_f64()).unwrap_or(0.0);
        let flag = |name: &str| field(name).and_then(|v| v.as_bool()).unwrap_or(false);
        let error = field("error").and_then(|v| v.as_string()).filter(|e| !e.is_empty());
        (Snapshot {
            time: number("time"),
            duration: number("duration"),
            paused: flag("paused"),
            volume: number("volume"),
            muted: flag("muted"),
            speed: number("rate"),
            buffering: flag("buffering"),
            buffered: number("buffered"),
            tracks: Vec::new(),
            loaded: flag("loaded"),
            hdr: flag("hdr"),
        }, flag("ended"), error)
    }

    fn command(&self, name: &str, value: &str) -> Option<String> {
        let error = video_command(&self.id, name, value);
        (!error.is_empty()).then_some(error)
    }

    fn sample_info(&self) -> PlaybackStats {
        let value = video_info(&self.id);
        let field = |name: &str| js_sys::Reflect::get(&value, &JsValue::from_str(name)).ok();
        let number = |name: &str| field(name).and_then(|v| v.as_f64());
        let opt = |name: &str| number(name).filter(|v| v.is_finite() && *v > 0.0);
        let dropped = number("dropped").unwrap_or(0.0).max(0.0) as u64;
        let fps = opt("fps").unwrap_or(0.0);
        let bitrate = opt("bitrate");
        PlaybackStats {
            width: number("width").unwrap_or(0.0).max(0.0) as u32,
            height: number("height").unwrap_or(0.0).max(0.0) as u32,
            fps,
            vf_fps: opt("fps"),
            video_bitrate: bitrate,
            current_bitrate: bitrate,
            frame_drops: dropped,
            cache_secs: number("buffered").unwrap_or(0.0).max(0.0),
            hwdec: "browser".into(),
            renderer: "canvas (copy)".into(),
            hdr: false,
            hdr_kind: "SDR".into(),
            output: "Unknown (browser)".into(),
            ..Default::default()
        }
    }
}

/// Merges the browser's live `<video>`/hls.js sample with what Jellyfin's `PlaybackInfo` and
/// live session told us about the source and (for a transcode) the output.
fn sample_web_info(p: &Playing, player: &WebPlayer) -> PlaybackStats {
    let mut st = player.sample_info();
    let Some(pb) = &p.pb else { return st };
    let method = p.play_method();
    let live = p.transcode_state.live.as_ref();
    let info = &pb.transcode_info;
    let video = pb.streams.iter().find(|s| s.kind.eq_ignore_ascii_case("video"));
    let audio = pb.streams.iter().find(|s| s.kind.eq_ignore_ascii_case("audio"));
    let video_direct = if method == api::PlayMethod::Transcode {
        live.and_then(|l| l.video_direct).or(info.video_direct)
    } else { Some(true) };
    let audio_direct = if method == api::PlayMethod::Transcode {
        live.and_then(|l| l.audio_direct).or(info.audio_direct)
    } else { Some(true) };
    let video_changed = method == api::PlayMethod::Transcode && video_direct != Some(true);
    let audio_changed = method == api::PlayMethod::Transcode && audio_direct != Some(true);
    // The browser canvas doesn't expose what compositor range it actually presents, so report
    // the source from Jellyfin's metadata and leave the output explicitly unknown.
    let (source_hdr, source_kind) = pstate::source_hdr_label(
        video.and_then(|s| s.video_range.as_deref()).unwrap_or(""),
        video.and_then(|s| s.dv_profile),
        video.and_then(|s| s.dv_level),
        video.is_some_and(|s| s.hdr10_plus),
        video.and_then(|s| s.color_transfer.as_deref()),
        "", "", false,
    );
    st.hdr = source_hdr;
    st.hdr_kind = source_kind;
    st.output = "Unknown (browser)".into();
    if video_changed {
        st.video_codec = live.and_then(|l| l.video_codec.clone())
            .or_else(|| info.output_video_codec.clone()).unwrap_or_else(|| "h264".into());
        if st.width == 0 { st.width = live.and_then(|l| l.width).or(info.output_width).unwrap_or(0); }
        if st.height == 0 { st.height = live.and_then(|l| l.height).or(info.output_height).unwrap_or(0); }
        st.bit_depth = Some(8);
    } else {
        st.video_codec = video.and_then(|s| s.codec.clone()).unwrap_or_default();
        st.video_profile = video.and_then(|s| s.profile.clone()).unwrap_or_default();
        if st.width == 0 { st.width = video.and_then(|s| s.width).unwrap_or(0); }
        if st.height == 0 { st.height = video.and_then(|s| s.height).unwrap_or(0); }
        let profile = st.video_profile.clone();
        st.bit_depth = if profile.contains("12") { Some(12) }
            else if profile.contains("10") { Some(10) } else { Some(8) };
    }
    if audio_changed {
        st.audio_codec = live.and_then(|l| l.audio_codec.clone())
            .or_else(|| info.output_audio_codec.clone()).unwrap_or_else(|| "aac".into());
        st.audio_channels = live.and_then(|l| l.audio_channels).or(info.output_audio_channels).or(Some(2));
    } else {
        st.audio_codec = audio.and_then(|s| s.codec.clone()).unwrap_or_default();
        st.audio_channels = audio.and_then(|s| s.channels);
    }
    st.container = if method == api::PlayMethod::DirectPlay {
        info.source_container.clone()
    } else {
        info.output_container.clone().unwrap_or_else(|| info.source_container.clone())
    };
    if let Some(live) = live {
        if let Some(bps) = live.bitrate { st.current_bitrate = Some(bps as f64); }
    }
    st
}

impl Drop for WebPlayer {
    fn drop(&mut self) { video_dispose(&self.id); }
}

// ── Preferences: skip lengths, subtitle look and the streaming cap ───────────────────

#[derive(Clone, Copy, Debug, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Prefs {
    pub skip_back: u32,
    pub skip_forward: u32,
    /// Kept for parity with the desktop's player.json; the browser burns subtitles in.
    pub sub_scale: f64,
    pub sub_pos: u32,
    /// The streaming cap, in bits/s (0 is Auto).
    pub quality: u32,
    /// Labs audio modes: speech-band EQ.
    pub dialogue_boost: bool,
    /// Labs audio modes: compression.
    pub night_mode: bool,
    /// Labs (skip segments): jump over intros on their own.
    pub auto_skip_intro: bool,
    /// What to do with recap and preview segments. `None` falls back to the old "Skip recaps and
    /// previews" lab flag on first launch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recap_mode: Option<seg::RecapMode>,
    /// Play the next episode when an episode's credits segment starts (after a countdown).
    pub play_next_on_credits: bool,
    /// Show trickplay thumbnails while scrubbing (`None` falls back to the old trickplay lab).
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
    pub fn skip_active(&self) -> bool {
        self.auto_skip_intro || self.recap_mode() != seg::RecapMode::Off || self.play_next_on_credits
    }
}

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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Quality {
    pub bits: u32,
    pub height: Option<u32>,
    pub name: &'static str,
    pub short: &'static str,
}

pub const QUALITIES: [Quality; 6] = [
    Quality { bits: 0, height: None, name: "Auto (browser)", short: "Auto" },
    Quality { bits: 20_000_000, height: None, name: "20 Mbps", short: "20 Mbps" },
    Quality { bits: 10_000_000, height: Some(1080), name: "10 Mbps 1080p", short: "1080p" },
    Quality { bits: 6_000_000, height: Some(720), name: "6 Mbps 720p", short: "720p" },
    Quality { bits: 3_000_000, height: Some(720), name: "3 Mbps 720p", short: "720p" },
    Quality { bits: 1_500_000, height: Some(480), name: "1.5 Mbps 480p", short: "480p" },
];

pub fn quality(bits: u32) -> Quality { QUALITIES.into_iter().find(|q| q.bits == bits).unwrap_or(QUALITIES[0]) }

static PREFS: OnceLock<Mutex<Prefs>> = OnceLock::new();

pub fn prefs() -> Prefs {
    *PREFS.get_or_init(|| {
        let mut p: Prefs = crate::store::read("player.json")
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        let migrate = p.recap_mode.is_none() || p.up_next_card.is_none() || p.watch_stats.is_none()
            || !p.remember_choices_migrated || p.remember_choices.is_none();
        resolve_legacy(&mut p);
        if migrate { save_prefs(&p); }
        Mutex::new(p)
    }).lock().unwrap()
}

pub fn set_prefs(s: &mut State, f: impl FnOnce(&mut Prefs)) {
    prefs();
    let p = {
        let mut g = PREFS.get().unwrap().lock().unwrap();
        f(&mut g);
        *g
    };
    save_prefs(&p);
    if !p.sleep_timer { clear_sleep(s); }
    crate::now_playing::sync(s);
}

fn save_prefs(p: &Prefs) {
    if let Ok(bytes) = serde_json::to_vec_pretty(p) { crate::store::write("player.json", &bytes); }
}

static INSTANCE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

/// Plays `item_id` from `resume` seconds.
pub fn play(s: &mut State, item_id: String, title: String, subtitle: String, resume: f64) {
    start(s, item_id, title, subtitle, resume, None, None, None, crate::series_prefs::ChoiceHint::Unknown, None, crate::sleep_timer::Timer::default());
}

/// [`play`], with what the caller already knows about the item's series or movie bucket so
/// remembered choices can be loaded before the stream starts.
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

pub fn has_queue(s: &State) -> bool { s.playing.is_some() }

/// [`play`], carrying the selected audio/subtitle indices and the media source across a restart
/// (a quality or track change). `seed` holds the prefetched segments of the episode being
/// jumped to (Labs: skip segments), so it isn't fetched again.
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
    sleep.carry();
    let Some(session) = s.session.clone() else { return };
    let gp = prefs();
    let cap = quality(gp.quality);
    let caps = caps();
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
        instance, item_id: item_id.clone(), title, subtitle, resume, surface: NativeSurface::new(), player: None,
        pb: None, snap: Snapshot { paused: false, speed: 1.0, volume: gp.volume, muted: gp.muted, ..Default::default() },
        error: None, scrub: None, vol_scrub: None, active: Instant::now(), keyboard_focus: false, pending_click: None, pip: false,
        opened_full_screen,
        meta: None, favorite: false, queue: Vec::new(), queue_custom: false, queue_open: false, chapters_open: false, hover: None, drag: None,
        speed_notice: None, sub_notice: None, mode_notice: None,
        transcode_state: TranscodeState::default(), info: PlaybackInfoState::default(), audio_applied: (false, false),
        last_scrub_seek: Instant::now(), watch_preview: None, sheets: Vec::new(),        started: false, last_report: Instant::now(), last_paused: false,
        transcode: false, quality: cap.bits, audio, sub, hls: caps.hls,
        subtitle_providers: std::collections::HashMap::new(), skip, prefs, sleep, watch,
    });
    crate::now_playing::sync(s);
    if lab && !seeded { load_segments(s, instance, item_id.clone()); }
    load_meta(s, instance, item_id.clone(), lab);
    if let Some(msg) = mixed_content(&session) {
        if let Some(p) = s.playing.as_mut() { p.error = Some(msg); }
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
    // What the browser can play has to be probed before leaving the UI thread: the profile rides
    // on this call, and hls.js may not exist yet (it is lazy).
    crate::task::spawn("playback-info", move || {
        let r = api::playback_browser(&session, &item_id, &opts, caps);
        let Some(h) = handle else { return };
        h.update(move |s, _| begin(s, instance, r));
    });
}

/// A hosted page can't load `http://` media; say so before the video element fails silently.
fn mixed_content(session: &api::Session) -> Option<String> {
    let caps = caps();
    (caps.page_https && session.server.starts_with("http://")).then(|| format!(
        "This page is served over HTTPS, so the browser blocks media from the http:// server {}. \
         Use an https:// server address (or open the page over http://localhost).",
        session.server
    ))
}

pub fn browser_caps() -> api::BrowserCaps { caps() }

fn caps() -> api::BrowserCaps {
    let value = video_caps();
    let field = |name: &str| js_sys::Reflect::get(&value, &JsValue::from_str(name)).ok().and_then(|v| v.as_bool()).unwrap_or(false);
    api::BrowserCaps {
        hevc: field("hevc"),
        av1: field("av1"),
        webm: field("webm"),
        hls: field("hls"),
        page_https: field("pageHttps"),
    }
}

/// The audio and subtitle rows the shared chrome draws, from the media source's streams.
fn tracks_from(pb: &Playback, audio: Option<i64>, sub: Option<i64>) -> Vec<Track> {
    let mut seen_indices = std::collections::HashSet::new();
    let mut seen_urls = std::collections::HashSet::new();
    pb.streams.iter().filter_map(|s| {
        let kind = match s.kind.as_str() {
            "Audio" => "audio",
            "Subtitle" if s.text => "sub",
            _ => return None,
        };
        if !seen_indices.insert(s.index) { return None; }
        if let Some(url) = s.delivery_url.as_deref() {
            let key = url.split_once('?').map(|(base, _)| base).unwrap_or(url);
            if !key.is_empty() && !seen_urls.insert(key.to_string()) { return None; }
        }
        Some(Track {
            id: s.index,
            kind: kind.into(),
            title: s.title.clone(),
            lang: s.language.clone(),
            codec: s.codec.clone(),
            selected: if kind == "audio" { audio == Some(s.index) } else { sub == Some(s.index) },
            main_selection: None,
            external: s.is_external,
            forced: s.forced,
            hearing_impaired: s.hearing_impaired,
            channels: None,
            ff_index: None,
        })
    }).collect()
}

fn default_audio(pb: &Playback) -> Option<i64> {
    pb.default_audio
        .or_else(|| pb.streams.iter().find(|s| s.kind == "Audio").map(|s| s.index))
}

/// Rebuilds the browser's Web Audio graph from the saved toggles. With both toggles off the graph
/// is bypassed, leaving the `<video>`'s audio untouched.
fn apply_audio_modes(p: &mut Playing) {
    let prefs = prefs();
    let target = (prefs.night_mode, prefs.dialogue_boost);
    if target == p.audio_applied { return; }
    if let Some(player) = &p.player {
        let _ = player.command("audiomodes", &format!("{}:{}", target.0 as u8, target.1 as u8));
        p.audio_applied = target;
    }
}

/// Whether this browser can apply the Labs audio modes (Web Audio plus the cross-origin media
/// the `<video>` already requires).
pub fn audio_modes_supported() -> bool {
    js_sys::Reflect::get(&video_caps(), &JsValue::from_str("audioModes"))
        .ok().and_then(|v| v.as_bool()).unwrap_or(false)
}

/// Flips one audio toggle, persists it to localStorage and applies it live.
pub fn toggle_audio_mode(s: &mut State, mode: Mode) {
    let cur = prefs();
    let on = match mode { Mode::Dialogue => !cur.dialogue_boost, Mode::Night => !cur.night_mode };
    set_prefs(s, |p| match mode { Mode::Dialogue => p.dialogue_boost = on, Mode::Night => p.night_mode = on });
    if let Some(p) = s.playing.as_mut() {
        p.mode_notice = Some(Notice::new(audio_modes::notice(mode, on)));
        apply_audio_modes(p);
    }
}

/// Plans the remembered audio/subtitle choice for the streams in `pb` (Labs). Marks the choice
/// applied and returns the stream indices to restart with when the server's default differs from
/// what was remembered; None means the current request is already right and the caller can start.
fn pref_selection(p: &mut Playing, pb: &Playback) -> Option<(Option<i64>, Option<i64>)> {
    if !p.prefs.enabled() || !p.prefs.is_resolved() { return None; }
    if !p.prefs.needs_tracks() {
        if p.sub.is_none() && let Some(sub) = pb.default_subtitle { p.sub = Some(sub); }
        return None;
    }
    let pref = p.prefs.pref_snapshot().cloned().unwrap_or_default();
    let streams = &pb.streams;
    let current_audio = p.audio;
    let server_audio = pb.default_audio.or(current_audio)
        .or_else(|| streams.iter().find(|s| s.kind == "Audio").map(|s| s.index));
    let server_sub = pb.default_subtitle;
    let mut want_audio: Option<i64> = None;
    let mut applied = false;
    if let Some(ap) = &pref.audio
        && let Some(i) = crate::series_prefs::pick_audio_stream(streams, ap)
    {
        if Some(i) != server_audio { want_audio = Some(i); }
        applied = true;
    }
    let mut want_sub: Option<i64> = None;
    if let Some(sp) = &pref.subtitle {
        match crate::series_prefs::pick_sub_stream(streams, sp) {
            crate::series_prefs::SubPick::Off => { want_sub = Some(-1); applied = true; }
            crate::series_prefs::SubPick::Track(i) => { want_sub = Some(i); applied = true; }
            crate::series_prefs::SubPick::Unmatched => {}
        }
    }
    let need_audio_restart = want_audio.is_some();
    let need_sub_restart = match want_sub {
        Some(-1) => server_sub.is_some(),
        Some(i) if i >= 0 => server_sub != Some(i),
        _ => false,
    };
    if applied && api::env_os("SPLICE_DEBUG").is_some() {
        eprintln!("splice: remembered streams for {}: audio={:?} sub={:?} (server {:?}/{:?})",
            p.item_id, want_audio, want_sub, server_audio, server_sub);
    }
    p.prefs.mark_tracks();
    if need_audio_restart || need_sub_restart {
        let new_audio = if need_audio_restart { want_audio } else { current_audio };
        let new_sub = if need_sub_restart { want_sub } else { p.sub };
        return Some((new_audio, new_sub));
    }
    if let Some(s) = want_sub { p.sub = Some(s); }
    else if p.sub.is_none() { p.sub = server_sub; }
    None
}

/// Sets the chosen speed on the video: both its current rate and its default rate, so a
/// later media load/retry keeps it. Returns whether the video's real rate now matches.
fn apply_base_rate(p: &mut Playing, v: f64) -> bool {
    let actual = p.player.as_ref().map(|player| {
        let _ = player.command("base-rate", &format!("{v:.4}"));
        player.snapshot().0.speed
    });
    let Some(rate) = actual else { return false };
    p.snap.speed = rate;
    (rate - v).abs() < 0.005
}

/// Marks a remembered speed applied only once the video reports that rate.
fn confirm_speed(p: &mut Playing) {
    if !p.prefs.needs_speed() { return; }
    let Some(v) = p.prefs.pref_snapshot().and_then(|pr| pr.speed) else { return };
    if (p.snap.speed - v).abs() < 0.005 {
        if api::env_os("SPLICE_DEBUG").is_some() { eprintln!("splice: applied remembered speed {v}"); }
        p.prefs.mark_speed();
    }
}

/// Applies a remembered speed to the browser `<video>` (Labs).
fn apply_speed_pref(p: &mut Playing) {
    if !p.prefs.enabled() || !p.prefs.is_resolved() || !p.prefs.needs_speed() { return; }
    let Some(v) = p.prefs.pref_snapshot().and_then(|pr| pr.speed) else { return };
    if apply_base_rate(p, v) { confirm_speed(p); }
}

/// Runs after `meta` resolves the series id for a playback that is already running: applies the
/// remembered choices, restarting the stream once when its audio/subtitle indices differ from
/// the server defaults the initial `PlaybackInfo` asked for.
fn apply_resolved_prefs(s: &mut State, instance: u64) {
    let restart_to = {
        let Some(p) = s.playing.as_mut().filter(|p| p.instance == instance) else { return };
        if !p.prefs.enabled() || !p.prefs.is_resolved() || p.player.is_none() { return; }
        let Some(pb) = p.pb.take() else { return };
        let r = pref_selection(p, &pb);
        if r.is_none() {
            p.snap.tracks = tracks_from(&pb, p.audio, p.sub);
            apply_speed_pref(p);
        }
        p.pb = Some(pb);
        r
    };
    if let Some((audio, sub)) = restart_to { restart(s, audio, sub); }
}

/// Starts the video for what `play` found to play.
fn begin(s: &mut State, instance: u64, r: Result<Playback, String>) {
    let mut restart_to: Option<(Option<i64>, Option<i64>)> = None;
    let mut started = false;
    {
        let Some(p) = s.playing.as_mut().filter(|p| p.instance == instance) else { return };
        match r {
            Err(e) => p.error = Some(e),
            Ok(pb) => {
                if pb.transcode && !p.hls {
                    p.error = Some("This browser can't play the server's HLS transcode (no native HLS and no MediaSource). Safari, Chrome, Edge and Firefox are supported.".into());
                    return;
                }
                if p.audio.is_none() { p.audio = default_audio(&pb); }
                if p.prefs.enabled() && p.sub.is_none() {
                    p.sub = pb.default_subtitle;
                }
                restart_to = if p.prefs.enabled() { pref_selection(p, &pb) } else { None };
                if restart_to.is_none() {
                    let surface_id = format!("splice-player-{instance}");
                    let gp = prefs();
                    let speed = p.prefs.startup_speed();
                    match WebPlayer::start(&p.surface, &surface_id, &pb.url, pb.transcode, p.resume, gp.volume, gp.muted, speed.unwrap_or(1.0)) {
                        Ok(player) => {
                            p.player = Some(player);
                            p.transcode = pb.transcode;
                            p.snap.tracks = tracks_from(&pb, p.audio, p.sub);
                            p.pb = Some(pb);
                            if let Some(actual) = p.player.as_ref().map(|pl| pl.snapshot().0.speed) {
                                p.snap.speed = actual;
                            }
                            confirm_speed(p);
                            apply_audio_modes(p);
                            if p.prefs.enabled() { apply_speed_pref(p); }
                            started = true;
                        }
                        Err(e) => p.error = Some(e),
                    }
                }
            }
        }
    }
    if let Some((audio, sub)) = restart_to {
        restart(s, audio, sub);
        return;
    }
    crate::now_playing::sync(s);
    let started = s.playing.as_ref().is_some_and(|p| p.instance == instance && p.player.is_some());
    if started && let Some(h) = s.handle.clone() { schedule_tick(h, instance); }
}

/// A snapshot-and-report tick while a stream is open, so the paused, buffering and stalled states
/// still update (a paused `<video>` pushes no frames, so Rune's push-driven wakes stop). Each
/// tick schedules the next while this instance is still the one playing.
fn schedule_tick(h: rune::AppHandle<State>, instance: u64) {
    let _ = rune::task::spawn_after("player-tick", Duration::from_millis(400), move || {
        let next = h.clone();
        h.update(move |s, tx| {
            if s.playing.as_ref().is_some_and(|p| p.instance == instance) {
                tick(s, tx);
                schedule_tick(next, instance);
            }
        });
    });
}

/// Labs: fetches the item's media segments once, as playback starts.
fn load_segments(s: &mut State, instance: u64, item_id: String) {
    let (Some(session), Some(h)) = (s.session.clone(), s.handle.clone()) else { return };
    crate::task::spawn("player-segments", move || {
        let segs = seg::fetch(&session, &item_id, 0.0);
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
    let p = prefs();
    let extras = p.show_scrub_previews() || p.show_chapter_marks();
    crate::task::spawn("player-meta", move || {
        let meta = match papi::meta_with(&session, &item_id, extras) {
            Ok(m) => m,
            Err(e) => { eprintln!("splice: item meta: {e}"); return; }
        };
        let series = meta.series_id.clone();
        let meta_series = series.clone();
        let meta_item = item_id.clone();
        let meta_overview = meta.overview.clone();
        h.update(move |s, _| {
            {
                let Some(p) = s.playing.as_mut().filter(|p| p.instance == instance) else { return };
                p.favorite = meta.favorite;
                p.meta = Some(meta);
                p.prefs.resolve(meta_series);
                // Keep a custom queue's entry for this item in step with its metadata, so the
                // synopsis survives jumping away and back (series queues carry it already).
                if !meta_overview.trim().is_empty()
                    && let Some(e) = p.queue.iter_mut().find(|e| e.id == meta_item)
                    && e.overview.trim().is_empty()
                {
                    e.overview = meta_overview;
                }
            }
            apply_resolved_prefs(s, instance);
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
                        if !p.queue_custom && p.queue != eps { p.queue = eps; }
                    }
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
    crate::task::spawn("favorite", move || {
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

/// A drag on the seek bar: previews where it is, and seeks exactly on release.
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
    if p.last_scrub_seek.elapsed() >= Duration::from_millis(200) {
        p.last_scrub_seek = Instant::now();
        p.cmd("seek", &format!("{at:.3}"));
    }
    crate::trickplay::want_sheet(s, at);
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
    crate::task::spawn("player-report", move || {
        if let Err(e) = api::report(&session, path, body) {
            eprintln!("splice: report {path}: {e}");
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
    crate::now_playing::closed(s);
    let watch = std::mem::take(&mut p.watch);
    watch.finish(p.meta.as_ref(), &p.title, &p.subtitle);
    for u in p.sheets.drain(..) { s.forget_image(&u); }
    if p.opened_full_screen {
        crate::fs_debug(format_args!("close player keeps pre-existing full_screen (real={})", s.full_screen()));
    } else if let Some(tx) = tx {
        crate::fs_debug(format_args!("request set_full_screen=false source=stop real={}", s.full_screen()));
        tx.set_full_screen(false);
    }
    let session = s.session.clone();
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
    // Tear the <video> down now: it owns the frame pump and any HLS.js worker.
    drop(p.player.take());
    let handle = s.handle.clone();
    crate::task::spawn("player-stop", move || {
        if let (Some(session), Some(ps)) = (&session, encoding) { api::stop_transcode(session, &ps); }
        if let (Some(session), Some(body)) = (&session, stopped) {
            if let Err(e) = api::report(session, "Playing/Stopped", body) {
                eprintln!("splice: report stopped: {e}");
            }
        }
        if let Some(h) = handle {
            h.update(move |s, _| crate::refresh_after_playback(s));
        }
    });
}

// ── Commands ─────────────────────────────────────────────────────────────────────────

fn with(s: &mut State, f: impl FnOnce(&mut Playing)) {
    if let Some(p) = s.playing.as_mut() { p.active = Instant::now(); f(p); }
}

pub fn watch_set_paused(s: &mut State, paused: bool) {
    with(s, |p| {
        if p.snap.paused != paused {
            p.snap.paused = paused;
            p.cmd(if paused { "pause" } else { "play" }, "");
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
        p.cmd("seek", &format!("{t:.3}"));
        p.last_report = Instant::now() - Duration::from_secs(11);
    });
    crate::now_playing::sync(s);
}

pub fn watch_set_rate(s: &mut State, rate: f64) {
    with(s, |p| {
        let r = rate.clamp(0.25, 4.0);
        let actual = p.player.as_ref().map(|player| {
            // Watch Together's corrections are current-playback only: "rate" never touches the
            // video's default rate, and they are never recorded as this profile's choice.
            let _ = player.command("rate", &format!("{r:.4}"));
            player.snapshot().0.speed
        });
        p.snap.speed = actual.unwrap_or(r);
        // Keep a remembered speed from being applied over the group's rate.
        p.prefs.mark_speed();
    });
}

pub fn toggle_pause(s: &mut State) {
    if crate::watch::toggle_pause(s) { return; }
    with(s, |p| {
        p.pending_click = None;
        p.snap.paused = !p.snap.paused;
        p.cmd(if p.snap.paused { "pause" } else { "play" }, "");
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
    with(s, |p| {
        let at = (p.snap.time + secs).clamp(0.0, p.snap.duration.max(0.0));
        p.snap.time = at;
        p.cmd("seek", &format!("{at:.3}"));
        // The next tick sends a Progress report at the new position, as mpv's Seeked does.
        p.last_report = Instant::now() - Duration::from_secs(11);
    });
    crate::now_playing::sync(s);
}

pub fn seek_to(s: &mut State, secs: f64) {
    if crate::watch::seek(s, secs) { return; }
    with(s, |p| {
        p.snap.time = secs;
        p.cmd("seek", &format!("{secs:.3}"));
        p.last_report = Instant::now() - Duration::from_secs(11);
    });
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
        p.cmd("volume", &format!("{v:.0}"));
        if v > 0.0 { p.snap.muted = false; }
    })
}

/// Sets the video's volume without touching the saved preference: used by the sleep timer's
/// fade and by the restore when it pauses.
fn set_player_volume(p: &mut Playing, v: f64) {
    let v = v.clamp(0.0, 100.0);
    p.snap.volume = v;
    p.cmd("volume", &format!("{v:.1}"));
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
    let p = {
        let mut g = PREFS.get().unwrap().lock().unwrap();
        g.volume = v;
        if v > 0.0 { g.muted = false; }
        *g
    };
    save_prefs(&p);
}

pub fn toggle_mute(s: &mut State) {
    let muted = s.playing.as_ref().map(|p| !p.snap.muted);
    with(s, |p| {
        p.snap.muted = !p.snap.muted;
        p.cmd("mute", if p.snap.muted { "1" } else { "0" });
    });
    let Some(muted) = muted.filter(|_| s.playing.is_some()) else { return };
    prefs();
    let p = {
        let mut g = PREFS.get().unwrap().lock().unwrap();
        g.muted = muted;
        *g
    };
    save_prefs(&p);
}

pub fn set_speed(s: &mut State, v: f64) {
    with(s, |p| {
        let v = (v * 100.0).round() / 100.0;
        let v = v.clamp(0.5, 3.0);
        p.speed_notice = Some(Notice::new(v));
        let applied = apply_base_rate(p, v);
        p.prefs.record_speed(v);
        if applied { confirm_speed(p); }
    });
    crate::now_playing::sync(s);
}

/// `kind` is "aid" or "sid"; `id` "no" turns subtitles off. A track change restarts the stream at
/// the same position (the server burns the new subtitle in, or transcodes the new audio).
pub fn set_track(s: &mut State, kind: &str, id: &str) {
    let value = if id == "no" { None } else { id.parse::<i64>().ok() };
    let (audio, sub) = {
        let Some(p) = s.playing.as_mut() else { return };
        let choices = p.prefs.enabled();
        let (audio, sub) = match kind {
            "aid" if value.is_some() => (value, p.sub),
            "sid" => {
                let item_id = p.item_id.clone();
                if let Some(tid) = value {
                    if p.snap.tracks.iter().any(|t| t.kind == "sub" && t.id == tid) {
                        papi::remember_subtitle(&item_id, tid);
                    }
                } else if let Some(t) = p.snap.tracks.iter().find(|t| t.kind == "sub" && t.selected) {
                    papi::remember_subtitle(&item_id, t.id);
                }
                (p.audio, if choices && value.is_none() { Some(-1) } else { value })
            }
            _ => return,
        };
        if choices {
            match kind {
                "aid" => {
                    let stream = p.pb.as_ref().and_then(|pb| pb.streams.iter()
                        .find(|st| st.kind == "Audio" && Some(st.index) == value).cloned());
                    if let Some(st) = stream { p.prefs.record_audio_stream(&st); }
                }
                "sid" => match value {
                    None => p.prefs.record_subtitle(crate::series_prefs::SubPref::Off),
                    Some(_) => {
                        let stream = p.pb.as_ref().and_then(|pb| pb.streams.iter()
                            .find(|st| st.kind == "Subtitle" && Some(st.index) == value).cloned());
                        if let Some(st) = stream { p.prefs.record_sub_stream(&st); }
                    }
                },
                _ => {}
            }
        }
        (audio, sub)
    };
    if kind == "sid" {
        if let Some(p) = s.playing.as_mut() {
            for t in &mut p.snap.tracks { if t.kind == "sub" { t.selected = sub == Some(t.id); } }
        }
    }
    restart(s, audio, sub);
}

/// Stream request matching the current browser playback, plus the streams it already knows, for
/// refreshing the item's streams after a Labs subtitle-search download. The old stream list is
/// kept rather than its indices: Jellyfin renumbers every stream when a sidecar subtitle is added.
pub fn subtitle_refresh_context(s: &State) -> Option<(api::StreamOpts, Vec<api::MediaStream>)> {
    let p = s.playing.as_ref()?;
    let pb = p.pb.as_ref()?;
    let cap = quality(p.quality);
    let opts = api::StreamOpts {
        max_bitrate: cap.bits as u64,
        max_height: cap.height,
        start: 0.0,
        audio_index: p.audio,
        subtitle_index: p.sub,
        source_id: Some(pb.media_source_id.clone()),
    };
    Some((opts, pb.streams.clone()))
}

/// Selects the newly downloaded subtitle stream in the browser player. The browser burns text
/// subtitles into the transcode, so this takes the same path as picking a subtitle track: restart
/// at the current position with the new SubtitleStreamIndex.
pub fn apply_downloaded_subtitle(
    s: &mut State, new_pb: api::Playback, stream: api::MediaStream, provider: &str,
) -> Result<(), String> {
    let index = stream.index;
    let label = papi::subtitle_stream_label(&stream);
    let audio = {
        let Some(p) = s.playing.as_mut() else {
            return Err("Playback ended before the subtitle could be added.".into());
        };
        if p.item_id != new_pb.item_id {
            return Err("Playback changed before the subtitle could be added.".into());
        }
        p.sub = Some(index);
        papi::remember_subtitle(&p.item_id.clone(), index);
        p.prefs.record_sub_stream(&stream);
        p.subtitle_providers.clear();
        let provider = provider.trim();
        if !provider.is_empty() { p.subtitle_providers.insert(index, provider.to_string()); }
        p.snap.tracks = tracks_from(&new_pb, p.audio, Some(index));
        p.audio
    };
    restart_with_notice(s, audio, Some(index), Some(Notice::new(format!("Subtitles: {label}"))));
    Ok(())
}

/// The "C" key: turn the active subtitles off (remembering the track), or turn on the item's
/// last-used track, else the server's default/preferred one, else the first track available.
/// The browser burns subtitles into the stream, so a change restarts at the same position with
/// the new `SubtitleStreamIndex` (the same path as the subtitles menu) and flashes the pill.
pub fn toggle_subtitles(s: &mut State) {
    let Some(p) = s.playing.as_ref() else { return };
    let item_id = p.item_id.clone();
    let tracks = p.subtitle_tracks();
    let preferred = p.pb.as_ref().and_then(|pb| pb.default_subtitle);
    let action = papi::subtitle_toggle(&tracks, papi::last_subtitle(&item_id), preferred);
    match action {
        papi::SubtitleToggle::NoTracks => {
            if let Some(p) = s.playing.as_mut() {
                p.active = Instant::now();
                p.sub_notice = Some(Notice::new("No subtitles".into()));
            }
        }
        papi::SubtitleToggle::Off { id } => {
            papi::remember_subtitle(&item_id, id);
            let audio = p.audio;
            if let Some(p) = s.playing.as_mut() {
                p.active = Instant::now();
                p.prefs.record_subtitle(crate::series_prefs::SubPref::Off);
                for t in &mut p.snap.tracks { if t.kind == "sub" { t.selected = false; } }
            }
            restart_with_notice(s, audio, None, Some(Notice::new("Subtitles off".into())));
        }
        papi::SubtitleToggle::On { id, label } => {
            papi::remember_subtitle(&item_id, id);
            let audio = p.audio;
            if let Some(p) = s.playing.as_mut() {
                p.active = Instant::now();
                if let Some(st) = p.pb.as_ref().and_then(|pb| pb.streams.iter()
                    .find(|st| st.kind == "Subtitle" && st.index == id).cloned())
                {
                    p.prefs.record_sub_stream(&st);
                } else if let Some(t) = p.snap.tracks.iter()
                    .find(|t| t.kind == "sub" && t.id == id).cloned()
                {
                    p.prefs.record_sub_track(&t);
                }
                for t in &mut p.snap.tracks { if t.kind == "sub" { t.selected = t.id == id; } }
            }
            restart_with_notice(s, audio, Some(id), Some(Notice::new(format!("Subtitles: {label}"))));
        }
    }
}

/// Restarts the current item at its position with the given streams (a quality or track change).
fn restart(s: &mut State, audio: Option<i64>, sub: Option<i64>) {
    restart_with_notice(s, audio, sub, None);
}

fn restart_with_notice(s: &mut State, audio: Option<i64>, sub: Option<i64>, notice: Option<Notice<String>>) {
    let Some(p) = s.playing.as_ref() else { return };
    let (item_id, title, subtitle) = (p.item_id.clone(), p.title.clone(), p.subtitle.clone());
    let at = if p.snap.loaded { p.snap.time } else { p.resume };
    let (queue, custom, open, opened_full_screen) = (p.queue.clone(), p.queue_custom, p.queue_open, p.opened_full_screen);
    let source = p.pb.as_ref().map(|pb| pb.media_source_id.clone());
    let speed_notice = p.speed_notice.clone();
    let sub_notice = notice.or_else(|| p.sub_notice.clone());
    let mode_notice = p.mode_notice.clone();
    let choices = p.prefs.clone();
    let sleep = p.sleep;
    start(s, item_id, title, subtitle, at, audio, sub, source, crate::series_prefs::ChoiceHint::Unknown, None, sleep);
    if let Some(n) = s.playing.as_mut() {
        n.queue = queue;
        n.queue_custom = custom;
        n.queue_open = open;
        n.opened_full_screen = opened_full_screen;
        n.speed_notice = speed_notice;
        n.sub_notice = sub_notice;
        n.mode_notice = mode_notice;
        n.prefs = choices;
        n.prefs.restarted(false);
    }
    crate::now_playing::sync(s);
}

/// "Forget settings for this show" from the player's settings menu: drops the remembered
/// choices and puts the current playback back to the default speed.
pub fn forget_prefs(s: &mut State) {
    with(s, |p| {
        p.prefs.forget();
        if !apply_base_rate(p, 1.0) && p.player.is_none() { p.snap.speed = 1.0; }
    });
    crate::now_playing::sync(s);
}

/// Changes the streaming cap; a stream that is already playing restarts at the same position.
pub fn set_quality(s: &mut State, bits: u32) {
    if prefs().quality == bits { return; }
    set_prefs(s, |p| p.quality = bits);
    let Some(p) = s.playing.as_ref() else { return };
    let (audio, sub) = (p.audio, p.sub);
    restart(s, audio, sub);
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

/// Polls `/Sessions?deviceId=…` once for the live `TranscodingInfo` while the card is open.
fn poll_transcode(s: &mut State) {
    let (Some(session), Some(handle)) = (s.session.clone(), s.handle.clone()) else { return };
    let Some(p) = s.playing.as_mut() else { return };
    let (open, info) = (p.transcode_state.open, p.transcode_state.info_wanted);
    if (!open && !info) || p.transcode_state.in_flight { return; }
    let Some(pb) = &p.pb else { return };
    if pb.play_method == api::PlayMethod::DirectPlay { return; }
    let (item_id, play_session, instance, generation) = (
        pb.item_id.clone(), pb.play_session_id.clone(), p.instance, p.transcode_state.generation,
    );
    p.transcode_state.in_flight = true;
    let now = Instant::now();
    if open { p.transcode_state.polled = Some(now); }
    if info { p.transcode_state.info_polled = Some(now); }
    crate::task::spawn("player-transcode", move || {
        let r = api::live_transcode(&session, &item_id, &play_session);
        handle.update(move |s, tx| {
            let Some(p) = s.playing.as_mut().filter(|p| p.instance == instance) else { return };
            p.transcode_state.in_flight = false;
            if (!p.transcode_state.open && !p.transcode_state.info_wanted) || p.transcode_state.generation != generation { return; }
            match r {
                Ok(Some(live)) => {
                    if p.transcode_state.live.as_ref() != Some(&live) {
                        p.transcode_state.live = Some(live);
                        tx.animated();
                    }
                }
                Ok(None) => {}
                Err(e) => eprintln!("splice: live transcode: {e}"),
            }
        });
    });
}

pub fn poke(s: &mut State) {
    if let Some(p) = s.playing.as_mut() { p.active = Instant::now(); }
}

const SPEED_WAKE: WakeKey = WakeKey::new(0x7370_6c69_6365_7370);
const SUB_WAKE: WakeKey = WakeKey::new(0x7375_6274_6974_6c65);
const MODE_WAKE: WakeKey = WakeKey::new(0x6175_6469_6f6d_6f64);
/// A single click's deferred pause, armed on press and cancelled by a second click.
const CLICK_WAKE: WakeKey = WakeKey::new(0x636c_6963_6b70_6175);
/// The sleep timer's fade step, fade start and pause deadline.
const SLEEP_WAKE: WakeKey = WakeKey::new(0x736c_6565_7074_696d);
const INFO_WAKE: WakeKey = WakeKey::new(0x696e_666f_6f766c79);
const TRANSCODE_WAKE: WakeKey = WakeKey::new(0x7472_616e_7363_6f64);

/// Runs on every `poll` and on the player's own ticker: keeps the Web Audio graph in step with
/// the Labs flag, reads the `<video>` snapshot into `snap`, sends the Playing / Progress reports
/// the desktop player sends, retires the pills, and polls the live transcode session only while
/// its card is open or the playback info overlay is visible.
pub fn tick(s: &mut State, tx: &mut Tx) -> bool {
    crate::now_playing::tick(s, tx);
    let mut changed = crate::pip::tick(s, tx);
    let sleep_on = prefs().sleep_timer;
    let info_on = s.playback_info;
    let now = Instant::now();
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
        apply_audio_modes(p);
        let (speed_left, speed_retired) = pstate::tick_notice(&mut p.speed_notice, pstate::SPEED_NOTICE, now);
        if speed_retired { changed = true; } else if let Some(d) = speed_left { tx.wake_after_key(SPEED_WAKE, d); }
        let (sub_left, sub_retired) = pstate::tick_notice(&mut p.sub_notice, pstate::SUB_NOTICE, now);
        if sub_retired { changed = true; } else if let Some(d) = sub_left { tx.wake_after_key(SUB_WAKE, d); }
        let (mode_left, mode_retired) = pstate::tick_notice(&mut p.mode_notice, pstate::MODE_NOTICE, now);
        if mode_retired { changed = true; } else if let Some(d) = mode_left { tx.wake_after_key(MODE_WAKE, d); }
        p.transcode_state.info_wanted = info_on && p.play_method() != api::PlayMethod::DirectPlay;
        if info_on { tx.wake_after_key(INFO_WAKE, pstate::PLAYBACK_INFO_POLL); }
    }
    let poll_now = s.playing.as_ref().is_some_and(|p| p.transcode_state.poll_due(now) || p.transcode_state.info_poll_due(now));
    if poll_now {
        poll_transcode(s);
        let interval = if s.playing.as_ref().is_some_and(|p| p.transcode_state.open) {
            pstate::TRANSCODE_POLL
        } else {
            pstate::PLAYBACK_INFO_SESSION_POLL
        };
        tx.wake_after_key(TRANSCODE_WAKE, interval);
    }
    if pause_now {
        toggle_pause(s);
        changed = true;
    }
    let mut what: Option<(&'static str, Option<&'static str>)> = None;
    let mut stop_now = false;
    let mut play_next_on_end = false;
    let watch_group = crate::watch::in_group(s);
    let mut watch_ended = false;
    let snapshot = s.playing.as_mut().and_then(|p| {
        let (snap, ended, error) = p.player.as_ref()?.snapshot();
        Some((p.snap.tracks.clone(), snap, ended, error))
    });
    if let Some((tracks, mut snap, ended, error)) = snapshot
        && let Some(p) = s.playing.as_mut()
    {
        snap.tracks = tracks;
        if let Some(e) = error && p.error.as_deref() != Some(e.as_str()) {
            p.error = Some(e);
        }
        if snap != p.snap {
            p.snap = snap;
            changed = true;
        }
        confirm_speed(p);
        let (wt, paused, started) = (p.snap.time, p.snap.paused, p.started && p.snap.loaded);
        p.watch.observe(wt, paused, started, false);
        if ended && watch_group {
            p.snap.paused = true;
            changed = true;
            watch_ended = true;
        } else if ended {
            // End of episode parks paused on the last frame instead of rolling on; a timer that
            // already fired also blocks autoplay.
            if sleep_on && p.sleep.choice == crate::sleep_timer::Choice::EndOfEpisode && !p.sleep.fired() {
                if let Some(v) = p.sleep.mark_fired() { set_player_volume(p, v); }
                p.snap.paused = true;
                changed = true;
            } else if sleep_on && p.sleep.fired() {
                p.snap.paused = true;
            } else {
                stop_now = true;
                let kept_watching = prefs().show_up_next_card() && p.skip.kept_watching();
                play_next_on_end = !kept_watching && s.session.as_ref().is_none_or(|sess| sess.auto_play) && {
                    let index = p.queue.iter().position(|e| e.id == p.item_id);
                    index.is_some_and(|i| i + 1 < p.queue.len())
                };
            }
        } else if !p.started && p.snap.loaded {
            p.started = true;
            what = Some(("Playing", None));
        } else if p.started && p.snap.paused != p.last_paused {
            what = Some(("Playing/Progress", Some(if p.snap.paused { "pause" } else { "unpause" })));
        } else if p.started && p.last_report.elapsed() >= Duration::from_secs(10) {
            what = Some(("Playing/Progress", Some("timeupdate")));
        }
    }
    if info_on && s.playing.as_ref().is_some_and(|p| p.info.due(now)) {
        let sampled = s.playing.as_ref().and_then(|p| p.player.as_ref().map(|player| sample_web_info(p, player)));
        if let Some(stats) = sampled {
            if let Some(p) = s.playing.as_mut() {
                if p.info.mark(now, stats) { changed = true; }
            }
        }
    }
    if watch_ended {
        crate::watch::on_ended(s);
    }
    if stop_now {
        // A series episode followed by another in the queue rolls on by itself, even when the
        // server has no credits markers (the segment countdown's fallback).
        if play_next_on_end {
            play_next(s);
            crate::now_playing::sync(s);
        } else {
            stop(s, Some(tx));
        }
        return true;
    }
    if let Some((path, event)) = what { report(s, path, event); }
    let mut sleep_wake = None;
    if sleep_on && let Some(p) = s.playing.as_mut() {
        let end_remaining = end_of_episode_remaining(p);
        let cur_volume = p.snap.volume;
        let step = p.sleep.tick(now, cur_volume, end_remaining);
        if let Some(v) = step.set_volume {
            if (cur_volume - v).abs() > 0.005 { changed = true; }
            set_player_volume(p, v);
        }
        if step.fire {
            if !p.snap.paused {
                p.snap.paused = true;
                p.cmd("pause", "");
            }
            changed = true;
        }
        sleep_wake = step.wake;
    }
    if let Some(wake) = sleep_wake { tx.wake_after_key(SLEEP_WAKE, wake); }
    // Labs: skip segments (observe the playhead, run the skip fade and the next countdown).
    if seg::enabled(s) {
        skip_observe(s);
        let now = Instant::now();
        let outcome = {
            let Some(p) = s.playing.as_mut() else { return changed };
            let (duration, chrome) = (p.snap.duration, p.controls_visible());
            p.skip.tick(now, duration, chrome)
        };
        if let Some(wake) = outcome.wake { tx.wake_after_key(SKIP_WAKE, wake); }
        if outcome.changed { changed = true; }
        let blocked = prefs().show_up_next_card() && up_next_countdown_blocked(s);
        if blocked && let Some(p) = s.playing.as_mut() { p.skip.suppress_countdown(); }
        if let Some(at) = outcome.seek {
            seek_to(s, at);
            changed = true;
        }
        if outcome.next && !sleep_end_of_episode_active(s) && !blocked {
            play_next(s);
            crate::now_playing::sync(s);
            return true;
        }
    }
    changed |= crate::watch::tick(s, tx);
    crate::now_playing::sync(s);
    changed
}

fn toggle_full_screen_impl(s: &mut State, tx: &mut Tx) {
    if s.playing.is_none() { return; }
    with(s, |p| p.active = Instant::now());
    tx.toggle_full_screen();
}

pub fn toggle_full_screen_from(s: &mut State, tx: &mut Tx, source: &'static str) {
    if s.playing.is_none() { return; }
    crate::fs_debug(format_args!("request toggle_full_screen source={source} real={}", s.full_screen()));
    toggle_full_screen_impl(s, tx);
}

pub fn toggle_full_screen(s: &mut State, tx: &mut Tx) { toggle_full_screen_impl(s, tx); }

pub fn request_set_full_screen(s: &State, tx: &mut Tx, on: bool, source: &'static str) {
    crate::fs_debug(format_args!("request set_full_screen={on} source={source} real={}", s.full_screen()));
    tx.set_full_screen(on);
}

// ── Labs: skip segments ──────────────────────────────────────────────────────────────

const SKIP_WAKE: WakeKey = WakeKey::new(0x736b_6970_7365_6773);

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

pub const SPEEDS: [f64; 6] = [0.5, 1.0, 1.5, 2.0, 2.5, 3.0];

/// Player keys: Space, ←/→ (the skip lengths), ↑/↓ (volume), F, M, C (subtitles), S/D (speed
/// ∓0.5×), R (1×), Q (queue), Shift+N/P (next/previous), Escape. Plain keys never fire while a
/// text field holds focus.
pub fn on_key(s: &mut State, ev: &KeyEvent, tx: &mut Tx) -> bool {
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
    let at = js_sys::Date::new(&JsValue::from_f64(js_sys::Date::now() + secs.max(0.0) * 1000.0));
    let h = at.get_hours();
    let m = at.get_minutes();
    format!("{}:{m:02} {}", if h % 12 == 0 { 12 } else { h % 12 }, if h < 12 { "AM" } else { "PM" })
}
