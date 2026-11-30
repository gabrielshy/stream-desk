//! A fake obs-websocket v5 server on 127.0.0.1:0. It speaks Hello / Identify (with the real
//! SHA-256 challenge auth) / Identified, answers requests from a small in-memory world and keeps
//! a log of every request so tests can assert order and content.
#![allow(dead_code)]

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use base64::Engine;
use futures_util::{SinkExt, StreamExt};
use sd_obs::{Config, Obs, Tuning, Update};
use serde_json::{Value, json};
use tokio::net::TcpListener;
use tokio::sync::broadcast;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::protocol::CloseFrame;
use tokio_tungstenite::tungstenite::protocol::frame::coding::CloseCode;

/// Protocol example: password "supersecretpassword" with this salt and challenge must give this string
/// (computed independently with python hashlib).
pub const PASSWORD: &str = "supersecretpassword";
const SALT: &str = "lM1GncleQOaCu9lT1yeUZhFYnqhsLLP1G5lAGo3ixaI=";
const CHALLENGE: &str = "+IxH4CnCiqpX1rM9scsNynZzbOe4KhDeYcTNS3PDaeY=";
const EXPECTED_AUTH: &str = "1Ct943GAT+6YQUUX47Ia/ncufilbe6+oD6lY+5kaCu4=";
/// The stream key the fake's stream service carries: it must never show up in an update.
pub const STREAM_KEY: &str = "live_123456789_DoNotLeakThisKey";

pub struct World {
    pub scenes: Vec<String>,
    pub inputs: Vec<String>,
    pub program: String,
    pub stream: bool,
    pub replay_enabled: bool,
    pub replay_running: bool,
    /// Requests, in arrival order: (type, data).
    pub log: Vec<(String, Value)>,
    /// Request types that get no answer at all.
    pub stall: HashSet<String>,
    /// If set, SaveReplayBuffer is followed by a ReplayBufferSaved event with this path.
    pub saved_path: Option<String>,
    pub connections: u32,
    pub identifies: Vec<Value>,
    /// The canvas (base) size `GetVideoSettings` reports.
    pub canvas: (u32, u32),
    /// Each scene's items, bottom of the stack first.
    pub items: HashMap<String, Vec<Item>>,
    /// `SetSceneItemTransform` fails when the transform has `cropToBounds` (an OBS without it).
    pub reject_crop: bool,
    /// Each input's settings as created or last set (merged, as OBS does with `overlay`).
    pub settings: HashMap<String, Value>,
    /// What `GetMediaInputStatus` reports as `mediaDuration` (ms); `None` is always `null`.
    pub media_duration: Option<u64>,
    /// How many `GetMediaInputStatus` answers still have a `null` duration (just after a restart).
    pub media_null_polls: u32,
    /// SD Replay Clip's cursor (ms) as `GetMediaInputStatus` reports it: 0 after a restart, then
    /// wherever a seek that took put it. It does not advance by itself.
    pub media_cursor: u64,
    /// As the real OBS: `SetMediaInputCursor` is ignored while SD Replay is not on program.
    pub seek_needs_program: bool,
    /// How many seeks (on program) are still ignored, like one sent too soon after the switch.
    pub seek_ignores: u32,
    /// A seek lands on the keyframe at or before the target: a multiple of this (ms).
    pub keyframe_ms: Option<u64>,
    /// The Source Record plugin: is it installed? (Not by default.)
    pub plugin: bool,
    /// Filters on sources, as (name, kind, settings), in order.
    pub filters: HashMap<String, Vec<(String, String, Value)>>,
    /// `replay_buffer_save` answers `success: false`.
    pub vendor_save_fails: bool,
    /// `replay_buffer_save` succeeds but the `replay_buffer_saved` event never comes.
    pub vendor_no_event: bool,
    /// The event comes with an empty `path`.
    pub vendor_empty_path: bool,
    /// The path the plugin's event carries.
    pub clean_path: String,
    /// Inputs that are muted.
    pub muted: HashSet<String>,
    /// Inputs without audio (`GetInputMute` answers 604, as OBS does).
    pub no_audio: HashSet<String>,
    /// Faders in dB (`GetInputVolume`, `SetInputVolume`); an input not listed is at 0 dB.
    pub volumes: HashMap<String, f64>,
    /// `Reidentify` messages received, in order (their `d`).
    pub reidentifies: Vec<Value>,
    /// What `GetStreamServiceSettings` answers with (`streamServiceSettings`).
    pub stream_service: Value,
    /// Stream status figures while live: (skipped, total, congestion).
    pub stream_frames: (u64, u64, f64),
    pub recording: bool,
    /// `CreateRecordChapter` works (OBS records Hybrid MP4); otherwise it answers 702 as OBS does.
    pub chapters_ok: bool,
    /// The file `StopRecord` reports.
    pub record_path: String,
    /// `GetVideoSettings` `fpsNumerator` / `fpsDenominator`.
    pub fps: (u32, u32),
    /// Each `RequestBatch` (op 8) received, its `d` as sent. It is also logged as
    /// ("RequestBatch", d), followed by its requests when it is answered.
    pub batches: Vec<Value>,
    /// Batches are answered with every request refused (an OBS that will not run them).
    pub refuse_batch: bool,
    next_item: i64,
}

