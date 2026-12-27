//! AppKit display-change notification observer (`NSApplicationDidChangeScreenParametersNotification`)
//! so display additions, removals, scale, mode, and arrangement changes wake the event loop
//! without polling, even when no window is open.

#![allow(unsafe_code)]

use std::ptr::NonNull;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use rune_objc::app_kit::NSWorkspace;
use rune_objc::foundation::{NSNotification, NSNotificationCenter, NSThread};
use rune_objc::{AnyObject, NSString, RcBlock, Retained, autoreleasepool, lookup_class};

use crate::runtime::Waker;

/// Registered `NSNotificationCenter` observer token for screen parameter changes.
#[doc(hidden)] pub struct MacDisplayWatch {
    token: Retained<AnyObject>,
    queued: Arc<AtomicBool>,
}

impl MacDisplayWatch {
    #[doc(hidden)] pub fn new(wake: Waker) -> Option<Self> {
        if !NSThread::is_main_thread() {
            return None;
        }
        let queued = Arc::new(AtomicBool::new(false));
        let queued_cb = queued.clone();
        let block = RcBlock::new(move |_: NonNull<NSNotification>| {
            if !queued_cb.swap(true, Ordering::AcqRel) {
                wake();
            }
        });
        let name = NSString::from_str("NSApplicationDidChangeScreenParametersNotification");
        let token = autoreleasepool(|| {
            let center = NSNotificationCenter::default_center();
            // SAFETY: called on the main thread; `block` captures only `'static + Send + Sync`
            // state (`Arc<AtomicBool>` and `Waker`), and `add_observer_for_name` copies `block`
            // and retains the returned opaque observer token removed in `Drop`.
            unsafe { center.add_observer_for_name(Some(&name), None, None, &block) }
        });
        Some(Self { token, queued })
    }

    #[doc(hidden)] pub fn clear_queued(&self) {
        self.queued.store(false, Ordering::Release);
    }
}

impl Drop for MacDisplayWatch {
    fn drop(&mut self) {
        autoreleasepool(|| {
            NSNotificationCenter::default_center().remove_observer(&self.token);
        });
    }
}

/// Registered `NSWorkspace.sharedWorkspace.notificationCenter` observers for active Space
/// changes, app activation and display sleep/wake transitions. Space changes drive
/// `App::on_active_space` and cursor re-sync; activation and display wake drive cursor re-sync.
#[doc(hidden)] pub struct MacActiveSpaceWatch {
    workspace_center: Retained<NSNotificationCenter>,
    default_center: Retained<NSNotificationCenter>,
    space_tokens: Vec<Retained<AnyObject>>,
    cursor_tokens: Vec<Retained<AnyObject>>,
    default_tokens: Vec<Retained<AnyObject>>,
    queued: Arc<AtomicBool>,
    cursor_queued: Arc<AtomicBool>,
}

impl MacActiveSpaceWatch {
    #[doc(hidden)] pub fn new(wake: Waker, cursor_wake: Waker) -> Option<Self> {
        if !NSThread::is_main_thread() {
            return None;
        }
        autoreleasepool(|| {
            let workspace_center = lookup_class(c"NSWorkspace")
                .map(|_| NSWorkspace::shared_workspace().notification_center())?;
            let default_center = lookup_class(c"NSNotificationCenter")
                .map(|_| NSNotificationCenter::default_center())?;
            Some(Self::from_centers(workspace_center, default_center, wake, cursor_wake))
        })
    }

    #[doc(hidden)] pub fn from_centers(
        workspace_center: Retained<NSNotificationCenter>,
        default_center: Retained<NSNotificationCenter>,
        wake: Waker,
        cursor_wake: Waker,
    ) -> Self {
        let queued = Arc::new(AtomicBool::new(false));
        let cursor_queued = Arc::new(AtomicBool::new(false));
        let mut watch = Self {
            workspace_center,
            default_center,
            space_tokens: Vec::new(),
            cursor_tokens: Vec::new(),
            default_tokens: Vec::new(),
            queued,
            cursor_queued,
        };
        watch.space_tokens.push(add_observer(
            &watch.workspace_center,
            "NSWorkspaceActiveSpaceDidChangeNotification",
            &watch.queued,
            wake,
            "active space notification callback panicked",
        ));
        for name in [
            "NSWorkspaceScreensDidSleepNotification",
            "NSWorkspaceScreensDidWakeNotification",
            "NSWorkspaceWillSleepNotification",
            "NSWorkspaceDidWakeNotification",
            "NSWorkspaceSessionDidBecomeActiveNotification",
        ] {
            watch.cursor_tokens.push(add_observer(
                &watch.workspace_center,
                name,
                &watch.cursor_queued,
                cursor_wake.clone(),
                "cursor wake notification callback panicked",
            ));
        }
        watch.default_tokens.push(add_observer(
            &watch.default_center,
            "NSApplicationDidBecomeActiveNotification",
            &watch.cursor_queued,
            cursor_wake,
            "app activation notification callback panicked",
        ));
        watch
    }

    #[doc(hidden)] pub fn clear_queued(&self) {
        self.queued.store(false, Ordering::Release);
        self.cursor_queued.store(false, Ordering::Release);
    }
}

fn add_observer(
    center: &NSNotificationCenter,
    name: &str,
    queued: &Arc<AtomicBool>,
    wake: Waker,
    panic_message: &'static str,
) -> Retained<AnyObject> {
    let queued_cb = queued.clone();
    let block = RcBlock::new(move |_: NonNull<NSNotification>| {
        if !queued_cb.swap(true, Ordering::AcqRel)
            && std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| wake())).is_err()
        {
            eprintln!("rune: {panic_message}");
        }
    });
    let name = NSString::from_str(name);
    autoreleasepool(|| {
        // SAFETY: `center` is a live `NSNotificationCenter`; `block` captures only
        // `'static + Send + Sync` state (`Arc<AtomicBool>` and `Waker`) and catches panics
        // before unwinding across the Objective-C ABI boundary. `add_observer_for_name` copies
        // `block` and retains the returned opaque observer token removed in `Drop`.
        unsafe { center.add_observer_for_name(Some(&name), None, None, &block) }
    })
}

impl Drop for MacActiveSpaceWatch {
    fn drop(&mut self) {
        autoreleasepool(|| {
            for token in self.space_tokens.drain(..) {
                self.workspace_center.remove_observer(&token);
            }
            for token in self.cursor_tokens.drain(..) {
                self.workspace_center.remove_observer(&token);
            }
            for token in self.default_tokens.drain(..) {
                self.default_center.remove_observer(&token);
            }
        });
    }
}
