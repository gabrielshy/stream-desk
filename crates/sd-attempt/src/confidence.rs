//! How sure a saved match is: [`assess`] turns the matcher's result and the chosen profile into a
//! [`Confidence`] with every check and its reason in plain words. Pure: no network, no clock (the
//! caller passes today), no app state.
//!
//! # Start: the matcher's result ([`base`])
//! * [`Match::Confident`] with no reason against: **high**. This is the only way to high (a single
//!   exact-name profile with nothing against it).
//! * [`Match::Confident`] with a reason against (it is never a conflict then): **medium**.
//! * [`Match::Check`] (several plausible profiles, or a conflict): **low**.
//! * [`Match::None`], or not looked up: **none**, and nothing is checked.
//!
//! # Checks, on the chosen profile
//! Each check passes, only says something ([`Outcome::Note`]: the data to check is missing),
//! LOWERS high to medium, or shows the match is IMPOSSIBLE, which makes it low. Nothing raises.
//! * STATE ([`state_check`]): the record's region against the meet's state, ignoring case. The
//!   same: passes ("Record is from TX, same as this meet"). The same as the lifter's TEAM's home
//!   state ([`crate::team_state`]: the most common state among the team's single-profile matches,
//!   when at least 3 agree and they are at least 60 % of them) also passes ("Record is from LA,
//!   like 15 teammates"): an out-of-state team is not a wrong match. Neither: lowers ("Record is
//!   from OH"). No region on record, or no meet state and no team home state: a note.
//! * RECENCY ([`recency_check`]): the last meet on record must be at most [`RECENT_YEARS`] (4)
//!   years before today (on the same calendar day 4 years ago still passes). Older: lowers. No
//!   date on record: lowers.
//! * AGE DIVISION ([`age_check`]): an age band read from the division name ([`age_band`]: the
//!   first "A-B" or "A+" with 10 <= A <= B <= 99, a hyphen or an en dash, spaces allowed; no
//!   federation's list is built in). The earliest year on record (the last meet's date and every
//!   best's date) is D years before this year; the lifter was then A-D to B-D. If B-D is under
//!   [`MIN_AGE`] (12): impossible ("Record has a result from 2019, when a 14 to 15 year old today
//!   would have been 7 to 8"). If only A-D is under 12: lowers. An open band ("50+") has no upper
//!   age and is never impossible. No band, or no dates on record: a note.
//! * FIT ([`fit_check`]): each entered opener against the best on record in that lift (the
//!   caller's units): above [`FIT_ABOVE`] (125%) or below [`FIT_BELOW`] (50%) lowers; exactly 125%
//!   or 50% passes. A lift with no opener or no best is not compared; none at all is a note.
//!
//! # With a registration list ([`crate::confidence_age`], when the lifter has a row)
//! * The row's state, when it has one, replaces the meet's state in the STATE check (and the
//!   team's home state is not used).
//! * With a birth date or year: AGE TODAY (a warning only), AGE ON RECORD in place of the
//!   age-band check, and the meet-history check when `lifter_meets` rows are saved.
//! * A member number on the row: compared with the profile's when it has one.
//! * **confirmed**, above high: the meet history confirms the birth date, or the member numbers
//!   are equal, and no check rules the match out. Only from a starting confidence of low or
//!   better (never from no profile).

use serde::{Deserialize, Serialize};

use crate::date::Date;
use crate::facts::Profile;
use crate::matching::Match;
use crate::types::LifterRecord;

/// The last meet on record may be at most this many years old.
pub const RECENT_YEARS: i32 = 4;
/// Nobody on record is younger than this.
pub const MIN_AGE: i32 = 12;
/// An opener above this share of the best on record does not fit.
pub const FIT_ABOVE: f32 = 1.25;
/// An opener below this share of the best on record does not fit.
pub const FIT_BELOW: f32 = 0.50;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Confidence {
    None,
    Low,
    Medium,
    High,
    /// Confirmed by the lifter's birth date or member number.
    Confirmed,
}

