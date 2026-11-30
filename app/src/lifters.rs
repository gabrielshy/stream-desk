//! The Lifters tab's data: the saved Attempt lookup for the connected meet, the operator's
//! control per lifter ([`Control`], stored in the same cache file), and the lookup
//! job, which runs ONLY when the operator presses "Look up lifters" and confirms.
//!
//! * The cache file is `%APPDATA%\Stream Desk\attempt\<meet id>.json` ([`default_dir`]), set
//!   only in the real window (`main.rs`); headless runs and tests keep everything in memory
//!   unless a test gives a folder. It is read as it is when a roster for a meet arrives
//!   ([`sync_meet`]) and changed only by the operator's actions, each one a load, change and
//!   atomic save of the whole file (`sd_attempt::update`), so nothing in it is ever lost.
//! * File work runs on one worker thread, in order ([`Runner::Thread`]); tests run it in place
//!   ([`Runner::Inline`]). The lookup runs on `sd_attempt`'s own thread ([`Starter::Real`]) or,
//!   for tests and headless runs, as a scripted fake ([`Starter::Fake`]) that counts how often
//!   it was started and whom it was asked about.
//! * Only lifters with no saved result are looked up ([`to_look_up`]).
//! * What reaches the overlay is decided in `history.rs`, never here.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, Sender};

use rune::TextEdit;
use sd_attempt::{Cache, CachedLifter, CachedPerson, Candidate, Confidence, Config, Date, Equipment, LB_PER_KG, LifterRecord, Match, Person, Sex, Units, Update};
use sd_model::{Entrant, Roster};

use crate::state::App;

/// "Show history for".
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OnStream {
    /// High-confidence matches (the default), and lifters the operator shows by hand.
    High,
    /// High and medium.
    Medium,
    /// No history anywhere.
    Off,
}

impl OnStream {
    pub const ALL: [OnStream; 3] = [OnStream::High, OnStream::Medium, OnStream::Off];

    /// As saved in the settings file.
    pub fn id(self) -> &'static str {
        match self {
            OnStream::High => "high",
            OnStream::Medium => "medium",
            OnStream::Off => "off",
        }
    }

    /// Anything unknown reads as the default. The earlier model's ids map over: "verified" is
    /// "high", "reviewed" is "medium".
    pub fn from_id(id: &str) -> OnStream {
        match id {
            "medium" | "reviewed" => OnStream::Medium,
            "off" => OnStream::Off,
            _ => OnStream::High,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            OnStream::High => "High confidence",
            OnStream::Medium => "High and medium",
            OnStream::Off => "Off",
        }
    }
}

/// The operator's choice for one lifter, kept in the lookup cache's own format 1 fields so an
/// older file loads unchanged: `Always` is a confirmed decision (a saved `verified` or
/// `reviewed` mark reads as Always show), `Never` the `hidden` mark, `NotThisPerson` a rejected
/// decision. Not this person wins over Never show, which wins over Always show.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Control {
    #[default]
    Automatic,
    /// Show this profile whatever the confidence (the operator checked it by hand).
    Always(String),
    Never,
    NotThisPerson,
}

impl Control {
    pub fn of(c: &Cache, id: &str) -> Control {
        match c.decision(id) {
            sd_attempt::Decision::Rejected => Control::NotThisPerson,
            _ if c.hidden(id) => Control::Never,
            sd_attempt::Decision::Confirmed(slug) => Control::Always(slug),
            sd_attempt::Decision::Undecided => Control::Automatic,
        }
    }

    fn apply(&self, c: &mut Cache, id: &str) {
        let (decision, hidden) = match self {
            Control::Automatic => (sd_attempt::Decision::Undecided, false),
            Control::Always(slug) => (sd_attempt::Decision::Confirmed(slug.clone()), false),
            Control::Never => (sd_attempt::Decision::Undecided, true),
            Control::NotThisPerson => (sd_attempt::Decision::Rejected, false),
        };
        c.decide(id, decision);
        c.set_hidden(id, hidden);
    }
}

/// The best-lifter formula.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FormulaChoice {
    Dots,
    IpfGl,
}

impl FormulaChoice {
    pub fn id(self) -> &'static str {
        match self {
            FormulaChoice::Dots => "dots",
            FormulaChoice::IpfGl => "ipf-gl",
        }
    }

    pub fn from_id(id: &str) -> FormulaChoice {
        if id == "ipf-gl" { FormulaChoice::IpfGl } else { FormulaChoice::Dots }
    }
}

