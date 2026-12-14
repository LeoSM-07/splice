//! The native iOS tab bar: a standalone `UITabBar` (not a `UITabBarController`).
//!
//! A standalone bar is the right seam for Splice: UIKit still owns the Liquid Glass material,
//! the floating capsule, the selection cap and its animation, hit testing, SF Symbols, Dynamic
//! Type and accessibility, while Rune keeps owning the single `CAMetalLayer` view and all
//! navigation. A `UITabBarController` would want to own the view controllers (and therefore the
//! Rune view), so the tab bar is hosted by [`super::host`] as a sibling of `RuneView` instead.
//!
//! What we do not get, and why:
//! - **Minimise-on-scroll** is a `UITabBarController` feature that observes a `UIScrollView` in
//!   the selected controller's hierarchy. Rune paints and scrolls its own content, so there is no
//!   scroll view UIKit can see and no public API on a standalone tab bar to drive the compact
//!   state. The bar stays expanded.
//! - **The iOS 26 search-tab role** (`UITab.role = .search`) only exists on `UITabBarController`.
//!   Search stays a normal tab with the magnifying glass symbol.
//!
//! Selection is two-way: taps arrive in `tabBar:didSelectItem:` and are pushed through the Rune
//! app handle, while every frame calls [`sync`] so a tab change made in Rust (a profile switch
//! resets to Home, debug launch positions, sign-out) is reflected by the bar.

#![allow(unsafe_code)]

use std::cell::{Cell, RefCell};
use std::ptr;
use std::sync::OnceLock;
use std::time::Duration;

use objc2::encode::{Encode, Encoding};
use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject, AnyProtocol, Bool, ClassBuilder, Sel};
use objc2::{msg_send, sel};
use objc2_core_foundation::{CGFloat, CGRect, CGSize};
use objc2_foundation::NSString;

use crate::{AppHandle, State};

use super::Tab;

/// Standard tab bar content height before the safe area is added. The real height comes from
/// `-[UITabBar sizeThatFits:]`; this is only the first-pass guess and the lower sanity bound.
const TAB_BAR_BASE_HEIGHT: f64 = 49.0;

const BAR_IDENTIFIER: &str = "splice.ios.tabbar";

/// The tabs in bar order. The enum's `index`/`from_index` use the same order.
const TABS: [(Tab, &str, &str, &str); 5] = [
    (Tab::Home, "Home", "house", "house.fill"),
    (Tab::Movies, "Movies", "film", "film.fill"),
    (Tab::Shows, "Shows", "tv", "tv.fill"),
    (Tab::Search, "Search", "magnifyingglass", "magnifyingglass"),
    (
        Tab::Profile,
        "Profile",
        "person.crop.circle",
        "person.crop.circle.fill",
    ),
];

struct Bar {
    bar: Retained<AnyObject>,
    container: Retained<AnyObject>,
    // `UITabBar.delegate` is weak; this strong reference is what keeps the delegate alive.
    _delegate: Retained<AnyObject>,
    height_constraint: Retained<AnyObject>,
    height: f32,
    width: f32,
    safe_bottom: f64,
    selected: Option<usize>,
    visible: Option<bool>,
}

thread_local! {
    static BAR: RefCell<Option<Bar>> = const { RefCell::new(None) };
    static APP: RefCell<Option<AppHandle<State>>> = const { RefCell::new(None) };
    static INSTALL_PENDING: Cell<bool> = const { Cell::new(false) };
}

/// Stores the app handle before `App::run`; the UIKit delegate uses it to drive tab changes.
pub fn set_app_handle(handle: AppHandle<State>) {
    APP.with(|a| *a.borrow_mut() = Some(handle));
}

/// The measured total height of the bar, including the home-indicator safe area. `0` until the
/// bar is installed. On a 390 pt phone with a home indicator this is the tab bar frame height
/// (49 + 34 = 83 on iOS 26).
pub fn height() -> f32 {
    BAR.with(|b| b.borrow().as_ref().map_or(0.0, |bar| bar.height))
}

