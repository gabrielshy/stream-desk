//! The lookup cache: one JSON file the caller names. The app's default location is
//! `%APPDATA%\Stream Desk\attempt\<meet id>.json`, one file per meet; this crate never picks a
//! path itself (the caller passes it in [`crate::Config::cache_path`]), and the parent folder
//! must exist.
//!
//! ```json
//! { "version": 1,
//!   "lifters": { "<slug>": { "fetched": "2026-11-21", "record": { ...get_lifter answer... } } },
//!   "people":  { "<person id>": { "name_key": "dana whitfield", "searched": "2026-11-21",
//!                                 "matched": { "kind": "confident", ... },
//!                                 "decision": "undecided" | "rejected" | { "confirmed": "<slug>" } } } }
//! ```
//! * Written atomically: the whole file goes to `<file>.tmp`, is flushed to disk, then renamed
//!   over the file. A failed write leaves the previous file as it was.
//! * The operator's decision is stored here and only changed by [`Cache::decide`] /
//!   [`set_decision`]. A lookup job saves with [`Cache::save_merged`], which re-reads the file and
//!   keeps the decisions found on disk, so a decision made while the job ran survives it.
//! * A file from a newer version (higher `version`) is ignored with a message, and never
//!   overwritten by this version. An unreadable file is ignored with a message and replaced on
//!   the next save.
//!
//! # Trust levels (added to format 1, additively)
//! A person may also carry `"trust": "reviewed" | "verified"` (only beside a `confirmed`
//! decision), `"hidden": true` (the operator pulled the history off air) and `"fits_anyway": true`
//! (the operator overrode the app's check that today's attempts fit the record). They are left
//! out of the file while unset, so a file without them is exactly what format 1 always was; a
//! confirmed person with no `trust` (written before trust levels) is [`Trust::Reviewed`], the
//! lower level. Any other field found in the file, at the top or on a person, is kept as it is
//! and written back ([`Cache::extra`], [`CachedPerson::extra`]). [`Cache::save_merged`] treats all
//! of these as the operator's, like the decision: the file's values win.

use std::collections::BTreeMap;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::date::Date;
use crate::facts::{Profile, profile};
use crate::matching::Match;
use crate::types::{Equipment, LifterRecord, Units};

pub const CACHE_VERSION: u32 = 1;

/// How far a confirmed match is trusted (data contract v1 extensions, "Trust levels").
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Trust {
    /// The operator confirmed it from the evidence, without the lifter.
    #[default]
    Reviewed,
    /// The lifter (or their coach) confirmed it, typically at weigh-in.
    Verified,
}

/// A person's decision and trust together, as the app works with them.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub enum TrustLevel {
    #[default]
    Undecided,
    Rejected,
    Reviewed(String),
    Verified(String),
}

impl TrustLevel {
    /// The confirmed slug, for `Reviewed` and `Verified`.
    pub fn slug(&self) -> Option<&str> {
        match self {
            TrustLevel::Reviewed(s) | TrustLevel::Verified(s) => Some(s),
            TrustLevel::Undecided | TrustLevel::Rejected => None,
        }
    }
}

fn is_false(b: &bool) -> bool {
    !*b
}

