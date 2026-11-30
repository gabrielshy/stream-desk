//! The audio check (`audio.rs`): each state entered and cleared at its time with exactly one log
//! line each way, fed `sd_obs::Update::Audio` at explicit times on the virtual clock; the Watch
//! choice, its saving, the meter stream switch and when level reports repaint.

use std::sync::Arc;

use rune::Runtime;
use sd_model::{Command, Link};
use sd_obs::{AudioLevel, Cmd, Status, Update};
use sd_settings::{MemorySecrets, Settings, SettingsFile};

use crate::audio::{self, AudioState};
use crate::obs::{self, Sink, handle_update};
use crate::persist::{self, Connector, Persist, Runner, SAVE_GAP_S};
use crate::state::{App, LogClock, Tab};
use crate::tests::{desk, element_label, press, runtime, with};
use crate::tests_obs::sent;

const MIC: &str = "Mic/Aux";
const DESKTOP: &str = "Desktop Audio";

fn connected(app: &mut App) {
    obs::begin(app, Sink::recorder(), "127.0.0.1:4455".into());
    handle_update(app, Update::Status(Status::Connected { obs_version: "33.0.2".into() }), 0.0);
}

fn app() -> App {
    let mut a = App::fixture();
    connected(&mut a);
    a
}

fn levels(l: &[(&str, f32, bool)]) -> Vec<AudioLevel> {
    l.iter().map(|(n, d, m)| AudioLevel { input: (*n).into(), peak_db: *d, muted: *m, volume_db: None }).collect()
}

/// One report at `t`.
fn at(a: &mut App, t: f64, l: &[(&str, f32, bool)]) {
    handle_update(a, Update::Audio(levels(l)), t);
}

/// Reports every 0.25 s from `from` up to and including `to`.
fn run(a: &mut App, from: f64, to: f64, l: &[(&str, f32, bool)]) {
    let mut t = from;
    while t <= to {
        at(a, t, l);
        t += 0.25;
    }
}

fn lines(a: &App, text: &str) -> usize {
    a.engine.desk.log.iter().filter(|l| l.text.contains(text)).count()
}

#[test]
fn silent_is_amber_at_10_s_red_at_30_s_and_clears_with_one_line_each_way() {
    let mut a = app();
    let quiet = [(MIC, -70.0, false), (DESKTOP, -80.0, false)];
    run(&mut a, 0.0, 9.75, &quiet);
    assert_eq!(audio::state(&a), AudioState::Good, "under 10 s");
    at(&mut a, 10.0, &quiet);
    assert_eq!(audio::state(&a), AudioState::Silent { secs: 10 });
    assert_eq!(audio::state(&a).link(), Link::Warn);
    assert_eq!(audio::state(&a).words(), "Silent 10 s");
    run(&mut a, 10.25, 29.75, &quiet);
    assert_eq!(audio::state(&a).link(), Link::Warn);
    at(&mut a, 30.0, &quiet);
    assert_eq!(audio::state(&a), AudioState::Silent { secs: 30 });
    assert_eq!(audio::state(&a).link(), Link::Down, "red from 30 s");
    assert_eq!(lines(&a, "Audio silent"), 1);
    // One input above -50 dB is enough (at -20 dB, so not Quiet either).
    at(&mut a, 30.25, &[(MIC, -20.0, false), (DESKTOP, -80.0, false)]);
    assert_eq!(audio::state(&a), AudioState::Good);
    assert_eq!(lines(&a, "Audio is back."), 1);
    assert_eq!(lines(&a, "Audio silent"), 1);
    assert_eq!(lines(&a, "Audio quiet"), 0, "Quiet never entered while Silent");
}

#[test]
fn clipping_three_times_in_5_s_is_red_until_5_s_pass_without_one() {
    let mut a = app();
    let ok = [(MIC, -12.0, false), (DESKTOP, -20.0, false)];
    let hot = [(MIC, -0.5, false), (DESKTOP, -20.0, false)];
    at(&mut a, 0.0, &hot);
    at(&mut a, 0.25, &hot);
    run(&mut a, 0.5, 2.75, &ok);
    assert_eq!(audio::state(&a), AudioState::Good, "twice is not clipping");
    at(&mut a, 3.0, &hot);
    assert_eq!(audio::state(&a), AudioState::Clipping);
    assert_eq!(audio::state(&a).link(), Link::Down);
    assert_eq!(lines(&a, "Audio clipping: Mic/Aux reached -1 dB 3 times in 5 s."), 1);
    run(&mut a, 3.25, 8.0, &ok);
    assert_eq!(audio::state(&a), AudioState::Clipping, "5 s have not passed since the last one");
    at(&mut a, 8.25, &ok);
    assert_eq!(audio::state(&a), AudioState::Good);
    assert_eq!(lines(&a, "Audio no longer clipping."), 1);
    assert_eq!(lines(&a, "Audio clipping"), 1);
}

