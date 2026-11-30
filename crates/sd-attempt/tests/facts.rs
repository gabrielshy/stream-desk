//! Profile, unit conversion and every PR rule, with hand-checked numbers.

mod fake;

use fake::fixture_sc;
use sd_attempt::{Best, By, Equipment, LifterRecord, Pr, Profile, Units, pr_if_good, pr_set, profile, to_units};
use sd_model::{Attempt, Attempts, Lift, LiftSet, Verdict};
use serde_json::json;

fn rec(name: &str) -> LifterRecord {
    serde_json::from_value(fixture_sc(name)).unwrap()
}

/// The contract's example lifter: 200 / 130 / 240, total 560, 12 meets, kilograms.
fn example() -> Profile {
    Profile {
        source: "attempt".into(),
        meets: 12,
        best: Best { squat: Some(200.0), bench: Some(130.0), dead: Some(240.0), total: Some(560.0) },
        units: Units::Kg,
        ..Profile::default()
    }
}

fn good(w: f32) -> Attempt {
    Attempt { weight: Some(w), result: Some(Verdict::Good), calls: None }
}
fn bad(w: f32) -> Attempt {
    Attempt { weight: Some(w), result: Some(Verdict::Bad), calls: None }
}
fn open(w: f32) -> Attempt {
    Attempt { weight: Some(w), result: None, calls: None }
}
const NONE: Attempt = Attempt { weight: None, result: None, calls: None };
const FULL: LiftSet = LiftSet { squat: true, bench: true, dead: true };
const BENCH_ONLY: LiftSet = LiftSet { squat: false, bench: true, dead: false };

fn by(v: f32) -> Option<By> {
    Some(By { by: v })
}

#[test]
fn profile_in_kilograms_serializes_to_the_contract() {
    let p = profile(&rec("get_lifter_dana_whitfield.json"), Some(Equipment::Raw), Units::Kg);
    let v = serde_json::to_value(&p).unwrap();
    assert_eq!(
        v,
        json!({"source": "attempt", "url": "https://www.attemptpl.com/athletes/dana-whitfield", "meets": 36,
               "lastMeet": {"date": "2026-10-04", "name": "Gulf Coast Open"},
               "best": {"squat": 212.5, "bench": 147.5, "dead": 225.0, "total": 580.0}})
    );
    assert_eq!(p.slug, "dana-whitfield");
    assert!(p.attribution.as_deref().unwrap_or("").contains("OpenPowerlifting"));
}

#[test]
fn profile_in_pounds_rounds_to_a_tenth() {
    let p = profile(&rec("get_lifter_dana_whitfield.json"), Some(Equipment::Raw), Units::Lb);
    // 212.5 * 2.20462262185 = 468.48, 147.5 -> 325.18, 225 -> 496.04, 580 -> 1278.68
    assert_eq!(p.best, Best { squat: Some(468.5), bench: Some(325.2), dead: Some(496.0), total: Some(1278.7) });
    // A best set at a pound meet comes back exactly: 470 lb is stored as 213.19 kg.
    assert_eq!(to_units(213.19, Units::Lb), 470.0);
    assert_eq!(to_units(213.19, Units::Kg), 213.19);
    assert_eq!(to_units(100.004, Units::Kg), 100.0);
}

#[test]
fn profile_picks_the_division_equipment_only() {
    let raw_only = rec("get_lifter_dana_whitfield.json");
    let p = profile(&raw_only, Some(Equipment::Equipped), Units::Kg);
    assert_eq!(p.best, Best::default(), "no single-ply results: no bests at all");
    assert_eq!(p.meets, 36);
    // No equipment given: the archive's main equipment for the lifter (single-ply here).
    let p = profile(&rec("get_lifter_oren_valdik.json"), None, Units::Kg);
    assert_eq!(p.equipment, Some(Equipment::Equipped));
    assert_eq!(p.best, Best { squat: Some(390.0), bench: Some(362.5), dead: Some(340.0), total: Some(1064.5) });
}

#[test]
fn lift_pr_is_measured_from_the_previous_best() {
    let p = example();
    let t = Attempts::default();
    assert_eq!(pr_if_good(&p, &t, Lift::Squat, 1, 207.5, FULL), Pr { lift: by(7.5), total: None });
    assert_eq!(pr_if_good(&p, &t, Lift::Squat, 1, 200.0, FULL), Pr::default(), "equal is not a PR");
    assert_eq!(pr_if_good(&p, &t, Lift::Squat, 1, 195.0, FULL), Pr::default());
    assert_eq!(pr_if_good(&p, &t, Lift::Dead, 3, 242.5, FULL).lift, by(2.5));
    // A good PR earlier today does not move the bar: the third is still measured from 200.
    let today = Attempts { squat: [good(190.0), good(205.0), open(210.0)], ..Attempts::default() };
    assert_eq!(pr_if_good(&p, &today, Lift::Squat, 3, 210.0, FULL).lift, by(10.0));
}

#[test]
fn no_record_in_a_lift_is_no_claim_and_first_timers_get_none() {
    let mut p = example();
    p.best.bench = None;
    p.best.total = None;
    let t = Attempts { squat: [good(200.0), NONE, NONE], ..Attempts::default() };
    assert_eq!(pr_if_good(&p, &t, Lift::Bench, 1, 100.0, FULL), Pr::default());
    let mut t = Attempts { squat: [good(300.0), NONE, NONE], ..Attempts::default() };
    t.bench = [good(200.0), NONE, NONE];
    assert_eq!(pr_if_good(&p, &t, Lift::Dead, 1, 300.0, FULL), Pr { lift: by(60.0), total: None }, "no best total");

    let first = Profile { meets: 0, ..example() };
    assert_eq!(pr_if_good(&first, &t, Lift::Dead, 1, 400.0, FULL), Pr::default());
    let mut decided = t;
    decided.dead = [good(400.0), NONE, NONE];
    assert_eq!(pr_set(&first, &decided, (Lift::Dead, 1), FULL), None);
}

