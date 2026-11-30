//! The ready check (`ready.rs`): every line in its green, amber and red form from constructed
//! state, and Start stream's "Start anyway" with red lines.

use rune::Runtime;
use sd_liftingcast::{Status as LcStatus, Update as LcUpdate};
use sd_model::Command;
use sd_obs::{AudioLevel, CleanReplay, Cmd, Health, Update};

use crate::obs::handle_update;
use crate::ready::{self, Check, Level};
use crate::state::{App, Tab};
use crate::tests::{element_label, log_has, press, runtime};
use crate::tests_obs::sent;

/// Line numbers in `ready::checks`.
const PACK: usize = 0;
const LC: usize = 1;
const OBS: usize = 2;
const SCENES: usize = 3;
const OVERLAY: usize = 4;
const REPLAY: usize = 5;
const AUDIO: usize = 6;
const DESTINATION: usize = 7;
const PICTURE: usize = 8;
const DISK: usize = 9;
const RECORDING: usize = 10;
const SLATE: usize = 11;
const DECK: usize = 12;

fn scene(name: &str) -> App {
    let mut app = App::start();
    let s = crate::scenes::SCENES.iter().find(|(n, _)| *n == name).expect("the scene");
    (s.1)(&mut app);
    app
}

/// Every line green: the `tab-setup-ready` scene.
fn green() -> App {
    scene("tab-setup-ready")
}

fn line(app: &App, i: usize) -> Check {
    ready::checks(app).swap_remove(i)
}

fn assert_line(app: &App, i: usize, level: Level, text: &str) {
    let c = line(app, i);
    assert_eq!(c.level, level, "line {i}: {c:?}");
    assert!(c.text.contains(text), "line {i}: {c:?} lacks {text:?}");
}

fn health(app: &mut App, f: impl FnOnce(&mut Health)) {
    let mut h = app.health.last.clone().unwrap_or_default();
    f(&mut h);
    handle_update(app, Update::Health(h), 0.0);
}

fn audio(app: &mut App, t: f64, l: &[(&str, f32, bool)]) {
    let l = l.iter().map(|(n, d, m)| AudioLevel { input: (*n).into(), peak_db: *d, muted: *m, volume_db: None }).collect();
    handle_update(app, Update::Audio(l), t);
}

#[test]
fn every_line_is_green_when_everything_is_ready() {
    let app = green();
    let checks = ready::checks(&app);
    assert_eq!(checks.len(), 13);
    for c in &checks {
        assert_eq!(c.level, Level::Ok, "{c:?}");
    }
    assert!(ready::red_lines(&app).is_empty());
}

#[test]
fn theme_pack_line() {
    let mut app = green();
    assert_line(&app, PACK, Level::Ok, "Theme pack Demo meet loaded.");
    if let Some(p) = &mut app.packs.active {
        p.manifest.sponsors[0].placeholder = true;
    }
    assert_line(&app, PACK, Level::Warn, "sponsor names are placeholders");
    // The dev pack as it is: web fonts.
    let app = scene("tab-setup");
    assert_line(&app, PACK, Level::Warn, "loads fonts from the internet");
    let mut app = green();
    app.packs.active = None;
    assert_line(&app, PACK, Level::Error, "No theme pack loaded");
}

#[test]
fn liftingcast_line() {
    let mut app = green();
    assert_line(&app, LC, Level::Ok, "LiftingCast connected and receiving data.");
    crate::lc::handle_update(&mut app, LcUpdate::Status(LcStatus::AuthFailed), 0.0);
    assert_line(&app, LC, Level::Error, "LiftingCast: Login failed.");
    let mut app = App::start();
    assert_line(&app, LC, Level::Error, "not connected to a meet");
    crate::dispatch::start_demo(&mut app, 0.0);
    assert_line(&app, LC, Level::Warn, "Demo meet");
    let app = scene("tab-setup-recording");
    assert_line(&app, LC, Level::Warn, "Recorded meet");
}

#[test]
fn obs_line() {
    let mut app = green();
    assert_line(&app, OBS, Level::Ok, "OBS connected.");
    handle_update(&mut app, Update::Status(sd_obs::Status::Connecting), 0.0);
    assert_line(&app, OBS, Level::Warn, "connecting");
    handle_update(&mut app, Update::Status(sd_obs::Status::Unreachable), 0.0);
    assert_line(&app, OBS, Level::Error, "OBS is not running.");
    // The lines that need OBS wait for it, amber.
    assert_line(&app, DESTINATION, Level::Warn, "waiting for OBS");
    assert_line(&app, AUDIO, Level::Warn, "waiting for OBS");
    assert_line(&app, OBS, Level::Error, "");
    let app = App::start();
    assert_line(&app, OBS, Level::Error, "OBS is not connected.");
}

#[test]
fn scenes_line() {
    let mut app = green();
    assert_line(&app, SCENES, Level::Ok, "SD Live, SD Replay and SD Safe");
    app.health = crate::obs_health::ObsHealth::new();
    assert_line(&app, SCENES, Level::Warn, "not checked yet");
    health(&mut app, |h| h.scenes = Some(vec!["SD Live".into(), "Gameplay".into()]));
    assert_line(&app, SCENES, Level::Error, "Missing in OBS: SD Replay, SD Safe.");
}

