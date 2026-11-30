//! "Run the Auto test" (`autotest.rs`) driven headless through the app's real poll, in simulated
//! time with the simulated OBS: the whole meet and its checklist, Skip (also in a real-roster
//! rehearsal), a rule switched off, and the lifter history kept off disk.

use std::cell::RefCell;
use std::path::PathBuf;

use rune::Runtime;
use sd_model::{Lift, Scene};

use crate::autotest_check::{Item, State, state};
use crate::lifters::{Change, Control, Runner, Starter};
use crate::state::{App, LogClock, Tab};
use crate::tests::{element_label, press, runtime};

/// A fresh app recording what it sends, with a fixed log clock and "today".
fn auto_app() -> App {
    let mut app = App::start();
    app.out.captured = Some(RefCell::new(Vec::new()));
    app.log_clock = LogClock::Fixed("12:43");
    app.lifters.today = Some(crate::scenes_lifters::today());
    app
}

fn started() -> Runtime<App> {
    let mut rt = runtime(auto_app());
    rt.update(|a, tx| crate::autotest::start(a, tx.clock()));
    rt.frame(0.0);
    assert!(crate::autotest::running(&rt.state));
    rt
}

/// What a run saw, frame by frame.
#[derive(Default)]
struct Run {
    /// Scenes sent to the overlay, with the frame's time.
    scenes: Vec<(f64, String)>,
    /// Every log line in order, with the frame's time.
    log: Vec<(f64, String)>,
    /// (lift, flight) in the order they were first on the platform.
    groups: Vec<(Lift, String)>,
    /// Coming up on air with a countdown that a break timer drives.
    countdown_on_coming_up: bool,
    /// For each leaderboard, the round decided last before it went on air.
    boards_after: Vec<(Lift, String, u8)>,
    /// A `state` carried a lifter card (`profile` and `cardSeconds`), and a `prsToday` row.
    card: bool,
    prs: bool,
    secs: f64,
}

impl Run {
    fn logged(&self, text: &str) -> Vec<f64> {
        self.log.iter().filter(|(_, l)| l.contains(text)).map(|(t, _)| *t).collect()
    }

    fn scene_ids(&self) -> Vec<&str> {
        self.scenes.iter().map(|(_, s)| s.as_str()).collect()
    }
}

/// Runs frames of 1 s until `done` or `max_s`.
fn run(rt: &mut Runtime<App>, run: &mut Run, max_s: f64, done: impl Fn(&App) -> bool) {
    let mut last_round: Option<(Lift, String, u8)> = None;
    let start = run.secs;
    while run.secs - start < max_s && !done(&rt.state) {
        rt.frame(1.0);
        run.secs += 1.0;
        let now = run.secs;
        let mut lines: Vec<String> = rt.state.engine.desk.log.drain(..).map(|l| l.text).collect();
        lines.reverse();
        run.log.extend(lines.into_iter().map(|l| (now, l)));
        if let Some(m) = &rt.state.meet {
            if m.lights.is_some() {
                last_round = Some((m.lift, m.flight.clone(), m.attempt));
            }
            let g = (m.lift, m.flight.clone());
            if m.current_id.is_some() && run.groups.last() != Some(&g) {
                run.groups.push(g);
            }
        }
        for v in crate::tests_history::taken(&rt.state) {
            run.card |= v["profile"].is_object() && v["cardSeconds"].as_u64().is_some_and(|s| s > 0);
            run.prs |= v["prsToday"]["rows"].as_array().is_some_and(|r| !r.is_empty());
            if v["type"] == "scene" {
                let id = v["id"].as_str().unwrap_or_default().to_string();
                if id == "live-board"
                    && let Some(r) = &last_round
                {
                    run.boards_after.push(r.clone());
                }
                run.scenes.push((now, id));
            }
        }
        let d = &rt.state.engine.desk;
        run.countdown_on_coming_up |= d.scene == Scene::ComingUp && d.timer_left.is_some_and(|s| s <= sd_core::sim::tour::BREAK_FROM);
    }
}

fn finished(app: &App) -> bool {
    app.tour.as_ref().is_some_and(|t| t.finished)
}

