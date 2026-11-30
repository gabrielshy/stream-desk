//! OBS's local recording, split from `obs.rs`: "Record a local copy while streaming" (OBS tab,
//! saved) and chapter markers.
//!
//! With it on, Start stream from the app also sends `Cmd::StartRecord` (right after
//! `StartStream`), and Confirm stop sends `Cmd::StopRecord` once OBS reports the stream stopped.
//! While OBS records, each lifter's clock start adds a chapter: "Ana Diaz - Squat 2 - 142.5 kg"
//! (`Cmd::RecordChapter`; the crate skips it when OBS is not recording and reports a recording
//! format without chapters once). The record state comes from `Update::Record` and the health sweep.

use sd_core::MeetEvent;
use sd_model::MeetState;
use sd_obs::Cmd;

use crate::state::App;
use crate::ui::now::kg;

#[derive(Default)]
pub struct Recording {
    /// "Record a local copy while streaming".
    pub local: bool,
    /// The last record state OBS reported (`Update::Record`).
    pub active: Option<bool>,
    /// Stop stream was sent with `local` on: the recording stops once the stream has.
    stop_after_stream: bool,
}

fn send(app: &mut App, cmd: Cmd) {
    if let Some(real) = &mut app.out.real {
        real.sink.send(cmd);
    }
}

/// OBS is recording: the last `Update::Record`, else the last health sweep.
pub fn recording(app: &App) -> Option<bool> {
    app.recording.active.or_else(|| app.health.last.as_ref().and_then(|h| h.recording))
}

pub fn pick(app: &mut App, i: usize, _: &mut rune::Tx) {
    app.recording.local = i == 1;
}

/// Start stream was sent (`ready::start_pressed`).
pub fn stream_started(app: &mut App) {
    if app.recording.local {
        send(app, Cmd::StartRecord);
        app.say("Local recording started with the stream.");
    }
}

/// Stop stream was sent (`obs::stream_pressed`).
pub fn stream_stopping(app: &mut App) {
    app.recording.stop_after_stream = app.recording.local;
}

/// `Update::Stream`: `was` is whether the stream was live before it.
pub fn on_stream(app: &mut App, was: bool, live: bool, secs: Option<u32>) {
    crate::timestamps::on_stream(app, was, live, secs);
    if !live && std::mem::take(&mut app.recording.stop_after_stream) {
        send(app, Cmd::StopRecord);
        app.say("Stream stopped. Stopping the local recording.");
    }
}

/// `Update::Record`.
pub fn on_record(app: &mut App, active: bool, path: Option<String>) {
    app.recording.active = Some(active);
    if let Some(p) = path {
        crate::obs_health::learn_record_path(app, std::path::Path::new(&p));
        app.say(format!("Local recording saved: {p}"));
    }
}

/// "Ana Diaz - Squat 2 - 142.5 kg" for the lifter on the platform.
pub fn chapter_name(meet: &MeetState, unit: &str) -> Option<String> {
    let l = meet.current()?;
    let attempt = meet.attempt.clamp(1, 3);
    let what = format!("{} - {} {attempt}", l.name, meet.lift.label());
    Some(match l.attempts.of(meet.lift)[usize::from(attempt - 1)].weight {
        Some(w) => format!("{what} - {} {unit}", kg(w)),
        None => what,
    })
}

/// From `dispatch::meet_changed`: a clock start adds a chapter while OBS records.
pub fn on_meet(app: &mut App, next: &MeetState, events: &[MeetEvent]) {
    if !events.contains(&MeetEvent::ClockStarted) || recording(app) != Some(true) || !app.obs_conn.connected() {
        return;
    }
    if let Some(name) = chapter_name(next, app.lc.unit()) {
        send(app, Cmd::RecordChapter(name));
    }
}
