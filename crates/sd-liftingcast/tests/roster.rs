//! The whole-meet roster on the real (anonymised) fixtures, and standings over it with `sd-core`.
//! `real-fixture-2026-11-21.json` holds one flight (10 lifters, Men's Raw Collegiate 67.5, mid
//! squat); the recording's snapshot holds the whole two-platform meet (139 lifters).

mod mock;

use std::collections::{BTreeMap, HashMap};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use mock::*;
use sd_core::standings::roster::{class_board, place_if_successful, rank, session_finished};
use sd_liftingcast::recording::{self, Event};
use sd_liftingcast::{Config, Store, Update, connect, playback};
use sd_model::{Lift, LiftSet, Roster};

const P1: &str = "pb36fa0im0tr";
const P2: &str = "pt8s00z9ncg7";
const MRC: &str = "dir94afk3grq"; // Men's Raw Collegiate
const MRG: &str = "dnz4vi95x0by"; // Men's Raw Guest
const GRAY: &str = "lhypdo0rf2m6";
const DEVON: &str = "l7csq5v8gnac";
const BENCH_ONLY: LiftSet = LiftSet { squat: false, bench: true, dead: false };

fn fixture_docs() -> Vec<Value> {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/real-fixture-2026-11-21.json");
    let v: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    v["docs"].as_array().unwrap().clone()
}

fn recording_path() -> &'static str {
    concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/tx-collegiate-state-2026-11-21-15min.jsonl")
}

fn snapshot_docs() -> Vec<Value> {
    let rec = recording::read(recording_path()).unwrap();
    let Event::Snapshot(docs) = &rec.events[0].1 else { panic!("no snapshot") };
    docs.clone()
}

fn store(docs: &[Value]) -> Store {
    let mut s = Store::new();
    for d in docs {
        s.apply(d);
    }
    s
}

fn names(r: &Roster, ids: &[String]) -> Vec<String> {
    ids.iter().map(|id| r.first_entry(id).unwrap().name.clone()).collect()
}

/// Division name, class name and lifts read straight from the documents, independently of the store.
fn expected(docs: &[Value]) -> BTreeMap<String, (String, String, String)> {
    let divs: HashMap<&str, &Value> =
        docs.iter().filter(|d| d["_id"].as_str().is_some_and(|i| i.starts_with('d'))).map(|d| (d["_id"].as_str().unwrap(), d)).collect();
    let mut out = BTreeMap::new();
    for l in docs.iter().filter(|d| d["_id"].as_str().is_some_and(|i| i.starts_with('l'))) {
        let entry = &l["divisions"][0];
        let d = divs[entry["divisionId"].as_str().unwrap()];
        let class = d["weightClasses"][entry["declaredAwardsWeightClassId"].as_str().unwrap()]["name"].as_str().unwrap();
        let lifts = format!("{}{}{}", d["lifts"]["squat"], d["lifts"]["bench"], d["lifts"]["dead"]);
        out.insert(l["_id"].as_str().unwrap().to_owned(), (d["name"].as_str().unwrap().to_owned(), class.to_owned(), lifts));
    }
    out
}

fn check_every_lifter(docs: &[Value], lifters: usize) -> Roster {
    let r = store(docs).roster();
    let want = expected(docs);
    assert_eq!(want.len(), lifters);
    assert_eq!(r.entrants.len(), lifters, "one division each in this meet");
    assert_eq!(r.units, "KG");
    for e in &r.entrants {
        let (division, class, lifts) = &want[&e.lifter_id];
        assert_eq!((&e.division, &e.weight_class), (division, class), "{}", e.lifter_id);
        assert_eq!(lifts, "truetruetrue");
        assert_eq!(e.lifts, LiftSet::default());
        assert_eq!(e.score_by, "TOTAL");
        assert!(e.class_label.starts_with(division.as_str()));
        assert!(e.body_weight.is_some_and(|w| w > 40.0 && w < 200.0), "{:?}", e.body_weight);
        assert!(matches!(e.session, Some(1 | 2)));
        assert!(!e.platform_id.is_empty() && !e.flight.is_empty() && e.lot > 0);
    }
    r
}

#[test]
fn fixture_flight_every_lifter_with_division_class_and_lifts() {
    let r = check_every_lifter(&fixture_docs(), 10);
    let gray = r.first_entry(GRAY).unwrap();
    assert_eq!((gray.name.as_str(), gray.class_label.as_str()), ("Gray Ellis", "Men's Raw Collegiate 67.5 kg"));
    assert_eq!((gray.division_id.as_str(), gray.session, gray.flight.as_str(), gray.platform_id.as_str()), (MRC, Some(2), "B", P1));
    assert_eq!((gray.lot, gray.body_weight), (216, Some(67.0)));
    assert_eq!(gray.attempts.squat[0].weight, Some(162.5));
}

