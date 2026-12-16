//! Watch stats page UI, loading orchestration and demo data over `splice_core::watch_stats`.

pub use splice_core::watch_stats::*;
use crate::api::Session;
use crate::view::{SMALL, Ui};
use crate::State;
use rune::tok::TextStyle;
use rune::{Color, Cursor, El, Link, Span, Spring, Transition, Tx, col, el, rich, row, text};
use std::collections::{HashMap, HashSet};

const ROW: TextStyle = TextStyle::new(13.0, 400.0);
const ACTION: TextStyle = TextStyle::new(13.0, 500.0);
const GROUP: TextStyle = TextStyle::new(11.0, 600.0);
const BIG: TextStyle = TextStyle::new(24.0, 400.0).tracking(-0.02);
const TINY: TextStyle = TextStyle::new(10.5, 400.0);
fn accent() -> Color { Color::srgb(0x4392f7) }

// ── Preference gate ─────────────────────────────────────────────────────────────────

#[cfg(not(target_os = "ios"))]
pub fn pref_on() -> bool { crate::playback::prefs().watch_stats_enabled() }
#[cfg(target_os = "ios")]
pub fn pref_on() -> bool { false }

pub fn enabled(_s: &State) -> bool { pref_on() }

#[cfg(not(target_os = "ios"))]
pub fn set_pref(s: &mut State, on: bool) { crate::playback::set_prefs(s, |p| p.watch_stats = Some(on)); }
#[cfg(target_os = "ios")]
pub fn set_pref(_s: &mut State, _on: bool) {}

fn clear_history(s: &mut State) {
    if !enabled(s) { return; }
    let Some(session) = s.session.clone() else { return };
    splice_core::watch_stats::clear_records(&session.server, &session.user_id);
    s.watch_stats.cleared = true;
    if let Some(mut raw) = s.watch_stats.raw.take() {
        raw.local.clear();
        store_fresh_ranges(s, &raw);
        s.watch_stats.raw = Some(raw);
    } else {
        s.watch_stats.cache.clear();
        persist_cache(s);
    }
    refresh(s);
}

fn reporting_hint_widget(ui: &Ui, color: Color) -> El {
    let start = REPORTING_HINT.rfind(PLUGIN_PAGE_LABEL).unwrap_or(REPORTING_HINT.len());
    let span = Span::new(start, start + PLUGIN_PAGE_LABEL.len()).color(ui.accent()).underline(ui.accent());
    rich(REPORTING_HINT, vec![span]).font(SMALL).color(color).wrap()
        .focus_visible_within_ring(1.5, 2.0, ui.accent())
        .link(Link::new(start..start + PLUGIN_PAGE_LABEL.len(), PLUGIN_PAGE_URL).href(PLUGIN_PAGE_URL))
        .on_link(|_: &mut State, url: &str, tx: &mut Tx| { let _ = tx.open_url(url); })
}

/// Yellow warning shown under the Watch stats toggle when the server lacks the plugin.
pub fn hint_widget(ui: &Ui) -> El {
    reporting_hint_widget(ui, ui.k.c.warning.fg)
}

/// The plugin-missing page state: no placeholders, numbers or recorded sessions, just the
/// missing-plugin note and the official plugin page link.
pub fn missing_state(ui: &Ui) -> El {
    let t = &ui.t;
    card(ui, vec![
        col().key("stats/plugin-missing").w_full().px(18.0).py(32.0).gap(6.0).items_center()
            .child(text(PLUGIN_MISSING_TITLE).key("stats/plugin-missing-title").font(ROW).color(t.text))
            .child(plugin_link_widget(ui, PLUGIN_MISSING_DETAIL, t.text_secondary)),
    ]).key("stats/plugin-missing-card").transition(Transition::none())
}

fn plugin_link_widget(ui: &Ui, copy: &'static str, color: Color) -> El {
    let start = copy.rfind(PLUGIN_PAGE_LABEL).unwrap_or(copy.len());
    let span = Span::new(start, start + PLUGIN_PAGE_LABEL.len()).color(ui.accent()).underline(ui.accent());
    rich(copy, vec![span]).font(SMALL).color(color).wrap().center()
        .focus_visible_within_ring(1.5, 2.0, ui.accent())
        .link(Link::new(start..start + PLUGIN_PAGE_LABEL.len(), PLUGIN_PAGE_URL).href(PLUGIN_PAGE_URL))
        .on_link(|_: &mut State, url: &str, tx: &mut Tx| { let _ = tx.open_url(url); })
}

