//! The OBS session behind the OBS tab, mirroring `lc.rs`.
//!
//! [`connect`] starts `sd_obs::connect` (its own thread, reconnects by itself); [`poll`] (from
//! `dispatch::poll`) drains it without blocking and hands each `Update` to [`handle_update`].
//! Commands go out through a [`Sink`]: the real `sd_obs::Obs`, or a recorder that tests and
//! headless scenes use so nothing ever opens a connection. While a session exists, the engine's
//! OBS effects go to it (`effects::Outputs::real`) instead of the simulated OBS.
//!
//! The WebSocket password lives in the masked field (`ObsForm::password`), in the
//! `sd_obs::Config` handed to the crate (whose `Password` never shows in `Debug`) and, after a
//! successful connect, in Windows Credential Manager (`persist.rs`), never in the settings file.
//! Nothing here derives `Debug`, logs it or puts it in the element tree; Disconnect wipes the
//! field unless the password is saved. A one-way fingerprint of address and password tells Test
//! connection whether the fields changed.
//!
//! The program monitor asks for `Cmd::Screenshot` while connected and the Live desk tab shows:
//! the next as soon as the last has arrived, one at a time and at most [`SHOT_MAX_PER_S`] a
//! second, as wide as the monitor is on screen. The bytes are decoded by Rune's `ImageCache` on
//! its worker, never on the frame path, one at a time: a screenshot that arrives while another
//! decodes waits, and a newer one replaces it (frames are skipped, never queued). Only the latest
//! decoded frame is kept.
//!
//! The replay (`obs_replay.rs`): its updates, its end timed from the footage the crate reports,
//! the safety net ([`REPLAY_GRACE_S`] after that end) and the late-replay guard (a replay OBS saved
//! after the engine dropped it is taken off air again). The wipe around it is `wipe.rs`.
//!
//! `rules.replay_show_s`, `rules.replay_back_s` and `rules.replay_speed_pct` go to the crate in
//! its `Config` (with the buffer, `effects::replay_buffer_s`); a later change is sent on the next
//! poll, without a reconnect (`obs_replay::sync`). The "Replay picture" choice
//! (clean replay) goes the same way as `Cmd::SetCleanReplay`; the rest of it is in `obs_clean.rs`.

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::path::PathBuf;

use rune::{Image, ImageCache};
use sd_core::Event;
use sd_model::Link;
use sd_obs::{CleanReplay, Cmd, Config, Password, SetupReport, Status, Update};

use crate::dispatch::dispatch;
use crate::pack::Active;
use crate::state::{App, Tab};

pub const DEFAULT_PORT: u16 = 4455;
/// How often the session is drained while it runs (Rune seconds).
const OBS_WAKE_S: f64 = 0.25;
/// Program monitor: at most this many screenshots a second while the Live desk shows.
pub const SHOT_MAX_PER_S: f64 = 30.0;
/// How often the session is drained while a screenshot is on its way or decoding: a frame
/// (Rune waits about a frame for any sooner wake anyway).
const SHOT_CHECK_S: f64 = 1.0 / 60.0;
/// Screenshot widths: the monitor's on-screen pixel width rounded up to one of these.
pub const SHOT_WIDTHS: [u32; 4] = [640, 960, 1280, 1920];
/// The width asked for before the monitor has been laid out.
pub const SHOT_WIDTH: u32 = 960;
/// Replay safety net: the desk returns to Live this long after the replay's on-screen time.
pub const REPLAY_GRACE_S: f64 = 5.0;
/// The crate stays silent when a screenshot fails; after this long another may be asked for.
const SHOT_TIMEOUT_S: f64 = 3.0;
/// Most updates handled in one poll (the rest wait for the next).
const MAX_UPDATES_PER_POLL: usize = 256;
/// Most commands a recording sink keeps.
const RECORD_CAP: usize = 512;
/// The "Mute on Panic" choice that mutes nothing.
pub const MUTE_NONE: &str = "none";

