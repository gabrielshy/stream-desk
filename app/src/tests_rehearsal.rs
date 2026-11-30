//! "Rehearse with this meet's roster" (`rehearsal.rs`) on the invented meet: a whole flight with
//! replays and leaderboards through the app's real poll, openers from saved bests, the trust
//! rules applied, and the live reader's data set aside and given back untouched.

use std::cell::RefCell;

use sd_liftingcast::Update;
use sd_model::{Lift, Scene};
use serde_json::Value;

use crate::lc::handle_update;
use crate::scenes_lifters::{connected, roster};
use crate::state::App;
use crate::tests::runtime;

fn rehearsal_app() -> App {
    let mut app = App::start();
    app.out.captured = Some(RefCell::new(Vec::new()));
    connected(&mut app, true);
    app
}

fn taken(app: &App) -> Vec<Value> {
    crate::tests_history::taken(app)
}

#[test]
fn openers_come_from_saved_bests_else_from_the_class() {
    let app = rehearsal_app();
    let r = roster();
    let plans = crate::rehearsal::plans(&app, &r);
    // Verified, best squat on record 140: 90% is 126, rounded to 125; then +5% and +3%.
    assert_eq!(plans["l01"].squat, Some([125.0, 132.5, 137.5]));
    // A confident suggestion counts as saved: best squat 215, 90% is 193.5.
    assert_eq!(plans["l02"].squat.map(|p| p[0]), Some(192.5));
    // Not found: from the class (93 kg men, squat 2.0 x 93, 90% of it).
    assert_eq!(plans["l04"].squat.map(|p| p[0]), Some(167.5));
    // Rejected: the class, never the rejected record (105 x 2.0 x 0.9 = 189).
    assert_eq!(plans["l06"].squat.map(|p| p[0]), Some(190.0));
    // A check is not a saved profile either: 72 kg women, 1.5 x 72 x 0.9 = 97.2.
    assert_eq!(plans["l03"].squat.map(|p| p[0]), Some(97.5));
    for p in plans.values() {
        for lift in Lift::ALL {
            let w = p.of(lift).unwrap();
            assert!(w[0] < w[1] && w[1] < w[2], "{w:?}");
            assert!(w.iter().all(|x| (x / 2.5).fract() == 0.0), "{w:?}");
        }
    }
}

