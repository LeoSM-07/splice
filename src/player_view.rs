//! The player screen: the video, a top bar (Back, title), and at the bottom the seek bar between
//! elapsed and remaining time, then previous / skip back / play / skip forward / next and
//! "Ends at" on the left, favourite, subtitles, volume, queue, settings and full screen on the
//! right. The queue slides in from the right and the video shrinks to fit beside it. Always dark,
//! whatever the system appearance.

use crate::State;
use crate::player_icons as ic;
use crate::view::{inset_focus_ring, Ui};
use crate::playback::{self as pb, Playing, SKIPS, SPEEDS, clock};
use rune::tok::{TextStyle, Theme};
use crate::popover;
use rune::{Align, Color, Cursor, Cycle, DotCycle, DotCycleDot, Drag, El, GrowthSpec, HasPopup, Icon, Key, KeyEvent, Mods, Phase, ScrollSpec, Side, Spring, SpringPair, SurfaceFit, Transition, Tx, col, el, icon, row, text};
use std::rc::Rc;

const LABEL: TextStyle = TextStyle::new(13.0, 400.0);
const CONTROL: TextStyle = TextStyle::new(13.0, 500.0);
const SMALL: TextStyle = TextStyle::new(12.5, 400.0);
const TINY: TextStyle = TextStyle::new(11.5, 400.0);
const TITLE: TextStyle = TextStyle::new(16.0, 600.0);
const TIME: TextStyle = TextStyle::new(12.5, 400.0);
const INFO: TextStyle = TextStyle::new(10.5, 400.0);
const INFO_KEY: TextStyle = TextStyle::new(10.5, 400.0);

/// The queue panel's width.
const QUEUE_W: f32 = 360.0;

/// Which layout the current episode's synopsis uses in the Up Next panel.
#[allow(dead_code)]
#[derive(Clone, Copy, PartialEq, Eq)]
enum SynopsisLayout {
    /// Under the title, in the thumbnail's text column.
    Column,
    /// Across the full card width, under the thumbnail and title.
    Below,
}

/// The queue synopsis layout. Both layouts share the same data, heights and motion; switch this
/// constant to compare them.
const SYNOPSIS_LAYOUT: SynopsisLayout = SynopsisLayout::Below;

/// Queue geometry, in points: the list's side padding, its 2-point row gap, the row padding and
/// the thumbnail column. The synopsis wraps to the text column (Column) or the card's full inner
/// width (Below), so its measured lines give the row's exact height before it mounts.
const QUEUE_LIST_PAD: f32 = 8.0;
const QUEUE_ROW_GAP: f32 = 2.0;
const QUEUE_ROW_H: f32 = 84.0;
const QUEUE_SEASON_H: f32 = 28.0;
const QUEUE_ROW_PAD: f32 = 8.0;
const QUEUE_STILL_W: f32 = 120.0;
const QUEUE_STILL_H: f32 = 68.0;
const QUEUE_TEXT_GAP: f32 = 12.0;
const QUEUE_CARD_W: f32 = QUEUE_W - 2.0 * QUEUE_LIST_PAD - 2.0 * QUEUE_ROW_PAD;
const QUEUE_TEXT_W: f32 = QUEUE_CARD_W - QUEUE_STILL_W - QUEUE_TEXT_GAP;
const SYNOPSIS_GAP: f32 = 6.0;
const SYNOPSIS_LH: f32 = 18.0;
const SYNOPSIS: TextStyle = SMALL.lh(SYNOPSIS_LH);

/// Opacity curve for one dot of the buffering spinner: each dot peaks in turn, so the ring
/// reads as a chaser rotating around the centre.
const SPIN_STOPS: &[(f32, f32)] = &[(0.0, 0.18), (0.25, 1.0), (1.0, 0.18)];
static SPIN_DOTS: &[DotCycleDot] = &[
    DotCycleDot { x: 22.50, y: 12.50, size: 3.0, radius: 1.5, still: 0.2, cycle: Some(Cycle { period: 1.0, phase: 0.0000, stops: SPIN_STOPS, still: 0.2, fps: 30.0 }) },
    DotCycleDot { x: 21.16, y: 17.50, size: 3.0, radius: 1.5, still: 0.2, cycle: Some(Cycle { period: 1.0, phase: 0.0833, stops: SPIN_STOPS, still: 0.2, fps: 30.0 }) },
    DotCycleDot { x: 17.50, y: 21.16, size: 3.0, radius: 1.5, still: 0.2, cycle: Some(Cycle { period: 1.0, phase: 0.1667, stops: SPIN_STOPS, still: 0.2, fps: 30.0 }) },
    DotCycleDot { x: 12.50, y: 22.50, size: 3.0, radius: 1.5, still: 0.2, cycle: Some(Cycle { period: 1.0, phase: 0.2500, stops: SPIN_STOPS, still: 0.2, fps: 30.0 }) },
    DotCycleDot { x: 7.50, y: 21.16, size: 3.0, radius: 1.5, still: 0.2, cycle: Some(Cycle { period: 1.0, phase: 0.3333, stops: SPIN_STOPS, still: 0.2, fps: 30.0 }) },
    DotCycleDot { x: 3.84, y: 17.50, size: 3.0, radius: 1.5, still: 0.2, cycle: Some(Cycle { period: 1.0, phase: 0.4167, stops: SPIN_STOPS, still: 0.2, fps: 30.0 }) },
    DotCycleDot { x: 2.50, y: 12.50, size: 3.0, radius: 1.5, still: 0.2, cycle: Some(Cycle { period: 1.0, phase: 0.5000, stops: SPIN_STOPS, still: 0.2, fps: 30.0 }) },
    DotCycleDot { x: 3.84, y: 7.50, size: 3.0, radius: 1.5, still: 0.2, cycle: Some(Cycle { period: 1.0, phase: 0.5833, stops: SPIN_STOPS, still: 0.2, fps: 30.0 }) },
    DotCycleDot { x: 7.50, y: 3.84, size: 3.0, radius: 1.5, still: 0.2, cycle: Some(Cycle { period: 1.0, phase: 0.6667, stops: SPIN_STOPS, still: 0.2, fps: 30.0 }) },
    DotCycleDot { x: 12.50, y: 2.50, size: 3.0, radius: 1.5, still: 0.2, cycle: Some(Cycle { period: 1.0, phase: 0.7500, stops: SPIN_STOPS, still: 0.2, fps: 30.0 }) },
    DotCycleDot { x: 17.50, y: 3.84, size: 3.0, radius: 1.5, still: 0.2, cycle: Some(Cycle { period: 1.0, phase: 0.8333, stops: SPIN_STOPS, still: 0.2, fps: 30.0 }) },
    DotCycleDot { x: 21.16, y: 7.50, size: 3.0, radius: 1.5, still: 0.2, cycle: Some(Cycle { period: 1.0, phase: 0.9167, stops: SPIN_STOPS, still: 0.2, fps: 30.0 }) },
];

/// The buffering indicator: a ring of dots chasing each other. Mounted only while the player
/// has nothing to show, so its opacity transition fades it in and out as loading starts/stops.
pub(crate) fn spinner() -> El {
    el().key("player/spinner").size(28.0, 28.0)
        .dot_cycle(DotCycle { view: 28.0, color: white(0.9), fps: 30.0, dots: SPIN_DOTS, essential: true })
        .transition(Transition::opacity().springs(SpringPair::new(Spring::new(0.18, 0.0), Spring::new(0.18, 0.0))))
}

fn white(a: f32) -> Color { Color::srgb(0xffffff).alpha(a) }
fn black(a: f32) -> Color { Color::srgb(0x000000).alpha(a) }

fn control(key: &str, label: &str) -> El { tool(key, None, label, Some(label)) }

