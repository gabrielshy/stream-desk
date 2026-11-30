//! Referee cards and no-lift reasons through the app: `decision` and `last.decision`, the rule
//! Off, the held cards, the label grid, the Now dock, the log line, `lifts.csv` and the
//! anonymised 15-minute fixture end to end. Invented names only.

use std::cell::RefCell;
use std::time::Duration;

use serde_json::{Value, json};
use sd_liftingcast::playback;
use sd_model::{Card, Cards, Lift, MeetState, RefCall, RefPos, Verdict};
use sd_settings::reasons::Preset;

use crate::state::App;
use crate::tests::runtime;

const FIXTURE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../crates/sd-liftingcast/tests/fixtures/tx-collegiate-state-2026-11-21-15min.jsonl");
const B: Verdict = Verdict::Bad;
const G: Verdict = Verdict::Good;

fn cards(list: &[Card]) -> Cards {
    Cards { red: list.contains(&Card::Red), blue: list.contains(&Card::Blue), yellow: list.contains(&Card::Yellow) }
}

fn calls(lights: [Verdict; 3], shown: [&[Card]; 3]) -> [RefCall; 3] {
    [0, 1, 2].map(|i| RefCall { pos: RefPos::ALL[i], good: lights[i] == G, cards: cards(shown[i]) })
}

fn states(app: &App) -> Vec<Value> {
    let Some(log) = &app.out.captured else { return Vec::new() };
    log.borrow_mut().drain(..).filter_map(|s| serde_json::from_str::<Value>(&s).ok()).filter(|v| v["type"] == "state").collect()
}

/// The sample meet with l1's second squat decided with these lights and cards.
fn decided(lights: [Verdict; 3], shown: [&[Card]; 3]) -> MeetState {
    let mut m = MeetState { clock: None, ..MeetState::sample() };
    let good = lights.iter().filter(|v| **v == G).count() >= 2;
    let c = calls(lights, shown);
    m.lights = Some(lights);
    m.calls = Some(c);
    m.lifters[0].attempts.squat[1].result = Some(if good { G } else { B });
    m.lifters[0].attempts.squat[1].calls = Some(c);
    m
}

fn fixture() -> App {
    let mut app = App::fixture();
    app.out.captured = Some(RefCell::new(Vec::new()));
    crate::dispatch::meet_changed(&mut app, MeetState { clock: None, ..MeetState::sample() }, 0.0);
    states(&app);
    app
}

#[test]
fn a_split_no_lift_sends_decision_and_last_decision_and_logs_the_reasons() {
    let mut app = fixture();
    let m = decided([B, G, B], [&[Card::Red], &[], &[Card::Red, Card::Blue]]);
    crate::dispatch::meet_changed(&mut app, m, 1.0);
    let s = states(&app).pop().expect("a state");
    let want = json!({"result": "bad",
        "refs": [{"pos": "left", "good": false, "cards": ["red"]}, {"pos": "head", "good": true, "cards": []},
                 {"pos": "right", "good": false, "cards": ["red", "blue"]}],
        "reasons": [{"card": "red", "refs": ["left", "right"], "label": "Depth", "detail": "The hip crease did not go below the top of the knees."},
                    {"card": "blue", "refs": ["right"], "label": "Lockout, bounce or bar dip",
                     "detail": "Knees not locked at the start or finish, a double bounce or second recovery attempt, or the bar dipping on the way up."}]});
    assert_eq!(s["decision"], want);
    assert_eq!(s["last"]["decision"], want, "last.decision for the replay");
    assert!(crate::tests::log_has(&app, "No lift. Depth: left, right. Lockout, bounce or bar dip: right."), "{:?}", app.engine.desk.log);
}

#[test]
fn the_held_cards_survive_the_next_call() {
    let mut app = fixture();
    crate::dispatch::meet_changed(&mut app, decided([B, B, B], [&[Card::Yellow], &[Card::Yellow], &[Card::Yellow]]), 1.0);
    // The next lifter is called a second later: LiftingCast's state has no lights any more.
    let mut next = decided([B, B, B], [&[Card::Yellow]; 3]);
    next.lights = None;
    next.calls = None;
    next.current_id = Some("l2".into());
    crate::dispatch::meet_changed(&mut app, next, 2.0);
    let s = states(&app).pop().expect("a state");
    assert_eq!(s["currentId"], "l1", "held");
    assert_eq!(s["decision"]["reasons"], json!([{"card": "yellow", "refs": ["left", "head", "right"], "label": "Failed or technical fault",
        "detail": "Yellow covers a lift that was not completed, foot movement, a missed signal, spotter contact, or a dropped bar."}]));
    // After the hold, `decision` goes with the lights but `last.decision` stays.
    crate::overlay_state::tick(&mut app, 8.0);
    let s = states(&app).pop().expect("a state");
    assert!(s.get("decision").is_none() && s["lights"].is_null());
    assert_eq!(s["last"]["decision"]["refs"][0]["cards"], json!(["yellow"]));
}

