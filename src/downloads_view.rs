//! The Downloads page, the download controls on the detail page and episode rows, the delete
//! confirmation and the titlebar's offline badge.
//!
//! One press on a control that hasn't started downloads; once something is downloading, paused
//! or done, a press opens the app's in-app popover menu (Pause / Resume / Cancel Download…, or
//! Delete Download…), and deleting asks first.

use crate::api::{Episode, Info, Item};
use crate::downloads::{self as dl, Entry, Status};
use crate::icons;
use crate::labs::{self, Lab};
use crate::popover;
use crate::smart_downloads;
use crate::view::{BODY, BUTTON, H2, PAGE_TITLE, SMALL, Ui, button_icon, picture, status};
use crate::State;
use rune::{Align, Cursor, El, HasPopup, Icon, Side, Tx, col, el, icon, row, text};
use rune_kit_core::{Button, ButtonVariant, Dialog, ProgressCircle};

/// "42% · 1.2 of 2.8 GB · 3.1 MB/s", "Paused · 42%", "Downloaded · 2.8 GB"…
pub fn state_text(s: &State, e: &Entry) -> String {
    let pct = (e.fraction() * 100.0).floor() as u32;
    match e.status {
        Status::Done => format!("Downloaded · {}", dl::size(e.total)),
        Status::Downloading => {
            let mut t = format!("{pct}%");
            if e.total > 0 { t.push_str(&format!(" · {} of {}", dl::size(e.done), dl::size(e.total))); }
            if let Some(v) = s.dl.speed.get(&e.id).filter(|v| **v > 0.0) { t.push_str(&format!(" · {}/s", dl::size(*v as u64))); }
            t
        }
        Status::Queued if s.offline => if e.done > 0 { format!("Waiting for the server · {pct}%") } else { "Waiting for the server".into() },
        Status::Queued => if e.done > 0 { format!("Queued · {pct}%") } else { "Queued".into() },
        Status::Paused => format!("Paused · {pct}%"),
        Status::Failed => format!("Failed · {}", e.error.as_deref().unwrap_or("Something went wrong.")),
    }
}

/// The menu for something already downloading, paused, failed or done, as the shared in-app
/// popover anchored under its control.
fn menu(s: &mut State, tx: &mut Tx, anchor: &str, e: &Entry, name: String) {
    let trash = || popover::Item::new("delete", "Cancel Download…").glyph(&icons::TRASH).danger();
    let rows = match e.status {
        Status::Done => vec![popover::Item::new("delete", "Delete Download…").glyph(&icons::TRASH).danger()],
        Status::Queued | Status::Downloading => vec![popover::Item::new("pause", "Pause").glyph(&icons::PAUSE), trash().group(1)],
        Status::Paused | Status::Failed => vec![
            popover::Item::new("resume", if e.status == Status::Failed { "Try Again" } else { "Resume" })
                .glyph(if e.status == Status::Failed { &icons::REFRESH } else { &icons::DOWNLOAD }),
            trash().group(1),
        ],
    };
    let menu = popover::Menu::new(name.clone(), 220.0,
        popover::Anchor::Element { key: anchor.to_owned(), side: Side::Bottom, align: Align::Start }, rows).instant();
    crate::menu::open(s, menu, crate::menu::Action::Download { id: e.id.clone(), name }, tx);
}

/// The ring's tooltip: its percentage, and the bytes when the server reported them
/// ("42% · 590 MB of 1.4 GB").
fn ring_text(e: &Entry) -> String {
    let pct = (e.fraction() * 100.0).floor() as u32;
    match e.status {
        Status::Done => dl::size(e.total),
        _ if e.total > 0 => format!("{pct}% · {} of {}", dl::size(e.done), dl::size(e.total)),
        _ => format!("{pct}%"),
    }
}

fn ring(ui: &Ui, e: &Entry, size: f32) -> El {
    let c = if e.status == Status::Downloading { ui.t.text } else { ui.t.text_secondary };
    ProgressCircle::new(e.fraction() as f32).size(size).color(c).label("Download").build(&ui.k)
        .help(ring_text(e)).a11y_hidden()
}

/// The movie Download button's width: room for its widest state ("Download Failed", "Paused ·
/// 100%") and the same on every state, so its neighbours never move as it changes.
const MOVIE_BUTTON_W: f32 = 180.0;