/// A control: a glyph, optional words beside it, and the label a screen reader says.
fn tool(key: &str, glyph: Option<&'static Icon>, label: &str, words: Option<&str>) -> El {
    let mut r = row().key(key).role("button").label(label).help(label).focusable(true).h(32.0).px(9.0).gap(6.0)
        .items_center().radius(7.0).cursor(Cursor::Pointer)
        .hover_fill(white(0.14)).press_fill(white(0.22));
    if let Some(g) = glyph { r = r.child(icon(g, 16.0).color(white(1.0)).a11y_hidden()); }
    if let Some(w) = words { r = r.child(text(w).font(CONTROL).color(white(1.0)).a11y_hidden()); }
    r
}

/// A round icon button: a 40 point target with a 24 point glyph.
fn round(key: &str, glyph: &'static Icon, label: &str, size: f32) -> El { round_ink(key, glyph, label, size, white(1.0)) }

/// [`round`] with the glyph in `ink` (a filled favourite heart in its red instead of white).
fn round_ink(key: &str, glyph: &'static Icon, label: &str, size: f32, ink: Color) -> El {
    row().key(key).role("button").label(label).help(label).help_above().focusable(true).w(40.0).h(40.0).center()
        .radius(20.0).cursor(Cursor::Pointer).hover_fill(white(0.14)).press_fill(white(0.22))
        .child(icon(glyph, size).color(ink).a11y_hidden())
}

fn dimmed(e: El) -> El { e.disabled(true).opacity(0.35).cursor(Cursor::Default).hover_fill(black(0.0)).press_fill(black(0.0)) }

/// A click on the video: the first click waits briefly for a possible second click before
/// pausing (see `playback::click_pause`). A second click inside that same window cancels the
/// pending pause and toggles full screen, so a double-click never pauses first. Keyboard or
/// assistive activation can't pair with a second click, so it pauses at once.
fn click_video(s: &mut State, tx: &mut Tx) {
    if tx.press_clicks() == 0 {
        tx.instant();
        pb::toggle_pause(s);
    } else if pb::take_pending_click(s, tx) {
        pb::toggle_full_screen(s, tx);
    } else {
        pb::click_pause(s, tx);
    }
}

/// A click on the bottom bar's empty overlay: the same deferred single-click pause as the video,
/// but a double-click there is swallowed (neither pause nor full screen).
fn click_bar(s: &mut State, tx: &mut Tx) {
    if tx.press_clicks() == 0 {
        tx.instant();
        pb::toggle_pause(s);
    } else if !pb::take_pending_click(s, tx) {
        pb::click_pause(s, tx);
    }
}

pub fn player(s: &State, p: &Playing, lead: f32, ui: &Ui) -> El {
    // A menu holding the subtitle or settings buttons keeps the bar up: its anchor must stay.
    let visible = p.controls_visible() || s.menu.is_some() || s.watch.open || s.watch.scene_chrome;
    let upnext_on = crate::playback::prefs().show_up_next_card();
    let upnext = upnext_on && p.skip.up_next_active() && p.next().is_some();
    let video = el().key("player/video-box").w_full().h_full();
    // The video is named for assistive technology, but has no hover tooltip: the pointer rests
    // on the picture while the controls auto-hide, and a tooltip there would be noise. Rune's
    // `help` is a visible tooltip; `label`/`description` are the accessible name and description.
    let surface = el().key("player/video").role("button").label("Play or pause the video")
        .w_full().h_full().native_surface(&p.surface, SurfaceFit::Fit)
        .on_press(click_video);
    let mut stage = el().key("player/stage").h_full().grow(1.0).min_w(0.0)
        .on_pointer_move(|s: &mut State, _| pb::poke(s))
        .child(video.child(surface));
    // Headless Watch Together mockups sit on a calm, dark frame instead of the test clip.
    if s.watch.scene_chrome {
        stage = stage.child(el().key("player/scene-backdrop").pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
            .linear_gradient(std::f32::consts::PI, [(0.0, Color::srgb(0x10151b)), (0.55, Color::srgb(0x0a0d12)), (1.0, Color::srgb(0x050608))]));
    }
    if !visible { stage = stage.cursor(Cursor::Hidden); }

    // Centre: errors, and loading/buffering.
    if let Some(e) = &p.error {
        stage = stage.child(col().pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0)).center().gap(14.0)
            .child(text(e.as_str()).font(LABEL).color(white(0.9)).wrap().max_w(520.0))
            .child(control("player/error-back", "Back").fill(white(0.12))
                .on_press(|s: &mut State, tx: &mut Tx| pb::stop(s, Some(tx)))));
    } else if p.player.is_none() || !p.snap.loaded || p.snap.buffering {
        stage = stage.child(el().pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0)).center().child(spinner()));
    }
    if visible { stage = stage.child(top_bar(s, p, lead, ui)).child(bottom_bar(s, p, ui)); }
    // Labs: the Skip Intro / Recap / Credits button and the Next Episode countdown card. With the
    // Up Next lab on, the credits card replaces the old Next Episode card (the old behaviour
    // stays exactly as it was when the lab is off).
    if crate::skip_segments::enabled(s) {
        if upnext {
            if let Some(next) = p.next() {
                stage = stage.child(crate::skip_segments::overlay::up_next_card(s, &p.skip, next, ui));
            }
        } else if let Some(card) = crate::skip_segments::overlay::build(s, &p.skip, p.next(), visible, ui) {
            stage = stage.child(card);
        }
    }
    // The speed, subtitles and audio-mode keys' pills stay up whatever the chrome is doing,
    // above the bars; several at once stack downward from the same corner.
    let mut pill_top = 80.0f32;
    if let Some(notice) = &p.sub_notice {
        let label = notice.value.as_str();
        stage = stage.child(notice_pill("player/sub-notice", label, label, pill_top));
        pill_top += 32.0;
    }
    if let Some(speed) = &p.speed_notice {
        stage = stage.child(speed_pill(speed.value, pill_top));
        pill_top += 32.0;
    }
    if let Some(toast) = crate::watch::toast_label(s) {
        stage = stage.child(notice_pill("player/watch-toast", toast, toast, pill_top));
        pill_top += 32.0;
    }
    if let Some(notice) = &p.mode_notice {
        stage = stage.child(mode_pill(notice.value, pill_top));
    }
    // Developer Tools: the live playback info overlay (corner panel, pointer-transparent).
    if s.playback_info && (p.player.is_some() || p.snap.loaded) {
        stage = stage.child(playback_info_overlay(p));
    }
    if let Some(diag) = crate::watch::diagnostics_overlay(s, ui) {
        stage = stage.child(diag);
    }
    // The transcode badge's info card: mounted while the badge is hovered, polled only then.
    if visible && p.transcode_state.open && let Some(details) = p.transcode_details() {
        stage = stage.child(transcode_popover(&details, ui));
    }

    // The queue: always mounted while there is one, so opening and closing spring its width
    // (the video and the control bar give way beside it).
    let mut root = row().key("player").pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0)).fill(black(1.0))
        .motion(if ui.reduced { Spring::NONE } else { Spring::new(0.3, 0.0) }).child(stage)
        // Focus starts on the main transport control (or the error's Back button) when the
        // player opens, stays visible while focus is inside, and returns to the trigger on close.
        .on_mount(|s: &mut State, tx: &mut Tx| {
            let key = if s.playing.as_ref().is_some_and(|p| p.error.is_some()) { "player/error-back" } else { "player/play" };
            let ring = tx.focus_visible();
            tx.focus_when_shown(key, ring);
        })
        .on_focus_within_change(|s: &mut State, focused: bool, tx: &mut Tx| {
            // Only keyboard-driven (:focus-visible) focus holds the chrome up. The programmatic
            // focus on play/pause has no ring, so opening the player must not keep the controls
            // (or the skip prompt that follows them) on screen for the whole item.
            if let Some(p) = s.playing.as_mut() { p.keyboard_focus = focused && tx.focus_visible(); }
        })
        // Return belongs to the skip prompt/Up Next card until keyboard navigation has moved
        // focus to another control; the programmatic play/pause focus must not capture it.
        .on_key(|s: &mut State, ev: &KeyEvent, tx: &mut Tx| {
            if ev.key != Key::Enter || ev.mods != Mods::default() || !return_owns_player(tx) { return false; }
            if crate::skip_segments::enabled(s) && pb::activate_prompt(s) { tx.instant(); }
            true
        })
        .focus_return(player_return_key(s, p));
    if !p.queue.is_empty() { root = root.child(queue_panel(p, ui)); }
    if crate::trickplay::has_chapters(s) { root = root.child(crate::trickplay::chapters_panel(s, p, ui)); }
    if let Some(pop) = crate::watch::popover_overlay(s, ui) { root = root.child(pop); }
    root
}

