//! What reaches the overlay and the commentator page about lifter history (`history.rs`), read
//! from the recording sink (`Outputs::captured`) on the invented meet of `scenes_lifters.rs`:
//! every setting with every confidence and control, the fit check, a first-timer, `pr` from, to
//! and by in kilograms and pounds, `ifSuccessful`, `prsToday`, `cardSeconds`, the earlier
//! model's marks, Hide on the very next message, and `bestLifters`.

use std::cell::RefCell;

use serde_json::{Value, json};
use sd_attempt::{CachedLifter, Confidence};
use sd_liftingcast::{MeetInfo, Update};
use sd_model::{Attempt, Lift, Lifter, MeetState, Roster, Verdict};

use crate::lc::handle_update;
use crate::lifters::{Change, Control, OnStream};
use crate::scenes_lifters::{connected, today};
use crate::state::App;

/// The invented meet, connected, with its saved lookup, capturing what is sent.
pub(crate) fn meet_app() -> App {
    let mut app = App::start();
    app.out.captured = Some(RefCell::new(Vec::new()));
    connected(&mut app, true);
    taken(&app);
    app
}

/// Messages sent since the last call.
pub(crate) fn taken(app: &App) -> Vec<Value> {
    let Some(log) = &app.out.captured else { return Vec::new() };
    log.borrow_mut().drain(..).filter_map(|s| serde_json::from_str(&s).ok()).collect()
}

/// The last `state` sent since the last call.
pub(crate) fn last_state(app: &App) -> Value {
    taken(app).into_iter().rev().find(|v| v["type"] == "state").expect("a state was sent")
}

/// The meet with `id` on the platform: their flight, squat attempt `attempt`.
pub(crate) fn meet_on(roster: &Roster, id: &str, attempt: u8) -> MeetState {
    let flight = roster.first_entry(id).map(|e| e.flight.clone()).unwrap_or_default();
    let mut lifters: Vec<Lifter> = roster.entrants.iter().filter(|e| e.flight == flight).map(crate::overlay_state::lifter_of).collect();
    if let Some(i) = lifters.iter().position(|l| l.id == id) {
        let l = lifters.remove(i);
        lifters.insert(0, l);
    }
    MeetState { lift: Lift::Squat, attempt, flight, division: String::new(), current_id: Some(id.into()), clock: Some(50), lights: None, calls: None, lifters }
}

/// `id` takes a second squat of `second` after a good opener of `opener`: roster, then meet.
pub(crate) fn put_up(app: &mut App, id: &str, opener: f32, second: f32) -> Value {
    let mut r = app.feed.roster.clone().expect("a roster");
    for e in r.entrants.iter_mut().filter(|e| e.lifter_id == id) {
        e.attempts.squat[0] = Attempt { weight: Some(opener), result: Some(Verdict::Good), calls: None };
        e.attempts.squat[1] = Attempt { weight: Some(second), result: None, calls: None };
    }
    handle_update(app, Update::Roster(r.clone()), 1.0);
    handle_update(app, Update::Meet(meet_on(&r, id, 2)), 1.0);
    last_state(app)
}

/// The decided second squat of whoever is on the platform: good, three white lights.
pub(crate) fn decide_good(app: &mut App, id: &str) -> Value {
    let mut r = app.feed.roster.clone().expect("a roster");
    for e in r.entrants.iter_mut().filter(|e| e.lifter_id == id) {
        e.attempts.squat[1].result = Some(Verdict::Good);
    }
    handle_update(app, Update::Roster(r.clone()), 2.0);
    let mut m = meet_on(&r, id, 2);
    m.lights = Some([Verdict::Good; 3]);
    m.clock = None;
    handle_update(app, Update::Meet(m), 2.0);
    last_state(app)
}

fn has_history(v: &Value) -> bool {
    v.get("profile").is_some() || v.get("pr").is_some() || v["last"].get("pr").is_some()
}

