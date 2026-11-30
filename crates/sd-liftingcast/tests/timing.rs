//! The timing side channel (`timing.rs`): the live follower against the mock CouchDB, and the
//! player on the real two-platform recording fed through `sd_core::timings::Tracker`.

mod mock;

use std::collections::HashSet;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use mock::*;
use sd_core::timings::{self, Call, Event, Tracker};
use sd_liftingcast::timing::{Current, Decision};
use sd_liftingcast::{Config, Follower, TimingRead, connect, playback};
use sd_model::{Lift, Verdict};

const P1: &str = "pb36fa0im0tr";
const P2: &str = "pt8s00z9ncg7";

fn config(mock: &Mock) -> Config {
    let mut c = Config::with_password(MEET, PASSWORD);
    c.base_url = mock.url.clone();
    c.platform_id = Some("p1".into());
    c.heartbeat = Duration::from_millis(300);
    c
}

/// Waits until at least one read is pending, then a little longer for any that follow it.
fn next_reads(f: &Follower) -> Vec<TimingRead> {
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut out = Vec::new();
    while Instant::now() < deadline {
        out.extend(f.drain_timings());
        if !out.is_empty() {
            std::thread::sleep(Duration::from_millis(150));
            out.extend(f.drain_timings());
            return out;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("timed out waiting for a timing read");
}

fn docs() -> Vec<Value> {
    vec![
        platform("p1", "Platform 1", Some("a2-ljane"), "initial"),
        platform("p2", "Platform 2", None, "initial"),
        lifter("ljane", "Jane Doe", "p1", "A", 4),
        lifter("lsam", "Sam Lee", "p1", "A", 7),
        attempt("ljane", 1, "squat", json!("1"), json!(135), Some("good")),
        attempt("ljane", 2, "squat", json!("2"), json!(142.5), None),
        attempt("lsam", 1, "squat", json!(1), json!(150), None),
    ]
}

#[test]
fn the_follower_sends_ids_on_load_and_on_each_change_that_matters() {
    let mock = Mock::start(json!(1), docs());
    let f = connect(config(&mock));

    let reads = next_reads(&f);
    assert_eq!(reads.len(), 1, "one read after the load");
    let r = &reads[0];
    assert_eq!(
        r.current,
        [Current {
            platform_id: "p1".into(),
            attempt_id: "a2-ljane".into(),
            lifter_id: Some("ljane".into()),
            lifter_name: Some("Jane Doe".into()),
            lift: Some(Lift::Squat),
            attempt: Some(2),
            weight: Some(142.5),
        }],
        "p2 has no current attempt"
    );
    assert_eq!(r.decisions, [Decision { attempt_id: "a1-ljane".into(), platform_id: Some("p1".into()), result: Verdict::Good }]);

    // A change the log does not care about (a lot number) sends nothing.
    let mut sam = lifter("lsam", "Sam Lee", "p1", "A", 8);
    sam["_rev"] = json!("2-x");
    mock.push_changes("2", vec![change(2, sam)]);
    // Jane's second attempt decided and Sam called, in one batch.
    mock.push_changes("4", vec![
        change(3, attempt("ljane", 2, "squat", json!("2"), json!(142.5), Some("good"))),
        change(4, platform("p1", "Platform 1", Some("a1-lsam"), "initial")),
    ]);
    let reads = next_reads(&f);
    assert_eq!(reads.len(), 1, "{reads:#?}");
    assert_eq!(reads[0].current[0].attempt_id, "a1-lsam");
    assert_eq!(reads[0].decisions.iter().map(|d| d.attempt_id.as_str()).collect::<Vec<_>>(), ["a1-ljane", "a2-ljane"]);

    // Corrected lights: the result changes.
    mock.push_changes("5", vec![change(5, attempt("ljane", 2, "squat", json!("2"), json!(142.5), Some("bad")))]);
    let reads = next_reads(&f);
    assert_eq!(reads.last().unwrap().decisions[1], Decision { attempt_id: "a2-ljane".into(), platform_id: Some("p1".into()), result: Verdict::Bad });
    drop(f);
    assert!(mock.requests().iter().all(|r| r.method == "GET"));
}

/// How phase 2b turns a read into tracker calls (kept here so the real data is checked end to end).
fn feed(t: &mut Tracker, t_ms: i64, read: &TimingRead) -> Vec<Event> {
    let mut out = Vec::new();
    for c in &read.current {
        let (Some(lifter_ref), Some(lift), Some(attempt)) = (&c.lifter_id, c.lift, c.attempt) else { continue };
        let call = Call {
            platform_ref: c.platform_id.clone(),
            attempt_ref: c.attempt_id.clone(),
            lifter_ref: lifter_ref.clone(),
            lifter_name: c.lifter_name.clone().unwrap_or_default(),
            lift,
            attempt,
            weight_kg: c.weight,
        };
        out.extend(t.observe_current(t_ms, Some(&call)));
    }
    for d in &read.decisions {
        out.extend(t.observe_result(t_ms, d.platform_id.as_deref().unwrap_or(""), &d.attempt_id, Some(d.result)));
    }
    out
}

#[test]
fn a_real_recording_gives_calls_on_both_platforms_and_restarts_cleanly() {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/tx-collegiate-state-2026-11-21-15min.jsonl");
    let p = playback::open(path, Some(P1.into()), 1e9).unwrap();
    assert!(!p.meet_id().is_empty());
    let _ = p.drain();
    let reads = p.drain_timings();
    assert!(reads.len() > 2, "{} reads", reads.len());
    assert!(reads.windows(2).all(|w| w[0] != w[1]), "only changed reads are sent");

    let mut t = Tracker::new();
    let mut log = Vec::new();
    for (i, r) in reads.iter().enumerate() {
        log.extend(feed(&mut t, 1_000 * i as i64, r));
    }
    let calls: Vec<&Call> = log.iter().filter_map(|e| if let Event::Called { call, .. } = e { Some(call) } else { None }).collect();
    let platforms: HashSet<&str> = calls.iter().map(|c| c.platform_ref.as_str()).collect();
    assert_eq!(platforms, HashSet::from([P1, P2]));
    assert!(calls.iter().all(|c| c.attempt_ref.starts_with('a') && c.lifter_ref.starts_with('l') && (1..=3).contains(&c.attempt)));
    assert!(log.iter().any(|e| matches!(e, Event::Decided { .. })));

    // After a "restart" the last read again logs nothing.
    let text: String = log.iter().map(|e| timings::to_line(e) + "\n").collect();
    let (events, skipped) = timings::parse_log(&text);
    assert_eq!((events.len(), skipped), (log.len(), 0));
    let mut again = Tracker::from_log(&events);
    assert!(feed(&mut again, 99_999, reads.last().unwrap()).is_empty());
}
