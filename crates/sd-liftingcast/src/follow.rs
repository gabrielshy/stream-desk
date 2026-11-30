//! Follows one meet on a background thread and hands updates to a synchronous caller.
//!
//! Flow: GET the database info (`update_seq`), GET `_all_docs?include_docs=true`, then loop on
//! `_changes?feed=longpoll&since=..&include_docs=true&heartbeat=..`. Only GET is ever sent. Public
//! mode reads `<meetId>_readonly` with no Authorization header; password mode reads `<meetId>`.

use std::collections::hash_map::RandomState;
use std::fmt;
use std::hash::BuildHasher;
use std::io;
use std::path::Path;
use std::sync::mpsc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use serde_json::Value;
use tokio::sync::watch;

use crate::http::{AliveMark, CouchClient, HttpError, encode};
use crate::recording::Recorder;
use crate::session::Session;
use crate::store::Store;
use crate::timing::TimingRead;

pub use crate::config::{Access, Config, DEFAULT_BASE_URL, Password};
pub use crate::session::{Status, Update};

#[derive(Clone, Debug, Default)]
struct Control {
    stop: bool,
    platform: Option<String>,
}

/// Handle to the background thread. Dropping it stops the thread and waits for it (promptly: every
/// wait inside the thread also watches for the stop signal).
pub struct Follower {
    updates: mpsc::Receiver<Update>,
    timings: mpsc::Receiver<TimingRead>,
    control: watch::Sender<Control>,
    alive: AliveMark,
    thread: Option<JoinHandle<()>>,
}

impl fmt::Debug for Follower {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Follower").finish_non_exhaustive()
    }
}

/// Starts following the meet on a new thread.
pub fn connect(config: Config) -> Follower {
    start(config, None)
}

/// Like [`connect`], and also writes everything received to a recording at `path` (see
/// [`crate::recording`]). Fails only when the file cannot be created.
pub fn connect_recording(config: Config, path: impl AsRef<Path>) -> io::Result<Follower> {
    let recorder = Recorder::create(path, config.meet_id.clone())?;
    Ok(start(config, Some(recorder)))
}

fn start(config: Config, recorder: Option<Recorder>) -> Follower {
    let (tx, rx) = mpsc::channel();
    let (timing_tx, timings) = mpsc::channel();
    let (control, control_rx) = watch::channel(Control { stop: false, platform: config.platform_id.clone() });
    let alive: AliveMark = AliveMark::default();
    let alive2 = alive.clone();
    let thread = std::thread::Builder::new().name("sd-liftingcast".into()).spawn(move || {
        match tokio::runtime::Builder::new_current_thread().enable_all().build() {
            Ok(rt) => rt.block_on(run(config, tx, timing_tx, control_rx, alive2, recorder)),
            Err(_) => {
                let _ = tx.send(Update::Status(Status::Stopped));
            }
        }
    });
    Follower { updates: rx, timings, control, alive, thread: thread.ok() }
}

impl Follower {
    /// Next pending update, without blocking.
    pub fn try_recv(&self) -> Option<Update> {
        self.updates.try_recv().ok()
    }

    /// All pending updates, without blocking.
    pub fn drain(&self) -> Vec<Update> {
        self.updates.try_iter().collect()
    }

    /// All pending [`TimingRead`]s (see `timing.rs`), without blocking. Drain right after
    /// [`Follower::drain`] so both are stamped with the same poll.
    pub fn drain_timings(&self) -> Vec<TimingRead> {
        self.timings.try_iter().collect()
    }

    /// Follow another platform; a `Meet` update for it follows when its view is known.
    pub fn set_platform(&self, platform_id: impl Into<String>) {
        let id = platform_id.into();
        self.control.send_modify(|c| c.platform = Some(id));
    }

    /// Time since the last successful response or heartbeat; `None` before the first one.
    pub fn data_age(&self) -> Option<Duration> {
        self.alive.lock().ok().and_then(|t| *t).map(|t| t.elapsed())
    }
}

