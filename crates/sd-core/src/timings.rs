//! The timestamp log for Attempt (see `ATTEMPT-TIMESTAMP-LOG-SPEC.md`): when each attempt was
//! called, when it was decided, and when the stream ran, written one JSON line per event during
//! the meet and exported as one `attempt-timings` file afterwards.
//!
//! Nothing here reads a clock or touches a file. The app feeds observations into a [`Tracker`]
//! with the time it saw them, appends each returned [`Event`] as [`to_line`] (flushed), and on
//! restart rebuilds the tracker with [`parse_log`] + [`Tracker::from_log`] so the log continues.
//!
//! Rules kept here:
//! - `called` is logged whenever a platform's current attempt becomes a different attempt, going
//!   back to an earlier one included. A platform with no current attempt for a while is a gap,
//!   not a call: the attempt before the gap is still remembered, so it is not logged again.
//! - `decided` is logged the first time an attempt shows a result and again when the result
//!   changes (corrected lights). An attempt showing no result logs nothing.
//! - `stream_started` / `stream_stopped` are logged only when they change the stream's state.
//! - Times are UTC ISO 8601 with milliseconds; internally milliseconds since the Unix epoch.
//! - The log is read tolerantly: a blank, garbled or half-written line (a crash mid-write) or an
//!   unknown event kind is skipped and counted; unknown fields are ignored.
//! - The export keeps one row per attempt with its first `called` time and its latest `decided`
//!   result, drops attempts never called, and sorts by `called_at` (spec 4.2).
//!
//! The export is a `serde_json::Value`; without serde_json's `preserve_order` feature (not on in
//! this workspace) its keys print in alphabetical order, which JSON readers do not care about.

use std::collections::{HashMap, HashSet};
use std::time::{SystemTime, UNIX_EPOCH};

use sd_model::{Lift, Verdict};
use serde::Serialize;
use serde_json::{json, Map, Number, Value};

use crate::chapters;

// ---------------------------------------------------------------- events

/// An attempt as it is called: what the app reads from the platform's current attempt.
#[derive(Clone, Debug, PartialEq)]
pub struct Call {
    pub platform_ref: String,
    /// LiftingCast's attempt id. Attempt matches on this, so it must be LiftingCast's own.
    pub attempt_ref: String,
    pub lifter_ref: String,
    /// Only for people reading the file.
    pub lifter_name: String,
    pub lift: Lift,
    /// 1, 2 or 3; 4 for a fourth attempt.
    pub attempt: u8,
    /// As LiftingCast has it. `None` when no weight is entered (or it is not a finite number);
    /// the field is then left out of the line rather than inventing one.
    pub weight_kg: Option<f64>,
}

/// One line of the log. `t_ms` is milliseconds since the Unix epoch (UTC).
#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    Called { t_ms: i64, call: Call },
    /// `result: None` is never produced by the [`Tracker`] but is valid in a log ("unknown").
    Decided { t_ms: i64, platform_ref: String, attempt_ref: String, result: Option<Verdict> },
    StreamStarted { t_ms: i64 },
    StreamStopped { t_ms: i64 },
}

impl Event {
    pub fn t_ms(&self) -> i64 {
        match self {
            Event::Called { t_ms, .. }
            | Event::Decided { t_ms, .. }
            | Event::StreamStarted { t_ms }
            | Event::StreamStopped { t_ms } => *t_ms,
        }
    }
}

/// The word in the file: `squat`, `bench`, `deadlift`. (`Lift`'s own serde name for the
/// deadlift is `dead`, which is the theme contract's, not this file's.)
pub fn lift_name(lift: Lift) -> &'static str {
    match lift {
        Lift::Squat => "squat",
        Lift::Bench => "bench",
        Lift::Dead => "deadlift",
    }
}

fn parse_lift(s: &str) -> Option<Lift> {
    match s {
        "squat" => Some(Lift::Squat),
        "bench" => Some(Lift::Bench),
        "deadlift" => Some(Lift::Dead),
        _ => None,
    }
}

/// `good` or `no_lift`.
pub fn result_name(v: Verdict) -> &'static str {
    match v {
        Verdict::Good => "good",
        Verdict::Bad => "no_lift",
    }
}

fn parse_result(s: &str) -> Option<Verdict> {
    match s {
        "good" => Some(Verdict::Good),
        "no_lift" => Some(Verdict::Bad),
        _ => None,
    }
}

/// A weight as a JSON number, whole kilos without `.0` so the file reads like the spec's.
fn weight_number(w: Option<f64>) -> Option<Number> {
    let w = w.filter(|w| w.is_finite())?;
    if w.fract() == 0.0 && w.abs() < 9e15 { Some(Number::from(w as i64)) } else { Number::from_f64(w) }
}

/// The line's fields in the spec's order; a struct (not a `Map`) so the order is kept.
#[derive(Serialize)]
struct Line<'a> {
    t: String,
    event: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    platform_ref: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    attempt_ref: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    lifter_ref: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    lifter_name: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    lift: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    attempt: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    weight_kg: Option<Number>,
    #[serde(skip_serializing_if = "Option::is_none")]
    result: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    source: Option<&'static str>,
}

/// The event as one JSON line, without the trailing newline. serde_json escapes line breaks
/// inside strings, so the result never contains one and a line is always one event.
pub fn to_line(e: &Event) -> String {
    let mut line = Line {
        t: iso_ms(e.t_ms()),
        event: "",
        platform_ref: None,
        attempt_ref: None,
        lifter_ref: None,
        lifter_name: None,
        lift: None,
        attempt: None,
        weight_kg: None,
        result: None,
        source: None,
    };
    match e {
        Event::Called { call, .. } => {
            line.event = "called";
            line.platform_ref = Some(&call.platform_ref);
            line.attempt_ref = Some(&call.attempt_ref);
            line.lifter_ref = Some(&call.lifter_ref);
            line.lifter_name = Some(&call.lifter_name);
            line.lift = Some(lift_name(call.lift));
            line.attempt = Some(call.attempt);
            line.weight_kg = weight_number(call.weight_kg);
        }
        Event::Decided { platform_ref, attempt_ref, result, .. } => {
            line.event = "decided";
            line.platform_ref = Some(platform_ref);
            line.attempt_ref = Some(attempt_ref);
            line.result = result.map(result_name);
        }
        Event::StreamStarted { .. } => {
            line.event = "stream_started";
            line.source = Some("obs");
        }
        Event::StreamStopped { .. } => {
            line.event = "stream_stopped";
            line.source = Some("obs");
        }
    }
    // Serializing this struct of strings and numbers cannot fail.
    serde_json::to_string(&line).unwrap_or_default()
}

