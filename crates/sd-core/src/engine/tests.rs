//! Commands, panic and break.

use sd_model::{Command, ObsScene, Panic, Rules, Scene};

use super::*;

pub(super) fn engine(auto: bool) -> Engine {
    let mut e = Engine::new(Rules::default());
    e.desk.auto = auto;
    e
}

pub(super) fn send(e: &mut Engine, ev: Event) -> Vec<Effect> {
    e.handle(ev, "12:41")
}

pub(super) fn cmd(e: &mut Engine, c: Command) -> Vec<Effect> {
    send(e, Event::Command(c))
}

pub(super) fn top(e: &Engine) -> &str {
    &e.desk.log[0].text
}

#[test]
fn new_uses_auto_on_start() {
    assert!(!Engine::new(Rules::default()).desk.auto);
    let rules = Rules { auto_on_start: true, ..Rules::default() };
    assert!(Engine::new(rules).desk.auto);
}

#[test]
fn set_auto_logs_and_clears_pause() {
    let mut e = engine(true);
    cmd(&mut e, Command::PickScene(Scene::Thanks));
    assert!(e.desk.auto_paused);
    cmd(&mut e, Command::SetAuto(false));
    assert!(!e.desk.auto && !e.desk.auto_paused);
    assert_eq!(top(&e), "Auto off.");
    assert_eq!(e.desk.log[0].time, "12:41");
    cmd(&mut e, Command::SetAuto(true));
    assert!(e.desk.auto);
    assert_eq!(top(&e), "Auto on.");
}

#[test]
fn pick_scene_by_hand_pauses_auto() {
    let mut e = engine(true);
    let fx = cmd(&mut e, Command::PickScene(Scene::LiveBoard));
    assert_eq!(fx, vec![Effect::Obs(ObsScene::Live), Effect::Scene(Scene::LiveBoard)]);
    assert_eq!(e.desk.scene, Scene::LiveBoard);
    assert!(e.desk.auto_paused);
    assert_eq!(top(&e), "Leaderboard on air by hand. Auto paused for this scene.");
}

#[test]
fn pick_live_or_auto_off_does_not_pause() {
    let mut e = engine(true);
    cmd(&mut e, Command::PickScene(Scene::Live));
    assert!(!e.desk.auto_paused);
    assert_eq!(top(&e), "Live on air by hand.");
    let mut e = engine(false);
    cmd(&mut e, Command::PickScene(Scene::Results));
    assert!(!e.desk.auto_paused);
    assert_eq!(top(&e), "Results on air by hand.");
}

#[test]
fn pick_break_and_replay_route_to_their_commands() {
    let mut e = engine(false);
    let fx = cmd(&mut e, Command::PickScene(Scene::Break));
    assert_eq!(e.desk.scene, Scene::Break);
    assert_eq!(e.desk.timer_left, None, "Break goes on air with no timer");
    assert_eq!(fx, vec![Effect::Obs(ObsScene::Live), Effect::Scene(Scene::Break), Effect::Countdown(None)]);
    assert_eq!(top(&e), "Break started. No timer.");
    assert!(send(&mut e, Event::Second).is_empty(), "nothing counts down");
    let mut e = engine(true);
    let fx = cmd(&mut e, Command::PickScene(Scene::Replay));
    assert_eq!(fx, vec![Effect::SaveReplay]);
    assert!(!e.desk.auto_paused);
}

#[test]
fn pick_scene_cancels_replay_and_break() {
    let mut e = engine(false);
    cmd(&mut e, Command::Replay);
    send(&mut e, Event::ReplaySaved);
    assert!(e.desk.replay);
    let fx = cmd(&mut e, Command::PickScene(Scene::Starting));
    assert_eq!(fx[0], Effect::StopReplay);
    assert!(!e.desk.replay);
    assert_eq!(e.desk.scene, Scene::Starting);
    cmd(&mut e, Command::StartBreak { minutes: 5 });
    cmd(&mut e, Command::PickScene(Scene::Live));
    assert_eq!(e.desk.timer_left, None);
}

