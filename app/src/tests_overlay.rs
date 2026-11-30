//! What the overlay is sent (`overlay_state.rs`, `design/contract-v1-extensions.md`), mostly by
//! playing the recorded fixture through the app's real poll (`lc::poll` drains the player, one
//! recording second per Rune second) and reading every message the app sends.

use std::cell::RefCell;
use std::collections::HashSet;
use std::time::Duration;

use rune::Runtime;
use serde_json::Value;
use sd_core::Event;
use sd_liftingcast::{Update, playback};
use sd_model::{Attempt, Attempts, Command, Entrant, Lift, Lifter, MeetState, Roster, Scene, Verdict};

use crate::lc::handle_update;
use crate::overlay_state::{self, HOLD_S};
use crate::state::{App, Tab};
use crate::tests::{element_label, on_tab, press, runtime, with};
use crate::tests_timer::{overlay_connect, overlay_read};

const FIXTURE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../crates/sd-liftingcast/tests/fixtures/tx-collegiate-state-2026-11-21-15min.jsonl");
const CLASS_67: &str = "Men's Raw Collegiate 67.5 kg";

fn capture(app: &mut App) {
    app.out.captured = Some(RefCell::new(Vec::new()));
}

/// The messages sent since the last call.
fn taken(app: &App) -> Vec<Value> {
    let Some(log) = &app.out.captured else { return Vec::new() };
    log.borrow_mut().drain(..).map(|s| serde_json::from_str(&s).expect("contract JSON")).collect()
}

fn text_of(rt: &Runtime<App>, key: &str) -> Option<String> {
    rt.elements().into_iter().find(|e| !e.exiting && e.key.as_deref() == Some(key)).and_then(|e| e.text)
}

fn any_text(rt: &Runtime<App>, pred: impl Fn(&str) -> bool) -> Option<String> {
    rt.elements().into_iter().filter(|e| !e.exiting).filter_map(|e| e.text).find(|t| pred(t))
}

fn ids(v: &Value) -> Vec<String> {
    v.as_array().into_iter().flatten().filter_map(|l| l["id"].as_str().map(String::from)).collect()
}

/// The recording loaded but not yet stepped, on the Live desk, capturing what is sent.
fn recorded() -> Runtime<App> {
    let mut app = App::start();
    capture(&mut app);
    let mut rt = runtime(app);
    let player = playback::open(FIXTURE, None, 1e-9).expect("the fixture opens");
    rt.update(|s, tx| {
        s.lc.rec.path = Some(FIXTURE.into());
        crate::lc_play::begin(s, player, tx.clock());
    });
    rt
}

/// One recording second: jump the player there, then one real frame (`lc::poll` drains it).
fn step(rt: &mut Runtime<App>, t: u64) {
    if let Some(p) = &rt.state.lc.rec.player {
        p.jump_to(Duration::from_secs(t));
    }
    rt.frame(1.0);
}

