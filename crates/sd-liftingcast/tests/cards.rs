//! Referee cards: every shape seen or imaginable in `attempt.decisions` and the referee documents.

use serde_json::{Value, json};

use sd_liftingcast::Store;
use sd_liftingcast::docs::{AttemptDoc, RefereeDoc};
use sd_model::{Cards, RefCall, RefPos, Verdict};

fn attempt(v: Value) -> AttemptDoc {
    serde_json::from_value(v).unwrap()
}

const NONE: Cards = Cards { red: false, blue: false, yellow: false };
const RED: Cards = Cards { red: true, blue: false, yellow: false };
const YELLOW: Cards = Cards { red: false, blue: false, yellow: true };

fn calls(v: Value) -> Option<[RefCall; 3]> {
    attempt(json!({ "decisions": v })).decisions.and_then(|d| d.calls())
}

#[test]
fn every_card_shape_in_attempt_decisions() {
    let c = |red: Value, blue: Value, yellow: Value| json!({"red": red, "blue": blue, "yellow": yellow});
    let got = calls(json!({
        "left": {"decision": "bad", "cards": c(json!(false), json!(false), json!(true))},
        "head": {"decision": "good", "cards": c(json!(false), json!(false), json!(false))},
        "right": {"decision": "bad", "cards": c(json!(true), json!(true), json!(false))},
    }))
    .unwrap();
    assert_eq!(got[0], RefCall { pos: RefPos::Left, good: false, cards: YELLOW });
    assert_eq!(got[1], RefCall { pos: RefPos::Head, good: true, cards: NONE });
    assert_eq!(got[2], RefCall { pos: RefPos::Right, good: false, cards: Cards { red: true, blue: true, yellow: false } });

    // A missing cards object, null, a list, a string: no cards, the decision still counts.
    for odd in [Value::Null, json!([true]), json!("red"), json!(7)] {
        let got = calls(json!({"left": {"decision": "bad", "cards": odd}, "head": {"decision": "bad"}, "right": {"decision": "good"}})).unwrap();
        assert!(got.iter().all(|c| c.cards == NONE), "{got:?}");
        assert_eq!(got.map(|c| c.good), [false, false, true]);
    }
    // Non-boolean values and missing colours read as not shown; `true` only counts as true.
    let got = calls(json!({
        "left": {"decision": "bad", "cards": {"red": "true", "blue": 1, "yellow": null}},
        "head": {"decision": "bad", "cards": {"red": true}},
        "right": {"decision": "bad", "cards": {}},
    }))
    .unwrap();
    assert_eq!(got.map(|c| c.cards), [NONE, RED, NONE]);
    // A card on a good decision is kept (a dissent).
    let got = calls(json!({"left": {"decision": "good", "cards": {"red": true, "blue": false, "yellow": false}},
        "head": {"decision": "good"}, "right": {"decision": "good"}}))
    .unwrap();
    assert_eq!(got[0], RefCall { pos: RefPos::Left, good: true, cards: RED });
    // Fewer than three decisions, or a decision that is not good or bad: no calls (and no lights).
    for partial in [
        json!({"left": {"decision": "bad", "cards": {"red": true}}, "head": {"decision": "bad"}}),
        json!({"left": {"decision": "bad"}, "head": {"decision": "maybe"}, "right": {"decision": "bad"}}),
        json!({"left": "bad", "head": {"decision": "bad"}, "right": {"decision": "bad"}}),
    ] {
        let a = attempt(json!({ "decisions": partial }));
        assert_eq!(a.decisions.as_ref().and_then(|d| d.calls()), None);
        assert_eq!(a.decisions.as_ref().and_then(|d| d.lights()), None);
    }
}

#[test]
fn referee_documents_carry_cards() {
    let r: RefereeDoc = serde_json::from_value(json!({"platformId": "p1", "position": "left", "decision": "bad", "cards": {"red": false, "blue": true, "yellow": false}})).unwrap();
    assert_eq!(r.call(RefPos::Left), Some(RefCall { pos: RefPos::Left, good: false, cards: Cards { red: false, blue: true, yellow: false } }));
    let off: RefereeDoc = serde_json::from_value(json!({"platformId": "p1", "position": "left", "decision": null, "cards": null})).unwrap();
    assert_eq!(off.call(RefPos::Left), None);
    let odd: RefereeDoc = serde_json::from_value(json!({"platformId": "p1", "position": "left", "decision": "good", "cards": "x"})).unwrap();
    assert_eq!(odd.call(RefPos::Left).map(|c| c.cards), Some(NONE));
}

