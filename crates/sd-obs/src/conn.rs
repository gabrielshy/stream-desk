//! The connection thread: connect, identify, read loop, command dispatch, reconnect.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc as std_mpsc;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use sd_model::ObsScene;
use serde_json::{Value, json};
use tokio::net::TcpStream;
use tokio::sync::{broadcast, mpsc};
use tokio::task::JoinSet;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream};

use crate::proto::{self, Incoming, Rpc};
use crate::{Cmd, CleanReplay, Config, Status, Tuning, Update, audio, clean, grow, ops, record, replay, setup};

pub(crate) const REPLAY_CLIP: &str = "SD Replay Clip";
const AUTH_FAILED_CLOSE: u16 = 4009;

type Ws = WebSocketStream<MaybeTlsStream<TcpStream>>;

#[derive(Default)]
pub(crate) struct State {
    /// The last scene the app asked for (restored after a reconnect).
    pub last_scene: Option<ObsScene>,
    pub program: Option<String>,
    /// A Panic is in force: reconnects put SD Safe back, replays do not switch scenes.
    pub panic: bool,
    pub replay_active: bool,
    pub replay_busy: bool,
    pub shot_busy: bool,
    /// Seconds of footage a replay shows (`Config::replay_show_s`, then `Cmd::SetReplayShow`).
    pub replay_show_s: u32,
    /// Seconds before the anchor a replay starts (`Config::replay_back_s`, then `Cmd::SetReplayBack`).
    pub replay_back_s: u32,
    /// A replay prepared off air (`SaveReplay` with `hold`), waiting for `ShowReplay`.
    pub replay_held: Option<replay::Plan>,
    /// Replay speed in percent, already clamped (`Config::replay_speed_pct`, then `Cmd::SetReplaySpeed`).
    pub replay_speed_pct: u32,
    /// Clean replay is switched on (`Config::clean_replay`, then `Cmd::SetCleanReplay`).
    pub clean_on: bool,
    /// The last clean-replay state reported; only `Ready` makes a replay use the plugin.
    pub clean: Option<CleanReplay>,
    /// The audio meter stream is wanted (`Cmd::SetAudioMeters`; on by default).
    pub meters: bool,
    pub audio: audio::Meter,
    /// The last health report, so the poll repeats what it does not ask for again.
    pub health: crate::Health,
    /// OBS's local recording runs (`GetRecordStatus`, `RecordStateChanged`); `None` until known.
    pub recording: Option<bool>,
    /// A chapter-marker failure was reported (once per handle).
    pub chapter_said: bool,
    /// The clean save in flight, which a replay and a clip asked for together share.
    pub clean_save: Option<clean::InFlight>,
    /// The last clean save that succeeded: when, its file, and for whom.
    pub clean_last: Option<clean::LastSave>,
    /// SD Replay's camera item after `GrowCamera`, until it is back in its window.
    pub grow: grow::Grow,
}

pub(crate) struct Shared {
    pub cfg: Config,
    pub tune: Tuning,
    up: std_mpsc::Sender<Update>,
    panic_seq: Arc<AtomicU64>,
    st: Mutex<State>,
    status: Mutex<Option<Status>>,
}

impl Shared {
    pub fn emit(&self, u: Update) {
        let _ = self.up.send(u);
    }
    pub fn state(&self) -> MutexGuard<'_, State> {
        self.st.lock().unwrap_or_else(|e| e.into_inner())
    }
    /// A command sent before a Panic that is only now being handled must not run.
    fn stale(&self, stamp: u64) -> bool {
        stamp < self.panic_seq.load(Ordering::SeqCst)
    }
    fn set_status(&self, s: Status) {
        let mut cur = self.status.lock().unwrap_or_else(|e| e.into_inner());
        if cur.as_ref() != Some(&s) {
            *cur = Some(s.clone());
            self.emit(Update::Status(s));
        }
    }
}

/// One live connection.
#[derive(Clone)]
pub(crate) struct Conn {
    pub sh: Arc<Shared>,
    pub rpc: Rpc,
    /// Paths from `ReplayBufferSaved`.
    pub saved: broadcast::Sender<String>,
    /// (filter, path) from the Source Record plugin's `replay_buffer_saved` vendor event.
    pub clean_saved: broadcast::Sender<(String, String)>,
}

enum OpenError {
    Unreachable,
    AuthFailed,
    Other,
}

