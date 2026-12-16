//! Skip intro / credits, the next-episode countdown and the Recaps & previews setting.
//!
//! Jellyfin 10.10+ media segments (`GET /MediaSegments/{itemId}`) drive this: an `Intro` segment
//! offers a Skip button, an `Outro` segment on an episode with a next episode offers the
//! next-episode card (auto-playing after a ten-second countdown when the preference is on), and
//! an `Outro` on a movie offers "Skip Credits". Older servers with the Intro Skipper plugin fall
//! back to its `/Episode/{id}/IntroTimestamps` (or `/IntroSkipper/Segments`) route; a server with
//! neither simply gets nothing.
//!
//! `Recap` and `Preview` segments follow the Playback "Recaps & previews" setting: Off ignores
//! them, Show Skip button offers the manual prompt, and Auto-skip shows a three-second countdown
//! chip with Cancel. Cancelling remembers a per-show preference (in `series_prefs`) to offer the
//! manual Skip button instead from then on.
//!
//! Playback modules own the fetching (a thread on desktop, `crate::task` on the web, a GCD hop
//! on iOS) and the seeking / next-episode commands; everything else lives here in [`Skip`].

use crate::api::Session;
use crate::time::Instant;
use serde_json::Value;
use std::time::Duration;

pub const COUNTDOWN: f64 = 10.0;
/// How long the recap/preview auto-skip chip counts down before seeking past the segment.
pub const RECAP_COUNTDOWN: f64 = 3.0;
/// How long the Skip button stays up after the segment starts before it fades back into the
/// chrome (it returns when the pointer wakes the controls or the video pauses).
pub const FADE: Duration = Duration::from_secs(5);

/// Shown when no media segment provider or segments are detected, so the person knows how to
/// set up skip markers in Jellyfin.
pub const NO_SEGMENTS_HINT: &str = "No intro/credits segments detected on your Jellyfin server. Intro Skipper is a community plugin not in Jellyfin's default catalog; add via Dashboard › Plugins › Manage Repositories. Install guide";
/// Shown under the Recaps & previews setting when the server has no recap/preview segment data.
pub const NO_RECAPS_HINT: &str = "No recap/preview segments detected on your Jellyfin server. Intro Skipper is a community plugin not in Jellyfin's default catalog; add via Dashboard › Plugins › Manage Repositories, enable Recap and Preview under Segment Types to Scan, and rescan your shows. Install guide";

/// Official Intro Skipper installation instructions (from the project README/wiki).
pub const INSTALL_URL: &str = "https://github.com/intro-skipper/intro-skipper/wiki/Installation";
/// The clickable part at the end of [`NO_SEGMENTS_HINT`].
pub const INSTALL_LABEL: &str = "Install guide";

/// Names of plugins that provide media segments, matched case-insensitively.
fn is_segment_plugin(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    ["intro skipper", "introskipper", "chapter segment", "media segment", "edl", "skip intro"]
        .iter().any(|k| n.contains(k))
}

/// Whether a readable `/Plugins` list includes a media segment provider.
pub fn plugins_have_segments(v: &Value) -> Option<bool> {
    let list = v.as_array()?;
    Some(list.iter().any(|p| p.get("Name").and_then(|n| n.as_str()).is_some_and(is_segment_plugin)))
}

/// Whether the server appears to have no media segment provider / segments.
/// `None` when detection is impossible (non-admin who can't list plugins and no probe answer,
/// offline, or no episode to probe): the UI then shows nothing.
pub fn detect_server_missing(session: &Session) -> Option<bool> {
    // Admins can list plugins: a known provider is enough, an empty/other list means none.
    if let Ok(v) = crate::api::get(session, "/Plugins")
        && let Some(has) = plugins_have_segments(&v)
    {
        return Some(!has);
    }
    // Non-admins can't read /Plugins; probe one recent episode's core media segments route instead.
    let items = crate::api::get(session, &format!(
        "/Items?userId={}&IncludeItemTypes=Episode&Recursive=true&Limit=1&SortBy=DateCreated&SortOrder=Descending",
        session.user_id)).ok()?;
    let id = items.get("Items")?.as_array()?.first()?["Id"].as_str()?;
    if id.is_empty() { return None; }
    let v = crate::api::get(session, &format!("/MediaSegments/{id}")).ok()?;
    Some(parse_media_segments(&v, 0.0)?.is_empty())
}

