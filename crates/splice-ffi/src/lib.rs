//! UniFFI 0.33 facade over `splice-core` for the native Apple apps (iOS now, tvOS next).
//!
//! All calls are synchronous and block on HTTP/disk work exactly like the Rune editions; call
//! them off the main thread (Swift `Task.detached` / a serial queue). Big Jellyfin DTOs cross
//! the boundary as JSON strings (matching the serde models in `splice_core::api`/`player_api`),
//! while sessions, playback actions, skip segments and hints are typed records/enums.

use splice_core::api::{self, Library, Session};
use splice_core::filters::{self, FilterSet, LengthBucket, LibraryFilters, Quality, SeriesStatus, Sort, SortDir, SortKey, WatchedState};
use splice_core::labs::{Lab, Labs};
use splice_core::playback_session::{self, PlaybackAction, PlaybackEvent, PlaybackOptions, PlaybackSession, PlayerSnapshot, SkipPrompt, TickResult};
use splice_core::profiles::Profiles;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

uniffi::setup_scaffolding!();

/// All FFI errors surface as one Swift `throws` error with a user-presentable message.
#[derive(Debug, thiserror::Error, uniffi::Error)]
pub enum CoreError {
    #[error("{message}")]
    Message { message: String },
}

impl From<String> for CoreError {
    fn from(message: String) -> Self { CoreError::Message { message } }
}

fn json<T: serde::Serialize + ?Sized>(value: &T) -> Result<String, CoreError> {
    serde_json::to_string(value).map_err(|e| CoreError::from(e.to_string()))
}

fn session(json: &str) -> Result<Session, CoreError> {
    serde_json::from_str(json).map_err(|e| CoreError::from(format!("Invalid session: {e}")))
}

fn library(json: &str) -> Result<Library, CoreError> {
    serde_json::from_str(json).map_err(|e| CoreError::from(format!("Invalid library: {e}")))
}

// ── Typed values for auth/browse/playback ─────────────────────────────────────────────

#[derive(Clone, Debug, uniffi::Record)]
pub struct ServerInfo {
    pub url: String,
    pub name: String,
}

#[derive(Clone, Copy, Debug, uniffi::Enum)]
pub enum ReachFfi { Unknown, Checking, Online, Offline }

#[derive(Clone, Debug, uniffi::Record)]
pub struct LabInfo {
    pub id: String,
    pub title: String,
    pub description: String,
    pub available: bool,
    pub enabled: bool,
}

#[derive(Clone, Copy, Debug, uniffi::Enum)]
pub enum SubtitleSetupFfi { Ready, NoProvider, NoPermission, Unknown }

#[derive(Clone, Debug, uniffi::Record)]
pub struct HintsRecord {
    pub trickplay_missing: Option<bool>,
    pub skip_missing: Option<bool>,
    pub reporting_missing: Option<bool>,
    pub subtitle_setup: SubtitleSetupFfi,
}

#[derive(Clone, Debug, uniffi::Record)]
pub struct SkipSegmentRecord {
    pub kind: String,
    pub start: f64,
    pub end: f64,
}

#[derive(Clone, Debug, uniffi::Record)]
pub struct LibraryQueryRequest {
    pub genres: Vec<String>,
    pub decades: Vec<u32>,
    pub content_ratings: Vec<String>,
    pub min_score: Option<u32>,
    /// "short", "medium", "long"
    pub lengths: Vec<String>,
    /// "unwatched", "inprogress", "watched"
    pub watched: Option<String>,
    pub favorites: bool,
    /// "4k", "hd", "hdr"
    pub qualities: Vec<String>,
    pub studios: Vec<String>,
    /// "continuing", "ended"
    pub statuses: Vec<String>,
    /// "title", "date-added", "release-date", "rating", "runtime", "random"
    pub sort_key: String,
    /// "asc", "desc"
    pub sort_dir: String,
}

impl Default for LibraryQueryRequest {
    fn default() -> Self {
        LibraryQueryRequest {
            genres: Vec::new(), decades: Vec::new(), content_ratings: Vec::new(),
            min_score: None, lengths: Vec::new(), watched: None, favorites: false,
            qualities: Vec::new(), studios: Vec::new(), statuses: Vec::new(),
            sort_key: "title".into(), sort_dir: "asc".into(),
        }
    }
}

#[derive(Clone, Debug, uniffi::Record)]
pub struct PageResult {
    pub items_json: String,
    pub total: u64,
}

#[derive(Clone, Debug, uniffi::Record)]
pub struct PlaybackOptionsRecord {
    pub skip_enabled: bool,
    /// "off", "button" or "auto" (the Playback "Recaps & previews" setting).
    pub recap_mode: String,
    pub auto_intro: bool,
    pub next_on_credits: bool,
    pub up_next: bool,
    pub auto_play: bool,
    pub countdown_blocked: bool,
    pub remember_choices: bool,
    pub watch_stats: bool,
    pub max_bitrate: u64,
    pub max_height: Option<u32>,
    pub audio_index: Option<i64>,
    pub subtitle_index: Option<i64>,
    pub source_id: Option<String>,
}