/// Where OBS commands go.
pub enum Sink {
    Real(sd_obs::Obs),
    /// Tests and headless scenes: records what would be sent and never touches the network.
    /// `reconnects` counts the times the session would have been restarted with a new config;
    /// `incoming` is what tests have queued for `poll` to drain as if OBS had sent it.
    Record { sent: Vec<Cmd>, reconnects: u32, incoming: std::collections::VecDeque<Update> },
}

impl Sink {
    pub fn recorder() -> Sink {
        Sink::Record { sent: Vec::new(), reconnects: 0, incoming: std::collections::VecDeque::new() }
    }

    pub fn send(&mut self, cmd: Cmd) {
        match self {
            Sink::Real(obs) => obs.send(cmd),
            Sink::Record { sent, .. } => {
                if sent.len() >= RECORD_CAP {
                    sent.remove(0);
                }
                sent.push(cmd);
            }
        }
    }

    fn try_recv(&mut self) -> Option<Update> {
        match self {
            Sink::Real(obs) => obs.try_recv(),
            Sink::Record { incoming, .. } => incoming.pop_front(),
        }
    }

    /// What a recorder has recorded (empty for the real client).
    #[cfg(test)]
    pub fn sent(&self) -> &[Cmd] {
        match self {
            Sink::Real(_) => &[],
            Sink::Record { sent, .. } => sent,
        }
    }
}

/// The session as effects see it (`Outputs::real`).
pub struct RealObs {
    pub sink: Sink,
    /// The last status was `Connected`.
    pub connected: bool,
    /// A venue mic is set, so Panic mutes one.
    pub mutes_mic: bool,
    /// The `replay_show_s` the crate has (its `Config`, then each `Cmd::SetReplayShow`).
    pub replay_show_s: u32,
    /// The `replay_back_s` the crate has (its `Config`, then each `Cmd::SetReplayBack`).
    pub replay_back_s: u32,
    /// The `replay_speed_pct` the crate has (its `Config`, then each `Cmd::SetReplaySpeed`).
    pub replay_speed_pct: u32,
    /// The `clean_replay` the crate has (its `Config`, then each `Cmd::SetCleanReplay`).
    pub clean_replay: bool,
    /// The buffer length the crate has (its `Config`; setup gives it to the clean recorder).
    pub replay_len_s: u32,
    /// The clean recorder's buffer in OBS, once "Set up OBS for me" set it in this session.
    pub buffer_s: Option<u32>,
}

#[derive(Clone, PartialEq, Eq)]
pub enum SetupState {
    Idle,
    Running,
    Done(Box<SetupReport>),
    Failed(String),
}

/// What the session has reported, for the OBS tab, the status strip and the monitor.
pub struct ObsConn {
    /// `None` without a session.
    pub status: Option<Status>,
    /// "127.0.0.1:4455", for log lines.
    pub address: String,
    /// The address field could not be read.
    pub address_error: Option<&'static str>,
    /// Fingerprint of the address and password the session was started with.
    key: u64,
    /// Input names from the latest `Update::Inputs`.
    pub inputs: Vec<String>,
    pub program: Option<String>,
    pub setup: SetupState,
    /// `(enabled, running)` from the latest `Update::ReplayBuffer`.
    pub buffer: Option<(bool, bool)>,
    /// The stream was live at some point in this session ("Ended" rather than "Not live").
    pub was_live: bool,
    /// Live: the elapsed seconds OBS reported and the Rune clock then; counted on locally.
    stream_at: Option<(u32, f64)>,
    /// Stop stream was pressed once and waits for Confirm stop.
    pub stop_confirm: bool,
    /// The last Panic could not reach OBS: the manual steps show until OBS confirms one.
    pub panic_failed: bool,
    /// When the outstanding screenshot was asked for.
    shot_sent: Option<f64>,
    /// No screenshot is asked for before this (the rate cap).
    next_shot: f64,
    /// The screenshot being decoded.
    decoding: Option<Image>,
    /// The newest screenshot that arrived while another was decoding; a newer one replaces it.
    waiting: Option<Vec<u8>>,
    /// The newest decoded screenshot, drawn in the program monitor.
    pub frame: Option<Image>,
    /// The program monitor's width in physical pixels, from its last layout.
    pub monitor_px: Option<f32>,
    /// When the desk was first seen on Replay in this session (the safety net's start).
    pub replay_since: Option<f64>,
    /// The safety net already ended this replay.
    pub replay_rescued: bool,
    /// "Replay played from the start of the clip." was logged in this session.
    pub seek_missed_said: bool,
    /// The footage the crate reported for the replay about to be on air (`Update::ReplayWindow`).
    pub replay_footage_ms: Option<u32>,
    /// When the replay on air ends (`obs_replay::start_end`).
    pub replay_end_at: Option<f64>,
    /// The latest `Update::CleanReplay` (`obs_clean.rs`).
    pub clean: Option<CleanReplay>,
    /// "Clean replays are on." was logged in this session.
    pub clean_ready_said: bool,
}

