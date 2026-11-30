//! The cache file and the job around it: reuse, expiry, decisions, atomic writes, versions,
//! cancel and giving up on a dead server.

mod common;
mod fake;

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use common::{config, finish, person, run, today};
use fake::{Archive, Fake, Reply, hit, page, record};
use sd_attempt::{Cache, Config, Date, Decision, Equipment, Match, Sex, Units, cache, load, lookup, set_decision};

fn temp(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("sd-attempt-test-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir.join("lookup.json")
}

fn archive() -> Archive {
    Archive::default()
        .search("Tess Harlow", vec![page(vec![hit("Tess Harlow", "tess-harlow", "female", "63", "Raw", 450.0)])])
        .search("Quinn Abbott", vec![page(vec![hit("Quinn Abbott", "quinn-abbott", "male", "83", "Raw", 700.0)])])
        .record(record("Tess Harlow", "tess-harlow", "female", "63", "AMP", "2026-09-01", [160.0, 90.0, 200.0, 450.0]))
        .record(record("Quinn Abbott", "quinn-abbott", "male", "83", "AMP", "2026-09-01", [250.0, 170.0, 280.0, 700.0]))
}

fn people() -> Vec<sd_attempt::Person> {
    vec![person("t", "Tess Harlow", Sex::Female, "63"), person("q", "Quinn Abbott", Sex::Male, "83")]
}

fn with_cache(url: &str, path: &Path, days_later: i32) -> Config {
    Config { cache_path: Some(path.to_path_buf()), today: Some(Date(today().0 + days_later)), ..config(url) }
}

#[test]
fn second_run_reuses_fresh_facts_and_refetches_old_ones() {
    let a = archive();
    let fake = Fake::start(move |req, _| a.answer(req));
    let path = temp("reuse");
    let first = run(with_cache(&fake.url, &path, 0), people());
    assert_eq!(first.summary.calls, 4);
    assert!(first.results.iter().all(|r| !r.from_cache));

    let again = run(with_cache(&fake.url, &path, 13), people());
    assert_eq!(again.summary.calls, 0, "13 days old: everything reused");
    assert!(again.results.iter().all(|r| r.from_cache));
    assert_eq!(again.of("t").outcome, first.of("t").outcome);
    assert_eq!(again.summary.confident, 2);

    let stale = run(with_cache(&fake.url, &path, 14), people());
    assert_eq!(stale.summary.calls, 4, "14 days old: searched and fetched again");
    let loaded = load(&path);
    assert_eq!(loaded.cache.lifters["tess-harlow"].fetched, Date(today().0 + 14));
    assert_eq!(loaded.cache.version, sd_attempt::CACHE_VERSION);
}

#[test]
fn decisions_survive_and_steer_later_runs() {
    let a = archive();
    let fake = Fake::start(move |req, _| a.answer(req));
    let path = temp("decisions");
    run(with_cache(&fake.url, &path, 0), people());
    set_decision(&path, "t", Decision::Confirmed("tess-harlow".into())).unwrap();
    set_decision(&path, "q", Decision::Rejected).unwrap();
    let before = fake.requests();

    // 20 days later: the confirmed lifter's facts are refreshed (one get_lifter), nothing else.
    let later = run(with_cache(&fake.url, &path, 20), people());
    let tools: Vec<String> = fake.log()[before..].iter().map(|l| l.tool()).collect();
    assert_eq!(tools, ["get_lifter"]);
    assert_eq!(later.of("t").decision, Decision::Confirmed("tess-harlow".into()));
    assert_eq!(later.of("q").decision, Decision::Rejected);
    assert!(matches!(later.of("t").outcome, Ok(Match::Confident(_))));

    let cache = load(&path).cache;
    assert_eq!(cache.decision("t"), Decision::Confirmed("tess-harlow".into()));
    assert_eq!(cache.decision("q"), Decision::Rejected);
    let profile = cache.confirmed_profile("t", Some(Equipment::Raw), Units::Kg).unwrap();
    assert_eq!(profile.best.total, Some(450.0));
    assert_eq!(cache.confirmed_profile("q", Some(Equipment::Raw), Units::Kg), None, "rejected: no profile");
}

#[test]
fn a_decision_made_while_the_job_runs_is_kept() {
    let a = archive();
    let fake = Fake::start(move |req, _| Reply::Slow(Duration::from_millis(300), Box::new(a.answer(req))));
    let path = temp("during");
    let job = lookup(with_cache(&fake.url, &path, 0), people());
    std::thread::sleep(Duration::from_millis(100));
    set_decision(&path, "t", Decision::Confirmed("tess-harlow".into())).unwrap();
    let done = finish(&job);
    assert_eq!(done.summary.cache_message, None);
    let cache = load(&path).cache;
    assert_eq!(cache.decision("t"), Decision::Confirmed("tess-harlow".into()));
    assert!(cache.lifters.contains_key("quinn-abbott"), "the job's facts are saved too");
}

#[test]
fn writes_are_atomic() {
    let path = temp("atomic");
    let mut c = Cache::default();
    c.decide("x", Decision::Rejected);
    c.save(&path).unwrap();
    assert!(!cache::tmp_path(&path).exists(), "no temp file left behind");
    let good = fs::read(&path).unwrap();

    // Make the temp file impossible to create: the save fails and the old file is untouched.
    fs::create_dir_all(cache::tmp_path(&path)).unwrap();
    let mut changed = c.clone();
    changed.decide("x", Decision::Confirmed("someone".into()));
    assert!(changed.save(&path).is_err());
    assert_eq!(fs::read(&path).unwrap(), good);
    assert_eq!(load(&path).cache.decision("x"), Decision::Rejected);
}

#[test]
fn a_newer_cache_is_ignored_and_left_alone() {
    let a = archive();
    let fake = Fake::start(move |req, _| a.answer(req));
    let path = temp("newer");
    let newer = r#"{"version": 99, "lifters": {}, "people": {"t": {"something": "new"}}}"#;
    fs::write(&path, newer).unwrap();
    let loaded = load(&path);
    assert!(!loaded.writable);
    assert!(loaded.message.as_deref().unwrap_or("").contains("newer Stream Desk"));

    let r = run(with_cache(&fake.url, &path, 0), people());
    assert_eq!(r.summary.confident, 2, "the lookup still works");
    assert!(r.summary.cache_message.as_deref().unwrap_or("").contains("newer Stream Desk"));
    assert_eq!(fs::read_to_string(&path).unwrap(), newer);
    assert!(set_decision(&path, "t", Decision::Rejected).is_err());
    assert_eq!(fs::read_to_string(&path).unwrap(), newer);
}

#[test]
fn an_unreadable_cache_is_replaced() {
    let a = archive();
    let fake = Fake::start(move |req, _| a.answer(req));
    let path = temp("corrupt");
    fs::write(&path, "{\"version\": 1, \"lifters\": ").unwrap();
    let r = run(with_cache(&fake.url, &path, 0), people());
    assert!(r.summary.cache_message.as_deref().unwrap_or("").contains("unreadable"));
    let loaded = load(&path);
    assert_eq!(loaded.message, None);
    assert_eq!(loaded.cache.lifters.len(), 2);
}

#[test]
fn cancel_stops_the_job_quickly_and_keeps_what_finished() {
    let a = archive();
    let fake = Fake::start(move |req, i| {
        let wait = if i < 2 { 50 } else { 5000 };
        Reply::Slow(Duration::from_millis(wait), Box::new(a.answer(req)))
    });
    let path = temp("cancel");
    let mut many = people();
    for i in 0..6 {
        many.push(person(&format!("x{i}"), "Tess Harlow", Sex::Female, "63"));
    }
    let job = lookup(Config { max_in_flight: 1, ..with_cache(&fake.url, &path, 0) }, many);
    std::thread::sleep(Duration::from_millis(400));
    let t = Instant::now();
    job.cancel();
    let done = finish(&job);
    assert!(t.elapsed() < Duration::from_secs(1), "{:?}", t.elapsed());
    assert!(done.summary.cancelled);
    assert_eq!(done.results.len(), 1, "the first person finished before the cancel");
    assert_eq!(done.summary.total, 8);
    assert!(load(&path).cache.people.contains_key("t"), "finished work was saved");
}

#[test]
fn the_job_gives_up_when_attempt_does_not_answer() {
    let fake = Fake::start(|_, _| Reply::Status(503, "down".into()));
    let mut many = Vec::new();
    for i in 0..8 {
        many.push(person(&format!("p{i}"), "Tess Harlow", Sex::Female, "63"));
    }
    let r = run(Config { retries: 0, give_up_after: 3, ..config(&fake.url) }, many);
    let stopped = r.summary.stopped.clone().unwrap_or_default();
    assert!(stopped.contains("Attempt answered with an error: HTTP 503"), "{stopped}");
    assert!((3..=4).contains(&r.summary.failed), "{}", r.summary.failed);
    assert!(fake.requests() <= 4);
    assert!(r.results.iter().all(|p| p.outcome.is_err()));
}