/// One scene item: its id, its source, the transform fields set so far (merged, as OBS does) and
/// whether it is shown.
#[derive(Clone, Debug)]
pub struct Item {
    pub id: i64,
    pub source: String,
    pub transform: Value,
    pub enabled: bool,
}

impl World {
    pub fn types(&self) -> Vec<String> {
        self.log.iter().map(|(t, _)| t.clone()).collect()
    }
    pub fn of(&self, ty: &str) -> Vec<Value> {
        self.log.iter().filter(|(t, _)| t == ty).map(|(_, d)| d.clone()).collect()
    }
    /// A scene's sources, bottom first.
    pub fn stack(&self, scene: &str) -> Vec<String> {
        self.items.get(scene).map(|v| v.iter().map(|i| i.source.clone()).collect()).unwrap_or_default()
    }
    /// The transform of the first item for `source` in `scene`.
    pub fn transform(&self, scene: &str, source: &str) -> Value {
        self.items.get(scene).and_then(|v| v.iter().find(|i| i.source == source)).map(|i| i.transform.clone()).unwrap_or(Value::Null)
    }
    /// Add an item by hand (an operator dragging a source into a scene).
    pub fn add_item(&mut self, scene: &str, source: &str, transform: Value) -> i64 {
        self.next_item += 1;
        let id = self.next_item;
        self.items.entry(scene.to_string()).or_default().push(Item { id, source: source.to_string(), transform, enabled: true });
        id
    }
    /// The first item for `source` in `scene`.
    pub fn item(&self, scene: &str, source: &str) -> Option<Item> {
        self.items.get(scene).and_then(|v| v.iter().find(|i| i.source == source)).cloned()
    }
}

#[derive(Clone)]
enum Ctl {
    Event(Value),
    Kill,
}

pub struct Fake {
    pub port: u16,
    pub world: Arc<Mutex<World>>,
    ctl: broadcast::Sender<Ctl>,
}

impl Fake {
    pub async fn start(password: Option<&str>) -> Fake {
        Fake::start_at(password, 0).await
    }

