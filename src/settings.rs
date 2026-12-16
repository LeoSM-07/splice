//! The Settings screen.
//!
//! Settings fills the window under the main titlebar: a quiet sidebar with a search field and
//! grouped categories on the left, and the picked page on the right. Each page has a header
//! (title, one-line subtitle and edge-to-edge divider) over grouped cards: a small section
//! heading outside the card, then rows with the setting's name and description on the left and
//! its control on the right.
//!
//! The desktop and web pages are Profile, Accounts & Servers, Playback, Subtitles & Audio,
//! Downloads (desktop), Storage & Cache, Updates (desktop release builds), Labs and About.

use crate::icons;
use crate::labs;
use crate::popover;
use crate::profiles::{self, Profile};
use crate::servers;
use crate::switch;
use crate::view::{BODY, SMALL, Ui};
use crate::{Screen, State};
use rune::tok::TextStyle;
use rune::{Align, Color, El, GrowthSpec, HasPopup, Icon, Link, ScrollSpec, Side, Span, Spring, SurfaceFit, TextEdit, Transition, Tx, col, el, icon, rich, row, text, text_input};
use serde::{Deserialize, Serialize};

/// The screen's key and its search field.
pub const PAGE: &str = "screen/settings";
pub const SEARCH: &str = "settings/search";

const SIDEBAR: f32 = 246.0;
/// The comfortable reading width of a section's content.
pub(crate) const CONTENT_W: f32 = 680.0;

pub(crate) const NAV: TextStyle = TextStyle::new(13.0, 400.0);
pub(crate) const GROUP: TextStyle = TextStyle::new(11.0, 600.0);
pub(crate) const HEAD_TITLE: TextStyle = TextStyle::new(22.0, 700.0).tracking(-0.015);
pub(crate) const CONTROL: TextStyle = TextStyle::new(13.0, 400.0);
pub(crate) const ACTION: TextStyle = TextStyle::new(13.0, 500.0);
/// Setting row title and description, on the standard 13-point body size.
pub(crate) const ROW_TEXT: TextStyle = TextStyle::new(13.0, 400.0);

/// The card's inset: rows and their dividers share this horizontal padding.
pub(crate) const CARD_PX: f32 = 18.0;

const RUNE_URL: &str = "https://github.com/anomalyco/rune";
const WEBSITE_URL: &str = "https://splice.leomindlin.xyz";

// ── Sections ────────────────────────────────────────────────────────────────────────

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Section {
    Profile, Accounts, WatchStats, Playback, SubtitlesAudio, Downloads, Storage, Updates, Labs, About,
    Admin(crate::admin::AdminPage),
}

impl Section {
    fn key(self) -> &'static str {
        match self {
            Section::Profile => "profile",
            Section::Accounts => "accounts",
            Section::WatchStats => "watch-stats",
            Section::Playback => "playback",
            Section::SubtitlesAudio => "subtitles-audio",
            Section::Downloads => "downloads",
            Section::Storage => "storage",
            Section::Updates => "updates",
            Section::Labs => "labs",
            Section::About => "about",
            Section::Admin(p) => p.key(),
        }
    }

    pub(crate) fn label(self) -> &'static str {
        match self {
            Section::Profile => "Profile",
            Section::Accounts => "Accounts & Servers",
            Section::WatchStats => "Watch stats",
            Section::Playback => "Playback",
            Section::SubtitlesAudio => "Subtitles & Audio",
            Section::Downloads => "Downloads",
            Section::Storage => "Storage & Cache",
            Section::Updates => "Updates",
            Section::Labs => "Labs",
            Section::About => "About",
            Section::Admin(p) => p.label(),
        }
    }

    fn subtitle(self) -> &'static str {
        match self {
            Section::Profile => "The account you're signed in with.",
            Section::Accounts => "Servers and the people signed in on them.",
            Section::WatchStats => "Hours watched, top shows and genres, and your longest binge.",
            Section::Playback => "Player defaults, quality and skipping. Changes apply on this device.",
            Section::SubtitlesAudio => "Subtitles, audio processing and per-show choices. Changes apply on this device.",
            Section::Downloads => "Download storage and where files are kept.",
            Section::Storage => "Cached images and server data on this device.",
            Section::Updates => "Version, release notes and updates.",
            Section::Labs => "Try experimental features.",
            Section::About => "",
            Section::Admin(p) => p.subtitle(),
        }
    }

    fn group(self) -> &'static str {
        match self {
            Section::Profile | Section::Accounts | Section::WatchStats => "Account",
            Section::Playback | Section::SubtitlesAudio | Section::Downloads => "Playback",
            Section::Storage | Section::Updates | Section::Labs | Section::About => "App",
            Section::Admin(_) => "admin",
        }
    }

    fn icon(self) -> &'static Icon {
        match self {
            Section::Profile => &icons::USER,
            Section::Accounts => &profiles::PEOPLE,
            Section::WatchStats => &icons::CHART,
            Section::Playback => &icons::PLAY_OUTLINE,
            Section::SubtitlesAudio => &icons::CAPTIONS,
            Section::Downloads => &icons::DOWNLOAD,
            Section::Storage => &icons::STORAGE,
            Section::Updates => &icons::REFRESH,
            Section::Labs => &icons::FLASK,
            Section::About => &icons::INFO,
            Section::Admin(p) => p.icon(),
        }
    }

    /// The extra words a search should find this page by, including the settings that moved out
    /// of Labs into it.
    fn keywords(self) -> &'static str {
        match self {
            Section::Profile => "profile account avatar name user sign out current",
            Section::Accounts => "servers profiles users jellyfin connection address url rename remove add switch sign out account",
            Section::WatchStats => "watch stats statistics history hours episodes movies shows genres binge playback reporting",
            Section::Playback => "player video quality streaming bitrate skip back forward segments intros recap preview recaps previews credits auto-skip next episode trickplay scrub thumbnails chapters chapter marks sleep timer",
            Section::SubtitlesAudio => "subtitles captions audio size position dialogue boost night mode audio modes per-show choices remember choices series show forget",
            Section::Downloads => "offline storage files folder finder location downloads",
            Section::Storage => "storage cache clear image api cached data",
            Section::Updates => "version build commit updates automatic auto background check release what's new",
            Section::Labs => "experimental labs features flags smart downloads travel subtitle search watch stats",
            Section::About => "version build commit credits licence license updates what's new trademark",
            Section::Admin(p) => p.keywords(),
        }
    }
}

/// Updates are a desktop release feature: hidden on web/iOS and in Splice Dev builds.
fn updates_shown() -> bool {
    #[cfg(not(any(target_arch = "wasm32", target_os = "ios")))]
    {
        !crate::edition::DEV
    }
    #[cfg(any(target_arch = "wasm32", target_os = "ios"))]
    {
        false
    }
}

fn labs_shown() -> bool {
    labs::Lab::ALL.iter().any(|lab| lab.available())
}

/// The pages this build offers, in sidebar order. Desktop-only and empty pages stay out of the
/// sidebar; their content is still gated in code where it exists.
fn all(s: &State) -> Vec<Section> {
    let mut out = vec![Section::Profile, Section::Accounts];
    if labs::enabled(s, labs::Lab::WatchStats) { out.push(Section::WatchStats); }
    out.extend([Section::Playback, Section::SubtitlesAudio]);
    if crate::DOWNLOADS { out.push(Section::Downloads); }
    out.push(Section::Storage);
    if updates_shown() { out.push(Section::Updates); }
    if labs_shown() { out.push(Section::Labs); }
    out.push(Section::About);
    if crate::admin::is_allowed(s) {
        for page in crate::admin::AdminPage::ALL {
            if crate::admin::allowed(s, page) { out.push(Section::Admin(page)); }
        }
    }
    out
}

/// The section actually shown: an admin page that stopped being allowed falls back to Profile.
fn effective_section(s: &State) -> Section {
    match s.settings.section {
        Section::Admin(p) if !crate::admin::allowed(s, p) => Section::Profile,
        other => other,
    }
}

/// The pages the search field leaves visible. An empty query keeps everything.
fn visible(s: &State) -> Vec<Section> {
    let q = s.settings.query.text.trim();
    all(s).into_iter()
        .filter(|sec| q.is_empty()
            || [sec.label(), sec.subtitle(), sec.keywords()].iter()
                .any(|text| crate::fuzzy_score(text, q).is_some()))
        .collect()
}

pub fn query_changed(s: &mut State) -> bool {
    let visible = visible(s);
    if visible.is_empty() || visible.contains(&s.settings.section) { return false; }
    let next = visible[0];
    s.settings.section = next;
    s.settings.notices = false;
    s.settings.cache_cleared = false;
    if next == Section::Accounts { servers::refresh_reach(s); profiles::want_all_avatars(s); }
    if next == Section::Profile { profiles::want_avatars(s); }
    if next == Section::Playback { refresh_playback_hints(s); }
    if next == Section::Labs { refresh_labs_hint(s); }
    if next == Section::SubtitlesAudio { refresh_saved_names(s); }
    if let Section::Admin(page) = next { crate::admin::open_page(s, page); }
    true
}

// ── State ───────────────────────────────────────────────────────────────────────────

/// Everything the Settings screen holds, as a plain struct on `State` (like `servers::Servers`)
/// so the search field keeps its text across frames and the last section is remembered.
pub struct Settings {
    pub section: Section,
    /// The screen Back returns to.
    pub back: Screen,
    pub query: TextEdit,
    /// The third-party notices under About.
    pub notices: bool,
    /// Whether the server appears to have no library with trickplay extraction on.
    pub trickplay_hint: Option<bool>,
    /// Whether the server appears to have no media segment provider / segments.
    pub skip_hint: Option<bool>,
    /// Whether the server appears to lack the Playback Reporting plugin (Watch stats).
    pub reporting_hint: Option<bool>,
    /// Subtitle search prerequisite warning (provider missing or no permission), when the lab is on.
    pub subtitle_hint: Option<crate::subtitle_search::ServerSetup>,
    /// Cached feature detection per server (and account), keyed by [`hint_key`].
    /// Persisted to `server-hints.json` so the next launch can render warnings immediately.
    pub hints: std::collections::HashMap<String, CachedHints>,
    hints_loaded: bool,
    /// The cache was cleared this visit, for the row's feedback line.
    pub cache_cleared: bool,
    /// Whether the Saved shows disclosure in Subtitles & Audio is open.
    pub saved_open: bool,
    /// Whether Forget all is waiting for its confirmation dialog.
    pub confirm_forget_all: bool,
    /// Whether a batch item-name lookup for saved shows is in flight.
    pub saved_names_loading: bool,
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
    pub subtitle: Hint<crate::subtitle_search::ServerSetup>,
}