/// One line back to an event; `None` for anything that is not a complete, known event.
pub fn parse_line(line: &str) -> Option<Event> {
    let v: Value = serde_json::from_str(line.trim()).ok()?;
    let o = v.as_object()?;
    let s = |k: &str| o.get(k).and_then(Value::as_str);
    let t_ms = parse_iso(s("t")?)?;
    Some(match s("event")? {
        "called" => Event::Called {
            t_ms,
            call: Call {
                platform_ref: s("platform_ref")?.to_owned(),
                attempt_ref: s("attempt_ref")?.to_owned(),
                lifter_ref: s("lifter_ref")?.to_owned(),
                lifter_name: s("lifter_name")?.to_owned(),
                lift: parse_lift(s("lift")?)?,
                attempt: u8::try_from(o.get("attempt")?.as_u64()?).ok()?,
                weight_kg: o.get("weight_kg").and_then(Value::as_f64),
            },
        },
        "decided" => Event::Decided {
            t_ms,
            platform_ref: s("platform_ref")?.to_owned(),
            attempt_ref: s("attempt_ref")?.to_owned(),
            // An unrecognised result reads as unknown, like an omitted one.
            result: s("result").and_then(parse_result),
        },
        "stream_started" => Event::StreamStarted { t_ms },
        "stream_stopped" => Event::StreamStopped { t_ms },
        _ => return None,
    })
}

/// Every event in a log, in file order, and how many lines were skipped. Blank lines count as
/// skipped too (a crash can leave one).
pub fn parse_log(text: &str) -> (Vec<Event>, usize) {
    let mut events = Vec::new();
    let mut skipped = 0;
    for line in text.lines() {
        match parse_line(line) {
            Some(e) => events.push(e),
            None => skipped += 1,
        }
    }
    (events, skipped)
}

// ---------------------------------------------------------------- time

/// Milliseconds since the Unix epoch (negative before it).
pub fn unix_ms(t: SystemTime) -> i64 {
    match t.duration_since(UNIX_EPOCH) {
        Ok(d) => i64::try_from(d.as_millis()).unwrap_or(i64::MAX),
        Err(e) => -i64::try_from(e.duration().as_millis()).unwrap_or(i64::MAX),
    }
}

/// `2026-12-19T15:02:11.420Z`.
pub fn iso_utc(t: SystemTime) -> String {
    iso_ms(unix_ms(t))
}

/// [`iso_utc`] for milliseconds since the epoch.
pub fn iso_ms(ms: i64) -> String {
    let (days, ms_of_day) = (ms.div_euclid(86_400_000), ms.rem_euclid(86_400_000));
    let (y, m, d) = civil_from_days(days);
    let (h, mi, s, milli) = (ms_of_day / 3_600_000, ms_of_day / 60_000 % 60, ms_of_day / 1000 % 60, ms_of_day % 1000);
    format!("{y:04}-{m:02}-{d:02}T{h:02}:{mi:02}:{s:02}.{milli:03}Z")
}

/// Milliseconds since the epoch from `YYYY-MM-DDTHH:MM:SS[.fff…]Z`. Digits past milliseconds are
/// cut (not rounded), so a time never moves later. Only UTC (`Z`) is accepted: that is what the
/// log writes, and a local offset there would mean the line did not come from Stream Desk.
pub fn parse_iso(s: &str) -> Option<i64> {
    let b = s.as_bytes();
    let num = |r: std::ops::Range<usize>| -> Option<i64> {
        let part = b.get(r)?;
        if part.iter().all(u8::is_ascii_digit) { std::str::from_utf8(part).ok()?.parse().ok() } else { None }
    };
    if b.len() < 20 || b[4] != b'-' || b[7] != b'-' || b[10] != b'T' || b[13] != b':' || b[16] != b':' {
        return None;
    }
    let (y, mo, d, h, mi, sec) = (num(0..4)?, num(5..7)?, num(8..10)?, num(11..13)?, num(14..16)?, num(17..19)?);
    let rest = &b[19..];
    let (frac, tail) = match rest.first() {
        Some(b'.') => {
            let digits = rest[1..].iter().take_while(|c| c.is_ascii_digit()).count();
            if digits == 0 {
                return None;
            }
            (&rest[1..1 + digits], &rest[1 + digits..])
        }
        _ => (&rest[..0], rest),
    };
    if tail != b"Z" {
        return None;
    }
    let mut milli = 0i64;
    for i in 0..3 {
        milli = milli * 10 + frac.get(i).map_or(0, |c| i64::from(c - b'0'));
    }
    if !(1..=12).contains(&mo) || d < 1 || d > days_in_month(y, mo) || h > 23 || mi > 59 || sec > 59 {
        return None;
    }
    Some(days_from_civil(y, mo, d) * 86_400_000 + h * 3_600_000 + mi * 60_000 + sec * 1000 + milli)
}

fn is_leap(y: i64) -> bool {
    y % 4 == 0 && (y % 100 != 0 || y % 400 == 0)
}

