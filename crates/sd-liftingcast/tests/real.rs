//! The mapping, proven on real (anonymised) LiftingCast documents from 2026-11-21:
//! `fixtures/real-fixture-2026-11-21.json` holds one flight of one platform, the meet, its
//! divisions, both platforms and all six referee documents.

use std::time::Duration;

use serde_json::{Value, json};

use sd_liftingcast::{AttemptFlags, PlatformInfo, Store};
use sd_model::{Attempt, Lift, Verdict};

const G: Verdict = Verdict::Good;
const B: Verdict = Verdict::Bad;
const P1: &str = "pb36fa0im0tr";

// Lifter ids in the fixture (names there are invented).
const GRAY: &str = "lhypdo0rf2m6";
const DEVON: &str = "l7csq5v8gnac";
const INDY: &str = "lkqmkudzx7la";

fn docs() -> Vec<Value> {
    let text = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/real-fixture-2026-11-21.json"))
        .unwrap();
    let v: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(v["platformId"], P1);
    v["docs"].as_array().unwrap().clone()
}

fn store() -> Store {
    let mut s = Store::new();
    for d in docs() {
        s.apply(&d);
    }
    s
}

fn doc(s: &[Value], id: &str) -> Value {
    s.iter().find(|d| d["_id"] == id).unwrap().clone()
}

#[test]
fn current_lifter_class_label_and_all_nine_slots() {
    let m = store().to_meet_state(P1, None).unwrap();
    assert_eq!(m.current_id.as_deref(), Some(GRAY), "platform.currentAttemptId = a2s-{GRAY}");
    assert_eq!((m.lift, m.attempt), (Lift::Squat, 2));
    let l = m.current().unwrap();
    assert_eq!(l.name, "Gray Ellis");
    assert_eq!(l.team, "Texas A&M University Powerlifting");
    assert_eq!(l.lot, 216);
    assert_eq!(l.flight, "B");
    assert_eq!(l.class_label, "Men's Raw Collegiate 67.5 kg", "division + weightClasses[w-3].name + meet units");
    assert_eq!((m.division.as_str(), m.flight.as_str()), ("Men's Raw Collegiate 67.5 kg", "B"));
    let w = |w: f32, r: Option<Verdict>| Attempt { weight: Some(w), result: r, calls: None };
    let none = Attempt::default();
    // The decided opener carries the referees' calls (with their cards); compared apart.
    let calls = l.attempts.squat[0].calls.expect("the decided opener's calls");
    assert!(calls.iter().all(|c| c.good) || calls.iter().filter(|c| !c.good).all(|c| !c.cards.is_empty()));
    let plain = |a: [Attempt; 3]| a.map(|x| Attempt { calls: None, ..x });
    assert_eq!(plain(l.attempts.squat), [w(162.5, Some(G)), w(177.5, None), none]);
    assert_eq!(l.attempts.bench, [w(125.0, None), none, none]);
    assert_eq!(l.attempts.dead, [w(200.0, None), none, none]);
    // Every lifter in the flight reads the same division and class.
    assert!(m.lifters.iter().all(|l| l.class_label == "Men's Raw Collegiate 67.5 kg"));
}

/// FINDINGS' rule `[session, lift, flight, attemptNumber, endOfRound, weight, lot]` over attempts
/// with a weight and no result. On the fixture it puts the platform's `currentAttemptId` first, and
/// the live recording confirms the next two: the scorer called DEVON, then INDY.
#[test]
fn lifting_order_matches_current_attempt_then_on_deck_and_in_the_hole() {
    let m = store().to_meet_state(P1, None).unwrap();
    let ids: Vec<&str> = m.lifters.iter().map(|l| l.id.as_str()).collect();
    assert_eq!(ids[0], GRAY, "the rule's first attempt is the scorer's current attempt");
    // Second attempts by weight (177.5, 180, 185, 195, 202.5, 210), then third attempts
    // (150, 170, 175, 180).
    assert_eq!(
        ids,
        [GRAY, DEVON, INDY, "l565hik1e5je", "lhjhf9aeupa3", "l883mny7he8h", "l6u6bkdzml8g", "l1k76o2mr7tq", "lkaoqjtbm0sh", "lxg4uuyo7tr6"]
    );
    let next: Vec<&str> = m.upcoming().take(2).map(|l| l.id.as_str()).collect();
    assert_eq!(next, [DEVON, INDY], "on deck, in the hole");
}

#[test]
fn lights_from_decisions_in_left_head_right_order_else_referees() {
    let all = docs();
    let mut s = store();
    assert_eq!(s.to_meet_state(P1, None).unwrap().lights, None, "referee docs null, no decisions yet");

    // Point the platform at a decided attempt: decisions left good, head good, right bad.
    let mut p = doc(&all, P1);
    p["currentAttemptId"] = json!("a2s-lkaoqjtbm0sh");
    s.apply(&p);
    assert_eq!(s.to_meet_state(P1, None).unwrap().lights, Some([G, G, B]));

    // Back to an undecided attempt: the three live referee documents are used when all are set.
    p["currentAttemptId"] = json!(format!("a2s-{GRAY}"));
    s.apply(&p);
    for (pos, d) in [("left", "bad"), ("head", "good")] {
        let mut r = doc(&all, &format!("r{pos}-{P1}"));
        r["decision"] = json!(d);
        s.apply(&r);
    }
    assert_eq!(s.to_meet_state(P1, None).unwrap().lights, None, "two of three: no lights");
    let mut r = doc(&all, &format!("rright-{P1}"));
    r["decision"] = json!("good");
    s.apply(&r);
    assert_eq!(s.to_meet_state(P1, None).unwrap().lights, Some([B, G, G]));
}

