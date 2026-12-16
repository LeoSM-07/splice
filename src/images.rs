//! Visibility-aware image scheduling.
//!
//! Images are requested from the views' visibility observers (`El::on_visible` for "showing
//! now", `El::on_intersection` against the page's scroll root with a look-ahead margin for
//! "near") instead of every loaded row and grid item being queued up front. The scheduler keeps
//! a small bounded set of fetches in flight (one per platform), dispatches the most urgent
//! visible image first, prefetches the nearest off-screen ones next (biased by scroll direction)
//! and drops/cancels requests that scroll far out of view. Each decoded image lands in
//! `State::images` on its own as soon as it is ready, so the view fades it in over its BlurHash
//! placeholder without waiting for a batch.

use std::cell::{Cell, RefCell};
use std::cmp::Ordering;
use std::collections::HashSet;
use std::sync::atomic::{AtomicI32, AtomicU32, Ordering as AtomicOrdering};

use rune::{El, IntersectionEntry, IntersectionSpec};

use crate::State;

/// Upper bounds on concurrent image fetches, tuned per platform. The browser decodes pixels
/// off-thread but builds mip chains in main-thread slices, so four at a time keeps frames smooth
/// and leaves room for the visible set to run ahead of look-ahead prefetch; macOS has off-thread
/// decoders and similar bandwidth to a browser's per-origin pool; iOS is a phone.
#[cfg(target_arch = "wasm32")]
pub(crate) const MAX_IMAGE_FETCHES: usize = 4;
#[cfg(all(not(target_arch = "wasm32"), target_os = "ios"))]
pub(crate) const MAX_IMAGE_FETCHES: usize = 4;
#[cfg(all(not(target_arch = "wasm32"), not(target_os = "ios")))]
pub(crate) const MAX_IMAGE_FETCHES: usize = 6;

/// Priority tiers (lower is dispatched first). Watchers contribute 0 (foreground) or 1 (browse)
/// when visible and 2/3 while inside the look-ahead margin; explicit requests pick a fixed tier.
const TIER_BROWSE: u8 = 1;
/// Explicit hover/queue prefetch, below anything that is on screen or near the viewport.
pub(crate) const TIER_PREFETCH: u8 = 4;
#[cfg(not(any(target_arch = "wasm32", target_os = "ios")))]
pub(crate) const TIER_BACKGROUND: u8 = 5;
/// Trick-play tiles are the picture under the user's finger.
#[cfg(not(any(target_arch = "wasm32", target_os = "ios")))]
pub(crate) const TIER_URGENT: u8 = 0;

// ── View-build scopes and active watchers ──────────────────────────────────────────────
//
// Views build on the UI thread. While a view builds, `begin_view` resets this per-thread
// context; `attach_watch` records its stable id and captures the current scroll root and
// foreground/browse boost. The scheduler prunes watcher entries that are no longer built.

thread_local! {
    static ACTIVE: RefCell<HashSet<String>> = RefCell::new(HashSet::new());
    static ROOT: RefCell<Option<String>> = RefCell::new(None);
    static BOOST: Cell<u8> = const { Cell::new(TIER_BROWSE) };
}

/// Start a view build: clear the set of watcher ids present in the tree and reset scope.
pub(crate) fn begin_view() {
    ACTIVE.with(|a| a.borrow_mut().clear());
    ROOT.with(|r| *r.borrow_mut() = None);
    BOOST.with(|b| b.set(TIER_BROWSE));
}

/// Run `f` building the subtree that scrolls in `key`; watchers inside observe against that
/// scroll container with a one-screen vertical look-ahead margin.
pub(crate) fn with_root<R>(key: &str, f: impl FnOnce() -> R) -> R {
    struct Guard(Option<String>);
    impl Drop for Guard {
        fn drop(&mut self) { ROOT.with(|r| *r.borrow_mut() = self.0.take()); }
    }
    let prev = ROOT.with(|r| r.replace(Some(key.to_string())));
    let _guard = Guard(prev);
    f()
}

