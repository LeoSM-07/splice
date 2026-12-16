//! Watch stats page UI, loading orchestration and demo data over `splice_core::watch_stats`.

pub use splice_core::watch_stats::*;
use crate::api::{self, Session};
use crate::labs::{self, Lab};
use crate::view::{SMALL, Ui};
use crate::State;
use rune::tok::TextStyle;
use rune::{Color, Cursor, El, GrowthSpec, Link, Span, Transition, Tx, col, el, rich, row, text};
use std::collections::{HashMap, HashSet};

const ROW: TextStyle = TextStyle::new(13.0, 400.0);
const ACTION: TextStyle = TextStyle::new(13.0, 500.0);
const GROUP: TextStyle = TextStyle::new(11.0, 600.0);
const BIG: TextStyle = TextStyle::new(24.0, 400.0).tracking(-0.02);
const TINY: TextStyle = TextStyle::new(10.5, 400.0);
fn accent() -> Color { Color::srgb(0x4392f7) }

// ── Lab gate ─────────────────────────────────────────────────────────────────────────

pub fn enabled(s: &State) -> bool { labs::enabled(s, Lab::WatchStats) }

fn clear_history(s: &mut State) {
    if !enabled(s) { return; }
    let Some(session) = s.session.clone() else { return };
    splice_core::watch_stats::clear_records(&session.server, &session.user_id);
    s.watch_stats.cleared = true;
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

/// Hint used inside the Labs warning row (same warning tone as the skip/trickplay hints).
pub fn labs_hint_widget(ui: &Ui) -> El {
    reporting_hint_widget(ui, ui.k.c.warning.fg)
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
/// reload its data on the new source: installing the plugin switches from estimated history to
/// the plugin's exact events (and removes the warning); losing it switches back.
pub fn on_reporting_changed(s: &mut crate::State, old: Option<bool>, new: Option<bool>) {
    if old == new || !enabled(s) { return; }
    if s.screen != crate::Screen::Settings || s.settings.section != crate::settings::Section::WatchStats { return; }
    let source_changed = old == Some(false) || new == Some(false);
    if source_changed { refresh(s); }
}

// ── State and loading ─────────────────────────────────────────────────────────────────

enum LoadState {
    Idle,
    Loading,
    Ready(Box<RawData>),
    Failed(String),
}

pub struct WatchUi {
    pub range: Range,
    load: LoadState,
    key: String,
    seq: u64,
    cleared: bool,
}

impl Default for WatchUi {
    fn default() -> Self {
        WatchUi { range: Range::Week, load: LoadState::Idle, key: String::new(), seq: 0, cleared: false }
    }
}

impl WatchUi {
    pub fn reset(&mut self) { *self = WatchUi::default(); }
}

pub fn on_open(s: &mut State) {
    if !enabled(s) { return; }
    s.watch_stats.cleared = false;
    refresh_server_hint(s);
    refresh(s);
}

pub fn refresh(s: &mut State) {
    if !enabled(s) {
        s.watch_stats.load = LoadState::Idle;
        return;
    }
    let Some(session) = s.session.clone() else { return };
    let key = format!("{}|{}", session.server, session.user_id);
    let offline = s.offline;
    let plugin_missing = s.settings.reporting_hint;
    let seq = s.watch_stats.seq.wrapping_add(1);
    s.watch_stats.seq = seq;
    s.watch_stats.key = key.clone();
    s.watch_stats.load = LoadState::Loading;
    let work = session.clone();
    s.run(move || fetch_data(&work, offline, plugin_missing), move |s, r| {
        if s.watch_stats.seq != seq || s.watch_stats.key != key || !enabled(s) { return; }
        s.watch_stats.load = match r {
            Ok(data) => LoadState::Ready(Box::new(data)),
            Err(e) => LoadState::Failed(e),
        };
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
                    tx.animated();
                })
                .child(text(r.label()).font(ROW)
                    .color(if on { t.text } else { t.text_secondary }))
        );
    }
    row().key("stats/range-row").w_full().items_center().gap(12.0).child(track)
}

