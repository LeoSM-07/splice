//! The one place Splice reaches into Rune's UIKit host.
//!
//! Rune's iOS shell (`rune::platform::ios`) owns the scene, the `UIWindow` and its
//! `RuneIosViewController`, whose view is the `CAMetalLayer`-backed `RuneView`. This module finds
//! that host and puts a plain, transparent container between the view controller and `RuneView`,
//! so app-owned native views (the tab bar today, an `AVPlayerViewController` presented by the
//! playback work) can live next to Rune's canvas rather than inside it:
//!
//! ```text
//! UIWindow -> RuneIosViewController -> UIView (clear host container)
//!                                        ├── RuneView (fills, Metal)
//!                                        └── UITabBar (pinned to the bottom)
//! ```
//!
//! Why a sibling instead of a subview of `RuneView`: Rune implements
//! `accessibilityElements` on `RuneView`, returning only its own AccessKit tree. UIKit then never
//! visits `RuneView`'s subviews for VoiceOver, so a tab bar added there would be invisible to
//! assistive technology (and its own accessibility labels would never be read). As a sibling in
//! the root view controller's view it is a normal UIKit view: VoiceOver, Switch Control and
//! Dynamic Type all work, and a UIKit presentation from the root controller (video playback)
//! covers the bar the way a system app's tab bar is covered.
//!
//! Reparenting is deliberately small: the container fills exactly the frame the view controller
//! gave `RuneView`, and `RuneView` keeps filling the container with the same autoresizing mask, so
//! its bounds, safe area, Metal layer and display link stay the same. Rune's
//! `chrome::owning_view_controller` still finds the same `RuneIosViewController` up the responder
//! chain, so orientations, status bar style and home-indicator preferences keep working. A
//! first-class Rune hook for app-owned sibling views (in its scene delegate) would remove the
//! need for this container; at the pinned revision there is none.

#![allow(unsafe_code)]

use std::cell::RefCell;

use block2::Block;
use objc2::msg_send;
use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject, Bool};

/// `UIViewAutoresizingFlexibleWidth | UIViewAutoresizingFlexibleHeight`.
const AUTORESIZE_WIDTH_HEIGHT: usize = (1 << 1) | (1 << 4);

const HOST_IDENTIFIER: &str = "splice.ios.host";

#[derive(Clone)]
struct Views {
    container: Retained<AnyObject>,
    rune: Retained<AnyObject>,
}

thread_local! {
    /// Retained so the views outlive the scene delegate's window teardown for the life of the
    /// process; the tab bar keeps its own strong reference too. Main-thread only.
    static VIEWS: RefCell<Option<Views>> = const { RefCell::new(None) };
}

/// Returns `(container, rune_view)`, installing the container on first use.
///
/// The container is a child of Rune's root `UIViewController` and the parent of `RuneView`; it is
/// the view to add Splice-owned native chrome to. Both pointers are live and retained for the
/// process lifetime (single-scene app).
pub fn views() -> Option<(Retained<AnyObject>, Retained<AnyObject>)> {
    if let Some(v) = VIEWS.with(|v| v.borrow().clone()) {
        return Some((v.container, v.rune));
    }
    install()
}

/// The root view controller Rune's scene delegate made, i.e. the thing to present a
/// `UIViewController` from (video playback, share sheets). Returns the topmost controller when
/// something is already presented. Must be called on the main thread.
pub fn top_view_controller() -> Option<Retained<AnyObject>> {
    let mut presenter = root_view_controller()?;
    loop {
        // SAFETY: main thread, live `UIViewController`.
        let presented: *mut AnyObject = unsafe { msg_send![&*presenter, presentedViewController] };
        if presented.is_null() {
            return Some(presenter);
        }
        // SAFETY: `presented` is a live controller owned by `presenter`.
        presenter = unsafe { Retained::retain(presented) }?;
    }
}

/// Presents `controller` from the root (or topmost presented) view controller. UIKit puts the
/// presented view above the root controller's view, so the native tab bar and Rune's canvas are
/// both covered by a full-screen presentation without the caller juggling z-order. Must be called
/// on the main thread; false when there is no window to present from.
pub fn present(controller: &AnyObject, animated: bool) -> bool {
    present_with(controller, animated, None)
}

