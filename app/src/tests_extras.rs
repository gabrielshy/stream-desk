//! The commentator page switch (`commentary.rs`, a fake listener: nothing is bound), editable
//! sponsor names (`sponsors.rs`), which attempt an update decided (`decided.rs`) and the clip
//! library's free space (`obs_health::library_space`).

use std::cell::RefCell;
use std::net::Ipv4Addr;
use std::sync::Arc;

use rune::Runtime;
use sd_liftingcast::Update;
use sd_model::{Entrant, MeetState, Roster, Verdict};
use sd_settings::{MemorySecrets, Settings, SettingsFile};
use serde_json::Value;

use crate::commentary::{self, Listener, State};
use crate::persist::{self, Persist, Runner};
use crate::ready::Level;
use crate::state::{App, LogClock, Tab};
use crate::tests::{log_has, on_tab, press, runtime, with};

fn text_of(rt: &Runtime<App>, key: &str) -> Option<String> {
    rt.elements().into_iter().find(|e| !e.exiting && e.key.as_deref() == Some(key)).and_then(|e| e.text)
}

fn status_text(rt: &Runtime<App>, key: &str) -> Option<String> {
    crate::tests::element_label(rt, key)
}

/// A window tall enough that the whole Meet setup right column is on screen (presses land).
fn tall(app: App) -> Runtime<App> {
    let mut rt = Runtime::new(app, crate::ui::view, (1440.0, 2600.0), rune::Env { system_dark: true, scale: 1.0 });
    rt.on_key = Some(crate::keys::on_key);
    rt.poll = Some(crate::dispatch::poll);
    rt.frame(0.0);
    rt
}

fn fake_counts(app: &App) -> (u32, u32) {
    match &app.commentary.listener {
        Listener::Fake { starts, stops, .. } => (*starts, *stops),
        _ => panic!("not a fake"),
    }
}

fn setup_with_fake(port_in_use: bool) -> Runtime<App> {
    let mut app = App::start();
    app.commentary.listener = Listener::Fake { starts: 0, stops: 0, port_in_use, addresses: vec![Ipv4Addr::LOCALHOST, Ipv4Addr::new(192, 168, 1, 20)], clients: 3 };
    on_tab(tall(app), Tab::Setup)
}

// ---------------------------------------------------------------- 1. the commentator page

#[test]
fn the_switch_starts_and_stops_the_listener_and_shows_the_address() {
    let mut rt = setup_with_fake(false);
    assert_eq!(rt.state.commentary.state, State::Off);
    assert!(rt.find("commentary-url-0").is_none());
    press(&mut rt, "commentary-on");
    rt.frame(0.1);
    assert_eq!(fake_counts(&rt.state), (1, 0));
    assert_eq!(rt.state.commentary.state, State::On(vec![Ipv4Addr::new(192, 168, 1, 20)]), "loopback is never shown");
    assert_eq!(crate::tests::element_label(&rt, "commentary-url-0").as_deref(), Some("Address for a tablet"));
    assert!(rt.elements().iter().any(|e| e.text.as_deref() == Some("http://192.168.1.20:4780/")));
    assert!(rt.find("commentary-url-1").is_none());
    assert_eq!(status_text(&rt, "commentary-viewers").as_deref(), Some("3 connected"));
    assert!(rt.find("commentary-copy").is_some());
    assert_eq!(text_of(&rt, "commentary-caption").as_deref(), Some(commentary::CAPTION));
    assert!(log_has(&rt.state, "Commentator page on at http://192.168.1.20:4780/."));
    press(&mut rt, "commentary-off");
    rt.frame(0.1);
    assert_eq!(fake_counts(&rt.state), (1, 1));
    assert_eq!(rt.state.commentary.state, State::Off);
    assert!(rt.find("commentary-url-0").is_none());
}

