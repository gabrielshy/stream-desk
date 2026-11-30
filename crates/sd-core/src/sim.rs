//! A deterministic meet simulator, for driving the UI without LiftingCast.
//!
//! One flight of six invented lifters (four men from `MeetState::sample()`, two women in a
//! second class) lifts squat, bench and deadlift, three attempts each. Per lifter the cycle is:
//! lifter called, a 25 to 40 s pause (bar loading; pseudo-random from the seed), clock starts at
//! 60 and counts down, the lift happens 12 to 45 s in (clock stops), 2 s later three lights
//! appear, 5 s later they clear and the next lifter is called. So a lifter's clock starts 30 to
//! 45 s after the previous lights, room for a replay. Each round runs in weight order (lot breaks ties). After a good attempt the next
//! weight is entered 5 kg heavier, after a miss it repeats. About 80 % of attempts are good.
//! After the last deadlift the session is complete and the sim stops changing.
//!
//! Each light comes with the referee's cards ([`referee_calls`]), from a second pseudo-random
//! stream so the timings and lights of a seed are what they were before cards existed. A red
//! light always carries a card, its colour weighted by lift as measured at a real meet (squat
//! mostly red or yellow, bench mostly yellow, deadlift mixed); referees who turn a lift down
//! usually show the same colour, and about 3 % of red lights carry two colours. A good lift with
//! one red light shows that referee's card as a dissent.
//!
//! `advance` can jump any amount of time, but events are only derived correctly by `diff`
//! when callers advance in steps smaller than the shortest phase (2 s).
//!
//! # A real roster ([`Sim::from_roster`])
//! The same cycle (call, bar loading, clock, lift, lights) over a meet's own lifters, for a
//! rehearsal. Only one platform lifts: the one asked for, else the first by id that has lifters.
//! Entrants with no flight, no division or no [`Plan`] are left out. Per session (in order), per
//! lift (squat, bench, deadlift), per flight (in order): three rounds, each in weight order (lot
//! breaks ties), with only the lifters whose division includes the lift and whose plan has it.
//! The opener of every lift is entered at the start; after a good attempt the next planned
//! weight is entered (at least 2.5 above the one just made), after a miss the same weight again.
//! The simulated roster ([`Sim::from_roster`] copies it and clears its attempts) follows the
//! meet ([`Sim::roster`]); the caller's roster is never changed.
//!
//! # The Auto test ([`Sim::auto_test`], `tour.rs`)
//! The roster mode over three invented flights, with its own faster timings, longer pauses
//! where automated scenes play, a scripted break timer and a scripted pause in the data. The
//! demo's and the rehearsal's timings are untouched by it. [`Sim::skip`] (`skip.rs`) jumps a
//! roster-mode flight to its last attempt.

use std::collections::BTreeMap;

use sd_model::{Attempt, Attempts, Card, Cards, Entrant, Lift, LiftSet, Lifter, MeetState, RefCall, RefPos, Roster, Verdict};

/// Shortest pause between a lifter being called and their clock starting (bar loading).
const CALL_PAUSE_MIN: f32 = 25.0;
/// The pause is `CALL_PAUSE_MIN` plus up to this much.
const CALL_PAUSE_SPREAD: f32 = 15.0;
const CLOCK_START: u32 = 60;
const LIFT_TO_LIGHTS: f32 = 2.0;
const LIGHTS_HOLD: f32 = 5.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    /// Lifter called, clock not started.
    Called,
    Clock,
    /// Lift done, waiting for the referees.
    Lifted,
    /// Lights on screen.
    Lights,
    Done,
}

/// One lifter's planned weights for [`Sim::from_roster`], per lift: the three attempts after good
/// lifts (index 0 is the opener). `None` for a lift the lifter does not take.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Plan {
    pub squat: Option<[f32; 3]>,
    pub bench: Option<[f32; 3]>,
    pub dead: Option<[f32; 3]>,
}

impl Plan {
    pub fn of(&self, lift: Lift) -> Option<[f32; 3]> {
        match lift {
            Lift::Squat => self.squat,
            Lift::Bench => self.bench,
            Lift::Dead => self.dead,
        }
    }
}

/// The smallest step after a good attempt in the roster mode, whatever the plan says.
const MIN_STEP: f32 = 2.5;

