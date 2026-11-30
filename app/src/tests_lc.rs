//! LiftingCast in the app with no network: Connect with a pasted link (through the
//! `lc::connect_with` seam), the new updates (`Info`, `BreakTimer`, `Flags`, `NotPublic`), the
//! public meet list (fetched by a stand-in on its thread), and the real recorded fixture played
//! through `lc::handle_update`.

use std::sync::{Arc, Mutex};

use rune::Runtime;
use sd_liftingcast::meets::{civil_from_days, today_utc_days};
use sd_liftingcast::{AttemptFlags, Config, MeetInfo, PlatformInfo, PublicMeet, Status, Update, playback};
use sd_model::{MeetState, Verdict};
use sd_settings::{MemorySecrets, SecretKey, SecretStore, SettingsFile};

use crate::lc::{self, NOT_PUBLIC, Phase, handle_update};
use crate::lc_link::NOT_A_MEET;
use crate::lc_meets::{self, LOAD_FAILED};
use crate::lc_play;
use crate::persist::{self, Connector, Persist, Runner, SAVE_GAP_S};
use crate::state::{App, LogClock, Tab};
use crate::tests::{element_label, log_has, on_tab, press, runtime, start, type_text, with};

const FIXTURE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../crates/sd-liftingcast/tests/fixtures/tx-collegiate-state-2026-11-21-15min.jsonl");

fn text_of(rt: &Runtime<App>, key: &str) -> Option<String> {
    rt.elements().into_iter().find(|e| !e.exiting && e.key.as_deref() == Some(key)).and_then(|e| e.text)
}

fn any_text(rt: &Runtime<App>, pred: impl Fn(&str) -> bool) -> Option<String> {
    rt.elements().into_iter().filter(|e| !e.exiting).filter_map(|e| e.text).find(|t| pred(t))
}

fn shown(rt: &Runtime<App>, key: &str) -> bool {
    rt.elements().iter().any(|e| !e.exiting && e.key.as_deref() == Some(key))
}

fn info(name: &str, units: &str) -> MeetInfo {
    let p = |id: &str, name: &str| PlatformInfo { id: id.into(), name: name.into() };
    MeetInfo { name: name.into(), units: units.into(), platforms: vec![p("pb", "Platform B"), p("pa", "Platform A")], ..MeetInfo::default() }
}

/// A Connect that starts nothing and keeps the `Config` it was given.
fn seam(seen: &Arc<Mutex<Vec<Config>>>) -> impl FnOnce(Config) -> Option<sd_liftingcast::Follower> {
    let seen = seen.clone();
    move |c| {
        if let Ok(mut v) = seen.lock() {
            v.push(c);
        }
        None
    }
}

#[test]
fn connect_with_a_pasted_link_reads_the_public_copy_and_stores_no_credential() {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = dir.path().join("Stream Desk").join("settings.json");
    let store = Arc::new(MemorySecrets::new());
    let mut app = App::start();
    app.log_clock = LogClock::Fixed("12:43");
    app.persist = Persist::new(Some(SettingsFile::at(&path)), store.clone(), Runner::Inline);
    app.persist.connector = Connector::Record { lc: 0, obs: 0 };
    persist::start(&mut app);
    let mut rt = on_tab(runtime(app), Tab::Setup);
    press(&mut rt, "meet-id");
    type_text(&mut rt, "  https://liftingcast.com/meets/mkkqgh1kxe8m/results?tab=1 ");
    let seen = Arc::new(Mutex::new(Vec::new()));
    let f = seam(&seen);
    with(&mut rt, |a| lc::connect_with(a, 0.0, f));
    {
        let configs = seen.lock().expect("lock");
        assert_eq!(configs.len(), 1);
        assert_eq!(configs[0].meet_id, "mkkqgh1kxe8m");
        assert!(configs[0].is_public(), "no password: the public read-only copy");
        assert_eq!(configs[0].database(), "mkkqgh1kxe8m_readonly");
    }
    assert_eq!(rt.state.lc.phase, Phase::Connecting);
    assert_eq!(rt.state.lc.meet_id.text, "mkkqgh1kxe8m", "the field shows the ID followed");
    assert!(log_has(&rt.state, "Reading its public copy, no password."));
    with(&mut rt, |a| handle_update(a, Update::Status(Status::Live), 0.0));
    for _ in 0..((SAVE_GAP_S + 0.5) / 0.05) as u32 {
        rt.frame(0.05);
    }
    let key = SecretKey::LiftingCast { meet_id: "mkkqgh1kxe8m".into() };
    assert!(store.get(&key).expect("memory store").is_none(), "public mode stores no credential");
    assert!(rt.state.persist.lc_saved.is_none());
    assert_eq!(SettingsFile::at(&path).load().settings.meet_id, "mkkqgh1kxe8m", "the meet ID is saved");
    assert_eq!(element_label(&rt, "lc-status").as_deref(), Some("Connected. Waiting for the platform's data."));
}

