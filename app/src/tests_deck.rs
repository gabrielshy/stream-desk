//! The Stream Deck link (`deck_link.rs`): every command through `handle_deck` against the same
//! command as a click, bad messages, the Panic two-press rule, refusal while Panic is on, the
//! state message and the light. One test drives the real local server (port 0, std TCP only)
//! end to end; nothing else opens a socket.

use std::io::{Read, Write};
use std::net::TcpStream;

use rune::Key;
use sd_core::Event;
use sd_model::{Command, Desk, Panic, Scene};
use serde_json::Value;

use crate::deck_link::{self, ARMED_LINE, PANIC_ON, handle_deck};
use crate::dispatch::dispatch;
use crate::state::{App, LogClock, Tab};
use crate::tests::{desk, element_label, key, log_has, on_tab, runtime, with};

fn fixture() -> App {
    let mut a = App::fixture();
    a.log_clock = LogClock::Fixed("12:43");
    a
}

fn msg(cmd: &str, arg: Option<Value>) -> String {
    let mut v = serde_json::json!({ "t": "cmd", "id": "k1", "cmd": cmd });
    if let Some(a) = arg {
        v["arg"] = a;
    }
    v.to_string()
}

fn ack(s: &str) -> Value {
    serde_json::from_str(s).expect("ack is JSON")
}

/// The desk's fields and log texts (what a click changes).
type Seen = (bool, bool, Scene, bool, Panic, Option<u32>, bool, Vec<String>);
/// A deck message and the command its click sends, given the desk before.
type Step = (String, fn(&Desk) -> Command);

fn seen(d: &Desk) -> Seen {
    (d.auto, d.auto_paused, d.scene, d.graphics, d.panic, d.timer_left, d.replay, d.log.iter().map(|l| l.text.clone()).collect())
}

fn state(app: &App, ms: u64) -> Value {
    serde_json::from_str(&deck_link::state(app, ms)).expect("state is JSON")
}

#[test]
fn every_deck_command_changes_the_desk_as_its_click_does() {
    let (mut by_deck, mut by_click) = (fixture(), fixture());
    let steps: Vec<Step> = vec![
        (msg("scene", Some("live-board".into())), |_| Command::PickScene(Scene::LiveBoard)),
        (msg("scene", Some("results".into())), |_| Command::PickScene(Scene::Results)),
        (msg("auto", Some("off".into())), |_| Command::SetAuto(false)),
        (msg("auto", Some("on".into())), |_| Command::SetAuto(true)),
        (msg("auto", Some("toggle".into())), |d| Command::SetAuto(!d.auto)),
        (msg("auto", Some("toggle".into())), |d| Command::SetAuto(!d.auto)),
        (msg("scene", Some("live".into())), |_| Command::PickScene(Scene::Live)),
        (msg("graphics", None), |_| Command::ToggleGraphics),
        (msg("graphics", None), |_| Command::ToggleGraphics),
        (msg("break", Some(10.into())), |_| Command::StartBreak { minutes: 10 }),
        (msg("breakAdjust", Some(5.into())), |_| Command::AdjustTimer { minutes: 5 }),
        (msg("breakAdjust", Some((-2).into())), |_| Command::AdjustTimer { minutes: -2 }),
        (msg("timerAdjust", Some(3.into())), |_| Command::AdjustTimer { minutes: 3 }),
        (msg("timerClear", None), |_| Command::ClearTimer),
        (msg("timer", Some(20.into())), |_| Command::SetTimer { seconds: 1200 }),
        (msg("breakEnd", None), |_| Command::EndBreak),
        (msg("break", None), |_| Command::StartBreak { minutes: 0 }),
        (msg("break", Some(0.into())), |_| Command::StartBreak { minutes: 0 }),
        (msg("breakEnd", None), |_| Command::EndBreak),
        (msg("scene", Some("starting".into())), |_| Command::PickScene(Scene::Starting)),
        (msg("timer", Some(180.into())), |_| Command::SetTimer { seconds: 180 * 60 }),
        (msg("timerAdjust", Some((-60).into())), |_| Command::AdjustTimer { minutes: -60 }),
        (msg("timerClear", None), |_| Command::ClearTimer),
        (msg("scene", Some("live".into())), |_| Command::PickScene(Scene::Live)),
        (msg("replay", None), |_| Command::Replay),
        (msg("replay", None), |_| Command::Replay),
    ];
    for (text, click) in steps {
        let a = ack(&handle_deck(&mut by_deck, 1, &text, 0, 0.0));
        assert_eq!(a["ok"], true, "{text}: {a}");
        assert_eq!(a["id"], "k1");
        let cmd = click(&by_click.engine.desk);
        dispatch(&mut by_click, Event::Command(cmd), 0.0);
        assert_eq!(seen(&by_deck.engine.desk), seen(&by_click.engine.desk), "after {text}");
        assert_eq!(by_deck.out.obs, by_click.out.obs, "the same OBS effects after {text}");
    }
    // Panic: two deck presses against one Panic click.
    handle_deck(&mut by_deck, 1, &msg("panic", None), 1000, 0.0);
    handle_deck(&mut by_deck, 1, &msg("panic", None), 1500, 0.0);
    dispatch(&mut by_click, Event::Command(Command::Panic), 0.0);
    assert_eq!(by_deck.engine.desk.panic, Panic::On);
    assert_eq!(by_deck.engine.desk.log[0], by_click.engine.desk.log[0]);
    assert_eq!(by_deck.out.obs, by_click.out.obs);
}

