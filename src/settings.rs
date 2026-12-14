//! The Settings screen.
//!
//! Settings fills the window under the main titlebar: a quiet sidebar with a search field and
//! grouped section rows on the left, and the picked section on the right. The main shell keeps
//! the titlebar, so its Back control and two-line title enter and leave exactly as a detail
//! page's do; only the Settings pane itself is replaced.
//!
//! About is the page this was built for: the icon, the running version, the licence and credits,
//! with third-party notices one click away. Accounts is the one server-management page: a card
//! per server with its accounts inside, the server "…" menu and Add server. The remaining rows
//! are honest placeholders.

use crate::icons;
use crate::labs;
use crate::popover;
use crate::profiles::{self, Profile};
use crate::servers;
use crate::switch;
use crate::view::{BODY, PAGE_TITLE, SMALL, STRONG, Ui};
use crate::{Screen, State};
use rune::tok::TextStyle;
use rune::{Color, El, Icon, ScrollSpec, SurfaceFit, TextEdit, Tx, col, el, icon, row, text, text_input};

/// The screen's key and its search field.
pub const PAGE: &str = "screen/settings";
pub const SEARCH: &str = "settings/search";

const SIDEBAR: f32 = 246.0;
/// The comfortable reading width of a section's content.
const CONTENT_W: f32 = 680.0;

const NAV: TextStyle = TextStyle::new(13.0, 450.0);
const NAV_ON: TextStyle = TextStyle::new(13.0, 550.0);
const GROUP: TextStyle = TextStyle::new(11.0, 600.0);
const LAB_TITLE: TextStyle = TextStyle::new(14.0, 500.0);

const RUNE_URL: &str = "https://github.com/anomalyco/rune";
const WEBSITE_URL: &str = "https://splice.leomindlin.xyz";

// ── Sections ────────────────────────────────────────────────────────────────────────

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Section { Labs, About, Accounts, Preferences, Appearance, Playback, Downloads, Shortcuts }

impl Section {
    fn key(self) -> &'static str {
        match self {
            Section::Labs => "labs",
            Section::About => "about",
            Section::Accounts => "accounts",
            Section::Preferences => "preferences",
            Section::Appearance => "appearance",
            Section::Playback => "playback",
            Section::Downloads => "downloads",
            Section::Shortcuts => "shortcuts",
        }
    }

    pub(crate) fn label(self) -> &'static str {
        match self {
            Section::Labs => "Labs",
            Section::About => "About",
            Section::Accounts => "Accounts",
            Section::Preferences => "Preferences",
            Section::Appearance => "Appearance",
            Section::Playback => "Playback",
            Section::Downloads => "Downloads",
            Section::Shortcuts => "Shortcuts",
        }
    }

    fn subtitle(self) -> &'static str {
        match self {
            Section::Labs => "Try experimental features",
            Section::About => "Version, credits and third-party notices.",
            Section::Accounts => "Servers and the people signed in on them.",
            Section::Preferences => "How Splice behaves.",
            Section::Appearance => "Colours, type and motion.",
            Section::Playback => "Player defaults, audio and subtitles.",
            Section::Downloads => "Storage and offline playback.",
            Section::Shortcuts => "Keys and gestures.",
        }
    }

    fn group(self) -> &'static str {
        match self {
            Section::Labs => "Help",
            Section::About => "App",
            Section::Accounts => "Connections",
            Section::Preferences | Section::Appearance | Section::Playback | Section::Downloads => "Preferences",
            Section::Shortcuts => "Help",
        }
    }

    fn icon(self) -> &'static Icon {
        match self {
            Section::Labs => &icons::FLASK,
            Section::About => &icons::INFO,
            Section::Accounts => &profiles::PEOPLE,
            Section::Preferences => &icons::SLIDERS,
            Section::Appearance => &icons::SUN,
            Section::Playback => &icons::PLAY,
            Section::Downloads => &icons::DOWNLOAD,
            Section::Shortcuts => &icons::KEYBOARD,
        }
    }

    /// The extra words a search should find this row by.
    fn keywords(self) -> &'static str {
        match self {
            Section::Labs => "experimental labs features flags",
            Section::About => "version build commit credits licence license updates what's new trademark",
            Section::Accounts => "servers profiles users jellyfin connection address url rename remove add switch sign out account",
            Section::Preferences => "general settings",
            Section::Appearance => "theme colour color dark light font type motion",
            Section::Playback => "player video audio subtitles speed",
            Section::Downloads => "offline storage files cache",
            Section::Shortcuts => "keyboard keys commands",
        }
    }
}

