//! What's kept so a launch shows the last-seen library at once:
//!
//! - `cache/<server+user>/<key>.json`: API answers (home rows, user views, library grids as
//!   far as they were scrolled, item details, seasons, episodes), shown immediately and then
//!   refreshed in the background (stale-while-revalidate).
//! - `images/<blake3(url)>`: downloaded image bytes, keyed by URL — which carries the image's
//!   tag, so a changed image is a new URL. Least recently used files go past the size cap.
//!
//! On the web the API cache lives in `localStorage` (small JSON, the same stale-while-revalidate
//! behaviour) and images aren't stored at all: the browser's HTTP cache and `ImageCache::url`'s
//! own decoded cache do that job without a size-managed copy in JS storage.

use serde::{Serialize, de::DeserializeOwned};
#[cfg(not(target_arch = "wasm32"))]
use std::path::{Path, PathBuf};

/// Images kept on disk at most (oldest-used go first).
#[cfg(not(target_arch = "wasm32"))]
const IMAGE_CAP_BYTES: u64 = 400 * 1024 * 1024;

#[cfg(not(target_arch = "wasm32"))]
fn support() -> PathBuf { crate::paths::storage_root() }

/// One server+user's API cache.
#[derive(Clone)]
pub struct Store {
    #[cfg(not(target_arch = "wasm32"))]
    dir: PathBuf,
    #[cfg(target_arch = "wasm32")]
    ns: String,
}

impl Store {
    pub fn new(server: &str, user_id: &str) -> Store {
        let id = blake3::hash(format!("{server}\n{user_id}").as_bytes()).to_hex();
        #[cfg(not(target_arch = "wasm32"))]
        {
            Store { dir: support().join("cache").join(&id[..16]) }
        }
        #[cfg(target_arch = "wasm32")]
        {
            Store { ns: format!("cache/{}", &id[..16]) }
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn path(&self, key: &str) -> PathBuf {
        let safe: String = key.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' { c } else { '_' }).collect();
        self.dir.join(format!("{safe}.json"))
    }

    #[cfg(target_arch = "wasm32")]
    fn key(&self, key: &str) -> String {
        let safe: String = key.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' { c } else { '_' }).collect();
        format!("{}/{safe}.json", self.ns)
    }

    pub fn read<T: DeserializeOwned>(&self, key: &str) -> Option<T> {
        #[cfg(not(target_arch = "wasm32"))]
        {
            serde_json::from_slice(&std::fs::read(self.path(key)).ok()?).ok()
        }
        #[cfg(target_arch = "wasm32")]
        {
            serde_json::from_slice(&crate::store::read(&self.key(key))?).ok()
        }
    }

    /// Writes atomically on disk (temp file, then rename) so a crash never leaves half a file.
    pub fn write<T: Serialize>(&self, key: &str, value: &T) {
        let Ok(bytes) = serde_json::to_vec(value) else { return };
        #[cfg(not(target_arch = "wasm32"))]
        {
            let path = self.path(key);
            let _ = std::fs::create_dir_all(&self.dir);
            let tmp = path.with_extension(format!("tmp{}", std::process::id()));
            if std::fs::write(&tmp, bytes).is_ok() { let _ = std::fs::rename(tmp, path); }
        }
        #[cfg(target_arch = "wasm32")]
        {
            crate::store::write(&self.key(key), &bytes);
        }
    }

    /// Forgets a cached answer (used when a mutation makes a stale grid cache unsafe to show).
    #[cfg(not(target_arch = "wasm32"))]
    pub fn remove(&self, key: &str) {
        let _ = std::fs::remove_file(self.path(key));
    }

    #[cfg(target_arch = "wasm32")]
    pub fn remove(&self, key: &str) {
        crate::store::remove(&self.key(key));
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn image_path(url: &str) -> PathBuf {
    support().join("images").join(blake3::hash(url.as_bytes()).to_hex().as_str())
}

/// Cached bytes for `url`, marking the file used (its modified time orders eviction).
#[cfg(not(target_arch = "wasm32"))]
pub fn image_get(url: &str) -> Option<Vec<u8>> {
    let path = image_path(url);
    let bytes = std::fs::read(&path).ok()?;
    if let Ok(f) = std::fs::File::options().write(true).open(&path) {
        let _ = f.set_modified(std::time::SystemTime::now());
    }
    Some(bytes)
}

#[cfg(target_arch = "wasm32")]
pub fn image_get(_url: &str) -> Option<Vec<u8>> { None }

#[cfg(not(target_arch = "wasm32"))]
pub fn image_put(url: &str, bytes: &[u8]) {
    let path = image_path(url);
    let _ = std::fs::create_dir_all(path.parent().unwrap());
    let tmp = path.with_extension(format!("tmp{}", std::process::id()));
    if std::fs::write(&tmp, bytes).is_ok() { let _ = std::fs::rename(tmp, path); }
}

#[cfg(target_arch = "wasm32")]
pub fn image_put(_url: &str, _bytes: &[u8]) {}

/// Deletes least recently used images past the cap. Runs once per launch, off the UI thread.
#[cfg(not(target_arch = "wasm32"))]
pub fn trim_images() {
    let dir = support().join("images");
    let Ok(entries) = std::fs::read_dir(&dir) else { return };
    let mut files: Vec<(std::time::SystemTime, u64, PathBuf)> = entries.flatten().filter_map(|e| {
        let m = e.metadata().ok()?;
        Some((m.modified().ok()?, m.len(), e.path()))
    }).collect();
    let mut total: u64 = files.iter().map(|f| f.1).sum();
    if total <= IMAGE_CAP_BYTES { return; }
    files.sort_by_key(|f| f.0);
    for (_, len, path) in files {
        if total <= IMAGE_CAP_BYTES * 9 / 10 { break; }
        if std::fs::remove_file(Path::new(&path)).is_ok() { total -= len; }
    }
}

/// Deletes the API and image caches. The support directory's other files (`profiles.json`, the
/// downloads index) are not ours to clear: only the two cache folders go.
#[cfg(not(target_arch = "wasm32"))]
pub fn clear_disk() {
    let root = support();
    let _ = std::fs::remove_dir_all(root.join("cache"));
    let _ = std::fs::remove_dir_all(root.join("images"));
}

/// The web has no image cache on disk; the API cache is `cache/…` keys in `localStorage`.
#[cfg(target_arch = "wasm32")]
pub fn clear_disk() { crate::store::remove_prefix("cache/"); }
