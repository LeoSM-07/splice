//! Remembered audio, subtitle and speed choices per series (per item for movies), behind the
//! `SeriesChoices` lab.
//!
//! Choices are stored as language + subtitle kind (forced / SDH / full) + a title hint, never as
//! a stream index: episode files list their streams in different orders. Playback matches the
//! remembered descriptor against whatever tracks the episode actually has and falls back to the
//! Jellyfin user's own preferences (the server's `DefaultAudioStreamIndex` /
//! `DefaultSubtitleStreamIndex`) when nothing matches.
//!
//! Storage is one JSON blob (`series_prefs.json`) under the app's support directory on the
//! desktop, in `localStorage` on the web, keyed by server + profile and then by series id (or
//! item id for a movie). Writes are debounced; the `Session` below is the per-playback state the
//! player keeps and only the player's explicit menu/key actions record new choices, so tracks
//! the decoder picks on its own are never captured.

use crate::api::{MediaStream, Session as ApiSession};
use crate::player_state::Track;
use crate::store;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

const FILE: &str = "series_prefs.json";
const SAVE_DELAY: Duration = Duration::from_millis(500);

// ── Data model ───────────────────────────────────────────────────────────────────────

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SubKind {
    #[default]
    Full,
    Forced,
    Sdh,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AudioPref {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lang: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "lowercase")]
pub enum SubPref {
    Off,
    Track {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        lang: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        title: Option<String>,
        kind: SubKind,
    },
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Pref {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub audio: Option<AudioPref>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subtitle: Option<SubPref>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub speed: Option<f64>,
    /// The show's (or movie's) title for the Settings list; older entries resolve it from the
    /// server and fall back to a generic label.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// Whether the entry is a "show" or a "movie", for the Settings list and its fallback label.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    /// Whether recaps and previews may auto-skip for this show (`false` once the person cancels
    /// the auto-skip countdown; unset means the first time auto-skips with a countdown).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto_skip_recaps: Option<bool>,
}

impl Pref {
    fn has_any(&self) -> bool {
        self.audio.is_some() || self.subtitle.is_some() || self.speed.is_some()
            || self.auto_skip_recaps.is_some()
    }
}

/// What an audio/subtitle pref resolves to among an item's tracks or streams.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SubPick {
    Off,
    Track(i64),
    /// The pref names nothing this item has: keep the server/player default.
    Unmatched,
}

// ── Language and title matching ──────────────────────────────────────────────────────

/// Canonical short language key ("en", "es", …): accepts ISO 639-1 and 639-2/3 spellings and
/// strips a region ("en-US" → "en").
pub fn lang_key(lang: &str) -> String {
    let base = lang.trim().to_lowercase();
    let base = base.split(['-', '_']).next().unwrap_or("").to_string();
    let mapped = match base.as_str() {
        "en" | "eng" => "en", "es" | "spa" => "es", "fr" | "fre" | "fra" => "fr",
        "de" | "deu" | "ger" => "de", "it" | "ita" => "it", "pt" | "por" => "pt",
        "ru" | "rus" => "ru", "ja" | "jpn" => "ja", "ko" | "kor" => "ko",
        "zh" | "chi" | "zho" => "zh", "nl" | "dut" | "nld" => "nl", "pl" | "pol" => "pl",
        "sv" | "swe" => "sv", "no" | "nor" | "nob" | "nb" => "no", "nn" | "nno" => "nn",
        "da" | "dan" => "da", "fi" | "fin" => "fi", "is" | "ice" | "isl" => "is",
        "cs" | "cze" | "ces" => "cs", "sk" | "slo" | "slk" => "sk", "hu" | "hun" => "hu",
        "ro" | "rum" | "ron" => "ro", "bg" | "bul" => "bg", "el" | "gre" | "ell" => "el",
        "tr" | "tur" => "tr", "he" | "heb" => "he", "ar" | "ara" => "ar", "hi" | "hin" => "hi",
        "th" | "tha" => "th", "vi" | "vie" => "vi", "id" | "ind" => "id",
        "ms" | "may" | "msa" => "ms", "uk" | "ukr" => "uk", "hr" | "hrv" => "hr",
        "sr" | "srp" => "sr", "sl" | "slv" => "sl", "et" | "est" => "et", "lv" | "lav" => "lv",
        "lt" | "lit" => "lt", "fa" | "per" | "fas" => "fa", "ca" | "cat" => "ca",
        "eu" | "eus" | "baq" => "eu", "gl" | "glg" => "gl", "ta" | "tam" => "ta",
        "te" | "tel" => "te", "ml" | "mal" => "ml", "bn" | "ben" => "bn", "ur" | "urd" => "ur",
        "tl" | "tgl" | "fil" => "tl",
        other => other,
    };
    mapped.to_string()
}

