//! `Cmd::GrowCamera`: the batch it sends (lift and grow, camera and border), its fallback, a
//! replay scene without a camera, the border made lazily off air, and when both items are put
//! back.

mod common;
use common::*;
use sd_model::ObsScene;
use sd_obs::{Border, CAMERA_WINDOW, Cmd, Obs, ReplayAsk, Update, connect_with};
use serde_json::{Value, json};
use std::time::Duration;

const FRAME: &str = "SD Replay Frame";
const WHITE_6: Option<Border> = Some(Border { rgb: 0xFF_FF_FF, px: 6 });

fn grow(lift_ms: u32, ms: u32, border: Option<Border>) -> Cmd {
    Cmd::GrowCamera { lift_ms, ms, border }
}

/// Connected, with "Set up OBS for me" done (SD Replay holds the camera "ATEM" in its window and
/// the border, off, below it).
async fn set_up(fake: &Fake) -> Obs {
    let obs = connect_with(fake.config(""), fast());
    connected(&obs).await;
    obs.send(Cmd::SetupScenes);
    until(&obs, |u| matches!(u, Update::SetupDone(_))).await;
    obs
}

/// `[x, y, w, h]` of a transform.
fn bx(t: &Value) -> [f64; 4] {
    ["positionX", "positionY", "boundsWidth", "boundsHeight"].map(|k| t[k].as_f64().unwrap_or(f64::NAN))
}

const WINDOW: [f64; 4] = [CAMERA_WINDOW.x, CAMERA_WINDOW.y, CAMERA_WINDOW.w, CAMERA_WINDOW.h];
const FULL: [f64; 4] = [0.0, 0.0, 1920.0, 1080.0];

fn close(a: [f64; 4], b: [f64; 4]) -> bool {
    a.iter().zip(b).all(|(x, y)| (x - y).abs() < 1e-6)
}

/// `r` scaled by `s` about its centre.
fn scaled(r: [f64; 4], s: f64) -> [f64; 4] {
    let (w, h) = (r[2] * s, r[3] * s);
    [r[0] - (w - r[2]) / 2.0, r[1] - (h - r[3]) / 2.0, w, h]
}

/// `r` grown by `t` on every side.
fn around(r: [f64; 4], t: f64) -> [f64; 4] {
    [r[0] - t, r[1] - t, r[2] + 2.0 * t, r[3] + 2.0 * t]
}

/// SD Replay's camera item now, and the border's.
fn camera(fake: &Fake) -> [f64; 4] {
    bx(&fake.w().transform("SD Replay", "ATEM"))
}

fn ids(fake: &Fake) -> (i64, Option<i64>) {
    let w = fake.w();
    (w.item("SD Replay", "ATEM").unwrap().id, w.item("SD Replay", FRAME).map(|i| i.id))
}

/// The one batch sent: its opening requests, then per frame the camera's transform, the border's
/// (when there is one) and a one-frame sleep, the last request a sleep too.
struct Batch {
    start: Vec<Value>,
    camera: Vec<Value>,
    frame: Vec<Value>,
}

fn batch(fake: &Fake) -> Batch {
    let (cam, frame) = ids(fake);
    let w = fake.w();
    assert_eq!(w.batches.len(), 1, "ONE batch");
    let d = &w.batches[0];
    assert_eq!(d["executionType"], 1, "SerialFrame");
    assert_eq!(d["haltOnFailure"], false);
    let reqs = d["requests"].as_array().unwrap();
    let first_cam = reqs.iter().position(|r| r["requestData"]["sceneItemId"] == cam).unwrap();
    let start = reqs[..first_cam].to_vec();
    let per = if start.is_empty() { 2 } else { 3 };
    let rest = &reqs[first_cam..];
    assert_eq!(rest.len() % per, 0, "whole frames");
    let (mut camera, mut fr) = (vec![], vec![]);
    for f in rest.chunks(per) {
        assert_eq!(f[0]["requestType"], "SetSceneItemTransform");
        assert_eq!(f[0]["requestData"]["sceneItemId"], cam);
        assert_eq!(f[0]["requestData"]["sceneName"], "SD Replay");
        camera.push(f[0]["requestData"]["sceneItemTransform"].clone());
        if per == 3 {
            assert_eq!(f[1]["requestType"], "SetSceneItemTransform");
            assert_eq!(f[1]["requestData"]["sceneItemId"], frame.unwrap());
            fr.push(f[1]["requestData"]["sceneItemTransform"].clone());
        }
        assert_eq!(f[per - 1], json!({ "requestType": "Sleep", "requestData": { "sleepFrames": 1 } }));
    }
    Batch { start, camera, frame: fr }
}

