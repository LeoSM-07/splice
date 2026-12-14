//! The iOS video player: AVFoundation's `AVPlayer` in a full-screen `AVPlayerViewController`.
//!
//! The system controller brings the platform's own transport controls (Liquid Glass on iOS 26+),
//! Picture in Picture, AirPlay, audio/subtitle menus for what the stream carries, Now Playing and
//! remote commands. Splice keeps the Jellyfin side (`playback_ios.rs`): `PlaybackInfo`, resume,
//! the Playing/Progress/Stopped reports and the next episode.
//!
//! This module is only the UIKit/AVKit bridge. Everything here runs on the main thread, which is
//! Rune's UI thread on iOS (`Handle::update` closures and the GCD timer below both land there),
//! so the one player lives in a thread-local rather than in `State`. Calls follow Rune's own iOS
//! code (`platform/ios/files.rs`, `photos.rs`): `objc2` `msg_send!` against runtime-looked-up
//! classes, and `define_class!` for the delegate, with no generated framework bindings.
//!
//! Rune has no public hook for presenting a `UIViewController` over its view, so
//! [`top_controller`] finds the key window's top-most controller itself. That (and a
//! `Tx::present_view_controller`-style API) is the piece that would belong upstream in Rune.

use block2::{Block, RcBlock};
use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject, Bool, NSObject};
use objc2::{define_class, msg_send, sel, DefinedClass, Encode, Encoding, MainThreadMarker, MainThreadOnly, RefEncode};
use objc2_foundation::{NSString, NSURL};
use std::cell::{Cell, RefCell};
use std::ffi::{c_void, CStr};
use std::ptr;

// ── Frameworks and C symbols ───────────────────────────────────────────────────────────────

#[link(name = "AVKit", kind = "framework")]
unsafe extern "C" {}

#[link(name = "AVFoundation", kind = "framework")]
unsafe extern "C" {
    static AVPlayerItemDidPlayToEndTimeNotification: &'static NSString;
    static AVPlayerItemFailedToPlayToEndTimeNotification: &'static NSString;
    static AVMetadataCommonIdentifierTitle: &'static NSString;
    static AVMetadataIdentifieriTunesMetadataTrackSubTitle: &'static NSString;
    static AVMetadataCommonIdentifierArtwork: &'static NSString;
    static AVMediaCharacteristicAudible: &'static NSString;
    static AVMediaCharacteristicLegible: &'static NSString;
}

#[link(name = "AVFAudio", kind = "framework")]
unsafe extern "C" {
    static AVAudioSessionCategoryPlayback: &'static NSString;
    static AVAudioSessionModeMoviePlayback: &'static NSString;
}

#[link(name = "CoreMedia", kind = "framework")]
unsafe extern "C" {
    fn CMTimeMakeWithSeconds(seconds: f64, preferred_timescale: i32) -> CMTime;
    fn CMTimeGetSeconds(time: CMTime) -> f64;
    static kCMTimeZero: CMTime;
}

// libdispatch is part of libSystem.
unsafe extern "C" {
    static _dispatch_main_q: c_void;
    fn dispatch_time(when: u64, delta: i64) -> u64;
    fn dispatch_async_f(queue: *const c_void, context: *mut c_void, work: extern "C" fn(*mut c_void));
    fn dispatch_after_f(when: u64, queue: *const c_void, context: *mut c_void, work: extern "C" fn(*mut c_void));
}

/// CoreMedia's `CMTime` (`{?=qiIq}`).
#[repr(C)]
#[derive(Clone, Copy, Debug)]
struct CMTime {
    value: i64,
    timescale: i32,
    flags: u32,
    epoch: i64,
}

// SAFETY: the layout and encoding match `CMTime` in CoreMedia/CMTime.h.
unsafe impl Encode for CMTime {
    const ENCODING: Encoding = Encoding::Struct("?", &[i64::ENCODING, i32::ENCODING, u32::ENCODING, i64::ENCODING]);
}
// SAFETY: as above.
unsafe impl RefEncode for CMTime {
    const ENCODING_REF: Encoding = Encoding::Pointer(&Self::ENCODING);
}

