//! "Run the Auto test" (Meet setup, Practice without a meet): three invented flights go through
//! squat, bench and deadlift in the simulator (`sd_core::Sim::auto_test`) so every Automation
//! rule fires at least once, with a checklist of what was really seen (`autotest_check.rs`).
//!
//! * Like the demo meet it is mutually exclusive with the demo, a rehearsal, a recorded meet and
//!   a LiftingCast connection, refused while OBS reports the stream live
//!   (`rehearsal::REFUSED`), off at every start and never saved. Its simulator is the demo's
//!   (`App::demo`); the banners and the Rehearsal panel treat it as one.
//! * Auto is switched on for it (one log line) and put back as it was when it stops.
//! * The simulator's scripted moments reach the engine as LiftingCast's would: its break timer
//!   as `Event::BreakTimer` each time the value changes (as `lc.rs` sends it), and its pause in
//!   the data through the same rule as `lc::check_age`: `Event::DataLost` once the silence
//!   reaches `rules.stale_s`, the LiftingCast light Down with the seconds, `Event::DataBack`
//!   when data comes again and the demo's amber light back. Each is announced in the log first.
//! * Lifter history: while it runs `App::lifters` is a stand-in holding the invented history
//!   (`autotest_history.rs`) with no folder, so no lookup file is read or written; the app's own
//!   lifter state waits here and is put back exactly when the test stops (only the settings
//!   changed meanwhile, such as the lifter card rule, are kept). The lookup and "Fetch meet
//!   histories" are refused ([`NO_LOOKUP`]).
//! * Nothing reaches LiftingCast, Attempt (`attempt_live::blocked` refuses while a demo runs),
//!   the timings log (it only takes LiftingCast's reads) or the timestamps (`timestamps.rs`
//!   ignores the test).
//! * When the meet is over and Results then Thanks have played (or had their time), one summary
//!   line is logged (`autotest_check::summary`).

use sd_core::{Effect, Event, Sim};
use sd_model::{Command, Link, Roster};

use crate::dispatch::{clear_meet, dispatch, meet_changed};
use crate::lifters::{Lifters, Starter};
use crate::state::{App, Demo};

/// Why the lookup (and the meet history fetch) is refused while the test runs.
pub const NO_LOOKUP: &str = "Not looked up. The Auto test's lifters are invented. Stop the Auto test first.";

/// Seconds after the last lift before the summary is logged even if Thanks never went on air
/// (beyond the Results time).
const FINISH_SPARE_S: f64 = 40.0;

/// The test's state beside the simulator.
pub struct Tour {
    /// The app's own lifter state, put back on stop.
    held: Lifters,
    held_roster: Option<Roster>,
    auto_before: bool,
    touched_before: bool,
    /// The break timer value last sent to the engine.
    timer_sent: Option<u32>,
    /// `Event::DataLost` was dispatched and `Event::DataBack` has not followed.
    data_lost: bool,
    /// The simulator was silent at the last step.
    was_silent: bool,
    /// What has been seen.
    pub check: crate::autotest_check::Check,
    /// Rune clock when the last lift was over.
    done_at: Option<f64>,
    /// The summary line was logged.
    pub finished: bool,
}

pub fn running(app: &App) -> bool {
    app.tour.is_some()
}

/// The stand-in lifter state for the test: `real`'s settings and "today", the invented history,
/// no folder (no file path at all) and a lookup starter with no answers.
fn sandbox(real: &Lifters) -> Lifters {
    let mut l = Lifters::new();
    l.starter = Starter::fake(std::collections::BTreeMap::new());
    l.runner = real.runner;
    l.today = real.today;
    l.cache = crate::autotest_history::cache(real);
    copy_settings(&mut l, real);
    l
}

/// The lifter settings the settings file keeps, copied from `from` when they differ.
fn copy_settings(to: &mut Lifters, from: &Lifters) {
    to.on_stream = from.on_stream;
    to.formula = from.formula;
    to.card = from.card;
    to.card_s = from.card_s;
    if to.meet_state.text != from.meet_state.text {
        to.meet_state.replace_text(&from.meet_state.text);
    }
}

/// Auto test On: everything else simulated or live stops, the simulator starts at its first
/// lifter, Auto goes on.
pub fn start(app: &mut App, clock: f64) {
    if running(app) {
        return;
    }
    if let Some(why) = crate::rehearsal::refused(app) {
        app.say(format!("Auto test not started. {why}"));
        return;
    }
    let Some(sim) = Sim::auto_test(sd_core::sim::tour::SEED) else {
        app.say("Auto test not started. Its invented meet could not be built.");
        return;
    };
    if app.demo.is_some() {
        crate::dispatch::stop_demo(app);
    }
    if app.lc.rec.playing() {
        crate::lc_play::stop(app, clock);
    }
    if app.lc.running() || app.lc.live_meet {
        crate::lc::disconnect(app, clock);
    }
    clear_meet(app);
    let held_roster = app.feed.roster.take();
    let stand_in = sandbox(&app.lifters);
    let held = std::mem::replace(&mut app.lifters, stand_in);
    app.feed.roster = sim.roster().cloned();
    let auto_before = app.engine.desk.auto;
    app.tour = Some(Tour {
        held,
        held_roster,
        auto_before,
        touched_before: app.persist.auto_touched,
        timer_sent: None,
        data_lost: false,
        was_silent: false,
        check: crate::autotest_check::Check::default(),
        done_at: None,
        finished: false,
    });
    app.say("Auto test on. Three invented flights run by themselves. Nothing is sent to LiftingCast.");
    if !auto_before {
        dispatch(app, Event::Command(Command::SetAuto(true)), clock);
        app.say("Auto test: Auto switched on for the test. It goes back off when the test stops.");
    }
    let first = sim.meet.clone();
    let mut demo = Demo::new();
    demo.sim = sim;
    meet_changed(app, first, clock);
    app.demo = Some(demo);
    app.status.liftingcast = Link::Warn;
    app.status.stale_secs = None;
}

