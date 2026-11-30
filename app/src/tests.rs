//! Runtime tests in the style of Rune's `examples/hello`: real presses on real elements, with
//! time driven by Rune's virtual clock (`Runtime::frame(dt)`), never by sleeping.

use rune::{Env, Key, KeyEvent, Mods, Runtime};
use sd_core::{Event, MeetEvent, Timer};
use sd_model::{ObsScene, Panic, Scene};

use crate::effects::SimReplay;
use crate::state::App;

pub(crate) fn runtime(app: App) -> Runtime<App> {
    let mut rt = Runtime::new(app, crate::ui::view, (1440.0, 900.0), Env { system_dark: true, scale: 1.0 });
    rt.on_key = Some(crate::keys::on_key);
    rt.poll = Some(crate::dispatch::poll);
    rt.frame(0.0);
    rt
}

/// The sample meet, Auto on, no simulator.
pub(crate) fn desk() -> Runtime<App> {
    runtime(App::fixture())
}

/// The app as it starts: no meet, no OBS session, the demo off.
pub(crate) fn start() -> Runtime<App> {
    runtime(App::start())
}

/// The demo meet switched on (as Meet setup's "Run a demo meet" does); it runs on Rune's clock.
pub(crate) fn demo() -> Runtime<App> {
    let mut rt = start();
    rt.update(|s, tx| crate::dispatch::start_demo(s, tx.clock()));
    rt.frame(0.0);
    rt
}

/// The meet shown; panics if there is none.
pub(crate) fn meet(app: &App) -> &sd_model::MeetState {
    app.meet.as_ref().expect("a meet")
}

pub(crate) fn press(rt: &mut Runtime<App>, key: &str) {
    let (x, y) = rt.find(key).unwrap_or_else(|| panic!("no element keyed {key}"));
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    for _ in 0..3 {
        rt.frame(1.0 / 60.0);
    }
}

pub(crate) fn key(rt: &mut Runtime<App>, k: Key) {
    rt.key(KeyEvent { key: k, mods: Mods::default() });
    rt.frame(1.0 / 60.0);
}

/// Runs frames of `dt` until `done` holds, at most `max_s` virtual seconds. True if it held.
fn run_until(rt: &mut Runtime<App>, dt: f64, max_s: f64, done: impl Fn(&App) -> bool) -> bool {
    let mut t = 0.0;
    while t < max_s {
        if done(&rt.state) {
            return true;
        }
        rt.frame(dt);
        t += dt;
    }
    done(&rt.state)
}

pub(crate) fn log_has(app: &App, text: &str) -> bool {
    app.engine.desk.log.iter().any(|l| l.text.contains(text))
}

#[test]
fn pressing_panic_puts_the_slate_up_and_turns_auto_off() {
    let mut rt = desk();
    assert!(rt.state.engine.desk.auto, "the fixture starts with Auto on");
    press(&mut rt, "panic");
    let d = &rt.state.engine.desk;
    assert_eq!(d.panic, Panic::On);
    assert!(!d.auto);
    assert!(!d.graphics);
    assert_eq!(d.log[0].text, "Panic. Back shortly slate on air. Auto off.");
    assert_eq!(rt.state.out.obs.scene, ObsScene::Safe, "the simulated OBS shows SD Safe");
    assert!(rt.state.out.obs.mic_muted);
    assert!(rt.find("return-live").is_some(), "the Controls dock becomes the Panic dock");
    assert!(rt.find("replay").is_none());
}

#[test]
fn return_to_live_takes_two_presses_and_leaves_auto_off() {
    let mut rt = desk();
    press(&mut rt, "panic");
    press(&mut rt, "return-live");
    assert_eq!(rt.state.engine.desk.panic, Panic::Confirming);
    press(&mut rt, "stay-slate");
    assert_eq!(rt.state.engine.desk.panic, Panic::On, "Stay on the slate keeps Panic on");
    press(&mut rt, "return-live");
    press(&mut rt, "confirm-live");
    let d = &rt.state.engine.desk;
    assert_eq!(d.panic, Panic::Off);
    assert!(!d.auto, "Auto stays off after Panic");
    assert!(d.graphics);
    assert_eq!(d.scene, Scene::Live);
    assert_eq!(d.log[0].text, "Back to Live. Graphics on. Auto stays off.");
    assert_eq!(rt.state.out.obs.scene, ObsScene::Live);
    assert!(!rt.state.out.obs.mic_muted);
}