fn seconds(t: CMTime) -> f64 {
    // SAFETY: a pure CoreMedia function on a value type.
    let s = unsafe { CMTimeGetSeconds(t) };
    if s.is_finite() { s } else { 0.0 }
}

fn class(name: &CStr) -> Option<&'static AnyClass> { AnyClass::get(name) }

// ── The delegate: Picture in Picture and the item's end ───────────────────────────────────

#[derive(Default)]
struct DelegateIvars {
    /// Picture in Picture is up: the controller is off screen, but playback goes on.
    pip: Cell<bool>,
    /// The item played to its end (`AVPlayerItemDidPlayToEndTimeNotification`).
    ended: Cell<bool>,
    /// The item stopped short (`AVPlayerItemFailedToPlayToEndTimeNotification`).
    failed: RefCell<Option<String>>,
}

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "SplicePlayerDelegate"]
    #[ivars = DelegateIvars]
    struct Delegate;

    impl Delegate {
        #[unsafe(method(playerViewControllerWillStartPictureInPicture:))]
        fn will_start_pip(&self, _vc: *mut AnyObject) { self.ivars().pip.set(true); }

        #[unsafe(method(playerViewControllerDidStopPictureInPicture:))]
        fn did_stop_pip(&self, _vc: *mut AnyObject) { self.ivars().pip.set(false); }

        #[unsafe(method(playerViewController:failedToStartPictureInPictureWithError:))]
        fn failed_pip(&self, _vc: *mut AnyObject, _error: *mut AnyObject) { self.ivars().pip.set(false); }

        /// PiP's "back to app" button: present the controller again, then let AVKit animate
        /// the video back into it.
        #[unsafe(method(playerViewController:restoreUserInterfaceForPictureInPictureStopWithCompletionHandler:))]
        fn restore_from_pip(&self, vc: *mut AnyObject, done: &Block<dyn Fn(Bool)>) {
            let done = done.copy();
            let finish = done.clone();
            // SAFETY: AVKit hands us its live controller on the main thread.
            let presented = unsafe { !vc.is_null() && present(&*vc, Some(RcBlock::new(move || finish.call((Bool::YES,))))) };
            // Nothing to present over: let AVKit end PiP without restoring.
            if !presented { done.call((Bool::NO,)); }
        }

        #[unsafe(method(itemDidPlayToEnd:))]
        fn item_ended(&self, _note: *mut AnyObject) { self.ivars().ended.set(true); }

        #[unsafe(method(itemFailedToPlayToEnd:))]
        fn item_failed(&self, note: *mut AnyObject) {
            // SAFETY: an `NSNotification` whose userInfo carries the `NSError`, on the main thread.
            let msg = unsafe { notification_error(note) };
            *self.ivars().failed.borrow_mut() = Some(msg.unwrap_or_else(|| "Playback stopped.".into()));
        }
    }
);

impl Delegate {
    fn new(mtm: MainThreadMarker) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(DelegateIvars::default());
        // SAFETY: `NSObject`'s `init` on a freshly allocated instance, on the main thread.
        unsafe { msg_send![super(this), init] }
    }
}

/// `AVPlayerItemFailedToPlayToEndTimeErrorKey`'s error, described.
unsafe fn notification_error(note: *mut AnyObject) -> Option<String> {
    if note.is_null() { return None; }
    // SAFETY: the caller passes a live `NSNotification`.
    unsafe {
        let info: *mut AnyObject = msg_send![note, userInfo];
        if info.is_null() { return None; }
        let key = NSString::from_str("AVPlayerItemFailedToPlayToEndTimeErrorKey");
        let err: *mut AnyObject = msg_send![info, objectForKey: &*key];
        describe_error(err)
    }
}

/// An `NSError`'s `localizedDescription`.
unsafe fn describe_error(err: *mut AnyObject) -> Option<String> {
    if err.is_null() { return None; }
    // SAFETY: the caller passes a live `NSError`.
    let desc: *mut NSString = unsafe { msg_send![err, localizedDescription] };
    // SAFETY: a live `NSString` (or nil).
    (!desc.is_null()).then(|| unsafe { (*desc).to_string() })
}

// ── Presenting over Rune's view ────────────────────────────────────────────────────────────