pub fn lang_name(lang: &str) -> String {
    let key = lang_key(lang);
    match key.as_str() {
        "en" => "English", "es" => "Spanish", "fr" => "French", "de" => "German",
        "it" => "Italian", "pt" => "Portuguese", "ru" => "Russian", "ja" => "Japanese",
        "ko" => "Korean", "zh" => "Chinese", "nl" => "Dutch", "pl" => "Polish",
        "sv" => "Swedish", "no" => "Norwegian", "nn" => "Norwegian", "da" => "Danish",
        "fi" => "Finnish", "is" => "Icelandic", "cs" => "Czech", "sk" => "Slovak",
        "hu" => "Hungarian", "ro" => "Romanian", "bg" => "Bulgarian", "el" => "Greek",
        "tr" => "Turkish", "he" => "Hebrew", "ar" => "Arabic", "hi" => "Hindi",
        "th" => "Thai", "vi" => "Vietnamese", "id" => "Indonesian", "ms" => "Malay",
        "uk" => "Ukrainian", "hr" => "Croatian", "sr" => "Serbian", "sl" => "Slovenian",
        "et" => "Estonian", "lv" => "Latvian", "lt" => "Lithuanian", "fa" => "Persian",
        "ca" => "Catalan", "eu" => "Basque", "gl" => "Galician", "ta" => "Tamil",
        "te" => "Telugu", "ml" => "Malayalam", "bn" => "Bengali", "ur" => "Urdu",
        "tl" => "Tagalog",
        _ => return key.to_uppercase(),
    }.into()
}

fn norm_title(title: Option<&str>) -> Option<String> {
    let t = title?.trim().to_lowercase();
    (!t.is_empty()).then_some(t)
}

fn title_has_forced(title: Option<&str>) -> bool {
    norm_title(title).is_some_and(|t| t.contains("forced"))
}

fn title_says_sdh(title: Option<&str>) -> bool {
    let Some(t) = norm_title(title) else { return false };
    if t.contains("sdh") || t.contains("hearing impaired") || t.contains("hearing-impaired")
        || t.contains("closed caption") || t.contains("closed-caption") {
        return true;
    }
    t.split(|c: char| !c.is_alphanumeric()).any(|w| w == "cc")
}

fn is_commentary(title: Option<&str>) -> bool {
    norm_title(title).is_some_and(|t| t.contains("commentary") || t.contains("descriptive"))
}

/// The subtitle kind a track represents: forced, SDH, or full.
pub fn kind_of(forced: bool, title: Option<&str>, hearing: bool) -> SubKind {
    if forced || title_has_forced(title) {
        SubKind::Forced
    } else if hearing || title_says_sdh(title) {
        SubKind::Sdh
    } else {
        SubKind::Full
    }
}

#[derive(Clone, Copy)]
struct Cand<'a> {
    id: i64,
    lang: Option<&'a str>,
    title: Option<&'a str>,
    forced: bool,
    hearing: bool,
}

fn audio_pref_from(lang: Option<&str>, title: Option<&str>) -> AudioPref {
    AudioPref {
        lang: lang.filter(|l| !l.trim().is_empty()).map(lang_key),
        title: title.map(str::trim).filter(|t| !t.is_empty()).map(String::from),
    }
}

fn sub_pref_from(lang: Option<&str>, title: Option<&str>, forced: bool, hearing: bool) -> SubPref {
    SubPref::Track {
        lang: lang.filter(|l| !l.trim().is_empty()).map(lang_key),
        title: title.map(str::trim).filter(|t| !t.is_empty()).map(String::from),
        kind: kind_of(forced, title, hearing),
    }
}

pub fn audio_pref_from_track(t: &Track) -> AudioPref {
    audio_pref_from(t.lang.as_deref(), t.title.as_deref())
}

pub fn sub_pref_from_track(t: &Track) -> SubPref {
    sub_pref_from(t.lang.as_deref(), t.title.as_deref(), t.forced, t.hearing_impaired)
}

pub fn audio_pref_from_stream(s: &MediaStream) -> AudioPref {
    audio_pref_from(s.language.as_deref(), s.title.as_deref())
}

pub fn sub_pref_from_stream(s: &MediaStream) -> SubPref {
    sub_pref_from(s.language.as_deref(), s.title.as_deref(), s.forced, s.hearing_impaired)
}

fn match_audio(cands: &[Cand], pref: &AudioPref) -> Option<i64> {
    let pl = pref.lang.as_deref().map(lang_key).filter(|l| !l.is_empty());
    let pt = norm_title(pref.title.as_deref());
    if pl.is_none() && pt.is_none() { return None; }
    let mut best: Option<(i32, i64)> = None;
    for c in cands {
        let mut score = 0;
        let cl = c.lang.filter(|l| !l.trim().is_empty()).map(lang_key);
        if let Some(pl) = &pl {
            if cl.as_deref() == Some(pl.as_str()) { score += 10; } else { continue; }
        }
        if let Some(pt) = &pt {
            let matches = norm_title(c.title).is_some_and(|ct| ct == *pt || ct.contains(pt.as_str()) || pt.contains(ct.as_str()));
            if matches { score += 5; }
            else if pl.is_none() { continue; }
        } else if !is_commentary(c.title) {
            score += 1;
        }
        if best.is_none_or(|(b, _)| score > b) { best = Some((score, c.id)); }
    }
    best.map(|(_, id)| id)
}