impl PlaybackOptionsRecord {
    fn into_core(self) -> PlaybackOptions {
        PlaybackOptions {
            skip_enabled: self.skip_enabled,
            recap_mode: splice_core::skip_segments::RecapMode::from_id(&self.recap_mode).unwrap_or_default(),
            auto_intro: self.auto_intro,
            next_on_credits: self.next_on_credits,
            up_next: self.up_next,
            auto_play: self.auto_play,
            countdown_blocked: self.countdown_blocked,
            remember_choices: self.remember_choices,
            watch_stats: self.watch_stats,
            max_bitrate: self.max_bitrate,
            max_height: self.max_height,
            audio_index: self.audio_index,
            subtitle_index: self.subtitle_index,
            source_id: self.source_id,
            device_profile: api::default_device_profile(),
        }
    }
}

#[derive(Clone, Debug, uniffi::Record)]
pub struct PlayerSnapshotRecord {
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

impl PlayerSnapshotRecord {
    fn into_core(self) -> PlayerSnapshot {
        PlayerSnapshot {
            time: self.time, duration: self.duration, paused: self.paused, muted: self.muted,
            volume: self.volume, rate: self.rate, ready: self.ready, ended: self.ended,
            closed: self.closed, pip: self.pip, error: self.error,
        }
    }
}

#[derive(Clone, Debug, uniffi::Enum)]
pub enum PlaybackActionRecord {
    Seek { seconds: f64 },
    Play,
    Pause,
    SelectAudio { index: i64, language: Option<String>, title: Option<String> },
    SelectSubtitle { index: i64, language: Option<String>, title: Option<String> },
    DisableSubtitles,
    ClearEnded,
    Close,
}

#[derive(Clone, Debug, uniffi::Record)]
pub struct SkipPromptRecord {
    pub visible: bool,
    pub label: Option<String>,
    pub kind: Option<String>,
    pub countdown: Option<u32>,
    pub counting_down: bool,
    pub up_next_left: Option<f64>,
}

#[derive(Clone, Debug, uniffi::Record)]
pub struct ReadyInfoRecord {
    pub item_id: String,
    pub title: String,
    pub subtitle: String,
    pub url: String,
    pub media_source_id: String,
    pub play_session_id: String,
    pub transcode: bool,
    /// "DirectPlay", "DirectStream" or "Transcode"
    pub play_method: String,
    pub artwork: Option<Vec<u8>>,
    pub meta_json: String,
    pub queue_json: String,
    pub segments: Vec<SkipSegmentRecord>,
    pub playback_json: String,
}

#[derive(Clone, Debug, uniffi::Record)]
pub struct NextEpisodeRecord {
    pub item_id: String,
    pub title: String,
    pub subtitle: String,
    pub resume: f64,
}

#[derive(Clone, Debug, uniffi::Record)]
pub struct TickResultRecord {
    pub actions: Vec<PlaybackActionRecord>,
    pub ready: Option<ReadyInfoRecord>,
    pub failed: Option<String>,
    pub loading_next: Option<NextEpisodeRecord>,
    pub closed: bool,
    pub skip_prompt: SkipPromptRecord,
}

impl TickResultRecord {
    fn empty() -> Self {
        TickResultRecord {
            actions: Vec::new(), ready: None, failed: None, loading_next: None,
            closed: false,
            skip_prompt: SkipPromptRecord {
                visible: false, label: None, kind: None, countdown: None,
                counting_down: false, up_next_left: None,
            },
        }
    }
}

fn action_record(a: PlaybackAction) -> PlaybackActionRecord {
    match a {
        PlaybackAction::Seek(seconds) => PlaybackActionRecord::Seek { seconds },
        PlaybackAction::Play => PlaybackActionRecord::Play,
        PlaybackAction::Pause => PlaybackActionRecord::Pause,
        PlaybackAction::SelectAudio { index, language, title } =>
            PlaybackActionRecord::SelectAudio { index, language, title },
        PlaybackAction::SelectSubtitle { index, language, title } =>
            PlaybackActionRecord::SelectSubtitle { index, language, title },
        PlaybackAction::DisableSubtitles => PlaybackActionRecord::DisableSubtitles,
        PlaybackAction::ClearEnded => PlaybackActionRecord::ClearEnded,
        PlaybackAction::Close => PlaybackActionRecord::Close,
    }
}

fn skip_prompt_record(p: SkipPrompt) -> SkipPromptRecord {
    SkipPromptRecord {
        visible: p.visible, label: p.label, kind: p.kind, countdown: p.countdown,
        counting_down: p.counting_down, up_next_left: p.up_next_left,
    }
}

fn segment_record(s: splice_core::skip_segments::Segment) -> SkipSegmentRecord {
    SkipSegmentRecord {
        kind: match s.kind {
            splice_core::skip_segments::Kind::Intro => "intro",
            splice_core::skip_segments::Kind::Recap => "recap",
            splice_core::skip_segments::Kind::Outro => "outro",
            splice_core::skip_segments::Kind::Preview => "preview",
            splice_core::skip_segments::Kind::Commercial => "commercial",
            splice_core::skip_segments::Kind::Other => "other",
        }.into(),
        start: s.start, end: s.end,
    }
}

fn tick_record(t: TickResult) -> Result<TickResultRecord, CoreError> {
    let mut out = TickResultRecord::empty();
    out.actions = t.actions.into_iter().map(action_record).collect();
    out.skip_prompt = skip_prompt_record(t.skip_prompt);
    for event in t.events {
        match event {
            PlaybackEvent::Ready(info) => {
                out.ready = Some(ReadyInfoRecord {
                    item_id: info.item_id,
                    title: info.title,
                    subtitle: info.subtitle,
                    url: info.url,
                    media_source_id: info.media_source_id,
                    play_session_id: info.play_session_id,
                    transcode: info.transcode,
                    play_method: format!("{:?}", info.playback.play_method),
                    artwork: info.artwork,
                    meta_json: json(&info.meta)?,
                    queue_json: json(&info.queue)?,
                    segments: info.segments.into_iter().map(segment_record).collect(),
                    playback_json: json(&info.playback)?,
                });
            }
            PlaybackEvent::Failed(message) => out.failed = Some(message),
            PlaybackEvent::LoadingNext { item_id, title, subtitle, resume } => {
                out.loading_next = Some(NextEpisodeRecord { item_id, title, subtitle, resume });
            }
            PlaybackEvent::Closed => out.closed = true,
        }
    }
    Ok(out)
}

// ── App core: configuration, profiles, labs, server hints ─────────────────────────────

#[derive(uniffi::Object)]
pub struct Core {
    profiles: Mutex<Profiles>,
    labs: Mutex<Labs>,
    hints: Mutex<HashMap<String, splice_core::hints::CachedHints>>,
}

fn native_lab_available(lab: Lab) -> bool {
    // Native Swift apps implement skip segments, Up Next and watch stats; they have no
    // downloads, subtitle search provider UI or PiP lab (AVKit PiP is not a lab).
    matches!(lab, Lab::UpNext | Lab::WatchStats)
}

fn lab_info(labs: &Labs, lab: Lab) -> LabInfo {
    LabInfo {
        id: lab.id().into(), title: lab.title().into(), description: lab.description().into(),
        available: native_lab_available(lab),
        enabled: labs.is_on(lab) || splice_core::labs::forced_on(lab),
    }
}

fn labs_list(labs: &Labs) -> Vec<LabInfo> {
    Lab::ALL.iter().map(|l| lab_info(labs, *l)).collect()
}

fn hints_record(h: &splice_core::hints::CachedHints) -> HintsRecord {
    HintsRecord {
        trickplay_missing: h.trickplay.value,
        skip_missing: h.skip.value,
        reporting_missing: h.reporting.value,
        subtitle_setup: match h.subtitle.value.unwrap_or(splice_core::hints::SubtitleSetup::Unknown) {
            splice_core::hints::SubtitleSetup::Ready => SubtitleSetupFfi::Ready,
            splice_core::hints::SubtitleSetup::NoProvider => SubtitleSetupFfi::NoProvider,
            splice_core::hints::SubtitleSetup::NoPermission => SubtitleSetupFfi::NoPermission,
            splice_core::hints::SubtitleSetup::Unknown => SubtitleSetupFfi::Unknown,
        },
    }
}

#[uniffi::export]
impl Core {
    /// Injects the storage root (Application Support/Splice or an App Group container) and the
    /// product name, loads the saved profiles/labs/hints. Call once at launch.
    #[uniffi::constructor]
    pub fn new(storage_root: String, app_name: String) -> Arc<Self> {
        splice_core::paths::set_storage_root(storage_root);
        splice_core::config::set_app_name(app_name);
        Arc::new(Core {
            profiles: Mutex::new(Profiles::load()),
            labs: Mutex::new(Labs::load()),
            hints: Mutex::new(splice_core::hints::load_hints()),
        })
    }