#[test]
fn the_recorded_meet_sends_what_the_spec_asks_for() {
    let mut rt = recorded();
    let mut last_state: Option<Value> = None;
    let mut decided: Option<(String, u64)> = None;
    let mut clock_since = false;
    let mut flight_orders: Vec<(String, Value)> = Vec::new();
    let mut events: Vec<Value> = Vec::new();
    let (mut held_steps, mut end_next, mut class_67, mut checked_place, mut pace_seen, mut place_line) = (0, 0, 0, 0, false, false);
    let mut seen_last: Option<(String, Lift, u8)> = None;
    for t in 1..=890u64 {
        let clock_before = rt.state.meet.as_ref().is_some_and(|m| m.clock.is_some());
        step(&mut rt, t);
        let app = &rt.state;
        for m in taken(app) {
            match m["type"].as_str() {
                Some("state") => {
                    // Never a null or unknown currentId: always the first of `lifters`.
                    let id = m["currentId"].as_str().unwrap_or_else(|| panic!("currentId at {t}: {m}"));
                    let list = ids(&m["lifters"]);
                    assert_eq!(list.first().map(String::as_str), Some(id), "at {t}");
                    assert_eq!(list.iter().collect::<HashSet<_>>().len(), list.len(), "each lifter once at {t}");
                    assert!(m["next"].as_array().is_some_and(|n| n.len() <= 2));
                    assert_eq!(m["units"], "kg");
                    let fo = m["flightOrder"].clone();
                    assert_eq!(fo["rows"].as_array().map(Vec::len), Some(list.len()), "the whole flight at {t}");
                    let key = format!("{}/{}", fo["flight"], fo["lift"]);
                    match flight_orders.iter().find(|(k, _)| *k == key) {
                        Some((_, first)) => assert_eq!(first, &fo, "flightOrder fixed during flight {key}"),
                        None => flight_orders.push((key, fo)),
                    }
                    last_state = Some(m);
                }
                Some("event") => events.push(m),
                Some("stale") => panic!("no stale while a lifter is on the platform, at {t}"),
                _ => {}
            }
        }
        let Some(meet) = app.meet.clone() else { continue };
        let Some(real_id) = meet.current_id.clone() else { continue };
        if !clock_before && meet.clock.is_some() {
            clock_since = true;
        }
        let last = app.feed.last.as_ref().map(|l| (l.id.clone(), l.lift, l.attempt));
        if last.is_some() && last != seen_last {
            seen_last = last.clone();
            decided = last.map(|(id, _, _)| (id, t));
            clock_since = meet.clock.is_some() && meet.lights.is_none();
        }
        let Some(state) = &last_state else { continue };
        let shown = state["currentId"].as_str().unwrap_or_default().to_string();
        let real = overlay_state::real(app).expect("a lifter");
        if shown != real_id {
            // The decision hold: the decided lifter with the lights, for 6 s, before the next clock.
            let (who, at) = decided.clone().unwrap_or_else(|| panic!("{shown} shown instead of {real_id} at {t} with no decision"));
            assert_eq!(shown, who, "at {t}");
            assert!(state["lights"].is_array(), "lights while held at {t}");
            assert!((t - at) as f64 <= HOLD_S, "held {} s at {t}", t - at);
            assert!(!clock_since, "held after the next clock started, at {t}");
            // The lifter called: second in the held flight, or first in `next` from the next flight.
            let second = ids(&state["lifters"]).get(1) == Some(&real_id);
            assert!(second || ids(&state["next"]).first() == Some(&real_id), "the lifter called at {t}: {}", state["next"]);
            // The Now dock already shows who is called.
            let name = meet.current().map(|l| l.name.clone());
            assert_eq!(text_of(&rt, "lifter-name"), name, "Now dock at {t}");
            held_steps += 1;
            continue;
        }
        // `lifters`: the lifter on the platform, LiftingCast's order of those to come, the rest.
        let list = ids(&state["lifters"]);
        let upcoming: Vec<String> = meet.upcoming().map(|l| l.id.clone()).collect();
        assert_eq!(list[1..=upcoming.len()], upcoming[..], "lifting order at {t}");
        // `next`: the app's order, as the Now dock shows it.
        let want: Vec<String> = real.next().iter().map(|(l, _, _)| l.id.clone()).collect();
        assert_eq!(ids(&state["next"]), want, "next at {t}");
        if upcoming.is_empty() {
            assert!(!want.is_empty(), "the next round's lifters at the end of a flight, at {t}");
            end_next += 1;
        }
        // `standings`: the whole class, ranked 1..n, the lifter on the platform marked.
        let st = &state["standings"];
        let rows = st["rows"].as_array().expect("standings rows");
        let places: Vec<u64> = rows.iter().filter_map(|r| r["place"].as_u64()).collect();
        assert_eq!(places, (1..=rows.len() as u64).collect::<Vec<_>>());
        let current: Vec<&str> = rows.iter().filter(|r| r["current"] == true).filter_map(|r| r["id"].as_str()).collect();
        assert_eq!(current, [real_id.as_str()], "at {t}");
        if st["division"] == CLASS_67 {
            assert_eq!(rows.len(), 21, "{CLASS_67} over the whole meet");
            class_67 += 1;
        }
        // `ifSuccessful`: sd_core's place, whenever the roster has caught up with the meet.
        let roster = app.feed.roster.as_ref().expect("a roster");
        let l = meet.current().expect("current");
        if roster.first_entry(&real_id).is_some_and(|e| e.attempts == l.attempts) {
            let want = sd_core::standings::roster::place_if_successful(roster, &real_id, meet.lift, meet.attempt);
            assert_eq!(state["ifSuccessful"]["place"].as_u64(), want.map(u64::from), "at {t}");
            checked_place += 1;
        }
        pace_seen |= text_of(&rt, "pace-line").is_some_and(|p| p.starts_with("About ") && p.contains(" s per attempt. This flight ends around "));
        place_line |= any_text(&rt, |s| s.ends_with(" in class") && s.contains(" of ")).is_some();
    }
    assert!(held_steps >= 2, "the hold was seen while the next lifter was already called ({held_steps})");
    assert!(end_next >= 1, "the end of flight B was seen");
    assert!(class_67 >= 1, "a {CLASS_67} lifter was on the platform");
    assert!(checked_place >= 10, "{checked_place}");
    assert!(pace_seen, "the pace line showed");
    assert!(place_line, "the Now dock's place line says the class size");
    assert!(flight_orders.len() >= 2, "flights B and C: {:?}", flight_orders.iter().map(|f| &f.0).collect::<Vec<_>>());
    // `event`: once at the start, and when the flight changed.
    let flights: Vec<&str> = events.iter().filter_map(|e| e["flight"].as_str()).collect();
    assert!(flights.first() == Some(&"B") && flights.contains(&"C"), "{events:?}");
    let first = &events[0];
    assert_eq!(first["lift"], "squat");
    assert_eq!(first["nextLift"], "squat", "squats still to come in the session");
    assert!(first["flights"].as_array().is_some_and(|f| f.len() >= 2 && f.contains(&Value::from("C"))), "{first}");
    assert!(first["meet"].as_str().is_some_and(|m| !m.is_empty()));
    assert!(first["session"].is_u64(), "{first}");
}