/// The list's filter, by confidence.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Filter {
    All,
    Confirmed,
    High,
    Medium,
    Low,
    NotFound,
}

impl Filter {
    pub const ALL: [Filter; 6] = [Filter::All, Filter::Confirmed, Filter::High, Filter::Medium, Filter::Low, Filter::NotFound];

    pub fn label(self) -> &'static str {
        match self {
            Filter::All => "All",
            Filter::Confirmed => "Confirmed",
            Filter::High => "High",
            Filter::Medium => "Medium",
            Filter::Low => "Low",
            Filter::NotFound => "Not found",
        }
    }

    pub fn takes(self, c: Confidence) -> bool {
        match self {
            Filter::All => true,
            Filter::Confirmed => c == Confidence::Confirmed,
            Filter::High => c == Confidence::High,
            Filter::Medium => c == Confidence::Medium,
            Filter::Low => c == Confidence::Low,
            Filter::NotFound => c == Confidence::None,
        }
    }
}

/// Where file work runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Runner {
    Thread,
    #[cfg_attr(not(test), allow(dead_code))]
    Inline,
}

/// How a lookup is started.
pub enum Starter {
    /// `sd_attempt::lookup`: the only path that calls Attempt.
    Real,
    /// Tests and headless runs: the answer per person id (no answer: not found). `created`
    /// counts the jobs started, `asked` the people they were given.
    Fake { created: u32, asked: Vec<String>, answers: BTreeMap<String, (Match, Vec<LifterRecord>)> },
}

impl Starter {
    pub fn fake(answers: BTreeMap<String, (Match, Vec<LifterRecord>)>) -> Starter {
        Starter::Fake { created: 0, asked: Vec::new(), answers }
    }

    /// Jobs a fake starter has started (always 0 for the real one).
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn created(&self) -> u32 {
        match self {
            Starter::Real => 0,
            Starter::Fake { created, .. } => *created,
        }
    }
}

enum Running {
    Real(sd_attempt::Job),
    /// One update per poll.
    Fake(VecDeque<Update>),
}

/// One operator change to the file: a lifter's control.
#[derive(Clone, Debug, PartialEq)]
pub struct Change(pub String, pub Control);

impl Change {
    fn apply(&self, c: &mut Cache) {
        self.1.apply(c, &self.0);
    }

    fn person(&self) -> &str {
        &self.0
    }
}

enum Work {
    Load(PathBuf),
    Change(PathBuf, Change),
    /// A fetched meet history kept in the file (`sd_attempt::meets`).
    Meets(PathBuf, String, Date, Vec<serde_json::Value>),
}

enum Done {
    Loaded(PathBuf, sd_attempt::Loaded),
    Changed(Result<(), String>),
}

fn work(job: Work) -> Done {
    match job {
        Work::Load(path) => {
            let loaded = sd_attempt::load(&path);
            Done::Loaded(path, loaded)
        }
        Work::Change(path, change) => Done::Changed(sd_attempt::update(&path, |c| change.apply(c)).map_err(|e| e.to_string())),
        Work::Meets(path, slug, day, rows) => Done::Changed(sd_attempt::update(&path, |c| sd_attempt::meets::save(c, &slug, day, rows)).map_err(|e| e.to_string())),
    }
}

/// A fetched meet history: kept in memory now and saved in the file (additively).
pub fn save_meets(app: &mut App, slug: &str, rows: Vec<serde_json::Value>) {
    let today = app.lifters.today();
    sd_attempt::meets::save(&mut app.lifters.cache, slug, today, rows.clone());
    let l = &mut app.lifters;
    if let (Some(path), true) = (l.path(), l.writable) {
        l.submit(Work::Meets(path, slug.to_owned(), today, rows));
    }
}

