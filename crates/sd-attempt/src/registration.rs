//! A meet's registration list (from the meet director) read into [`Registrant`]s: names, birth
//! dates and what else the sheet has. Pure: the caller reads the file ([`crate::table`]) and
//! keeps the result. Birth dates are personal data, some of minors: nothing here logs, and
//! [`Registrant`]'s `Debug` leaves the birth date out.
//!
//! # Columns, found by header (case, spaces, `_`, `.`, `#` and `:` ignored; first match wins)
//! * name: "Name", "Lifter", "Full name", "Lifter name", "Athlete", "Last, First"; or "First
//!   name" (also "First", "Given name") with "Last name" (also "Last", "Surname", "Family name").
//! * birth date: "DOB", "Date of birth", "Birthdate", "Birth date", "Birthday"; or a birth year
//!   only: "YOB", "Birth year", "Year of birth".
//! * optional: sex ("Sex", "Gender"), state ("State", "Province", "Region"), team ("Team",
//!   "Club", "School"), weight class ("Weight class", "Class", "Weight"), division
//!   ("Division"), member number ("Member #", "Membership", "Membership number", "Member
//!   number", "Member ID", "USAPL #", and any "<federation> #").
//!
//! # Dates ([`parse_birth`])
//! ISO `yyyy-mm-dd` (also with `/`), `M/D/YYYY` or `D/M/YYYY` (separators `/`, `-` or `.`), two-
//! digit years (pivot: a year above this year's last two digits is 19yy, else 20yy), text months
//! ("12 Mar 2008", "March 12, 2008", "12-Mar-08"), and Excel serial day numbers (2 to 80000; a
//! four-digit number 1900 to 2100 in a date column is a year). The order of `a/b/yyyy` comes from
//! the data ([`order_of`]): a first part above 12 settles D/M, a second part above 12 settles M/D;
//! with nothing settled it is M/D and the preview says so. A row whose date contradicts the
//! settled order, a birth date after the meet date, or an age on the meet date under [`MIN_AGE`]
//! (8) or over [`MAX_AGE`] (100) is rejected for that row with a reason.

use std::fmt;

use crate::date::Date;

pub const MIN_AGE: i32 = 8;
pub const MAX_AGE: i32 = 100;

/// A birth date, or only the year.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Birth {
    Day(Date),
    Year(i32),
}

impl Birth {
    pub fn year(self) -> i32 {
        match self {
            Birth::Day(d) => d.ymd().0,
            Birth::Year(y) => y,
        }
    }

    /// The age on `day`: (youngest, oldest) possible (the same with a full date).
    pub fn age_on(self, day: Date) -> (i32, i32) {
        match self {
            Birth::Day(b) => {
                let (by, bm, bd) = b.ymd();
                let (y, m, d) = day.ymd();
                let a = y - by - i32::from((m, d) < (bm, bd));
                (a, a)
            }
            Birth::Year(by) => {
                let y = day.ymd().0;
                (y - by - 1, y - by)
            }
        }
    }
}

impl fmt::Debug for Birth {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Birth(***)")
    }
}

/// One row of the list.
#[derive(Clone, PartialEq, Eq, Default)]
pub struct Registrant {
    pub row: usize,
    pub name: String,
    pub birth: Option<Birth>,
    pub sex: String,
    pub state: String,
    pub team: String,
    pub class: String,
    pub division: String,
    pub member: String,
}

impl fmt::Debug for Registrant {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Registrant").field("row", &self.row).field("name", &self.name).finish_non_exhaustive()
    }
}

/// Which column holds what (0-based).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Columns {
    pub name: Option<usize>,
    pub first: Option<usize>,
    pub last: Option<usize>,
    pub birth: Option<usize>,
    pub year: Option<usize>,
    pub sex: Option<usize>,
    pub state: Option<usize>,
    pub team: Option<usize>,
    pub class: Option<usize>,
    pub division: Option<usize>,
    pub member: Option<usize>,
}

fn norm(h: &str) -> String {
    h.trim().to_ascii_lowercase().chars().filter(|c| !matches!(c, ' ' | '_' | '.' | '#' | ':' | '-')).collect()
}

