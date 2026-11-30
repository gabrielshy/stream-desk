//! `state.decision` and `last.decision` (`design/contract-v1-extensions.md`, "Referee cards and
//! no-lift reasons"): exact JSON.

use sd_core::contract::{Decision, Extras, Last, state_with};
use sd_model::{Card, Cards, Lift, MeetState, RefCall, RefPos, Verdict};
use serde_json::{Value, json};

const G: Verdict = Verdict::Good;
const B: Verdict = Verdict::Bad;

fn cards(list: &[Card]) -> Cards {
    Cards { red: list.contains(&Card::Red), blue: list.contains(&Card::Blue), yellow: list.contains(&Card::Yellow) }
}

fn calls(lights: [Verdict; 3], shown: [&[Card]; 3]) -> [RefCall; 3] {
    let pos = RefPos::ALL;
    [0, 1, 2].map(|i| RefCall { pos: pos[i], good: lights[i] == G, cards: cards(shown[i]) })
}

/// A squat table, as the app's default for USA Powerlifting has it (two labels made long to show
/// the 28-character cut).
fn table(lift: Lift, card: Card) -> (String, String) {
    assert_eq!(lift, Lift::Squat);
    match card {
        Card::Red => ("Depth".into(), "The hip crease did not go below the top of the knees.".into()),
        Card::Blue => ("Lockout, bounce or bar dip".into(), "Knees not locked, a double bounce, or the bar dipping.".into()),
        Card::Yellow => ("  Failed or technical fault and more words  ".into(), "Yellow covers a lift that was not completed.".into()),
    }
}

fn decision(lights: [Verdict; 3], shown: Option<[&[Card]; 3]>, on: bool) -> Value {
    let result = if lights.iter().filter(|v| **v == G).count() >= 2 { G } else { B };
    let c = shown.map(|s| calls(lights, s));
    serde_json::to_value(Decision::new(Lift::Squat, result, lights, c.as_ref(), on, &table)).unwrap()
}

#[test]
fn three_yellow() {
    let y: &[Card] = &[Card::Yellow];
    assert_eq!(
        decision([B, B, B], Some([y, y, y]), true),
        json!({"result": "bad",
               "refs": [{"pos": "left", "good": false, "cards": ["yellow"]},
                        {"pos": "head", "good": false, "cards": ["yellow"]},
                        {"pos": "right", "good": false, "cards": ["yellow"]}],
               "reasons": [{"card": "yellow", "refs": ["left", "head", "right"], "label": "Failed or technical fault an",
                            "detail": "Yellow covers a lift that was not completed."}]})
    );
    assert_eq!("Failed or technical fault an".chars().count(), 28);
}

#[test]
fn a_two_to_one_split_with_two_colours_on_one_referee() {
    assert_eq!(
        decision([B, G, B], Some([&[Card::Red], &[], &[Card::Red, Card::Blue]]), true),
        json!({"result": "bad",
               "refs": [{"pos": "left", "good": false, "cards": ["red"]},
                        {"pos": "head", "good": true, "cards": []},
                        {"pos": "right", "good": false, "cards": ["red", "blue"]}],
               "reasons": [{"card": "red", "refs": ["left", "right"], "label": "Depth",
                            "detail": "The hip crease did not go below the top of the knees."},
                           {"card": "blue", "refs": ["right"], "label": "Lockout, bounce or bar dip",
                            "detail": "Knees not locked, a double bounce, or the bar dipping."}]})
    );
}

#[test]
fn a_good_lift_with_a_dissent_has_no_reasons() {
    assert_eq!(
        decision([G, B, G], Some([&[], &[Card::Red], &[]]), true),
        json!({"result": "good",
               "refs": [{"pos": "left", "good": true, "cards": []},
                        {"pos": "head", "good": false, "cards": ["red"]},
                        {"pos": "right", "good": true, "cards": []}],
               "reasons": []})
    );
    // A card from a referee who gave a white light is no reason, even on a no-lift.
    let v = decision([B, B, G], Some([&[Card::Yellow], &[Card::Yellow], &[Card::Red]]), true);
    assert_eq!(v["reasons"], json!([{"card": "yellow", "refs": ["left", "head"], "label": "Failed or technical fault an",
                                     "detail": "Yellow covers a lift that was not completed."}]));
    assert_eq!(v["refs"][2], json!({"pos": "right", "good": true, "cards": ["red"]}));
}

#[test]
fn red_lights_with_no_cards() {
    let none = json!({"result": "bad",
        "refs": [{"pos": "left", "good": false, "cards": []}, {"pos": "head", "good": false, "cards": []},
                 {"pos": "right", "good": false, "cards": []}],
        "reasons": []});
    assert_eq!(decision([B, B, B], Some([&[], &[], &[]]), true), none);
    // Calls not known at all (a source without them): the lights alone.
    assert_eq!(decision([B, B, B], None, true), none);
}

#[test]
fn the_rule_switched_off_sends_nothing_about_cards() {
    assert_eq!(
        decision([B, G, B], Some([&[Card::Red], &[], &[Card::Red, Card::Blue]]), false),
        json!({"result": "bad",
               "refs": [{"pos": "left", "good": false, "cards": []}, {"pos": "head", "good": true, "cards": []},
                        {"pos": "right", "good": false, "cards": []}],
               "reasons": []})
    );
}

fn last(lights: Option<[Verdict; 3]>) -> Last {
    Last {
        id: "l1".into(),
        name: "Ana Example".into(),
        team: "Team".into(),
        class_label: "Open 75 kg".into(),
        lift: Lift::Squat,
        attempt: 2,
        weight: Some(150.0),
        result: Some(B),
        lights,
        calls: None,
        decision: None,
    }
}

#[test]
fn decision_is_sent_exactly_with_lights_and_last_decision_with_last() {
    let y: &[Card] = &[Card::Yellow];
    let lights = [B, B, B];
    let d = Decision::new(Lift::Squat, B, lights, Some(&calls(lights, [y, y, y])), true, &table);
    let mut m = MeetState::sample();
    let extras = Extras { decision: Some(d.clone()), last: Some(Last { decision: Some(d.clone()), ..last(Some(lights)) }), ..Extras::default() };
    // No lights on the bar: no `decision`, whatever the app passes.
    let v: Value = serde_json::from_str(&state_with(&m, &extras)).unwrap();
    assert!(v.get("decision").is_none());
    assert_eq!(v["last"]["decision"], serde_json::to_value(&d).unwrap());
    assert!(v["last"].get("calls").is_none(), "the raw calls are never sent");
    m.lights = Some(lights);
    let v: Value = serde_json::from_str(&state_with(&m, &extras)).unwrap();
    assert_eq!(v["decision"], serde_json::to_value(&d).unwrap());
    // `last` without a decision has no `decision` key at all.
    let v: Value = serde_json::from_str(&state_with(&m, &Extras { last: Some(last(None)), ..Extras::default() })).unwrap();
    assert!(v["last"].get("decision").is_none() && v.get("decision").is_none());
    // The v1 attempts carry no calls.
    m.lifters[0].attempts.squat[0].calls = Some(calls(lights, [y, y, y]));
    m.calls = Some(calls(lights, [y, y, y]));
    let v: Value = serde_json::from_str(&state_with(&m, &Extras::default())).unwrap();
    assert!(v.get("calls").is_none() && v["lifters"][0]["attempts"]["squat"][0].get("calls").is_none());
}
