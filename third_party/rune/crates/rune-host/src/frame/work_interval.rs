//! A per-frame deadline hint for the CPU performance controller (macOS).
//!
//! A UI that renders a short burst every display refresh and then sleeps looks, to the CPU
//! performance controller, like a light, bursty load: it keeps the cores clocked down, so a
//! frame that needs 2 ms at full clock can take 8–10 ms and miss the refresh. Apple's mechanism
//! for telling the controller that work has a deadline is an `os_workgroup` interval: the
//! threads doing the work join the workgroup, and each work cycle is bracketed by
//! `os_workgroup_interval_start(start, deadline)` / `os_workgroup_interval_finish`. The only
//! public way to create an interval workgroup is AudioToolbox's `AudioWorkIntervalCreate`.
//!
//! [`FrameInterval`] brackets one produced frame (the span of `host_step::run` after the gate
//! decided to draw), with the deadline one display refresh after the frame starts. Nothing
//! runs while the app is idle: no frame, no interval. The frame thread joins once, on its first
//! produced frame, and leaves when it exits.

use std::time::Duration;

#[cfg(target_os = "macos")]
#[allow(unsafe_code)]
mod imp {
    use std::cell::RefCell;
    use std::ffi::{c_char, c_void};
    use std::sync::OnceLock;
    use std::time::Duration;

    type Workgroup = *mut c_void;

    /// `os_workgroup_join_token_s` (`<os/workgroup_base.h>`, 64-bit).
    #[repr(C)]
    struct JoinToken {
        sig: u32,
        opaque: [u8; 36],
    }

    #[repr(C)]
    #[derive(Default)]
    struct Timebase {
        numer: u32,
        denom: u32,
    }

    /// `OS_CLOCK_MACH_ABSOLUTE_TIME` (`<os/clock.h>`).
    const OS_CLOCK_MACH_ABSOLUTE_TIME: u32 = 32;

    #[link(name = "AudioToolbox", kind = "framework")]
    unsafe extern "C" {
        fn AudioWorkIntervalCreate(name: *const c_char, clock: u32, attr: *mut c_void) -> Workgroup;
    }

    unsafe extern "C" {
        fn os_workgroup_join(wg: Workgroup, token: *mut JoinToken) -> i32;
        fn os_workgroup_leave(wg: Workgroup, token: *mut JoinToken);
        fn os_workgroup_interval_start(wg: Workgroup, start: u64, deadline: u64, data: *mut c_void) -> i32;
        fn os_workgroup_interval_finish(wg: Workgroup, data: *mut c_void) -> i32;
        fn mach_absolute_time() -> u64;
        fn mach_timebase_info(info: *mut Timebase) -> i32;
    }

    struct Shared {
        wg: usize,
        numer: u64,
        denom: u64,
    }

    fn shared() -> Option<&'static Shared> {
        static SHARED: OnceLock<Option<Shared>> = OnceLock::new();
        SHARED
            .get_or_init(|| {
                let mut tb = Timebase::default();
                // SAFETY: plain out-parameter call.
                if unsafe { mach_timebase_info(&mut tb) } != 0 || tb.numer == 0 || tb.denom == 0 {
                    return None;
                }
                // SAFETY: a static NUL-terminated name; `attr` must be NULL per the header.
                let wg = unsafe { AudioWorkIntervalCreate(c"rune.frame".as_ptr(), OS_CLOCK_MACH_ABSOLUTE_TIME, std::ptr::null_mut()) };
                (!wg.is_null()).then(|| Shared { wg: wg as usize, numer: u64::from(tb.numer), denom: u64::from(tb.denom) })
            })
            .as_ref()
    }

    /// This thread's membership: joined on the first produced frame, left when the thread exits.
    struct Membership {
        wg: usize,
        token: Box<JoinToken>,
    }

    impl Drop for Membership {
        fn drop(&mut self) {
            // SAFETY: joined on this thread with this token, and left exactly once.
            unsafe { os_workgroup_leave(self.wg as Workgroup, &mut *self.token) };
        }
    }

    thread_local! {
        /// `None` until tried; `Some(None)` when joining failed (never retried).
        static MEMBER: RefCell<Option<Option<Membership>>> = const { RefCell::new(None) };
    }

    fn joined(s: &Shared) -> bool {
        MEMBER.with(|m| {
            let mut m = m.borrow_mut();
            m.get_or_insert_with(|| {
                let mut token = Box::new(JoinToken { sig: 0, opaque: [0; 36] });
                // SAFETY: `token` is a correctly sized out-parameter that outlives the membership.
                let rc = unsafe { os_workgroup_join(s.wg as Workgroup, &mut *token) };
                (rc == 0).then(|| Membership { wg: s.wg, token })
            })
            .is_some()
        })
    }

    pub(super) fn start(period: Duration) -> bool {
        let Some(s) = shared() else { return false };
        if !joined(s) {
            return false;
        }
        // SAFETY: no arguments.
        let now = unsafe { mach_absolute_time() };
        let ticks = (period.as_nanos() as u64).saturating_mul(s.denom) / s.numer;
        // SAFETY: this thread is a member; start/finish are paired by `FrameInterval`.
        unsafe { os_workgroup_interval_start(s.wg as Workgroup, now, now.saturating_add(ticks.max(1)), std::ptr::null_mut()) == 0 }
    }

    pub(super) fn finish() {
        if let Some(s) = shared() {
            // SAFETY: only called after a successful `start` on this thread.
            let _ = unsafe { os_workgroup_interval_finish(s.wg as Workgroup, std::ptr::null_mut()) };
        }
    }
}

/// One produced frame's work interval; finishes when dropped. A no-op off macOS, without a
/// period, or when an interval is already open on this thread (a nested frame).
#[doc(hidden)] pub struct FrameInterval {
    #[cfg(target_os = "macos")]
    started: bool,
}

impl FrameInterval {
    #[doc(hidden)] pub const IDLE: Self = Self {
        #[cfg(target_os = "macos")]
        started: false,
    };

    /// Opens the interval for a frame that must be done within `period` from now.
    #[inline]
    #[doc(hidden)] pub fn begin(&mut self, period: Option<Duration>) {
        #[cfg(target_os = "macos")]
        if !self.started
            && let Some(p) = period.filter(|p| !p.is_zero() && *p < Duration::from_millis(250))
        {
            self.started = imp::start(p);
        }
        #[cfg(not(target_os = "macos"))]
        let _ = period;
    }
}

impl Drop for FrameInterval {
    #[inline]
    fn drop(&mut self) {
        #[cfg(target_os = "macos")]
        if self.started {
            imp::finish();
        }
    }
}