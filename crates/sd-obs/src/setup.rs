//! "Set up OBS for me": create the SD scenes and sources that are missing, then lay out every SD
//! scene, new or already there, against OBS's real canvas so each item lines up with the overlay.
//!
//! The overlay renders at its design size and is scaled to fit the canvas, centred ([`Map`]);
//! everything else is placed through the same mapping. Running it again re-applies the layout
//! and creates nothing. No request ever names a scene or input that does not start with "SD "
//! (the one exception is the camera, which is only referenced as the source of a new scene item
//! inside an SD scene), and only the transforms and order of items inside SD scenes change, plus
//! the `file` of Stream Desk's own "SD Safe Slate" when it is not the configured slate.

use std::collections::HashSet;

use sd_model::ObsScene;
use serde_json::{Value, json};

use crate::conn::{Conn, REPLAY_CLIP};
use crate::{Rect, SetupReport, Update};

pub(crate) const OVERLAY: &str = "SD Overlay";
pub(crate) const OVERLAY_URL: &str = "http://127.0.0.1:4777/overlay/index.html#obs";
pub(crate) const SLATE: &str = "SD Safe Slate";
/// Cover the window: no bars, the overflow cut off by `cropToBounds`.
pub(crate) const COVER: &str = "OBS_BOUNDS_SCALE_OUTER";
/// Fit inside the window, keeping the aspect ratio.
pub(crate) const FIT: &str = "OBS_BOUNDS_SCALE_INNER";
/// The position is the item's top-left corner (`OBS_ALIGN_LEFT | OBS_ALIGN_TOP`).
const TOP_LEFT: u32 = 5;
/// Centred inside the bounds.
const CENTRE: u32 = 0;

pub(crate) async fn run(conn: Conn) {
    conn.sh.emit(match setup(&conn).await {
        Ok(r) => Update::SetupDone(r),
        Err(e) => Update::SetupFailed(e),
    });
}

/// Overlay pixels to canvas pixels: one uniform scale, centred (letterboxed or pillarboxed when
/// the canvas is not the overlay's shape).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Map {
    scale: f64,
    ox: f64,
    oy: f64,
}

impl Map {
    pub fn new(canvas: (u32, u32), overlay: (u32, u32)) -> Result<Map, String> {
        let (cw, ch) = (f64::from(canvas.0), f64::from(canvas.1));
        let (ow, oh) = (f64::from(overlay.0), f64::from(overlay.1));
        if cw < 1.0 || ch < 1.0 {
            return Err(format!("OBS reported a canvas of {}x{}", canvas.0, canvas.1));
        }
        if ow < 1.0 || oh < 1.0 {
            return Err(format!("The overlay size {}x{} is not usable", overlay.0, overlay.1));
        }
        let scale = (cw / ow).min(ch / oh);
        Ok(Map { scale, ox: (cw - ow * scale) / 2.0, oy: (ch - oh * scale) / 2.0 })
    }

    /// Canvas pixels per overlay pixel.
    pub fn scale(&self) -> f64 {
        self.scale
    }

    pub fn rect(&self, r: Rect) -> Rect {
        Rect::new(self.ox + r.x * self.scale, self.oy + r.y * self.scale, r.w * self.scale, r.h * self.scale)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Fill {
    /// Cover the box (`OBS_BOUNDS_SCALE_OUTER` cropped to it).
    Cover,
    /// Fit inside the box.
    Fit,
    /// Fill the box exactly (the replay border).
    Stretch,
}

/// One item an SD scene should hold, bottom of the stack first.
pub(crate) struct Want {
    pub source: String,
    /// How to create the input if OBS has none by that name; `None` for the camera, which is
    /// only ever referenced.
    pub create: Option<(&'static str, Value)>,
    pub place: Rect,
    pub fill: Fill,
    /// Kept disabled (the replay border): created so, and switched off again on a repair.
    pub hidden: bool,
}

pub(crate) fn transform(r: Rect, bounds: &str, crop: bool) -> Value {
    let mut t = json!({
        "positionX": r.x, "positionY": r.y, "rotation": 0.0, "alignment": TOP_LEFT,
        "boundsType": bounds, "boundsAlignment": CENTRE, "boundsWidth": r.w.max(1.0), "boundsHeight": r.h.max(1.0),
    });
    if crop {
        t["cropToBounds"] = Value::Bool(true);
    }
    t
}

pub(crate) struct Ctx<'a> {
    pub conn: &'a Conn,
    pub inputs: HashSet<String>,
    pub report: SetupReport,
    /// OBS accepted `cropToBounds` (true until it rejects one).
    crop_ok: bool,
}

fn fail(what: &str) -> impl Fn(crate::proto::RpcError) -> String + '_ {
    move |e| format!("{what}: {e}")
}

fn item_id(v: &Value) -> Result<i64, String> {
    v["sceneItemId"].as_i64().ok_or_else(|| "OBS gave no scene item id".to_string())
}

impl Ctx<'_> {
    pub(crate) async fn call(&self, ty: &str, data: Value, what: &str) -> Result<Value, String> {
        self.conn.rpc.call(ty, data).await.map_err(fail(what))
    }

