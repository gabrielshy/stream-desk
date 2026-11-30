//! The checks that need the lifter's own data from a registration list ([`crate::registration`]),
//! used by [`crate::confidence::assess`] when a birth date (or year) is known. Pure.
//!
//! * AGE TODAY ([`age_today`]): the age on the meet day against the age band of the division the
//!   lifter is entered in ([`crate::confidence::age_band`]). A clash is a WARNING about the
//!   spreadsheet row or the roster ("Born 2001, entered in Teen II (16-17): check the row"); it
//!   never changes the match.
//! * AGE ON RECORD ([`age_on_record`]): every dated fact on the profile (the last meet's date and
//!   each best's date) gives the lifter's age then. Under [`MIN_AGE`] (12) at any of them is
//!   IMPOSSIBLE ("Would have been 8 at a 2019 result on this record"); 12 passes. This replaces
//!   the age-band version of the check when a birth date is known.
//! * AGE ON RECORD, full ([`meet_history`]), from saved `lifter_meets` rows. Each row's age, read
//!   defensively ([`row_ages`]): an explicit `age` number (23.5 reads as 23 to 24), else an age
//!   class (`age_class`, `ageclass`, `birth_year_class`, `birthyearclass`: "24-34", "40+"), else
//!   the numbers in the division text (as [`crate::confidence::age_band`]), else, when the
//!   division has no numbers, the words sub-junior (14 to 18), junior (19 to 23), teen (13 to
//!   19), master (40 or older); "open" and anything else say nothing. A row fits when the
//!   lifter's age at that meet is within ONE year either side of the row's ages; it cannot fit
//!   when it is off by MORE THAN TWO years, which is IMPOSSIBLE ("At a 2019 meet the result says
//!   20 to 23; born 2009, the lifter was 9 to 10"). When every row that says something fits and
//!   at least TWO say something, the match is CONFIRMED by birth date.
//! * MEMBER NUMBER ([`member`]): with a number on the sheet and one on the profile, equal (case
//!   and spaces ignored) confirms and different is IMPOSSIBLE. With only the sheet's: a note.
//!
//! Ages use the full birth date when known; a birth year alone allows both ages of that year.

use serde_json::Value;

use crate::confidence::{Check, Kind, Outcome, age_band};
use crate::date::Date;
use crate::registration::Birth;
use crate::types::LifterRecord;

/// Nobody on record is younger than this.
pub const MIN_AGE: i32 = 12;
/// A meet result fits within this many years either side.
pub const FIT_YEARS: i32 = 1;
/// A meet result cannot fit when it is off by more than this many years.
pub const OFF_YEARS: i32 = 2;
/// Meet results that must say something about age for a confirmation.
pub const CONFIRM_RESULTS: usize = 2;

fn check(kind: Kind, outcome: Outcome, reason: impl Into<String>) -> Check {
    Check { kind, outcome, reason: reason.into() }
}

fn ages_text((a, b): (i32, i32)) -> String {
    if a == b { format!("{a}") } else { format!("{a} to {b}") }
}

pub fn age_today(birth: Birth, division: &str, meet: Date) -> Check {
    let (young, old) = birth.age_on(meet);
    let Some((lo, hi)) = age_band(division) else {
        return check(Kind::Age, Outcome::Note, format!("Born {}, {} on the meet day", birth.year(), ages_text((young, old))));
    };
    let fits = old >= lo && hi.is_none_or(|h| young <= h);
    if fits {
        check(Kind::Age, Outcome::Pass, format!("Born {}, {} on the meet day: fits {}", birth.year(), ages_text((young, old)), division.trim()))
    } else {
        check(Kind::Age, Outcome::Warn, format!("Born {}, entered in {}: check the row", birth.year(), division.trim()))
    }
}

/// Every dated fact on the record.
fn dates(record: &LifterRecord) -> Vec<Date> {
    let mut v: Vec<&str> = record.bests.iter().filter_map(|b| b.total_date.as_deref()).collect();
    v.extend(record.last_meet.as_ref().and_then(|m| m.date.as_deref()));
    v.into_iter().filter_map(Date::parse).collect()
}

pub fn age_on_record(birth: Birth, record: &LifterRecord) -> Check {
    let Some(earliest) = dates(record).into_iter().min() else {
        return check(Kind::Age, Outcome::Note, "No dates on record to check the age against");
    };
    let (_, old) = birth.age_on(earliest);
    if old < MIN_AGE {
        let y = earliest.ymd().0;
        let then = if old < 0 { "not yet born".to_string() } else { format!("{old}") };
        return check(Kind::Age, Outcome::Impossible, format!("Would have been {then} at a {y} result on this record"));
    }
    check(Kind::Age, Outcome::Pass, format!("Old enough at every result on record (born {})", birth.year()))
}