fn stat_cell(ui: &Ui, label: &str, value: &str) -> El {
    let t = &ui.t;
    col().key(format!("stats/stat/{label}")).grow(1.0).shrink().min_w(0.0).px(18.0).py(16.0).gap(3.0)
        .child(text(value.to_owned()).key(format!("stats/stat-value/{label}")).font(BIG).color(t.text))
        .child(text(label.to_owned()).font(SMALL).color(t.text_secondary))
}

fn summary_card(ui: &Ui, st: &Stats) -> El {
    row().key("stats/summary").w_full().radius(12.0).clip_rounded(12.0)
        .fill(card_fill(ui)).border(1.0, card_border(ui))
        .child(stat_cell(ui, "Watched", &format_hours(st.watched)))
        .child(el().w(1.0).h(54.0).fill(divider(ui)))
        .child(stat_cell(ui, "Episodes", &st.episodes.to_string()))
        .child(el().w(1.0).h(54.0).fill(divider(ui)))
        .child(stat_cell(ui, "Movies", &st.movies.to_string()))
}

fn chart_card(ui: &Ui, range: Range, buckets: &[Bucket]) -> El {
    let t = &ui.t;
    let max = buckets.iter().map(|b| b.secs).fold(0.0f64, f64::max);
    let title = match range {
        Range::Week => "Watch time by day",
        Range::Month => "Watch time by day",
        Range::Year => "Watch time by month",
    };
    let gap = if buckets.len() > 16 { 2.0 } else { 4.0 };
    let chart_h = 88.0f32;
    let mut bars = row().key("stats/chart/bars").w_full().h(chart_h).items_end().gap(gap);
    let mut labels = row().key("stats/chart/labels").w_full().h(14.0).gap(gap);
    for (i, b) in buckets.iter().enumerate() {
        let h = if max > 0.0 && b.secs > 0.0 {
            ((b.secs / max) as f32 * (chart_h - 3.0)).max(2.0)
        } else { 0.0 };
        let name = if b.label.is_empty() { (i + 1).to_string() } else { b.label.clone() };
        bars = bars.child(
            col().key(format!("stats/chart/bar/{i}")).grow(1.0).shrink().min_w(0.0).h_full()
                .justify_end().items_center()
                .child(el().w_full().h(h).radius(2.0).fill(accent())
                    .help(format!("{name}: {}", format_hours(b.secs))))
        );
        labels = labels.child(
            el().key(format!("stats/chart/label/{i}")).grow(1.0).shrink().min_w(0.0).center()
                .child(text(b.label.clone()).font(TINY).color(t.text_secondary))
        );
    }
    let head = row().key("stats/chart/head").w_full().px(18.0).pt(14.0).pb(10.0).gap(10.0).items_center()
        .child(text(title).font(ROW).color(t.text).grow(1.0).shrink().min_w(0.0))
        .children((max > 0.0).then(|| text(format!("Peak {}", format_hours(max))).font(SMALL).color(t.text_secondary)));
    let body = col().key("stats/chart/body").w_full().px(18.0).pt(6.0).pb(14.0).gap(6.0)
        .child(bars)
        .child(el().w_full().h(1.0).fill(divider(ui)))
        .child(labels);
    card(ui, vec![head, body])
}

fn poster_el(s: &State, ui: &Ui, key: String, poster: &Option<(String, String)>, hash: &Option<String>, title: &str, w: f32) -> El {
    let url = s.poster_url_w(poster.as_ref(), w);
    crate::view::picture(s, ui, key.clone(), url, hash.as_ref(), title)
        .key(format!("{key}/pic")).size(w, w * 1.5).radius(5.0).clip_rounded(5.0)
}

