//! Read-only LiftingCast reader: loads a meet's CouchDB database and follows its changes feed.
//! This crate must never contain a code path that writes to LiftingCast.
//!
//! By default it reads the public read-only copy `<meetId>_readonly` with no credentials
//! ([`Access::Public`]); [`Access::Password`] reads the main database with the meet password.
//! [`playback`] plays a recording made with [`connect_recording`] through the same logic.

#![forbid(unsafe_code)]

pub mod config;
pub mod docs;
pub mod follow;
pub mod http;
pub mod meets;
pub mod playback;
pub mod recording;
mod session;
pub mod store;
pub mod timing;

pub use config::{ARCHIVE_BASE_URL, Access, BACKUP_BASE_URL, Config, DEFAULT_BASE_URL, Password};
pub use follow::{Follower, connect, connect_recording, fetch_all_docs};
pub use http::HttpError;
pub use meets::{MEETS_BASE_URL, PublicMeet, public_meets};
pub use playback::Player;
pub use session::{ROSTER_DELAY, Status, Update};
pub use store::{AttemptFlags, MeetInfo, MeetView, PlatformInfo, Store};
pub use timing::TimingRead;
