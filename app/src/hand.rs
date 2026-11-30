//! "Step by hand" for a rehearsal or the demo meet (the Live desk's Rehearsal panel,
//! `ui/rehearsal_panel.rs`): the operator stages a case instead of waiting for the simulator.
//!
//! Every action is a command on the simulator (`sd_core::sim::hand`); the simulator's new meet
//! then goes through `dispatch::meet_changed` exactly as simulated data does, so the overlay,
//! Automation, replays, clips and the Now dock react as they would live. Nothing is written to
//! LiftingCast or sent anywhere outside the app. Every action is logged ("Rehearsal: set the bar
//! to 207.5 kg for a squat PR."). Hand changes live in the simulator and in [`Hand`], which go
//! when the rehearsal or the demo stops. Refused, like the rehearsal itself, while OBS reports the
//! stream live (`rehearsal::refused`).
//!
//! [`skip`] ("Skip to the last lift of this flight", in "Run by itself") is the one control here
//! for the roster mode while the simulator runs by itself.
//!
//! Quick sets: "Set a lift PR" is the best on record in the lift plus one increment (2.5 kg or
//! 5 lb), only for a lifter whose history is shown; "Set a total PR" the smallest weight whose
//! total beats the best total on record, with the lifter's best of the other two lifts today;
//! "Move up" the smallest weight above the bar's whose place if good is better
//! (`sd_core::sim::{lift_pr_weight, total_pr_weight, move_up_weight}`).

use sd_core::contract::Record;
use sd_core::sim::{lift_pr_weight, move_up_weight, total_pr_weight};
use sd_model::{Card, Cards, Lift, RefCall, RefPos};

use crate::state::App;
use crate::ui::now::kg;

/// The panel's own state, kept with the demo (so it goes when the demo or rehearsal stops).
#[derive(Clone, Debug, PartialEq)]
pub struct Hand {
    /// The per-referee editor's draft.
    pub refs: [RefCall; 3],
    /// `flags.record` while set by hand.
    pub record: Option<Record>,
}

impl Default for Hand {
    fn default() -> Self {
        let white = |pos| RefCall { pos, good: true, cards: Cards::default() };
        Hand { refs: RefPos::ALL.map(white), record: None }
    }
}

pub fn active(app: &App) -> bool {
    app.demo.as_ref().is_some_and(|d| d.sim.is_hand())
}

/// The increment: 5 lb at a pound meet, else 2.5 kg.
pub fn step(app: &App) -> f32 {
    if app.lc.unit() == "lb" { 5.0 } else { 2.5 }
}

/// Runs `f` on the simulator, then feeds its meet (and roster) through the app's usual path and
/// logs `line` (prefixed "Rehearsal: "). Refused while the stream is live.
fn act(app: &mut App, clock: f64, line: &str, f: impl FnOnce(&mut sd_core::Sim) -> bool) -> bool {
    if let Some(why) = crate::rehearsal::refused(app) {
        app.say(format!("Rehearsal controls refused. {why}"));
        return false;
    }
    let Some(mut demo) = app.demo.take() else { return false };
    let ok = f(&mut demo.sim);
    let meet = demo.sim.meet.clone();
    if let Some(r) = demo.sim.roster() {
        app.feed.roster = Some(r.clone());
    }
    app.demo = Some(demo);
    if ok {
        if app.meet.as_ref() != Some(&meet) {
            crate::dispatch::meet_changed(app, meet, clock);
        } else {
            crate::overlay_state::send(app, clock);
        }
        if !line.is_empty() {
            app.say(format!("Rehearsal: {line}"));
        }
    }
    ok
}

/// "Run by itself" | "Step by hand".
pub fn set_hand(app: &mut App, on: bool, clock: f64) {
    if on && let Some(why) = crate::rehearsal::refused(app) {
        app.say(format!("Step by hand refused. {why}"));
        return;
    }
    let line = if on { "step by hand. The simulator waits for the panel." } else { "running by itself again." };
    act(app, clock, line, |s| {
        s.set_hand(on);
        true
    });
    if !on && let Some(d) = app.demo.as_mut() {
        d.hand.record = None;
    }
}

