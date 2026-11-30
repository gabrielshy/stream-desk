//! The app starts with no meet: nothing invented is shown or sent, the desk still works, and the
//! demo meet runs only while Meet setup's "Run a demo meet" is On.

use rune::{Key, Runtime};
use sd_core::Sim;
use sd_liftingcast::{Status, Update};
use sd_model::{MeetState, Panic, Scene};

use crate::lc::handle_update;
use crate::state::{App, Tab};
use crate::tests::{element_label, key, log_has, on_tab, press, runtime, start, with};

/// Every name, team and invented line the demo or sample meet could put on screen.
fn invented(rt: &Runtime<App>) -> Vec<String> {
    let mut words: Vec<String> = ["If successful", "On deck", "In the hole", "-:--", "Platform 1", "attempt 1 of 3"].iter().map(|s| (*s).to_string()).collect();
    for l in Sim::new().meet.lifters.iter().chain(&MeetState::sample().lifters) {
        words.push(l.name.clone());
        words.push(l.team.clone());
    }
    let mut found = Vec::new();
    for e in rt.elements().into_iter().filter(|e| !e.exiting) {
        for t in [e.text.unwrap_or_default(), e.label.unwrap_or_default()] {
            if let Some(w) = words.iter().find(|w| !w.is_empty() && t.contains(w.as_str())) {
                found.push(format!("{:?}: {w} in {t:?}", e.key));
            }
        }
    }
    found
}

#[test]
fn at_start_there_is_no_meet_and_nothing_invented_is_shown() {
    let rt = start();
    let app = &rt.state;
    assert!(app.meet.is_none() && app.demo.is_none(), "no meet, the demo off");
    assert!(app.if_successful.is_none());
    assert!(app.engine.desk.log.is_empty(), "no invented call in the log: {:?}", app.engine.desk.log);
    assert!(invented(&rt).is_empty(), "{:?}", invented(&rt));
    assert_eq!(element_label(&rt, "light-liftingcast").as_deref(), Some("LiftingCast: Not connected"));
    assert!(rt.find("now-empty").is_some() && rt.find("lifter-name").is_none() && rt.find("platform-clock").is_none());
    assert!(rt.elements().iter().any(|e| e.text.as_deref() == Some("No meet connected.")));
    assert_eq!(app.meet_title(), app.meet_name, "the meet name without a platform");
    // The Now dock's action opens Meet setup.
    let mut rt = rt;
    press(&mut rt, "now-go-setup");
    assert_eq!(rt.state.tab, Tab::Setup);
    assert_eq!(element_label(&rt, "demo-meet").as_deref(), Some("Run a demo meet"));
    assert!(rt.find("demo-meet-off").is_some() && rt.state.demo.is_none(), "Off at start");
}

#[test]
fn with_no_meet_the_overlay_gets_no_state_message() {
    let server = sd_server::start(sd_server::Config { root: std::path::PathBuf::new(), port: 0 }).expect("server on a free port");
    let port = server.addr().port();
    let mut app = App::start();
    app.out.server = Some(std::sync::Arc::new(server));
    crate::overlay::send_all(&mut app, 0.0);
    let mut rt = runtime(app);
    for _ in 0..12 {
        rt.frame(1.0);
    }
    let msgs = crate::tests_timer::overlay_read(&mut crate::tests_timer::overlay_connect(port));
    assert!(msgs.iter().any(|m| m["type"] == "scene"), "the overlay is served: {msgs:?}");
    assert!(!msgs.iter().any(|m| m["type"] == "state"), "no lifter state: {msgs:?}");
    // The demo meet does send it.
    with(&mut rt, |a| crate::dispatch::start_demo(a, 0.0));
    let msgs = crate::tests_timer::overlay_read(&mut crate::tests_timer::overlay_connect(port));
    assert!(msgs.iter().any(|m| m["type"] == "state"), "{msgs:?}");
}

