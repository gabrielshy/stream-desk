mod common;
use common::*;
use sd_obs::{Cmd, SetupReport, Update, connect_with};
use serde_json::{Value, json};

async fn run_setup(fake: &Fake, cfg: sd_obs::Config) -> (sd_obs::Obs, SetupReport, Vec<(String, Value)>) {
    let obs = connect_with(cfg, fast());
    connected(&obs).await;
    let (r, log) = again(fake, &obs).await;
    (obs, r, log)
}

/// "Set up OBS for me" once more on the same connection.
async fn again(fake: &Fake, obs: &sd_obs::Obs) -> (SetupReport, Vec<(String, Value)>) {
    let before = fake.w().log.len();
    obs.send(Cmd::SetupScenes);
    let seen = until(obs, |u| matches!(u, Update::SetupDone(_) | Update::SetupFailed(_))).await;
    let Some(Update::SetupDone(r)) = seen.last().cloned() else { panic!("setup did not finish: {seen:?}") };
    let log = fake.w().log[before..].to_vec();
    (r, log)
}

/// Setup only reads, creates SD things and moves items inside SD scenes. No request names a
/// scene or input that does not start with "SD ", except the camera as the source of a new
/// scene item; no input's settings are changed except Stream Desk's own "SD Safe Slate".
fn only_sd_names(log: &[(String, Value)], camera: Option<&str>) {
    const ALLOWED: [&str; 10] = [
        "CreateScene",
        "CreateInput",
        "CreateSceneItem",
        "SetSceneItemTransform",
        "SetSceneItemIndex",
        "SetSceneItemEnabled",
        "SetInputMute",
        "CreateSourceFilter",
        "SetSourceFilterSettings",
        "CallVendorRequest",
    ];
    for (ty, d) in log {
        let slate = ty == "SetInputSettings" && d["inputName"] == "SD Safe Slate";
        assert!(ty.starts_with("Get") || ALLOWED.contains(&ty.as_str()) || slate, "setup sent {ty}");
        for key in ["sceneName", "inputName", "sourceName"] {
            let Some(n) = d[key].as_str() else { continue };
            let camera_ref = ty == "CreateSceneItem" && key == "sourceName" && Some(n) == camera;
            assert!(n.starts_with("SD ") || camera_ref, "{ty} names {n}");
        }
    }
}

fn creates(log: &[(String, Value)]) -> Vec<(String, Value)> {
    log.iter().filter(|(t, _)| t.starts_with("Create")).cloned().collect()
}

/// `[x, y, w, h]` of a transform's position and bounds.
fn bx(t: &Value) -> [f64; 4] {
    ["positionX", "positionY", "boundsWidth", "boundsHeight"].map(|k| t[k].as_f64().unwrap_or(f64::NAN))
}

fn assert_box(t: &Value, want: [f64; 4], what: &str) {
    let got = bx(t);
    for i in 0..4 {
        assert!((got[i] - want[i]).abs() < 1e-6, "{what}: got {got:?}, want {want:?}");
    }
    assert_eq!(t["alignment"], 5, "{what}: positioned by its top-left corner");
    assert_eq!(t["boundsAlignment"], 0, "{what}: centred in its box");
}

/// Covers its box: scaled to the outside and cropped to it.
fn assert_cover(t: &Value, want: [f64; 4], what: &str) {
    assert_box(t, want, what);
    assert_eq!(t["boundsType"], "OBS_BOUNDS_SCALE_OUTER", "{what}");
    assert_eq!(t["cropToBounds"], true, "{what}");
}

fn assert_fit(t: &Value, want: [f64; 4], what: &str) {
    assert_box(t, want, what);
    assert_eq!(t["boundsType"], "OBS_BOUNDS_SCALE_INNER", "{what}");
    assert!(t.get("cropToBounds").is_none_or(|c| c == false), "{what}");
}