/// Whether plain Return/Enter belongs to the player's own prompt (Skip / Cancel / Play now)
/// instead of the focused control. Only keyboard-driven focus (`:focus-visible` modality) on a
/// control other than the programmatically focused play/pause button keeps Return for that
/// control; pointer-modality focus and the initial play/pause focus let it through to the player.
pub(crate) fn return_owns_player(tx: &Tx) -> bool {
    !(tx.focus_visible() && tx.focused().is_some_and(|key| key != "player/play"))
}

/// Where focus goes when the player closes: the episode row that played it, the detail page's
/// Play button, the Downloads row's Play button, or the card on the current page.
fn player_return_key(s: &State, p: &Playing) -> String {
    if s.has_overlay() {
        let in_episodes = s.top_item().is_some_and(|d| d.episodes.values().any(|list| {
            matches!(list, crate::Load::Ready(eps) if eps.iter().any(|e| e.id == p.item_id))
        }));
        if in_episodes { format!("episode/{}", p.item_id) } else { "play".to_string() }
    } else if crate::DOWNLOADS && s.tab == crate::Tab::Downloads {
        format!("downloads/{}/play", p.item_id)
    } else {
        format!("poster/{}", p.item_id)
    }
}

fn top_bar(s: &State, p: &Playing, lead: f32, ui: &Ui) -> El {
    row().key("player/top").pin(Some(0.0), Some(0.0), Some(0.0), None).h(72.0)
        .pl(16.0f32.max(lead + 8.0)).pr(16.0).gap(14.0).items_center().window_drag()
        .linear_gradient(std::f32::consts::PI, [(0.0, black(0.7)), (1.0, black(0.0))])
        .child(round("player/back", &ic::CHEVRON, "Back", 22.0).fill(white(0.1))
            .on_press(|s: &mut State, tx: &mut Tx| pb::stop(s, Some(tx))))
        .child(col().gap(2.0).shrink().min_w(0.0)
            .child(text(p.title.as_str()).font(TITLE).color(white(1.0)).truncate())
            .child(text(p.subtitle.as_str()).font(SMALL).color(white(0.7)).truncate()))
        .child(el().grow(1.0))
        .children(crate::watch::status_pill(s, ui))
}

/// A minimal translucent pill in the video's top-left corner (the speed and subtitles keys'
/// announcements), small and below the bar so it sits beside the chrome rather than under the
/// Back button. Mounted only while its notice is fresh, so its opacity transition fades it in on
/// a press and out when it expires.
fn notice_pill(key: &str, label: &str, status: &str, top: f32) -> El {
    let fade = SpringPair::new(Spring::new(0.16, 0.0), Spring::new(0.16, 0.0));
    row().key(key).role("status").label(status.to_owned())
        .pin(Some(16.0), Some(top), None, None).h(26.0).min_w(60.0).px(10.0).center().radius(13.0)
        .fill(black(0.55)).inert()
        .transition(Transition::opacity().springs(fade))
        // Keyed by the copy so a rapid change (two speeds, two party events) crossfades in place
        // within the same pill instead of stacking or snapping.
        .child(text(label.to_owned()).key(format!("{key}/text/{label}")).font(TINY).font_features([(*b"tnum", 1)])
            .color(white(0.92)).a11y_hidden()
            .transition(Transition::opacity().springs(fade)))
}

/// The speed key's pill ("1.25×") in the video's top-left corner.
fn speed_pill(speed: f64, top: f32) -> El {
    let label = format!("{}×", trim(speed));
    notice_pill("player/speed", &label, &format!("Speed {label}"), top)
}

/// The audio-mode announcement ("Night mode on") in the same top-left slot as the speed pill.
fn mode_pill(label: &str, top: f32) -> El {
    notice_pill("player/mode", label, label, top)
}

fn codec_name(raw: &str) -> String {
    let l = raw.trim().to_ascii_lowercase();
    if l.is_empty() { return String::new(); }
    if l.contains("e-ac-3") || l.contains("eac3") { "E-AC-3".into() }
    else if l.contains("h.264") || l.contains("h264") || l.contains("avc") { "H.264".into() }
    else if l.contains("h.265") || l.contains("h265") || l.contains("hevc") { "HEVC".into() }
    else if l.contains("av1") { "AV1".into() }
    else if l.contains("vp9") { "VP9".into() }
    else if l.contains("vp8") { "VP8".into() }
    else if l.contains("mpeg-2") || l.contains("mpeg2") { "MPEG-2".into() }
    else if l.contains("mpeg-4") || l.contains("mpeg4") { "MPEG-4".into() }
    else if l.contains("vc-1") || l.contains("vc1") { "VC-1".into() }
    else if l.contains("truehd") { "TrueHD".into() }
    else if l.contains("ac-3") || l == "ac3" { "AC-3".into() }
    else if l.contains("aac") { "AAC".into() }
    else if l.contains("dts") { "DTS".into() }
    else if l.contains("flac") { "FLAC".into() }
    else if l.contains("alac") { "ALAC".into() }
    else if l.contains("opus") { "Opus".into() }
    else if l.contains("vorbis") { "Vorbis".into() }
    else if l.contains("mp3") { "MP3".into() }
    else { raw.trim().to_ascii_uppercase() }
}

fn channels_name(n: Option<u32>, layout: &str) -> String {
    if !layout.is_empty() { return layout.to_string(); }
    match n {
        Some(1) => "mono".into(),
        Some(2) => "stereo".into(),
        Some(3) => "2.1".into(),
        Some(6) => "5.1".into(),
        Some(7) => "6.1".into(),
        Some(8) => "7.1".into(),
        Some(n) => format!("{n}ch"),
        None => String::new(),
    }
}

fn info_container(raw: &str) -> String {
    let s = raw.split(',').next().unwrap_or("").trim();
    let l = s.to_ascii_lowercase();
    if l.is_empty() { "—".into() }
    else if l.contains("matroska") || l == "mkv" { "MKV".into() }
    else if l.contains("webm") { "WebM".into() }
    else if l.contains("mpeg-ts") || l.contains("mpegts") || l.contains("mpeg ts") || l == "ts" { "MPEG-TS".into() }
    else if l.contains("mp4") || l.contains("mov") || l == "m4v" { "MP4".into() }
    else if l.contains("avi") { "AVI".into() }
    else { s.to_ascii_uppercase() }
}

fn info_bitrate(bps: f64) -> String {
    if bps >= 1_000_000.0 { format!("{:.2} Mbps", bps / 1_000_000.0) }
    else if bps >= 1_000.0 { format!("{:.0} kbps", bps / 1_000.0) }
    else { format!("{:.0} bps", bps) }
}

fn info_fps(fps: f64) -> String {
    if fps <= 0.0 { return String::new(); }
    if (fps - fps.round()).abs() < 0.01 { format!("{:.0} fps", fps) }
    else { format!("{:.2} fps", fps) }
}

fn join_info(parts: &[String]) -> String {
    let joined = parts.iter().filter(|p| !p.is_empty()).cloned().collect::<Vec<_>>().join(" · ");
    if joined.is_empty() { "—".into() } else { joined }
}

/// A track's title when it reads like a name, not a URL mpv used for an external subtitle.
fn track_title(t: &crate::player_state::Track) -> Option<String> {
    let title = t.title.as_deref()?.trim();
    let lower = title.to_ascii_lowercase();
    (!title.is_empty() && !title.contains("://") && !title.contains('?') && !lower.starts_with("stream."))
        .then(|| title.to_string())
}