/// What kind of segment the server marked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind { Intro, Recap, Outro, Preview, Commercial, Other }

/// The Playback "Recaps & previews" setting: what to do with `Recap` and `Preview` segments.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RecapMode {
    Off,
    #[default]
    Button,
    Auto,
}

impl RecapMode {
    /// The select's row label.
    pub fn label(self) -> &'static str {
        match self { RecapMode::Off => "Off", RecapMode::Button => "Show Skip button", RecapMode::Auto => "Auto-skip" }
    }
    /// The persisted menu value.
    pub fn id(self) -> &'static str {
        match self { RecapMode::Off => "off", RecapMode::Button => "button", RecapMode::Auto => "auto" }
    }
    pub fn from_id(id: &str) -> Option<Self> {
        match id { "off" => Some(RecapMode::Off), "button" => Some(RecapMode::Button), "auto" => Some(RecapMode::Auto), _ => None }
    }
}

impl Kind {
    fn parse(s: &str) -> Kind {
        match s.trim().to_ascii_lowercase().as_str() {
            "intro" | "introduction" => Kind::Intro,
            "recap" => Kind::Recap,
            "outro" | "credits" => Kind::Outro,
            "preview" => Kind::Preview,
            "commercial" => Kind::Commercial,
            _ => Kind::Other,
        }
    }

    /// Maps the plugin's `AnalysisMode` keys (`Introduction`, `Credits`, ...).
    fn map_mode_key(key: &str) -> Option<Kind> {
        match key.trim().to_ascii_lowercase().as_str() {
            "introduction" | "intro" => Some(Kind::Intro),
            "credits" | "outro" => Some(Kind::Outro),
            "recap" => Some(Kind::Recap),
            "preview" => Some(Kind::Preview),
            "commercial" => Some(Kind::Commercial),
            _ => None,
        }
    }

    /// The Skip button's words.
    pub fn label(self) -> &'static str {
        match self {
            Kind::Intro => "Skip Intro",
            Kind::Recap => "Skip recap",
            Kind::Outro => "Skip Credits",
            Kind::Preview => "Skip preview",
            Kind::Commercial => "Skip Commercial",
            Kind::Other => "Skip",
        }
    }

    /// The lowercase noun used by the auto-skip countdown chip ("Skipping recap in 3…").
    pub fn noun(self) -> &'static str {
        match self {
            Kind::Recap => "recap",
            Kind::Preview => "preview",
            _ => "segment",
        }
    }

    fn is_recap_or_preview(self) -> bool {
        matches!(self, Kind::Recap | Kind::Preview)
    }

}

/// One time span in seconds. `end <= 0.0` means "runs to the end of the item" (the legacy
/// plugin only gives a credits start).
#[derive(Clone, Debug, PartialEq)]
pub struct Segment {
    pub kind: Kind,
    pub start: f64,
    pub end: f64,
}

impl Segment {
    fn contains(&self, t: f64, duration: f64) -> bool {
        let end = if self.end <= 0.0 { if duration > 0.0 { duration } else { f64::MAX } } else { self.end };
        t >= self.start - 0.05 && t < end
    }

    fn target(&self, duration: f64, time: f64) -> f64 {
        let end = if self.end <= 0.0 { duration.max(time) } else { self.end };
        if duration > 0.0 { end.min(duration) } else { end }
    }
}

/// The preference switches, copied out of the player's `Prefs`.
#[derive(Clone, Copy, Debug, Default)]
pub struct Flags {
    pub auto_intro: bool,
    /// What to do when a Recap or Preview segment starts.
    pub recap_mode: RecapMode,
    pub next_on_credits: bool,
    /// Per-show preference: auto-skip recaps/previews for this show (default true).
    pub recap_auto: bool,
    /// The per-show preference has been resolved for this item's series.
    pub recap_known: bool,
    /// Labs: the Up Next card (small card appears in the corner at credits).
    pub up_next: bool,
    /// Jellyfin's `EnableNextEpisodeAutoPlay` (autoplay on the server/account).
    pub auto_play: bool,
    /// The sleep timer will pause before the next episode could start: no countdown.
    pub countdown_blocked: bool,
}