fn shows_card(s: &State, ui: &Ui, st: &Stats) -> El {
    let t = &ui.t;
    let rows: Vec<El> = if st.shows.is_empty() {
        vec![row().key("stats/shows/empty").w_full().px(18.0).py(14.0)
            .child(text("No episodes watched in this period.").font(SMALL).color(t.text_secondary))]
    } else {
        st.shows.iter().enumerate().map(|(i, show)| {
            row().key(format!("stats/show/{i}")).w_full().px(18.0).py(10.0).gap(12.0).items_center()
                .child(poster_el(s, ui, format!("stats/show-poster/{i}"), &show.poster, &show.poster_hash, &show.title, 34.0))
                .child(col().gap(2.0).grow(1.0).shrink().min_w(0.0)
                    .child(text(show.title.clone()).font(ROW).color(t.text).truncate())
                    .child(text(format!("{} {} · {}", show.episodes, if show.episodes == 1 { "episode" } else { "episodes" }, format_hours(show.seconds)))
                        .font(SMALL).color(t.text_secondary).truncate()))
        }).collect()
    };
    section(ui, "Top shows", card(ui, rows))
}

fn genres_card(ui: &Ui, st: &Stats) -> El {
    let t = &ui.t;
    let rows: Vec<El> = if st.genres.is_empty() {
        vec![row().key("stats/genres/empty").w_full().px(18.0).py(14.0)
            .child(text("Genres will appear here once you've watched something.").font(SMALL).color(t.text_secondary).wrap())]
    } else {
        st.genres.iter().enumerate().map(|(i, g)| {
            let ratio = g.ratio.clamp(0.02, 1.0);
            let mut bar = row().w_full().h(4.0).radius(2.0).clip_rounded(2.0).fill(t.control_track)
                .child(el().grow(ratio).h_full().fill(accent().alpha(0.78)));
            if ratio < 1.0 { bar = bar.child(el().grow(1.0 - ratio).h_full()); }
            col().key(format!("stats/genre/{i}")).w_full().px(18.0).py(10.0).gap(7.0)
                .child(row().w_full().items_center().gap(10.0)
                    .child(text(g.name.clone()).font(ROW).color(t.text).grow(1.0).shrink().min_w(0.0).truncate())
                    .child(text(format_hours(g.seconds)).font(SMALL).color(t.text_secondary)))
                .child(bar)
        }).collect()
    };
    section(ui, "Top genres", card(ui, rows))
}

fn binge_card(s: &State, ui: &Ui, st: &Stats) -> El {
    let t = &ui.t;
    let row_content = match &st.binge {
        Some(b) => row().key("stats/binge").w_full().px(18.0).py(12.0).gap(12.0).items_center()
            .child(poster_el(s, ui, "stats/binge-poster".into(), &b.poster, &b.poster_hash, &b.title, 38.0))
            .child(col().gap(3.0).grow(1.0).shrink().min_w(0.0)
                .child(text(b.title.clone()).font(ROW).color(t.text).truncate())
                .child(text(format!("{} {} on {}", b.count, if b.count == 1 { "episode" } else { "episodes" }, b.day_label))
                    .font(SMALL).color(t.text_secondary).wrap())),
        None => row().key("stats/binge").w_full().px(18.0).py(14.0)
            .child(text("No episodes watched in this period.").font(SMALL).color(t.text_secondary)),
    };
    section(ui, "Longest binge", card(ui, vec![row_content]))
}

fn loading_card(ui: &Ui) -> El {
    card(ui, vec![row().key("stats/loading").w_full().px(18.0).py(18.0)
        .child(text("Loading watch history…").font(SMALL).color(ui.t.text_secondary))])
        .key("stats/loading-card").transition(Transition::opacity().springs(crate::view::springs()))
}

fn error_card(s: &State, ui: &Ui, error: &str) -> El {
    let t = &ui.t;
    let _ = s;
    let retry = text("Retry").key("stats/retry").role("button").label("Retry").focusable(true)
        .font(ACTION).color(accent()).cursor(Cursor::Pointer).hover_brightness(1.2)
        .on_press(|s: &mut State, tx: &mut Tx| { refresh(s); tx.animated(); });
    card(ui, vec![
        row().key("stats/error").w_full().px(18.0).py(16.0).gap(14.0).items_center()
            .child(col().gap(3.0).grow(1.0).shrink().min_w(0.0)
                .child(text("Couldn't load watch history").font(ROW).color(t.text))
                .child(text(error.to_owned()).font(SMALL).color(t.text_secondary).wrap()))
            .child(retry),
    ]).key("stats/error-card").transition(Transition::opacity().springs(crate::view::springs()))
}

