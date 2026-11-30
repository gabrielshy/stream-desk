//! Live timings to Attempt (`ATTEMPT-LIVE-TIMINGS-SPEC.md`): follows a meet's timestamp log and
//! posts every line after the last acknowledged one, on the module's own thread.
//!
//! The one place in the crate that writes to Attempt. Everything else here only reads.
//!
//! * The log file is the queue and the source of truth. `seq` is a line's 1-based number in the
//!   file, counting every complete line (one ending in a newline), unreadable ones included; a
//!   last line without its newline is still being written and waits.
//! * Each event is the log line read back with `sd_core::timings::parse_line` and written again
//!   with `to_line`, minus `lifter_name`, plus `seq`. Only the fields the log format knows can
//!   leave: anything else on a line (or a line that does not read) is never sent.
//! * Only a real meet's log is followed: the file must be named
//!   `sd_core::timings::log_file_name(meet_id, false)`. A rehearsal log (a recorded meet) is
//!   refused before anything is read or sent, also for the dry run.
//! * Batches of at most [`MAX_EVENTS`] events and [`MAX_BYTES`] bytes; at most one request per
//!   [`LiveConfig::pace`]; nothing while there is nothing new.
//! * Any other answer than a 200 is Attempt's only when its body is JSON with `error.code`.
//!   Otherwise (Cloudflare's HTML page, say) it never reached Attempt: a 4xx stops sending as
//!   [`State::Blocked`] (the key is not judged), a 429 or 5xx is retried as below, marked
//!   `blocked`. Such a body is never shown.
//! * A 200 with `accepted_through_seq` null or missing (Attempt's answer to an empty batch)
//!   is not an error. For a batch with events it leaves the cursor and retries the batch later,
//!   since nothing says what was stored.
//! * 200: `skipped` (lines Attempt dropped as malformed; missing is 0) is added to a running
//!   total and the cursor advances as usual. `accepted_through_seq` is kept in `<id>-sent.json` next to the log (written to a temp
//!   file, then renamed), with the unknown attempt refs so the count survives a restart.
//!   `unknown_attempt_refs: null` keeps the last count. 401 / 403: stop until the key changes or
//!   the target is set again. 413: half the batch, again. 422 and any other 4xx: stop, show why,
//!   cursor unchanged; the operator is shown the error body's `error.message` (plain text, cut
//!   short). 429, 5xx, no answer, an unreadable 200: retry after 2 s, 4 s, ... up to
//!   60 s, or after `Retry-After` (seconds) when the answer has one.
//! * A log with fewer lines than the cursor is another log: the cursor goes back to 0. Resending
//!   is harmless (Attempt is idempotent).
//!
//! The key is a [`Key`], whose `Debug` hides it; its format (`ltk_` + 43 characters) is not
//! checked here, only hinted in the app's UI ([`looks_like_key`]), so a format change on
//! Attempt's side does not stop sending. It is only ever put in the `Authorization`
//! header, never in a [`Report`], a file or an error text.

use std::collections::BTreeSet;
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::Duration;

use reqwest::header::{AUTHORIZATION, CONTENT_TYPE, RETRY_AFTER};
use sd_core::timings::{self, Event};
use serde_json::{Value, json};
use tokio::sync::mpsc as tmpsc;
use tokio::time::Instant;

/// Attempt's endpoint. Used only by the running app, when the operator switches sending on or
/// presses the dry run. Tests give a local fake's address instead.
pub const LIVE_URL: &str = "https://attemptpl.com/api/broadcasts/live-timings";
/// Sent on every request.
pub const USER_AGENT: &str = concat!("StreamDesk/", env!("CARGO_PKG_VERSION"));
/// Events per request at most (Attempt takes 500).
pub const MAX_EVENTS: usize = 200;
/// Bytes per request body at most (Attempt takes 256 KB).
pub const MAX_BYTES: usize = 192 * 1024;
/// Longest server message kept for the operator.
const MESSAGE_MAX: usize = 160;
/// Largest answer read.
const ANSWER_MAX: usize = 256 * 1024;

