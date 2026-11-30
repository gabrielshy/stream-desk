//! The Lifters tab (`lifters.rs`, `ui/lifters.rs`): a lookup starts only from its button and
//! only covers people with no saved result; the saved lookup loads as it is and controls
//! survive a restart; the weigh-in sheet's contents; the evidence checks; Up and Down.

use std::path::PathBuf;

use rune::Key;
use serde_json::Value;
use sd_attempt::{Confidence, Date, TrustLevel};
use sd_liftingcast::Update;

use crate::lc::handle_update;
use crate::lifters::{Change, Control, Runner, Starter};
use crate::scenes_lifters::{answers, cache, connected, roster, today};
use crate::state::{App, Tab};
use crate::tests::{key, runtime};

/// A press, after a pause: two presses within the double-click interval are not two presses.
fn press(rt: &mut rune::Runtime<App>, key: &str) {
    rt.frame(0.6);
    crate::tests::press(rt, key);
}

fn conf(app: &App, id: &str) -> Confidence {
    let r = crate::lifters::roster(app).expect("a roster");
    crate::confidence::assess(app, r, id).confidence
}

fn created(app: &App) -> u32 {
    app.lifters.starter.created()
}

fn temp(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("stream-desk-lifters-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("temp dir");
    dir
}

/// An app whose lookups are fake and whose file work runs in place, in `dir` when given.
fn app_in(dir: Option<PathBuf>) -> App {
    let mut app = App::start();
    app.lifters.starter = Starter::fake(answers());
    app.lifters.runner = Runner::Inline;
    app.lifters.dir = dir;
    app.lifters.today = Some(today());
    app
}

#[test]
fn no_lookup_starts_except_from_the_button_and_it_covers_only_unsaved_people() {
    let mut rt = runtime(app_in(None));
    assert_eq!(created(&rt.state), 0, "not at start");
    rt.update(|a, _| {
        a.lifters.starter = Starter::fake(answers());
        connected(a, true);
    });
    rt.frame(0.5);
    assert_eq!(created(&rt.state), 0, "not when the roster loads");
    press(&mut rt, "tab-lifters");
    assert_eq!(rt.state.tab, Tab::Lifters);
    for _ in 0..20 {
        rt.frame(0.25);
    }
    assert_eq!(created(&rt.state), 0, "not when the tab opens");
    // The confirmation says how many and how many calls, and still calls nothing.
    press(&mut rt, "lookup");
    assert!(rt.state.lifters.confirming);
    assert_eq!(created(&rt.state), 0, "not before Start lookup");
    let label = crate::tests::element_label(&rt, "lookup-confirm-text").unwrap_or_default();
    assert!(label.starts_with("Look up 1 lifter with no saved result on Attempt? At most 7 calls (21 if"), "{label}");
    // Cancel: nothing.
    press(&mut rt, "lookup-cancel");
    assert!(!rt.state.lifters.confirming);
    assert_eq!(created(&rt.state), 0);
    press(&mut rt, "lookup");
    press(&mut rt, "lookup-start");
    assert_eq!(created(&rt.state), 1);
    for _ in 0..10 {
        rt.frame(0.1);
    }
    let Starter::Fake { asked, .. } = &rt.state.lifters.starter else { panic!("fake") };
    assert_eq!(asked, &["l10".to_string()], "only the lifter with no saved result");
    assert!(!rt.state.lifters.running());
    assert_eq!(conf(&rt.state, "l10"), Confidence::None);
    assert!(rt.state.lifters.matched("l10").is_some(), "looked up now");
    assert_eq!(conf(&rt.state, "l02"), Confidence::Medium, "saved results untouched");
    // Nothing left to look up: the button is disabled.
    assert!(crate::lifters::to_look_up(&rt.state).is_empty());
    press(&mut rt, "lookup");
    assert!(!rt.state.lifters.confirming);
    assert_eq!(created(&rt.state), 1);
}

#[test]
fn a_lookup_can_be_cancelled_and_keeps_what_it_finished() {
    let mut app = app_in(None);
    connected(&mut app, false);
    app.lifters.starter = Starter::fake(answers());
    let n = crate::lifters::to_look_up(&app).len();
    assert_eq!(n, 10, "nothing saved: everyone");
    crate::lifters::ask(&mut app);
    crate::lifters::start(&mut app);
    // Three updates in (progress, one person, progress), then Cancel.
    for _ in 0..3 {
        crate::lifters::poll(&mut app, 0.0);
    }
    assert_eq!(app.lifters.progress, Some((1, 10)));
    crate::lifters::cancel(&mut app);
    for _ in 0..5 {
        crate::lifters::poll(&mut app, 0.0);
    }
    assert!(!app.lifters.running());
    assert!(app.lifters.finished.as_deref().unwrap_or("").starts_with("Lookup cancelled."), "{:?}", app.lifters.finished);
    assert_eq!(crate::lifters::to_look_up(&app).len(), 9, "the one finished is kept");
}

/// A cache file as the format 1 code writes it, from the invented lookup (no trust levels).
fn write_v1(dir: &std::path::Path) -> Value {
    let mut c = cache();
    for id in ["l01", "l05", "l06", "l08", "l09"] {
        c.set_trust(id, TrustLevel::Undecided);
        c.set_hidden(id, false);
    }
    let v = serde_json::to_value(&c).unwrap();
    std::fs::write(dir.join("minventd2026x.json"), serde_json::to_vec_pretty(&v).unwrap()).unwrap();
    v
}

#[test]
fn a_saved_format_1_lookup_loads_unchanged_and_needs_no_new_lookup() {
    let dir = temp("v1");
    let original = write_v1(&dir);
    let bytes = std::fs::read(dir.join("minventd2026x.json")).unwrap();
    let mut app = app_in(Some(dir.clone()));
    connected(&mut app, false);
    crate::lifters::poll(&mut app, 0.0);
    assert_eq!(serde_json::to_value(&app.lifters.cache).unwrap(), original, "loaded as it is");
    assert_eq!(std::fs::read(dir.join("minventd2026x.json")).unwrap(), bytes, "reading never writes");
    assert_eq!(created(&app), 0);
    assert_eq!(conf(&app, "l07"), Confidence::High);
    assert_eq!(conf(&app, "l02"), Confidence::Medium);
    assert_eq!(conf(&app, "l03"), Confidence::Low);
    assert_eq!(conf(&app, "l04"), Confidence::None);
    assert_eq!(app.lifters.matched("l10"), None, "not looked up");
    assert_eq!(app.lifters.control("l01"), Control::Automatic, "no marks in this file");
    assert_eq!(app.lifters.lookup_date(), Date::from_ymd(2026, 11, 20));
}

#[test]
fn decisions_survive_a_restart_and_keep_the_rest_of_the_file() {
    let dir = temp("restart");
    let original = write_v1(&dir);
    let mut app = app_in(Some(dir.clone()));
    connected(&mut app, false);
    crate::lifters::poll(&mut app, 0.0);
    crate::lifters::change(&mut app, Change("l02".into(), Control::Always("corin-basset".into())));
    crate::lifters::change(&mut app, Change("l07".into(), Control::Never));
    crate::lifters::change(&mut app, Change("l06".into(), Control::NotThisPerson));
    crate::lifters::poll(&mut app, 0.0);
    drop(app);

    let mut again = app_in(Some(dir.clone()));
    connected(&mut again, false);
    crate::lifters::poll(&mut again, 0.0);
    let l = &again.lifters;
    assert_eq!(l.control("l02"), Control::Always("corin-basset".into()));
    assert_eq!(l.control("l07"), Control::Never);
    assert_eq!(l.control("l06"), Control::NotThisPerson);
    // Everything else in the file is as it was.
    let now: Value = serde_json::from_slice(&std::fs::read(dir.join("minventd2026x.json")).unwrap()).unwrap();
    assert_eq!(now["lifters"], original["lifters"]);
    for (id, p) in original["people"].as_object().unwrap() {
        for (k, v) in p.as_object().unwrap() {
            if k != "decision" && k != "hidden" {
                assert_eq!(&now["people"][id][k], v, "{id}.{k}");
            }
        }
    }
    assert_eq!(created(&again), 0);
}

#[test]
fn the_weigh_in_sheet_lists_every_lifter_by_lot_with_the_profile_shown() {
    let mut app = app_in(None);
    connected(&mut app, true);
    let sheet = crate::weighin::sheet(&app).expect("a roster");
    let lines: Vec<&str> = sheet.split("\r\n").filter(|l| !l.is_empty()).collect();
    assert_eq!(lines[0], "\"Lot\",\"Name\",\"Class\",\"Team\",\"Last meet on record\",\"Last meet date\",\"Best total on record (kg)\",\"Confidence\"");
    assert_eq!(lines.len(), 11);
    let lots: Vec<u32> = lines[1..].iter().map(|l| l.split(',').next().unwrap().trim_matches('"').parse().unwrap()).collect();
    let mut sorted = lots.clone();
    sorted.sort_unstable();
    assert_eq!(lots, sorted, "by lot");
    let row = |name: &str| lines.iter().find(|l| l.contains(name)).copied().unwrap_or_default();
    assert_eq!(row("Avery Lindqvist"), "\"3\",\"Avery Lindqvist\",\"Women's Raw Open 63 kg\",\"Bayou Barbell\",\"Spring Invitational\",\"2026-03-14\",\"390\",\"High\"");
    // A suggestion and a check show the profile the tab shows; rejected, not found and not
    // looked up show none.
    assert!(row("Corin Basset").ends_with("\"Buckeye Open\",\"2019-04-06\",\"605\",\"Medium\""));
    assert!(row("Delphine Arkwright").ends_with("\"Harvest Classic\",\"2025-10-11\",\"415\",\"Low\""));
    for name in ["Gideon Marlowe", "Emeric Tollan", "Kesia Fairbrook"] {
        assert!(row(name).ends_with("\"\",\"\",\"\",\"\""), "{name}: {}", row(name));
    }
    // The chosen candidate of a check is the one on the sheet.
    app.lifters.picked.insert("l03".into(), "delphine-arkwright-1".into());
    let sheet = crate::weighin::sheet(&app).unwrap();
    assert!(sheet.contains("\"Coastal Open\",\"2022-06-04\",\"340\""));
}

#[test]
fn the_evidence_lists_every_check_with_its_reason() {
    let mut app = app_in(None);
    connected(&mut app, true);
    let r = crate::lifters::roster(&app).unwrap().clone();
    let a = crate::confidence::assess(&app, &r, "l02");
    let reasons: Vec<&str> = a.checks.iter().map(|c| c.reason.as_str()).collect();
    assert!(reasons.contains(&"Record is from OH"), "{reasons:?}");
    assert!(reasons.contains(&"No meet on record since 2019"), "{reasons:?}");
    assert!(reasons.contains(&"Division has no age band: not checked"), "{reasons:?}");
    let a = crate::confidence::assess(&app, &r, "l07");
    assert!(a.checks.iter().any(|c| c.reason == "Record is from TX, same as this meet"));
    assert!(a.checks.iter().any(|c| c.reason == "Today's openers fit the record"));
}

#[test]
fn a_teen_division_rules_out_an_old_record() {
    let mut app = app_in(None);
    connected(&mut app, true);
    let mut r = app.feed.roster.clone().unwrap();
    for e in r.entrants.iter_mut().filter(|e| e.lifter_id == "l07") {
        e.division = "Men's Raw Teen I (14-15)".into();
    }
    // Hollis Quade's record has a best from 2026 only: a 14 to 15 year old could have lifted then.
    handle_update(&mut app, Update::Roster(r.clone()), 0.5);
    assert_eq!(conf(&app, "l07"), Confidence::High);
    // A record with a result from 2019: impossible for a 14 to 15 year old.
    let slug = "hollis-quade";
    if let Some(l) = app.lifters.cache.lifters.get_mut(slug) {
        l.record.bests[0].total_date = Some("2019-05-04".into());
    }
    assert_eq!(conf(&app, "l07"), Confidence::Low);
    let a = crate::confidence::assess(&app, &r, "l07");
    assert!(a.checks.iter().any(|c| c.reason == "Record has a result from 2019, when a 14 to 15 year old today would have been 7 to 8"), "{:?}", a.checks);
}

#[test]
fn the_control_and_the_filter_on_the_tab_and_up_and_down_move_the_list() {
    let mut app = app_in(None);
    connected(&mut app, true);
    app.tab = Tab::Lifters;
    app.lifters.selected = Some("l02".into());
    let mut rt = runtime(app);
    // The controls are at the top of the evidence panel (see the layout test below).
    rt.frame(1.0);
    press(&mut rt, "evidence-control-always show");
    assert_eq!(rt.state.lifters.control("l02"), Control::Always("corin-basset".into()));
    press(&mut rt, "evidence-control-never show");
    assert_eq!(rt.state.lifters.control("l02"), Control::Never);
    press(&mut rt, "evidence-undo");
    assert_eq!(rt.state.lifters.control("l02"), Control::Always("corin-basset".into()), "Undo goes back one step");
    press(&mut rt, "evidence-control-automatic");
    assert_eq!(rt.state.lifters.control("l02"), Control::Automatic);
    press(&mut rt, "evidence-reject");
    assert_eq!(rt.state.lifters.control("l02"), Control::NotThisPerson);
    key(&mut rt, Key::Down);
    assert_eq!(rt.state.lifters.selected.as_deref(), Some("l03"));
    key(&mut rt, Key::Up);
    key(&mut rt, Key::Up);
    assert_eq!(rt.state.lifters.selected.as_deref(), Some("l01"));
    key(&mut rt, Key::Up);
    assert_eq!(rt.state.lifters.selected.as_deref(), Some("l01"), "stays at the top");
    // Several candidates: picking one is Always show.
    rt.update(|a, _| a.lifters.selected = Some("l03".into()));
    rt.frame(0.1);
    rt.update(|_, tx| tx.scroll_into_view("evidence-candidates"));
    rt.frame(1.0);
    press(&mut rt, "evidence-candidates-candidate 2");
    assert_eq!(rt.state.lifters.control("l03"), Control::Always("delphine-arkwright-1".into()));
    press(&mut rt, "lifters-filter-low");
    let listed: Vec<String> = crate::lifters::listed(&rt.state).iter().map(|e| e.lifter_id.clone()).collect();
    assert_eq!(listed, ["l03"]);
    let counts = crate::ui::lifters::counts(&rt.state);
    assert!(counts.starts_with("10 lifters · "), "{counts}");
    assert!(counts.ends_with(" shown"), "{counts}");
    assert_eq!(created(&rt.state), 0);
}

#[test]
fn the_roster_carries_what_the_lookup_needs() {
    let r = roster();
    let p = crate::lifters::person(r.first_entry("l01").unwrap(), &r);
    assert_eq!(p.sex, Some(sd_attempt::Sex::Female));
    assert_eq!(p.raw_or_equipped, Some(sd_attempt::Equipment::Raw));
    assert_eq!(p.federation.as_deref(), Some("USAPL"));
    assert_eq!(p.opening_total_hint, Some(127.5 + 80.0 + 150.0));
    // Pounds are given to the lookup in kilograms.
    let mut lb = r.clone();
    lb.units = "LB".into();
    let p = crate::lifters::person(lb.first_entry("l01").unwrap(), &lb);
    assert!((p.opening_total_hint.unwrap() - 357.5 / 2.204_622_6).abs() < 0.01);
    let mut app = app_in(None);
    handle_update(&mut app, Update::Roster(r), 0.0);
    assert_eq!(crate::lifters::to_look_up(&app).len(), 10);
}

#[test]
fn the_evidence_controls_are_on_the_first_screen_at_both_sizes() {
    for (w, h) in [(1440.0, 900.0), (1280.0, 720.0)] {
        let mut app = app_in(None);
        connected(&mut app, true);
        app.tab = Tab::Lifters;
        app.lifters.selected = Some("l02".into());
        let mut rt = rune::Runtime::new(app, crate::ui::view, (w, h), rune::Env { system_dark: true, scale: 1.0 });
        rt.poll = Some(crate::dispatch::poll);
        rt.frame(0.0);
        rt.frame(0.1);
        let at = |rt: &rune::Runtime<App>, k: &str| rt.find(k).unwrap_or_else(|| panic!("no {k}"));
        let (name, status, history) = (at(&rt, "evidence-name"), at(&rt, "evidence-status"), at(&rt, "evidence-history"));
        let (control, reject) = (at(&rt, "evidence-control-never show"), at(&rt, "evidence-reject"));
        let checks = at(&rt, "evidence-checks");
        println!("{w}x{h}: name y {:.0}, confidence y {:.0}, history y {:.0}, control y {:.0}, not this person y {:.0}, checks y {:.0}", name.1, status.1, history.1, control.1, reject.1, checks.1);
        for (k, (_, y)) in [("control", control), ("not this person", reject)] {
            assert!(y > 0.0 && y < h - 40.0, "{k} at y {y} is not on the first screen at {w}x{h}");
        }
        assert!(name.1 < status.1 && status.1 < history.1 && history.1 < control.1 && control.1 < checks.1, "name, confidence, history, controls, then the evidence");
        // A press works without scrolling.
        crate::tests::press(&mut rt, "evidence-control-never show");
        assert_eq!(rt.state.lifters.control("l02"), Control::Never);
    }
}

#[test]
fn a_lifter_with_no_profile_gets_no_profile_field_at_all() {
    // Contract note: someone merely not found on Attempt gets no `profile` (so a pack's "First
    // meet on record" card never shows for them).
    let mut app = app_in(None);
    connected(&mut app, true);
    let r = crate::lifters::roster(&app).expect("a roster").clone();
    let nobody = crate::lifters::lifters_of(&r).into_iter().find(|e| matches!(app.lifters.matched(&e.lifter_id), Some(sd_attempt::Match::None { .. }) | None)).map(|e| e.lifter_id.clone());
    let id = nobody.expect("the invented roster has a lifter with no profile");
    let meet = crate::tests_history::meet_on(&r, &id, 1);
    app.feed.roster = Some(r);
    crate::dispatch::meet_changed(&mut app, meet, 0.0);
    let json = crate::overlay_state::build(&mut app).expect("a state");
    let v: Value = serde_json::from_str(&json).unwrap();
    assert_eq!(v["currentId"].as_str(), Some(id.as_str()));
    assert!(v.get("profile").is_none(), "no profile for a lifter with none: {}", v.get("profile").map(Value::to_string).unwrap_or_default());
}