const HINTS_FILE: &str = "server-hints.json";

/// The cache key for a session: per server and signed-in user (admin rights differ by user).
pub(crate) fn hint_key(session: &crate::api::Session) -> String {
    format!("{}|{}", session.server, session.user_id)
}

fn ensure_hints_loaded(s: &mut State) {
    if s.settings.hints_loaded { return; }
    s.settings.hints_loaded = true;
    if let Some(bytes) = crate::store::read(HINTS_FILE)
        && let Ok(map) = serde_json::from_slice(&bytes)
    {
        s.settings.hints = map;
    }
}

fn persist_hints(s: &State) {
    if let Ok(bytes) = serde_json::to_vec(&s.settings.hints) {
        crate::store::write(HINTS_FILE, &bytes);
    }
}

#[cfg(target_arch = "wasm32")]
fn hint_now() -> i64 { (js_sys::Date::now() / 1000.0) as i64 }
#[cfg(not(target_arch = "wasm32"))]
fn hint_now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64).unwrap_or(0)
}

fn commit_hint<T: Copy + PartialEq>(
    s: &mut State,
    key: &str,
    write: fn(&mut CachedHints, Hint<T>),
    apply: fn(&mut State, Option<T>, Option<T>) -> bool,
    previous: Hint<T>,
    result: Option<T>,
) -> bool {
    let value = result.or(previous.value);
    let hint = Hint { value, at: hint_now() };
    ensure_hints_loaded(s);
    write(s.settings.hints.entry(key.to_string()).or_default(), hint);
    persist_hints(s);
    apply(s, previous.value, value)
}

/// Renders the persisted detection for `session` immediately (no warning on a first-ever visit),
/// then revalidates it in the background and updates the cache and UI only when the answer
/// changed. Shared by every server-detection warning.
pub(crate) fn refresh_cached_hint<T, D>(
    s: &mut State,
    task: &'static str,
    session: crate::api::Session,
    read: fn(&CachedHints) -> Hint<T>,
    write: fn(&mut CachedHints, Hint<T>),
    apply: fn(&mut State, Option<T>, Option<T>) -> bool,
    detect: D,
) where
    T: Copy + PartialEq + Send + 'static,
    D: FnOnce(&crate::api::Session) -> Option<T> + Send + 'static,
{
    ensure_hints_loaded(s);
    let key = hint_key(&session);
    let cached = s.settings.hints.get(&key).map(read).unwrap_or_default();
    let _ = apply(s, cached.value, cached.value);
    let previous = cached;
    if let Some(h) = s.handle.clone().filter(|_| !s.sync) {
        let generation = s.generation;
        let work_key = key.clone();
        crate::task::spawn(task, move || {
            let result = detect(&session);
            let _ = h.update(move |s, tx| {
                if s.generation == generation
                    && commit_hint(s, &work_key, write, apply, previous, result)
                {
                    tx.animated();
                }
            });
        });
    } else {
        let result = detect(&session);
        let _ = commit_hint(s, &key, write, apply, previous, result);
    }
}

/// The boolean server-detection warnings that share the same cache-then-revalidate path.
#[derive(Clone, Copy)]
pub(crate) enum BoolHint { Trickplay, Skip, Reporting }

fn apply_hint_field(field: &mut Option<bool>, old: Option<bool>, new: Option<bool>) -> bool {
    let changed = *field != new;
    *field = new;
    let _ = old;
    changed
}

fn apply_trickplay(s: &mut State, old: Option<bool>, new: Option<bool>) -> bool {
    apply_hint_field(&mut s.settings.trickplay_hint, old, new)
}
fn apply_skip(s: &mut State, old: Option<bool>, new: Option<bool>) -> bool {
    apply_hint_field(&mut s.settings.skip_hint, old, new)
}
fn apply_reporting(s: &mut State, old: Option<bool>, new: Option<bool>) -> bool {
    let changed = apply_hint_field(&mut s.settings.reporting_hint, old, new);
    if old != new { crate::watch_stats::on_reporting_changed(s, old, new); }
    changed
}

/// Cache-then-revalidate for one shared boolean server hint (missing == Some(true)).
pub(crate) fn refresh_bool_hint<D>(
    s: &mut State,
    slot: BoolHint,
    task: &'static str,
    session: crate::api::Session,
    detect: D,
) where
    D: FnOnce(&crate::api::Session) -> Option<bool> + Send + 'static,
{
    match slot {
        BoolHint::Trickplay => refresh_cached_hint(s, task, session,
            |c| c.trickplay, |c, h| c.trickplay = h, apply_trickplay, detect),
        BoolHint::Skip => refresh_cached_hint(s, task, session,
            |c| c.skip, |c, h| c.skip = h, apply_skip, detect),
        BoolHint::Reporting => refresh_cached_hint(s, task, session,
            |c| c.reporting, |c, h| c.reporting = h, apply_reporting, detect),
    }
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            section: Section::About, back: Screen::Main, query: TextEdit::new(""), notices: false,
            trickplay_hint: None, skip_hint: None, reporting_hint: None, subtitle_hint: None,
            hints: std::collections::HashMap::new(),
            hints_loaded: false,
            cache_cleared: false, saved_open: false, confirm_forget_all: false,
            saved_names_loading: false,
        }
    }
}

/// Opens Settings on the last section it showed.
pub fn open(s: &mut State, tx: Option<&mut Tx>) {
    let section = s.settings.section;
    open_on(s, section, tx);
}

/// Opens Settings on `section` with the app's normal screen spring, so the titlebar's Back and
/// two-line title enter exactly as a detail page's do.
pub fn open_on(s: &mut State, section: Section, tx: Option<&mut Tx>) {
    open_at(s, section);
    if let Some(tx) = tx {
        tx.animated();
        // A menu pick or shortcut hands the keyboard to the new screen: its search field takes
        // focus, announced with the settings title, and Tab then walks the sidebar and controls.
        tx.focus_when_shown(SEARCH, false);
    }
}

/// Opens Settings on `section` (the palette's "Settings…", server menus, and scene entries).
pub fn open_at(s: &mut State, section: Section) {
    let mut section = section;
    // Watch stats is a Labs page: without the lab it doesn't exist, so fall back quietly.
    if section == Section::WatchStats && !labs::enabled(s, labs::Lab::WatchStats) { section = Section::Profile; }
    if let Section::Admin(page) = section {
        crate::admin::on_settings_open(s);
        if !crate::admin::allowed(s, page) { section = Section::Profile; }
    } else {
        crate::admin::on_settings_open(s);
    }
    if s.screen != Screen::Settings { s.settings.back = s.screen; }
    s.settings.section = section;
    s.settings.query = TextEdit::new("");
    s.settings.notices = false;
    s.settings.cache_cleared = false;
    s.settings.saved_open = false;
    s.settings.confirm_forget_all = false;
    s.palette = None;
    s.nav_search.open = false;
    s.account = None;
    s.screen = Screen::Settings;
    match section {
        Section::Accounts => servers::refresh_reach(s),
        Section::WatchStats => crate::watch_stats::on_open(s),
        Section::Playback => refresh_playback_hints(s),
        Section::Labs => refresh_labs_hint(s),
        Section::SubtitlesAudio => refresh_saved_names(s),
        Section::Admin(page) => crate::admin::open_page(s, page),
        _ => {}
    }
    if section == Section::Accounts { profiles::want_all_avatars(s); }
    if section == Section::Profile { profiles::want_avatars(s); }
}

/// Returns to Settings after an excursion (the add-server/add-account sign-in) without changing
/// where Settings itself goes Back to. The excursion may have moved `screen` to Login or Main.
pub fn reopen(s: &mut State, section: Section) {
    let back = s.settings.back;
    open_at(s, section);
    s.settings.back = back;
}

/// Back to the page Settings was opened from. If there is no session left (a sign-out all), the
/// app has no page to go back to, so it lands on the switcher or the sign-in screen instead.
pub fn close(s: &mut State) {
    s.menu = None;
    s.settings.notices = false;
    s.settings.confirm_forget_all = false;
    crate::admin::on_close(s);
    let back = s.settings.back;
    s.screen = if s.session.is_some() || back != Screen::Main { back }
        else if s.profiles.list().is_empty() { Screen::Login } else { Screen::Profiles };
}

/// Asks the server about each enabled Playback prerequisite (using cached answers when present).
fn refresh_playback_hints(s: &mut State) {
    #[cfg(not(target_os = "ios"))]
    {
        let p = crate::playback::prefs();
        if p.skip_active() { crate::skip_segments::refresh_server_hint(s); }
        else { s.settings.skip_hint = None; }
        if p.show_scrub_previews() { crate::trickplay::refresh_server_hint(s); }
        else { s.settings.trickplay_hint = None; }
    }
    #[cfg(target_os = "ios")]
    {
        let _ = s;
    }
}

/// Asks the server about the Labs features that depend on it: the Watch stats reporting check
/// and the Subtitle search provider/permission check.
fn refresh_labs_hint(s: &mut State) {
    #[cfg(not(target_os = "ios"))]
    {
        if labs::enabled(s, labs::Lab::WatchStats) {
            crate::watch_stats::refresh_server_hint(s);
        } else {
            s.settings.reporting_hint = None;
        }
    }
    if labs::enabled(s, labs::Lab::SubtitleSearch) {
        crate::subtitle_search::refresh_server_hint(s);
    } else {
        s.settings.subtitle_hint = None;
    }
}