#[test]
fn a_good_lift_with_a_dissent_and_the_rule_off() {
    let mut app = fixture();
    crate::dispatch::meet_changed(&mut app, decided([G, B, G], [&[], &[Card::Red], &[]]), 1.0);
    let s = states(&app).pop().expect("a state");
    assert_eq!(s["decision"]["result"], "good");
    assert_eq!(s["decision"]["reasons"], json!([]));
    assert_eq!(s["decision"]["refs"][1], json!({"pos": "head", "good": false, "cards": ["red"]}));
    // Off: nothing about cards reaches the overlay, also in `last`.
    crate::reasons::set_show(&mut app, false);
    crate::overlay_state::send(&mut app, 1.5);
    let s = states(&app).pop().expect("a state");
    let off = json!({"result": "good", "refs": [{"pos": "left", "good": true, "cards": []}, {"pos": "head", "good": false, "cards": []},
        {"pos": "right", "good": true, "cards": []}], "reasons": []});
    assert_eq!((&s["decision"], &s["last"]["decision"]), (&off, &off));
    assert!(!s.to_string().contains("\"red\""), "no card colour anywhere: {s}");
}

#[test]
fn labels_are_cut_at_28_presets_follow_and_reset_puts_them_back() {
    let mut app = App::fixture();
    app.reasons.labels[0][0].replace_text("Hip crease above the knee, clearly");
    crate::reasons::edited(&mut app);
    assert_eq!(app.reasons.labels[0][0].text, "Hip crease above the knee, c");
    assert_eq!(app.reasons.table.squat.red.label.chars().count(), 28);
    assert!(crate::reasons::edited_here(&app));
    // IPF: bench red takes the IPF label (unchanged by the operator); the edited squat label stays.
    crate::reasons::set_preset(&mut app, Preset::Ipf);
    assert_eq!(app.reasons.table.bench.red.label, "Bar or elbow depth");
    assert_eq!(app.reasons.labels[1][0].text, "Bar or elbow depth");
    assert_eq!(app.reasons.table.squat.red.label, "Hip crease above the knee, c");
    crate::reasons::reset(&mut app);
    assert_eq!(app.reasons.table.squat.red.label, "Depth");
    assert!(!crate::reasons::edited_here(&app));
    // Saved and exported with the settings.
    app.reasons.labels[2][2].replace_text("Did not finish");
    crate::reasons::edited(&mut app);
    let s = crate::persist::snapshot(&mut app);
    assert_eq!(s.no_lift_reasons.dead.yellow.label, "Did not finish");
    assert_eq!(s.no_lift_reasons.preset, Preset::Ipf);
    let text = sd_settings::transfer::export_json(&s, "2026-11-22").expect("export");
    let back = sd_settings::transfer::parse_import(text.as_bytes()).expect("import");
    let mut other = App::fixture();
    crate::reasons::loaded(&mut other, &back.no_lift_reasons);
    assert_eq!(other.reasons.labels[2][2].text, "Did not finish");
    assert_eq!(other.reasons.table, app.reasons.table);
}

#[test]
fn the_automation_tab_has_the_section_with_a_live_counter() {
    let mut app = App::fixture();
    app.tab = crate::state::Tab::Automation;
    let mut rt = runtime(app);
    rt.frame(0.1);
    let text = |rt: &rune::Runtime<App>, k: &str| rt.elements().into_iter().find(|e| e.key.as_deref() == Some(k)).and_then(|e| e.text);
    assert!(rt.find("rule-no-lift-reasons-on").is_some());
    assert_eq!(text(&rt, "no-lift-squat-red-count").as_deref(), Some("5/28"));
    rt.update(|a, _| {
        a.reasons.labels[0][0].replace_text("Too high");
        crate::reasons::edited(a);
    });
    rt.frame(0.1);
    assert_eq!(text(&rt, "no-lift-squat-red-count").as_deref(), Some("8/28"));
    rt.update(|_, tx| tx.scroll_into_view("rule-row-no-lift-reasons"));
    rt.frame(1.0);
    crate::tests::press(&mut rt, "rule-no-lift-reasons-off");
    assert!(!rt.state.reasons.table.show);
    rt.update(|_, tx| tx.scroll_into_view("no-lift-reset"));
    rt.frame(1.0);
    crate::tests::press(&mut rt, "no-lift-reset");
    assert_eq!(rt.state.reasons.table.squat.red.label, "Depth");
}

