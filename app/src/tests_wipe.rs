//! The replay wipe (`wipe.rs`): the exact order of overlay messages and OBS commands, with their
//! times on Rune's virtual clock, into and out of a replay; and the cases where it must not run
//! or must stop at once. OBS is the recording sink; its answers are queued for the poll to drain.

use std::cell::RefCell;

use rune::Runtime;
use sd_model::{Panic, Scene};
use sd_obs::{Cmd, ReplayAsk, Status, Update};
use serde_json::Value;

use crate::obs::Sink;
use crate::state::App;
use crate::tests::{log_has, press, with};
use crate::tests_obs::session;

/// Frames this long while a sequence runs (10 ms: every step lands within one).
pub(crate) const DT: f64 = 0.01;
pub(crate) const WIPE: sd_theme::Wipe = sd_theme::Wipe { cover_ms: 450, reveal_ms: 450, max_hold_ms: 3000 };

/// What happened, in order: overlay messages ("wipe cover", "scene replay", "replay 1") and
/// OBS commands, each with the virtual time of the frame it went out in.
pub(crate) struct Tape {
    msgs: usize,
    cmds: usize,
    pub(crate) log: Vec<(f64, String)>,
}

pub(crate) fn now(rt: &mut Runtime<App>) -> f64 {
    let mut t = 0.0;
    rt.update(|_, tx| t = tx.clock());
    t
}

pub(crate) fn sent_all(app: &App) -> Vec<Cmd> {
    app.out.real.as_ref().map(|r| r.sink.sent().to_vec()).unwrap_or_default()
}

impl Tape {
    pub(crate) fn start(rt: &mut Runtime<App>) -> Tape {
        let msgs = rt.state.out.captured.as_ref().map_or(0, |c| c.borrow().len());
        Tape { msgs, cmds: sent_all(&rt.state).len(), log: Vec::new() }
    }

    /// Records what went out since the last look, at `t`: OBS commands first, then the overlay.
    pub(crate) fn take(&mut self, rt: &mut Runtime<App>) {
        let t = now(rt);
        let cmds = sent_all(&rt.state);
        for c in &cmds[self.cmds.min(cmds.len())..] {
            if !matches!(c, Cmd::Screenshot { .. }) {
                self.log.push((t, format!("{c:?}")));
            }
        }
        self.cmds = cmds.len();
        let msgs: Vec<String> = rt.state.out.captured.as_ref().map(|c| c.borrow().clone()).unwrap_or_default();
        for m in &msgs[self.msgs.min(msgs.len())..] {
            let v: Value = serde_json::from_str(m).unwrap_or(Value::Null);
            let word = match v["type"].as_str() {
                Some("wipe") => format!("wipe {}", v["phase"].as_str().unwrap_or("?")),
                Some("scene") => format!("scene {}", v["id"].as_str().unwrap_or("?")),
                Some("replay") => format!("replay {}", v["speed"]),
                Some("graphics") => format!("graphics {}", v["visible"]),
                Some("replayExit") => "replayExit".to_string(),
                _ => continue,
            };
            self.log.push((t, word));
        }
        self.msgs = msgs.len();
    }

    pub(crate) fn frame(&mut self, rt: &mut Runtime<App>, dt: f64) {
        rt.frame(dt);
        self.take(rt);
    }

    /// Frames of [`DT`] for `secs`.
    pub(crate) fn run(&mut self, rt: &mut Runtime<App>, secs: f64) {
        let end = now(rt) + secs;
        while now(rt) < end - 1e-9 {
            self.frame(rt, DT);
        }
    }

    /// OBS's answer, drained by the next poll (at the time of that frame).
    pub(crate) fn obs_says(&mut self, rt: &mut Runtime<App>, updates: Vec<Update>) -> f64 {
        with_incoming(rt, updates);
        self.frame(rt, DT);
        now(rt)
    }

    /// The log relative to `t0`, times rounded to 10 ms.
    pub(crate) fn since(&self, t0: f64) -> Vec<(i64, String)> {
        self.log.iter().map(|(t, w)| (((t - t0) * 100.0).round() as i64, w.clone())).collect()
    }

    pub(crate) fn words(&self) -> Vec<String> {
        self.log.iter().map(|(_, w)| w.clone()).collect()
    }
}

