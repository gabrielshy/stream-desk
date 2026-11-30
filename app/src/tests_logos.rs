//! Sponsor logos (`sponsors.rs`): the PNG checks on tiny images made here, the content-named copy
//! in a temp logo folder, names and logos kept aligned through add, remove and reset, older
//! settings, the `sponsors` message, the Meet setup row and the settings transfer. Logo reads run
//! inline (`Runner::Inline`); nothing touches `%APPDATA%`.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use rune::{FileDialogKind, Runtime};
use serde_json::{Value, json};

use crate::persist::Runner;
use crate::sponsors::{self, MAX_LOGO_BYTES, OPAQUE_WARNING, check_png};
use crate::state::{App, Tab};
use crate::tests::{log_has, on_tab, press, with};

/// A `w` x `h` PNG of `color` with 8-bit samples, every pixel `px` (one sample per channel),
/// optionally with a `tRNS` chunk.
fn png_of(w: u32, h: u32, color: png::ColorType, px: &[u8], trns: Option<&[u8]>, palette: Option<&[u8]>) -> Vec<u8> {
    let mut out = Vec::new();
    {
        let mut enc = png::Encoder::new(&mut out, w, h);
        enc.set_color(color);
        enc.set_depth(png::BitDepth::Eight);
        if let Some(p) = palette {
            enc.set_palette(p.to_vec());
        }
        if let Some(t) = trns {
            enc.set_trns(t.to_vec());
        }
        let mut writer = enc.write_header().unwrap();
        let data: Vec<u8> = (0..w * h).flat_map(|_| px.iter().copied()).collect();
        writer.write_image_data(&data).unwrap();
    }
    out
}

fn rgba(alpha: u8) -> Vec<u8> {
    png_of(3, 2, png::ColorType::Rgba, &[200, 10, 10, alpha], None, None)
}

/// A 2x1 RGBA image: one opaque pixel, one see-through.
fn half_clear() -> Vec<u8> {
    let mut out = Vec::new();
    {
        let mut enc = png::Encoder::new(&mut out, 2, 1);
        enc.set_color(png::ColorType::Rgba);
        enc.set_depth(png::BitDepth::Eight);
        let mut writer = enc.write_header().unwrap();
        writer.write_image_data(&[255, 255, 255, 255, 0, 0, 0, 0]).unwrap();
    }
    out
}

#[test]
fn png_checks_signature_size_and_transparency() {
    // Transparency.
    assert_eq!(check_png(&half_clear()), Ok(true));
    assert_eq!(check_png(&rgba(254)), Ok(true), "partly see-through counts");
    assert_eq!(check_png(&rgba(255)), Ok(false), "an alpha channel with every pixel opaque");
    assert_eq!(check_png(&png_of(2, 2, png::ColorType::Rgb, &[1, 2, 3], None, None)), Ok(false), "no alpha channel");
    assert_eq!(check_png(&png_of(2, 2, png::ColorType::Grayscale, &[9], None, None)), Ok(false));
    assert_eq!(check_png(&png_of(2, 2, png::ColorType::GrayscaleAlpha, &[9, 0], None, None)), Ok(true));
    let palette = [255, 255, 255, 0, 0, 0];
    assert_eq!(check_png(&png_of(2, 2, png::ColorType::Indexed, &[1], Some(&[255, 0]), Some(&palette))), Ok(true), "a palette entry made clear by tRNS");
    assert_eq!(check_png(&png_of(2, 2, png::ColorType::Indexed, &[0], Some(&[255, 0]), Some(&palette))), Ok(false), "tRNS, but no pixel uses the clear entry");
    assert_eq!(check_png(&png_of(2, 2, png::ColorType::Indexed, &[1], None, Some(&palette))), Ok(false));
    assert_eq!(check_png(&png_of(2, 2, png::ColorType::Rgb, &[1, 2, 3], Some(&[0, 1, 0, 2, 0, 3]), None)), Ok(true), "an RGB colour key");

    // Not a PNG, whatever the name: the signature decides.
    for bytes in [&b"\xff\xd8\xff\xe0 a jpeg"[..], b"GIF89a", b"", b"\x89PNG"] {
        assert!(check_png(bytes).unwrap_err().contains("not a PNG"), "{bytes:?}");
    }
    // Cut short after the signature, or with a broken header.
    let full = half_clear();
    let cut = check_png(&full[..full.len() - 20]).unwrap_err();
    assert!(cut.contains("could not be read"), "{cut}");
    assert!(check_png(&full[..12]).unwrap_err().contains("could not be read"));
    // Too large in bytes, and in pixels on either side.
    let mut big = full.clone();
    big.resize(MAX_LOGO_BYTES as usize + 1, 0);
    assert!(check_png(&big).unwrap_err().contains("larger than 2 MB"));
    let wide = check_png(&png_of(4001, 1, png::ColorType::Grayscale, &[0], None, None)).unwrap_err();
    assert_eq!(wide, "This image is 4001 x 1 pixels. Use one of at most 4000 pixels a side.");
    assert!(check_png(&png_of(1, 4001, png::ColorType::Grayscale, &[0], None, None)).is_err());
    assert_eq!(check_png(&png_of(4000, 1, png::ColorType::Grayscale, &[0], None, None)), Ok(false), "4000 is allowed");
}

