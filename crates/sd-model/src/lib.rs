//! Shared types for Stream Desk. Types only: no logic beyond defaults and labels, no I/O.
//!
//! This crate is the contract between the parts of the app. `sd-core` (rules, standings,
//! simulator) and `app` (the Rune UI) both depend on it and not on each other's internals, so
//! change a type here only with the whole workspace in view.
//!
//! `MeetState`, `Lifter`, `Attempt` and `Scene` serialize to the theme pack's data contract v1
//! (see the pack's README.txt), so the serde names here are part of that contract.

#![forbid(unsafe_code)]

use serde::{Deserialize, Serialize};

// ---------------------------------------------------------------- the meet, as LiftingCast shows it

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Lift {
    Squat,
    Bench,
    Dead,
}

impl Lift {
    pub const ALL: [Lift; 3] = [Lift::Squat, Lift::Bench, Lift::Dead];

    /// The word shown to the operator: "Squat", "Bench", "Deadlift".
    pub fn label(self) -> &'static str {
        match self {
            Lift::Squat => "Squat",
            Lift::Bench => "Bench",
            Lift::Dead => "Deadlift",
        }
    }
}

/// One referee's light, or the result of a whole attempt.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Verdict {
    Good,
    Bad,
}

/// A referee's seat.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RefPos {
    Left,
    Head,
    Right,
}

impl RefPos {
    /// Left, head, right: the order of `lights`.
    pub const ALL: [RefPos; 3] = [RefPos::Left, RefPos::Head, RefPos::Right];

    /// "left", "head", "right".
    pub fn word(self) -> &'static str {
        match self {
            RefPos::Left => "left",
            RefPos::Head => "head",
            RefPos::Right => "right",
        }
    }
}

/// A referee card colour. What each means depends on the lift and the federation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Card {
    Red,
    Blue,
    Yellow,
}

impl Card {
    /// Red, blue, yellow: the order reasons are listed in.
    pub const ALL: [Card; 3] = [Card::Red, Card::Blue, Card::Yellow];

    /// "red", "blue", "yellow".
    pub fn word(self) -> &'static str {
        match self {
            Card::Red => "red",
            Card::Blue => "blue",
            Card::Yellow => "yellow",
        }
    }
}

/// The card colours one referee showed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(default)]
pub struct Cards {
    pub red: bool,
    pub blue: bool,
    pub yellow: bool,
}

impl Cards {
    pub fn has(self, card: Card) -> bool {
        match card {
            Card::Red => self.red,
            Card::Blue => self.blue,
            Card::Yellow => self.yellow,
        }
    }

    /// The colours shown, in the order red, blue, yellow.
    pub fn list(self) -> impl Iterator<Item = Card> {
        Card::ALL.into_iter().filter(move |c| self.has(*c))
    }

    pub fn is_empty(self) -> bool {
        !(self.red || self.blue || self.yellow)
    }
}

/// One referee's call on an attempt: the seat, the light (white = good) and the cards shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct RefCall {
    pub pos: RefPos,
    pub good: bool,
    #[serde(default)]
    pub cards: Cards,
}

/// One attempt slot. `weight` is `None` until the attempt is entered; `result` is `None` until
/// it is decided. Weights are kilograms.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Attempt {
    pub weight: Option<f32>,
    pub result: Option<Verdict>,
    /// Each referee's call (left, head, right) once all three are known. Not part of data
    /// contract v1: never written into `state` (the contract's `decision` carries it); missing
    /// data reads as `None`.
    #[serde(default, skip_serializing)]
    pub calls: Option<[RefCall; 3]>,
}

/// A lifter's nine attempts, three per lift, in attempt order.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Attempts {
    pub squat: [Attempt; 3],
    pub bench: [Attempt; 3],
    pub dead: [Attempt; 3],
}

impl Attempts {
    pub fn of(&self, lift: Lift) -> &[Attempt; 3] {
        match lift {
            Lift::Squat => &self.squat,
            Lift::Bench => &self.bench,
            Lift::Dead => &self.dead,
        }
    }

