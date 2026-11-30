//! `Cmd::GrowCamera`: the way back from a replay where the live picture grows
//! (`design/contract-v1-extensions.md`, "Replay exit"). One animation of SD Replay's camera item
//! from its window (`Config::camera_window`, through setup's [`Map`]):
//! - the lift, over `lift_ms` (the pack's `clearMs`, while its graphics fade): the window scales
//!   to [`LIFT_SCALE`] about its own centre, cubic ease-out, and the border ("SD Replay Frame",
//!   a colour source stretched to its box, directly below the camera) grows from nothing to its
//!   thickness around it;
//! - the grow, over `ms`: from the lifted window to the whole canvas, quintic ease in and out
//!   ([`ease`]: a slow start, a fast middle, a soft landing); the border keeps its thickness
//!   around the picture and so ends off screen.
//!
//! The replay and the live picture show the same camera, so the border is what makes the edge of
//! the growing picture visible. One step per OBS video frame: ONE `RequestBatch` run
//! `SerialFrame`, each frame's transforms followed by a one-frame `Sleep` (the last one too, so the
//! full frame has been rendered before the answer), and nothing depends on the socket's timing.
//! A batch OBS refuses or does not answer in time falls back to the same steps as plain requests
//! about every [`FALLBACK_STEP`]. The camera keeps the fill setup gave it (cover cropped to its
//! box, or fit).
//!
//! The border item is idle DISABLED, on the camera's window, directly below it: nothing of it can
//! show in a replay. Setup makes it; an OBS set up before it existed gets it lazily, only while SD
//! Replay is not on program ([`ensure_frame`]: on connect and in a replay's off-air prepare),
//! created disabled, ordered and placed. Without it the grow runs without a border.
//!
//! Both items must be back (camera in its window, border disabled behind it) before any later
//! replay is seen, but never while SD Replay is still on program right after a grow (it would
//! visibly snap back): once a grow is done and any other scene is on program ([`on_program`], or
//! at the end of the grow when the app already cut), and again, defensively, before a replay puts
//! SD Replay on program ([`before_show`]).

use std::time::Duration;

use sd_model::ObsScene;
use serde_json::{Value, json};

use crate::conn::Conn;
use crate::setup::{COVER, FIT, Map, transform};
use crate::{Border, Rect, Update};

/// The border's input and scene item in SD Replay.
pub(crate) const FRAME: &str = "SD Replay Frame";
/// The border's input kind: a plain colour.
pub(crate) const FRAME_KIND: &str = "color_source_v3";
/// The border fills its box exactly.
pub(crate) const STRETCH: &str = "OBS_BOUNDS_STRETCH";
/// The camera's size at the end of the lift.
pub const LIFT_SCALE: f64 = 1.04;
/// `RequestBatchExecutionType::SerialFrame`: one frame per `Sleep { sleepFrames: 1 }`.
const SERIAL_FRAME: u8 = 1;
/// The fallback's step: about one frame at 30 fps.
pub(crate) const FALLBACK_STEP: Duration = Duration::from_millis(33);
/// The frame rate assumed when OBS does not report a usable one.
const FPS_UNKNOWN: f64 = 30.0;

/// SD Replay's camera item as setup placed it (its id, its window on the canvas, its fill) and
/// the border item, when the grow uses one.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Placed {
    id: i64,
    window: Rect,
    cover: bool,
    frame: Option<i64>,
}

fn scene() -> &'static str {
    ObsScene::Replay.name()
}

impl Placed {
    fn camera(&self, r: Rect) -> (&'static str, Value) {
        let t = if self.cover { transform(r, COVER, true) } else { transform(r, FIT, false) };
        ("SetSceneItemTransform", json!({ "sceneName": scene(), "sceneItemId": self.id, "sceneItemTransform": t }))
    }
}

fn frame_at(id: i64, r: Rect) -> (&'static str, Value) {
    ("SetSceneItemTransform", json!({ "sceneName": scene(), "sceneItemId": id, "sceneItemTransform": transform(r, STRETCH, false) }))
}

