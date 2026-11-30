//! The Auto test's sim: order, timings, the scripted break timer and pause in the data, the
//! default seed's decisions and cards, and Skip in the roster mode.

use super::*;
use crate::diff::{diff, MeetEvent};
use sd_model::{Card, MeetState, Verdict};

const STEP: f32 = 0.25;

/// What one run saw, step by step.
#[derive(Default)]
struct Seen {
    events: Vec<(f32, MeetEvent)>,
    /// (lift, flight) in the order they were first on the platform.
    groups: Vec<(Lift, String)>,
    /// (time, value) of every break timer value that changed.
    timer: Vec<(f32, Option<u32>)>,
    /// (start, end) of each pause in the data.
    silences: Vec<(f32, f32)>,
    /// Clock starts (time).
    clocks: Vec<f32>,
    /// Every decision's lights and calls.
    lights: Vec<([Verdict; 3], [sd_model::RefCall; 3])>,
    end: f32,
}

fn run(mut sim: Sim) -> (Sim, Seen) {
    let mut seen = Seen::default();
    let mut prev = sim.meet.clone();
    let mut now = 0.0f32;
    let mut timer = None;
    let mut silent: Option<f32> = None;
    seen.groups.push((sim.meet.lift, sim.meet.flight.clone()));
    while !sim.is_done() {
        assert!(now < 20_000.0, "the Auto test never finished");
        let was_silent = sim.silence().is_some();
        let changed = sim.advance(STEP);
        now += STEP;
        if sim.break_timer() != timer {
            timer = sim.break_timer();
            seen.timer.push((now, timer));
        }
        match (silent, sim.silence()) {
            (None, Some(_)) => silent = Some(now),
            (Some(s), None) => {
                seen.silences.push((s, now));
                silent = None;
            }
            _ => {}
        }
        if was_silent && sim.silence().is_some() {
            assert!(!changed, "nothing changes while the data pauses");
        }
        if changed {
            for e in diff(Some(&prev), &sim.meet) {
                if e == MeetEvent::ClockStarted {
                    seen.clocks.push(now);
                }
                seen.events.push((now, e));
            }
            if let (Some(l), Some(c)) = (sim.meet.lights, sim.meet.calls)
                && prev.lights.is_none()
            {
                seen.lights.push((l, c));
            }
            let g = (sim.meet.lift, sim.meet.flight.clone());
            if seen.groups.last() != Some(&g) && sim.meet.current_id.is_some() {
                seen.groups.push(g);
            }
            prev = sim.meet.clone();
        }
    }
    seen.end = now;
    (sim, seen)
}

fn default_run() -> (Sim, Seen) {
    run(Sim::auto_test(SEED).expect("the Auto test"))
}

#[test]
fn three_flights_go_through_squat_bench_and_deadlift_in_order() {
    let (sim, seen) = default_run();
    let want: Vec<(Lift, String)> = Lift::ALL.into_iter().flat_map(|l| ["A", "B", "C"].map(|f| (l, f.to_string()))).collect();
    assert_eq!(seen.groups, want);
    let roster = sim.roster().expect("roster mode");
    assert_eq!(roster.entrants.len(), 9);
    for e in &roster.entrants {
        for lift in Lift::ALL {
            assert!(e.attempts.of(lift).iter().all(|a| a.result.is_some()), "{} {lift:?}", e.name);
        }
    }
    let count = |f: fn(&MeetEvent) -> bool| seen.events.iter().filter(|(_, e)| f(e)).count();
    assert_eq!(count(|e| matches!(e, MeetEvent::Decision { .. })), 81);
    assert_eq!(count(|e| matches!(e, MeetEvent::ClockStarted)), 81);
    assert_eq!(count(|e| matches!(e, MeetEvent::LiftChanged)), 2);
    assert_eq!(count(|e| matches!(e, MeetEvent::FlightStarted)), 8);
    // Every round of every flight ends once: 3 flights, 3 lifts, 3 rounds.
    assert_eq!(count(|e| matches!(e, MeetEvent::FlightEnded)), 27);
    // `diff` sees only the flight on the platform: each flight's last deadlift "completes" it.
    // The app replaces this with the roster's session end (`overlay_state::on_meet`).
    assert_eq!(count(|e| matches!(e, MeetEvent::SessionEnded)), 3);
}

