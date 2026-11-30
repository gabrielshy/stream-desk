//! The optional commentator listener: a read-only page and its feed for a tablet or laptop on the
//! venue network. Bound to 0.0.0.0, OFF unless the app starts it. Serves exactly `GET /` (the
//! embedded page) and `GET /feed` (a WebSocket with the same messages and replay as `/live`);
//! everything else is 404. Nothing a client sends is acted on.

use std::net::{Ipv4Addr, SocketAddr, TcpListener as StdListener};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread::JoinHandle;
use std::time::Duration;

use axum::Router;
use axum::extract::State;
use axum::extract::ws::rejection::WebSocketUpgradeRejection;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use tokio::sync::{broadcast, oneshot};
use tokio::time::Instant;

use crate::guarded::Guarded;
use crate::{App, Error, write};

/// The port the app uses for the commentary listener.
pub const PORT: u16 = 4780;
/// Feed clients at once; one more gets 503.
pub const MAX_CLIENTS: usize = 12;
/// Largest frame or message a feed client may send (it is discarded); bigger closes the socket.
pub const MAX_FRAME: usize = 1024;
/// Feed clients are pinged this often...
const PING_EVERY: Duration = Duration::from_secs(15);
/// ...and dropped after this long without any frame from them (browsers answer pings).
const IDLE_LIMIT: Duration = Duration::from_secs(45);

const PAGE: &str = include_str!("../assets/commentary.html");

struct Feed {
    app: Arc<App>,
    clients: AtomicUsize,
}

pub struct Listener {
    addr: SocketAddr,
    feed: Arc<Feed>,
    stop: Option<oneshot::Sender<()>>,
    thread: Option<JoinHandle<()>>,
}

/// Bind 0.0.0.0:`port` and serve on a background thread. Returns once bound.
pub fn start(app: Arc<App>, port: u16) -> Result<Listener, Error> {
    let listener = StdListener::bind((Ipv4Addr::UNSPECIFIED, port)).map_err(|e| {
        if e.kind() == std::io::ErrorKind::AddrInUse {
            Error::PortInUse(port)
        } else {
            Error::Io(e)
        }
    })?;
    listener.set_nonblocking(true).map_err(Error::Io)?;
    let addr = listener.local_addr().map_err(Error::Io)?;
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .enable_all()
        .build()
        .map_err(Error::Io)?;
    let feed = Arc::new(Feed {
        app,
        clients: AtomicUsize::new(0),
    });
    let router = Router::new()
        .route("/", get(page))
        .route("/feed", get(feed_ws))
        .fallback(not_found)
        .method_not_allowed_fallback(not_found)
        .layer(axum::middleware::map_response(close_after))
        .with_state(feed.clone());
    let (stop, stopped) = oneshot::channel::<()>();
    let thread = std::thread::Builder::new()
        .name("sd-commentary".into())
        .spawn(move || {
            rt.block_on(async move {
                let Ok(listener) = tokio::net::TcpListener::from_std(listener) else {
                    return;
                };
                tokio::select! {
                    _ = axum::serve(Guarded::new(listener), router) => {}
                    _ = stopped => {}
                }
            });
            // Dropping the runtime cancels every connection task.
            rt.shutdown_timeout(Duration::from_secs(2));
        })
        .map_err(Error::Io)?;
    Ok(Listener {
        addr,
        feed,
        stop: Some(stop),
        thread: Some(thread),
    })
}

impl Listener {
    pub fn addr(&self) -> SocketAddr {
        self.addr
    }

    pub fn clients(&self) -> usize {
        self.feed.clients.load(Ordering::SeqCst)
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        if let Some(s) = self.stop.take() {
            let _ = s.send(());
        }
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// Plain HTTP responses end the connection, so the request-head limits of [`Guarded`] apply to
/// every request on this port.
async fn close_after(mut r: Response) -> Response {
    if r.status() != StatusCode::SWITCHING_PROTOCOLS {
        r.headers_mut()
            .insert(header::CONNECTION, HeaderValue::from_static("close"));
    }
    r
}

async fn not_found() -> Response {
    (
        StatusCode::NOT_FOUND,
        [(header::CONTENT_TYPE, "text/plain; charset=utf-8")],
        "not found",
    )
        .into_response()
}

/// The `Host` the client used, when it is a plain host[:port] that is safe to echo in a header.
fn safe_host(headers: &HeaderMap) -> Option<&str> {
    let h = headers.get(header::HOST)?.to_str().ok()?;
    let ok = !h.is_empty()
        && h.len() <= 255
        && h.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b':' | b'-' | b'[' | b']'));
    ok.then_some(h)
}

