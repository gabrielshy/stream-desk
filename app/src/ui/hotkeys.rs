//! The Hotkeys tab: every action's key in a table grouped as the Live desk is (Scenes,
//! Controls, Timer, Safety), in the Automation tab's visual language. "Change" makes a row wait
//! for a key (`hotkeys::take`, from `keys.rs`), "Clear" leaves the action without one (never
//! Panic), and "Reset all to defaults" takes two presses, as Stop stream does. Changes apply
//! at once and are saved in the settings file (`persist.rs`).

use rune::{El, ScrollSpec, Tx, col, row};

use crate::hotkeys::{self, Action, Capture, Group, Note};
use crate::state::App;
use crate::theme::{self, DIM, PANEL, RED_TEXT, RULE, TEXT, WELL};
use crate::ui::widgets::{FORM_PAD, form_button_by, kbd, label, section_strip};

/// The four columns, 24px apart: the action, its key (or the row's question), what it does,
/// and the row's buttons.
fn columns(cells: [El; 4], py: f32) -> El {
    let [name, key, does, buttons] = cells;
    row()
        .w_full()
        .px(FORM_PAD)
        .py(py)
        .gap(24.0)
        .center_y()
        .child(name.w(0.0).min_w(160.0).grow(1.0))
        .child(key.w(0.0).min_w(260.0).grow(1.4))
        .child(does.w(0.0).min_w(240.0).grow(2.0))
        .child(buttons.w(200.0))
}

/// The key cell of a row that is not waiting: the keycap, or "No key".
fn key_cell(app: &App, a: Action) -> El {
    let cell = row().key(format!("hotkey-key-{}", a.id())).gap(8.0).center_y();
    match app.hotkeys.bindings.get(a) {
        Some(k) => {
            let name = k.name();
            let spoken = if a == Action::Panic { format!("{name}, pressed twice") } else { name.clone() };
            let cell = cell.label(spoken).child(kbd(&name, TEXT));
            if a == Action::Panic { cell.child(label("pressed twice", theme::sans(14.0, 400.0), DIM).a11y_hidden()) } else { cell }
        }
        None => cell.child(label("No key", theme::sans(14.0, 400.0), DIM)),
    }
}

/// What a waiting row says in its key cell.
fn question(app: &App, cap: Capture) -> El {
    let ask = if cap.action == Action::Panic { "Press a key. Panic is that key pressed twice." } else { "Press a key. Esc cancels." };
    let line = |s: String, color| label(s, theme::sans(14.0, 600.0), color).key("hotkey-message").role("status").wrap();
    match cap.note {
        Note::Waiting => line(ask.to_string(), TEXT),
        Note::Refused => col().gap(2.0).child(line("That key can't be used.".to_string(), RED_TEXT)).child(label(ask, theme::sans(13.0, 400.0), DIM).wrap()),
        Note::Conflict { other, .. } => {
            let text = if !hotkeys::can_swap(app, cap) {
                format!("Already used by {}, which always needs a key.", other.name())
            } else if app.hotkeys.bindings.get(cap.action) == Some(hotkeys::Hk::Esc) {
                // Esc is Panic's alone, so the other action is left without a key.
                format!("Already used by {}. Swap? {} is left without a key.", other.name(), other.name())
            } else {
                format!("Already used by {}. Swap?", other.name())
            };
            line(text, TEXT)
        }
    }
}

fn hotkey_row(app: &App, a: Action) -> El {
    let id = a.id();
    let waiting = app.hotkeys.capture.filter(|c| c.action == a);
    let mut buttons = row().w_full().gap(8.0).center_y().justify_end();
    let key = match waiting {
        Some(cap) => {
            if matches!(cap.note, Note::Conflict { .. }) && hotkeys::can_swap(app, cap) {
                buttons = buttons.child(form_button_by("hotkey-swap", "Swap", false, |a: &mut App, _: &mut Tx| hotkeys::swap(a)));
            }
            buttons = buttons.child(form_button_by("hotkey-cancel", "Cancel", false, |a: &mut App, _: &mut Tx| hotkeys::cancel_capture(a)));
            question(app, cap)
        }
        None => {
            // Focus leaves the button, so the next key (Space too) reaches the row.
            buttons = buttons.child(form_button_by(&format!("hotkey-change-{id}"), "Change", false, move |s: &mut App, tx: &mut Tx| {
                hotkeys::start_capture(s, a);
                tx.blur();
            }));
            if a != Action::Panic && app.hotkeys.bindings.get(a).is_some() {
                buttons = buttons.child(form_button_by(&format!("hotkey-clear-{id}"), "Clear", false, move |s: &mut App, _: &mut Tx| hotkeys::clear(s, a)));
            }
            key_cell(app, a)
        }
    };
    let r = columns([label(a.name(), theme::sans(14.0, 600.0), TEXT).wrap(), key, label(a.note(), theme::sans(14.0, 400.0), DIM).wrap(), buttons], 8.0)
        .key(format!("hotkey-row-{id}"))
        .label(a.name());
    if waiting.is_some() { r.fill(WELL) } else { r }
}

fn header(app: &App) -> El {
    let mut reset = row().key("hotkeys-reset-cell").gap(8.0).center_y();
    if app.hotkeys.reset_armed {
        reset = reset
            .child(form_button_by("hotkeys-reset", "Confirm reset", true, |a: &mut App, _: &mut Tx| hotkeys::reset_pressed(a)))
            .child(form_button_by("hotkeys-reset-cancel", "Cancel", false, |a: &mut App, _: &mut Tx| hotkeys::cancel_reset(a)));
    } else {
        reset = reset.child(form_button_by("hotkeys-reset", "Reset all to defaults", false, |a: &mut App, _: &mut Tx| hotkeys::reset_pressed(a)));
    }
    row()
        .key("hotkeys-header")
        .w_full()
        .px(FORM_PAD)
        .py(10.0)
        .gap(24.0)
        .center_y()
        .justify_between()
        .flex_wrap()
        .fill(PANEL)
        .child(label("Hotkeys work while Stream Desk is the active window.", theme::sans(14.0, 400.0), DIM).key("hotkeys-limit").wrap().shrink())
        .child(reset)
}

pub fn hotkeys_tab(app: &App) -> El {
    let head = |s: &str| label(s, theme::sans(12.0, 400.0), DIM);
    let mut table = col()
        .key("hotkeys-table")
        .role("table")
        .label("Hotkeys")
        .w_full()
        .child(columns([head("Action"), head("Key"), head("What it does"), head("")], 10.0).border_sides([0.0, 0.0, 1.0, 0.0], RULE));
    for g in Group::ALL {
        table = table.child(section_strip(&format!("hotkeys-group-{}", g.title().to_lowercase()), g.title()));
        for a in Action::ALL.into_iter().filter(|a| a.group() == g) {
            table = table.child(hotkey_row(app, a));
        }
    }
    col()
        .key("hotkeys")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .gap(1.0)
        .child(header(app))
        .child(col().key("hotkeys-scroll").w_full().grow(1.0).min_h(0.0).fill(PANEL).scroll(ScrollSpec { stick_bottom: false }).child(table))
}