#[test]
fn a_bad_message_gets_ok_false_and_changes_nothing() {
    let mut a = fixture();
    let before = seen(&a.engine.desk);
    let r = ack(&handle_deck(&mut a, 1, &msg("nope", None), 0, 0.0));
    assert_eq!((r["ok"].clone(), r["id"].clone(), r["err"].clone()), (false.into(), "k1".into(), "unknown command".into()));
    let r = ack(&handle_deck(&mut a, 1, "garbage", 0, 0.0));
    assert_eq!((r["ok"].clone(), r["id"].clone(), r["err"].clone()), (false.into(), "".into(), "not valid JSON".into()));
    let r = ack(&handle_deck(&mut a, 0, &msg("break", Some(181.into())), 0, 0.0));
    assert_eq!(r["ok"], false);
    assert!(r["err"].as_str().unwrap_or_default().contains("break"));
    for bad in [msg("timer", Some(0.into())), msg("timer", None), msg("timerAdjust", Some(0.into()))] {
        assert_eq!(ack(&handle_deck(&mut a, 0, &bad, 0, 0.0))["ok"], false, "{bad}");
    }
    assert_eq!(seen(&a.engine.desk), before);
}

#[test]
fn panic_needs_two_presses_inside_the_window() {
    let mut a = fixture();
    let r = ack(&handle_deck(&mut a, 1, &msg("panic", None), 1000, 0.0));
    assert_eq!(r["ok"], true);
    assert_eq!(a.engine.desk.panic, Panic::Off, "the first press only arms");
    assert_eq!(a.engine.desk.log[0].text, ARMED_LINE);
    let s = state(&a, 1000);
    assert_eq!((s["panic"].clone(), s["armedMs"].clone()), ("armed".into(), 3000.into()));
    assert_eq!(state(&a, 2200)["armedMs"], 1800, "it counts down");

    // A press after the window arms again instead of firing.
    handle_deck(&mut a, 1, &msg("panic", None), 4000, 0.0);
    assert_eq!(a.engine.desk.panic, Panic::Off);
    assert_eq!(state(&a, 4000)["armedMs"], 3000);
    // The second press inside the window fires.
    handle_deck(&mut a, 1, &msg("panic", None), 6999, 0.0);
    assert_eq!(a.engine.desk.panic, Panic::On);
    assert_eq!(a.engine.desk.log[0].text, "Panic. Back shortly slate on air. Auto off.");
    let s = state(&a, 6999);
    assert_eq!((s["panic"].clone(), s["armedMs"].clone(), s["onAir"].clone()), ("on".into(), 0.into(), "safe".into()));
}

