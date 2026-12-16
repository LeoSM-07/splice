//! UI-free playback session policy shared by native AVPlayer clients and available to Rune
//! adapters: `PlaybackInfo` preparation (metadata, artwork, skip segments, next-up queue,
//! per-show preferences), the Playing / Progress / Stopped reporting state machine, seek-drift
//! detection, skip-segment auto-seek / next-episode autoplay, and the action list the host
//! player (`AVPlayer` or mpv) should execute.
//!
//! The host owns the decoder: it sends [`PlayerSnapshot`]s (time, paused, ready, ended, closed)
//! and executes the returned [`PlaybackAction`]s. All network work runs on blocking threads via
//! [`crate::task::spawn`], keeping the same cadence as the Rune iOS player.

use crate::api::{self, DeviceProfile, Playback, Session, StreamOpts};
use crate::player_api::{self as papi, Meta, QueueEp};
use crate::series_prefs::{self, SubPick};
use crate::skip_segments::{self as seg, Flags, Segment, Skip};
use crate::time::Instant;
use crate::watch_stats::Recorder;
use serde_json::json;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::Duration;

/// How often a host should tick [`PlaybackSession::tick`] (matches the Rune iOS player).
pub const TICK: f64 = 0.5;
/// Progress reports while playing.
pub const REPORT_EVERY: Duration = Duration::from_secs(10);

/// Configuration for one playback session/item. Defaults are conservative (direct play,
/// reporting cadence, no skip UI); hosts fill from their preferences.
#[derive(Clone, Debug)]
pub struct PlaybackOptions {
    /// Master switch for skip-segment logic (labs / Playback setting).
    pub skip_enabled: bool,
    /// Whether Recap/Preview segments (the "Skip recaps and previews" lab) are active.
    pub recaps: bool,
    pub auto_intro: bool,
    pub auto_recap: bool,
    pub next_on_credits: bool,
    /// Labs Up Next card: credits trigger a countdown with the next-episode card.
    pub up_next: bool,
    /// Jellyfin's `EnableNextEpisodeAutoPlay` (from the session unless overridden false).
    pub auto_play: bool,
    pub countdown_blocked: bool,
    /// Remembered per-series/per-movie audio, subtitle and speed choices.
    pub remember_choices: bool,
    /// Record locally watched time for watch stats (Labs) while this session plays.
    pub watch_stats: bool,
    pub max_bitrate: u64,
    pub max_height: Option<u32>,
    pub audio_index: Option<i64>,
    pub subtitle_index: Option<i64>,
    pub source_id: Option<String>,
    /// Device profile advertised in `PlaybackInfo`; defaults to the current target's profile
    /// (AppleMobile on iOS, AppleTv on tvOS, Desktop elsewhere).
    pub device_profile: DeviceProfile,
}

impl Default for PlaybackOptions {
    fn default() -> Self {
        PlaybackOptions {
            skip_enabled: true,
            recaps: false,
            auto_intro: false,
            auto_recap: false,
            next_on_credits: true,
            up_next: false,
            auto_play: true,
            countdown_blocked: false,
            remember_choices: false,
            watch_stats: false,
            max_bitrate: 0,
            max_height: None,
            audio_index: None,
            subtitle_index: None,
            source_id: None,
            device_profile: api::default_device_profile(),
        }
    }
}

/// A snapshot of the host player's state, sent to [`PlaybackSession::tick`].
#[derive(Clone, Debug, Default)]
pub struct PlayerSnapshot {
    pub time: f64,
    pub duration: f64,
    pub paused: bool,
    pub muted: bool,
    pub volume: f64,
    pub rate: f64,
    pub ready: bool,
    pub ended: bool,
    pub closed: bool,
    pub pip: bool,
    pub error: Option<String>,
}

impl PlayerSnapshot {
    fn sanitized(mut self) -> Self {
        if self.rate == 0.0 { self.rate = 1.0; }
        self
    }
}

