//! Settings and saved passwords (`persist.rs`). Every test uses a temp settings path and
//! `MemorySecrets` (or a failing store); none touches `%APPDATA%` or Credential Manager. The
//! work runs inline (`Runner::Inline`) so results land on the next frame, except in
//! [`the_background_thread_loads_and_saves`]. Saved connections start on the test seams
//! (`Connector::Record`), so no network is opened.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use rune::Runtime;
use sd_model::Command;
use sd_settings::{Error, MemorySecrets, Secret, SecretKey, SecretStore, Settings, SettingsFile};

use crate::lc::{self, Phase};
use crate::obs::{self, Sink};
use crate::persist::{self, Connector, Persist, Runner, SAVE_GAP_S};
use crate::state::{App, LogClock, Tab};
use crate::tests::{log_has, press, runtime, with};

const MEET: &str = "mdemo0000001";
const MEET_PW: &str = "hunter2-meet-pass";
const OBS_PW: &str = "obs-pass-7731";

fn temp() -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = dir.path().join("Stream Desk").join("settings.json");
    (dir, path)
}

fn app_with(path: &Path, store: Arc<dyn SecretStore>, runner: Runner) -> App {
    let mut app = App::start();
    app.log_clock = LogClock::Fixed("12:43");
    app.persist = Persist::new(Some(SettingsFile::at(path)), store, runner);
    app.persist.connector = Connector::Record { lc: 0, obs: 0 };
    persist::start(&mut app);
    app
}

fn open(path: &Path, store: &Arc<MemorySecrets>) -> Runtime<App> {
    runtime(app_with(path, store.clone(), Runner::Inline))
}

fn run(rt: &mut Runtime<App>, secs: f64) {
    let mut t = 0.0;
    while t < secs {
        rt.frame(0.05);
        t += 0.05;
    }
}

fn on_disk(path: &Path) -> Settings {
    let loaded = SettingsFile::at(path).load();
    assert!(loaded.note.is_none(), "{:?}", loaded.note);
    loaded.settings
}

fn get(store: &MemorySecrets, key: &SecretKey) -> Option<String> {
    store.get(key).expect("memory store").map(|s| s.expose().to_string())
}

fn lc_key() -> SecretKey {
    SecretKey::LiftingCast { meet_id: MEET.into() }
}

/// A settings file and Credential Manager as a previous run that connected to both left them.
fn saved_run(path: &Path) -> Arc<MemorySecrets> {
    let s = Settings { meet_id: MEET.into(), obs_address: "ws://192.168.1.20:4460".into(), ..Settings::default() };
    SettingsFile::at(path).save(&s).expect("save");
    let store = Arc::new(MemorySecrets::new());
    store.set(&lc_key(), &Secret::new(MEET_PW)).expect("set");
    store.set(&SecretKey::Obs, &Secret::new(OBS_PW)).expect("set");
    store
}

fn connects(rt: &Runtime<App>) -> (u32, u32) {
    match rt.state.persist.connector {
        Connector::Record { lc, obs } => (lc, obs),
        Connector::Real => panic!("tests record connects"),
    }
}

fn assert_hidden(rt: &mut Runtime<App>, secret: &str) {
    for tab in [Tab::Setup, Tab::Obs] {
        with(rt, |a| a.tab = tab);
        for e in rt.elements() {
            assert!(!e.text.as_deref().unwrap_or_default().contains(secret), "text of {:?}", e.key);
            assert!(!e.label.as_deref().unwrap_or_default().contains(secret), "label of {:?}", e.key);
        }
        assert!(!rt.a11y_json().contains(secret));
    }
    assert!(!rt.state.engine.desk.log.iter().any(|l| l.text.contains(secret)));
}

#[test]
fn automation_changes_are_saved_after_the_debounce_and_survive_a_restart() {
    let (_dir, path) = temp();
    let store = Arc::new(MemorySecrets::new());
    let mut rt = open(&path, &store);
    with(&mut rt, |a| a.tab = Tab::Automation);
    let leaderboard = rt.state.engine.rules.leaderboard_s;
    press(&mut rt, "rule-replay-off");
    press(&mut rt, "timing-leaderboard-plus");
    assert!(!path.exists(), "nothing is written before the debounce");
    run(&mut rt, SAVE_GAP_S + 0.2);
    assert_eq!(rt.state.persist.saves, 1);
    let disk = on_disk(&path);
    assert!(!disk.rules.replay);
    assert_eq!(disk.rules.leaderboard_s, leaderboard + 1);

    // A second run from the same file applies the rules.
    let rules = rt.state.engine.rules.clone();
    drop(rt);
    let rt = open(&path, &store);
    assert_eq!(rt.state.engine.rules, rules);
    assert!(!rt.state.engine.rules.replay);
    assert_eq!(rt.state.persist.saves, 0, "loading does not write the file");
}