    /// The scene's items, bottom first, as (source name, item id).
    async fn items(&self, scene: &str) -> Result<Vec<(String, i64)>, String> {
        let v = self.call("GetSceneItemList", json!({ "sceneName": scene }), &format!("Could not read the items of {scene}")).await?;
        let mut list: Vec<(i64, String, i64)> = v["sceneItems"]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|i| Some((i["sceneItemIndex"].as_i64().unwrap_or(0), i["sourceName"].as_str()?.to_string(), i["sceneItemId"].as_i64()?)))
                    .collect()
            })
            .unwrap_or_default();
        list.sort_by_key(|(index, _, _)| *index);
        Ok(list.into_iter().map(|(_, s, id)| (s, id)).collect())
    }

    /// Put `w` in `scene`: a new input the first time, a reference to it afterwards.
    async fn add(&mut self, scene: &str, w: &Want) -> Result<i64, String> {
        debug_assert!(scene.starts_with("SD "));
        let name = w.source.as_str();
        if self.inputs.contains(name) {
            if w.create.is_some() && !self.report.existing_sources.iter().chain(&self.report.created_sources).any(|s| s == name) {
                self.report.existing_sources.push(name.to_string());
            }
            let mut req = json!({ "sceneName": scene, "sourceName": name });
            if w.hidden {
                req["sceneItemEnabled"] = Value::Bool(false);
            }
            return item_id(&self.call("CreateSceneItem", req, &format!("Could not add {name} to {scene}")).await?);
        }
        let Some((kind, settings)) = &w.create else {
            return Err(format!("{name} is not an input in OBS"));
        };
        debug_assert!(name.starts_with("SD "));
        let mut req = json!({ "sceneName": scene, "inputName": name, "inputKind": kind, "inputSettings": settings });
        if w.hidden {
            req["sceneItemEnabled"] = Value::Bool(false);
        }
        let v = self.call("CreateInput", req, &format!("Could not create {name}")).await?;
        self.inputs.insert(name.to_string());
        self.report.created_sources.push(name.to_string());
        item_id(&v)
    }

    /// Position one item. A cover that OBS refuses (no `cropToBounds`) is retried as a fit, so
    /// the picture stays inside its window.
    async fn place(&mut self, scene: &str, id: i64, r: Rect, fill: Fill) -> Result<(), String> {
        let req = |t: Value| json!({ "sceneName": scene, "sceneItemId": id, "sceneItemTransform": t });
        let what = format!("Could not position an item in {scene}");
        if fill == Fill::Stretch {
            return self.call("SetSceneItemTransform", req(transform(r, crate::grow::STRETCH, false)), &what).await.map(drop);
        }
        if fill == Fill::Cover && self.crop_ok {
            if self.conn.rpc.call("SetSceneItemTransform", req(transform(r, COVER, true))).await.is_ok() {
                return Ok(());
            }
            self.crop_ok = false;
            self.report.notes.push("This OBS does not accept cropping a source to its box: pictures were fitted inside their windows instead, so thin bars may show".into());
        }
        self.call("SetSceneItemTransform", req(transform(r, FIT, false)), &what).await.map(drop)
    }

    /// Make `scene` hold `wants` (bottom first), placed and stacked in that order on top of
    /// anything else in it. Items for other sources are left where they are.
    pub(crate) async fn lay_out(&mut self, scene: &str, wants: &[Want], existed: bool) -> Result<(), String> {
        let items = if existed { self.items(scene).await? } else { Vec::new() };
        let mut count = items.len();
        let mut ids = Vec::with_capacity(wants.len());
        for w in wants {
            let same: Vec<i64> = items.iter().filter(|(s, _)| *s == w.source).map(|(_, id)| *id).collect();
            let id = match same.first() {
                Some(id) => {
                    if same.len() > 1 {
                        self.report.notes.push(format!(
                            "{scene} holds {} items for {}: the lowest one was laid out, the others were left as they are",
                            same.len(),
                            w.source
                        ));
                    }
                    *id
                }
                None => {
                    let id = self.add(scene, w).await?;
                    count += 1;
                    if existed {
                        self.report.added_items.push(format!("{} in {scene}", w.source));
                    }
                    id
                }
            };
            if w.hidden {
                let req = json!({ "sceneName": scene, "sceneItemId": id, "sceneItemEnabled": false });
                self.call("SetSceneItemEnabled", req, &format!("Could not switch off {} in {scene}", w.source)).await?;
            }
            self.place(scene, id, w.place, w.fill).await?;
            ids.push(id);
        }
        // Each in turn to the top: the wanted items end up stacked in order above the rest.
        let top = count.saturating_sub(1);
        for id in ids {
            let req = json!({ "sceneName": scene, "sceneItemId": id, "sceneItemIndex": top });
            self.call("SetSceneItemIndex", req, &format!("Could not order the items of {scene}")).await?;
        }
        if existed {
            self.report.repaired_scenes.push(scene.to_string());
        }
        Ok(())
    }
}

