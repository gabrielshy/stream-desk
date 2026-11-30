use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use futures_util::{SinkExt, StreamExt};
use sd_server::{Config, DeckMessage, Server, start};
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;

fn server() -> Server {
    start(Config {
        root: PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../theme-packs/demo"),
        port: 0,
    })
    .expect("start")
}

/// Raw HTTP/1.1 request. `Host` defaults to the server's own address unless `headers` sets one.
fn raw(s: &Server, method: &str, path: &str, headers: &[(&str, &str)], body: &[u8]) -> (u16, String) {
    let mut c = TcpStream::connect(s.addr()).unwrap();
    c.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    let mut head = format!("{method} {path} HTTP/1.1\r\n");
    if !headers.iter().any(|(k, _)| k.eq_ignore_ascii_case("host")) {
        head += &format!("Host: 127.0.0.1:{}\r\n", s.addr().port());
    }
    for (k, v) in headers {
        head += &format!("{k}: {v}\r\n");
    }
    head += &format!("Content-Length: {}\r\nConnection: close\r\n\r\n", body.len());
    c.write_all(head.as_bytes()).unwrap();
    c.write_all(body).unwrap();
    let mut out = Vec::new();
    let _ = c.read_to_end(&mut out);
    let text = String::from_utf8_lossy(&out).to_string();
    let status = text.split_whitespace().nth(1).unwrap().parse().unwrap();
    let body = text.split("\r\n\r\n").nth(1).unwrap_or("").to_string();
    (status, body)
}

fn ws_handshake(s: &Server, headers: &[(&str, &str)]) -> u16 {
    let mut h = vec![
        ("Upgrade", "websocket"),
        ("Connection", "Upgrade"),
        ("Sec-WebSocket-Version", "13"),
        ("Sec-WebSocket-Key", "dGhlIHNhbXBsZSBub25jZQ=="),
    ];
    h.extend_from_slice(headers);
    raw(s, "GET", "/deck/ws", &h, b"").0
}

type Ws = tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

async fn connect(s: &Server) -> Ws {
    let req = format!("ws://127.0.0.1:{}/deck/ws", s.addr().port())
        .into_client_request()
        .unwrap();
    tokio_tungstenite::connect_async(req).await.unwrap().0
}

async fn next_text(ws: &mut Ws) -> String {
    loop {
        let m = tokio::time::timeout(Duration::from_secs(5), ws.next())
            .await
            .expect("timed out")
            .expect("closed")
            .expect("ws error");
        if let Message::Text(t) = m {
            return t.to_string();
        }
    }
}

async fn no_text(ws: &mut Ws) {
    assert!(
        tokio::time::timeout(Duration::from_millis(300), ws.next()).await.is_err(),
        "unexpected message"
    );
}

