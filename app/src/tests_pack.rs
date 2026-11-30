//! Theme packs (`pack.rs`): the start choice, uploads, the Meet setup texts, the OBS layout and
//! the safe slate in OBS after an upload. Every test uses a temp settings file and a temp
//! themes folder next to it (never `%APPDATA%`), runs the work inline (`Runner::Inline`) and
//! imports the real `stream-desk-demo-theme.zip` from the repo root. The file dialog is
//! answered through Rune's headless dialog (`Runtime::resolve_file_dialog`) and drops through
//! `Runtime::drop_files`; no window, thread or network is involved.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use rune::{FileDialogKind, Runtime};
use sd_obs::{Cmd, SetupReport, Update};
use sd_settings::{MemorySecrets, SettingsFile};

use crate::obs::{self, Sink};
use crate::pack::{Library, Upload};
use crate::persist::{self, Connector, Persist, Runner};
use crate::state::{App, LogClock, Tab};
use crate::tests::{element_label, log_has, on_tab, press, runtime, with};

const DEMO: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../stream-desk-demo-theme.zip");

struct Dirs {
    _tmp: tempfile::TempDir,
    settings: PathBuf,
    themes: PathBuf,
}

fn dirs() -> Dirs {
    let tmp = tempfile::tempdir().expect("temp dir");
    let base = tmp.path().join("Stream Desk");
    Dirs { settings: base.join("settings.json"), themes: base.join("themes"), _tmp: tmp }
}

/// The app as the real window starts it, on temp dirs: settings and the pack choice load inline.
fn app_on(d: &Dirs) -> App {
    let mut app = App::start();
    app.log_clock = LogClock::Fixed("12:43");
    app.persist = Persist::new(Some(SettingsFile::at(&d.settings)), Arc::new(MemorySecrets::new()), Runner::Inline);
    app.persist.connector = Connector::Record { lc: 0, obs: 0 };
    app.packs.library = Library::at(&d.themes);
    app.packs.runner = Runner::Inline;
    persist::start(&mut app);
    app
}

fn frames(rt: &mut Runtime<App>, n: usize) {
    for _ in 0..n {
        rt.frame(0.05);
    }
}

fn text_of(rt: &Runtime<App>, key: &str) -> Option<String> {
    rt.elements().into_iter().find(|e| e.key.as_deref() == Some(key)).and_then(|e| e.text)
}

/// The spoken labels of every list item (the findings are list items).
fn items(rt: &Runtime<App>) -> Vec<String> {
    rt.elements().into_iter().filter(|e| e.role == "listitem").filter_map(|e| e.label).collect()
}

fn active_id(app: &App) -> Option<&str> {
    app.packs.active.as_ref().map(|p| p.manifest.id.as_str())
}

/// Presses the upload button and answers the dialog with `zip`.
fn upload_through_dialog(rt: &mut Runtime<App>, zip: &Path) {
    press(rt, "replace-zip");
    let (kind, options) = rt.file_dialog().expect("the upload button opens a file dialog");
    assert_eq!(kind, FileDialogKind::Open);
    assert_eq!(options.filters, vec![("Theme pack zip".to_string(), vec!["zip".to_string()])]);
    rt.resolve_file_dialog(Some(zip.to_path_buf())).expect("dialog answered");
    frames(rt, 3);
}

fn log_count(app: &App, text: &str) -> usize {
    app.engine.desk.log.iter().filter(|l| l.text.contains(text)).count()
}

// ------------------------------------------------------------------ a tiny zip writer (stored entries)

fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &b in data {
        crc ^= u32::from(b);
        for _ in 0..8 {
            crc = if crc & 1 != 0 { (crc >> 1) ^ 0xEDB8_8320 } else { crc >> 1 };
        }
    }
    !crc
}