#[test]
fn connect_with_rubbish_says_so_and_starts_nothing() {
    let mut rt = on_tab(start(), Tab::Setup);
    let seen = Arc::new(Mutex::new(Vec::new()));
    with(&mut rt, |a| a.lc.meet_id.replace_text("see you at the meet!"));
    let f = seam(&seen);
    with(&mut rt, |a| lc::connect_with(a, 0.0, f));
    assert!(seen.lock().expect("lock").is_empty(), "no session started");
    assert_eq!(rt.state.lc.phase, Phase::BadLink);
    assert_eq!(element_label(&rt, "lc-status").as_deref(), Some(NOT_A_MEET));
    // With a password the main database is read with it.
    with(&mut rt, |a| {
        a.lc.meet_id.replace_text("mkkqgh1kxe8m");
        a.lc.password.replace_text("pw-for-test");
    });
    let f = seam(&seen);
    with(&mut rt, |a| lc::connect_with(a, 0.0, f));
    let configs = seen.lock().expect("lock");
    assert!(!configs[0].is_public());
    assert_eq!(configs[0].database(), "mkkqgh1kxe8m");
}

#[test]
fn not_public_opens_the_password_disclosure_with_the_message() {
    let mut rt = on_tab(start(), Tab::Setup);
    assert!(!shown(&rt, "meet-password"), "collapsed at start");
    assert_eq!(text_of(&rt, "meet-password"), None);
    with(&mut rt, |a| {
        a.lc.meet_id.replace_text("mkkqgh1kxe8m");
        lc::connect_with(a, 0.0, |_| None);
        handle_update(a, Update::Status(Status::NotPublic), 0.0);
    });
    assert_eq!(rt.state.lc.phase, Phase::NotPublic);
    assert_eq!(element_label(&rt, "lc-status").as_deref(), Some(NOT_PUBLIC));
    assert!(shown(&rt, "meet-password"), "the disclosure opened by itself");
    assert_eq!(element_label(&rt, "lc-connect").as_deref(), Some("Connect"), "the session ended");
    let rt = on_tab(rt, Tab::Live);
    assert_eq!(element_label(&rt, "light-liftingcast").as_deref(), Some("LiftingCast: Not public"));
    // The disclosure is a plain toggle otherwise.
    let mut rt = on_tab(start(), Tab::Setup);
    press(&mut rt, "lc-not-public");
    assert!(shown(&rt, "meet-password"));
    press(&mut rt, "lc-not-public");
    assert!(!shown(&rt, "meet-password"));
}

