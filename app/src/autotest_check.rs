//! The Auto test's checklist (`autotest.rs`): one item per Automation tab rule, each marked from
//! what the app really did, never from the script.
//!
//! * Replay, Leaderboard, Flight intro: that scene went on air (`Effect::Scene`); a leaderboard
//!   a good lift put on air counts for Board after a good lift instead
//!   (`Engine::good_board_on_air` once the event is handled).
//! * Coming up at a lift change: Coming up went on air other than by a break timer.
//! * Break timer: a LiftingCast break timer put its countdown on the scene on air
//!   (`Effect::Countdown(Some(_))` from `Event::BreakTimer`).
//! * Results then Thanks: Thanks went on air after Results did.
//! * Graphics hide on no data: lifter data was hidden (`Effect::LifterData(false)`) and
//!   then shown again (`Effect::LifterData(true)`).
//! * New lifter, Clock, Lights, Lifter card, No-lift reason: from each `state` sent to the
//!   overlay: a new `currentId` after an earlier one; a running `clock`; `lights`; a new
//!   `currentId` with its `profile` and `cardSeconds` above 0; a `decision` that is a no lift
//!   with `reasons`.
//!
//! An item reads Off while its rule is switched off (the Automation tab, or "Show why a lift was
//! turned down" for the reason), Seen once seen, else Not yet. The summary counts the items
//! that are not Off.

use sd_core::Effect;
use sd_model::Scene;
use serde_json::Value;

use crate::state::App;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Item {
    NewLifter,
    Clock,
    Lights,
    BoardOnGood,
    Replay,
    Leaderboard,
    FlightIntro,
    BreakTimer,
    ComingUp,
    Results,
    Stale,
    LifterCard,
    NoLiftReason,
}

impl Item {
    pub const ALL: [Item; 13] = [
        Item::NewLifter,
        Item::Clock,
        Item::Lights,
        Item::BoardOnGood,
        Item::Replay,
        Item::Leaderboard,
        Item::FlightIntro,
        Item::BreakTimer,
        Item::ComingUp,
        Item::Results,
        Item::Stale,
        Item::LifterCard,
        Item::NoLiftReason,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Item::NewLifter => "New lifter",
            Item::Clock => "Clock",
            Item::Lights => "Lights",
            Item::Replay => "Replay",
            Item::Leaderboard => "Leaderboard",
            Item::BoardOnGood => "Board after a good lift",
            Item::FlightIntro => "Flight intro",
            Item::BreakTimer => "Break timer",
            Item::ComingUp => "Coming up at a lift change",
            Item::Results => "Results then Thanks",
            Item::Stale => "Graphics hide on no data",
            Item::LifterCard => "Lifter card",
            Item::NoLiftReason => "No-lift reason",
        }
    }

    /// For element keys: "new-lifter", "coming-up".
    pub fn key(self) -> &'static str {
        match self {
            Item::NewLifter => "new-lifter",
            Item::Clock => "clock",
            Item::Lights => "lights",
            Item::Replay => "replay",
            Item::Leaderboard => "leaderboard",
            Item::BoardOnGood => "board-on-good",
            Item::FlightIntro => "flight-intro",
            Item::BreakTimer => "break-timer",
            Item::ComingUp => "coming-up",
            Item::Results => "results",
            Item::Stale => "stale",
            Item::LifterCard => "lifter-card",
            Item::NoLiftReason => "no-lift-reason",
        }
    }

    fn index(self) -> usize {
        Item::ALL.iter().position(|i| *i == self).unwrap_or(0)
    }

    /// The rule behind the item is switched on.
    fn rule_on(self, app: &App) -> bool {
        let r = &app.engine.rules;
        match self {
            Item::NewLifter => r.new_lifter,
            Item::Clock => r.clock,
            Item::Lights => r.lights,
            Item::Replay => r.replay,
            Item::Leaderboard => r.leaderboard,
            Item::BoardOnGood => r.board_on_good,
            Item::FlightIntro => r.flight_intro,
            Item::BreakTimer => r.break_timer,
            Item::ComingUp => r.coming_up,
            Item::Results => r.results,
            Item::Stale => r.stale,
            Item::LifterCard => app.lifters.card,
            Item::NoLiftReason => app.reasons.table.show,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Seen,
    NotYet,
    Off,
}

impl State {
    pub fn word(self) -> &'static str {
        match self {
            State::Seen => "Seen",
            State::NotYet => "Not yet",
            State::Off => "Off",
        }
    }
}

