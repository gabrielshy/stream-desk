//! Playback of a real recording: the first 15 minutes of a live two-platform meet on 2026-11-21
//! (`fixtures/tx-collegiate-state-2026-11-21-15min.jsonl`; lifter names invented, birthDate and
//! changes removed). Also: the player gives the same stream as the live follower fed the same data,
//! and a recording written by `connect_recording` plays back.

mod mock;

use std::time::{Duration, Instant};

use serde_json::{Value, json};

use mock::*;
use sd_liftingcast::recording::{self, Event};
use sd_liftingcast::{Config, Follower, Status, Update, connect, connect_recording, playback};
use sd_model::{MeetState, Verdict};

const G: Verdict = Verdict::Good;
const P1: &str = "pb36fa0im0tr";
const P2: &str = "pt8s00z9ncg7";
const GRAY: &str = "lhypdo0rf2m6";
const DEVON: &str = "l7csq5v8gnac";
const INDY: &str = "lkqmkudzx7la";

fn path() -> &'static str {
    concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/tx-collegiate-state-2026-11-21-15min.jsonl")
}

fn meets(updates: &[Update]) -> Vec<&MeetState> {
    updates.iter().filter_map(|u| if let Update::Meet(m) = u { Some(m) } else { None }).collect()
}

fn next_ids(m: &MeetState) -> Vec<&str> {
    m.upcoming().take(2).map(|l| l.id.as_str()).collect()
}

/// Plays the whole recording at once (a huge speed), so every same-time group is applied in
/// order and the clock is read at each group's recorded time.
fn play_all(platform: &str) -> Vec<Update> {
    let p = playback::open(path(), Some(platform.into()), 1e9).unwrap();
    let all = p.drain();
    assert!(p.finished());
    all
}

#[test]
fn recording_is_read() {
    let rec = recording::read(path()).unwrap();
    assert_eq!(rec.meet, "mkkqgh1kxe8m");
    let Event::Snapshot(docs) = &rec.events[0].1 else { panic!("first event is not the snapshot") };
    assert!(docs.len() > 1400, "{}", docs.len());
    assert_eq!(rec.events.len(), 347);
    assert!(rec.events[1..].iter().all(|(_, e)| matches!(e, Event::Change(_))));
    assert!(rec.duration() > 890.0 && rec.duration() <= 900.0, "{}", rec.duration());
}

#[test]
fn playback_reproduces_a_full_attempt_cycle() {
    let all = play_all(P1);
    assert_eq!(all[0], Update::Status(Status::Connecting));
    assert!(matches!(&all[1], Update::Platforms(p) if p.len() == 2));
    assert!(matches!(&all[2], Update::Info(i) if i.units == "KG"));
    assert!(all.contains(&Update::Status(Status::Live)));
    let m = meets(&all);

    // Loaded mid-attempt: GRAY on the platform, clock already running (counted from load).
    assert_eq!(m[0].current_id.as_deref(), Some(GRAY));
    assert_eq!(m[0].clock, Some(60));
    assert_eq!(next_ids(m[0]), [DEVON, INDY], "on deck, in the hole");

    // Walk the stream: each step must come after the previous one.
    let mut i = 0;
    let mut step = |what: &str, pred: &dyn Fn(&MeetState) -> bool| {
        let at = m[i..].iter().position(|s| pred(s)).unwrap_or_else(|| panic!("no {what} after #{i}"));
        i += at;
        m[i]
    };
    let s = step("clock reset", &|s| s.current_id.as_deref() == Some(GRAY) && s.clock.is_none());
    assert_eq!(s.lights, None);
    let s = step("three lights", &|s| s.lights.is_some());
    assert_eq!((s.current_id.as_deref(), s.lights), (Some(GRAY), Some([G, G, G])));
    assert_eq!(s.current().unwrap().attempts.squat[1].result, Some(G));
    // About 1 s later the scorer calls the next lifter: the one the order had on deck. The referee
    // documents still hold the last decision for about 3 s more; those lights are GRAY's, so they
    // are not shown beside DEVON.
    let s = step("next lifter called", &|s| s.current_id.as_deref() != Some(GRAY));
    assert_eq!((s.current_id.as_deref(), s.clock, s.lights), (Some(DEVON), None, None));
    assert_eq!(next_ids(s)[0], INDY);
    let s = step("lights off", &|s| s.lights.is_none());
    assert_eq!(s.current_id.as_deref(), Some(DEVON));
    let s = step("clock start", &|s| s.clock.is_some());
    assert_eq!((s.current_id.as_deref(), s.clock), (Some(DEVON), Some(60)));
    let s = step("DEVON's lights", &|s| s.lights.is_some());
    assert_eq!((s.current_id.as_deref(), s.lights, s.clock), (Some(DEVON), Some([G, G, G]), None));
    let s = step("INDY called", &|s| s.current_id.as_deref() != Some(DEVON));
    assert_eq!(s.current_id.as_deref(), Some(INDY));
    // No break timer ran in these 15 minutes, and no flag was raised.
    assert!(!all.iter().any(|u| matches!(u, Update::BreakTimer(_))));
    assert!(all.iter().filter(|u| matches!(u, Update::Flags(_))).count() == 1);
}