/// A round group of the roster mode: session, lift and flight, three rounds.
type Group = (Option<u32>, Lift, String);

/// The roster mode's state (see the module docs).
#[derive(Clone, Debug)]
struct Rounds {
    roster: Roster,
    plans: BTreeMap<String, Plan>,
    groups: Vec<Group>,
    at: usize,
}

impl Rounds {
    /// The lifters (first entry each) of a group who take its lift.
    fn lifters(&self, (session, lift, flight): &Group) -> Vec<Lifter> {
        let mut out: Vec<Lifter> = Vec::new();
        for e in &self.roster.entrants {
            if e.session == *session && e.flight == *flight && e.lifts.includes(*lift) && !out.iter().any(|l| l.id == e.lifter_id) {
                out.push(Lifter {
                    id: e.lifter_id.clone(),
                    name: e.name.clone(),
                    team: e.team.clone(),
                    class_label: e.class_label.clone(),
                    lot: e.lot,
                    flight: e.flight.clone(),
                    attempts: e.attempts,
                });
            }
        }
        out
    }

    /// Writes one lifter's attempts into every entry of theirs.
    fn store(&mut self, l: &Lifter) {
        for e in self.roster.entrants.iter_mut().filter(|e| e.lifter_id == l.id) {
            e.attempts = l.attempts;
        }
    }
}

#[derive(Clone, Debug)]
pub struct Sim {
    /// The current snapshot. Feed consecutive values to `diff`.
    pub meet: MeetState,
    phase: Phase,
    /// Seconds spent in the current phase.
    t: f32,
    /// Clock seconds used before the lift happens in the current attempt.
    lift_at: f32,
    /// Seconds from this lifter being called to their clock starting.
    call_pause: f32,
    /// Index into `meet.lifters` of the lifter on the platform.
    pos: usize,
    rng: u64,
    /// The cards' own stream (see the module docs).
    card_rng: u64,
    /// "Step by hand" ([`hand`]): the cycle is paused; only a clock started by hand runs.
    hand: bool,
    /// Seconds left on a clock started by hand.
    hand_clock: Option<f32>,
    /// `Some` for a real roster ([`Sim::from_roster`]).
    rounds: Option<Box<Rounds>>,
    /// `Some` for the Auto test ([`Sim::auto_test`]): its timings and scripted moments.
    tour: Option<Box<tour::Tour>>,
}

impl Default for Sim {
    fn default() -> Self {
        Sim::new()
    }
}

fn round_to_2_5(kg: f32) -> f32 {
    (kg / 2.5).round() * 2.5
}

fn lifter(id: &str, name: &str, team: &str, class: &str, lot: u32, squat: f32) -> Lifter {
    let mut attempts = Attempts::default();
    attempts.squat[0] = Attempt { weight: Some(squat), result: None, calls: None };
    attempts.bench[0] = Attempt { weight: Some(round_to_2_5(squat * 0.65)), result: None, calls: None };
    attempts.dead[0] = Attempt { weight: Some(round_to_2_5(squat * 1.1)), result: None, calls: None };
    Lifter {
        id: id.into(),
        name: name.into(),
        team: team.into(),
        class_label: class.into(),
        lot,
        flight: "A".into(),
        attempts,
    }
}

impl Sim {
    pub fn new() -> Sim {
        Sim::with_seed(0x5EED_CAFE)
    }

    /// Same meet, different pseudo-random lift timings and referee decisions.
    pub fn with_seed(seed: u64) -> Sim {
        let men = "Men's Raw Collegiate 82.5 kg";
        let women = "Women's Raw Collegiate 63 kg";
        let mut lifters: Vec<Lifter> = MeetState::sample()
            .lifters
            .iter()
            .map(|l| {
                let opener = l.attempts.squat[0].weight.unwrap_or(150.0);
                lifter(&l.id, &l.name, &l.team, men, l.lot, opener)
            })
            .collect();
        lifters.push(lifter("l5", "Priya Raman", "Iron Works", women, 11, 105.0));
        lifters.push(lifter("l6", "Hollis Teague", "Northside Barbell", women, 6, 112.5));
        let meet = MeetState {
            lift: Lift::Squat,
            attempt: 1,
            flight: "A".into(),
            division: men.into(),
            current_id: None,
            clock: None,
            lights: None,
            calls: None,
            lifters,
        };
        let mut sim = Sim { meet, phase: Phase::Called, t: 0.0, lift_at: 30.0, call_pause: CALL_PAUSE_MIN, pos: 0, rng: seed, card_rng: card_seed(seed), hand: false, hand_clock: None, rounds: None, tour: None };
        sim.start_round();
        sim
    }

