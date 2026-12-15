//! Subtitle search (Labs): search Jellyfin's remote subtitle providers from the player's
//! Subtitles submenu and add a picked subtitle to the running playback.
//!
//! Jellyfin's remote subtitle routes need a subtitle provider plugin (Open Subtitles is the
//! official one) with an OpenSubtitles.com account configured, and the user's
//! `EnableSubtitleManagement` permission. Detection is cheap: `/Users/Me` for the policy and,
//! for admins, `/Plugins` for a subtitle provider. Nothing here runs unless the Subtitle search
//! lab is on.

use crate::api::{self, MediaStream, Playback, Session};
use crate::labs::{self, Lab};
use crate::view::Ui;
use crate::State;
use serde_json::Value;

pub const INSTALL_URL: &str = "https://jellyfin.org/docs/general/server/plugins/open-subtitles/";
pub const INSTALL_LABEL: &str = "Install guide";
pub const NO_PROVIDER_HINT: &str = "No subtitle provider was detected on your Jellyfin server. Install Open Subtitles from Dashboard › Plugins › Catalog, add your OpenSubtitles.com account in its settings, and enable it for your library. Install guide";
pub const NO_PERMISSION_HINT: &str = "Your Jellyfin account can't manage subtitles. Ask a server admin to enable subtitle management for your account.";

/// The official Open Subtitles plugin's id, matched in `/Plugins` alongside its name.
const OPEN_SUBTITLES_ID: &str = "4b9ed42f-5185-48b5-9803-6ff2989014c4";
const LANG_KEY: &str = "subtitle_language";
const RETRIES: usize = 8;
const RETRY_DELAY: std::time::Duration = std::time::Duration::from_millis(400);

/// A subtitle search language: Spice's short key, Jellyfin's ISO 639-2/B code and its name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Language {
    pub key: &'static str,
    pub code: &'static str,
    pub name: &'static str,
}

pub const LANGUAGES: &[Language] = &[
    Language { key: "ar", code: "ara", name: "Arabic" },
    Language { key: "eu", code: "eus", name: "Basque" },
    Language { key: "bn", code: "ben", name: "Bengali" },
    Language { key: "bg", code: "bul", name: "Bulgarian" },
    Language { key: "ca", code: "cat", name: "Catalan" },
    Language { key: "zh", code: "zho", name: "Chinese" },
    Language { key: "hr", code: "hrv", name: "Croatian" },
    Language { key: "cs", code: "ces", name: "Czech" },
    Language { key: "da", code: "dan", name: "Danish" },
    Language { key: "nl", code: "nld", name: "Dutch" },
    Language { key: "en", code: "eng", name: "English" },
    Language { key: "et", code: "est", name: "Estonian" },
    Language { key: "fi", code: "fin", name: "Finnish" },
    Language { key: "fr", code: "fre", name: "French" },
    Language { key: "gl", code: "glg", name: "Galician" },
    Language { key: "de", code: "ger", name: "German" },
    Language { key: "el", code: "ell", name: "Greek" },
    Language { key: "he", code: "heb", name: "Hebrew" },
    Language { key: "hi", code: "hin", name: "Hindi" },
    Language { key: "hu", code: "hun", name: "Hungarian" },
    Language { key: "is", code: "isl", name: "Icelandic" },
    Language { key: "id", code: "ind", name: "Indonesian" },
    Language { key: "it", code: "ita", name: "Italian" },
    Language { key: "ja", code: "jpn", name: "Japanese" },
    Language { key: "ko", code: "kor", name: "Korean" },
    Language { key: "lv", code: "lav", name: "Latvian" },
    Language { key: "lt", code: "lit", name: "Lithuanian" },
    Language { key: "ms", code: "msa", name: "Malay" },
    Language { key: "ml", code: "mal", name: "Malayalam" },
    Language { key: "no", code: "nor", name: "Norwegian" },
    Language { key: "fa", code: "fas", name: "Persian" },
    Language { key: "pl", code: "pol", name: "Polish" },
    Language { key: "pt", code: "por", name: "Portuguese" },
    Language { key: "ro", code: "ron", name: "Romanian" },
    Language { key: "ru", code: "rus", name: "Russian" },
    Language { key: "sr", code: "srp", name: "Serbian" },
    Language { key: "sk", code: "slo", name: "Slovak" },
    Language { key: "sl", code: "slv", name: "Slovenian" },
    Language { key: "es", code: "spa", name: "Spanish" },
    Language { key: "sv", code: "swe", name: "Swedish" },
    Language { key: "tl", code: "tgl", name: "Tagalog" },
    Language { key: "ta", code: "tam", name: "Tamil" },
    Language { key: "te", code: "tel", name: "Telugu" },
    Language { key: "th", code: "tha", name: "Thai" },
    Language { key: "tr", code: "tur", name: "Turkish" },
    Language { key: "uk", code: "ukr", name: "Ukrainian" },
    Language { key: "ur", code: "urd", name: "Urdu" },
    Language { key: "vi", code: "vie", name: "Vietnamese" },
];

pub fn english() -> Language {
    LANGUAGES.iter().copied().find(|l| l.key == "en").unwrap_or(LANGUAGES[0])
}

pub fn language_for(raw: &str) -> Language {
    let key = crate::series_prefs::lang_key(raw);
    LANGUAGES.iter().copied().find(|l| l.key == key).unwrap_or_else(english)
}