fn enable(id: i64, on: bool) -> (&'static str, Value) {
    ("SetSceneItemEnabled", json!({ "sceneName": scene(), "sceneItemId": id, "sceneItemEnabled": on }))
}

/// OBS's colour setting for `0xRRGGBB`: opaque ABGR.
pub(crate) fn abgr(rgb: u32) -> u32 {
    let (r, g, b) = ((rgb >> 16) & 0xFF, (rgb >> 8) & 0xFF, rgb & 0xFF);
    0xFF00_0000 | (b << 16) | (g << 8) | r
}

/// The border input's settings: `rgb`, any size (it is stretched to its box).
pub(crate) fn frame_settings(rgb: u32) -> Value {
    json!({ "color": abgr(rgb), "width": 16, "height": 16 })
}

/// What the grow left behind (in `conn::State`).
#[derive(Debug, Default)]
pub(crate) struct Grow {
    /// The items have moved (or are moving) and are not confirmed back.
    pub grown: Option<Placed>,
    /// The batch or the fallback is still moving them.
    pub running: bool,
    /// A replay is about to show while the grow still runs: put them back as soon as it ends,
    /// whatever is on program.
    force: bool,
    /// A restore from [`on_program`] is in flight (the event and our own switch both report it).
    restoring: bool,
    /// [`ensure_frame`] has seen the border in place on this connection (or setup made it).
    pub frame_checked: bool,
}

/// Quintic ease in and out on 0..=1: a slower start and a softer landing than cubic, the speed
/// in the middle.
pub(crate) fn ease(t: f64) -> f64 {
    let t = t.clamp(0.0, 1.0);
    if t < 0.5 { 16.0 * t.powi(5) } else { 1.0 - (-2.0 * t + 2.0).powi(5) / 2.0 }
}

/// Cubic ease-out on 0..=1, for the lift.
pub(crate) fn ease_out(t: f64) -> f64 {
    1.0 - (1.0 - t.clamp(0.0, 1.0)).powi(3)
}

/// Steps for `ms` at `fps`: one per frame, at least one (none for 0 ms).
pub(crate) fn steps(ms: u32, fps: f64) -> u32 {
    if ms == 0 {
        return 0;
    }
    ((f64::from(ms) * fps / 1000.0).round() as u32).max(1)
}

/// `r` scaled by `s` about its centre.
pub(crate) fn scaled(r: Rect, s: f64) -> Rect {
    let (w, h) = (r.w * s, r.h * s);
    Rect::new(r.x - (w - r.w) / 2.0, r.y - (h - r.h) / 2.0, w, h)
}

/// `r` grown by `t` on every side.
pub(crate) fn around(r: Rect, t: f64) -> Rect {
    Rect::new(r.x - t, r.y - t, r.w + 2.0 * t, r.h + 2.0 * t)
}

/// Each frame's camera rect and border thickness, in canvas pixels: `lift` frames of lift, then
/// `grow` frames of grow. The lift ends exactly at [`LIFT_SCALE`] and `thick`; the last grow frame
/// is exactly `full`.
pub(crate) fn path(window: Rect, full: Rect, lift: u32, grow: u32, thick: f64) -> Vec<(Rect, f64)> {
    let mut out = Vec::with_capacity((lift + grow) as usize);
    for i in 1..=lift {
        let e = if i == lift { 1.0 } else { ease_out(f64::from(i) / f64::from(lift)) };
        out.push((scaled(window, 1.0 + (LIFT_SCALE - 1.0) * e), thick * e));
    }
    let top = scaled(window, LIFT_SCALE);
    for j in 1..=grow {
        let r = if j == grow {
            full
        } else {
            let e = ease(f64::from(j) / f64::from(grow));
            let mix = |a: f64, b: f64| a + (b - a) * e;
            Rect::new(mix(top.x, full.x), mix(top.y, full.y), mix(top.w, full.w), mix(top.h, full.h))
        };
        out.push((r, thick));
    }
    out
}