/// A zip of uncompressed entries.
fn write_zip(path: &Path, entries: &[(&str, &[u8])]) {
    let (mut out, mut central) = (Vec::new(), Vec::new());
    let le16 = |v: &mut Vec<u8>, n: u16| v.extend_from_slice(&n.to_le_bytes());
    let le32 = |v: &mut Vec<u8>, n: u32| v.extend_from_slice(&n.to_le_bytes());
    for (name, data) in entries {
        let (offset, crc, len, nlen) = (out.len() as u32, crc32(data), data.len() as u32, name.len() as u16);
        le32(&mut out, 0x0403_4b50);
        for n in [20, 0, 0, 0, 0x21] {
            le16(&mut out, n);
        }
        for n in [crc, len, len] {
            le32(&mut out, n);
        }
        le16(&mut out, nlen);
        le16(&mut out, 0);
        out.extend_from_slice(name.as_bytes());
        out.extend_from_slice(data);
        le32(&mut central, 0x0201_4b50);
        for n in [20, 20, 0, 0, 0, 0x21] {
            le16(&mut central, n);
        }
        for n in [crc, len, len] {
            le32(&mut central, n);
        }
        for n in [nlen, 0, 0, 0, 0] {
            le16(&mut central, n);
        }
        le32(&mut central, 0);
        le32(&mut central, offset);
        central.extend_from_slice(name.as_bytes());
    }
    let (cd_at, cd_len, count) = (out.len() as u32, central.len() as u32, entries.len() as u16);
    out.extend_from_slice(&central);
    le32(&mut out, 0x0605_4b50);
    for n in [0, 0, count, count] {
        le16(&mut out, n);
    }
    le32(&mut out, cd_len);
    le32(&mut out, cd_at);
    le16(&mut out, 0);
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).expect("zip folder");
    }
    std::fs::write(path, out).expect("zip written");
}

/// The 24 header bytes `sd_theme` reads of a PNG: the signature and an IHDR of `w` x `h`.
fn png_header(w: u32, h: u32) -> Vec<u8> {
    let mut v = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0, 0, 0, 13];
    v.extend_from_slice(b"IHDR");
    v.extend_from_slice(&w.to_be_bytes());
    v.extend_from_slice(&h.to_be_bytes());
    v.extend_from_slice(&[8, 6, 0, 0, 0]);
    v
}

// ------------------------------------------------------------------ tests

#[test]
fn importing_the_zip_makes_it_active_saves_theme_id_and_a_restart_starts_with_it() {
    let d = dirs();
    let mut rt = on_tab(runtime(app_on(&d)), Tab::Setup);
    assert!(rt.state.packs.chosen, "the start choice landed with the settings");
    assert_eq!(active_id(&rt.state), None);
    assert_eq!(element_label(&rt, "replace-zip").as_deref(), Some("Upload theme zip"));

    upload_through_dialog(&mut rt, Path::new(DEMO));
    let a = &rt.state;
    assert_eq!(active_id(a), Some("stream-desk-demo"));
    let p = a.packs.active.as_ref().expect("active");
    assert!(p.installed);
    assert_eq!(p.dir, std::path::absolute(d.themes.join("stream-desk-demo")).unwrap());
    assert!(p.slate_path().is_file(), "the slate is the installed pack's own: {}", p.slate_path().display());
    assert_eq!(a.packs.upload, Upload::Idle);
    assert!(log_has(a, "Theme pack Demo meet loaded."));
    assert_eq!(log_count(a, "Theme pack Demo meet loaded."), 1);

    // The manifest-driven texts.
    assert_eq!(text_of(&rt, "pack-name").as_deref(), Some("Demo meet"));
    // The demo pack names no host, venue or date, so the line leaves all three out (a pack that
    // names them: `a_packs_replay_windows_and_size_reach_the_obs_config`).
    assert_eq!(text_of(&rt, "pack-meet").as_deref(), Some(""));
    assert_eq!(element_label(&rt, "replace-zip").as_deref(), Some("Replace zip"));
    let shown = items(&rt);
    let report = &rt.state.packs.active.as_ref().unwrap().report;
    assert!(!report.findings.is_empty());
    for f in &report.findings {
        let spoken = match f.level {
            sd_theme::Level::Ok => format!("Passed: {}", f.text),
            sd_theme::Level::Warning => format!("Warning: {}", f.text),
            sd_theme::Level::Error => format!("Error: {}", f.text),
        };
        assert!(shown.contains(&spoken), "{spoken:?} not shown in {shown:?}");
    }
    assert!(shown.iter().any(|s| s.starts_with("Warning: Sponsor names are placeholders")), "{shown:?}");
    assert!(rt.elements().iter().any(|e| e.text.as_deref() == Some("Leaderboard")), "the pack's scenes by label");

    // `theme_id` is saved through the settings debounce.
    frames(&mut rt, 40);
    assert_eq!(SettingsFile::at(&d.settings).load().settings.theme_id.as_deref(), Some("stream-desk-demo"));

    // A second app on the same folders starts with it.
    drop(rt);
    let rt = on_tab(runtime(app_on(&d)), Tab::Setup);
    assert_eq!(active_id(&rt.state), Some("stream-desk-demo"));
    assert!(rt.state.packs.active.as_ref().unwrap().installed);
    assert_eq!(text_of(&rt, "pack-name").as_deref(), Some("Demo meet"));
}

