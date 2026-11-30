//! The clip library: with "Lift clips: Keep every lift" (OBS tab) every decided attempt is kept as
//! a named clip, whether or not a replay is shown and whether or not Auto is on.
//!
//! About `rules.replay_delay_s` after each decision ([`poll`]) the app sends `Cmd::SaveClip`; the
//! crate saves the clean recorder's buffer (one save shared with a replay asked for at the same
//! moment) and answers `ClipSaved(path)` or `ClipFailed`. Answers come in the order asked, so they
//! are matched to the decisions first in, first out. A request with no answer after
//! [`ANSWER_TIMEOUT_S`] gets its row without a clip but keeps its place in the queue, marked: an
//! answer that still comes for it is copied as `<NNN> unmatched clip.<ext>` (and logged), never
//! given to the next lift. The file is then COPIED, on one background
//! thread ([`Worker`]), to
//!
//! `<library>\<meet>\<YYYY-MM-DD>\<Session S Flight F>\<NNN> <Lifter> - <Lift> <attempt> - <weight> <kg|lb> - <good|no lift>.<ext>`
//!
//! where NNN counts the day's clips (the thread reads the day folder once for the highest number
//! already there, so a restart carries on), and one row per decided attempt is appended to
//! `lifts.csv` in the day folder (UTF-8 with BOM, every field quoted, created with a header). An
//! attempt whose clip failed gets its row with an empty clip name. The row ends with each
//! referee's cards and the no-lift reasons (`reasons::words`). The file is only ever appended to:
//! when the day's `lifts.csv` was started with another header (an older Stream Desk, before the
//! card columns), the rows go to `lifts 2.csv` beside it (then `lifts 3.csv`, ...), the first
//! file that is new or has this header ([`csv_path`]), so no row is ever written under the
//! wrong columns. Every name is made safe for
//! Windows ([`clean`]): no component can leave its folder. The originals in the replays folder are
//! pruned to the newest two after each copy (`obs_clean::prune`), but an original whose copy is
//! pending or in progress is pinned ([`Pins`]) and never pruned until it is done; the library is
//! never pruned.
//!
//! Nothing is written without a library folder (tests and headless runs have none until a test
//! sets one); the real window's default is `%USERPROFILE%\Videos\Stream Desk clips`.

use std::collections::{HashMap, HashSet, VecDeque};
use std::fs;
use std::io::Write;
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex, mpsc};

use sd_model::{Lift, RefCall, Verdict};
use sd_obs::Cmd;

use crate::state::App;
use crate::ui::now::kg;

/// "Lift clips" choices.
pub const KEEP_NEWEST: &str = "newest";
pub const KEEP_EVERY: &str = "every";
/// The library's folder name under the user's Videos folder.
pub const FOLDER: &str = "Stream Desk clips";
pub const CSV: &str = "lifts.csv";
/// A `SaveClip` with no answer by then is given up (the session ended under it).
pub const ANSWER_TIMEOUT_S: f64 = 20.0;
/// Under this much free space (MB, where OBS records) the ready check warns.
pub const LOW_SPACE_MB: f64 = 20.0 * 1024.0;
/// How often results are looked for while the thread has work.
const WAKE_S: f64 = 0.25;
/// Longest lifter or meet name kept in a file name, in characters.
const NAME_MAX: usize = 60;
/// Longest file or folder name written, in characters.
const COMPONENT_MAX: usize = 150;
const BAD_CHARS: &[char] = &['<', '>', ':', '"', '/', '\\', '|', '?', '*'];

/// One decided attempt, as the clip's name, the CSV row and the timestamps need it.
#[derive(Clone, Debug, PartialEq)]
pub struct Decided {
    pub id: String,
    pub name: String,
    pub team: String,
    pub class: String,
    pub lift: Lift,
    pub attempt: u8,
    pub weight: Option<f32>,
    pub unit: &'static str,
    pub good: bool,
    pub lights: Option<[Verdict; 3]>,
    /// Each referee's call with their cards, when known.
    pub calls: Option<[RefCall; 3]>,
    /// "Depth: left, head." for a no-lift with cards, else empty.
    pub reasons: String,
    pub session: Option<u32>,
    pub flight: String,
    pub meet: String,
    /// The stream's elapsed seconds, while live.
    pub stream_s: Option<u32>,
    /// Wall clock: "2026-11-21" and "14:03:27".
    pub date: String,
    pub time: String,
}

