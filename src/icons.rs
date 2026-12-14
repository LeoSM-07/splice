//! The glyphs rune-kit doesn't carry, drawn as rune-kit (and Crypt) draw theirs
//! (`rune_kit_core::glyphs`): a 16 point box, 1.25 point round strokes, open shapes, in the
//! element's colour. Search, chevrons, check and close come from rune-kit itself.

use rune::Icon;

pub use rune_kit_core::glyphs::{CHECK, CHEVRON_LEFT, SEARCH};
#[cfg(not(any(target_arch = "wasm32", target_os = "ios")))]
pub use rune_kit_core::glyphs::CLOSE;

macro_rules! icon {
    ($id:ident, $name:literal, $body:expr) => {
        pub static $id: Icon = Icon { name: $name, view: 16.0, body: $body };
    };
}

icon!(HOME, "splice-home", r#"<path d="M2.5 7.25L8 2.75L13.5 7.25V13.25H9.75V9.75H6.25V13.25H2.5Z" stroke="currentColor" stroke-width="1.25" fill="none" stroke-linejoin="round"/>"#);
icon!(FILM, "splice-film", r#"<rect x="2" y="2.5" width="12" height="11" rx="1.5" stroke="currentColor" stroke-width="1.25" fill="none"/><path d="M5 2.5V13.5M11 2.5V13.5M2 6H5M2 10H5M11 6H14M11 10H14" stroke="currentColor" stroke-width="1.25" fill="none"/>"#);
icon!(TV, "splice-tv", r#"<rect x="1.75" y="3.5" width="12.5" height="8.5" rx="1.5" stroke="currentColor" stroke-width="1.25" fill="none"/><path d="M5.5 14H10.5" stroke="currentColor" stroke-width="1.25" fill="none" stroke-linecap="round"/>"#);
icon!(PLAY, "splice-play", r#"<path d="M4.5 2.75L13 8L4.5 13.25Z" fill="currentColor" stroke="currentColor" stroke-width="1" stroke-linejoin="round"/>"#);
icon!(USER, "splice-user", r#"<circle cx="8" cy="5.5" r="2.75" stroke="currentColor" stroke-width="1.25" fill="none"/><path d="M2.75 13.75C3.5 11.25 5.5 10 8 10C10.5 10 12.5 11.25 13.25 13.75" stroke="currentColor" stroke-width="1.25" fill="none" stroke-linecap="round"/>"#);
icon!(REFRESH, "splice-refresh", r#"<path d="M13 8.25A5 5 0 1 1 11.35 4.5" stroke="currentColor" stroke-width="1.25" fill="none" stroke-linecap="round"/><path d="M11.75 1.75V4.75H8.75" stroke="currentColor" stroke-width="1.25" fill="none" stroke-linecap="round" stroke-linejoin="round"/>"#);
icon!(DOWNLOAD, "splice-download", r#"<path d="M8 2.25V10M4.75 6.75L8 10L11.25 6.75" stroke="currentColor" stroke-width="1.25" fill="none" stroke-linecap="round" stroke-linejoin="round"/><path d="M2.75 10.5V12.25C2.75 12.94 3.31 13.5 4 13.5H12C12.69 13.5 13.25 12.94 13.25 12.25V10.5" stroke="currentColor" stroke-width="1.25" fill="none" stroke-linecap="round"/>"#);
#[cfg(not(any(target_arch = "wasm32", target_os = "ios")))]
icon!(DOWNLOADED, "splice-downloaded", r#"<path d="M2.75 10.5V12.25C2.75 12.94 3.31 13.5 4 13.5H12C12.69 13.5 13.25 12.94 13.25 12.25V10.5" stroke="currentColor" stroke-width="1.25" fill="none" stroke-linecap="round"/><path d="M4.75 6.25L7.1 8.6L11.5 3.5" stroke="currentColor" stroke-width="1.25" fill="none" stroke-linecap="round" stroke-linejoin="round"/>"#);
icon!(TRASH, "splice-trash", r#"<path d="M2.75 4.25H13.25M6.25 4.25V2.75H9.75V4.25M4 4.25L4.75 13.25H11.25L12 4.25" stroke="currentColor" stroke-width="1.25" fill="none" stroke-linecap="round" stroke-linejoin="round"/><path d="M6.75 6.75V10.75M9.25 6.75V10.75" stroke="currentColor" stroke-width="1.25" fill="none" stroke-linecap="round"/>"#);
icon!(OFFLINE, "splice-offline", r#"<path d="M4.5 12.75H11.75C13.13 12.75 14.25 11.63 14.25 10.25C14.25 8.95 13.26 7.89 12 7.76C11.7 5.6 10 4 7.9 4C7.3 4 6.73 4.13 6.22 4.37M4.1 5.6C3.73 6.12 3.5 6.74 3.45 7.42C2.5 7.8 1.75 8.75 1.75 9.9C1.75 11.4 2.95 12.6 4.45 12.6" stroke="currentColor" stroke-width="1.25" fill="none" stroke-linecap="round" stroke-linejoin="round"/><path d="M2.25 2.25L13.75 13.75" stroke="currentColor" stroke-width="1.25" fill="none" stroke-linecap="round"/>"#);
#[cfg(not(any(target_arch = "wasm32", target_os = "ios")))]
icon!(PAUSE, "splice-pause", r#"<rect x="3.75" y="2.75" width="3" height="10.5" rx="0.75" fill="currentColor"/><rect x="9.25" y="2.75" width="3" height="10.5" rx="0.75" fill="currentColor"/>"#);
icon!(CHEVRON_DOWN, "splice-chevron-down", r#"<path d="M4.75 6.25L8 9.5L11.25 6.25" stroke="currentColor" stroke-width="1.25" fill="none" stroke-linecap="round" stroke-linejoin="round"/>"#);
icon!(SERVER, "splice-server", r#"<rect x="2.25" y="2.75" width="11.5" height="4.5" rx="1.25" stroke="currentColor" stroke-width="1.25" fill="none"/><rect x="2.25" y="8.75" width="11.5" height="4.5" rx="1.25" stroke="currentColor" stroke-width="1.25" fill="none"/><path d="M4.75 5H4.8M4.75 11H4.8" stroke="currentColor" stroke-width="1.4" fill="none" stroke-linecap="round"/>"#);
#[cfg(not(any(target_arch = "wasm32", target_os = "ios")))]
icon!(FOLDER, "splice-folder", r#"<path d="M2 5.25C2 4.56 2.56 4 3.25 4H6.1L7.6 5.5H12.75C13.44 5.5 14 6.06 14 6.75V11.25C14 11.94 13.44 12.5 12.75 12.5H3.25C2.56 12.5 2 11.94 2 11.25Z" stroke="currentColor" stroke-width="1.25" fill="none" stroke-linejoin="round"/>"#);
icon!(MORE, "splice-more", r#"<circle cx="3.25" cy="8" r="1.1" fill="currentColor"/><circle cx="8" cy="8" r="1.1" fill="currentColor"/><circle cx="12.75" cy="8" r="1.1" fill="currentColor"/>"#);
icon!(PENCIL, "splice-pencil", r#"<path d="M3 13L3.75 9.75L10.5 3L13 5.5L6.25 12.25L3 13Z" stroke="currentColor" stroke-width="1.25" fill="none" stroke-linejoin="round"/><path d="M9.5 4L12 6.5" stroke="currentColor" stroke-width="1.25" fill="none"/>"#);
icon!(STAR, "splice-star", r#"<path d="M8 2.1L9.7 6.25L14.18 6.59L10.76 9.5L11.82 13.86L8 11.5L4.18 13.86L5.24 9.5L1.82 6.59L6.3 6.25Z" stroke="currentColor" stroke-width="1.25" fill="none" stroke-linejoin="round"/>"#);
icon!(STAR_FILLED, "splice-star-filled", r#"<path d="M8 2.1L9.7 6.25L14.18 6.59L10.76 9.5L11.82 13.86L8 11.5L4.18 13.86L5.24 9.5L1.82 6.59L6.3 6.25Z" fill="currentColor" stroke="currentColor" stroke-width="1.25" stroke-linejoin="round"/>"#);
