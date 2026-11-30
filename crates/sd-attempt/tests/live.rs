//! The live-timings sender (`sd_attempt::live`) against a fake Attempt on 127.0.0.1. No request
//! leaves this machine. Lifter names here are invented.

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use sd_attempt::live::{self, DryRun, DryRunError, Key, LiveConfig, Report, State, Status, Target};
use sd_core::timings::{Call, Event, to_line};
use sd_model::{Lift, Verdict};
use serde_json::{Value, json};

// ---------------------------------------------------------------- the fake

struct Reply {
    status: u16,
    headers: Vec<(String, String)>,
    body: String,
    delay: Duration,
}

fn ok(body: Value) -> Reply {
    Reply { status: 200, headers: vec![], body: body.to_string(), delay: Duration::ZERO }
}

fn status(code: u16, body: &str) -> Reply {
    Reply { status: code, headers: vec![], body: body.into(), delay: Duration::ZERO }
}

/// A 200 that acknowledges the request's highest seq, with `unknown` refs.
fn ack(req: &Value, unknown: Value) -> Reply {
    let top = req["events"].as_array().and_then(|e| e.iter().filter_map(|e| e["seq"].as_u64()).max()).unwrap_or(0);
    let called = req["events"].as_array().map_or(0, |e| e.iter().filter(|e| e["event"] == "called").count());
    let mut v = json!({"accepted_through_seq": top, "stored": called, "unchanged": 0, "unknown_attempt_refs": unknown, "server_time": "2026-12-19T15:03:04Z"});
    if req.get("dry_run") == Some(&json!(true)) {
        v["dry_run"] = json!(true);
    }
    ok(v)
}

#[derive(Clone, Debug)]
struct Logged {
    at: Instant,
    method: String,
    path: String,
    headers: BTreeMap<String, String>,
    body: Value,
}

impl Logged {
    fn seqs(&self) -> Vec<u64> {
        self.body["events"].as_array().map(|e| e.iter().filter_map(|e| e["seq"].as_u64()).collect()).unwrap_or_default()
    }
}

type Handler = dyn Fn(&Value, usize) -> Reply + Send + Sync;

struct Fake {
    url: String,
    log: Arc<Mutex<Vec<Logged>>>,
}

impl Fake {
    fn start(handler: impl Fn(&Value, usize) -> Reply + Send + Sync + 'static) -> Fake {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/api/broadcasts/live-timings", listener.local_addr().unwrap());
        let log = Arc::new(Mutex::new(Vec::new()));
        let handler: Arc<Handler> = Arc::new(handler);
        let l2 = log.clone();
        thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(stream) = stream else { continue };
                let (log, handler) = (l2.clone(), handler.clone());
                thread::spawn(move || serve(stream, &log, &*handler));
            }
        });
        Fake { url, log }
    }

    fn log(&self) -> Vec<Logged> {
        self.log.lock().unwrap().clone()
    }

    fn requests(&self) -> usize {
        self.log.lock().unwrap().len()
    }
}

fn serve(stream: TcpStream, log: &Mutex<Vec<Logged>>, handler: &Handler) {
    let mut reader = BufReader::new(stream.try_clone().unwrap());
    let mut line = String::new();
    if reader.read_line(&mut line).is_err() {
        return;
    }
    let mut parts = line.split_whitespace();
    let method = parts.next().unwrap_or("").to_owned();
    let path = parts.next().unwrap_or("").to_owned();
    let mut headers = BTreeMap::new();
    loop {
        let mut h = String::new();
        if reader.read_line(&mut h).is_err() || h == "\r\n" || h.is_empty() {
            break;
        }
        if let Some((k, v)) = h.split_once(':') {
            headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_owned());
        }
    }
    let length = headers.get("content-length").and_then(|v| v.parse().ok()).unwrap_or(0usize);
    let mut body = vec![0u8; length];
    let _ = reader.read_exact(&mut body);
    let body: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
    let index = {
        let mut l = log.lock().unwrap();
        l.push(Logged { at: Instant::now(), method, path, headers, body: body.clone() });
        l.len() - 1
    };
    let reply = handler(&body, index);
    thread::sleep(reply.delay);
    let mut stream = stream;
    let mut head = format!("HTTP/1.1 {} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n", reply.status, reply.body.len());
    for (k, v) in &reply.headers {
        head.push_str(&format!("{k}: {v}\r\n"));
    }
    head.push_str("\r\n");
    let _ = stream.write_all(head.as_bytes());
    let _ = stream.write_all(reply.body.as_bytes());
    let _ = stream.flush();
    let _ = stream.shutdown(std::net::Shutdown::Both);
}

