//! A read-only MCP client for Attempt: the crate's only network code apart from the live-timings
//! writer (`live.rs`).
//!
//! Read-only by construction: every request is a JSON-RPC `tools/call` (the method is a constant)
//! for one of the [`Tool`] variants, all of which only read. There is no way to send any other
//! method or tool name: [`Client::call_named`] refuses unknown names before anything is sent.
//! `initialize` is not sent either: the server answers `tools/call` without a session (measured).
//!
//! Each HTTP attempt waits its turn at a client-wide limiter ([`Config::calls_per_second`] starts
//! a second, [`Config::max_in_flight`] open at once). Timeouts, dropped connections, cut-off
//! answers and 5xx are retried [`Config::retries`] times with jittered exponential backoff;
//! 4xx, JSON-RPC errors and tool errors are not.

use std::fmt;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use reqwest::header::{ACCEPT, CONTENT_TYPE};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use tokio::sync::{Semaphore, SemaphorePermit, watch};
use tokio::time::Instant;

use crate::config::Config;
use crate::rpc::{Failure, read_answer, rpc_error_in};
use crate::types::{LifterRecord, SearchPage, Sex};

/// Largest answer accepted.
const MAX_BODY: usize = 8 * 1024 * 1024;

/// The tools this crate may call. All of them read; nothing else can be sent.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Tool {
    SearchLifters,
    GetLifter,
    LifterMeets,
    RecordsInReach,
    RankForTotal,
    Dots,
    Goodlift,
}

impl Tool {
    pub const ALL: [Tool; 7] = [
        Tool::SearchLifters,
        Tool::GetLifter,
        Tool::LifterMeets,
        Tool::RecordsInReach,
        Tool::RankForTotal,
        Tool::Dots,
        Tool::Goodlift,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Tool::SearchLifters => "search_lifters",
            Tool::GetLifter => "get_lifter",
            Tool::LifterMeets => "lifter_meets",
            Tool::RecordsInReach => "records_in_reach",
            Tool::RankForTotal => "rank_for_total",
            Tool::Dots => "dots",
            Tool::Goodlift => "goodlift",
        }
    }

    /// The tool with exactly this name, `None` for any other name.
    pub fn from_name(name: &str) -> Option<Tool> {
        Tool::ALL.into_iter().find(|t| t.name() == name)
    }
}

/// Why a call failed. `Display` is a sentence the operator can read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Error {
    /// Timed out, could not connect, connection dropped, or the answer was cut off (after retries).
    NoAnswer(String),
    /// A non-2xx HTTP status without a JSON-RPC error in it.
    Status(u16),
    /// A JSON-RPC error.
    Rpc { code: i64, message: String },
    /// The tool ran and reported an error (`isError`), e.g. an unknown slug.
    Tool(String),
    /// The answer could not be read.
    Unreadable(String),
    /// A tool name this crate does not call. Nothing was sent.
    NotAllowed(String),
    Cancelled,
    /// The HTTP client could not be built.
    Setup(String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::NoAnswer(why) => write!(f, "Attempt did not answer ({why})"),
            Error::Status(code) => write!(f, "Attempt answered with an error: HTTP {code}"),
            Error::Rpc { code, message } => write!(f, "Attempt answered with an error: {message} (code {code})"),
            Error::Tool(message) => write!(f, "Attempt answered with an error: {message}"),
            Error::Unreadable(why) => write!(f, "Attempt's answer could not be read: {why}"),
            Error::NotAllowed(name) => {
                write!(f, "Stream Desk only reads from Attempt; the tool \"{name}\" is not allowed, nothing was sent")
            }
            Error::Cancelled => write!(f, "The Attempt lookup was cancelled"),
            Error::Setup(why) => write!(f, "Could not start the Attempt connection: {why}"),
        }
    }
}

impl std::error::Error for Error {}

