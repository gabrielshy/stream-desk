use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use sd_theme::{check_dir, import_zip, import_zip_with, list, remove, Error, ImportOptions, Level, Manifest, Rect};
use tempfile::TempDir;
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipWriter};

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn png(w: u32, h: u32) -> Vec<u8> {
    let mut v = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0, 0, 0, 13, b'I', b'H', b'D', b'R'];
    v.extend(w.to_be_bytes());
    v.extend(h.to_be_bytes());
    v.extend([8, 6, 0, 0, 0, 0, 0, 0, 0]);
    v
}

fn manifest(id: &str, name: &str) -> String {
    format!(
        r#"{{"format":"streamdesk-theme","formatVersion":1,"dataContract":1,"id":"{id}","name":"{name}",
        "overlay":"overlay/index.html","resolution":[1920,1080],"scenes":["live","replay"],
        "safeSlate":"assets/safe-slate.png","assets":{{"logo":"assets/logo.png"}},
        "sponsors":[{{"name":"Title","placeholder":true}}],"future":{{"x":1}}}}"#
    )
}

/// A valid pack's files, with `theme.json` replaced by `json`.
fn files(json: &str, slate: Vec<u8>, overlay: bool) -> Vec<(String, Vec<u8>)> {
    let mut f = vec![("theme.json".to_string(), json.as_bytes().to_vec()), ("assets/safe-slate.png".into(), slate)];
    f.push(("assets/logo.png".into(), png(10, 10)));
    if overlay {
        f.push(("overlay/index.html".into(), b"<html></html>".to_vec()));
    }
    f
}

fn good(id: &str, name: &str) -> Vec<(String, Vec<u8>)> {
    files(&manifest(id, name), png(1920, 1080), true)
}

fn zip_of(entries: &[(String, Vec<u8>)]) -> Vec<u8> {
    let mut w = ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let opts = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
    for (name, data) in entries {
        w.start_file(name.as_str(), opts).expect("start");
        w.write_all(data).expect("write");
    }
    w.finish().expect("finish").into_inner()
}

struct Env {
    _tmp: TempDir,
    root: PathBuf,
    lib: PathBuf,
}

fn env() -> Env {
    let tmp = tempfile::tempdir().expect("tempdir");
    let root = tmp.path().to_path_buf();
    let lib = root.join("themes");
    Env { _tmp: tmp, root, lib }
}

impl Env {
    fn zip(&self, name: &str, entries: &[(String, Vec<u8>)]) -> PathBuf {
        let p = self.root.join(name);
        fs::write(&p, zip_of(entries)).expect("write zip");
        p
    }
    fn lib_entries(&self) -> Vec<String> {
        match fs::read_dir(&self.lib) {
            Ok(r) => r.map(|e| e.expect("entry").file_name().to_string_lossy().into_owned()).collect(),
            Err(_) => Vec::new(),
        }
    }
    /// Nothing but the library folder and the zips this test made.
    fn nothing_outside(&self) {
        for e in fs::read_dir(&self.root).expect("root") {
            let name = e.expect("entry").file_name().to_string_lossy().into_owned();
            assert!(name == "themes" || name.ends_with(".zip"), "unexpected {name} outside the library");
        }
    }
}

fn texts(r: &sd_theme::Report, level: Level) -> Vec<String> {
    r.findings.iter().filter(|f| f.level == level).map(|f| f.text.clone()).collect()
}

#[test]
fn demo_pack_zip_imports() {
    // The repo's development pack, zipped: no logo by design.
    let e = env();
    let imp = import_zip(&repo().join("stream-desk-demo-theme.zip"), &e.lib).expect("import");
    assert_eq!((imp.id.as_str(), imp.name.as_str()), ("stream-desk-demo", "Demo meet"));
    assert!(!imp.replaced);
    assert!(!imp.report.has_errors(), "{:?}", imp.report);
    let warnings = texts(&imp.report, Level::Warning);
    println!("demo pack warnings: {warnings:?}");
    assert!(warnings.contains(&"The pack has no logo.".to_string()), "{warnings:?}");
    assert!(warnings.iter().any(|t| t.contains("Sponsor names are placeholders")), "{warnings:?}");
    for f in ["theme.json", "overlay/index.html", "assets/safe-slate.png"] {
        assert!(imp.dir.join(f).is_file(), "{f}");
    }
    assert_eq!(e.lib_entries(), ["stream-desk-demo"]);
}

