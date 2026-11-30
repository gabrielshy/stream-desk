//! Hotkeys (`hotkeys.rs`): one key per action, R = Replay, H = Hide graphics and Esc twice =
//! Panic by default. Each dispatches a `Command`, as the buttons do. While a row of the Hotkeys
//! tab waits for a key, keys go to it instead.

use rune::{Key, KeyEvent, Tx};
use sd_core::Event;
use sd_model::Command;

use crate::dispatch::dispatch;
use crate::hotkeys::{self, Action, Hk};
use crate::state::App;

/// Two presses of Panic's key this close together (seconds) are Panic.
pub const ESC_TWICE_S: f64 = 0.6;

/// A text field has the keys: nothing typed there is a hotkey (nor are the keys it passes on,
/// such as F1 or Esc).
fn typing(app: &App, tx: &Tx) -> bool {
    tx.focused() == Some(crate::ui::controls::TIMER_FIELD)
        || [&app.timer_minutes, &app.lc.meet_id, &app.lc.password, &app.lc.meets.filter, &app.obs_form.address, &app.obs_form.password, &app.lifters.meet_state].iter().any(|e| e.focused)
}

/// `AppSpec::on_key`: keys nothing focused took. True consumes the key.
pub fn on_key(app: &mut App, ev: &KeyEvent, tx: &mut Tx) -> bool {
    if typing(app, tx) {
        return false;
    }
    let m = ev.mods;
    let plain = !(m.cmd || m.ctrl || m.alt || m.logo || m.shift);
    if app.hotkeys.capture.is_some() {
        // Tab still moves focus (to the row's Cancel, say).
        if matches!(ev.key, Key::Tab | Key::Modifier { .. }) {
            return false;
        }
        if !tx.key_repeat() {
            let key = if plain { Hk::from_key(&ev.key) } else { None };
            hotkeys::take(app, key, ev.key == Key::Escape);
        }
        return true;
    }
    if !plain {
        return false;
    }
    // The Lifters tab: Up and Down move through the list.
    if app.tab == crate::state::Tab::Lifters && matches!(ev.key, Key::Up | Key::Down) {
        crate::ui::lifters::step(app, if ev.key == Key::Up { -1 } else { 1 });
        return true;
    }
    let Some(action) = Hk::from_key(&ev.key).and_then(|k| app.hotkeys.bindings.action_for(k)) else { return false };
    // A held key fires once: its repeats are taken and do nothing.
    if tx.key_repeat() {
        return true;
    }
    if action == Action::Panic {
        let now = tx.clock();
        match app.last_escape {
            Some(t) if now - t <= ESC_TWICE_S => {
                app.last_escape = None;
                // The Panic key is only there while OBS is reachable and Panic is off; the
                // hotkey follows the key. With an OBS session it always dispatches: the
                // client remembers a Panic and puts SD Safe on air when OBS answers.
                if (app.obs_up() || app.out.real.is_some()) && !app.engine.desk.panic.is_on() {
                    dispatch(app, Event::Command(Command::Panic), now);
                }
            }
            _ => app.last_escape = Some(now),
        }
        return true;
    }
    hotkeys::fire(app, action, tx.clock());
    true
}
