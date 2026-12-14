//! What the player asks Jellyfin besides the stream: the item's favourite flag, chapters and
//! trickplay tiles, the series' episodes for the queue, and the favourite toggle.

use crate::api::{LiveTranscode, MediaStream, PlayMethod, Playback, Session, auth, describe, get, tag, ticks};
use serde_json::Value;
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

/// Trickplay tiles at one width: sheets of `cols × rows` thumbnails, one every `interval` s.
#[derive(Clone, Debug)]
pub struct Trickplay {
    pub source: String,
    pub width: u32,
    pub height: u32,
    pub cols: u32,
    pub rows: u32,
    pub count: u32,
    pub interval: f64,
}

impl Trickplay {
    /// The sheet holding the thumbnail at `secs`, and the thumbnail's column and row in it.
    pub fn locate(&self, secs: f64) -> (u32, u32, u32) {
        let i = ((secs.max(0.0) / self.interval) as u32).min(self.count.saturating_sub(1));
        let per = (self.cols * self.rows).max(1);
        let within = i % per;
        (i / per, within % self.cols, within / self.cols)
    }

    /// Rows in `sheet` (the last one may be short).
    pub fn rows_in(&self, sheet: u32) -> u32 {
        let per = (self.cols * self.rows).max(1);
        let left = self.count.saturating_sub(sheet * per).min(per);
        left.div_ceil(self.cols.max(1)).max(1)
    }
}