/// The columns of a header row (see the module docs).
pub fn columns(header: &[String]) -> Columns {
    let mut c = Columns::default();
    for (i, h) in header.iter().enumerate() {
        let n = norm(h);
        let slot = match n.as_str() {
            "name" | "lifter" | "fullname" | "liftername" | "athlete" | "athletename" | "last,first" | "lastfirst" | "lastname,firstname" => &mut c.name,
            "firstname" | "first" | "givenname" => &mut c.first,
            "lastname" | "last" | "surname" | "familyname" => &mut c.last,
            "dob" | "dateofbirth" | "birthdate" | "birthday" => &mut c.birth,
            "yob" | "birthyear" | "yearofbirth" => &mut c.year,
            "sex" | "gender" => &mut c.sex,
            "state" | "province" | "region" => &mut c.state,
            "team" | "club" | "school" => &mut c.team,
            "weightclass" | "class" | "weight" => &mut c.class,
            "division" => &mut c.division,
            "member" | "membership" | "membershipnumber" | "membernumber" | "memberid" | "membershipid" => &mut c.member,
            _ if h.contains('#') && n.len() <= 8 => &mut c.member,
            _ => continue,
        };
        slot.get_or_insert(i);
    }
    c
}

/// The order of `a/b/yyyy` dates.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Order {
    MonthFirst,
    DayFirst,
}

/// The two leading numbers of an `a/b/yyyy` date.
fn leading(v: &str) -> Option<(u32, u32)> {
    let parts: Vec<&str> = v.trim().split(['/', '-', '.']).collect();
    if parts.len() != 3 || parts[0].len() > 2 {
        return None;
    }
    Some((parts[0].trim().parse().ok()?, parts[1].trim().parse().ok()?))
}

/// The order the column's values settle, and whether any value settled it (else M/D).
pub fn order_of<'a>(values: impl IntoIterator<Item = &'a str>) -> (Order, bool) {
    for v in values {
        match leading(v) {
            Some((a, _)) if a > 12 => return (Order::DayFirst, true),
            Some((_, b)) if b > 12 => return (Order::MonthFirst, true),
            _ => {}
        }
    }
    (Order::MonthFirst, false)
}

const MONTHS: [&str; 12] = ["jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec"];

fn month_word(w: &str) -> Option<u32> {
    let w = w.trim().trim_end_matches('.').to_ascii_lowercase();
    (w.len() >= 3).then(|| MONTHS.iter().position(|m| w.starts_with(m))).flatten().map(|i| i as u32 + 1)
}

/// A two-digit year for a birth date (see the module docs).
fn full_year(y: i32, today: Date) -> i32 {
    if y >= 100 {
        return y;
    }
    let now = today.ymd().0 % 100;
    if y > now { 1900 + y } else { 2000 + y }
}

/// One birth date or year (see the module docs). `today` is for two-digit years.
pub fn parse_birth(v: &str, order: Order, year_only: bool, today: Date) -> Result<Birth, String> {
    let v = v.trim();
    let bad = || format!("\"{v}\" is not a date");
    if v.is_empty() {
        return Err("no birth date".into());
    }
    if let Ok(n) = v.parse::<f64>() {
        let whole = n.trunc() as i64;
        if year_only || (1900..=2100).contains(&whole) && n.fract() == 0.0 {
            return Ok(Birth::Year(i32::try_from(whole).map_err(|_| bad())?));
        }
        // Excel serial: day 25569 is 1970-01-01 (Excel's 1900 leap-year bug included).
        if (2.0..80000.0).contains(&n) {
            return Ok(Birth::Day(Date(i32::try_from(whole - 25569).map_err(|_| bad())?)));
        }
        return Err(bad());
    }
    if year_only {
        return Err(format!("\"{v}\" is not a year"));
    }
    let iso = v.len() == 10 && matches!(v.as_bytes().get(4), Some(b'-' | b'/'));
    if iso && let Some(d) = Date::parse(&v.replace('/', "-")) {
        return Ok(Birth::Day(d));
    }
    let words: Vec<&str> = v.split([' ', ',', '-', '/', '.']).filter(|w| !w.is_empty()).collect();
    if words.len() == 3 {
        let num = |w: &str| w.parse::<i32>().ok();
        let (d, m, y) = if let Some(m) = month_word(words[0]) {
            (num(words[1]), Some(m), num(words[2]))
        } else if let Some(m) = month_word(words[1]) {
            (num(words[0]), Some(m), num(words[2]))
        } else {
            let (a, b, y) = (num(words[0]), num(words[1]), num(words[2]));
            match order {
                Order::MonthFirst => (b, a.and_then(|a| u32::try_from(a).ok()), y),
                Order::DayFirst => (a, b.and_then(|b| u32::try_from(b).ok()), y),
            }
        };
        if let (Some(d), Some(m), Some(y)) = (d, m, y)
            && let Some(date) = Date::from_ymd(full_year(y, today), m, u32::try_from(d).unwrap_or(0))
        {
            return Ok(Birth::Day(date));
        }
    }
    Err(bad())
}

