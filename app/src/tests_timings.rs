//! The timestamp log for Attempt in the app (`timings.rs`), always on a temp folder: the real
//! recording through the real poll, restarts, the demo, OBS's stream start, the export through
//! the Save dialog, the YouTube video file and the chapters. Lifter names here are invented.

use std::fs;
use std::path::Path;
use std::time::{Duration, Instant};

use rune::FileDialogKind;
use sd_core::timings::{self, Event};
use sd_liftingcast::timing::{Current, Decision};
use sd_liftingcast::{MeetInfo, TimingRead, playback};
use sd_model::{Lift, Verdict};

use crate::state::{App, Tab};
use crate::tests::{element_label, on_tab, runtime, with};
use crate::timings::{Io, Timings, on_reads_at, on_stream_at};

const FIXTURE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../crates/sd-liftingcast/tests/fixtures/tx-collegiate-state-2026-11-21-15min.jsonl");
const T0: i64 = 1_797_692_531_420; // 2026-12-19T15:02:11.420Z

fn app_in(dir: &Path) -> App {
    let mut app = App::start();
    app.timings = Timings::new(dir.to_path_buf(), Io::inline());
    app
}

fn lines(path: &Path) -> Vec<String> {
    fs::read_to_string(path).unwrap_or_default().lines().map(str::to_string).collect()
}

fn current(platform: &str, attempt: &str, lifter: &str, name: &str, n: u8, weight: f64) -> Current {
    Current {
        platform_id: platform.into(),
        attempt_id: attempt.into(),
        lifter_id: Some(lifter.into()),
        lifter_name: Some(name.into()),
        lift: Some(Lift::Squat),
        attempt: Some(n),
        weight: Some(weight),
    }
}

fn read(current: Vec<Current>, decisions: Vec<Decision>) -> TimingRead {
    TimingRead { current, decisions }
}

fn decision(attempt: &str, platform: Option<&str>, result: Verdict) -> Decision {
    Decision { attempt_id: attempt.into(), platform_id: platform.map(str::to_string), result }
}

#[test]
fn a_recording_through_the_poll_appends_a_line_per_change_to_the_rehearsal_log() {
    let dir = tempfile::tempdir().unwrap();
    let mut rt = on_tab(runtime(app_in(dir.path())), Tab::Setup);
    let player = playback::open(FIXTURE, None, 1e9).expect("the fixture opens");
    let meet = player.meet_id();
    assert!(!meet.is_empty());
    with(&mut rt, |a| crate::lc_play::begin(a, player, 0.0));
    rt.frame(0.25);

    let rehearsal = dir.path().join(timings::log_file_name(&meet, true));
    assert!(!dir.path().join(timings::log_file_name(&meet, false)).exists(), "a recording never writes the real log");
    let text = fs::read_to_string(&rehearsal).expect("the rehearsal log is written");
    let (events, skipped) = timings::parse_log(&text);
    assert_eq!(skipped, 0);
    assert_eq!(events.len(), text.lines().count(), "one event per line");
    assert_eq!(rt.state.timings.log.as_ref().map(|l| l.events.len()), Some(events.len()), "the file and memory agree");
    let mut called = std::collections::HashSet::new();
    let mut last: std::collections::HashMap<String, String> = Default::default();
    for e in &events {
        match e {
            Event::Called { call, .. } => {
                assert_ne!(last.insert(call.platform_ref.clone(), call.attempt_ref.clone()).as_ref(), Some(&call.attempt_ref), "a line per change only");
                called.insert(call.attempt_ref.clone());
            }
            Event::Decided { attempt_ref, platform_ref, .. } => {
                assert!(called.contains(attempt_ref), "a result only for an attempt seen called");
                assert!(!platform_ref.is_empty());
            }
            _ => {}
        }
    }
    assert!(called.len() > 3, "{} attempts called", called.len());
    let summary = element_label(&rt, "timings-count").or_else(|| rt.elements().into_iter().find(|e| e.key.as_deref() == Some("timings-count")).and_then(|e| e.text));
    assert!(summary.as_deref().is_some_and(|s| s.ends_with("logged so far. Rehearsal log.")), "{summary:?}");

    // Stop: the rehearsal log closes, so a stream after it is not written there.
    with(&mut rt, |a| crate::lc_play::stop(a, 0.0));
    assert!(rt.state.timings.log.is_none());
    let before = lines(&rehearsal).len();
    with(&mut rt, |a| on_stream_at(a, T0, true));
    assert_eq!(lines(&rehearsal).len(), before);
}

