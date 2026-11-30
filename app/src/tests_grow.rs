//! The way back from a replay where the live picture grows (`wipe.rs`, "Replay exit"): the order
//! and times of `replayExit`, `GrowCamera` and the held cut on Rune's virtual clock; Panic,
//! graphics hidden, OBS lost, a replay prepared during it and a second scene change; the three
//! "Back to live" choices and their fallbacks; the 150 ms before the reveal into a replay; the
//! setting's row, save and transfer. OBS is the recording sink; its answers are queued for the
//! poll to drain (`tests_wipe.rs`).

use std::cell::RefCell;

use rune::Runtime;
use sd_core::Effect;
use sd_model::{ObsScene, Panic, Scene};
use sd_obs::{Status, Update};

use crate::state::App;
use crate::tests::{log_has, press, with};
use crate::tests_obs::session;
use crate::tests_wipe::{CLIP, Tape, WIPE, into_cover, now, plain_replay, same, w};
use crate::wipe::BackToLive;

const EXIT: sd_theme::ReplayExit = sd_theme::ReplayExit {
    clear_ms: 200,
    grow_ms: 700,
    fade_in_ms: 1200,
    max_wait_ms: 3000,
    frame: Some(sd_theme::ReplayExitFrame { color: Some(0xC8_10_2E), px: 6 }),
};
/// The one OBS animation, sent with `replayExit`: the lift over `clearMs`, the grow over
/// `growMs`, the pack's border (0xC8102E is 13111342).
const GROW: &str = "GrowCamera { lift_ms: 200, ms: 700, border: Some(Border { rgb: 13111342, px: 6 }) }";

/// The connected desk with a pack (wipe and replay exit as given), overlay messages captured.
fn desk(wipe: Option<sd_theme::Wipe>, exit: Option<sd_theme::ReplayExit>) -> Runtime<App> {
    let mut rt = session();
    with(&mut rt, |a| {
        a.packs.active = Some(crate::scenes::pack_with_exit(wipe, exit));
        a.out.captured = Some(RefCell::new(Vec::new()));
    });
    rt
}

/// Into a replay of 1 s of footage under the wipe, revealed, then on to its end. Returns the tape,
/// the index of the first thing the way back sent and its time.
fn to_the_end(rt: &mut Runtime<App>) -> (Tape, usize, f64) {
    let (mut tape, _) = into_cover(rt);
    tape.run(rt, 0.6);
    tape.obs_says(rt, vec![Update::ProgramScene("SD Replay".into()), Update::ReplayWindow { footage_ms: 1_000 }, Update::ReplayShown]);
    tape.run(rt, 0.9);
    assert_eq!(tape.log.last().map(|l| l.1.as_str()), Some("wipe reveal"), "{:?}", tape.log);
    let before = tape.log.len();
    // Up to the frame the way back starts in.
    for _ in 0..30 {
        if tape.log.len() > before {
            break;
        }
        tape.frame(rt, crate::tests_wipe::DT);
    }
    assert!(tape.log.len() > before, "the replay ended: {:?}", tape.log);
    let t = tape.log[before].0;
    (tape, before, t)
}

/// The way back's log from `before`, relative to `t`.
fn tail(tape: &Tape, before: usize, t: f64) -> Vec<(i64, String)> {
    tape.since(t).into_iter().skip(before).collect()
}

fn words_from(tape: &Tape, before: usize) -> Vec<&str> {
    tape.log[before..].iter().map(|(_, x)| x.as_str()).collect()
}

#[test]
fn the_live_picture_grows_and_obs_cuts_once_the_camera_fills_the_frame() {
    let mut rt = desk(Some(WIPE), Some(EXIT));
    assert_eq!(rt.state.obs_form.back_to_live, BackToLive::Grow, "the default");
    let (mut tape, before, t) = to_the_end(&mut rt);
    // In the same frame (the tape lists OBS commands before overlay messages).
    assert_eq!((tape.log[before].1.as_str(), tape.log[before + 1].1.as_str()), (GROW, "replayExit"));
    assert_eq!(tape.log[before].0, tape.log[before + 1].0);
    assert!(rt.state.engine.desk.scene == Scene::Live && !rt.state.engine.desk.replay, "the desk is back on Live at once");
    // clearMs 200 for the graphics to go, then the camera grows for growMs 700: nothing is cut
    // while it grows.
    tape.run(&mut rt, 0.89);
    assert_eq!(words_from(&tape, before), [GROW, "replayExit"], "{:?}", tape.log);
    // The crate answers once OBS rendered the full frame (about growMs later): the held cut then.
    let t1 = tape.obs_says(&mut rt, vec![Update::CameraGrown { ok: true }]);
    let at = ((t1 - t) * 100.0).round() as i64;
    assert!((89..=92).contains(&at), "{at}");
    tape.run(&mut rt, 1.0);
    same(&tail(&tape, before, t), &[w(0, GROW), w(0, "replayExit"), w(at, "Scene(Live)"), w(at, "StopReplay"), w(at, "scene live")]);
    assert!(!tape.words().iter().skip(before).any(|x| x.starts_with("wipe")), "no wipe on the way back: {:?}", tape.log);
    // Nothing more: no second cut at the deadline, and OBS's SD Live changes nothing.
    tape.obs_says(&mut rt, vec![Update::ProgramScene("SD Live".into())]);
    tape.run(&mut rt, 1.0);
    assert_eq!(words_from(&tape, before).len(), 5, "{:?}", tape.log);
    assert!(log_has(&rt.state, "Replay ended. Back to Live."));
}