/// Everything a prepared item gives the host player before it starts.
#[derive(Clone, Debug)]
pub struct ReadyInfo {
    pub item_id: String,
    pub title: String,
    pub subtitle: String,
    pub url: String,
    pub media_source_id: String,
    pub play_session_id: String,
    pub transcode: bool,
    /// Full playback decision (play method, transcode details, streams, defaults).
    pub playback: Playback,
    pub meta: Option<Meta>,
    /// Primary image bytes for the Now Playing/AVKit artwork (best-effort).
    pub artwork: Option<Vec<u8>>,
    /// Series episode queue (empty for movies / when not fetched yet).
    pub queue: Vec<QueueEp>,
    /// The item's media segments (empty when skip is off or the server has none).
    pub segments: Vec<Segment>,
}

/// Events returned by [`PlaybackSession::tick`] / [`PlaybackSession::stop`].
#[derive(Clone, Debug)]
pub enum PlaybackEvent {
    Ready(Box<ReadyInfo>),
    Failed(String),
    /// The current episode ended and the next one is being prepared (no action needed; a
    /// `Ready` or `Failed` event follows).
    LoadingNext { item_id: String, title: String, subtitle: String, resume: f64 },
    Closed,
}

/// Player control actions the host executes.
#[derive(Clone, Debug, PartialEq)]
pub enum PlaybackAction {
    /// Seek the player to this position in seconds.
    Seek(f64),
    /// Start/resume playback.
    Play,
    /// Pause playback (not currently emitted by the policy, kept for completeness).
    Pause,
    SelectAudio { index: i64, language: Option<String>, title: Option<String> },
    SelectSubtitle { index: i64, language: Option<String>, title: Option<String> },
    DisableSubtitles,
    /// Clear the host's "ended" state before loading the next item.
    ClearEnded,
    /// No next episode / user closed / failed: close the player.
    Close,
}

/// What the player chrome needs to draw the skip button or the Up Next card.
#[derive(Clone, Debug, Default)]
pub struct SkipPrompt {
    pub visible: bool,
    /// Button label ("Skip Intro", "Skip Credits", ...).
    pub label: Option<String>,
    /// Segment kind id ("intro", "recap", "outro", "preview", ...).
    pub kind: Option<String>,
    /// Countdown seconds for recap/preview auto-skip.
    pub countdown: Option<u32>,
    /// Whether the Countdown belongs to the Up Next card (credits).
    pub counting_down: bool,
    /// Seconds left on the Up Next countdown.
    pub up_next_left: Option<f64>,
}

/// Result of one session tick.
#[derive(Clone, Debug, Default)]
pub struct TickResult {
    pub actions: Vec<PlaybackAction>,
    pub events: Vec<PlaybackEvent>,
    /// Current skip/up-next prompt state (visibility computed with chrome visible).
    pub skip_prompt: SkipPrompt,
}

/// Prepared background work for one item.
struct Prepared {
    item_id: String,
    playback: Playback,
    meta: Option<Meta>,
    artwork: Option<Vec<u8>>,
    queue: Vec<QueueEp>,
    segments: Vec<Segment>,
    next_segments: Option<(String, Vec<Segment>)>,
}

fn debug() -> bool { api::env_os("SPLICE_DEBUG").is_some() }

fn episode_line(e: &QueueEp) -> String {
    match (e.season, e.number) {
        (Some(s), Some(n)) => format!("S{s}:E{n} · {}", e.title),
        _ => e.title.clone(),
    }
}

fn artwork(s: &Session, item: &str) -> Option<Vec<u8>> {
    let url = format!("{}/Items/{item}/Images/Primary?fillWidth=600&quality=85", s.server);
    let bytes = crate::http::get(&url).call().ok()?.into_bytes().ok()?;
    (bytes.len() > 64).then_some(bytes)
}