/// The key window's top-most view controller: Rune's host controller, or whatever it has
/// presented (a sheet), skipping one that is on its way out.
unsafe fn top_controller() -> Option<*mut AnyObject> {
    let app_cls = class(c"UIApplication")?;
    let scene_cls = class(c"UIWindowScene")?;
    // SAFETY: UIKit queries on the main thread; every pointer is checked before use.
    unsafe {
        let app: *mut AnyObject = msg_send![app_cls, sharedApplication];
        if app.is_null() { return None; }
        let scenes: *mut AnyObject = msg_send![app, connectedScenes];
        let scenes: *mut AnyObject = msg_send![scenes, allObjects];
        let n: usize = msg_send![scenes, count];
        let mut fallback: *mut AnyObject = ptr::null_mut();
        let mut window: *mut AnyObject = ptr::null_mut();
        'scenes: for i in 0..n {
            let scene: *mut AnyObject = msg_send![scenes, objectAtIndex: i];
            let is_window_scene: Bool = msg_send![scene, isKindOfClass: scene_cls];
            if !is_window_scene.as_bool() { continue; }
            let windows: *mut AnyObject = msg_send![scene, windows];
            let m: usize = msg_send![windows, count];
            for j in 0..m {
                let w: *mut AnyObject = msg_send![windows, objectAtIndex: j];
                let key: Bool = msg_send![w, isKeyWindow];
                if key.as_bool() { window = w; break 'scenes; }
                if fallback.is_null() { fallback = w; }
            }
        }
        if window.is_null() { window = fallback; }
        if window.is_null() { return None; }
        let mut vc: *mut AnyObject = msg_send![window, rootViewController];
        if vc.is_null() { return None; }
        loop {
            let next: *mut AnyObject = msg_send![vc, presentedViewController];
            if next.is_null() { break; }
            let leaving: Bool = msg_send![next, isBeingDismissed];
            if leaving.as_bool() { break; }
            vc = next;
        }
        Some(vc)
    }
}

/// Presents `vc` full screen over the top-most controller. False when there is nothing to
/// present over.
unsafe fn present(vc: &AnyObject, completion: Option<RcBlock<dyn Fn()>>) -> bool {
    // SAFETY: main-thread UIKit calls on live objects.
    unsafe {
        let Some(top) = top_controller() else { return false };
        if ptr::eq(top, vc) {
            if let Some(c) = completion { c.call(()); }
            return true;
        }
        let done: *const Block<dyn Fn()> = completion.as_deref().map_or(ptr::null(), |b| b as *const _);
        let _: () = msg_send![top, presentViewController: vc, animated: Bool::YES, completion: done];
        true
    }
}

// ── Audio session ──────────────────────────────────────────────────────────────────────────

/// `AVAudioSessionCategoryPlayback` / movie mode: sound with the silent switch on, background
/// audio and Picture in Picture. Activated for a playback, deactivated after it so other apps'
/// audio resumes.
fn audio_session(active: bool) {
    let Some(cls) = class(c"AVAudioSession") else { return };
    // SAFETY: documented AVAudioSession calls; the error out-pointer is a local.
    unsafe {
        let session: *mut AnyObject = msg_send![cls, sharedInstance];
        if session.is_null() { return; }
        let mut err: *mut AnyObject = ptr::null_mut();
        if active {
            let ok: Bool = msg_send![session, setCategory: AVAudioSessionCategoryPlayback,
                mode: AVAudioSessionModeMoviePlayback, options: 0usize, error: &mut err];
            if !ok.as_bool() { eprintln!("splice: audio session category: {:?}", describe_error(err)); }
            let ok: Bool = msg_send![session, setActive: Bool::YES, error: &mut err];
            if !ok.as_bool() { eprintln!("splice: audio session activate: {:?}", describe_error(err)); }
        } else {
            // AVAudioSessionSetActiveOptionNotifyOthersOnDeactivation
            let ok: Bool = msg_send![session, setActive: Bool::NO, withOptions: 1usize, error: &mut err];
            if !ok.as_bool() { eprintln!("splice: audio session deactivate: {:?}", describe_error(err)); }
        }
    }
}