    pub async fn start_at(password: Option<&str>, port: u16) -> Fake {
        let listener = TcpListener::bind(("127.0.0.1", port)).await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let world = Arc::new(Mutex::new(World {
            scenes: vec!["Gameplay".into(), "BRB".into()],
            inputs: vec!["ATEM".into(), "Venue Mic".into(), "Music".into()],
            program: "Gameplay".into(),
            stream: false,
            replay_enabled: true,
            replay_running: true,
            log: vec![],
            stall: HashSet::new(),
            saved_path: Some("C:\\Videos\\Replay 1.mkv".into()),
            connections: 0,
            identifies: vec![],
            canvas: (1920, 1080),
            items: HashMap::new(),
            reject_crop: false,
            settings: HashMap::new(),
            media_duration: Some(18_000),
            media_null_polls: 0,
            media_cursor: 0,
            seek_needs_program: true,
            seek_ignores: 0,
            keyframe_ms: None,
            plugin: false,
            filters: HashMap::new(),
            vendor_save_fails: false,
            vendor_no_event: false,
            vendor_empty_path: false,
            clean_path: "C:\\Videos\\SD clean 1.mkv".into(),
            muted: HashSet::new(),
            no_audio: ["ATEM".to_string()].into_iter().collect(),
            volumes: HashMap::new(),
            reidentifies: vec![],
            stream_service: json!({ "server": "rtmp://live.example.com/app", "key": STREAM_KEY }),
            stream_frames: (12, 6000, 0.05),
            recording: false,
            chapters_ok: true,
            record_path: "C:\\Videos\\2026-11-21 10-00-00.mp4".into(),
            fps: (60, 1),
            batches: vec![],
            refuse_batch: false,
            next_item: 1,
        }));
        let (ctl, _) = broadcast::channel(64);
        let password = password.map(String::from);
        let (w, c) = (world.clone(), ctl.clone());
        tokio::spawn(async move {
            while let Ok((sock, _)) = listener.accept().await {
                let (w, rx, pw) = (w.clone(), c.subscribe(), password.clone());
                tokio::spawn(async move {
                    let Ok(ws) = tokio_tungstenite::accept_async(sock).await else { return };
                    serve(ws, w, rx, pw).await;
                });
            }
        });
        Fake { port, world, ctl }
    }

    pub fn event(&self, ty: &str, data: Value) {
        let _ = self.ctl.send(Ctl::Event(json!({ "eventType": ty, "eventIntent": 0, "eventData": data })));
    }

    /// Drop every connection (OBS closing).
    pub fn kill(&self) {
        let _ = self.ctl.send(Ctl::Kill);
    }

    pub fn w(&self) -> std::sync::MutexGuard<'_, World> {
        self.world.lock().unwrap()
    }

    pub fn config(&self, password: &str) -> Config {
        Config {
            port: self.port,
            password: password.into(),
            camera_source: Some("ATEM".into()),
            venue_mic: Some("Venue Mic".into()),
            safe_slate: "C:\\Slates\\safe-slate.png".into(),
            ..Config::default()
        }
    }
}

type Ws = tokio_tungstenite::WebSocketStream<tokio::net::TcpStream>;

async fn serve(mut ws: Ws, world: Arc<Mutex<World>>, mut ctl: broadcast::Receiver<Ctl>, password: Option<String>) {
    world.lock().unwrap().connections += 1;
    let mut hello = json!({ "obsWebSocketVersion": "5.5.0", "rpcVersion": 1 });
    if password.is_some() {
        hello["authentication"] = json!({ "challenge": CHALLENGE, "salt": SALT });
    }
    let send = |v: Value| Message::text(v.to_string());
    if ws.send(send(json!({ "op": 0, "d": hello }))).await.is_err() {
        return;
    }
    let Some(Ok(Message::Text(t))) = ws.next().await else { return };
    let id: Value = serde_json::from_str(t.as_str()).unwrap();
    let d = &id["d"];
    world.lock().unwrap().identifies.push(d.clone());
    if password.is_some() && d["authentication"].as_str() != Some(EXPECTED_AUTH) {
        let frame = CloseFrame { code: CloseCode::Library(4009), reason: "Authentication failed.".into() };
        let _ = ws.send(Message::Close(Some(frame))).await;
        return;
    }
    let _ = ws.send(send(json!({ "op": 2, "d": { "negotiatedRpcVersion": 1 } }))).await;
    loop {
        tokio::select! {
            msg = ws.next() => {
                let Some(Ok(Message::Text(t))) = msg else { return };
                let v: Value = serde_json::from_str(t.as_str()).unwrap();
                if v["op"] == 3 {
                    world.lock().unwrap().reidentifies.push(v["d"].clone());
                    if ws.send(send(json!({ "op": 2, "d": { "negotiatedRpcVersion": 1 } }))).await.is_err() { return; }
                    continue;
                }
                let (replies, events) = match v["op"].as_u64() {
                    Some(6) => respond(&world, &v["d"]),
                    Some(8) => batch(&world, &v["d"]),
                    _ => continue,
                };
                for r in replies.into_iter().chain(events) {
                    if ws.send(send(r)).await.is_err() { return; }
                }
            }
            c = ctl.recv() => match c {
                Ok(Ctl::Event(e)) => { if ws.send(send(json!({ "op": 5, "d": e }))).await.is_err() { return; } }
                Ok(Ctl::Kill) => return,
                Err(_) => {}
            },
        }
    }
}

