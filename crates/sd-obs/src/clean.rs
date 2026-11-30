//! Clean replay: the replay is the camera picture without the overlay, recorded by the Source
//! Record plugin (Exeldro, `source-record`) on an SD-owned scene "SD Camera" that holds only the
//! camera. This module detects the plugin, sets up the scene and its filter, and saves a clip.
//!
//! The plugin's facts are in its `source-record.c`: filter kind `source_record_filter`; settings
//! `replay_buffer`, `replay_duration`, `path`, `replay_filename_formatting`, `rec_format` and the
//! encoder's `keyint_sec` (measured on the real OBS: 0, automatic, about 4 s); vendor
//! `source-record` with `replay_buffer_start/stop/save {source, filter}`, answered as
//! `responseData.success` (the obs-websocket request itself succeeds); and the vendor event
//! `replay_buffer_saved {path, filter, source}` after a save.

use std::collections::HashSet;
use std::time::Duration;

use serde_json::{Value, json};
use tokio::sync::watch;
use tokio::time::Instant;

use crate::conn::{Conn, Shared};
use crate::replay::Saved;
use crate::setup::{Ctx, Fill, Map, Want, same_file};
use crate::{CleanReplay, Rect, Update};

pub(crate) const CAMERA_SCENE: &str = "SD Camera";
pub(crate) const FILTER: &str = "SD Clean Replay";
pub(crate) const KIND: &str = "source_record_filter";
const VENDOR: &str = "source-record";
/// OBS's "resource not found" request status (an unknown scene).
const CODE_NOT_FOUND: i64 = 600;
const FILENAME: &str = "SD clean %CCYY-%MM-%DD %hh-%mm-%ss";
const REC_FORMAT: &str = "mkv";
/// A keyframe every second, so a seek lands at most about 1 s before its target.
const KEYINT_S: u64 = 1;

/// Is clean replay switched on?
pub(crate) fn enabled(conn: &Conn) -> bool {
    conn.sh.state().clean_on
}

/// True when the last check found everything in place: replays use the plugin.
pub(crate) fn ready(conn: &Conn) -> bool {
    conn.sh.state().clean == Some(CleanReplay::Ready)
}

/// Remember `s` and tell the app when it changed (or always, with `force`).
pub(crate) fn report(conn: &Conn, s: CleanReplay, force: bool) {
    let changed = {
        let mut st = conn.sh.state();
        let changed = st.clean.as_ref() != Some(&s);
        st.clean = Some(s.clone());
        changed
    };
    if changed || force {
        conn.sh.emit(Update::CleanReplay(s));
    }
}

/// `Cmd::SetCleanReplay` while OBS is not connected: remember it; the next connect reports.
pub(crate) fn switch_offline(sh: &Shared, on: bool) {
    let mut st = sh.state();
    st.clean_on = on;
    if !on {
        st.clean = Some(CleanReplay::Off);
    }
}

/// `Cmd::SetCleanReplay` on a live connection. Off sends nothing; on checks again.
pub(crate) async fn switch(conn: Conn, on: bool) {
    conn.sh.state().clean_on = on;
    detect(&conn).await;
}

/// Check the plugin and our filter, and report. Part of the health sweep.
pub(crate) async fn detect(conn: &Conn) {
    let s = if enabled(conn) { probe(conn).await } else { CleanReplay::Off };
    report(conn, s, true);
}

async fn probe(conn: &Conn) -> CleanReplay {
    match has_plugin(conn).await {
        Err(e) => CleanReplay::Failed(e),
        Ok(false) => CleanReplay::PluginMissing,
        Ok(true) => match filters(conn).await {
            Err(e) => CleanReplay::Failed(e),
            Ok(list) if list.iter().any(is_ours) => CleanReplay::Ready,
            Ok(_) => CleanReplay::NotSetUp,
        },
    }
}

async fn has_plugin(conn: &Conn) -> Result<bool, String> {
    let v = conn.rpc.call("GetSourceFilterKindList", Value::Null).await.map_err(|e| format!("Could not ask OBS for its filter kinds: {e}"))?;
    Ok(v["sourceFilterKinds"].as_array().is_some_and(|a| a.iter().any(|k| k.as_str() == Some(KIND))))
}