#[test]
fn a_zip_dropped_on_the_window_is_imported_too() {
    let d = dirs();
    let mut rt = runtime(app_on(&d));
    // On the Live desk, nowhere near the Theme pack section: the root takes the drop.
    rt.drop_files(vec![PathBuf::from(DEMO)], Some((700.0, 450.0)));
    frames(&mut rt, 3);
    assert_eq!(active_id(&rt.state), Some("stream-desk-demo"));
    // A file that is not a .zip is not taken.
    let txt = d.themes.parent().unwrap().join("notes.txt");
    std::fs::write(&txt, "hello").unwrap();
    rt.drop_files(vec![txt], Some((700.0, 450.0)));
    frames(&mut rt, 3);
    assert_eq!(rt.state.packs.upload, Upload::Idle);
}

#[test]
fn a_rejected_zip_leaves_the_active_pack_and_shows_its_errors_in_red() {
    let d = dirs();
    let mut rt = on_tab(runtime(app_on(&d)), Tab::Setup);
    with(&mut rt, |a| crate::pack::upload(a, PathBuf::from(DEMO)));
    frames(&mut rt, 2);
    assert_eq!(active_id(&rt.state), Some("stream-desk-demo"));
    let before_dir = rt.state.packs.active.as_ref().unwrap().dir.clone();
    frames(&mut rt, 40);

    // A pack whose overlay and slate are missing.
    let bad = d.themes.parent().unwrap().join("bad-theme.zip");
    let theme = br#"{"format":"streamdesk-theme","formatVersion":1,"dataContract":1,"id":"bad-pack","name":"Bad Pack",
        "overlay":"overlay/index.html","safeSlate":"assets/safe-slate.png","scenes":["live"]}"#;
    write_zip(&bad, &[("bad-pack/theme.json", theme)]);
    upload_through_dialog(&mut rt, &bad);
    let a = &rt.state;
    assert_eq!(active_id(a), Some("stream-desk-demo"), "the active pack is untouched");
    assert_eq!(a.packs.active.as_ref().unwrap().dir, before_dir);
    let Upload::Rejected { zip, errors } = &a.packs.upload else { panic!("rejected: {:?}", a.packs.upload) };
    assert_eq!(zip, "bad-theme.zip");
    assert!(errors.iter().all(|f| f.level == sd_theme::Level::Error));
    assert!(errors.iter().any(|f| f.text.contains("overlay/index.html")), "{errors:?}");
    assert!(errors.iter().any(|f| f.text.contains("safe slate")), "{errors:?}");
    assert_eq!(log_count(a, "Theme pack bad-theme.zip was not loaded"), 1, "one log line");
    let shown = items(&rt);
    for f in errors {
        assert!(shown.contains(&format!("Error: {}", f.text)), "{shown:?}");
    }
    assert!(element_label(&rt, "pack-rejected").is_some_and(|l| l.contains("still the one in use")));
    assert!(!d.themes.join("bad-pack").exists(), "nothing was installed");
    assert_eq!(sd_theme::list(&d.themes).len(), 1);

    // Not a zip at all.
    let junk = d.themes.parent().unwrap().join("junk.zip");
    std::fs::write(&junk, "not a zip").unwrap();
    upload_through_dialog(&mut rt, &junk);
    let Upload::Rejected { errors, .. } = &rt.state.packs.upload else { panic!("rejected") };
    assert!(errors[0].text.starts_with("The zip file cannot be read"), "{errors:?}");
    assert_eq!(active_id(&rt.state), Some("stream-desk-demo"));

    // `theme_id` stays the good pack's.
    frames(&mut rt, 40);
    assert_eq!(SettingsFile::at(&d.settings).load().settings.theme_id.as_deref(), Some("stream-desk-demo"));
}