#[test]
fn quick_changes_make_one_save_with_the_last_values() {
    let (_dir, path) = temp();
    let store = Arc::new(MemorySecrets::new());
    let mut rt = open(&path, &store);
    with(&mut rt, |a| a.tab = Tab::Automation);
    let start = rt.state.engine.rules.leaderboard_s;
    for _ in 0..4 {
        press(&mut rt, "timing-leaderboard-plus");
    }
    with(&mut rt, |a| a.deck_model = "Stream Deck XL, 32 keys".into());
    run(&mut rt, SAVE_GAP_S + 0.3);
    assert_eq!(rt.state.persist.saves, 1);
    let disk = on_disk(&path);
    assert_eq!(disk.rules.leaderboard_s, start + 4);
    assert_eq!(disk.stream_deck_model.as_deref(), Some("Stream Deck XL, 32 keys"));
    // Nothing more changed: no more saves.
    run(&mut rt, 3.0);
    assert_eq!(rt.state.persist.saves, 1);
    // Changes a second apart are saved at most once a second.
    for _ in 0..3 {
        press(&mut rt, "timing-leaderboard-minus");
        run(&mut rt, 0.4);
    }
    run(&mut rt, 2.0);
    assert!((2..=3).contains(&rt.state.persist.saves), "{}", rt.state.persist.saves);
    assert_eq!(on_disk(&path).rules.leaderboard_s, start + 1);
}

#[test]
fn a_saved_meet_and_passwords_prefill_and_reconnect_exactly_once() {
    let (_dir, path) = temp();
    let store = saved_run(&path);
    let mut rt = open(&path, &store);
    let a = &rt.state;
    assert_eq!(a.lc.meet_id.text, MEET);
    assert_eq!(a.lc.password.text, MEET_PW);
    assert_eq!(a.obs_form.address.text, "ws://192.168.1.20:4460");
    assert_eq!(a.obs_form.password.text, OBS_PW);
    assert_eq!(connects(&rt), (1, 1));
    assert_eq!(rt.state.lc.phase, Phase::Connecting);
    assert!(rt.state.out.real.is_some(), "an OBS session started on a recorder");
    assert!(log_has(&rt.state, "Reconnecting to OBS with the saved settings."));
    assert!(log_has(&rt.state, &format!("Reconnecting to LiftingCast meet {MEET} with the saved settings.")));
    run(&mut rt, 5.0);
    assert_eq!(connects(&rt), (1, 1), "one attempt each, not a loop");
    assert_hidden(&mut rt, MEET_PW);
    assert_hidden(&mut rt, OBS_PW);
}

#[test]
fn connect_on_start_can_be_turned_off_in_the_file() {
    let (_dir, path) = temp();
    let store = saved_run(&path);
    let s = Settings { reconnect_meet_on_start: false, obs_connect_on_start: false, ..on_disk(&path) };
    SettingsFile::at(&path).save(&s).expect("save");
    let rt = open(&path, &store);
    assert_eq!(connects(&rt), (0, 0));
    assert_eq!(rt.state.lc.password.text, MEET_PW, "still prefilled");
}

#[test]
fn a_wrong_password_keeps_the_saved_one_and_does_not_reconnect() {
    let (_dir, path) = temp();
    let store = saved_run(&path);
    let mut rt = open(&path, &store);
    with(&mut rt, |a| {
        lc::handle_update(a, sd_liftingcast::Update::Status(sd_liftingcast::Status::AuthFailed), 0.0);
        obs::handle_update(a, sd_obs::Update::Status(sd_obs::Status::AuthFailed), 0.0);
    });
    run(&mut rt, 5.0);
    assert_eq!(rt.state.lc.phase, Phase::AuthFailed);
    assert_eq!(connects(&rt), (1, 1), "no automatic retry");
    // The operator tries another password, which is wrong too.
    with(&mut rt, |a| {
        a.lc.password.replace_text("typo-pass");
        lc::connect_with(a, 0.0, |_| None);
        lc::handle_update(a, sd_liftingcast::Update::Status(sd_liftingcast::Status::AuthFailed), 0.0);
    });
    run(&mut rt, 2.0);
    assert_eq!(get(&store, &lc_key()).as_deref(), Some(MEET_PW));
    assert_eq!(get(&store, &SecretKey::Obs).as_deref(), Some(OBS_PW));
}