#[test]
fn while_panic_is_on_every_deck_command_is_refused() {
    let mut a = fixture();
    dispatch(&mut a, Event::Command(Command::Panic), 0.0);
    let before = seen(&a.engine.desk);
    for text in [msg("scene", Some("live".into())), msg("auto", Some("on".into())), msg("replay", None), msg("graphics", None), msg("break", Some(5.into())), msg("panic", None)] {
        let r = ack(&handle_deck(&mut a, 1, &text, 0, 0.0));
        assert_eq!((r["ok"].clone(), r["err"].clone()), (false.into(), PANIC_ON.into()), "{text}");
    }
    assert_eq!(seen(&a.engine.desk), before);
    // Confirming the return (laptop only) is still Panic: refused too.
    dispatch(&mut a, Event::Command(Command::ReturnToLive), 0.0);
    assert_eq!(ack(&handle_deck(&mut a, 1, &msg("replay", None), 0, 0.0))["ok"], false);
}

#[test]
fn the_arming_clears_when_panic_comes_another_way_or_the_window_runs_out() {
    let mut rt = desk();
    // Armed from the deck; one Esc is not Panic and leaves the arming alone.
    with(&mut rt, |a| {
        handle_deck(a, 1, &msg("panic", None), deck_link::now_ms(0.0), 0.0);
    });
    assert!(rt.state.deck.arm.remaining(0).is_some());
    key(&mut rt, Key::Escape);
    assert_eq!(rt.state.engine.desk.panic, Panic::Off, "one Esc is not Panic");
    assert!(rt.state.deck.arm.remaining(0).is_some(), "and the deck's arming is its own");
    // The window runs out: the next poll clears it.
    for _ in 0..(4 * 60) {
        rt.frame(1.0 / 60.0);
    }
    assert!(rt.state.deck.arm.remaining(0).is_none());

    // Armed again, then Panic from the laptop's button: cleared, so after returning to live a
    // single deck press only arms.
    let now = || deck_link::now_ms(4.0);
    with(&mut rt, |a| {
        handle_deck(a, 1, &msg("panic", None), now(), 4.0);
    });
    assert!(rt.state.deck.arm.remaining(now()).is_some());
    crate::tests::press(&mut rt, "panic");
    assert!(rt.state.engine.desk.panic.is_on());
    assert!(rt.state.deck.arm.remaining(now()).is_none(), "cleared when Panic was triggered another way");
    crate::tests::press(&mut rt, "return-live");
    crate::tests::press(&mut rt, "confirm-live");
    assert_eq!(rt.state.engine.desk.panic, Panic::Off);
    with(&mut rt, |a| {
        handle_deck(a, 1, &msg("panic", None), now() + 100, 4.1);
    });
    assert_eq!(rt.state.engine.desk.panic, Panic::Off, "one press after that only arms");
}

#[test]
fn the_state_message_follows_the_desk() {
    let mut a = fixture();
    let s = state(&a, 0);
    assert_eq!((s["scene"].clone(), s["auto"].clone(), s["graphics"].clone(), s["breakLeft"].clone(), s["replay"].clone()), ("live".into(), true.into(), true.into(), Value::Null, false.into()));
    assert_eq!(s["links"], serde_json::json!({ "liftingcast": "ok", "obs": "ok", "stream": "ok" }));
    handle_deck(&mut a, 1, &msg("scene", Some("coming-up".into())), 0, 0.0);
    handle_deck(&mut a, 1, &msg("auto", Some("off".into())), 0, 0.0);
    handle_deck(&mut a, 1, &msg("graphics", None), 0, 0.0);
    let s = state(&a, 0);
    assert_eq!((s["scene"].clone(), s["auto"].clone(), s["graphics"].clone()), ("coming-up".into(), false.into(), false.into()));
    assert_eq!((s["timerScene"].clone(), s["timerLeft"].clone(), s["breakLeft"].clone()), (true.into(), Value::Null, Value::Null));
    handle_deck(&mut a, 1, &msg("timer", Some(2.into())), 0, 0.0);
    let s = state(&a, 0);
    assert_eq!((s["timerLeft"].clone(), s["breakLeft"].clone()), (120.into(), Value::Null), "Coming up's timer is not a break");
    handle_deck(&mut a, 1, &msg("break", None), 0, 0.0);
    let s = state(&a, 0);
    assert_eq!((s["scene"].clone(), s["breakLeft"].clone(), s["timerScene"].clone()), ("break".into(), Value::Null, true.into()), "a break with no timer");
    handle_deck(&mut a, 1, &msg("break", Some(15.into())), 0, 0.0);
    assert_eq!(state(&a, 0)["breakLeft"], 900);
    dispatch(&mut a, Event::Second, 0.0);
    assert_eq!(state(&a, 0)["breakLeft"], 899, "the countdown");
    assert_eq!(state(&a, 0)["timerLeft"], 899);
    handle_deck(&mut a, 1, &msg("breakEnd", None), 0, 0.0);
    assert_eq!(state(&a, 0)["timerScene"], false);
    handle_deck(&mut a, 1, &msg("replay", None), 0, 0.0);
    let len = crate::effects::replay_on_screen_s(&a.engine.rules);
    if let Some(answer) = a.out.obs.answer(0.0, len) {
        dispatch(&mut a, answer, 0.0);
    }
    let s = state(&a, 0);
    assert_eq!((s["replay"].clone(), s["onAir"].clone()), (true.into(), "replay".into()));
    handle_deck(&mut a, 1, &msg("panic", None), 500, 0.0);
    let s = state(&a, 1500);
    assert_eq!((s["panic"].clone(), s["armedMs"].clone()), ("armed".into(), 2000.into()));
}