#[test]
fn the_demo_switch_starts_the_simulator_and_the_banner_and_off_clears_it() {
    let mut rt = on_tab(start(), Tab::Setup);
    press(&mut rt, "demo-meet-on");
    assert!(rt.state.demo.is_some(), "the simulator runs");
    assert!(rt.state.meet.as_ref().and_then(MeetState::current).is_some(), "its first lifter is called");
    assert_eq!(element_label(&rt, "demo-banner").as_deref(), Some("Demo mode. Simulated meet. OBS not connected. Scene changes are not reaching OBS."));
    let first = rt.state.meet.clone();
    for _ in 0..40 {
        rt.frame(1.0);
    }
    assert_ne!(rt.state.meet, first, "it runs by itself");
    let rt = on_tab(rt, Tab::Live);
    assert_eq!(element_label(&rt, "light-liftingcast").as_deref(), Some("LiftingCast: Simulated"));
    assert!(rt.find("lifter-name").is_some());
    let mut rt = on_tab(rt, Tab::Setup);
    press(&mut rt, "demo-meet-off");
    assert!(rt.state.demo.is_none() && rt.state.meet.is_none() && rt.state.if_successful.is_none(), "the invented lifters are gone");
    assert_eq!(element_label(&rt, "demo-banner").as_deref(), Some("OBS not connected. Scene changes are not reaching OBS."));
    let rt = on_tab(rt, Tab::Live);
    // The activity log keeps what happened; the Now dock shows no lifter any more.
    let shown = |k: &str| rt.elements().iter().any(|e| !e.exiting && e.key.as_deref() == Some(k));
    assert!(shown("now-empty") && !shown("lifter-name") && !shown("platform-clock") && !shown("lights"));
    assert!(log_has(&rt.state, "Demo meet off. No meet connected."));
    assert_eq!(element_label(&rt, "light-liftingcast").as_deref(), Some("LiftingCast: Not connected"));
}

#[test]
fn a_liftingcast_meet_replaces_the_demo_meet() {
    let mut rt = crate::tests::demo();
    with(&mut rt, |a| {
        handle_update(a, Update::Status(Status::Connecting), 0.0);
        handle_update(a, Update::Status(Status::Live), 0.0);
        handle_update(a, Update::Meet(MeetState::sample()), 0.0);
    });
    let app = &rt.state;
    assert!(app.demo.is_none(), "the demo meet stopped");
    assert_eq!(app.meet, Some(MeetState::sample()), "only the real meet");
    assert!(log_has(app, "The demo meet has stopped."));
    assert!(log_has(app, "Mateo Villarreal called."), "{:?}", app.engine.desk.log);
    for _ in 0..30 {
        rt.frame(1.0);
    }
    assert_eq!(rt.state.meet, Some(MeetState::sample()), "nothing simulated changes it later");
    // The demo and a live meet are mutually exclusive: switching the demo on ends the session.
    let mut rt = on_tab(rt, Tab::Setup);
    press(&mut rt, "demo-meet-on");
    assert!(rt.state.demo.is_some());
    assert!(!rt.state.lc.running() && !rt.state.lc.live_meet, "the LiftingCast session ended");
    assert!(log_has(&rt.state, "LiftingCast disconnected."));
}

#[test]
fn controls_a_hotkey_and_a_deck_command_work_with_no_meet() {
    let mut rt = start();
    press(&mut rt, "scene-leaderboard");
    assert_eq!(rt.state.engine.desk.scene, Scene::LiveBoard);
    press(&mut rt, "scene-live");
    key(&mut rt, Key::Text("h".into()));
    assert!(!rt.state.engine.desk.graphics, "H hid the graphics");
    let ack = crate::deck_link::handle_deck(&mut rt.state, 1, r#"{"t":"cmd","id":"k1","cmd":"graphics"}"#, 0, 0.0);
    assert!(ack.contains("true"), "{ack}");
    assert!(rt.state.engine.desk.graphics, "the deck showed them again");
    // A replay through the simulated OBS, and a timer on Break.
    press(&mut rt, "replay");
    rt.frame(1.0 / 60.0);
    assert!(rt.state.engine.desk.replay);
    press(&mut rt, "replay");
    press(&mut rt, "break");
    press(&mut rt, "timer-5");
    assert_eq!(rt.state.engine.desk.timer_left, Some(300));
    for _ in 0..3 {
        rt.frame(1.0);
    }
    assert!(rt.state.engine.desk.timer_left.is_some_and(|t| t < 300), "the timer counts down");
    key(&mut rt, Key::Escape);
    key(&mut rt, Key::Escape);
    assert_eq!(rt.state.engine.desk.panic, Panic::On, "Panic works");
    assert!(rt.state.meet.is_none(), "still no meet");
}
