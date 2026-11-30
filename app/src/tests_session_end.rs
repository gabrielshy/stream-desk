//! The end of a session with real-shaped data. The anonymised 15-minute recording stops in the
//! middle of platform 1's squats; [`Tail`] extends its change lines (in a temp file) so that every
//! attempt left in that platform's session is decided, in LiftingCast's lifting order, the way the
//! recording shows LiftingCast writing them: the clock stops, the three referee documents, the
//! attempt's result and lights, the lifter's next attempt entered, the next call 1 s after the
//! result, the referee documents cleared 3 s later, the clock 10 s after the call and the decision
//! 35 s after the clock. Results are fixed by a hash of the attempt id (about three in four good).
//!
//! The meet is played through the app's real poll at one-second steps (as `tests_e2e.rs` does)
//! with Auto on, a connected OBS on the recording sink answered by [`Script`], the stream live and
//! "Keep every lift" on, and the whole tail is checked: the last flight's leaderboards, the session
//! finish (once), Results on air with the last lifter's class in `state`, Thanks after Results'
//! time, nothing more until the next session's first call brings Live back, and the clip, the
//! spreadsheet row and the timestamps line of every attempt decided.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use std::time::Duration;

use serde_json::{Value, json};

use sd_liftingcast::playback;
use sd_model::{Lift, Scene};
use sd_obs::Cmd;

use crate::state::App;
use crate::tests_obs_script::Script;

const FIXTURE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../crates/sd-liftingcast/tests/fixtures/tx-collegiate-state-2026-11-21-15min.jsonl");
/// Platform "1", the one the app follows first.
const PLATFORM: &str = "pb36fa0im0tr";
const SESSION: f64 = 2.0;
const SEATS: [&str; 3] = ["head", "left", "right"];

fn lift_of(name: &str) -> Option<Lift> {
    match name {
        "squat" => Some(Lift::Squat),
        "bench" => Some(Lift::Bench),
        "dead" => Some(Lift::Dead),
        _ => None,
    }
}

fn letter(lift: Lift) -> char {
    match lift {
        Lift::Squat => 's',
        Lift::Bench => 'b',
        Lift::Dead => 'd',
    }
}

fn num(v: &Value) -> Option<f64> {
    v.as_f64().or_else(|| v.as_str().and_then(|s| s.trim().parse().ok()))
}

/// FNV-1a: the fixed "random" result of an attempt.
fn hash(s: &str) -> u32 {
    s.bytes().fold(0x811c_9dc5u32, |h, b| (h ^ u32::from(b)).wrapping_mul(0x0100_0193))
}

/// One attempt the tail decided: (time of the result, lifter id, lift, attempt, good).
pub type Decision = (f64, String, Lift, u8, bool);

pub struct Tail {
    /// The recording's lines, then the generated ones.
    pub lines: Vec<String>,
    docs: BTreeMap<String, Value>,
    rev: u64,
    pub decisions: Vec<Decision>,
    /// The documents at the end of each round of the last flight's deadlift, and at the end.
    pub snapshots: Vec<(f64, BTreeMap<String, Value>)>,
}

impl Tail {
    fn read() -> Tail {
        let text = fs::read_to_string(FIXTURE).expect("the fixture");
        let mut docs = BTreeMap::new();
        let mut lines = Vec::new();
        for line in text.lines().filter(|l| !l.trim().is_empty()) {
            let v: Value = serde_json::from_str(line).expect("a JSON line");
            match v["kind"].as_str() {
                Some("snapshot") => {
                    docs.clear();
                    for d in v["docs"].as_array().into_iter().flatten() {
                        if let Some(id) = d["_id"].as_str() {
                            docs.insert(id.to_string(), d.clone());
                        }
                    }
                }
                Some("change") => {
                    let id = v["id"].as_str().unwrap_or_default().to_string();
                    if v["deleted"].as_bool() == Some(true) {
                        docs.remove(&id);
                    } else {
                        docs.insert(id, v["doc"].clone());
                    }
                }
                _ => {}
            }
            lines.push(line.to_string());
        }
        Tail { lines, docs, rev: 0, decisions: Vec::new(), snapshots: Vec::new() }
    }