impl Drop for Follower {
    fn drop(&mut self) {
        self.control.send_modify(|c| c.stop = true);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// One-shot blocking GET of `_all_docs?include_docs=true`, returning the raw documents. For the
/// `watch --dump` tool.
pub fn fetch_all_docs(config: &Config) -> Result<Vec<Value>, HttpError> {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| HttpError::Transport(e.to_string()))?;
    let client = CouchClient::new(config, config.idle_timeout(), AliveMark::default())?;
    let all = rt.block_on(client.get_json("/_all_docs?include_docs=true"))?;
    Ok(rows(&all).iter().filter_map(|r| r.get("doc").cloned()).collect())
}

// ---------------------------------------------------------------- the background loop

enum Interrupt {
    Stop,
    Http(HttpError),
}

enum Outcome {
    Fatal(Status),
    Retry { full_reload: bool },
    Stop,
}

/// The shared session plus what only the live loop needs.
struct Live {
    s: Session,
    origin: Instant,
    recorder: Option<Recorder>,
}

impl Live {
    fn now(&self) -> Duration {
        self.origin.elapsed()
    }

    fn tick(&mut self) {
        let now = self.now();
        if self.s.clock_running() {
            self.s.emit(now);
        }
        self.s.flush_roster(now);
    }
}

async fn run(
    config: Config,
    tx: mpsc::Sender<Update>,
    timing_tx: mpsc::Sender<TimingRead>,
    mut control: watch::Receiver<Control>,
    alive: AliveMark,
    recorder: Option<Recorder>,
) {
    let platform = control.borrow().platform.clone();
    let mut s = Session::new(tx, platform);
    s.forward_timings(timing_tx);
    let mut live = Live { s, origin: Instant::now(), recorder };
    live.s.status(Status::Connecting);
    let client = match CouchClient::new(&config, config.idle_timeout(), alive) {
        Ok(c) => c,
        Err(_) => {
            live.s.status(Status::Stopped);
            return;
        }
    };

    let mut since: Option<String> = None;
    let mut outage: Option<Instant> = None;
    let mut failures: u32 = 0;
    loop {
        let result = match since.clone() {
            None => full_load(&client, &mut live, &mut control).await,
            Some(seq) => poll_changes(&client, &mut live, &mut control, &seq, &config).await,
        };
        if let (Err(Interrupt::Http(e)), Some(r)) = (&result, live.recorder.as_mut()) {
            r.error(&e.to_string());
        }
        let outcome = match result {
            Ok(seq) => {
                since = Some(seq);
                outage = None;
                failures = 0;
                live.s.status(Status::Live);
                continue;
            }
            Err(Interrupt::Stop) => Outcome::Stop,
            Err(Interrupt::Http(HttpError::Auth(_))) if config.is_public() => Outcome::Fatal(Status::NotPublic),
            Err(Interrupt::Http(HttpError::Auth(_))) => Outcome::Fatal(Status::AuthFailed),
            Err(Interrupt::Http(HttpError::NotFound)) => Outcome::Fatal(Status::MeetNotFound),
            // 400 on `_changes` most likely means a `since` the server no longer accepts.
            Err(Interrupt::Http(HttpError::Status(400))) => Outcome::Retry { full_reload: true },
            Err(Interrupt::Http(_)) => Outcome::Retry { full_reload: false },
        };
        match outcome {
            Outcome::Stop => break,
            Outcome::Fatal(status) => {
                live.s.status(status);
                return;
            }
            Outcome::Retry { full_reload } => {
                let start = *outage.get_or_insert_with(Instant::now);
                if full_reload || start.elapsed() >= config.full_reload_after {
                    since = None;
                }
                live.s.status(Status::Reconnecting { since_secs: start.elapsed().as_secs() });
                let delay = backoff(failures, config.backoff_min, config.backoff_max);
                failures = failures.saturating_add(1);
                if wait(&mut live, &mut control, delay).await.is_err() {
                    break;
                }
            }
        }
    }
    live.s.status(Status::Stopped);
}

async fn full_load(
    client: &CouchClient,
    live: &mut Live,
    control: &mut watch::Receiver<Control>,
) -> Result<String, Interrupt> {
    let info = request(client, "", live, control).await?;
    let seq = info.get("update_seq").and_then(seq_string).unwrap_or_else(|| "0".to_owned());
    let all = request(client, "/_all_docs?include_docs=true", live, control).await?;
    if !all.get("rows").is_some_and(Value::is_array) {
        return Err(Interrupt::Http(HttpError::Body("_all_docs has no rows".into())));
    }
    let docs: Vec<Value> = rows(&all).iter().filter_map(|r| r.get("doc").cloned()).collect();
    if let Some(r) = live.recorder.as_mut() {
        r.snapshot(&seq, &docs);
    }
    let mut store = Store::new();
    for doc in &docs {
        store.apply(doc);
    }
    live.s.store = store;
    let now = live.now();
    live.s.loaded(now);
    Ok(seq)
}

async fn poll_changes(
    client: &CouchClient,
    live: &mut Live,
    control: &mut watch::Receiver<Control>,
    since: &str,
    config: &Config,
) -> Result<String, Interrupt> {
    let path = format!(
        "/_changes?feed=longpoll&since={}&include_docs=true&heartbeat={}",
        encode(since),
        config.heartbeat.as_millis()
    );
    let v = request(client, &path, live, control).await?;
    let results = v.get("results").and_then(Value::as_array).map(Vec::as_slice).unwrap_or(&[]);
    let mut changed = false;
    for row in results {
        if let Some(r) = live.recorder.as_mut() {
            r.change(row);
        }
        changed |= live.s.store.apply_change(row);
    }
    let last = v
        .get("last_seq")
        .and_then(seq_string)
        .or_else(|| results.last().and_then(|r| r.get("seq")).and_then(seq_string))
        .unwrap_or_else(|| since.to_owned());
    if changed {
        let now = live.now();
        live.s.changed(now);
    }
    Ok(last)
}

/// Runs one GET while ticking the clock every second and watching the control channel.
async fn request(
    client: &CouchClient,
    path: &str,
    live: &mut Live,
    control: &mut watch::Receiver<Control>,
) -> Result<Value, Interrupt> {
    let fut = client.get_json(path);
    tokio::pin!(fut);
    let mut tick = tokio::time::interval(Duration::from_secs(1));
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        tokio::select! {
            r = &mut fut => return r.map_err(Interrupt::Http),
            _ = tick.tick() => live.tick(),
            changed = control.changed() => on_control(changed.is_ok(), live, control)?,
        }
    }
}

