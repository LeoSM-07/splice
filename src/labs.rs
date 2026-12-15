//! Labs: experimental features behind per-installation flags.
//!
//! Flags are stored in `labs.json` next to `profiles.json` (a file under the support directory on
//! the desktop/iOS, `localStorage` on the web) and loaded into [`State`] at startup. All labs are
//! off by default. `SPLICE_LABS=all` or `SPLICE_LABS=skip-segments,trickplay` forces labs on for
//! headless scenes and tests regardless of what was saved.

use crate::State;

const KEY: &str = "labs";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Lab { SkipSegments, SmartDownloads, SeriesChoices, Trickplay, AudioModes, SleepTimer }

impl Lab {
    pub const ALL: [Lab; 6] = [
        Lab::SkipSegments,
        Lab::SmartDownloads,
        Lab::SeriesChoices,
        Lab::Trickplay,
        Lab::AudioModes,
        Lab::SleepTimer,
    ];

    /// Stable persisted key.
    pub fn id(self) -> &'static str {
        match self {
            Lab::SkipSegments => "skip-segments",
            Lab::SmartDownloads => "smart-downloads",
            Lab::SeriesChoices => "series-choices",
            Lab::Trickplay => "trickplay",
            Lab::AudioModes => "audio-modes",
            Lab::SleepTimer => "sleep-timer",
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Lab::SkipSegments => "Skip intros and credits",
            Lab::SmartDownloads => "Smart downloads",
            Lab::SeriesChoices => "Remember choices per show",
            Lab::Trickplay => "Scrub previews and chapters",
            Lab::AudioModes => "Dialogue boost and night mode",
            Lab::SleepTimer => "Sleep timer",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            Lab::SkipSegments => "Skip intros, recaps and credits using your server's markers, and start the next episode when the credits roll.",
            Lab::SmartDownloads => "Keep the next few episodes of shows you're watching downloaded and remove watched ones. Includes a travel mode that fills a size you choose.",
            Lab::SeriesChoices => "Keep your audio language, subtitles and speed for every episode of a show.",
            Lab::Trickplay => "Show thumbnails while scrubbing, and chapter marks you can jump between.",
            Lab::AudioModes => "Make voices clearer and loud scenes quieter.",
            Lab::SleepTimer => "Choose a duration in the player's settings menu, and playback fades out and pauses when it runs out.",
        }
    }

    /// False where a lab can't work (platform); hidden in UI.
    pub fn available(self) -> bool {
        let native_desktop = !cfg!(any(target_arch = "wasm32", target_os = "ios"));
        let has_web = cfg!(target_arch = "wasm32");
        match self {
            Lab::SkipSegments | Lab::SeriesChoices | Lab::Trickplay => native_desktop || has_web,
            Lab::SmartDownloads => native_desktop,
            Lab::AudioModes | Lab::SleepTimer => native_desktop || has_web,
        }
    }

    fn from_id(id: &str) -> Option<Lab> {
        Lab::ALL.into_iter().find(|lab| lab.id() == id)
    }
}

/// The persisted flags, loaded at startup. Env-forced labs are folded in here as well as checked
/// by [`enabled`], so a headless run sees them on without having to save them.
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
    let on = on && lab.available();
    s.labs.set(lab, on);
    match lab {
        Lab::Trickplay if on => crate::trickplay::refresh_server_hint(s),
        Lab::Trickplay => {
            s.settings.trickplay_hint = None;
            #[cfg(not(any(target_arch = "wasm32", target_os = "ios")))]
            crate::local_trickplay::cancel();
        }
        Lab::SkipSegments if on => crate::skip_segments::refresh_server_hint(s),
        Lab::SkipSegments => s.settings.skip_hint = None,
        Lab::SleepTimer if !on => {
            #[cfg(not(target_os = "ios"))]
            crate::playback::clear_sleep(s);
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn persistence_round_trip() {
        let saved = Labs { on: vec![Lab::Trickplay] };
        let bytes = saved.encode();
        let loaded = Labs::decode(&String::from_utf8_lossy(&bytes));
        assert_eq!(loaded, vec![Lab::Trickplay]);
        let empty = Labs::decode("[]");
        assert!(empty.is_empty());
        assert!(Labs::decode("not json").is_empty());
        assert_eq!(parse_env("all"), Lab::ALL.to_vec());
        assert_eq!(parse_env("skip-segments, trickplay"), vec![Lab::SkipSegments, Lab::Trickplay]);
    }

    #[test]
    fn ids_are_unique_and_round_trip() {
        for lab in Lab::ALL {
            assert_eq!(Lab::from_id(lab.id()), Some(lab));
        }
    }
}