#[test]
fn a_logo_is_stored_once_under_its_content_name() {
    let dir = tempfile::tempdir().unwrap();
    let logos = dir.path().join("sponsor-logos");
    let a = dir.path().join("acme.png");
    fs::write(&a, half_clear()).unwrap();
    let first = sponsors::read_logo(&a, &logos).unwrap();
    assert!(first.transparent);
    assert_eq!(first.file, sponsors::logo_file_name(&half_clear()));
    assert_eq!(first.file.len(), 64 + 4);
    assert!(sd_core::contract::sponsor_logo_path(&first.file).is_some(), "a name the server serves");
    assert_eq!(fs::read(logos.join(&first.file)).unwrap(), half_clear());
    // The same image under another name: the same file, stored once.
    let copy = dir.path().join("copy of acme.png");
    fs::write(&copy, half_clear()).unwrap();
    assert_eq!(sponsors::read_logo(&copy, &logos).unwrap(), first);
    // A changed image: a new name; the old file stays.
    fs::write(&a, rgba(255)).unwrap();
    let second = sponsors::read_logo(&a, &logos).unwrap();
    assert_ne!(second.file, first.file);
    assert!(!second.transparent);
    let mut names: Vec<String> = fs::read_dir(&logos).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
    names.sort();
    let mut want = vec![first.file.clone(), second.file.clone()];
    want.sort();
    assert_eq!(names, want, "no part files left");
    // Refused files are not copied.
    let text = dir.path().join("logo.png");
    fs::write(&text, b"not an image at all").unwrap();
    assert!(sponsors::read_logo(&text, &logos).unwrap_err().contains("not a PNG"));
    assert!(sponsors::read_logo(&dir.path().join("missing.png"), &logos).unwrap_err().contains("could not be read"));
    assert_eq!(fs::read_dir(&logos).unwrap().count(), 2);
}

/// The dev pack, a temp logo folder, logo reads inline and the messages captured.
fn with_logos(dir: &Path) -> App {
    let mut app = App::start();
    crate::pack::dev_for_scene(&mut app);
    app.sponsors.runner = Runner::Inline;
    sponsors::set_dir(&mut app, Some(dir.join("sponsor-logos")));
    app.out.captured = Some(RefCell::new(Vec::new()));
    sponsors::sync(&mut app);
    app
}

/// The last `sponsors` message sent (the captured ones are taken).
fn last_sponsors(app: &App) -> Value {
    let log = app.out.captured.as_ref().expect("captured");
    let msgs: Vec<Value> = log.borrow_mut().drain(..).filter_map(|s| serde_json::from_str::<Value>(&s).ok()).filter(|v| v["type"] == "sponsors").collect();
    msgs.last().cloned().unwrap_or(Value::Null)
}

