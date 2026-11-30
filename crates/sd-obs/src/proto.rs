//! The small slice of obs-websocket v5 this crate speaks: auth string, frames, and a request
//! client that matches responses to requests by id.

use std::collections::HashMap;
use std::fmt;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::sync::{mpsc, oneshot};

pub(crate) const RPC_VERSION: u32 = 1;
/// Scenes (1<<2) | Inputs (1<<3: mute, volume, removed, renamed) | Outputs (1<<6) | MediaInputs
/// (1<<8) | Vendors (1<<9: the Source Record plugin's events).
pub(crate) const SUBSCRIPTIONS: u32 = (1 << 2) | (1 << 3) | (1 << 6) | (1 << 8) | (1 << 9);
/// `EventSubscription::InputVolumeMeters`: the high-volume meter event (about every 50 ms).
pub(crate) const METERS: u32 = 1 << 16;

fn subscriptions(meters: bool) -> u32 {
    if meters { SUBSCRIPTIONS | METERS } else { SUBSCRIPTIONS }
}

/// `Reidentify` (op 3): the protocol lets a live session change only `eventSubscriptions` this way.
pub(crate) fn reidentify(meters: bool) -> String {
    json!({ "op": 3, "d": { "eventSubscriptions": subscriptions(meters) } }).to_string()
}
/// `RequestStatus::InvalidResourceState`: what OBS answers when the replay buffer is not enabled.
pub(crate) const CODE_INVALID_STATE: i64 = 604;

/// The `authentication` string for `Identify`: base64(sha256(base64(sha256(password+salt)) + challenge)).
pub(crate) fn auth_string(password: &str, salt: &str, challenge: &str) -> String {
    let secret = STANDARD.encode(Sha256::digest(format!("{password}{salt}")));
    STANDARD.encode(Sha256::digest(format!("{secret}{challenge}")))
}

pub(crate) fn b64_decode(s: &str) -> Option<Vec<u8>> {
    STANDARD.decode(s.trim()).ok()
}

pub(crate) fn identify(auth: Option<String>, meters: bool) -> String {
    let mut d = json!({ "rpcVersion": RPC_VERSION, "eventSubscriptions": subscriptions(meters) });
    if let Some(a) = auth {
        d["authentication"] = Value::String(a);
    }
    json!({ "op": 1, "d": d }).to_string()
}

/// A failed request. Never contains the password.
#[derive(Clone, Debug)]
pub(crate) struct RpcError {
    pub code: i64,
    pub msg: String,
}

impl RpcError {
    pub fn local(msg: impl Into<String>) -> Self {
        RpcError { code: -1, msg: msg.into() }
    }
}

impl fmt::Display for RpcError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.msg)
    }
}

pub(crate) enum Incoming {
    Event { ty: String, data: Value },
    Response { id: String, result: Result<Value, RpcError> },
    Other,
}

pub(crate) fn parse(text: &str) -> Incoming {
    let Ok(v) = serde_json::from_str::<Value>(text) else { return Incoming::Other };
    let d = &v["d"];
    match v["op"].as_u64() {
        Some(5) => Incoming::Event {
            ty: d["eventType"].as_str().unwrap_or_default().to_string(),
            data: d["eventData"].clone(),
        },
        Some(7) => {
            let id = d["requestId"].as_str().unwrap_or_default().to_string();
            let st = &d["requestStatus"];
            let result = if st["result"].as_bool() == Some(true) {
                Ok(d["responseData"].clone())
            } else {
                let ty = d["requestType"].as_str().unwrap_or("request");
                let comment = st["comment"].as_str().unwrap_or("no reason given");
                Err(RpcError { code: st["code"].as_i64().unwrap_or(-1), msg: format!("{ty} failed: {comment}") })
            };
            Incoming::Response { id, result }
        }
        // `RequestBatchResponse`: each request's own status is in `results`, read by `Rpc::batch`.
        Some(9) => Incoming::Response { id: d["requestId"].as_str().unwrap_or_default().to_string(), result: Ok(d["results"].clone()) },
        _ => Incoming::Other,
    }
}

type Waiters = HashMap<String, oneshot::Sender<Result<Value, RpcError>>>;

/// A request frame on its way out.
pub(crate) struct Frame {
    id: u64,
    scene: bool,
    text: String,
}

