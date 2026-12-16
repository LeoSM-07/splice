//! Image bytes and placeholders for clients that draw their own images.
//!
//! `fetch_image` reads the disk cache first, then downloads through the core HTTP layer and
//! writes the blob back to the cache (the same path the desktop image pool uses). The cache
//! root is the injected storage root; on the web the cache is a no-op and the browser's HTTP
//! cache handles repeats. `decode_blurhash` turns a Jellyfin BlurHash string into RGBA bytes for
//! immediate placeholder drawing on iOS/tvOS or any other client.

/// Cached bytes for `url`, without touching the network.
pub fn cached_image(url: &str) -> Option<Vec<u8>> {
    crate::cache::image_get(url)
}

/// Fetch an image URL through the disk cache: cache hit, else HTTP GET + cache write.
pub fn fetch_image(url: &str) -> Result<Vec<u8>, String> {
    if let Some(bytes) = crate::cache::image_get(url) {
        return Ok(bytes);
    }
    let bytes = crate::api::bytes(url)?;
    crate::cache::image_put(url, &bytes);
    Ok(bytes)
}

/// Decode a BlurHash placeholder to tightly packed RGBA8888 bytes (`width * height * 4`).
pub fn decode_blurhash(hash: &str, width: u32, height: u32) -> Result<Vec<u8>, String> {
    if width == 0 || height == 0 || width > 4096 || height > 4096 {
        return Err("BlurHash size out of range.".into());
    }
    blurhash::decode(hash, width, height, 1.0).map_err(|e| e.to_string())
}

/// Trim the on-disk image cache to its LRU cap (no-op on the web).
pub fn trim_cache() {
    #[cfg(not(target_arch = "wasm32"))]
    crate::cache::trim_images();
}