/// The decided lifter stays on the overlay until the next clock when that comes before 6 s, and
/// the Now dock never holds.
#[test]
fn the_hold_ends_at_six_seconds_or_at_the_next_clock() {
    let mut app = App::fixture();
    capture(&mut app);
    let mut rt = runtime(app);
    let mut m = MeetState::sample();
    m.clock = None;
    let decide = |m: &mut MeetState| {
        m.lights = Some([Verdict::Good, Verdict::Good, Verdict::Bad]);
    };
    let call = |m: &mut MeetState, id: &str| {
        m.current_id = Some(id.into());
        m.lights = None;
        m.attempt = 2;
        m.lifters.retain(|l| l.id != "l1");
    };
    decide(&mut m);
    with(&mut rt, |a| crate::dispatch::meet_changed(a, m.clone(), 10.0));
    call(&mut m, "l2");
    with(&mut rt, |a| crate::dispatch::meet_changed(a, m.clone(), 12.0));
    let states: Vec<Value> = taken(&rt.state).into_iter().filter(|v| v["type"] == "state").collect();
    let held = states.last().expect("a state");
    assert_eq!(held["currentId"], "l1", "held");
    assert_eq!(held["lights"], serde_json::json!(["good", "good", "bad"]));
    assert_eq!(held["last"]["id"], "l1");
    assert_eq!(held["last"]["result"], "good");
    assert_eq!(ids(&held["lifters"])[..2], ["l1".to_string(), "l2".to_string()]);
    assert_eq!(ids(&held["next"]).first().map(String::as_str), Some("l2"), "on deck: the lifter called");
    rt.frame(0.0);
    assert_eq!(text_of(&rt, "lifter-name").as_deref(), Some("Daniel Okafor"), "the Now dock is not held");
    // The next clock ends it at once.
    m.clock = Some(60);
    with(&mut rt, |a| crate::dispatch::meet_changed(a, m.clone(), 13.0));
    let s = taken(&rt.state).into_iter().rev().find(|v| v["type"] == "state").expect("a state");
    assert_eq!(s["currentId"], "l2");
    assert!(s["lights"].is_null());
    // Without a clock: 6 s, then the poll sends the lifter called.
    let mut m = MeetState::sample();
    m.clock = None;
    with(&mut rt, |a| crate::dispatch::meet_changed(a, m.clone(), 19.0));
    decide(&mut m);
    with(&mut rt, |a| crate::dispatch::meet_changed(a, m.clone(), 20.0));
    call(&mut m, "l2");
    with(&mut rt, |a| crate::dispatch::meet_changed(a, m.clone(), 21.0));
    assert!(!overlay_state::tick(&mut rt.state, 25.9));
    assert!(overlay_state::tick(&mut rt.state, 26.0));
    let s = taken(&rt.state).into_iter().rev().find(|v| v["type"] == "state").expect("a state");
    assert_eq!(s["currentId"], "l2");
    assert_eq!(s["last"]["id"], "l1", "last stays the decided lifter");
}