/// What the playback module should do after observing the playhead or ticking the clock.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Action {
    /// Seek to this position (seconds).
    Seek(f64),
    /// Start the next queued episode now.
    Next,
}

#[derive(Clone, Debug)]
struct Entered {
    idx: usize,
    since: Instant,
    /// The fade was already reported, so the tick stops asking for redraws until the chrome
    /// wakes the button again.
    faded: bool,
    /// A Recap/Preview auto-skip countdown is running; Cancel turns this into a manual prompt.
    auto: bool,
    /// The last whole seconds shown by the countdown, so ticks redraw only when it changes.
    shown: u32,
}

#[derive(Clone, Debug)]
struct Countdown {
    idx: usize,
    started: Instant,
    secs: f64,
}

/// The Labs Up Next card's trigger: the credits segment (or the last-30-seconds fallback on
/// servers without one). The countdown itself lives in `Skip::countdown`.
#[derive(Clone, Debug)]
struct UpNext {
    trigger: Option<usize>,
    start: f64,
}

/// The countdown tick's outcome.
#[derive(Clone, Copy, Debug, Default)]
pub struct Tick {
    pub changed: bool,
    pub next: bool,
    /// Seek position for an expired recap/preview auto-skip countdown.
    pub seek: Option<f64>,
    pub wake: Option<Duration>,
}

/// Everything the player remembers about the current item's segments.
#[derive(Clone, Debug, Default)]
pub struct Skip {
    /// The current item's segments, sorted by start.
    pub segments: Vec<Segment>,
    /// The next queued episode's segments, fetched ahead of time: (item id, segments).
    next: Option<(String, Vec<Segment>)>,
    /// Segments already skipped or dismissed (indexes into `segments`).
    done: Vec<usize>,
    entered: Option<Entered>,
    /// The last playhead time fed to [`Skip::observe`], so seeking back into a finished recap or
    /// preview from outside it counts as a new entry (and starts its five-second window again).
    last_time: Option<f64>,
    countdown: Option<Countdown>,
    up_next: Option<UpNext>,
    /// The user pressed "Keep watching" (or Escape): no Up Next card or
    /// autoplay for the rest of this episode.
    kept_watching: bool,
}

impl Skip {
    /// A skip state seeded with segments already fetched (the prefetched next episode).
    pub fn seeded(segments: Vec<Segment>) -> Self {
        Skip { segments, ..Default::default() }
    }

    /// Installs the current item's fetched segments.
    pub fn set_segments(&mut self, segments: Vec<Segment>) {
        self.segments = segments;
        self.done.clear();
        self.entered = None;
        self.last_time = None;
        self.countdown = None;
        self.up_next = None;
        self.kept_watching = false;
    }

    /// Remembers the next episode's segments for when it starts.
    pub fn prefetch(&mut self, item_id: String, segments: Vec<Segment>) {
        self.next = Some((item_id, segments));
    }

    /// Takes the prefetched segments if `item_id` is the episode they belong to.
    pub fn take_prefetched(&mut self, item_id: &str) -> Option<Vec<Segment>> {
        if self.next.as_ref().is_some_and(|(id, _)| id == item_id) {
            self.next.take().map(|(_, s)| s)
        } else {
            None
        }
    }

