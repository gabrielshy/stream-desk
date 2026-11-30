//! Automation: meet events with Auto on.

use sd_model::{Command, ObsScene, Scene};

use super::tests::{cmd, engine, send, top};
use super::*;

fn meet(e: &mut Engine, ev: MeetEvent) -> Vec<Effect> {
    send(e, Event::Meet(ev))
}

fn timer_of(fx: &[Effect]) -> (u32, Timer) {
    fx.iter()
        .find_map(|f| if let Effect::After { secs, timer } = f { Some((*secs, *timer)) } else { None })
        .expect("an After effect")
}

#[test]
fn decision_logs_even_with_auto_off() {
    let mut e = engine(false);
    assert!(meet(&mut e, MeetEvent::Decision { good: true }).is_empty());
    assert_eq!(top(&e), "Good lift.");
    meet(&mut e, MeetEvent::Decision { good: false });
    assert_eq!(top(&e), "No lift.");
}

#[test]
fn decision_queues_a_replay_that_starts_when_the_timer_fires() {
    let mut e = engine(true);
    e.rules.board_on_good = false;
    let fx = meet(&mut e, MeetEvent::Decision { good: true });
    assert_eq!(top(&e), "Good lift. Replay queued.");
    let (secs, timer) = timer_of(&fx);
    assert_eq!(secs, 4);
    assert_eq!(send(&mut e, Event::Timer(timer)), vec![Effect::SaveReplay]);
    let fx = send(&mut e, Event::ReplaySaved);
    assert_eq!(fx, vec![Effect::Obs(ObsScene::Replay), Effect::Scene(Scene::Replay)]);
    send(&mut e, Event::ReplayEnded);
    assert_eq!(e.desk.scene, Scene::Live);
    // The same timer firing again does nothing.
    assert!(send(&mut e, Event::Timer(timer)).is_empty());
}

#[test]
fn replay_delay_comes_from_rules_and_rule_can_be_off() {
    let mut e = engine(true);
    e.rules.board_on_good = false;
    e.rules.replay_delay_s = 7;
    let fx = meet(&mut e, MeetEvent::Decision { good: false });
    assert_eq!(timer_of(&fx).0, 7);
    assert_eq!(top(&e), "No lift. Replay queued.");
    e.rules.replay = false;
    assert!(meet(&mut e, MeetEvent::Decision { good: true }).is_empty());
    assert_eq!(top(&e), "Good lift.");
}

#[test]
fn no_replay_when_auto_is_off_or_paused() {
    let mut e = engine(true);
    cmd(&mut e, Command::PickScene(Scene::Starting));
    assert!(meet(&mut e, MeetEvent::Decision { good: true }).is_empty());
    assert_eq!(top(&e), "Good lift.");
}

#[test]
fn replay_never_interrupts_a_lifter_clock_started_before_timer() {
    let mut e = engine(true);
    e.rules.replay_grace_s = 0;
    let fx = meet(&mut e, MeetEvent::Decision { good: true });
    let (_, timer) = timer_of(&fx);
    meet(&mut e, MeetEvent::ClockStarted);
    assert!(send(&mut e, Event::Timer(timer)).is_empty());
    assert_eq!(e.desk.scene, Scene::Live);
}

#[test]
fn clock_during_save_skips_the_replay() {
    let mut e = engine(true);
    e.rules.board_on_good = false;
    e.rules.replay_grace_s = 0;
    let fx = meet(&mut e, MeetEvent::Decision { good: true });
    send(&mut e, Event::Timer(timer_of(&fx).1));
    assert!(meet(&mut e, MeetEvent::ClockStarted).is_empty());
    assert_eq!(top(&e), "Clock started. Replay skipped.");
    assert!(send(&mut e, Event::ReplaySaved).is_empty());
    assert_eq!(e.desk.scene, Scene::Live);
}

#[test]
fn clock_during_replay_cuts_back_to_live_even_with_auto_off() {
    for auto in [true, false] {
        let mut e = engine(auto);
        e.rules.replay_grace_s = 0;
        cmd(&mut e, Command::Replay);
        send(&mut e, Event::ReplaySaved);
        let fx = meet(&mut e, MeetEvent::ClockStarted);
        assert_eq!(
            fx,
            vec![Effect::StopReplay, Effect::Obs(ObsScene::Live), Effect::Scene(Scene::Live)]
        );
        assert!(!e.desk.replay);
        assert_eq!(top(&e), "Clock started. Replay cut. Back to Live.");
        assert!(send(&mut e, Event::ReplayEnded).is_empty());
    }
}