impl ObsConn {
    pub fn new() -> ObsConn {
        ObsConn {
            status: None,
            address: String::new(),
            address_error: None,
            key: 0,
            inputs: Vec::new(),
            program: None,
            setup: SetupState::Idle,
            buffer: None,
            was_live: false,
            stream_at: None,
            stop_confirm: false,
            panic_failed: false,
            shot_sent: None,
            next_shot: 0.0,
            decoding: None,
            waiting: None,
            frame: None,
            monitor_px: None,
            replay_since: None,
            replay_rescued: false,
            seek_missed_said: false,
            replay_footage_ms: None,
            replay_end_at: None,
            clean: None,
            clean_ready_said: false,
        }
    }

    pub fn connected(&self) -> bool {
        matches!(self.status, Some(Status::Connected { .. }))
    }

    pub fn live(&self) -> bool {
        self.stream_at.is_some()
    }

    /// Screenshots held for the decoder: the one decoding and the one waiting (at most 2).
    #[cfg(test)]
    pub fn decode_backlog(&self) -> usize {
        usize::from(self.decoding.is_some()) + usize::from(self.waiting.is_some())
    }

    /// OBS is known not to be running (the red banner).
    pub fn not_running(&self) -> bool {
        matches!(self.status, Some(Status::Unreachable | Status::Reconnecting))
    }

    /// The OBS light's state words.
    pub fn light(&self) -> &'static str {
        match self.status {
            None => "Not connected",
            Some(Status::Connecting) => "Connecting",
            Some(Status::Connected { .. }) => "Connected",
            Some(Status::AuthFailed) => "Wrong OBS password",
            Some(Status::Unreachable) => "Not running",
            Some(Status::Reconnecting) => "Reconnecting",
        }
    }

    /// The Replay buffer light's state words.
    pub fn buffer_light(&self) -> &'static str {
        match self.buffer {
            _ if !self.connected() => "Unknown",
            None => "Checking",
            Some((false, _)) => "Off in OBS settings",
            Some((true, true)) => "Running",
            Some((true, false)) => "Stopped",
        }
    }

    /// The OBS tab's status line.
    pub fn status_line(&self) -> (Link, String) {
        if let Some(why) = self.address_error {
            return (Link::Down, why.to_string());
        }
        match &self.status {
            None => (Link::Unknown, "Not connected".into()),
            Some(Status::Connecting) => (Link::Warn, format!("Connecting to {}", self.address)),
            Some(Status::Connected { obs_version }) => (Link::Ok, format!("Connected to OBS {obs_version}")),
            Some(Status::AuthFailed) => (Link::Down, "Wrong OBS password".into()),
            Some(Status::Unreachable) => (Link::Down, format!("OBS is not running at {}. Retrying.", self.address)),
            Some(Status::Reconnecting) => (Link::Down, "Connection lost. Reconnecting.".into()),
        }
    }
}