fn base() -> Store {
    let mut s = Store::new();
    for d in [
        json!({"_id": "p1", "name": "1", "currentAttemptId": "a1s-l1", "clockState": "initial", "clockTimerLength": 60000}),
        json!({"_id": "l1", "name": "A", "platformId": "p1", "session": 1, "flight": "A", "lot": 1}),
        json!({"_id": "l2", "name": "B", "platformId": "p1", "session": 1, "flight": "A", "lot": 2}),
        json!({"_id": "a1s-l1", "lifterId": "l1", "liftName": "squat", "attemptNumber": "1", "weight": 100}),
        json!({"_id": "a1s-l2", "lifterId": "l2", "liftName": "squat", "attemptNumber": "1", "weight": 110}),
    ] {
        s.apply(&d);
    }
    s
}

fn referee(pos: &str, decision: Value, cards: Value) -> Value {
    json!({"_id": format!("r{pos}-p1"), "platformId": "p1", "position": pos, "decision": decision, "cards": cards})
}

#[test]
fn live_cards_follow_the_lights_and_are_held_with_them() {
    let mut s = base();
    s.apply(&referee("left", json!("bad"), json!({"red": true, "blue": false, "yellow": false})));
    s.apply(&referee("head", json!("bad"), json!({"red": true, "blue": false, "yellow": true})));
    let m = s.to_meet_state("p1", None).unwrap();
    assert_eq!((m.lights, m.calls), (None, None), "two of three: nothing yet");
    s.apply(&referee("right", json!("good"), json!({"red": false, "blue": false, "yellow": false})));
    let m = s.to_meet_state("p1", None).unwrap();
    assert_eq!(m.lights, Some([Verdict::Bad, Verdict::Bad, Verdict::Good]));
    let c = m.calls.unwrap();
    assert_eq!(c.map(|c| c.cards), [RED, Cards { red: true, blue: false, yellow: true }, NONE]);

    // The next lifter is called while the referee documents still hold this attempt's calls:
    // neither lights nor cards show for the new attempt.
    s.apply(&json!({"_id": "p1", "name": "1", "currentAttemptId": "a1s-l2", "clockState": "initial", "clockTimerLength": 60000}));
    let m = s.to_meet_state("p1", None).unwrap();
    assert_eq!((m.current_id.as_deref(), m.lights, m.calls), (Some("l2"), None, None));
    // The decided attempt's record keeps its cards for good.
    s.apply(&json!({"_id": "a1s-l1", "lifterId": "l1", "liftName": "squat", "attemptNumber": "1", "weight": 100, "result": "bad",
        "decisions": {"left": {"decision": "bad", "cards": {"red": true, "blue": false, "yellow": false}},
                      "head": {"decision": "bad", "cards": {"red": true, "blue": false, "yellow": true}},
                      "right": {"decision": "good", "cards": {"red": false, "blue": false, "yellow": false}}}}));
    let roster = s.roster();
    let e = roster.entrants.iter().find(|e| e.lifter_id == "l1").unwrap();
    assert_eq!(e.attempts.squat[0].calls.map(|c| c.map(|c| c.cards)), Some([RED, Cards { red: true, blue: false, yellow: true }, NONE]));
    // Cleared seats release; the new lifter's own calls then show.
    for p in ["left", "head", "right"] {
        s.apply(&referee(p, Value::Null, Value::Null));
    }
    for p in ["left", "head", "right"] {
        s.apply(&referee(p, json!("bad"), json!({"red": false, "blue": false, "yellow": true})));
    }
    let m = s.to_meet_state("p1", None).unwrap();
    assert_eq!(m.calls.map(|c| c.map(|c| c.cards)), Some([YELLOW; 3]));
}

#[test]
fn the_attempts_own_decisions_win_over_the_referee_documents() {
    let mut s = base();
    for p in ["left", "head", "right"] {
        s.apply(&referee(p, json!("good"), json!({"red": false, "blue": false, "yellow": false})));
    }
    s.apply(&json!({"_id": "a1s-l1", "lifterId": "l1", "liftName": "squat", "attemptNumber": "1", "weight": 100, "result": "bad",
        "decisions": {"left": {"decision": "bad", "cards": {"yellow": true}}, "head": {"decision": "bad", "cards": {"yellow": true}},
                      "right": {"decision": "good"}}}));
    let m = s.to_meet_state("p1", None).unwrap();
    assert_eq!(m.calls.map(|c| c.map(|c| (c.good, c.cards))), Some([(false, YELLOW), (false, YELLOW), (true, NONE)]));
}
