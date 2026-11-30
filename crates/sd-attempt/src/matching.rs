//! Matching one [`Person`] to lifters on Attempt.
//!
//! # Steps
//! 1. Search with [`search_text`] of the name, reading up to [`Config::search_pages`] pages.
//! 2. Keep only hits whose [`name_key`] equals the person's. Nothing else is ever a candidate: a
//!    partial name ("Dana Whit", a middle name more or less) never matches.
//! 3. Score every exact-name hit from the search data, fetch `get_lifter` for the best
//!    [`Config::max_candidates`] (3), and score those again on the full record.
//!
//! # Score (for ordering; each point comes with a plain-words reason for or against)
//! | factor | for | against |
//! |---|---|---|
//! | sex | same: +2 | different: -10, **hard** conflict |
//! | federation (record's or last meet's) | same: +2 | different: -1 |
//! | weight class | same: +3, one class apart: +1 | two or more apart: -4, **soft** conflict |
//! | equipment | has results in it: +2 | only other equipment: -3, **soft** conflict |
//! | last meet | within 2 years: +2 | more than 6 years ago: -2 |
//! | openers vs best total | 70% to 115% of it: +2 | outside 50% to 130%: -4, **soft** conflict; between the bands: -1 |
//!
//! Unknown values (no sex given, no federation, an unparseable class such as "All Guest", no
//! openers) score 0 and give no reason. Classes are compared on the IPF ladder (men
//! 53..120+, women 43..84+) or the traditional one (men 52..140+, women 44..110+), whichever
//! holds the declared class; the record's class is placed on that ladder. A declared class on
//! neither ladder compares by limit: within 10% is one class apart.
//!
//! # Outcome
//! * No exact-name hit: [`Match::None`] `{ searched: true }`.
//! * [`Match::Confident`] only when ALL hold: the search was read to its end (not capped), exactly
//!   one fetched candidate has no conflict at all, and every other exact-name hit (fetched or
//!   not) has a hard conflict (a different sex). So two plausible people with the same name are
//!   always a check, and a lone exact hit is confident only with nothing against it that counts
//!   as a conflict.
//! * Everything else: [`Match::Check`], fetched candidates best first, `unchecked` counting the
//!   exact-name hits beyond the fetch cap.

use std::cmp::Reverse;
use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::client::{Client, Error};
use crate::config::Config;
use crate::date::Date;
use crate::names::{name_key, search_text};
use crate::types::{Equipment, LifterRecord, Person, SearchHit, Sex};

/// How badly something on record contradicts the entry.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Conflict {
    #[default]
    None,
    /// Unlikely but possible for the same person (far-off class, other equipment, implausible
    /// openers). Blocks `Confident`.
    Soft,
    /// Rules the candidate out unless the entry is wrong (a different sex).
    Hard,
}

/// One possible lifter for a person, with the reasons in plain words.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Candidate {
    pub slug: String,
    /// The name as the archive writes it (may carry a "#2" disambiguator).
    pub name: String,
    pub url: String,
    pub score: i32,
    pub reasons_for: Vec<String>,
    pub reasons_against: Vec<String>,
    pub conflict: Conflict,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Match {
    Confident(Candidate),
    Check { candidates: Vec<Candidate>, unchecked: u32 },
    /// `searched` is false only when the name was too short to search.
    None { searched: bool },
}

impl Match {
    /// Every candidate slug, best first.
    pub fn slugs(&self) -> Vec<&str> {
        match self {
            Match::Confident(c) => vec![c.slug.as_str()],
            Match::Check { candidates, .. } => candidates.iter().map(|c| c.slug.as_str()).collect(),
            Match::None { .. } => Vec::new(),
        }
    }
}

const IPF_MEN: [f32; 8] = [53.0, 59.0, 66.0, 74.0, 83.0, 93.0, 105.0, 120.0];
const IPF_WOMEN: [f32; 8] = [43.0, 47.0, 52.0, 57.0, 63.0, 69.0, 76.0, 84.0];
const TRAD_MEN: [f32; 11] = [52.0, 56.0, 60.0, 67.5, 75.0, 82.5, 90.0, 100.0, 110.0, 125.0, 140.0];
const TRAD_WOMEN: [f32; 11] = [44.0, 48.0, 52.0, 56.0, 60.0, 67.5, 75.0, 82.5, 90.0, 100.0, 110.0];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ClassFit {
    Same,
    OneApart,
    Far,
}

