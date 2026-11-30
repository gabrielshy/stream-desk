//! What the connection does with OBS: health report, Panic, screenshot (the replay is in
//! `replay.rs`).

use serde_json::{Value, json};
use tokio::sync::mpsc;
use tokio::task::JoinSet;

use crate::conn::Conn;
use crate::proto::{CODE_INVALID_STATE, RpcError, b64_decode};
use crate::{Status, Update};
use sd_model::ObsScene;

pub(crate) fn set_scene(conn: &Conn, name: &str) -> crate::proto::Pending {
    conn.rpc.start("SetCurrentProgramScene", json!({ "sceneName": name }), false)
}

/// Records that `name` is on program after our own switch succeeded. OBS does not always send
/// `CurrentProgramSceneChanged` for it (seen on OBS 33 for the switch to SD Replay), and the
/// monitor screenshots follow this value.
pub(crate) fn note_program(conn: &Conn, name: &str) {
    let changed = {
        let mut st = conn.sh.state();
        let changed = st.program.as_deref() != Some(name);
        st.program = Some(name.to_string());
        changed
    };
    if changed {
        conn.sh.emit(Update::ProgramScene(name.to_string()));
    }
    crate::grow::on_program(conn, name);
}

/// Runs once per connection: report the version, restore the scene, then the health sweep, then
/// (scenes known) the replay border is made sure of off air (`grow::ensure_frame`).
pub(crate) async fn on_connect(conn: Conn) {
    conn.sh.state().grow.frame_checked = false;
    let version = conn.rpc.call("GetVersion", Value::Null).await.ok().and_then(|v| v["obsVersion"].as_str().map(String::from));
    conn.sh.emit(Update::Status(Status::Connected { obs_version: version.unwrap_or_else(|| "unknown".into()) }));
    // "The app reconnects and restores the last scene", or SD Safe if a Panic is in force.
    let target = {
        let st = conn.sh.state();
        if st.panic { Some(ObsScene::Safe) } else { st.last_scene }
    };
    if let Some(s) = target
        && set_scene(&conn, s.name()).wait().await.is_ok()
    {
        note_program(&conn, s.name());
    }
    health(conn.clone()).await;
    crate::grow::ensure_frame(&conn).await;
}

/// Report stream, replay buffer, inputs, audio inputs, health and program scene. Starts the
/// replay buffer if needed. The program scene comes last.
pub(crate) async fn health(conn: Conn) {
    crate::clean::detect(&conn).await;
    let stream = stream_status(&conn).await.ok();
    match conn.rpc.call("GetReplayBufferStatus", Value::Null).await {
        Ok(v) => {
            let mut running = v["outputActive"].as_bool().unwrap_or(false);
            if !running {
                running = conn.rpc.call("StartReplayBuffer", Value::Null).await.is_ok();
            }
            conn.sh.emit(Update::ReplayBuffer { enabled: true, running });
        }
        Err(RpcError { code: CODE_INVALID_STATE, .. }) => {
            conn.sh.emit(Update::ReplayBuffer { enabled: false, running: false });
        }
        Err(_) => {}
    }
    if let Ok(v) = conn.rpc.call("GetInputList", Value::Null).await {
        let names = v["inputs"].as_array().map(|a| a.iter().filter_map(|i| i["inputName"].as_str().map(String::from)).collect());
        conn.sh.emit(Update::Inputs(names.unwrap_or_default()));
        crate::audio::sweep(&conn, &v).await;
    }
    let scenes = conn.rpc.call("GetSceneList", Value::Null).await;
    let names = scenes.as_ref().ok().and_then(|v| v["scenes"].as_array()).map(|a| a.iter().filter_map(|s| s["sceneName"].as_str().map(String::from)).collect());
    crate::health::full(&conn, stream.as_ref(), names).await;
    if let Ok(v) = scenes
        && let Some(n) = v["currentProgramSceneName"].as_str()
    {
        conn.sh.state().program = Some(n.to_string());
        conn.sh.emit(Update::ProgramScene(n.to_string()));
    }
}

