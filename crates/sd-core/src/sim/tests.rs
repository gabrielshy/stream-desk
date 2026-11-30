use super::*;
use crate::diff::{diff, MeetEvent};
use crate::standings::place_if_successful;

fn run(sim: &mut Sim, step: f32) -> Vec<MeetEvent> {
    let mut events = Vec::new();
    let mut prev = sim.meet.clone();
    let mut guard = 0;
    while !sim.is_done() {
        guard += 1;
        assert!(guard < 200_000, "sim never finished");
        if sim.advance(step) {
            events.extend(diff(Some(&prev), &sim.meet));
            prev = sim.meet.clone();
        }
    }
    events
}

#[test]
fn starts_with_six_lifters_at_squat_attempt_one() {
    let sim = Sim::new();
    assert!(sim.meet.lifters.len() >= 6);
    assert_eq!(sim.meet.lift, Lift::Squat);
    assert_eq!(sim.meet.attempt, 1);
    assert!(sim.meet.current().is_some());
    assert_eq!(sim.meet.clock, None);
    assert_eq!(sim.meet.lights, None);
    for name in ["Mateo Villarreal", "Daniel Okafor", "Tran Minh Khoa", "Elias Brandt"] {
        assert!(sim.meet.lifters.iter().any(|l| l.name == name));
    }
    assert!(place_if_successful(&sim.meet).is_some());
}

#[test]
fn first_lifter_is_lightest_opener() {
    let sim = Sim::new();
    let first = sim.meet.current().unwrap();
    let w = |l: &Lifter| l.attempts.squat[0].weight.unwrap();
    assert!(sim.meet.lifters.iter().all(|l| w(first) <= w(l)));
}

#[test]
fn one_lifter_cycle_runs_in_order() {
    let mut sim = Sim::new();
    let first = sim.meet.current_id.clone();
    // Bar loading: the clock starts 25 to 40 s after the call.
    let pause = sim.call_pause;
    assert!((CALL_PAUSE_MIN..=CALL_PAUSE_MIN + CALL_PAUSE_SPREAD).contains(&pause), "pause {pause}");
    assert!(!sim.advance(pause - 0.1));
    assert!(sim.advance(0.2));
    assert_eq!(sim.meet.clock, Some(60));
    assert!(sim.advance(1.0));
    assert_eq!(sim.meet.clock, Some(59));
    assert!(!sim.advance(0.5));
    // Run to the lift: clock stops, no lights yet.
    let mut guard = 0;
    while sim.meet.clock.is_some() {
        sim.advance(0.5);
        guard += 1;
        assert!(guard < 200);
    }
    assert_eq!(sim.meet.lights, None);
    sim.advance(2.0);
    assert!(sim.meet.lights.is_some());
    let current = sim.meet.current().unwrap();
    assert!(current.attempts.squat[0].result.is_some());
    assert_eq!(sim.meet.current_id, first);
    sim.advance(5.0);
    assert_eq!(sim.meet.lights, None);
    assert_ne!(sim.meet.current_id, first);
}

#[test]
fn deterministic_for_a_seed() {
    let (mut a, mut b) = (Sim::new(), Sim::new());
    for _ in 0..2000 {
        assert_eq!(a.advance(0.7), b.advance(0.7));
        assert_eq!(a.meet, b.meet);
    }
    let mut c = Sim::with_seed(7);
    let mut diverged = false;
    let mut d = Sim::new();
    for _ in 0..2000 {
        c.advance(0.7);
        d.advance(0.7);
        diverged |= c.meet != d.meet;
    }
    assert!(diverged);
}

