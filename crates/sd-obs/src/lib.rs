//! OBS control over the obs-websocket v5 protocol: health, scene setup, scene changes, replay,
//! panic and stream start/stop.
//!
//! The UI thread owns an [`Obs`] handle: [`Obs::send`] and [`Obs::try_recv`] never block. A
//! private thread runs the connection, reconnects with backoff and restores the last scene.

#![forbid(unsafe_code)]

mod audio;
mod clean;
mod conn;
mod grow;
mod health;
mod ops;
mod proto;
mod record;
mod replay;
mod setup;

use std::fmt;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, mpsc as std_mpsc};
use std::time::Duration;

use sd_model::ObsScene;
use tokio::sync::mpsc;

/// The OBS WebSocket password. `Debug` never shows it; an empty one means "no password".
#[derive(Clone, Default)]
pub struct Password(String);

impl Password {
    pub fn new(s: impl Into<String>) -> Self {
        Password(s.into())
    }
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
    pub(crate) fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for Password {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(if self.0.is_empty() { "Password(none)" } else { "Password(***)" })
    }
}

impl From<&str> for Password {
    fn from(s: &str) -> Self {
        Password(s.to_string())
    }
}

/// A rectangle in the overlay page's own pixels (its design size, not OBS's canvas).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

impl Rect {
    pub const fn new(x: f64, y: f64, w: f64, h: f64) -> Self {
        Rect { x, y, w, h }
    }
}

/// The overlay's design size when the theme pack does not give one.
pub const OVERLAY_SIZE: (u32, u32) = (1920, 1080);
/// The replay clip's window in the theme's `replay` scene (overlay pixels).
pub const CLIP_WINDOW: Rect = Rect::new(80.0, 150.0, 1180.0, 664.0);
/// The live camera's window in the theme's `replay` scene (overlay pixels).
pub const CAMERA_WINDOW: Rect = Rect::new(1320.0, 150.0, 520.0, 292.0);

#[derive(Clone, Debug)]
pub struct Config {
    /// "127.0.0.1"
    pub host: String,
    /// 4455
    pub port: u16,
    pub password: Password,
    /// Input name of the camera feed, used by "Set up OBS for me".
    pub camera_source: Option<String>,
    /// Input name muted by Panic.
    pub venue_mic: Option<String>,
    /// Replay buffer length in seconds: setup sets the clean recorder's `replay_duration` to it
    /// (the built-in Replay Buffer's length is set in OBS).
    pub replay_len_s: u32,
    /// A replay shows this many seconds of footage from its start point on ([`ReplayAsk`]); 0
    /// plays the whole clip. Changed on a live session with [`Cmd::SetReplayShow`].
    pub replay_show_s: u32,
    /// A replay starts this many seconds of footage before its anchor (the lights, or the Replay
    /// key press). Changed on a live session with [`Cmd::SetReplayBack`].
    pub replay_back_s: u32,
    /// Replay playback speed in percent: 50, 75 or 100 (anything else plays at 100). Changed on a
    /// live session with [`Cmd::SetReplaySpeed`].
    pub replay_speed_pct: u32,
    /// The still image shown by SD Safe.
    pub safe_slate: PathBuf,
    /// The overlay page's design size; the browser source renders at this size and is scaled
    /// to fit OBS's canvas.
    pub overlay_size: (u32, u32),
    /// Where SD Replay shows the clip, in overlay pixels (a window in the theme's replay plate).
    pub clip_window: Rect,
    /// Where SD Replay shows the live camera, in overlay pixels.
    pub camera_window: Rect,
    /// Record the replay from the clean camera picture with the Source Record plugin, when it is
    /// installed (the built-in Replay Buffer records the program, overlay included). Changed on a
    /// live session with [`Cmd::SetCleanReplay`].
    pub clean_replay: bool,
    /// Folder the clean clips are written to; empty lets the plugin use its own default folder.
    pub clean_replay_dir: PathBuf,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            host: "127.0.0.1".into(),
            port: 4455,
            password: Password::default(),
            camera_source: None,
            venue_mic: None,
            replay_len_s: 30,
            replay_show_s: 11,
            replay_back_s: 14,
            replay_speed_pct: 100,
            safe_slate: PathBuf::new(),
            overlay_size: OVERLAY_SIZE,
            clip_window: CLIP_WINDOW,
            camera_window: CAMERA_WINDOW,
            clean_replay: true,
            clean_replay_dir: PathBuf::new(),
        }
    }
}

