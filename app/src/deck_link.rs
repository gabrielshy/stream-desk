//! The Stream Deck link: `sd_core::deck` (state message, command parser, acks, the Panic
//! two-press rule) over the overlay server's `/deck` endpoints (`sd_server`).
//!
//! * State out: [`push_state`] sends `deck::state_json` with `Server::set_deck_state` when the
//!   desk, the status lights or the Panic arming changed (compared on plain values, so nothing
//!   is built when nothing changed), and about ten times a second while Panic is armed so the
//!   key can count down.
//! * Commands in: [`poll`] drains `Server::try_recv_deck` and hands each to [`handle_deck`],
//!   which acks it. Every command is dispatched as `Event::Command`, exactly as a click is (the
//!   engine logs it). Panic goes through the app's one [`PanicArm`]: the first press arms, a
//!   second inside the window fires. While Panic is on every deck command is refused; returning
//!   to live stays on the laptop.
//! * The Stream Deck light follows `Server::deck_clients` ([`refresh_light`]).
//!
//! The keyboard's Esc twice is separate (`keys.rs`) and does not use the deck's arming.

use sd_core::Event;
use sd_core::deck::{self, PanicArm, Press};
use sd_model::{Command, Desk, Link};

use crate::dispatch::dispatch;
use crate::state::App;

/// While Panic is armed, the state is refreshed this often (Rune seconds).
pub const ARMED_REFRESH_S: f64 = 0.1;
/// How often deck commands are drained while a deck client is connected.
const DECK_WAKE_S: f64 = 0.05;
/// ... and while none is (HTTP posts can still arrive).
const IDLE_WAKE_S: f64 = 0.25;
/// Most deck messages handled in one poll (the rest wait for the next).
const MAX_PER_POLL: usize = 64;
/// The refusal while Panic is on.
pub const PANIC_ON: &str = "Panic is on. Return to live on the laptop.";
pub const ARMED_LINE: &str = "Panic armed from the Stream Deck. Press again to confirm.";

/// What the last pushed state was built from: the desk without its log, the three links the
/// message carries, and the armed time in tenths of a second.
type Mark = (Desk, [Link; 3], Option<u32>);

pub struct DeckLink {
    /// The one Panic arming every deck client shares.
    pub arm: PanicArm,
    pushed: Option<Mark>,
    /// Deck clients at the last poll; `None` without a server.
    pub clients: Option<usize>,
}

impl DeckLink {
    pub fn new() -> DeckLink {
        DeckLink { arm: PanicArm::default(), pushed: None, clients: None }
    }
}

/// Rune's clock in whole milliseconds, the time `PanicArm` counts in.
pub fn now_ms(clock: f64) -> u64 {
    (clock.max(0.0) * 1000.0) as u64
}

fn fields(d: &Desk) -> Desk {
    Desk {
        auto: d.auto,
        auto_paused: d.auto_paused,
        scene: d.scene,
        graphics: d.graphics,
        panic: d.panic,
        timer_left: d.timer_left,
        replay: d.replay,
        log: Vec::new(),
    }
}

/// The state message for deck clients now.
pub fn state(app: &App, now_ms: u64) -> String {
    deck::state_json(&app.engine.desk, &app.status, app.deck.arm.remaining(now_ms))
}

/// The id of a message that did not parse, if it has a usable one.
fn loose_id(text: &str) -> String {
    let v: Option<serde_json::Value> = serde_json::from_str(text).ok();
    v.as_ref().and_then(|v| v["id"].as_str()).filter(|id| id.chars().count() <= deck::MAX_ID).unwrap_or_default().to_string()
}

/// One deck message from `client` (0 for an HTTP post). Returns the ack to send back.
pub fn handle_deck(app: &mut App, _client: u64, text: &str, now_ms: u64, clock: f64) -> String {
    let req = match deck::parse(text) {
        Ok(r) => r,
        Err(e) => return deck::ack_json(&loose_id(text), false, Some(&e)),
    };
    if app.engine.desk.panic.is_on() {
        app.deck.arm.clear();
        return deck::ack_json(&req.id, false, Some(PANIC_ON));
    }
    match req.cmd.resolve(&app.engine.desk) {
        Some(cmd) => dispatch(app, Event::Command(cmd), clock),
        None => match app.deck.arm.press(now_ms) {
            Press::Armed => app.say(ARMED_LINE),
            Press::Fire => dispatch(app, Event::Command(Command::Panic), clock),
        },
    }
    deck::ack_json(&req.id, true, None)
}

/// The Stream Deck light: green while a deck client is connected, grey otherwise. Without a
/// server (`None`: headless runs and tests) the light is left as it is. True when it changed.
pub fn refresh_light(app: &mut App, clients: Option<usize>) -> bool {
    if clients == app.deck.clients {
        return false;
    }
    app.deck.clients = clients;
    if let Some(n) = clients {
        app.status.stream_deck = if n > 0 { Link::Ok } else { Link::Unknown };
    }
    true
}

/// Sends the state if what it shows changed since the last push. Nothing without a server.
pub fn push_state(app: &mut App, now_ms: u64) {
    let Some(server) = &app.out.server else { return };
    let armed = app.deck.arm.remaining(now_ms);
    let s = &app.status;
    let mark = (fields(&app.engine.desk), [s.liftingcast, s.obs, s.stream], armed.map(|ms| ms.div_ceil(100)));
    if app.deck.pushed.as_ref() == Some(&mark) {
        return;
    }
    server.set_deck_state(state(app, now_ms));
    app.deck.pushed = Some(mark);
}

/// From `dispatch::poll`, after everything else: clears a spent or overtaken arming, handles
/// waiting deck commands, updates the light and pushes the state. Returns whether anything
/// shown changed, and when to poll again.
pub fn poll(app: &mut App, clock: f64) -> (bool, Option<f64>) {
    let ms = now_ms(clock);
    // Panic in force (from any button, key or client) or the window ran out: disarmed.
    if app.engine.desk.panic.is_on() || app.deck.arm.remaining(ms).is_none() {
        app.deck.arm.clear();
    }
    let Some(server) = &app.out.server else { return (false, None) };
    let clients = server.deck_clients();
    let messages: Vec<sd_server::DeckMessage> = std::iter::from_fn(|| server.try_recv_deck()).take(MAX_PER_POLL).collect();
    let mut changed = refresh_light(app, Some(clients));
    for m in messages {
        let ack = handle_deck(app, m.client, &m.text, ms, clock);
        changed = true;
        if m.client != 0
            && let Some(server) = &app.out.server
        {
            server.deck_reply(m.client, ack);
        }
    }
    if app.engine.desk.panic.is_on() {
        app.deck.arm.clear();
    }
    push_state(app, ms);
    let wake = if app.deck.arm.remaining(ms).is_some() {
        clock + ARMED_REFRESH_S
    } else if clients > 0 {
        clock + DECK_WAKE_S
    } else {
        clock + IDLE_WAKE_S
    };
    (changed, Some(wake))
}