fn prepare(
    session: &Session,
    item_id: &str,
    title: &str,
    resume: f64,
    options: &PlaybackOptions,
) -> Result<Prepared, String> {
    let meta = papi::meta_with(session, item_id, true).ok();
    let series = meta.as_ref().and_then(|m| m.series_id.clone());
    let opts = StreamOpts {
        max_bitrate: options.max_bitrate,
        max_height: options.max_height,
        start: resume,
        audio_index: options.audio_index,
        subtitle_index: options.subtitle_index,
        source_id: options.source_id.clone(),
    };
    let pb = api::playback_with_profile(session, item_id, &opts, options.device_profile)?;
    let art = artwork(session, item_id);
    let segments = if options.skip_enabled { seg::fetch(session, item_id, 0.0) } else { Vec::new() };
    let mut queue = Vec::new();
    let mut next_segments = None;
    if let Some(series) = &series
        && let Ok(eps) = papi::series_episodes(session, series)
    {
        if options.skip_enabled
            && let Some(i) = eps.iter().position(|e| e.id == item_id)
            && let Some(next) = eps.get(i + 1)
        {
            next_segments = Some((next.id.clone(), seg::fetch(session, &next.id, 0.0)));
        }
        queue = eps;
    }
    let _ = title;
    if debug() { eprintln!("splice: {} {}", if pb.transcode { "transcode" } else { "direct" }, pb.url); }
    Ok(Prepared { item_id: item_id.to_string(), playback: pb, meta, artwork: art, queue, segments, next_segments })
}

/// One playback session/item, with the same state machine as the Rune iOS AVKit player.
pub struct PlaybackSession {
    session: Session,
    item_id: String,
    title: String,
    subtitle: String,
    resume: f64,
    options: PlaybackOptions,
    pb: Option<Playback>,
    meta: Option<Meta>,
    queue: Vec<QueueEp>,
    skip: Skip,
    prefs: series_prefs::Session,
    begun: bool,
    started: bool,
    snap: PlayerSnapshot,
    last_report: Instant,
    last_paused: bool,
    pending: Option<Receiver<Result<Prepared, String>>>,
    /// The playback is over (stopped or failed) and the host should drop this session.
    finished: bool,
    watch: Recorder,
}

impl PlaybackSession {
    /// Starts a playback session and fetches metadata/PlaybackInfo/artwork/segments/queue in the
    /// background. Call [`tick`](Self::tick) periodically (every [`TICK`] seconds) to receive
    /// the `Ready` event and actions.
    pub fn start(
        session: Session,
        item_id: String,
        title: String,
        subtitle: String,
        resume: f64,
        options: PlaybackOptions,
    ) -> Self {
        let prefs = series_prefs::Session::new(options.remember_choices, &session, &item_id, &title);
        let mut s = PlaybackSession {
            session,
            item_id,
            title,
            subtitle,
            resume,
            options,
            pb: None,
            meta: None,
            queue: Vec::new(),
            skip: Skip::default(),
            prefs,
            begun: false,
            started: false,
            snap: PlayerSnapshot::default(),
            last_report: Instant::now(),
            last_paused: false,
            pending: None,
            finished: false,
            watch: Recorder::default(),
        };
        s.spawn_prepare(None);
        s
    }

    fn spawn_prepare(&mut self, seed: Option<Vec<Segment>>) {
        self.watch = Recorder::begin(self.options.watch_stats, &self.session, &self.item_id);
        if seed.is_some() {
            self.skip = Skip::seeded(seed.unwrap_or_default());
        } else {
            self.skip = Skip::default();
        }
        let (tx, rx) = mpsc::channel();
        let session = self.session.clone();
        let item_id = self.item_id.clone();
        let title = self.title.clone();
        let resume = self.resume;
        let options = self.options.clone();
        let tx_fallback = tx.clone();
        let spawned = crate::task::spawn("playback-prepare", move || {
            let _ = tx.send(prepare(&session, &item_id, &title, resume, &options));
        });
        if !spawned {
            let _ = tx_fallback.send(Err("Couldn't start playback.".into()));
        }
        self.pending = Some(rx);
        self.pb = None;
        self.meta = None;
        self.begun = false;
        self.started = false;
        self.snap = PlayerSnapshot::default();
        self.last_report = Instant::now();
        self.last_paused = false;
    }