#[derive(Clone, Debug, Default)]
pub struct Meta {
    pub favorite: bool,
    pub series_id: Option<String>,
    /// The item's own title ("Name": a movie's title or an episode's name).
    pub name: String,
    /// Jellyfin's item type: "Movie", "Episode", "Episode" carries the fields below too.
    pub kind: String,
    /// An episode's series title, season and episode numbers (None/empty for movies).
    pub series_name: Option<String>,
    pub season: Option<u64>,
    pub number: Option<u64>,
    /// Primary image reference (id, tag) for the item: poster for a movie, still (or the
    /// series' poster when the episode has no still) for an episode.
    pub image: Option<(String, String)>,
    /// (start seconds, name), in order.
    pub chapters: Vec<(f64, String)>,
    pub trickplay: Option<Trickplay>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct QueueEp {
    pub id: String,
    pub season: Option<u64>,
    pub number: Option<u64>,
    pub title: String,
    pub still: Option<(String, String)>,
    pub played: bool,
    /// 0..1 when partly watched.
    pub progress: Option<f64>,
    pub resume: f64,
    /// Seconds, 0 when unknown.
    pub runtime: f64,
}

pub fn meta(s: &Session, id: &str) -> Result<Meta, String> {
    let v = get(s, &format!("/Items/{id}?userId={}&Fields=Chapters,Trickplay", s.user_id))?;
    let chapters = v["Chapters"].as_array().map(|c| c.iter().map(|x| {
        (ticks(&x["StartPositionTicks"]), x["Name"].as_str().unwrap_or_default().to_string())
    }).collect()).unwrap_or_default();
    let own = v["ImageTags"]["Primary"].as_str().map(|t| (id.to_string(), t.to_string()));
    let series_poster = match (v["SeriesId"].as_str(), v["SeriesPrimaryImageTag"].as_str()) {
        (Some(sid), Some(t)) => Some((sid.to_string(), t.to_string())),
        _ => None,
    };
    Ok(Meta {
        favorite: v["UserData"]["IsFavorite"].as_bool().unwrap_or(false),
        series_id: v["SeriesId"].as_str().map(String::from),
        name: v["Name"].as_str().unwrap_or_default().to_string(),
        kind: v["Type"].as_str().unwrap_or_default().to_string(),
        series_name: v["SeriesName"].as_str().filter(|s| !s.is_empty()).map(String::from),
        season: v["ParentIndexNumber"].as_u64(),
        number: v["IndexNumber"].as_u64(),
        image: own.or(series_poster),
        chapters,
        trickplay: trickplay(&v["Trickplay"]),
    })
}

/// `{ sourceId: { "320": { Width, Height, TileWidth, TileHeight, ThumbnailCount, Interval } } }`:
/// the width closest to 320.
fn trickplay(v: &Value) -> Option<Trickplay> {
    let (source, widths) = v.as_object()?.iter().next()?;
    let mut best: Option<Trickplay> = None;
    for info in widths.as_object()?.values() {
        let n = |k: &str| info[k].as_u64().unwrap_or(0) as u32;
        let t = Trickplay {
            source: source.clone(), width: n("Width"), height: n("Height"), cols: n("TileWidth"), rows: n("TileHeight"),
            count: n("ThumbnailCount"), interval: info["Interval"].as_f64().unwrap_or(10_000.0) / 1000.0,
        };
        if t.width == 0 || t.height == 0 || t.cols == 0 || t.rows == 0 || t.count == 0 || t.interval <= 0.0 { continue; }
        if best.as_ref().is_none_or(|b| t.width.abs_diff(320) < b.width.abs_diff(320)) { best = Some(t); }
    }
    best
}

pub fn trickplay_url(s: &Session, item: &str, t: &Trickplay, sheet: u32) -> String {
    format!("{}/Videos/{item}/Trickplay/{}/{sheet}.jpg?MediaSourceId={}&api_key={}",
        s.server, t.width, t.source, s.token.as_deref().unwrap_or_default())
}

/// Every episode of a series, in order.
pub fn series_episodes(s: &Session, series: &str) -> Result<Vec<QueueEp>, String> {
    let v = get(s, &format!("/Shows/{series}/Episodes?userId={}&Fields=Overview", s.user_id))?;
    Ok(v["Items"].as_array().cloned().unwrap_or_default().iter().map(|x| {
        let id = x["Id"].as_str().unwrap_or_default().to_string();
        let ud = &x["UserData"];
        QueueEp {
            season: x["ParentIndexNumber"].as_u64(),
            number: x["IndexNumber"].as_u64(),
            title: x["Name"].as_str().unwrap_or_default().into(),
            still: tag(x, &id, "Primary"),
            played: ud["Played"].as_bool().unwrap_or(false),
            progress: ud["PlayedPercentage"].as_f64().filter(|p| *p > 0.0).map(|p| p / 100.0),
            resume: ticks(&ud["PlaybackPositionTicks"]),
            runtime: ticks(&x["RunTimeTicks"]),
            id,
        }
    }).collect())
}

pub fn set_favorite(s: &Session, id: &str, on: bool) -> Result<(), String> {
    let url = format!("{}/UserFavoriteItems/{id}?userId={}", s.server, s.user_id);
    let req = if on { crate::http::post(&url) } else { crate::http::request("DELETE", &url) };
    req.set("Authorization", &auth(&s.device_id, s.token.as_deref())).call().map_err(describe)?;
    Ok(())
}

// ── Subtitles: the player's C key and the subtitle track memory ───────────────────────

/// One subtitle track as the toggle sees it: the decoder's track id, the label the menu shows
/// and whether it is selected now.
#[derive(Clone, Debug, PartialEq)]
pub struct SubTrack {
    pub id: i64,
    pub label: String,
    pub selected: bool,
}

/// What pressing the subtitles key does.
#[derive(Clone, Debug, PartialEq)]
pub enum SubtitleToggle {
    /// Subtitles are on: turn them off and remember which track was showing.
    Off { id: i64 },
    /// Subtitles are off: turn on this track.
    On { id: i64, label: String },
    /// The item has no subtitle tracks.
    NoTracks,
}

/// Picks the next subtitle state: on → off (remembering the active track); off → the last-used
/// track for the item, else the server's preferred/default track, else the first one available.
pub fn subtitle_toggle(tracks: &[SubTrack], last_used: Option<i64>, preferred: Option<i64>) -> SubtitleToggle {
    if let Some(t) = tracks.iter().find(|t| t.selected) {
        return SubtitleToggle::Off { id: t.id };
    }
    let Some(first) = tracks.first() else { return SubtitleToggle::NoTracks };
    let pick = last_used.and_then(|id| tracks.iter().find(|t| t.id == id))
        .or_else(|| preferred.and_then(|id| tracks.iter().find(|t| t.id == id)))
        .unwrap_or(first);
    SubtitleToggle::On { id: pick.id, label: pick.label.clone() }
}

static LAST_SUBTITLE: OnceLock<Mutex<HashMap<String, i64>>> = OnceLock::new();

fn subtitle_memory() -> &'static Mutex<HashMap<String, i64>> {
    LAST_SUBTITLE.get_or_init(|| Mutex::new(HashMap::new()))
}

