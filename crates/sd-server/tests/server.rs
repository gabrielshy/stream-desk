use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use futures_util::StreamExt;
use sd_server::{Config, Error, Server, start};
use tokio_tungstenite::tungstenite::Message;

fn pack() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../theme-packs/demo")
}

fn server() -> Server {
    start(Config {
        root: pack(),
        port: 0,
    })
    .expect("start")
}

/// Raw HTTP/1.1 GET so the path is sent byte for byte (no client-side normalisation).
fn get(s: &Server, path: &str) -> (u16, String, Vec<u8>) {
    let mut c = TcpStream::connect(s.addr()).unwrap();
    c.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    write!(
        c,
        "GET {path} HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n"
    )
    .unwrap();
    let mut raw = Vec::new();
    c.read_to_end(&mut raw).unwrap();
    let split = raw
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .expect("headers");
    let head = String::from_utf8_lossy(&raw[..split]).to_string();
    let status = head.split_whitespace().nth(1).unwrap().parse().unwrap();
    (status, head.to_ascii_lowercase(), raw[split + 4..].to_vec())
}

async fn connect(
    s: &Server,
) -> impl StreamExt<Item = Result<Message, tokio_tungstenite::tungstenite::Error>> + Unpin + use<> {
    let (ws, _) = tokio_tungstenite::connect_async(format!("ws://{}/live", s.addr()))
        .await
        .unwrap();
    ws
}