/// Sends requests and hands back a [`Pending`] per request. Cloneable; sending never blocks.
#[derive(Clone)]
pub(crate) struct Rpc(Arc<Inner>);

struct Inner {
    out: mpsc::UnboundedSender<Frame>,
    prio: mpsc::UnboundedSender<Frame>,
    /// Scene-switch frames with an id below this were queued before a Panic and are never sent.
    cutoff: AtomicU64,
    waiters: Mutex<Waiters>,
    next: AtomicU64,
    timeout: Duration,
}

pub(crate) struct Pending {
    rpc: Rpc,
    id: String,
    ty: String,
    rx: oneshot::Receiver<Result<Value, RpcError>>,
    timeout: Duration,
}

impl Rpc {
    pub fn new(
        out: mpsc::UnboundedSender<Frame>,
        prio: mpsc::UnboundedSender<Frame>,
        timeout: Duration,
    ) -> Self {
        Rpc(Arc::new(Inner { out, prio, cutoff: AtomicU64::new(0), waiters: Mutex::new(HashMap::new()), next: AtomicU64::new(1), timeout }))
    }

    fn waiters(&self) -> std::sync::MutexGuard<'_, Waiters> {
        self.0.waiters.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Queue a request now (in call order) and return a handle to await its answer.
    /// `priority` requests go out ahead of everything already queued.
    pub fn start(&self, ty: &str, data: Value, priority: bool) -> Pending {
        let n = self.0.next.fetch_add(1, Ordering::Relaxed);
        let id = n.to_string();
        let (tx, rx) = oneshot::channel();
        self.waiters().insert(id.clone(), tx);
        let mut d = json!({ "requestType": ty, "requestId": id });
        if !data.is_null() {
            d["requestData"] = data;
        }
        let frame = Frame { id: n, scene: ty == "SetCurrentProgramScene" && !priority, text: json!({ "op": 6, "d": d }).to_string() };
        let chan = if priority { &self.0.prio } else { &self.0.out };
        if chan.send(frame).is_err() {
            self.waiters().remove(&id);
        }
        Pending { rpc: self.clone(), id, ty: ty.to_string(), rx, timeout: self.0.timeout }
    }

    /// Queue a frame that is not a request and has no answer (`Reidentify`).
    pub fn send_raw(&self, text: String) {
        let _ = self.0.out.send(Frame { id: 0, scene: false, text });
    }

    pub async fn call(&self, ty: &str, data: Value) -> Result<Value, RpcError> {
        self.start(ty, data, false).wait().await
    }

    /// One `RequestBatch` (op 8) of `(requestType, requestData)`, queued like any request, with
    /// `haltOnFailure` off. Each request's own answer, in order; `Err` when the batch as a whole
    /// went unanswered within `timeout` or OBS answered something that is not a batch.
    pub async fn batch(&self, execution_type: u8, requests: &[(&str, Value)], timeout: Duration) -> Result<Vec<Result<Value, RpcError>>, RpcError> {
        let n = self.0.next.fetch_add(1, Ordering::Relaxed);
        let id = n.to_string();
        let (tx, rx) = oneshot::channel();
        self.waiters().insert(id.clone(), tx);
        let list: Vec<Value> = requests.iter().map(|(ty, data)| json!({ "requestType": ty, "requestData": data })).collect();
        let d = json!({ "requestId": id, "haltOnFailure": false, "executionType": execution_type, "requests": list });
        if self.0.out.send(Frame { id: n, scene: false, text: json!({ "op": 8, "d": d }).to_string() }).is_err() {
            self.waiters().remove(&id);
        }
        let pending = Pending { rpc: self.clone(), id, ty: "RequestBatch".into(), rx, timeout };
        let results = pending.wait().await?;
        let list = results.as_array().ok_or_else(|| RpcError::local("RequestBatch was answered without results"))?;
        Ok(list
            .iter()
            .map(|r| {
                let st = &r["requestStatus"];
                if st["result"].as_bool() == Some(true) {
                    Ok(r["responseData"].clone())
                } else {
                    let ty = r["requestType"].as_str().unwrap_or("request");
                    let comment = st["comment"].as_str().unwrap_or("no reason given");
                    Err(RpcError { code: st["code"].as_i64().unwrap_or(-1), msg: format!("{ty} failed: {comment}") })
                }
            })
            .collect())
    }