fn match_sub(cands: &[Cand], pref: &SubPref) -> SubPick {
    let SubPref::Track { lang, title, kind } = pref else { return SubPick::Off };
    let pl = lang.as_deref().map(lang_key).filter(|l| !l.is_empty());
    let pt = norm_title(title.as_deref());
    if pl.is_none() && pt.is_none() { return SubPick::Unmatched; }
    let mut best: Option<(i32, i64)> = None;
    for c in cands {
        if kind_of(c.forced, c.title, c.hearing) != *kind { continue; }
        let mut score = 0;
        let cl = c.lang.filter(|l| !l.trim().is_empty()).map(lang_key);
        if let Some(pl) = &pl {
            if cl.as_deref() == Some(pl.as_str()) { score += 10; } else { continue; }
        }
        if let Some(pt) = &pt {
            if norm_title(c.title).is_some_and(|ct| ct == *pt || ct.contains(pt.as_str()) || pt.contains(ct.as_str())) {
                score += 5;
            } else if pl.is_none() {
                continue;
            }
        } else {
            score += 1;
        }
        if best.is_none_or(|(b, _)| score > b) { best = Some((score, c.id)); }
    }
    match best {
        Some((_, id)) => SubPick::Track(id),
        None => SubPick::Unmatched,
    }
}

#[allow(dead_code)]
fn track_cands<'a>(tracks: &'a [Track], kind: &str) -> Vec<Cand<'a>> {
    tracks.iter().filter(|t| t.kind.eq_ignore_ascii_case(kind)).map(|t| Cand {
        id: t.id, lang: t.lang.as_deref(), title: t.title.as_deref(),
        forced: t.forced, hearing: t.hearing_impaired,
    }).collect()
}

#[allow(dead_code)]
fn stream_cands<'a>(streams: &'a [MediaStream], kind: &str) -> Vec<Cand<'a>> {
    streams.iter().filter(|s| s.kind.eq_ignore_ascii_case(kind)).map(|s| Cand {
        id: s.index, lang: s.language.as_deref(), title: s.title.as_deref(),
        forced: s.forced, hearing: s.hearing_impaired,
    }).collect()
}

/// The mpv track for a remembered audio choice, or None when nothing matches.
#[allow(dead_code)]
pub fn pick_audio(tracks: &[Track], pref: &AudioPref) -> Option<i64> {
    match_audio(&track_cands(tracks, "audio"), pref)
}

/// The mpv track (or Off) for a remembered subtitle choice.
#[allow(dead_code)]
pub fn pick_sub(tracks: &[Track], pref: &SubPref) -> SubPick {
    let SubPref::Track { .. } = pref else { return SubPick::Off };
    match_sub(&track_cands(tracks, "sub"), pref)
}

/// The Jellyfin stream index for a remembered audio choice.
#[allow(dead_code)]
pub fn pick_audio_stream(streams: &[MediaStream], pref: &AudioPref) -> Option<i64> {
    match_audio(&stream_cands(streams, "Audio"), pref)
}

/// The Jellyfin stream index (or Off / -1 for the browser) for a remembered subtitle choice.
#[allow(dead_code)]
pub fn pick_sub_stream(streams: &[MediaStream], pref: &SubPref) -> SubPick {
    let SubPref::Track { .. } = pref else { return SubPick::Off };
    match_sub(&stream_cands(streams, "Subtitle"), pref)
}

// ── Pill text ────────────────────────────────────────────────────────────────────────

fn trim(v: f64) -> String {
    let s = format!("{v:.2}");
    s.trim_end_matches('0').trim_end_matches('.').to_string()
}

fn audio_label(a: &AudioPref) -> String {
    if let Some(l) = &a.lang { lang_name(l) }
    else if let Some(t) = &a.title { t.clone() }
    else { "Audio".into() }
}

fn sub_label(s: &SubPref) -> String {
    match s {
        SubPref::Off => "Subtitles off".into(),
        SubPref::Track { lang, title, kind } => {
            let base = match (lang, title) {
                (Some(l), _) => lang_name(l),
                (None, Some(t)) => t.clone(),
                _ => "Subtitles".into(),
            };
            match kind {
                SubKind::Forced => format!("{base} (Forced)"),
                SubKind::Sdh => format!("{base} (SDH)"),
                SubKind::Full => base,
            }
        }
    }
}

fn summary(p: &Pref) -> String {
    let mut parts: Vec<String> = Vec::new();
    if let Some(a) = &p.audio { parts.push(audio_label(a)); }
    if let Some(s) = &p.subtitle { parts.push(sub_label(s)); }
    if let Some(v) = p.speed { parts.push(format!("{}×", trim(v))); }
    parts.join(" · ")
}

// ── Persistence ──────────────────────────────────────────────────────────────────────

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct Db {
    #[serde(default)]
    profiles: HashMap<String, HashMap<String, Pref>>,
}

struct Saved {
    db: Db,
    loaded: bool,
    rev: u64,
    saved: u64,
}

static DB: OnceLock<Mutex<Saved>> = OnceLock::new();

fn db() -> &'static Mutex<Saved> {
    DB.get_or_init(|| Mutex::new(Saved {
        db: Db::default(), loaded: false, rev: 0, saved: 0,
    }))
}