/// What `/Users/Me` and `/Plugins` say about subtitle search on this server.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ServerSetup {
    Ready,
    NoProvider,
    NoPermission,
    Unknown,
}

impl ServerSetup {
    pub fn warns(self) -> bool { matches!(self, ServerSetup::NoProvider | ServerSetup::NoPermission) }
}

#[derive(Clone, Debug, PartialEq)]
pub struct RemoteSubtitle {
    pub id: String,
    pub name: String,
    pub provider: String,
    pub format: String,
    pub downloads: Option<u32>,
    pub rating: Option<f64>,
    pub perfect: bool,
    pub hearing_impaired: bool,
    pub forced: bool,
}

#[derive(Clone, Debug, PartialEq)]
enum Failure {
    ProviderNotConfigured,
    PermissionDenied,
    NotFound,
    Failed(String),
}

#[derive(Clone, Debug, PartialEq)]
pub enum Status {
    Loading,
    Ready,
    NoResults,
    NoProvider,
    PermissionDenied,
    Failed(String),
}

#[derive(Clone, Debug)]
pub struct Panel {
    pub open: bool,
    pub anchor: String,
    item_id: String,
    pub language: Language,
    pub languages_open: bool,
    pub lit: Option<usize>,
    pub results: Vec<RemoteSubtitle>,
    pub status: Status,
    pub perfect_only: bool,
    pub downloading: Option<String>,
    pub download_error: Option<String>,
    generation: u64,
}

impl Default for Panel {
    fn default() -> Self {
        Panel {
            open: false,
            anchor: String::new(),
            item_id: String::new(),
            language: english(),
            languages_open: false,
            lit: Some(0),
            results: Vec::new(),
            status: Status::Loading,
            perfect_only: false,
            downloading: None,
            download_error: None,
            generation: 0,
        }
    }
}

// ── HTTP and Jellyfin routes ─────────────────────────────────────────────────────────

enum HttpError {
    Status(u16),
    Message(String),
}

fn classify(e: crate::http::Error) -> HttpError {
    if let crate::http::Error::Status(code) = &e {
        return HttpError::Status(*code);
    }
    HttpError::Message(api::describe(e))
}

fn get_json(session: &Session, path: &str) -> Result<Value, HttpError> {
    let url = format!("{}{path}", session.server);
    let resp = crate::http::get(&url)
        .set("Authorization", &api::auth(&session.device_id, session.token.as_deref()))
        .call().map_err(classify)?;
    resp.into_json::<Value>().map_err(HttpError::Message)
}

