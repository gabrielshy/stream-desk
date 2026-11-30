//! The replay grace period after a clock start.

use sd_model::{Command, Panic};

use super::tests::{cmd, engine, send, top};
use super::*;

fn meet(e: &mut Engine, ev: MeetEvent) -> Vec<Effect> {
    send(e, Event::Meet(ev))
}

fn after(fx: &[Effect], want: fn(&Timer) -> bool) -> (u32, Timer) {
    fx.iter()
        .find_map(|f| match f {
            Effect::After { secs, timer } if want(timer) => Some((*secs, *timer)),
            _ => None,
        })
        .expect("an After effect")
}

fn is_cutoff(t: &Timer) -> bool {
    matches!(t, Timer::ReplayCutoff(_))
}

fn is_due(t: &Timer) -> bool {
    matches!(t, Timer::ReplayDue(_))
}

/// Replay playing under a pending cutoff; returns the engine and the cutoff timer.
fn playing_with_cutoff() -> (Engine, Timer) {
    let mut e = engine(true);
    let due = after(&meet(&mut e, MeetEvent::Decision { good: true }), is_due).1;
    send(&mut e, Event::Timer(due));
    send(&mut e, Event::ReplaySaved);
    let fx = meet(&mut e, MeetEvent::ClockStarted);
    (e, after(&fx, is_cutoff).1)
}

#[test]
fn queued_replay_still_starts_after_a_clock_start_and_plays() {
    let mut e = engine(true);
    let due = after(&meet(&mut e, MeetEvent::Decision { good: true }), is_due).1;
    let fx = meet(&mut e, MeetEvent::ClockStarted);
    assert_eq!(after(&fx, is_cutoff).0, 15);
    assert_eq!(send(&mut e, Event::Timer(due)), vec![Effect::SaveReplay]);
    send(&mut e, Event::ReplaySaved);
    assert!(e.desk.replay);
}

#[test]
fn playing_replay_is_cut_only_when_the_cutoff_fires() {
    let (mut e, cutoff) = playing_with_cutoff();
    assert!(e.desk.replay);
    assert_eq!(e.desk.scene, Scene::Replay);
    let fx = send(&mut e, Event::Timer(cutoff));
    assert_eq!(fx[0], Effect::StopReplay);
    assert_eq!(e.desk.scene, Scene::Live);
    assert!(!e.desk.replay);
    assert_eq!(top(&e), "Replay cut. The lifter's clock has been running 15 s. Back to Live.");
    assert!(send(&mut e, Event::ReplayEnded).is_empty());
}

#[test]
fn saving_replay_is_dropped_at_the_cutoff() {
    let mut e = engine(true);
    let due = after(&meet(&mut e, MeetEvent::Decision { good: true }), is_due).1;
    send(&mut e, Event::Timer(due));
    let cutoff = after(&meet(&mut e, MeetEvent::ClockStarted), is_cutoff).1;
    assert!(e.saving);
    send(&mut e, Event::Timer(cutoff));
    assert!(!e.saving);
    assert_eq!(top(&e), "Replay dropped. The lifter's clock has been running 15 s.");
    assert!(send(&mut e, Event::ReplaySaved).is_empty());
}

#[test]
fn replay_that_ended_first_leaves_the_cutoff_harmless() {
    let (mut e, cutoff) = playing_with_cutoff();
    send(&mut e, Event::ReplayEnded);
    let log = e.desk.log.len();
    assert!(send(&mut e, Event::Timer(cutoff)).is_empty());
    assert_eq!(e.desk.log.len(), log);
    assert_eq!(e.desk.scene, Scene::Live);
}

