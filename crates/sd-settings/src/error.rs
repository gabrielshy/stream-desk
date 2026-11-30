use std::fmt;
use std::path::PathBuf;

/// Everything that can go wrong here. Messages never contain a secret value.
#[derive(Debug)]
pub enum Error {
    /// The `APPDATA` environment variable is not set, so there is no settings folder to use.
    NoAppData,
    /// A file operation failed.
    Io { action: &'static str, path: PathBuf, source: std::io::Error },
    /// The settings could not be turned into JSON.
    Encode(String),
    /// The credential store failed. The text is a fixed description, never the stored value.
    Credential(String),
    /// Credential storage is not available on this platform.
    Unsupported,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::NoAppData => write!(f, "The APPDATA folder is not set, so there is nowhere to keep settings."),
            Error::Io { action, path, source } => write!(f, "Could not {action} {}: {source}", path.display()),
            Error::Encode(m) => write!(f, "Could not write settings: {m}"),
            Error::Credential(m) => write!(f, "Windows credential storage failed: {m}"),
            Error::Unsupported => write!(f, "Saved passwords are only supported on Windows."),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Error::Io { source, .. } => Some(source),
            _ => None,
        }
    }
}