/// Keeps the native bar in step with Rune state: the selected item and whether the bar is on
/// screen. Cheap after the first call (it only sends UIKit messages when something changed).
pub fn sync(tab: Tab, visible: bool) {
    if BAR.with(|b| b.borrow().is_none()) {
        install_soon();
        return;
    }
    BAR.with(|cell| {
        let mut cell = cell.borrow_mut();
        let Some(bar) = cell.as_mut() else { return };
        let index = tab.index();
        if bar.selected != Some(index) {
            // SAFETY: main thread, live `UITabBar` and its `items` array. Setting `selectedItem`
            // programmatically does not call the delegate, so this never loops back into Rune.
            unsafe {
                let items: *mut AnyObject = msg_send![&*bar.bar, items];
                if !items.is_null() {
                    let item: *mut AnyObject = msg_send![items, objectAtIndex: index];
                    if !item.is_null() {
                        let _: () = msg_send![&*bar.bar, setSelectedItem: item];
                        bar.selected = Some(index);
                    }
                }
            }
        }
        if bar.visible != Some(visible) {
            // SAFETY: main thread, live `UITabBar`.
            unsafe {
                let _: () = msg_send![&*bar.bar, setHidden: Bool::new(!visible)];
            }
            bar.visible = Some(visible);
        }
        refresh_geometry(bar);
    });
}

/// Schedules the one-time UIKit install on the next main-queue turn, outside Rune's frame.
///
/// Reparenting `RuneView` makes UIKit run `didMoveToWindow` / layout callbacks that re-enter
/// Rune's event machine, so it must not happen while Rune is inside a draw. `sync` and `on_ready`
/// both call this; the flag makes it idempotent, and a failed attempt is retried by the next
/// frame.
pub fn install_soon() {
    if BAR.with(|b| b.borrow().is_some()) || INSTALL_PENDING.with(Cell::get) {
        return;
    }
    INSTALL_PENDING.with(|p| p.set(true));
    rune_core::main_queue::on_main_after(Duration::ZERO, || {
        INSTALL_PENDING.with(|p| p.set(false));
        install_now();
    });
}

fn install_now() {
    if BAR.with(|b| b.borrow().is_some()) {
        return;
    }
    let Some(bar) = install() else { return };
    BAR.with(|b| *b.borrow_mut() = Some(bar));
    // The bar changed the page's bottom inset and its selected item; ask for one Rune frame.
    let handle = APP.with(|app| app.borrow().clone());
    if let Some(handle) = handle {
        handle.update(|_, _| {});
    }
}

fn install() -> Option<Bar> {
    let (container, _rune) = super::host::views()?;
    let delegate = delegate()?;
    let bar = new_bar()?;

    // SAFETY: main thread; the container is the root view controller's live view.
    unsafe {
        let _: () = msg_send![&*container, addSubview: &*bar];
        let _: () = msg_send![&*bar, setTranslatesAutoresizingMaskIntoConstraints: Bool::NO];
        let _: () = msg_send![&*bar, setDelegate: &*delegate];
        let identifier = NSString::from_str(BAR_IDENTIFIER);
        let _: () = msg_send![&*bar, setAccessibilityIdentifier: &*identifier];
        let _: () = msg_send![&*bar, setHidden: Bool::YES];
    }

    let container_bounds: CGRect = unsafe { msg_send![&*container, bounds] };
    let insets: UIEdgeInsets = unsafe { msg_send![&*container, safeAreaInsets] };
    let height = (TAB_BAR_BASE_HEIGHT + insets.bottom).max(TAB_BAR_BASE_HEIGHT);

    let height_constraint = {
        // SAFETY: main thread, live constraints/anchors for views already in the same hierarchy.
        unsafe {
            let leading: *mut AnyObject = msg_send![&*bar, leadingAnchor];
            let container_leading: *mut AnyObject = msg_send![&*container, leadingAnchor];
            let c1: *mut AnyObject = msg_send![leading, constraintEqualToAnchor: container_leading];
            let trailing: *mut AnyObject = msg_send![&*bar, trailingAnchor];
            let container_trailing: *mut AnyObject = msg_send![&*container, trailingAnchor];
            let c2: *mut AnyObject =
                msg_send![trailing, constraintEqualToAnchor: container_trailing];
            let bottom: *mut AnyObject = msg_send![&*bar, bottomAnchor];
            let container_bottom: *mut AnyObject = msg_send![&*container, bottomAnchor];
            let c3: *mut AnyObject = msg_send![bottom, constraintEqualToAnchor: container_bottom];
            let bar_height: *mut AnyObject = msg_send![&*bar, heightAnchor];
            let c4: *mut AnyObject = msg_send![bar_height, constraintEqualToConstant: height];
            let array_cls = AnyClass::get(c"NSMutableArray")?;
            let constraints: *mut AnyObject = msg_send![array_cls, array];
            let constraints = Retained::retain(constraints)?;
            for c in [c1, c2, c3, c4] {
                let _: () = msg_send![&*constraints, addObject: c];
            }
            let _: () = msg_send![
                AnyClass::get(c"NSLayoutConstraint")?,
                activateConstraints: &*constraints
            ];
            // SAFETY: `activateConstraints:` retains `c4`; keep our own +1 for later updates.
            Retained::retain(c4)?
        }
    };

    // Let Auto Layout give the bar its real safe area and width, then take UIKit's height for the
    // first frame. This is 83 pt on a 390 pt iPhone with a home indicator on iOS 26.
    unsafe {
        let _: () = msg_send![&*container, layoutIfNeeded];
    }
    let fit: CGSize = unsafe {
        msg_send![&*bar, sizeThatFits: CGSize { width: container_bounds.size.width, height: 0.0 }]
    };
    let mut bar = Bar {
        bar,
        container,
        _delegate: delegate,
        height_constraint,
        height: height as f32,
        width: container_bounds.size.width as f32,
        safe_bottom: insets.bottom,
        selected: None,
        visible: None,
    };
    if fit.height >= TAB_BAR_BASE_HEIGHT {
        bar.height = fit.height as f32;
        unsafe {
            let _: () = msg_send![&*bar.height_constraint, setConstant: fit.height];
        }
    }
    Some(bar)
}

