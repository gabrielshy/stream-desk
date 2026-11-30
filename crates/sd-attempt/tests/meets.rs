//! "Fetch meet histories" against the local fake server: every page, the stated call count, and
//! cancel. Invented people only.

mod fake;

use std::time::Duration;

use fake::{Fake, Reply, ok};
use sd_attempt::meets::{MAX_PAGES, Update, fetch, max_calls, save, saved};
use sd_attempt::{Cache, Config, Date};
use serde_json::{Value, json};

fn config(url: &str) -> Config {
    Config { base_url: url.to_owned(), user_agent: "stream-desk-test/0.1".into(), call_timeout: Duration::from_secs(3), calls_per_second: 1000.0, backoff: Duration::from_millis(10), ..Config::default() }
}

/// Two pages for every slug: cursor "p1" leads to the second.
fn pages(req: &Value) -> Reply {
    let args = &req["params"]["arguments"];
    let second = args["cursor"].as_str() == Some("p1");
    let rows = if second { json!([{"date": "2023-05-01", "age": 24}]) } else { json!([{"date": "2020-05-01", "age": 20.5}]) };
    Reply::Json(ok(req, json!({"items": rows, "next_cursor": if second { Value::Null } else { json!("p1") }})))
}

fn drain(f: &sd_attempt::meets::Fetch) -> Vec<Update> {
    let mut out = Vec::new();
    while let Some(u) = f.recv_timeout(Duration::from_secs(20)) {
        let end = matches!(u, Update::Finished { .. });
        out.push(u);
        if end {
            break;
        }
    }
    out
}

#[test]
fn every_page_is_read_and_the_calls_are_counted() {
    let fake = Fake::start(|req, _| pages(req));
    let f = fetch(config(&fake.url), vec!["wren-halvorsen".into(), "odile-fenwick".into()]);
    let ups = drain(&f);
    let rows: Vec<(String, usize)> = ups.iter().filter_map(|u| match u {
        Update::Lifter { slug, rows: Ok(r) } => Some((slug.clone(), r.len())),
        _ => None,
    }).collect();
    assert_eq!(rows, [("wren-halvorsen".to_string(), 2), ("odile-fenwick".to_string(), 2)]);
    assert!(matches!(ups.last(), Some(Update::Finished { cancelled: false, failed: 0, calls: 4 })), "{:?}", ups.last());
    let log = fake.log();
    assert!(log.iter().all(|r| r.tool() == "lifter_meets"), "only lifter_meets");
    assert_eq!(log.len(), 4);
    assert_eq!(max_calls(2, &Config::default()), (2 * MAX_PAGES, 2 * MAX_PAGES * 3));
}

#[test]
fn cancel_stops_it() {
    let fake = Fake::start(|req, _| Reply::Slow(Duration::from_millis(400), Box::new(pages(req))));
    let f = fetch(config(&fake.url), (0..10).map(|i| format!("lifter-{i}")).collect());
    std::thread::sleep(Duration::from_millis(150));
    f.cancel();
    let ups = drain(&f);
    assert!(matches!(ups.last(), Some(Update::Finished { cancelled: true, .. })), "{:?}", ups.last());
    assert!(fake.requests() < 4, "stopped early: {}", fake.requests());
}

#[test]
fn histories_are_kept_additively_in_the_cache_file() {
    let mut c = Cache::default();
    c.extra.insert("something_else".into(), json!(1));
    save(&mut c, "wren-halvorsen", Date::from_ymd(2026, 11, 21).unwrap(), vec![json!({"date": "2020-05-01", "age": 20})]);
    save(&mut c, "odile-fenwick", Date::from_ymd(2026, 11, 21).unwrap(), vec![]);
    assert_eq!(saved(&c, "wren-halvorsen").map(|r| r.len()), Some(1));
    assert_eq!(c.extra["something_else"], 1);
    let dir = std::env::temp_dir().join(format!("sd-attempt-meets-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let p = dir.join("m.json");
    c.save(&p).unwrap();
    let back = sd_attempt::load(&p);
    assert!(back.writable && back.message.is_none(), "a format 1 file still");
    assert_eq!(saved(&back.cache, "wren-halvorsen"), saved(&c, "wren-halvorsen"));
    let _ = std::fs::remove_dir_all(&dir);
}