#[test]
fn three_clips_spread_over_more_than_5_s_are_not_clipping() {
    let mut a = app();
    let ok = [(MIC, -12.0, false)];
    let hot = [(MIC, -1.0, false)];
    at(&mut a, 0.0, &hot);
    run(&mut a, 0.25, 2.5, &ok);
    at(&mut a, 2.75, &hot);
    run(&mut a, 3.0, 5.25, &ok);
    at(&mut a, 5.5, &hot);
    assert_eq!(audio::state(&a), AudioState::Good);
    assert_eq!(lines(&a, "Audio clipping"), 0);
}

#[test]
fn quiet_under_minus_30_for_30_s_is_amber_and_clears() {
    let mut a = app();
    let low = [(MIC, -40.0, false), (DESKTOP, -45.0, false)];
    run(&mut a, 0.0, 29.75, &low);
    assert_eq!(audio::state(&a), AudioState::Good);
    at(&mut a, 30.0, &low);
    assert_eq!(audio::state(&a), AudioState::Quiet);
    assert_eq!(audio::state(&a).link(), Link::Warn);
    assert_eq!(lines(&a, "Audio quiet"), 1);
    run(&mut a, 30.25, 40.0, &low);
    assert_eq!(lines(&a, "Audio quiet"), 1);
    at(&mut a, 40.25, &[(MIC, -25.0, false), (DESKTOP, -45.0, false)]);
    assert_eq!(audio::state(&a), AudioState::Good);
    assert_eq!(lines(&a, "Audio level is back up."), 1);
}

#[test]
fn a_muted_watched_input_is_red_and_the_venue_mic_in_panic_is_muted_for_panic() {
    let mut a = app();
    assert_eq!(a.obs_form.mute, MIC, "Mic/Aux is the venue mic");
    at(&mut a, 0.0, &[(MIC, -14.0, false), (DESKTOP, -20.0, false)]);
    at(&mut a, 1.0, &[(MIC, -100.0, true), (DESKTOP, -20.0, false)]);
    assert_eq!(audio::state(&a), AudioState::Muted);
    assert_eq!(audio::state(&a).link(), Link::Down);
    assert_eq!(lines(&a, "Audio muted in OBS: Mic/Aux."), 1);
    at(&mut a, 2.0, &[(MIC, -14.0, false), (DESKTOP, -20.0, false)]);
    assert_eq!(audio::state(&a), AudioState::Good);
    assert_eq!(lines(&a, "Audio muted warning cleared."), 1);

    // Panic mutes the venue mic: expected, not red, no log line of its own.
    crate::dispatch::dispatch(&mut a, sd_core::Event::Command(Command::Panic), 3.0);
    at(&mut a, 3.25, &[(MIC, -100.0, true), (DESKTOP, -20.0, false)]);
    assert_eq!(audio::state(&a), AudioState::MutedForPanic);
    assert_eq!(audio::state(&a).words(), "Muted for Panic");
    assert_eq!(audio::state(&a).link(), Link::Warn);
    assert_eq!(lines(&a, "Audio muted in OBS"), 1, "no new line");
    // Out of Panic with the mic still muted: Muted again.
    crate::dispatch::dispatch(&mut a, sd_core::Event::Command(Command::ReturnToLive), 4.0);
    crate::dispatch::dispatch(&mut a, sd_core::Event::Command(Command::ConfirmReturn), 4.0);
    assert!(!a.engine.desk.panic.is_on());
    at(&mut a, 4.25, &[(MIC, -100.0, true), (DESKTOP, -20.0, false)]);
    assert_eq!(audio::state(&a), AudioState::Muted);
    assert_eq!(lines(&a, "Audio muted in OBS"), 2);
}

#[test]
fn not_connected_checking_and_no_audio_inputs() {
    let mut a = App::fixture();
    assert_eq!(audio::state(&a).words(), "Not connected");
    connected(&mut a);
    assert_eq!(audio::state(&a).words(), "Checking");
    at(&mut a, 0.0, &[]);
    assert_eq!(audio::state(&a).words(), "No audio inputs");
    assert_eq!(audio::state(&a).link(), Link::Down);
    // Stream Desk's own sources are not watched by default.
    at(&mut a, 0.25, &[("SD Overlay", -100.0, false), ("SD Replay Clip", -100.0, true)]);
    assert_eq!(audio::state(&a), AudioState::NoInputs);
    at(&mut a, 0.5, &[(MIC, -14.0, false), ("SD Overlay", -100.0, false)]);
    assert_eq!(audio::state(&a), AudioState::Good);
}

#[test]
fn the_audio_cell_shows_the_state_in_words() {
    let mut rt = desk();
    with(&mut rt, connected);
    assert_eq!(element_label(&rt, "light-audio").as_deref(), Some("Audio: Checking"));
    with(&mut rt, |a| at(a, 0.0, &[(MIC, -14.0, false), (DESKTOP, -20.0, false)]));
    assert_eq!(element_label(&rt, "light-audio").as_deref(), Some("Audio: Good, peak -14 dB"));
}