    /// The saved `profiles.json` shape: `{ servers: [ { url, name, active, list: [Profile] } ], current }`.
    pub fn profiles_json(&self) -> String {
        let p = self.profiles.lock().unwrap_or_else(|e| e.into_inner()).clone();
        serde_json::to_string(&p).unwrap_or_else(|_| "{}".into())
    }

    pub fn active_session_json(&self) -> Option<String> {
        let p = self.profiles.lock().unwrap_or_else(|e| e.into_inner());
        p.active_session().and_then(|s| serde_json::to_string(&s).ok())
    }

    /// Checks the server URL, signs in with username/password, persists the profile as active on
    /// that server, and returns the Session JSON.
    pub fn sign_in(&self, server_url: String, username: String, password: String) -> Result<String, CoreError> {
        let (url, name) = api::check_server(&server_url)?;
        let mut s = api::sign_in(&url, &name, &username, &password)?;
        if let Ok((me_name, tag)) = api::me(&s) {
            s.user_name = me_name;
            if let Some(tag) = tag {
                let mut p = self.profiles.lock().unwrap_or_else(|e| e.into_inner());
                let entry = p.ensure(&url, &name);
                if let Some(prof) = entry.list.iter_mut().find(|x| x.user_id == s.user_id) {
                    prof.image_tag = Some(tag.clone());
                }
                p.save();
            }
        }
        {
            let mut p = self.profiles.lock().unwrap_or_else(|e| e.into_inner());
            let tag = p.current().and_then(|c| c.get(&s.user_id)).and_then(|x| x.image_tag.clone());
            let entry = p.ensure(&url, &name);
            entry.list.retain(|x| x.user_id != s.user_id);
            entry.list.push(splice_core::profiles::Profile {
                user_id: s.user_id.clone(),
                name: s.user_name.clone(),
                image_tag: tag,
                token: s.token.clone().unwrap_or_default(),
                device_id: s.device_id.clone(),
            });
            entry.active = Some(s.user_id.clone());
            p.save();
        }
        json(&s)
    }