fn subtitle_label(t: &crate::player_state::Track) -> String {
    let mut parts: Vec<String> = Vec::new();
    if let Some(title) = track_title(t) { parts.push(title); }
    if let Some(lang) = t.lang.as_deref().filter(|l| !l.is_empty()) { parts.push(lang.to_uppercase()); }
    if let Some(codec) = t.codec.as_deref().filter(|c| !c.is_empty()) { parts.push(codec.to_uppercase()); }
    if t.external { parts.push("external".into()); }
    if parts.is_empty() { format!("Track {}", t.id) } else { parts.join(" · ") }
}

/// "VideoCodecNotSupported" → "Video codec not supported", keeping acronyms like HDR uppercase.
fn reason_label(raw: &str) -> String {
    let chars: Vec<char> = raw.chars().collect();
    let mut words: Vec<String> = Vec::new();
    let mut cur = String::new();
    for (i, &c) in chars.iter().enumerate() {
        let start_word = i > 0 && c.is_uppercase() && (
            chars[i - 1].is_lowercase()
                || (chars[i - 1].is_uppercase() && chars.get(i + 1).is_some_and(|n| n.is_lowercase()))
        );
        if start_word && !cur.is_empty() {
            words.push(std::mem::take(&mut cur));
        }
        cur.push(c);
    }
    if !cur.is_empty() { words.push(cur); }
    let mut out = String::new();
    for (i, w) in words.iter().enumerate() {
        if i > 0 { out.push(' '); }
        let acronym = w.chars().count() > 1 && w.chars().all(|c| c.is_uppercase());
        let text = if i == 0 {
            let mut cs = w.chars();
            match cs.next() {
                Some(first) => format!("{}{}", first.to_uppercase(), cs.as_str()),
                None => String::new(),
            }
        } else if acronym { w.clone() }
        else { w.to_ascii_lowercase() };
        out.push_str(&text);
    }
    out
}

fn info_line(label: &'static str, value: String) -> El {
    row().gap(8.0).items_start()
        .child(text(label).font(INFO_KEY).color(white(0.55)).min_w(68.0))
        .child(text(value).font(INFO).color(white(0.92)).wrap().max_w(208.0))
}

/// The developer playback info overlay: a small translucent panel in the video's top-right
/// corner, pointer-transparent so it never blocks the player controls or clicks.
fn playback_info_overlay(p: &Playing) -> El {
    let st = &p.info.stats;
    let method = match p.play_method() {
        crate::api::PlayMethod::DirectPlay => "Direct Play",
        crate::api::PlayMethod::DirectStream => "Direct Stream",
        crate::api::PlayMethod::Transcode => "Transcode",
    };
    let reasons = p.transcode_reasons();
    let mut mode = method.to_string();
    if !reasons.is_empty() {
        mode = format!("{mode} · {}", reasons.iter().map(|r| reason_label(r)).collect::<Vec<_>>().join(", "));
    }
    let codec = codec_name(&st.video_codec);
    let video_title = join_info(&[
        if st.video_profile.is_empty() { codec } else if codec.is_empty() { st.video_profile.clone() } else { format!("{codec} {}", st.video_profile) },
        if st.width > 0 && st.height > 0 { format!("{}×{}", st.width, st.height) } else { String::new() },
        info_fps(st.fps),
        st.bit_depth.map(|d| format!("{d}-bit")).unwrap_or_default(),
        if st.hdr {
            if st.hdr_kind.is_empty() { "HDR".into() } else { st.hdr_kind.clone() }
        } else { "SDR".into() },
    ]);
    let audio_track = p.snap.tracks.iter().find(|t| t.kind == "audio" && t.selected);
    let lang = audio_track.and_then(|t| t.lang.clone().filter(|l| !l.is_empty()).or_else(|| track_title(t))).unwrap_or_default();
    let audio = join_info(&[
        codec_name(&st.audio_codec),
        channels_name(st.audio_channels, &st.audio_layout),
        if lang.is_empty() { String::new() } else { lang.to_uppercase() },
    ]);
    let sub_track = p.snap.tracks.iter().find(|t| t.kind == "sub" && t.selected);
    let has_subs = p.snap.tracks.iter().any(|t| t.kind == "sub");
    let subtitle = match sub_track {
        Some(t) => subtitle_label(t),
        None if has_subs => "Off".into(),
        None => "None".into(),
    };
    let hwdec = if st.hwdec.is_empty() { "—".to_string() } else { st.hwdec.clone() };
    let decode = if st.renderer.is_empty() { hwdec } else { format!("{hwdec} · {}", st.renderer) };
    let frames = format!("{} dropped · {} dec · {} delayed", st.frame_drops, st.decoder_drops, st.delayed_frames);
    let buffer = format!("{:.1} s cache · {:.1} s buffered", st.cache_secs, p.snap.buffered);
    let current_bps = st.current_bitrate.or_else(|| p.transcode_state.live.as_ref().and_then(|l| l.bitrate).map(|b| b as f64));
    let video_bps = st.video_bitrate.map(info_bitrate).unwrap_or_else(|| "—".into());
    let current = current_bps.map(info_bitrate).unwrap_or_else(|| "—".into());
    col().key("player/info").pin(None, Some(16.0), Some(16.0), None).w(312.0)
        .gap(3.0).px(10.0).py(8.0).radius(8.0)
        .fill(black(0.62)).border(1.0, white(0.12)).inert()
        .child(text("Playback info").font(TextStyle::new(10.0, 600.0)).color(white(0.55)))
        .child(info_line("Playback", mode))
        .child(info_line("Container", info_container(&st.container)))
        .child(info_line("Video", video_title))
        .child(info_line("Output", if st.output.is_empty() { "—".into() } else { st.output.clone() }))
        .child(info_line("Video rate", video_bps))
        .child(info_line("Audio", audio))
        .child(info_line("Subtitle", subtitle))
        .child(info_line("Decode", decode))
        .child(info_line("Frames", frames))
        .child(info_line("Buffer", buffer))
        .child(info_line("Bitrate", current))
}

/// The transcode badge's hover card: the menu rows' exact type (regular weight throughout; the
/// title is distinguished only by primary ink) and one secondary ink for every other line, on
/// the shared popover surface at the same horizontal inset as menu rows. Anchored just above
/// the pill, start-aligned with it.
fn transcode_popover(d: &crate::player_api::TranscodeDetails, ui: &Ui) -> El {
    let t = &ui.t;
    let mut lines = col().w_full().gap(2.0);
    for line in &d.lines {
        lines = lines.child(text(format!("• {line}")).font(popover::LABEL).color(t.text_secondary).wrap().max_w(312.0));
    }
    let mut body = col().w_full().gap(5.0)
        .child(text(d.title.clone()).font(popover::LABEL).color(popover::menu_text(t)).wrap().max_w(312.0))
        .child(lines);
    if let Some(tip) = &d.tip {
        body = body.child(text(tip.clone()).font(popover::LABEL).color(t.text_secondary).wrap().max_w(312.0));
    }
    let panel = popover::surface::<State>(&ui.k, t, "player/transcode-info", "Transcoding information", 340.0)
        .child(col().w_full().mx(popover::INSET).px(popover::ROW_PX).py(10.0).child(body));
    if ui.reduced {
        panel.anchored_fit("player/transcode", Side::Top, Align::Start, 7.0).anchored_round()
    } else {
        popover::place(panel, "player/transcode", Side::Top, Align::Start, 7.0)
    }
}

