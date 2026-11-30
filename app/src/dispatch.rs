//! The one way the desk changes: [`dispatch`] hands an event to `sd_core::Engine` and performs
//! the effects it returns. Every UI handler and hotkey sends `Event::Command` through it.
//!
//! [`poll`] (Rune's `AppSpec::poll`, before every frame, headless too) feeds the engine
//! everything that is not an operator action: the demo meet's changes while it is on, the
//! simulated OBS's replay answers, due `Effect::After` timers and `Event::Second`, the
//! LiftingCast reader's updates (`lc::poll`) and the OBS client's (`obs::poll`), both
//! non-blocking channel drains, and the settings work's results (`persist::poll`, which also
//! starts a debounced save on a background thread), a theme pack upload's result
//! (`pack::poll`), a settings export or import (`settings_io::poll`) and the Stream Deck link's commands and state (`deck_link::poll`, last). It
//! also resends the overlay `state` while lifter data is fresh, ends the overlay's decision hold
//! when its time is up, and tells an overlay that connects what the server does not replay
//! (`overlay_state.rs`). No file or network I/O happens
//! here; `Server::send` does not block.

use rune::Tx;
use sd_core::{Event, MeetEvent, Timer, diff};
use sd_model::{Desk, Link, LogLine, MeetState, Scene};

use crate::state::{App, Demo};
use crate::ui::now::kg;

/// Most `Event::Second`s fed in one poll (after a long stall the rest are dropped).
const MAX_SECONDS_PER_POLL: u32 = 3600;
/// Most 1 s simulator steps in one poll.
const MAX_SIM_STEPS_PER_POLL: u32 = 600;
/// How often the simulator is advanced while the window is otherwise idle (Rune seconds).
const SIM_WAKE_S: f64 = 0.25;
/// How often the LiftingCast reader is drained, and its data age checked, while it runs.
const LC_WAKE_S: f64 = 0.25;

/// Runs one event through the engine and performs its effects in order. `clock` is Rune's
/// clock (`Tx::clock`); it schedules `Effect::After` timers and the simulated replay. A change of
/// lifter data (`Effect::LifterData`) sends `state` or `stale` (`overlay_state::send`); a break
/// going on air clears the pace.
///
/// For the replay: a `SaveReplay` is anchored at the decision for an auto replay
/// (`Timer::ReplayDue`), at `clock` for the Replay key, and looks back as far as that lift asks
/// (`obs_replay::back_for_save`); the wipe (`wipe.rs`) is told whether it
/// applies, which way back applies, and that a replay the next lifter's clock cuts leaves with a
/// plain cut.
pub fn dispatch(app: &mut App, event: Event, clock: f64) {
    dispatch_noted(app, event, clock, None);
}

/// [`dispatch`], with the reasons a lift was turned down (`reasons::words`) put into the engine's
/// "No lift." line: "No lift. Depth: left, head. Replay queued."
fn dispatch_noted(app: &mut App, event: Event, clock: f64, reasons: Option<&str>) {
    let time = app.log_clock.now();
    let (command, auto, scene) = (matches!(event, Event::Command(_)), app.engine.desk.auto, app.engine.desk.scene);
    let auto_replay = matches!(event, Event::Timer(Timer::ReplayDue(_)));
    let anchor = if auto_replay { app.out.decision_at } else { None };
    app.out.save_back = Some(crate::obs_replay::back_for_save(app, auto_replay));
    let plain_exit = matches!(event, Event::Timer(Timer::ReplayCutoff(_)) | Event::Meet(MeetEvent::ClockStarted));
    let from_break = matches!(event, Event::BreakTimer(_));
    // The engine's own log lines are taken apart for a moment so the saved log gets each once.
    let earlier = std::mem::take(&mut app.engine.desk.log);
    let mut effects = app.engine.handle(event, &time);
    if app.tour.is_some() {
        crate::autotest_check::on_effects(app, from_break, &effects);
    }
    let mut fresh = std::mem::replace(&mut app.engine.desk.log, earlier);
    if let Some(why) = reasons {
        for l in fresh.iter_mut().filter(|l| l.text.starts_with(NO_LIFT)) {
            l.text = format!("{NO_LIFT} {why}{}", &l.text[NO_LIFT.len()..]);
        }
    }
    if !fresh.is_empty() {
        for l in fresh.iter().rev() {
            app.logfile.line(&l.text);
        }
        app.engine.desk.log.splice(0..0, fresh);
        app.engine.desk.log.truncate(sd_core::engine::LOG_CAP);
    }
    if command && app.engine.desk.auto != auto {
        // The saved "Auto when the app opens" no longer overrides the operator's choice.
        app.persist.auto_touched = true;
    }
    if app.engine.desk.scene == Scene::Break && scene != Scene::Break {
        app.feed.pace.clear();
        crate::timestamps::on_break(app);
    }
    app.out.save_anchor = Some(anchor.unwrap_or(clock));
    app.out.wipe.applies = crate::wipe::applies(app);
    app.out.wipe.exit = crate::wipe::exit(app);
    let was_plain = app.out.wipe.plain_exit;
    app.out.wipe.plain_exit |= plain_exit;
    crate::audio::keep_venue_mic(app, &mut effects);
    app.out.perform(effects, crate::effects::replay_speed_pct(&app.engine.rules), clock);
    app.out.wipe.plain_exit = was_plain;
    if app.out.state_due {
        crate::overlay_state::send(app, clock);
    }
    for answer in std::mem::take(&mut app.out.feedback) {
        dispatch(app, answer, clock);
    }
}

