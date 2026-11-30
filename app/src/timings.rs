//! The timestamp log for Attempt (`ATTEMPT-TIMESTAMP-LOG-SPEC.md`): when each attempt was called
//! and decided and when the stream ran, appended to `%APPDATA%\Stream Desk\timings\<meet>.jsonl`
//! during the meet, and Meet setup's "After the meet" block exports it for Attempt and copies
//! YouTube chapters by lifter from it. The rules are `sd_core::timings`'; this file feeds it.
//!
//! What goes in:
//! * LiftingCast's ids come from the reader's own channel (`sd_liftingcast::timing`): `lc::poll`
//!   drains it right after the updates and hands it to [`on_reads`], stamped with the wall clock
//!   once per poll. A result is logged only for an attempt already logged as called (a first read
//!   holds every past result of the meet, which would all be stamped "now"), and on the platform
//!   it was called on. Weights at a pound meet are converted to kilograms.
//! * OBS's stream state comes from `timestamps::on_stream`: a start is stamped now minus the
//!   stream's elapsed seconds, so a stream already live when Stream Desk started keeps its real
//!   start. The last state is kept and replayed into a log that opens later.
//!
//! Which file: a live meet (Connect, or one named by `STREAM_DESK_MEET`) writes `<id>.jsonl`, also
//! while a rehearsal runs on its roster (LiftingCast's reads are still the real meet's). A
//! recorded meet always writes `<id>-rehearsal.jsonl`, and that log closes when the recording
//! ends so nothing real lands in it. The demo meet and the rehearsal's simulator have no
//! LiftingCast ids and write nothing. A live log stays open after Disconnect (the stream's stop
//! still belongs to it) until another meet opens.
//!
//! Crash safety (spec 3.4): the log is only ever appended to, each poll's lines flushed and synced
//! at once; it is never rewritten or truncated. Opening a meet reads its log first (on the
//! thread) and continues it: observations wait until then, so nothing is logged twice. Every file
//! read and write runs on one thread, in order ([`Io::Inline`] in tests runs them at once).
//!
//! The YouTube video field is kept per meet in `<id>-video.txt` next to the log, and "Send to
//! Attempt live" (`attempt_live.rs`) in `<id>-attempt-live.txt`. The activity log
//! gets counts and paths only, never a lifter's name.

use std::collections::VecDeque;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::Duration;

use rune::{FileDialogOptions, TextEdit, Tx};
use sd_core::timings::{self, Call, Event, Meta, Tracker};
use sd_liftingcast::TimingRead;
use sd_model::Link;

use crate::state::App;

/// What the export names as its writer.
pub const GENERATOR: &str = concat!("stream-desk/", env!("CARGO_PKG_VERSION"));
/// How long quitting waits for the last write.
const FINISH_WAIT: Duration = Duration::from_millis(500);

/// `%APPDATA%\Stream Desk\timings`, next to the settings file; `None` without `APPDATA`.
pub fn default_dir() -> Option<PathBuf> {
    sd_settings::SettingsFile::default_location().ok().and_then(|f| f.path().parent().map(|p| p.join("timings")))
}

/// The wall clock in milliseconds since the epoch.
pub fn now_ms() -> i64 {
    rune::time::system_now().duration_since(rune::time::UNIX_EPOCH).map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(0))
}

/// `<id>-video.txt`.
pub fn video_file_name(meet_id: &str) -> String {
    format!("{}-video.txt", timings::safe_id(meet_id))
}

/// `<id>-attempt-live.txt`: "on" when "Send to Attempt live" is on for the meet.
pub fn live_file_name(meet_id: &str) -> String {
    format!("{}-attempt-live.txt", timings::safe_id(meet_id))
}