/// The expected layout on a 1920x1080 canvas: the theme's own numbers.
fn assert_1080(fake: &Fake) {
    let w = fake.w();
    assert_eq!(w.stack("SD Live"), ["ATEM", "SD Overlay"]);
    assert_eq!(w.stack("SD Replay"), ["SD Replay Clip", "SD Replay Frame", "ATEM", "SD Overlay"]);
    assert_eq!(w.stack("SD Safe"), ["SD Safe Slate"]);
    assert_cover(&w.transform("SD Live", "ATEM"), [0.0, 0.0, 1920.0, 1080.0], "live camera");
    assert_fit(&w.transform("SD Live", "SD Overlay"), [0.0, 0.0, 1920.0, 1080.0], "live overlay");
    assert_cover(&w.transform("SD Replay", "SD Replay Clip"), [80.0, 150.0, 1180.0, 664.0], "clip");
    assert_cover(&w.transform("SD Replay", "ATEM"), [1320.0, 150.0, 520.0, 292.0], "replay camera");
    assert_fit(&w.transform("SD Replay", "SD Overlay"), [0.0, 0.0, 1920.0, 1080.0], "replay overlay");
    assert_cover(&w.transform("SD Safe", "SD Safe Slate"), [0.0, 0.0, 1920.0, 1080.0], "slate");
    // The replay border: off, stretched exactly over the camera's window, below it.
    let frame = w.item("SD Replay", "SD Replay Frame").expect("the border");
    assert_box(&frame.transform, [1320.0, 150.0, 520.0, 292.0], "replay border");
    assert_eq!(frame.transform["boundsType"], "OBS_BOUNDS_STRETCH");
    assert!(!frame.enabled, "off");
}