#[test]
fn every_third_attempt_is_planned_above_the_best_and_the_first_two_below() {
    for p in &LIFTERS {
        for (i, best) in p.best.into_iter().enumerate() {
            let w = weights(best);
            assert!(w[0] < w[1] && w[1] < best, "{} lift {i}: {w:?}", p.name);
            assert_eq!(w[2], best + 2.5);
            assert!(w.iter().all(|x| (x / 2.5).fract() == 0.0));
        }
    }
    assert_eq!(LIFTERS.iter().filter(|p| !p.history).count(), 1, "one lifter has no history");
    let sexes: Vec<&str> = LIFTERS.iter().map(|p| p.sex).collect();
    assert!(sexes.contains(&"MALE") && sexes.contains(&"FEMALE"));
}

#[test]
fn the_default_seed_shows_every_kind_of_decision_and_every_card() {
    let (_, seen) = default_run();
    let reds = |l: &[Verdict; 3]| l.iter().filter(|v| **v == Verdict::Bad).count();
    for n in 0..=3 {
        assert!(seen.lights.iter().any(|(l, _)| reds(l) == n), "{n} red lights");
    }
    for card in Card::ALL {
        assert!(seen.lights.iter().any(|(_, c)| c.iter().any(|r| r.cards.has(card))), "{card:?}");
    }
}

#[test]
fn the_timings_leave_room_for_the_replay_and_the_scenes() {
    let mut sim = Sim::auto_test(SEED).expect("the Auto test");
    assert!((FIRST_S..FIRST_S + 1.0).contains(&sim.call_pause));
    // The first lifter: clock, lift 6 to 10 s in, lights 2 s later, held 5 s, next call 12 s.
    let mut t = 0.0;
    while sim.meet.clock.is_none() {
        sim.advance(STEP);
        t += STEP;
    }
    assert!((FIRST_S..FIRST_S + 1.25).contains(&t), "{t}");
    assert!((6.0..10.0).contains(&sim.lift_at), "{}", sim.lift_at);
    while sim.meet.lights.is_none() {
        sim.advance(STEP);
    }
    let first = sim.meet.current_id.clone();
    let mut held = 0.0;
    while sim.meet.current_id == first {
        sim.advance(STEP);
        held += STEP;
    }
    assert!((LIGHTS_HOLD_S - 0.25..=LIGHTS_HOLD_S).contains(&held), "{held}");
    assert!((NORMAL_S..NORMAL_S + 1.0).contains(&sim.call_pause));
}

const LIGHTS_HOLD_S: f32 = 5.0;

#[test]
fn pauses_grow_at_round_flight_and_lift_changes() {
    let (_, seen) = default_run();
    // Seconds from each call to the next clock start, by what the call was.
    let calls: Vec<f32> = seen.events.iter().filter(|(_, e)| *e == MeetEvent::LifterCalled).map(|(t, _)| *t).collect();
    let gap = |t: f32| seen.clocks.iter().find(|c| **c > t).map(|c| c - t);
    let at = |e: MeetEvent| seen.events.iter().filter(move |(_, x)| *x == e).map(|(t, _)| *t);
    for t in at(MeetEvent::FlightStarted) {
        let g = gap(t).unwrap_or_default();
        assert!(g >= FLIGHT_S.min(LIFT_S) - 0.25, "a new flight's clock {g} s after the call");
    }
    let lift_calls: Vec<f32> = at(MeetEvent::LiftChanged).collect();
    assert_eq!(lift_calls.len(), 2);
    assert!(gap(lift_calls[0]).unwrap_or_default() >= LIFT_S - 0.25);
    assert!(gap(lift_calls[1]).unwrap_or_default() >= BREAK_AFTER_S + BREAK_RUN_S + BREAK_TO_CLOCK_S - 0.25);
    // Every call leaves at least 12 s before the clock (the replay ends 15 s after the lights).
    for t in calls {
        assert!(gap(t).unwrap_or(f32::MAX) >= NORMAL_S - 0.25, "{t}");
    }
}

