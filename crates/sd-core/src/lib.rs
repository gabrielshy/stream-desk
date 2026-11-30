//! Stream Desk's logic with no I/O: standings, the desk state machine, automation rules, the
//! overlay data contract and a meet simulator. Everything here is deterministic and unit-tested.
//!
//! Nothing in this crate reads a clock, spawns a thread or touches the network. Callers pass
//! time in (`Engine::handle` takes a wall-clock label, `Sim::advance` takes elapsed seconds)
//! and turn the returned effects into real work.

#![forbid(unsafe_code)]

pub mod chapters;
pub mod contract;
pub mod deck;
pub mod diff;
pub mod engine;
pub mod pace;
pub mod sim;
pub mod standings;
pub mod timings;

pub use deck::{ack_json, state_json, AutoArg, DeckCmd, PanicArm, Press, Request, ARM_WINDOW_MS};
pub use diff::{diff, MeetEvent};
pub use engine::{Effect, Engine, Event, Timer};
pub use sim::Sim;
pub use standings::{best_lift, leaderboard, place_if_successful, running_total, subtotal, total, Row};
pub use standings::roster::{class_board, session_finished, BoardRow, ClassBoard};