    /// A rehearsal over `roster`'s own lifters (see the module docs), on `platform` when it has
    /// lifters. `plans` gives each lifter's weights by lifter id. `None` when nobody can lift.
    pub fn from_roster(roster: &Roster, platform: Option<&str>, plans: &BTreeMap<String, Plan>, seed: u64) -> Option<Sim> {
        let eligible = |e: &&Entrant| !e.flight.trim().is_empty() && !e.division_id.trim().is_empty() && plans.contains_key(&e.lifter_id);
        let mut platforms: Vec<&str> = roster.entrants.iter().filter(eligible).map(|e| e.platform_id.as_str()).collect();
        platforms.sort_unstable();
        let chosen = platform.filter(|p| platforms.contains(p)).or_else(|| platforms.first().copied())?.to_owned();
        let mut entrants: Vec<Entrant> = roster.entrants.iter().filter(eligible).filter(|e| e.platform_id == chosen).cloned().collect();
        for e in &mut entrants {
            let plan = plans.get(&e.lifter_id).copied().unwrap_or_default();
            e.attempts = Attempts::default();
            e.lifts = LiftSet { squat: e.lifts.squat && plan.squat.is_some(), bench: e.lifts.bench && plan.bench.is_some(), dead: e.lifts.dead && plan.dead.is_some() };
            for lift in e.lifts.lifts() {
                if let Some(w) = plan.of(lift) {
                    e.attempts.of_mut(lift)[0].weight = Some(w[0]);
                }
            }
        }
        let mut sessions: Vec<Option<u32>> = entrants.iter().map(|e| e.session).collect();
        sessions.sort_unstable();
        sessions.dedup();
        let mut groups: Vec<Group> = Vec::new();
        for session in sessions {
            let members: Vec<&Entrant> = entrants.iter().filter(|e| e.session == session).collect();
            let mut flights: Vec<&str> = members.iter().map(|e| e.flight.as_str()).collect();
            flights.sort_unstable();
            flights.dedup();
            for lift in Lift::ALL {
                for f in &flights {
                    if members.iter().any(|e| e.flight == *f && e.lifts.includes(lift)) {
                        groups.push((session, lift, (*f).to_owned()));
                    }
                }
            }
        }
        let first = groups.first()?.clone();
        let rounds = Rounds { roster: Roster { entrants, ..roster.clone() }, plans: plans.clone(), groups, at: 0 };
        let meet = MeetState {
            lift: first.1,
            attempt: 1,
            flight: first.2,
            division: String::new(),
            current_id: None,
            clock: None,
            lights: None,
            calls: None,
            lifters: Vec::new(),
        };
        let mut sim = Sim { meet, phase: Phase::Called, t: 0.0, lift_at: 30.0, call_pause: CALL_PAUSE_MIN, pos: 0, rng: seed, card_rng: card_seed(seed), hand: false, hand_clock: None, rounds: Some(Box::new(rounds)), tour: None };
        sim.enter_group();
        Some(sim)
    }

    /// The simulated roster of a sim made with [`Sim::from_roster`]: every lifter it includes,
    /// with the attempts entered and decided so far.
    pub fn roster(&self) -> Option<&Roster> {
        self.rounds.as_ref().map(|r| &r.roster)
    }

    /// The roster mode: the current group's lifters become the meet's and its first round starts.
    fn enter_group(&mut self) {
        let Some(r) = &self.rounds else { return };
        let Some(g) = r.groups.get(r.at).cloned() else { return };
        self.meet.lifters = r.lifters(&g);
        self.meet.lift = g.1;
        self.meet.flight = g.2;
        self.meet.attempt = 1;
        self.start_round();
    }

    /// True once the last deadlift has been decided and its lights cleared.
    pub fn is_done(&self) -> bool {
        self.phase == Phase::Done
    }

