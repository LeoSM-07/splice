//! Locally generated scrub previews for downloaded videos.
//!
//! When scrub previews are enabled in Settings and the player is using a downloaded file, a background thread
//! drives a second, headless libmpv (`vo=null`, no audio) over the file: keyframe seek every 10 s,
//! `screenshot-raw`, scale to 320 px wide with mpv's `vf`, and save one small PNG per thumbnail
//! under `<support>/trickplay/<item>/<n>.png`. `index.json` records the source file's size, mtime,
//! width, height, frame count and interval, so a later session (including offline) reuses the set
//! without doing any work unless the file changed or some frames are missing. Deleting a download
//! removes its folder.
//!
//! These frames are fed through the same [`crate::trickplay::Trickplay`] interface as the server's
//! tile sheets (one `cols=1, rows=1` "sheet" per frame, addressed by a local URL scheme). The
//! image fetch worker reads those URLs straight from disk; no network request is ever made for
//! them.

use crate::trickplay::{Trickplay, TrickplaySet, LOCAL_SCHEME};
use crate::State;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

/// Seconds between thumbnails, matching Jellyfin's default trickplay interval.
pub const INTERVAL: f64 = 10.0;

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Index {
    size: u64,
    mtime: u64,
    width: u32,
    height: u32,
    count: u32,
    interval: f64,
    complete: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Fingerprint { size: u64, mtime: u64 }

impl Index {
    fn matches(&self, fp: Fingerprint) -> bool {
        self.size == fp.size && self.mtime == fp.mtime
    }
}

struct Active { item: String, stop: Arc<AtomicBool>, join: Option<std::thread::JoinHandle<()>> }

static ACTIVE: Mutex<Option<Active>> = Mutex::new(None);

fn lock_active() -> std::sync::MutexGuard<'static, Option<Active>> {
    ACTIVE.lock().unwrap_or_else(|e| e.into_inner())
}

fn cancel_active() {
    if let Some(a) = lock_active().take() { a.stop.store(true, Ordering::Relaxed); }
}

/// Stops the current generator (playback stopped or another item started).
pub fn cancel() { cancel_active(); }

/// Removes an item's cached thumbnails (when its download is deleted). If its generator is
/// still running it is stopped first; a short cleanup thread waits for it to exit before the
/// folder is removed for good, so a frame being written can't land after the delete.
pub fn remove(item: &str) {
    let active = {
        let mut guard = lock_active();
        if guard.as_ref().is_some_and(|a| a.item == item) { guard.take() } else { None }
    };
    let dir = dir_for(item);
    let Some(mut a) = active else {
        let _ = std::fs::remove_dir_all(dir);
        return;
    };
    a.stop.store(true, Ordering::Relaxed);
    let _ = std::fs::remove_dir_all(&dir);
    let name = a.item.clone();
    let join = a.join.take();
    let _ = std::thread::Builder::new().name("trickplay-cleanup".into()).spawn(move || {
        if let Some(j) = join { let _ = j.join(); }
        let _ = std::fs::remove_dir_all(dir_for(&name));
    });
}

/// Whether `url` is one of our local thumbnail URLs.
pub fn is_local(url: &str) -> bool { url.starts_with(LOCAL_SCHEME) }

/// Reads a local thumbnail's PNG bytes straight from disk.
pub fn image_get(url: &str) -> Option<Vec<u8>> {
    let rest = url.strip_prefix(LOCAL_SCHEME)?;
    let (item, file) = rest.split_once('/')?;
    let sheet = file.strip_suffix(".png")?.parse::<u32>().ok()?;
    std::fs::read(dir_for(item).join(format!("{sheet}.png"))).ok()
}

fn trickplay_root() -> PathBuf { crate::api::support_dir().join("trickplay") }

fn dir_for(item: &str) -> PathBuf {
    let safe: String = item.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' }).collect();
    trickplay_root().join(safe)
}

fn fingerprint(path: &Path) -> Option<Fingerprint> {
    let md = std::fs::metadata(path).ok()?;
    let mtime = md.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?.as_nanos().min(u64::MAX as u128) as u64;
    Some(Fingerprint { size: md.len(), mtime })
}

fn read_index(item: &str) -> Option<Index> {
    let bytes = std::fs::read(dir_for(item).join("index.json")).ok()?;
    let idx: Index = serde_json::from_slice(&bytes).ok()?;
    (idx.width > 0 && idx.height > 0 && idx.count > 0 && idx.interval > 0.0).then_some(idx)
}

fn write_index(item: &str, idx: &Index) -> Result<(), String> {
    let dir = dir_for(item);
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let bytes = serde_json::to_vec_pretty(idx).map_err(|e| e.to_string())?;
    write_atomic(&dir.join("index.json"), &bytes).map_err(|e| e.to_string())
}

fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let tmp = path.with_extension(format!("tmp{}", std::process::id()));
    std::fs::write(&tmp, bytes)?;
    std::fs::rename(tmp, path)
}

fn set_from_index(idx: &Index) -> TrickplaySet {
    TrickplaySet {
        source: "local".into(),
        variants: vec![Trickplay {
            source: "local".into(),
            width: idx.width,
            height: idx.height,
            cols: 1,
            rows: 1,
            count: idx.count,
            interval: idx.interval,
            local: true,
        }],
    }
}

/// The cached local trickplay set for `item` if its cache still matches `path`.
pub fn cached_set(item: &str, path: &Path) -> Option<TrickplaySet> {
    let fp = fingerprint(path)?;
    let idx = read_index(item)?;
    idx.matches(fp).then(|| set_from_index(&idx))
}