/// The filters on "SD Camera"; none when the scene is not there.
async fn filters(conn: &Conn) -> Result<Vec<Value>, String> {
    match conn.rpc.call("GetSourceFilterList", json!({ "sourceName": CAMERA_SCENE })).await {
        Ok(v) => Ok(v["filters"].as_array().cloned().unwrap_or_default()),
        Err(e) if e.code == CODE_NOT_FOUND => Ok(Vec::new()),
        Err(e) => Err(format!("Could not read the filters of {CAMERA_SCENE}: {e}")),
    }
}

fn is_ours(f: &Value) -> bool {
    f["filterName"].as_str() == Some(FILTER) && f["filterKind"].as_str() == Some(KIND)
}

/// The filter's settings as setup wants them.
fn wanted(cfg: &crate::Config) -> Value {
    let mut s = json!({
        "replay_buffer": true,
        "replay_duration": cfg.replay_len_s,
        "replay_filename_formatting": FILENAME,
        "rec_format": REC_FORMAT,
        "keyint_sec": KEYINT_S,
    });
    let dir = cfg.clean_replay_dir.to_string_lossy();
    if !dir.is_empty() {
        s["path"] = Value::String(dir.into_owned());
    }
    s
}

/// The wanted settings an existing filter does not have yet: only the ones this crate keeps in
/// step (the buffer on, its length, its folder, the keyframe interval), and what each became, in
/// words for the setup report. The rest was the operator's to change.
fn differing(have: &Value, want: &Value) -> (Value, Vec<String>) {
    let mut diff = serde_json::Map::new();
    let mut words = Vec::new();
    if have["replay_buffer"].as_bool() != Some(true) {
        diff.insert("replay_buffer".into(), Value::Bool(true));
        words.push("replay buffer on (was off)".to_string());
    }
    if have["replay_duration"].as_u64() != want["replay_duration"].as_u64() {
        diff.insert("replay_duration".into(), want["replay_duration"].clone());
        let was = have["replay_duration"].as_u64().map_or_else(|| "not set".to_string(), |n| format!("{n} s"));
        words.push(format!("buffer {} s (was {was})", want["replay_duration"]));
    }
    if have["keyint_sec"].as_u64() != Some(KEYINT_S) {
        diff.insert("keyint_sec".into(), json!(KEYINT_S));
        let was = match have["keyint_sec"].as_u64() {
            None | Some(0) => "automatic".to_string(),
            Some(n) => format!("{n} s"),
        };
        words.push(format!("keyframe every {KEYINT_S} s (was {was})"));
    }
    if let Some(p) = want["path"].as_str()
        && !same_file(have["path"].as_str().unwrap_or_default(), p)
    {
        diff.insert("path".into(), Value::String(p.to_string()));
        words.push(format!("clip folder {p}"));
    }
    (Value::Object(diff), words)
}

/// A vendor request to the plugin; its own `success` and `error` decide, not OBS's status.
async fn vendor(conn: &Conn, request: &str) -> Result<(), String> {
    let data = json!({ "vendorName": VENDOR, "requestType": request, "requestData": { "source": CAMERA_SCENE, "filter": FILTER } });
    let v = conn.rpc.call("CallVendorRequest", data).await.map_err(|e| e.to_string())?;
    let r = &v["responseData"];
    if r["success"].as_bool() == Some(true) {
        return Ok(());
    }
    Err(r["error"].as_str().map_or_else(|| format!("{request} was refused"), |e| format!("{request}: {e}")))
}

/// Setup's clean-replay part (see the module docs of `setup`): only SD names are created or
/// changed, the camera is only referenced. Nothing is sent when switched off or the plugin is
/// missing.
pub(crate) async fn set_up(cx: &mut Ctx<'_>, m: &Map, camera: Option<&str>, scenes: &HashSet<String>) -> Result<(), String> {
    let conn = cx.conn;
    if !enabled(conn) {
        report(conn, CleanReplay::Off, false);
        return Ok(());
    }
    match has_plugin(conn).await {
        Err(e) => {
            cx.report.notes.push(format!("Could not check for the Source Record plugin: {e}"));
            report(conn, CleanReplay::Failed(e), false);
            return Ok(());
        }
        Ok(false) => {
            // Without a camera there is nothing to record clean, and the camera note says why.
            if camera.is_some() {
                cx.report.notes.push("Source Record plugin not found: replays will include the overlay.".into());
            }
            report(conn, CleanReplay::PluginMissing, false);
            return Ok(());
        }
        Ok(true) => {}
    }
    let Some(camera) = camera else {
        report(conn, CleanReplay::NotSetUp, false);
        return Ok(());
    };
    let state = fill_scene(cx, m, camera, scenes.contains(CAMERA_SCENE)).await?;
    report(conn, state, false);
    Ok(())
}

