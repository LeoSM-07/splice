//! macOS native full-screen transition state machine and titlebar-inset guard.
//!
//! AppKit posts four public `NSWindow` notifications around a native Space transition:
//! `NSWindowWillEnterFullScreenNotification`, `NSWindowDidEnterFullScreenNotification`,
//! `NSWindowWillExitFullScreenNotification`, and `NSWindowDidExitFullScreenNotification`.
//! Following Chromium's `NativeWidgetMac::IsFullscreen()` (`target_fullscreen_state_`), Rune
//! flips `Cx::is_full_screen()` at the `Will*` notifications so custom titlebars adapt before
//! AppKit's Space animation starts, and reconciles on `Did*` and OS state sync when a
//! transition settles or fails.
#![cfg_attr(not(any(test, feature = "test-hooks", target_os = "macos")), allow(dead_code))]

use crate::machine::Effects;


/// Full-screen transition phase of a macOS window.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[doc(hidden)] pub enum State {
    #[default]
    Windowed,
    Entering,
    FullScreen,
    Exiting,
}

impl State {
    /// Initial phase from the live window's winit and AppKit full-screen flags.
    #[doc(hidden)] pub const fn from_os(winit_full_screen: bool, style_mask_full_screen: bool) -> Self {
        if style_mask_full_screen {
            Self::FullScreen
        } else if winit_full_screen {
            Self::Entering
        } else {
            Self::Windowed
        }
    }

    /// Whether the window is entering or in full screen (`Cx::is_full_screen`).
    #[doc(hidden)] pub const fn is_full_screen(self) -> bool {
        matches!(self, Self::Entering | Self::FullScreen)
    }

    /// Whether AppKit is animating into or out of full screen. Synchronous resize draws are
    /// deferred to the ordinary asynchronous redraw path while transitioning.
    #[doc(hidden)] pub const fn is_transitioning(self) -> bool {
        matches!(self, Self::Entering | Self::Exiting)
    }

    /// Whether the transition (if any) has settled into a stable windowed or full-screen state.
    #[doc(hidden)] pub const fn is_settled(self) -> bool {
        matches!(self, Self::Windowed | Self::FullScreen)
    }
}

/// Events driving the macOS full-screen transition state machine.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[doc(hidden)] pub enum Event {
    /// `NSWindowWillEnterFullScreenNotification`.
    WillEnter,
    /// `NSWindowDidEnterFullScreenNotification`.
    DidEnter,
    /// `NSWindowWillExitFullScreenNotification`.
    WillExit,
    /// `NSWindowDidExitFullScreenNotification`.
    DidExit,
    /// AppKit delegate `windowDidFailToEnterFullScreen:` (delivered by rune-window as an
    /// internal notification; AppKit has no public notification name for it).
    FailEnter,
    /// AppKit delegate `windowDidFailToExitFullScreen:` (an aborted or refused exit).
    FailExit,
    /// Observed OS window state from `sync_chrome_core`: winit's `window.fullscreen().is_some()`
    /// and AppKit's `NSWindowStyleMask::FullScreen`. Reconciles missed notifications and failed
    /// or abandoned transitions when a callback was never delivered.
    Sync { winit_full_screen: bool, style_mask_full_screen: bool },
}

/// Side effect requested by a transition.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[doc(hidden)] pub enum Effect {
    /// Mark full-screen chrome dirty and ask AppKit's content view to redraw so
    /// `sync_chrome_core` updates `Cx::is_full_screen`, `Cx::titlebar_inset`, and
    /// `Cx::chrome_insets`.
    Redraw,
}