pub(crate) fn with_incoming(rt: &mut Runtime<App>, updates: Vec<Update>) {
    rt.update(|s, _| {
        if let Some(Sink::Record { incoming, .. }) = s.out.real.as_mut().map(|r| &mut r.sink) {
            incoming.extend(updates);
        }
    });
}

/// The connected desk with a pack (with or without a wipe) and the overlay messages captured.
fn desk_with(wipe: Option<sd_theme::Wipe>) -> Runtime<App> {
    let mut rt = session();
    with(&mut rt, |a| {
        a.packs.active = Some(crate::scenes::pack_with(wipe));
        a.out.captured = Some(RefCell::new(Vec::new()));
    });
    rt
}

pub(crate) const CLIP: &str = "C:\\Replays\\SD clean 1.mkv";

/// The Replay key, then the crate's answer that the clip is ready off air. Returns the tape and
/// the time the `cover` went out.
pub(crate) fn into_cover(rt: &mut Runtime<App>) -> (Tape, f64) {
    press(rt, "replay");
    assert!(sent_all(&rt.state).contains(&Cmd::SaveReplay(ReplayAsk { since_anchor_ms: 0, hold: true })), "{:?}", sent_all(&rt.state));
    let mut tape = Tape::start(rt);
    let t0 = tape.obs_says(rt, vec![Update::ReplayClip(CLIP.into()), Update::ReplayPrepared]);
    (tape, t0)
}

pub(crate) fn w(t: i64, s: &str) -> (i64, String) {
    (t, s.to_string())
}

/// The same words in the same order, each within one 10 ms frame of the time wanted.
pub(crate) fn same(got: &[(i64, String)], want: &[(i64, String)]) {
    let words = |v: &[(i64, String)]| v.iter().map(|(_, x)| x.clone()).collect::<Vec<_>>();
    assert_eq!(words(got), words(want), "{got:?}");
    for (g, x) in got.iter().zip(want) {
        assert!((g.0 - x.0).abs() <= 1, "{} at {} ms, wanted {} ms: {got:?}", g.1, g.0 * 10, x.0 * 10);
    }
}

#[test]
fn into_and_out_of_a_replay_the_cuts_happen_under_the_cover() {
    let mut rt = desk_with(Some(WIPE));
    let (mut tape, t0) = into_cover(&mut rt);
    assert!(!rt.state.engine.desk.replay, "the desk waits for the cut");
    tape.run(&mut rt, 0.6);
    // Covered for 450 + 80 ms, then OBS and the overlay switch together.
    same(&tape.since(t0), &[w(0, "wipe cover"), w(53, "ShowReplay"), w(53, "replay 1"), w(53, "scene replay")]);
    assert!(rt.state.engine.desk.replay && rt.state.engine.desk.scene == Scene::Replay);
    // The crate seeked and confirmed 80 ms after the cut: 11 s of footage from then, but the
    // reveal waits until the cut is 150 ms old (the pack's reveal may be see-through).
    let t1 = tape.obs_says(&mut rt, vec![Update::ProgramScene("SD Replay".into()), Update::ReplayWindow { footage_ms: 11_000 }, Update::ReplayShown]);
    assert!(t1 - t0 < 0.53 + 0.15 - 0.03, "ShowReplay came early: {}", t1 - t0);
    assert_eq!(tape.since(t0).last(), Some(&w(53, "scene replay")), "no reveal yet");
    tape.run(&mut rt, 0.1);
    assert_eq!(tape.since(t0).last(), Some(&w(68, "wipe reveal")));
    tape.run(&mut rt, 10.8);
    assert!(rt.state.engine.desk.replay, "the footage is still playing");
    let before = tape.log.len();
    tape.run(&mut rt, 0.2);
    // Back to Live: cover at the end of the footage; the scene, then the clip stop, under it.
    let t2 = tape.log[before].0;
    assert!((t2 - (t1 + 11.0)).abs() < 0.015, "the end is 11 s after ReplayShown: {} vs {}", t2, t1 + 11.0);
    assert_eq!(tape.log[before].1, "wipe cover");
    assert!(rt.state.engine.desk.scene == Scene::Live && !rt.state.engine.desk.replay, "the desk is back on Live at once");
    tape.run(&mut rt, 0.5);
    let tail: Vec<(i64, String)> = tape.since(t2).into_iter().skip(before).collect();
    same(&tail, &[w(0, "wipe cover"), w(53, "Scene(Live)"), w(53, "StopReplay"), w(53, "scene live")]);
    // OBS confirms SD Live 50 ms after the cut: reveal.
    let t3 = tape.obs_says(&mut rt, vec![Update::ProgramScene("SD Live".into())]);
    assert_eq!(tape.log.last().map(|l| l.1.as_str()), Some("wipe reveal"));
    assert!(t3 - t2 < 0.6 + 0.05);
    tape.run(&mut rt, 2.0);
    assert_eq!(tape.words().iter().filter(|x| x.starts_with("wipe")).count(), 4, "{:?}", tape.log);
    assert!(log_has(&rt.state, "Replay ended. Back to Live."));
}

