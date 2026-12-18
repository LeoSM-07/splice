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
use rune::{col, el, icon, row, text, Color, El, Icon, TextStyle, Transition, Tx, WakeKey};
use rune_kit_core::glyphs::CIRCLE_CHECK;
use rune::time::Instant;
use std::time::Duration;

/// How long a drop waits before it's worth announcing: a blip that recovers inside it is quiet.
const SETTLE: Duration = Duration::from_secs(1);
/// How long the notice stays up before it leaves on its own.
const LIFE: Duration = Duration::from_secs(3);
/// Its distance from the window's foot and right edge.
const FOOT: f32 = 24.0;
const LABEL: TextStyle = TextStyle::new(13.0, 400.0);
/// One key for the expiry wake, so rescheduling across frames replaces it rather than piling up.
const WAKE: WakeKey = WakeKey::new(0x706c_6179_746f_6173);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    /// The server stopped answering: the shell is Downloads only.
    Offline,
    /// It answers again: the full app is back.
    Online,
    /// The iOS player couldn't start or stopped on an error.
    #[cfg_attr(not(target_os = "ios"), allow(dead_code))]
    PlayFailed,
    /// A verified update is staged and offers Restart.
    UpdateReady,
    /// A bulk or selection action finished.
    Action,
    /// A bulk or selection action couldn't fully finish.
    ActionFailed,
}

impl Kind {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Kind::Offline => "You're offline",
            Kind::Online => "Back online",
            Kind::PlayFailed => "This video couldn't be played",
            Kind::UpdateReady => "Update ready",
            Kind::Action => "Done",
            Kind::ActionFailed => "Couldn't finish",
        }
    }
    pub(crate) fn glyph(self) -> &'static Icon {
        match self {
            Kind::Offline => &icons::OFFLINE,
            Kind::Online => &CIRCLE_CHECK,
            Kind::PlayFailed => &icons::PLAY,
            Kind::UpdateReady => &icons::DOWNLOAD,
            Kind::Action => &CIRCLE_CHECK,
            Kind::ActionFailed => &rune_kit_core::glyphs::INFO,
        }
    }
    /// The glyph's ink alone: a reconnect wears the online green, a drop the app's danger red.
    /// The label stays neutral in both, and so do the pill's fill and shadow.
    fn glyph_color(self, ui: &Ui) -> Color {
        match self {
            Kind::Offline => ui.danger(),
            Kind::Online => crate::view::online_green(),
            Kind::PlayFailed => ui.danger(),
            Kind::UpdateReady => ui.accent(),
            Kind::Action => crate::view::online_green(),
            Kind::ActionFailed => ui.danger(),
        }
    }
}

/// The notice on screen and when it appeared.
pub struct Toast {
    pub kind: Kind,
    /// The update version for [`Kind::UpdateReady`].
    pub version: Option<String>,
    /// An action's own short message for [`Kind::Action`] / [`Kind::ActionFailed`].
    pub text: Option<String>,
    pub shown: Instant,
    /// Tells two notices of the same kind apart, so a replacement plays its entrance again.
    id: u64,
}

impl Toast {
    /// The sentence a notice reads; the update notice names its version.
    pub fn message(&self) -> String {
        if let Some(text) = &self.text { return text.clone(); }
        match (self.kind, self.version.as_deref()) {
            (Kind::UpdateReady, Some(v)) => format!("Splice {v} is ready"),
            _ => self.kind.label().into(),
        }
    }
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
        self.current = Some(Toast { kind, version: None, text: None, shown: Instant::now(), id: self.next_id });
    }
    fn show_action(&mut self, kind: Kind, text: String) {
        self.next_id += 1;
        self.current = Some(Toast { kind, version: None, text: Some(text), shown: Instant::now(), id: self.next_id });
    }
    fn show_update(&mut self, version: String) {
        self.next_id += 1;
        self.current = Some(Toast { kind: Kind::UpdateReady, version: Some(version), text: None, shown: Instant::now(), id: self.next_id });
    }
}

/// A verified update is ready: show the persistent notice with its Restart (desktop) or
/// Refresh (web) button.
#[cfg(not(target_os = "ios"))]
pub fn update_ready(s: &mut State, version: String) {
    s.toast.show_update(version);
}

/// A short confirmation that an action finished (selection actions, metadata refresh, copy).
pub fn action(s: &mut State, text: impl Into<String>) {
    s.toast.show_action(Kind::Action, text.into());
}

