//! "Skip to the last lift of this flight" ([`Sim::skip`]), for the roster mode (a rehearsal or the
//! Auto test): the current flight's current lift jumps to its last attempt.
//!
//! Every attempt of the flight in this lift before the last one is decided good at its entered
//! weight, else its planned one (the next weight entered as after a good lift: the plan's, at
//! least 2.5 above). Round 3 runs in weight order (lot breaks ties); its last lifter is then
//! called as any lifter is, with their third attempt undecided, so the flight's own ending
//! (lights, replay, leaderboard, the next flight or lift) plays out as it would. The roster
//! follows. Nothing earlier or later in the meet changes. A scripted pause in the data ends.

use sd_model::{Attempt, Lifter, Verdict};

use super::{MIN_STEP, Phase, Sim};

impl Sim {
    /// Skips to the last attempt of the current flight in the current lift (see the module docs).
    /// `false` (nothing changed) outside the roster mode, once the meet is done, or when that
    /// attempt is already on the platform or decided.
    pub fn skip(&mut self) -> bool {
        let Some(r) = &self.rounds else { return false };
        if self.phase == Phase::Done || self.meet.lifters.is_empty() {
            return false;
        }
        let lift = self.meet.lift;
        let mut lifters = self.meet.lifters.clone();
        for l in &mut lifters {
            let planned = r.plans.get(&l.id).and_then(|p| p.of(lift));
            let slots = l.attempts.of_mut(lift);
            for i in 0..2 {
                let w = slots[i].weight.or(planned.map(|p| p[i]));
                if slots[i].result.is_none() {
                    slots[i] = Attempt { weight: w, result: Some(Verdict::Good), calls: None };
                }
                if slots[i + 1].result.is_none() && slots[i + 1].weight.is_none() {
                    let good = slots[i].result == Some(Verdict::Good);
                    slots[i + 1].weight = match (w, planned) {
                        (Some(w), Some(p)) if good => Some(p[i + 1].max(w + MIN_STEP)),
                        (Some(w), None) if good => Some(w + MIN_STEP),
                        (w, _) => w,
                    };
                }
            }
        }
        let third = |l: &Lifter| l.attempts.of(lift)[2].weight.unwrap_or(f32::MAX);
        lifters.sort_by(|a, b| third(a).total_cmp(&third(b)).then(a.lot.cmp(&b.lot)));
        let Some(last) = lifters.last().map(|l| l.id.clone()) else { return false };
        if lifters.last().is_some_and(|l| l.attempts.of(lift)[2].result.is_some()) {
            return false;
        }
        if self.meet.attempt == 3 && self.meet.current_id.as_deref() == Some(last.as_str()) && self.meet.lights.is_none() {
            return false;
        }
        let n = lifters.len();
        for l in lifters.iter_mut().take(n - 1) {
            let a = &mut l.attempts.of_mut(lift)[2];
            if a.result.is_none() {
                a.result = Some(Verdict::Good);
            }
        }
        self.meet.lifters = lifters;
        if let Some(r) = &mut self.rounds {
            for l in &self.meet.lifters {
                r.store(l);
            }
        }
        self.meet.attempt = 3;
        self.meet.lights = None;
        self.meet.calls = None;
        self.meet.clock = None;
        self.hand_clock = None;
        self.end_silence();
        self.pos = n - 1;
        self.t = 0.0;
        self.call_current();
        true
    }
}