#[test]
fn without_an_answer_from_obs_the_way_back_reveals_after_300_ms() {
    let mut rt = desk_with(Some(WIPE));
    let (mut tape, _) = into_cover(&mut rt);
    tape.run(&mut rt, 0.6);
    tape.obs_says(&mut rt, vec![Update::ReplayWindow { footage_ms: 3_000 }, Update::ReplayShown]);
    // The reveal into the replay, 150 ms after the cut.
    tape.run(&mut rt, 0.1);
    let before = tape.log.len();
    tape.run(&mut rt, 4.0);
    let t2 = tape.log[before].0;
    let tail: Vec<(i64, String)> = tape.since(t2).into_iter().skip(before).collect();
    same(&tail, &[w(0, "wipe cover"), w(53, "Scene(Live)"), w(53, "StopReplay"), w(53, "scene live"), w(84, "wipe reveal")]);
}

#[test]
fn a_seek_that_never_reports_is_revealed_before_the_packs_own_hold_runs_out() {
    let mut rt = desk_with(Some(WIPE));
    let (mut tape, t0) = into_cover(&mut rt);
    tape.run(&mut rt, 3.0);
    // 3000 ms hold less 200 ms: the app reveals at 2.8 s and the replay's time starts then.
    same(&tape.since(t0), &[w(0, "wipe cover"), w(53, "ShowReplay"), w(53, "replay 1"), w(53, "scene replay"), w(280, "wipe reveal")]);
    let end = rt.state.obs_conn.replay_end_at.expect("timed");
    assert!((end - (t0 + 2.8 + 11.0)).abs() < 0.015, "the rules' 11 s from the reveal");
}

/// The same replay with no wipe anywhere: a plain cut each way, nothing covers.
pub(crate) fn plain_replay(rt: &mut Runtime<App>) -> Tape {
    press(rt, "replay");
    assert!(sent_all(&rt.state).contains(&Cmd::SaveReplay(ReplayAsk { since_anchor_ms: 0, hold: false })), "{:?}", sent_all(&rt.state));
    let mut tape = Tape::start(rt);
    tape.obs_says(rt, vec![Update::ReplayClip(CLIP.into()), Update::ReplayWindow { footage_ms: 2_000 }, Update::ReplaySaved]);
    assert!(rt.state.engine.desk.replay);
    tape.run(rt, 2.5);
    assert!(!rt.state.engine.desk.replay);
    tape
}

#[test]
fn with_the_wipe_switched_off_the_cuts_are_plain() {
    let mut rt = desk_with(Some(WIPE));
    with(&mut rt, |a| a.obs_form.replay_wipe = false);
    let tape = plain_replay(&mut rt);
    assert_eq!(tape.words(), ["Scene(Replay)", "replay 1", "scene replay", "Scene(Live)", "StopReplay", "scene live"]);
}

#[test]
fn a_pack_without_a_wipe_cuts_plainly_and_the_row_says_why() {
    let mut rt = desk_with(None);
    let tape = plain_replay(&mut rt);
    assert!(!tape.words().iter().any(|x| x.starts_with("wipe")), "{:?}", tape.log);
    let rt = crate::tests::on_tab(rt, crate::state::Tab::Obs);
    assert!(rt.find("replay-wipe").is_some(), "the row is there");
    assert!(rt.elements().iter().any(|e| e.text.as_deref() == Some("This theme pack has no wipe")));
    assert!(rt.find("replay-wipe-on").is_none(), "nothing to switch");
}

