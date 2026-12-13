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
icon!(USER, "playa-user", r#"<circle cx="8" cy="5.5" r="2.75" stroke="currentColor" stroke-width="1.25" fill="none"/><path d="M2.75 13.75C3.5 11.25 5.5 10 8 10C10.5 10 12.5 11.25 13.25 13.75" stroke="currentColor" stroke-width="1.25" fill="none" stroke-linecap="round"/>"#);
icon!(REFRESH, "playa-refresh", r#"<path d="M13 8.25A5 5 0 1 1 11.35 4.5" stroke="currentColor" stroke-width="1.25" fill="none" stroke-linecap="round"/><path d="M11.75 1.75V4.75H8.75" stroke="currentColor" stroke-width="1.25" fill="none" stroke-linecap="round" stroke-linejoin="round"/>"#);