#[test]
fn the_break_timer_runs_once_at_the_change_to_deadlift() {
    let (_, seen) = default_run();
    let start = seen.timer.first().expect("a break timer").0;
    let stop = seen.timer.iter().find(|(_, v)| v.is_none()).expect("it stops").0;
    assert_eq!(seen.timer.first().map(|t| t.1), Some(Some(BREAK_FROM)));
    assert!(seen.timer.iter().filter(|(_, v)| v.is_none()).count() == 1, "once");
    // Counting down, one second at a time.
    let values: Vec<u32> = seen.timer.iter().filter_map(|t| t.1).collect();
    assert!(values.windows(2).all(|w| w[1] + 1 == w[0]), "{values:?}");
    assert!((stop - start - BREAK_RUN_S).abs() <= 0.5, "{}", stop - start);
    let lift_change = seen.events.iter().filter(|(_, e)| *e == MeetEvent::LiftChanged).map(|(t, _)| *t).nth(1).expect("the change to deadlift");
    assert!((start - lift_change - BREAK_AFTER_S).abs() <= 0.5, "{}", start - lift_change);
    let clock = seen.clocks.iter().find(|c| **c > stop).expect("a clock after it");
    assert!((clock - stop - BREAK_TO_CLOCK_S).abs() <= 1.25, "{}", clock - stop);
}

#[test]
fn the_data_pauses_once_for_thirty_seconds_in_flight_b_first_bench_round() {
    let mut sim = Sim::auto_test(SEED).expect("the Auto test");
    let mut at: Option<MeetState> = None;
    while !sim.is_done() {
        sim.advance(STEP);
        if sim.silence().is_some() && at.is_none() {
            at = Some(sim.meet.clone());
        }
    }
    let m = at.expect("a pause in the data");
    assert_eq!((m.lift, m.flight.as_str(), m.attempt), (Lift::Bench, "B", 1));
    assert!(m.current_id.is_some() && m.clock.is_none() && m.lights.is_none(), "just after a call");
    let (_, seen) = default_run();
    assert_eq!(seen.silences.len(), 1);
    let (s, e) = seen.silences[0];
    assert!((e - s - SILENCE_S).abs() <= 0.5, "{}", e - s);
}

#[test]
fn the_demo_and_the_rehearsal_have_no_scripted_moments() {
    let mut sim = Sim::new();
    for _ in 0..4000 {
        sim.advance(0.5);
        assert_eq!(sim.break_timer(), None);
        assert_eq!(sim.silence(), None);
    }
    assert!(!sim.is_auto_test());
}

// ---------------------------------------------------------------- Skip

fn events(prev: &MeetState, sim: &Sim) -> Vec<MeetEvent> {
    diff(Some(prev), &sim.meet)
}

#[test]
fn skip_calls_the_last_lifter_of_round_three_with_the_rest_decided_good() {
    let mut sim = Sim::auto_test(SEED).expect("the Auto test");
    let before = sim.meet.clone();
    assert!(sim.skip());
    let m = &sim.meet;
    assert_eq!((m.lift, m.flight.as_str(), m.attempt), (Lift::Squat, "A", 3));
    let last = m.lifters.last().expect("lifters");
    assert_eq!(m.current_id.as_deref(), Some(last.id.as_str()));
    for l in &m.lifters {
        for (i, a) in l.attempts.squat.iter().enumerate() {
            let is_last = l.id == last.id && i == 2;
            assert_eq!(a.result.is_none(), is_last, "{} squat {}", l.name, i + 1);
            assert!(a.weight.is_some());
        }
        assert!(l.attempts.bench.iter().all(|a| a.result.is_none()), "later lifts untouched");
    }
    // Round 3 is in weight order, the last lifter heaviest.
    let w: Vec<f32> = m.lifters.iter().map(|l| l.attempts.squat[2].weight.unwrap_or_default()).collect();
    assert!(w.windows(2).all(|p| p[0] <= p[1]), "{w:?}");
    // The roster follows; flights B and C have nothing.
    let r = sim.roster().expect("roster");
    assert!(r.entrants.iter().filter(|e| e.flight != "A").all(|e| e.attempts.squat.iter().all(|a| a.result.is_none())));
    let ev = events(&before, &sim);
    assert!(ev.contains(&MeetEvent::LifterCalled));
    assert!(!ev.contains(&MeetEvent::SessionEnded));
    // A second skip at the last lifter changes nothing.
    assert!(!sim.skip());
}