fn enc(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(b as char),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

fn plugin_is_subtitle_provider(p: &Value) -> bool {
    let id = p.get("Id").and_then(Value::as_str).unwrap_or_default();
    if id.eq_ignore_ascii_case(OPEN_SUBTITLES_ID) { return true; }
    let text = format!("{} {}",
        p.get("Name").and_then(Value::as_str).unwrap_or_default(),
        p.get("Description").and_then(Value::as_str).unwrap_or_default(),
    ).to_ascii_lowercase();
    ["subtitle", "opensub", "open subtitles", "subscene", "subf2m", "addic7ed",
     "podnapisi", "shooter", "subsource", "assrt", "jimaku", "bazarr", "subtitlecat"]
        .iter().any(|k| text.contains(k))
}

fn plugins_have_subtitle_provider(v: &Value) -> Option<bool> {
    let list = v.as_array()?;
    Some(list.iter().any(plugin_is_subtitle_provider))
}

/// Cheap server setup check: user policy first, then the installed plugin list for admins.
pub fn detect_server(session: &Session) -> ServerSetup {
    let Ok(me) = get_json(session, "/Users/Me") else { return ServerSetup::Unknown };
    let Some(policy) = me.get("Policy").filter(|p| p.is_object()) else { return ServerSetup::Unknown };
    let admin = policy.get("IsAdministrator").and_then(Value::as_bool).unwrap_or(false);
    let can_manage = policy.get("EnableSubtitleManagement").and_then(Value::as_bool).unwrap_or(false);
    if !can_manage { return ServerSetup::NoPermission; }
    if !admin { return ServerSetup::Unknown; }
    let Ok(plugins) = get_json(session, "/Plugins") else { return ServerSetup::Unknown };
    match plugins_have_subtitle_provider(&plugins) {
        Some(true) => ServerSetup::Ready,
        Some(false) => ServerSetup::NoProvider,
        None => ServerSetup::Unknown,
    }
}

/// Asks the server about subtitle search prerequisites for the Labs warning. Cached per server
/// and account; only called while the lab is on.
pub fn refresh_server_hint(s: &mut State) {
    if !labs::enabled(s, Lab::SubtitleSearch) {
        s.settings.subtitle_hint = None;
        return;
    }
    s.settings.subtitle_hint = None;
    let Some(session) = s.session.clone() else { return };
    let key = crate::settings::hint_key(&session);
    if let Some(c) = s.settings.hints.get(&key) && c.subtitle_checked {
        s.settings.subtitle_hint = c.subtitle_setup.filter(|x| x.warns());
        return;
    }
    let handle = s.handle.clone();
    let sync = s.sync;
    if handle.is_none() || sync {
        let setup = detect_server(&session);
        let entry = s.settings.hints.entry(key).or_default();
        entry.subtitle_checked = true;
        entry.subtitle_setup = Some(setup);
        s.settings.subtitle_hint = setup.warns().then_some(setup);
        return;
    }
    let generation = s.generation;
    crate::task::spawn("subtitle-search-check", move || {
        let setup = detect_server(&session);
        let Some(h) = handle else { return };
        let _ = h.update(move |s, tx| {
            if s.generation == generation {
                let entry = s.settings.hints.entry(key).or_default();
                entry.subtitle_checked = true;
                entry.subtitle_setup = Some(setup);
                tx.instant();
                s.settings.subtitle_hint = if labs::enabled(s, Lab::SubtitleSearch) && setup.warns() {
                    Some(setup)
                } else {
                    None
                };
            }
        });
    });
}

fn preferred_language(session: &Session) -> Option<String> {
    let me = get_json(session, "/Users/Me").ok()?;
    let pref = me.get("Configuration")?.get("SubtitleLanguagePreference")?.as_str()?.trim();
    (!pref.is_empty()).then(|| pref.to_string())
}

fn stored_language() -> Option<Language> {
    let bytes = crate::store::read(LANG_KEY)?;
    let raw = String::from_utf8_lossy(&bytes);
    let raw = raw.trim();
    if raw.is_empty() { return None; }
    LANGUAGES.iter().copied().find(|l| l.code.eq_ignore_ascii_case(raw) || l.key.eq_ignore_ascii_case(raw))
}

fn save_language(lang: Language) {
    crate::store::write(LANG_KEY, lang.code.as_bytes());
}

fn parse_field_str(v: &Value, k: &str) -> String {
    v.get(k).and_then(Value::as_str).unwrap_or_default().trim().to_string()
}

fn parse_remote_subtitle(v: &Value) -> Option<RemoteSubtitle> {
    let id = parse_field_str(v, "Id");
    if id.is_empty() { return None; }
    let name = parse_field_str(v, "Name");
    let name = if name.is_empty() { "Subtitle".into() } else { name };
    Some(RemoteSubtitle {
        id,
        name,
        provider: parse_field_str(v, "ProviderName"),
        format: parse_field_str(v, "Format"),
        downloads: v.get("DownloadCount").and_then(Value::as_u64).map(|n| n as u32),
        rating: v.get("CommunityRating").and_then(Value::as_f64),
        perfect: v.get("IsHashMatch").and_then(Value::as_bool).unwrap_or(false),
        hearing_impaired: v.get("HearingImpaired").and_then(Value::as_bool).unwrap_or(false),
        forced: v.get("Forced").and_then(Value::as_bool).unwrap_or(false),
    })
}

fn search_remote(session: &Session, item_id: &str, lang: Language, perfect_only: bool)
    -> Result<Vec<RemoteSubtitle>, Failure>
{
    let mut url = format!("{}/Items/{}/RemoteSearch/Subtitles/{}", session.server, item_id, enc(lang.code));
    if perfect_only { url.push_str("?isPerfectMatch=true"); }
    let resp = crate::http::get(&url)
        .set("Authorization", &api::auth(&session.device_id, session.token.as_deref()))
        .call();
    let resp = resp.map_err(|e| classify(e).into_failure())?;
    let list: Value = resp.into_json().map_err(|e| Failure::Failed(e))?;
    let list = list.as_array().cloned().unwrap_or_default();
    let results: Vec<RemoteSubtitle> = list.iter().filter_map(parse_remote_subtitle).collect();
    if !results.is_empty() { return Ok(results); }
    match detect_server(session) {
        ServerSetup::NoProvider => Err(Failure::ProviderNotConfigured),
        ServerSetup::NoPermission => Err(Failure::PermissionDenied),
        _ => Ok(Vec::new()),
    }
}

fn download_remote(session: &Session, item_id: &str, subtitle_id: &str) -> Result<(), Failure> {
    let url = format!("{}/Items/{}/RemoteSearch/Subtitles/{}", session.server, item_id, enc(subtitle_id));
    let result = crate::http::post(&url)
        .set("Authorization", &api::auth(&session.device_id, session.token.as_deref()))
        .call();
    match result {
        Ok(_) => Ok(()),
        Err(e) => Err(classify(e).into_failure()),
    }
}

impl HttpError {
    fn into_failure(self) -> Failure {
        match self {
            HttpError::Status(401 | 403) => Failure::PermissionDenied,
            HttpError::Status(404) => Failure::NotFound,
            HttpError::Status(400 | 422 | 424 | 500) => Failure::ProviderNotConfigured,
            HttpError::Status(code) => Failure::Failed(format!("The server answered {code}.")),
            HttpError::Message(msg) => Failure::Failed(msg),
        }
    }
}

fn failure_message(f: &Failure) -> String {
    match f {
        Failure::ProviderNotConfigured => "No subtitle provider is configured on your Jellyfin server. Install the Open Subtitles plugin and add your OpenSubtitles.com account in its settings.".into(),
        Failure::PermissionDenied => NO_PERMISSION_HINT.into(),
        Failure::NotFound => "That subtitle is no longer available. Search again.".into(),
        Failure::Failed(msg) => msg.clone(),
    }
}

fn find_new_subtitle(old: &[i64], new: &[MediaStream], lang: Language) -> Option<MediaStream> {
    new.iter()
        .filter(|s| s.kind.eq_ignore_ascii_case("Subtitle") && !old.contains(&s.index))
        .max_by_key(|s| {
            let mut score = 0i32;
            if s.delivery.as_deref().is_some_and(|d| d.eq_ignore_ascii_case("External")) { score += 4; }
            if s.delivery_url.is_some() { score += 2; }
            if s.language.as_deref().is_some_and(|l| crate::series_prefs::lang_key(l) == lang.key) { score += 3; }
            score
        })
        .cloned()
}

struct Completed {
    playback: Playback,
    stream: MediaStream,
}

#[cfg(target_arch = "wasm32")]
fn refresh_playback(session: &Session, item_id: &str, opts: &api::StreamOpts) -> Result<Playback, String> {
    api::playback_browser(session, item_id, opts, crate::playback::browser_caps())
}

#[cfg(not(target_arch = "wasm32"))]
fn refresh_playback(session: &Session, item_id: &str, opts: &api::StreamOpts) -> Result<Playback, String> {
    api::playback(session, item_id, opts)
}

fn download_and_refresh(
    session: &Session, item_id: &str, subtitle_id: &str, lang: Language,
    opts: api::StreamOpts, old: Vec<i64>,
) -> Result<Completed, Failure> {
    download_remote(session, item_id, subtitle_id)?;
    let mut last_error: Option<String> = None;
    for attempt in 0..RETRIES {
        if attempt > 0 { rune::task::sleep(RETRY_DELAY); }
        match refresh_playback(session, item_id, &opts) {
            Ok(pb) => {
                if let Some(stream) = find_new_subtitle(&old, &pb.streams, lang) {
                    return Ok(Completed { playback: pb, stream });
                }
            }
            Err(e) => last_error = Some(e),
        }
    }
    Err(Failure::Failed(match last_error {
        Some(e) => format!("The subtitle downloaded, but the server couldn't refresh the item's streams ({e})."),
        None => "The subtitle downloaded, but the server hasn't listed the new track yet. Try opening Subtitles again.".into(),
    }))
}

// ── Panel state and transitions ──────────────────────────────────────────────────────

#[cfg(not(target_os = "ios"))]
fn menu_anchor(s: &State) -> (String, usize) {
    let Some(open) = &s.menu else { return (String::new(), 0) };
    let depth = open.menu.path.len();
    let mut rows = &open.menu.rows;
    for &i in &open.menu.path {
        if let Some(next) = rows.get(i) { rows = &next.submenu; }
    }
    let idx = rows.iter().position(|r| r.id == "sub:search").unwrap_or(0);
    (format!("menu/{depth}/row/{idx}"), idx)
}

#[cfg(not(target_os = "ios"))]
pub fn open(s: &mut State, tx: &mut Tx) {
    if !labs::enabled(s, Lab::SubtitleSearch) { return; }
    let Some(item_id) = s.playing.as_ref().map(|p| p.item_id.clone()) else { return };
    let (anchor, idx) = menu_anchor(s);
    if let Some(open) = s.menu.as_mut() { open.menu.lit = Some(idx); }
    let lang = stored_language().unwrap_or_else(english);
    {
        let p = &mut s.subsearch;
        p.open = true;
        p.anchor = anchor;
        p.item_id = item_id;
        p.language = lang;
        p.languages_open = false;
        p.lit = Some(0);
        p.results.clear();
        p.status = Status::Loading;
        p.perfect_only = false;
        p.downloading = None;
        p.download_error = None;
        p.generation = p.generation.wrapping_add(1);
    }
    trigger_search(s, true);
    tx.instant();
    tx.focus_when_shown(PANEL, false);
}

pub fn close(s: &mut State) {
    s.subsearch.open = false;
    s.subsearch.languages_open = false;
    s.subsearch.downloading = None;
    s.subsearch.download_error = None;
    s.subsearch.generation = s.subsearch.generation.wrapping_add(1);
}

#[cfg(not(target_os = "ios"))]
fn back_to_menu(s: &mut State, tx: &mut Tx) {
    let was_languages = s.subsearch.languages_open;
    if was_languages {
        s.subsearch.languages_open = false;
        s.subsearch.lit = Some(0);
    } else {
        close(s);
        if let Some(open) = s.menu.as_mut() { open.menu.lit = Some(0); }
        tx.focus("menu/0", false);
    }
    tx.instant();
}

/// Runs background work and hands its result back on the UI thread (inline in headless scenes).
#[cfg(not(target_os = "ios"))]
fn spawn_work<T: Send + 'static>(
    s: &mut State,
    name: &'static str,
    work: impl FnOnce() -> T + Send + 'static,
    done: impl FnOnce(&mut State, Option<&mut Tx>, T) + Send + 'static,
) {
    let generation = s.generation;
    let handle = s.handle.clone();
    let sync = s.sync;
    match (handle, sync) {
        (Some(h), false) => {
            crate::task::spawn(name, move || {
                let out = work();
                h.update(move |s, tx| {
                    if s.generation == generation {
                        tx.animated();
                        done(s, Some(tx), out);
                    }
                });
            });
        }
        (None, false) => {
            crate::task::spawn(name, move || { let _ = work(); });
        }
        _ => {
            let out = work();
            done(s, None, out);
        }
    }
}