/// Start spacing plus an in-flight cap, shared by every call of one client.
struct Limiter {
    open: Semaphore,
    interval: Duration,
    next_start: tokio::sync::Mutex<Option<Instant>>,
}

impl Limiter {
    fn new(per_second: f64, in_flight: usize) -> Limiter {
        let per_second = if per_second.is_finite() && per_second > 0.0 { per_second } else { 2.0 };
        Limiter {
            open: Semaphore::new(in_flight.max(1)),
            interval: Duration::from_secs_f64(1.0 / per_second),
            next_start: tokio::sync::Mutex::new(None),
        }
    }

    async fn turn(&self) -> Result<SemaphorePermit<'_>, Error> {
        let permit = self.open.acquire().await.map_err(|_| Error::Cancelled)?;
        let at = {
            let mut next = self.next_start.lock().await;
            let now = Instant::now();
            let at = next.map_or(now, |n| n.max(now));
            *next = Some(at + self.interval);
            at
        };
        tokio::time::sleep_until(at).await;
        Ok(permit)
    }
}

/// Read-only Attempt MCP client. Use it from inside a tokio runtime.
pub struct Client {
    http: reqwest::Client,
    url: String,
    call_timeout: Duration,
    retries: u32,
    backoff: Duration,
    limiter: Limiter,
    cancel: watch::Receiver<bool>,
    next_id: AtomicU64,
    requests: AtomicU32,
    attribution: Mutex<Option<String>>,
}

impl fmt::Debug for Client {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Client").field("url", &self.url).finish_non_exhaustive()
    }
}

impl Client {
    /// A client that is never cancelled.
    pub fn new(config: &Config) -> Result<Client, Error> {
        let (tx, rx) = watch::channel(false);
        // The receiver alone keeps its last value; dropping the sender only means "never cancelled".
        drop(tx);
        Client::with_cancel(config, rx)
    }

    /// A client whose calls end with [`Error::Cancelled`] as soon as `cancel` turns true.
    pub fn with_cancel(config: &Config, cancel: watch::Receiver<bool>) -> Result<Client, Error> {
        let http = reqwest::Client::builder()
            .connect_timeout(config.connect_timeout)
            .user_agent(config.user_agent.clone())
            .build()
            .map_err(|e| Error::Setup(describe(&e)))?;
        Ok(Client {
            http,
            url: config.base_url.clone(),
            call_timeout: config.call_timeout,
            retries: config.retries,
            backoff: config.backoff,
            limiter: Limiter::new(config.calls_per_second, config.max_in_flight),
            cancel,
            next_id: AtomicU64::new(1),
            requests: AtomicU32::new(0),
            attribution: Mutex::new(None),
        })
    }

    /// HTTP requests sent so far, retries included.
    pub fn requests(&self) -> u32 {
        self.requests.load(Ordering::Relaxed)
    }

    /// The latest `attribution` string the server sent (OpenPowerlifting credit is requested).
    pub fn attribution(&self) -> Option<String> {
        self.attribution.lock().ok().and_then(|a| a.clone())
    }

    /// Calls a tool by name. Any name that is not one of [`Tool::ALL`] is refused with
    /// [`Error::NotAllowed`] before anything is sent.
    pub async fn call_named(&self, name: &str, arguments: Value) -> Result<Value, Error> {
        match Tool::from_name(name) {
            Some(tool) => self.call(tool, arguments).await,
            None => Err(Error::NotAllowed(name.to_owned())),
        }
    }

    /// Calls `tool` and returns its structured result.
    pub async fn call(&self, tool: Tool, arguments: Value) -> Result<Value, Error> {
        if *self.cancel.borrow() {
            return Err(Error::Cancelled);
        }
        tokio::select! {
            r = self.call_with_retries(tool, arguments) => r,
            () = cancelled(self.cancel.clone()) => Err(Error::Cancelled),
        }
    }