/// "ws://127.0.0.1:4455", "127.0.0.1:4455" or a bare host (port 4455) as host and port.
pub fn parse_address(text: &str) -> Result<(String, u16), &'static str> {
    let mut s = text.trim();
    if s.len() >= 5 && s[..5].eq_ignore_ascii_case("ws://") {
        s = &s[5..];
    } else if s.contains("://") {
        return Err("Use an address like ws://127.0.0.1:4455");
    }
    let s = s.trim_end_matches('/');
    if s.is_empty() {
        return Err("Enter the OBS address first");
    }
    let (host, port) = if let Some(rest) = s.strip_prefix('[') {
        // [::1]:4455
        let (host, after) = rest.split_once(']').ok_or("Use an address like ws://127.0.0.1:4455")?;
        (host, after.strip_prefix(':'))
    } else {
        match s.rsplit_once(':') {
            Some((h, p)) if !h.contains(':') => (h, Some(p)),
            Some(_) => (s, None),
            None => (s, None),
        }
    };
    if host.is_empty() || host.contains(['/', ' ']) {
        return Err("Use an address like ws://127.0.0.1:4455");
    }
    let port = match port {
        None => DEFAULT_PORT,
        Some(p) => p.parse::<u16>().ok().filter(|p| *p > 0).ok_or("The port must be a number like 4455")?,
    };
    Ok((host.to_string(), port))
}

fn fingerprint(app: &App) -> u64 {
    let mut h = DefaultHasher::new();
    app.obs_form.address.text.trim().hash(&mut h);
    app.obs_form.password.text.hash(&mut h);
    h.finish()
}

fn venue_mic(app: &App) -> Option<String> {
    Some(app.obs_form.mute.clone()).filter(|m| m != MUTE_NONE && !m.is_empty())
}

/// Connect: starts the OBS client with the tab's fields. Does nothing while a session runs.
pub fn connect(app: &mut App) {
    if app.out.real.is_some() {
        return;
    }
    let (host, port) = match parse_address(&app.obs_form.address.text) {
        Ok(a) => a,
        Err(why) => {
            app.obs_conn.address_error = Some(why);
            return;
        }
    };
    // The active pack's slate (an absolute path for OBS) and layout, already in memory: nothing
    // is read from disk here. Without a pack SD Safe's image would have no file, so the log
    // says so.
    let pack = app.packs.active.as_ref();
    let safe_slate = pack.map(Active::slate_path).unwrap_or_default();
    if pack.is_none() {
        app.say("No theme pack yet: Set up OBS for me would give SD Safe no image.");
    }
    let config = config(app, app.packs.active.as_ref(), host.clone(), port, safe_slate);
    begin(app, Sink::Real(sd_obs::connect(config)), format!("{host}:{port}"));
}

/// The client's configuration from the OBS tab's fields and the theme pack.
pub fn config(app: &App, pack: Option<&Active>, host: String, port: u16, safe_slate: PathBuf) -> Config {
    let (overlay_size, clip_window, camera_window) = crate::pack::obs_layout(pack);
    Config {
        host,
        port,
        password: Password::new(app.obs_form.password.text.clone()),
        camera_source: app.obs_form.camera.clone(),
        venue_mic: venue_mic(app),
        replay_len_s: crate::effects::replay_buffer_s(&app.engine.rules),
        replay_show_s: app.engine.rules.replay_show_s,
        replay_back_s: crate::obs_replay::back_now(app),
        replay_speed_pct: app.engine.rules.replay_speed_pct,
        safe_slate,
        overlay_size,
        clip_window,
        camera_window,
        clean_replay: app.obs_form.clean_replay,
        clean_replay_dir: app.obs_form.replay_dir.clone(),
    }
}

/// Starts a session on `sink`. `connect` passes the real client; tests and scenes a recorder.
pub fn begin(app: &mut App, mut sink: Sink, address: String) {
    // A Panic in force carries over: the crate puts SD Safe on air as soon as OBS answers.
    if app.engine.desk.panic.is_on() {
        sink.send(Cmd::Panic);
    }
    let mutes_mic = venue_mic(app).is_some();
    // `connect` built the crate's `Config` from the same rules.
    let r = &app.engine.rules;
    let (replay_show_s, replay_back_s, replay_speed_pct) = (r.replay_show_s, crate::obs_replay::back_now(app), r.replay_speed_pct);
    let clean_replay = app.obs_form.clean_replay;
    let replay_len_s = crate::effects::replay_buffer_s(r);
    app.out.real = Some(RealObs { sink, connected: false, mutes_mic, replay_show_s, replay_back_s, replay_speed_pct, clean_replay, replay_len_s, buffer_s: None });
    crate::persist::obs_trying(app);
    let key = fingerprint(app);
    // The monitor's width is the window's, not the session's: it reports again only on a resize.
    let monitor_px = app.obs_conn.monitor_px;
    app.obs_conn = ObsConn { status: Some(Status::Connecting), address: address.clone(), key, monitor_px, ..ObsConn::new() };
    crate::ready::session_reset(app);
    app.obs_simulated = false;
    app.status.obs = Link::Warn;
    app.status.stream = Link::Unknown;
    app.status.stream_secs = None;
    app.status.replay_buffer = Link::Unknown;
    app.status.replay_secs = None;
    app.say(format!("Connecting to OBS at {address}."));
}