/// "82.5", "120+", "84 kg" to (limit, plus). `None` for "All Guest", "SHW" and the like.
fn parse_class(s: &str) -> Option<(f32, bool)> {
    let s = s.trim().trim_end_matches("kg").trim();
    let (num, plus) = match s.strip_suffix('+') {
        Some(n) => (n.trim(), true),
        None => (s, false),
    };
    num.parse::<f32>().ok().filter(|v| *v > 0.0).map(|v| (v, plus))
}

fn position(ladder: &[f32], (limit, plus): (f32, bool)) -> usize {
    if plus {
        return ladder.len();
    }
    ladder.iter().position(|l| *l >= limit - 0.01).unwrap_or(ladder.len())
}

pub(crate) fn class_fit(declared: &str, recorded: &str, sex: Option<Sex>) -> Option<ClassFit> {
    let d = parse_class(declared)?;
    let r = parse_class(recorded)?;
    let ladders: Vec<&[f32]> = match sex {
        Some(Sex::Male) => vec![&IPF_MEN, &TRAD_MEN],
        Some(Sex::Female) => vec![&IPF_WOMEN, &TRAD_WOMEN],
        None => vec![&IPF_MEN, &IPF_WOMEN, &TRAD_MEN, &TRAD_WOMEN],
    };
    let on = |l: &[f32]| {
        if d.1 { l.last().is_some_and(|x| (x - d.0).abs() < 0.01) } else { l.iter().any(|x| (x - d.0).abs() < 0.01) }
    };
    let fit = match ladders.into_iter().find(|l| on(l)) {
        Some(ladder) => match position(ladder, d).abs_diff(position(ladder, r)) {
            0 => ClassFit::Same,
            1 => ClassFit::OneApart,
            _ => ClassFit::Far,
        },
        None => {
            let value = |(v, plus): (f32, bool)| if plus { v * 1.1 } else { v };
            let (dv, rv) = (value(d), value(r));
            if (dv - rv).abs() < 0.01 {
                ClassFit::Same
            } else if (dv - rv).abs() / dv <= 0.10 {
                ClassFit::OneApart
            } else {
                ClassFit::Far
            }
        }
    };
    Some(fit)
}

fn same_federation(a: &str, b: &str) -> bool {
    let k = |s: &str| s.chars().filter(|c| c.is_alphanumeric()).collect::<String>().to_lowercase();
    !k(a).is_empty() && k(a) == k(b)
}

fn kg(v: f64) -> String {
    let r = (v * 100.0).round() / 100.0;
    format!("{r} kg")
}

