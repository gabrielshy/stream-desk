//! The app-level soak: the whole three-hour recording, each platform in turn, through the app's
//! real poll (`dispatch::poll`, as `tests_e2e.rs` plays it, the recording stepped a second at a
//! time) with Auto on, "Keep every lift" into a temp library, the replay wipe on with a pack that
//! declares one, and OBS answered by [`Script`] like the real one. A Panic is pressed once during a
//! replay two thirds in, held 45 s and returned from.
//!
//! Skipped unless `SD_SOAK=1` and the recording exists. The recording has REAL names: nothing
//! here prints or stores one. Lifter names and team names are replaced by ids (or "<team>") in
//! every line written, and the temp folders (clips, lifts.csv) are deleted at the end. Run it
//! optimised: `SD_SOAK=1 cargo test --release -p stream-desk soak -- --nocapture`. The summary goes
//! to `.frugal-fable/soak-app/summary.txt`.
//!
//! Checked throughout: no panic; every overlay `state` has a `currentId` that is in `lifters`;
//! `stale` only goes out with no lifter on the platform; every decision gets one `SaveClip`
//! (within the replay delay and a frame) and one `lifts.csv` row; every replay ends within its
//! footage on screen plus the wipe allowance; every wipe `cover` is followed by `reveal` or
//! `clear` within the pack's `maxHoldMs`; after Panic only the allowed OBS commands go out; the
//! activity log never has the same line more than 3 times in 10 s; and the app's lists and queues
//! are counted at the start and the end. Referee cards: every `state` with lights has a
//! `decision` with three `refs`, and a no-lift's has `reasons`; the per-colour card totals over
//! the red lights of every attempt decided (from `last.decision`) equal the raw recording's,
//! counted apart from the JSON lines ([`raw_cards`]); during each replay `last` (and its
//! `decision`) is the replayed attempt.

use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::fmt::Write as _;
use std::path::Path;
use std::time::{Duration, Instant};

use serde_json::Value;

use sd_core::Event;
use sd_liftingcast::{Update, playback};
use sd_model::{Command, LogLine};
use sd_obs::Cmd;

use crate::state::App;
use crate::tests_obs_script::{Script, headless};

const RECORDING: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../.frugal-fable/liftingcast/recordings/tx-collegiate-state-2026-11-21.jsonl");
const SUMMARY: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../.frugal-fable/soak-app/summary.txt");
/// Frames per recorded second.
const STEPS: u32 = 4;
const DT: f64 = 1.0 / STEPS as f64;
const WIPE: sd_theme::Wipe = sd_theme::Wipe { cover_ms: 450, reveal_ms: 450, max_hold_ms: 3000 };
const PANIC_HOLD_S: f64 = 45.0;

/// OBS commands that may go out while Panic is on (none changes what is on air).
fn allowed_in_panic(c: &Cmd) -> bool {
    matches!(
        c,
        Cmd::Panic
            | Cmd::StopReplay
            | Cmd::MuteVenueMic(_)
            | Cmd::SaveClip
            | Cmd::RecordChapter(_)
            | Cmd::SetReplayShow(_)
            | Cmd::SetReplayBack(_)
            | Cmd::SetReplaySpeed(_)
            | Cmd::SetCleanReplay(_)
            | Cmd::TestConnection
            | Cmd::Screenshot { .. }
    )
}

/// The command's name only (a chapter carries a lifter's name).
fn cmd_name(c: &Cmd) -> String {
    let s = format!("{c:?}");
    s.split(['(', ' ', '{']).next().unwrap_or_default().to_string()
}

#[derive(Default)]
struct Run {
    platform: String,
    secs: u64,
    frames: u64,
    states: u64,
    stale: u64,
    decisions: u64,
    /// Attempts decided a second time (a re-lift: the result cleared and given again).
    redecided: u64,
    clip_asks: u64,
    csv_rows: usize,
    replays: u64,
    replay_max_s: f64,
    replay_limit_s: f64,
    covers: u64,
    cover_max_s: f64,
    panic_cmds: u64,
    /// When Panic was pressed and returned from, and every OBS command between (names only).
    panic_window: Option<(f64, f64)>,
    panic_seen: BTreeMap<String, u64>,
    clip_delay_max_s: f64,
    slowest_frame_ms: f64,
    scenes: BTreeMap<String, u64>,
    memory: Vec<(String, String)>,
    anomalies: Vec<String>,
    /// States with lights, and the no-lifts among them (with reasons).
    lit_states: u64,
    no_lift_states: u64,
    /// Per decided attempt (lifter, lift, number): the last `last.decision.refs` seen.
    attempt_refs: BTreeMap<String, Value>,
    /// States sent during a replay, and those whose `last` was the replayed attempt.
    replay_states: u64,
    replay_last_ok: u64,
    /// The raw recording's: attempts decided, red lights, red-light cards (red, blue, yellow).
    raw: (usize, usize, [usize; 3]),
}