/// Asks the server whether Playback Reporting is missing and caches the answer per account.
/// Renders the persisted answer immediately (no warning before the first-ever check), then
/// revalidates in the background each time the page or Labs row opens.
pub fn refresh_server_hint(s: &mut crate::State) {
    if !enabled(s) { s.settings.reporting_hint = None; return; }
    let Some(session) = s.session.clone() else { s.settings.reporting_hint = None; return; };
    crate::settings::refresh_bool_hint(s, crate::settings::BoolHint::Reporting, "reporting-check", session,
        |session| detect_server_missing(session));
}

/// A background revalidation changed the Playback Reporting answer. If Watch stats is open,
/// reload its data on the new source: installing the plugin loads its exact events and hides
/// the missing-plugin state; losing it switches to the missing-plugin state.
pub fn on_reporting_changed(s: &mut crate::State, old: Option<bool>, new: Option<bool>) {
    if old == new || !enabled(s) { return; }
    if s.screen != crate::Screen::Settings || s.settings.section != crate::settings::Section::WatchStats { return; }
    let source_changed = old == Some(false) || new == Some(false);
    if source_changed { refresh(s); }
}

// ── State and loading ─────────────────────────────────────────────────────────────────

pub struct WatchUi {
    pub range: Range,
    raw: Option<Box<RawData>>,
    cache: HashMap<String, CachedStats>,
    error: Option<String>,
    key: String,
    cache_loaded: bool,
    seq: u64,
    cleared: bool,
}

impl Default for WatchUi {
    fn default() -> Self {
        WatchUi {
            range: Range::Week, raw: None, cache: HashMap::new(), error: None,
            key: String::new(), cache_loaded: false, seq: 0, cleared: false,
        }
    }
}

impl WatchUi {
    pub fn reset(&mut self) { *self = WatchUi::default(); }
}

fn account_key(session: &Session) -> String { format!("{}|{}", session.server, session.user_id) }

/// Points WatchUi at the signed-in account, loading its stats cache from disk once.
fn ensure_account(s: &mut State) {
    let Some(session) = s.session.clone() else { return };
    let key = account_key(&session);
    if s.watch_stats.key != key {
        s.watch_stats.key = key;
        s.watch_stats.raw = None;
        s.watch_stats.cache.clear();
        s.watch_stats.error = None;
        s.watch_stats.cache_loaded = false;
    }
    if s.watch_stats.cache_loaded { return; }
    s.watch_stats.cache_loaded = true;
    s.watch_stats.cache = load_cached_stats(&session.server, &session.user_id);
}

fn persist_cache(s: &State) {
    let Some(session) = s.session.as_ref() else { return };
    save_cached_stats(&session.server, &session.user_id, &s.watch_stats.cache);
}

fn reference_ts(s: &State) -> i64 { now_unix() }

/// Computes every range from fresh raw data and saves the result, so both switching ranges and
/// the next visit are instant.
fn store_fresh_ranges(s: &mut State, raw: &RawData) {
    let now = reference_ts(s);
    s.watch_stats.cache = cached_ranges(raw, now);
    persist_cache(s);
}

fn want_cached_posters(s: &mut State) {
    if !s.sync { return; }
    let mut urls = Vec::new();
    for cached in s.watch_stats.cache.values() {
        for show in &cached.stats.shows {
            if let Some(u) = s.poster_url_w(show.poster.as_ref(), 34.0) { urls.push(u); }
        }
        if let Some(b) = &cached.stats.binge
            && let Some(u) = s.poster_url_w(b.poster.as_ref(), 38.0) { urls.push(u); }
    }
    if !urls.is_empty() { s.want_urls(urls, false); }
}

pub fn on_open(s: &mut State) {
    if !enabled(s) { return; }
    s.watch_stats.cleared = false;
    refresh_server_hint(s);
    ensure_account(s);
    want_cached_posters(s);
    refresh(s);
}

