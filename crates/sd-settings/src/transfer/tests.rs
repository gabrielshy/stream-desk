use std::collections::BTreeMap;
use std::fs;

use super::*;

fn sample() -> Settings {
    let mut s = Settings { meet_id: "m0examplemeet".into(), obs_address: "ws://192.168.1.20:4455".into(), theme_id: Some("stream-desk-demo".into()), ..Settings::default() };
    s.rules.replay_back_s = 16;
    s.rules.replay_back_dead_s = Some(20);
    s.hotkeys = BTreeMap::from([("replay".to_string(), "F5".to_string())]);
    s.sponsors = BTreeMap::from([("stream-desk-demo".to_string(), vec!["Plate Shop".to_string(), "Chalk Co".to_string()])]);
    s.clip_library = Some("D:\\Clips".into());
    s.window = Some((1600.0, 1000.0));
    s
}

#[test]
fn a_round_trip_keeps_everything_but_the_folder_and_writes_the_dated_name() {
    let dir = tempfile::tempdir().unwrap();
    let path = write_export(dir.path(), "2026-11-21", &sample()).unwrap();
    assert_eq!(path.file_name().unwrap().to_string_lossy(), "Stream Desk settings 2026-11-21.json");
    let text = fs::read_to_string(&path).unwrap();
    assert!(!text.contains("D:\\\\Clips"), "no folder path: {text}");
    assert!(text.contains("\"kind\": \"stream-desk-settings\""));
    let back = read_import(&path).unwrap();
    assert_eq!(back, Settings { clip_library: None, ..sample() });
    // On the other computer: its own folder and window stay.
    let other = Settings { clip_library: Some("E:\\Lifts".into()), window: Some((1280.0, 720.0)), ..Settings::default() };
    let merged = merge(&other, back);
    assert_eq!(merged.clip_library.as_deref(), Some("E:\\Lifts"));
    assert_eq!(merged.window, Some((1280.0, 720.0)));
    assert_eq!(merged.rules, sample().rules);
    assert_eq!(merged.hotkeys, sample().hotkeys);
    assert_eq!(merged.sponsors, sample().sponsors);
    assert_eq!(merged.theme_id, sample().theme_id);
    assert_eq!(changes(&other, &merged), "Changes the automation and replay settings, hotkeys, sponsor names, theme pack, meet and OBS settings.");
    assert_eq!(changes(&merged, &merged), "Nothing changes: the file matches this computer's settings.");
    // What the file leaves unset stays as this computer has it.
    let here = Settings {
        meet_id: "m0localmeet".into(),
        platform_id: Some("p0local".into()),
        camera_source: Some("Camera 2".into()),
        venue_mic: Some("Mic/Aux".into()),
        stream_deck_model: Some("Stream Deck XL".into()),
        ..Settings::default()
    };
    let merged = merge(&here, Settings { obs_address: String::new(), ..Settings::default() });
    assert_eq!((merged.meet_id.as_str(), merged.platform_id.as_deref(), merged.obs_address.as_str()), ("m0localmeet", Some("p0local"), "ws://127.0.0.1:4455"));
    assert_eq!((merged.camera_source.as_deref(), merged.venue_mic.as_deref(), merged.stream_deck_model.as_deref()), (Some("Camera 2"), Some("Mic/Aux"), Some("Stream Deck XL")));
    assert_eq!(changes(&here, &merged), "Nothing changes: the file matches this computer's settings.");
}

