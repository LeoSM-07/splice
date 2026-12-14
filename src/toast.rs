//! A small notice in the window's bottom-right corner: "You're offline" and back again.
//!
//! One at a time. A connection drop waits out [`SETTLE`] before it announces anything, so a blip
//! that recovers on the next probe says nothing at all; a reconnect after a settled drop says it
//! is back. The notice leaves itself after [`LIFE`], on the app's own clock: `poll` asks
//! the runtime for a wake at whichever deadline comes first, rather than ticking frames.
//!
//! The pill is inert, so presses go through it to the page under it — but its box also watches
//! window presses ([`rune::El::on_any_press`]), and a press inside it dismisses it.

use crate::icons;
use crate::view::{springs, Ui};
use crate::State;
use rune::{el, icon, row, text, Color, El, Icon, TextStyle, Transition, Tx, WakeKey};
use rune_kit_core::glyphs::CIRCLE_CHECK;
use rune::time::Instant;
use std::time::Duration;

/// How long a drop waits before it's worth announcing: a blip that recovers inside it is quiet.
const SETTLE: Duration = Duration::from_secs(1);
/// How long the notice stays up before it leaves on its own.
const LIFE: Duration = Duration::from_secs(3);
/// Its distance from the window's foot and right edge.
const FOOT: f32 = 24.0;
const LABEL: TextStyle = TextStyle::new(13.0, 500.0);
/// One key for the expiry wake, so rescheduling across frames replaces it rather than piling up.
const WAKE: WakeKey = WakeKey::new(0x706c_6179_746f_6173);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    /// The server stopped answering: the shell is Downloads only.
    Offline,
    /// It answers again: the full app is back.
    Online,
    /// A feature the web build doesn't ship yet was pressed.
    NoVideo,
    NoDownloads,
}

impl Kind {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Kind::Offline => "You're offline",
            Kind::Online => "Back online",
            Kind::NoVideo => {
                #[cfg(target_os = "ios")]
                { "Video playback isn't available on iOS yet" }
                #[cfg(not(target_os = "ios"))]
                { "Video playback isn't available in the web build yet" }
            }
            Kind::NoDownloads => {
                #[cfg(target_os = "ios")]
                { "Downloads aren't available on iOS yet" }
                #[cfg(not(target_os = "ios"))]
                { "Downloads aren't available on the web yet" }
            }
        }
    }
    pub(crate) fn glyph(self) -> &'static Icon {
        match self {
            Kind::Offline => &icons::OFFLINE,
            Kind::Online => &CIRCLE_CHECK,
            Kind::NoVideo => &icons::PLAY,
            Kind::NoDownloads => &icons::DOWNLOAD,
        }
    }
    /// The glyph's ink alone: a reconnect wears the online green, a drop the app's danger red.
    /// The label stays neutral in both, and so do the pill's fill and shadow.
    fn glyph_color(self, ui: &Ui) -> Color {
        match self {
            Kind::Offline => ui.danger(),
            Kind::Online => crate::view::online_green(),
            Kind::NoVideo | Kind::NoDownloads => ui.t.text_secondary,
        }
    }
}

/// The notice on screen and when it appeared.
pub struct Toast {
    pub kind: Kind,
    pub shown: Instant,
    /// Tells two notices of the same kind apart, so a replacement plays its entrance again.
    id: u64,
}

/// What the app remembers between commits: the one notice, a drop still settling, and whether a
/// settled drop should be answered with a reconnect notice.
#[derive(Default)]
pub struct Notices {
    pub current: Option<Toast>,
    /// A drop that hasn't been announced yet: announce it at this instant unless it recovers.
    due: Option<Instant>,
    /// The drop lasted past [`SETTLE`], so a reconnect is worth a notice even if the offline
    /// one has already left.
    settled: bool,
    next_id: u64,
}

impl Notices {
    fn show(&mut self, kind: Kind) {
        self.next_id += 1;
        self.current = Some(Toast { kind, shown: Instant::now(), id: self.next_id });
    }
}

/// The connection dropped: hold the notice for a moment so a blip stays quiet.
pub fn dropped(s: &mut State) {
    s.toast.current = None;
    s.toast.due = Some(Instant::now() + SETTLE);
    s.toast.settled = false;
}