#[test]
fn the_whole_auto_test_runs_and_every_rule_is_seen() {
    let mut rt = started();
    assert!(rt.state.engine.desk.auto, "Auto switched on");
    let mut r = Run::default();
    run(&mut rt, &mut r, 4000.0, finished);
    println!("Auto test unattended: {:.0} s, {:.1} min", r.secs, r.secs / 60.0);
    let app = &rt.state;
    for item in Item::ALL {
        assert_eq!(state(app, item), State::Seen, "{}", item.name());
    }
    assert_eq!(r.logged("Auto test finished. 13 of 13 seen.").len(), 1);
    assert!(r.logged("Auto test: Auto switched on for the test.").len() == 1);

    // Flights A, B, C per lift; squat, bench, deadlift.
    let want: Vec<(Lift, String)> = Lift::ALL.into_iter().flat_map(|l| ["A", "B", "C"].map(|f| (l, f.to_string()))).collect();
    assert_eq!(r.groups, want);

    // Coming up at both lift changes, the flight intro right after it.
    let ids = r.scene_ids();
    let coming: Vec<usize> = ids.iter().enumerate().filter(|(_, s)| **s == "coming-up").map(|(i, _)| i).collect();
    assert_eq!(coming.len(), 2, "{ids:?}");
    for i in coming {
        assert_eq!(ids.get(i + 1).copied(), Some("flight"), "{:?}", &ids[i.saturating_sub(3)..(i + 3).min(ids.len())]);
    }
    // A leaderboard after every flight's third round (the last one gives way to Results).
    for (lift, flight) in want.iter().take(8) {
        assert!(r.boards_after.iter().any(|b| b.0 == *lift && b.1 == *flight && b.2 == 3), "{lift:?} {flight}");
    }
    // The break timer drives Coming up's countdown, and its stop is logged.
    assert_eq!(r.logged("Auto test: a LiftingCast break timer starts now.").len(), 1);
    assert_eq!(r.logged("LiftingCast break timer started, 2 min.").len(), 1);
    assert!(r.countdown_on_coming_up, "the countdown on Coming up");
    assert_eq!(r.logged("LiftingCast break timer stopped.").len(), 1);
    // The data stops once: lost after stale_s, back when it returns.
    let stale_s = f64::from(app.engine.rules.stale_s);
    let paused = r.logged("Auto test: the data pauses for 30 s. Lifter graphics should hide after 20 s.");
    let lost = r.logged("No LiftingCast data for 20 s. Lifter graphics hidden.");
    let back = r.logged("LiftingCast data is back.");
    assert_eq!((paused.len(), lost.len(), back.len()), (1, 1, 1));
    assert!((lost[0] - paused[0] - stale_s).abs() <= 1.0, "lost {} s after the pause", lost[0] - paused[0]);
    assert!((back[0] - paused[0] - 30.0).abs() <= 1.0, "back {} s after the pause", back[0] - paused[0]);
    // Results exactly once, at the end, then Thanks.
    let results: Vec<usize> = ids.iter().enumerate().filter(|(_, s)| **s == "results").map(|(i, _)| i).collect();
    assert_eq!(results.len(), 1, "{ids:?}");
    assert_eq!(ids.get(results[0] + 1).copied(), Some("thanks"));
    assert_eq!(app.engine.desk.scene, Scene::Thanks);
    assert!(app.demo.as_ref().is_some_and(|d| d.sim.is_done()));

    // Nothing reached Attempt, the timings log or the timestamps.
    assert!(crate::attempt_live::blocked(app).is_some());
    assert!(app.timings.log.is_none());
    assert!(app.marks.marks.is_empty() && app.marks.by_lifter.is_empty());
    assert_eq!(app.lifters.starter.created(), 0);

    // The checklist on the Live desk's Rehearsal panel.
    rt.update(|a, _| a.tab = Tab::Live);
    rt.frame(0.1);
    assert_eq!(element_label(&rt, "auto-check-replay").as_deref(), Some("Replay: Seen"));
    assert_eq!(element_label(&rt, "auto-check-stale").as_deref(), Some("Graphics hide on no data: Seen"));
    assert!(rt.find("hand-skip").is_some());

    // Off: Auto goes back off, no meet.
    rt.update(|a, tx| crate::autotest::stop(a, tx.clock()));
    assert!(!crate::autotest::running(&rt.state) && rt.state.demo.is_none() && rt.state.meet.is_none());
    assert!(!rt.state.engine.desk.auto, "Auto back as it was");
    assert!(rt.state.feed.roster.is_none());
}

#[test]
fn a_rule_switched_off_reads_off_and_is_not_counted_as_missing() {
    let mut rt = started();
    let mut r = Run::default();
    run(&mut rt, &mut r, 120.0, |_| false);
    assert_eq!(state(&rt.state, Item::Replay), State::Seen);
    rt.update(|a, _| {
        a.engine.rules.replay = false;
        a.lifters.card = false;
    });
    assert_eq!(state(&rt.state, Item::Replay), State::Off);
    assert_eq!(state(&rt.state, Item::LifterCard), State::Off);
    let line = crate::autotest_check::summary(&rt.state);
    assert!(line.starts_with("Auto test finished. ") && line.contains(" of 11 seen."), "{line}");
    assert!(!line.contains("Replay") && !line.contains("Lifter card"), "{line}");
    assert!(line.contains("Not seen: "), "early on, some are not seen yet: {line}");
    rt.frame(0.1);
    assert_eq!(element_label(&rt, "auto-check-replay").as_deref(), Some("Replay: Off"));
    assert_eq!(element_label(&rt, "auto-check-break-timer").as_deref(), Some("Break timer: Not yet"));
}

