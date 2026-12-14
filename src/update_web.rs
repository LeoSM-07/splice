//! Update checks on the web and iOS: not applicable. The desktop updater verifies signed GitHub
//! release archives and swaps a macOS bundle; a page is updated by reloading it, and an App Store
//! build by the store. The palette row stays on the web, dimmed, saying no feed is configured.

use crate::State;
use rune::Tx;

#[derive(Clone, Debug, Default)]
pub enum Check {
    #[default]
    Idle,
}

#[derive(Default)]
pub struct Updates {
    pub state: Check,
}

impl Updates {
    /// The second line of the palette's "Check for Updates…" row.
    pub fn info(&self) -> String {
        if cfg!(target_os = "ios") { "Not available on iOS".into() } else { "Not available on the web".into() }
    }
}

pub fn enabled() -> bool { false }

pub fn check(_s: &mut State, _tx: &mut Tx) {}