/// The movie's download button, beside Play. It is rendered from the page's first frame (disabled
/// until `enabled`) at a fixed width, so the action row's layout never moves when the item's
/// details arrive or the download's state changes.
pub fn movie_button(s: &State, ui: &Ui, info: &Info, enabled: bool) -> El {
    let key = "detail/download";
    let idle = |e: El| e.disabled(true).opacity(0.45).cursor(Cursor::Default).hover_fill(ui.t.control_off);
    let Some(e) = s.dl.get(&info.id) else {
        let info = info.clone();
        // The size isn't known until the server answers PlaybackInfo (once downloading starts).
        let b = button_icon(ui, key, Some(&icons::DOWNLOAD), "Download", false)
            .w(MOVIE_BUTTON_W).h(40.0).help("Download");
        return if enabled {
            b.on_press(move |s: &mut State| dl::add(s, vec![dl::movie(&info)]))
        } else {
            idle(b)
        };
    };
    let pct = (e.fraction() * 100.0).floor() as u32;
    let (lead, label): (El, String) = match e.status {
        Status::Done => (icon(&icons::DOWNLOADED, 14.0).color(ui.t.text), "Downloaded".into()),
        Status::Downloading => (ring(ui, e, 14.0), format!("{pct}%")),
        Status::Queued => (ring(ui, e, 14.0), if s.offline { "Waiting".into() } else { "Queued".into() }),
        Status::Paused => (icon(&icons::PAUSE, 12.0).color(ui.t.text), format!("Paused · {pct}%")),
        Status::Failed => (icon(&icons::DOWNLOAD, 14.0).color(ui.danger()), "Download Failed".into()),
    };
    let (entry, name) = (e.clone(), info.title.clone());
    let b = el().key(key).role("button").label(format!("Download: {label}")).help(state_text(s, e))
        .focusable(enabled).w(MOVIE_BUTTON_W).h(40.0).px(18.0).center().radius(8.0).fill(ui.t.control_off)
        .child(row().gap(8.0).items_center().child(lead).child(text(label).font(BUTTON).color(ui.t.text)));
    if enabled {
        b.hover_fill(ui.t.control_track).cursor(Cursor::Pointer)
            .on_press(move |s: &mut State, tx: &mut Tx| menu(s, tx, key, &entry, name.clone()))
    } else {
        idle(b)
    }
}

/// An episode row's download control: a glyph, a progress ring, or a check once downloaded.
pub fn episode_button(s: &State, ui: &Ui, info: &Info, season: Option<String>, ep: &Episode) -> El {
    let key = format!("episode/{}/download", ep.id);
    let base = |label: &str| el().key(key.clone()).role("button").label(label).help(label).focusable(true)
        .size(34.0, 34.0).center().radius(8.0).hover_fill(ui.t.control_track).cursor(Cursor::Pointer).self_center();
    let Some(e) = s.dl.get(&ep.id) else {
        let (info, ep) = (info.clone(), ep.clone());
        return base("Download Episode").child(icon(&icons::DOWNLOAD, 16.0).color(ui.t.text_secondary))
            .on_press(move |s: &mut State| dl::add(s, vec![dl::episode(&info, season.clone(), &ep)]));
    };
    let inner = match e.status {
        Status::Done => icon(&icons::DOWNLOADED, 16.0).color(ui.accent()),
        Status::Downloading | Status::Queued => ring(ui, e, 16.0),
        Status::Paused => el().size(18.0, 18.0).center().child(ring(ui, e, 18.0)).child(el().pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0)).center()
            .child(icon(&icons::PAUSE, 8.0).color(ui.t.text_secondary))),
        Status::Failed => icon(&icons::DOWNLOAD, 16.0).color(ui.danger()),
    };
    let (entry, name, anchor) = (e.clone(), ep.title.clone(), key.clone());
    base(&state_text(s, e)).child(inner)
        .on_press(move |s: &mut State, tx: &mut Tx| menu(s, tx, &anchor, &entry, name.clone()))
}

/// The season Download button's fixed width: room for "Download 12 More" and "12 of 24
/// Downloaded". Its states change in place without moving the rest of the header.
const SEASON_BUTTON_W: f32 = 200.0;

/// The seasons header's download slot while the picked season's episodes are loading: a disabled
/// "Download Season" of the real button's width, replaced in place once they arrive.
pub fn season_button_disabled(ui: &Ui) -> El {
    button_icon(ui, "season/download", Some(&icons::DOWNLOAD), "Download Season", false)
        .w(SEASON_BUTTON_W).h(32.0).px(14.0).disabled(true).opacity(0.45)
        .cursor(Cursor::Default).hover_fill(ui.t.control_off)
}