/// What has been seen so far.
#[derive(Clone, Debug, Default)]
pub struct Check {
    seen: [bool; 13],
    /// Results went on air (Thanks after it completes the item).
    results: bool,
    /// Lifter data was hidden (shown again completes the item).
    hidden: bool,
    /// The `currentId` of the last `state` sent.
    last_id: Option<String>,
}

impl Check {
    fn mark(&mut self, item: Item) {
        self.seen[item.index()] = true;
    }

    pub fn seen(&self, item: Item) -> bool {
        self.seen[item.index()]
    }
}

/// The item's state now (see the module docs).
pub fn state(app: &App, item: Item) -> State {
    let seen = app.tour.as_ref().is_some_and(|t| t.check.seen(item));
    if !item.rule_on(app) {
        State::Off
    } else if seen {
        State::Seen
    } else {
        State::NotYet
    }
}

/// From `dispatch`: the effects the engine returned for one event. `from_break` when the event
/// was LiftingCast's break timer.
pub fn on_effects(app: &mut App, from_break: bool, fx: &[Effect]) {
    let good_board = app.engine.good_board_on_air();
    let Some(c) = app.tour.as_mut().map(|t| &mut t.check) else { return };
    for e in fx {
        match e {
            Effect::Scene(Scene::Replay) => c.mark(Item::Replay),
            Effect::Scene(Scene::LiveBoard) if good_board => c.mark(Item::BoardOnGood),
            Effect::Scene(Scene::LiveBoard) => c.mark(Item::Leaderboard),
            Effect::Scene(Scene::Flight) => c.mark(Item::FlightIntro),
            Effect::Scene(Scene::ComingUp) if !from_break => c.mark(Item::ComingUp),
            Effect::Scene(Scene::Results) => c.results = true,
            Effect::Scene(Scene::Thanks) if c.results => c.mark(Item::Results),
            Effect::Countdown(Some(_)) if from_break => c.mark(Item::BreakTimer),
            Effect::LifterData(false) => c.hidden = true,
            Effect::LifterData(true) if c.hidden => c.mark(Item::Stale),
            _ => {}
        }
    }
}

/// From `overlay_state::send`: one `state` going to the overlay.
pub fn on_state(app: &mut App, json: &str) {
    let Some(c) = app.tour.as_mut().map(|t| &mut t.check) else { return };
    let Ok(v) = serde_json::from_str::<Value>(json) else { return };
    if v["type"] != "state" {
        return;
    }
    if v["clock"].is_number() {
        c.mark(Item::Clock);
    }
    if v["lights"].is_array() {
        c.mark(Item::Lights);
    }
    let d = &v["decision"];
    if d["result"] == "bad" && d["reasons"].as_array().is_some_and(|r| !r.is_empty()) {
        c.mark(Item::NoLiftReason);
    }
    let id = v["currentId"].as_str().map(str::to_owned);
    if id.is_some() && c.last_id.is_some() && id != c.last_id {
        c.mark(Item::NewLifter);
        if v["profile"].is_object() && v["cardSeconds"].as_u64().is_some_and(|s| s > 0) {
            c.mark(Item::LifterCard);
        }
    }
    if id.is_some() {
        c.last_id = id;
    }
}

/// "Auto test finished. 13 of 13 seen." or "... 11 of 13 seen. Not seen: Replay, Lifter card."
pub fn summary(app: &App) -> String {
    let counted: Vec<(Item, State)> = Item::ALL.iter().map(|i| (*i, state(app, *i))).filter(|(_, s)| *s != State::Off).collect();
    let seen = counted.iter().filter(|(_, s)| *s == State::Seen).count();
    let mut line = format!("Auto test finished. {seen} of {} seen.", counted.len());
    let missing: Vec<&str> = counted.iter().filter(|(_, s)| *s != State::Seen).map(|(i, _)| i.name()).collect();
    if !missing.is_empty() {
        line.push_str(&format!(" Not seen: {}.", missing.join(", ")));
    }
    line
}