/// Run `f` marking watchers built inside as foreground (0) or browse (1) priority.
pub(crate) fn with_boost<R>(boost: u8, f: impl FnOnce() -> R) -> R {
    struct Guard(u8);
    impl Drop for Guard {
        fn drop(&mut self) { BOOST.with(|b| b.set(self.0)); }
    }
    let prev = BOOST.with(|b| b.replace(boost));
    let _guard = Guard(prev);
    f()
}

/// The window size the last frame drew at, in points.
static VIEW_W: AtomicU32 = AtomicU32::new(0x44898000); // 1100.0
static VIEW_H: AtomicU32 = AtomicU32::new(0x443e0000); // 760.0

pub(crate) fn set_viewport(w: f32, h: f32) {
    if w > 0.0 { VIEW_W.store(w.to_bits(), AtomicOrdering::Relaxed); }
    if h > 0.0 { VIEW_H.store(h.to_bits(), AtomicOrdering::Relaxed); }
}

pub(crate) fn viewport_w() -> f32 { f32::from_bits(VIEW_W.load(AtomicOrdering::Relaxed)) }

/// Vertical scroll direction (+1 down, -1 up, 0 at rest/unknown) and last offset.
static SCROLL_DIR: AtomicI32 = AtomicI32::new(0);
static LAST_SCROLL_Y: AtomicU32 = AtomicU32::new(0);

/// Called from a page scroll container's `on_scroll_offset`.
pub(crate) fn note_scroll_y(y: f32) {
    let prev = f32::from_bits(LAST_SCROLL_Y.swap(y.to_bits(), AtomicOrdering::Relaxed));
    let dy = y - prev;
    if dy > 0.5 {
        SCROLL_DIR.store(1, AtomicOrdering::Relaxed);
    } else if dy < -0.5 {
        SCROLL_DIR.store(-1, AtomicOrdering::Relaxed);
    }
}

fn scroll_dir() -> i32 { SCROLL_DIR.load(AtomicOrdering::Relaxed) }

pub(crate) fn active_ids() -> HashSet<String> { ACTIVE.with(|a| a.borrow().clone()) }

// ── Per-watcher / scheduler records ─────────────────────────────────────────────────────

#[derive(Clone, Debug)]
pub(crate) struct Watch {
    pub(crate) urls: Vec<String>,
    pub(crate) boost: u8,
    pub(crate) visible: bool,
    pub(crate) near: bool,
    /// -1 above the viewport, 0 in it, +1 below it, from the last intersection report.
    pub(crate) side: i8,
    /// Distance in points from the nearest viewport edge (0 when intersecting).
    pub(crate) dist: f32,
    /// Stable order of first observation, for reading-order ties.
    pub(crate) seq: u64,
}

#[derive(Clone, Debug)]
pub(crate) struct Pin {
    pub(crate) tier: u8,
    pub(crate) seq: u64,
}