/// Scores one candidate from whatever is known about it: the search hit, the full record, or both.
pub(crate) fn assess(person: &Person, hit: Option<&SearchHit>, record: Option<&LifterRecord>, today: Date) -> Candidate {
    let mut c = Candidate {
        slug: record.map(|r| r.slug.clone()).or_else(|| hit.map(|h| h.slug.clone())).unwrap_or_default(),
        name: record.map(|r| r.name.clone()).or_else(|| hit.map(|h| h.name.clone())).unwrap_or_default(),
        url: record
            .map(LifterRecord::page_url)
            .or_else(|| hit.and_then(|h| h.url.clone()))
            .unwrap_or_default(),
        ..Candidate::default()
    };
    let add = |points: i32, reason: String, conflict: Conflict, c: &mut Candidate| {
        c.score += points;
        if points > 0 { c.reasons_for.push(reason) } else { c.reasons_against.push(reason) }
        c.conflict = c.conflict.max(conflict);
    };

    // Sex.
    let their_sex = record.and_then(|r| r.sex.as_deref()).or_else(|| hit.and_then(|h| h.sex.as_deref())).and_then(Sex::parse);
    if let (Some(want), Some(have)) = (person.sex, their_sex) {
        if want == have {
            add(2, format!("Same sex ({})", have.api()), Conflict::None, &mut c);
        } else {
            add(-10, format!("On record as {}, entered as {}", have.api(), want.api()), Conflict::Hard, &mut c);
        }
    }

    // Federation.
    if let (Some(want), Some(r)) = (person.federation.as_deref().filter(|f| !f.trim().is_empty()), record) {
        let feds: Vec<&str> = [r.federation.as_deref(), r.last_meet.as_ref().and_then(|m| m.federation.as_deref())]
            .into_iter()
            .flatten()
            .collect();
        if feds.iter().any(|f| same_federation(f, want)) {
            add(2, format!("Competed in {want}"), Conflict::None, &mut c);
        } else if let Some(f) = feds.first() {
            add(-1, format!("On record in {f}, entered in {want}"), Conflict::None, &mut c);
        }
    }

    // Weight class.
    let their_class = record.and_then(|r| r.weight_class.clone()).or_else(|| hit.and_then(|h| h.weight_class.clone()));
    if let Some(theirs) = their_class
        && let Some(fit) = class_fit(&person.weight_class, &theirs, person.sex)
    {
        let (mine, theirs) = (person.weight_class.trim(), theirs.trim());
        match fit {
            ClassFit::Same => add(3, format!("Same class ({theirs} kg)"), Conflict::None, &mut c),
            ClassFit::OneApart => add(1, format!("On record at {theirs} kg, one class from {mine} kg"), Conflict::None, &mut c),
            ClassFit::Far => add(-4, format!("On record at {theirs} kg, entered at {mine} kg"), Conflict::Soft, &mut c),
        }
    }

    // Equipment.
    if let Some(eq) = person.raw_or_equipped {
        let labels: Vec<String> = match record {
            Some(r) if !r.bests.is_empty() => r.bests.iter().map(|b| b.equipment.clone()).collect(),
            _ => hit.and_then(|h| h.equipment.clone()).into_iter().collect(),
        };
        if labels.iter().any(|l| l.eq_ignore_ascii_case(eq.archive_label())) {
            add(2, format!("Has {} results", eq.label()), Conflict::None, &mut c);
        } else if !labels.is_empty() {
            let what = format!("No {} results on record ({} only)", eq.label(), labels.join(", "));
            add(-3, what, Conflict::Soft, &mut c);
        }
    }

    // Recency of the last meet.
    if let Some(last) = record.and_then(|r| r.last_meet.as_ref()).and_then(|m| m.date.as_deref()).and_then(Date::parse) {
        let days = today.days_since(last);
        if days <= 2 * 365 {
            add(2, format!("Last meet {last}"), Conflict::None, &mut c);
        } else if days > 6 * 365 {
            add(-2, format!("Last meet {last}, more than 6 years ago"), Conflict::None, &mut c);
        }
    }

    // Openers against the best total in the declared equipment.
    if let (Some(open), Some(best)) = (person.opening_total_hint.filter(|v| *v > 0.0), best_total(person.raw_or_equipped, hit, record)) {
        let ratio = f64::from(open) / best;
        let pct = (ratio * 100.0).round();
        let text = format!("Openers add up to {}, {pct}% of the best total {}", kg(f64::from(open)), kg(best));
        if (0.70..=1.15).contains(&ratio) {
            add(2, text, Conflict::None, &mut c);
        } else if (0.50..=1.30).contains(&ratio) {
            add(-1, text, Conflict::None, &mut c);
        } else {
            add(-4, text, Conflict::Soft, &mut c);
        }
    }
    c
}

fn best_total(eq: Option<Equipment>, hit: Option<&SearchHit>, record: Option<&LifterRecord>) -> Option<f64> {
    let positive = |v: Option<f64>| v.filter(|t| *t > 0.0);
    match (eq, record) {
        (Some(eq), Some(r)) if !r.bests.is_empty() => positive(r.bests_for(eq).and_then(|b| b.total_kg)),
        (None, Some(r)) => positive(r.best_total_kg),
        _ => {
            let h = hit?;
            let same_eq = eq.is_none_or(|e| h.equipment.as_deref().is_some_and(|l| l.eq_ignore_ascii_case(e.archive_label())));
            if same_eq { positive(h.best_total_kg) } else { None }
        }
    }
}