#[test]
fn skip_goes_to_the_flight_last_attempt_then_the_leaderboard_and_flight_b_intro() {
    let mut rt = started();
    // The round-end leaderboard is counted here, not the good-lift one.
    rt.update(|a, _| a.engine.rules.board_on_good = false);
    let mut r = Run::default();
    run(&mut rt, &mut r, 5.0, |_| false);
    let before_boards = r.scene_ids().iter().filter(|s| **s == "live-board").count();
    press(&mut rt, "hand-skip");
    let m = rt.state.meet.clone().expect("a meet");
    assert_eq!((m.lift, m.flight.as_str(), m.attempt), (Lift::Squat, "A", 3));
    assert_eq!(m.current_id.as_deref(), m.lifters.last().map(|l| l.id.as_str()));
    let lines: Vec<String> = rt.state.engine.desk.log.iter().map(|l| l.text.clone()).collect();
    assert!(lines.iter().any(|l| l.starts_with("Auto test: skipped to the last lift of flight A in the squat.")), "{lines:?}");
    assert!(!lines.iter().any(|l| l.contains("Replay queued") || l.contains("Flight finished")), "no replay or leaderboard for skipped attempts: {lines:?}");
    // The flight's ending plays out for real.
    run(&mut rt, &mut r, 200.0, |a| a.meet.as_ref().is_some_and(|m| m.flight == "B" && m.clock.is_some()));
    let ids = r.scene_ids();
    assert_eq!(ids.iter().filter(|s| **s == "live-board").count(), before_boards + 1, "{ids:?}");
    let board = ids.iter().position(|s| *s == "live-board").unwrap_or(usize::MAX);
    assert!(ids.iter().skip(board).any(|s| *s == "flight"), "the flight intro after the leaderboard: {ids:?}");
    assert!(ids.contains(&"replay"));
    assert_eq!(rt.state.meet.as_ref().map(|m| (m.lift, m.flight.clone())), Some((Lift::Squat, "B".to_string())));
}

#[test]
fn skipping_through_every_flight_crosses_the_lift_changes_and_ends_with_results_once() {
    let mut rt = started();
    let mut r = Run::default();
    for _ in 0..9 {
        let at = rt.state.meet.as_ref().map(|m| (m.lift, m.flight.clone()));
        rt.update(|a, tx| crate::hand::skip(a, tx.clock()));
        run(&mut rt, &mut r, 400.0, |a| a.meet.as_ref().map(|m| (m.lift, m.flight.clone())) != at || a.demo.as_ref().is_some_and(|d| d.sim.is_done()));
    }
    run(&mut rt, &mut r, 400.0, finished);
    let ids = r.scene_ids();
    assert_eq!(ids.iter().filter(|s| **s == "coming-up").count(), 2, "{ids:?}");
    assert_eq!(ids.iter().filter(|s| **s == "results").count(), 1, "{ids:?}");
    assert_eq!(ids.last().copied(), Some("thanks"));
    let want: Vec<(Lift, String)> = Lift::ALL.into_iter().flat_map(|l| ["A", "B", "C"].map(|f| (l, f.to_string()))).collect();
    assert_eq!(r.groups, want);
    assert_eq!(r.logged("Session finished.").len(), 1);
    assert_eq!(r.logged("Auto test finished.").len(), 1);
}

#[test]
fn skip_works_in_a_real_roster_rehearsal() {
    let mut app = App::start();
    app.out.captured = Some(RefCell::new(Vec::new()));
    crate::scenes_lifters::connected(&mut app, true);
    app.engine.desk.auto = true;
    let mut rt = runtime(app);
    rt.update(|a, tx| crate::rehearsal::start(a, tx.clock()));
    assert!(crate::rehearsal::running(&rt.state));
    crate::tests_history::taken(&rt.state);
    rt.update(|a, _| a.tab = Tab::Live);
    rt.frame(0.1);
    press(&mut rt, "hand-skip");
    let m = rt.state.meet.clone().expect("a meet");
    assert_eq!((m.lift, m.flight.as_str(), m.attempt), (Lift::Squat, "A", 3));
    assert!(crate::tests::log_has(&rt.state, "Rehearsal: skipped to the last lift of flight A in the squat."));
    let mut r = Run::default();
    run(&mut rt, &mut r, 300.0, |a| a.meet.as_ref().is_some_and(|m| m.flight == "B" && m.clock.is_some()));
    assert!(r.scene_ids().contains(&"live-board"), "{:?}", r.scene_ids());
    assert_eq!(rt.state.meet.as_ref().map(|m| m.flight.clone()).as_deref(), Some("B"));
    assert!(rt.state.lifters.dir.is_none());
}

