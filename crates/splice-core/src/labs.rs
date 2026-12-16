//! Labs: experimental features behind per-installation flags.
//!
//! Flags are stored in `labs.json` next to `profiles.json` (a file under the support directory on
//! the desktop/iOS, `localStorage` on the web) and loaded into [`State`] at startup. Labs are off
//! by default, except Server administration which is on until turned off.
//! `SPLICE_LABS=all` or `SPLICE_LABS=smart-downloads` forces labs on for headless scenes and tests
//! regardless of what was saved.
//!
//! Most of the original labs have been promoted to ordinary settings (Playback, Subtitles &
//! Audio). Their old ids are kept in `labs.json` harmlessly, and [`legacy_on`] lets the new
//! preference fields pick up the old value on first read so an enabled lab stays enabled.

const KEY: &str = "labs";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Lab { UpNext, SmartDownloads, SubtitleSearch, WatchStats, PictureInPicture, ServerAdmin }

impl Lab {
    pub const ALL: [Lab; 6] = [Lab::UpNext, Lab::SmartDownloads, Lab::SubtitleSearch, Lab::WatchStats, Lab::PictureInPicture, Lab::ServerAdmin];

    /// Stable persisted key.
    pub fn id(self) -> &'static str {
        match self {
            Lab::UpNext => "up-next",
            Lab::SmartDownloads => "smart-downloads",
            Lab::SubtitleSearch => "subtitle-search",
            Lab::WatchStats => "watch-stats",
            Lab::PictureInPicture => "picture-in-picture",
            Lab::ServerAdmin => "server-admin",
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Lab::UpNext => "Up Next card",
            Lab::SmartDownloads => "Smart downloads",
            Lab::SubtitleSearch => "Subtitle search",
            Lab::WatchStats => "Watch stats",
            Lab::PictureInPicture => "Picture in Picture",
            Lab::ServerAdmin => "Server administration",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            Lab::UpNext => "When an episode reaches its credits, show a small Up next card for the next episode.",
            Lab::SmartDownloads => "Keep the next few episodes of shows you're watching downloaded and remove watched ones. Includes a travel mode that fills a size you choose.",
            Lab::SubtitleSearch => "Search online subtitle providers from the player and add a subtitle without leaving playback.",
            Lab::WatchStats => "A quiet page of hours watched, top shows and genres, and your longest binge. Records sessions on this device and estimates the rest from Jellyfin's history.",
            Lab::PictureInPicture => "Pop the video into a floating Picture in Picture window and keep browsing or use other apps while it plays.",
            Lab::ServerAdmin => "Manage your Jellyfin server from Splice's settings.",
        }
    }

    /// A short setup note shown once the lab is on, when the feature depends on the server.
    #[allow(dead_code)]
    pub fn hint(self) -> Option<&'static str> {
        match self {
            Lab::UpNext | Lab::SmartDownloads | Lab::SubtitleSearch | Lab::WatchStats | Lab::PictureInPicture | Lab::ServerAdmin => None,
        }
    }

    /// False where a lab can't work (platform); hidden in UI.
    pub fn available(self) -> bool {
        let native_desktop = !cfg!(any(target_arch = "wasm32", target_os = "ios"));
        let has_web = cfg!(target_arch = "wasm32");
        match self {
            Lab::UpNext => native_desktop || has_web,
            Lab::SmartDownloads => native_desktop,
            Lab::SubtitleSearch => !cfg!(target_os = "ios"),
            Lab::WatchStats => native_desktop || has_web,
            Lab::PictureInPicture => cfg!(any(target_os = "macos", target_arch = "wasm32")),
            Lab::ServerAdmin => !cfg!(target_os = "ios"),
        }
    }

    /// Labs that are on until the user turns them off.
    pub fn default_on(self) -> bool {
        matches!(self, Lab::ServerAdmin)
    }

    fn off_marker(self) -> String { format!("!{}", self.id()) }

    fn from_id(id: &str) -> Option<Lab> {
        Lab::ALL.into_iter().find(|lab| lab.id() == id)
    }
}

