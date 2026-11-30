//! The replay window (Part A): where a replay is anchored (the lights, or the Replay key), when it
//! ends (the footage the crate reports from the real cursor, divided by the speed), that the clip
//! is stopped and Live returns then and not at the clip's end, and that a decision with no lights
//! replays once. OBS is the recording sink; its answers are queued for the poll, on Rune's clock.

use rune::Runtime;
use sd_model::{MeetState, Scene, Verdict};
use sd_obs::{Cmd, ReplayAsk, Update};

use crate::obs::Sink;
use crate::state::App;
use crate::tests::{log_has, press, with};
use crate::tests_obs::{net_lines, sent, session};

fn now(rt: &mut Runtime<App>) -> f64 {
    let mut t = 0.0;
    rt.update(|_, tx| t = tx.clock());
    t
}

/// OBS's answers, drained by the next poll.
fn obs_says(rt: &mut Runtime<App>, updates: Vec<Update>) -> f64 {
    rt.update(|s, _| {
        if let Some(Sink::Record { incoming, .. }) = s.out.real.as_mut().map(|r| &mut r.sink) {
            incoming.extend(updates);
        }
    });
    rt.frame(0.01);
    now(rt)
}

fn asks(rt: &Runtime<App>) -> Vec<ReplayAsk> {
    sent(rt).iter().filter_map(|c| if let Cmd::SaveReplay(a) = c { Some(*a) } else { None }).collect()
}

/// Frames of 10 ms until `done`, at most `max_s`; the time it held.
fn until(rt: &mut Runtime<App>, max_s: f64, done: impl Fn(&App) -> bool) -> Option<f64> {
    let end = now(rt) + max_s;
    while now(rt) < end {
        if done(&rt.state) {
            return Some(now(rt));
        }
        rt.frame(0.01);
    }
    done(&rt.state).then(|| now(rt))
}

/// The current lifter's attempt decided by a meet update: with `lights`, or (None) only the
/// result arriving, as LiftingCast sometimes sends it.
fn decided_update(rt: &mut Runtime<App>, lights: Option<[Verdict; 3]>, result: Option<Verdict>) {
    rt.update(|s, tx| {
        let mut next: MeetState = s.meet.clone().expect("a meet");
        next.lights = lights;
        next.clock = None;
        if let Some(r) = result {
            next.lifters[0].attempts.squat[1].result = Some(r);
        }
        crate::dispatch::meet_changed(s, next, tx.clock());
    });
    rt.frame(0.01);
}

#[test]
fn an_auto_replay_is_anchored_at_the_lights_and_the_key_at_its_press() {
    let mut rt = session();
    let lit = now(&mut rt);
    decided_update(&mut rt, Some([Verdict::Good; 3]), None);
    assert!(log_has(&rt.state, "Good lift. Replay queued."));
    rt.frame(3.95);
    assert!(asks(&rt).is_empty(), "nothing before the 4 s delay");
    let at = until(&mut rt, 1.0, |a| !sent_saves(a).is_empty()).expect("the replay is asked for");
    let ask = asks(&rt)[0];
    // Asked for 4 s after the lights: the crate starts 14 + 4 s before the clip's end (a 30 s
    // clip plays from 12 s; sd-obs tests/replay.rs).
    assert!((4_000..=4_020).contains(&ask.since_anchor_ms), "{ask:?} at {}", at - lit);
    assert!(!ask.hold, "no pack, no wipe");

    // The Replay key, pressed any time: its own press is the anchor.
    obs_says(&mut rt, vec![Update::ReplayFailed("Replay did not save".into())]);
    rt.frame(2.0);
    press(&mut rt, "replay");
    assert_eq!(asks(&rt).last(), Some(&ReplayAsk { since_anchor_ms: 0, hold: false }));
}

fn sent_saves(app: &App) -> Vec<Cmd> {
    app.out.real.as_ref().map(|r| r.sink.sent().iter().filter(|c| matches!(c, Cmd::SaveReplay(_))).cloned().collect()).unwrap_or_default()
}

/// The Replay key, then OBS reporting the replay on air with `footage_ms` left in its window.
/// Returns when it went on air.
fn on_air_with(rt: &mut Runtime<App>, updates: Vec<Update>) -> f64 {
    press(rt, "replay");
    let t = obs_says(rt, updates);
    assert!(rt.state.engine.desk.replay && rt.state.engine.desk.scene == Scene::Replay);
    t
}

/// Seconds from `t` until the desk leaves the replay.
fn on_air_for(rt: &mut Runtime<App>, t: f64) -> f64 {
    until(rt, 60.0, |a| !a.engine.desk.replay).expect("the replay ended") - t
}

