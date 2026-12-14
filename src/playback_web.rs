//! Playback on the web and iOS: video is outside these editions' first pass, so the player's
//! state type stays (the browse view is built around it) but pressing Play/Resume only shows a
//! notice. The native player (`playback.rs`, libmpv, `player_view` and `player_api`) is compiled
//! out on wasm and iOS.

use crate::State;
use rune::{KeyEvent, Tx};

/// A playing item. Nothing constructs one on the web yet; the field stays so the page is laid
/// out and the player code can land later without reshaping `State`.
pub struct Playing;

pub fn play(s: &mut State, _item_id: String, _title: String, _subtitle: String, _resume: f64) {
    crate::toast::no_video(s);
}

pub fn stop(_s: &mut State, _tx: Option<&mut Tx>) {}

pub fn poke(_s: &mut State) {}

/// The native player retires its speed pill here; the web has no player, so there is nothing to
/// expire and no wake to ask for.
pub fn tick(_s: &mut State, _tx: &mut Tx) -> bool { false }

pub fn set_track(_s: &mut State, _kind: &str, _id: &str) {}

pub fn on_key(_s: &mut State, _ev: &KeyEvent, _tx: &mut Tx) -> bool { false }

pub fn clock(secs: f64) -> String {
    let t = secs.max(0.0) as u64;
    if t >= 3600 { format!("{}:{:02}:{:02}", t / 3600, t / 60 % 60, t % 60) } else { format!("{}:{:02}", t / 60, t % 60) }
}