/// The fields of the cancelled trust model are never sent.
fn no_old_fields(v: &Value) {
    assert!(v["profile"].get("trust").is_none() && v["profile"].get("pr").is_none() && v["last"].get("prLikely").is_none(), "{v}");
}

fn set(app: &mut App, id: &str, c: Control) {
    crate::lifters::change(app, Change(id.into(), c));
}

/// (lifter, confidence the checks give, opener, second squat, best squat on record).
const LIFTERS: [(&str, Confidence, f32, f32, f64); 4] = [
    ("l07", Confidence::High, 190.0, 205.0, 200.0),
    ("l02", Confidence::Medium, 205.0, 220.0, 215.0),
    ("l03", Confidence::Low, 140.0, 155.0, 150.0),
    ("l04", Confidence::None, 215.0, 230.0, 0.0),
];

#[test]
fn every_setting_confidence_and_control_sends_exactly_its_fields() {
    let mut cases = 0;
    for setting in OnStream::ALL {
        for (id, want_conf, opener, second, best) in LIFTERS {
            for control in ["automatic", "always", "never", "not this person"] {
                let mut app = meet_app();
                app.lifters.on_stream = setting;
                let c = match control {
                    "automatic" => Control::Automatic,
                    "always" => match app.lifters.shown_slug(id) {
                        Some(s) => Control::Always(s),
                        None => continue,
                    },
                    "never" => Control::Never,
                    _ => Control::NotThisPerson,
                };
                set(&mut app, id, c.clone());
                let r = app.feed.roster.clone().unwrap();
                if control == "automatic" {
                    assert_eq!(crate::confidence::assess(&app, &r, id).confidence, want_conf, "{id}");
                }
                let v = put_up(&mut app, id, opener, second);
                let case = format!("{id} ({want_conf:?}), {control}, {setting:?}");
                let shown = setting != OnStream::Off
                    && match c {
                        Control::Always(_) => true,
                        Control::Automatic => want_conf == Confidence::High || (want_conf == Confidence::Medium && setting == OnStream::Medium),
                        _ => false,
                    };
                assert_eq!(v.get("profile").is_some(), shown, "profile: {case}: {v}");
                assert_eq!(v.get("pr").is_some(), shown, "pr: {case}");
                no_old_fields(&v);
                if shown {
                    let word = if control == "always" { "confirmed" } else { want_conf.id() };
                    assert_eq!(v["profile"]["confidence"], word, "{case}");
                    assert_eq!(v["profile"]["source"], "attempt");
                    let by = f64::from(second) - best;
                    assert_eq!(v["pr"]["lift"], json!({"by": by, "from": best, "to": second}), "{case}");
                }
                let d = decide_good(&mut app, id);
                assert_eq!(d["last"].get("pr").is_some(), shown, "last.pr: {case}: {}", d["last"]);
                no_old_fields(&d);
                if shown {
                    assert_eq!(d["prsToday"]["rows"][0]["id"], id, "{case}");
                } else {
                    assert!(!has_history(&d) && !has_history(&v), "nothing at all: {case}");
                    assert!(d.get("prsToday").is_none(), "no prsToday row: {case}");
                }
                cases += 1;
            }
        }
    }
    assert_eq!(cases, 3 * (4 * 4 - 1), "every combination but Always show without a profile");
}

#[test]
fn never_show_takes_effect_on_the_very_next_message_and_always_show_brings_it_back() {
    let mut app = meet_app();
    let v = put_up(&mut app, "l07", 190.0, 205.0);
    assert!(v.get("pr").is_some() && v.get("profile").is_some());
    crate::history::set_shown(&mut app, "l07", false, 3.0);
    let sent = taken(&app);
    let first_state = sent.iter().find(|m| m["type"] == "state").expect("hiding resends at once");
    assert!(!has_history(first_state), "the very next state has no history: {first_state}");
    assert!(crate::tests::log_has(&app, "History hidden for Hollis Quade."));
    assert_eq!(app.lifters.control("l07"), Control::Never);
    assert!(!has_history(&decide_good(&mut app, "l07")));
    crate::history::set_shown(&mut app, "l07", true, 4.0);
    let next = taken(&app).into_iter().find(|m| m["type"] == "state").unwrap();
    assert_eq!(next["profile"]["confidence"], "confirmed");
    assert!(next["last"].get("pr").is_some());
}

