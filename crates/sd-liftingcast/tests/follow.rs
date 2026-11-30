//! End-to-end tests of the follower against the scripted mock CouchDB on 127.0.0.1.

mod mock;

use std::time::{Duration, Instant};

use serde_json::{Value, json};

use mock::*;
use sd_liftingcast::{Config, Follower, HttpError, PlatformInfo, Status, Update, connect, fetch_all_docs};
use sd_model::{Attempt, Lift, MeetState, Verdict};

const G: Verdict = Verdict::Good;
const B: Verdict = Verdict::Bad;

/// Password mode (the main database with Basic auth).
fn config(mock: &Mock) -> Config {
    let mut c = Config::with_password(MEET, PASSWORD);
    c.base_url = mock.url.clone();
    c.platform_id = Some("p1".into());
    c.heartbeat = Duration::from_millis(300);
    c.backoff_min = Duration::from_millis(50);
    c.backoff_max = Duration::from_millis(200);
    c
}

/// Polls until `pred` matches an update; returns it, or panics with what was seen.
fn wait_for(f: &Follower, what: &str, mut pred: impl FnMut(&Update) -> bool) -> Update {
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut seen = Vec::new();
    while Instant::now() < deadline {
        while let Some(u) = f.try_recv() {
            if pred(&u) {
                return u;
            }
            seen.push(u);
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("timed out waiting for {what}; saw {seen:#?}");
}

fn wait_meet(f: &Follower, what: &str, mut pred: impl FnMut(&MeetState) -> bool) -> MeetState {
    match wait_for(f, what, |u| matches!(u, Update::Meet(m) if pred(m))) {
        Update::Meet(m) => m,
        _ => unreachable!(),
    }
}

fn ids(m: &MeetState) -> Vec<&str> {
    m.lifters.iter().map(|l| l.id.as_str()).collect()
}

fn meet_docs() -> Vec<Value> {
    vec![
        platform("p1", "Platform 1", Some("a2-l1"), "initial"),
        platform("p2", "Platform 2", None, "initial"),
        json!({"_id": "d1", "name": "Men's Raw Open",
               "weightClasses": {"w-5": {"_id": "w-5", "name": "82.5", "maxWeight": 82.5}}}),
        {
            let mut l = lifter("l1", "Mateo Villarreal", "p1", "A", 14);
            l["divisions"] = json!([{"rawOrEquipped": "RAW", "divisionId": "d1", "declaredAwardsWeightClassId": "w-5"}]);
            l
        },
        lifter("l2", "Daniel Okafor", "p1", "A", 3),
        lifter("l3", "Tran Minh Khoa", "p1", "A", 21),
        lifter("l9", "Flight B Lifter", "p1", "B", 1),
        lifter("l4", "Other Platform", "p2", "A", 2),
        attempt("l1", 1, "squat", json!("1"), json!(190), Some("good")),
        attempt("l1", 2, "squat", json!("2"), json!(205), None),
        attempt("l1", 3, "squat", json!("3"), Value::Null, None),
        attempt("l2", 1, "squat", json!(1), json!(200), Some("good")),
        attempt("l2", 2, "squat", json!(2), json!("212.5"), None),
        attempt("l3", 1, "squat", json!("1"), json!(207.5), Some("good")),
        attempt("l3", 2, "squat", json!("2"), json!(215), None),
        attempt("l9", 1, "squat", json!("1"), json!(200), None),
        attempt("l4", 1, "squat", json!("1"), json!(100), None),
        // Malformed and unknown documents: all must be ignored without disturbing the rest.
        json!({"_id": "a5-l2", "lifterId": "l2", "liftName": 7, "attemptNumber": [1], "weight": {"x": 1}}),
        json!({"_id": "lbad", "name": 5, "platformId": "p1", "lot": "abc", "session": null}),
        json!({"_id": "zunknown", "foo": "bar"}),
        json!({"_id": "_design/app", "views": {}}),
    ]
}

#[test]
fn follows_a_meet_end_to_end() {
    let mut rows: Vec<Value> =
        meet_docs().into_iter().map(|d| json!({"id": d["_id"], "key": d["_id"], "value": {}, "doc": d})).collect();
    rows.push(json!({"id": "a9-nodoc", "key": "a9-nodoc", "value": {}}));
    rows.push(json!({"id": "x", "key": "x", "value": {}, "doc": "not an object"}));
    rows.push(json!({"id": "y", "key": "y", "value": {}, "doc": {"no_id": true}}));
    let mock = Mock::start_rows(json!(10), rows);
    let f = connect(config(&mock));

    // Initial load.
    let platforms = wait_for(&f, "platforms", |u| matches!(u, Update::Platforms(_)));
    assert_eq!(
        platforms,
        Update::Platforms(vec![
            PlatformInfo { id: "p1".into(), name: "Platform 1".into() },
            PlatformInfo { id: "p2".into(), name: "Platform 2".into() },
        ])
    );
    let m = wait_meet(&f, "initial meet", |_| true);
    assert_eq!(m.current_id.as_deref(), Some("l1"));
    assert_eq!((m.lift, m.attempt), (Lift::Squat, 2));
    assert_eq!(ids(&m), ["l1", "l2", "l3"], "current, on deck, in the hole; flight B and platform 2 excluded");
    assert_eq!(m.upcoming().next().map(|l| l.id.as_str()), Some("l2"));
    let l1 = m.current().unwrap();
    assert_eq!(l1.name, "Mateo Villarreal");
    assert_eq!(l1.lot, 14);
    assert_eq!(l1.flight, "A");
    assert_eq!(l1.class_label, "Men's Raw Open 82.5 kg");
    assert_eq!(
        l1.attempts.squat,
        [
            Attempt { weight: Some(190.0), result: Some(G), calls: None },
            Attempt { weight: Some(205.0), result: None, calls: None },
            Attempt { weight: None, result: None, calls: None },
        ]
    );
    assert_eq!(l1.attempts.bench, [Attempt::default(); 3]);
    assert_eq!(m.lifters[1].attempts.squat[1].weight, Some(212.5), "weight as numeric string");
    assert_eq!(m.lifters[1].attempts.squat[0].result, Some(G), "attemptNumber as number");
    assert_eq!(m.lifters[1].class_label, "", "no division link: left empty");
    assert_eq!((m.flight.as_str(), m.division.as_str()), ("A", "Men's Raw Open 82.5 kg"));
    assert_eq!((m.clock, m.lights), (None, None));
    wait_for(&f, "live", |u| *u == Update::Status(Status::Live));

    // currentAttemptId moves on after l1's attempt is judged.
    let mut p1 = platform("p1", "Platform 1", Some("a2-l2"), "initial");
    mock.push_changes(
        "12",
        vec![change(11, attempt("l1", 2, "squat", json!("2"), json!(205), Some("good"))), change(12, p1.clone())],
    );
    let m = wait_meet(&f, "current l2", |m| m.current_id.as_deref() == Some("l2"));
    assert_eq!(ids(&m), ["l2", "l3"]);

    // Clock starts.
    p1["clockState"] = json!("started");
    mock.push_changes("13", vec![change(13, p1.clone())]);
    let m = wait_meet(&f, "clock running", |m| m.clock.is_some());
    assert!((58..=60).contains(&m.clock.unwrap()), "clock {:?}", m.clock);

    // Live referee lights arrive.
    mock.push_changes(
        "16",
        vec![
            change(14, referee("left", "p1", Some("good"))),
            change(15, referee("head", "p1", Some("good"))),
            change(16, referee("right", "p1", Some("bad"))),
        ],
    );
    let m = wait_meet(&f, "lights", |m| m.lights.is_some());
    assert_eq!(m.lights, Some([G, G, B]));

    // The attempt records the decisions, the referee docs clear, the clock resets: lights persist.
    let mut a = attempt("l2", 2, "squat", json!(2), json!("212.5"), Some("good"));
    a["decisions"] = json!({
        "left": {"decision": "good", "cards": {"red": false, "blue": false, "yellow": false}},
        "head": {"decision": "good", "cards": {"red": false, "blue": false, "yellow": false}},
        "right": {"decision": "bad", "cards": {"red": true, "blue": false, "yellow": false}}
    });
    p1["clockState"] = json!("initial");
    mock.push_changes(
        "21",
        vec![
            change(17, a),
            change(18, referee("left", "p1", None)),
            change(19, referee("head", "p1", None)),
            change(20, referee("right", "p1", None)),
            change(21, p1.clone()),
        ],
    );
    let m = wait_meet(&f, "decided", |m| m.clock.is_none() && m.lifters[0].attempts.squat[1].result.is_some());
    assert_eq!(m.lights, Some([G, G, B]), "lights from attempt.decisions after referee docs cleared");

    // A deleted lifter disappears.
    mock.push_changes(
        "22",
        vec![json!({"seq": "22", "id": "l3", "deleted": true, "changes": [{"rev": "3-x"}],
                    "doc": {"_id": "l3", "_rev": "3-x", "_deleted": true}})],
    );
    let m = wait_meet(&f, "l3 deleted", |m| !m.lifters.iter().any(|l| l.id == "l3"));
    assert_eq!(ids(&m), ["l2"]);

    // Malformed and unknown change rows are ignored; a valid one in the same batch still applies.
    let mut l2 = lifter("l2", "Daniel O.", "p1", "A", 3);
    l2["unknownField"] = json!({"deep": [1, 2]});
    mock.push_changes(
        "30",
        vec![
            json!({"seq": "23", "id": "q1", "doc": "garbage"}),
            json!({"seq": "24", "id": "zz"}),
            json!({"seq": "25", "doc": {"_id": "q-unknown", "x": 1}}),
            json!({"seq": "26", "doc": [1, 2, 3]}),
            json!({"seq": "27", "doc": {"_id": 42}}),
            change(28, json!({"_id": "a6-l2", "lifterId": "l2", "liftName": "bench", "attemptNumber": "x", "weight": true})),
            change(30, l2),
        ],
    );
    let m = wait_meet(&f, "rename", |m| m.lifters.first().is_some_and(|l| l.name == "Daniel O."));
    assert_eq!(m.current_id.as_deref(), Some("l2"));

    // Connection drops mid-longpoll; the follower resumes from the last seq.
    mock.push(Step::Drop);
    p1["currentAttemptId"] = Value::Null;
    mock.push_changes("31", vec![change(31, p1.clone())]);
    let m = wait_meet(&f, "after drop", |m| m.current_id.is_none());
    assert!(m.lifters.is_empty() || m.current().is_none());
    let since = mock.since_values();
    assert_eq!(&since[..7], ["10", "12", "13", "16", "21", "22", "30"], "first poll at update_seq, then each last_seq");
    assert_eq!(since[7], "30", "resumed from the same since after the drop: {since:?}");
    assert!(since[8..].iter().all(|s| s == "31"), "then the new last_seq: {since:?}");
    assert_eq!(mock.count("/_all_docs"), 1, "short outage: no full reload");

    // Data age is tracked.
    assert!(f.data_age().is_some_and(|d| d < Duration::from_secs(5)));

    // Drop stops promptly.
    let t = Instant::now();
    drop(f);
    assert!(t.elapsed() < Duration::from_secs(2), "drop took {:?}", t.elapsed());

    let reqs = mock.requests();
    assert!(reqs.iter().all(|r| r.method == "GET"), "non-GET request: {reqs:?}");
    let auth = basic(MEET, PASSWORD);
    assert!(reqs.iter().all(|r| r.auth.as_deref() == Some(auth.as_str())), "basic auth on every request");
}

fn assert_stops_once(code: u16, expected: Status) {
    let mock = Mock::start(json!(1), meet_docs());
    mock.fail_with(code);
    let f = connect(config(&mock));
    wait_for(&f, "fatal status", |u| *u == Update::Status(expected.clone()));
    std::thread::sleep(Duration::from_millis(800));
    let later: Vec<Update> = f.drain();
    assert!(later.is_empty(), "nothing after the fatal status: {later:?}");
    let reqs = mock.requests();
    assert_eq!(reqs.len(), 1, "exactly one request, no retries: {reqs:?}");
    assert!(reqs.iter().all(|r| r.method == "GET"));
}

#[test]
fn unauthorized_stops_with_auth_failed() {
    assert_stops_once(401, Status::AuthFailed);
}

#[test]
fn forbidden_stops_with_auth_failed() {
    assert_stops_once(403, Status::AuthFailed);
}

#[test]
fn not_found_stops_with_meet_not_found() {
    assert_stops_once(404, Status::MeetNotFound);
}

#[test]
fn server_error_retries_with_backoff() {
    let mock = Mock::start(json!(1), meet_docs());
    mock.fail_with(500);
    let f = connect(config(&mock));
    wait_for(&f, "reconnecting", |u| matches!(u, Update::Status(Status::Reconnecting { .. })));
    std::thread::sleep(Duration::from_millis(1000));
    let n = mock.requests().len();
    // 50 ms doubling to a 200 ms cap with jitter: roughly 5..=25 tries in a second, never a storm.
    assert!((2..=30).contains(&n), "{n} requests");
    drop(f);
    assert!(mock.requests().iter().all(|r| r.method == "GET"));
}

#[test]
fn long_outage_triggers_full_reload() {
    let mock = Mock::start(json!(1), meet_docs());
    let mut c = config(&mock);
    c.full_reload_after = Duration::ZERO;
    let f = connect(c);
    wait_for(&f, "live", |u| *u == Update::Status(Status::Live));
    mock.push(Step::Drop);
    let deadline = Instant::now() + Duration::from_secs(10);
    while mock.count("/_all_docs") < 2 && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(mock.count("/_all_docs"), 2);
    wait_for(&f, "platforms again", |u| matches!(u, Update::Platforms(_)));
    drop(f);
    assert!(mock.requests().iter().all(|r| r.method == "GET"));
}

#[test]
fn set_platform_switches_view() {
    let mock = Mock::start(json!(1), meet_docs());
    let f = connect(config(&mock));
    wait_meet(&f, "p1", |m| m.current_id.as_deref() == Some("l1"));
    f.set_platform("p2");
    let m = wait_meet(&f, "p2", |m| m.current_id.is_none());
    assert_eq!(ids(&m), ["l4"]);
}

#[test]
fn password_never_in_debug_or_errors() {
    let mock = Mock::start(json!(1), meet_docs());
    let cfg = config(&mock);
    let dbg = format!("{cfg:?} {:?}", cfg.access);
    assert!(!dbg.contains(PASSWORD), "{dbg}");
    assert!(dbg.contains("redacted"));

    mock.fail_with(401);
    let e = fetch_all_docs(&cfg).unwrap_err();
    assert_eq!(e, HttpError::Auth(401));
    assert!(!format!("{e} {e:?}").contains(PASSWORD));

    // A transport error against a closed port.
    let port = {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        l.local_addr().unwrap().port()
    };
    let mut closed = cfg.clone();
    closed.base_url = format!("http://127.0.0.1:{port}");
    let e = fetch_all_docs(&closed).unwrap_err();
    assert!(matches!(e, HttpError::Transport(_)), "{e:?}");
    let text = format!("{e} {e:?}");
    assert!(!text.contains(PASSWORD), "{text}");
    assert!(!text.contains(&format!("{port}")) || !text.contains(PASSWORD));

    let f = connect(closed);
    assert!(!format!("{f:?}").contains(PASSWORD));
    wait_for(&f, "reconnecting", |u| matches!(u, Update::Status(Status::Reconnecting { .. })));
    drop(f);
    assert!(mock.requests().iter().all(|r| r.method == "GET"));
}

#[test]
fn fetch_all_docs_returns_raw_docs() {
    let mock = Mock::start(json!(1), meet_docs());
    let docs = fetch_all_docs(&config(&mock)).unwrap();
    assert_eq!(docs.len(), meet_docs().len());
    assert!(mock.requests().iter().all(|r| r.method == "GET"));
}
