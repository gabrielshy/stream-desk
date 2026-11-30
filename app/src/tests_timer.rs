//! Countdown timers on Break, Starting soon and Coming up: every one goes on air with no timer,
//! the Controls dock's Timer section adds, adjusts and removes one, and what happens at zero.
//! The overlay check reads the server's replayed `countdown` over a plain std TCP WebSocket.

use std::io::{Read, Write};
use std::net::TcpStream;
use std::time::Duration;

use rune::{Key, Runtime};
use sd_core::{Event, MeetEvent};
use sd_model::{Command, Panic, Scene};
use serde_json::Value;

use crate::dispatch::dispatch;
use crate::effects::SimReplay;
use crate::state::{App, Tab};
use crate::tests::{desk, key, log_has, on_tab, press, runtime, type_text, with};

fn text_of(rt: &Runtime<App>, key: &str) -> Option<String> {
    rt.elements().into_iter().find(|e| e.key.as_deref() == Some(key)).and_then(|e| e.text)
}

fn label_of(rt: &Runtime<App>, key: &str) -> Option<String> {
    rt.elements().into_iter().find(|e| e.key.as_deref() == Some(key)).and_then(|e| e.label)
}

fn run(rt: &mut Runtime<App>, cmd: Command) {
    with(rt, |a| dispatch(a, Event::Command(cmd), 0.0));
}

fn left(rt: &Runtime<App>) -> Option<u32> {
    rt.state.engine.desk.timer_left
}

/// Runs whole virtual seconds.
fn seconds(rt: &mut Runtime<App>, n: u32) {
    for _ in 0..n {
        rt.frame(1.0);
    }
}

/// Every text frame `/live` replays to a new overlay (the latest of each message type).
fn overlay_replay(port: u16) -> Vec<Value> {
    overlay_read(&mut overlay_connect(port))
}

/// A `/live` client, connected and past the handshake.
pub fn overlay_connect(port: u16) -> TcpStream {
    let mut s = TcpStream::connect(("127.0.0.1", port)).expect("connect");
    s.set_read_timeout(Some(Duration::from_millis(500))).expect("timeout");
    let req = format!(
        "GET /live HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\n\r\n"
    );
    s.write_all(req.as_bytes()).expect("handshake");
    let mut head = Vec::new();
    let mut b = [0u8; 1];
    while !head.ends_with(b"\r\n\r\n") {
        s.read_exact(&mut b).expect("handshake answer");
        head.push(b[0]);
    }
    assert!(String::from_utf8_lossy(&head).starts_with("HTTP/1.1 101"), "{}", String::from_utf8_lossy(&head));
    s
}

/// The text frames that arrive on `s`, in order, until none arrives for half a second.
pub fn overlay_read(s: &mut TcpStream) -> Vec<Value> {
    let mut out = Vec::new();
    let mut hdr = [0u8; 2];
    // Frames from the server are unmasked; stop once nothing more arrives.
    while s.read_exact(&mut hdr).is_ok() {
        let mut len = u64::from(hdr[1] & 0x7f);
        if len == 126 {
            let mut l = [0u8; 2];
            s.read_exact(&mut l).expect("length");
            len = u64::from(u16::from_be_bytes(l));
        } else if len == 127 {
            let mut l = [0u8; 8];
            s.read_exact(&mut l).expect("length");
            len = u64::from_be_bytes(l);
        }
        let mut body = vec![0u8; usize::try_from(len).expect("frame size")];
        s.read_exact(&mut body).expect("frame body");
        if hdr[0] & 0x0f == 1 {
            out.push(serde_json::from_slice(&body).expect("contract JSON"));
        }
    }
    out
}

fn countdown_of(msgs: &[Value]) -> Option<&Value> {
    msgs.iter().find(|m| m["type"] == "countdown")
}

#[test]
fn break_goes_on_air_with_no_timer_and_the_overlay_gets_countdown_null() {
    let server = sd_server::start(sd_server::Config { root: std::path::PathBuf::new(), port: 0 }).expect("server on a free port");
    let port = server.addr().port();
    let mut app = App::fixture();
    app.out.server = Some(std::sync::Arc::new(server));
    let mut rt = runtime(app);
    press(&mut rt, "break");
    let d = &rt.state.engine.desk;
    assert_eq!((d.scene, d.timer_left), (Scene::Break, None));
    assert!(log_has(&rt.state, "Break started. No timer."));
    assert_eq!(label_of(&rt, "break").as_deref(), Some("End break"), "the Break key now ends it");
    let msgs = overlay_replay(port);
    assert!(msgs.iter().any(|m| m["type"] == "scene" && m["id"] == "break"), "{msgs:?}");
    assert_eq!(countdown_of(&msgs), Some(&serde_json::json!({"type":"countdown","seconds":null})));
    // A timer added on the desk reaches the overlay as seconds.
    press(&mut rt, "timer-5");
    let secs = countdown_of(&overlay_replay(port)).map(|c| c["seconds"].clone());
    assert!(secs.as_ref().and_then(Value::as_u64).is_some_and(|s| (298..=300).contains(&s)), "{secs:?}");
    press(&mut rt, "timer-remove");
    assert_eq!(countdown_of(&overlay_replay(port)).map(|c| c["seconds"].clone()), Some(Value::Null), "removed: null again");
    press(&mut rt, "break");
    assert_eq!(rt.state.engine.desk.scene, Scene::Live);
    assert_eq!(label_of(&rt, "break").as_deref(), Some("Break"));
}