#[cfg(not(target_os = "ios"))]
fn trigger_search(s: &mut State, use_user_preference: bool) {
    let Some(session) = s.session.clone() else {
        s.subsearch.status = Status::Failed("Not signed in.".into());
        return;
    };
    let item_id = s.subsearch.item_id.clone();
    if item_id.is_empty() {
        s.subsearch.status = Status::Failed("Nothing is playing.".into());
        return;
    }
    let current = s.subsearch.language;
    let perfect_only = s.subsearch.perfect_only;
    s.subsearch.generation = s.subsearch.generation.wrapping_add(1);
    let generation = s.subsearch.generation;
    let previous_lit = s.subsearch.lit;
    s.subsearch.status = Status::Loading;
    s.subsearch.results.clear();
    s.subsearch.download_error = None;
    s.subsearch.downloading = None;
    s.subsearch.languages_open = false;
    s.subsearch.lit = previous_lit.filter(|i| *i < 2).or(Some(0));
    spawn_work(s, "subtitle-search", move || {
        let lang = if use_user_preference {
            preferred_language(&session).map(|raw| language_for(&raw)).unwrap_or(current)
        } else {
            current
        };
        let result = search_remote(&session, &item_id, lang, perfect_only);
        (lang, result)
    }, move |s, tx, (lang, result)| {
        if !s.subsearch.open || s.subsearch.generation != generation { return; }
        s.subsearch.language = lang;
        save_language(lang);
        match result {
            Ok(list) if list.is_empty() => {
                s.subsearch.results.clear();
                s.subsearch.status = Status::NoResults;
                s.subsearch.lit = Some(0);
            }
            Ok(list) => {
                s.subsearch.results = list;
                s.subsearch.status = Status::Ready;
                s.subsearch.lit = Some(2);
            }
            Err(Failure::ProviderNotConfigured) => {
                s.subsearch.results.clear();
                s.subsearch.status = Status::NoProvider;
                s.subsearch.lit = Some(0);
            }
            Err(Failure::PermissionDenied) => {
                s.subsearch.results.clear();
                s.subsearch.status = Status::PermissionDenied;
                s.subsearch.lit = Some(0);
            }
            Err(f @ Failure::NotFound) | Err(f @ Failure::Failed(_)) => {
                s.subsearch.results.clear();
                s.subsearch.status = Status::Failed(failure_message(&f));
                s.subsearch.lit = Some(0);
            }
        }
        if let Some(tx) = tx { tx.instant(); }
    });
}

