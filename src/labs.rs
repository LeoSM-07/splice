//! Labs: experimental features behind per-installation flags.
//!
//! Placeholder while `agent/labs-infra` lands: same API shape (`Lab`, `Labs`, `enabled`, `set`)
//! so the series-choices feature can call `crate::labs::enabled(s, Lab::SeriesChoices)`. Replace
//! this file with the branch's module on merge (adding `SeriesChoices` there if it isn't listed).

use crate::State;

const KEY: &str = "labs";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Lab { SeriesChoices }

impl Lab {
    pub const ALL: [Lab; 1] = [Lab::SeriesChoices];

    /// Stable persisted key.
    pub fn id(self) -> &'static str {
        match self {
            Lab::SeriesChoices => "series-choices",
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Lab::SeriesChoices => "Remember choices per show",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            Lab::SeriesChoices => "Remember audio language, subtitles and playback speed per series, and apply them to every episode.",
        }
    }

    pub fn available(self) -> bool { true }

    fn from_id(id: &str) -> Option<Lab> {
        Self::ALL.into_iter().find(|lab| lab.id() == id)
    }
}

#[derive(Clone, Debug, Default)]
pub struct Labs {
    on: Vec<Lab>,
}

impl Labs {
    pub fn load() -> Self {
        let mut on = crate::store::read(KEY)
            .map(|bytes| Self::decode(&String::from_utf8_lossy(&bytes)))
            .unwrap_or_default();
        for lab in env_forced() {
            if !on.contains(&lab) { on.push(lab); }
        }
        Labs { on }
    }

    fn decode(text: &str) -> Vec<Lab> {
        serde_json::from_str::<Vec<String>>(text)
            .unwrap_or_default()
            .iter()
            .filter_map(|id| Lab::from_id(id))
            .collect()
    }

    fn encode(&self) -> Vec<u8> {
        let ids: Vec<&str> = self.on.iter().map(|lab| lab.id()).collect();
        serde_json::to_vec_pretty(&ids).unwrap_or_default()
    }

    pub fn is_on(&self, lab: Lab) -> bool { self.on.contains(&lab) }

    pub fn set(&mut self, lab: Lab, on: bool) {
        let has = self.on.contains(&lab);
        if on && !has { self.on.push(lab); }
        if !on && has { self.on.retain(|l| *l != lab); }
        crate::store::write(KEY, &self.encode());
    }
}

/// Labs forced on through `SPLICE_LABS=all` or a comma-separated list of ids.
fn env_forced() -> Vec<Lab> {
    let Some(raw) = std::env::var_os("SPLICE_LABS") else { return Vec::new() };
    parse_env(&raw.to_string_lossy())
}

fn parse_env(raw: &str) -> Vec<Lab> {
    let mut out = Vec::new();
    for part in raw.split(',').map(str::trim) {
        let labs: Vec<Lab> = if part.eq_ignore_ascii_case("all") {
            Lab::ALL.to_vec()
        } else {
            Lab::from_id(part).into_iter().collect()
        };
        for lab in labs {
            if !out.contains(&lab) { out.push(lab); }
        }
    }
    out
}

fn forced_on(lab: Lab) -> bool {
    let Some(raw) = std::env::var_os("SPLICE_LABS") else { return false };
    parse_env(&raw.to_string_lossy()).contains(&lab)
}

pub fn enabled(s: &State, lab: Lab) -> bool {
    if !lab.available() { return false; }
    s.labs.is_on(lab) || forced_on(lab)
}

/// Turns a lab on or off and persists the change.
pub fn set(s: &mut State, lab: Lab, on: bool) {
    s.labs.set(lab, on && lab.available());
}
