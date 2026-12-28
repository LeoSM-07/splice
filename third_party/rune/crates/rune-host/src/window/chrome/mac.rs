//! macOS titlebar behaviour: drag regions, the full-screen watch, the titlebar inset and the
//! double-click action.

#![allow(unsafe_code)]

use std::cell::{Cell, RefCell};
use std::ffi::{CStr, c_void};
use std::ptr::NonNull;
use std::rc::Rc;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use rune_objc::app_kit::{NSApplication, NSView, NSWorkspace, NSWindow, NSWindowButton, NSWindowStyleMask};
use rune_objc::foundation::{NSNotification, NSNotificationCenter, NSThread, NSUserDefaults};
use rune_objc::{
    AnyObject, BOOL, CGFloat, Class, ClassBuilder, Imp, NSRect, NSString, ObjcObject, RcBlock,
    Retained, Sel, Weak, autoreleasepool, class, from_objc_bool, lookup_class, msg_send, sel,
};
use winit::platform::macos::WindowExtMacOS;
use winit::window::Window;
use crate::platform::macos::{content_view, is_panel, is_panel_object, ns_window};

/// Timestamped, private full-screen diagnostics under `SPLICE_DEBUG` (never titles/URLs).
#[doc(hidden)]
pub(crate) fn debug_log(args: std::fmt::Arguments<'_>) {
    static ON: OnceLock<bool> = OnceLock::new();
    if !*ON.get_or_init(|| std::env::var_os("SPLICE_DEBUG").is_some()) { return; }
    let ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0u128, |d| d.as_millis());
    eprintln!("splice: fs {}.{:03} {args}", ms / 1000, ms % 1000);
}

fn window_content_layout_rect(win: &NSWindow) -> NSRect {
    // SAFETY: `win` is a live `NSWindow` on the main thread; `contentLayoutRect` returns `NSRect`.
    unsafe { msg_send![win.as_objc_ptr(), contentLayoutRect] }
}

fn view_is_hidden_or_has_hidden_ancestor(view: &NSView) -> bool {
    // SAFETY: `view` is a live `NSView` on the main thread; `isHiddenOrHasHiddenAncestor` returns `BOOL`.
    let hidden: BOOL = unsafe { msg_send![view.as_objc_ptr(), isHiddenOrHasHiddenAncestor] };
    from_objc_bool(hidden)
}


/// The content view stops AppKit from moving the window when the titlebar band is pressed;
/// only `.window_drag()` regions move it. Handled directly by `RuneView::mouseDownCanMoveWindow`
/// without dynamic Obj-C subclassing.
pub fn own_window_dragging(window: &Window) {
    let Some(win) = ns_window(window) else { return };
    let panel = is_panel_object(win.as_any_object());
    let mask = win.style_mask();
    let full_size = mask.contains(NSWindowStyleMask::FullSizeContentView);
    let borderless = !mask.contains(NSWindowStyleMask::Titled);
    let chrome = crate::app::Chrome { full_size_content: full_size, drag_regions: true, ..crate::app::Chrome::DEFAULT };
    if !super::uses_drag_regions(chrome, borderless, panel) { return; }
    window.set_mouse_down_can_move_window(false);
}

/// Whether AppKit's `NSWindowStyleMask::FullScreen` bit is set on `window`.
pub fn style_mask_full_screen(window: &Window) -> bool {
    ns_window(window).is_some_and(|w| w.style_mask().contains(NSWindowStyleMask::FullScreen))
}

/// Initial full-screen transition state for a freshly attached macOS window. Adopted panels stay
/// `Windowed`.
#[doc(hidden)] pub fn initial_full_screen_state(window: &Window) -> super::full_screen::State {
    if is_panel(window) {
        return super::full_screen::State::Windowed;
    }
    super::full_screen::State::from_os(window.fullscreen().is_some(), style_mask_full_screen(window))
}

#[derive(Default)]
#[doc(hidden)] pub struct TitlebarObservers {
    window_ptr: usize,
    container_ptr: usize,
    tokens: Vec<Retained<AnyObject>>,
}

fn remove_notification_observers(tokens: &[Retained<AnyObject>]) {
    if tokens.is_empty() || lookup_class(c"NSNotificationCenter").is_none() { return; }
    autoreleasepool(|| {
        let center = NSNotificationCenter::default_center();
        for token in tokens {
            center.remove_observer(token);
        }
    });
}

unsafe fn add_center_notification_observer(
    center: &NSNotificationCenter,
    name: &str,
    object: Option<&AnyObject>,
    handler: impl Fn() + 'static,
) -> Option<Retained<AnyObject>> {
    let block = RcBlock::new(move |_: NonNull<NSNotification>| {
        drop(std::panic::catch_unwind(std::panic::AssertUnwindSafe(&handler)));
    });
    let name = NSString::from_str(name);
    autoreleasepool(|| {
        // SAFETY: caller guarantees the center is live and `handler` catches panics before
        // unwinding across ObjC. `add_observer_for_name` copies `block` and retains the returned
        // observer token until passed to `remove_observer`.
        Some(unsafe { center.add_observer_for_name(Some(&name), object, None, &block) })
    })
}

unsafe fn add_notification_observer(
    name: &str,
    object: &AnyObject,
    handler: impl Fn() + 'static,
) -> Option<Retained<AnyObject>> {
    lookup_class(c"NSNotificationCenter")?;
    let center = NSNotificationCenter::default_center();
    unsafe { add_center_notification_observer(&center, name, Some(object), handler) }
}

#[doc(hidden)] pub struct KvoCallback {
    thread: std::thread::ThreadId,
    #[doc(hidden)] pub state: Rc<Cell<super::full_screen::State>>,
    #[doc(hidden)] pub changed: Rc<Cell<bool>>,
    on_redraw: Rc<dyn Fn()>,
}

unsafe extern "C-unwind" fn content_layout_kvo_changed(
    _: *mut AnyObject,
    _: Sel,
    _key: *mut AnyObject,
    _object: *mut AnyObject,
    _change: *mut AnyObject,
    context: *mut c_void,
) {
    if context.is_null() {
        return;
    }
    drop(std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        // SAFETY: `context` was created via `Box::into_raw` in `ContentLayoutKvo::new` and
        // stays valid until `ContentLayoutKvo::drop` removes this observer before freeing it.
        // `thread` is immutable after creation, so checking it guards access to the `!Send` `Rc`s.
        let cb = unsafe { &*(context.cast::<KvoCallback>()) };
        if std::thread::current().id() != cb.thread {
            return;
        }
        if cb.state.get() == super::full_screen::State::FullScreen {
            cb.changed.set(true);
            (cb.on_redraw)();
        }
    })));
}