// ---------------------------------------------------------------- helpers

/// A fresh folder under the system temp dir, removed when dropped (as `tests/cache.rs` does).
struct TempDir(std::path::PathBuf);

impl TempDir {
    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn tempdir() -> TempDir {
    use std::sync::atomic::{AtomicU32, Ordering};
    static N: AtomicU32 = AtomicU32::new(0);
    let dir = std::env::temp_dir().join(format!("sd-attempt-live-{}-{}", std::process::id(), N.fetch_add(1, Ordering::Relaxed)));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    TempDir(dir)
}

const MEET: &str = "mtest0001";
const T0: i64 = 1_797_692_531_420; // 2026-12-19T15:02:11.420Z

fn config(url: &str) -> LiveConfig {
    LiveConfig {
        url: url.to_owned(),
        timeout: Duration::from_secs(3),
        pace: Duration::from_millis(100),
        watch: Duration::from_millis(30),
        retry_first: Duration::from_millis(100),
        retry_cap: Duration::from_millis(400),
        ..LiveConfig::default()
    }
}

fn called(i: usize) -> Event {
    Event::Called {
        t_ms: T0 + i as i64 * 1000,
        call: Call {
            platform_ref: "pmain".into(),
            attempt_ref: format!("a{i:04}"),
            lifter_ref: format!("l{i:04}"),
            lifter_name: "Jane Doe".into(),
            lift: Lift::Squat,
            attempt: 2,
            weight_kg: Some(142.5),
        },
    }
}

fn decided(i: usize) -> Event {
    Event::Decided { t_ms: T0 + i as i64 * 1000 + 500, platform_ref: "pmain".into(), attempt_ref: format!("a{i:04}"), result: Some(Verdict::Good) }
}

fn lines(events: &[Event]) -> String {
    events.iter().map(|e| to_line(e) + "\n").collect()
}

fn append(path: &Path, text: &str) {
    let mut f = std::fs::OpenOptions::new().create(true).append(true).open(path).unwrap();
    f.write_all(text.as_bytes()).unwrap();
}

fn target(dir: &Path, key: &str) -> Target {
    Target { meet_id: MEET.into(), log: dir.join(format!("{MEET}.jsonl")), key: Key::new(key), video_ids: vec!["dQw4w9WgXcQ".into()] }
}

fn cursor(dir: &Path) -> Option<Value> {
    std::fs::read_to_string(dir.join(format!("{MEET}-sent.json"))).ok().map(|t| serde_json::from_str(&t).unwrap())
}

/// Reports until `want` holds for a status (fails after 10 s). Returns every report seen.
fn until(s: &live::Sender, want: impl Fn(&Status) -> bool) -> Vec<Report> {
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut seen = Vec::new();
    while Instant::now() < deadline {
        if let Some(r) = s.recv_timeout(Duration::from_millis(20)) {
            let done = matches!(&r, Report::Status(st) if want(st));
            seen.push(r);
            if done {
                return seen;
            }
        }
    }
    panic!("status never came: {seen:#?}");
}

fn dry_result(s: &live::Sender) -> Result<DryRun, DryRunError> {
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline {
        if let Some(Report::DryRun(r)) = s.recv_timeout(Duration::from_millis(20)) {
            return r;
        }
    }
    panic!("no dry run result");
}

fn up_to_date(seq: u64) -> impl Fn(&Status) -> bool {
    move |s| s.state == State::UpToDate && s.through_seq == seq
}

// ---------------------------------------------------------------- tests

/// Attempt's own refusal, and pages from something in front of it (invented, Cloudflare-like).
const ATTEMPT_401: &str = r#"{"error":{"code":"invalid_key","message":"Unknown or revoked key"}}"#;
const ATTEMPT_403: &str = r#"{"error":{"code":"wrong_meet","message":"This key is for another meet"}}"#;
const HTML_PAGE: &str = "<!DOCTYPE html><html><head><title>Attention Required! | Cloudflare</title></head><body>Sorry, you have been blocked</body></html>";

#[test]
fn body_and_headers_follow_the_spec_and_names_never_leave() {
    let dir = tempdir();
    let t = target(dir.path(), "sk_test_abc123");
    let start = Event::StreamStarted { t_ms: T0 - 60_000 };
    std::fs::write(&t.log, lines(&[start, called(1)]) + "not json at all\n" + &lines(&[decided(1)])).unwrap();
    let fake = Fake::start(|req, _| ack(req, json!([])));
    let s = live::start(config(&fake.url));
    s.set(Some(t.clone()));
    let seen = until(&s, up_to_date(4));
    assert!(seen.iter().any(|r| matches!(r, Report::KeyAccepted { meet_id } if meet_id == MEET)));

    let log = fake.log();
    assert_eq!(log.len(), 1);
    let r = &log[0];
    assert_eq!((r.method.as_str(), r.path.as_str()), ("POST", "/api/broadcasts/live-timings"));
    assert_eq!(r.headers["content-type"], "application/json");
    assert_eq!(r.headers["authorization"], "Bearer sk_test_abc123");
    assert_eq!(r.headers["user-agent"], format!("StreamDesk/{}", env!("CARGO_PKG_VERSION")));
    let b = &r.body;
    assert_eq!(b["format"], "attempt-timings-live");
    assert_eq!(b["version"], 1);
    assert_eq!(b["meet"], json!({"source": "liftingcast", "meet_id": MEET}));
    assert_eq!(b["youtube_video_ids"], json!(["dQw4w9WgXcQ"]));
    assert!(b.get("dry_run").is_none(), "dry_run only when asked");
    assert_eq!(r.seqs(), [1, 2, 4], "the unreadable line 3 is skipped but counted");
    assert_eq!(b["events"][0], json!({"seq": 1, "t": "2026-12-19T15:01:11.420Z", "event": "stream_started", "source": "obs"}));
    assert_eq!(
        b["events"][1],
        json!({"seq": 2, "t": "2026-12-19T15:02:12.420Z", "event": "called", "platform_ref": "pmain", "attempt_ref": "a0001", "lifter_ref": "l0001", "lift": "squat", "attempt": 2, "weight_kg": 142.5})
    );
    assert_eq!(b["events"][2], json!({"seq": 4, "t": "2026-12-19T15:02:12.920Z", "event": "decided", "platform_ref": "pmain", "attempt_ref": "a0001", "result": "good"}));
    let raw = b.to_string();
    assert!(!raw.contains("lifter_name") && !raw.contains("Jane Doe"), "{raw}");
    assert!(!raw.contains("offset_ms") && !raw.contains("rehearsal"));
    assert_eq!(cursor(dir.path()).unwrap()["accepted_through_seq"], 4);
    assert!(!std::fs::read_dir(dir.path()).unwrap().any(|e| e.unwrap().file_name().to_string_lossy().ends_with(".tmp")), "the cursor is renamed into place");
}

#[test]
fn empty_video_ids_are_sent_as_an_empty_list() {
    let dir = tempdir();
    let mut t = target(dir.path(), "k");
    t.video_ids.clear();
    std::fs::write(&t.log, lines(&[called(1)])).unwrap();
    let fake = Fake::start(|req, _| ack(req, json!([])));
    let s = live::start(config(&fake.url));
    s.set(Some(t));
    until(&s, up_to_date(1));
    assert_eq!(fake.log()[0].body["youtube_video_ids"], json!([]));
}

#[test]
fn batches_hold_at_most_200_events_and_are_paced() {
    let dir = tempdir();
    let t = target(dir.path(), "k");
    std::fs::write(&t.log, lines(&(1..=450).map(called).collect::<Vec<_>>())).unwrap();
    let fake = Fake::start(|req, _| ack(req, json!([])));
    let s = live::start(config(&fake.url));
    s.set(Some(t));
    let seen = until(&s, up_to_date(450));
    let log = fake.log();
    assert_eq!(log.iter().map(|r| r.seqs().len()).collect::<Vec<_>>(), [200, 200, 50]);
    assert_eq!(log[1].seqs()[0], 201);
    for w in log.windows(2) {
        assert!(w[1].at - w[0].at >= Duration::from_millis(90), "paced: {:?}", w[1].at - w[0].at);
    }
    let last = seen.iter().rev().find_map(|r| if let Report::Status(s) = r { Some(s.clone()) } else { None }).unwrap();
    assert_eq!((last.sent, last.stored), (450, 450));
}

#[test]
fn a_body_stays_under_the_byte_cap() {
    let dir = tempdir();
    let t = target(dir.path(), "k");
    std::fs::write(&t.log, lines(&(1..=40).map(called).collect::<Vec<_>>())).unwrap();
    let fake = Fake::start(|req, _| ack(req, json!([])));
    let mut cfg = config(&fake.url);
    cfg.max_bytes = 3000;
    let s = live::start(cfg);
    s.set(Some(t));
    until(&s, up_to_date(40));
    let log = fake.log();
    assert!(log.len() > 2, "{} requests", log.len());
    for r in &log {
        assert!(r.body.to_string().len() <= 3000);
        assert!(r.headers["content-length"].parse::<usize>().unwrap() <= 3000);
    }
    assert_eq!(log.iter().flat_map(Logged::seqs).collect::<Vec<_>>(), (1..=40).collect::<Vec<_>>());
}

#[test]
fn new_lines_follow_within_the_pace_and_idle_sends_nothing() {
    let dir = tempdir();
    let t = target(dir.path(), "k");
    std::fs::write(&t.log, lines(&[called(1)])).unwrap();
    let fake = Fake::start(|req, _| ack(req, json!([])));
    let s = live::start(config(&fake.url));
    s.set(Some(t.clone()));
    until(&s, up_to_date(1));
    thread::sleep(Duration::from_millis(400));
    assert_eq!(fake.requests(), 1, "nothing while idle");
    // A torn line (half written) waits for its newline.
    let line = to_line(&called(2));
    let (a, b) = line.split_at(20);
    append(&t.log, a);
    thread::sleep(Duration::from_millis(300));
    assert_eq!(fake.requests(), 1);
    let at = Instant::now();
    append(&t.log, &format!("{b}\n"));
    until(&s, up_to_date(2));
    assert!(at.elapsed() < Duration::from_millis(500), "{:?}", at.elapsed());
    assert_eq!(fake.log()[1].seqs(), [2]);
}

#[test]
fn a_lost_response_resends_the_same_batch() {
    let dir = tempdir();
    let t = target(dir.path(), "k");
    std::fs::write(&t.log, lines(&[called(1), called(2)])).unwrap();
    let fake = Fake::start(|req, i| if i == 0 { Reply { delay: Duration::from_millis(1500), ..ack(req, json!([])) } } else { ack(req, json!([])) });
    let mut cfg = config(&fake.url);
    cfg.timeout = Duration::from_millis(400);
    let s = live::start(cfg);
    s.set(Some(t));
    let seen = until(&s, up_to_date(2));
    assert!(seen.iter().any(|r| matches!(r, Report::Status(Status { state: State::Retrying { busy: false, .. }, .. }))), "{seen:#?}");
    let log = fake.log();
    assert_eq!(log.len(), 2);
    assert_eq!(log[0].seqs(), log[1].seqs());
    assert_eq!(log[0].body, log[1].body);
    assert_eq!(cursor(dir.path()).unwrap()["accepted_through_seq"], 2);
}

#[test]
fn a_refused_key_stops_until_the_key_changes() {
    for code in [401u16, 403] {
        let dir = tempdir();
        let t = target(dir.path(), "bad");
        std::fs::write(&t.log, lines(&[called(1)])).unwrap();
        let fake = Fake::start(move |req, i| if i == 0 { status(code, r#"{"error":{"code":"invalid_key","message":"bad key"}}"#) } else { ack(req, json!([])) });
        let s = live::start(config(&fake.url));
        s.set(Some(t.clone()));
        until(&s, |s| s.state == State::KeyRefused { status: code });
        append(&t.log, &lines(&[called(2)]));
        s.set(Some(t.clone()));
        thread::sleep(Duration::from_millis(400));
        assert_eq!(fake.requests(), 1, "stopped: nothing more, also when the same key is set again");
        assert!(cursor(dir.path()).is_none());
        // A new key starts again.
        s.set(Some(Target { key: Key::new("good"), ..t.clone() }));
        until(&s, up_to_date(2));
        assert_eq!(fake.log()[1].headers["authorization"], "Bearer good");
        // Off and on again with the same key also starts again (here: nothing new to send).
        s.set(None);
        until(&s, |s| s.state == State::Off);
    }
}

#[test]
fn too_large_halves_the_batch() {
    let dir = tempdir();
    let t = target(dir.path(), "k");
    std::fs::write(&t.log, lines(&(1..=200).map(called).collect::<Vec<_>>())).unwrap();
    let fake = Fake::start(|req, _| if req["events"].as_array().unwrap().len() > 50 { status(413, r#"{"error":{"code":"too_large","message":"too many events"}}"#) } else { ack(req, json!([])) });
    let s = live::start(config(&fake.url));
    s.set(Some(t));
    until(&s, up_to_date(200));
    let sizes: Vec<usize> = fake.log().iter().map(|r| r.seqs().len()).collect();
    assert_eq!(sizes, [200, 100, 50, 50, 50, 50]);
}

#[test]
fn unprocessable_is_not_retried_and_keeps_the_cursor() {
    let dir = tempdir();
    let t = target(dir.path(), "k");
    std::fs::write(&t.log, lines(&[called(1)])).unwrap();
    let fake = Fake::start(|req, i| if i == 0 { ack(req, json!([])) } else { status(422, r#"{"error":{"code":"invalid_event","message":"events[0].t is not a time"}}"#) });
    let s = live::start(config(&fake.url));
    s.set(Some(t.clone()));
    until(&s, up_to_date(1));
    append(&t.log, &lines(&[called(2)]));
    until(&s, |s| matches!(&s.state, State::Rejected { status: 422, message } if message == "events[0].t is not a time"));
    append(&t.log, &lines(&[called(3)]));
    thread::sleep(Duration::from_millis(400));
    assert_eq!(fake.requests(), 2, "not retried");
    assert_eq!(cursor(dir.path()).unwrap()["accepted_through_seq"], 1, "not advanced");
}

#[test]
fn busy_and_down_retry_with_growing_waits() {
    let dir = tempdir();
    let t = target(dir.path(), "k");
    std::fs::write(&t.log, lines(&[called(1)])).unwrap();
    let fake = Fake::start(|req, i| match i {
        0 => status(500, "oops"),
        1 => status(503, ""),
        2 => status(429, ""),
        3 => status(502, ""),
        _ => ack(req, json!([])),
    });
    let s = live::start(config(&fake.url));
    s.set(Some(t));
    let seen = until(&s, up_to_date(1));
    let waits: Vec<(bool, u128)> = seen
        .iter()
        .filter_map(|r| match r {
            Report::Status(Status { state: State::Retrying { busy, wait, .. }, .. }) => Some((*busy, wait.as_millis())),
            _ => None,
        })
        .collect();
    assert_eq!(waits, [(false, 100), (false, 200), (true, 400), (false, 400)], "doubling, capped");
    let log = fake.log();
    assert_eq!(log.len(), 5);
    assert!(log[2].at - log[1].at >= Duration::from_millis(190));
}

#[test]
fn retry_after_is_honoured() {
    let dir = tempdir();
    let t = target(dir.path(), "k");
    std::fs::write(&t.log, lines(&[called(1)])).unwrap();
    let fake = Fake::start(|req, i| if i == 0 { Reply { headers: vec![("Retry-After".into(), "1".into())], ..status(429, "") } } else { ack(req, json!([])) });
    let s = live::start(config(&fake.url));
    s.set(Some(t));
    let seen = until(&s, up_to_date(1));
    assert!(seen.iter().any(|r| matches!(r, Report::Status(Status { state: State::Retrying { busy: true, wait, .. }, .. }) if *wait == Duration::from_secs(1))), "{seen:#?}");
    let log = fake.log();
    assert!(log[1].at - log[0].at >= Duration::from_millis(950), "{:?}", log[1].at - log[0].at);
}

#[test]
fn no_network_retries() {
    let dir = tempdir();
    let t = target(dir.path(), "k");
    std::fs::write(&t.log, lines(&[called(1)])).unwrap();
    // A port nothing listens on.
    let port = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let s = live::start(config(&format!("http://127.0.0.1:{port}/api/broadcasts/live-timings")));
    s.set(Some(t));
    until(&s, |s| matches!(s.state, State::Retrying { busy: false, .. }) && s.sent == 0);
}

#[test]
fn null_unknown_refs_keep_the_last_count() {
    let dir = tempdir();
    let t = target(dir.path(), "k");
    std::fs::write(&t.log, lines(&[called(1), called(2)])).unwrap();
    let fake = Fake::start(|req, i| match i {
        0 => ack(req, json!(["a0001", "a0002"])),
        _ => ack(req, Value::Null),
    });
    let s = live::start(config(&fake.url));
    s.set(Some(t.clone()));
    let seen = until(&s, up_to_date(2));
    assert!(seen.iter().any(|r| matches!(r, Report::Status(s) if s.unknown == 2)));
    append(&t.log, &lines(&[called(3)]));
    let seen = until(&s, up_to_date(3));
    let last = seen.iter().rev().find_map(|r| if let Report::Status(s) = r { Some(s.clone()) } else { None }).unwrap();
    assert_eq!((last.unknown, last.sent), (2, 3), "null is not an error and keeps the count");
    assert_eq!(cursor(dir.path()).unwrap()["unknown_attempt_refs"], json!(["a0001", "a0002"]));
}

#[test]
fn a_restart_resumes_from_the_cursor_file() {
    let dir = tempdir();
    let t = target(dir.path(), "k");
    std::fs::write(&t.log, lines(&(1..=5).map(called).collect::<Vec<_>>())).unwrap();
    let fake = Fake::start(|req, _| ack(req, json!(["a0004"])));
    {
        let s = live::start(config(&fake.url));
        s.set(Some(t.clone()));
        until(&s, up_to_date(5));
    }
    append(&t.log, &lines(&[called(6), called(7)]));
    // A new app run: a new sender.
    let s = live::start(config(&fake.url));
    s.set(Some(t));
    let seen = until(&s, up_to_date(7));
    assert_eq!(fake.log()[1].seqs(), [6, 7]);
    let last = seen.iter().rev().find_map(|r| if let Report::Status(s) = r { Some(s.clone()) } else { None }).unwrap();
    assert_eq!((last.sent, last.unknown), (7, 1), "the count survives the restart");
}

#[test]
fn a_log_shorter_than_the_cursor_starts_again() {
    let dir = tempdir();
    let t = target(dir.path(), "k");
    std::fs::write(dir.path().join(format!("{MEET}-sent.json")), r#"{"accepted_through_seq": 50, "unknown_attempt_refs": ["zzz"]}"#).unwrap();
    std::fs::write(&t.log, lines(&(1..=3).map(called).collect::<Vec<_>>())).unwrap();
    let fake = Fake::start(|req, _| ack(req, json!([])));
    let s = live::start(config(&fake.url));
    s.set(Some(t));
    let seen = until(&s, up_to_date(3));
    assert_eq!(fake.log()[0].seqs(), [1, 2, 3]);
    let last = seen.iter().rev().find_map(|r| if let Report::Status(s) = r { Some(s.clone()) } else { None }).unwrap();
    assert_eq!(last.unknown, 0);
    assert_eq!(cursor(dir.path()).unwrap()["accepted_through_seq"], 3);
}

#[test]
fn a_rehearsal_log_never_sends_a_request() {
    let dir = tempdir();
    let mut t = target(dir.path(), "k");
    t.log = dir.path().join(format!("{MEET}-rehearsal.jsonl"));
    std::fs::write(&t.log, lines(&[called(1), called(2)])).unwrap();
    let fake = Fake::start(|req, _| ack(req, json!([])));
    let s = live::start(config(&fake.url));
    s.set(Some(t.clone()));
    until(&s, |s| s.state == State::Refused);
    s.dry_run(t.clone());
    assert_eq!(dry_result(&s), Err(DryRunError::Refused));
    // Another meet's real log under this meet's id is refused too.
    s.set(Some(Target { log: dir.path().join("mother.jsonl"), ..t }));
    thread::sleep(Duration::from_millis(400));
    assert_eq!(fake.requests(), 0, "no request at all");
    assert!(cursor(dir.path()).is_none());
}

#[test]
fn the_dry_run_sends_everything_flagged_and_changes_no_cursor() {
    let dir = tempdir();
    let t = target(dir.path(), "k");
    std::fs::write(dir.path().join(format!("{MEET}-sent.json")), r#"{"accepted_through_seq": 2, "unknown_attempt_refs": []}"#).unwrap();
    let before = std::fs::read(dir.path().join(format!("{MEET}-sent.json"))).unwrap();
    std::fs::write(&t.log, lines(&(1..=250).map(called).collect::<Vec<_>>())).unwrap();
    let fake = Fake::start(|req, i| ack(req, if i == 0 { json!(["a0001", "a0002", "a0003"]) } else { json!([]) }));
    let s = live::start(config(&fake.url));
    s.dry_run(t.clone());
    assert_eq!(dry_result(&s), Ok(DryRun { events: 250, skipped: 0, unknown: Some(3) }));
    let log = fake.log();
    assert_eq!(log.iter().map(|r| r.seqs().len()).collect::<Vec<_>>(), [200, 50]);
    assert!(log.iter().all(|r| r.body["dry_run"] == json!(true)));
    assert_eq!(log[0].seqs()[0], 1, "from the start, not the cursor");
    assert_eq!(std::fs::read(dir.path().join(format!("{MEET}-sent.json"))).unwrap(), before);

    // Its errors.
    let fake = Fake::start(|_, _| status(401, ATTEMPT_401));
    let s = live::start(config(&fake.url));
    s.dry_run(t.clone());
    assert_eq!(dry_result(&s), Err(DryRunError::KeyRefused { status: 401 }));
    let fake = Fake::start(|_, _| status(422, r#"{"error":{"code":"rehearsal","message":"rehearsal data is refused"}}"#));
    let s = live::start(config(&fake.url));
    s.dry_run(t.clone());
    assert_eq!(dry_result(&s), Err(DryRunError::Rejected { status: 422, message: "rehearsal data is refused".into() }));
    let fake = Fake::start(|req, _| ack(req, Value::Null));
    let s = live::start(config(&fake.url));
    s.dry_run(t);
    assert_eq!(dry_result(&s), Ok(DryRun { events: 250, skipped: 0, unknown: None }));
}

#[test]
fn an_empty_log_dry_run_still_checks_the_key() {
    let dir = tempdir();
    let t = target(dir.path(), "k");
    std::fs::write(&t.log, "").unwrap();
    let fake = Fake::start(|req, _| ack(req, json!([])));
    let s = live::start(config(&fake.url));
    s.dry_run(t);
    assert_eq!(dry_result(&s), Ok(DryRun { events: 0, skipped: 0, unknown: Some(0) }));
    assert_eq!(fake.log()[0].body["events"], json!([]));
}

#[test]
fn reports_never_carry_the_key() {
    let dir = tempdir();
    let t = target(dir.path(), "sk_live_do_not_print");
    std::fs::write(&t.log, lines(&[called(1)])).unwrap();
    let fake = Fake::start(|_, _| status(401, ATTEMPT_401));
    let s = live::start(config(&fake.url));
    s.set(Some(t.clone()));
    let seen = until(&s, |s| matches!(s.state, State::KeyRefused { .. }));
    for text in [format!("{seen:?}"), format!("{t:?}"), format!("{s:?}"), format!("{:?}", t.key)] {
        assert!(!text.contains("sk_live_do_not_print"), "{text}");
    }
}

#[test]
fn skipped_lines_are_totalled_and_the_cursor_still_advances() {
    let dir = tempdir();
    let t = target(dir.path(), "k");
    std::fs::write(&t.log, lines(&(1..=3).map(called).collect::<Vec<_>>())).unwrap();
    // The first answer has `skipped`, the second has none at all (read as 0).
    let fake = Fake::start(|req, i| {
        let mut r = ack(req, json!([]));
        let mut v: Value = serde_json::from_str(&r.body).unwrap();
        if i == 0 {
            v["skipped"] = json!(2);
        } else {
            v.as_object_mut().unwrap().remove("skipped");
        }
        r.body = v.to_string();
        r
    });
    let s = live::start(config(&fake.url));
    s.set(Some(t.clone()));
    let seen = until(&s, up_to_date(3));
    let last = seen.iter().rev().find_map(|r| if let Report::Status(s) = r { Some(s.clone()) } else { None }).unwrap();
    assert_eq!((last.skipped, last.through_seq), (2, 3));
    assert_eq!(cursor(dir.path()).unwrap()["accepted_through_seq"], 3);
    append(&t.log, &lines(&[called(4)]));
    let seen = until(&s, up_to_date(4));
    let last = seen.iter().rev().find_map(|r| if let Report::Status(s) = r { Some(s.clone()) } else { None }).unwrap();
    assert_eq!(last.skipped, 2, "a missing skipped adds 0");

    // The dry run counts them too.
    let fake = Fake::start(|req, _| {
        let mut r = ack(req, json!([]));
        let mut v: Value = serde_json::from_str(&r.body).unwrap();
        v["skipped"] = json!(1);
        r.body = v.to_string();
        r
    });
    let s = live::start(config(&fake.url));
    s.dry_run(t);
    assert_eq!(dry_result(&s), Ok(DryRun { events: 4, skipped: 1, unknown: Some(0) }));
}

#[test]
fn a_422_shows_the_error_message_and_never_the_key() {
    let dir = tempdir();
    let t = target(dir.path(), "ltk_secret_key_value");
    std::fs::write(&t.log, lines(&[called(1)])).unwrap();
    let fake = Fake::start(|_, _| status(422, r#"{"error":{"code":"bad","message":"Bad header Bearer ltk_secret_key_value\nsee docs"}}"#));
    let s = live::start(config(&fake.url));
    s.set(Some(t));
    let seen = until(&s, |s| matches!(s.state, State::Rejected { .. }));
    let Some(Report::Status(Status { state: State::Rejected { status, message }, .. })) = seen.last() else { panic!() };
    assert_eq!((*status, message.as_str()), (422, "Bad header Bearer *** see docs"));
}

#[test]
fn a_200_with_a_null_seq_keeps_the_cursor_and_retries() {
    let dir = tempdir();
    let t = target(dir.path(), "k");
    std::fs::write(&t.log, lines(&[called(1), called(2)])).unwrap();
    let fake = Fake::start(|req, i| match i {
        0 => ok(json!({"accepted_through_seq": null, "stored": 0, "unchanged": 0, "skipped": 0, "unknown_attempt_refs": null})),
        1 => ok(json!({"stored": 0})),
        _ => ack(req, json!([])),
    });
    let s = live::start(config(&fake.url));
    s.set(Some(t));
    let seen = until(&s, up_to_date(2));
    assert!(seen.iter().any(|r| matches!(r, Report::Status(Status { state: State::Retrying { busy: false, blocked: false, .. }, through_seq: 0, .. }))), "{seen:#?}");
    let log = fake.log();
    assert_eq!(log.len(), 3, "null, then missing, then a real answer");
    assert_eq!(log[0].seqs(), log[2].seqs(), "the same batch again");
    // Only the real acknowledgement counts as the key being accepted.
    assert_eq!(seen.iter().filter(|r| matches!(r, Report::KeyAccepted { .. })).count(), 1);
}

#[test]
fn an_empty_dry_run_answered_with_a_null_seq_is_accepted() {
    let dir = tempdir();
    let t = target(dir.path(), "k");
    std::fs::write(&t.log, "").unwrap();
    let fake = Fake::start(|_, _| ok(json!({"accepted_through_seq": null, "stored": 0, "unchanged": 0, "skipped": 0, "unknown_attempt_refs": null, "dry_run": true})));
    let s = live::start(config(&fake.url));
    s.dry_run(t);
    assert_eq!(dry_result(&s), Ok(DryRun { events: 0, skipped: 0, unknown: None }));
    assert_eq!(fake.log()[0].body["events"], json!([]));
}

#[test]
fn a_403_page_is_blocked_but_attempts_403_is_the_key() {
    for (body, want) in [(HTML_PAGE, State::Blocked { status: 403 }), (ATTEMPT_403, State::KeyRefused { status: 403 }), ("", State::Blocked { status: 403 })] {
        let dir = tempdir();
        let t = target(dir.path(), "k");
        std::fs::write(&t.log, lines(&[called(1)])).unwrap();
        let fake = Fake::start(move |_, _| status(403, body));
        let s = live::start(config(&fake.url));
        s.set(Some(t.clone()));
        let seen = until(&s, |s| s.state == want);
        assert!(!format!("{seen:?}").contains("Cloudflare"), "the page is never passed on");
        append(&t.log, &lines(&[called(2)]));
        thread::sleep(Duration::from_millis(400));
        assert_eq!(fake.requests(), 1, "stopped either way");
    }
}

#[test]
fn a_401_page_is_blocked_not_a_bad_key() {
    let dir = tempdir();
    let t = target(dir.path(), "k");
    std::fs::write(&t.log, lines(&[called(1)])).unwrap();
    let fake = Fake::start(|_, _| status(401, HTML_PAGE));
    let s = live::start(config(&fake.url));
    s.set(Some(t.clone()));
    until(&s, |s| s.state == State::Blocked { status: 401 });
    // Other 4xx pages too (a 413 or 422 that is not Attempt's).
    for code in [413u16, 422, 404] {
        let fake = Fake::start(move |_, _| status(code, HTML_PAGE));
        let s = live::start(config(&fake.url));
        s.set(Some(t.clone()));
        until(&s, |s| s.state == State::Blocked { status: code });
        assert_eq!(fake.requests(), 1);
    }
    let fake = Fake::start(|_, _| status(401, HTML_PAGE));
    let s = live::start(config(&fake.url));
    s.dry_run(t.clone());
    assert_eq!(dry_result(&s), Err(DryRunError::Blocked { status: 401 }));
    let fake = Fake::start(|_, _| status(403, ATTEMPT_403));
    let s = live::start(config(&fake.url));
    s.dry_run(t);
    assert_eq!(dry_result(&s), Err(DryRunError::KeyRefused { status: 403 }));
}

#[test]
fn a_503_or_429_page_retries_marked_blocked() {
    let dir = tempdir();
    let t = target(dir.path(), "k");
    std::fs::write(&t.log, lines(&[called(1)])).unwrap();
    let fake = Fake::start(|req, i| match i {
        0 => status(503, HTML_PAGE),
        1 => status(429, HTML_PAGE),
        2 => status(503, r#"{"error":{"code":"unavailable","message":"down for a moment"}}"#),
        _ => ack(req, json!([])),
    });
    let s = live::start(config(&fake.url));
    s.set(Some(t.clone()));
    let seen = until(&s, up_to_date(1));
    let states: Vec<(bool, bool)> = seen
        .iter()
        .filter_map(|r| match r {
            Report::Status(Status { state: State::Retrying { busy, blocked, .. }, .. }) => Some((*busy, *blocked)),
            _ => None,
        })
        .collect();
    assert_eq!(states, [(false, true), (true, true), (false, false)]);
    let fake = Fake::start(|_, _| status(503, HTML_PAGE));
    let s = live::start(config(&fake.url));
    s.dry_run(t);
    assert!(matches!(dry_result(&s), Err(DryRunError::NoAnswer { busy: false, blocked: true, .. })));
}
