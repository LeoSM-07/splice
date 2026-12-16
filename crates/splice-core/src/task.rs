//! Runs work off the UI thread, the same way on every target: a native thread on the desktop,
//! a `rune::task` on the web (where `std::thread` panics). On the web the task runs on a JSPI
//! fiber, so blocking-looking request code can wait on `fetch` without stopping frames.

/// Runs `work` away from the UI thread and returns whether it could be started.
pub fn spawn(name: &str, work: impl FnOnce() + Send + 'static) -> bool {
    #[cfg(not(target_arch = "wasm32"))]
    {
        std::thread::Builder::new().name(name.into()).spawn(work).is_ok()
    }
    #[cfg(target_arch = "wasm32")]
    {
        rune_core::task::spawn(name, work).is_ok()
    }
}