    fn next_up(&self) -> Option<&QueueEp> {
        let i = self.queue.iter().position(|e| e.id == self.item_id)?;
        self.queue.get(i + 1)
    }

    fn flags(&self) -> Flags {
        Flags {
            auto_intro: self.options.auto_intro,
            auto_recap: self.options.auto_recap,
            next_on_credits: self.options.next_on_credits,
            recaps: self.options.recaps,
            recap_auto: self.prefs.auto_skip_recaps(),
            recap_known: self.prefs.is_resolved(),
            up_next: self.options.up_next,
            auto_play: self.options.auto_play,
            countdown_blocked: self.options.countdown_blocked,
        }
    }

    fn apply_prepared(&mut self, prepared: Prepared) -> PlaybackEvent {
        self.prefs.resolve(prepared.meta.as_ref().and_then(|m| m.series_id.clone()));
        self.skip.set_segments(prepared.segments.clone());
        if let Some((id, segs)) = prepared.next_segments {
            self.skip.prefetch(id, segs);
        }
        self.queue = prepared.queue.clone();
        self.pb = Some(prepared.playback.clone());
        self.meta = prepared.meta.clone();
        let info = ReadyInfo {
            item_id: prepared.item_id,
            title: self.title.clone(),
            subtitle: self.subtitle.clone(),
            url: prepared.playback.url.clone(),
            media_source_id: prepared.playback.media_source_id.clone(),
            play_session_id: prepared.playback.play_session_id.clone(),
            transcode: prepared.playback.transcode,
            playback: prepared.playback,
            meta: prepared.meta,
            artwork: prepared.artwork,
            queue: prepared.queue,
            segments: prepared.segments,
        };
        PlaybackEvent::Ready(Box::new(info))
    }

