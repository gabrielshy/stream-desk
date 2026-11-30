//! An invented meet for the Lifters tab, the Now dock's history line and the rehearsal: ten
//! invented lifters, a saved lookup with every kind of result and trust level, and a fake lookup
//! for the one lifter not looked up yet. Used by the headless scenes (`scenes.rs`) and the tests.
//! Every name, team and record here is made up.

use std::collections::BTreeMap;

use sd_attempt::{Cache, CachedLifter, CachedPerson, Candidate, Conflict, Date, EquipmentBests, LifterRecord, Match, MeetRef, TrustLevel};
use sd_liftingcast::{MeetInfo, Status, Update};
use sd_model::{Attempt, Attempts, Entrant, Lift, Lifter, MeetState, Roster};

use crate::lc::handle_update;
use crate::lifters::Starter;
use crate::state::{App, LogClock, Tab};

/// "Today" for these scenes.
pub fn today() -> Date {
    Date::from_ymd(2026, 11, 21).unwrap_or(Date(20_778))
}

/// (id, name, team, sex, class, flight, lot, squat opener).
type Invented = (&'static str, &'static str, &'static str, &'static str, &'static str, &'static str, u32, f32);

const PEOPLE: [Invented; 10] = [
    ("l01", "Avery Lindqvist", "Bayou Barbell", "FEMALE", "63", "A", 3, 127.5),
    ("l02", "Corin Basset", "Gulf Coast Strength", "MALE", "82.5", "A", 7, 205.0),
    ("l03", "Delphine Arkwright", "Bayou Barbell", "FEMALE", "72", "A", 11, 140.0),
    ("l04", "Emeric Tollan", "Pineywoods PL", "MALE", "93", "A", 14, 215.0),
    ("l05", "Fenna Groot", "Gulf Coast Strength", "FEMALE", "57", "A", 18, 105.0),
    ("l06", "Gideon Marlowe", "Pineywoods PL", "MALE", "105", "B", 2, 240.0),
    ("l07", "Hollis Quade", "Bayou Barbell", "MALE", "75", "B", 6, 190.0),
    ("l08", "Ines Vantongeren", "Gulf Coast Strength", "FEMALE", "84", "B", 9, 150.0),
    ("l09", "Jory Kettering", "Pineywoods PL", "MALE", "120", "B", 12, 300.0),
    ("l10", "Kesia Fairbrook", "Bayou Barbell", "FEMALE", "52", "B", 16, 95.0),
];

fn round(v: f32) -> f32 {
    (v / 2.5).round() * 2.5
}

pub fn entrant(i: usize) -> Entrant {
    let (id, name, team, sex, class, flight, lot, squat) = PEOPLE[i];
    let women = sex == "FEMALE";
    let division = if women { "Women's Raw Open" } else { "Men's Raw Open" };
    let mut attempts = Attempts::default();
    attempts.squat[0] = Attempt { weight: Some(squat), result: None, calls: None };
    attempts.bench[0].weight = Some(round(squat * 0.62));
    attempts.dead[0].weight = Some(round(squat * 1.18));
    let limit: f32 = class.trim_end_matches('+').parse().unwrap_or(80.0);
    Entrant {
        lifter_id: id.into(),
        name: name.into(),
        team: team.into(),
        division_id: if women { "dw".into() } else { "dm".into() },
        division: division.into(),
        weight_class: class.into(),
        class_label: format!("{division} {class} kg"),
        score_by: "TOTAL".into(),
        session: Some(1),
        flight: flight.into(),
        platform_id: "p1".into(),
        lot,
        body_weight: Some(limit - 1.4),
        attempts,
        sex: sex.into(),
        raw_or_equipped: "RAW".into(),
        ..Entrant::default()
    }
}

pub fn roster() -> Roster {
    Roster { entrants: (0..PEOPLE.len()).map(entrant).collect(), units: "KG".into(), federation: "USAPL".into() }
}

fn slug(name: &str) -> String {
    name.to_lowercase().replace(' ', "-")
}