/// Starts (or reuses) local trickplay for `item` playing from `path` at `start_secs`.
/// Does nothing when the Trickplay lab is off.
pub fn start(s: &mut State, instance: u64, item: &str, path: &Path, start_secs: f64) {
    if !crate::playback::prefs().show_scrub_previews() { return; }
    let Some(fp) = fingerprint(path) else { return };
    cancel_active();
    let existing = read_index(item).filter(|idx| idx.matches(fp));
    if let Some(idx) = &existing {
        crate::playback::local_trickplay_seed(s, instance, item, set_from_index(idx));
        if idx.complete { return; }
    }
    let handle = s.handle.clone();
    let stop = Arc::new(AtomicBool::new(false));
    *lock_active() = Some(Active { item: item.to_string(), stop: stop.clone(), join: None });
    let item_owned = item.to_string();
    let path = path.to_path_buf();
    let stop_thread = stop.clone();
    let spawned = std::thread::Builder::new().name("trickplay-local".into()).spawn(move || {
        if let Err(e) = run(handle.as_ref(), instance, &item_owned, &path, fp, start_secs, &stop_thread) {
            if crate::api::env_os("SPLICE_DEBUG").is_some() && !stop_thread.load(Ordering::Relaxed) {
                eprintln!("splice: local trickplay {}: {e}", item_owned);
            }
        }
        let mut guard = lock_active();
        if guard.as_ref().is_some_and(|a| Arc::ptr_eq(&a.stop, &stop_thread)) { *guard = None; }
    });
    let mut guard = lock_active();
    match spawned {
        Ok(join) => {
            if let Some(a) = guard.as_mut().filter(|a| Arc::ptr_eq(&a.stop, &stop)) { a.join = Some(join); }
        }
        Err(_) => {
            if guard.as_ref().is_some_and(|a| Arc::ptr_eq(&a.stop, &stop)) { *guard = None; }
        }
    }
}

fn frame_count(duration: f64) -> u32 {
    ((duration / INTERVAL - 1e-6).ceil().max(1.0)) as u32
}

fn run(
    handle: Option<&rune::AppHandle<State>>,
    instance: u64,
    item: &str,
    path: &Path,
    fp: Fingerprint,
    start_secs: f64,
    stop: &Arc<AtomicBool>,
) -> Result<(), String> {
    let dir = dir_for(item);
    let existing = read_index(item).filter(|idx| idx.matches(fp));
    if existing.is_none() { let _ = std::fs::remove_dir_all(&dir); }
    if existing.as_ref().is_some_and(|idx| idx.complete) { return Ok(()); }

    let thumb = crate::mpv::thumb::Thumbnailer::open(path)?;
    let duration = thumb.duration();
    if !(duration > 0.0) { return Err("no duration".into()); }
    let count = frame_count(duration);
    let mut index = existing.filter(|idx| idx.count == count && (idx.interval - INTERVAL).abs() < 1e-6);
    if index.is_none() && dir.exists() { let _ = std::fs::remove_dir_all(&dir); }
    let had_index = index.is_some();

    let start_idx = ((start_secs.max(0.0) / INTERVAL).floor() as u32).min(count.saturating_sub(1));
    let mut order: Vec<u32> = Vec::with_capacity(count as usize);
    order.push(start_idx);
    for d in 1..count {
        if start_idx + d < count { order.push(start_idx + d); }
        if start_idx >= d { order.push(start_idx - d); }
    }

    for i in order {
        if stop.load(Ordering::Relaxed) { return Ok(()); }
        let frame_path = dir.join(format!("{i}.png"));
        if index.is_some() && frame_path.exists() { continue; }
        let t = (i as f64 * INTERVAL).min((duration - 0.05).max(0.0));
        let frame = match thumb.grab(t, stop) {
            Ok(f) => f,
            Err(e) if stop.load(Ordering::Relaxed) || e == "stopped" => return Ok(()),
            Err(e) => return Err(e),
        };
        if stop.load(Ordering::Relaxed) { return Ok(()); }
        let png = encode_png(frame.width, frame.height, &frame.rgb)?;
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        write_atomic(&frame_path, &png).map_err(|e| e.to_string())?;
        let fresh = index.is_none();
        if fresh {
            let idx = Index {
                size: fp.size, mtime: fp.mtime, width: frame.width, height: frame.height,
                count, interval: INTERVAL, complete: false,
            };
            write_index(item, &idx)?;
            index = Some(idx);
        }
        if fresh || !had_index {
            if let (Some(h), Some(idx)) = (handle, index.as_ref()) {
                notify_meta(h, instance, item, idx);
            }
        }
        if let Some(h) = handle { notify_frame(h, instance, item, i); }
    }

    if let Some(mut idx) = index {
        if !idx.complete {
            idx.complete = true;
            write_index(item, &idx)?;
        }
    }
    Ok(())
}

fn notify_meta(h: &rune::AppHandle<State>, instance: u64, item: &str, idx: &Index) {
    let set = set_from_index(idx);
    let item = item.to_string();
    let _ = h.update(move |s, tx| {
        crate::playback::local_trickplay_meta_ui(s, tx, instance, &item, set);
    });
}

fn notify_frame(h: &rune::AppHandle<State>, instance: u64, item: &str, frame: u32) {
    let item = item.to_string();
    let _ = h.update(move |s, tx| {
        crate::playback::local_trickplay_frame_ui(s, tx, instance, &item, frame);
    });
}

fn encode_png(width: u32, height: u32, rgb: &[u8]) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    {
        let mut enc = png::Encoder::new(&mut out, width, height);
        enc.set_color(png::ColorType::Rgb);
        enc.set_depth(png::BitDepth::Eight);
        let mut writer = enc.write_header().map_err(|e| e.to_string())?;
        writer.write_image_data(rgb).map_err(|e| e.to_string())?;
    }
    Ok(out)
}