fn number(v: &Value) -> Option<f64> {
    v.as_f64().or_else(|| v.as_str().and_then(|s| s.trim().parse().ok()))
}

/// The ages one `lifter_meets` row says, if any (see the module docs).
pub fn row_ages(row: &Value) -> Option<(i32, i32)> {
    let get = |keys: &[&str]| keys.iter().find_map(|k| row.get(*k).filter(|v| !v.is_null()));
    if let Some(a) = get(&["age", "age_years"]).and_then(number).filter(|a| *a > 0.0 && *a < 120.0) {
        return Some((a.floor() as i32, a.ceil() as i32));
    }
    if let Some(class) = get(&["age_class", "ageclass", "birth_year_class", "birthyearclass"]).and_then(Value::as_str)
        && let Some((lo, hi)) = age_band(class)
    {
        return Some((lo, hi.unwrap_or(120)));
    }
    let division = get(&["division", "division_name"]).and_then(Value::as_str)?;
    if let Some((lo, hi)) = age_band(division) {
        return Some((lo, hi.unwrap_or(120)));
    }
    if division.chars().any(|c| c.is_ascii_digit()) {
        return None;
    }
    let d = division.to_ascii_lowercase();
    if d.contains("sub-junior") || d.contains("subjunior") || d.contains("sub junior") {
        Some((14, 18))
    } else if d.contains("junior") {
        Some((19, 23))
    } else if d.contains("teen") {
        Some((13, 19))
    } else if d.contains("master") {
        Some((40, 120))
    } else {
        None
    }
}

/// The meet-history check, and whether it confirms the match.
pub fn meet_history(birth: Birth, rows: &[Value]) -> (Check, bool) {
    let mut fit = 0usize;
    let mut said = 0usize;
    for r in rows {
        let Some(date) = r.get("date").and_then(Value::as_str).and_then(Date::parse) else { continue };
        let Some((lo, hi)) = row_ages(r) else { continue };
        said += 1;
        let (young, old) = birth.age_on(date);
        if old < lo - OFF_YEARS || young > hi + OFF_YEARS {
            let y = date.ymd().0;
            let says = if hi >= 120 { format!("{lo} or older") } else { ages_text((lo, hi)) };
            let reason = format!("At a {y} meet the result says {says}; born {}, the lifter was {}", birth.year(), ages_text((young, old)));
            return (check(Kind::Age, Outcome::Impossible, reason), false);
        }
        if old >= lo - FIT_YEARS && young <= hi + FIT_YEARS {
            fit += 1;
        }
    }
    match said {
        0 => (check(Kind::Age, Outcome::Note, "No meet result on record says an age"), false),
        n if fit == n && n >= CONFIRM_RESULTS => (check(Kind::Age, Outcome::Pass, format!("Confirmed by birth date: all {n} meet results that give an age fit")), true),
        n if fit == n => (check(Kind::Age, Outcome::Note, format!("{n} meet result gives an age and it fits; {CONFIRM_RESULTS} are needed to confirm")), false),
        n => (check(Kind::Age, Outcome::Note, format!("{fit} of {n} meet results that give an age fit; not confirmed")), false),
    }
}