    /// Advances the state to playhead `time`. Returns a seek (auto-skip) or next-episode action
    /// when a segment starts and the preferences say to act on it.
    pub fn observe(&mut self, time: f64, duration: f64, flags: Flags, next_id: Option<&str>, now: Instant) -> Option<Action> {
        let prev = self.last_time;
        self.last_time = Some(time);
        // A finished recap/preview offers itself again when the playhead comes back into it from
        // outside: skipping hides the button at the segment's end, then seeking back should give
        // a fresh five-second window (and an unskipped segment does so through `entered`).
        if let Some(prev) = prev {
            let rearm: Vec<usize> = self.done.iter().copied().filter(|&i| {
                let s = &self.segments[i];
                matches!(s.kind, Kind::Recap | Kind::Preview)
                    && s.contains(time, duration) && !s.contains(prev, duration)
            }).collect();
            if !rearm.is_empty() { self.done.retain(|i| !rearm.contains(i)); }
        }
        if flags.up_next {
            return self.observe_up_next(time, duration, flags, next_id, now);
        }
        // Rewinding before a segment lets it offer itself again (a rewatch, or "Skip Credits"
        // without meaning to leave).
        let before: Vec<usize> = self.done.iter().copied()
            .filter(|&i| self.segments.get(i).is_some_and(|s| time < s.start - 1.0))
            .collect();
        if !before.is_empty() {
            self.done.retain(|i| !before.contains(i));
            if self.countdown.as_ref().is_some_and(|c| before.contains(&c.idx)) { self.countdown = None; }
        }

        // If the show's preference has now resolved as manual while a countdown was running,
        // turn the chip into the manual Skip button instead of skipping.
        if (!flags.recap_auto || flags.recap_mode != RecapMode::Auto)
            && let Some(e) = self.entered.as_mut()
            && e.auto
        {
            e.auto = false;
            e.since = now;
            e.faded = false;
            e.shown = 0;
        }

        // The next-episode countdown owns its segment once running.
        if let Some(c) = &self.countdown {
            if self.segments.get(c.idx).is_some_and(|s| s.contains(time, duration)) { return None; }
            // The credits segment ended (or the user sought out of it): stop counting down.
            self.countdown = None;
            self.entered = None;
        }

        let active = self.segments.iter().enumerate()
            .find(|(i, s)| {
                if self.done.contains(i) { return false; }
                if s.kind.is_recap_or_preview() && flags.recap_mode == RecapMode::Off { return false; }
                s.contains(time, duration)
            })
            .map(|(i, _)| i);
        let Some(idx) = active else {
            self.entered = None;
            return None;
        };
        let seg = self.segments[idx].clone();
        if self.entered.as_ref().is_none_or(|e| e.idx != idx) {
            // A Recap/Preview waits for the series key to resolve so a show that chose manual
            // never briefly starts a countdown.
            if seg.kind.is_recap_or_preview() && !flags.recap_known {
                self.entered = None;
                return None;
            }
            if seg.kind == Kind::Intro && flags.auto_intro {
                if !self.done.contains(&idx) { self.done.push(idx); }
                self.entered = None;
                return Some(Action::Seek(seg.target(duration, time)));
            }
            let auto = seg.kind.is_recap_or_preview()
                && flags.recap_mode == RecapMode::Auto && flags.recap_auto;
            self.entered = Some(Entered {
                idx, since: now, faded: false, auto,
                shown: if auto { RECAP_COUNTDOWN.ceil() as u32 } else { 0 },
            });
        }
        // An episode's credits with a next episode: show the Next Episode card. Starting the
        // countdown here (not only on entry) also catches the queue arriving a moment late.
        if seg.kind == Kind::Outro && next_id.is_some() && flags.next_on_credits && self.countdown.is_none() {
            self.countdown = Some(Countdown { idx, started: now, secs: COUNTDOWN });
        }
        None
    }