#[test]
fn grace_zero_is_the_old_immediate_behaviour() {
    // Queued.
    let mut e = engine(true);
    e.rules.replay_grace_s = 0;
    e.rules.board_on_good = false;
    let due = after(&meet(&mut e, MeetEvent::Decision { good: true }), is_due).1;
    assert!(meet(&mut e, MeetEvent::ClockStarted).is_empty());
    assert!(send(&mut e, Event::Timer(due)).is_empty());
    // Saving.
    let mut e = engine(true);
    e.rules.replay_grace_s = 0;
    e.rules.board_on_good = false;
    let due = after(&meet(&mut e, MeetEvent::Decision { good: true }), is_due).1;
    send(&mut e, Event::Timer(due));
    assert!(meet(&mut e, MeetEvent::ClockStarted).is_empty());
    assert_eq!(top(&e), "Clock started. Replay skipped.");
    // Playing.
    let mut e = engine(true);
    e.rules.replay_grace_s = 0;
    cmd(&mut e, Command::Replay);
    send(&mut e, Event::ReplaySaved);
    let fx = meet(&mut e, MeetEvent::ClockStarted);
    assert_eq!(fx[0], Effect::StopReplay);
    assert!(!fx.iter().any(|f| matches!(f, Effect::After { .. })));
    assert_eq!(top(&e), "Clock started. Replay cut. Back to Live.");
}

#[test]
fn a_second_clock_start_replaces_the_first_cutoff() {
    let (mut e, first) = playing_with_cutoff();
    let second = after(&meet(&mut e, MeetEvent::ClockStarted), is_cutoff).1;
    assert_ne!(first, second);
    assert!(send(&mut e, Event::Timer(first)).is_empty());
    assert!(e.desk.replay);
    assert_eq!(send(&mut e, Event::Timer(second))[0], Effect::StopReplay);
}

#[test]
fn manual_replay_while_the_clock_runs_gets_its_own_cutoff() {
    let mut e = engine(true);
    meet(&mut e, MeetEvent::ClockStarted);
    let fx = cmd(&mut e, Command::Replay);
    assert_eq!(fx[0], Effect::SaveReplay);
    let cutoff = after(&fx, is_cutoff).1;
    send(&mut e, Event::ReplaySaved);
    assert!(e.desk.replay);
    assert_eq!(send(&mut e, Event::Timer(cutoff))[0], Effect::StopReplay);
    // Without a running clock there is no cutoff.
    let mut e = engine(true);
    assert_eq!(cmd(&mut e, Command::Replay), vec![Effect::SaveReplay]);
}

#[test]
fn panic_makes_a_pending_cutoff_do_nothing() {
    let (mut e, cutoff) = playing_with_cutoff();
    cmd(&mut e, Command::Panic);
    assert!(send(&mut e, Event::Timer(cutoff)).is_empty());
    cmd(&mut e, Command::ReturnToLive);
    cmd(&mut e, Command::ConfirmReturn);
    assert_eq!(e.desk.panic, Panic::Off);
    assert!(send(&mut e, Event::Timer(cutoff)).is_empty());
}

#[test]
fn a_due_replay_after_the_cutoff_has_fired_is_skipped() {
    let mut e = engine(true);
    e.rules.replay_delay_s = 30;
    let due = after(&meet(&mut e, MeetEvent::Decision { good: true }), is_due).1;
    let cutoff = after(&meet(&mut e, MeetEvent::ClockStarted), is_cutoff).1;
    assert!(send(&mut e, Event::Timer(cutoff)).is_empty());
    assert!(send(&mut e, Event::Timer(due)).is_empty());
    assert_eq!(top(&e), "Replay skipped. The lifter's clock is running.");
    assert!(!e.saving);
}

#[test]
fn clock_start_keeps_a_queued_leaderboard_behind_a_pending_replay() {
    let mut e = engine(true);
    meet(&mut e, MeetEvent::Decision { good: true });
    meet(&mut e, MeetEvent::FlightEnded);
    meet(&mut e, MeetEvent::ClockStarted);
    assert_eq!(e.queue, [Scene::LiveBoard]);
    assert_eq!(e.desk.scene, Scene::Live);
}