/// Every time the scorer moved `currentAttemptId` on, was the new lifter the one the lifting-order
/// rule had on deck? Checked on both platforms over the whole recording.
#[test]
fn lifting_order_rule_predicts_the_scorers_calls() {
    for platform in [P1, P2] {
        let all = play_all(platform);
        let m = meets(&all);
        let (mut calls, mut hits, mut misses) = (0, 0, Vec::new());
        for w in m.windows(2) {
            let (before, after) = (w[0], w[1]);
            if after.current_id == before.current_id || after.current_id.is_none() {
                continue;
            }
            calls += 1;
            let predicted = before.upcoming().next().map(|l| l.id.clone());
            if predicted == after.current_id {
                hits += 1;
            } else {
                misses.push((before.lift, before.attempt, before.flight.clone(), predicted, after.current_id.clone()));
            }
        }
        eprintln!("{platform}: {hits} of {calls} calls were the predicted on-deck lifter; misses {misses:?}");
        assert!(calls >= 15, "{platform}: {calls} calls");
        // The only miss allowed is the change of round (the order is anchored to the current
        // round, so the last lifter of a round has nobody on deck).
        assert!(misses.iter().all(|(_, _, _, predicted, _)| predicted.is_none()), "{platform}: {misses:?}");
        assert!(misses.len() <= 2, "{platform}: {hits}/{calls}, misses {misses:?}");
    }
}