fn bottom_bar(s: &State, p: &Playing, ui: &Ui) -> El {
    let (pos, dur) = (p.position(), p.snap.duration);
    let prefs = pb::prefs();

    let timeline = row().w_full().gap(12.0).items_center()
        .child(text(clock(pos)).font(TIME).color(white(0.9)).min_w(44.0))
        .child(seek_bar(s, p))
        .child(text(format!("−{}", clock(dur - pos))).font(TIME).color(white(0.9)).min_w(44.0));

    // Left: previous, skip back, play/pause, skip forward, next, ends at.
    let prev = round("player/prev", &ic::PREV, "Previous Episode", 20.0);
    let prev = if p.prev().is_some() { prev.on_press(|s: &mut State| pb::play_prev(s)) } else { dimmed(prev) };
    let next = round("player/next", &ic::NEXT, "Next Episode", 20.0);
    let next = if p.next().is_some() { next.on_press(|s: &mut State| pb::play_next(s)) } else { dimmed(next) };
    let (back, fwd) = (prefs.skip_back, prefs.skip_forward);
    let mut left = row().gap(2.0).items_center()
        .child(prev)
        .child(round("player/skip-back", ic::skip(true, back), &format!("Back {back} seconds"), 24.0)
            .on_press(move |s: &mut State| pb::seek_by(s, -(back as f64))))
        .child(if p.snap.paused { round("player/play", &ic::PLAY, "Play", 26.0) } else { round("player/play", &ic::PAUSE, "Pause", 26.0) }
            .on_press(|s: &mut State, tx: &mut Tx| { tx.instant(); pb::toggle_pause(s) }))
        .child(round("player/skip-forward", ic::skip(false, fwd), &format!("Forward {fwd} seconds"), 24.0)
            .on_press(move |s: &mut State| pb::seek_by(s, fwd as f64)))
        .child(next);
    let ends_secs = (dur > 0.0 && p.snap.loaded).then(|| (dur - pos).max(0.0) / p.snap.speed.max(0.1));
    let sleep_secs = prefs.sleep_timer.then(|| pb::sleep_remaining(p)).flatten();
    if ends_secs.is_some() || sleep_secs.is_some() {
        let mut line = String::new();
        if let Some(secs) = ends_secs { line.push_str(&format!("Ends at {}", pb::ends_at(secs))); }
        if let Some(secs) = sleep_secs {
            if !line.is_empty() { line.push_str(" · "); }
            line.push_str(&format!("Sleep at {}", pb::ends_at(secs)));
        }
        left = left.child(text(line).font(SMALL).color(white(0.8)).ml(10.0));
    }
    if p.snap.hdr {
        left = left.child(el().ml(10.0).px(6.0).py(2.0).radius(4.0).fill(white(0.14))
            .child(text("HDR").font(TINY).color(white(0.9))));
    }
    // A converted or repackaged stream: say which, with the cap it was asked for. Direct play
    // stays unmarked. Hovering the badge shows the full info popover (see `transcode_popover`).
    if let Some(details) = p.transcode_details() {
        let label = details.badge;
        left = left.child(row().key("player/transcode").role("status").label(label.clone())
            .ml(10.0).px(6.0).py(2.0).radius(4.0).fill(white(0.14)).items_center().cursor(Cursor::Pointer)
            .on_hover_change(|s: &mut State, inside: bool, tx: &mut Tx| pb::hover_transcode(s, inside, tx))
            .child(text(label).font(TINY).color(white(0.9))));
    }

    // Right: favourite, subtitles, volume, queue, settings, full screen.
    let has_subs = p.snap.tracks.iter().any(|t| t.kind == "sub");
    let subs_on = p.snap.tracks.iter().any(|t| t.kind == "sub" && t.selected);
    let menu_open = |want: fn(&crate::menu::Action) -> bool| s.menu.as_ref().is_some_and(|m| want(&m.action));
    let subs_open = menu_open(|a| matches!(a, crate::menu::Action::Subs));
    let settings_open = menu_open(|a| matches!(a, crate::menu::Action::Settings));
    let cc = round("player/subs", if subs_on { &ic::CC_ON } else { &ic::CC }, "Subtitles (C)", 24.0)
        .has_popup(HasPopup::Menu).expanded(subs_open);
    let cc = if has_subs { cc.on_press(|s: &mut State, tx: &mut Tx| subs_menu(s, tx)) } else { dimmed(cc) };
    let vol = if p.snap.muted { 0.0 } else { p.vol_scrub.unwrap_or(p.snap.volume) };
    let vol_icon = if vol <= 0.0 { &ic::VOLUME_OFF } else if vol < 50.0 { &ic::VOLUME_LOW } else { &ic::VOLUME_HIGH };
    let volume = el().key("player/volume").w(84.0).h(22.0).items_center().cursor(Cursor::Pointer)
        .role("slider").label("Volume").focusable(true)
        .a11y_value(if p.snap.muted { "Muted".to_string() } else { format!("{vol:.0}%") })
        .range_value(vol, 0.0, 100.0).range_step(5.0)
        .child(el().w_full().h(4.0).radius(2.0).fill(white(0.25))
            .child(el().h_full().w_frac((vol / 100.0).clamp(0.0, 1.0) as f32).radius(2.0).fill(white(0.9))))
        .on_step(|s: &mut State, delta: i32, _: &mut Tx| {
            let cur = s.playing.as_ref().map(|p| p.snap.volume).unwrap_or(0.0);
            pb::set_volume_user(s, cur + f64::from(delta) * 5.0);
        })
        .on_step_limit(|s: &mut State, end: bool, _: &mut Tx| { pb::set_volume_user(s, if end { 100.0 } else { 0.0 }); })
        .on_set_value(|s: &mut State, v: f64, _: &mut Tx| pb::set_volume_user(s, v))
        .on_drag(|s: &mut State, d: &mut Drag, tx: &mut Tx| scrub_volume(s, d, tx));
    let mut right = row().gap(2.0).items_center()
        .child(if p.favorite { round_ink("player/favorite", &ic::HEART_FILLED, "Remove from Favorites", 22.0, crate::view::heart_red()) }
            else { round("player/favorite", &ic::HEART, "Add to Favorites", 22.0) }
            .on_press(|s: &mut State, tx: &mut Tx| { tx.instant(); pb::toggle_favorite(s) }))
        .child(cc)
        .child(round("player/mute", vol_icon, if p.snap.muted { "Unmute" } else { "Mute" }, 22.0)
            .on_press(|s: &mut State| pb::toggle_mute(s)))
        .child(volume.mr(6.0));
    if crate::trickplay::has_chapters(s) {
        right = right.child(round("player/chapters", &ic::CHAPTERS, if p.chapters_open { "Hide Chapters" } else { "Chapters" }, 22.0)
            .expanded(p.chapters_open)
            .fill(if p.chapters_open { white(0.16) } else { black(0.0) })
            .on_press(|s: &mut State, tx: &mut Tx| pb::toggle_chapters(s, tx)));
    }
    if !p.queue.is_empty() {
        right = right.child(round("player/queue", &ic::QUEUE, if p.queue_open { "Hide Queue" } else { "Queue" }, 22.0)
            .expanded(p.queue_open)
            .fill(if p.queue_open { white(0.16) } else { black(0.0) })
            .on_press(|s: &mut State, tx: &mut Tx| pb::toggle_queue(s, tx)));
    }
    if crate::pip::supported() {
        right = right.child(round("player/pip", &ic::PICTURE_IN_PICTURE, "Picture in Picture (P)", 22.0)
            .on_press(|s: &mut State, tx: &mut Tx| crate::pip::toggle(s, tx)));
    }
    right = right
        .child(crate::watch::toolbar_button(s, ui))
        .child(round("player/settings", &ic::SETTINGS, "Settings", 22.0).has_popup(HasPopup::Menu).expanded(settings_open).on_press(settings_menu))
        .child(if p.full_screen { round("player/full", &ic::MINIMIZE, "Exit Full Screen", 22.0) } else { round("player/full", &ic::MAXIMIZE, "Full Screen", 22.0) }
            .on_press(|s: &mut State, tx: &mut Tx| pb::toggle_full_screen(s, tx)));

    // The bar is an overlay: clicks on its empty space still toggle pause like the video, but a
    // double-click there must not fall through to the video's fullscreen toggle.
    col().key("player/bottom").pin(Some(0.0), None, Some(0.0), Some(0.0)).px(20.0).pt(48.0).pb(12.0).gap(4.0)
        .linear_gradient(std::f32::consts::PI, [(0.0, black(0.0)), (1.0, black(0.8))])
        .on_background_press(click_bar)
        .child(timeline)
        .child(row().w_full().items_center().child(left).child(el().grow(1.0)).child(right))
}