fn days_in_month(y: i64, m: i64) -> i64 {
    match m {
        2 if is_leap(y) => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

/// Days since 1970-01-01 for a proleptic Gregorian date (Howard Hinnant's algorithm: years
/// counted from March so the leap day falls at the end of the year).
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// The inverse of [`days_from_civil`].
fn civil_from_days(z: i64) -> (i64, i64, i64) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

// ---------------------------------------------------------------- tracker

/// Turns what the app sees into log events. Feed it every read; it returns only what is new.
#[derive(Clone, Debug, Default)]
pub struct Tracker {
    /// The last attempt logged as called, per platform.
    current: HashMap<String, String>,
    /// The last result logged, per attempt.
    results: HashMap<String, Option<Verdict>>,
    /// The platform of the last `called` logged, per attempt.
    called: HashMap<String, String>,
    streaming: bool,
}

impl Tracker {
    /// A tracker for a fresh log: nothing called, nothing decided, not streaming.
    pub fn new() -> Tracker {
        Tracker::default()
    }

    /// A tracker that continues an existing log (after a crash or restart), so the attempt still
    /// current, a result already logged and a stream already started are not logged again.
    pub fn from_log(events: &[Event]) -> Tracker {
        let mut t = Tracker::new();
        for e in events {
            t.remember(e);
        }
        t
    }

    /// Whether the log says the stream is running.
    pub fn streaming(&self) -> bool {
        self.streaming
    }

    /// Whether the attempt was ever logged as called.
    pub fn called(&self, attempt_ref: &str) -> bool {
        self.called.contains_key(attempt_ref)
    }

    /// The platform the attempt was last logged as called on. The app logs a result only for an
    /// attempt it has seen called (a first read holds every past result of the meet, which would
    /// all be stamped "now"), and on that platform, so a `decided` line never has an empty one.
    pub fn called_on(&self, attempt_ref: &str) -> Option<&str> {
        self.called.get(attempt_ref).map(String::as_str)
    }

    fn remember(&mut self, e: &Event) {
        match e {
            Event::Called { call, .. } => {
                self.current.insert(call.platform_ref.clone(), call.attempt_ref.clone());
                self.called.insert(call.attempt_ref.clone(), call.platform_ref.clone());
            }
            Event::Decided { attempt_ref, result, .. } => {
                self.results.insert(attempt_ref.clone(), *result);
            }
            Event::StreamStarted { .. } => self.streaming = true,
            Event::StreamStopped { .. } => self.streaming = false,
        }
    }

    fn emit(&mut self, e: Event) -> Option<Event> {
        self.remember(&e);
        Some(e)
    }

    /// The platform's current attempt as of one read (`None`: the platform shows none). Returns a
    /// `called` event when it is a different attempt from the last one logged for the platform.
    /// The platform is `call.platform_ref`. `None` logs nothing and forgets nothing (a gap is
    /// not a call), so it needs no platform.
    pub fn observe_current(&mut self, t_ms: i64, current: Option<&Call>) -> Option<Event> {
        let call = current?;
        if self.current.get(&call.platform_ref) == Some(&call.attempt_ref) {
            return None;
        }
        self.emit(Event::Called { t_ms, call: call.clone() })
    }

    /// An attempt's result as of one read (`None`: not decided yet). Returns a `decided` event
    /// the first time a result shows and whenever it differs from the last one logged.
    pub fn observe_result(&mut self, t_ms: i64, platform_ref: &str, attempt_ref: &str, result: Option<Verdict>) -> Option<Event> {
        let result = result?;
        if self.results.get(attempt_ref) == Some(&Some(result)) {
            return None;
        }
        self.emit(Event::Decided { t_ms, platform_ref: platform_ref.to_owned(), attempt_ref: attempt_ref.to_owned(), result: Some(result) })
    }

    /// OBS's stream state (`true`: streaming). Returns an event only when the state changes.
    pub fn observe_stream(&mut self, t_ms: i64, streaming: bool) -> Option<Event> {
        if streaming == self.streaming {
            return None;
        }
        self.emit(if streaming { Event::StreamStarted { t_ms } } else { Event::StreamStopped { t_ms } })
    }
}

// ---------------------------------------------------------------- export

/// What the export needs besides the log.
#[derive(Clone, Debug, PartialEq)]
pub struct Meta {
    /// `stream-desk/<version>`.
    pub generator: String,
    pub exported_at_ms: i64,
    /// LiftingCast's meet id. Attempt refuses a file whose id does not match the broadcast.
    pub meet_id: String,
    pub meet_name: String,
    /// `YYYY-MM-DD`, as the meet has it.
    pub meet_date: String,
    /// Stream Desk's clock minus true time, if measured.
    pub clock_offset_ms: Option<i64>,
    pub youtube_video_ids: Vec<String>,
    /// A rehearsal log; marked in the file so it is never taken for the real meet.
    pub rehearsal: bool,
}

/// One exported attempt: the first call, and the latest decision if any.
#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub called_at_ms: i64,
    pub call: Call,
    /// `(decided_at_ms, result)`.
    pub decided: Option<(i64, Option<Verdict>)>,
}

/// Spec 4.2 rules 1 to 4: one row per called attempt with its earliest `called` (an earlier line
/// wins a tie) and its latest `decided` (a later line wins a tie), sorted by `called_at`.
/// Decisions for attempts never called are dropped.
///
/// The `called` kept is the earliest one made while a stream was live (see [`streams`]; an
/// unstopped start counts as live from then on) when there is one, else the earliest overall. A
/// meet director clicking through attempts while testing, hours before the stream, would
/// otherwise give that attempt a "first call" Attempt ignores (it is before the video starts).
/// With no stream events at all this is exactly rule 1.
pub fn rows(events: &[Event]) -> Vec<Row> {
    let live = streams(events);
    let on_air = |t: i64| live.iter().any(|(start, stop)| *start <= t && stop.is_none_or(|stop| t <= stop));
    let mut order: Vec<String> = Vec::new();
    // (row, its call was made on air)
    let mut by_ref: HashMap<String, (Row, bool)> = HashMap::new();
    for e in events {
        if let Event::Called { t_ms, call } = e {
            let aired = on_air(*t_ms);
            match by_ref.get_mut(&call.attempt_ref) {
                // Kept: an on-air call against one off air, else the earlier.
                Some((row, kept_aired)) if (aired, std::cmp::Reverse(*t_ms)) > (*kept_aired, std::cmp::Reverse(row.called_at_ms)) => {
                    row.called_at_ms = *t_ms;
                    row.call = call.clone();
                    *kept_aired = aired;
                }
                Some(_) => {}
                None => {
                    order.push(call.attempt_ref.clone());
                    by_ref.insert(call.attempt_ref.clone(), (Row { called_at_ms: *t_ms, call: call.clone(), decided: None }, aired));
                }
            }
        }
    }
    let mut by_ref: HashMap<String, Row> = by_ref.into_iter().map(|(k, (row, _))| (k, row)).collect();
    for e in events {
        if let Event::Decided { t_ms, attempt_ref, result, .. } = e
            && let Some(row) = by_ref.get_mut(attempt_ref)
            && row.decided.is_none_or(|(at, _)| *t_ms >= at)
        {
            row.decided = Some((*t_ms, *result));
        }
    }
    let mut out: Vec<Row> = order.into_iter().filter_map(|r| by_ref.remove(&r)).collect();
    // Stable, so attempts called at the same millisecond keep log order.
    out.sort_by_key(|r| r.called_at_ms);
    out
}

/// `(started_at_ms, stopped_at_ms)` in log order. A start while one is open, or a stop with none
/// open, is ignored; a start never stopped (still live, or a crash) has no stop.
pub fn streams(events: &[Event]) -> Vec<(i64, Option<i64>)> {
    let mut out: Vec<(i64, Option<i64>)> = Vec::new();
    let mut open = false;
    for e in events {
        match e {
            Event::StreamStarted { t_ms } if !open => {
                out.push((*t_ms, None));
                open = true;
            }
            Event::StreamStopped { t_ms } if open => {
                if let Some(last) = out.last_mut() {
                    last.1 = Some(*t_ms);
                }
                open = false;
            }
            _ => {}
        }
    }
    out
}

/// The `attempt-timings` file (spec 4.2) for a log.
pub fn export(events: &[Event], meta: &Meta) -> Value {
    let attempts: Vec<Value> = rows(events)
        .into_iter()
        .map(|r| {
            let mut o = Map::new();
            o.insert("attempt_ref".into(), r.call.attempt_ref.into());
            o.insert("platform_ref".into(), r.call.platform_ref.into());
            o.insert("lifter_ref".into(), r.call.lifter_ref.into());
            o.insert("lifter_name".into(), r.call.lifter_name.into());
            o.insert("lift".into(), lift_name(r.call.lift).into());
            o.insert("attempt".into(), r.call.attempt.into());
            if let Some(w) = weight_number(r.call.weight_kg) {
                o.insert("weight_kg".into(), Value::Number(w));
            }
            o.insert("called_at".into(), iso_ms(r.called_at_ms).into());
            if let Some((at, result)) = r.decided {
                o.insert("decided_at".into(), iso_ms(at).into());
                if let Some(v) = result {
                    o.insert("result".into(), result_name(v).into());
                }
            }
            Value::Object(o)
        })
        .collect();
    let streams: Vec<Value> = streams(events)
        .into_iter()
        .map(|(start, stop)| {
            let mut o = Map::new();
            o.insert("started_at".into(), iso_ms(start).into());
            if let Some(stop) = stop {
                o.insert("stopped_at".into(), iso_ms(stop).into());
            }
            Value::Object(o)
        })
        .collect();
    let mut file = json!({
        "format": "attempt-timings",
        "version": 1,
        "generator": meta.generator,
        "exported_at": iso_ms(meta.exported_at_ms),
        "meet": {
            "source": "liftingcast",
            "meet_id": meta.meet_id,
            "name": meta.meet_name,
            "date": meta.meet_date,
        },
        "clock": { "offset_ms": meta.clock_offset_ms },
        "youtube_video_ids": meta.youtube_video_ids,
        "streams": streams,
        "attempts": attempts,
    });
    if meta.rehearsal {
        file["rehearsal"] = Value::Bool(true);
    }
    file
}

// ---------------------------------------------------------------- YouTube

fn is_video_id(s: &str) -> bool {
    s.len() == 11 && s.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_')
}

/// The id in one typed token: a bare id, or a `youtube.com/watch?v=`, `youtu.be/` or
/// `youtube.com/live/` link (any scheme, `www.`/`m.`, extra query parameters).
fn video_id(token: &str) -> Option<&str> {
    if is_video_id(token) {
        return Some(token);
    }
    fn segment(after: &str) -> Option<&str> {
        let end = after.find(['?', '&', '#', '/']).unwrap_or(after.len());
        Some(&after[..end]).filter(|id| is_video_id(id))
    }
    if let Some(i) = token.find("youtu.be/") {
        return segment(&token[i + "youtu.be/".len()..]);
    }
    if let Some(i) = token.find("youtube.com/live/") {
        return segment(&token[i + "youtube.com/live/".len()..]);
    }
    if let Some(i) = token.find("youtube.com/watch") {
        let after = &token[i..];
        let query = &after[after.find('?')? + 1..];
        let query = query.split('#').next().unwrap_or("");
        return query.split('&').find_map(|p| p.strip_prefix("v=")).and_then(segment);
    }
    None
}

/// The video ids in what the operator typed (ids or links, separated by commas, spaces or
/// lines), valid ones only, in order, each once.
pub fn video_ids(text: &str) -> Vec<String> {
    let mut seen = HashSet::new();
    text.split(|c: char| c == ',' || c.is_whitespace())
        .filter_map(video_id)
        .filter(|id| seen.insert(*id))
        .map(str::to_owned)
        .collect()
}

/// `Jane Doe — Squat 2, 142.5 kg` (no weight part when none is known).
pub fn chapter_text(call: &Call) -> String {
    let head = format!("{} — {} {}", call.lifter_name.trim(), call.lift.label(), call.attempt);
    match call.weight_kg.filter(|w| w.is_finite()) {
        // `f64`'s Display prints 160.0 as "160" and 142.5 as "142.5".
        Some(w) => format!("{head}, {w} kg"),
        None => head,
    }
}

/// YouTube chapter lines, one per attempt at its first call (spec 4.3), measured from
/// `start_ms` or else the first `stream_started`. Attempts called before the start are dropped;
/// the 0:00 and 10-second rules are [`chapters::youtube_chapters`]'s. With no start known there is
/// nothing to measure from, so the result is empty. YouTube's three-chapter minimum is left to
/// the caller, as in `chapters`.
pub fn attempt_chapters(events: &[Event], start_ms: Option<i64>) -> Vec<String> {
    let start = start_ms.or_else(|| {
        events.iter().find_map(|e| match e {
            Event::StreamStarted { t_ms } => Some(*t_ms),
            _ => None,
        })
    });
    let Some(start) = start else { return Vec::new() };
    let marks: Vec<(u32, String)> = rows(events)
        .into_iter()
        .filter(|r| r.called_at_ms >= start)
        .map(|r| (u32::try_from((r.called_at_ms - start) / 1000).unwrap_or(u32::MAX), chapter_text(&r.call)))
        .collect();
    chapters::youtube_chapters(&marks)
}

// ---------------------------------------------------------------- meet facts

/// Pounds to kilograms, to three decimals at most (`weight_kg` at a pound meet).
pub fn kg_from_lb(lb: f64) -> f64 {
    (lb * 0.453_592_37 * 1000.0).round() / 1000.0
}

/// The meet date as `YYYY-MM-DD`, from LiftingCast's date and its `dateFormat` (e.g.
/// `"11/21/2026"` with `"MM/DD/YYYY"`). The order of the year, month and day fields is read from
/// the format; an empty format accepts a date already in `YYYY-MM-DD` order. Anything that does
/// not read as a real date with a four-digit year comes back unchanged (trimmed), so the file
/// still says what the meet says.
pub fn iso_date(date: &str, format: &str) -> String {
    let date = date.trim();
    let mut order: Vec<char> = Vec::new();
    for c in format.chars().map(|c| c.to_ascii_uppercase()) {
        if matches!(c, 'Y' | 'M' | 'D') && order.last() != Some(&c) {
            order.push(c);
        }
    }
    if format.trim().is_empty() {
        order = vec!['Y', 'M', 'D'];
    }
    let parts: Vec<&str> = date.split(|c: char| !c.is_ascii_digit()).filter(|p| !p.is_empty()).collect();
    let fits = date.chars().all(|c| c.is_ascii_digit() || matches!(c, '/' | '-' | '.' | ' '));
    let mut sorted = order.clone();
    sorted.sort_unstable();
    if !fits || parts.len() != 3 || sorted != ['D', 'M', 'Y'] {
        return date.to_owned();
    }
    let field = |k: char| order.iter().position(|c| *c == k).map(|i| parts[i]);
    let (Some(y), Some(m), Some(d)) = (field('Y'), field('M'), field('D')) else { return date.to_owned() };
    let (Ok(yn), Ok(mn), Ok(dn)) = (y.parse::<i64>(), m.parse::<i64>(), d.parse::<i64>()) else { return date.to_owned() };
    if y.len() != 4 || !(1..=12).contains(&mn) || dn < 1 || dn > days_in_month(yn, mn) {
        return date.to_owned();
    }
    format!("{yn:04}-{mn:02}-{dn:02}")
}

// ---------------------------------------------------------------- file names

/// The meet id with anything outside `[A-Za-z0-9_-]` replaced by `_`; `meet` when empty.
pub fn safe_id(meet_id: &str) -> String {
    let s: String = meet_id.chars().map(|c| if c.is_ascii_alphanumeric() || c == '_' || c == '-' { c } else { '_' }).collect();
    if s.is_empty() { "meet".to_owned() } else { s }
}

/// `<id>.jsonl`, or `<id>-rehearsal.jsonl` so a rehearsal never appends to the real meet's log.
pub fn log_file_name(meet_id: &str, rehearsal: bool) -> String {
    format!("{}{}.jsonl", safe_id(meet_id), if rehearsal { "-rehearsal" } else { "" })
}

/// `<id>-timings.json`, or `<id>-rehearsal-timings.json`.
pub fn export_file_name(meet_id: &str, rehearsal: bool) -> String {
    format!("{}{}-timings.json", safe_id(meet_id), if rehearsal { "-rehearsal" } else { "" })
}

#[cfg(test)]
mod tests {
    use super::*;

    const T0: i64 = 1_797_692_531_420; // 2026-12-19T15:02:11.420Z

    fn call(platform: &str, attempt_ref: &str, name: &str, lift: Lift, n: u8, w: f64) -> Call {
        Call {
            platform_ref: platform.into(),
            attempt_ref: attempt_ref.into(),
            lifter_ref: format!("l-{name}"),
            lifter_name: name.into(),
            lift,
            attempt: n,
            weight_kg: Some(w),
        }
    }

    fn jane(attempt_ref: &str) -> Call {
        call("p1", attempt_ref, "Jane Doe", Lift::Squat, 2, 142.5)
    }

    fn log_text(events: &[Event]) -> String {
        events.iter().map(|e| to_line(e) + "\n").collect()
    }

    // ---- time

    #[test]
    fn iso_known_instants() {
        assert_eq!(iso_ms(0), "1970-01-01T00:00:00.000Z");
        assert_eq!(iso_ms(T0), "2026-12-19T15:02:11.420Z");
        assert_eq!(iso_ms(946_684_800_000), "2000-01-01T00:00:00.000Z");
        assert_eq!(iso_ms(946_684_799_999), "1999-12-31T23:59:59.999Z");
        assert_eq!(iso_ms(1_767_225_600_000), "2026-01-01T00:00:00.000Z");
        assert_eq!(iso_ms(1_767_225_599_999), "2025-12-31T23:59:59.999Z");
        assert_eq!(iso_ms(1_709_164_800_000), "2024-02-29T00:00:00.000Z");
        assert_eq!(iso_ms(-1), "1969-12-31T23:59:59.999Z");
        assert_eq!(iso_utc(UNIX_EPOCH + std::time::Duration::from_millis(T0 as u64)), "2026-12-19T15:02:11.420Z");
        assert_eq!(unix_ms(UNIX_EPOCH - std::time::Duration::from_millis(5)), -5);
    }

    #[test]
    fn leap_years() {
        assert!(is_leap(2024) && is_leap(2000) && !is_leap(1900) && !is_leap(2026) && !is_leap(2100));
        // 2000-02-29 exists, 1900-02-29 and 2026-02-29 do not.
        assert_eq!(parse_iso("2000-02-29T00:00:00.000Z"), Some(951_782_400_000));
        assert_eq!(parse_iso("1900-02-29T00:00:00.000Z"), None);
        assert_eq!(parse_iso("2026-02-29T00:00:00.000Z"), None);
        assert_eq!(iso_ms(951_782_400_000 + 86_400_000), "2000-03-01T00:00:00.000Z");
        assert_eq!(days_from_civil(1900, 3, 1) - days_from_civil(1900, 2, 28), 1);
        assert_eq!(days_from_civil(2024, 3, 1) - days_from_civil(2024, 2, 28), 2);
    }

    #[test]
    fn iso_round_trips_and_parses_tolerantly() {
        for ms in [0, -1, T0, 951_782_399_999, 4_102_444_800_000, 253_402_300_799_999] {
            assert_eq!(parse_iso(&iso_ms(ms)), Some(ms), "{ms}");
        }
        for d in (-719_528..2_932_897).step_by(997) { // 0000-01-01 to 9999-12-31: four-digit years
            let ms = d as i64 * 86_400_000 + 12_345;
            assert_eq!(parse_iso(&iso_ms(ms)), Some(ms));
        }
        assert_eq!(parse_iso("2026-12-19T15:02:11Z"), Some(T0 - 420));
        assert_eq!(parse_iso("2026-12-19T15:02:11.4Z"), Some(T0 - 20));
        assert_eq!(parse_iso("2026-12-19T15:02:11.420999Z"), Some(T0));
        for bad in ["", "2026-12-19", "2026-12-19T15:02:11.420", "2026-12-19T15:02:11.420+00:00", "2026-13-01T00:00:00.000Z",
            "2026-12-32T00:00:00.000Z", "2026-12-19T24:00:00.000Z", "2026-12-19T15:02:11.Z", "2026-12-19 15:02:11.420Z", "+026-12-19T15:02:11.420Z"]
        {
            assert_eq!(parse_iso(bad), None, "{bad}");
        }
    }

    // ---- lines

    #[test]
    fn lines_match_the_spec() {
        let c = Call { platform_ref: "pXXXX".into(), attempt_ref: "aXXXX".into(), lifter_ref: "lXXXX".into(), ..jane("") };
        assert_eq!(
            to_line(&Event::Called { t_ms: T0, call: c }),
            r#"{"t":"2026-12-19T15:02:11.420Z","event":"called","platform_ref":"pXXXX","attempt_ref":"aXXXX","lifter_ref":"lXXXX","lifter_name":"Jane Doe","lift":"squat","attempt":2,"weight_kg":142.5}"#
        );
        let d = Event::Decided { t_ms: T0, platform_ref: "pXXXX".into(), attempt_ref: "aXXXX".into(), result: Some(Verdict::Good) };
        assert_eq!(to_line(&d), r#"{"t":"2026-12-19T15:02:11.420Z","event":"decided","platform_ref":"pXXXX","attempt_ref":"aXXXX","result":"good"}"#);
        let d = Event::Decided { t_ms: T0, platform_ref: "p".into(), attempt_ref: "a".into(), result: Some(Verdict::Bad) };
        assert!(to_line(&d).ends_with(r#""result":"no_lift"}"#));
        let d = Event::Decided { t_ms: T0, platform_ref: "p".into(), attempt_ref: "a".into(), result: None };
        assert!(!to_line(&d).contains("result"));
        assert_eq!(to_line(&Event::StreamStarted { t_ms: 0 }), r#"{"t":"1970-01-01T00:00:00.000Z","event":"stream_started","source":"obs"}"#);
        assert_eq!(to_line(&Event::StreamStopped { t_ms: 0 }), r#"{"t":"1970-01-01T00:00:00.000Z","event":"stream_stopped","source":"obs"}"#);
    }

    #[test]
    fn lines_round_trip_and_never_break() {
        let mut odd = call("p\n1", "a\r\n1", "Jane \"JD\" Doe\nSecond line", Lift::Dead, 4, 200.0);
        let events = vec![
            Event::Called { t_ms: T0, call: odd.clone() },
            Event::Called { t_ms: T0 + 1, call: jane("a2") },
            Event::Decided { t_ms: T0 + 2, platform_ref: "p1".into(), attempt_ref: "a2".into(), result: Some(Verdict::Bad) },
            Event::Decided { t_ms: T0 + 3, platform_ref: "p1".into(), attempt_ref: "a2".into(), result: None },
            Event::StreamStarted { t_ms: T0 - 60_000 },
            Event::StreamStopped { t_ms: T0 + 60_000 },
        ];
        for e in &events {
            let line = to_line(e);
            assert!(!line.contains('\n') && !line.contains('\r'), "{line}");
            assert_eq!(parse_line(&line).as_ref(), Some(e));
        }
        let line = to_line(&events[0]);
        assert!(line.contains(r#""lift":"deadlift""#) && line.contains(r#""attempt":4"#) && line.contains(r#""weight_kg":200}"#));
        // No weight: the field is left out, and reads back as none.
        odd.weight_kg = None;
        let line = to_line(&Event::Called { t_ms: T0, call: odd.clone() });
        assert!(!line.contains("weight_kg"));
        assert_eq!(parse_line(&line), Some(Event::Called { t_ms: T0, call: odd.clone() }));
        odd.weight_kg = Some(f64::NAN);
        assert!(!to_line(&Event::Called { t_ms: T0, call: odd }).contains("weight_kg"));
    }

    #[test]
    fn log_parsing_is_tolerant() {
        let good = to_line(&Event::Called { t_ms: T0, call: jane("a1") });
        let text = format!(
            "{good}\r\n\n   \n{}\n{}\n{}\n{}\n{}\n{}\n{}\n{}",
            r#"{"t":"2026-12-19T15:03:00.000Z","event":"decided","platform_ref":"p1","attempt_ref":"a1","result":"good","extra":[1,2],"lights":"ggg"}"#,
            r#"{"t":"2026-12-19T15:03:00.000Z","event":"paused","source":"obs"}"#,
            r#"{"t":"not a time","event":"stream_started","source":"obs"}"#,
            r#"{"event":"stream_started","source":"obs"}"#,
            r#"{"t":"2026-12-19T15:03:00.000Z","event":"called","platform_ref":"p1","attempt_ref":"a3","lifter_ref":"l","lifter_name":"x","lift":"curl","attempt":1}"#,
            r#"[1,2,3]"#,
            r#"garbage {"#,
            &good[..good.len() / 2], // half-written final line, no newline
        );
        let (events, skipped) = parse_log(&text);
        assert_eq!(skipped, 9);
        assert_eq!(events.len(), 2);
        assert_eq!(events[0], Event::Called { t_ms: T0, call: jane("a1") });
        assert_eq!(events[1], Event::Decided { t_ms: T0 + 48_580, platform_ref: "p1".into(), attempt_ref: "a1".into(), result: Some(Verdict::Good) });
        assert_eq!(parse_log(""), (vec![], 0));
    }

    // ---- tracker

    #[test]
    fn a_line_per_change() {
        let mut t = Tracker::new();
        let mut log = Vec::new();
        let mut feed = |e: Option<Event>| log.extend(e);
        feed(t.observe_stream(T0 - 1000, false)); // stopped while stopped: nothing
        feed(t.observe_stream(T0, true));
        feed(t.observe_stream(T0 + 5, true)); // started while started: nothing
        feed(t.observe_current(T0 + 10, None));
        feed(t.observe_current(T0 + 20, Some(&jane("a1"))));
        feed(t.observe_current(T0 + 30, Some(&jane("a1")))); // same read again
        feed(t.observe_result(T0 + 35, "p1", "a1", None)); // no lights yet
        feed(t.observe_current(T0 + 40, None)); // a gap is not a call
        feed(t.observe_current(T0 + 50, Some(&jane("a1"))));
        feed(t.observe_result(T0 + 60, "p1", "a1", Some(Verdict::Good)));
        feed(t.observe_result(T0 + 70, "p1", "a1", Some(Verdict::Good)));
        feed(t.observe_current(T0 + 80, Some(&jane("a2"))));
        feed(t.observe_current(T0 + 90, Some(&jane("a1")))); // back to an earlier attempt
        feed(t.observe_result(T0 + 100, "p1", "a1", Some(Verdict::Bad))); // corrected lights
        feed(t.observe_result(T0 + 105, "p1", "a1", None)); // cleared: not logged
        feed(t.observe_current(T0 + 110, Some(&call("p2", "b1", "Sam Lee", Lift::Bench, 1, 100.0)))); // other platform
        feed(t.observe_current(T0 + 115, Some(&call("p2", "b1", "Sam Lee", Lift::Bench, 1, 102.5)))); // same attempt, new weight
        feed(t.observe_stream(T0 + 120, false));
        feed(t.observe_stream(T0 + 130, false));
        let kind = |e: &Event| match e {
            Event::Called { .. } => "called",
            Event::Decided { .. } => "decided",
            Event::StreamStarted { .. } => "stream_started",
            Event::StreamStopped { .. } => "stream_stopped",
        };
        let kinds: Vec<(i64, &str)> = log.iter().map(|e| (e.t_ms() - T0, kind(e))).collect();
        assert_eq!(kinds, [(0, "stream_started"), (20, "called"), (60, "decided"), (80, "called"), (90, "called"), (100, "decided"), (110, "called"), (120, "stream_stopped")]);
        assert!(!t.streaming());
    }

    #[test]
    fn restart_continues_without_duplicates() {
        let mut t = Tracker::new();
        let mut log: Vec<Event> = Vec::new();
        log.extend(t.observe_stream(T0, true));
        log.extend(t.observe_current(T0 + 10, Some(&jane("a1"))));
        log.extend(t.observe_result(T0 + 20, "p1", "a1", Some(Verdict::Good)));
        log.extend(t.observe_current(T0 + 30, Some(&call("p2", "b1", "Sam Lee", Lift::Bench, 1, 100.0))));
        let mut text = log_text(&log);
        text.push_str(r#"{"t":"2026-12-19T15:0"#); // the crash

        let (events, skipped) = parse_log(&text);
        assert_eq!((events.len(), skipped), (4, 1));
        let mut t = Tracker::from_log(&events);
        assert!(t.streaming());
        // The same reads after the restart log nothing.
        assert_eq!(t.observe_stream(T0 + 1000, true), None);
        assert_eq!(t.observe_current(T0 + 1000, Some(&jane("a1"))), None);
        assert_eq!(t.observe_result(T0 + 1000, "p1", "a1", Some(Verdict::Good)), None);
        assert_eq!(t.observe_current(T0 + 1000, Some(&call("p2", "b1", "Sam Lee", Lift::Bench, 1, 100.0))), None);
        // What is new still is.
        assert!(matches!(t.observe_result(T0 + 1100, "p1", "a1", Some(Verdict::Bad)), Some(Event::Decided { .. })));
        assert!(matches!(t.observe_current(T0 + 1200, Some(&jane("a2"))), Some(Event::Called { .. })));
        assert!(matches!(t.observe_stream(T0 + 1300, false), Some(Event::StreamStopped { .. })));
    }

    // ---- export

    fn meta() -> Meta {
        Meta {
            generator: "stream-desk/0.4.0".into(),
            exported_at_ms: T0 + 3_600_000,
            meet_id: "mXXXX".into(),
            meet_name: "Test Open".into(),
            meet_date: "2026-12-19".into(),
            clock_offset_ms: None,
            youtube_video_ids: vec!["dQw4w9WgXcQ".into()],
            rehearsal: false,
        }
    }

    #[test]
    fn export_matches_the_spec_example() {
        let c = Call { platform_ref: "pXXXX".into(), attempt_ref: "aXXXX".into(), lifter_ref: "lXXXX".into(), ..jane("") };
        let events = [
            Event::StreamStarted { t_ms: parse_iso("2026-12-19T14:55:00.000Z").unwrap() },
            Event::Called { t_ms: T0, call: c },
            Event::Decided { t_ms: parse_iso("2026-12-19T15:03:02.910Z").unwrap(), platform_ref: "pXXXX".into(), attempt_ref: "aXXXX".into(), result: Some(Verdict::Good) },
            Event::StreamStopped { t_ms: parse_iso("2026-12-19T19:40:12.000Z").unwrap() },
        ];
        let mut m = meta();
        m.exported_at_ms = parse_iso("2026-12-19T20:01:00.000Z").unwrap();
        m.meet_name = "Test Open 2026".into();
        let expected = json!({
          "format": "attempt-timings",
          "version": 1,
          "generator": "stream-desk/0.4.0",
          "exported_at": "2026-12-19T20:01:00.000Z",
          "meet": { "source": "liftingcast", "meet_id": "mXXXX", "name": "Test Open 2026", "date": "2026-12-19" },
          "clock": { "offset_ms": null },
          "youtube_video_ids": ["dQw4w9WgXcQ"],
          "streams": [ { "started_at": "2026-12-19T14:55:00.000Z", "stopped_at": "2026-12-19T19:40:12.000Z" } ],
          "attempts": [ {
              "attempt_ref": "aXXXX", "platform_ref": "pXXXX", "lifter_ref": "lXXXX", "lifter_name": "Jane Doe",
              "lift": "squat", "attempt": 2, "weight_kg": 142.5,
              "called_at": "2026-12-19T15:02:11.420Z", "decided_at": "2026-12-19T15:03:02.910Z", "result": "good"
          } ]
        });
        assert_eq!(export(&events, &m), expected);
        assert!(serde_json::to_string_pretty(&expected).is_ok());
    }

    #[test]
    fn export_rules() {
        let sam = |r: &str, n: u8| call("p1", r, "Sam Lee", Lift::Bench, n, 100.0);
        let events = [
            Event::Called { t_ms: T0 + 500, call: sam("b1", 1) },
            Event::Called { t_ms: T0 + 100, call: jane("a1") },
            Event::Called { t_ms: T0 + 900, call: jane("a1") }, // called twice: first time kept
            Event::Decided { t_ms: T0 + 950, platform_ref: "p1".into(), attempt_ref: "a1".into(), result: Some(Verdict::Bad) },
            Event::Decided { t_ms: T0 + 990, platform_ref: "p1".into(), attempt_ref: "a1".into(), result: Some(Verdict::Good) }, // corrected
            Event::Decided { t_ms: T0 + 999, platform_ref: "p1".into(), attempt_ref: "never-called".into(), result: Some(Verdict::Good) },
            Event::Decided { t_ms: T0 + 600, platform_ref: "p1".into(), attempt_ref: "b1".into(), result: None },
        ];
        let mut m = meta();
        m.clock_offset_ms = Some(-1250);
        m.youtube_video_ids = vec![];
        let file = export(&events, &m);
        assert_eq!(file["clock"]["offset_ms"], json!(-1250));
        assert_eq!(file["youtube_video_ids"], json!([]));
        assert_eq!(file["streams"], json!([]));
        assert!(file.get("rehearsal").is_none());
        let a = file["attempts"].as_array().unwrap();
        assert_eq!(a.len(), 2, "the never-called attempt is left out");
        assert_eq!(a[0]["attempt_ref"], "a1");
        assert_eq!(a[0]["called_at"], iso_ms(T0 + 100));
        assert_eq!(a[0]["decided_at"], iso_ms(T0 + 990));
        assert_eq!(a[0]["result"], "good");
        assert_eq!(a[1]["attempt_ref"], "b1");
        assert_eq!(a[1]["weight_kg"], json!(100));
        assert_eq!(a[1]["decided_at"], iso_ms(T0 + 600));
        assert!(a[1].get("result").is_none(), "an unknown result is omitted");
        let mut no_decision = events[..3].to_vec();
        no_decision.reverse();
        let file = export(&no_decision, &meta());
        assert!(file["attempts"][0].get("decided_at").is_none() && file["attempts"][0].get("result").is_none());
        assert_eq!(file["attempts"][0]["called_at"], iso_ms(T0 + 100));
    }

    #[test]
    fn export_streams_and_rehearsal() {
        let events = [
            Event::StreamStopped { t_ms: 1 }, // stop with nothing open: ignored
            Event::StreamStarted { t_ms: 10 },
            Event::StreamStarted { t_ms: 15 }, // already open: ignored
            Event::StreamStopped { t_ms: 20 },
            Event::StreamStarted { t_ms: 30 }, // still live
        ];
        assert_eq!(streams(&events), [(10, Some(20)), (30, None)]);
        let mut m = meta();
        m.rehearsal = true;
        let file = export(&events, &m);
        assert_eq!(file["rehearsal"], json!(true));
        assert_eq!(file["streams"], json!([
            { "started_at": "1970-01-01T00:00:00.010Z", "stopped_at": "1970-01-01T00:00:00.020Z" },
            { "started_at": "1970-01-01T00:00:00.030Z" }
        ]));
    }

    // ---- YouTube

    #[test]
    fn video_ids_from_typing() {
        let typed = "dQw4w9WgXcQ, https://www.youtube.com/watch?v=abcdefghijk&t=42s\nyoutu.be/ABCDEFGHIJK?si=xyz \
                     https://youtube.com/live/a_b-c_d-e_f?feature=share  m.youtube.com/watch?feature=x&v=Zz0-_Zz0-_Z#t=1 \
                     dQw4w9WgXcQ https://youtu.be/abcdefghijk too-short-id way-too-long-an-id https://youtube.com/watch?v=bad!idbad!x \
                     https://example.com/live/abcdefghij1";
        assert_eq!(video_ids(typed), ["dQw4w9WgXcQ", "abcdefghijk", "ABCDEFGHIJK", "a_b-c_d-e_f", "Zz0-_Zz0-_Z"]);
        assert!(video_ids("").is_empty());
        assert!(video_ids(" ,\n, ").is_empty());
    }

    #[test]
    fn chapters_by_attempt() {
        let start = T0;
        let sam = |r: &str, w: f64| call("p1", r, "Sam Lee", Lift::Squat, 2, w);
        let events = [
            Event::Called { t_ms: start - 5_000, call: call("p1", "early", "Early Bird", Lift::Squat, 1, 90.0) },
            Event::StreamStarted { t_ms: start },
            Event::Called { t_ms: start + 431_000, call: jane("a1") },
            Event::Called { t_ms: start + 435_000, call: call("p1", "too-close", "Alex Roe", Lift::Squat, 2, 120.0) },
            Event::Called { t_ms: start + 482_999, call: sam("b1", 160.0) },
            Event::Called { t_ms: start + 600_000, call: jane("a1") }, // second call: first one counts
            Event::Called { t_ms: start + 3_800_000, call: call("p1", "d1", "Jane Doe", Lift::Dead, 3, 182.5) },
        ];
        assert_eq!(
            attempt_chapters(&events, None),
            ["0:00 Start", "7:11 Jane Doe — Squat 2, 142.5 kg", "8:02 Sam Lee — Squat 2, 160 kg", "1:03:20 Jane Doe — Deadlift 3, 182.5 kg"]
        );
        // A start the operator enters overrides OBS's; the early call now counts.
        assert_eq!(attempt_chapters(&events, Some(start - 5_000))[0], "0:00 Early Bird — Squat 1, 90 kg");
        assert!(attempt_chapters(&events[2..3], None).is_empty(), "no start known");
        let mut c = jane("x");
        c.weight_kg = None;
        assert_eq!(chapter_text(&c), "Jane Doe — Squat 2");
    }

    // ---- choices for the app

    #[test]
    fn tracker_knows_where_an_attempt_was_called() {
        let mut t = Tracker::new();
        assert!(!t.called("a1") && t.called_on("a1").is_none());
        t.observe_current(T0, Some(&jane("a1")));
        assert!(t.called("a1"));
        assert_eq!(t.called_on("a1"), Some("p1"));
        let log = [Event::Called { t_ms: T0, call: call("p2", "b1", "Sam Lee", Lift::Bench, 1, 100.0) }];
        assert_eq!(Tracker::from_log(&log).called_on("b1"), Some("p2"));
    }

    #[test]
    fn a_call_made_on_air_wins_over_an_earlier_one_off_air() {
        let at = |t: i64, r: &str| Event::Called { t_ms: T0 + t, call: jane(r) };
        let events = [
            at(0, "a1"),      // a test click, hours early
            at(5, "a2"),      // only ever called off air
            Event::StreamStarted { t_ms: T0 + 100 },
            at(200, "a1"),    // the real call
            at(300, "a1"),    // called again: the first on-air call stays
            Event::StreamStopped { t_ms: T0 + 1000 },
            at(1500, "a3"),   // after the stream: off air, only call
            Event::StreamStarted { t_ms: T0 + 2000 },
            at(2500, "a3"),   // on air in the second stream, unstopped
            at(2600, "a4"),
            at(1000, "a4"),   // exactly at the stop counts as on air, and is earlier
        ];
        let kept: Vec<(String, i64)> = rows(&events).into_iter().map(|r| (r.call.attempt_ref, r.called_at_ms - T0)).collect();
        assert_eq!(kept, [("a2".into(), 5), ("a1".into(), 200), ("a4".into(), 1000), ("a3".into(), 2500)]);
        // With no stream events, exactly rule 1: the earliest call.
        let no_stream: Vec<Event> = events.iter().filter(|e| matches!(e, Event::Called { .. })).cloned().collect();
        let kept: Vec<(String, i64)> = rows(&no_stream).into_iter().map(|r| (r.call.attempt_ref, r.called_at_ms - T0)).collect();
        assert_eq!(kept, [("a1".into(), 0), ("a2".into(), 5), ("a4".into(), 1000), ("a3".into(), 1500)]);
        // Chapters use the same choice: a1 at its on-air call, 100 ms after the start, so 0:00.
        let mut long = vec![Event::Called { t_ms: T0 - 3_600_000, call: jane("a1") }, Event::StreamStarted { t_ms: T0 }];
        long.push(Event::Called { t_ms: T0 + 65_000, call: jane("a1") });
        assert_eq!(attempt_chapters(&long, None), ["0:00 Start", "1:05 Jane Doe — Squat 2, 142.5 kg"]);
    }

    #[test]
    fn pounds_to_kilos() {
        assert_eq!(kg_from_lb(0.0), 0.0);
        assert_eq!(kg_from_lb(100.0), 45.359);
        assert_eq!(kg_from_lb(315.0), 142.882);
        assert_eq!(kg_from_lb(1.0), 0.454);
    }

    #[test]
    fn meet_dates() {
        assert_eq!(iso_date("11/21/2026", "MM/DD/YYYY"), "2026-11-21");
        assert_eq!(iso_date("12/19/2026", "MM/DD/YYYY"), "2026-12-19");
        assert_eq!(iso_date("1/5/2026", "M/D/YYYY"), "2026-01-05");
        assert_eq!(iso_date("19/12/2026", "DD/MM/YYYY"), "2026-12-19");
        assert_eq!(iso_date("19.12.2026", "dd.mm.yyyy"), "2026-12-19");
        assert_eq!(iso_date("2026-12-19", "YYYY-MM-DD"), "2026-12-19");
        assert_eq!(iso_date(" 2026-12-19 ", ""), "2026-12-19");
        assert_eq!(iso_date("02/29/2024", "MM/DD/YYYY"), "2024-02-29");
        // Not a real date, or not readable: passed through.
        assert_eq!(iso_date("02/29/2026", "MM/DD/YYYY"), "02/29/2026");
        assert_eq!(iso_date("13/01/2026", "MM/DD/YYYY"), "13/01/2026");
        assert_eq!(iso_date("12/19/26", "MM/DD/YY"), "12/19/26");
        assert_eq!(iso_date("Dec 19, 2026", "MMM D, YYYY"), "Dec 19, 2026");
        assert_eq!(iso_date("12/19/2026", ""), "12/19/2026");
        assert_eq!(iso_date("12/19/2026", "MM/DD"), "12/19/2026");
        assert_eq!(iso_date("", "MM/DD/YYYY"), "");
    }

    // ---- file names

    #[test]
    fn file_names() {
        assert_eq!(log_file_name("mdemo0000001", false), "mdemo0000001.jsonl");
        assert_eq!(log_file_name("mdemo0000001", true), "mdemo0000001-rehearsal.jsonl");
        assert_eq!(export_file_name("mdemo0000001", false), "mdemo0000001-timings.json");
        assert_eq!(export_file_name("mdemo0000001", true), "mdemo0000001-rehearsal-timings.json");
        assert_eq!(log_file_name("../a b\\c:d*é", false), "___a_b_c_d__.jsonl");
        assert_eq!(log_file_name("A-z_9", false), "A-z_9.jsonl");
        assert_eq!(log_file_name("", false), "meet.jsonl");
        assert_eq!(export_file_name("", true), "meet-rehearsal-timings.json");
    }
}