#[test]
fn without_an_answer_the_cut_comes_400_ms_after_clear_and_grow() {
    let mut rt = desk(Some(WIPE), Some(EXIT));
    let (mut tape, before, t) = to_the_end(&mut rt);
    tape.run(&mut rt, 1.5);
    // GrowCamera with replayExit, the cut at 200 + 700 + 400 ms.
    same(&tail(&tape, before, t), &[w(0, GROW), w(0, "replayExit"), w(130, "Scene(Live)"), w(130, "StopReplay"), w(130, "scene live")]);
    // A late answer changes nothing.
    tape.obs_says(&mut rt, vec![Update::CameraGrown { ok: true }]);
    tape.run(&mut rt, 0.5);
    assert_eq!(words_from(&tape, before).len(), 5, "{:?}", tape.log);
}

#[test]
fn a_pack_without_a_frame_grows_without_a_border() {
    let mut rt = desk(Some(WIPE), Some(sd_theme::ReplayExit { frame: None, ..EXIT }));
    let (tape, before, _) = to_the_end(&mut rt);
    assert_eq!(words_from(&tape, before), ["GrowCamera { lift_ms: 200, ms: 700, border: None }", "replayExit"]);
}

#[test]
fn a_camera_obs_cannot_animate_cuts_at_once() {
    let mut rt = desk(Some(WIPE), Some(EXIT));
    let (mut tape, before, t) = to_the_end(&mut rt);
    tape.run(&mut rt, 0.25);
    assert_eq!(words_from(&tape, before), [GROW, "replayExit"]);
    let t1 = tape.obs_says(&mut rt, vec![Update::CameraGrown { ok: false }]);
    tape.run(&mut rt, 1.0);
    let at = ((t1 - t) * 100.0).round() as i64;
    same(&tail(&tape, before, t), &[w(0, GROW), w(0, "replayExit"), w(at, "Scene(Live)"), w(at, "StopReplay"), w(at, "scene live")]);
    assert!(at < 30, "long before the 1300 ms deadline");
}

#[test]
fn panic_while_growing_drops_the_held_cut() {
    for wait in [0.1, 0.5] {
        // While the camera lifts, and while it grows: the animation already went with `replayExit`.
        let mut rt = desk(Some(WIPE), Some(EXIT));
        let (mut tape, before, _) = to_the_end(&mut rt);
        tape.run(&mut rt, wait);
        let at = tape.log.len();
        press(&mut rt, "panic");
        tape.take(&mut rt);
        tape.run(&mut rt, 1.5);
        let after: Vec<&str> = tape.log[at..].iter().map(|(_, x)| x.as_str()).collect();
        assert_eq!(after, ["Panic", "StopReplay", "graphics false"], "{wait}: {:?}", tape.log);
        assert!(!words_from(&tape, before).contains(&"Scene(Live)"), "never Live over the safe slate");
        assert_eq!(words_from(&tape, before).iter().filter(|x| x.starts_with("GrowCamera")).count(), 1, "{wait}: no second grow");
        assert_eq!(rt.state.engine.desk.panic, Panic::On);
    }
}

#[test]
fn hiding_graphics_while_growing_cuts_now() {
    for wait in [0.1, 0.5] {
        let mut rt = desk(Some(WIPE), Some(EXIT));
        let (mut tape, before, _) = to_the_end(&mut rt);
        tape.run(&mut rt, wait);
        let at = tape.log.len();
        press(&mut rt, "graphics");
        tape.take(&mut rt);
        let t_hide = now(&mut rt);
        tape.run(&mut rt, 1.5);
        let after: Vec<&str> = tape.log[at..].iter().map(|(_, x)| x.as_str()).collect();
        assert_eq!(after, ["Scene(Live)", "StopReplay", "scene live", "graphics false"], "{wait}: {:?}", tape.log);
        assert!(tape.log[at].0 - t_hide < 0.015, "in the same frame");
        assert_eq!(words_from(&tape, before).iter().filter(|x| x.starts_with("GrowCamera")).count(), 1);
    }
}