#[test]
fn hostile_and_truncated_files_are_refused_with_a_plain_message() {
    let dir = tempfile::tempdir().unwrap();
    let full = export_json(&sample(), "2026-11-21").unwrap();
    let cut = dir.path().join("cut.json");
    fs::write(&cut, &full[..full.len() / 2]).unwrap();
    assert_eq!(read_import(&cut), Err(ImportError::Damaged));
    let cases: [(&[u8], ImportError); 6] = [
        (b"\xff\xfe not json", ImportError::Damaged),
        (b"[1, 2, 3]", ImportError::NotSettings),
        (br#"{"meet_id": "x"}"#, ImportError::NotSettings),
        (br#"{"kind": "stream-desk-settings", "version": 1}"#, ImportError::Damaged),
        (br#"{"kind": "stream-desk-settings", "version": 1, "settings": {"rules": "all of them"}}"#, ImportError::Damaged),
        (br#"{"kind": "stream-desk-settings", "version": 1, "settings": {"hotkeys": {"replay": 5}}}"#, ImportError::Damaged),
    ];
    for (bytes, want) in cases {
        assert_eq!(parse_import(bytes), Err(want), "{}", String::from_utf8_lossy(bytes));
    }
    let big = dir.path().join("big.json");
    fs::write(&big, vec![b' '; MAX_BYTES as usize + 1]).unwrap();
    assert_eq!(read_import(&big), Err(ImportError::TooLarge));
    assert!(matches!(read_import(&dir.path().join("missing.json")), Err(ImportError::Unreadable(_))));
    assert_eq!(ImportError::NotSettings.to_string(), "This is not a Stream Desk settings file.");
}

#[test]
fn a_newer_file_is_refused_and_says_to_update() {
    let mut doc: Value = serde_json::from_str(&export_json(&sample(), "2026-11-21").unwrap()).unwrap();
    doc["version"] = json!(2);
    let err = parse_import(doc.to_string().as_bytes()).unwrap_err();
    assert_eq!(err, ImportError::Newer(2));
    assert!(err.to_string().starts_with("This file comes from a newer version of Stream Desk"), "{err}");
    // A newer body inside an older wrapper too.
    let mut doc: Value = serde_json::from_str(&export_json(&sample(), "2026-11-21").unwrap()).unwrap();
    doc["settings"]["version"] = json!(3);
    assert_eq!(parse_import(doc.to_string().as_bytes()), Err(ImportError::Newer(3)));
}

#[test]
fn an_older_file_loads_with_defaults_and_its_replay_rules_migrated() {
    // Written before the replay look-back, sponsors and per-lift values existed.
    let old = br#"{"kind": "stream-desk-settings", "exported": "2026-10-01", "settings": {"version": 1, "meet_id": "abc", "rules": {"replay_len_s": 20, "replay_show_s": 0}, "hotkeys": {"panic": "F12"}}}"#;
    let s = parse_import(old).unwrap();
    assert_eq!(s.meet_id, "abc");
    assert_eq!(s.hotkeys.get("panic").map(String::as_str), Some("F12"));
    assert_eq!((s.rules.replay_show_s, s.rules.replay_len_s, s.rules.replay_back_s), (crate::settings::MIGRATED_REPLAY_SHOW_S, crate::settings::MIGRATED_REPLAY_LEN_S, 14));
    assert_eq!((s.rules.replay_back_squat_s, s.rules.replay_back_bench_s, s.rules.replay_back_dead_s), (None, None, None));
    assert!(s.sponsors.is_empty() && s.sponsor_logos.is_empty() && s.clean_replay && s.replay_wipe);
    assert_eq!(s.back_to_live, "grow");
}

#[test]
fn sponsor_logos_are_exported_imported_and_named_in_the_summary() {
    let mut s = sample();
    s.sponsor_logos = BTreeMap::from([("stream-desk-demo".to_string(), vec![Some("3fa9c1.png".to_string()), None])]);
    let text = export_json(&s, "2026-11-22").unwrap();
    assert!(text.contains("\"sponsor_logos\"") && text.contains("3fa9c1.png"), "{text}");
    let back = parse_import(text.as_bytes()).unwrap();
    assert_eq!(back.sponsor_logos, s.sponsor_logos);
    let merged = merge(&sample(), back);
    assert_eq!(merged.sponsor_logos, s.sponsor_logos);
    assert_eq!(changes(&sample(), &merged), "Changes the sponsor logos.");
    // Names and logos both.
    let none = Settings { sponsors: BTreeMap::new(), ..sample() };
    assert_eq!(changes(&none, &merged), "Changes the sponsor names and sponsor logos.");
}

#[test]
fn back_to_live_is_exported_imported_and_named_with_the_obs_settings() {
    let s = Settings { back_to_live: "wipe".into(), ..sample() };
    let back = parse_import(export_json(&s, "2026-11-22").unwrap().as_bytes()).unwrap();
    assert_eq!(merge(&Settings::default(), back).back_to_live, "wipe");
    let only = Settings { back_to_live: "cut".into(), ..Settings::default() };
    assert_eq!(changes(&Settings::default(), &only), "Changes the OBS settings.");
}

#[test]
fn the_summary_names_the_history_settings() {
    let here = Settings::default();
    for s in [
        Settings { history_on_stream: "reviewed".into(), ..Settings::default() },
        Settings { best_lifter_formula: "ipf-gl".into(), ..Settings::default() },
        Settings { meet_state: "LA".into(), ..Settings::default() },
    ] {
        assert_eq!(changes(&here, &s), "Changes the lifter history settings.");
    }
    let both = Settings { meet_state: "LA".into(), hotkeys: BTreeMap::from([("replay".to_string(), "F5".to_string())]), ..Settings::default() };
    assert_eq!(changes(&here, &both), "Changes the hotkeys and lifter history settings.");
}

#[test]
fn no_lift_reasons_are_exported_imported_and_named_in_the_summary() {
    use crate::reasons::{NoLiftReasons, Preset};
    let mut s = sample();
    s.no_lift_reasons = NoLiftReasons::preset(Preset::Ipf);
    s.no_lift_reasons.show = false;
    s.no_lift_reasons.squat.red.label = "Not deep enough".into();
    let text = export_json(&s, "2026-11-22").unwrap();
    assert!(text.contains("\"no_lift_reasons\"") && text.contains("Not deep enough"));
    let back = parse_import(text.as_bytes()).unwrap();
    assert_eq!(back.no_lift_reasons, s.no_lift_reasons);
    let merged = merge(&Settings::default(), back);
    assert_eq!(merged.no_lift_reasons, s.no_lift_reasons);
    let only = Settings { no_lift_reasons: s.no_lift_reasons.clone(), ..Settings::default() };
    assert_eq!(changes(&Settings::default(), &only), "Changes the no-lift reasons.");
    // An older export without the field loads the defaults.
    let old = r#"{"kind": "stream-desk-settings", "version": 1, "settings": {"meet_id": "m1"}}"#;
    assert_eq!(parse_import(old.as_bytes()).unwrap().no_lift_reasons, NoLiftReasons::default());
}