/// Ends the session without wiping anything. A replay waiting on the old session would never be
/// answered, so the engine is told it failed or ended.
fn end_session(app: &mut App, clock: f64) {
    crate::wipe::obs_lost(app, clock);
    app.out.real = None;
    // No session: scene changes stay in the app until the next one (the banner says so).
    app.obs_simulated = true;
    app.obs_conn = ObsConn { monitor_px: app.obs_conn.monitor_px, ..ObsConn::new() };
    crate::ready::session_reset(app);
    dispatch(app, Event::ReplayFailed, clock);
    if app.engine.desk.replay {
        dispatch(app, Event::ReplayEnded, clock);
    }
}

/// Restarts the session with the tab's current fields (camera, mic, address, password). The
/// last scene asked for is sent again so the new session restores it.
pub fn reconnect(app: &mut App, clock: f64) {
    match app.out.real.as_mut().map(|r| &mut r.sink) {
        None => {}
        Some(Sink::Record { reconnects, .. }) => *reconnects += 1,
        Some(Sink::Real(_)) => {
            end_session(app, clock);
            // After `end_session`, which may have ended a replay and gone back to Live.
            let scene = app.out.obs.scene;
            let panic = app.engine.desk.panic.is_on();
            connect(app);
            if let Some(real) = &mut app.out.real
                && !panic
            {
                real.sink.send(Cmd::Scene(scene));
            }
        }
    }
}

/// Disconnect: ends the session, wipes the password (unless it is saved) and goes back to the
/// simulated OBS.
pub fn disconnect(app: &mut App, clock: f64) {
    end_session(app, clock);
    app.obs_simulated = true;
    if !app.persist.obs_saved {
        // `clear` wipes the secure buffer; assigning `text` would not.
        app.obs_form.password.clear();
    }
    app.status.obs = Link::Warn;
    app.status.stream = Link::Warn;
    app.status.stream_secs = None;
    app.status.replay_buffer = Link::Warn;
    app.status.replay_secs = None;
    app.say("OBS disconnected. Scene changes are not reaching OBS.");
}

pub fn send(app: &mut App, cmd: Cmd) {
    if let Some(real) = &mut app.out.real {
        real.sink.send(cmd);
    }
}

/// Test connection: re-checks OBS, or restarts the session if the address or password changed.
pub fn test_connection(app: &mut App, clock: f64) {
    if app.out.real.is_none() {
        return;
    }
    if fingerprint(app) != app.obs_conn.key && !app.obs_conn.connected() {
        reconnect(app, clock);
    } else {
        send(app, Cmd::TestConnection);
    }
}

pub fn setup_scenes(app: &mut App) {
    if app.obs_conn.connected() && app.obs_conn.setup != SetupState::Running {
        app.obs_conn.setup = SetupState::Running;
        send(app, Cmd::SetupScenes);
    }
}

/// Camera picker. The crate reads the camera at connect, so a change restarts the session.
pub fn pick_camera(app: &mut App, id: &str, clock: f64) {
    if app.obs_form.camera.as_deref() == Some(id) {
        return;
    }
    app.obs_form.camera = Some(id.to_string());
    reconnect(app, clock);
}

/// Mute on Panic picker; restarts the session like the camera.
pub fn pick_mute(app: &mut App, id: &str, clock: f64) {
    if app.obs_form.mute == id {
        return;
    }
    app.obs_form.mute = id.to_string();
    if let Some(real) = &mut app.out.real {
        real.mutes_mic = id != MUTE_NONE;
    }
    reconnect(app, clock);
}

