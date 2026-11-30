//! Lift clips when updates and answers do not line up: the decision and the next call in one
//! update (`decided.rs`), an original pruned while its copy waits (`clips::Pins`), and an answer
//! that comes after its request was given up (the marked FIFO in `clips.rs`).

use std::fs;
use std::time::{Duration, SystemTime};

use sd_model::{MeetState, Verdict};
use sd_obs::{Cmd, Update};

use crate::clips;
use crate::obs_clean::{self, prune};
use crate::state::App;
use crate::tests::{desk, log_has, with};
use crate::tests_clips::{connect, csv, decide, settle};
use crate::tests_obs::{feed, sent};

fn saves(rt: &rune::Runtime<App>) -> usize {
    sent(rt).iter().filter(|c| **c == Cmd::SaveClip).count()
}

/// One update that both decides Mateo's second squat (good) and calls Daniel: `last`, the clip
/// and its row all name Mateo.
#[test]
fn a_decision_and_the_next_call_in_one_update_are_named_for_the_decided_lifter() {
    let lib = tempfile::tempdir().unwrap();
    let src = tempfile::tempdir().unwrap();
    let mut rt = desk();
    with(&mut rt, |a| {
        connect(a);
        a.clips.keep_every = true;
        a.clips.library = lib.path().to_path_buf();
    });
    let mut next = MeetState::sample();
    next.lifters[0].attempts.squat[1].result = Some(Verdict::Good);
    next.current_id = Some("l2".into());
    next.clock = None;
    rt.update(|s, tx| crate::dispatch::meet_changed(s, next.clone(), tx.clock()));
    let last = rt.state.feed.last.clone().expect("a last");
    assert_eq!((last.id.as_str(), last.attempt, last.weight), ("l1", 2, Some(205.0)), "{last:?}");
    assert_eq!(last.result, Some(Verdict::Good));
    assert_eq!(last.lights, None, "no lights were seen");
    assert!(rt.state.feed.hold.is_none(), "no hold without the lights");
    for _ in 0..5 {
        rt.frame(1.0);
    }
    assert_eq!(saves(&rt), 1, "one clip asked for: {:?}", sent(&rt));
    let p = src.path().join("SD clean 2026-11-21 10-00-00.mkv");
    fs::write(&p, b"clip").unwrap();
    feed(&mut rt, Update::ClipSaved(p.display().to_string()));
    settle(&mut rt);
    let written = rt.state.clips.written.clone();
    assert_eq!(written.len(), 1);
    let name = written[0].file_name().unwrap().to_string_lossy().into_owned();
    assert_eq!(name, "001 Mateo Villarreal - Squat 2 - 205 kg - good.mkv");
    let rows = csv(&clips::day_dir(lib.path(), "Demo meet", &clips::wall_now().0).join(clips::CSV));
    assert_eq!((rows[1][4].as_str(), rows[1][15].as_str()), ("Mateo Villarreal", name.as_str()));
}