#[test]
fn sex_equipment_and_federation_come_from_the_documents() {
    let mut sexes = std::collections::BTreeSet::new();
    for docs in [fixture_docs(), snapshot_docs()] {
        let r = store(&docs).roster();
        assert_eq!(r.federation, "USAPL");
        for e in &r.entrants {
            assert!(matches!(e.sex.as_str(), "MALE" | "FEMALE"), "{}: {:?}", e.lifter_id, e.sex);
            assert!(matches!(e.raw_or_equipped.as_str(), "RAW" | "EQUIPPED"), "{}: {:?}", e.lifter_id, e.raw_or_equipped);
        }
        sexes.extend(r.entrants.iter().map(|e| e.sex.clone()));
    }
    assert_eq!(sexes.into_iter().collect::<Vec<_>>(), ["FEMALE", "MALE"]);
    // Missing in the documents: empty, never a guess.
    let mut docs = fixture_docs();
    let gray = docs.iter_mut().find(|d| d["_id"] == GRAY).unwrap();
    gray.as_object_mut().unwrap().remove("gender");
    gray["divisions"][0].as_object_mut().unwrap().remove("rawOrEquipped");
    let r = store(&docs).roster();
    let e = r.first_entry(GRAY).unwrap();
    assert_eq!((e.sex.as_str(), e.raw_or_equipped.as_str()), ("", ""));
    // Each division entry keeps its own equipment.
    let gray = docs.iter_mut().find(|d| d["_id"] == GRAY).unwrap();
    gray["divisions"].as_array_mut().unwrap().push(json!({"rawOrEquipped": "EQUIPPED", "divisionId": MRG, "declaredAwardsWeightClassId": "w-0"}));
    let r = store(&docs).roster();
    let kinds: Vec<&str> = r.of_lifter(GRAY).map(|e| e.raw_or_equipped.as_str()).collect();
    assert_eq!(kinds, ["", "EQUIPPED"]);
}

#[test]
fn recording_snapshot_has_the_whole_meet() {
    let r = check_every_lifter(&snapshot_docs(), 139);
    let platforms: std::collections::BTreeSet<&str> = r.entrants.iter().map(|e| e.platform_id.as_str()).collect();
    assert_eq!(platforms.len(), 2);
    let mut sizes: BTreeMap<String, usize> = BTreeMap::new();
    for e in &r.entrants {
        *sizes.entry(e.class_label.clone()).or_default() += 1;
    }
    eprintln!("{} classes: {sizes:?}", sizes.len());
    assert_eq!(sizes.len(), 23);
    assert_eq!(sizes["Men's Raw Collegiate 75 kg"], 23);
    assert_eq!(sizes["Women's Raw Collegiate 100+ kg"], 2);
    assert_eq!(sizes["Men's Raw Guest All Guest"], 1);
    // The class on the platform in the fixture spans more than the 10 lifters of its flight.
    assert_eq!(r.class(MRC, "67.5").count(), 21);
    let flights: std::collections::BTreeSet<(Option<u32>, &str, &str)> =
        r.class(MRC, "67.5").map(|e| (e.session, e.flight.as_str(), e.platform_id.as_str())).collect();
    assert!(flights.len() > 1, "{flights:?}");
}

#[test]
fn a_lifter_in_two_divisions_appears_twice() {
    let mut docs = fixture_docs();
    let gray = docs.iter_mut().find(|d| d["_id"] == GRAY).unwrap();
    let list = gray["divisions"].as_array_mut().unwrap();
    list.push(json!({"rawOrEquipped": "RAW", "divisionId": MRG, "declaredAwardsWeightClassId": "w-0"}));
    list.push(json!({"rawOrEquipped": "RAW", "divisionId": MRC, "declaredAwardsWeightClassId": "w-3"}));
    let r = store(&docs).roster();
    assert_eq!(r.entrants.len(), 11, "a repeated division is kept once");
    let entries: Vec<_> = r.of_lifter(GRAY).collect();
    assert_eq!(entries.len(), 2);
    assert_eq!((entries[0].division_id.as_str(), entries[0].class_label.as_str()), (MRC, "Men's Raw Collegiate 67.5 kg"));
    assert_eq!((entries[1].division_id.as_str(), entries[1].class_label.as_str()), (MRG, "Men's Raw Guest All Guest"));
    assert_eq!(entries[1].weight_class, "All Guest");
    assert_eq!(entries[0].attempts, entries[1].attempts);
    // Standings: alone in the guest class, and the first division decides "if successful".
    assert_eq!(class_board(&r, MRG, "All Guest").rows.len(), 1);
    assert_eq!(place_if_successful(&r, GRAY, Lift::Squat, 2), Some(4));
}