/// Same documents, same updates: the recording served by the mock CouchDB to the live follower
/// gives the same `Update` stream as the player, once the clock's seconds are set aside (the
/// follower reads it in wall time, the player in recording time).
#[test]
fn playback_matches_the_live_follower() {
    let rec = recording::read(path()).unwrap();
    let Event::Snapshot(docs) = &rec.events[0].1 else { panic!() };
    let mock = Mock::start_public(json!("0"), docs.clone());
    let mut groups: Vec<(f64, Vec<Value>)> = Vec::new();
    for (t, e) in &rec.events[1..] {
        let Event::Change(row) = e else { panic!() };
        match groups.last_mut() {
            Some((gt, rows)) if gt == t => rows.push(row.clone()),
            _ => groups.push((*t, vec![row.clone()])),
        }
    }
    for (n, (_, rows)) in groups.iter().enumerate() {
        mock.push_changes(&(n + 1).to_string(), rows.clone());
    }
    let mut c = Config::public(MEET);
    c.base_url = mock.url.clone();
    c.platform_id = Some(P1.into());
    c.heartbeat = Duration::from_millis(300);
    let f = connect(c);
    let last = groups.len().to_string();
    let deadline = Instant::now() + Duration::from_secs(60);
    while !mock.since_values().contains(&last) {
        assert!(Instant::now() < deadline, "follower did not reach the end");
        std::thread::sleep(Duration::from_millis(20));
    }
    std::thread::sleep(Duration::from_millis(200));
    let live = f.drain();
    drop(f);

    let normal = |u: &[Update]| -> Vec<Update> {
        let mut out: Vec<Update> = Vec::new();
        for u in u {
            let u = match u {
                Update::Status(_) => continue,
                // Coalesced by time (wall time live, recording time played), like the clock.
                Update::Roster(_) => continue,
                Update::Meet(m) => {
                    let mut m = m.clone();
                    m.clock = m.clock.map(|_| 0);
                    Update::Meet(m)
                }
                other => other.clone(),
            };
            if out.last() != Some(&u) {
                out.push(u);
            }
        }
        out
    };
    let (live, played) = (normal(&live), normal(&play_all(P1)));
    assert!(played.len() > 60, "{}", played.len());
    if let Some(i) = (0..live.len().min(played.len())).find(|i| live[*i] != played[*i]) {
        let brief = |u: &Update| match u {
            Update::Meet(m) => format!("Meet cur={:?} clock={:?} lights={:?} n={} next={:?}", m.current_id, m.clock, m.lights, m.lifters.len(), next_ids(m)),
            o => format!("{o:?}"),
        };
        panic!("first difference at #{i}:
 live   {}
 played {}
 prev   {}", brief(&live[i]), brief(&played[i]), brief(&live[i - 1]));
    }
    assert_eq!(live.len(), played.len());
}

#[test]
fn jump_to_forwards_and_back() {
    let p = playback::open(path(), Some(P1.into()), 1.0).unwrap();
    p.drain();
    let last_meet = |p: &sd_liftingcast::Player| meets(&p.drain()).last().map(|m| (*m).clone());

    p.jump_to(Duration::from_secs(80)); // INDY called at 76.5 s, clock not yet started
    let ups = p.drain();
    assert!(meets(&ups).len() <= 2, "a jump queues the end state, not every step: {}", ups.len());
    let m = meets(&ups).last().map(|m| (*m).clone()).unwrap();
    assert_eq!((m.current_id.as_deref(), m.clock), (Some(INDY), None));

    p.jump_to(Duration::from_secs(90)); // INDY's clock started at 87.17 s
    let m = last_meet(&p).unwrap();
    assert!(matches!(m.clock, Some(57..=58)), "clock counted from its recorded start: {:?}", m.clock);

    p.jump_to(Duration::from_secs(30)); // back: DEVON called, clock not started
    let m = last_meet(&p).unwrap();
    assert_eq!((m.current_id.as_deref(), m.clock, m.lights), (Some(DEVON), None, None));
    assert!(p.position() >= Duration::from_secs(30) && p.position() < Duration::from_secs(31));
    assert!(!p.finished());
}

#[test]
fn connect_recording_writes_a_playable_recording() {
    let rec = recording::read(path()).unwrap();
    let Event::Snapshot(docs) = &rec.events[0].1 else { panic!() };
    let mock = Mock::start_public(json!("100-abc"), docs.clone());
    let dir = std::env::temp_dir().join(format!("sd-lc-rec-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("rec.jsonl");
    let mut c = Config::public(MEET);
    c.base_url = mock.url.clone();
    c.platform_id = Some(P1.into());
    c.heartbeat = Duration::from_millis(300);
    let f: Follower = connect_recording(c, &file).unwrap();
    // Feed the first three groups of the real recording (GRAY's decision and DEVON being called).
    let rows: Vec<Value> = rec.events[1..10].iter().map(|(_, e)| if let Event::Change(r) = e { r.clone() } else { panic!() }).collect();
    mock.push_changes("101", rows);
    let deadline = Instant::now() + Duration::from_secs(10);
    while !mock.since_values().contains(&"101".to_owned()) {
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(20));
    }
    drop(f);

    let text = std::fs::read_to_string(&file).unwrap();
    let lines: Vec<Value> = text.lines().map(|l| serde_json::from_str(l).unwrap()).collect();
    assert!(text.starts_with(r#"{"t":0.0,"kind":"snapshot","meet":"mtestmeet01","started":""#), "{}", &text[..80]);
    assert!(text.lines().nth(1).unwrap().contains(r#","kind":"change","id":"#));
    assert_eq!((lines[0]["kind"].as_str(), lines[0]["t"].as_f64()), (Some("snapshot"), Some(0.0)));
    assert_eq!((lines[0]["meet"].as_str(), lines[0]["update_seq"].as_str()), (Some(MEET), Some("100-abc")));
    assert_eq!(lines[0]["docs"].as_array().unwrap().len(), docs.len());
    assert_eq!(lines.len(), 10);
    assert!(lines[1..].iter().all(|l| l["kind"] == "change" && l["deleted"] == false && l["doc"].is_object()));

    let p = playback::open(&file, Some(P1.into()), 1e9).unwrap();
    let all = p.drain();
    let m = meets(&all);
    assert_eq!(m.last().unwrap().current_id.as_deref(), Some(DEVON));
    std::fs::remove_dir_all(&dir).ok();
}