async fn page(headers: HeaderMap) -> Response {
    // `'self'` covers same-origin ws:// in current browsers; older Safari needs it spelled out.
    let connect = match safe_host(&headers) {
        Some(h) => format!("'self' ws://{h}"),
        None => "'self'".to_string(),
    };
    let csp = format!(
        "default-src 'none'; style-src 'unsafe-inline'; script-src 'unsafe-inline'; \
         connect-src {connect}; img-src 'none'; font-src 'none'; base-uri 'none'; \
         form-action 'none'; frame-ancestors 'none'"
    );
    let Ok(csp) = HeaderValue::from_str(&csp) else {
        return not_found().await;
    };
    (
        StatusCode::OK,
        [
            (header::CONTENT_TYPE, HeaderValue::from_static("text/html; charset=utf-8")),
            (header::CACHE_CONTROL, HeaderValue::from_static("no-store")),
            (header::CONTENT_SECURITY_POLICY, csp),
            (header::X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff")),
            (header::REFERRER_POLICY, HeaderValue::from_static("no-referrer")),
            (header::X_FRAME_OPTIONS, HeaderValue::from_static("DENY")),
        ],
        PAGE,
    )
        .into_response()
}

/// A browser handshake must come from this page: its `Origin` must name the host it connected to.
fn origin_ok(headers: &HeaderMap) -> bool {
    let Some(origin) = headers.get(header::ORIGIN) else {
        return true;
    };
    let (Ok(origin), Some(host)) = (origin.to_str(), safe_host(headers)) else {
        return false;
    };
    let origin = origin.to_ascii_lowercase();
    let host = host.to_ascii_lowercase();
    origin == format!("http://{host}") || origin == format!("https://{host}")
}

struct Count(Arc<Feed>);

impl Drop for Count {
    fn drop(&mut self) {
        self.0.clients.fetch_sub(1, Ordering::SeqCst);
    }
}

async fn feed_ws(
    State(feed): State<Arc<Feed>>,
    headers: HeaderMap,
    upgrade: Result<WebSocketUpgrade, WebSocketUpgradeRejection>,
) -> Response {
    if !origin_ok(&headers) {
        return (StatusCode::FORBIDDEN, "forbidden origin").into_response();
    }
    let upgrade = match upgrade {
        Ok(u) => u,
        Err(e) => return e.into_response(),
    };
    // Counted from the moment of upgrade, so the cap holds against a burst of handshakes.
    if feed.clients.fetch_add(1, Ordering::SeqCst) >= MAX_CLIENTS {
        feed.clients.fetch_sub(1, Ordering::SeqCst);
        return (StatusCode::SERVICE_UNAVAILABLE, "too many clients").into_response();
    }
    let count = Count(feed.clone());
    upgrade
        .max_message_size(MAX_FRAME)
        .max_frame_size(MAX_FRAME)
        .on_upgrade(move |sock| client(sock, feed, count))
}

async fn client(mut sock: WebSocket, feed: Arc<Feed>, _count: Count) {
    let (replay, mut rx) = feed.app.hub.join();
    for m in replay {
        if !write(&mut sock, m).await {
            return;
        }
    }
    let mut ping = tokio::time::interval_at(Instant::now() + PING_EVERY, PING_EVERY);
    let mut heard = Instant::now();
    loop {
        tokio::select! {
            m = rx.recv() => match m {
                Ok(text) => {
                    if !write(&mut sock, text).await {
                        return;
                    }
                }
                // Fell behind the bounded queue (or hub gone): drop the client.
                Err(broadcast::error::RecvError::Lagged(_) | broadcast::error::RecvError::Closed) => return,
            },
            // Read-only: every inbound frame is discarded; it only proves the client is alive.
            // Oversized frames are a protocol error and end the session.
            i = sock.recv() => match i {
                None | Some(Err(_)) | Some(Ok(Message::Close(_))) => return,
                Some(Ok(_)) => heard = Instant::now(),
            },
            _ = ping.tick() => {
                if heard.elapsed() > IDLE_LIMIT {
                    return;
                }
                let sent = tokio::time::timeout(
                    crate::WRITE_TIMEOUT,
                    sock.send(Message::Ping(Vec::new().into())),
                )
                .await;
                if !matches!(sent, Ok(Ok(()))) {
                    return;
                }
            }
        }
    }
}