// ── The player ─────────────────────────────────────────────────────────────────────────────

struct Native {
    player: Retained<AnyObject>,
    vc: Retained<AnyObject>,
    delegate: Retained<Delegate>,
    /// The item currently loaded (observed for its end), if any.
    item: Option<Retained<AnyObject>>,
    /// Seen on screen at least once: a later absence means the user closed it.
    shown: bool,
}

thread_local! {
    static ACTIVE: RefCell<Option<Native>> = const { RefCell::new(None) };
}

/// What [`snapshot`] reads off the player.
#[derive(Clone, Debug, Default)]
pub struct Snap {
    pub time: f64,
    pub duration: f64,
    pub paused: bool,
    pub muted: bool,
    pub volume: f64,
    pub rate: f64,
    /// The item is ready to play (its duration and tracks are known).
    pub ready: bool,
    pub ended: bool,
    pub error: Option<String>,
    /// The user closed the player (Done/X or the swipe down), outside Picture in Picture.
    pub closed: bool,
    pub pip: bool,
}

/// Presents the player (black, with a spinner, until [`load`] gives it an item), or keeps the
/// one already up (the next episode plays in the same controller). False when there is no
/// window to present over.
pub fn open() -> bool {
    let Some(mtm) = MainThreadMarker::new() else {
        eprintln!("splice: the player must be opened on the main thread");
        return false;
    };
    if ACTIVE.with(|a| a.borrow().is_some()) { return true; }
    let (Some(player_cls), Some(vc_cls)) = (class(c"AVPlayer"), class(c"AVPlayerViewController")) else {
        eprintln!("splice: AVKit is missing");
        return false;
    };
    audio_session(true);
    if crate::api::env_os("SPLICE_DEBUG").is_some() && let Some(pip) = class(c"AVPictureInPictureController") {
        // SAFETY: a class method with no arguments.
        let ok: Bool = unsafe { msg_send![pip, isPictureInPictureSupported] };
        eprintln!("splice: picture in picture supported: {}", ok.as_bool());
    }
    let delegate = Delegate::new(mtm);
    // SAFETY: main-thread AVKit/UIKit setup on objects created here.
    unsafe {
        let player: Retained<AnyObject> = msg_send![player_cls, new];
        let vc: Retained<AnyObject> = msg_send![vc_cls, new];
        let _: () = msg_send![&*vc, setPlayer: &*player];
        let _: () = msg_send![&*vc, setDelegate: &*delegate];
        // UIModalPresentationFullScreen
        let _: () = msg_send![&*vc, setModalPresentationStyle: 0isize];
        let _: () = msg_send![&*vc, setAllowsPictureInPicturePlayback: Bool::YES];
        if !present(&vc, None) {
            audio_session(false);
            return false;
        }
        ACTIVE.with(|a| *a.borrow_mut() = Some(Native { player, vc, delegate, item: None, shown: false }));
    }
    true
}

/// What the item shows as its title (the player's header, Now Playing).
pub struct Meta<'a> {
    pub title: &'a str,
    pub subtitle: &'a str,
    /// JPEG/PNG bytes for Now Playing's artwork.
    pub artwork: Option<Vec<u8>>,
}

/// Loads `url` into the open player, paused: [`play`] starts it once it's ready (and sought to
/// the resume point).
pub fn load(url: &str, meta: &Meta) -> bool {
    ACTIVE.with(|a| {
        let mut a = a.borrow_mut();
        let Some(n) = a.as_mut() else { return false };
        let (Some(asset_cls), Some(item_cls)) = (class(c"AVURLAsset"), class(c"AVPlayerItem")) else { return false };
        let Some(url) = NSURL::URLWithString(&NSString::from_str(url)) else {
            eprintln!("splice: not a URL: {url}");
            return false;
        };
        // SAFETY: main-thread AVFoundation calls on objects created or retained here.
        unsafe {
            unobserve(n);
            let asset: Retained<AnyObject> = msg_send![asset_cls, URLAssetWithURL: &*url, options: ptr::null::<AnyObject>()];
            let item: Retained<AnyObject> = msg_send![item_cls, playerItemWithAsset: &*asset];
            set_metadata(&item, meta);
            let center = notification_center();
            let _: () = msg_send![center, addObserver: &*n.delegate, selector: sel!(itemDidPlayToEnd:),
                name: AVPlayerItemDidPlayToEndTimeNotification, object: &*item];
            let _: () = msg_send![center, addObserver: &*n.delegate, selector: sel!(itemFailedToPlayToEnd:),
                name: AVPlayerItemFailedToPlayToEndTimeNotification, object: &*item];
            n.delegate.ivars().ended.set(false);
            n.delegate.ivars().failed.borrow_mut().take();
            let _: () = msg_send![&*n.player, replaceCurrentItemWithPlayerItem: &*item];
            n.item = Some(item);
        }
        true
    })
}

