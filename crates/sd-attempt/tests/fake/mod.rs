//! A tiny scripted MCP server on 127.0.0.1 for the tests. Every request is answered by a handler
//! the test gives; each connection runs on its own thread and is closed after one answer. Logs
//! every request's arrival time, HTTP method, path and JSON body, and the most requests open at
//! once.

#![allow(dead_code)]

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

pub enum Reply {
    /// 200 with a JSON body.
    Json(Value),
    /// 200 with the body framed as one SSE event (plus a comment line before it).
    Sse(Value),
    Status(u16, String),
    /// Waits, then answers.
    Slow(Duration, Box<Reply>),
    /// Announces the full length of this body, sends half of it, then closes.
    Truncated(Value),
}

#[derive(Clone, Debug)]
pub struct Logged {
    pub at: Instant,
    pub method: String,
    pub path: String,
    pub user_agent: String,
    pub body: Value,
}

impl Logged {
    pub fn tool(&self) -> String {
        self.body.pointer("/params/name").and_then(Value::as_str).unwrap_or("").to_owned()
    }

    pub fn arg(&self, key: &str) -> Option<String> {
        self.body.pointer(&format!("/params/arguments/{key}")).and_then(Value::as_str).map(str::to_owned)
    }
}

#[derive(Default)]
struct State {
    log: Vec<Logged>,
    open: usize,
    max_open: usize,
}

type Handler = dyn Fn(&Value, usize) -> Reply + Send + Sync;

pub struct Fake {
    pub url: String,
    state: Arc<Mutex<State>>,
}

impl Fake {
    /// `handler(request_body, request_index)` answers each request (index counts from 0).
    pub fn start(handler: impl Fn(&Value, usize) -> Reply + Send + Sync + 'static) -> Fake {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/api/mcp", listener.local_addr().unwrap());
        let state = Arc::new(Mutex::new(State::default()));
        let handler: Arc<Handler> = Arc::new(handler);
        let s2 = state.clone();
        thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(stream) = stream else { continue };
                let (state, handler) = (s2.clone(), handler.clone());
                thread::spawn(move || serve(stream, &state, &*handler));
            }
        });
        Fake { url, state }
    }

    pub fn log(&self) -> Vec<Logged> {
        self.state.lock().unwrap().log.clone()
    }

    pub fn requests(&self) -> usize {
        self.state.lock().unwrap().log.len()
    }

    pub fn max_open(&self) -> usize {
        self.state.lock().unwrap().max_open
    }
}

fn serve(stream: TcpStream, state: &Mutex<State>, handler: &Handler) {
    let mut reader = BufReader::new(stream.try_clone().unwrap());
    let mut line = String::new();
    if reader.read_line(&mut line).is_err() {
        return;
    }
    let mut parts = line.split_whitespace();
    let method = parts.next().unwrap_or("").to_owned();
    let path = parts.next().unwrap_or("").to_owned();
    let mut length = 0usize;
    let mut user_agent = String::new();
    loop {
        let mut h = String::new();
        if reader.read_line(&mut h).is_err() || h == "\r\n" || h.is_empty() {
            break;
        }
        let lower = h.to_ascii_lowercase();
        if let Some(v) = lower.strip_prefix("content-length:") {
            length = v.trim().parse().unwrap_or(0);
        }
        if lower.starts_with("user-agent:") {
            user_agent = h["user-agent:".len()..].trim().to_owned();
        }
    }
    let mut body = vec![0u8; length];
    let _ = reader.read_exact(&mut body);
    let body: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
    let index = {
        let mut s = state.lock().unwrap();
        s.log.push(Logged { at: Instant::now(), method, path, user_agent, body: body.clone() });
        s.open += 1;
        s.max_open = s.max_open.max(s.open);
        s.log.len() - 1
    };
    let reply = handler(&body, index);
    let mut stream = stream;
    write_reply(&mut stream, reply);
    state.lock().unwrap().open -= 1;
}

fn write_reply(stream: &mut TcpStream, reply: Reply) {
    let send = |stream: &mut TcpStream, status: u16, ctype: &str, body: &[u8], announce: usize| {
        let head = format!(
            "HTTP/1.1 {status} X\r\nContent-Type: {ctype}\r\nContent-Length: {announce}\r\nConnection: close\r\n\r\n"
        );
        let _ = stream.write_all(head.as_bytes());
        let _ = stream.write_all(body);
        let _ = stream.flush();
    };
    match reply {
        Reply::Json(v) => {
            let b = v.to_string();
            send(stream, 200, "application/json", b.as_bytes(), b.len());
        }
        Reply::Sse(v) => {
            let b = format!(": ping\n\nevent: message\ndata: {v}\n\n");
            send(stream, 200, "text/event-stream", b.as_bytes(), b.len());
        }
        Reply::Status(code, text) => send(stream, code, "text/plain", text.as_bytes(), text.len()),
        Reply::Slow(d, inner) => {
            thread::sleep(d);
            write_reply(stream, *inner);
            return;
        }
        Reply::Truncated(v) => {
            let b = v.to_string();
            send(stream, 200, "application/json", &b.as_bytes()[..b.len() / 2], b.len());
        }
    }
    let _ = stream.shutdown(std::net::Shutdown::Both);
}

