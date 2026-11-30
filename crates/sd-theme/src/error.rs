use std::fmt;
use std::io;

use crate::check::Report;

/// Why an import, removal or listing failed. Every message names the offending entry or path.
#[derive(Debug)]
pub enum Error {
    Io { what: String, source: io::Error },
    /// The zip is broken or uses something unsupported (encryption, other compression).
    Zip { entry: Option<String>, message: String },
    /// A hostile entry: path escape, absolute path, symlink, bad characters.
    Unsafe { entry: String, reason: &'static str },
    TooManyEntries { count: usize, limit: usize },
    EntryTooLarge { entry: String, limit: u64 },
    TotalTooLarge { limit: u64 },
    /// The pack unpacked but the check found errors. Nothing was installed.
    Rejected(Box<Report>),
    /// The new pack could not be swapped in. The text says what state the old pack is in.
    Swap(String),
    BadId(String),
    NotInstalled(String),
}

impl Error {
    pub(crate) fn io(what: impl Into<String>, source: io::Error) -> Self {
        Error::Io { what: what.into(), source }
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Io { what, source } => write!(f, "{what}: {source}"),
            Error::Zip { entry: Some(e), message } => write!(f, "The zip entry \"{e}\" cannot be read: {message}"),
            Error::Zip { entry: None, message } => write!(f, "The zip file cannot be read: {message}"),
            Error::Unsafe { entry, reason } => write!(f, "The zip entry \"{entry}\" is not allowed: {reason}"),
            Error::TooManyEntries { count, limit } => {
                write!(f, "The zip holds {count} entries; the limit is {limit}")
            }
            Error::EntryTooLarge { entry, limit } => {
                write!(f, "The zip entry \"{entry}\" is larger than the {limit} byte limit")
            }
            Error::TotalTooLarge { limit } => write!(f, "The zip unpacks to more than the {limit} byte limit"),
            Error::Rejected(report) => {
                write!(f, "The theme pack is not usable:")?;
                for finding in report.errors() {
                    write!(f, " {}", finding.text)?;
                }
                Ok(())
            }
            Error::Swap(text) => f.write_str(text),
            Error::BadId(id) => write!(f, "\"{id}\" is not a valid theme id"),
            Error::NotInstalled(id) => write!(f, "No theme with id \"{id}\" is installed"),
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