#[test]
fn a_successful_connect_stores_the_password_and_the_file_never_holds_it() {
    let (_dir, path) = temp();
    let store = Arc::new(MemorySecrets::new());
    let mut rt = open(&path, &store);
    with(&mut rt, |a| {
        a.tab = Tab::Setup;
        a.lc.meet_id.replace_text(MEET);
        a.lc.password.replace_text(MEET_PW);
        lc::connect_with(a, 0.0, |_| None);
        a.obs_form.password.replace_text(OBS_PW);
        obs::begin(a, Sink::recorder(), "127.0.0.1:4455".into());
    });
    assert!(get(&store, &lc_key()).is_none(), "nothing before LiftingCast says Live");
    with(&mut rt, |a| {
        lc::handle_update(a, sd_liftingcast::Update::Status(sd_liftingcast::Status::Live), 0.0);
        obs::handle_update(a, sd_obs::Update::Status(sd_obs::Status::Connected { obs_version: "31.0.2".into() }), 0.0);
    });
    run(&mut rt, SAVE_GAP_S + 0.3);
    assert_eq!(get(&store, &lc_key()).as_deref(), Some(MEET_PW));
    assert_eq!(get(&store, &SecretKey::Obs).as_deref(), Some(OBS_PW));
    let disk = on_disk(&path);
    assert_eq!(disk.meet_id, MEET);
    assert_eq!(disk.obs_address, "ws://127.0.0.1:4455");
    let json = std::fs::read_to_string(&path).expect("read");
    assert!(!json.contains(MEET_PW) && !json.contains(OBS_PW), "{json}");
    assert!(!format!("{:?}", rt.state.persist.saved()).contains(MEET_PW));

    // Disconnect keeps a saved password in the field, so the next Connect needs no typing.
    press(&mut rt, "lc-connect");
    assert_eq!(rt.state.lc.phase, Phase::Idle);
    assert_eq!(rt.state.lc.password.text, MEET_PW);
    with(&mut rt, |a| obs::disconnect(a, 0.0));
    assert_eq!(rt.state.obs_form.password.text, OBS_PW);
    assert_eq!(get(&store, &lc_key()).as_deref(), Some(MEET_PW), "Disconnect keeps the saved password");
}

#[test]
fn forget_saved_password_deletes_it_and_clears_the_field() {
    let (_dir, path) = temp();
    let store = saved_run(&path);
    let mut rt = open(&path, &store);
    with(&mut rt, |a| a.tab = Tab::Setup);
    press(&mut rt, "lc-forget-password");
    assert!(get(&store, &lc_key()).is_none());
    assert!(rt.state.lc.password.text.is_empty());
    assert!(rt.find("lc-forget-password").is_none(), "the action hides once nothing is saved");
    with(&mut rt, |a| a.tab = Tab::Obs);
    press(&mut rt, "obs-forget-password");
    assert!(get(&store, &SecretKey::Obs).is_none());
    assert!(rt.state.obs_form.password.text.is_empty());
    assert!(rt.find("obs-forget-password").is_none());
    // With nothing saved, Disconnect wipes the field as before.
    with(&mut rt, |a| a.obs_form.password.replace_text("typed-again"));
    with(&mut rt, |a| obs::disconnect(a, 0.0));
    assert!(rt.state.obs_form.password.text.is_empty());
    // And the next run prefills no password; the meet ID alone reconnects (the public copy).
    drop(rt);
    let rt = open(&path, &store);
    assert!(rt.state.lc.password.text.is_empty());
    assert_eq!(connects(&rt), (1, 0));
}

#[test]
fn a_corrupt_settings_file_logs_the_note_and_uses_defaults() {
    let (dir, path) = temp();
    std::fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
    std::fs::write(&path, "{ this is not json").expect("write");
    let rt = open(&path, &Arc::new(MemorySecrets::new()));
    assert!(log_has(&rt.state, "Settings file could not be read. Starting with defaults"));
    assert_eq!(rt.state.engine.rules, sd_model::Rules::default());
    assert!(rt.state.lc.meet_id.text.is_empty());
    assert!(dir.path().join("Stream Desk").join("settings.broken-1.json").exists());
}