/// Start stream (`ready::start_pressed`: "Start anyway" first with red ready-check lines), or the
/// first press of Stop stream (the second, Confirm stop, sends it).
pub fn stream_pressed(app: &mut App) {
    if !app.obs_conn.connected() {
        return;
    }
    if !app.obs_conn.live() {
        crate::ready::start_pressed(app);
    } else if app.obs_conn.stop_confirm {
        app.obs_conn.stop_confirm = false;
        send(app, Cmd::StopStream);
        app.say("Stop stream sent to OBS.");
        crate::obs_record::stream_stopping(app);
    } else {
        app.obs_conn.stop_confirm = true;
    }
}

pub fn cancel_stop(app: &mut App) {
    app.obs_conn.stop_confirm = false;
}

pub fn sentence(s: &str) -> String {
    format!("{}.", s.trim_end_matches('.'))
}

fn on_status(app: &mut App, status: Status) {
    if app.obs_conn.status.as_ref() == Some(&status) {
        return;
    }
    let connected = matches!(status, Status::Connected { .. });
    if let Some(real) = &mut app.out.real {
        real.connected = connected;
    }
    let c = &mut app.obs_conn;
    if !connected {
        c.frame = None;
        c.decoding = None;
        c.waiting = None;
        c.shot_sent = None;
        c.stop_confirm = false;
        c.stream_at = None;
        c.buffer = None;
        app.status.stream_secs = None;
        app.status.replay_secs = None;
        app.status.replay_buffer = Link::Unknown;
    }
    let line = match &status {
        Status::Connecting => {
            app.status.obs = Link::Warn;
            None
        }
        Status::Connected { obs_version } => {
            app.status.obs = Link::Ok;
            app.obs_conn.panic_failed = false;
            crate::persist::obs_connected(app);
            app.obs_conn.status = Some(status.clone());
            crate::obs_pack::on_connected(app);
            Some(format!("OBS {obs_version} connected."))
        }
        Status::AuthFailed => {
            app.status.obs = Link::Down;
            app.status.stream = Link::Unknown;
            Some("OBS: wrong WebSocket password. Fix it on the OBS tab, then press Test connection.".into())
        }
        Status::Unreachable | Status::Reconnecting => {
            app.status.obs = Link::Down;
            app.status.stream = Link::Down;
            Some(if status == Status::Unreachable {
                format!("OBS is not running at {}. Waiting to reconnect.", app.obs_conn.address)
            } else {
                "OBS connection lost. Waiting to reconnect.".into()
            })
        }
    };
    app.obs_conn.status = Some(status);
    if let Some(l) = line {
        app.say(l);
    }
}

