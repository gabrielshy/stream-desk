//! The MCP client against a local fake server: framing, retries, errors, limits, cancel.

mod fake;

use std::time::{Duration, Instant};

use fake::{Fake, Reply, envelope, fixture, ok};
use sd_attempt::{Client, Config, Error, Sex, Tool};
use serde_json::{Value, json};

fn rt() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap()
}

fn quick(url: &str) -> Config {
    Config {
        base_url: url.to_owned(),
        user_agent: "stream-desk-test/0.1".into(),
        call_timeout: Duration::from_secs(3),
        calls_per_second: 1000.0,
        max_in_flight: 8,
        backoff: Duration::from_millis(10),
        ..Config::default()
    }
}

fn dots_answer(req: &Value) -> Value {
    ok(req, json!({"dots": 477.19, "sex": "male", "bodyweight_kg": 93, "total_kg": 750, "attribution": "Attempt (attemptpl.com)"}))
}

#[test]
fn plain_json_and_sse_answers() {
    let fake = Fake::start(|req, i| if i == 0 { Reply::Json(dots_answer(req)) } else { Reply::Sse(dots_answer(req)) });
    let client = Client::new(&quick(&fake.url)).unwrap();
    let rt = rt();
    assert_eq!(rt.block_on(client.dots(Sex::Male, 93.0, 750.0)), Ok(477.19));
    assert_eq!(rt.block_on(client.dots(Sex::Male, 93.0, 750.0)), Ok(477.19));
    let log = fake.log();
    assert_eq!(log.len(), 2);
    for r in &log {
        assert_eq!(r.method, "POST");
        assert_eq!(r.path, "/api/mcp");
        assert_eq!(r.user_agent, "stream-desk-test/0.1");
        assert_eq!(r.body["method"], "tools/call");
        assert_eq!(r.tool(), "dots");
    }
    assert_eq!(client.attribution().as_deref(), Some("Attempt (attemptpl.com)"));
}

#[test]
fn recorded_answers_read_into_types() {
    let fake = Fake::start(|req, _| {
        let name = req["params"]["name"].as_str().unwrap_or("");
        let file = match name {
            "get_lifter" => "get_lifter_oren_valdik.json",
            "lifter_meets" => "lifter_meets.json",
            "records_in_reach" => "records_in_reach.json",
            _ => "search_pair.json",
        };
        Reply::Json(envelope(req, fixture(file)))
    });
    let client = Client::new(&quick(&fake.url)).unwrap();
    let rt = rt();
    let r = rt.block_on(client.get_lifter("oren-valdik")).unwrap();
    assert_eq!(r.slug, "oren-valdik");
    assert_eq!(r.bests[0].equipment, "Single-ply");
    assert_eq!(r.bests[0].total_kg, Some(1064.5));
    assert!(r.attribution.as_deref().unwrap_or("").contains("OpenPowerlifting"));
    let page = rt.block_on(client.search_lifters("Dana Whitfield", None)).unwrap();
    assert_eq!(page.items.len(), 2);
    assert_eq!(page.next_cursor, None);
    let meets = rt.block_on(client.lifter_meets("oren-valdik", None)).unwrap();
    assert_eq!(meets["items"].as_array().map(Vec::len), Some(5));
    // A bench-only meet on record has no squat or deadlift.
    assert_eq!(meets["items"][1]["squat_kg"], Value::Null);
    let rir = rt.block_on(client.records_in_reach("oren-valdik")).unwrap();
    assert!(rir["in_reach"].as_array().is_some_and(|a| !a.is_empty()));
}

#[test]
fn search_pages_follow_the_cursor() {
    let fake = Fake::start(|req, _| {
        let cursor = req.pointer("/params/arguments/cursor").and_then(Value::as_str);
        let file = if cursor.is_some() { "search_page2.json" } else { "search_page1.json" };
        Reply::Json(envelope(req, fixture(file)))
    });
    let client = Client::new(&quick(&fake.url)).unwrap();
    let rt = rt();
    let p1 = rt.block_on(client.search_lifters("Carrow", None)).unwrap();
    assert_eq!((p1.items.len(), p1.matched), (25, Some(973)));
    let p2 = rt.block_on(client.search_lifters("Carrow", p1.next_cursor.as_deref())).unwrap();
    assert_eq!(p2.items.len(), 25);
    assert!(p2.next_cursor.is_some());
    assert_eq!(fake.log()[1].arg("cursor"), p1.next_cursor);
}