/// The seek bar, with a tooltip over the pointer while hovered or dragged: the time there, the
/// chapter, and the trickplay thumbnail when the server has them.
fn seek_bar(s: &State, p: &Playing) -> El {
    let dur = p.snap.duration;
    let frac = if dur > 0.0 { (p.position() / dur).clamp(0.0, 1.0) as f32 } else { 0.0 };
    // The contiguous run mpv has buffered past the playhead, as a width: a quiet grey segment
    // between the track and the played part, never reaching past the end of the bar.
    let buffered = if dur > 0.0 { (p.snap.buffered / dur).clamp(0.0, 1.0 - frac as f64) as f32 } else { 0.0 };
    let active = p.drag.is_some() || p.hover.is_some();
    let thick = if active { 6.0 } else { 4.0 };
    // The buffer sits behind the played part (drawn first), clipped to the track's rounding.
    let mut track = el().w_full().h(thick).radius(thick / 2.0).fill(white(0.25)).clip_rounded(thick / 2.0);
    if buffered > 0.0 {
        track = track.child(el().absolute_frac(frac, 0.0).w_frac(buffered).h_full().fill(white(0.42)).inert());
    }
    track = track.child(el().h_full().w_frac(frac).radius(thick / 2.0).fill(white(0.95)));
    let pos = p.position();
    let mut bar = el().key("player/seek").grow(1.0).min_w(0.0).h(22.0).items_center().cursor(Cursor::Pointer)
        .role("slider").label("Seek").focusable(true)
        .a11y_value(format!("{} of {}", clock(pos), clock(dur)))
        .range_value(pos, 0.0, dur.max(0.0)).range_step(5.0)
        .child(track)
        .on_step(|s: &mut State, delta: i32, _: &mut Tx| {
            let dur = s.playing.as_ref().map(|p| p.snap.duration).unwrap_or(0.0);
            if dur <= 0.0 { return; }
            let pos = s.playing.as_ref().map(|p| p.position()).unwrap_or(0.0);
            pb::seek_to(s, (pos + f64::from(delta) * 5.0).clamp(0.0, dur));
        })
        .on_step_limit(|s: &mut State, end: bool, _: &mut Tx| {
            let dur = s.playing.as_ref().map(|p| p.snap.duration).unwrap_or(0.0);
            if dur > 0.0 { pb::seek_to(s, if end { dur } else { 0.0 }); }
        })
        .on_set_value(|s: &mut State, v: f64, _: &mut Tx| {
            let dur = s.playing.as_ref().map(|p| p.snap.duration).unwrap_or(0.0);
            if dur > 0.0 { pb::seek_to(s, v.clamp(0.0, dur)); }
        })
        .on_pointer_move_local(|s: &mut State, ev: rune::PointerEvent, tx: &mut Tx| {
            tx.instant();
            pb::hover_seek(s, Some((ev.x, ev.w)));
        })
        .on_hover_change(|s: &mut State, on: bool, tx: &mut Tx| if !on { tx.instant(); pb::hover_seek(s, None) })
        .on_drag(|s: &mut State, d: &mut Drag, tx: &mut Tx| {
            tx.instant();
            pb::drag_seek(s, d.x, d.w, d.phase == Phase::Up, d.cancelled());
        });
    // Chapter marks.
    if crate::trickplay::chapters_enabled(s) {
        for x in crate::trickplay::chapter_marks(p) {
            bar = bar.child(el().absolute_frac(x, 0.5).w(2.0).h(thick).offset(-1.0, -thick / 2.0).fill(black(0.55)).inert());
        }
    }
    if let Some((x, w)) = p.drag.or(p.hover) && dur > 0.0 {
        bar = bar.child(crate::trickplay::scrub_tip(s, p, x, w));
    }
    bar
}

// ── Queue ────────────────────────────────────────────────────────────────────────────

/// One row of the queue panel: a small season header, or an episode by its index in the queue.
#[derive(Clone, Copy)]
enum QueueItem { Season(u64), Ep(usize) }

/// The queue panel's rows: the episodes before the current one (oldest first, each season's
/// first episode preceded by a compact "Season N" header), then the current episode and those
/// after it. The list opens scrolled to the current episode, so the earlier rows sit above the
/// viewport until the reader scrolls up to them.
fn queue_items(p: &Playing) -> Vec<QueueItem> {
    let current = p.queue_index().unwrap_or(0);
    let mut items = Vec::with_capacity(p.queue.len() + 8);
    for i in 0..p.queue.len() {
        // Headers belong to the part above the current row only: one where the list crosses into
        // an earlier season, including the current episode's own season when it starts it. The
        // first episode of the series has nothing above it, header included.
        if current > 0 && i <= current && (i == 0 || p.queue[i].season != p.queue[i - 1].season)
            && let Some(season) = p.queue[i].season
        {
            items.push(QueueItem::Season(season));
        }
        items.push(QueueItem::Ep(i));
    }
    items
}

/// The current episode's synopsis for the queue row: the queue entry's own Overview when it
/// has one, else the player's metadata for the same item while a custom queue catches up. Only
/// the current item gets one.
fn current_overview<'a>(p: &'a Playing, e: &'a crate::player_api::QueueEp) -> Option<&'a str> {
    if e.id != p.item_id { return None; }
    let text = if !e.overview.trim().is_empty() {
        e.overview.as_str()
    } else {
        p.meta.as_ref().map(|m| m.overview.as_str()).unwrap_or("")
    };
    let text = text.trim();
    (!text.is_empty()).then_some(text)
}

fn queue_text_height(text: &str, style: TextStyle, width: Option<f32>) -> f32 {
    rune::text::measure(text, &[], style, width).1
}

fn queue_title_height(title: &str) -> f32 {
    let line = queue_text_height("Ag", LABEL, None);
    queue_text_height(title, LABEL, Some(QUEUE_TEXT_W)).min(line * 2.0)
}

/// One queue row's exact height, known before it mounts so the panel's initial scroll and jumps
/// to the first or last episode land on the taller current card without a late reflow.
fn queue_row_height(p: &Playing, e: &crate::player_api::QueueEp) -> f32 {
    let Some(synopsis) = current_overview(p, e) else { return QUEUE_ROW_H; };
    let head = queue_text_height("Ag", TINY, None) + 3.0 + queue_title_height(&e.title);
    match SYNOPSIS_LAYOUT {
        SynopsisLayout::Column => {
            let text_col = head + SYNOPSIS_GAP + queue_text_height(synopsis, SYNOPSIS, Some(QUEUE_TEXT_W));
            QUEUE_ROW_PAD * 2.0 + QUEUE_STILL_H.max(text_col)
        }
        SynopsisLayout::Below => {
            QUEUE_ROW_PAD * 2.0 + QUEUE_STILL_H.max(head) + SYNOPSIS_GAP
                + queue_text_height(synopsis, SYNOPSIS, Some(QUEUE_CARD_W))
        }
    }
}