/// The sections this build offers, in sidebar order. Downloads are the desktop app's.
fn all() -> Vec<Section> {
    let mut out = vec![
        Section::Accounts,
        Section::Preferences, Section::Appearance, Section::Playback,
    ];
    if crate::DOWNLOADS { out.push(Section::Downloads); }
    out.push(Section::Shortcuts);
    // Labs sits near the bottom, directly above the app's own group.
    out.push(Section::Labs);
    out.push(Section::About);
    out
}

/// The rows the search field leaves visible. An empty query keeps everything.
fn visible(s: &State) -> Vec<Section> {
    let q = s.settings.query.text.trim();
    all().into_iter()
        .filter(|sec| q.is_empty()
            || [sec.label(), sec.subtitle(), sec.keywords()].iter()
                .any(|text| crate::fuzzy_score(text, q).is_some()))
        .collect()
}

pub fn query_changed(s: &mut State) -> bool {
    let visible = visible(s);
    if visible.is_empty() || visible.contains(&s.settings.section) { return false; }
    s.settings.section = visible[0];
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
}

impl Default for Settings {
    fn default() -> Self {
        Settings { section: Section::About, back: Screen::Main, query: TextEdit::new(""), notices: false }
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
    if let Some(tx) = tx { tx.animated(); }
}

/// Opens Settings on `section` (the palette's "Settings…", and the scene entry points).
pub fn open_at(s: &mut State, section: Section) {
    if s.screen != Screen::Settings { s.settings.back = s.screen; }
    s.settings.section = section;
    s.settings.query = TextEdit::new("");
    s.settings.notices = false;
    s.palette = None;
    s.nav_search.open = false;
    s.account = None;
    s.screen = Screen::Settings;
    match section {
        Section::Accounts => servers::refresh_reach(s),
        _ => {}
    }
    if section == Section::Accounts { profiles::want_all_avatars(s); }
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
    let back = s.settings.back;
    s.screen = if s.session.is_some() || back != Screen::Main { back }
        else if s.profiles.list().is_empty() { Screen::Login } else { Screen::Profiles };
}

fn select(s: &mut State, section: Section, tx: &mut Tx) {
    if s.settings.section == section { return; }
    s.settings.section = section;
    s.settings.notices = false;
    if section == Section::Accounts { servers::refresh_reach(s); }
    if section == Section::Accounts { profiles::want_all_avatars(s); }
    // A section is a different pane, not a variation of the last one: swap it in this frame,
    // with no layout spring and no shared node to morph through. The sidebar's selected fill
    // lands at once too.
    tx.instant();
}

// ── The screen ──────────────────────────────────────────────────────────────────────

pub fn page(s: &State, ui: &Ui) -> El {
    let t = &ui.t;
    let visible = visible(s);
    let left = col().key("settings/sidebar").w(SIDEBAR).h_full().pl(18.0).pr(12.0).pt(12.0).pb(12.0).gap(14.0)
        .child(search_field(s, ui))
        .child(col().key("settings/nav").w_full().grow(1.0).min_h(0.0).scroll(ScrollSpec::default())
            .child(nav_rows(s, ui, &visible)));
    let content = if visible.is_empty() { no_results(s, ui) } else { content(s, ui, s.settings.section) };
    // Each pane is its own node. Without this a title or card at the same position would be the
    // same element to Rune and could be animated from one section's layout to the next.
    let pane = if visible.is_empty() { "search" } else { s.settings.section.key() };
    let content = content.key(format!("settings/pane/{pane}"));
    let panel = el().key("settings/panel").grow(1.0).min_w(0.0).h_full().radius(12.0).clip_rounded(12.0)
        .fill(t.card).border(1.0, t.card_border)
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
        .fill(t.control_track).border(1.0, t.card_border).hover_fill(t.control_off)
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
        return col().w_full().child(text("No settings found").font(SMALL).color(t.text_secondary).px(9.0).py(10.0));
    }
    let mut list = col().w_full().gap(1.0);
    let mut group = "";
    for &section in visible {
        if section.group() != group {
            group = section.group();
            list = list.child(text(group).font(GROUP).color(t.text_secondary.alpha(0.7)).px(9.0).pt(12.0).pb(3.0));
        }
        list = list.child(nav_row(ui, section, section == s.settings.section));
    }
    list
}

