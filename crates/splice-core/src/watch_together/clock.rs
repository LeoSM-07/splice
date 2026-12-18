//! NTP-style clock offset estimation against Jellyfin's `/GetUtcTime`.
//!
//! The server reports when it received our request (`t1`) and when it sent the response
//! (`t2`); we know when we sent (`t0`) and received (`t3`) it. With a symmetric path,
//! `offset = ((t1 - t0) + (t2 - t3)) / 2` maps our monotonic clock to server UTC and
//! `rtt = (t3 - t0) - (t2 - t1)` measures how trustworthy that sample is.
//!
//! A single sample is never trusted on its own: a delay spike or asymmetric route biases the
//! offset by half the extra delay. We keep a window of recent samples, reject samples whose
//! processing time or RTT is implausible, and estimate from the low-RTT tail (low-RTT samples
//! minimise the asymmetry error). The result only counts as "synced" once at least three
//! samples agree, and old samples expire so a long-lived session re-syncs.

use std::collections::VecDeque;

/// One four-timestamp exchange, all in milliseconds (local clock for t0/t3, server UTC for t1/t2).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ClockSample {
    pub t0: f64,
    pub t1: f64,
    pub t2: f64,
    pub t3: f64,
}

impl ClockSample {
    /// Server UTC minus local monotonic, in milliseconds (positive when the server is ahead).
    pub fn offset_ms(&self) -> f64 {
        ((self.t1 - self.t0) + (self.t2 - self.t3)) / 2.0
    }

    /// Network round trip excluding server processing time, in milliseconds.
    pub fn rtt_ms(&self) -> f64 {
        (self.t3 - self.t0) - (self.t2 - self.t1)
    }

    fn plausible(&self, max_rtt_ms: f64) -> bool {
        if ![self.t0, self.t1, self.t2, self.t3].iter().all(|v| v.is_finite()) {
            return false;
        }
        let rtt = self.rtt_ms();
        let server = self.t2 - self.t1;
        // Clock skew or a bogus timestamp can make either negative. Allow a small negative RTT
        // for a server whose clock ticks at a slightly different rate, but not wild values.
        server >= -5.0 && self.t3 >= self.t0 && rtt >= -5.0 && rtt <= max_rtt_ms
    }
}

#[derive(Clone, Debug)]
struct Stored {
    sample: ClockSample,
    received_at: f64,
}

/// Rolling estimator fed with samples from `/GetUtcTime`.
#[derive(Clone, Debug)]
pub struct ClockSync {
    samples: VecDeque<Stored>,
    offset_ms: f64,
    rtt_ms: f64,
    best_rtt_ms: f64,
    last_updated_at: Option<f64>,
    max_rtt_ms: f64,
    window: usize,
    max_age_ms: f64,
    min_samples: usize,
    /// Required difference from the current estimate before adopting a new one.
    hysteresis_ms: f64,
}

impl Default for ClockSync {
    fn default() -> Self {
        ClockSync::new()
    }
}

impl ClockSync {
    pub fn new() -> Self {
        ClockSync {
            samples: VecDeque::new(),
            offset_ms: 0.0,
            rtt_ms: f64::INFINITY,
            best_rtt_ms: f64::INFINITY,
            last_updated_at: None,
            max_rtt_ms: 4000.0,
            window: 12,
            max_age_ms: 120_000.0,
            min_samples: 3,
            hysteresis_ms: 2.0,
        }
    }

    pub fn with_limits(max_rtt_ms: f64, window: usize, max_age_ms: f64) -> Self {
        let mut c = ClockSync::new();
        c.max_rtt_ms = max_rtt_ms;
        c.window = window.max(1);
        c.max_age_ms = max_age_ms;
        c
    }

    /// Adds a sample. `now_ms` is the local receive time used for ageing/pruning.
    /// Returns true when the public estimate changed.
    pub fn add(&mut self, sample: ClockSample, now_ms: f64) -> bool {
        if !sample.plausible(self.max_rtt_ms) {
            return false;
        }
        self.prune(now_ms);
        self.samples.push_back(Stored { sample, received_at: now_ms });
        while self.samples.len() > self.window {
            self.samples.pop_front();
        }
        self.recompute(now_ms)
    }

    fn prune(&mut self, now_ms: f64) {
        self.samples.retain(|s| now_ms - s.received_at <= self.max_age_ms);
    }

