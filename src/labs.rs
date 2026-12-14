//! Labs: experimental features that are off by default and turned on in Settings > Labs.
//!
//! NOTE(agent/smart-downloads): placeholder until agent/labs-infra merges; same API
//! (`enabled(s, Lab::SmartDownloads)`) and the same `SPLICE_LABS` override (`smart-downloads` or
//! `all`). Replace this file with the shared labs module when the branch lands.

use crate::State;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lab {
    SmartDownloads,
}

fn id(lab: Lab) -> &'static str {
    match lab {
        Lab::SmartDownloads => "smart-downloads",
    }
}

/// Whether a lab is on for this profile / process. `SPLICE_LABS` (comma separated ids or `all`)
/// forces one on for development and headless runs.
pub fn enabled(_s: &State, lab: Lab) -> bool {
    let want = id(lab);
    let Ok(v) = std::env::var("SPLICE_LABS") else { return false };
    v.split(',').map(str::trim).any(|p| p == "all" || p.eq_ignore_ascii_case(want))
}