    /// Makes a saved profile the active one (on its server) and returns its Session JSON.
    pub fn activate(&self, server_url: String, user_id: String) -> Result<String, CoreError> {
        let mut p = self.profiles.lock().unwrap_or_else(|e| e.into_inner());
        let Some(server) = p.servers.iter_mut().find(|s| s.url == server_url) else {
            return Err(CoreError::Message { message: "Unknown server.".into() });
        };
        let Some(session) = server.session(&user_id) else {
            return Err(CoreError::Message { message: "Unknown profile.".into() });
        };
        server.active = Some(user_id);
        p.current = Some(server_url);
        p.save();
        json(&session)
    }

    /// Revokes the profile's token in the background and removes it locally.
    pub fn sign_out(&self, server_url: String, user_id: String) -> bool {
        let mut p = self.profiles.lock().unwrap_or_else(|e| e.into_inner());
        let revoke = p.servers.iter().find(|s| s.url == server_url).and_then(|s| s.session(&user_id));
        let mut removed = false;
        if let Some(server) = p.servers.iter_mut().find(|s| s.url == server_url) {
            let before = server.list.len();
            server.list.retain(|x| x.user_id != user_id);
            if server.active.as_deref() == Some(user_id.as_str()) { server.active = None; }
            removed = server.list.len() != before;
        }
        if removed { p.save(); }
        drop(p);
        if let Some(session) = revoke {
            let _ = splice_core::task::spawn("ffi-sign-out", move || api::sign_out(&session));
        }
        removed
    }

    pub fn remove_server(&self, server_url: String) -> bool {
        let mut p = self.profiles.lock().unwrap_or_else(|e| e.into_inner());
        let changed = p.remove(&server_url);
        if changed {
            if p.current.is_none() {
                p.current = p.servers.first().map(|s| s.url.clone());
            }
            p.save();
        }
        changed
    }

    pub fn rename_server(&self, server_url: String, name: String) -> Option<String> {
        let mut p = self.profiles.lock().unwrap_or_else(|e| e.into_inner());
        let out = p.rename(&server_url, &name);
        if out.is_some() { p.save(); }
        out
    }

    pub fn set_server_url(&self, old_url: String, new_url: String) -> bool {
        let mut p = self.profiles.lock().unwrap_or_else(|e| e.into_inner());
        let changed = p.set_url(&old_url, &new_url);
        if changed { p.save(); }
        changed
    }

    /// The labs the native app can offer, with persisted state.
    pub fn labs_list(&self) -> Vec<LabInfo> {
        let labs = self.labs.lock().unwrap_or_else(|e| e.into_inner());
        labs_list(&labs)
    }

    pub fn labs_set(&self, id: String, on: bool) -> Result<Vec<LabInfo>, CoreError> {
        let Some(lab) = Lab::ALL.into_iter().find(|l| l.id() == id) else {
            return Err(CoreError::from(format!("Unknown lab: {id}")));
        };
        let mut labs = self.labs.lock().unwrap_or_else(|e| e.into_inner());
        labs.set(lab, on && native_lab_available(lab));
        Ok(labs_list(&labs))
    }