#[derive(Clone, Debug)]
pub(crate) struct QueueEntry {
    pub(crate) url: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ImgState {
    Queued,
    Inflight,
    Done,
    Failed,
}

#[derive(Clone, Copy, Debug)]
struct Rank {
    tier: u8,
    ahead: u8,
    dist: f32,
    order: u64,
}

fn cmp_rank(a: &Rank, b: &Rank) -> Ordering {
    a.tier.cmp(&b.tier)
        .then(a.ahead.cmp(&b.ahead))
        .then(a.dist.total_cmp(&b.dist))
        .then(a.order.cmp(&b.order))
}

/// Attach visibility observers to `el` and make it the keyed watcher element for `id`/`urls`.
/// The element must already be painted (have a fill or children); callers use the picture body
/// (which fills its card) or the hero body. The key includes the URLs and scope so a URL change
/// (resize/scale/tag change) mounts a fresh observer that reports its state again.
pub(crate) fn attach_watch(mut el: El, id: &str, urls: &[String], vw: f32, vh: f32) -> El {
    let urls: Vec<String> = urls.iter().filter(|u| !u.is_empty()).cloned().collect();
    if urls.is_empty() { return el; }
    ACTIVE.with(|a| { a.borrow_mut().insert(id.to_string()); });
    let root = ROOT.with(|r| r.borrow().clone());
    let boost = BOOST.with(|b| b.get());

    let mut hash = blake3::Hasher::new();
    hash.update(id.as_bytes());
    hash.update(&[boost, root.is_some() as u8]);
    if let Some(root) = &root { hash.update(root.as_bytes()); }
    for url in &urls { hash.update(url.as_bytes()); hash.update(&[0]); }
    let key = format!("imgwatch/{id}/{}", &hash.finalize().to_hex()[..16]);

    // Prefetch a little under one screen beyond the viewport in each vertical direction.
    let margin = (vh * 0.75).max(160.0);
    let mut spec = IntersectionSpec::new();
    if let Some(root) = root { spec = spec.root(root).root_margin([margin, 0.0, margin, 0.0]); }

    let (id_vis, id_int) = (id.to_string(), id.to_string());
    let (urls_vis, urls_int) = (urls.clone(), urls);
    el = el.key(key)
        .on_visible(move |s: &mut State, on, tx| {
            set_visible(s, &id_vis, &urls_vis, boost, on);
            if !s.sync { tx.live_only(); }
        })
        .on_intersection(spec, move |s: &mut State, entry, tx| {
            set_near(s, &id_int, &urls_int, boost, entry, vw, vh);
            if !s.sync { tx.live_only(); }
        });
    el
}

fn touch_watch<'a>(s: &'a mut State, id: &str, urls: &[String], boost: u8) -> &'a mut Watch {
    let reset = match s.watches.get(id) {
        Some(w) => w.urls != urls || w.boost != boost,
        None => true,
    };
    if reset {
        s.image_seq += 1;
        let seq = s.image_seq;
        s.watches.insert(id.to_string(), Watch {
            urls: urls.to_vec(), boost, visible: false, near: false, side: 0, dist: 0.0, seq,
        });
    }
    s.watches.get_mut(id).expect("watch was just inserted")
}

fn set_visible(s: &mut State, id: &str, urls: &[String], boost: u8, on: bool) {
    let w = touch_watch(s, id, urls, boost);
    if w.visible != on {
        w.visible = on;
        s.pump_images();
    }
}

fn set_near(s: &mut State, id: &str, urls: &[String], boost: u8, entry: IntersectionEntry, _vw: f32, vh: f32) {
    let [_, y, _, h] = entry.target_rect;
    let bottom = y + h;
    let (side, dist) = if !entry.is_intersecting {
        // Outside the look-ahead margin: the observer reports its last drawn side, but the true
        // distance is at least the margin, so rank it as far away; pump drops queued work.
        let side = if y >= vh { 1 } else if bottom <= 0.0 { -1 } else { 0 };
        (side, f32::INFINITY)
    } else if bottom <= 0.0 {
        (-1, -bottom)
    } else if y >= vh {
        (1, y - vh)
    } else {
        (0, 0.0)
    };
    let w = touch_watch(s, id, urls, boost);
    let changed = w.near != entry.is_intersecting
        || w.side != side
        || (w.dist.is_finite() != dist.is_finite())
        || (w.dist.is_finite() && (w.dist - dist).abs() > 0.5);
    w.near = entry.is_intersecting;
    w.side = side;
    w.dist = dist;
    if changed { s.pump_images(); }
}

impl State {
    fn url_rank(&self, url: &str) -> Option<Rank> {
        let dir = scroll_dir();
        let mut best: Option<Rank> = None;
        for w in self.watches.values() {
            if !w.urls.iter().any(|u| u == url) { continue; }
            let rank = if w.visible {
                // On screen now. At rest, reading order (top to bottom / DOM order); while
                // scrolling, the trailing edge's newly visible items come first.
                let order = if dir > 0 { u64::MAX - w.seq } else { w.seq };
                Rank { tier: w.boost, ahead: 0, dist: 0.0, order }
            } else if w.near {
                let ahead = match dir {
                    d if d > 0 => w.side < 0,
                    d if d < 0 => w.side > 0,
                    _ => w.side < 0,
                } as u8;
                Rank { tier: 2 + w.boost, ahead, dist: w.dist, order: w.seq }
            } else {
                continue;
            };
            if best.as_ref().is_none_or(|b| cmp_rank(&rank, b) == Ordering::Less) {
                best = Some(rank);
            }
        }
        if let Some(p) = self.image_pins.get(url) {
            let rank = Rank { tier: p.tier, ahead: 0, dist: 0.0, order: p.seq };
            if best.as_ref().is_none_or(|b| cmp_rank(&rank, b) == Ordering::Less) {
                best = Some(rank);
            }
        }
        best
    }