#[test]
fn a_port_in_use_is_said_plainly_and_the_switch_stays_on() {
    let mut rt = setup_with_fake(true);
    press(&mut rt, "commentary-on");
    rt.frame(0.1);
    assert!(rt.state.commentary.on, "the setting stays on");
    assert!(matches!(&rt.state.commentary.state, State::Failed(w) if w.contains("port 4780 is in use")));
    assert!(log_has(&rt.state, "Commentator page not served: port 4780 is in use by another program."));
    let shown = status_text(&rt, "commentary-status").unwrap_or_default();
    assert_eq!(shown, "Not served: port 4780 is in use by another program. Switch it Off and On to try again.");
}

#[test]
fn no_network_says_to_connect_one() {
    let mut app = App::start();
    app.commentary.listener = commentary::Commentary::fake(vec![Ipv4Addr::UNSPECIFIED], 0);
    let mut rt = on_tab(tall(app), Tab::Setup);
    press(&mut rt, "commentary-on");
    rt.frame(0.1);
    assert_eq!(status_text(&rt, "commentary-status").as_deref(), Some("Connect this computer to a network first."));
    // The real probe never gives loopback or 0.0.0.0 either.
    assert!(commentary::local_addresses().iter().all(|a| !a.is_loopback() && !a.is_unspecified()));
}

#[test]
fn a_saved_on_starts_it_at_launch_and_is_kept() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("Stream Desk").join("settings.json");
    SettingsFile::at(&path).save(&Settings { commentary: true, ..Settings::default() }).unwrap();
    let mut app = App::start();
    app.log_clock = LogClock::Fixed("12:43");
    app.commentary.listener = commentary::Commentary::fake(vec![Ipv4Addr::new(10, 0, 0, 7)], 0);
    app.persist = Persist::new(Some(SettingsFile::at(&path)), Arc::new(MemorySecrets::new()), Runner::Inline);
    persist::start(&mut app);
    let mut rt = runtime(app);
    rt.frame(0.1);
    assert!(rt.state.commentary.on);
    assert_eq!(fake_counts(&rt.state), (1, 0), "started once at launch");
    assert_eq!(rt.state.commentary.state, State::On(vec![Ipv4Addr::new(10, 0, 0, 7)]));
    for _ in 0..30 {
        rt.frame(0.1);
    }
    // Switched off, the file says so.
    with(&mut rt, |a| commentary::set(a, false));
    for _ in 0..30 {
        rt.frame(0.1);
    }
    assert!(!SettingsFile::at(&path).load().settings.commentary);
}

#[test]
fn headless_runs_never_bind_it() {
    let mut app = App::start();
    assert!(matches!(app.commentary.listener, Listener::None));
    commentary::set(&mut app, true);
    commentary::poll(&mut app, 0.0);
    assert_eq!(app.commentary.state, State::Failed("Not served in this window.".into()));
    assert!(app.out.server.is_none());
}

// ---------------------------------------------------------------- 2. sponsor names

fn with_pack() -> App {
    let mut app = App::start();
    crate::pack::dev_for_scene(&mut app);
    app.out.captured = Some(RefCell::new(Vec::new()));
    crate::sponsors::sync(&mut app);
    app
}

fn sponsor_messages(app: &App) -> Vec<Vec<String>> {
    let Some(log) = &app.out.captured else { return Vec::new() };
    log.borrow_mut()
        .drain(..)
        .filter_map(|s| serde_json::from_str::<Value>(&s).ok())
        .filter(|v| v["type"] == "sponsors")
        .map(|v| v["names"].as_array().into_iter().flatten().filter_map(|n| n.as_str().map(String::from)).collect())
        .collect()
}

fn set_row(app: &mut App, i: usize, text: &str) {
    app.sponsors.rows[i].replace_text(text);
    crate::sponsors::edited(app);
}