    /// The Labs Up Next path: Skip Intro / Recap / Credits still work as before, while an episode
    /// with a next episode at its credits (or the last 30 seconds when there is no credits
    /// marker) swaps the old Next Episode card for the Up Next card state.
    fn observe_up_next(&mut self, time: f64, duration: f64, flags: Flags, next_id: Option<&str>, now: Instant) -> Option<Action> {
        let before: Vec<usize> = self.done.iter().copied()
            .filter(|&i| self.segments.get(i).is_some_and(|s| time < s.start - 1.0))
            .collect();
        if !before.is_empty() {
            self.done.retain(|i| !before.contains(i));
            if self.countdown.as_ref().is_some_and(|c| before.contains(&c.idx)) { self.countdown = None; }
        }
        if let Some(u) = &self.up_next
            && time < u.start - 1.0
        {
            self.up_next = None;
            self.countdown = None;
        }
        let can_countdown = flags.next_on_credits && flags.auto_play && !flags.countdown_blocked;
        if !can_countdown && self.up_next.is_some() && self.countdown.is_some() {
            self.countdown = None;
        }
        if (!flags.recap_auto || flags.recap_mode != RecapMode::Auto)
            && let Some(e) = self.entered.as_mut()
            && e.auto
        {
            e.auto = false;
            e.since = now;
            e.faded = false;
            e.shown = 0;
        }
        // The countdown owns the credits once running: the Skip Credits button stays out of
        // its way until the timer fires or the person seeks back out of the segment.
        if self.countdown.is_some() {
            return None;
        }

        // Intro / recap / preview prompts and Outro-without-next "Skip Credits" behave exactly
        // as in the non-card path. An Outro with a next episode is offered through the card.
        let active = self.segments.iter().enumerate()
            .find(|(i, s)| {
                if self.done.contains(i) { return false; }
                if s.kind.is_recap_or_preview() && flags.recap_mode == RecapMode::Off { return false; }
                s.contains(time, duration)
            })
            .map(|(i, _)| i);
        if let Some(idx) = active {
            let seg = self.segments[idx].clone();
            let credits_with_next = seg.kind == Kind::Outro && next_id.is_some();
            if credits_with_next {
                self.entered = None;
            } else if self.entered.as_ref().is_none_or(|e| e.idx != idx) {
                if seg.kind.is_recap_or_preview() && !flags.recap_known {
                    self.entered = None;
                    return None;
                }
                if seg.kind == Kind::Intro && flags.auto_intro {
                    if !self.done.contains(&idx) { self.done.push(idx); }
                    self.entered = None;
                    return Some(Action::Seek(seg.target(duration, time)));
                }
                let auto = seg.kind.is_recap_or_preview()
                    && flags.recap_mode == RecapMode::Auto && flags.recap_auto;
                self.entered = Some(Entered {
                    idx, since: now, faded: false, auto,
                    shown: if auto { RECAP_COUNTDOWN.ceil() as u32 } else { 0 },
                });
            }
        } else {
            self.entered = None;
        }

        if next_id.is_none() || self.kept_watching {
            self.up_next = None;
            self.countdown = None;
            return None;
        }

        let has_outro = self.segments.iter().any(|s| s.kind == Kind::Outro);
        let trigger = if has_outro {
            self.segments.iter().enumerate()
                .filter(|(i, s)| s.kind == Kind::Outro && !self.done.contains(i) && time >= s.start - 0.05)
                .max_by(|a, b| a.1.start.partial_cmp(&b.1.start).unwrap_or(std::cmp::Ordering::Equal))
                .map(|(i, s)| (Some(i), s.start))
        } else if duration > 0.0 {
            let start = (duration - 30.0).max(0.0);
            (time >= start - 0.05).then_some((None, start))
        } else {
            None
        };
        let Some((idx, start)) = trigger else {
            // Seek back before a fallback trigger hides the card again.
            if self.up_next.as_ref().is_some_and(|u| u.trigger.is_none()) && duration > 0.0
                && time < (duration - 30.0).max(0.0) - 1.0
            {
                self.up_next = None;
                self.countdown = None;
            }
            return None;
        };
        if let Some(u) = self.up_next.as_mut() {
            u.trigger = idx;
            u.start = start;
        } else {
            self.up_next = Some(UpNext { trigger: idx, start });
        }
        if can_countdown {
            if self.countdown.is_none() {
                self.countdown = Some(Countdown { idx: idx.unwrap_or(usize::MAX), started: now, secs: COUNTDOWN });
            }
        } else {
            self.countdown = None;
        }
        None
    }

    /// The Skip button's segment index, when one is being offered.
    pub fn prompt(&self) -> Option<usize> {
        self.entered.as_ref().map(|e| e.idx)
    }

    /// The offered segment's kind.
    pub fn prompt_kind(&self) -> Option<Kind> {
        let idx = self.prompt()?;
        self.segments.get(idx).map(|s| s.kind)
    }