/// The meet's key from Attempt. `Debug` shows `Key(***)`; there is no `Display`.
#[derive(Clone, PartialEq, Eq)]
pub struct Key(String);

impl Key {
    pub fn new(value: impl Into<String>) -> Key {
        Key(value.into().trim().to_owned())
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn expose(&self) -> &str {
        &self.0
    }
}

/// The key looks like Attempt's: `ltk_` followed by 43 characters (spec section 2). A hint for
/// the operator only; nothing here refuses a key that does not.
pub fn looks_like_key(text: &str) -> bool {
    let t = text.trim();
    t.strip_prefix("ltk_").is_some_and(|rest| rest.chars().count() == 43 && rest.chars().all(|c| !c.is_whitespace()))
}

impl fmt::Debug for Key {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Key(***)")
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct LiveConfig {
    /// The endpoint ([`LIVE_URL`]; tests: a fake on 127.0.0.1).
    pub url: String,
    pub user_agent: String,
    /// One whole request, connect to last byte (default 15 s).
    pub timeout: Duration,
    /// At most one request per this long (default 2 s).
    pub pace: Duration,
    /// How often the log is looked at when everything is sent (default 1 s).
    pub watch: Duration,
    /// First retry wait (2 s), doubling up to `retry_cap` (60 s).
    pub retry_first: Duration,
    pub retry_cap: Duration,
    pub max_events: usize,
    pub max_bytes: usize,
}

impl Default for LiveConfig {
    fn default() -> LiveConfig {
        LiveConfig {
            url: LIVE_URL.to_owned(),
            user_agent: USER_AGENT.to_owned(),
            timeout: Duration::from_secs(15),
            pace: Duration::from_secs(2),
            watch: Duration::from_secs(1),
            retry_first: Duration::from_secs(2),
            retry_cap: Duration::from_secs(60),
            max_events: MAX_EVENTS,
            max_bytes: MAX_BYTES,
        }
    }
}

/// What to send: one meet's log, with its key and the operator's video ids.
#[derive(Clone, PartialEq)]
pub struct Target {
    pub meet_id: String,
    pub log: PathBuf,
    pub key: Key,
    pub video_ids: Vec<String>,
}

impl fmt::Debug for Target {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Target").field("meet_id", &self.meet_id).field("log", &self.log).field("key", &self.key).field("video_ids", &self.video_ids).finish()
    }
}

/// `<id>-sent.json`, next to the log.
pub fn cursor_path(log: &Path, meet_id: &str) -> PathBuf {
    log.with_file_name(format!("{}-sent.json", timings::safe_id(meet_id)))
}

/// The log is the real meet's (`<id>.jsonl`), not a rehearsal's.
pub fn is_real_log(meet_id: &str, log: &Path) -> bool {
    log.file_name().and_then(|n| n.to_str()) == Some(timings::log_file_name(meet_id, false).as_str())
}

// ---------------------------------------------------------------- the body (pure)

/// Every complete line of the log as (seq, event); `None` for a line that does not read.
pub fn numbered(text: &str) -> Vec<(u64, Option<Event>)> {
    let complete = match text.rfind('\n') {
        Some(i) => &text[..=i],
        None => "",
    };
    complete.lines().zip(1u64..).map(|(line, seq)| (seq, timings::parse_line(line))).collect()
}

/// One event as sent: the log line without `lifter_name`, plus `seq`.
pub fn event_json(seq: u64, e: &Event) -> Value {
    let mut v: Value = serde_json::from_str(&timings::to_line(e)).unwrap_or(Value::Null);
    if let Some(o) = v.as_object_mut() {
        o.remove("lifter_name");
        o.insert("seq".into(), json!(seq));
    }
    v
}

/// The request body. `dry_run` appears only when asked for.
pub fn body(meet_id: &str, video_ids: &[String], events: &[Value], dry_run: bool) -> String {
    let mut v = json!({
        "format": "attempt-timings-live",
        "version": 1,
        "meet": {"source": "liftingcast", "meet_id": meet_id},
        "youtube_video_ids": video_ids,
        "events": events,
    });
    if dry_run {
        v["dry_run"] = json!(true);
    }
    v.to_string()
}

/// The first batch of `events`: at most `max_events` and a body of at most `max_bytes` (always
/// at least one event when there is one). Returns the body, how many events it holds and the
/// highest seq in it.
fn batch(t: &Target, events: &[(u64, Value)], max_events: usize, max_bytes: usize, dry_run: bool) -> (String, usize, u64) {
    let mut n = events.len().min(max_events.max(1));
    loop {
        let values: Vec<Value> = events[..n].iter().map(|(_, v)| v.clone()).collect();
        let text = body(&t.meet_id, &t.video_ids, &values, dry_run);
        if text.len() <= max_bytes || n <= 1 {
            return (text, n, events[..n].last().map_or(0, |(s, _)| *s));
        }
        n = (n / 2).max(1);
    }
}

// ---------------------------------------------------------------- the cursor file

#[derive(Clone, Debug, Default, PartialEq)]
struct Cursor {
    seq: u64,
    unknown: BTreeSet<String>,
}

fn load_cursor(path: &Path) -> Cursor {
    let Ok(text) = std::fs::read_to_string(path) else { return Cursor::default() };
    let Ok(v) = serde_json::from_str::<Value>(&text) else { return Cursor::default() };
    let seq = v.get("accepted_through_seq").and_then(Value::as_u64).unwrap_or(0);
    let unknown = v.get("unknown_attempt_refs").and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_str).map(str::to_owned).collect()).unwrap_or_default();
    Cursor { seq, unknown }
}

