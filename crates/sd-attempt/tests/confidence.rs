//! Every confidence rule on hand-built profiles, with each threshold's boundary. Invented names.

use sd_attempt::confidence::{Confidence, Facts, Kind, Outcome, age_band, age_check, assess, base, fit_check, recency_check, state_check};
use sd_attempt::matching::{Candidate, Conflict};
use sd_attempt::{Best, Date, EquipmentBests, LastMeet, LifterRecord, Match, MeetRef, Profile, Units};

fn today() -> Date {
    Date::from_ymd(2026, 11, 21).unwrap()
}

fn record(region: Option<&str>, last: Option<&str>, best_dates: &[&str]) -> LifterRecord {
    LifterRecord {
        name: "Wren Halvorsen".into(),
        slug: "wren-halvorsen".into(),
        region: region.map(str::to_owned),
        last_meet: last.map(|d| MeetRef { date: Some(d.into()), ..MeetRef::default() }),
        bests: best_dates.iter().map(|d| EquipmentBests { equipment: "Raw".into(), total_date: Some((*d).into()), ..EquipmentBests::default() }).collect(),
        ..LifterRecord::default()
    }
}

fn profile(last: Option<&str>, best: [Option<f32>; 3]) -> Profile {
    Profile {
        source: "attempt".into(),
        meets: 3,
        last_meet: last.map(|d| LastMeet { date: d.into(), name: "Invented Open".into() }),
        best: Best { squat: best[0], bench: best[1], dead: best[2], total: None },
        units: Units::Kg,
        ..Profile::default()
    }
}

fn cand(against: &[&str]) -> Candidate {
    Candidate {
        slug: "wren-halvorsen".into(),
        name: "Wren Halvorsen".into(),
        reasons_against: against.iter().map(|s| s.to_string()).collect(),
        conflict: Conflict::None,
        ..Candidate::default()
    }
}

#[test]
fn the_matcher_sets_the_start_and_only_a_clean_single_match_is_high() {
    assert_eq!(base(None).0, Confidence::None);
    assert_eq!(base(Some(&Match::None { searched: true })).0, Confidence::None);
    assert_eq!(base(Some(&Match::Confident(cand(&[])))).0, Confidence::High);
    let (c, why) = base(Some(&Match::Confident(cand(&["Last meet 2019-04-06, more than 6 years ago"]))));
    assert_eq!(c, Confidence::Medium);
    assert!(why.reason.contains("more than 6 years ago"));
    let two = Match::Check { candidates: vec![cand(&[]), cand(&[])], unchecked: 0 };
    assert_eq!(base(Some(&two)).0, Confidence::Low);
    assert_eq!(base(Some(&two)).1.reason, "2 profiles with this name: pick one by hand");
}

#[test]
fn state() {
    let c = state_check(&record(Some("TX"), None, &[]), "tx");
    assert_eq!((c.outcome, c.reason.as_str()), (Outcome::Pass, "Record is from TX, same as this meet"));
    let c = state_check(&record(Some("OH"), None, &[]), "TX");
    assert_eq!((c.outcome, c.reason.as_str()), (Outcome::Lowers, "Record is from OH"));
    assert_eq!(state_check(&record(None, None, &[]), "TX").outcome, Outcome::Note);
    assert_eq!(state_check(&record(Some("OH"), None, &[]), " ").outcome, Outcome::Note);
}

#[test]
fn recency_boundary_is_four_years_to_the_day() {
    assert_eq!(recency_check(&profile(Some("2022-11-21"), [None; 3]), today()).outcome, Outcome::Pass, "exactly 4 years");
    let c = recency_check(&profile(Some("2022-11-20"), [None; 3]), today());
    assert_eq!((c.outcome, c.reason.as_str()), (Outcome::Lowers, "No meet on record since 2022"));
    assert_eq!(recency_check(&profile(None, [None; 3]), today()).outcome, Outcome::Lowers);
    // 29 February four years back.
    let leap = Date::from_ymd(2028, 2, 29).unwrap();
    assert_eq!(recency_check(&profile(Some("2024-02-29"), [None; 3]), leap).outcome, Outcome::Pass);
    assert_eq!(recency_check(&profile(Some("2024-02-28"), [None; 3]), leap).outcome, Outcome::Lowers);
}

#[test]
fn age_bands_are_read_from_the_name() {
    assert_eq!(age_band("Teen I (14-15)"), Some((14, Some(15))));
    assert_eq!(age_band("Women's Raw Teen II (16-17)"), Some((16, Some(17))));
    assert_eq!(age_band("Junior (20 \u{2013} 23)"), Some((20, Some(23))));
    assert_eq!(age_band("Masters 1 (40-49)"), Some((40, Some(49))));
    assert_eq!(age_band("Master 70+"), Some((70, None)));
    for none in ["Men's Raw Open", "Open 82.5-90", "Collegiate", "Teen 1", "Sub 5-9", "", "Raw 2026"] {
        assert_eq!(age_band(none), None, "{none}");
    }
}