enum Wake {
    Timer,
    Test,
    Closed,
}

type CmdRx = mpsc::UnboundedReceiver<(Cmd, u64)>;
type PanicRx = mpsc::UnboundedReceiver<()>;

pub(crate) async fn supervise(
    cfg: Config,
    tune: Tuning,
    up: std_mpsc::Sender<Update>,
    panic_seq: Arc<AtomicU64>,
    mut cmds: CmdRx,
    mut panics: PanicRx,
) {
    let st = Mutex::new(State {
        replay_show_s: cfg.replay_show_s,
        replay_back_s: cfg.replay_back_s,
        replay_speed_pct: crate::replay_speed(cfg.replay_speed_pct),
        clean_on: cfg.clean_replay,
        meters: true,
        ..State::default() });
    let sh = Arc::new(Shared { cfg, tune, up, panic_seq, st, status: Mutex::new(None) });
    sh.set_status(Status::Connecting);
    let mut backoff = tune.backoff_min;
    let mut was_connected = false;
    loop {
        let attempt = tokio::select! {
            r = open(&sh) => r,
            _ = offline(&sh, &mut cmds, &mut panics, false, None) => return,
        };
        let wait = match attempt {
            Ok(ws) => {
                was_connected = true;
                backoff = tune.backoff_min;
                if !run(&sh, ws, &mut cmds, &mut panics).await {
                    return;
                }
                sh.set_status(Status::Reconnecting);
                Some(tune.backoff_min)
            }
            Err(OpenError::AuthFailed) => {
                sh.set_status(Status::AuthFailed);
                backoff = tune.backoff_min;
                None // wait for TestConnection (new settings), never hammer OBS
            }
            Err(OpenError::Unreachable | OpenError::Other) => {
                sh.set_status(if was_connected { Status::Reconnecting } else { Status::Unreachable });
                let w = backoff;
                backoff = (backoff * 2).min(tune.backoff_max);
                Some(w)
            }
        };
        if let Wake::Closed = offline(&sh, &mut cmds, &mut panics, true, wait).await {
            return;
        }
    }
}

/// Not connected: answer Panic at once (and remember it), turn scene requests into "last scene",
/// fail the rest. Returns on timer, on `TestConnection` (if `wake_on_test`) or when the handle is gone.
async fn offline(sh: &Shared, cmds: &mut CmdRx, panics: &mut PanicRx, wake_on_test: bool, after: Option<Duration>) -> Wake {
    let timer = async {
        match after {
            Some(d) => tokio::time::sleep(d).await,
            None => std::future::pending::<()>().await,
        }
    };
    tokio::pin!(timer);
    loop {
        tokio::select! {
            biased;
            p = panics.recv() => {
                if p.is_none() { return Wake::Closed; }
                sh.state().panic = true;
                sh.emit(Update::PanicFailed("OBS is not connected".into()));
            }
            _ = &mut timer => return Wake::Timer,
            c = cmds.recv() => match c {
                None => return Wake::Closed,
                Some((Cmd::TestConnection, _)) if wake_on_test => return Wake::Test,
                Some((Cmd::SetReplayShow(s), _)) => sh.state().replay_show_s = s,
                Some((Cmd::SetReplayBack(s), _)) => sh.state().replay_back_s = s,
                Some((Cmd::SetReplaySpeed(p), _)) => sh.state().replay_speed_pct = crate::replay_speed(p),
                Some((Cmd::SetCleanReplay(on), _)) => clean::switch_offline(sh, on),
                Some((Cmd::SetAudioMeters(on), _)) => sh.state().meters = on,
                Some((Cmd::SaveClip, _)) => sh.emit(Update::ClipFailed("OBS is not connected".into())),
                Some((Cmd::RecordChapter(_), _)) => {}
                Some((Cmd::GrowCamera { .. }, _)) => sh.emit(Update::CameraGrown { ok: false }),
                Some((Cmd::StartRecord | Cmd::StopRecord, _)) => sh.emit(Update::CmdFailed("OBS is not connected".into())),
                Some((c, stamp)) if sh.stale(stamp) && c != Cmd::TestConnection => {}
                Some((Cmd::TestConnection, _)) => {}
                Some((Cmd::Scene(s), _)) => sh.state().last_scene = Some(s),
                Some((Cmd::SaveReplay(_) | Cmd::ShowReplay, _)) => sh.emit(Update::ReplayFailed("OBS is not connected".into())),
                Some((Cmd::SetupScenes, _)) => sh.emit(Update::SetupFailed("OBS is not connected".into())),
                Some((Cmd::StopReplay, _)) => {
                    sh.state().replay_held = None;
                    sh.emit(Update::CmdFailed("OBS is not connected".into()));
                }
                Some((Cmd::StartStream | Cmd::StopStream | Cmd::MuteVenueMic(_) | Cmd::RefreshOverlay | Cmd::SetInputMute { .. } | Cmd::SetInputVolume { .. }, _)) => {
                    sh.emit(Update::CmdFailed("OBS is not connected".into()));
                }
                Some((Cmd::Panic | Cmd::Screenshot { .. }, _)) => {}
            },
        }
    }
}