    async fn call_with_retries(&self, tool: Tool, arguments: Value) -> Result<Value, Error> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let body = json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": "tools/call",
            "params": {"name": tool.name(), "arguments": arguments},
        })
        .to_string();
        let mut tries = 0;
        loop {
            let outcome = {
                let _permit = self.limiter.turn().await?;
                self.requests.fetch_add(1, Ordering::Relaxed);
                match tokio::time::timeout(self.call_timeout, self.post_once(&body, id)).await {
                    Ok(r) => r,
                    Err(_) => Err(Failure::Retry(Error::NoAnswer(format!(
                        "no complete answer within {} s",
                        self.call_timeout.as_secs_f32()
                    )))),
                }
            };
            match outcome {
                Ok(v) => {
                    if let Some(a) = v.get("attribution").and_then(Value::as_str)
                        && let Ok(mut slot) = self.attribution.lock()
                    {
                        *slot = Some(a.to_owned());
                    }
                    return Ok(v);
                }
                Err(Failure::Fatal(e)) => return Err(e),
                Err(Failure::Retry(e)) if tries >= self.retries => return Err(e),
                Err(Failure::Retry(_)) => {
                    tokio::time::sleep(backoff(self.backoff, tries)).await;
                    tries += 1;
                }
            }
        }
    }

    async fn post_once(&self, body: &str, id: u64) -> Result<Value, Failure> {
        let request = self
            .http
            .post(&self.url)
            .header(CONTENT_TYPE, "application/json")
            .header(ACCEPT, "application/json, text/event-stream")
            .body(body.to_owned());
        let mut response = request.send().await.map_err(|e| Failure::Retry(Error::NoAnswer(describe(&e))))?;
        let status = response.status().as_u16();
        let content_type =
            response.headers().get(CONTENT_TYPE).and_then(|v| v.to_str().ok()).unwrap_or("").to_owned();
        let mut bytes: Vec<u8> = Vec::new();
        loop {
            match response.chunk().await {
                Ok(Some(chunk)) => {
                    if bytes.len() + chunk.len() > MAX_BODY {
                        return Err(Failure::Fatal(Error::Unreadable("answer too large".into())));
                    }
                    bytes.extend_from_slice(&chunk);
                }
                Ok(None) => break,
                Err(_) => return Err(Failure::Retry(Error::NoAnswer("the answer was cut off".into()))),
            }
        }
        match status {
            200..=299 => read_answer(&content_type, &bytes, id),
            500..=599 => Err(Failure::Retry(Error::Status(status))),
            _ => Err(Failure::Fatal(rpc_error_in(&bytes).unwrap_or(Error::Status(status)))),
        }
    }

    async fn call_typed<T: DeserializeOwned>(&self, tool: Tool, arguments: Value) -> Result<T, Error> {
        let v = self.call(tool, arguments).await?;
        serde_json::from_value(v).map_err(|e| Error::Unreadable(format!("{} answer: {e}", tool.name())))
    }

    /// One page of `search_lifters` (25 hits).
    pub async fn search_lifters(&self, q: &str, cursor: Option<&str>) -> Result<SearchPage, Error> {
        let mut args = json!({"q": q});
        if let Some(c) = cursor {
            args["cursor"] = json!(c);
        }
        self.call_typed(Tool::SearchLifters, args).await
    }

    pub async fn get_lifter(&self, slug: &str) -> Result<LifterRecord, Error> {
        self.call_typed(Tool::GetLifter, json!({"slug": slug})).await
    }

    /// One page of a lifter's meets, newest first, as the server sends it.
    pub async fn lifter_meets(&self, slug: &str, cursor: Option<&str>) -> Result<Value, Error> {
        let mut args = json!({"slug": slug});
        if let Some(c) = cursor {
            args["cursor"] = json!(c);
        }
        self.call(Tool::LifterMeets, args).await
    }

    /// Bests and records close to the lifter's own, as the server sends them.
    pub async fn records_in_reach(&self, slug: &str) -> Result<Value, Error> {
        self.call(Tool::RecordsInReach, json!({"slug": slug})).await
    }

    /// Where a total would sit on the rankings board, as the server sends it. `equipment` is
    /// "raw", "single-ply" or "multi-ply".
    pub async fn rank_for_total(
        &self,
        sex: Sex,
        equipment: &str,
        weight_class: &str,
        total_kg: f64,
        federation: Option<&str>,
    ) -> Result<Value, Error> {
        let mut args = json!({"sex": sex.api(), "equipment": equipment, "weight_class": weight_class, "total_kg": total_kg});
        if let Some(f) = federation {
            args["federation"] = json!(f);
        }
        self.call(Tool::RankForTotal, args).await
    }

    /// The server's DOTS. [`crate::dots`] computes the same locally.
    pub async fn dots(&self, sex: Sex, bodyweight_kg: f64, total_kg: f64) -> Result<f64, Error> {
        let v = self.call(Tool::Dots, json!({"sex": sex.api(), "bodyweight_kg": bodyweight_kg, "total_kg": total_kg})).await?;
        v.get("dots").and_then(Value::as_f64).ok_or_else(|| Error::Unreadable("dots answer has no dots".into()))
    }

    /// The server's IPF GL. `equipment` "raw"/"equipped", `event` "full_power"/"bench_only".
    pub async fn goodlift(&self, sex: Sex, bodyweight_kg: f64, total_kg: f64, equipment: &str, event: &str) -> Result<f64, Error> {
        let args = json!({"sex": sex.api(), "bodyweight_kg": bodyweight_kg, "total_kg": total_kg,
            "equipment": equipment, "event": event});
        let v = self.call(Tool::Goodlift, args).await?;
        v.get("gl").and_then(Value::as_f64).ok_or_else(|| Error::Unreadable("goodlift answer has no gl".into()))
    }
}