/// The replay speed actually used for `pct`: 50, 75 or 100 as given, anything else 100.
pub fn replay_speed(pct: u32) -> u32 {
    match pct {
        50 | 75 => pct,
        _ => 100,
    }
}

/// Timings. [`connect`] uses the defaults; tests shorten them with [`connect_with`].
#[derive(Clone, Copy, Debug)]
pub struct Tuning {
    /// How long to wait for the replay file event.
    pub save_timeout: Duration,
    /// How long to wait for the Source Record plugin's "replay_buffer_saved" event before the
    /// replay falls back to the built-in Replay Buffer.
    pub clean_save_timeout: Duration,
    /// How long an ordinary request may take.
    pub request_timeout: Duration,
    /// How long each Panic request may take.
    pub panic_timeout: Duration,
    /// Handshake limit.
    pub connect_timeout: Duration,
    pub backoff_min: Duration,
    pub backoff_max: Duration,
    /// Stream status poll; also detects a silently dead connection.
    pub poll: Duration,
}

impl Default for Tuning {
    fn default() -> Self {
        Tuning {
            save_timeout: Duration::from_secs(5),
            clean_save_timeout: Duration::from_secs(3),
            request_timeout: Duration::from_secs(5),
            panic_timeout: Duration::from_secs(3),
            connect_timeout: Duration::from_secs(5),
            backoff_min: Duration::from_secs(1),
            backoff_max: Duration::from_secs(15),
            poll: Duration::from_secs(5),
        }
    }
}

/// What the app knows about a replay it asks for. The replay shows the footage from
/// `replay_back_s` before the anchor on (the lights, or the Replay key press), for
/// `replay_show_s` seconds.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ReplayAsk {
    /// Milliseconds from the anchor to the moment the app sent the command. The crate adds the
    /// time until it asks OBS to save, so it knows where the anchor is in the clip.
    pub since_anchor_ms: u32,
    /// Prepare only (save, load the file, read its duration), answer `Update::ReplayPrepared` and
    /// wait for [`Cmd::ShowReplay`] to switch the scene and seek: the app covers that with a wipe.
    pub hold: bool,
}