/// One update from the client. Plain values in, so tests feed it directly.
pub fn handle_update(app: &mut App, update: Update, clock: f64) {
    match update {
        Update::Status(s) => {
            on_status(app, s);
            if !app.obs_conn.connected() {
                crate::wipe::obs_lost(app, clock);
            }
        }
        Update::ProgramScene(name) => {
            crate::wipe::on_program(app, &name);
            app.obs_conn.program = Some(name);
        }
        u @ (Update::ReplaySaved
        | Update::ReplayPrepared
        | Update::ReplayShown
        | Update::ReplayWindow { .. }
        | Update::ReplayClip(_)
        | Update::ReplayFromStart
        | Update::ReplayEnded
        | Update::ReplayFailed(_)) => crate::obs_replay::on_update(app, u, clock),
        Update::Stream { live, secs } => {
            let was = app.obs_conn.live();
            let c = &mut app.obs_conn;
            if live {
                let s = secs.unwrap_or(0);
                c.stream_at = Some((s, clock));
                c.was_live = true;
                app.status.stream = Link::Ok;
                app.status.stream_secs = Some(s);
            } else {
                c.stream_at = None;
                c.stop_confirm = false;
                app.status.stream = if c.was_live { Link::Down } else { Link::Unknown };
                app.status.stream_secs = None;
            }
            crate::obs_record::on_stream(app, was, live, secs);
            crate::rehearsal::check_on_air(app);
        }
        Update::ReplayBuffer { enabled, running } => {
            let was_off = app.obs_conn.buffer.is_some_and(|(e, _)| !e);
            app.obs_conn.buffer = Some((enabled, running));
            app.status.replay_buffer = if enabled && running { Link::Ok } else { Link::Down };
            app.status.replay_secs = (enabled && running).then_some(app.engine.rules.replay_len_s);
            // With the clean recorder ready replays do not use the built-in buffer: off is no error.
            if !enabled && !was_off && !crate::obs_clean::ready(app) {
                app.say("Replay Buffer is off in OBS. Turn it on in OBS under Settings, Output, Replay Buffer, then press Check again.");
            }
        }
        Update::SetupDone(report) => {
            let list = |v: &[String]| if v.is_empty() { "none".to_string() } else { v.join(", ") };
            app.say(format!("OBS set up. Created: {}. Already there: {}.", list(&report.created_scenes), list(&report.existing_scenes)));
            if !report.repaired_scenes.is_empty() {
                app.say(format!("OBS setup: laid out again for the {}x{} canvas: {}.", report.canvas.0, report.canvas.1, list(&report.repaired_scenes)));
            }
            if !report.added_items.is_empty() {
                app.say(format!("OBS setup: added what was missing: {}.", list(&report.added_items)));
            }
            for note in &report.notes {
                app.say(format!("OBS setup: {}", sentence(note)));
            }
            app.obs_conn.setup = SetupState::Done(Box::new(report));
            crate::obs_replay::setup_done(app);
            // The session was started with the active pack's slate, so SD Safe Slate shows it now.
            if app.packs.obs_slate_stale
                && let Some(name) = app.packs.active.as_ref().map(|p| p.name().to_string())
            {
                app.packs.obs_slate_stale = false;
                app.say(format!("Safe slate in OBS updated for {name}."));
            }
            crate::obs_pack::setup_finished(app, true);
        }
        Update::SetupFailed(why) => {
            app.say(format!("Set up OBS failed: {}", sentence(&why)));
            app.obs_conn.setup = SetupState::Failed(why);
            crate::obs_pack::setup_finished(app, false);
        }
        Update::PanicDone => {
            app.obs_conn.panic_failed = false;
            app.say("OBS confirmed Panic.");
        }
        Update::PanicFailed(why) => {
            app.obs_conn.panic_failed = true;
            app.say(format!("Panic could not reach OBS: {}", sentence(&why)));
        }
        Update::Screenshot(bytes) => {
            app.obs_conn.shot_sent = None;
            // Decoded on Rune's image worker, one at a time; this replaces any older one waiting.
            if app.obs_conn.connected() && app.images.is_some() {
                app.obs_conn.waiting = Some(bytes);
                advance_decode(&mut app.obs_conn, app.images.as_ref());
            }
        }
        Update::Inputs(names) => app.obs_conn.inputs = names,
        Update::CmdFailed(why) => app.say(format!("OBS: {}", sentence(&why))),
        Update::CleanReplay(s) => crate::obs_clean::on_update(app, s),
        Update::Audio(levels) => crate::audio::on_levels(app, levels, clock),
        Update::Health(h) => app.health.on_update(h),
        Update::ClipSaved(path) => crate::clips::saved(app, path),
        Update::ClipFailed(why) => crate::clips::failed(app, why),
        Update::Record { active, path } => crate::obs_record::on_record(app, active, path),
        Update::CameraGrown { ok } => crate::wipe::camera_grown(app, ok, clock),
    }
}