/// Advances the macOS full-screen transition state machine.
#[doc(hidden)] pub fn step(state: &mut State, event: Event) -> Effects<Effect> {
    let next = match (*state, event) {
        (State::Windowed | State::Exiting, Event::WillEnter) => State::Entering,
        (State::Entering | State::FullScreen, Event::WillEnter) => return Effects::none(),

        (State::Windowed | State::Entering | State::Exiting, Event::DidEnter) => State::FullScreen,
        (State::FullScreen, Event::DidEnter) => return Effects::none(),

        (State::FullScreen | State::Entering, Event::WillExit) => State::Exiting,
        (State::Windowed | State::Exiting, Event::WillExit) => return Effects::none(),

        (State::Entering | State::FullScreen | State::Exiting, Event::DidExit) => State::Windowed,
        (State::Windowed, Event::DidExit) => return Effects::none(),

        // AppKit's delegate failure callbacks: an enter that did not happen leaves the window
        // windowed, and an exit that was refused/abandoned leaves it in full screen. Both must
        // redraw so the chrome flags stop reflecting the in-flight transition.
        (State::Entering | State::Exiting, Event::FailEnter) => State::Windowed,
        (State::Windowed | State::FullScreen, Event::FailEnter) => return Effects::none(),
        (State::Entering | State::Exiting, Event::FailExit) => State::FullScreen,
        (State::Windowed | State::FullScreen, Event::FailExit) => return Effects::none(),

        (State::Windowed, Event::Sync { style_mask_full_screen: true, .. }) => State::FullScreen,
        (State::Windowed, Event::Sync { .. }) => return Effects::none(),

        // Both live flags report windowed: recover a missed/failed exit or a failed enter.
        // A windowed+full-screen flag pair is normal mid-transition (AppKit's style bit or
        // winit's cached fullscreen can lead the other), so it never settles early here; the
        // delegate callbacks (including FailExit) are the authoritative finish/failure signals.
        (
            State::Entering | State::FullScreen | State::Exiting,
            Event::Sync { winit_full_screen: false, style_mask_full_screen: false },
        ) => State::Windowed,
        (State::Entering | State::FullScreen | State::Exiting, Event::Sync { .. }) => return Effects::none(),
    };
    *state = next;
    Effects::one(Effect::Redraw)
}

/// A full-screen request from `Tx::toggle_full_screen` / `Tx::set_full_screen`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[doc(hidden)] pub enum Request {
    Set(bool),
    Toggle,
}

/// Serialized full-screen wish for a macOS window.
///
/// AppKit runs one full-screen Space transition at a time. While one is in flight (or our own
/// request has been handed to rune-window and AppKit has not notified its start yet), later
/// requests update only the latest wish; the wish is dispatched once the transition settles.
/// A failed or aborted transition folds the wish back to the window's real state, except when a
/// newer request queued during the transition asks for the other state (then it is dispatched
/// after the failure, provided it differs from where the window actually landed).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[doc(hidden)] pub struct Wish {
    actual: bool,
    wanted: bool,
    issued: Option<bool>,
    /// Whether AppKit ever reported `WillEnter` / `WillExit` for `issued`. A request AppKit
    /// silently ignored (sheet open, minimized, another Space) stays unconfirmed: a later
    /// request must be able to retry it instead of being swallowed forever.
    confirmed: bool,
    dispatch: Option<bool>,
}

