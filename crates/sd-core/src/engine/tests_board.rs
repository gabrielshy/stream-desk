//! The leaderboard after a good lift (`rules.board_on_good`).

use sd_model::{Command, ObsScene, Rules, Scene};

use super::tests::{cmd, engine, send, top};
use super::*;

fn meet(e: &mut Engine, ev: MeetEvent) -> Vec<Effect> {
    send(e, Event::Meet(ev))
}

fn good(e: &mut Engine) -> Vec<Effect> {
    meet(e, MeetEvent::Decision { good: true })
}

/// The `Timer::ReplayDue` among `fx`.
fn due(fx: &[Effect]) -> Option<Timer> {
    fx.iter().find_map(|f| match f {
        Effect::After { timer: t @ Timer::ReplayDue(_), .. } => Some(*t),
        _ => None,
    })
}

/// The `Timer::SceneEnd` among `fx`, with its seconds.
fn scene_end(fx: &[Effect]) -> Option<(u32, Timer)> {
    fx.iter().find_map(|f| match f {
        Effect::After { secs, timer: t @ Timer::SceneEnd(_) } => Some((*secs, *t)),
        _ => None,
    })
}

fn seconds(e: &mut Engine, n: u32) {
    for _ in 0..n {
        send(e, Event::Second);
    }
}