pub fn refresh(s: &mut State) {
    if !enabled(s) { return; }
    let Some(session) = s.session.clone() else { return };
    ensure_account(s);
    let key = s.watch_stats.key.clone();
    let offline = s.offline;
    let plugin_missing = s.settings.reporting_hint;
    let seq = s.watch_stats.seq.wrapping_add(1);
    s.watch_stats.seq = seq;
    // Keep whatever was already shown (fresh or cached) visible while the background answer is
    // on its way: only an explicit retry after a failure clears the error note.
    s.watch_stats.error = None;
    let work = session.clone();
    s.run(move || fetch_data(&work, offline, plugin_missing), move |s, r| {
        if s.watch_stats.seq != seq || s.watch_stats.key != key || !enabled(s) { return; }
        match r {
            Ok(data) => {
                let boxed = Box::new(data);
                store_fresh_ranges(s, &boxed);
                s.watch_stats.raw = Some(boxed);
                s.watch_stats.error = None;
                want_cached_posters(s);
            }
            Err(e) => {
                // A cached page stays useful when revalidation fails; only a page with nothing
                // to show reports the error.
                let has_cache = s.watch_stats.cache.contains_key(s.watch_stats.range.key());
                if s.watch_stats.raw.is_none() && !has_cache {
                    s.watch_stats.error = Some(e);
                }
            }
        }
    });
}

pub fn set_range(s: &mut State, range: Range) {
    if !enabled(s) { return; }
    s.watch_stats.range = range;
}

// ── Drawing ───────────────────────────────────────────────────────────────────────────

fn is_dark(ui: &Ui) -> bool { ui.dark }

fn card_fill(ui: &Ui) -> Color { crate::popover::menu_bg(&ui.t) }

fn card_border(ui: &Ui) -> Color {
    if is_dark(ui) { Color::srgb(0x2b2b2b) } else { ui.t.card_border }
}

fn divider(ui: &Ui) -> Color {
    if is_dark(ui) { Color::srgb(0x2e2e2e) } else { ui.t.separator }
}

fn card(ui: &Ui, children: Vec<El>) -> El {
    let mut c = col().w_full().radius(12.0).clip_rounded(12.0)
        .fill(card_fill(ui)).border(1.0, card_border(ui));
    for (i, child) in children.into_iter().enumerate() {
        if i > 0 {
            let key = match child.key_ref() {
                Some(k) => format!("stats-divider/{k}"),
                None => format!("stats-divider/{i}"),
            };
            c = c.child(el().key(key).w_full().h(1.0).fill(divider(ui)).mx(18.0));
        }
        c = c.child(child);
    }
    c
}

fn section(ui: &Ui, title: &str, body: El) -> El {
    col().key(format!("stats/section/{title}")).w_full().gap(8.0)
        .child(text(title.to_owned()).key(format!("stats/heading/{title}")).font(GROUP).color(ui.t.text_secondary).px(2.0))
        .child(body)
}

fn range_bar(s: &State, ui: &Ui) -> El {
    let t = &ui.t;
    let mut track = row().key("stats/range").gap(2.0).padding(3.0).radius(9.0)
        .fill(if is_dark(ui) { Color::srgb(0x1c1c1c) } else { t.control_track })
        .border(1.0, card_border(ui));
    for r in Range::ALL {
        let on = s.watch_stats.range == r;
        let fill = if on {
            if is_dark(ui) { Color::srgb(0x3a3a3a) } else { Color::WHITE }
        } else { Color::TRANSPARENT };
        track = track.child(
            el().key(format!("stats/range/{}", r.key())).role("tab").label(r.label()).checked(on).focusable(true)
                .h(26.0).px(14.0).center().radius(6.0).fill(fill)
                .hover_fill(if on { fill } else { t.control_off })
                .cursor(Cursor::Pointer)
                .on_press(move |s: &mut State, tx: &mut Tx| {
                    if s.watch_stats.range == r { return; }
                    set_range(s, r);
                    tx.instant();
                })
                .child(text(r.label()).font(ROW)
                    .color(if on { t.text } else { t.text_secondary }))
        );
    }
    row().key("stats/range-row").w_full().items_center().gap(12.0).child(track)
}

fn muted_value(ui: &Ui) -> Color { ui.t.text_secondary.alpha(0.55) }

fn placeholder_text(ui: &Ui, key: String, value: Option<String>, font: TextStyle, regular: Color) -> El {
    let color = if value.is_some() { regular } else { muted_value(ui) };
    text(value.unwrap_or_else(|| "—".into())).key(key).font(font).color(color).truncate()
}