/// "SD Camera" with the camera filling the canvas, then its filter, then the buffer start.
async fn fill_scene(cx: &mut Ctx<'_>, m: &Map, camera: &str, existed: bool) -> Result<CleanReplay, String> {
    let conn = cx.conn;
    let cfg = &conn.sh.cfg;
    if existed {
        cx.report.existing_scenes.push(CAMERA_SCENE.into());
    } else {
        let what = format!("Could not create {CAMERA_SCENE}");
        cx.call("CreateScene", json!({ "sceneName": CAMERA_SCENE }), &what).await?;
        cx.report.created_scenes.push(CAMERA_SCENE.into());
    }
    let (ow, oh) = cfg.overlay_size;
    let want = Want {
        source: camera.to_string(),
        create: None,
        place: m.rect(Rect::new(0.0, 0.0, f64::from(ow), f64::from(oh))),
        fill: Fill::Cover,
        hidden: false,
    };
    cx.lay_out(CAMERA_SCENE, &[want], existed).await?;

    let label = format!("{FILTER} on {CAMERA_SCENE}");
    let have = if existed { filters(conn).await? } else { Vec::new() };
    let settings = wanted(cfg);
    let start = match have.iter().find(|f| f["filterName"].as_str() == Some(FILTER)) {
        Some(f) if f["filterKind"].as_str() != Some(KIND) => {
            cx.report.notes.push(format!("{label} is not a Source Record filter: it was left as it is and replays include the overlay"));
            return Ok(CleanReplay::Failed(format!("{FILTER} is not a Source Record filter")));
        }
        Some(f) => {
            let (diff, words) = differing(&f["filterSettings"], &settings);
            if diff.as_object().is_some_and(serde_json::Map::is_empty) {
                cx.report.existing_filters.push(label);
                false
            } else {
                let req = json!({ "sourceName": CAMERA_SCENE, "filterName": FILTER, "filterSettings": diff });
                cx.call("SetSourceFilterSettings", req, &format!("Could not update {label}")).await?;
                cx.report.updated_filters.push(label);
                cx.report.filter_settings.extend(words);
                true
            }
        }
        None => {
            let req = json!({ "sourceName": CAMERA_SCENE, "filterName": FILTER, "filterKind": KIND, "filterSettings": settings });
            cx.call("CreateSourceFilter", req, &format!("Could not create {label}")).await?;
            cx.report.created_filters.push(label);
            cx.report.filter_settings.extend([format!("keyframe every {KEYINT_S} s"), format!("buffer {} s", cfg.replay_len_s)]);
            true
        }
    };
    // The plugin starts a filter's buffer by itself when `replay_buffer` is on (its tick), and
    // `replay_buffer_start` on a running one restarts it and empties it. So the start goes out
    // only after a create or a change, never on a filter that was already right.
    if start && let Err(e) = vendor(conn, "replay_buffer_start").await {
        cx.report.notes.push(format!("Source Record did not confirm starting the replay buffer ({e}): it normally starts by itself"));
    }
    Ok(CleanReplay::Ready)
}

/// Remember a vendor event: only the plugin's `replay_buffer_saved` matters.
pub(crate) fn on_vendor_event(conn: &Conn, d: &Value) {
    if d["vendorName"].as_str() != Some(VENDOR) || d["eventType"].as_str() != Some("replay_buffer_saved") {
        return;
    }
    let e = &d["eventData"];
    let text = |k: &str| e[k].as_str().unwrap_or_default().to_string();
    let _ = conn.clean_saved.send((text("filter"), text("path")));
}