    /// Moves simulated time forward. Returns whether `self.meet` changed.
    pub fn advance(&mut self, secs: f32) -> bool {
        if self.hand {
            return self.hand_tick(secs.max(0.0));
        }
        let before = self.meet.clone();
        let mut left = secs.max(0.0);
        loop {
            // The Auto test's pause in the data takes its time first (nothing changes meanwhile).
            left = self.hold(left);
            let Some(len) = self.phase_len() else { break };
            let need = len - self.t;
            if left < need {
                self.t += left;
                break;
            }
            left -= need;
            self.t = 0.0;
            self.finish_phase();
        }
        self.show_clock();
        self.meet != before
    }

    fn phase_len(&self) -> Option<f32> {
        match self.phase {
            Phase::Called => Some(self.call_pause),
            Phase::Clock => Some(self.lift_at),
            Phase::Lifted => Some(LIFT_TO_LIGHTS),
            Phase::Lights => Some(LIGHTS_HOLD),
            Phase::Done => None,
        }
    }

    fn unit(&mut self) -> f32 {
        unit(&mut self.rng)
    }

    fn show_clock(&mut self) {
        if self.phase == Phase::Clock {
            let used = self.t.floor() as u32;
            self.meet.clock = Some(CLOCK_START.saturating_sub(used).max(1));
        }
    }

    fn finish_phase(&mut self) {
        match self.phase {
            Phase::Called => {
                self.lift_at = match self.tour.is_some() {
                    true => self.tour_lift_at(),
                    false => 12.0 + self.unit() * 33.0,
                };
                self.meet.clock = Some(CLOCK_START);
                self.phase = Phase::Clock;
            }
            Phase::Clock => {
                self.meet.clock = None;
                self.phase = Phase::Lifted;
            }
            Phase::Lifted => {
                self.show_lights();
                self.phase = Phase::Lights;
            }
            Phase::Lights => {
                self.meet.lights = None;
                self.meet.calls = None;
                self.next_lifter();
            }
            Phase::Done => {}
        }
    }

    fn show_lights(&mut self) {
        let roll = self.unit();
        let lights = if roll < 0.62 {
            [Verdict::Good; 3]
        } else if roll < 0.80 {
            [Verdict::Good, Verdict::Bad, Verdict::Good]
        } else if roll < 0.92 {
            [Verdict::Bad, Verdict::Good, Verdict::Bad]
        } else {
            [Verdict::Bad; 3]
        };
        let calls = referee_calls(self.meet.lift, lights, &mut self.card_rng);
        self.record_decision(lights, calls);
    }

    /// The attempt on the bar decided with `lights` and `calls`: its result and calls, the next
    /// attempt's weight, the lights on screen.
    fn record_decision(&mut self, lights: [Verdict; 3], calls: [RefCall; 3]) {
        let good = lights.iter().filter(|v| **v == Verdict::Good).count() >= 2;
        let lift = self.meet.lift;
        let slot = usize::from(self.meet.attempt.clamp(1, 3)) - 1;
        let verdict = if good { Verdict::Good } else { Verdict::Bad };
        let planned = self.rounds.as_ref().and_then(|r| r.plans.get(&self.meet.lifters[self.pos].id)).and_then(|p| p.of(lift));
        let attempts = self.meet.lifters[self.pos].attempts.of_mut(lift);
        attempts[slot].result = Some(verdict);
        attempts[slot].calls = Some(calls);
        let weight = attempts[slot].weight;
        if let (Some(next), Some(weight)) = (attempts.get_mut(slot + 1), weight) {
            let up = match planned {
                Some(p) => p[slot + 1].max(weight + MIN_STEP),
                None => weight + 5.0,
            };
            next.weight = Some(if good { up } else { weight });
        }
        let lifter = self.meet.lifters[self.pos].clone();
        if let Some(r) = &mut self.rounds {
            r.store(&lifter);
        }
        self.meet.lights = Some(lights);
        self.meet.calls = Some(calls);
    }

    fn next_lifter(&mut self) {
        self.pos += 1;
        if self.pos < self.meet.lifters.len() {
            self.call_current();
            return;
        }
        if self.meet.attempt < 3 {
            self.meet.attempt += 1;
        } else if let Some(r) = &mut self.rounds {
            r.at += 1;
            if r.at >= r.groups.len() {
                self.phase = Phase::Done;
                self.meet.current_id = None;
                return;
            }
            self.enter_group();
            return;
        } else {
            self.meet.attempt = 1;
            self.meet.lift = match self.meet.lift {
                Lift::Squat => Lift::Bench,
                Lift::Bench => Lift::Dead,
                Lift::Dead => {
                    self.phase = Phase::Done;
                    self.meet.current_id = None;
                    return;
                }
            };
        }
        self.start_round();
    }