fn event(ty: &str, data: Value) -> Value {
    json!({ "op": 5, "d": { "eventType": ty, "eventIntent": 0, "eventData": data } })
}

fn respond(world: &Mutex<World>, d: &Value) -> (Vec<Value>, Vec<Value>) {
    let ty = d["requestType"].as_str().unwrap().to_string();
    let data = d["requestData"].clone();
    let mut w = world.lock().unwrap();
    w.log.push((ty.clone(), data.clone()));
    if w.stall.contains(&ty) {
        return (vec![], vec![]);
    }
    let mut events = vec![];
    let name = |k: &str| data[k].as_str().unwrap_or_default().to_string();
    let res: Result<Value, (i64, &str)> = match ty.as_str() {
        "GetVersion" => Ok(json!({ "obsVersion": "30.2.3", "obsWebSocketVersion": "5.5.0", "rpcVersion": 1 })),
        "GetSceneList" => {
            let scenes: Vec<Value> = w.scenes.iter().map(|s| json!({ "sceneName": s })).collect();
            Ok(json!({ "currentProgramSceneName": w.program, "scenes": scenes }))
        }
        "GetCurrentProgramScene" => Ok(json!({ "sceneName": w.program })),
        "GetInputList" => Ok(json!({ "inputs": w.inputs.iter().map(|i| json!({ "inputName": i, "inputKind": "x" })).collect::<Vec<_>>() })),
        "GetStreamStatus" => {
            let (skipped, total, congestion) = if w.stream { w.stream_frames } else { (0, 0, 0.0) };
            Ok(json!({ "outputActive": w.stream, "outputDuration": if w.stream { 12_500 } else { 0 }, "outputSkippedFrames": skipped, "outputTotalFrames": total, "outputCongestion": congestion }))
        }
        "GetStats" => Ok(json!({
            "cpuUsage": 12.5, "memoryUsage": 800.0, "availableDiskSpace": 51_200.0, "activeFps": 60.0, "averageFrameRenderTime": 1.2,
            "renderSkippedFrames": 3, "renderTotalFrames": 36_000, "outputSkippedFrames": 1, "outputTotalFrames": 35_990,
            "webSocketSessionIncomingMessages": 10, "webSocketSessionOutgoingMessages": 10
        })),
        "GetRecordStatus" => Ok(json!({ "outputActive": w.recording, "outputPaused": false, "outputTimecode": "00:00:00.000", "outputDuration": 0, "outputBytes": 0 })),
        "GetStreamServiceSettings" => Ok(json!({ "streamServiceType": "rtmp_custom", "streamServiceSettings": w.stream_service })),
        "GetReplayBufferStatus" if !w.replay_enabled => Err((604, "Replay buffer is not available.")),
        "GetReplayBufferStatus" => Ok(json!({ "outputActive": w.replay_running })),
        "StartReplayBuffer" => {
            w.replay_running = true;
            events.push(event("ReplayBufferStateChanged", json!({ "outputActive": true, "outputState": "OBS_WEBSOCKET_OUTPUT_STARTED" })));
            Ok(Value::Null)
        }
        "SaveReplayBuffer" => {
            if let Some(p) = w.saved_path.clone() {
                events.push(event("ReplayBufferSaved", json!({ "savedReplayPath": p })));
            }
            Ok(Value::Null)
        }
        "SetCurrentProgramScene" => {
            w.program = name("sceneName");
            events.push(event("CurrentProgramSceneChanged", json!({ "sceneName": w.program })));
            Ok(Value::Null)
        }
        "StartStream" | "StopStream" => {
            w.stream = ty == "StartStream";
            let state = if w.stream { "OBS_WEBSOCKET_OUTPUT_STARTED" } else { "OBS_WEBSOCKET_OUTPUT_STOPPED" };
            events.push(event("StreamStateChanged", json!({ "outputActive": w.stream, "outputState": state })));
            Ok(Value::Null)
        }
        "StartRecord" if w.recording => Err((500, "The output is running.")),
        "StopRecord" if !w.recording => Err((501, "The output is not running.")),
        "StartRecord" => {
            w.recording = true;
            events.push(event("RecordStateChanged", json!({ "outputActive": true, "outputState": "OBS_WEBSOCKET_OUTPUT_STARTED", "outputPath": null })));
            Ok(Value::Null)
        }
        "StopRecord" => {
            w.recording = false;
            let path = w.record_path.clone();
            events.push(event("RecordStateChanged", json!({ "outputActive": false, "outputState": "OBS_WEBSOCKET_OUTPUT_STOPPED", "outputPath": path })));
            Ok(json!({ "outputPath": path }))
        }
        "CreateRecordChapter" if !w.recording => Err((501, "The output is not running.")),
        "CreateRecordChapter" if !w.chapters_ok => Err((702, "Verify that the output being used supports chapter markers.")),
        "CreateRecordChapter" => Ok(Value::Null),
        "CreateScene" if w.scenes.contains
(&name("sceneName")) => Err((601, "A scene already exists by that name.")),
        "CreateScene" => {
            w.scenes.push(name("sceneName"));
            w.items.insert(name("sceneName"), vec![]);
            Ok(json!({ "sceneUuid": "u" }))
        }
        "CreateInput" if w.inputs.contains(&name("inputName")) => Err((601, "Input exists.")),
        "CreateInput" if !w.scenes.contains(&name("sceneName")) => Err((600, "No scene was found by that name.")),
        "CreateInput" => {
            w.inputs.push(name("inputName"));
            w.settings.insert(name("inputName"), data["inputSettings"].clone());
            let id = w.add_item(&name("sceneName"), &name("inputName"), json!({}));
            set_enabled(&mut w, &name("sceneName"), id, data["sceneItemEnabled"].as_bool().unwrap_or(true));
            Ok(json!({ "inputUuid": "u", "sceneItemId": id }))
        }
        "CreateSceneItem" if !w.inputs.contains(&name("sourceName")) => Err((600, "No source was found by that name.")),
        "CreateSceneItem" if !w.scenes.contains(&name("sceneName")) => Err((600, "No scene was found by that name.")),
        "CreateSceneItem" => {
            let id = w.add_item(&name("sceneName"), &name("sourceName"), json!({}));
            set_enabled(&mut w, &name("sceneName"), id, data["sceneItemEnabled"].as_bool().unwrap_or(true));
            Ok(json!({ "sceneItemId": id }))
        }
        "GetVideoSettings" => {
            let (bw, bh) = w.canvas;
            let (num, den) = w.fps;
            Ok(json!({ "baseWidth": bw, "baseHeight": bh, "outputWidth": 1920, "outputHeight": 1080, "fpsNumerator": num, "fpsDenominator": den }))
        }
        "GetSceneItemTransform" => {
            let id = data["sceneItemId"].as_i64().unwrap_or(-1);
            match w.items.get(&name("sceneName")).and_then(|v| v.iter().find(|i| i.id == id)) {
                None => Err((600, "No scene items were found.")),
                Some(it) => Ok(json!({ "sceneItemTransform": it.transform })),
            }
        }
        "GetSceneItemList" if !w.scenes.contains(&name("sceneName")) => Err((600, "No scene was found by that name.")),
        "GetSceneItemList" => {
            let list = w.items.get(&name("sceneName")).cloned().unwrap_or_default();
            let items: Vec<Value> =
                list.iter().enumerate().map(|(i, it)| json!({ "sceneItemId": it.id, "sceneItemIndex": i, "sourceName": it.source })).collect();
            Ok(json!({ "sceneItems": items }))
        }
        "SetSceneItemTransform" if w.reject_crop && data["sceneItemTransform"].get("cropToBounds").is_some() => {
            Err((400, "The field `cropToBounds` is not valid."))
        }
        "SetSceneItemTransform" => {
            let id = data["sceneItemId"].as_i64().unwrap_or(-1);
            match w.items.get_mut(&name("sceneName")).and_then(|v| v.iter_mut().find(|i| i.id == id)) {
                None => Err((600, "No scene items were found.")),
                Some(it) => {
                    if let (Some(t), Some(new)) = (it.transform.as_object_mut(), data["sceneItemTransform"].as_object()) {
                        for (k, v) in new {
                            t.insert(k.clone(), v.clone());
                        }
                    }
                    Ok(Value::Null)
                }
            }
        }
        "SetSceneItemEnabled" => {
            let id = data["sceneItemId"].as_i64().unwrap_or(-1);
            if w.items.get(&name("sceneName")).is_some_and(|v| v.iter().any(|i| i.id == id)) {
                set_enabled(&mut w, &name("sceneName"), id, data["sceneItemEnabled"].as_bool().unwrap_or(true));
                Ok(Value::Null)
            } else {
                Err((600, "No scene items were found."))
            }
        }
        "SetSceneItemIndex" => {
            let id = data["sceneItemId"].as_i64().unwrap_or(-1);
            let to = data["sceneItemIndex"].as_u64().unwrap_or(0) as usize;
            match w.items.get_mut(&name("sceneName")) {
                Some(v) if v.iter().any(|i| i.id == id) => {
                    let at = v.iter().position(|i| i.id == id).unwrap();
                    let it = v.remove(at);
                    let to = to.min(v.len());
                    v.insert(to, it);
                    Ok(Value::Null)
                }
                _ => Err((600, "No scene items were found.")),
            }
        }
        "GetSourceScreenshot" => {
            let b = base64::engine::general_purpose::STANDARD.encode([0xFFu8, 0xD8, 1, 2, 3]);
            Ok(json!({ "imageData": format!("data:image/jpg;base64,{b}") }))
        }
        "GetInputSettings" if !w.inputs.contains(&name("inputName")) => Err((600, "No source was found by that name.")),
        "GetInputSettings" => {
            let settings = w.settings.get(&name("inputName")).cloned().unwrap_or_else(|| json!({}));
            Ok(json!({ "inputSettings": settings, "inputKind": "x" }))
        }
        "SetInputSettings" => {
            let entry = w.settings.entry(name("inputName")).or_insert_with(|| json!({}));
            if let (Some(t), Some(new)) = (entry.as_object_mut(), data["inputSettings"].as_object()) {
                for (k, v) in new {
                    t.insert(k.clone(), v.clone());
                }
            }
            Ok(Value::Null)
        }
        "GetMediaInputStatus" => {
            let duration = if w.media_null_polls > 0 {
                w.media_null_polls -= 1;
                None
            } else {
                w.media_duration
            };
            let state = if duration.is_some() { "OBS_MEDIA_STATE_PLAYING" } else { "OBS_MEDIA_STATE_OPENING" };
            let cursor = w.media_cursor;
            Ok(json!({ "mediaState": state, "mediaDuration": duration, "mediaCursor": duration.map(|_| cursor) }))
        }
        "TriggerMediaInputAction" => {
            if data["mediaAction"] == "OBS_WEBSOCKET_MEDIA_INPUT_ACTION_RESTART" {
                w.media_cursor = 0;
            }
            Ok(Value::Null)
        }
        "SetMediaInputCursor" => {
            // Accepted either way, as OBS does; only the cursor shows whether it took.
            let on_program = !w.seek_needs_program || w.program == "SD Replay";
            if on_program && w.seek_ignores > 0 {
                w.seek_ignores -= 1;
            } else if on_program {
                let to = data["mediaCursor"].as_u64().unwrap_or(0);
                w.media_cursor = w.keyframe_ms.filter(|k| *k > 0).map_or(to, |k| to / k * k);
            }
            Ok(Value::Null)
        }
        "PressInputPropertiesButton" if !w.inputs.contains(&name("inputName")) => Err((600, "No source was found by that name.")),
        "PressInputPropertiesButton" => Ok(Value::Null),
        "SetInputMute" => {
            if data["inputMuted"] == true {
                w.muted.insert(name("inputName"));
            } else {
                w.muted.remove(&name("inputName"));
            }
            events.push(event("InputMuteStateChanged", json!({ "inputName": name("inputName"), "inputMuted": data["inputMuted"] })));
            Ok(Value::Null)
        }
        "GetInputMute" if !w.inputs.contains(&name("inputName")) => Err((600, "No source was found by that name.")),
        "GetInputMute" if w.no_audio.contains(&name("inputName")) => Err((604, "The specified input does not support audio.")),
        "GetInputMute" => Ok(json!({ "inputMuted": w.muted.contains(&name("inputName")) })),
        "GetInputVolume" | "SetInputVolume" if !w.inputs.contains(&name("inputName")) => Err((600, "No source was found by that name.")),
        "GetInputVolume" | "SetInputVolume" if w.no_audio.contains(&name("inputName")) => Err((604, "The specified input does not support audio.")),
        "GetInputVolume" => {
            let db = w.volumes.get(&name("inputName")).copied().unwrap_or(0.0);
            Ok(json!({ "inputVolumeDb": db, "inputVolumeMul": 10f64.powf(db / 20.0) }))
        }
        "SetInputVolume" => {
            let db = data["inputVolumeDb"].as_f64().unwrap_or(0.0);
            w.volumes.insert(name("inputName"), db);
            events.push(event("InputVolumeChanged", json!({ "inputName": name("inputName"), "inputVolumeDb": db, "inputVolumeMul": 10f64.powf(db / 20.0) })));
            Ok(Value::Null)
        }
        "GetSourceFilterKindList" => {
            let mut kinds = vec!["color_filter_v2", "crop_filter"];
            if w.plugin {
                kinds.push("source_record_filter");
            }
            Ok(json!({ "sourceFilterKinds": kinds }))
        }
        "GetSourceFilterList" if !w.scenes.contains(&name("sourceName")) && !w.inputs.contains(&name("sourceName")) => {
            Err((600, "No source was found by that name."))
        }
        "GetSourceFilterList" => {
            let list = w.filters.get(&name("sourceName")).cloned().unwrap_or_default();
            let filters: Vec<Value> = list
                .iter()
                .enumerate()
                .map(|(i, (n, k, s))| json!({ "filterEnabled": true, "filterIndex": i, "filterKind": k, "filterName": n, "filterSettings": s }))
                .collect();
            Ok(json!({ "filters": filters }))
        }
        "CreateSourceFilter" if !w.scenes.contains(&name("sourceName")) && !w.inputs.contains(&name("sourceName")) => {
            Err((600, "No source was found by that name."))
        }
        "CreateSourceFilter" if name("filterKind") == "source_record_filter" && !w.plugin => Err((602, "Invalid filter kind.")),
        "CreateSourceFilter" if w.filters.get(&name("sourceName")).is_some_and(|l| l.iter().any(|f| f.0 == name("filterName"))) => {
            Err((601, "A filter already exists by that name."))
        }
        "CreateSourceFilter" => {
            let entry = (name("filterName"), name("filterKind"), data["filterSettings"].clone());
            w.filters.entry(name("sourceName")).or_default().push(entry);
            Ok(Value::Null)
        }
        "SetSourceFilterSettings" => {
            let (src, fname) = (name("sourceName"), name("filterName"));
            match w.filters.get_mut(&src).and_then(|l| l.iter_mut().find(|f| f.0 == fname)) {
                None => Err((600, "No filter was found by that name.")),
                Some(f) => {
                    if let (Some(t), Some(new)) = (f.2.as_object_mut(), data["filterSettings"].as_object()) {
                        for (k, v) in new {
                            t.insert(k.clone(), v.clone());
                        }
                    }
                    Ok(Value::Null)
                }
            }
        }
        "CallVendorRequest" if !w.plugin || name("vendorName") != "source-record" => Err((600, "No vendor was found by that name.")),
        "CallVendorRequest" => {
            let rd = &data["requestData"];
            let (src, filter) = (rd["source"].as_str().unwrap_or_default(), rd["filter"].as_str().unwrap_or_default());
            let found = w.filters.get(src).is_some_and(|l| l.iter().any(|f| f.0 == filter));
            let rtype = name("requestType");
            let mut ok = found;
            if rtype == "replay_buffer_save" && ok {
                ok = !w.vendor_save_fails;
                if ok && !w.vendor_no_event {
                    let path = if w.vendor_empty_path { String::new() } else { w.clean_path.clone() };
                    let inner = json!({ "path": path, "filter": filter, "source": src });
                    let outer = json!({ "vendorName": "source-record", "eventType": "replay_buffer_saved", "eventData": inner });
                    events.push(event("VendorEvent", outer));
                }
            }
            let mut resp = json!({ "success": ok });
            if !ok {
                resp["error"] = json!(if found { "replay output is not active" } else { "filter not found" });
            }
            Ok(json!({ "vendorName": "source-record", "requestType": rtype, "responseData": resp }))
        }
        _ => Err((204, "Unknown request type.")),
    };
    let status = match &res {
        Ok(_) => json!({ "result": true, "code": 100 }),
        Err((c, m)) => json!({ "result": false, "code": c, "comment": m }),
    };
    let mut d = json!({ "requestType": ty, "requestId": d["requestId"], "requestStatus": status });
    if let Ok(v) = res
        && !v.is_null()
    {
        d["responseData"] = v;
    }
    (vec![json!({ "op": 7, "d": d })], events)
}

