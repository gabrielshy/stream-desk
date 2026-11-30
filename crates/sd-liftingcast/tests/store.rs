//! Store and document parsing without the network.

use std::time::Duration;

use serde_json::{Value, json};

use sd_liftingcast::Store;
use sd_liftingcast::docs::AttemptDoc;
use sd_model::Verdict;

fn attempt(v: Value) -> AttemptDoc {
    serde_json::from_value(v).unwrap()
}

#[test]
fn attempt_fields_are_tolerant() {
    assert_eq!(attempt(json!({"attemptNumber": "2"})).number(), Some(2));
    assert_eq!(attempt(json!({"attemptNumber": 3})).number(), Some(3));
    assert_eq!(attempt(json!({"attemptNumber": "7"})).number(), None);
    assert_eq!(attempt(json!({"attemptNumber": [1]})).number(), None);
    assert_eq!(attempt(json!({"weight": 100})).entered_weight(), Some(100.0));
    assert_eq!(attempt(json!({"weight": " 102.5 "})).entered_weight(), Some(102.5));
    assert_eq!(attempt(json!({"weight": null})).entered_weight(), None);
    assert_eq!(attempt(json!({})).entered_weight(), None);
    assert_eq!(attempt(json!({"weight": 0})).entered_weight(), None);
    assert_eq!(attempt(json!({"weight": "heavy"})).entered_weight(), None);
    assert_eq!(attempt(json!({"result": "maybe"})).result, None);
    assert_eq!(attempt(json!({"decisions": "x"})).decisions, None);
}

#[test]
fn unknown_and_malformed_documents_are_ignored() {
    let mut s = Store::new();
    assert!(!s.apply(&json!("text")));
    assert!(!s.apply(&json!({"no": "id"})));
    assert!(!s.apply(&json!({"_id": "zfoo"})));
    assert!(!s.apply(&json!({"_id": "_design/x"})));
    assert!(!s.apply(&json!({"_id": ""})));
    assert!(s.is_empty());
    assert!(s.apply(&json!({"_id": "p1", "name": 3, "clockTimerLength": "abc"})));
    assert_eq!(s.platforms()[0].name, "");
    assert!(!s.apply(&json!({"_id": "p1", "name": 3, "clockTimerLength": "abc"})), "no change");
    assert!(s.apply(&json!({"_id": "p1", "_deleted": true})));
    assert!(s.is_empty());
}

#[test]
fn clock_counts_down_from_timer_length() {
    let mut s = Store::new();
    s.apply(&json!({"_id": "p1", "clockState": "started", "clockTimerLength": 60000}));
    let v = s.view("p1").unwrap();
    assert_eq!(v.clock_remaining(None), Some(60));
    assert_eq!(v.clock_remaining(Some(Duration::from_millis(500))), Some(60));
    assert_eq!(v.clock_remaining(Some(Duration::from_millis(1500))), Some(59));
    assert_eq!(v.clock_remaining(Some(Duration::from_secs(90))), Some(0));
    s.apply(&json!({"_id": "p1", "clockState": "initial", "clockTimerLength": 60000}));
    assert_eq!(s.to_meet_state("p1", Some(Duration::from_secs(1))).unwrap().clock, None);
    assert!(s.view("p2").is_none());
}

#[test]
fn referee_lights_need_all_three() {
    let mut s = Store::new();
    s.apply(&json!({"_id": "p1"}));
    s.apply(&json!({"_id": "rleft-p1", "platformId": "p1", "position": "left", "decision": "good"}));
    s.apply(&json!({"_id": "rhead-p1", "platformId": "p1", "position": "head", "decision": "bad"}));
    assert_eq!(s.to_meet_state("p1", None).unwrap().lights, None);
    s.apply(&json!({"_id": "rright-p1", "platformId": "p1", "position": "right", "decision": "good"}));
    assert_eq!(
        s.to_meet_state("p1", None).unwrap().lights,
        Some([Verdict::Good, Verdict::Bad, Verdict::Good])
    );
}

/// Real meets clear the referee documents about 3 s after the next lifter is called. Once the
/// current attempt changes, the live referee documents are not shown until all three were seen
/// cleared; the attempt's own `decisions` still count.
#[test]
fn referee_lights_wait_for_a_clear_after_the_attempt_changes() {
    let (g, b) = (Verdict::Good, Verdict::Bad);
    let referee = |pos: &str, decision: Value| json!({"_id": format!("r{pos}-p1"), "platformId": "p1", "position": pos, "decision": decision});
    let lights = |s: &Store| s.to_meet_state("p1", None).unwrap().lights;
    let mut s = Store::new();
    s.apply(&json!({"_id": "p1", "currentAttemptId": "a1"}));
    for pos in ["left", "head", "right"] {
        s.apply(&referee(pos, json!("good")));
    }
    assert_eq!(lights(&s), Some([g, g, g]), "the attempt's own lights");
    // The next lifter is called: the previous decisions are not this attempt's.
    s.apply(&json!({"_id": "p1", "currentAttemptId": "a2"}));
    assert_eq!(lights(&s), None);
    s.apply(&referee("left", Value::Null));
    s.apply(&referee("head", Value::Null));
    assert_eq!(lights(&s), None, "the right seat still holds the old decision");
    // Left and head were seen cleared, so their new decisions are this attempt's; right is held.
    s.apply(&referee("left", json!("bad")));
    s.apply(&referee("head", json!("good")));
    assert_eq!(lights(&s), None, "right still holds the previous attempt's decision");
    s.apply(&referee("right", Value::Null));
    assert_eq!(lights(&s), None, "all three seen cleared; right has not decided yet");
    s.apply(&referee("right", json!("good")));
    assert_eq!(lights(&s), Some([b, g, g]), "all three were seen cleared: read again");

    // The attempt's own decisions are shown even while the seats are held.
    s.apply(&json!({"_id": "p1", "currentAttemptId": "a3"}));
    assert_eq!(lights(&s), None);
    s.apply(&json!({"_id": "a1s-l1", "lifterId": "l1", "decisions": {
        "left": {"decision": "bad"}, "head": {"decision": "bad"}, "right": {"decision": "good"}}}));
    s.apply(&json!({"_id": "l1", "platformId": "p1"}));
    s.apply(&json!({"_id": "p1", "currentAttemptId": "a1s-l1"}));
    assert_eq!(lights(&s), Some([b, b, g]), "from the attempt's decisions");

    // Seats already clear when the attempt changes are not held; a deleted seat counts as clear.
    let mut s = Store::new();
    s.apply(&json!({"_id": "p1", "currentAttemptId": "a1"}));
    s.apply(&referee("left", Value::Null));
    s.apply(&referee("head", json!("good")));
    s.apply(&referee("right", json!("good")));
    s.apply(&json!({"_id": "p1", "currentAttemptId": "a2"}));
    s.apply(&json!({"_id": "rhead-p1", "_deleted": true}));
    s.apply(&referee("right", Value::Null));
    for pos in ["left", "head", "right"] {
        s.apply(&referee(pos, json!("good")));
    }
    assert_eq!(lights(&s), Some([g, g, g]));
}
