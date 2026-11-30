//! The only network code in the crate. It can issue GET requests and nothing else: there is no
//! method here, or anywhere in the crate, that builds any other kind of request.

use std::fmt;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::Value;

use crate::config::{Access, Config, Password};

/// Largest response body accepted (a full `_all_docs` of a big meet is well under this).
const MAX_BODY: usize = 512 * 1024 * 1024;

/// Why a GET failed. Never contains the password (it travels only in the Authorization header, and
/// request URLs are stripped from transport errors). In public mode the follower reports `Auth` as
/// "not public".
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HttpError {
    /// 401 or 403.
    Auth(u16),
    /// 404.
    NotFound,
    /// Any other non-2xx status.
    Status(u16),
    /// Could not connect, connection dropped, or similar.
    Transport(String),
    /// No bytes (not even a heartbeat) within the idle timeout.
    Timeout,
    /// The body was not JSON, or too large.
    Body(String),
}

impl fmt::Display for HttpError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            HttpError::Auth(code) => {
                write!(f, "LiftingCast refused access (HTTP {code}): wrong password, or the meet is not public")
            }
            HttpError::NotFound => write!(f, "LiftingCast has no meet with this ID (HTTP 404)"),
            HttpError::Status(code) => write!(f, "LiftingCast answered HTTP {code}"),
            HttpError::Transport(e) => write!(f, "connection problem: {e}"),
            HttpError::Timeout => write!(f, "no data from LiftingCast within the timeout"),
            HttpError::Body(e) => write!(f, "unreadable response: {e}"),
        }
    }
}

impl std::error::Error for HttpError {}

/// Shared "last time any bytes arrived" marker, used for the data-age display.
pub type AliveMark = Arc<Mutex<Option<Instant>>>;

/// GET-only client for one meet database (or, via [`CouchClient::plain`], one fixed URL).
pub struct CouchClient {
    http: reqwest::Client,
    db_url: String,
    /// Basic-auth user and password; `None` sends no Authorization header at all.
    auth: Option<(String, Password)>,
    idle: Duration,
    alive: AliveMark,
}

impl fmt::Debug for CouchClient {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let user = self.auth.as_ref().map(|(u, _)| u.as_str());
        f.debug_struct("CouchClient").field("db_url", &self.db_url).field("user", &user).finish_non_exhaustive()
    }
}

impl CouchClient {
    /// `idle` is how long a response may go without any bytes before it counts as dead. The
    /// database is [`Config::database`]; Basic auth only in [`Access::Password`] mode.
    pub fn new(config: &Config, idle: Duration, alive: AliveMark) -> Result<CouchClient, HttpError> {
        let base = config.base_url.trim_end_matches('/');
        let auth = match &config.access {
            Access::Public => None,
            Access::Password(p) => Some((config.meet_id.clone(), p.clone())),
        };
        CouchClient::build(format!("{base}/{}", encode(&config.database())), auth, idle, alive)
    }

    /// No auth, `get_json` paths are appended to `url` as given.
    pub(crate) fn plain(url: String, idle: Duration) -> Result<CouchClient, HttpError> {
        CouchClient::build(url, None, idle, AliveMark::default())
    }

    fn build(
        db_url: String,
        auth: Option<(String, Password)>,
        idle: Duration,
        alive: AliveMark,
    ) -> Result<CouchClient, HttpError> {
        let http = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(10))
            .user_agent(concat!("StreamDesk-reader/", env!("CARGO_PKG_VERSION")))
            .build()
            .map_err(transport)?;
        Ok(CouchClient { http, db_url, auth, idle, alive })
    }

    /// GET `<base>/<db><path_and_query>` (Basic auth only in password mode) and parse the body as
    /// JSON. Use `""` for the database info. Every received chunk (including heartbeat newlines)
    /// refreshes the alive mark.
    pub async fn get_json(&self, path_and_query: &str) -> Result<Value, HttpError> {
        let url = format!("{}{}", self.db_url, path_and_query);
        let mut request = self.http.get(url);
        if let Some((user, password)) = &self.auth {
            request = request.basic_auth(user, Some(password.expose()));
        }
        let mut response = tokio::time::timeout(self.idle, request.send())
            .await
            .map_err(|_| HttpError::Timeout)?
            .map_err(transport)?;
        let code = response.status().as_u16();
        match code {
            200..=299 => {}
            401 | 403 => return Err(HttpError::Auth(code)),
            404 => return Err(HttpError::NotFound),
            _ => return Err(HttpError::Status(code)),
        }
        self.touch();
        let mut body: Vec<u8> = Vec::new();
        loop {
            match tokio::time::timeout(self.idle, response.chunk()).await {
                Err(_) => return Err(HttpError::Timeout),
                Ok(Err(e)) => return Err(transport(e)),
                Ok(Ok(None)) => break,
                Ok(Ok(Some(bytes))) => {
                    self.touch();
                    if body.len() + bytes.len() > MAX_BODY {
                        return Err(HttpError::Body("response too large".into()));
                    }
                    body.extend_from_slice(&bytes);
                }
            }
        }
        serde_json::from_slice(&body).map_err(|e| HttpError::Body(e.to_string()))
    }

    fn touch(&self) {
        if let Ok(mut t) = self.alive.lock() {
            *t = Some(Instant::now());
        }
    }
}

fn transport(e: reqwest::Error) -> HttpError {
    let e = e.without_url();
    let mut text = e.to_string();
    let mut source = std::error::Error::source(&e);
    while let Some(s) = source {
        text.push_str(": ");
        text.push_str(&s.to_string());
        source = s.source();
    }
    HttpError::Transport(text)
}

/// Percent-encodes everything except RFC 3986 unreserved characters.
pub(crate) fn encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(char::from(b));
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}