/// A record in kilograms: `who` is (sex, class, region), bests [squat, bench, deadlift, total].
pub fn record(name: &str, slug: &str, who: (&str, &str, &str), last: (&str, &str), bests: [f64; 4], meets: u32) -> LifterRecord {
    let (sex, class, region) = who;
    LifterRecord {
        name: name.into(),
        slug: slug.into(),
        url: Some(format!("https://www.attemptpl.com/athletes/{slug}")),
        sex: Some(sex.into()),
        country: Some("USA".into()),
        region: Some(region.into()).filter(|r: &String| !r.is_empty()),
        weight_class: Some(class.into()),
        equipment: Some("Raw".into()),
        federation: Some("USAPL".into()),
        meet_count: Some(meets),
        best_total_kg: Some(bests[3]),
        bests: vec![EquipmentBests {
            equipment: "Raw".into(),
            meets: Some(meets),
            squat_kg: Some(bests[0]),
            bench_kg: Some(bests[1]),
            deadlift_kg: Some(bests[2]),
            total_kg: Some(bests[3]),
            total_meet: Some(last.1.into()),
            total_date: Some(last.0.into()),
            dots: None,
        }],
        last_meet: Some(MeetRef { name: Some(last.1.into()), date: Some(last.0.into()), federation: Some("USAPL".into()), total_kg: Some(bests[3]), place: Some("2".into()) }),
        attribution: Some("Lifter history from Attempt (attemptpl.com), invented test data.".into()),
        ..LifterRecord::default()
    }
}

fn candidate(r: &LifterRecord, for_: &[&str], against: &[&str]) -> Candidate {
    Candidate {
        slug: r.slug.clone(),
        name: r.name.clone(),
        url: r.page_url(),
        score: 9 - 3 * i32::try_from(against.len()).unwrap_or(0),
        reasons_for: for_.iter().map(|s| s.to_string()).collect(),
        reasons_against: against.iter().map(|s| s.to_string()).collect(),
        conflict: if against.is_empty() { Conflict::None } else { Conflict::Soft },
    }
}

fn person(name: &str, m: Match) -> CachedPerson {
    CachedPerson { name_key: sd_attempt::name_key(name), searched: Date::from_ymd(2026, 11, 20).unwrap_or(Date(1)), matched: m, ..CachedPerson::unsearched() }
}

/// The records of the saved lookup, by person.
pub fn records() -> Vec<(&'static str, LifterRecord)> {
    let n = |i: usize| PEOPLE[i].1;
    vec![
        ("l01", record(n(0), &slug(n(0)), ("female", "63", "TX"), ("2026-03-14", "Spring Invitational"), [140.0, 80.0, 170.0, 390.0], 5)),
        ("l02", record(n(1), &slug(n(1)), ("male", "82.5", "OH"), ("2019-04-06", "Buckeye Open"), [215.0, 140.0, 250.0, 605.0], 2)),
        ("l03", record(n(2), &slug(n(2)), ("female", "72", "TX"), ("2025-10-11", "Harvest Classic"), [150.0, 85.0, 180.0, 415.0], 3)),
        ("l03", record(n(2), &format!("{}-1", slug(n(2))), ("female", "84", "CA"), ("2022-06-04", "Coastal Open"), [120.0, 70.0, 150.0, 340.0], 1)),
        ("l05", record(n(4), &slug(n(4)), ("female", "57", "TX"), ("2026-06-20", "Summer Slam"), [112.5, 62.5, 135.0, 310.0], 4)),
        ("l06", record(n(5), &slug(n(5)), ("male", "105", "LA"), ("2024-02-10", "Mardi Gras Pull"), [250.0, 160.0, 290.0, 700.0], 6)),
        ("l07", record(n(6), &slug(n(6)), ("male", "75", "TX"), ("2026-08-30", "Labor Day Open"), [200.0, 125.0, 230.0, 555.0], 3)),
        ("l08", record(n(7), &slug(n(7)), ("female", "84", "TX"), ("2026-05-02", "May Day Meet"), [160.0, 90.0, 190.0, 440.0], 7)),
        ("l09", record(n(8), &slug(n(8)), ("male", "120", "TX"), ("2026-01-17", "New Year Open"), [200.0, 150.0, 240.0, 590.0], 2)),
    ]
}