fn content_layout_kvo_observer() -> Option<Retained<AnyObject>> {
    static CLASS: OnceLock<Option<&'static Class>> = OnceLock::new();
    let Some(class) = *CLASS.get_or_init(|| {
        const NAME: &CStr = c"RuneContentLayoutKvoObserver";
        lookup_class(NAME).or_else(|| {
            let mut builder = ClassBuilder::new(lookup_class(c"NSObject")?, NAME)?;
            type KvoFn = unsafe extern "C-unwind" fn(
                *mut AnyObject, Sel, *mut AnyObject, *mut AnyObject, *mut AnyObject, *mut c_void,
            );
            // SAFETY: `content_layout_kvo_changed` is a `"C-unwind"` fn matching `KvoFn` and
            // `observeValueForKeyPath:ofObject:change:context:` (`v@:@@@^v`).
            let imp = unsafe { std::mem::transmute::<KvoFn, Imp>(content_layout_kvo_changed) };
            // SAFETY: `imp` and encoding `v@:@@@^v` match the KVO observer selector.
            let added = unsafe {
                builder.add_method(
                    sel!(observeValueForKeyPath:ofObject:change:context:),
                    imp,
                    c"v@:@@@^v",
                )
            };
            added.then(|| builder.register())
        })
    }) else {
        return None;
    };
    // SAFETY: `new` on our `NSObject` subclass returns a `+1` retained instance.
    let raw: *mut AnyObject = unsafe { msg_send![class, new] };
    // SAFETY: `raw` is `+1` retained per the `new` method family.
    unsafe { Retained::from_retained(raw) }
}

#[doc(hidden)] pub struct ContentLayoutKvo<T: ObjcObject = NSWindow> {
    #[doc(hidden)] pub target: Weak<T>,
    #[doc(hidden)] pub key_path: NSString,
    #[doc(hidden)] pub observer: Retained<AnyObject>,
    #[doc(hidden)] pub context: *mut KvoCallback,
}

impl<T: ObjcObject> ContentLayoutKvo<T> {
    /// Registers a KVO observer on `target` for `key_path` that marks `changed` and invokes
    /// `on_redraw` while `state` is `State::FullScreen`.
    #[doc(hidden)] pub unsafe fn new(
        target: &Retained<T>,
        key_path: &str,
        state: Rc<Cell<super::full_screen::State>>,
        changed: Rc<Cell<bool>>,
        on_redraw: Rc<dyn Fn()>,
    ) -> Option<Self> {
        let observer = content_layout_kvo_observer()?;
        let key_path = NSString::from_str(key_path);
        let context = Box::into_raw(Box::new(KvoCallback { thread: std::thread::current().id(), state, changed, on_redraw }));
        // SAFETY: `target` is a live KVO-compliant ObjC object on the main thread; `Drop`
        // removes this observer with the matching `key_path` and `context` before freeing it.
        unsafe {
            let (): () = msg_send![
                target,
                addObserver: observer.as_ptr(),
                forKeyPath: key_path.as_objc_ptr(),
                options: 0usize,
                context: context.cast::<c_void>()
            ];
        }
        Some(Self { target: Weak::from_retained(target), key_path, observer, context })
    }
}

impl<T: ObjcObject> Drop for ContentLayoutKvo<T> {
    fn drop(&mut self) {
        if let Some(target) = self.target.load() {
            // SAFETY: removes the exact observer and context registered in `new`.
            unsafe {
                let (): () = msg_send![
                    &target,
                    removeObserver: self.observer.as_ptr(),
                    forKeyPath: self.key_path.as_objc_ptr(),
                    context: self.context.cast::<c_void>()
                ];
            }
        }
        // SAFETY: observer has been removed (or `target` was already deallocated), so no
        // further KVO callbacks can dereference `self.context`.
        unsafe { drop(Box::from_raw(self.context)); }
    }
}

/// AppKit's detached full-screen titlebar window (holding the window's standard buttons in native
/// full screen) and its titlebar container view, when currently detached from `win`.
fn detached_titlebar_parts(win: &NSWindow) -> Option<(Retained<NSWindow>, Option<Retained<NSView>>)> {
    let close = win.standard_window_button(NSWindowButton::CloseButton)?;
    let tb_win = close.window()?;
    if std::ptr::eq(tb_win.as_ptr(), win.as_ptr()) {
        return None;
    }
    let container = close.superview().and_then(|parent| {
        parent
            .superview()
            .filter(|grandparent| {
                grandparent.window().is_some_and(|w| std::ptr::eq(w.as_ptr(), tb_win.as_ptr()))
            })
            .or(Some(parent))
    });
    Some((tb_win, container))
}

fn clear_titlebar_observers(slot: &RefCell<TitlebarObservers>) {
    let old = {
        let mut guard = slot.borrow_mut();
        guard.window_ptr = 0;
        guard.container_ptr = 0;
        std::mem::take(&mut guard.tokens)
    };
    remove_notification_observers(&old);
}

fn attach_titlebar_observers(
    slot: &RefCell<TitlebarObservers>,
    tb_win: &AnyObject,
    container: Option<&AnyObject>,
    state: &Rc<Cell<super::full_screen::State>>,
    changed: &Rc<Cell<bool>>,
    on_redraw: &Rc<dyn Fn()>,
) {
    let win_ptr = tb_win as *const AnyObject as usize;
    let container_ptr = container.map_or(0, |c| c as *const AnyObject as usize);
    {
        let guard = slot.borrow();
        if guard.window_ptr == win_ptr && guard.container_ptr == container_ptr && !guard.tokens.is_empty() {
            return;
        }
    }
    clear_titlebar_observers(slot);

    let mut tokens = Vec::with_capacity(4);
    let register = |name: &str, object: &AnyObject| {
        let state = state.clone();
        let changed = changed.clone();
        let on_redraw = on_redraw.clone();
        // SAFETY: main thread; tokens are removed in `clear_titlebar_observers` and `Drop`.
        unsafe {
            add_notification_observer(name, object, move || {
                if state.get() == super::full_screen::State::FullScreen {
                    changed.set(true);
                    on_redraw();
                }
            })
        }
    };
    for name in [
        "NSWindowDidMoveNotification",
        "NSWindowDidResizeNotification",
        "NSWindowDidChangeOcclusionStateNotification",
    ] {
        if let Some(token) = register(name, tb_win) {
            tokens.push(token);
        }
    }
    if let Some(container) = container
        && let Some(token) = register("NSViewFrameDidChangeNotification", container)
    {
        tokens.push(token);
    }
    let mut guard = slot.borrow_mut();
    guard.window_ptr = win_ptr;
    guard.container_ptr = container_ptr;
    guard.tokens = tokens;
}

