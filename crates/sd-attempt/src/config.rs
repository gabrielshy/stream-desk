//! Settings for the client and the lookup job. [`Config::default`] is the production setup.

use std::path::PathBuf;
use std::time::Duration;

use crate::date::Date;

/// Attempt's MCP endpoint (JSON-RPC 2.0 over POST, "streamable HTTP").
pub const DEFAULT_URL: &str = "https://attemptpl.com/api/mcp";

#[derive(Clone, Debug, PartialEq)]
pub struct Config {
    /// The MCP endpoint. Tests point it at a local fake server.
    pub base_url: String,
    /// Sent on every request. Identifies the app, never a person.
    pub user_agent: String,
    /// Time to open the connection (default 10 s).
    pub connect_timeout: Duration,
    /// Time for one whole call, request to last byte of the answer (default 25 s).
    pub call_timeout: Duration,
    /// Request starts per second across the whole client, retries included (default 2).
    pub calls_per_second: f64,
    /// Requests open at once (default 2).
    pub max_in_flight: usize,
    /// Extra tries after a timeout, a dropped connection, a cut-off answer or a 5xx (default 2).
    pub retries: u32,
    /// First retry waits about this long (half to all of it, jittered), doubling each time
    /// (default 1 s).
    pub backoff: Duration,
    /// The lookup cache file; `None` keeps nothing on disk.
    pub cache_path: Option<PathBuf>,
    /// Cached facts younger than this many days are reused (default 14).
    pub max_age_days: u32,
    /// Search pages read per person at most, 25 hits each (default 4).
    pub search_pages: u32,
    /// `get_lifter` calls per person at most (default 3).
    pub max_candidates: usize,
    /// The job stops after this many people in a row failed because Attempt did not answer
    /// (default 3), so a server that is down does not hold the operator for an hour.
    pub give_up_after: u32,
    /// "Today" for recency and cache age; `None` is the system date (UTC). For tests.
    pub today: Option<Date>,
}

impl Default for Config {
    fn default() -> Config {
        Config {
            base_url: DEFAULT_URL.to_owned(),
            user_agent: concat!("stream-desk/", env!("CARGO_PKG_VERSION")).to_owned(),
            connect_timeout: Duration::from_secs(10),
            call_timeout: Duration::from_secs(25),
            calls_per_second: 2.0,
            max_in_flight: 2,
            retries: 2,
            backoff: Duration::from_secs(1),
            cache_path: None,
            max_age_days: 14,
            search_pages: 4,
            max_candidates: 3,
            give_up_after: 3,
            today: None,
        }
    }
}

impl Config {
    pub fn today(&self) -> Date {
        self.today.unwrap_or_else(Date::today)
    }
}