impl Confidence {
    /// "high", "medium", "low", "none".
    pub fn id(self) -> &'static str {
        match self {
            Confidence::None => "none",
            Confidence::Low => "low",
            Confidence::Medium => "medium",
            Confidence::High => "high",
            Confidence::Confirmed => "confirmed",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Match,
    State,
    Recency,
    Age,
    Fit,
    Member,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Pass,
    Note,
    /// Shown in amber, changes nothing (a clash between the registration list and the roster).
    Warn,
    Lowers,
    Impossible,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Check {
    pub kind: Kind,
    pub outcome: Outcome,
    pub reason: String,
}

fn check(kind: Kind, outcome: Outcome, reason: impl Into<String>) -> Check {
    Check { kind, outcome, reason: reason.into() }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Assessment {
    pub confidence: Confidence,
    /// The matcher's own result before any check.
    pub base: Confidence,
    pub checks: Vec<Check>,
}

/// What [`assess`] needs besides the match.
#[derive(Clone, Copy, Debug)]
pub struct Facts<'a> {
    /// The chosen profile's record and its facts in the meet's units (`None`: not in the cache).
    pub record: Option<&'a LifterRecord>,
    pub profile: Option<&'a Profile>,
    /// The division's name ("Teen II (16-17)").
    pub division: &'a str,
    /// Today's openers in the meet's units: squat, bench, deadlift.
    pub openers: [Option<f32>; 3],
    pub meet_state: &'a str,
    /// The lifter's team's home state and how many teammates' records are from it (see
    /// [`crate::team_state`]); `None` when the team has none.
    pub team: Option<TeamState<'a>>,
    pub today: Date,
    /// From the lifter's row of the registration list, when there is one.
    pub birth: Option<crate::registration::Birth>,
    pub sheet_state: Option<&'a str>,
    pub member: Option<&'a str>,
    /// Saved `lifter_meets` rows of the judged profile.
    pub meets: Option<&'a [serde_json::Value]>,
}

/// The matcher's result as a starting confidence, with its reason.
pub fn base(m: Option<&Match>) -> (Confidence, Check) {
    match m {
        None => (Confidence::None, check(Kind::Match, Outcome::Note, "Not looked up yet")),
        Some(Match::None { .. }) => (Confidence::None, check(Kind::Match, Outcome::Note, "No profile with this name on Attempt")),
        Some(Match::Confident(c)) if c.reasons_against.is_empty() => (Confidence::High, check(Kind::Match, Outcome::Pass, "One profile with exactly this name, nothing against it")),
        Some(Match::Confident(c)) => (Confidence::Medium, check(Kind::Match, Outcome::Lowers, format!("One profile with this name, but: {}", c.reasons_against.join("; ")))),
        Some(Match::Check { candidates, .. }) => {
            let n = candidates.len();
            let why = if n > 1 { format!("{n} profiles with this name: pick one by hand") } else { "One profile with this name, with a conflict".to_string() };
            (Confidence::Low, check(Kind::Match, Outcome::Lowers, why))
        }
    }
}

/// A lifter's team's home state, for [`state_check_team`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TeamState<'a> {
    pub state: &'a str,
    /// Teammates (not counting the lifter) whose record is from it.
    pub teammates: usize,
}

pub fn state_check(record: &LifterRecord, meet_state: &str) -> Check {
    state_check_team(record, meet_state, None)
}

/// The STATE check with the team's home state (see the module docs).
pub fn state_check_team(record: &LifterRecord, meet_state: &str, team: Option<TeamState<'_>>) -> Check {
    let meet = meet_state.trim();
    let home = team.filter(|t| !t.state.trim().is_empty());
    match record.region.as_deref().map(str::trim).filter(|r| !r.is_empty()) {
        None => check(Kind::State, Outcome::Note, "No state on record"),
        Some(r) if !meet.is_empty() && r.eq_ignore_ascii_case(meet) => check(Kind::State, Outcome::Pass, format!("Record is from {r}, same as this meet")),
        Some(r) if home.is_some_and(|t| r.eq_ignore_ascii_case(t.state.trim())) => {
            let n = home.map_or(0, |t| t.teammates);
            check(Kind::State, Outcome::Pass, format!("Record is from {r}, like {n} {}", if n == 1 { "teammate" } else { "teammates" }))
        }
        Some(r) if meet.is_empty() => check(Kind::State, Outcome::Note, format!("Record is from {r}")),
        Some(r) => check(Kind::State, Outcome::Lowers, format!("Record is from {r}")),
    }
}

/// `d` moved back `years` years (29 February becomes 28 February).
fn years_before(d: Date, years: i32) -> Date {
    let (y, m, day) = d.ymd();
    Date::from_ymd(y - years, m, day).or_else(|| Date::from_ymd(y - years, m, day.saturating_sub(1))).unwrap_or(d)
}

pub fn recency_check(profile: &Profile, today: Date) -> Check {
    let Some(last) = profile.last_meet.as_ref().and_then(|m| Date::parse(&m.date)) else {
        return check(Kind::Recency, Outcome::Lowers, "No meet date on record");
    };
    let (y, _, _) = last.ymd();
    if last < years_before(today, RECENT_YEARS) {
        check(Kind::Recency, Outcome::Lowers, format!("No meet on record since {y}"))
    } else {
        check(Kind::Recency, Outcome::Pass, format!("Last meet on record in {y}"))
    }
}

/// The age band in a division's name: (lowest age, highest age or `None` for "50+").
pub fn age_band(division: &str) -> Option<(i32, Option<i32>)> {
    let chars: Vec<char> = division.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        if !chars[i].is_ascii_digit() || (i > 0 && (chars[i - 1].is_ascii_digit() || chars[i - 1] == '.')) {
            i += 1;
            continue;
        }
        let number = |from: usize| -> (Option<i32>, usize) {
            let mut j = from;
            while j < chars.len() && chars[j].is_ascii_digit() {
                j += 1;
            }
            let decimal = j < chars.len() && chars[j] == '.';
            let n = chars[from..j].iter().collect::<String>().parse::<i32>().ok().filter(|n| (10..=99).contains(n) && !decimal);
            (n, j)
        };
        let (a, mut j) = number(i);
        if let Some(a) = a {
            let mut k = j;
            while k < chars.len() && chars[k] == ' ' {
                k += 1;
            }
            if k < chars.len() && chars[k] == '+' {
                return Some((a, None));
            }
            if k < chars.len() && (chars[k] == '-' || chars[k] == '\u{2013}') {
                k += 1;
                while k < chars.len() && chars[k] == ' ' {
                    k += 1;
                }
                if k < chars.len() && chars[k].is_ascii_digit() {
                    let (b, end) = number(k);
                    if let Some(b) = b.filter(|b| *b >= a) {
                        return Some((a, Some(b)));
                    }
                    j = end;
                }
            }
        }
        i = j.max(i + 1);
    }
    None
}