async fn open(sh: &Shared) -> Result<Ws, OpenError> {
    let url = format!("ws://{}:{}", sh.cfg.host, sh.cfg.port);
    let t = sh.tune.connect_timeout;
    let mut ws = match tokio::time::timeout(t, tokio_tungstenite::connect_async(url.as_str())).await {
        Ok(Ok((ws, _))) => ws,
        _ => return Err(OpenError::Unreachable),
    };
    let hello = next_text(&mut ws, t).await?;
    let v: Value = serde_json::from_str(&hello).map_err(|_| OpenError::Other)?;
    if v["op"].as_u64() != Some(0) {
        return Err(OpenError::Other);
    }
    let auth = match v["d"]["authentication"].as_object() {
        None => None,
        Some(a) => {
            if sh.cfg.password.is_empty() {
                return Err(OpenError::AuthFailed);
            }
            let salt = a.get("salt").and_then(Value::as_str).unwrap_or_default();
            let challenge = a.get("challenge").and_then(Value::as_str).unwrap_or_default();
            Some(proto::auth_string(sh.cfg.password.expose(), salt, challenge))
        }
    };
    let meters = sh.state().meters;
    ws.send(Message::text(proto::identify(auth, meters))).await.map_err(|_| OpenError::Other)?;
    let reply = next_text(&mut ws, t).await?;
    match serde_json::from_str::<Value>(&reply) {
        Ok(v) if v["op"].as_u64() == Some(2) => Ok(ws),
        _ => Err(OpenError::Other),
    }
}

/// Next text frame; a close frame with 4009 is a wrong password.
async fn next_text(ws: &mut Ws, t: Duration) -> Result<String, OpenError> {
    loop {
        match tokio::time::timeout(t, ws.next()).await {
            Ok(Some(Ok(Message::Text(s)))) => return Ok(s.as_str().to_string()),
            Ok(Some(Ok(Message::Close(Some(f))))) if u16::from(f.code) == AUTH_FAILED_CLOSE => {
                return Err(OpenError::AuthFailed);
            }
            Ok(Some(Ok(Message::Ping(_) | Message::Pong(_) | Message::Binary(_) | Message::Frame(_)))) => {}
            _ => return Err(OpenError::Other),
        }
    }
}

