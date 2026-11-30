//! The Lifters tab's "Registration list": the meet director's list of names and birth dates,
//! imported to raise (or rule out) match confidence (`sd_attempt::registration`,
//! `sd_attempt::confidence_age`).
//!
//! * "Import a spreadsheet" reads a CSV or `.xlsx` on a thread, then shows a PREVIEW (which column
//!   was taken for what, rows, rows matched, the first values as parsed, the date order) before
//!   anything is applied. The operator may change the name and birth-date columns and the date
//!   order. Confirm replaces any earlier list; a file that cannot be read changes nothing.
//! * Matching: `sd_attempt::name_key` equality with exactly one roster lifter attaches a row.
//!   Other rows (no lifter, or a name two roster lifters share) are "Not matched": assign or skip.
//! * PRIVACY: birth dates (some of minors) stay on this computer, in `<meet id>.registration.json`
//!   beside the lookup cache, written and read on a thread. Never in the settings file or its
//!   export, the activity log or the log file, any overlay or commentator message, timestamps or
//!   clip files, `Debug` output (`Registrant` hides it) or any request. The tab shows a birth YEAR
//!   and the age on the meet day; only the preview shows dates as parsed. The file is deleted 30
//!   days after the meet date (checked at start, on a thread, one log line naming no one) or by
//!   "Delete registration data".
//! * "Fetch meet histories" (`sd_attempt::meets`), enabled once birth dates are loaded, is the
//!   only new network use: one press, a stated number of lifters and most calls first, progress,
//!   Cancel; never by itself.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};

use sd_attempt::registration::{Birth, Columns, Order, Registrant, Row, columns, order_of, read_rows};
use sd_attempt::{Date, Match};
use serde_json::{Value, json};

use crate::lifters::{Control, Runner, lifters_of, roster};
use crate::state::App;

/// Registration data is deleted this many days after the meet date.
pub const KEEP_DAYS: i32 = 30;
/// Rows shown in the preview.
pub const PREVIEW_ROWS: usize = 5;

/// The list as kept.
#[derive(Clone, Default, PartialEq)]
pub struct Saved {
    pub file: String,
    /// "2026-12-18 19:40".
    pub imported: String,
    pub meet_date: Option<Date>,
    pub rows: Vec<Registrant>,
    /// Row number to lifter id, assigned by hand.
    pub assigned: BTreeMap<usize, String>,
    pub skipped: BTreeSet<usize>,
}

fn birth_json(b: Option<Birth>) -> Value {
    match b {
        Some(Birth::Day(d)) => json!(d),
        Some(Birth::Year(y)) => json!(y),
        None => Value::Null,
    }
}

fn birth_of(v: &Value) -> Option<Birth> {
    v.as_i64().and_then(|y| i32::try_from(y).ok()).map(Birth::Year).or_else(|| v.as_str().and_then(Date::parse).map(Birth::Day))
}

impl Saved {
    pub fn to_json(&self) -> Value {
        let rows: Vec<Value> = self
            .rows
            .iter()
            .map(|r| json!({"row": r.row, "name": r.name, "birth": birth_json(r.birth), "sex": r.sex, "state": r.state, "team": r.team, "class": r.class, "division": r.division, "member": r.member}))
            .collect();
        json!({"version": 1, "file": self.file, "imported": self.imported, "meet_date": self.meet_date, "rows": rows, "assigned": self.assigned, "skipped": self.skipped})
    }

    pub fn from_json(v: &Value) -> Option<Saved> {
        (v.get("version")?.as_u64()? == 1).then_some(())?;
        let s = |r: &Value, k: &str| r.get(k).and_then(Value::as_str).unwrap_or_default().to_owned();
        let rows = v.get("rows")?.as_array()?.iter().map(|r| Registrant {
            row: r.get("row").and_then(Value::as_u64).and_then(|n| usize::try_from(n).ok()).unwrap_or(0),
            name: s(r, "name"),
            birth: r.get("birth").and_then(birth_of),
            sex: s(r, "sex"),
            state: s(r, "state"),
            team: s(r, "team"),
            class: s(r, "class"),
            division: s(r, "division"),
            member: s(r, "member"),
        });
        Some(Saved {
            file: s(v, "file"),
            imported: s(v, "imported"),
            meet_date: v.get("meet_date").and_then(Value::as_str).and_then(Date::parse),
            rows: rows.collect(),
            assigned: v.get("assigned").and_then(|a| serde_json::from_value(a.clone()).ok()).unwrap_or_default(),
            skipped: v.get("skipped").and_then(|a| serde_json::from_value(a.clone()).ok()).unwrap_or_default(),
        })
    }
}