/// Fills in saved shows from before names were stored: first from the in-memory library index,
/// then with one batched `/Items?Ids=…` request. Resolved names are written back to the prefs
/// file so the list stays named offline.
fn refresh_saved_names(s: &mut State) {
    if s.settings.saved_names_loading { return; }
    let Some(session) = s.session.clone() else { return };
    let missing = crate::series_prefs::missing_names(&session);
    if missing.is_empty() { return; }
    let from_index: Vec<(String, String, String)> = s.index.iter().filter_map(|item| {
        missing.iter().any(|key| key == &item.id)
            .then(|| (item.id.clone(), item.title.clone(), item.kind.clone()))
    }).collect();
    if !from_index.is_empty() {
        crate::series_prefs::set_titles(&session, &from_index);
    }
    let missing = crate::series_prefs::missing_names(&session);
    if missing.is_empty() || s.offline { return; }
    s.settings.saved_names_loading = true;
    let work_session = session.clone();
    s.run(move || crate::api::item_names(&work_session, &missing), move |s, r| {
        s.settings.saved_names_loading = false;
        if let Ok(names) = r {
            if let Some(session) = s.session.clone() {
                let resolved: Vec<(String, String, String)> = names.into_iter()
                    .map(|name| (name.id, name.name, name.kind)).collect();
                crate::series_prefs::set_titles(&session, &resolved);
            }
        }
    });
}

fn select(s: &mut State, section: Section, tx: &mut Tx) {
    if s.settings.section == section { return; }
    if section == Section::WatchStats && !labs::enabled(s, labs::Lab::WatchStats) { return; }
    if let Section::Admin(page) = section {
        crate::admin::on_settings_open(s);
        if !crate::admin::allowed(s, page) { return; }
    }
    s.settings.section = section;
    s.settings.notices = false;
    s.settings.cache_cleared = false;
    s.settings.saved_open = false;
    s.settings.confirm_forget_all = false;
    crate::admin::on_close(s);
    if section == Section::Accounts { servers::refresh_reach(s); profiles::want_all_avatars(s); }
    if section == Section::Profile { profiles::want_avatars(s); }
    if section == Section::WatchStats { crate::watch_stats::on_open(s); }
    if section == Section::Playback { refresh_playback_hints(s); }
    if section == Section::Labs { refresh_labs_hint(s); }
    if section == Section::SubtitlesAudio { refresh_saved_names(s); }
    if let Section::Admin(page) = section { crate::admin::open_page(s, page); }
    // A section is a different pane, not a variation of the last one: swap it in this frame,
    // with no layout spring and no shared node to morph through. The sidebar's selected fill
    // lands at once too.
    tx.instant();
}

// ── The screen ──────────────────────────────────────────────────────────────────────

pub fn page(s: &State, ui: &Ui) -> El {
    let t = &ui.t;
    let visible = visible(s);
    let current = effective_section(s);
    let left = col().key("settings/sidebar").w(SIDEBAR).h_full().pl(18.0).pr(12.0).pt(12.0).pb(12.0).gap(14.0)
        .child(search_field(s, ui))
        .child(col().key("settings/nav").w_full().grow(1.0).min_h(0.0).scroll(ScrollSpec::default())
            .child(nav_rows(s, ui, &visible)));
    let content = if visible.is_empty() { no_results(s, ui) } else { content(s, ui, current) };
    // Each pane is its own node. Without this a title or card at the same position would be the
    // same element to Rune and could be animated from one section's layout to the next.
    let pane = if visible.is_empty() { "search" } else { current.key() };
    let content = content.key(format!("settings/pane/{pane}"));
    let panel = ui.panel_rim(el().key("settings/panel").grow(1.0).min_w(0.0).h_full().radius(12.0).clip_rounded(12.0)
        .fill(t.card))
        .child(content);
    // The titlebar is the main shell's, outside this overlay. Section switches replace this
    // pane instantly; only the titlebar's one-line context changes in place. The root is opaque
    // so the browse page under it never shows through the sidebar.
    row().key(PAGE).w_full().h_full().fill(t.bg).pr(8.0).pb(8.0)
        .child(left)
        .child(panel)
}

fn search_field(s: &State, ui: &Ui) -> El {
    let t = &ui.t;
    row().key("settings/search-field").w_full().h(32.0).pl(9.0).pr(9.0).gap(6.0).items_center().radius(7.0)
        .fill(sidebar_field_fill(ui)).border(1.0, t.card_border).hover_fill(t.control_off)
        .child(icon(&icons::SEARCH, 13.0).color(t.text_secondary).a11y_hidden())
        .child(text_input(&s.settings.query, SMALL).key(SEARCH).label("Search settings")
            .placeholder("Search settings", t.text_secondary).color(t.text)
            .single_line().grow(1.0).shrink().min_w(0.0).h(28.0).align_y(rune::Align::Center)
            .on_edit(|s: &mut State| &mut s.settings.query)
            .on_input_change(|s: &mut State, tx: &mut Tx| {
                if query_changed(s) { tx.instant(); } else { tx.animated(); }
            }))
}

fn nav_rows(s: &State, ui: &Ui, visible: &[Section]) -> El {
    let t = &ui.t;
    if visible.is_empty() {
        return col().key("settings/nav/empty").w_full()
            .child(text("No settings found").key("settings/nav/empty-text").font(SMALL).color(t.text_secondary).px(9.0).py(10.0));
    }
    let mut list = col().key("settings/nav/list").w_full().gap(1.0);
    let mut group = "";
    let current = effective_section(s);
    for &section in visible {
        if section.group() != group {
            group = section.group();
            let heading = if group == "admin" {
                let name = s.profiles.server_name();
                if name.is_empty() { "Server · Admin".to_string() } else { format!("Server · {name}") }
            } else { group.to_string() };
            list = list.child(text(heading).key(format!("settings/nav/group/{group}")).font(GROUP).color(t.text_secondary.alpha(0.8)).px(9.0).pt(12.0).pb(3.0));
        }
        list = list.child(nav_row(ui, section, section == current));
    }
    list
}

fn nav_row(ui: &Ui, section: Section, selected: bool) -> El {
    let t = &ui.t;
    let ink = if selected { t.text } else { t.text_secondary };
    row().key(format!("settings/nav/{}", section.key()))
        .role("button").label(section.label()).checked(selected).focusable(true)
        .h(30.0).px(9.0).gap(9.0).items_center().radius(6.0)
        .fill(if selected { sidebar_selected(ui) } else { Color::TRANSPARENT })
        .hover_fill(t.control_off).cursor(rune::Cursor::Pointer)
        .on_press(move |s: &mut State, tx: &mut Tx| select(s, section, tx))
        .child(icon(section.icon(), 15.0).color(ink).a11y_hidden())
        .child(text(section.label()).font(NAV).color(ink).grow(1.0).shrink().min_w(0.0).truncate())
}

fn content(s: &State, ui: &Ui, section: Section) -> El {
    // About is deliberately headerless: the centred column is the whole pane.
    if section == Section::About { return about_page(s, ui); }
    if let Section::Admin(page) = section {
        let (title, subtitle, action, body) = crate::admin::content(s, ui, page);
        return content_shell(ui, &title, &subtitle, action, body);
    }
    let action = match section {
        Section::Accounts => Some(servers::add_button(ui)),
        _ => None,
    };
    let body = match section {
        Section::Profile => profile_section(s, ui),
        Section::Accounts => accounts_section(s, ui),
        Section::WatchStats if labs::enabled(s, labs::Lab::WatchStats) => crate::watch_stats::page(s, ui),
        Section::WatchStats => text("Turn on Watch stats in Labs to see this page.").font(BODY).color(ui.t.text_secondary).wrap(),
        Section::Playback => playback_section(s, ui),
        Section::SubtitlesAudio => subtitles_section(s, ui),
        Section::Downloads => downloads_content(s, ui),
        Section::Storage => storage_section(s, ui),
        Section::Updates => updates_content(s, ui),
        Section::Labs => labs_section(s, ui),
        Section::About | Section::Admin(_) => unreachable!(),
    };
    content_shell(ui, section.label(), section.subtitle(), action, body)
}

fn content_shell(ui: &Ui, title: &str, subtitle: &str, action: Option<El>, body: El) -> El {
    let t = &ui.t;
    // The header spans the pane (title at the leading padding, action at the trailing one, the
    // divider edge to edge); only the content below it sits in the centred column.
    let head = row().w_full().gap(16.0).items_center().px(28.0).pt(26.0).pb(18.0)
        .child(col().gap(3.0).grow(1.0).shrink().min_w(0.0)
            .child(text(title.to_owned()).font(HEAD_TITLE).color(t.text))
            .child(text(subtitle.to_owned()).font(SMALL).color(t.text_secondary).wrap()))
        .children(action);
    col().w_full().h_full()
        .child(head)
        .child(el().w_full().h(1.0).fill(divider_color(ui)))
        .child(col().w_full().grow(1.0).min_h(0.0).scroll(ScrollSpec::default())
            .child(col().w_full().items_center().px(28.0)
                .child(col().w_full().max_w(CONTENT_W).pt(28.0).pb(36.0).child(body.w_full()))))
}

fn no_results(s: &State, ui: &Ui) -> El {
    let t = &ui.t;
    let term = s.settings.query.text.trim();
    let note = col().w_full().py(40.0).gap(6.0).items_center()
        .child(text("Nothing matches").font(TextStyle::new(15.0, 600.0)).color(t.text))
        .child(text(format!("No settings row for “{term}”.")).font(SMALL).color(t.text_secondary));
    content_shell(ui, "Settings", "Search results", None, note)
}

// ── Shared card and control pieces ──────────────────────────────────────────────────

pub(crate) fn is_dark(ui: &Ui) -> bool { ui.dark }

pub(crate) fn card_fill(ui: &Ui) -> Color { popover::menu_bg(&ui.t) }

pub(crate) fn card_border(ui: &Ui) -> Color {
    if is_dark(ui) { Color::srgb(0x2b2b2b) } else { ui.t.card_border }
}

pub(crate) fn divider_color(ui: &Ui) -> Color {
    if is_dark(ui) { Color::srgb(0x2e2e2e) } else { ui.t.separator }
}

fn card_divider(ui: &Ui) -> El {
    el().w_full().h(1.0).fill(divider_color(ui)).mx(CARD_PX)
}