/// Serve one connection until it ends. `false` means the app dropped its handle.
async fn run(sh: &Arc<Shared>, ws: Ws, cmds: &mut CmdRx, panics: &mut PanicRx) -> bool {
    let (mut sink, mut stream) = ws.split();
    let (out_tx, mut out_rx) = mpsc::unbounded_channel();
    let (prio_tx, mut prio_rx) = mpsc::unbounded_channel();
    let rpc = Rpc::new(out_tx, prio_tx, sh.tune.request_timeout);
    let w_rpc = rpc.clone();
    let writer = tokio::spawn(async move {
        while let Some(frame) = w_rpc.next_to_send(&mut prio_rx, &mut out_rx).await {
            if sink.send(Message::text(frame)).await.is_err() {
                break;
            }
        }
    });
    let (saved, _) = broadcast::channel(16);
    let (clean_saved, _) = broadcast::channel(16);
    let conn = Conn { sh: sh.clone(), rpc, saved, clean_saved };
    let (dead_tx, mut dead_rx) = mpsc::unbounded_channel::<()>();
    let mut tasks = JoinSet::new();
    tasks.spawn(ops::on_connect(conn.clone()));
    tasks.spawn(ops::poll(conn.clone(), dead_tx));

    let keep_going = loop {
        tokio::select! {
            biased;
            p = panics.recv() => match p {
                Some(()) => ops::panic(&conn, &mut tasks),
                None => break false,
            },
            frame = stream.next() => match frame {
                Some(Ok(Message::Text(t))) => conn.on_text(t.as_str()),
                Some(Ok(Message::Close(_))) | Some(Err(_)) | None => break true,
                Some(Ok(_)) => {}
            },
            _ = dead_rx.recv() => break true,
            c = cmds.recv() => match c {
                // Commands that never touch what is on air still run after a Panic, and so does a
                // mute (an unmute sent before Panic could undo its mic mute, so it is dropped).
                Some((c, stamp)) => if !sh.stale(stamp) || matches!(c, Cmd::TestConnection | Cmd::SetReplayShow(_) | Cmd::SetReplayBack(_) | Cmd::SetReplaySpeed(_) | Cmd::SetCleanReplay(_) | Cmd::SetAudioMeters(_) | Cmd::SaveClip | Cmd::StartRecord | Cmd::StopRecord | Cmd::RecordChapter(_) | Cmd::SetInputMute { muted: true, .. }) { conn.command(c, &mut tasks) },
                None => break false,
            },
        }
    };
    conn.rpc.close();
    writer.abort();
    tasks.abort_all();
    keep_going
}

impl Conn {
    fn on_text(&self, text: &str) {
        match proto::parse(text) {
            Incoming::Response { id, result } => self.rpc.deliver(&id, result),
            Incoming::Event { ty, data } => self.on_event(&ty, &data),
            Incoming::Other => {}
        }
    }

    fn on_event(&self, ty: &str, d: &Value) {
        let state = d["outputState"].as_str().unwrap_or_default();
        match ty {
            "CurrentProgramSceneChanged" => {
                if let Some(n) = d["sceneName"].as_str() {
                    self.sh.state().program = Some(n.to_string());
                    self.sh.emit(Update::ProgramScene(n.to_string()));
                    grow::on_program(self, n);
                }
            }
            "StreamStateChanged" => match state {
                "OBS_WEBSOCKET_OUTPUT_STARTED" => self.sh.emit(Update::Stream { live: true, secs: Some(0) }),
                "OBS_WEBSOCKET_OUTPUT_STOPPED" => self.sh.emit(Update::Stream { live: false, secs: None }),
                _ => {}
            },
            "ReplayBufferStateChanged" => match state {
                "OBS_WEBSOCKET_OUTPUT_STARTED" => {
                    self.sh.emit(Update::ReplayBuffer { enabled: true, running: true });
                }
                "OBS_WEBSOCKET_OUTPUT_STOPPED" => {
                    self.sh.emit(Update::ReplayBuffer { enabled: true, running: false });
                }
                _ => {}
            },
            "ReplayBufferSaved" => {
                if let Some(p) = d["savedReplayPath"].as_str() {
                    let _ = self.saved.send(p.to_string());
                }
            }
            "RecordStateChanged" => record::on_event(self, d),
            "VendorEvent" => clean::on_vendor_event(self, d),
            "InputVolumeMeters" => audio::on_meters(self, d),
            "InputMuteStateChanged" => audio::on_mute(self, d),
            "InputVolumeChanged" => audio::on_volume(self, d),
            "InputRemoved" => audio::on_removed(self, d),
            "InputNameChanged" => audio::on_renamed(self, d),
            "MediaInputPlaybackEnded" if d["inputName"].as_str() == Some(REPLAY_CLIP) => {
                let was = std::mem::take(&mut self.sh.state().replay_active);
                if was {
                    self.sh.emit(Update::ReplayEnded);
                }
            }
            _ => {}
        }
    }

    /// Fire-and-forget request whose failure is reported as `CmdFailed`. Queued in call order.
    pub fn request_reporting(&self, tasks: &mut JoinSet<()>, ty: &str, data: Value, what: String) {
        let pending = self.rpc.start(ty, data, false);
        let sh = self.sh.clone();
        tasks.spawn(async move {
            if let Err(e) = pending.wait().await {
                sh.emit(Update::CmdFailed(format!("{what}: {e}")));
            }
        });
    }

