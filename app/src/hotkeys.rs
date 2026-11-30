//! Hotkeys: one key per [`Action`], changed on the Hotkeys tab (`ui/hotkeys.rs`) and kept in
//! the settings file (`Settings::hotkeys`, through `persist.rs`). `keys.rs` turns a key into
//! its action and [`fire`] runs it through `dispatch`, as the action's button does.
//!
//! A hotkey is one key with no modifiers: A to Z, 0 to 9 (the top row and the number pad type
//! the same digit), F1 to F12 or Space. Esc is Panic's alone, and Panic is always its key
//! pressed twice (`keys::PANIC_TWICE_S`). Two actions never share a key, and Panic always has
//! one.

use std::collections::BTreeMap;

use rune::Key;
use sd_core::Event;
use sd_model::{Command, Scene};

use crate::dispatch::dispatch;
use crate::state::App;

/// How many actions take a hotkey.
pub const COUNT: usize = 16;

/// Everything a hotkey can do. Return to live and Confirm deliberately have none.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Live,
    Leaderboard,
    ComingUp,
    Flight,
    Starting,
    Results,
    Thanks,
    /// The Replay key, and the Replay scene button (the engine treats them alike).
    Replay,
    Graphics,
    Auto,
    /// Break or End break, as the Break key; also the Break scene button.
    Break,
    Timer5,
    Timer10,
    TimerRemove,
    /// Mute stream On or Off (the Controls dock's Audio section).
    MuteStream,
    Panic,
}

/// The Hotkeys tab's groups.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Group {
    Scenes,
    Controls,
    Timer,
    Safety,
}

impl Group {
    pub const ALL: [Group; 4] = [Group::Scenes, Group::Controls, Group::Timer, Group::Safety];

    pub fn title(self) -> &'static str {
        match self {
            Group::Scenes => "Scenes",
            Group::Controls => "Controls",
            Group::Timer => "Timer",
            Group::Safety => "Safety",
        }
    }
}

impl Action {
    pub const ALL: [Action; COUNT] = [
        Action::Live,
        Action::Leaderboard,
        Action::ComingUp,
        Action::Flight,
        Action::Starting,
        Action::Results,
        Action::Thanks,
        Action::Replay,
        Action::Graphics,
        Action::Auto,
        Action::Break,
        Action::Timer5,
        Action::Timer10,
        Action::TimerRemove,
        Action::MuteStream,
        Action::Panic,
    ];

    fn index(self) -> usize {
        self as usize
    }