#[test]
fn edited_names_reach_the_overlay_at_once_and_reset_brings_the_packs_back() {
    let mut app = with_pack();
    let pack = crate::sponsors::pack_names(&app);
    assert_eq!(pack, ["Title Sponsor", "Equipment Partner", "Local Sponsor"]);
    sponsor_messages(&app);
    set_row(&mut app, 1, "  Texas Barbell Co.  ");
    set_row(&mut app, 2, "");
    assert_eq!(sponsor_messages(&app).last().cloned(), Some(vec!["Title Sponsor".to_string(), "Texas Barbell Co.".into()]), "trimmed, the empty row skipped");
    crate::sponsors::remove_row(&mut app, 0);
    assert_eq!(sponsor_messages(&app).last().cloned(), Some(vec!["Texas Barbell Co.".to_string()]));
    assert!(crate::sponsors::edited_here(&app));
    // Everything sent again (a new pack or the server starting) carries the edited list.
    crate::overlay::send_all(&mut app, 0.0);
    assert_eq!(sponsor_messages(&app), [vec!["Texas Barbell Co.".to_string()]]);
    crate::sponsors::reset(&mut app);
    assert_eq!(sponsor_messages(&app), std::slice::from_ref(&pack));
    assert!(!crate::sponsors::edited_here(&app));
    assert_eq!(app.sponsors.rows.iter().map(|r| r.text.clone()).collect::<Vec<_>>(), pack);
}

#[test]
fn at_most_twenty_names_of_sixty_characters() {
    let mut app = with_pack();
    for _ in 0..30 {
        crate::sponsors::add_row(&mut app);
    }
    assert_eq!(app.sponsors.rows.len(), crate::sponsors::MAX_NAMES);
    let long = "A".repeat(75);
    set_row(&mut app, 3, &long);
    assert_eq!(app.sponsors.rows[3].text.chars().count(), 60, "the field is cut too");
    for i in 4..20 {
        set_row(&mut app, i, &format!("Sponsor {i}"));
    }
    let names = crate::sponsors::names(&app);
    assert_eq!(names.len(), 20);
    assert!(names.iter().all(|n| n.chars().count() <= 60));
    assert_eq!(crate::sponsors::clean(&[" a ", "", "   ", &"é".repeat(70)]), vec!["a".to_string(), "é".repeat(60)]);
    let many: Vec<String> = (0..30).map(|i| format!("S{i}")).collect();
    assert_eq!(crate::sponsors::clean(&many).len(), 20);
}

#[test]
fn the_placeholder_line_goes_once_no_shown_name_is_a_placeholder() {
    let mut app = with_pack();
    let line = |app: &App| crate::ready::checks(app)[0].text.clone();
    assert!(line(&app).contains("sponsor names are placeholders"), "{}", line(&app));
    set_row(&mut app, 0, "Rogue Fitness");
    set_row(&mut app, 1, "Texas Barbell Co.");
    assert!(line(&app).contains("sponsor names are placeholders"), "one placeholder is still shown");
    crate::sponsors::remove_row(&mut app, 2);
    assert!(!line(&app).contains("placeholders"), "{}", line(&app));
    assert_eq!(crate::ready::checks(&app)[0].level, Level::Warn, "the web fonts line remains");
}

#[test]
fn edited_names_are_saved_per_pack_and_used_after_a_restart() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("Stream Desk").join("settings.json");
    let mut first = Settings::default();
    first.sponsors.insert("other-pack".into(), vec!["Other".into()]);
    SettingsFile::at(&path).save(&first).unwrap();
    let open = || {
        let mut app = App::start();
        app.persist = Persist::new(Some(SettingsFile::at(&path)), Arc::new(MemorySecrets::new()), Runner::Inline);
        persist::start(&mut app);
        let mut rt = runtime(app);
        rt.frame(0.1);
        with(&mut rt, crate::pack::dev_for_scene);
        rt.frame(0.1);
        rt
    };
    let mut rt = open();
    assert_eq!(crate::sponsors::names(&rt.state), ["Title Sponsor", "Equipment Partner", "Local Sponsor"], "the other pack's list is not used");
    with(&mut rt, |a| set_row(a, 0, "Rogue Fitness"));
    for _ in 0..30 {
        rt.frame(0.1);
    }
    let saved = SettingsFile::at(&path).load().settings.sponsors;
    assert_eq!(saved.get("stream-desk-demo").cloned(), Some(vec!["Rogue Fitness".to_string(), "Equipment Partner".into(), "Local Sponsor".into()]));
    assert_eq!(saved.get("other-pack").cloned(), Some(vec!["Other".to_string()]));
    drop(rt);
    let rt = open();
    assert_eq!(crate::sponsors::names(&rt.state)[0], "Rogue Fitness");
    assert_eq!(rt.state.sponsors.rows[0].text, "Rogue Fitness", "the rows show the saved list");
}