#[test]
fn pick_coming_up_and_starting_go_on_air_with_no_timer() {
    for scene in [Scene::ComingUp, Scene::Starting] {
        let mut e = engine(false);
        let fx = cmd(&mut e, Command::PickScene(scene));
        assert_eq!(fx, vec![Effect::Obs(ObsScene::Live), Effect::Scene(scene), Effect::Countdown(None)], "{scene:?}");
        assert_eq!(e.desk.timer_left, None);
        assert!(send(&mut e, Event::Second).is_empty());
    }
    // Scenes without a timer slot send no countdown at all.
    let mut e = engine(false);
    assert_eq!(cmd(&mut e, Command::PickScene(Scene::Results)), vec![Effect::Obs(ObsScene::Live), Effect::Scene(Scene::Results)]);
}

#[test]
fn set_timer_only_on_a_timer_scene_and_clamped() {
    let mut e = engine(false);
    for scene in [Scene::Live, Scene::LiveBoard, Scene::Flight, Scene::Results, Scene::Thanks] {
        cmd(&mut e, Command::PickScene(scene));
        let n = e.desk.log.len();
        assert!(cmd(&mut e, Command::SetTimer { seconds: 600 }).is_empty(), "{scene:?}");
        assert_eq!(e.desk.timer_left, None);
        assert_eq!(e.desk.log.len(), n, "nothing logged on {scene:?}");
    }
    for scene in [Scene::Break, Scene::Starting, Scene::ComingUp] {
        cmd(&mut e, Command::PickScene(scene));
        assert_eq!(cmd(&mut e, Command::SetTimer { seconds: 600 }), vec![Effect::Countdown(Some(600))], "{scene:?}");
        assert_eq!(e.desk.timer_left, Some(600));
        assert_eq!(top(&e), "Timer set, 10 min.");
        assert_eq!(send(&mut e, Event::Second), vec![Effect::Countdown(Some(599))]);
    }
    assert_eq!(cmd(&mut e, Command::SetTimer { seconds: 0 }), vec![Effect::Countdown(Some(1))]);
    assert_eq!(top(&e), "Timer set, 1 s.");
    assert_eq!(cmd(&mut e, Command::SetTimer { seconds: u32::MAX }), vec![Effect::Countdown(Some(TIMER_MAX_S))]);
    assert_eq!(top(&e), "Timer set, 180 min.");
}

#[test]
fn clear_timer_removes_it_and_tells_the_overlay() {
    let mut e = engine(false);
    assert!(cmd(&mut e, Command::ClearTimer).is_empty(), "no timer, nothing to clear");
    cmd(&mut e, Command::PickScene(Scene::Starting));
    cmd(&mut e, Command::SetTimer { seconds: 300 });
    assert_eq!(cmd(&mut e, Command::ClearTimer), vec![Effect::Countdown(None)]);
    assert_eq!(e.desk.timer_left, None);
    assert_eq!(e.desk.scene, Scene::Starting, "the scene stays");
    assert_eq!(top(&e), "Timer removed.");
    assert!(send(&mut e, Event::Second).is_empty());
    assert!(cmd(&mut e, Command::ClearTimer).is_empty());
}

#[test]
fn leaving_a_timer_scene_clears_its_timer() {
    let mut e = engine(false);
    cmd(&mut e, Command::PickScene(Scene::Starting));
    cmd(&mut e, Command::SetTimer { seconds: 300 });
    cmd(&mut e, Command::PickScene(Scene::ComingUp));
    assert_eq!(e.desk.timer_left, None, "a new timer scene starts without one");
    cmd(&mut e, Command::SetTimer { seconds: 300 });
    cmd(&mut e, Command::PickScene(Scene::Live));
    assert_eq!(e.desk.timer_left, None);
    assert!(send(&mut e, Event::Second).is_empty());
}

#[test]
fn starting_soon_stays_on_air_when_its_timer_runs_out() {
    for auto in [true, false] {
        let mut e = engine(auto);
        cmd(&mut e, Command::PickScene(Scene::Starting));
        cmd(&mut e, Command::SetTimer { seconds: 2 });
        assert_eq!(send(&mut e, Event::Second), vec![Effect::Countdown(Some(1))]);
        assert_eq!(send(&mut e, Event::Second), vec![Effect::Countdown(Some(0)), Effect::Countdown(None)]);
        assert_eq!(e.desk.scene, Scene::Starting);
        assert_eq!(e.desk.timer_left, None);
        assert!(send(&mut e, Event::Second).is_empty());
    }
}