fn stat_cell(ui: &Ui, label: &str, value: Option<String>) -> El {
    let t = &ui.t;
    let color = if value.is_some() { t.text } else { muted_value(ui) };
    col().key(format!("stats/stat/{label}")).grow(1.0).shrink().min_w(0.0).px(18.0).py(16.0).gap(3.0)
        .child(text(value.unwrap_or_else(|| "—".into())).key(format!("stats/stat-value/{label}")).font(BIG).color(color))
        .child(text(label.to_owned()).key(format!("stats/stat-label/{label}")).font(SMALL).color(t.text_secondary))
}

fn summary_card(ui: &Ui, st: Option<&Stats>) -> El {
    row().key("stats/summary").w_full().radius(12.0).clip_rounded(12.0)
        .fill(card_fill(ui)).border(1.0, card_border(ui))
        .child(stat_cell(ui, "Watched", st.map(|s| format_hours(s.watched))))
        .child(el().key("stats/summary/div/1").w(1.0).h(54.0).fill(divider(ui)))
        .child(stat_cell(ui, "Episodes", st.map(|s| s.episodes.to_string())))
        .child(el().key("stats/summary/div/2").w(1.0).h(54.0).fill(divider(ui)))
        .child(stat_cell(ui, "Movies", st.map(|s| s.movies.to_string())))
}

/// Placeholder bar heights for a skeleton card: deterministic, varied, and never mistaken
/// for real data (they use the muted track colour and never claim a value).
const PLACEHOLDER_BARS: [f32; 10] = [0.34, 0.56, 0.26, 0.46, 0.72, 0.40, 0.60, 0.30, 0.68, 0.44];

fn chart_card(ui: &Ui, range: Range, buckets: &[Bucket], live: bool, reduced: bool) -> El {
    let t = &ui.t;
    let max = buckets.iter().map(|b| b.secs).fold(0.0f64, f64::max);
    let title = match range {
        Range::Week => "Watch time by day",
        Range::Month => "Watch time by day",
        Range::Year => "Watch time by month",
    };
    let gap = if buckets.len() > 16 { 2.0 } else { 4.0 };
    let chart_h = 88.0f32;
    let spring = if reduced { Spring::NONE } else { Spring::new(0.22, 0.0) };
    let mut bars = row().key(format!("stats/chart/bars/{}", range.key())).w_full().h(chart_h).items_end().gap(gap)
        .transition(Transition::none()).instant_entrances();
    let mut labels = row().key(format!("stats/chart/labels/{}", range.key())).w_full().h(14.0).gap(gap)
        .transition(Transition::none()).instant_entrances();
    for (i, b) in buckets.iter().enumerate() {
        let h = if !live {
            (PLACEHOLDER_BARS[i % PLACEHOLDER_BARS.len()] * (chart_h - 6.0)).max(2.0)
        } else if max > 0.0 && b.secs > 0.0 {
            ((b.secs / max) as f32 * (chart_h - 3.0)).max(2.0)
        } else { 0.0 };
        let name = if b.label.is_empty() { (i + 1).to_string() } else { b.label.clone() };
        let fill = if live { accent() } else { t.control_track };
        let mut bar_fill = el().key(format!("stats/chart/fill/{i}")).w_full().h(h).radius(2.0).fill(fill)
            .motion(spring);
        if live && b.secs > 0.0 {
            bar_fill = bar_fill.help(format!("{name}: {}", format_hours(b.secs)));
        }
        bars = bars.child(
            col().key(format!("stats/chart/bar/{i}")).grow(1.0).shrink().min_w(0.0).h_full()
                .justify_end().items_center()
                .child(bar_fill)
        );
        labels = labels.child(
            el().key(format!("stats/chart/label/{i}")).grow(1.0).shrink().min_w(0.0).center()
                .child(text(b.label.clone()).key(format!("stats/chart/label-text/{i}")).font(TINY).color(t.text_secondary))
        );
    }
    let peak = if live && max > 0.0 { format!("Peak {}", format_hours(max)) } else { "Peak —".into() };
    let peak_color = if live && max > 0.0 { t.text_secondary } else { muted_value(ui) };
    let head = row().key("stats/chart/head").w_full().px(18.0).pt(14.0).pb(10.0).gap(10.0).items_center()
        .child(text(title).key("stats/chart/title").font(ROW).color(t.text).grow(1.0).shrink().min_w(0.0))
        // A fixed-width slot keeps the right-aligned peak still while its text arrives/changes.
        .child(row().key("stats/chart/peak-slot").w(96.0).shrink().justify_end()
            .child(text(peak).key("stats/chart/peak").font(SMALL).color(peak_color)));
    let body = col().key("stats/chart/body").w_full().px(18.0).pt(6.0).pb(14.0).gap(6.0)
        .child(bars)
        .child(el().key("stats/chart/rule").w_full().h(1.0).fill(divider(ui)))
        .child(labels);
    card(ui, vec![head, body])
}

