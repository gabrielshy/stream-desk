//! Hand controls for a rehearsal or the demo meet ("Step by hand"): commands on [`Sim`] that set
//! what the simulator shows, and the pure "quick set" arithmetic behind the app's buttons.
//!
//! In hand mode ([`Sim::set_hand`]) [`Sim::advance`] no longer calls lifters, starts clocks or
//! decides; it only counts down a clock started by hand ([`Sim::start_clock`]), stopping at 0.
//! Every command changes `meet` (and the roster in roster mode) the way the automatic cycle
//! would, so the caller feeds the new `meet` through the same path as simulated data.
//!
//! Quick sets: [`lift_pr_weight`] (best on record plus one increment, rounded up to it),
//! [`total_pr_weight`] (the smallest weight whose total beats the best total on record, given the
//! lifter's best of the other two lifts today) and [`move_up_weight`] (the smallest weight, in
//! increments above the bar, whose place if good is better than the place the bar's weight
//! gives).

use sd_model::{Lift, RefCall, Roster, Verdict};

use super::{CLOCK_START, MIN_STEP, Phase, Sim};
use crate::standings::roster::place_if_successful;

impl Sim {
    /// Hand mode on or off. Off resumes the automatic cycle from the current phase.
    pub fn set_hand(&mut self, on: bool) {
        self.hand = on;
        self.hand_clock = None;
        if on {
            return;
        }
        // Back to automatic: a decided attempt moves on as after its lights; otherwise the
        // lifter's clock starts again from where the cycle stands.
        self.t = 0.0;
        if self.meet.lights.is_some() {
            self.phase = Phase::Lights;
        } else if self.meet.clock.is_some() {
            self.phase = Phase::Clock;
        } else if self.phase != Phase::Done {
            self.phase = Phase::Called;
        }
    }

    pub fn is_hand(&self) -> bool {
        self.hand
    }

    /// The hand clock: (seconds left as shown, running).
    pub(super) fn hand_tick(&mut self, secs: f32) -> bool {
        let Some(left) = self.hand_clock.as_mut() else { return false };
        let before = self.meet.clock;
        *left = (*left - secs).max(0.0);
        let shown = left.ceil() as u32;
        self.meet.clock = Some(shown);
        if shown == 0 {
            self.hand_clock = None;
        }
        self.meet.clock != before
    }

    /// The lifter on the platform: lifter `id` of the flight (lights cleared, clock stopped).
    pub fn select(&mut self, id: &str) -> bool {
        let Some(i) = self.meet.lifters.iter().position(|l| l.id == id) else { return false };
        self.pos = i;
        self.meet.current_id = Some(id.to_owned());
        if self.rounds.is_some() {
            self.meet.division = self.meet.lifters[i].class_label.clone();
        }
        self.meet.lights = None;
        self.meet.calls = None;
        self.meet.clock = None;
        self.hand_clock = None;
        self.phase = Phase::Called;
        true
    }

    /// The next (or, with `back`, the previous) lifter in the lifting order, wrapping round.
    pub fn step_lifter(&mut self, back: bool) -> bool {
        let n = self.meet.lifters.len();
        if n == 0 {
            return false;
        }
        let i = if back { (self.pos + n - 1) % n } else { (self.pos + 1) % n };
        let id = self.meet.lifters[i].id.clone();
        self.select(&id)
    }

    fn slot(&self) -> usize {
        usize::from(self.meet.attempt.clamp(1, 3) - 1)
    }

    /// The weight on the bar for the current lifter's attempt (rounded to 0.5, at least 1).
    pub fn set_weight(&mut self, w: f32) -> bool {
        let (lift, slot) = (self.meet.lift, self.slot());
        let Some(l) = self.meet.lifters.get_mut(self.pos) else { return false };
        let w = ((w.max(1.0)) * 2.0).round() / 2.0;
        l.attempts.of_mut(lift)[slot].weight = Some(w);
        let l = l.clone();
        if let Some(r) = &mut self.rounds {
            r.store(&l);
        }
        true
    }

