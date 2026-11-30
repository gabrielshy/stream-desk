//! LiftingCast's break timer (`Event::BreakTimer`).

use sd_model::{Command, ObsScene, Rules, Scene};

use super::tests::{cmd, engine, send, top};
use super::*;

fn lc(e: &mut Engine, secs: Option<u32>) -> Vec<Effect> {
    send(e, Event::BreakTimer(secs))
}

fn meet(e: &mut Engine, ev: MeetEvent) -> Vec<Effect> {
    send(e, Event::Meet(ev))
}

const ON_AIR_600: [Effect; 3] = [Effect::Obs(ObsScene::Live), Effect::Scene(Scene::ComingUp), Effect::Countdown(Some(600))];

#[test]
fn rule_is_on_by_default_and_serde_fills_it_in() {
    assert!(Rules::default().break_timer);
    let r: Rules = serde_json::from_str(r#"{"stale_s": 30}"#).unwrap();
    assert!(r.break_timer && r.stale_s == 30);
    let r: Rules = serde_json::from_str(r#"{"break_timer": false}"#).unwrap();
    assert!(!r.break_timer);
}

#[test]
fn starts_coming_up_that_follows_the_timer_then_stays_until_the_next_lifter() {
    let mut e = engine(true);
    assert_eq!(lc(&mut e, Some(600)), ON_AIR_600);
    assert_eq!(top(&e), "LiftingCast break timer started, 10 min. Coming up on air.");
    assert_eq!((e.desk.scene, e.desk.timer_left), (Scene::ComingUp, Some(600)));
    // The engine's own second does not count the timer down: LiftingCast's seconds do.
    assert!(send(&mut e, Event::Second).is_empty());
    assert_eq!(lc(&mut e, Some(599)), [Effect::Countdown(Some(599))]);
    assert!(lc(&mut e, Some(599)).is_empty(), "an unchanged value is not sent again");
    assert_eq!(lc(&mut e, Some(0)), [Effect::Countdown(Some(0))]);
    assert_eq!(e.desk.scene, Scene::ComingUp, "stays until LiftingCast stops the timer");
    // Stopped: the countdown goes, Coming up stays until the next lifter is called.
    assert_eq!(lc(&mut e, None), [Effect::Countdown(None)]);
    assert_eq!(top(&e), "LiftingCast break timer stopped. Coming up stays until the next lifter is called.");
    assert_eq!((e.desk.scene, e.desk.timer_left), (Scene::ComingUp, None));
    assert!(lc(&mut e, None).is_empty());
    assert!(send(&mut e, Event::Second).is_empty());
    assert_eq!(meet(&mut e, MeetEvent::LifterCalled), [Effect::Obs(ObsScene::Live), Effect::Scene(Scene::Live)]);
    assert_eq!(top(&e), "Next lifter called. Back to Live.");
}

#[test]
fn clock_start_or_next_lifter_ends_it() {
    let mut e = engine(true);
    lc(&mut e, Some(900));
    assert_eq!(top(&e), "LiftingCast break timer started, 15 min. Coming up on air.");
    let fx = meet(&mut e, MeetEvent::ClockStarted);
    assert_eq!(fx, [Effect::Obs(ObsScene::Live), Effect::Scene(Scene::Live)]);
    assert!(lc(&mut e, Some(880)).is_empty(), "released: later values change nothing");
    assert!(lc(&mut e, None).is_empty());

    let mut e = engine(true);
    lc(&mut e, Some(600));
    let fx = meet(&mut e, MeetEvent::LifterCalled);
    assert_eq!(fx, [Effect::Obs(ObsScene::Live), Effect::Scene(Scene::Live)]);
    assert_eq!(top(&e), "Next lifter called. Back to Live.");
    assert!(lc(&mut e, Some(500)).is_empty());
}

#[test]
fn shorter_than_two_minutes_or_not_on_live_only_logs() {
    let mut e = engine(true);
    assert!(lc(&mut e, Some(119)).is_empty());
    assert_eq!(top(&e), "LiftingCast break timer started, 119 s.");
    assert!(lc(&mut e, Some(600)).is_empty(), "not a new start");

    let mut e = engine(true);
    e.desk.scene = Scene::LiveBoard;
    assert!(lc(&mut e, Some(600)).is_empty());
    assert_eq!(top(&e), "LiftingCast break timer started, 10 min.");
}

#[test]
fn never_acts_with_auto_off_rule_off_paused_panic_or_break() {
    let mut e = engine(false);
    assert!(lc(&mut e, Some(600)).is_empty());
    assert_eq!(top(&e), "LiftingCast break timer started, 10 min.");
    let n = e.desk.log.len();
    assert!(lc(&mut e, Some(599)).is_empty());
    assert!(lc(&mut e, None).is_empty());
    assert_eq!(e.desk.log.len(), n, "logged once");

    let mut e = engine(true);
    e.rules.break_timer = false;
    assert!(lc(&mut e, Some(600)).is_empty());
    assert_eq!(e.desk.scene, Scene::Live);

    let mut e = engine(true);
    cmd(&mut e, Command::Panic);
    assert!(lc(&mut e, Some(600)).is_empty());
    assert_eq!(top(&e), "LiftingCast break timer started, 10 min.");

    let mut e = engine(true);
    cmd(&mut e, Command::StartBreak { minutes: 10 });
    assert!(lc(&mut e, Some(600)).is_empty());
    assert_eq!(e.desk.scene, Scene::Break);
    // The desk's own break keeps its own countdown.
    assert_eq!(send(&mut e, Event::Second), [Effect::Countdown(Some(599))]);
}

#[test]
fn a_manual_scene_during_it_pauses_auto_and_releases_it() {
    let mut e = engine(true);
    lc(&mut e, Some(600));
    cmd(&mut e, Command::PickScene(Scene::Starting));
    assert!(e.desk.auto_paused);
    assert_eq!(top(&e), "Starting soon on air by hand. Auto paused for this scene.");
    assert!(lc(&mut e, Some(590)).is_empty());
    assert!(lc(&mut e, None).is_empty());
    assert_eq!(e.desk.scene, Scene::Starting);

    // Picking Coming up by hand also releases it.
    let mut e = engine(true);
    lc(&mut e, Some(600));
    cmd(&mut e, Command::PickScene(Scene::ComingUp));
    assert!(lc(&mut e, Some(590)).is_empty());
    assert!(lc(&mut e, None).is_empty());
    assert_eq!(e.desk.scene, Scene::ComingUp);
}

#[test]
fn an_operator_timer_command_takes_the_countdown_over() {
    let mut e = engine(true);
    lc(&mut e, Some(600));
    cmd(&mut e, Command::AdjustTimer { minutes: 2 });
    assert_eq!(e.desk.timer_left, Some(720));
    assert!(lc(&mut e, Some(599)).is_empty());
    assert_eq!(send(&mut e, Event::Second), [Effect::Countdown(Some(719))]);
}

#[test]
fn panic_during_it_wins_and_releases_it() {
    let mut e = engine(true);
    lc(&mut e, Some(600));
    cmd(&mut e, Command::Panic);
    assert!(lc(&mut e, Some(590)).is_empty());
    assert!(lc(&mut e, None).is_empty());
    assert!(e.desk.panic.is_on());
}

#[test]
fn a_pending_replay_is_dropped_and_automated_scenes_wait_for_the_end() {
    let mut e = engine(true);
    meet(&mut e, MeetEvent::Decision { good: true });
    assert_eq!(lc(&mut e, Some(600)), ON_AIR_600);
    // The queued replay falls due: Coming up stays on air.
    assert!(send(&mut e, Event::Timer(Timer::ReplayDue(1))).is_empty());
    assert!(meet(&mut e, MeetEvent::FlightStarted).is_empty());
    assert_eq!(top(&e), "New flight started. Flight intro after the break.");
    assert!(meet(&mut e, MeetEvent::LiftChanged).is_empty());
    assert_eq!(top(&e), "Lift changed.");
    assert_eq!(e.desk.scene, Scene::ComingUp);
    assert_eq!(lc(&mut e, None), [Effect::Countdown(None)]);
    assert_eq!(e.desk.scene, Scene::ComingUp);
    let fx = meet(&mut e, MeetEvent::LifterCalled);
    assert_eq!(fx[..2], [Effect::Obs(ObsScene::Live), Effect::Scene(Scene::Flight)]);
    assert_eq!(top(&e), "Next lifter called. Flight intro on air for 15 s.");
}

#[test]
fn auto_turned_off_during_it_stops_following() {
    let mut e = engine(true);
    lc(&mut e, Some(600));
    cmd(&mut e, Command::SetAuto(false));
    assert!(lc(&mut e, Some(599)).is_empty());
    assert!(lc(&mut e, None).is_empty());
    assert_eq!(e.desk.scene, Scene::ComingUp, "Auto off never changes the scene");
}

#[test]
fn a_second_timer_after_the_first_starts_again() {
    let mut e = engine(true);
    lc(&mut e, Some(600));
    lc(&mut e, None);
    // Coming up is still on air (Automation's): it takes the new countdown without a scene change.
    assert_eq!(lc(&mut e, Some(600)), [Effect::Countdown(Some(600))]);
    assert_eq!(top(&e), "LiftingCast break timer started, 10 min. Coming up shows the countdown.");
    meet(&mut e, MeetEvent::LifterCalled);
    lc(&mut e, None);
    assert_eq!(lc(&mut e, Some(600)), ON_AIR_600);
}