#[test]
fn after_a_skip_the_flight_ends_for_real_and_flight_b_is_called() {
    let mut sim = Sim::auto_test(SEED).expect("the Auto test");
    sim.skip();
    let mut prev = sim.meet.clone();
    let mut seen = Vec::new();
    while sim.meet.flight == "A" {
        if sim.advance(STEP) {
            seen.extend(events(&prev, &sim));
            prev = sim.meet.clone();
        }
    }
    assert!(seen.contains(&MeetEvent::ClockStarted));
    assert_eq!(seen.iter().filter(|e| matches!(e, MeetEvent::Decision { .. })).count(), 1);
    assert_eq!(seen.iter().filter(|e| **e == MeetEvent::FlightEnded).count(), 1);
    assert!(seen.contains(&MeetEvent::FlightStarted));
    assert_eq!((sim.meet.lift, sim.meet.attempt), (Lift::Squat, 1));
}

#[test]
fn three_skips_from_a_flight_start_cross_into_the_next_lift() {
    let mut sim = Sim::auto_test(SEED).expect("the Auto test");
    for flight in ["A", "B", "C"] {
        assert_eq!(sim.meet.flight, flight);
        assert!(sim.skip());
        while sim.meet.flight == flight && sim.meet.lift == Lift::Squat {
            sim.advance(STEP);
        }
    }
    assert_eq!((sim.meet.lift, sim.meet.flight.as_str(), sim.meet.attempt), (Lift::Bench, "A", 1));
    let r = sim.roster().expect("roster");
    assert!(r.entrants.iter().all(|e| e.attempts.squat.iter().all(|a| a.result.is_some())));
    assert!(r.entrants.iter().all(|e| e.attempts.bench.iter().all(|a| a.result.is_none())));
}

#[test]
fn skip_ends_the_pause_in_the_data_and_does_nothing_outside_the_roster_mode() {
    let mut sim = Sim::auto_test(SEED).expect("the Auto test");
    while sim.silence().is_none() {
        sim.advance(STEP);
    }
    assert!(sim.skip());
    assert_eq!(sim.silence(), None);
    assert_eq!(sim.break_timer(), None);
    let mut demo = Sim::new();
    let before = demo.meet.clone();
    assert!(!demo.skip());
    assert_eq!(demo.meet, before);
}

#[test]
fn skip_at_the_last_flight_leaves_one_attempt_and_the_session_ends_once() {
    let mut sim = Sim::auto_test(SEED).expect("the Auto test");
    assert!(sim.jump(Lift::Dead, 1));
    while sim.meet.flight != "C" {
        sim.skip();
        let f = sim.meet.flight.clone();
        while sim.meet.flight == f {
            sim.advance(STEP);
        }
    }
    assert!(sim.skip());
    let r = sim.roster().expect("roster").clone();
    let open: usize = r.entrants.iter().map(|e| e.attempts.dead.iter().filter(|a| a.result.is_none()).count()).sum();
    assert_eq!(open, 1, "only the last deadlift is left");
    assert!(!sd_model_complete(&sim.meet));
    while !sim.is_done() {
        sim.advance(STEP);
    }
    assert!(crate::standings::roster::session_finished(sim.roster().expect("roster"), PLATFORM, SESSION));
}

fn sd_model_complete(m: &MeetState) -> bool {
    !m.lifters.is_empty() && m.lifters.iter().all(|l| l.attempts.dead[2].result.is_some())
}

/// Prints, per seed, whether it covers every decision kind and card (to choose [`SEED`]).
#[test]
#[ignore]
fn scan_seeds() {
    for seed in 0x0A07_0000u64..0x0A07_0040 {
        let (_, seen) = run(Sim::auto_test(seed).expect("the Auto test"));
        let reds = |l: &[Verdict; 3]| l.iter().filter(|v| **v == Verdict::Bad).count();
        let kinds = (0..=3).filter(|n| seen.lights.iter().any(|(l, _)| reds(l) == *n)).count();
        let cards = Card::ALL.iter().filter(|c| seen.lights.iter().any(|(_, x)| x.iter().any(|r| r.cards.has(**c)))).count();
        println!("{seed:#x}: kinds {kinds}, cards {cards}, {:.0} s", seen.end);
    }
}