/// The wall clock's date and time with seconds: ("2026-11-21", "14:03:27").
pub fn wall_now() -> (String, String) {
    let ms = rune::time::system_now().duration_since(rune::time::UNIX_EPOCH).map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(0));
    let t = rune::time::LocalTime::at(ms);
    (format!("{:04}-{:02}-{:02}", t.year, t.month, t.day), format!("{:02}:{:02}:{:02}", t.hour, t.minute, t.second))
}

/// The stream's elapsed seconds while it is live.
pub fn stream_secs(app: &App) -> Option<u32> {
    if app.obs_conn.live() { app.status.stream_secs } else { None }
}

/// The session of a lifter, from the LiftingCast roster.
pub fn session_of(app: &App, id: &str) -> Option<u32> {
    app.feed.roster.as_ref().and_then(|r| r.first_entry(id)).and_then(|e| e.session)
}

/// The attempt `decided.rs` found, as the clip's name, its CSV row and the timestamps need it:
/// the lifter `last` names, also when the next lifter was called in the same update.
pub fn decided(app: &App, f: &crate::decided::Found) -> Decided {
    let l = &f.lifter;
    let entry = app.feed.roster.as_ref().and_then(|r| r.first_entry(&l.id));
    let flight = entry.map(|e| e.flight.clone()).filter(|f| !f.is_empty()).unwrap_or_else(|| f.flight.clone());
    let (date, time) = wall_now();
    Decided {
        id: l.id.clone(),
        name: l.name.clone(),
        team: l.team.clone(),
        class: l.class_label.clone(),
        lift: f.lift,
        attempt: f.attempt.clamp(1, 3),
        weight: f.weight(),
        unit: app.lc.unit(),
        good: f.result == Verdict::Good,
        lights: f.lights,
        calls: f.calls,
        reasons: if f.result == Verdict::Bad { crate::reasons::words(&app.reasons.table, f.lift, f.calls.as_ref()) } else { String::new() },
        session: entry.and_then(|e| e.session),
        flight,
        meet: app.lc.meet_name().unwrap_or(&app.meet_name).to_string(),
        stream_s: stream_secs(app),
        date,
        time,
    }
}

// ---------------------------------------------------------------- names

fn reserved(s: &str) -> bool {
    let stem = s.split('.').next().unwrap_or_default().trim_end().to_ascii_uppercase();
    let numbered = |p: &str| stem.len() == 4 && stem.starts_with(p) && stem[3..].chars().all(|c| matches!(c, '1'..='9'));
    matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$") || numbered("COM") || numbered("LPT")
}

/// `s` as one safe Windows file or folder name: `<>:"/\|?*` and control characters stripped,
/// spaces collapsed, at most `max` characters, no trailing dots or spaces, never empty, never a
/// device name (CON, NUL, COM1, ...) and never "." or "..".
pub fn clean(s: &str, max: usize) -> String {
    let kept: String = s.chars().filter(|c| !c.is_control() && !BAD_CHARS.contains(c)).collect();
    let mut out: String = kept.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(max.max(1)).collect();
    out = out.trim_end_matches(['.', ' ']).trim_start().to_string();
    if out.is_empty() {
        out = "Unknown".into();
    }
    if reserved(&out) {
        out.insert(0, '_');
    }
    out
}

/// True when `name` is one plain path component (what [`clean`] gives).
pub fn is_plain(name: &str) -> bool {
    let mut parts = Path::new(name).components();
    matches!((parts.next(), parts.next()), (Some(Component::Normal(_)), None)) && !name.contains(BAD_CHARS)
}

/// "142.5 kg", or "no weight".
pub fn weight_text(d: &Decided) -> String {
    d.weight.map_or_else(|| "no weight".to_string(), |w| format!("{} {}", kg(w), d.unit))
}

/// "001 Ana Diaz - Squat 2 - 142.5 kg - good.mkv".
pub fn clip_name(n: u32, d: &Decided, ext: &str) -> String {
    let result = if d.good { "good" } else { "no lift" };
    let stem = format!("{n:03} {} - {} {} - {} - {result}", clean(&d.name, NAME_MAX), d.lift.label(), d.attempt, weight_text(d));
    let stem = clean(&stem, COMPONENT_MAX);
    let ext: String = ext.chars().filter(char::is_ascii_alphanumeric).take(8).collect();
    if ext.is_empty() { stem } else { format!("{stem}.{ext}") }
}