/// Sets row `row`'s logo to `bytes` as if chosen in the dialog; returns the stored file name.
fn choose(app: &mut App, dir: &Path, row: usize, bytes: &[u8]) -> String {
    let file = dir.join(format!("chosen-{row}.png"));
    fs::write(&file, bytes).unwrap();
    sponsors::choose_from(app, row, file);
    sponsors::poll(app, 0.0);
    app.sponsors.logo(row).expect("logo set").to_string()
}

fn path(file: &str) -> Value {
    Value::from(format!("/sponsor-logo/{file}"))
}

#[test]
fn names_and_logos_stay_aligned_through_add_remove_and_reset() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = with_logos(dir.path());
    assert_eq!(sponsors::message(&app), r#"{"logos":[null,null,null],"names":["Title Sponsor","Equipment Partner","Local Sponsor"],"type":"sponsors"}"#);
    let acme = choose(&mut app, dir.path(), 1, &half_clear());
    assert_eq!(last_sponsors(&app), json!({"type": "sponsors", "names": ["Title Sponsor", "Equipment Partner", "Local Sponsor"], "logos": [null, path(&acme), null]}));
    assert!(log_has(&app, "Logo set for Equipment Partner."));
    // Saved for the pack, beside the names.
    assert_eq!(app.sponsors.saved_logos["stream-desk-demo"], [None, Some(acme.clone()), None]);
    // Removing the row above moves the logo with its name.
    sponsors::remove_row(&mut app, 0);
    assert_eq!(last_sponsors(&app), json!({"type": "sponsors", "names": ["Equipment Partner", "Local Sponsor"], "logos": [path(&acme), null]}));
    // An added row has no logo; one chosen for it before its name is typed waits for the name.
    sponsors::add_row(&mut app);
    let bolt = choose(&mut app, dir.path(), 2, &png_of(1, 1, png::ColorType::Rgba, &[1, 2, 3, 10], None, None));
    assert_eq!(last_sponsors(&app)["names"], json!(["Equipment Partner", "Local Sponsor"]));
    assert_eq!(app.sponsors.saved_logos["stream-desk-demo"], [Some(acme.clone()), None], "no name: not saved");
    app.sponsors.rows[2].replace_text("Bolt Chalk");
    sponsors::edited(&mut app);
    assert_eq!(last_sponsors(&app)["logos"], json!([path(&acme), null, path(&bolt)]));
    // An empty name in the middle is skipped with its logo.
    app.sponsors.rows[0].replace_text("  ");
    sponsors::edited(&mut app);
    assert_eq!(last_sponsors(&app), json!({"type": "sponsors", "names": ["Local Sponsor", "Bolt Chalk"], "logos": [null, path(&bolt)]}));
    app.sponsors.rows[0].replace_text("Equipment Partner");
    sponsors::edited(&mut app);
    // Clear logo keeps the name.
    sponsors::clear_logo(&mut app, 0);
    assert_eq!(last_sponsors(&app)["logos"], json!([null, null, path(&bolt)]));
    // Reset: the pack's names, no logos, nothing saved.
    sponsors::reset(&mut app);
    assert_eq!(last_sponsors(&app)["logos"], json!([null, null, null]));
    assert!(!app.sponsors.saved_logos.contains_key("stream-desk-demo"));
    assert_eq!(app.sponsors.logos, [None, None, None]);
    // Every message to the overlay carries logos, the full resend too.
    crate::overlay::send_all(&mut app, 0.0);
    assert_eq!(last_sponsors(&app)["logos"], json!([null, null, null]));
}