/// The engine's log line for a no-lift starts so.
const NO_LIFT: &str = "No lift.";

/// "Mateo Villarreal called. Squat, attempt 2, 205 kg." for the lifter now on the platform, in
/// the meet's `unit` ("kg" or "lb").
pub fn called_line(meet: &MeetState, unit: &str) -> Option<String> {
    let l = meet.current()?;
    let slot = usize::from(meet.attempt).checked_sub(1).filter(|i| *i < 3)?;
    let what = format!("{} called. {}, attempt {}", l.name, meet.lift.label(), meet.attempt);
    Some(match l.attempts.of(meet.lift)[slot].weight {
        Some(w) => format!("{what}, {} {unit}.", kg(w)),
        None => format!("{what}."),
    })
}

/// A new meet snapshot: diff it against the last, log a newly called lifter, update the meet and
/// the "If successful" place, feed each change to the engine and send the overlay `state`
/// (`overlay_state::on_meet` first keeps the decision hold, `last` and the pace, and puts the
/// session end the roster shows in place of `diff`'s). The first snapshot after no meet has
/// nothing to diff against (no events); its lifter on the platform is logged as called.
pub fn meet_changed(app: &mut App, next: MeetState, clock: f64) {
    changed(app, next, clock, |_| true);
}

/// A skip to a flight's last attempt (`hand::skip`): [`meet_changed`], passing on only the call,
/// a lift change, a flight start and a clock start. The attempts the skip filled in are not
/// decisions anyone saw: no replay, leaderboard, results or clip for them (the caller marks them
/// decided first).
pub fn meet_skipped(app: &mut App, next: MeetState, clock: f64) {
    changed(app, next, clock, |e| matches!(e, MeetEvent::LifterCalled | MeetEvent::LiftChanged | MeetEvent::FlightStarted | MeetEvent::ClockStarted));
}

fn changed(app: &mut App, next: MeetState, clock: f64, keep: fn(&MeetEvent) -> bool) {
    let first = app.meet.is_none();
    let was_on = app.meet.as_ref().and_then(|m| m.current_id.clone());
    let mut events = diff(app.meet.as_ref(), &next);
    events.retain(keep);
    let found = crate::overlay_state::on_meet(app, &next, &mut events, clock);
    let called = if first || events.contains(&MeetEvent::LifterCalled) { called_line(&next, app.lc.unit()) } else { None };
    // The reasons for the "No lift." line: the decided attempt's cards, else the lights' on the bar.
    let (lift, calls) = found.as_ref().filter(|f| f.calls.is_some()).map_or((next.lift, next.calls), |f| (f.lift, f.calls));
    let why = crate::reasons::words(&app.reasons.table, lift, calls.as_ref());
    // Lift clips, timestamps and chapters, while the previous snapshot is still `app.meet`.
    let decided = found.as_ref().map(|f| crate::clips::decided(app, f));
    crate::clips::on_meet(app, decided.as_ref(), clock);
    crate::timestamps::on_meet(app, &next, &events, decided.as_ref());
    crate::obs_record::on_meet(app, &next, &events);
    app.meet = Some(next);
    app.if_successful = crate::overlay_state::place_text(app);
    if let Some(line) = called {
        app.say(line);
    }
    if events.contains(&MeetEvent::Decision { good: true }) {
        // The good-lift leaderboard needs a rival in the decided lifter's class: the lifter
        // `decided.rs` found, else the one on the platform before this update.
        let id = found.as_ref().map(|f| f.lifter.id.clone()).or(was_on);
        app.engine.class_rival = id.is_none_or(|id| crate::overlay_state::class_rival(app, &id));
    }
    for e in events {
        let note = (e == MeetEvent::Decision { good: false } && !why.is_empty()).then_some(why.as_str());
        dispatch_noted(app, Event::Meet(e), clock, note);
    }
    crate::overlay_state::send(app, clock);
}