    fn ensure_queued(&mut self, url: String) {
        if self.image_states.contains_key(&url) { return; }
        if let Some(img) = self.images.get(&url) {
            // Already fetched or decoding: native decodes wake the view through Rune's waker.
            let ready = img.is_ready();
            let failed = img.error().is_some();
            self.image_states.insert(url, if failed { ImgState::Failed } else if ready { ImgState::Done } else {
                // A pending native decode: it will arrive on its own; don't request it again.
                ImgState::Done
            });
            return;
        }
        self.image_states.insert(url.clone(), ImgState::Queued);
        self.image_queue.push(QueueEntry { url });
    }

    /// Explicitly request images not tied to a watcher (hover prefetch, player queue stills,
    /// trick-play tiles). `tier` is one of the `TIER_*` constants in this module.
    pub(crate) fn request_images<I>(&mut self, urls: I, tier: u8)
    where I: IntoIterator<Item = String>,
    {
        for url in urls {
            if url.is_empty() { continue; }
            if let Some(p) = self.image_pins.get_mut(&url) {
                if tier < p.tier { p.tier = tier; }
            } else {
                self.image_seq += 1;
                let seq = self.image_seq;
                self.image_pins.insert(url.clone(), Pin { tier, seq });
            }
            self.ensure_queued(url);
        }
        self.pump_images();
    }

    /// Drops an explicit request (e.g. a trick-play sheet that fell out of its three-item
    /// window) along with its decoded image.
    #[cfg(not(any(target_arch = "wasm32", target_os = "ios")))]
    pub(crate) fn forget_image(&mut self, url: &str) {
        self.image_pins.remove(url);
        self.image_queue.retain(|q| q.url != url);
        self.image_states.remove(url);
        self.images.remove(url);
        #[cfg(target_arch = "wasm32")]
        { self.image_inflight.remove(url); }
        self.pump_images();
    }

    /// Forget a session's queued work on sign-out; decoded images stay (keyed by URL).
    pub(crate) fn reset_images(&mut self) {
        self.watches.clear();
        self.image_queue.clear();
        self.image_pins.clear();
        self.image_states.clear();
        self.image_inflight.clear();
        #[cfg(target_arch = "wasm32")]
        self.images.retain(|_, img| img.is_ready());
    }

    fn drop_unwanted_queued(&mut self) {
        let watched = &self.watches;
        let pins = &self.image_pins;
        self.image_queue.retain(|q| {
            let wanted = pins.contains_key(&q.url) || watched.values().any(|w| {
                w.urls.iter().any(|u| u == &q.url) && (w.visible || w.near)
            });
            if !wanted { self.image_states.remove(&q.url); }
            wanted
        });
    }

    fn best_queued_index(&self) -> Option<(usize, Rank)> {
        let mut best: Option<(usize, Rank)> = None;
        for (i, q) in self.image_queue.iter().enumerate() {
            let Some(rank) = self.url_rank(&q.url) else { continue };
            if best.as_ref().is_none_or(|(_, b)| cmp_rank(&rank, b) == Ordering::Less) {
                best = Some((i, rank));
            }
        }
        best
    }