    /// Advances the session by one host snapshot/clock tick. Returns actions to execute on the
    /// player and any events (Ready/Failed/Closed). Safe to call before the item is ready.
    pub fn tick(&mut self, snapshot: Option<PlayerSnapshot>, now: Instant) -> TickResult {
        let mut out = TickResult::default();
        if self.finished {
            out.skip_prompt = self.skip_prompt(now);
            return out;
        }
        // Poll background preparation.
        if let Some(rx) = &self.pending {
            match rx.try_recv() {
                Ok(Ok(prepared)) => {
                    self.pending = None;
                    let ev = self.apply_prepared(prepared);
                    out.events.push(ev);
                }
                Ok(Err(e)) => {
                    self.pending = None;
                    out.events.push(PlaybackEvent::Failed(e));
                    self.finish_current(false);
                    self.finished = true;
                    out.actions.push(PlaybackAction::Close);
                    return out;
                }
                Err(TryRecvError::Empty) => {}
                Err(TryRecvError::Disconnected) => {
                    self.pending = None;
                    out.events.push(PlaybackEvent::Failed("Playback preparation stopped.".into()));
                    self.finish_current(false);
                    self.finished = true;
                    out.actions.push(PlaybackAction::Close);
                    return out;
                }
            }
        }
        let Some(snap) = snapshot.map(|s| s.sanitized()) else {
            out.skip_prompt = self.skip_prompt(now);
            return out;
        };
        if snap.closed {
            self.finish_current(false);
            self.finished = true;
            out.events.push(PlaybackEvent::Closed);
            out.actions.push(PlaybackAction::Close);
            return out;
        }
        if let Some(e) = snap.error.clone() {
            if debug() { eprintln!("splice: playback failed: {e}"); }
            self.finish_current(false);
            self.finished = true;
            out.events.push(PlaybackEvent::Failed(e));
            out.actions.push(PlaybackAction::Close);
            return out;
        }
        if snap.ready && !self.begun && self.pb.is_some() {
            self.begun = true;
            if let Some(pb) = self.pb.clone() {
                self.pick_tracks(&pb, &mut out.actions);
            }
            if self.resume > 1.0 { out.actions.push(PlaybackAction::Seek(self.resume)); }
            out.actions.push(PlaybackAction::Play);
            out.skip_prompt = self.skip_prompt(now);
            return out;
        }
        // Hold back until the seek has landed, so a report never sends 0 for a resume.
        if self.begun && !self.started && (self.resume <= 1.0 || snap.time >= self.resume - 5.0) {
            self.started = true;
            self.snap = snap.clone();
            self.watch.observe(self.snap.time, self.snap.paused, true, false);
            self.report("Playing", None);
            out.skip_prompt = self.skip_prompt(now);
            return out;
        }
        if !self.started {
            out.skip_prompt = self.skip_prompt(now);
            return out;
        }
        let paused_changed = snap.paused != self.last_paused;
        let ended = snap.ended;
        // A jump the clock can't explain is a seek (the scrubber, ±10 s, a chapter): report it
        // at once, as the desktop does on mpv's `Seeked`.
        let drift = (snap.time - self.snap.time).abs();
        let seeked = drift > TICK * snap.rate.abs().max(1.0) * 2.0 + 2.0;
        let duration = if snap.duration > 0.0 { snap.duration } else { self.snap.duration };
        self.snap = PlayerSnapshot { duration, ..snap.clone() };
        self.watch.observe(self.snap.time, self.snap.paused, true, seeked);
        if ended {
            if self.snap.duration > 0.0 { self.snap.time = self.snap.duration; }
            out.actions.push(PlaybackAction::ClearEnded);
            self.play_on(now, &mut out);
            out.skip_prompt = self.skip_prompt(now);
            return out;
        }
        if paused_changed {
            self.report("Playing/Progress", Some(if self.snap.paused { "pause" } else { "unpause" }));
        } else if seeked || self.last_report.elapsed() >= REPORT_EVERY {
            self.report("Playing/Progress", Some("timeupdate"));
        }
        if self.options.skip_enabled {
            let now_mono = now;
            let next_id = self.next_up().map(|e| e.id.clone());
            let flags = self.flags();
            if let Some(seg::Action::Seek(at)) = self.skip.observe(self.snap.time, self.snap.duration, flags, next_id.as_deref(), now_mono) {
                out.actions.push(PlaybackAction::Seek(at));
            }
            let t = self.skip.tick(now_mono, self.snap.duration, true);
            if let Some(at) = t.seek {
                out.actions.push(PlaybackAction::Seek(at));
            }
            if t.next {
                self.play_on(now, &mut out);
            }
        }
        out.skip_prompt = self.skip_prompt(now);
        out
    }

    /// Selects the remembered/default audio and subtitle streams (policy copied from the Rune iOS
    /// player's `pick_tracks`), returning actions for AVPlayer's media selection.
    fn pick_tracks(&mut self, pb: &Playback, actions: &mut Vec<PlaybackAction>) {
        let stream = |i: Option<i64>| i.and_then(|i| pb.streams.iter().find(|s| s.index == i));
        let remember = self.prefs.enabled() && self.prefs.is_resolved();
        let pref = self.prefs.pref_snapshot().cloned().unwrap_or_default();
        let mut audio_done = false;
        if remember && let Some(ap) = &pref.audio
            && let Some(i) = series_prefs::pick_audio_stream(&pb.streams, ap)
            && let Some(a) = stream(Some(i))
        {
            actions.push(PlaybackAction::SelectAudio {
                index: a.index, language: a.language.clone(), title: a.title.clone(),
            });
            audio_done = true;
        }
        let audios = pb.streams.iter().filter(|s| s.kind == "Audio").count();
        if !audio_done && audios > 1
            && let Some(a) = stream(pb.default_audio)
        {
            actions.push(PlaybackAction::SelectAudio {
                index: a.index, language: a.language.clone(), title: a.title.clone(),
            });
        }
        let mut sub_done = false;
        if remember && let Some(sp) = &pref.subtitle {
            match series_prefs::pick_sub_stream(&pb.streams, sp) {
                SubPick::Off => {
                    actions.push(PlaybackAction::DisableSubtitles);
                    sub_done = true;
                }
                SubPick::Track(i) => {
                    if let Some(s) = stream(Some(i))
                        && matches!(s.delivery.as_deref(), None | Some("Hls") | Some("Embed"))
                    {
                        actions.push(PlaybackAction::SelectSubtitle {
                            index: s.index, language: s.language.clone(), title: s.title.clone(),
                        });
                        sub_done = true;
                    }
                }
                SubPick::Unmatched => {}
            }
        }
        if !sub_done
            && let Some(s) = stream(pb.default_subtitle)
            && matches!(s.delivery.as_deref(), None | Some("Hls") | Some("Embed"))
        {
            actions.push(PlaybackAction::SelectSubtitle {
                index: s.index, language: s.language.clone(), title: s.title.clone(),
            });
        }
        if remember && self.prefs.needs_tracks() {
            self.prefs.mark_tracks();
        }
    }

