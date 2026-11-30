//! Which attempt an update decided: the one source of truth for `last`, the decision hold, the
//! lift clip's name, its CSV row and the timestamps line.
//!
//! An attempt is decided by an update when its result goes from undecided to decided between the
//! previous and the new meet and roster ([`between`]), whoever is on the platform afterwards. The
//! referee lights arriving (`MeetEvent::Decision`) decide the attempt they belong to (the lifter on
//! the platform before, when the next lifter was called in the same update) even before
//! LiftingCast records a result. When one update decides several, the one on the platform before
//! wins. Each attempt counts once ([`crate::overlay_state::Feed::decided`]), so the lights and
//! the result arriving in two updates, or a lagging roster, never decide it twice.
//!
//! The engine's `MeetEvent::Decision` (the replay) comes from `sd_core::diff` alone, which emits
//! one per attempt going from undecided to decided, result or lights, so nothing is added or
//! taken out here.

use sd_core::MeetEvent;
use sd_model::{Lift, Lifter, MeetState, RefCall, Roster, Verdict};

use crate::overlay_state::{lifter_of, verdict_of};

/// An attempt: lifter id, lift, number (1 to 3).
pub type Key = (String, Lift, u8);

/// One decided attempt.
#[derive(Clone, Debug, PartialEq)]
pub struct Found {
    /// The lifter with their attempts as known after the update.
    pub lifter: Lifter,
    pub lift: Lift,
    pub attempt: u8,
    pub result: Verdict,
    /// The lights, when they were seen for this attempt.
    pub lights: Option<[Verdict; 3]>,
    /// Each referee's call (with the cards) behind `lights`, when known.
    pub calls: Option<[RefCall; 3]>,
    /// The flight shown when the lifter was on the platform (the lifter's own when known).
    pub flight: String,
}

impl Found {
    pub fn key(&self) -> Key {
        (self.lifter.id.clone(), self.lift, self.attempt)
    }

    /// The decided attempt's entered weight.
    pub fn weight(&self) -> Option<f32> {
        self.lifter.attempts.of(self.lift)[usize::from(self.attempt.clamp(1, 3) - 1)].weight
    }

    /// `last` for the overlay.
    pub fn last(&self) -> sd_core::contract::Last {
        let l = &self.lifter;
        sd_core::contract::Last {
            id: l.id.clone(),
            name: l.name.clone(),
            team: l.team.clone(),
            class_label: l.class_label.clone(),
            lift: self.lift,
            attempt: self.attempt,
            weight: self.weight(),
            result: Some(self.result),
            lights: self.lights,
            calls: self.lights.and(self.calls),
            decision: None,
        }
    }

    /// The meet the decision hold shows: `base` (the meet the lifter was on the platform in) with
    /// this lifter current, this attempt and the lights.
    pub fn hold_meet(&self, base: &MeetState) -> MeetState {
        let mut m = base.clone();
        m.lift = self.lift;
        m.attempt = self.attempt;
        m.current_id = Some(self.lifter.id.clone());
        m.lights = self.lights;
        m.calls = self.lights.and(self.calls);
        m.clock = None;
        match m.lifters.iter_mut().find(|l| l.id == self.lifter.id) {
            Some(l) => l.attempts = self.lifter.attempts,
            None => m.lifters.insert(0, self.lifter.clone()),
        }
        m
    }
}

fn current_key(m: &MeetState) -> Option<Key> {
    Some((m.current_id.clone()?, m.lift, m.attempt.clamp(1, 3)))
}

/// A lifter as known from `meet` (fresher), else from `roster`.
fn view(meet: Option<&MeetState>, roster: Option<&Roster>, id: &str) -> Option<Lifter> {
    meet.and_then(|m| m.lifters.iter().find(|l| l.id == id).cloned()).or_else(|| roster.and_then(|r| r.first_entry(id)).map(lifter_of))
}

/// Every attempt whose result went from undecided to decided between `before` and `after`
/// (meet, roster), lifters of the previous meet first. Lifters unknown on either side are skipped.
pub fn between(before: (Option<&MeetState>, Option<&Roster>), after: (Option<&MeetState>, Option<&Roster>)) -> Vec<(Lifter, Lift, u8, Verdict)> {
    let mut ids: Vec<&str> = Vec::new();
    let meets = [before.0, after.0].into_iter().flatten().flat_map(|m| m.lifters.iter().map(|l| l.id.as_str()));
    // A lifter neither meet lists can only change between two rosters.
    let rosters = match (before.1, after.1) {
        (Some(_), Some(r)) => r.entrants.iter().map(|e| e.lifter_id.as_str()).collect::<Vec<_>>(),
        _ => Vec::new(),
    };
    for id in meets.chain(rosters) {
        if !ids.contains(&id) {
            ids.push(id);
        }
    }
    let mut out = Vec::new();
    for id in ids {
        let (Some(b), Some(a)) = (view(before.0, before.1, id), view(after.0, after.1, id)) else { continue };
        for lift in Lift::ALL {
            for (i, (was, now)) in b.attempts.of(lift).iter().zip(a.attempts.of(lift)).enumerate() {
                if let (None, Some(r)) = (was.result, now.result) {
                    out.push((a.clone(), lift, u8::try_from(i + 1).unwrap_or(3), r));
                }
            }
        }
    }
    out
}

