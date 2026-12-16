//! Persisted server-capability detection hints (trickplay extraction, media segments, Playback
//! Reporting plugin, subtitle provider), cached per server+user so warnings render at once on
//! the next launch and refresh in the background.

use crate::api::{self, Session};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;

/// Shown when no media segment provider or segments are detected.
pub const NO_SEGMENTS_HINT: &str = "No intro/credits segments detected on your Jellyfin server. Intro Skipper is a community plugin not in Jellyfin's default catalog; add via Dashboard › Plugins › Manage Repositories. Install guide";
/// Shown on the Labs row when the server has no recap/preview segment provider or data.
pub const NO_RECAPS_HINT: &str = "No recap/preview segments detected on your Jellyfin server. Intro Skipper is a community plugin not in Jellyfin's default catalog; add via Dashboard › Plugins › Manage Repositories, enable Recap and Preview under Segment Types to Scan, and rescan your shows. Install guide";
/// Official Intro Skipper installation instructions.
pub const INSTALL_URL: &str = "https://github.com/intro-skipper/intro-skipper/wiki/Installation";
/// The clickable part at the end of the segment hints.
pub const INSTALL_LABEL: &str = "Install guide";

pub const REPORTING_HINT: &str = "Stats are estimated because Playback Reporting isn't installed on your Jellyfin server. Install it from Dashboard › Plugins › Catalog. Plugin page";
pub const PLUGIN_PAGE_LABEL: &str = "Plugin page";
pub const PLUGIN_PAGE_URL: &str = "https://jellyfin.org/docs/general/server/plugins/index.html#playback-reporting";

pub const NO_PROVIDER_HINT: &str = "No subtitle provider was detected on your Jellyfin server. Install Open Subtitles from Dashboard › Plugins › Catalog, add your OpenSubtitles.com account in its settings, and enable it for your library. Install guide";
pub const NO_PERMISSION_HINT: &str = "Your Jellyfin account can't manage subtitles. Ask a server admin to enable subtitle management for your account.";
pub const SUBTITLE_INSTALL_URL: &str = "https://jellyfin.org/docs/general/server/plugins/open-subtitles/";
pub const SUBTITLE_INSTALL_LABEL: &str = "Install guide";

/// What `/Users/Me` and `/Plugins` say about subtitle search on this server.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum SubtitleSetup {
    Ready,
    NoProvider,
    NoPermission,
    #[default]
    Unknown,
}

impl SubtitleSetup {
    pub fn warns(self) -> bool { matches!(self, SubtitleSetup::NoProvider | SubtitleSetup::NoPermission) }
}

const OPEN_SUBTITLES_ID: &str = "4b9ed42f-5185-48b5-9803-6ff2989014c4";

fn subtitle_plugin_is_provider(p: &Value) -> bool {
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

fn subtitle_plugins_have_provider(v: &Value) -> Option<bool> {
    let list = v.as_array()?;
    Some(list.iter().any(subtitle_plugin_is_provider))
}

fn subtitle_get_json(session: &Session, path: &str) -> Option<Value> {
    let url = format!("{}{path}", session.server);
    crate::http::get(&url)
        .set("Authorization", &api::auth(&session.device_id, session.token.as_deref()))
        .call().ok()?.into_json().ok()
}

/// Cheap server setup check for subtitle search: user policy first, then the installed plugin
/// list for admins.
pub fn detect_subtitle_server(session: &Session) -> SubtitleSetup {
    let Some(me) = subtitle_get_json(session, "/Users/Me") else { return SubtitleSetup::Unknown };
    let Some(policy) = me.get("Policy").filter(|p| p.is_object()) else { return SubtitleSetup::Unknown };
    let admin = policy.get("IsAdministrator").and_then(Value::as_bool).unwrap_or(false);
    let can_manage = policy.get("EnableSubtitleManagement").and_then(Value::as_bool).unwrap_or(false);
    if !can_manage { return SubtitleSetup::NoPermission; }
    if !admin { return SubtitleSetup::Unknown; }
    let Some(plugins) = subtitle_get_json(session, "/Plugins") else { return SubtitleSetup::Unknown };
    match subtitle_plugins_have_provider(&plugins) {
        Some(true) => SubtitleSetup::Ready,
        Some(false) => SubtitleSetup::NoProvider,
        None => SubtitleSetup::Unknown,
    }
}

/// One persisted detection result: `value` carries the last answer (`None` means detection was
/// impossible — non-admin, offline — so the UI shows nothing rather than nagging), and `at` is
/// the Unix second it was last revalidated (0 = never checked).
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
pub struct Hint<T> {
    #[serde(default)]
    pub value: Option<T>,
    #[serde(default)]
    pub at: i64,
}

impl<T> Default for Hint<T> {
    fn default() -> Self { Hint { value: None, at: 0 } }
}

/// Cached server detection for one server/account, persisted in the app's store.
#[derive(Clone, Copy, Default, Serialize, Deserialize)]
pub struct CachedHints {
    #[serde(default)]
    pub trickplay: Hint<bool>,
    #[serde(default)]
    pub skip: Hint<bool>,
    #[serde(default)]
    pub reporting: Hint<bool>,
    #[serde(default)]
    pub subtitle: Hint<SubtitleSetup>,
}

pub const HINTS_FILE: &str = "server-hints.json";

/// The cache key for a session: per server and signed-in user (admin rights differ by user).
pub fn hint_key(session: &Session) -> String {
    format!("{}|{}", session.server, session.user_id)
}

/// Loads the persisted per-server hint cache (empty map when missing/unreadable).
pub fn load_hints() -> HashMap<String, CachedHints> {
    crate::store::read(HINTS_FILE)
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

/// Persists the per-server hint cache.
pub fn save_hints(map: &HashMap<String, CachedHints>) {
    if let Ok(bytes) = serde_json::to_vec(map) {
        crate::store::write(HINTS_FILE, &bytes);
    }
}
