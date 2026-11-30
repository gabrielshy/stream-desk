//! The local server OBS loads the overlay from: static theme-pack files over HTTP and the
//! data-contract messages over a WebSocket at `/live`. Bound to 127.0.0.1 only.
//!
//! Sponsor logos the operator chose are served read-only from the app's logo folder at
//! `/sponsor-logo/<hash>.png` (see [`Server::set_sponsor_logo_dir`]), on the overlay's own origin.
//!
//! Optionally, a second read-only listener for commentators on the venue network (see
//! [`Server::start_commentary`]): a page and a feed of the same messages, nothing else.

#![forbid(unsafe_code)]

mod commentary;
mod deck;
mod files;
mod guarded;
mod hub;

use std::fmt;
use std::net::{Ipv4Addr, SocketAddr, TcpListener as StdListener};
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex, RwLock};
use std::thread::JoinHandle;
use std::time::Duration;

use axum::Router;
use axum::extract::State;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::http::{Method, StatusCode, Uri, header};
use axum::response::{IntoResponse, Redirect, Response};
use axum::routing::{get, post};
use deck::DeckHub;
use hub::Hub;

pub use commentary::{MAX_CLIENTS as COMMENTARY_MAX_CLIENTS, PORT as COMMENTARY_PORT};
pub use deck::DeckMessage;
use tokio::sync::{broadcast, oneshot};

/// How long one write to a client may take before the client is dropped.
const WRITE_TIMEOUT: Duration = Duration::from_secs(5);

pub struct Config {
    /// An unpacked theme pack directory.
    pub root: PathBuf,
    /// 4777 in the app, 0 in tests (the OS picks a free port).
    pub port: u16,
}

#[derive(Debug)]
pub enum Error {
    /// Another process (or server) already holds the port.
    PortInUse(u16),
    Io(std::io::Error),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::PortInUse(p) => write!(f, "port {p} is already in use"),
            Error::Io(e) => write!(f, "server I/O error: {e}"),
        }
    }
}

impl std::error::Error for Error {}

struct App {
    root: RwLock<PathBuf>,
    /// The sponsor logo folder; `None` serves no logo.
    logos: RwLock<Option<PathBuf>>,
    hub: Hub,
    deck: DeckHub,
    port: u16,
}

pub struct Server {
    addr: SocketAddr,
    app: Arc<App>,
    stop: Option<oneshot::Sender<()>>,
    thread: Option<JoinHandle<()>>,
    commentary: Mutex<Option<commentary::Listener>>,
}

/// Bind 127.0.0.1:`port` and serve on a background thread. Returns once bound.
pub fn start(config: Config) -> Result<Server, Error> {
    let listener = StdListener::bind((Ipv4Addr::LOCALHOST, config.port)).map_err(|e| {
        if e.kind() == std::io::ErrorKind::AddrInUse {
            Error::PortInUse(config.port)
        } else {
            Error::Io(e)
        }
    })?;
    listener.set_nonblocking(true).map_err(Error::Io)?;
    let addr = listener.local_addr().map_err(Error::Io)?;
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .map_err(Error::Io)?;
    let app = Arc::new(App {
        root: RwLock::new(config.root),
        logos: RwLock::new(None),
        hub: Hub::new(),
        deck: DeckHub::new(),
        port: addr.port(),
    });
    let router = Router::new()
        .route(
            "/",
            get(|| async { Redirect::temporary("/overlay/index.html") }),
        )
        .route("/live", get(live))
        .route("/sponsor-logo/{name}", get(sponsor_logo))
        .route("/deck/ws", get(deck::ws))
        .route("/deck/cmd", post(deck::cmd))
        .route("/deck/state", get(deck::state))
        .fallback(static_file)
        .with_state(app.clone());
    let (stop, stopped) = oneshot::channel::<()>();
    let thread = std::thread::Builder::new()
        .name("sd-server".into())
        .spawn(move || {
            rt.block_on(async move {
                let Ok(listener) = tokio::net::TcpListener::from_std(listener) else {
                    return;
                };
                tokio::select! {
                    _ = axum::serve(listener, router) => {}
                    _ = stopped => {}
                }
            });
            // Dropping the runtime cancels every connection task.
            rt.shutdown_timeout(Duration::from_secs(2));
        })
        .map_err(Error::Io)?;
    Ok(Server {
        addr,
        app,
        stop: Some(stop),
        thread: Some(thread),
        commentary: Mutex::new(None),
    })
}

impl Server {
    pub fn addr(&self) -> SocketAddr {
        self.addr
    }

    pub fn overlay_url(&self) -> String {
        format!(
            "http://127.0.0.1:{}/overlay/index.html#obs",
            self.addr.port()
        )
    }

    /// Broadcast one contract message to every connected overlay. Never blocks.
    pub fn send(&self, json: impl Into<String>) {
        self.app.hub.send(json.into());
    }

    /// Overlays connected right now.
    pub fn clients(&self) -> usize {
        self.app.hub.count()
    }