#[test]
fn by_default_unmuted_inputs_are_watched_and_a_choice_can_be_made_on_the_obs_tab() {
    let mut rt = runtime(app());
    with(&mut rt, |a| {
        a.tab = Tab::Obs;
        at(a, 0.0, &[(DESKTOP, -20.0, false), (MIC, -14.0, false), ("SD Overlay", -100.0, false), ("SD Replay Clip", -100.0, true)]);
    });
    assert_eq!(audio::watched_names(&rt.state.audio), [DESKTOP, MIC]);
    assert_eq!(element_label(&rt, "audio-input-1").as_deref(), Some("Mic/Aux: -14 dB, watched"));
    assert_eq!(element_label(&rt, "audio-input-3").as_deref(), Some("SD Replay Clip: muted"));
    press(&mut rt, "audio-watch-0");
    assert_eq!(rt.state.audio.chosen.as_deref(), Some(&[MIC.to_string()][..]));
    // The last watched input stays watched.
    press(&mut rt, "audio-watch-1");
    assert_eq!(audio::watched_names(&rt.state.audio), [MIC]);
    press(&mut rt, "audio-watch-2");
    assert_eq!(audio::watched_names(&rt.state.audio), [MIC, "SD Overlay"]);
}

#[test]
fn the_watch_choice_is_saved_and_restored() {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = dir.path().join("Stream Desk").join("settings.json");
    let open = || {
        let mut app = App::start();
        app.log_clock = LogClock::Fixed("12:43");
        app.persist = Persist::new(Some(SettingsFile::at(&path)), Arc::new(MemorySecrets::new()), Runner::Inline);
        app.persist.connector = Connector::Record { lc: 0, obs: 0 };
        persist::start(&mut app);
        runtime(app)
    };
    let mut rt = open();
    with(&mut rt, |a| {
        connected(a);
        at(a, 0.0, &[(DESKTOP, -20.0, false), (MIC, -14.0, false)]);
        audio::toggle_watch(a, DESKTOP);
    });
    let mut t = 0.0;
    while t < SAVE_GAP_S + 0.3 {
        rt.frame(0.05);
        t += 0.05;
    }
    let disk: Settings = SettingsFile::at(&path).load().settings;
    assert_eq!(disk.watched_audio, [MIC]);
    drop(rt);
    let rt = open();
    assert_eq!(rt.state.audio.chosen.as_deref(), Some(&[MIC.to_string()][..]));
}

/// Queues an update for the next `obs::poll`, as if OBS had sent it.
fn queue(rt: &mut Runtime<App>, u: Update) {
    if let Some(Sink::Record { incoming, .. }) = rt.state.out.real.as_mut().map(|r| &mut r.sink) {
        incoming.push_back(u);
    }
}

#[test]
fn the_meter_stream_stays_on_on_every_tab_so_silence_is_never_missed() {
    let mut rt = desk();
    with(&mut rt, connected);
    let meters = |rt: &Runtime<App>| sent(rt).into_iter().filter(|c| matches!(c, Cmd::SetAudioMeters(_))).collect::<Vec<_>>();
    assert!(meters(&rt).is_empty(), "on by default");
    for tab in Tab::ALL {
        with(&mut rt, |a| a.tab = tab);
        rt.frame(0.3);
        assert!(meters(&rt).is_empty(), "never switched off, on {tab:?}");
    }
    // Silence is still measured on a tab without a meter.
    with(&mut rt, |a| a.tab = Tab::Automation);
    for i in 0..=48 {
        with(&mut rt, |a| crate::audio::on_levels(a, levels(&[(MIC, -80.0, false)]), f64::from(i) * 0.25));
    }
    assert!(matches!(crate::audio::state(&rt.state), crate::audio::AudioState::Silent { .. }));
}

#[test]
fn level_reports_repaint_only_where_a_meter_shows_or_when_the_state_changes() {
    let mut rt = desk();
    with(&mut rt, connected);
    let good = levels(&[(MIC, -14.0, false)]);
    let poll = |rt: &mut Runtime<App>| {
        let mut out = (false, None, 0.0);
        rt.update(|s, tx| {
            let (changed, wake) = obs::poll(s, tx.clock());
            out = (changed, wake, tx.clock());
        });
        out
    };
    // The first report changes the state (Checking to Good): a repaint on any tab.
    with(&mut rt, |a| a.tab = Tab::Automation);
    queue(&mut rt, Update::Audio(good.clone()));
    assert!(poll(&mut rt).0);
    // Steady levels on a tab without a meter: no repaint, and the poll waits 0.25 s.
    for _ in 0..5 {
        queue(&mut rt, Update::Audio(levels(&[(MIC, -18.0, false)])));
        let (changed, wake, clock) = poll(&mut rt);
        assert!(!changed);
        assert!(wake.is_some_and(|w| w - clock >= 0.2), "{wake:?} at {clock}");
    }
    // A mute is a new state: repaint.
    queue(&mut rt, Update::Audio(levels(&[(MIC, -100.0, true)])));
    assert!(poll(&mut rt).0);
    // On the OBS tab every report repaints its meters.
    with(&mut rt, |a| a.tab = Tab::Obs);
    queue(&mut rt, Update::Audio(levels(&[(MIC, -100.0, true)])));
    assert!(poll(&mut rt).0);
}
