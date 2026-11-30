//! The Auto test ([`Sim::auto_test`]): a small practice meet that makes every Automation rule
//! fire at least once, in the roster mode ([`Sim::from_roster`]).
//!
//! One session on one platform, flights A, B and C of three invented lifters each ([`LIFTERS`],
//! men and women in two classes, so the leaderboard has rows that change places), all taking
//! squat, bench and deadlift. The order is the roster
//! mode's: per lift, flight A then B then C, three rounds each. Each lifter's third attempt in a
//! lift is 2.5 kg above their invented best ([`plan`]), so a good third attempt is a personal
//! record; openers and seconds are below the best.
//!
//! Timings (seconds; each pause gets up to one second more from the seed): the lights hold 5 s,
//! the next lifter is called, and the clock starts [`NORMAL_S`] later, with room for the replay
//! (4 s after the lights, 11 s on screen). The lift comes 6 to 10 s into the clock, the lights 2 s
//! after it. Longer pauses where automated scenes play, so none covers a lifter:
//! * after the last attempt of a round, [`ROUND_S`] (the replay, then a 12 s leaderboard);
//! * at a flight change, [`FLIGHT_S`] (the replay, the leaderboard and a 15 s flight intro);
//! * at the change to bench, [`LIFT_S`] (Coming up until the clock starts); the first lift of a
//!   new lift comes 17 to 19 s into the clock, after the flight intro that follows Coming up has
//!   reached the replay cut-off (15 s);
//! * at the change to deadlift, a LiftingCast style break timer ([`Sim::break_timer`]):
//!   [`BREAK_AFTER_S`] after the call it starts at [`BREAK_FROM`] and counts down, after
//!   [`BREAK_RUN_S`] it stops, and [`BREAK_TO_CLOCK_S`] later the clock starts.
//!
//! A pause in the data, once: in flight B's first bench round, when its second lifter is called,
//! the sim stops changing for [`SILENCE_S`] ([`Sim::silence`] says how long it has been silent),
//! then goes on where it stood. In "Step by hand" neither scripted moment is reported.

use std::collections::BTreeMap;

use sd_model::{Entrant, Lift, LiftSet, Roster};

use super::{Phase, Plan, Sim};

/// The Auto test's seed: with it the meet shows a 3-0 and a 2-1 good lift, a 1-2 and a 0-3 no
/// lift, and every card colour (asserted in the tests).
pub const SEED: u64 = 0x0A07_0001;

/// The platform and session of the invented meet.
pub const PLATFORM: &str = "p1";
pub const SESSION: u32 = 1;

/// Seconds from a call to the clock: a lifter within a round.
pub const NORMAL_S: f32 = 12.0;
/// The first call of the meet.
pub const FIRST_S: f32 = 15.0;
/// The first lifter of a new round of the same flight.
pub const ROUND_S: f32 = 26.0;
/// The first lifter of the next flight, same lift.
pub const FLIGHT_S: f32 = 42.0;
/// The first lifter of the bench (the lift changed, no break timer).
pub const LIFT_S: f32 = 40.0;
/// The break timer at the change to deadlift: it starts this long after the call.
pub const BREAK_AFTER_S: f32 = 25.0;
/// It runs this long.
pub const BREAK_RUN_S: f32 = 45.0;
/// The clock starts this long after it stops.
pub const BREAK_TO_CLOCK_S: f32 = 10.0;
/// Its first value, seconds left.
pub const BREAK_FROM: u32 = 120;
/// The pause in the data.
pub const SILENCE_S: f32 = 30.0;

/// One invented lifter: `best` is the invented best on record per lift (squat, bench, deadlift),
/// which the app's invented history holds when `history` is true.
#[derive(Clone, Copy, Debug)]
pub struct Invented {
    pub id: &'static str,
    pub name: &'static str,
    pub team: &'static str,
    /// `"MALE"` or `"FEMALE"`.
    pub sex: &'static str,
    pub class: &'static str,
    pub flight: &'static str,
    pub lot: u32,
    pub best: [f32; 3],
    pub history: bool,
}

