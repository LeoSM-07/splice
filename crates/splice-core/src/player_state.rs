//! What the player screen shows, independent of who decodes the video: mpv on macOS, the
//! browser's `<video>` on the web. `playback` and `playback_web` each fill a [`Snapshot`] and the
//! shared player chrome in `player_view` draws it.

use crate::api::{LiveTranscode, PlayMethod, Playback};
use crate::player_api::{self, TranscodeDetails};
use crate::time::Instant;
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
pub const CLICK_DELAY: Duration = Duration::from_millis(125);
/// How often the playback info overlay refreshes its decoder stats (only while visible).
pub const PLAYBACK_INFO_POLL: Duration = Duration::from_millis(800);
/// How often the playback info overlay refreshes the live session while transcoding.
pub const PLAYBACK_INFO_SESSION_POLL: Duration = Duration::from_secs(5);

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
    /// The playback info overlay is visible and playing a non-direct stream: keep the live
    /// session fresh for reasons/bitrate, at most once every few seconds.
    pub info_wanted: bool,
    /// When the overlay last requested a live session poll.
    pub info_polled: Option<Instant>,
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

    /// Whether the visible playback info overlay is due for its occasional session poll.
    pub fn info_poll_due(&self, now: Instant) -> bool {
        self.info_wanted && !self.open && !self.in_flight
            && self.info_polled.is_none_or(|t| now >= t + PLAYBACK_INFO_SESSION_POLL)
    }
}

/// Decoder-side statistics for the playback info overlay. The desktop fills these from cheap
/// mpv properties, the web from the browser's `<video>`/hls.js stats; both only while visible.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PlaybackStats {
    pub container: String,
    pub video_codec: String,
    pub video_profile: String,
    pub width: u32,
    pub height: u32,
    pub fps: f64,
    pub vf_fps: Option<f64>,
    pub bit_depth: Option<u32>,
    pub hdr: bool,
    /// Source HDR format, e.g. "Dolby Vision P8.1 · HDR10+" or "SDR".
    pub hdr_kind: String,
    /// What the renderer actually presents, e.g. "SDR (tone-mapped)" or "HDR (PQ, EDR)".
    pub output: String,
    pub video_bitrate: Option<f64>,
    pub audio_codec: String,
    pub audio_channels: Option<u32>,
    pub audio_layout: String,
    pub hwdec: String,
    pub renderer: String,
    pub frame_drops: u64,
    pub decoder_drops: u64,
    pub delayed_frames: u64,
    pub cache_secs: f64,
    pub current_bitrate: Option<f64>,
}