fn name_of(app: &App, id: &str) -> String {
    app.meet.as_ref().and_then(|m| m.lifters.iter().find(|l| l.id == id)).map_or_else(|| id.to_owned(), |l| l.name.clone())
}

pub fn select(app: &mut App, id: &str, clock: f64) {
    let line = format!("{} on the platform.", name_of(app, id));
    let id = id.to_owned();
    act(app, clock, &line, |s| s.select(&id));
}

pub fn step_lifter(app: &mut App, back: bool, clock: f64) {
    act(app, clock, "", |s| s.step_lifter(back));
    if let Some(l) = app.meet.as_ref().and_then(|m| m.current()) {
        let line = format!("Rehearsal: {} on the platform.", l.name);
        app.say(line);
    }
}

/// The weight on the bar now, for the lifter on the platform.
pub fn bar(app: &App) -> Option<f32> {
    let m = app.meet.as_ref()?;
    m.current()?.attempts.of(m.lift)[usize::from(m.attempt.clamp(1, 3) - 1)].weight
}

pub fn set_weight(app: &mut App, w: f32, why: &str, clock: f64) {
    let unit = app.lc.unit();
    let line = format!("set the bar to {} {unit}{why}.", kg(w));
    act(app, clock, &line, |s| s.set_weight(w));
}

pub fn nudge(app: &mut App, up: bool, clock: f64) {
    let st = step(app);
    if let Some(w) = bar(app) {
        set_weight(app, if up { w + st } else { (w - st).max(st) }, "", clock);
    }
}

pub fn clock(app: &mut App, what: Option<u32>, start: bool, clock_now: f64) {
    match (what, start) {
        (Some(s), _) => act(app, clock_now, &format!("clock set to {}:{:02}.", s / 60, s % 60), |sim| {
            sim.set_clock(s);
            true
        }),
        (None, true) => act(app, clock_now, "clock started.", |sim| {
            sim.start_clock();
            true
        }),
        (None, false) => act(app, clock_now, "clock stopped.", |sim| {
            sim.stop_clock();
            true
        }),
    };
}

/// "Depth: left, head." or "Good lift." for the log.
fn said(app: &App, calls: &[RefCall; 3]) -> String {
    let lift = app.meet.as_ref().map_or(Lift::Squat, |m| m.lift);
    let reds = calls.iter().filter(|c| !c.good).count();
    if reds < 2 {
        return if reds == 0 { "good lift, three white lights.".into() } else { "good lift with one dissent.".into() };
    }
    format!("no lift. {}", crate::reasons::words(&app.reasons.table, lift, Some(calls)))
}

pub fn decide(app: &mut App, calls: [RefCall; 3], clock: f64) {
    let line = said(app, &calls);
    act(app, clock, &line, |s| s.decide(calls));
}

pub fn clear_decision(app: &mut App, clock: f64) {
    // The overlay's decision hold ends, and the attempt may be decided (and replayed) again.
    app.feed.hold = None;
    if let Some(m) = app.meet.as_ref()
        && let Some(id) = m.current_id.clone()
    {
        app.feed.decided.remove(&(id, m.lift, m.attempt.clamp(1, 3)));
    }
    act(app, clock, "decision cleared: the same attempt can be shown again.", |s| s.clear_decision());
}

pub fn jump(app: &mut App, lift: Lift, round: u8, clock: f64) {
    let line = format!("jumped to {}, round {round}; earlier attempts filled in as good.", lift.label().to_lowercase());
    if !act(app, clock, &line, |s| s.jump(lift, round)) {
        app.say(format!("Rehearsal: nobody takes the {} here.", lift.label().to_lowercase()));
    }
}