    /// Starts the lifter's clock (from [`CLOCK_START`], or where it stands), counting down while
    /// time advances.
    pub fn start_clock(&mut self) {
        let from = self.meet.clock.filter(|c| *c > 0).unwrap_or(CLOCK_START);
        self.meet.clock = Some(from);
        self.hand_clock = Some(from as f32);
    }

    /// Stops the clock and takes it off.
    pub fn stop_clock(&mut self) {
        self.meet.clock = None;
        self.hand_clock = None;
    }

    /// Sets the clock to `secs` and runs it.
    pub fn set_clock(&mut self, secs: u32) {
        self.meet.clock = Some(secs);
        self.hand_clock = Some(secs as f32);
    }

    /// Decides the current attempt with these calls (their `good` are the lights): the result,
    /// the lights and cards, and the next attempt's weight, as the automatic cycle does.
    pub fn decide(&mut self, calls: [RefCall; 3]) -> bool {
        if self.meet.lifters.get(self.pos).is_none() {
            return false;
        }
        self.hand_clock = None;
        self.meet.clock = None;
        let lights = calls.map(|c| if c.good { Verdict::Good } else { Verdict::Bad });
        self.record_decision(lights, calls);
        self.phase = Phase::Lights;
        self.t = 0.0;
        true
    }

    /// Puts the current attempt back to undecided (lights, cards and result cleared), so the same
    /// lift can be shown again.
    pub fn clear_decision(&mut self) -> bool {
        let (lift, slot) = (self.meet.lift, self.slot());
        let Some(l) = self.meet.lifters.get_mut(self.pos) else { return false };
        let a = &mut l.attempts.of_mut(lift)[slot];
        a.result = None;
        a.calls = None;
        let l = l.clone();
        if let Some(r) = &mut self.rounds {
            r.store(&l);
        }
        self.meet.lights = None;
        self.meet.calls = None;
        self.phase = Phase::Called;
        true
    }

    /// Jumps to `lift`, round `round` (1 to 3): every attempt before it in the meet is filled in
    /// as good at the planned weights (the demo: the opener plus 5 a step), later ones cleared,
    /// and the round starts with its first lifter. In roster mode the flight of the same session
    /// that lifts `lift` is entered. `false` when nobody takes that lift.
    pub fn jump(&mut self, lift: Lift, round: u8) -> bool {
        let round = round.clamp(1, 3);
        if let Some(r) = &self.rounds {
            let now = r.groups.get(r.at).cloned();
            let target = r
                .groups
                .iter()
                .position(|g| g.1 == lift && now.as_ref().is_some_and(|n| n.0 == g.0 && n.2 == g.2))
                .or_else(|| r.groups.iter().position(|g| g.1 == lift && now.as_ref().is_some_and(|n| n.0 == g.0)))
                .or_else(|| r.groups.iter().position(|g| g.1 == lift));
            let Some(at) = target else { return false };
            if let Some(r) = &mut self.rounds {
                r.at = at;
                fill(&mut r.roster, &r.plans, lift, round);
            }
            self.enter_group();
        } else {
            for l in &mut self.meet.lifters {
                let opener = l.attempts.squat[0].weight.unwrap_or(150.0);
                for lf in Lift::ALL {
                    let first = l.attempts.of(lf)[0].weight.unwrap_or(match lf {
                        Lift::Squat => opener,
                        Lift::Bench => super::round_to_2_5(opener * 0.65),
                        Lift::Dead => super::round_to_2_5(opener * 1.1),
                    });
                    let planned = [first, first + 5.0, first + 10.0];
                    let slots = l.attempts.of_mut(lf);
                    for (i, s) in slots.iter_mut().enumerate() {
                        fill_slot(s, lf, i, lift, round, planned[i]);
                    }
                }
            }
            self.meet.lift = lift;
        }
        self.meet.attempt = round;
        self.meet.lights = None;
        self.meet.calls = None;
        self.meet.clock = None;
        self.hand_clock = None;
        self.start_round();
        true
    }
}