#[test]
fn a_whole_flight_runs_with_replays_and_leaderboards_and_the_real_data_stays_aside() {
    let mut app = rehearsal_app();
    app.engine.desk.auto = true;
    let real = app.feed.roster.clone().expect("the live roster");
    let real_meet = app.meet.clone().expect("the live meet");
    let mut rt = runtime(app);
    assert!(crate::rehearsal::available(&rt.state));
    rt.update(|a, tx| crate::rehearsal::start(a, tx.clock()));
    assert!(crate::rehearsal::running(&rt.state));
    assert!(crate::tests::log_has(&rt.state, "Rehearsal on"));
    // The simulated session starts from nothing entered but the openers.
    let sim = rt.state.feed.roster.clone().unwrap();
    assert_eq!(sim.first_entry("l01").unwrap().attempts.squat[0].weight, Some(125.0));
    assert!(sim.entrants.iter().all(|e| e.attempts.squat[0].result.is_none()));
    // LiftingCast keeps sending: kept aside, unused.
    let mut later = real.clone();
    later.entrants[0].attempts.squat[0].result = Some(sd_model::Verdict::Bad);
    rt.update(|a, _| handle_update(a, Update::Roster(later.clone()), 0.0));
    assert_ne!(rt.state.feed.roster.as_ref(), Some(&later), "the rehearsal's roster stays");

    let mut scenes: Vec<String> = Vec::new();
    let mut states = 0;
    let mut decided_a = false;
    for _ in 0..4000 {
        rt.frame(1.0);
        for m in taken(&rt.state) {
            match m["type"].as_str() {
                Some("scene") => scenes.push(m["id"].as_str().unwrap_or_default().to_string()),
                Some("state") => states += 1,
                _ => {}
            }
        }
        let r = rt.state.feed.roster.as_ref().unwrap();
        decided_a = r.entrants.iter().filter(|e| e.flight == "A").all(|e| e.attempts.squat.iter().all(|a| a.result.is_some()));
        if decided_a && rt.state.engine.desk.scene == Scene::Live {
            break;
        }
    }
    assert!(decided_a, "flight A's three squat rounds were all decided");
    assert!(scenes.iter().any(|s| s == "replay"), "replays went on air: {scenes:?}");
    assert!(scenes.iter().any(|s| s == "live-board"), "leaderboards went on air: {scenes:?}");
    assert!(states > 20);
    // Flight B is called next on the platform.
    for _ in 0..30 {
        if rt.state.meet.as_ref().is_some_and(|m| m.flight == "B") {
            break;
        }
        rt.frame(1.0);
    }
    assert_eq!(rt.state.meet.as_ref().map(|m| (m.flight.as_str(), m.lift)), Some(("B", Lift::Squat)));

    // Nothing reached Attempt, no file was involved, the reader's data is what it sent.
    assert_eq!(rt.state.lifters.starter.created(), 0);
    assert!(rt.state.lifters.dir.is_none());
    let aside = rt.state.demo.as_ref().and_then(|d| d.rehearsal.as_ref()).map(|r| r.real_roster.clone());
    assert_eq!(aside.as_ref(), Some(&later));
    assert_eq!(rt.state.lc.phase, crate::lc::Phase::Live, "the session keeps running");

    // Stop: the live meet and its latest roster come back.
    rt.update(|a, tx| crate::rehearsal::stop(a, tx.clock()));
    assert!(!crate::rehearsal::running(&rt.state));
    assert_eq!(rt.state.feed.roster.as_ref(), Some(&later));
    assert_eq!(rt.state.meet.as_ref().map(|m| m.current_id.clone()), Some(real_meet.current_id.clone()));
}

#[test]
fn the_history_rules_apply_during_the_rehearsal() {
    let mut app = rehearsal_app();
    crate::rehearsal::start(&mut app, 0.0);
    taken(&app);
    // Run until a verified, a reviewed and a suggested lifter have each been on the platform.
    let mut seen: std::collections::BTreeMap<String, (bool, bool)> = std::collections::BTreeMap::new();
    let mut rt = runtime(app);
    for _ in 0..1500 {
        rt.frame(1.0);
        for m in taken(&rt.state).into_iter().filter(|m| m["type"] == "state") {
            let id = m["currentId"].as_str().unwrap_or_default().to_string();
            let e = seen.entry(id).or_default();
            e.0 |= m.get("profile").is_some();
            e.1 |= m.get("pr").is_some();
        }
        if ["l01", "l02", "l05"].iter().all(|id| seen.contains_key(*id)) {
            break;
        }
    }
    assert_eq!(seen.get("l01"), Some(&(true, true)), "always show (an earlier verified mark): profile and pr");
    assert_eq!(seen.get("l05"), Some(&(true, true)), "always show (an earlier reviewed mark): profile and pr");
    assert_eq!(seen.get("l02"), Some(&(false, false)), "medium under High confidence: nothing");
}

#[test]
fn rehearsal_needs_a_connected_meet_with_flights() {
    let mut app = App::start();
    assert!(!crate::rehearsal::available(&app));
    crate::rehearsal::start(&mut app, 0.0);
    assert!(!crate::rehearsal::running(&app));
    // A roster with no flights: nothing to rehearse.
    let mut app = rehearsal_app();
    let mut r = roster();
    for e in &mut r.entrants {
        e.flight.clear();
    }
    handle_update(&mut app, Update::Roster(r), 0.0);
    assert!(!crate::rehearsal::available(&app));
}

fn stream_live(app: &mut App) {
    crate::obs::begin(app, crate::obs::Sink::recorder(), "127.0.0.1:4455".into());
    crate::obs::handle_update(app, sd_obs::Update::Status(sd_obs::Status::Connected { obs_version: "31.0.2".into() }), 0.0);
    crate::obs::handle_update(app, sd_obs::Update::Stream { live: true, secs: Some(10) }, 0.0);
}

