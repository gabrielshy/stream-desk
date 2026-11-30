//! "Step by hand" (`hand.rs`, the Rehearsal panel) on the invented meet: each control produces
//! the expected overlay fields on the next message; hand mode stops the simulator; back to "Run
//! by itself" resumes; refused while the stream is live.

use std::cell::RefCell;

use sd_model::Card;
use serde_json::Value;

use crate::hand;
use crate::scenes_lifters::connected;
use crate::state::App;
use crate::tests::runtime;

fn hand_app() -> App {
    let mut app = App::start();
    app.out.captured = Some(RefCell::new(Vec::new()));
    connected(&mut app, true);
    crate::rehearsal::start(&mut app, 0.0);
    hand::set_hand(&mut app, true, 0.0);
    app
}

fn last_state(app: &App) -> Value {
    crate::tests_history::taken(app).into_iter().rev().find(|v| v["type"] == "state").expect("a state")
}

#[test]
fn step_by_hand_stops_the_simulator_and_run_by_itself_resumes() {
    let app = hand_app();
    assert!(hand::active(&app));
    let mut rt = runtime(app);
    let before = rt.state.meet.clone();
    for _ in 0..60 {
        rt.frame(1.0);
    }
    assert_eq!(rt.state.meet, before, "nothing changes over a simulated minute");
    rt.update(|a, tx| hand::set_hand(a, false, tx.clock()));
    let mut changed = false;
    for _ in 0..90 {
        rt.frame(1.0);
        changed |= rt.state.meet != before;
    }
    assert!(changed, "running by itself again");
}

#[test]
fn refused_while_the_stream_is_live() {
    let mut app = App::start();
    connected(&mut app, true);
    crate::rehearsal::start(&mut app, 0.0);
    crate::obs::handle_update(&mut app, sd_obs::Update::Stream { live: true, secs: Some(5) }, 0.0);
    hand::set_hand(&mut app, true, 0.0);
    assert!(!hand::active(&app));
    assert!(crate::tests::log_has(&app, "Step by hand refused"));
}

#[test]
fn each_control_reaches_the_overlay() {
    let mut app = hand_app();
    // A lifter whose history is shown: Set a lift PR, then `pr` on the next state.
    let shown = app
        .meet
        .as_ref()
        .and_then(|m| m.lifters.iter().find(|l| hand::lift_pr(&hand_app_with(&l.id)).is_ok()).map(|l| l.id.clone()));
    let id = shown.expect("a lifter with shown history in the invented flight");
    hand::select(&mut app, &id, 1.0);
    let w = hand::lift_pr(&app).expect("a PR weight");
    hand::set_weight(&mut app, w, " for a squat PR", 1.0);
    let s = last_state(&app);
    assert_eq!(s["currentId"].as_str(), Some(id.as_str()));
    assert!(s.get("pr").is_some_and(|p| !p.is_null()), "pr after Set a lift PR: {}", s.get("pr").map(Value::to_string).unwrap_or_default());
    assert!(crate::tests::log_has(&app, "Rehearsal: set the bar to"));
    // Move up: ifSuccessful.place better than before.
    if let Ok((w, from, to)) = hand::move_up(&app) {
        hand::set_weight(&mut app, w, "", 2.0);
        let s = last_state(&app);
        assert_eq!(s["ifSuccessful"]["place"].as_u64(), Some(u64::from(to)), "from {from} to {to}");
    }
    // Clock.
    hand::clock(&mut app, None, true, 3.0);
    assert_eq!(last_state(&app)["clock"], 60);
    hand::clock(&mut app, Some(10), false, 3.5);
    assert_eq!(last_state(&app)["clock"], 10);
    hand::clock(&mut app, None, false, 4.0);
    assert!(last_state(&app)["clock"].is_null());
    // Record attempt.
    hand::cycle_record(&mut app, 4.5);
    assert_eq!(last_state(&app)["flags"]["record"], "state");
    hand::cycle_record(&mut app, 4.6);
    assert_eq!(last_state(&app)["flags"]["record"], "american");
    // Each decision preset: decision refs and reasons.
    let lift = app.meet.as_ref().map(|m| m.lift).expect("a meet");
    for (k, (_, calls)) in hand::presets(&app, lift).into_iter().enumerate() {
        hand::clear_decision(&mut app, 5.0 + k as f64);
        hand::decide(&mut app, calls, 5.5 + k as f64);
        let s = last_state(&app);
        let refs: Vec<bool> = s["decision"]["refs"].as_array().expect("refs").iter().map(|r| r["good"].as_bool().unwrap_or(true)).collect();
        assert_eq!(refs, calls.map(|c| c.good).to_vec(), "preset {k}");
        let reasons = s["decision"]["reasons"].as_array().map_or(0, Vec::len);
        assert_eq!(reasons > 0, calls.iter().filter(|c| !c.good).count() >= 2, "preset {k}: {}", s["decision"]);
    }
    // The per-referee editor: two colours on the left referee.
    hand::clear_decision(&mut app, 10.0);
    hand::toggle_light(&mut app, 0);
    hand::toggle_card(&mut app, 0, Card::Blue);
    hand::toggle_light(&mut app, 2);
    let draft = app.demo.as_ref().map(|d| d.hand.refs).expect("a demo");
    hand::decide(&mut app, draft, 10.5);
    let s = last_state(&app);
    assert_eq!(s["decision"]["refs"][0]["cards"], serde_json::json!(["red", "blue"]));
    // Clear: the attempt undecided again, no lights.
    hand::clear_decision(&mut app, 11.0);
    assert!(last_state(&app)["lights"].is_null());
    // Leaving the rehearsal discards the hand state.
    crate::rehearsal::stop(&mut app, 12.0);
    assert!(app.demo.is_none() && hand::record(&app).is_none());
}

/// A fresh hand app with `id` on the platform (to probe which lifters have shown history).
fn hand_app_with(id: &str) -> App {
    let mut app = hand_app();
    hand::select(&mut app, id, 0.5);
    app
}

#[test]
fn the_scenarios_stage_their_cases() {
    let mut app = hand_app();
    for (k, _) in hand::SCENARIOS {
        hand::scenario(&mut app, k, 1.0);
    }
    assert!(crate::tests::log_has(&app, "Rehearsal: look for"));
    let lines = app.engine.desk.log.iter().filter(|l| l.text.starts_with("Rehearsal: look for")).count();
    assert!(lines >= 5, "{lines}: {:?}", app.engine.desk.log.iter().take(20).map(|l| l.text.clone()).collect::<Vec<_>>());
}