fn set_enabled(w: &mut World, scene: &str, id: i64, on: bool) {
    if let Some(it) = w.items.get_mut(scene).and_then(|v| v.iter_mut().find(|i| i.id == id)) {
        it.enabled = on;
    }
}

/// `RequestBatch` (op 8): every request in order through [`respond`] at once (the fake has no
/// frames; `Sleep` with `sleepFrames` is only accepted in `SerialFrame`), one
/// `RequestBatchResponse` (op 9). A stalled "RequestBatch" gets no answer and runs nothing.
fn batch(world: &Mutex<World>, d: &Value) -> (Vec<Value>, Vec<Value>) {
    let refuse = {
        let mut w = world.lock().unwrap();
        w.batches.push(d.clone());
        w.log.push(("RequestBatch".into(), d.clone()));
        if w.stall.contains("RequestBatch") {
            return (vec![], vec![]);
        }
        w.refuse_batch
    };
    let serial_frame = d["executionType"] == 1;
    let status = |ok: bool, code: i64, comment: &str| {
        if ok { json!({ "result": true, "code": 100 }) } else { json!({ "result": false, "code": code, "comment": comment }) }
    };
    let mut results = vec![];
    let mut events = vec![];
    for r in d["requests"].as_array().cloned().unwrap_or_default() {
        let ty = r["requestType"].as_str().unwrap_or_default().to_string();
        if refuse {
            results.push(json!({ "requestType": ty, "requestStatus": status(false, 207, "Not ready.") }));
            continue;
        }
        if ty == "Sleep" {
            let ok = serial_frame && r["requestData"]["sleepFrames"].as_u64().is_some();
            results.push(json!({ "requestType": ty, "requestStatus": status(ok, 402, "sleepFrames is only valid in SerialFrame.") }));
            continue;
        }
        let (mut reply, ev) = respond(world, &json!({ "requestType": ty, "requestId": "", "requestData": r["requestData"] }));
        events.extend(ev);
        let mut one = reply.remove(0)["d"].take();
        if let Some(o) = one.as_object_mut() {
            o.remove("requestId");
        }
        results.push(one);
    }
    (vec![json!({ "op": 9, "d": { "requestId": d["requestId"], "results": results } })], events)
}