/// The lift then the grow: the lift ends exactly at 104 % about the centre with the full
/// thickness; the grow is monotonic, quintic-symmetric and ends exactly at the full canvas; the
/// border is the camera's rect plus its thickness on every side throughout.
fn check_motion(b: &Batch, lift: usize, grow: usize, thick: f64) {
    let cams: Vec<[f64; 4]> = b.camera.iter().map(bx).collect();
    assert_eq!(cams.len(), lift + grow, "one frame per OBS frame");
    let top = scaled(WINDOW, 1.04);
    if lift > 0 {
        assert!(close(cams[lift - 1], top), "the lift ends at 104 %: {:?}", cams[lift - 1]);
        for i in 1..lift {
            assert!(cams[i][2] > cams[i - 1][2], "lifting");
            // About its centre.
            let c = |r: [f64; 4]| (r[0] + r[2] / 2.0, r[1] + r[3] / 2.0);
            let (a, z) = (c(cams[i]), c(WINDOW));
            assert!((a.0 - z.0).abs() < 1e-6 && (a.1 - z.1).abs() < 1e-6);
        }
        // Ease-out: most of the lift early.
        assert!(cams[lift / 2][2] - WINDOW[2] > (top[2] - WINDOW[2]) * 0.6);
    }
    let g = &cams[lift..];
    assert_eq!(g[grow - 1], FULL, "the last step is exactly the full canvas");
    for i in 1..grow {
        assert!(g[i][2] > g[i - 1][2] && g[i][3] > g[i - 1][3] && g[i][0] < g[i - 1][0], "grows at every step: {:?} then {:?}", g[i - 1], g[i]);
    }
    for i in 1..grow {
        for k in 0..4 {
            let sum = g[i - 1][k] + g[grow - 1 - i][k];
            assert!((sum - (top[k] + FULL[k])).abs() < 1e-6, "steps {i} and {} are not symmetric", grow - i);
        }
    }
    // Quintic: the first fifth of the grow moves less than 2 % of the way (cubic: 3.2 %).
    let fifth = g[grow / 5 - 1][2] - top[2];
    assert!(fifth < 0.02 * (FULL[2] - top[2]), "{fifth}");
    if thick > 0.0 {
        assert_eq!(b.frame.len(), cams.len());
        for (i, (c, f)) in cams.iter().zip(&b.frame).enumerate() {
            let t = (bx(f)[0] - c[0]).abs();
            assert!(close(bx(f), around(*c, t)), "frame {i}: border {:?} around {c:?}", bx(f));
            assert_eq!(f["boundsType"], "OBS_BOUNDS_STRETCH", "stretched to its box");
            if i >= lift.saturating_sub(1) {
                assert!((t - thick).abs() < 1e-9, "frame {i}: full thickness");
            }
        }
        assert!(close(bx(&b.frame[cams.len() - 1]), around(FULL, thick)), "the border ends off screen");
        assert!(bx(&b.frame[0])[0] - cams[0][0] > -thick, "starts thin");
    } else {
        assert!(b.frame.is_empty());
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn one_batch_lifts_then_grows_camera_and_border_one_step_per_frame() {
    for (fps, lift, n) in [((60, 1), 12, 48), ((30, 1), 6, 24)] {
        let fake = Fake::start(None).await;
        fake.w().fps = fps;
        let obs = set_up(&fake).await;
        assert!(close(camera(&fake), WINDOW), "setup put it in its window");
        let before = fake.w().log.len();
        obs.send(grow(200, 800, WHITE_6));
        until(&obs, |u| *u == Update::CameraGrown { ok: true }).await;
        let b = batch(&fake);
        let (_, frame) = ids(&fake);
        // The border: its colour (opaque ABGR), on the window behind the camera, switched on.
        assert_eq!(b.start.len(), 3, "{:?}", b.start);
        assert_eq!(b.start[0]["requestType"], "SetInputSettings");
        assert_eq!(b.start[0]["requestData"]["inputName"], FRAME);
        assert_eq!(b.start[0]["requestData"]["inputSettings"]["color"], 0xFFFF_FFFFu32);
        assert!(close(bx(&b.start[1]["requestData"]["sceneItemTransform"]), WINDOW));
        assert_eq!(b.start[2]["requestData"], json!({ "sceneName": "SD Replay", "sceneItemId": frame.unwrap(), "sceneItemEnabled": true }));
        check_motion(&b, lift, n, 6.0);
        for t in &b.camera {
            assert_eq!((&t["boundsType"], &t["cropToBounds"]), (&"OBS_BOUNDS_SCALE_OUTER".into(), &true.into()), "the cover setup gave it");
        }
        let types: Vec<String> = fake.w().log[before..].iter().map(|(t, _)| t.clone()).take(5).collect();
        assert_eq!(types, ["GetSceneItemList", "GetVideoSettings", "GetSceneItemTransform", "RequestBatch", "SetInputSettings"]);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn without_a_border_only_the_camera_moves() {
    let fake = Fake::start(None).await;
    let obs = set_up(&fake).await;
    obs.send(grow(200, 800, None));
    until(&obs, |u| *u == Update::CameraGrown { ok: true }).await;
    let b = batch(&fake);
    assert!(b.start.is_empty());
    check_motion(&b, 12, 48, 0.0);
    let w = fake.w();
    assert!(!w.of("SetSceneItemEnabled").iter().any(|d| d["sceneItemEnabled"] == true), "the border stays off");
    assert!(!w.item("SD Replay", FRAME).unwrap().enabled);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_border_is_scaled_like_the_windows_and_a_fitted_camera_stays_fitted() {
    let fake = Fake::start(None).await;
    {
        let mut w = fake.w();
        w.reject_crop = true;
        w.canvas = (3840, 2160);
    }
    let obs = set_up(&fake).await;
    obs.send(grow(0, 100, WHITE_6));
    until(&obs, |u| *u == Update::CameraGrown { ok: true }).await;
    let b = batch(&fake);
    assert_eq!(b.camera.len(), 6, "no lift");
    for t in &b.camera {
        assert_eq!(t["boundsType"], "OBS_BOUNDS_SCALE_INNER");
        assert!(t.get("cropToBounds").is_none());
    }
    // 6 overlay px on a 4K canvas: 12 canvas px, ending off screen.
    assert_eq!(bx(&b.frame[5]), [-12.0, -12.0, 3864.0, 2184.0]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_batch_obs_refuses_or_never_answers_falls_back_to_plain_steps() {
    for stall in [false, true] {
        let fake = Fake::start(None).await;
        let obs = set_up(&fake).await;
        if stall {
            fake.w().stall.insert("RequestBatch".into());
        } else {
            fake.w().refuse_batch = true;
        }
        let (cam, frame) = ids(&fake);
        let before = fake.w().log.len();
        let t0 = std::time::Instant::now();
        obs.send(grow(200, 200, WHITE_6));
        until(&obs, |u| *u == Update::CameraGrown { ok: true }).await;
        let took = t0.elapsed();
        eventually(&fake, |w| close(bx(&w.transform("SD Replay", "ATEM")), WINDOW)).await;
        let w = fake.w();
        // A refused or unanswered batch ran nothing; what follows it is the fallback.
        let plain: Vec<(String, Value)> = w.log[before..].iter().skip_while(|(t, _)| t != "RequestBatch").skip(1).cloned().collect();
        let of = |id: i64| plain.iter().filter(|(t, d)| t == "SetSceneItemTransform" && d["sceneItemId"] == id).map(|(_, d)| bx(&d["sceneItemTransform"])).collect::<Vec<_>>();
        // 200 + 200 ms at about 33 ms a step: 6 + 6 steps for each item; then put back at once
        // (SD Replay is not on program here).
        let (cams, frames) = (of(cam), of(frame.unwrap()));
        assert_eq!(cams.len(), 13, "stall {stall}: {cams:?}");
        assert!(close(cams[5], scaled(WINDOW, 1.04)));
        assert_eq!(cams[11], FULL);
        assert!(close(cams[12], WINDOW));
        assert_eq!(frames.len(), 14, "placed, 12 steps, put back");
        assert!(close(frames[12], around(FULL, 6.0)) && close(frames[13], WINDOW));
        assert!(!w.item("SD Replay", FRAME).unwrap().enabled, "off again");
        let least = if stall { Duration::from_millis(900 + 360) } else { Duration::from_millis(360) };
        assert!(took >= least, "stall {stall}: {took:?}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn without_a_camera_in_sd_replay_nothing_moves() {
    let fake = Fake::start(None).await;
    let mut cfg = fake.config("");
    cfg.camera_source = None;
    let obs = connect_with(cfg, fast());
    connected(&obs).await;
    obs.send(Cmd::SetupScenes);
    until(&obs, |u| matches!(u, Update::SetupDone(_))).await;
    assert!(fake.w().item("SD Replay", FRAME).is_none(), "no border without a camera");
    let before = fake.w().log.len();
    obs.send(grow(200, 700, WHITE_6));
    until(&obs, |u| *u == Update::CameraGrown { ok: false }).await;
    assert!(fake.w().batches.is_empty());
    assert!(!fake.w().log[before..].iter().any(|(t, _)| t == "SetSceneItemTransform"));

    // The camera chosen but not in SD Replay (setup never ran with it): the same.
    let fake = Fake::start(None).await;
    let obs = connect_with(fake.config(""), fast());
    connected(&obs).await;
    obs.send(grow(200, 700, WHITE_6));
    until(&obs, |u| *u == Update::CameraGrown { ok: false }).await;
    assert!(fake.w().batches.is_empty() && fake.w().of("SetSceneItemTransform").is_empty());
}

/// An OBS set up before the border existed: SD Replay with the clip, the camera on its window
/// and the overlay, on program as `program`.
async fn old_setup(program: &str) -> Fake {
    let fake = Fake::start(None).await;
    {
        let mut w = fake.w();
        w.scenes.extend(["SD Live".to_string(), "SD Replay".to_string()]);
        w.inputs.extend(["SD Replay Clip".to_string(), "SD Overlay".to_string()]);
        w.items.insert("SD Replay".into(), vec![]);
        w.add_item("SD Replay", "SD Replay Clip", json!({}));
        let t = json!({ "positionX": WINDOW[0], "positionY": WINDOW[1], "boundsWidth": WINDOW[2], "boundsHeight": WINDOW[3], "boundsType": "OBS_BOUNDS_SCALE_OUTER", "cropToBounds": true });
        w.add_item("SD Replay", "ATEM", t);
        w.add_item("SD Replay", "SD Overlay", json!({}));
        w.program = program.into();
    }
    fake
}

/// The border: created off, below the camera, on its window.
fn border_in_place(fake: &Fake) {
    let w = fake.w();
    assert_eq!(w.stack("SD Replay"), ["SD Replay Clip", FRAME, "ATEM", "SD Overlay"]);
    let f = w.item("SD Replay", FRAME).unwrap();
    assert!(!f.enabled, "off");
    assert!(close(bx(&f.transform), WINDOW) && f.transform["boundsType"] == "OBS_BOUNDS_STRETCH");
    let made = w.of("CreateInput").into_iter().find(|d| d["inputName"] == FRAME).expect("created");
    assert_eq!((made["sceneItemEnabled"].clone(), made["inputKind"].clone()), (json!(false), json!("color_source_v3")), "created disabled");
    // Created, then ordered, then placed.
    let types: Vec<&str> = w.log.iter().map(|(t, _)| t.as_str()).collect();
    let at = |ty: &str| types.iter().position(|t| *t == ty).unwrap();
    assert!(at("CreateInput") < at("SetSceneItemIndex") && at("SetSceneItemIndex") < at("SetSceneItemTransform"), "{types:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn an_older_setup_gets_the_border_on_connect_while_sd_replay_is_off_program() {
    let fake = old_setup("SD Live").await;
    let obs = connect_with(fake.config(""), fast());
    connected(&obs).await;
    eventually(&fake, |w| w.item("SD Replay", FRAME).is_some_and(|f| f.transform.get("boundsType").is_some())).await;
    border_in_place(&fake);
    // Once: the next replay's prepare adds nothing.
    let n = fake.w().log.len();
    obs.send(Cmd::SaveReplay(ReplayAsk { since_anchor_ms: 0, hold: true }));
    until(&obs, |u| *u == Update::ReplayPrepared).await;
    assert!(!fake.w().log[n..].iter().any(|(t, _)| t == "GetSceneItemList" || t.starts_with("Create")));
}

#[tokio::test(flavor = "multi_thread")]
async fn on_program_sd_replay_the_border_waits_for_an_off_air_prepare() {
    let fake = old_setup("SD Replay").await;
    let obs = connect_with(fake.config(""), fast());
    connected(&obs).await;
    tokio::time::sleep(Duration::from_millis(150)).await;
    assert!(fake.w().item("SD Replay", FRAME).is_none(), "nothing made while SD Replay is on air");
    assert!(fake.w().of("CreateInput").is_empty());
    // Back on SD Live; the next replay is prepared off air: the border is made then.
    fake.w().program = "SD Live".into();
    fake.event("CurrentProgramSceneChanged", json!({ "sceneName": "SD Live" }));
    until(&obs, |u| *u == Update::ProgramScene("SD Live".into())).await;
    obs.send(Cmd::SaveReplay(ReplayAsk { since_anchor_ms: 0, hold: true }));
    until(&obs, |u| *u == Update::ReplayPrepared).await;
    border_in_place(&fake);
    assert_eq!(fake.w().program, "SD Live", "made off air");
}

/// Puts SD Replay on program and waits until the crate has heard it.
async fn on_replay(fake: &Fake, obs: &Obs) {
    obs.send(Cmd::Scene(ObsScene::Replay));
    until(obs, |u| *u == Update::ProgramScene("SD Replay".into())).await;
    assert_eq!(fake.w().program, "SD Replay");
}

#[tokio::test(flavor = "multi_thread")]
async fn both_items_go_back_only_once_sd_replay_is_off_program() {
    let fake = Fake::start(None).await;
    let obs = set_up(&fake).await;
    on_replay(&fake, &obs).await;
    obs.send(grow(200, 700, WHITE_6));
    until(&obs, |u| *u == Update::CameraGrown { ok: true }).await;
    let grown = fake.w().of("SetSceneItemTransform").len();
    tokio::time::sleep(Duration::from_millis(150)).await;
    // Still on SD Replay: full frame, the border on and off screen (putting them back would show).
    assert_eq!(camera(&fake), FULL);
    assert!(fake.w().item("SD Replay", FRAME).unwrap().enabled);
    assert_eq!(fake.w().of("SetSceneItemTransform").len(), grown);
    // The app cuts to SD Live: both back, the border off, once.
    obs.send(Cmd::Scene(ObsScene::Live));
    eventually(&fake, |w| close(bx(&w.transform("SD Replay", "ATEM")), WINDOW) && close(bx(&w.transform("SD Replay", FRAME)), WINDOW)).await;
    tokio::time::sleep(Duration::from_millis(150)).await;
    let w = fake.w();
    assert!(!w.item("SD Replay", FRAME).unwrap().enabled);
    let tail: Vec<&str> = w.log.iter().map(|(t, _)| t.as_str()).filter(|t| *t == "SetCurrentProgramScene" || t.starts_with("SetSceneItem")).collect();
    assert_eq!(tail[tail.len() - 4..], ["SetCurrentProgramScene", "SetSceneItemEnabled", "SetSceneItemTransform", "SetSceneItemTransform"], "after the cut, the border off first");
    assert_eq!(w.of("SetSceneItemTransform").len(), grown + 2, "put back once");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_cut_before_the_grow_ends_puts_it_back_when_it_ends() {
    let fake = Fake::start(None).await;
    let obs = set_up(&fake).await;
    on_replay(&fake, &obs).await;
    fake.w().stall.insert("RequestBatch".into());
    obs.send(grow(0, 100, WHITE_6));
    eventually(&fake, |w| !w.batches.is_empty()).await;
    // OBS is on SD Live while the batch (here: unanswered) still runs: nothing moves yet.
    obs.send(Cmd::Scene(ObsScene::Live));
    until(&obs, |u| *u == Update::ProgramScene("SD Live".into())).await;
    assert!(close(camera(&fake), WINDOW));
    until(&obs, |u| *u == Update::CameraGrown { ok: true }).await;
    eventually(&fake, |w| close(bx(&w.transform("SD Replay", "ATEM")), WINDOW) && !w.item("SD Replay", FRAME).unwrap().enabled).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_grow_never_put_back_is_put_back_before_the_next_replay_goes_on_air() {
    let fake = Fake::start(None).await;
    let obs = set_up(&fake).await;
    on_replay(&fake, &obs).await;
    obs.send(grow(0, 100, WHITE_6));
    until(&obs, |u| *u == Update::CameraGrown { ok: true }).await;
    // The switch to SD Live happened in OBS without a word to the crate.
    fake.w().program = "SD Live".into();
    let before = fake.w().log.len();
    obs.send(Cmd::SaveReplay(ReplayAsk::default()));
    until(&obs, |u| *u == Update::ReplaySaved).await;
    {
        let w = fake.w();
        let types: Vec<&str> = w.log[before..].iter().map(|(t, _)| t.as_str()).collect();
        let put_back = types.iter().position(|t| *t == "SetSceneItemEnabled").expect("put back");
        let on_air = types.iter().position(|t| *t == "SetCurrentProgramScene").expect("on air");
        assert!(put_back < on_air, "{types:?}");
        assert!(close(bx(&w.transform("SD Replay", "ATEM")), WINDOW) && !w.item("SD Replay", FRAME).unwrap().enabled);
    }
    // Confirmed: the replay after it sends no restore.
    obs.send(Cmd::Scene(ObsScene::Live));
    until(&obs, |u| *u == Update::ProgramScene("SD Live".into())).await;
    let before = fake.w().log.len();
    obs.send(Cmd::SaveReplay(ReplayAsk::default()));
    until(&obs, |u| *u == Update::ReplaySaved).await;
    assert!(!fake.w().log[before..].iter().any(|(t, _)| t.starts_with("SetSceneItem")));
}

#[tokio::test(flavor = "multi_thread")]
async fn not_connected_the_grow_answers_at_once() {
    let fake = Fake::start(None).await;
    let mut cfg = fake.config("");
    cfg.port = 1; // nothing listens there
    let obs = connect_with(cfg, fast());
    until(&obs, |u| matches!(u, Update::Status(sd_obs::Status::Unreachable))).await;
    obs.send(grow(200, 700, WHITE_6));
    until(&obs, |u| *u == Update::CameraGrown { ok: false }).await;
}
