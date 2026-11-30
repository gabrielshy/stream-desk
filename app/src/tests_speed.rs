//! Replay speed (`rules.replay_speed_pct`): the OBS tab's "Speed" segments, the words that
//! follow it, the simulated OBS and safety net timing, and the overlay's `replay` message.

use rune::Runtime;
use sd_model::Scene;
use sd_obs::Cmd;
use serde_json::{Value, json};

use crate::obs;
use crate::state::{App, Tab};
use crate::tests::{desk, on_tab, press, runtime, with};
use crate::tests_obs::{net_lines, reconnects, sent, session, shows_text};
use crate::tests_timer::{overlay_connect, overlay_read};

fn speeds_sent(rt: &Runtime<App>) -> Vec<u32> {
    sent(rt).iter().filter_map(|c| if let Cmd::SetReplaySpeed(p) = c { Some(*p) } else { None }).collect()
}

fn pick_speed(rt: &mut Runtime<App>, segment: &str) {
    press(rt, &format!("replay-speed-{segment}"));
}

#[test]
fn replay_speed_reaches_the_config_and_a_change_is_sent_without_reconnecting() {
    let mut app = App::fixture();
    let cfg = |a: &App| obs::config(a, None, "127.0.0.1".into(), 4455, std::path::PathBuf::new());
    assert_eq!(cfg(&app).replay_speed_pct, 100, "the default");
    app.engine.rules.replay_speed_pct = 75;
    assert_eq!(cfg(&app).replay_speed_pct, 75);

    let mut rt = on_tab(session(), Tab::Obs);
    assert_eq!(rt.state.engine.rules.replay_show_s, 11);
    assert!(shows_text(&rt, "x1"), "the segments show the default");
    assert!(shows_text(&rt, "About 11 seconds on screen"));
    assert!(speeds_sent(&rt).is_empty(), "nothing to send while the crate has the config's value");
    pick_speed(&mut rt, "x0.75");
    assert_eq!(rt.state.engine.rules.replay_speed_pct, 75);
    assert_eq!(speeds_sent(&rt), vec![75], "sent once, on the next poll");
    assert!(shows_text(&rt, "About 15 seconds on screen"));
    assert!(shows_text(&rt, "11 seconds from 14 s before the lights at three-quarter speed, camera only."));
    pick_speed(&mut rt, "x0.5");
    assert_eq!(rt.state.engine.rules.replay_speed_pct, 50);
    assert!(shows_text(&rt, "About 22 seconds on screen"));
    assert!(shows_text(&rt, "11 seconds from 14 s before the lights at half speed, camera only."));
    pick_speed(&mut rt, "x1");
    assert!(shows_text(&rt, "About 11 seconds on screen"));
    assert_eq!(speeds_sent(&rt), vec![75, 50, 100]);
    assert_eq!(reconnects(&rt), 0, "no reconnect");
}

#[test]
fn the_automation_replay_row_says_what_the_playback_line_says() {
    let words = |rt: &Runtime<App>, s: &str| rt.elements().iter().any(|e| e.text.as_deref().is_some_and(|t| t.contains(s)));
    let mut rt = on_tab(desk(), Tab::Automation);
    assert!(words(&rt, "plays 11 seconds from 14 s before the lights at normal speed (about 11 seconds on screen)"));
    with(&mut rt, |a| a.engine.rules.replay_speed_pct = 75);
    assert!(words(&rt, "plays 11 seconds from 14 s before the lights at three-quarter speed (about 15 seconds on screen)"));
    with(&mut rt, |a| a.engine.rules.replay_speed_pct = 50);
    assert!(words(&rt, "plays 11 seconds from 14 s before the lights at half speed (about 22 seconds on screen)"));
    assert!(!words(&rt, "normal speed"));
}