/// Hand-checked on the fixture (squat 1 done, squat 2 partly): best good squats Emery 200,
/// Finley 190, Blake 180, Indy 175, Jules 172.5, Harper 165, Gray 162.5, Avery 160, Casey 142.5,
/// Devon 0 (180 missed, second attempt to come: not bombed out).
#[test]
fn hand_checked_class_on_the_fixture() {
    let r = store(&fixture_docs()).roster();
    let board = class_board(&r, MRC, "67.5");
    let ids: Vec<String> = board.rows.iter().map(|row| row.lifter_id.clone()).collect();
    assert_eq!(
        names(&r, &ids),
        ["Emery Voss", "Finley Park", "Blake Mora", "Indy Rao", "Jules Abe", "Harper Lund", "Gray Ellis", "Avery Stone", "Casey Ruiz", "Devon Hale"]
    );
    assert_eq!(board.rows.iter().map(|r| r.place).collect::<Vec<_>>(), (1..=10).collect::<Vec<u32>>());
    assert_eq!((board.rows[0].squat, board.rows[0].bench, board.rows[0].total), (Some(200.0), None, None));
    assert_eq!(board.rows[9].ranking_total, 0.0);
    assert!(board.rows.iter().all(|r| !r.bombed_out));
    assert_eq!((board.class_label.as_str(), board.scored_by_other.as_deref()), ("Men's Raw Collegiate 67.5 kg", None));
    // Gray's 177.5 second squat would put him 4th (behind 200, 190, 180).
    assert_eq!(place_if_successful(&r, GRAY, Lift::Squat, 2), Some(4));
    // Devon's 180 would tie Blake's 180: Blake is lighter (66.35 against 66.5), so Devon is 4th.
    assert_eq!(place_if_successful(&r, DEVON, Lift::Squat, 2), Some(4));
    assert!(!session_finished(&r, P1, 2));
}

#[test]
fn bench_only_division_on_the_fixture_ignores_squat_and_deadlift() {
    let mut docs = fixture_docs();
    let d = docs.iter_mut().find(|d| d["_id"] == MRC).unwrap();
    d["lifts"] = json!({"squat": false, "bench": true, "dead": false});
    d["scoreBy"] = json!("DOTS");
    let r = store(&docs).roster();
    assert!(r.entrants.iter().all(|e| e.lifts == BENCH_ONLY && e.score_by == "DOTS"));
    let board = class_board(&r, MRC, "67.5");
    assert_eq!(board.scored_by_other.as_deref(), Some("DOTS"));
    assert!(board.rows.iter().all(|r| r.squat.is_none() && r.dead.is_none() && r.ranking_total == 0.0));
    // No bench decided yet: everyone ties at 0, all body weights known, so lightest first; Casey
    // and Blake both weigh 66.35, so the lower lot (236) goes first.
    let ids: Vec<String> = board.rows.iter().map(|row| row.lifter_id.clone()).collect();
    assert_eq!(
        names(&r, &ids),
        ["Harper Lund", "Avery Stone", "Emery Voss", "Casey Ruiz", "Blake Mora", "Devon Hale", "Finley Park", "Gray Ellis", "Indy Rao", "Jules Abe"]
    );
    assert_eq!(place_if_successful(&r, GRAY, Lift::Squat, 2), None, "squat is not part of the division");
    assert_eq!(place_if_successful(&r, GRAY, Lift::Bench, 1), Some(1), "125 bench would lead");
}

