//! Moving the settings to another computer: Meet setup's "Export settings" and "Import settings".
//!
//! The export file is `Stream Desk settings <YYYY-MM-DD>.json`:
//! `{"kind": "stream-desk-settings", "version": 1, "exported": "<date>", "settings": {...}}`, with
//! every [`Settings`] field (hotkeys, rules, sponsor names, the theme pack id, ...) except the clip
//! library folder, a path on this computer that would be wrong on another ([`exported`]). No
//! password is ever in [`Settings`] (they are in Windows Credential Manager), so none is exported.
//! Sponsor logos travel as their file names only, not the images: on a computer without the file
//! the app shows that sponsor without a logo.
//!
//! Import ([`read_import`]) refuses a file that is too large, is not JSON or is cut short, is not a
//! Stream Desk export, or comes from a newer settings version; an older file loads with the newer
//! fields at their defaults and its replay rules migrated as on load
//! ([`crate::settings::migrate_rules`]). [`merge`] keeps this computer's folder paths and window
//! size, and [`changes`] says in one line what importing would change. Reading and writing are
//! blocking: run them off the UI thread.

use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use crate::{Error, Settings};

/// The `kind` an export file carries.
pub const KIND: &str = "stream-desk-settings";
/// The settings version this build writes and reads ([`Settings::version`]).
pub const VERSION: u32 = 1;
/// No export comes near this; anything larger is refused before it is parsed.
pub const MAX_BYTES: u64 = 1024 * 1024;

/// "Stream Desk settings 2026-11-21.json".
pub fn file_name(date: &str) -> String {
    format!("Stream Desk settings {date}.json")
}

/// The settings as exported: everything but the clip library folder.
pub fn exported(settings: &Settings) -> Settings {
    Settings { clip_library: None, ..settings.clone() }
}

/// The export file's text.
pub fn export_json(settings: &Settings, date: &str) -> Result<String, Error> {
    let body = serde_json::to_value(exported(settings)).map_err(|e| Error::Encode(e.to_string()))?;
    let doc = json!({"kind": KIND, "version": VERSION, "exported": date, "settings": body});
    let mut text = serde_json::to_string_pretty(&doc).map_err(|e| Error::Encode(e.to_string()))?;
    text.push('\n');
    Ok(text)
}

/// Writes the export into `dir` (replacing an export of the same day). Blocking.
pub fn write_export(dir: &Path, date: &str, settings: &Settings) -> Result<PathBuf, Error> {
    let text = export_json(settings, date)?;
    let path = dir.join(file_name(date));
    fs::write(&path, text).map_err(|source| Error::Io { action: "write", path: path.clone(), source })?;
    Ok(path)
}

/// Why a file cannot be imported. The messages are for the operator.
#[derive(Debug, PartialEq, Eq)]
pub enum ImportError {
    Unreadable(String),
    TooLarge,
    /// Not JSON, or cut short.
    Damaged,
    /// JSON, but not a Stream Desk settings export.
    NotSettings,
    /// From a newer Stream Desk: the settings version it has.
    Newer(u64),
}

impl fmt::Display for ImportError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ImportError::Unreadable(why) => write!(f, "The file could not be read: {}.", why.trim_end_matches('.')),
            ImportError::TooLarge => write!(f, "This file is too large to be a Stream Desk settings file."),
            ImportError::Damaged => write!(f, "This settings file is damaged or incomplete. Export it again on the other computer."),
            ImportError::NotSettings => write!(f, "This is not a Stream Desk settings file."),
            ImportError::Newer(v) => write!(f, "This file comes from a newer version of Stream Desk (settings version {v}). Update Stream Desk on this computer, then import it again."),
        }
    }
}

/// The settings in an export file's bytes. See the module docs.
pub fn parse_import(bytes: &[u8]) -> Result<Settings, ImportError> {
    if bytes.len() as u64 > MAX_BYTES {
        return Err(ImportError::TooLarge);
    }
    let doc: Value = serde_json::from_slice(bytes).map_err(|_| ImportError::Damaged)?;
    if doc.get("kind").and_then(Value::as_str) != Some(KIND) {
        return Err(ImportError::NotSettings);
    }
    let body = doc.get("settings").filter(|b| b.is_object()).ok_or(ImportError::Damaged)?;
    let version = |v: &Value| v.get("version").and_then(Value::as_u64);
    let newest = version(&doc).max(version(body)).unwrap_or(0);
    if newest > u64::from(VERSION) {
        return Err(ImportError::Newer(newest));
    }
    let mut settings: Settings = serde_json::from_value(body.clone()).map_err(|_| ImportError::Damaged)?;
    crate::settings::migrate_rules(&mut settings, body);
    settings.version = VERSION;
    Ok(settings)
}

