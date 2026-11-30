//! Trust levels in the cache file, added to format 1 without breaking it: a file written by the
//! format 1 code loads unchanged, and a file written now loses nothing a format 1 reader wrote.
//! Synthetic file, invented names.

use std::fs;
use std::path::PathBuf;

use sd_attempt::{Cache, Decision, Trust, TrustLevel, cache, load, update};
use serde_json::{Value, json};

fn temp(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("sd-attempt-trust-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir.join("lookup.json")
}

/// A file as the format 1 code writes it (every field it writes, `null`s included): one fetched
/// lifter and four people (confident, check, none, and one decided without a lookup).
fn v1_file() -> Value {
    let record = json!({
        "name": "Wren Kesterson", "slug": "wrenkesterson", "url": "https://www.attemptpl.com/athletes/wrenkesterson",
        "sex": "female", "country": "USA", "region": "TX", "weight_class": "63", "equipment": "Raw", "federation": "USAPL",
        "meet_count": 4, "best_total_kg": 402.5, "best_dots": 431.07,
        "bests": [{"equipment": "Raw", "meets": 4, "squat_kg": 145.0, "bench_kg": 82.5, "deadlift_kg": 175.0, "total_kg": 402.5,
                   "total_meet": "Spring Invitational", "total_date": "2026-03-14", "dots": 431.07}],
        "last_meet": {"name": "Spring Invitational", "date": "2026-03-14", "federation": "USAPL", "total_kg": 402.5, "place": "2"},
        "upcoming_meet": null,
        "attribution": "Data from Attempt (attemptpl.com)."
    });
    let cand = |slug: &str, score: i32| json!({
        "slug": slug, "name": "Wren Kesterson", "url": format!("https://www.attemptpl.com/athletes/{slug}"), "score": score,
        "reasons_for": ["Same sex (female)", "Same class (63 kg)"], "reasons_against": [], "conflict": "none"
    });
    let mut confident = cand("wrenkesterson", 9);
    confident["kind"] = json!("confident");
    json!({
        "version": 1,
        "lifters": {"wrenkesterson": {"fetched": "2026-11-21", "record": record}},
        "people": {
            "l-a": {"name_key": "wren kesterson", "searched": "2026-11-21", "matched": confident, "decision": "undecided"},
            "l-b": {"name_key": "tobin farrow", "searched": "2026-11-21",
                    "matched": {"kind": "check", "candidates": [cand("tobinfarrow", 5), cand("tobinfarrow1", 3)], "unchecked": 1},
                    "decision": "rejected"},
            "l-c": {"name_key": "odile marsh", "searched": "2026-11-21", "matched": {"kind": "none", "searched": true},
                    "decision": {"confirmed": "wrenkesterson"}},
            "l-d": {"name_key": "", "searched": "1970-01-01", "matched": {"kind": "none", "searched": false}, "decision": "undecided"}
        }
    })
}

fn write(path: &PathBuf, v: &Value) {
    fs::write(path, serde_json::to_vec_pretty(v).unwrap()).unwrap();
}

fn read(path: &PathBuf) -> Value {
    serde_json::from_slice(&fs::read(path).unwrap()).unwrap()
}

#[test]
fn a_format_1_file_loads_unchanged() {
    let path = temp("v1");
    let original = v1_file();
    write(&path, &original);
    let loaded = load(&path);
    assert!(loaded.writable && loaded.message.is_none(), "{:?}", loaded.message);
    // Written back as it is: the very same JSON.
    assert_eq!(serde_json::to_value(&loaded.cache).unwrap(), original);
    let other = temp("v1-again");
    loaded.cache.save(&other).unwrap();
    assert_eq!(read(&other), original);
    // Read as trust levels: a confirmation from before trust levels is the lower one.
    let c = &loaded.cache;
    assert_eq!(c.trust("l-a"), TrustLevel::Undecided);
    assert_eq!(c.trust("l-b"), TrustLevel::Rejected);
    assert_eq!(c.trust("l-c"), TrustLevel::Reviewed("wrenkesterson".into()));
    assert_eq!(c.trust("nobody"), TrustLevel::Undecided);
    assert!(!c.hidden("l-a") && !c.fits_anyway("l-a"));
}

#[test]
fn a_file_written_now_keeps_everything_format_1_wrote() {
    let path = temp("now");
    let original = v1_file();
    write(&path, &original);
    update(&path, |c| {
        c.set_trust("l-a", TrustLevel::Verified("wrenkesterson".into()));
        c.set_hidden("l-b", true);
        c.set_fits_anyway("l-c", true);
    })
    .unwrap();
    let now = read(&path);
    // Every value format 1 wrote is still there, except the one decision that was changed.
    let mut want = original.clone();
    want["people"]["l-a"]["decision"] = json!({"confirmed": "wrenkesterson"});
    want["people"]["l-a"]["trust"] = json!("verified");
    want["people"]["l-b"]["hidden"] = json!(true);
    want["people"]["l-c"]["fits_anyway"] = json!(true);
    assert_eq!(now, want);
    // A format 1 reader still finds the decision where it always was, in the shape it knows.
    assert_eq!(now["people"]["l-a"]["decision"], json!({"confirmed": "wrenkesterson"}));
    let c = load(&path).cache;
    assert_eq!(c.trust("l-a"), TrustLevel::Verified("wrenkesterson".into()));
    assert!(c.hidden("l-b") && c.fits_anyway("l-c"));
    assert_eq!(c.decision("l-a"), Decision::Confirmed("wrenkesterson".into()));
    // Back to undecided: the trust level goes with the decision, the file is format 1 again.
    update(&path, |c| {
        c.set_trust("l-a", TrustLevel::Undecided);
        c.set_hidden("l-b", false);
        c.set_fits_anyway("l-c", false);
    })
    .unwrap();
    assert_eq!(read(&path), original);
}

#[test]
fn unknown_fields_are_kept() {
    let path = temp("unknown");
    let mut v = v1_file();
    v["made_by"] = json!("a later version");
    v["people"]["l-a"]["note"] = json!({"from": "weigh-in"});
    write(&path, &v);
    update(&path, |c| c.set_trust("l-a", TrustLevel::Rejected)).unwrap();
    let now = read(&path);
    assert_eq!(now["made_by"], "a later version");
    assert_eq!(now["people"]["l-a"]["note"], json!({"from": "weigh-in"}));
    assert_eq!(now["people"]["l-a"]["decision"], "rejected");
}

#[test]
fn a_merged_save_keeps_the_files_trust_marks() {
    let path = temp("merge");
    write(&path, &v1_file());
    let mut mine = load(&path).cache;
    // Meanwhile the operator verifies and hides on disk.
    update(&path, |c| {
        c.set_trust("l-a", TrustLevel::Verified("wrenkesterson".into()));
        c.set_hidden("l-a", true);
    })
    .unwrap();
    mine.people.get_mut("l-a").unwrap().name_key = "wren kesterson".into();
    mine.save_merged(&path).unwrap();
    let c = load(&path).cache;
    assert_eq!(c.trust("l-a"), TrustLevel::Verified("wrenkesterson".into()));
    assert!(c.hidden("l-a"));
    assert!(!cache::tmp_path(&path).exists());
}

#[test]
fn set_trust_and_decide_agree() {
    let mut c = Cache::default();
    c.set_trust("x", TrustLevel::Verified("s".into()));
    assert_eq!(c.people["x"].trust, Some(Trust::Verified));
    // The older call drops a trust level that belonged to another decision.
    c.decide("x", Decision::Confirmed("t".into()));
    assert_eq!(c.trust("x"), TrustLevel::Reviewed("t".into()));
    c.set_trust("x", TrustLevel::Reviewed("t".into()));
    assert_eq!(c.trust("x").slug(), Some("t"));
    c.set_hidden("y", true);
    assert_eq!(c.trust("y"), TrustLevel::Undecided, "hiding someone not looked up decides nothing");
}