unsafe fn notification_center() -> *mut AnyObject {
    let Some(cls) = class(c"NSNotificationCenter") else { return ptr::null_mut() };
    // SAFETY: the process-wide default center.
    unsafe { msg_send![cls, defaultCenter] }
}

/// Stops observing the current item's end.
unsafe fn unobserve(n: &mut Native) {
    let Some(item) = n.item.take() else { return };
    // SAFETY: removing an observer that was added for `item`.
    unsafe {
        let center = notification_center();
        if center.is_null() { return; }
        let _: () = msg_send![center, removeObserver: &*n.delegate, name: ptr::null::<NSString>(), object: &*item];
    }
}

/// The title and episode line AVKit shows in its header and hands to Now Playing.
unsafe fn set_metadata(item: &AnyObject, meta: &Meta) {
    let Some(cls) = class(c"AVMutableMetadataItem") else { return };
    // SAFETY: main-thread AVFoundation calls; `externalMetadata` is checked before it's set.
    unsafe {
        let responds: Bool = msg_send![item, respondsToSelector: sel!(setExternalMetadata:)];
        if !responds.as_bool() { return; }
        let make = |id: &NSString, value: &AnyObject| -> Retained<AnyObject> {
            let m: Retained<AnyObject> = msg_send![cls, new];
            let _: () = msg_send![&*m, setIdentifier: id];
            let _: () = msg_send![&*m, setValue: value];
            let und = NSString::from_str("und");
            let _: () = msg_send![&*m, setExtendedLanguageTag: &*und];
            m
        };
        let mut items: Vec<Retained<AnyObject>> = Vec::new();
        let title = NSString::from_str(meta.title);
        items.push(make(AVMetadataCommonIdentifierTitle, &title));
        if !meta.subtitle.is_empty() {
            let sub = NSString::from_str(meta.subtitle);
            items.push(make(AVMetadataIdentifieriTunesMetadataTrackSubTitle, &sub));
        }
        if let Some(bytes) = &meta.artwork
            && let Some(data_cls) = class(c"NSData")
        {
            let data: Retained<AnyObject> = msg_send![data_cls, dataWithBytes: bytes.as_ptr().cast::<c_void>(), length: bytes.len()];
            let art = make(AVMetadataCommonIdentifierArtwork, &data);
            // kCMMetadataBaseDataType_JPEG / PNG: AVKit sniffs either.
            items.push(art);
        }
        let refs: Vec<&AnyObject> = items.iter().map(|m| &**m).collect();
        let array = objc2_foundation::NSArray::from_slice(&refs);
        let _: () = msg_send![item, setExternalMetadata: &*array];
    }
}

/// An audio or subtitle choice, as AVFoundation groups them.
#[derive(Clone, Copy, Debug)]
pub enum Media {
    Audio,
    Subtitles,
}