#[tokio::test(flavor = "multi_thread")]
async fn creates_everything_on_a_fresh_obs() {
    let fake = Fake::start(None).await;
    let (_obs, r, log) = run_setup(&fake, fake.config("")).await;
    assert_eq!(r.created_scenes, ["SD Live", "SD Replay", "SD Safe"]);
    assert!(r.existing_scenes.is_empty() && r.repaired_scenes.is_empty() && r.added_items.is_empty());
    assert_eq!(r.created_sources, ["SD Overlay", "SD Replay Clip", "SD Replay Frame", "SD Safe Slate"]);
    assert_eq!(r.canvas, (1920, 1080));
    only_sd_names(&log, Some("ATEM"));

    let ci: Vec<&Value> = log.iter().filter(|(t, _)| t == "CreateInput").map(|(_, d)| d).collect();
    assert_eq!(ci.len(), 4);
    assert_eq!(ci[0]["inputKind"], "browser_source");
    assert_eq!(ci[0]["sceneName"], "SD Live");
    assert_eq!(ci[0]["inputSettings"]["url"], "http://127.0.0.1:4777/overlay/index.html#obs");
    assert_eq!(ci[0]["inputSettings"]["width"], 1920);
    assert_eq!(ci[0]["inputSettings"]["height"], 1080);
    assert_eq!(ci[1]["inputKind"], "ffmpeg_source");
    assert_eq!(ci[1]["inputSettings"]["speed_percent"], 100, "the configured (default) speed");
    assert_eq!((ci[2]["inputKind"].clone(), ci[2]["sceneItemEnabled"].clone()), (json!("color_source_v3"), json!(false)), "the border, created off");
    assert_eq!(ci[3]["inputKind"], "image_source");
    assert_eq!(ci[3]["inputSettings"]["file"], "C:\\Slates\\safe-slate.png");
    assert_1080(&fake);
    // The order is set explicitly, not left to creation order.
    assert!(log.iter().any(|(t, _)| t == "SetSceneItemIndex"));
    // Existing scenes and the camera are untouched.
    assert_eq!(fake.w().scenes[..2], ["Gameplay", "BRB"]);
    assert_eq!(fake.w().inputs[..3], ["ATEM", "Venue Mic", "Music"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_canvas_that_is_not_16_9_gets_the_overlay_letterboxed_and_everything_through_it() {
    let fake = Fake::start(None).await;
    fake.w().canvas = (2881, 1801);
    let (_obs, r, log) = run_setup(&fake, fake.config("")).await;
    assert_eq!(r.canvas, (2881, 1801));
    only_sd_names(&log, Some("ATEM"));
    // Computed by hand: scale = min(2881/1920, 1801/1080) = 2881/1920; the overlay is
    // 2881 x 1620.5625, so 90.21875 above and below. A window (x, y, w, h) in overlay pixels
    // lands at (x * 2881/1920, 90.21875 + y * 2881/1920, w * 2881/1920, h * 2881/1920).
    let overlay = [0.0, 90.21875, 2881.0, 1620.5625];
    // Exact values (as fractions, from Python's `fractions`): 80 * 2881/1920 = 2881/24, and so on.
    let clip = [2881.0 / 24.0, 20179.0 / 64.0, 169_979.0 / 96.0, 239_123.0 / 240.0];
    let camera = [31691.0 / 16.0, 20179.0 / 64.0, 37453.0 / 48.0, 210_313.0 / 480.0];
    let w = fake.w();
    assert_cover(&w.transform("SD Live", "ATEM"), overlay, "live camera");
    assert_fit(&w.transform("SD Live", "SD Overlay"), overlay, "live overlay");
    assert_cover(&w.transform("SD Replay", "SD Replay Clip"), clip, "clip");
    assert_cover(&w.transform("SD Replay", "ATEM"), camera, "replay camera");
    assert_fit(&w.transform("SD Replay", "SD Overlay"), overlay, "replay overlay");
    assert_cover(&w.transform("SD Safe", "SD Safe Slate"), [0.0, 0.0, 2881.0, 1801.0], "slate");
    assert_eq!(w.stack("SD Replay"), ["SD Replay Clip", "SD Replay Frame", "ATEM", "SD Overlay"], "clip at the bottom, overlay on top");
    assert_eq!(w.stack("SD Live"), ["ATEM", "SD Overlay"]);
    // The browser source still renders the overlay at its design size.
    let ci = w.of("CreateInput");
    assert_eq!((ci[0]["inputSettings"]["width"].clone(), ci[0]["inputSettings"]["height"].clone()), (json!(1920), json!(1080)));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_second_run_creates_nothing_and_keeps_the_layout() {
    let fake = Fake::start(None).await;
    let (obs, _, _) = run_setup(&fake, fake.config("")).await;
    let (r, log) = again(&fake, &obs).await;
    assert!(r.created_scenes.is_empty() && r.created_sources.is_empty() && r.added_items.is_empty(), "{r:?}");
    assert_eq!(r.existing_scenes, ["SD Live", "SD Replay", "SD Safe"]);
    assert_eq!(r.repaired_scenes, ["SD Live", "SD Replay", "SD Safe"]);
    assert!(creates(&log).is_empty(), "{log:?}");
    only_sd_names(&log, Some("ATEM"));
    assert_1080(&fake);
    assert_eq!(fake.w().scenes.len(), 5, "no scene added");
    assert_eq!(fake.w().inputs.len(), 7, "no input added");
}

#[tokio::test(flavor = "multi_thread")]
async fn moved_and_reordered_items_are_put_back() {
    let fake = Fake::start(None).await;
    let (obs, _, _) = run_setup(&fake, fake.config("")).await;
    {
        // What the owner's OBS held: camera at the bottom, overlay in the middle, the clip on top
        // in a 1440x810 box at 70,260, and the live camera stretched over the canvas.
        let mut w = fake.w();
        let replay = w.items.get_mut("SD Replay").unwrap();
        replay.sort_by_key(|i| match i.source.as_str() {
            "ATEM" => 0,
            "SD Overlay" => 1,
            _ => 2,
        });
        for it in replay.iter_mut() {
            it.transform = json!({ "positionX": 70.0, "positionY": 260.0, "boundsType": "OBS_BOUNDS_STRETCH", "boundsWidth": 1440.0, "boundsHeight": 810.0, "alignment": 0, "rotation": 12.0 });
        }
        let live = w.items.get_mut("SD Live").unwrap();
        live.reverse();
        live[1].transform = json!({ "positionX": 300.0, "positionY": 5.0, "boundsType": "OBS_BOUNDS_NONE" });
        assert_eq!(w.stack("SD Replay"), ["ATEM", "SD Overlay", "SD Replay Clip", "SD Replay Frame"]);
    }
    let (r, log) = again(&fake, &obs).await;
    assert!(creates(&log).is_empty(), "nothing was missing: {log:?}");
    assert_eq!(r.repaired_scenes, ["SD Live", "SD Replay", "SD Safe"]);
    only_sd_names(&log, Some("ATEM"));
    assert_1080(&fake);
    assert_eq!(fake.w().transform("SD Replay", "SD Replay Clip")["rotation"], 0.0);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_missing_item_is_created_again_and_put_in_its_place() {
    let fake = Fake::start(None).await;
    let (obs, _, _) = run_setup(&fake, fake.config("")).await;
    fake.w().items.get_mut("SD Live").unwrap().retain(|i| i.source != "SD Overlay");
    fake.w().items.get_mut("SD Replay").unwrap().retain(|i| i.source != "SD Replay Clip");
    let (r, log) = again(&fake, &obs).await;
    let c = creates(&log);
    assert_eq!(c.len(), 2, "{c:?}");
    assert!(c.iter().all(|(t, _)| t == "CreateSceneItem"), "the inputs exist, only the items are added: {c:?}");
    assert_eq!(r.added_items, ["SD Overlay in SD Live", "SD Replay Clip in SD Replay"]);
    assert!(r.created_sources.is_empty());
    only_sd_names(&log, Some("ATEM"));
    assert_1080(&fake);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_camera_chosen_later_is_added_to_the_existing_scenes() {
    let fake = Fake::start(None).await;
    let mut cfg = fake.config("");
    cfg.camera_source = None;
    let (obs, _, log) = run_setup(&fake, cfg).await;
    only_sd_names(&log, None);
    assert_eq!(fake.w().stack("SD Replay"), ["SD Replay Clip", "SD Overlay"]);
    drop(obs);
    let (_obs, r, log) = run_setup(&fake, fake.config("")).await;
    assert_eq!(r.added_items, ["ATEM in SD Live", "SD Replay Frame in SD Replay", "ATEM in SD Replay"]);
    let c = creates(&log);
    assert_eq!(c.len(), 3, "{c:?}");
    only_sd_names(&log, Some("ATEM"));
    assert_1080(&fake);
}

#[tokio::test(flavor = "multi_thread")]
async fn only_missing_scenes_are_created_and_an_empty_one_is_filled() {
    let fake = Fake::start(None).await;
    fake.w().scenes.push("SD Live".into());
    let (_obs, r, log) = run_setup(&fake, fake.config("")).await;
    assert_eq!(r.existing_scenes, ["SD Live"]);
    assert_eq!(r.created_scenes, ["SD Replay", "SD Safe"]);
    assert_eq!(r.added_items, ["ATEM in SD Live", "SD Overlay in SD Live"]);
    only_sd_names(&log, Some("ATEM"));
    let scenes_created: Vec<_> = log.iter().filter(|(t, _)| t == "CreateScene").map(|(_, d)| d["sceneName"].clone()).collect();
    assert_eq!(scenes_created, ["SD Replay", "SD Safe"]);
    assert_1080(&fake);
}

#[tokio::test(flavor = "multi_thread")]
async fn foreign_items_and_extra_copies_are_left_alone() {
    let fake = Fake::start(None).await;
    let music = json!({ "positionX": 11.0, "positionY": 22.0 });
    let spare = json!({ "positionX": 33.0, "positionY": 44.0 });
    let (music_id, first_id, spare_id) = {
        let mut w = fake.w();
        w.scenes.push("SD Live".into());
        w.inputs.push("SD Overlay".into());
        let m = w.add_item("SD Live", "Music", music.clone());
        let f = w.add_item("SD Live", "SD Overlay", json!({ "positionX": 5.0 }));
        let s = w.add_item("SD Live", "SD Overlay", spare.clone());
        (m, f, s)
    };
    let (_obs, r, log) = run_setup(&fake, fake.config("")).await;
    only_sd_names(&log, Some("ATEM"));
    assert!(r.notes.iter().any(|n| n.contains("SD Live holds 2 items for SD Overlay")), "{:?}", r.notes);
    assert!(!r.created_sources.contains(&"SD Overlay".to_string()), "the existing input is reused");
    for (ty, d) in &log {
        if ty.starts_with("SetSceneItem") {
            let id = d["sceneItemId"].as_i64();
            assert!(id != Some(music_id) && id != Some(spare_id), "{ty} touched item {id:?}");
        }
    }
    let w = fake.w();
    let live = &w.items["SD Live"];
    assert_eq!(live.iter().find(|i| i.id == music_id).unwrap().transform, music);
    assert_eq!(live.iter().find(|i| i.id == spare_id).unwrap().transform, spare);
    let stack = w.stack("SD Live");
    assert_eq!(stack[stack.len() - 2..], ["ATEM", "SD Overlay"], "camera then overlay on top: {stack:?}");
    let first = &live.iter().find(|i| i.id == first_id).unwrap().transform;
    assert_fit(first, [0.0, 0.0, 1920.0, 1080.0], "the first overlay");
    assert_eq!(live.last().map(|i| i.id), Some(first_id), "the laid-out overlay is on top");
}

#[tokio::test(flavor = "multi_thread")]
async fn without_crop_to_bounds_the_pictures_are_fitted_inside_their_windows() {
    let fake = Fake::start(None).await;
    fake.w().reject_crop = true;
    let (_obs, r, log) = run_setup(&fake, fake.config("")).await;
    only_sd_names(&log, Some("ATEM"));
    let tried = log.iter().filter(|(t, d)| t == "SetSceneItemTransform" && d["sceneItemTransform"].get("cropToBounds").is_some()).count();
    assert_eq!(tried, 1, "asked once, then not again");
    assert!(r.notes.iter().any(|n| n.contains("cropping")), "{:?}", r.notes);
    let w = fake.w();
    assert_fit(&w.transform("SD Replay", "SD Replay Clip"), [80.0, 150.0, 1180.0, 664.0], "clip");
    assert_fit(&w.transform("SD Replay", "ATEM"), [1320.0, 150.0, 520.0, 292.0], "replay camera");
    assert_fit(&w.transform("SD Live", "ATEM"), [0.0, 0.0, 1920.0, 1080.0], "live camera");
    assert_fit(&w.transform("SD Safe", "SD Safe Slate"), [0.0, 0.0, 1920.0, 1080.0], "slate");
    assert_eq!(w.stack("SD Replay"), ["SD Replay Clip", "SD Replay Frame", "ATEM", "SD Overlay"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn without_a_camera_it_says_so_and_names_no_foreign_source() {
    let fake = Fake::start(None).await;
    let mut cfg = fake.config("");
    cfg.camera_source = None;
    let (_obs, r, log) = run_setup(&fake, cfg).await;
    assert_eq!(r.notes.len(), 1);
    only_sd_names(&log, None);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_failure_is_reported_not_swallowed() {
    let fake = Fake::start(None).await;
    fake.w().stall.insert("CreateInput".into());
    let obs = connect_with(fake.config(""), fast());
    connected(&obs).await;
    obs.send(Cmd::SetupScenes);
    until(&obs, |u| matches!(u, Update::SetupFailed(_))).await;
}

// ------------------------------------------------------------------ the safe slate follows the pack

fn slate_sets(log: &[(String, Value)]) -> Vec<Value> {
    log.iter().filter(|(t, _)| t == "SetInputSettings").map(|(_, d)| d.clone()).collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn an_existing_slate_is_pointed_at_the_new_packs_slate() {
    let fake = Fake::start(None).await;
    let (obs, _, _) = run_setup(&fake, fake.config("")).await;
    drop(obs);
    // A new meet's pack: the same OBS, a different slate file.
    let mut cfg = fake.config("");
    cfg.safe_slate = "C:\\Packs\\spring-open\\assets\\safe-slate.png".into();
    let (_obs, r, log) = run_setup(&fake, cfg).await;
    let sets = slate_sets(&log);
    assert_eq!(sets.len(), 1, "{log:?}");
    assert_eq!(sets[0]["inputName"], "SD Safe Slate");
    assert_eq!(sets[0]["inputSettings"], json!({ "file": "C:\\Packs\\spring-open\\assets\\safe-slate.png" }));
    assert_eq!(fake.w().settings["SD Safe Slate"]["file"], "C:\\Packs\\spring-open\\assets\\safe-slate.png");
    assert!(r.notes.iter().any(|n| n.contains("SD Safe Slate now shows") && n.contains("spring-open")), "{:?}", r.notes);
    assert!(creates(&log).is_empty(), "nothing new is created: {log:?}");
    only_sd_names(&log, Some("ATEM"));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_slate_that_already_matches_is_left_alone() {
    let fake = Fake::start(None).await;
    let (obs, _, _) = run_setup(&fake, fake.config("")).await;
    let (r, log) = again(&fake, &obs).await;
    assert!(slate_sets(&log).is_empty(), "{log:?}");
    assert!(log.iter().any(|(t, d)| t == "GetInputSettings" && d["inputName"] == "SD Safe Slate"), "it was checked");
    assert!(!r.notes.iter().any(|n| n.contains("SD Safe Slate")), "{:?}", r.notes);
    // The same file written with forward slashes (as OBS's own file picker stores it) matches too.
    fake.w().settings.insert("SD Safe Slate".into(), json!({ "file": "C:/Slates/safe-slate.png" }));
    let (_, log) = again(&fake, &obs).await;
    assert!(slate_sets(&log).is_empty(), "{log:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn no_settings_request_ever_names_an_input_that_is_not_stream_desks() {
    let fake = Fake::start(None).await;
    {
        // The operator's own inputs, one of them an image with a file of its own.
        let mut w = fake.w();
        w.inputs.push("My Slate".into());
        w.settings.insert("My Slate".into(), json!({ "file": "C:\\Other\\brb.png" }));
    }
    let (obs, _, mut log) = run_setup(&fake, fake.config("")).await;
    drop(obs);
    let mut cfg = fake.config("");
    cfg.safe_slate = "C:\\Packs\\new\\safe-slate.png".into();
    let (_obs, _, more) = run_setup(&fake, cfg).await;
    log.extend(more);
    for (ty, d) in &log {
        if ty.contains("InputSettings") {
            assert_eq!(d["inputName"], "SD Safe Slate", "{ty} named {}", d["inputName"]);
        }
    }
    assert_eq!(slate_sets(&log).len(), 1);
    assert_eq!(fake.w().settings["My Slate"]["file"], "C:\\Other\\brb.png");
    only_sd_names(&log, Some("ATEM"));
}

#[tokio::test(flavor = "multi_thread")]
async fn refresh_overlay_reloads_the_sd_overlay_browser_source_without_cache() {
    let fake = Fake::start(None).await;
    let (obs, _, _) = run_setup(&fake, fake.config("")).await;
    let before = fake.w().log.len();
    obs.send(Cmd::RefreshOverlay);
    eventually(&fake, |w| !w.of("PressInputPropertiesButton").is_empty()).await;
    let tail = fake.w().log[before..].to_vec();
    assert_eq!(tail, [("PressInputPropertiesButton".to_string(), json!({ "inputName": "SD Overlay", "propertyName": "refreshnocache" }))]);
    // Nothing reported on success.
    tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    while let Some(u) = obs.try_recv() {
        assert!(!matches!(u, Update::CmdFailed(_)), "{u:?}");
    }

    // An OBS without SD Overlay (setup never ran): the failure is a CmdFailed.
    let bare = Fake::start(None).await;
    let obs = connect_with(bare.config(""), fast());
    connected(&obs).await;
    obs.send(Cmd::RefreshOverlay);
    let seen = until(&obs, |u| matches!(u, Update::CmdFailed(_))).await;
    let Some(Update::CmdFailed(why)) = seen.last() else { unreachable!() };
    assert!(why.starts_with("Could not reload the overlay in OBS"), "{why}");
}