fn nav_row(ui: &Ui, section: Section, selected: bool) -> El {
    let t = &ui.t;
    let ink = if selected { t.text } else { t.text_secondary };
    row().key(format!("settings/nav/{}", section.key()))
        .role("button").label(section.label()).checked(selected).focusable(true)
        .h(30.0).px(9.0).gap(9.0).items_center().radius(6.0)
        .fill(if selected { t.control_track } else { Color::TRANSPARENT })
        .hover_fill(t.control_off).cursor(rune::Cursor::Pointer)
        .on_press(move |s: &mut State, tx: &mut Tx| select(s, section, tx))
        .child(icon(section.icon(), 15.0).color(ink).a11y_hidden())
        .child(text(section.label()).font(if selected { NAV_ON } else { NAV }).color(ink).grow(1.0).shrink().min_w(0.0).truncate())
}

fn content(s: &State, ui: &Ui, section: Section) -> El {
    // About is deliberately headerless: the centred column is the whole pane.
    if section == Section::About { return about_page(s, ui); }
    let action = match section {
        Section::Accounts => Some(servers::add_button(ui)),
        _ => None,
    };
    let body = match section {
        Section::Labs => labs_section(s, ui),
        Section::Accounts => accounts_section(s, ui),
        Section::Playback => playback_section(s, ui),
        _ => coming_soon(section, ui),
    };
    content_shell(ui, section.label(), section.subtitle(), action, body)
}

fn content_shell(ui: &Ui, title: &str, subtitle: &str, action: Option<El>, body: El) -> El {
    let t = &ui.t;
    // The header spans the pane (title at the leading padding, action at the trailing one, the
    // divider edge to edge); only the content below it sits in the centred column.
    let head = row().w_full().gap(16.0).items_center().px(28.0).pt(26.0).pb(18.0)
        .child(col().gap(3.0).grow(1.0).shrink().min_w(0.0)
            .child(text(title.to_owned()).font(PAGE_TITLE).color(t.text))
            .child(text(subtitle.to_owned()).font(SMALL).color(t.text_secondary).wrap()))
        .children(action);
    col().w_full().h_full()
        .child(col().w_full().items_center().child(head))
        .child(col().w_full().items_center().child(el().w_full().max_w(CONTENT_W).h(1.0).fill(t.separator)))
        .child(col().w_full().grow(1.0).min_h(0.0).scroll(ScrollSpec::default())
            .child(col().w_full().items_center()
                .child(body.w_full().max_w(CONTENT_W).pt(28.0).pb(36.0))))
}

fn no_results(s: &State, ui: &Ui) -> El {
    let t = &ui.t;
    let term = s.settings.query.text.trim();
    let note = col().w_full().py(40.0).gap(6.0).items_center()
        .child(text("Nothing matches").font(TextStyle::new(15.0, 600.0)).color(t.text))
        .child(text(format!("No settings row for “{term}”.")).font(SMALL).color(t.text_secondary));
    content_shell(ui, "Settings", "Search results", None, note)
}