async fn wait_deck(s: &Server, n: usize) {
    let end = Instant::now() + Duration::from_secs(5);
    while s.deck_clients() != n {
        assert!(Instant::now() < end, "deck_clients() stuck at {}, wanted {n}", s.deck_clients());
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

async fn wait_msg(s: &Server) -> DeckMessage {
    let end = Instant::now() + Duration::from_secs(5);
    loop {
        if let Some(m) = s.try_recv_deck() {
            return m;
        }
        assert!(Instant::now() < end, "no deck message");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[tokio::test]
async fn state_on_connect_and_on_change() {
    let s = server();
    s.set_deck_state(r#"{"t":"state","n":1}"#.into());
    let mut a = connect(&s).await;
    assert_eq!(next_text(&mut a).await, r#"{"t":"state","n":1}"#);
    s.set_deck_state(r#"{"t":"state","n":2}"#.into());
    assert_eq!(next_text(&mut a).await, r#"{"t":"state","n":2}"#);
    let mut b = connect(&s).await;
    assert_eq!(next_text(&mut b).await, r#"{"t":"state","n":2}"#);
}

#[tokio::test]
async fn no_state_means_nothing_on_connect() {
    let s = server();
    let mut a = connect(&s).await;
    no_text(&mut a).await;
}

#[tokio::test]
async fn identical_state_is_not_resent() {
    let s = server();
    let mut a = connect(&s).await;
    wait_deck(&s, 1).await;
    s.set_deck_state("one".into());
    s.set_deck_state("one".into());
    s.set_deck_state("two".into());
    assert_eq!(next_text(&mut a).await, "one");
    assert_eq!(next_text(&mut a).await, "two");
    no_text(&mut a).await;
}

#[tokio::test]
async fn client_message_reaches_app_and_reply_goes_to_that_client_only() {
    let s = server();
    let mut a = connect(&s).await;
    let mut b = connect(&s).await;
    wait_deck(&s, 2).await;
    a.send(Message::Text("from-a".into())).await.unwrap();
    let m = wait_msg(&s).await;
    assert_eq!(m.text, "from-a");
    assert_ne!(m.client, 0);
    b.send(Message::Text("from-b".into())).await.unwrap();
    let m2 = wait_msg(&s).await;
    assert_eq!(m2.text, "from-b");
    assert_ne!(m2.client, m.client);

    s.deck_reply(m.client, "ack-a".into());
    assert_eq!(next_text(&mut a).await, "ack-a");
    no_text(&mut b).await;
    // Unknown client: silently nothing.
    s.deck_reply(9999, "x".into());
    s.deck_reply(0, "x".into());
    assert!(s.try_recv_deck().is_none());
}

#[tokio::test]
async fn oversized_and_binary_frames_are_ignored() {
    let s = server();
    let mut a = connect(&s).await;
    wait_deck(&s, 1).await;
    a.send(Message::Text("x".repeat(4097).into())).await.unwrap();
    a.send(Message::Binary(vec![1, 2, 3].into())).await.unwrap();
    a.send(Message::Text("x".repeat(4096).into())).await.unwrap();
    let m = wait_msg(&s).await;
    assert_eq!(m.text.len(), 4096);
    assert!(s.try_recv_deck().is_none());
}

#[test]
fn post_queues_and_answers_202() {
    let s = server();
    let (st, body) = raw(&s, "POST", "/deck/cmd", &[("Content-Type", "application/json")], br#"{"a":1}"#);
    assert_eq!(st, 202);
    assert!(body.contains(r#"{"ok":true}"#), "{body}");
    let m = s.try_recv_deck().expect("queued");
    assert_eq!(m, DeckMessage { client: 0, text: r#"{"a":1}"#.into() });
    assert!(s.try_recv_deck().is_none());
}

#[test]
fn post_over_4kb_is_413_and_not_queued() {
    let s = server();
    let ok = vec![b'x'; 4096];
    assert_eq!(raw(&s, "POST", "/deck/cmd", &[], &ok).0, 202);
    let big = vec![b'x'; 4097];
    assert_eq!(raw(&s, "POST", "/deck/cmd", &[], &big).0, 413);
    assert_eq!(s.try_recv_deck().unwrap().text.len(), 4096);
    assert!(s.try_recv_deck().is_none());
}

#[test]
fn post_queue_full_is_503_and_drains() {
    let s = server();
    for i in 0..64 {
        assert_eq!(raw(&s, "POST", "/deck/cmd", &[], format!("m{i}").as_bytes()).0, 202, "{i}");
    }
    for _ in 0..3 {
        assert_eq!(raw(&s, "POST", "/deck/cmd", &[], b"extra").0, 503);
    }
    for i in 0..64 {
        assert_eq!(s.try_recv_deck().unwrap().text, format!("m{i}"));
    }
    assert!(s.try_recv_deck().is_none());
    assert_eq!(raw(&s, "POST", "/deck/cmd", &[], b"again").0, 202);
}

#[tokio::test]
async fn ws_queue_overflow_drops_new_messages() {
    let s = server();
    let mut a = connect(&s).await;
    wait_deck(&s, 1).await;
    for i in 0..100 {
        a.send(Message::Text(format!("m{i}").into())).await.unwrap();
    }
    tokio::time::sleep(Duration::from_millis(500)).await;
    let mut got = Vec::new();
    while let Some(m) = s.try_recv_deck() {
        got.push(m.text);
    }
    assert_eq!(got.len(), 64);
    assert_eq!(got[0], "m0");
    // Still connected and usable afterwards.
    a.send(Message::Text("later".into())).await.unwrap();
    assert_eq!(wait_msg(&s).await.text, "later");
}

#[test]
fn state_endpoint() {
    let s = server();
    let (st, body) = raw(&s, "GET", "/deck/state", &[], b"");
    assert_eq!(st, 404);
    assert!(body.contains("\"ok\":false"), "{body}");
    s.set_deck_state(r#"{"t":"state","v":1}"#.into());
    let (st, body) = raw(&s, "GET", "/deck/state", &[], b"");
    assert_eq!(st, 200);
    assert_eq!(body, r#"{"t":"state","v":1}"#);
    // localhost is an accepted Host too.
    let host = format!("localhost:{}", s.addr().port());
    assert_eq!(raw(&s, "GET", "/deck/state", &[("Host", &host)], b"").0, 200);
}

#[test]
fn origin_is_rejected_on_all_endpoints() {
    let s = server();
    s.set_deck_state("x".into());
    for origin in ["http://evil.example", "null", "http://127.0.0.1:1"] {
        let h = [("Origin", origin)];
        assert_eq!(raw(&s, "GET", "/deck/state", &h, b"").0, 403, "{origin}");
        assert_eq!(raw(&s, "POST", "/deck/cmd", &h, b"{}").0, 403, "{origin}");
        assert_eq!(ws_handshake(&s, &h), 403, "{origin}");
    }
    assert!(s.try_recv_deck().is_none());
    assert_eq!(s.deck_clients(), 0);
    // The same handshake without Origin succeeds.
    assert_eq!(ws_handshake(&s, &[]), 101);
}

#[tokio::test]
async fn browser_style_websocket_with_origin_fails() {
    let s = server();
    let mut req = format!("ws://127.0.0.1:{}/deck/ws", s.addr().port())
        .into_client_request()
        .unwrap();
    req.headers_mut().insert("Origin", "http://evil.example".parse().unwrap());
    assert!(tokio_tungstenite::connect_async(req).await.is_err());
    assert_eq!(s.deck_clients(), 0);
}

#[test]
fn bad_host_is_rejected_on_all_endpoints() {
    let s = server();
    s.set_deck_state("x".into());
    let port = s.addr().port();
    let hosts = [
        "evil.example".to_string(),
        format!("evil.example:{port}"),
        "127.0.0.1".to_string(),
        "127.0.0.1:1".to_string(),
        format!("localhost.evil.example:{port}"),
        format!("127.0.0.1:{port}.evil.example"),
        format!("[::1]:{port}"),
        String::new(),
    ];
    for h in &hosts {
        let hdr = [("Host", h.as_str())];
        assert_eq!(raw(&s, "GET", "/deck/state", &hdr, b"").0, 403, "{h:?}");
        assert_eq!(raw(&s, "POST", "/deck/cmd", &hdr, b"{}").0, 403, "{h:?}");
        assert_eq!(ws_handshake(&s, &hdr), 403, "{h:?}");
    }
    assert!(s.try_recv_deck().is_none());
    let ok = format!("LOCALHOST:{port}");
    assert_eq!(raw(&s, "POST", "/deck/cmd", &[("Host", &ok)], b"{}").0, 202);
}

#[test]
fn get_is_never_a_command() {
    let s = server();
    for p in ["/deck/cmd", "/deck/cmd?cmd=panic", "/deck/cmd?t=cmd&id=a&cmd=replay"] {
        let (st, _) = raw(&s, "GET", p, &[], b"");
        assert_eq!(st, 405, "{p}");
    }
    assert_eq!(raw(&s, "POST", "/deck/state", &[], b"{}").0, 405);
    assert!(s.try_recv_deck().is_none());
}

#[tokio::test]
async fn deck_clients_goes_up_and_down() {
    let s = server();
    assert_eq!(s.deck_clients(), 0);
    let a = connect(&s).await;
    wait_deck(&s, 1).await;
    let b = connect(&s).await;
    wait_deck(&s, 2).await;
    assert_eq!(s.clients(), 0, "deck clients are not overlay clients");
    drop(a);
    wait_deck(&s, 1).await;
    drop(b);
    wait_deck(&s, 0).await;
}

#[tokio::test]
async fn dead_or_slow_client_does_not_block_or_leak() {
    let s = server();
    // A client that never reads.
    let mut idle = connect(&s).await;
    let mut live = connect(&s).await;
    wait_deck(&s, 2).await;
    let big = "y".repeat(50_000);
    for i in 0..400 {
        s.set_deck_state(format!("{i}{big}"));
        if i % 50 == 0 {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }
    // The server stayed responsive and replies to a stalled client never block the caller.
    for _ in 0..100 {
        s.deck_reply(1, big.clone());
    }
    let _ = &mut idle;
    // The reader still receives something recent (or was dropped for lagging, never hung).
    let r = tokio::time::timeout(Duration::from_secs(5), live.next()).await;
    assert!(r.is_ok());
    drop(idle);
    drop(live);
    wait_deck(&s, 0).await;
}