pub(crate) fn sidebar_selected(ui: &Ui) -> Color {
    if is_dark(ui) { Color::srgb(0x3a3a3a) } else { ui.t.control_track }
}

fn sidebar_field_fill(ui: &Ui) -> Color {
    if is_dark(ui) { Color::srgb(0x1c1c1c) } else { ui.t.control_track }
}

pub(crate) fn select_fill(ui: &Ui) -> Color {
    if is_dark(ui) { Color::srgb(0x1c1c1c) } else { ui.t.control_track }
}

pub(crate) fn select_border(ui: &Ui) -> Color {
    if is_dark(ui) { Color::srgb(0x2b2b2b) } else { ui.t.card_border }
}

pub(crate) fn group_title(ui: &Ui, title: &str) -> El {
    text(title.to_owned()).font(GROUP).color(ui.t.text_secondary).px(2.0)
}

pub(crate) fn card_with(ui: &Ui, rows: Vec<El>, footer: Option<El>) -> El {
    // A growth stack lets rows that arrive or leave (setup warnings, saved shows) expand or
    // collapse their own height while the rows below slide smoothly from where they were.
    let mut card = col().w_full().radius(12.0).clip_rounded(12.0)
        .growth(GrowthSpec::default())
        .fill(card_fill(ui)).border(1.0, card_border(ui));
    for (i, child) in rows.into_iter().chain(footer.into_iter()).enumerate() {
        if i > 0 {
            // Key each divider to the row it precedes: rows appended or removed later (saved
            // shows, setup warnings) keep their dividers attached instead of reusing a divider
            // at a shifted index.
            let key = match child.key_ref() {
                Some(k) => format!("card-divider/{k}"),
                None => format!("card-divider/unkeyed/{i}"),
            };
            card = card.child(card_divider(ui).key(key));
        }
        card = card.child(child);
    }
    card
}

pub(crate) fn grouped(ui: &Ui, title: &str, rows: Vec<El>, footer: Option<El>) -> El {
    col().w_full().gap(8.0)
        .child(group_title(ui, title).key(format!("settings/group/{title}")))
        .child(card_with(ui, rows, footer))
}

pub(crate) fn setting_row_padded(ui: &Ui, key: impl Into<String>, title: &str, detail: &str, control: Option<El>, pb: f32) -> El {
    let t = &ui.t;
    let key: String = key.into();
    let mut copy = col().gap(4.0).grow(1.0).shrink().min_w(0.0)
        .child(text(title.to_owned()).font(ROW_TEXT).color(t.text).wrap());
    if !detail.is_empty() {
        copy = copy.child(text(detail.to_owned()).font(ROW_TEXT).color(t.text_secondary).wrap());
    }
    let mut r = row().key(key).w_full().px(CARD_PX).pt(15.0).pb(pb).gap(16.0).items_center().child(copy);
    if let Some(control) = control { r = r.child(control); }
    r
}

pub(crate) fn setting_row(ui: &Ui, key: impl Into<String>, title: &str, detail: &str, control: Option<El>) -> El {
    setting_row_padded(ui, key, title, detail, control, 15.0)
}

pub(crate) fn toggle_row(
    ui: &Ui, key: impl Into<String>, toggle_key: impl Into<String>,
    title: &str, detail: &str, on: bool,
    toggle: impl Fn(&mut State, bool) + 'static,
) -> El {
    let mut control = switch::switch(ui, toggle_key, on, title, toggle);
    if !detail.is_empty() { control = control.description(detail.to_owned()); }
    setting_row(ui, key, title, detail, Some(control))
}

/// A toggle setting with an optional server-setup hint kept inside the same card item, directly
/// below its description with a small gap and no divider. The outer key stays on the item across
/// hint appear/disappear so the card dividers and rows below slide instead of cross-fading.
pub(crate) fn toggle_row_with_hint(
    ui: &Ui, key: impl Into<String>, toggle_key: impl Into<String>,
    title: &str, detail: &str, on: bool,
    toggle: impl Fn(&mut State, bool) + 'static, hint: Option<El>,
) -> El {
    let key: String = key.into();
    let mut control = switch::switch(ui, toggle_key, on, title, toggle);
    if !detail.is_empty() { control = control.description(detail.to_owned()); }
    let row = setting_row_padded(ui, format!("{key}/row"), title, detail, Some(control), 0.0);
    col().key(key).w_full().pb(15.0).child(row).children(hint)
}

pub(crate) fn action_link(
    _ui: &Ui, key: impl Into<String>, label: &str, color: Color,
    press: impl Fn(&mut State, &mut Tx) + 'static,
) -> El {
    let key = key.into();
    text(label.to_owned()).key(key).role("button").label(label.to_owned()).focusable(true)
        .font(ACTION).color(color).cursor(rune::Cursor::Pointer).hover_brightness(1.25)
        .on_press(press)
}

fn saved_shows_control(ui: &Ui, open: bool) -> El {
    let ink = ui.accent();
    row().key("settings/subtitles/saved-shows/control").role("button")
        .label(if open { "Hide saved shows" } else { "Show saved shows" }).expanded(open).focusable(true)
        .h(32.0).min_w(112.0).pl(11.0).pr(10.0).gap(5.0).items_center().justify_end().radius(8.0)
        .cursor(rune::Cursor::Pointer).hover_brightness(1.25).press_brightness(1.1)
        .on_press(|s: &mut State, tx: &mut Tx| {
            s.settings.saved_open = !s.settings.saved_open;
            s.settings.confirm_forget_all = false;
            if s.settings.saved_open { refresh_saved_names(s); }
            tx.animated();
        })
        .child(text(if open { "Hide" } else { "Show" }).font(ACTION).color(ink).shrink().min_w(0.0).truncate())
        .child(icon(&icons::CHEVRON_DOWN, 12.0).key("settings/subtitles/saved-shows/chevron")
            .motion(if ui.reduced { Spring::NONE } else { Spring::new(0.16, 0.0) })
            .icon_rotation(if open { std::f32::consts::PI } else { 0.0 })
            .color(ink).a11y_hidden())
}

pub(crate) fn select_control(
    ui: &Ui, key: impl Into<String>, title: &'static str, current: String,
    items: Vec<popover::Item>,
) -> El {
    let t = &ui.t;
    let key = key.into();
    let anchor_key = key.clone();
    row().key(key).role("button").label(format!("{title}: {current}")).has_popup(HasPopup::Menu).focusable(true)
        .h(32.0).min_w(190.0).max_w(230.0).pl(11.0).pr(10.0).gap(10.0).items_center().radius(8.0)
        .fill(select_fill(ui)).border(1.0, select_border(ui)).hover_fill(t.control_off)
        .cursor(rune::Cursor::Pointer)
        .on_press(move |s: &mut State, tx: &mut Tx| {
            let menu = popover::Menu::new(title, 210.0,
                popover::Anchor::Element { key: anchor_key.clone(), side: Side::Bottom, align: Align::End },
                items.clone());
            crate::menu::open(s, menu, crate::menu::Action::SettingsPick, tx);
        })
        .child(text(current).font(CONTROL).color(t.text).grow(1.0).shrink().min_w(0.0).truncate())
        .child(icon(&icons::CHEVRON_DOWN, 12.0).color(t.text_secondary).a11y_hidden())
}

/// A setup hint under its setting's copy (same inset, no divider above it). Its host setting
/// row is a growth-stack row, so the warning's short fade plays while the row expands/collapses
/// and the rows below slide from where they were.
pub(crate) fn warning_block(_ui: &Ui, key: &'static str, content: El) -> El {
    row().key(key).w_full().px(CARD_PX).pt(4.0).items_center()
        .transition(Transition::opacity().springs(crate::view::springs()))
        .child(col().w_full().grow(1.0).shrink().min_w(0.0).child(content))
}

/// Picked from a Settings select menu (quality, skip lengths, subtitle size/position).
pub fn pick_menu(s: &mut State, id: &str, tx: &mut Tx) {
    #[cfg(target_os = "ios")]
    {
        let _ = (s, id, tx);
        return;
    }
    #[cfg(not(target_os = "ios"))]
    {
    if let Some(rest) = id.strip_prefix("admin\u{1f}") {
        crate::admin::pick_menu(s, rest, tx);
        return;
    }
    let Some((kind, value)) = id.split_once(':') else { return };
    match kind {
        "quality" => if let Ok(n) = value.parse::<u32>() {
            crate::playback::set_prefs(s, |p| p.quality = n);
        },
        "skipback" => if let Ok(n) = value.parse::<u32>() {
            crate::playback::set_prefs(s, |p| p.skip_back = n);
        },
        "skipforward" => if let Ok(n) = value.parse::<u32>() {
            crate::playback::set_prefs(s, |p| p.skip_forward = n);
        },
        "recaps" => if let Some(mode) = crate::skip_segments::RecapMode::from_id(value) {
            crate::playback::set_prefs(s, |p| p.recap_mode = Some(mode));
            after_skip_toggle(s);
        },
        "subsize" => if let Ok(x) = value.parse::<f64>() {
            crate::playback::set_prefs(s, |p| p.sub_scale = x);
        },
        "subpos" => if let Ok(n) = value.parse::<u32>() {
            crate::playback::set_prefs(s, |p| p.sub_pos = n);
        },
        _ => return,
    }
    tx.animated();
    }
}

// ── Profile ─────────────────────────────────────────────────────────────────────────

