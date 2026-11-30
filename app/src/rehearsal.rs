//! "Rehearse with this meet's roster" (Meet setup): the simulator (`sd_core::Sim::from_roster`)
//! lifts the connected meet's real lifters, flights and divisions in memory, so the operator
//! sees exactly what viewers would see, history and its trust rules included. Nothing is
//! written anywhere for it and nothing reaches LiftingCast: the reader keeps running, but while
//! the rehearsal runs its meet, roster, flags and break timer are kept aside (`lc.rs`), unused,
//! and the meet LiftingCast shows comes back when the rehearsal stops. An amber banner says so.
//!
//! Each lifter's three weights per lift ([`plan`]):
//! * with a saved Attempt profile (shown by the operator, or the lookup's confident suggestion) that
//!   has a best on record in the lift: opener 90% of it, then +5%, then +3%;
//! * otherwise from the weight class (the class limit, +10% for a "+" class, else the body
//!   weight, else 80 or 60): squat, bench and deadlift at 2.0, 1.3 and 2.4 times it for men,
//!   1.5, 0.85 and 1.8 for women (1.75, 1.1, 2.1 when the sex is unknown), the opener 90% of
//!   that, then +5% and +3%.
//!
//! Every weight is rounded to 2.5 kg (5 lb at a pound meet), and each attempt is at least one
//! step above the one before. Misses come from the simulator's seeded lights (about one in five).

use std::collections::BTreeMap;

use sd_attempt::{Match, Units};
use sd_core::Sim;
use sd_core::sim::Plan;
use sd_model::{Entrant, Lift, MeetState, Roster};

use crate::dispatch::{clear_meet, meet_changed};
use crate::lifters::{equipment, units};
use crate::state::{App, Demo};

/// The simulator's seed: the same rehearsal every time.
pub const SEED: u64 = 0x5EED_0A11;

/// What the live meet had when the rehearsal started, and what LiftingCast sends meanwhile.
pub struct Rehearsal {
    pub real_roster: Roster,
    pub real_meet: Option<MeetState>,
}

/// Why the demo meet, a recorded meet or a rehearsal may not start now: OBS reports the stream
/// live, and their simulated lifting goes to the overlay like live data.
pub const REFUSED: &str = "The stream is live in OBS. Stop the stream before practising: simulated lifting would reach viewers.";

/// The red banner and ready-check line while one of them runs with the stream live.
pub const ON_AIR: &str = "Rehearsal is running while the stream is live. Viewers are seeing simulated lifting.";

/// `Some(reason)` while starting a demo, recorded meet or rehearsal is refused.
pub fn refused(app: &App) -> Option<&'static str> {
    app.obs_conn.live().then_some(REFUSED)
}

/// The demo meet, a rehearsal or a recorded meet runs while OBS reports the stream live.
pub fn on_air(app: &App) -> bool {
    (app.demo.is_some() || app.lc.rec.playing()) && app.obs_conn.live()
}

/// After every stream report from OBS: logs [`ON_AIR`] once each time it starts being true.
pub fn check_on_air(app: &mut App) {
    let on = on_air(app);
    if on && !app.on_air_said {
        app.say(ON_AIR);
    }
    app.on_air_said = on;
}

/// The banner's "Stop rehearsal": stops whichever is running.
pub fn stop_any(app: &mut App, clock: f64) {
    if running(app) {
        stop(app, clock);
    } else if app.demo.is_some() {
        crate::dispatch::stop_demo(app);
    }
    if app.lc.rec.playing() {
        crate::lc_play::stop(app, clock);
    }
    app.on_air_said = on_air(app);
}

pub fn running(app: &App) -> bool {
    app.demo.as_ref().is_some_and(|d| d.rehearsal.is_some())
}

/// The button is enabled: a LiftingCast meet is connected and its roster has lifters with a
/// flight and a division.
pub fn available(app: &App) -> bool {
    app.lc.running()
        && !app.lc.rec.playing()
        && app.feed.roster.as_ref().is_some_and(|r| r.entrants.iter().any(|e| !e.flight.trim().is_empty() && !e.division_id.trim().is_empty()))
}

fn round_to(v: f32, step: f32) -> f32 {
    (v / step).round() * step
}

/// The class limit, a "+" class 10% over, else the body weight, else 80 (men) or 60 (women).
fn class_weight(e: &Entrant, lb: bool) -> f32 {
    let s = e.weight_class.trim().trim_end_matches("kg").trim_end_matches("lb").trim();
    let parsed = match s.strip_suffix('+') {
        Some(n) => n.trim().parse::<f32>().ok().map(|v| v * 1.1),
        None => s.parse::<f32>().ok(),
    };
    let fallback = if e.sex.eq_ignore_ascii_case("FEMALE") { 60.0 } else { 80.0 } * if lb { 2.2 } else { 1.0 };
    parsed.filter(|v| *v > 0.0 && *v < 1000.0).or(e.body_weight.filter(|w| *w > 0.0)).unwrap_or(fallback)
}

