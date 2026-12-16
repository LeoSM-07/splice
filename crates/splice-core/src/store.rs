//! Small persisted blobs (profiles, session, API cache): files under the support directory on
//! the desktop, `localStorage` in a browser. Tokens in `localStorage` are readable by any script
//! on the page; that's the usual web trade-off, and there is no better option without a server.

#[cfg(not(target_arch = "wasm32"))]
pub fn read(name: &str) -> Option<Vec<u8>> {
    std::fs::read(crate::paths::storage_root().join(name)).ok()
}

#[cfg(not(target_arch = "wasm32"))]
pub fn write(name: &str, bytes: &[u8]) {
    let path = crate::paths::storage_root().join(name);
    if let Some(dir) = path.parent() { let _ = std::fs::create_dir_all(dir); }
    let _ = std::fs::write(path, bytes);
}

#[cfg(not(target_arch = "wasm32"))]
pub fn remove(name: &str) { let _ = std::fs::remove_file(crate::paths::storage_root().join(name)); }

#[cfg(target_arch = "wasm32")]
fn local() -> Option<web_sys::Storage> {
    web_sys::window()?.local_storage().ok().flatten()
}

#[cfg(target_arch = "wasm32")]
fn key(name: &str) -> String { format!("splice:{name}") }

#[cfg(target_arch = "wasm32")]
pub fn read(name: &str) -> Option<Vec<u8>> {
    local()?.get_item(&key(name)).ok().flatten().map(String::into_bytes)
}

#[cfg(target_arch = "wasm32")]
pub fn write(name: &str, bytes: &[u8]) {
    if let Some(storage) = local() {
        let _ = storage.set_item(&key(name), &String::from_utf8_lossy(bytes));
    }
}

#[cfg(target_arch = "wasm32")]
pub fn remove(name: &str) {
    if let Some(storage) = local() { let _ = storage.remove_item(&key(name)); }
}

/// Removes every key under `prefix` (the web's stand-in for deleting a cache directory).
#[cfg(target_arch = "wasm32")]
pub fn remove_prefix(prefix: &str) {
    let Some(storage) = local() else { return };
    let full = key(prefix);
    let mut doomed = Vec::new();
    for i in 0..storage.length().unwrap_or(0) {
        if let Ok(Some(name)) = storage.key(i) && name.starts_with(&full) { doomed.push(name); }
    }
    for name in doomed { let _ = storage.remove_item(&name); }
}

#[cfg(not(target_arch = "wasm32"))]
#[allow(dead_code)]
pub fn remove_prefix(_prefix: &str) {}