/// What each SD scene holds, bottom first, in canvas pixels.
fn plan(scene: ObsScene, m: &Map, canvas: (u32, u32), cfg: &crate::Config, camera: Option<&str>) -> Vec<Want> {
    let (ow, oh) = cfg.overlay_size;
    let overlay_area = m.rect(Rect::new(0.0, 0.0, f64::from(ow), f64::from(oh)));
    let overlay = Want {
        source: OVERLAY.into(),
        create: Some(("browser_source", json!({ "url": OVERLAY_URL, "width": ow, "height": oh }))),
        place: overlay_area,
        fill: Fill::Fit,
        hidden: false,
    };
    let cam = |place: Rect| camera.map(|c| Want { source: c.to_string(), create: None, place, fill: Fill::Cover, hidden: false });
    match scene {
        ObsScene::Live => cam(overlay_area).into_iter().chain([overlay]).collect(),
        ObsScene::Replay => {
            let clip = Want {
                source: REPLAY_CLIP.into(),
                create: Some((
                    "ffmpeg_source",
                    json!({ "local_file": "", "is_local_file": true, "speed_percent": crate::replay_speed(cfg.replay_speed_pct), "looping": false, "close_when_inactive": false }),
                )),
                place: m.rect(cfg.clip_window),
                fill: Fill::Cover,
                hidden: false,
            };
            // The border of the way back (`grow.rs`): directly below the camera, off, on its window.
            let frame = camera.map(|_| Want {
                source: crate::grow::FRAME.into(),
                create: Some((crate::grow::FRAME_KIND, crate::grow::frame_settings(0xFF_FF_FF))),
                place: m.rect(cfg.camera_window),
                fill: Fill::Stretch,
                hidden: true,
            });
            [Some(clip), frame, cam(m.rect(cfg.camera_window)), Some(overlay)].into_iter().flatten().collect()
        }
        ObsScene::Safe => vec![Want {
            source: SLATE.into(),
            create: Some(("image_source", json!({ "file": cfg.safe_slate.to_string_lossy() }))),
            place: Rect::new(0.0, 0.0, f64::from(canvas.0), f64::from(canvas.1)),
            fill: Fill::Cover,
            hidden: false,
        }],
    }
}