fn profile_section(s: &State, ui: &Ui) -> El {
    let t = &ui.t;
    let Some(session) = &s.session else {
        return col().w_full().gap(10.0)
            .child(text("No account is signed in.").font(BODY).color(t.text))
            .child(text("Sign in to a server to see your profile here.").font(BODY).color(t.text_secondary).wrap());
    };
    let server = s.profiles.current();
    let profile = server.and_then(|v| v.get(&session.user_id));
    let mut identity = row().key("settings/profile/identity").w_full().px(CARD_PX).py(15.0).gap(16.0).items_center();
    if let (Some(profile), Some(server)) = (profile, server) {
        identity = identity.child(profiles::avatar_for(s, ui, profile, &server.url, 44.0).key("settings/profile/avatar"));
    }
    identity = identity
        .child(col().key("settings/profile/copy").gap(4.0).grow(1.0).shrink().min_w(0.0)
            .child(text(session.user_name.as_str()).font(ROW_TEXT).color(t.text).wrap())
            .child(text(format!("Signed in to {} · {}", session.server_name, session.server))
                .font(ROW_TEXT).color(t.text_secondary).wrap()));

    let name = session.user_name.clone();
    let server_name = session.server_name.clone();
    let user_id = session.user_id.clone();
    let sign_out = action_link(ui, "settings/profile/sign-out-action", "Sign out", ui.danger(),
        move |s: &mut State, tx: &mut Tx| {
            crate::profiles::sign_out(s, &user_id, Some(tx));
        });
    let session_group = grouped(ui, "Session", vec![
        setting_row(ui, "settings/profile/sign-out", "Sign out this account",
            &format!("Sign out {name} on {server_name}. You'll need to sign in again to use it."),
            Some(sign_out)),
    ], None);
    col().w_full().gap(20.0)
        .child(grouped(ui, "Profile", vec![identity], None))
        .child(session_group)
}

// ── Playback ────────────────────────────────────────────────────────────────────────

#[cfg(not(target_os = "ios"))]
fn quality_items(prefs: crate::playback::Prefs) -> Vec<popover::Item> {
    crate::playback::QUALITIES.iter().map(|q| {
        popover::Item::new(format!("quality:{}", q.bits), q.name.to_string()).checked(prefs.quality == q.bits)
    }).collect()
}

#[cfg(not(target_os = "ios"))]
fn skip_items(prefix: &str, selected: u32) -> Vec<popover::Item> {
    crate::playback::SKIPS.iter().map(|n| {
        popover::Item::new(format!("{prefix}:{n}"), format!("{n} seconds")).checked(selected == *n)
    }).collect()
}

#[cfg(not(target_os = "ios"))]
fn playback_section(s: &State, ui: &Ui) -> El {
    let prefs = crate::playback::prefs();
    let quality = crate::playback::quality(prefs.quality);
    let quality_select = select_control(ui, "settings/playback/select/quality", "Streaming quality",
        quality.name.to_string(), quality_items(prefs));
    let back_select = select_control(ui, "settings/playback/select/skip-back", "Skip back",
        format!("{} seconds", prefs.skip_back), skip_items("skipback", prefs.skip_back));
    let fwd_select = select_control(ui, "settings/playback/select/skip-forward", "Skip forward",
        format!("{} seconds", prefs.skip_forward), skip_items("skipforward", prefs.skip_forward));

    let controls = grouped(ui, "Quality & controls", vec![
        setting_row(ui, "settings/playback/quality", "Streaming quality",
            "Upper limit for streams from the server. Auto plays the original, uncapped.", Some(quality_select)),
        setting_row(ui, "settings/playback/skip-back", "Skip back",
            "How far the left arrow key and skip button jump back.", Some(back_select)),
        setting_row(ui, "settings/playback/skip-forward", "Skip forward",
            "How far the right arrow key and skip button jump ahead.", Some(fwd_select)),
        toggle_row(ui, "settings/playback/sleep-timer", "settings/playback/toggle/sleep-timer",
            "Sleep timer", "Show a sleep timer in the player menu to pause playback after a set time.",
            prefs.sleep_timer, |s, on| crate::playback::set_prefs(s, |p| p.sleep_timer = on)),
    ], None);

    let recap_mode = prefs.recap_mode();
    let recap_items = [crate::skip_segments::RecapMode::Off, crate::skip_segments::RecapMode::Button,
        crate::skip_segments::RecapMode::Auto].into_iter()
        .map(|mode| popover::Item::new(format!("recaps:{}", mode.id()), mode.label().to_string()).checked(recap_mode == mode))
        .collect();
    let recap_select = select_control(ui, "settings/playback/select/recaps", "Recaps & previews",
        recap_mode.label().to_string(), recap_items);
    let recap_warning = (recap_mode != crate::skip_segments::RecapMode::Off && s.settings.skip_hint == Some(true)).then(|| {
        let warning = ui.k.c.warning.fg;
        warning_block(ui, "settings/playback/hint/recaps",
            skip_hint_widget(ui, crate::skip_segments::NO_RECAPS_HINT, warning))
    });
    let recap_row = setting_row_padded(ui, "settings/playback/recaps/row", "Recaps & previews",
        "What to do when a “Previously on…” recap or an end-of-episode preview starts.", Some(recap_select), 0.0);
    let recap_setting = col().key("settings/playback/recaps").w_full().pb(15.0)
        .child(recap_row).children(recap_warning);

    let skip_warning = ((prefs.auto_skip_intro || prefs.play_next_on_credits) && s.settings.skip_hint == Some(true)).then(|| {
        let warning = ui.k.c.warning.fg;
        warning_block(ui, "settings/playback/hint/skip", skip_hint_widget(ui, crate::skip_segments::NO_SEGMENTS_HINT, warning))
    });
    let skip_rows = vec![
        toggle_row(ui, "settings/playback/auto-skip-intro", "settings/playback/toggle/auto-skip-intro",
            "Auto-skip intros", "Jump past the intro as soon as it starts.", prefs.auto_skip_intro,
            |s, on| {
                crate::playback::set_prefs(s, |p| p.auto_skip_intro = on);
                after_skip_toggle(s);
            }),
        recap_setting,
        toggle_row_with_hint(ui, "settings/playback/play-next-on-credits", "settings/playback/toggle/play-next-on-credits",
            "Play next episode after credits", "Start the next episode when the credits roll, after a short countdown.",
            prefs.play_next_on_credits,
            |s, on| {
                crate::playback::set_prefs(s, |p| p.play_next_on_credits = on);
                after_skip_toggle(s);
            }, skip_warning),
    ];
    let skip_group = grouped(ui, "Skip segments", skip_rows, None);

    let trick_warning = (crate::trickplay::previews_enabled(s) && s.settings.trickplay_hint == Some(true)).then(|| {
        let warning = ui.k.c.warning.fg;
        warning_block(ui, "settings/playback/hint/trickplay",
            text(crate::trickplay::NO_TRICKPLAY_HINT).font(SMALL).color(warning).wrap())
    });
    let trick_rows = vec![
        toggle_row(ui, "settings/playback/scrub-previews", "settings/playback/toggle/scrub-previews",
            "Show scrub thumbnails", "Show trickplay previews while scrubbing; needs previews generated on the server.",
            prefs.show_scrub_previews(),
            |s, on| {
                crate::playback::set_prefs(s, |p| p.scrub_previews = Some(on));
                after_trickplay_toggle(s);
            }),
        toggle_row_with_hint(ui, "settings/playback/chapter-marks", "settings/playback/toggle/chapter-marks",
            "Show chapter marks", "Mark chapters on the timeline and let you jump between them.",
            prefs.show_chapter_marks(),
            |s, on| {
                crate::playback::set_prefs(s, |p| p.chapter_marks = Some(on));
                after_trickplay_toggle(s);
            }, trick_warning),
    ];
    let trick_group = grouped(ui, "Scrub previews & chapters", trick_rows, None);

    col().w_full().gap(20.0)
        .child(controls)
        .child(skip_group)
        .child(trick_group)
}

#[cfg(target_os = "ios")]
fn playback_section(_s: &State, ui: &Ui) -> El {
    unavailable_page(ui)
}

#[cfg(not(target_os = "ios"))]
fn after_skip_toggle(s: &mut State) {
    let prefs = crate::playback::prefs();
    if prefs.skip_active() { crate::skip_segments::refresh_server_hint(s); }
    else { s.settings.skip_hint = None; }
}

#[cfg(not(target_os = "ios"))]
fn after_trickplay_toggle(s: &mut State) {
    let prefs = crate::playback::prefs();
    if prefs.show_scrub_previews() { crate::trickplay::refresh_server_hint(s); }
    else {
        s.settings.trickplay_hint = None;
        #[cfg(not(any(target_arch = "wasm32", target_os = "ios")))]
        crate::local_trickplay::cancel();
    }
}

/// The Skip segments warning with its trailing install-guide link in the accent colour.
fn skip_hint_widget(ui: &Ui, hint: &'static str, warning: Color) -> El {
    let label = crate::skip_segments::INSTALL_LABEL;
    let url = crate::skip_segments::INSTALL_URL;
    let start = hint.rfind(label).unwrap_or(hint.len());
    let span = Span::new(start, start + label.len()).color(ui.accent()).underline(ui.accent());
    rich(hint, vec![span]).font(SMALL).color(warning).wrap()
        .focus_visible_within_ring(1.5, 2.0, ui.accent())
        .link(Link::new(start..start + label.len(), url).href(url))
        .on_link(|_: &mut State, url: &str, tx: &mut Tx| { let _ = tx.open_url(url); })
}

/// The Subtitle search warning: the provider/plugin install guide link, or the permission note.
fn subtitle_hint_widget(ui: &Ui, setup: crate::subtitle_search::ServerSetup) -> El {
    let warning = ui.k.c.warning.fg;
    match setup {
        crate::subtitle_search::ServerSetup::NoProvider => {
            let hint = crate::subtitle_search::NO_PROVIDER_HINT;
            let label = crate::subtitle_search::INSTALL_LABEL;
            let url = crate::subtitle_search::INSTALL_URL;
            let start = hint.rfind(label).unwrap_or(hint.len());
            let span = Span::new(start, start + label.len()).color(ui.accent()).underline(ui.accent());
            rich(hint, vec![span]).font(SMALL).color(warning).wrap()
                .focus_within_ring(1.5, 2.0, ui.accent())
                .link(Link::new(start..start + label.len(), url).href(url))
                .on_link(|_: &mut State, url: &str, tx: &mut Tx| { let _ = tx.open_url(url); })
        }
        _ => text(crate::subtitle_search::NO_PERMISSION_HINT).font(SMALL).color(warning).wrap(),
    }
}

// ── Subtitles & Audio ──────────────────────────────────────────────────────────────