#[test]
fn rule_is_on_by_default_and_serde_fills_it_in() {
    let r = Rules::default();
    assert!(r.board_on_good && r.board_on_good_s == 5);
    let r: Rules = serde_json::from_str(r#"{"leaderboard_s": 20}"#).unwrap();
    assert!(r.board_on_good && r.board_on_good_s == 5);
    let r: Rules = serde_json::from_str(r#"{"board_on_good": false, "board_on_good_s": 6}"#).unwrap();
    assert!(!r.board_on_good && r.board_on_good_s == 6);
}

#[test]
fn a_good_lift_shows_the_board_at_once_and_the_replay_replaces_it() {
    let mut e = engine(true);
    let fx = good(&mut e);
    let t = due(&fx).expect("the replay is queued");
    let (secs, end) = scene_end(&fx).expect("the board's end");
    assert_eq!(
        fx,
        vec![
            Effect::After { secs: 4, timer: t },
            Effect::Obs(ObsScene::Live),
            Effect::Scene(Scene::LiveBoard),
            Effect::After { secs: 5, timer: end },
        ]
    );
    assert_eq!(secs, 5);
    assert_eq!(top(&e), "Good lift. Leaderboard on air for 5 s. Replay queued.");
    assert!(e.good_board_on_air());
    // The good-lift board does not block the replay.
    assert_eq!(send(&mut e, Event::Timer(t)), vec![Effect::SaveReplay]);
    assert_eq!(send(&mut e, Event::ReplaySaved), vec![Effect::Obs(ObsScene::Replay), Effect::Scene(Scene::Replay)]);
    assert!(!e.good_board_on_air());
    // The board's own end is stale now.
    assert!(send(&mut e, Event::Timer(end)).is_empty());
    assert_eq!(e.desk.scene, Scene::Replay);
    send(&mut e, Event::ReplayEnded);
    assert_eq!(e.desk.scene, Scene::Live);
}

#[test]
fn its_seconds_are_kept_within_four_and_six_and_it_ends_alone_without_a_replay() {
    for (asked, kept) in [(0, 4), (4, 4), (6, 6), (30, 6)] {
        let mut e = engine(true);
        e.rules.replay = false;
        e.rules.board_on_good_s = asked;
        let fx = good(&mut e);
        assert!(due(&fx).is_none());
        let (secs, end) = scene_end(&fx).unwrap();
        assert_eq!(secs, kept);
        assert_eq!(top(&e), format!("Good lift. Leaderboard on air for {kept} s."));
        assert_eq!(send(&mut e, Event::Timer(end)), vec![Effect::Obs(ObsScene::Live), Effect::Scene(Scene::Live)]);
        assert_eq!(top(&e), "Leaderboard over. Back to Live.");
    }
}

#[test]
fn rule_off_bad_lift_or_no_rival_gives_exactly_the_old_effects() {
    let old = |fx: &[Effect]| fx.len() == 1 && due(fx).is_some();
    let mut e = engine(true);
    e.rules.board_on_good = false;
    assert!(old(&good(&mut e)));
    assert_eq!(top(&e), "Good lift. Replay queued.");
    assert_eq!(e.desk.scene, Scene::Live);

    let mut e = engine(true);
    assert!(old(&meet(&mut e, MeetEvent::Decision { good: false })));
    assert_eq!(top(&e), "No lift. Replay queued.");

    let mut e = engine(true);
    e.class_rival = false;
    assert!(old(&good(&mut e)));
    assert_eq!(top(&e), "Good lift. Replay queued.");
    assert_eq!(e.desk.scene, Scene::Live);
}

#[test]
fn nothing_with_auto_off_paused_panic_or_a_break() {
    let mut e = engine(false);
    assert!(good(&mut e).is_empty());
    assert_eq!(top(&e), "Good lift.");

    let mut e = engine(true);
    cmd(&mut e, Command::PickScene(Scene::Live));
    e.desk.auto_paused = true;
    assert!(good(&mut e).is_empty());
    assert_eq!(e.desk.scene, Scene::Live);

    let mut e = engine(true);
    cmd(&mut e, Command::Panic);
    assert!(good(&mut e).is_empty());

    let mut e = engine(true);
    cmd(&mut e, Command::StartBreak { minutes: 0 });
    assert!(good(&mut e).is_empty());
    assert_eq!(e.desk.scene, Scene::Break);
}

#[test]
fn only_over_live_never_over_a_replay_or_another_scene() {
    // A replay playing, or saving.
    let mut e = engine(true);
    cmd(&mut e, Command::Replay);
    assert!(scene_end(&good(&mut e)).is_none());
    send(&mut e, Event::ReplaySaved);
    assert!(scene_end(&good(&mut e)).is_none());
    assert_eq!(e.desk.scene, Scene::Replay);
    // Automation's Coming up, its own leaderboard.
    let mut e = engine(true);
    meet(&mut e, MeetEvent::LiftChanged);
    assert!(scene_end(&good(&mut e)).is_none());
    assert_eq!(e.desk.scene, Scene::ComingUp);
    let mut e = engine(true);
    meet(&mut e, MeetEvent::FlightEnded);
    assert!(scene_end(&good(&mut e)).is_none());
    assert!(!e.good_board_on_air());
}

#[test]
fn another_leaderboard_still_blocks_the_replay() {
    let mut e = engine(true);
    meet(&mut e, MeetEvent::FlightEnded);
    let t = due(&good(&mut e)).unwrap();
    assert!(send(&mut e, Event::Timer(t)).is_empty());
    assert_eq!(top(&e), "Replay skipped. A full-screen graphic is on air.");
}

#[test]
fn round_end_with_the_replay_on_queues_the_round_board_after_the_replay() {
    let mut e = engine(true);
    let t = due(&good(&mut e)).unwrap();
    assert!(meet(&mut e, MeetEvent::FlightEnded).is_empty());
    assert_eq!(top(&e), "Flight finished. Leaderboard after the replay.");
    assert!(e.good_board_on_air());
    send(&mut e, Event::Timer(t));
    send(&mut e, Event::ReplaySaved);
    assert_eq!(e.desk.scene, Scene::Replay);
    let fx = send(&mut e, Event::ReplayEnded);
    assert_eq!(fx[..2], [Effect::Obs(ObsScene::Live), Effect::Scene(Scene::LiveBoard)]);
    assert_eq!(scene_end(&fx).unwrap().0, 12);
    assert!(!e.good_board_on_air());
    assert_eq!(top(&e), "Replay ended. Leaderboard on air for 12 s.");
}

#[test]
fn round_end_with_the_replay_off_turns_it_into_the_ordinary_board() {
    let mut e = engine(true);
    e.rules.replay = false;
    let first = scene_end(&good(&mut e)).unwrap().1;
    let fx = meet(&mut e, MeetEvent::FlightEnded);
    assert_eq!(scene_end(&fx).unwrap().0, 12);
    assert_eq!(top(&e), "Flight finished. Leaderboard on air for 12 s.");
    assert!(!e.good_board_on_air());
    // The good-lift board's end changes nothing; the clock start leaves it to the cut-off.
    assert!(send(&mut e, Event::Timer(first)).is_empty());
    let fx = meet(&mut e, MeetEvent::ClockStarted);
    assert_eq!(e.desk.scene, Scene::LiveBoard);
    assert!(fx.iter().any(|f| matches!(f, Effect::After { timer: Timer::ReplayCutoff(_), .. })));
}

#[test]
fn a_queued_flight_intro_or_coming_up_waits_behind_it() {
    let mut e = engine(true);
    e.rules.replay = false;
    let end = scene_end(&good(&mut e)).unwrap().1;
    meet(&mut e, MeetEvent::FlightStarted);
    assert_eq!(top(&e), "New flight started. Flight intro next.");
    assert_eq!(e.desk.scene, Scene::LiveBoard);
    send(&mut e, Event::Timer(end));
    assert_eq!(e.desk.scene, Scene::Flight);
    assert_eq!(top(&e), "Leaderboard over. Flight intro on air for 15 s.");

    let mut e = engine(true);
    e.rules.replay = false;
    let end = scene_end(&good(&mut e)).unwrap().1;
    meet(&mut e, MeetEvent::LiftChanged);
    assert_eq!(top(&e), "Lift changed. Coming up next.");
    send(&mut e, Event::Timer(end));
    assert_eq!(e.desk.scene, Scene::ComingUp);
}

#[test]
fn it_ends_while_a_replay_is_still_due_and_the_queue_waits_for_the_replay() {
    let mut e = engine(true);
    e.rules.replay_delay_s = 8;
    let fx = good(&mut e);
    let (t, end) = (due(&fx).unwrap(), scene_end(&fx).unwrap().1);
    meet(&mut e, MeetEvent::FlightEnded);
    send(&mut e, Event::Timer(end));
    assert_eq!(e.desk.scene, Scene::Live);
    assert_eq!(e.queue, [Scene::LiveBoard]);
    assert_eq!(send(&mut e, Event::Timer(t)), vec![Effect::SaveReplay]);
    send(&mut e, Event::ReplaySaved);
    send(&mut e, Event::ReplayEnded);
    assert_eq!(e.desk.scene, Scene::LiveBoard);
    assert_eq!(top(&e), "Replay ended. Leaderboard on air for 12 s.");
}

#[test]
fn a_failed_replay_leaves_it_on_air_and_its_end_shows_the_queue() {
    let mut e = engine(true);
    let fx = good(&mut e);
    let (t, end) = (due(&fx).unwrap(), scene_end(&fx).unwrap().1);
    meet(&mut e, MeetEvent::FlightEnded);
    send(&mut e, Event::Timer(t));
    send(&mut e, Event::ReplayFailed);
    assert!(e.good_board_on_air());
    send(&mut e, Event::Timer(end));
    assert_eq!(e.desk.scene, Scene::LiveBoard);
    assert!(!e.good_board_on_air());
    assert_eq!(top(&e), "Leaderboard over. Leaderboard on air for 12 s.");
}

#[test]
fn the_next_clock_start_ends_it_at_once() {
    // No replay: Live, no cut-off needed.
    let mut e = engine(true);
    e.rules.replay = false;
    good(&mut e);
    let fx = meet(&mut e, MeetEvent::ClockStarted);
    assert_eq!(fx, vec![Effect::Obs(ObsScene::Live), Effect::Scene(Scene::Live)]);
    assert_eq!(top(&e), "Clock started. Leaderboard off. Back to Live.");
    // A queued flight intro follows it.
    let mut e = engine(true);
    e.rules.replay = false;
    good(&mut e);
    meet(&mut e, MeetEvent::FlightStarted);
    meet(&mut e, MeetEvent::ClockStarted);
    assert_eq!(e.desk.scene, Scene::Flight);
    assert_eq!(top(&e), "Clock started. Leaderboard off. Flight intro on air for 15 s.");
    // A replay still due: Live, and the replay keeps its grace.
    let mut e = engine(true);
    good(&mut e);
    let fx = meet(&mut e, MeetEvent::ClockStarted);
    assert_eq!(e.desk.scene, Scene::Live);
    assert!(fx.iter().any(|f| matches!(f, Effect::After { timer: Timer::ReplayCutoff(_), .. })));
    assert_eq!(top(&e), "Clock started. Leaderboard off. Back to Live. Replay may run for 15 s.");
    // Grace 0 while the replay saves.
    let mut e = engine(true);
    e.rules.replay_grace_s = 0;
    let t = due(&good(&mut e)).unwrap();
    send(&mut e, Event::Timer(t));
    meet(&mut e, MeetEvent::ClockStarted);
    assert_eq!(e.desk.scene, Scene::Live);
    assert_eq!(top(&e), "Clock started. Replay skipped. Back to Live.");
    // Grace 0, replay due.
    let mut e = engine(true);
    e.rules.replay_grace_s = 0;
    good(&mut e);
    meet(&mut e, MeetEvent::ClockStarted);
    assert_eq!(e.desk.scene, Scene::Live);
}

#[test]
fn the_next_lifter_call_keeps_the_four_second_minimum() {
    let mut e = engine(true);
    e.rules.replay = false;
    e.rules.board_on_good_s = 6;
    good(&mut e);
    seconds(&mut e, 3);
    assert!(meet(&mut e, MeetEvent::LifterCalled).is_empty());
    assert!(e.good_board_on_air());
    seconds(&mut e, 2);
    meet(&mut e, MeetEvent::LifterCalled);
    assert_eq!(e.desk.scene, Scene::Live);
    assert_eq!(top(&e), "Next lifter called. Back to Live.");
}

#[test]
fn panic_or_auto_off_while_it_is_on_air() {
    let mut e = engine(true);
    let end = scene_end(&good(&mut e)).unwrap().1;
    cmd(&mut e, Command::Panic);
    assert!(!e.good_board_on_air());
    assert!(send(&mut e, Event::Timer(end)).is_empty());

    let mut e = engine(true);
    let fx = good(&mut e);
    let (t, end) = (due(&fx).unwrap(), scene_end(&fx).unwrap().1);
    cmd(&mut e, Command::SetAuto(false));
    assert!(send(&mut e, Event::Timer(t)).is_empty());
    // The board still ends at its time.
    send(&mut e, Event::Timer(end));
    assert_eq!(e.desk.scene, Scene::Live);
}