#[test]
fn coming_up_by_hand_keeps_the_scene_when_its_timer_runs_out() {
    // A Coming up picked by hand pauses Auto, so its timer only clears.
    for auto in [true, false] {
        let mut e = engine(auto);
        cmd(&mut e, Command::PickScene(Scene::ComingUp));
        cmd(&mut e, Command::SetTimer { seconds: 1 });
        assert_eq!(send(&mut e, Event::Second), vec![Effect::Countdown(Some(0)), Effect::Countdown(None)]);
        assert_eq!(e.desk.scene, Scene::ComingUp);
        assert_eq!(e.desk.timer_left, None);
    }
}

#[test]
fn replay_saves_plays_and_ends() {
    let mut e = engine(false);
    assert_eq!(cmd(&mut e, Command::Replay), vec![Effect::SaveReplay]);
    assert!(!e.desk.replay);
    let fx = send(&mut e, Event::ReplaySaved);
    assert_eq!(fx, vec![Effect::Obs(ObsScene::Replay), Effect::Scene(Scene::Replay)]);
    assert!(e.desk.replay);
    assert_eq!(e.desk.scene, Scene::Replay);
    assert_eq!(top(&e), "Replay on air.");
    let fx = send(&mut e, Event::ReplayEnded);
    assert_eq!(fx, vec![Effect::Obs(ObsScene::Live), Effect::Scene(Scene::Live)]);
    assert!(!e.desk.replay);
    assert_eq!(e.desk.scene, Scene::Live);
    assert_eq!(top(&e), "Replay ended. Back to Live.");
}

#[test]
fn replay_failure_stays_on_live() {
    let mut e = engine(false);
    cmd(&mut e, Command::Replay);
    let fx = send(&mut e, Event::ReplayFailed);
    assert!(fx.is_empty());
    assert_eq!(top(&e), "Replay did not save.");
    assert_eq!(e.desk.scene, Scene::Live);
    // The next press tries again.
    assert_eq!(cmd(&mut e, Command::Replay), vec![Effect::SaveReplay]);
}

#[test]
fn replay_pressed_again_while_playing_cancels() {
    let mut e = engine(false);
    cmd(&mut e, Command::Replay);
    send(&mut e, Event::ReplaySaved);
    let fx = cmd(&mut e, Command::Replay);
    assert_eq!(fx, vec![Effect::StopReplay, Effect::Obs(ObsScene::Live), Effect::Scene(Scene::Live)]);
    assert!(!e.desk.replay);
    assert_eq!(top(&e), "Replay cancelled. Back to Live.");
    // A late ReplayEnded for the cancelled clip changes nothing.
    let n = e.desk.log.len();
    assert!(send(&mut e, Event::ReplayEnded).is_empty());
    assert_eq!(e.desk.log.len(), n);
}

#[test]
fn replay_pressed_while_saving_is_ignored_and_stray_results_are_ignored() {
    let mut e = engine(false);
    assert!(send(&mut e, Event::ReplaySaved).is_empty());
    assert!(send(&mut e, Event::ReplayFailed).is_empty());
    cmd(&mut e, Command::Replay);
    assert!(cmd(&mut e, Command::Replay).is_empty());
}

#[test]
fn toggle_graphics() {
    let mut e = engine(false);
    assert_eq!(cmd(&mut e, Command::ToggleGraphics), vec![Effect::Graphics(false)]);
    assert!(!e.desk.graphics);
    assert_eq!(top(&e), "Graphics hidden. Camera stays on air.");
    assert_eq!(cmd(&mut e, Command::ToggleGraphics), vec![Effect::Graphics(true)]);
    assert_eq!(top(&e), "Graphics back on.");
}

#[test]
fn break_counts_down_and_ends_at_zero() {
    let mut e = engine(false);
    let fx = cmd(&mut e, Command::StartBreak { minutes: 1 });
    assert_eq!(fx, vec![Effect::Obs(ObsScene::Live), Effect::Scene(Scene::Break), Effect::Countdown(Some(60))]);
    assert_eq!(e.desk.scene, Scene::Break);
    assert_eq!(send(&mut e, Event::Second), vec![Effect::Countdown(Some(59))]);
    assert_eq!(e.desk.timer_left, Some(59));
    for _ in 0..58 {
        send(&mut e, Event::Second);
    }
    assert_eq!(e.desk.timer_left, Some(1));
    let fx = send(&mut e, Event::Second);
    assert_eq!(
        fx,
        vec![Effect::Countdown(Some(0)), Effect::Obs(ObsScene::Live), Effect::Scene(Scene::Live)]
    );
    assert_eq!(e.desk.timer_left, None);
    assert_eq!(e.desk.scene, Scene::Live);
    assert_eq!(top(&e), "Break over. Back to Live.");
    assert!(send(&mut e, Event::Second).is_empty());
}

