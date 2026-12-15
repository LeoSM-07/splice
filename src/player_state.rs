//! What the player screen shows, independent of who decodes the video: mpv on macOS, the
//! browser's `<video>` on the web. `playback` and `playback_web` each fill a [`Snapshot`] and the
//! shared player chrome in `player_view` draws it.

use crate::api::{LiveTranscode, PlayMethod, Playback};
use crate::player_api::{self, TranscodeDetails};
use rune::time::Instant;
use std::time::Duration;

/// How long the speed pill stays up after S, D or R.
pub const SPEED_NOTICE: Duration = Duration::from_millis(750);
/// How long the subtitles pill stays up after pressing C.
pub const SUB_NOTICE: Duration = Duration::from_millis(1200);
/// How long the audio-mode pill ("Night mode on") stays up.
pub const MODE_NOTICE: Duration = Duration::from_millis(1400);
/// How often the open transcode card refreshes its live session data.
pub const TRANSCODE_POLL: Duration = Duration::from_secs(1);
/// How long a single click on the video or bottom-bar overlay waits for a second click before
/// it pauses. The same window decides whether a second click is a double-click, so a double-click
/// within it toggles full screen without pausing first.
pub const CLICK_DELAY: Duration = Duration::from_millis(200);

/// A transient top-left pill ("1.25×", "Subtitles: English", "Subtitles off", "No subtitles")
/// and when it was raised.
#[derive(Clone, Debug)]
pub struct Notice<T> {
    pub value: T,
    pub shown: Instant,
}

impl<T> Notice<T> {
    pub fn new(value: T) -> Self { Notice { value, shown: Instant::now() } }
}

/// Retires `notice` once its life is up at `now`; returns the time left while it stays up and
/// whether it was cleared on this tick.
pub fn tick_notice<T>(notice: &mut Option<Notice<T>>, life: Duration, now: Instant) -> (Option<Duration>, bool) {
    let Some(n) = notice else { return (None, false) };
    let due = n.shown + life;
    if now >= due {
        *notice = None;
        (None, true)
    } else {
        (Some(due - now), false)
    }
}

/// The transcode badge's hover card state: shared by the mpv and browser players, which fill
/// `live` from the server's `/Sessions` `TranscodingInfo` while the card is open.
#[derive(Clone, Debug, Default)]
pub struct TranscodeState {
    /// The info popover is hovered open; the live session is polled only while true.
    pub open: bool,
    /// The latest live `TranscodingInfo` for this playback.
    pub live: Option<LiveTranscode>,
    /// When the live session was last requested.
    pub polled: Option<Instant>,
    /// A `/Sessions` request is already on its way.
    pub in_flight: bool,
    /// Bumped when the card opens or closes, so an answer for a previous open is dropped.
    pub generation: u32,
}

impl TranscodeState {
    /// Direct play, direct stream (repackaging) or transcode, refined by the live session's
    /// `IsVideoDirect` / `IsAudioDirect` once polled.
    pub fn method(&self, pb: &Playback) -> PlayMethod {
        if let Some(live) = &self.live {
            if live.video_direct == Some(true) && live.audio_direct == Some(true) {
                return PlayMethod::DirectStream;
            }
            if live.video_direct == Some(false) || live.audio_direct == Some(false) {
                return PlayMethod::Transcode;
            }
        }
        pb.play_method
    }

    /// The badge text and card copy for `pb`; `None` for direct play (no badge).
    pub fn details(&self, pb: &Playback, quality_cap: Option<&str>) -> Option<TranscodeDetails> {
        let method = self.method(pb);
        if method == PlayMethod::DirectPlay { return None; }
        Some(player_api::transcode_details(pb, self.live.as_ref(), method, quality_cap))
    }

    /// Opens or closes the card; returns whether the state changed.
    pub fn set_open(&mut self, open: bool) -> bool {
        if self.open == open { return false; }
        self.open = open;
        self.generation = self.generation.wrapping_add(1);
        self.in_flight = false;
        if open { self.polled = None; }
        true
    }

    /// Whether the open card is due for a live session poll.
    pub fn poll_due(&self, now: Instant) -> bool {
        self.open && !self.in_flight && self.polled.is_none_or(|t| now >= t + TRANSCODE_POLL)
    }
}

/// One selectable track, in the shape the player menu and snapshot speak.
#[derive(Clone, Debug, Default, PartialEq, serde::Deserialize)]
pub struct Track {
    pub id: i64,
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub lang: Option<String>,
    #[serde(default)]
    pub codec: Option<String>,
    #[serde(default)]
    pub selected: bool,
    #[serde(default)]
    pub external: bool,
    #[serde(default)]
    pub forced: bool,
    #[serde(default, rename = "hearing-impaired")]
    pub hearing_impaired: bool,
    #[serde(default, rename = "demux-channel-count")]
    pub channels: Option<i64>,
    /// mpv's `ff-index`: the FFmpeg stream index, matching Jellyfin's `MediaStream.Index`.
    #[serde(default, rename = "ff-index")]
    #[cfg_attr(any(target_os = "ios", target_arch = "wasm32"), allow(dead_code))]
    pub ff_index: Option<i64>,
}

impl Track {
    pub fn label(&self) -> String {
        let mut parts: Vec<String> = Vec::new();
        if let Some(t) = &self.title { parts.push(t.clone()); }
        if let Some(l) = &self.lang { parts.push(l.to_uppercase()); }
        if let Some(c) = &self.codec { parts.push(c.to_uppercase()); }
        if let Some(n) = self.channels { parts.push(format!("{n}ch")); }
        if self.external { parts.push("external".into()); }
        if parts.is_empty() { format!("Track {}", self.id) } else { parts.join(" · ") }
    }
}

/// What the UI shows, read from the decoder on each change.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Snapshot {
    pub time: f64,
    pub duration: f64,
    pub paused: bool,
    pub volume: f64,
    pub muted: bool,
    pub speed: f64,
    pub buffering: bool,
    /// Seconds of the contiguous buffered range ahead of `time` (0 when nothing is buffered
    /// ahead): how far the seek bar's buffer segment reaches past the playhead.
    pub buffered: f64,
    pub tracks: Vec<Track>,
    pub loaded: bool,
    /// The current video carries HDR10/HLG metadata (mpv tone-maps it into the SDR surface; the
    /// browser's SDR capture reports false).
    pub hdr: bool,
}