pub struct Lifters {
    /// The cache folder; `None` keeps everything in memory (headless runs, most tests).
    pub dir: Option<PathBuf>,
    pub runner: Runner,
    pub starter: Starter,
    /// The meet whose file is in use.
    file_for: Option<String>,
    pub cache: Cache,
    /// The file may be saved over (see `sd_attempt::Loaded::writable`).
    writable: bool,
    /// Something to say about the file (ignored, could not be saved).
    pub note: Option<String>,
    pub on_stream: OnStream,
    pub formula: FormulaChoice,
    /// "Meet state", for the STATE check. Saved.
    pub meet_state: TextEdit,
    pub filter: Filter,
    pub selected: Option<String>,
    /// The candidate chosen for a "Check" lifter, by lifter id.
    pub picked: BTreeMap<String, String>,
    undo: BTreeMap<String, Vec<Control>>,
    /// "Look up lifters" was pressed: the confirmation shows.
    pub confirming: bool,
    job: Option<Running>,
    pub progress: Option<(u32, u32)>,
    /// The last lookup's outcome in a sentence.
    pub finished: Option<String>,
    /// People changed while a lookup ran: written again when it ends, after its own save.
    during_job: BTreeSet<String>,
    /// "Today" for recency; `None` is the system date. Headless scenes and tests pin it.
    pub today: Option<Date>,
    /// Automation, "Lifter card when a lifter is called": on, and for how many seconds.
    pub card: bool,
    pub card_s: u32,
    /// The registration list (`registration.rs`).
    pub registration: crate::registration::Registration,
    /// `prsToday` rows in the order they were first sent (for "newest first").
    pub prs_seen: Vec<(String, sd_model::Lift, u8, &'static str)>,
    /// Lifters whose history was sent this run (for the timestamps credit).
    pub used: BTreeSet<String>,
    tx: Sender<Done>,
    rx: Receiver<Done>,
    worker: Option<Sender<Work>>,
    /// File jobs sent and not answered yet.
    in_flight: u32,
    /// Changes made while the file was being read, applied again on top of it.
    pending: Option<Vec<Change>>,
    write_failed: bool,
}

impl Lifters {
    pub fn new() -> Lifters {
        let (tx, rx) = mpsc::channel();
        Lifters {
            dir: None,
            runner: Runner::Thread,
            starter: Starter::Real,
            file_for: None,
            cache: Cache::default(),
            writable: true,
            note: None,
            on_stream: OnStream::High,
            formula: FormulaChoice::Dots,
            meet_state: TextEdit::new("TX"),
            filter: Filter::All,
            selected: None,
            picked: BTreeMap::new(),
            undo: BTreeMap::new(),
            confirming: false,
            job: None,
            progress: None,
            finished: None,
            during_job: BTreeSet::new(),
            today: None,
            card: true,
            card_s: 8,
            prs_seen: Vec::new(),
            registration: crate::registration::Registration::new(),
            used: BTreeSet::new(),
            tx,
            rx,
            worker: None,
            in_flight: 0,
            pending: None,
            write_failed: false,
        }
    }

    pub fn today(&self) -> Date {
        self.today.unwrap_or_else(Date::today)
    }

    pub fn running(&self) -> bool {
        self.job.is_some()
    }

    fn path(&self) -> Option<PathBuf> {
        Some(self.dir.as_ref()?.join(format!("{}.json", self.file_for.as_deref()?)))
    }

    /// Runs one piece of file work (see the module docs).
    fn submit(&mut self, job: Work) {
        self.in_flight += 1;
        if self.runner == Runner::Inline {
            let _ = self.tx.send(work(job));
            return;
        }
        if self.worker.is_none() {
            let (wtx, wrx) = mpsc::channel::<Work>();
            let done = self.tx.clone();
            let spawned = std::thread::Builder::new().name("sd-lifters".into()).spawn(move || {
                while let Ok(job) = wrx.recv() {
                    if done.send(work(job)).is_err() {
                        break;
                    }
                }
            });
            if spawned.is_err() {
                self.in_flight -= 1;
                self.note = Some("Lifter decisions cannot be saved: no background thread. They are kept for this run only.".into());
                return;
            }
            self.worker = Some(wtx);
        }
        if let Some(w) = &self.worker {
            let _ = w.send(job);
        }
    }

    /// The date of the saved lookup: the newest search in the file.
    pub fn lookup_date(&self) -> Option<Date> {
        self.cache.people.values().filter(|p| p.searched.0 > 0).map(|p| p.searched).max()
    }

    pub fn control(&self, id: &str) -> Control {
        Control::of(&self.cache, id)
    }

    /// The saved match, `None` when the lifter was not looked up.
    pub fn matched(&self, id: &str) -> Option<&Match> {
        self.cache.people.get(id).filter(|p| p.searched.0 > 0).map(|p| &p.matched)
    }

    /// The match's candidates, best first.
    pub fn candidates(&self, id: &str) -> Vec<&Candidate> {
        match self.cache.people.get(id).map(|p| &p.matched) {
            Some(Match::Confident(c)) => vec![c],
            Some(Match::Check { candidates, .. }) => candidates.iter().collect(),
            _ => Vec::new(),
        }
    }