#[test]
fn info_names_the_meet_and_platform_and_fills_the_picker() {
    let mut rt = on_tab(start(), Tab::Setup);
    with(&mut rt, |a| {
        a.lc.meet_id.replace_text("mkkqgh1kxe8m");
        lc::connect_with(a, 0.0, |_| None);
        handle_update(a, Update::Info(info("Texas Collegiate State", "LB")), 0.0);
        handle_update(a, Update::Status(Status::Live), 0.0);
        handle_update(a, Update::Meet(MeetState::sample()), 0.0);
    });
    let app = &rt.state;
    assert_eq!(app.lc.platforms.len(), 2, "the picker is filled from Info");
    assert_eq!(app.lc.platform.as_deref(), Some("pa"), "the first by name, as the reader follows");
    assert_eq!(app.meet_title(), "Texas Collegiate State, Platform A");
    assert!(any_text(&rt, |t| t == "Texas Collegiate State, Platform A").is_some(), "the top bar");
    assert!(any_text(&rt, |t| t == "Platform A").is_some(), "the picker shows it");
    assert!(log_has(app, "Mateo Villarreal called. Squat, attempt 2, 205 lb."), "the meet's unit: {:?}", app.engine.desk.log);
    with(&mut rt, |a| lc::pick_platform(a, "pb"));
    assert_eq!(rt.state.meet_title(), "Texas Collegiate State, Platform B");
}

#[test]
fn a_break_timer_shows_dim_in_place_of_the_clock_and_is_never_a_lifter_clock() {
    let mut rt = start();
    // The reader never sends a lifter's clock while its break timer runs.
    let mut m = MeetState::sample();
    m.clock = None;
    with(&mut rt, |a| {
        handle_update(a, Update::Status(Status::Live), 0.0);
        handle_update(a, Update::Meet(m), 0.0);
    });
    assert!(shown(&rt, "platform-clock"));
    let scene = rt.state.engine.desk.scene;
    with(&mut rt, |a| handle_update(a, Update::BreakTimer(Some(581)), 0.0));
    assert_eq!(text_of(&rt, "break-timer").as_deref(), Some("LiftingCast break timer 9:41"));
    assert!(!shown(&rt, "platform-clock"), "not shown as the lifter's clock");
    assert_eq!(rt.state.meet.as_ref().and_then(|m| m.clock), None);
    assert_eq!(rt.state.engine.desk.scene, scene, "no scene change");
    with(&mut rt, |a| handle_update(a, Update::BreakTimer(None), 0.0));
    assert!(!shown(&rt, "break-timer") && shown(&rt, "platform-clock"));
}

#[test]
fn attempt_flags_show_as_plain_notes() {
    let mut rt = start();
    with(&mut rt, |a| handle_update(a, Update::Meet(MeetState::sample()), 0.0));
    assert!(!shown(&rt, "attempt-flags"));
    let all = AttemptFlags { american_record: true, attempt_change_in_progress: true, jury_overturned: true };
    with(&mut rt, |a| handle_update(a, Update::Flags(all), 0.0));
    for t in ["American record attempt", "Attempt change in progress", "Jury overturned"] {
        assert!(any_text(&rt, |x| x == t).is_some(), "{t}");
    }
    with(&mut rt, |a| handle_update(a, Update::Flags(AttemptFlags { american_record: true, ..AttemptFlags::default() }), 0.0));
    assert!(any_text(&rt, |x| x == "American record attempt").is_some());
    assert!(any_text(&rt, |x| x == "Jury overturned").is_none());
}

#[test]
fn lights_without_a_result_on_the_current_attempt_are_not_shown() {
    let mut rt = start();
    let mut m = MeetState::sample();
    m.lights = Some([Verdict::Good; 3]);
    let idx = usize::from(m.attempt - 1);
    let lift = m.lift;
    let current = m.current().map(|l| l.id.clone());
    assert!(m.lifters.iter().find(|l| Some(&l.id) == current.as_ref()).is_some_and(|l| l.attempts.of(lift)[idx].result.is_none()));
    with(&mut rt, |a| handle_update(a, Update::Meet(m.clone()), 0.0));
    assert_eq!(element_label(&rt, "lights").as_deref(), Some("Referee lights: none yet"));
    assert!(any_text(&rt, |t| t == "Good lift").is_none());
    // Once the attempt has its result the same lights show.
    if let Some(l) = m.lifters.iter_mut().find(|l| Some(&l.id) == current.as_ref()) {
        l.attempts.of_mut(lift)[idx].result = Some(Verdict::Good);
    }
    with(&mut rt, |a| handle_update(a, Update::Meet(m), 0.0));
    assert_eq!(element_label(&rt, "lights").as_deref(), Some("Referee lights: Good lift"));
}