#[test]
fn an_overlay_that_connects_later_gets_the_edited_names() {
    let server = sd_server::start(sd_server::Config { root: std::path::PathBuf::new(), port: 0 }).expect("server on a free port");
    let port = server.addr().port();
    let mut app = with_pack();
    app.out.captured = None;
    app.out.server = Some(Arc::new(server));
    set_row(&mut app, 0, "Rogue Fitness");
    let mut rt = runtime(app);
    rt.frame(0.1);
    let mut client = crate::tests_timer::overlay_connect(port);
    rt.frame(0.1);
    let msgs = crate::tests_timer::overlay_read(&mut client);
    let s = msgs.iter().rev().find(|m| m["type"] == "sponsors").unwrap_or_else(|| panic!("{msgs:?}"));
    assert_eq!(s["names"][0], "Rogue Fitness");
}

#[test]
fn the_sponsor_rows_are_editable_on_meet_setup() {
    let mut app = App::start();
    crate::pack::dev_for_scene(&mut app);
    let mut rt = on_tab(tall(app), Tab::Setup);
    rt.frame(0.0);
    assert_eq!(crate::tests::element_label(&rt, "sponsor-0").as_deref(), Some("Sponsor 1"));
    assert!(rt.find("sponsor-0-placeholder").is_some());
    press(&mut rt, "sponsor-add");
    assert!(rt.find("sponsor-3").is_some());
    press(&mut rt, "sponsor-2-remove");
    assert_eq!(crate::sponsors::names(&rt.state), ["Title Sponsor", "Equipment Partner"]);
    press(&mut rt, "sponsor-reset");
    assert_eq!(crate::sponsors::names(&rt.state).len(), 3);
}

// ---------------------------------------------------------------- 3. which attempt was decided

fn entrant(l: &sd_model::Lifter, platform: &str) -> Entrant {
    Entrant {
        lifter_id: l.id.clone(),
        name: l.name.clone(),
        division_id: "d".into(),
        weight_class: "82.5".into(),
        class_label: l.class_label.clone(),
        session: Some(1),
        flight: "A".into(),
        platform_id: platform.into(),
        lot: l.lot,
        attempts: l.attempts,
        ..Entrant::default()
    }
}

#[test]
fn lights_with_the_next_call_hold_the_decided_lifter() {
    let mut app = App::fixture();
    app.out.captured = Some(RefCell::new(Vec::new()));
    let mut next = MeetState::sample();
    next.current_id = Some("l2".into());
    next.clock = None;
    next.lights = Some([Verdict::Good, Verdict::Bad, Verdict::Good]);
    crate::dispatch::meet_changed(&mut app, next, 3.0);
    assert_eq!(app.feed.last.as_ref().map(|l| (l.id.as_str(), l.lights)), Some(("l1", Some([Verdict::Good, Verdict::Bad, Verdict::Good]))));
    let sent: Vec<Value> = app.out.captured.as_ref().unwrap().borrow().iter().filter_map(|s| serde_json::from_str(s).ok()).collect();
    let s = sent.iter().rev().find(|v| v["type"] == "state").expect("a state");
    assert_eq!(s["currentId"], "l1", "held");
    assert_eq!(s["lights"], serde_json::json!(["good", "bad", "good"]));
    assert_eq!(s["lifters"][1]["id"], "l2", "the lifter called comes second");
    assert_eq!(s["last"]["id"], "l1");
}