    fn put(&mut self, t: f64, mut doc: Value) {
        self.rev += 1;
        doc["_rev"] = json!(format!("{}-gen", self.rev));
        let id = doc["_id"].as_str().unwrap_or_default().to_string();
        self.lines.push(json!({"t": (t * 100.0).round() / 100.0, "kind": "change", "id": id, "deleted": false, "doc": doc}).to_string());
        self.docs.insert(id, doc);
    }

    fn lifter(&self, id: &str) -> Option<&Value> {
        self.docs.get(id).filter(|l| l["platformId"].as_str() == Some(PLATFORM) && num(&l["session"]) == Some(SESSION))
    }

    /// The attempts with a weight and no result in the session, in LiftingCast's order (lift,
    /// flight, attempt, weight, lot).
    fn pending(&self) -> Vec<String> {
        type Order = (u8, String, u8, f64, f64);
        let mut out: Vec<(Order, String)> = Vec::new();
        for (id, a) in self.docs.range("a".to_string().."b".to_string()) {
            let Some(l) = a["lifterId"].as_str().and_then(|l| self.lifter(l)) else { continue };
            let (Some(lift), Some(n), Some(w)) = (a["liftName"].as_str().and_then(lift_of), num(&a["attemptNumber"]), num(&a["weight"])) else { continue };
            if w <= 0.0 || !a["result"].is_null() {
                continue;
            }
            let rank = match lift {
                Lift::Squat => 0,
                Lift::Bench => 1,
                Lift::Dead => 2,
            };
            let key = (rank, l["flight"].as_str().unwrap_or_default().to_string(), n as u8, w, num(&l["lot"]).unwrap_or(0.0));
            out.push((key, id.clone()));
        }
        out.sort_by(|a, b| a.0.0.cmp(&b.0.0).then(a.0.1.cmp(&b.0.1)).then(a.0.2.cmp(&b.0.2)).then(a.0.3.total_cmp(&b.0.3)).then(a.0.4.total_cmp(&b.0.4)).then(a.1.cmp(&b.1)));
        out.into_iter().map(|(_, id)| id).collect()
    }

    fn platform(&self, current: &str, clock: &str) -> Value {
        let mut p = self.docs.get(PLATFORM).cloned().unwrap_or_else(|| json!({"_id": PLATFORM}));
        p["currentAttemptId"] = json!(current);
        p["clockState"] = json!(clock);
        p
    }

    fn referee(&self, seat: &str, decision: Option<&str>) -> Value {
        let id = format!("r{seat}-{PLATFORM}");
        let mut r = self.docs.get(&id).cloned().unwrap_or_else(|| json!({"_id": id, "platformId": PLATFORM, "position": seat}));
        match decision {
            Some(d) => {
                r["decision"] = json!(d);
                r["cards"] = json!({"red": false, "blue": false, "yellow": d == "bad"});
            }
            None => {
                r["decision"] = Value::Null;
                r["cards"] = Value::Null;
            }
        }
        r
    }