/// What the run is waiting for.
#[derive(Default)]
struct Watch {
    replay_since: Option<f64>,
    cover_since: Option<f64>,
    decided_at: VecDeque<f64>,
    log_seen: Vec<LogLine>,
    recent: VecDeque<(f64, String)>,
    panic_at: Option<f64>,
    /// `Cmd::Panic` has gone out (commands before it in the same frame do not count).
    panic_sent: bool,
    panic_done: bool,
    /// The attempt in `last` when the replay went on air.
    replayed: Option<String>,
}

fn key_of(v: &Value) -> String {
    format!("{}/{}/{}", v["id"].as_str().unwrap_or("?"), v["lift"].as_str().unwrap_or("?"), v["attempt"])
}

/// The card checks on one `state` (see the module docs).
fn cards(app: &App, run: &mut Run, w: &Watch, v: &Value, now: f64) {
    if v["lights"].is_array() {
        run.lit_states += 1;
        let d = &v["decision"];
        if d["refs"].as_array().map(Vec::len) != Some(3) {
            run.anomaly(app, now, "a state with lights and no decision with three refs");
        }
        if d["result"] == "bad" {
            run.no_lift_states += 1;
            if !d["reasons"].as_array().is_some_and(|r| !r.is_empty()) {
                run.anomaly(app, now, "a no-lift decision with no reasons");
            }
        }
    } else if v.get("decision").is_some() {
        run.anomaly(app, now, "decision without lights");
    }
    let last = &v["last"];
    if last["lights"].is_array() {
        match last["decision"]["refs"].as_array() {
            Some(r) if r.len() == 3 => {
                run.attempt_refs.insert(key_of(last), last["decision"]["refs"].clone());
            }
            _ => run.anomaly(app, now, "last with lights and no last.decision"),
        }
    }
    if let Some(k) = &w.replayed
        && app.engine.desk.replay
    {
        run.replay_states += 1;
        let same = key_of(last) == *k && (last["decision"].is_null() || last["decision"]["result"] == last["result"]);
        if same {
            run.replay_last_ok += 1;
        } else {
            run.anomaly(app, now, "during a replay, last is not the replayed attempt");
        }
    }
}

/// Over the red lights of `refs` per attempt: red lights and (red, blue, yellow) card totals.
fn app_cards(refs: &BTreeMap<String, Value>) -> (usize, [usize; 3]) {
    let mut out = (0, [0; 3]);
    for r in refs.values().flat_map(|r| r.as_array().cloned().unwrap_or_default()) {
        if r["good"] == false {
            out.0 += 1;
            for (i, c) in ["red", "blue", "yellow"].iter().enumerate() {
                out.1[i] += usize::from(r["cards"].as_array().is_some_and(|l| l.iter().any(|x| x == c)));
            }
        }
    }
    out
}