#[test]
fn the_timer_section_shows_only_on_a_timer_scene_with_panic_off() {
    let mut rt = desk();
    assert!(rt.find("timer").is_none(), "not on Live");
    for scene in [Scene::Break, Scene::Starting, Scene::ComingUp] {
        run(&mut rt, Command::PickScene(scene));
        assert!(rt.find("timer").is_some(), "{scene:?}");
        assert!(rt.elements().iter().any(|e| e.text.as_deref() == Some("Add timer")), "{scene:?}: the heading");
        assert!(rt.find("timer-5").is_some() && rt.find("timer-10").is_some() && rt.find("timer-15").is_some());
        assert!(rt.find("timer-minutes").is_some() && rt.find("timer-add").is_some());
        assert!(rt.find("timer-remove").is_none(), "no timer yet");
    }
    for scene in [Scene::Live, Scene::LiveBoard, Scene::Flight, Scene::Results, Scene::Thanks] {
        run(&mut rt, Command::PickScene(scene));
        assert!(rt.find("timer").is_none(), "{scene:?}");
    }
    run(&mut rt, Command::PickScene(Scene::Break));
    run(&mut rt, Command::Panic);
    assert_eq!(rt.state.engine.desk.panic, Panic::On);
    assert!(rt.find("timer").is_none(), "Panic hides it");
}

#[test]
fn a_preset_and_a_typed_value_each_add_a_timer() {
    let mut rt = desk();
    run(&mut rt, Command::PickScene(Scene::Starting));
    press(&mut rt, "timer-10");
    assert!(matches!(left(&rt), Some(599..=600)), "{:?}", left(&rt));
    assert!(log_has(&rt.state, "Timer set, 10 min."));
    assert!(rt.find("timer-5").is_none() && rt.find("timer-remove").is_some(), "the running timer replaces Add timer");
    let spoken = label_of(&rt, "timer-clock").unwrap_or_default();
    assert!(spoken == "Starting soon, 10:00 left" || spoken.starts_with("Starting soon, 09:5"), "{spoken}");
    press(&mut rt, "timer-remove");
    assert_eq!(left(&rt), None);

    // Typed, then Enter.
    press(&mut rt, "timer-minutes");
    type_text(&mut rt, "25");
    assert_eq!(rt.state.timer_minutes.text, "25");
    key(&mut rt, Key::Enter);
    assert!(matches!(left(&rt), Some(1499..=1500)), "{:?}", left(&rt));
    assert!(log_has(&rt.state, "Timer set, 25 min."));
    assert!(rt.state.timer_minutes.text.is_empty(), "the field empties once the timer is added");

    // Typed, then the Add key; out of range does nothing.
    press(&mut rt, "timer-remove");
    press(&mut rt, "timer-minutes");
    type_text(&mut rt, "181");
    press(&mut rt, "timer-add");
    assert_eq!(left(&rt), None, "181 is past the 180 minute limit");
    with(&mut rt, |a| a.timer_minutes.replace_text(""));
    press(&mut rt, "timer-minutes");
    type_text(&mut rt, "7");
    press(&mut rt, "timer-add");
    assert!(matches!(left(&rt), Some(419..=420)), "{:?}", left(&rt));
}

#[test]
fn typing_in_the_minutes_field_takes_digits_only_and_no_hotkey_fires() {
    let mut rt = desk();
    run(&mut rt, Command::PickScene(Scene::ComingUp));
    press(&mut rt, "timer-minutes");
    type_text(&mut rt, "1r2hx34");
    assert_eq!(rt.state.timer_minutes.text, "123", "digits only, at most three");
    let d = &rt.state.engine.desk;
    assert!(!d.replay && d.graphics, "R and H did nothing");
    assert_eq!(rt.state.out.obs.replay, SimReplay::Idle, "no replay was asked of OBS");
    // Esc leaves the field; it never counts towards Esc twice.
    key(&mut rt, Key::Escape);
    key(&mut rt, Key::Escape);
    assert_eq!(rt.state.engine.desk.panic, Panic::Off);
    assert!(rt.state.last_escape.is_some(), "the second Esc, with the field left, is a first press");
}