    /// Headless scenes run with `sync = true` and no frame loop for background fetches: load
    /// everything the watchers/pins currently want inline, just as `want_urls` did before.
    fn pump_images_sync(&mut self) {
        let active = active_ids();
        self.watches.retain(|id, _| active.contains(id));
        let mut wanted: Vec<String> = self.watches.values()
            .filter(|w| w.visible || w.near)
            .flat_map(|w| w.urls.iter().cloned())
            .collect();
        wanted.extend(self.image_pins.keys().cloned());
        for url in wanted { self.ensure_queued(url); }
        self.drop_unwanted_queued();
        let queued: Vec<QueueEntry> = std::mem::take(&mut self.image_queue);
        for item in queued {
            let url = item.url;
            if self.images.get(&url).is_some_and(|img| img.is_ready()) {
                self.image_states.insert(url, ImgState::Done);
                continue;
            }
            #[cfg(not(target_arch = "wasm32"))]
            let cached = crate::cache::image_get(&url).or_else(|| crate::downloaded_art(&url));
            #[cfg(target_arch = "wasm32")]
            let cached = crate::cache::image_get(&url);
            let bytes = cached.or_else(|| {
                let b = crate::api::bytes(&url).ok()?;
                crate::cache::image_put(&url, &b);
                Some(b)
            });
            if let Some(b) = bytes {
                let img = self.image_cache(None).load(b);
                let _ = img.wait();
                self.images.insert(url.clone(), img);
                self.image_states.insert(url, ImgState::Done);
            } else {
                self.image_states.insert(url, ImgState::Failed);
            }
        }
    }

    pub(crate) fn pump_images(&mut self) {
        if self.sync {
            self.pump_images_sync();
            return;
        }
        let active = active_ids();
        self.watches.retain(|id, _| active.contains(id));
        let wanted: Vec<String> = self.watches.values()
            .filter(|w| w.visible || w.near)
            .flat_map(|w| w.urls.iter().cloned())
            .collect();
        for url in wanted { self.ensure_queued(url); }
        #[cfg(target_arch = "wasm32")]
        self.web_finish_images();
        self.drop_unwanted_queued();
        #[cfg(target_arch = "wasm32")]
        self.web_abort_unwanted_inflight();

        loop {
            if self.image_inflight.len() >= MAX_IMAGE_FETCHES {
                #[cfg(target_arch = "wasm32")]
                if self.web_preempt() { continue; }
                break;
            }
            let Some((idx, _)) = self.best_queued_index() else { break };
            let item = self.image_queue.remove(idx);
            self.dispatch_image(item.url);
        }
    }

    #[cfg(target_arch = "wasm32")]
    fn web_finish_images(&mut self) {
        let mut finished: Vec<(String, bool)> = Vec::new();
        for url in &self.image_inflight {
            match self.images.get(url) {
                Some(img) if img.is_ready() => finished.push((url.clone(), true)),
                Some(img) if img.error().is_some() => finished.push((url.clone(), false)),
                None => finished.push((url.clone(), false)),
                _ => {}
            }
        }
        for (url, ok) in finished {
            self.image_inflight.remove(&url);
            if ok {
                self.image_states.insert(url, ImgState::Done);
            } else {
                self.images.remove(&url);
                self.image_states.insert(url, ImgState::Failed);
            }
        }
    }

    #[cfg(target_arch = "wasm32")]
    fn web_abort_unwanted_inflight(&mut self) {
        let unwanted: Vec<String> = self.image_inflight.iter()
            .filter(|url| self.url_rank(url).is_none())
            .cloned().collect();
        for url in unwanted {
            // Dropping the last Image handle aborts Rune's fetch via its AbortController.
            self.images.remove(&url);
            self.image_states.remove(&url);
            self.image_inflight.remove(&url);
        }
    }

    #[cfg(target_arch = "wasm32")]
    fn web_preempt(&mut self) -> bool {
        let Some((_, best)) = self.best_queued_index() else { return false };
        let mut worst: Option<(String, Rank)> = None;
        for url in &self.image_inflight {
            let Some(rank) = self.url_rank(url) else { continue };
            if worst.as_ref().is_none_or(|(_, w)| cmp_rank(&rank, w) == Ordering::Greater) {
                worst = Some((url.clone(), rank));
            }
        }
        let Some((url, worst_rank)) = worst else { return false };
        if best.tier < worst_rank.tier {
            self.images.remove(&url);
            self.image_states.remove(&url);
            self.image_inflight.remove(&url);
            true
        } else {
            false
        }
    }