#[test]
fn stale_replay_timer_after_a_newer_decision() {
    let mut e = engine(true);
    let first = timer_of(&meet(&mut e, MeetEvent::Decision { good: true })).1;
    let second = timer_of(&meet(&mut e, MeetEvent::Decision { good: false })).1;
    assert_ne!(first, second);
    assert!(send(&mut e, Event::Timer(first)).is_empty());
    assert_eq!(send(&mut e, Event::Timer(second)), vec![Effect::SaveReplay]);
}

#[test]
fn replay_timer_dropped_when_auto_turned_off_or_manual_replay_started() {
    let mut e = engine(true);
    let t = timer_of(&meet(&mut e, MeetEvent::Decision { good: true })).1;
    cmd(&mut e, Command::SetAuto(false));
    assert!(send(&mut e, Event::Timer(t)).is_empty());
    let mut e = engine(true);
    let t = timer_of(&meet(&mut e, MeetEvent::Decision { good: true })).1;
    assert_eq!(cmd(&mut e, Command::Replay), vec![Effect::SaveReplay]);
    assert!(send(&mut e, Event::Timer(t)).is_empty());
}

#[test]
fn replay_timer_skipped_under_a_full_screen_scene() {
    let mut e = engine(true);
    e.rules.board_on_good = false;
    let t = timer_of(&meet(&mut e, MeetEvent::Decision { good: true })).1;
    meet(&mut e, MeetEvent::FlightStarted);
    // The flight intro waited for the replay; nothing on air yet, timer starts the replay.
    assert_eq!(e.desk.scene, Scene::Live);
    assert_eq!(send(&mut e, Event::Timer(t)), vec![Effect::SaveReplay]);
    // With a full-screen scene up and a replay due, the replay is skipped.
    let mut e = engine(true);
    let t = timer_of(&meet(&mut e, MeetEvent::Decision { good: true })).1;
    e.desk.scene = Scene::Results;
    assert!(send(&mut e, Event::Timer(t)).is_empty());
    assert_eq!(top(&e), "Replay skipped. A full-screen graphic is on air.");
}

#[test]
fn flight_ended_shows_leaderboard_then_live() {
    let mut e = engine(true);
    let fx = meet(&mut e, MeetEvent::FlightEnded);
    assert_eq!(e.desk.scene, Scene::LiveBoard);
    assert_eq!(fx[..2], [Effect::Obs(ObsScene::Live), Effect::Scene(Scene::LiveBoard)]);
    let (secs, timer) = timer_of(&fx);
    assert_eq!(secs, 12);
    assert_eq!(top(&e), "Flight finished. Leaderboard on air for 12 s.");
    let fx = send(&mut e, Event::Timer(timer));
    assert_eq!(fx, vec![Effect::Obs(ObsScene::Live), Effect::Scene(Scene::Live)]);
    assert_eq!(e.desk.scene, Scene::Live);
}

#[test]
fn leaderboard_timer_is_stale_after_a_manual_scene() {
    let mut e = engine(true);
    let (_, timer) = timer_of(&meet(&mut e, MeetEvent::FlightEnded));
    cmd(&mut e, Command::PickScene(Scene::Thanks));
    assert!(send(&mut e, Event::Timer(timer)).is_empty());
    assert_eq!(e.desk.scene, Scene::Thanks);
}

#[test]
fn leaderboard_waits_for_a_queued_replay() {
    let mut e = engine(true);
    e.rules.board_on_good = false;
    let replay_timer = timer_of(&meet(&mut e, MeetEvent::Decision { good: true })).1;
    let fx = meet(&mut e, MeetEvent::FlightEnded);
    assert!(fx.is_empty());
    assert_eq!(e.desk.scene, Scene::Live);
    assert_eq!(top(&e), "Flight finished. Leaderboard after the replay.");
    send(&mut e, Event::Timer(replay_timer));
    send(&mut e, Event::ReplaySaved);
    assert_eq!(e.desk.scene, Scene::Replay);
    let fx = send(&mut e, Event::ReplayEnded);
    assert_eq!(fx[..2], [Effect::Obs(ObsScene::Live), Effect::Scene(Scene::LiveBoard)]);
    assert_eq!(e.desk.scene, Scene::LiveBoard);
    assert_eq!(top(&e), "Replay ended. Leaderboard on air for 12 s.");
    assert_eq!(timer_of(&fx).0, 12);
}

