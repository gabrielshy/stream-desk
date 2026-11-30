//! Timestamps for the video description, collected while the stream is live: the start, each
//! flight start and lift change ("Session 2, Flight B, Squat") at the first clock start of that
//! flight or lift (not at the call: the call of a new lift comes about ten minutes before its
//! first lift when a break follows), and each break, when Break goes on air or a LiftingCast
//! break timer starts (once per break: not again while the last mark is a break), at the stream's
//! elapsed time. Meet setup's "After the meet" block copies them as YouTube chapters
//! (`sd_core::chapters::youtube_chapters`) or saves `timestamps.txt` into the day's clip-library
//! folder (with "Keep every lift" also `timestamps-by-lifter.txt`: one line per attempt, at its
//! clock start when it was seen, not limited by YouTube's chapter rules). Files are written by the
//! clip library's thread (`clips::write_text`), never here. When any lifter history was sent this
//! run, `timestamps.txt` ends with the lookup's credit line, and `timestamps-by-lifter.txt` with
//! each verified or reviewed lifter's Attempt address (`history::attribution`, `addresses`). A
//! no-lift's line there ends with the reasons: "1:02:14 Ana Diaz - Squat 2 - 142.5 kg - no lift -
//! Depth: left, head."

use sd_core::MeetEvent;
use sd_core::chapters::{stamp, youtube_chapters};
use sd_model::MeetState;

use crate::clips::{self, Decided};
use crate::state::App;

pub const FILE: &str = "timestamps.txt";
pub const BY_LIFTER: &str = "timestamps-by-lifter.txt";
/// A stream that went live less than this far in is a new stream: the old marks go.
const NEW_STREAM_S: u32 = 10;

#[derive(Default)]
pub struct Marks {
    /// (stream seconds, text), in the order seen.
    pub marks: Vec<(u32, String)>,
    /// One line per decided attempt: "1:02:14 Ana Diaz - Squat 2 - 142.5 kg - good".
    pub by_lifter: Vec<String>,
    /// The last clock start seen while live: (lifter id, lift, attempt, stream seconds).
    clock: Option<(String, sd_model::Lift, u8, u32)>,
    /// A flight start or lift change seen, marked at the next clock start: its text.
    pending: Option<String>,
}

/// "Session 2, Flight B, Squat" (without a known session "Flight B, Squat").
fn flight_text(app: &App, meet: &MeetState) -> String {
    let id = meet.current_id.as_deref().or_else(|| meet.lifters.first().map(|l| l.id.as_str()));
    let session = id.and_then(|id| clips::session_of(app, id));
    let flight = meet.flight.trim();
    let mut parts = Vec::new();
    if let Some(s) = session {
        parts.push(format!("Session {s}"));
    }
    if !flight.is_empty() {
        parts.push(format!("Flight {flight}"));
    }
    parts.push(meet.lift.label().to_string());
    parts.join(", ")
}

/// The stream went live (`was` not live before) or stopped.
pub fn on_stream(app: &mut App, was: bool, live: bool, secs: Option<u32>) {
    // The timestamp log for Attempt keeps every start and stop, at the stream's real start.
    crate::timings::on_stream(app, live, secs);
    if !live || was {
        return;
    }
    let s = secs.unwrap_or(0);
    let m = &mut app.marks;
    if s < NEW_STREAM_S {
        m.marks.clear();
        m.by_lifter.clear();
        m.clock = None;
        m.pending = None;
        m.marks.push((0, "Start".into()));
    }
}

/// From `dispatch::meet_changed`, before `next` replaces the meet.
pub fn on_meet(app: &mut App, next: &MeetState, events: &[MeetEvent], decided: Option<&Decided>) {
    if crate::autotest::running(app) {
        return;
    }
    if events.iter().any(|e| matches!(e, MeetEvent::FlightStarted | MeetEvent::LiftChanged)) {
        app.marks.pending = Some(flight_text(app, next));
    }
    let Some(now) = clips::stream_secs(app) else { return };
    if events.contains(&MeetEvent::ClockStarted)
        && let Some(text) = app.marks.pending.take()
    {
        app.marks.marks.push((now, text));
    }
    if let Some(d) = decided {
        let at = match &app.marks.clock {
            Some((id, lift, attempt, t)) if *id == d.id && *lift == d.lift && *attempt == d.attempt => *t,
            _ => now,
        };
        let result = if d.good { "good" } else { "no lift" };
        let mut line = format!("{} {} - {} {} - {} - {result}", stamp(at), d.name, d.lift.label(), d.attempt, clips::weight_text(d));
        // A no-lift's line ends with why: "... - no lift - Depth: left, head."
        if !d.good && !d.reasons.is_empty() {
            line.push_str(" - ");
            line.push_str(&d.reasons);
        }
        app.marks.by_lifter.push(line);
    }
    if events.contains(&MeetEvent::ClockStarted)
        && let Some(l) = next.current()
    {
        app.marks.clock = Some((l.id.clone(), next.lift, next.attempt.clamp(1, 3), now));
    }
}

/// A break went on air, or a LiftingCast break timer started: "Break", unless the last mark is
/// already one.
pub fn on_break(app: &mut App) {
    // Nothing of the Auto test's invented meet is kept for the video description.
    if crate::autotest::running(app) || app.marks.marks.last().is_some_and(|(_, m)| m == BREAK) {
        return;
    }
    if let Some(now) = clips::stream_secs(app) {
        app.marks.marks.push((now, BREAK.into()));
    }
}

const BREAK: &str = "Break";

/// The YouTube chapter lines, starting at 0:00.
pub fn chapters(app: &App) -> String {
    youtube_chapters(&app.marks.marks).join("\n")
}

/// "Copy timestamps".
pub fn copy(app: &mut App, tx: &mut rune::Tx) {
    tx.copy(chapters(app));
    app.say(format!("Timestamps copied: {}.", count_text(app)));
}

/// "12 marks", "1 mark".
pub fn count_text(app: &App) -> String {
    match app.marks.marks.len() {
        1 => "1 mark".into(),
        n => format!("{n} marks"),
    }
}

/// "Save timestamps": `timestamps.txt` (and with "Keep every lift" `timestamps-by-lifter.txt`)
/// into today's folder of the clip library.
pub fn save(app: &mut App) {
    if app.clips.library.as_os_str().is_empty() {
        app.say("Timestamps not saved: no clip library folder. Choose one on the OBS tab.");
        return;
    }
    let meet = app.lc.meet_name().unwrap_or(&app.meet_name).to_string();
    let day = clips::day_dir(&app.clips.library, &meet, &clips::wall_now().0);
    let mut text = chapters(app);
    if let Some(credit) = crate::history::attribution(app) {
        text.push_str("\n\n");
        text.push_str(&credit);
    }
    text.push_str("\r\n");
    let text = text.replace('\n', "\r\n").replace("\r\r\n", "\r\n");
    let mut ok = clips::write_text(app, day.join(FILE), text);
    if app.clips.keep_every {
        let mut lines = app.marks.by_lifter.join("\r\n");
        let addresses = crate::history::addresses(app);
        if !addresses.is_empty() {
            lines.push_str("\r\n\r\nLifter records on Attempt (attemptpl.com):\r\n");
            lines.push_str(&addresses.join("\r\n"));
        }
        lines.push_str("\r\n");
        ok &= clips::write_text(app, day.join(BY_LIFTER), lines);
    }
    if !ok {
        app.say("Timestamps not saved: the clip library thread could not start.");
    }
}