#[cfg(not(target_os = "ios"))]
fn choose_language(s: &mut State, lang: Language, tx: &mut Tx) {
    s.subsearch.language = lang;
    s.subsearch.languages_open = false;
    s.subsearch.lit = Some(0);
    save_language(lang);
    trigger_search(s, false);
    tx.instant();
}

#[cfg(not(target_os = "ios"))]
fn toggle_perfect(s: &mut State, tx: &mut Tx) {
    s.subsearch.perfect_only = !s.subsearch.perfect_only;
    s.subsearch.lit = Some(1);
    trigger_search(s, false);
    tx.instant();
}

#[cfg(not(target_os = "ios"))]
fn pick_result(s: &mut State, index: usize, tx: &mut Tx) {
    if s.subsearch.downloading.is_some() { return; }
    let Some(remote) = s.subsearch.results.get(index).cloned() else { return };
    let Some(session) = s.session.clone() else { return };
    let Some((opts, old)) = crate::playback::subtitle_refresh_context(s) else {
        s.subsearch.download_error = Some("Playback has ended or isn't ready for subtitles.".into());
        return;
    };
    let item_id = s.subsearch.item_id.clone();
    let lang = s.subsearch.language;
    let generation = s.subsearch.generation;
    s.subsearch.downloading = Some(remote.name.clone());
    s.subsearch.download_error = None;
    s.subsearch.lit = Some(2 + index);
    spawn_work(s, "subtitle-download", move || {
        download_and_refresh(&session, &item_id, &remote.id, lang, opts, old)
    }, move |s, tx, result| {
        if !s.subsearch.open || s.subsearch.generation != generation { return; }
        s.subsearch.downloading = None;
        match result {
            Ok(done) => match crate::playback::apply_downloaded_subtitle(s, done.playback, done.stream) {
                Ok(()) => {
                    if let Some(tx) = tx {
                        crate::menu::close(s, tx);
                    } else {
                        s.menu = None;
                        close(s);
                    }
                }
                Err(e) => {
                    s.subsearch.download_error = Some(e);
                    if let Some(tx) = tx { tx.instant(); }
                }
            },
            Err(f) => {
                s.subsearch.download_error = Some(failure_message(&f));
                if let Some(tx) = tx { tx.instant(); }
            }
        }
    });
    tx.instant();
}

#[cfg(not(target_os = "ios"))]
fn move_lit(s: &mut State, tx: &mut Tx, step: i64) {
    let n = row_count(s);
    if n == 0 { return; }
    let at = s.subsearch.lit.filter(|i| *i < n);
    let next = popover::cycle(n, at, step);
    s.subsearch.lit = Some(next);
    if let Some(key) = row_key(s, next) { tx.scroll_into_view(key); }
    tx.instant();
}

#[cfg(not(target_os = "ios"))]
fn row_count(s: &State) -> usize {
    let p = &s.subsearch;
    if p.languages_open { return LANGUAGES.len(); }
    let interactive = p.status == Status::Ready && p.downloading.is_none() && !p.results.is_empty();
    if interactive { 2 + p.results.len() } else { 2 }
}

#[cfg(not(target_os = "ios"))]
fn row_key(s: &State, index: usize) -> Option<String> {
    let p = &s.subsearch;
    if p.languages_open {
        return (index < LANGUAGES.len()).then(|| format!("subsearch/lang/{index}"));
    }
    match index {
        0 => Some("subsearch/language".into()),
        1 => Some("subsearch/perfect".into()),
        i if i >= 2 && i - 2 < p.results.len() => Some(format!("subsearch/result/{}", i - 2)),
        _ => None,
    }
}