/// The ages a birth allows on the meet date, or why the row is rejected.
pub fn check_age(birth: Birth, meet: Date) -> Result<(), String> {
    if let Birth::Day(d) = birth
        && d > meet
    {
        return Err("the birth date is after the meet date".into());
    }
    if birth.year() > meet.ymd().0 {
        return Err("the birth year is after the meet date".into());
    }
    let (young, old) = birth.age_on(meet);
    if old < MIN_AGE {
        return Err(format!("an age of {old} on the meet date is under {MIN_AGE}"));
    }
    if young > MAX_AGE {
        return Err(format!("an age of {young} on the meet date is over {MAX_AGE}"));
    }
    Ok(())
}

/// What one row became.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Row {
    Ok(Registrant),
    /// (row number, the name if any, the reason).
    Rejected(usize, String, String),
}

/// Every data row of `rows` (the first is the header) with `cols` and `order`.
pub fn read_rows(rows: &[Vec<String>], cols: &Columns, order: Order, settled: bool, meet: Date) -> Vec<Row> {
    let cell = |r: &[String], i: Option<usize>| i.and_then(|i| r.get(i)).map_or("", |s| s.trim()).to_owned();
    let mut out = Vec::new();
    for (k, r) in rows.iter().enumerate().skip(1) {
        let n = k + 1;
        let name = match (cols.name, cols.first, cols.last) {
            (Some(i), _, _) => cell(r, Some(i)),
            (None, f, l) => [cell(r, f), cell(r, l)].iter().filter(|s| !s.is_empty()).cloned().collect::<Vec<_>>().join(" "),
        };
        if name.is_empty() {
            out.push(Row::Rejected(n, String::new(), "no name".into()));
            continue;
        }
        let (raw, year_only) = match (cols.birth, cols.year) {
            (Some(i), _) => (cell(r, Some(i)), false),
            (None, Some(i)) => (cell(r, Some(i)), true),
            (None, None) => (String::new(), false),
        };
        let birth = if raw.is_empty() {
            None
        } else {
            if settled && let Some((a, b)) = leading(&raw) {
                let contradicts = match order {
                    Order::MonthFirst => a > 12,
                    Order::DayFirst => b > 12,
                };
                if contradicts {
                    out.push(Row::Rejected(n, name, format!("\"{raw}\" does not fit the date order of the other rows")));
                    continue;
                }
            }
            match parse_birth(&raw, order, year_only, meet).and_then(|b| check_age(b, meet).map(|()| b)) {
                Ok(b) => Some(b),
                Err(why) => {
                    out.push(Row::Rejected(n, name, why));
                    continue;
                }
            }
        };
        out.push(Row::Ok(Registrant {
            row: n,
            name,
            birth,
            sex: cell(r, cols.sex),
            state: cell(r, cols.state),
            team: cell(r, cols.team),
            class: cell(r, cols.class),
            division: cell(r, cols.division),
            member: cell(r, cols.member),
        }));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn today() -> Date {
        Date::from_ymd(2026, 12, 19).unwrap()
    }

    fn day(s: &str, o: Order) -> String {
        match parse_birth(s, o, false, today()) {
            Ok(Birth::Day(d)) => {
                let (y, m, dd) = d.ymd();
                format!("{y:04}-{m:02}-{dd:02}")
            }
            Ok(Birth::Year(y)) => format!("year {y}"),
            Err(e) => e,
        }
    }

    #[test]
    fn date_formats() {
        let m = Order::MonthFirst;
        assert_eq!(day("2008-03-12", m), "2008-03-12");
        assert_eq!(day("2008/03/12", m), "2008-03-12");
        assert_eq!(day("3/12/2008", m), "2008-03-12");
        assert_eq!(day("3/12/2008", Order::DayFirst), "2008-12-03");
        assert_eq!(day("12.03.2008", Order::DayFirst), "2008-03-12");
        assert_eq!(day("3/12/08", m), "2008-03-12");
        assert_eq!(day("3/12/61", m), "1961-03-12");
        assert_eq!(day("12 Mar 2008", m), "2008-03-12");
        assert_eq!(day("March 12, 2008", m), "2008-03-12");
        assert_eq!(day("12-Mar-08", m), "2008-03-12");
        assert_eq!(day("39519", m), "2008-03-12", "Excel serial");
        assert_eq!(day("39519.0", m), "2008-03-12");
        assert_eq!(day("2008", m), "year 2008");
        assert_eq!(day("2/30/2008", m), "\"2/30/2008\" is not a date");
        assert_eq!(day("soon", m), "\"soon\" is not a date");
    }

    #[test]
    fn the_order_comes_from_the_data() {
        assert_eq!(order_of(["3/4/2008", "25/4/2009"]), (Order::DayFirst, true));
        assert_eq!(order_of(["3/4/2008", "4/25/2009"]), (Order::MonthFirst, true));
        assert_eq!(order_of(["3/4/2008", "2008-05-01"]), (Order::MonthFirst, false));
    }

    #[test]
    fn ages_on_the_meet_date() {
        let b = |s: &str| parse_birth(s, Order::MonthFirst, false, today()).unwrap();
        assert_eq!(b("2008-12-19").age_on(today()), (18, 18));
        assert_eq!(b("2008-12-20").age_on(today()), (17, 17));
        assert_eq!(Birth::Year(2008).age_on(today()), (17, 18));
        assert!(check_age(b("2027-01-01"), today()).unwrap_err().contains("after the meet date"));
        assert!(check_age(b("2019-01-01"), today()).unwrap_err().contains("under 8"));
        assert!(check_age(b("2018-12-19"), today()).is_ok(), "exactly 8");
        assert!(check_age(b("1926-12-19"), today()).is_ok(), "exactly 100");
        assert!(check_age(b("1926-12-18"), today()).is_ok(), "100, the day after the birthday");
        assert!(check_age(b("1925-12-19"), today()).unwrap_err().contains("over 100"));
    }

    #[test]
    fn headers() {
        let h = |v: &[&str]| columns(&v.iter().map(|s| s.to_string()).collect::<Vec<_>>());
        let c = h(&["Lifter", "D.O.B.", "Gender", "State", "Team", "Weight Class", "Division", "USAPL #"]);
        assert_eq!((c.name, c.birth, c.sex, c.state, c.team, c.class, c.division, c.member), (Some(0), Some(1), Some(2), Some(3), Some(4), Some(5), Some(6), Some(7)));
        let c = h(&["First name", "Last name", "YOB", "Member ID"]);
        assert_eq!((c.first, c.last, c.year, c.member, c.name), (Some(0), Some(1), Some(2), Some(3), None));
        let c = h(&["Last, First", "Date of birth", "Notes"]);
        assert_eq!((c.name, c.birth), (Some(0), Some(1)));
        for b in ["DOB", "Birthdate", "Birth date", "Birthday"] {
            assert_eq!(h(&["Name", b]).birth, Some(1), "{b}");
        }
        assert_eq!(h(&["Full name", "Birth year", "Membership"]).year, Some(1));
    }

    #[test]
    fn debug_never_shows_a_birth_date() {
        let r = Registrant { name: "Wren Halvorsen".into(), birth: Some(Birth::Day(Date::from_ymd(2009, 4, 7).unwrap())), ..Registrant::default() };
        let d = format!("{r:?} {:?}", r.birth);
        assert!(!d.contains("2009") && !d.contains("04-07"), "{d}");
    }
}
