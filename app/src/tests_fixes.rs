//! Video timestamps at clock starts and break timers, and the short replay buffer line.

use sd_liftingcast::Update as Lc;
use sd_model::{Command, Lift, MeetState};
use sd_obs::{CleanReplay, Status, Update};

use crate::obs::{self, Sink, handle_update};
use crate::state::App;

fn connected(app: &mut App) {
    obs::begin(app, Sink::recorder(), "127.0.0.1:4455".into());
    handle_update(app, Update::Status(Status::Connected { obs_version: "31.0.2".into() }), 0.0);
}

/// A connected, streaming desk at `secs` into the stream, with the sample meet.
fn live(secs: u32) -> App {
    let mut app = App::fixture();
    connected(&mut app);
    handle_update(&mut app, Update::Stream { live: true, secs: Some(secs) }, 0.0);
    crate::dispatch::meet_changed(&mut app, MeetState { clock: None, ..MeetState::sample() }, 0.0);
    app
}

fn at(app: &mut App, secs: u32) {
    handle_update(app, Update::Stream { live: true, secs: Some(secs) }, 0.0);
}

fn marks(app: &App) -> Vec<(u32, String)> {
    app.marks.marks.clone()
}

#[test]
fn a_flight_or_lift_is_marked_at_its_first_clock_start_not_at_the_call() {
    let mut app = live(100);
    let before = marks(&app).len();
    // The first lifter of the next flight and lift is called ten minutes before lifting.
    let mut called = app.meet.clone().expect("a meet");
    called.flight = "B".into();
    called.lift = Lift::Bench;
    called.current_id = Some("l2".into());
    at(&mut app, 120);
    crate::dispatch::meet_changed(&mut app, called.clone(), 1.0);
    assert_eq!(marks(&app).len(), before, "nothing at the call");
    at(&mut app, 720);
    let mut clock = called.clone();
    clock.clock = Some(60);
    crate::dispatch::meet_changed(&mut app, clock.clone(), 2.0);
    assert_eq!(marks(&app).last(), Some(&(720, "Flight B, Bench".to_string())));
    // Later clock starts in the same flight add nothing.
    let mut next = clock.clone();
    next.clock = None;
    next.current_id = Some("l3".into());
    crate::dispatch::meet_changed(&mut app, next.clone(), 3.0);
    next.clock = Some(60);
    at(&mut app, 800);
    crate::dispatch::meet_changed(&mut app, next, 4.0);
    assert_eq!(marks(&app).len(), before + 1);
}

#[test]
fn a_break_timer_start_is_marked_once() {
    let mut app = live(100);
    at(&mut app, 300);
    crate::lc::handle_update(&mut app, Lc::BreakTimer(Some(600)), 1.0);
    assert_eq!(marks(&app).last(), Some(&(300, "Break".to_string())));
    let n = marks(&app).len();
    // Break on air during the same break, or the timer's next value: no second mark.
    crate::lc::handle_update(&mut app, Lc::BreakTimer(Some(599)), 2.0);
    crate::dispatch::dispatch(&mut app, sd_core::Event::Command(Command::StartBreak { minutes: 10 }), 3.0);
    assert_eq!(marks(&app).len(), n);
}

/// A connected session with the clean recorder set up (the session's buffer, 30 s by default).
fn set_up() -> App {
    let mut app = App::fixture();
    connected(&mut app);
    handle_update(&mut app, Update::CleanReplay(CleanReplay::Ready), 0.0);
    handle_update(&mut app, Update::SetupDone(sd_obs::SetupReport::default()), 0.0);
    app
}

const SHORT: &str = "OBS keeps 30 s of replay, less than this setting needs. Press Set up OBS for me.";

#[test]
fn a_buffer_shorter_than_the_settings_need_shows_one_amber_line() {
    let mut app = set_up();
    assert_eq!(crate::obs_replay::buffer_short(&app), None, "14 + 4 + 8 = 26 s fit in 30 s");
    let replay = |a: &App| crate::ready::checks(a).into_iter().find(|c| c.text.starts_with("Replays") || c.text.starts_with("OBS keeps")).expect("a replay line");
    assert_eq!(replay(&app).level, crate::ready::Level::Ok);
    // "Starts" moved to 20 s before the lights while connected: 20 + 4 + 8 = 32 s.
    app.engine.rules.replay_back_s = 20;
    assert_eq!(crate::obs_replay::buffer_short(&app).as_deref(), Some(SHORT));
    let line = replay(&app);
    assert_eq!((line.level, line.text.as_str()), (crate::ready::Level::Warn, SHORT));
    // The replay delay counts too.
    app.engine.rules.replay_back_s = 14;
    app.engine.rules.replay_delay_s = 9;
    assert_eq!(crate::obs_replay::buffer_short(&app).as_deref(), Some(SHORT));
    // Not known before setup ran in this session; not shown for the built-in buffer.
    let mut fresh = App::fixture();
    connected(&mut fresh);
    fresh.engine.rules.replay_back_s = 30;
    assert_eq!(crate::obs_replay::buffer_short(&fresh), None);
    app.obs_form.clean_replay = false;
    assert_eq!(crate::obs_replay::buffer_short(&app), None);
}

#[test]
fn the_short_buffer_line_is_on_the_obs_tab() {
    let mut rt = crate::tests::on_tab(crate::tests::start(), crate::state::Tab::Obs);
    crate::tests::with(&mut rt, |a| {
        connected(a);
        handle_update(a, Update::CleanReplay(CleanReplay::Ready), 0.0);
        handle_update(a, Update::SetupDone(sd_obs::SetupReport::default()), 0.0);
        a.engine.rules.replay_back_s = 20;
    });
    rt.frame(0.1);
    assert!(rt.elements().iter().any(|e| e.text.as_deref() == Some(SHORT)), "the amber line");
    // Set up OBS for me on the recorder runs setup (a real session restarts first for the new length).
    crate::tests::with(&mut rt, |a| crate::obs_replay::setup_pressed(a, 0.0));
    assert!(crate::tests_obs::sent(&rt).contains(&sd_obs::Cmd::SetupScenes));
}