#[test]
fn overlay_line() {
    let mut app = green();
    assert_line(&app, OVERLAY, Level::Ok, "1 overlay page is connected.");
    app.out.clients_seen = Some(0);
    assert_line(&app, OVERLAY, Level::Error, "No overlay page is connected.");
    app.out.clients_seen = None;
    assert_line(&app, OVERLAY, Level::Error, "overlay server is not running");
}

#[test]
fn replay_line() {
    let mut app = green();
    assert_line(&app, REPLAY, Level::Ok, "clean camera recorder is ready");
    handle_update(&mut app, Update::CleanReplay(CleanReplay::PluginMissing), 0.0);
    assert_line(&app, REPLAY, Level::Warn, "Replay Buffer, with graphics: the Source Record plugin is not in OBS.");
    handle_update(&mut app, Update::ReplayBuffer { enabled: false, running: false }, 0.0);
    assert_line(&app, REPLAY, Level::Error, "No replays");
}

#[test]
fn audio_line() {
    let mut app = green();
    assert_line(&app, AUDIO, Level::Ok, "Audio is good.");
    for i in 0..=40 {
        audio(&mut app, 1.0 + f64::from(i) * 0.25, &[("Mic/Aux", -60.0, false), ("Desktop Audio", -75.0, false)]);
    }
    assert_line(&app, AUDIO, Level::Error, "Audio is silent: no sound for 11 s."); // loud last at 0 s, now 11 s
    let mut app = green();
    for i in 0..=124 {
        audio(&mut app, 1.0 + f64::from(i) * 0.25, &[("Mic/Aux", -40.0, false), ("Desktop Audio", -35.0, false)]);
    }
    assert_line(&app, AUDIO, Level::Warn, "Audio is quiet");
    let mut app = green();
    audio(&mut app, 1.0, &[("Mic/Aux", -100.0, true), ("Desktop Audio", -24.0, false)]);
    assert_line(&app, AUDIO, Level::Error, "Muted in OBS: Mic/Aux.");
    crate::dispatch::dispatch(&mut app, sd_core::Event::Command(Command::Panic), 2.0);
    audio(&mut app, 2.25, &[("Mic/Aux", -100.0, true), ("Desktop Audio", -24.0, false)]);
    assert_line(&app, AUDIO, Level::Warn, "muted for Panic");
    let mut app = green();
    audio(&mut app, 1.0, &[]);
    assert_line(&app, AUDIO, Level::Error, "no audio inputs");
}

#[test]
fn destination_line() {
    let mut app = green();
    assert_line(&app, DESTINATION, Level::Ok, "stream destination is set");
    // Not something the app is sure about (a linked account has no key or server): amber.
    health(&mut app, |h| h.stream_destination = Some(false));
    assert_line(&app, DESTINATION, Level::Warn, "No stream key or server found in OBS. If your account is linked inside OBS, ignore this.");
    assert!(ready::red_lines(&app).is_empty());
    health(&mut app, |h| h.stream_destination = None);
    assert_line(&app, DESTINATION, Level::Warn, "not checked yet");
}

#[test]
fn picture_line() {
    let mut app = green();
    assert_line(&app, PICTURE, Level::Ok, "Canvas 1920x1080, no skipped frames to speak of.");
    health(&mut app, |h| h.canvas = Some((1280, 720)));
    assert_line(&app, PICTURE, Level::Warn, "Canvas is 1280x720, not 1920x1080");
    let mut app = green();
    // 2 % of the last sweep's frames: 72 of 3600 rendered since the last report.
    health(&mut app, |h| (h.render_skipped_frames, h.render_total_frames) = (Some(72), Some(39_600)));
    assert_line(&app, PICTURE, Level::Warn, "2.0 % of frames skipped");
    health(&mut app, |h| (h.render_skipped_frames, h.render_total_frames) = (Some(72 + 216), Some(39_600 + 3600)));
    assert_line(&app, PICTURE, Level::Error, "6.0 % of frames skipped");
}

#[test]
fn disk_and_recording_lines() {
    let mut app = green();
    assert_line(&app, DISK, Level::Ok, "500 GB free where OBS records.");
    assert_line(&app, RECORDING, Level::Ok, "recording a local copy");
    health(&mut app, |h| (h.disk_free_mb, h.recording) = (Some(6.0 * 1024.0), Some(false)));
    assert_line(&app, DISK, Level::Warn, "6.0 GB free");
    assert_line(&app, RECORDING, Level::Warn, "Not recording a local copy.");
    health(&mut app, |h| h.disk_free_mb = Some(1.5 * 1024.0));
    assert_line(&app, DISK, Level::Error, "Only 1.5 GB free");
}

#[test]
fn safe_slate_line() {
    let mut app = green();
    assert_line(&app, SLATE, Level::Ok, "The safe slate in OBS is Demo meet's.");
    app.packs.obs_slate_stale = true;
    assert_line(&app, SLATE, Level::Warn, "previous pack's safe slate");
    app.packs.obs_slate_stale = false;
    health(&mut app, |h| h.scenes = Some(vec!["SD Live".into(), "SD Replay".into()]));
    assert_line(&app, SLATE, Level::Error, "SD Safe is missing in OBS");
}