/// The saved lookup: every kind of result and trust level, and l10 not looked up.
pub fn cache() -> Cache {
    let mut c = Cache::default();
    for (_, r) in records() {
        c.lifters.insert(r.slug.clone(), CachedLifter { fetched: today(), record: r });
    }
    let rec = |s: &str| c.lifters[s].record.clone();
    let n = |i: usize| PEOPLE[i].1;
    let good = ["Same sex", "Same class", "Competed in USAPL", "Has raw results", "Last meet within 2 years"];
    let people = [
        ("l01", Match::Confident(candidate(&rec(&slug(n(0))), &good, &[]))),
        ("l02", Match::Confident(candidate(&rec(&slug(n(1))), &["Same sex (male)", "Same class (82.5 kg)", "Competed in USAPL", "Has raw results"], &["Last meet 2019-04-06, more than 6 years ago"]))),
        (
            "l03",
            Match::Check {
                candidates: vec![
                    candidate(&rec(&slug(n(2))), &["Same sex (female)", "Same class (72 kg)", "Last meet 2025-10-11"], &[]),
                    candidate(&rec(&format!("{}-1", slug(n(2)))), &["Same sex (female)"], &["On record at 84 kg, entered at 72 kg"]),
                ],
                unchecked: 0,
            },
        ),
        ("l04", Match::None { searched: true }),
        ("l05", Match::Confident(candidate(&rec(&slug(n(4))), &good, &[]))),
        ("l06", Match::Confident(candidate(&rec(&slug(n(5))), &["Same sex (male)", "Same class (105 kg)"], &[]))),
        ("l07", Match::Confident(candidate(&rec(&slug(n(6))), &good, &[]))),
        ("l08", Match::Confident(candidate(&rec(&slug(n(7))), &good, &[]))),
        ("l09", Match::Confident(candidate(&rec(&slug(n(8))), &good, &[]))),
    ];
    for (id, m) in people {
        let name = PEOPLE.iter().find(|p| p.0 == id).map_or("", |p| p.1);
        c.people.insert(id.into(), person(name, m));
    }
    c.set_trust("l01", TrustLevel::Verified(slug(n(0))));
    c.set_trust("l05", TrustLevel::Reviewed(slug(n(4))));
    c.set_trust("l06", TrustLevel::Rejected);
    c.set_trust("l08", TrustLevel::Verified(slug(n(7))));
    c.set_hidden("l08", true);
    c.set_trust("l09", TrustLevel::Reviewed(slug(n(8))));
    c
}

/// The fake lookup's answer for the lifter not looked up (a first-timer: not found).
pub fn answers() -> BTreeMap<String, (Match, Vec<LifterRecord>)> {
    BTreeMap::from([("l10".to_string(), (Match::None { searched: true }, Vec::new()))])
}

/// Flight A on squat, attempt 1, `current` on the platform.
pub fn meet(roster: &Roster, current: &str) -> MeetState {
    let mut lifters: Vec<Lifter> = roster.entrants.iter().filter(|e| e.flight == "A").map(crate::overlay_state::lifter_of).collect();
    lifters.sort_by(|a, b| a.attempts.squat[0].weight.unwrap_or(0.0).total_cmp(&b.attempts.squat[0].weight.unwrap_or(0.0)));
    if let Some(i) = lifters.iter().position(|l| l.id == current) {
        let l = lifters.remove(i);
        lifters.insert(0, l);
    }
    MeetState {
        lift: Lift::Squat,
        attempt: 1,
        flight: "A".into(),
        division: lifters.first().map(|l| l.class_label.clone()).unwrap_or_default(),
        current_id: Some(current.into()),
        clock: Some(54),
        lights: None,
        calls: None,
        lifters,
    }
}