#[cfg(not(target_os = "ios"))]
fn subtitles_section(s: &State, ui: &Ui) -> El {
    let prefs = crate::playback::prefs();
    let mut groups: Vec<El> = Vec::new();

    #[cfg(not(target_arch = "wasm32"))]
    {
        let sizes = [(0.75, "Small"), (1.0, "Normal"), (1.25, "Large"), (1.5, "Extra Large")];
        let size_item = |(v, name): (f64, &str)| {
            let checked = (v - prefs.sub_scale).abs() < 0.01;
            popover::Item::new(format!("subsize:{v}"), name.to_string()).checked(checked)
        };
        let current_size = sizes.iter().copied().find(|(v, _)| (*v - prefs.sub_scale).abs() < 0.01).map(|(_, n)| n).unwrap_or("Normal");
        let size_select = select_control(ui, "settings/subtitles/select/size", "Subtitle size",
            current_size.to_string(), sizes.into_iter().map(size_item).collect());
        let places = [(100u32, "Bottom"), (92, "Raised"), (84, "Higher")];
        let place_item = |(v, name): (u32, &str)| {
            popover::Item::new(format!("subpos:{v}"), name.to_string()).checked(prefs.sub_pos == v)
        };
        let current_place = places.iter().copied().find(|(v, _)| *v == prefs.sub_pos).map(|(_, n)| n).unwrap_or("Bottom");
        let place_select = select_control(ui, "settings/subtitles/select/position", "Subtitle position",
            current_place.to_string(), places.into_iter().map(place_item).collect());
        let subtitle_rows = vec![
            setting_row(ui, "settings/subtitles/size", "Subtitle size",
                "Size of subtitles drawn by the player on this device.", Some(size_select)),
            setting_row(ui, "settings/subtitles/position", "Subtitle position",
                "Where subtitles sit on the video.", Some(place_select)),
        ];
        groups.push(grouped(ui, "Subtitle appearance", subtitle_rows, None));
    }
    let audio_rows = vec![
        toggle_row(ui, "settings/subtitles/dialogue-boost", "settings/subtitles/toggle/dialogue-boost",
            "Dialogue boost", "Lift speech and centre-channel dialogue over the rest of the mix.",
            prefs.dialogue_boost, |s, on| crate::playback::set_prefs(s, |p| p.dialogue_boost = on)),
        toggle_row(ui, "settings/subtitles/night-mode", "settings/subtitles/toggle/night-mode",
            "Night mode", "Compress loud moments and even out the volume for quiet listening.",
            prefs.night_mode, |s, on| crate::playback::set_prefs(s, |p| p.night_mode = on)),
    ];
    groups.push(grouped(ui, "Audio modes", audio_rows, None));

    let mut choice_rows = vec![
        toggle_row(ui, "settings/subtitles/remember-choices", "settings/subtitles/toggle/remember-choices",
            "Remember choices per show",
            "Keep your audio language, subtitles and speed for every episode of a show.",
            prefs.remember_choices(), |s, on| crate::playback::set_prefs(s, |p| p.remember_choices = Some(on))),
    ];
    let remembered = s.session.as_ref().map(crate::series_prefs::list).unwrap_or_default();
    let count = remembered.len();
    let saved_detail = if count == 0 {
        "None yet".to_string()
    } else {
        format!("{count} {} with saved choices", if count == 1 { "show" } else { "shows" })
    };
    let saved_control = (count > 0).then(|| saved_shows_control(ui, s.settings.saved_open));
    choice_rows.push(setting_row(ui, "settings/subtitles/saved-shows", "Saved shows", &saved_detail, saved_control));
    if count > 0 && s.settings.saved_open {
        for r in remembered {
            let key = r.key.clone();
            let session = s.session.clone();
            let forget = action_link(ui, format!("settings/subtitles/forget/{key}"), "Forget", ui.danger(),
                move |s: &mut State, tx: &mut Tx| {
                    if let Some(session) = &session { crate::series_prefs::forget(session, &key); }
                    if s.session.as_ref().map(crate::series_prefs::list).unwrap_or_default().is_empty() {
                        s.settings.saved_open = false;
                        s.settings.confirm_forget_all = false;
                    }
                    tx.animated();
                });
            choice_rows.push(setting_row(ui, format!("settings/subtitles/remembered/{}", r.key),
                &r.title, &r.summary, Some(forget)));
        }
        let forget_all = action_link(ui, "settings/subtitles/forget-all", "Forget all", ui.danger(),
            |s: &mut State, tx: &mut Tx| {
                s.settings.confirm_forget_all = true;
                tx.focus_when_shown("settings/subtitles/forget-all-confirm/cancel", false);
            });
        choice_rows.push(row().key("settings/subtitles/forget-all-row").w_full().px(CARD_PX).py(12.0)
            .items_center().justify_end().child(forget_all));
    }
    groups.push(grouped(ui, "Per-show choices", choice_rows, None));

    col().w_full().gap(20.0).children(groups)
}

#[cfg(target_os = "ios")]
fn subtitles_section(_s: &State, ui: &Ui) -> El {
    unavailable_page(ui)
}

// ── Downloads ───────────────────────────────────────────────────────────────────────

#[cfg(not(any(target_arch = "wasm32", target_os = "ios")))]
fn downloads_section(s: &State, ui: &Ui) -> El {
    let t = &ui.t;
    let folder = crate::downloads::folder();
    let path = folder.display().to_string();
    let count = s.dl.entries.len();
    let used = crate::downloads::size(s.dl.disk_bytes());
    let summary = if count == 0 {
        "Nothing downloaded yet.".to_string()
    } else {
        format!("{count} {} · {used} on this Mac", if count == 1 { "item" } else { "items" })
    };
    let location = setting_row(ui, "settings/downloads/location", "Download location",
        &path,
        Some(action_link(ui, "settings/downloads/open-folder", "Open in Finder", ui.accent(),
            |_: &mut State, _: &mut Tx| crate::downloads::reveal_in_finder())));
    let storage = setting_row(ui, "settings/downloads/storage", "Storage used",
        &summary,
        Some(action_link(ui, "settings/downloads/open-page", "Open Downloads", ui.accent(),
            |s: &mut State, tx: &mut Tx| {
                close(s);
                crate::open_tab(s, crate::Tab::Downloads);
                tx.animated();
            })));
    col().w_full().gap(20.0)
        .child(grouped(ui, "Downloads", vec![location, storage], None))
        .child(text("Movies and episodes downloaded on this Mac play without the server. Deleting a download removes its files from here.").font(SMALL).color(t.text_secondary).wrap())
}

#[cfg(any(target_arch = "wasm32", target_os = "ios"))]
fn downloads_content(_s: &State, ui: &Ui) -> El {
    unavailable_page(ui)
}
#[cfg(not(any(target_arch = "wasm32", target_os = "ios")))]
fn downloads_content(s: &State, ui: &Ui) -> El {
    downloads_section(s, ui)
}

// ── Storage & Cache ─────────────────────────────────────────────────────────────────

fn storage_section(s: &State, ui: &Ui) -> El {
    let detail = if s.settings.cache_cleared {
        "Cleared. Downloaded artwork and cached server responses will be fetched again as you browse."
    } else {
        "Clear downloaded artwork and cached server data. Servers, accounts, downloads and settings stay."
    };
    let clear = action_link(ui, "settings/storage/clear", "Clear Cache", ui.accent(),
        |s: &mut State, tx: &mut Tx| {
            crate::clear_caches(s);
            s.settings.cache_cleared = true;
            tx.animated();
        });
    grouped(ui, "Cache", vec![
        setting_row(ui, "settings/storage/cache", "Image and API cache", detail, Some(clear)),
    ], None)
}

// ── Updates ─────────────────────────────────────────────────────────────────────────

#[cfg(not(any(target_arch = "wasm32", target_os = "ios")))]
fn updates_section(s: &State, ui: &Ui) -> El {
    let available = crate::update::enabled();
    let working = s.updates.working();
    let ready = matches!(s.updates.state, crate::update::Check::Ready(_));
    let checking = matches!(s.updates.state, crate::update::Check::Checking
        | crate::update::Check::Downloading { .. } | crate::update::Check::Restarting(_));
    let mut detail = if available {
        "Check GitHub Releases for a newer version of Splice.".to_string()
    } else {
        "No update feed is configured for this build.".to_string()
    };
    if available && !matches!(s.updates.state, crate::update::Check::Idle) {
        detail.push(' ');
        detail.push_str(&s.updates.info());
    }
    if let Some(note) = &s.updates.restart_note {
        detail.push(' ');
        detail.push_str(note);
    }
    let control = if available && !working {
        let label = if ready { "Restart to update" } else { "Check Now" };
        Some(action_link(ui, "settings/updates/check", label, ui.accent(), move |s: &mut State, tx: &mut Tx| {
            if ready { crate::update::install(s, tx); } else { crate::update::check(s, tx); }
        }))
    } else if checking {
        Some(text("Working…").key("settings/updates/working").font(ACTION).color(ui.t.text_secondary))
    } else {
        None
    };
    let auto_hint = s.updates.auto_note.as_ref().map(|note| {
        row().key("settings/updates/auto-note-row").w_full().px(CARD_PX).pb(12.0)
            .child(text(note.clone()).key("settings/updates/auto-note").font(SMALL).color(ui.t.text_secondary).wrap())
    });
    let mut rows = Vec::new();
    if available {
        rows.push(toggle_row_with_hint(ui, "settings/updates/auto", "settings/updates/auto/toggle",
            "Update automatically",
            "Check for updates when Splice opens, download them in the background, and install them the next time Splice starts.",
            s.updates.automatic,
            |s: &mut State, on: bool| crate::update::set_automatic(s, on),
            auto_hint));
    }
    rows.extend([
        setting_row(ui, "settings/updates/version", "Current version",
            &about_version(), None),
        setting_row(ui, "settings/updates/check-row", "Check for updates",
            &detail, control),
        setting_row(ui, "settings/updates/whats-new", "What's new",
            "Read the release notes for this version.",
            Some(action_link(ui, "settings/updates/whats-new/open", "Open", ui.accent(),
                |s: &mut State, _: &mut Tx| crate::changelog::open(s)))),
    ]);
    grouped(ui, "Updates", rows, None)
}