fn sync_titlebar_observers_for_window(
    win: &NSWindow,
    slot: &RefCell<TitlebarObservers>,
    state: &Rc<Cell<super::full_screen::State>>,
    changed: &Rc<Cell<bool>>,
    on_redraw: &Rc<dyn Fn()>,
) {
    if state.get() != super::full_screen::State::FullScreen {
        clear_titlebar_observers(slot);
        return;
    }
    let Some((tb_win, container)) = detached_titlebar_parts(win) else {
        clear_titlebar_observers(slot);
        return;
    };
    attach_titlebar_observers(
        slot,
        tb_win.as_any_object(),
        container.as_deref().map(NSView::as_any_object),
        state,
        changed,
        on_redraw,
    );
}

// AppKit on macOS 27 posts `Will*` within ~12 ms of a toggle and the terminal `Did*` / failure
// callback 0.55–1.65 s later (observed in the 100-cycle soak logs). A healthy transition is
// therefore far shorter than this generous 6 s stale limit, checked only on real events
// (paint/sync, full-screen request, wake or display change) — never a timer. Recovery adopts the
// live style mask only for Rune's software state; it never resizes, moves or forces the window.
const TRANSITION_STALE: Duration = Duration::from_secs(6);
// A toggle AppKit ignores (sheet open, minimized window, another Space) never posts `Will*`.
// Retry it after 2 s on a real event once the window has remained settled in its actual state.
const UNCONFIRMED_STALE: Duration = Duration::from_secs(2);
// A settled FSM that disagrees with the live AppKit style mask for this long missed its callbacks.
const SETTLED_MISMATCH_STALE: Duration = Duration::from_secs(1);

// AppKit posts `Will*` 5–20 ms after a toggle. A toggle still unanswered this much later is one
// it ignores, so the window presents again.
const TOGGLE_ANSWER: Duration = Duration::from_millis(100);
// Frames presented before a toggle reach the display within a few refreshes. Checked on display
// ticks, never a timer: a queue that takes longer doesn't keep the user's request waiting.
const DRAIN_LIMIT: Duration = Duration::from_millis(100);
// How long after a transition the window still takes only drawables known free, while the first
// frames after the window's return give theirs back. Then it presents as usual, whatever the
// count says, so a wrong count can't stop it.
const LANDING: Duration = Duration::from_millis(250);

/// What presenting needs to know of the transition, beside its phase (`full_screen::Hold`).
#[derive(Default)]
#[doc(hidden)] pub struct PresentHold {
    /// When a request began to wait for the frames already presented to land.
    draining: Cell<Option<Instant>>,
    /// AppKit has given the window its new size in this transition.
    resized: Cell<bool>,
    /// A frame was held back and is owed.
    owed: Cell<bool>,
    /// The phase the host last acted on.
    seen: Cell<super::full_screen::State>,
    /// When the host resumed after a transition.
    landed_at: Cell<Option<Instant>>,
}

impl PresentHold {
    #[doc(hidden)] pub fn owed_drawn(&self) { self.owed.set(false); }
}

/// Tracks a macOS window's native full-screen transition through AppKit's four public
/// notifications (`WillEnter`, `DidEnter`, `WillExit`, `DidExit`) in an explicit state
/// machine (`super::full_screen`), plus live full-screen menu bar / titlebar reveal via the
/// detached full-screen titlebar window's frame/occlusion notifications and KVO on
/// `NSWindow.contentLayoutRect`. Marks the watch changed and requests a redraw on each change
/// so `Cx::is_full_screen()`, `Cx::titlebar_inset()`, `Cx::chrome_insets()`, and
/// `Cx::full_screen_top_inset()` stay in lockstep with AppKit.
#[doc(hidden)] pub struct FullScreenWatch {
    #[doc(hidden)] pub observers: Vec<Retained<AnyObject>>,
    #[doc(hidden)] pub window: Option<Weak<NSWindow>>,
    #[doc(hidden)] pub titlebar: Rc<RefCell<TitlebarObservers>>,
    #[doc(hidden)] pub _content_layout_kvo: Option<ContentLayoutKvo<NSWindow>>,
    #[doc(hidden)] pub state: Rc<Cell<super::full_screen::State>>,
    #[doc(hidden)] pub wish: Rc<Cell<super::full_screen::Wish>>,
    #[doc(hidden)] pub changed: Rc<Cell<bool>>,
    #[doc(hidden)] pub on_redraw: Rc<dyn Fn()>,
    #[doc(hidden)] pub transition_since: Rc<Cell<Option<Instant>>>,
    #[doc(hidden)] pub dispatched_at: Rc<Cell<Option<Instant>>>,
    #[doc(hidden)] pub mismatch_since: Rc<Cell<Option<Instant>>>,
    #[doc(hidden)] pub recovery: Vec<(Retained<NSNotificationCenter>, Vec<Retained<AnyObject>>)>,
    #[doc(hidden)] pub present: PresentHold,
}