fn poster_el(s: &State, ui: &Ui, key: String, poster: &Option<(String, String)>, hash: &Option<String>, title: &str, w: f32) -> El {
    let url = s.poster_url_w(poster.as_ref(), w);
    crate::view::picture(s, ui, key.clone(), url, hash.as_ref(), title)
        .key(format!("{key}/pic")).size(w, w * 1.5).radius(5.0).clip_rounded(5.0)
}

fn show_row(s: &State, ui: &Ui, i: usize, show: Option<&ShowStat>) -> El {
    let t = &ui.t;
    let title = show.map(|x| x.title.clone());
    let meta = show.map(|x| format!("{} {} · {}", x.episodes, if x.episodes == 1 { "episode" } else { "episodes" }, format_hours(x.seconds)));
    let poster = show.and_then(|x| x.poster.as_ref());
    let poster_hash = show.and_then(|x| x.poster_hash.as_ref());
    row().key(format!("stats/show/{i}")).w_full().px(18.0).py(10.0).gap(12.0).items_center()
        .child(poster_el(s, ui, format!("stats/show-poster/{i}"), &poster.cloned(), &poster_hash.cloned(), title.as_deref().unwrap_or(""), 34.0))
        .child(col().key(format!("stats/show-text/{i}")).gap(2.0).grow(1.0).shrink().min_w(0.0)
            .child(placeholder_text(ui, format!("stats/show-title/{i}"), title, ROW, t.text))
            .child(placeholder_text(ui, format!("stats/show-meta/{i}"), meta, SMALL, t.text_secondary)))
}

fn shows_card(s: &State, ui: &Ui, st: Option<&Stats>) -> El {
    let t = &ui.t;
    let rows: Vec<El> = match st {
        None => (0..5).map(|i| show_row(s, ui, i, None)).collect(),
        Some(st) if st.shows.is_empty() => vec![row().key("stats/shows/empty").w_full().px(18.0).py(14.0)
            .child(text("No episodes watched in this period.").key("stats/shows/empty-text").font(SMALL).color(t.text_secondary))],
        Some(st) => st.shows.iter().enumerate().map(|(i, show)| show_row(s, ui, i, Some(show))).collect(),
    };
    section(ui, "Top shows", card(ui, rows))
}

fn genre_row(ui: &Ui, i: usize, g: Option<&GenreStat>, reduced: bool) -> El {
    let t = &ui.t;
    let ratio = match g {
        Some(g) => g.ratio.clamp(0.02, 1.0),
        None => PLACEHOLDER_BARS[(i + 2) % PLACEHOLDER_BARS.len()].clamp(0.12, 0.92),
    };
    let fill = if g.is_some() { accent().alpha(0.78) } else { t.text_secondary.alpha(0.22) };
    let spring = if reduced { Spring::NONE } else { Spring::new(0.22, 0.0) };
    let mut bar = row().key(format!("stats/genre/{i}/bar")).w_full().h(4.0).radius(2.0).clip_rounded(2.0).fill(t.control_track)
        .child(el().key(format!("stats/genre/{i}/fill")).grow(ratio).h_full().fill(fill).motion(spring));
    if ratio < 1.0 { bar = bar.child(el().key(format!("stats/genre/{i}/rest")).grow(1.0 - ratio).h_full()); }
    col().key(format!("stats/genre/{i}")).w_full().px(18.0).py(10.0).gap(7.0)
        .child(row().key(format!("stats/genre/{i}/head")).w_full().items_center().gap(10.0)
            .child(placeholder_text(ui, format!("stats/genre/{i}/name"), g.map(|x| x.name.clone()), ROW, t.text).grow(1.0).shrink().min_w(0.0))
            .child(placeholder_text(ui, format!("stats/genre/{i}/time"), g.map(|x| format_hours(x.seconds)), SMALL, t.text_secondary)))
        .child(bar)
}