    /// Decides attempt `aid` at `d` (the clock stops) and calls the next. Returns the next attempt
    /// and its decision time.
    fn decide(&mut self, d: f64, aid: &str) -> Option<(String, f64)> {
        let att = self.docs.get(aid).cloned().expect("the attempt");
        let lifter = att["lifterId"].as_str().unwrap_or_default().to_string();
        let lift = att["liftName"].as_str().and_then(lift_of).expect("a lift");
        let n = num(&att["attemptNumber"]).unwrap_or(1.0) as u8;
        let h = hash(aid);
        let good = h % 100 < 76;
        let lights: [&str; 3] = match (good, h.is_multiple_of(5)) {
            (true, false) => ["good"; 3],
            (true, true) => ["good", "bad", "good"],
            (false, false) => ["bad"; 3],
            (false, true) => ["bad", "good", "bad"],
        };
        let platform = self.platform(aid, "initial");
        self.put(d, platform);
        for (i, seat) in SEATS.iter().enumerate() {
            let r = self.referee(seat, Some(lights[i]));
            self.put(d + if i == 0 { 0.1 } else { 0.2 }, r);
        }
        let mut done = att.clone();
        done["result"] = json!(if good { "good" } else { "bad" });
        let seat = |i: usize| json!({"decision": lights[i], "cards": {"red": false, "blue": false, "yellow": lights[i] == "bad"}});
        done["decisions"] = json!({"left": seat(1), "head": seat(0), "right": seat(2)});
        let result_t = d + 0.2;
        self.put(result_t, done);
        self.decisions.push((result_t, lifter.clone(), lift, n, good));
        if n < 3 {
            let w = num(&att["weight"]).unwrap_or(0.0);
            let step = match (lift, n, good) {
                (_, _, false) => 0.0,
                (Lift::Bench, 1, true) => 5.0,
                (Lift::Bench, _, true) => 2.5,
                (_, 1, true) => 10.0,
                (_, _, true) => 5.0,
            };
            let id = format!("a{}{}-{lifter}", n + 1, letter(lift));
            let mut next = self.docs.get(&id).cloned().unwrap_or_else(|| {
                json!({"_id": id, "liftName": att["liftName"], "attemptNumber": (n + 1).to_string(), "lifterId": lifter, "createDate": "2026-11-21T12:00:00-06:00"})
            });
            next["weight"] = json!(w + step);
            next["result"] = Value::Null;
            next["decisions"] = Value::Null;
            self.put(d + 0.4, next);
        }
        let next = self.pending().into_iter().next();
        let call = result_t + 1.0;
        if let Some(next) = &next {
            let p = self.platform(next, "initial");
            self.put(call, p);
        }
        for seat in SEATS {
            let r = self.referee(seat, None);
            self.put(call + 3.0, r);
        }
        let next = next?;
        let p = self.platform(&next, "started");
        self.put(call + 10.0, p);
        Some((next, call + 10.0 + 35.0))
    }

    /// The recording, then every attempt left in platform 1's session decided. The attempt on the
    /// platform at the end of the recording has had its clock running since t=867.44.
    pub fn build() -> Tail {
        let mut tail = Tail::read();
        let current = tail.docs.get(PLATFORM).and_then(|p| p["currentAttemptId"].as_str()).map(str::to_string).expect("a current attempt");
        let last = last_flight(&tail);
        let mut step = Some((current, 867.44 + 35.0));
        while let Some((aid, d)) = step {
            // A round: attempt number and lift (the id's "a3d"), and flight.
            let round = (aid.get(..3).map(str::to_string), flight_of(&tail, &aid));
            step = tail.decide(d, &aid);
            let next_round = step.as_ref().map(|(n, _)| (n.get(..3).map(str::to_string), flight_of(&tail, n)));
            if aid.get(2..3) == Some("d") && round.1 == last && next_round.as_ref() != Some(&round) {
                let t = tail.decisions.last().map_or(d, |x| x.0);
                tail.snapshots.push((t, tail.docs.clone()));
            }
        }
        tail
    }

    /// Adds the next session's first lifter on the platform and calls them at `t`.
    pub fn next_session_call(&mut self, t: f64) -> String {
        let model = self.docs.range("l".to_string().."m".to_string()).map(|(_, d)| d).find(|d| d["platformId"].as_str() == Some(PLATFORM)).cloned().expect("a lifter");
        let id = "lgennextsess1".to_string();
        let mut l = model.clone();
        l["_id"] = json!(id);
        l["name"] = json!("Next Session Lifter");
        l["team"] = json!("Test Team");
        l["session"] = json!(3);
        l["flight"] = json!("A");
        l["lot"] = json!(1);
        self.put(t, l);
        let aid = format!("a1s-{id}");
        self.put(t, json!({"_id": aid, "liftName": "squat", "attemptNumber": "1", "weight": 100, "lifterId": id, "result": null, "decisions": null}));
        let p = self.platform(&aid, "initial");
        self.put(t + 0.5, p);
        id
    }

    /// The tail as a recording file in `dir`.
    pub fn write(&self, dir: &Path) -> std::path::PathBuf {
        let path = dir.join("tail.jsonl");
        let mut text = self.lines.join("\n");
        text.push('\n');
        fs::write(&path, text).expect("the tail file");
        path
    }
}

fn flight_of(tail: &Tail, aid: &str) -> Option<String> {
    let l = tail.docs.get(aid)?["lifterId"].as_str()?;
    tail.docs.get(l)?["flight"].as_str().map(str::to_string)
}

fn last_flight(tail: &Tail) -> Option<String> {
    tail.docs.values().filter(|l| l["platformId"].as_str() == Some(PLATFORM) && num(&l["session"]) == Some(SESSION)).filter_map(|l| l["flight"].as_str().map(str::to_string)).max()
}

