//! Native entry point. The app itself lives in `lib.rs`; the web build (`wasm32`) enters through
//! the exported `start()` there instead.
fn main() { playa_rune::start(); }