/// The raw recording, read apart from the app: every attempt of a lifter on `platform` whose
/// result went from unset to set during the recording, with its final `decisions`; counted over
/// the red lights: (attempts, red lights, cards red / blue / yellow).
fn raw_cards(platform: &str) -> (usize, usize, [usize; 3]) {
    let text = std::fs::read_to_string(RECORDING).unwrap_or_default();
    let mut docs: HashMap<String, Value> = HashMap::new();
    let mut decided: std::collections::HashSet<String> = std::collections::HashSet::new();
    for line in text.lines() {
        let Ok(r) = serde_json::from_str::<Value>(line) else { continue };
        match r["kind"].as_str() {
            Some("snapshot") => {
                for d in r["docs"].as_array().into_iter().flatten() {
                    if let Some(id) = d["_id"].as_str() {
                        docs.insert(id.to_string(), d.clone());
                    }
                }
            }
            Some("change") => {
                let Some(id) = r["id"].as_str() else { continue };
                if r["deleted"] == true {
                    docs.remove(id);
                    continue;
                }
                let before = docs.get(id).is_some_and(|d| d["result"].is_string());
                if id.starts_with('a') && !before && r["doc"]["result"].is_string() {
                    decided.insert(id.to_string());
                }
                docs.insert(id.to_string(), r["doc"].clone());
            }
            _ => {}
        }
    }
    let mut out = (0, 0, [0; 3]);
    let mut by_key = BTreeMap::new();
    for id in &decided {
        let Some(a) = docs.get(id) else { continue };
        let lifter = a["lifterId"].as_str().and_then(|l| docs.get(l));
        if lifter.and_then(|l| l["platformId"].as_str()) != Some(platform) {
            continue;
        }
        out.0 += 1;
        let n = a["attemptNumber"].as_str().map_or_else(|| a["attemptNumber"].to_string(), str::to_string);
        let key = format!("{}/{}/{n}", a["lifterId"].as_str().unwrap_or("?"), a["liftName"].as_str().unwrap_or("?"));
        let mut refs = Vec::new();
        for pos in ["left", "head", "right"] {
            let d = &a["decisions"][pos];
            let cards: Vec<&str> = ["red", "blue", "yellow"].into_iter().filter(|c| d["cards"][*c] == true).collect();
            refs.push(serde_json::json!({"good": d["decision"] != "bad", "cards": cards}));
            if d["decision"] == "bad" {
                out.1 += 1;
                for (i, c) in ["red", "blue", "yellow"].iter().enumerate() {
                    out.2[i] += usize::from(d["cards"][*c] == true);
                }
            }
        }
        by_key.insert(key, Value::from(refs));
    }
    RAW_KEYS.with(|k| *k.borrow_mut() = by_key);
    out
}

thread_local! {
    /// The raw recording's refs per decided attempt (id/lift/number), for the per-attempt diff.
    static RAW_KEYS: RefCell<BTreeMap<String, Value>> = const { RefCell::new(BTreeMap::new()) };
}

/// Attempts whose app `last.decision` refs differ from the raw recording's (ids only).
fn card_diffs(app_refs: &BTreeMap<String, Value>) -> Vec<String> {
    let strip = |v: &Value| -> Vec<(bool, Vec<String>)> {
        v.as_array().into_iter().flatten().map(|r| (r["good"] != false, r["cards"].as_array().into_iter().flatten().filter_map(|c| c.as_str().map(String::from)).collect())).collect()
    };
    RAW_KEYS.with(|raw| {
        let raw = raw.borrow();
        let mut out = Vec::new();
        for (k, v) in app_refs {
            match raw.get(k) {
                Some(r) if strip(r) == strip(v) => {}
                Some(r) => out.push(format!("{k}: app {:?} raw {:?}", strip(v), strip(r))),
                None => out.push(format!("{k}: not decided in the raw recording")),
            }
        }
        for k in raw.keys().filter(|k| !app_refs.contains_key(*k)) {
            out.push(format!("{k}: no last.decision seen in the app"));
        }
        out
    })
}

/// `text` with every lifter and team name the roster knows replaced by the id (or "<team>").
fn redact(app: &App, text: &str) -> String {
    let mut out = text.to_string();
    if let Some(r) = &app.feed.roster {
        let mut names: Vec<(&str, String)> = r.entrants.iter().map(|e| (e.name.as_str(), e.lifter_id.clone())).collect();
        names.extend(r.entrants.iter().map(|e| (e.team.as_str(), "<team>".to_string())));
        names.sort_by_key(|(n, _)| std::cmp::Reverse(n.len()));
        for (n, id) in names.into_iter().filter(|(n, _)| n.len() > 1) {
            out = out.replace(n, &id);
        }
    }
    out
}

fn current_id(app: &App) -> String {
    app.meet.as_ref().and_then(|m| m.current_id.clone()).unwrap_or_else(|| "none".into())
}

impl Run {
    fn anomaly(&mut self, app: &App, t: f64, what: impl Into<String>) {
        if self.anomalies.len() < 200 {
            let line = format!("t={t:.2} platform={} current={} {}", self.platform, current_id(app), redact(app, &what.into()));
            self.anomalies.push(line);
        }
    }
}