/// "Skip to the last lift of this flight" (Run by itself, a rehearsal or the Auto test):
/// `Sim::skip`, then the attempts it filled in are marked decided (no clip, `last` or hold for
/// them) and the meet goes through `dispatch::meet_skipped`, so only the call of the flight's
/// last lifter reaches the engine. Refused while the stream is live.
pub fn skip(app: &mut App, clock: f64) {
    let who = if crate::autotest::running(app) { "Auto test" } else { "Rehearsal" };
    if let Some(why) = crate::rehearsal::refused(app) {
        app.say(format!("{who}: Skip refused. {why}"));
        return;
    }
    let Some(mut demo) = app.demo.take() else { return };
    let before = demo.sim.roster().cloned();
    let ok = demo.sim.skip();
    let meet = demo.sim.meet.clone();
    let after = demo.sim.roster().cloned();
    app.demo = Some(demo);
    if !ok {
        app.say(format!("{who}: nothing to skip. The last lift of this flight is on the platform or done."));
        return;
    }
    if let (Some(b), Some(a)) = (&before, &after) {
        for e in &a.entrants {
            let Some(o) = b.first_entry(&e.lifter_id) else { continue };
            for lift in Lift::ALL {
                for (n, (was, now)) in (1u8..).zip(o.attempts.of(lift).iter().zip(e.attempts.of(lift))) {
                    if was.result.is_none() && now.result.is_some() {
                        app.feed.decided.insert((e.lifter_id.clone(), lift, n));
                    }
                }
            }
        }
    }
    app.feed.roster = after;
    app.say(format!("{who}: skipped to the last lift of flight {} in the {}. The attempts before it count as good.", meet.flight, meet.lift.label().to_lowercase()));
    crate::dispatch::meet_skipped(app, meet, clock);
}

/// `flags.record`: none, state, American, none, ...
pub fn cycle_record(app: &mut App, clock: f64) {
    let Some(d) = app.demo.as_mut() else { return };
    d.hand.record = match d.hand.record {
        None => Some(Record::State),
        Some(Record::State) => Some(Record::American),
        _ => None,
    };
    let word = match d.hand.record {
        Some(Record::State) => "state record attempt",
        Some(Record::American) => "American record attempt",
        _ => "no record attempt",
    };
    app.say(format!("Rehearsal: {word}."));
    crate::overlay_state::send(app, clock);
}

/// The record flag set by hand, while hand mode is on.
pub fn record(app: &App) -> Option<Option<Record>> {
    app.demo.as_ref().filter(|d| d.sim.is_hand()).map(|d| d.hand.record)
}

// ---------------------------------------------------------------- the editor and presets

pub fn toggle_light(app: &mut App, i: usize) {
    if let Some(d) = app.demo.as_mut() {
        let r = &mut d.hand.refs[i.min(2)];
        r.good = !r.good;
        if r.good {
            r.cards = Cards::default();
        } else if r.cards.is_empty() {
            r.cards.red = true;
        }
    }
}

/// A card on a red light: two colours allowed; a third press of a colour clears it.
pub fn toggle_card(app: &mut App, i: usize, card: Card) {
    let Some(d) = app.demo.as_mut() else { return };
    let r = &mut d.hand.refs[i.min(2)];
    if r.good {
        return;
    }
    let on = r.cards.has(card);
    if !on && r.cards.list().count() >= 2 {
        return;
    }
    match card {
        Card::Red => r.cards.red = !on,
        Card::Blue => r.cards.blue = !on,
        Card::Yellow => r.cards.yellow = !on,
    }
}

fn cards(list: &[Card]) -> Cards {
    Cards { red: list.contains(&Card::Red), blue: list.contains(&Card::Blue), yellow: list.contains(&Card::Yellow) }
}

