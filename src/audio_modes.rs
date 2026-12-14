//! Dialogue boost and night mode (Labs: [`crate::labs::Lab::AudioModes`]): the two audio
//! processing modes the player's settings menu can toggle, remembered globally in `player.json`.
//!
//! The platform players apply them differently:
//! - macOS (`mpv`): one runtime-changeable `lavfi` filter graph on mpv's `af` property, rebuilt
//!   from the two flags and the source's channel count ([`mpv_af`]).
//! - web: a Web Audio graph on the `<video>` element (compressor for night mode, peaking EQ for
//!   dialogue boost), driven from `playback_web.js`.
//! - iOS: hidden (the lab is unavailable).
//!
//! The filter chains live here as pure functions so they can be checked offline with ffmpeg
//! (`scripts/audio_modes_check.py`).

/// Which toggle was pressed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode { Dialogue, Night }

/// The two persisted flags.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Modes {
    pub dialogue: bool,
    pub night: bool,
}

impl Modes {
    pub fn any(self) -> bool { self.dialogue || self.night }
}

/// The pill's brief announcement after a toggle.
pub fn notice(mode: Mode, on: bool) -> &'static str {
    match (mode, on) {
        (Mode::Dialogue, true) => "Dialogue boost on",
        (Mode::Dialogue, false) => "Dialogue boost off",
        (Mode::Night, true) => "Night mode on",
        (Mode::Night, false) => "Night mode off",
    }
}

/// Night mode's mpv filters: a moderate compressor (10 ms attack / 300 ms release so speech and
/// music don't pump) into EBU R128 loudness normalisation capped at −2 dBTP. `aresample=48000`
/// brings loudnorm's internal 192 kHz back to a normal playback rate; mpv would resample anyway.
const NIGHT: &str =
    "acompressor=threshold=-24dB:ratio=4:attack=10:release=300:makeup=4,loudnorm=I=-20:TP=-2:LRA=7,aresample=48000";

/// Dialogue boost for stereo/mono: a slight low cut and a gentle +4 dB presence peak over the
/// 1–4 kHz speech band (Q 0.7 so it is broad and doesn't sound nasal).
const SPEECH_EQ: &str = "highpass=f=120:poles=2,equalizer=f=2500:t=q:w=0.7:g=4";

/// mpv `af` property value for the modes and the source's channel count (0 when the count is
/// unknown, treated as stereo). Empty when both modes are off, which clears any `af` filters.
///
/// 5.1+ sources emphasise the centre channel in a stereo downmix (FC 0.9 vs FL/FR 0.5, surrounds
/// 0.3, and 0.15 for 7.1's sides). Numeric channel indices (`c0`, `c2`, …) are used rather than
/// layout names so both 5.1 and 5.1(side) layouts parse. The chain mirrors the desktop's order:
/// dialogue shaping first (pan or EQ), then night mode's compression and loudness normalisation.
pub fn mpv_af(modes: Modes, channels: u32) -> String {
    if !modes.any() { return String::new(); }
    let mut graph: Vec<String> = Vec::new();
    if modes.dialogue {
        if channels >= 6 {
            let sides = if channels >= 8 { "+0.15*c6" } else { "" };
            let sides_r = if channels >= 8 { "+0.15*c7" } else { "" };
            graph.push(format!(
                "pan=stereo|FL=0.5*c0+0.9*c2+0.3*c4{sides}|FR=0.5*c1+0.9*c2+0.3*c5{sides_r}"
            ));
        } else {
            graph.push(SPEECH_EQ.into());
        }
    }
    if modes.night {
        graph.push(NIGHT.into());
    }
    format!("lavfi=[{}]", graph.join(","))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn off_is_empty() {
        assert_eq!(mpv_af(Modes::default(), 6), "");
    }

    #[test]
    fn stereo_and_surround_dialogue() {
        let d = Modes { dialogue: true, night: false };
        assert_eq!(mpv_af(d, 2), format!("lavfi=[{SPEECH_EQ}]"));
        assert_eq!(mpv_af(d, 1), format!("lavfi=[{SPEECH_EQ}]"));
        assert_eq!(mpv_af(d, 6), "lavfi=[pan=stereo|FL=0.5*c0+0.9*c2+0.3*c4|FR=0.5*c1+0.9*c2+0.3*c5]");
        assert_eq!(mpv_af(d, 8).contains("+0.15*c6"), true);
    }

    #[test]
    fn both_chain_dialogue_then_night() {
        let both = Modes { dialogue: true, night: true };
        let af = mpv_af(both, 2);
        assert!(af.starts_with("lavfi=[highpass="));
        assert!(af.contains(",acompressor="));
        assert!(af.ends_with("aresample=48000]"));
        let night = mpv_af(Modes { night: true, dialogue: false }, 6);
        assert!(night.starts_with("lavfi=[acompressor="));
    }
}