#[test]
fn the_now_dock_shows_the_cards_and_the_reasons() {
    let mut app = fixture();
    crate::dispatch::meet_changed(&mut app, decided([B, B, G], [&[Card::Red], &[Card::Red], &[]]), 1.0);
    let mut rt = runtime(app);
    rt.frame(0.1);
    let els = rt.elements();
    let text = |k: &str| els.iter().find(|e| e.key.as_deref() == Some(k)).and_then(|e| e.text.clone());
    assert_eq!(text("now-reasons").as_deref(), Some("Depth: left, head."));
    assert!(els.iter().any(|e| e.key.as_deref() == Some("cards-left-r")) && els.iter().any(|e| e.key.as_deref() == Some("cards-head-r")));
    assert!(!els.iter().any(|e| e.key.as_deref().is_some_and(|k| k.starts_with("cards-right-"))), "a white light shows no chip");
}

#[test]
fn the_spreadsheet_has_card_columns_and_starts_a_new_file_beside_an_old_one() {
    let dir = tempfile::tempdir().expect("temp");
    let day = dir.path();
    assert_eq!(crate::clips::csv_path(day), day.join("lifts.csv"));
    // An older file without the card columns: a new file beside it.
    std::fs::write(day.join("lifts.csv"), "\u{feff}\"Stream time\",\"Time\",\"Clip\"\r\n\"\",\"x\",\"y\"\r\n").expect("old");
    assert_eq!(crate::clips::csv_path(day), day.join("lifts 2.csv"));
    std::fs::write(day.join("lifts 2.csv"), format!("\u{feff}{}\r\n", crate::clips::header_line())).expect("new");
    assert_eq!(crate::clips::csv_path(day), day.join("lifts 2.csv"), "a file with this header is used again");
    let mut app = fixture();
    let m = decided([B, G, B], [&[Card::Red], &[], &[Card::Red, Card::Blue]]);
    app.meet = Some(MeetState { lights: None, calls: None, ..MeetState { clock: None, ..MeetState::sample() } });
    let mut events = sd_core::diff(app.meet.as_ref(), &m);
    let found = crate::overlay_state::on_meet(&mut app, &m, &mut events, 1.0).expect("decided");
    let d = crate::clips::decided(&app, &found);
    let row = crate::clips::csv_row(&d, "001.mkv");
    let line = row.trim_end();
    let cells: Vec<String> = line[1..line.len() - 1].split("\",\"").map(String::from).collect();
    assert_eq!(cells.len(), crate::clips::CSV_HEADER.len());
    assert_eq!(&cells[15..], ["001.mkv", "red", "", "red, blue", "Depth: left, right. Lockout, bounce or bar dip: right."]);
    assert_eq!(&crate::clips::CSV_HEADER[16..], ["Cards 1", "Cards 2", "Cards 3", "Reasons"]);
}

/// The anonymised 15-minute fixture (from a real meet) through the app: every state with
/// lights has a `decision` with three referees; every no-lift has cards and reasons.
#[test]
fn the_recorded_fixtures_no_lifts_carry_cards_end_to_end() {
    let mut app = App::start();
    app.out.captured = Some(RefCell::new(Vec::new()));
    let mut rt = runtime(app);
    let player = playback::open(FIXTURE, None, 1e-9).expect("the fixture opens");
    rt.update(|s, tx| {
        s.lc.rec.path = Some(FIXTURE.into());
        crate::lc_play::begin(s, player, tx.clock());
    });
    let (mut lit, mut no_lifts, mut with_reasons, mut lasts) = (0, 0, 0, 0);
    let mut seen_attempts = std::collections::BTreeSet::new();
    for t in 0..=890u64 {
        if let Some(p) = &rt.state.lc.rec.player {
            p.jump_to(Duration::from_secs(t));
        }
        rt.frame(1.0);
        for s in states(&rt.state) {
            if s["lights"].is_array() {
                lit += 1;
                let d = &s["decision"];
                assert_eq!(d["refs"].as_array().map(Vec::len), Some(3), "t={t} {s}");
                if d["result"] == "bad" {
                    no_lifts += 1;
                    assert!(d["reasons"].as_array().is_some_and(|r| !r.is_empty()), "t={t}: a no-lift without reasons {d}");
                    with_reasons += 1;
                    seen_attempts.insert(format!("{}-{}-{}", s["currentId"], s["lift"], s["attempt"]));
                }
            } else {
                assert!(s.get("decision").is_none(), "decision only with lights");
            }
            if s["last"]["lights"].is_array() {
                lasts += 1;
                assert_eq!(s["last"]["decision"]["refs"].as_array().map(Vec::len), Some(3));
            }
        }
    }
    println!("fixture: {lit} states with lights, {no_lifts} of them no-lifts ({} attempts), {with_reasons} with reasons, {lasts} with last.decision", seen_attempts.len());
    assert!(no_lifts > 0 && !seen_attempts.is_empty(), "the fixture has no-lifts");
    assert!(rt.state.engine.desk.log.iter().any(|l| l.text.starts_with("No lift. ") && l.text.contains(": ")), "a log line with reasons");
    let _ = Lift::Squat;
}
