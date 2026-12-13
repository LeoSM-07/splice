//! The glyphs rune-kit doesn't carry, drawn as rune-kit (and Crypt) draw theirs
//! (`rune_kit_core::glyphs`): a 16 point box, 1.25 point round strokes, open shapes, in the
//! element's colour. Search, chevrons, check and close come from rune-kit itself.

use rune::Icon;

pub use rune_kit_core::glyphs::{CHECK, CHEVRON_LEFT, SEARCH};

macro_rules! icon {
    ($id:ident, $name:literal, $body:expr) => {
        pub static $id: Icon = Icon { name: $name, view: 16.0, body: $body };
    };
}

icon!(HOME, "playa-home", r#"<path d="M2.5 7.25L8 2.75L13.5 7.25V13.25H9.75V9.75H6.25V13.25H2.5Z" stroke="currentColor" stroke-width="1.25" fill="none" stroke-linejoin="round"/>"#);
icon!(FILM, "playa-film", r#"<rect x="2" y="2.5" width="12" height="11" rx="1.5" stroke="currentColor" stroke-width="1.25" fill="none"/><path d="M5 2.5V13.5M11 2.5V13.5M2 6H5M2 10H5M11 6H14M11 10H14" stroke="currentColor" stroke-width="1.25" fill="none"/>"#);
icon!(TV, "playa-tv", r#"<rect x="1.75" y="3.5" width="12.5" height="8.5" rx="1.5" stroke="currentColor" stroke-width="1.25" fill="none"/><path d="M5.5 14H10.5" stroke="currentColor" stroke-width="1.25" fill="none" stroke-linecap="round"/>"#);
icon!(PLAY, "playa-play", r#"<path d="M4.5 2.75L13 8L4.5 13.25Z" fill="currentColor" stroke="currentColor" stroke-width="1" stroke-linejoin="round"/>"#);
icon!(PAUSE, "playa-pause", r#"<rect x="3.75" y="2.75" width="3" height="10.5" rx="0.75" fill="currentColor"/><rect x="9.25" y="2.75" width="3" height="10.5" rx="0.75" fill="currentColor"/>"#);
icon!(SKIP_BACK, "playa-skip-back", r#"<path d="M3 8A5 5 0 1 0 4.6 4.35" stroke="currentColor" stroke-width="1.25" fill="none" stroke-linecap="round"/><path d="M4.25 1.75V4.75H7.25" stroke="currentColor" stroke-width="1.25" fill="none" stroke-linecap="round" stroke-linejoin="round"/>"#);
icon!(SKIP_FORWARD, "playa-skip-forward", r#"<path d="M13 8A5 5 0 1 1 11.4 4.35" stroke="currentColor" stroke-width="1.25" fill="none" stroke-linecap="round"/><path d="M11.75 1.75V4.75H8.75" stroke="currentColor" stroke-width="1.25" fill="none" stroke-linecap="round" stroke-linejoin="round"/>"#);
icon!(VOLUME, "playa-volume", r#"<path d="M2.5 6H5L8.5 3V13L5 10H2.5Z" stroke="currentColor" stroke-width="1.25" fill="none" stroke-linejoin="round"/><path d="M10.75 5.75C11.4 6.35 11.75 7.15 11.75 8C11.75 8.85 11.4 9.65 10.75 10.25M12.5 3.75C13.6 4.85 14.25 6.35 14.25 8C14.25 9.65 13.6 11.15 12.5 12.25" stroke="currentColor" stroke-width="1.25" fill="none" stroke-linecap="round"/>"#);
icon!(MUTED, "playa-muted", r#"<path d="M2.5 6H5L8.5 3V13L5 10H2.5Z" stroke="currentColor" stroke-width="1.25" fill="none" stroke-linejoin="round"/><path d="M11 6L14 9M14 6L11 9" stroke="currentColor" stroke-width="1.25" fill="none" stroke-linecap="round"/>"#);
icon!(SUBTITLES, "playa-subtitles", r#"<rect x="1.75" y="3" width="12.5" height="10" rx="1.75" stroke="currentColor" stroke-width="1.25" fill="none"/><path d="M4.5 9.75H8M9.75 9.75H11.5M4.5 7H6.25M8 7H11.5" stroke="currentColor" stroke-width="1.25" fill="none" stroke-linecap="round"/>"#);
icon!(AUDIO, "playa-audio", r#"<path d="M2.75 9.5V8A5.25 5.25 0 0 1 13.25 8V9.5" stroke="currentColor" stroke-width="1.25" fill="none" stroke-linecap="round"/><rect x="2.25" y="9" width="3" height="4.5" rx="1" stroke="currentColor" stroke-width="1.25" fill="none"/><rect x="10.75" y="9" width="3" height="4.5" rx="1" stroke="currentColor" stroke-width="1.25" fill="none"/>"#);
icon!(SPEED, "playa-speed", r#"<path d="M2.25 11.5A6 6 0 1 1 13.75 11.5" stroke="currentColor" stroke-width="1.25" fill="none" stroke-linecap="round"/><path d="M8 9.5L10.75 6" stroke="currentColor" stroke-width="1.25" fill="none" stroke-linecap="round"/><circle cx="8" cy="9.75" r="1.1" fill="currentColor"/>"#);
icon!(EXPAND, "playa-expand", r#"<path d="M2.5 6V2.5H6M10 2.5H13.5V6M13.5 10V13.5H10M6 13.5H2.5V10" stroke="currentColor" stroke-width="1.25" fill="none" stroke-linecap="round" stroke-linejoin="round"/>"#);
icon!(SHRINK, "playa-shrink", r#"<path d="M6 2.5V6H2.5M13.5 6H10V2.5M10 13.5V10H13.5M2.5 10H6V13.5" stroke="currentColor" stroke-width="1.25" fill="none" stroke-linecap="round" stroke-linejoin="round"/>"#);
icon!(USER, "playa-user", r#"<circle cx="8" cy="5.5" r="2.75" stroke="currentColor" stroke-width="1.25" fill="none"/><path d="M2.75 13.75C3.5 11.25 5.5 10 8 10C10.5 10 12.5 11.25 13.25 13.75" stroke="currentColor" stroke-width="1.25" fill="none" stroke-linecap="round"/>"#);
icon!(REFRESH, "playa-refresh", r#"<path d="M13 8.25A5 5 0 1 1 11.35 4.5" stroke="currentColor" stroke-width="1.25" fill="none" stroke-linecap="round"/><path d="M11.75 1.75V4.75H8.75" stroke="currentColor" stroke-width="1.25" fill="none" stroke-linecap="round" stroke-linejoin="round"/>"#);