fn save_cursor(path: &Path, meet_id: &str, c: &Cursor) -> Result<(), String> {
    let text = json!({"meet_id": meet_id, "accepted_through_seq": c.seq, "unknown_attempt_refs": c.unknown}).to_string() + "\n";
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, text.as_bytes()).and_then(|()| std::fs::rename(&tmp, path)).map_err(|e| e.to_string())
}

// ---------------------------------------------------------------- reports

/// Where sending stands.
#[derive(Clone, Debug, PartialEq)]
pub enum State {
    /// No target.
    Off,
    /// Not a real meet's log: nothing is read or sent.
    Refused,
    /// Events are waiting and going out.
    Sending,
    /// Everything logged is acknowledged.
    UpToDate,
    /// The last request failed; the next try is after `wait`. `busy`: 429. `blocked`: the answer
    /// was not Attempt's (no JSON `error.code`): Cloudflare or something else on the way.
    Retrying { busy: bool, blocked: bool, wait: Duration },
    /// 401 or 403 from Attempt itself. Stopped until the key changes or sending is switched off
    /// and on.
    KeyRefused { status: u16 },
    /// A 4xx that did not come from Attempt (no JSON `error.code`, e.g. Cloudflare's HTML page):
    /// the request never reached Attempt. Stopped like a refused key, but the key is not judged.
    Blocked { status: u16 },
    /// 422 or another 4xx: stopped, cursor unchanged. `message` is Attempt's, cut short.
    Rejected { status: u16, message: String },
}