    /// The item ended (or skip said Next): report the old one and prepare the next episode in
    /// the same session, or close when there is none / autoplay is off.
    fn play_on(&mut self, now: Instant, out: &mut TickResult) {
        let Some(next) = self.next_up().cloned() else {
            self.finish_current(false);
            self.finished = true;
            out.events.push(PlaybackEvent::Closed);
            out.actions.push(PlaybackAction::Close);
            return;
        };
        if !self.session.auto_play || !self.options.auto_play {
            self.finish_current(false);
            self.finished = true;
            out.events.push(PlaybackEvent::Closed);
            out.actions.push(PlaybackAction::Close);
            return;
        }
        let seed = self.skip.take_prefetched(&next.id);
        self.finish_current(true);
        let resume = if next.played { 0.0 } else { next.resume };
        self.item_id = next.id.clone();
        self.subtitle = episode_line(&next);
        self.resume = resume;
        self.prefs = series_prefs::Session::new(self.options.remember_choices, &self.session, &self.item_id, &self.title);
        self.spawn_prepare(seed);
        out.events.push(PlaybackEvent::LoadingNext {
            item_id: next.id, title: self.title.clone(), subtitle: self.subtitle.clone(), resume,
        });
        let _ = now;
    }

    /// Leaves the player: reports where it stopped and closes it. Returns events/actions to
    /// finish the host player (`Closed` / `Close`).
    pub fn stop(&mut self, snapshot: Option<PlayerSnapshot>) -> TickResult {
        let mut out = TickResult::default();
        if self.finished { return out; }
        if let Some(snap) = snapshot { self.snap = snap.sanitized(); }
        self.finish_current(false);
        self.finished = true;
        self.pending = None;
        out.events.push(PlaybackEvent::Closed);
        out.actions.push(PlaybackAction::Close);
        out
    }

    /// Ends the current item: Stopped report + HLS job stop on a background thread.
    fn finish_current(&mut self, keep_open: bool) {
        let watch = std::mem::take(&mut self.watch);
        watch.finish(self.meta.as_ref(), &self.title, &self.subtitle);
        let encoding = self.pb.as_ref().filter(|pb| pb.transcode).map(|pb| pb.play_session_id.clone());
        let stopped = match (&self.pb, self.started) {
            (Some(pb), true) => Some(json!({
                "ItemId": pb.item_id,
                "MediaSourceId": pb.media_source_id,
                "PlaySessionId": pb.play_session_id,
                "PositionTicks": (self.snap.time * 10_000_000.0) as i64,
            })),
            _ => None,
        };
        let session = self.session.clone();
        if encoding.is_some() || stopped.is_some() {
            crate::task::spawn("playback-stop", move || {
                if let Some(ps) = encoding { api::stop_transcode(&session, &ps); }
                if let Some(body) = stopped {
                    if debug() { eprintln!("splice: report Playing/Stopped {}", body["PositionTicks"]); }
                    if let Err(e) = api::report(&session, "Playing/Stopped", body) {
                        eprintln!("splice: report stopped: {e}");
                    }
                }
            });
        }
        if !keep_open {
            self.pb = None;
            self.meta = None;
            self.begun = false;
            self.started = false;
        }
    }

