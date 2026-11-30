//! Runtime tests for the OBS session. Nothing here calls `sd_obs::connect`: a session runs on a
//! recording sink (`obs::Sink::recorder`) and OBS's side is fed as `sd_obs::Update` values.

use rune::{Key, Runtime};
use sd_model::{Panic, Scene};
use sd_obs::{Cmd, ReplayAsk, Status, Update};

use crate::obs::{self, Sink, handle_update};
use crate::state::{App, Tab};
use crate::tests::{demo, desk, element_label, key, log_has, on_tab, press, start, type_text, with};

fn connected(app: &mut App) {
    obs::begin(app, Sink::recorder(), "127.0.0.1:4455".into());
    handle_update(app, Update::Status(Status::Connected { obs_version: "31.0.2".into() }), 0.0);
}

/// The fixture desk with a connected session.
pub fn session() -> Runtime<App> {
    let mut rt = desk();
    with(&mut rt, connected);
    rt
}

pub fn feed(rt: &mut Runtime<App>, u: Update) {
    with(rt, |a| handle_update(a, u, 0.0));
}

/// What the app sent OBS, without the program monitor's screenshot requests.
pub fn sent(rt: &Runtime<App>) -> Vec<Cmd> {
    let real = rt.state.out.real.as_ref().expect("a session");
    real.sink.sent().iter().filter(|c| !matches!(c, Cmd::Screenshot { .. })).cloned().collect()
}

pub fn reconnects(rt: &Runtime<App>) -> u32 {
    match rt.state.out.real.as_ref().map(|r| &r.sink) {
        Some(Sink::Record { reconnects, .. }) => *reconnects,
        _ => 0,
    }
}

#[test]
fn panic_with_a_session_sends_exactly_one_panic_and_no_separate_mute() {
    let mut rt = session();
    press(&mut rt, "panic");
    assert_eq!(rt.state.engine.desk.panic, Panic::On);
    assert_eq!(sent(&rt), vec![Cmd::Panic], "the crate's Panic lane mutes the mic itself");
}

#[test]
fn return_to_live_and_confirm_sends_scene_live_and_unmutes() {
    let mut rt = session();
    press(&mut rt, "panic");
    press(&mut rt, "return-live");
    assert_eq!(sent(&rt), vec![Cmd::Panic], "nothing more before Confirm");
    press(&mut rt, "confirm-live");
    assert_eq!(sent(&rt), vec![Cmd::Panic, Cmd::Scene(sd_model::ObsScene::Live), Cmd::MuteVenueMic(false)]);
}

#[test]
fn replay_saves_once_goes_on_air_when_saved_and_returns_to_live_when_ended() {
    let mut rt = session();
    press(&mut rt, "replay");
    assert_eq!(sent(&rt), vec![Cmd::SaveReplay(ReplayAsk::default())], "the Replay key: anchored at the press, no pack, no wipe");
    for _ in 0..30 {
        rt.frame(1.0 / 60.0);
    }
    assert!(!rt.state.engine.desk.replay, "the simulated OBS does not answer for real OBS");
    key(&mut rt, Key::Text("r".into()));
    assert_eq!(sent(&rt), vec![Cmd::SaveReplay(ReplayAsk::default())], "a second press while saving sends nothing");
    feed(&mut rt, Update::ReplaySaved);
    assert!(rt.state.engine.desk.replay);
    assert_eq!(rt.state.engine.desk.scene, Scene::Replay);
    let after_saved = sent(&rt);
    assert_eq!(after_saved.iter().filter(|c| matches!(c, Cmd::SaveReplay(_))).count(), 1, "{after_saved:?}");
    assert!(!after_saved.contains(&Cmd::StopReplay), "the clip is not disturbed");
    feed(&mut rt, Update::ReplayEnded);
    assert!(!rt.state.engine.desk.replay);
    assert_eq!(rt.state.engine.desk.scene, Scene::Live);
    assert_eq!(sent(&rt).last(), Some(&Cmd::Scene(sd_model::ObsScene::Live)));
}

#[test]
fn a_failed_replay_is_logged_and_the_desk_stays_on_live() {
    let mut rt = session();
    press(&mut rt, "replay");
    feed(&mut rt, Update::ReplayFailed("Replay did not save".into()));
    assert!(log_has(&rt.state, "Replay did not save."));
    assert!(!rt.state.engine.desk.replay);
    assert_eq!(rt.state.engine.desk.scene, Scene::Live);
}

#[test]
fn a_replay_asked_for_while_obs_is_not_connected_fails_at_once() {
    let mut rt = desk();
    with(&mut rt, |a| obs::begin(a, Sink::recorder(), "127.0.0.1:4455".into()));
    press(&mut rt, "auto-switch-off");
    key(&mut rt, Key::Text("r".into()));
    assert!(log_has(&rt.state, "Replay did not save."), "the engine never waits");
    assert!(sent(&rt).is_empty(), "SaveReplay is not sent to a session that cannot answer");
    // The next press tries again (the engine is not stuck saving).
    with(&mut rt, |a| handle_update(a, Update::Status(Status::Connected { obs_version: "31".into() }), 0.0));
    key(&mut rt, Key::Text("r".into()));
    assert_eq!(sent(&rt), vec![Cmd::SaveReplay(ReplayAsk::default())]);
}