/// Auto test Off: the simulator stops, the app's own lifter state and roster come back and Auto
/// goes back to what it was.
pub fn stop(app: &mut App, clock: f64) {
    let Some(t) = app.tour.take() else { return };
    app.demo = None;
    clear_meet(app);
    if t.timer_sent.is_some() {
        // The engine's break timer state ends with the test.
        app.lc.break_timer = None;
        dispatch(app, Event::BreakTimer(None), clock);
    }
    if t.data_lost {
        // As `lc::end_session`: lifter data counts as fresh again; with no meet nothing is sent.
        app.out.perform(vec![Effect::LifterData(true)], crate::effects::replay_speed_pct(&app.engine.rules), clock);
        app.out.state_due = false;
    }
    app.feed.roster = t.held_roster;
    let stand_in = std::mem::replace(&mut app.lifters, t.held);
    copy_settings(&mut app.lifters, &stand_in);
    if app.engine.desk.auto != t.auto_before {
        dispatch(app, Event::Command(Command::SetAuto(t.auto_before)), clock);
    }
    app.persist.auto_touched = t.touched_before;
    if !app.lc.live_meet {
        app.status.liftingcast = Link::Unknown;
        app.status.stale_secs = None;
    }
    app.say("Auto test off. No meet connected.");
}

/// From `dispatch::advance_sim`, after each simulator step: the break timer and the data's age
/// reach the engine as LiftingCast's would (see the module docs).
pub fn on_sim(app: &mut App, sim: &Sim, clock: f64) {
    let Some(t) = app.tour.as_ref() else { return };
    let (timer_sent, was_silent, data_lost) = (t.timer_sent, t.was_silent, t.data_lost);
    let timer = sim.break_timer();
    if timer != timer_sent {
        if let Some(t) = app.tour.as_mut() {
            t.timer_sent = timer;
        }
        if timer.is_some() && timer_sent.is_none() {
            app.say("Auto test: a LiftingCast break timer starts now.");
            // As `lc.rs`: a break, so the pace starts over after it.
            app.feed.pace.clear();
        }
        // As `lc.rs`: the Now dock shows it in place of the lifter's clock.
        app.lc.break_timer = timer;
        dispatch(app, Event::BreakTimer(timer), clock);
    }
    // Whole seconds of silence, as `lc::check_age` counts the data's age.
    let age = sim.silence().map(|s| s.floor() as u32);
    let stale_s = app.engine.rules.stale_s;
    if age.is_some() && !was_silent {
        let how = if app.engine.rules.stale { format!("Lifter graphics should hide after {stale_s} s.") } else { "The rule for no data is off, so lifter graphics stay.".to_string() };
        app.say(format!("Auto test: the data pauses for {:.0} s. {how}", sd_core::sim::tour::SILENCE_S));
    }
    let late = age.is_some_and(|a| a >= stale_s);
    let mut lost = data_lost;
    if late && !lost {
        lost = true;
        if let Some(t) = app.tour.as_mut() {
            t.data_lost = true;
        }
        dispatch(app, Event::DataLost, clock);
    } else if !late && lost {
        lost = false;
        if let Some(t) = app.tour.as_mut() {
            t.data_lost = false;
        }
        dispatch(app, Event::DataBack, clock);
        // Back to the demo's amber "Simulated" light.
        app.status.liftingcast = Link::Warn;
        app.status.stale_secs = None;
    }
    if lost {
        app.status.liftingcast = Link::Down;
        app.status.stale_secs = age;
    }
    if let Some(t) = app.tour.as_mut() {
        t.was_silent = age.is_some();
    }
}

/// From `dispatch::advance_sim`, once per poll: the summary line when the meet is over and its
/// Results then Thanks have played, or had their time.
pub fn after_sim(app: &mut App, done: bool, clock: f64) {
    let (results_on, results_s) = (app.engine.rules.results, f64::from(app.engine.rules.results_s));
    let Some(t) = app.tour.as_mut() else { return };
    if !done || t.finished {
        return;
    }
    let at = *t.done_at.get_or_insert(clock);
    let thanks = t.check.seen(crate::autotest_check::Item::Results) || !results_on;
    if thanks || clock - at >= results_s + FINISH_SPARE_S {
        t.finished = true;
        let line = crate::autotest_check::summary(app);
        app.say(line);
    }
}
