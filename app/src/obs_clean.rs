//! Clean replay (`sd_obs`'s Source Record support), split from `obs.rs`.
//!
//! With the Source Record plugin in OBS the crate saves replays from "SD Camera" (the camera
//! only), so the overlay is not baked into the clip; without it, or switched off, the built-in
//! Replay Buffer records the program picture. The OBS tab's "Replay picture" choice
//! (`ObsForm::clean_replay`) goes to the crate in its `Config` and, on a live session, as
//! `Cmd::SetCleanReplay` on the next poll (no reconnect). Each `Update::CleanReplay` is kept in
//! `ObsConn::clean` for the tab's status line.
//!
//! Clean clips are written to [`replays_dir`] (the real window only). After each saved replay a
//! short-lived thread deletes the clips there beyond the newest [`KEEP_CLIPS`] ([`prune`]).

use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use sd_model::Link;
use sd_obs::{CleanReplay, SetupReport};

use crate::state::App;

/// Clean clips kept in the replays folder; older ones are deleted after each replay.
pub const KEEP_CLIPS: usize = 2;
/// Only files whose names start with this are ever deleted (the crate names its clips
/// "SD clean <date> <time>").
pub const CLIP_PREFIX: &str = "SD clean ";
/// "Replay picture" choices.
pub const CAMERA_ONLY: &str = "camera";
pub const PROGRAM: &str = "program";
/// The `Off` line, also shown while the choice is "Program, with graphics".
const OFF_TEXT: &str = "Off. Replays come from the program, with the overlay.";

/// `%APPDATA%\Stream Desk\replays`, next to the settings file. Reads an environment variable
/// only; empty when `APPDATA` is not set (the plugin then uses its own folder).
pub fn replays_dir() -> PathBuf {
    sd_settings::SettingsFile::default_location().ok().and_then(|f| f.path().parent().map(|p| p.join("replays"))).unwrap_or_default()
}

/// Creates the replays folder on a short-lived thread, so the plugin has somewhere to write.
/// Errors are ignored: a clean save that cannot write falls back to the built-in buffer.
pub fn make_dir(dir: &Path) {
    if dir.as_os_str().is_empty() {
        return;
    }
    let dir = dir.to_path_buf();
    let spawned = std::thread::Builder::new().name("sd-replays".into()).spawn(move || {
        let _ = fs::create_dir_all(&dir);
    });
    drop(spawned);
}

/// "Replay picture" picker.
pub fn pick(app: &mut App, id: &str) {
    app.obs_form.clean_replay = id == CAMERA_ONLY;
}

/// One `Update::CleanReplay`. The first `Ready` of a session logs once; every failure the crate
/// reports logs (the crate reports a state only when it changed, or on a check).
pub fn on_update(app: &mut App, s: CleanReplay) {
    if s == CleanReplay::Ready && !std::mem::replace(&mut app.obs_conn.clean_ready_said, true) {
        app.say("Clean replays are on.");
    }
    if let CleanReplay::Failed(why) = &s {
        app.say(format!("Clean replay is not working, using the program replay: {}", crate::obs::sentence(why)));
    }
    app.obs_conn.clean = Some(s);
}

/// Replays are saved from the camera only right now: chosen, connected and the crate says Ready.
pub fn ready(app: &App) -> bool {
    app.obs_form.clean_replay && app.obs_conn.connected() && app.obs_conn.clean == Some(CleanReplay::Ready)
}

/// The OBS tab's "Clean recorder" line (Replay status), short enough for one or two lines.
pub fn status(app: &App) -> (Link, String) {
    if !app.obs_form.clean_replay {
        return (Link::Unknown, OFF_TEXT.into());
    }
    if !app.obs_conn.connected() {
        return (Link::Unknown, "Not connected".into());
    }
    match &app.obs_conn.clean {
        None => (Link::Warn, "Checking".into()),
        Some(CleanReplay::Ready) => (Link::Ok, "Recording SD Camera, without the overlay.".into()),
        Some(CleanReplay::NotSetUp) => (Link::Warn, "Not set up. Press Set up OBS for me.".into()),
        Some(CleanReplay::PluginMissing) => (Link::Unknown, "Source Record plugin not found. Replays include the overlay.".into()),
        Some(CleanReplay::Off) => (Link::Unknown, OFF_TEXT.into()),
        Some(CleanReplay::Failed(why)) => (Link::Down, format!("Failed: {}. Program picture until the next setup or test.", why.trim().trim_end_matches('.'))),
    }
}

/// The scene a filter label ("SD Clean Replay on SD Camera") is on.
fn filter_scene(label: &str) -> &str {
    label.split_once(" on ").map_or(label, |(_, scene)| scene)
}

/// The setup report's clean-replay part in plain words, one sentence per filter and source.
pub fn setup_lines(r: &SetupReport) -> Vec<String> {
    let mut v = Vec::new();
    // What a created or corrected recorder was set to: ": keyframe every 1 s, buffer 30 s".
    let set = if r.filter_settings.is_empty() { String::new() } else { format!(": {}", r.filter_settings.join(", ")) };
    v.extend(r.created_filters.iter().map(|f| format!("Clean replay recorder created on {}{set}.", filter_scene(f))));
    v.extend(r.existing_filters.iter().map(|f| format!("Clean replay recorder already set up on {}.", filter_scene(f))));
    v.extend(r.updated_filters.iter().map(|f| format!("Clean replay recorder settings corrected on {}{set}.", filter_scene(f))));
    v.extend(r.muted_sources.iter().map(|s| if s == "SD Replay Clip" { "Replay clip muted.".to_string() } else { format!("{s} muted.") }));
    v
}