    /// Sorts the lifters into weight order for the new round and calls the first.
    fn start_round(&mut self) {
        let lift = self.meet.lift;
        let slot = usize::from(self.meet.attempt) - 1;
        let weight = |l: &Lifter| l.attempts.of(lift)[slot].weight.unwrap_or(f32::MAX);
        self.meet.lifters.sort_by(|a, b| weight(a).total_cmp(&weight(b)).then(a.lot.cmp(&b.lot)));
        self.pos = 0;
        self.call_current();
    }

    fn call_current(&mut self) {
        self.meet.current_id = Some(self.meet.lifters[self.pos].id.clone());
        if self.rounds.is_some() {
            self.meet.division = self.meet.lifters[self.pos].class_label.clone();
        }
        self.call_pause = match self.tour.is_some() {
            true => self.tour_call_pause(),
            false => CALL_PAUSE_MIN + self.unit() * CALL_PAUSE_SPREAD,
        };
        self.phase = Phase::Called;
    }
}

/// Splitmix64, mapped to 0.0..1.0.
fn unit(state: &mut u64) -> f32 {
    *state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
    let mut z = *state;
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^= z >> 31;
    (z >> 40) as f32 / (1u64 << 24) as f32
}

fn card_seed(seed: u64) -> u64 {
    seed ^ 0xC0A2_D5CA_2D5E_ED00
}

/// Per lift, the share of each colour (red, blue, yellow) among the cards on red lights at a
/// recorded three-hour meet (782 red lights), rounded: squat 44 %, 8 %, 48 %; bench 1 %, 4 %,
/// 95 %; deadlift 19 %, 26 %, 55 %.
pub const CARD_WEIGHTS: [(Lift, [f32; 3]); 3] =
    [(Lift::Squat, [0.44, 0.08, 0.48]), (Lift::Bench, [0.01, 0.04, 0.95]), (Lift::Dead, [0.19, 0.26, 0.55])];
/// A red-light referee shows the attempt's main colour this often, else a colour of their own.
pub const CARD_AGREE: f32 = 0.85;
/// A red light carries a second colour this often.
pub const TWO_COLOURS: f32 = 0.03;

fn weighted(lift: Lift, roll: f32) -> Card {
    let w = CARD_WEIGHTS.iter().find(|(l, _)| *l == lift).map_or([1.0 / 3.0; 3], |(_, w)| *w);
    if roll < w[0] {
        Card::Red
    } else if roll < w[0] + w[1] {
        Card::Blue
    } else {
        Card::Yellow
    }
}

fn with(mut cards: Cards, card: Card) -> Cards {
    match card {
        Card::Red => cards.red = true,
        Card::Blue => cards.blue = true,
        Card::Yellow => cards.yellow = true,
    }
    cards
}

/// The three referees' calls for `lights` on `lift`, drawn from `rng` (see the module docs): a
/// white light shows no card, every red light at least one.
pub fn referee_calls(lift: Lift, lights: [Verdict; 3], rng: &mut u64) -> [RefCall; 3] {
    let main = weighted(lift, unit(rng));
    let mut out = [RefCall { pos: RefPos::Left, good: true, cards: Cards::default() }; 3];
    for (i, (pos, light)) in RefPos::ALL.into_iter().zip(lights).enumerate() {
        let mut cards = Cards::default();
        if light == Verdict::Bad {
            let own = if unit(rng) < CARD_AGREE { main } else { weighted(lift, unit(rng)) };
            cards = with(cards, own);
            if unit(rng) < TWO_COLOURS {
                let other = Card::ALL.into_iter().filter(|c| *c != own).nth(usize::from(unit(rng) >= 0.5)).unwrap_or(Card::Yellow);
                cards = with(cards, other);
            }
        }
        out[i] = RefCall { pos, good: light == Verdict::Good, cards };
    }
    out
}

pub mod hand;
pub use hand::{lift_pr_weight, move_up_weight, total_pr_weight};
mod skip;
pub mod tour;

#[cfg(test)]
mod tests;