#[test]
fn a_restart_continues_the_log_without_duplicates_and_after_a_torn_line() {
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("mtest.jsonl");
    let reads = || {
        vec![read(
            vec![current("p1", "a2s-ljane", "ljane", "Jane Doe", 2, 142.5)],
            vec![decision("a1s-ljane", Some("p1"), Verdict::Good), decision("a2s-ljane", None, Verdict::Bad)],
        )]
    };
    let mut app = app_in(dir.path());
    crate::timings::open(&mut app, "mtest", false);
    on_stream_at(&mut app, T0 - 60_000, true);
    on_reads_at(&mut app, T0, reads(), false);
    let first = lines(&log);
    // Stream, the call and its result; a1 was never seen called, so its result is not logged.
    assert_eq!(first.len(), 3, "{first:#?}");
    assert!(first[2].contains(r#""event":"decided","platform_ref":"p1","attempt_ref":"a2s-ljane","result":"no_lift""#), "{}", first[2]);

    // The app crashes mid-line, restarts and sees the same meet.
    fs::write(&log, format!("{}\n{{\"t\":\"2026-12-19T15:0", first.join("\n"))).unwrap();
    let mut app = app_in(dir.path());
    on_stream_at(&mut app, T0 - 60_000, true);
    crate::timings::open(&mut app, "mtest", false);
    on_reads_at(&mut app, T0 + 5_000, reads(), false);
    assert_eq!(lines(&log).len(), 4, "nothing logged twice");
    assert_eq!(crate::timings::summary(&app), "1 attempt logged so far. 1 damaged line skipped.");
    assert!(crate::tests::log_has(&app, "Timings log continued: 1 attempt."));
    // Something new starts on a line of its own after the torn one.
    on_reads_at(&mut app, T0 + 9_000, vec![read(vec![current("p1", "a1s-lsam", "lsam", "Sam Lee", 1, 150.0)], vec![])], false);
    let (events, skipped) = timings::parse_log(&fs::read_to_string(&log).unwrap());
    assert_eq!((events.len(), skipped), (4, 1));
    assert!(matches!(&events[3], Event::Called { call, .. } if call.attempt_ref == "a1s-lsam"));
}

#[test]
fn the_demo_meet_writes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let mut rt = runtime(app_in(dir.path()));
    rt.update(|s, tx| crate::dispatch::start_demo(s, tx.clock()));
    for _ in 0..40 {
        rt.frame(0.5);
    }
    assert!(rt.state.meet.is_some(), "the demo runs");
    assert!(rt.state.timings.log.is_none());
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);
}

#[test]
fn a_stream_start_is_now_minus_its_seconds_and_reaches_a_log_opened_later() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = app_in(dir.path());
    let before = crate::timings::now_ms();
    // OBS reports a stream live for 90 s before any meet is connected.
    crate::timestamps::on_stream(&mut app, false, true, Some(90));
    crate::timestamps::on_stream(&mut app, true, true, Some(95));
    let after = crate::timings::now_ms();
    crate::timings::open(&mut app, "mtest", false);
    let (events, _) = timings::parse_log(&fs::read_to_string(dir.path().join("mtest.jsonl")).unwrap());
    assert_eq!(events.len(), 1, "{events:?}");
    let Event::StreamStarted { t_ms } = events[0] else { panic!("{events:?}") };
    assert!((before - 90_000..=after - 90_000).contains(&t_ms), "{t_ms} not 90 s before {before}..{after}");
    crate::timestamps::on_stream(&mut app, true, false, None);
    assert!(matches!(app.timings.log.as_ref().unwrap().events[1], Event::StreamStopped { .. }));
}

#[test]
fn export_through_the_save_dialog_names_and_fills_the_file() {
    let dir = tempfile::tempdir().unwrap();
    let out = tempfile::tempdir().unwrap();
    let mut rt = on_tab(runtime(app_in(dir.path())), Tab::Setup);
    with(&mut rt, |a| {
        a.lc.info = Some(MeetInfo { name: "Test Open".into(), units: "LB".into(), date: "12/19/2026".into(), date_format: "MM/DD/YYYY".into(), ..MeetInfo::default() });
        crate::timings::open(a, "m-test 1", false);
        a.timings.video = rune::TextEdit::new("https://youtu.be/dQw4w9WgXcQ?si=x, dQw4w9WgXcQ");
        on_stream_at(a, T0 - 60_000, true);
        on_reads_at(a, T0, vec![read(vec![current("p1", "a2s-ljane", "ljane", "Jane Doe", 2, 315.0)], vec![])], true);
        on_reads_at(a, T0 + 60_000, vec![read(vec![current("p1", "a2s-ljane", "ljane", "Jane Doe", 2, 315.0)], vec![decision("a2s-ljane", Some("p1"), Verdict::Good)])], true);
    });
    // The handler the button runs (the block may be below the fold at this window size).
    rt.update(crate::timings::export_pressed);
    rt.frame(1.0 / 60.0);
    let (kind, options) = rt.file_dialog().expect("a Save dialog");
    assert_eq!(kind, FileDialogKind::Save);
    assert_eq!(options.file_name.as_deref(), Some("m-test_1-timings.json"));
    let path = out.path().join("m-test_1-timings.json");
    rt.resolve_file_dialog(Some(path.clone())).unwrap();
    for _ in 0..3 {
        rt.frame(1.0 / 60.0);
    }
    let file: serde_json::Value = serde_json::from_str(&fs::read_to_string(&path).expect("exported")).unwrap();
    assert_eq!(file["format"], "attempt-timings");
    assert_eq!(file["version"], 1);
    assert!(file["generator"].as_str().is_some_and(|g| g.starts_with("stream-desk/")));
    assert_eq!(file["meet"], serde_json::json!({"source": "liftingcast", "meet_id": "m-test 1", "name": "Test Open", "date": "2026-12-19"}));
    assert_eq!(file["clock"], serde_json::json!({"offset_ms": null}));
    assert_eq!(file["youtube_video_ids"], serde_json::json!(["dQw4w9WgXcQ"]));
    assert_eq!(file["streams"], serde_json::json!([{"started_at": "2026-12-19T15:01:11.420Z"}]));
    assert!(file.get("rehearsal").is_none());
    let a = &file["attempts"][0];
    assert_eq!(file["attempts"].as_array().map(Vec::len), Some(1));
    assert_eq!(a["weight_kg"], serde_json::json!(142.882), "315 lb");
    assert_eq!(a["called_at"], "2026-12-19T15:02:11.420Z");
    assert_eq!(a["decided_at"], "2026-12-19T15:03:11.420Z");
    assert_eq!(a["result"], "good");
    let status = element_label(&rt, "timings-status").unwrap_or_default();
    assert!(status.starts_with("Timings exported: 1 attempt to ") && status.contains("m-test_1-timings.json"), "{status}");
    assert!(!crate::tests::log_has(&rt.state, "Jane Doe"), "no lifter names in the activity log");
}