fn genres_card(ui: &Ui, st: Option<&Stats>, reduced: bool) -> El {
    let t = &ui.t;
    let rows: Vec<El> = match st {
        None => (0..5).map(|i| genre_row(ui, i, None, reduced)).collect(),
        Some(st) if st.genres.is_empty() => vec![row().key("stats/genres/empty").w_full().px(18.0).py(14.0)
            .child(text("Genres will appear here once you've watched something.").key("stats/genres/empty-text").font(SMALL).color(t.text_secondary).wrap())],
        Some(st) => st.genres.iter().enumerate().map(|(i, g)| genre_row(ui, i, Some(g), reduced)).collect(),
    };
    section(ui, "Top genres", card(ui, rows))
}

fn binge_card(s: &State, ui: &Ui, st: Option<&Stats>) -> El {
    let t = &ui.t;
    let row_content = match (st, st.and_then(|x| x.binge.as_ref())) {
        (Some(_), None) => row().key("stats/binge").w_full().px(18.0).py(14.0)
            .child(text("No episodes watched in this period.").key("stats/binge/empty-text").font(SMALL).color(t.text_secondary)),
        (_, Some(b)) => row().key("stats/binge").w_full().px(18.0).py(12.0).gap(12.0).items_center()
            .child(poster_el(s, ui, "stats/binge-poster".into(), &b.poster, &b.poster_hash, &b.title, 38.0))
            .child(col().key("stats/binge-text").gap(3.0).grow(1.0).shrink().min_w(0.0)
                .child(text(b.title.clone()).key("stats/binge-title").font(ROW).color(t.text).truncate())
                .child(text(format!("{} {} on {}", b.count, if b.count == 1 { "episode" } else { "episodes" }, b.day_label))
                    .key("stats/binge-meta").font(SMALL).color(t.text_secondary).wrap())),
        (None, None) => row().key("stats/binge").w_full().px(18.0).py(12.0).gap(12.0).items_center()
            .child(poster_el(s, ui, "stats/binge-poster".into(), &None, &None, "", 38.0))
            .child(col().key("stats/binge-text").gap(3.0).grow(1.0).shrink().min_w(0.0)
                .child(placeholder_text(ui, "stats/binge-title".into(), None, ROW, t.text))
                .child(placeholder_text(ui, "stats/binge-meta".into(), None, SMALL, t.text_secondary))),
    };
    section(ui, "Longest binge", card(ui, vec![row_content]))
}

fn error_card(s: &State, ui: &Ui, error: &str) -> El {
    let t = &ui.t;
    let _ = s;
    let retry = text("Retry").key("stats/retry").role("button").label("Retry").focusable(true)
        .font(ACTION).color(accent()).cursor(Cursor::Pointer).hover_brightness(1.2)
        .on_press(|s: &mut State, tx: &mut Tx| { refresh(s); tx.instant(); });
    card(ui, vec![
        row().key("stats/error").w_full().px(18.0).py(16.0).gap(14.0).items_center()
            .child(col().key("stats/error-text").gap(3.0).grow(1.0).shrink().min_w(0.0)
                .child(text("Couldn't load watch history").key("stats/error-title").font(ROW).color(t.text))
                .child(text(error.to_owned()).key("stats/error-detail").font(SMALL).color(t.text_secondary).wrap()))
            .child(retry),
    ]).key("stats/error-card").transition(Transition::none())
}

fn skeleton_note(ui: &Ui) -> El {
    row().key("stats/source-note").w_full().h(18.0).items_center()
        .child(el().key("stats/source-note-bar").w(280.0).h(10.0).radius(5.0).fill(ui.t.control_track))
}

