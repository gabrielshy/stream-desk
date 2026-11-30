//! "Play a recorded meet" on Meet setup: a LiftingCast recording (`.jsonl`, written by
//! `sd_liftingcast::connect_recording`) played by `sd_liftingcast::playback`. Its `Update`s go
//! through `lc::handle_update`, exactly as a live meet's do; `lc::poll` drains it.
//!
//! The file is read on a short-lived thread ([`play`]); [`poll_open`] collects the player and
//! [`begin`] starts it. A recording, the demo meet and a live connection are mutually exclusive:
//! starting one stops the others (`begin` here, `dispatch::start_demo`, `lc::begin`). Nothing
//! here is saved between runs.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, TryRecvError};

use rune::{FileDialogOptions, Tx};
use sd_liftingcast::Player;
use sd_model::Link;

use crate::lc::{Phase, end_session};
use crate::state::App;

/// The speed choices on Meet setup.
pub const SPEEDS: [f64; 4] = [1.0, 2.0, 5.0, 10.0];

pub struct Rec {
    /// The chosen recording.
    pub path: Option<PathBuf>,
    /// Recording seconds per real second.
    pub speed: f64,
    /// `Some` while a recording plays.
    pub player: Option<Box<Player>>,
    /// The file being read, on its thread.
    opening: Option<Receiver<Result<Player, String>>>,
    /// Why the last Play failed.
    pub error: Option<String>,
    /// Every event has been played (the last state stays on screen until Stop).
    pub ended: bool,
}

impl Rec {
    pub fn new() -> Rec {
        Rec { path: None, speed: 1.0, player: None, opening: None, error: None, ended: false }
    }

    pub fn playing(&self) -> bool {
        self.player.is_some()
    }

    pub fn opening(&self) -> bool {
        self.opening.is_some()
    }

    /// The chosen file's name, for the form.
    pub fn file_name(&self) -> Option<String> {
        self.path.as_deref().map(name_of)
    }
}

fn name_of(path: &Path) -> String {
    path.file_name().map_or_else(|| path.display().to_string(), |n| n.to_string_lossy().into_owned())
}

/// "x2", "x10", "x1.5".
pub fn speed_text(speed: f64) -> String {
    format!("x{speed}")
}

/// The amber banner's words while a recording is shown.
pub fn banner(rec: &Rec) -> String {
    if rec.ended {
        "Recorded meet, finished. Not live.".to_string()
    } else {
        format!("Recorded meet, playing at {}. Not live.", speed_text(rec.speed))
    }
}

/// "Choose recording": a file dialog for a `.jsonl` recording.
pub fn choose(_: &mut App, tx: &mut Tx) {
    let options = FileDialogOptions { title: "Choose a recorded LiftingCast meet".into(), ..Default::default() }.filter("LiftingCast recording", &["jsonl"]);
    tx.open_file(options, |a: &mut App, result, _: &mut Tx| match result {
        Ok(Some(path)) => {
            a.lc.rec.path = Some(path);
            a.lc.rec.error = None;
        }
        Ok(None) => {}
        Err(e) => a.say(format!("The file dialog did not open: {e}.")),
    });
}

/// Play: reads the chosen recording on a short-lived thread; [`poll_open`] starts it.
pub fn play(app: &mut App) {
    let Some(path) = app.lc.rec.path.clone() else { return };
    if let Some(why) = crate::rehearsal::refused(app) {
        app.lc.rec.error = Some(why.to_string());
        return;
    }
    if app.lc.rec.opening() {
        return;
    }
    let speed = app.lc.rec.speed;
    let (tx, rx) = mpsc::channel();
    let spawned = std::thread::Builder::new().name("sd-recording-open".into()).spawn(move || {
        let result = sd_liftingcast::playback::open(&path, None, speed).map_err(|e| e.to_string());
        let _ = tx.send(result);
    });
    match spawned {
        Ok(_) => {
            app.lc.rec.opening = Some(rx);
            app.lc.rec.error = None;
        }
        Err(e) => app.lc.rec.error = Some(format!("Could not start reading the recording: {e}.")),
    }
}