/// The subtitle track last used for `item_id`, if the user has toggled or picked one this run.
pub fn last_subtitle(item_id: &str) -> Option<i64> {
    subtitle_memory().lock().ok()?.get(item_id).copied()
}

/// Remembers `track` as the subtitle track to restore for `item_id`.
pub fn remember_subtitle(item_id: &str, track: i64) {
    if let Ok(mut map) = subtitle_memory().lock() {
        map.insert(item_id.to_string(), track);
    }
}

// ── Transcode info: the badge's hover card ───────────────────────────────────────────

/// The hover card's copy: a short title, scannable bullet lines and an optional muted tip.
#[derive(Clone, Debug, PartialEq)]
pub struct TranscodeDetails {
    pub method: PlayMethod,
    /// The badge text beside "Ends at …" ("Transcoding", "Transcoding · 1080p", "Direct stream").
    pub badge: String,
    /// "Converting on your server" / "Repackaging on your server".
    pub title: String,
    /// Short bullet lines: why, what is being converted, and live bitrate/hardware if known.
    pub lines: Vec<String>,
    /// A suggestion when a setting here avoids the conversion.
    pub tip: Option<String>,
}

fn is_subtitle_reason(r: &str) -> bool {
    matches!(r, "SubtitleCodecNotSupported" | "SubtitleFormatNotSupported")
}

fn is_quality_reason(r: &str) -> bool {
    matches!(r, "ContainerBitrateExceedsLimit" | "VideoBitrateNotSupported" | "AudioBitrateNotSupported" | "VideoResolutionNotSupported")
}