/// The server answered again. Cancel a drop that never settled; otherwise say it's back online.
pub fn restored(s: &mut State) {
    if s.toast.due.take().is_some() {
        s.toast.settled = false;
        return;
    }
    if s.toast.settled {
        s.toast.settled = false;
        s.toast.show(Kind::Online);
    }
}

/// Signing out: no notice survives into the next profile.
pub fn clear(s: &mut State) { s.toast = Notices::default(); }

/// The web build pressed a feature it doesn't ship yet.
#[cfg(any(target_arch = "wasm32", target_os = "ios"))]
pub fn no_video(s: &mut State) { s.toast.show(Kind::NoVideo); }

#[cfg(any(target_arch = "wasm32", target_os = "ios"))]
pub fn no_downloads(s: &mut State) { s.toast.show(Kind::NoDownloads); }

/// Runs on every `poll`: show a settled drop, retire an expired notice, and ask for a wake at
/// the next deadline. Returns whether the tree changed.
pub fn tick(s: &mut State, tx: &mut Tx) -> bool {
    let now = Instant::now();
    let mut changed = false;
    if s.toast.due.is_some_and(|at| now >= at) {
        s.toast.due = None;
        s.toast.settled = true;
        s.toast.show(Kind::Offline);
        changed = true;
    }
    if s.toast.current.as_ref().is_some_and(|t| now >= t.shown + LIFE) {
        s.toast.current = None;
        changed = true;
    }
    let next = match (s.toast.due, s.toast.current.as_ref().map(|t| t.shown + LIFE)) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (a, b) => a.or(b),
    };
    if let Some(at) = next {
        tx.wake_after_key(WAKE, at.saturating_duration_since(now));
    }
    if changed { tx.animated(); }
    changed
}

/// The always-mounted bottom-right layer; the notice is its only child while one is up. Pinned
/// by its right edge alone, so its box is the notice's and presses elsewhere pass through.
pub fn layer(s: &State, ui: &Ui) -> El {
    let mut layer = el().key("toast").pin(None, None, Some(FOOT), Some(FOOT));
    if let Some(t) = &s.toast.current { layer = layer.child(toast(t, ui)); }
    layer
}

fn toast(t: &Toast, ui: &Ui) -> El {
    let theme = &ui.t;
    let mut pill = row().key(format!("toast/pill/{}/{}", t.kind.label(), t.id))
        .role("status").label(t.kind.label())
        .h(38.0).px(15.0).gap(9.0).items_center().radius(19.0)
        .fill(crate::popover::menu_bg(theme))
        .shadow(14.0, 36.0, theme.shadow)
        // Visual only: every press goes through to the page under it.
        .inert()
        .child(icon(t.kind.glyph(), 15.0).color(t.kind.glyph_color(ui)).a11y_hidden())
        .child(text(t.kind.label()).font(LABEL).color(theme.text).max_w(440.0).truncate());
    pill = ui.k.elevate(pill, &ui.k.elevation.floating);
    // The wrapper's box is the pill's box. Watching presses there (the wrapper takes no hits)
    // makes the notice dismissible while it stays inert.
    let (open, exit) = transition(ui);
    el().key(format!("toast/notice/{}", t.id))
        .on_any_press(|s: &mut State, _: rune::PointerButton, p: rune::PointerEvent, tx: &mut Tx| {
            if p.x >= 0.0 && p.y >= 0.0 && p.x <= p.w && p.y <= p.h {
                s.toast.current = None;
                tx.animated();
            }
        })
        .transition(Transition::asymmetric(open, exit))
        .child(pill)
}

/// Slide up and fade in, back down and fade out; Reduce Motion keeps the fade only.
fn transition(ui: &Ui) -> (Transition, Transition) {
    if ui.reduced {
        let fade = Transition::opacity().springs(springs());
        (fade, fade)
    } else {
        let open = Transition::offset(0.0, 10.0).combined(Transition::opacity()).springs(springs());
        let exit = Transition::offset(0.0, 10.0).combined(Transition::opacity()).springs(springs());
        (open, exit)
    }
}
