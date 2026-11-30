//! "Fetch meet histories": every meet on record of chosen profiles (`lifter_meets`, all pages),
//! for the age checks of [`crate::confidence_age`]. On the crate's own thread, through the same
//! rate-limited, read-only [`Client`]; only ever started by the caller (the app's button).
//!
//! Saved additively in the lookup cache file as an extra top-level field the format 1 reader
//! keeps as it is: `"meets": {"<slug>": {"fetched": "2026-11-21", "rows": [ ...items... ]}}`.

use std::sync::mpsc;
use std::thread::JoinHandle;
use std::time::Duration;

use serde_json::{Value, json};
use tokio::sync::watch;

use crate::cache::Cache;
use crate::client::{Client, Error, cancelled};
use crate::config::Config;
use crate::date::Date;

/// Pages read per lifter at most.
pub const MAX_PAGES: usize = 10;

/// The cache's field for the histories.
pub const FIELD: &str = "meets";

/// The saved rows of `slug`, if its history was fetched.
pub fn saved(cache: &Cache, slug: &str) -> Option<Vec<Value>> {
    cache.extra.get(FIELD)?.get(slug)?.get("rows")?.as_array().cloned()
}

/// Keeps `rows` as the history of `slug` (everything else in the field stays).
pub fn save(cache: &mut Cache, slug: &str, fetched: Date, rows: Vec<Value>) {
    let field = cache.extra.entry(FIELD.to_owned()).or_insert_with(|| json!({}));
    if !field.is_object() {
        *field = json!({});
    }
    if let Some(m) = field.as_object_mut() {
        m.insert(slug.to_owned(), json!({"fetched": fetched, "rows": rows}));
    }
}

/// The most calls fetching `lifters` histories may make: (one try each, every call retried).
pub fn max_calls(lifters: usize, config: &Config) -> (usize, usize) {
    let n = lifters * MAX_PAGES;
    (n, n * (1 + usize::try_from(config.retries).unwrap_or(2)))
}

#[derive(Debug)]
pub enum Update {
    Progress { done: u32, total: u32 },
    /// One lifter's rows, or why they could not be read.
    Lifter { slug: String, rows: Result<Vec<Value>, Error> },
    Finished { cancelled: bool, failed: u32, calls: u32 },
}

/// A running fetch. Dropping it cancels it and waits for its thread.
pub struct Fetch {
    updates: mpsc::Receiver<Update>,
    cancel: watch::Sender<bool>,
    thread: Option<JoinHandle<()>>,
}

impl std::fmt::Debug for Fetch {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Fetch").finish_non_exhaustive()
    }
}

impl Fetch {
    pub fn try_recv(&self) -> Option<Update> {
        self.updates.try_recv().ok()
    }

    pub fn recv_timeout(&self, t: Duration) -> Option<Update> {
        self.updates.recv_timeout(t).ok()
    }

    pub fn cancel(&self) {
        self.cancel.send_replace(true);
    }
}

impl Drop for Fetch {
    fn drop(&mut self) {
        self.cancel.send_replace(true);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// Starts fetching the histories of `slugs`.
pub fn fetch(config: Config, slugs: Vec<String>) -> Fetch {
    let (tx, rx) = mpsc::channel();
    let (cancel, cancel_rx) = watch::channel(false);
    let thread = std::thread::Builder::new().name("sd-attempt-meets".into()).spawn(move || match tokio::runtime::Builder::new_current_thread().enable_all().build() {
        Ok(rt) => rt.block_on(run(config, slugs, tx, cancel_rx)),
        Err(_) => {
            let _ = tx.send(Update::Finished { cancelled: false, failed: 0, calls: 0 });
        }
    });
    Fetch { updates: rx, cancel, thread: thread.ok() }
}

async fn one(client: &Client, slug: &str) -> Result<Vec<Value>, Error> {
    let mut rows = Vec::new();
    let mut cursor: Option<String> = None;
    for _ in 0..MAX_PAGES {
        let page = client.lifter_meets(slug, cursor.as_deref()).await?;
        rows.extend(page.get("items").and_then(Value::as_array).cloned().unwrap_or_default());
        cursor = page.get("next_cursor").and_then(Value::as_str).filter(|c| !c.is_empty()).map(str::to_owned);
        if cursor.is_none() {
            break;
        }
    }
    Ok(rows)
}

async fn run(config: Config, slugs: Vec<String>, tx: mpsc::Sender<Update>, cancel: watch::Receiver<bool>) {
    let total = u32::try_from(slugs.len()).unwrap_or(u32::MAX);
    let Ok(client) = Client::with_cancel(&config, cancel.clone()) else {
        let _ = tx.send(Update::Finished { cancelled: false, failed: total, calls: 0 });
        return;
    };
    let _ = tx.send(Update::Progress { done: 0, total });
    let mut failed = 0;
    for (slug, done) in slugs.into_iter().zip(1u32..) {
        if *cancel.borrow() {
            break;
        }
        let rows = tokio::select! {
            r = one(&client, &slug) => r,
            () = cancelled(cancel.clone()) => Err(Error::Cancelled),
        };
        if matches!(rows, Err(Error::Cancelled)) {
            break;
        }
        failed += u32::from(rows.is_err());
        let _ = tx.send(Update::Lifter { slug, rows });
        let _ = tx.send(Update::Progress { done, total });
    }
    let _ = tx.send(Update::Finished { cancelled: *cancel.borrow(), failed, calls: client.requests() });
}