impl FullScreenWatch {
    #[doc(hidden)] pub fn new(window: &Window) -> Self {
        let initial = initial_full_screen_state(window);
        if is_panel(window) {
            return Self::detached(initial);
        }
        let (Some(win), Some(view)) = (ns_window(window), content_view(window)) else {
            return Self::detached(initial);
        };
        let weak_view = Weak::from_retained(&view);
        let weak_win = Weak::from_retained(&win);
        let on_redraw: Rc<dyn Fn()> = Rc::new(move || {
            if let Some(view) = weak_view.load() {
                view.set_needs_display(true);
            }
        });
        // SAFETY: `win` is a live `NSWindow` on the main thread; `Drop` removes all observers
        // before `Win` drops the window.
        let mut watch = unsafe { Self::observe_with(win.as_any_object(), Some(weak_win), initial, on_redraw) };
        // SAFETY: `NSWindow.contentLayoutRect` is documented as KVO-compliant; `Drop` removes
        // the observer before `Win` drops the window.
        watch._content_layout_kvo = unsafe {
            ContentLayoutKvo::new(
                &win,
                "contentLayoutRect",
                watch.state.clone(),
                watch.changed.clone(),
                watch.on_redraw.clone(),
            )
        };
        // An AppKit full-screen transition interrupted by display sleep, wake, or a screen
        // reconfiguration can lose its terminal Did/Fail callback. Real system events trigger
        // the same generous stale check as paint/request; healthy transitions are far shorter
        // than the limit and finish through their own Did/Fail callback.
        let state = watch.state.clone();
        let wish = watch.wish.clone();
        let titlebar = watch.titlebar.clone();
        let changed = watch.changed.clone();
        let on_redraw = watch.on_redraw.clone();
        let weak_window = watch.window.clone();
        let transition_since = watch.transition_since.clone();
        let dispatched_at = watch.dispatched_at.clone();
        let mismatch_since = watch.mismatch_since.clone();
        let handler: Rc<dyn Fn(&'static str)> = Rc::new(move |reason| {
            recover_if_stale(
                &state, &wish, &weak_window, &titlebar, &changed, &on_redraw,
                &transition_since, &dispatched_at, &mismatch_since, reason, Instant::now(),
            );
        });
        if lookup_class(c"NSWorkspace").is_some() {
            let center = NSWorkspace::shared_workspace().notification_center();
            let mut tokens = Vec::new();
            for name in ["NSWorkspaceDidWakeNotification", "NSWorkspaceScreensDidWakeNotification"] {
                let h = handler.clone();
                if let Some(token) = unsafe {
                    add_center_notification_observer(&center, name, None, move || h(name))
                } {
                    tokens.push(token);
                }
            }
            if !tokens.is_empty() {
                watch.recovery.push((center, tokens));
            }
        }
        {
            let center = NSNotificationCenter::default_center();
            let mut tokens = Vec::new();
            let name = "NSApplicationDidChangeScreenParametersNotification";
            let h = handler.clone();
            if let Some(token) = unsafe {
                add_center_notification_observer(&center, name, None, move || h(name))
            } {
                tokens.push(token);
            }
            if !tokens.is_empty() {
                watch.recovery.push((center, tokens));
            }
        }
        sync_titlebar_observers_for_window(
            &win,
            &watch.titlebar,
            &watch.state,
            &watch.changed,
            &watch.on_redraw,
        );
        watch
    }

    #[doc(hidden)] pub fn detached(initial: super::full_screen::State) -> Self {
        Self {
            observers: Vec::new(),
            window: None,
            titlebar: Rc::new(RefCell::new(TitlebarObservers::default())),
            _content_layout_kvo: None,
            state: Rc::new(Cell::new(initial)),
            wish: Rc::new(Cell::new(super::full_screen::Wish::from_state(initial))),
            changed: Rc::new(Cell::new(false)),
            on_redraw: Rc::new(|| {}),
            transition_since: Rc::new(Cell::new(None)),
            dispatched_at: Rc::new(Cell::new(None)),
            mismatch_since: Rc::new(Cell::new(None)),
            recovery: Vec::new(),
            present: PresentHold { seen: Cell::new(initial), ..Default::default() },
        }
    }

    /// Registers observers for AppKit's four public full-screen notifications and rune-window's
    /// two failure-callback notifications posted for `object`. Separated from `NSWindow` lookup
    /// so off-screen tests can post real `NSNotificationCenter` notifications against a plain
    /// `NSObject` without opening a window.
    #[cfg(any(test, feature = "test-hooks"))]
    #[doc(hidden)] pub unsafe fn observe_object(
        object: &AnyObject,
        initial: super::full_screen::State,
        on_redraw: impl Fn() + 'static,
    ) -> Self {
        // SAFETY: caller guarantees `object` is a live ObjC object on the main thread.
        unsafe { Self::observe_with(object, None, initial, Rc::new(on_redraw)) }
    }

    unsafe fn observe_with(
        object: &AnyObject,
        window: Option<Weak<NSWindow>>,
        initial: super::full_screen::State,
        on_redraw: Rc<dyn Fn()>,
    ) -> Self {
        use super::full_screen::{Event, State, Wish, step};

        let state = Rc::new(Cell::new(initial));
        let wish = Rc::new(Cell::new(Wish::from_state(initial)));
        let changed = Rc::new(Cell::new(false));
        let titlebar = Rc::new(RefCell::new(TitlebarObservers::default()));
        let transition_since: Rc<Cell<Option<Instant>>> = Rc::new(Cell::new(
            initial.is_transitioning().then(Instant::now),
        ));
        let dispatched_at: Rc<Cell<Option<Instant>>> = Rc::new(Cell::new(None));
        let mismatch_since: Rc<Cell<Option<Instant>>> = Rc::new(Cell::new(None));
        let notifications = [
            ("NSWindowWillEnterFullScreenNotification", Event::WillEnter),
            ("NSWindowDidEnterFullScreenNotification", Event::DidEnter),
            ("NSWindowWillExitFullScreenNotification", Event::WillExit),
            ("NSWindowDidExitFullScreenNotification", Event::DidExit),
            // Posted by rune-window's NSWindowDelegate for AppKit's failure callbacks
            // (`windowDidFailToEnterFullScreen:` / `windowDidFailToExitFullScreen:`), which have
            // no public NSNotification names.
            ("RuneWindowDidFailToEnterFullScreenNotification", Event::FailEnter),
            ("RuneWindowDidFailToExitFullScreenNotification", Event::FailExit),
        ];
        // SAFETY: main thread; each block is retained by the notification center until `Drop`
        // removes its observer token.
        let observers = notifications.into_iter().filter_map(|(name, event)| unsafe {
            let state = state.clone();
            let wish = wish.clone();
            let changed = changed.clone();
            let on_redraw = on_redraw.clone();
            let titlebar = titlebar.clone();
            let window = window.clone();
            let transition_since = transition_since.clone();
            let dispatched_at = dispatched_at.clone();
            let mismatch_since = mismatch_since.clone();
            add_notification_observer(name, object, move || {
                let mut current = state.get();
                let previous = current;
                let effects = step(&mut current, event);
                let accepted = !effects.is_empty();
                state.set(current);
                let now = Instant::now();
                let mut next_wish = wish.get();
                let previous_wish = next_wish;
                let native_control = accepted
                    && match event {
                        Event::WillEnter => previous_wish.issued() != Some(true),
                        Event::WillExit => previous_wish.issued() != Some(false),
                        _ => false,
                    };
                if native_control {
                    debug_log(format_args!(
                        "request source=native-control trigger={event:?} state {previous:?}->{current:?} previous_issued={:?}",
                        previous_wish.issued(),
                    ));
                }
                if accepted {
                    match event {
                        Event::WillEnter => next_wish.transition_started(true),
                        Event::WillExit => next_wish.transition_started(false),
                        Event::DidEnter | Event::FailExit => next_wish.settled(true),
                        Event::DidExit | Event::FailEnter => next_wish.settled(false),
                        Event::Sync { .. } => {}
                    }
                    if current.is_transitioning() {
                        transition_since.set(Some(now));
                    } else {
                        transition_since.set(None);
                    }
                    dispatched_at.set(None);
                    mismatch_since.set(None);
                }
                wish.set(next_wish);
                debug_log(format_args!(
                    "cb {event:?} accepted={accepted} state {previous:?}->{current:?} wish wanted={} issued={:?} confirmed={} actual={} dispatch={}",
                    next_wish.wanted(), next_wish.issued(), next_wish.issued_confirmed(), next_wish.actual(), next_wish.has_dispatch(),
                ));
                if let Some(win) = window.as_ref().and_then(Weak::load) {
                    if current == State::FullScreen {
                        sync_titlebar_observers_for_window(&win, &titlebar, &state, &changed, &on_redraw);
                    } else {
                        clear_titlebar_observers(&titlebar);
                    }
                } else if current != State::FullScreen {
                    clear_titlebar_observers(&titlebar);
                }
                let redraw = accepted || next_wish != previous_wish;
                if redraw {
                    changed.set(true);
                    on_redraw();
                    // The host resumes presenting on its next turn, whatever AppKit does with
                    // the display request of a window it is still ordering in.
                    crate::frame::present_time::metal::wake_main();
                }
            })
        }).collect();
        Self {
            observers, window, titlebar, _content_layout_kvo: None, state, wish, changed, on_redraw,
            transition_since, dispatched_at, mismatch_since, recovery: Vec::new(),
            present: PresentHold { seen: Cell::new(initial), ..Default::default() },
        }
    }

    /// Attaches detached-titlebar notification observers to arbitrary test objects.
    #[cfg(any(test, feature = "test-hooks"))]
    #[doc(hidden)] pub fn observe_titlebar_objects(&self, window: &AnyObject, container: Option<&AnyObject>) {
        attach_titlebar_observers(&self.titlebar, window, container, &self.state, &self.changed, &self.on_redraw);
    }

    /// Current full-screen transition phase.
    #[doc(hidden)] pub fn state(&self) -> super::full_screen::State {
        self.state.get()
    }

    /// Whether the window is entering or in full screen.
    #[cfg(any(test, feature = "test-hooks"))]
    #[doc(hidden)] pub fn is_full_screen(&self) -> bool {
        self.state.get().is_full_screen()
    }

    /// Logs live winit/AppKit flags and refreshes the settled observation only while no request
    /// is issued. Live flags never change the transition state or settle an in-flight request.
    /// Also runs the generous stale check on this real paint event.
    #[doc(hidden)] pub fn sync(&self, winit_full_screen: bool, style_mask_full_screen: bool) {
        let now = Instant::now();
        recover_if_stale(
            &self.state, &self.wish, &self.window, &self.titlebar, &self.changed, &self.on_redraw,
            &self.transition_since, &self.dispatched_at, &self.mismatch_since, "sync", now,
        );
        let current = self.state.get();
        let mut next_wish = self.wish.get();
        let previous_wish = next_wish;
        let settled_actual = (current.is_settled() && winit_full_screen == style_mask_full_screen)
            .then_some(style_mask_full_screen);
        next_wish.observe_live(settled_actual);
        self.wish.set(next_wish);
        if next_wish != previous_wish {
            debug_log(format_args!(
                "sync flags winit={winit_full_screen} style={style_mask_full_screen} state {current:?} wish wanted={} issued={:?} confirmed={} actual={} dispatch={}",
                next_wish.wanted(), next_wish.issued(), next_wish.issued_confirmed(), next_wish.actual(), next_wish.has_dispatch(),
            ));
            self.changed.set(true);
            (self.on_redraw)();
        }
        if let Some(win) = self.window.as_ref().and_then(Weak::load) {
            if current == super::full_screen::State::FullScreen {
                sync_titlebar_observers_for_window(&win, &self.titlebar, &self.state, &self.changed, &self.on_redraw);
            } else {
                clear_titlebar_observers(&self.titlebar);
            }
        } else if current != super::full_screen::State::FullScreen {
            clear_titlebar_observers(&self.titlebar);
        }
    }

    /// Records a serialized full-screen request; the host dispatches `take_dispatch` only when
    /// the window is settled or after the previous matching transition's callback settles.
    #[doc(hidden)] pub fn request(&self, request: super::full_screen::Request) {
        let now = Instant::now();
        recover_if_stale(
            &self.state, &self.wish, &self.window, &self.titlebar, &self.changed, &self.on_redraw,
            &self.transition_since, &self.dispatched_at, &self.mismatch_since, "request", now,
        );
        let previous = self.wish.get();
        let mut next = previous;
        next.request(request);
        self.wish.set(next);
        debug_log(format_args!(
            "request source=host-wish {request:?} state {:?} wish wanted={} issued={:?} confirmed={} actual={} dispatch={}",
            self.state.get(), next.wanted(), next.issued(), next.issued_confirmed(), next.actual(), next.has_dispatch(),
        ));
        if next != previous {
            self.changed.set(true);
            (self.on_redraw)();
        }
    }

    /// Takes the platform target to hand to rune-window, if the wish awaits dispatch.
    #[doc(hidden)] pub fn take_dispatch(&self) -> Option<bool> {
        let mut next = self.wish.get();
        let target = next.take_dispatch();
        self.wish.set(next);
        if let Some(target) = target {
            self.dispatched_at.set(Some(Instant::now()));
            self.mismatch_since.set(None);
            debug_log(format_args!(
                "dispatch {} source=host-dispatch state {:?} wanted={} issued={:?} confirmed={} actual={}",
                if target { "enter" } else { "exit" }, self.state.get(), next.wanted(), next.issued(), next.issued_confirmed(), next.actual(),
            ));
        }
        target
    }

    /// Whether a request must still wait for `pending` presented frames to reach the display.
    /// `ticking` is a running display link, whose ticks ask again.
    #[doc(hidden)] pub fn drains(&self, pending: u64, ticking: bool) -> bool {
        let p = &self.present;
        if !self.wish.get().has_dispatch() || pending == 0 || !ticking {
            p.draining.set(None);
            return false;
        }
        let now = Instant::now();
        let since = p.draining.get().unwrap_or(now);
        let waits = now.duration_since(since) < DRAIN_LIMIT;
        p.draining.set(waits.then_some(since));
        waits
    }

    /// How the window may present now. `ticking` is a running display link.
    #[doc(hidden)] pub fn hold(&self, ticking: bool) -> super::full_screen::Hold {
        use super::full_screen::Hold;
        let p = &self.present;
        if self.state.get().is_transitioning() {
            return if p.resized.get() { Hold::UntilFree } else { Hold::All };
        }
        let wish = self.wish.get();
        if p.draining.get().is_some() && wish.has_dispatch() {
            return Hold::All;
        }
        let unanswered = wish.issued().is_some() && !wish.has_dispatch() && !wish.issued_confirmed();
        if unanswered && self.dispatched_at.get().is_some_and(|at| at.elapsed() < TOGGLE_ANSWER) {
            return Hold::All;
        }
        if ticking && p.landed_at.get().is_some_and(|at| at.elapsed() < LANDING) {
            return Hold::UntilFree;
        }
        Hold::None
    }

    /// AppKit resized the window. Returns whether that was part of a transition.
    #[doc(hidden)] pub fn note_resized(&self) -> bool {
        let moving = self.state.get().is_transitioning();
        if moving { self.present.resized.set(true); }
        moving
    }

    #[doc(hidden)] pub fn owe_frame(&self) { self.present.owed.set(true); }
    #[doc(hidden)] pub fn owes_frame(&self) -> bool { self.present.owed.get() }

    /// Follows the phase, once per change. Returns `true` when a transition ended.
    #[doc(hidden)] pub fn take_ended(&self) -> bool {
        let state = self.state.get();
        let before = self.present.seen.replace(state);
        if before == state { return false; }
        self.present.resized.set(false);
        let ended = before.is_transitioning() && !state.is_transitioning();
        if ended {
            self.present.owed.set(false);
            self.present.landed_at.set(Some(Instant::now()));
        }
        ended
    }

    /// Current serialized full-screen wish.
    #[doc(hidden)] pub fn wish(&self) -> super::full_screen::Wish { self.wish.get() }

    /// Whether a full-screen transition or menu bar reveal notification requested a redraw since
    /// the last call.
    #[doc(hidden)] pub fn take(&self) -> bool {
        self.changed.replace(false)
    }
}

