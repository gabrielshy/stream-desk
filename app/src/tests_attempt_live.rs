//! "Send to Attempt live" in the app (`attempt_live.rs`), always against a fake Attempt on
//! 127.0.0.1 and a temp timings folder. Lifter names here are invented.

use std::collections::BTreeMap;
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use rune::Runtime;
use sd_attempt::live::LiveConfig;
use sd_liftingcast::TimingRead;
use sd_liftingcast::timing::Current;
use sd_model::Lift;
use sd_settings::{MemorySecrets, SecretKey, SecretStore};
use serde_json::{Value, json};

use crate::attempt_live::Live;
use crate::persist::{Persist, Runner};
use crate::state::{App, Tab};
use crate::tests::{element_label, log_has, on_tab, runtime, with};
use crate::timings::{Io, Timings, on_reads_at};

const MEET: &str = "mtest0001";
const T0: i64 = 1_797_692_531_420;
const SECRET: &str = "ltk_SECRETsecretSECRETsecretSECRETsecretSECRETs";

// ---------------------------------------------------------------- a fake Attempt

#[derive(Clone)]
struct Logged {
    headers: BTreeMap<String, String>,
    body: Value,
}

impl Logged {
    fn seqs(&self) -> Vec<u64> {
        self.body["events"].as_array().map(|e| e.iter().filter_map(|e| e["seq"].as_u64()).collect()).unwrap_or_default()
    }
}

type Answer = dyn Fn(&Value, usize) -> (u16, String) + Send + Sync;

struct Fake {
    url: String,
    log: Arc<Mutex<Vec<Logged>>>,
}

impl Fake {
    fn start(answer: impl Fn(&Value, usize) -> (u16, String) + Send + Sync + 'static) -> Fake {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/api/broadcasts/live-timings", listener.local_addr().unwrap());
        let log = Arc::new(Mutex::new(Vec::new()));
        let answer: Arc<Answer> = Arc::new(answer);
        let l2 = log.clone();
        std::thread::spawn(move || {
            for s in listener.incoming().flatten() {
                let (log, answer) = (l2.clone(), answer.clone());
                std::thread::spawn(move || serve(s, &log, &*answer));
            }
        });
        Fake { url, log }
    }

    fn log(&self) -> Vec<Logged> {
        self.log.lock().unwrap().clone()
    }
}

fn serve(stream: TcpStream, log: &Mutex<Vec<Logged>>, answer: &Answer) {
    let mut r = BufReader::new(stream.try_clone().unwrap());
    let mut line = String::new();
    let _ = r.read_line(&mut line);
    let mut headers = BTreeMap::new();
    loop {
        let mut h = String::new();
        if r.read_line(&mut h).is_err() || h == "\r\n" || h.is_empty() {
            break;
        }
        if let Some((k, v)) = h.split_once(':') {
            headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_string());
        }
    }
    let mut body = vec![0u8; headers.get("content-length").and_then(|v| v.parse().ok()).unwrap_or(0)];
    let _ = r.read_exact(&mut body);
    let body: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
    let i = {
        let mut l = log.lock().unwrap();
        l.push(Logged { headers, body: body.clone() });
        l.len() - 1
    };
    let (code, text) = answer(&body, i);
    let mut s = stream;
    let _ = s.write_all(format!("HTTP/1.1 {code} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{text}", text.len()).as_bytes());
    let _ = s.flush();
}

fn ack(req: &Value) -> (u16, String) {
    let top = req["events"].as_array().and_then(|e| e.iter().filter_map(|e| e["seq"].as_u64()).max()).unwrap_or(0);
    (200, json!({"accepted_through_seq": top, "stored": 0, "unchanged": 0, "skipped": 0, "unknown_attempt_refs": ["a0002"]}).to_string())
}

// ---------------------------------------------------------------- helpers