    pub fn of_mut(&mut self, lift: Lift) -> &mut [Attempt; 3] {
        match lift {
            Lift::Squat => &mut self.squat,
            Lift::Bench => &mut self.bench,
            Lift::Dead => &mut self.dead,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Lifter {
    pub id: String,
    pub name: String,
    pub team: String,
    /// Division and weight class as one line, e.g. "Men's Raw Collegiate 82.5 kg".
    #[serde(rename = "class")]
    pub class_label: String,
    pub lot: u32,
    /// Flight letter. Not part of data contract v1 per lifter, so it is skipped when empty.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub flight: String,
    pub attempts: Attempts,
}

/// Everything the app knows about the platform right now. Serializes to the contract's
/// `state` message body (the sender adds `"type":"state"`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MeetState {
    pub lift: Lift,
    /// 1, 2 or 3.
    pub attempt: u8,
    pub flight: String,
    pub division: String,
    pub current_id: Option<String>,
    /// Seconds left on the platform clock, `None` when it is not running.
    pub clock: Option<u32>,
    /// The three referee lights once all three are in, else `None`.
    pub lights: Option<[Verdict; 3]>,
    /// The three referees' calls behind `lights` (with their cards), set exactly when `lights`
    /// is when the source knows them. Not part of data contract v1's `state` (see
    /// `sd_core::contract`'s `decision`): never serialized; missing data reads as `None`.
    #[serde(default, skip_serializing)]
    pub calls: Option<[RefCall; 3]>,
    /// Lifters in lifting order for the current round: index of `current_id`, then on deck,
    /// then in the hole.
    pub lifters: Vec<Lifter>,
}

impl MeetState {
    pub fn current(&self) -> Option<&Lifter> {
        let id = self.current_id.as_deref()?;
        self.lifters.iter().find(|l| l.id == id)
    }

    /// The lifters after the current one, in order: on deck first, then in the hole.
    pub fn upcoming(&self) -> impl Iterator<Item = &Lifter> {
        let at = self
            .current_id
            .as_deref()
            .and_then(|id| self.lifters.iter().position(|l| l.id == id));
        let skip = at.map_or(0, |i| i + 1);
        self.lifters.iter().skip(skip)
    }
}

// ---------------------------------------------------------------- the whole meet: every lifter's entries

/// Which lifts a division includes (LiftingCast's `division.lifts`). Default: all three.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct LiftSet {
    pub squat: bool,
    pub bench: bool,
    pub dead: bool,
}

impl Default for LiftSet {
    fn default() -> Self {
        LiftSet { squat: true, bench: true, dead: true }
    }
}

impl LiftSet {
    pub fn includes(self, lift: Lift) -> bool {
        match lift {
            Lift::Squat => self.squat,
            Lift::Bench => self.bench,
            Lift::Dead => self.dead,
        }
    }

    /// The included lifts in meet order (squat, bench, deadlift).
    pub fn lifts(self) -> impl Iterator<Item = Lift> {
        Lift::ALL.into_iter().filter(move |l| self.includes(*l))
    }

    /// The last included lift in meet order, `None` when none is included.
    pub fn last(self) -> Option<Lift> {
        self.lifts().last()
    }
}

/// One lifter's entry in one division. A lifter in two divisions has two entrants, with the same
/// attempts.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Entrant {
    pub lifter_id: String,
    pub name: String,
    pub team: String,
    pub division_id: String,
    /// Division name, e.g. "Men's Raw Collegiate".
    pub division: String,
    /// Weight class name as LiftingCast gives it, e.g. "82.5", "100+" or "All Guest".
    pub weight_class: String,
    /// Division and weight class as shown, e.g. "Men's Raw Collegiate 82.5 kg".
    pub class_label: String,
    pub lifts: LiftSet,
    /// As LiftingCast gives it, e.g. "TOTAL"; empty when unknown.
    pub score_by: String,
    pub session: Option<u32>,
    pub flight: String,
    pub platform_id: String,
    pub lot: u32,
    pub body_weight: Option<f32>,
    pub attempts: Attempts,
    /// The lifter's sex as LiftingCast stores it (`"MALE"`, `"FEMALE"`); empty when unknown.
    /// Missing in older data, which reads as empty.
    #[serde(default)]
    pub sex: String,
    /// This division entry's `rawOrEquipped` as stored (`"RAW"`, `"EQUIPPED"`); empty when unknown.
    /// Missing in older data, which reads as empty.
    #[serde(default)]
    pub raw_or_equipped: String,
}