/// "Download Season" for the picked season's episodes not downloaded yet.
pub fn season_button(s: &State, ui: &Ui, info: &Info, season: Option<String>, eps: &[Episode]) -> El {
    let missing: Vec<&Episode> = eps.iter().filter(|e| s.dl.get(&e.id).is_none()).collect();
    let entries: Vec<&Entry> = eps.iter().filter_map(|e| s.dl.get(&e.id)).collect();
    if !missing.is_empty() {
        let label = if entries.is_empty() { "Download Season".to_string() } else { format!("Download {} More", missing.len()) };
        let new: Vec<Entry> = missing.iter().map(|e| dl::episode(info, season.clone(), e)).collect();
        return button_icon(ui, "season/download", Some(&icons::DOWNLOAD), &label, false)
            .w(SEASON_BUTTON_W).h(32.0).px(14.0)
            .help(label.clone())
            .on_press(move |s: &mut State| dl::add(s, new.clone()));
    }
    let done = entries.iter().filter(|e| e.status == Status::Done).count();
    let label = if done == entries.len() { "Season Downloaded".to_string() } else { format!("{done} of {} Downloaded", entries.len()) };
    // The whole season's size, once the server has reported all of it.
    let known: u64 = entries.iter().map(|e| e.total).sum();
    let help = if done == entries.len() && known > 0 { format!("{label} · {}", dl::size(known)) } else { label.clone() };
    let ids: Vec<String> = entries.iter().map(|e| e.id.clone()).collect();
    let name = format!("{} episodes of {}", ids.len(), info.title);
    button_icon(ui, "season/download", Some(&icons::DOWNLOADED), &label, false)
        .w(SEASON_BUTTON_W).h(32.0).px(14.0).help(help)
        .on_press(move |s: &mut State, tx: &mut Tx| {
            let rows = vec![popover::Item::new("delete", "Delete Season Downloads…").glyph(&icons::TRASH).danger()];
            let menu = popover::Menu::new(name.clone(), 240.0,
                popover::Anchor::Element { key: "season/download".into(), side: Side::Bottom, align: Align::Start }, rows).instant();
            crate::menu::open(s, menu, crate::menu::Action::Season { ids: ids.clone(), name: name.clone() }, tx);
        })
}

/// The titlebar's small "Offline" badge, while the server doesn't answer, with the manual
/// Refresh that asks the server whether it's back.
pub fn offline_badge(s: &State, ui: &Ui) -> El {
    if !s.offline { return el(); }
    offline_badge_only(ui).key("titlebar/offline").label("Offline: showing saved content").help("The server can't be reached. Saved pages and downloads still work.")
        .child(el().w(1.0).h(12.0).fill(ui.t.separator))
        .child(refresh_button(ui, "titlebar/offline/refresh", s.dl.checking))
}

/// The badge's grey pill on its own: the offline glyph and its word, no Refresh. Used beside the
/// titlebar's one (which adds the Refresh) and in a page's header to say what it's showing.
pub fn offline_badge_only(ui: &Ui) -> El {
    row().h(26.0).px(8.0).gap(6.0).items_center().radius(13.0).fill(ui.t.control_off)
        .child(icon(&icons::OFFLINE, 13.0).color(ui.t.text_secondary))
        .child(text("Offline").font(SMALL).color(ui.t.text_secondary))
}

/// The offline "Refresh": one press asks the server now (the retry probe's turn comes anyway),
/// with a brief checking state until the answer lands.
fn refresh_button(ui: &Ui, key: &str, checking: bool) -> El {
    let ink = if checking { ui.t.text_secondary } else { ui.t.text };
    let label = if checking { "Checking…" } else { "Refresh" };
    let b = el().key(key).role("button").label(label).help("Check whether the server is back")
        .focusable(true).h(20.0).px(7.0).gap(4.0).items_center().radius(6.0).fill(ui.t.control_track)
        .child(icon(&icons::REFRESH, 11.0).color(ink))
        .child(text(label).font(SMALL).color(ink));
    if checking {
        b.disabled(true).cursor(Cursor::Default)
    } else {
        b.hover_fill(ui.t.control_off).cursor(Cursor::Pointer).on_press(|s: &mut State| dl::check_now(s))
    }
}

