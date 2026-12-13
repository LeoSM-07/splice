//! The player screen: video, a top bar (Back, title) and bottom controls that hide while
//! playing. Always dark, whatever the system appearance.

use crate::State;
use crate::playback::{self as pb, Playing, SPEEDS, clock};
use rune::tok::TextStyle;
use crate::icons;
use rune::{Color, Cursor, Drag, El, Icon, Phase, PopupMenu, SurfaceFit, Tx, col, el, icon, row, text};

const LABEL: TextStyle = TextStyle::new(13.0, 600.0);
const SMALL: TextStyle = TextStyle::new(12.5, 500.0);
const TITLE: TextStyle = TextStyle::new(16.0, 650.0);

fn white(a: f32) -> Color { Color::srgb(0xffffff).alpha(a) }
fn black(a: f32) -> Color { Color::srgb(0x000000).alpha(a) }

fn control(key: &str, label: &str) -> El { tool(key, None, label, Some(label)) }

/// A control: a glyph, optional words beside it, and the label a screen reader says.
fn tool(key: &str, glyph: Option<&'static Icon>, label: &str, words: Option<&str>) -> El {
    let mut r = row().key(key).role("button").label(label).help(label).focusable(true).h(32.0).px(9.0).gap(6.0)
        .items_center().radius(7.0).cursor(Cursor::Pointer)
        .hover_fill(white(0.14)).press_fill(white(0.22));
    if let Some(g) = glyph { r = r.child(icon(g, 16.0).color(white(1.0)).a11y_hidden()); }
    if let Some(w) = words { r = r.child(text(w).font(LABEL).color(white(1.0)).a11y_hidden()); }
    r
}

pub fn player(p: &Playing, lead: f32) -> El {
    let visible = p.controls_visible();
    let mut root = el().key("player").pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0)).fill(black(1.0))
        .on_pointer_move(|s: &mut State, _| pb::poke(s))
        .child(el().key("player/video").w_full().h_full().native_surface(&p.surface, SurfaceFit::Fit)
            .on_press(|s: &mut State, tx: &mut Tx| { tx.instant(); pb::toggle_pause(s) }));
    if !visible { root = root.cursor(Cursor::Hidden); }

    // Centre: errors, and loading/buffering.
    if let Some(e) = &p.error {
        root = root.child(col().pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0)).center().gap(14.0)
            .child(text(e.as_str()).font(LABEL).color(white(0.9)).wrap().max_w(520.0))
            .child(control("player/error-back", "Back").fill(white(0.12))
                .on_press(|s: &mut State, tx: &mut Tx| pb::stop(s, Some(tx)))));
    } else if p.player.is_none() || !p.snap.loaded || p.snap.buffering {
        root = root.child(el().pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0)).center()
            .child(text("Loading…").font(LABEL).color(white(0.8))));
    }
    if !visible { return root; }

    let top = row().key("player/top").pin(Some(0.0), Some(0.0), Some(0.0), None).h(72.0)
        .pl(16.0f32.max(lead + 8.0)).pr(16.0).gap(14.0).items_center().window_drag()
        .linear_gradient(std::f32::consts::PI, [(0.0, black(0.7)), (1.0, black(0.0))])
        .child(tool("player/back", Some(&icons::CHEVRON_LEFT), "Back", Some("Back")).fill(white(0.1))
            .on_press(|s: &mut State, tx: &mut Tx| pb::stop(s, Some(tx))))
        .child(col().gap(2.0).shrink().min_w(0.0)
            .child(text(p.title.as_str()).font(TITLE).color(white(1.0)).truncate())
            .child(text(p.subtitle.as_str()).font(SMALL).color(white(0.7)).truncate()));

    let (pos, dur) = (p.position(), p.snap.duration);
    let frac = if dur > 0.0 { (pos / dur).clamp(0.0, 1.0) as f32 } else { 0.0 };
    let seek = el().key("player/seek").w_full().h(22.0).items_center().cursor(Cursor::Pointer)
        .child(el().w_full().h(5.0).radius(2.5).fill(white(0.25))
            .child(el().h_full().w_frac(frac).radius(2.5).fill(white(0.95))))
        .on_drag(|s: &mut State, d: &mut Drag, tx: &mut Tx| scrub_seek(s, d, tx));

    let vol = if p.snap.muted { 0.0 } else { p.vol_scrub.unwrap_or(p.snap.volume) };
    let volume = el().key("player/volume").w(90.0).h(22.0).items_center().cursor(Cursor::Pointer)
        .child(el().w_full().h(4.0).radius(2.0).fill(white(0.25))
            .child(el().h_full().w_frac((vol / 100.0).clamp(0.0, 1.0) as f32).radius(2.0).fill(white(0.9))))
        .on_drag(|s: &mut State, d: &mut Drag, tx: &mut Tx| scrub_volume(s, d, tx));

    let has = |kind: &str| p.snap.tracks.iter().any(|t| t.kind == kind);
    let mut buttons = row().w_full().gap(4.0).items_center()
        .child(if p.snap.paused { tool("player/play", Some(&icons::PLAY), "Play", None) } else { tool("player/play", Some(&icons::PAUSE), "Pause", None) }
            .on_press(|s: &mut State, tx: &mut Tx| { tx.instant(); pb::toggle_pause(s) }))
        .child(tool("player/back10", Some(&icons::SKIP_BACK), "Back 10 seconds", Some("10")).on_press(|s: &mut State| pb::seek_by(s, -10.0)))
        .child(tool("player/fwd10", Some(&icons::SKIP_FORWARD), "Forward 10 seconds", Some("10")).on_press(|s: &mut State| pb::seek_by(s, 10.0)))
        .child(tool("player/fwd30", Some(&icons::SKIP_FORWARD), "Forward 30 seconds", Some("30")).on_press(|s: &mut State| pb::seek_by(s, 30.0)))
        .child(text(format!("{} / −{}", clock(pos), clock(dur - pos))).font(SMALL).color(white(0.85)).ml(10.0))
        .child(el().grow(1.0));
    if has("audio") {
        buttons = buttons.child(tool("player/audio", Some(&icons::AUDIO), "Audio", None).on_press(|s: &mut State, tx: &mut Tx| tracks_menu(s, tx, "audio")));
    }
    if has("sub") {
        buttons = buttons.child(tool("player/subs", Some(&icons::SUBTITLES), "Subtitles", None).on_press(|s: &mut State, tx: &mut Tx| tracks_menu(s, tx, "sub")));
    }
    buttons = buttons
        .child(tool("player/speed", Some(&icons::SPEED), "Speed", Some(&format!("{}×", trim(p.snap.speed)))).on_press(speed_menu))
        .child(if p.snap.muted || p.snap.volume == 0.0 { tool("player/mute", Some(&icons::MUTED), "Unmute", None) } else { tool("player/mute", Some(&icons::VOLUME), "Mute", None) }
            .on_press(|s: &mut State| pb::toggle_mute(s)))
        .child(volume)
        .child(if p.full_screen { tool("player/full", Some(&icons::SHRINK), "Exit Full Screen", None) } else { tool("player/full", Some(&icons::EXPAND), "Full Screen", None) }
            .on_press(|s: &mut State, tx: &mut Tx| pb::toggle_full_screen(s, tx)));

    let bottom = col().key("player/bottom").pin(Some(0.0), None, Some(0.0), Some(0.0)).px(20.0).pt(40.0).pb(14.0).gap(6.0)
        .linear_gradient(std::f32::consts::PI, [(0.0, black(0.0)), (1.0, black(0.75))])
        .child(seek).child(buttons);
    root.child(top).child(bottom)
}