#[test]
fn a_failing_save_logs_once_and_the_app_keeps_running() {
    let (dir, _) = temp();
    // The settings folder is a file, so the folder cannot be made and every save fails.
    let blocker = dir.path().join("blocker");
    std::fs::write(&blocker, "x").expect("write");
    let path = blocker.join("settings.json");
    let mut rt = open(&path, &Arc::new(MemorySecrets::new()));
    with(&mut rt, |a| a.tab = Tab::Automation);
    for _ in 0..3 {
        press(&mut rt, "timing-leaderboard-plus");
        run(&mut rt, SAVE_GAP_S + 0.3);
    }
    let failures = rt.state.engine.desk.log.iter().filter(|l| l.text.starts_with("Settings could not be saved: ")).count();
    assert_eq!(failures, 1);
    assert_eq!(rt.state.persist.saves, 0);
    with(&mut rt, |a| crate::dispatch::dispatch(a, sd_core::Event::Command(Command::SetAuto(false)), 0.0));
    assert!(!rt.state.engine.desk.auto, "the desk still answers");
}

/// A credential store that always fails, like a locked-down laptop.
struct Broken;

impl SecretStore for Broken {
    fn get(&self, _: &SecretKey) -> Result<Option<Secret>, Error> {
        Err(Error::Credential("the Windows credential store is not accessible".into()))
    }
    fn set(&self, _: &SecretKey, _: &Secret) -> Result<(), Error> {
        Err(Error::Credential("the Windows credential store is not accessible".into()))
    }
    fn delete(&self, _: &SecretKey) -> Result<(), Error> {
        Err(Error::Credential("the Windows credential store is not accessible".into()))
    }
}

#[test]
fn without_a_credential_store_passwords_stay_in_memory_and_the_log_says_so_once() {
    let (_dir, path) = temp();
    let mut rt = runtime(app_with(&path, Arc::new(Broken), Runner::Inline));
    with(&mut rt, |a| {
        a.lc.meet_id.replace_text(MEET);
        a.lc.password.replace_text(MEET_PW);
        lc::connect_with(a, 0.0, |_| None);
        lc::handle_update(a, sd_liftingcast::Update::Status(sd_liftingcast::Status::Live), 0.0);
    });
    run(&mut rt, 2.0);
    let notes = rt.state.engine.desk.log.iter().filter(|l| l.text.starts_with("Saved passwords are not available")).count();
    assert_eq!(notes, 1);
    assert!(rt.state.persist.lc_saved.is_none());
    with(&mut rt, |a| lc::disconnect(a, 0.0));
    assert!(rt.state.lc.password.text.is_empty(), "memory only, as before");
    assert_eq!(on_disk(&path).meet_id, MEET, "the settings file still works");
}

#[test]
fn auto_on_start_applies_unless_the_operator_already_chose() {
    let (_dir, path) = temp();
    let mut s = Settings::default();
    s.rules.auto_on_start = true;
    SettingsFile::at(&path).save(&s).expect("save");
    let store = Arc::new(MemorySecrets::new());
    assert!(open(&path, &store).state.engine.desk.auto);
    // The operator turns Auto on and off before the settings arrive.
    let mut app = App::start();
    app.persist = Persist::new(Some(SettingsFile::at(&path)), store, Runner::Inline);
    crate::dispatch::dispatch(&mut app, sd_core::Event::Command(Command::SetAuto(true)), 0.0);
    crate::dispatch::dispatch(&mut app, sd_core::Event::Command(Command::SetAuto(false)), 0.0);
    assert!(app.persist.auto_touched);
    persist::start(&mut app);
    let rt = runtime(app);
    assert!(rt.state.engine.rules.auto_on_start);
    assert!(!rt.state.engine.desk.auto, "the operator's Off stands");
}

