#![allow(clippy::field_reassign_with_default)]

use sd_settings::{Settings, SettingsFile};
use std::fs;

fn setup() -> (tempfile::TempDir, SettingsFile) {
    let dir = tempfile::tempdir().unwrap();
    let file = SettingsFile::at(dir.path().join("Stream Desk").join("settings.json"));
    (dir, file)
}

fn names(dir: &std::path::Path) -> Vec<String> {
    let mut v: Vec<String> =
        fs::read_dir(dir).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
    v.sort();
    v
}

#[test]
fn defaults_when_no_file() {
    let (_d, f) = setup();
    let l = f.load();
    assert_eq!(l.settings, Settings::default());
    assert!(l.note.is_none());
    assert_eq!(l.settings.obs_address, "ws://127.0.0.1:4455");
    assert!(l.settings.reconnect_meet_on_start && l.settings.obs_connect_on_start);
}

#[test]
fn round_trips_every_field() {
    let (_d, f) = setup();
    let mut s = Settings::default();
    s.meet_id = "meet-123".into();
    s.platform_id = Some("p1".into());
    s.liftingcast_base_url = Some("https://example.test".into());
    s.reconnect_meet_on_start = false;
    s.obs_address = "ws://10.0.0.5:4456".into();
    s.obs_connect_on_start = false;
    s.camera_source = Some("Cam".into());
    s.venue_mic = Some("Mic".into());
    s.rules.auto_on_start = true;
    s.rules.replay_delay_s += 3;
    s.rules.lights = !s.rules.lights;
    s.theme_id = Some("dark".into());
    s.stream_deck_model = Some("XL".into());
    s.window = Some((1280.5, 720.0));
    assert_ne!(s.rules, Settings::default().rules);
    f.save(&s).unwrap();
    f.save(&s).unwrap();
    let l = f.load();
    assert!(l.note.is_none());
    assert_eq!(l.settings, s);
}

#[test]
fn future_version_with_unknown_fields_loads() {
    let (_d, f) = setup();
    fs::create_dir_all(f.path().parent().unwrap()).unwrap();
    fs::write(
        f.path(),
        r#"{"version": 9, "meet_id": "x", "hologram": {"a": 1}, "rules": {"clock": false, "warp": 1}}"#,
    )
    .unwrap();
    let l = f.load();
    assert!(l.note.is_none());
    assert_eq!(l.settings.version, 9);
    assert_eq!(l.settings.meet_id, "x");
    assert!(!l.settings.rules.clock);
}