#[test]
fn obs_unreachable_shows_the_banner_and_the_manual_steps_and_esc_still_panics() {
    let mut rt = session();
    feed(&mut rt, Update::Status(Status::Unreachable));
    assert!(rt.find("obs-banner").is_some(), "the red OBS is not running banner");
    assert!(rt.find("panic-manual").is_some(), "the manual Panic steps");
    assert!(rt.find("panic").is_none());
    assert_eq!(element_label(&rt, "light-obs").as_deref(), Some("OBS: Not running"));
    key(&mut rt, Key::Escape);
    key(&mut rt, Key::Escape);
    assert_eq!(rt.state.engine.desk.panic, Panic::On, "the hotkey still dispatches Panic");
    assert_eq!(sent(&rt), vec![Cmd::Panic], "the client remembers it for when OBS returns");
    feed(&mut rt, Update::PanicFailed("OBS is not connected".into()));
    assert!(log_has(&rt.state, "Panic could not reach OBS: OBS is not connected."));
    assert!(rt.find("panic-manual").is_some(), "the Panic dock shows the steps too");
}

#[test]
fn auth_failed_reads_wrong_obs_password_without_the_not_running_banner() {
    let mut rt = session();
    feed(&mut rt, Update::Status(Status::AuthFailed));
    assert_eq!(element_label(&rt, "light-obs").as_deref(), Some("OBS: Wrong OBS password"));
    assert!(rt.find("obs-banner").is_none(), "OBS is running; the password is wrong");
    let rt = on_tab(rt, Tab::Obs);
    assert_eq!(element_label(&rt, "obs-status").as_deref(), Some("Wrong OBS password"));
}

#[test]
fn a_disabled_replay_buffer_shows_the_warning_and_logs_once() {
    let mut rt = session();
    feed(&mut rt, Update::ReplayBuffer { enabled: false, running: false });
    feed(&mut rt, Update::ReplayBuffer { enabled: false, running: false });
    assert_eq!(element_label(&rt, "light-replay-buffer").as_deref(), Some("Replay buffer: Off in OBS settings"));
    let n = rt.state.engine.desk.log.iter().filter(|l| l.text.starts_with("Replay Buffer is off in OBS.")).count();
    assert_eq!(n, 1);
    assert!(log_has(&rt.state, "Settings, Output"));
    let rt = on_tab(rt, Tab::Obs);
    assert_eq!(element_label(&rt, "replay-buffer-status").as_deref(), Some("Off in OBS settings"));
}

#[test]
fn inputs_fill_the_pickers_and_a_new_camera_restarts_the_session() {
    let mut rt = on_tab(session(), Tab::Obs);
    let focusable = |rt: &Runtime<App>, k: &str| rt.elements().into_iter().find(|e| e.key.as_deref() == Some(k)).is_some_and(|e| e.focusable);
    assert!(!focusable(&rt, "obs-camera"), "no inputs yet: the picker is disabled");
    feed(&mut rt, Update::Inputs(vec!["ATEM Mini".into(), "Mic/Aux".into(), "Desktop Audio".into(), "SD Overlay".into()]));
    assert!(focusable(&rt, "obs-camera"));
    press(&mut rt, "obs-camera");
    assert!(rt.popup_menu().is_some(), "the camera menu opened");
    assert!(rt.resolve_popup(Some("ATEM Mini")).is_ok());
    rt.frame(1.0 / 60.0);
    assert_eq!(rt.state.obs_form.camera.as_deref(), Some("ATEM Mini"));
    assert_eq!(reconnects(&rt), 1, "the crate reads the camera at connect");
    // Mute on Panic is the Panic column's first row: no scrolling to reach it.
    press(&mut rt, "mute-on-panic");
    assert!(rt.resolve_popup(Some("Desktop Audio")).is_ok(), "OBS's audio inputs are offered");
    rt.frame(1.0 / 60.0);
    assert_eq!(rt.state.obs_form.mute, "Desktop Audio");
    assert_eq!(reconnects(&rt), 2);
    assert_eq!(element_label(&rt, "mute-on-panic").as_deref(), Some("Mute on Panic"));
}

#[test]
fn stop_stream_needs_two_presses_and_cancel_backs_out() {
    let mut rt = session();
    assert_eq!(element_label(&rt, "stop-stream").as_deref(), Some("Start stream"), "not live yet");
    feed(&mut rt, Update::Stream { live: true, secs: Some(65) });
    assert_eq!(element_label(&rt, "light-stream").as_deref(), Some("Stream: Live, 00:01:05"));
    press(&mut rt, "stop-stream");
    assert!(sent(&rt).is_empty(), "the first press only asks");
    assert_eq!(element_label(&rt, "stop-stream").as_deref(), Some("Confirm stop"));
    press(&mut rt, "stop-cancel");
    assert_eq!(element_label(&rt, "stop-stream").as_deref(), Some("Stop stream"));
    press(&mut rt, "stop-stream");
    press(&mut rt, "stop-stream");
    assert_eq!(sent(&rt), vec![Cmd::StopStream]);
    feed(&mut rt, Update::Stream { live: false, secs: None });
    assert_eq!(element_label(&rt, "stop-stream").as_deref(), Some("Start stream"));
    feed(&mut rt, Update::Status(Status::Reconnecting));
    assert_eq!(element_label(&rt, "stop-stream").as_deref(), Some("Stream: OBS not connected"));
}