/// A file read and waiting for Confirm.
#[derive(Clone)]
pub struct Preview {
    pub file: String,
    pub table: Vec<Vec<String>>,
    pub cols: Columns,
    pub order: Order,
    /// The data settled the date order (else it is month first, and the preview says so).
    pub settled: bool,
    pub rows: Vec<Row>,
}

enum Done {
    Read(String, Result<Vec<Vec<String>>, String>),
    Loaded(PathBuf, Option<Saved>),
    Written(Result<(), String>),
    Swept(usize),
}

pub struct Registration {
    pub runner: Runner,
    pub saved: Option<Saved>,
    pub preview: Option<Preview>,
    pub message: Option<(bool, String)>,
    pub reading: bool,
    /// "Fetch meet histories" was pressed: the statement and Start show.
    pub confirming: bool,
    fetch: Option<sd_attempt::meets::Fetch>,
    pub progress: Option<(u32, u32)>,
    /// The fetch's server (tests point it at a fake).
    pub mcp_url: String,
    tx: Sender<Done>,
    rx: Receiver<Done>,
    in_flight: u32,
}

impl Registration {
    pub fn new() -> Registration {
        let (tx, rx) = mpsc::channel();
        Registration {
            runner: Runner::Thread,
            saved: None,
            preview: None,
            message: None,
            reading: false,
            confirming: false,
            fetch: None,
            progress: None,
            mcp_url: sd_attempt::DEFAULT_URL.to_owned(),
            tx,
            rx,
            in_flight: 0,
        }
    }

    pub fn fetching(&self) -> bool {
        self.fetch.is_some()
    }

    fn run(&mut self, job: impl FnOnce() -> Done + Send + 'static) {
        self.in_flight += 1;
        if self.runner == Runner::Inline {
            let _ = self.tx.send(job());
            return;
        }
        let tx = self.tx.clone();
        if std::thread::Builder::new().name("sd-registration".into()).spawn(move || drop(tx.send(job()))).is_err() {
            self.in_flight -= 1;
            self.message = Some((false, "Could not start: no background thread.".into()));
        }
    }
}

/// `<dir>/<meet id>.registration.json`.
pub fn path_in(dir: &Path, meet: &str) -> PathBuf {
    dir.join(format!("{meet}.registration.json"))
}

fn path(app: &App) -> Option<PathBuf> {
    Some(path_in(app.lifters.dir.as_ref()?, &crate::lc_link::meet_id_from(&app.lc.meet_id.text)?))
}

/// The meet date: LiftingCast's (as its format says), else today.
pub fn meet_date(app: &App) -> Date {
    let parsed = app.lc.info.as_ref().and_then(|i| {
        let parts: Vec<u32> = i.date.split(['/', '-', '.']).filter_map(|p| p.trim().parse().ok()).collect();
        let f = i.date_format.to_ascii_uppercase();
        match (parts.as_slice(), f.find('D'), f.find('M'), f.find('Y')) {
            ([a, b, c], Some(d), Some(m), Some(y)) => {
                let mut order = [(d, 'd'), (m, 'm'), (y, 'y')];
                order.sort_unstable();
                let get = |k: char| order.iter().position(|o| o.1 == k).map(|i| [*a, *b, *c][i]);
                Date::from_ymd(i32::try_from(get('y')?).ok()?, get('m')?, get('d')?)
            }
            _ => None,
        }
    });
    parsed.unwrap_or_else(|| app.lifters.today())
}

/// The roster lifter a row belongs to (see the module docs), by row number.
pub fn matches(app: &App) -> (BTreeMap<String, usize>, Vec<usize>) {
    let mut by_lifter = BTreeMap::new();
    let mut unmatched = Vec::new();
    let (Some(s), Some(r)) = (&app.lifters.registration.saved, roster(app)) else { return (by_lifter, unmatched) };
    let mut names: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for e in lifters_of(r) {
        names.entry(sd_attempt::name_key(&e.name)).or_default().push(e.lifter_id.clone());
    }
    for (i, row) in s.rows.iter().enumerate() {
        if s.skipped.contains(&row.row) {
            continue;
        }
        let to = s.assigned.get(&row.row).cloned().or_else(|| match names.get(&sd_attempt::name_key(&row.name)).map(Vec::as_slice) {
            Some([one]) => Some(one.clone()),
            _ => None,
        });
        match to {
            Some(id) => {
                by_lifter.insert(id, i);
            }
            None => unmatched.push(i),
        }
    }
    (by_lifter, unmatched)
}