/// Picks the item's audio or subtitle option in `language` (any ISO 639 form; "eng" matches an
/// HLS rendition's "en"), preferring one whose name contains `title`. False when the item has no
/// such option. Call once the item is ready: the options are loaded by then.
pub fn select(kind: Media, language: Option<&str>, title: Option<&str>) -> bool {
    ACTIVE.with(|a| {
        let a = a.borrow();
        let Some(item) = a.as_ref().and_then(|n| n.item.as_ref()) else { return false };
        // SAFETY: main-thread AVFoundation reads on the loaded item and its asset.
        unsafe {
            let asset: *mut AnyObject = msg_send![&**item, asset];
            if asset.is_null() { return false; }
            let ch = match kind { Media::Audio => AVMediaCharacteristicAudible, Media::Subtitles => AVMediaCharacteristicLegible };
            let group: *mut AnyObject = msg_send![asset, mediaSelectionGroupForMediaCharacteristic: ch];
            if group.is_null() { return false; }
            let options: *mut AnyObject = msg_send![group, options];
            let n: usize = msg_send![options, count];
            let want = language.map(language_code);
            let title = title.map(str::to_lowercase);
            let mut best: Option<(u32, *mut AnyObject)> = None;
            for i in 0..n {
                let opt: *mut AnyObject = msg_send![options, objectAtIndex: i];
                let tag: *mut NSString = msg_send![opt, extendedLanguageTag];
                let lang = if tag.is_null() { None } else { Some(language_code(&(*tag).to_string())) };
                let name: *mut NSString = msg_send![opt, displayName];
                let name = if name.is_null() { String::new() } else { (*name).to_string().to_lowercase() };
                let mut score = 0;
                if want.is_some() && lang == want { score += 2; }
                if let Some(t) = &title && !t.is_empty() && (name.contains(t.as_str()) || t.contains(&name)) { score += 1; }
                if score > 0 && best.is_none_or(|(b, _)| score > b) { best = Some((score, opt)); }
            }
            let Some((_, opt)) = best else { return false };
            let _: () = msg_send![&**item, selectMediaOption: opt, inMediaSelectionGroup: group];
            true
        }
    })
}

/// "eng", "en" and "en-US" all as "en", through `NSLocale`.
fn language_code(s: &str) -> String {
    let canonical = class(c"NSLocale").and_then(|cls| {
        let input = NSString::from_str(s);
        // SAFETY: a class method returning an autoreleased `NSString` (or nil).
        let out: *mut NSString = unsafe { msg_send![cls, canonicalLanguageIdentifierFromString: &*input] };
        // SAFETY: a live `NSString`.
        (!out.is_null()).then(|| unsafe { (*out).to_string() })
    }).unwrap_or_else(|| s.to_string());
    canonical.split(['-', '_']).next().unwrap_or_default().to_lowercase()
}

/// Seeks to `secs`, exactly.
pub fn seek(secs: f64) {
    with(|n| {
        // SAFETY: main-thread AVPlayer calls.
        unsafe {
            let t = CMTimeMakeWithSeconds(secs.max(0.0), 600);
            let _: () = msg_send![&*n.player, seekToTime: t, toleranceBefore: kCMTimeZero, toleranceAfter: kCMTimeZero];
        }
    });
}

pub fn play() {
    // SAFETY: main-thread AVPlayer call.
    with(|n| unsafe { let _: () = msg_send![&*n.player, play]; });
}

fn with(f: impl FnOnce(&mut Native)) {
    ACTIVE.with(|a| if let Some(n) = a.borrow_mut().as_mut() { f(n) });
}

/// Reads the player: position, state, the item's end or failure, and whether it's still shown.
pub fn snapshot() -> Option<Snap> {
    ACTIVE.with(|a| {
        let mut a = a.borrow_mut();
        let n = a.as_mut()?;
        // SAFETY: main-thread reads of AVPlayer/AVPlayerItem/UIViewController properties.
        unsafe {
            let mut s = Snap::default();
            let t: CMTime = msg_send![&*n.player, currentTime];
            s.time = seconds(t);
            // AVPlayerTimeControlStatusPaused = 0
            let status: isize = msg_send![&*n.player, timeControlStatus];
            s.paused = status == 0;
            let rate: f32 = msg_send![&*n.player, rate];
            s.rate = rate as f64;
            let muted: Bool = msg_send![&*n.player, isMuted];
            s.muted = muted.as_bool();
            let volume: f32 = msg_send![&*n.player, volume];
            s.volume = (volume as f64 * 100.0).round();
            if let Some(item) = &n.item {
                let d: CMTime = msg_send![&**item, duration];
                s.duration = seconds(d);
                // AVPlayerItemStatusReadyToPlay = 1, Failed = 2
                let st: isize = msg_send![&**item, status];
                s.ready = st == 1;
                if st == 2 {
                    let err: *mut AnyObject = msg_send![&**item, error];
                    s.error = Some(describe_error(err).unwrap_or_else(|| "This video couldn't be played.".into()));
                }
            }
            if s.error.is_none() { s.error = n.delegate.ivars().failed.borrow().clone(); }
            s.ended = n.delegate.ivars().ended.get();
            s.pip = n.delegate.ivars().pip.get();
            let presenting: *mut AnyObject = msg_send![&*n.vc, presentingViewController];
            if !presenting.is_null() { n.shown = true; }
            s.closed = n.shown && presenting.is_null() && !s.pip;
            Some(s)
        }
    })
}