/// The delete confirmation.
pub fn confirm(s: &State, ui: &Ui, layer: &mut Vec<El>) {
    let Some(c) = &s.dl.confirm else { return };
    let ids = c.ids.clone();
    let done = ids.iter().all(|id| s.dl.get(id).is_some_and(|e| e.status == Status::Done));
    let actions = row().w_full().padding(16.0).gap(8.0).justify_end()
        .child(Button::new("Cancel").variant(ButtonVariant::Ghost).on_press(|s: &mut State| s.dl.confirm = None).build(&ui.k).key("confirm/cancel"))
        .child(Button::new(if done { "Delete" } else { "Cancel Download" }).variant(ButtonVariant::Danger)
            .on_press(move |s: &mut State| dl::delete(s, &ids)).build(&ui.k).key("confirm/delete"));
    let title = if done { format!("Delete “{}”?", c.title) } else { format!("Cancel downloading “{}”?", c.title) };
    Dialog::new("downloads/confirm", title).description(c.detail.clone()).width(420.0).fit().open(true)
        .on_close(|s: &mut State| s.dl.confirm = None).child(actions).build(&ui.k, layer);
}

// ── The page ────────────────────────────────────────────────────────────────────────────

pub fn page(s: &State, ui: &Ui) -> El {
    #[cfg(target_arch = "wasm32")]
    {
        let t = &ui.t;
        return col().gap(12.0)
            .child(text("Downloads").font(PAGE_TITLE).color(t.text))
            .child(text("Downloads aren't available on the web yet. Everything streams from your Jellyfin server while the browser is online.")
                .font(SMALL).color(t.text_secondary).wrap());
    }
    let t = &ui.t;
    let entries = &s.dl.entries;
    let summary = if entries.is_empty() { String::new() } else {
        let n = entries.len();
        let active = entries.iter().filter(|e| e.status == Status::Downloading).count();
        let device = if cfg!(target_os = "windows") { "this PC" } else { "this Mac" };
        let mut t = format!("{n} {} · {} on {device}", if n == 1 { "item" } else { "items" }, dl::size(s.dl.disk_bytes()));
        if active > 0 { t.push_str(&format!(" · {active} downloading")); }
        t
    };
    let mut title = col().gap(3.0).child(text("Downloads").font(PAGE_TITLE).color(t.text));
    if !summary.is_empty() { title = title.child(text(summary).font(SMALL).color(t.text_secondary)); }
    let smart_lab = labs::enabled(s, Lab::SmartDownloads);
    let mut head = row().w_full().items_center().gap(8.0).child(title.grow(1.0));
    // Smart Downloads lab: the settings popover and travel mode.
    if smart_lab && !s.offline {
        head = head.child(button_icon(ui, "downloads/smart-global", Some(&icons::CHECK), "Smart Downloads", false)
            .h(34.0).px(14.0).has_popup(HasPopup::Dialog).expanded(s.smart.panel_open)
            .help("Smart Downloads settings")
            .on_press(|s: &mut State, tx: &mut Tx| smart_downloads::toggle_global(s, tx)));
        head = head.child(button_icon(ui, "downloads/travel", Some(&icons::DOWNLOAD), "Download for a trip…", false)
            .h(34.0).px(14.0).help("Queue downloads for being offline within a size budget")
            .on_press(|s: &mut State| smart_downloads::open_travel(s)));
    }
    // Where the files are, for dragging them elsewhere or opening them by hand.
    if !entries.is_empty() {
        let (open_label, show_help) = if cfg!(target_os = "windows") {
            ("Open in Explorer", "Show downloads in folder")
        } else {
            ("Open in Finder", "Show downloads in Finder")
        };
        head = head.child(button_icon(ui, "downloads/finder", Some(&icons::FOLDER), open_label, false)
            .h(34.0).px(14.0).help(show_help)
            .on_press(|_: &mut State| dl::reveal_in_finder()));
    }
    let mut c = col().gap(28.0).child(head);
    if s.offline {
        c = c.child(row().key("downloads/offline").gap(8.0).items_center()
            .child(icon(&icons::OFFLINE, 13.0).color(t.text_secondary))
            .child(text("Offline: showing downloads. New videos play when the server is back.").font(SMALL).color(t.text_secondary).wrap().grow(1.0))
            .child(refresh_button(ui, "downloads/offline/refresh", s.dl.checking)));
    }
    if entries.is_empty() {
        return c.child(status(ui, "Nothing downloaded yet. Movies and episodes you download play here without the server.", false, crate::retry)
            .key("downloads/empty").transition(rune::Transition::none()));
    }
    let mut movies: Vec<&Entry> = entries.iter().filter(|e| e.kind != "Episode").collect();
    movies.sort_by(|a, b| a.title.to_lowercase().cmp(&b.title.to_lowercase()));
    if !movies.is_empty() {
        c = c.child(movies.iter().fold(col().key("downloads/movies").w_full().gap(6.0).child(text("Movies").font(H2).color(t.text).pb(6.0)),
            |col, e| col.child(entry_row(s, ui, e))));
    }
    let mut shows: Vec<(String, String)> = Vec::new();
    for e in entries.iter().filter(|e| e.kind == "Episode") {
        let id = e.series_id.clone().unwrap_or_default();
        if !shows.iter().any(|x| x.0 == id) { shows.push((id, e.series.clone())); }
    }
    shows.sort_by(|a, b| a.1.to_lowercase().cmp(&b.1.to_lowercase()));
    for (series_id, name) in shows {
        let mut eps: Vec<&Entry> = entries.iter().filter(|e| e.kind == "Episode" && e.series_id.as_deref().unwrap_or_default() == series_id).collect();
        eps.sort_by_key(|e| (e.season.unwrap_or(0), e.number.unwrap_or(0)));
        let first = eps[0];
        let item = Item {
            id: series_id.clone(), kind: "Series".into(), series_id: None, season_id: None, title: name.clone(), sub: String::new(),
            image: first.poster.clone(), backdrop: first.backdrop.clone(), logo: first.logo.clone(), year: first.year.clone(),
            image_hash: None, backdrop_hash: None, original: String::new(), ..Default::default()
        };
        let count = format!("{} {}", eps.len(), if eps.len() == 1 { "episode" } else { "episodes" });
        let mut title_row = row().gap(8.0).items_center().child(text(name.as_str()).font(H2).color(t.text));
        let mut header = row().key(format!("downloads/show/{series_id}")).role("link").label(name.as_str()).focusable(true)
            .gap(12.0).items_center().pb(6.0).cursor(Cursor::Pointer);
        let show_smart = smart_lab && smart_downloads::show_on(s, &series_id);
        if show_smart { title_row = title_row.child(smart_downloads::smart_pill(ui)); }
        header = header
            .child(picture(s, ui, format!("downloads/show/{series_id}"), s.poster_url_w(first.poster.as_ref(), 36.0), None, &name).size(36.0, 54.0).radius(4.0).clip_rounded(4.0))
            .child(col().gap(2.0).grow(1.0).child(title_row).child(text(count).font(SMALL).color(t.text_secondary)));
        if smart_lab && !s.offline {
            let (anchor, sid) = (format!("downloads/show/{series_id}/smart"), series_id.clone());
            header = header.child(action(ui, anchor.clone(), &icons::MORE, if show_smart { "Smart Downloads options" } else { "Smart Downloads" })
                .on_press(move |s: &mut State, tx: &mut Tx| smart_downloads::open_show_menu(s, tx, &anchor, &sid)));
        }
        header = header.on_press(move |s: &mut State, tx: &mut rune::Tx| crate::open_item(s, &item, Some(tx)));        c = c.child(eps.iter().fold(col().key(format!("downloads/showcol/{series_id}")).w_full().gap(6.0).child(header), |col, e| col.child(entry_row(s, ui, e))));
    }
    c
}