/// Builds the badge and card copy for `method`, using what `PlaybackInfo` returned and, when
/// the card is open, the live session's `TranscodingInfo`.
pub fn transcode_details(pb: &Playback, live: Option<&LiveTranscode>, method: PlayMethod, quality_cap: Option<&str>) -> TranscodeDetails {
    let info = &pb.transcode_info;
    let mut reasons: Vec<String> = info.reasons.clone();
    if let Some(live) = live {
        for r in &live.reasons {
            if !reasons.contains(r) { reasons.push(r.clone()); }
        }
    }
    let video = pb.streams.iter().find(|s| s.kind.eq_ignore_ascii_case("video"));
    let audio = pb.streams.iter().find(|s| s.kind.eq_ignore_ascii_case("audio"));
    let badge = match method {
        PlayMethod::DirectPlay => String::new(),
        PlayMethod::DirectStream => "Direct stream".into(),
        PlayMethod::Transcode => match quality_cap {
            Some(q) => format!("Transcoding · {q}"),
            None => "Transcoding".into(),
        },
    };
    let title = match method {
        PlayMethod::DirectPlay => "",
        PlayMethod::DirectStream => "Repackaging on your server",
        PlayMethod::Transcode => "Converting on your server",
    }.to_string();
    if method == PlayMethod::DirectPlay {
        return TranscodeDetails { method, badge, title, lines: Vec::new(), tip: None };
    }

    let video_direct = if method == PlayMethod::DirectStream { Some(true) }
        else { live.and_then(|l| l.video_direct).or(info.video_direct) };
    let audio_direct = if method == PlayMethod::DirectStream { Some(true) }
        else { live.and_then(|l| l.audio_direct).or(info.audio_direct) };
    let video_changes = video_direct == Some(false) || (method == PlayMethod::Transcode && video_direct != Some(true));
    let audio_changes = audio_direct == Some(false) || (method == PlayMethod::Transcode && audio_direct != Some(true));
    let has_subtitle = reasons.iter().any(|r| is_subtitle_reason(r));
    let has_other_video_reason = reasons.iter().any(|r| !is_subtitle_reason(r) && crate::api::video_transcode_reason(r));
    let subtitle_only = has_subtitle && !has_other_video_reason && method == PlayMethod::Transcode;

    let src_video_codec = video.and_then(|s| s.codec.as_deref()).map(codec_label);
    let src_video_res = video.and_then(|s| resolution_label(s.width, s.height));
    let out_video_codec = if video_changes {
        live.and_then(|l| l.video_codec.as_deref())
            .or(info.output_video_codec.as_deref())
            .map(codec_label)
            .or_else(|| Some("H.264".into()))
    } else { None };
    let out_video_res = if video_changes {
        live.and_then(|l| resolution_label(l.width, l.height))
            .or_else(|| resolution_label(info.output_width, info.output_height))
            .or_else(|| quality_cap.and_then(quality_resolution).map(String::from))
    } else { None };
    let res_differs = out_video_res.as_deref().is_some_and(|o| {
        src_video_res.as_deref().map_or(true, |s| !s.eq_ignore_ascii_case(o))
    });

    let mut lines: Vec<String> = Vec::new();
    for r in &reasons {
        let line = reason_bullet(r, info, video, audio);
        if !line.is_empty() && !lines.contains(&line) { lines.push(line); }
    }
    if lines.is_empty() {
        lines.push(match method {
            PlayMethod::DirectStream => "Container repackaged for this device".into(),
            _ => "This stream needs converting to play here".into(),
        });
    }

    match method {
        PlayMethod::DirectStream => {
            let line = match info.output_container.as_deref().filter(|c| !c.is_empty()) {
                Some(c) => format!("Video and audio repackaged into {}", container_label(c)),
                None => "Video and audio repackaged".into(),
            };
            lines.push(line);
        }
        _ => {
            let video_desc = if video_changes {
                let codec = out_video_codec.clone().unwrap_or_else(|| "H.264".into());
                let same_codec = src_video_codec.as_deref().is_some_and(|c| c.eq_ignore_ascii_case(&codec));
                if subtitle_only {
                    let mut d = "Video re-encoded".to_string();
                    if res_differs && let Some(r) = out_video_res.as_deref() { d = format!("Video re-encoded to {r}"); }
                    Some(d)
                } else if same_codec && !res_differs {
                    let lower = quality_cap.is_some() || reasons.iter().any(|r| is_quality_reason(r));
                    Some(if lower { "Video re-encoded at a lower bitrate".into() } else { "Video re-encoded".into() })
                } else if same_codec {
                    let r = out_video_res.as_deref().unwrap_or("a different resolution");
                    Some(format!("Video re-encoded to {r}"))
                } else {
                    let dest = if res_differs { join_parts(&[Some(codec), out_video_res.clone()]) } else { codec };
                    Some(format!("Video re-encoded to {dest}"))
                }
            } else { None };
            let audio_desc = if audio_changes {
                let codec = live.and_then(|l| l.audio_codec.as_deref())
                    .or(info.output_audio_codec.as_deref()).map(codec_label).unwrap_or_else(|| "AAC".into());
                let out_ch = live.and_then(|l| l.audio_channels).or(info.output_audio_channels).unwrap_or(2);
                let src_ch = audio.and_then(|s| s.channels);
                let ch_label = channels_label(Some(out_ch));
                let same_codec = audio.and_then(|s| s.codec.as_deref()).map(codec_label).is_some_and(|c| c.eq_ignore_ascii_case(&codec));
                let channels_differ = ch_label.is_some() && src_ch != Some(out_ch);
                let dest = join_parts(&[ch_label.clone(), Some(codec.clone())]);
                if same_codec && !channels_differ {
                    let lower = quality_cap.is_some() || reasons.iter().any(|r| is_quality_reason(r));
                    Some(if lower { "Audio re-encoded at a lower bitrate".into() } else { "Audio re-encoded".into() })
                } else if same_codec {
                    Some(format!("Audio re-encoded to {}", ch_label.unwrap_or(dest)))
                } else {
                    Some(format!("Audio re-encoded to {dest}"))
                }
            } else { None };
            let action = match (video_desc, audio_desc) {
                (Some(v), Some(a)) => format!("{v} · {}", first_lower(&a)),
                (Some(v), None) => format!("{v} · audio unchanged"),
                (None, Some(a)) => format!("Video unchanged · {}", first_lower(&a)),
                (None, None) => "Video unchanged · audio unchanged".into(),
            };
            lines.push(action);
        }
    }

    if let Some(live) = live {
        let mut parts: Vec<String> = Vec::new();
        if let Some(bps) = live.bitrate.filter(|b| *b > 0) { parts.push(format_bitrate(bps)); }
        if let Some(hw) = live.hardware_acceleration.as_deref().filter(|h| !h.is_empty()) {
            parts.push(if hw.eq_ignore_ascii_case("none") { "Software encoding".into() } else { hardware_label(hw) });
        }
        if !parts.is_empty() { lines.push(parts.join(" · ")); }
    }

    let quality_hint = quality_cap.is_some() || reasons.iter().any(|r| is_quality_reason(r));
    let subtitle_hint = has_subtitle && method == PlayMethod::Transcode;
    let tip = match (quality_hint, subtitle_hint) {
        (true, true) => Some("Choosing Original quality or a text subtitle track avoids this.".into()),
        (true, false) => Some("Choosing Original quality avoids this.".into()),
        (false, true) => Some("Choosing a text subtitle track avoids this.".into()),
        _ => None,
    };
    TranscodeDetails { method, badge, title, lines, tip }
}