#[test]
fn escape_twice_is_panic_and_once_is_not() {
    let mut rt = desk();
    key(&mut rt, Key::Escape);
    assert_eq!(rt.state.engine.desk.panic, Panic::Off);
    key(&mut rt, Key::Escape);
    assert_eq!(rt.state.engine.desk.panic, Panic::On);

    let mut rt = desk();
    key(&mut rt, Key::Escape);
    for _ in 0..60 {
        rt.frame(1.0 / 60.0);
    }
    key(&mut rt, Key::Escape);
    assert_eq!(rt.state.engine.desk.panic, Panic::Off, "two presses a second apart are not Panic");
}

#[test]
fn r_plays_a_replay_through_the_simulated_obs_and_h_hides_graphics() {
    let mut rt = desk();
    key(&mut rt, Key::Text("r".into()));
    // SaveReplay went to the simulated OBS; it answers ReplaySaved on the next poll.
    rt.frame(1.0 / 60.0);
    assert!(rt.state.engine.desk.replay);
    assert_eq!(rt.state.engine.desk.scene, Scene::Replay);
    assert_eq!(rt.state.out.obs.scene, ObsScene::Replay);
    key(&mut rt, Key::Text("r".into()));
    assert!(!rt.state.engine.desk.replay);
    assert_eq!(rt.state.out.obs.replay, SimReplay::Idle, "cancelling stops the simulated clip");
    assert_eq!(rt.state.engine.desk.log[0].text, "Replay cancelled. Back to Live.");
    key(&mut rt, Key::Text("h".into()));
    assert!(!rt.state.engine.desk.graphics);
    assert_eq!(rt.state.engine.desk.log[0].text, "Graphics hidden. Camera stays on air.");
}

#[test]
fn auto_segments_and_scene_buttons_go_through_dispatch() {
    let mut rt = desk();
    press(&mut rt, "auto-switch-off");
    assert!(!rt.state.engine.desk.auto);
    assert_eq!(rt.state.engine.desk.log[0].text, "Auto off.");
    press(&mut rt, "auto-switch-on");
    press(&mut rt, "scene-leaderboard");
    assert_eq!(rt.state.engine.desk.scene, Scene::LiveBoard);
    assert!(rt.state.engine.desk.auto_paused);
    assert_eq!(rt.state.engine.desk.log[0].text, "Leaderboard on air by hand. Auto paused for this scene.");
    assert!(rt.find("log-4").is_some() && rt.find("log-5").is_none(), "the log shows five lines");
}

#[test]
fn a_break_counts_down_once_a_second() {
    let mut rt = desk();
    press(&mut rt, "break");
    assert_eq!(rt.state.engine.desk.timer_left, None, "Break goes on air with no timer");
    press(&mut rt, "timer-5");
    assert_eq!(rt.state.engine.desk.timer_left, Some(300));
    for _ in 0..(60 * 3 + 10) {
        rt.frame(1.0 / 60.0);
    }
    let left = rt.state.engine.desk.timer_left.unwrap_or(0);
    assert!((296..=298).contains(&left), "about three seconds gone: {left}");
    press(&mut rt, "timer-plus");
    // A tick may land during the press's frames.
    let after = rt.state.engine.desk.timer_left.unwrap_or(0);
    assert!((left + 59..=left + 60).contains(&after), "+1 min adds a minute: {left} -> {after}");
    press(&mut rt, "break");
    assert_eq!(rt.state.engine.desk.timer_left, None);
    assert_eq!(rt.state.engine.desk.scene, Scene::Live);
}