#[test]
fn obs_dropping_while_growing_cuts_now() {
    let mut rt = desk(Some(WIPE), Some(EXIT));
    let (mut tape, before, t) = to_the_end(&mut rt);
    tape.run(&mut rt, 0.4);
    let t1 = tape.obs_says(&mut rt, vec![Update::Status(Status::Reconnecting)]);
    tape.run(&mut rt, 1.0);
    let at = ((t1 - t) * 100.0).round() as i64;
    same(&tail(&tape, before, t), &[w(0, GROW), w(0, "replayExit"), w(at, "Scene(Live)"), w(at, "StopReplay"), w(at, "scene live")]);
}

#[test]
fn a_replay_prepared_while_growing_cuts_first_and_keeps_its_clip() {
    let mut rt = desk(Some(WIPE), Some(EXIT));
    let (mut tape, before, _) = to_the_end(&mut rt);
    tape.run(&mut rt, 0.4);
    press(&mut rt, "replay");
    tape.take(&mut rt);
    tape.obs_says(&mut rt, vec![Update::ReplayClip(CLIP.into()), Update::ReplayPrepared]);
    tape.run(&mut rt, 1.0);
    let words = words_from(&tape, before);
    // The way back's cut first, without the clip stop (it would forget the new clip), then the
    // new replay's cover, its cut and its scene.
    assert_eq!(
        words[..9],
        [GROW, "replayExit", "SaveReplay(ReplayAsk { since_anchor_ms: 0, hold: true })", "Scene(Live)", "scene live", "wipe cover", "ShowReplay", "replay 1", "scene replay"],
        "{:?}",
        tape.log
    );
    assert!(!words.contains(&"StopReplay"), "{words:?}");
    assert!(rt.state.engine.desk.replay);
}

#[test]
fn a_second_scene_change_while_growing_is_held_with_the_first() {
    let mut rt = desk(Some(WIPE), Some(EXIT));
    let (mut tape, before, t) = to_the_end(&mut rt);
    tape.run(&mut rt, 0.1);
    rt.update(|s, tx| s.out.perform(vec![Effect::Obs(ObsScene::Live), Effect::Scene(Scene::Live)], 100, tx.clock()));
    tape.run(&mut rt, 1.5);
    same(
        &tail(&tape, before, t),
        &[w(0, GROW), w(0, "replayExit"), w(130, "Scene(Live)"), w(130, "StopReplay"), w(130, "Scene(Live)"), w(130, "scene live"), w(130, "scene live")],
    );
}

#[test]
fn the_next_lifters_clock_still_ends_a_replay_with_a_plain_cut() {
    let mut rt = desk(Some(WIPE), Some(EXIT));
    with(&mut rt, |a| a.engine.rules.replay_grace_s = 0);
    let (mut tape, _) = into_cover(&mut rt);
    tape.run(&mut rt, 0.6);
    tape.obs_says(&mut rt, vec![Update::ReplayWindow { footage_ms: 11_000 }, Update::ReplayShown]);
    tape.run(&mut rt, 0.5);
    let before = tape.log.len();
    rt.update(|s, tx| crate::dispatch::dispatch(s, sd_core::Event::Meet(sd_core::MeetEvent::ClockStarted), tx.clock()));
    tape.take(&mut rt);
    tape.run(&mut rt, 1.5);
    assert_eq!(words_from(&tape, before), ["StopReplay", "Scene(Live)", "scene live"], "{:?}", tape.log);
}

/// The words of the way back of a replay with `back` chosen, the pack and "Replay wipe" as given.
fn way_back(wipe: Option<sd_theme::Wipe>, exit: Option<sd_theme::ReplayExit>, back: BackToLive, replay_wipe: bool) -> (Vec<String>, Vec<String>) {
    let mut rt = desk(wipe, exit);
    with(&mut rt, |a| {
        a.obs_form.back_to_live = back;
        a.obs_form.replay_wipe = replay_wipe;
    });
    let (mut tape, before) = if wipe.is_some() && replay_wipe {
        let (t, before, _) = to_the_end(&mut rt);
        (t, before)
    } else {
        let t = plain_replay(&mut rt);
        let before = t.words().iter().position(|x| x == "scene replay").map_or(0, |i| i + 1);
        (t, before)
    };
    tape.run(&mut rt, 1.5);
    assert!(!rt.state.engine.desk.replay);
    let words = tape.words();
    (words[..before].to_vec(), words[before..].to_vec())
}