fn config(url: &str) -> LiveConfig {
    LiveConfig { url: url.into(), pace: Duration::from_millis(150), watch: Duration::from_millis(30), retry_first: Duration::from_millis(100), retry_cap: Duration::from_millis(400), ..LiveConfig::default() }
}

fn app_in(dir: &Path, fake: &Fake) -> App {
    let mut app = App::start();
    app.timings = Timings::new(dir.to_path_buf(), Io::inline());
    app.live = Live::at(config(&fake.url));
    app
}

fn call(app: &mut App, i: usize, t: i64) {
    let c = Current {
        platform_id: "pmain".into(),
        attempt_id: format!("a{i:04}"),
        lifter_id: Some(format!("l{i:04}")),
        lifter_name: Some("Jane Doe".into()),
        lift: Some(Lift::Squat),
        attempt: Some(1),
        weight: Some(100.0),
    };
    on_reads_at(app, t, vec![TimingRead { current: vec![c], decisions: vec![] }], false);
}

/// Frames (with real time passing for the sender's thread) until `done` holds; fails after 10 s.
fn frames_until(rt: &mut Runtime<App>, done: impl Fn(&App) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !done(&rt.state) {
        assert!(Instant::now() < deadline, "timed out; status: {:?}", crate::attempt_live::status_text(&rt.state));
        rt.frame(0.05);
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn frames_for(rt: &mut Runtime<App>, d: Duration) {
    let end = Instant::now() + d;
    while Instant::now() < end {
        rt.frame(0.05);
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn status(rt: &Runtime<App>) -> String {
    element_label(rt, "attempt-live-status").unwrap_or_default()
}

fn opened(dir: &Path, fake: &Fake, calls: usize) -> Runtime<App> {
    let mut rt = on_tab(runtime(app_in(dir, fake)), Tab::Setup);
    with(&mut rt, |a| {
        crate::timings::open(a, MEET, false);
        for i in 1..=calls {
            call(a, i, T0 + i as i64 * 1000);
        }
    });
    rt
}

// ---------------------------------------------------------------- tests

#[test]
fn off_by_default_and_on_with_no_key_sends_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let fake = Fake::start(|req, _| ack(req));
    let mut rt = opened(dir.path(), &fake, 2);
    assert!(!rt.state.live.on);
    assert_eq!(status(&rt), "Off. Enter the meet's key from Attempt.");
    assert!(rt.find("attempt-live").is_some());
    // The switch cannot be pressed without a key; even forced on, nothing goes out.
    with(&mut rt, |a| a.live.on = true);
    frames_for(&mut rt, Duration::from_millis(500));
    assert_eq!(status(&rt), "Not sending. Enter the meet's key from Attempt.");
    assert!(fake.log().is_empty());
    // A key typed but switched off: still nothing.
    with(&mut rt, |a| {
        a.live.on = false;
        a.live.key.replace_text(SECRET);
    });
    frames_for(&mut rt, Duration::from_millis(400));
    assert_eq!(status(&rt), "Off");
    assert!(fake.log().is_empty());
    assert!(!App::start().live.sends(), "a new app (headless, tests) never sends");
}

#[test]
fn switching_on_sends_the_backlog_then_new_lines() {
    let dir = tempfile::tempdir().unwrap();
    let fake = Fake::start(|req, _| ack(req));
    let mut rt = opened(dir.path(), &fake, 2);
    with(&mut rt, |a| {
        a.timings.video = rune::TextEdit::new("https://youtu.be/dQw4w9WgXcQ");
        a.live.key.replace_text(SECRET);
        crate::attempt_live::set(a, true);
    });
    frames_until(&mut rt, |a| a.live.status.as_ref().is_some_and(|s| s.through_seq == 2));
    rt.frame(0.05);
    assert_eq!(status(&rt), "Sending: 2 sent, 1 not recognised by Attempt");
    assert_eq!(fs::read_to_string(dir.path().join(format!("{MEET}-attempt-live.txt"))).unwrap(), "on", "kept for the meet");
    let first = &fake.log()[0];
    assert_eq!(first.seqs(), [1, 2]);
    assert_eq!(first.headers["authorization"], format!("Bearer {SECRET}"));
    assert_eq!(first.body["youtube_video_ids"], json!(["dQw4w9WgXcQ"]));
    assert!(!first.body.to_string().contains("Jane Doe"));
    // A new call goes out within the pacing.
    let at = Instant::now();
    with(&mut rt, |a| call(a, 3, T0 + 3000));
    frames_until(&mut rt, |a| a.live.status.as_ref().is_some_and(|s| s.through_seq == 3));
    assert!(at.elapsed() < Duration::from_secs(2), "{:?}", at.elapsed());
    assert_eq!(fake.log().last().unwrap().seqs(), [3]);
    assert!(log_has(&rt.state, "Sending timings to Attempt live."));
    // Off: one line, and nothing more is sent.
    with(&mut rt, |a| crate::attempt_live::set(a, false));
    frames_for(&mut rt, Duration::from_millis(200));
    let n = fake.log().len();
    with(&mut rt, |a| call(a, 4, T0 + 4000));
    frames_for(&mut rt, Duration::from_millis(500));
    assert_eq!(fake.log().len(), n);
    assert!(log_has(&rt.state, "Attempt live timings off."));
}

#[test]
fn a_refused_key_stops_and_says_so() {
    let dir = tempfile::tempdir().unwrap();
    let fake = Fake::start(|_, _| (401, r#"{"error":{"code":"bad_key","message":"Unknown key"}}"#.into()));
    let mut rt = opened(dir.path(), &fake, 1);
    with(&mut rt, |a| {
        a.live.key.replace_text(SECRET);
        crate::attempt_live::set(a, true);
    });
    frames_until(&mut rt, |a| a.live.status.as_ref().is_some_and(|s| matches!(s.state, sd_attempt::live::State::KeyRefused { .. })));
    rt.frame(0.05);
    assert_eq!(status(&rt), "Stopped: Attempt refused the key. Check the key, or use Export timings for Attempt.");
    assert!(log_has(&rt.state, "Attempt live timings stopped: Attempt refused the key. Use Export timings for Attempt."));
    with(&mut rt, |a| call(a, 2, T0 + 2000));
    frames_for(&mut rt, Duration::from_millis(500));
    assert_eq!(fake.log().len(), 1, "stopped");
    assert!(dir.path().join(format!("{MEET}.jsonl")).exists(), "logging goes on");
    assert_eq!(fs::read_to_string(dir.path().join(format!("{MEET}.jsonl"))).unwrap().lines().count(), 2);
}

#[test]
fn a_key_that_does_not_look_right_is_hinted_and_not_sent() {
    let dir = tempfile::tempdir().unwrap();
    let fake = Fake::start(|req, _| ack(req));
    let mut rt = opened(dir.path(), &fake, 1);
    with(&mut rt, |a| {
        a.live.on = true;
        a.live.key.replace_text("  sk_live_wrong  ");
    });
    frames_for(&mut rt, Duration::from_millis(400));
    assert_eq!(status(&rt), "That does not look like an Attempt key");
    assert!(!crate::attempt_live::dry_run_ready(&rt.state));
    assert!(fake.log().is_empty());
    // Whitespace around a good key is trimmed.
    with(&mut rt, |a| a.live.key.replace_text(format!(" {SECRET}\t")));
    frames_until(&mut rt, |a| a.live.status.as_ref().is_some_and(|s| s.through_seq == 1));
    assert_eq!(fake.log()[0].headers["authorization"], format!("Bearer {SECRET}"));
}

#[test]
fn the_dry_run_changes_no_cursor_and_shows_the_result() {
    let dir = tempfile::tempdir().unwrap();
    let fake = Fake::start(|req, _| ack(req));
    let mut rt = opened(dir.path(), &fake, 3);
    with(&mut rt, |a| a.live.key.replace_text(SECRET));
    assert!(crate::attempt_live::dry_run_ready(&rt.state), "the dry run needs no switch");
    rt.update(|a, _| crate::attempt_live::dry_run(a));
    frames_until(&mut rt, |a| !a.live.dry_running);
    rt.frame(0.05);
    assert_eq!(element_label(&rt, "attempt-dry-result").as_deref(), Some("Dry run: Attempt accepted 3 events, 1 not recognised."));
    assert_eq!(fake.log()[0].body["dry_run"], json!(true));
    assert!(!dir.path().join(format!("{MEET}-sent.json")).exists(), "no cursor");
    assert!(!rt.state.live.on);
}

#[test]
fn the_key_never_shows_in_debug_the_activity_log_or_the_element_tree() {
    let dir = tempfile::tempdir().unwrap();
    let fake = Fake::start(|req, i| if i == 0 { (422, format!(r#"{{"error":{{"code":"x","message":"bad {SECRET}"}}}}"#)) } else { ack(req) });
    let mut rt = opened(dir.path(), &fake, 1);
    with(&mut rt, |a| {
        a.live.key.replace_text(SECRET);
        crate::attempt_live::set(a, true);
    });
    frames_until(&mut rt, |a| a.live.status.as_ref().is_some_and(|s| matches!(s.state, sd_attempt::live::State::Rejected { .. })));
    rt.frame(0.05);
    assert_eq!(status(&rt), "Stopped: Attempt did not accept the timings: bad *** (HTTP 422). Use Export timings for Attempt.");
    let log: Vec<String> = rt.state.engine.desk.log.iter().map(|l| l.text.clone()).collect();
    for text in [format!("{:?}", rt.state.live), format!("{log:?}"), format!("{:?}", rt.elements())] {
        assert!(!text.contains(SECRET), "{text}");
        assert!(!text.contains("Jane Doe"), "{text}");
    }
}

#[test]
fn an_accepted_key_is_kept_in_the_credential_store_and_comes_back() {
    let dir = tempfile::tempdir().unwrap();
    let fake = Fake::start(|req, _| ack(req));
    let store = Arc::new(MemorySecrets::new());
    let settings = dir.path().join("settings.json");
    let mut app = app_in(dir.path(), &fake);
    app.persist = Persist::new(Some(sd_settings::SettingsFile::at(&settings)), store.clone(), Runner::Inline);
    let mut rt = on_tab(runtime(app), Tab::Setup);
    with(&mut rt, |a| {
        crate::timings::open(a, MEET, false);
        call(a, 1, T0);
        a.live.key.replace_text(SECRET);
        crate::attempt_live::set(a, true);
    });
    let key = SecretKey::Attempt { meet_id: MEET.into() };
    frames_until(&mut rt, |_| store.get(&key).unwrap().is_some());
    assert_eq!(store.get(&key).unwrap().unwrap().expose(), SECRET);
    assert!(!fs::read_to_string(&settings).unwrap_or_default().contains(SECRET), "never in the settings file");
    // Another run of the app: the switch and the key come back with the meet's log.
    let mut app = app_in(dir.path(), &fake);
    app.persist = Persist::new(Some(sd_settings::SettingsFile::at(&settings)), store.clone(), Runner::Inline);
    let mut rt = on_tab(runtime(app), Tab::Setup);
    with(&mut rt, |a| crate::timings::open(a, MEET, false));
    frames_until(&mut rt, |a| a.live.key.text == SECRET);
    assert!(rt.state.live.on);
}

#[test]
fn a_recorded_meet_or_the_demo_disables_it_and_sends_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let fake = Fake::start(|req, _| ack(req));
    let mut rt = on_tab(runtime(app_in(dir.path(), &fake)), Tab::Setup);
    with(&mut rt, |a| {
        crate::timings::open(a, MEET, true);
        call(a, 1, T0);
        a.live.key.replace_text(SECRET);
        // Forced on: the switch itself cannot be pressed in a rehearsal.
        a.live.on = true;
    });
    assert!(dir.path().join(format!("{MEET}-rehearsal.jsonl")).exists());
    rt.update(|a, _| crate::attempt_live::dry_run(a));
    frames_for(&mut rt, Duration::from_millis(500));
    assert_eq!(status(&rt), "Not sending. Not sent for a recorded meet.");
    assert!(rt.elements().into_iter().find(|e| e.key.as_deref() == Some("attempt-live-on")).is_some_and(|e| !e.focusable), "the switch is disabled");
    assert!(!crate::attempt_live::dry_run_ready(&rt.state));
    assert!(fake.log().is_empty(), "no request at all");

    // The demo meet.
    let mut rt = opened(dir.path(), &fake, 1);
    with(&mut rt, |a| a.live.key.replace_text(SECRET));
    rt.update(|s, tx| crate::dispatch::start_demo(s, tx.clock()));
    with(&mut rt, |a| a.live.on = true);
    frames_for(&mut rt, Duration::from_millis(500));
    assert_eq!(status(&rt), "Not sending. Not sent while the demo meet or a rehearsal runs.");
    assert!(fake.log().is_empty());
}

const PAGE: &str = "<!DOCTYPE html><html><title>Just a moment...</title><body>Checking your browser</body></html>";

/// Switched on with a good key, against `fake`, until the status is no longer starting.
fn sending(dir: &Path, fake: &Fake) -> Runtime<App> {
    let mut rt = opened(dir, fake, 1);
    with(&mut rt, |a| {
        a.live.key.replace_text(SECRET);
        crate::attempt_live::set(a, true);
    });
    rt
}

fn no_page(rt: &Runtime<App>) {
    let log: Vec<String> = rt.state.engine.desk.log.iter().map(|l| l.text.clone()).collect();
    for text in [status(rt), format!("{log:?}"), element_label(rt, "attempt-dry-result").unwrap_or_default()] {
        assert!(!text.contains("html") && !text.contains("Just a moment") && !text.contains("browser"), "{text}");
    }
}

#[test]
fn a_403_page_says_blocked_and_attempts_403_says_another_meet() {
    let dir = tempfile::tempdir().unwrap();
    let fake = Fake::start(|_, _| (403, PAGE.into()));
    let mut rt = sending(dir.path(), &fake);
    frames_until(&mut rt, |a| a.live.status.as_ref().is_some_and(|s| matches!(s.state, sd_attempt::live::State::Blocked { .. })));
    rt.frame(0.05);
    assert_eq!(status(&rt), "Stopped: blocked before reaching Attempt (Cloudflare or a network filter). Use Export timings for Attempt.");
    assert!(log_has(&rt.state, "Attempt live timings stopped: blocked before reaching Attempt (HTTP 403, Cloudflare or a network filter). Use Export timings for Attempt."));
    assert!(!rt.state.engine.desk.log.iter().any(|l| l.text.contains("key")), "nothing said about the key");
    assert_eq!(rt.state.live.key.text, SECRET, "the key is kept");
    no_page(&rt);

    let dir = tempfile::tempdir().unwrap();
    let fake = Fake::start(|_, _| (403, r#"{"error":{"code":"wrong_meet","message":"This key is for another meet"}}"#.into()));
    let mut rt = sending(dir.path(), &fake);
    frames_until(&mut rt, |a| a.live.status.as_ref().is_some_and(|s| matches!(s.state, sd_attempt::live::State::KeyRefused { .. })));
    rt.frame(0.05);
    assert_eq!(status(&rt), "Stopped: this key is for another meet. Check the key, or use Export timings for Attempt.");
}

#[test]
fn a_401_page_says_blocked_not_a_bad_key() {
    let dir = tempfile::tempdir().unwrap();
    let fake = Fake::start(|_, _| (401, PAGE.into()));
    let mut rt = sending(dir.path(), &fake);
    frames_until(&mut rt, |a| a.live.status.as_ref().is_some_and(|s| matches!(s.state, sd_attempt::live::State::Blocked { status: 401 })));
    rt.frame(0.05);
    assert!(status(&rt).starts_with("Stopped: blocked before reaching Attempt"));
    with(&mut rt, |a| call(a, 2, T0 + 2000));
    frames_for(&mut rt, Duration::from_millis(400));
    assert_eq!(fake.log().len(), 1, "stopped");
    no_page(&rt);
}

#[test]
fn a_503_page_keeps_retrying_and_says_blocked_or_unavailable() {
    let dir = tempfile::tempdir().unwrap();
    let fake = Fake::start(|req, i| if i < 2 { (503, PAGE.into()) } else { ack(req) });
    let mut rt = sending(dir.path(), &fake);
    frames_until(&mut rt, |a| a.live.status.as_ref().is_some_and(|s| matches!(s.state, sd_attempt::live::State::Retrying { blocked: true, .. })));
    rt.frame(0.05);
    assert_eq!(status(&rt), "Waiting to retry: blocked or unavailable before reaching Attempt. 0 sent.");
    no_page(&rt);
    frames_until(&mut rt, |a| a.live.status.as_ref().is_some_and(|s| s.through_seq == 1));
    assert!(log_has(&rt.state, "Attempt live timings waiting to retry: blocked or unavailable before reaching Attempt. Everything stays in the timings log."));
    assert!(log_has(&rt.state, "Attempt live timings recovered: 1 sent."));
}

#[test]
fn the_dry_run_wording_for_an_empty_log_and_for_a_block() {
    let dir = tempfile::tempdir().unwrap();
    let fake = Fake::start(|_, _| (200, r#"{"accepted_through_seq":null,"stored":0,"unchanged":0,"skipped":0,"unknown_attempt_refs":null,"dry_run":true}"#.into()));
    let mut rt = opened(dir.path(), &fake, 0);
    with(&mut rt, |a| a.live.key.replace_text(SECRET));
    rt.update(|a, _| crate::attempt_live::dry_run(a));
    frames_until(&mut rt, |a| !a.live.dry_running);
    rt.frame(0.05);
    assert_eq!(element_label(&rt, "attempt-dry-result").as_deref(), Some("Dry run: Attempt accepted the key. Nothing logged yet."));
    assert_eq!(fake.log()[0].body["events"], json!([]));

    for (code, want) in [
        (403u16, "Dry run: blocked before reaching Attempt (Cloudflare or a network filter)."),
        (503, "Dry run: blocked or unavailable before reaching Attempt. Try again in a minute."),
    ] {
        let fake = Fake::start(move |_, _| (code, PAGE.into()));
        let dir = tempfile::tempdir().unwrap();
        let mut rt = opened(dir.path(), &fake, 1);
        with(&mut rt, |a| a.live.key.replace_text(SECRET));
        rt.update(|a, _| crate::attempt_live::dry_run(a));
        frames_until(&mut rt, |a| !a.live.dry_running);
        rt.frame(0.05);
        assert_eq!(element_label(&rt, "attempt-dry-result").as_deref(), Some(want));
        no_page(&rt);
    }
    // Attempt's own 403 on the dry run is about the key.
    let fake = Fake::start(|_, _| (403, r#"{"error":{"code":"wrong_meet","message":"x"}}"#.into()));
    let mut rt = opened(dir.path(), &fake, 1);
    with(&mut rt, |a| a.live.key.replace_text(SECRET));
    rt.update(|a, _| crate::attempt_live::dry_run(a));
    frames_until(&mut rt, |a| !a.live.dry_running);
    rt.frame(0.05);
    assert_eq!(element_label(&rt, "attempt-dry-result").as_deref(), Some("Dry run: this key is for another meet."));
}