/// The four one-press presets for `lift`: (name, calls). The main colour is red (depth or bar
/// not to chest or lockout for the lift); bench splits use yellow, as most bench no-lifts are.
pub fn presets(app: &App, lift: Lift) -> Vec<(String, [RefCall; 3])> {
    let t = &app.reasons.table;
    let red = crate::reasons::text(t, lift, Card::Red).0;
    let main = if lift == Lift::Bench { Card::Yellow } else { Card::Red };
    let mk = |v: [(bool, &[Card]); 3]| [0, 1, 2].map(|i| RefCall { pos: RefPos::ALL[i], good: v[i].0, cards: cards(v[i].1) });
    vec![
        (format!("{red}, all three"), mk([(false, &[Card::Red]), (false, &[Card::Red]), (false, &[Card::Red])])),
        ("Split 2 to 1".into(), mk([(false, &[main]), (true, &[]), (false, &[main])])),
        ("Two colours on one referee".into(), mk([(false, &[Card::Red]), (true, &[]), (false, &[Card::Red, Card::Blue])])),
        ("Good with one dissent".into(), mk([(true, &[]), (false, &[main]), (true, &[])])),
    ]
}

// ---------------------------------------------------------------- quick sets

/// The lifter on the platform's shown history: its best in `lift` and best total, in the meet's
/// units. `Err(reason)` when there is none.
fn history(app: &App) -> Result<(Option<f32>, Option<f32>), String> {
    let id = app.meet.as_ref().and_then(|m| m.current_id.clone()).ok_or("No lifter on the platform.")?;
    let roster = crate::lifters::roster(app).ok_or("No lifter history in the demo meet: rehearse with a meet's roster.")?;
    let (shows, profile) = crate::history::verdict(app, roster, &id);
    match (shows, profile) {
        (crate::history::Shows::Shown(_), Some(p)) => {
            let lift = app.meet.as_ref().map_or(Lift::Squat, |m| m.lift);
            Ok((p.best.of(lift), p.best.total))
        }
        _ => Err("This lifter's history is not shown: pick one whose history is, or set one to Always show on the Lifters tab.".into()),
    }
}

/// "Set a lift PR": (weight, words) or why not.
pub fn lift_pr(app: &App) -> Result<f32, String> {
    let (best, _) = history(app)?;
    lift_pr_weight(best, step(app)).ok_or_else(|| "No best on record in this lift.".into())
}

/// "Set a total PR".
pub fn total_pr(app: &App) -> Result<f32, String> {
    let (_, total) = history(app)?;
    let m = app.meet.as_ref().ok_or("No meet.")?;
    let id = m.current_id.as_deref().ok_or("No lifter on the platform.")?;
    let shown = crate::overlay_state::real(app).ok_or("No meet.")?;
    let e = shown.roster.first_entry(id).ok_or("This lifter is not in the roster.")?;
    let others: Vec<Option<f32>> = Lift::ALL.into_iter().filter(|l| *l != m.lift).map(|l| sd_core::standings::roster::best(e, l)).collect();
    total_pr_weight(total, [others[0], others[1]], step(app)).ok_or_else(|| "Needs a total on record and a good lift in each of the other two lifts (jump to the deadlift).".into())
}

/// "Move up": (weight, place at the bar's weight, place at the new weight).
pub fn move_up(app: &App) -> Result<(f32, u32, u32), String> {
    let m = app.meet.as_ref().ok_or("No meet.")?;
    let id = m.current_id.clone().ok_or("No lifter on the platform.")?;
    let w = bar(app).ok_or("No weight on the bar.")?;
    let shown = crate::overlay_state::real(app).ok_or("No meet.")?;
    move_up_weight(&shown.roster, &id, m.lift, m.attempt, w, step(app), w * 2.0 + 100.0).ok_or_else(|| "First in class at this weight already: no place to gain.".into())
}

// ---------------------------------------------------------------- scenarios

/// A lifter of the flight whose history is shown.
fn shown_lifter(app: &App) -> Option<String> {
    let roster = crate::lifters::roster(app)?;
    let m = app.meet.as_ref()?;
    m.lifters.iter().find(|l| matches!(crate::history::verdict(app, roster, &l.id).0, crate::history::Shows::Shown(_))).map(|l| l.id.clone())
}