#[test]
fn whole_session_yields_the_right_events() {
    for step in [0.25, 0.5, 1.0] {
        let mut sim = Sim::new();
        let n = sim.meet.lifters.len();
        let events = run(&mut sim, step);
        let count = |f: fn(&MeetEvent) -> bool| events.iter().filter(|e| f(e)).count();
        assert_eq!(count(|e| matches!(e, MeetEvent::SessionEnded)), 1, "step {step}");
        assert_eq!(count(|e| matches!(e, MeetEvent::LiftChanged)), 2);
        assert_eq!(count(|e| matches!(e, MeetEvent::Decision { .. })), n * 9);
        assert_eq!(count(|e| matches!(e, MeetEvent::ClockStarted)), n * 9);
        assert_eq!(count(|e| matches!(e, MeetEvent::FlightEnded)), 9);
        assert_eq!(count(|e| matches!(e, MeetEvent::FlightStarted)), 0);
        // First snapshot is the initial one, so the first lifter is not "called".
        assert_eq!(count(|e| matches!(e, MeetEvent::LifterCalled)), n * 9 - 1);
        assert!(matches!(events.last(), Some(MeetEvent::SessionEnded)));
    }
}

#[test]
fn session_ends_with_everything_decided_and_stays_still() {
    let mut sim = Sim::new();
    run(&mut sim, 0.5);
    assert!(sim.is_done());
    assert_eq!(sim.meet.current_id, None);
    assert_eq!(sim.meet.clock, None);
    assert_eq!(sim.meet.lights, None);
    for l in &sim.meet.lifters {
        for lift in Lift::ALL {
            assert!(l.attempts.of(lift).iter().all(|a| a.weight.is_some() && a.result.is_some()));
        }
    }
    let frozen = sim.meet.clone();
    assert!(!sim.advance(100.0));
    assert_eq!(sim.meet, frozen);
}

#[test]
fn mix_of_good_and_no_lifts() {
    let mut sim = Sim::new();
    let events = run(&mut sim, 0.5);
    let good = events.iter().filter(|e| matches!(e, MeetEvent::Decision { good: true })).count();
    let bad = events.iter().filter(|e| matches!(e, MeetEvent::Decision { good: false })).count();
    assert!(good > bad && bad > 0, "good {good} bad {bad}");
}

#[test]
fn big_jumps_do_not_panic() {
    let mut sim = Sim::new();
    for _ in 0..200 {
        sim.advance(37.3);
    }
    assert!(sim.is_done());
}

#[test]
fn call_pauses_are_bar_loading_length_and_vary() {
    let mut sim = Sim::new();
    let n = sim.meet.lifters.len();
    let mut pauses = vec![];
    let mut since_call = 0.0_f32;
    let mut guard = 0;
    while !sim.is_done() {
        guard += 1;
        assert!(guard < 200_000);
        let was_called = sim.phase == Phase::Called;
        sim.advance(0.1);
        since_call += 0.1;
        if was_called && sim.phase == Phase::Clock {
            pauses.push(since_call);
        }
        if sim.phase == Phase::Called && !was_called {
            since_call = 0.0;
        }
    }
    assert_eq!(pauses.len(), n * 9, "one pause per attempt");
    assert!(pauses.iter().all(|p| (24.9..=40.2).contains(p)), "{pauses:?}");
    let (lo, hi) = pauses.iter().fold((f32::MAX, 0.0_f32), |(lo, hi), p| (lo.min(*p), hi.max(*p)));
    assert!(hi - lo > 5.0, "pauses vary: {lo} to {hi}");
}

// ---------------------------------------------------------------- a real roster

fn entrant(id: &str, flight: &str, division: &str, lifts: sd_model::LiftSet, lot: u32) -> sd_model::Entrant {
    sd_model::Entrant {
        lifter_id: id.into(),
        name: format!("Invented {id}"),
        division_id: division.into(),
        division: division.into(),
        weight_class: "75".into(),
        class_label: format!("{division} 75 kg"),
        lifts,
        session: Some(1),
        flight: flight.into(),
        platform_id: "p1".into(),
        lot,
        ..sd_model::Entrant::default()
    }
}

fn plan(base: f32) -> Plan {
    let p = |b: f32| Some([b, b + 10.0, b + 15.0]);
    Plan { squat: p(base), bench: p(base * 0.6), dead: p(base * 1.2) }
}