/// What a meet update decided, if anything not decided before (`seen`). `roster` is the
/// LiftingCast roster, unchanged by the update.
pub fn on_meet(prev: Option<&MeetState>, next: &MeetState, roster: Option<&Roster>, events: &[MeetEvent], seen: &dyn Fn(&Key) -> bool) -> Option<Found> {
    let prev = prev?;
    let lit = events.iter().any(|e| matches!(e, MeetEvent::Decision { .. }));
    let called = events.contains(&MeetEvent::LifterCalled);
    // The lights belong to the lifter on the platform before when the next one was called with them.
    let owner = if called { prev } else { next };
    let owner_key = current_key(owner).filter(|_| lit && next.lights.is_some());
    let before_key = current_key(prev);
    let mut found: Vec<Found> = between((Some(prev), roster), (Some(next), roster))
        .into_iter()
        .map(|(lifter, lift, attempt, result)| {
            let flight = if lifter.flight.is_empty() { prev.flight.clone() } else { lifter.flight.clone() };
            Found { lifter, lift, attempt, result, lights: None, calls: None, flight }
        })
        .collect();
    if let Some(k) = &owner_key
        && !found.iter().any(|f| f.key() == *k)
        && let Some(l) = view(Some(next), roster, &k.0).or_else(|| owner.current().cloned())
        && let Some(lights) = next.lights
    {
        let slot = l.attempts.of(k.1)[usize::from(k.2 - 1)];
        let flight = if l.flight.is_empty() { owner.flight.clone() } else { l.flight.clone() };
        found.push(Found { result: slot.result.unwrap_or(verdict_of(lights)), lifter: l, lift: k.1, attempt: k.2, lights: None, calls: None, flight });
    }
    // Lights coming in always decide (as they did before: lights reset and given again count
    // again); a result only when that attempt was not decided before.
    found.retain(|f| !seen(&f.key()) || Some(f.key()) == owner_key);
    let pick = found
        .iter()
        .position(|f| Some(f.key()) == before_key)
        .or_else(|| found.iter().position(|f| Some(f.key()) == owner_key))
        .unwrap_or(0);
    if pick >= found.len() {
        return None;
    }
    let mut f = found.swap_remove(pick);
    (f.lights, f.calls) = if Some(f.key()) == owner_key {
        (next.lights, next.calls)
    } else if Some(f.key()) == before_key {
        (prev.lights, prev.calls)
    } else {
        (None, None)
    };
    // Lights from a source without calls: the decided attempt's own record may have them.
    if f.lights.is_some() && f.calls.is_none() {
        f.calls = f.lifter.attempts.of(f.lift)[usize::from(f.attempt.clamp(1, 3) - 1)].calls;
    }
    Some(f)
}

/// What a roster update decided, if anything not decided before (`seen`), with `meet` on top of
/// both rosters. Only lifters of the platform followed count (the roster has the whole meet,
/// every platform); none while the lifter on the platform is not in the roster. The lights are
/// not known this way.
pub fn on_roster(meet: Option<&MeetState>, old: &Roster, new: &Roster, seen: &dyn Fn(&Key) -> bool) -> Option<Found> {
    let before_key = meet.and_then(current_key);
    let platform = new.first_entry(before_key.as_ref()?.0.as_str())?.platform_id.clone();
    let mut found: Vec<Found> = between((meet, Some(old)), (meet, Some(new)))
        .into_iter()
        .filter(|(l, ..)| new.first_entry(&l.id).is_some_and(|e| e.platform_id == platform))
        .map(|(lifter, lift, attempt, result)| {
            let flight = lifter.flight.clone();
            Found { lifter, lift, attempt, result, lights: None, calls: None, flight }
        })
        .filter(|f| !seen(&f.key()))
        .collect();
    let pick = found.iter().position(|f| Some(f.key()) == before_key).unwrap_or(0);
    (pick < found.len()).then(|| found.swap_remove(pick))
}