/// Ask the plugin to save and wait for the event with the file's path.
async fn save(conn: &Conn) -> Result<Saved, String> {
    let mut saved = conn.clean_saved.subscribe();
    let asked = Instant::now();
    vendor(conn, "replay_buffer_save").await?;
    let wait = async {
        loop {
            match saved.recv().await {
                Ok((filter, path)) if filter == FILTER => return Some(path),
                Ok(_) | Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {}
                Err(_) => return None,
            }
        }
    };
    let timeout: Duration = conn.sh.tune.clean_save_timeout;
    match tokio::time::timeout(timeout, wait).await {
        Ok(Some(p)) if p.is_empty() => Err("the plugin gave no file path".into()),
        Ok(Some(path)) => Ok(Saved { path, asked }),
        _ => Err("the plugin did not report a saved file in time".into()),
    }
}

/// Who asked for a clean save.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Purpose {
    Replay,
    Clip,
}

/// A save in flight: its answer arrives here (`None` until then).
pub(crate) type InFlight = watch::Receiver<Option<Result<Saved, String>>>;

/// The last clean save that succeeded.
pub(crate) struct LastSave {
    at: Instant,
    saved: Saved,
    /// Already handed to the other purpose (a file is shared once).
    shared: bool,
    by: Purpose,
}

/// A replay and a clip asked for this close together are the same moment: one save, one file.
pub(crate) const SHARE_WINDOW: Duration = Duration::from_secs(2);

enum Join {
    Lead(watch::Sender<Option<Result<Saved, String>>>),
    Wait(InFlight),
    Done(Saved),
}

/// One clean save, shared: while a save is in flight every caller gets its answer, and a save
/// that finished less than [`SHARE_WINDOW`] ago is handed once to the other purpose (a replay
/// takes a clip's file and the other way round; two replays never share).
async fn shared_save(conn: &Conn, by: Purpose) -> Result<Saved, String> {
    let join = {
        let mut st = conn.sh.state();
        let live = st.clean_save.as_ref().filter(|rx| rx.has_changed().is_ok()).cloned();
        match (&mut st.clean_last, live) {
            (Some(last), _) if !last.shared && last.by != by && last.at.elapsed() < SHARE_WINDOW => {
                last.shared = true;
                Join::Done(last.saved.clone())
            }
            (_, Some(rx)) => Join::Wait(rx),
            _ => {
                let (tx, rx) = watch::channel(None);
                st.clean_save = Some(rx);
                Join::Lead(tx)
            }
        }
    };
    match join {
        Join::Done(p) => Ok(p),
        Join::Wait(mut rx) => match rx.wait_for(Option::is_some).await {
            Ok(v) => v.clone().unwrap_or_else(|| Err("the save was interrupted".into())),
            Err(_) => Err("the save was interrupted".into()),
        },
        Join::Lead(tx) => {
            let result = save(conn).await;
            {
                let mut st = conn.sh.state();
                st.clean_save = None;
                if let Ok(saved) = &result {
                    // Whoever joined while it was in flight already has it.
                    let shared = tx.receiver_count() > 0;
                    st.clean_last = Some(LastSave { at: Instant::now(), saved: saved.clone(), shared, by });
                }
            }
            let _ = tx.send(Some(result.clone()));
            result
        }
    }
}

/// The clean clip when clean replay is on and ready. On any failure the state becomes
/// `Failed` (reported once) and `None` is returned: the caller uses the built-in buffer, and so
/// does every replay until the next successful setup or `TestConnection`.
pub(crate) async fn try_save(conn: &Conn) -> Option<Saved> {
    if !enabled(conn) || !ready(conn) {
        return None;
    }
    match shared_save(conn, Purpose::Replay).await {
        Ok(saved) => Some(saved),
        Err(why) => {
            report(conn, CleanReplay::Failed(format!("Clean replay failed: {why}")), false);
            None
        }
    }
}

/// `Cmd::SaveClip`: the clean recorder only, never the built-in buffer; nothing on air changes.
pub(crate) async fn save_clip(conn: Conn) {
    if !enabled(&conn) || !ready(&conn) {
        conn.sh.emit(Update::ClipFailed("Clean recorder not ready".into()));
        return;
    }
    match shared_save(&conn, Purpose::Clip).await {
        Ok(saved) => conn.sh.emit(Update::ClipSaved(saved.path)),
        Err(why) => {
            report(&conn, CleanReplay::Failed(format!("Clean replay failed: {why}")), false);
            conn.sh.emit(Update::ClipFailed(format!("Clip did not save: {why}")));
        }
    }
}