#[test]
fn back_to_live_chooses_the_way_back_and_replay_wipe_only_the_way_in() {
    let out = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    let grow = out(&[GROW, "replayExit", "Scene(Live)", "StopReplay", "scene live"]);
    let wiped = out(&["wipe cover", "Scene(Live)", "StopReplay", "scene live", "wipe reveal"]);
    let cut = out(&["Scene(Live)", "StopReplay", "scene live"]);
    // "Grow" with a pack that has both: the grow.
    assert_eq!(way_back(Some(WIPE), Some(EXIT), BackToLive::Grow, true).1, grow);
    // "Wipe": the wipe, also with "Replay wipe" off (that is the way in only, a plain cut here).
    assert_eq!(way_back(Some(WIPE), Some(EXIT), BackToLive::Wipe, true).1, wiped);
    let (into, back) = way_back(Some(WIPE), Some(EXIT), BackToLive::Wipe, false);
    assert!(!into.iter().any(|x| x.starts_with("wipe")), "{into:?}");
    assert_eq!(back, wiped);
    // "Cut": plain, while the way in is still wiped.
    let (into, back) = way_back(Some(WIPE), Some(EXIT), BackToLive::Cut, true);
    assert!(into.contains(&"wipe cover".to_string()));
    assert_eq!(back, cut);
    // "Grow" with a pack without a replay exit: the wipe while "Replay wipe" is on, else plain.
    assert_eq!(way_back(Some(WIPE), None, BackToLive::Grow, true).1, wiped);
    assert_eq!(way_back(Some(WIPE), None, BackToLive::Grow, false).1, cut);
    // "Wipe" with a pack without a wipe: plain. A pack with only a replay exit grows.
    assert_eq!(way_back(None, Some(EXIT), BackToLive::Wipe, true).1, cut);
    assert_eq!(way_back(None, Some(EXIT), BackToLive::Grow, true).1, grow);
}

#[test]
fn no_grow_with_graphics_hidden_or_obs_gone() {
    let mut rt = desk(None, Some(EXIT));
    press(&mut rt, "graphics");
    let tape = plain_replay(&mut rt);
    assert!(!tape.words().iter().any(|x| x == "replayExit" || x.starts_with("GrowCamera")), "{:?}", tape.log);
    let mut rt = desk(None, Some(EXIT));
    with(&mut rt, |a| a.out.real.as_mut().expect("session").connected = false);
    assert_eq!(crate::wipe::exit(&rt.state), crate::wipe::Exit::Cut);
}

#[test]
fn the_reveal_into_a_replay_waits_150_ms_after_the_cut() {
    // `ReplayShown` 20 ms after the cut: the reveal at 150 ms, the on-air time from `ReplayShown`.
    let mut rt = desk(Some(WIPE), Some(EXIT));
    let (mut tape, t0) = into_cover(&mut rt);
    tape.run(&mut rt, 0.55);
    let t1 = tape.obs_says(&mut rt, vec![Update::ReplayWindow { footage_ms: 4_000 }, Update::ReplayShown]);
    assert!(t1 - t0 < 0.53 + 0.05);
    tape.run(&mut rt, 0.3);
    same(&tape.since(t0), &[w(0, "wipe cover"), w(53, "ShowReplay"), w(53, "replay 1"), w(53, "scene replay"), w(68, "wipe reveal")]);
    let end = rt.state.obs_conn.replay_end_at.expect("timed");
    assert!((end - (t1 + 4.0)).abs() < 1e-9, "from ReplayShown, as before");

    // `ReplayShown` 300 ms after the cut: the reveal at once.
    let mut rt = desk(Some(WIPE), Some(EXIT));
    let (mut tape, t0) = into_cover(&mut rt);
    tape.run(&mut rt, 0.82);
    let t1 = tape.obs_says(&mut rt, vec![Update::ReplayShown]);
    let at = ((t1 - t0) * 100.0).round() as i64;
    assert!(at >= 83);
    same(&tape.since(t0), &[w(0, "wipe cover"), w(53, "ShowReplay"), w(53, "replay 1"), w(53, "scene replay"), w(at, "wipe reveal")]);
}

#[test]
fn the_back_to_live_row_picks_the_choice() {
    let rt = desk(Some(WIPE), Some(EXIT));
    let mut rt = crate::tests::on_tab(rt, crate::state::Tab::Obs);
    assert!(rt.find("back-to-live").is_some(), "the row is there");
    assert!(rt.elements().iter().any(|e| e.text.as_deref() == Some("Grow the live picture")), "the default shows");
    press(&mut rt, "back-to-live");
    assert!(rt.resolve_popup(Some("cut")).is_ok());
    rt.frame(1.0 / 60.0);
    assert_eq!(rt.state.obs_form.back_to_live, BackToLive::Cut);
    assert!(rt.elements().iter().any(|e| e.text.as_deref() == Some("Cut")));
    for b in BackToLive::ALL {
        assert_eq!(BackToLive::from_id(b.id()), b);
    }
    assert_eq!(BackToLive::from_id("something new"), BackToLive::Grow);
}