fn with_db<R>(f: impl FnOnce(&mut Saved) -> R) -> R {
    let mut guard = db().lock().unwrap_or_else(|e| e.into_inner());
    if !guard.loaded {
        guard.db = store::read(FILE)
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        guard.loaded = true;
    }
    f(&mut guard)
}

fn profile_key(session: &ApiSession) -> String {
    format!("{}|{}", session.server.trim_end_matches('/'), session.user_id)
}

/// A remembered show or movie, for the Per-show choices list in Settings.
#[derive(Clone, Debug, PartialEq)]
pub struct Remembered {
    pub key: String,
    pub title: String,
    pub summary: String,
    /// Whether this entry already has a stored display name.
    pub named: bool,
}

fn fallback_title(pref: &Pref) -> String {
    if pref.kind.as_deref() == Some("movie") { "Unknown movie".into() } else { "Unknown show".into() }
}

/// Every remembered choice for the signed-in profile, sorted by title. Entries without a stored
/// title show a generic fallback rather than their raw Jellyfin id.
pub fn list(session: &ApiSession) -> Vec<Remembered> {
    let profile = profile_key(session);
    with_db(|st| {
        let Some(map) = st.db.profiles.get(&profile) else { return Vec::new() };
        let mut out: Vec<Remembered> = map.iter().filter_map(|(key, pref)| {
            let summary = summary(pref);
            if summary.is_empty() { return None; }
            let stored = pref.title.clone().filter(|t| !t.trim().is_empty());
            let named = stored.is_some();
            let title = stored.unwrap_or_else(|| fallback_title(pref));
            Some(Remembered { key: key.clone(), title, summary, named })
        }).collect();
        out.sort_by(|a, b| a.title.to_lowercase().cmp(&b.title.to_lowercase()).then_with(|| a.key.cmp(&b.key)));
        out
    })
}

/// Keys of remembered entries that still have no display name, sorted.
pub fn missing_names(session: &ApiSession) -> Vec<String> {
    let profile = profile_key(session);
    with_db(|st| {
        let Some(map) = st.db.profiles.get(&profile) else { return Vec::new() };
        let mut out: Vec<String> = map.iter().filter_map(|(key, pref)| {
            let summary = summary(pref);
            let named = pref.title.as_deref().is_some_and(|t| !t.trim().is_empty());
            if summary.is_empty() || named { None } else { Some(key.clone()) }
        }).collect();
        out.sort();
        out
    })
}

/// Stores resolved display names and kinds for remembered entries that lacked them, writing the
/// prefs file back so the resolution is cached for offline launches too.
pub fn set_titles(session: &ApiSession, names: &[(String, String, String)]) -> bool {
    let profile = profile_key(session);
    let (changed, rev) = with_db(|st| {
        let mut changed = false;
        let mut rev = st.rev;
        if let Some(map) = st.db.profiles.get_mut(&profile) {
            for (key, name, kind) in names {
                let name = name.trim();
                if name.is_empty() { continue; }
                let Some(pref) = map.get_mut(key) else { continue };
                let mut touched = false;
                if pref.title.as_deref().map_or(true, |t| t.trim().is_empty()) {
                    pref.title = Some(name.to_string());
                    touched = true;
                }
                if pref.kind.is_none() {
                    pref.kind = Some(if kind == "Movie" { "movie" } else { "show" }.into());
                    touched = true;
                }
                changed |= touched;
            }
            if changed {
                st.rev += 1;
                rev = st.rev;
            }
        }
        (changed, rev)
    });
    if changed { schedule_save(rev); }
    changed
}

/// Forgets one remembered show or movie for the signed-in profile.
pub fn forget(session: &ApiSession, key: &str) -> bool {
    remove_pref(&profile_key(session), key)
}

/// Forgets every remembered show or movie for the signed-in profile.
pub fn forget_all(session: &ApiSession) -> bool {
    let profile = profile_key(session);
    let (existed, rev) = with_db(|st| {
        let existed = st.db.profiles.remove(&profile).is_some();
        if existed { st.rev += 1; }
        (existed, st.rev)
    });
    if existed { schedule_save(rev); }
    existed
}

/// Resolves the "Remember choices per show" setting from `player.json`'s saved value. The
/// one-time migration in `remember_choices_migrated` turns it on for every pre-existing file,
/// even one that saved `false` before the setting was on by default; after that, a saved
/// `false` is a deliberate choice and sticks.
pub fn resolve_remember_choices(saved: Option<bool>, migrated: bool) -> bool {
    if migrated { saved.unwrap_or(true) } else { true }
}

/// Whether per-show choices are enabled, read from `player.json` for editions that don't keep
/// the desktop/web preference cache in memory (iOS and FFI defaults).
#[cfg_attr(not(target_os = "ios"), allow(dead_code))]
pub fn remembered_choices_from_disk() -> bool {
    #[derive(Deserialize, Default)]
    #[serde(default)]
    struct Saved {
        remember_choices: Option<bool>,
        remember_choices_migrated: bool,
    }
    let saved = crate::store::read("player.json")
        .and_then(|b| serde_json::from_slice::<Saved>(&b).ok())
        .unwrap_or_default();
    resolve_remember_choices(saved.remember_choices, saved.remember_choices_migrated)
}

