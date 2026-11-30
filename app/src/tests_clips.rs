//! Lift clips, local recording and chapters, timestamps and the saved activity log. OBS is a
//! recording sink fed `sd_obs::Update`s; every file goes to a temp folder.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use rune::Runtime;
use sd_liftingcast::playback;
use sd_model::{MeetState, Verdict};
use sd_obs::{Cmd, Status, Update};

use crate::clips::{self, Decided, clean, clip_name, is_plain};
use crate::obs::{self, Sink, handle_update};
use crate::state::App;
use crate::tests::{desk, log_has, runtime, with};
use crate::tests_obs::{feed, sent};

const FIXTURE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../crates/sd-liftingcast/tests/fixtures/tx-collegiate-state-2026-11-21-15min.jsonl");

pub(crate) fn connect(app: &mut App) {
    obs::begin(app, Sink::recorder(), "127.0.0.1:4455".into());
    handle_update(app, Update::Status(Status::Connected { obs_version: "33.0.2".into() }), 0.0);
}

fn go_live(app: &mut App) {
    handle_update(app, Update::Stream { live: true, secs: Some(0) }, 0.0);
}

/// Frames (with a little real time) until the clip thread has reported everything.
pub(crate) fn settle(rt: &mut Runtime<App>) {
    for _ in 0..400 {
        rt.frame(0.01);
        if !rt.state.clips.busy() {
            return;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    panic!("the clip thread did not finish");
}

/// The recorded meet, connected to a (recording) OBS that is live, Keep every lift on. The
/// recording starts first: one may not start while the stream is live (`rehearsal::refused`).
fn recorded(library: &Path) -> Runtime<App> {
    let mut app = App::start();
    app.clips.keep_every = true;
    app.clips.library = library.to_path_buf();
    connect(&mut app);
    let mut rt = runtime(app);
    let player = playback::open(FIXTURE, None, 1e-9).expect("the fixture opens");
    rt.update(|s, tx| {
        s.lc.rec.path = Some(FIXTURE.into());
        crate::lc_play::begin(s, player, tx.clock());
        go_live(s);
    });
    rt
}

fn step(rt: &mut Runtime<App>, t: u64) {
    if let Some(p) = &rt.state.lc.rec.player {
        p.jump_to(Duration::from_secs(t));
    }
    rt.frame(1.0);
}

fn clip_saves(rt: &Runtime<App>) -> usize {
    sent(rt).iter().filter(|c| **c == Cmd::SaveClip).count()
}

/// Reads lifts.csv (BOM stripped) as rows of unquoted fields.
pub(crate) fn csv(path: &Path) -> Vec<Vec<String>> {
    let bytes = fs::read(path).expect("lifts.csv");
    assert!(bytes.starts_with(&[0xEF, 0xBB, 0xBF]), "UTF-8 with BOM");
    let text = String::from_utf8(bytes[3..].to_vec()).expect("utf-8");
    text.split("\r\n").filter(|l| !l.is_empty()).map(|l| l[1..l.len() - 1].split("\",\"").map(String::from).collect()).collect()
}

#[test]
fn every_lift_of_the_recorded_meet_is_saved_named_and_listed() {
    let lib = tempfile::tempdir().unwrap();
    let src = tempfile::tempdir().unwrap();
    let mut rt = recorded(lib.path());
    let (mut decided_at, mut saves_at) = (Vec::new(), Vec::new());
    let (mut lifts, mut saves) = (0, 0);
    for t in 1..=890u64 {
        step(&mut rt, t);
        let n = rt.state.marks.by_lifter.len();
        if n > lifts {
            decided_at.push(t);
            lifts = n;
        }
        let s = clip_saves(&rt);
        if s > saves {
            saves_at.push(t);
            // OBS answers each with a new clean clip.
            for i in saves..s {
                let p = src.path().join(format!("SD clean {i}.mkv"));
                fs::write(&p, vec![7u8; 1000 + i]).unwrap();
                feed(&mut rt, Update::ClipSaved(p.display().to_string()));
            }
            saves = s;
        }
    }
    for _ in 0..6 {
        rt.frame(1.0);
    }
    settle(&mut rt);
    assert!(lifts >= 3, "a few real attempts were decided: {lifts}");
    assert_eq!(clip_saves(&rt), lifts, "one SaveClip per decided attempt");
    // Each save about `replay_delay_s` (4 s) after its decision.
    for (d, s) in decided_at.iter().zip(&saves_at) {
        assert!((3..=5).contains(&(s - d)), "decided at {d}, saved at {s}");
    }

    let written = rt.state.clips.written.clone();
    assert_eq!(written.len(), lifts);
    assert_eq!(rt.state.clips.saved as usize, lifts);
    let meet = rt.state.lc.meet_name().unwrap_or(&rt.state.meet_name).to_string();
    let day = lib.path().join(clean(&meet, 60)).join(clips::wall_now().0);
    for (i, f) in written.iter().enumerate() {
        let name = f.file_name().unwrap().to_string_lossy().into_owned();
        assert!(name.starts_with(&format!("{:03} ", i + 1)), "running number in lifting order: {name}");
        assert!(name.ends_with(" - good.mkv") || name.ends_with(" - no lift.mkv"), "{name}");
        assert!(name.contains(" kg - "), "{name}");
        let folder = f.parent().unwrap();
        assert_eq!(folder.parent().unwrap(), day, "{}", f.display());
        assert!(folder.file_name().unwrap().to_string_lossy().contains("Flight "), "{}", folder.display());
        assert_eq!(fs::metadata(f).unwrap().len(), 1000 + i as u64, "a copy of clip {i}");
    }
    assert!(written.iter().any(|f| f.to_string_lossy().ends_with(" - no lift.mkv")), "a no-lift among them: {written:?}");
    for f in written.iter().filter(|f| f.to_string_lossy().contains("no lift")).take(1).chain(written.iter().take(1)) {
        println!("clip: {}", f.strip_prefix(lib.path()).unwrap().display());
    }

    let rows = csv(&day.join(clips::CSV));
    assert_eq!(rows[0], clips::CSV_HEADER.iter().map(|h| h.to_string()).collect::<Vec<_>>());
    assert_eq!(rows.len(), lifts + 1, "one row per decided attempt");
    for (row, f) in rows[1..].iter().zip(&written) {
        assert_eq!(row.len(), 20);
        assert_eq!(row[15], f.file_name().unwrap().to_string_lossy(), "the row names its clip");
        assert!(!row[0].is_empty(), "stream time while live");
        // Lights when they were seen.
        let lit = row[12..15].iter().all(|l| l == "white" || l == "red");
        assert!(lit || row[12..15].iter().all(String::is_empty), "{row:?}");
    }
    // An attempt decided in the same update as the next call (three times in this recording) is
    // clipped too, and has its lights: the reader sends the decided state, with the attempt's
    // own lights, before the call.
    let unlit = rows[1..].iter().filter(|r| r[12].is_empty()).count();
    assert_eq!(unlit, 0, "every decided attempt has its lights");
    assert!(rows.iter().any(|r| r[11] == "no lift"));
}

#[test]
fn hostile_names_cannot_leave_the_folder() {
    let long = "A".repeat(300);
    for bad in ["..\\..\\x", "../../x", "CON", "con.txt", "COM1", "LPT9", long.as_str(), "Ana \"The Tank\": Diaz", "..", ".", " ", "a\u{0}b\nc", "Name. . "] {
        let c = clean(bad, 60);
        assert!(is_plain(&c), "{bad:?} gave {c:?}");
        assert!(!c.is_empty() && c.chars().count() <= 61, "{c:?}");
        assert!(!c.ends_with('.') && !c.ends_with(' '), "{c:?}");
        assert!(!["CON", "COM1", "LPT9"].contains(&c.to_ascii_uppercase().split('.').next().unwrap_or_default()), "{c:?}");
    }
    assert_eq!(clean("CON", 60), "_CON");
    assert_eq!(clean("Ana \"The Tank\": Diaz", 60), "Ana The Tank Diaz");
    assert_eq!(clean("..\\..\\x", 60), "....x");

    // Copied for real into a temp library: every file lands inside its flight folder.
    let lib = tempfile::tempdir().unwrap();
    let src = tempfile::tempdir().unwrap();
    let mut app = App::start();
    app.clips.keep_every = true;
    app.clips.library = lib.path().to_path_buf();
    let mut rt = runtime(app);
    let names = ["..\\..\\x".to_string(), "CON".into(), long.clone(), "Ana \"The Tank\": Diaz".into()];
    for (i, n) in names.iter().enumerate() {
        let d = Decided { name: n.clone(), meet: "..\\Meet: \"2026\"".into(), flight: "../B".into(), ..sample(i) };
        let p = src.path().join(format!("SD clean {i}.mkv"));
        fs::write(&p, b"clip").unwrap();
        rt.update(|s, _| {
            s.clips.saved_for_test(d, p);
        });
    }
    settle(&mut rt);
    let written = rt.state.clips.written.clone();
    assert_eq!(written.len(), 4, "{written:?}");
    for f in &written {
        assert!(f.starts_with(lib.path()), "{}", f.display());
        let rel: Vec<_> = f.strip_prefix(lib.path()).unwrap().components().collect();
        assert_eq!(rel.len(), 4, "meet, day, flight, file: {}", f.display());
        assert!(f.file_name().unwrap().to_string_lossy().chars().count() <= 160);
    }
    let shown: Vec<String> = written.iter().map(|f| f.file_name().unwrap().to_string_lossy().into_owned()).collect();
    assert_eq!(shown[0], "001 ....x - Squat 1 - 140 kg - good.mkv");
    assert_eq!(shown[1], "002 _CON - Squat 1 - 140 kg - good.mkv");
    assert_eq!(shown[3], "004 Ana The Tank Diaz - Squat 1 - 140 kg - good.mkv");
    let rel: Vec<String> = written[0].strip_prefix(lib.path()).unwrap().components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect();
    assert_eq!(rel[..3], ["..Meet 2026", "2026-11-21", "Session 1 Flight ..B"]);
}

fn sample(i: usize) -> Decided {
    Decided {
        id: format!("l{i}"),
        name: "Ana Diaz".into(),
        team: "RBC".into(),
        class: "Women's 63 kg".into(),
        lift: sd_model::Lift::Squat,
        attempt: 1,
        weight: Some(140.0),
        unit: "kg",
        good: true,
        lights: Some([Verdict::Good; 3]),
        calls: None,
        reasons: String::new(),
        session: Some(1),
        flight: "B".into(),
        meet: "Demo meet".into(),
        stream_s: None,
        date: "2026-11-21".into(),
        time: "10:00:00".into(),
    }
}

#[test]
fn clip_names_follow_the_rule() {
    let d = Decided { weight: Some(142.5), attempt: 2, good: false, ..sample(0) };
    assert_eq!(clip_name(7, &d, "mkv"), "007 Ana Diaz - Squat 2 - 142.5 kg - no lift.mkv");
    assert_eq!(clips::flight_folder(&d), "Session 1 Flight B");
    let row = clips::csv_row(&Decided { name: "=cmd|x".into(), team: "Say \"hi\"".into(), ..d }, "007.mkv");
    assert!(row.contains("\"'=cmd|x\""), "a formula is defused: {row}");
    assert!(row.contains("\"Say \"\"hi\"\"\""), "quotes doubled: {row}");
    assert!(row.ends_with("\r\n"));
}

/// The sample desk (Auto on), connected, the lights coming in for Mateo's second squat.
pub(crate) fn decide(rt: &mut Runtime<App>, lights: [Verdict; 3]) {
    rt.update(|s, tx| {
        let mut next: MeetState = s.meet.clone().expect("a meet");
        next.lights = Some(lights);
        crate::dispatch::meet_changed(s, next, tx.clock());
    });
    rt.frame(1.0 / 60.0);
}

#[test]
fn a_replay_and_a_clip_of_one_decision_are_asked_for_together_and_share_the_file() {
    let lib = tempfile::tempdir().unwrap();
    let src = tempfile::tempdir().unwrap();
    let mut rt = desk();
    with(&mut rt, |a| {
        connect(a);
        a.clips.keep_every = true;
        a.clips.library = lib.path().to_path_buf();
        // About the replay and the clip: no good-lift leaderboard before them.
        a.engine.rules.board_on_good = false;
    });
    decide(&mut rt, [Verdict::Good; 3]);
    rt.frame(3.5);
    assert!(sent(&rt).is_empty(), "nothing before the delay: {:?}", sent(&rt));
    rt.frame(1.0);
    assert!(matches!(sent(&rt)[..], [Cmd::SaveReplay(_), Cmd::SaveClip]), "asked for in the same poll, the replay first: {:?}", sent(&rt));
    // The crate saves once and reports the one file to both (sd-obs tests/clip.rs).
    let p = src.path().join("SD clean 2026-11-21 10-00-00.mkv");
    fs::write(&p, b"one clip").unwrap();
    let path = p.display().to_string();
    feed(&mut rt, Update::ReplayClip(path.clone()));
    feed(&mut rt, Update::ReplaySaved);
    feed(&mut rt, Update::ClipSaved(path));
    settle(&mut rt);
    let written = rt.state.clips.written.clone();
    assert_eq!(written.len(), 1, "one library file: {written:?}");
    assert!(written[0].ends_with("Session 1 Flight A/001 Mateo Villarreal - Squat 2 - 205 kg - good.mkv") || written[0].to_string_lossy().ends_with("001 Mateo Villarreal - Squat 2 - 205 kg - good.mkv"), "{}", written[0].display());
    assert_eq!(rt.state.obs_form.own_clips, vec![PathBuf::from(&p)], "the replay still uses (and later prunes) the original");
    assert!(p.exists(), "the original stays where OBS wrote it");
}

#[test]
fn the_default_saves_nothing_extra() {
    let mut rt = desk();
    with(&mut rt, connect);
    assert!(!rt.state.clips.keep_every, "Keep the newest 2 is the default");
    decide(&mut rt, [Verdict::Bad; 3]);
    for _ in 0..10 {
        rt.frame(1.0);
    }
    assert!(matches!(sent(&rt)[..], [Cmd::SaveReplay(_)]), "only the replay: {:?}", sent(&rt));
    assert!(rt.state.clips.written.is_empty());
}

#[test]
fn a_failed_clip_still_gets_its_row() {
    let lib = tempfile::tempdir().unwrap();
    let mut rt = desk();
    with(&mut rt, |a| {
        connect(a);
        a.clips.keep_every = true;
        a.clips.library = lib.path().to_path_buf();
    });
    decide(&mut rt, [Verdict::Good, Verdict::Bad, Verdict::Bad]);
    rt.frame(5.0);
    feed(&mut rt, Update::ClipFailed("Clean recorder not ready".into()));
    settle(&mut rt);
    assert!(log_has(&rt.state, "Lift clip not saved for Mateo Villarreal: Clean recorder not ready."));
    let day = clips::day_dir(lib.path(), "Demo meet", &clips::wall_now().0);
    let rows = csv(&day.join(clips::CSV));
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[1][11], "no lift");
    assert_eq!(rows[1][15], "", "no clip");
}

// ---------------------------------------------------------------- local recording and chapters

#[test]
fn local_recording_starts_with_the_stream_and_stops_after_it() {
    let mut rt = desk();
    with(&mut rt, |a| {
        connect(a);
        a.recording.local = true;
        a.start_armed = true; // past "Start anyway"
        crate::ready::start_pressed(a);
    });
    assert_eq!(sent(&rt), vec![Cmd::StartStream, Cmd::StartRecord]);
    feed(&mut rt, Update::Stream { live: true, secs: Some(0) });
    feed(&mut rt, Update::Record { active: true, path: None });
    with(&mut rt, |a| {
        obs::stream_pressed(a);
        obs::stream_pressed(a);
    });
    assert_eq!(sent(&rt), vec![Cmd::StartStream, Cmd::StartRecord, Cmd::StopStream], "not before the stream has stopped");
    feed(&mut rt, Update::Stream { live: false, secs: None });
    assert_eq!(sent(&rt), vec![Cmd::StartStream, Cmd::StartRecord, Cmd::StopStream, Cmd::StopRecord]);
    feed(&mut rt, Update::Record { active: false, path: Some("C:\\Videos\\meet.mp4".into()) });
    assert!(log_has(&rt.state, "Local recording saved: C:\\Videos\\meet.mp4"));

    // Off: neither is sent.
    let mut rt = desk();
    with(&mut rt, |a| {
        connect(a);
        a.start_armed = true;
        crate::ready::start_pressed(a);
    });
    assert_eq!(sent(&rt), vec![Cmd::StartStream]);
}

fn clock_start(rt: &mut Runtime<App>) {
    rt.update(|s, tx| {
        let mut prev = s.meet.clone().expect("a meet");
        prev.clock = None;
        crate::dispatch::meet_changed(s, prev.clone(), tx.clock());
        prev.clock = Some(60);
        crate::dispatch::meet_changed(s, prev, tx.clock());
    });
    rt.frame(1.0 / 60.0);
}

#[test]
fn a_chapter_marks_each_clock_start_only_while_recording() {
    let mut rt = desk();
    with(&mut rt, connect);
    clock_start(&mut rt);
    assert!(!sent(&rt).iter().any(|c| matches!(c, Cmd::RecordChapter(_))), "not recording: {:?}", sent(&rt));
    feed(&mut rt, Update::Record { active: true, path: None });
    clock_start(&mut rt);
    let chapters: Vec<Cmd> = sent(&rt).into_iter().filter(|c| matches!(c, Cmd::RecordChapter(_))).collect();
    assert_eq!(chapters, vec![Cmd::RecordChapter("Mateo Villarreal - Squat 2 - 205 kg".into())]);
    feed(&mut rt, Update::Record { active: false, path: None });
    clock_start(&mut rt);
    assert_eq!(sent(&rt).iter().filter(|c| matches!(c, Cmd::RecordChapter(_))).count(), 1);
}

// ---------------------------------------------------------------- timestamps

#[test]
fn timestamps_come_from_the_recorded_meet_while_live() {
    let lib = tempfile::tempdir().unwrap();
    let mut rt = recorded(lib.path());
    for t in 1..=890u64 {
        step(&mut rt, t);
        if t == 300 {
            // A break on air by hand.
            rt.update(|s, tx| crate::dispatch::dispatch(s, sd_core::Event::Command(sd_model::Command::StartBreak { minutes: 0 }), tx.clock()));
            rt.frame(1.0);
            rt.update(|s, tx| crate::dispatch::dispatch(s, sd_core::Event::Command(sd_model::Command::EndBreak), tx.clock()));
        }
    }
    let marks = rt.state.marks.marks.clone();
    println!("marks: {marks:?}");
    assert_eq!(marks[0], (0, "Start".to_string()));
    assert!(marks.iter().any(|(t, m)| m == "Break" && (295..=310).contains(t)), "{marks:?}");
    assert!(marks.iter().any(|(_, m)| m.contains("Flight ") && ["Squat", "Bench", "Deadlift"].iter().any(|l| m.ends_with(l))), "a flight or lift mark: {marks:?}");
    let text = crate::timestamps::chapters(&rt.state);
    assert!(text.starts_with("0:00 "), "{text}");
    assert!(!rt.state.marks.by_lifter.is_empty());
    println!("youtube:\n{text}\nby lifter: {:?}", &rt.state.marks.by_lifter[..rt.state.marks.by_lifter.len().min(3)]);

    // Saved into the day's folder, with the per-lifter file (Keep every lift is on).
    with(&mut rt, crate::timestamps::save);
    settle(&mut rt);
    let meet = rt.state.lc.meet_name().unwrap_or(&rt.state.meet_name).to_string();
    let day = clips::day_dir(lib.path(), &meet, &clips::wall_now().0);
    let saved = fs::read_to_string(day.join(crate::timestamps::FILE)).unwrap();
    assert!(saved.starts_with("0:00 "));
    let by = fs::read_to_string(day.join(crate::timestamps::BY_LIFTER)).unwrap();
    assert_eq!(by.lines().count(), rt.state.marks.by_lifter.len());

    // Not live: nothing is collected.
    let mut app = App::start();
    connect(&mut app);
    let mut rt = runtime(app);
    let player = playback::open(FIXTURE, None, 1e-9).unwrap();
    rt.update(|s, tx| crate::lc_play::begin(s, player, tx.clock()));
    for t in 1..=200u64 {
        step(&mut rt, t);
    }
    assert!(rt.state.marks.marks.is_empty() && rt.state.marks.by_lifter.is_empty());
}

// ---------------------------------------------------------------- the saved log

fn read_log(dir: &Path) -> String {
    fs::read_to_string(dir.join(format!("{}.log", clips::wall_now().0))).unwrap_or_default()
}

#[test]
fn the_log_writer_saves_every_line_and_prunes_old_files() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("logs");
    fs::create_dir(&dir).unwrap();
    let old = dir.join("2026-09-01.log");
    let recent = dir.join("2026-11-10.log");
    let other = dir.join("notes.txt");
    for p in [&old, &recent, &other] {
        fs::write(p, b"x").unwrap();
    }
    let f = fs::File::options().write(true).open(&old).unwrap();
    f.set_modified(std::time::SystemTime::now() - Duration::from_secs(40 * 24 * 3600)).unwrap();
    let f = fs::File::options().write(true).open(&other).unwrap();
    f.set_modified(std::time::SystemTime::now() - Duration::from_secs(40 * 24 * 3600)).unwrap();
    drop(f);

    let mut rt = desk();
    with(&mut rt, |a| a.logfile = crate::logfile::LogFile::start(dir.clone()));
    with(&mut rt, |a| a.say("First app line."));
    crate::tests::press(&mut rt, "auto-switch-off");
    with(&mut rt, |a| a.say("Second app line."));
    with(&mut rt, |a| a.logfile.finish());
    let text = read_log(&dir);
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines.len(), 3, "{text}");
    assert!(lines[0].ends_with(" First app line."));
    assert!(lines[1].ends_with(" Auto off."), "the engine's line too: {text}");
    assert!(lines[2].ends_with(" Second app line."));
    let stamp = &lines[0][..8];
    assert!(stamp.as_bytes()[2] == b':' && stamp.as_bytes()[5] == b':', "HH:MM:SS: {stamp}");
    assert!(!old.exists(), "older than 30 days: deleted");
    assert!(recent.exists() && other.exists(), "recent logs and other files stay");
    assert_eq!(crate::logfile::prune(&dir, 30, std::time::SystemTime::now()), 0);
}

#[test]
fn a_log_write_failure_is_said_once() {
    let tmp = tempfile::tempdir().unwrap();
    // The folder is a file: nothing can be written.
    let dir = tmp.path().join("logs");
    fs::write(&dir, b"not a folder").unwrap();
    let mut rt = desk();
    with(&mut rt, |a| a.logfile = crate::logfile::LogFile::start(dir.clone()));
    for i in 0..5 {
        with(&mut rt, |a| a.say(format!("Line {i}.")));
        std::thread::sleep(Duration::from_millis(20));
    }
    for _ in 0..50 {
        rt.frame(0.05);
        std::thread::sleep(Duration::from_millis(5));
    }
    let said = rt.state.engine.desk.log.iter().filter(|l| l.text.contains("activity log is not being saved")).count();
    assert_eq!(said, 1, "{:?}", rt.state.engine.desk.log);
    assert!(log_has(&rt.state, "Line 4."), "the on-screen log carries on");
}

#[test]
fn headless_runs_write_no_log() {
    let rt = desk();
    assert!(rt.state.logfile.dir.is_none());
    assert!(rt.state.clips.library.as_os_str().is_empty(), "no library without the real window");
}