fn refresh_geometry(bar: &mut Bar) {
    let bounds: CGRect = unsafe { msg_send![&*bar.container, bounds] };
    let insets: UIEdgeInsets = unsafe { msg_send![&*bar.container, safeAreaInsets] };
    let width = bounds.size.width as f32;
    let size_changed = (width - bar.width).abs() >= 0.5;
    let inset_changed = (insets.bottom - bar.safe_bottom).abs() >= 0.5;
    if !size_changed && !inset_changed {
        return;
    }
    bar.width = width;
    bar.safe_bottom = insets.bottom;
    let fit: CGSize = unsafe {
        msg_send![&*bar.bar, sizeThatFits: CGSize { width: bounds.size.width, height: 0.0 }]
    };
    if fit.height >= TAB_BAR_BASE_HEIGHT && (fit.height as f32 - bar.height).abs() > 0.5 {
        bar.height = fit.height as f32;
        unsafe {
            let _: () = msg_send![&*bar.height_constraint, setConstant: fit.height];
        }
    }
}

fn new_bar() -> Option<Retained<AnyObject>> {
    let bar_cls = AnyClass::get(c"UITabBar")?;
    // SAFETY: alloc/init returns a +1 owned `UITabBar` on the main thread.
    let bar = unsafe {
        let alloc: *mut AnyObject = msg_send![bar_cls, alloc];
        Retained::from_raw(msg_send![alloc, init])?
    };
    let items_cls = AnyClass::get(c"NSMutableArray")?;
    let items: *mut AnyObject = unsafe { msg_send![items_cls, array] };
    // SAFETY: retain the autoreleased mutable array for the duration of setup.
    let items = unsafe { Retained::retain(items) }?;
    for (i, (_, title, symbol, selected_symbol)) in TABS.iter().enumerate() {
        let item = new_item(title, symbol, selected_symbol, i)?;
        // SAFETY: main thread; live mutable array and item.
        unsafe {
            let _: () = msg_send![&*items, addObject: &*item];
        }
    }
    let first: *mut AnyObject = unsafe { msg_send![&*items, objectAtIndex: 0usize] };
    // SAFETY: main thread, live `UITabBar` and array; the bar copies its items.
    unsafe {
        let _: () = msg_send![&*bar, setItems: &*items];
        let _: () = msg_send![&*bar, setSelectedItem: first];
    }
    Some(bar)
}

