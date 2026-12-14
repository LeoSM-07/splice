//! What the player screen shows, independent of who decodes the video: mpv on macOS, the
//! browser's `<video>` on the web. `playback` and `playback_web` each fill a [`Snapshot`] and the
//! shared player chrome in `player_view` draws it.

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