fn load_pref(profile: &str, key: &str) -> Option<Pref> {
    with_db(|st| st.db.profiles.get(profile)?.get(key).cloned())
}

fn store_pref(profile: &str, key: &str, pref: Pref) {
    let rev = with_db(|st| {
        let map = st.db.profiles.entry(profile.to_string()).or_default();
        if pref.has_any() { map.insert(key.to_string(), pref); } else { map.remove(key); }
        if map.is_empty() { st.db.profiles.remove(profile); }
        st.rev += 1;
        st.rev
    });
    schedule_save(rev);
}

fn remove_pref(profile: &str, key: &str) -> bool {
    let (rev, existed) = with_db(|st| {
        let existed = match st.db.profiles.get_mut(profile) {
            Some(map) => {
                let had = map.remove(key).is_some();
                if map.is_empty() { st.db.profiles.remove(profile); }
                had
            }
            None => false,
        };
        if existed { st.rev += 1; }
        (st.rev, existed)
    });
    if existed { schedule_save(rev); }
    existed
}

fn flush(rev: u64) {
    let bytes = with_db(|st| {
        if st.saved >= rev { return None; }
        st.saved = st.rev;
        Some(serde_json::to_vec_pretty(&st.db).unwrap_or_default())
    });
    if let Some(bytes) = bytes { store::write(FILE, &bytes); }
}

#[cfg(target_arch = "wasm32")]
fn schedule_save(rev: u64) {
    let _ = rune_core::task::spawn_after("series-prefs-save", SAVE_DELAY, move || flush(rev));
}

#[cfg(not(target_arch = "wasm32"))]
fn schedule_save(rev: u64) {
    let _ = std::thread::Builder::new().name("series-prefs-save".into()).spawn(move || {
        std::thread::sleep(SAVE_DELAY);
        flush(rev);
    });
}

// ── Per-playback session ─────────────────────────────────────────────────────────────

/// What the caller knows about a playback's bucket before its metadata arrives.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum ChoiceHint {
    /// An episode whose series is not known yet: leave unresolved until metadata arrives.
    #[default]
    Unknown,
    /// A movie or other non-episode: its own item bucket.
    Item,
    /// An episode whose series is already known.
    Series(String),
}

impl ChoiceHint {
    /// A hint for an item of Jellyfin's kind (`"Episode"`, `"Movie"`, …).
    pub fn for_item(kind: &str, series_id: Option<String>) -> Self {
        if kind.eq_ignore_ascii_case("Episode") {
            match series_id {
                Some(series) => ChoiceHint::Series(series),
                None => ChoiceHint::Unknown,
            }
        } else {
            ChoiceHint::Item
        }
    }
}

#[derive(Clone, Debug)]
pub struct Session {
    enabled: bool,
    profile: String,
    item_id: String,
    /// The show's (or movie's) title, stored with a remembered choice for the Settings list.
    title: String,
    /// Whether this playback remembers into a show or a movie bucket ("show"/"movie").
    kind: Option<String>,
    resolved: bool,
    /// The resolved bucket was confirmed by the item's own metadata (not only a caller hint).
    confirmed: bool,
    series_id: Option<String>,
    key: Option<String>,
    pref: Option<Pref>,
    audio_applied: bool,
    subtitle_applied: bool,
    speed_applied: bool,
    /// Choices made this playback that haven't been written to a confirmed bucket yet: either
    /// before the series key resolved, or while a caller's hint awaits metadata confirmation.
    pending_audio: Option<AudioPref>,
    pending_subtitle: Option<SubPref>,
    pending_speed: Option<f64>,
    pending_recap_auto: Option<bool>,
}

impl Session {
    pub fn new(enabled: bool, session: &ApiSession, item_id: &str, title: &str) -> Self {
        Session {
            enabled, profile: profile_key(session), item_id: item_id.to_string(),
            title: title.to_string(), kind: None,
            resolved: false, confirmed: false, series_id: None, key: None, pref: None,
            audio_applied: false, subtitle_applied: false, speed_applied: false,
            pending_audio: None, pending_subtitle: None, pending_speed: None,
            pending_recap_auto: None,
        }
    }

    pub fn enabled(&self) -> bool { self.enabled }
    pub fn is_resolved(&self) -> bool { self.resolved }
    pub fn series_id(&self) -> Option<&str> { self.series_id.as_deref() }

    fn bucket_for(&self, series_id: &Option<String>) -> (String, String) {
        let kind = if series_id.is_some() { "show" } else { "movie" }.to_string();
        let key = series_id.clone().unwrap_or_else(|| self.item_id.clone());
        (kind, key)
    }

    fn stamp(&self, pref: &mut Pref) {
        let title = self.title.trim();
        if !title.is_empty() { pref.title = Some(title.to_string()); }
        if let Some(kind) = &self.kind { pref.kind = Some(kind.clone()); }
    }

