use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use futures_util::{SinkExt, StreamExt};
use sd_server::{COMMENTARY_MAX_CLIENTS, Config, Server, start};
use tokio_tungstenite::tungstenite::{self, Message};

type Ws = tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

fn pack() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../theme-packs/demo")
}

/// A server with the commentary listener on an ephemeral port; returns its loopback address.
fn server() -> (Server, SocketAddr) {
    let s = start(Config { root: pack(), port: 0 }).expect("start");
    let bound = s.start_commentary(0).expect("start commentary");
    assert!(bound.ip().is_unspecified(), "{bound}");
    assert_ne!(bound.port(), 0);
    (s, SocketAddr::from(([127, 0, 0, 1], bound.port())))
}

/// Send raw bytes, read until the server closes. Returns (status, lower-case head, body).
fn raw(addr: SocketAddr, req: &[u8]) -> (u16, String, Vec<u8>) {
    let mut c = TcpStream::connect(addr).unwrap();
    c.set_read_timeout(Some(Duration::from_secs(15))).unwrap();
    let _ = c.write_all(req);
    let mut buf = Vec::new();
    let _ = c.read_to_end(&mut buf);
    let Some(split) = buf.windows(4).position(|w| w == b"\r\n\r\n") else {
        return (0, String::new(), buf);
    };
    let head = String::from_utf8_lossy(&buf[..split]).to_string();
    let status = head.split_whitespace().nth(1).and_then(|s| s.parse().ok()).unwrap_or(0);
    (status, head.to_ascii_lowercase(), buf[split + 4..].to_vec())
}

fn get(addr: SocketAddr, path: &str) -> (u16, String, Vec<u8>) {
    // No `Connection: close`: the listener must close on its own.
    raw(addr, format!("GET {path} HTTP/1.1\r\nHost: {addr}\r\n\r\n").as_bytes())
}

/// A WebSocket client, or the HTTP status of the refusal (`None` for other failures).
async fn ws(addr: SocketAddr, path: &str) -> Result<Ws, Option<u16>> {
    match tokio_tungstenite::connect_async(format!("ws://{addr}{path}")).await {
        Ok((w, _)) => Ok(w),
        Err(tungstenite::Error::Http(r)) => Err(Some(r.status().as_u16())),
        Err(_) => Err(None),
    }
}

async fn next_text(w: &mut Ws) -> String {
    loop {
        let m = tokio::time::timeout(Duration::from_secs(5), w.next())
            .await
            .expect("timed out")
            .expect("closed")
            .expect("ws error");
        if let Message::Text(t) = m {
            return t.to_string();
        }
    }
}

/// True once the server has ended the session.
async fn closed(w: &mut Ws) -> bool {
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            match w.next().await {
                None | Some(Err(_)) | Some(Ok(Message::Close(_))) => return,
                Some(Ok(_)) => {}
            }
        }
    })
    .await
    .is_ok()
}