fn reason_bullet(r: &str, info: &crate::api::TranscodeInfo, video: Option<&MediaStream>, audio: Option<&MediaStream>) -> String {
    let container = info.source_container.split(',').next().unwrap_or_default().trim();
    let video_label = video.map(source_video_label).filter(|s| !s.is_empty());
    let video_res = video.and_then(|s| resolution_label(s.width, s.height));
    let audio_label = audio.map(source_audio_label).filter(|s| !s.is_empty());
    let audio_ch = audio.and_then(|s| channels_label(s.channels));
    match r {
        "ContainerNotSupported" => if container.is_empty() {
            "Container isn't supported here".into()
        } else {
            format!("{} container isn't supported here", container.to_ascii_uppercase())
        },
        "VideoCodecNotSupported" => match video_label {
            Some(v) => format!("{v} video isn't supported here"),
            None => "Video format isn't supported here".into(),
        },
        "AudioCodecNotSupported" => match audio_label {
            Some(a) => format!("{a} audio isn't supported here"),
            None => "Audio format isn't supported here".into(),
        },
        "VideoProfileNotSupported" => match video.and_then(|s| s.profile.as_deref()) {
            Some(p) => format!("Video profile {p} isn't supported here"),
            None => "Video profile isn't supported here".into(),
        },
        "AudioProfileNotSupported" => "Audio profile isn't supported here".into(),
        "VideoLevelNotSupported" => "Video level isn't supported here".into(),
        "AudioLevelNotSupported" => "Audio level isn't supported here".into(),
        "AudioChannelsNotSupported" => match audio_ch {
            Some(ch) => format!("{ch} audio isn't supported here"),
            None => "Audio layout isn't supported here".into(),
        },
        "VideoResolutionNotSupported" => match video_res {
            Some(res) => format!("{res} video isn't supported here"),
            None => "Video resolution isn't supported here".into(),
        },
        "VideoBitDepthNotSupported" => "This video bit depth isn't supported here".into(),
        "VideoFramerateNotSupported" => "This frame rate isn't supported here".into(),
        "VideoRotationNotSupported" => "Rotated video isn't supported here".into(),
        "VideoBitrateNotSupported" | "AudioBitrateNotSupported" | "ContainerBitrateExceedsLimit" => "Over the quality limit you chose".into(),
        "AudioSampleRateNotSupported" => "Audio sample rate isn't supported here".into(),
        "AudioBitDepthNotSupported" => "Audio bit depth isn't supported here".into(),
        "VideoCodecTagNotSupported" => "Video format tag isn't supported here".into(),
        "VideoRangeTypeNotSupported" | "VideoHdrNotSupported" | "VideoDynamicRangeTypeNotSupported" => match video.and_then(|s| s.video_range.as_deref()) {
            Some(range) if !range.eq_ignore_ascii_case("SDR") => format!("{range} video isn't supported here"),
            _ => "HDR video isn't supported here".into(),
        },
        "SubtitleCodecNotSupported" | "SubtitleFormatNotSupported" => "Burning in subtitles (format not supported here)".into(),
        other => {
            let words = humanize(other);
            if words.is_empty() { "This stream needs converting".into() }
            else { format!("{} isn't supported here", words) }
        }
    }
}

fn first_lower(s: &str) -> String {
    let mut chars = s.chars();
    match chars.next() {
        Some(c) => format!("{}{}", c.to_lowercase(), chars.as_str()),
        None => String::new(),
    }
}