/// The new log lines since `seen` (the log is newest first, capped): matched on the newest lines
/// seen last time.
fn new_lines(log: &[LogLine], seen: &[LogLine]) -> usize {
    if seen.is_empty() {
        return log.len();
    }
    let m = seen.len().min(8);
    (0..=log.len().saturating_sub(m)).find(|k| log[*k..*k + m] == seen[..m]).unwrap_or(log.len())
}

fn memory(app: &App, script: &Script) -> Vec<(String, String)> {
    let (pending, awaiting) = app.clips.queued();
    [
        ("log lines", app.engine.desk.log.len()),
        ("timers", app.out.timers.len()),
        ("engine scene queue", app.engine.queued_scenes()),
        ("clips pending", pending),
        ("clip answers awaited", awaiting),
        ("clips written list", app.clips.written.len()),
        ("decided set", app.feed.decided.len()),
        ("timestamp lines", app.marks.by_lifter.len()),
        ("chapter marks", app.marks.marks.len()),
        ("replay clips kept", app.obs_form.own_clips.len()),
        ("pace window", app.feed.pace.len()),
        ("OBS answers waiting", script.waiting()),
        ("overlay feedback", app.out.feedback.len()),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_string(), v.to_string()))
    .collect()
}

/// One frame: OBS's answers handed over, the frame, then everything that went out checked.
fn frame(rt: &mut rune::Runtime<App>, script: &mut Script, run: &mut Run, w: &mut Watch, now: f64) {
    let mut cmds = Vec::new();
    rt.update(|s, tx| cmds = script.step(s, tx.clock() + DT));
    let started = Instant::now();
    rt.frame(DT);
    let ms = started.elapsed().as_secs_f64() * 1000.0;
    run.slowest_frame_ms = run.slowest_frame_ms.max(ms);
    run.frames += 1;
    let app = &rt.state;
    for c in &cmds {
        if *c == Cmd::SaveClip {
            run.clip_asks += 1;
            match w.decided_at.pop_front() {
                Some(d) => {
                    let delay = now - d;
                    run.clip_delay_max_s = run.clip_delay_max_s.max(delay);
                    let limit = f64::from(app.engine.rules.replay_delay_s) + 2.0 * DT;
                    if delay > limit + 1e-6 {
                        run.anomaly(app, now, format!("SaveClip {delay:.2} s after its decision (limit {limit:.2} s)"));
                    }
                }
                None => run.anomaly(app, now, "SaveClip with no decision waiting"),
            }
        }
        if w.panic_at.is_some() && *c == Cmd::Panic {
            w.panic_sent = true;
        }
        if w.panic_sent && !w.panic_done {
            *run.panic_seen.entry(cmd_name(c)).or_default() += 1;
        }
        if w.panic_sent && !w.panic_done && !allowed_in_panic(c) {
            run.panic_cmds += 1;
            run.anomaly(app, now, format!("OBS command {} while Panic is on", cmd_name(c)));
        }
    }
    let msgs: Vec<String> = app.out.captured.as_ref().map(|c| c.borrow_mut().drain(..).collect()).unwrap_or_default();
    for m in msgs {
        let v: Value = serde_json::from_str(&m).unwrap_or(Value::Null);
        match v["type"].as_str() {
            Some("state") => {
                run.states += 1;
                cards(app, run, w, &v, now);
                let id = v["currentId"].as_str();
                let listed = id.is_some_and(|id| v["lifters"].as_array().is_some_and(|ls| ls.iter().any(|l| l["id"].as_str() == Some(id))));
                if !listed {
                    run.anomaly(app, now, format!("state with currentId {id:?} not in lifters"));
                }
            }
            Some("stale") => {
                run.stale += 1;
                let lifter = app.meet.as_ref().and_then(|m| m.current()).is_some();
                if lifter && app.out.lifter_data {
                    run.anomaly(app, now, "stale sent with a lifter on the platform and fresh data");
                }
            }
            Some("scene") => {
                let id = v["id"].as_str().unwrap_or_default().to_string();
                *run.scenes.entry(id.clone()).or_default() += 1;
                if let Some(since) = w.replay_since.take() {
                    let secs = now - since;
                    run.replay_max_s = run.replay_max_s.max(secs);
                    if secs > run.replay_limit_s {
                        run.anomaly(app, now, format!("replay on air {secs:.2} s (limit {:.2} s), then {id}", run.replay_limit_s));
                    }
                }
                if id != "replay" {
                    w.replayed = None;
                }
                if id == "replay" {
                    run.replays += 1;
                    w.replay_since = Some(now);
                    w.replayed = app.feed.last.as_ref().map(|l| format!("{}/{}/{}", l.id, serde_json::to_value(l.lift).unwrap_or_default().as_str().unwrap_or("?"), l.attempt));
                }
            }
            Some("wipe") => match v["phase"].as_str() {
                Some("cover") => {
                    run.covers += 1;
                    if w.cover_since.replace(now).is_some() {
                        run.anomaly(app, now, "a second cover before reveal or clear");
                    }
                }
                Some("reveal" | "clear") => {
                    if let Some(since) = w.cover_since.take() {
                        let held = now - since;
                        run.cover_max_s = run.cover_max_s.max(held);
                        if held > f64::from(WIPE.max_hold_ms) / 1000.0 {
                            run.anomaly(app, now, format!("wipe covered {held:.2} s"));
                        }
                    }
                }
                _ => {}
            },
            _ => {}
        }
    }
    if let Some(since) = w.cover_since
        && now - since > f64::from(WIPE.max_hold_ms) / 1000.0 + DT
    {
        run.anomaly(app, now, "wipe cover with no reveal or clear in time");
        w.cover_since = None;
    }
    // The activity log: new lines, and none more than 3 times in 10 s.
    let log = &app.engine.desk.log;
    let fresh = new_lines(log, &w.log_seen);
    for l in log[..fresh].iter().rev() {
        w.recent.push_back((now, l.text.clone()));
    }
    while w.recent.front().is_some_and(|(t, _)| now - t > 10.0) {
        w.recent.pop_front();
    }
    let mut counts: HashMap<&str, usize> = HashMap::new();
    for (_, text) in &w.recent {
        *counts.entry(text.as_str()).or_default() += 1;
    }
    let repeated: Vec<String> = counts.into_iter().filter(|(_, n)| *n > 3).map(|(t, n)| format!("log line {n} times in 10 s: {t}")).collect();
    for r in repeated {
        run.anomaly(app, now, r);
        w.recent.clear();
    }
    w.log_seen = log.iter().take(8).cloned().collect();
}

