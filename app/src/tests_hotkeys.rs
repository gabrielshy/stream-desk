//! Hotkeys (`hotkeys.rs`, `keys.rs`) and the Hotkeys tab (`ui/hotkeys.rs`): real key events and
//! real presses on a `Runtime`, time on Rune's virtual clock. The settings tests use a temp
//! file and `MemorySecrets`, with the work run inline.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use rune::{Key, Runtime};
use sd_model::{Command, Panic, Scene};
use sd_settings::{MemorySecrets, SettingsFile};

use crate::hotkeys::{Action, Bindings, Hk, Note};
use crate::persist::{self, Connector, Persist, Runner, SAVE_GAP_S};
use crate::state::{App, LogClock, Tab};
use crate::tests::{key, on_tab, press, type_text, with};

/// `tests::runtime` in a window tall enough to show every row of the Hotkeys tab.
fn runtime(app: App) -> Runtime<App> {
    let mut rt = Runtime::new(app, crate::ui::view, (1440.0, 1700.0), rune::Env { system_dark: true, scale: 1.0 });
    rt.on_key = Some(crate::keys::on_key);
    rt.poll = Some(crate::dispatch::poll);
    rt.frame(0.0);
    rt
}

/// The sample meet, Auto on, no simulator.
fn desk() -> Runtime<App> {
    runtime(App::fixture())
}

fn text(c: &str) -> Key {
    Key::Text(c.into())
}

/// How many elements show exactly `s` (keycaps are their own text elements).
fn shown(rt: &Runtime<App>, s: &str) -> usize {
    // The Now dock's flight list numbers its lifters; those are not hotkeys.
    let numbered = |k: Option<&str>| k.is_some_and(|k| k.starts_with("flight-num-"));
    rt.elements().into_iter().filter(|e| !e.exiting && e.text.as_deref() == Some(s) && !numbered(e.key.as_deref())).count()
}

/// The waiting row's message.
fn message(rt: &Runtime<App>) -> Option<String> {
    rt.elements().into_iter().find(|e| e.key.as_deref() == Some("hotkey-message")).and_then(|e| e.text)
}

fn run(rt: &mut Runtime<App>, secs: f64) {
    let mut t = 0.0;
    while t < secs {
        rt.frame(0.05);
        t += 0.05;
    }
}

fn cmd(rt: &mut Runtime<App>, c: Command) {
    with(rt, |a| crate::dispatch::dispatch(a, sd_core::Event::Command(c), 0.0));
}

/// Presses Change on `action`'s row of the Hotkeys tab.
fn change(rt: &mut Runtime<App>, action: Action) {
    press(rt, &format!("hotkey-change-{}", action.id()));
    assert_eq!(rt.state.hotkeys.capture.map(|c| c.action), Some(action), "the row waits for a key");
}

#[test]
fn every_default_hotkey_triggers_its_action() {
    let scenes = [("1", Scene::Live), ("2", Scene::LiveBoard), ("3", Scene::ComingUp), ("4", Scene::Flight), ("5", Scene::Starting), ("6", Scene::Results), ("7", Scene::Thanks)];
    let mut rt = desk();
    for (k, scene) in scenes.into_iter().rev() {
        key(&mut rt, text(k));
        assert_eq!(rt.state.engine.desk.scene, scene, "{k}");
    }
    key(&mut rt, text("a"));
    assert!(!rt.state.engine.desk.auto, "A turns Auto off");
    key(&mut rt, text("a"));
    assert!(rt.state.engine.desk.auto, "and on again");
    key(&mut rt, text("h"));
    assert!(!rt.state.engine.desk.graphics);
    key(&mut rt, text("h"));
    assert!(rt.state.engine.desk.graphics);
    key(&mut rt, text("b"));
    assert!(rt.state.engine.on_break(), "B starts a break");
    key(&mut rt, text("t"));
    assert_eq!(rt.state.engine.desk.timer_left, Some(300), "T adds 5 minutes on Break");
    key(&mut rt, text("b"));
    assert!(!rt.state.engine.on_break(), "B ends it");
    key(&mut rt, text("r"));
    rt.frame(1.0 / 60.0);
    assert!(rt.state.engine.desk.replay, "R plays a replay");
    key(&mut rt, Key::Escape);
    key(&mut rt, Key::Escape);
    assert_eq!(rt.state.engine.desk.panic, Panic::On, "Esc twice");
}