    /// Last cached server hints for this server+user, without touching the network.
    pub fn cached_hints(&self, session_json: String) -> Option<HintsRecord> {
        let s = session(&session_json).ok()?;
        let key = splice_core::hints::hint_key(&s);
        let map = self.hints.lock().unwrap_or_else(|e| e.into_inner());
        map.get(&key).map(hints_record)
    }

    /// Detects trickplay/media-segment/Playback-Reporting/subtitle-provider support on the
    /// server (blocking HTTP), caches it per server+user, and returns the new hints. `None`
    /// detection results keep the previous cached value, matching the Rune settings cache.
    pub fn refresh_hints(&self, session_json: String) -> Result<HintsRecord, CoreError> {
        let s = session(&session_json)?;
        let key = splice_core::hints::hint_key(&s);
        let previous = {
            let map = self.hints.lock().unwrap_or_else(|e| e.into_inner());
            map.get(&key).copied()
        };
        let trickplay = api::get(&s, "/Library/VirtualFolders").ok()
            .and_then(|v| splice_core::trickplay::parse_library_trickplay(&v))
            .map(|on| !on);
        let skip = splice_core::skip_segments::detect_server_missing(&s);
        let reporting = splice_core::watch_stats::detect_server_missing(&s);
        let subtitle = Some(splice_core::hints::detect_subtitle_server(&s));
        let prev = previous.unwrap_or_default();
        let now = splice_core::watch_stats::now_unix();
        let fresh = splice_core::hints::CachedHints {
            trickplay: splice_core::hints::Hint { value: trickplay.or(prev.trickplay.value), at: now },
            skip: splice_core::hints::Hint { value: skip.or(prev.skip.value), at: now },
            reporting: splice_core::hints::Hint { value: reporting.or(prev.reporting.value), at: now },
            subtitle: splice_core::hints::Hint { value: subtitle.or(prev.subtitle.value), at: now },
        };
        {
            let mut map = self.hints.lock().unwrap_or_else(|e| e.into_inner());
            map.insert(key, fresh);
            splice_core::hints::save_hints(&map);
        }
        Ok(hints_record(&fresh))
    }