/// The persisted flags, loaded at startup. Env-forced labs are folded in here as well as checked
/// by [`enabled`], so a headless run sees them on without having to save them. `raw` keeps every
/// id read from disk (including promoted legacy ids) so rewriting the file never drops them.
#[derive(Clone, Debug, Default)]
pub struct Labs {
    on: Vec<Lab>,
    raw: Vec<String>,
}

impl Labs {
    pub fn load() -> Self {
        let raw = crate::store::read(KEY)
            .map(|bytes| decode_raw(&String::from_utf8_lossy(&bytes)))
            .unwrap_or_default();
        let mut on: Vec<Lab> = raw.iter().filter_map(|id| Lab::from_id(id)).collect();
        for lab in Lab::ALL {
            let off = lab.off_marker();
            if lab.default_on() && !raw.iter().any(|x| x == &off) && !on.contains(&lab) { on.push(lab); }
        }
        for lab in env_forced() {
            if !on.contains(&lab) { on.push(lab); }
        }
        Labs { on, raw }
    }

    fn encode(&self) -> Vec<u8> {
        serde_json::to_vec_pretty(&self.raw).unwrap_or_default()
    }

    pub fn is_on(&self, lab: Lab) -> bool { self.on.contains(&lab) }

    pub fn set(&mut self, lab: Lab, on: bool) {
        let has = self.on.contains(&lab);
        if on && !has { self.on.push(lab); }
        if !on && has { self.on.retain(|l| *l != lab); }
        let id = lab.id();
        let off = lab.off_marker();
        if on && !self.raw.iter().any(|x| x == id) { self.raw.push(id.to_string()); }
        if on { self.raw.retain(|x| x != &off); }
        if !on { self.raw.retain(|x| x != id); }
        if !on && lab.default_on() && !self.raw.iter().any(|x| x == &off) { self.raw.push(off); }
        crate::store::write(KEY, &self.encode());
    }
}

fn decode_raw(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    if let Ok(ids) = serde_json::from_str::<Vec<String>>(text) {
        for id in ids {
            if !out.contains(&id) { out.push(id); }
        }
    }
    out
}

/// Whether a feature that used to be a lab was enabled in the saved `labs.json` or through
/// `SPLICE_LABS`. New preferences use this once when their own value has never been saved.
pub fn legacy_on(id: &str) -> bool {
    if legacy_env(id) { return true; }
    crate::store::read(KEY)
        .map(|bytes| decode_raw(&String::from_utf8_lossy(&bytes)).iter().any(|x| x == id))
        .unwrap_or(false)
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

fn legacy_env(id: &str) -> bool {
    let Some(raw) = std::env::var_os("SPLICE_LABS") else { return false };
    raw.to_string_lossy().split(',').map(str::trim)
        .any(|part| part.eq_ignore_ascii_case("all") || part == id)
}

/// Whether a lab is forced on by `SPLICE_LABS` (used by the Rune shell's `labs::enabled`).
pub fn forced_on(lab: Lab) -> bool {
    let Some(raw) = std::env::var_os("SPLICE_LABS") else { return false };
    parse_env(&raw.to_string_lossy()).contains(&lab)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn persistence_round_trip() {
        let mut saved = Labs { on: vec![Lab::SmartDownloads], raw: vec!["smart-downloads".into(), "trickplay".into()] };
        saved.set(Lab::SmartDownloads, true);
        let raw = decode_raw(&String::from_utf8_lossy(&saved.encode()));
        assert_eq!(raw, vec!["smart-downloads", "trickplay"]);
        assert!(raw.iter().any(|x| x == Lab::SmartDownloads.id()));
        assert!(decode_raw("not json").is_empty());
        assert_eq!(parse_env("all"), Lab::ALL.to_vec());
        assert_eq!(parse_env("smart-downloads, sleep-timer"), vec![Lab::SmartDownloads]);
    }

    #[test]
    fn ids_are_unique_and_round_trip() {
        for lab in Lab::ALL {
            assert_eq!(Lab::from_id(lab.id()), Some(lab));
        }
    }
}