/// A clip whose copy is slow is not pruned while two newer clips arrive, by either pruner; once
/// copied it may go.
#[test]
fn an_original_is_never_pruned_while_its_copy_is_pending() {
    let lib = tempfile::tempdir().unwrap();
    let replays = tempfile::tempdir().unwrap();
    let mut app = App::start();
    app.clips.library = lib.path().to_path_buf();
    app.clips.copy_delay = Duration::from_millis(700);
    app.obs_form.replay_dir = replays.path().to_path_buf();
    let base = SystemTime::now() - Duration::from_secs(600);
    let clip = |i: u64| {
        let p = replays.path().join(format!("SD clean 2026-11-21 10-00-0{i}.mkv"));
        fs::write(&p, vec![b'x'; 100 + i as usize]).unwrap();
        fs::File::options().write(true).open(&p).unwrap().set_modified(base + Duration::from_secs(i * 60)).unwrap();
        p
    };
    let a = clip(1);
    let lift = clips::Decided {
        id: "l1".into(),
        name: "Ana Diaz".into(),
        team: "RBC".into(),
        class: "Women's 63 kg".into(),
        lift: sd_model::Lift::Squat,
        attempt: 1,
        weight: Some(140.0),
        unit: "kg",
        good: true,
        lights: None,
        calls: None,
        reasons: String::new(),
        session: Some(1),
        flight: "B".into(),
        meet: "Demo meet".into(),
        stream_s: None,
        date: "2026-11-21".into(),
        time: "10:00:00".into(),
    };
    app.clips.saved_for_test(lift, a.clone());
    obs_clean::clip_used(&mut app, a.display().to_string());
    let (b, c) = (clip(2), clip(3));
    // Both pruners run while the copy of `a` waits: the replays folder's and the replay list's.
    assert_eq!(prune(replays.path(), 2, &app.clips.pins), 0, "a is pinned");
    obs_clean::clip_used(&mut app, b.display().to_string());
    obs_clean::clip_used(&mut app, c.display().to_string());
    assert_eq!(app.obs_form.own_clips, vec![a.clone(), b.clone(), c.clone()], "a stays on the list for a later turn");
    std::thread::sleep(Duration::from_millis(200));
    assert!(a.exists(), "not pruned while its copy is pending");
    let mut rt = crate::tests::runtime(app);
    settle(&mut rt);
    let written = rt.state.clips.written.clone();
    assert_eq!(written.len(), 1);
    assert_eq!(fs::metadata(&written[0]).unwrap().len(), 101, "the whole original was copied");
    assert!(!rt.state.clips.pins.pinned(&a), "unpinned after the copy");
    assert!(a.exists(), "the worker had no replays folder to prune");
    assert_eq!(prune(replays.path(), 2, &rt.state.clips.pins), 1, "copied, it may go now");
    assert!(!a.exists() && b.exists() && c.exists());
}

/// A `SaveClip` that times out gets its row without a clip; its late answer becomes an unmatched
/// clip, and the next lift still gets its own.
#[test]
fn a_late_answer_goes_to_an_unmatched_clip_not_to_the_next_lift() {
    let lib = tempfile::tempdir().unwrap();
    let src = tempfile::tempdir().unwrap();
    let mut rt = desk();
    with(&mut rt, |a| {
        connect(a);
        a.clips.keep_every = true;
        a.clips.library = lib.path().to_path_buf();
    });
    decide(&mut rt, [Verdict::Good; 3]);
    for _ in 0..5 {
        rt.frame(1.0);
    }
    assert_eq!(saves(&rt), 1);
    for _ in 0..21 {
        rt.frame(1.0);
    }
    assert!(log_has(&rt.state, "Lift clip not saved for Mateo Villarreal: OBS did not answer."));
    // Daniel is called and lifts.
    rt.update(|s, tx| {
        let mut m = s.meet.clone().expect("a meet");
        m.current_id = Some("l2".into());
        m.lights = None;
        m.lifters[0].attempts.squat[1].result = Some(Verdict::Good);
        crate::dispatch::meet_changed(s, m.clone(), tx.clock());
        m.lights = Some([Verdict::Good, Verdict::Good, Verdict::Bad]);
        crate::dispatch::meet_changed(s, m, tx.clock());
    });
    for _ in 0..5 {
        rt.frame(1.0);
    }
    assert_eq!(saves(&rt), 2);
    let path = |n: &str| {
        let p = src.path().join(format!("SD clean {n}.mkv"));
        fs::write(&p, n.as_bytes()).unwrap();
        p.display().to_string()
    };
    // The answer to the first request comes late, then the second's.
    feed(&mut rt, Update::ClipSaved(path("late")));
    feed(&mut rt, Update::ClipSaved(path("daniel")));
    settle(&mut rt);
    let names: Vec<String> = rt.state.clips.written.iter().map(|f| f.file_name().unwrap().to_string_lossy().into_owned()).collect();
    assert_eq!(names, ["001 unmatched clip.mkv", "002 Daniel Okafor - Squat 2 - 212.5 kg - good.mkv"]);
    assert_eq!(fs::read(&rt.state.clips.written[0]).unwrap(), b"late");
    let said = rt.state.engine.desk.log.iter().filter(|l| l.text.contains("Kept as 001 unmatched clip.mkv")).count();
    assert_eq!(said, 1, "logged once");
    let rows = csv(&clips::day_dir(lib.path(), "Demo meet", &clips::wall_now().0).join(clips::CSV));
    let clips_of: Vec<(&str, &str)> = rows[1..].iter().map(|r| (r[4].as_str(), r[15].as_str())).collect();
    assert_eq!(clips_of, [("Mateo Villarreal", ""), ("Daniel Okafor", names[1].as_str())], "no row for the unmatched clip");
}
