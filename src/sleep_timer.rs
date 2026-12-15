//! Sleep timer (a Labs feature): a per-playback countdown that fades the volume down, pauses
//! playback and restores the volume. The state lives on `Playing`, so it carries across
//! autoplayed episodes and server restarts within the same player session, and resets when the
//! player closes. Nothing is persisted: the next session starts Off.

use rune::time::Instant;
use std::time::Duration;

/// How long the volume fades down before playback pauses.
pub const FADE: Duration = Duration::from_secs(4);

/// The durations the player's Sleep Timer submenu offers.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Choice {
    #[default]
    Off,
    Min15,
    Min30,
    Min45,
    Hour1,
    Hour1_5,
    Hour2,
    EndOfEpisode,
}

impl Choice {
    pub const ALL: [Choice; 8] = [
        Choice::Off,
        Choice::Min15,
        Choice::Min30,
        Choice::Min45,
        Choice::Hour1,
        Choice::Hour1_5,
        Choice::Hour2,
        Choice::EndOfEpisode,
    ];

    /// Stable id used in the menu's row ids.
    pub fn id(self) -> &'static str {
        match self {
            Choice::Off => "off",
            Choice::Min15 => "15",
            Choice::Min30 => "30",
            Choice::Min45 => "45",
            Choice::Hour1 => "60",
            Choice::Hour1_5 => "90",
            Choice::Hour2 => "120",
            Choice::EndOfEpisode => "episode",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Choice::Off => "Off",
            Choice::Min15 => "15 min",
            Choice::Min30 => "30 min",
            Choice::Min45 => "45 min",
            Choice::Hour1 => "1 hour",
            Choice::Hour1_5 => "1.5 hours",
            Choice::Hour2 => "2 hours",
            Choice::EndOfEpisode => "End of episode",
        }
    }

    pub fn from_id(id: &str) -> Option<Choice> {
        Choice::ALL.into_iter().find(|choice| choice.id() == id)
    }

    /// The fixed countdown length, or `None` for Off and End of episode (which waits for the
    /// current episode to finish).
    pub fn duration(self) -> Option<Duration> {
        let mins = match self {
            Choice::Min15 => 15.0,
            Choice::Min30 => 30.0,
            Choice::Min45 => 45.0,
            Choice::Hour1 => 60.0,
            Choice::Hour1_5 => 90.0,
            Choice::Hour2 => 120.0,
            Choice::Off | Choice::EndOfEpisode => return None,
        };
        Some(Duration::from_secs_f64(mins * 60.0))
    }
}

/// What [`Timer::tick`] asks the player to do this frame.
#[derive(Clone, Copy, Debug, Default)]
pub struct Step {
    /// Set the player's actual volume to this value (a fade step or the restored setting).
    pub set_volume: Option<f64>,
    /// Pause playback now (and restore the volume above, if any).
    pub fire: bool,
    /// Wake again after this delay so the fade and expiry run on time.
    pub wake: Option<Duration>,
}

/// One player session's sleep timer. `choice` is what the menu shows; `deadline` is the wall
/// clock pause time for fixed durations (End of episode derives its deadline from the item).
#[derive(Clone, Copy, Debug, Default)]
pub struct Timer {
    pub choice: Choice,
    deadline: Option<Instant>,
    fired: bool,
    /// The volume before the fade began, restored when playback pauses.
    saved_volume: Option<f64>,
}

impl Timer {
    /// The timer is armed and counting (not Off, and not already fired and paused).
    pub fn active(&self) -> bool {
        self.choice != Choice::Off && !self.fired
    }

    /// Picks a duration (or Off): starts a fresh countdown from now.
    pub fn select(&mut self, choice: Choice, now: Instant) {
        self.choice = choice;
        self.fired = false;
        self.saved_volume = None;
        self.deadline = choice.duration().map(|d| now + d);
    }

    /// Cancels the timer; returns the saved volume to restore if a fade was under way.
    pub fn cancel(&mut self) -> Option<f64> {
        let restore = self.saved_volume.take();
        *self = Timer::default();
        restore
    }

    /// The player restarted its decoder (next episode, quality/track change): keep the countdown,
    /// but the new decoder starts at its own volume, so no old fade to restore.
    pub fn carry(&mut self) {
        self.saved_volume = None;
    }

    /// Playback resumed after the timer fired: arm the same choice again from now.
    pub fn resume(&mut self, now: Instant) {
        if !self.fired || self.choice == Choice::Off { return; }
        self.fired = false;
        self.saved_volume = None;
        self.deadline = self.choice.duration().map(|d| now + d);
    }

    /// The timer fired and playback was paused: it waits until the person starts playing again.
    pub fn mark_fired(&mut self) -> Option<f64> {
        self.fired = true;
        self.deadline = None;
        self.saved_volume.take()
    }

    pub fn fired(&self) -> bool { self.fired }

    /// Seconds until playback pauses, for the "Sleep at …" line; `end_remaining` is the seconds
    /// left in the current episode at its current speed.
    pub fn remaining_secs(&self, now: Instant, end_remaining: Option<f64>) -> Option<f64> {
        if !self.active() { return None; }
        match self.choice {
            Choice::EndOfEpisode => end_remaining.map(|s| s.max(0.0)),
            _ => self.deadline.map(|d| d.saturating_duration_since(now).as_secs_f64()),
        }
    }

    fn remaining(&self, now: Instant, end_remaining: Option<f64>) -> Option<Duration> {
        self.remaining_secs(now, end_remaining).map(Duration::from_secs_f64)
    }

    /// Advances the timer: returns a fade volume once the last [`FADE`] seconds are running,
    /// pauses at the deadline, and asks for a wake at the next meaningful moment.
    pub fn tick(&mut self, now: Instant, current_volume: f64, end_remaining: Option<f64>) -> Step {
        let Some(rem) = self.remaining(now, end_remaining) else { return Step::default() };
        if rem.is_zero() {
            let restore = self.mark_fired();
            return Step { set_volume: restore, fire: true, wake: None };
        }
        if rem <= FADE {
            let saved = *self.saved_volume.get_or_insert(current_volume);
            let t = 1.0 - rem.as_secs_f64() / FADE.as_secs_f64();
            let eased = t * t * (3.0 - 2.0 * t);
            let volume = saved * (1.0 - eased);
            // Step the fade in short wakes so it stays smooth regardless of the frame rate.
            let wake = rem.min(Duration::from_millis(80));
            return Step { set_volume: Some(volume), fire: false, wake: Some(wake) };
        }
        // Back outside the fade window (e.g. seeking back from the end of an episode): restore.
        let restore = self.saved_volume.take();
        Step {
            set_volume: restore,
            fire: false,
            wake: Some(rem - FADE),
        }
    }
}