// ------------------------------------------------------------------ test helpers

pub fn fast() -> Tuning {
    Tuning {
        save_timeout: Duration::from_millis(300),
        clean_save_timeout: Duration::from_millis(300),
        request_timeout: Duration::from_millis(500),
        panic_timeout: Duration::from_millis(500),
        connect_timeout: Duration::from_millis(500),
        backoff_min: Duration::from_millis(50),
        backoff_max: Duration::from_millis(200),
        poll: Duration::from_secs(60),
    }
}

/// Wait for the first update matching `f`, returning everything seen up to and including it.
pub async fn until(obs: &Obs, f: impl Fn(&Update) -> bool) -> Vec<Update> {
    let mut seen = vec![];
    for _ in 0..400 {
        while let Some(u) = obs.try_recv() {
            let hit = f(&u);
            seen.push(u);
            if hit {
                return seen;
            }
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("timed out; saw {seen:?}");
}

pub async fn connected(obs: &Obs) {
    until(obs, |u| matches!(u, Update::Status(sd_obs::Status::Connected { .. }))).await;
    // The health sweep ends with the program scene report.
    until(obs, |u| matches!(u, Update::ProgramScene(_))).await;
}

/// Poll a condition on the world until true.
pub async fn eventually(fake: &Fake, f: impl Fn(&World) -> bool) {
    for _ in 0..400 {
        if f(&fake.w()) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("condition not reached; log {:?}", fake.w().types());
}