#[test]
fn the_simulated_meet_runs_a_full_attempt_into_the_meet_and_the_log() {
    let mut rt = demo();
    assert!(rt.find("demo-banner").is_some(), "demo mode shows its banner");
    let first = meet(&rt.state).current_id.clone();
    assert!(first.is_some(), "the simulator starts with a lifter called");
    assert!(rt.state.engine.desk.log[0].text.ends_with("called. Squat, attempt 1, 105 kg."), "{:?}", rt.state.engine.desk.log[0]);
    // Bar loading: the clock starts 25 to 40 s after the call.
    assert!(run_until(&mut rt, 0.25, 45.0, |a| meet(a).clock == Some(60)), "the clock starts at 60");
    assert!(run_until(&mut rt, 0.25, 20.0, |a| meet(a).clock.is_some_and(|c| c < 60)), "the clock runs down");
    assert!(run_until(&mut rt, 0.25, 60.0, |a| meet(a).lights.is_some()), "the referees decide");
    assert_eq!(meet(&rt.state).current_id, first, "the same lifter is on the platform");
    assert!(log_has(&rt.state, "Good lift.") || log_has(&rt.state, "No lift."), "the decision is logged");
    assert!(rt.find("lights").is_some());
    assert!(run_until(&mut rt, 0.25, 10.0, |a| meet(a).current_id != first), "the next lifter is called");
    let line = &rt.state.engine.desk.log;
    assert!(line.iter().filter(|l| l.text.contains(" called. Squat, attempt 1, ")).count() >= 2, "{line:?}");
    assert!(rt.state.if_successful.is_some(), "If successful follows the new lifter");
}

#[test]
fn with_auto_on_a_decision_plays_a_replay_and_returns_to_live() {
    let mut rt = demo();
    rt.state.engine.desk.auto = true;
    assert!(run_until(&mut rt, 0.25, 100.0, |a| meet(a).lights.is_some()), "the referees decide");
    assert!(rt.state.engine.desk.log[0].text.ends_with("Replay queued."), "{:?}", rt.state.engine.desk.log[0]);
    assert!(!rt.state.engine.desk.replay, "the replay waits for its delay");
    // replay_delay_s is 4: the timer fires, SaveReplay is answered on the next poll.
    assert!(run_until(&mut rt, 0.25, 6.0, |a| a.engine.desk.replay), "the replay goes on air");
    assert_eq!(rt.state.engine.desk.scene, Scene::Replay);
    assert_eq!(rt.state.out.obs.scene, ObsScene::Replay);
    // Freeze the meet so only the clip's own end is tested here; the unfrozen run is
    // `a_demo_replay_runs_its_full_length_before_the_next_clock`.
    rt.state.demo = None;
    assert!(run_until(&mut rt, 0.25, 45.0, |a| !a.engine.desk.replay), "the replay ends");
    assert_eq!(rt.state.engine.desk.scene, Scene::Live);
    assert_eq!(rt.state.engine.desk.log[0].text, "Replay ended. Back to Live.");
    assert_eq!(rt.state.out.obs.scene, ObsScene::Live);
}

#[test]
fn panic_during_a_replay_stops_it_and_locks_the_controls() {
    let mut rt = desk();
    press(&mut rt, "replay");
    rt.frame(1.0 / 60.0);
    assert!(rt.state.engine.desk.replay);
    press(&mut rt, "panic");
    let d = &rt.state.engine.desk;
    assert_eq!(d.panic, Panic::On);
    assert!(!d.replay);
    assert_eq!(rt.state.out.obs.replay, SimReplay::Idle, "StopReplay reached the simulated OBS");
    assert_eq!(rt.state.out.obs.scene, ObsScene::Safe);
    assert!(rt.find("replay").is_none() && rt.find("scene-live").is_some());
    // Locked: keys and scene buttons change nothing while Panic is on.
    key(&mut rt, Key::Text("r".into()));
    press(&mut rt, "scene-leaderboard");
    assert_eq!(rt.state.engine.desk.panic, Panic::On);
    assert!(!rt.state.engine.desk.replay);
    assert_eq!(rt.state.out.obs.scene, ObsScene::Safe);
    // And the old clip never ends anything later.
    for _ in 0..50 {
        rt.frame(1.0);
    }
    assert_eq!(rt.state.engine.desk.panic, Panic::On);
}

