//! Item-action provider registry: how features such as collections and playlists add rows to
//! cards, episode rows, detail menus and multi-selection menus.
//!
//! A provider is pure data: `rows` returns the popover rows to insert after the mark actions and
//! before Download; `pick` handles one of those row ids and returns `true` when it consumed it.
//! Providers live in `State::action_providers`, built by [`providers`]; a feature plugs in by
//! adding one entry there (or pushing onto the state during setup). Row `group` values are
//! relative to one another, so a change starts a new hairline group.
//!
//! Collections/playlists register their own pickers here (for example an "Add to collection…" /
//! "Add to playlist…" provider). The app ships no default providers.

use crate::card_menu::Target;
use crate::popover;
use crate::State;
use rune::Tx;

#[derive(Clone, Copy)]
pub struct Provider {
    /// A stable diagnostic name for this provider.
    pub name: &'static str,
    /// Rows to insert into an item menu for these targets.
    pub rows: fn(&State, &[Target]) -> Vec<popover::Item>,
    /// Runs a picked row id from [`Provider::rows`]. Return `true` if handled.
    pub pick: fn(&mut State, &[Target], &str, &mut Tx) -> bool,
}

/// The providers attached to every app state when it is created. Collections and playlists add
/// their provider here.
pub fn providers() -> Vec<Provider> {
    vec![Provider {
        name: "collections-playlists",
        rows: crate::media_lists::provider_rows,
        pick: crate::media_lists::provider_pick,
    }]
}

/// All provider rows for a menu acting on `targets`.
pub fn rows(s: &State, targets: &[Target]) -> Vec<popover::Item> {
    let mut out = Vec::new();
    for p in &s.action_providers {
        if targets.is_empty() { continue; }
        out.extend((p.rows)(s, targets));
    }
    out
}

/// Dispatches a picked row id to the providers in order; the first `true` wins.
pub fn pick(s: &mut State, targets: &[Target], id: &str, tx: &mut Tx) -> bool {
    let providers = s.action_providers.clone();
    for p in providers {
        if (p.pick)(s, targets, id, tx) { return true; }
    }
    false
}