#[test]
fn the_light_and_the_tab_follow_the_client_count() {
    let mut rt = on_tab(runtime(App::start()), Tab::StreamDeck);
    assert_eq!(element_label(&rt, "deck-status").as_deref(), Some("Not connected"));
    assert!(rt.find("deck-not-built").is_none());
    let texts: Vec<String> = rt.elements().into_iter().filter_map(|e| e.text).collect();
    assert!(texts.iter().any(|t| t == "Install the Stream Desk plugin file in Elgato's Stream Deck software."), "How to connect is there");
    with(&mut rt, |a| {
        deck_link::refresh_light(a, Some(1));
    });
    assert_eq!(element_label(&rt, "deck-status").as_deref(), Some("Connected"));
    with(&mut rt, |a| {
        deck_link::refresh_light(a, Some(2));
    });
    assert_eq!(element_label(&rt, "deck-status").as_deref(), Some("Connected (2 Stream Deck apps)"));
    let mut rt = on_tab(rt, Tab::Live);
    assert_eq!(element_label(&rt, "light-stream-deck").as_deref(), Some("Stream Deck: Connected"));
    with(&mut rt, |a| {
        deck_link::refresh_light(a, Some(0));
    });
    assert_eq!(element_label(&rt, "light-stream-deck").as_deref(), Some("Stream Deck: Not connected"));
    assert_eq!(rt.state.status.stream_deck, sd_model::Link::Unknown);
}

/// One HTTP request to the local server; returns the body.
fn http(port: u16, req: &str) -> String {
    let mut s = TcpStream::connect(("127.0.0.1", port)).expect("connect");
    s.write_all(req.as_bytes()).expect("write");
    let mut out = String::new();
    s.read_to_string(&mut out).expect("read");
    out.split("\r\n\r\n").nth(1).unwrap_or_default().to_string()
}

#[test]
fn through_the_local_server_state_goes_out_and_commands_come_in() {
    let server = sd_server::start(sd_server::Config { root: std::path::PathBuf::new(), port: 0 }).expect("server on a free port");
    let port = server.addr().port();
    let mut app = fixture();
    app.out.server = Some(std::sync::Arc::new(server));
    let mut rt = runtime(app);
    rt.frame(0.05);
    let get = format!("GET /deck/state HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n");
    let s: Value = serde_json::from_str(&http(port, &get)).expect("state served");
    assert_eq!(s["scene"], "live");
    // No deck WebSocket client: the light is grey.
    assert_eq!(rt.state.status.stream_deck, sd_model::Link::Unknown);

    let body = msg("scene", Some("results".into()));
    let post = format!("POST /deck/cmd HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
    assert!(http(port, &post).contains("\"ok\":true"));
    for _ in 0..20 {
        rt.frame(0.05);
        if rt.state.engine.desk.scene == Scene::Results {
            break;
        }
    }
    assert_eq!(rt.state.engine.desk.scene, Scene::Results);
    assert!(log_has(&rt.state, "Results"));
    let s: Value = serde_json::from_str(&http(port, &get)).expect("state served");
    assert_eq!(s["scene"], "results", "the new state was pushed");
    // The overlay server serves nothing without a pack.
    let page = format!("GET /overlay/index.html HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n");
    assert_eq!(http(port, &page), "not found");
}