    /// Watch stats for a range ("week" | "month" | "year") as JSON, using local sessions and
    /// Jellyfin history / Playback Reporting exactly like the Watch stats page.
    pub fn watch_stats_json(&self, session_json: String, range: String, offline: bool, plugin_missing: Option<bool>) -> Result<String, CoreError> {
        let s = session(&session_json)?;
        let range = match range.as_str() {
            "month" => splice_core::watch_stats::Range::Month,
            "year" => splice_core::watch_stats::Range::Year,
            _ => splice_core::watch_stats::Range::Week,
        };
        let raw = splice_core::watch_stats::fetch_data(&s, offline, plugin_missing)?;
        let now = splice_core::watch_stats::now_unix();
        let st = splice_core::watch_stats::compute(&raw, range, now);
        let source_note = st.source.note(&raw, st.local_count, Some(&s));
        let shows: Vec<serde_json::Value> = st.shows.iter().map(|x| serde_json::json!({
            "title": x.title, "poster": x.poster, "poster_hash": x.poster_hash,
            "seconds": x.seconds, "episodes": x.episodes,
        })).collect();
        let genres: Vec<serde_json::Value> = st.genres.iter().map(|g| serde_json::json!({
            "name": g.name, "seconds": g.seconds, "ratio": g.ratio,
        })).collect();
        let binge = st.binge.as_ref().map(|b| serde_json::json!({
            "title": b.title, "poster": b.poster, "poster_hash": b.poster_hash,
            "count": b.count, "day_label": b.day_label,
        }));
        let buckets: Vec<serde_json::Value> = st.buckets.iter().map(|b| serde_json::json!({
            "label": b.label, "seconds": b.secs,
        })).collect();
        Ok(serde_json::json!({
            "watched_seconds": st.watched,
            "episodes": st.episodes,
            "movies": st.movies,
            "shows": shows,
            "genres": genres,
            "binge": binge,
            "buckets": buckets,
            "source": source_note,
            "local_count": st.local_count,
        }).to_string())
    }
}

// ── Auth & browse functions ──────────────────────────────────────────────────────────

#[uniffi::export]
pub fn check_server(url: String) -> Result<ServerInfo, CoreError> {
    let (url, name) = api::check_server(&url)?;
    Ok(ServerInfo { url, name })
}

#[uniffi::export]
pub fn sign_in(server_url: String, username: String, password: String) -> Result<String, CoreError> {
    let (url, name) = api::check_server(&server_url)?;
    let s = api::sign_in(&url, &name, &username, &password)?;
    json(&s)
}

#[uniffi::export]
pub fn sign_out(session_json: String) -> Result<(), CoreError> {
    let s = session(&session_json)?;
    api::sign_out(&s);
    Ok(())
}

#[uniffi::export]
pub fn me(session_json: String) -> Result<String, CoreError> {
    let s = session(&session_json)?;
    let (name, tag) = api::me(&s)?;
    Ok(serde_json::json!({ "name": name, "image_tag": tag }).to_string())
}

#[uniffi::export]
pub fn probe_server(url: String) -> ReachFfi {
    match splice_core::servers::probe(&url) {
        splice_core::servers::Reach::Unknown => ReachFfi::Unknown,
        splice_core::servers::Reach::Checking => ReachFfi::Checking,
        splice_core::servers::Reach::Online => ReachFfi::Online,
        splice_core::servers::Reach::Offline => ReachFfi::Offline,
    }
}

/// Home rows as JSON: `{ "rows": [ { "title": "Continue Watching", "items": [Item] } ] }`.
#[uniffi::export]
pub fn home(session_json: String) -> Result<String, CoreError> {
    let s = session(&session_json)?;
    let rows = api::home(&s)?;
    let rows: Vec<serde_json::Value> = rows.into_iter()
        .map(|(title, items)| serde_json::json!({ "title": title, "items": items }))
        .collect();
    Ok(serde_json::json!({ "rows": rows }).to_string())
}

#[uniffi::export]
pub fn libraries(session_json: String) -> Result<String, CoreError> {
    let s = session(&session_json)?;
    json(&api::libraries(&s)?)
}

#[uniffi::export]
pub fn search(session_json: String, term: String) -> Result<String, CoreError> {
    let s = session(&session_json)?;
    json(&api::search(&s, &term)?)
}

/// Movies, series and episodes matching `term` as JSON (`[Item]`); the native Search tab.
#[uniffi::export]
pub fn search_media(session_json: String, term: String) -> Result<String, CoreError> {
    let s = session(&session_json)?;
    json(&api::search_media(&s, &term)?)
}

#[uniffi::export]
pub fn item_info(session_json: String, item_id: String) -> Result<String, CoreError> {
    let s = session(&session_json)?;
    json(&api::info(&s, &item_id)?)
}

#[uniffi::export]
pub fn seasons(session_json: String, series_id: String) -> Result<String, CoreError> {
    let s = session(&session_json)?;
    json(&api::seasons(&s, &series_id)?)
}

#[uniffi::export]
pub fn episodes(session_json: String, series_id: String, season_id: String) -> Result<String, CoreError> {
    let s = session(&session_json)?;
    json(&api::episodes(&s, &series_id, &season_id)?)
}

#[uniffi::export]
pub fn similar(session_json: String, item_id: String) -> Result<String, CoreError> {
    let s = session(&session_json)?;
    json(&api::similar(&s, &item_id)?)
}

/// Item metadata for the player/detail extras (favourite, series id, chapters, trickplay) as
/// JSON matching `splice_core::player_api::Meta`.
#[uniffi::export]
pub fn item_meta(session_json: String, item_id: String) -> Result<String, CoreError> {
    let s = session(&session_json)?;
    json(&splice_core::player_api::meta_with(&s, &item_id, true)?)
}

#[uniffi::export]
pub fn set_favorite(session_json: String, item_id: String, favorite: bool) -> Result<(), CoreError> {
    let s = session(&session_json)?;
    splice_core::player_api::set_favorite(&s, &item_id, favorite)?;
    Ok(())
}

/// One default-order page (Title ascending) as a `PageResult` (`items_json` is a JSON array).
#[uniffi::export]
pub fn library_page(session_json: String, library_json: String, start: u64, limit: u64) -> Result<PageResult, CoreError> {
    let s = session(&session_json)?;
    let lib = library(&library_json)?;
    let limit = if limit == 0 { 100 } else { limit as usize };
    let (items, total) = api::library_page(&s, &lib, start as usize, limit)?;
    Ok(PageResult { items_json: json(&items)?, total: total as u64 })
}

/// The filter option lists for a library as JSON: `{ "facets": LibraryFacets, "studios": [...] }`.
#[uniffi::export]
pub fn library_filter_options(session_json: String, library_json: String) -> Result<String, CoreError> {
    let s = session(&session_json)?;
    let lib = library(&library_json)?;
    let facets = api::library_facets(&s, &lib)?;
    let studios = api::library_index(&s, &lib).map(|ix| filters::build_studio_list(&ix)).unwrap_or_default();
    Ok(serde_json::json!({ "facets": facets, "studios": studios }).to_string())
}

fn filters_from_request(q: LibraryQueryRequest) -> Result<LibraryFilters, CoreError> {
    let mut f = FilterSet::default();
    f.genres = q.genres.into_iter().collect();
    f.decades = q.decades.into_iter().collect();
    f.content_ratings = q.content_ratings.into_iter().collect();
    f.min_score = q.min_score.map(|v| v.min(9) as u8);
    f.lengths = q.lengths.iter().filter_map(|id| LengthBucket::ALL.into_iter().find(|b| b.id() == id)).collect();
    f.watched = q.watched.as_deref().and_then(|id| WatchedState::ALL.into_iter().find(|w| w.id() == id));
    f.favorites = q.favorites;
    f.qualities = q.qualities.iter().filter_map(|id| Quality::ALL.into_iter().find(|x| x.id() == id)).collect();
    f.studios = q.studios.into_iter().collect();
    f.statuses = q.statuses.iter().filter_map(|id| SeriesStatus::ALL.into_iter().find(|s| s.id() == id)).collect();
    let key = SortKey::from_id(&q.sort_key).unwrap_or_default();
    let dir = SortDir::from_id(&q.sort_dir).unwrap_or_default();
    Ok(LibraryFilters { filter: f, sort: Sort { key, dir } })
}

/// Filtered, sorted, paged library query. Returns items JSON and the full matching total.
#[uniffi::export]
pub fn library_query(session_json: String, library_json: String, query: LibraryQueryRequest, start: u64, limit: u64) -> Result<PageResult, CoreError> {
    let s = session(&session_json)?;
    let lib = library(&library_json)?;
    let lf = filters_from_request(query)?;
    let plan = filters::plan_for(&lf.filter, lf.sort);
    let start = start as usize;
    let limit = if limit == 0 { 100 } else { limit as usize };
    if !plan.full_fetch {
        let (items, total) = api::library_items(&s, &lib, &plan.params, start, limit)?;
        return Ok(PageResult { items_json: json(&items)?, total: total as u64 });
    }
    let index = if plan.client.is_empty() { None } else { Some(Arc::new(api::library_index(&s, &lib)?)) };
    let key = filters::query_key(&lib.id, &lf);
    let loaded = filters::run_plan(&s, &lib, &lf, &key, limit, index)?;
    let total = loaded.items.len();
    let page = if start >= total { Vec::new() } else {
        loaded.items[start..(start + limit).min(total)].to_vec()
    };
    Ok(PageResult { items_json: json(&page)?, total: total as u64 })
}

/// Builds a Jellyfin item image URL. `kind` is "Primary" (poster/still), "Backdrop" or "Logo".
#[uniffi::export]
pub fn item_image_url(session_json: String, kind: String, image_id: String, tag: String, width: u32, height: u32, quality: u32) -> Result<String, CoreError> {
    let s = session(&session_json)?;
    Ok(api::image_url(&s, &kind, &(image_id, tag), width, height, quality))
}

/// Fetches image bytes through the core disk cache + HTTP layer (blocking; call off main).
#[uniffi::export]
pub fn image_fetch(url: String) -> Result<Vec<u8>, CoreError> {
    Ok(splice_core::images::fetch_image(&url)?)
}

#[uniffi::export]
pub fn image_cached(url: String) -> Option<Vec<u8>> {
    splice_core::images::cached_image(&url)
}

/// Decodes a Jellyfin BlurHash placeholder to RGBA8888 bytes (`width * height * 4`).
#[uniffi::export]
pub fn blurhash_decode(hash: String, width: u32, height: u32) -> Result<Vec<u8>, CoreError> {
    Ok(splice_core::images::decode_blurhash(&hash, width, height)?)
}

#[uniffi::export]
pub fn trim_image_cache() {
    splice_core::images::trim_cache();
}

/// The item's media segments (Jellyfin 10.10+ or Intro Skipper plugin) for preloading/UI.
#[uniffi::export]
pub fn fetch_skip_segments(session_json: String, item_id: String, duration: f64) -> Result<Vec<SkipSegmentRecord>, CoreError> {
    let s = session(&session_json)?;
    Ok(splice_core::skip_segments::fetch(&s, &item_id, duration).into_iter().map(segment_record).collect())
}

/// The saved playback defaults (`player.json` flags + remembered choices + Watch stats lab).
#[uniffi::export]
pub fn default_playback_options() -> PlaybackOptionsRecord {
    #[derive(serde::Deserialize, Default)]
    #[serde(default)]
    struct Saved {
        auto_skip_intro: Option<bool>,
        recap_mode: Option<String>,
        play_next_on_credits: Option<bool>,
        remember_choices: Option<bool>,
    }
    let saved: Saved = splice_core::store::read("player.json")
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default();
    let labs = Labs::load();
    let recap_mode = saved.recap_mode.as_deref()
        .and_then(splice_core::skip_segments::RecapMode::from_id)
        .unwrap_or_else(|| if splice_core::labs::legacy_on("skip-recaps-previews") {
            splice_core::skip_segments::RecapMode::Auto
        } else {
            splice_core::skip_segments::RecapMode::Button
        });
    PlaybackOptionsRecord {
        skip_enabled: true,
        recap_mode: recap_mode.id().into(),
        auto_intro: saved.auto_skip_intro.unwrap_or(false),
        next_on_credits: saved.play_next_on_credits.unwrap_or(true),
        up_next: labs.is_on(Lab::UpNext) || splice_core::labs::forced_on(Lab::UpNext),
        auto_play: true,
        countdown_blocked: false,
        remember_choices: saved.remember_choices.unwrap_or_else(splice_core::series_prefs::remembered_choices_from_disk),
        watch_stats: labs.is_on(Lab::WatchStats) || splice_core::labs::forced_on(Lab::WatchStats),
        max_bitrate: 0,
        max_height: None,
        audio_index: None,
        subtitle_index: None,
        source_id: None,
    }
}

// ── Playback session ─────────────────────────────────────────────────────────────────

#[derive(uniffi::Object)]
pub struct PlaybackHandle {
    inner: Mutex<PlaybackSession>,
}

/// Starts a playback session for `item_id` from `resume` seconds. Returns immediately; poll
/// [`PlaybackHandle::tick`] (every 0.5 s) to receive the `Ready` info/URL and actions.
#[uniffi::export]
pub fn playback_start(
    session_json: String,
    item_id: String,
    title: String,
    subtitle: String,
    resume: f64,
    options: PlaybackOptionsRecord,
) -> Result<Arc<PlaybackHandle>, CoreError> {
    let s = session(&session_json)?;
    let core = playback_session::PlaybackSession::start(
        s, item_id, title, subtitle, resume, options.into_core(),
    );
    Ok(Arc::new(PlaybackHandle { inner: Mutex::new(core) }))
}

#[uniffi::export]
impl PlaybackHandle {
    /// Feed the current AVPlayer snapshot (or `None` to just poll preparation/events) and get
    /// back player actions, events and the skip prompt state.
    pub fn tick(&self, snapshot: Option<PlayerSnapshotRecord>) -> Result<TickResultRecord, CoreError> {
        let mut p = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let result = p.tick(snapshot.map(PlayerSnapshotRecord::into_core), splice_core::time::Instant::now());
        tick_record(result)
    }