    /// The id in the settings file and the Hotkeys tab's element keys.
    pub fn id(self) -> &'static str {
        match self {
            Action::Live => "live",
            Action::Leaderboard => "leaderboard",
            Action::ComingUp => "coming-up",
            Action::Flight => "flight-intro",
            Action::Starting => "starting-soon",
            Action::Results => "results",
            Action::Thanks => "thanks",
            Action::Replay => "replay",
            Action::Graphics => "hide-graphics",
            Action::Auto => "auto",
            Action::Break => "break",
            Action::Timer5 => "timer-5",
            Action::Timer10 => "timer-10",
            Action::TimerRemove => "timer-remove",
            Action::MuteStream => "mute-stream",
            Action::Panic => "panic",
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Action::Live => "Live",
            Action::Leaderboard => "Leaderboard",
            Action::ComingUp => "Coming up",
            Action::Flight => "Flight intro",
            Action::Starting => "Starting soon",
            Action::Results => "Results",
            Action::Thanks => "Thanks",
            Action::Replay => "Replay",
            Action::Graphics => "Hide graphics",
            Action::Auto => "Auto on/off",
            Action::Break => "Break",
            Action::Timer5 => "Add 5 min timer",
            Action::Timer10 => "Add 10 min timer",
            Action::TimerRemove => "Remove timer",
            Action::MuteStream => "Mute stream (toggle)",
            Action::Panic => "Panic",
        }
    }

    /// What the Hotkeys tab says beside the name.
    pub fn note(self) -> &'static str {
        match self {
            Action::Replay => "Plays the last lift again, or cancels the replay. Also the Replay scene.",
            Action::Graphics => "Hides or shows the graphics.",
            Action::Auto => "Turns Auto on or off.",
            Action::Break => "Starts or ends a break. Also the Break scene.",
            Action::Timer5 | Action::Timer10 | Action::TimerRemove => "Only while Break, Starting soon or Coming up is on air.",
            Action::MuteStream => "Mutes or unmutes every audio input in OBS. Needs OBS.",
            Action::Panic => "Press it twice, quickly. Panic always has a key.",
            _ => "Puts the scene on air.",
        }
    }

    pub fn group(self) -> Group {
        match self {
            Action::Replay | Action::Graphics | Action::Auto | Action::Break | Action::MuteStream => Group::Controls,
            Action::Timer5 | Action::Timer10 | Action::TimerRemove => Group::Timer,
            Action::Panic => Group::Safety,
            _ => Group::Scenes,
        }
    }

    fn default_key(self) -> Option<Hk> {
        Some(match self {
            Action::Live => Hk::Digit(1),
            Action::Leaderboard => Hk::Digit(2),
            Action::ComingUp => Hk::Digit(3),
            Action::Flight => Hk::Digit(4),
            Action::Starting => Hk::Digit(5),
            Action::Results => Hk::Digit(6),
            Action::Thanks => Hk::Digit(7),
            Action::Replay => Hk::Letter(b'R'),
            Action::Graphics => Hk::Letter(b'H'),
            Action::Auto => Hk::Letter(b'A'),
            Action::Break => Hk::Letter(b'B'),
            Action::Timer5 => Hk::Letter(b'T'),
            Action::Timer10 | Action::TimerRemove | Action::MuteStream => return None,
            Action::Panic => Hk::Esc,
        })
    }

    /// The action behind a scene button.
    pub fn for_scene(scene: Scene) -> Action {
        match scene {
            Scene::Live => Action::Live,
            Scene::LiveBoard => Action::Leaderboard,
            Scene::Replay => Action::Replay,
            Scene::ComingUp => Action::ComingUp,
            Scene::Flight => Action::Flight,
            Scene::Starting => Action::Starting,
            Scene::Break => Action::Break,
            Scene::Results => Action::Results,
            Scene::Thanks => Action::Thanks,
        }
    }
}

/// A key a hotkey can be.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hk {
    /// `b'A'` to `b'Z'`.
    Letter(u8),
    Digit(u8),
    /// F1 to F12.
    F(u8),
    Space,
    /// Panic's only.
    Esc,
}

impl Hk {
    /// The key a plain key event names, if it is one a hotkey can be (Esc included). Letters
    /// match either case (Caps Lock); a number-pad digit arrives as the same `Text` as the top
    /// row's.
    pub fn from_key(key: &Key) -> Option<Hk> {
        match key {
            Key::Escape => Some(Hk::Esc),
            Key::Function(n) if (1..=12).contains(n) => Some(Hk::F(*n)),
            Key::Text(t) => {
                let mut chars = t.chars();
                let c = chars.next()?;
                if chars.next().is_some() {
                    return None;
                }
                match c {
                    ' ' => Some(Hk::Space),
                    'a'..='z' | 'A'..='Z' => Some(Hk::Letter(c.to_ascii_uppercase() as u8)),
                    '0'..='9' => Some(Hk::Digit(c as u8 - b'0')),
                    _ => None,
                }
            }
            _ => None,
        }
    }

    /// The name shown on the keycap and stored in the settings file: "R", "1", "F5", "Space",
    /// "Esc".
    pub fn name(self) -> String {
        match self {
            Hk::Letter(c) => char::from(c).to_string(),
            Hk::Digit(d) => d.to_string(),
            Hk::F(n) => format!("F{n}"),
            Hk::Space => "Space".into(),
            Hk::Esc => "Esc".into(),
        }
    }

    /// A stored name back to the key (any case); `None` for a name that is not a hotkey.
    pub fn parse(name: &str) -> Option<Hk> {
        let n = name.trim();
        if n.eq_ignore_ascii_case("space") {
            return Some(Hk::Space);
        }
        if n.eq_ignore_ascii_case("esc") {
            return Some(Hk::Esc);
        }
        if let Some(num) = n.strip_prefix(['F', 'f']).filter(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())) {
            return num.parse::<u8>().ok().filter(|v| (1..=12).contains(v)).map(Hk::F);
        }
        match n.as_bytes() {
            [c] if c.is_ascii_alphabetic() => Some(Hk::Letter(c.to_ascii_uppercase())),
            [c] if c.is_ascii_digit() => Some(Hk::Digit(c - b'0')),
            _ => None,
        }
    }
}