#[test]
fn unassigned_timer_actions_work_once_given_a_key() {
    let mut rt = on_tab(desk(), Tab::Hotkeys);
    change(&mut rt, Action::Timer10);
    key(&mut rt, Key::Function(2));
    change(&mut rt, Action::TimerRemove);
    key(&mut rt, Key::Function(3));
    cmd(&mut rt, Command::PickScene(Scene::Starting));
    key(&mut rt, Key::Function(2));
    assert_eq!(rt.state.engine.desk.timer_left, Some(600));
    key(&mut rt, Key::Function(3));
    assert_eq!(rt.state.engine.desk.timer_left, None, "Remove timer");
}

#[test]
fn changing_live_to_f1_makes_f1_work_and_1_stop() {
    let mut rt = on_tab(desk(), Tab::Hotkeys);
    change(&mut rt, Action::Live);
    key(&mut rt, Key::Function(1));
    assert!(rt.state.hotkeys.capture.is_none());
    assert_eq!(rt.state.hotkeys.bindings.get(Action::Live), Some(Hk::F(1)));
    cmd(&mut rt, Command::PickScene(Scene::Thanks));
    key(&mut rt, text("1"));
    assert_eq!(rt.state.engine.desk.scene, Scene::Thanks, "1 no longer does anything");
    key(&mut rt, Key::Function(1));
    assert_eq!(rt.state.engine.desk.scene, Scene::Live);
    with(&mut rt, |a| a.tab = Tab::Live);
    assert_eq!(shown(&rt, "F1"), 1, "the Live scene button shows F1");
    assert_eq!(shown(&rt, "1"), 0);
}

#[test]
fn esc_cancels_a_capture_and_keys_do_nothing_while_capturing() {
    let mut rt = on_tab(desk(), Tab::Hotkeys);
    change(&mut rt, Action::Replay);
    assert!(rt.find("hotkey-cancel").is_some());
    key(&mut rt, Key::Escape);
    assert!(rt.state.hotkeys.capture.is_none());
    assert_eq!(rt.state.hotkeys.bindings, Bindings::defaults(), "nothing changed");
    assert!(rt.state.last_escape.is_none(), "the cancelling Esc is not half a Panic");

    // While a row waits, the keys of other actions do nothing.
    change(&mut rt, Action::Timer10);
    key(&mut rt, text("2"));
    assert_eq!(rt.state.engine.desk.scene, Scene::Live, "2 did not put Leaderboard on");
    assert!(matches!(rt.state.hotkeys.capture.map(|c| c.note), Some(Note::Conflict { other: Action::Leaderboard, .. })));
    key(&mut rt, Key::Escape);
    key(&mut rt, text("h"));
    assert!(!rt.state.engine.desk.graphics, "after the capture H works again");
}

#[test]
fn a_disallowed_key_is_refused_on_the_row() {
    let mut rt = on_tab(desk(), Tab::Hotkeys);
    change(&mut rt, Action::Live);
    for k in [text("/"), Key::Function(13), Key::Left, Key::Enter] {
        key(&mut rt, k);
        assert_eq!(rt.state.hotkeys.capture.map(|c| c.note), Some(Note::Refused));
    }
    // With a modifier, a letter is refused too.
    rt.key(rune::KeyEvent { key: Key::Command('r'), mods: rune::Mods { cmd: true, ctrl: true, ..Default::default() } });
    rt.frame(1.0 / 60.0);
    assert_eq!(rt.state.hotkeys.capture.map(|c| c.note), Some(Note::Refused));
    assert_eq!(message(&rt).as_deref(), Some("That key can't be used."));
    assert_eq!(rt.state.hotkeys.bindings, Bindings::defaults());
    // The row still waits: an allowed key is taken.
    key(&mut rt, text(" "));
    assert_eq!(rt.state.hotkeys.bindings.get(Action::Live), Some(Hk::Space));
}