/// Every entrant of the meet, all platforms and sessions.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Roster {
    pub entrants: Vec<Entrant>,
    /// The meet's units as stored (`"KG"` or `"LB"`); empty when unknown.
    pub units: String,
    /// The meet's federation as stored (e.g. `"USAPL"`); empty when unknown. Missing in older
    /// data, which reads as empty.
    #[serde(default)]
    pub federation: String,
}

impl Roster {
    /// The entrants of one division and weight class.
    pub fn class<'a>(&'a self, division_id: &'a str, weight_class: &'a str) -> impl Iterator<Item = &'a Entrant> {
        self.entrants.iter().filter(move |e| e.division_id == division_id && e.weight_class == weight_class)
    }

    /// The entrants lifting on one platform in one session.
    pub fn session<'a>(&'a self, platform_id: &'a str, session: u32) -> impl Iterator<Item = &'a Entrant> {
        self.entrants.iter().filter(move |e| e.platform_id == platform_id && e.session == Some(session))
    }

    /// Every entry of one lifter, first division first.
    pub fn of_lifter<'a>(&'a self, lifter_id: &'a str) -> impl Iterator<Item = &'a Entrant> {
        self.entrants.iter().filter(move |e| e.lifter_id == lifter_id)
    }

    /// The lifter's first-division entry.
    pub fn first_entry(&self, lifter_id: &str) -> Option<&Entrant> {
        self.entrants.iter().find(|e| e.lifter_id == lifter_id)
    }
}

// ---------------------------------------------------------------- scenes

/// A scene of the overlay. The serde names are the contract's scene ids.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Scene {
    Live,
    LiveBoard,
    Replay,
    ComingUp,
    Flight,
    Starting,
    Break,
    Results,
    Thanks,
}

impl Scene {
    /// Scene-button order on the Live desk.
    pub const ALL: [Scene; 9] = [
        Scene::Live,
        Scene::LiveBoard,
        Scene::Replay,
        Scene::ComingUp,
        Scene::Flight,
        Scene::Starting,
        Scene::Break,
        Scene::Results,
        Scene::Thanks,
    ];

    /// The label used in the button, the log and the status strip.
    pub fn label(self) -> &'static str {
        match self {
            Scene::Live => "Live",
            Scene::LiveBoard => "Leaderboard",
            Scene::Replay => "Replay",
            Scene::ComingUp => "Coming up",
            Scene::Flight => "Flight intro",
            Scene::Starting => "Starting soon",
            Scene::Break => "Break",
            Scene::Results => "Results",
            Scene::Thanks => "Thanks",
        }
    }

    /// Full-screen graphics cover the camera; `Live` and `Replay` do not.
    pub fn is_full_screen(self) -> bool {
        !matches!(self, Scene::Live | Scene::Replay)
    }

    /// Scenes that can carry a countdown: Break, Starting soon and Coming up. Each goes on air
    /// without one; the operator (or Automation, for Coming up) adds it.
    pub fn has_timer(self) -> bool {
        matches!(self, Scene::Break | Scene::Starting | Scene::ComingUp)
    }
}

/// The three OBS scenes "Set up OBS for me" creates.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ObsScene {
    Live,
    Replay,
    Safe,
}

impl ObsScene {
    pub fn name(self) -> &'static str {
        match self {
            ObsScene::Live => "SD Live",
            ObsScene::Replay => "SD Replay",
            ObsScene::Safe => "SD Safe",
        }
    }
}

// ---------------------------------------------------------------- the desk: what the operator controls

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Panic {
    #[default]
    Off,
    /// The safe slate is on air.
    On,
    /// "Return to live" was pressed; waiting for "Confirm".
    Confirming,
}