#[test]
fn adjust_timer_never_goes_below_one_second() {
    let mut e = engine(false);
    assert!(cmd(&mut e, Command::AdjustTimer { minutes: 1 }).is_empty());
    cmd(&mut e, Command::PickScene(Scene::Break));
    assert!(cmd(&mut e, Command::AdjustTimer { minutes: 1 }).is_empty(), "a break with no timer has nothing to adjust");
    cmd(&mut e, Command::StartBreak { minutes: 5 });
    assert!(cmd(&mut e, Command::AdjustTimer { minutes: 0 }).is_empty());
    assert_eq!(cmd(&mut e, Command::AdjustTimer { minutes: 1 }), vec![Effect::Countdown(Some(360))]);
    assert_eq!(top(&e), "Timer plus 1 min.");
    assert_eq!(cmd(&mut e, Command::AdjustTimer { minutes: -2 }), vec![Effect::Countdown(Some(240))]);
    assert_eq!(top(&e), "Timer minus 2 min.");
    assert_eq!(cmd(&mut e, Command::AdjustTimer { minutes: -60 }), vec![Effect::Countdown(Some(1))]);
    assert_eq!(e.desk.timer_left, Some(1));
    assert_eq!(cmd(&mut e, Command::AdjustTimer { minutes: i32::MIN }), vec![Effect::Countdown(Some(1))]);
    assert_eq!(cmd(&mut e, Command::AdjustTimer { minutes: i32::MAX }), vec![Effect::Countdown(Some(TIMER_MAX_S))]);
    // The same on Starting soon.
    cmd(&mut e, Command::PickScene(Scene::Starting));
    cmd(&mut e, Command::SetTimer { seconds: 120 });
    assert_eq!(cmd(&mut e, Command::AdjustTimer { minutes: -1 }), vec![Effect::Countdown(Some(60))]);
}

#[test]
fn a_break_with_no_timer_is_still_a_break() {
    let mut e = engine(true);
    cmd(&mut e, Command::PickScene(Scene::Break));
    assert!(e.on_break());
    assert!(!e.auto_active(), "Auto does nothing during a break");
    assert!(send(&mut e, Event::Meet(MeetEvent::Decision { good: true })).is_empty());
    assert!(cmd(&mut e, Command::Replay).is_empty());
    assert_eq!(top(&e), "Replay not started. A break is running.");
    // A timer can be added, and it ends the break at zero.
    assert_eq!(cmd(&mut e, Command::SetTimer { seconds: 1 }), vec![Effect::Countdown(Some(1))]);
    assert_eq!(send(&mut e, Event::Second), vec![Effect::Countdown(Some(0)), Effect::Obs(ObsScene::Live), Effect::Scene(Scene::Live)]);
    assert_eq!(top(&e), "Break over. Back to Live.");
    // End break works without a timer too.
    cmd(&mut e, Command::PickScene(Scene::Break));
    assert_eq!(cmd(&mut e, Command::EndBreak), vec![Effect::Obs(ObsScene::Live), Effect::Scene(Scene::Live)]);
    assert!(!e.on_break());
}

#[test]
fn start_break_zero_is_a_break_with_no_timer() {
    let mut e = engine(false);
    let fx = cmd(&mut e, Command::StartBreak { minutes: 0 });
    assert_eq!(fx, vec![Effect::Obs(ObsScene::Live), Effect::Scene(Scene::Break), Effect::Countdown(None)]);
    assert_eq!(e.desk.timer_left, None);
    cmd(&mut e, Command::StartBreak { minutes: 15 });
    assert_eq!(e.desk.timer_left, Some(900));
    assert_eq!(top(&e), "Break started. 15 min.");
}

#[test]
fn end_break_command_returns_to_live() {
    let mut e = engine(false);
    assert!(cmd(&mut e, Command::EndBreak).is_empty());
    cmd(&mut e, Command::StartBreak { minutes: 5 });
    let fx = cmd(&mut e, Command::EndBreak);
    assert_eq!(fx, vec![Effect::Obs(ObsScene::Live), Effect::Scene(Scene::Live)]);
    assert_eq!(e.desk.timer_left, None);
    assert_eq!(top(&e), "Break ended. Back to Live.");
}