/// The real recording, played at once and handed to the app update by update, rendering after
/// each meet state.
#[test]
fn the_recorded_meet_plays_through_the_app_with_each_attempts_own_lights() {
    let mut rt = start();
    let player = playback::open(FIXTURE, None, 1e9).expect("the fixture opens");
    rt.update(|s, tx| {
        s.lc.rec.path = Some(FIXTURE.into());
        lc_play::begin(s, player, tx.clock());
    });
    let updates = rt.state.lc.rec.player.as_ref().map(|p| p.drain()).unwrap_or_default();
    assert!(updates.len() > 60, "{}", updates.len());
    let (mut class_line, mut clock, mut decided): (Option<String>, bool, Option<String>) = (None, false, None);
    let mut next_clean = false;
    for u in updates {
        let is_meet = matches!(u, Update::Meet(_));
        rt.update(|s, tx| handle_update(s, u, tx.clock()));
        if !is_meet {
            continue;
        }
        rt.frame(1.0 / 60.0);
        let name = text_of(&rt, "lifter-name");
        let lights = element_label(&rt, "lights");
        if class_line.is_none() {
            class_line = any_text(&rt, |t| t.contains("Collegiate") && t.ends_with(" kg"));
        }
        clock |= text_of(&rt, "platform-clock").is_some_and(|c| c != "-:--");
        if let Some(who) = &decided
            && name.as_ref() != Some(who)
        {
            // The next lifter is called: never the previous lifter's lights.
            assert_eq!(lights.as_deref(), Some("Referee lights: none yet"), "{name:?} called after {who}");
            assert_eq!(text_of(&rt, "lights-said").as_deref(), Some("Waiting for referees"));
            next_clean = true;
            break;
        }
        if decided.is_none() && clock && matches!(lights.as_deref(), Some("Referee lights: Good lift" | "Referee lights: No lift")) {
            assert!(matches!(text_of(&rt, "lights-said").as_deref(), Some("Good lift" | "No lift")));
            decided = name;
        }
    }
    assert!(class_line.is_some(), "the real class line, \"... Collegiate ... kg\"");
    assert!(clock, "a running clock");
    assert!(decided.is_some(), "three lights with Good lift or No lift");
    assert!(next_clean, "then the next lifter, without the previous lights");
    assert!(log_has(&rt.state, "Playing the recorded meet"));
    assert_eq!(element_label(&rt, "demo-banner").as_deref(), Some("Recorded meet, finished. Not live. OBS not connected. Scene changes are not reaching OBS."));
    assert_eq!(element_label(&rt, "light-liftingcast").as_deref(), Some("LiftingCast: Recorded meet"));
    assert!(!log_has(&rt.state, "LiftingCast connected."), "a recording is not a connection");
}