#[test]
fn the_wipe_row_switches_it_off_and_on() {
    let rt = desk_with(Some(WIPE));
    let mut rt = crate::tests::on_tab(rt, crate::state::Tab::Obs);
    assert!(rt.state.obs_form.replay_wipe);
    press(&mut rt, "replay-wipe-off");
    assert!(!rt.state.obs_form.replay_wipe);
    press(&mut rt, "replay-wipe-on");
    assert!(rt.state.obs_form.replay_wipe);
}

#[test]
fn with_graphics_hidden_there_is_no_wipe_and_hiding_them_while_covered_clears_it() {
    let mut rt = desk_with(Some(WIPE));
    press(&mut rt, "graphics");
    assert!(!rt.state.engine.desk.graphics);
    let tape = plain_replay(&mut rt);
    assert!(!tape.words().iter().any(|x| x.starts_with("wipe")), "{:?}", tape.log);

    // Graphics on, a replay covered, then hidden: `clear` at once and the cut on the next frame.
    press(&mut rt, "graphics");
    let (mut tape, t0) = into_cover(&mut rt);
    tape.run(&mut rt, 0.2);
    press(&mut rt, "graphics");
    tape.take(&mut rt);
    tape.run(&mut rt, 1.0);
    let words: Vec<String> = tape.since(t0).into_iter().map(|(_, x)| x).collect();
    // Within one look: the cut's command first, then the overlay's clear, graphics and scene.
    assert_eq!(words, ["wipe cover", "ShowReplay", "wipe clear", "graphics false", "replay 1", "scene replay"], "{:?}", tape.log);
    let (clear_at, cut_at) = (tape.log[2].0, tape.log[1].0);
    assert!(cut_at - clear_at < 0.06, "cut right after, not 530 ms after the cover");
    assert!(rt.state.engine.desk.replay);
    // No reveal follows: nothing covers any more.
    tape.obs_says(&mut rt, vec![Update::ReplayShown]);
    assert!(!tape.words().contains(&"wipe reveal".to_string()));
}

#[test]
fn obs_dropping_while_covered_clears_and_the_replay_is_given_up() {
    let mut rt = desk_with(Some(WIPE));
    let (mut tape, _) = into_cover(&mut rt);
    tape.run(&mut rt, 0.2);
    tape.obs_says(&mut rt, vec![Update::Status(Status::Reconnecting)]);
    tape.run(&mut rt, 1.0);
    assert_eq!(tape.words(), ["wipe cover", "wipe clear"], "no cut after OBS went");
    assert!(!rt.state.engine.desk.replay && rt.state.engine.desk.scene == Scene::Live);
    assert!(log_has(&rt.state, "Replay did not save."), "the engine stopped waiting");

    // OBS back; dropping after the cut: clear, and the replay ends plainly on its own time.
    tape.obs_says(&mut rt, vec![Update::Status(Status::Connected { obs_version: "33.0.2".into() })]);
    let (mut tape, _) = into_cover(&mut rt);
    tape.run(&mut rt, 0.6);
    tape.obs_says(&mut rt, vec![Update::Status(Status::Reconnecting)]);
    assert_eq!(tape.words(), ["wipe cover", "ShowReplay", "replay 1", "scene replay", "wipe clear"]);
    assert!(rt.state.engine.desk.replay);
    tape.run(&mut rt, 11.2);
    assert!(!rt.state.engine.desk.replay, "back to Live after the rules' 11 s");
    assert!(!tape.words().iter().skip(5).any(|x| x.starts_with("wipe")), "plain, OBS is not connected: {:?}", tape.log);
}