#[test]
fn a_conflict_offers_swap_and_swap_exchanges_both() {
    let mut rt = on_tab(desk(), Tab::Hotkeys);
    change(&mut rt, Action::Live);
    key(&mut rt, text("r"));
    assert_eq!(message(&rt).as_deref(), Some("Already used by Replay. Swap?"));
    assert_eq!(rt.state.hotkeys.bindings.get(Action::Live), Some(Hk::Digit(1)), "nothing changes before Swap");
    press(&mut rt, "hotkey-swap");
    let b = rt.state.hotkeys.bindings;
    assert_eq!(b.get(Action::Live), Some(Hk::Letter(b'R')));
    assert_eq!(b.get(Action::Replay), Some(Hk::Digit(1)));
    assert!(rt.state.hotkeys.capture.is_none());

    // Cancel leaves both alone.
    change(&mut rt, Action::Graphics);
    key(&mut rt, text("a"));
    press(&mut rt, "hotkey-cancel");
    assert_eq!(rt.state.hotkeys.bindings.get(Action::Graphics), Some(Hk::Letter(b'H')));
    assert_eq!(rt.state.hotkeys.bindings.get(Action::Auto), Some(Hk::Letter(b'A')));
}

#[test]
fn clear_removes_a_binding_and_its_badge() {
    let mut rt = desk();
    assert_eq!(shown(&rt, "R"), 2, "the Replay key and the Replay scene button");
    with(&mut rt, |a| a.tab = Tab::Hotkeys);
    press(&mut rt, "hotkey-clear-replay");
    assert_eq!(rt.state.hotkeys.bindings.get(Action::Replay), None);
    assert!(rt.find("hotkey-clear-replay").is_none(), "nothing left to clear");
    with(&mut rt, |a| a.tab = Tab::Live);
    assert_eq!(shown(&rt, "R"), 0, "no badge");
    key(&mut rt, text("r"));
    rt.frame(1.0 / 60.0);
    assert!(!rt.state.engine.desk.replay, "R does nothing");
}

#[test]
fn panic_cannot_be_cleared_and_needs_two_presses_on_a_rebound_key() {
    let mut rt = on_tab(desk(), Tab::Hotkeys);
    assert!(rt.find("hotkey-clear-panic").is_none(), "no Clear for Panic");
    crate::hotkeys::clear(&mut rt.state, Action::Panic);
    assert_eq!(rt.state.hotkeys.bindings.get(Action::Panic), Some(Hk::Esc));
    change(&mut rt, Action::Panic);
    key(&mut rt, Key::Function(12));
    assert_eq!(rt.state.hotkeys.bindings.get(Action::Panic), Some(Hk::F(12)));
    with(&mut rt, |a| a.tab = Tab::Live);
    assert_eq!(shown(&rt, "F12 F12"), 1, "the Panic key shows its key twice");
    key(&mut rt, Key::Escape);
    key(&mut rt, Key::Escape);
    assert_eq!(rt.state.engine.desk.panic, Panic::Off, "Esc is no longer Panic");
    key(&mut rt, Key::Function(12));
    assert_eq!(rt.state.engine.desk.panic, Panic::Off, "one press is not Panic");
    run(&mut rt, 1.0);
    key(&mut rt, Key::Function(12));
    assert_eq!(rt.state.engine.desk.panic, Panic::Off, "two presses a second apart are not Panic");
    key(&mut rt, Key::Function(12));
    assert_eq!(rt.state.engine.desk.panic, Panic::On);

    // On Panic's row Esc is a key, not a cancel.
    let mut rt = on_tab(desk(), Tab::Hotkeys);
    change(&mut rt, Action::Panic);
    key(&mut rt, Key::Function(12));
    change(&mut rt, Action::Panic);
    key(&mut rt, Key::Escape);
    assert_eq!(rt.state.hotkeys.bindings.get(Action::Panic), Some(Hk::Esc));
    // Another action can never take Panic's key away without giving one back.
    change(&mut rt, Action::Timer10);
    with(&mut rt, |a| crate::hotkeys::take(a, Some(Hk::Esc), true));
    assert!(rt.state.hotkeys.capture.is_none(), "Esc cancels on other rows");
    let mut rt = on_tab(desk(), Tab::Hotkeys);
    change(&mut rt, Action::Panic);
    key(&mut rt, Key::Function(9));
    change(&mut rt, Action::Timer10);
    key(&mut rt, Key::Function(9));
    assert!(rt.find("hotkey-swap").is_none(), "no Swap: Panic would be left without a key");
    press(&mut rt, "hotkey-cancel");
    assert_eq!(rt.state.hotkeys.bindings.get(Action::Panic), Some(Hk::F(9)));
}

