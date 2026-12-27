//! What the player asks Jellyfin besides the stream: the item's favourite flag, chapters and
//! trickplay tiles, the series' episodes for the queue, and the favourite toggle.

use crate::api::{LiveTranscode, MediaStream, PlayMethod, Playback, Session, auth, describe, get, tag, ticks};
use crate::player_state::Track;
use serde::Serialize;
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
pub use crate::trickplay::{Chapter, Trickplay, TrickplaySet};

#[derive(Clone, Debug, Default, Serialize)]
pub struct Meta {
    pub favorite: bool,
    pub series_id: Option<String>,
    /// The item's own title ("Name": a movie's title or an episode's name).
    pub name: String,
    /// Jellyfin's item type: "Movie", "Episode"; an episode carries the fields below too.
    pub kind: String,
    /// An episode's series title, season and episode numbers (None/empty for movies).
    pub series_name: Option<String>,
    pub season: Option<u64>,
    pub number: Option<u64>,
    /// Primary image reference (id, tag): poster for a movie, still (or the series' poster
    /// when the episode has no still) for an episode.
    pub image: Option<(String, String)>,
    /// Chapters in order, with their image tags.
    pub chapters: Vec<Chapter>,
    pub trickplay: Option<TrickplaySet>,
    /// The item's synopsis (Jellyfin's Overview), empty when it has none.
    pub overview: String,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct QueueEp {
    pub id: String,
    pub season: Option<u64>,
    pub number: Option<u64>,
    pub title: String,
    /// The episode's synopsis, so the queue's current row can show it without another request.
    #[serde(default)]
    pub overview: String,
    pub still: Option<(String, String)>,
    pub played: bool,
    /// 0..1 when partly watched.
    pub progress: Option<f64>,
    pub resume: f64,
    /// Seconds, 0 when unknown.
    pub runtime: f64,
    /// For a queue entry added outside a series' episode list: the parent's title (series or
    /// movie) and the subtitle line the player shows when jumping to it.
    #[serde(skip)]
    pub parent: Option<String>,
    #[serde(skip)]
    pub subtitle: Option<String>,
    /// Whether this queue entry is an episode (as opposed to a movie or other item that
    /// remembers under its own item id).
    #[serde(skip)]
    pub is_episode: bool,
    /// The episode's series, when known without asking the server again, so the show's
    /// remembered choices can be resolved as the file opens.
    #[serde(skip)]
    pub series_id: Option<String>,
}

#[allow(dead_code)]
pub fn meta(s: &Session, id: &str) -> Result<Meta, String> {
    meta_with(s, id, false)
}

/// The item's favourite flag and series; with `extras`, also chapters and trickplay.
pub fn meta_with(s: &Session, id: &str, extras: bool) -> Result<Meta, String> {
    let fields = if extras { "&Fields=Overview,Chapters,Trickplay" } else { "&Fields=Overview" };
    let v = get(s, &format!("/Items/{id}?userId={}{fields}", s.user_id))?;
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
        chapters: if extras { crate::trickplay::parse_chapters(&v["Chapters"]) } else { Vec::new() },
        trickplay: if extras { TrickplaySet::parse(&v["Trickplay"]) } else { None },
        overview: v["Overview"].as_str().unwrap_or_default().to_string(),
    })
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
            overview: x["Overview"].as_str().unwrap_or_default().to_string(),
            still: tag(x, &id, "Primary"),
            played: ud["Played"].as_bool().unwrap_or(false),
            progress: ud["PlayedPercentage"].as_f64().filter(|p| *p > 0.0).map(|p| p / 100.0),
            resume: ticks(&ud["PlaybackPositionTicks"]),
            runtime: ticks(&x["RunTimeTicks"]),
            id,
            parent: None,
            subtitle: None,
            is_episode: true,
            series_id: Some(series.to_string()),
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

/// Text that might be a URL, a query string or a token-bearing label. Such text must never be
/// shown as a subtitle name.
pub fn is_url_like_text(raw: &str) -> bool {
    let t = raw.trim();
    let l = t.to_ascii_lowercase();
    t.is_empty() || t.contains("://") || t.contains('?') || t.contains('&') || t.contains('=')
        || l.contains("apikey") || l.contains("api_key") || l.starts_with("stream.")
        || l.contains("/videos/") || l.contains("/subtitles/")
}

/// A title/provider/filename safe to show in a menu: URL-like strings are dropped.
pub fn safe_metadata_text(raw: &str) -> Option<String> {
    let t = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    if is_url_like_text(&t) { None } else { Some(t) }
}

