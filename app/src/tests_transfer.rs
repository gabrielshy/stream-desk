//! Meet setup's "This computer": the settings export and import through the app (`settings_io.rs`),
//! with temp folders. The file work runs on its thread; the runtime is framed until it answers.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use rune::Runtime;
use sd_model::Link;

use crate::state::App;
use crate::tests::{start, with};

/// Frames (with a little real time for the thread) until the export or import has answered.
fn settle(rt: &mut Runtime<App>) {
    for _ in 0..400 {
        rt.frame(0.05);
        if !rt.state.transfer.busy() {
            rt.frame(0.05);
            return;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    panic!("the settings work did not finish");
}

fn status(rt: &Runtime<App>) -> (Link, String) {
    rt.state.transfer.status.clone().expect("a result line")
}

/// The app on this laptop: its own rules, hotkeys, sponsors, clip folder and passwords.
fn configured() -> Runtime<App> {
    let mut rt = start();
    with(&mut rt, |a| {
        a.engine.rules.replay_back_s = 16;
        a.engine.rules.replay_back_dead_s = Some(22);
        a.engine.rules.leaderboard_s = 9;
        a.hotkeys.bindings = crate::hotkeys::Bindings::from_map(&[("replay".to_string(), "F5".to_string())].into_iter().collect());
        a.sponsors.saved.insert("stream-desk-demo".into(), vec!["Plate Shop".into(), "Chalk Co".into()]);
        a.clips.library = PathBuf::from("D:\\Clips here");
        a.clips.chosen = true;
        a.obs_form.password.replace_text("obs-secret-1234");
        a.lc.password.replace_text("meet-secret-5678");
        a.obs_form.address.replace_text("ws://192.168.1.20:4455");
    });
    rt
}

fn export(rt: &mut Runtime<App>, dir: &Path) -> PathBuf {
    with(rt, |a| crate::settings_io::export_to(a, dir.to_path_buf()));
    settle(rt);
    let (link, line) = status(rt);
    assert_eq!(link, Link::Ok, "{line}");
    let name = sd_settings::transfer::file_name(&crate::clips::wall_now().0);
    let path = dir.join(&name);
    assert!(path.is_file(), "{line}");
    assert_eq!(line, format!("Settings exported to {}.", path.display()));
    path
}

fn import(rt: &mut Runtime<App>, path: &Path) {
    with(rt, |a| crate::settings_io::import_from(a, path.to_path_buf()));
    settle(rt);
}

#[test]
fn a_round_trip_moves_everything_but_passwords_and_folders() {
    let dir = tempfile::tempdir().unwrap();
    let mut here = configured();
    let path = export(&mut here, dir.path());
    let text = fs::read_to_string(&path).unwrap();
    for secret in ["obs-secret-1234", "meet-secret-5678", "Clips here"] {
        assert!(!text.contains(secret), "{secret} is not exported");
    }
    assert!(text.contains("\"replay_back_dead_s\": 22") && text.contains("Plate Shop") && text.contains("\"replay\": \"F5\""));

    // The other laptop: its own folder and OBS password stay.
    let mut there = start();
    with(&mut there, |a| {
        a.clips.library = PathBuf::from("E:\\Lifts");
        a.clips.chosen = true;
        a.obs_form.password.replace_text("other-obs-pw");
    });
    import(&mut there, &path);
    let summary = there.state.transfer.pending.as_ref().map(|p| p.summary.clone()).expect("waiting for Confirm");
    // The OBS address in the settings is the last one connected to: none here.
    assert_eq!(summary, "Changes the automation and replay settings, hotkeys and sponsor names.");
    assert_eq!(there.state.engine.rules.replay_back_s, 14, "nothing changes before Confirm");
    let mut there = crate::tests::on_tab(there, crate::state::Tab::Setup);
    assert!(there.find("import-confirm").is_some());
    with(&mut there, |a| crate::settings_io::confirm(a, 0.0));
    let s = &there.state;
    assert_eq!(s.engine.rules, here.state.engine.rules);
    assert_eq!(s.hotkeys.bindings, here.state.hotkeys.bindings);
    assert_eq!(s.sponsors.saved, here.state.sponsors.saved);
    assert_eq!(s.obs_form.address.text, crate::persist::DEFAULT_OBS_ADDRESS, "an empty address in the file keeps this one");
    assert_eq!(s.clips.library, PathBuf::from("E:\\Lifts"), "this computer's folder");
    assert_eq!(s.obs_form.password.text, "other-obs-pw", "this computer's password");
    assert_eq!(status(&there).1, format!("Settings imported from {}.", path.file_name().unwrap().to_string_lossy()));
    assert!(crate::tests::log_has(s, "Settings imported from"));
}

#[test]
fn back_to_live_moves_with_the_obs_settings() {
    let dir = tempfile::tempdir().unwrap();
    let mut here = start();
    with(&mut here, |a| a.obs_form.back_to_live = crate::wipe::BackToLive::Cut);
    let path = export(&mut here, dir.path());
    assert!(fs::read_to_string(&path).unwrap().contains("\"back_to_live\": \"cut\""));
    let mut there = start();
    import(&mut there, &path);
    let summary = there.state.transfer.pending.as_ref().map(|p| p.summary.clone()).expect("waiting for Confirm");
    assert_eq!(summary, "Changes the OBS settings.");
    with(&mut there, |a| crate::settings_io::confirm(a, 0.0));
    assert_eq!(there.state.obs_form.back_to_live, crate::wipe::BackToLive::Cut);
}

#[test]
fn a_damaged_or_foreign_file_is_refused_and_nothing_changes() {
    let dir = tempfile::tempdir().unwrap();
    let mut here = configured();
    let path = export(&mut here, dir.path());
    let full = fs::read(&path).unwrap();
    let cut = dir.path().join("cut.json");
    fs::write(&cut, &full[..full.len() / 3]).unwrap();
    let foreign = dir.path().join("obs-scenes.json");
    fs::write(&foreign, br#"{"current_scene": "Live", "sources": []}"#).unwrap();
    let mut rt = start();
    for (file, why) in [(&cut, "This settings file is damaged or incomplete."), (&foreign, "This is not a Stream Desk settings file.")] {
        import(&mut rt, file);
        let (link, line) = status(&rt);
        assert_eq!(link, Link::Down);
        assert!(line.contains(why), "{line}");
        assert!(rt.state.transfer.pending.is_none());
    }
    assert_eq!(rt.state.engine.rules, sd_model::Rules::default());
}

#[test]
fn a_newer_file_says_to_update_and_an_older_one_imports() {
    let dir = tempfile::tempdir().unwrap();
    let newer = dir.path().join("newer.json");
    fs::write(&newer, br#"{"kind": "stream-desk-settings", "version": 2, "settings": {"version": 2, "meet_id": "abc"}}"#).unwrap();
    let mut rt = start();
    import(&mut rt, &newer);
    let (link, line) = status(&rt);
    assert_eq!(link, Link::Down);
    assert!(line.contains("comes from a newer version of Stream Desk (settings version 2). Update Stream Desk on this computer"), "{line}");

    let older = dir.path().join("older.json");
    fs::write(&older, br#"{"kind": "stream-desk-settings", "settings": {"version": 1, "rules": {"leaderboard_s": 20}, "hotkeys": {"panic": "F12"}}}"#).unwrap();
    import(&mut rt, &older);
    assert!(rt.state.transfer.pending.is_some(), "{:?}", rt.state.transfer.status);
    with(&mut rt, |a| crate::settings_io::confirm(a, 0.0));
    assert_eq!(rt.state.engine.rules.leaderboard_s, 20);
    assert_eq!(rt.state.engine.rules.replay_back_s, 14, "missing fields take their defaults");
}

#[test]
fn the_buttons_wait_for_the_work_and_cancel_drops_the_import() {
    let dir = tempfile::tempdir().unwrap();
    let mut here = configured();
    let path = export(&mut here, dir.path());
    let mut rt = crate::tests::on_tab(start(), crate::state::Tab::Setup);
    import(&mut rt, &path);
    assert!(crate::tests_obs::shows_text(&rt, crate::settings_io::CAPTION));
    assert!(rt.find("import-cancel").is_some() && rt.find("import-confirm").is_some());
    with(&mut rt, crate::settings_io::cancel);
    assert!(rt.state.transfer.pending.is_none());
    assert_eq!(rt.state.engine.rules, sd_model::Rules::default(), "cancelled: nothing applied");
}
