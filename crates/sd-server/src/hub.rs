//! Broadcast hub: fan-out to overlays plus the last-message-per-type replay cache.

use std::collections::HashMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use serde::Deserialize;
use tokio::sync::broadcast;

/// Message types that are cached and replayed to a new client, in replay order. `stale` and
/// `state` replace each other: at most one of the two is ever cached.
pub const REPLAY_ORDER: [&str; 8] =
    ["sponsors", "graphics", "scene", "countdown", "event", "replay", "stale", "state"];

/// Per-client queue depth. A client that falls this far behind is dropped.
pub const QUEUE: usize = 256;

pub struct Hub {
    cache: Mutex<HashMap<&'static str, String>>,
    tx: broadcast::Sender<String>,
    pub clients: AtomicUsize,
}

#[derive(Deserialize)]
struct Typed {
    #[serde(rename = "type")]
    ty: Option<String>,
}

impl Hub {
    pub fn new() -> Self {
        Hub {
            cache: Mutex::new(HashMap::new()),
            tx: broadcast::channel(QUEUE).0,
            clients: AtomicUsize::new(0),
        }
    }

    /// Cache (if its type is replayed) and broadcast. Never blocks. A `stale` drops the cached
    /// `state` (so a late joiner never sees an old lifter) and a `state` drops the cached `stale`.
    pub fn send(&self, json: String) {
        let ty = serde_json::from_str::<Typed>(&json)
            .ok()
            .and_then(|t| t.ty)
            .and_then(|t| REPLAY_ORDER.iter().copied().find(|k| *k == t));
        // Cache update and broadcast happen under one lock so a joining client
        // (which snapshots under the same lock) sees each message exactly once.
        let mut cache = self.cache.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(k) = ty {
            match k {
                "stale" => cache.remove("state"),
                "state" => cache.remove("stale"),
                _ => None,
            };
            cache.insert(k, json.clone());
        }
        let _ = self.tx.send(json); // Err only means "no receivers"
    }

    /// Subscribe and take the replay snapshot atomically.
    pub fn join(&self) -> (Vec<String>, broadcast::Receiver<String>) {
        let cache = self.cache.lock().unwrap_or_else(|e| e.into_inner());
        let rx = self.tx.subscribe();
        let replay = REPLAY_ORDER
            .iter()
            .filter_map(|k| cache.get(k).cloned())
            .collect();
        (replay, rx)
    }

    pub fn count(&self) -> usize {
        self.clients.load(Ordering::SeqCst)
    }
}