impl Wish {
    /// A settled window whose real full-screen state is `actual`.
    #[doc(hidden)] pub const fn new(actual: bool) -> Self {
        Self { actual, wanted: actual, issued: None, confirmed: false, dispatch: None }
    }

    /// Initial wish matching a window's observed transition phase.
    #[doc(hidden)] pub const fn from_state(state: State) -> Self {
        match state {
            State::Windowed => Self::new(false),
            State::FullScreen => Self::new(true),
            State::Entering => Self { actual: false, wanted: true, issued: Some(true), confirmed: true, dispatch: None },
            State::Exiting => Self { actual: true, wanted: false, issued: Some(false), confirmed: true, dispatch: None },
        }
    }

    /// The last settled real state.
    #[doc(hidden)] pub const fn actual(self) -> bool { self.actual }
    /// The latest desired state (queued or in flight).
    #[doc(hidden)] pub const fn wanted(self) -> bool { self.wanted }
    /// The target of the transition currently in flight or awaiting dispatch.
    #[doc(hidden)] pub const fn issued(self) -> Option<bool> { self.issued }
    /// Whether a platform call is waiting to be dispatched by the host.
    #[doc(hidden)] pub const fn has_dispatch(self) -> bool { self.dispatch.is_some() }
    /// Whether AppKit confirmed the in-flight target with a `Will*` callback.
    #[doc(hidden)] pub const fn issued_confirmed(self) -> bool { self.confirmed }

    fn schedule_if_idle(&mut self) {
        if self.issued.is_none() && self.wanted != self.actual {
            self.issued = Some(self.wanted);
            self.confirmed = false;
            self.dispatch = Some(self.wanted);
        }
    }

    /// Records a user/app request, queueing it if an AppKit transition is confirmed in flight.
    /// An unconfirmed request (AppKit never posted `Will*` yet) is not allowed to swallow later
    /// requests: a later request for the same target dispatches again, and one back to the real
    /// state cancels the queued dispatch while still catching a late `Will*` and reversing it.
    #[doc(hidden)] pub fn request(&mut self, request: Request) {
        self.wanted = match request {
            Request::Set(on) => on,
            Request::Toggle => !self.wanted,
        };
        match self.issued {
            Some(_) if !self.confirmed => {
                if self.wanted == self.actual {
                    self.dispatch = None;
                } else {
                    self.issued = Some(self.wanted);
                    self.dispatch = Some(self.wanted);
                }
            }
            Some(_) => {}
            None => self.schedule_if_idle(),
        }
    }

    /// AppKit reported `WillEnter` / `WillExit` with the given target. An externally started
    /// transition (green button, Window menu, Split View) becomes the in-flight target; our own
    /// already-issued target keeps any wish queued meanwhile.
    #[doc(hidden)] pub fn transition_started(&mut self, target: bool) {
        if self.issued != Some(target) {
            let had_issued = self.issued.is_some();
            self.issued = Some(target);
            if !had_issued {
                self.wanted = target;
            }
            self.dispatch = None;
        }
        self.confirmed = true;
    }

    /// AppKit reported a settled state (`DidEnter`/`DidExit` or a failure callback). If the
    /// in-flight target was reached, a queued opposing wish is scheduled; otherwise (failure or
    /// abandoned transition) the wish collapses to where the window actually landed.
    #[doc(hidden)] pub fn settled(&mut self, actual: bool) {
        let issued = self.issued.take();
        self.confirmed = false;
        self.actual = actual;
        if issued == Some(actual) {
            self.schedule_if_idle();
        } else {
            self.wanted = actual;
            self.dispatch = None;
        }
    }

    /// Reconciles with live window flags from `sync_chrome_core` without disturbing an
    /// unsent request; settled flags settle an in-flight transition, idle flags just refresh
    /// the observed state.
    #[doc(hidden)] pub fn observe_live(&mut self, settled_actual: Option<bool>) {
        if self.dispatch.is_some() {
            return;
        }
        match settled_actual {
            Some(actual) if self.issued.is_some() => self.settled(actual),
            Some(actual) => {
                self.actual = actual;
                self.wanted = actual;
            }
            None => {}
        }
    }

    /// Takes the platform target to hand to rune-window, if any is waiting.
    #[doc(hidden)] pub fn take_dispatch(&mut self) -> Option<bool> {
        self.dispatch.take()
    }
}

/// Whether `Win::is_full_screen()` reports full screen for a macOS window. Adopted panels never
/// enter full screen.
#[doc(hidden)] pub const fn window_is_full_screen(state: State, panel: bool) -> bool {
    !panel && state.is_full_screen()
}

/// Target full-screen state for `Tx::toggle_full_screen()`. Returns `None` for adopted panels;
/// otherwise flips the current transition target so mid-transition toggles reverse direction.
#[doc(hidden)] pub const fn toggle_target(state: State, panel: bool) -> Option<bool> {
    if panel { None } else { Some(!state.is_full_screen()) }
}