/// The queue panel's rows, built lazily: a series can hold hundreds of episodes, so only the
/// window around the viewport is laid out and the rows in it are built. Ordinary rows are 84
/// points; the current row grows to hold its synopsis, with its height measured up front.
fn queue_panel(p: &Playing, ui: &Ui) -> El {
    let accent = ui.accent();
    let focus = ui.focus;
    let theme = ui.t;
    let items = Rc::new(queue_items(p));
    let count = items.len();
    let row_h = QUEUE_ROW_H + QUEUE_ROW_GAP;
    let current = p.queue_index().map(|i| format!("player/queue/{}", p.queue[i].id));
    let key_items = items.clone();
    let height_items = items.clone();
    let build_items = items.clone();
    let list = col().key("player/queue-rows").w_full().gap(QUEUE_ROW_GAP).px(QUEUE_LIST_PAD).pb(16.0)
        .growth(GrowthSpec::default())
        .virtual_rows(count, row_h,
            move |s: &State, i| {
                let key = match key_items[i] {
                    QueueItem::Season(season) => format!("player/queue/season/{season}"),
                    QueueItem::Ep(j) => match s.playing.as_ref().and_then(|p| p.queue.get(j)) {
                        Some(e) => format!("player/queue/{}", e.id),
                        None => format!("player/queue/episode/{j}"),
                    },
                };
                key.into()
            },
            move |s: &State, i| {
                let Some(p) = s.playing.as_ref() else { return el() };
                match build_items[i] {
                    QueueItem::Season(season) => queue_season(season),
                    QueueItem::Ep(j) => p.queue.get(j).map_or_else(el, |e| queue_row(s, p, e, accent, focus, theme)),
                }
            })
        .virtual_row_heights(move |s: &State, i| {
            let p = s.playing.as_ref()?;
            match *height_items.get(i)? {
                QueueItem::Season(_) => Some(QUEUE_SEASON_H),
                QueueItem::Ep(j) => Some(p.queue.get(j).map_or(QUEUE_ROW_H, |e| queue_row_height(p, e))),
            }
        });
    // The list is remounted when the item changes so `on_mount` lands it on the new current
    // episode. Only while the panel is open: the first open (and every reopen) asks for the same
    // from `pb::toggle_queue`, which also keeps a closed panel from measuring an unread list.
    let mut scroll = col().key(format!("player/queue-scroll/{}", p.item_id))
        .w_full().grow(1.0).min_h(0.0).scroll(ScrollSpec::default()).scroll_margin(4.0).child(list);
    if p.queue_open && let Some(key) = current {
        scroll = scroll.on_mount(move |_: &mut State, tx: &mut Tx| tx.scroll_key_to(key.clone(), 0.0));
    }
    let content = col().w(QUEUE_W).h_full().fill(Color::srgb(0x141414)).border_sides([0.0, 0.0, 0.0, 1.0], white(0.08))
        .child(row().h(56.0).pl(18.0).pr(8.0).items_center().window_drag()
            .child(text("Up Next").font(TITLE).color(white(1.0)).grow(1.0))
            .child(round("player/queue-close", &ic::CLOSE, "Close Queue", 20.0).on_press(|s: &mut State, tx: &mut Tx| pb::toggle_queue(s, tx))))
        .child(scroll);
    let panel = el().key("player/queue").h_full().w(if p.queue_open { QUEUE_W } else { 0.0 }).clip_x().child(content);
    if p.queue_open { panel } else { panel.inert() }
}

/// A compact season label, aligned with the episodes' rows: small, secondary ink, not a heading.
/// Its height is whole points so the rows above the current episode add up to a whole-point
/// scroll offset and the default view lands on the same pixel as before the earlier rows existed.
fn queue_season(season: u64) -> El {
    row().h(QUEUE_SEASON_H).w_full().pl(8.0).pr(8.0).items_center()
        .child(text(format!("Season {season}")).font(TINY).color(white(0.6)))
}

fn queue_row(
    s: &State, p: &Playing, e: &crate::player_api::QueueEp,
    accent: Color, focus: Color, theme: Theme,
) -> El {
    let current = e.id == p.item_id;
    let synopsis = current_overview(p, e);
    let still = el().w(QUEUE_STILL_W).h(QUEUE_STILL_H).radius(6.0).clip_rounded(6.0).fill(white(0.08));
    let mut still = match s.still_url_w(e.still.as_ref(), QUEUE_STILL_W).and_then(|u| s.images.get(&u)) {
        Some(img) if img.is_ready() => still.pixels_fit(img.pixels(), SurfaceFit::Fill),
        _ => still,
    };
    if let Some(pr) = e.progress.filter(|_| !e.played && !current) {
        still = still.child(el().pin(Some(0.0), None, Some(0.0), Some(0.0)).h(3.0).fill(black(0.5))
            .child(el().h_full().w_frac(pr.clamp(0.0, 1.0) as f32).fill(accent)));
    }
    if current {
        still = still.child(el().pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0)).center().fill(black(0.45))
            .child(icon(if p.snap.paused { &ic::PAUSE } else { &ic::PLAY }, 22.0).color(white(1.0))));
    }
    let se = match (e.season, e.number) {
        (Some(a), Some(b)) => format!("S{a}:E{b}"),
        (None, Some(b)) => format!("E{b}"),
        _ => String::new(),
    };
    let mut meta = se;
    if current { meta = if meta.is_empty() { "Now Playing".into() } else { format!("{meta} · Now Playing") }; }
    else if e.runtime > 0.0 { meta = format!("{meta} · {}m", (e.runtime / 60.0).round() as u64); }
    let id = e.id.clone();
    let label = format!("{} {}", meta, e.title);
    let fill = if current { white(0.1) } else { black(0.0) };
    let hover = white(if current { 0.12 } else { 0.06 });
    let head = || col().gap(3.0).grow(1.0).min_w(0.0)
        .child(text(meta.as_str()).font(TINY).color(white(if current { 0.9 } else { 0.6 })))
        .child(text(e.title.as_str()).font(LABEL).color(white(1.0)).wrap().max_lines(2));
    let mut r = match synopsis {
        Some(syn) => {
            // The synopsis fades on the panel's own settle spring when the current episode changes;
            // the player root's motion spring (none under Reduce Motion) animates the row height.
            let syn_el = text(syn).key(format!("player/queue/{}/synopsis", e.id))
                .font(SYNOPSIS).color(theme.text_secondary).wrap().w_full()
                .transition(Transition::opacity());
            let card = match SYNOPSIS_LAYOUT {
                SynopsisLayout::Column => row().w_full().padding(QUEUE_ROW_PAD).gap(QUEUE_TEXT_GAP).items_start().radius(8.0)
                    .child(still)
                    .child(head().child(syn_el.pt(3.0))),
                SynopsisLayout::Below => col().w_full().padding(QUEUE_ROW_PAD).gap(SYNOPSIS_GAP).radius(8.0)
                    .child(row().w_full().gap(QUEUE_TEXT_GAP).items_center().child(still).child(head()))
                    .child(syn_el),
            };
            card.description(syn.to_owned())
        }
        None => row().w_full().padding(QUEUE_ROW_PAD).gap(QUEUE_TEXT_GAP).items_center().radius(8.0)
            .child(still).child(head()),
    };
    r = r.key(format!("player/queue/{}", e.id))
        .role("button").label(label).focusable(true).cursor(Cursor::Pointer)
        .fill(fill).hover_fill(hover).press_fill(white(0.14));
    let r = inset_focus_ring(r, focus);
    if current { r } else { r.on_press(move |s: &mut State, tx: &mut Tx| { tx.instant(); pb::jump(s, &id) }) }
}

// ── Menus ────────────────────────────────────────────────────────────────────────────

/// A speed ("1.0", "1.5", "1.25") with at most two decimals, but always at least one: "1" would
/// make the pill jump a character narrower than "1.5", and "0.75" needs both.
fn trim(v: f64) -> String {
    let mut s = format!("{v:.2}");
    if s.ends_with('0') { s.pop(); }
    s
}

fn scrub_volume(s: &mut State, d: &mut Drag, tx: &mut Tx) {
    let Some(p) = s.playing.as_mut() else { return };
    let v = (d.x / d.w.max(1.0)).clamp(0.0, 1.0) as f64 * 100.0;
    tx.instant();
    if d.phase == Phase::Up {
        p.vol_scrub = None;
        if !d.cancelled() { pb::set_volume_user(s, v); }
    } else {
        p.vol_scrub = Some(v);
        pb::poke(s);
    }
}

