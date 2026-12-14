//! Native entry point. The app itself lives in `lib.rs`; the web build (`wasm32`) enters through
//! the exported `start()` there instead, so this binary is empty for wasm.
fn main() {
    #[cfg(not(target_arch = "wasm32"))]
    playa_rune::start();
}