#[test]
fn timer_hotkeys_do_nothing_on_live() {
    let mut rt = on_tab(desk(), Tab::Hotkeys);
    change(&mut rt, Action::TimerRemove);
    key(&mut rt, Key::Function(4));
    with(&mut rt, |a| a.tab = Tab::Live);
    let log = rt.state.engine.desk.log.len();
    key(&mut rt, text("t"));
    key(&mut rt, Key::Function(4));
    assert_eq!(rt.state.engine.desk.scene, Scene::Live);
    assert_eq!(rt.state.engine.desk.timer_left, None);
    assert_eq!(rt.state.engine.desk.log.len(), log, "nothing happened");
}

#[test]
fn hotkeys_do_nothing_while_typing_in_a_text_field() {
    let mut rt = on_tab(desk(), Tab::Setup);
    press(&mut rt, "meet-id");
    assert!(rt.state.lc.meet_id.focused);
    type_text(&mut rt, "r1hab");
    key(&mut rt, Key::Function(1));
    key(&mut rt, Key::Escape);
    key(&mut rt, Key::Escape);
    let d = &rt.state.engine.desk;
    assert_eq!(rt.state.lc.meet_id.text, "r1hab");
    assert!(!d.replay && d.graphics && d.auto && d.scene == Scene::Live && d.panic == Panic::Off, "no hotkey fired");

    // With F1 bound, the field still passes it on to nothing.
    let mut rt = on_tab(desk(), Tab::Hotkeys);
    change(&mut rt, Action::Thanks);
    key(&mut rt, Key::Function(1));
    with(&mut rt, |a| a.tab = Tab::Obs);
    press(&mut rt, "obs-address");
    key(&mut rt, Key::Function(1));
    assert_eq!(rt.state.engine.desk.scene, Scene::Live, "F1 in a field is not Thanks");
}

#[test]
fn reset_restores_defaults_after_its_second_press() {
    let mut rt = on_tab(desk(), Tab::Hotkeys);
    change(&mut rt, Action::Live);
    key(&mut rt, Key::Function(1));
    press(&mut rt, "hotkey-clear-replay");
    press(&mut rt, "hotkeys-reset");
    assert!(rt.state.hotkeys.reset_armed);
    assert_eq!(crate::tests::element_label(&rt, "hotkeys-reset").as_deref(), Some("Confirm reset"));
    assert_ne!(rt.state.hotkeys.bindings, Bindings::defaults(), "one press changes nothing");
    press(&mut rt, "hotkeys-reset-cancel");
    assert!(!rt.state.hotkeys.reset_armed);
    press(&mut rt, "hotkeys-reset");
    press(&mut rt, "hotkeys-reset");
    assert_eq!(rt.state.hotkeys.bindings, Bindings::defaults());
    assert_eq!(crate::tests::element_label(&rt, "hotkeys-reset").as_deref(), Some("Reset all to defaults"));
}