/// The member number check, and whether it confirms the match.
pub fn member(on_sheet: &str, on_record: Option<&str>) -> Option<(Check, bool)> {
    let clean = |s: &str| s.chars().filter(|c| !c.is_whitespace()).collect::<String>().to_ascii_lowercase();
    let sheet = clean(on_sheet);
    if sheet.is_empty() {
        return None;
    }
    Some(match on_record.map(clean).filter(|r| !r.is_empty()) {
        None => (check(Kind::Member, Outcome::Note, "Member number on file; the archive has none to compare"), false),
        Some(r) if r == sheet => (check(Kind::Member, Outcome::Pass, "Member number matches the archive's"), true),
        Some(_) => (check(Kind::Member, Outcome::Impossible, "Member number differs from the archive's"), false),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn born(y: i32, m: u32, d: u32) -> Birth {
        Birth::Day(Date::from_ymd(y, m, d).unwrap())
    }

    #[test]
    fn rows_say_ages_defensively() {
        assert_eq!(row_ages(&json!({"age": 23.5})), Some((23, 24)));
        assert_eq!(row_ages(&json!({"age": "31"})), Some((31, 31)));
        assert_eq!(row_ages(&json!({"age": null, "age_class": "24-34"})), Some((24, 34)));
        assert_eq!(row_ages(&json!({"birthyearclass": "40+"})), Some((40, 120)));
        assert_eq!(row_ages(&json!({"division": "Teen 2 (16-17)"})), Some((16, 17)));
        assert_eq!(row_ages(&json!({"division": "Juniors"})), Some((19, 23)));
        assert_eq!(row_ages(&json!({"division": "Sub-Juniors"})), Some((14, 18)));
        assert_eq!(row_ages(&json!({"division": "Open"})), None, "open tells nothing");
        assert_eq!(row_ages(&json!({"division": "MR-O"})), None);
        assert_eq!(row_ages(&json!({"division": "Junior 74"})), None, "numbers but no band");
    }

    #[test]
    fn eleven_is_impossible_and_twelve_is_not() {
        let r = |d: &str| LifterRecord { last_meet: Some(crate::types::MeetRef { date: Some(d.into()), ..Default::default() }), ..LifterRecord::default() };
        let b = born(2010, 6, 1);
        let c = age_on_record(b, &r("2022-05-31"));
        assert_eq!((c.outcome, c.reason.as_str()), (Outcome::Impossible, "Would have been 11 at a 2022 result on this record"));
        assert_eq!(age_on_record(b, &r("2022-06-01")).outcome, Outcome::Pass);
        assert_eq!(age_on_record(Birth::Year(2010), &r("2021-12-31")).outcome, Outcome::Impossible, "a year only: at most 11");
        assert_eq!(age_on_record(Birth::Year(2010), &r("2022-01-01")).outcome, Outcome::Pass, "could be 12");
    }

    #[test]
    fn meet_history_confirms_with_two_fitting_results_and_one_impossible_rules_out() {
        let b = born(2000, 3, 1);
        let at = |date: &str, age: f64| json!({"date": date, "age": age});
        let (c, ok) = meet_history(b, &[at("2020-05-01", 20.0), at("2023-05-01", 24.0), json!({"date": "2024-01-01", "division": "Open"})]);
        assert!(ok, "{}", c.reason);
        assert_eq!(c.reason, "Confirmed by birth date: all 2 meet results that give an age fit");
        // One year either side still fits; two years is neither; three is impossible.
        assert!(meet_history(b, &[at("2020-05-01", 21.0), at("2021-05-01", 20.0)]).1, "one year either side");
        let (c, ok) = meet_history(b, &[at("2020-05-01", 22.0), at("2021-05-01", 21.0)]);
        assert!(!ok && c.outcome == Outcome::Note, "off by two: not confirmed, not ruled out");
        let (c, _) = meet_history(b, &[at("2020-05-01", 23.0)]);
        assert_eq!(c.outcome, Outcome::Impossible);
        assert_eq!(c.reason, "At a 2020 meet the result says 23; born 2000, the lifter was 20");
        // One result alone does not confirm; results that say nothing are ignored.
        let (c, ok) = meet_history(b, &[at("2020-05-01", 20.0), json!({"date": "2021-01-01", "division": "Open"})]);
        assert!(!ok && c.reason.contains("2 are needed"), "{}", c.reason);
        // An age class.
        assert!(meet_history(born(2009, 1, 1), &[json!({"date": "2024-06-01", "age_class": "13-15"}), json!({"date": "2025-06-01", "division": "Teen II (16-17)"})]).1);
    }

    #[test]
    fn age_today_warns_and_never_rules_out() {
        let meet = Date::from_ymd(2026, 12, 19).unwrap();
        let c = age_today(born(2001, 2, 2), "Teen II (16-17)", meet);
        assert_eq!((c.outcome, c.reason.as_str()), (Outcome::Warn, "Born 2001, entered in Teen II (16-17): check the row"));
        assert_eq!(age_today(born(2009, 12, 20), "Teen II (16-17)", meet).outcome, Outcome::Pass, "17 on the day");
        assert_eq!(age_today(born(2009, 12, 20), "Open", meet).outcome, Outcome::Note);
    }

    #[test]
    fn member_numbers() {
        assert_eq!(member("", Some("X1")), None);
        assert_eq!(member("AB 123", None).map(|c| c.0.reason), Some("Member number on file; the archive has none to compare".into()));
        assert!(member("ab123", Some("AB 123")).is_some_and(|c| c.1));
        assert_eq!(member("ab123", Some("AB 124")).map(|c| c.0.outcome), Some(Outcome::Impossible));
    }
}