/// A connected LiftingCast session for the invented meet (no reader thread: updates are fed
/// in), with the saved lookup in memory, a fake lookup, today pinned and the log clock fixed.
pub fn connected(app: &mut App, with_lookup: bool) {
    app.log_clock = LogClock::Fixed("12:43");
    crate::pack::dev_for_scene(app);
    app.lifters.starter = Starter::fake(answers());
    app.lifters.today = Some(today());
    app.lc.meet_id.replace_text("minventd2026x");
    handle_update(app, Update::Status(Status::Connecting), 0.0);
    handle_update(app, Update::Status(Status::Live), 0.0);
    let info = MeetInfo { name: "Invented Open 2026".into(), units: "KG".into(), federation: "USAPL".into(), ..MeetInfo::default() };
    handle_update(app, Update::Info(info), 0.0);
    let r = roster();
    handle_update(app, Update::Roster(r.clone()), 0.0);
    if with_lookup {
        app.lifters.cache = cache();
    }
    handle_update(app, Update::Meet(meet(&r, "l01")), 0.0);
    crate::lc::check_age(app, Some(std::time::Duration::from_secs(2)), 0.0);
    app.obs_simulated = false;
}

/// The Lifters tab with `selected` chosen.
pub fn lifters_tab(app: &mut App, selected: &str) {
    connected(app, true);
    app.tab = Tab::Lifters;
    app.lifters.selected = Some(selected.into());
}

/// An invented registration list: Hollis Quade born 1998 (his saved meet history then confirms
/// the match), Corin Basset born 2012 (his 2019 result rules the match out), one name not on
/// the roster.
pub const REGISTRATION: &str = "Lifter,Date of birth,State,Team\r\nHollis Quade,5/1/1998,TX,Bayou Barbell\r\nCorin Basset,2/3/2012,OH,Gulf Coast Strength\r\nPerrin Ashgrove,7/9/2003,TX,\r\nAvery Lindqvist,12/2/2001,TX,Bayou Barbell\r\n";

/// The Lifters tab with the registration list imported and Hollis Quade's meet history saved.
pub fn registration(app: &mut App, selected: &str) {
    lifters_tab(app, selected);
    let Ok(table) = sd_attempt::table::csv(REGISTRATION) else { return };
    let cols = table.first().map(|h| sd_attempt::registration::columns(h)).unwrap_or_default();
    if let Ok(p) = crate::registration::preview(app, "invented-entries.csv".into(), table, cols, None) {
        app.lifters.registration.preview = Some(p);
        crate::registration::confirm(app, 0.0);
    }
    if let Some(s) = &mut app.lifters.registration.saved {
        s.imported = "2026-11-21 12:40".into();
    }
    let rows = vec![serde_json::json!({"date": "2024-06-01", "age": 26}), serde_json::json!({"date": "2025-06-01", "age_class": "24-34"})];
    sd_attempt::meets::save(&mut app.lifters.cache, "hollis-quade", today(), rows);
    app.lifters.registration.message = None;
}

/// The import preview of the invented list, nothing applied yet.
pub fn registration_preview(app: &mut App) {
    lifters_tab(app, "l07");
    let Ok(table) = sd_attempt::table::csv(REGISTRATION) else { return };
    let cols = table.first().map(|h| sd_attempt::registration::columns(h)).unwrap_or_default();
    app.lifters.registration.preview = crate::registration::preview(app, "invented-entries.csv".into(), table, cols, None).ok();
}

/// Corin Basset entered in a teen division: his 2019 result is impossible for a 14 to 15 year old.
pub fn teen_division(app: &mut App) {
    lifters_tab(app, "l02");
    if let Some(mut r) = app.feed.roster.clone() {
        for e in r.entrants.iter_mut().filter(|e| e.lifter_id == "l02") {
            e.division = "Men's Raw Teen I (14-15)".into();
            e.class_label = "Men's Raw Teen I (14-15) 82.5 kg".into();
        }
        handle_update(app, Update::Roster(r), 0.0);
    }
}

/// A rehearsal running when OBS reports the stream live: the red banner.
pub fn rehearsal_live(app: &mut App) {
    connected(app, true);
    crate::rehearsal::start(app, 0.0);
    crate::obs::begin(app, crate::obs::Sink::recorder(), "127.0.0.1:4455".into());
    crate::obs::handle_update(app, sd_obs::Update::Status(sd_obs::Status::Connected { obs_version: "31.0.2".into() }), 0.0);
    crate::obs::handle_update(app, sd_obs::Update::Stream { live: true, secs: Some(65) }, 0.0);
    app.tab = Tab::Live;
}