/// Labels the source video's dynamic range from Jellyfin's stream metadata (`VideoRangeType`,
/// `DvProfile`/`DvLevel`, `Hdr10PlusPresentFlag`, `ColorTransfer`) combined with what mpv's
/// decoded `video-params` reports (`gamma`, `primaries`, peak luma metadata). Returns
/// `(is_hdr, label)`.
pub fn source_hdr_label(
    video_range: &str,
    dv_profile: Option<u32>,
    _dv_level: Option<u32>,
    hdr10_plus: bool,
    color_transfer: Option<&str>,
    mpv_gamma: &str,
    mpv_primaries: &str,
    mpv_peak_hdr: bool,
) -> (bool, String) {
    let range = video_range.trim().to_ascii_uppercase();
    let transfer = color_transfer.unwrap_or("").trim().to_ascii_lowercase();
    let gamma = mpv_gamma.trim().to_ascii_lowercase();
    let prim = mpv_primaries.trim().to_ascii_lowercase();
    let gamma_pq = matches!(gamma.as_str(), "pq" | "smpte2084" | "bt.2100-pq");
    let gamma_hlg = matches!(gamma.as_str(), "hlg" | "arib-std-b67" | "bt.2100-hlg");
    let transfer_pq = matches!(transfer.as_str(), "pq" | "smpte2084" | "bt.2100-pq");
    let transfer_hlg = matches!(transfer.as_str(), "hlg" | "arib-std-b67" | "bt.2100-hlg");
    let range_dv = range.contains("DOVI") || range.contains("DOLBY") || range.starts_with("DV");
    let is_dovi = range_dv || dv_profile.is_some();
    let range_hlg = range.contains("HLG");
    let range_sdr = range == "SDR" || range.ends_with("WITHSDR") || range == "DOVIWITHSDR";
    let range_hdr10_plus = range.contains("HDR10PLUS") || range.contains("HDR10+");
    let range_hdr = range.contains("HDR") || range.contains("PQ") || range_hlg || range_dv;
    let mpv_hdr = gamma_pq || gamma_hlg || mpv_peak_hdr || prim.starts_with("bt.2020");
    let hdr = is_dovi || range_hdr || transfer_pq || transfer_hlg || mpv_hdr;
    if !hdr || (!is_dovi && range_sdr && !mpv_hdr && !transfer_pq && !transfer_hlg && !hdr10_plus) {
        return (false, "SDR".into());
    }
    let plus = hdr10_plus || range_hdr10_plus;
    let base_pq = gamma_pq || transfer_pq || range.contains("HDR10") || range.contains("PQ");
    let base_hlg = gamma_hlg || transfer_hlg || range_hlg;
    if is_dovi {
        let profile = dv_profile.unwrap_or(0);
        let p_label = match profile {
            0 => String::new(),
            8 if base_hlg && !base_pq => "P8.4".into(),
            8 if range_sdr => "P8.2".into(),
            8 => "P8.1".into(),
            other => format!("P{other}"),
        };
        let mut label = if p_label.is_empty() { "Dolby Vision".to_string() } else { format!("Dolby Vision {p_label}") };
        let base = if plus {
            "HDR10+"
        } else if base_hlg && !base_pq {
            "HLG"
        } else if base_pq || profile == 8 {
            "HDR10"
        } else if range_sdr {
            "SDR"
        } else {
            ""
        };
        if !base.is_empty() { label.push_str(&format!(" · {base}")); }
        // Profile 8 is a single-layer HDR10/HLG base stream with DV RPU metadata; mpv renders the
        // base layer and does not apply the DV enhancement data.
        if profile == 8 {
            let layer = if base_hlg && !base_pq {
                "HLG base layer"
            } else if range_sdr && !base_pq && !base_hlg {
                "SDR base layer"
            } else {
                "HDR10 base layer"
            };
            label.push_str(&format!(" ({layer})"));
        }
        return (true, label);
    }
    let label = if plus {
        "HDR10+"
    } else if base_hlg {
        "HLG"
    } else if base_pq {
        "HDR10"
    } else {
        "HDR"
    };
    (true, label.into())
}

/// The playback info overlay's cached sample and its poll clock.
#[derive(Clone, Debug, Default)]
pub struct PlaybackInfoState {
    pub stats: PlaybackStats,
    pub polled: Option<Instant>,
}

impl PlaybackInfoState {
    pub fn due(&self, now: Instant) -> bool {
        self.polled.is_none_or(|t| now >= t + PLAYBACK_INFO_POLL)
    }

    /// Stores a fresh sample and returns whether it changed.
    pub fn mark(&mut self, now: Instant, stats: PlaybackStats) -> bool {
        self.polled = Some(now);
        if self.stats == stats { false } else {
            self.stats = stats;
            true
        }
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
    /// mpv's selection slot for a selected track (0 primary, 1 secondary).
    #[serde(default, rename = "main-selection")]
    pub main_selection: Option<i64>,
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
        if let Some(t) = self.title.as_deref().and_then(crate::player_api::safe_metadata_text) {
            parts.push(t);
        }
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
    /// The current video source carries HDR metadata (PQ/HLG/BT.2020 or Jellyfin HDR/DV); the
    /// output may still be tone-mapped SDR.
    pub hdr: bool,
}
