//! The Stream Deck link, pure logic: the state message pushed to deck clients, the parser for
//! client commands, acks, and the Panic two-press rule. No I/O, no clock (time is passed in).
//!
//! The app owns one [`PanicArm`] and feeds every Panic request from every client (plugin
//! WebSocket, HTTP) through it, so all clients get the same rule. Returning from Panic is
//! deliberately not a deck command: it stays on the laptop.

use sd_model::{Command, Desk, Link, Panic, Scene, Status};
use serde_json::{json, Value};

/// Largest accepted client message in bytes.
pub const MAX_MESSAGE: usize = 4096;
/// Longest accepted request id in characters.
pub const MAX_ID: usize = 64;
/// How long a first Panic press stays armed.
pub const ARM_WINDOW_MS: u64 = 3000;
/// Longest countdown a deck command may ask for, in minutes (3 hours).
const TIMER_MAX_MIN: i64 = 180;

fn link(l: Link) -> &'static str {
    match l {
        Link::Ok => "ok",
        Link::Warn => "warn",
        Link::Down => "down",
        Link::Unknown => "unknown",
    }
}

/// The state message for deck clients. `armed_ms` is the time left on an armed Panic press.
pub fn state_json(desk: &Desk, status: &Status, armed_ms: Option<u32>) -> String {
    let scene = serde_json::to_value(desk.scene).unwrap_or(Value::Null);
    let on_air = if desk.panic.is_on() {
        "safe"
    } else if desk.replay {
        "replay"
    } else {
        "live"
    };
    let panic = match desk.panic {
        Panic::On => "on",
        Panic::Confirming => "confirming",
        Panic::Off if armed_ms.is_some() => "armed",
        Panic::Off => "off",
    };
    json!({
        "t": "state",
        "v": 1,
        "scene": scene,
        "onAir": on_air,
        "auto": desk.auto,
        "autoPaused": desk.auto_paused,
        "graphics": desk.graphics,
        "panic": panic,
        "armedMs": if desk.panic == Panic::Off { armed_ms.unwrap_or(0) } else { 0 },
        "breakLeft": if desk.scene == Scene::Break { desk.timer_left } else { None },
        "timerLeft": desk.timer_left,
        "timerScene": desk.scene.has_timer() && !desk.panic.is_on(),
        "replay": desk.replay,
        "links": {
            "liftingcast": link(status.liftingcast),
            "obs": link(status.obs),
            "stream": link(status.stream),
        },
    })
    .to_string()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AutoArg {
    On,
    Off,
    Toggle,
}

/// A parsed deck command.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeckCmd {
    Scene(Scene),
    Auto(AutoArg),
    Replay,
    ToggleGraphics,
    /// Minutes of countdown; 0 is a break with no timer.
    StartBreak(u32),
    /// Minutes to add (or, negative, take off) the running timer.
    AdjustTimer(i32),
    EndBreak,
    /// Minutes of countdown for the scene on air.
    SetTimer(u32),
    ClearTimer,
    /// Subject to the two-press rule ([`PanicArm`]); never resolves to a `Command` directly.
    Panic,
}