#[test]
fn the_end_is_timed_from_the_footage_the_crate_reports_and_the_speed() {
    // The seek landed 2.5 s early: 13.5 s of footage to the window's end.
    let mut rt = session();
    let t = on_air_with(&mut rt, vec![Update::ReplayWindow { footage_ms: 13_500 }, Update::ReplaySaved]);
    let secs = on_air_for(&mut rt, t);
    assert!((secs - 13.5).abs() < 0.02, "on air {secs} s");
    // Capped by the crate at 11 + 5 s: 16 s.
    let mut rt = session();
    let t = on_air_with(&mut rt, vec![Update::ReplayWindow { footage_ms: 16_000 }, Update::ReplaySaved]);
    assert!((on_air_for(&mut rt, t) - 16.0).abs() < 0.02);
    // Half speed doubles it.
    let mut rt = session();
    with(&mut rt, |a| a.engine.rules.replay_speed_pct = 50);
    let t = on_air_with(&mut rt, vec![Update::ReplayWindow { footage_ms: 11_000 }, Update::ReplaySaved]);
    let secs = on_air_for(&mut rt, t);
    assert!((secs - 22.0).abs() < 0.02, "on air {secs} s");
    // No window reported (no duration): the rules' 11 s.
    let mut rt = session();
    let t = on_air_with(&mut rt, vec![Update::ReplaySaved]);
    assert!((on_air_for(&mut rt, t) - 11.0).abs() < 0.02);
}

#[test]
fn at_the_end_live_returns_and_the_clip_is_stopped_long_before_the_clip_ends() {
    let mut rt = session();
    let t = on_air_with(&mut rt, vec![Update::ReplayClip("C:\\R\\SD clean 1.mkv".into()), Update::ReplayWindow { footage_ms: 11_000 }, Update::ReplaySaved]);
    let before = sent(&rt).len();
    let secs = on_air_for(&mut rt, t);
    assert!((secs - 11.0).abs() < 0.02, "{secs}");
    assert_eq!(sent(&rt)[before..], [Cmd::Scene(sd_model::ObsScene::Live), Cmd::StopReplay], "Live, then the clip stops");
    assert_eq!(rt.state.engine.desk.scene, Scene::Live);
    assert!(log_has(&rt.state, "Replay ended. Back to Live."));
    // The clip itself ends later (OBS had several seconds left): nothing more happens.
    rt.frame(5.0);
    let after = sent(&rt).len();
    obs_says(&mut rt, vec![Update::ReplayEnded]);
    rt.frame(30.0);
    assert_eq!(sent(&rt).len(), after);
    assert_eq!(net_lines(&rt), 0, "the safety net never fired");
}

#[test]
fn a_clip_shorter_than_the_look_back_plays_from_its_start_and_is_said_once() {
    let mut rt = session();
    let t = on_air_with(&mut rt, vec![Update::ReplayFromStart, Update::ReplayWindow { footage_ms: 9_000 }, Update::ReplaySaved]);
    assert!(log_has(&rt.state, "Replay played from the start of the clip."));
    assert!((on_air_for(&mut rt, t) - 9.0).abs() < 0.02);
}

#[test]
fn a_long_replay_still_gives_way_to_the_next_lifter_after_the_grace() {
    // 16 s of footage at half speed would be 32 s on screen; the clock starts 1 s in; grace 15 s.
    let mut rt = session();
    with(&mut rt, |a| a.engine.rules.replay_speed_pct = 50);
    on_air_with(&mut rt, vec![Update::ReplayWindow { footage_ms: 16_000 }, Update::ReplaySaved]);
    rt.frame(1.0);
    let started = now(&mut rt);
    rt.update(|s, tx| crate::dispatch::dispatch(s, sd_core::Event::Meet(sd_core::MeetEvent::ClockStarted), tx.clock()));
    let cut = until(&mut rt, 40.0, |a| !a.engine.desk.replay).expect("cut");
    assert!((cut - started - 15.0).abs() < 0.05, "cut {} s after the clock", cut - started);
    assert!(log_has(&rt.state, "Replay cut. The lifter's clock has been running 15 s. Back to Live."));
}

#[test]
fn a_decision_without_lights_is_replayed_once() {
    // Only the result arrives: the replay is queued all the same.
    let mut rt = session();
    let queued = |a: &App| a.engine.desk.log.iter().filter(|l| l.text.contains("Replay queued")).count();
    let seeded = queued(&rt.state);
    decided_update(&mut rt, None, Some(Verdict::Good));
    assert!(log_has(&rt.state, "Good lift. Replay queued."), "{:?}", rt.state.engine.desk.log.first());
    rt.frame(4.1);
    assert_eq!(asks(&rt).len(), 1, "{:?}", sent(&rt));
    // The lights come in later for the same attempt: no second decision, no second replay.
    decided_update(&mut rt, Some([Verdict::Good; 3]), Some(Verdict::Good));
    rt.frame(10.0);
    assert_eq!(asks(&rt).len(), 1, "{:?}", sent(&rt));
    assert_eq!(queued(&rt.state), seeded + 1, "one decision for the engine");

    // The lights first, then the result: once too.
    let mut rt = session();
    decided_update(&mut rt, Some([Verdict::Bad; 3]), None);
    decided_update(&mut rt, Some([Verdict::Bad; 3]), Some(Verdict::Bad));
    rt.frame(10.0);
    assert_eq!(asks(&rt).len(), 1, "{:?}", sent(&rt));
}