#[test]
fn plus_minus_and_remove_change_the_running_timer() {
    let mut rt = desk();
    run(&mut rt, Command::PickScene(Scene::Break));
    run(&mut rt, Command::SetTimer { seconds: 300 });
    press(&mut rt, "timer-plus");
    // A tick may land during a press's frames.
    assert!(matches!(left(&rt), Some(359..=360)), "{:?}", left(&rt));
    assert!(log_has(&rt.state, "Timer plus 1 min."));
    press(&mut rt, "timer-minus");
    press(&mut rt, "timer-minus");
    assert!(matches!(left(&rt), Some(238..=240)), "{:?}", left(&rt));
    assert!(log_has(&rt.state, "Timer minus 1 min."));
    assert!(text_of(&rt, "scene-timer").is_some_and(|t| t.starts_with("03:5") || t.starts_with("04:00")), "the Program bar shows it");
    press(&mut rt, "timer-remove");
    assert_eq!(left(&rt), None);
    assert_eq!(rt.state.engine.desk.scene, Scene::Break, "the break goes on");
    assert!(log_has(&rt.state, "Timer removed."));
    assert!(rt.find("scene-timer").is_none() && rt.find("timer-5").is_some());
}

#[test]
fn past_an_hour_the_countdown_reads_h_mm_ss() {
    let mut rt = desk();
    run(&mut rt, Command::PickScene(Scene::Starting));
    run(&mut rt, Command::SetTimer { seconds: 3 * 3600 });
    assert_eq!(text_of(&rt, "scene-timer").as_deref(), Some("3:00:00"));
    assert_eq!(crate::ui::controls::mmss(3599), "59:59");
    assert_eq!(crate::ui::controls::mmss(3600), "1:00:00");
    assert_eq!(crate::ui::controls::mmss(5), "00:05");
}

#[test]
fn a_timer_at_zero_ends_a_break_but_leaves_starting_soon_and_a_manual_coming_up() {
    let mut rt = desk();
    run(&mut rt, Command::PickScene(Scene::Break));
    run(&mut rt, Command::SetTimer { seconds: 3 });
    seconds(&mut rt, 5);
    assert_eq!(rt.state.engine.desk.scene, Scene::Live);
    assert!(log_has(&rt.state, "Break over. Back to Live."));

    for scene in [Scene::Starting, Scene::ComingUp] {
        run(&mut rt, Command::PickScene(scene));
        run(&mut rt, Command::SetTimer { seconds: 3 });
        seconds(&mut rt, 5);
        assert_eq!(rt.state.engine.desk.scene, scene, "{scene:?} stays on air");
        assert_eq!(left(&rt), None);
        assert!(rt.find("timer-5").is_some(), "{scene:?}: Add timer is back");
    }
}

#[test]
fn an_automated_coming_up_returns_to_live_at_zero() {
    let mut rt = desk();
    with(&mut rt, |a| a.engine.rules.coming_up_min = 1);
    with(&mut rt, |a| dispatch(a, Event::Meet(MeetEvent::LiftChanged), 0.0));
    assert_eq!(rt.state.engine.desk.scene, Scene::ComingUp);
    assert!(left(&rt).is_some());
    seconds(&mut rt, 62);
    assert_eq!(rt.state.engine.desk.scene, Scene::Live);
    assert!(log_has(&rt.state, "Coming up over. Back to Live."));
    // At 0 minutes (the default) it goes on air with no countdown.
    with(&mut rt, |a| a.engine.rules.coming_up_min = 0);
    with(&mut rt, |a| dispatch(a, Event::Meet(MeetEvent::LiftChanged), 0.0));
    assert_eq!((rt.state.engine.desk.scene, left(&rt)), (Scene::ComingUp, None));
}

#[test]
fn a_lifter_call_ends_a_break_with_no_timer() {
    let mut rt = desk();
    press(&mut rt, "break");
    assert_eq!((rt.state.engine.desk.scene, left(&rt)), (Scene::Break, None));
    with(&mut rt, |a| dispatch(a, Event::Meet(MeetEvent::LifterCalled), 0.0));
    assert_eq!(rt.state.engine.desk.scene, Scene::Live);
    assert!(log_has(&rt.state, "Break ended. Next lifter called. Back to Live."));
}

#[test]
fn the_coming_up_rule_says_no_countdown_at_zero_and_its_stepper_reaches_zero() {
    let mut rt = on_tab(desk(), Tab::Automation);
    assert_eq!(rt.state.engine.rules.coming_up_min, 0);
    assert_eq!(text_of(&rt, "timing-coming-up-unit").as_deref(), Some("No countdown"));
    press(&mut rt, "timing-coming-up-plus");
    assert_eq!(rt.state.engine.rules.coming_up_min, 1);
    assert_eq!(text_of(&rt, "timing-coming-up-unit").as_deref(), Some("min, ends on the next clock"));
    press(&mut rt, "timing-coming-up-minus");
    assert_eq!(rt.state.engine.rules.coming_up_min, 0, "the stepper allows 0");
    assert_eq!(text_of(&rt, "timing-coming-up-unit").as_deref(), Some("No countdown"));
}