#[test]
fn partial_file_fills_defaults() {
    let (_d, f) = setup();
    fs::create_dir_all(f.path().parent().unwrap()).unwrap();
    fs::write(f.path(), r#"{"meet_id": "only"}"#).unwrap();
    let l = f.load();
    assert!(l.note.is_none());
    let mut want = Settings::default();
    want.meet_id = "only".into();
    assert_eq!(l.settings, want);
}

#[test]
fn older_file_without_clean_replay_loads_with_it_on() {
    let (_d, f) = setup();
    fs::create_dir_all(f.path().parent().unwrap()).unwrap();
    // A file written before `clean_replay` existed.
    fs::write(f.path(), r#"{"version": 1, "meet_id": "old", "obs_address": "ws://127.0.0.1:4455", "venue_mic": "Mic/Aux"}"#).unwrap();
    let l = f.load();
    assert!(l.note.is_none());
    assert!(l.settings.clean_replay);
    assert_eq!(l.settings.meet_id, "old");
    // Switched off, it is saved and read back off.
    let mut s = l.settings;
    s.clean_replay = false;
    f.save(&s).unwrap();
    assert!(!f.load().settings.clean_replay);
}

#[test]
fn older_file_without_hotkeys_loads_with_none_set() {
    let (_d, f) = setup();
    fs::create_dir_all(f.path().parent().unwrap()).unwrap();
    // A file written before `hotkeys` existed.
    fs::write(f.path(), r#"{"version": 1, "meet_id": "old", "obs_address": "ws://127.0.0.1:4455"}"#).unwrap();
    let l = f.load();
    assert!(l.note.is_none());
    assert!(l.settings.hotkeys.is_empty());
    assert_eq!(l.settings.meet_id, "old");
    // Set, it is saved and read back.
    let mut s = l.settings;
    s.hotkeys.insert("live".into(), "F1".into());
    s.hotkeys.insert("timer-remove".into(), String::new());
    f.save(&s).unwrap();
    assert_eq!(f.load().settings.hotkeys, s.hotkeys);
}

#[test]
fn older_file_without_watched_audio_loads_with_the_default() {
    let (_d, f) = setup();
    fs::create_dir_all(f.path().parent().unwrap()).unwrap();
    // A file written before `watched_audio` existed.
    fs::write(f.path(), r#"{"version": 1, "meet_id": "old", "obs_address": "ws://127.0.0.1:4455", "venue_mic": "Mic/Aux"}"#).unwrap();
    let l = f.load();
    assert!(l.note.is_none());
    assert!(l.settings.watched_audio.is_empty());
    assert_eq!(l.settings.venue_mic.as_deref(), Some("Mic/Aux"));
    // Chosen, it is saved and read back in order.
    let mut s = l.settings;
    s.watched_audio = vec!["Mic/Aux".into(), "Desktop Audio".into()];
    f.save(&s).unwrap();
    assert_eq!(f.load().settings.watched_audio, s.watched_audio);
}

#[test]
fn older_file_without_clip_and_recording_fields_loads_with_them_off() {
    let (_d, f) = setup();
    fs::create_dir_all(f.path().parent().unwrap()).unwrap();
    // A file written before `keep_every_lift`, `clip_library` and `record_local` existed.
    fs::write(f.path(), r#"{"version": 1, "meet_id": "old", "obs_address": "ws://127.0.0.1:4455", "clean_replay": false}"#).unwrap();
    let l = f.load();
    assert!(l.note.is_none());
    assert!(!l.settings.keep_every_lift);
    assert_eq!(l.settings.clip_library, None);
    assert!(!l.settings.record_local);
    assert!(!l.settings.clean_replay);
    // Set, they are saved and read back.
    let mut s = l.settings;
    s.keep_every_lift = true;
    s.clip_library = Some("D:\\Meet clips".into());
    s.record_local = true;
    f.save(&s).unwrap();
    let back = f.load().settings;
    assert!(back.keep_every_lift && back.record_local);
    assert_eq!(back.clip_library.as_deref(), Some("D:\\Meet clips"));
}

#[test]
fn older_file_without_commentary_and_sponsors_loads_with_them_off() {
    let (_d, f) = setup();
    fs::create_dir_all(f.path().parent().unwrap()).unwrap();
    // A file written before `commentary` and `sponsors` existed.
    fs::write(f.path(), r#"{"version": 1, "meet_id": "old", "keep_every_lift": true}"#).unwrap();
    let l = f.load();
    assert!(l.note.is_none());
    assert!(!l.settings.commentary);
    assert!(l.settings.sponsors.is_empty());
    assert!(l.settings.keep_every_lift);
    // Set, they are saved and read back.
    let mut s = l.settings;
    s.commentary = true;
    s.sponsors.insert("stream-desk-demo".into(), vec!["Rogue".into(), "Texas Barbell".into()]);
    s.sponsors.insert("other-pack".into(), Vec::new());
    f.save(&s).unwrap();
    let back = f.load().settings;
    assert!(back.commentary);
    assert_eq!(back.sponsors, s.sponsors);
}

#[test]
fn sponsor_logos_are_saved_beside_names_and_older_files_have_none() {
    let (_d, f) = setup();
    fs::create_dir_all(f.path().parent().unwrap()).unwrap();
    // Names only, as written before logos existed.
    fs::write(f.path(), r#"{"version": 1, "sponsors": {"pack-a": ["Plate Shop", "Chalk Co"]}}"#).unwrap();
    let l = f.load();
    assert!(l.note.is_none());
    assert_eq!(l.settings.sponsors["pack-a"], ["Plate Shop", "Chalk Co"]);
    assert!(l.settings.sponsor_logos.is_empty());
    let mut s = l.settings;
    s.sponsor_logos.insert("pack-a".into(), vec![None, Some("0a1b2c.png".into())]);
    f.save(&s).unwrap();
    let back = f.load().settings;
    assert_eq!(back.sponsor_logos, s.sponsor_logos);
    assert_eq!(back.sponsors, s.sponsors);
}

#[test]
fn older_file_without_history_settings_loads_with_the_defaults() {
    let (_d, f) = setup();
    fs::create_dir_all(f.path().parent().unwrap()).unwrap();
    // A file written before the Lifters tab existed.
    fs::write(f.path(), r#"{"version": 1, "meet_id": "old", "commentary": true}"#).unwrap();
    let l = f.load();
    assert!(l.note.is_none());
    let s = &l.settings;
    assert_eq!((s.history_on_stream.as_str(), s.best_lifter_formula.as_str(), s.meet_state.as_str()), ("verified", "dots", "TX"));
    assert!(s.commentary, "the rest is kept");
    // Set, they are saved and read back.
    let mut s = l.settings;
    s.history_on_stream = "off".into();
    s.best_lifter_formula = "ipf-gl".into();
    s.meet_state = "OK".into();
    f.save(&s).unwrap();
    let back = f.load().settings;
    assert_eq!((back.history_on_stream.as_str(), back.best_lifter_formula.as_str(), back.meet_state.as_str()), ("off", "ipf-gl", "OK"));
}

#[test]
fn older_file_without_replay_back_s_is_migrated_once() {
    let (_d, f) = setup();
    fs::create_dir_all(f.path().parent().unwrap()).unwrap();
    // A file written when a replay showed the end of the clip (show 10 s of a 20 s buffer), and
    // one whose buffer was already longer than 30 s.
    for (len, want_len) in [(20, 30), (45, 45)] {
        let body = format!(r#"{{"version": 1, "rules": {{"replay_show_s": 10, "replay_len_s": {len}, "replay_delay_s": 5, "replay_speed_pct": 50}}}}"#);
        fs::write(f.path(), body).unwrap();
        let l = f.load();
        assert!(l.note.is_none());
        let r = &l.settings.rules;
        assert_eq!((r.replay_show_s, r.replay_len_s, r.replay_back_s), (11, want_len, 14), "len {len}");
        assert_eq!((r.replay_delay_s, r.replay_speed_pct), (5, 50), "the rest is kept");
        assert!(l.settings.replay_wipe, "missing in older files: on");
        assert_eq!(l.settings.back_to_live, "grow", "missing in older files: grow");
    }
    // Saved, the file has `replay_back_s`: the operator's choices are read back as they are.
    let mut s = f.load().settings;
    s.rules.replay_show_s = 7;
    s.rules.replay_len_s = 26;
    s.rules.replay_back_s = 20;
    s.replay_wipe = false;
    s.back_to_live = "cut".into();
    f.save(&s).unwrap();
    let back = f.load().settings;
    assert_eq!(back.back_to_live, "cut");
    assert_eq!((back.rules.replay_show_s, back.rules.replay_len_s, back.rules.replay_back_s), (7, 26, 20));
    assert!(!back.replay_wipe);
    // A file with no rules at all already has the new defaults.
    fs::write(f.path(), r#"{"version": 1, "meet_id": "old"}"#).unwrap();
    let r = f.load().settings.rules;
    assert_eq!((r.replay_show_s, r.replay_len_s, r.replay_back_s), (11, 30, 14));
}

#[test]
fn corrupt_file_kept_aside_twice() {
    let (_d, f) = setup();
    let dir = f.path().parent().unwrap().to_path_buf();
    fs::create_dir_all(&dir).unwrap();
    for (i, body) in ["{not json", "\u{0}\u{1}garbage"].iter().enumerate() {
        fs::write(f.path(), body).unwrap();
        let l = f.load();
        assert_eq!(l.settings, Settings::default());
        let note = l.note.expect("note");
        assert!(note.contains("Starting with defaults") && note.contains("was kept as"), "{note}");
        assert!(note.contains(&format!("settings.broken-{}.json", i + 1)), "{note}");
    }
    assert_eq!(fs::read_to_string(dir.join("settings.broken-1.json")).unwrap(), "{not json");
    assert!(dir.join("settings.broken-2.json").exists());
}

#[test]
fn no_temp_file_left_after_save() {
    let (_d, f) = setup();
    f.save(&Settings::default()).unwrap();
    f.save(&Settings::default()).unwrap();
    assert_eq!(names(f.path().parent().unwrap()), vec!["settings.json"]);
}

#[test]
fn saved_json_has_no_password_field() {
    let (_d, f) = setup();
    let mut s = Settings::default();
    s.window = Some((1.0, 2.0));
    f.save(&s).unwrap();
    let v: serde_json::Value = serde_json::from_str(&fs::read_to_string(f.path()).unwrap()).unwrap();
    fn keys(v: &serde_json::Value, out: &mut Vec<String>) {
        if let serde_json::Value::Object(m) = v {
            for (k, v) in m {
                out.push(k.to_lowercase());
                keys(v, out);
            }
        }
    }
    let mut all = vec![];
    keys(&v, &mut all);
    assert!(all.len() > 10);
    for k in all {
        for bad in ["password", "secret", "token", "credential", "pass"] {
            assert!(!k.contains(bad), "suspicious key {k}");
        }
    }
}

#[test]
fn default_location_shape() {
    // Never touches the real folder; only checks the path when APPDATA exists.
    if let Ok(f) = SettingsFile::default_location() {
        let p = f.path().to_string_lossy().replace('\\', "/");
        assert!(p.ends_with("Stream Desk/settings.json"));
    }
}