#[test]
fn the_stream_time_counts_on_between_updates() {
    let mut rt = session();
    feed(&mut rt, Update::Stream { live: true, secs: Some(100) });
    for _ in 0..3 {
        rt.frame(1.0);
    }
    let secs = rt.state.status.stream_secs.unwrap_or(0);
    assert!((102..=104).contains(&secs), "{secs}");
}

#[test]
fn the_obs_password_never_appears_in_the_element_tree() {
    let mut rt = on_tab(demo(), Tab::Obs);
    press(&mut rt, "obs-password");
    type_text(&mut rt, "hunter2");
    assert_eq!(rt.state.obs_form.password.text, "hunter2");
    with(&mut rt, connected);
    for e in rt.elements() {
        assert!(!e.text.as_deref().unwrap_or_default().contains("hunter2"), "text of {:?}", e.key);
        assert!(!e.label.as_deref().unwrap_or_default().contains("hunter2"), "label of {:?}", e.key);
    }
    assert!(!rt.a11y_json().contains("hunter2"));
    assert!(!rt.state.engine.desk.log.iter().any(|l| l.text.contains("hunter2")));
    press(&mut rt, "obs-connect");
    assert!(rt.state.out.real.is_none(), "Disconnect ended the session");
    assert!(rt.state.obs_form.password.text.is_empty(), "and wiped the password");
}

#[test]
fn the_demo_banner_only_claims_what_is_simulated() {
    let not_reaching = "OBS not connected. Scene changes are not reaching OBS.";
    let both = "Demo mode. Simulated meet. OBS not connected. Scene changes are not reaching OBS.";
    // At start: no meet is simulated, but there is no OBS session.
    let mut rt = start();
    assert_eq!(element_label(&rt, "demo-banner").as_deref(), Some(not_reaching));
    with(&mut rt, connected);
    assert!(rt.find("demo-banner").is_none(), "nothing simulated: no meet and a real OBS session");
    let mut rt = demo();
    assert_eq!(element_label(&rt, "demo-banner").as_deref(), Some(both));
    with(&mut rt, connected);
    assert_eq!(element_label(&rt, "demo-banner").as_deref(), Some("Demo mode. Simulated meet."));
    // The session ends: the banner says so again.
    with(&mut rt, |a| obs::disconnect(a, 0.0));
    assert_eq!(element_label(&rt, "demo-banner").as_deref(), Some(both));
    with(&mut rt, crate::dispatch::stop_demo);
    assert_eq!(element_label(&rt, "demo-banner").as_deref(), Some(not_reaching));
    let mut rt = session();
    rt.frame(1.0 / 60.0);
    assert!(rt.find("demo-banner").is_none(), "real meet data (fixture) and real OBS");
}