    /// Panic is starting: scene switches still waiting in the queue must not follow it onto the air.
    pub fn fence(&self) {
        self.0.cutoff.store(self.0.next.load(Ordering::Relaxed), Ordering::SeqCst);
    }

    /// Next frame for the socket: priority first; fenced scene switches are cancelled, not sent.
    pub async fn next_to_send(
        &self,
        prio: &mut mpsc::UnboundedReceiver<Frame>,
        out: &mut mpsc::UnboundedReceiver<Frame>,
    ) -> Option<String> {
        loop {
            let f = next_out(prio, out).await?;
            if f.scene && f.id < self.0.cutoff.load(Ordering::SeqCst) {
                self.deliver(&f.id.to_string(), Err(RpcError::local("cancelled by Panic")));
                continue;
            }
            return Some(f.text);
        }
    }

    pub fn deliver(&self, id: &str, result: Result<Value, RpcError>) {
        if let Some(tx) = self.waiters().remove(id) {
            let _ = tx.send(result);
        }
    }

    /// Connection is gone: every waiter learns it.
    pub fn close(&self) {
        self.waiters().clear();
    }
}

impl Pending {
    pub fn timeout(mut self, d: Duration) -> Self {
        self.timeout = d;
        self
    }

    pub async fn wait(self) -> Result<Value, RpcError> {
        match tokio::time::timeout(self.timeout, self.rx).await {
            Ok(Ok(r)) => r,
            Ok(Err(_)) => Err(RpcError::local(format!("{} not answered: connection to OBS lost", self.ty))),
            Err(_) => {
                self.rpc.waiters().remove(&self.id);
                Err(RpcError::local(format!("OBS did not answer {}", self.ty)))
            }
        }
    }
}

/// Next frame to write: priority frames first.
pub(crate) async fn next_out(
    prio: &mut mpsc::UnboundedReceiver<Frame>,
    out: &mut mpsc::UnboundedReceiver<Frame>,
) -> Option<Frame> {
    tokio::select! {
        biased;
        Some(m) = prio.recv() => Some(m),
        Some(m) = out.recv() => Some(m),
        else => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn auth_matches_protocol_example() {
        // Expected value computed independently (python hashlib) from the protocol's recipe.
        let a = auth_string("supersecretpassword", "lM1GncleQOaCu9lT1yeUZhFYnqhsLLP1G5lAGo3ixaI=", "+IxH4CnCiqpX1rM9scsNynZzbOe4KhDeYcTNS3PDaeY=");
        assert_eq!(a, "1Ct943GAT+6YQUUX47Ia/ncufilbe6+oD6lY+5kaCu4=");
    }

    #[tokio::test]
    async fn priority_frames_go_first() {
        let (otx, mut orx) = mpsc::unbounded_channel();
        let (ptx, mut prx) = mpsc::unbounded_channel();
        let rpc = Rpc::new(otx, ptx, Duration::from_secs(1));
        let _a = rpc.start("A", Value::Null, false);
        let _b = rpc.start("B", Value::Null, false);
        let _p = rpc.start("P", Value::Null, true);
        let first = next_out(&mut prx, &mut orx).await.unwrap();
        assert!(first.text.contains("\"P\""));
        let second = next_out(&mut prx, &mut orx).await.unwrap();
        assert!(second.text.contains("\"A\""));
    }

    #[tokio::test]
    async fn fence_cancels_queued_scene_switches_only() {
        let (otx, mut orx) = mpsc::unbounded_channel();
        let (ptx, mut prx) = mpsc::unbounded_channel();
        let rpc = Rpc::new(otx, ptx, Duration::from_secs(1));
        let scene = rpc.start("SetCurrentProgramScene", Value::Null, false);
        let _other = rpc.start("StartStream", Value::Null, false);
        rpc.fence();
        let _safe = rpc.start("SetCurrentProgramScene", Value::Null, true);
        let _later = rpc.start("SetCurrentProgramScene", Value::Null, false);
        let mut sent = vec![];
        for _ in 0..3 {
            sent.push(rpc.next_to_send(&mut prx, &mut orx).await.unwrap());
        }
        assert!(sent[0].contains("SetCurrentProgramScene"));
        assert!(sent[1].contains("StartStream"));
        assert!(sent[2].contains("SetCurrentProgramScene")); // the one queued after the fence
        assert!(scene.wait().await.unwrap_err().msg.contains("cancelled"));
    }
}