/// From `dispatch::poll`: drains the client without blocking, swaps in a decoded screenshot,
/// counts the stream time and asks for the next screenshot. Returns whether anything shown
/// changed, and when to poll again.
pub fn poll(app: &mut App, clock: f64) -> (bool, Option<f64>) {
    let (clean, back) = (app.obs_form.clean_replay, crate::obs_replay::back_wanted(app));
    let Some(real) = &mut app.out.real else { return (false, None) };
    crate::obs_replay::sync(real, &app.engine.rules, back);
    if real.clean_replay != clean {
        real.clean_replay = clean;
        real.sink.send(Cmd::SetCleanReplay(clean));
    }
    let mut updates = Vec::new();
    while updates.len() < MAX_UPDATES_PER_POLL
        && let Some(u) = real.sink.try_recv()
    {
        updates.push(u);
    }
    crate::audio::sync_meters(app);
    // Level reports repaint only where a meter shows, else only when the audio state changes.
    let mut changed = false;
    for u in updates {
        let before = matches!(u, Update::Audio(_)).then(|| crate::audio::state(app));
        handle_update(app, u, clock);
        changed |= before.is_none_or(|b| crate::audio::meter_shown(app) || crate::audio::state(app) != b);
    }
    let mut wake = clock + OBS_WAKE_S;
    for due in [crate::wipe::poll(app, clock), crate::obs_replay::ended(app, clock), crate::obs_replay::net(app, clock)].into_iter().flatten() {
        wake = wake.min(due);
    }
    changed |= advance_decode(&mut app.obs_conn, app.images.as_ref());
    let c = &mut app.obs_conn;
    if let Some((base, at)) = c.stream_at {
        let secs = base.saturating_add((clock - at).max(0.0) as u32);
        if app.status.stream_secs != Some(secs) {
            app.status.stream_secs = Some(secs);
            changed = true;
        }
    }
    if c.connected() && app.tab == Tab::Live {
        if c.shot_sent.is_some_and(|t| clock - t >= SHOT_TIMEOUT_S) {
            c.shot_sent = None;
        }
        if c.shot_sent.is_none() && clock >= c.next_shot {
            c.shot_sent = Some(clock);
            c.next_shot = clock + 1.0 / SHOT_MAX_PER_S;
            let width = shot_width(c.monitor_px);
            send(app, Cmd::Screenshot { width });
        }
        let c = &app.obs_conn;
        // Updates arrive on a channel that does not wake the window: drain it every frame
        // while one is on its way, else wake when the cap allows the next.
        let busy = c.shot_sent.is_some() || c.decoding.is_some() || c.waiting.is_some();
        wake = wake.min(if busy { clock + SHOT_CHECK_S } else { c.next_shot.max(clock) });
    }
    (changed, Some(wake))
}

/// A finished decode becomes the monitor's frame (the previous one drops: one is kept), and
/// the screenshot waiting, if any, starts decoding. True when the frame changed.
fn advance_decode(c: &mut ObsConn, cache: Option<&ImageCache>) -> bool {
    let mut changed = false;
    if c.decoding.as_ref().is_some_and(Image::is_ready)
        && let Some(img) = c.decoding.take()
        && img.error().is_none()
    {
        c.frame = Some(img);
        changed = true;
    }
    if c.decoding.is_none()
        && let Some(cache) = cache
        && let Some(bytes) = c.waiting.take()
    {
        c.decoding = Some(cache.load(bytes));
    }
    changed
}

/// The screenshot width for a monitor `px` physical pixels wide: the next step up.
pub fn shot_width(px: Option<f32>) -> u32 {
    let Some(px) = px.filter(|p| p.is_finite() && *p > 0.0) else { return SHOT_WIDTH };
    SHOT_WIDTHS.into_iter().find(|w| *w as f32 >= px).unwrap_or(SHOT_WIDTHS[SHOT_WIDTHS.len() - 1])
}

#[cfg(test)]
mod tests {
    use super::parse_address;

    #[test]
    fn addresses_read_the_way_obs_shows_them() {
        assert_eq!(parse_address("ws://127.0.0.1:4455"), Ok(("127.0.0.1".into(), 4455)));
        assert_eq!(parse_address("  WS://192.168.1.20:4460/ "), Ok(("192.168.1.20".into(), 4460)));
        assert_eq!(parse_address("127.0.0.1:4455"), Ok(("127.0.0.1".into(), 4455)));
        assert_eq!(parse_address("localhost"), Ok(("localhost".into(), 4455)));
        assert_eq!(parse_address("[::1]:4455"), Ok(("::1".into(), 4455)));
        assert!(parse_address("").is_err());
        assert!(parse_address("wss://127.0.0.1:4455").is_err());
        assert!(parse_address("127.0.0.1:port").is_err());
        assert!(parse_address("127.0.0.1:0").is_err());
    }
}