/// The real poll path: `lc::poll` drains the player like a follower.
#[test]
fn a_recording_is_drained_by_the_poll_and_stop_clears_it() {
    let mut rt = on_tab(start(), Tab::Setup);
    let player = playback::open(FIXTURE, None, 1e9).expect("the fixture opens");
    with(&mut rt, |a| lc_play::begin(a, player, 0.0));
    rt.frame(0.25);
    assert!(rt.state.meet.as_ref().and_then(MeetState::current).is_some(), "the recorded meet is shown");
    assert!(rt.state.lc.meet_name().is_some_and(|n| !n.is_empty()), "its Info arrived");
    assert!(rt.state.lc.rec.ended, "played to its end at this speed");
    assert_eq!(element_label(&rt, "rec-play").as_deref(), Some("Stop"));
    with(&mut rt, |a| lc_play::stop(a, 0.0));
    assert!(rt.state.meet.is_none() && !rt.state.lc.rec.playing());
    assert!(log_has(&rt.state, "Recorded meet stopped."));
    // At x2 it is still playing a frame later, and the banner says so.
    let player = playback::open(FIXTURE, None, 2.0).expect("the fixture opens");
    with(&mut rt, |a| {
        a.lc.rec.speed = 2.0;
        lc_play::begin(a, player, 0.0);
    });
    rt.frame(0.25);
    assert!(!rt.state.lc.rec.ended);
    assert_eq!(element_label(&rt, "demo-banner").as_deref(), Some("Recorded meet, playing at x2. Not live. OBS not connected. Scene changes are not reaching OBS."));
    assert!(rt.state.meet.as_ref().and_then(MeetState::current).is_some());
}

#[test]
fn recording_demo_and_live_are_mutually_exclusive() {
    let open = || playback::open(FIXTURE, None, 1e9).expect("the fixture opens");
    // Demo, then a recording: the demo stops.
    let mut rt = crate::tests::demo();
    let p = open();
    with(&mut rt, |a| lc_play::begin(a, p, 0.0));
    assert!(rt.state.demo.is_none() && rt.state.lc.rec.playing());
    // The recording, then the demo: the recording stops.
    with(&mut rt, |a| crate::dispatch::start_demo(a, 0.0));
    assert!(rt.state.demo.is_some() && !rt.state.lc.rec.playing());
    // A live session, then a recording: the session ends.
    let mut rt = start();
    with(&mut rt, |a| {
        a.lc.meet_id.replace_text("mkkqgh1kxe8m");
        lc::connect_with(a, 0.0, |_| None);
        handle_update(a, Update::Status(Status::Live), 0.0);
        handle_update(a, Update::Meet(MeetState::sample()), 0.0);
    });
    assert!(rt.state.lc.running());
    let p = open();
    with(&mut rt, |a| lc_play::begin(a, p, 0.0));
    assert!(!rt.state.lc.running() && rt.state.lc.rec.playing());
    assert!(log_has(&rt.state, "LiftingCast disconnected."));
    // The recording, then Connect: the recording stops.
    with(&mut rt, |a| lc::connect_with(a, 0.0, |_| None));
    assert!(rt.state.lc.running() && !rt.state.lc.rec.playing());
    assert!(log_has(&rt.state, "Recorded meet stopped."));
    // A live session, then the demo: the session ends.
    with(&mut rt, |a| crate::dispatch::start_demo(a, 0.0));
    assert!(rt.state.demo.is_some() && !rt.state.lc.running());
}

#[test]
fn the_replay_grace_stepper_changes_the_rule() {
    let mut rt = on_tab(start(), Tab::Automation);
    assert_eq!(rt.state.engine.rules.replay_grace_s, 15);
    assert_eq!(text_of(&rt, "timing-replay-grace-unit").as_deref(), Some("may keep playing 15 s into the next lifter's clock (the cut-off)"));
    press(&mut rt, "timing-replay-grace-plus");
    assert_eq!(rt.state.engine.rules.replay_grace_s, 20);
    press(&mut rt, "timing-replay-grace-minus");
    press(&mut rt, "timing-replay-grace-minus");
    assert_eq!(rt.state.engine.rules.replay_grace_s, 10);
    with(&mut rt, |a| a.engine.rules.replay_grace_s = 5);
    press(&mut rt, "timing-replay-grace-minus");
    assert_eq!(rt.state.engine.rules.replay_grace_s, 0);
    assert_eq!(text_of(&rt, "timing-replay-grace-unit").as_deref(), Some("is cut when the next clock starts (the cut-off)"));
    with(&mut rt, |a| a.engine.rules.replay_grace_s = 60);
    press(&mut rt, "timing-replay-grace-plus");
    assert_eq!(rt.state.engine.rules.replay_grace_s, 60, "60 at most");
}