impl Drop for FullScreenWatch {
    fn drop(&mut self) {
        remove_notification_observers(&self.observers);
        for (center, tokens) in self.recovery.drain(..) {
            for token in &tokens { center.remove_observer(token); }
        }
        clear_titlebar_observers(&self.titlebar);
    }
}

#[allow(clippy::too_many_arguments)]
fn recover_if_stale(
    state: &Rc<Cell<super::full_screen::State>>,
    wish: &Rc<Cell<super::full_screen::Wish>>,
    window: &Option<Weak<NSWindow>>,
    titlebar: &Rc<RefCell<TitlebarObservers>>,
    changed: &Rc<Cell<bool>>,
    on_redraw: &Rc<dyn Fn()>,
    transition_since: &Rc<Cell<Option<Instant>>>,
    dispatched_at: &Rc<Cell<Option<Instant>>>,
    mismatch_since: &Rc<Cell<Option<Instant>>>,
    reason: &'static str,
    now: Instant,
) {
    if !NSThread::is_main_thread() { return; }
    let Some(win) = window.as_ref().and_then(Weak::load) else { return };
    let style_full = win.style_mask().contains(NSWindowStyleMask::FullScreen);
    let current = state.get();
    let mut next_wish = wish.get();
    if current.is_transitioning() {
        let Some(since) = transition_since.get() else {
            transition_since.set(Some(now));
            mismatch_since.set(None);
            return;
        };
        if now.duration_since(since) < TRANSITION_STALE {
            mismatch_since.set(None);
            return;
        }
        let next = if style_full { super::full_screen::State::FullScreen } else { super::full_screen::State::Windowed };
        state.set(next);
        let before = next_wish;
        next_wish.settle_stale(style_full);
        wish.set(next_wish);
        transition_since.set(None);
        dispatched_at.set(None);
        mismatch_since.set(None);
        if next == super::full_screen::State::FullScreen {
            sync_titlebar_observers_for_window(&win, titlebar, state, changed, on_redraw);
        } else {
            clear_titlebar_observers(titlebar);
        }
        debug_log(format_args!(
            "recover stale {reason} source=recovery state {current:?}->{next:?} actual={style_full} wish {before:?}->{next_wish:?}",
        ));
        changed.set(true);
        on_redraw();
        return;
    }

    // Settled FSM with a dispatched request whose Will callback never came (AppKit ignored it,
    // or its flag changed without any callback). Wait a short grace — Will arrives in ~10 ms —
    // then either adopt an observed live style change or cancel/resend once the window is still
    // in its settled actual state.
    if current.is_settled()
        && next_wish.issued().is_some()
        && !next_wish.issued_confirmed()
        && !next_wish.has_dispatch()
    {
        let Some(at) = dispatched_at.get() else {
            dispatched_at.set(Some(now));
            mismatch_since.set(None);
            return;
        };
        if now.duration_since(at) < UNCONFIRMED_STALE {
            mismatch_since.set(None);
            return;
        }
        let issued = next_wish.issued().unwrap_or(style_full);
        if style_full == issued && style_full != current.is_full_screen() {
            let next = if style_full { super::full_screen::State::FullScreen } else { super::full_screen::State::Windowed };
            state.set(next);
            let before = next_wish;
            next_wish.settle_stale(style_full);
            wish.set(next_wish);
            transition_since.set(None);
            dispatched_at.set(None);
            mismatch_since.set(None);
            if next == super::full_screen::State::FullScreen {
                sync_titlebar_observers_for_window(&win, titlebar, state, changed, on_redraw);
            } else {
                clear_titlebar_observers(titlebar);
            }
            debug_log(format_args!(
                "recover unconfirmed {reason} source=recovery observed_style state {current:?}->{next:?} actual={style_full} wish {before:?}->{next_wish:?}",
            ));
            changed.set(true);
            on_redraw();
            return;
        }
        if style_full == current.is_full_screen() {
            let outcome = next_wish.retry_unconfirmed();
            wish.set(next_wish);
            dispatched_at.set(None);
            mismatch_since.set(None);
            if let Some(retried) = outcome {
                debug_log(format_args!(
                    "recover ignored {reason} source=retry state {current:?} requested={issued} retried={retried} wish expected={} issued={:?} confirmed={} actual={} dispatch={}",
                    next_wish.wanted(), next_wish.issued(), next_wish.issued_confirmed(), next_wish.actual(), next_wish.has_dispatch(),
                ));
                if retried {
                    changed.set(true);
                    on_redraw();
                }
            }
            return;
        }
    }

    // Settled FSM whose live style mask disagrees for a persistent interval while no request is
    // in flight: a missed callback. Adopt the live style mask after a short debounce.
    if current.is_settled()
        && next_wish.issued().is_none()
        && !next_wish.has_dispatch()
        && style_full != current.is_full_screen()
    {
        let Some(since) = mismatch_since.get() else {
            mismatch_since.set(Some(now));
            return;
        };
        if now.duration_since(since) < SETTLED_MISMATCH_STALE { return; }
        let next = if style_full { super::full_screen::State::FullScreen } else { super::full_screen::State::Windowed };
        state.set(next);
        next_wish.observe_live(Some(style_full));
        wish.set(next_wish);
        transition_since.set(None);
        dispatched_at.set(None);
        mismatch_since.set(None);
        if next == super::full_screen::State::FullScreen {
            sync_titlebar_observers_for_window(&win, titlebar, state, changed, on_redraw);
        } else {
            clear_titlebar_observers(titlebar);
        }
        debug_log(format_args!(
            "recover mismatch {reason} source=recovery state {current:?}->{next:?} actual={style_full} wish wanted={} issued={:?} confirmed={} actual={} dispatch={}",
            next_wish.wanted(), next_wish.issued(), next_wish.issued_confirmed(), next_wish.actual(), next_wish.has_dispatch(),
        ));
        changed.set(true);
        on_redraw();
        return;
    }
    mismatch_since.set(None);
}