    /// The active segment's label for the Skip button.
    pub fn prompt_label(&self) -> Option<&'static str> {
        let idx = self.prompt()?;
        Some(self.segments.get(idx)?.kind.label())
    }

    /// The running recap/preview auto-skip countdown: (kind, seconds remaining rounded up).
    pub fn auto_countdown(&self, now: Instant) -> Option<(Kind, u32)> {
        let e = self.entered.as_ref().filter(|e| e.auto)?;
        let kind = self.segments.get(e.idx)?.kind;
        let elapsed = now.saturating_duration_since(e.since).as_secs_f64();
        let left = (RECAP_COUNTDOWN - elapsed).max(0.0).ceil() as u32;
        Some((kind, left))
    }

    /// Cancels a running recap/preview auto-skip countdown, turning the chip into the manual Skip
    /// button for this segment. Returns true when a countdown was running.
    pub fn cancel_recap_auto(&mut self, now: Instant) -> bool {
        let Some(e) = self.entered.as_mut().filter(|e| e.auto) else { return false };
        e.auto = false;
        e.since = now;
        e.faded = false;
        e.shown = 0;
        true
    }

    /// Whether the Skip button should be drawn: always during its first [`FADE`], then only
    /// while the player chrome is up.
    pub fn prompt_visible(&self, now: Instant, chrome_visible: bool) -> bool {
        let Some(e) = &self.entered else { return false };
        chrome_visible || now.saturating_duration_since(e.since) < FADE
    }

    /// Skips the offered segment: marks it done and returns where to seek.
    pub fn skip_prompt(&mut self, time: f64, duration: f64) -> Option<f64> {
        if self.countdown.is_some() { return None; }
        let idx = self.prompt()?;
        let at = self.segments.get(idx)?.target(duration, time);
        if !self.done.contains(&idx) { self.done.push(idx); }
        self.entered = None;
        Some(at)
    }

    /// "Watch credits" / "Keep watching": dismisses the next-episode card and lets the credits
    /// play. On the Labs Up Next card this also turns off autoplay for this episode.
    pub fn dismiss_credits(&mut self) {
        if let Some(c) = self.countdown.take() {
            if c.idx < self.segments.len() && !self.done.contains(&c.idx) { self.done.push(c.idx); }
        }
        if self.up_next.take().is_some() {
            self.kept_watching = true;
        }
        self.entered = None;
    }

    /// Whether the Labs Up Next card is showing.
    pub fn up_next_active(&self) -> bool {
        self.up_next.is_some() && !self.kept_watching
    }

    /// Whether the person chose "Keep watching" during this episode's credits.
    pub fn kept_watching(&self) -> bool {
        self.kept_watching
    }

    /// Cancels a running next-episode countdown without dismissing the card (the sleep timer
    /// will stop playback before the next episode could start).
    pub fn suppress_countdown(&mut self) {
        if self.up_next.is_some() {
            self.countdown = None;
        }
    }

    /// The next-episode countdown: (fraction elapsed 0..1, seconds remaining rounded up).
    pub fn countdown(&self, now: Instant) -> Option<(f64, u32)> {
        let c = self.countdown.as_ref()?;
        let elapsed = now.saturating_duration_since(c.started).as_secs_f64();
        let frac = (elapsed / c.secs).clamp(0.0, 1.0);
        let left = (c.secs - elapsed).max(0.0).ceil() as u32;
        Some((frac, left))
    }

    pub fn counting_down(&self) -> bool { self.countdown.is_some() }

    /// Runs on the player's clock: advances the next-episode countdown (firing `next` when it
    /// runs out), expires the recap/preview auto-skip countdown (reporting `seek`) and notices
    /// the Skip button's fade deadline.
    pub fn tick(&mut self, now: Instant, duration: f64, chrome_visible: bool) -> Tick {
        if let Some(c) = &self.countdown {
            let elapsed = now.saturating_duration_since(c.started).as_secs_f64();
            if elapsed >= c.secs {
                let idx = c.idx;
                self.countdown = None;
                self.entered = None;
                if idx < self.segments.len() && !self.done.contains(&idx) { self.done.push(idx); }
                return Tick { changed: true, next: true, seek: None, wake: None };
            }
            let left = (c.secs - elapsed).max(0.0);
            // Redraw the progress bar about ten times a second; commit only while it moves.
            return Tick { changed: true, next: false, seek: None, wake: Some(Duration::from_secs_f64(left.min(0.1).max(0.016))) };
        }
        if let Some(e) = self.entered.as_ref().filter(|e| e.auto) {
            let elapsed = now.saturating_duration_since(e.since).as_secs_f64();
            if elapsed >= RECAP_COUNTDOWN {
                let idx = e.idx;
                let at = self.segments.get(idx).map(|s| s.target(duration, duration)).unwrap_or(duration);
                self.entered = None;
                if !self.done.contains(&idx) { self.done.push(idx); }
                return Tick { changed: true, next: false, seek: Some(at), wake: None };
            }
            let left = (RECAP_COUNTDOWN - elapsed).max(0.0);
            let secs = left.ceil() as u32;
            let changed = self.entered.as_mut().is_some_and(|e| {
                let changed = e.shown != secs;
                e.shown = secs;
                changed
            });
            let frac = left - left.floor();
            let wait = if frac > 0.0001 { frac } else { 1.0 };
            return Tick {
                changed, next: false, seek: None,
                wake: Some(Duration::from_secs_f64(wait.max(0.016))),
            };
        }
        if let Some(e) = self.entered.as_mut() {
            let elapsed = now.saturating_duration_since(e.since);
            if chrome_visible || elapsed < FADE {
                let mut changed = false;
                if e.faded { e.faded = false; changed = true; }
                let wake = if elapsed < FADE { Some(FADE - elapsed) } else { None };
                return Tick { changed, next: false, seek: None, wake };
            }
            if !e.faded {
                e.faded = true;
                return Tick { changed: true, next: false, seek: None, wake: None };
            }
        }
        Tick::default()
    }
}