#[cfg(not(target_os = "ios"))]
fn open_languages(s: &mut State, tx: &mut Tx) {
    s.subsearch.languages_open = true;
    let idx = LANGUAGES.iter().position(|l| l.key == s.subsearch.language.key).unwrap_or(0);
    s.subsearch.lit = Some(idx);
    tx.scroll_into_view(format!("subsearch/lang/{idx}"));
    tx.instant();
}

#[cfg(not(target_os = "ios"))]
fn activate_lit(s: &mut State, tx: &mut Tx) {
    let Some(index) = s.subsearch.lit else { return };
    if s.subsearch.languages_open {
        if let Some(lang) = LANGUAGES.get(index).copied() {
            choose_language(s, lang, tx);
        }
    } else if index == 0 {
        open_languages(s, tx);
    } else if index == 1 {
        toggle_perfect(s, tx);
    } else if let Some(i) = index.checked_sub(2) {
        pick_result(s, i, tx);
    }
}

#[cfg(not(target_os = "ios"))]
fn panel_key(s: &mut State, ev: &KeyEvent, tx: &mut Tx) -> bool {
    let plain = !ev.mods.alt && !ev.mods.cmd && !ev.mods.shift;
    match &ev.key {
        Key::Down if plain => { move_lit(s, tx, 1); true }
        Key::Up if plain => { move_lit(s, tx, -1); true }
        Key::Left if plain => { back_to_menu(s, tx); true }
        Key::Right if plain && !s.subsearch.languages_open && s.subsearch.lit == Some(0) => {
            open_languages(s, tx); true
        }
        Key::Enter => { activate_lit(s, tx); true }
        Key::Text(t) if t == " " => { activate_lit(s, tx); true }
        Key::Escape => { back_to_menu(s, tx); true }
        Key::Tab => { crate::menu::close(s, tx); true }
        _ => plain,
    }
}

// ── UI ───────────────────────────────────────────────────────────────────────────────

#[cfg(not(target_os = "ios"))]
const PANEL: &str = "subsearch/panel";

#[cfg(not(target_os = "ios"))]
use rune::tok::TextStyle;
#[cfg(not(target_os = "ios"))]
use rune::{Align, Color, Cursor, El, HasPopup, Key, KeyEvent, ScrollSpec, Side, Transition, Tx, col, icon, row, text};
#[cfg(not(target_os = "ios"))]
use rune_kit_core::glyphs::{CHECK, CHEVRON_DOWN};
#[cfg(not(target_os = "ios"))]
use crate::popover;
#[cfg(not(target_os = "ios"))]
const TITLE: TextStyle = TextStyle::new(11.5, 600.0).tracking(0.04);
#[cfg(not(target_os = "ios"))]
const META: TextStyle = TextStyle::new(11.5, 400.0).lh(15.0);
#[cfg(not(target_os = "ios"))]
const BADGE: TextStyle = TextStyle::new(10.5, 400.0);
#[cfg(not(target_os = "ios"))]
const W: f32 = 400.0;
#[cfg(not(target_os = "ios"))]
const LIST_MAX_H: f32 = 330.0;

#[cfg(not(target_os = "ios"))]
pub fn overlay(s: &State, ui: &Ui) -> Vec<El> {
    if !s.subsearch.open || !labs::enabled(s, Lab::SubtitleSearch) || s.playing.is_none() {
        return Vec::new();
    }
    let t = &ui.t;
    let mut layer = Vec::new();
    layer.push(popover::scrim("subsearch/scrim", |s: &mut State, tx: &mut Tx| crate::menu::close(s, tx)));
    let mut surface = popover::surface::<State>(&ui.k, t, PANEL, "Search online subtitles", W)
        .role("dialog").label("Search online subtitles")
        .preserve_focus_on_press(true)
        .focusable(true)
        .on_key(panel_key)
        .on_escape(back_to_menu)
        .child(panel_body(s, ui));
    if let Some(index) = s.subsearch.lit
        && let Some(key) = row_key(s, index)
    {
        surface = surface.active_descendant(key);
    }
    let placed = if ui.reduced {
        surface.anchored_fit(s.subsearch.anchor.clone(), Side::Right, Align::Start, 2.0).anchored_round()
    } else {
        popover::place(surface, &s.subsearch.anchor, Side::Right, Align::Start, 2.0)
    };
    layer.push(placed);
    layer
}