fn coming_soon(section: Section, ui: &Ui) -> El {
    let t = &ui.t;
    col().w_full().max_w(CONTENT_W).gap(10.0)
        .child(text(format!("{} is coming soon.", section.label())).font(STRONG).color(t.text))
        .child(text("This pane isn't built yet. Everything Splice can change today lives in About and Accounts.")
            .font(BODY).color(t.text_secondary).wrap())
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

/// The third-party notices dialog, drawn into the window's overlay layer. It uses the shared
/// popover surface (flat #242424, ring and soft elevation) and a dimmed backdrop.
pub fn dialog(s: &State, ui: &Ui, layer: &mut Vec<El>) {
    if !s.settings.notices { return; }
    let t = &ui.t;
    let w = 920.0f32.min((ui.w - 48.0).max(320.0));
    let max_h = (ui.h * 0.7).max(240.0);
    let close = el().key("settings/notices/close").role("button").label("Close").help("Close (Esc)").focusable(true)
        .size(28.0, 28.0).center().radius(7.0).hover_fill(t.control_off).cursor(rune::Cursor::Pointer)
        .on_press(close_notices)
        .child(text("×").font(TextStyle::new(20.0, 400.0)).color(t.text_secondary));
    let head = row().w_full().px(24.0).pt(20.0).pb(14.0).gap(16.0).items_start()
        .child(col().gap(4.0).grow(1.0).shrink().min_w(0.0)
            .child(text("Third-party notices").font(TextStyle::new(15.0, 500.0)).color(t.text))
            .child(text("Splice includes the following open source software.").font(TextStyle::new(12.0, 400.0)).color(t.text_secondary)))
        .child(close);
    let mut body = col().w_full().px(24.0).pt(16.0).pb(20.0).gap(24.0);
    for section in crate::notices::sections() {
        let mut group = col().w_full().gap(12.0)
            .child(text(section.title).font(TextStyle::new(13.0, 500.0)).color(t.text));
        for entry in section.entries {
            let mut name = text(entry.name).font(TextStyle::new(13.0, 400.0)).color(t.text);
            if let Some(url) = entry.url {
                name = name.role("link").label(entry.name).help(url).focusable(true)
                    .cursor(rune::Cursor::Pointer).hover_brightness(1.25)
                    .on_press(move |_: &mut State, tx: &mut Tx| { let _ = tx.open_url(url); });
            }
            group = group.child(col().w_full().gap(3.0)
                .child(row().w_full().gap(12.0).items_baseline()
                    .child(name.grow(1.0).shrink().min_w(0.0))
                    .child(text(entry.license).font(TextStyle::new(12.0, 400.0)).color(t.text_secondary).shrink()))
                .child(text(entry.detail).font(TextStyle::new(12.0, 400.0)).color(t.text_secondary).wrap()));
        }
        body = body.child(group);
    }
    let body = body.max_h((max_h - 130.0).max(160.0)).scroll(ScrollSpec::default());
    let surface = popover::surface::<State>(&ui.k, t, "settings/notices", "Third-party notices", w)
        .max_h(max_h).focusable(true).on_escape(close_notices)
        .child(head)
        .child(el().w_full().h(1.0).fill(t.separator))
        .child(body);
    layer.push(el().key("settings/notices/backdrop").pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .fill(Color::srgb(0).alpha(0.45))
        .on_press(|s: &mut State, tx: &mut Tx| close_notices(s, tx))
        .on_escape(close_notices)
        .child(row().w_full().h_full().center().child(surface)));
}

// ── Playback ────────────────────────────────────────────────────────────────────────

/// The Playback pane: the defaults the Labs expose, each row shown only while its lab is on.
fn playback_section(s: &State, ui: &Ui) -> El {
    #[cfg(target_os = "ios")]
    {
        return coming_soon(Section::Playback, ui);
    }
    #[cfg(not(target_os = "ios"))]
    {
        let t = &ui.t;
        let prefs = crate::playback::prefs();
        let mut groups: Vec<El> = Vec::new();
        if labs::enabled(s, labs::Lab::SkipSegments) {
            let rows = vec![
                pref_row(ui, "auto-skip-intro", "Auto-skip intros",
                    "Jump past the intro as soon as it starts.", prefs.auto_skip_intro,
                    |s, on| crate::playback::set_prefs(s, |p| p.auto_skip_intro = on)),
                pref_row(ui, "auto-skip-recap", "Auto-skip recaps",
                    "Jump past the \"previously on\" recap as soon as it starts.", prefs.auto_skip_recap,
                    |s, on| crate::playback::set_prefs(s, |p| p.auto_skip_recap = on)),
                pref_row(ui, "play-next-on-credits", "Play next episode after credits",
                    "Start the next episode when the credits roll, after a short countdown.", prefs.play_next_on_credits,
                    |s, on| crate::playback::set_prefs(s, |p| p.play_next_on_credits = on)),
            ];
            groups.push(pref_group(ui, "Skip segments", rows));
        }
        if labs::enabled(s, labs::Lab::AudioModes) {
            let rows = vec![
                pref_row(ui, "dialogue-boost", "Dialogue boost",
                    "Lift speech and centre-channel dialogue over the rest of the mix.", prefs.dialogue_boost,
                    |s, on| crate::playback::set_prefs(s, |p| p.dialogue_boost = on)),
                pref_row(ui, "night-mode", "Night mode",
                    "Compress loud moments and even out the volume for quiet listening.", prefs.night_mode,
                    |s, on| crate::playback::set_prefs(s, |p| p.night_mode = on)),
            ];
            groups.push(pref_group(ui, "Audio modes", rows));
        }
        if groups.is_empty() {
            return col().w_full().max_w(CONTENT_W).gap(10.0)
                .child(text("Playback defaults come from Labs").font(STRONG).color(t.text))
                .child(text("Turn on Skip segments or Audio modes in Labs to set their defaults here.")
                    .font(BODY).color(t.text_secondary).wrap());
        }
        col().w_full().max_w(CONTENT_W).gap(18.0).children(groups)
    }
}

/// One grouped card of preference rows, with a quiet heading above it like the Labs pane.
fn pref_group(ui: &Ui, title: &str, rows: Vec<El>) -> El {
    let t = &ui.t;
    let mut card = col().w_full().max_w(CONTENT_W).radius(12.0).clip_rounded(12.0)
        .fill(t.card).border(1.0, t.card_border);
    for (i, row) in rows.into_iter().enumerate() {
        if i > 0 { card = card.child(el().w_full().h(1.0).fill(t.separator).mx(16.0)); }
        card = card.child(row);
    }
    col().w_full().gap(8.0)
        .child(text(title.to_owned()).font(GROUP).color(t.text_secondary).px(2.0))
        .child(card)
}

fn pref_row(
    ui: &Ui, key: &'static str, title: &str, detail: &str, on: bool,
    toggle: impl Fn(&mut State, bool) + 'static,
) -> El {
    let t = &ui.t;
    row().key(format!("settings/playback/{key}")).w_full().px(16.0).py(14.0).gap(14.0).items_center()
        .child(col().gap(4.0).grow(1.0).shrink().min_w(0.0)
            .child(text(title.to_owned()).font(LAB_TITLE).color(t.text).wrap())
            .child(text(detail.to_owned()).font(SMALL).color(t.text_secondary).wrap()))
        .child(switch::switch(ui, format!("settings/playback/toggle/{key}"), on, title, toggle))
}

// ── Labs ────────────────────────────────────────────────────────────────────────────

fn labs_section(s: &State, ui: &Ui) -> El {
    let t = &ui.t;
    let available: Vec<labs::Lab> = labs::Lab::ALL.into_iter().filter(|lab| lab.available()).collect();
    if available.is_empty() {
        return col().w_full().max_w(CONTENT_W)
            .child(text("No labs are available on this platform.").font(SMALL).color(t.text_secondary));
    }
    let mut card = col().w_full().max_w(CONTENT_W).radius(12.0).clip_rounded(12.0)
        .fill(t.card).border(1.0, t.card_border);
    for (i, lab) in available.into_iter().enumerate() {
        if i > 0 { card = card.child(el().w_full().h(1.0).fill(t.separator).mx(16.0)); }
        card = card.child(lab_row(s, ui, lab));
    }
    card
}

fn lab_row(s: &State, ui: &Ui, lab: labs::Lab) -> El {
    let t = &ui.t;
    let on = labs::enabled(s, lab);
    row().key(format!("labs/{}", lab.id())).w_full().px(16.0).py(14.0).gap(14.0).items_center()
        .child(col().gap(4.0).grow(1.0).shrink().min_w(0.0)
            .child(text(lab.title()).font(LAB_TITLE).color(t.text).wrap())
            .child(text(lab.description()).font(SMALL).color(t.text_secondary).wrap()))
        .child(switch::switch(ui, format!("labs/toggle/{}", lab.id()), on, lab.title(),
            move |s: &mut State, on: bool| labs::set(s, lab, on)))
}

// ── Accounts ────────────────────────────────────────────────────────────────────────

fn accounts_section(s: &State, ui: &Ui) -> El {
    let mut cards = col().key("settings/accounts/cards").w_full().gap(14.0).motion(rune::Spring::new(0.22, 0.0));
    for (i, server) in s.profiles.servers.iter().enumerate() { cards = cards.child(account_card(s, ui, i, server)); }
    if s.profiles.servers.is_empty() {
        cards = cards.child(text("No servers yet.").font(SMALL).color(ui.t.text_secondary));
    }
    let mut c = col().key("settings/accounts/body").w_full().gap(18.0).motion(rune::Spring::new(0.22, 0.0));
    if s.servers.add_open { c = c.child(servers::add_form(s, ui)); }
    c.child(cards)
        .child(text("Each server keeps its own accounts.").key("settings/accounts/note").font(SMALL).color(ui.t.text_secondary))
}

fn account_card(s: &State, ui: &Ui, i: usize, server: &profiles::Server) -> El {
    let t = &ui.t;
    let current_server = s.profiles.current.as_deref() == Some(server.url.as_str());
    let me = s.session.as_ref().map(|x| x.user_id.as_str()).filter(|_| current_server);
    let head = servers::server_card(s, ui, i, server);
    // Rename / Edit URL / Remove replace the whole card with their form.
    let transient = s.servers.confirm_remove.as_deref() == Some(server.url.as_str())
        || s.servers.renaming.as_deref() == Some(server.url.as_str())
        || s.servers.editing_url.as_deref() == Some(server.url.as_str());
    if transient { return head; }
    let mut card = col().key(format!("settings/account-card/{}", server.url)).w_full()
        .radius(12.0).clip_rounded(12.0).fill(t.card).border(1.0, t.card_border)
        .child(head);
    if server.list.is_empty() {
        card = card.child(text("No accounts signed in.").font(SMALL).color(t.text_secondary).px(16.0).pb(14.0));
    }
    for (i, p) in server.list.iter().enumerate() {
        if i == 0 { card = card.child(el().w_full().h(1.0).fill(t.separator).mx(16.0)); }
        card = card.child(account_row(s, ui, server, p, me == Some(p.user_id.as_str())));
    }
    card = card.child(el().w_full().h(1.0).fill(t.separator).mx(16.0));
    card.child(add_account_row(ui, server))
}

fn account_row(s: &State, ui: &Ui, server: &profiles::Server, p: &Profile, current: bool) -> El {
    let t = &ui.t;
    let url = server.url.clone();
    let id = p.user_id.clone();
    let mut actions = row().gap(12.0).items_center();
    if current {
        actions = actions.child(servers::current_badge(ui));
    } else {
        let (u, uid) = (url.clone(), id.clone());
        actions = actions.child(text("Switch").key(format!("settings/account/{}/switch/{}", url, id))
            .role("link").label(format!("Switch to {}", p.name)).focusable(true).font(SMALL).color(ui.accent())
            .cursor(rune::Cursor::Pointer)
            .on_press(move |s: &mut State, tx: &mut Tx| profiles::switch_to_account(s, &u, &uid, Some(tx))));
    }
    let (u, uid) = (url.clone(), id.clone());
    actions = actions.child(text("Sign out").key(format!("settings/account/{}/sign-out/{}", url, id))
        .role("link").label(format!("Sign out {}", p.name)).focusable(true).font(SMALL).color(ui.danger())
        .cursor(rune::Cursor::Pointer)
        .on_press(move |s: &mut State, tx: &mut Tx| profiles::sign_out_on(s, &u, &uid, Some(tx))));
    row().key(format!("settings/account/{}/{}", url, id)).w_full().px(16.0).py(9.0).gap(10.0).items_center()
        .child(profiles::avatar_for(s, ui, p, &server.url, 28.0))
        .child(text(p.name.as_str()).font(BODY).color(t.text).grow(1.0).shrink().min_w(0.0).truncate())
        .child(actions)
}

fn add_account_row(ui: &Ui, server: &profiles::Server) -> El {
    let t = &ui.t;
    let url = server.url.clone();
    row().key(format!("settings/account/add/{}", server.url)).role("button")
        .label(format!("Add account on {}", server.name)).focusable(true)
        .w_full().px(16.0).py(11.0).gap(8.0).items_center().cursor(rune::Cursor::Pointer)
        .hover_fill(t.control_off)
        .on_press(move |s: &mut State, tx: &mut Tx| profiles::add_on(s, &url, Some(tx)))
        .child(icon(&profiles::PLUS, 14.0).color(t.text_secondary).a11y_hidden())
        .child(text("Add account").font(SMALL).color(t.text_secondary))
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