/// No meet any more: the lifters, the place, the hold, `last` and the overlay `state` resend are
/// cleared, and the overlay is told `stale`. The LiftingCast roster stays (`lc::end_session`
/// drops it).
pub fn clear_meet(app: &mut App) {
    app.meet = None;
    app.if_successful = None;
    app.feed.clear_meet();
    crate::overlay_state::send_stale(app);
}

/// Meet setup's "Run a demo meet" On: the simulator starts at its first lifter. A live
/// LiftingCast session or a recording that plays stops first (the three are mutually
/// exclusive). Never saved (the app always starts with it off).
pub fn start_demo(app: &mut App, clock: f64) {
    if app.demo.is_some() && !crate::autotest::running(app) {
        return;
    }
    if let Some(why) = crate::rehearsal::refused(app) {
        app.say(format!("Demo meet not started. {why}"));
        return;
    }
    // The Auto test runs on the demo's simulator: it stops first.
    crate::autotest::stop(app, clock);
    if app.lc.rec.playing() {
        crate::lc_play::stop(app, clock);
    }
    if app.lc.running() || app.lc.live_meet {
        crate::lc::disconnect(app, clock);
    }
    let demo = Demo::new();
    clear_meet(app);
    app.say("Demo meet on. An invented flight runs by itself. Nothing is sent to LiftingCast.");
    meet_changed(app, demo.sim.meet.clone(), clock);
    app.demo = Some(demo);
    app.status.liftingcast = Link::Warn;
    app.status.stale_secs = None;
}

/// "Run a demo meet" Off: the simulator stops and its invented lifters are cleared. A rehearsal
/// stops through `rehearsal::stop` instead, which brings the live meet back.
pub fn stop_demo(app: &mut App) {
    // No clock here: the poll's next second stands in for it.
    let clock = app.next_second.map_or(0.0, |n| (n - 1.0).max(0.0));
    if crate::rehearsal::running(app) {
        crate::rehearsal::stop(app, clock);
        return;
    }
    if crate::autotest::running(app) {
        crate::autotest::stop(app, clock);
        return;
    }
    if app.demo.take().is_none() {
        return;
    }
    clear_meet(app);
    if !app.lc.live_meet {
        app.status.liftingcast = Link::Unknown;
        app.status.stale_secs = None;
    }
    app.say("Demo meet off. No meet connected.");
}

/// Advances the simulated meet by the real time since the last poll (times the speed), in
/// steps of at most 1 s so `diff` sees every change. True when the meet changed.
pub(crate) fn advance_sim(app: &mut App, clock: f64) -> bool {
    let Some(mut demo) = app.demo.take() else { return false };
    let mut changed = false;
    if let Some(last) = demo.last {
        let mut left = ((clock - last) * demo.speed).max(0.0);
        let mut steps = 0;
        while left > 0.0 && steps < MAX_SIM_STEPS_PER_POLL {
            let step = left.min(1.0);
            left -= step;
            steps += 1;
            if demo.sim.advance(step as f32) {
                changed = true;
                // A rehearsal's whole roster follows the simulated meet.
                if let Some(r) = demo.sim.roster() {
                    app.feed.roster = Some(r.clone());
                }
                meet_changed(app, demo.sim.meet.clone(), clock);
            }
            if app.tour.is_some() {
                crate::autotest::on_sim(app, &demo.sim, clock);
            }
        }
    }
    if app.tour.is_some() {
        crate::autotest::after_sim(app, demo.sim.is_done(), clock);
    }
    demo.last = Some(clock);
    app.demo = Some(demo);
    changed
}