#[cfg(not(target_os = "ios"))]
fn panel_body(s: &State, ui: &Ui) -> El {
    let t = &ui.t;
    let p = &s.subsearch;
    let mut body = col().w_full().pt(6.0).pb(2.0);
    if p.languages_open {
        body = body
            .child(row().w_full().px(popover::ROW_PX).pb(4.0).items_center()
                .child(text("Choose language").font(TITLE).color(t.text_secondary)))
            .child(languages_list(s, ui));
        return body;
    }
    body = body
        .child(row().w_full().px(popover::ROW_PX).pb(4.0).items_center()
            .child(text("Search online subtitles").font(TITLE).color(t.text_secondary)))
        .child(language_row(s, ui))
        .child(perfect_row(s, ui))
        .child(popover::divider(t));
    if let Some(name) = &p.downloading {
        body = body.child(note_row(ui, "subsearch/downloading", &format!("Downloading “{name}”…"), t.text_secondary));
        return body;
    }
    if let Some(err) = &p.download_error {
        body = body.child(note_row(ui, "subsearch/download-error", err, ui.danger()));
    }
    match &p.status {
        Status::Loading => body = body.child(note_row(ui, "subsearch/loading", "Searching…", t.text_secondary)),
        Status::NoResults => body = body.child(note_row(ui, "subsearch/no-results",
            &format!("No subtitles found for {}. Try another language.", p.language.name), t.text_secondary)),
        Status::NoProvider => body = body.child(note_row(ui, "subsearch/no-provider",
            "Subtitle provider not configured. No subtitle provider was detected on your Jellyfin server. Install the Open Subtitles plugin and add your OpenSubtitles.com account in its settings.", ui.k.c.warning.fg)),
        Status::PermissionDenied => body = body.child(note_row(ui, "subsearch/permission",
            NO_PERMISSION_HINT, ui.danger())),
        Status::Failed(msg) => body = body.child(note_row(ui, "subsearch/failed", msg, ui.danger())),
        Status::Ready => {
            if p.results.is_empty() {
                body = body.child(note_row(ui, "subsearch/no-results", "No results.", t.text_secondary));
            } else {
                body = body.child(results_list(s, ui));
            }
        }
    }
    body
}

#[cfg(not(target_os = "ios"))]
fn language_row(s: &State, ui: &Ui) -> El {
    let t = &ui.t;
    let p = &s.subsearch;
    let lit = p.lit == Some(0);
    row().key("subsearch/language").role("button").label(format!("Language: {}. Choose another language.", p.language.name))
        .expanded(false).has_popup(HasPopup::Menu).h(30.0).mx(popover::INSET).px(popover::ROW_PX).gap(8.0).items_center()
        .radius(popover::ROW_R).fill(if lit { popover::hover_bg(t) } else { Color::TRANSPARENT })
        .hover_fill(popover::hover_bg(t)).transition(Transition::none()).cursor(Cursor::Pointer)
        .on_press(|s: &mut State, tx: &mut Tx| open_languages(s, tx))
        .child(text("Language").font(popover::LABEL).color(t.text_secondary))
        .child(text(p.language.name).font(popover::LABEL).color(popover::menu_text(t)).grow(1.0).shrink().min_w(0.0).truncate())
        .child(icon(&CHEVRON_DOWN, 14.0).color(t.text_secondary).a11y_hidden())
}

#[cfg(not(target_os = "ios"))]
fn perfect_row(s: &State, ui: &Ui) -> El {
    let t = &ui.t;
    let p = &s.subsearch;
    let lit = p.lit == Some(1);
    let mut r = row().key("subsearch/perfect").role("switch").label("Perfect matches only").checked(p.perfect_only)
        .h(28.0).mx(popover::INSET).px(popover::ROW_PX).gap(8.0).items_center()
        .radius(popover::ROW_R).fill(if lit { popover::hover_bg(t) } else { Color::TRANSPARENT })
        .hover_fill(popover::hover_bg(t)).transition(Transition::none()).cursor(Cursor::Pointer)
        .on_press(|s: &mut State, tx: &mut Tx| toggle_perfect(s, tx))
        .child(text("Perfect matches only").font(popover::LABEL).color(popover::menu_text(t)).grow(1.0).shrink().min_w(0.0).truncate());
    if p.perfect_only {
        r = r.child(icon(&CHECK, 16.0).color(popover::menu_text(t)).a11y_hidden());
    }
    r
}

#[cfg(not(target_os = "ios"))]
fn languages_list(s: &State, ui: &Ui) -> El {
    let t = &ui.t;
    let mut list = col().key("subsearch/languages").role("listbox").label("Languages").w_full().py(2.0);
    for (i, lang) in LANGUAGES.iter().enumerate() {
        let lit = s.subsearch.lit == Some(i);
        let current = s.subsearch.language.key == lang.key;
        let lang = *lang;
        let mut r = row().key(format!("subsearch/lang/{i}")).role("option")
            .label(lang.name).checked(current)
            .h(28.0).mx(popover::INSET).px(popover::ROW_PX).gap(8.0).items_center()
            .radius(popover::ROW_R).fill(if lit { popover::hover_bg(t) } else { Color::TRANSPARENT })
            .hover_fill(popover::hover_bg(t)).transition(Transition::none()).cursor(Cursor::Pointer)
            .on_press(move |s: &mut State, tx: &mut Tx| choose_language(s, lang, tx))
            .child(text(lang.name).font(popover::LABEL).color(popover::menu_text(t)).grow(1.0).shrink().min_w(0.0).truncate());
        if current {
            r = r.child(icon(&CHECK, 16.0).color(if lit { t.text } else { t.text_secondary }).a11y_hidden());
        }
        list = list.child(r);
    }
    col().key("subsearch/languages-scroll").w_full().max_h(LIST_MAX_H).scroll(ScrollSpec::default()).child(list)
}

#[cfg(not(target_os = "ios"))]
fn results_list(s: &State, ui: &Ui) -> El {
    let p = &s.subsearch;
    let mut list = col().key("subsearch/results").role("listbox")
        .label(format!("Subtitle results for {}", p.language.name)).w_full().py(2.0);
    for (i, item) in p.results.iter().enumerate() {
        let lit = p.lit == Some(2 + i);
        let key = format!("subsearch/result/{i}");
        list = list.child(result_row(ui, i, item, lit, key));
    }
    col().key("subsearch/results-scroll").w_full().max_h(LIST_MAX_H).scroll(ScrollSpec::default()).child(list)
}