async fn setup(conn: &Conn) -> Result<SetupReport, String> {
    let video = conn.rpc.call("GetVideoSettings", Value::Null).await.map_err(fail("Could not read the canvas size"))?;
    let dim = |k: &str| video[k].as_u64().and_then(|n| u32::try_from(n).ok()).unwrap_or(0);
    let canvas = (dim("baseWidth"), dim("baseHeight"));
    let cfg = &conn.sh.cfg;
    let m = Map::new(canvas, cfg.overlay_size)?;
    let list = conn.rpc.call("GetSceneList", Value::Null).await.map_err(fail("Could not read the scene list"))?;
    let scenes: HashSet<String> = names(&list["scenes"], "sceneName");
    let inp = conn.rpc.call("GetInputList", Value::Null).await.map_err(fail("Could not read the input list"))?;
    let mut cx = Ctx { conn, inputs: names(&inp["inputs"], "inputName"), report: SetupReport { canvas, ..SetupReport::default() }, crop_ok: true };

    let camera = match &cfg.camera_source {
        None => {
            cx.report.notes.push("No camera source chosen: SD Live and SD Replay were laid out without a camera".into());
            None
        }
        Some(c) if !cx.inputs.contains(c) => {
            cx.report.notes.push(format!("Camera source \"{c}\" was not found in OBS: SD Live and SD Replay were laid out without a camera"));
            None
        }
        Some(c) => Some(c.as_str()),
    };
    // The slate input is Stream Desk's own: when it is already there, point it at the current
    // pack's slate (a new meet's pack would otherwise leave the old meet's slate under Panic).
    if cx.inputs.contains(SLATE) {
        update_slate(&mut cx, cfg).await?;
    }
    for s in [ObsScene::Live, ObsScene::Replay, ObsScene::Safe] {
        let n = s.name();
        let existed = scenes.contains(n);
        if existed {
            cx.report.existing_scenes.push(n.to_string());
        } else {
            cx.call("CreateScene", json!({ "sceneName": n }), &format!("Could not create {n}")).await?;
            cx.report.created_scenes.push(n.to_string());
        }
        cx.lay_out(n, &plan(s, &m, canvas, cfg, camera), existed).await?;
    }
    // Laid out with the camera: the replay border is in place.
    conn.sh.state().grow.frame_checked = camera.is_some();
    mute_clip(&mut cx).await?;
    crate::clean::set_up(&mut cx, &m, camera, &scenes).await?;
    Ok(cx.report)
}

/// A replay's sound (slowed or not) must not reach the stream. Muted once, then left alone.
async fn mute_clip(cx: &mut Ctx<'_>) -> Result<(), String> {
    if !cx.inputs.contains(REPLAY_CLIP) {
        return Ok(());
    }
    let v = cx.call("GetInputMute", json!({ "inputName": REPLAY_CLIP }), &format!("Could not read the mute state of {REPLAY_CLIP}")).await?;
    if v["inputMuted"].as_bool() == Some(true) {
        return Ok(());
    }
    cx.call("SetInputMute", json!({ "inputName": REPLAY_CLIP, "inputMuted": true }), &format!("Could not mute {REPLAY_CLIP}")).await?;
    cx.report.muted_sources.push(REPLAY_CLIP.to_string());
    Ok(())
}

/// The same file whichever separator OBS stored it with.
pub(crate) fn same_file(a: &str, b: &str) -> bool {
    a.replace('\\', "/") == b.replace('\\', "/")
}

/// Sets the existing "SD Safe Slate" input's `file` to `cfg.safe_slate` when it differs, and
/// says so in the report's notes. An empty `safe_slate` (no pack) leaves it as it is.
async fn update_slate(cx: &mut Ctx<'_>, cfg: &crate::Config) -> Result<(), String> {
    let want = cfg.safe_slate.to_string_lossy().into_owned();
    if want.is_empty() {
        return Ok(());
    }
    let v = cx.call("GetInputSettings", json!({ "inputName": SLATE }), &format!("Could not read the settings of {SLATE}")).await?;
    let have = v["inputSettings"]["file"].as_str().unwrap_or_default();
    if same_file(have, &want) {
        return Ok(());
    }
    let req = json!({ "inputName": SLATE, "inputSettings": { "file": want }, "overlay": true });
    cx.call("SetInputSettings", req, &format!("Could not update {SLATE}")).await?;
    cx.report.notes.push(format!("{SLATE} now shows the theme pack's safe slate ({want})"));
    Ok(())
}

fn names(v: &Value, key: &str) -> HashSet<String> {
    v.as_array().map(|a| a.iter().filter_map(|i| i[key].as_str().map(String::from)).collect()).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_16_9_canvas_maps_one_to_one_and_a_taller_one_letterboxes() {
        let m = Map::new((1920, 1080), (1920, 1080)).unwrap();
        assert_eq!(m.rect(crate::CLIP_WINDOW), crate::CLIP_WINDOW);
        let m = Map::new((2881, 1801), (1920, 1080)).unwrap();
        let r = m.rect(Rect::new(0.0, 0.0, 1920.0, 1080.0));
        assert!((r.w - 2881.0).abs() < 1e-9 && (r.h - 1620.5625).abs() < 1e-9 && r.x == 0.0 && (r.y - 90.21875).abs() < 1e-9, "{r:?}");
        // A wider canvas pillarboxes.
        let r = Map::new((2560, 1080), (1920, 1080)).unwrap().rect(Rect::new(0.0, 0.0, 1920.0, 1080.0));
        assert_eq!(r, Rect::new(320.0, 0.0, 1920.0, 1080.0));
        assert!(Map::new((0, 1080), (1920, 1080)).is_err());
    }
}