#[test]
fn a_due_after_timer_fires_once() {
    let mut rt = desk();
    // With Auto on, a finished flight puts the Leaderboard up for 12 s (Timer::SceneEnd).
    crate::dispatch::dispatch(&mut rt.state, Event::Meet(MeetEvent::FlightEnded), 0.0);
    assert_eq!(rt.state.engine.desk.scene, Scene::LiveBoard);
    assert_eq!(rt.state.out.timers.len(), 1, "one timer pending");
    assert!(matches!(rt.state.out.timers[0], (due, Timer::SceneEnd(_)) if due == 12.0));
    let lines = rt.state.engine.desk.log.len();
    for _ in 0..11 {
        rt.frame(1.0);
    }
    assert_eq!(rt.state.engine.desk.scene, Scene::LiveBoard, "not due yet");
    for _ in 0..10 {
        rt.frame(1.0);
    }
    assert!(rt.state.out.timers.is_empty(), "the timer is consumed");
    assert_eq!(rt.state.engine.desk.scene, Scene::Live, "the leaderboard ended");
    let over = rt.state.engine.desk.log.iter().filter(|l| l.text.starts_with("Leaderboard over.")).count();
    assert_eq!(over, 1, "fired exactly once");
    assert_eq!(rt.state.engine.desk.log.len(), lines + 1);
}

// ---------------------------------------------------------------- setup tabs and LiftingCast

use sd_liftingcast::{PlatformInfo, Status, Update};
use sd_model::{Link, MeetState};

use crate::lc::{Phase, check_age, handle_update};
use crate::state::Tab;

/// Changes state the way a handler would, so the view is rebuilt.
pub(crate) fn with(rt: &mut Runtime<App>, f: impl FnOnce(&mut App)) {
    rt.update(|s, _| f(s));
    rt.frame(1.0 / 60.0);
}

pub(crate) fn on_tab(mut rt: Runtime<App>, tab: Tab) -> Runtime<App> {
    with(&mut rt, |a| a.tab = tab);
    rt
}

pub(crate) fn type_text(rt: &mut Runtime<App>, s: &str) {
    for c in s.chars() {
        key(rt, Key::Text(c.to_string()));
    }
}

pub(crate) fn element_label(rt: &Runtime<App>, key: &str) -> Option<String> {
    rt.elements().into_iter().find(|e| e.key.as_deref() == Some(key)).and_then(|e| e.label)
}

fn element_text(rt: &Runtime<App>, key: &str) -> Option<String> {
    rt.elements().into_iter().find(|e| e.key.as_deref() == Some(key)).and_then(|e| e.text)
}

/// A session that has answered: Connecting, the platforms, Live, then the meet.
fn feed_live_meet(app: &mut App) {
    let p = |id: &str, name: &str| PlatformInfo { id: id.into(), name: name.into() };
    handle_update(app, Update::Status(Status::Connecting), 0.0);
    handle_update(app, Update::Platforms(vec![p("p2", "Platform 2"), p("p1", "Platform 1")]), 0.0);
    handle_update(app, Update::Status(Status::Live), 0.0);
    handle_update(app, Update::Meet(MeetState::sample()), 0.0);
}

#[test]
fn automation_switches_and_timings_change_the_engine_rules() {
    let mut rt = on_tab(desk(), Tab::Automation);
    assert!(rt.state.engine.rules.replay);
    press(&mut rt, "rule-replay-off");
    assert!(!rt.state.engine.rules.replay, "the Replay rule is off");
    press(&mut rt, "rule-replay-on");
    assert!(rt.state.engine.rules.replay);
    press(&mut rt, "timing-replay-plus");
    assert_eq!(rt.state.engine.rules.replay_delay_s, 5);
    // (The stale row is below the fold at 1440 x 900 since the good-lift row was added.)
    press(&mut rt, "timing-board-on-good-minus");
    assert_eq!(rt.state.engine.rules.board_on_good_s, 4);
    press(&mut rt, "rule-board-on-good-off");
    assert!(!rt.state.engine.rules.board_on_good);
    press(&mut rt, "auto-on-start-on");
    assert!(rt.state.engine.rules.auto_on_start);
    // The minimum holds: replay delay 0 has no minus.
    with(&mut rt, |a| a.engine.rules.replay_delay_s = 0);
    press(&mut rt, "timing-replay-minus");
    assert_eq!(rt.state.engine.rules.replay_delay_s, 0);
}