#[test]
fn leaderboard_shows_after_a_failed_replay_too() {
    let mut e = engine(true);
    e.rules.board_on_good = false;
    let t = timer_of(&meet(&mut e, MeetEvent::Decision { good: true })).1;
    meet(&mut e, MeetEvent::FlightEnded);
    send(&mut e, Event::Timer(t));
    let fx = send(&mut e, Event::ReplayFailed);
    assert_eq!(e.desk.scene, Scene::LiveBoard);
    assert!(fx.contains(&Effect::Scene(Scene::LiveBoard)));
}

#[test]
fn clock_start_drops_queued_leaderboard() {
    let mut e = engine(true);
    e.rules.replay_grace_s = 0;
    let t = timer_of(&meet(&mut e, MeetEvent::Decision { good: true })).1;
    meet(&mut e, MeetEvent::FlightEnded);
    meet(&mut e, MeetEvent::ClockStarted);
    assert!(send(&mut e, Event::Timer(t)).is_empty());
    assert_eq!(e.desk.scene, Scene::Live);
}

#[test]
fn clock_start_leaves_a_leaderboard_on_air_until_the_cutoff() {
    let mut e = engine(true);
    meet(&mut e, MeetEvent::FlightEnded);
    let fx = meet(&mut e, MeetEvent::ClockStarted);
    assert_eq!(fx, vec![Effect::After { secs: 15, timer: Timer::ReplayCutoff(1) }]);
    assert_eq!(top(&e), "Clock started. Leaderboard may stay for 15 s.");
    assert_eq!(e.desk.scene, Scene::LiveBoard);
    let fx = send(&mut e, Event::Timer(Timer::ReplayCutoff(1)));
    assert_eq!(fx, vec![Effect::Obs(ObsScene::Live), Effect::Scene(Scene::Live)]);
    assert_eq!(top(&e), "Leaderboard off. The lifter's clock has been running 15 s. Back to Live.");
}

#[test]
fn flight_started_shows_intro_until_its_timer_or_the_cutoff() {
    let mut e = engine(true);
    let fx = meet(&mut e, MeetEvent::FlightStarted);
    assert_eq!(e.desk.scene, Scene::Flight);
    let (secs, timer) = timer_of(&fx);
    assert_eq!(secs, 15);
    // A lifter being called does not dismiss it, nor does the clock: the cut-off does.
    assert!(meet(&mut e, MeetEvent::LifterCalled).is_empty());
    assert_eq!(e.desk.scene, Scene::Flight);
    let fx = meet(&mut e, MeetEvent::ClockStarted);
    let cutoff = Timer::ReplayCutoff(1);
    assert_eq!(fx, vec![Effect::After { secs: 15, timer: cutoff }]);
    assert_eq!(e.desk.scene, Scene::Flight);
    assert_eq!(send(&mut e, Event::Timer(cutoff)), vec![Effect::Obs(ObsScene::Live), Effect::Scene(Scene::Live)]);
    assert_eq!(top(&e), "Flight intro off. The lifter's clock has been running 15 s. Back to Live.");
    assert!(send(&mut e, Event::Timer(timer)).is_empty());

    let mut e = engine(true);
    let (_, timer) = timer_of(&meet(&mut e, MeetEvent::FlightStarted));
    send(&mut e, Event::Timer(timer));
    assert_eq!(e.desk.scene, Scene::Live);
}

#[test]
fn lift_changed_shows_coming_up_with_countdown_and_ends_on_clock() {
    let mut e = engine(true);
    e.rules.coming_up_min = 10;
    let fx = meet(&mut e, MeetEvent::LiftChanged);
    assert_eq!(e.desk.scene, Scene::ComingUp);
    assert_eq!(top(&e), "Lift changed. Coming up on air. 10 min countdown.");
    assert_eq!(fx, vec![Effect::Obs(ObsScene::Live), Effect::Scene(Scene::ComingUp), Effect::Countdown(Some(600))]);
    assert_eq!(send(&mut e, Event::Second), vec![Effect::Countdown(Some(599))]);
    assert!(meet(&mut e, MeetEvent::LifterCalled).is_empty());
    assert_eq!(e.desk.scene, Scene::ComingUp);
    let fx = meet(&mut e, MeetEvent::ClockStarted);
    assert_eq!(fx, vec![Effect::Obs(ObsScene::Live), Effect::Scene(Scene::Live)]);
    assert!(send(&mut e, Event::Second).is_empty());
}

#[test]
fn coming_up_returns_to_live_when_countdown_ends() {
    let mut e = engine(true);
    e.rules.coming_up_min = 1;
    meet(&mut e, MeetEvent::LiftChanged);
    for _ in 0..59 {
        send(&mut e, Event::Second);
    }
    let fx = send(&mut e, Event::Second);
    assert_eq!(fx, vec![Effect::Countdown(Some(0)), Effect::Obs(ObsScene::Live), Effect::Scene(Scene::Live)]);
    assert_eq!(e.desk.scene, Scene::Live);
    assert_eq!(top(&e), "Coming up over. Back to Live.");
}