#[test]
fn lifter_called_ends_break_with_auto_on_or_off_timer_or_not() {
    for (auto, minutes) in [(true, 5), (false, 5), (true, 0), (false, 0)] {
        let mut e = engine(auto);
        cmd(&mut e, Command::StartBreak { minutes });
        let fx = send(&mut e, Event::Meet(MeetEvent::LifterCalled));
        assert_eq!(fx, vec![Effect::Obs(ObsScene::Live), Effect::Scene(Scene::Live)]);
        assert_eq!(e.desk.timer_left, None);
        assert_eq!(e.desk.scene, Scene::Live);
        assert_eq!(top(&e), "Break ended. Next lifter called. Back to Live.");
        assert!(send(&mut e, Event::Second).is_empty());
    }
}

#[test]
fn replay_refused_during_break() {
    let mut e = engine(false);
    cmd(&mut e, Command::StartBreak { minutes: 5 });
    assert!(cmd(&mut e, Command::Replay).is_empty());
    assert_eq!(e.desk.timer_left, Some(300));
}

// ---------------------------------------------------------------- panic

#[test]
fn panic_first_effect_is_obs_safe_and_state_is_reset() {
    let mut e = engine(true);
    cmd(&mut e, Command::StartBreak { minutes: 5 });
    let fx = cmd(&mut e, Command::Panic);
    assert_eq!(fx[0], Effect::Obs(ObsScene::Safe));
    assert_eq!(fx, vec![Effect::Obs(ObsScene::Safe), Effect::Graphics(false), Effect::MuteVenueMic(true)]);
    assert_eq!(e.desk.panic, Panic::On);
    assert!(!e.desk.auto && !e.desk.auto_paused && !e.desk.graphics && !e.desk.replay);
    assert_eq!(e.desk.timer_left, None);
    assert_eq!(top(&e), "Panic. Back shortly slate on air. Auto off.");
}

#[test]
fn panic_stops_a_playing_replay() {
    let mut e = engine(false);
    cmd(&mut e, Command::Replay);
    send(&mut e, Event::ReplaySaved);
    let fx = cmd(&mut e, Command::Panic);
    assert_eq!(fx[0], Effect::Obs(ObsScene::Safe));
    assert!(fx.contains(&Effect::StopReplay));
    assert!(!e.desk.replay);
    assert!(send(&mut e, Event::ReplayEnded).is_empty());
}

#[test]
fn panic_locks_out_every_other_command() {
    let mut e = engine(false);
    cmd(&mut e, Command::Panic);
    let log_len = e.desk.log.len();
    let before = e.desk.clone();
    for c in [
        Command::SetAuto(true),
        Command::PickScene(Scene::Results),
        Command::PickScene(Scene::Break),
        Command::PickScene(Scene::Replay),
        Command::Replay,
        Command::ToggleGraphics,
        Command::StartBreak { minutes: 5 },
        Command::AdjustTimer { minutes: 1 },
        Command::EndBreak,
        Command::SetTimer { seconds: 600 },
        Command::ClearTimer,
        Command::Panic,
        Command::ConfirmReturn,
        Command::CancelReturn,
    ] {
        assert!(cmd(&mut e, c).is_empty(), "{c:?}");
    }
    assert_eq!(e.desk, before);
    assert_eq!(e.desk.log.len(), log_len);
}

#[test]
fn panic_blocks_meet_events_timers_and_seconds() {
    let mut e = engine(true);
    send(&mut e, Event::Meet(MeetEvent::Decision { good: true }));
    cmd(&mut e, Command::Panic);
    let scene = e.desk.scene;
    for ev in [
        Event::Meet(MeetEvent::LifterCalled),
        Event::Meet(MeetEvent::ClockStarted),
        Event::Meet(MeetEvent::FlightEnded),
        Event::Meet(MeetEvent::FlightStarted),
        Event::Meet(MeetEvent::LiftChanged),
        Event::Meet(MeetEvent::SessionEnded),
        Event::Timer(Timer::ReplayDue(1)),
        Event::Timer(Timer::SceneEnd(e.seq)),
        Event::ReplaySaved,
        Event::ReplayEnded,
        Event::Second,
    ] {
        assert!(send(&mut e, ev.clone()).is_empty(), "{ev:?}");
    }
    assert!(send(&mut e, Event::Meet(MeetEvent::Decision { good: false })).is_empty());
    assert_eq!(top(&e), "No lift.");
    assert_eq!(e.desk.scene, scene);
    assert_eq!(e.desk.panic, Panic::On);
}