/// "Session 2 Flight B" (or "Flight B", "Session 2", "No flight").
pub fn flight_folder(d: &Decided) -> String {
    let f = d.flight.trim();
    let s = match (d.session, f.is_empty()) {
        (Some(s), false) => format!("Session {s} Flight {f}"),
        (Some(s), true) => format!("Session {s}"),
        (None, false) => format!("Flight {f}"),
        (None, true) => "No flight".into(),
    };
    clean(&s, NAME_MAX)
}

/// `<library>\<meet>\<date>`.
pub fn day_dir(library: &Path, meet: &str, date: &str) -> PathBuf {
    library.join(clean(meet, NAME_MAX)).join(clean(date, 10))
}

// ---------------------------------------------------------------- lifts.csv

pub const CSV_HEADER: [&str; 20] = [
    "Stream time", "Time", "Session", "Flight", "Lifter", "Team", "Class", "Lift", "Attempt", "Weight", "Unit", "Result", "Light 1", "Light 2", "Light 3", "Clip", "Cards 1",
    "Cards 2", "Cards 3", "Reasons",
];

/// One quoted field; text that Excel would read as a formula starts with an apostrophe.
pub fn field(s: &str) -> String {
    let s = if s.starts_with(['=', '+', '-', '@', '\t', '\r']) { format!("'{s}") } else { s.to_string() };
    format!("\"{}\"", s.replace('"', "\"\""))
}

fn light(v: Option<Verdict>) -> &'static str {
    match v {
        Some(Verdict::Good) => "white",
        Some(Verdict::Bad) => "red",
        None => "",
    }
}

pub fn csv_row(d: &Decided, clip: &str) -> String {
    let l = |i: usize| light(d.lights.map(|ls| ls[i]));
    let card = |i: usize| d.calls.as_ref().map(|c| crate::reasons::cards_cell(&c[i])).unwrap_or_default();
    let cells = [
        d.stream_s.map(sd_core::chapters::stamp).unwrap_or_default(),
        format!("{} {}", d.date, d.time),
        d.session.map(|s| s.to_string()).unwrap_or_default(),
        d.flight.clone(),
        d.name.clone(),
        d.team.clone(),
        d.class.clone(),
        d.lift.label().to_string(),
        d.attempt.to_string(),
        d.weight.map(kg).unwrap_or_default(),
        d.unit.to_string(),
        if d.good { "good" } else { "no lift" }.to_string(),
        l(0).to_string(),
        l(1).to_string(),
        l(2).to_string(),
        clip.to_string(),
        card(0),
        card(1),
        card(2),
        d.reasons.clone(),
    ];
    let mut line = cells.iter().map(|c| field(c)).collect::<Vec<_>>().join(",");
    line.push_str("\r\n");
    line
}

/// The header line as written (without the BOM and line end).
pub fn header_line() -> String {
    CSV_HEADER.iter().map(|h| field(h)).collect::<Vec<_>>().join(",")
}

/// The first line of a file, BOM stripped; `None` when it is missing or empty. Reads at most a
/// few kilobytes.
fn first_line(path: &Path) -> Option<String> {
    use std::io::Read;
    let mut buf = Vec::new();
    fs::File::open(path).ok()?.take(8192).read_to_end(&mut buf).ok()?;
    let text = String::from_utf8_lossy(&buf);
    let text = text.trim_start_matches('\u{feff}');
    if text.is_empty() {
        return None;
    }
    Some(text.split(['\r', '\n']).next().unwrap_or_default().to_string())
}

/// Where this day's rows go: `lifts.csv`, else the first of `lifts 2.csv`, `lifts 3.csv`, ...
/// that is new or empty or starts with [`header_line`] (see the module docs).
pub fn csv_path(day: &Path) -> PathBuf {
    let header = header_line();
    for n in 1..=99u32 {
        let p = day.join(if n == 1 { CSV.to_string() } else { format!("lifts {n}.csv") });
        match first_line(&p) {
            None => return p,
            Some(h) if h == header => return p,
            Some(_) => {}
        }
    }
    day.join("lifts 100.csv")
}