/// Orders by score, best first; slug breaks ties so the order is stable.
fn rank(cands: &mut [Candidate]) {
    cands.sort_by(|a, b| b.score.cmp(&a.score).then_with(|| a.slug.cmp(&b.slug)));
}

/// The decision, from exact-name hits and the records fetched for some of them (pure).
pub(crate) fn decide(
    person: &Person,
    exact: &[SearchHit],
    complete: bool,
    records: &BTreeMap<String, LifterRecord>,
    today: Date,
) -> Match {
    if exact.is_empty() {
        return Match::None { searched: true };
    }
    let mut fetched = Vec::new();
    let mut unfetched_ok = 0;
    let mut unchecked = 0;
    for hit in exact {
        match records.get(&hit.slug) {
            Some(r) => fetched.push(assess(person, Some(hit), Some(r), today)),
            None => {
                unchecked += 1;
                if assess(person, Some(hit), None, today).conflict != Conflict::Hard {
                    unfetched_ok += 1;
                }
            }
        }
    }
    rank(&mut fetched);
    let clean = fetched.iter().filter(|c| c.conflict == Conflict::None).count();
    let others_ruled_out = fetched.iter().filter(|c| c.conflict != Conflict::None).all(|c| c.conflict == Conflict::Hard);
    if complete
        && clean == 1
        && others_ruled_out
        && unfetched_ok == 0
        && let Some(best) = fetched.iter().find(|c| c.conflict == Conflict::None)
    {
        return Match::Confident(best.clone());
    }
    Match::Check { candidates: fetched, unchecked }
}

/// What [`find`] produced: the match and the records it used (fetched now or known before).
#[derive(Clone, Debug)]
pub(crate) struct Found {
    pub matched: Match,
    pub records: Vec<LifterRecord>,
}

/// Searches, fetches and decides for one person. `known` gives records that need no call.
pub(crate) async fn find(
    client: &Client,
    config: &Config,
    person: &Person,
    known: impl Fn(&str) -> Option<LifterRecord>,
    today: Date,
) -> Result<Found, Error> {
    let Some(q) = search_text(&person.name) else {
        return Ok(Found { matched: Match::None { searched: false }, records: Vec::new() });
    };
    let key = name_key(&person.name);
    let mut exact: Vec<SearchHit> = Vec::new();
    let mut cursor: Option<String> = None;
    let mut complete = false;
    for _ in 0..config.search_pages.max(1) {
        let page = client.search_lifters(&q, cursor.as_deref()).await?;
        exact.extend(page.items.into_iter().filter(|h| name_key(&h.name) == key && !h.slug.is_empty()));
        match page.next_cursor.filter(|c| !c.is_empty()) {
            Some(next) => cursor = Some(next),
            None => {
                complete = true;
                break;
            }
        }
    }
    exact.dedup_by(|a, b| a.slug == b.slug);

    // Fetch the most promising exact hits by their search data.
    let mut order: Vec<(i32, usize)> =
        exact.iter().enumerate().map(|(i, h)| (assess(person, Some(h), None, today).score, i)).collect();
    order.sort_by_key(|(score, i)| (Reverse(*score), *i));
    let mut records = BTreeMap::new();
    for (_, i) in order.into_iter().take(config.max_candidates) {
        let slug = &exact[i].slug;
        let record = match known(slug) {
            Some(r) => r,
            None => match client.get_lifter(slug).await {
                Ok(r) => r,
                // A slug the search gave but the record no longer has: leave it unchecked.
                Err(Error::Tool(_)) => continue,
                Err(e) => return Err(e),
            },
        };
        records.insert(slug.clone(), record);
    }
    let matched = decide(person, &exact, complete, &records, today);
    Ok(Found { matched, records: records.into_values().collect() })
}