    pub fn skip_prompt(&self, chrome_visible: bool) -> SkipPromptRecord {
        let p = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        skip_prompt_record(p.skip_prompt_with(splice_core::time::Instant::now(), chrome_visible))
    }

    /// The user pressed Skip: returns the seek target (seconds) and dismisses that segment.
    pub fn skip_prompt_action(&self, time: f64, duration: f64) -> Option<f64> {
        let mut p = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        p.skip_prompt_action(time, duration)
    }

    pub fn dismiss_credits(&self) {
        self.inner.lock().unwrap_or_else(|e| e.into_inner()).dismiss_credits();
    }

    pub fn keep_watching(&self) {
        self.inner.lock().unwrap_or_else(|e| e.into_inner()).keep_watching();
    }

    pub fn cancel_recap_auto(&self) -> bool {
        let mut p = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        p.cancel_recap_auto(splice_core::time::Instant::now())
    }

    /// Leaves the player: sends the Stopped report / stops the HLS job in the background and
    /// returns the closing actions/events.
    pub fn stop(&self, snapshot: Option<PlayerSnapshotRecord>) -> Result<TickResultRecord, CoreError> {
        let mut p = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let result = p.stop(snapshot.map(PlayerSnapshotRecord::into_core));
        tick_record(result)
    }

