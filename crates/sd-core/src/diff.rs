//! Turns two consecutive `MeetState` snapshots into the events the engine reacts to.
//!
//! Rules (all comparisons are `prev` against `next`):
//! * With no `prev` (first snapshot after connecting) there are no events: the app cannot know
//!   what happened before it was looking.
//! * `LifterCalled`: `next.current_id` is `Some` and differs from `prev.current_id`.
//! * `ClockStarted`: `clock` went from `None` to `Some`, or a clock runs in both and the attempt
//!   on it (lifter, lift, attempt number) changed: the reader restarts the clock at 60 when the
//!   scorer changes the current attempt while LiftingCast's clock stays started.
//! * `Decision { good }`: at most one per update, only when an attempt goes from undecided to
//!   decided. Either the lights went from `None` to `Some` while `prev`'s current attempt was
//!   undecided, and they belong to it: the current attempt (lifter, lift, number) is the same in
//!   both, or a new lifter was called whose attempt is undecided (good: at least two Good
//!   lights); or, failing that, an attempt's result went from `None` to `Some` for a lifter
//!   listed in both snapshots, the lifter on the platform in `prev` looked at first, then
//!   `prev`'s order (good: the result is Good). While `prev` shows lights on an undecided current
//!   attempt, those lights were the decision and a result arriving is not a second one. Lights
//!   that come with a current attempt already decided (the scorer stepping back to a judged
//!   attempt, the reader showing its stored lights) are not a decision. A result cleared and
//!   given again (a genuine re-lift) is a new one.
//! * `FlightEnded`: a round (lift, attempt number, flight) ended if `prev` had at least one
//!   undecided entered attempt in it and `next` has none (and at least one is entered). The rounds
//!   looked at are those of the attempts that went undecided-to-decided in this update (the
//!   lifter's own flight, else `prev.flight`) and the round `prev` was in. A lifter listed in
//!   `prev` but not in `next` counts as `prev` shows them, except when `next` is still in the same
//!   lift and flight: then they have nothing left to lift in it and do not count. Lifters with an
//!   empty `flight` count as part of every flight. Fires at most once per update.
//! * `SessionEnded`: `next` is complete and `prev` was not. Complete means there is at least
//!   one lifter and every lifter's third deadlift has a result (which also covers "all nine
//!   attempts decided"). A lifter who never enters a third deadlift therefore keeps the
//!   session open.
//! * `LiftChanged`: `lift` changed. `FlightStarted`: the `flight` string changed.
//!
//! Order when several fire at once: `LifterCalled`, `Decision`, `FlightEnded`, `SessionEnded`,
//! `LiftChanged`, `FlightStarted`, `ClockStarted`. The new lifter comes first so that scenes
//! shown by the later events (leaderboard, coming up, flight intro) are not dismissed by it; a
//! lift change comes before the flight start so that Coming up goes on air and the flight intro
//! queues behind it instead of showing for an instant; and a clock start comes last.

use sd_model::{Lift, Lifter, MeetState, Verdict};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MeetEvent {
    LifterCalled,
    ClockStarted,
    Decision { good: bool },
    FlightEnded,
    FlightStarted,
    LiftChanged,
    SessionEnded,
}

/// Events implied by going from `prev` to `next`. See the module docs for the exact rules.
pub fn diff(prev: Option<&MeetState>, next: &MeetState) -> Vec<MeetEvent> {
    let Some(prev) = prev else {
        return Vec::new();
    };
    let mut events = Vec::new();
    if next.current_id.is_some() && next.current_id != prev.current_id {
        events.push(MeetEvent::LifterCalled);
    }
    let decided = newly_decided(prev, next);
    if let Some(good) = decision(prev, next, &decided) {
        events.push(MeetEvent::Decision { good });
    }
    if round_ended(prev, next, &decided) {
        events.push(MeetEvent::FlightEnded);
    }
    if is_complete(next) && !is_complete(prev) {
        events.push(MeetEvent::SessionEnded);
    }
    if next.lift != prev.lift {
        events.push(MeetEvent::LiftChanged);
    }
    if next.flight != prev.flight {
        events.push(MeetEvent::FlightStarted);
    }
    let restarted = prev.clock.is_some() && current_key(prev) != current_key(next);
    if next.clock.is_some() && (prev.clock.is_none() || restarted) {
        events.push(MeetEvent::ClockStarted);
    }
    events
}

/// An attempt: lifter id, lift, number (1 to 3).
type Key<'a> = (&'a str, Lift, u8);

/// One attempt that went from undecided to decided: its key, its lifter as `next` shows them,
/// and the result.
struct Decided<'a> {
    key: Key<'a>,
    lifter: &'a Lifter,
    result: Verdict,
}

