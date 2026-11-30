//! OBS's local recording: start, stop, chapter markers and the record state the app is told.
//!
//! From the protocol (obs-websocket 5.x): `StartRecord` answers `OutputRunning` (500) when
//! already recording and `StopRecord` `OutputNotRunning` (501) when not, which are no errors here.
//! `CreateRecordChapter` (added in 5.5.0, OBS 30.2) answers 501 when not recording and
//! `RequestProcessingFailed` (702) when the output does not take chapter markers: "As of OBS
//! 30.2.0, the only file format supporting this feature is Hybrid MP4". An obs-websocket older
//! than 5.5 answers `UnknownRequestType` (204).

use serde_json::{Value, json};
use tokio::task::JoinSet;

use crate::Update;
use crate::conn::Conn;

const CODE_UNKNOWN_REQUEST: i64 = 204;
const CODE_OUTPUT_RUNNING: i64 = 500;
const CODE_OUTPUT_NOT_RUNNING: i64 = 501;
const CODE_PROCESSING_FAILED: i64 = 702;

/// What a chapter failure is reported as, once.
pub(crate) const CHAPTER_FORMAT: &str =
    "Chapter markers were not added: OBS records chapters only in Hybrid MP4. Choose it in OBS under Settings, Output, Recording, Recording Format";
pub(crate) const CHAPTER_UNSUPPORTED: &str = "Chapter markers were not added: this OBS is too old for them (OBS 30.2 or newer is needed)";

/// The record state seen (health sweep, poll or event). Tells the app when it changed, or always
/// with `force` (the connect and `TestConnection` sweeps).
pub(crate) fn seen(conn: &Conn, active: Option<bool>, force: bool) {
    let Some(active) = active else { return };
    let changed = {
        let mut st = conn.sh.state();
        let changed = st.recording != Some(active);
        st.recording = Some(active);
        changed
    };
    if changed || force {
        conn.sh.emit(Update::Record { active, path: None });
    }
}

/// `RecordStateChanged`: only the started and stopped states matter.
pub(crate) fn on_event(conn: &Conn, d: &Value) {
    let active = match d["outputState"].as_str().unwrap_or_default() {
        "OBS_WEBSOCKET_OUTPUT_STARTED" => true,
        "OBS_WEBSOCKET_OUTPUT_STOPPED" => false,
        _ => return,
    };
    conn.sh.state().recording = Some(active);
    let path = d["outputPath"].as_str().filter(|p| !p.is_empty()).map(String::from).filter(|_| !active);
    conn.sh.emit(Update::Record { active, path });
}

/// `Cmd::StartRecord` / `Cmd::StopRecord`.
pub(crate) fn start_stop(conn: &Conn, tasks: &mut JoinSet<()>, start: bool) {
    let (ty, quiet, what) = if start {
        ("StartRecord", CODE_OUTPUT_RUNNING, "Could not start the recording")
    } else {
        ("StopRecord", CODE_OUTPUT_NOT_RUNNING, "Could not stop the recording")
    };
    let pending = conn.rpc.start(ty, Value::Null, false);
    let sh = conn.sh.clone();
    tasks.spawn(async move {
        match pending.wait().await {
            Err(e) if e.code != quiet => sh.emit(Update::CmdFailed(format!("{what}: {e}"))),
            _ => {}
        }
    });
}

/// `Cmd::RecordChapter`: nothing is sent unless OBS is known to be recording.
pub(crate) fn chapter(conn: &Conn, tasks: &mut JoinSet<()>, name: String) {
    if conn.sh.state().recording != Some(true) {
        return;
    }
    let pending = conn.rpc.start("CreateRecordChapter", json!({ "chapterName": name }), false);
    let sh = conn.sh.clone();
    tasks.spawn(async move {
        let why = match pending.wait().await {
            Ok(_) => return,
            Err(e) if e.code == CODE_OUTPUT_NOT_RUNNING => return,
            Err(e) if e.code == CODE_PROCESSING_FAILED => CHAPTER_FORMAT.to_string(),
            Err(e) if e.code == CODE_UNKNOWN_REQUEST => CHAPTER_UNSUPPORTED.to_string(),
            Err(e) => format!("Could not add a chapter marker: {e}"),
        };
        if !std::mem::replace(&mut sh.state().chapter_said, true) {
            sh.emit(Update::CmdFailed(why));
        }
    });
}