async fn stream_status(conn: &Conn) -> Result<Value, RpcError> {
    let v = conn.rpc.call("GetStreamStatus", Value::Null).await?;
    let live = v["outputActive"].as_bool().unwrap_or(false);
    let secs = live.then(|| (v["outputDuration"].as_u64().unwrap_or(0) / 1000) as u32);
    conn.sh.emit(Update::Stream { live, secs });
    Ok(v)
}

/// Periodic stream status and the cheap part of the health report; no answer means the
/// connection is dead.
pub(crate) async fn poll(conn: Conn, dead: mpsc::UnboundedSender<()>) {
    loop {
        tokio::time::sleep(conn.sh.tune.poll).await;
        match stream_status(&conn).await {
            Err(e) if e.code == -1 => {
                let _ = dead.send(());
                return;
            }
            stream => crate::health::refresh(&conn, stream.ok().as_ref()).await,
        }
    }
}

/// Panic: ONE priority request (SD Safe). Only once that has succeeded or failed, the mic mute.
pub(crate) fn panic(conn: &Conn, tasks: &mut JoinSet<()>) {
    conn.sh.state().panic = true;
    conn.rpc.fence();
    let t = conn.sh.tune.panic_timeout;
    let first = conn.rpc.start("SetCurrentProgramScene", json!({ "sceneName": ObsScene::Safe.name() }), true).timeout(t);
    let conn = conn.clone();
    tasks.spawn(async move {
        let scene = first.wait().await;
        if scene.is_ok() {
            note_program(&conn, ObsScene::Safe.name());
        }
        let mute = match &conn.sh.cfg.venue_mic {
            Some(mic) => Some(conn.rpc.start("SetInputMute", json!({ "inputName": mic, "inputMuted": true }), true).timeout(t).wait().await),
            None => None,
        };
        conn.sh.emit(match (scene, mute) {
            (Ok(_), None | Some(Ok(_))) => Update::PanicDone,
            (Ok(_), Some(Err(e))) => Update::PanicFailed(format!("The safe slate is on air but the venue mic was not muted: {e}")),
            (Err(e), None) => Update::PanicFailed(format!("Could not put the safe slate on air: {e}")),
            (Err(e), Some(m)) => {
                let mic = if m.is_ok() { "the venue mic was muted" } else { "the venue mic was not muted either" };
                Update::PanicFailed(format!("Could not put the safe slate on air: {e}; {mic}"))
            }
        });
    });
}

/// Program-scene screenshot for the app's monitor. Failures are silent (the next poll retries).
pub(crate) async fn screenshot(conn: Conn, width: u32) {
    {
        let mut st = conn.sh.state();
        if st.shot_busy {
            return;
        }
        st.shot_busy = true;
    }
    let bytes = screenshot_bytes(&conn, width).await;
    conn.sh.state().shot_busy = false;
    if let Some(b) = bytes {
        conn.sh.emit(Update::Screenshot(b));
    }
}

async fn screenshot_bytes(conn: &Conn, width: u32) -> Option<Vec<u8>> {
    let known = conn.sh.state().program.clone();
    let scene = match known {
        Some(s) => s,
        None => conn.rpc.call("GetCurrentProgramScene", Value::Null).await.ok()?["sceneName"].as_str()?.to_string(),
    };
    let req = json!({ "sourceName": scene, "imageFormat": "jpg", "imageWidth": width.clamp(8, 4096), "imageCompressionQuality": 60 });
    let v = conn.rpc.call("GetSourceScreenshot", req).await.ok()?;
    let data = v["imageData"].as_str()?;
    // The protocol returns a data URI: "data:image/jpg;base64,...".
    b64_decode(data.split_once(',').map_or(data, |(_, b)| b))
}
