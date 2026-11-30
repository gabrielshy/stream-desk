//! Stream Deck link: `/deck/ws`, `POST /deck/cmd` and `GET /deck/state`. The server never
//! interprets commands; it carries raw strings to the app and state/acks back.
//!
//! Browser protection: every `/deck/*` request is refused with 403 if it carries an `Origin`
//! header (browsers always send one on WebSocket handshakes and cross-origin POSTs; the Node
//! plugin sends none) or if its `Host` is not `127.0.0.1:<port>` / `localhost:<port>`
//! (DNS-rebinding guard).

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, SyncSender, TrySendError, sync_channel};
use std::sync::{Arc, Mutex};

use axum::body::Body;
use axum::extract::State;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use tokio::sync::{broadcast, mpsc};

use crate::{App, write};

/// Largest accepted client message (WebSocket text frame or POST body), in bytes.
pub const MAX_MESSAGE: usize = 4096;
/// Messages waiting for the app. When full, new ones are dropped.
pub const INBOX: usize = 64;
/// Per-client queue depth for state pushes and replies. A client that falls behind is dropped
/// (state) or misses the reply (ack).
const QUEUE: usize = 16;

/// One client message waiting for the app. `client` is 0 for HTTP posts, else a WebSocket id.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeckMessage {
    pub client: u64,
    pub text: String,
}

pub struct DeckHub {
    state: Mutex<Option<String>>,
    tx: broadcast::Sender<String>,
    inbox_tx: SyncSender<DeckMessage>,
    inbox_rx: Mutex<Receiver<DeckMessage>>,
    clients: Mutex<HashMap<u64, mpsc::Sender<String>>>,
    next_id: AtomicU64,
}

impl DeckHub {
    pub fn new() -> Self {
        let (inbox_tx, inbox_rx) = sync_channel(INBOX);
        DeckHub {
            state: Mutex::new(None),
            tx: broadcast::channel(QUEUE).0,
            inbox_tx,
            inbox_rx: Mutex::new(inbox_rx),
            clients: Mutex::new(HashMap::new()),
            next_id: AtomicU64::new(1),
        }
    }

    pub fn set_state(&self, json: String) {
        let mut cur = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if cur.as_deref() == Some(json.as_str()) {
            return;
        }
        *cur = Some(json.clone());
        let _ = self.tx.send(json);
    }

    pub fn latest(&self) -> Option<String> {
        self.state.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    pub fn try_recv(&self) -> Option<DeckMessage> {
        self.inbox_rx
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .try_recv()
            .ok()
    }

    /// False when the queue is full (or closed).
    fn push(&self, client: u64, text: String) -> bool {
        match self.inbox_tx.try_send(DeckMessage { client, text }) {
            Ok(()) => true,
            Err(TrySendError::Full(_) | TrySendError::Disconnected(_)) => false,
        }
    }

    pub fn reply(&self, client: u64, json: String) {
        let c = self.clients.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(tx) = c.get(&client) {
            let _ = tx.try_send(json);
        }
    }

    pub fn count(&self) -> usize {
        self.clients.lock().unwrap_or_else(|e| e.into_inner()).len()
    }

    /// Subscribe and snapshot the latest state atomically.
    fn join(&self) -> (u64, Option<String>, broadcast::Receiver<String>, mpsc::Receiver<String>) {
        let cur = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let rx = self.tx.subscribe();
        let id = self.next_id.fetch_add(1, Ordering::SeqCst);
        let (tx, replies) = mpsc::channel(QUEUE);
        self.clients
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(id, tx);
        (id, cur.clone(), rx, replies)
    }

    fn leave(&self, id: u64) {
        self.clients
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&id);
    }
}

