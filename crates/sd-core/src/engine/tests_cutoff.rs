//! The cut-off for automated scenes under a running clock, the break timer taking over from
//! Automation's scenes, and a lift change with a flight change.

use sd_model::{Command, MeetState, ObsScene, Scene};

use super::tests::{cmd, engine, send, top};
use super::*;
use crate::diff::diff;

/// The engine on a virtual clock: `After` timers fire when due, `Event::Second` every second.
struct Run {
    e: Engine,
    t: u32,
    timers: Vec<(u32, Timer)>,
    /// (time, scene) for every scene change.
    scenes: Vec<(u32, Scene)>,
}

impl Run {
    fn new() -> Run {
        Run { e: engine(true), t: 0, timers: Vec::new(), scenes: Vec::new() }
    }

    fn send(&mut self, ev: Event) -> Vec<Effect> {
        let fx = send(&mut self.e, ev);
        for f in &fx {
            match f {
                Effect::After { secs, timer } => self.timers.push((self.t + secs, *timer)),
                Effect::Scene(s) => self.scenes.push((self.t, *s)),
                _ => {}
            }
        }
        fx
    }

    fn meet(&mut self, ev: MeetEvent) -> Vec<Effect> {
        self.send(Event::Meet(ev))
    }

    /// Runs the clock to `t`: due timers first, then the second, each second.
    fn until(&mut self, t: u32) {
        while self.t < t {
            self.t += 1;
            let due: Vec<Timer> = self.timers.iter().filter(|(at, _)| *at == self.t).map(|(_, timer)| *timer).collect();
            for timer in due {
                self.send(Event::Timer(timer));
            }
            self.send(Event::Second);
        }
    }

    /// How long each change to `scene` stayed on air (until the next change, or now).
    fn air(&self, scene: Scene) -> Vec<(u32, u32)> {
        self.scenes
            .iter()
            .enumerate()
            .filter(|(_, (_, s))| *s == scene)
            .map(|(i, (at, _))| (*at, self.scenes.get(i + 1).map_or(self.t, |n| n.0) - at))
            .collect()
    }

    fn logged(&self, text: &str) -> usize {
        self.e.desk.log.iter().filter(|l| l.text.contains(text)).count()
    }
}

/// The last attempt of a flight: clock at 0, decision at 30, next flight's first lifter called at
/// 31, and the replay saved and playing (11 s) from 35.
fn end_of_flight(next_clock_at: u32) -> Run {
    let mut r = Run::new();
    r.e.rules.board_on_good = false;
    r.meet(MeetEvent::ClockStarted);
    r.until(30);
    r.meet(MeetEvent::Decision { good: true });
    r.meet(MeetEvent::FlightEnded);
    r.until(31);
    r.meet(MeetEvent::LifterCalled);
    r.meet(MeetEvent::FlightStarted);
    assert_eq!(top(&r.e), "New flight started. Flight intro after the replay.");
    assert_eq!(r.e.queue, [Scene::LiveBoard, Scene::Flight]);
    r.until(35);
    r.send(Event::ReplaySaved);
    assert_eq!(r.e.desk.scene, Scene::Replay);
    r.until(next_clock_at);
    r.meet(MeetEvent::ClockStarted);
    r
}

#[test]
fn flight_intro_queued_behind_a_replay_shows_and_is_off_by_the_cutoff() {
    // Next clock 9 s after the call (at 40): the cut-off is at 55.
    let mut r = end_of_flight(40);
    r.until(46);
    r.send(Event::ReplayEnded);
    assert_eq!(r.e.desk.scene, Scene::Flight);
    assert_eq!(top(&r.e), "Replay ended. Leaderboard skipped. No time for both before the lifter's lift; the flight intro goes first. Flight intro on air for 15 s.");
    r.until(60);
    assert_eq!(r.air(Scene::Flight), [(46, 9)], "shown at least 4 s, off at the cut-off");
    assert_eq!(r.e.desk.scene, Scene::Live);
    assert!(r.air(Scene::LiveBoard).is_empty());
    assert_eq!(top(&r.e), "Flight intro off. The lifter's clock has been running 15 s. Back to Live.");
}