/// From `lc::poll`: the opened recording starts, or its error shows. True when either happened.
pub fn poll_open(app: &mut App, clock: f64) -> bool {
    let Some(rx) = &app.lc.rec.opening else { return false };
    let result = match rx.try_recv() {
        Ok(r) => r,
        Err(TryRecvError::Empty) => return false,
        Err(TryRecvError::Disconnected) => Err("the reading thread stopped".into()),
    };
    app.lc.rec.opening = None;
    match result {
        Ok(player) => begin(app, player, clock),
        Err(e) => {
            let name = app.lc.rec.file_name().unwrap_or_default();
            let line = format!("Could not play {name}: {e}.");
            app.say(line.clone());
            app.lc.rec.error = Some(line);
        }
    }
    true
}

/// Starts playing `player` (tests open one directly): the demo meet and a live session stop
/// first. The recording follows its first platform by name until another is picked.
pub fn begin(app: &mut App, player: Player, clock: f64) {
    // The stream may have gone live while the file was read.
    if let Some(why) = crate::rehearsal::refused(app) {
        app.lc.rec.error = Some(why.to_string());
        app.say(format!("Recorded meet not started. {why}"));
        return;
    }
    crate::dispatch::stop_demo(app);
    if app.lc.running() || app.lc.follower.is_some() {
        crate::lc::disconnect(app, clock);
    }
    if app.lc.rec.playing() {
        end_session(app, clock);
    }
    crate::persist::lc_failed(app);
    let meet_id = player.meet_id();
    let lc = &mut app.lc;
    lc.phase = Phase::Idle;
    lc.platforms.clear();
    lc.platform = None;
    lc.rec.player = Some(Box::new(player));
    lc.rec.ended = false;
    lc.rec.error = None;
    let name = lc.rec.file_name().unwrap_or_else(|| "a recording".into());
    let speed = speed_text(lc.rec.speed);
    app.say(format!("Playing the recorded meet {name} at {speed}. Not live. Nothing is sent to LiftingCast."));
    // Always the rehearsal log: a recording is never the real meet.
    crate::timings::open(app, &meet_id, true);
}

/// Stop: the recording ends and its meet is cleared.
pub fn stop(app: &mut App, clock: f64) {
    if !app.lc.rec.playing() {
        return;
    }
    end_session(app, clock);
    let lc = &mut app.lc;
    lc.phase = Phase::Idle;
    lc.platforms.clear();
    lc.platform = None;
    lc.rec.ended = false;
    app.status.liftingcast = Link::Unknown;
    app.say("Recorded meet stopped. No meet connected.");
}

/// From `lc::poll`: says once that the recording has played to its end. True then.
pub fn check_end(app: &mut App) -> bool {
    let done = app.lc.rec.player.as_ref().is_some_and(|p| p.finished());
    if done && !app.lc.rec.ended {
        app.lc.rec.ended = true;
        app.say("The recorded meet has played to its end. Press Stop to clear it.");
        return true;
    }
    false
}

/// `STREAM_DESK_RECORDING` (a recording's path) at start, with `STREAM_DESK_RECORDING_SPEED`
/// (default 1): plays it. Nothing happens when it is unset.
pub fn play_from_env(app: &mut App) {
    let Some(path) = std::env::var_os("STREAM_DESK_RECORDING").filter(|p| !p.is_empty()) else { return };
    let speed = std::env::var("STREAM_DESK_RECORDING_SPEED")
        .ok()
        .and_then(|v| v.trim().trim_start_matches(['x', 'X']).parse::<f64>().ok())
        .filter(|v| v.is_finite() && *v > 0.0)
        .unwrap_or(1.0);
    let path = PathBuf::from(path);
    app.say(format!("STREAM_DESK_RECORDING is set: playing {} at {}.", name_of(&path), speed_text(speed)));
    app.lc.rec.path = Some(path);
    app.lc.rec.speed = speed;
    play(app);
}
