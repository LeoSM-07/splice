//! iOS has no Rune Picture-in-Picture control (AVKit's PiP is owned by the system player); these
//! stubs keep the shared menu/command code compiling on the legacy Rune iOS edition.

pub fn supported() -> bool { false }

pub fn toggle(_s: &mut crate::State, _tx: &mut rune::Tx) {}