/// The border around the growing camera ([`Cmd::GrowCamera`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Border {
    /// `0xRRGGBB`.
    pub rgb: u32,
    /// Thickness in overlay pixels (scaled to the canvas like every window).
    pub px: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Cmd {
    Scene(ObsScene),
    /// Save the buffer and put the replay on air (or only prepare it, with `hold`).
    SaveReplay(ReplayAsk),
    /// Put the replay that `SaveReplay` with `hold` prepared on air: SD Replay on program, then
    /// the seek. Answered with `ReplayShown` (after `ReplayWindow`) or `ReplayFailed`.
    ShowReplay,
    /// Stop the replay clip (and forget a prepared one that was never shown).
    StopReplay,
    MuteVenueMic(bool),
    Panic,
    StartStream,
    StopStream,
    SetupScenes,
    /// Re-check everything now (and retry at once if disconnected or auth failed).
    TestConnection,
    Screenshot { width: u32 },
    /// From the next replay on, show this many seconds of footage. No reconnect.
    SetReplayShow(u32),
    /// From the next replay on, start this many seconds before the anchor. No reconnect.
    SetReplayBack(u32),
    /// From the next replay on, play at this speed in percent (50, 75 or 100; anything else
    /// plays at 100). No reconnect.
    SetReplaySpeed(u32),
    /// Reload the "SD Overlay" browser source without its cache (after a new theme pack).
    /// A failure is reported as `CmdFailed`.
    RefreshOverlay,
    /// Switch clean replay (Source Record) on or off on the live session. Off sends nothing and
    /// uses the built-in Replay Buffer; on checks the plugin and our filter again.
    SetCleanReplay(bool),
    /// Switch the audio meter stream (`InputVolumeMeters`) on or off on the live session, with a
    /// `Reidentify`: no reconnect. On by default; remembered across reconnects. Mute changes are
    /// reported either way.
    SetAudioMeters(bool),
    /// Save the clean recorder's buffer (Source Record on "SD Camera") as a clip without touching
    /// the program scene or the replay source. Answered with `ClipSaved(path)` or `ClipFailed`.
    /// Clean only: with the clean recorder not ready it fails with "Clean recorder not ready"
    /// (the built-in buffer records the program, overlay included). A replay and a clip asked for
    /// at the same moment share one save and one file.
    SaveClip,
    /// Start OBS's local recording. Already recording is no error. A failure is `CmdFailed`.
    StartRecord,
    /// Stop OBS's local recording. Not recording is no error. A failure is `CmdFailed`.
    StopRecord,
    /// A chapter marker in the recording (`CreateRecordChapter`). Skipped quietly while OBS is
    /// not recording; a recording format without chapters (only Hybrid MP4 has them) is reported
    /// once as `CmdFailed`.
    RecordChapter(String),
    /// The way back from a replay, ONE animation of SD Replay's camera item, one step per OBS video
    /// frame (one `RequestBatch`; plain requests about every 33 ms when OBS refuses it): over
    /// `lift_ms` it lifts to 104 % about its centre while the `border` (if any, and if "SD Replay
    /// Frame" is in the scene) grows to its thickness behind it; over `ms` it grows to the whole
    /// canvas, the border riding on it and ending off screen. Answered with `CameraGrown` after
    /// the last step. Both items are put back off air: once another scene is on program, and
    /// before the next replay goes on air. No camera item in SD Replay: nothing moves.
    GrowCamera { lift_ms: u32, ms: u32, border: Option<Border> },
    /// Mute or unmute one input (`SetInputMute`). A failure is reported as `CmdFailed`; the new
    /// state comes back as an `Update::Audio` with OBS's `InputMuteStateChanged`.
    SetInputMute { input: String, muted: bool },
    /// Set one input's fader to `db` dB (`SetInputVolume` with `inputVolumeDb`). A failure is
    /// reported as `CmdFailed`; the new volume comes back as an `Update::Audio` with OBS's
    /// `InputVolumeChanged`.
    SetInputVolume { input: String, db: i32 },
}

/// One audio input's level over the last meter window ([`AUDIO_WINDOW`]).
#[derive(Clone, Debug, PartialEq)]
pub struct AudioLevel {
    pub input: String,
    /// The highest post-fader sample peak in the window, in dBFS, -100 (silence) to 0.
    pub peak_db: f32,
    pub muted: bool,
    /// The input's fader in dB (`inputVolumeDb`; -100 for -inf), `None` until OBS has said.
    pub volume_db: Option<f32>,
}

/// The audio meter window: at most one `Update::Audio` per window from the meter stream.
pub const AUDIO_WINDOW: Duration = Duration::from_millis(200);