impl DeckCmd {
    /// The engine command for this request given the current desk. `None` for `Panic`, which
    /// the caller sends as `Command::Panic` only once [`PanicArm::press`] says `Fire`.
    pub fn resolve(&self, desk: &Desk) -> Option<Command> {
        Some(match *self {
            DeckCmd::Scene(s) => Command::PickScene(s),
            DeckCmd::Auto(AutoArg::On) => Command::SetAuto(true),
            DeckCmd::Auto(AutoArg::Off) => Command::SetAuto(false),
            DeckCmd::Auto(AutoArg::Toggle) => Command::SetAuto(!desk.auto),
            DeckCmd::Replay => Command::Replay,
            DeckCmd::ToggleGraphics => Command::ToggleGraphics,
            DeckCmd::StartBreak(m) => Command::StartBreak { minutes: m },
            DeckCmd::AdjustTimer(m) => Command::AdjustTimer { minutes: m },
            DeckCmd::EndBreak => Command::EndBreak,
            DeckCmd::SetTimer(m) => Command::SetTimer { seconds: m.saturating_mul(60) },
            DeckCmd::ClearTimer => Command::ClearTimer,
            DeckCmd::Panic => return None,
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Request {
    pub id: String,
    pub cmd: DeckCmd,
}

/// Parse `{"t":"cmd","id":"c1","cmd":"scene","arg":"live-board"}`.
pub fn parse(text: &str) -> Result<Request, String> {
    if text.len() > MAX_MESSAGE {
        return Err("message too large".into());
    }
    let v: Value = serde_json::from_str(text).map_err(|_| "not valid JSON".to_string())?;
    let obj = v.as_object().ok_or("expected an object")?;
    if obj.get("t").and_then(Value::as_str) != Some("cmd") {
        return Err("expected t=cmd".into());
    }
    let id = obj
        .get("id")
        .and_then(Value::as_str)
        .ok_or("missing id")?;
    if id.is_empty() {
        return Err("empty id".into());
    }
    if id.chars().count() > MAX_ID {
        return Err("id too long".into());
    }
    let name = obj
        .get("cmd")
        .and_then(Value::as_str)
        .ok_or("missing cmd")?;
    let arg = obj.get("arg");
    let cmd = match name {
        "scene" => {
            let s = arg.and_then(Value::as_str).ok_or("scene needs a scene id")?;
            let scene = serde_json::from_value::<Scene>(Value::String(s.to_string()))
                .map_err(|_| "unknown scene".to_string())?;
            DeckCmd::Scene(scene)
        }
        "auto" => match arg.and_then(Value::as_str) {
            Some("on") => DeckCmd::Auto(AutoArg::On),
            Some("off") => DeckCmd::Auto(AutoArg::Off),
            Some("toggle") => DeckCmd::Auto(AutoArg::Toggle),
            _ => return Err("auto needs on, off or toggle".into()),
        },
        "replay" => DeckCmd::Replay,
        "graphics" => DeckCmd::ToggleGraphics,
        "break" => match arg.filter(|a| !a.is_null()) {
            None => DeckCmd::StartBreak(0),
            Some(a) => {
                let m = a.as_i64().ok_or("break minutes must be a whole number")?;
                if !(0..=TIMER_MAX_MIN).contains(&m) {
                    return Err("break minutes must be 0 (no timer) to 180".into());
                }
                DeckCmd::StartBreak(m as u32)
            }
        },
        "timer" => {
            let m = arg.and_then(Value::as_i64).ok_or("timer needs minutes")?;
            if !(1..=TIMER_MAX_MIN).contains(&m) {
                return Err("timer minutes must be 1 to 180".into());
            }
            DeckCmd::SetTimer(m as u32)
        }
        "timerAdjust" | "breakAdjust" => {
            let m = arg
                .and_then(Value::as_i64)
                .ok_or_else(|| format!("{name} needs minutes"))?;
            if m == 0 || !(-60..=60).contains(&m) {
                return Err(format!("{name} minutes must be -60 to 60, not 0"));
            }
            DeckCmd::AdjustTimer(m as i32)
        }
        "timerClear" => DeckCmd::ClearTimer,
        "breakEnd" => DeckCmd::EndBreak,
        "panic" => DeckCmd::Panic,
        _ => return Err("unknown command".into()),
    };
    Ok(Request {
        id: id.to_string(),
        cmd,
    })
}

/// `{"t":"ack","id":"c1","ok":true}` or with `"err"` when not ok.
pub fn ack_json(id: &str, ok: bool, err: Option<&str>) -> String {
    let mut v = json!({ "t": "ack", "id": id, "ok": ok });
    if let (false, Some(e)) = (ok, err) {
        v["err"] = Value::String(e.to_string());
    }
    v.to_string()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Press {
    Armed,
    Fire,
}

/// Panic needs two presses within [`ARM_WINDOW_MS`]. Time is passed in by the caller.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PanicArm {
    armed_at: Option<u64>,
}

impl PanicArm {
    /// First press arms; a second press strictly inside the window fires and disarms. A press
    /// at or after the window's end arms again.
    pub fn press(&mut self, now_ms: u64) -> Press {
        match self.armed_at {
            Some(t) if now_ms >= t && now_ms - t < ARM_WINDOW_MS => {
                self.armed_at = None;
                Press::Fire
            }
            _ => {
                self.armed_at = Some(now_ms);
                Press::Armed
            }
        }
    }

    /// Milliseconds left in the window, `None` when not armed or expired.
    pub fn remaining(&self, now_ms: u64) -> Option<u32> {
        let t = self.armed_at?;
        let used = now_ms.checked_sub(t)?;
        if used >= ARM_WINDOW_MS {
            return None;
        }
        Some((ARM_WINDOW_MS - used) as u32)
    }

    pub fn clear(&mut self) {
        self.armed_at = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cmd(name: &str, arg: Option<Value>) -> String {
        let mut v = json!({"t":"cmd","id":"c1","cmd":name});
        if let Some(a) = arg {
            v["arg"] = a;
        }
        v.to_string()
    }

    fn ok(name: &str, arg: Option<Value>) -> DeckCmd {
        parse(&cmd(name, arg)).unwrap().cmd
    }

    fn err(name: &str, arg: Option<Value>) -> String {
        parse(&cmd(name, arg)).unwrap_err()
    }

    #[test]
    fn state_defaults() {
        let v: Value =
            serde_json::from_str(&state_json(&Desk::default(), &Status::default(), None)).unwrap();
        assert_eq!(
            v,
            json!({"t":"state","v":1,"scene":"live","onAir":"live","auto":false,"autoPaused":false,
                "graphics":true,"panic":"off","armedMs":0,"breakLeft":null,"timerLeft":null,
                "timerScene":false,"replay":false,
                "links":{"liftingcast":"unknown","obs":"unknown","stream":"unknown"}})
        );
    }

    #[test]
    fn state_fields_and_on_air() {
        let mut d = Desk {
            auto: true,
            auto_paused: true,
            scene: Scene::LiveBoard,
            graphics: false,
            ..Desk::default()
        };
        let st = Status {
            liftingcast: Link::Ok,
            obs: Link::Warn,
            stream: Link::Down,
            ..Status::default()
        };
        let v: Value = serde_json::from_str(&state_json(&d, &st, None)).unwrap();
        assert_eq!(v["scene"], "live-board");
        assert_eq!(v["auto"], true);
        assert_eq!(v["autoPaused"], true);
        assert_eq!(v["graphics"], false);
        assert!(v["breakLeft"].is_null() && v["timerLeft"].is_null());
        assert_eq!(v["timerScene"], false);
        assert_eq!(v["links"], json!({"liftingcast":"ok","obs":"warn","stream":"down"}));
        d.replay = true;
        let v: Value = serde_json::from_str(&state_json(&d, &st, None)).unwrap();
        assert_eq!(v["onAir"], "replay");
        assert_eq!(v["replay"], true);
        for p in [Panic::On, Panic::Confirming] {
            d.panic = p;
            let v: Value = serde_json::from_str(&state_json(&d, &st, Some(500))).unwrap();
            assert_eq!(v["onAir"], "safe");
            assert_eq!(v["armedMs"], 0);
        }
        d.panic = Panic::On;
        let v: Value = serde_json::from_str(&state_json(&d, &st, None)).unwrap();
        assert_eq!(v["panic"], "on");
        d.panic = Panic::Confirming;
        let v: Value = serde_json::from_str(&state_json(&d, &st, None)).unwrap();
        assert_eq!(v["panic"], "confirming");
    }

    #[test]
    fn state_timer_fields() {
        let v = |d: &Desk| -> Value { serde_json::from_str(&state_json(d, &Status::default(), None)).unwrap() };
        // A break with no timer, then with one.
        let mut d = Desk { scene: Scene::Break, ..Desk::default() };
        let s = v(&d);
        assert!(s["breakLeft"].is_null() && s["timerLeft"].is_null());
        assert_eq!(s["timerScene"], true);
        d.timer_left = Some(95);
        let s = v(&d);
        assert_eq!((s["breakLeft"].clone(), s["timerLeft"].clone()), (json!(95), json!(95)));
        // Starting soon and Coming up: the timer is not a break.
        for scene in [Scene::Starting, Scene::ComingUp] {
            let d = Desk { scene, timer_left: Some(300), ..Desk::default() };
            let s = v(&d);
            assert!(s["breakLeft"].is_null(), "{scene:?}");
            assert_eq!((s["timerLeft"].clone(), s["timerScene"].clone()), (json!(300), json!(true)), "{scene:?}");
        }
        for scene in [Scene::Live, Scene::LiveBoard, Scene::Replay, Scene::Flight, Scene::Results, Scene::Thanks] {
            assert_eq!(v(&Desk { scene, ..Desk::default() })["timerScene"], false, "{scene:?}");
        }
        // Under Panic the slate is on air: no timer slot.
        let d = Desk { scene: Scene::Break, panic: Panic::On, ..Desk::default() };
        assert_eq!(v(&d)["timerScene"], false);
    }

    #[test]
    fn state_armed() {
        let d = Desk::default();
        let v: Value =
            serde_json::from_str(&state_json(&d, &Status::default(), Some(1200))).unwrap();
        assert_eq!(v["panic"], "armed");
        assert_eq!(v["armedMs"], 1200);
        assert_eq!(v["onAir"], "live");
    }

    #[test]
    fn every_scene_id_round_trips() {
        for s in Scene::ALL {
            let id = serde_json::to_value(s).unwrap();
            assert_eq!(ok("scene", Some(id.clone())), DeckCmd::Scene(s));
            let d = Desk { scene: s, ..Desk::default() };
            let v: Value = serde_json::from_str(&state_json(&d, &Status::default(), None)).unwrap();
            assert_eq!(v["scene"], id);
        }
    }

    #[test]
    fn parse_scene_errors() {
        assert!(err("scene", Some(json!("nope"))).contains("unknown scene"));
        assert!(err("scene", Some(json!(3))).contains("scene id"));
        assert!(err("scene", None).contains("scene id"));
    }

    #[test]
    fn parse_auto() {
        assert_eq!(ok("auto", Some(json!("on"))), DeckCmd::Auto(AutoArg::On));
        assert_eq!(ok("auto", Some(json!("off"))), DeckCmd::Auto(AutoArg::Off));
        assert_eq!(ok("auto", Some(json!("toggle"))), DeckCmd::Auto(AutoArg::Toggle));
        assert!(err("auto", Some(json!("maybe"))).contains("auto needs"));
        assert!(err("auto", Some(json!(true))).contains("auto needs"));
        assert!(err("auto", None).contains("auto needs"));
    }

    #[test]
    fn parse_simple_commands_ignore_arg() {
        assert_eq!(ok("replay", None), DeckCmd::Replay);
        assert_eq!(ok("graphics", None), DeckCmd::ToggleGraphics);
        assert_eq!(ok("breakEnd", None), DeckCmd::EndBreak);
        assert_eq!(ok("panic", None), DeckCmd::Panic);
        assert_eq!(ok("replay", Some(json!("x"))), DeckCmd::Replay);
    }

    #[test]
    fn parse_break() {
        assert_eq!(ok("break", None), DeckCmd::StartBreak(0), "no arg: no timer");
        assert_eq!(ok("break", Some(json!(null))), DeckCmd::StartBreak(0));
        assert_eq!(ok("break", Some(json!(0))), DeckCmd::StartBreak(0));
        assert_eq!(ok("break", Some(json!(1))), DeckCmd::StartBreak(1));
        assert_eq!(ok("break", Some(json!(60))), DeckCmd::StartBreak(60));
        assert_eq!(ok("break", Some(json!(180))), DeckCmd::StartBreak(180));
        for bad in [json!(181), json!(-5), json!(1.5), json!("10"), json!(1e30), json!(true)] {
            assert!(err("break", Some(bad.clone())).contains("break"), "{bad}");
        }
    }

    #[test]
    fn parse_timer_and_timer_clear() {
        assert_eq!(ok("timer", Some(json!(1))), DeckCmd::SetTimer(1));
        assert_eq!(ok("timer", Some(json!(180))), DeckCmd::SetTimer(180));
        for bad in [json!(0), json!(181), json!(-1), json!(2.5), json!("10"), json!(null)] {
            assert!(err("timer", Some(bad.clone())).contains("timer"), "{bad}");
        }
        assert!(err("timer", None).contains("timer"));
        assert_eq!(ok("timerClear", None), DeckCmd::ClearTimer);
        assert_eq!(ok("timerClear", Some(json!(3))), DeckCmd::ClearTimer);
    }

    #[test]
    fn parse_timer_adjust_and_its_break_alias() {
        for name in ["timerAdjust", "breakAdjust"] {
            assert_eq!(ok(name, Some(json!(5))), DeckCmd::AdjustTimer(5));
            assert_eq!(ok(name, Some(json!(-5))), DeckCmd::AdjustTimer(-5));
            assert_eq!(ok(name, Some(json!(-60))), DeckCmd::AdjustTimer(-60));
            assert_eq!(ok(name, Some(json!(60))), DeckCmd::AdjustTimer(60));
            for bad in [json!(0), json!(61), json!(-61), json!("1"), json!(2.5)] {
                assert!(err(name, Some(bad.clone())).contains(name), "{name} {bad}");
            }
            assert!(err(name, None).contains(name));
        }
    }

    #[test]
    fn parse_envelope_errors() {
        assert_eq!(err("return", None), "unknown command");
        assert_eq!(err("returnToLive", None), "unknown command");
        assert_eq!(err("confirm", None), "unknown command");
        assert!(parse("").is_err());
        assert!(parse("garbage").is_err());
        assert!(parse("[1,2]").is_err());
        assert!(parse("null").is_err());
        assert!(parse("\"cmd\"").is_err());
        assert!(parse(r#"{"t":"state","id":"a","cmd":"replay"}"#).is_err());
        assert!(parse(r#"{"id":"a","cmd":"replay"}"#).is_err());
        assert!(parse(r#"{"t":"cmd","cmd":"replay"}"#).unwrap_err().contains("id"));
        assert!(parse(r#"{"t":"cmd","id":5,"cmd":"replay"}"#).is_err());
        assert!(parse(r#"{"t":"cmd","id":"","cmd":"replay"}"#).is_err());
        assert!(parse(r#"{"t":"cmd","id":"a"}"#).unwrap_err().contains("cmd"));
        assert!(parse(r#"{"t":"cmd","id":"a","cmd":7}"#).is_err());
    }

    #[test]
    fn id_length_cap() {
        let good = "x".repeat(64);
        let bad = "x".repeat(65);
        let m = |id: &str| format!(r#"{{"t":"cmd","id":"{id}","cmd":"replay"}}"#);
        assert_eq!(parse(&m(&good)).unwrap().id, good);
        assert_eq!(parse(&m(&bad)).unwrap_err(), "id too long");
        // Counted in characters, not bytes.
        assert!(parse(&m(&"é".repeat(64))).is_ok());
    }

    #[test]
    fn oversized_message_rejected() {
        let pad = " ".repeat(MAX_MESSAGE);
        let m = format!(r#"{{"t":"cmd","id":"a","cmd":"replay"{pad}}}"#);
        assert_eq!(parse(&m).unwrap_err(), "message too large");
        assert!(parse(r#"{"t":"cmd","id":"a","cmd":"replay"}"#).is_ok());
    }

    #[test]
    fn hostile_input_never_panics() {
        for s in [
            "\u{0}", "{", "}", "{\"t\":", "{\"t\":\"cmd\",\"id\":\"a\",\"cmd\":\"break\",\"arg\":9223372036854775808}",
            "{\"t\":\"cmd\",\"id\":\"a\",\"cmd\":\"break\",\"arg\":-9223372036854775808}",
            "{\"t\":\"cmd\",\"id\":\"a\",\"cmd\":\"breakAdjust\",\"arg\":9e99}", "\u{1F600}",
        ] {
            let _ = parse(s);
        }
    }

    #[test]
    fn resolve_commands() {
        let off = Desk::default();
        let on = Desk { auto: true, ..Desk::default() };
        assert_eq!(DeckCmd::Scene(Scene::Break).resolve(&off), Some(Command::PickScene(Scene::Break)));
        assert_eq!(DeckCmd::Auto(AutoArg::On).resolve(&on), Some(Command::SetAuto(true)));
        assert_eq!(DeckCmd::Auto(AutoArg::Off).resolve(&off), Some(Command::SetAuto(false)));
        assert_eq!(DeckCmd::Auto(AutoArg::Toggle).resolve(&off), Some(Command::SetAuto(true)));
        assert_eq!(DeckCmd::Auto(AutoArg::Toggle).resolve(&on), Some(Command::SetAuto(false)));
        assert_eq!(DeckCmd::Replay.resolve(&off), Some(Command::Replay));
        assert_eq!(DeckCmd::ToggleGraphics.resolve(&off), Some(Command::ToggleGraphics));
        assert_eq!(DeckCmd::StartBreak(10).resolve(&off), Some(Command::StartBreak { minutes: 10 }));
        assert_eq!(DeckCmd::StartBreak(0).resolve(&off), Some(Command::StartBreak { minutes: 0 }));
        assert_eq!(DeckCmd::AdjustTimer(-2).resolve(&off), Some(Command::AdjustTimer { minutes: -2 }));
        assert_eq!(DeckCmd::EndBreak.resolve(&off), Some(Command::EndBreak));
        assert_eq!(DeckCmd::SetTimer(10).resolve(&off), Some(Command::SetTimer { seconds: 600 }));
        assert_eq!(DeckCmd::ClearTimer.resolve(&off), Some(Command::ClearTimer));
        assert_eq!(DeckCmd::Panic.resolve(&off), None);
    }

    #[test]
    fn acks() {
        let v: Value = serde_json::from_str(&ack_json("c1", true, None)).unwrap();
        assert_eq!(v, json!({"t":"ack","id":"c1","ok":true}));
        let v: Value = serde_json::from_str(&ack_json("c1", false, Some("bad \"x\""))).unwrap();
        assert_eq!(v, json!({"t":"ack","id":"c1","ok":false,"err":"bad \"x\""}));
        let v: Value = serde_json::from_str(&ack_json("c1", false, None)).unwrap();
        assert_eq!(v, json!({"t":"ack","id":"c1","ok":false}));
    }

    #[test]
    fn panic_arm_then_fire() {
        let mut a = PanicArm::default();
        assert_eq!(a.remaining(0), None);
        assert_eq!(a.press(1000), Press::Armed);
        assert_eq!(a.remaining(1000), Some(3000));
        assert_eq!(a.remaining(2000), Some(2000));
        assert_eq!(a.press(2000), Press::Fire);
        assert_eq!(a.remaining(2000), None);
        // Fire disarmed it: the next press arms again.
        assert_eq!(a.press(2100), Press::Armed);
    }

    #[test]
    fn panic_window_boundaries() {
        let mut a = PanicArm::default();
        a.press(0);
        assert_eq!(a.remaining(2999), Some(1));
        assert_eq!(a.remaining(3000), None);
        assert_eq!(a.press(2999), Press::Fire);

        let mut a = PanicArm::default();
        a.press(0);
        assert_eq!(a.press(3000), Press::Armed); // expired: re-arms from 3000
        assert_eq!(a.remaining(3000), Some(3000));
        assert_eq!(a.press(5999), Press::Fire);

        let mut a = PanicArm::default();
        a.press(10);
        assert_eq!(a.press(100_000), Press::Armed);
        assert_eq!(a.press(100_001), Press::Fire);
    }

    #[test]
    fn panic_clear_and_clock_going_backwards() {
        let mut a = PanicArm::default();
        a.press(500);
        a.clear();
        assert_eq!(a.remaining(600), None);
        assert_eq!(a.press(600), Press::Armed);
        // A clock that moved backwards never fires or panics.
        let mut a = PanicArm::default();
        a.press(5000);
        assert_eq!(a.remaining(1000), None);
        assert_eq!(a.press(1000), Press::Armed);
    }
}