    fn has_pending(&self) -> bool {
        self.pending_audio.is_some() || self.pending_subtitle.is_some()
            || self.pending_speed.is_some() || self.pending_recap_auto.is_some()
    }

    /// Overlays choices made this playback onto `pref`, taking them out of the pending slots.
    fn take_pending(&mut self, pref: &mut Option<Pref>) -> bool {
        let mut changed = false;
        if let Some(a) = self.pending_audio.take() {
            pref.get_or_insert_with(Pref::default).audio = Some(a);
            changed = true;
        }
        if let Some(s) = self.pending_subtitle.take() {
            pref.get_or_insert_with(Pref::default).subtitle = Some(s);
            changed = true;
        }
        if let Some(v) = self.pending_speed.take() {
            pref.get_or_insert_with(Pref::default).speed = Some(v);
            changed = true;
        }
        if let Some(auto) = self.pending_recap_auto.take() {
            pref.get_or_insert_with(Pref::default).auto_skip_recaps = Some(auto);
            changed = true;
        }
        changed
    }

    fn commit(&mut self, key: &str, pref: Option<Pref>, store: bool) {
        let pref = pref.filter(Pref::has_any);
        if store && let Some(p) = &pref {
            store_pref(&self.profile, key, p.clone());
            if std::env::var_os("SPLICE_DEBUG").is_some() {
                eprintln!("splice: remember {key}: {}", summary(p));
            }
        }
        self.pref = pref;
    }

    fn sync_applied(&mut self, speed_locked: bool) {
        // With nothing remembered there is nothing to apply automatically: mark each side
        // settled so choices the person makes later in this playback are only recorded, never
        // re-applied as if they had been remembered from an earlier episode.
        self.audio_applied = self.pref.as_ref().is_none_or(|p| p.audio.is_none());
        self.subtitle_applied = self.pref.as_ref().is_none_or(|p| p.subtitle.is_none());
        self.speed_applied = speed_locked || self.pref.as_ref().is_none_or(|p| p.speed.is_none());
    }

    /// Resolves the bucket from what the caller already knows (a show or movie), before the
    /// item's metadata arrives. The hint is provisional: choices made until metadata confirms
    /// (or corrects) it are held in memory, never written under a guessed bucket.
    pub fn apply_hint(&mut self, hint: ChoiceHint) -> bool {
        if self.resolved { return self.pref.is_some(); }
        let series_id = match hint {
            ChoiceHint::Unknown => return false,
            ChoiceHint::Item => None,
            ChoiceHint::Series(series) => Some(series),
        };
        let (kind, key) = self.bucket_for(&series_id);
        self.resolved = true;
        self.confirmed = false;
        self.kind = Some(kind);
        self.series_id = series_id;
        self.key = Some(key.clone());
        let pref = load_pref(&self.profile, &key).filter(Pref::has_any);
        self.pref = pref;
        let speed_locked = self.speed_applied;
        self.sync_applied(speed_locked);
        self.pref.is_some()
    }

    /// The item's metadata arrived: settle which bucket this playback remembers into (the
    /// series for an episode, the item for a movie) and load what was saved. If a provisional
    /// hint disagrees, switch to the metadata's bucket from now on, carrying only the choices
    /// made during this playback. Returns true when a remembered pref exists.
    pub fn resolve(&mut self, series_id: Option<String>) -> bool {
        let (kind, key) = self.bucket_for(&series_id);
        if self.resolved {
            let same = self.kind.as_deref() == Some(kind.as_str())
                && self.series_id == series_id;
            if same {
                if !self.confirmed {
                    self.confirmed = true;
                    if self.has_pending() {
                        let mut pref = self.pref.clone();
                        self.take_pending(&mut pref);
                        if let Some(p) = &mut pref { self.stamp(p); }
                        self.commit(&key, pref, true);
                    }
                }
                return self.pref.is_some();
            }
            // The hint was wrong: never keep (or write) its bucket's preferences. Carry only
            // this playback's own choices onto the authoritative bucket and persist those there.
            self.resolved = true;
            self.confirmed = true;
            self.kind = Some(kind);
            self.series_id = series_id;
            self.key = Some(key.clone());
            let mut pref = load_pref(&self.profile, &key).filter(Pref::has_any);
            let changed = self.take_pending(&mut pref);
            if changed {
                if let Some(p) = &mut pref { self.stamp(p); }
            }
            self.commit(&key, pref, changed);
            self.sync_applied(false);
            return self.pref.is_some();
        }
        self.resolved = true;
        self.confirmed = true;
        let speed_locked = self.speed_applied;
        self.kind = Some(kind);
        self.series_id = series_id;
        self.key = Some(key.clone());
        let mut pref = load_pref(&self.profile, &key).filter(Pref::has_any);
        // A choice made before metadata arrived is newer than anything saved from an earlier
        // episode: merge it on top and persist it as soon as the show is known.
        let changed = self.take_pending(&mut pref);
        if changed {
            if let Some(p) = &mut pref { self.stamp(p); }
        }
        self.commit(&key, pref, changed);
        self.sync_applied(speed_locked);
        self.pref.is_some()
    }

    pub fn pref_snapshot(&self) -> Option<&Pref> { self.pref.as_ref() }