/// Five lifters on p1 in flights A and B (one bench-only), and four who are left out: no flight,
/// no division, no plan, another platform.
fn invented_roster() -> (sd_model::Roster, std::collections::BTreeMap<String, Plan>) {
    let all = sd_model::LiftSet::default();
    let bench = sd_model::LiftSet { squat: false, bench: true, dead: false };
    let mut entrants = vec![
        entrant("a1", "A", "Open", all, 4),
        entrant("a2", "A", "Open", all, 2),
        entrant("a3", "A", "Open", all, 9),
        entrant("b1", "B", "Open", all, 5),
        entrant("b2", "B", "Bench only", bench, 7),
        entrant("x1", "", "Open", all, 1),
        entrant("x2", "A", "", all, 3),
        entrant("x3", "A", "Open", all, 6),
        entrant("x4", "A", "Open", all, 8),
    ];
    entrants[8].platform_id = "p2".into();
    // Real attempts on the roster: the rehearsal must ignore them.
    entrants[0].attempts.squat[0] = Attempt { weight: Some(999.0), result: Some(Verdict::Bad), calls: None };
    let mut plans = std::collections::BTreeMap::new();
    for (id, base) in [("a1", 150.0), ("a2", 140.0), ("a3", 160.0), ("b1", 170.0), ("b2", 120.0), ("x1", 100.0), ("x2", 100.0), ("x4", 100.0)] {
        plans.insert(id.to_string(), plan(base));
    }
    (sd_model::Roster { entrants, units: "KG".into(), federation: "USAPL".into() }, plans)
}

#[test]
fn a_roster_rehearsal_lifts_every_flight_in_order_from_the_plans() {
    let (roster, plans) = invented_roster();
    let before = roster.clone();
    let mut sim = Sim::from_roster(&roster, Some("p1"), &plans, 11).expect("lifters to rehearse");
    assert_eq!(roster, before, "the caller's roster is never changed");
    let ids: Vec<&str> = sim.roster().unwrap().entrants.iter().map(|e| e.lifter_id.as_str()).collect();
    assert_eq!(ids, ["a1", "a2", "a3", "b1", "b2"], "no flight, no division, no plan or another platform: left out");
    // Openers from the plans, real attempts gone.
    let a1 = sim.roster().unwrap().first_entry("a1").unwrap().attempts;
    assert_eq!((a1.squat[0], a1.bench[0].weight, a1.dead[0].weight), (Attempt { weight: Some(150.0), result: None, calls: None }, Some(90.0), Some(180.0)));
    assert_eq!((sim.meet.lift, sim.meet.flight.as_str(), sim.meet.current_id.as_deref()), (Lift::Squat, "A", Some("a2")), "lightest opener first");

    let mut seen: Vec<(Lift, String, u8)> = Vec::new();
    let mut prev = sim.meet.clone();
    let mut events = Vec::new();
    let mut guard = 0;
    while !sim.is_done() {
        guard += 1;
        assert!(guard < 400_000);
        if sim.advance(0.5) {
            events.extend(diff(Some(&prev), &sim.meet));
            prev = sim.meet.clone();
        }
        let k = (sim.meet.lift, sim.meet.flight.clone(), sim.meet.attempt);
        if sim.meet.current_id.is_some() && seen.last() != Some(&k) {
            seen.push(k);
        }
    }
    let groups: Vec<(Lift, &str)> = seen.iter().filter(|k| k.2 == 1).map(|k| (k.0, k.1.as_str())).collect();
    assert_eq!(groups, [(Lift::Squat, "A"), (Lift::Squat, "B"), (Lift::Bench, "A"), (Lift::Bench, "B"), (Lift::Dead, "A"), (Lift::Dead, "B")]);
    assert_eq!(seen.len(), 18, "three rounds a group");
    let decisions = events.iter().filter(|e| matches!(e, MeetEvent::Decision { .. })).count();
    assert_eq!(decisions, 4 * 9 + 3, "four full lifters and one bench-only");
    let r = sim.roster().unwrap();
    for e in &r.entrants {
        for lift in Lift::ALL {
            let a = e.attempts.of(lift);
            if e.lifts.includes(lift) {
                assert!(a.iter().all(|x| x.weight.is_some() && x.result.is_some()), "{} {lift:?}", e.lifter_id);
                // After a good attempt the plan's next weight, after a miss the same again.
                for i in 0..2 {
                    let want = if a[i].result == Some(Verdict::Good) { plans[&e.lifter_id].of(lift).unwrap()[i + 1] } else { a[i].weight.unwrap() };
                    assert_eq!(a[i + 1].weight, Some(want), "{} {lift:?} {i}", e.lifter_id);
                }
            } else {
                assert!(a.iter().all(|x| x.weight.is_none()), "{} takes no {lift:?}", e.lifter_id);
            }
        }
    }
    assert_eq!(sim.meet.current_id, None);
}