/// As [`present`], and calls `completion` once UIKit has finished the presentation. AVKit's
/// Picture-in-Picture restore needs this: it hands its own completion handler through here.
/// Returns false (and does not call `completion`) when there is nothing to present from.
pub fn present_with(controller: &AnyObject, animated: bool, completion: Option<&Block<dyn Fn()>>) -> bool {
    let Some(presenter) = top_view_controller() else {
        return false;
    };
    // Already the top controller (PiP restoring in place): UIKit would refuse to present it over
    // itself, so finish here.
    if std::ptr::eq(&*presenter as *const AnyObject, controller) {
        if let Some(completion) = completion { completion.call(()); }
        return true;
    }
    // SAFETY: main thread; `controller` is a live `UIViewController`; nil completion is allowed.
    let done: *const Block<dyn Fn()> = completion.map_or(std::ptr::null(), |b| b as *const _);
    unsafe {
        let _: () = msg_send![
            &*presenter,
            presentViewController: controller,
            animated: Bool::new(animated),
            completion: done
        ];
    }
    true
}

fn root_view_controller() -> Option<Retained<AnyObject>> {
    let window = key_window()?;
    // SAFETY: main thread, live `UIWindow`.
    let root: *mut AnyObject = unsafe { msg_send![&*window, rootViewController] };
    // SAFETY: `root` is nil or a live controller owned by the window.
    unsafe { Retained::retain(root) }
}

fn install() -> Option<(Retained<AnyObject>, Retained<AnyObject>)> {
    let vc = root_view_controller()?;
    // SAFETY: main thread, live `UIViewController` whose view Rune installed.
    let rune: *mut AnyObject = unsafe { msg_send![&*vc, view] };
    // SAFETY: the root controller's view is live and retained by it.
    let rune = unsafe { Retained::retain(rune) }?;
    // SAFETY: main thread, live `UIView`.
    let bounds: objc2_core_foundation::CGRect = unsafe { msg_send![&*rune, bounds] };

    // SAFETY: `UIView` is a UIKit class available on every supported iOS version.
    let container_cls = AnyClass::get(c"UIView")?;
    let container_alloc: *mut AnyObject = unsafe { msg_send![container_cls, alloc] };
    let container_raw: *mut AnyObject =
        unsafe { msg_send![container_alloc, initWithFrame: bounds] };
    // SAFETY: `initWithFrame:` returns a +1 owned `UIView`.
    let container = unsafe { Retained::from_raw(container_raw) }?;
    unsafe {
        let _: () = msg_send![&*container, setAutoresizingMask: AUTORESIZE_WIDTH_HEIGHT];
        let color_cls = AnyClass::get(c"UIColor")?;
        let clear: *mut AnyObject = msg_send![color_cls, clearColor];
        let _: () = msg_send![&*container, setBackgroundColor: clear];
        let identifier = objc2_foundation::NSString::from_str(HOST_IDENTIFIER);
        let _: () = msg_send![&*container, setAccessibilityIdentifier: &*identifier];
        // Replace Rune's root view with the container, then put RuneView back inside it.
        let _: () = msg_send![&*vc, setView: &*container];
        let container_bounds: objc2_core_foundation::CGRect = msg_send![&*container, bounds];
        let frame = if container_bounds.size.width > 0.0 && container_bounds.size.height > 0.0 {
            container_bounds
        } else {
            bounds
        };
        let _: () = msg_send![&*rune, setFrame: frame];
        let _: () = msg_send![&*rune, setAutoresizingMask: AUTORESIZE_WIDTH_HEIGHT];
        let _: () = msg_send![&*container, addSubview: &*rune];
    }

    let views = Views { container, rune };
    VIEWS.with(|v| *v.borrow_mut() = Some(views.clone()));
    Some((views.container, views.rune))
}