/// While the replay is on air `last` stays the replayed lifter, even when another decision comes.
#[test]
fn last_stays_the_replayed_lifter_while_the_replay_is_on_air() {
    let mut app = App::fixture();
    capture(&mut app);
    let mut m = MeetState::sample();
    m.clock = None;
    m.lights = Some([Verdict::Good; 3]);
    crate::dispatch::meet_changed(&mut app, m.clone(), 0.0);
    crate::dispatch::dispatch(&mut app, Event::Command(Command::Replay), 0.0);
    if let Some(answer) = app.out.obs.answer(0.0, 10.0) {
        crate::dispatch::dispatch(&mut app, answer, 0.0);
    }
    assert!(app.engine.desk.replay && app.engine.desk.scene == Scene::Replay);
    // The next lifter lifts while the replay plays.
    m.current_id = Some("l2".into());
    m.lights = None;
    crate::dispatch::meet_changed(&mut app, m.clone(), 1.0);
    m.lights = Some([Verdict::Bad; 3]);
    crate::dispatch::meet_changed(&mut app, m.clone(), 2.0);
    assert_eq!(app.feed.last.as_ref().map(|l| l.id.as_str()), Some("l2"));
    let s = taken(&app).into_iter().rev().find(|v| v["type"] == "state").expect("a state");
    assert_eq!(s["last"]["id"], "l1", "the replayed lifter");
    crate::dispatch::dispatch(&mut app, Event::ReplayEnded, 3.0);
    crate::overlay_state::send(&mut app, 3.0);
    let s = taken(&app).into_iter().rev().find(|v| v["type"] == "state").expect("a state");
    assert_eq!(s["last"]["id"], "l2");
    assert_eq!(s["last"]["result"], "bad");
}

#[test]
fn stale_is_sent_once_instead_of_a_state_with_no_lifter() {
    let mut app = App::fixture();
    capture(&mut app);
    crate::dispatch::meet_changed(&mut app, MeetState::sample(), 0.0);
    assert!(taken(&app).iter().any(|v| v["type"] == "state"));
    let mut none = MeetState::sample();
    none.current_id = None;
    for t in 1..4 {
        crate::dispatch::meet_changed(&mut app, none.clone(), f64::from(t));
    }
    let sent = taken(&app);
    assert_eq!(sent.iter().filter(|v| v["type"] == "stale").count(), 1, "{sent:?}");
    assert!(!sent.iter().any(|v| v["type"] == "state"), "{sent:?}");
    // An unknown currentId is no lifter either.
    none.current_id = Some("nobody".into());
    crate::dispatch::meet_changed(&mut app, none, 5.0);
    assert!(!taken(&app).iter().any(|v| v["type"] == "state"));
    // A lifter again: state; then data lost: stale.
    crate::dispatch::meet_changed(&mut app, MeetState::sample(), 6.0);
    assert!(taken(&app).iter().any(|v| v["type"] == "state" && v["currentId"] == "l1"));
    crate::dispatch::dispatch(&mut app, Event::DataLost, 7.0);
    let sent = taken(&app);
    assert_eq!(sent.iter().filter(|v| v["type"] == "stale").count(), 1, "{sent:?}");
    crate::dispatch::meet_changed(&mut app, MeetState::sample(), 8.0);
    assert!(!taken(&app).iter().any(|v| v["type"] == "state"), "not while data is late");
    crate::dispatch::dispatch(&mut app, Event::DataBack, 9.0);
    assert!(taken(&app).iter().any(|v| v["type"] == "state"));
    // No meet any more.
    crate::dispatch::clear_meet(&mut app);
    assert_eq!(taken(&app).iter().filter(|v| v["type"] == "stale").count(), 1);
}

fn entrant(id: &str, flight: &str, squat: [Option<Verdict>; 3]) -> Entrant {
    let mut attempts = Attempts::default();
    for (i, r) in squat.into_iter().enumerate() {
        attempts.squat[i] = Attempt { weight: Some(100.0 + 5.0 * i as f32), result: r, calls: None };
    }
    attempts.bench[0].weight = Some(80.0);
    Entrant {
        lifter_id: id.into(),
        name: format!("Lifter {id}"),
        division_id: "d".into(),
        division: "Open".into(),
        weight_class: "75".into(),
        class_label: "Open 75 kg".into(),
        session: Some(1),
        flight: flight.into(),
        platform_id: "p1".into(),
        lot: 1,
        attempts,
        ..Entrant::default()
    }
}

