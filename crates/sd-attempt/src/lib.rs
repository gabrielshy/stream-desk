//! Lifter history from Attempt (attemptpl.com): look every lifter of a meet up BEFORE the meet,
//! let the operator confirm the matches, then turn the confirmed records into facts the
//! livestream shows (data contract v1 extensions, "Lifter history and personal records").
//!
//! * [`client`]: a read-only MCP client (only the [`Tool`]s listed can be called).
//! * [`live`]: the one writer: posts a real meet's timestamp log to Attempt's live-timings
//!   endpoint (`ATTEMPT-LIVE-TIMINGS-SPEC.md`), never a rehearsal's.
//! * [`matching`]: name search and conservative scoring; see its docs for the thresholds.
//! * [`lookup`] / [`Job`]: a whole roster on the crate's own thread, with progress, cancel and the
//!   [`cache`] file (facts per slug, match and operator decision per person).
//! * [`confidence`]: how sure a saved match is (high, medium, low, none), with every check's
//!   reason; pure, from the saved lookup.
//! * [`registration`] and [`table`]: a meet's registration list (names, birth dates) read from
//!   CSV or `.xlsx`, for the age checks in [`confidence`].
//! * [`facts`] and [`formula`]: pure functions the live show uses with no network: [`Profile`],
//!   [`pr_if_good`], [`pr_set`], [`dots`], [`goodlift`], [`best_lifters`].
//!
//! Every answer from Attempt carries an attribution line (OpenPowerlifting credit is requested);
//! it is kept on each record, on [`Profile::attribution`] and in the job [`Summary`].

#![forbid(unsafe_code)]

pub mod cache;
pub mod client;
pub mod confidence;
pub mod confidence_age;
pub mod config;
pub mod date;
pub mod facts;
pub mod formula;
pub mod job;
pub mod live;
pub mod matching;
pub mod meets;
pub mod names;
pub mod registration;
mod rpc;
pub mod table;
pub mod team_state;
pub mod types;

pub use cache::{CACHE_VERSION, Cache, CachedLifter, CachedPerson, Decision, Loaded, Trust, TrustLevel, load, set_decision, update};
pub use client::{Client, Error, Tool};
pub use confidence::{Assessment, Confidence, assess};
pub use config::{Config, DEFAULT_URL};
pub use date::Date;
pub use facts::{Best, By, LB_PER_KG, LastMeet, Pr, Profile, pr_if_good, pr_set, profile, to_units};
pub use formula::{BestLifterGroup, BestLifterRow, Contender, Event, Formula, best_lifters, contenders, dots, goodlift};
pub use job::{Job, PersonResult, Summary, Update, lookup};
pub use matching::{Candidate, Conflict, Match};
pub use names::{name_key, search_text};
pub use types::{EquipmentBests, Equipment, LifterRecord, MeetRef, Person, SearchHit, SearchPage, Sex, Units};