fn class_best(e: &Entrant, lift: Lift, lb: bool) -> f32 {
    let (s, b, d) = match e.sex.trim().to_ascii_uppercase().as_str() {
        "MALE" => (2.0, 1.3, 2.4),
        "FEMALE" => (1.5, 0.85, 1.8),
        _ => (1.75, 1.1, 2.1),
    };
    let ratio = match lift {
        Lift::Squat => s,
        Lift::Bench => b,
        Lift::Dead => d,
    };
    class_weight(e, lb) * ratio
}

/// The saved profile the rehearsal builds on: the one the operator shows, else a confident
/// suggestion; none for "Not this person".
fn saved_profile(app: &App, e: &Entrant, roster: &Roster) -> Option<sd_attempt::Profile> {
    let c = &app.lifters.cache;
    let slug = match app.lifters.control(&e.lifter_id) {
        crate::lifters::Control::Always(s) => s,
        crate::lifters::Control::NotThisPerson => return None,
        _ => match c.people.get(&e.lifter_id).map(|p| &p.matched) {
            Some(Match::Confident(cand)) => cand.slug.clone(),
            _ => return None,
        },
    };
    Some(sd_attempt::profile(c.record(&slug)?, equipment(e), units(app, roster)))
}

/// One lifter's plan (see the module docs).
pub fn plan(app: &App, e: &Entrant, roster: &Roster) -> Plan {
    let lb = units(app, roster) == Units::Lb;
    let step = if lb { 5.0 } else { 2.5 };
    let profile = saved_profile(app, e, roster);
    let mut p = Plan::default();
    for lift in e.lifts.lifts() {
        let base = profile.as_ref().and_then(|pr| pr.best.of(lift)).filter(|b| *b > 0.0).unwrap_or_else(|| class_best(e, lift, lb));
        let a1 = round_to(base * 0.9, step).max(step);
        let a2 = round_to(a1 * 1.05, step).max(a1 + step);
        let a3 = round_to(a2 * 1.03, step).max(a2 + step);
        let w = Some([a1, a2, a3]);
        match lift {
            Lift::Squat => p.squat = w,
            Lift::Bench => p.bench = w,
            Lift::Dead => p.dead = w,
        }
    }
    p
}

/// Every lifter's plan, by lifter id.
pub fn plans(app: &App, roster: &Roster) -> BTreeMap<String, Plan> {
    crate::lifters::lifters_of(roster).into_iter().map(|e| (e.lifter_id.clone(), plan(app, e, roster))).collect()
}

/// "Rehearse with this meet's roster": starts the simulated session. A demo meet stops first.
pub fn start(app: &mut App, clock: f64) {
    if running(app) || !available(app) {
        return;
    }
    if let Some(why) = refused(app) {
        app.say(format!("Rehearsal not started. {why}"));
        return;
    }
    let Some(real_roster) = app.feed.roster.clone() else { return };
    let plans = plans(app, &real_roster);
    let Some(sim) = Sim::from_roster(&real_roster, app.lc.platform.as_deref(), &plans, SEED) else {
        app.say("Nothing to rehearse: no lifter has a flight and a division.");
        return;
    };
    if app.demo.is_some() {
        crate::dispatch::stop_demo(app);
    }
    let real_meet = app.meet.clone();
    clear_meet(app);
    app.feed.roster = sim.roster().cloned();
    app.say("Rehearsal on: simulated lifting with this meet's roster. LiftingCast's own attempts are set aside until it stops.");
    let mut demo = Demo::new();
    let first = sim.meet.clone();
    demo.sim = sim;
    demo.rehearsal = Some(Rehearsal { real_roster, real_meet });
    meet_changed(app, first, clock);
    app.demo = Some(demo);
}

/// Stops the rehearsal: the live meet as LiftingCast last sent it comes back.
pub fn stop(app: &mut App, clock: f64) {
    if !running(app) {
        return;
    }
    let Some(r) = app.demo.take().and_then(|d| d.rehearsal) else { return };
    clear_meet(app);
    app.feed.roster = Some(r.real_roster);
    app.say("Rehearsal off. Back to the meet on LiftingCast.");
    if let Some(m) = r.real_meet.filter(|_| app.lc.live_meet) {
        meet_changed(app, m, clock);
    }
}