#[test]
fn platforms_and_meet_info() {
    let s = store();
    let platforms =
        vec![PlatformInfo { id: P1.into(), name: "1".into() }, PlatformInfo { id: "pt8s00z9ncg7".into(), name: "2".into() }];
    assert_eq!(s.platforms(), platforms);
    let i = s.meet_info();
    assert!(i.name.contains("Texas Collegiate State Championships"), "{}", i.name);
    assert_eq!((i.units.as_str(), i.federation.as_str()), ("KG", "USAPL"));
    assert_eq!((i.date.as_str(), i.date_format.as_str()), ("11/21/2026", "MM/DD/YYYY"));
    assert_eq!(i.platforms, platforms);
    assert_eq!(s.view(P1).unwrap().platform_name, "1");
}

#[test]
fn class_label_units_and_fallbacks() {
    let all = docs();
    let mut s = store();
    let label = |s: &Store| s.to_meet_state(P1, None).unwrap().current().unwrap().class_label.clone();

    let mut meet = doc(&all, "mkkqgh1kxe8m");
    meet["units"] = json!("LB");
    s.apply(&meet);
    assert_eq!(label(&s), "Men's Raw Collegiate 67.5 lb");

    // Top class: the class name as stored ("140+"), unit appended.
    let mut gray = doc(&all, GRAY);
    gray["divisions"][0]["declaredAwardsWeightClassId"] = json!("w-11");
    s.apply(&gray);
    assert_eq!(label(&s), "Men's Raw Collegiate 140+ lb");

    // A non-numeric class name gets no unit.
    gray["divisions"] = json!([{"divisionId": "dnz4vi95x0by", "declaredAwardsWeightClassId": "w-0"}]);
    s.apply(&gray);
    assert_eq!(label(&s), "Men's Raw Guest All Guest");

    // Unknown class key: division name alone. Several divisions: the first one counts.
    gray["divisions"] = json!([
        {"divisionId": "dir94afk3grq", "declaredAwardsWeightClassId": "w-99"},
        {"divisionId": "d3zzfaaq0yed", "declaredAwardsWeightClassId": "w-3"}
    ]);
    s.apply(&gray);
    assert_eq!(label(&s), "Men's Raw Collegiate");

    // Unknown division, or none: empty.
    gray["divisions"] = json!([{"divisionId": "dnope", "declaredAwardsWeightClassId": "w-3"}]);
    s.apply(&gray);
    assert_eq!(label(&s), "");
    gray["divisions"] = json!("not a list");
    s.apply(&gray);
    assert_eq!(label(&s), "");
}

#[test]
fn break_timer_is_never_a_lifters_clock() {
    let all = docs();
    let mut s = store();
    // The fixture's platform is running a 60 s lifter clock.
    let v = s.view(P1).unwrap();
    assert!(v.clock_started && !v.is_break_timer());
    assert_eq!(v.clock_remaining(Some(Duration::from_secs(15))), Some(45));
    assert_eq!(v.break_remaining(Some(Duration::from_secs(15))), None);

    let mut p = doc(&all, P1);
    for (ms, lifter, brk) in [(120_000, Some(110), None), (120_001, None, Some(111)), (600_000, None, Some(590))] {
        p["clockTimerLength"] = json!(ms);
        s.apply(&p);
        let v = s.view(P1).unwrap();
        let since = Some(Duration::from_secs(10));
        assert_eq!(v.to_meet_state(since).clock, lifter, "{ms} ms");
        assert_eq!(v.break_remaining(since), brk, "{ms} ms");
    }
    p["clockState"] = json!("initial");
    s.apply(&p);
    assert_eq!(s.view(P1).unwrap().break_remaining(None), None, "stopped");
}

#[test]
fn attempt_flags() {
    let all = docs();
    let mut s = store();
    assert_eq!(s.view(P1).unwrap().flags, AttemptFlags::default());
    let mut a = doc(&all, &format!("a2s-{GRAY}"));
    a["americanRecord"] = json!(true);
    a["juryOverride"] = Value::Null;
    s.apply(&a);
    let mut p = doc(&all, P1);
    p["attemptChangeInProgress"] = json!(true);
    s.apply(&p);
    let f = s.view(P1).unwrap().flags;
    assert_eq!(f, AttemptFlags { american_record: true, attempt_change_in_progress: true, jury_overturned: false });
    a["juryOverturnCard"] = json!({"red": true});
    s.apply(&a);
    assert!(s.view(P1).unwrap().flags.jury_overturned);
}