fn current_key(m: &MeetState) -> Option<Key<'_>> {
    let id = m.current_id.as_deref()?;
    (1..=3).contains(&m.attempt).then_some((id, m.lift, m.attempt))
}

fn slot(lifter: &Lifter, lift: Lift, attempt: u8) -> &sd_model::Attempt {
    &lifter.attempts.of(lift)[usize::from(attempt.clamp(1, 3) - 1)]
}

/// Attempts whose result went from `None` to `Some`, for lifters listed in both snapshots: the
/// lifter on the platform in `prev` first, then `prev`'s order.
fn newly_decided<'a>(prev: &'a MeetState, next: &'a MeetState) -> Vec<Decided<'a>> {
    let mut ids: Vec<&str> = prev.current_id.iter().map(String::as_str).collect();
    for l in &prev.lifters {
        if !ids.contains(&l.id.as_str()) {
            ids.push(&l.id);
        }
    }
    let mut out = Vec::new();
    for id in ids {
        let (Some(before), Some(after)) = (prev.lifters.iter().find(|l| l.id == id), next.lifters.iter().find(|l| l.id == id)) else {
            continue;
        };
        for lift in Lift::ALL {
            for (n, (was, now)) in (1u8..).zip(before.attempts.of(lift).iter().zip(after.attempts.of(lift))) {
                if let (None, Some(result)) = (was.result, now.result) {
                    out.push(Decided { key: (after.id.as_str(), lift, n), lifter: after, result });
                }
            }
        }
    }
    out
}

/// The update's one decision, if any: `Some(good)`. See the module docs.
fn decision(prev: &MeetState, next: &MeetState, decided: &[Decided]) -> Option<bool> {
    let before = current_key(prev);
    let same_attempt = before.is_some() && before == current_key(next);
    let undecided_before = prev.current().is_some_and(|l| slot(l, prev.lift, prev.attempt).result.is_none());
    // Lights shown with a newly called lifter whose attempt is undecided are not that attempt's
    // stored judgment: they are the lights of the lifter called away.
    let undecided_now = next.current().is_some_and(|l| slot(l, next.lift, next.attempt).result.is_none());
    let owner_known = same_attempt || (next.current_id != prev.current_id && undecided_now);
    if let (true, true, None, Some(lights)) = (owner_known, undecided_before, prev.lights, next.lights) {
        return Some(lights.iter().filter(|v| **v == Verdict::Good).count() >= 2);
    }
    // Lights in `prev` on an undecided current attempt already made this decision: the result
    // that follows them is not a second one.
    if prev.lights.is_some() && undecided_before {
        return None;
    }
    decided.first().map(|d| d.result == Verdict::Good)
}

/// `(entered, undecided)` attempts of one round over `lifters`.
fn round_counts<'a>(lifters: impl Iterator<Item = &'a Lifter>, lift: Lift, attempt: u8, flight: &str) -> (usize, usize) {
    lifters
        .filter(|l| l.flight.is_empty() || l.flight == flight)
        .map(|l| slot(l, lift, attempt))
        .filter(|a| a.weight.is_some())
        .fold((0, 0), |(entered, undecided), a| (entered + 1, undecided + usize::from(a.result.is_none())))
}

/// The round `(lift, attempt, flight)` ended in this update. See the module docs.
fn ended(prev: &MeetState, next: &MeetState, lift: Lift, attempt: u8, flight: &str) -> bool {
    if !(1..=3).contains(&attempt) {
        return false;
    }
    let (_, undecided_before) = round_counts(prev.lifters.iter(), lift, attempt, flight);
    // Lifters `next` no longer lists, while it is still in that lift and flight, have nothing
    // left to lift there; otherwise they count as `prev` shows them.
    let same_part = next.lift == lift && next.flight == flight;
    let gone = prev.lifters.iter().filter(|l| !same_part && !next.lifters.iter().any(|n| n.id == l.id));
    let (entered_after, undecided_after) = round_counts(next.lifters.iter().chain(gone), lift, attempt, flight);
    undecided_before > 0 && entered_after > 0 && undecided_after == 0
}

fn round_ended(prev: &MeetState, next: &MeetState, decided: &[Decided]) -> bool {
    let flight_of = |l: &Lifter| if l.flight.is_empty() { prev.flight.clone() } else { l.flight.clone() };
    decided.iter().any(|d| ended(prev, next, d.key.1, d.key.2, &flight_of(d.lifter)))
        || ended(prev, next, prev.lift, prev.attempt, &prev.flight)
}

fn is_complete(meet: &MeetState) -> bool {
    !meet.lifters.is_empty() && meet.lifters.iter().all(|l| l.attempts.dead[2].result.is_some())
}

#[cfg(test)]
mod tests;