enum Job {
    Read { log: PathBuf, video: PathBuf, live: PathBuf },
    Append { path: PathBuf, text: String },
    Write { path: PathBuf, text: String, what: What },
    Finish(mpsc::Sender<()>),
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum What {
    Export { attempts: usize },
    Video,
    Live,
}

enum Done {
    /// The log's text (empty when there is none yet) and the video file's, if any.
    Read { log: PathBuf, text: Result<String, String>, video: Option<String>, live: Option<String> },
    Appended { error: Option<String> },
    Written { path: PathBuf, what: What, error: Option<String> },
}

fn run_job(job: Job) -> Option<Done> {
    Some(match job {
        Job::Read { log, video, live } => {
            let text = match fs::read(&log) {
                // A crash can leave half a character: the line is skipped, not the file.
                Ok(bytes) => Ok(String::from_utf8_lossy(&bytes).into_owned()),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(String::new()),
                Err(e) => Err(e.to_string()),
            };
            let video = fs::read_to_string(&video).ok();
            let live = fs::read_to_string(&live).ok();
            Done::Read { log, text, video, live }
        }
        Job::Append { path, text } => {
            let result = path.parent().map_or(Ok(()), fs::create_dir_all).and_then(|()| {
                let mut f = fs::OpenOptions::new().create(true).append(true).open(&path)?;
                f.write_all(text.as_bytes())?;
                f.flush()?;
                f.sync_data()
            });
            Done::Appended { error: result.err().map(|e| format!("{e} ({})", path.display())) }
        }
        Job::Write { path, text, what } => {
            let result = path.parent().map_or(Ok(()), fs::create_dir_all).and_then(|()| fs::write(&path, text.as_bytes()));
            Done::Written { path, what, error: result.err().map(|e| e.to_string()) }
        }
        Job::Finish(done) => {
            let _ = done.send(());
            return None;
        }
    })
}

/// Where file work runs.
pub struct Io(Runner);

enum Runner {
    /// Nothing is read or written (headless runs and tests that set no folder).
    Off,
    /// At once, on the calling thread (tests).
    #[cfg_attr(not(test), allow(dead_code))]
    Inline(VecDeque<Done>),
    Thread { jobs: mpsc::Sender<Job>, done: mpsc::Receiver<Done> },
}

impl Io {
    /// File work done at once, on the calling thread (tests).
    #[cfg(test)]
    pub fn inline() -> Io {
        Io(Runner::Inline(VecDeque::new()))
    }

    /// The writer thread. Off when it cannot start.
    pub fn thread() -> Io {
        let (jobs, rx) = mpsc::channel::<Job>();
        let (tx, done) = mpsc::channel();
        let spawned = std::thread::Builder::new().name("sd-timings".into()).spawn(move || {
            for job in rx {
                if let Some(d) = run_job(job) {
                    let _ = tx.send(d);
                }
            }
        });
        match spawned {
            Ok(_) => Io(Runner::Thread { jobs, done }),
            Err(_) => Io(Runner::Off),
        }
    }

    fn send(&mut self, job: Job) {
        match &mut self.0 {
            Runner::Off => {}
            Runner::Inline(q) => q.extend(run_job(job)),
            Runner::Thread { jobs, .. } => {
                let _ = jobs.send(job);
            }
        }
    }

    fn next_done(&mut self) -> Option<Done> {
        match &mut self.0 {
            Runner::Off => None,
            Runner::Inline(q) => q.pop_front(),
            Runner::Thread { done, .. } => done.try_recv().ok(),
        }
    }
}

enum Obs {
    Reads { t_ms: i64, reads: Vec<TimingRead>, lb: bool },
    Stream { t_ms: i64, live: bool },
}

/// One meet's log, open.
pub struct Log {
    pub meet_id: String,
    pub rehearsal: bool,
    pub path: PathBuf,
    tracker: Tracker,
    /// Everything in the file: what was read at open, then what was appended.
    pub events: Vec<Event>,
    /// Lines of the file that could not be read (a crash mid-line, say).
    pub skipped: usize,
    /// The file was read; until then observations wait in `pending`.
    pub loaded: bool,
    pending: Vec<Obs>,
    /// The file ends in half a line (a crash mid-write): the next append starts on a new line,
    /// or its first event would be glued to the broken one and lost with it.
    torn: bool,
}

pub struct Timings {
    /// The folder; `None`: nothing is logged (headless runs, tests that set none).
    pub dir: Option<PathBuf>,
    pub io: Io,
    pub log: Option<Log>,
    /// "YouTube video": ids or links, kept per meet in `<id>-video.txt`.
    pub video: TextEdit,
    /// The last export or copy: its colour and line.
    pub status: Option<(Link, String)>,
    /// OBS's last stream report: (live, when it started or stopped).
    stream: Option<(bool, i64)>,
    /// A write failed and was said; quiet after.
    failed: bool,
}

impl Timings {
    pub fn off() -> Timings {
        Timings { dir: None, io: Io(Runner::Off), log: None, video: TextEdit::new(""), status: None, stream: None, failed: false }
    }

    /// Logging into `dir`, with file work on `io`.
    pub fn new(dir: PathBuf, io: Io) -> Timings {
        Timings { dir: Some(dir), io, ..Timings::off() }
    }