/// The operator's call on a person's match. The crate never sets anything but `Undecided` itself.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Decision {
    #[default]
    Undecided,
    /// This slug is the person.
    Confirmed(String),
    /// None of the candidates is the person.
    Rejected,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CachedLifter {
    pub fetched: Date,
    pub record: LifterRecord,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CachedPerson {
    /// The normalised name the match was made for; a changed name is searched again.
    pub name_key: String,
    pub searched: Date,
    pub matched: Match,
    #[serde(default)]
    pub decision: Decision,
    /// Only meaningful beside `Decision::Confirmed` (see the module docs).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trust: Option<Trust>,
    /// The operator hid this person's history everywhere.
    #[serde(default, skip_serializing_if = "is_false")]
    pub hidden: bool,
    /// The operator says today's attempts fit the record after all.
    #[serde(default, skip_serializing_if = "is_false")]
    pub fits_anyway: bool,
    /// Fields this version does not know, kept as found.
    #[serde(flatten)]
    pub extra: BTreeMap<String, Value>,
}

impl CachedPerson {
    /// A person known only by the operator's state (not looked up).
    pub fn unsearched() -> CachedPerson {
        CachedPerson {
            name_key: String::new(),
            searched: Date(0),
            matched: Match::None { searched: false },
            decision: Decision::Undecided,
            trust: None,
            hidden: false,
            fits_anyway: false,
            extra: BTreeMap::new(),
        }
    }

    /// The operator's state, from another copy of the same person (the file's, when merging).
    fn take_operator_state(&mut self, from: CachedPerson) {
        self.decision = from.decision;
        self.trust = from.trust;
        self.hidden = from.hidden;
        self.fits_anyway = from.fits_anyway;
        for (k, v) in from.extra {
            self.extra.entry(k).or_insert(v);
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Cache {
    pub version: u32,
    #[serde(default)]
    pub lifters: BTreeMap<String, CachedLifter>,
    #[serde(default)]
    pub people: BTreeMap<String, CachedPerson>,
    /// Fields this version does not know, kept as found.
    #[serde(flatten)]
    pub extra: BTreeMap<String, Value>,
}

impl Default for Cache {
    fn default() -> Cache {
        Cache { version: CACHE_VERSION, lifters: BTreeMap::new(), people: BTreeMap::new(), extra: BTreeMap::new() }
    }
}

/// The result of [`load`]: the cache (empty when the file could not be used), a sentence for
/// the operator when something was ignored, and whether saving over the file is allowed.
#[derive(Clone, Debug, PartialEq)]
pub struct Loaded {
    pub cache: Cache,
    pub message: Option<String>,
    pub writable: bool,
}

/// Reads the cache at `path`. Never fails: a missing file is an empty cache; anything unusable
/// is an empty cache with a message (see the module docs).
pub fn load(path: &Path) -> Loaded {
    let empty = |message: Option<String>, writable| Loaded { cache: Cache::default(), message, writable };
    let bytes = match fs::read(path) {
        Ok(b) => b,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return empty(None, true),
        Err(e) => return empty(Some(format!("The Attempt lookup cache could not be read ({e}); not using it.")), false),
    };
    let unreadable = || empty(Some("The Attempt lookup cache was unreadable; starting fresh.".into()), true);
    let Ok(raw) = serde_json::from_slice::<Value>(&bytes) else { return unreadable() };
    let version = raw.get("version").and_then(Value::as_u64).unwrap_or(0);
    if version > u64::from(CACHE_VERSION) {
        let text = format!(
            "The Attempt lookup cache was saved by a newer Stream Desk (format {version}); it is ignored and left as it is."
        );
        return empty(Some(text), false);
    }
    match serde_json::from_value::<Cache>(raw) {
        Ok(cache) if cache.version == CACHE_VERSION => Loaded { cache, message: None, writable: true },
        _ => unreadable(),
    }
}

/// Sets one person's decision in the file at `path` (load, change, atomic save).
pub fn set_decision(path: &Path, person_id: &str, decision: Decision) -> io::Result<()> {
    let mut loaded = load(path);
    if !loaded.writable {
        return Err(io::Error::other(loaded.message.unwrap_or_else(|| "the cache cannot be written".into())));
    }
    loaded.cache.decide(person_id, decision);
    loaded.cache.save(path)
}

/// Loads the file at `path`, applies `change` and saves it atomically: everything else in the file
/// is kept. Refuses a file it may not overwrite (newer version, unreadable for permissions).
pub fn update(path: &Path, change: impl FnOnce(&mut Cache)) -> io::Result<()> {
    let mut loaded = load(path);
    if !loaded.writable {
        return Err(io::Error::other(loaded.message.unwrap_or_else(|| "the cache cannot be written".into())));
    }
    change(&mut loaded.cache);
    loaded.cache.save(path)
}

/// Whether facts fetched on `fetched` are still fresh on `today` (younger than `max_age_days`).
pub fn is_fresh(fetched: Date, today: Date, max_age_days: u32) -> bool {
    today.days_since(fetched) < i32::try_from(max_age_days).unwrap_or(i32::MAX)
}

impl Cache {
    pub fn decision(&self, person_id: &str) -> Decision {
        self.people.get(person_id).map(|p| p.decision.clone()).unwrap_or_default()
    }

    /// Records the operator's decision. A person not looked up yet gets an entry with no match.
    /// Any trust level goes with the old decision (a `Confirmed` without one is `Reviewed`).
    pub fn decide(&mut self, person_id: &str, decision: Decision) {
        let p = self.people.entry(person_id.to_owned()).or_insert_with(CachedPerson::unsearched);
        p.decision = decision;
        p.trust = None;
    }

    /// The decision and trust together (see the module docs).
    pub fn trust(&self, person_id: &str) -> TrustLevel {
        let Some(p) = self.people.get(person_id) else { return TrustLevel::Undecided };
        match &p.decision {
            Decision::Undecided => TrustLevel::Undecided,
            Decision::Rejected => TrustLevel::Rejected,
            Decision::Confirmed(slug) => match p.trust.unwrap_or_default() {
                Trust::Reviewed => TrustLevel::Reviewed(slug.clone()),
                Trust::Verified => TrustLevel::Verified(slug.clone()),
            },
        }
    }

    /// Sets the decision and trust together.
    pub fn set_trust(&mut self, person_id: &str, level: TrustLevel) {
        let (decision, trust) = match level {
            TrustLevel::Undecided => (Decision::Undecided, None),
            TrustLevel::Rejected => (Decision::Rejected, None),
            TrustLevel::Reviewed(slug) => (Decision::Confirmed(slug), Some(Trust::Reviewed)),
            TrustLevel::Verified(slug) => (Decision::Confirmed(slug), Some(Trust::Verified)),
        };
        self.decide(person_id, decision);
        if let Some(p) = self.people.get_mut(person_id) {
            p.trust = trust;
        }
    }

    pub fn hidden(&self, person_id: &str) -> bool {
        self.people.get(person_id).is_some_and(|p| p.hidden)
    }

    pub fn set_hidden(&mut self, person_id: &str, hidden: bool) {
        self.people.entry(person_id.to_owned()).or_insert_with(CachedPerson::unsearched).hidden = hidden;
    }

    pub fn fits_anyway(&self, person_id: &str) -> bool {
        self.people.get(person_id).is_some_and(|p| p.fits_anyway)
    }

    pub fn set_fits_anyway(&mut self, person_id: &str, fits: bool) {
        self.people.entry(person_id.to_owned()).or_insert_with(CachedPerson::unsearched).fits_anyway = fits;
    }

    pub fn record(&self, slug: &str) -> Option<&LifterRecord> {
        self.lifters.get(slug).map(|l| &l.record)
    }

    /// The confirmed person's profile; `None` unless the operator confirmed a slug whose facts are
    /// in the cache. This is the only way the show should get a profile.
    pub fn confirmed_profile(&self, person_id: &str, equipment: Option<Equipment>, units: Units) -> Option<Profile> {
        match self.decision(person_id) {
            Decision::Confirmed(slug) => self.record(&slug).map(|r| profile(r, equipment, units)),
            _ => None,
        }
    }

    /// Writes the whole cache to `path` atomically (see the module docs).
    pub fn save(&self, path: &Path) -> io::Result<()> {
        let text = serde_json::to_vec_pretty(self).map_err(io::Error::other)?;
        let tmp = tmp_path(path);
        let written = (|| {
            let mut f = fs::File::create(&tmp)?;
            f.write_all(&text)?;
            f.sync_all()
        })();
        if let Err(e) = written {
            let _ = fs::remove_file(&tmp);
            return Err(e);
        }
        fs::rename(&tmp, path)
    }

    /// Saves after merging with the file on disk: decisions on disk win (with the trust level,
    /// hidden and fits-anyway marks and unknown fields), people and lifters only on disk are kept,
    /// the newer fetch of a lifter wins. Refuses to touch a file it may not overwrite (newer
    /// version, unreadable for permissions).
    pub fn save_merged(&self, path: &Path) -> io::Result<()> {
        let disk = load(path);
        if !disk.writable {
            return Err(io::Error::other(disk.message.unwrap_or_else(|| "the cache cannot be written".into())));
        }
        let mut out = self.clone();
        for (id, p) in disk.cache.people {
            match out.people.get_mut(&id) {
                Some(mine) => mine.take_operator_state(p),
                None => {
                    out.people.insert(id, p);
                }
            }
        }
        for (k, v) in disk.cache.extra {
            out.extra.entry(k).or_insert(v);
        }
        for (slug, l) in disk.cache.lifters {
            let newer = out.lifters.get(&slug).is_none_or(|mine| l.fetched > mine.fetched);
            if newer {
                out.lifters.insert(slug, l);
            }
        }
        out.save(path)
    }
}

/// `<file>.tmp` next to the file.
pub fn tmp_path(path: &Path) -> PathBuf {
    let mut name = path.file_name().map(|n| n.to_os_string()).unwrap_or_default();
    name.push(".tmp");
    path.with_file_name(name)
}