/// Dismisses the controller the way its Done button does, leaving the rest to the tick (debug
/// start positions).
#[cfg(debug_assertions)]
pub fn dismiss() {
    // SAFETY: a main-thread UIKit call on the controller this module owns.
    with(|n| unsafe {
        let _: () = msg_send![&*n.vc, dismissViewControllerAnimated: Bool::YES, completion: ptr::null::<Block<dyn Fn()>>()];
    });
}

/// Clears the "ended" flag once it's been acted on.
pub fn clear_ended() { with(|n| n.delegate.ivars().ended.set(false)); }

/// Tears the player down: pauses, dismisses the controller if it's still up, and gives the
/// audio session back.
pub fn close() {
    let Some(mut n) = ACTIVE.with(|a| a.borrow_mut().take()) else { return };
    // SAFETY: main-thread AVKit/UIKit calls on objects this module owns.
    unsafe {
        unobserve(&mut n);
        let _: () = msg_send![&*n.player, pause];
        let _: () = msg_send![&*n.player, replaceCurrentItemWithPlayerItem: ptr::null::<AnyObject>()];
        let presenting: *mut AnyObject = msg_send![&*n.vc, presentingViewController];
        if !presenting.is_null() {
            let _: () = msg_send![&*n.vc, dismissViewControllerAnimated: Bool::YES, completion: ptr::null::<Block<dyn Fn()>>()];
        }
        let _: () = msg_send![&*n.vc, setDelegate: ptr::null::<AnyObject>()];
    }
    audio_session(false);
}

// ── The main queue ─────────────────────────────────────────────────────────────────────────

/// Runs `f` on the main queue, from any thread. Like [`every`], this works while Rune's view is
/// off screen, when `Handle::update` waits.
pub fn on_main(f: impl FnOnce() + Send + 'static) {
    extern "C" fn run(ctx: *mut c_void) {
        // SAFETY: `ctx` is the box leaked below, handed back exactly once.
        let f = unsafe { Box::from_raw(ctx.cast::<Box<dyn FnOnce() + Send>>()) };
        f();
    }
    let f: Box<Box<dyn FnOnce() + Send>> = Box::new(Box::new(f));
    // SAFETY: the main queue is static; `run` reclaims the box.
    unsafe { dispatch_async_f(&raw const _dispatch_main_q, Box::into_raw(f).cast(), run) };
}


/// Runs `f` on the main queue every `interval` seconds until it returns false. Plain GCD rather
/// than Rune's wakes: Rune's view is off screen under a full-screen controller (and the app may
/// be in the background with Picture in Picture), and this must keep running then.
pub fn every(interval: f64, f: impl FnMut() -> bool + 'static) {
    struct Tick {
        interval: f64,
        f: Box<dyn FnMut() -> bool>,
    }
    extern "C" fn fire(ctx: *mut c_void) {
        // SAFETY: `ctx` is the `Box<Tick>` leaked by `schedule`, handed back exactly once.
        let mut t = unsafe { Box::from_raw(ctx.cast::<Tick>()) };
        if (t.f)() { schedule(t); }
    }
    fn schedule(t: Box<Tick>) {
        let ns = (t.interval * 1e9) as i64;
        // SAFETY: the main queue is static; `fire` reclaims the box.
        unsafe {
            let when = dispatch_time(0, ns);
            dispatch_after_f(when, &raw const _dispatch_main_q, Box::into_raw(t).cast(), fire);
        }
    }
    schedule(Box::new(Tick { interval, f: Box::new(f) }));
}