#[test]
fn an_image_without_transparency_is_taken_with_a_warning() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = with_logos(dir.path());
    let file = choose(&mut app, dir.path(), 0, &png_of(4, 4, png::ColorType::Rgb, &[255, 255, 255], None, None));
    assert!(sponsors::opaque(&app, 0));
    assert!(log_has(&app, OPAQUE_WARNING), "the activity line says it");
    assert_eq!(last_sponsors(&app)["logos"][0], path(&file), "still sent");
    let mut rt = on_tab(tall(app), Tab::Setup);
    assert_eq!(crate::tests::element_label(&rt, "sponsor-0-logo-warning").as_deref(), Some(format!("Sponsor 1: {OPAQUE_WARNING}").as_str()));
    assert!(rt.find("sponsor-0-logo-state").is_some());
    assert!(rt.find("sponsor-1-logo-warning").is_none());
    // Clear logo from the row: the warning goes.
    press(&mut rt, "sponsor-0-logo-clear");
    assert!(rt.state.sponsors.logo(0).is_none());
    assert!(rt.find("sponsor-0-logo-warning").is_none());
}

#[test]
fn a_refused_file_says_why_and_leaves_the_row() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = with_logos(dir.path());
    let fake = dir.path().join("logo.png");
    fs::write(&fake, b"\xff\xd8\xff\xe0 renamed jpeg").unwrap();
    sponsors::choose_from(&mut app, 0, fake);
    sponsors::poll(&mut app, 0.0);
    assert!(app.sponsors.logo(0).is_none());
    assert!(log_has(&app, "Logo not set. This file is not a PNG image."));
    let rt = on_tab(tall(app), Tab::Setup);
    assert_eq!(crate::tests::element_label(&rt, "sponsor-logo-problem").as_deref(), Some("Logo not set. This file is not a PNG image. Choose a PNG file."));
}

#[test]
fn the_logo_button_opens_a_png_dialog_and_sets_the_row() {
    let dir = tempfile::tempdir().unwrap();
    let app = with_logos(dir.path());
    let png = dir.path().join("acme.png");
    fs::write(&png, half_clear()).unwrap();
    let mut rt = on_tab(tall(app), Tab::Setup);
    assert!(rt.find("sponsor-0-logo-state").is_none(), "no logo, no state text");
    press(&mut rt, "sponsor-1-logo");
    let (kind, _) = rt.file_dialog().expect("Logo... opens a file dialog");
    assert_eq!(kind, FileDialogKind::Open);
    rt.resolve_file_dialog(Some(png)).expect("dialog answered");
    rt.frame(0.05);
    rt.frame(0.05);
    assert_eq!(rt.state.sponsors.logo(1).map(String::from), Some(sponsors::logo_file_name(&half_clear())));
    let state = rt.elements().into_iter().find(|e| !e.exiting && e.key.as_deref() == Some("sponsor-1-logo-state")).and_then(|e| e.text);
    assert_eq!(state.as_deref(), Some("Logo set"));
    assert!(rt.find("sponsor-1-logo-clear").is_some());
    assert!(rt.find("sponsor-1-logo").is_none(), "Clear logo takes the button's place");
}

#[test]
fn without_a_logo_folder_the_button_is_off() {
    let mut app = App::start();
    crate::pack::dev_for_scene(&mut app);
    let mut rt = on_tab(tall(app), Tab::Setup);
    press(&mut rt, "sponsor-0-logo");
    assert!(rt.file_dialog().is_none());
}