#[test]
fn with_no_obs_session_the_obs_lights_say_not_connected() {
    let rt = start();
    for (key, name) in [("light-obs", "OBS"), ("light-stream", "Stream"), ("light-replay-buffer", "Replay buffer")] {
        assert_eq!(element_label(&rt, key).as_deref(), Some(format!("{name}: Not connected").as_str()));
    }
    // The demo meet's own light is the only "Simulated" one.
    let rt = crate::tests::demo();
    assert_eq!(element_label(&rt, "light-liftingcast").as_deref(), Some("LiftingCast: Simulated"));
    assert_eq!(element_label(&rt, "light-obs").as_deref(), Some("OBS: Not connected"));
    assert!(!rt.elements().iter().any(|e| e.key.as_deref() != Some("light-liftingcast") && e.label.as_deref().is_some_and(|l| l.contains("Simulated") && l.contains("OBS:"))));
}

fn date_of(days: i64) -> String {
    let (y, m, d) = civil_from_days(days);
    format!("{m:02}/{d:02}/{y}")
}

fn listed(id: &str, name: &str, days: i64) -> PublicMeet {
    PublicMeet { id: id.into(), name: name.into(), date: date_of(days), date_format: "MM/DD/YYYY".into() }
}

#[test]
fn public_meets_today_load_off_the_ui_thread_filter_and_fill_the_field() {
    let mut rt = on_tab(start(), Tab::Setup);
    let today = today_utc_days();
    let all = vec![
        listed("mtodayaaaaa1", "Texas Collegiate State", today),
        listed("mtomorrowbb2", "Spring Open", today + 1),
        listed("myesterdayc3", "Riverside Classic", today - 1),
        listed("mlastweekdd4", "Old Meet", today - 7),
    ];
    with(&mut rt, |a| lc_meets::show_with(a, move || Ok(all)));
    assert!(rt.state.lc.meets.loading());
    let mut waited = 0;
    while rt.state.lc.meets.loading() && waited < 200 {
        std::thread::sleep(std::time::Duration::from_millis(5));
        rt.frame(1.0 / 60.0);
        waited += 1;
    }
    rt.frame(1.0 / 60.0);
    assert!(shown(&rt, "meet-pick-mtodayaaaaa1") && shown(&rt, "meet-pick-mtomorrowbb2") && shown(&rt, "meet-pick-myesterdayc3"));
    assert!(!shown(&rt, "meet-pick-mlastweekdd4"), "only yesterday to tomorrow");
    press(&mut rt, "meets-filter");
    type_text(&mut rt, "texas");
    assert!(shown(&rt, "meet-pick-mtodayaaaaa1") && !shown(&rt, "meet-pick-mtomorrowbb2"));
    press(&mut rt, "meet-pick-mtodayaaaaa1");
    assert_eq!(rt.state.lc.meet_id.text, "mtodayaaaaa1");
    press(&mut rt, "meets-filter");
    type_text(&mut rt, "zzz");
    assert!(any_text(&rt, |t| t.starts_with("No meet's name or ID contains")).is_some());
    // Empty and failed answers.
    with(&mut rt, |a| lc_meets::loaded(a, Ok(Vec::new()), today));
    assert_eq!(text_of(&rt, "meets-empty").as_deref(), Some("No public meets are dated yesterday to tomorrow."));
    with(&mut rt, |a| lc_meets::loaded(a, Err("offline".into()), today));
    assert_eq!(element_label(&rt, "meets-failed").as_deref(), Some(LOAD_FAILED));
}