fn trim(v: f64) -> String {
    let s = format!("{v:.2}");
    s.trim_end_matches('0').trim_end_matches('.').to_string()
}

fn scrub_seek(s: &mut State, d: &mut Drag, tx: &mut Tx) {
    let Some(p) = s.playing.as_mut() else { return };
    let at = (d.x / d.w.max(1.0)).clamp(0.0, 1.0) as f64 * p.snap.duration;
    tx.instant();
    if d.phase == Phase::Up {
        p.scrub = None;
        if !d.cancelled() { pb::seek_to(s, at); }
    } else {
        p.scrub = Some(at);
        pb::poke(s);
    }
}

fn scrub_volume(s: &mut State, d: &mut Drag, tx: &mut Tx) {
    let Some(p) = s.playing.as_mut() else { return };
    let v = (d.x / d.w.max(1.0)).clamp(0.0, 1.0) as f64 * 100.0;
    tx.instant();
    if d.phase == Phase::Up {
        p.vol_scrub = None;
        if !d.cancelled() { pb::set_volume(s, v); }
    } else {
        p.vol_scrub = Some(v);
        pb::poke(s);
    }
}

/// mpv's audio or subtitle tracks as a native menu.
fn tracks_menu(s: &mut State, tx: &mut Tx, kind: &'static str) {
    let Some(p) = s.playing.as_ref() else { return };
    let mut items: Vec<(String, String)> = Vec::new();
    if kind == "sub" { items.push(("no".into(), "Off".into())); }
    let mut selected = "no".to_string();
    for t in p.snap.tracks.iter().filter(|t| t.kind == kind) {
        if t.selected { selected = t.id.to_string(); }
        items.push((t.id.to_string(), t.label()));
    }
    let menu = PopupMenu::picker(items.iter().map(|(a, b)| (a.as_str(), b.as_str())).collect::<Vec<_>>(), selected.as_str());
    let anchor = if kind == "sub" { "player/subs" } else { "player/audio" };
    let prop = if kind == "sub" { "sid" } else { "aid" };
    tx.popup_menu(menu, anchor, move |s: &mut State, picked, _| {
        if let Some(id) = picked { pb::set_track(s, prop, id); }
    });
}

fn speed_menu(s: &mut State, tx: &mut Tx) {
    let Some(p) = s.playing.as_ref() else { return };
    let items: Vec<(String, String)> = SPEEDS.iter().map(|v| (v.to_string(), format!("{}×", trim(*v)))).collect();
    let current = SPEEDS.iter().find(|v| (**v - p.snap.speed).abs() < 0.01).map(|v| v.to_string()).unwrap_or_default();
    let menu = PopupMenu::picker(items.iter().map(|(a, b)| (a.as_str(), b.as_str())).collect::<Vec<_>>(), current.as_str());
    tx.popup_menu(menu, "player/speed", |s: &mut State, picked, _| {
        if let Some(v) = picked.and_then(|v| v.parse::<f64>().ok()) { pb::set_speed(s, v); }
    });
}