#[test]
fn stream_deck_line_is_never_red() {
    let mut app = green();
    assert_line(&app, DECK, Level::Ok, "Stream Deck connected.");
    crate::deck_link::refresh_light(&mut app, Some(0));
    assert_line(&app, DECK, Level::Warn, "optional");
}

/// The green state on the Live desk, not live yet.
fn desk_ready() -> Runtime<App> {
    let mut app = green();
    app.tab = Tab::Live;
    handle_update(&mut app, Update::Stream { live: false, secs: None }, 0.0);
    runtime(app)
}

fn starts(rt: &Runtime<App>) -> usize {
    sent(rt).iter().filter(|c| **c == Cmd::StartStream).count()
}

#[test]
fn with_only_amber_lines_start_stream_starts_at_once() {
    let mut rt = desk_ready();
    rt.update(|a, _| health(a, |h| h.recording = Some(false)));
    rt.frame(0.02);
    assert!(ready::red_lines(&rt.state).is_empty());
    assert_eq!(element_label(&rt, "stop-stream").as_deref(), Some("Start stream"));
    press(&mut rt, "stop-stream");
    assert_eq!(starts(&rt), 1);
    assert!(log_has(&rt.state, "Start stream sent to OBS."));
    assert!(!log_has(&rt.state, "Stream started anyway"));
}

#[test]
fn with_a_red_line_start_stream_needs_start_anyway_and_logs_the_override() {
    let mut rt = desk_ready();
    rt.update(|a, _| a.out.clients_seen = Some(0));
    rt.frame(0.02);
    press(&mut rt, "stop-stream");
    assert_eq!(starts(&rt), 0, "the first press does not start");
    assert_eq!(element_label(&rt, "stop-stream").as_deref(), Some("Start anyway"));
    assert_eq!(element_label(&rt, "start-check-0").as_deref(), Some("Not ready: No overlay page is connected. Add the overlay address to OBS as a Browser source."));
    // Cancel puts it back.
    press(&mut rt, "start-cancel");
    assert_eq!(element_label(&rt, "stop-stream").as_deref(), Some("Start stream"));
    assert!(rt.find("start-check").is_none());
    press(&mut rt, "stop-stream");
    press(&mut rt, "stop-stream");
    assert_eq!(starts(&rt), 1);
    assert!(log_has(&rt.state, "Stream started anyway, with 1 red line: No overlay page is connected."));
    assert!(!rt.state.start_armed);
}

#[test]
fn once_the_red_line_is_fixed_start_anyway_turns_back_into_start_stream() {
    let mut rt = desk_ready();
    rt.update(|a, _| a.out.clients_seen = Some(0));
    rt.frame(0.02);
    press(&mut rt, "stop-stream");
    assert_eq!(element_label(&rt, "stop-stream").as_deref(), Some("Start anyway"));
    rt.update(|a, _| a.out.clients_seen = Some(1));
    rt.frame(0.02);
    assert_eq!(element_label(&rt, "stop-stream").as_deref(), Some("Start stream"));
    press(&mut rt, "stop-stream");
    assert_eq!(starts(&rt), 1);
    assert!(!log_has(&rt.state, "Stream started anyway"));
}

#[test]
fn the_ready_check_shows_on_meet_setup_and_check_again_re_reads_obs() {
    let mut rt = runtime(green());
    assert_eq!(element_label(&rt, "ready-summary").as_deref(), Some("Ready to stream"));
    assert_eq!(element_label(&rt, "ready-line-7").as_deref(), Some("Ready: A stream destination is set in OBS."));
    press(&mut rt, "ready-check-again");
    assert!(sent(&rt).contains(&Cmd::TestConnection));
    rt.update(|a, _| health(a, |h| h.stream_destination = Some(false)));
    rt.frame(0.02);
    assert_eq!(element_label(&rt, "ready-summary").as_deref(), Some("Ready, 1 warning"), "recomputed without a refresh");
    assert_eq!(element_label(&rt, "ready-line-7").as_deref(), Some("Warning: No stream key or server found in OBS. If your account is linked inside OBS, ignore this."));
}

#[test]
fn no_stream_key_anywhere_in_the_element_tree() {
    // The crate never emits the key (sd-obs tests); here: nothing the app shows from OBS's
    // stream settings goes beyond "set" or "not set".
    let mut rt = runtime(green());
    for tab in Tab::ALL {
        rt.update(|a, _| a.tab = tab);
        rt.frame(0.02);
        for e in rt.elements() {
            for s in [e.text.as_deref(), e.label.as_deref()].into_iter().flatten() {
                let lower = s.to_lowercase();
                assert!(!lower.contains("stream key") && !lower.contains("rtmp") && !lower.contains("live_"), "{tab:?} {:?}: {s}", e.key);
            }
        }
        assert!(!rt.a11y_json().to_lowercase().contains("rtmp"));
    }
}