#[test]
fn older_settings_have_no_logos_and_a_missing_file_is_no_logo() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = with_logos(dir.path());
    // Names only, as an older settings file has them.
    let names = BTreeMap::from([("stream-desk-demo".to_string(), vec!["Plate Shop".to_string(), "Chalk Co".into()])]);
    sponsors::loaded(&mut app, names.clone(), BTreeMap::new());
    sponsors::sync(&mut app);
    assert_eq!(sponsors::message(&app), r#"{"logos":[null,null],"names":["Plate Shop","Chalk Co"],"type":"sponsors"}"#);
    // Logos saved for files this computer does not have: none shown or sent.
    let mut app = with_logos(dir.path());
    let logos = BTreeMap::from([("stream-desk-demo".to_string(), vec![None, Some("0a1b2c.png".to_string())])]);
    sponsors::loaded(&mut app, names.clone(), logos.clone());
    sponsors::sync(&mut app);
    assert_eq!(app.sponsors.logos, [None, None]);
    assert_eq!(serde_json::from_str::<Value>(&sponsors::message(&app)).unwrap()["logos"], json!([null, null]));
    // The file present when the folder is listed: shown and sent.
    fs::create_dir_all(dir.path().join("sponsor-logos")).unwrap();
    fs::write(dir.path().join("sponsor-logos").join("0a1b2c.png"), half_clear()).unwrap();
    let mut app = with_logos(dir.path());
    sponsors::loaded(&mut app, names, logos);
    sponsors::sync(&mut app);
    assert_eq!(app.sponsors.logos, [None, Some("0a1b2c.png".to_string())]);
    assert_eq!(serde_json::from_str::<Value>(&sponsors::message(&app)).unwrap()["logos"], json!([null, "/sponsor-logo/0a1b2c.png"]));
}

fn tall(app: App) -> Runtime<App> {
    let mut rt = Runtime::new(app, crate::ui::view, (1440.0, 2600.0), rune::Env { system_dark: true, scale: 1.0 });
    rt.on_key = Some(crate::keys::on_key);
    rt.poll = Some(crate::dispatch::poll);
    rt.frame(0.0);
    rt
}

/// Frames until the settings work answered.
fn settle(rt: &mut Runtime<App>) {
    for _ in 0..400 {
        rt.frame(0.05);
        if !rt.state.transfer.busy() {
            rt.frame(0.05);
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    panic!("the settings work did not finish");
}

#[test]
fn settings_transfer_carries_the_logo_name_and_says_when_the_file_is_missing() {
    let here_dir = tempfile::tempdir().unwrap();
    let there_dir = tempfile::tempdir().unwrap();
    let mut here = with_logos(here_dir.path());
    let acme = choose(&mut here, here_dir.path(), 0, &half_clear());
    let mut here = crate::tests::runtime(here);
    with(&mut here, |a| crate::settings_io::export_to(a, here_dir.path().to_path_buf()));
    settle(&mut here);
    let export: PathBuf = here_dir.path().join(sd_settings::transfer::file_name(&crate::clips::wall_now().0));
    assert!(fs::read_to_string(&export).unwrap().contains(&acme));

    // The other computer has no copy of the image.
    let mut there = crate::tests::runtime(with_logos(there_dir.path()));
    with(&mut there, |a| crate::settings_io::import_from(a, export.clone()));
    settle(&mut there);
    let summary = there.state.transfer.pending.as_ref().map(|p| p.summary.clone()).expect("waiting for Confirm");
    assert!(summary.ends_with("1 sponsor logo is not on this computer; those sponsors show their names until a logo is chosen here."), "{summary}");
    with(&mut there, |a| crate::settings_io::confirm(a, 0.0));
    there.frame(0.05);
    let s = &there.state;
    assert_eq!(s.sponsors.saved_logos, here.state.sponsors.saved_logos, "the reference is kept");
    assert_eq!(s.sponsors.logos[0], None, "but there is no logo here");
    assert_eq!(serde_json::from_str::<Value>(&sponsors::message(s)).unwrap()["logos"][0], Value::Null);

    // A computer that has the file: no note, and the logo is used.
    let mut same = crate::tests::runtime(with_logos(here_dir.path()));
    with(&mut same, |a| crate::settings_io::import_from(a, export.clone()));
    settle(&mut same);
    let summary = same.state.transfer.pending.as_ref().map(|p| p.summary.clone()).expect("waiting for Confirm");
    assert!(!summary.contains("not on this computer"), "{summary}");
    with(&mut same, |a| crate::settings_io::confirm(a, 0.0));
    same.frame(0.05);
    assert_eq!(same.state.sponsors.logo(0), Some(acme.as_str()));
}