impl Panic {
    pub fn is_on(self) -> bool {
        self != Panic::Off
    }
}

/// One activity-log line: a wall-clock time ("12:41") and a plain sentence.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LogLine {
    pub time: String,
    pub text: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Desk {
    pub auto: bool,
    /// A manual scene press paused Auto for that scene until the next lifter is called.
    pub auto_paused: bool,
    /// The overlay scene on air. Ignored by viewers while `panic` is on (OBS shows SD Safe).
    pub scene: Scene,
    /// False while "Hide graphics" is active.
    pub graphics: bool,
    pub panic: Panic,
    /// Seconds left on the countdown of the scene on air, `None` when that scene has no timer
    /// (or cannot take one, see [`Scene::has_timer`]).
    pub timer_left: Option<u32>,
    /// A replay is playing.
    pub replay: bool,
    /// Newest first.
    pub log: Vec<LogLine>,
}

impl Default for Desk {
    fn default() -> Self {
        Desk {
            auto: false,
            auto_paused: false,
            scene: Scene::Live,
            graphics: true,
            panic: Panic::Off,
            timer_left: None,
            replay: false,
            log: Vec::new(),
        }
    }
}

/// Everything the operator can do on the Live desk (and, later, a Stream Deck key or hotkey).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Command {
    SetAuto(bool),
    PickScene(Scene),
    /// Plays the last lift again; during a replay it cancels and returns to live.
    Replay,
    /// Hide graphics / show graphics.
    ToggleGraphics,
    /// Puts Break on air with a countdown of `minutes`; 0 means no timer.
    StartBreak { minutes: u32 },
    /// Plus or minus whole minutes on the running timer.
    AdjustTimer { minutes: i32 },
    EndBreak,
    /// Adds (or replaces) the countdown on the scene on air, if it can take one.
    SetTimer { seconds: u32 },
    /// Removes the countdown from the scene on air.
    ClearTimer,
    Panic,
    ReturnToLive,
    ConfirmReturn,
    CancelReturn,
}

// ---------------------------------------------------------------- status strip

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Link {
    /// Green.
    Ok,
    /// Amber: degraded, e.g. LiftingCast data late but not yet hidden.
    Warn,
    /// Red.
    Down,
    /// Grey: not known yet, or not applicable.
    #[default]
    Unknown,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Status {
    pub liftingcast: Link,
    /// Seconds since the last LiftingCast data, once it is late.
    pub stale_secs: Option<u32>,
    pub obs: Link,
    pub stream: Link,
    /// Seconds the stream has been live.
    pub stream_secs: Option<u32>,
    pub replay_buffer: Link,
    /// Replay buffer length in seconds.
    pub replay_secs: Option<u32>,
    pub stream_deck: Link,
}

// ---------------------------------------------------------------- automation rules (the Automation tab)

/// One switch and one timing per rule. Defaults are the spec's.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Rules {
    /// Auto's state when the app opens.
    pub auto_on_start: bool,
    pub new_lifter: bool,
    pub clock: bool,
    pub lights: bool,
    pub replay: bool,
    /// Seconds after the lights before the replay goes on air.
    pub replay_delay_s: u32,
    /// Replay buffer length in seconds (the clean recorder's buffer). The app asks for at least
    /// `replay_back_s + replay_delay_s + 8`.
    pub replay_len_s: u32,
    /// How much a replay shows, in seconds of footage, from `replay_back_s` before the lights (or
    /// the Replay key press) on.
    pub replay_show_s: u32,
    /// A replay starts this many seconds of footage before the lights, or before the Replay key
    /// press. Missing in older files, which are migrated on load (`sd-settings`).
    pub replay_back_s: u32,
    /// Per-lift look-back ("Per lift" on the OBS tab): used instead of `replay_back_s` for the
    /// replay of a decision of that lift, and for the Replay key while that lift is on the
    /// platform. `None` uses `replay_back_s`. Missing in older files, which load with `None`.
    pub replay_back_squat_s: Option<u32>,
    pub replay_back_bench_s: Option<u32>,
    pub replay_back_dead_s: Option<u32>,
    /// Replay playback speed in percent: 100 (normal), 75 or 50.
    pub replay_speed_pct: u32,
    /// A replay that is on air when the next lifter's clock starts may keep playing for this many
    /// seconds of that clock (the clock starts when the bar is loaded, well before the lift); an
    /// automated leaderboard or flight intro must be off by then too (the cut-off). 0 cuts them
    /// the moment the clock starts. The default is 15 because deadlifts were decided as early as
    /// 21 s after the clock; saved files keep their own value.
    pub replay_grace_s: u32,
    pub leaderboard: bool,
    pub leaderboard_s: u32,
    /// A good lift puts the leaderboard on air at once, over Live, so viewers see the lifter move
    /// to their new place; the replay replaces it when it starts. Not for a class of one lifter.
    pub board_on_good: bool,
    /// Seconds of that leaderboard; the engine keeps it within 4 to 6 (the lifter stays the
    /// overlay's current lifter for 6 s after the lights).
    pub board_on_good_s: u32,
    pub flight_intro: bool,
    pub flight_intro_s: u32,
    pub coming_up: bool,
    /// Minutes of countdown on an automated Coming up; 0 means no countdown.
    pub coming_up_min: u32,
    pub results: bool,
    pub results_s: u32,
    pub stale: bool,
    /// Seconds without data before lifter graphics hide.
    pub stale_s: u32,
    /// A LiftingCast break timer (120 s or more) started while Live or a scene Automation put on
    /// air is on air puts (or keeps) Coming up on air with a countdown that follows it.
    pub break_timer: bool,
}