/// What the health sweep found. `None` where OBS did not answer (or, for the stream figures,
/// while not live). The stream key is never read: only whether a server is set.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Health {
    /// Stream output frames skipped by the network process and delivered (`GetStreamStatus`).
    pub stream_skipped_frames: Option<u64>,
    pub stream_total_frames: Option<u64>,
    /// Stream output congestion, 0 to 1 (`GetStreamStatus` `outputCongestion`).
    pub congestion: Option<f64>,
    /// Frames the render thread skipped and rendered (`GetStats`).
    pub render_skipped_frames: Option<u64>,
    pub render_total_frames: Option<u64>,
    /// Frames the output (encode) thread skipped and output (`GetStats`).
    pub encode_skipped_frames: Option<u64>,
    pub encode_total_frames: Option<u64>,
    pub cpu_percent: Option<f64>,
    /// Free space where OBS records, in MB (`GetStats` `availableDiskSpace`).
    pub disk_free_mb: Option<f64>,
    /// A local recording is running (`GetRecordStatus`).
    pub recording: Option<bool>,
    /// Canvas (base) and output size (`GetVideoSettings`).
    pub canvas: Option<(u32, u32)>,
    pub output: Option<(u32, u32)>,
    pub fps: Option<f64>,
    /// A stream server is set in OBS (`GetStreamServiceSettings`: `server` present).
    pub stream_destination: Option<bool>,
    /// Every scene's name (`GetSceneList`), for "are our scenes there".
    pub scenes: Option<Vec<String>>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Status {
    Connecting,
    Connected { obs_version: String },
    AuthFailed,
    Unreachable,
    Reconnecting,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SetupReport {
    pub created_scenes: Vec<String>,
    pub existing_scenes: Vec<String>,
    pub created_sources: Vec<String>,
    pub existing_sources: Vec<String>,
    /// OBS's canvas (base) size the layout was computed for.
    pub canvas: (u32, u32),
    /// SD scenes that already existed and were laid out again: every expected item positioned
    /// and stacked as the theme needs.
    pub repaired_scenes: Vec<String>,
    /// Items that were missing from an existing SD scene and were added, as "SD Overlay in SD Live".
    pub added_items: Vec<String>,
    /// Source Record filters created, found already right, or whose settings were corrected
    /// (each as "SD Clean Replay on SD Camera").
    pub created_filters: Vec<String>,
    pub existing_filters: Vec<String>,
    pub updated_filters: Vec<String>,
    /// What a created or corrected filter was set to, one phrase per setting: "keyframe every
    /// 1 s (was automatic)", "buffer 30 s (was 20 s)".
    pub filter_settings: Vec<String>,
    /// SD inputs this run muted (the replay clip: no slowed-down audio on the stream).
    pub muted_sources: Vec<String>,
    /// Things the operator should know (no camera chosen, ...).
    pub notes: Vec<String>,
}

#[derive(Clone, Debug, PartialEq)]
#[allow(clippy::large_enum_variant)] // SetupDone carries the whole report; boxing it would change the app-facing API
pub enum Update {
    Status(Status),
    ProgramScene(String),
    /// The file the replay that is about to be reported plays (sent just before `ReplaySaved`),
    /// so the app can delete its own old clips. Only clips the app asked OBS to save are reported.
    ReplayClip(String),
    /// The replay is on air (SD Replay on program, the seek done or given up).
    ReplaySaved,
    /// Sent before `ReplaySaved` (or `ReplayShown`) when the replay could not start where it
    /// should: OBS did not take the seek, or the clip is shorter than the look-back. It plays
    /// from the start of the clip.
    ReplayFromStart,
    /// `SaveReplay` with `hold`: the clip is saved and loaded off air (after `ReplayClip`).
    /// `ShowReplay` puts it on air.
    ReplayPrepared,
    /// `ShowReplay` is done: SD Replay is on program and the seek done or given up.
    ReplayShown,
    /// Sent just before `ReplaySaved` or `ReplayShown`: milliseconds of footage from where the
    /// clip really is (the cursor read after the seek) to the end of the replay's window, at most
    /// `replay_show_s` plus 5 s. On screen it lasts this divided by the speed. Not sent when the
    /// clip's duration never showed up.
    ReplayWindow { footage_ms: u32 },
    ReplayFailed(String),
    ReplayEnded,
    Stream { live: bool, secs: Option<u32> },
    ReplayBuffer { enabled: bool, running: bool },
    SetupDone(SetupReport),
    SetupFailed(String),
    PanicDone,
    PanicFailed(String),
    /// PNG or JPEG bytes of the program scene.
    Screenshot(Vec<u8>),
    Inputs(Vec<String>),
    /// A command with no update of its own failed (scene switch, stream start, ...).
    CmdFailed(String),
    /// What the Source Record check found: on connect, on `TestConnection`, after setup and when
    /// a clean replay fails.
    CleanReplay(CleanReplay),
    /// Every audio input (inputs without audio are left out), sorted by name: once per
    /// [`AUDIO_WINDOW`] while the meter stream is on (at most 5 a second), at once when an input's
    /// mute or volume changes, and after each health sweep. An input is reported once its mute
    /// state is known.
    Audio(Vec<AudioLevel>),
    /// On connect, on `TestConnection`, and every `Tuning::poll` while connected (the canvas
    /// and the stream destination from the last full sweep).
    Health(Health),
    /// `Cmd::SaveClip` saved the clean recorder's buffer to this file.
    ClipSaved(String),
    /// `Cmd::SaveClip` did not save: why, in plain words.
    ClipFailed(String),
    /// OBS's local recording started or stopped (`RecordStateChanged`), and on connect and
    /// `TestConnection` (`GetRecordStatus`). `path` is the finished file when it stopped.
    Record { active: bool, path: Option<String> },
    /// `Cmd::GrowCamera` is done: `ok` is false when the camera could not be animated (no camera
    /// item in SD Replay, OBS did not answer, a step failed, Panic).
    CameraGrown { ok: bool },
}

/// State of the clean (overlay-free) replay.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CleanReplay {
    /// The Source Record plugin is not in OBS: replays include the overlay.
    PluginMissing,
    /// The plugin is there but "SD Camera" with its "SD Clean Replay" filter is not: run setup.
    NotSetUp,
    Ready,
    /// Switched off by the operator.
    Off,
    /// The check or a clean replay failed; replays use the built-in buffer.
    Failed(String),
}