#[test]
fn the_global_off_removes_everything_on_the_next_message() {
    let mut app = meet_app();
    assert!(put_up(&mut app, "l01", 130.0, 145.0).get("pr").is_some());
    app.lifters.on_stream = OnStream::Off;
    crate::history::resend(&mut app, 3.0);
    assert!(!has_history(&last_state(&app)));
}

#[test]
fn openers_that_do_not_fit_lower_a_high_match_to_medium() {
    for (opener, conf) in [(250.0, Confidence::High), (252.5, Confidence::Medium), (100.0, Confidence::High), (97.5, Confidence::Medium)] {
        let mut app = meet_app();
        let v = put_up(&mut app, "l07", opener, 260.0);
        let r = app.feed.roster.clone().unwrap();
        assert_eq!(crate::confidence::assess(&app, &r, "l07").confidence, conf, "opener {opener}");
        assert_eq!(v.get("profile").is_some(), conf == Confidence::High, "opener {opener}");
    }
}

#[test]
fn a_first_timer_gets_no_profile_or_pr_even_when_shown_by_hand() {
    let mut app = meet_app();
    let mut rec = crate::scenes_lifters::record("Emeric Tollan", "emeric-tollan", ("male", "93", "TX"), ("2026-01-01", "Novice Meet"), [0.0, 0.0, 0.0, 0.0], 0);
    rec.bests.clear();
    rec.last_meet = None;
    app.lifters.cache.lifters.insert(rec.slug.clone(), CachedLifter { fetched: today(), record: rec });
    set(&mut app, "l04", Control::Always("emeric-tollan".into()));
    let v = put_up(&mut app, "l04", 200.0, 215.0);
    assert!(!has_history(&v), "{v}");
    assert!(!has_history(&decide_good(&mut app, "l04")));
}

#[test]
fn pr_has_from_to_and_by_in_kilograms_with_a_total() {
    let mut app = meet_app();
    // Hollis Quade: bests 200 / 125 / 230, total 555. Good squat 200 and bench 125 today; the
    // deadlift on the bar is 235: a lift PR by 5 and a total of 560, a total PR by 5.
    let mut r = app.feed.roster.clone().unwrap();
    for e in r.entrants.iter_mut().filter(|e| e.lifter_id == "l07") {
        e.attempts.squat[0] = Attempt { weight: Some(200.0), result: Some(Verdict::Good), calls: None };
        e.attempts.bench[0] = Attempt { weight: Some(125.0), result: Some(Verdict::Good), calls: None };
        e.attempts.dead[0] = Attempt { weight: Some(235.0), result: None, calls: None };
    }
    handle_update(&mut app, Update::Roster(r.clone()), 1.0);
    let mut m = meet_on(&r, "l07", 1);
    m.lift = Lift::Dead;
    handle_update(&mut app, Update::Meet(m), 1.0);
    let v = last_state(&app);
    assert_eq!(v["pr"], json!({"lift": {"by": 5.0, "from": 230.0, "to": 235.0}, "total": {"by": 5.0, "from": 555.0, "to": 560.0}}));
}

#[test]
fn a_pound_meet_gets_pounds() {
    let mut app = meet_app();
    let info = MeetInfo { name: "Invented Open 2026".into(), units: "LB".into(), federation: "USAPL".into(), ..MeetInfo::default() };
    handle_update(&mut app, Update::Info(info), 0.5);
    let mut r = app.feed.roster.clone().unwrap();
    r.units = "LB".into();
    for e in &mut r.entrants {
        for lift in Lift::ALL {
            for a in e.attempts.of_mut(lift) {
                a.weight = a.weight.map(|w| (w * 2.204_622 / 5.0).round() * 5.0);
            }
        }
    }
    handle_update(&mut app, Update::Roster(r), 0.5);
    // Best squat on record 140 kg = 308.6 lb; 320 lb is 11.4 lb above it.
    let v = put_up(&mut app, "l01", 300.0, 320.0);
    assert_eq!(v["units"], "lb");
    let pr = &v["pr"]["lift"];
    let r1 = |x: &Value| x.as_f64().map(|x| (x * 10.0).round() / 10.0);
    assert_eq!((r1(&pr["from"]), r1(&pr["to"]), r1(&pr["by"])), (Some(308.6), Some(320.0), Some(11.4)));
}