    pub fn needs_audio(&self) -> bool {
        self.enabled && self.resolved && !self.audio_applied
            && self.pref.as_ref().is_some_and(|p| p.audio.is_some())
    }

    pub fn needs_subtitle(&self) -> bool {
        self.enabled && self.resolved && !self.subtitle_applied
            && self.pref.as_ref().is_some_and(|p| p.subtitle.is_some())
    }

    pub fn needs_tracks(&self) -> bool { self.needs_audio() || self.needs_subtitle() }

    pub fn needs_speed(&self) -> bool {
        self.enabled && self.resolved && !self.speed_applied
            && self.pref.as_ref().is_some_and(|p| p.speed.is_some())
    }

    /// The speed the decoder should start at: a choice made before metadata arrived, else a
    /// remembered one not yet applied.
    pub fn startup_speed(&self) -> Option<f64> {
        if !self.enabled { return None; }
        if let Some(v) = self.pending_speed { return Some(v); }
        if self.resolved && !self.speed_applied {
            return self.pref.as_ref().and_then(|p| p.speed);
        }
        None
    }

    pub fn mark_audio(&mut self) { self.audio_applied = true; }
    pub fn mark_subtitle(&mut self) { self.subtitle_applied = true; }
    pub fn mark_tracks(&mut self) { self.audio_applied = true; self.subtitle_applied = true; }
    pub fn mark_speed(&mut self) { self.speed_applied = true; }

    /// A restart (quality/track change) gets a fresh decoder: apply the remembered speed again,
    /// and the tracks when the decoder lost its selection (mpv).
    pub fn restarted(&mut self, tracks: bool) {
        self.speed_applied = false;
        if tracks {
            self.audio_applied = false;
            self.subtitle_applied = false;
        }
    }

    pub fn can_forget(&self) -> bool {
        self.enabled && self.resolved && self.confirmed
            && self.pref.as_ref().is_some_and(Pref::has_any)
    }

    /// "Forget settings for this show": removes the saved choices and stops applying them in
    /// this playback. Returns true when something was stored.
    pub fn forget(&mut self) -> bool {
        if !self.enabled || !self.resolved || !self.confirmed { return false; }
        let Some(key) = self.key.clone() else { return false };
        let existed = remove_pref(&self.profile, &key);
        if existed && std::env::var_os("SPLICE_DEBUG").is_some() {
            eprintln!("splice: forgot settings for {key}");
        }
        self.pref = None;
        self.pending_audio = None;
        self.pending_subtitle = None;
        self.pending_speed = None;
        self.pending_recap_auto = None;
        self.audio_applied = true;
        self.subtitle_applied = true;
        self.speed_applied = true;
        existed
    }

    fn mutate(&mut self, f: impl FnOnce(&mut Pref)) {
        if !self.enabled || !self.resolved { return; }
        let Some(key) = self.key.clone() else { return };
        let mut pref = self.pref.clone().unwrap_or_default();
        f(&mut pref);
        self.stamp(&mut pref);
        if !pref.has_any() { return; }
        self.pref = Some(pref.clone());
        if self.confirmed {
            store_pref(&self.profile, &key, pref.clone());
            if std::env::var_os("SPLICE_DEBUG").is_some() {
                eprintln!("splice: remember {key}: {}", summary(&pref));
            }
        }
    }

    /// Whether recaps/previews auto-skip for this show (the first time is automatic).
    pub fn auto_skip_recaps(&self) -> bool {
        self.pref.as_ref().and_then(|p| p.auto_skip_recaps).unwrap_or(true)
    }

    fn write_recap_auto(&mut self, auto: bool) {
        if !self.resolved {
            self.pending_recap_auto = Some(auto);
            return;
        }
        if !self.confirmed { self.pending_recap_auto = Some(auto); }
        // Independent of the per-show audio/subtitle "Remember choices" setting.
        let Some(key) = self.key.clone() else { return };
        let mut pref = self.pref.clone().unwrap_or_default();
        pref.auto_skip_recaps = Some(auto);
        self.stamp(&mut pref);
        if pref.has_any() {
            self.pref = Some(pref.clone());
            if self.confirmed {
                store_pref(&self.profile, &key, pref);
                if std::env::var_os("SPLICE_DEBUG").is_some() {
                    eprintln!("splice: remember {key}: auto-skip recaps = {auto}");
                }
            }
        }
    }

    /// Remembers "don't auto-skip recaps for this show"; the manual Skip button is offered
    /// thereafter. Independent of the per-show audio/subtitle "Remember choices" setting.
    pub fn record_recap_manual(&mut self) {
        self.write_recap_auto(false);
    }

    pub fn record_speed(&mut self, v: f64) {
        if !self.enabled { return; }
        let v = (v * 100.0).round() / 100.0;
        if !self.resolved { self.pending_speed = Some(v); return; }
        if !self.confirmed { self.pending_speed = Some(v); }
        self.mutate(|p| p.speed = Some(v));
        // If the decoder hasn't started yet, start it at this speed; if it is already running,
        // applying the same speed again on the next snapshot is harmless.
        self.speed_applied = false;
    }