/// The handle the UI thread holds. Dropping it stops the connection thread.
pub struct Obs {
    cmd_tx: mpsc::UnboundedSender<(Cmd, u64)>,
    /// Counts Panics sent. A command is stamped with the count when it is sent; one that is
    /// handled after a later Panic (which jumps the queue) is stale and dropped, so a command queued
    /// before Panic can never put a scene on air over the safe slate.
    panic_seq: Arc<AtomicU64>,
    panic_tx: mpsc::UnboundedSender<()>,
    updates: std_mpsc::Receiver<Update>,
}

impl Obs {
    /// Next update, if any. Never blocks.
    pub fn try_recv(&self) -> Option<Update> {
        self.updates.try_recv().ok()
    }

    /// Queue a command. Never blocks. `Panic` takes a separate lane that is served first.
    pub fn send(&self, cmd: Cmd) {
        if cmd == Cmd::Panic {
            self.panic_seq.fetch_add(1, Ordering::SeqCst);
            let _ = self.panic_tx.send(());
        } else {
            let _ = self.cmd_tx.send((cmd, self.panic_seq.load(Ordering::SeqCst)));
        }
    }
}

/// Start the connection thread. Reconnects by itself.
pub fn connect(config: Config) -> Obs {
    connect_with(config, Tuning::default())
}

pub fn connect_with(config: Config, tuning: Tuning) -> Obs {
    let (cmd_tx, cmd_rx) = mpsc::unbounded_channel();
    let (panic_tx, panic_rx) = mpsc::unbounded_channel();
    let (up_tx, up_rx) = std_mpsc::channel();
    let panic_seq = Arc::new(AtomicU64::new(0));
    let seq = panic_seq.clone();
    let spawned = std::thread::Builder::new().name("sd-obs".into()).spawn(move || {
        if let Ok(rt) = tokio::runtime::Builder::new_current_thread().enable_all().build() {
            rt.block_on(conn::supervise(config, tuning, up_tx, seq, cmd_rx, panic_rx));
        }
    });
    drop(spawned);
    Obs { cmd_tx, panic_seq, panic_tx, updates: up_rx }
}