#[derive(Clone, Debug, PartialEq)]
pub struct Status {
    pub state: State,
    /// Readable events acknowledged (seq up to the cursor).
    pub sent: usize,
    pub through_seq: u64,
    /// Attempt refs Attempt did not recognise, as last reported.
    pub unknown: usize,
    /// Since this target was set: `called` events stored and unchanged.
    pub stored: u64,
    pub unchanged: u64,
    /// Since this target was set: lines Attempt found malformed and dropped (`skipped`). They
    /// are still covered by `accepted_through_seq`.
    pub skipped: u64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct DryRun {
    /// Events sent; 0 for a log with nothing in it yet (the key and meet were still checked).
    pub events: usize,
    /// Lines Attempt would drop as malformed.
    pub skipped: u64,
    /// `None`: Attempt could not check them just then (`null`).
    pub unknown: Option<usize>,
}

/// Why a dry run did not get through, in the same terms as [`State`].
#[derive(Clone, Debug, PartialEq)]
pub enum DryRunError {
    Refused,
    KeyRefused { status: u16 },
    Blocked { status: u16 },
    Rejected { status: u16, message: String },
    NoAnswer { busy: bool, blocked: bool, why: String },
}

#[derive(Clone, Debug, PartialEq)]
pub enum Report {
    Status(Status),
    /// Attempt answered 200 to this meet's key (live or dry run), so the key is good to keep.
    KeyAccepted { meet_id: String },
    DryRun(Result<DryRun, DryRunError>),
}

// ---------------------------------------------------------------- one request

enum Answer {
    /// `through`: `None` when the answer has no `accepted_through_seq` (null or missing).
    Ok { through: Option<u64>, stored: u64, unchanged: u64, skipped: u64, unknown: Option<Vec<String>> },
    Key(u16),
    /// A 4xx that is not Attempt's JSON error.
    Blocked(u16),
    TooLarge,
    Rejected(u16, String),
    Retry { busy: bool, blocked: bool, after: Option<Duration>, why: String },
}

/// The body is one of Attempt's own errors: JSON with a string `error.code`. Anything else (an
/// HTML page from Cloudflare, an empty body) did not come from Attempt.
fn from_attempt(bytes: &[u8]) -> bool {
    serde_json::from_slice::<Value>(bytes).ok().is_some_and(|v| v.pointer("/error/code").is_some_and(Value::is_string))
}

fn message(bytes: &[u8]) -> String {
    let text = String::from_utf8_lossy(bytes);
    let from_json = serde_json::from_str::<Value>(&text).ok().and_then(|v| {
        ["message", "error", "detail"].iter().find_map(|k| match v.get(*k) {
            Some(Value::String(s)) => Some(s.clone()),
            Some(Value::Object(o)) => o.get("message").and_then(Value::as_str).map(str::to_owned),
            _ => None,
        })
    });
    let m = from_json.unwrap_or_else(|| text.trim().to_owned());
    let m: String = m.split_whitespace().collect::<Vec<_>>().join(" ").chars().filter(|c| !c.is_control()).collect();
    if m.chars().count() > MESSAGE_MAX { m.chars().take(MESSAGE_MAX).collect::<String>() + "..." } else { m }
}

fn describe(e: &reqwest::Error) -> String {
    if e.is_timeout() {
        "timed out".into()
    } else if e.is_connect() {
        "could not connect".into()
    } else {
        "the connection failed".into()
    }
}

async fn post(http: &reqwest::Client, cfg: &LiveConfig, key: &Key, text: String) -> Answer {
    let request = http.post(&cfg.url).header(CONTENT_TYPE, "application/json").header(AUTHORIZATION, format!("Bearer {}", key.expose())).body(text);
    let mut response = match request.send().await {
        Ok(r) => r,
        Err(e) => return Answer::Retry { busy: false, blocked: false, after: None, why: describe(&e) },
    };
    let status = response.status().as_u16();
    let after = response.headers().get(RETRY_AFTER).and_then(|v| v.to_str().ok()).and_then(|s| s.trim().parse::<u64>().ok()).map(Duration::from_secs);
    let mut bytes = Vec::new();
    loop {
        match response.chunk().await {
            Ok(Some(c)) if bytes.len() + c.len() <= ANSWER_MAX => bytes.extend_from_slice(&c),
            Ok(Some(_)) => break,
            Ok(None) => break,
            Err(_) => return Answer::Retry { busy: false, blocked: false, after, why: "the answer was cut off".into() },
        }
    }
    match status {
        200..=299 => {
            // Not a JSON object: not the expected answer, retried.
            let Some(v) = serde_json::from_slice::<Value>(&bytes).ok().filter(Value::is_object) else {
                return Answer::Retry { busy: false, blocked: false, after, why: "the answer could not be read".into() };
            };
            let through = v.get("accepted_through_seq").and_then(Value::as_u64);
            let n = |k: &str| v.get(k).and_then(Value::as_u64).unwrap_or(0);
            let unknown = v.get("unknown_attempt_refs").and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_str).map(str::to_owned).collect());
            // A missing `skipped` is 0.
            Answer::Ok { through, stored: n("stored"), unchanged: n("unchanged"), skipped: n("skipped"), unknown }
        }
        429 => Answer::Retry { busy: true, blocked: !from_attempt(&bytes), after, why: "HTTP 429".into() },
        500..=599 => Answer::Retry { busy: false, blocked: !from_attempt(&bytes), after, why: format!("HTTP {status}") },
        // Never Attempt's: its body (an HTML page, say) is not read further or shown.
        _ if !from_attempt(&bytes) => Answer::Blocked(status),
        401 | 403 => Answer::Key(status),
        413 => Answer::TooLarge,
        // Plain text for the operator; the key never, even if a server echoed it.
        _ => Answer::Rejected(status, message(&bytes).replace(key.expose(), "***")),
    }
}