fn append_row(day: &Path, d: &Decided, clip: &str) -> std::io::Result<()> {
    fs::create_dir_all(day)?;
    let mut f = fs::OpenOptions::new().create(true).append(true).open(csv_path(day))?;
    let mut text = String::new();
    if f.metadata()?.len() == 0 {
        text.push('\u{feff}');
        text.push_str(&header_line());
        text.push_str("\r\n");
    }
    text.push_str(&csv_row(d, clip));
    f.write_all(text.as_bytes())?;
    f.flush()
}

// ---------------------------------------------------------------- the worker thread

/// Originals whose copy into the library is pending or in progress: no pruning deletes them
/// (`obs_clean::prune`, `obs_clean::clip_used`). Pinned on `ClipSaved`, unpinned by the thread once
/// the copy finished or failed. Compared by file name (OBS's names carry the date and time).
#[derive(Clone, Default)]
pub struct Pins(Arc<Mutex<HashSet<std::ffi::OsString>>>);

impl Pins {
    fn set(&self) -> std::sync::MutexGuard<'_, HashSet<std::ffi::OsString>> {
        self.0.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    pub fn pin(&self, p: &Path) {
        if let Some(n) = p.file_name() {
            self.set().insert(n.to_os_string());
        }
    }

    pub fn unpin(&self, p: &Path) {
        if let Some(n) = p.file_name() {
            self.set().remove(n);
        }
    }

    pub fn pinned(&self, p: &Path) -> bool {
        p.file_name().is_some_and(|n| self.set().contains(n))
    }
}

enum Job {
    /// Copy `src` (when the clip saved) into the library, then append the CSV row; an `unmatched`
    /// clip (a late answer, `lift` the attempt given up before it) is copied without a row.
    Clip { lift: Box<Decided>, src: Option<PathBuf>, library: PathBuf, prune: Option<PathBuf>, unmatched: bool },
    /// Write a whole text file (the timestamps).
    Text { path: PathBuf, text: String },
}

pub enum Done {
    Clip { file: Option<PathBuf>, bytes: Option<u64>, error: Option<String>, unmatched: bool },
    Text { path: PathBuf, error: Option<String> },
}

struct Worker {
    jobs: mpsc::Sender<Job>,
    done: mpsc::Receiver<Done>,
}

/// The highest "NNN " number in the day folder's flight folders, plus one.
fn first_free(day: &Path) -> u32 {
    let lead = |name: &str| -> Option<u32> {
        let digits: String = name.chars().take_while(char::is_ascii_digit).collect();
        (!digits.is_empty() && name[digits.len()..].starts_with(' ')).then(|| digits.parse().ok()).flatten()
    };
    let Ok(folders) = fs::read_dir(day) else { return 1 };
    let mut max = 0;
    for f in folders.filter_map(Result::ok).filter(|e| e.file_type().is_ok_and(|t| t.is_dir())) {
        let Ok(files) = fs::read_dir(f.path()) else { continue };
        for e in files.filter_map(Result::ok) {
            if let Some(n) = e.file_name().to_str().and_then(lead) {
                max = max.max(n);
            }
        }
    }
    max + 1
}

/// "007 unmatched clip.mkv".
pub fn unmatched_name(n: u32, ext: &str) -> String {
    let ext: String = ext.chars().filter(char::is_ascii_alphanumeric).take(8).collect();
    if ext.is_empty() { format!("{n:03} unmatched clip") } else { format!("{n:03} unmatched clip.{ext}") }
}

fn copy_clip(numbers: &mut HashMap<PathBuf, u32>, day: &Path, lift: &Decided, src: &Path, unmatched: bool) -> Result<(PathBuf, u64), String> {
    let folder = day.join(flight_folder(lift));
    fs::create_dir_all(&folder).map_err(|e| format!("could not create {}: {e}", folder.display()))?;
    let ext = src.extension().and_then(|e| e.to_str()).unwrap_or_default();
    let mut n = *numbers.entry(day.to_path_buf()).or_insert_with(|| first_free(day));
    let dest = loop {
        let name = if unmatched { unmatched_name(n, ext) } else { clip_name(n, lift, ext) };
        if !is_plain(&name) {
            return Err(format!("{name} is not a safe file name"));
        }
        let dest = folder.join(&name);
        if !dest.exists() {
            break dest;
        }
        n += 1;
    };
    numbers.insert(day.to_path_buf(), n + 1);
    let bytes = fs::copy(src, &dest).map_err(|e| format!("could not copy {}: {e}", src.display()))?;
    Ok((dest, bytes))
}