    fn command(&self, cmd: Cmd, tasks: &mut JoinSet<()>) {
        match cmd {
            Cmd::Scene(s) => {
                {
                    let mut st = self.sh.state();
                    st.last_scene = Some(s);
                    if s != ObsScene::Safe {
                        st.panic = false; // an explicit scene change is the operator's way out of panic
                    }
                }
                // The replay sequence has already put SD Replay on air: asking again mid-transition
                // is at best a no-op (and on OBS 33 the scene-changed event then never arrived).
                let already = s == ObsScene::Replay && {
                    let st = self.sh.state();
                    st.replay_active && st.program.as_deref() == Some(s.name())
                };
                if already {
                    return;
                }
                let pending = self.rpc.start("SetCurrentProgramScene", json!({ "sceneName": s.name() }), false);
                let conn = self.clone();
                tasks.spawn(async move {
                    match pending.wait().await {
                        Ok(_) => ops::note_program(&conn, s.name()),
                        Err(e) => conn.sh.emit(Update::CmdFailed(format!("Could not switch to {}: {e}", s.name()))),
                    }
                });
            }
            Cmd::Panic => ops::panic(self, tasks),
            Cmd::SaveReplay(ask) => {
                tasks.spawn(replay::replay(self.clone(), ask, tokio::time::Instant::now()));
            }
            Cmd::ShowReplay => {
                tasks.spawn(replay::show_held(self.clone()));
            }
            Cmd::StopReplay => {
                {
                    let mut st = self.sh.state();
                    st.replay_active = false;
                    st.replay_held = None;
                }
                self.request_reporting(tasks, "TriggerMediaInputAction", json!({ "inputName": REPLAY_CLIP, "mediaAction": "OBS_WEBSOCKET_MEDIA_INPUT_ACTION_STOP" }), "Could not stop the replay".into());
            }
            Cmd::MuteVenueMic(m) => {
                if let Some(mic) = &self.sh.cfg.venue_mic {
                    self.request_reporting(tasks, "SetInputMute", json!({ "inputName": mic, "inputMuted": m }), "Could not change the venue mic".into());
                }
            }
            // The input is not named in the failure: the log names inputs only in the audio check's lines.
            Cmd::SetInputMute { input, muted } => {
                let what = if muted { "Could not mute an input" } else { "Could not unmute an input" };
                self.request_reporting(tasks, "SetInputMute", json!({ "inputName": input, "inputMuted": muted }), what.into());
            }
            Cmd::SetInputVolume { input, db } => {
                self.request_reporting(tasks, "SetInputVolume", json!({ "inputName": input, "inputVolumeDb": f64::from(db) }), "Could not change an input's volume".into());
            }
            Cmd::StartStream => self.request_reporting(tasks, "StartStream", Value::Null, "Could not start the stream".into()),
            Cmd::StopStream => self.request_reporting(tasks, "StopStream", Value::Null, "Could not stop the stream".into()),
            Cmd::SetupScenes => {
                tasks.spawn(setup::run(self.clone()));
            }
            Cmd::TestConnection => {
                tasks.spawn(ops::health(self.clone()));
            }
            Cmd::Screenshot { width } => {
                tasks.spawn(ops::screenshot(self.clone(), width));
            }
            Cmd::SetReplayShow(s) => self.sh.state().replay_show_s = s,
            Cmd::SetReplayBack(s) => self.sh.state().replay_back_s = s,
            Cmd::SetReplaySpeed(p) => self.sh.state().replay_speed_pct = crate::replay_speed(p),
            Cmd::SetCleanReplay(on) => {
                tasks.spawn(clean::switch(self.clone(), on));
            }
            Cmd::SetAudioMeters(on) => audio::set_meters(self, on),
            Cmd::SaveClip => {
                tasks.spawn(clean::save_clip(self.clone()));
            }
            Cmd::StartRecord => record::start_stop(self, tasks, true),
            Cmd::StopRecord => record::start_stop(self, tasks, false),
            Cmd::RecordChapter(name) => record::chapter(self, tasks, name),
            Cmd::GrowCamera { lift_ms, ms, border } => {
                tasks.spawn(grow::grow(self.clone(), lift_ms, ms, border));
            }
            Cmd::RefreshOverlay => self.request_reporting(
                tasks,
                "PressInputPropertiesButton",
                json!({ "inputName": setup::OVERLAY, "propertyName": "refreshnocache" }),
                "Could not reload the overlay in OBS".into(),
            ),
        }
    }
}