impl Default for Rules {
    fn default() -> Self {
        Rules {
            auto_on_start: false,
            new_lifter: true,
            clock: true,
            lights: true,
            replay: true,
            replay_delay_s: 4,
            replay_len_s: 30,
            replay_show_s: 11,
            replay_back_s: 14,
            replay_back_squat_s: None,
            replay_back_bench_s: None,
            replay_back_dead_s: None,
            replay_speed_pct: 100,
            replay_grace_s: 15,
            leaderboard: true,
            leaderboard_s: 12,
            board_on_good: true,
            board_on_good_s: 5,
            flight_intro: true,
            flight_intro_s: 15,
            coming_up: true,
            coming_up_min: 0,
            results: true,
            results_s: 30,
            stale: true,
            stale_s: 20,
            break_timer: true,
        }
    }
}

// ---------------------------------------------------------------- sample data for UI work and tests

impl MeetState {
    /// The invented flight used in the prototype: Mateo Villarreal on his second squat.
    pub fn sample() -> MeetState {
        fn lifter(id: &str, name: &str, team: &str, lot: u32, squat: [(f32, Option<Verdict>); 2]) -> Lifter {
            let mut attempts = Attempts::default();
            for (slot, (weight, result)) in attempts.squat.iter_mut().zip(squat) {
                *slot = Attempt { weight: Some(weight), result, calls: None };
            }
            Lifter {
                id: id.into(),
                name: name.into(),
                team: team.into(),
                class_label: "Men's Raw Collegiate 82.5 kg".into(),
                lot,
                flight: "A".into(),
                attempts,
            }
        }
        let good = Some(Verdict::Good);
        MeetState {
            lift: Lift::Squat,
            attempt: 2,
            flight: "A".into(),
            division: "Men's Raw Collegiate 82.5 kg".into(),
            current_id: Some("l1".into()),
            clock: Some(47),
            lights: None,
            calls: None,
            lifters: vec![
                lifter("l1", "Mateo Villarreal", "Northside Barbell", 14, [(190.0, good), (205.0, None)]),
                lifter("l2", "Daniel Okafor", "Eastgate Barbell", 3, [(200.0, good), (212.5, None)]),
                lifter("l3", "Tran Minh Khoa", "Iron Works", 21, [(207.5, good), (215.0, None)]),
                lifter("l4", "Elias Brandt", "Riverside Strength", 8, [(210.0, Some(Verdict::Bad)), (210.0, None)]),
            ],
        }
    }
}