fn backs(rt: &Runtime<App>) -> Vec<u32> {
    sent(rt).iter().filter_map(|c| if let Cmd::SetReplayBack(s) = c { Some(*s) } else { None }).collect()
}

#[test]
fn per_lift_look_back_follows_the_decided_lift_and_the_buffer_covers_the_longest() {
    let mut rt = session();
    with(&mut rt, |a| {
        let r = &mut a.engine.rules;
        (r.replay_back_squat_s, r.replay_back_bench_s, r.replay_back_dead_s) = (Some(18), Some(10), Some(25));
        // A lift change would put Coming up on air, which skips the replay.
        r.coming_up = false;
    });
    rt.frame(0.01);
    assert_eq!(backs(&rt).last(), Some(&18), "the crate follows the lift on the platform: squat");
    assert_eq!(crate::effects::replay_buffer_s(&rt.state.engine.rules), 25 + 4 + 8, "the buffer covers the deadlift's 25 s");
    assert_eq!(crate::obs::config(&rt.state, None, "h".into(), 1, Default::default()).replay_len_s, 37);

    // A squat decided; bench is on the platform before its replay is due.
    decided_update(&mut rt, Some([Verdict::Good; 3]), None);
    rt.update(|s, tx| {
        let mut m: MeetState = s.meet.clone().expect("a meet");
        (m.lift, m.attempt, m.lights) = (sd_model::Lift::Bench, 1, None);
        crate::dispatch::meet_changed(s, m, tx.clock());
    });
    rt.frame(0.01);
    assert_eq!(backs(&rt).last(), Some(&10), "bench on the platform");
    until(&mut rt, 5.0, |a| !sent_saves(a).is_empty()).expect("the replay is asked for");
    let cmds = sent(&rt);
    let at = cmds.iter().position(|c| matches!(c, Cmd::SaveReplay(_))).expect("SaveReplay");
    assert_eq!(cmds[at - 1], Cmd::SetReplayBack(18), "the squat's look-back right before its replay: {cmds:?}");
    // Nothing moves it while the clip is saved; bench's comes back once the replay is on air.
    rt.frame(1.0);
    assert_eq!(backs(&rt).last(), Some(&18));
    obs_says(&mut rt, vec![Update::ReplayWindow { footage_ms: 11_000 }, Update::ReplaySaved]);
    rt.frame(0.01);
    assert_eq!(backs(&rt).last(), Some(&10));

    // The Replay key while bench is on the platform: bench's, nothing more to send.
    until(&mut rt, 20.0, |a| !a.engine.desk.replay).expect("the replay ended");
    let n = backs(&rt).len();
    press(&mut rt, "replay");
    assert_eq!(sent_saves(&rt.state).len(), 2);
    assert_eq!(backs(&rt).len(), n, "already at bench's 10 s");
}

#[test]
fn per_lift_off_and_on_on_the_obs_tab() {
    let mut rt = crate::tests::on_tab(session(), crate::state::Tab::Obs);
    assert!(rt.find("replay-starts-squat").is_none(), "no per-lift steppers while Off");
    press(&mut rt, "replay-per-lift-on");
    let r = &rt.state.engine.rules;
    assert_eq!((r.replay_back_squat_s, r.replay_back_bench_s, r.replay_back_dead_s), (Some(14), Some(14), Some(14)), "each lift starts at Starts");
    press(&mut rt, "replay-starts-dead-plus");
    press(&mut rt, "replay-starts-bench-minus");
    let r = &rt.state.engine.rules;
    assert_eq!((r.replay_back_squat_s, r.replay_back_bench_s, r.replay_back_dead_s, r.replay_back_s), (Some(14), Some(13), Some(15), 14));
    assert!(crate::tests_obs::shows_text(&rt, "11 seconds from 13 to 15 s before the lights at normal speed, camera only."));
    press(&mut rt, "replay-per-lift-off");
    let r = &rt.state.engine.rules;
    assert_eq!((r.replay_back_squat_s, r.replay_back_bench_s, r.replay_back_dead_s), (None, None, None));
    assert!(rt.find("replay-starts-dead").is_none());
}
