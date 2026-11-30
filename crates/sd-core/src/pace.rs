//! Pace of the platform: average seconds per attempt over the last decisions, and the time left
//! in the flight at that pace. The caller passes the time of each decision in seconds (any
//! steady clock: stream seconds, recording time); nothing here reads a clock.
//!
//! A long gap (a break, a reload of the bar) between two decisions counts like any other, so the
//! caller should [`Estimate::clear`] at the start of a flight or after a break.

use std::collections::VecDeque;

/// Decisions kept by [`Estimate::default`].
pub const DEFAULT_WINDOW: usize = 10;

#[derive(Clone, Debug, PartialEq)]
pub struct Estimate {
    /// The most decisions kept (at least 2).
    window: usize,
    /// Decision times, oldest first, never decreasing.
    times: VecDeque<f64>,
}

impl Default for Estimate {
    fn default() -> Self {
        Estimate::new(DEFAULT_WINDOW)
    }
}

impl Estimate {
    /// Averages over the last `window` decisions (values below 2 count as 2: one interval).
    pub fn new(window: usize) -> Estimate {
        let window = window.max(2);
        Estimate { window, times: VecDeque::with_capacity(window) }
    }

    /// Records a decision at `secs`. Times that are not finite, or earlier than the last one
    /// recorded, are ignored.
    pub fn push(&mut self, secs: f64) {
        if !secs.is_finite() || self.times.back().is_some_and(|last| secs < *last) {
            return;
        }
        if self.times.len() == self.window {
            self.times.pop_front();
        }
        self.times.push_back(secs);
    }

    /// Forgets every decision.
    pub fn clear(&mut self) {
        self.times.clear();
    }

    /// Decisions currently kept.
    pub fn len(&self) -> usize {
        self.times.len()
    }

    pub fn is_empty(&self) -> bool {
        self.times.is_empty()
    }

    /// Average seconds between consecutive kept decisions; `None` with fewer than two.
    pub fn secs_per_attempt(&self) -> Option<f64> {
        let (first, last) = (self.times.front()?, self.times.back()?);
        let intervals = self.times.len().checked_sub(1).filter(|n| *n > 0)?;
        Some((last - first) / intervals as f64)
    }

    /// Estimated whole seconds (rounded) until the flight ends, given the attempts still to be
    /// decided in it; `None` until the pace is known. 0 attempts left gives 0.
    pub fn secs_to_end_of_flight(&self, attempts_left: u32) -> Option<u32> {
        if attempts_left == 0 {
            return Some(0);
        }
        let secs = self.secs_per_attempt()? * f64::from(attempts_left);
        Some(if secs >= f64::from(u32::MAX) { u32::MAX } else { secs.round().max(0.0) as u32 })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_pace_until_two_decisions() {
        let mut p = Estimate::default();
        assert_eq!(p.secs_per_attempt(), None);
        assert_eq!(p.secs_to_end_of_flight(5), None);
        p.push(100.0);
        assert_eq!(p.secs_per_attempt(), None);
        assert_eq!(p.secs_to_end_of_flight(0), Some(0));
        p.push(160.0);
        assert_eq!(p.secs_per_attempt(), Some(60.0));
        assert_eq!(p.secs_to_end_of_flight(5), Some(300));
    }

    #[test]
    fn averages_over_the_last_n_only() {
        let mut p = Estimate::new(3);
        for t in [0.0, 200.0, 260.0, 300.0] {
            p.push(t);
        }
        assert_eq!(p.len(), 3);
        // Kept 200, 260, 300: two intervals, 100 s.
        assert_eq!(p.secs_per_attempt(), Some(50.0));
        assert_eq!(p.secs_to_end_of_flight(3), Some(150));
    }

    #[test]
    fn odd_times_are_ignored_and_clear_resets() {
        let mut p = Estimate::new(0);
        p.push(10.0);
        p.push(f64::NAN);
        p.push(f64::INFINITY);
        p.push(5.0);
        p.push(10.0);
        assert_eq!(p.secs_per_attempt(), Some(0.0), "window counts as 2; equal times allowed");
        p.push(55.5);
        assert_eq!(p.secs_per_attempt(), Some(45.5));
        assert_eq!(p.secs_to_end_of_flight(3), Some(137), "136.5 rounds to 137");
        assert_eq!(p.secs_to_end_of_flight(u32::MAX), Some(u32::MAX));
        p.clear();
        assert!(p.is_empty());
        assert_eq!(p.secs_per_attempt(), None);
    }
}