/// The class board worked out here from the documents alone: (lifter id, ranking total, bombed
/// out) for everyone with the division and class of `lifter`'s first entry, in the meet.
fn board(docs: &BTreeMap<String, Value>, lifter: &str) -> Vec<(String, f64, bool)> {
    let class = |l: &Value| (l["divisions"][0]["divisionId"].as_str().map(str::to_string), l["divisions"][0]["declaredAwardsWeightClassId"].as_str().map(str::to_string));
    let want = docs.get(lifter).map(class).expect("the lifter");
    let mut best: BTreeMap<(String, u8), f64> = BTreeMap::new();
    let mut finished_bad: BTreeMap<(String, u8), (u8, u8)> = BTreeMap::new();
    for a in docs.range("a".to_string().."b".to_string()).map(|(_, a)| a) {
        let (Some(l), Some(lift)) = (a["lifterId"].as_str(), a["liftName"].as_str().and_then(lift_of)) else { continue };
        let k = (l.to_string(), lift as u8);
        let decided = finished_bad.entry(k.clone()).or_default();
        if !a["result"].is_null() {
            decided.0 += 1;
        }
        if a["result"] == "good"
            && let Some(w) = num(&a["weight"])
        {
            decided.1 += 1;
            let b = best.entry(k).or_insert(0.0);
            *b = b.max(w);
        }
    }
    let mut out = Vec::new();
    for (id, l) in docs.range("l".to_string().."m".to_string()) {
        let divs = l["divisions"].as_array().cloned().unwrap_or_default();
        if !divs.iter().any(|d| (d["divisionId"].as_str().map(str::to_string), d["declaredAwardsWeightClassId"].as_str().map(str::to_string)) == want) {
            continue;
        }
        let total: f64 = (0..3u8).filter_map(|i| best.get(&(id.clone(), i))).sum();
        let bombed = (0..3u8).any(|i| finished_bad.get(&(id.clone(), i)).is_some_and(|(n, good)| *n == 3 && *good == 0));
        out.push((id.clone(), total, bombed));
    }
    out
}

/// `standings.rows` of a `state` against [`board`]: the same lifters, places 1..n, the totals
/// those documents give, and in order (not bombed out first, then by total).
fn check_rows(state: &Value, expected: &[(String, f64, bool)], what: &str) {
    let rows = state["standings"]["rows"].as_array().cloned().unwrap_or_default();
    assert_eq!(rows.len(), expected.len(), "{what}: the class has {} lifters", expected.len());
    let mut prev: Option<(bool, f64)> = None;
    for (i, r) in rows.iter().enumerate() {
        assert_eq!(r["place"].as_u64(), Some(i as u64 + 1), "{what}: places in order");
        let id = r["id"].as_str().unwrap_or_default();
        let (_, total, bombed) = expected.iter().find(|e| e.0 == id).unwrap_or_else(|| panic!("{what}: {id} is not in the class"));
        let sum: f64 = ["squat", "bench", "dead"].iter().filter_map(|k| r[*k].as_f64()).sum();
        assert!((sum - total).abs() < 0.01, "{what}: {id} has {sum}, the documents give {total}");
        assert_eq!(r["bombedOut"].as_bool(), Some(*bombed), "{what}: {id} bombed out");
        if let Some((pb, pt)) = prev {
            assert!((!pb && *bombed) || (pb == *bombed && pt >= total - 0.01), "{what}: {id} at place {} is out of order", i + 1);
        }
        prev = Some((*bombed, *total));
    }
}

/// What the run saw, second by second.
#[derive(Default)]
struct Seen {
    /// (t, scene id) of every `scene` message.
    scenes: Vec<(u64, String)>,
    /// The latest `state`, and the one in force when each scene went out.
    state: Value,
    states_at_scene: Vec<(u64, String, Value)>,
    /// (t, command) of every OBS command but screenshots.
    cmds: Vec<(u64, Cmd)>,
    stale: Vec<u64>,
}

