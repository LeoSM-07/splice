//! Update checks on the web: not applicable. The desktop updater verifies signed GitHub release
//! archives and swaps a macOS bundle; a page is updated by reloading it. The palette row stays,
//! dimmed, saying no feed is configured.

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
    pub fn info(&self) -> String { "Not available on the web".into() }
}

pub fn enabled() -> bool { false }

pub fn check(_s: &mut State, _tx: &mut Tx) {}