/// The registration row of a roster lifter.
pub fn of<'a>(app: &'a App, id: &str) -> Option<&'a Registrant> {
    let (m, _) = matches(app);
    app.lifters.registration.saved.as_ref()?.rows.get(*m.get(id)?)
}

/// A meet's roster arrived: its saved list is read on a thread.
pub fn meet_changed(app: &mut App) {
    let reg = &mut app.lifters.registration;
    reg.saved = None;
    reg.preview = None;
    if let Some(p) = path(app) {
        app.lifters.registration.run(move || {
            let saved = std::fs::read(&p).ok().and_then(|b| serde_json::from_slice::<Value>(&b).ok()).and_then(|v| Saved::from_json(&v));
            Done::Loaded(p, saved)
        });
    }
}

fn save(app: &mut App) {
    let Some(p) = path(app) else { return };
    let text = app.lifters.registration.saved.as_ref().map(|s| s.to_json().to_string());
    app.lifters.registration.run(move || {
        let r = match text {
            Some(t) => {
                let tmp = sd_attempt::cache::tmp_path(&p);
                std::fs::write(&tmp, t).and_then(|()| std::fs::rename(&tmp, &p))
            }
            None => match std::fs::remove_file(&p) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
                _ => Ok(()),
            },
        };
        Done::Written(r.map_err(|e| e.to_string()))
    });
}

/// At start: registration files more than [`KEEP_DAYS`] past their meet date are deleted.
pub fn retention(app: &mut App) {
    let Some(dir) = app.lifters.dir.clone() else { return };
    let today = app.lifters.today();
    app.lifters.registration.run(move || Done::Swept(sweep(&dir, today)));
}

/// Deletes the expired files in `dir`; how many.
pub fn sweep(dir: &Path, today: Date) -> usize {
    let Ok(entries) = std::fs::read_dir(dir) else { return 0 };
    let mut gone = 0;
    for e in entries.flatten() {
        let p = e.path();
        if !p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.ends_with(".registration.json")) {
            continue;
        }
        let day = std::fs::read(&p).ok().and_then(|b| serde_json::from_slice::<Value>(&b).ok()).and_then(|v| Saved::from_json(&v)).and_then(|s| s.meet_date);
        if day.is_some_and(|d| today.days_since(d) > KEEP_DAYS) && std::fs::remove_file(&p).is_ok() {
            gone += 1;
        }
    }
    gone
}

/// Reads `path` on a thread; [`poll`] shows the preview.
pub fn import_from(app: &mut App, path: PathBuf) {
    let reg = &mut app.lifters.registration;
    if reg.reading {
        return;
    }
    reg.reading = true;
    let file = path.file_name().map_or_else(|| path.display().to_string(), |n| n.to_string_lossy().into_owned());
    let name = file.clone();
    reg.run(move || Done::Read(file, std::fs::read(&path).map_err(|e| format!("The file could not be read: {e}.")).and_then(|b| sd_attempt::table::read(&b, &name))));
}

/// "Import a spreadsheet": a file dialog, then [`import_from`].
pub fn import_pressed(_: &mut App, tx: &mut rune::Tx) {
    let options = rune::FileDialogOptions { title: "Choose the registration list (CSV or Excel)".into(), ..Default::default() }.filter("Spreadsheets", &["csv", "xlsx", "txt", "tsv"]);
    tx.open_file(options, |a: &mut App, result, _: &mut rune::Tx| match result {
        Ok(Some(p)) => import_from(a, p),
        Ok(None) => {}
        Err(e) => a.say(format!("The file dialog did not open: {e}.")),
    });
}

/// The preview of a read table with these columns and order.
pub fn preview(app: &App, file: String, table: Vec<Vec<String>>, cols: Columns, order: Option<Order>) -> Result<Preview, String> {
    if cols.name.is_none() && cols.first.is_none() && cols.last.is_none() {
        return Err("No column for the name was found. Name a column \"Name\", or \"First name\" and \"Last name\".".into());
    }
    let col = cols.birth.or(cols.year);
    let values: Vec<&str> = table.iter().skip(1).filter_map(|r| col.and_then(|c| r.get(c))).map(String::as_str).collect();
    let (found, settled) = order_of(values);
    let order = order.unwrap_or(found);
    let rows = read_rows(&table, &cols, order, settled && order == found, meet_date(app));
    Ok(Preview { file, table, cols, order, settled, rows })
}