/// The key of every action; `None` is unassigned.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Bindings([Option<Hk>; COUNT]);

impl Bindings {
    pub fn defaults() -> Bindings {
        Bindings(Action::ALL.map(Action::default_key))
    }

    pub fn get(&self, action: Action) -> Option<Hk> {
        self.0[action.index()]
    }

    fn set(&mut self, action: Action, key: Option<Hk>) {
        self.0[action.index()] = key;
    }

    /// The action bound to `key`, if any.
    pub fn action_for(&self, key: Hk) -> Option<Action> {
        Action::ALL.into_iter().find(|a| self.get(*a) == Some(key))
    }

    /// From `Settings::hotkeys`. Empty: the defaults. An unknown id or key name is ignored (the
    /// action keeps its default), "" is unassigned (never for Panic), and Esc is Panic's only.
    /// Should the file give two actions one key, Panic keeps it first, then an action the
    /// file names over one left at its default, then the earlier action; the other is left
    /// without one.
    pub fn from_map(map: &BTreeMap<String, String>) -> Bindings {
        let mut wanted = Bindings::defaults();
        let mut named = [false; COUNT];
        for a in Action::ALL {
            let Some(v) = map.get(a.id()) else { continue };
            let key = if v.trim().is_empty() {
                if a == Action::Panic {
                    continue;
                }
                None
            } else {
                match Hk::parse(v) {
                    Some(Hk::Esc) if a != Action::Panic => continue,
                    Some(k) => Some(k),
                    None => continue,
                }
            };
            wanted.set(a, key);
            named[a.index()] = true;
        }
        let mut order: Vec<Action> = Action::ALL.to_vec();
        order.sort_by_key(|a| (*a != Action::Panic, !named[a.index()]));
        let mut out = Bindings([None; COUNT]);
        for a in order {
            if let Some(k) = wanted.get(a)
                && out.action_for(k).is_none()
            {
                out.set(a, Some(k));
            }
        }
        out
    }

    /// For `Settings::hotkeys`: empty while every key is its default, else every action ("" for
    /// unassigned).
    pub fn to_map(self) -> BTreeMap<String, String> {
        if self == Bindings::defaults() {
            return BTreeMap::new();
        }
        Action::ALL.into_iter().map(|a| (a.id().to_string(), self.get(a).map(Hk::name).unwrap_or_default())).collect()
    }
}

/// What a row being changed shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Note {
    /// "Press a key. Esc cancels."
    Waiting,
    /// "That key can't be used."
    Refused,
    /// "Already used by <other>. Swap?"
    Conflict { key: Hk, other: Action },
}

/// A row of the Hotkeys tab waiting for a key.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Capture {
    pub action: Action,
    pub note: Note,
}

/// The hotkeys and the Hotkeys tab's state.
pub struct Hotkeys {
    pub bindings: Bindings,
    /// While `Some`, keys go to the row and no hotkey acts.
    pub capture: Option<Capture>,
    /// "Reset all to defaults" was pressed once; the next press resets.
    pub reset_armed: bool,
}

impl Hotkeys {
    pub fn new() -> Hotkeys {
        Hotkeys { bindings: Bindings::defaults(), capture: None, reset_armed: false }
    }
}

/// The keycap for an action on the Live desk: its key, Panic's twice ("Esc Esc"). `None` when
/// unassigned.
pub fn badge(app: &App, action: Action) -> Option<String> {
    let name = app.hotkeys.bindings.get(action)?.name();
    Some(if action == Action::Panic { format!("{name} {name}") } else { name })
}

/// "Change": the row waits for a key.
pub fn start_capture(app: &mut App, action: Action) {
    app.hotkeys.reset_armed = false;
    app.hotkeys.capture = Some(Capture { action, note: Note::Waiting });
}

pub fn cancel_capture(app: &mut App) {
    app.hotkeys.capture = None;
}