// ---------------------------------------------------------------- answers

/// The request's JSON-RPC id.
pub fn id(req: &Value) -> Value {
    req.get("id").cloned().unwrap_or(Value::Null)
}

/// A successful tool answer carrying `sc` as structured content and as text.
pub fn ok(req: &Value, sc: Value) -> Value {
    json!({"jsonrpc":"2.0","id":id(req),"result":{"content":[{"type":"text","text":sc.to_string()}],"structuredContent":sc}})
}

/// A fixture envelope with the request's id.
pub fn envelope(req: &Value, mut fixture: Value) -> Value {
    fixture["id"] = id(req);
    fixture
}

pub fn fixture(name: &str) -> Value {
    let p = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests").join("fixtures").join(name);
    serde_json::from_str(&std::fs::read_to_string(&p).unwrap()).unwrap()
}

/// The structured content of a fixture envelope.
pub fn fixture_sc(name: &str) -> Value {
    fixture(name)["result"]["structuredContent"].clone()
}

pub fn not_found(req: &Value) -> Value {
    envelope(req, fixture("error_not_found.json"))
}

/// A fake archive: search answers by query text (pages by cursor), records by slug. Unknown
/// queries find nobody, unknown slugs are not found. Queries ignore case, as the server's do.
#[derive(Clone, Default)]
pub struct Archive {
    pub searches: BTreeMap<String, Vec<Value>>,
    pub records: BTreeMap<String, Value>,
}

impl Archive {
    /// One page per element; page `i` is reached with cursor `"p{i}"`.
    pub fn search(mut self, q: &str, pages: Vec<Value>) -> Archive {
        let n = pages.len();
        let pages = pages
            .into_iter()
            .enumerate()
            .map(|(i, mut p)| {
                p["next_cursor"] = if i + 1 < n { json!(format!("p{}", i + 1)) } else { Value::Null };
                p
            })
            .collect();
        self.searches.insert(q.to_lowercase(), pages);
        self
    }

    pub fn record(mut self, sc: Value) -> Archive {
        let slug = sc["slug"].as_str().unwrap().to_owned();
        self.records.insert(slug, sc);
        self
    }

    pub fn answer(&self, req: &Value) -> Reply {
        let args = &req["params"]["arguments"];
        match req["params"]["name"].as_str().unwrap_or("") {
            "search_lifters" => {
                let q = args["q"].as_str().unwrap_or("");
                let page = args["cursor"].as_str().and_then(|c| c.strip_prefix('p')).and_then(|n| n.parse().ok()).unwrap_or(0usize);
                let sc = self
                    .searches
                    .get(&q.to_lowercase())
                    .and_then(|pages| pages.get(page).cloned())
                    .unwrap_or_else(|| json!({"matched":0,"next_cursor":null,"items":[],"attribution":"test credit"}));
                Reply::Json(ok(req, sc))
            }
            "get_lifter" => match self.records.get(args["slug"].as_str().unwrap_or("")) {
                Some(sc) => Reply::Json(ok(req, sc.clone())),
                None => Reply::Json(not_found(req)),
            },
            _ => Reply::Json(envelope(req, fixture("error_unknown_tool.json"))),
        }
    }
}

/// A search page of these hits (no cursor; [`Archive::search`] sets it).
pub fn page(items: Vec<Value>) -> Value {
    json!({"matched": items.len(), "next_cursor": null, "items": items, "attribution": "test credit"})
}

/// A search hit.
pub fn hit(name: &str, slug: &str, sex: &str, class: &str, equipment: &str, best_total: f64) -> Value {
    json!({"name": name, "slug": slug, "url": format!("https://www.attemptpl.com/athletes/{slug}"), "sex": sex,
        "weight_class": class, "equipment": equipment, "best_total_kg": best_total, "best_dots": 400.0,
        "meet_count": 4, "country": "USA", "region": "TX"})
}

/// A `get_lifter` record with one bests entry.
pub fn record(name: &str, slug: &str, sex: &str, class: &str, fed: &str, last: &str, bests: [f64; 4]) -> Value {
    json!({"name": name, "slug": slug, "url": format!("https://www.attemptpl.com/athletes/{slug}"), "sex": sex,
        "country": "USA", "region": "TX", "weight_class": class, "equipment": "Raw", "federation": fed,
        "meet_count": 4, "best_total_kg": bests[3], "best_dots": 400.0,
        "bests": [{"equipment": "Raw", "meets": 4, "squat_kg": bests[0], "bench_kg": bests[1], "deadlift_kg": bests[2],
                   "total_kg": bests[3], "total_meet": "Spring Open", "total_date": last, "dots": 400.0}],
        "last_meet": {"name": "Spring Open", "date": last, "federation": fed, "total_kg": bests[3], "place": "1"},
        "upcoming_meet": null, "on_attempt": false, "attribution": "test credit"})
}
