//! How to reach a meet: host, meet ID, and public (read-only copy) or password access.

use std::fmt;
use std::time::Duration;

/// The cloud host, over HTTPS. Its public pages read `<meetId>_readonly` from here.
pub const DEFAULT_BASE_URL: &str = "https://couchdb.liftingcast.com";
/// Archived meets keep their read-only copy here.
pub const ARCHIVE_BASE_URL: &str = "https://couchdb.archive.liftingcast.com";
/// A backup host seen in LiftingCast's site code. Not tested.
pub const BACKUP_BASE_URL: &str = "https://couchdb.backup.liftingcast.com";

/// The meet password. `Debug` never shows it and there is no `Display`.
#[derive(Clone, Default)]
pub struct Password(String);

impl Password {
    pub fn new(password: impl Into<String>) -> Password {
        Password(password.into())
    }

    pub(crate) fn expose(&self) -> &str {
        &self.0
    }

    /// True when `s` equals the password (used to keep it out of dumps).
    pub fn matches(&self, s: &str) -> bool {
        !self.0.is_empty() && self.0 == s
    }
}

impl fmt::Debug for Password {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Password(<redacted>)")
    }
}

/// Which database is read, and how.
#[derive(Clone, Debug, Default)]
pub enum Access {
    /// The public read-only copy `<meetId>_readonly`, with no `Authorization` header at all (the
    /// copy answers 401 to any Authorization header, even an empty password). A 401/403 means the
    /// meet is not public (local-only, or private).
    #[default]
    Public,
    /// The main database `<meetId>` with Basic auth (user = meet ID). For meets that are not
    /// readable publicly.
    Password(Password),
}

#[derive(Clone, Debug)]
pub struct Config {
    /// Defaults to [`DEFAULT_BASE_URL`]; tests, archived meets and a future venue relay override it.
    pub base_url: String,
    pub meet_id: String,
    pub access: Access,
    /// The platform to follow. `None` follows the first platform by name until
    /// `Follower::set_platform` picks one.
    pub platform_id: Option<String>,
    /// Heartbeat asked of CouchDB. A response silent for twice this plus 5 s counts as dead.
    pub heartbeat: Duration,
    /// Reconnect backoff bounds (jittered exponential).
    pub backoff_min: Duration,
    pub backoff_max: Duration,
    /// After an outage at least this long, reconnecting reloads everything instead of resuming.
    pub full_reload_after: Duration,
}

impl Config {
    /// Kept for existing callers: an empty password gives [`Access::Public`], any other
    /// [`Access::Password`].
    pub fn new(meet_id: impl Into<String>, password: impl Into<String>) -> Config {
        let password: String = password.into();
        let access = if password.is_empty() { Access::Public } else { Access::Password(Password::new(password)) };
        Config::with_access(meet_id, access)
    }

    /// The public read-only copy, no credentials.
    pub fn public(meet_id: impl Into<String>) -> Config {
        Config::with_access(meet_id, Access::Public)
    }

    /// The main database with the meet password.
    pub fn with_password(meet_id: impl Into<String>, password: impl Into<String>) -> Config {
        Config::with_access(meet_id, Access::Password(Password::new(password)))
    }

    pub fn with_access(meet_id: impl Into<String>, access: Access) -> Config {
        Config {
            base_url: DEFAULT_BASE_URL.to_owned(),
            meet_id: meet_id.into(),
            access,
            platform_id: None,
            heartbeat: Duration::from_secs(30),
            backoff_min: Duration::from_secs(1),
            backoff_max: Duration::from_secs(30),
            full_reload_after: Duration::from_secs(180),
        }
    }

    /// `<meetId>_readonly` in public mode, `<meetId>` with a password.
    pub fn database(&self) -> String {
        match self.access {
            Access::Public => format!("{}_readonly", self.meet_id),
            Access::Password(_) => self.meet_id.clone(),
        }
    }

    pub fn is_public(&self) -> bool {
        matches!(self.access, Access::Public)
    }

    pub(crate) fn idle_timeout(&self) -> Duration {
        self.heartbeat * 2 + Duration::from_secs(5)
    }
}