#[test]
fn a_roster_with_nobody_to_lift_gives_no_sim() {
    let (roster, _) = invented_roster();
    assert!(Sim::from_roster(&roster, None, &std::collections::BTreeMap::new(), 1).is_none());
    // An unknown platform falls back to the first that has lifters.
    let (roster, plans) = invented_roster();
    let sim = Sim::from_roster(&roster, Some("nowhere"), &plans, 1).unwrap();
    assert!(sim.roster().unwrap().entrants.iter().all(|e| e.platform_id == "p1"));
}

#[test]
fn cards_follow_the_measured_distribution() {
    use sd_model::Card;
    // 2,000 no-lifts per lift, fixed seed: half 2 to 1, half 3 to 0.
    let mut rng = 42u64;
    for (lift, want) in crate::sim::CARD_WEIGHTS {
        let (mut colour, mut reds, mut two, mut split_votes, mut disagree) = ([0u32; 3], 0u32, 0u32, 0u32, 0u32);
        for n in 0..2000 {
            let lights = if n % 2 == 0 { [Verdict::Bad, Verdict::Good, Verdict::Bad] } else { [Verdict::Bad; 3] };
            let calls = crate::sim::referee_calls(lift, lights, &mut rng);
            let red: Vec<_> = calls.iter().filter(|c| !c.good).collect();
            assert_eq!(red.len(), if n % 2 == 0 { 2 } else { 3 });
            assert!(calls.iter().filter(|c| c.good).all(|c| c.cards.is_empty()), "a white light shows no card");
            for c in &red {
                reds += 1;
                let n = c.cards.list().count();
                assert!(n >= 1, "every red light carries a card");
                two += u32::from(n == 2);
                for (i, k) in Card::ALL.into_iter().enumerate() {
                    colour[i] += u32::from(c.cards.has(k));
                }
            }
            split_votes += 1;
            disagree += u32::from(red.iter().any(|c| c.cards != red[0].cards));
        }
        let total: u32 = colour.iter().sum();
        for i in 0..3 {
            let share = colour[i] as f32 / total as f32;
            assert!((share - want[i]).abs() < 0.03, "{lift:?} colour {i}: {share} vs {}", want[i]);
        }
        let two_share = two as f32 / reds as f32;
        assert!((0.015..0.05).contains(&two_share), "{lift:?} two colours {two_share}");
        let disagree_share = disagree as f32 / split_votes as f32;
        // Bench is nearly all yellow, so its referees nearly always agree.
        assert!(disagree_share > 0.02 && disagree_share < 0.4, "{lift:?} disagreement {disagree_share}");
    }
}