/// The preview with a column or the order changed by the operator.
pub fn change_preview(app: &mut App, f: impl FnOnce(&mut Columns, &mut Order)) {
    let Some(p) = app.lifters.registration.preview.take() else { return };
    let (mut cols, mut order) = (p.cols.clone(), p.order);
    f(&mut cols, &mut order);
    match preview(app, p.file.clone(), p.table.clone(), cols, Some(order)) {
        Ok(n) => app.lifters.registration.preview = Some(n),
        Err(e) => {
            app.lifters.registration.message = Some((false, e));
            app.lifters.registration.preview = Some(p);
        }
    }
}

/// How many preview rows match a roster lifter.
pub fn preview_matched(app: &App, p: &Preview) -> usize {
    let Some(r) = roster(app) else { return 0 };
    let mut names: BTreeMap<String, usize> = BTreeMap::new();
    for e in lifters_of(r) {
        *names.entry(sd_attempt::name_key(&e.name)).or_default() += 1;
    }
    p.rows.iter().filter(|r| matches!(r, Row::Ok(g) if names.get(&sd_attempt::name_key(&g.name)) == Some(&1))).count()
}

/// Confirm: the preview's rows replace any earlier list and are saved.
pub fn confirm(app: &mut App, clock: f64) {
    let Some(p) = app.lifters.registration.preview.take() else { return };
    let rows: Vec<Registrant> = p.rows.into_iter().filter_map(|r| if let Row::Ok(g) = r { Some(g) } else { None }).collect();
    let (d, t) = crate::clips::wall_now();
    let n = rows.len();
    app.lifters.registration.saved = Some(Saved { file: p.file, imported: format!("{d} {}", t.get(..5).unwrap_or(&t)), meet_date: Some(meet_date(app)), rows, ..Saved::default() });
    save(app);
    let (m, _) = matches(app);
    let line = format!("Registration list imported: {n} rows, {} matched to the roster.", m.len());
    app.say(line.clone());
    app.lifters.registration.message = Some((true, line));
    crate::history::resend(app, clock);
}

pub fn cancel_preview(app: &mut App) {
    app.lifters.registration.preview = None;
}

/// "Assign" a not-matched row to a lifter, or "Skip" it.
pub fn assign(app: &mut App, row: usize, lifter: Option<&str>, clock: f64) {
    let Some(s) = &mut app.lifters.registration.saved else { return };
    match lifter {
        Some(id) => {
            s.assigned.insert(row, id.to_owned());
        }
        None => {
            s.skipped.insert(row);
        }
    }
    save(app);
    crate::history::resend(app, clock);
}

/// "Delete registration data": the list leaves memory and the file is deleted.
pub fn delete(app: &mut App, clock: f64) {
    let reg = &mut app.lifters.registration;
    reg.saved = None;
    reg.preview = None;
    reg.confirming = false;
    save(app);
    app.say("Registration data deleted from this computer.");
    app.lifters.registration.message = Some((true, "Registration data deleted from this computer.".into()));
    crate::history::resend(app, clock);
}

/// Profiles whose meet history "Fetch meet histories" would read: lifters with a birth date and
/// a suggested or chosen profile, and no saved history.
pub fn to_fetch(app: &App) -> Vec<String> {
    let Some(r) = roster(app) else { return Vec::new() };
    let mut out = Vec::new();
    for e in lifters_of(r) {
        let l = &app.lifters;
        if of(app, &e.lifter_id).and_then(|g| g.birth).is_none() || l.control(&e.lifter_id) == Control::NotThisPerson {
            continue;
        }
        let slug = match (l.control(&e.lifter_id), l.matched(&e.lifter_id)) {
            (Control::Always(s), _) => Some(s),
            (_, Some(Match::Confident(c))) => Some(c.slug.clone()),
            _ => l.picked.get(&e.lifter_id).cloned(),
        };
        if let Some(s) = slug.filter(|s| sd_attempt::meets::saved(&l.cache, s).is_none() && !out.contains(s)) {
            out.push(s);
        }
    }
    out
}

