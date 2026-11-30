//! The registration list (`registration.rs`) on the invented meet: preview and column choices,
//! matching, replace on re-import, assign and skip, privacy (no birth date anywhere but its own
//! file), retention and Delete, "Confirmed by birth date" against the settings and controls, a
//! match ruled out by a birth date, and "Fetch meet histories" as the only caller (a local fake
//! server). Every person is invented.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use sd_attempt::Confidence;
use serde_json::{Value, json};

use crate::lifters::{Change, Control, OnStream, Runner};
use crate::state::App;
use crate::tests_history::{decide_good, meet_app, put_up, taken};

/// Distinctive dates that must never leave the registration file.
const DOB_HOLLIS: &str = "1998-05-01";
const DOB_CORIN: &str = "2012-02-03";

const CSV: &str = "Lifter,Date of birth,State,USAPL #\r\nHollis Quade,5/1/1998,TX,AB123\r\nCorin Basset,2/3/2012,OH,\r\nNobody Onroster,4/5/2001,TX,\r\nAvery Lindqvist,31/12/2001,TX,\r\n";

fn temp(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("stream-desk-registration-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("temp dir");
    dir
}

fn app_with(dir: Option<PathBuf>) -> App {
    let mut app = meet_app();
    app.lifters.registration.runner = Runner::Inline;
    if let Some(d) = dir {
        app.lifters.dir = Some(d);
    }
    app
}

fn import(app: &mut App, dir: &std::path::Path, file: &str, text: &str) {
    let p = dir.join(file);
    std::fs::write(&p, text).unwrap();
    crate::registration::import_from(app, p);
    crate::registration::poll(app, 0.5);
}

fn conf(app: &App, id: &str) -> Confidence {
    let r = crate::lifters::roster(app).unwrap();
    crate::confidence::assess(app, r, id).confidence
}

#[test]
fn the_preview_comes_first_and_shows_the_dates_as_parsed() {
    let dir = temp("preview");
    let mut app = app_with(None);
    import(&mut app, &dir, "entries.csv", CSV);
    let p = app.lifters.registration.preview.clone().expect("a preview");
    assert!(app.lifters.registration.saved.is_none(), "nothing applied yet");
    assert_eq!((p.cols.name, p.cols.birth, p.cols.state, p.cols.member), (Some(0), Some(1), Some(2), Some(3)));
    assert!(p.settled, "31/12/2001 settles day first");
    assert_eq!(p.order, sd_attempt::registration::Order::DayFirst);
    assert_eq!(crate::registration::preview_matched(&app, &p), 3);
    // Day first: the month-first rows are wrong now and say so.
    let bad: Vec<&sd_attempt::registration::Row> = p.rows.iter().filter(|r| matches!(r, sd_attempt::registration::Row::Rejected(..))).collect();
    assert_eq!(bad.len(), 0, "5/1/1998 and 2/3/2012 read as 5 Jan and 2 Mar, both possible: {:?}", p.rows);
    // The operator picks month first: 31/12/2001 is then the row that cannot be read.
    crate::registration::change_preview(&mut app, |_, o| *o = sd_attempt::registration::Order::MonthFirst);
    let p = app.lifters.registration.preview.clone().unwrap();
    assert!(p.rows.iter().any(|r| matches!(r, sd_attempt::registration::Row::Rejected(5, n, _) if n == "Avery Lindqvist")), "{:?}", p.rows);
    // The name column can be changed (to the state, which matches nobody).
    crate::registration::change_preview(&mut app, |c, _| c.name = Some(2));
    assert_eq!(crate::registration::preview_matched(&app, app.lifters.registration.preview.as_ref().unwrap()), 0);
    crate::registration::cancel_preview(&mut app);
    assert!(app.lifters.registration.saved.is_none() && app.lifters.registration.preview.is_none());
}

#[test]
fn rows_match_the_roster_and_a_second_import_replaces_the_first() {
    let dir = temp("match");
    let mut app = app_with(Some(dir.clone()));
    import(&mut app, &dir, "entries.csv", CSV);
    crate::registration::change_preview(&mut app, |_, o| *o = sd_attempt::registration::Order::MonthFirst);
    crate::registration::confirm(&mut app, 1.0);
    crate::registration::poll(&mut app, 1.0);
    let (m, unmatched) = crate::registration::matches(&app);
    assert_eq!(m.keys().cloned().collect::<Vec<_>>(), ["l02", "l07"]);
    assert_eq!(unmatched.len(), 1, "Nobody Onroster");
    let row = app.lifters.registration.saved.as_ref().unwrap().rows[unmatched[0]].row;
    crate::registration::assign(&mut app, row, Some("l04"), 1.5);
    assert_eq!(crate::registration::of(&app, "l04").map(|g| g.name.as_str()), Some("Nobody Onroster"));
    assert!(dir.join("minventd2026x.registration.json").exists());
    // A second import replaces the first.
    import(&mut app, &dir, "second.csv", "Name,YOB\r\nAvery Lindqvist,2001\r\n");
    crate::registration::confirm(&mut app, 2.0);
    let (m, unmatched) = crate::registration::matches(&app);
    assert_eq!((m.keys().cloned().collect::<Vec<_>>(), unmatched.len()), (vec!["l01".to_string()], 0));
    assert_eq!(app.lifters.registration.saved.as_ref().unwrap().file, "second.csv");
    // A file that cannot be read changes nothing.
    import(&mut app, &dir, "bad.csv", "Colour,Size\nred,9\n");
    assert!(app.lifters.registration.message.as_ref().is_some_and(|(_, m)| m.starts_with("Nothing was imported. No column for the name")));
    assert_eq!(app.lifters.registration.saved.as_ref().unwrap().file, "second.csv");
}

fn imported(dir: &std::path::Path) -> App {
    let mut app = app_with(Some(dir.to_path_buf()));
    import(&mut app, dir, "entries.csv", CSV);
    crate::registration::change_preview(&mut app, |_, o| *o = sd_attempt::registration::Order::MonthFirst);
    crate::registration::confirm(&mut app, 1.0);
    crate::registration::poll(&mut app, 1.0);
    app
}

fn hollis_history(app: &mut App) {
    crate::lifters::save_meets(app, "hollis-quade", vec![json!({"date": "2024-06-01", "age": 26}), json!({"date": "2025-06-01", "age_class": "24-34"}), json!({"date": "2023-01-01", "division": "Open"})]);
}

#[test]
fn birth_dates_confirm_a_match_or_rule_it_out() {
    let dir = temp("confirm");
    let mut app = imported(&dir);
    assert_eq!(conf(&app, "l07"), Confidence::High, "no meet history yet");
    hollis_history(&mut app);
    assert_eq!(conf(&app, "l07"), Confidence::Confirmed);
    // Corin Basset, born 2012, has a 2019 result on record: impossible.
    assert_eq!(conf(&app, "l02"), Confidence::Low);
    let r = crate::lifters::roster(&app).unwrap().clone();
    let a = crate::confidence::assess(&app, &r, "l02");
    assert!(a.checks.iter().any(|c| c.reason == "Would have been 7 at a 2019 result on this record"), "{:?}", a.checks);
    // The sheet's state replaces the meet's for that lifter.
    assert!(a.checks.iter().any(|c| c.reason == "Record is from OH, same as this meet"), "{:?}", a.checks);
    let h = crate::confidence::assess(&app, &r, "l07");
    assert!(h.checks.iter().any(|c| c.reason == "Member number on file; the archive has none to compare"));
}

#[test]
fn confirmed_by_birth_date_is_shown_under_every_setting_but_off_and_the_controls_still_win() {
    let dir = temp("settings");
    for setting in OnStream::ALL {
        for control in [Control::Automatic, Control::Never, Control::NotThisPerson] {
            let mut app = imported(&dir);
            hollis_history(&mut app);
            app.lifters.on_stream = setting;
            crate::lifters::change(&mut app, Change("l07".into(), control.clone()));
            let v = put_up(&mut app, "l07", 190.0, 205.0);
            let shown = setting != OnStream::Off && control == Control::Automatic;
            assert_eq!(v.get("profile").is_some(), shown, "{setting:?} {control:?}");
            if shown {
                assert_eq!(v["profile"]["confidence"], "confirmed");
            }
        }
    }
}

/// Every place a birth date must never reach.
#[test]
fn birth_dates_stay_in_their_own_file() {
    let dir = temp("privacy");
    let mut app = imported(&dir);
    hollis_history(&mut app);
    app.marks.marks.push((0, "Start".into()));
    put_up(&mut app, "l07", 190.0, 205.0);
    let d = decide_good(&mut app, "l07");
    let dates = [DOB_HOLLIS, DOB_CORIN, "5/1/1998", "2/3/2012", "1998-05", "05/01/1998"];
    let clean = |what: &str, text: &str| {
        for d in dates {
            assert!(!text.contains(d), "{what} carries a birth date ({d})");
        }
    };
    clean("the last state", &d.to_string());
    for m in taken(&app) {
        clean("a message", &m.to_string());
    }
    let log: Vec<String> = app.engine.desk.log.iter().map(|l| l.text.clone()).collect();
    clean("the activity log", &log.join("\n"));
    let settings = crate::persist::snapshot(&mut app);
    clean("the settings", &serde_json::to_string(&settings).unwrap());
    clean("the settings export", &sd_settings::transfer::export_json(&settings, "2026-11-21").unwrap());
    clean("the timestamps", &crate::timestamps::chapters(&app));
    clean("the lookup cache", &serde_json::to_string(&app.lifters.cache).unwrap());
    let reg = app.lifters.registration.saved.as_ref().unwrap();
    clean("Debug", &format!("{:?} {:?}", reg.rows, reg.rows.iter().map(|r| r.birth).collect::<Vec<_>>()));
    // The UI shows the year only.
    app.tab = crate::state::Tab::Lifters;
    app.lifters.selected = Some("l07".into());
    let mut rt = crate::tests::runtime(app);
    rt.frame(0.1);
    let shown: Vec<String> = rt.elements().into_iter().filter_map(|e| e.text).collect();
    clean("the Lifters tab", &shown.join("\n"));
    assert!(shown.iter().any(|t| t == "Born 1998, 28 on the meet day (registration list)"), "{shown:?}");
    // Only its own file has them.
    let file = std::fs::read_to_string(dir.join("minventd2026x.registration.json")).unwrap();
    assert!(file.contains(DOB_HOLLIS));
}

#[test]
fn delete_and_the_thirty_day_deletion() {
    let dir = temp("delete");
    let mut app = imported(&dir);
    let f = dir.join("minventd2026x.registration.json");
    assert!(f.exists());
    crate::registration::delete(&mut app, 2.0);
    crate::registration::poll(&mut app, 2.0);
    assert!(!f.exists() && app.lifters.registration.saved.is_none());
    // Retention: a file 31 days after its meet goes, one 30 days after stays.
    let old = crate::registration::Saved { meet_date: sd_attempt::Date::from_ymd(2026, 10, 21), ..Default::default() };
    let recent = crate::registration::Saved { meet_date: sd_attempt::Date::from_ymd(2026, 10, 22), ..Default::default() };
    std::fs::write(dir.join("aaa.registration.json"), old.to_json().to_string()).unwrap();
    std::fs::write(dir.join("bbb.registration.json"), recent.to_json().to_string()).unwrap();
    crate::registration::retention(&mut app);
    crate::registration::poll(&mut app, 3.0);
    assert!(!dir.join("aaa.registration.json").exists() && dir.join("bbb.registration.json").exists());
    assert!(crate::tests::log_has(&app, "Deleted the registration data of 1 meet: more than 30 days after the meet."));
}

/// A local stand-in for Attempt's MCP endpoint: answers `lifter_meets` with one page.
fn fake_mcp() -> (String, Arc<Mutex<Vec<Value>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/api/mcp", listener.local_addr().unwrap());
    let seen = Arc::new(Mutex::new(Vec::new()));
    let s2 = seen.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut len = 0usize;
            loop {
                let mut h = String::new();
                if reader.read_line(&mut h).is_err() || h == "\r\n" || h.is_empty() {
                    break;
                }
                if let Some(v) = h.to_ascii_lowercase().strip_prefix("content-length:") {
                    len = v.trim().parse().unwrap_or(0);
                }
            }
            let mut body = vec![0u8; len];
            let _ = reader.read_exact(&mut body);
            let req: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
            s2.lock().unwrap().push(req.clone());
            let sc = json!({"items": [{"date": "2024-06-01", "age": 26}], "next_cursor": null});
            let answer = json!({"jsonrpc": "2.0", "id": req["id"], "result": {"content": [{"type": "text", "text": sc.to_string()}], "structuredContent": sc}}).to_string();
            let mut out = stream;
            let _ = write!(out, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{answer}", answer.len());
        }
    });
    (url, seen)
}

