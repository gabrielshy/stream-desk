use crate::{Error, Settings};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// The result of [`SettingsFile::load`].
#[derive(Debug)]
pub struct Loaded {
    pub settings: Settings,
    /// A plain-language message for the app's log, set when the file had to be set aside.
    pub note: Option<String>,
}

/// The settings file on disk.
///
/// Both [`load`](Self::load) and [`save`](Self::save) are plain blocking calls (file I/O, and
/// `save` may sleep briefly while retrying). Run them off the UI thread.
#[derive(Clone, Debug)]
pub struct SettingsFile {
    path: PathBuf,
}

impl SettingsFile {
    pub fn at(path: impl Into<PathBuf>) -> Self {
        SettingsFile { path: path.into() }
    }

    /// `%APPDATA%\Stream Desk\settings.json`. Errors if `APPDATA` is not set.
    pub fn default_location() -> Result<Self, Error> {
        let appdata = std::env::var_os("APPDATA").filter(|v| !v.is_empty()).ok_or(Error::NoAppData)?;
        Ok(Self::at(PathBuf::from(appdata).join("Stream Desk").join("settings.json")))
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Missing file: defaults, no note. An older file's replay rules are migrated
    /// ([`crate::settings::migrate_rules`]). Unreadable or corrupt file: it is copied aside as
    /// `settings.broken-<n>.json` (never overwriting an earlier copy) and defaults come back with
    /// a note. Blocking.
    pub fn load(&self) -> Loaded {
        let bytes = match fs::read(&self.path) {
            Ok(b) => b,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Loaded { settings: Settings::default(), note: None };
            }
            Err(e) => {
                let note = format!(
                    "Settings file could not be read ({e}). Starting with defaults; the old file was left where it is at {}.",
                    self.path.display()
                );
                return Loaded { settings: Settings::default(), note: Some(note) };
            }
        };
        match serde_json::from_slice::<Settings>(&bytes) {
            Ok(mut settings) => {
                // It parsed as `Settings`, so it is JSON: an older file's rules are migrated.
                if let Ok(raw) = serde_json::from_slice::<serde_json::Value>(&bytes) {
                    crate::settings::migrate_rules(&mut settings, &raw);
                }
                Loaded { settings, note: None }
            }
            Err(_) => {
                let note = match self.keep_aside(&bytes) {
                    Some(copy) => format!(
                        "Settings file could not be read. Starting with defaults; the old file was kept as {}.",
                        copy.display()
                    ),
                    None => "Settings file could not be read. Starting with defaults; a copy of the old file could not be made."
                        .to_string(),
                };
                Loaded { settings: Settings::default(), note: Some(note) }
            }
        }
    }

    fn keep_aside(&self, bytes: &[u8]) -> Option<PathBuf> {
        let dir = self.path.parent().unwrap_or_else(|| Path::new("."));
        let stem = self.path.file_stem()?.to_string_lossy().into_owned();
        let ext = self.path.extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default();
        for n in 1..10_000u32 {
            let dest = dir.join(format!("{stem}.broken-{n}{ext}"));
            match OpenOptions::new().write(true).create_new(true).open(&dest) {
                Ok(mut f) => {
                    if f.write_all(bytes).and_then(|_| f.sync_all()).is_ok() {
                        return Some(dest);
                    }
                    let _ = fs::remove_file(&dest);
                    return None;
                }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(_) => return None,
            }
        }
        None
    }

    /// Writes pretty JSON to a temp file next to the real one, then replaces the real file, so a
    /// crash mid-save never leaves a half-written file. The replace is retried a few times with
    /// short pauses (antivirus can briefly hold the file on Windows). Blocking.
    pub fn save(&self, settings: &Settings) -> Result<(), Error> {
        let dir = self.path.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or_else(|| Path::new("."));
        fs::create_dir_all(dir).map_err(|source| Error::Io {
            action: "create the folder",
            path: dir.to_path_buf(),
            source,
        })?;
        let mut json = serde_json::to_string_pretty(settings).map_err(|e| Error::Encode(e.to_string()))?;
        json.push('\n');

        let name = self.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let tmp = dir.join(format!("{name}.tmp-{}", std::process::id()));
        let write = || -> std::io::Result<()> {
            let mut f = fs::File::create(&tmp)?;
            f.write_all(json.as_bytes())?;
            f.sync_all()
        };
        if let Err(e) = write() {
            let _ = fs::remove_file(&tmp);
            return Err(Error::Io { action: "write", path: tmp, source: e });
        }

        let mut last = None;
        for attempt in 0..6u64 {
            if attempt > 0 {
                std::thread::sleep(Duration::from_millis(40 * attempt));
            }
            match fs::rename(&tmp, &self.path) {
                Ok(()) => return Ok(()),
                Err(e) => last = Some(e),
            }
        }
        let _ = fs::remove_file(&tmp);
        Err(Error::Io {
            action: "replace",
            path: self.path.clone(),
            source: last.expect("at least one attempt"),
        })
    }
}