fn meet_of(roster: &Roster, current: &str, lift: Lift, attempt: u8) -> MeetState {
    let lifters: Vec<Lifter> = roster
        .entrants
        .iter()
        .filter(|e| e.lifter_id == current)
        .map(|e| Lifter { id: e.lifter_id.clone(), name: e.name.clone(), team: String::new(), class_label: e.class_label.clone(), lot: e.lot, flight: e.flight.clone(), attempts: e.attempts })
        .collect();
    MeetState { lift, attempt, flight: "A".into(), division: "Open 75 kg".into(), current_id: Some(current.into()), clock: None, lights: None, calls: None, lifters }
}

/// `event` after an overlay connects (the server does not replay it), and when the lift changes,
/// with `nextLift`: the lift the platform lifts next.
#[test]
fn event_goes_out_on_connect_and_on_a_lift_change() {
    let server = sd_server::start(sd_server::Config { root: std::path::PathBuf::new(), port: 0 }).expect("server on a free port");
    let port = server.addr().port();
    let mut app = App::start();
    app.out.server = Some(std::sync::Arc::new(server));
    let g = Some(Verdict::Good);
    let mut roster = Roster { entrants: vec![entrant("a", "A", [g, g, None]), entrant("b", "A", [g, g, g])], units: "KG".into(), federation: String::new() };
    handle_update(&mut app, Update::Roster(roster.clone()), 0.0);
    handle_update(&mut app, Update::Meet(meet_of(&roster, "a", Lift::Squat, 3)), 0.0);
    let mut rt = runtime(app);
    rt.frame(0.1);
    let mut client = overlay_connect(port);
    rt.frame(0.1);
    let msgs = overlay_read(&mut client);
    let ev = msgs.iter().find(|m| m["type"] == "event").unwrap_or_else(|| panic!("event after connecting: {msgs:?}"));
    assert_eq!((ev["lift"].as_str(), ev["nextLift"].as_str(), ev["session"].as_u64()), (Some("squat"), Some("squat"), Some(1)));
    assert!(msgs.iter().any(|m| m["type"] == "replay"), "replay after connecting: {msgs:?}");
    assert!(msgs.iter().any(|m| m["type"] == "state"), "the server replays state");
    // The last squat is decided: bench is next.
    roster.entrants[0].attempts.squat[2].result = g;
    rt.update(|a, tx| {
        handle_update(a, Update::Roster(roster.clone()), tx.clock());
        let mut m = meet_of(&roster, "a", Lift::Squat, 3);
        m.lights = Some([Verdict::Good; 3]);
        handle_update(a, Update::Meet(m), tx.clock());
    });
    let msgs = overlay_read(&mut client);
    let ev = msgs.iter().rev().find(|m| m["type"] == "event").unwrap_or_else(|| panic!("{msgs:?}"));
    assert_eq!((ev["lift"].as_str(), ev["nextLift"].as_str()), (Some("squat"), Some("bench")));
    // The first bench is called: Coming up says bench.
    rt.update(|a, tx| handle_update(a, Update::Meet(meet_of(&roster, "b", Lift::Bench, 1)), tx.clock()));
    let msgs = overlay_read(&mut client);
    let ev = msgs.iter().rev().find(|m| m["type"] == "event").unwrap_or_else(|| panic!("{msgs:?}"));
    assert_eq!((ev["lift"].as_str(), ev["nextLift"].as_str()), (Some("bench"), Some("bench")));
    // Nothing changed: no new event.
    rt.update(|a, tx| handle_update(a, Update::Flags(sd_liftingcast::AttemptFlags::default()), tx.clock()));
    assert!(!overlay_read(&mut client).iter().any(|m| m["type"] == "event"));
    // The periodic resend carries event and replay too.
    for _ in 0..7 {
        rt.frame(1.0);
    }
    let msgs = overlay_read(&mut client);
    for ty in ["state", "event", "replay"] {
        assert!(msgs.iter().any(|m| m["type"] == ty), "{ty} resent: {msgs:?}");
    }
}