/// A key while a row waits. `key` is `None` for a key a hotkey cannot be (or one held with a
/// modifier); `escape` is any Esc, which cancels, except on Panic's row, where a plain Esc
/// becomes Panic's key.
pub fn take(app: &mut App, key: Option<Hk>, escape: bool) {
    let Some(cap) = app.hotkeys.capture else { return };
    let b = &mut app.hotkeys.bindings;
    let note = match key {
        Some(Hk::Esc) if cap.action == Action::Panic => {
            b.set(Action::Panic, Some(Hk::Esc));
            app.hotkeys.capture = None;
            return;
        }
        _ if escape => {
            app.hotkeys.capture = None;
            return;
        }
        None => Note::Refused,
        Some(k) => match b.action_for(k) {
            Some(other) if other != cap.action => Note::Conflict { key: k, other },
            _ => {
                b.set(cap.action, Some(k));
                app.hotkeys.capture = None;
                return;
            }
        },
    };
    app.hotkeys.capture = Some(Capture { note, ..cap });
}

/// Whether a conflict can be swapped: the other action takes this one's old key, which Panic
/// can only do if there is one, and Esc never goes to another action (it is left without a
/// key then).
pub fn can_swap(app: &App, cap: Capture) -> bool {
    match cap.note {
        Note::Conflict { other: Action::Panic, .. } => app.hotkeys.bindings.get(cap.action).is_some(),
        Note::Conflict { .. } => true,
        _ => false,
    }
}

/// "Swap": the row takes the key, the other action takes the row's old key.
pub fn swap(app: &mut App) {
    let Some(cap) = app.hotkeys.capture else { return };
    let Note::Conflict { key, other } = cap.note else { return };
    if !can_swap(app, cap) {
        return;
    }
    let b = &mut app.hotkeys.bindings;
    let old = b.get(cap.action).filter(|k| *k != Hk::Esc);
    b.set(other, old);
    b.set(cap.action, Some(key));
    app.hotkeys.capture = None;
}

/// "Clear": the action has no key. Panic always keeps one.
pub fn clear(app: &mut App, action: Action) {
    if action == Action::Panic {
        return;
    }
    app.hotkeys.bindings.set(action, None);
    if app.hotkeys.capture.is_some_and(|c| c.action == action) {
        app.hotkeys.capture = None;
    }
}

/// "Reset all to defaults": the first press asks, the second resets.
pub fn reset_pressed(app: &mut App) {
    if app.hotkeys.reset_armed {
        app.hotkeys.bindings = Bindings::defaults();
        app.hotkeys.capture = None;
        app.hotkeys.reset_armed = false;
    } else {
        app.hotkeys.reset_armed = true;
    }
}

pub fn cancel_reset(app: &mut App) {
    app.hotkeys.reset_armed = false;
}

/// Runs an action (not Panic's double press, which `keys.rs` counts) through `dispatch`, as
/// its button does. The timer actions do nothing unless the scene on air can take a timer.
pub fn fire(app: &mut App, action: Action, clock: f64) {
    let scene = |s| Command::PickScene(s);
    let cmd = match action {
        Action::Live => scene(Scene::Live),
        Action::Leaderboard => scene(Scene::LiveBoard),
        Action::ComingUp => scene(Scene::ComingUp),
        Action::Flight => scene(Scene::Flight),
        Action::Starting => scene(Scene::Starting),
        Action::Results => scene(Scene::Results),
        Action::Thanks => scene(Scene::Thanks),
        Action::Replay => Command::Replay,
        Action::Graphics => Command::ToggleGraphics,
        Action::Auto => Command::SetAuto(!app.engine.desk.auto),
        Action::Break if app.engine.on_break() => Command::EndBreak,
        Action::Break => Command::StartBreak { minutes: 0 },
        Action::Timer5 | Action::Timer10 | Action::TimerRemove if !crate::ui::controls::timer_slot(app) => return,
        Action::Timer5 => Command::SetTimer { seconds: 5 * 60 },
        Action::Timer10 => Command::SetTimer { seconds: 10 * 60 },
        Action::TimerRemove => Command::ClearTimer,
        // Not a desk command: the engine never sees it.
        Action::MuteStream => return crate::audio::toggle_stream_mute(app, clock),
        Action::Panic => Command::Panic,
    };
    dispatch(app, Event::Command(cmd), clock);
}