// ── Fetching ──────────────────────────────────────────────────────────────────────────

/// The item's media segments, from Jellyfin 10.10+ or the Intro Skipper plugin; empty when the
/// server has neither.
pub fn fetch(session: &Session, item_id: &str, duration: f64) -> Vec<Segment> {
    // Core's `/MediaSegments` route exists on 10.10+ even with no provider installed and answers
    // with an empty list: only a non-empty answer means the server actually has segments. An
    // empty core answer must fall through to the plugin routes below.
    if let Ok(v) = crate::api::get(session, &format!("/MediaSegments/{item_id}"))
        && let Some(segs) = parse_media_segments(&v, duration)
        && !segs.is_empty()
    {
        return segs;
    }
    // Some 10.10 builds route the same data under the item.
    if let Ok(v) = crate::api::get(session, &format!("/Items/{item_id}/MediaSegments"))
        && let Some(segs) = parse_media_segments(&v, duration)
        && !segs.is_empty()
    {
        return segs;
    }
    fetch_plugin(session, item_id, duration).unwrap_or_default()
}

fn sort(mut segs: Vec<Segment>) -> Vec<Segment> {
    segs.retain(|s| s.start.is_finite() && s.start >= 0.0 && (s.end <= 0.0 || s.end > s.start + 0.05));
    segs.sort_by(|a, b| a.start.partial_cmp(&b.start).unwrap_or(std::cmp::Ordering::Equal));
    segs
}

/// `{ "Items": [ { "Type": "Intro", "StartTicks": …, "EndTicks": … } ] }` (or a bare array).
pub fn parse_media_segments(v: &Value, duration: f64) -> Option<Vec<Segment>> {
    let list = if let Some(a) = v.as_array() { a } else { v.get("Items")?.as_array()? };
    let mut out = Vec::new();
    for x in list {
        let kind = x.get("Type").and_then(|t| t.as_str()).map(Kind::parse).unwrap_or(Kind::Other);
        let start = x.get("StartTicks").and_then(|t| t.as_f64()).map(|t| t / 10_000_000.0);
        let end = x.get("EndTicks").and_then(|t| t.as_f64()).map(|t| t / 10_000_000.0);
        let Some(start) = start else { continue };
        let end = end.unwrap_or(0.0);
        let end = if end <= 0.0 || duration <= 0.0 { end } else { end.min(duration) };
        out.push(Segment { kind, start, end });
    }
    Some(sort(out))
}

/// The Intro Skipper plugin's own routes, for servers that predate media segments (or a plugin
/// that didn't register itself as a segment provider).
fn fetch_plugin(session: &Session, item_id: &str, duration: f64) -> Option<Vec<Segment>> {
    for path in [
        format!("/Episode/{item_id}/IntroSkipperSegments"),
        format!("/Episode/{item_id}/Timestamps"),
        format!("/IntroSkipper/Segments?itemId={item_id}"),
    ] {
        if let Ok(v) = crate::api::get(session, &path)
            && let Some(segs) = parse_flexible_segments(&v, duration)
        {
            return Some(segs);
        }
    }
    let v = crate::api::get(session, &format!("/Episode/{item_id}/IntroTimestamps")).ok()?;
    if v.get("Valid").and_then(|x| x.as_bool()) == Some(false) { return Some(Vec::new()); }
    let mut out = Vec::new();
    // The legacy plugin speaks seconds; newer builds switched to ticks. A value past a million
    // can only be ticks.
    let secs = |k: &str| -> Option<f64> {
        let n = v.get(k)?.as_f64()?;
        if n <= 0.0 { return None; }
        Some(if n > 1_000_000.0 { n / 10_000_000.0 } else { n })
    };
    let pair = |a: &str, b: &str, kind: Kind, out: &mut Vec<Segment>| {
        if let (Some(s), Some(e)) = (secs(a), secs(b)) && e > s {
            out.push(Segment { kind, start: s, end: e });
        }
    };
    pair("RecapStart", "RecapEnd", Kind::Recap, &mut out);
    pair("IntroStart", "IntroEnd", Kind::Intro, &mut out);
    if let Some(s) = secs("CreditsStart") {
        let e = secs("CreditsEnd").unwrap_or(0.0);
        if e == 0.0 || e > s { out.push(Segment { kind: Kind::Outro, start: s, end: e }); }
    }
    Some(sort(out))
}