/// The thread's state: the next number per day folder, the pins, and (tests) a copy delay.
struct Shop {
    numbers: HashMap<PathBuf, u32>,
    pins: Pins,
    delay: std::time::Duration,
}

fn work(shop: &mut Shop, job: Job) -> Done {
    match job {
        Job::Text { path, text } => {
            let error = path.parent().map_or(Ok(()), fs::create_dir_all).and_then(|()| fs::write(&path, text)).err().map(|e| e.to_string());
            Done::Text { path, error }
        }
        Job::Clip { lift, src, library, prune, unmatched } => {
            let day = day_dir(&library, &lift.meet, &lift.date);
            let (mut file, mut bytes, mut error) = (None, None, None);
            if let Some(src) = src {
                if !shop.delay.is_zero() {
                    std::thread::sleep(shop.delay);
                }
                match copy_clip(&mut shop.numbers, &day, &lift, &src, unmatched) {
                    Ok((f, b)) => (file, bytes) = (Some(f), Some(b)),
                    Err(e) => error = Some(e),
                }
                // Copied or failed: the original may be pruned from now on.
                shop.pins.unpin(&src);
            }
            if !unmatched {
                let clip = file.as_ref().and_then(|f| f.file_name()).map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                if let Err(e) = append_row(&day, &lift, &clip) {
                    error.get_or_insert(format!("could not write {CSV}: {e}"));
                }
            }
            if let Some(dir) = prune {
                crate::obs_clean::prune(&dir, crate::obs_clean::KEEP_CLIPS, &shop.pins);
            }
            Done::Clip { file, bytes, error, unmatched }
        }
    }
}

fn spawn(pins: Pins, delay: std::time::Duration) -> Option<Worker> {
    let (jobs, rx) = mpsc::channel::<Job>();
    let (tx, done) = mpsc::channel();
    let spawned = std::thread::Builder::new().name("sd-clips".into()).spawn(move || {
        let mut shop = Shop { numbers: HashMap::new(), pins, delay };
        for job in rx {
            if tx.send(work(&mut shop, job)).is_err() {
                return;
            }
        }
    });
    spawned.ok().map(|_| Worker { jobs, done })
}

// ---------------------------------------------------------------- the app's side

/// A `SaveClip` sent and not yet answered.
struct Asked {
    /// Rune clock when it was sent.
    at: f64,
    lift: Decided,
    /// No answer within [`ANSWER_TIMEOUT_S`]: its row went without a clip. It keeps its place, so
    /// a late answer goes to an unmatched clip instead of the next lift.
    timed_out: bool,
}

pub struct Clips {
    /// "Lift clips: Keep every lift".
    pub keep_every: bool,
    /// The library folder in use; empty: none (nothing is written).
    pub library: PathBuf,
    /// The operator chose `library` (saved in settings); otherwise it is the default.
    pub chosen: bool,
    /// Decisions waiting for their save: (due, attempt).
    pending: Vec<(f64, Decided)>,
    /// `SaveClip`s sent and not yet answered, oldest first (answers come in the order asked).
    awaiting: VecDeque<Asked>,
    worker: Option<Worker>,
    /// Originals the thread has still to copy (never pruned meanwhile).
    pub pins: Pins,
    /// Tests: the thread waits this long before each copy.
    #[cfg(test)]
    pub copy_delay: std::time::Duration,
    /// Jobs given to the thread and not yet reported back.
    outstanding: usize,
    /// Clips copied into the library in this run, and their bytes.
    pub saved: u32,
    pub bytes: u64,
    /// The last failure said in the log (the same one is not said twice in a row).
    said: Option<String>,
    /// Files the thread wrote in this run, newest last (tests read them).
    pub written: Vec<PathBuf>,
}