#[test]
fn screenshots_are_asked_for_one_at_a_time_and_decoded_into_the_monitor() {
    let mut rt = session();
    with(&mut rt, |a| a.images = Some(rune::ImageCache::new(std::sync::Arc::new(|| {}))));
    let shots = |rt: &Runtime<App>| rt.state.out.real.as_ref().map_or(0, |r| r.sink.sent().iter().filter(|c| **c == Cmd::Screenshot { width: 960 }).count());
    for _ in 0..60 {
        rt.frame(1.0 / 30.0);
    }
    assert_eq!(shots(&rt), 1, "one outstanding at a time");
    feed(&mut rt, Update::Screenshot(include_bytes!("testdata/frame-96x54.jpg").to_vec()));
    let mut decoded = false;
    for _ in 0..200 {
        rt.frame(1.0 / 60.0);
        if rt.state.obs_conn.frame.is_some() {
            decoded = true;
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert!(decoded, "Rune's image worker decoded the JPEG");
    assert_eq!(rt.state.obs_conn.frame.as_ref().and_then(rune::Image::size), Some([96, 54]));
    assert!(rt.find("monitor-frame").is_some(), "drawn in the monitor");
    assert_eq!(element_label(&rt, "monitor").as_deref(), Some("Program output from OBS"));
    for _ in 0..40 {
        rt.frame(1.0 / 60.0);
    }
    assert_eq!(shots(&rt), 2, "the next one about half a second later");
    // On another tab no screenshots are asked for.
    let mut rt = on_tab(rt, Tab::Automation);
    let before = shots(&rt);
    for _ in 0..10 {
        rt.frame(0.25);
    }
    assert_eq!(shots(&rt), before);
}

// ------------------------------------------------------------------ theme layout, monitor pacing, replay safety net

const JPEG: &[u8] = include_bytes!("testdata/frame-96x54.jpg");

#[test]
fn the_pack_layout_reaches_the_obs_config_with_defaults_and_overrides() {
    use sd_obs::Rect;
    let app = App::fixture();
    let cfg = |pack: Option<&crate::pack::Active>| obs::config(&app, pack, "127.0.0.1".into(), 4455, std::path::PathBuf::new());
    let defaults = ((1920, 1080), Rect::new(80.0, 150.0, 1180.0, 664.0), Rect::new(1320.0, 150.0, 520.0, 292.0));
    let layout = |c: &sd_obs::Config| (c.overlay_size, c.clip_window, c.camera_window);
    // A pack from a `theme.json` text alone (the layout needs nothing else of it).
    let from = |text: &str| crate::pack::Active {
        dir: std::path::PathBuf::new(),
        manifest: sd_theme::Manifest::parse(text).unwrap(),
        report: sd_theme::Report::default(),
        installed: true,
        files: 0,
    };

    // No pack: the defaults.
    assert_eq!(layout(&cfg(None)), defaults);
    // The dev pack declares its resolution and both replay windows.
    let root = crate::pack::find_dev().expect("the dev theme pack");
    let dev = crate::pack::load_dir(&root, false).expect("the dev pack passes its check");
    assert_eq!(layout(&cfg(Some(&dev.pack))), ((1920, 1080), Rect::new(0.0, 0.0, 1920.0, 1080.0), Rect::new(1344.0, 54.0, 480.0, 270.0)));

    // A pack that gives its own.
    let theme = r#"{ "format": "streamdesk-theme", "resolution": [2560, 1440],
        "replay": { "clipWindow": [10, 20, 1600, 900.5], "cameraWindow": [1700, 20, 800, 450] } }"#;
    let c = cfg(Some(&from(theme)));
    assert_eq!(layout(&c), ((2560, 1440), Rect::new(10.0, 20.0, 1600.0, 900.5), Rect::new(1700.0, 20.0, 800.0, 450.0)));
    assert_eq!((c.host.as_str(), c.port), ("127.0.0.1", 4455));
    // Malformed windows fall back one by one.
    let bad = r#"{ "resolution": [0, 1080], "replay": { "clipWindow": [1, 2, 3], "cameraWindow": [1, 2, -5, 4] } }"#;
    assert_eq!(layout(&cfg(Some(&from(bad)))), defaults);
}

#[test]
fn screenshot_widths_round_up_to_a_step() {
    assert_eq!(obs::shot_width(None), 960);
    assert_eq!(obs::shot_width(Some(500.0)), 640);
    assert_eq!(obs::shot_width(Some(640.0)), 640);
    assert_eq!(obs::shot_width(Some(641.0)), 960);
    assert_eq!(obs::shot_width(Some(1100.0)), 1280);
    assert_eq!(obs::shot_width(Some(1500.0)), 1920);
    assert_eq!(obs::shot_width(Some(4000.0)), 1920);
    assert_eq!(obs::shot_width(Some(f32::NAN)), 960);
}

fn shots(rt: &Runtime<App>) -> Vec<u32> {
    let real = rt.state.out.real.as_ref().expect("a session");
    real.sink.sent().iter().filter_map(|c| if let Cmd::Screenshot { width } = c { Some(*width) } else { None }).collect()
}

/// Frames of `dt` for `secs`, OBS answering each screenshot `reply_after` seconds after it was
/// asked for. Returns the virtual times the requests went out. Asserts at every frame that at
/// most one is outstanding.
fn drive(rt: &mut Runtime<App>, dt: f64, secs: f64, reply_after: f64) -> Vec<f64> {
    // Whatever was already on its way arrives first.
    rt.update(|s, _| handle_update(s, Update::Screenshot(JPEG.to_vec()), 0.0));
    let base = shots(rt).len();
    let mut answered = base;
    let mut sent_at: Vec<f64> = Vec::new();
    let mut t = 0.0;
    while t < secs {
        let n = shots(rt).len();
        while base + sent_at.len() < n {
            sent_at.push(t);
        }
        assert!(n - answered <= 1, "{} outstanding at {t:.3}", n - answered);
        if n > answered && sent_at.last().is_some_and(|at| t - at >= reply_after) {
            rt.update(|s, _| handle_update(s, Update::Screenshot(JPEG.to_vec()), 0.0));
            answered += 1;
        }
        rt.frame(dt);
        t += dt;
    }
    sent_at
}

fn with_images(rt: &mut Runtime<App>) {
    with(rt, |a| a.images = Some(rune::ImageCache::new(std::sync::Arc::new(|| {}))));
}

#[test]
fn screenshots_go_back_to_back_one_at_a_time_and_never_above_30_a_second() {
    let mut rt = session();
    with_images(&mut rt);
    let dt = 1.0 / 240.0;
    // OBS answering at once: only the cap paces them.
    let at = drive(&mut rt, dt, 2.0, 0.0);
    let gaps: Vec<f64> = at.windows(2).map(|w| w[1] - w[0]).collect();
    assert!(gaps.iter().all(|g| *g >= 1.0 / 30.0 - 1e-9), "faster than 30 a second: {gaps:?}");
    assert!((50..=61).contains(&at.len()), "{} requests in 2 s", at.len());
    // OBS taking 50 ms: each goes out as soon as the last has arrived, not on a timer.
    let at = drive(&mut rt, dt, 2.0, 0.05);
    let gaps: Vec<f64> = at.windows(2).map(|w| w[1] - w[0]).collect();
    assert!(gaps.iter().all(|g| *g >= 0.05 - 1e-9 && *g <= 0.05 + 2.0 * dt + 1e-9), "{gaps:?}");
    assert!(at.len() >= 35, "{} requests in 2 s", at.len());
    // As wide as the monitor is on screen, rounded up to a step.
    let px = rt.state.obs_conn.monitor_px.expect("the monitor reported its width");
    assert!(shots(&rt).iter().all(|w| *w == obs::shot_width(Some(px))), "{px} px: {:?}", shots(&rt));
    assert!(rt.state.obs_conn.frame.is_some() || rt.state.obs_conn.decode_backlog() > 0);
}

#[test]
fn no_screenshots_off_the_live_desk_or_while_disconnected() {
    let mut rt = session();
    with_images(&mut rt);
    assert!(!drive(&mut rt, 1.0 / 120.0, 0.5, 0.0).is_empty(), "the Live desk asks");
    for tab in [Tab::Setup, Tab::Automation, Tab::Obs, Tab::StreamDeck] {
        // Whatever was on its way arrives after the switch.
        rt.update(|s, _| handle_update(s, Update::Screenshot(JPEG.to_vec()), 0.0));
        rt = on_tab(rt, tab);
        assert!(drive(&mut rt, 1.0 / 120.0, 2.0, 0.0).is_empty(), "{tab:?} asked for screenshots");
        for _ in 0..3 {
            rt.frame(1.0);
        }
        assert!(drive(&mut rt, 1.0 / 120.0, 0.1, 0.0).is_empty(), "{tab:?} asked for screenshots");
    }
    rt = on_tab(rt, Tab::Live);
    assert!(!drive(&mut rt, 1.0 / 120.0, 0.5, 0.0).is_empty(), "back on the Live desk it asks again");
    rt.update(|s, _| handle_update(s, Update::Screenshot(JPEG.to_vec()), 0.0));
    feed(&mut rt, Update::Status(Status::Reconnecting));
    assert!(drive(&mut rt, 1.0 / 120.0, 2.0, 0.0).is_empty(), "nothing while not connected");
}

#[test]
fn screenshots_arriving_faster_than_they_decode_are_skipped_not_queued() {
    let mut rt = session();
    with_images(&mut rt);
    // Six different screenshots in one go, with no poll between them.
    rt.update(|s, _| {
        for i in 0..6u8 {
            let mut b = JPEG.to_vec();
            b.push(i); // after the JPEG's end marker: a different file, the same picture
            handle_update(s, Update::Screenshot(b), 0.0);
            assert!(s.obs_conn.decode_backlog() <= 2, "one decoding and one waiting at most");
        }
    });
    let mut decoded = false;
    for _ in 0..200 {
        rt.frame(1.0 / 60.0);
        if rt.state.obs_conn.frame.is_some() && rt.state.obs_conn.decode_backlog() == 0 {
            decoded = true;
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert!(decoded, "the newest decoded and nothing is left behind");
    assert_eq!(rt.state.obs_conn.frame.as_ref().and_then(rune::Image::size), Some([96, 54]));
}

#[test]
fn a_high_density_window_asks_for_wider_screenshots() {
    let width_at = |scale: f32| {
        let mut rt = Runtime::new(App::fixture(), crate::ui::view, (1440.0, 900.0), rune::Env { system_dark: true, scale });
        rt.poll = Some(crate::dispatch::poll);
        rt.frame(0.0);
        // Laid out (and reported) before the operator connects.
        for _ in 0..3 {
            rt.frame(1.0 / 60.0);
        }
        let before = rt.state.obs_conn.monitor_px;
        with(&mut rt, connected);
        assert_eq!(rt.state.obs_conn.monitor_px, before, "connecting keeps the monitor's width");
        assert!(before.is_some(), "the monitor reported its width");
        for _ in 0..3 {
            rt.frame(1.0 / 60.0);
        }
        (rt.state.obs_conn.monitor_px.unwrap_or(0.0), shots(&rt).last().copied())
    };
    let (px1, w1) = width_at(1.0);
    let (px2, w2) = width_at(2.0);
    assert!(px1 > 0.0 && (px2 - 2.0 * px1).abs() < 1.0, "{px1} then {px2}");
    assert_eq!(w1, Some(obs::shot_width(Some(px1))));
    assert_eq!(w2, Some(obs::shot_width(Some(px2))));
    assert!(w2 > w1, "{w1:?} then {w2:?}");
}

pub const NET_LINE: &str = "Replay end was not reported by OBS. Back to Live.";

pub fn net_lines(rt: &Runtime<App>) -> usize {
    rt.state.engine.desk.log.iter().filter(|l| l.text == NET_LINE).count()
}

/// The desk takes the replay without the app having timed its end (as when OBS's answer never
/// came through `handle_update`): only the safety net can end it.
pub fn on_replay_untimed(rt: &mut Runtime<App>) {
    with(rt, |a| crate::dispatch::dispatch(a, sd_core::Event::ReplaySaved, 0.0));
    assert!(rt.state.engine.desk.replay && rt.state.obs_conn.replay_end_at.is_none());
}

#[test]
fn a_replay_obs_never_ends_goes_back_to_live_once() {
    let mut rt = session();
    press(&mut rt, "replay");
    on_replay_untimed(&mut rt);
    // The 11 s shown at normal speed plus 5 s: not before 16 s.
    assert_eq!((rt.state.engine.rules.replay_len_s, rt.state.engine.rules.replay_show_s, rt.state.engine.rules.replay_speed_pct), (30, 11, 100));
    for _ in 0..14 {
        rt.frame(1.0);
    }
    assert!(rt.state.engine.desk.replay, "still within the on-screen time plus 5 s");
    assert_eq!(net_lines(&rt), 0);
    for _ in 0..3 {
        rt.frame(1.0);
    }
    assert!(!rt.state.engine.desk.replay);
    assert_eq!(rt.state.engine.desk.scene, Scene::Live);
    assert_eq!(net_lines(&rt), 1);
    assert_eq!(sent(&rt).last(), Some(&Cmd::Scene(sd_model::ObsScene::Live)));
    let after = sent(&rt).len();
    for _ in 0..120 {
        rt.frame(1.0);
    }
    // OBS's report arriving late changes nothing.
    feed(&mut rt, Update::ReplayEnded);
    assert_eq!(net_lines(&rt), 1, "once");
    assert_eq!(sent(&rt).len(), after, "nothing more sent");
    assert_eq!(rt.state.engine.desk.scene, Scene::Live);
}

#[test]
fn a_replay_obs_ends_never_trips_the_safety_net() {
    let mut rt = session();
    press(&mut rt, "replay");
    feed(&mut rt, Update::ReplaySaved);
    for _ in 0..9 {
        rt.frame(1.0);
    }
    feed(&mut rt, Update::ReplayEnded);
    assert!(!rt.state.engine.desk.replay);
    for _ in 0..60 {
        rt.frame(1.0);
    }
    assert_eq!(net_lines(&rt), 0);
}

// ------------------------------------------------------------------ what a replay shows

fn shows_sent(rt: &Runtime<App>) -> Vec<u32> {
    sent(rt).iter().filter_map(|c| if let Cmd::SetReplayShow(s) = c { Some(*s) } else { None }).collect()
}

pub fn shows_text(rt: &Runtime<App>, text: &str) -> bool {
    rt.elements().iter().any(|e| e.text.as_deref() == Some(text))
}

fn backs_sent(rt: &Runtime<App>) -> Vec<u32> {
    sent(rt).iter().filter_map(|c| if let Cmd::SetReplayBack(s) = c { Some(*s) } else { None }).collect()
}

#[test]
fn replay_starts_and_length_reach_the_config_and_a_change_is_sent_without_reconnecting() {
    let mut app = App::fixture();
    let cfg = |a: &App| obs::config(a, None, "127.0.0.1".into(), 4455, std::path::PathBuf::new());
    let c = cfg(&app);
    assert_eq!((c.replay_show_s, c.replay_back_s, c.replay_len_s), (11, 14, 30), "the defaults");
    app.engine.rules.replay_show_s = 15;
    app.engine.rules.replay_back_s = 25;
    app.engine.rules.replay_len_s = 20;
    let c = cfg(&app);
    assert_eq!((c.replay_show_s, c.replay_back_s), (15, 25));
    assert_eq!(c.replay_len_s, 37, "the buffer is at least the look-back, the delay and 8 s");

    let mut rt = on_tab(session(), Tab::Obs);
    assert_eq!(element_label(&rt, "replay-shows-value").as_deref(), Some("Replay length, seconds"));
    assert_eq!(element_label(&rt, "replay-starts-value").as_deref(), Some("Replay starts, seconds before the lights"));
    assert!(shows_text(&rt, "About 11 seconds on screen"));
    assert!(shows_text(&rt, "11 seconds from 14 s before the lights at normal speed, camera only."));
    assert!(shows_text(&rt, "The Replay key uses the same look-back, counted from the moment you press it."));
    assert!(shows_sent(&rt).is_empty() && backs_sent(&rt).is_empty(), "nothing to send while the crate has the config's values");
    press(&mut rt, "replay-shows-minus");
    assert_eq!(rt.state.engine.rules.replay_show_s, 10);
    assert_eq!(shows_sent(&rt), vec![10], "sent once, on the next poll");
    assert!(shows_text(&rt, "About 10 seconds on screen"));
    press(&mut rt, "replay-starts-plus");
    assert_eq!(rt.state.engine.rules.replay_back_s, 15);
    assert_eq!(backs_sent(&rt), vec![15]);
    assert!(shows_text(&rt, "10 seconds from 15 s before the lights at normal speed, camera only."));
    assert_eq!(reconnects(&rt), 0, "no reconnect");
    // The ends of the ranges: 5 to 25 s before, 3 to 20 s long.
    with(&mut rt, |a| (a.engine.rules.replay_back_s, a.engine.rules.replay_show_s) = (25, 3));
    press(&mut rt, "replay-starts-plus");
    press(&mut rt, "replay-shows-minus");
    assert_eq!((rt.state.engine.rules.replay_back_s, rt.state.engine.rules.replay_show_s), (25, 3));
    // A longer buffer is picked; below the look-back's need the need wins.
    press(&mut rt, "replay-length");
    assert!(rt.resolve_popup(Some("45")).is_ok());
    rt.frame(1.0 / 60.0);
    assert_eq!(rt.state.engine.rules.replay_len_s, 45);
}

#[test]
fn the_safety_net_follows_the_shown_length() {
    let mut rt = session();
    // At half speed (set explicitly): on screen twice the shown length.
    with(&mut rt, |a| (a.engine.rules.replay_show_s, a.engine.rules.replay_speed_pct) = (5, 50));
    press(&mut rt, "replay");
    on_replay_untimed(&mut rt);
    // Twice the 5 s shown plus 5 s: 15 s.
    for _ in 0..13 {
        rt.frame(1.0);
    }
    assert!(rt.state.engine.desk.replay, "within twice the shown length plus 5 s");
    for _ in 0..4 {
        rt.frame(1.0);
    }
    assert!(!rt.state.engine.desk.replay);
    assert_eq!(net_lines(&rt), 1);

    // 20 s shown: twice that plus 5 s.
    with(&mut rt, |a| a.engine.rules.replay_show_s = 20);
    press(&mut rt, "replay");
    on_replay_untimed(&mut rt);
    for _ in 0..43 {
        rt.frame(1.0);
    }
    assert!(rt.state.engine.desk.replay);
    for _ in 0..4 {
        rt.frame(1.0);
    }
    assert!(!rt.state.engine.desk.replay);
    assert_eq!(net_lines(&rt), 2);
}

#[test]
fn a_replay_saved_after_the_next_clock_is_taken_off_air() {
    let mut rt = session();
    // With no grace period a clock start drops a replay that is still saving (the old rule); the
    // default grace lets it play, so this guard is exercised with the grace switched off.
    with(&mut rt, |a| a.engine.rules.replay_grace_s = 0);
    press(&mut rt, "replay");
    assert_eq!(sent(&rt), vec![Cmd::SaveReplay(ReplayAsk::default())]);
    // The next lifter's clock starts while OBS is still saving: the engine drops the replay.
    with(&mut rt, |a| crate::dispatch::dispatch(a, sd_core::Event::Meet(sd_core::MeetEvent::ClockStarted), 0.0));
    assert!(log_has(&rt.state, "Clock started. Replay skipped."));
    let before = sent(&rt).len();
    // The crate saved it anyway and has switched OBS to SD Replay.
    feed(&mut rt, Update::ReplaySaved);
    assert!(!rt.state.engine.desk.replay, "the desk stays on Live");
    assert_eq!(rt.state.engine.desk.scene, Scene::Live);
    assert_eq!(sent(&rt)[before..], [Cmd::StopReplay, Cmd::Scene(sd_model::ObsScene::Live)]);
    assert_eq!(rt.state.engine.desk.log[0].text, "Replay arrived too late and was skipped.");
    // A replay the engine is waiting for is left alone.
    press(&mut rt, "replay");
    let before = sent(&rt).len();
    feed(&mut rt, Update::ReplaySaved);
    assert!(rt.state.engine.desk.replay);
    assert!(!sent(&rt)[before..].contains(&Cmd::StopReplay));
}

#[test]
fn a_replay_that_could_not_be_seeked_is_logged_once_a_session() {
    let mut app = App::fixture();
    obs::begin(&mut app, Sink::recorder(), "127.0.0.1:4455".into());
    obs::handle_update(&mut app, Update::ReplayFromStart, 0.0);
    obs::handle_update(&mut app, Update::ReplayFromStart, 0.0);
    let n = app.engine.desk.log.iter().filter(|l| l.text == "Replay played from the start of the clip.").count();
    assert_eq!(n, 1);
}

// ------------------------------------------------------------------ clean replay

fn clean_sent(rt: &Runtime<App>) -> Vec<bool> {
    sent(rt).iter().filter_map(|c| if let Cmd::SetCleanReplay(on) = c { Some(*on) } else { None }).collect()
}

fn count_log(rt: &Runtime<App>, text: &str) -> usize {
    rt.state.engine.desk.log.iter().filter(|l| l.text == text).count()
}

#[test]
fn each_clean_replay_state_shows_its_line() {
    use sd_obs::CleanReplay;
    let mut rt = on_tab(session(), Tab::Obs);
    assert_eq!(element_label(&rt, "replay-picture-status").as_deref(), Some("Checking"));
    let cases = [
        (CleanReplay::Ready, "Recording SD Camera, without the overlay.", "Ready"),
        (CleanReplay::NotSetUp, "Not set up. Press Set up OBS for me.", "Not set up"),
        (CleanReplay::PluginMissing, "Source Record plugin not found. Replays include the overlay.", "Needs the Source Record plugin"),
        (CleanReplay::Off, "Off. Replays come from the program, with the overlay.", "Not set up"),
        (CleanReplay::Failed("Source Record did not answer.".into()), "Failed: Source Record did not answer. Program picture until the next setup or test.", "Not set up"),
    ];
    for (state, line, scene) in cases {
        feed(&mut rt, Update::CleanReplay(state));
        assert_eq!(element_label(&rt, "replay-picture-status").as_deref(), Some(line));
        let camera = element_label(&rt, "obs-scene-camera").unwrap_or_default();
        assert_eq!(camera, format!("SD Camera: Camera only, recorded for clean replays. {scene}."), "the scene list's fourth row");
    }
    assert!(log_has(&rt.state, "Clean replay is not working, using the program replay: Source Record did not answer."), "the failure line stays");
    // Disconnected: no stale state is claimed.
    feed(&mut rt, Update::Status(Status::Reconnecting));
    assert_eq!(element_label(&rt, "replay-picture-status").as_deref(), Some("Not connected"));
}

#[test]
fn switching_the_replay_picture_sends_set_clean_replay_without_reconnecting() {
    let app = App::fixture();
    let cfg = obs::config(&app, None, "127.0.0.1".into(), 4455, std::path::PathBuf::new());
    assert!(cfg.clean_replay, "camera only by default");
    assert!(cfg.clean_replay_dir.as_os_str().is_empty(), "no replays folder outside the real window");
    let mut app = App::fixture();
    app.obs_form.replay_dir = std::path::PathBuf::from(r"C:\Replays");
    let cfg = obs::config(&app, None, "127.0.0.1".into(), 4455, std::path::PathBuf::new());
    assert_eq!(cfg.clean_replay_dir, std::path::PathBuf::from(r"C:\Replays"));

    let mut rt = on_tab(session(), Tab::Obs);
    assert_eq!(element_label(&rt, "replay-picture").as_deref(), Some("Replay picture"));
    assert!(clean_sent(&rt).is_empty(), "the crate has the config's value");
    press(&mut rt, "replay-picture");
    assert!(rt.resolve_popup(Some(crate::obs_clean::PROGRAM)).is_ok());
    rt.frame(1.0 / 60.0);
    assert!(!rt.state.obs_form.clean_replay);
    assert_eq!(clean_sent(&rt), vec![false]);
    assert_eq!(element_label(&rt, "replay-picture-status").as_deref(), Some("Off. Replays come from the program, with the overlay."));
    assert!(shows_text(&rt, "11 seconds from 14 s before the lights at normal speed, with graphics."));
    press(&mut rt, "replay-picture");
    assert!(rt.resolve_popup(Some(crate::obs_clean::CAMERA_ONLY)).is_ok());
    rt.frame(1.0 / 60.0);
    assert_eq!(clean_sent(&rt), vec![false, true]);
    assert_eq!(reconnects(&rt), 0, "no reconnect");
}

#[test]
fn the_setup_report_names_the_clean_replay_recorder_and_the_muted_clip() {
    let mut rt = on_tab(session(), Tab::Obs);
    let report = |created: &[&str], existing: &[&str], updated: &[&str], muted: &[&str]| {
        let v = |s: &[&str]| s.iter().map(|x| (*x).to_string()).collect::<Vec<_>>();
        Update::SetupDone(sd_obs::SetupReport {
            created_filters: v(created),
            existing_filters: v(existing),
            updated_filters: v(updated),
            muted_sources: v(muted),
            ..sd_obs::SetupReport::default()
        })
    };
    feed(&mut rt, report(&["SD Clean Replay on SD Camera"], &[], &[], &["SD Replay Clip"]));
    assert!(shows_text(&rt, "Clean replay recorder created on SD Camera."));
    assert!(shows_text(&rt, "Replay clip muted."));
    with(&mut rt, |a| a.obs_conn.setup = obs::SetupState::Idle);
    feed(&mut rt, report(&[], &["SD Clean Replay on SD Camera"], &[], &[]));
    assert!(shows_text(&rt, "Clean replay recorder already set up on SD Camera."));
    let gone = |rt: &Runtime<App>, t: &str| !rt.elements().iter().any(|e| !e.exiting && e.text.as_deref() == Some(t));
    assert!(gone(&rt, "Replay clip muted."));
    feed(&mut rt, report(&[], &[], &["SD Clean Replay on SD Camera"], &[]));
    assert!(shows_text(&rt, "Clean replay recorder settings corrected on SD Camera."));
}

#[test]
fn the_first_ready_logs_once_and_the_built_in_buffer_is_only_the_fallback() {
    use sd_obs::CleanReplay;
    let mut rt = on_tab(session(), Tab::Obs);
    feed(&mut rt, Update::ReplayBuffer { enabled: false, running: false });
    assert_eq!(element_label(&rt, "replay-buffer-status").as_deref(), Some("Off in OBS settings"));
    for s in [CleanReplay::NotSetUp, CleanReplay::Ready, CleanReplay::Ready, CleanReplay::Failed("x".into()), CleanReplay::Ready] {
        feed(&mut rt, Update::CleanReplay(s));
    }
    assert_eq!(count_log(&rt, "Clean replays are on."), 1);
    assert_eq!(element_label(&rt, "replay-buffer-status").as_deref(), Some("Fallback only. Off in OBS settings"));
    // Switched to the program picture, the built-in buffer matters again.
    press(&mut rt, "replay-picture");
    assert!(rt.resolve_popup(Some(crate::obs_clean::PROGRAM)).is_ok());
    rt.frame(1.0 / 60.0);
    assert_eq!(element_label(&rt, "replay-buffer-status").as_deref(), Some("Off in OBS settings"));
}