pub fn page(s: &State, ui: &Ui) -> El {
    if !enabled(s) { return el(); }
    let t = &ui.t;
    if s.settings.reporting_hint == Some(true) { return missing_state(ui); }
    let range = s.watch_stats.range;
    let now = now_unix();
    let server = s.session.as_ref().map(|x| x.server_name.as_str());
    let fresh = s.watch_stats.raw.as_deref().map(|raw| {
        let st = compute(raw, range, now);
        let note = st.source.note(raw, st.local_count, s.session.as_ref());
        (st, note)
    });
    let cached = s.watch_stats.cache.get(range.key());
    let shown: Option<(&Stats, String)> = match (&fresh, cached) {
        (Some((st, note)), _) => Some((st, note.clone())),
        (None, Some(c)) => Some((&c.stats, c.stats.source.note_parts(c.stats.local_count, server, c.offline, c.history_error.as_deref()))),
        _ => None,
    };
    let live = shown.is_some();
    let error = if live { None } else { s.watch_stats.error.clone() };
    let placeholder_raw = RawData::default();
    let placeholder_stats = compute(&placeholder_raw, range, now);
    let stats_ref = shown.as_ref().map(|(st, _)| *st);
    let buckets: &[Bucket] = match stats_ref {
        Some(st) => &st.buckets,
        None => &placeholder_stats.buckets,
    };

    // A plain keyed column: every block below is present from the first frame (as a muted
    // skeleton when there's no cache yet), so data arriving updates the same keyed elements in
    // place instead of mounting new rows that grow or spread from the middle.
    let mut body = col().key("stats/page").w_full().gap(18.0).instant_entrances();
    body = body.child(range_bar(s, ui));
    if let Some(error) = error {
        return body.child(error_card(s, ui, &error));
    }

    // The whole content tree is keyed by range and swaps instantly on a range pick; every range
    // is already cached, so there is no loading state when switching.
    let mut content = col().key(format!("stats/content/{}", range.key())).w_full().gap(18.0)
        .transition(Transition::none()).instant_entrances();
    content = content
        .child(summary_card(ui, stats_ref))
        .child(section(ui, "Activity", chart_card(ui, range, buckets, live, ui.reduced)))
        .child(shows_card(s, ui, stats_ref))
        .child(genres_card(ui, stats_ref, ui.reduced))
        .child(binge_card(s, ui, stats_ref));

    let note_el = match &shown {
        Some((_, note)) => text(note.clone()).key("stats/source-note").font(SMALL).color(t.text_secondary).wrap(),
        None => skeleton_note(ui),
    };
    let clear = text("Clear watch history").key("stats/clear").role("button")
        .label("Clear watch history").help("Remove sessions Splice recorded on this device")
        .focusable(live).font(ACTION).color(if live { ui.danger() } else { muted_value(ui) })
        .cursor(if live { Cursor::Pointer } else { Cursor::Default });
    let clear = if live {
        clear.hover_brightness(1.25)
            .on_press(|s: &mut State, tx: &mut Tx| { clear_history(s); tx.instant(); })
    } else { clear.disabled(true) };
    let mut foot = row().key("stats/footer/actions").w_full().gap(12.0).items_center().child(clear);
    if s.watch_stats.cleared {
        foot = foot.child(text("Local watch history cleared. Jellyfin's own played history stays on the server.")
            .key("stats/cleared").font(SMALL).color(t.text_secondary).wrap());
    }
    content = content.child(col().key("stats/footer").w_full().gap(10.0)
        .child(note_el)
        .child(foot));
    body.child(content)
}

// ── Demo data for headless scenes ─────────────────────────────────────────────────────

/// Seeds a deterministic week of local sessions on the dev fixture (nothing is written to disk)
/// so `--scene watch-stats --snap` shows the page with posters and numbers.
fn demo_meta(id: &str, kind: &str, title: &str, series_id: Option<&str>, ep: &str, poster_id: &str,
             genres: &[&str], runtime: f64) -> MediaMeta {
    MediaMeta {
        id: id.to_string(), kind: kind.to_string(), title: title.to_string(),
        series_id: series_id.map(String::from), episode_title: ep.to_string(),
        poster: Some((poster_id.to_string(), format!("{poster_id}-tag"))), poster_hash: None,
        genres: genres.iter().map(|g| g.to_string()).collect(),
        runtime,
    }
}

fn demo_record(local: &mut Vec<PlayRecord>, metas: &HashMap<String, MediaMeta>, item_id: &str, ts: i64, seconds: f64) {
    let m = metas.get(item_id).cloned().unwrap_or_default();
    local.push(PlayRecord {
        item_id: item_id.to_string(), series_id: m.series_id, title: m.title,
        episode: m.episode_title, kind: m.kind, start: ts, end: ts + seconds as i64, seconds,
    });
}

