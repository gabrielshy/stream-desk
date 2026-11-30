//! A tiny scripted CouchDB on 127.0.0.1 for the tests. Records every request's method, path and
//! Authorization header. `_changes` answers are chunked: headers at once, a "\n" heartbeat every
//! `heartbeat` ms, then the next scripted step pushed by the test.
//!
//! [`Mock::start_public`] behaves like the real public copy: the database is `<MEET>_readonly`,
//! any request carrying an Authorization header gets 401 (as LiftingCast's does, even for an empty
//! password), and the main database `<MEET>` answers 401 to everything. `/api/meets` serves the
//! list set with [`Mock::set_meets`].

#![allow(dead_code)]

use std::collections::VecDeque;
use std::io::{Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

pub const MEET: &str = "mtestmeet01";
pub const PASSWORD: &str = "hunter2-SECRET-pw";

#[derive(Clone, Debug)]
pub struct Req {
    pub method: String,
    pub path: String,
    pub auth: Option<String>,
}

pub enum Step {
    Respond(Value),
    /// Close the connection mid-response.
    Drop,
}

#[derive(Default)]
struct State {
    requests: Vec<Req>,
    info: Value,
    rows: Vec<Value>,
    changes: VecDeque<Step>,
    /// When set, every request gets this status.
    fail_status: Option<u16>,
    /// The database path segment: `MEET`, or `MEET_readonly` in public mode.
    db: String,
    public: bool,
    meets: Value,
}

pub struct Mock {
    pub url: String,
    shared: Arc<(Mutex<State>, Condvar)>,
}

impl Mock {
    pub fn start(update_seq: Value, docs: Vec<Value>) -> Mock {
        let rows = docs.into_iter().map(|d| json!({"id": d.get("_id"), "key": d.get("_id"), "value": {}, "doc": d})).collect();
        Mock::start_rows(update_seq, rows)
    }

    /// Like the real public read-only copy (see the module docs).
    pub fn start_public(update_seq: Value, docs: Vec<Value>) -> Mock {
        let rows = docs.into_iter().map(|d| json!({"id": d.get("_id"), "key": d.get("_id"), "value": {}, "doc": d})).collect();
        Mock::start_with(update_seq, rows, true)
    }

    pub fn start_rows(update_seq: Value, rows: Vec<Value>) -> Mock {
        Mock::start_with(update_seq, rows, false)
    }

    fn start_with(update_seq: Value, rows: Vec<Value>, public: bool) -> Mock {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let db = if public { format!("{MEET}_readonly") } else { MEET.to_owned() };
        let info = json!({"db_name": db, "update_seq": update_seq});
        let state = State { info, rows, db, public, meets: json!({"docs": []}), ..State::default() };
        let shared = Arc::new((Mutex::new(state), Condvar::new()));
        let s2 = shared.clone();
        thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let s3 = s2.clone();
                thread::spawn(move || handle(stream, s3));
            }
        });
        Mock { url, shared }
    }

    pub fn set_meets(&self, body: Value) {
        self.shared.0.lock().unwrap().meets = body;
    }

    pub fn fail_with(&self, status: u16) {
        self.shared.0.lock().unwrap().fail_status = Some(status);
    }

    pub fn push(&self, step: Step) {
        self.shared.0.lock().unwrap().changes.push_back(step);
        self.shared.1.notify_all();
    }

    pub fn push_changes(&self, last_seq: &str, results: Vec<Value>) {
        self.push(Step::Respond(json!({"results": results, "last_seq": last_seq, "pending": 0})));
    }

    pub fn requests(&self) -> Vec<Req> {
        self.shared.0.lock().unwrap().requests.clone()
    }

    /// The `since` values of all `_changes` requests so far.
    pub fn since_values(&self) -> Vec<String> {
        self.requests()
            .iter()
            .filter(|r| r.path.contains("/_changes"))
            .filter_map(|r| query_param(&r.path, "since"))
            .collect()
    }

    pub fn count(&self, needle: &str) -> usize {
        self.requests().iter().filter(|r| r.path.contains(needle)).count()
    }
}

pub fn query_param(path: &str, key: &str) -> Option<String> {
    let q = path.split_once('?')?.1;
    q.split('&').find_map(|kv| {
        let (k, v) = kv.split_once('=')?;
        (k == key).then(|| v.to_owned())
    })
}