    pub fn record_audio(&mut self, pref: AudioPref) {
        if !self.enabled || (pref.lang.is_none() && pref.title.is_none()) { return; }
        if !self.resolved { self.pending_audio = Some(pref); return; }
        if !self.confirmed { self.pending_audio = Some(pref.clone()); }
        self.mutate(|p| p.audio = Some(pref));
    }

    pub fn record_subtitle(&mut self, pref: SubPref) {
        if !self.enabled { return; }
        if !self.resolved { self.pending_subtitle = Some(pref); return; }
        if !self.confirmed { self.pending_subtitle = Some(pref.clone()); }
        self.mutate(|p| p.subtitle = Some(pref));
    }

    pub fn record_audio_track(&mut self, t: &Track) { self.record_audio(audio_pref_from_track(t)); }
    pub fn record_sub_track(&mut self, t: &Track) { self.record_subtitle(sub_pref_from_track(t)); }
    pub fn record_audio_stream(&mut self, s: &MediaStream) { self.record_audio(audio_pref_from_stream(s)); }
    pub fn record_sub_stream(&mut self, s: &MediaStream) { self.record_subtitle(sub_pref_from_stream(s)); }
}

// ── Tests ────────────────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    fn track(id: i64, kind: &str, lang: &str, title: &str) -> Track {
        Track {
            id, kind: kind.into(), title: Some(title.into()), lang: Some(lang.into()),
            codec: Some("srt".into()), selected: false, main_selection: None, external: false, channels: None,
            forced: false, hearing_impaired: false, ff_index: None,
        }
    }

    fn stream(index: i64, kind: &str, lang: &str, title: &str) -> MediaStream {
        MediaStream {
            index, kind: kind.into(), language: Some(lang.into()), title: Some(title.into()),
            codec: Some("srt".into()), text: true, is_external: false, delivery: None, forced: false, hearing_impaired: false,
            width: None, height: None, channels: None, profile: None, video_range: None, delivery_url: None, file_name: None,
            dv_profile: None, dv_level: None, hdr10_plus: false, color_transfer: None,
        }
    }

    #[test]
    fn audio_matches_language_across_iso_forms_and_ignores_index() {
        let tracks = vec![
            track(1, "audio", "spa", "Spanish"),
            track(2, "audio", "eng", "English"),
            track(3, "audio", "eng", "English Commentary"),
        ];
        let pref = audio_pref_from_track(&tracks[1]);
        assert_eq!(pref.lang.as_deref(), Some("en"));
        assert_eq!(pick_audio(&tracks, &pref), Some(2));
        // Reordered tracks on another episode still land on English.
        let reordered = vec![track(7, "audio", "en", "English"), track(8, "audio", "es", "Spanish")];
        assert_eq!(pick_audio(&reordered, &pref), Some(7));
    }

    #[test]
    fn subtitles_match_language_and_kind() {
        let tracks = vec![
            track(1, "sub", "eng", "English"),
            track(2, "sub", "eng", "English (Forced)"),
            track(3, "sub", "eng", "English SDH"),
            track(4, "sub", "spa", "Spanish"),
        ];
        let forced = sub_pref_from_track(&tracks[1]);
        assert!(matches!(forced, SubPref::Track { kind: SubKind::Forced, .. }));
        assert_eq!(pick_sub(&tracks, &forced), SubPick::Track(2));
        let sdh = sub_pref_from_track(&tracks[2]);
        assert!(matches!(sdh, SubPref::Track { kind: SubKind::Sdh, .. }));
        assert_eq!(pick_sub(&tracks, &sdh), SubPick::Track(3));
        let full = sub_pref_from_track(&tracks[0]);
        assert_eq!(pick_sub(&tracks, &full), SubPick::Track(1));
        assert_eq!(pick_sub(&tracks, &SubPref::Off), SubPick::Off);
        // Missing kind for a language falls back (Unmatched), not to another kind.
        let only_full = vec![track(1, "sub", "eng", "English")];
        assert_eq!(pick_sub(&only_full, &forced), SubPick::Unmatched);
    }

    #[test]
    fn streams_match_by_language_flags_and_title() {
        let streams = vec![
            stream(1, "Audio", "spa", "Spanish"),
            stream(2, "Audio", "eng", "English"),
            stream(3, "Subtitle", "eng", "English"),
            stream(4, "Subtitle", "eng", "English (Forced)"),
        ];
        let a = audio_pref_from_stream(&streams[1]);
        assert_eq!(pick_audio_stream(&streams, &a), Some(2));
        let f = sub_pref_from_stream(&streams[3]);
        assert_eq!(pick_sub_stream(&streams, &f), SubPick::Track(4));
        let off = SubPref::Off;
        assert_eq!(pick_sub_stream(&streams, &off), SubPick::Off);
    }

    #[test]
    fn pill_text_uses_show_title_and_choices() {
        let pref = Pref {
            audio: Some(AudioPref { lang: Some("en".into()), title: None }),
            subtitle: Some(SubPref::Off),
            speed: Some(1.25),
            ..Default::default()
        };
        assert_eq!(summary(&pref), "English · Subtitles off · 1.25×");
    }
}