const fn person(id: &'static str, name: &'static str, team: &'static str, sex: &'static str, class: &'static str, flight: &'static str, lot: u32, best: [f32; 3], history: bool) -> Invented {
    Invented { id, name, team, sex, class, flight, lot, best, history }
}

/// The nine invented lifters (names from `MeetState::sample()` and the demo, three more made up).
pub const LIFTERS: [Invented; 9] = [
    person("l1", "Mateo Villarreal", "Northside Barbell", "MALE", "93", "A", 14, [212.5, 140.0, 245.0], true),
    person("l5", "Priya Raman", "Iron Works", "FEMALE", "72", "A", 11, [117.5, 67.5, 142.5], true),
    person("l7", "Wren Castellano", "Riverside Strength", "FEMALE", "72", "A", 4, [105.0, 60.0, 130.0], true),
    person("l2", "Daniel Okafor", "Eastgate Barbell", "MALE", "93", "B", 3, [220.0, 145.0, 250.0], true),
    person("l6", "Hollis Teague", "Northside Barbell", "FEMALE", "72", "B", 6, [125.0, 72.5, 150.0], true),
    person("l8", "Bastian Okoro", "Iron Works", "MALE", "93", "B", 9, [235.0, 150.0, 265.0], true),
    person("l3", "Tran Minh Khoa", "Iron Works", "MALE", "93", "C", 21, [227.5, 152.5, 260.0], true),
    person("l4", "Elias Brandt", "Riverside Strength", "MALE", "93", "C", 8, [245.0, 160.0, 280.0], true),
    person("l9", "Rosalind Achebe", "Eastgate Barbell", "FEMALE", "72", "C", 17, [130.0, 75.0, 155.0], false),
];

fn round_to_2_5(kg: f32) -> f32 {
    (kg / 2.5).round() * 2.5
}

/// The three planned weights for a lift whose best on record is `best`: the opener about 90 % of
/// it, the second about 96 % (below the best), the third 2.5 kg above the best.
pub fn weights(best: f32) -> [f32; 3] {
    let a1 = round_to_2_5(best * 0.9);
    let a2 = round_to_2_5(best * 0.96).min(best - 2.5).max(a1 + 2.5);
    [a1, a2, best + 2.5]
}

/// One invented lifter's plan.
pub fn plan(p: &Invented) -> Plan {
    Plan { squat: Some(weights(p.best[0])), bench: Some(weights(p.best[1])), dead: Some(weights(p.best[2])) }
}

/// Every invented lifter's plan, by lifter id.
pub fn plans() -> BTreeMap<String, Plan> {
    LIFTERS.iter().map(|p| (p.id.to_owned(), plan(p))).collect()
}

/// The invented meet's roster: one entry per lifter, nothing entered.
pub fn roster() -> Roster {
    let entrants = LIFTERS
        .iter()
        .map(|p| {
            let women = p.sex == "FEMALE";
            let division = if women { "Women's Raw Open" } else { "Men's Raw Open" };
            let limit: f32 = p.class.parse().unwrap_or(80.0);
            Entrant {
                lifter_id: p.id.into(),
                name: p.name.into(),
                team: p.team.into(),
                division_id: if women { "dw".into() } else { "dm".into() },
                division: division.into(),
                weight_class: p.class.into(),
                class_label: format!("{division} {} kg", p.class),
                lifts: LiftSet::default(),
                score_by: "TOTAL".into(),
                session: Some(SESSION),
                flight: p.flight.into(),
                platform_id: PLATFORM.into(),
                lot: p.lot,
                body_weight: Some(limit - 1.2),
                sex: p.sex.into(),
                raw_or_equipped: "RAW".into(),
                ..Entrant::default()
            }
        })
        .collect();
    Roster { entrants, units: "KG".into(), federation: "USAPL".into() }
}

/// What the last call was, for its pause.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Call {
    First,
    Normal,
    Round,
    Flight,
    Lift,
    /// The change to deadlift, with the break timer.
    Break,
}