fn container_label(c: &str) -> String {
    match c.to_ascii_lowercase().as_str() {
        "mpegts" | "ts" => "MPEG-TS".into(),
        "mp4" => "MP4".into(),
        "mkv" | "matroska" => "MKV".into(),
        other => other.to_ascii_uppercase(),
    }
}

fn humanize(code: &str) -> String {
    let mut out = String::new();
    for (i, c) in code.chars().enumerate() {
        if c.is_uppercase() && i > 0 { out.push(' '); out.push(c.to_ascii_lowercase()); }
        else if i == 0 { out.push(c.to_ascii_uppercase()); }
        else { out.push(c); }
    }
    out
}

fn codec_label(codec: &str) -> String {
    match codec.to_ascii_lowercase().as_str() {
        "h264" | "avc" | "avc1" => "H.264".into(),
        "hevc" | "h265" | "hev1" | "hvc1" => "HEVC".into(),
        "av1" => "AV1".into(),
        "vp8" => "VP8".into(),
        "vp9" => "VP9".into(),
        "mpeg2video" => "MPEG-2".into(),
        "mpeg4" => "MPEG-4".into(),
        "vc1" => "VC-1".into(),
        "aac" => "AAC".into(),
        "ac3" => "AC-3".into(),
        "eac3" => "E-AC-3".into(),
        "dts" => "DTS".into(),
        "truehd" => "TrueHD".into(),
        "flac" => "FLAC".into(),
        "alac" => "ALAC".into(),
        "opus" => "Opus".into(),
        "mp3" => "MP3".into(),
        "webvtt" | "vtt" => "WebVTT".into(),
        "subrip" | "srt" => "SRT".into(),
        "ass" | "ssa" => "ASS".into(),
        other => other.to_ascii_uppercase(),
    }
}

fn resolution_label(width: Option<u32>, height: Option<u32>) -> Option<String> {
    let (w, h) = (width.unwrap_or(0), height.unwrap_or(0));
    if h == 0 && w == 0 { return None; }
    if h >= 2000 || w >= 3500 { return Some("4K".into()); }
    if h > 0 { return Some(format!("{h}p")); }
    if w >= 1920 { return Some("1080p".into()); }
    None
}

fn quality_resolution(short: &str) -> Option<&'static str> {
    match short { "1080p" => Some("1080p"), "720p" => Some("720p"), "480p" => Some("480p"), _ => None }
}

fn channels_label(channels: Option<u32>) -> Option<String> {
    let n = channels?;
    Some(match n {
        1 => "mono".into(),
        2 => "stereo".into(),
        3 => "2.1".into(),
        6 => "5.1".into(),
        7 => "6.1".into(),
        8 => "7.1".into(),
        n => format!("{n} channels"),
    })
}

fn source_video_label(s: &MediaStream) -> String {
    let codec = s.codec.as_deref().map(codec_label);
    let res = resolution_label(s.width, s.height);
    join_parts(&[codec, res])
}

fn source_audio_label(s: &MediaStream) -> String {
    let codec = s.codec.as_deref().map(codec_label);
    let ch = channels_label(s.channels);
    join_parts(&[codec, ch])
}

fn join_parts(parts: &[Option<String>]) -> String {
    parts.iter().flatten().filter(|p| !p.is_empty()).cloned().collect::<Vec<_>>().join(" ")
}

fn format_bitrate(bps: u64) -> String {
    if bps >= 1_000_000 {
        let mbps = bps as f64 / 1_000_000.0;
        format!("{mbps:.1} Mbps")
    } else if bps >= 1_000 {
        format!("{} kbps", (bps as f64 / 1_000.0).round() as u64)
    } else {
        format!("{bps} bps")
    }
}

fn hardware_label(hw: &str) -> String {
    match hw.to_ascii_lowercase().as_str() {
        "none" => "None (software encoding)".into(),
        "videotoolbox" => "VideoToolbox".into(),
        "nvenc" => "NVIDIA NVENC".into(),
        "qsv" => "Intel Quick Sync".into(),
        "vaapi" => "VA-API".into(),
        "amf" => "AMD AMF".into(),
        "mediafoundation" => "Media Foundation".into(),
        "mediacodec" => "Android MediaCodec".into(),
        "v4l2m2m" => "V4L2 M2M".into(),
        _ => hw.to_string(),
    }
}