fn action(ui: &Ui, key: String, glyph: &'static Icon, label: &str) -> El {
    el().key(key).role("button").label(label).help(label).focusable(true).size(32.0, 32.0).center().radius(8.0)
        .hover_fill(ui.t.control_track).cursor(Cursor::Pointer)
        .child(icon(glyph, 15.0).color(ui.t.text_secondary))
}

fn entry_row(s: &State, ui: &Ui, e: &Entry) -> El {
    let t = &ui.t;
    let episode = e.kind == "Episode";
    let thumb = if episode {
        picture(s, ui, format!("downloads/{}", e.id), s.still_url_w(e.still.as_ref(), 128.0), None, &e.title).size(128.0, 72.0)
    } else {
        picture(s, ui, format!("downloads/{}", e.id), s.poster_url_w(e.poster.as_ref(), 48.0), None, &e.title).size(48.0, 72.0)
    }.radius(6.0).clip_rounded(6.0);
    let title = if episode {
        match e.code() { c if c.is_empty() => e.title.clone(), c => format!("{c} · {}", e.title) }
    } else if e.year.is_empty() || e.title.contains(&e.year) { e.title.clone() } else { format!("{} ({})", e.title, e.year) };
    let state = text(state_text(s, e)).font(SMALL)
        .color(if e.status == Status::Failed { ui.danger() } else { t.text_secondary }).truncate();
    let mut title_row = row().gap(7.0).items_center().child(text(title.as_str()).font(BODY).color(t.text).truncate().shrink().min_w(0.0));
    if labs::enabled(s, Lab::SmartDownloads) && e.smart { title_row = title_row.child(smart_downloads::smart_pill(ui)); }
    let mut info = col().gap(5.0).grow(1.0).shrink().min_w(0.0)
        .child(title_row)
        .child(state);
    if e.status != Status::Done {
        let fill = if e.status == Status::Downloading { ui.accent() } else { t.text_secondary };
        info = info.child(el().w_full().max_w(360.0).h(4.0).radius(2.0).fill(t.edge)
            .child(el().h_full().w_frac(e.fraction() as f32).radius(2.0).fill(fill)));
    }
    let id = e.id.clone();
    let mut actions = row().gap(2.0).items_center();
    match e.status {
        Status::Done => {
            let (id, title, sub, resume) = (e.id.clone(), if episode { e.series.clone() } else { e.title.clone() },
                if episode { e.title.clone() } else { e.year.clone() }, e.resume);
            actions = actions.child(action(ui, format!("downloads/{}/play", e.id), &icons::PLAY, "Play")
                .on_press(move |s: &mut State| crate::playback::play(s, id.clone(), title.clone(), sub.clone(), resume)));
        }
        Status::Queued | Status::Downloading => {
            let id = id.clone();
            actions = actions.child(action(ui, format!("downloads/{}/pause", e.id), &icons::PAUSE, "Pause").on_press(move |s: &mut State| dl::pause(s, &id)));
        }
        Status::Paused | Status::Failed => {
            let id = id.clone();
            let label = if e.status == Status::Failed { "Try Again" } else { "Resume" };
            actions = actions.child(action(ui, format!("downloads/{}/resume", e.id), &icons::DOWNLOAD, label).on_press(move |s: &mut State| dl::resume(s, &id)));
        }
    }
    let (del_id, name) = (id.clone(), e.title.clone());
    let delete_label = if e.status == Status::Done { "Delete Download" } else { "Cancel Download" };
    actions = actions.child(action(ui, format!("downloads/{}/delete", e.id), if e.status == Status::Done { &icons::TRASH } else { &icons::CLOSE }, delete_label)
        .on_press(move |s: &mut State| dl::ask_delete(s, vec![del_id.clone()], name.clone())));

    // A press on the row plays what's downloaded, and opens the page of what isn't yet.
    let entry = e.clone();
    row().key(format!("downloads/{}", e.id)).role("button").label(title.as_str()).focusable(true)
        .w_full().gap(14.0).padding(6.0).items_center().radius(10.0).hover_fill(t.hover).cursor(Cursor::Pointer)
        .child(thumb).child(info).child(actions)
        .on_press(move |s: &mut State, tx: &mut rune::Tx| open(s, &entry, tx))
}

fn open(s: &mut State, e: &Entry, tx: &mut rune::Tx) {
    if e.status == Status::Done {
        let (title, sub) = if e.kind == "Episode" { (e.series.clone(), e.title.clone()) } else { (e.title.clone(), e.year.clone()) };
        crate::playback::play(s, e.id.clone(), title, sub, e.resume);
        return;
    }
    let item = if e.kind == "Episode" {
        Item { id: e.id.clone(), kind: "Episode".into(), series_id: e.series_id.clone(), season_id: e.season_id.clone(), title: e.series.clone(),
            sub: e.title.clone(), image: e.poster.clone(), backdrop: e.backdrop.clone(), logo: e.logo.clone(), year: e.year.clone(),
            image_hash: None, backdrop_hash: None, original: String::new(), ..Default::default() }
    } else {
        Item { id: e.id.clone(), kind: e.kind.clone(), series_id: None, season_id: None, title: e.title.clone(), sub: e.year.clone(),
            image: e.poster.clone(), backdrop: e.backdrop.clone(), logo: e.logo.clone(), year: e.year.clone(),
            image_hash: None, backdrop_hash: None, original: String::new(), ..Default::default() }
    };
    crate::open_item(s, &item, Some(tx));
}