#[test]
fn typing_the_meet_id_updates_state_and_the_password_never_shows_its_text() {
    let mut rt = on_tab(demo(), Tab::Setup);
    press(&mut rt, "meet-id");
    // "r" and "h" are hotkeys elsewhere; a focused field takes them.
    type_text(&mut rt, "rh-2026");
    assert_eq!(rt.state.lc.meet_id.text, "rh-2026");
    assert!(!rt.state.engine.desk.replay && rt.state.engine.desk.graphics, "no hotkey fired while typing");
    // The password sits in the collapsed "This meet is not public" disclosure.
    assert!(rt.find("meet-password").is_none());
    press(&mut rt, "lc-not-public");
    press(&mut rt, "meet-password");
    type_text(&mut rt, "hunter2");
    assert_eq!(rt.state.lc.password.text, "hunter2");
    assert!(rt.has_secure_focus());
    for e in rt.elements() {
        assert!(!e.text.as_deref().unwrap_or_default().contains("hunter2"), "text of {:?}", e.key);
        assert!(!e.label.as_deref().unwrap_or_default().contains("hunter2"), "label of {:?}", e.key);
    }
    assert!(!rt.a11y_json().contains("hunter2"), "the accessibility tree never carries it");
}

#[test]
fn auth_failed_shows_the_red_message() {
    let mut rt = on_tab(demo(), Tab::Setup);
    with(&mut rt, |a| {
        handle_update(a, Update::Status(Status::Connecting), 0.0);
        handle_update(a, Update::Status(Status::AuthFailed), 0.0);
    });
    assert_eq!(rt.state.lc.phase, Phase::AuthFailed);
    assert_eq!(element_label(&rt, "lc-status").as_deref(), Some("Wrong meet ID or password"));
    assert_eq!(crate::lc::status_line(&rt.state).0, Link::Down, "red");
    assert!(rt.state.demo.is_some(), "no meet arrived, so the demo meet keeps running");
    assert_eq!(element_label(&rt, "lc-connect").as_deref(), Some("Connect"), "the session ended");
}

#[test]
fn platforms_then_a_meet_leave_the_simulator_and_update_the_now_dock_and_log() {
    let mut rt = demo();
    with(&mut rt, feed_live_meet);
    let app = &rt.state;
    assert!(app.demo.is_none(), "the simulated meet has stopped");
    assert_eq!(app.lc.platform.as_deref(), Some("p1"), "the first platform by name, as the reader follows");
    assert_eq!(meet(app).current().map(|l| l.name.as_str()), Some("Mateo Villarreal"));
    assert!(log_has(app, "Mateo Villarreal called. Squat, attempt 2, 205 kg."), "{:?}", app.engine.desk.log);
    assert!(log_has(app, "Following the meet on LiftingCast."));
    assert_eq!(element_text(&rt, "lifter-name").as_deref(), Some("Mateo Villarreal"));
    assert_eq!(element_text(&rt, "now-note").as_deref(), Some("From LiftingCast"));
    assert_eq!(element_label(&rt, "demo-banner").as_deref(), Some("OBS not connected. Scene changes are not reaching OBS."));
    assert_eq!(element_label(&rt, "light-liftingcast").as_deref(), Some("LiftingCast: Connected"));
    // A later snapshot takes the same path: the clock change reaches the meet.
    let mut next = MeetState::sample();
    next.clock = Some(30);
    handle_update(&mut rt.state, Update::Meet(next), 0.0);
    assert_eq!(meet(&rt.state).clock, Some(30));
}