#[test]
fn with_no_pack_at_all_the_app_says_so_and_nothing_breaks() {
    let d = dirs();
    let mut rt = on_tab(runtime(app_on(&d)), Tab::Setup);
    assert!(rt.state.packs.chosen && rt.state.packs.active.is_none());
    assert_eq!(text_of(&rt, "pack-none").as_deref(), Some("No theme pack yet. Upload the meet's zip."));
    assert!(log_has(&rt.state, "No theme pack yet. Upload the meet's zip."));
    assert!(rt.find("pack-checks").is_none() && rt.find("pack-folder").is_none());
    // Every tab and Panic render without a pack; OBS would get no slate file.
    for t in Tab::ALL {
        with(&mut rt, |a| a.tab = t);
    }
    with(&mut rt, |a| a.tab = Tab::Live);
    press(&mut rt, "panic");
    assert!(rt.state.engine.desk.panic.is_on());
    let cfg = obs::config(&rt.state, rt.state.packs.active.as_ref(), "127.0.0.1".into(), 4455, PathBuf::new());
    assert_eq!(cfg.overlay_size, sd_obs::OVERLAY_SIZE);
}

#[test]
fn a_packs_replay_windows_and_size_reach_the_obs_config() {
    let d = dirs();
    let mut rt = runtime(app_on(&d));
    let zip = d.themes.parent().unwrap().join("wide.zip");
    let theme = br#"{"format":"streamdesk-theme","id":"wide-meet","name":"Wide Meet","overlay":"overlay/index.html",
        "meet":{"host":"Riverside Barbell Club","venue":"Riverside Arena","date":"2026-12-19"},
        "resolution":[2560,1440],"safeSlate":"assets/safe-slate.png","scenes":["live","replay"],
        "replay":{"clipWindow":[10,20,1600,900],"cameraWindow":[1700,20,800,450]}}"#;
    let slate = png_header(2560, 1440);
    write_zip(&zip, &[("theme.json", theme), ("overlay/index.html", b"<html></html>"), ("assets/safe-slate.png", &slate)]);
    with(&mut rt, |a| crate::pack::upload(a, zip.clone()));
    frames(&mut rt, 2);
    assert_eq!(active_id(&rt.state), Some("wide-meet"), "{:?}", rt.state.packs.upload);
    let a = &rt.state;
    let p = a.packs.active.as_ref().unwrap();
    assert_eq!(p.meet_line(), "Riverside Barbell Club, Riverside Arena, December 19, 2026");
    let cfg = obs::config(a, Some(p), "127.0.0.1".into(), 4455, p.slate_path());
    assert_eq!(cfg.overlay_size, (2560, 1440));
    assert_eq!(cfg.clip_window, sd_obs::Rect::new(10.0, 20.0, 1600.0, 900.0));
    assert_eq!(cfg.camera_window, sd_obs::Rect::new(1700.0, 20.0, 800.0, 450.0));
    assert!(cfg.safe_slate.ends_with(Path::new("wide-meet").join("assets").join("safe-slate.png")), "{}", cfg.safe_slate.display());
}

fn obs_session(app: &mut App) {
    app.obs_form.password.replace_text("not-the-real-one");
    obs::begin(app, Sink::recorder(), "127.0.0.1:4455".into());
    obs::handle_update(app, Update::Status(sd_obs::Status::Connected { obs_version: "31.0.2".into() }), 0.0);
}

fn sent(app: &App) -> Vec<Cmd> {
    app.out.real.as_ref().map(|r| r.sink.sent().to_vec()).unwrap_or_default()
}

fn reconnects(app: &App) -> u32 {
    match app.out.real.as_ref().map(|r| &r.sink) {
        Some(Sink::Record { reconnects, .. }) => *reconnects,
        _ => 0,
    }
}

const STALE: &str = "OBS still has the previous pack's safe slate. Connect OBS and press Set up OBS for me.";