/// How a subtitle codec is named in menus ("subrip" → "SRT").
pub fn subtitle_codec_label(codec: &str) -> String {
    match codec.trim().to_ascii_lowercase().as_str() {
        "subrip" | "srt" => "SRT".into(),
        "webvtt" | "vtt" => "VTT".into(),
        "ass" | "ssa" => "ASS".into(),
        "pgssub" | "pgs" => "PGS".into(),
        "dvdsub" | "vobsub" => "DVDSUB".into(),
        _ => codec.trim().to_ascii_uppercase(),
    }
}

fn subtitle_base_from(lang: Option<&str>, codec: Option<&str>, title: Option<&str>, forced: bool, sdh: bool) -> String {
    let mut parts: Vec<String> = Vec::new();
    if let Some(l) = lang.filter(|l| !l.trim().is_empty()) {
        parts.push(crate::series_prefs::lang_name(l));
    } else if let Some(t) = title.and_then(safe_metadata_text) {
        parts.push(t);
    } else {
        parts.push("Subtitle".into());
    }
    if let Some(c) = codec.filter(|c| !c.trim().is_empty()) {
        let c = subtitle_codec_label(c);
        if !parts.iter().any(|p| p.eq_ignore_ascii_case(&c)) { parts.push(c); }
    }
    if forced { parts.push("Forced".into()); }
    if sdh { parts.push("SDH".into()); }
    parts.join(" · ")
}

/// The clean base label of a Jellyfin subtitle stream: language, codec and flags.
pub fn subtitle_stream_label(stream: &MediaStream) -> String {
    subtitle_base_from(
        stream.language.as_deref(), stream.codec.as_deref(), stream.title.as_deref(),
        stream.forced, stream.hearing_impaired,
    )
}

/// The clean fallback label of a decoder track with no matching Jellyfin stream.
pub fn subtitle_track_label(track: &Track) -> String {
    let title = track.title.as_deref().and_then(safe_metadata_text);
    subtitle_base_from(track.lang.as_deref(), track.codec.as_deref(), title.as_deref(), track.forced, track.hearing_impaired)
}

fn meaningful_descriptor(base: &str, candidate: &str) -> Option<String> {
    let c = safe_metadata_text(candidate)?;
    let lower = c.to_ascii_lowercase();
    let base_lower = base.to_ascii_lowercase();
    if base_lower.split(" · ").any(|p| p.len() >= 2 && lower.contains(p)) { return None; }
    if lower.len() <= 1 && !lower.chars().all(|ch| ch.is_ascii_digit()) { return None; }
    Some(c)
}

fn subtitle_file_hint(stream: &MediaStream) -> Option<String> {
    let name = stream.file_name.as_deref()?.trim();
    let stem = name.rsplit_once('.').map(|(a, _)| a).unwrap_or(name);
    let tail = stem.rsplit_once(']').map(|(_, t)| t).unwrap_or(stem);
    let lang_key = stream.language.as_deref().map(crate::series_prefs::lang_key).unwrap_or_default();
    let codec_key = stream.codec.as_deref().unwrap_or("").to_ascii_lowercase();
    let mut tokens: Vec<String> = Vec::new();
    for raw in tail.split(|ch: char| !ch.is_ascii_alphanumeric()) {
        let l = raw.trim().to_ascii_lowercase();
        let flag = matches!(l.as_str(), "sdh" | "hi" | "cc" | "forced");
        let number = !l.is_empty() && l.chars().all(|ch| ch.is_ascii_digit());
        if l.is_empty() || l == lang_key || l == codec_key || (!flag && !number) { continue; }
        if !tokens.iter().any(|t| t == &l) { tokens.push(l); }
        if tokens.len() == 2 { break; }
    }
    (!tokens.is_empty()).then(|| {
        tokens.iter().map(|t| if t == "sdh" || t == "hi" { "SDH".to_string() } else if t == "cc" { "CC".into() } else { t.clone() }).collect::<Vec<_>>().join(" ")
    })
}