#[cfg(any(target_arch = "wasm32", target_os = "ios"))]
fn updates_content(_s: &State, ui: &Ui) -> El {
    unavailable_page(ui)
}
#[cfg(not(any(target_arch = "wasm32", target_os = "ios")))]
fn updates_content(s: &State, ui: &Ui) -> El {
    updates_section(s, ui)
}

#[cfg(any(target_arch = "wasm32", target_os = "ios"))]
fn unavailable_page(ui: &Ui) -> El {
    text("This page isn't available on this platform.").font(BODY).color(ui.t.text_secondary).wrap()
}

// ── Labs ────────────────────────────────────────────────────────────────────────────

fn labs_section(s: &State, ui: &Ui) -> El {
    let t = &ui.t;
    let available: Vec<labs::Lab> = labs::Lab::ALL.into_iter().filter(|lab| lab.available()).collect();
    if available.is_empty() {
        return col().w_full()
            .child(text("No labs are available on this platform.").font(BODY).color(t.text_secondary));
    }
    let mut rows: Vec<El> = Vec::new();
    for lab in available {
        let on = labs::enabled(s, lab);
        let hint = match lab {
            labs::Lab::SubtitleSearch if on => {
                s.settings.subtitle_hint.filter(|h| h.warns())
                    .map(|h| warning_block(ui, "settings/labs/hint/subtitle-search", subtitle_hint_widget(ui, h)))
            }
            labs::Lab::WatchStats if on && s.settings.reporting_hint == Some(true) => Some(warning_block(
                ui, "labs/hint/watch-stats", crate::watch_stats::labs_hint_widget(ui))),
            _ => None,
        };
        rows.push(toggle_row_with_hint(ui, format!("labs/{}", lab.id()), format!("labs/toggle/{}", lab.id()),
            lab.title(), lab.description(), on,
            move |s: &mut State, on: bool| {
                labs::set(s, lab, on);
                if lab == labs::Lab::SubtitleSearch {
                    if on { crate::subtitle_search::refresh_server_hint(s); }
                    else { s.settings.subtitle_hint = None; }
                }
                if lab == labs::Lab::WatchStats {
                    if on { crate::watch_stats::refresh_server_hint(s); }
                    else { s.settings.reporting_hint = None; }
                }
            }, hint));
    }
    grouped(ui, "Experimental", rows, None)
}

// ── About ───────────────────────────────────────────────────────────────────────────

fn about_page(s: &State, ui: &Ui) -> El {
    col().w_full().h_full().scroll(ScrollSpec::default())
        .child(about(s, ui).w_full().padding(36.0).pt(56.0).pb(72.0))
}

/// OpenCode's restraint, not its copy: one body size, primary versus muted ink, and only the
/// things the app can actually say about itself. No heading, no buttons, no accent links.
fn about(s: &State, ui: &Ui) -> El {
    let t = &ui.t;
    let mut c = col().w_full().items_center().gap(16.0);
    // A modest app icon, decoded once in `run_app`'s setup; a quiet rounded square stands in
    // until it lands (or if it never does).
    match &s.app_icon {
        Some(img) if img.is_ready() => c = c.child(el().size(72.0, 72.0).pixels_fit(img.pixels(), SurfaceFit::Fill).a11y_hidden()),
        _ => c = c.child(el().size(72.0, 72.0).radius(16.0).fill(t.control_off).a11y_hidden()),
    }
    c = c.child(text(about_version()).font(BODY).color(t.text))
        .child(text("Released under the MIT License").font(BODY).color(t.text_secondary))
        .child(text("A minimal Jellyfin client").font(BODY).color(t.text_secondary))
        .child(link_line(ui, "Built with Rune", RUNE_URL))
        .child(link_line(ui, "splice.leomindlin.xyz", WEBSITE_URL));
    c = c.child(text("Third-party notices").key("settings/about/notices")
        .role("link").label("Third-party notices").help("Show third-party notices").focusable(true)
        .font(BODY).color(t.text_secondary).cursor(rune::Cursor::Pointer).hover_brightness(1.25)
        .on_press(|s: &mut State, tx: &mut Tx| {
            s.settings.notices = true;
            tx.focus_when_shown("settings/notices", false);
        }));
    c.child(text("© 2026 Léo Mindlin").font(BODY).color(t.text_secondary))
}

/// `Splice 0.3.0 (51953e5)`; a dev build names the branch and commit it came from instead.
fn about_version() -> String {
    let name = crate::edition::DISPLAY_NAME;
    let version = env!("CARGO_PKG_VERSION");
    let stamp = if crate::edition::DEV && !crate::edition::DEV_BUILD.is_empty() {
        crate::edition::DEV_BUILD.to_owned()
    } else {
        option_env!("SPLICE_GIT_COMMIT").unwrap_or("").to_owned()
    };
    if stamp.is_empty() { format!("{name} {version}") } else { format!("{name} {version} ({stamp})") }
}

fn link_line(ui: &Ui, label: &'static str, url: &'static str) -> El {
    text(label).role("link").label(label).help(url).focusable(true)
        .font(BODY).color(ui.t.text_secondary).cursor(rune::Cursor::Pointer).hover_brightness(1.25)
        .on_press(move |_: &mut State, tx: &mut Tx| { let _ = tx.open_url(url); })
}

fn close_notices(s: &mut State, tx: &mut Tx) {
    s.settings.notices = false;
    tx.focus_when_shown("settings/about/notices", false);
}

/// The third-party notices dialog, drawn into the window's overlay layer. Renders the complete
/// generated notice document for this edition as structured text: proportional sans headings and
/// prose, compact component entries, neat lists, and the full licence texts in a monospace block.
pub fn dialog(s: &State, ui: &Ui, layer: &mut Vec<El>) {
    forget_all_dialog(s, ui, layer);
    crate::admin::dialog(s, ui, layer);
    if !s.settings.notices { return; }
    use crate::notices::Kind;
    let t = &ui.t;
    let heading = TextStyle::new(14.0, 600.0).lh(20.0);
    let subheading = TextStyle::new(12.5, 600.0).lh(17.5);
    let prose = TextStyle::new(12.5, 400.0).lh(19.0);
    let entry_title = TextStyle::new(12.5, 400.0).lh(18.0);
    let entry_meta = TextStyle::new(11.5, 400.0).lh(17.0);
    let list = TextStyle::new(12.5, 400.0).lh(19.0);
    let licence = TextStyle::new(11.0, 400.0).lh(16.5).mono();
    let sel = t.text.alpha(0.22);
    let mut body = col().w_full();
    let mut prev: Option<Kind> = None;
    for block in crate::notices::blocks() {
        let top = match block.kind {
            Kind::Heading => if prev.is_none() { 0.0 } else { 16.0 },
            Kind::Subheading => if matches!(prev, Some(Kind::Heading)) { 8.0 } else { 14.0 },
            Kind::Prose => if matches!(prev, Some(Kind::NumberedList | Kind::Bullets)) { 4.0 } else { 8.0 },
            Kind::Entry => 10.0,
            Kind::NumberedList | Kind::Bullets => 4.0,
            Kind::Licence => if matches!(prev, Some(Kind::Licence)) { 0.0 } else { 8.0 },
        };
        match block.kind {
            Kind::Heading => {
                body = body.child(text(block.text.clone()).font(heading).color(t.text).wrap()
                    .selectable(true).selection_color(sel).mt(top));
            }
            Kind::Subheading => {
                body = body.child(text(block.text.clone()).font(subheading).color(t.text).wrap()
                    .selectable(true).selection_color(sel).mt(top));
            }
            Kind::Prose => {
                body = body.child(text(block.text.clone()).font(prose).color(t.text_secondary).wrap()
                    .selectable(true).selection_color(sel).mt(top));
            }
            Kind::Entry => {
                let (title, details) = block.text.split_once('\n').unwrap_or((block.text.as_str(), ""));
                let mut entry = col().w_full().gap(2.0).mt(top)
                    .child(text(title.to_owned()).font(entry_title).color(t.text).wrap()
                        .selectable(true).selection_color(sel));
                if !details.is_empty() {
                    entry = entry.child(text(details.to_owned()).font(entry_meta).color(t.text_secondary).wrap()
                        .selectable(true).selection_color(sel));
                }
                body = body.child(entry);
            }
            Kind::NumberedList => {
                let mut items = col().w_full().gap(2.0).mt(top).pl(4.0);
                for line in block.text.lines() {
                    let (num, label) = line.split_once(' ').unwrap_or(("", line));
                    items = items.child(row().w_full().gap(6.0).items_start()
                        .child(text(num.to_owned()).font(list).color(t.text_secondary.alpha(0.85)).w(20.0)
                            .selectable(true).selection_color(sel))
                        .child(text(label.to_owned()).font(list).color(t.text_secondary).wrap()
                            .grow(1.0).shrink().min_w(0.0).selectable(true).selection_color(sel)));
                }
                body = body.child(items);
            }
            Kind::Bullets => {
                let mut parsed: Vec<(String, Vec<String>)> = Vec::new();
                for line in block.text.lines() {
                    if let Some(rest) = line.strip_prefix("- ") {
                        parsed.push((rest.trim().to_owned(), Vec::new()));
                    } else if let Some(last) = parsed.last_mut() {
                        last.1.push(line.trim().to_owned());
                    }
                }
                let mut items = col().w_full().gap(8.0).mt(top).pl(2.0);
                for (title, details) in parsed {
                    let mut text_col = col().gap(1.0).grow(1.0).shrink().min_w(0.0)
                        .child(text(title).font(entry_title).color(t.text).wrap()
                            .selectable(true).selection_color(sel));
                    if !details.is_empty() {
                        text_col = text_col.child(text(details.join("\n")).font(entry_meta).color(t.text_secondary).wrap()
                            .selectable(true).selection_color(sel));
                    }
                    items = items.child(row().w_full().gap(8.0).items_start()
                        .child(text("•").font(list).color(t.text_secondary.alpha(0.85)))
                        .child(text_col));
                }
                body = body.child(items);
            }
            Kind::Licence => {
                body = body.child(text(block.text.clone()).font(licence).color(t.text_secondary).wrap()
                    .selectable(true).selection_color(sel).mt(top));
            }
        }
        prev = Some(block.kind);
    }
    if let Some(url) = crate::notices::WEB_NOTICES_URL {
        body = body.child(text("Open third-party-notices.txt").font(TextStyle::new(12.0, 500.0))
            .color(t.text).role("link").label("Open third-party-notices.txt").help(url).focusable(true)
            .cursor(rune::Cursor::Pointer).hover_brightness(1.25).mt(16.0)
            .on_press(move |_: &mut State, tx: &mut Tx| { let _ = tx.open_url(url); }));
    }
    layer.push(crate::dialog_modal::build(ui, crate::dialog_modal::Modal {
        key: "settings/notices",
        title: "Third-party notices".into(),
        subtitle: Some("Splice includes the following open source software.".into()),
        width: 920.0,
        max_height: ui.h * 0.78,
        body,
        footer: None,
        on_close: close_notices,
    }));
}