/// Height in window points that AppKit's revealed full-screen menu bar and titlebar currently
/// cover at the top of `window`'s content. Returns `0.0` outside settled `State::FullScreen`,
/// for adopted panels, or while the menu bar and titlebar are hidden.
#[doc(hidden)] pub fn full_screen_top_inset(window: &Window, state: super::full_screen::State) -> f32 {
    if state != super::full_screen::State::FullScreen || is_panel(window) {
        return 0.0;
    }
    let Some(win) = ns_window(window) else { return 0.0 };
    let style_mask_full_screen = win.style_mask().contains(NSWindowStyleMask::FullScreen);
    if !style_mask_full_screen {
        return 0.0;
    }
    let wf = win.frame();
    let cl = window_content_layout_rect(&win);
    let (has_detached_titlebar_window, detached_titlebar_rect) = match detached_titlebar_parts(&win) {
        None => (false, None),
        Some((tb_win, container)) => {
            let rect = if !tb_win.is_visible() || tb_win.alpha_value() <= 0.0 {
                None
            } else if let Some(container) = container {
                // SAFETY: `container` is a retained, live `NSView` from `tb_win`'s titlebar
                // hierarchy, read on the main thread; `-alphaValue` returns `CGFloat`.
                let view_alpha: CGFloat = unsafe { msg_send![container.as_objc_ptr(), alphaValue] };
                if view_is_hidden_or_has_hidden_ancestor(&container) || view_alpha <= 0.0 {
                    None
                } else {
                    let in_win = container.convert_rect_to_view(container.bounds(), None);
                    let screen = tb_win.convert_rect_to_screen(in_win);
                    Some([screen.origin.x, screen.origin.y, screen.size.width, screen.size.height])
                }
            } else {
                let f = tb_win.frame();
                Some([f.origin.x, f.origin.y, f.size.width, f.size.height])
            };
            (true, rect)
        }
    };
    let menu_bar_height = if NSThread::is_main_thread() {
        // SAFETY: `NSThread::is_main_thread()` verified we are on the AppKit main thread.
        let app = unsafe { NSApplication::shared_application() };
        app.main_menu().map_or(0.0, |menu| {
            // SAFETY: `menu` is a live `NSMenu`; `menuBarHeight` returns `CGFloat`.
            let h: CGFloat = unsafe { msg_send![menu.as_objc_ptr(), menuBarHeight] };
            h
        })
    } else {
        0.0
    };
    super::full_screen::revealed_top_inset(
        state,
        style_mask_full_screen,
        super::full_screen::TopInsetSample {
            window_frame: [wf.origin.x, wf.origin.y, wf.size.width, wf.size.height],
            content_layout_rect: [cl.origin.x, cl.origin.y, cl.size.width, cl.size.height],
            has_detached_titlebar_window,
            detached_titlebar_rect,
            menu_bar_height,
        },
    )
}

