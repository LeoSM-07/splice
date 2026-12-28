//! Presenting around macOS full-screen transitions: what a frame may do while AppKit animates,
//! and the one resume after it (`chrome::full_screen::Hold` says why).

use super::*;
use crate::window::DriverBridge;
use crate::window::chrome::full_screen::Hold;
use crate::window::state::Cover;
use crate::window::surface::BackoffEvent;
use winit::event_loop::ActiveEventLoop;

impl Host {
    /// Whether this frame must not ask for a drawable now. `resizing` is a frame AppKit's own
    /// resize draws. A frame held back leaves no cover and no backoff behind: display ticks and
    /// the presented handlers ask again, and the end of the transition draws in any case.
    #[doc(hidden)] pub fn holds_for_full_screen(&mut self, resizing: bool) -> bool {
        let Some(l) = self.win.as_ref() else { return false };
        let ticking = l.paced();
        let hold = l.native.full_screen.hold(ticking);
        // A window that never presented has nothing queued, and must show its first frame.
        let never_presented = l.native.present.is_some()
            && l.native.present_log.as_ref().is_some_and(|log| log.last_acquired() == 0);
        if hold == Hold::None || never_presented { return false; }
        let moving = l.native.full_screen.state().is_transitioning();
        let held = match hold {
            Hold::None => false,
            Hold::All => !resizing || !l.drawable_free(),
            Hold::UntilFree => !l.drawable_free() || (moving && l.natively_occluded()),
        };
        if !held { return false; }
        l.native.full_screen.owe_frame();
        if l.native.shadow.is_none() && let Some(log) = l.native.present_log.as_ref() {
            log.watch(true);
        }
        if moving {
            // The app still runs what this frame would have run.
            if let Some(l) = self.win.as_mut() { l.timer_frame.drawn(); }
            self.app.covered_wake();
            self.clipboard.flush_core(self.app.rt_mut());
        }
        true
    }

    /// Once per event-loop turn: dispatches a request that waited for its frames to land, draws
    /// a frame that was held back once a drawable is free, and resumes after a transition.
    #[doc(hidden)] pub fn poll_full_screen_present(&mut self, event_loop: &ActiveEventLoop) {
        let Some(l) = self.win.as_ref() else { return };
        if l.is_panel() { return; }
        let _ = l.apply_pending_full_screen();
        if l.native.full_screen.take_ended() {
            self.resume_after_full_screen(event_loop);
            return;
        }
        let l = self.win.as_ref().expect("checked above");
        if !l.native.full_screen.owes_frame() { return; }
        let ready = match l.native.full_screen.hold(l.paced()) {
            Hold::None => true,
            Hold::All => false,
            Hold::UntilFree => l.drawable_free(),
        };
        if ready {
            l.native.full_screen.present.owed_drawn();
            if l.native.shadow.is_none() && let Some(log) = l.native.present_log.as_ref() {
                log.watch(false);
            }
            l.request_redraw();
        }
    }

    /// AppKit finished, refused or lost a transition: the window presents again from a clean
    /// state, whatever a frame, an occlusion report or the display link was left in meanwhile.
    fn resume_after_full_screen(&mut self, event_loop: &ActiveEventLoop) {
        let Some(l) = self.win.as_ref() else { return };
        if l.native.shadow.is_none() && let Some(log) = l.native.present_log.as_ref() {
            log.watch(false);
        }
        if !self.life.shown() { return; }
        // An occlusion report older than AppKit's own state goes, with the guess of a refused
        // drawable. A window really covered or minimized stays covered: AppKit says when it
        // shows again.
        if !self.recover_stale_macos_system_cover() {
            self.life.cover(Cover::Surface, false);
        }
        if self.life.uncovered() {
            self.sync_metal_surface_host_occluded(false);
            self.app.set_live_visible(true);
            let Some(l) = self.win.as_mut() else { return };
            l.backoff_step(BackoffEvent::Uncovered);
            let _ = l.restore_hidden_drawable_internal();
            // The window came back on another Space, or another display: a link made for the old
            // one may never tick again.
            if !l.native.mode.cpu_draws() {
                crate::platform::display_link::DisplayLink::rebuild_or_create_slot(
                    &mut l.native.pacing,
                    &l.window,
                    &self.frame_wake,
                    |p| self.pacing_config.apply(p),
                );
            }
            l.damage.reset();
            l.presented = None;
            l.bump_swap_generation();
            l.timer_frame.no_longer_quiet();
            l.loop_frame.touched();
            self.reset_frame_hold();
        }
        let Some(l) = self.win.as_ref() else { return };
        let size = l.window.inner_size();
        // A resize AppKit made without a report still gets its drawable.
        if size.width > 0 && size.height > 0 && (l.config.width, l.config.height) != (size.width, size.height) {
            self.on_resized(event_loop, size, false);
        }
        if let Some(l) = self.win.as_ref() { l.request_redraw(); }
    }
}
