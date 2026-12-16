//! Labs data model lives in `splice_core::labs`; the Rune shell keeps the State-backed
//! helpers (including the PiP lab hook).

pub use splice_core::labs::{Lab, Labs, legacy_on, forced_on};

use crate::State;

pub fn enabled(s: &State, lab: Lab) -> bool {
    if !lab.available() { return false; }
    s.labs.is_on(lab) || forced_on(lab)
}

/// Turns a lab on or off and persists the change.
pub fn set(s: &mut State, lab: Lab, on: bool) {
    s.labs.set(lab, on && lab.available());
    #[cfg(not(target_os = "ios"))]
    if lab == Lab::PictureInPicture && !on {
        crate::pip::on_lab_disabled(s);
    }
}