/// 403 unless the request came from a local non-browser client addressed by loopback name.
fn guard(headers: &HeaderMap, port: u16) -> Option<Response> {
    if headers.contains_key(header::ORIGIN) {
        return Some(json_resp(StatusCode::FORBIDDEN, r#"{"ok":false,"err":"forbidden origin"}"#));
    }
    let host_ok = headers
        .get(header::HOST)
        .and_then(|h| h.to_str().ok())
        .is_some_and(|h| {
            let h = h.to_ascii_lowercase();
            h == format!("127.0.0.1:{port}") || h == format!("localhost:{port}")
        });
    if host_ok {
        None
    } else {
        Some(json_resp(StatusCode::FORBIDDEN, r#"{"ok":false,"err":"forbidden host"}"#))
    }
}

fn json_resp(status: StatusCode, body: &'static str) -> Response {
    (status, [(header::CONTENT_TYPE, "application/json")], body).into_response()
}

pub async fn state(State(app): State<Arc<App>>, headers: HeaderMap) -> Response {
    if let Some(r) = guard(&headers, app.port) {
        return r;
    }
    match app.deck.latest() {
        Some(s) => (
            StatusCode::OK,
            [
                (header::CONTENT_TYPE, "application/json"),
                (header::CACHE_CONTROL, "no-store"),
            ],
            s,
        )
            .into_response(),
        None => json_resp(StatusCode::NOT_FOUND, r#"{"ok":false,"err":"no state yet"}"#),
    }
}

pub async fn cmd(State(app): State<Arc<App>>, headers: HeaderMap, body: Body) -> Response {
    if let Some(r) = guard(&headers, app.port) {
        return r;
    }
    let too_big = || json_resp(StatusCode::PAYLOAD_TOO_LARGE, r#"{"ok":false,"err":"too large"}"#);
    if headers
        .get(header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse::<usize>().ok())
        .is_some_and(|n| n > MAX_MESSAGE)
    {
        return too_big();
    }
    let Ok(bytes) = axum::body::to_bytes(body, MAX_MESSAGE).await else {
        return too_big();
    };
    let Ok(text) = String::from_utf8(bytes.to_vec()) else {
        return json_resp(StatusCode::BAD_REQUEST, r#"{"ok":false,"err":"not utf-8"}"#);
    };
    if app.deck.push(0, text) {
        json_resp(StatusCode::ACCEPTED, r#"{"ok":true}"#)
    } else {
        json_resp(StatusCode::SERVICE_UNAVAILABLE, r#"{"ok":false,"err":"busy"}"#)
    }
}

struct Leave(Arc<App>, u64);

impl Drop for Leave {
    fn drop(&mut self) {
        self.0.deck.leave(self.1);
    }
}

pub async fn ws(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    upgrade: Result<WebSocketUpgrade, axum::extract::ws::rejection::WebSocketUpgradeRejection>,
) -> Response {
    if let Some(r) = guard(&headers, app.port) {
        return r;
    }
    let upgrade = match upgrade {
        Ok(u) => u,
        Err(e) => return e.into_response(),
    };
    // Registered at upgrade time so `deck_clients()` is accurate once the handshake completes.
    let (id, replay, rx, replies) = app.deck.join();
    let leave = Leave(app.clone(), id);
    upgrade
        .max_message_size(64 * 1024)
        .on_upgrade(move |sock| client(sock, app, id, replay, rx, replies, leave))
}

async fn client(
    mut sock: WebSocket,
    app: Arc<App>,
    id: u64,
    replay: Option<String>,
    mut rx: broadcast::Receiver<String>,
    mut replies: mpsc::Receiver<String>,
    _leave: Leave,
) {
    if let Some(s) = replay
        && !write(&mut sock, s).await
    {
        return;
    }
    loop {
        tokio::select! {
            m = rx.recv() => match m {
                Ok(text) => {
                    if !write(&mut sock, text).await {
                        return;
                    }
                }
                Err(_) => return,
            },
            r = replies.recv() => match r {
                Some(text) => {
                    if !write(&mut sock, text).await {
                        return;
                    }
                }
                None => return,
            },
            i = sock.recv() => match i {
                None | Some(Err(_)) | Some(Ok(Message::Close(_))) => return,
                Some(Ok(Message::Text(t))) => {
                    if t.len() <= MAX_MESSAGE {
                        // A full queue drops the message; the plugin's ack timeout covers it.
                        let _ = app.deck.push(id, t.to_string());
                    }
                }
                Some(Ok(_)) => {}
            },
        }
    }
}