const NO_SHOWN: &str = "No lifter with shown history in this flight: set one to Always show on the Lifters tab.";

/// The scenario buttons: (key, name).
pub const SCENARIOS: [(&str, &str); 8] = [
    ("rank-pr", "Rank change with a lift PR"),
    ("total-pr", "Total PR on a third deadlift"),
    ("depth", "No lift on depth"),
    ("split", "Split decision"),
    ("dissent", "Good lift with a dissent"),
    ("record", "Record attempt"),
    ("flight-intro", "First lifter of a flight (flight intro)"),
    ("leaderboard", "Last lift of a round (leaderboard)"),
];

/// Stages scenario `key` and says what to look for.
pub fn scenario(app: &mut App, key: &str, clock: f64) {
    if !active(app) {
        set_hand(app, true, clock);
        if !active(app) {
            return;
        }
    }
    let look = |app: &mut App, s: &str| app.say(format!("Rehearsal: look for {s}"));
    let lift = app.meet.as_ref().map_or(Lift::Squat, |m| m.lift);
    match key {
        "rank-pr" => {
            let Some(id) = shown_lifter(app) else { return app.say(format!("Rehearsal: {NO_SHOWN}")) };
            select(app, &id, clock);
            let pr = lift_pr(app).ok();
            let up = move_up(app).ok().map(|u| u.0);
            match pr.into_iter().chain(up).reduce(f32::max) {
                Some(w) => {
                    set_weight(app, w, " for a lift PR and a better place", clock);
                    look(app, "\"if successful\" moving up and the PR tag on the lifter bar.");
                }
                None => app.say("Rehearsal: no PR or place to set for this lifter."),
            }
        }
        "total-pr" => {
            jump(app, Lift::Dead, 3, clock);
            let Some(id) = shown_lifter(app) else { return app.say(format!("Rehearsal: {NO_SHOWN}")) };
            select(app, &id, clock);
            match total_pr(app) {
                Ok(w) => {
                    set_weight(app, w, " for a total PR", clock);
                    look(app, "the total PR on the lifter bar; decide it good to see last.pr.");
                }
                Err(why) => app.say(format!("Rehearsal: {why}")),
            }
        }
        "depth" => {
            if lift != Lift::Squat {
                jump(app, Lift::Squat, 1, clock);
            }
            let calls = presets(app, Lift::Squat)[0].1;
            decide(app, calls, clock);
            look(app, "three red lights with red cards and the depth reason.");
        }
        "split" => {
            let calls = presets(app, lift)[1].1;
            decide(app, calls, clock);
            look(app, "two red lights, one white, and the reason under them.");
        }
        "dissent" => {
            let calls = presets(app, lift)[3].1;
            decide(app, calls, clock);
            look(app, "a good lift with one red light and its card, and no reason.");
        }
        "record" => {
            if record(app).flatten() != Some(Record::American) {
                cycle_record(app, clock);
                if record(app).flatten() != Some(Record::American) {
                    cycle_record(app, clock);
                }
            }
            look(app, "the record attempt tag (flags.record).");
        }
        "flight-intro" => {
            let next = match lift {
                Lift::Squat => Lift::Bench,
                Lift::Bench => Lift::Dead,
                Lift::Dead => Lift::Squat,
            };
            jump(app, next, 1, clock);
            look(app, "the flight intro (Automation) when the new lift's first lifter is called.");
        }
        "leaderboard" => {
            let last = app.meet.as_ref().and_then(|m| m.lifters.last().map(|l| l.id.clone()));
            if let Some(id) = last {
                select(app, &id, clock);
            }
            let calls = Hand::default().refs;
            decide(app, calls, clock);
            let (lift, round) = app.meet.as_ref().map_or((Lift::Squat, 1), |m| (m.lift, m.attempt));
            if round < 3 {
                jump(app, lift, round + 1, clock);
            }
            look(app, "the leaderboard between rounds (Automation).");
        }
        _ => {}
    }
}