/// The statement before the fetch starts.
pub fn statement(app: &App) -> String {
    let n = to_fetch(app).len();
    let (calls, worst) = sd_attempt::meets::max_calls(n, &sd_attempt::Config::default());
    let who = if n == 1 { "1 lifter".to_string() } else { format!("{n} lifters") };
    format!("Fetch the meet histories of {who} from Attempt? At most {calls} calls ({worst} if calls time out and are retried). Nothing else is sent.")
}

/// The statement's Start: the one place the fetch starts.
pub fn start_fetch(app: &mut App) {
    if crate::autotest::running(app) {
        app.lifters.registration.confirming = false;
        app.say(crate::autotest::NO_LOOKUP);
        return;
    }
    let reg = &mut app.lifters.registration;
    reg.confirming = false;
    if reg.fetch.is_some() {
        return;
    }
    let slugs = to_fetch(app);
    if slugs.is_empty() {
        return;
    }
    let total = u32::try_from(slugs.len()).unwrap_or(u32::MAX);
    let config = sd_attempt::Config { base_url: app.lifters.registration.mcp_url.clone(), ..sd_attempt::Config::default() };
    app.lifters.registration.progress = Some((0, total));
    app.lifters.registration.fetch = Some(sd_attempt::meets::fetch(config, slugs));
    app.say(format!("Fetching {total} meet histories from Attempt."));
}

pub fn cancel_fetch(app: &mut App) {
    match &app.lifters.registration.fetch {
        Some(f) => f.cancel(),
        None => app.lifters.registration.confirming = false,
    }
}

/// From `dispatch::poll`. Returns whether anything shown changed, and when to poll again.
pub fn poll(app: &mut App, clock: f64) -> (bool, Option<f64>) {
    let mut changed = false;
    while let Ok(done) = app.lifters.registration.rx.try_recv() {
        changed = true;
        let reg = &mut app.lifters.registration;
        reg.in_flight = reg.in_flight.saturating_sub(1);
        match done {
            Done::Read(file, Ok(table)) => {
                app.lifters.registration.reading = false;
                let cols = table.first().map(|h| columns(h)).unwrap_or_default();
                match preview(app, file, table, cols, None) {
                    Ok(p) => app.lifters.registration.preview = Some(p),
                    Err(e) => app.lifters.registration.message = Some((false, format!("Nothing was imported. {e}"))),
                }
            }
            Done::Read(_, Err(e)) => {
                reg.reading = false;
                reg.message = Some((false, format!("Nothing was imported. {e}")));
            }
            Done::Loaded(p, saved) => {
                if path(app).as_ref() == Some(&p) {
                    app.lifters.registration.saved = saved;
                    crate::history::resend(app, clock);
                }
            }
            Done::Written(Err(e)) => app.say(format!("The registration list could not be saved: {e}.")),
            Done::Written(Ok(())) => {}
            Done::Swept(0) => {}
            Done::Swept(n) => app.say(format!("Deleted the registration data of {n} {}: more than {KEEP_DAYS} days after the meet.", if n == 1 { "meet" } else { "meets" })),
        }
    }
    let mut updates = Vec::new();
    if let Some(f) = &app.lifters.registration.fetch {
        while let Some(u) = f.try_recv() {
            updates.push(u);
        }
    }
    changed |= !updates.is_empty();
    for u in updates {
        match u {
            sd_attempt::meets::Update::Progress { done, total } => app.lifters.registration.progress = Some((done, total)),
            sd_attempt::meets::Update::Lifter { slug, rows: Ok(rows) } => crate::lifters::save_meets(app, &slug, rows),
            sd_attempt::meets::Update::Lifter { rows: Err(_), .. } => {}
            sd_attempt::meets::Update::Finished { cancelled, failed, calls } => {
                let reg = &mut app.lifters.registration;
                reg.fetch = None;
                reg.progress = None;
                let mut line = format!("Meet histories fetched ({calls} calls)");
                if failed > 0 {
                    line.push_str(&format!(", {failed} failed"));
                }
                line.push('.');
                if cancelled {
                    line = format!("Meet histories cancelled. {line}");
                }
                app.say(line.clone());
                app.lifters.registration.message = Some((true, line));
                crate::history::resend(app, clock);
            }
        }
    }
    let r = &app.lifters.registration;
    let wake = (r.in_flight > 0 || r.fetch.is_some()).then_some(clock + 0.1);
    (changed, wake)
}