/// The Forget all confirmation, in the window's overlay layer (like the delete confirmations).
fn forget_all_dialog(s: &State, ui: &Ui, layer: &mut Vec<El>) {
    if !s.settings.confirm_forget_all { return; }
    use rune_kit_core::{Button, ButtonVariant, Dialog};
    let session = s.session.clone();
    let actions = row().w_full().padding(16.0).gap(8.0).justify_end()
        .child(Button::new("Cancel").variant(ButtonVariant::Ghost)
            .on_press(|s: &mut State| s.settings.confirm_forget_all = false)
            .build(&ui.k).key("settings/subtitles/forget-all-confirm/cancel"))
        .child(Button::new("Forget All").variant(ButtonVariant::Danger)
            .on_press(move |s: &mut State| {
                if let Some(session) = &session { crate::series_prefs::forget_all(session); }
                s.settings.confirm_forget_all = false;
                s.settings.saved_open = false;
            }).build(&ui.k).key("settings/subtitles/forget-all-confirm/forget"));
    Dialog::new("settings/subtitles/forget-all-confirm", "Forget all saved choices?")
        .description("This removes the saved audio, subtitle and speed choices for every show and movie on this account.")
        .width(420.0).fit().open(true)
        .on_close(|s: &mut State| s.settings.confirm_forget_all = false)
        .child(actions).build(&ui.k, layer);
}

// ── Accounts ────────────────────────────────────────────────────────────────────────

fn accounts_section(s: &State, ui: &Ui) -> El {
    let motion = if ui.reduced { Spring::NONE } else { rune::Spring::new(0.22, 0.0) };
    let mut cards = col().key("settings/accounts/cards").w_full().gap(14.0).motion(motion);
    for (i, server) in s.profiles.servers.iter().enumerate() { cards = cards.child(account_card(s, ui, i, server)); }
    if s.profiles.servers.is_empty() {
        cards = cards.child(text("No servers yet.").key("settings/accounts/empty").font(SMALL).color(ui.t.text_secondary));
    }
    let mut c = col().key("settings/accounts/body").w_full().gap(18.0).motion(motion);
    if s.servers.add_open { c = c.child(servers::add_form(s, ui)); }
    // The Servers section is one stable keyed node ahead of the keyed footer note. Without the
    // key, opening the add form at index 0 would move this unkeyed column to index 1, so Rune
    // would fade out the old heading/cards and fade in a new copy instead of sliding them down.
    let servers_section = col().key("settings/accounts/servers").w_full().gap(8.0)
        .child(group_title(ui, "Servers").key("settings/accounts/servers-heading"))
        .child(cards);
    c = c.child(servers_section);
    c.child(text("Each server keeps its own accounts.").key("settings/accounts/note").font(SMALL).color(ui.t.text_secondary))
}

fn account_card(s: &State, ui: &Ui, i: usize, server: &profiles::Server) -> El {
    let t = &ui.t;
    let current_server = s.profiles.current.as_deref() == Some(server.url.as_str());
    let me = s.session.as_ref().map(|x| x.user_id.as_str()).filter(|_| current_server);
    let head = servers::server_card(s, ui, i, server);
    let card_key = format!("settings/accounts/server/{}", server.url);
    // Rename / Edit URL / Remove replace the card's contents with their form. Keep the outer card
    // keyed across both states so the card itself stays mounted (and its neighbours slide) instead
    // of the card cross-fading out and a new form card fading in.
    let transient = s.servers.confirm_remove.as_deref() == Some(server.url.as_str())
        || s.servers.renaming.as_deref() == Some(server.url.as_str())
        || s.servers.editing_url.as_deref() == Some(server.url.as_str());
    if transient {
        return col().key(card_key).w_full()
            .radius(12.0).clip_rounded(12.0).fill(card_fill(ui)).border(1.0, card_border(ui))
            .child(head);
    }
    let mut card = col().key(card_key.clone()).w_full()
        .radius(12.0).clip_rounded(12.0).fill(card_fill(ui)).border(1.0, card_border(ui))
        .child(head);
    if server.list.is_empty() {
        card = card.child(text("No accounts signed in.").key(format!("{card_key}/empty")).font(SMALL).color(t.text_secondary).px(CARD_PX).pb(14.0));
    }
    for (i, p) in server.list.iter().enumerate() {
        if i == 0 { card = card.child(card_divider(ui).key(format!("{card_key}/divider/accounts"))); }
        card = card.child(account_row(s, ui, server, p, me == Some(p.user_id.as_str())));
    }
    card = card.child(card_divider(ui).key(format!("{card_key}/divider/add")));
    card.child(add_account_row(ui, server))
}

fn account_row(s: &State, ui: &Ui, server: &profiles::Server, p: &Profile, current: bool) -> El {
    let t = &ui.t;
    let url = server.url.clone();
    let id = p.user_id.clone();
    let mut actions = row().key(format!("settings/account/{}/actions/{}", url, id)).gap(12.0).items_center();
    if current {
        actions = actions.child(servers::current_badge(ui).key(format!("settings/account/{}/current/{}", url, id)));
    } else {
        let (u, uid) = (url.clone(), id.clone());
        actions = actions.child(text("Switch").key(format!("settings/account/{}/switch/{}", url, id))
            .role("link").label(format!("Switch to {}", p.name)).focusable(true).font(ACTION).color(ui.accent())
            .cursor(rune::Cursor::Pointer)
            .on_press(move |s: &mut State, tx: &mut Tx| profiles::switch_to_account(s, &u, &uid, Some(tx))));
    }
    let (u, uid) = (url.clone(), id.clone());
    actions = actions.child(text("Sign out").key(format!("settings/account/{}/sign-out/{}", url, id))
        .role("link").label(format!("Sign out {}", p.name)).focusable(true).font(ACTION).color(ui.danger())
        .cursor(rune::Cursor::Pointer)
        .on_press(move |s: &mut State, tx: &mut Tx| profiles::sign_out_on(s, &u, &uid, Some(tx))));
    row().key(format!("settings/account/{}/{}", url, id)).w_full().px(CARD_PX).py(10.0).gap(10.0).items_center()
        .child(profiles::avatar_for(s, ui, p, &server.url, 28.0))
        .child(text(p.name.as_str()).font(ROW_TEXT).color(t.text).grow(1.0).shrink().min_w(0.0).truncate())
        .child(actions)
}

fn add_account_row(ui: &Ui, server: &profiles::Server) -> El {
    let t = &ui.t;
    let url = server.url.clone();
    row().key(format!("settings/account/add/{}", server.url)).role("button")
        .label(format!("Add account on {}", server.name)).focusable(true)
        .w_full().px(CARD_PX).py(12.0).gap(8.0).items_center().cursor(rune::Cursor::Pointer)
        .hover_fill(t.control_off)
        .on_press(move |s: &mut State, tx: &mut Tx| profiles::add_on(s, &url, Some(tx)))
        .child(icon(&profiles::PLUS, 14.0).color(t.text_secondary).a11y_hidden())
        .child(text("Add account").font(ACTION).color(t.text_secondary))
}

// ── Scenes ──────────────────────────────────────────────────────────────────────────

/// A second server and a second profile on the test server, built in memory for the headless
/// scenes (nothing is written to `profiles.json`). The second server is the fake Jellyfin on
/// 18098 when one is running; its dot is honest either way.
pub fn seed_demo(s: &mut State) {
    let studio = "http://localhost:18097";
    if !s.profiles.servers.iter().any(|v| v.url == studio) {
        let profile = |id: &str, name: &str| Profile {
            user_id: id.into(), name: name.into(), image_tag: None,
            token: format!("demo-{id}"), device_id: "demo".into(),
        };
        s.profiles.servers.push(profiles::Server {
            url: studio.into(), name: "Studio Mac".into(),
            list: vec![profile("alex", "Alex Rivera"), profile("riley", "Riley Chen")],
            active: Some("alex".into()),
        });
    }
    let current_url = s.profiles.current.clone();
    if let Some(current) = s.profiles.servers.iter_mut().find(|v| Some(&v.url) == current_url.as_ref())
        && !current.list.iter().any(|p| p.user_id == "sam")
    {
        current.list.push(Profile {
            user_id: "sam".into(), name: "Sam Okafor".into(), image_tag: None,
            token: "demo-sam".into(), device_id: "demo".into(),
        });
    }
}

/// Opens a server card's "…" menu in a headless scene, where there is no pointer or animation.
pub fn open_servers_menu(s: &mut State, i: usize) {
    let Some(v) = s.profiles.servers.get(i) else { return };
    let (url, name) = (v.url.clone(), v.name.clone());
    servers::open_card_menu_headless(s, i, &url, &name);
}

/// A headless Playback demo with settings on (for comparing the page with its mock).
pub fn seed_playback_demo(s: &mut State) {
    #[cfg(not(target_os = "ios"))]
    {
        crate::playback::set_prefs(s, |p| {
            p.auto_skip_intro = true;
            p.scrub_previews = Some(true);
            p.chapter_marks = Some(true);
        });
    }
    #[cfg(target_os = "ios")]
    {
        let _ = s;
    }
    refresh_playback_hints(s);
}

/// A headless Playback scene where both server setup warnings are visible.
pub fn seed_playback_warnings(s: &mut State) {
    seed_playback_demo(s);
    s.settings.skip_hint = Some(true);
    s.settings.trickplay_hint = Some(true);
}