#[test]
fn queued_scenes_with_too_little_time_left_are_dropped_and_logged_once() {
    // Next clock at 35: the replay ends 12 s into that clock, 3 s before the cut-off, so neither
    // queued scene is shown.
    let mut r = end_of_flight(35);
    r.until(47);
    r.send(Event::ReplayEnded);
    assert_eq!(r.e.desk.scene, Scene::Live);
    assert_eq!(top(&r.e), "Replay ended. Leaderboard and Flight intro skipped. Less than 4 s left before the lifter's clock reaches 15 s. Back to Live.");
    r.until(60);
    assert_eq!(r.logged("skipped"), 1);
    assert!(r.air(Scene::Flight).is_empty() && r.air(Scene::LiveBoard).is_empty());
}

#[test]
fn queued_scenes_still_waiting_at_the_cutoff_are_dropped_with_one_line() {
    let mut r = end_of_flight(40);
    // The replay plays past the cut-off: it is cut, the queue is dropped.
    r.until(55);
    assert_eq!(r.e.desk.scene, Scene::Live);
    assert!(r.e.queue.is_empty());
    assert_eq!(top(&r.e), "Leaderboard and Flight intro skipped. Less than 4 s left before the lifter's clock reaches 15 s.");
    assert_eq!(r.logged("skipped"), 1);
}

#[test]
fn a_leaderboard_alone_shows_from_the_queue_until_the_cutoff() {
    let mut r = Run::new();
    r.e.rules.board_on_good = false;
    r.meet(MeetEvent::Decision { good: true });
    r.meet(MeetEvent::FlightEnded);
    r.until(4);
    r.send(Event::ReplaySaved);
    r.until(10);
    r.meet(MeetEvent::ClockStarted);
    r.until(15);
    r.send(Event::ReplayEnded);
    assert_eq!(r.e.desk.scene, Scene::LiveBoard);
    r.until(40);
    assert_eq!(r.air(Scene::LiveBoard), [(15, 10)]);
}

#[test]
fn lift_change_with_flight_change_shows_coming_up_then_the_intro_at_the_clock() {
    let mut r = Run::new();
    // `diff` sends these in this order for one update.
    r.meet(MeetEvent::LifterCalled);
    r.meet(MeetEvent::LiftChanged);
    r.meet(MeetEvent::FlightStarted);
    assert_eq!(r.scenes, [(0, Scene::ComingUp)], "no flight intro for an instant");
    assert_eq!(top(&r.e), "New flight started. Flight intro after Coming up.");
    r.until(12);
    let fx = r.meet(MeetEvent::ClockStarted);
    assert_eq!(fx[..2], [Effect::Obs(ObsScene::Live), Effect::Scene(Scene::Flight)]);
    assert_eq!(top(&r.e), "Clock started. Flight intro on air for 15 s.");
    r.until(40);
    assert_eq!(r.air(Scene::Flight), [(12, 15)]);
    assert_eq!(r.e.desk.scene, Scene::Live);

    // Behind a replay both wait, Coming up first.
    let mut r = Run::new();
    r.meet(MeetEvent::Decision { good: true });
    r.meet(MeetEvent::LifterCalled);
    r.meet(MeetEvent::LiftChanged);
    r.meet(MeetEvent::FlightStarted);
    assert_eq!(r.e.queue, [Scene::ComingUp, Scene::Flight]);
}

#[test]
fn break_timer_while_automations_coming_up_is_on_air_takes_it_over() {
    let mut r = Run::new();
    r.meet(MeetEvent::LiftChanged);
    r.until(40);
    let fx = r.send(Event::BreakTimer(Some(600)));
    assert_eq!(fx, [Effect::Countdown(Some(600))], "no scene change, the countdown follows");
    assert_eq!(top(&r.e), "LiftingCast break timer started, 10 min. Coming up shows the countdown.");
    assert!(r.send(Event::Second).is_empty());
    assert_eq!(r.send(Event::BreakTimer(Some(599))), [Effect::Countdown(Some(599))]);
    assert_eq!(r.send(Event::BreakTimer(None)), [Effect::Countdown(None)]);
    assert_eq!(r.e.desk.scene, Scene::ComingUp);
    r.meet(MeetEvent::ClockStarted);
    assert_eq!(r.e.desk.scene, Scene::Live);
}