    #[cfg(target_arch = "wasm32")]
    fn dispatch_image(&mut self, url: String) {
        // Size/scale only matter for SVG rasterization; Jellyfin sends rasters sized by URL.
        let img = self.image_cache(None).url(&url, 320.0, 1.0);
        if img.is_ready() {
            self.images.insert(url.clone(), img);
            self.image_states.insert(url, ImgState::Done);
            self.request_image_repaint();
        } else if img.error().is_some() {
            self.image_states.insert(url, ImgState::Failed);
        } else {
            self.images.insert(url.clone(), img);
            self.image_states.insert(url.clone(), ImgState::Inflight);
            self.image_inflight.insert(url);
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn dispatch_image(&mut self, url: String) {
        let Some(pool) = &self.image_pool else {
            self.image_states.remove(&url);
            return;
        };
        let generation = self.generation;
        self.image_inflight.insert(url.clone());
        self.image_states.insert(url.clone(), ImgState::Inflight);
        pool.send(generation, url);
    }

    #[cfg(target_arch = "wasm32")]
    fn request_image_repaint(&self) {
        if let Some(h) = &self.handle {
            h.update(|_, tx| tx.animated());
        }
    }

    /// A native worker finished fetching `url` (disk cache first, then network).
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn image_job_done(&mut self, generation: u64, url: String, result: Result<Vec<u8>, String>, tx: &mut rune::Tx) {
        if generation != self.generation { return; }
        if !self.image_inflight.remove(&url) { return; }
        let inflight = matches!(self.image_states.get(&url), Some(ImgState::Inflight));
        let wanted = self.url_rank(&url).is_some();
        if inflight {
            match result {
                Ok(bytes) => {
                    if wanted {
                        // Background updates animate so the image fades in over its placeholder.
                        tx.animated();
                        let img = self.image_cache(None).load(bytes);
                        self.images.insert(url.clone(), img);
                        self.image_states.insert(url, ImgState::Done);
                    } else {
                        // Scrolled far away while fetching: drop the result (bytes are in the
                        // disk cache now, so a later visit is instant).
                        self.image_states.remove(&url);
                    }
                }
                Err(e) => {
                    if crate::api::unreachable(&e) && !self.offline && self.screen == crate::Screen::Main && self.session.is_some() {
                        tx.animated();
                        crate::set_offline(self, true);
                    }
                    if wanted {
                        self.image_states.insert(url, ImgState::Failed);
                    } else {
                        self.image_states.remove(&url);
                    }
                }
            }
        }
        self.pump_images();
    }
}

// ── Native fetch workers ────────────────────────────────────────────────────────────────

#[cfg(not(target_arch = "wasm32"))]
pub(crate) struct FetchPool {
    tx: std::sync::mpsc::Sender<FetchJob>,
}

#[cfg(not(target_arch = "wasm32"))]
struct FetchJob {
    generation: u64,
    url: String,
}

#[cfg(not(target_arch = "wasm32"))]
impl FetchPool {
    /// Starts `threads` fetch workers that report completed byte loads back on the UI thread.
    pub(crate) fn start(threads: usize, handle: crate::AppHandle<State>) -> Self {
        let (tx, rx) = std::sync::mpsc::channel::<FetchJob>();
        let rx = std::sync::Arc::new(std::sync::Mutex::new(rx));
        for i in 0..threads {
            let (rx, h) = (rx.clone(), handle.clone());
            let _ = std::thread::Builder::new().name(format!("image-fetch-{i}")).spawn(move || {
                loop {
                    let job = {
                        let guard = rx.lock().unwrap_or_else(|e| e.into_inner());
                        guard.recv()
                    };
                    let Ok(FetchJob { generation, url }) = job else { break };
                    // Disk first; the network only for what was never fetched.
                    let result = match crate::cache::image_get(&url).or_else(|| crate::downloaded_art(&url)) {
                        Some(b) => { crate::debug_count(true); Ok(b) }
                        None => match crate::api::bytes(&url) {
                            Ok(b) => { crate::debug_count(false); crate::cache::image_put(&url, &b); Ok(b) }
                            Err(e) => Err(e),
                        },
                    };
                    let u = url.clone();
                    h.update(move |s, tx| s.image_job_done(generation, u, result, tx));
                }
            });
        }
        FetchPool { tx }
    }

    pub(crate) fn send(&self, generation: u64, url: String) {
        let _ = self.tx.send(FetchJob { generation, url });
    }
}