/// `Cmd::GrowCamera`. Answers `CameraGrown` only once the batch's response is in (OBS sends it
/// after the last frame) or the fallback's last step is confirmed: the app cuts on it. `ok` is
/// false when nothing could be animated (no camera item, OBS did not answer, Panic) or a step
/// failed.
pub(crate) async fn grow(conn: Conn, lift_ms: u32, ms: u32, border: Option<Border>) {
    let ok = run(&conn, lift_ms, ms, border).await;
    conn.sh.emit(Update::CameraGrown { ok });
    let due = {
        let mut st = conn.sh.state();
        st.grow.running = false;
        let force = std::mem::take(&mut st.grow.force);
        st.grow.grown.is_some() && (force || st.program.as_deref() != Some(scene()))
    };
    // The app has already cut away (it does not wait past its deadline): put them back now.
    if due {
        restore(&conn).await;
    }
}

/// One request: its type and data.
type Req = (&'static str, Value);

/// The requests that start the border (its colour, on the window behind the camera, enabled:
/// still hidden) and each frame's requests.
fn plan(placed: &Placed, border: Option<Border>, path: &[(Rect, f64)]) -> (Vec<Req>, Vec<Vec<Req>>) {
    let mut start = Vec::new();
    if let (Some(f), Some(b)) = (placed.frame, border) {
        start.push(("SetInputSettings", json!({ "inputName": FRAME, "inputSettings": { "color": abgr(b.rgb) }, "overlay": true })));
        start.push(frame_at(f, placed.window));
        start.push(enable(f, true));
    }
    let frames = path
        .iter()
        .map(|(r, t)| {
            let mut v = vec![placed.camera(*r)];
            if let Some(f) = placed.frame {
                v.push(frame_at(f, around(*r, *t)));
            }
            v
        })
        .collect();
    (start, frames)
}

async fn run(conn: &Conn, lift_ms: u32, ms: u32, border: Option<Border>) -> bool {
    if conn.sh.state().panic {
        return false;
    }
    let Some((mut placed, canvas, fps, m)) = find(conn).await else { return false };
    if border.is_none() {
        placed.frame = None;
    }
    {
        let mut st = conn.sh.state();
        st.grow.grown = Some(placed.clone());
        st.grow.running = true;
    }
    let full = Rect::new(0.0, 0.0, f64::from(canvas.0), f64::from(canvas.1));
    let thick = border.filter(|_| placed.frame.is_some()).map_or(0.0, |b| f64::from(b.px) * m.scale());
    let walk = path(placed.window, full, steps(lift_ms, fps), steps(ms, fps).max(1), thick);
    let (start, frames) = plan(&placed, border, &walk);
    let mut requests = start.clone();
    for f in &frames {
        requests.extend(f.iter().cloned());
        requests.push(("Sleep", json!({ "sleepFrames": 1 })));
    }
    let timeout = conn.sh.tune.request_timeout + Duration::from_millis(u64::from(lift_ms) + u64::from(ms));
    match conn.rpc.batch(SERIAL_FRAME, &requests, timeout).await {
        Ok(results) if results.len() == requests.len() && results.iter().all(Result::is_ok) => return true,
        _ => {}
    }
    // Refused or unanswered: the same motion in plain requests, a step about every 33 ms.
    let per_s = 1000.0 / FALLBACK_STEP.as_millis() as f64;
    let walk = path(placed.window, full, steps(lift_ms, per_s), steps(ms, per_s).max(1), thick);
    let (start, frames) = plan(&placed, border, &walk);
    for (ty, data) in start {
        if conn.rpc.call(ty, data).await.is_err() {
            return false;
        }
    }
    for (i, f) in frames.into_iter().enumerate() {
        if i > 0 {
            tokio::time::sleep(FALLBACK_STEP).await;
        }
        if conn.sh.state().panic {
            return false;
        }
        for (ty, data) in f {
            if conn.rpc.call(ty, data).await.is_err() {
                return false;
            }
        }
    }
    true
}

/// SD Replay's items as `(index, source, id)`, `None` when OBS did not answer.
async fn items(conn: &Conn) -> Option<Vec<(i64, String, i64)>> {
    let list = conn.rpc.call("GetSceneItemList", json!({ "sceneName": scene() })).await.ok()?;
    Some(
        list["sceneItems"]
            .as_array()?
            .iter()
            .filter_map(|i| Some((i["sceneItemIndex"].as_i64().unwrap_or(0), i["sourceName"].as_str()?.to_string(), i["sceneItemId"].as_i64()?)))
            .collect(),
    )
}

/// The lowest item for `source`: `(index, id)`.
fn lowest(items: &[(i64, String, i64)], source: &str) -> Option<(i64, i64)> {
    items.iter().filter(|(_, s, _)| s == source).map(|(i, _, id)| (*i, *id)).min()
}

/// The canvas and its frame rate (`GetVideoSettings`) and the overlay-to-canvas map.
async fn video(conn: &Conn) -> Option<((u32, u32), f64, Map)> {
    let video = conn.rpc.call("GetVideoSettings", Value::Null).await.ok()?;
    let dim = |k: &str| video[k].as_u64().and_then(|n| u32::try_from(n).ok()).unwrap_or(0);
    let canvas = (dim("baseWidth"), dim("baseHeight"));
    let m = Map::new(canvas, conn.sh.cfg.overlay_size).ok()?;
    let (num, den) = (video["fpsNumerator"].as_f64().unwrap_or(0.0), video["fpsDenominator"].as_f64().unwrap_or(0.0));
    Some((canvas, if num > 0.0 && den > 0.0 { num / den } else { FPS_UNKNOWN }, m))
}

/// The camera item in SD Replay (the lowest one, as setup lays out) and the border item, the
/// canvas, the frame rate and the map. `None` when there is no camera item or OBS did not answer.
async fn find(conn: &Conn) -> Option<(Placed, (u32, u32), f64, Map)> {
    let camera = conn.sh.cfg.camera_source.as_deref()?;
    let list = items(conn).await?;
    let (_, id) = lowest(&list, camera)?;
    let frame = lowest(&list, FRAME).map(|(_, f)| f);
    let (canvas, fps, m) = video(conn).await?;
    // The fill setup gave it: cover cropped to the box, or (an OBS without cropping) fit.
    let t = conn.rpc.call("GetSceneItemTransform", json!({ "sceneName": scene(), "sceneItemId": id })).await.ok()?;
    let t = &t["sceneItemTransform"];
    let cover = t["boundsType"].as_str() == Some(COVER) && t["cropToBounds"].as_bool() == Some(true);
    Some((Placed { id, window: m.rect(conn.sh.cfg.camera_window), cover, frame }, canvas, fps, m))
}

/// Puts the items back: the border disabled first, then the camera and the border on the window.
/// True once OBS confirmed it all (or nothing had moved).
async fn restore(conn: &Conn) -> bool {
    let Some(placed) = conn.sh.state().grow.grown.clone() else { return true };
    let mut reqs = Vec::new();
    if let Some(f) = placed.frame {
        reqs.push(enable(f, false));
    }
    reqs.push(placed.camera(placed.window));
    if let Some(f) = placed.frame {
        reqs.push(frame_at(f, placed.window));
    }
    let mut ok = true;
    for (ty, data) in reqs {
        ok &= conn.rpc.call(ty, data).await.is_ok();
    }
    let mut st = conn.sh.state();
    if ok && !st.grow.running && st.grow.grown.as_ref() == Some(&placed) {
        st.grow.grown = None;
    }
    ok
}

/// `name` is on program now: any scene but SD Replay puts a finished grow back, off air.
pub(crate) fn on_program(conn: &Conn, name: &str) {
    if name == scene() {
        return;
    }
    {
        let mut st = conn.sh.state();
        if st.grow.running || st.grow.restoring || st.grow.grown.is_none() {
            return;
        }
        st.grow.restoring = true;
    }
    let conn = conn.clone();
    tokio::spawn(async move {
        restore(&conn).await;
        conn.sh.state().grow.restoring = false;
    });
}

/// Before SD Replay goes on program for a replay: a grow not confirmed back is put back first
/// (SD Live is on program then, so nobody sees it). A grow still running is put back again when
/// it ends.
pub(crate) async fn before_show(conn: &Conn) {
    {
        let mut st = conn.sh.state();
        if st.grow.grown.is_none() {
            return;
        }
        if st.grow.running {
            st.grow.force = true;
        }
    }
    restore(conn).await;
}

/// Makes sure SD Replay has the border, disabled, directly below the camera, on its window: once
/// per connection, only while SD Replay exists and is NOT on program, and only with a camera
/// item there. Created disabled, so nothing can flash; any failure leaves the grow borderless.
pub(crate) async fn ensure_frame(conn: &Conn) {
    {
        let st = conn.sh.state();
        let has_scene = st.health.scenes.as_ref().is_some_and(|s| s.iter().any(|n| n == scene()));
        if st.grow.frame_checked || !has_scene || st.program.as_deref() == Some(scene()) || st.grow.grown.is_some() {
            return;
        }
    }
    let Some(camera) = conn.sh.cfg.camera_source.clone() else { return };
    let Some(list) = items(conn).await else { return };
    let Some((cam, _)) = lowest(&list, &camera) else { return };
    let Some((_, _, m)) = video(conn).await else { return };
    let window = m.rect(conn.sh.cfg.camera_window);
    let (at, id) = match lowest(&list, FRAME) {
        Some(found) => found,
        None => {
            let inputs = conn.rpc.call("GetInputList", Value::Null).await.ok();
            let exists = inputs.as_ref().and_then(|v| v["inputs"].as_array()).is_some_and(|a| a.iter().any(|i| i["inputName"] == FRAME));
            let made = if exists {
                conn.rpc.call("CreateSceneItem", json!({ "sceneName": scene(), "sourceName": FRAME, "sceneItemEnabled": false })).await
            } else {
                let req = json!({ "sceneName": scene(), "inputName": FRAME, "inputKind": FRAME_KIND, "inputSettings": frame_settings(0xFF_FF_FF), "sceneItemEnabled": false });
                conn.rpc.call("CreateInput", req).await
            };
            let Some(id) = made.ok().and_then(|v| v["sceneItemId"].as_i64()) else { return };
            (list.len() as i64, id)
        }
    };
    // An existing one may have been left on by hand or by a grow cut short by a crash.
    let (ty, data) = enable(id, false);
    if conn.rpc.call(ty, data).await.is_err() {
        return;
    }
    // Directly below the camera: moving it from above shifts the camera up by one.
    if at != cam - 1 {
        let to = if at < cam { cam - 1 } else { cam };
        if conn.rpc.call("SetSceneItemIndex", json!({ "sceneName": scene(), "sceneItemId": id, "sceneItemIndex": to })).await.is_err() {
            return;
        }
    }
    let (ty, data) = frame_at(id, window);
    if conn.rpc.call(ty, data).await.is_ok() {
        conn.sh.state().grow.frame_checked = true;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_eases_are_symmetric_or_end_where_they_should() {
        assert_eq!((ease(0.0), ease(0.5), ease(1.0)), (0.0, 0.5, 1.0));
        for k in 1..50 {
            let t = f64::from(k) / 100.0;
            assert!((ease(t) + ease(1.0 - t) - 1.0).abs() < 1e-12, "{t}");
            assert!(ease(t) < ease(t + 0.01));
            // Slower start than cubic.
            assert!(ease(t) < 4.0 * t * t * t, "{t}");
        }
        assert_eq!((ease_out(0.0), ease_out(1.0)), (0.0, 1.0));
        assert_eq!((steps(700, 60.0), steps(700, 30.0), steps(700, 30_000.0 / 1001.0), steps(1, 60.0), steps(0, 60.0)), (42, 21, 21, 1, 0));
        assert_eq!(abgr(0xC8_10_2E), 0xFF2E_10C8);
        let (a, b) = (Rect::new(1320.0, 150.0, 520.0, 292.0), Rect::new(0.0, 0.0, 1920.0, 1080.0));
        let p = path(a, b, 12, 42, 6.0);
        assert_eq!(p.len(), 54);
        assert_eq!(p[11], (scaled(a, LIFT_SCALE), 6.0));
        assert_eq!(p[53], (b, 6.0));
    }
}