/// Reads and checks an export file. Blocking.
pub fn read_import(path: &Path) -> Result<Settings, ImportError> {
    let len = fs::metadata(path).map_err(|e| ImportError::Unreadable(e.to_string()))?.len();
    if len > MAX_BYTES {
        return Err(ImportError::TooLarge);
    }
    let bytes = fs::read(path).map_err(|e| ImportError::Unreadable(e.to_string()))?;
    parse_import(&bytes)
}

/// The imported settings with this computer's clip library folder and window size kept, and its
/// meet, OBS address, camera, mic and Stream Deck model where the file has none.
pub fn merge(local: &Settings, imported: Settings) -> Settings {
    let keep = |theirs: Option<String>, ours: &Option<String>| theirs.filter(|s| !s.is_empty()).or_else(|| ours.clone());
    let no_meet = imported.meet_id.trim().is_empty();
    let (meet_id, platform_id) = if no_meet { (local.meet_id.clone(), local.platform_id.clone()) } else { (imported.meet_id.clone(), imported.platform_id.clone()) };
    let obs_address = if imported.obs_address.trim().is_empty() { local.obs_address.clone() } else { imported.obs_address.clone() };
    Settings {
        meet_id,
        platform_id,
        obs_address,
        clip_library: local.clip_library.clone(),
        window: local.window,
        camera_source: keep(imported.camera_source.clone(), &local.camera_source),
        venue_mic: keep(imported.venue_mic.clone(), &local.venue_mic),
        stream_deck_model: keep(imported.stream_deck_model.clone(), &local.stream_deck_model),
        ..imported
    }
}

/// One line: what importing `merged` over `local` changes.
pub fn changes(local: &Settings, merged: &Settings) -> String {
    let (a, b) = (local, merged);
    let parts: [(bool, &str); 13] = [
        ((&a.rules, a.lifter_card, a.lifter_card_s) != (&b.rules, b.lifter_card, b.lifter_card_s), "automation and replay settings"),
        (a.hotkeys != b.hotkeys, "hotkeys"),
        (a.sponsors != b.sponsors, "sponsor names"),
        (a.sponsor_logos != b.sponsor_logos, "sponsor logos"),
        (a.theme_id != b.theme_id, "theme pack"),
        ((&a.meet_id, &a.platform_id, &a.liftingcast_base_url, a.reconnect_meet_on_start) != (&b.meet_id, &b.platform_id, &b.liftingcast_base_url, b.reconnect_meet_on_start), "meet"),
        (
            (&a.obs_address, a.obs_connect_on_start, &a.camera_source, &a.venue_mic, a.clean_replay, a.replay_wipe, &a.back_to_live)
                != (&b.obs_address, b.obs_connect_on_start, &b.camera_source, &b.venue_mic, b.clean_replay, b.replay_wipe, &b.back_to_live),
            "OBS settings",
        ),
        (a.watched_audio != b.watched_audio, "audio check"),
        ((a.keep_every_lift, a.record_local) != (b.keep_every_lift, b.record_local), "lift clips and local recording"),
        (a.commentary != b.commentary, "commentator page"),
        (a.stream_deck_model != b.stream_deck_model, "Stream Deck model"),
        ((&a.history_on_stream, &a.best_lifter_formula, &a.meet_state) != (&b.history_on_stream, &b.best_lifter_formula, &b.meet_state), "lifter history settings"),
        (a.no_lift_reasons != b.no_lift_reasons, "no-lift reasons"),
    ];
    let changed: Vec<&str> = parts.iter().filter(|(c, _)| *c).map(|(_, n)| *n).collect();
    match changed.as_slice() {
        [] => "Nothing changes: the file matches this computer's settings.".to_string(),
        [one] => format!("Changes the {one}."),
        [rest @ .., last] => format!("Changes the {} and {last}.", rest.join(", ")),
    }
}

#[cfg(test)]
mod tests;
