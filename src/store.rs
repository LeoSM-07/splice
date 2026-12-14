//! Small persisted blobs (profiles, session, API cache): files under the support directory on
//! the desktop, `localStorage` in a browser. Tokens in `localStorage` are readable by any script
//! on the page; that's the usual web trade-off, and there is no better option without a server.

#[cfg(not(target_arch = "wasm32"))]
pub fn read(name: &str) -> Option<Vec<u8>> {
    std::fs::read(crate::api::support_dir().join(name)).ok()
}

#[cfg(not(target_arch = "wasm32"))]
pub fn write(name: &str, bytes: &[u8]) {
    let path = crate::api::support_dir().join(name);
    if let Some(dir) = path.parent() { let _ = std::fs::create_dir_all(dir); }
    let _ = std::fs::write(path, bytes);
}

#[cfg(not(target_arch = "wasm32"))]
pub fn remove(name: &str) { let _ = std::fs::remove_file(crate::api::support_dir().join(name)); }

#[cfg(target_arch = "wasm32")]
fn local() -> Option<web_sys::Storage> {
    web_sys::window()?.local_storage().ok().flatten()
}

#[cfg(target_arch = "wasm32")]
fn key(name: &str) -> String { format!("playa-rune:{name}") }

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