#[cfg(not(target_os = "ios"))]
fn result_row(ui: &Ui, index: usize, item: &RemoteSubtitle, lit: bool, key: String) -> El {
    let t = &ui.t;
    let mut meta: Vec<String> = Vec::new();
    if !item.provider.is_empty() { meta.push(item.provider.clone()); }
    if !item.format.is_empty() { meta.push(item.format.to_uppercase()); }
    if let Some(n) = item.downloads { meta.push(format!("{} downloads", group_digits(n))); }
    if let Some(r) = item.rating { meta.push(format!("★ {}", rating_text(r))); }
    let meta = meta.join(" · ");
    let mut a11y = vec![item.name.clone()];
    if !item.provider.is_empty() { a11y.push(item.provider.clone()); }
    if !item.format.is_empty() { a11y.push(format!("format {}", item.format.to_uppercase())); }
    if let Some(n) = item.downloads { a11y.push(format!("{} downloads", group_digits(n))); }
    if let Some(r) = item.rating { a11y.push(format!("rated {}", rating_text(r))); }
    if item.perfect { a11y.push("perfect match".into()); }
    if item.hearing_impaired { a11y.push("hearing impaired".into()); }
    if item.forced { a11y.push("forced".into()); }
    let a11y = a11y.join(", ");
    let mut body = col().w_full().gap(2.0)
        .child(text(item.name.as_str()).font(popover::LABEL).color(popover::menu_text(t)).wrap().max_lines(2));
    if !meta.is_empty() {
        body = body.child(text(meta).font(META).color(t.text_secondary).truncate());
    }
    let mut flags = row().gap(5.0).flex_wrap();
    if item.perfect { flags = flags.child(badge(ui, "Perfect match", crate::view::gold())); }
    if item.hearing_impaired { flags = flags.child(badge(ui, "Hearing impaired", popover::menu_text(t).alpha(0.78))); }
    if item.forced { flags = flags.child(badge(ui, "Forced", popover::menu_text(t).alpha(0.78))); }
    if item.perfect || item.hearing_impaired || item.forced {
        body = body.child(flags);
    }
    row().key(key).role("option").label(a11y).checked(lit)
        .w_full().mx(popover::INSET).px(popover::ROW_PX).py(7.0).radius(popover::ROW_R)
        .fill(if lit { popover::hover_bg(t) } else { Color::TRANSPARENT })
        .hover_fill(popover::hover_bg(t)).transition(Transition::none()).cursor(Cursor::Pointer)
        .on_press(move |s: &mut State, tx: &mut Tx| pick_result(s, index, tx))
        .child(body)
}

#[cfg(not(target_os = "ios"))]
fn badge(_ui: &Ui, label: &str, color: Color) -> El {
    row().px(5.0).h(17.0).center().radius(4.0).fill(color.alpha(0.16))
        .child(text(label.to_owned()).font(BADGE).color(color).a11y_hidden())
}

#[cfg(not(target_os = "ios"))]
fn note_row(_ui: &Ui, key: &'static str, message: &str, color: Color) -> El {
    row().key(key).role("status").label(message.to_owned()).w_full().mx(popover::INSET)
        .px(popover::ROW_PX).py(10.0)
        .child(text(message.to_owned()).font(popover::LABEL).color(color).wrap())
}

#[cfg(not(target_os = "ios"))]
fn group_digits(n: u32) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i) % 3 == 0 { out.push(','); }
        out.push(c);
    }
    out
}

#[cfg(not(target_os = "ios"))]
fn rating_text(r: f64) -> String {
    if (r - r.round()).abs() < 0.05 { format!("{:.0}", r) } else { format!("{:.1}", r) }
}

// ── Headless scene support ───────────────────────────────────────────────────────────

/// Opens the search sub-panel with sample provider results for a headless screenshot scene.
#[cfg(not(target_os = "ios"))]
pub fn seed_scene(s: &mut State) {
    let (anchor, idx) = menu_anchor(s);
    if let Some(open) = s.menu.as_mut() { open.menu.lit = Some(idx); }
    let result = |id: &str, name: &str, provider: &str, format: &str, downloads: u32,
                  rating: f64, perfect: bool, hearing_impaired: bool, forced: bool| RemoteSubtitle {
        id: id.into(), name: name.into(), provider: provider.into(), format: format.into(),
        downloads: Some(downloads), rating: Some(rating), perfect, hearing_impaired, forced,
    };
    s.subsearch = Panel {
        open: true,
        anchor,
        item_id: s.playing.as_ref().map(|p| p.item_id.clone()).unwrap_or_default(),
        language: english(),
        languages_open: false,
        lit: Some(2),
        results: vec![
            result("srt-eng-101", "Wuthering.Heights.2026.1080p.WEB-DL.x264", "Open Subtitles", "srt", 48_231, 8.6, true, false, false),
            result("srt-eng-102", "Wuthering Heights (2026) 1080p BluRay", "Open Subtitles", "srt", 12_450, 7.9, false, true, false),
            result("ass-eng-103", "Wuthering.Heights.2026.Forced", "Subtitlecat", "ass", 980, 6.8, false, false, true),
            result("vtt-eng-104", "Wuthering Heights 2026 English SDH", "Open Subtitles", "vtt", 3_204, 7.2, false, true, false),
        ],
        status: Status::Ready,
        perfect_only: false,
        downloading: None,
        download_error: None,
        generation: s.subsearch.generation.wrapping_add(1),
    };
}
