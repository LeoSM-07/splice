//! What's kept on disk so a launch shows the last-seen library at once:
//!
//! - `cache/<server+user>/<key>.json`: API answers (home rows, user views, library grids as
//!   far as they were scrolled, item details, seasons, episodes), shown immediately and then
//!   refreshed in the background (stale-while-revalidate).
//! - `images/<blake3(url)>`: downloaded image bytes, keyed by URL — which carries the image's
//!   tag, so a changed image is a new URL. Least recently used files go past the size cap.

use serde::{Serialize, de::DeserializeOwned};
use std::path::{Path, PathBuf};

/// Images kept on disk at most (oldest-used go first).
const IMAGE_CAP_BYTES: u64 = 400 * 1024 * 1024;

fn support() -> PathBuf { crate::api::support_dir() }

/// One server+user's API cache.
#[derive(Clone)]
pub struct Store { dir: PathBuf }

impl Store {
    pub fn new(server: &str, user_id: &str) -> Store {
        let id = blake3::hash(format!("{server}\n{user_id}").as_bytes()).to_hex();
        Store { dir: support().join("cache").join(&id[..16]) }
    }

    fn path(&self, key: &str) -> PathBuf {
        let safe: String = key.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' { c } else { '_' }).collect();
        self.dir.join(format!("{safe}.json"))
    }

    pub fn read<T: DeserializeOwned>(&self, key: &str) -> Option<T> {
        serde_json::from_slice(&std::fs::read(self.path(key)).ok()?).ok()
    }

    /// Writes atomically (temp file, then rename), so a crash never leaves half a file.
    pub fn write<T: Serialize>(&self, key: &str, value: &T) {
        let Ok(bytes) = serde_json::to_vec(value) else { return };
        let path = self.path(key);
        let _ = std::fs::create_dir_all(&self.dir);
        let tmp = path.with_extension(format!("tmp{}", std::process::id()));
        if std::fs::write(&tmp, bytes).is_ok() { let _ = std::fs::rename(tmp, path); }
    }
}

fn image_path(url: &str) -> PathBuf {
    support().join("images").join(blake3::hash(url.as_bytes()).to_hex().as_str())
}

/// Cached bytes for `url`, marking the file used (its modified time orders eviction).
pub fn image_get(url: &str) -> Option<Vec<u8>> {
    let path = image_path(url);
    let bytes = std::fs::read(&path).ok()?;
    if let Ok(f) = std::fs::File::options().write(true).open(&path) {
        let _ = f.set_modified(std::time::SystemTime::now());
    }
    Some(bytes)
}

pub fn image_put(url: &str, bytes: &[u8]) {
    let path = image_path(url);
    let _ = std::fs::create_dir_all(path.parent().unwrap());
    let tmp = path.with_extension(format!("tmp{}", std::process::id()));
    if std::fs::write(&tmp, bytes).is_ok() { let _ = std::fs::rename(tmp, path); }
}

/// Deletes least recently used images past the cap. Runs once per launch, off the UI thread.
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