/// Seconds the simulated OBS keeps a replay on air at `speed`, counted in quarter seconds.
fn simulated_on_air(speed: u32) -> f64 {
    let mut rt = desk();
    with(&mut rt, |a| a.engine.rules.replay_speed_pct = speed);
    assert!(rt.state.out.real.is_none(), "the simulated OBS");
    press(&mut rt, "replay");
    let mut waited = 0.0;
    while !rt.state.engine.desk.replay {
        rt.frame(0.25);
        waited += 0.25;
        assert!(waited < 5.0, "the replay never went on air");
    }
    let mut on_air = 0.0;
    while rt.state.engine.desk.replay {
        rt.frame(0.25);
        on_air += 0.25;
        assert!(on_air < 60.0, "the replay never ended");
    }
    on_air
}

#[test]
fn a_simulated_replay_lasts_the_shown_length_divided_by_the_speed() {
    for (speed, secs) in [(100, 11.0), (75, 11.0 / 0.75), (50, 22.0)] {
        let on_air = simulated_on_air(speed);
        assert!((on_air - secs).abs() <= 0.5, "{speed} %: on air {on_air} s, expected about {secs} s");
    }
}

#[test]
fn the_safety_net_follows_the_speed() {
    let mut rt = session();
    with(&mut rt, |a| a.engine.rules.replay_speed_pct = 75);
    press(&mut rt, "replay");
    crate::tests_obs::on_replay_untimed(&mut rt);
    // 11 s shown at x0.75 is 14.7 s on screen, plus 5 s: about 19.7 s.
    for _ in 0..18 {
        rt.frame(1.0);
    }
    assert!(rt.state.engine.desk.replay, "within the on-screen time plus 5 s");
    assert_eq!(net_lines(&rt), 0);
    for _ in 0..3 {
        rt.frame(1.0);
    }
    assert!(!rt.state.engine.desk.replay);
    assert_eq!(net_lines(&rt), 1);
}

#[test]
fn the_overlay_gets_the_replay_speed_right_before_the_replay_scene() {
    let server = sd_server::start(sd_server::Config { root: std::path::PathBuf::new(), port: 0 }).expect("server on a free port");
    let port = server.addr().port();
    let mut app = App::fixture();
    app.engine.rules.replay_speed_pct = 75;
    app.out.server = Some(std::sync::Arc::new(server));
    let mut rt = runtime(app);
    let mut client = overlay_connect(port);
    // The connect itself is answered with `event` and `replay` on the next poll.
    rt.frame(0.1);
    let _ = overlay_read(&mut client);
    press(&mut rt, "replay");
    let mut waited = 0.0;
    while !rt.state.engine.desk.replay {
        rt.frame(0.25);
        waited += 0.25;
        assert!(waited < 5.0, "the replay never went on air");
    }
    assert_eq!(rt.state.engine.desk.scene, Scene::Replay);
    let msgs = overlay_read(&mut client);
    let at = msgs.iter().position(|m| m["type"] == "scene" && m["id"] == "replay").unwrap_or_else(|| panic!("no replay scene: {msgs:?}"));
    assert!(at > 0, "{msgs:?}");
    assert_eq!(msgs[at - 1], json!({"type":"replay","speed":0.75}), "{msgs:?}");
    assert_eq!(msgs.iter().filter(|m| m["type"] == "replay").count(), 1, "{msgs:?}");
}

#[test]
fn the_overlay_gets_the_replay_speed_with_everything_else() {
    let server = sd_server::start(sd_server::Config { root: std::path::PathBuf::new(), port: 0 }).expect("server on a free port");
    let port = server.addr().port();
    let mut app = App::fixture();
    app.engine.rules.replay_speed_pct = 50;
    app.out.server = Some(std::sync::Arc::new(server));
    // What runs after the server starts and after a pack is activated (`pack::activate`). The
    // server does not cache `replay` for late joiners, so the overlay is connected first.
    let mut client = overlay_connect(port);
    crate::overlay::send_all(&mut app, 0.0);
    let msgs: Vec<Value> = overlay_read(&mut client);
    assert!(msgs.contains(&json!({"type":"replay","speed":0.5})), "{msgs:?}");
}