    fn recompute(&mut self, now_ms: f64) -> bool {
        if self.samples.is_empty() {
            return false;
        }
        let mut sorted: Vec<&Stored> = self.samples.iter().collect();
        sorted.sort_by(|a, b| a.sample.rtt_ms().total_cmp(&b.sample.rtt_ms()));
        let best_rtt = sorted[0].sample.rtt_ms().max(0.0);
        // Low-RTT tail: everything within 50% + 15 ms of the best sample. A sample with a
        // 300 ms delay spike against a 20 ms best is excluded instead of pulling the estimate.
        let cutoff = (best_rtt * 1.5 + 15.0).min(self.max_rtt_ms);
        let mut total_w = 0.0;
        let mut weighted = 0.0;
        let mut count = 0usize;
        // Use at most the best four samples; more samples with noisy timestamps just add bias.
        for s in sorted.iter().filter(|s| s.sample.rtt_ms().max(0.0) <= cutoff).take(4) {
            let w = 1.0 / (s.sample.rtt_ms().max(0.0) + 5.0);
            weighted += s.sample.offset_ms() * w;
            total_w += w;
            count += 1;
        }
        if count == 0 || total_w <= 0.0 {
            return false;
        }
        let new_offset = weighted / total_w;
        let new_rtt = best_rtt;
        let changed = self.last_updated_at.is_none()
            || (new_offset - self.offset_ms).abs() >= self.hysteresis_ms
            || (new_rtt - self.rtt_ms).abs() >= 2.0;
        // Adopt the new estimate when it has moved meaningfully, or when it improved the best RTT
        // (the previous estimate may have been a one-off high-RTT sample).
        if self.last_updated_at.is_none()
            || (new_offset - self.offset_ms).abs() >= self.hysteresis_ms
            || new_rtt + 1.0 < self.rtt_ms
        {
            self.offset_ms = new_offset;
        }
        if self.last_updated_at.is_none() || new_rtt < self.rtt_ms || changed {
            self.rtt_ms = new_rtt;
        }
        self.best_rtt_ms = self.rtt_ms;
        self.last_updated_at = Some(now_ms);
        changed
    }

    pub fn offset_ms(&self) -> f64 {
        self.offset_ms
    }

    /// Best observed round trip, in milliseconds (infinite before the first sample).
    pub fn rtt_ms(&self) -> f64 {
        self.rtt_ms
    }

    pub fn uncertainty_ms(&self) -> f64 {
        if self.rtt_ms.is_finite() { self.rtt_ms * 0.5 + 5.0 } else { f64::INFINITY }
    }

    /// Spread of offsets among the low-RTT samples in the window, in milliseconds. This is the
    /// clock stability/jitter figure diagnostics show; the absolute offset (server UTC minus
    /// the local monotonic clock) is intentionally kept internal.
    pub fn jitter_ms(&self) -> f64 {
        if !self.rtt_ms.is_finite() || self.samples.is_empty() {
            return 0.0;
        }
        let cutoff = (self.rtt_ms * 1.5 + 15.0).min(self.max_rtt_ms);
        let mut offs: Vec<f64> = self.samples.iter()
            .filter(|s| s.sample.rtt_ms().max(0.0) <= cutoff)
            .map(|s| s.sample.offset_ms())
            .collect();
        if offs.len() < 2 {
            return 0.0;
        }
        offs.sort_by(|a, b| a.total_cmp(b));
        (offs[offs.len() - 1] - offs[0]) * 0.5
    }

    pub fn sample_count(&self) -> usize {
        self.samples.len()
    }

    /// True once enough samples exist and the newest is still fresh.
    pub fn synced(&self, now_ms: f64) -> bool {
        self.samples.len() >= self.min_samples
            && self
                .samples
                .back()
                .is_some_and(|s| now_ms - s.received_at <= self.max_age_ms)
            && self.rtt_ms.is_finite()
    }

    pub fn last_updated_at(&self) -> Option<f64> {
        self.last_updated_at
    }

    /// Server UTC milliseconds for a local monotonic timestamp.
    pub fn to_server_ms(&self, local_ms: f64) -> f64 {
        local_ms + self.offset_ms
    }

    /// Local monotonic timestamp for a server UTC time.
    pub fn to_local_ms(&self, server_ms: f64) -> f64 {
        server_ms - self.offset_ms
    }

    pub fn reset(&mut self) {
        *self = ClockSync { max_rtt_ms: self.max_rtt_ms, window: self.window, max_age_ms: self.max_age_ms, min_samples: self.min_samples, hysteresis_ms: self.hysteresis_ms, ..ClockSync::new() };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Spot check: a burst with jitter and one delay-spike sample estimates the true offset
    // within a few milliseconds and ignores the outlier.
    #[test]
    fn offset_estimation_ignores_slow_outlier() {
        let mut clock = ClockSync::new();
        let true_offset = 12_345.0; // server ahead by ~12.3 s
        // (local send, uplink, server processing, downlink) for six exchanges.
        let hops = [(5.0, 0.4, 4.0), (9.0, 0.5, 7.0), (3.0, 0.3, 2.0), (180.0, 0.5, 190.0), (6.0, 0.2, 5.0), (4.0, 0.3, 4.0)];
        let mut now = 0.0;
        for (up, proc, down) in hops {
            let t0 = now;
            let t1 = t0 + up + true_offset;
            let t2 = t1 + proc;
            let t3 = t0 + up + proc + down;
            clock.add(ClockSample { t0, t1, t2, t3 }, t3);
            now += 1000.0;
        }
        assert!(clock.synced(now));
        assert!((clock.offset_ms() - true_offset).abs() < 3.0, "offset {} vs {}", clock.offset_ms(), true_offset);
        assert!(clock.rtt_ms() < 12.0, "best rtt {}", clock.rtt_ms());
        // Rejects an implausible RTT entirely.
        let bad = ClockSample { t0: 50_000.0, t1: 50_000.0 + true_offset, t2: 50_000.0 + true_offset, t3: 70_000.0 };
        assert!(!clock.add(bad, 70_000.0));
    }
}