// ---------------------------------------------------------------- the sender

enum Cmd {
    Set(Option<Target>),
    DryRun(Target),
}

/// The sender's thread. Dropping it ends the thread after its current request (not waited for,
/// so quitting never waits on Attempt).
pub struct Sender {
    cmds: tmpsc::UnboundedSender<Cmd>,
    reports: mpsc::Receiver<Report>,
}

impl fmt::Debug for Sender {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Sender").finish_non_exhaustive()
    }
}

/// Starts the thread. It sends nothing until [`Sender::set`] or [`Sender::dry_run`].
pub fn start(config: LiveConfig) -> Sender {
    let (cmds, rx) = tmpsc::unbounded_channel();
    let (tx, reports) = mpsc::channel();
    let spawned = std::thread::Builder::new().name("sd-attempt-live".into()).spawn(move || {
        if let Ok(rt) = tokio::runtime::Builder::new_current_thread().enable_all().build() {
            rt.block_on(run(config, rx, tx));
        }
    });
    drop(spawned);
    Sender { cmds, reports }
}

impl Sender {
    /// Follow this meet's log (`None`: stop). The same meet, log and key again only updates the
    /// video ids, so a stop for a refused key holds until the key changes or `None` comes first.
    pub fn set(&self, target: Option<Target>) {
        let _ = self.cmds.send(Cmd::Set(target));
    }

    /// Sends everything in the log with `"dry_run": true`, in batches; no cursor changes.
    pub fn dry_run(&self, target: Target) {
        let _ = self.cmds.send(Cmd::DryRun(target));
    }

    pub fn try_recv(&self) -> Option<Report> {
        self.reports.try_recv().ok()
    }

    pub fn recv_timeout(&self, d: Duration) -> Option<Report> {
        self.reports.recv_timeout(d).ok()
    }
}

struct Active {
    target: Target,
    cursor_file: PathBuf,
    cursor: Cursor,
    batch_max: usize,
    next_at: Instant,
    failures: u32,
    stopped: bool,
    state: State,
    stored: u64,
    unchanged: u64,
    skipped: u64,
    sent: usize,
    key_said: bool,
    /// When the last request went out: the next one waits until `pace` after it.
    last_post: Option<Instant>,
}

impl Active {
    fn new(target: Target, cfg: &LiveConfig) -> Active {
        let cursor_file = cursor_path(&target.log, &target.meet_id);
        let refused = !is_real_log(&target.meet_id, &target.log);
        let cursor = if refused { Cursor::default() } else { load_cursor(&cursor_file) };
        Active {
            target,
            cursor_file,
            cursor,
            batch_max: cfg.max_events.max(1),
            next_at: Instant::now(),
            failures: 0,
            stopped: refused,
            state: if refused { State::Refused } else { State::Sending },
            stored: 0,
            unchanged: 0,
            skipped: 0,
            sent: 0,
            key_said: false,
            last_post: None,
        }
    }