/// Whether `mac::titlebar_inset` may measure the traffic-light zoom button rect.
///
/// Returns `false` (yielding `0.0`) while `Entering` or `FullScreen` (even before AppKit sets
/// `NSWindowStyleMask::FullScreen`), while AppKit still reports `NSWindowStyleMask::FullScreen`
/// (including while `Exiting` before buttons return), when `FullSizeContentView` is absent, when
/// the button is hidden, or when the zoom button is attached to a different window (such as
/// AppKit's detached full-screen titlebar window during `Exiting`).
#[doc(hidden)] pub const fn can_read_titlebar_inset(
    state: State,
    style_mask_full_screen: bool,
    full_size_content_view: bool,
    button_visible: bool,
    button_in_window: bool,
) -> bool {
    !state.is_full_screen()
        && !style_mask_full_screen
        && full_size_content_view
        && button_visible
        && button_in_window
}

/// Snapshot of AppKit's full-screen geometry used to compute the revealed menu bar + titlebar
/// height covering the top of the window's content.
#[derive(Clone, Copy, Debug, PartialEq)]
#[doc(hidden)] pub struct TopInsetSample {
    /// Window frame in bottom-up global screen points `(x, y, w, h)`.
    pub window_frame: [f64; 4],
    /// Window `contentLayoutRect` in bottom-up window points `(x, y, w, h)`.
    pub content_layout_rect: [f64; 4],
    /// Whether AppKit currently hosts the window's standard controls in a detached full-screen
    /// titlebar window (distinct from the main `NSWindow`).
    pub has_detached_titlebar_window: bool,
    /// Visible screen rectangle `(x, y, w, h)` of the detached full-screen titlebar container
    /// (in bottom-up global screen points), or `None` when absent, hidden, or zero-alpha.
    pub detached_titlebar_rect: Option<[f64; 4]>,
    /// System menu bar height in points (`NSMenu::menuBarHeight`), used to bound how far below
    /// the window's top edge a revealed titlebar can start when it sits under the menu bar.
    pub menu_bar_height: f64,
}

/// Computes the height in window points that the revealed macOS full-screen menu bar and
/// titlebar currently cover at the top of the window's content.
///
/// Returns `0.0` outside settled `State::FullScreen`, when AppKit has not set
/// `NSWindowStyleMask::FullScreen`, when the detached full-screen titlebar is hidden or above
/// the window's top edge, or when geometry is degenerate.
#[doc(hidden)] pub fn revealed_top_inset(
    state: State,
    style_mask_full_screen: bool,
    sample: TopInsetSample,
) -> f32 {
    if state != State::FullScreen || !style_mask_full_screen {
        return 0.0;
    }
    let [wx, wy, ww, wh] = sample.window_frame;
    if !wx.is_finite() || !wy.is_finite() || !ww.is_finite() || !wh.is_finite() || ww <= 0.0 || wh <= 0.0 {
        return 0.0;
    }
    let win_top = wy + wh;
    let win_right = wx + ww;
    let max_inset = wh * 0.5;

    if sample.has_detached_titlebar_window {
        let Some([tx, ty, tw, th]) = sample.detached_titlebar_rect else {
            return 0.0;
        };
        if !tx.is_finite() || !ty.is_finite() || !tw.is_finite() || !th.is_finite() || tw <= 0.0 || th <= 0.0 {
            return 0.0;
        }
        if tx + tw <= wx || tx >= win_right {
            return 0.0;
        }
        let menu_bar = if sample.menu_bar_height.is_finite() { sample.menu_bar_height.max(0.0) } else { 0.0 };
        let max_top_gap = (menu_bar + 24.0).max(64.0);
        let tb_top = ty + th;
        if tb_top < win_top - max_top_gap {
            return 0.0;
        }
        let overlap = win_top - ty;
        if !overlap.is_finite() || overlap <= 0.0 || overlap >= max_inset {
            return 0.0;
        }
        return overlap as f32;
    }

    let [_cx, cy, _cw, ch] = sample.content_layout_rect;
    if !cy.is_finite() || !ch.is_finite() || ch <= 0.0 {
        return 0.0;
    }
    let inset = wh - (cy + ch);
    if !inset.is_finite() || inset <= 0.0 || inset >= max_inset {
        return 0.0;
    }
    inset as f32
}