/// No `state` reaches a real overlay with a null currentId while the fixture plays.
#[test]
fn the_real_server_never_carries_a_state_without_a_lifter() {
    let server = sd_server::start(sd_server::Config { root: std::path::PathBuf::new(), port: 0 }).expect("server on a free port");
    let port = server.addr().port();
    let mut rt = recorded();
    rt.state.out.captured = None;
    rt.state.out.server = Some(std::sync::Arc::new(server));
    let mut client = overlay_connect(port);
    let mut msgs = Vec::new();
    for t in 1..=120u64 {
        step(&mut rt, t);
        if t % 20 == 0 {
            msgs.extend(overlay_read(&mut client));
        }
    }
    msgs.extend(overlay_read(&mut client));
    let states: Vec<&Value> = msgs.iter().filter(|m| m["type"] == "state").collect();
    assert!(states.len() > 10, "{}", states.len());
    for s in states {
        let id = s["currentId"].as_str().expect("currentId");
        assert_eq!(ids(&s["lifters"]).first().map(String::as_str), Some(id));
    }
    assert!(msgs.iter().any(|m| m["type"] == "event"));
}

/// A LiftingCast break timer of 600 s with Auto on: Coming up with that countdown, following it,
/// back to Live when the next lifter is called.
#[test]
fn a_liftingcast_break_timer_puts_coming_up_on_air_with_its_countdown() {
    let mut app = App::fixture();
    capture(&mut app);
    handle_update(&mut app, Update::Meet(MeetState::sample()), 0.0);
    assert!(app.engine.desk.auto && app.engine.rules.break_timer);
    handle_update(&mut app, Update::BreakTimer(Some(600)), 1.0);
    assert_eq!(app.engine.desk.scene, Scene::ComingUp);
    assert_eq!(app.engine.desk.timer_left, Some(600));
    let sent = taken(&app);
    assert!(sent.iter().any(|m| *m == serde_json::json!({"type":"scene","id":"coming-up"})), "{sent:?}");
    assert!(sent.iter().any(|m| *m == serde_json::json!({"type":"countdown","seconds":600})), "{sent:?}");
    handle_update(&mut app, Update::BreakTimer(Some(540)), 61.0);
    assert_eq!(app.engine.desk.timer_left, Some(540), "it follows LiftingCast's timer");
    let mut next = MeetState::sample();
    next.current_id = Some("l2".into());
    handle_update(&mut app, Update::Meet(next), 70.0);
    assert_eq!(app.engine.desk.scene, Scene::Live, "back when the next lifter is called");
    // Off: nothing on air changes.
    let mut app = App::fixture();
    app.engine.rules.break_timer = false;
    handle_update(&mut app, Update::Meet(MeetState::sample()), 0.0);
    handle_update(&mut app, Update::BreakTimer(Some(600)), 1.0);
    assert_eq!(app.engine.desk.scene, Scene::Live);
}

#[test]
fn the_automation_tab_has_the_break_timer_rule() {
    let mut rt = on_tab(crate::tests::start(), Tab::Automation);
    assert!(rt.find("rule-row-break-timer").is_some());
    assert!(rt.elements().iter().any(|e| e.text.as_deref() == Some("LiftingCast starts a break timer")));
    assert!(rt.elements().iter().any(|e| e.text.as_deref() == Some("Shows Coming up with the same countdown, over Live or Automation's own scenes. Stays until the next lifter is called.")));
    assert_eq!(element_label(&rt, "rule-break-timer").as_deref(), Some("LiftingCast starts a break timer"));
    press(&mut rt, "rule-break-timer-off");
    assert!(!rt.state.engine.rules.break_timer);
    press(&mut rt, "rule-break-timer-on");
    assert!(rt.state.engine.rules.break_timer);
}

/// The Now dock's flight list and place line on the sample meet (no roster: one is made from it).
#[test]
fn the_now_dock_lists_the_flight_and_the_class_place() {
    let rt = crate::tests::desk();
    assert_eq!(text_of(&rt, "flight-title").as_deref(), Some("Flight A, 4 to go"));
    assert!(rt.find("flight-row-3").is_some() && rt.find("flight-row-4").is_none());
    assert_eq!(element_label(&rt, "flight-row-0").as_deref(), Some("1. Mateo Villarreal, 205 kg, on the platform"));
    assert_eq!(rt.state.if_successful.as_deref(), Some("2nd of 4 in class"));
    assert!(rt.find("pace-line").is_none(), "no pace before 5 decisions");
}
