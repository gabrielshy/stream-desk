//! The lookup job: matches a whole roster on its own thread, reporting as it goes.
//!
//! Per person, by the operator's decision in the cache:
//! * `Rejected`: nothing is fetched; the cached match is reported again.
//! * `Confirmed(slug)`: only that lifter's facts are refreshed, when older than
//!   [`Config::max_age_days`]; the cached match is reported again.
//! * `Undecided`: the cached match is reused when it was made for the same normalised name less
//!   than `max_age_days` ago and every candidate's facts are fresh; otherwise the person is
//!   searched again, reusing any fresh facts.
//!
//! The cache is saved (merged, see [`crate::cache`]) every 10 people and at the end, also after a
//! cancel, so finished work is kept. After [`Config::give_up_after`] people in a row failed
//! because Attempt did not answer, the job stops and says so.

use std::path::PathBuf;
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use tokio::sync::watch;
use tokio::task::JoinSet;

use crate::cache::{Cache, CachedLifter, CachedPerson, Decision, is_fresh, load};
use crate::client::{Client, Error, cancelled};
use crate::config::Config;
use crate::date::Date;
use crate::matching::{Candidate, Match, assess, find};
use crate::names::name_key;
use crate::types::{LifterRecord, Person};

const SAVE_EVERY: u32 = 10;

/// One person's answer.
#[derive(Clone, Debug, PartialEq)]
pub struct PersonResult {
    pub person_id: String,
    pub outcome: Result<Match, Error>,
    /// The operator's decision as stored (never changed by the job).
    pub decision: Decision,
    /// The facts of every candidate in the match, best first.
    pub records: Vec<LifterRecord>,
    /// Nothing was fetched for this person.
    pub from_cache: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Summary {
    pub total: u32,
    pub confident: u32,
    pub check: u32,
    pub none: u32,
    pub failed: u32,
    pub cancelled: bool,
    /// Why the job stopped early, in plain words.
    pub stopped: Option<String>,
    /// HTTP requests sent, retries included.
    pub calls: u32,
    pub elapsed: Duration,
    /// Anything to tell the operator about the cache file (ignored, could not be saved).
    pub cache_message: Option<String>,
    /// The server's credit line, to show with the facts.
    pub attribution: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Update {
    Progress { done: u32, total: u32 },
    Person(Box<PersonResult>),
    /// Always the last update.
    Finished(Summary),
}

/// A running lookup. Dropping it cancels the job and waits for its thread.
pub struct Job {
    updates: mpsc::Receiver<Update>,
    cancel: watch::Sender<bool>,
    thread: Option<JoinHandle<()>>,
}

impl std::fmt::Debug for Job {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Job").finish_non_exhaustive()
    }
}

/// Starts looking up `people` on a new thread.
pub fn lookup(config: Config, people: Vec<Person>) -> Job {
    let (tx, rx) = mpsc::channel();
    let (cancel, cancel_rx) = watch::channel(false);
    let thread = std::thread::Builder::new().name("sd-attempt".into()).spawn(move || {
        match tokio::runtime::Builder::new_current_thread().enable_all().build() {
            Ok(rt) => rt.block_on(run(config, people, tx, cancel_rx)),
            Err(e) => {
                let stopped = Some(format!("Could not start the Attempt lookup: {e}"));
                let _ = tx.send(Update::Finished(Summary { stopped, ..Summary::default() }));
            }
        }
    });
    Job { updates: rx, cancel, thread: thread.ok() }
}

impl Job {
    /// Next pending update, without blocking.
    pub fn try_recv(&self) -> Option<Update> {
        self.updates.try_recv().ok()
    }

    /// Next update, waiting at most `timeout`.
    pub fn recv_timeout(&self, timeout: Duration) -> Option<Update> {
        self.updates.recv_timeout(timeout).ok()
    }