/// Every date on record: the last meet's and each best's.
fn record_years(record: &LifterRecord) -> Vec<i32> {
    let mut dates: Vec<&str> = record.bests.iter().filter_map(|b| b.total_date.as_deref()).collect();
    dates.extend(record.last_meet.as_ref().and_then(|m| m.date.as_deref()));
    dates.into_iter().filter_map(Date::parse).map(|d| d.ymd().0).collect()
}

pub fn age_check(division: &str, record: &LifterRecord, today: Date) -> Check {
    let Some((lo, hi)) = age_band(division) else {
        return check(Kind::Age, Outcome::Note, "Division has no age band: not checked");
    };
    let band = match hi {
        Some(h) => format!("{lo} to {h}"),
        None => format!("{lo} or older"),
    };
    let Some(year) = record_years(record).into_iter().min() else {
        return check(Kind::Age, Outcome::Note, format!("No dates on record to check against the {band} division"));
    };
    let ago = today.ymd().0 - year;
    let (young, old) = (lo - ago, hi.map(|h| h - ago));
    if let Some(old) = old.filter(|o| *o < MIN_AGE) {
        let then = if old <= 0 { "was not yet born".to_string() } else { format!("would have been {} to {old}", young.max(0)) };
        return check(Kind::Age, Outcome::Impossible, format!("Record has a result from {year}, when a {band} year old today {then}"));
    }
    if young < MIN_AGE {
        return check(Kind::Age, Outcome::Lowers, format!("Record has a result from {year}, when a {band} year old today could have been {}", young.max(0)));
    }
    check(Kind::Age, Outcome::Pass, format!("Dates on record fit the {band} age division"))
}