/// What the view reads of the desk, without cloning the whole log every poll: the newest line
/// and the length stand for it.
fn desk_mark(d: &Desk) -> (Desk, usize, Option<LogLine>) {
    let fields = Desk {
        auto: d.auto,
        auto_paused: d.auto_paused,
        scene: d.scene,
        graphics: d.graphics,
        panic: d.panic,
        timer_left: d.timer_left,
        replay: d.replay,
        log: Vec::new(),
    };
    (fields, d.log.len(), d.log.first().cloned())
}

/// `AppSpec::poll`. True when anything the view reads changed.
pub fn poll(app: &mut App, clock: f64, tx: &mut Tx) -> bool {
    let desk_before = desk_mark(&app.engine.desk);
    let mut changed = advance_sim(app, clock);
    changed |= crate::lc::poll(app, clock);
    let (obs_changed, obs_wake) = crate::obs::poll(app, clock);
    changed |= obs_changed;
    let (persist_changed, persist_wake) = crate::persist::poll(app, clock);
    changed |= persist_changed;
    let (pack_changed, pack_wake) = crate::pack::poll(app, clock);
    changed |= pack_changed;
    let (transfer_changed, transfer_wake) = crate::settings_io::poll(app, clock);
    changed |= transfer_changed;
    changed |= crate::sponsors::sync(app);
    let (logo_changed, logo_wake) = crate::sponsors::poll(app, clock);
    changed |= logo_changed;
    let (commentary_changed, commentary_wake) = crate::commentary::poll(app, clock);
    changed |= commentary_changed;
    let (lifters_changed, lifters_wake) = crate::lifters::poll(app, clock);
    changed |= lifters_changed;
    let (reg_changed, reg_wake) = crate::registration::poll(app, clock);
    changed |= reg_changed;
    // The Meet setup tab shows how many overlays are connected. Without a server (headless runs
    // and tests) the count is left as it is, as the Stream Deck light is.
    let clients = app.out.server.as_ref().map(|s| s.clients());
    if clients.is_some() && clients != app.out.clients_seen {
        let joined = clients > app.out.clients_seen;
        app.out.clients_seen = clients;
        changed = true;
        if joined {
            crate::overlay_state::on_connect(app);
        }
    }

    if let Some(answer) = app.out.obs.answer(clock, crate::effects::replay_on_screen_s(&app.engine.rules)) {
        dispatch(app, answer, clock);
    }
    for timer in app.out.due_timers(clock) {
        dispatch(app, Event::Timer(timer), clock);
    }
    // After the timers: a replay due now is asked for before the clip of the same lift.
    let (clips_changed, clips_wake) = crate::clips::poll(app, clock);
    changed |= clips_changed;
    changed |= crate::timings::poll(app);
    let (live_changed, live_wake) = crate::attempt_live::poll(app, clock);
    changed |= live_changed;
    if let Some(why) = app.logfile.poll() {
        app.say(why);
        changed = true;
    }
    let mut next = *app.next_second.get_or_insert(clock + 1.0);
    let mut ticks = 0;
    while clock >= next && ticks < MAX_SECONDS_PER_POLL {
        dispatch(app, Event::Second, clock);
        next += 1.0;
        ticks += 1;
    }
    if clock >= next {
        next = clock + 1.0;
    }
    app.next_second = Some(next);
    crate::overlay_state::tick(app, clock);
    crate::overlay_state::resend(app, clock);
    // Last, so the deck sees this poll's changes.
    let (deck_changed, deck_wake) = crate::deck_link::poll(app, clock);
    changed |= deck_changed;

    let wakes = [
        Some(next),
        app.out.next_state_at,
        crate::overlay_state::next_due(app),
        app.out.obs.next_due(clock),
        app.out.timers.iter().map(|t| t.0).min_by(f64::total_cmp),
        app.demo.as_ref().map(|_| clock + SIM_WAKE_S),
        (app.lc.follower.is_some() || app.lc.rec.playing() || app.lc.rec.opening() || app.lc.meets.loading()).then_some(clock + LC_WAKE_S),
        obs_wake,
        clips_wake,
        persist_wake,
        pack_wake,
        transfer_wake,
        logo_wake,
        commentary_wake,
        lifters_wake,
        reg_wake,
        live_wake,
        deck_wake,
    ];
    for due in wakes.into_iter().flatten() {
        tx.wake_at(due);
    }
    changed |= desk_mark(&app.engine.desk) != desk_before;
    changed
}