/// Whether the traffic lights sit at the window's right: a right-to-left app's titlebar
/// (`traffic_lights::place`).
pub fn traffic_lights_right(window: &Window) -> bool {
    let Some(win) = ns_window(window) else { return false };
    let Some(close) = win.standard_window_button(NSWindowButton::CloseButton) else { return false };
    let in_window = close.window().is_some_and(|w| std::ptr::eq(w.as_ptr(), win.as_ptr()));
    if !in_window { return false; }
    let r = close.convert_rect_to_view(close.bounds(), None);
    r.origin.x > win.frame().size.width * 0.5
}

/// How far in from their edge the traffic lights reach, in window points: the zoom button's
/// trailing edge from the left, or its leading edge from the right where they sit at the right
/// (`traffic_lights_right`); 0 when the buttons don't sit over the content: entering or in full
/// screen, exiting while buttons are still detached from `window`, a standard titlebar, or
/// hidden buttons.
#[doc(hidden)] pub fn titlebar_inset(window: &Window, state: super::full_screen::State) -> f32 {
    let Some(win) = ns_window(window) else { return 0.0 };
    let mask = win.style_mask();
    let Some(zoom) = win.standard_window_button(NSWindowButton::ZoomButton) else { return 0.0 };
    let button_in_window = zoom.window().is_some_and(|w| std::ptr::eq(w.as_ptr(), win.as_ptr()));
    if !super::full_screen::can_read_titlebar_inset(
        state,
        mask.contains(NSWindowStyleMask::FullScreen),
        mask.contains(NSWindowStyleMask::FullSizeContentView),
        !view_is_hidden_or_has_hidden_ancestor(&zoom),
        button_in_window,
    ) {
        return 0.0;
    }
    let r = zoom.convert_rect_to_view(zoom.bounds(), None);
    if traffic_lights_right(window) {
        return (win.frame().size.width - r.origin.x) as f32;
    }
    (r.origin.x + r.size.width) as f32
}

/// How far down, in window points, AppKit moves the window itself from presses on the content
/// view: a full-size-content titlebar the app didn't take over with drag regions. 0 in full
/// screen and for standard titled, borderless and drag-region windows.
pub fn native_titlebar_band(window: &Window) -> f32 {
    if is_panel(window) { return 0.0; }
    let Some(win) = ns_window(window) else { return 0.0 };
    let mask = win.style_mask();
    if !mask.contains(NSWindowStyleMask::Titled | NSWindowStyleMask::FullSizeContentView) || mask.contains(NSWindowStyleMask::FullScreen) {
        return 0.0;
    }
    if !window.mouse_down_can_move_window() { return 0.0; }
    let content = window_content_layout_rect(&win);
    (win.frame().size.height - content.size.height).max(0.0) as f32
}