#[test]
fn stale_data_dispatches_data_lost_once_and_data_back_on_recovery() {
    let mut rt = demo();
    with(&mut rt, feed_live_meet);
    let lost = |a: &App| a.engine.desk.log.iter().filter(|l| l.text.starts_with("No LiftingCast data for")).count();
    let back = |a: &App| a.engine.desk.log.iter().filter(|l| l.text == "LiftingCast data is back.").count();
    let secs = std::time::Duration::from_secs;
    check_age(&mut rt.state, Some(secs(19)), 0.0);
    assert_eq!(lost(&rt.state), 0, "under stale_s (20)");
    check_age(&mut rt.state, Some(secs(20)), 0.0);
    check_age(&mut rt.state, Some(secs(24)), 0.0);
    with(&mut rt, |a| check_age(a, Some(secs(31)), 0.0));
    assert_eq!(lost(&rt.state), 1, "DataLost exactly once");
    assert!(!rt.state.out.lifter_data, "lifter graphics hidden");
    assert_eq!(rt.state.status.liftingcast, Link::Down);
    assert_eq!(element_label(&rt, "light-liftingcast").as_deref(), Some("LiftingCast: No data for 31 s"));
    check_age(&mut rt.state, Some(secs(1)), 0.0);
    check_age(&mut rt.state, Some(secs(2)), 0.0);
    assert_eq!(back(&rt.state), 1, "DataBack once");
    assert!(rt.state.out.lifter_data);
    assert_eq!(rt.state.status.liftingcast, Link::Ok);
}

#[test]
fn disconnect_clears_the_meet_and_wipes_the_password() {
    let mut rt = on_tab(demo(), Tab::Setup);
    with(&mut rt, |a| {
        a.lc.password.replace_text("hunter2");
        feed_live_meet(a);
    });
    assert_eq!(element_label(&rt, "lc-connect").as_deref(), Some("Disconnect"));
    // No follower exists in tests, so this never touches the network.
    press(&mut rt, "lc-connect");
    let app = &rt.state;
    assert_eq!(app.lc.phase, Phase::Idle);
    assert!(app.lc.password.text.is_empty(), "the password is wiped from state");
    assert!(app.demo.is_none() && app.meet.is_none(), "no meet: the demo does not come back by itself");
    assert!(app.lc.platforms.is_empty());
    assert!(log_has(app, "No meet connected."));
    let rt = on_tab(rt, Tab::Live);
    assert_eq!(element_label(&rt, "light-liftingcast").as_deref(), Some("LiftingCast: Not connected"));
}

#[test]
fn a_demo_replay_runs_its_full_length_before_the_next_clock() {
    let mut rt = demo();
    rt.state.engine.desk.auto = true;
    for attempt in 0..3 {
        assert!(run_until(&mut rt, 0.25, 100.0, |a| meet(a).lights.is_some()), "attempt {attempt}: the referees decide");
        assert!(run_until(&mut rt, 0.25, 6.0, |a| a.engine.desk.replay), "attempt {attempt}: the replay goes on air");
        // On screen for the 11 s shown (normal speed), and no clock starts meanwhile.
        let mut on_air = 0.0;
        while rt.state.engine.desk.replay {
            assert_eq!(meet(&rt.state).clock, None, "attempt {attempt}: a clock started {on_air} s into the replay");
            rt.frame(0.25);
            on_air += 0.25;
            assert!(on_air < 30.0, "attempt {attempt}: the replay never ended");
        }
        assert!((10.5..=11.5).contains(&on_air), "attempt {attempt}: on air {on_air} s");
        assert_eq!(rt.state.engine.desk.log[0].text, "Replay ended. Back to Live.");
        assert_eq!(rt.state.out.obs.scene, ObsScene::Live);
        assert_eq!(meet(&rt.state).clock, None, "the replay ended before the next clock");
        assert!(run_until(&mut rt, 0.25, 45.0, |a| meet(a).clock.is_some()), "attempt {attempt}: the next clock starts");
    }
    assert!(!log_has(&rt.state, "Replay cut") && !log_has(&rt.state, "Replay skipped"));
}