fn play(platform: &str, root: &Path) -> Run {
    let lib = root.join(format!("library-{platform}"));
    let clips = root.join(format!("clips-{platform}"));
    for d in [&lib, &clips] {
        std::fs::create_dir_all(d).expect("a temp folder");
    }
    let mut app = App::start();
    app.clips.keep_every = true;
    app.clips.library = lib.clone();
    app.packs.active = Some(crate::scenes::pack_with(Some(WIPE)));
    app.out.captured = Some(RefCell::new(Vec::new()));
    crate::tests_clips::connect(&mut app);
    app.engine.desk.auto = true;
    let mut rt = headless(app);
    let player = playback::open(RECORDING, Some(platform.to_string()), 1e-9).expect("the recording opens");
    let secs = player.duration().as_secs() + 30;
    rt.update(|s, tx| crate::lc_play::begin(s, player, tx.clock()));
    // Live only once the recording plays: the app refuses to start one while the stream is live.
    rt.update(|s, _| crate::obs::handle_update(s, sd_obs::Update::Stream { live: true, secs: Some(0) }, 0.0));
    let mut script = Script::new(Some(clips));
    let wipe = crate::wipe::Timing { cover_ms: WIPE.cover_ms, reveal_ms: WIPE.reveal_ms, max_hold_ms: WIPE.max_hold_ms };
    let mut run = Run { platform: platform.to_string(), secs, ..Run::default() };
    run.replay_limit_s = crate::effects::replay_on_screen_s(&rt.state.engine.rules) + 2.0 * wipe.cut_s() + crate::wipe::OUT_CONFIRM_S + 2.0 * DT;
    let mut w = Watch::default();
    let mut start_memory = None;
    for t in 1..=secs {
        if let Some(p) = &rt.state.lc.rec.player {
            p.jump_to(Duration::from_secs(t));
        }
        for k in 0..STEPS {
            let now = t as f64 - 1.0 + f64::from(k + 1) * DT;
            // A decision is a timestamps line (one per attempt decided, re-lifts included).
            let (lines, keys) = (rt.state.marks.by_lifter.len(), rt.state.feed.decided.len());
            frame(&mut rt, &mut script, &mut run, &mut w, now);
            let fresh = rt.state.marks.by_lifter.len() - lines;
            for _ in 0..fresh {
                run.decisions += 1;
                w.decided_at.push_back(now);
            }
            run.redecided += (fresh - (rt.state.feed.decided.len() - keys).min(fresh)) as u64;
            // Panic once, during a replay two thirds in; back to Live and Auto on 45 s later.
            if w.panic_at.is_none() && t * 3 >= secs * 2 && rt.state.engine.desk.replay {
                w.panic_at = Some(now);
                // Panic ends the replay: the overlay hears no scene until the return.
                w.replay_since = None;
                rt.update(|s, tx| crate::dispatch::dispatch(s, Event::Command(Command::Panic), tx.clock()));
            } else if let Some(at) = w.panic_at
                && !w.panic_done
                && now - at >= PANIC_HOLD_S
            {
                w.panic_done = true;
                run.panic_window = Some((at, now));
                rt.update(|s, tx| {
                    for c in [Command::ReturnToLive, Command::ConfirmReturn, Command::SetAuto(true)] {
                        crate::dispatch::dispatch(s, Event::Command(c), tx.clock());
                    }
                });
            }
        }
        if t == 60 {
            start_memory = Some(memory(&rt.state, &script));
        }
    }
    crate::tests_clips::settle(&mut rt);
    let end_memory = memory(&rt.state, &script);
    let start_memory = start_memory.unwrap_or_default();
    run.memory = end_memory.iter().map(|(k, v)| (k.clone(), format!("{} -> {v}", start_memory.iter().find(|(s, _)| s == k).map_or("?", |(_, x)| x.as_str())))).collect();
    if w.panic_at.is_none() {
        run.anomaly(&rt.state, secs as f64, "no replay two thirds in: Panic was not pressed");
    }
    if !w.decided_at.is_empty() {
        let n = w.decided_at.len();
        run.anomaly(&rt.state, secs as f64, format!("{n} decisions never got a SaveClip"));
    }
    let day = crate::clips::day_dir(&lib, rt.state.lc.meet_name().unwrap_or(&rt.state.meet_name), &crate::clips::wall_now().0);
    let csv = day.join(crate::clips::CSV);
    run.csv_rows = if csv.exists() { crate::tests_clips::csv(&csv).len().saturating_sub(1) } else { 0 };
    if run.csv_rows as u64 != run.decisions {
        let (rows, decisions) = (run.csv_rows, run.decisions);
        run.anomaly(&rt.state, secs as f64, format!("{rows} spreadsheet rows for {decisions} decisions"));
    }
    if run.clip_asks != run.decisions {
        let (asks, decisions) = (run.clip_asks, run.decisions);
        run.anomaly(&rt.state, secs as f64, format!("{asks} clip requests for {decisions} decisions"));
    }
    run.raw = raw_cards(platform);
    let (reds, colours) = app_cards(&run.attempt_refs);
    if (run.attempt_refs.len(), reds, colours) != run.raw {
        let msg = format!("cards: app {} attempts, {reds} red lights, {colours:?}; raw {:?}", run.attempt_refs.len(), run.raw);
        run.anomaly(&rt.state, secs as f64, msg);
        for d in card_diffs(&run.attempt_refs) {
            run.anomaly(&rt.state, secs as f64, format!("cards differ: {d}"));
        }
    }
    run
}