/// OBS reports the file a replay plays. The app remembers the clips it asked OBS to save in this
/// run and deletes all but the newest [`KEEP_CLIPS`] on a short-lived thread, wherever OBS wrote
/// them (the built-in Replay Buffer writes to the operator's recordings folder). A clip that is
/// still playing is never among the ones deleted. Clips from earlier runs are not touched here.
pub fn clip_used(app: &mut App, path: String) {
    let path = PathBuf::from(path);
    // Without the clean recorder the clip is the Replay Buffer's, written where OBS records.
    if !ready(app) {
        crate::obs_health::learn_record_path(app, &path);
    }
    app.obs_form.own_clips.retain(|p| *p != path);
    app.obs_form.own_clips.push(path);
    let extra = app.obs_form.own_clips.len().saturating_sub(KEEP_CLIPS);
    if extra == 0 {
        return;
    }
    // A clip still to be copied into the library stays on the list, for a later turn.
    let pins = app.clips.pins.clone();
    let (old, kept): (Vec<PathBuf>, Vec<PathBuf>) = app.obs_form.own_clips.drain(..extra).partition(|p| !pins.pinned(p));
    app.obs_form.own_clips.splice(0..0, kept);
    let spawned = std::thread::Builder::new().name("sd-replays".into()).spawn(move || {
        for p in old {
            // Only a plain file is removed; a link or folder at that path is left alone.
            if !pins.pinned(&p) && fs::symlink_metadata(&p).is_ok_and(|m| m.is_file()) {
                let _ = fs::remove_file(&p);
            }
        }
    });
    drop(spawned);
}

/// A replay was saved: old clean clips are deleted on a short-lived thread (never on the UI
/// thread). Nothing happens without a replays folder (headless runs and tests).
pub fn replay_saved(app: &App) {
    let dir = app.obs_form.replay_dir.clone();
    if dir.as_os_str().is_empty() {
        return;
    }
    let pins = app.clips.pins.clone();
    let spawned = std::thread::Builder::new().name("sd-replays".into()).spawn(move || {
        prune(&dir, KEEP_CLIPS, &pins);
    });
    drop(spawned);
}

/// Deletes the clean clips in `dir` beyond the newest `keep` (by modified time, then name),
/// except those `pins` holds (their copy into the clip library has not finished).
/// Only plain files directly in `dir` whose names start with [`CLIP_PREFIX`]; links (to files
/// or folders) and `dir` itself being a link are left alone. Errors are ignored. Returns how
/// many files were deleted. Blocking: run it off the UI thread.
pub fn prune(dir: &Path, keep: usize, pins: &crate::clips::Pins) -> usize {
    if !fs::symlink_metadata(dir).is_ok_and(|m| m.is_dir()) {
        return 0;
    }
    let Ok(entries) = fs::read_dir(dir) else { return 0 };
    let mut clips: Vec<(SystemTime, OsString, PathBuf)> = entries
        .filter_map(Result::ok)
        // `DirEntry::file_type` does not follow links: a link is never `is_file`.
        .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
        .filter(|e| e.file_name().to_str().is_some_and(|n| n.starts_with(CLIP_PREFIX)))
        .map(|e| (e.metadata().and_then(|m| m.modified()).unwrap_or(UNIX_EPOCH), e.file_name(), e.path()))
        .collect();
    clips.sort_by(|a, b| (&b.0, &b.1).cmp(&(&a.0, &a.1)));
    clips.iter().skip(keep).filter(|(_, _, p)| !pins.pinned(p) && fs::remove_file(p).is_ok()).count()
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::time::{Duration, UNIX_EPOCH};

    use super::prune;

    #[test]
    fn old_clean_clips_are_deleted_beyond_the_newest_ten() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("replays");
        fs::create_dir(&dir).unwrap();
        // 13 clips, the oldest first; names deliberately out of time order for three of them.
        let names: Vec<String> = (0..13).map(|i| format!("SD clean 2026-11-21 12-00-{:02}.mkv", (i * 7) % 13)).collect();
        for (i, name) in names.iter().enumerate() {
            let p = dir.join(name);
            fs::write(&p, b"clip").unwrap();
            let f = fs::File::options().write(true).open(&p).unwrap();
            f.set_modified(UNIX_EPOCH + Duration::from_secs(1_700_000_000 + i as u64 * 60)).unwrap();
        }
        // Never touched: other files, a folder with the prefix, a file in a subfolder.
        fs::write(dir.join("my notes.txt"), b"keep").unwrap();
        fs::write(dir.join("sd clean lowercase.mkv"), b"keep").unwrap();
        fs::create_dir(dir.join("SD clean folder")).unwrap();
        fs::write(dir.join("SD clean folder").join("SD clean 2000-01-01 00-00-00.mkv"), b"keep").unwrap();
        let outside = tmp.path().join("SD clean outside.mkv");
        fs::write(&outside, b"keep").unwrap();

        assert_eq!(prune(&dir, 10, &Default::default()), 3);
        for (i, name) in names.iter().enumerate() {
            assert_eq!(dir.join(name).exists(), i >= 3, "{name}: the three oldest go, the newest ten stay");
        }
        assert!(dir.join("my notes.txt").exists());
        assert!(dir.join("sd clean lowercase.mkv").exists());
        assert!(dir.join("SD clean folder").join("SD clean 2000-01-01 00-00-00.mkv").exists());
        assert!(outside.exists());
        assert_eq!(prune(&dir, 10, &Default::default()), 0, "nothing more to delete");
        assert_eq!(prune(&tmp.path().join("missing"), 10, &Default::default()), 0);
    }
}