#[test]
fn the_chapters_by_lifter_are_copied() {
    let dir = tempfile::tempdir().unwrap();
    let mut rt = on_tab(runtime(app_in(dir.path())), Tab::Setup);
    let board = rune::clipboard::memory();
    rt.use_clipboard(&board);
    with(&mut rt, |a| {
        crate::timings::open(a, "mtest", false);
        on_stream_at(a, T0, true);
        on_reads_at(a, T0 + 431_000, vec![read(vec![current("p1", "a2s-ljane", "ljane", "Jane Doe", 2, 142.5)], vec![])], false);
        on_reads_at(a, T0 + 482_000, vec![read(vec![current("p1", "a2s-lsam", "lsam", "Sam Lee", 2, 160.0)], vec![])], false);
    });
    rt.update(crate::timings::copy_chapters);
    rt.frame(1.0 / 60.0);
    assert_eq!(board.text().map(|t| t.to_string()).as_deref(), Some("0:00 Start\n7:11 Jane Doe — Squat 2, 142.5 kg\n8:02 Sam Lee — Squat 2, 160 kg"));
    assert_eq!(element_label(&rt, "timings-status").as_deref(), Some("Chapters by lifter copied: 3 chapters."));
    assert!(!crate::tests::log_has(&rt.state, "Sam Lee"));
}

#[test]
fn the_youtube_video_is_kept_per_meet() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = app_in(dir.path());
    crate::timings::open(&mut app, "mtest", false);
    app.timings.video = rune::TextEdit::new("youtu.be/dQw4w9WgXcQ ");
    crate::timings::video_edited(&mut app);
    assert_eq!(fs::read_to_string(dir.path().join("mtest-video.txt")).unwrap(), "youtu.be/dQw4w9WgXcQ");
    // Another meet does not show it; the same meet after a restart does.
    crate::timings::open(&mut app, "mother", false);
    assert_eq!(app.timings.video.text, "");
    let mut app = app_in(dir.path());
    crate::timings::open(&mut app, "mtest", false);
    assert_eq!(app.timings.video.text, "youtu.be/dQw4w9WgXcQ");
}

#[test]
fn without_a_folder_nothing_is_logged_and_the_block_says_so() {
    let mut rt = on_tab(runtime(App::start()), Tab::Setup);
    with(&mut rt, |a| crate::timings::open(a, "mtest", false));
    assert!(rt.state.timings.log.is_none());
    let text = rt.elements().into_iter().find(|e| e.key.as_deref() == Some("timings-count")).and_then(|e| e.text);
    assert_eq!(text.as_deref(), Some("Not saved in this window."));
    assert!(rt.find("export-timings").is_some() && rt.find("youtube-video").is_some());
}

#[test]
fn the_writer_thread_reads_then_appends() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("mtest.jsonl"), timings::to_line(&Event::StreamStarted { t_ms: T0 }) + "\n").unwrap();
    let mut app = App::start();
    app.timings = Timings::new(dir.path().to_path_buf(), Io::thread());
    crate::timings::open(&mut app, "mtest", false);
    on_stream_at(&mut app, T0 + 5, true); // already started in the file: nothing
    on_reads_at(&mut app, T0 + 10, vec![read(vec![current("p1", "a2s-ljane", "ljane", "Jane Doe", 2, 142.5)], vec![])], false);
    let deadline = Instant::now() + Duration::from_secs(10);
    while lines(&dir.path().join("mtest.jsonl")).len() < 2 && Instant::now() < deadline {
        crate::timings::poll(&mut app);
        std::thread::sleep(Duration::from_millis(10));
    }
    std::thread::sleep(Duration::from_millis(100));
    crate::timings::poll(&mut app);
    let got = lines(&dir.path().join("mtest.jsonl"));
    assert_eq!(got.len(), 2, "{got:#?}");
    assert!(got[1].contains(r#""event":"called""#));
    app.timings.finish();
}