    /// At quit: waits (at most [`FINISH_WAIT`]) for the writes already asked for.
    pub fn finish(&mut self) {
        if let Runner::Thread { jobs, .. } = &self.io.0 {
            let (done, wait) = mpsc::channel();
            if jobs.send(Job::Finish(done)).is_ok() {
                let _ = wait.recv_timeout(FINISH_WAIT);
            }
        }
    }
}

/// A meet opens (Connect, or a recording starts): its log is read, then continued. The same meet
/// again (a reconnect) changes nothing.
pub fn open(app: &mut App, meet_id: &str, rehearsal: bool) {
    let t = &mut app.timings;
    let Some(dir) = t.dir.clone() else { return };
    if t.log.as_ref().is_some_and(|l| l.meet_id == meet_id && l.rehearsal == rehearsal) {
        return;
    }
    let path = dir.join(timings::log_file_name(meet_id, rehearsal));
    if t.log.as_ref().is_some_and(|l| l.meet_id != meet_id) {
        // Another meet's video is not this one's.
        t.video = TextEdit::new("");
    }
    // The stream's state goes first, so a stream already live is in the log.
    let pending = t.stream.map(|(live, t_ms)| vec![Obs::Stream { t_ms, live }]).unwrap_or_default();
    t.log = Some(Log { meet_id: meet_id.to_string(), rehearsal, path: path.clone(), tracker: Tracker::new(), events: Vec::new(), skipped: 0, loaded: false, pending, torn: false });
    t.status = None;
    t.io.send(Job::Read { log: path, video: dir.join(video_file_name(meet_id)), live: dir.join(live_file_name(meet_id)) });
    pump(app);
}

/// A recording ended: its rehearsal log closes, so a later stream never lands in it.
pub fn close_rehearsal(app: &mut App) {
    if app.timings.log.as_ref().is_some_and(|l| l.rehearsal) {
        app.timings.log = None;
    }
}

/// Reads drained from the reader this poll, stamped now.
pub fn on_reads(app: &mut App, reads: Vec<TimingRead>) {
    if reads.is_empty() {
        return;
    }
    let lb = app.lc.unit() == "lb";
    observe(app, Obs::Reads { t_ms: now_ms(), reads, lb });
}

/// [`on_reads`] at a given time and unit (tests).
#[cfg(test)]
pub fn on_reads_at(app: &mut App, t_ms: i64, reads: Vec<TimingRead>, lb: bool) {
    observe(app, Obs::Reads { t_ms, reads, lb });
}

/// OBS reported the stream: `secs` is how long it has been live.
pub fn on_stream(app: &mut App, live: bool, secs: Option<u32>) {
    let now = now_ms();
    let t_ms = if live { now - i64::from(secs.unwrap_or(0)) * 1000 } else { now };
    on_stream_at(app, t_ms, live);
}

/// [`on_stream`] with the time of the start or stop already worked out.
pub fn on_stream_at(app: &mut App, t_ms: i64, live: bool) {
    // A repeated report keeps the first time (the start, not the last report).
    if app.timings.stream.is_some_and(|(l, _)| l == live) {
        return;
    }
    app.timings.stream = Some((live, t_ms));
    observe(app, Obs::Stream { t_ms, live });
}

fn observe(app: &mut App, obs: Obs) {
    let Some(log) = &mut app.timings.log else { return };
    if !log.loaded {
        log.pending.push(obs);
        return;
    }
    let new = apply(log, obs);
    append(app, new);
}

/// The events one observation adds.
fn apply(log: &mut Log, obs: Obs) -> Vec<Event> {
    let t = &mut log.tracker;
    let mut out = Vec::new();
    match obs {
        Obs::Stream { t_ms, live } => out.extend(t.observe_stream(t_ms, live)),
        Obs::Reads { t_ms, reads, lb } => {
            for read in reads {
                for c in &read.current {
                    // Until the attempt's document is known there is nothing to log it with.
                    let (Some(lifter_ref), Some(lift), Some(attempt)) = (&c.lifter_id, c.lift, c.attempt) else { continue };
                    let call = Call {
                        platform_ref: c.platform_id.clone(),
                        attempt_ref: c.attempt_id.clone(),
                        lifter_ref: lifter_ref.clone(),
                        lifter_name: c.lifter_name.clone().unwrap_or_default(),
                        lift,
                        attempt,
                        weight_kg: c.weight.map(|w| if lb { timings::kg_from_lb(w) } else { w }),
                    };
                    out.extend(t.observe_current(t_ms, Some(&call)));
                }
                for d in &read.decisions {
                    let Some(platform) = t.called_on(&d.attempt_id).map(str::to_owned) else { continue };
                    out.extend(t.observe_result(t_ms, &platform, &d.attempt_id, Some(d.result)));
                }
            }
        }
    }
    log.events.extend(out.iter().cloned());
    out
}

fn append(app: &mut App, events: Vec<Event>) {
    let Some(log) = &mut app.timings.log else { return };
    if events.is_empty() {
        return;
    }
    let mut text: String = if std::mem::take(&mut log.torn) { "\n".into() } else { String::new() };
    text.extend(events.iter().map(|e| timings::to_line(e) + "\n"));
    let path = log.path.clone();
    app.timings.io.send(Job::Append { path, text });
    pump(app);
}

/// Handles finished file work. True when anything shown changed.
fn pump(app: &mut App) -> bool {
    let mut changed = false;
    while let Some(done) = app.timings.io.next_done() {
        changed = true;
        match done {
            Done::Read { log, text, video, live } => loaded(app, &log, text, video, live),
            Done::Appended { error: Some(e) } => {
                if !std::mem::replace(&mut app.timings.failed, true) {
                    app.say(format!("The timings log is not being saved: {e}."));
                }
            }
            Done::Appended { error: None } => {}
            Done::Written { path, what, error } => written(app, &path, what, error),
        }
    }
    changed
}

/// From `dispatch::poll`. True when anything shown changed.
pub fn poll(app: &mut App) -> bool {
    pump(app)
}

fn loaded(app: &mut App, path: &Path, text: Result<String, String>, video: Option<String>, live: Option<String>) {
    // A read for a log closed or replaced since is dropped.
    if !app.timings.log.as_ref().is_some_and(|l| l.path == path && !l.loaded) {
        return;
    }
    let text = match text {
        Ok(text) => text,
        Err(e) => {
            let line = format!("The timings log {} could not be read: {e}. New lines are added to it.", path.display());
            app.say(line);
            String::new()
        }
    };
    let t = &mut app.timings;
    let Some(log) = t.log.as_mut() else { return };
    let (events, skipped) = timings::parse_log(&text);
    log.torn = !text.is_empty() && !text.ends_with('\n');
    log.tracker = Tracker::from_log(&events);
    log.events = events;
    log.skipped = skipped;
    log.loaded = true;
    let pending = std::mem::take(&mut log.pending);
    let resumed = !log.events.is_empty();
    match video {
        Some(v) => t.video = TextEdit::new(v.trim()),
        // Typed before the meet opened: it is this meet's now.
        None if !t.video.text.trim().is_empty() => video_edited(app),
        None => {}
    }
    let (meet_id, rehearsal) = app.timings.log.as_ref().map(|l| (l.meet_id.clone(), l.rehearsal)).unwrap_or_default();
    crate::attempt_live::opened(app, &meet_id, rehearsal, live.is_some_and(|l| l.trim() == "on"));
    if resumed {
        let n = app.timings.log.as_ref().map_or(0, |l| timings::rows(&l.events).len());
        let line = format!("Timings log continued: {}.", attempts_text(n));
        app.say(line);
    }
    let mut new = Vec::new();
    for obs in pending {
        if let Some(log) = app.timings.log.as_mut() {
            new.extend(apply(log, obs));
        }
    }
    append(app, new);
}

fn written(app: &mut App, path: &Path, what: What, error: Option<String>) {
    match (what, error) {
        (What::Export { attempts }, None) => {
            let line = format!("Timings exported: {} to {}.", attempts_text(attempts), path.display());
            app.timings.status = Some((Link::Ok, line.clone()));
            app.say(line);
        }
        (What::Export { .. }, Some(e)) => {
            let line = format!("Timings not exported: {e}.");
            app.timings.status = Some((Link::Down, line.clone()));
            app.say(line);
        }
        (What::Video | What::Live, None) => {}
        (What::Video, Some(e)) => app.say(format!("The YouTube video was not saved: {e}.")),
        (What::Live, Some(e)) => app.say(format!("Send to Attempt live was not saved for this meet: {e}.")),
    }
}

/// "1 attempt", "12 attempts".
fn attempts_text(n: usize) -> String {
    if n == 1 { "1 attempt".into() } else { format!("{n} attempts") }
}

/// The YouTube video field changed: saved for this meet.
pub fn video_edited(app: &mut App) {
    let (Some(dir), Some(log)) = (&app.timings.dir, &app.timings.log) else { return };
    if !log.loaded {
        // Saved once the meet's own file was read (it would replace what is typed otherwise).
        return;
    }
    let path = dir.join(video_file_name(&log.meet_id));
    let text = app.timings.video.text.trim().to_string();
    app.timings.io.send(Job::Write { path, text, what: What::Video });
    pump(app);
}

/// "Send to Attempt live" changed: saved for this meet (only a real meet's log has one).
pub fn live_edited(app: &mut App) {
    let (Some(dir), Some(log)) = (&app.timings.dir, &app.timings.log) else { return };
    if !log.loaded || log.rehearsal {
        return;
    }
    let path = dir.join(live_file_name(&log.meet_id));
    let text = if app.live.on { "on" } else { "off" }.to_string();
    app.timings.io.send(Job::Write { path, text, what: What::Live });
    pump(app);
}

/// A log that is shown but never read or written (headless scenes): `meet_id`'s, loaded, empty.
pub fn shown_log(app: &mut App, meet_id: &str, rehearsal: bool) {
    let path = PathBuf::from(timings::log_file_name(meet_id, rehearsal));
    app.timings.log = Some(Log { meet_id: meet_id.to_string(), rehearsal, path, tracker: Tracker::new(), events: Vec::new(), skipped: 0, loaded: true, pending: Vec::new(), torn: false });
}

/// The line under the buttons.
pub fn summary(app: &App) -> String {
    let t = &app.timings;
    if t.dir.is_none() {
        return "Not saved in this window.".into();
    }
    let Some(log) = &t.log else { return "The timings log starts when a meet is connected.".into() };
    if !log.loaded {
        return "Reading the timings log.".into();
    }
    let mut s = format!("{} logged so far.", attempts_text(timings::rows(&log.events).len()));
    if log.rehearsal {
        s.push_str(" Rehearsal log.");
    }
    match log.skipped {
        0 => {}
        1 => s.push_str(" 1 damaged line skipped."),
        n => s.push_str(&format!(" {n} damaged lines skipped.")),
    }
    s
}

/// The export and the chapters can be made.
pub fn ready(app: &App) -> bool {
    app.timings.log.as_ref().is_some_and(|l| l.loaded)
}

fn meta(app: &App, log: &Log) -> Meta {
    let info = app.lc.info.as_ref();
    Meta {
        generator: GENERATOR.into(),
        exported_at_ms: now_ms(),
        meet_id: log.meet_id.clone(),
        meet_name: app.lc.meet_name().unwrap_or_default().to_string(),
        meet_date: info.map(|i| timings::iso_date(&i.date, &i.date_format)).unwrap_or_default(),
        clock_offset_ms: None,
        youtube_video_ids: timings::video_ids(&app.timings.video.text),
        rehearsal: log.rehearsal,
    }
}

/// The export's file name for the open log.
pub fn export_name(app: &App) -> Option<String> {
    app.timings.log.as_ref().map(|l| timings::export_file_name(&l.meet_id, l.rehearsal))
}

/// Writes the export to `path` (on the thread).
pub fn export_to(app: &mut App, path: PathBuf) {
    let Some(log) = app.timings.log.as_ref().filter(|l| l.loaded) else { return };
    let file = timings::export(&log.events, &meta(app, log));
    let attempts = file["attempts"].as_array().map_or(0, Vec::len);
    let mut text = serde_json::to_string_pretty(&file).unwrap_or_default();
    text.push('\n');
    app.timings.io.send(Job::Write { path, text, what: What::Export { attempts } });
    pump(app);
}

/// "Export timings for Attempt": a Save dialog named for the meet; when no dialog can open, the
/// timings folder.
pub fn export_pressed(app: &mut App, tx: &mut Tx) {
    let (Some(dir), Some(name)) = (app.timings.dir.clone(), export_name(app)) else { return };
    if !ready(app) {
        return;
    }
    let options = FileDialogOptions {
        title: "Save the timings for Attempt".into(),
        directory: Some(dir.clone()).filter(|d| d.is_dir()),
        file_name: Some(name.clone()),
        ..Default::default()
    }
    .filter("Timings", &["json"]);
    tx.save_file(options, move |a: &mut App, result, _: &mut Tx| match result {
        Ok(Some(path)) => export_to(a, path),
        Ok(None) => {}
        Err(_) => export_to(a, dir.join(name)),
    });
}

/// "Copy chapters by lifter": one chapter per attempt at its call, from the stream's start.
pub fn copy_chapters(app: &mut App, tx: &mut Tx) {
    let Some(log) = app.timings.log.as_ref().filter(|l| l.loaded) else { return };
    let lines = timings::attempt_chapters(&log.events, None);
    if lines.is_empty() {
        app.timings.status = Some((Link::Warn, "No chapters: the timings log has no stream start yet.".into()));
        return;
    }
    tx.copy(lines.join("\n"));
    let n = lines.len();
    let mut line = format!("Chapters by lifter copied: {n} chapters.");
    if n < 3 {
        line.push_str(" YouTube needs at least three.");
    }
    app.timings.status = Some((Link::Ok, line.clone()));
    app.say(line);
}