pub fn double_click_interval() -> f64 {
    // SAFETY: `+[NSEvent doubleClickInterval]` returns `NSTimeInterval` (`f64`).
    unsafe { msg_send![class!(NSEvent), doubleClickInterval] }
}

/// Resolved macOS titlebar double-click action.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[doc(hidden)] pub enum DoubleClickAction {
    Minimize,
    Zoom,
    None,
}

/// Maps macOS's `AppleActionOnDoubleClick` default for `window`. Adopted `NSPanel`s always
/// return `None` so neither `miniaturize:` nor `zoom:` (nor winit's borderless `setStyleMask:` /
/// `setFrame:display:` fallback) can reach winit's hidden source `NSWindow`.
#[doc(hidden)] pub fn double_click_action(setting: Option<&str>, panel: bool) -> DoubleClickAction {
    if panel { return DoubleClickAction::None; }
    match setting {
        Some("Minimize") => DoubleClickAction::Minimize,
        Some("None") => DoubleClickAction::None,
        _ => DoubleClickAction::Zoom,
    }
}

/// Whether the window is zoomed (maximized). Borderless and non-resizable windows cannot zoom
/// natively on macOS and return `false` without mutating `styleMask` (unlike winit's
/// `Window::is_maximized`).
pub fn is_maximized(window: &Window) -> bool {
    let Some(win) = ns_window(window) else { return false };
    let mask = win.style_mask();
    if !mask.contains(NSWindowStyleMask::Titled | NSWindowStyleMask::Resizable) {
        return false;
    }
    win.is_zoomed()
}

/// Whether a deferred `-[NSWindow zoom:]` / `performZoom:` callback may still run on the next
/// main-runloop turn (guards windows that hid, minimized, or entered full screen in between).
#[doc(hidden)] pub const fn should_run_deferred_zoom(visible: bool, miniaturized: bool, full_screen: bool) -> bool {
    visible && !miniaturized && !full_screen
}

/// Defers `-[NSWindow zoom:]` / `performZoom:` to the next main-runloop turn via `run_later` so
/// winit's active event handler returns before AppKit's `setFrame:display:animate:YES` loop runs
/// and every intermediate `WindowEvent::Resized` dispatches immediately into `Host::on_resized`.
fn defer_ns_window_zoom(win: &Retained<NSWindow>, perform: bool) {
    let weak = Weak::from_retained(win);
    crate::platform::macos::run_later("window zoom", move || {
        let Some(win) = weak.load() else { return };
        let full_screen = win.style_mask().contains(NSWindowStyleMask::FullScreen);
        if !should_run_deferred_zoom(win.is_visible(), win.is_miniaturized(), full_screen) { return; }
        if perform {
            // SAFETY: `win` is a live `NSWindow` on the main run loop; `performZoom:` accepts `nil`.
            unsafe { let (): () = msg_send![win.as_objc_ptr(), performZoom: std::ptr::null::<AnyObject>()]; }
        } else {
            win.zoom(None);
        }
    });
}

fn defer_zoom_if_resizable(window: &Window) -> bool {
    let Some(win) = ns_window(window) else { return false };
    let mask = win.style_mask();
    if !mask.contains(NSWindowStyleMask::Resizable) { return false; }
    if !mask.contains(NSWindowStyleMask::FullScreen) && window.fullscreen().is_none() {
        defer_ns_window_zoom(&win, false);
    }
    true
}

/// System Settings › Desktop & Dock › "Double-click a window's title bar to".
pub fn titlebar_double_click(window: &Window) {
    let action = NSUserDefaults::standard_user_defaults()
        .string_for_key(&NSString::from_str("AppleActionOnDoubleClick"));
    match double_click_action(action.map(|s| s.to_string_utf8()).as_deref(), is_panel(window)) {
        DoubleClickAction::Minimize => window.set_minimized(true),
        DoubleClickAction::Zoom if !defer_zoom_if_resizable(window) => window.set_maximized(!window.is_maximized()),
        DoubleClickAction::Zoom | DoubleClickAction::None => {}
    }
}

/// Toggles maximized / zoomed state on macOS, deferring `-[NSWindow zoom:]` out of winit's active
/// event handler for resizable windows so intermediate animation frames render synchronously.
pub fn toggle_maximized(window: &Window) {
    if is_panel(window) { return; }
    let maximized = is_maximized(window);
    if !(maximized || window.enabled_buttons().contains(winit::window::WindowButtons::MAXIMIZE)) { return; }
    if !defer_zoom_if_resizable(window) { window.set_maximized(!maximized); }
}

/// Triggers standard macOS window zoom (`-[NSWindow performZoom:]`), falling back to
/// `-[NSWindow zoom:]` when standard traffic lights are hidden so custom chrome zooms without
/// AppKit beeping. Defers the AppKit zoom call to the next main-runloop turn so intermediate
/// animation steps dispatch immediately outside winit's active event handler. Returns `false` for
/// adopted panels, borderless or non-resizable windows, full-screen windows, windows with a
/// disabled zoom button, or off the main thread.
pub fn zoom(window: &Window) -> bool {
    if !NSThread::is_main_thread() { return false; }
    if is_panel(window) {
        return false;
    }
    let Some(win) = ns_window(window) else { return false };
    let mask = win.style_mask();
    let zoom_button = win.standard_window_button(NSWindowButton::ZoomButton);
    let zoom_button_visible = zoom_button
        .as_deref()
        .is_some_and(|b| !view_is_hidden_or_has_hidden_ancestor(b));
    let zoom_button_enabled = zoom_button.as_deref().is_none_or(|b| {
        // SAFETY: `b` is a live `NSButton` on the main thread; `isEnabled` returns `BOOL`.
        let enabled: BOOL = unsafe { msg_send![b.as_objc_ptr(), isEnabled] };
        from_objc_bool(enabled)
    });
    match crate::window::handle::macos_zoom_action(
        false,
        mask.contains(NSWindowStyleMask::Titled),
        mask.contains(NSWindowStyleMask::Resizable),
        mask.contains(NSWindowStyleMask::FullScreen) || window.fullscreen().is_some(),
        zoom_button_visible,
        zoom_button_enabled,
    ) {
        crate::window::handle::MacZoomAction::PerformZoom => {
            defer_ns_window_zoom(&win, true);
            true
        }
        crate::window::handle::MacZoomAction::Zoom => {
            defer_ns_window_zoom(&win, false);
            true
        }
        crate::window::handle::MacZoomAction::Ignore => false,
    }
}