#[test]
fn real_pack_folder_passes_check() {
    let r = check_dir(&repo().join("theme-packs/demo"));
    assert!(r.passes(), "{:?}", r.findings);
    let ok = texts(&r, Level::Ok);
    assert!(ok.contains(&"theme.json is valid, data contract 1".to_string()));
    assert!(ok.contains(&"9 scenes found".to_string()));
    assert!(ok.contains(&"Safe slate is 1920 x 1080".to_string()));
    let m = r.manifest.expect("manifest");
    assert_eq!((m.id.as_str(), m.name.as_str()), ("stream-desk-demo", "Demo meet"));
    assert_eq!(m.meet, sd_theme::Meet::default(), "the demo pack names no host, venue, date or sanction");
    assert_eq!(m.replay.clip_window, Rect { x: 0.0, y: 0.0, w: 1920.0, h: 1080.0 });
    assert_eq!(m.replay.camera_window, Rect { x: 1344.0, y: 54.0, w: 480.0, h: 270.0 });
    assert_eq!(m.fonts[1].family, "Inter");
}

#[test]
fn manifest_windows_and_tolerance() {
    let m = Manifest::parse(r#"{"replay":{"clipWindow":[1,2,3,4],"cameraWindow":[1,2,0,4]},"unknown":true}"#).expect("parse");
    assert_eq!(m.replay.clip_window, Rect { x: 1.0, y: 2.0, w: 3.0, h: 4.0 });
    assert_eq!(m.replay.camera_window, Rect::DEFAULT_CAMERA);
    assert_eq!(m.resolution, [1920, 1080]);
}

/// `theme.json` of the demo pack, read straight from the zip (nothing written).
fn demo_theme_json() -> String {
    let file = fs::File::open(repo().join("stream-desk-demo-theme.zip")).expect("demo zip");
    let mut zip = zip::ZipArchive::new(file).expect("zip");
    let mut entry = zip.by_name("stream-desk-demo/theme.json").expect("theme.json");
    let mut text = String::new();
    std::io::Read::read_to_string(&mut entry, &mut text).expect("read");
    text
}

#[test]
fn the_demo_pack_declares_a_wipe_and_an_emblem_is_read() {
    let text = demo_theme_json();
    let m = Manifest::parse(&text).expect("parse");
    // The pack's timings are retuned from export to export: a usable wipe, whatever its numbers.
    let w = m.wipe().expect("a valid wipe");
    assert_eq!(m.transitions.wipe, Some(w));
    for v in [w.cover_ms, w.reveal_ms] {
        assert!((1..=sd_theme::WIPE_MAX_MS).contains(&v), "{w:?}");
    }
    assert!(w.problem().is_none(), "{w:?}");
    // The demo pack carries no emblem; a pack that declares one has it read.
    assert_eq!(m.assets.emblem, None);
    let with_emblem = Manifest::parse(r#"{"assets":{"emblem":"assets/emblem.png"}}"#).expect("parse");
    assert_eq!(with_emblem.assets.emblem.as_deref(), Some("assets/emblem.png"));
    // Checked as a pack (with the test's own slate, logo and overlay): one OK line, no error.
    let e = env();
    let dir = e.root.join("demo");
    for (name, data) in files(&text, png(1920, 1080), true) {
        let p = dir.join(&name);
        fs::create_dir_all(p.parent().expect("parent")).expect("dir");
        fs::write(p, data).expect("write");
    }
    let r = check_dir(&dir);
    assert!(r.passes(), "{:?}", r.findings);
    assert!(texts(&r, Level::Ok).contains(&"Wipe transition declared".to_string()), "{:?}", r.findings);
}

#[test]
fn a_manifest_without_transitions_has_no_wipe() {
    let m = Manifest::parse(&manifest("plain", "Plain")).expect("parse");
    assert_eq!(m.transitions.wipe, None);
    assert_eq!(m.wipe(), None);
    let e = env();
    let z = e.zip("plain.zip", &good("plain", "Plain"));
    let imp = import_zip(&z, &e.lib).expect("import");
    assert!(!imp.report.findings.iter().any(|f| f.text.contains("Wipe")), "{:?}", imp.report.findings);
    // `transitions` present but no wipe in it: still none.
    assert_eq!(Manifest::parse(r#"{"transitions":{}}"#).expect("parse").wipe(), None);
}

#[test]
fn nonsensical_wipe_values_are_rejected() {
    let with = |wipe: &str| manifest("w", "W").replacen("\"future\"", &format!("\"transitions\":{{\"wipe\":{wipe}}},\"future\""), 1);
    let e = env();
    for (i, (wipe, why)) in [
        (r#"{"coverMs":0,"revealMs":450,"maxHoldMs":3000}"#, "coverMs is 0"),
        (r#"{"coverMs":450,"revealMs":2001,"maxHoldMs":3000}"#, "revealMs is 2001"),
        (r#"{"coverMs":450,"revealMs":450,"maxHoldMs":949}"#, "maxHoldMs is 949"),
        (r#"{"coverMs":450}"#, "revealMs is 0"),
    ]
    .iter()
    .enumerate()
    {
        let z = e.zip(&format!("w{i}.zip"), &files(&with(wipe), png(1920, 1080), true));
        let err = import_zip(&z, &e.lib).expect_err("rejected");
        let Error::Rejected(report) = err else { panic!("{err:?}") };
        assert!(report.errors().any(|f| f.text.contains(why)), "{why}: {:?}", report.findings);
        assert_eq!(Manifest::parse(&with(wipe)).expect("parse").wipe(), None);
    }
    // The smallest hold that is accepted: coverMs plus 500.
    let ok = with(r#"{"coverMs":2000,"revealMs":1,"maxHoldMs":2500}"#);
    assert!(Manifest::parse(&ok).expect("parse").wipe().is_some());
}

#[test]
fn a_replay_exit_is_read_next_to_the_wipe_and_missing_means_none() {
    let with = |t: &str| manifest("x", "X").replacen("\"future\"", &format!("\"transitions\":{t},\"future\""), 1);
    let both = with(r#"{"wipe":{"coverMs":450,"revealMs":450,"maxHoldMs":3000},"replayExit":{"clearMs":200,"growMs":700,"fadeInMs":1200,"maxWaitMs":3000}}"#);
    let m = Manifest::parse(&both).expect("parse");
    let r = sd_theme::ReplayExit { clear_ms: 200, grow_ms: 700, fade_in_ms: 1200, max_wait_ms: 3000, frame: None };
    assert_eq!(m.replay_exit(), Some(r));
    assert!(m.wipe().is_some(), "the wipe still reads");
    let e = env();
    let z = e.zip("x.zip", &files(&both, png(1920, 1080), true));
    let imp = import_zip(&z, &e.lib).expect("import");
    assert!(texts(&imp.report, Level::Ok).contains(&"Replay exit declared".to_string()), "{:?}", imp.report.findings);
    // Absent: none, and nothing said about it.
    assert_eq!(Manifest::parse(&with(r#"{"wipe":{"coverMs":450,"revealMs":450,"maxHoldMs":3000}}"#)).expect("parse").replay_exit(), None);
    assert_eq!(Manifest::parse(&manifest("p", "P")).expect("parse").replay_exit(), None);
    assert!(!imp.report.findings.iter().any(|f| f.text.contains("replay exit's")), "{:?}", imp.report.findings);
}

#[test]
fn nonsensical_replay_exit_values_are_rejected() {
    let with = |r: &str| manifest("r", "R").replacen("\"future\"", &format!("\"transitions\":{{\"replayExit\":{r}}},\"future\""), 1);
    let e = env();
    for (i, (r, why)) in [
        (r#"{"clearMs":0,"growMs":700,"fadeInMs":1200,"maxWaitMs":3000}"#, "clearMs is 0"),
        (r#"{"clearMs":200,"growMs":2001,"fadeInMs":1200,"maxWaitMs":5000}"#, "growMs is 2001"),
        (r#"{"clearMs":200,"growMs":700,"fadeInMs":3001,"maxWaitMs":3000}"#, "fadeInMs is 3001"),
        (r#"{"clearMs":200,"growMs":700,"fadeInMs":1200,"maxWaitMs":1399}"#, "maxWaitMs is 1399"),
        (r#"{"clearMs":200}"#, "growMs is 0"),
    ]
    .iter()
    .enumerate()
    {
        let z = e.zip(&format!("r{i}.zip"), &files(&with(r), png(1920, 1080), true));
        let err = import_zip(&z, &e.lib).expect_err("rejected");
        let Error::Rejected(report) = err else { panic!("{err:?}") };
        assert!(report.errors().any(|f| f.text.contains(why)), "{why}: {:?}", report.findings);
        assert_eq!(Manifest::parse(&with(r)).expect("parse").replay_exit(), None);
    }
    // The shortest wait that is accepted: clearMs plus growMs plus 500.
    let ok = with(r#"{"clearMs":200,"growMs":700,"fadeInMs":1,"maxWaitMs":1400}"#);
    assert!(Manifest::parse(&ok).expect("parse").replay_exit().is_some());
}

#[test]
fn a_replay_exit_frame_is_read_and_checked() {
    let with = |f: &str| {
        let r = format!(r#"{{"clearMs":200,"growMs":800,"fadeInMs":1200,"maxWaitMs":3000{f}}}"#);
        manifest("f", "F").replacen("\"future\"", &format!("\"transitions\":{{\"replayExit\":{r}}},\"future\""), 1)
    };
    let frame = |f: &str| Manifest::parse(&with(f)).expect("parse").replay_exit().map(|r| r.frame);
    assert_eq!(frame(""), Some(None), "no frame: no border");
    assert_eq!(frame(r##","frame":{"color":"#FFFFFF","px":6}"##), Some(Some(sd_theme::ReplayExitFrame { color: Some(0xFF_FF_FF), px: 6 })));
    assert_eq!(frame(r##","frame":{"color":"#c8102e","px":24}"##), Some(Some(sd_theme::ReplayExitFrame { color: Some(0xC8_10_2E), px: 24 })));
    let e = env();
    for (i, (f, why)) in [
        (r##","frame":{"color":"white","px":6}"##, "frame color must be written #RRGGBB"),
        (r##","frame":{"color":"#FFF","px":6}"##, "frame color must be written #RRGGBB"),
        (r##","frame":{"px":6}"##, "frame color must be written #RRGGBB"),
        (r##","frame":{"color":"#FFFFFF","px":0}"##, "frame px is 0"),
        (r##","frame":{"color":"#FFFFFF","px":25}"##, "frame px is 25"),
    ]
    .iter()
    .enumerate()
    {
        assert_eq!(frame(f), None, "{f}");
        let z = e.zip(&format!("f{i}.zip"), &files(&with(f), png(1920, 1080), true));
        let Error::Rejected(report) = import_zip(&z, &e.lib).expect_err("rejected") else { panic!("{f}") };
        assert!(report.errors().any(|x| x.text.contains(why)), "{why}: {:?}", report.findings);
    }
}

#[test]
fn same_zip_twice_replaces() {
    let e = env();
    let z = e.zip("a.zip", &good("my-meet", "First"));
    assert!(!import_zip(&z, &e.lib).expect("first").replaced);
    let z2 = e.zip("b.zip", &good("my-meet", "Second"));
    let second = import_zip(&z2, &e.lib).expect("second");
    assert!(second.replaced);
    assert_eq!(second.name, "Second");
    assert_eq!(e.lib_entries(), ["my-meet"]);
}

#[test]
fn files_at_zip_root_and_top_folder_both_import() {
    let e = env();
    let z = e.zip("root.zip", &good("root-layout", "Root"));
    assert_eq!(import_zip(&z, &e.lib).expect("root").id, "root-layout");
    let nested: Vec<_> = good("folder-layout", "Folder").into_iter().map(|(n, d)| (format!("pack/{n}"), d)).collect();
    let z = e.zip("nested.zip", &nested);
    assert_eq!(import_zip(&z, &e.lib).expect("nested").id, "folder-layout");
    assert!(e.lib.join("folder-layout/overlay/index.html").is_file());
}

#[test]
fn zip_slip_names_are_refused() {
    for bad in ["../evil.txt", "..\\evil.txt", "/abs.txt", "C:/abs.txt", "a/../../evil.txt", "a\\b.txt", "x/../y.txt"] {
        let e = env();
        let mut entries = good("slip", "Slip");
        entries.push((bad.to_string(), b"x".to_vec()));
        let z = e.zip("slip.zip", &entries);
        let err = import_zip(&z, &e.lib).expect_err(bad);
        assert!(matches!(err, Error::Unsafe { .. }), "{bad}: {err}");
        assert!(err.to_string().contains(bad), "{err}");
        assert!(e.lib_entries().is_empty(), "{bad}");
        e.nothing_outside();
    }
}

#[test]
fn symlink_entries_are_refused() {
    let e = env();
    let mut w = ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let o = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
    w.start_file("theme.json", o).expect("start");
    w.write_all(manifest("link", "Link").as_bytes()).expect("write");
    w.add_symlink("link", "/etc/passwd", o).expect("symlink");
    let p = e.root.join("link.zip");
    fs::write(&p, w.finish().expect("finish").into_inner()).expect("zip");
    let err = import_zip(&p, &e.lib).expect_err("symlink");
    assert!(matches!(err, Error::Unsafe { reason, .. } if reason.contains("symbolic")), "{err}");
    assert!(e.lib_entries().is_empty());
}

#[test]
fn limits_are_enforced() {
    let e = env();
    let blob = |n: usize| vec![b'a'; n];
    let opts = ImportOptions { max_entries: 3, max_entry_bytes: 100, max_total_bytes: 150, ..ImportOptions::default() };

    let many: Vec<_> = (0..4).map(|i| (format!("f{i}.txt"), blob(1))).collect();
    let z = e.zip("many.zip", &many);
    assert!(matches!(import_zip_with(&z, &e.lib, &opts), Err(Error::TooManyEntries { count: 4, limit: 3 })));

    let z = e.zip("big.zip", &[("big.bin".to_string(), blob(200))]);
    let err = import_zip_with(&z, &e.lib, &opts).expect_err("entry");
    assert!(matches!(&err, Error::EntryTooLarge { entry, .. } if entry == "big.bin"), "{err}");

    let z = e.zip("total.zip", &[("a".to_string(), blob(80)), ("b".to_string(), blob(80))]);
    assert!(matches!(import_zip_with(&z, &e.lib, &opts), Err(Error::TotalTooLarge { limit: 150 })));
    assert!(e.lib_entries().is_empty());
}

#[test]
fn real_bytes_are_counted_while_extracting() {
    // Deflated data far larger than its zip size: the declared size is honest here, so lower
    // the limit under the real size and check the extraction path refuses too.
    let e = env();
    let mut w = ZipWriter::new(std::io::Cursor::new(Vec::new()));
    w.start_file("theme.json", SimpleFileOptions::default().compression_method(CompressionMethod::Deflated)).expect("start");
    w.write_all(&vec![b' '; 50_000]).expect("write");
    let p = e.root.join("bomb.zip");
    fs::write(&p, w.finish().expect("finish").into_inner()).expect("zip");
    let opts = ImportOptions { max_entry_bytes: 10_000, ..ImportOptions::default() };
    assert!(matches!(import_zip_with(&p, &e.lib, &opts), Err(Error::EntryTooLarge { .. })));
    assert!(e.lib_entries().is_empty());
}

fn rejected(e: &Env, entries: &[(String, Vec<u8>)], needle: &str) {
    let z = e.zip("bad.zip", entries);
    match import_zip(&z, &e.lib) {
        Err(Error::Rejected(r)) => {
            let errs = texts(&r, Level::Error);
            assert!(errs.iter().any(|t| t.contains(needle)), "wanted {needle:?} in {errs:?}");
        }
        other => panic!("expected rejection for {needle}, got {other:?}"),
    }
    assert!(e.lib_entries().is_empty(), "left {:?}", e.lib_entries());
}

#[test]
fn bad_packs_fail_with_matching_error() {
    let e = env();
    let m = manifest("p", "P");
    rejected(&e, &files("{ not json", png(1920, 1080), true), "not valid");
    rejected(&e, &files(&m.replace("streamdesk-theme", "other"), png(1920, 1080), true), "not a Stream Desk theme");
    rejected(&e, &files(&m.replace("\"formatVersion\":1", "\"formatVersion\":2"), png(1920, 1080), true), "theme format 2");
    rejected(&e, &files(&m.replace("\"dataContract\":1", "\"dataContract\":2"), png(1920, 1080), true), "data contract 2");
    rejected(&e, &files(&m.replace("\"id\":\"p\"", "\"id\":\"Bad Id\""), png(1920, 1080), true), "pack id");
    rejected(&e, &files(&m, png(1920, 1080), false), "overlay file");
    let mut no_slate = files(&m, png(1, 1), true);
    no_slate.retain(|(n, _)| n != "assets/safe-slate.png");
    rejected(&e, &no_slate, "safe slate");
    rejected(&e, &files(&m, png(1280, 720), true), "1280 x 720");
    rejected(&e, &files(&m, b"not a png at all, just text bytes".to_vec(), true), "not a PNG");
    rejected(&e, &files(&m.replace("overlay/index.html", "../x.html"), png(1920, 1080), true), "not allowed");
    rejected(&e, &files(&m.replace("overlay/index.html", "/abs/x.html"), png(1920, 1080), true), "absolute");
    rejected(&e, &[("readme.txt".to_string(), b"hi".to_vec())], "theme.json is missing");
}

#[test]
fn failed_replacement_keeps_old_pack() {
    let e = env();
    import_zip(&e.zip("a.zip", &good("keep", "Old")), &e.lib).expect("first");
    let z = e.zip("b.zip", &good("keep", "New"));
    let opts = ImportOptions { simulate_swap_failure: true, ..ImportOptions::default() };
    let err = import_zip_with(&z, &e.lib, &opts).expect_err("swap");
    assert!(matches!(err, Error::Swap(_)) && err.to_string().contains("restored"), "{err}");
    assert_eq!(e.lib_entries(), ["keep"]);
    let l = list(&e.lib);
    assert_eq!((l[0].name.as_str(), l[0].ok), ("Old", true));
    // And a replacement that fails the check also leaves it alone.
    rejected_keeps(&e);
}

fn rejected_keeps(e: &Env) {
    let z = e.zip("c.zip", &files(&manifest("keep", "Bad"), png(1, 1), true));
    assert!(matches!(import_zip(&z, &e.lib), Err(Error::Rejected(_))));
    assert_eq!(list(&e.lib)[0].name, "Old");
    assert_eq!(e.lib_entries(), ["keep"]);
}

#[test]
fn list_and_remove() {
    let e = env();
    assert!(list(&e.lib).is_empty());
    import_zip(&e.zip("a.zip", &good("beta", "Beta")), &e.lib).expect("a");
    import_zip(&e.zip("b.zip", &good("alpha", "Alpha")), &e.lib).expect("b");
    fs::create_dir_all(e.lib.join(".tmp-leftover")).expect("leftover");
    fs::create_dir_all(e.lib.join("broken")).expect("broken");
    fs::write(e.lib.join("stray.txt"), "x").expect("stray");
    let l = list(&e.lib);
    let view: Vec<_> = l.iter().map(|i| (i.id.as_str(), i.name.as_str(), i.ok)).collect();
    assert_eq!(view, [("alpha", "Alpha", true), ("beta", "Beta", true), ("broken", "broken", false)]);

    remove(&e.lib, "alpha").expect("remove");
    assert!(!e.lib.join("alpha").exists());
    assert!(matches!(remove(&e.lib, "alpha"), Err(Error::NotInstalled(_))));
    assert!(matches!(remove(&e.lib, "../x"), Err(Error::BadId(_))));
    assert!(matches!(remove(&e.lib, ".tmp-leftover"), Err(Error::BadId(_))));
}

#[test]
fn google_fonts_link_warns() {
    let e = env();
    let mut f = good("fonts", "Fonts");
    f[3].1 = b"<link href=\"https://fonts.googleapis.com/css2?family=Inter\">".to_vec();
    let imp = import_zip(&e.zip("f.zip", &f), &e.lib).expect("import");
    assert!(texts(&imp.report, Level::Warning).iter().any(|t| t.contains("fonts from the internet")));
}