#[test]
fn replay_due_before_panic_never_fires_after_it() {
    let mut e = engine(true);
    let fx = send(&mut e, Event::Meet(MeetEvent::Decision { good: true }));
    let Effect::After { timer, .. } = fx[0] else { panic!("no timer") };
    cmd(&mut e, Command::Panic);
    assert!(send(&mut e, Event::Timer(timer)).is_empty());
    // Even after returning to live (auto stays off), the old timer does nothing.
    cmd(&mut e, Command::ReturnToLive);
    cmd(&mut e, Command::ConfirmReturn);
    cmd(&mut e, Command::SetAuto(true));
    assert!(send(&mut e, Event::Timer(timer)).is_empty());
}

#[test]
fn return_to_live_needs_two_presses() {
    let mut e = engine(true);
    assert!(cmd(&mut e, Command::ReturnToLive).is_empty());
    assert!(cmd(&mut e, Command::ConfirmReturn).is_empty());
    cmd(&mut e, Command::Panic);
    assert!(cmd(&mut e, Command::ConfirmReturn).is_empty());
    assert_eq!(e.desk.panic, Panic::On);
    assert!(cmd(&mut e, Command::ReturnToLive).is_empty());
    assert_eq!(e.desk.panic, Panic::Confirming);
    assert!(cmd(&mut e, Command::CancelReturn).is_empty());
    assert_eq!(e.desk.panic, Panic::On);
    cmd(&mut e, Command::ReturnToLive);
    let fx = cmd(&mut e, Command::ConfirmReturn);
    assert_eq!(
        fx,
        vec![
            Effect::Obs(ObsScene::Live),
            Effect::Scene(Scene::Live),
            Effect::Graphics(true),
            Effect::MuteVenueMic(false)
        ]
    );
    assert_eq!(e.desk.panic, Panic::Off);
    assert_eq!(e.desk.scene, Scene::Live);
    assert!(e.desk.graphics);
    assert!(!e.desk.auto, "auto stays off");
    // The desk works again.
    assert_eq!(cmd(&mut e, Command::ToggleGraphics), vec![Effect::Graphics(false)]);
}

#[test]
fn while_confirming_other_commands_are_still_ignored() {
    let mut e = engine(false);
    cmd(&mut e, Command::Panic);
    cmd(&mut e, Command::ReturnToLive);
    assert!(cmd(&mut e, Command::PickScene(Scene::Live)).is_empty());
    assert_eq!(e.desk.panic, Panic::Confirming);
}

#[test]
fn log_is_newest_first_and_capped() {
    let mut e = engine(false);
    for i in 0..250 {
        cmd(&mut e, Command::SetAuto(i % 2 == 0));
    }
    assert_eq!(e.desk.log.len(), LOG_CAP);
    assert_eq!(top(&e), "Auto off.");
    cmd(&mut e, Command::Panic);
    assert_eq!(top(&e), "Panic. Back shortly slate on air. Auto off.");
    assert_eq!(e.desk.log.len(), LOG_CAP);
}

#[test]
fn data_lost_and_back() {
    let mut e = engine(false);
    assert_eq!(send(&mut e, Event::DataLost), vec![Effect::LifterData(false)]);
    assert_eq!(top(&e), "No LiftingCast data for 20 s. Lifter graphics hidden.");
    assert_eq!(send(&mut e, Event::DataBack), vec![Effect::LifterData(true)]);
    assert_eq!(top(&e), "LiftingCast data is back.");
    e.rules.stale_s = 45;
    send(&mut e, Event::DataLost);
    assert_eq!(top(&e), "No LiftingCast data for 45 s. Lifter graphics hidden.");
}

#[test]
fn data_lost_ignored_when_rule_off() {
    let mut e = engine(true);
    e.rules.stale = false;
    assert!(send(&mut e, Event::DataLost).is_empty());
    assert!(send(&mut e, Event::DataBack).is_empty());
    assert!(e.desk.log.is_empty());
}