/// Builds the subtitle menu rows from decoder tracks and their matched Jellyfin streams: labels
/// come from stream metadata (never a URL or token), duplicate tracks/URLs are dropped, and
/// tracks that share a language/codec get a safe Title/provider/filename/track disambiguator.
pub fn subtitle_rows<'a, I>(tracks: I, providers: &HashMap<i64, String>) -> Vec<SubTrack>
where
    I: IntoIterator<Item = (&'a Track, Option<&'a MediaStream>)>,
{
    struct Entry {
        id: i64,
        selected: bool,
        base: String,
        descriptors: Vec<String>,
    }
    let mut entries: Vec<Entry> = Vec::new();
    let mut seen_streams = std::collections::HashSet::new();
    let mut seen_urls = std::collections::HashSet::new();
    for (track, stream) in tracks {
        if let Some(s) = stream {
            if !seen_streams.insert(s.index) { continue; }
            if let Some(url) = s.delivery_url.as_deref() {
                let key = url.split_once('?').map(|(base, _)| base).unwrap_or(url).to_string();
                if !key.is_empty() && !seen_urls.insert(key) { continue; }
            }
        }
        let (base, mut descriptors) = match stream {
            Some(s) => {
                let base = subtitle_stream_label(s);
                let mut d: Vec<String> = Vec::new();
                if let Some(t) = s.title.as_deref().and_then(|t| meaningful_descriptor(&base, t)) {
                    d.push(t);
                }
                if let Some(provider) = providers.get(&s.index).and_then(|p| meaningful_descriptor(&base, p)) {
                    if !d.iter().any(|x| x.eq_ignore_ascii_case(&provider)) { d.push(provider); }
                }
                if let Some(hint) = subtitle_file_hint(s).and_then(|h| meaningful_descriptor(&base, &h)) {
                    if !d.iter().any(|x| x.eq_ignore_ascii_case(&hint)) { d.push(hint); }
                }
                d.push(if s.is_external { "External".into() } else { "Embedded".into() });
                d.push(format!("Track {}", s.index));
                (base, d)
            }
            None => {
                let base = subtitle_track_label(track);
                let mut d = vec![if track.external { "External".into() } else { "Embedded".into() }];
                d.push(format!("Track {}", track.id));
                (base, d)
            }
        };
        // Drop descriptors already present in the base label.
        let base_lower = base.to_ascii_lowercase();
        let base_parts: Vec<&str> = base_lower.split(" · ").collect();
        descriptors.retain(|d| {
            let l = d.to_ascii_lowercase();
            !base_parts.iter().any(|p| *p == l)
        });
        if descriptors.is_empty() { descriptors.push(format!("Track {}", track.id)); }
        entries.push(Entry { id: track.id, selected: track.selected, base, descriptors });
    }
    let mut labels: Vec<String> = entries.iter().map(|e| e.base.clone()).collect();
    for depth in 0..8 {
        let mut groups: std::collections::HashMap<String, Vec<usize>> = std::collections::HashMap::new();
        for (i, label) in labels.iter().enumerate() {
            groups.entry(label.clone()).or_default().push(i);
        }
        let dup = groups.values().any(|g| g.len() > 1);
        if !dup { break; }
        for group in groups.values().filter(|g| g.len() > 1) {
            for &idx in group {
                let e = &entries[idx];
                if let Some(d) = e.descriptors.get(depth) {
                    let suffix = e.descriptors[..=depth].join(" · ");
                    labels[idx] = format!("{} · {suffix}", e.base);
                } else {
                    labels[idx] = format!("{} · Track {}", e.base, e.id);
                }
            }
        }
    }
    entries.into_iter().zip(labels).map(|(e, label)| SubTrack { id: e.id, label, selected: e.selected }).collect()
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

/// The subtitle track a press of C turns on while subtitles are off: the last-used track for
/// the item, else the server's preferred/default track, else the first one available.
pub fn subtitle_on_choice<'a>(tracks: &'a [SubTrack], last_used: Option<i64>, preferred: Option<i64>) -> Option<&'a SubTrack> {
    let last = last_used.and_then(|id| tracks.iter().find(|t| t.id == id));
    let pref = preferred.and_then(|id| tracks.iter().find(|t| t.id == id));
    last.or(pref).or_else(|| tracks.first())
}

/// Picks the next subtitle state: on → off (remembering the active track); off → the track
/// subtitle_on_choice selects.
pub fn subtitle_toggle(tracks: &[SubTrack], last_used: Option<i64>, preferred: Option<i64>) -> SubtitleToggle {
    if let Some(t) = tracks.iter().find(|t| t.selected) {
        return SubtitleToggle::Off { id: t.id };
    }
    let Some(pick) = subtitle_on_choice(tracks, last_used, preferred) else { return SubtitleToggle::NoTracks };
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