/// The key window of the connected foreground scene, falling back to the deprecated
/// `UIApplication.keyWindow` for iOS 15/16 and very early scene connection.
fn key_window() -> Option<Retained<AnyObject>> {
    // SAFETY: all calls are standard main-thread UIKit queries.
    unsafe {
        let app_cls = AnyClass::get(c"UIApplication")?;
        let app: *mut AnyObject = msg_send![app_cls, sharedApplication];
        if app.is_null() {
            return None;
        }
        let scenes: *mut AnyObject = msg_send![app, connectedScenes];
        if !scenes.is_null() {
            let all: *mut AnyObject = msg_send![scenes, allObjects];
            if !all.is_null() {
                let count: usize = msg_send![all, count];
                let window_scene = AnyClass::get(c"UIWindowScene");
                for i in 0..count {
                    let scene: *mut AnyObject = msg_send![all, objectAtIndex: i];
                    if scene.is_null() {
                        continue;
                    }
                    let is_window_scene: Bool = match window_scene {
                        Some(cls) => msg_send![scene, isKindOfClass: cls],
                        None => Bool::NO,
                    };
                    if !is_window_scene.as_bool() {
                        continue;
                    }
                    let windows: *mut AnyObject = msg_send![scene, windows];
                    if windows.is_null() {
                        continue;
                    }
                    let n: usize = msg_send![windows, count];
                    let mut fallback = None;
                    for j in 0..n {
                        let window: *mut AnyObject = msg_send![windows, objectAtIndex: j];
                        if window.is_null() {
                            continue;
                        }
                        let key: Bool = msg_send![window, isKeyWindow];
                        if key.as_bool() {
                            return Retained::retain(window);
                        }
                        if fallback.is_none() {
                            fallback = Retained::retain(window);
                        }
                    }
                    if fallback.is_some() {
                        return fallback;
                    }
                }
            }
        }
        let key: *mut AnyObject = msg_send![app, keyWindow];
        Retained::retain(key)
    }
}

/// SPIKE (not to be committed): can a snapshot of the Metal-backed RuneView be taken?
pub fn spike_snapshot() {
    use objc2_core_foundation::CGRect;
    let Some((container, rune)) = views() else { return };
    unsafe {
        let bounds: CGRect = msg_send![&*rune, bounds];
        let snap: *mut AnyObject = msg_send![&*rune, snapshotViewAfterScreenUpdates: Bool::NO];
        let docs = std::env::var("HOME").unwrap_or_default() + "/Documents";
        let _ = std::fs::create_dir_all(&docs);
        let mut log = format!("snap null={} bounds={:?}\n", snap.is_null(), bounds);
        let write = |view: *mut AnyObject, name: &str, after: bool| -> String {
            let cls = AnyClass::get(c"UIGraphicsImageRenderer").unwrap();
            let r: *mut AnyObject = msg_send![cls, alloc];
            let r: *mut AnyObject = msg_send![r, initWithBounds: bounds];
            let block = block2::RcBlock::new(move |_ctx: *mut AnyObject| {
                let ok: Bool = msg_send![view, drawViewHierarchyInRect: bounds, afterScreenUpdates: Bool::new(after)];
                let _ = ok;
            });
            let img: *mut AnyObject = msg_send![r, imageWithActions: &*block];
            unsafe extern "C" { fn UIImagePNGRepresentation(image: *mut AnyObject) -> *mut AnyObject; }
            let data = UIImagePNGRepresentation(img);
            let path = objc2_foundation::NSString::from_str(&format!("{docs}/{name}"));
            let ok: Bool = msg_send![data, writeToFile: &*path, atomically: Bool::YES];
            format!("{name} written={}\n", ok.as_bool())
        };
        log += &write(Retained::as_ptr(&rune).cast_mut(), "spike-rune-dh.png", false);
        if !snap.is_null() {
            // Put the replica on screen (top-left quarter, bordered) so it can be captured too.
            let _: () = msg_send![snap, setFrame: bounds];
            let _: () = msg_send![&*container, addSubview: snap];
            log += &write(Retained::as_ptr(&container).cast_mut(), "spike-container-dh.png", true);
            let _: () = msg_send![snap, removeFromSuperview];
            // A replica alone, drawn from its own hierarchy.
            log += &write(snap, "spike-snap-dh.png", true);
        }
        let _ = std::fs::write(format!("{docs}/spike.txt"), log);
    }
}