#[test]
fn the_meet_setup_row_starts_and_stops_it_and_it_excludes_the_demo() {
    let mut rt = runtime(auto_app());
    rt.update(|a, _| a.tab = Tab::Setup);
    rt.frame(0.1);
    let note = rt.elements().into_iter().find(|e| e.key.as_deref() == Some("auto-test-note")).and_then(|e| e.text);
    assert!(note.is_some_and(|n| n.contains("Every Automation rule fires at least once") && n.contains("About 47 minutes, or use Skip on the Live desk.") && n.contains("Nothing is sent to LiftingCast.")));
    press(&mut rt, "auto-test-on");
    assert!(crate::autotest::running(&rt.state));
    assert!(crate::tests::log_has(&rt.state, "Auto test on."));
    // The demo row reads Off; its Off changes nothing.
    press(&mut rt, "demo-meet-off");
    assert!(crate::autotest::running(&rt.state));
    // The demo On stops the Auto test (lifters and Auto put back) and starts the demo.
    press(&mut rt, "demo-meet-on");
    assert!(!crate::autotest::running(&rt.state));
    assert!(rt.state.demo.as_ref().is_some_and(|d| !d.sim.is_auto_test()));
    assert!(!rt.state.engine.desk.auto);
    // And the other way round.
    press(&mut rt, "auto-test-on");
    assert!(crate::autotest::running(&rt.state) && rt.state.demo.as_ref().is_some_and(|d| d.sim.is_auto_test()));
    press(&mut rt, "auto-test-off");
    assert!(!crate::autotest::running(&rt.state) && rt.state.demo.is_none());
}

#[test]
fn it_is_refused_while_the_stream_is_live() {
    let mut app = auto_app();
    crate::obs::begin(&mut app, crate::obs::Sink::recorder(), "127.0.0.1:4455".into());
    crate::obs::handle_update(&mut app, sd_obs::Update::Status(sd_obs::Status::Connected { obs_version: "31.0.2".into() }), 0.0);
    crate::obs::handle_update(&mut app, sd_obs::Update::Stream { live: true, secs: Some(10) }, 0.0);
    crate::autotest::start(&mut app, 0.0);
    assert!(!crate::autotest::running(&app));
    assert!(crate::tests::log_has(&app, &format!("Auto test not started. {}", crate::rehearsal::REFUSED)));
    app.tab = Tab::Setup;
    let mut rt = runtime(app);
    rt.frame(0.1);
    assert_eq!(element_label(&rt, "auto-test-refused").as_deref(), Some(crate::rehearsal::REFUSED));
}

#[test]
fn the_invented_history_is_shown_with_high_confidence_and_comp_prs() {
    let mut rt = started();
    let app = &rt.state;
    let roster = app.feed.roster.clone().expect("the invented roster");
    let shown = sd_core::sim::tour::LIFTERS.iter().filter(|p| matches!(crate::history::verdict(app, &roster, p.id).0, crate::history::Shows::Shown("high"))).count();
    assert_eq!(shown, 8);
    let none = sd_core::sim::tour::LIFTERS.iter().find(|p| !p.history).expect("one with no history");
    assert_eq!(crate::history::verdict(app, &roster, none.id).0, crate::history::Shows::HiddenConfidence(sd_attempt::Confidence::None));
    // A lifter card when a lifter is called, and a comp PR on a good third attempt.
    let mut r = Run::default();
    run(&mut rt, &mut r, 1200.0, |_| false);
    assert!(r.card, "a lifter card");
    assert!(r.prs, "a comp PR in prsToday");
}

// ---------------------------------------------------------------- the lookup file stays as it is

fn temp(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("stream-desk-autotest-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("temp dir");
    dir
}

fn listing(dir: &std::path::Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir).map(|d| d.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect()).unwrap_or_default();
    names.sort();
    names
}