#[test]
fn slow_answer_within_the_timeout_is_fine_and_a_slower_one_times_out() {
    let fake = Fake::start(|req, i| {
        let wait = if i == 0 { 300 } else { 2000 };
        Reply::Slow(Duration::from_millis(wait), Box::new(Reply::Json(dots_answer(req))))
    });
    let config = Config { call_timeout: Duration::from_millis(1000), retries: 1, ..quick(&fake.url) };
    let client = Client::new(&config).unwrap();
    let rt = rt();
    assert_eq!(rt.block_on(client.dots(Sex::Male, 93.0, 750.0)), Ok(477.19));
    let t = Instant::now();
    let err = rt.block_on(client.dots(Sex::Male, 93.0, 750.0)).unwrap_err();
    assert!(matches!(err, Error::NoAnswer(_)), "{err:?}");
    assert!(err.to_string().starts_with("Attempt did not answer"), "{err}");
    // One try plus one retry, each cut at 1 s.
    assert_eq!(fake.requests(), 3);
    assert!(t.elapsed() >= Duration::from_millis(2000) && t.elapsed() < Duration::from_millis(3500), "{:?}", t.elapsed());
}

#[test]
fn server_errors_are_retried_then_succeed() {
    let fake = Fake::start(|req, i| if i < 2 { Reply::Status(500, "boom".into()) } else { Reply::Json(dots_answer(req)) });
    let client = Client::new(&quick(&fake.url)).unwrap();
    assert_eq!(rt().block_on(client.dots(Sex::Male, 93.0, 750.0)), Ok(477.19));
    assert_eq!(fake.requests(), 3);
    assert_eq!(client.requests(), 3);
}

#[test]
fn persistent_server_error_gives_a_readable_error() {
    let fake = Fake::start(|_, _| Reply::Status(503, "down".into()));
    let client = Client::new(&quick(&fake.url)).unwrap();
    let err = rt().block_on(client.get_lifter("x")).unwrap_err();
    assert_eq!(err, Error::Status(503));
    assert_eq!(err.to_string(), "Attempt answered with an error: HTTP 503");
    assert_eq!(fake.requests(), 3, "first try and two retries");
}

#[test]
fn client_errors_and_rpc_errors_are_not_retried() {
    let fake = Fake::start(|req, i| match i {
        0 => Reply::Status(404, "nope".into()),
        1 => Reply::Json(json!({"jsonrpc":"2.0","id":fake::id(req),"error":{"code":-32602,"message":"Invalid params"}})),
        _ => Reply::Json(fake::not_found(req)),
    });
    let client = Client::new(&quick(&fake.url)).unwrap();
    let rt = rt();
    assert_eq!(rt.block_on(client.get_lifter("x")), Err(Error::Status(404)));
    let rpc = rt.block_on(client.get_lifter("x")).unwrap_err();
    assert_eq!(rpc.to_string(), "Attempt answered with an error: Invalid params (code -32602)");
    let tool = rt.block_on(client.get_lifter("x")).unwrap_err();
    assert_eq!(tool.to_string(), "Attempt answered with an error: No lifter has that slug. search_lifters finds one by name.");
    assert_eq!(fake.requests(), 3, "one request each, no retries");
}

#[test]
fn truncated_body_is_retried() {
    let fake = Fake::start(|req, i| if i == 0 { Reply::Truncated(dots_answer(req)) } else { Reply::Json(dots_answer(req)) });
    let client = Client::new(&quick(&fake.url)).unwrap();
    assert_eq!(rt().block_on(client.dots(Sex::Male, 93.0, 750.0)), Ok(477.19));
    assert_eq!(fake.requests(), 2);

    let always = Fake::start(|req, _| Reply::Truncated(dots_answer(req)));
    let client = Client::new(&Config { retries: 1, ..quick(&always.url) }).unwrap();
    let err = rt().block_on(client.dots(Sex::Male, 93.0, 750.0)).unwrap_err();
    assert_eq!(err, Error::NoAnswer("the answer was cut off".into()));
    assert_eq!(always.requests(), 2);
}

#[test]
fn unknown_and_write_like_tools_are_never_sent() {
    let fake = Fake::start(|req, _| Reply::Json(dots_answer(req)));
    let client = Client::new(&quick(&fake.url)).unwrap();
    let rt = rt();
    for name in ["update_lifter", "delete_meet", "set_result", "rankings", "plan_attempts", "tools/call", "Dots", ""] {
        let err = rt.block_on(client.call_named(name, json!({}))).unwrap_err();
        assert_eq!(err, Error::NotAllowed(name.to_owned()));
        assert!(err.to_string().contains("nothing was sent"));
    }
    assert_eq!(fake.requests(), 0);
    assert_eq!(client.requests(), 0);
    // The allowed names go out as `tools/call` with exactly that name.
    for t in Tool::ALL {
        rt.block_on(client.call_named(t.name(), json!({}))).unwrap();
    }
    let log = fake.log();
    assert_eq!(log.iter().map(|l| l.tool()).collect::<Vec<_>>(), Tool::ALL.map(|t| t.name().to_owned()).to_vec());
    assert!(log.iter().all(|l| l.body["method"] == "tools/call"));
}