#[test]
fn coming_up_at_zero_with_auto_off_keeps_the_scene_and_clears_the_timer() {
    let mut e = engine(true);
    e.rules.coming_up_min = 1;
    meet(&mut e, MeetEvent::LiftChanged);
    cmd(&mut e, Command::SetAuto(false));
    for _ in 0..59 {
        send(&mut e, Event::Second);
    }
    assert_eq!(send(&mut e, Event::Second), vec![Effect::Countdown(Some(0)), Effect::Countdown(None)]);
    assert_eq!(e.desk.scene, Scene::ComingUp);
    assert_eq!(e.desk.timer_left, None);
}

#[test]
fn lift_changed_with_no_coming_up_minutes_shows_it_without_a_countdown() {
    let mut e = engine(true);
    assert_eq!(e.rules.coming_up_min, 0, "the default is no countdown");
    let fx = meet(&mut e, MeetEvent::LiftChanged);
    assert_eq!(fx, vec![Effect::Obs(ObsScene::Live), Effect::Scene(Scene::ComingUp), Effect::Countdown(None)]);
    assert_eq!(e.desk.timer_left, None);
    assert_eq!(top(&e), "Lift changed. Coming up on air.");
    assert!(send(&mut e, Event::Second).is_empty());
    // The operator can still add one; with Auto active it returns to Live at zero.
    cmd(&mut e, Command::SetTimer { seconds: 1 });
    let fx = send(&mut e, Event::Second);
    assert_eq!(fx, vec![Effect::Countdown(Some(0)), Effect::Obs(ObsScene::Live), Effect::Scene(Scene::Live)]);
}

#[test]
fn flight_ended_and_lift_changed_together_show_board_then_coming_up() {
    let mut e = engine(true);
    e.rules.coming_up_min = 10;
    meet(&mut e, MeetEvent::LifterCalled);
    let (_, board) = timer_of(&meet(&mut e, MeetEvent::FlightEnded));
    let fx = meet(&mut e, MeetEvent::LiftChanged);
    assert!(fx.is_empty());
    assert_eq!(e.desk.scene, Scene::LiveBoard);
    let fx = send(&mut e, Event::Timer(board));
    assert_eq!(fx, vec![Effect::Obs(ObsScene::Live), Effect::Scene(Scene::ComingUp), Effect::Countdown(Some(600))]);
}

#[test]
fn session_ended_shows_results_then_thanks_and_stays() {
    let mut e = engine(true);
    let fx = meet(&mut e, MeetEvent::SessionEnded);
    assert_eq!(e.desk.scene, Scene::Results);
    let (secs, timer) = timer_of(&fx);
    assert_eq!(secs, 30);
    let fx = send(&mut e, Event::Timer(timer));
    assert_eq!(fx, vec![Effect::Obs(ObsScene::Live), Effect::Scene(Scene::Thanks)]);
    assert_eq!(e.desk.scene, Scene::Thanks);
    assert!(send(&mut e, Event::Second).is_empty());
}

#[test]
fn results_stay_when_auto_is_turned_off_before_their_time_is_up() {
    // Automation never puts a scene on air with Auto off: Thanks does not follow Results then.
    let mut e = engine(true);
    let (_, timer) = timer_of(&meet(&mut e, MeetEvent::SessionEnded));
    cmd(&mut e, Command::SetAuto(false));
    assert!(send(&mut e, Event::Timer(timer)).is_empty());
    assert_eq!(e.desk.scene, Scene::Results);
    // The next session's first call with Auto back on returns to Live.
    cmd(&mut e, Command::SetAuto(true));
    let fx = meet(&mut e, MeetEvent::LifterCalled);
    assert_eq!(fx, vec![Effect::Obs(ObsScene::Live), Effect::Scene(Scene::Live)]);
    assert_eq!(top(&e), "Next lifter called. Back to Live.");
}

#[test]
fn results_replace_a_leaderboard_and_beat_a_queued_replay() {
    let mut e = engine(true);
    meet(&mut e, MeetEvent::FlightEnded);
    meet(&mut e, MeetEvent::SessionEnded);
    assert_eq!(e.desk.scene, Scene::Results);

    let mut e = engine(true);
    let t = timer_of(&meet(&mut e, MeetEvent::Decision { good: true })).1;
    meet(&mut e, MeetEvent::FlightEnded);
    meet(&mut e, MeetEvent::SessionEnded);
    send(&mut e, Event::Timer(t));
    send(&mut e, Event::ReplaySaved);
    let fx = send(&mut e, Event::ReplayEnded);
    assert_eq!(e.desk.scene, Scene::Results);
    assert!(fx.contains(&Effect::Scene(Scene::Results)));
}