#[test]
fn nothing_simulated_starts_while_the_stream_is_live() {
    let mut app = rehearsal_app();
    stream_live(&mut app);
    assert_eq!(crate::rehearsal::refused(&app), Some(crate::rehearsal::REFUSED));
    crate::rehearsal::start(&mut app, 0.0);
    assert!(!crate::rehearsal::running(&app), "rehearsal refused");
    assert!(crate::tests::log_has(&app, &format!("Rehearsal not started. {}", crate::rehearsal::REFUSED)));
    crate::dispatch::start_demo(&mut app, 0.0);
    assert!(app.demo.is_none(), "demo refused");
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../crates/sd-liftingcast/tests/fixtures/tx-collegiate-state-2026-11-21-15min.jsonl");
    app.lc.rec.path = Some(path.into());
    crate::lc_play::play(&mut app);
    assert!(!app.lc.rec.opening() && !app.lc.rec.playing(), "recording refused");
    assert_eq!(app.lc.rec.error.as_deref(), Some(crate::rehearsal::REFUSED));
    let player = sd_liftingcast::playback::open(path, None, 1e-9).expect("fixture");
    crate::lc_play::begin(&mut app, player, 0.0);
    assert!(!app.lc.rec.playing(), "a recording that opened while the stream went live is refused too");
    // The reason is on the controls.
    app.tab = crate::state::Tab::Setup;
    let mut rt = runtime(app);
    rt.frame(0.1);
    assert!(crate::tests::element_label(&rt, "rehearse-refused").is_some_and(|l| l == crate::rehearsal::REFUSED));
    assert!(crate::tests::element_label(&rt, "demo-refused").is_some());
    // Off air again: allowed.
    crate::obs::handle_update(&mut rt.state, sd_obs::Update::Stream { live: false, secs: None }, 1.0);
    assert_eq!(crate::rehearsal::refused(&rt.state), None);
}

#[test]
fn going_live_during_a_rehearsal_shows_the_red_banner_and_a_red_ready_line() {
    let mut app = rehearsal_app();
    crate::obs::begin(&mut app, crate::obs::Sink::recorder(), "127.0.0.1:4455".into());
    crate::obs::handle_update(&mut app, sd_obs::Update::Status(sd_obs::Status::Connected { obs_version: "31.0.2".into() }), 0.0);
    crate::rehearsal::start(&mut app, 0.0);
    assert!(crate::rehearsal::running(&app));
    assert!(!crate::rehearsal::on_air(&app));
    for s in 0..3 {
        crate::obs::handle_update(&mut app, sd_obs::Update::Stream { live: true, secs: Some(s) }, 0.0);
    }
    assert!(crate::rehearsal::on_air(&app));
    let lines = app.engine.desk.log.iter().filter(|l| l.text == crate::rehearsal::ON_AIR).count();
    assert_eq!(lines, 1, "logged once");
    let red = crate::ready::red_lines(&app);
    assert_eq!(red.first().map(String::as_str), Some(crate::rehearsal::ON_AIR));
    // On every tab.
    let mut rt = runtime(app);
    for tab in [crate::state::Tab::Live, crate::state::Tab::Lifters, crate::state::Tab::Setup] {
        rt.update(|a, _| a.tab = tab);
        rt.frame(0.1);
        assert_eq!(crate::tests::element_label(&rt, "on-air-banner").as_deref(), Some(crate::rehearsal::ON_AIR), "{tab:?}");
    }
    crate::tests::press(&mut rt, "on-air-stop");
    assert!(!crate::rehearsal::running(&rt.state) && !crate::rehearsal::on_air(&rt.state));
    rt.frame(1.0);
    assert!(!rt.elements().into_iter().any(|e| !e.exiting && e.key.as_deref() == Some("on-air-banner")));
    assert!(!crate::ready::red_lines(&rt.state).iter().any(|l| l == crate::rehearsal::ON_AIR));
}