/// Sleeps for `delay` while ticking and watching the control channel.
async fn wait(live: &mut Live, control: &mut watch::Receiver<Control>, delay: Duration) -> Result<(), Interrupt> {
    let sleep = tokio::time::sleep(delay);
    tokio::pin!(sleep);
    let mut tick = tokio::time::interval(Duration::from_secs(1));
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        tokio::select! {
            _ = &mut sleep => return Ok(()),
            _ = tick.tick() => live.tick(),
            changed = control.changed() => on_control(changed.is_ok(), live, control)?,
        }
    }
}

fn on_control(ok: bool, live: &mut Live, control: &watch::Receiver<Control>) -> Result<(), Interrupt> {
    let c = control.borrow().clone();
    if !ok || c.stop {
        return Err(Interrupt::Stop);
    }
    let now = live.now();
    live.s.set_platform(c.platform, now);
    Ok(())
}

fn rows(all_docs: &Value) -> &[Value] {
    all_docs.get("rows").and_then(Value::as_array).map(Vec::as_slice).unwrap_or(&[])
}

/// CouchDB 1.x seqs are numbers, 2.x+ are opaque strings.
fn seq_string(v: &Value) -> Option<String> {
    match v {
        Value::String(s) if !s.is_empty() => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

/// `min * 2^failures` capped at `max`, then jittered to between half and all of that.
fn backoff(failures: u32, min: Duration, max: Duration) -> Duration {
    let base = min.saturating_mul(1u32.checked_shl(failures.min(16)).unwrap_or(u32::MAX)).min(max);
    let half = base / 2;
    let span = u64::try_from((base - half).as_millis()).unwrap_or(0);
    let jitter = if span == 0 { 0 } else { RandomState::new().hash_one(Instant::now()) % (span + 1) };
    half + Duration::from_millis(jitter)
}