fn handle(mut stream: TcpStream, shared: Arc<(Mutex<State>, Condvar)>) {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 4096];
    while !buf.windows(4).any(|w| w == b"\r\n\r\n") {
        match stream.read(&mut chunk) {
            Ok(0) | Err(_) => return,
            Ok(n) => buf.extend_from_slice(&chunk[..n]),
        }
    }
    let head = String::from_utf8_lossy(&buf).into_owned();
    let mut lines = head.split("\r\n");
    let mut first = lines.next().unwrap_or("").split(' ');
    let method = first.next().unwrap_or("").to_owned();
    let path = first.next().unwrap_or("").to_owned();
    let auth = lines
        .filter_map(|l| l.split_once(':'))
        .find(|(k, _)| k.eq_ignore_ascii_case("authorization"))
        .map(|(_, v)| v.trim().to_owned());

    let (lock, cvar) = &*shared;
    let has_auth = auth.is_some();
    let (fail, db, public) = {
        let mut st = lock.lock().unwrap();
        st.requests.push(Req { method: method.clone(), path: path.clone(), auth });
        (st.fail_status, format!("/{}", st.db), st.public)
    };
    if let Some(code) = fail {
        return respond(&mut stream, code, &json!({"error": "nope", "reason": "scripted"}));
    }
    if method != "GET" {
        return respond(&mut stream, 405, &json!({"error": "method_not_allowed"}));
    }
    if path == "/api/meets" {
        let meets = lock.lock().unwrap().meets.clone();
        return respond(&mut stream, 200, &meets);
    }
    let main_db = format!("/{MEET}");
    let on_main = path == main_db || path.starts_with(&format!("{main_db}/")) || path.starts_with(&format!("{main_db}?"));
    if public && (has_auth || on_main) {
        return respond(&mut stream, 401, &json!({"error": "unauthorized", "reason": "You are not authorized to access this db."}));
    }
    if path == db || path == format!("{db}/") {
        let info = lock.lock().unwrap().info.clone();
        return respond(&mut stream, 200, &info);
    }
    if path.starts_with(&format!("{db}/_all_docs")) {
        let rows = lock.lock().unwrap().rows.clone();
        return respond(&mut stream, 200, &json!({"total_rows": rows.len(), "offset": 0, "rows": rows}));
    }
    if path.starts_with(&format!("{db}/_changes")) {
        let hb = query_param(&path, "heartbeat").and_then(|h| h.parse::<u64>().ok()).unwrap_or(30_000);
        let head = "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n";
        if stream.write_all(head.as_bytes()).is_err() {
            return;
        }
        let deadline = Instant::now() + Duration::from_secs(60);
        loop {
            let step = {
                let st = lock.lock().unwrap();
                let (mut st, _) = cvar.wait_timeout_while(st, Duration::from_millis(hb), |s| s.changes.is_empty()).unwrap();
                st.changes.pop_front()
            };
            match step {
                Some(Step::Respond(v)) => {
                    let body = format!("{v}\n");
                    let _ = stream.write_all(format!("{:x}\r\n{body}\r\n0\r\n\r\n", body.len()).as_bytes());
                    return;
                }
                Some(Step::Drop) => {
                    let _ = stream.shutdown(Shutdown::Both);
                    return;
                }
                None => {
                    if Instant::now() > deadline || stream.write_all(b"1\r\n\n\r\n").is_err() {
                        return;
                    }
                }
            }
        }
    }
    respond(&mut stream, 404, &json!({"error": "not_found"}))
}

fn respond(stream: &mut TcpStream, code: u16, body: &Value) {
    let body = body.to_string();
    let reason = match code {
        200 => "OK",
        401 => "Unauthorized",
        404 => "Not Found",
        _ => "Other",
    };
    let msg = format!(
        "HTTP/1.1 {code} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let _ = stream.write_all(msg.as_bytes());
    let _ = stream.flush();
}

/// Standard base64 of `user:password`, for checking the Authorization header.
pub fn basic(user: &str, pw: &str) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let input = format!("{user}:{pw}");
    let b = input.as_bytes();
    let mut out = String::new();
    for c in b.chunks(3) {
        let n = (u32::from(c[0]) << 16) | (u32::from(*c.get(1).unwrap_or(&0)) << 8) | u32::from(*c.get(2).unwrap_or(&0));
        out.push(char::from(T[(n >> 18) as usize & 63]));
        out.push(char::from(T[(n >> 12) as usize & 63]));
        out.push(if c.len() > 1 { char::from(T[(n >> 6) as usize & 63]) } else { '=' });
        out.push(if c.len() > 2 { char::from(T[n as usize & 63]) } else { '=' });
    }
    format!("Basic {out}")
}

// ---------------------------------------------------------------- document builders

pub fn platform(id: &str, name: &str, current: Option<&str>, clock: &str) -> Value {
    json!({"_id": id, "_rev": "1-x", "name": name, "barAndCollarsWeight": 25, "currentAttemptId": current,
           "clockState": clock, "clockTimerLength": 60000, "changes": []})
}

pub fn lifter(id: &str, name: &str, platform: &str, flight: &str, lot: u32) -> Value {
    json!({"_id": id, "_rev": "1-x", "name": name, "team": format!("{name} Team"), "platformId": platform,
           "session": 1, "flight": flight, "lot": lot, "changes": []})
}

/// Attempt `a<i>-<lifter>`; `number` is sent as given (string or number), `weight` as given.
pub fn attempt(lifter: &str, i: u32, lift: &str, number: Value, weight: Value, result: Option<&str>) -> Value {
    let mut v = json!({"_id": format!("a{i}-{lifter}"), "_rev": "1-x", "lifterId": lifter, "liftName": lift,
                       "attemptNumber": number, "weight": weight, "changes": []});
    if let Some(r) = result {
        v["result"] = json!(r);
    }
    v
}

pub fn referee(position: &str, platform: &str, decision: Option<&str>) -> Value {
    let cards = decision.map(|d| json!({"red": d == "bad", "blue": false, "yellow": false}));
    json!({"_id": format!("r{position}-{platform}"), "_rev": "1-x", "platformId": platform, "position": position,
           "cards": cards, "decision": decision, "changes": []})
}

pub fn change(seq: u64, doc: Value) -> Value {
    json!({"seq": seq.to_string(), "id": doc["_id"], "changes": [{"rev": "2-x"}], "doc": doc})
}