// ---------------------------------------------------------------- the settings file

fn temp() -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = dir.path().join("Stream Desk").join("settings.json");
    (dir, path)
}

fn open(path: &Path) -> Runtime<App> {
    let mut app = App::start();
    app.log_clock = LogClock::Fixed("12:43");
    app.persist = Persist::new(Some(SettingsFile::at(path)), Arc::new(MemorySecrets::new()), Runner::Inline);
    app.persist.connector = Connector::Record { lc: 0, obs: 0 };
    persist::start(&mut app);
    let mut rt = runtime(app);
    rt.frame(1.0 / 60.0);
    rt
}

#[test]
fn bindings_survive_a_restart_through_the_settings_file() {
    let (_dir, path) = temp();
    let mut rt = on_tab(open(&path), Tab::Hotkeys);
    change(&mut rt, Action::Live);
    key(&mut rt, Key::Function(1));
    press(&mut rt, "hotkey-clear-timer-5");
    change(&mut rt, Action::Panic);
    key(&mut rt, text("p"));
    run(&mut rt, SAVE_GAP_S + 0.2);
    let disk = SettingsFile::at(&path).load().settings;
    assert_eq!(disk.hotkeys.get("live").map(String::as_str), Some("F1"));
    assert_eq!(disk.hotkeys.get("timer-5").map(String::as_str), Some(""));
    assert_eq!(disk.hotkeys.get("panic").map(String::as_str), Some("P"));
    let bindings = rt.state.hotkeys.bindings;
    drop(rt);

    let mut rt = open(&path);
    assert_eq!(rt.state.hotkeys.bindings, bindings);
    assert_eq!(rt.state.persist.saves, 0, "loading does not write the file");
    key(&mut rt, text("p"));
    key(&mut rt, text("p"));
    assert_eq!(rt.state.engine.desk.panic, Panic::On, "P twice is Panic after the restart");

    // Reset writes the empty map: every key its default.
    let mut rt = on_tab(open(&path), Tab::Hotkeys);
    press(&mut rt, "hotkeys-reset");
    press(&mut rt, "hotkeys-reset");
    run(&mut rt, SAVE_GAP_S + 0.2);
    assert!(SettingsFile::at(&path).load().settings.hotkeys.is_empty());
}

#[test]
fn unknown_ids_and_key_names_in_the_file_are_ignored() {
    let (_dir, path) = temp();
    let mut s = sd_settings::Settings::default();
    for (id, k) in [("nonsense", "Q"), ("live", "F2"), ("replay", "Ctrl+R"), ("hide-graphics", "Esc"), ("panic", ""), ("results", "f11"), ("thanks", "F2")] {
        s.hotkeys.insert(id.into(), k.into());
    }
    SettingsFile::at(&path).save(&s).expect("save");
    let rt = open(&path);
    let b = rt.state.hotkeys.bindings;
    assert_eq!(b.get(Action::Live), Some(Hk::F(2)), "the first action the file names keeps a shared key");
    assert_eq!(b.get(Action::Thanks), None);
    assert_eq!(b.get(Action::Replay), Some(Hk::Letter(b'R')), "an unknown key name keeps the default");
    assert_eq!(b.get(Action::Graphics), Some(Hk::Letter(b'H')), "Esc is Panic's only");
    assert_eq!(b.get(Action::Panic), Some(Hk::Esc), "Panic is never left without a key");
    assert_eq!(b.get(Action::Results), Some(Hk::F(11)));
    assert_eq!(b.action_for(Hk::Letter(b'Q')), None, "the unknown id is ignored");
}