/// One slot for [`Sim::jump`]: before (`lift`, `round`) good at `planned`, from it on undecided
/// (only the slot of the round itself keeps a weight).
fn fill_slot(s: &mut sd_model::Attempt, lf: Lift, i: usize, lift: Lift, round: u8, planned: f32) {
    let rank = |l: Lift| Lift::ALL.iter().position(|x| *x == l).unwrap_or(0);
    let before = rank(lf) < rank(lift) || (lf == lift && i + 1 < usize::from(round));
    if before {
        *s = sd_model::Attempt { weight: Some(planned), result: Some(Verdict::Good), calls: None };
    } else if lf == lift && i + 1 == usize::from(round) {
        *s = sd_model::Attempt { weight: Some(s.weight.unwrap_or(planned).max(planned)), result: None, calls: None };
    } else {
        *s = sd_model::Attempt::default();
    }
}

/// The roster mode's [`Sim::jump`]: every entrant's attempts by plan.
fn fill(roster: &mut Roster, plans: &std::collections::BTreeMap<String, super::Plan>, lift: Lift, round: u8) {
    for e in &mut roster.entrants {
        let Some(plan) = plans.get(&e.lifter_id) else { continue };
        for lf in Lift::ALL {
            let Some(p) = plan.of(lf).filter(|_| e.lifts.includes(lf)) else {
                *e.attempts.of_mut(lf) = Default::default();
                continue;
            };
            let slots = e.attempts.of_mut(lf);
            for (i, s) in slots.iter_mut().enumerate() {
                fill_slot(s, lf, i, lift, round, p[i]);
            }
        }
    }
}

/// `w` rounded UP to a multiple of `step`.
fn up_to(w: f32, step: f32) -> f32 {
    let step = if step > 0.0 { step } else { MIN_STEP };
    (w / step - 1e-4).ceil() * step
}

/// "Set a lift PR": the best on record in the lift plus one increment, rounded up to it. `None`
/// without a best on record.
pub fn lift_pr_weight(best_on_record: Option<f32>, step: f32) -> Option<f32> {
    let b = best_on_record.filter(|b| *b > 0.0)?;
    Some(up_to(b + step, step))
}

/// "Set a total PR": the smallest weight (in increments) that, with `others` (the lifter's best
/// of the other two lifts today), makes a total above the best total on record. `None` without a
/// total on record or while either other lift has no good attempt.
pub fn total_pr_weight(record_total: Option<f32>, others: [Option<f32>; 2], step: f32) -> Option<f32> {
    let t = record_total.filter(|t| *t > 0.0)?;
    let sum = others[0]? + others[1]?;
    let need = up_to((t - sum).max(0.0) + step * 0.01, step);
    Some(need.max(step))
}

/// "Move up": the smallest weight above `from` (in increments, at most `max`) whose place if good
/// is better than the place at `from`: (weight, place at `from`, place at the weight). `None`
/// when `from`'s place is first already, the lifter or attempt is unknown, or no weight up to
/// `max` changes the place.
pub fn move_up_weight(roster: &Roster, id: &str, lift: Lift, attempt: u8, from: f32, step: f32, max: f32) -> Option<(f32, u32, u32)> {
    let idx = usize::from(attempt).checked_sub(1).filter(|i| *i < 3)?;
    let mut r = roster.clone();
    let set = |r: &mut Roster, w: f32| {
        for e in r.entrants.iter_mut().filter(|e| e.lifter_id == id) {
            let a = &mut e.attempts.of_mut(lift)[idx];
            a.weight = Some(w);
            a.result = None;
        }
    };
    set(&mut r, from);
    let at = place_if_successful(&r, id, lift, attempt)?;
    if at <= 1 {
        return None;
    }
    let step = if step > 0.0 { step } else { MIN_STEP };
    let mut w = up_to(from + step, step);
    while w <= max {
        set(&mut r, w);
        if let Some(p) = place_if_successful(&r, id, lift, attempt).filter(|p| *p < at) {
            return Some((w, at, p));
        }
        w += step;
    }
    None
}