/// The Auto test's own state inside [`Sim`].
#[derive(Clone, Debug)]
pub(super) struct Tour {
    /// Lift, flight and round of the last call.
    last: Option<(Lift, String, u8)>,
    call: Call,
    /// Seconds silent so far, while the data pauses.
    pub(super) silence: Option<f32>,
    /// The pause has happened (it happens once).
    silenced: bool,
}

impl Sim {
    /// The Auto test (see the module docs). `None` only if the invented roster could not lift.
    pub fn auto_test(seed: u64) -> Option<Sim> {
        let mut sim = Sim::from_roster(&roster(), Some(PLATFORM), &plans(), seed)?;
        sim.tour = Some(Box::new(Tour { last: None, call: Call::First, silence: None, silenced: false }));
        // The first call again, with the Auto test's pause.
        sim.call_current();
        Some(sim)
    }

    /// A sim made with [`Sim::auto_test`].
    pub fn is_auto_test(&self) -> bool {
        self.tour.is_some()
    }

    /// The scripted LiftingCast break timer: seconds left while it runs (see the module docs).
    pub fn break_timer(&self) -> Option<u32> {
        let t = self.tour.as_ref()?;
        if t.call != Call::Break || self.phase != Phase::Called || self.hand {
            return None;
        }
        let into = self.t - BREAK_AFTER_S;
        (into >= 0.0 && into < BREAK_RUN_S).then(|| BREAK_FROM.saturating_sub(into.floor() as u32))
    }

    /// Seconds the data has been silent, while the scripted pause runs.
    pub fn silence(&self) -> Option<f32> {
        self.tour.as_ref().filter(|_| !self.hand)?.silence
    }

    /// Takes the pause's time out of `left` (nothing changes meanwhile). The rest is returned.
    pub(super) fn hold(&mut self, left: f32) -> f32 {
        let Some(t) = self.tour.as_mut() else { return left };
        let Some(s) = t.silence.as_mut() else { return left };
        let take = left.min(SILENCE_S - *s);
        *s += take;
        if *s >= SILENCE_S {
            t.silence = None;
        }
        left - take
    }

    /// The pause from this call to the clock, by what changed since the last call; starts the
    /// pause in the data at its call.
    pub(super) fn tour_call_pause(&mut self) -> f32 {
        let (lift, flight, round) = (self.meet.lift, self.meet.flight.clone(), self.meet.attempt);
        let pos = self.pos;
        let jitter = self.unit();
        let Some(t) = self.tour.as_mut() else { return NORMAL_S };
        t.call = match &t.last {
            None => Call::First,
            Some((l, _, _)) if *l != lift && lift == Lift::Dead => Call::Break,
            Some((l, _, _)) if *l != lift => Call::Lift,
            Some((_, f, _)) if *f != flight => Call::Flight,
            Some((_, _, r)) if *r != round => Call::Round,
            Some(_) => Call::Normal,
        };
        if t.call == Call::Normal && !t.silenced && lift == Lift::Bench && flight == "B" && round == 1 && pos == 1 {
            t.silence = Some(0.0);
            t.silenced = true;
        }
        t.last = Some((lift, flight, round));
        let base = match t.call {
            Call::First => FIRST_S,
            Call::Normal => NORMAL_S,
            Call::Round => ROUND_S,
            Call::Flight => FLIGHT_S,
            Call::Lift => LIFT_S,
            Call::Break => BREAK_AFTER_S + BREAK_RUN_S + BREAK_TO_CLOCK_S,
        };
        base + jitter
    }

    /// Clock seconds before the lift: 6 to 10, or 17 to 19 for the first lift of a new lift.
    pub(super) fn tour_lift_at(&mut self) -> f32 {
        let after_change = self.tour.as_ref().is_some_and(|t| matches!(t.call, Call::Lift | Call::Break));
        let u = self.unit();
        if after_change { 17.0 + u * 2.0 } else { 6.0 + u * 4.0 }
    }

    /// The pause in the data ends at once (a skip).
    pub(super) fn end_silence(&mut self) {
        if let Some(t) = self.tour.as_mut() {
            t.silence = None;
        }
    }
}

#[cfg(test)]
mod tests;