pub fn page(s: &State, ui: &Ui) -> El {
    if !enabled(s) { return el(); }
    let t = &ui.t;
    let show_hint = s.settings.reporting_hint == Some(true);
    // A growth stack owns every top-level block below the range picker. Each block has a stable
    // key, so a warning or a stats section coming or going expands/collapses its own row and
    // slides the rows below from where they were, instead of reusing a neighbour's rect.
    let mut body = col().key("stats/page").w_full().gap(18.0).growth(GrowthSpec::default());
    if show_hint {
        body = body.child(card(ui, vec![
            row().key("stats/reporting-hint").w_full().px(18.0).py(14.0).items_center()
                .child(col().w_full().grow(1.0).shrink().min_w(0.0)
                    .child(reporting_hint_widget(ui, ui.k.c.warning.fg))),
        ]).key("stats/hint").transition(Transition::opacity().springs(crate::view::springs())));
    }
    body = body.child(range_bar(s, ui));
    match &s.watch_stats.load {
        LoadState::Idle | LoadState::Loading => body = body.child(loading_card(ui)),
        LoadState::Failed(e) => body = body.child(error_card(s, ui, e)),
        LoadState::Ready(raw) => {
            let now = now_unix();
            let st = compute(raw, s.watch_stats.range, now);
            body = body
                .child(summary_card(ui, &st))
                .child(section(ui, "Activity", chart_card(ui, s.watch_stats.range, &st.buckets)))
                .child(shows_card(s, ui, &st))
                .child(genres_card(ui, &st))
                .child(binge_card(s, ui, &st));

            let note = st.source.note(raw, st.local_count, s.session.as_ref());
            let clear = text("Clear watch history").key("stats/clear").role("button")
                .label("Clear watch history").help("Remove sessions Splice recorded on this device")
                .focusable(true).font(ACTION).color(ui.danger()).cursor(Cursor::Pointer)
                .hover_brightness(1.25)
                .on_press(|s: &mut State, tx: &mut Tx| { clear_history(s); tx.animated(); });
            let mut foot = row().key("stats/footer/actions").w_full().gap(12.0).items_center().child(clear);
            if s.watch_stats.cleared {
                foot = foot.child(text("Local watch history cleared. Jellyfin's own played history stays on the server.")
                    .key("stats/cleared").font(SMALL).color(t.text_secondary).wrap());
            }
            body = body.child(col().key("stats/footer").w_full().gap(10.0)
                .child(text(note).key("stats/source-note").font(SMALL).color(t.text_secondary).wrap())
                .child(foot));
        }
    }
    body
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
        runtime, last_played: None, play_count: 0,
    }
}

fn demo_record(local: &mut Vec<PlayRecord>, metas: &HashMap<String, MediaMeta>, item_id: &str, ts: i64, seconds: f64) {
    let m = metas.get(item_id).cloned().unwrap_or_default();
    local.push(PlayRecord {
        item_id: item_id.to_string(), series_id: m.series_id, title: m.title,
        episode: m.episode_title, kind: m.kind, start: ts, end: ts + seconds as i64, seconds,
    });
}

pub fn seed_demo(s: &mut State) {
    if !enabled(s) { return; }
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
    // One item only in Jellyfin's approximate UserData (no local session): exercises the
    // estimated-history path in the demo.
    if let Some(m) = metas.get_mut("m3") {
        m.last_played = Some(now - 9 * 86400);
        m.play_count = 1;
    }
    demo_record(&mut local, &metas, "s4-1-2", now - 11 * 86400, 2700.0);
    demo_record(&mut local, &metas, "m4", now - 20 * 86400, 6300.0);
    demo_record(&mut local, &metas, "s2-1-1", now - 36 * 86400, 2700.0);
    demo_record(&mut local, &metas, "s3-1-1", now - 64 * 86400, 2700.0);
    demo_record(&mut local, &metas, "s5-1-1", now - 95 * 86400, 2700.0);
    demo_record(&mut local, &metas, "m1", now - 130 * 86400, 6960.0);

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
    s.watch_stats.load = LoadState::Ready(Box::new(RawData {
        metas, plugin_used: false, local, ..Default::default()
    }));
}
