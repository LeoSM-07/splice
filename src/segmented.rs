//! The segmented picker and its directional sub-page swipe, shared by the show-detail season
//! picker and Settings' segmented tabs and filters. One implementation, so the recessed track,
//! raised pill, label colours, pill spring and page slide stay identical everywhere.

use crate::view::{Ui, springs};
use crate::State;
use rune::{Color, El, Transition, Tx, el, row};
use rune_kit_core::{Kit, SegmentedControl, SegmentedMetrics};

/// Padding around the kit's control on its recessed track.
pub(crate) const TRACK_PAD: f32 = 4.0;

/// How far a switching sub-page travels sideways, in points.
pub(crate) const SWIPE_DISTANCE: f32 = 48.0;

/// The kit's segmented metrics, with the built-in box when the kit doesn't override them.
pub(crate) fn metrics(k: &Kit) -> SegmentedMetrics {
    k.metrics.segmented.unwrap_or_else(|| SegmentedMetrics::kit(k))
}

/// The recessed track's corner radius: the kit pill's own radius (`radius - inset`, the pill
/// sits inside the control's groove) plus the track padding, so the roundings are concentric.
pub(crate) fn track_radius(k: &Kit) -> f32 {
    let m = metrics(k);
    (m.radius - m.inset).max(0.0) + TRACK_PAD
}

/// The recessed track shared by the season picker and Settings pickers: the window's deep
/// background, padding around the kit control, and corners concentric with its pill.
pub(crate) fn track(ui: &Ui) -> El {
    let radius = track_radius(&ui.k);
    row().animate_layout().self_start().max_w_full().padding(TRACK_PAD).radius(radius).clip_rounded(radius).fill(ui.t.bg)
}

/// The picked segment's pill on the recessed track: one clear but quiet step above the titlebar
/// pill, opaque so its grey renders as authored.
pub(crate) fn pill_fill(dark: bool) -> Color {
    if dark { Color::srgb(0x2c2c2c) } else { Color::srgb(0xbfbfbf) }
}

/// The kit tuned for a segmented control on [`track`]: its selected pill uses the recessed
/// track's raised grey instead of the titlebar pill token.
pub(crate) fn pill_kit(ui: &Ui) -> Kit {
    let mut k = ui.k.clone();
    k.c.bg_base = pill_fill(ui.dark);
    k
}

/// The picker's reserved height: the control plus the track's padding, whatever the kit's
/// segment height is.
pub(crate) fn track_height(k: &Kit) -> f32 {
    metrics(k).height + 2.0 * TRACK_PAD
}

/// The shared segmented picker on its recessed track: the kit's `SegmentedControl` fitted to
/// its widest label, on the season picker's recessed track and raised pill. `key` stays stable
/// across picks so the indicator slides, the labels crossfade and focus survives; `as_tabs`
/// gives page tabs WAI-ARIA tab semantics (the season picker uses the default radiogroup).
pub(crate) fn picker(
    ui: &Ui,
    key: impl Into<String>,
    label: &str,
    tabs: &[&str],
    selected: Option<usize>,
    as_tabs: bool,
    on_pick: impl Fn(&mut State, usize, &mut Tx) + 'static,
) -> El {
    let on_pick = std::rc::Rc::new(on_pick);
    let mut control = SegmentedControl::new(tabs, selected)
        .label(label)
        .fit()
        .scrolls(true)
        .on_pick(move |s: &mut State, i: usize, tx: &mut Tx| on_pick(s, i, tx));
    if as_tabs {
        control = control.as_tabs();
    }
    track(ui).key(key.into()).child(control.build(&pill_kit(ui)))
}

/// The season picker's sub-page swipe, reused by every Settings page tab. The wrapper keeps one
/// stable key and clips the sideways travel; its child is keyed by the current page so the
/// outgoing one takes [`child_exit`](El::child_exit) while the incoming one enters from the
/// side of the newly picked tab. `dir` is +1 for a later tab (incoming from the right, outgoing
/// to the left) and -1 for an earlier one. Reduce Motion: crossfade only, no slide.
pub(crate) fn swipe_page(
    ui: &Ui,
    key: &str,
    page_key: impl Into<String>,
    dir: f32,
    content: El,
) -> El {
    let (enter, exit) = if ui.reduced {
        let fade = Transition::opacity().springs(springs());
        (fade, fade)
    } else {
        let by = SWIPE_DISTANCE * dir;
        (
            Transition::offset(by, 0.0).combined(Transition::opacity()).springs(springs()),
            Transition::offset(-by, 0.0).combined(Transition::opacity()).springs(springs()),
        )
    };
    el().key(key.to_owned()).animate_layout().w_full().clip_rounded(0.0)
        .child_exit(exit)
        .child(content.key(page_key.into()).transition(enter))
}