/// A lifter who has not lifted yet in `id`'s class (and flight), so `id` has a rival.
fn rival_for(r: &mut Roster, id: &str) {
    let mut e = r.first_entry(id).cloned().expect("in the roster");
    e.lifter_id = format!("rival-{id}");
    e.name = format!("Rival of {id}");
    e.lot += 100;
    e.attempts = Default::default();
    r.entrants.push(e);
}

#[test]
fn if_successful_has_place_and_from_for_every_lifter() {
    let mut app = meet_app();
    app.lifters.on_stream = OnStream::Off;
    // No good lift yet: from is null.
    let mut r = app.feed.roster.clone().unwrap();
    for e in r.entrants.iter_mut().filter(|e| e.lifter_id == "l03") {
        e.attempts.squat[0] = Attempt { weight: Some(140.0), result: None, calls: None };
    }
    // Both lifters below are alone in their class: a rival each, or there is no place to give.
    rival_for(&mut r, "l03");
    rival_for(&mut r, "l07");
    handle_update(&mut app, Update::Roster(r.clone()), 1.0);
    handle_update(&mut app, Update::Meet(meet_on(&r, "l03", 1)), 1.0);
    let v = last_state(&app);
    assert!(v.get("profile").is_none());
    assert_eq!(v["ifSuccessful"]["from"], Value::Null);
    assert!(v["ifSuccessful"]["place"].as_u64().is_some(), "{v}");
    // With and without history, from is the place now.
    for (id, setting) in [("l03", OnStream::Off), ("l07", OnStream::High)] {
        app.lifters.on_stream = setting;
        let v = put_up(&mut app, id, 140.0, 300.0);
        let s = crate::overlay_state::real(&app).unwrap();
        assert_eq!(v["ifSuccessful"]["from"].as_u64(), crate::overlay_state::place_now(&s).map(u64::from), "{id}");
        assert_eq!(v["ifSuccessful"]["from"].as_u64(), Some(1), "{id}: ahead of a rival who has not lifted");
        assert_eq!(v.get("profile").is_some(), id == "l07");
    }
}

#[test]
fn if_successful_is_null_for_a_lifter_with_no_rival() {
    let mut app = meet_app();
    app.lifters.on_stream = OnStream::Off;
    let alone = |app: &App, id: &str| {
        let s = crate::overlay_state::real(app).unwrap();
        s.roster.first_entry(id).map(|e| s.roster.class(&e.division_id, &e.weight_class).count())
    };
    // Alone in the class, with a good lift (so a place now) and a weight on the bar.
    let v = put_up(&mut app, "l03", 140.0, 300.0);
    assert_eq!(alone(&app, "l03"), Some(1));
    assert_eq!(v["ifSuccessful"], Value::Null, "{v}");
    assert_eq!(app.if_successful, None, "the Now dock claims no place either");
    // A rival arrives: the place is given again.
    let mut r = app.feed.roster.clone().unwrap();
    rival_for(&mut r, "l03");
    handle_update(&mut app, Update::Roster(r.clone()), 1.0);
    handle_update(&mut app, Update::Meet(meet_on(&r, "l03", 2)), 1.0);
    let v = last_state(&app);
    assert_eq!(v["ifSuccessful"], serde_json::json!({"place": 1, "from": 1}), "{v}");
    assert_eq!(app.if_successful.as_deref(), Some("1st of 2 in class"));
    // The rival bombs out of the squat: no rival left.
    for e in r.entrants.iter_mut().filter(|e| e.lifter_id == "rival-l03") {
        e.attempts.squat = [Attempt { weight: Some(100.0), result: Some(Verdict::Bad), calls: None }; 3];
    }
    handle_update(&mut app, Update::Roster(r.clone()), 1.0);
    handle_update(&mut app, Update::Meet(meet_on(&r, "l03", 2)), 1.0);
    assert_eq!(last_state(&app)["ifSuccessful"], Value::Null);
    assert_eq!(app.if_successful, None);
}