/// One frame of `dt` with OBS's answers handed over first, then what went out recorded at `t`.
fn frame(rt: &mut rune::Runtime<App>, t: u64, dt: f64, script: &mut Script, seen: &mut Seen) {
    let mut cmds = Vec::new();
    rt.update(|s, tx| cmds = script.step(s, tx.clock() + dt));
    // Sent in the frame before this one.
    seen.cmds.extend(cmds.into_iter().map(|c| (t.saturating_sub(1), c)));
    rt.frame(dt);
    let msgs: Vec<String> = rt.state.out.captured.as_ref().map(|c| c.borrow_mut().drain(..).collect()).unwrap_or_default();
    for m in msgs {
        let v: Value = serde_json::from_str(&m).unwrap_or(Value::Null);
        match v["type"].as_str() {
            Some("state") => seen.state = v,
            Some("stale") => seen.stale.push(t),
            Some("scene") => {
                let id = v["id"].as_str().unwrap_or_default().to_string();
                seen.states_at_scene.push((t, id.clone(), seen.state.clone()));
                seen.scenes.push((t, id));
            }
            _ => {}
        }
    }
}

#[test]
fn the_end_of_a_session_plays_through_to_results_and_the_next_session() {
    let mut tail = Tail::build();
    let decided = tail.decisions.clone();
    let (last_t, last_id, last_lift, last_n, _) = decided.last().cloned().expect("decisions");
    assert_eq!((last_lift, last_n), (Lift::Dead, 3), "the last attempt is a third deadlift");
    assert!(decided.len() > 200, "the rest of the session: {} attempts", decided.len());
    let next_call_t = (last_t + 400.0).ceil();
    let newcomer = tail.next_session_call(next_call_t);
    let dir = tempfile::tempdir().expect("a temp folder");
    let lib = tempfile::tempdir().expect("a library");
    let path = tail.write(dir.path());

    let mut app = App::start();
    app.clips.keep_every = true;
    app.clips.library = lib.path().to_path_buf();
    app.out.captured = Some(RefCell::new(Vec::new()));
    crate::tests_clips::connect(&mut app);
    app.engine.desk.auto = true;
    // The round-end leaderboards and Results are checked here, not the good-lift one.
    app.engine.rules.board_on_good = false;
    let mut rt = crate::tests_obs_script::headless(app);
    let player = playback::open(&path, None, 1e-9).expect("the tail opens");
    // The recording first: one may not start while the stream is live.
    rt.update(|s, tx| {
        s.lc.rec.path = Some(path.clone());
        crate::lc_play::begin(s, player, tx.clock());
        crate::obs::handle_update(s, sd_obs::Update::Stream { live: true, secs: Some(0) }, tx.clock());
    });
    let mut script = Script::new(Some(dir.path().to_path_buf()));
    let mut seen = Seen::default();
    let mut finished_at = None;
    let end = next_call_t as u64 + 60;
    for t in 1..=end {
        if let Some(p) = &rt.state.lc.rec.player {
            p.jump_to(Duration::from_secs(t));
        }
        frame(&mut rt, t, 1.0, &mut script, &mut seen);
        if finished_at.is_none() && crate::tests::log_has(&rt.state, "Session finished.") {
            finished_at = Some(t);
        }
    }
    for _ in 0..5 {
        frame(&mut rt, end, 1.0, &mut script, &mut seen);
    }
    crate::tests_clips::settle(&mut rt);

    // Every attempt decided once, in the app's own record.
    for (_, id, lift, n, _) in &decided {
        assert!(rt.state.feed.decided.contains(&(id.clone(), *lift, *n)), "{id} {lift:?} {n} was decided");
    }
    // The session finished exactly once, at the last decision.
    let finished_at = finished_at.expect("the session finished");
    // With the lights (the hold fills the result in from them) or the result, whichever is first.
    assert!((last_t - 0.2).ceil() as u64 <= finished_at && finished_at <= last_t.ceil() as u64, "finished at {finished_at}, the last result at {last_t}");
    assert_eq!(rt.state.engine.desk.log.iter().filter(|l| l.text.starts_with("Session finished.")).count(), 1);

    // The last flight's deadlift rounds: a leaderboard after the first two, Results after the last.
    let after = |t0: f64, id: &str| seen.states_at_scene.iter().find(|(t, s, _)| *t as f64 >= t0 && s == id).cloned();
    assert_eq!(tail.snapshots.len(), 3, "three rounds of the last flight's deadlift");
    for (round_t, docs) in &tail.snapshots[..2] {
        let (t, _, state) = after(*round_t, "live-board").unwrap_or_else(|| panic!("a leaderboard after the round ending at {round_t}"));
        assert!((t as f64) < round_t + 30.0, "the leaderboard at {t}, the round ended at {round_t}");
        let current = state["currentId"].as_str().unwrap_or_default().to_string();
        check_rows(&state, &board(docs, &current), &format!("leaderboard at {t}"));
    }
    let tail_scenes: Vec<(u64, String)> = seen.scenes.iter().filter(|(t, _)| *t as f64 >= last_t).cloned().collect();
    let ids: Vec<&str> = tail_scenes.iter().map(|(_, s)| s.as_str()).collect();
    // The next session's call: Live, then Coming up for the lift change (squat after deadlift).
    assert_eq!(ids, ["replay", "results", "thanks", "live", "coming-up"], "after the last decision: {tail_scenes:?}");
    let (results_t, _, state) = after(last_t, "results").expect("Results");
    assert!((results_t as f64) < last_t + 30.0, "Results at {results_t}, the last result at {last_t}");
    assert_eq!(state["currentId"].as_str(), Some(last_id.as_str()), "the last lifter is shown");
    let last_docs = &tail.snapshots[2].1;
    check_rows(&state, &board(last_docs, &last_id), "Results");
    assert!(state["standings"]["division"].as_str().is_some_and(|d| !d.is_empty()), "the class is named");
    // Results' own time, then Thanks; nothing more until the next session's first call: Live.
    let thanks_t = tail_scenes[2].0;
    let results_s = u64::from(rt.state.engine.rules.results_s);
    assert!(thanks_t.abs_diff(results_t + results_s) <= 1, "Thanks at {thanks_t}, Results at {results_t}");
    assert_eq!(tail_scenes[3].0, (next_call_t + 0.5).ceil() as u64, "Live at the next session's call");
    let quiet: Vec<&(u64, Cmd)> = seen.cmds.iter().filter(|(t, c)| *t > thanks_t && *t < next_call_t as u64 && matches!(c, Cmd::Scene(_) | Cmd::SaveReplay(_) | Cmd::ShowReplay)).collect();
    assert!(quiet.is_empty(), "no scene or replay after the session: {quiet:?}");
    let saves = seen.cmds.iter().filter(|(t, c)| *t as f64 > last_t + 10.0 && matches!(c, Cmd::SaveReplay(_))).count();
    assert_eq!(saves, 0, "the last lift is replayed once, nothing after it");
    assert_eq!(tail_scenes[4].0, tail_scenes[3].0, "in the same update");
    assert_eq!(rt.state.engine.desk.scene, Scene::ComingUp);
    assert_eq!(seen.state["currentId"].as_str(), Some(newcomer.as_str()));
    assert!(seen.stale.is_empty(), "never stale: {:?}", seen.stale);

    // One clip, one spreadsheet row and one timestamps line per decision, the last ones included.
    let clip_asks = seen.cmds.iter().filter(|(_, c)| *c == Cmd::SaveClip).count();
    let lines = &rt.state.marks.by_lifter;
    assert_eq!(clip_asks, lines.len(), "a clip asked for each attempt decided while live");
    let day = crate::clips::day_dir(lib.path(), rt.state.lc.meet_name().unwrap_or(&rt.state.meet_name), &crate::clips::wall_now().0);
    let rows: Vec<Vec<String>> = crate::tests_clips::csv(&day.join(crate::clips::CSV)).into_iter().skip(1).collect();
    assert_eq!(rows.len(), lines.len(), "one row per attempt");
    for (k, (_, _, lift, n, good)) in decided.iter().rev().take(5).enumerate() {
        let line = &lines[lines.len() - 1 - k];
        let want = format!(" - {} {n} - ", lift.label());
        assert!(line.contains(&want), "timestamps line {line} for {lift:?} {n}");
        // A no-lift's line ends with its reasons when the cards are known.
        assert!(if *good { line.ends_with(" - good") } else { line.contains(" - no lift") }, "{line}");
        let row = rows.iter().rev().nth(k).expect("a row");
        assert_eq!((row[7].as_str(), row[8].as_str(), row[11].as_str()), (lift.label(), n.to_string().as_str(), if *good { "good" } else { "no lift" }));
        assert!(row[15].ends_with(".mkv"), "the last rows have their clip");
    }
}