#[test]
fn an_age_division_makes_an_old_record_impossible() {
    let r = record(Some("TX"), Some("2024-05-01"), &["2019-03-02"]);
    let c = age_check("Teen I (14-15)", &r, today());
    assert_eq!(c.outcome, Outcome::Impossible);
    assert_eq!(c.reason, "Record has a result from 2019, when a 14 to 15 year old today would have been 7 to 8");
    // Boundary: the oldest possible age then is exactly 12: possible, but the youngest is 11.
    let r = record(None, Some("2023-01-01"), &[]);
    let c = age_check("Teen I (14-15)", &r, today());
    assert_eq!((c.outcome, c.reason.as_str()), (Outcome::Lowers, "Record has a result from 2023, when a 14 to 15 year old today could have been 11"));
    // One year later both ages are 12 or more: passes.
    let c = age_check("Teen I (14-15)", &record(None, Some("2024-01-01"), &[]), today());
    assert_eq!(c.outcome, Outcome::Pass);
    // Not born yet.
    let c = age_check("Teen I (14-15)", &record(None, Some("2005-01-01"), &[]), today());
    assert!(c.reason.ends_with("was not yet born"), "{}", c.reason);
    // No band, an open band, no dates.
    assert_eq!(age_check("Men's Raw Open", &r, today()).reason, "Division has no age band: not checked");
    assert_eq!(age_check("Master 50+", &record(None, Some("1990-01-01"), &[]), today()).outcome, Outcome::Pass);
    assert_eq!(age_check("Teen I (14-15)", &record(None, None, &[]), today()).outcome, Outcome::Note);
}

#[test]
fn fit_boundaries_are_125_and_50_percent() {
    let p = profile(None, [Some(200.0), Some(100.0), None]);
    assert_eq!(fit_check(&p, [Some(250.0), Some(50.0), Some(300.0)]).outcome, Outcome::Pass, "exactly 125% and 50%; no deadlift best");
    let c = fit_check(&p, [Some(252.5), None, None]);
    assert_eq!((c.outcome, c.reason.as_str()), (Outcome::Lowers, "Squat opener 252.5 is 126% of the best on record (200)"));
    assert_eq!(fit_check(&p, [None, Some(47.5), None]).outcome, Outcome::Lowers);
    assert_eq!(fit_check(&p, [None, None, Some(300.0)]).outcome, Outcome::Note);
}

fn facts<'a>(r: &'a LifterRecord, p: &'a Profile, division: &'a str) -> Facts<'a> {
    Facts { record: Some(r), profile: Some(p), division, openers: [Some(180.0), None, None], meet_state: "TX", team: None, today: today(), birth: None, sheet_state: None, member: None, meets: None }
}

#[test]
fn checks_lower_and_never_raise() {
    let clean = Match::Confident(cand(&[]));
    let (r, p) = (record(Some("TX"), Some("2026-03-14"), &[]), profile(Some("2026-03-14"), [Some(200.0), None, None]));
    let a = assess(Some(&clean), &facts(&r, &p, "Men's Raw Open"));
    assert_eq!(a.confidence, Confidence::High);
    assert_eq!(a.checks.iter().map(|c| c.kind).collect::<Vec<_>>(), [Kind::Match, Kind::State, Kind::Recency, Kind::Age, Kind::Fit]);
    // One lowering check: medium.
    let oh = record(Some("OH"), Some("2026-03-14"), &[]);
    assert_eq!(assess(Some(&clean), &facts(&oh, &p, "Men's Raw Open")).confidence, Confidence::Medium);
    // Impossible: low, even from high.
    let old = record(Some("TX"), Some("2019-03-14"), &[]);
    let pold = profile(Some("2019-03-14"), [Some(200.0), None, None]);
    let a = assess(Some(&clean), &facts(&old, &pold, "Teen I (14-15)"));
    assert_eq!(a.confidence, Confidence::Low);
    assert!(a.checks.iter().any(|c| c.outcome == Outcome::Impossible));
    // A check between candidates stays low when everything passes.
    let two = Match::Check { candidates: vec![cand(&[]), cand(&[])], unchecked: 0 };
    assert_eq!(assess(Some(&two), &facts(&r, &p, "Men's Raw Open")).confidence, Confidence::Low);
    // Not found: none, no checks.
    let none = assess(Some(&Match::None { searched: true }), &facts(&r, &p, ""));
    assert_eq!((none.confidence, none.checks.len()), (Confidence::None, 1));
    // A match whose facts are missing cannot be more than low.
    let missing = Facts { record: None, profile: None, ..facts(&r, &p, "") };
    assert_eq!(assess(Some(&clean), &missing).confidence, Confidence::Low);
}

#[test]
fn a_record_from_the_teams_home_state_passes() {
    use sd_attempt::confidence::{TeamState, state_check_team};
    let la = record(Some("LA"), None, &[]);
    let home = Some(TeamState { state: "la", teammates: 15 });
    let c = state_check_team(&la, "TX", home);
    assert_eq!((c.outcome, c.reason.as_str()), (Outcome::Pass, "Record is from LA, like 15 teammates"));
    assert_eq!(state_check_team(&la, "LA", home).reason, "Record is from LA, same as this meet");
    // Neither the meet's nor the team's: lowers.
    let ok = record(Some("OK"), None, &[]);
    assert_eq!(state_check_team(&ok, "TX", home).outcome, Outcome::Lowers);
    assert_eq!(state_check_team(&la, "TX", None).outcome, Outcome::Lowers);
    assert_eq!(state_check_team(&la, "TX", Some(TeamState { state: "LA", teammates: 1 })).reason, "Record is from LA, like 1 teammate");
}

#[test]
fn the_team_rule_keeps_a_match_high_and_the_sheet_state_still_wins() {
    use sd_attempt::confidence::TeamState;
    let (r, p) = (record(Some("LA"), Some("2026-03-14"), &[]), profile(Some("2026-03-14"), [Some(200.0), None, None]));
    let m = Match::Confident(cand(&[]));
    let f = Facts { team: Some(TeamState { state: "LA", teammates: 4 }), ..facts(&r, &p, "Men's Raw Open") };
    assert_eq!(assess(Some(&m), &f).confidence, Confidence::High);
    assert_eq!(assess(Some(&m), &Facts { team: None, ..f }).confidence, Confidence::Medium);
    // A registration row's state takes precedence: TX on the sheet, LA on record, lowers.
    assert_eq!(assess(Some(&m), &Facts { sheet_state: Some("TX"), ..f }).confidence, Confidence::Medium);
}