#[test]
fn the_sim_shows_cards_with_its_lights_and_keeps_its_timings() {
    let mut sim = Sim::new();
    let (mut lit, mut dissent, mut no_lift_cards) = (0, 0, 0);
    let mut lights_seen = Vec::new();
    while !sim.is_done() {
        sim.advance(1.0);
        assert_eq!(sim.meet.lights.is_some(), sim.meet.calls.is_some());
        if let (Some(l), Some(c)) = (sim.meet.lights, sim.meet.calls) {
            if lights_seen.last() != Some(&l) || lit == 0 {
                lit += 1;
            }
            lights_seen.push(l);
            assert_eq!(c.map(|c| c.good), l.map(|v| v == Verdict::Good));
            let good = l.iter().filter(|v| **v == Verdict::Good).count() >= 2;
            let carded = c.iter().filter(|c| !c.cards.is_empty()).count();
            if good && carded == 1 {
                dissent += 1;
            }
            if !good {
                no_lift_cards += 1;
                assert!(c.iter().filter(|c| !c.good).all(|c| !c.cards.is_empty()));
            }
        }
    }
    assert!(lit > 0 && dissent > 0 && no_lift_cards > 0, "{lit} {dissent} {no_lift_cards}");
    // The decided attempts carry the same calls.
    for l in &sim.meet.lifters {
        for lift in Lift::ALL {
            for a in l.attempts.of(lift) {
                assert_eq!(a.result.is_some(), a.calls.is_some());
            }
        }
    }
}

// ---------------------------------------------------------------- hand controls

fn call(pos: sd_model::RefPos, good: bool, cards: sd_model::Cards) -> sd_model::RefCall {
    sd_model::RefCall { pos, good, cards }
}

#[test]
fn hand_mode_stops_the_cycle_and_its_commands_change_the_meet() {
    use sd_model::{Cards, RefPos};
    let mut sim = Sim::new();
    sim.set_hand(true);
    let before = sim.meet.clone();
    for _ in 0..60 {
        assert!(!sim.advance(1.0), "nothing changes by itself in hand mode");
    }
    assert_eq!(sim.meet, before);
    // Lifter: next, previous, and any by id.
    let first = sim.meet.current_id.clone();
    assert!(sim.step_lifter(false));
    assert_ne!(sim.meet.current_id, first);
    assert!(sim.step_lifter(true));
    assert_eq!(sim.meet.current_id, first);
    assert!(sim.select("l5") && sim.meet.current_id.as_deref() == Some("l5"));
    assert!(!sim.select("nobody"));
    // Weight.
    assert!(sim.set_weight(107.5));
    assert_eq!(sim.meet.current().unwrap().attempts.squat[0].weight, Some(107.5));
    // Clock: started by hand it counts down, stopped it goes.
    sim.set_clock(10);
    assert!(sim.advance(1.0));
    assert_eq!(sim.meet.clock, Some(9));
    for _ in 0..20 {
        sim.advance(1.0);
    }
    assert_eq!(sim.meet.clock, Some(0), "stops at 0");
    sim.start_clock();
    assert_eq!(sim.meet.clock, Some(60));
    sim.stop_clock();
    assert_eq!(sim.meet.clock, None);
    // Decide with cards: a 2 to 1 no-lift.
    let red = Cards { red: true, ..Cards::default() };
    assert!(sim.decide([call(RefPos::Left, false, red), call(RefPos::Head, true, Cards::default()), call(RefPos::Right, false, red)]));
    assert_eq!(sim.meet.lights, Some([Verdict::Bad, Verdict::Good, Verdict::Bad]));
    assert_eq!(sim.meet.current().unwrap().attempts.squat[0].result, Some(Verdict::Bad));
    assert_eq!(sim.meet.current().unwrap().attempts.squat[0].calls.map(|c| c[0].cards), Some(red));
    assert!(!sim.advance(30.0), "the lights stay in hand mode");
    // Clear the decision: the same lift again.
    assert!(sim.clear_decision());
    assert_eq!((sim.meet.lights, sim.meet.current().unwrap().attempts.squat[0].result), (None, None));
    // Back to automatic: the cycle resumes.
    sim.set_hand(false);
    let mut changed = false;
    for _ in 0..60 {
        changed |= sim.advance(1.0);
    }
    assert!(changed, "running by itself again");
}