    /// The profile the evidence panel shows: the confirmed one, else the candidate chosen for a
    /// check, else the suggestion, else the first candidate.
    pub fn shown_slug(&self, id: &str) -> Option<String> {
        if let Control::Always(s) = self.control(id) {
            return Some(s);
        }
        let cands = self.candidates(id);
        if let Some(p) = self.picked.get(id)
            && cands.iter().any(|c| &c.slug == p)
        {
            return Some(p.clone());
        }
        cands.first().map(|c| c.slug.clone())
    }

    /// Whether an Undo is possible for this lifter.
    pub fn can_undo(&self, id: &str) -> bool {
        self.undo.get(id).is_some_and(|u| !u.is_empty()) || self.control(id) != Control::Automatic
    }
}

/// `%APPDATA%\Stream Desk\attempt`, if `APPDATA` is set.
pub fn default_dir() -> Option<PathBuf> {
    std::env::var_os("APPDATA").map(|a| PathBuf::from(a).join("Stream Desk").join("attempt"))
}

/// The meet id of the session, when known.
fn meet_id(app: &App) -> Option<String> {
    crate::lc_link::meet_id_from(&app.lc.meet_id.text)
}

/// The real roster the tab shows (during a rehearsal, the one LiftingCast keeps sending).
pub fn roster(app: &App) -> Option<&Roster> {
    match app.demo.as_ref().and_then(|d| d.rehearsal.as_ref()) {
        Some(r) => Some(&r.real_roster),
        None => app.feed.roster.as_ref(),
    }
}

/// One entrant per lifter (their first division), by flight, lot and name.
pub fn lifters_of(roster: &Roster) -> Vec<&Entrant> {
    let mut out: Vec<&Entrant> = Vec::new();
    for e in &roster.entrants {
        if !out.iter().any(|o| o.lifter_id == e.lifter_id) {
            out.push(e);
        }
    }
    out.sort_by(|a, b| a.session.cmp(&b.session).then(a.flight.cmp(&b.flight)).then(a.lot.cmp(&b.lot)).then(a.name.cmp(&b.name)));
    out
}

/// The tab's list as filtered, in order.
pub fn listed(app: &App) -> Vec<&Entrant> {
    let Some(r) = roster(app) else { return Vec::new() };
    lifters_of(r).into_iter().filter(|e| app.lifters.filter.takes(crate::confidence::assess(app, r, &e.lifter_id).confidence)).collect()
}

/// A roster for `meet id` arrived: the meet's saved lookup is read (once per meet). Never looks
/// anything up.
pub fn sync_meet(app: &mut App) {
    let id = meet_id(app);
    let l = &mut app.lifters;
    if id.is_none() || l.file_for == id {
        return;
    }
    l.file_for = id;
    l.cache = Cache::default();
    l.writable = true;
    l.picked.clear();
    l.undo.clear();
    l.prs_seen.clear();
    l.pending = None;
    if let Some(path) = l.path() {
        l.pending = Some(Vec::new());
        l.submit(Work::Load(path));
    }
    crate::registration::meet_changed(app);
}

/// The equipment of a division entry.
pub fn equipment(e: &Entrant) -> Option<Equipment> {
    match e.raw_or_equipped.trim().to_ascii_uppercase().as_str() {
        "RAW" => Some(Equipment::Raw),
        "EQUIPPED" => Some(Equipment::Equipped),
        _ => None,
    }
}

/// The meet's units for history (the session's when known, else the roster's).
pub fn units(app: &App, roster: &Roster) -> Units {
    match &app.lc.info {
        Some(_) => Units::from_roster(app.lc.unit()),
        None => Units::from_roster(&roster.units),
    }
}

/// One lifter as the lookup wants them (weights in kilograms).
pub fn person(e: &Entrant, roster: &Roster) -> Person {
    let lb = Units::from_roster(&roster.units) == Units::Lb;
    let kg = |w: f32| if lb { (f64::from(w) / LB_PER_KG) as f32 } else { w };
    let openers: Option<f32> = e.lifts.lifts().map(|l| e.attempts.of(l)[0].weight).sum();
    Person {
        id: e.lifter_id.clone(),
        name: e.name.clone(),
        sex: Sex::parse(&e.sex),
        team: e.team.clone(),
        federation: Some(roster.federation.trim().to_owned()).filter(|f| !f.is_empty()),
        division: e.division.clone(),
        raw_or_equipped: equipment(e),
        weight_class: e.weight_class.clone(),
        body_weight: e.body_weight.map(kg),
        opening_total_hint: openers.filter(|t| *t > 0.0).map(kg),
    }
}

/// Lifters with no saved result: the only ones a lookup covers.
pub fn to_look_up(app: &App) -> Vec<Person> {
    let Some(r) = roster(app) else { return Vec::new() };
    let c = &app.lifters.cache;
    lifters_of(r)
        .into_iter()
        .filter(|e| c.people.get(&e.lifter_id).is_none_or(|p| p.searched.0 == 0 && matches!(p.matched, Match::None { searched: false })))
        .map(|e| person(e, r))
        .collect()
}

/// Calls one lookup may make at most: (without retries, with every call retried).
pub fn max_calls(people: usize) -> (usize, usize) {
    let c = Config::default();
    let per = usize::try_from(c.search_pages).unwrap_or(4) + c.max_candidates;
    let tries = 1 + usize::try_from(c.retries).unwrap_or(2);
    (people * per, people * per * tries)
}

/// "Look up lifters": shows the confirmation (nothing is called yet).
pub fn ask(app: &mut App) {
    if crate::autotest::running(app) {
        app.say(crate::autotest::NO_LOOKUP);
        return;
    }
    if !app.lifters.running() && !to_look_up(app).is_empty() {
        app.lifters.confirming = true;
    }
}

/// The confirmation's "Start lookup": the one place a lookup starts.
pub fn start(app: &mut App) {
    app.lifters.confirming = false;
    if crate::autotest::running(app) {
        app.say(crate::autotest::NO_LOOKUP);
        return;
    }
    if app.lifters.running() {
        return;
    }
    let people = to_look_up(app);
    if people.is_empty() {
        return;
    }
    let n = people.len();
    let path = app.lifters.path();
    let today = app.lifters.today;
    let l = &mut app.lifters;
    l.finished = None;
    l.progress = Some((0, u32::try_from(n).unwrap_or(u32::MAX)));
    l.job = Some(match &mut l.starter {
        Starter::Real => {
            let config = Config { cache_path: path.filter(|_| l.writable), today, ..Config::default() };
            Running::Real(sd_attempt::lookup(config, people))
        }
        Starter::Fake { created, asked, answers } => {
            *created += 1;
            Running::Fake(fake_updates(&people, answers, asked))
        }
    });
    app.say(format!("Looking up {n} lifters on Attempt."));
}

/// The fake job's updates, as the real job sends them.
fn fake_updates(people: &[Person], answers: &BTreeMap<String, (Match, Vec<LifterRecord>)>, asked: &mut Vec<String>) -> VecDeque<Update> {
    let total = u32::try_from(people.len()).unwrap_or(u32::MAX);
    let mut out = VecDeque::new();
    let mut summary = sd_attempt::Summary { total, ..sd_attempt::Summary::default() };
    out.push_back(Update::Progress { done: 0, total });
    for (p, done) in people.iter().zip(1u32..) {
        asked.push(p.id.clone());
        let (m, records) = answers.get(&p.id).cloned().unwrap_or((Match::None { searched: true }, Vec::new()));
        match &m {
            Match::Confident(_) => summary.confident += 1,
            Match::Check { .. } => summary.check += 1,
            Match::None { .. } => summary.none += 1,
        }
        if summary.attribution.is_none() {
            summary.attribution = records.iter().find_map(|r| r.attribution.clone());
        }
        let r = sd_attempt::PersonResult { person_id: p.id.clone(), outcome: Ok(m), decision: sd_attempt::Decision::Undecided, records, from_cache: false };
        out.push_back(Update::Person(Box::new(r)));
        out.push_back(Update::Progress { done, total });
    }
    out.push_back(Update::Finished(summary));
    out
}

/// "Cancel" on a running lookup: finished people are kept.
pub fn cancel(app: &mut App) {
    match &mut app.lifters.job {
        Some(Running::Real(j)) => j.cancel(),
        Some(Running::Fake(q)) => {
            q.retain(|u| !matches!(u, Update::Person(_) | Update::Progress { .. }));
            for u in q.iter_mut() {
                if let Update::Finished(s) = u {
                    s.cancelled = true;
                }
            }
        }
        None => app.lifters.confirming = false,
    }
}

/// One update from the lookup.
fn on_update(app: &mut App, u: Update) {
    let today = app.lifters.today();
    match u {
        Update::Progress { done, total } => app.lifters.progress = Some((done, total)),
        Update::Person(r) => {
            let name = roster(app).and_then(|ro| ro.first_entry(&r.person_id)).map(|e| e.name.clone()).unwrap_or_default();
            let c = &mut app.lifters.cache;
            for rec in &r.records {
                c.lifters.insert(rec.slug.clone(), CachedLifter { fetched: today, record: rec.clone() });
            }
            if let Ok(m) = r.outcome {
                let p = c.people.entry(r.person_id.clone()).or_insert_with(CachedPerson::unsearched);
                p.name_key = sd_attempt::name_key(&name);
                p.searched = today;
                p.matched = m;
            }
        }
        Update::Finished(s) => {
            app.lifters.job = None;
            app.lifters.progress = None;
            let mut text = format!("Lookup done: {} suggested, {} to check, {} not found", s.confident, s.check, s.none);
            if s.failed > 0 {
                text.push_str(&format!(", {} failed", s.failed));
            }
            text.push('.');
            if s.cancelled {
                text = format!("Lookup cancelled. {text}");
            }
            if let Some(why) = s.stopped.as_ref().or(s.cache_message.as_ref()) {
                text.push(' ');
                text.push_str(why);
            }
            app.say(text.clone());
            app.lifters.finished = Some(text);
            // The job's own save may have raced a decision made meanwhile: write those again.
            for id in std::mem::take(&mut app.lifters.during_job) {
                rewrite(app, &id);
            }
        }
    }
}

/// Writes the in-memory operator state of one person to the file again.
fn rewrite(app: &mut App, id: &str) {
    let ch = Change(id.to_owned(), app.lifters.control(id));
    persist_change(app, ch);
}

fn persist_change(app: &mut App, ch: Change) {
    let l = &mut app.lifters;
    if l.running() {
        l.during_job.insert(ch.person().to_owned());
    }
    if let Some(p) = &mut l.pending {
        p.push(ch.clone());
    }
    if let (Some(path), true) = (l.path(), l.writable) {
        l.submit(Work::Change(path, ch));
    }
}

/// An operator change: applied now (the next message already follows it) and saved.
pub fn change(app: &mut App, ch: Change) {
    let before = app.lifters.control(&ch.0);
    app.lifters.undo.entry(ch.0.clone()).or_default().push(before);
    ch.apply(&mut app.lifters.cache);
    persist_change(app, ch);
}

/// "Undo": the lifter's previous control this run, else Automatic.
pub fn undo(app: &mut App, id: &str) {
    let prev = app.lifters.undo.get_mut(id).and_then(Vec::pop).unwrap_or_default();
    let ch = Change(id.to_owned(), prev);
    ch.apply(&mut app.lifters.cache);
    persist_change(app, ch);
}

/// From `dispatch::poll`: file results and the lookup's updates. Returns whether anything shown
/// changed, and when to poll again.
pub fn poll(app: &mut App, clock: f64) -> (bool, Option<f64>) {
    let mut changed = false;
    while let Ok(done) = app.lifters.rx.try_recv() {
        changed = true;
        app.lifters.in_flight = app.lifters.in_flight.saturating_sub(1);
        match done {
            Done::Loaded(path, loaded) => {
                if app.lifters.path().as_ref() == Some(&path) {
                    let l = &mut app.lifters;
                    l.cache = loaded.cache;
                    // Changes made while it was read (they reach the file after it).
                    for ch in l.pending.take().unwrap_or_default() {
                        ch.apply(&mut l.cache);
                    }
                    l.writable = loaded.writable;
                    l.note = loaded.message;
                }
            }
            Done::Changed(Err(e)) => {
                if !app.lifters.write_failed {
                    app.lifters.write_failed = true;
                    app.say(format!("A lifter decision could not be saved: {e}. It holds for this run."));
                }
            }
            Done::Changed(Ok(())) => app.lifters.write_failed = false,
        }
    }
    let mut updates = Vec::new();
    match &mut app.lifters.job {
        Some(Running::Real(j)) => {
            while let Some(u) = j.try_recv() {
                updates.push(u);
            }
        }
        Some(Running::Fake(q)) => updates.extend(q.pop_front()),
        None => {}
    }
    changed |= !updates.is_empty();
    for u in updates {
        on_update(app, u);
    }
    let wake = (app.lifters.running() || app.lifters.in_flight > 0).then_some(clock + 0.1);
    (changed, wake)
}
