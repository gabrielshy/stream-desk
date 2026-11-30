//! Public mode (the `<meetId>_readonly` copy, no Authorization header) and the public meet list,
//! against the mock on 127.0.0.1, which rejects any Authorization header the way LiftingCast does.

mod mock;

use std::time::{Duration, Instant};

use serde_json::{Value, json};

use mock::*;
use sd_liftingcast::{Access, Config, Follower, PublicMeet, Status, Update, connect, fetch_all_docs, public_meets};

fn real_docs() -> Vec<Value> {
    let text = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/real-fixture-2026-11-21.json"))
        .unwrap();
    serde_json::from_str::<Value>(&text).unwrap()["docs"].as_array().unwrap().clone()
}

fn public_config(mock: &Mock) -> Config {
    let mut c = Config::public(MEET);
    c.base_url = mock.url.clone();
    c.heartbeat = Duration::from_millis(300);
    c.backoff_min = Duration::from_millis(50);
    c.backoff_max = Duration::from_millis(200);
    c
}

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

#[test]
fn public_is_the_default_and_names_the_readonly_database() {
    assert!(matches!(Access::default(), Access::Public));
    let c = Config::public("mabc");
    assert_eq!((c.database(), c.base_url.as_str()), ("mabc_readonly".to_owned(), "https://couchdb.liftingcast.com"));
    assert!(Config::new("mabc", "").is_public(), "an empty password means public");
    let p = Config::new("mabc", "pw");
    assert_eq!((p.is_public(), p.database()), (false, "mabc".to_owned()));
}

#[test]
fn public_mode_follows_the_readonly_copy_without_any_authorization_header() {
    let mock = Mock::start_public(json!("4506-g1AAAA"), real_docs());
    let f = connect(public_config(&mock));
    let info = wait_for(&f, "info", |u| matches!(u, Update::Info(_)));
    let Update::Info(info) = info else { unreachable!() };
    assert_eq!((info.units.as_str(), info.federation.as_str(), info.platforms.len()), ("KG", "USAPL", 2));
    let m = wait_for(&f, "meet", |u| matches!(u, Update::Meet(_)));
    let Update::Meet(m) = m else { unreachable!() };
    assert_eq!(m.current().map(|l| l.name.as_str()), Some("Gray Ellis"));
    assert_eq!(m.division, "Men's Raw Collegiate 67.5 kg");
    wait_for(&f, "flags", |u| matches!(u, Update::Flags(_)));
    wait_for(&f, "live", |u| *u == Update::Status(Status::Live));

    // A change arrives through the feed.
    let mut p = real_docs().into_iter().find(|d| d["_id"] == "pb36fa0im0tr").unwrap();
    p["currentAttemptId"] = json!("a2s-l7csq5v8gnac");
    mock.push_changes("4507-g1AAAB", vec![change(4507, p)]);
    wait_for(&f, "next lifter", |u| matches!(u, Update::Meet(m) if m.current_id.as_deref() == Some("l7csq5v8gnac")));
    drop(f);

    let reqs = mock.requests();
    assert!(reqs.len() >= 3, "{reqs:?}");
    assert!(reqs.iter().all(|r| r.method == "GET"), "non-GET request: {reqs:?}");
    assert!(reqs.iter().all(|r| r.auth.is_none()), "an Authorization header was sent: {reqs:?}");
    let db = format!("/{MEET}_readonly");
    assert!(reqs.iter().all(|r| r.path == db || r.path.starts_with(&format!("{db}/"))), "{reqs:?}");
    assert_eq!(mock.since_values()[0], "4506-g1AAAA", "string update_seq passed through");
    assert_eq!(mock.since_values()[1], "4507-g1AAAB");

    let docs = fetch_all_docs(&public_config(&mock)).unwrap();
    assert_eq!(docs.len(), real_docs().len());
}

#[test]
fn public_mode_401_is_not_public_without_retries() {
    for code in [401, 403] {
        let mock = Mock::start_public(json!(1), real_docs());
        mock.fail_with(code);
        let f = connect(public_config(&mock));
        wait_for(&f, "not public", |u| *u == Update::Status(Status::NotPublic));
        std::thread::sleep(Duration::from_millis(800));
        assert!(f.drain().is_empty(), "nothing after the fatal status");
        let reqs = mock.requests();
        assert_eq!(reqs.len(), 1, "exactly one request, no retries: {reqs:?}");
        assert!(reqs[0].auth.is_none());
    }
}

#[test]
fn public_mode_404_is_meet_not_found_without_retries() {
    let mock = Mock::start_public(json!(1), real_docs());
    let mut c = public_config(&mock);
    c.meet_id = "mnosuchmeet".into();
    let f = connect(c);
    wait_for(&f, "not found", |u| *u == Update::Status(Status::MeetNotFound));
    std::thread::sleep(Duration::from_millis(800));
    assert!(f.drain().is_empty());
    assert_eq!(mock.requests().len(), 1);
}

/// The mock refuses any Authorization header in public mode, as LiftingCast's copy does: password
/// mode against the read-only host fails with AuthFailed (not NotPublic), after one request.
#[test]
fn password_mode_against_a_public_only_host_is_auth_failed() {
    let mock = Mock::start_public(json!(1), real_docs());
    let mut c = Config::with_password(MEET, PASSWORD);
    c.base_url = mock.url.clone();
    let f = connect(c);
    wait_for(&f, "auth failed", |u| *u == Update::Status(Status::AuthFailed));
    let reqs = mock.requests();
    assert_eq!(reqs.len(), 1);
    assert_eq!(reqs[0].auth.as_deref(), Some(basic(MEET, PASSWORD).as_str()));
    assert_eq!(reqs[0].path, format!("/{MEET}"), "password mode reads the main database");
}

#[test]
fn public_meet_list() {
    let mock = Mock::start_public(json!(1), vec![]);
    mock.set_meets(json!({"docs": [
        {"_id": "mkkqgh1kxe8m", "name": "State Championships - Day 1", "date": "11/21/2026", "dateFormat": "MM/DD/YYYY",
         "createDate": "2026-11-19T15:13:39-06:00", "showOnHomePage": true},
        {"_id": "m2", "name": "Euro Open", "date": "22/11/2026", "dateFormat": "DD/MM/YYYY"},
        {"_id": "m3", "name": "ISO", "date": "2026-11-23", "dateFormat": "YYYY-MM-DD"},
        {"_id": 5, "name": "bad id"},
        "garbage"
    ]}));
    let list = public_meets(&mock.url).unwrap();
    assert_eq!(list.len(), 3);
    assert_eq!(
        list[0],
        PublicMeet {
            id: "mkkqgh1kxe8m".into(),
            name: "State Championships - Day 1".into(),
            date: "11/21/2026".into(),
            date_format: "MM/DD/YYYY".into()
        }
    );
    let day = sd_liftingcast::meets::days_from_civil(2026, 11, 21);
    assert_eq!(list.iter().map(PublicMeet::days).collect::<Vec<_>>(), [Some(day), Some(day + 1), Some(day + 2)]);
    assert_eq!(sd_liftingcast::meets::civil_from_days(day), (2026, 11, 21));
    let reqs = mock.requests();
    assert_eq!((reqs.len(), reqs[0].method.as_str(), reqs[0].path.as_str()), (1, "GET", "/api/meets"));
    assert!(reqs[0].auth.is_none());
}