#[test]
fn break_timer_while_a_leaderboard_is_on_air_puts_coming_up_on() {
    let mut r = Run::new();
    r.meet(MeetEvent::FlightEnded);
    let fx = r.send(Event::BreakTimer(Some(600)));
    assert_eq!(fx, [Effect::Obs(ObsScene::Live), Effect::Scene(Scene::ComingUp), Effect::Countdown(Some(600))]);
    assert_eq!(top(&r.e), "LiftingCast break timer started, 10 min. Coming up on air.");
    // The leaderboard's own end no longer changes anything.
    r.until(20);
    assert_eq!(r.e.desk.scene, Scene::ComingUp);
}

#[test]
fn break_timer_never_takes_over_a_scene_the_operator_picked() {
    // Hand-picked with Auto paused.
    let mut e = engine(true);
    cmd(&mut e, Command::PickScene(Scene::LiveBoard));
    assert!(send(&mut e, Event::BreakTimer(Some(600))).is_empty());
    assert_eq!(top(&e), "LiftingCast break timer started, 10 min.");
    // Hand-picked, and the pause already cleared by a call.
    let mut e = engine(true);
    cmd(&mut e, Command::PickScene(Scene::Flight));
    send(&mut e, Event::Meet(MeetEvent::LifterCalled));
    assert!(e.auto_active());
    assert!(send(&mut e, Event::BreakTimer(Some(600))).is_empty());
    assert_eq!(e.desk.scene, Scene::Flight);
    // Starting soon and Thanks are never taken over, even when Automation put Thanks on.
    let mut e = engine(true);
    send(&mut e, Event::Meet(MeetEvent::SessionEnded));
    let end = e.seq;
    send(&mut e, Event::Timer(Timer::SceneEnd(end)));
    assert_eq!(e.desk.scene, Scene::Thanks);
    assert!(send(&mut e, Event::BreakTimer(Some(600))).is_empty());
}

#[test]
fn break_timer_during_a_replay_takes_over_when_the_replay_ends() {
    let mut e = engine(true);
    cmd(&mut e, Command::Replay);
    send(&mut e, Event::ReplaySaved);
    assert!(send(&mut e, Event::BreakTimer(Some(600))).is_empty());
    assert_eq!(top(&e), "LiftingCast break timer started, 10 min. Coming up after the replay.");
    send(&mut e, Event::BreakTimer(Some(590)));
    let fx = send(&mut e, Event::ReplayEnded);
    assert_eq!(fx, [Effect::Obs(ObsScene::Live), Effect::Scene(Scene::ComingUp), Effect::Countdown(Some(590))]);
    assert_eq!(top(&e), "Replay ended. LiftingCast break timer running. Coming up on air.");
    assert_eq!(send(&mut e, Event::BreakTimer(Some(589))), [Effect::Countdown(Some(589))]);
    // A clock start during the replay ends the wait.
    let mut e = engine(true);
    cmd(&mut e, Command::Replay);
    send(&mut e, Event::ReplaySaved);
    send(&mut e, Event::BreakTimer(Some(600)));
    send(&mut e, Event::Meet(MeetEvent::ClockStarted));
    send(&mut e, Event::ReplayEnded);
    assert_eq!(e.desk.scene, Scene::Live);
}

#[test]
fn a_clock_restart_under_a_running_clock_rearms_the_cutoff() {
    // The scorer changes the current attempt while LiftingCast's clock stays started.
    let mut a = MeetState::sample();
    a.clock = Some(40);
    let mut b = a.clone();
    b.attempt = 3;
    b.clock = Some(60);
    let mut e = engine(true);
    cmd(&mut e, Command::Replay);
    send(&mut e, Event::ReplaySaved);
    let mut cutoffs = Vec::new();
    for ev in diff(Some(&MeetState { clock: None, ..a.clone() }), &a).into_iter().chain(diff(Some(&a), &b)) {
        for f in send(&mut e, Event::Meet(ev)) {
            if let Effect::After { timer: t @ Timer::ReplayCutoff(_), .. } = f {
                cutoffs.push(t);
            }
        }
    }
    assert_eq!(cutoffs.len(), 2, "one per clock start");
    assert!(send(&mut e, Event::Timer(cutoffs[0])).is_empty(), "the first is stale");
    assert_eq!(send(&mut e, Event::Timer(cutoffs[1]))[0], Effect::StopReplay);
}