#[test]
fn scene_events_only_log_when_auto_is_off_paused_or_rule_off() {
    let mut e = engine(false);
    for ev in [MeetEvent::FlightEnded, MeetEvent::FlightStarted, MeetEvent::LiftChanged, MeetEvent::SessionEnded] {
        assert!(meet(&mut e, ev).is_empty());
    }
    assert_eq!(top(&e), "Session finished.");
    assert_eq!(e.desk.log.len(), 4);
    assert_eq!(e.desk.scene, Scene::Live);

    let mut e = engine(true);
    e.rules.leaderboard = false;
    assert!(meet(&mut e, MeetEvent::FlightEnded).is_empty());
    assert_eq!(top(&e), "Flight finished.");
    e.rules.flight_intro = false;
    e.rules.coming_up = false;
    e.rules.results = false;
    assert!(meet(&mut e, MeetEvent::FlightStarted).is_empty());
    assert!(meet(&mut e, MeetEvent::LiftChanged).is_empty());
    assert!(meet(&mut e, MeetEvent::SessionEnded).is_empty());

    let mut e = engine(true);
    cmd(&mut e, Command::PickScene(Scene::Starting));
    assert!(meet(&mut e, MeetEvent::FlightEnded).is_empty());
    assert_eq!(e.desk.scene, Scene::Starting);
}

#[test]
fn lifter_called_returns_to_live_and_resumes_auto() {
    let mut e = engine(true);
    cmd(&mut e, Command::PickScene(Scene::Starting));
    assert!(e.desk.auto_paused);
    let fx = meet(&mut e, MeetEvent::LifterCalled);
    assert_eq!(fx, vec![Effect::Obs(ObsScene::Live), Effect::Scene(Scene::Live)]);
    assert!(!e.desk.auto_paused);
    assert_eq!(e.desk.scene, Scene::Live);
    // Auto works again.
    assert_eq!(timer_of(&meet(&mut e, MeetEvent::Decision { good: true })).0, 4);
}

#[test]
fn lifter_called_ends_leaderboard_early_only_after_four_seconds_on_air() {
    let mut e = engine(true);
    meet(&mut e, MeetEvent::FlightEnded);
    for _ in 0..4 {
        send(&mut e, Event::Second);
    }
    assert!(meet(&mut e, MeetEvent::LifterCalled).is_empty(), "never less than 4 s on air");
    assert_eq!(e.desk.scene, Scene::LiveBoard);
    send(&mut e, Event::Second);
    let fx = meet(&mut e, MeetEvent::LifterCalled);
    assert_eq!(fx, vec![Effect::Obs(ObsScene::Live), Effect::Scene(Scene::Live)]);
}

#[test]
fn lifter_called_with_rule_off_or_auto_off_leaves_scene_alone() {
    let mut e = engine(false);
    cmd(&mut e, Command::PickScene(Scene::Results));
    assert!(meet(&mut e, MeetEvent::LifterCalled).is_empty());
    assert_eq!(e.desk.scene, Scene::Results);
    let mut e = engine(true);
    e.rules.new_lifter = false;
    cmd(&mut e, Command::PickScene(Scene::Results));
    assert!(meet(&mut e, MeetEvent::LifterCalled).is_empty());
    assert!(!e.desk.auto_paused);
    assert_eq!(e.desk.scene, Scene::Results);
}

#[test]
fn automation_does_nothing_during_a_break() {
    let mut e = engine(true);
    cmd(&mut e, Command::StartBreak { minutes: 5 });
    assert!(meet(&mut e, MeetEvent::Decision { good: true }).is_empty());
    assert!(meet(&mut e, MeetEvent::FlightEnded).is_empty());
    assert_eq!(e.desk.scene, Scene::Break);
    assert_eq!(e.desk.timer_left, Some(300));
}

#[test]
fn start_break_cancels_a_pending_replay() {
    let mut e = engine(true);
    let t = timer_of(&meet(&mut e, MeetEvent::Decision { good: true })).1;
    cmd(&mut e, Command::StartBreak { minutes: 5 });
    assert!(send(&mut e, Event::Timer(t)).is_empty());
    assert_eq!(e.desk.scene, Scene::Break);
}