    /// Sends a Playing or Playing/Progress report in the background with the current position.
    fn report(&mut self, path: &'static str, event: Option<&str>) {
        let Some(pb) = &self.pb else { return };
        self.last_report = Instant::now();
        self.last_paused = self.snap.paused;
        let mut body = json!({
            "ItemId": pb.item_id,
            "MediaSourceId": pb.media_source_id,
            "PlaySessionId": pb.play_session_id,
            "PositionTicks": (self.snap.time * 10_000_000.0) as i64,
            "IsPaused": self.snap.paused,
            "IsMuted": self.snap.muted,
            "VolumeLevel": self.snap.volume as i64,
            "PlaybackRate": if self.snap.paused { 1.0 } else { self.snap.rate.max(0.1) },
            "PlayMethod": if pb.transcode { "Transcode" } else { "DirectPlay" },
            "CanSeek": true,
        });
        if let Some(e) = event { body["EventName"] = json!(e); }
        let session = self.session.clone();
        crate::task::spawn("playback-report", move || {
            if debug() { eprintln!("splice: report {path} {}", body["PositionTicks"]); }
            if let Err(e) = api::report(&session, path, body) { eprintln!("splice: report {path}: {e}"); }
        });
    }

    // ── Read-only state for host UI ────────────────────────────────────────────────

    pub fn item_id(&self) -> &str { &self.item_id }
    pub fn title(&self) -> &str { &self.title }
    pub fn subtitle(&self) -> &str { &self.subtitle }
    pub fn playback(&self) -> Option<&Playback> { self.pb.as_ref() }
    pub fn meta(&self) -> Option<&Meta> { self.meta.as_ref() }
    pub fn queue(&self) -> &[QueueEp] { &self.queue }
    pub fn next_episode(&self) -> Option<&QueueEp> { self.next_up() }
    pub fn is_finished(&self) -> bool { self.finished }
    pub fn is_ready(&self) -> bool { self.pb.is_some() }

    /// Current skip button / Up Next card state at `now` (chrome visible).
    pub fn skip_prompt(&self, now: Instant) -> SkipPrompt {
        self.skip_prompt_with(now, true)
    }

    /// Current skip button / Up Next card state at `now`.
    pub fn skip_prompt_with(&self, now: Instant, chrome_visible: bool) -> SkipPrompt {
        let mut p = SkipPrompt {
            visible: self.skip.prompt_visible(now, chrome_visible),
            label: self.skip.prompt_label().map(str::to_string),
            kind: None,
            countdown: None,
            counting_down: self.skip.counting_down(),
            up_next_left: None,
        };
        if let Some((kind, left)) = self.skip.auto_countdown(now) {
            p.kind = Some(kind_id(kind).to_string());
            p.countdown = Some(left);
        } else if self.skip.counting_down() {
            if let Some((left, secs)) = self.skip.countdown(now) {
                p.kind = Some("outro".into());
                p.up_next_left = Some(left);
                p.countdown = Some(secs);
            }
        }
        p
    }

    /// The user pressed Skip: returns the seek target and dismisses that segment.
    pub fn skip_prompt_action(&mut self, time: f64, duration: f64) -> Option<f64> {
        self.skip.skip_prompt(time, duration)
    }

    pub fn dismiss_credits(&mut self) { self.skip.dismiss_credits(); }
    pub fn keep_watching(&mut self) { self.skip.dismiss_credits(); }
    pub fn cancel_recap_auto(&mut self, now: Instant) -> bool { self.skip.cancel_recap_auto(now) }
}

fn kind_id(kind: seg::Kind) -> &'static str {
    match kind {
        seg::Kind::Intro => "intro",
        seg::Kind::Recap => "recap",
        seg::Kind::Outro => "outro",
        seg::Kind::Preview => "preview",
        seg::Kind::Commercial => "commercial",
        seg::Kind::Other => "other",
    }
}