async fn wait_for(what: &str, n: usize, f: impl Fn() -> usize) {
    let end = Instant::now() + Duration::from_secs(5);
    while f() != n {
        assert!(Instant::now() < end, "{what} stuck at {}, wanted {n}", f());
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[test]
fn page_is_served_with_strict_headers() {
    let (_s, addr) = server();
    let (st, h, body) = get(addr, "/");
    assert_eq!(st, 200, "{h}");
    assert!(h.contains("content-type: text/html; charset=utf-8"), "{h}");
    assert!(h.contains("cache-control: no-store"), "{h}");
    assert!(h.contains("connection: close"), "{h}");
    assert!(h.contains("x-content-type-options: nosniff"), "{h}");
    let csp = h.lines().find(|l| l.starts_with("content-security-policy:")).expect("csp");
    for want in ["default-src 'none'", "script-src 'unsafe-inline'", "style-src 'unsafe-inline'", "connect-src 'self'"] {
        assert!(csp.contains(want), "{csp}");
    }
    assert!(!csp.contains("http:") && !csp.contains('*'), "{csp}");
    let page = std::fs::read(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("assets/commentary.html")).unwrap();
    assert_eq!(body, page);
    // A hostile Host is not echoed into the policy.
    let (st, h, _) = raw(addr, b"GET / HTTP/1.1\r\nHost: a;b'\r\n\r\n");
    assert_eq!(st, 200);
    let csp = h.lines().find(|l| l.starts_with("content-security-policy:")).expect("csp");
    assert!(!csp.contains("a;b"), "{csp}");
}

#[test]
fn everything_else_is_404() {
    let (s, addr) = server();
    s.set_deck_state(r#"{"deck":1}"#.into());
    let host = format!("Host: 127.0.0.1:{}\r\n", addr.port());
    for path in [
        "/live", "/deck/state", "/deck/ws", "/deck/cmd", "/overlay/index.html", "/theme.json", "/README.txt",
        "/../", "/../theme.json", "/..%2ftheme.json", "/%2e%2e/", "//", "/feed/", "/feed/x", "/index.html",
        "/%00", "/%ff",
    ] {
        let (st, _, body) = raw(addr, format!("GET {path} HTTP/1.1\r\n{host}\r\n").as_bytes());
        assert_eq!(st, 404, "{path}");
        assert!(!String::from_utf8_lossy(&body).contains("deck"), "{path}");
    }
    for req in ["POST / HTTP/1.1\r\n", "PUT /feed HTTP/1.1\r\n", "POST /deck/cmd HTTP/1.1\r\n", "DELETE / HTTP/1.1\r\n"] {
        let (st, _, _) = raw(addr, format!("{req}{host}Content-Length: 2\r\n\r\n{{}}").as_bytes());
        assert_eq!(st, 404, "{req}");
    }
    assert_eq!(s.try_recv_deck(), None, "nothing reached the deck inbox");
    // A query string is not a path: still the page.
    assert_eq!(get(addr, "/?x=1/../live").0, 200);
}

#[tokio::test]
async fn live_and_deck_websockets_are_refused() {
    let (_s, addr) = server();
    for (path, status) in [("/live", 404), ("/deck/ws", 404), ("/", 200)] {
        assert_eq!(ws(addr, path).await.err(), Some(Some(status)), "{path} must not upgrade");
    }
}

#[tokio::test]
async fn feed_gets_broadcasts_and_the_replay() {
    let (s, addr) = server();
    s.send(r#"{"type":"sponsors","names":["A"]}"#);
    s.send(r#"{"type":"scene","id":"break"}"#);
    s.send(r#"{"type":"countdown","seconds":300}"#);
    s.send(r#"{"type":"state","n":1}"#);
    let mut a = ws(addr, "/feed").await.unwrap();
    for want in [
        r#"{"type":"sponsors","names":["A"]}"#,
        r#"{"type":"scene","id":"break"}"#,
        r#"{"type":"countdown","seconds":300}"#,
        r#"{"type":"state","n":1}"#,
    ] {
        assert_eq!(next_text(&mut a).await, want);
    }
    wait_for("commentary_clients", 1, || s.commentary_clients()).await;
    assert_eq!(s.clients(), 0, "overlay count is separate");
    s.send(r#"{"type":"state","n":2}"#);
    s.send("not json");
    assert_eq!(next_text(&mut a).await, r#"{"type":"state","n":2}"#);
    assert_eq!(next_text(&mut a).await, "not json");
    drop(a);
    wait_for("commentary_clients", 0, || s.commentary_clients()).await;
}

#[tokio::test]
async fn client_frames_are_ignored_and_big_ones_close() {
    let (s, addr) = server();
    let mut a = ws(addr, "/feed").await.unwrap();
    wait_for("commentary_clients", 1, || s.commentary_clients()).await;
    a.send(Message::Text("hello".into())).await.unwrap();
    a.send(Message::Text(r#"{"type":"state","n":99}"#.into())).await.unwrap();
    a.send(Message::Binary(vec![0u8; 1000].into())).await.unwrap();
    a.send(Message::Text("x".repeat(1024).into())).await.unwrap();
    s.send(r#"{"type":"scene","id":"live"}"#);
    assert_eq!(next_text(&mut a).await, r#"{"type":"scene","id":"live"}"#);
    // Nothing a client sent was relayed or cached.
    let mut b = ws(addr, "/feed").await.unwrap();
    assert_eq!(next_text(&mut b).await, r#"{"type":"scene","id":"live"}"#);
    assert_eq!(s.try_recv_deck(), None);
    a.send(Message::Text("x".repeat(1025).into())).await.unwrap();
    assert!(closed(&mut a).await, "an over-1KB frame closes the socket");
    wait_for("commentary_clients", 1, || s.commentary_clients()).await;
    s.send(r#"{"type":"scene","id":"break"}"#);
    assert_eq!(next_text(&mut b).await, r#"{"type":"scene","id":"break"}"#);
}

#[tokio::test]
async fn thirteenth_client_gets_503() {
    let (s, addr) = server();
    let mut held = Vec::new();
    for _ in 0..COMMENTARY_MAX_CLIENTS {
        held.push(ws(addr, "/feed").await.unwrap());
    }
    wait_for("commentary_clients", COMMENTARY_MAX_CLIENTS, || s.commentary_clients()).await;
    assert_eq!(ws(addr, "/feed").await.err(), Some(Some(503)), "13th client must be refused");
    assert_eq!(s.commentary_clients(), COMMENTARY_MAX_CLIENTS);
    // The page still loads, and a freed slot can be reused.
    assert_eq!(get(addr, "/").0, 200);
    drop(held.pop());
    wait_for("commentary_clients", COMMENTARY_MAX_CLIENTS - 1, || s.commentary_clients()).await;
    held.push(ws(addr, "/feed").await.expect("slot reused"));
    s.send(r#"{"type":"scene","id":"live"}"#);
    for w in &mut held {
        assert_eq!(next_text(w).await, r#"{"type":"scene","id":"live"}"#);
    }
}

#[tokio::test]
async fn foreign_origin_is_refused() {
    let (_s, addr) = server();
    let key = "dGhlIHNhbXBsZSBub25jZQ==";
    let req = |origin: &str| {
        format!(
            "GET /feed HTTP/1.1\r\nHost: {addr}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n\
             Sec-WebSocket-Version: 13\r\nSec-WebSocket-Key: {key}\r\nOrigin: {origin}\r\n\r\n"
        )
    };
    let (st, _, _) = raw(addr, req("http://evil.example").as_bytes());
    assert_eq!(st, 403);
    // Same origin is accepted (read only the head: the socket stays open after 101).
    let mut c = TcpStream::connect(addr).unwrap();
    c.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    c.write_all(req(&format!("http://{addr}")).as_bytes()).unwrap();
    let mut buf = [0u8; 12];
    c.read_exact(&mut buf).unwrap();
    assert_eq!(&buf, b"HTTP/1.1 101");
}

#[test]
fn port_is_closed_when_not_started_and_after_stop() {
    let free = TcpListener::bind("0.0.0.0:0").unwrap().local_addr().unwrap().port();
    let s = start(Config { root: pack(), port: 0 }).unwrap();
    assert_eq!(s.commentary_addr(), None);
    assert_eq!(s.commentary_clients(), 0);
    assert!(TcpStream::connect(("127.0.0.1", free)).is_err(), "nothing listens before start");
    let bound = s.start_commentary(free).expect("start on a chosen port");
    assert_eq!(s.commentary_addr(), Some(bound));
    let addr = SocketAddr::from(([127, 0, 0, 1], free));
    assert_eq!(get(addr, "/").0, 200);
    s.stop_commentary();
    assert_eq!(s.commentary_addr(), None);
    assert!(TcpStream::connect(addr).is_err(), "closed after stop");
    s.stop_commentary(); // no-op when off
    // Restart on the same port works; so does restarting while running.
    s.start_commentary(free).expect("restart");
    s.start_commentary(free).expect("restart while running");
    assert_eq!(get(addr, "/").0, 200);
    drop(s);
    assert!(TcpStream::connect(addr).is_err(), "closed after the server is dropped");
}

#[tokio::test]
async fn stop_disconnects_feed_clients() {
    let (s, addr) = server();
    let mut a = ws(addr, "/feed").await.unwrap();
    wait_for("commentary_clients", 1, || s.commentary_clients()).await;
    s.stop_commentary();
    assert!(closed(&mut a).await);
    assert_eq!(s.commentary_clients(), 0);
}

#[test]
fn oversized_and_malformed_requests_are_cut_off() {
    let (_s, addr) = server();
    let big = format!("GET / HTTP/1.1\r\nHost: x\r\nX-Pad: {}\r\n\r\n", "a".repeat(9000));
    assert_ne!(raw(addr, big.as_bytes()).0, 200, "head over 8 KB");
    let long_path = format!("GET /{} HTTP/1.1\r\nHost: x\r\n\r\n", "a".repeat(9000));
    assert_ne!(raw(addr, long_path.as_bytes()).0, 200, "request line over 8 KB");
    for req in [
        &b"\x00\x01\x02garbage\r\n\r\n"[..],
        b"GET\r\n\r\n",
        b"GET /feed HTTP/1.1\r\n\r\n",
        b"GET /feed HTTP/1.1\r\nHost: x\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n\r\n",
        b"\xff\xfe\xfd\r\n\r\n",
    ] {
        let (st, _, _) = raw(addr, req);
        assert_ne!(st, 200);
    }
    assert_eq!(get(addr, "/").0, 200, "still serving");
}

#[test]
fn silent_and_slow_handshakes_time_out() {
    let (_s, addr) = server();
    let started = Instant::now();
    let mut silent = TcpStream::connect(addr).unwrap();
    let mut slow = TcpStream::connect(addr).unwrap();
    for c in [&silent, &slow] {
        c.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
    }
    // One byte every second never finishes the head before the deadline.
    let trickle = std::thread::spawn(move || {
        for b in b"GET / HTTP/1.1\r\nHost: x\r\n".iter().cycle().take(30) {
            if slow.write_all(&[*b]).is_err() {
                break;
            }
            std::thread::sleep(Duration::from_secs(1));
        }
        let mut buf = Vec::new();
        let _ = slow.read_to_end(&mut buf);
        buf
    });
    let mut buf = Vec::new();
    let _ = silent.read_to_end(&mut buf);
    let waited = started.elapsed();
    assert!(waited >= Duration::from_secs(9) && waited < Duration::from_secs(15), "{waited:?}");
    assert!(buf.is_empty() || !String::from_utf8_lossy(&buf).contains(" 200 "));
    let slow_buf = trickle.join().unwrap();
    assert!(!String::from_utf8_lossy(&slow_buf).contains(" 200 "));
    assert!(started.elapsed() < Duration::from_secs(25));
    assert_eq!(get(addr, "/").0, 200, "still serving");
}

/// Collect the replay a fresh client gets (it ends when nothing arrives for a moment).
async fn replay_of(addr: SocketAddr, path: &str) -> Vec<String> {
    let mut w = ws(addr, path).await.unwrap();
    let mut got = Vec::new();
    while let Ok(Some(Ok(m))) = tokio::time::timeout(Duration::from_millis(400), w.next()).await {
        if let Message::Text(t) = m {
            got.push(t.to_string());
        }
    }
    got
}

#[tokio::test]
async fn stale_and_event_replay_rules_on_both_listeners() {
    let (s, feed) = server();
    let live = s.addr();
    let event = r#"{"type":"event","meet":"M","flight":"A"}"#;
    let replay = r#"{"type":"replay","speed":0.5}"#;
    let stale = r#"{"type":"stale"}"#;
    s.send(r#"{"type":"scene","id":"live"}"#);
    s.send(r#"{"type":"state","n":1}"#);
    s.send(r#"{"type":"event","meet":"M","flight":"Z"}"#);
    s.send(event); // supersedes flight Z
    s.send(replay);
    s.send(stale);
    let want = vec![r#"{"type":"scene","id":"live"}"#, event, replay, stale];
    assert_eq!(replay_of(live, "/live").await, want);
    assert_eq!(replay_of(feed, "/feed").await, want);
    // A new state replaces the stale.
    s.send(r#"{"type":"state","n":2}"#);
    let want = vec![r#"{"type":"scene","id":"live"}"#, event, replay, r#"{"type":"state","n":2}"#];
    assert_eq!(replay_of(live, "/live").await, want);
    assert_eq!(replay_of(feed, "/feed").await, want);
    // Stale again, twice: still exactly one stale and no state.
    s.send(stale);
    s.send(stale);
    let want = vec![r#"{"type":"scene","id":"live"}"#, event, replay, stale];
    assert_eq!(replay_of(live, "/live").await, want);
    assert_eq!(replay_of(feed, "/feed").await, want);
}