impl Clips {
    pub fn new() -> Clips {
        Clips {
            keep_every: false,
            library: PathBuf::new(),
            chosen: false,
            pending: Vec::new(),
            awaiting: VecDeque::new(),
            worker: None,
            pins: Pins::default(),
            #[cfg(test)]
            copy_delay: std::time::Duration::ZERO,
            outstanding: 0,
            saved: 0,
            bytes: 0,
            said: None,
            written: Vec::new(),
        }
    }

    /// The average size of a clip copied so far (bytes).
    pub fn average(&self) -> Option<u64> {
        (self.saved > 0).then(|| self.bytes / u64::from(self.saved))
    }

    /// Jobs still with the thread (tests wait for 0).
    pub fn busy(&self) -> bool {
        self.outstanding > 0
    }

    /// Tests: decisions waiting for their save, and saves waiting for OBS's answer.
    #[cfg(test)]
    pub fn queued(&self) -> (usize, usize) {
        (self.pending.len(), self.awaiting.len())
    }

    /// Tests: a saved clip for `lift` straight to the thread.
    #[cfg(test)]
    pub fn saved_for_test(&mut self, lift: Decided, src: PathBuf) {
        let library = self.library.clone();
        self.send(Job::Clip { lift: Box::new(lift), src: Some(src), library, prune: None, unmatched: false });
    }

    fn send(&mut self, job: Job) -> bool {
        if self.worker.is_none() {
            #[cfg(test)]
            let delay = self.copy_delay;
            #[cfg(not(test))]
            let delay = std::time::Duration::ZERO;
            self.worker = spawn(self.pins.clone(), delay);
        }
        let src = match &job {
            Job::Clip { src: Some(src), .. } => Some(src.clone()),
            _ => None,
        };
        // Pinned before the thread can see the job, unpinned by it after the copy.
        if let Some(s) = &src {
            self.pins.pin(s);
        }
        let sent = self.worker.as_ref().is_some_and(|w| w.jobs.send(job).is_ok());
        if sent {
            self.outstanding += 1;
        } else {
            self.worker = None;
            if let Some(s) = &src {
                self.pins.unpin(s);
            }
        }
        sent
    }
}

/// `%USERPROFILE%\Videos\Stream Desk clips`; empty when `USERPROFILE` is not set. Reads an
/// environment variable only.
pub fn default_library() -> PathBuf {
    std::env::var_os("USERPROFILE").filter(|p| !p.is_empty()).map(|p| PathBuf::from(p).join("Videos").join(FOLDER)).unwrap_or_default()
}

/// "Lift clips" picker.
pub fn pick(app: &mut App, id: &str) {
    app.clips.keep_every = id == KEEP_EVERY;
}

/// The folder picker's answer.
pub fn choose(app: &mut App, dir: PathBuf) {
    app.clips.library = dir;
    app.clips.chosen = true;
    app.say(format!("Clip library: {}.", app.clips.library.display()));
}

fn say_once(app: &mut App, text: String) {
    if app.clips.said.as_deref() != Some(text.as_str()) {
        app.clips.said = Some(text.clone());
        app.say(text);
    }
}

/// From `dispatch::meet_changed` (before `next` replaces the meet) and `overlay_state::on_roster`.
pub fn on_meet(app: &mut App, d: Option<&Decided>, clock: f64) {
    if !app.clips.keep_every {
        return;
    }
    if let Some(d) = d {
        let due = clock + f64::from(app.engine.rules.replay_delay_s);
        app.clips.pending.push((due, d.clone()));
    }
}

/// A row (and a clip when `src` is given) for the thread; an `unmatched` clip gets no row.
/// Without a library nothing is written.
fn file(app: &mut App, lift: Decided, src: Option<PathBuf>, unmatched: bool) {
    if app.clips.library.as_os_str().is_empty() {
        say_once(app, "Lift clips: no clip library folder. Choose one on the OBS tab.".into());
        return;
    }
    let dir = &app.obs_form.replay_dir;
    let prune = (src.is_some() && !dir.as_os_str().is_empty()).then(|| dir.clone());
    let library = app.clips.library.clone();
    if !app.clips.send(Job::Clip { lift: Box::new(lift), src, library, prune, unmatched }) {
        say_once(app, "Lift clips: the clip library thread could not start.".into());
    }
}

/// A whole text file written by the thread (the timestamps). False when it could not be queued.
pub fn write_text(app: &mut App, path: PathBuf, text: String) -> bool {
    app.clips.send(Job::Text { path, text })
}