#[test]
fn an_import_with_obs_connected_restarts_the_session_and_runs_setup_by_itself() {
    let d = dirs();
    let mut rt = on_tab(runtime(app_on(&d)), Tab::Setup);
    with(&mut rt, obs_session);
    assert!(!sent(&rt.state).contains(&Cmd::SetupScenes));
    with(&mut rt, |a| crate::pack::upload(a, PathBuf::from(DEMO)));
    frames(&mut rt, 2);
    let a = &rt.state;
    assert_eq!(reconnects(a), 1, "the session restarts with the new slate and layout");
    assert_eq!(sent(a).iter().filter(|c| **c == Cmd::SetupScenes).count(), 1, "{:?}", sent(a));
    assert!(a.packs.obs_slate_stale);
    assert_eq!(element_label(&rt, "obs-slate-stale").as_deref(), Some("Updating the safe slate in OBS."));

    let report = SetupReport { existing_scenes: vec!["SD Safe".into()], notes: vec!["SD Safe Slate now shows the theme pack's safe slate (x)".into()], ..SetupReport::default() };
    with(&mut rt, |a| obs::handle_update(a, Update::SetupDone(report), 0.0));
    assert!(log_has(&rt.state, "Safe slate in OBS updated for Demo meet."));
    assert!(!rt.state.packs.obs_slate_stale);
    assert!(rt.find("obs-slate-stale").is_none());
}

#[test]
fn an_import_without_obs_shows_the_amber_line_until_setup_has_run() {
    let d = dirs();
    let mut rt = on_tab(runtime(app_on(&d)), Tab::Setup);
    with(&mut rt, |a| crate::pack::upload(a, PathBuf::from(DEMO)));
    frames(&mut rt, 2);
    assert_eq!(element_label(&rt, "obs-slate-stale").as_deref(), Some(STALE), "on Meet setup");
    let mut rt = on_tab(rt, Tab::Obs);
    assert_eq!(element_label(&rt, "obs-slate-stale").as_deref(), Some(STALE), "on the OBS tab");

    // Connecting is not enough: setup has not run with the new pack yet.
    with(&mut rt, obs_session);
    assert_eq!(element_label(&rt, "obs-slate-stale").as_deref(), Some(STALE));
    assert!(!sent(&rt.state).contains(&Cmd::SetupScenes), "no setup without the operator asking");
    press(&mut rt, "obs-setup");
    assert!(sent(&rt.state).contains(&Cmd::SetupScenes));
    with(&mut rt, |a| obs::handle_update(a, Update::SetupDone(SetupReport::default()), 0.0));
    assert!(rt.find("obs-slate-stale").is_none());
    assert!(log_has(&rt.state, "Safe slate in OBS updated for Demo meet."));
}

#[test]
fn the_start_choice_prefers_theme_id_then_the_first_passing_pack() {
    let d = dirs();
    // Two installed packs: the zip's, and a hand-made one sorted before it.
    let zip = d.themes.parent().unwrap().join("aaa.zip");
    std::fs::create_dir_all(&d.themes).unwrap();
    let theme = br#"{"format":"streamdesk-theme","id":"aaa-meet","name":"AAA Meet","overlay":"overlay/index.html","safeSlate":"s.png"}"#;
    let slate = png_header(1920, 1080);
    write_zip(&zip, &[("theme.json", theme), ("overlay/index.html", b"<html></html>"), ("s.png", &slate)]);
    let lib = Library::at(&d.themes);
    sd_theme::import_zip(&zip, &d.themes).expect("aaa installs");
    sd_theme::import_zip(Path::new(DEMO), &d.themes).expect("demo installs");
    let id = |l: Option<crate::pack::Loaded>| l.map(|l| l.pack.manifest.id);
    assert_eq!(id(crate::pack::choose(&lib, Some("stream-desk-demo"))).as_deref(), Some("stream-desk-demo"));
    assert_eq!(id(crate::pack::choose(&lib, None)).as_deref(), Some("aaa-meet"), "the first that passes");
    assert_eq!(id(crate::pack::choose(&lib, Some("gone"))).as_deref(), Some("aaa-meet"), "a missing theme_id falls back");
    assert_eq!(id(crate::pack::choose(&lib, Some("../aaa-meet"))).as_deref(), Some("aaa-meet"), "never a path");
    // An empty library, with and without the dev copy.
    let empty = Library::at(&d.themes.join("none"));
    assert!(crate::pack::choose(&empty, None).is_none());
    let dev = Library { dev_fallback: true, ..empty };
    let l = crate::pack::choose(&dev, None).expect("the dev copy");
    assert!(!l.pack.installed);
}