#[test]
fn panic_while_covered_clears_at_once_and_nothing_held_goes_on_air() {
    // Into the replay: Panic after 200 ms of cover.
    let mut rt = desk_with(Some(WIPE));
    let (mut tape, _) = into_cover(&mut rt);
    tape.run(&mut rt, 0.2);
    let before = tape.log.len();
    press(&mut rt, "panic");
    tape.take(&mut rt);
    tape.run(&mut rt, 1.0);
    let after: Vec<&str> = tape.log[before..].iter().map(|(_, x)| x.as_str()).collect();
    assert_eq!(after, ["Panic", "StopReplay", "wipe clear", "graphics false"], "{:?}", tape.log);
    assert_eq!(tape.log[before].0, tape.log[before + 2].0, "the same frame: no wait");
    assert_eq!(rt.state.engine.desk.panic, Panic::On);
    assert!(!tape.words().contains(&"ShowReplay".to_string()));

    // On the way out: Panic while covered drops the held switch to Live.
    let mut rt = desk_with(Some(WIPE));
    let (mut tape, _) = into_cover(&mut rt);
    tape.run(&mut rt, 0.6);
    tape.obs_says(&mut rt, vec![Update::ReplayWindow { footage_ms: 1_000 }, Update::ReplayShown]);
    tape.run(&mut rt, 1.1);
    assert_eq!(tape.log.last().map(|l| l.1.as_str()), Some("wipe cover"), "covering on the way out: {:?}", tape.log);
    let before = tape.log.len();
    press(&mut rt, "panic");
    tape.take(&mut rt);
    tape.run(&mut rt, 1.0);
    let after: Vec<&str> = tape.log[before..].iter().map(|(_, x)| x.as_str()).collect();
    assert_eq!(after, ["Panic", "StopReplay", "wipe clear", "graphics false"], "{:?}", tape.log);
    assert!(!tape.words().contains(&"Scene(Live)".to_string()), "never Live over the safe slate");
}

#[test]
fn a_replay_the_desk_dropped_while_saving_is_never_covered() {
    // The late-replay guard for a prepared replay: the next clock started with no grace.
    let mut rt = desk_with(Some(WIPE));
    with(&mut rt, |a| a.engine.rules.replay_grace_s = 0);
    press(&mut rt, "replay");
    rt.update(|s, tx| crate::dispatch::dispatch(s, sd_core::Event::Meet(sd_core::MeetEvent::ClockStarted), tx.clock()));
    let mut tape = Tape::start(&mut rt);
    tape.obs_says(&mut rt, vec![Update::ReplayClip(CLIP.into()), Update::ReplayPrepared]);
    tape.run(&mut rt, 1.0);
    assert_eq!(tape.words(), ["StopReplay"], "dropped off air, nothing covers");
    assert_eq!(rt.state.engine.desk.log[0].text, "Replay arrived too late and was skipped.");
}

#[test]
fn the_grace_cutoff_ends_a_wiped_replay_with_a_plain_cut() {
    let mut rt = desk_with(Some(WIPE));
    with(&mut rt, |a| a.engine.rules.replay_grace_s = 2);
    let (mut tape, _) = into_cover(&mut rt);
    tape.run(&mut rt, 0.6);
    tape.obs_says(&mut rt, vec![Update::ReplayWindow { footage_ms: 11_000 }, Update::ReplayShown]);
    // The next lifter's clock starts 1 s into the replay; 2 s of grace.
    tape.run(&mut rt, 1.0);
    rt.update(|s, tx| crate::dispatch::dispatch(s, sd_core::Event::Meet(sd_core::MeetEvent::ClockStarted), tx.clock()));
    let start = now(&mut rt);
    let before = tape.log.len();
    tape.run(&mut rt, 2.5);
    assert!(!rt.state.engine.desk.replay);
    let after: Vec<&str> = tape.log[before..].iter().map(|(_, x)| x.as_str()).collect();
    assert_eq!(after, ["StopReplay", "Scene(Live)", "scene live"], "no cover: the lifter is not covered past the grace: {:?}", tape.log);
    assert!(tape.log[before].0 - start <= 2.0 + 0.3, "cut at the grace");
    assert!(log_has(&rt.state, "Replay cut. The lifter's clock has been running 2 s."));
}

#[test]
fn a_show_that_fails_after_the_cut_clears_and_goes_back_to_live() {
    let mut rt = desk_with(Some(WIPE));
    let (mut tape, _) = into_cover(&mut rt);
    tape.run(&mut rt, 0.6);
    tape.obs_says(&mut rt, vec![Update::ReplayFailed("Replay failed: SD Replay is missing".into())]);
    let words = tape.words();
    assert_eq!(words[4..], ["Scene(Live)", "StopReplay", "wipe clear", "scene live"], "{:?}", tape.log);
    assert!(!rt.state.engine.desk.replay && rt.state.engine.desk.scene == Scene::Live);
}