/// `Update::ClipSaved`: the oldest waiting attempt gets the file; when that one was given up
/// already, the file is kept as an unmatched clip in its flight folder.
pub fn saved(app: &mut App, path: String) {
    // Without the clean recorder the clip is the Replay Buffer's, written where OBS records.
    if !crate::obs_clean::ready(app) {
        crate::obs_health::learn_record_path(app, Path::new(&path));
    }
    match app.clips.awaiting.pop_front() {
        Some(Asked { lift, timed_out, .. }) => file(app, lift, Some(PathBuf::from(path)), timed_out),
        None => app.say("A clip arrived from OBS with no lift waiting for it. It was left in the replays folder."),
    }
}

/// `Update::ClipFailed`: the oldest waiting attempt gets its row without a clip (one given up
/// already has its row).
pub fn failed(app: &mut App, why: String) {
    if let Some(Asked { lift, timed_out: false, .. }) = app.clips.awaiting.pop_front() {
        say_once(app, format!("Lift clip not saved for {}: {}", lift.name, crate::obs::sentence(&why)));
        file(app, lift, None, false);
    }
}

/// From `dispatch::poll`, after the engine's timers (so a replay due now is asked for first):
/// sends the due `SaveClip`s, gives up on answers that never came and takes the thread's results.
/// Returns whether anything shown changed, and when to poll again.
pub fn poll(app: &mut App, clock: f64) -> (bool, Option<f64>) {
    let (due, later): (Vec<_>, Vec<_>) = std::mem::take(&mut app.clips.pending).into_iter().partition(|(t, _)| *t <= clock);
    app.clips.pending = later;
    let mut changed = !due.is_empty();
    for (_, d) in due {
        match &mut app.out.real {
            Some(real) if real.connected => {
                real.sink.send(Cmd::SaveClip);
                app.clips.awaiting.push_back(Asked { at: clock, lift: d, timed_out: false });
            }
            _ => {
                say_once(app, format!("Lift clip not saved for {}: OBS is not connected.", d.name));
                file(app, d, None, false);
            }
        }
    }
    let late: Vec<Decided> = app
        .clips
        .awaiting
        .iter_mut()
        .filter(|a| !a.timed_out && clock - a.at > ANSWER_TIMEOUT_S)
        .map(|a| {
            a.timed_out = true;
            a.lift.clone()
        })
        .collect();
    for d in late {
        say_once(app, format!("Lift clip not saved for {}: OBS did not answer.", d.name));
        file(app, d, None, false);
    }
    // A session that is not connected answers nothing more: what it gave up on is forgotten, so
    // the next session's answers go to the next lifts.
    if !app.out.real.as_ref().is_some_and(|r| r.connected) {
        app.clips.awaiting.retain(|a| !a.timed_out);
    }
    let results: Vec<Done> = app.clips.worker.as_ref().map(|w| w.done.try_iter().collect()).unwrap_or_default();
    changed |= !results.is_empty();
    for r in results {
        app.clips.outstanding = app.clips.outstanding.saturating_sub(1);
        match r {
            Done::Clip { file, bytes, error, unmatched } => {
                if let (Some(f), Some(b)) = (file, bytes) {
                    if unmatched {
                        let name = f.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                        app.say(format!("A clip arrived from OBS after its lift was given up. Kept as {name}, not matched to a lift."));
                    }
                    app.clips.saved += 1;
                    app.clips.bytes += b;
                    app.clips.written.push(f);
                }
                if let Some(e) = error {
                    say_once(app, format!("Lift clips: {}", crate::obs::sentence(&e)));
                }
            }
            Done::Text { path, error: None } => {
                app.say(format!("Saved {}.", path.display()));
                app.clips.written.push(path);
            }
            Done::Text { path, error: Some(e) } => app.say(format!("Could not save {}: {}", path.display(), crate::obs::sentence(&e))),
        }
    }
    let next = app.clips.pending.iter().map(|(t, _)| *t).min_by(f64::total_cmp);
    let waiting = (app.clips.busy() || !app.clips.awaiting.is_empty()).then_some(clock + WAKE_S);
    (changed, [next, waiting].into_iter().flatten().min_by(f64::total_cmp))
}