#[test]
fn default_rate_limit_is_two_starts_a_second_and_two_open() {
    let fake = Fake::start(|req, _| Reply::Slow(Duration::from_millis(50), Box::new(Reply::Json(dots_answer(req)))));
    let config = Config { base_url: fake.url.clone(), ..Config::default() };
    assert_eq!((config.calls_per_second, config.max_in_flight), (2.0, 2));
    let client = Client::new(&config).unwrap();
    let start = Instant::now();
    rt().block_on(async {
        let c = || client.dots(Sex::Female, 60.0, 400.0);
        let (a, b, d, e, f, g, h) = tokio::join!(c(), c(), c(), c(), c(), c(), c());
        for r in [a, b, d, e, f, g, h] {
            r.unwrap();
        }
    });
    let elapsed = start.elapsed();
    let at: Vec<Instant> = fake.log().iter().map(|l| l.at).collect();
    let gaps: Vec<u128> = at.windows(2).map(|w| w[1].duration_since(w[0]).as_millis()).collect();
    println!("7 calls in {elapsed:?}, gaps between starts (ms): {gaps:?}");
    assert!(gaps.iter().all(|g| *g >= 450), "{gaps:?}");
    assert!(elapsed >= Duration::from_millis(2950), "{elapsed:?}");
    assert!(fake.max_open() <= 2);
}

#[test]
fn in_flight_cap_holds_with_slow_answers() {
    let fake = Fake::start(|req, _| Reply::Slow(Duration::from_millis(400), Box::new(Reply::Json(dots_answer(req)))));
    let config = Config { max_in_flight: 2, ..quick(&fake.url) };
    let client = Client::new(&config).unwrap();
    let start = Instant::now();
    rt().block_on(async {
        let (a, b, c, d, e, f) = tokio::join!(
            client.dots(Sex::Male, 90.0, 700.0),
            client.dots(Sex::Male, 90.0, 700.0),
            client.dots(Sex::Male, 90.0, 700.0),
            client.dots(Sex::Male, 90.0, 700.0),
            client.dots(Sex::Male, 90.0, 700.0),
            client.dots(Sex::Male, 90.0, 700.0)
        );
        for r in [a, b, c, d, e, f] {
            r.unwrap();
        }
    });
    println!("6 slow calls, 2 open at most: {:?}, max open {}", start.elapsed(), fake.max_open());
    assert_eq!(fake.max_open(), 2);
    assert!(start.elapsed() >= Duration::from_millis(1200));
}

#[test]
fn cancel_ends_a_call_at_once() {
    let fake = Fake::start(|req, _| Reply::Slow(Duration::from_secs(5), Box::new(Reply::Json(dots_answer(req)))));
    let (tx, rx) = tokio::sync::watch::channel(false);
    let client = Client::with_cancel(&quick(&fake.url), rx).unwrap();
    let start = Instant::now();
    let r = rt().block_on(async {
        let cancel = async {
            tokio::time::sleep(Duration::from_millis(200)).await;
            tx.send_replace(true);
        };
        let (r, ()) = tokio::join!(client.dots(Sex::Male, 90.0, 700.0), cancel);
        r
    });
    assert_eq!(r, Err(Error::Cancelled));
    assert!(start.elapsed() < Duration::from_secs(1), "{:?}", start.elapsed());
    // Once cancelled, nothing more is sent.
    let before = fake.requests();
    assert_eq!(rt().block_on(client.dots(Sex::Male, 90.0, 700.0)), Err(Error::Cancelled));
    assert_eq!(fake.requests(), before);
}

#[test]
fn unreachable_server_does_not_answer() {
    // Bind and drop a listener so the port is very likely closed.
    let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let client = Client::new(&Config { retries: 1, ..quick(&format!("http://127.0.0.1:{port}/api/mcp")) }).unwrap();
    let err = rt().block_on(client.get_lifter("x")).unwrap_err();
    assert!(err.to_string().starts_with("Attempt did not answer ("), "{err}");
    assert_eq!(client.requests(), 2);
}