pub fn fit_check(profile: &Profile, openers: [Option<f32>; 3]) -> Check {
    let mut compared = false;
    let mut bad = Vec::new();
    for (i, (name, opener)) in ["Squat", "Bench", "Deadlift"].iter().zip(openers).enumerate() {
        let best = [profile.best.squat, profile.best.bench, profile.best.dead][i].filter(|b| *b > 0.0);
        let (Some(best), Some(o)) = (best, opener.filter(|w| *w > 0.0)) else { continue };
        compared = true;
        if o > best * FIT_ABOVE || o < best * FIT_BELOW {
            bad.push(format!("{name} opener {} is {:.0}% of the best on record ({})", trim(o), (o / best * 100.0).round(), trim(best)));
        }
    }
    match (compared, bad.is_empty()) {
        (false, _) => check(Kind::Fit, Outcome::Note, "No openers to compare with the record yet"),
        (true, true) => check(Kind::Fit, Outcome::Pass, "Today's openers fit the record"),
        (true, false) => check(Kind::Fit, Outcome::Lowers, bad.join("; ")),
    }
}

fn trim(w: f32) -> String {
    let s = format!("{w:.2}");
    s.trim_end_matches('0').trim_end_matches('.').to_owned()
}

/// The confidence and every check (see the module docs). `m` is the saved match; `facts` is about
/// the profile being judged (for a check between candidates, the one shown).
pub fn assess(m: Option<&Match>, facts: &Facts<'_>) -> Assessment {
    let (base, first) = base(m);
    let mut checks = vec![first];
    if base == Confidence::None {
        return Assessment { confidence: base, base, checks };
    }
    let mut confirmed = false;
    if let Some(b) = facts.birth {
        checks.push(crate::confidence_age::age_today(b, facts.division, facts.today));
    }
    if let Some(r) = facts.record {
        // The registration row's state, when present, takes precedence (no team rule then).
        match facts.sheet_state.filter(|s| !s.trim().is_empty()) {
            Some(sheet) => checks.push(state_check(r, sheet)),
            None => checks.push(state_check_team(r, facts.meet_state, facts.team)),
        }
        if let Some(p) = facts.profile {
            checks.push(recency_check(p, facts.today));
        }
        match facts.birth {
            Some(b) => {
                checks.push(crate::confidence_age::age_on_record(b, r));
                if let Some(rows) = facts.meets {
                    let (c, ok) = crate::confidence_age::meet_history(b, rows);
                    checks.push(c);
                    confirmed |= ok;
                }
            }
            None => checks.push(age_check(facts.division, r, facts.today)),
        }
        if let Some((c, ok)) = facts.member.and_then(|m| crate::confidence_age::member(m, r.member_id.as_deref())) {
            checks.push(c);
            confirmed |= ok;
        }
    }
    if let Some(p) = facts.profile {
        checks.push(fit_check(p, facts.openers));
    }
    let mut confidence = base;
    for c in &checks[1..] {
        confidence = match c.outcome {
            Outcome::Impossible => confidence.min(Confidence::Low),
            Outcome::Lowers => confidence.min(Confidence::Medium),
            Outcome::Pass | Outcome::Note | Outcome::Warn => confidence,
        };
    }
    let ruled_out = checks.iter().any(|c| c.outcome == Outcome::Impossible);
    if confirmed && !ruled_out && facts.record.is_some() {
        confidence = Confidence::Confirmed;
    }
    if facts.record.is_none() {
        confidence = confidence.min(Confidence::Low);
        checks.push(check(Kind::Match, Outcome::Lowers, "The profile's facts are not in the saved lookup"));
    }
    Assessment { confidence, base, checks }
}