fn platforms() -> Vec<String> {
    let player = playback::open(RECORDING, None, 1e-9).expect("the recording opens");
    let mut ids: Vec<(String, String)> = Vec::new();
    for u in player.drain() {
        if let Update::Platforms(list) | Update::Info(sd_liftingcast::MeetInfo { platforms: list, .. }) = u {
            ids = list.into_iter().map(|p| (p.name, p.id)).collect();
        }
    }
    ids.sort();
    ids.into_iter().map(|(_, id)| id).collect()
}

fn report(runs: &[Run], wall_s: f64) -> String {
    let mut s = String::new();
    let _ = writeln!(s, "App-level soak: the three-hour recording through dispatch::poll, {STEPS} frames per recorded second.");
    let _ = writeln!(s, "Auto on, Keep every lift on (temp library, deleted after), wipe on (coverMs 450, maxHoldMs 3000), scripted OBS. Ids only.");
    let _ = writeln!(s, "Wall time {wall_s:.0} s.\n");
    for r in runs {
        let _ = writeln!(s, "platform {}: {} s played, {} frames, slowest frame {:.1} ms", r.platform, r.secs, r.frames, r.slowest_frame_ms);
        let _ = writeln!(s, "  overlay states {} (all with currentId in lifters unless listed below), stale {}", r.states, r.stale);
        let _ = writeln!(s, "  decisions {} (of them re-lifts decided again: {}), clip requests {}, lifts.csv rows {}, slowest clip request {:.2} s after its decision", r.decisions, r.redecided, r.clip_asks, r.csv_rows, r.clip_delay_max_s);
        let _ = writeln!(s, "  replays {}, longest on air {:.2} s (limit {:.2} s), wipe covers {}, longest cover {:.2} s (maxHold 3.00 s)", r.replays, r.replay_max_s, r.replay_limit_s, r.covers, r.cover_max_s);
        if let Some((a, b)) = r.panic_window {
            let seen: Vec<String> = r.panic_seen.iter().map(|(k, v)| format!("{k} {v}")).collect();
            let _ = writeln!(s, "  Panic pressed at t={a:.2} during a replay, Return to live and Confirm at t={b:.2}; OBS commands from the Panic on: {}", seen.join(", "));
        }
        let _ = writeln!(s, "  OBS commands while Panic was on that change what is on air: {}", r.panic_cmds);
        let scenes: Vec<String> = r.scenes.iter().map(|(k, v)| format!("{k} {v}")).collect();
        let _ = writeln!(s, "  scene messages: {}", scenes.join(", "));
        let (reds, colours) = app_cards(&r.attempt_refs);
        let _ = writeln!(s, "  cards: states with lights {}, no-lift states {} (each with decision, 3 refs, non-empty reasons unless listed below)", r.lit_states, r.no_lift_states);
        let _ = writeln!(s, "  cards: app last.decision over {} attempts: red lights {reds}, cards red {} blue {} yellow {}", r.attempt_refs.len(), colours[0], colours[1], colours[2]);
        let _ = writeln!(s, "  cards: raw recording over {} attempts decided: red lights {}, cards red {} blue {} yellow {}", r.raw.0, r.raw.1, r.raw.2[0], r.raw.2[1], r.raw.2[2]);
        let _ = writeln!(s, "  replays: {} states during replays, {} with last = the replayed attempt", r.replay_states, r.replay_last_ok);
        let _ = writeln!(s, "  memory (after 60 s -> at the end):");
        for (k, v) in &r.memory {
            let _ = writeln!(s, "    {k}: {v}");
        }
        let _ = writeln!(s, "  anomalies: {}", r.anomalies.len());
        for a in &r.anomalies {
            let _ = writeln!(s, "    {a}");
        }
        s.push('\n');
    }
    s
}

#[test]
fn soak_the_three_hour_recording_through_the_app() {
    if std::env::var("SD_SOAK").as_deref() != Ok("1") || !Path::new(RECORDING).exists() {
        return;
    }
    let started = Instant::now();
    let root = tempfile::tempdir().expect("a temp folder");
    let mut runs = Vec::new();
    // A panic's message could quote the recording: it is never printed.
    let hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(|_| {}));
    let list = std::panic::catch_unwind(platforms).unwrap_or_default();
    for p in list {
        let platform = p.clone();
        let dir = root.path().to_path_buf();
        match std::panic::catch_unwind(move || play(&platform, &dir)) {
            Ok(run) => runs.push(run),
            Err(_) => runs.push(Run { platform: p, anomalies: vec!["PANIC: the run stopped (message not shown: it may carry data from the recording)".into()], ..Run::default() }),
        }
    }
    std::panic::set_hook(hook);
    let text = report(&runs, started.elapsed().as_secs_f64());
    let path = Path::new(SUMMARY);
    std::fs::create_dir_all(path.parent().expect("a folder")).expect("the soak-app folder");
    std::fs::write(path, &text).expect("the summary");
    println!("{text}");
    drop(root);
    assert!(runs.len() >= 2, "both platforms played");
}