    /// Stops the job: calls in progress end at once, finished people are kept and saved, and a
    /// `Finished` update with `cancelled: true` follows.
    pub fn cancel(&self) {
        self.cancel.send_replace(true);
    }
}

impl Drop for Job {
    fn drop(&mut self) {
        self.cancel.send_replace(true);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

struct Ctx {
    client: Client,
    config: Config,
    cache: Mutex<Cache>,
    today: Date,
}

impl Ctx {
    fn fresh(&self, slug: &str) -> Option<LifterRecord> {
        let cache = self.cache.lock().ok()?;
        let l = cache.lifters.get(slug)?;
        is_fresh(l.fetched, self.today, self.config.max_age_days).then(|| l.record.clone())
    }

    fn store(&self, records: &[LifterRecord]) {
        if let Ok(mut cache) = self.cache.lock() {
            for r in records {
                cache.lifters.insert(r.slug.clone(), CachedLifter { fetched: self.today, record: r.clone() });
            }
        }
    }

    fn records_for(&self, m: &Match) -> Vec<LifterRecord> {
        let Ok(cache) = self.cache.lock() else { return Vec::new() };
        m.slugs().into_iter().filter_map(|s| cache.record(s).cloned()).collect()
    }
}

async fn one(ctx: Arc<Ctx>, person: Person) -> PersonResult {
    let key = name_key(&person.name);
    let cached = ctx.cache.lock().ok().and_then(|c| c.people.get(&person.id).cloned());
    let decision = cached.as_ref().map(|c| c.decision.clone()).unwrap_or_default();
    let result = |outcome: Result<Match, Error>, from_cache: bool| {
        let records = outcome.as_ref().map(|m| ctx.records_for(m)).unwrap_or_default();
        PersonResult { person_id: person.id.clone(), outcome, decision: decision.clone(), records, from_cache }
    };
    let cached_match = cached.as_ref().map(|c| c.matched.clone());
    match &decision {
        Decision::Rejected => result(Ok(cached_match.unwrap_or(Match::None { searched: false })), true),
        Decision::Confirmed(slug) => {
            let mut from_cache = true;
            let record = match ctx.fresh(slug) {
                Some(r) => r,
                None => match ctx.client.get_lifter(slug).await {
                    Ok(r) => {
                        from_cache = false;
                        ctx.store(std::slice::from_ref(&r));
                        r
                    }
                    Err(e) => return result(Err(e), false),
                },
            };
            let matched = cached_match.filter(|m| m.slugs().contains(&slug.as_str())).unwrap_or_else(|| {
                let mut c: Candidate = assess(&person, None, Some(&record), ctx.today);
                c.reasons_for.insert(0, "Confirmed by the operator".into());
                Match::Confident(c)
            });
            result(Ok(matched), from_cache)
        }
        Decision::Undecided => {
            if let Some(c) = &cached
                && c.name_key == key
                && is_fresh(c.searched, ctx.today, ctx.config.max_age_days)
                && c.matched.slugs().iter().all(|s| ctx.fresh(s).is_some())
            {
                return result(Ok(c.matched.clone()), true);
            }
            let found = find(&ctx.client, &ctx.config, &person, |s| ctx.fresh(s), ctx.today).await;
            match found {
                Ok(f) => {
                    ctx.store(&f.records);
                    if let Ok(mut cache) = ctx.cache.lock() {
                        let entry = cache.people.entry(person.id.clone()).or_insert_with(CachedPerson::unsearched);
                        entry.name_key = key.clone();
                        entry.searched = ctx.today;
                        entry.matched = f.matched.clone();
                    }
                    result(Ok(f.matched), false)
                }
                Err(e) => result(Err(e), false),
            }
        }
    }
}

fn save(ctx: &Ctx, path: &Option<PathBuf>, writable: bool, message: &mut Option<String>) {
    let (Some(path), true) = (path, writable) else { return };
    let Ok(cache) = ctx.cache.lock().map(|c| c.clone()) else { return };
    if let Err(e) = cache.save_merged(path) {
        *message = Some(format!("Could not save the Attempt lookup cache: {e}"));
    }
}

async fn run(config: Config, people: Vec<Person>, tx: mpsc::Sender<Update>, cancel: watch::Receiver<bool>) {
    let start = Instant::now();
    let total = u32::try_from(people.len()).unwrap_or(u32::MAX);
    let mut summary = Summary { total, ..Summary::default() };
    let (cache, mut cache_message, writable) = match &config.cache_path {
        Some(p) => {
            let l = load(p);
            (l.cache, l.message, l.writable)
        }
        None => (Cache::default(), None, false),
    };
    let client = match Client::with_cancel(&config, cancel.clone()) {
        Ok(c) => c,
        Err(e) => {
            summary.stopped = Some(e.to_string());
            let _ = tx.send(Update::Finished(summary));
            return;
        }
    };
    let path = config.cache_path.clone();
    let in_flight = config.max_in_flight.max(1);
    let give_up_after = config.give_up_after.max(1);
    let today = config.today();
    let ctx = Arc::new(Ctx { client, config, cache: Mutex::new(cache), today });
    let _ = tx.send(Update::Progress { done: 0, total });

    let mut queue = people.into_iter();
    let mut tasks = JoinSet::new();
    let mut done = 0u32;
    let mut no_answer_in_a_row = 0u32;
    let mut stop = false;
    loop {
        while !stop && tasks.len() < in_flight {
            let Some(p) = queue.next() else { break };
            tasks.spawn(one(ctx.clone(), p));
        }
        if tasks.is_empty() {
            break;
        }
        let joined = tokio::select! {
            j = tasks.join_next() => j,
            () = cancelled(cancel.clone()), if !summary.cancelled => {
                summary.cancelled = true;
                stop = true;
                continue;
            }
        };
        let Some(Ok(r)) = joined else { continue };
        match &r.outcome {
            Err(Error::Cancelled) => continue,
            Err(e) => {
                summary.failed += 1;
                let no_answer = matches!(e, Error::NoAnswer(_)) || matches!(e, Error::Status(s) if *s >= 500);
                no_answer_in_a_row = if no_answer { no_answer_in_a_row + 1 } else { 0 };
                if no_answer_in_a_row >= give_up_after && !stop {
                    stop = true;
                    summary.stopped = Some(format!("Stopped: {e}, {no_answer_in_a_row} lookups in a row."));
                }
            }
            Ok(m) => {
                no_answer_in_a_row = 0;
                match m {
                    Match::Confident(_) => summary.confident += 1,
                    Match::Check { .. } => summary.check += 1,
                    Match::None { .. } => summary.none += 1,
                }
            }
        }
        done += 1;
        let _ = tx.send(Update::Person(Box::new(r)));
        let _ = tx.send(Update::Progress { done, total });
        if done.is_multiple_of(SAVE_EVERY) {
            save(&ctx, &path, writable, &mut cache_message);
        }
    }
    save(&ctx, &path, writable, &mut cache_message);
    summary.calls = ctx.client.requests();
    summary.elapsed = start.elapsed();
    summary.cache_message = cache_message;
    summary.attribution = ctx.client.attribution().or_else(|| {
        ctx.cache.lock().ok().and_then(|c| c.lifters.values().find_map(|l| l.record.attribution.clone()))
    });
    let _ = tx.send(Update::Finished(summary));
}