#[test]
fn only_the_button_fetches_meet_histories_and_it_says_how_many_calls() {
    let (url, seen) = fake_mcp();
    let dir = temp("fetch");
    let mut app = imported(&dir);
    app.lifters.registration.mcp_url = url;
    let mut rt = crate::tests::runtime(app);
    for _ in 0..40 {
        rt.frame(90.0);
    }
    rt.update(|a, _| a.tab = crate::state::Tab::Lifters);
    rt.frame(0.5);
    assert!(seen.lock().unwrap().is_empty(), "not at start, on the roster, on opening the tab or over an hour");
    assert_eq!(crate::registration::to_fetch(&rt.state), ["corin-basset", "hollis-quade"]);
    rt.frame(0.6);
    crate::tests::press(&mut rt, "registration-fetch");
    let text = crate::tests::element_label(&rt, "registration-confirm-text").unwrap_or_default();
    assert_eq!(text, "Fetch the meet histories of 2 lifters from Attempt? At most 20 calls (60 if calls time out and are retried). Nothing else is sent.");
    assert!(seen.lock().unwrap().is_empty(), "not before Start");
    rt.frame(0.6);
    crate::tests::press(&mut rt, "registration-fetch-start");
    for _ in 0..500 {
        // The client spaces its calls in real time (2 a second).
        std::thread::sleep(std::time::Duration::from_millis(20));
        rt.frame(0.05);
        if !rt.state.lifters.registration.fetching() {
            break;
        }
    }
    let reqs = seen.lock().unwrap().clone();
    assert_eq!(reqs.len(), 2);
    for r in &reqs {
        assert_eq!(r["params"]["name"], "lifter_meets");
        let t = r.to_string();
        assert!(!t.contains(DOB_HOLLIS) && !t.contains("1998") && !t.contains(DOB_CORIN), "no birth date in a request: {t}");
    }
    assert!(sd_attempt::meets::saved(&rt.state.lifters.cache, "hollis-quade").is_some(), "kept with the lookup");
    assert!(crate::registration::to_fetch(&rt.state).is_empty(), "nothing left to fetch");
}