#[test]
fn the_lookup_file_is_never_read_into_or_written_while_it_runs() {
    let dir = temp("file");
    let file = dir.join("minventd2026x.json");
    std::fs::write(&file, serde_json::to_vec_pretty(&crate::scenes_lifters::cache()).expect("json")).expect("write");
    let bytes = std::fs::read(&file).expect("read");
    let mut app = auto_app();
    app.lifters.dir = Some(dir.clone());
    app.lifters.runner = Runner::Inline;
    app.lifters.starter = Starter::fake(crate::scenes_lifters::answers());
    crate::scenes_lifters::connected(&mut app, false);
    crate::lifters::poll(&mut app, 0.0);
    assert_eq!(app.lc.meet_id.text, "minventd2026x");
    assert_eq!(app.lifters.control("l07"), Control::Automatic);
    let real_cache = serde_json::to_value(&app.lifters.cache).expect("json");
    assert!(real_cache["people"].get("l07").is_some(), "the real file was loaded");
    let mut rt = runtime(app);
    rt.update(|a, tx| crate::autotest::start(a, tx.clock()));
    assert!(crate::autotest::running(&rt.state));
    assert!(rt.state.lifters.dir.is_none(), "the stand-in has no folder");
    let people = &rt.state.lifters.cache.people;
    assert!(people.get("l07").is_none(), "nothing of the file's");
    assert!(people.get("l7").is_some_and(|p| p.name_key == sd_attempt::name_key("Wren Castellano")), "the invented history");
    let mut r = Run::default();
    run(&mut rt, &mut r, 300.0, |_| false);
    // The Lifters tab's actions on an invented lifter.
    rt.update(|a, tx| {
        let slug = a.lifters.shown_slug("l1").expect("an invented profile");
        crate::lifters::change(a, Change("l1".into(), Control::Always(slug)));
        crate::lifters::change(a, Change("l5".into(), Control::Never));
        crate::lifters::change(a, Change("l7".into(), Control::NotThisPerson));
        crate::lifters::undo(a, "l7");
        crate::history::set_shown(a, "l2", false, tx.clock());
        crate::history::toggle_current(a, tx.clock());
        crate::lifters::save_meets(a, "auto-test-mateo-villarreal", vec![serde_json::json!({"date": "2026-01-01"})]);
        crate::lifters::ask(a);
        crate::lifters::start(a);
        crate::registration::start_fetch(a);
        let table = sd_attempt::table::csv(crate::scenes_lifters::REGISTRATION).unwrap_or_default();
        let cols = table.first().map(|h| sd_attempt::registration::columns(h)).unwrap_or_default();
        if let Ok(p) = crate::registration::preview(a, "invented.csv".into(), table, cols, None) {
            a.lifters.registration.preview = Some(p);
            crate::registration::confirm(a, tx.clock());
        }
        crate::registration::delete(a, tx.clock());
    });
    for _ in 0..5 {
        rt.frame(0.25);
    }
    assert_eq!(rt.state.lifters.starter.created(), 0, "no lookup started");
    assert!(crate::tests::log_has(&rt.state, crate::autotest::NO_LOOKUP));
    run(&mut rt, &mut r, 60.0, |_| false);
    rt.update(|a, tx| crate::autotest::stop(a, tx.clock()));
    for _ in 0..5 {
        rt.frame(0.25);
    }
    assert_eq!(std::fs::read(&file).expect("read"), bytes, "the file's bytes are unchanged");
    assert_eq!(listing(&dir), vec!["minventd2026x.json".to_string()], "no new file");
    // The app's own lifter state is back exactly.
    assert_eq!(rt.state.lifters.dir.as_deref(), Some(dir.as_path()));
    assert_eq!(serde_json::to_value(&rt.state.lifters.cache).expect("json"), real_cache);
    assert_eq!(rt.state.lifters.control("l07"), Control::Automatic);
    assert_eq!(rt.state.lifters.starter.created(), 0);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_meet_from_liftingcast_stops_it_and_puts_the_lifter_state_back() {
    let mut app = auto_app();
    app.lifters.cache = crate::scenes_lifters::cache();
    let real = serde_json::to_value(&app.lifters.cache).expect("json");
    crate::autotest::start(&mut app, 0.0);
    assert!(crate::autotest::running(&app));
    crate::lc::handle_update(&mut app, sd_liftingcast::Update::Roster(crate::scenes_lifters::roster()), 1.0);
    assert!(!crate::autotest::running(&app) && app.demo.is_none());
    assert!(crate::tests::log_has(&app, "LiftingCast sent a meet. The Auto test has stopped."));
    assert_eq!(serde_json::to_value(&app.lifters.cache).expect("json"), real);
    assert_eq!(app.feed.roster.as_ref().map(|r| r.entrants.len()), Some(10), "the meet's own roster");
}