#[test]
fn the_background_thread_loads_and_saves() {
    let (_dir, path) = temp();
    SettingsFile::at(&path).save(&Settings { meet_id: MEET.into(), ..Settings::default() }).expect("save");
    let mut rt = runtime(app_with(&path, Arc::new(MemorySecrets::new()), Runner::Thread));
    let wait = |rt: &mut Runtime<App>, done: &dyn Fn(&App) -> bool| {
        for _ in 0..200 {
            if done(&rt.state) {
                return true;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
            rt.frame(0.05);
        }
        false
    };
    assert!(wait(&mut rt, &|a| a.lc.meet_id.text == MEET), "loaded on the worker");
    with(&mut rt, |a| a.engine.rules.results_s = 77);
    assert!(wait(&mut rt, &|a| a.persist.saves == 1), "saved on the worker");
    assert_eq!(on_disk(&path).rules.results_s, 77);
}

#[test]
fn replay_starts_length_and_wipe_are_saved_and_survive_a_restart() {
    let (_dir, path) = temp();
    let store = Arc::new(MemorySecrets::new());
    let mut rt = open(&path, &store);
    with(&mut rt, |a| a.tab = Tab::Obs);
    assert_eq!((rt.state.engine.rules.replay_show_s, rt.state.engine.rules.replay_back_s), (11, 14));
    assert!(rt.state.obs_form.replay_wipe, "on by default");
    press(&mut rt, "replay-shows-plus");
    press(&mut rt, "replay-starts-minus");
    // The wipe row needs a pack with a wipe; the choice itself is saved either way.
    with(&mut rt, |a| a.obs_form.replay_wipe = false);
    assert_eq!((rt.state.engine.rules.replay_show_s, rt.state.engine.rules.replay_back_s), (12, 13));
    run(&mut rt, SAVE_GAP_S + 0.2);
    let disk = on_disk(&path);
    assert_eq!((disk.rules.replay_show_s, disk.rules.replay_back_s, disk.replay_wipe), (12, 13, false));

    drop(rt);
    let rt = open(&path, &store);
    assert_eq!((rt.state.engine.rules.replay_show_s, rt.state.engine.rules.replay_back_s), (12, 13));
    assert!(!rt.state.obs_form.replay_wipe);
    let cfg = obs::config(&rt.state, None, "127.0.0.1".into(), 4455, PathBuf::new());
    assert_eq!((cfg.replay_show_s, cfg.replay_back_s), (12, 13), "the next OBS session gets them");
}

#[test]
fn back_to_live_is_saved_and_survives_a_restart() {
    let (_dir, path) = temp();
    let store = Arc::new(MemorySecrets::new());
    let mut rt = open(&path, &store);
    assert_eq!(rt.state.obs_form.back_to_live, crate::wipe::BackToLive::Grow, "grow by default");
    with(&mut rt, |a| a.obs_form.back_to_live = crate::wipe::BackToLive::Wipe);
    run(&mut rt, SAVE_GAP_S + 0.2);
    assert_eq!(on_disk(&path).back_to_live, "wipe");
    drop(rt);
    let rt = open(&path, &store);
    assert_eq!(rt.state.obs_form.back_to_live, crate::wipe::BackToLive::Wipe);
    assert!(rt.state.obs_form.replay_wipe, "the way in is its own setting");
}

#[test]
fn replay_speed_is_saved_and_survives_a_restart() {
    let (_dir, path) = temp();
    let store = Arc::new(MemorySecrets::new());
    let mut rt = open(&path, &store);
    with(&mut rt, |a| a.tab = Tab::Obs);
    assert_eq!(rt.state.engine.rules.replay_speed_pct, 100);
    press(&mut rt, "replay-speed-x0.5");
    assert_eq!(rt.state.engine.rules.replay_speed_pct, 50);
    run(&mut rt, SAVE_GAP_S + 0.2);
    assert_eq!(on_disk(&path).rules.replay_speed_pct, 50);

    drop(rt);
    let rt = open(&path, &store);
    assert_eq!(rt.state.engine.rules.replay_speed_pct, 50);
    let cfg = obs::config(&rt.state, None, "127.0.0.1".into(), 4455, PathBuf::new());
    assert_eq!(cfg.replay_speed_pct, 50, "the next OBS session gets it");
}

#[test]
fn replay_picture_is_saved_and_survives_a_restart() {
    let (_dir, path) = temp();
    let store = Arc::new(MemorySecrets::new());
    let mut rt = open(&path, &store);
    with(&mut rt, |a| a.tab = Tab::Obs);
    assert!(rt.state.obs_form.clean_replay, "camera only by default");
    press(&mut rt, "replay-picture");
    assert!(rt.resolve_popup(Some(crate::obs_clean::PROGRAM)).is_ok());
    rt.frame(1.0 / 60.0);
    assert!(!rt.state.obs_form.clean_replay);
    run(&mut rt, SAVE_GAP_S + 0.2);
    assert!(!on_disk(&path).clean_replay);

    drop(rt);
    let rt = open(&path, &store);
    assert!(!rt.state.obs_form.clean_replay, "restored off");
    let cfg = obs::config(&rt.state, None, "127.0.0.1".into(), 4455, PathBuf::new());
    assert!(!cfg.clean_replay, "the next OBS session gets it");
}