    fn status(&self) -> Status {
        Status { state: self.state.clone(), sent: self.sent, through_seq: self.cursor.seq, unknown: self.cursor.unknown.len(), stored: self.stored, unchanged: self.unchanged, skipped: self.skipped }
    }
}

fn off() -> Status {
    Status { state: State::Off, sent: 0, through_seq: 0, unknown: 0, stored: 0, unchanged: 0, skipped: 0 }
}

fn read_log(path: &Path) -> String {
    std::fs::read(path).map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default()
}

fn wait_for(cfg: &LiveConfig, failures: u32, after: Option<Duration>) -> Duration {
    match after {
        Some(a) => a.max(cfg.pace).min(Duration::from_secs(600)),
        None => cfg.retry_first.saturating_mul(1u32 << failures.saturating_sub(1).min(16)).min(cfg.retry_cap),
    }
}

async fn run(cfg: LiveConfig, mut cmds: tmpsc::UnboundedReceiver<Cmd>, out: mpsc::Sender<Report>) {
    let http = match reqwest::Client::builder().user_agent(cfg.user_agent.clone()).timeout(cfg.timeout).connect_timeout(cfg.timeout).build() {
        Ok(h) => h,
        Err(_) => return,
    };
    let mut active: Option<Active> = None;
    let mut said: Option<Status> = None;
    loop {
        let wake = active.as_ref().filter(|a| !a.stopped).map(|a| a.next_at);
        let cmd = tokio::select! {
            c = cmds.recv() => match c {
                Some(c) => Some(c),
                None => return,
            },
            () = async {
                match wake {
                    Some(at) => tokio::time::sleep_until(at).await,
                    None => std::future::pending().await,
                }
            } => None,
        };
        match cmd {
            Some(Cmd::Set(None)) => active = None,
            Some(Cmd::Set(Some(t))) => match &mut active {
                Some(a) if a.target.meet_id == t.meet_id && a.target.log == t.log && a.target.key == t.key => a.target.video_ids = t.video_ids,
                _ => active = Some(Active::new(t, &cfg)),
            },
            Some(Cmd::DryRun(t)) => {
                let r = dry_run(&http, &cfg, &t).await;
                if r.is_ok() {
                    let _ = out.send(Report::KeyAccepted { meet_id: t.meet_id.clone() });
                }
                let _ = out.send(Report::DryRun(r));
            }
            None => {
                if let Some(a) = &mut active {
                    step(&http, &cfg, a, &out).await;
                }
            }
        }
        let now = active.as_ref().map_or_else(off, Active::status);
        if said.as_ref() != Some(&now) {
            if out.send(Report::Status(now.clone())).is_err() {
                return;
            }
            said = Some(now);
        }
    }
}