/// Subtitles: Off and mpv's subtitle tracks, as one themed in-app menu.
fn subs_menu(s: &mut State, tx: &mut Tx) {
    let Some(p) = s.playing.as_ref() else { return };
    let tracks = p.subtitle_tracks();
    let mut rows = vec![popover::Item::new("no", "Off").checked(!tracks.iter().any(|t| t.selected))];
    for t in &tracks {
        rows.push(popover::Item::new(t.id.to_string(), t.label.clone()).checked(t.selected));
    }
    let menu = popover::Menu::new("Subtitles", 240.0,
        popover::Anchor::Element { key: "player/subs".into(), side: Side::Top, align: Align::End }, rows).instant();
    crate::menu::open(s, menu, crate::menu::Action::Subs, tx);
}

/// Settings: quality, speed, audio, subtitles (tracks and style), and other options, as submenus.
fn settings_menu(s: &mut State, tx: &mut Tx) {
    let Some(menu) = settings_menu_model(s) else { return };
    crate::menu::open(s, menu, crate::menu::Action::Settings, tx);
}

fn settings_menu_model(s: &State) -> Option<popover::Menu> {
    let p = s.playing.as_ref()?;
    let prefs = pb::prefs();
    let item = |id: String, title: String, on: bool| popover::Item::new(id, title).checked(on);
    let quality = pb::quality(prefs.quality);
    // A downloaded file is only ever itself: one option, and picking it does nothing.
    let (quality_name, qualities): (String, Vec<popover::Item>) = if p.local() {
        ("Original (downloaded)".into(), vec![item("quality:local".into(), "Original (downloaded)".into(), true)])
    } else {
        (quality.name.to_string(), pb::QUALITIES.iter()
            .map(|q| item(format!("quality:{}", q.bits), q.name.to_string(), q.bits == prefs.quality)).collect())
    };
    let speed = SPEEDS.iter().map(|v| item(format!("speed:{v}"), format!("{}×", trim(*v)), (v - p.snap.speed).abs() < 0.01)).collect();
    let mut audio: Vec<popover::Item> = p.snap.tracks.iter().filter(|t| t.kind == "audio")
        .map(|t| item(format!("aid:{}", t.id), t.label(), t.selected)).collect();
    // Audio modes: dialogue boost and night mode, as a separated section beneath the audio
    // tracks. Absent on platforms that can't apply them.
    if pb::audio_modes_supported() {
        audio.push(item("dialogue:1".into(), "Dialogue Boost".into(), prefs.dialogue_boost).group(1));
        audio.push(item("night:1".into(), "Night Mode".into(), prefs.night_mode).group(1));
    }
    let back = SKIPS.iter().map(|n| item(format!("back:{n}"), format!("{n} seconds"), *n == prefs.skip_back)).collect();
    let fwd = SKIPS.iter().map(|n| item(format!("fwd:{n}"), format!("{n} seconds"), *n == prefs.skip_forward)).collect();
    // Subtitles: the track picker, then the style options nested under their own rows.
    // The browser burns subtitles into the transcode, so mpv's size and position don't apply.
    let sub_tracks = p.subtitle_tracks();
    let has_subs = !sub_tracks.is_empty();
    let mut subtitles: Vec<popover::Item> = Vec::new();
    if cfg!(not(target_arch = "wasm32")) || has_subs {
        subtitles.push(item("sid:no".into(), "Off".into(), !sub_tracks.iter().any(|t| t.selected)));
        for t in &sub_tracks {
            subtitles.push(item(format!("sid:{}", t.id), t.label.clone(), t.selected));
        }
    }
    if crate::labs::enabled(s, crate::labs::Lab::SubtitleSearch) {
        subtitles.push(popover::Item::new("sub:search", "Search online…").group(1));
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        let sizes = [(0.75, "Small"), (1.0, "Normal"), (1.25, "Large"), (1.5, "Extra Large")];
        let size = sizes.iter().map(|(v, n)| item(format!("subscale:{v}"), n.to_string(), (v - prefs.sub_scale).abs() < 0.01)).collect::<Vec<_>>();
        let places = [(100, "Bottom"), (92, "Raised"), (84, "Higher")];
        let place = places.iter().map(|(v, n)| item(format!("subpos:{v}"), n.to_string(), *v == prefs.sub_pos)).collect::<Vec<_>>();
        subtitles.push(popover::Item::new("sub:size", "Size").group(2).submenu(size));
        subtitles.push(popover::Item::new("sub:place", "Position").group(2).submenu(place));
    }
    let mut other = vec![
        popover::Item::new("sub:back", format!("Skip Back: {} s", prefs.skip_back)).submenu(back),
        popover::Item::new("sub:fwd", format!("Skip Forward: {} s", prefs.skip_forward)).submenu(fwd),
    ];
    if p.prefs.can_forget() {
        let label = if p.prefs.series_id().is_some() { "Reset settings for this show" } else { "Reset settings for this movie" };
        other.push(popover::Item::new("forget", label).group(1));
    }

    let mut rows = vec![
        popover::Item::new("sub:quality", format!("Quality: {quality_name}")).submenu(qualities),
        popover::Item::new("sub:speed", format!("Speed: {}×", trim(p.snap.speed))).submenu(speed),
    ];
    if prefs.sleep_timer {
        let current = p.sleep.choice;
        let options = crate::sleep_timer::Choice::ALL.into_iter()
            .map(|c| item(format!("sleep:{}", c.id()), c.label().into(), c == current))
            .collect();
        rows.push(popover::Item::new("sub:sleep", format!("Sleep Timer: {}", current.label())).submenu(options));
    }
    if !audio.is_empty() { rows.push(popover::Item::new("sub:audio", "Audio").submenu(audio)); }
    if !subtitles.is_empty() { rows.push(popover::Item::new("sub:subs", "Subtitles").submenu(subtitles)); }
    rows.push(popover::Item::new("sub:other", "Other").group(1).submenu(other));
    Some(popover::Menu::new("Settings", 260.0,
        popover::Anchor::Element { key: "player/settings".into(), side: Side::Top, align: Align::End }, rows).instant())
}

/// Opens the player's Settings menu (with the Subtitles submenu expanded) and seeds the Labs
/// subtitle-search sub-panel with sample results, for the headless screenshot scene.
pub(crate) fn open_subtitle_search_scene(s: &mut State) {
    let Some(mut menu) = settings_menu_model(s) else { return };
    if let Some(idx) = menu.rows.iter().position(|r| r.id == "sub:subs") { menu.path.push(idx); }
    s.menu = Some(crate::menu::Open { menu, action: crate::menu::Action::Settings, target_card: None });
    crate::subtitle_search::seed_scene(s);
}

/// A settings row (`speed:1.5`, `aid:<id>`, `back:30`, …) applied to the player.
pub fn settings_pick(s: &mut State, id: &str) {
    if id == "forget" { pb::forget_prefs(s); return; }
    let Some((k, v)) = id.split_once(':') else { return };
    match k {
        "speed" => if let Ok(v) = v.parse() { pb::set_speed(s, v) },
        "quality" => if let Ok(n) = v.parse() { pb::set_quality(s, n) },
        "aid" => pb::set_track(s, "aid", v),
        "sid" => pb::set_track(s, "sid", v),
        "back" => if let Ok(n) = v.parse() { pb::set_prefs(s, |p| p.skip_back = n) },
        "fwd" => if let Ok(n) = v.parse() { pb::set_prefs(s, |p| p.skip_forward = n) },
        "subscale" => if let Ok(x) = v.parse() { pb::set_prefs(s, |p| p.sub_scale = x) },
        "subpos" => if let Ok(n) = v.parse() { pb::set_prefs(s, |p| p.sub_pos = n) },
        "dialogue" => pb::toggle_audio_mode(s, crate::audio_modes::Mode::Dialogue),
        "night" => pb::toggle_audio_mode(s, crate::audio_modes::Mode::Night),
        "sleep" => if let Some(c) = crate::sleep_timer::Choice::from_id(v) { pb::set_sleep(s, c) },
        _ => {}
    }
}