fn demo_data() -> (HashMap<String, MediaMeta>, Vec<PlayRecord>) {
    let now = now_unix();
    let (week_start, _) = range_bounds(Range::Week, now);
    let today = day_start(now);
    let mut metas: HashMap<String, MediaMeta> = HashMap::new();
    for (id, series, title, ep, genres) in [
        ("s1-1-1", "s1", "Severance", "Good News About Hell", &["Drama", "Mystery"][..]),
        ("s1-1-2", "s1", "Severance", "Half Loop", &["Drama", "Mystery"][..]),
        ("s1-1-3", "s1", "Severance", "In Perpetuity", &["Drama", "Mystery"][..]),
        ("s1-2-1", "s1", "Severance", "Hello, Ms. Cobel", &["Drama", "Mystery"][..]),
        ("s4-1-1", "s4", "Dark", "Secrets", &["Mystery", "Science Fiction"][..]),
        ("s4-1-2", "s4", "Dark", "Lies", &["Mystery", "Science Fiction"][..]),
        ("s2-1-1", "s2", "The Bear", "System", &["Drama", "Comedy"][..]),
        ("s3-1-1", "s3", "Andor", "Kassa", &["Drama", "Science Fiction"][..]),
        ("s5-1-1", "s5", "Station Eleven", "Wheel of Fire", &["Drama", "Science Fiction"][..]),
    ] {
        metas.insert(id.to_string(), demo_meta(id, "Episode", title, Some(series), ep, series, genres, 2700.0));
    }
    for (id, title, genres, runtime) in [
        ("m1", "Arrival", &["Drama", "Science Fiction"][..], 6960.0),
        ("m3", "Dune", &["Science Fiction", "Adventure"][..], 9300.0),
        ("m4", "Past Lives", &["Romance", "Drama"][..], 6300.0),
    ] {
        metas.insert(id.to_string(), demo_meta(id, "Movie", title, None, "", id, genres, runtime));
    }

    let mut local: Vec<PlayRecord> = Vec::new();
    let days_into_week = ((day_of(now) - day_of(week_start)).clamp(0, 6)) as usize;
    for i in 0..days_into_week {
        let ts = (week_start + (i as i64) * 86400 + 12 * 3600).min((now - 300).max(week_start));
        let ep = match i % 4 { 0 => "s4-1-1", 1 => "s2-1-1", 2 => "s3-1-1", _ => "s5-1-1" };
        demo_record(&mut local, &metas, ep, ts, 2700.0);
    }
    // Today: a Severance binge of four episodes plus a movie earlier in the day.
    let base = (now - 1200).max(today);
    for (i, id) in ["s1-1-1", "s1-1-2", "s1-1-3", "s1-2-1"].iter().enumerate() {
        let ts = (base - ((4 - i) as i64) * 2800).max(today);
        demo_record(&mut local, &metas, id, ts, 2700.0);
    }
    demo_record(&mut local, &metas, "m1", (base - 5 * 2800).max(today), 6960.0);
    // Earlier in the month/year for the other ranges.
    demo_record(&mut local, &metas, "s4-1-2", now - 11 * 86400, 2700.0);
    demo_record(&mut local, &metas, "m4", now - 20 * 86400, 6300.0);
    demo_record(&mut local, &metas, "s2-1-1", now - 36 * 86400, 2700.0);
    demo_record(&mut local, &metas, "s3-1-1", now - 64 * 86400, 2700.0);
    demo_record(&mut local, &metas, "s5-1-1", now - 95 * 86400, 2700.0);
    demo_record(&mut local, &metas, "m1", now - 130 * 86400, 6960.0);
    (metas, local)
}

fn prepare_demo(s: &mut State) {
    let (metas, local) = demo_data();
    let urls: Vec<String> = {
        let mut seen: HashSet<&(String, String)> = HashSet::new();
        metas.values().filter_map(|m| m.poster.as_ref()).filter(|p| seen.insert(*p))
            .filter_map(|p| s.poster_url_w(Some(p), 34.0)).collect()
    };
    s.want_urls(urls, false);

    s.watch_stats.seq = s.watch_stats.seq.wrapping_add(1);
    s.watch_stats.range = Range::Week;
    s.watch_stats.cleared = false;
    s.settings.reporting_hint = Some(true);
    s.watch_stats.cache.clear();
    s.watch_stats.error = None;
    s.watch_stats.raw = Some(Box::new(RawData {
        metas, plugin_used: false, local, ..Default::default()
    }));
}

pub fn seed_demo(s: &mut State) {
    if !enabled(s) { return; }
    prepare_demo(s);
}

/// Writes the demo local sessions to the active profile's real watch store before a headless
/// live scene, so the async fetch path (and the persisted stats cache) can be exercised with
/// realistic shows and posters against the dev fixture.
pub fn seed_demo_records(s: &mut State) {
    if !enabled(s) { return; }
    let Some(session) = s.session.clone() else { return };
    let (_, local) = demo_data();
    splice_core::watch_stats::save_records(&session.server, &session.user_id, &local);
}