async fn next_text<S>(ws: &mut S) -> String
where
    S: StreamExt<Item = Result<Message, tokio_tungstenite::tungstenite::Error>> + Unpin,
{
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

async fn wait_clients(s: &Server, n: usize) {
    let end = Instant::now() + Duration::from_secs(5);
    while s.clients() != n {
        assert!(
            Instant::now() < end,
            "clients() stuck at {}, wanted {n}",
            s.clients()
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[test]
fn binds_loopback_only() {
    let s = server();
    assert!(s.addr().ip().is_loopback());
    assert_eq!(s.addr().ip().to_string(), "127.0.0.1");
    assert_ne!(s.addr().port(), 0);
    assert_eq!(
        s.overlay_url(),
        format!(
            "http://127.0.0.1:{}/overlay/index.html#obs",
            s.addr().port()
        )
    );
}

#[test]
fn serves_pack_files_with_content_types() {
    let s = server();
    let (st, h, body) = get(&s, "/overlay/index.html");
    assert_eq!(st, 200);
    assert!(h.contains("content-type: text/html"), "{h}");
    assert!(h.contains("cache-control: no-store"), "{h}");
    let on_disk = std::fs::read(pack().join("overlay/index.html")).unwrap();
    assert!(on_disk.len() > 100_000);
    assert_eq!(body, on_disk);

    let (st, h, _) = get(&s, "/theme.json");
    assert_eq!(st, 200);
    assert!(h.contains("content-type: application/json"), "{h}");

    let (st, h, _) = get(&s, "/README.txt");
    assert_eq!(st, 200);
    assert!(h.contains("content-type: text/plain"), "{h}");

    let (st, h, _) = get(&s, "/");
    assert_eq!(st, 307);
    assert!(h.contains("location: /overlay/index.html"), "{h}");

    assert_eq!(get(&s, "/nope.html").0, 404);
}

#[test]
fn content_types_for_other_extensions() {
    let dir = std::env::temp_dir().join(format!("sd-server-ct-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let cases = [
        ("a.css", "text/css"),
        ("a.js", "text/javascript"),
        ("a.png", "image/png"),
        ("a.jpg", "image/jpeg"),
        ("a.svg", "image/svg+xml"),
        ("a.woff2", "font/woff2"),
    ];
    for (f, _) in cases {
        std::fs::write(dir.join(f), b"x").unwrap();
    }
    let s = start(Config {
        root: dir.clone(),
        port: 0,
    })
    .unwrap();
    for (f, ct) in cases {
        let (st, h, _) = get(&s, &format!("/{f}"));
        assert_eq!(st, 200);
        assert!(h.contains(&format!("content-type: {ct}")), "{f}: {h}");
    }
    drop(s);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn traversal_is_404() {
    // A secret file next to the root that traversal would reach.
    let base = std::env::temp_dir().join(format!("sd-server-trav-{}", std::process::id()));
    let root = base.join("root");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(root.join("ok.txt"), b"ok").unwrap();
    std::fs::write(base.join("secret.txt"), b"secret").unwrap();
    let s = start(Config {
        root: root.clone(),
        port: 0,
    })
    .unwrap();
    assert_eq!(get(&s, "/ok.txt").0, 200);
    for p in [
        "/../secret.txt",
        "/..%2fsecret.txt",
        "/%2e%2e/secret.txt",
        "/%2E%2E%2Fsecret.txt",
        "/a/../../secret.txt",
        "/..\\secret.txt",
        "/..%5csecret.txt",
        "/%5c%5cserver%5cshare%5cx",
        "/C:/Windows/win.ini",
        "/C%3A/Windows/win.ini",
        "/c:\\windows\\win.ini",
        "//etc/passwd",
        "/%00",
        "/ok.txt%00.png",
        "/%zz",
        "/%ff%fe",
    ] {
        let (st, _, body) = get(&s, p);
        assert_eq!(st, 404, "{p}");
        assert!(!String::from_utf8_lossy(&body).contains("secret"), "{p}");
    }
    drop(s);
    let _ = std::fs::remove_dir_all(base);
}

#[test]
fn set_root_switches_pack() {
    let dir = std::env::temp_dir().join(format!("sd-server-root-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("only-here.txt"), b"hi").unwrap();
    let s = server();
    assert_eq!(get(&s, "/only-here.txt").0, 404);
    s.set_root(dir.clone());
    assert_eq!(get(&s, "/only-here.txt").0, 200);
    drop(s);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn sponsor_logos_are_served_by_hash_name_only() {
    let base = std::env::temp_dir().join(format!("sd-server-logos-{}", std::process::id()));
    let logos = base.join("sponsor-logos");
    std::fs::create_dir_all(logos.join("abc.png")).unwrap(); // a folder of a good name
    std::fs::write(logos.join("0a1b2c.png"), b"\x89PNG\r\n\x1a\nnot-really").unwrap();
    std::fs::write(logos.join("Upper.png"), b"x").unwrap();
    std::fs::write(logos.join("0a1b2c.txt"), b"x").unwrap();
    std::fs::write(base.join("secret.png"), b"secret").unwrap();
    let s = server();
    // Before the app names the folder: nothing.
    assert_eq!(get(&s, "/sponsor-logo/0a1b2c.png").0, 404);
    s.set_sponsor_logo_dir(Some(logos.clone()));
    let (st, h, body) = get(&s, "/sponsor-logo/0a1b2c.png");
    assert_eq!(st, 200);
    assert!(h.contains("content-type: image/png"), "{h}");
    assert_eq!(body, b"\x89PNG\r\n\x1a\nnot-really");
    for p in [
        "/sponsor-logo/ffff.png",
        "/sponsor-logo/abc.png",
        "/sponsor-logo/Upper.png",
        "/sponsor-logo/0a1b2c.txt",
        "/sponsor-logo/0a1b2c",
        "/sponsor-logo/.png",
        "/sponsor-logo/",
        "/sponsor-logo/../secret.png",
        "/sponsor-logo/..%2fsecret.png",
        "/sponsor-logo/%2e%2e%2fsecret.png",
        "/sponsor-logo/..%5csecret.png",
        "/sponsor-logo/0a1b2c%2epng",
        "/sponsor-logo/0a1b2c.png%00",
        "/sponsor-logo/a/0a1b2c.png",
        "/sponsor-logo/C:%5cWindows%5cwin.png",
    ] {
        let (st, _, body) = get(&s, p);
        assert_eq!(st, 404, "{p}");
        assert!(!String::from_utf8_lossy(&body).contains("secret"), "{p}");
    }
    s.set_sponsor_logo_dir(None);
    assert_eq!(get(&s, "/sponsor-logo/0a1b2c.png").0, 404);
    drop(s);
    let _ = std::fs::remove_dir_all(base);
}

#[tokio::test]
async fn late_joiner_gets_sponsor_logos() {
    let s = server();
    let msg = r#"{"type":"sponsors","names":["A","B"],"logos":["/sponsor-logo/0a.png",null]}"#;
    s.send(msg);
    let mut c = connect(&s).await;
    assert_eq!(next_text(&mut c).await, msg);
}

#[tokio::test]
async fn websocket_receives_broadcasts() {
    let s = server();
    let mut a = connect(&s).await;
    let mut b = connect(&s).await;
    wait_clients(&s, 2).await;
    s.send(r#"{"type":"scene","id":"live"}"#);
    s.send("not json at all");
    assert_eq!(next_text(&mut a).await, r#"{"type":"scene","id":"live"}"#);
    assert_eq!(next_text(&mut b).await, r#"{"type":"scene","id":"live"}"#);
    assert_eq!(next_text(&mut a).await, "not json at all");
}

#[tokio::test]
async fn late_joiner_gets_last_per_type_in_order() {
    let s = server();
    s.send(r#"{"type":"state","n":1}"#);
    s.send(r#"{"type":"countdown","seconds":9}"#);
    s.send(r#"{"type":"scene","id":"break"}"#);
    s.send(r#"{"type":"graphics","visible":true}"#);
    s.send(r#"{"type":"sponsors","names":["A"]}"#);
    s.send(r#"{"type":"state","n":2}"#); // supersedes n:1
    s.send(r#"{"type":"scene","id":"live"}"#); // supersedes break
    s.send("garbage"); // never cached
    s.send(r#"{"no_type":1}"#); // never cached
    let mut c = connect(&s).await;
    let want = [
        r#"{"type":"sponsors","names":["A"]}"#,
        r#"{"type":"graphics","visible":true}"#,
        r#"{"type":"scene","id":"live"}"#,
        r#"{"type":"countdown","seconds":9}"#,
        r#"{"type":"state","n":2}"#,
    ];
    for w in want {
        assert_eq!(next_text(&mut c).await, w);
    }
    // Live traffic continues after the replay.
    s.send(r#"{"type":"state","n":3}"#);
    assert_eq!(next_text(&mut c).await, r#"{"type":"state","n":3}"#);
}

#[tokio::test]
async fn wipe_is_never_replayed_to_a_late_joiner() {
    let s = server();
    s.send(r#"{"type":"scene","id":"replay"}"#);
    // The wipe messages as `sd_core::contract::wipe` writes them.
    s.send(r#"{"phase":"cover","type":"wipe"}"#);
    s.send(r#"{"phase":"reveal","type":"wipe"}"#);
    s.send(r#"{"phase":"clear","type":"wipe"}"#);
    s.send(r#"{"phase":"cover","type":"wipe"}"#);
    let mut c = connect(&s).await;
    assert_eq!(next_text(&mut c).await, r#"{"type":"scene","id":"replay"}"#);
    // The next thing it hears is live traffic, not a cached wipe.
    s.send(r#"{"type":"scene","id":"live"}"#);
    assert_eq!(next_text(&mut c).await, r#"{"type":"scene","id":"live"}"#);
    // A client already connected does get the wipe.
    s.send(r#"{"phase":"reveal","type":"wipe"}"#);
    assert_eq!(next_text(&mut c).await, r#"{"phase":"reveal","type":"wipe"}"#);
}

#[tokio::test]
async fn clients_count_goes_up_and_down() {
    let s = server();
    assert_eq!(s.clients(), 0);
    let a = connect(&s).await;
    wait_clients(&s, 1).await;
    let b = connect(&s).await;
    wait_clients(&s, 2).await;
    drop(a);
    wait_clients(&s, 1).await;
    drop(b);
    wait_clients(&s, 0).await;
}

#[test]
fn second_start_on_same_port_reports_port_in_use() {
    let first = server();
    let port = first.addr().port();
    match start(Config { root: pack(), port }) {
        Err(Error::PortInUse(p)) => {
            assert_eq!(p, port);
            assert!(Error::PortInUse(p).to_string().contains("in use"));
        }
        Err(e) => panic!("wrong error: {e}"),
        Ok(_) => panic!("second start must fail"),
    }
}

#[test]
fn shutdown_frees_the_port() {
    let s = server();
    let port = s.addr().port();
    s.shutdown();
    let again = start(Config { root: pack(), port }).expect("port should be free after shutdown");
    assert_eq!(again.addr().port(), port);
}

#[tokio::test]
async fn shutdown_with_connected_client_frees_port() {
    let s = server();
    let port = s.addr().port();
    let mut c = connect(&s).await;
    wait_clients(&s, 1).await;
    s.shutdown();
    // The client sees the connection end.
    let end = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            match c.next().await {
                None | Some(Err(_)) | Some(Ok(Message::Close(_))) => break,
                _ => {}
            }
        }
    })
    .await;
    assert!(end.is_ok());
    start(Config { root: pack(), port }).expect("port free");
}

#[test]
fn malformed_requests_do_not_panic_or_kill_the_server() {
    let s = server();
    for raw in [
        &b"\x00\x01\x02garbage\r\n\r\n"[..],
        b"GET\r\n\r\n",
        b"GET /live HTTP/1.1\r\n\r\n",
        b"POST /x HTTP/1.1\r\nHost: x\r\n\r\n",
    ] {
        let mut c = TcpStream::connect(s.addr()).unwrap();
        c.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        let _ = c.write_all(raw);
        let mut sink = Vec::new();
        let _ = c.read_to_end(&mut sink);
    }
    assert_eq!(get(&s, "/theme.json").0, 200);
}