    /// Set the deck state (JSON) pushed to deck clients and served at `/deck/state`. Cached
    /// for new clients; an identical string to the last one is not pushed again. Never blocks.
    pub fn set_deck_state(&self, json: String) {
        self.app.deck.set_state(json);
    }

    /// The next client message (WebSocket or POST) waiting for the app, if any. Never blocks.
    pub fn try_recv_deck(&self) -> Option<DeckMessage> {
        self.app.deck.try_recv()
    }

    /// Send a reply to one deck WebSocket client; nothing happens if it is gone or too slow.
    pub fn deck_reply(&self, client: u64, json: String) {
        self.app.deck.reply(client, json);
    }

    /// Deck WebSocket clients connected right now.
    pub fn deck_clients(&self) -> usize {
        self.app.deck.count()
    }

    /// Serve a different (newly uploaded) theme pack.
    pub fn set_root(&self, root: PathBuf) {
        *self.app.root.write().unwrap_or_else(|e| e.into_inner()) = root;
    }

    /// Serve sponsor logos from `dir` at `/sponsor-logo/<hash>.png` (`None`: serve none).
    pub fn set_sponsor_logo_dir(&self, dir: Option<PathBuf>) {
        *self.app.logos.write().unwrap_or_else(|e| e.into_inner()) = dir;
    }

    /// Start (or restart) the read-only commentary listener on 0.0.0.0:`port`
    /// ([`COMMENTARY_PORT`] in the app, 0 in tests). Returns the bound address.
    pub fn start_commentary(&self, port: u16) -> Result<SocketAddr, Error> {
        let mut slot = self.commentary.lock().unwrap_or_else(|e| e.into_inner());
        // Free the old port first so a restart on the same port can bind it.
        drop(slot.take());
        let listener = commentary::start(self.app.clone(), port)?;
        let addr = listener.addr();
        *slot = Some(listener);
        Ok(addr)
    }

    /// Stop the commentary listener, disconnect its clients and free its port. No-op when off.
    pub fn stop_commentary(&self) {
        let old = self.commentary.lock().unwrap_or_else(|e| e.into_inner()).take();
        drop(old);
    }

    /// Commentary feed clients connected right now (0 when the listener is off).
    pub fn commentary_clients(&self) -> usize {
        self.commentary
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .map_or(0, commentary::Listener::clients)
    }

    /// The commentary listener's bound address (0.0.0.0:port), or `None` when it is off.
    pub fn commentary_addr(&self) -> Option<SocketAddr> {
        self.commentary
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .map(commentary::Listener::addr)
    }

    /// Stop the server and free the port (also happens on drop).
    pub fn shutdown(self) {}
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stop_commentary();
        if let Some(s) = self.stop.take() {
            let _ = s.send(());
        }
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

async fn static_file(State(app): State<Arc<App>>, method: Method, uri: Uri) -> Response {
    if method != Method::GET && method != Method::HEAD {
        return (
            StatusCode::METHOD_NOT_ALLOWED,
            [(header::ALLOW, "GET, HEAD")],
        )
            .into_response();
    }
    let root = app.root.read().unwrap_or_else(|e| e.into_inner()).clone();
    files::serve(root, uri.path(), method == Method::HEAD).await
}

/// The raw request path is checked, not a decoded one: any escape fails the name check.
async fn sponsor_logo(State(app): State<Arc<App>>, method: Method, uri: Uri) -> Response {
    let dir = app.logos.read().unwrap_or_else(|e| e.into_inner()).clone();
    let name = uri.path().strip_prefix("/sponsor-logo/").unwrap_or("");
    files::serve_logo(dir, name, method == Method::HEAD).await
}

struct ClientGuard(Arc<App>);

impl Drop for ClientGuard {
    fn drop(&mut self) {
        self.0.hub.clients.fetch_sub(1, Ordering::SeqCst);
    }
}

async fn live(ws: WebSocketUpgrade, State(app): State<Arc<App>>) -> Response {
    // Counted from the moment of upgrade, so `clients()` is accurate as soon as the
    // client's handshake completes.
    app.hub.clients.fetch_add(1, Ordering::SeqCst);
    let guard = ClientGuard(app.clone());
    ws.max_message_size(64 * 1024)
        .on_upgrade(move |sock| client(sock, app, guard))
}

async fn write(sock: &mut WebSocket, text: String) -> bool {
    matches!(
        tokio::time::timeout(WRITE_TIMEOUT, sock.send(Message::Text(text.into()))).await,
        Ok(Ok(()))
    )
}

async fn client(mut sock: WebSocket, app: Arc<App>, _guard: ClientGuard) {
    let (replay, mut rx) = app.hub.join();
    for m in replay {
        if !write(&mut sock, m).await {
            return;
        }
    }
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
            // Display-only: inbound data is read and discarded (pings are answered by the
            // protocol layer); only close/error ends the session.
            i = sock.recv() => match i {
                None | Some(Err(_)) | Some(Ok(Message::Close(_))) => return,
                Some(Ok(_)) => {}
            },
        }
    }
}