fn new_item(
    title: &str,
    symbol: &str,
    selected_symbol: &str,
    index: usize,
) -> Option<Retained<AnyObject>> {
    let item_cls = AnyClass::get(c"UITabBarItem")?;
    let title = NSString::from_str(title);
    let image = system_image(symbol);
    let selected_image = system_image(selected_symbol);
    // SAFETY: main thread; `image` may be nil, which UIKit accepts as a title-only item.
    unsafe {
        let alloc: *mut AnyObject = msg_send![item_cls, alloc];
        let item = Retained::from_raw(msg_send![
            alloc,
            initWithTitle: &*title,
            image: image,
            selectedImage: selected_image
        ])?;
        let _: () = msg_send![&*item, setTag: index as isize];
        Some(item)
    }
}

fn system_image(name: &str) -> *mut AnyObject {
    let Some(cls) = AnyClass::get(c"UIImage") else {
        return ptr::null_mut();
    };
    let name = NSString::from_str(name);
    // SAFETY: main thread; returns a nil image when the symbol is unknown.
    unsafe { msg_send![cls, systemImageNamed: &*name] }
}

fn delegate() -> Option<Retained<AnyObject>> {
    static CLASS: OnceLock<&'static AnyClass> = OnceLock::new();
    let cls = *CLASS.get_or_init(|| {
        if let Some(existing) = AnyClass::get(c"SpliceIosTabBarDelegate") {
            return existing;
        }
        let superclass = AnyClass::get(c"NSObject").expect("NSObject is always present");
        let mut builder = ClassBuilder::new(c"SpliceIosTabBarDelegate", superclass)
            .expect("register SpliceIosTabBarDelegate");
        if let Some(protocol) = AnyProtocol::get(c"UITabBarDelegate") {
            builder.add_protocol(protocol);
        }
        // SAFETY: selector signature matches `-[UITabBarDelegate tabBar:didSelectItem:]`.
        unsafe {
            builder.add_method(
                sel!(tabBar:didSelectItem:),
                did_select_item
                    as extern "C" fn(*mut AnyObject, Sel, *mut AnyObject, *mut AnyObject),
            );
        }
        builder.register()
    });
    // SAFETY: alloc/init returns a +1 owned delegate object on the main thread.
    unsafe {
        let alloc: *mut AnyObject = msg_send![cls, alloc];
        Retained::from_raw(msg_send![alloc, init])
    }
}

extern "C" fn did_select_item(
    _this: *mut AnyObject,
    _cmd: Sel,
    _tab_bar: *mut AnyObject,
    item: *mut AnyObject,
) {
    if item.is_null() {
        return;
    }
    // SAFETY: UIKit delivers a live `UITabBarItem` on the main thread.
    let tag: isize = unsafe { msg_send![item, tag] };
    if tag < 0 {
        return;
    }
    let Some(tab) = Tab::from_index(tag as usize) else {
        return;
    };
    // UIKit already changed the visual selection; remember it so `sync` does not set it again.
    BAR.with(|cell| {
        if let Some(bar) = cell.borrow_mut().as_mut() {
            bar.selected = Some(tab.index());
        }
    });
    let handle = APP.with(|app| app.borrow().clone());
    if let Some(handle) = handle {
        handle.update(move |s, tx| {
            super::select_tab(s, tab, tx);
            tx.animated();
        });
    }
}

/// `UIEdgeInsets` from UIKit (`CGFloat` on 64-bit, which is every supported iOS device).
#[repr(C)]
#[derive(Clone, Copy, Default)]
#[allow(dead_code)]
struct UIEdgeInsets {
    top: CGFloat,
    left: CGFloat,
    bottom: CGFloat,
    right: CGFloat,
}

// SAFETY: matches UIKit's `UIEdgeInsets` struct encoding (`{UIEdgeInsets=dddd}` on 64-bit,
// `{UIEdgeInsets=ffff}` on 32-bit, the same layout Rune uses for `safeAreaInsets`).
unsafe impl Encode for UIEdgeInsets {
    const ENCODING: Encoding = Encoding::Struct(
        "UIEdgeInsets",
        &[
            CGFloat::ENCODING,
            CGFloat::ENCODING,
            CGFloat::ENCODING,
            CGFloat::ENCODING,
        ],
    );
}