#[test]
fn jump_fills_earlier_attempts_as_good() {
    let mut sim = Sim::new();
    sim.set_hand(true);
    assert!(sim.jump(Lift::Dead, 3));
    assert_eq!((sim.meet.lift, sim.meet.attempt), (Lift::Dead, 3));
    for l in &sim.meet.lifters {
        assert!(l.attempts.squat.iter().chain(&l.attempts.bench).all(|a| a.result == Some(Verdict::Good)), "{}", l.id);
        assert!(l.attempts.dead[..2].iter().all(|a| a.result == Some(Verdict::Good)));
        assert_eq!(l.attempts.dead[2].result, None);
        assert!(l.attempts.dead[2].weight.is_some());
    }
    // Roster mode: the roster follows.
    let (roster, plans) = invented_roster();
    let mut sim = Sim::from_roster(&roster, Some("p1"), &plans, 3).unwrap();
    sim.set_hand(true);
    assert!(sim.jump(Lift::Bench, 2));
    assert_eq!((sim.meet.lift, sim.meet.attempt), (Lift::Bench, 2));
    let a1 = sim.roster().unwrap().first_entry("a1").unwrap().attempts;
    assert_eq!(a1.squat.map(|a| a.result), [Some(Verdict::Good); 3]);
    assert_eq!((a1.bench[0].result, a1.bench[1].result, a1.dead[0].weight), (Some(Verdict::Good), None, None));
}

#[test]
fn quick_set_arithmetic() {
    use crate::sim::{lift_pr_weight, move_up_weight, total_pr_weight};
    // Lift PR: best + one increment, rounded up; none without history; pounds.
    assert_eq!(lift_pr_weight(Some(200.0), 2.5), Some(202.5));
    assert_eq!(lift_pr_weight(Some(201.0), 2.5), Some(205.0));
    assert_eq!(lift_pr_weight(None, 2.5), None);
    assert_eq!(lift_pr_weight(Some(0.0), 2.5), None);
    assert_eq!(lift_pr_weight(Some(455.0), 5.0), Some(460.0));
    // Total PR: total on record 600, squat 200 + bench 130 today: deadlift above 270.
    assert_eq!(total_pr_weight(Some(600.0), [Some(200.0), Some(130.0)], 2.5), Some(272.5));
    assert_eq!(total_pr_weight(Some(600.0), [Some(200.0), None], 2.5), None, "the other lifts must be made");
    assert_eq!(total_pr_weight(None, [Some(200.0), Some(130.0)], 2.5), None, "no history");
    assert_eq!(total_pr_weight(Some(1320.0), [Some(500.0), Some(320.0)], 5.0), Some(505.0), "pounds");
    // Move up: three in a class; c is third at 100.
    let all = sd_model::LiftSet { squat: true, bench: false, dead: false };
    let mut r = sd_model::Roster::default();
    for (id, w) in [("a", 150.0), ("b", 120.0), ("c", 100.0)] {
        let mut e = entrant(id, "A", "Open", all, 1);
        e.attempts.squat[0] = Attempt { weight: Some(w), result: Some(Verdict::Good), calls: None };
        e.attempts.squat[1] = Attempt { weight: Some(w + 5.0), result: None, calls: None };
        r.entrants.push(e);
    }
    let up = move_up_weight(&r, "c", Lift::Squat, 2, 105.0, 2.5, 400.0).unwrap();
    assert_eq!((up.1, up.2), (3, 2));
    assert!(up.0 > 120.0 && up.0 <= 122.5, "just past b's 120: {}", up.0);
    // A weight that ties b's 120 does not pass b (the lot breaks the tie: b's lot is equal, by
    // id order), so the answer is above it.
    assert_ne!(up.0, 120.0);
    assert_eq!(move_up_weight(&r, "a", Lift::Squat, 2, 155.0, 2.5, 400.0), None, "already first");
    assert_eq!(move_up_weight(&r, "nobody", Lift::Squat, 2, 100.0, 2.5, 400.0), None);
    assert_eq!(move_up_weight(&r, "c", Lift::Squat, 2, 105.0, 5.0, 400.0).map(|u| u.0), Some(125.0), "pounds-style step");
}