/// Looks at the log and sends the next batch, if any.
async fn step(http: &reqwest::Client, cfg: &LiveConfig, a: &mut Active, out: &mpsc::Sender<Report>) {
    let lines = numbered(&read_log(&a.target.log));
    if (lines.len() as u64) < a.cursor.seq {
        a.cursor = Cursor::default();
        let _ = save_cursor(&a.cursor_file, &a.target.meet_id, &a.cursor);
    }
    a.sent = lines.iter().filter(|(s, e)| *s <= a.cursor.seq && e.is_some()).count();
    let pending: Vec<(u64, Value)> = lines.iter().filter(|(s, _)| *s > a.cursor.seq).filter_map(|(s, e)| e.as_ref().map(|e| (*s, event_json(*s, e)))).collect();
    if pending.is_empty() {
        // Unreadable lines after the cursor are never sent; the cursor stays Attempt's.
        a.failures = 0;
        a.state = State::UpToDate;
        a.next_at = Instant::now() + cfg.watch;
        return;
    }
    if let Some(due) = a.last_post.map(|l| l + cfg.pace)
        && due > Instant::now()
    {
        a.next_at = due;
        return;
    }
    let (text, n, top) = batch(&a.target, &pending, a.batch_max, cfg.max_bytes, false);
    a.last_post = Some(Instant::now());
    let answer = post(http, cfg, &a.target.key, text).await;
    let now = Instant::now();
    match answer {
        // A 200 without `accepted_through_seq` for a batch with events: nothing says what was
        // stored, so the cursor stays and the batch goes again later (resending is harmless).
        Answer::Ok { through: None, .. } => {
            a.failures += 1;
            let wait = wait_for(cfg, a.failures, None);
            a.state = State::Retrying { busy: false, blocked: false, wait };
            a.next_at = now + wait;
        }
        Answer::Ok { through: Some(through), stored, unchanged, skipped, unknown } => {
            a.failures = 0;
            a.cursor.seq = through.clamp(a.cursor.seq, top);
            if let Some(u) = unknown {
                a.cursor.unknown.extend(u);
            }
            let _ = save_cursor(&a.cursor_file, &a.target.meet_id, &a.cursor);
            a.stored += stored;
            a.unchanged += unchanged;
            a.skipped += skipped;
            a.sent = lines.iter().filter(|(s, e)| *s <= a.cursor.seq && e.is_some()).count();
            a.state = if n < pending.len() { State::Sending } else { State::UpToDate };
            a.next_at = now + cfg.pace;
            if !a.key_said {
                a.key_said = true;
                let _ = out.send(Report::KeyAccepted { meet_id: a.target.meet_id.clone() });
            }
        }
        Answer::Key(status) => {
            a.stopped = true;
            a.state = State::KeyRefused { status };
        }
        Answer::Blocked(status) => {
            a.stopped = true;
            a.state = State::Blocked { status };
        }
        Answer::TooLarge if n > 1 => {
            a.batch_max = (n / 2).max(1);
            a.next_at = now + cfg.pace;
        }
        Answer::TooLarge => {
            a.stopped = true;
            a.state = State::Rejected { status: 413, message: "Attempt says one event is too large".into() };
        }
        Answer::Rejected(status, message) => {
            a.stopped = true;
            a.state = State::Rejected { status, message };
        }
        Answer::Retry { busy, blocked, after, why: _ } => {
            a.failures += 1;
            let wait = wait_for(cfg, a.failures, after);
            a.state = State::Retrying { busy, blocked, wait };
            a.next_at = now + wait;
        }
    }
}