/// Resolves once `rx` turns true; never, when its sender is gone (nobody can cancel any more).
pub(crate) async fn cancelled(mut rx: watch::Receiver<bool>) {
    if rx.wait_for(|c| *c).await.is_err() {
        std::future::pending::<()>().await;
    }
}

/// `base * 2^tries`, scaled by a random factor in [0.5, 1).
fn backoff(base: Duration, tries: u32) -> Duration {
    let full = base.saturating_mul(1u32 << tries.min(10));
    full.mul_f64(0.5 + 0.5 * unit_random())
}

/// A number in [0, 1) from a xorshift generator seeded by the clock. Only for retry jitter.
fn unit_random() -> f64 {
    static STATE: AtomicU64 = AtomicU64::new(0);
    let mut x = STATE.load(Ordering::Relaxed);
    if x == 0 {
        x = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0x9E37_79B9, |d| d.as_nanos() as u64) | 1;
    }
    x ^= x << 13;
    x ^= x >> 7;
    x ^= x << 17;
    STATE.store(x, Ordering::Relaxed);
    (x >> 11) as f64 / (1u64 << 53) as f64
}

/// A transport error as text, without the URL, with its causes.
fn describe(e: &reqwest::Error) -> String {
    let mut text = if e.is_timeout() { "timed out".to_owned() } else { e.to_string() };
    let mut source = std::error::Error::source(e);
    while let Some(s) = source {
        text.push_str(": ");
        text.push_str(&s.to_string());
        source = s.source();
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_listed_tools_have_names() {
        for t in Tool::ALL {
            assert_eq!(Tool::from_name(t.name()), Some(t));
        }
        for bad in ["rankings", "update_lifter", "delete_meet", "GET_LIFTER", "get_lifter ", ""] {
            assert_eq!(Tool::from_name(bad), None, "{bad}");
        }
    }

    #[test]
    fn backoff_is_jittered_and_grows() {
        let base = Duration::from_millis(100);
        for tries in 0..4 {
            let d = backoff(base, tries);
            let full = base * (1 << tries);
            assert!(d >= full / 2 && d < full, "{d:?} for try {tries}");
        }
    }
}