/// Plays the whole recording and ranks the last roster sent: places are 1..n in every class.
#[test]
fn playback_sends_rosters_and_every_class_ranks_one_to_n() {
    let p = playback::open(recording_path(), Some(P1.into()), 1e9).unwrap();
    let all = p.drain();
    let rosters: Vec<&Roster> = all.iter().filter_map(|u| if let Update::Roster(r) = u { Some(r) } else { None }).collect();
    assert!(matches!(&all[3], Update::Roster(_)), "right after platforms and info: {:?}", all[3]);
    // 49 attempt and 1 lifter changes over 15 minutes; coalesced to at most one per second of
    // recording, and only when the roster changed.
    eprintln!("{} rosters sent", rosters.len());
    assert!(rosters.len() >= 2 && rosters.len() <= 51, "{}", rosters.len());
    assert!(rosters.windows(2).all(|w| w[0] != w[1]), "only changes are sent");
    let last = *rosters.last().unwrap();
    assert_eq!(last.entrants.len(), 139);
    let decided = last.entrants.iter().flat_map(|e| Lift::ALL.map(|l| e.attempts.of(l).to_owned())).flatten().filter(|a| a.result.is_some()).count();
    eprintln!("{decided} attempts decided at the end of the recording");
    assert!(decided > 0);

    let mut classes: Vec<(String, String)> = last.entrants.iter().map(|e| (e.division_id.clone(), e.weight_class.clone())).collect();
    classes.sort();
    classes.dedup();
    assert_eq!(classes.len(), 23);
    let mut total = 0;
    for (d, w) in &classes {
        let board = class_board(last, d, w);
        let n = u32::try_from(board.rows.len()).unwrap();
        assert_eq!(board.rows.iter().map(|r| r.place).collect::<Vec<_>>(), (1..=n).collect::<Vec<_>>());
        let mut ids: Vec<&str> = board.rows.iter().map(|r| r.lifter_id.as_str()).collect();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), board.rows.len(), "each lifter once");
        // The board order is the ranking order, and running totals never go up down the board
        // except across the bombed-out boundary.
        let ranked = rank(last.class(d, w));
        assert_eq!(ranked.iter().map(|e| e.lifter_id.as_str()).collect::<Vec<_>>(), board.rows.iter().map(|r| r.lifter_id.as_str()).collect::<Vec<_>>());
        for pair in board.rows.windows(2) {
            assert!(pair[0].bombed_out <= pair[1].bombed_out);
            if pair[0].bombed_out == pair[1].bombed_out {
                assert!(pair[0].ranking_total >= pair[1].ranking_total);
            }
        }
        total += board.rows.len();
    }
    assert_eq!(total, 139);
    // The recording starts mid-day: session 1 is over on both platforms, session 2 is lifting.
    assert!(session_finished(last, P1, 1) && session_finished(last, P2, 1));
    assert!(!session_finished(last, P1, 2) && !session_finished(last, P2, 2));
    assert!(!session_finished(last, P1, 3), "no such session");
    // Two lifters missed all three squats (checked by hand on the documents): one in session 1,
    // one in session 2 during the recording. Both on the second platform.
    let mut bombed: Vec<(String, Option<u32>, String)> = classes
        .iter()
        .flat_map(|(d, w)| class_board(last, d, w).rows)
        .filter(|r| r.bombed_out)
        .map(|r| {
            let e = last.first_entry(&r.lifter_id).unwrap();
            assert!(e.attempts.squat.iter().all(|a| a.result == Some(sd_model::Verdict::Bad)));
            (r.lifter_id.clone(), e.session, e.platform_id.clone())
        })
        .collect();
    bombed.sort();
    assert_eq!(bombed, [("l1n8h91895ga".into(), Some(2), P2.into()), ("lgicdjhxnjl0".into(), Some(1), P2.into())]);
    let first = rosters[0];
    assert_eq!(first.entrants.iter().filter(|e| sd_core::standings::roster::bombed_out(e)).count(), 1, "at load");
}

/// The live follower sends the roster after the load, then again (coalesced) after a change.
#[test]
fn follower_sends_the_roster_and_its_changes() {
    let docs = fixture_docs();
    let mock = Mock::start_public(json!("1"), docs.clone());
    let mut c = Config::public(MEET);
    c.base_url = mock.url.clone();
    c.platform_id = Some(P1.into());
    c.heartbeat = Duration::from_millis(300);
    let f = connect(c);
    let wait_roster = |what: &str, pred: &dyn Fn(&Roster) -> bool| -> Roster {
        let deadline = Instant::now() + Duration::from_secs(10);
        while Instant::now() < deadline {
            for u in f.drain() {
                if let Update::Roster(r) = u
                    && pred(&r)
                {
                    return r;
                }
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        panic!("no roster: {what}");
    };
    let r = wait_roster("after load", &|r| r.entrants.len() == 10);
    assert_eq!(r.first_entry(GRAY).unwrap().attempts.squat[1].result, None);

    let mut a = docs.iter().find(|d| d["_id"] == format!("a2s-{GRAY}")).unwrap().clone();
    a["result"] = json!("good");
    mock.push_changes("2", vec![change(2, a)]);
    let sent = Instant::now();
    let r = wait_roster("after the change", &|r| r.first_entry(GRAY).unwrap().attempts.squat[1].result.is_some());
    let waited = sent.elapsed();
    assert!(waited >= Duration::from_millis(900), "coalesced: {waited:?}");
    assert_eq!(class_board(&r, MRC, "67.5").rows.iter().position(|row| row.lifter_id == GRAY), Some(3), "177.5: 4th");
}