/// A best-effort parse for the newer plugin's routes: either a list (or `Items`/`Segments` list)
/// of objects carrying a type and seconds or ticks, or the `AnalysisMode`-keyed object returned
/// by `/Episode/{id}/IntroSkipperSegments` and `/Episode/{id}/Timestamps` (seconds).
fn parse_flexible_segments(v: &Value, duration: f64) -> Option<Vec<Segment>> {
    let num = |x: &Value, keys: &[&str]| -> Option<f64> {
        for k in keys {
            if let Some(n) = x.get(*k).and_then(|n| n.as_f64()) {
                return Some(if n > 1_000_000.0 { n / 10_000_000.0 } else { n });
            }
        }
        None
    };
    if let Some(obj) = v.as_object() {
        let mut out = Vec::new();
        for (key, x) in obj {
            let Some(kind) = Kind::map_mode_key(key) else { continue };
            if x.get("Valid").and_then(|b| b.as_bool()) == Some(false) { continue; }
            let (Some(start), Some(end)) = (
                num(x, &["StartTicks", "Start", "start", "StartSeconds", "startSeconds"]),
                num(x, &["EndTicks", "End", "end", "EndSeconds", "endSeconds"]),
            ) else { continue };
            if start < 0.0 || end <= start + 0.05 { continue; }
            let end = if duration > 0.0 { end.min(duration) } else { end };
            out.push(Segment { kind, start, end });
        }
        if !out.is_empty() { return Some(sort(out)); }
    }
    let list = if let Some(a) = v.as_array() {
        a
    } else {
        v.get("Items").or_else(|| v.get("Segments")).and_then(|x| x.as_array())?
    };
    let mut out = Vec::new();
    for x in list {
        let kind_s = ["Type", "type", "SegmentType", "segmentType"].iter()
            .find_map(|k| x.get(*k).and_then(|t| t.as_str()))?;
        let start = num(x, &["StartTicks", "Start", "start", "StartSeconds", "startSeconds"])?;
        let end = num(x, &["EndTicks", "End", "end", "EndSeconds", "endSeconds"]).unwrap_or(0.0);
        let end = if end <= 0.0 || duration <= 0.0 { end } else { end.min(duration) };
        out.push(Segment { kind: Kind::parse(kind_s), start, end });
    }
    if out.is_empty() { None } else { Some(sort(out)) }
}

/// The prefs as stored in `player.json`, for the iOS player (which has no prefs cache of its
/// own). The desktop and web read their own `Prefs` through `playback::prefs`.
#[cfg_attr(not(target_os = "ios"), allow(dead_code))]
pub fn saved_flags() -> Flags {
    #[derive(serde::Deserialize)]
    #[serde(default)]
    struct Saved {
        auto_skip_intro: bool,
        play_next_on_credits: bool,
    }
    impl Default for Saved {
        fn default() -> Self { Saved { auto_skip_intro: false, play_next_on_credits: true } }
    }
    let saved = crate::store::read("player.json")
        .and_then(|b| serde_json::from_slice::<Saved>(&b).ok())
        .unwrap_or_default();
    // Recaps & previews are a desktop/web setting (unavailable on iOS).
    Flags {
        auto_intro: saved.auto_skip_intro,
        recap_mode: RecapMode::Off,
        next_on_credits: saved.play_next_on_credits,
        recap_auto: false, recap_known: true,
        up_next: false,
        auto_play: true,
        countdown_blocked: false,
    }
}