    pub fn item_id(&self) -> String {
        self.inner.lock().unwrap_or_else(|e| e.into_inner()).item_id().to_string()
    }

    pub fn title(&self) -> String {
        self.inner.lock().unwrap_or_else(|e| e.into_inner()).title().to_string()
    }

    pub fn subtitle(&self) -> String {
        self.inner.lock().unwrap_or_else(|e| e.into_inner()).subtitle().to_string()
    }

    pub fn is_ready(&self) -> bool {
        self.inner.lock().unwrap_or_else(|e| e.into_inner()).is_ready()
    }

    pub fn is_finished(&self) -> bool {
        self.inner.lock().unwrap_or_else(|e| e.into_inner()).is_finished()
    }

    pub fn queue_json(&self) -> Result<String, CoreError> {
        let p = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        json(p.queue())
    }

    pub fn next_episode_json(&self) -> Result<Option<String>, CoreError> {
        let p = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        Ok(match p.next_episode() {
            Some(ep) => Some(json(ep)?),
            None => None,
        })
    }

    pub fn meta_json(&self) -> Result<Option<String>, CoreError> {
        let p = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        Ok(match p.meta() {
            Some(m) => Some(json(m)?),
            None => None,
        })
    }

    pub fn playback_json(&self) -> Result<Option<String>, CoreError> {
        let p = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        Ok(match p.playback() {
            Some(pb) => Some(json(pb)?),
            None => None,
        })
    }
}