/// A short note that an action failed or only partly finished.
pub fn action_failed(s: &mut State, text: impl Into<String>) {
    s.toast.show_action(Kind::ActionFailed, text.into());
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

/// The iOS player couldn't play an item (the reason is logged).
#[cfg(target_os = "ios")]
pub fn play_failed(s: &mut State) { s.toast.show(Kind::PlayFailed); }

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
    if s.toast.current.as_ref().is_some_and(|t| t.kind != Kind::UpdateReady && now >= t.shown + LIFE) {
        s.toast.current = None;
        changed = true;
    }
    let current_deadline = s.toast.current.as_ref()
        .filter(|t| t.kind != Kind::UpdateReady)
        .map(|t| t.shown + LIFE);
    let next = match (s.toast.due, current_deadline) {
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
    if let Some(t) = &s.toast.current {
        layer = layer.child(if t.kind == Kind::UpdateReady { update_toast(s, t, ui) } else { toast(t, ui) });
    }
    layer
}

/// The ready-to-install notice: persistent until dismissed or Restart, with a generous, keyboard
/// focusable Restart button and a dismiss control. Refuses while playing or downloading and shows
/// why inside the notice.
fn update_toast(s: &State, t: &Toast, ui: &Ui) -> El {
    let theme = &ui.t;
    let version = t.version.as_deref().unwrap_or_default();
    let message = t.message();
    let web = cfg!(target_arch = "wasm32");
    let action_label = if web { "Refresh" } else { "Restart" };
    let action_aria = if web {
        format!("Refresh to update to Splice {version}")
    } else {
        format!("Restart to update to Splice {version}")
    };
    let action_help = if web { "Refresh to update" } else { "Restart to update" };
    let mut copy = col().key("toast/update-ready/copy").role("status").label(message.clone())
        .gap(2.0).grow(1.0).shrink().min_w(0.0)
        .child(text(message).key("toast/update-ready/label").font(TextStyle::new(14.0, 400.0)).color(theme.text));
    if let Some(note) = &s.updates.restart_note {
        copy = copy.child(text(note.clone()).key("toast/update-ready/note")
            .font(TextStyle::new(12.5, 400.0)).color(theme.text_secondary).wrap());
    }
    let restart = row().key("toast/update-ready/restart").role("button")
        .label(action_aria).help(action_help)
        .focusable(true).h(28.0).px(12.0).center().radius(7.0)
        .fill(theme.text).hover_fill(theme.text.alpha(0.85))
        .cursor(rune::Cursor::Pointer).press_brightness(1.08)
        .on_press(|s: &mut State, tx: &mut Tx| crate::update::install(s, tx))
        .child(text(action_label).font(TextStyle::new(13.0, 500.0)).color(theme.bg));
    let dismiss = el().key("toast/update-ready/dismiss").role("button").label("Dismiss update notice")
        .help("Dismiss").focusable(true).size(28.0, 28.0).center().radius(7.0)
        .fill(Color::TRANSPARENT).hover_fill(theme.control_off).cursor(rune::Cursor::Pointer)
        .on_press(|s: &mut State, tx: &mut Tx| {
            s.updates.dismissed = true;
            s.updates.restart_note = None;
            s.toast.current = None;
            #[cfg(target_arch = "wasm32")]
            crate::update::dismiss_web(s);
            tx.animated();
        })
        .child(icon(&rune_kit_core::glyphs::CLOSE, 14.0).color(theme.text_secondary).a11y_hidden());
    let card = row().key("toast/update-ready").max_w(540.0).pl(16.0).pr(10.0).py(8.0)
        .gap(12.0).items_center().radius(16.0).fill(crate::popover::menu_bg(theme))
        .border(1.0, theme.card_border)
        .child(copy).child(restart).child(dismiss);
    let card = ui.k.elevate(card, &crate::popover::menu_elevation(theme));
    let (open, exit) = transition(ui);
    el().key("toast/update-ready/notice")
        .transition(Transition::asymmetric(open, exit))
        .child(card)
}

fn toast(t: &Toast, ui: &Ui) -> El {
    let theme = &ui.t;
    let message = t.message();
    let mut pill = row().key(format!("toast/pill/{}/{}", t.kind.label(), t.id))
        .role("status").label(message.clone())
        .h(38.0).px(15.0).gap(9.0).items_center().radius(19.0)
        .fill(crate::popover::menu_bg(theme))
        // Visual only: every press goes through to the page under it.
        .inert()
        .child(icon(t.kind.glyph(), 15.0).color(t.kind.glyph_color(ui)).a11y_hidden())
        .child(text(message).font(LABEL).color(theme.text).max_w(440.0).truncate());
    pill = ui.k.elevate(pill, &crate::popover::menu_elevation(theme));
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