#[test]
fn total_would_be_needs_every_lift_of_the_division() {
    let p = example();
    let mut t = Attempts { squat: [good(200.0), good(210.0), bad(215.0)], ..Attempts::default() };
    // Bench not done yet: no total for a squat or a bench before the set is complete.
    assert_eq!(pr_if_good(&p, &t, Lift::Squat, 3, 215.0, FULL).total, None);
    t.bench = [good(130.0), good(135.0), open(140.0)];
    assert_eq!(pr_if_good(&p, &t, Lift::Bench, 3, 140.0, FULL).total, None, "deadlift still missing");
    // The deadlift opener completes the set: 210 + 135 + 220 = 565, previous best 560.
    assert_eq!(pr_if_good(&p, &t, Lift::Dead, 1, 220.0, FULL), Pr { lift: None, total: by(5.0) });
    // Third deadlift after a good 230: 210 + 135 + 237.5 = 582.5.
    t.dead = [good(220.0), good(230.0), open(237.5)];
    assert_eq!(pr_if_good(&p, &t, Lift::Dead, 3, 237.5, FULL), Pr { lift: None, total: by(22.5) });
    assert_eq!(pr_if_good(&p, &t, Lift::Dead, 3, 245.0, FULL), Pr { lift: by(5.0), total: by(30.0) });
    // An attempt lighter than an earlier good one: the heavier counts. 210 + 135 + 230 = 575.
    assert_eq!(pr_if_good(&p, &t, Lift::Dead, 3, 225.0, FULL).total, by(15.0));
    // A total at or under the best is no claim: 210 + 135 + 215 = 560.
    let mut t2 = t;
    t2.dead = [open(215.0), NONE, NONE];
    assert_eq!(pr_if_good(&p, &t2, Lift::Dead, 1, 215.0, FULL).total, None);
    // A bombed bench: no total, whatever the deadlift.
    let mut bomb = t;
    bomb.bench = [bad(130.0), bad(130.0), bad(130.0)];
    assert_eq!(pr_if_good(&p, &bomb, Lift::Dead, 3, 300.0, FULL), Pr { lift: by(60.0), total: None });
}

#[test]
fn bench_only_division_totals_the_bench() {
    let p = example();
    let t = Attempts::default();
    // The archive's best total (560, full power) is far above a bench: no total claim.
    assert_eq!(pr_if_good(&p, &t, Lift::Bench, 1, 140.0, BENCH_ONLY), Pr { lift: by(10.0), total: None });
    let bencher = Profile { best: Best { bench: Some(150.0), total: Some(150.0), ..Best::default() }, ..example() };
    assert_eq!(pr_if_good(&bencher, &t, Lift::Bench, 2, 155.0, BENCH_ONLY), Pr { lift: by(5.0), total: by(5.0) });
    // A lift the division does not include never makes a total.
    assert_eq!(pr_if_good(&bencher, &t, Lift::Squat, 1, 155.0, BENCH_ONLY).total, None);
}

#[test]
fn pounds_and_odd_kilos_round_the_margin() {
    let p = profile(&rec("get_lifter_dana_whitfield.json"), Some(Equipment::Raw), Units::Lb);
    // Squat best 468.5 lb.
    assert_eq!(pr_if_good(&p, &Attempts::default(), Lift::Squat, 1, 475.0, FULL).lift, by(6.5));
    assert_eq!(pr_if_good(&p, &Attempts::default(), Lift::Squat, 1, 468.5, FULL).lift, None);
    let odd = Profile { best: Best { squat: Some(213.19), ..Best::default() }, ..example() };
    assert_eq!(pr_if_good(&odd, &Attempts::default(), Lift::Squat, 2, 215.0, FULL).lift, by(1.81));
    assert_eq!(pr_if_good(&odd, &Attempts::default(), Lift::Squat, 0, 300.0, FULL), Pr::default());
    assert_eq!(pr_if_good(&odd, &Attempts::default(), Lift::Squat, 4, 300.0, FULL), Pr::default());
}

#[test]
fn pr_set_only_for_good_records_and_ignores_later_lifts() {
    let p = example();
    let mut t = Attempts { squat: [good(190.0), good(200.0), good(207.5)], ..Attempts::default() };
    t.bench = [good(130.0), good(135.0), bad(140.0)];
    t.dead = [good(230.0), good(250.0), NONE];
    let squat3 = pr_set(&p, &t, (Lift::Squat, 3), FULL);
    assert_eq!(squat3, Some(Pr { lift: by(7.5), total: None }), "bench and deadlift came later");
    assert_eq!(serde_json::to_value(squat3).unwrap(), json!({"lift": {"by": 7.5}, "total": null}));
    assert_eq!(pr_set(&p, &t, (Lift::Squat, 2), FULL), None, "200 equals the best");
    assert_eq!(pr_set(&p, &t, (Lift::Bench, 3), FULL), None, "a miss is never a PR");
    assert_eq!(pr_set(&p, &t, (Lift::Dead, 3), FULL), None, "not decided");
    // 207.5 + 135 + 230 = 572.5 at the first deadlift; 592.5 at the second.
    assert_eq!(pr_set(&p, &t, (Lift::Dead, 1), FULL), Some(Pr { lift: None, total: by(12.5) }));
    assert_eq!(pr_set(&p, &t, (Lift::Dead, 2), FULL), Some(Pr { lift: by(10.0), total: by(32.5) }));
}
