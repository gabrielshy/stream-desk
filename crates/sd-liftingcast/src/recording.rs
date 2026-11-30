//! Recordings: JSON lines. The first line is
//! `{"t":0,"kind":"snapshot","meet":..,"started":..,"update_seq":..,"docs":[...]}`, then one
//! `{"t":<seconds since start>,"kind":"change","id":..,"deleted":bool,"doc":{...}}` per change row.
//! `{"kind":"error",..}` lines (a failed request while recording) are skipped on reading, as are
//! unreadable lines (a recording still being written can end in a partial line). A later
//! `snapshot` line (the recorder reloaded everything after a long outage) replaces all documents.

use std::fs::File;
use std::io::{self, BufRead, BufReader, BufWriter, Write};
use std::path::Path;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};

/// One recorded step.
#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    /// Every document of the meet.
    Snapshot(Vec<Value>),
    /// One `_changes` row in the shape `Store::apply_change` reads: `{id, deleted, doc}`.
    Change(Value),
}

/// A recording read into memory, events in file order with their time in seconds.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Recording {
    pub meet: String,
    pub events: Vec<(f64, Event)>,
}

impl Recording {
    /// Time of the last event, in seconds.
    pub fn duration(&self) -> f64 {
        self.events.last().map_or(0.0, |(t, _)| *t)
    }
}

/// Reads a recording. Fails only when the file cannot be read or holds no snapshot.
pub fn read(path: impl AsRef<Path>) -> io::Result<Recording> {
    let reader = BufReader::new(File::open(path)?);
    let mut rec = Recording::default();
    let mut last_t = 0.0_f64;
    for line in reader.lines() {
        let line = line?;
        let Ok(v) = serde_json::from_str::<Value>(&line) else { continue };
        // Times never go backwards, so the player can rely on file order.
        let t = v.get("t").and_then(Value::as_f64).filter(|t| t.is_finite()).unwrap_or(last_t).max(last_t);
        let event = match v.get("kind").and_then(Value::as_str) {
            Some("snapshot") => {
                if rec.meet.is_empty() {
                    rec.meet = v.get("meet").and_then(Value::as_str).unwrap_or_default().to_owned();
                }
                let docs = v.get("docs").and_then(Value::as_array).cloned().unwrap_or_default();
                Event::Snapshot(docs)
            }
            Some("change") if rec.events.is_empty() => continue,
            Some("change") => {
                let id = v.get("id").cloned().unwrap_or(Value::Null);
                let deleted = v.get("deleted").and_then(Value::as_bool).unwrap_or(false);
                let doc = v.get("doc").cloned().unwrap_or(Value::Null);
                Event::Change(json!({"id": id, "deleted": deleted, "doc": doc}))
            }
            _ => continue,
        };
        last_t = t;
        rec.events.push((t, event));
    }
    if rec.events.is_empty() {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "the recording has no snapshot line"));
    }
    Ok(rec)
}

/// Writes a recording as the follower receives data. Every line is flushed at once, so a recording
/// cut short (crash, power loss) stays readable up to its last whole line.
pub struct Recorder {
    out: BufWriter<File>,
    start: Instant,
    meet: String,
    snapshot_written: bool,
}

impl std::fmt::Debug for Recorder {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Recorder").field("meet", &self.meet).finish_non_exhaustive()
    }
}

impl Recorder {
    /// Creates (or truncates) `path`.
    pub fn create(path: impl AsRef<Path>, meet: impl Into<String>) -> io::Result<Recorder> {
        Ok(Recorder { out: BufWriter::new(File::create(path)?), start: Instant::now(), meet: meet.into(), snapshot_written: false })
    }

    fn t(&self) -> f64 {
        (self.start.elapsed().as_secs_f64() * 100.0).round() / 100.0
    }

    /// Writes one line with the keys in the documented order (`serde_json` would sort them).
    fn line(&mut self, fields: &[(&str, Value)]) {
        let body: Vec<String> = fields.iter().map(|(k, v)| format!("{}:{v}", Value::from(*k))).collect();
        // A full disk must not stop the follower; the recording just ends early.
        let _ = writeln!(self.out, "{{{}}}", body.join(",")).and_then(|()| self.out.flush());
    }

    /// The first line, or a later full reload. Times count from the first snapshot (`t` 0).
    pub fn snapshot(&mut self, update_seq: &str, docs: &[Value]) {
        if !self.snapshot_written {
            self.snapshot_written = true;
            self.start = Instant::now();
        }
        let fields = [
            ("t", json!(self.t())),
            ("kind", json!("snapshot")),
            ("meet", json!(self.meet)),
            ("started", json!(iso_utc_now())),
            ("update_seq", json!(update_seq)),
            ("docs", json!(docs)),
        ];
        self.line(&fields);
    }

    /// One `_changes` result row (`{seq, id, deleted, doc}`).
    pub fn change(&mut self, row: &Value) {
        let fields = [
            ("t", json!(self.t())),
            ("kind", json!("change")),
            ("id", row.get("id").cloned().unwrap_or(Value::Null)),
            ("deleted", json!(row.get("deleted").and_then(Value::as_bool).unwrap_or(false))),
            ("doc", row.get("doc").cloned().unwrap_or(Value::Null)),
        ];
        self.line(&fields);
    }

    pub fn error(&mut self, text: &str) {
        let fields = [("t", json!(self.t())), ("kind", json!("error")), ("error", json!(text))];
        self.line(&fields);
    }
}

/// Now as `YYYY-MM-DDTHH:MM:SSZ` (UTC).
pub fn iso_utc_now() -> String {
    let secs = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let days = i64::try_from(secs / 86_400).unwrap_or(0);
    let (y, m, d) = crate::meets::civil_from_days(days);
    let s = secs % 86_400;
    format!("{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z", s / 3600, s / 60 % 60, s % 60)
}