#[test]
fn prs_today_is_newest_first_twelve_rows_and_counts_who_lifted() {
    let mut app = meet_app();
    app.lifters.on_stream = OnStream::Medium;
    for id in ["l01", "l02", "l05", "l07", "l09"] {
        if let Some(s) = app.lifters.shown_slug(id) {
            set(&mut app, id, Control::Always(s));
        }
    }
    assert!(put_up(&mut app, "l07", 190.0, 205.0).get("prsToday").is_none(), "absent until the first");
    let d = decide_good(&mut app, "l07");
    assert_eq!(d["prsToday"]["count"], 1);
    assert_eq!(d["prsToday"]["rows"][0], json!({"id": "l07", "name": "Hollis Quade", "class": "Men's Raw Open 75 kg", "what": "squat", "by": 5.0, "to": 205.0}));
    let d = {
        put_up(&mut app, "l01", 130.0, 145.0);
        decide_good(&mut app, "l01")
    };
    assert_eq!(d["prsToday"]["rows"][0]["id"], "l01", "newest first");
    assert_eq!(d["prsToday"]["rows"][1]["id"], "l07");
    assert_eq!((d["prsToday"]["lifters"].as_u64(), d["prsToday"]["of"].as_u64()), (Some(2), Some(2)));
    // Fifteen records: 12 rows, the count says 15.
    let mut r = app.feed.roster.clone().unwrap();
    for e in r.entrants.iter_mut().filter(|e| ["l01", "l02", "l05", "l07", "l09"].contains(&e.lifter_id.as_str())) {
        for n in 0..3 {
            e.attempts.squat[n] = Attempt { weight: Some(400.0 + 10.0 * n as f32), result: Some(Verdict::Good), calls: None };
        }
    }
    handle_update(&mut app, Update::Roster(r.clone()), 3.0);
    handle_update(&mut app, Update::Meet(meet_on(&r, "l01", 3)), 3.0);
    let v = last_state(&app);
    assert_eq!(v["prsToday"]["rows"].as_array().map(Vec::len), Some(12));
    assert!(v["prsToday"]["count"].as_u64().is_some_and(|c| c >= 15), "{}", v["prsToday"]);
}

#[test]
fn card_seconds_follow_the_automation_rule() {
    let mut app = meet_app();
    assert_eq!(put_up(&mut app, "l01", 130.0, 145.0)["cardSeconds"], 8);
    app.lifters.card_s = 12;
    crate::history::resend(&mut app, 2.0);
    assert_eq!(last_state(&app)["cardSeconds"], 12);
    app.lifters.card = false;
    crate::history::resend(&mut app, 2.0);
    assert_eq!(last_state(&app)["cardSeconds"], 0);
}

#[test]
fn saved_marks_of_the_earlier_model_become_controls() {
    // The scene's cache was written with the earlier marks (verified, reviewed, hidden, rejected).
    let app = meet_app();
    assert_eq!(app.lifters.control("l01"), Control::Always("avery-lindqvist".into()), "verified");
    assert_eq!(app.lifters.control("l05"), Control::Always("fenna-groot".into()), "reviewed");
    assert_eq!(app.lifters.control("l08"), Control::Never, "verified but hidden");
    assert_eq!(app.lifters.control("l06"), Control::NotThisPerson, "rejected");
    assert_eq!(app.lifters.control("l07"), Control::Automatic);
    assert_eq!(crate::lifters::OnStream::from_id("verified"), OnStream::High);
    assert_eq!(crate::lifters::OnStream::from_id("reviewed"), OnStream::Medium);
}