#[test]
fn an_upload_with_obs_connected_reloads_the_overlay_last_after_setup() {
    let d = dirs();
    let mut rt = on_tab(runtime(app_on(&d)), Tab::Setup);
    with(&mut rt, obs_session);
    with(&mut rt, |a| crate::pack::upload(a, PathBuf::from(DEMO)));
    frames(&mut rt, 2);
    assert!(!sent(&rt.state).contains(&Cmd::RefreshOverlay), "not while setup may still create or change SD Overlay");
    with(&mut rt, |a| obs::handle_update(a, Update::SetupDone(SetupReport::default()), 0.0));
    let s = sent(&rt.state);
    let setup = s.iter().position(|c| *c == Cmd::SetupScenes).expect("setup sent");
    assert_eq!(s.last(), Some(&Cmd::RefreshOverlay), "{s:?}");
    assert!(setup < s.len() - 1);
    assert_eq!(s.iter().filter(|c| **c == Cmd::RefreshOverlay).count(), 1);
    assert!(log_has(&rt.state, "Overlay reloaded in OBS."));
    assert!(!rt.state.packs.refresh_pending);
}

#[test]
fn an_upload_without_obs_reloads_the_overlay_on_the_next_connect() {
    let d = dirs();
    let mut rt = on_tab(runtime(app_on(&d)), Tab::Setup);
    with(&mut rt, |a| crate::pack::upload(a, PathBuf::from(DEMO)));
    frames(&mut rt, 2);
    assert!(rt.state.packs.refresh_pending);
    assert!(!log_has(&rt.state, "Overlay reloaded in OBS."));
    with(&mut rt, obs_session);
    assert_eq!(sent(&rt.state).iter().filter(|c| **c == Cmd::RefreshOverlay).count(), 1, "{:?}", sent(&rt.state));
    assert!(log_has(&rt.state, "Overlay reloaded in OBS."));
    // Once: a later reconnect does not send it again.
    with(&mut rt, |a| obs::handle_update(a, Update::Status(sd_obs::Status::Reconnecting), 0.0));
    with(&mut rt, |a| obs::handle_update(a, Update::Status(sd_obs::Status::Connected { obs_version: "31.0.2".into() }), 0.0));
    assert_eq!(sent(&rt.state).iter().filter(|c| **c == Cmd::RefreshOverlay).count(), 1);
    // Set up OBS for me reloads it too, after setup finished.
    let mut rt = on_tab(rt, Tab::Obs);
    press(&mut rt, "obs-setup");
    assert_eq!(sent(&rt.state).last(), Some(&Cmd::SetupScenes));
    with(&mut rt, |a| obs::handle_update(a, Update::SetupDone(SetupReport::default()), 0.0));
    assert_eq!(sent(&rt.state).last(), Some(&Cmd::RefreshOverlay));
}

#[test]
fn a_successful_upload_shows_a_confirmation_that_survives_switching_tabs() {
    let d = dirs();
    let mut rt = on_tab(runtime(app_on(&d)), Tab::Setup);
    assert!(rt.find("pack-loaded").is_none(), "nothing before an upload");
    upload_through_dialog(&mut rt, Path::new(DEMO));
    const LINE: &str = "Loaded stream-desk-demo-theme.zip at 12:43.";
    assert_eq!(element_label(&rt, "pack-loaded").as_deref(), Some(LINE));
    assert!(log_has(&rt.state, "Theme pack Demo meet loaded."));
    let files = text_of(&rt, "pack-files").expect("file count shown");
    let n = rt.state.packs.active.as_ref().unwrap().files;
    assert!(n > 1 && files == format!("{n} files"), "{files}");
    assert!(text_of(&rt, "pack-folder").is_some_and(|f| f.ends_with("stream-desk-demo")));
    let rt = on_tab(rt, Tab::Obs);
    assert!(rt.find("pack-loaded").is_none(), "only on Meet setup");
    let mut rt = on_tab(rt, Tab::Setup);
    assert_eq!(element_label(&rt, "pack-loaded").as_deref(), Some(LINE), "still there after switching tabs");
    // A rejected upload replaces it with its own errors.
    let junk = d.themes.parent().unwrap().join("junk.zip");
    std::fs::write(&junk, "not a zip").unwrap();
    upload_through_dialog(&mut rt, &junk);
    assert!(rt.find("pack-loaded").is_none());
}