async fn dry_run(http: &reqwest::Client, cfg: &LiveConfig, t: &Target) -> Result<DryRun, DryRunError> {
    if !is_real_log(&t.meet_id, &t.log) {
        return Err(DryRunError::Refused);
    }
    let events: Vec<(u64, Value)> = numbered(&read_log(&t.log)).into_iter().filter_map(|(s, e)| e.map(|e| (s, event_json(s, &e)))).collect();
    let mut at = 0;
    let mut max = cfg.max_events.max(1);
    let mut done = DryRun { events: 0, skipped: 0, unknown: Some(0) };
    let mut unknown = BTreeSet::new();
    let mut first = true;
    // An empty log still sends one (empty) batch: the key and the meet are checked.
    while first || at < events.len() {
        if !first {
            tokio::time::sleep(cfg.pace).await;
        }
        first = false;
        let (text, n, _) = if events.is_empty() { (body(&t.meet_id, &t.video_ids, &[], true), 0, 0) } else { batch(t, &events[at..], max, cfg.max_bytes, true) };
        match post(http, cfg, &t.key, text).await {
            Answer::Ok { unknown: u, skipped, .. } => {
                at += n;
                done.events += n;
                done.skipped += skipped;
                match u {
                    Some(u) => unknown.extend(u),
                    None => done.unknown = None,
                }
            }
            Answer::Key(status) => return Err(DryRunError::KeyRefused { status }),
            Answer::Blocked(status) => return Err(DryRunError::Blocked { status }),
            Answer::TooLarge if n > 1 => max = (n / 2).max(1),
            Answer::TooLarge => return Err(DryRunError::Rejected { status: 413, message: "Attempt says one event is too large".into() }),
            Answer::Rejected(status, message) => return Err(DryRunError::Rejected { status, message }),
            Answer::Retry { busy, blocked, why, .. } => return Err(DryRunError::NoAnswer { busy, blocked, why }),
        }
    }
    if done.unknown.is_some() {
        done.unknown = Some(unknown.len());
    }
    Ok(done)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn key_debug_hides_it() {
        let k = Key::new(" sk_live_secret ");
        assert_eq!(format!("{k:?}"), "Key(***)");
        assert_eq!(k.expose(), "sk_live_secret");
        let t = Target { meet_id: "m".into(), log: "m.jsonl".into(), key: k, video_ids: vec![] };
        assert!(!format!("{t:?}").contains("sk_live_secret"));
    }

    #[test]
    fn numbering_counts_every_complete_line_and_waits_for_a_torn_one() {
        let ok = r#"{"t":"2026-12-19T14:55:00.000Z","event":"stream_started","source":"obs"}"#;
        let text = format!("{ok}\ngarbage\n\n{ok}\n{{\"t\":\"2026");
        let n = numbered(&text);
        assert_eq!(n.iter().map(|(s, e)| (*s, e.is_some())).collect::<Vec<_>>(), [(1, true), (2, false), (3, false), (4, true)]);
        assert!(numbered("no newline yet").is_empty());
    }

    #[test]
    fn retry_waits_double_up_to_the_cap_and_honour_retry_after() {
        let cfg = LiveConfig::default();
        let w: Vec<u64> = (1..=8).map(|f| wait_for(&cfg, f, None).as_secs()).collect();
        assert_eq!(w, [2, 4, 8, 16, 32, 60, 60, 60]);
        assert_eq!(wait_for(&cfg, 3, Some(Duration::from_secs(30))), Duration::from_secs(30));
        assert_eq!(wait_for(&cfg, 1, Some(Duration::ZERO)), cfg.pace);
    }

    #[test]
    fn the_key_hint_wants_ltk_and_43_characters() {
        let good = format!("ltk_{}", "A1b2C3d4E5".repeat(4) + "xyz");
        assert!(looks_like_key(&good));
        assert!(looks_like_key(&format!("  {good}
")), "whitespace around is trimmed");
        for bad in [String::new(), "ltk_".into(), format!("ltk_{}", "a".repeat(42)), format!("ltk_{}", "a".repeat(44)), format!("ltx_{}", "a".repeat(43)), format!("ltk_{} {}", "a".repeat(21), "a".repeat(21))] {
            assert!(!looks_like_key(&bad), "{bad}");
        }
        // Only a hint: a key of another shape is still a key.
        assert_eq!(Key::new(" other-format ").expose(), "other-format");
    }

    #[test]
    fn error_messages_are_plain_and_short() {
        assert_eq!(message(br#"{"error":{"code":"invalid_body","message":"events[3].t is not a time"}}"#), "events[3].t is not a time");
        assert_eq!(message(b"line one\n\tline two\x07"), "line one line two");
        let long = format!(r#"{{"error":{{"code":"x","message":"{}"}}}}"#, "w".repeat(400));
        assert_eq!(message(long.as_bytes()).chars().count(), MESSAGE_MAX + 3);
    }

    #[test]
    fn only_the_real_log_is_followed() {
        assert!(is_real_log("mdemo0000001", Path::new("C:/x/timings/mdemo0000001.jsonl")));
        assert!(!is_real_log("mdemo0000001", Path::new("C:/x/timings/mdemo0000001-rehearsal.jsonl")));
        assert!(!is_real_log("other", Path::new("C:/x/timings/mdemo0000001.jsonl")));
        assert_eq!(cursor_path(Path::new("d/m 1.jsonl"), "m 1"), Path::new("d/m_1-sent.json"));
    }
}