#[test]
fn a_lagging_roster_decides_the_lifter_who_left_and_only_on_this_platform() {
    let mut app = App::fixture();
    let sample = MeetState::sample();
    let mut entrants: Vec<Entrant> = sample.lifters.iter().map(|l| entrant(l, "p1")).collect();
    let mut other = entrant(&sample.lifters[3], "p2");
    other.lifter_id = "x9".into();
    entrants.push(other);
    let roster = Roster { entrants, units: "KG".into(), federation: String::new() };
    crate::lc::handle_update(&mut app, Update::Roster(roster.clone()), 0.0);
    crate::lc::handle_update(&mut app, Update::Meet(sample.clone()), 0.0);
    // Mateo leaves the list as Daniel is called; the roster has not caught up.
    let mut next = sample.clone();
    next.lifters.remove(0);
    next.current_id = Some("l2".into());
    crate::lc::handle_update(&mut app, Update::Meet(next), 1.0);
    assert!(app.feed.last.is_none(), "nothing seen decided yet");
    // Another platform's lifter is decided: not ours.
    let mut r = roster.clone();
    r.entrants[4].attempts.squat[1].result = Some(Verdict::Good);
    crate::lc::handle_update(&mut app, Update::Roster(r.clone()), 1.5);
    assert!(app.feed.last.is_none(), "another platform");
    r.entrants[0].attempts.squat[1].result = Some(Verdict::Bad);
    crate::lc::handle_update(&mut app, Update::Roster(r.clone()), 2.0);
    let last = app.feed.last.clone().expect("Mateo");
    assert_eq!((last.id.as_str(), last.result, last.lights), ("l1", Some(Verdict::Bad), None));
    // The same roster again decides nothing new.
    crate::lc::handle_update(&mut app, Update::Roster(r), 3.0);
    assert_eq!(app.feed.pace.len(), 1);
}

// ---------------------------------------------------------------- 6. the library's free space

#[test]
fn the_libraries_free_space_shows_only_for_the_drive_obs_records_to() {
    use crate::obs_health::{LibrarySpace, drive_of, library_space};
    assert_eq!(drive_of(std::path::Path::new("d:\\Clips")), Some('D'));
    assert_eq!(drive_of(std::path::Path::new("\\\\nas\\clips")), None);
    assert_eq!(drive_of(std::path::Path::new("clips")), None);
    let mut rt = on_tab(runtime(App::start()), Tab::Obs);
    with(&mut rt, |a| {
        crate::tests_clips::connect(a);
        a.clips.keep_every = true;
        a.clips.library = "D:\\Meet clips".into();
    });
    assert_eq!(library_space(&rt.state), LibrarySpace::NotChecked);
    crate::tests_obs::feed(&mut rt, sd_obs::Update::Health(sd_obs::Health { disk_free_mb: Some(5.0 * 1024.0), ..sd_obs::Health::default() }));
    let clip_line = |app: &App| crate::ready::checks(app).into_iter().find(|c| c.text.contains("lift clips")).map(|c| c.text);
    // Which drive OBS records to is not known yet.
    assert_eq!(library_space(&rt.state), LibrarySpace::Unknown);
    assert_eq!(clip_line(&rt.state), None, "no amber line for an unknown drive");
    rt.frame(0.0);
    assert_eq!(text_of(&rt, "clip-count").as_deref(), Some("0 clips this run. Free space not known for this drive."));
    // OBS records to C:.
    crate::tests_obs::feed(&mut rt, sd_obs::Update::Record { active: false, path: Some("C:\\Users\\Op\\Videos\\2026-11-21.mkv".into()) });
    assert_eq!(library_space(&rt.state), LibrarySpace::Unknown);
    assert_eq!(clip_line(&rt.state), None);
    // The library on C: too: OBS's figure is the library's.
    with(&mut rt, |a| a.clips.library = "C:\\Users\\Op\\Videos\\Stream Desk clips".into());
    assert_eq!(library_space(&rt.state), LibrarySpace::Same { mb: 5.0 * 1024.0, drive: 'C' });
    assert_eq!(clip_line(&rt.state).as_deref(), Some("Only 5.0 GB free for lift clips."));
    rt.frame(0.0);
    assert_eq!(text_of(&rt, "clip-count").as_deref(), Some("0 clips this run. 5 GB free on drive C:, where OBS records."));
    // A reconnect keeps the drive.
    crate::ready::session_reset(&mut rt.state);
    assert_eq!(rt.state.health.record_drive, Some('C'));
}