#[test]
fn best_lifters_needs_totals_and_body_weights_and_matches_sd_attempt() {
    let mut app = meet_app();
    let v = put_up(&mut app, "l01", 130.0, 145.0);
    assert!(v.get("bestLifters").is_none(), "no totals yet");
    let mut r = app.feed.roster.clone().unwrap();
    for e in r.entrants.iter_mut().filter(|e| e.lifter_id == "l02" || e.lifter_id == "l05") {
        for lift in Lift::ALL {
            e.attempts.of_mut(lift)[0] = Attempt { weight: Some(100.0), result: Some(Verdict::Good), calls: None };
        }
    }
    for e in r.entrants.iter_mut().filter(|e| e.lifter_id == "l05") {
        e.body_weight = None;
    }
    handle_update(&mut app, Update::Roster(r.clone()), 1.0);
    handle_update(&mut app, Update::Meet(meet_on(&r, "l01", 2)), 1.0);
    let v = last_state(&app);
    let groups = v["bestLifters"].as_array().expect("bestLifters with a total and a body weight");
    assert_eq!(groups.len(), 1, "only the lifter with a body weight: {groups:?}");
    let want = sd_attempt::best_lifters(&sd_attempt::contenders(&r, |e| sd_attempt::Sex::parse(&e.sex)), sd_attempt::Formula::Dots, sd_attempt::Units::Kg, Some("l01"));
    assert_eq!(v["bestLifters"], serde_json::to_value(&want).unwrap());
    app.lifters.formula = crate::lifters::FormulaChoice::IpfGl;
    crate::history::resend(&mut app, 2.0);
    assert_eq!(last_state(&app)["bestLifters"][0]["formula"], "IPF GL");
    app.lifters.on_stream = OnStream::Off;
    crate::history::resend(&mut app, 2.0);
    assert!(last_state(&app).get("bestLifters").is_some(), "not history");
}

#[test]
fn the_now_dock_line_says_what_happens_and_hide_works_from_its_button() {
    let mut rt = crate::tests::runtime(meet_app());
    rt.update(|a, _| {
        put_up(a, "l07", 190.0, 205.0);
    });
    rt.frame(0.1);
    let text = |rt: &rune::Runtime<App>| rt.elements().into_iter().find(|e| !e.exiting && e.key.as_deref() == Some("now-history-text")).and_then(|e| e.text);
    assert_eq!(text(&rt).as_deref(), Some("History: shown (high confidence)"));
    taken(&rt.state);
    crate::tests::press(&mut rt, "now-history-toggle");
    let sent = taken(&rt.state);
    assert!(!has_history(sent.iter().find(|m| m["type"] == "state").expect("Hide resends at once")));
    assert_eq!(text(&rt).as_deref(), Some("History: hidden by you (high confidence)"));
    rt.frame(0.6);
    crate::tests::press(&mut rt, "now-history-toggle");
    assert_eq!(rt.state.lifters.control("l07"), Control::Always("hollis-quade".into()));
    rt.update(|a, _| {
        put_up(a, "l02", 205.0, 220.0);
    });
    rt.frame(0.1);
    assert_eq!(text(&rt).as_deref(), Some("History: hidden (medium confidence)"));
}

#[test]
fn the_timestamps_get_the_credit_and_the_addresses_of_lifters_shown() {
    let mut app = meet_app();
    app.lifters.used.clear();
    assert_eq!(crate::history::attribution(&app), None, "no history sent yet");
    put_up(&mut app, "l01", 130.0, 145.0);
    put_up(&mut app, "l02", 205.0, 220.0);
    assert_eq!(crate::history::attribution(&app).as_deref(), Some("Lifter history from Attempt (attemptpl.com), invented test data."));
    let a = crate::history::addresses(&app);
    assert_eq!(a, ["Avery Lindqvist: https://www.attemptpl.com/athletes/avery-lindqvist"], "medium, not shown: left out");
}
