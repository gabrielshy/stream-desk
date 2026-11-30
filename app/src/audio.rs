//! The audio check: OBS's audio levels (`sd_obs::Update::Audio`, one per 200 ms window while the
//! meter stream is on) turned into one state with words, for the Live desk's Audio cell, the OBS
//! tab's Audio block and the ready check.
//!
//! Watched inputs: the operator's choice (OBS tab, saved as `Settings::watched_audio`), or by
//! default every input seen unmuted in this run except Stream Desk's own "SD " sources (an input
//! that was watched stays watched when it is muted, so a muted mic shows). With no choice made and
//! nothing seen unmuted, every non-SD audio input is watched. A choice whose inputs are all gone
//! from OBS falls back to the default.
//!
//! Rules, each with one log line when entered and one when it clears (times on Rune's clock, at
//! each level report):
//! - Silent: every unmuted watched input below [`SILENT_DB`] for [`SILENT_AMBER_S`] or more;
//!   amber, red from [`SILENT_RED_S`].
//! - Clipping: a watched input at or above [`CLIP_DB`] in [`CLIP_COUNT`] reports within
//!   [`CLIP_WINDOW_S`]; red until [`CLIP_WINDOW_S`] pass without one.
//! - Muted: a watched input is muted in OBS, except the venue mic while Panic is on ("Muted for
//!   Panic", amber, no log line of its own).
//! - Quiet: the loudest unmuted watched peak stays under [`QUIET_DB`] for [`QUIET_S`] while not
//!   Silent (amber).
//! - Stream muted: the operator turned Mute stream on (Controls dock). Amber; Muted, Silent and
//!   Quiet are not measured meanwhile (Clipping still is, on an input unmuted by hand).
//!
//! Quick audio (the Controls dock's Audio section, [`Quick`]):
//! - Mute stream On mutes every audio input OBS reports that is not muted, "SD " sources too, and
//!   remembers exactly those; Off unmutes only those, so an input that was muted before stays
//!   muted. While it is on, an input that appears for the first time is muted and remembered too,
//!   and one of the remembered inputs unmuted by hand (in OBS or with its own toggle) is left
//!   unmuted and forgotten.
//! - Each watched input has its own Mute toggle, independent of Mute stream, and a fader nudge.
//! - Panic: ending it leaves the venue mic muted while Mute stream is on (Mute stream unmutes it
//!   later) or when it was muted with its own toggle; Mute stream Off during Panic leaves the
//!   venue mic muted for Panic ([`keep_venue_mic`], [`set_stream_mute`]).
//! - The app's own mute and fader requests show at once and win over OBS's reports for up to
//!   [`ASKED_HOLD_S`], until OBS reports the same.
//!
//! The meter stream runs whenever OBS is connected, on every tab, so silence is never missed
//! (`Cmd::SetAudioMeters`). Level reports repaint the window only on the Live desk and the OBS
//! tab; elsewhere only when the state's words change (`obs::poll`). `sd_obs` reports only inputs
//! seen in the meter stream with a channel, so the Audio list and the default watch list hold
//! only inputs that carry sound.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use sd_core::Effect;
use sd_model::Link;
use sd_obs::{AudioLevel, Cmd};

use crate::state::{App, Tab};

pub const SILENT_DB: f32 = -50.0;
pub const SILENT_AMBER_S: f64 = 10.0;
pub const SILENT_RED_S: f64 = 30.0;
pub const CLIP_DB: f32 = -1.0;
pub const CLIP_COUNT: usize = 3;
pub const CLIP_WINDOW_S: f64 = 5.0;
pub const QUIET_DB: f32 = -30.0;
pub const QUIET_S: f64 = 30.0;
/// The meter's colour bands: green up to this, amber up to [`METER_RED_DB`], red above.
pub const METER_AMBER_DB: f32 = -9.0;
pub const METER_RED_DB: f32 = -3.0;
/// The meter's left end: anything quieter shows an empty track.
pub const METER_FLOOR_DB: f32 = -60.0;
/// A fader nudge moves this many dB, within [`VOLUME_MIN_DB`]..=[`VOLUME_MAX_DB`].
pub const VOLUME_STEP_DB: i32 = 3;
pub const VOLUME_MIN_DB: i32 = -60;
pub const VOLUME_MAX_DB: i32 = 0;
/// How long the app's own mute or fader request wins over OBS's reports (Rune seconds).
pub const ASKED_HOLD_S: f64 = 2.0;

/// What the Audio cell shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AudioState {
    NotConnected,
    /// Connected, no level report yet.
    Checking,
    NoInputs,
    Good,
    Quiet,
    Silent { secs: u32 },
    Clipping,
    Muted,
    MutedForPanic,
    /// Mute stream is on.
    StreamMuted,
}

impl AudioState {
    pub fn link(self) -> Link {
        match self {
            AudioState::NotConnected | AudioState::Checking => Link::Unknown,
            AudioState::Good => Link::Ok,
            AudioState::Quiet | AudioState::MutedForPanic | AudioState::StreamMuted => Link::Warn,
            AudioState::Silent { secs } if f64::from(secs) < SILENT_RED_S => Link::Warn,
            AudioState::Silent { .. } | AudioState::NoInputs | AudioState::Clipping | AudioState::Muted => Link::Down,
        }
    }

    pub fn words(self) -> String {
        match self {
            AudioState::NotConnected => "Not connected".into(),
            AudioState::Checking => "Checking".into(),
            AudioState::NoInputs => "No audio inputs".into(),
            AudioState::Good => "Good".into(),
            AudioState::Quiet => "Quiet".into(),
            AudioState::Silent { secs } => format!("Silent {secs} s"),
            AudioState::Clipping => "Clipping".into(),
            AudioState::Muted => "Muted".into(),
            AudioState::MutedForPanic => "Muted for Panic".into(),
            AudioState::StreamMuted => "Stream muted".into(),
        }
    }
}

/// The Controls dock's quick audio. Kept across OBS sessions (OBS keeps its mutes too).
#[derive(Default)]
pub struct Quick {
    /// Mute stream is on.
    pub stream: bool,
    /// The inputs Mute stream muted, which Off unmutes.
    pub by_stream: BTreeSet<String>,
    /// Inputs reported while Mute stream is on; one not among them is new.
    seen: BTreeSet<String>,
    /// Inputs muted with their own toggle on the dock (until reported unmuted).
    pub by_hand: BTreeSet<String>,
}

pub struct Audio {
    /// The latest report, sorted by name.
    pub levels: Vec<AudioLevel>,
    /// A report arrived in this session.
    pub reported: bool,
    /// The operator's watch choice; `None` is the default.
    pub chosen: Option<Vec<String>>,
    /// Inputs seen unmuted in this run (the default watch set).
    seen_unmuted: BTreeSet<String>,
    /// When an unmuted watched input was last at or above [`SILENT_DB`] (or measuring started).
    loud_at: Option<f64>,
    /// When the loudest was last at or above [`QUIET_DB`].
    above_quiet_at: Option<f64>,
    /// Times of reports at or above [`CLIP_DB`] in the last [`CLIP_WINDOW_S`].
    clips: VecDeque<f64>,
    clip_input: String,
    silent: bool,
    silent_s: u32,
    clipping: bool,
    muted: bool,
    quiet: bool,
    /// What the crate was last asked for; a new session starts with the meters on.
    meters_on: bool,
    pub quick: Quick,
    /// The app's own mute requests not yet reported back: input to (muted, when asked).
    asked_mute: BTreeMap<String, (bool, f64)>,
    /// The app's own fader requests not yet reported back: input to (dB, when asked).
    asked_volume: BTreeMap<String, (f32, f64)>,
}

impl Audio {
    pub fn new() -> Audio {
        Audio {
            levels: Vec::new(),
            reported: false,
            chosen: None,
            seen_unmuted: BTreeSet::new(),
            loud_at: None,
            above_quiet_at: None,
            clips: VecDeque::new(),
            clip_input: String::new(),
            silent: false,
            silent_s: 0,
            clipping: false,
            muted: false,
            quiet: false,
            meters_on: true,
            quick: Quick::default(),
            asked_mute: BTreeMap::new(),
            asked_volume: BTreeMap::new(),
        }
    }

    /// A session started or ended: levels and rules start over, silently. The watch choice, the
    /// inputs seen unmuted and the quick audio stay.
    pub fn reset(&mut self) {
        let (chosen, seen, quick) = (self.chosen.take(), std::mem::take(&mut self.seen_unmuted), std::mem::take(&mut self.quick));
        *self = Audio { chosen, seen_unmuted: seen, quick, ..Audio::new() };
    }
}

fn own(name: &str) -> bool {
    name.starts_with("SD ")
}

/// The Panic venue mic, if one is picked.
fn venue_mic(app: &App) -> Option<&str> {
    Some(app.obs_form.mute.as_str()).filter(|m| *m != crate::obs::MUTE_NONE && !m.is_empty())
}

/// The names watched now (see the module notes).
pub fn watched_names(a: &Audio) -> Vec<String> {
    let present = |n: &String| a.levels.iter().any(|l| l.input == *n);
    if let Some(list) = &a.chosen
        && list.iter().any(present)
    {
        return list.iter().filter(|n| present(n)).cloned().collect();
    }
    let seen: Vec<String> = a.seen_unmuted.iter().filter(|n| present(n)).cloned().collect();
    if !seen.is_empty() {
        return seen;
    }
    a.levels.iter().filter(|l| !own(&l.input)).map(|l| l.input.clone()).collect()
}

/// The OBS tab's Watch box: flips one input. The last watched input cannot be unwatched.
pub fn toggle_watch(app: &mut App, input: &str) {
    let mut names = watched_names(&app.audio);
    if let Some(at) = names.iter().position(|n| n == input) {
        if names.len() == 1 {
            return;
        }
        names.remove(at);
    } else {
        names.push(input.to_string());
    }
    names.sort();
    app.audio.chosen = Some(names);
}

/// The loudest unmuted watched peak, for the Audio cell's meter.
pub fn loudest(app: &App) -> Option<f32> {
    let names = watched_names(&app.audio);
    app.audio.levels.iter().filter(|l| !l.muted && names.contains(&l.input)).map(|l| l.peak_db).reduce(f32::max)
}

/// The state shown now.
pub fn state(app: &App) -> AudioState {
    let a = &app.audio;
    if !app.obs_conn.connected() {
        return AudioState::NotConnected;
    }
    if !a.reported {
        return AudioState::Checking;
    }
    if a.quick.stream {
        return if a.clipping { AudioState::Clipping } else { AudioState::StreamMuted };
    }
    let names = watched_names(a);
    if names.is_empty() {
        return AudioState::NoInputs;
    }
    let panic_mic = app.engine.desk.panic.is_on() && venue_mic(app).is_some_and(|m| a.levels.iter().any(|l| l.input == m && l.muted && names.iter().any(|n| n == m)));
    match () {
        _ if a.clipping => AudioState::Clipping,
        _ if a.muted => AudioState::Muted,
        _ if a.silent => AudioState::Silent { secs: a.silent_s },
        _ if panic_mic => AudioState::MutedForPanic,
        _ if a.quiet => AudioState::Quiet,
        _ => AudioState::Good,
    }
}

/// Watched inputs that count as muted now (not the venue mic while Panic is on; none while
/// Mute stream is on).
pub fn muted_inputs(app: &App) -> Vec<String> {
    if app.audio.quick.stream {
        return Vec::new();
    }
    let names = watched_names(&app.audio);
    let panic = app.engine.desk.panic.is_on();
    let mic = venue_mic(app);
    app.audio.levels.iter().filter(|l| l.muted && names.contains(&l.input) && !(panic && mic == Some(l.input.as_str()))).map(|l| l.input.clone()).collect()
}

/// One `Update::Audio` at `clock`.
pub fn on_levels(app: &mut App, mut levels: Vec<AudioLevel>, clock: f64) {
    let a = &mut app.audio;
    apply_asked(a, &mut levels, clock);
    for l in &levels {
        if !l.muted && !own(&l.input) && !a.seen_unmuted.contains(&l.input) {
            a.seen_unmuted.insert(l.input.clone());
        }
    }
    a.levels = levels;
    a.reported = true;
    follow(app, clock);
    evaluate(app, clock);
}

/// The app's own requests win over a report that does not show them yet, for [`ASKED_HOLD_S`];
/// one the report agrees with is done.
fn apply_asked(a: &mut Audio, levels: &mut [AudioLevel], clock: f64) {
    a.asked_mute.retain(|_, (_, at)| clock - *at < ASKED_HOLD_S);
    a.asked_volume.retain(|_, (_, at)| clock - *at < ASKED_HOLD_S);
    for l in levels {
        if let Some(&(muted, _)) = a.asked_mute.get(&l.input) {
            if l.muted == muted {
                a.asked_mute.remove(&l.input);
            } else {
                l.muted = muted;
            }
        }
        if let Some(&(db, _)) = a.asked_volume.get(&l.input) {
            if l.volume_db.is_some_and(|v| (v - db).abs() < 0.05) {
                a.asked_volume.remove(&l.input);
            } else {
                l.volume_db = Some(db);
            }
        }
    }
}

/// After a report: inputs reported unmuted leave the hand and Mute stream sets; while Mute
/// stream is on, an input reported for the first time unmuted is muted and remembered.
fn follow(app: &mut App, clock: f64) {
    let a = &mut app.audio;
    let unmuted = |n: &String| a.levels.iter().any(|l| l.input == *n && !l.muted);
    a.quick.by_hand.retain(|n| !unmuted(n));
    if !a.quick.stream {
        return;
    }
    a.quick.by_stream.retain(|n| !unmuted(n));
    let new: Vec<String> = a.levels.iter().filter(|l| !l.muted && !a.quick.seen.contains(&l.input)).map(|l| l.input.clone()).collect();
    a.quick.seen.extend(a.levels.iter().map(|l| l.input.clone()));
    for n in new {
        app.audio.quick.by_stream.insert(n.clone());
        send_mute(app, &n, true, clock);
    }
}

/// OBS is connected through a session: the quick audio controls work.
pub fn can_control(app: &App) -> bool {
    app.obs_conn.connected() && app.out.real.is_some()
}

/// Asks OBS to mute or unmute `input` and shows it so at once.
fn send_mute(app: &mut App, input: &str, muted: bool, clock: f64) {
    if let Some(real) = &mut app.out.real {
        real.sink.send(Cmd::SetInputMute { input: input.to_string(), muted });
    }
    app.audio.asked_mute.insert(input.to_string(), (muted, clock));
    if let Some(l) = app.audio.levels.iter_mut().find(|l| l.input == input) {
        l.muted = muted;
    }
}

fn inputs_word(n: usize) -> String {
    if n == 1 { "1 input".into() } else { format!("{n} inputs") }
}

/// Mute stream On or Off (see the module notes). Nothing while OBS is not connected.
pub fn set_stream_mute(app: &mut App, on: bool, clock: f64) {
    if !can_control(app) || app.audio.quick.stream == on {
        return;
    }
    if on {
        let names: Vec<String> = app.audio.levels.iter().filter(|l| !l.muted).map(|l| l.input.clone()).collect();
        let q = &mut app.audio.quick;
        q.stream = true;
        q.seen = app.audio.levels.iter().map(|l| l.input.clone()).collect();
        q.by_stream = names.iter().cloned().collect();
        for n in &names {
            send_mute(app, n, true, clock);
        }
        app.say(format!("Stream muted: {} muted in OBS.", inputs_word(names.len())));
    } else {
        // During Panic the venue mic stays muted; ending Panic unmutes it.
        let panic_mic = venue_mic(app).filter(|_| app.engine.desk.panic.is_on()).map(str::to_string);
        let q = &mut app.audio.quick;
        q.stream = false;
        q.seen.clear();
        let present = |n: &String| app.audio.levels.iter().any(|l| l.input == *n);
        let names: Vec<String> = std::mem::take(&mut q.by_stream).into_iter().filter(|n| Some(n) != panic_mic.as_ref() && present(n)).collect();
        let kept = panic_mic.is_some_and(|m| app.audio.levels.iter().any(|l| l.input == m && l.muted));
        for n in &names {
            send_mute(app, n, false, clock);
        }
        let note = if kept { " The venue mic stays muted for Panic." } else { "" };
        app.say(format!("Stream unmuted: {} unmuted in OBS.{note}", inputs_word(names.len())));
    }
    evaluate(app, clock);
}

/// The Mute stream hotkey: flips it, or says why it cannot.
pub fn toggle_stream_mute(app: &mut App, clock: f64) {
    if !can_control(app) {
        app.say("Mute stream needs OBS to be connected.");
        return;
    }
    let on = !app.audio.quick.stream;
    set_stream_mute(app, on, clock);
}

/// One input's own Mute toggle. Unmuting a remembered input takes it out of Mute stream's set.
pub fn toggle_input_mute(app: &mut App, input: &str, clock: f64) {
    if !can_control(app) {
        return;
    }
    let Some(muted) = app.audio.levels.iter().find(|l| l.input == input).map(|l| !l.muted) else { return };
    let q = &mut app.audio.quick;
    if muted {
        q.by_hand.insert(input.to_string());
    } else {
        q.by_hand.remove(input);
        q.by_stream.remove(input);
    }
    send_mute(app, input, muted, clock);
    evaluate(app, clock);
}

/// The fader after one nudge of `step` dB from `db`: whole dB, within the nudge range. `None`
/// when it cannot move that way (at or past the end).
pub fn nudged(db: f32, step: i32) -> Option<i32> {
    let at = db.round() as i32;
    match step {
        s if s < 0 && at <= VOLUME_MIN_DB => None,
        s if s > 0 && at >= VOLUME_MAX_DB => None,
        s => Some(at.saturating_add(s).clamp(VOLUME_MIN_DB, VOLUME_MAX_DB)),
    }
}

/// One input's - or + key: its fader by [`VOLUME_STEP_DB`] (`step` is -1 or 1).
pub fn nudge_volume(app: &mut App, input: &str, step: i32, clock: f64) {
    if !can_control(app) {
        return;
    }
    let Some(db) = app.audio.levels.iter().find(|l| l.input == input).and_then(|l| l.volume_db).and_then(|v| nudged(v, step * VOLUME_STEP_DB)) else { return };
    if let Some(real) = &mut app.out.real {
        real.sink.send(Cmd::SetInputVolume { input: input.to_string(), db });
    }
    app.audio.asked_volume.insert(input.to_string(), (db as f32, clock));
    if let Some(l) = app.audio.levels.iter_mut().find(|l| l.input == input) {
        l.volume_db = Some(db as f32);
    }
}

/// From `dispatch`, before the engine's effects are performed: ending Panic
/// (`Effect::MuteVenueMic(false)`) leaves the venue mic muted while Mute stream is on (Mute
/// stream then unmutes it) or when it was muted with its own toggle.
pub fn keep_venue_mic(app: &mut App, effects: &mut Vec<Effect>) {
    if app.out.real.is_none() || !effects.contains(&Effect::MuteVenueMic(false)) {
        return;
    }
    let Some(mic) = venue_mic(app).map(str::to_string) else { return };
    let q = &mut app.audio.quick;
    let by_hand = q.by_hand.contains(&mic);
    if !by_hand && !q.stream {
        return;
    }
    effects.retain(|e| *e != Effect::MuteVenueMic(false));
    if !by_hand {
        q.by_stream.insert(mic);
    }
    app.say(if by_hand { "The venue mic stays muted: it was muted by hand." } else { "The venue mic stays muted: Mute stream is on." });
}

/// Runs the rules on the latest report and logs what was entered or cleared.
fn evaluate(app: &mut App, clock: f64) {
    let muted = muted_inputs(app);
    let names = watched_names(&app.audio);
    let a = &mut app.audio;
    let live: Vec<&AudioLevel> = a.levels.iter().filter(|l| !l.muted && names.contains(&l.input)).collect();
    // Muted on purpose: silence and quiet are not measured.
    let loudest = live.iter().map(|l| l.peak_db).reduce(f32::max).filter(|_| !a.quick.stream);
    let clipped = live.iter().find(|l| l.peak_db >= CLIP_DB).map(|l| l.input.clone());
    match loudest {
        // Nothing unmuted to listen to: silence and quiet are not measured.
        None => {
            a.loud_at = Some(clock);
            a.above_quiet_at = Some(clock);
        }
        Some(p) => {
            if p >= SILENT_DB || a.loud_at.is_none() {
                a.loud_at = Some(clock);
            }
            if p >= QUIET_DB || a.above_quiet_at.is_none() {
                a.above_quiet_at = Some(clock);
            }
        }
    }
    if let Some(input) = clipped {
        a.clips.push_back(clock);
        a.clip_input = input;
    }
    while a.clips.front().is_some_and(|t| clock - t > CLIP_WINDOW_S) {
        a.clips.pop_front();
    }
    let silent_for = clock - a.loud_at.unwrap_or(clock);
    a.silent_s = silent_for.max(0.0) as u32;
    let silent = loudest.is_some() && silent_for >= SILENT_AMBER_S;
    let clipping = if a.clipping { !a.clips.is_empty() } else { a.clips.len() >= CLIP_COUNT };
    let quiet = loudest.is_some() && !silent && clock - a.above_quiet_at.unwrap_or(clock) >= QUIET_S;
    let is_muted = !muted.is_empty();
    let mut lines = Vec::new();
    if silent != a.silent {
        a.silent = silent;
        lines.push(if silent { format!("Audio silent: no sound from the watched inputs for {} s.", SILENT_AMBER_S as u32) } else { "Audio is back.".into() });
    }
    if clipping != a.clipping {
        a.clipping = clipping;
        lines.push(if clipping { format!("Audio clipping: {} reached {} dB {CLIP_COUNT} times in {} s. Turn it down in OBS.", a.clip_input, CLIP_DB, CLIP_WINDOW_S as u32) } else { "Audio no longer clipping.".into() });
    }
    if is_muted != a.muted {
        a.muted = is_muted;
        lines.push(if is_muted { format!("Audio muted in OBS: {}.", muted.join(", ")) } else { "Audio muted warning cleared.".into() });
    }
    if quiet != a.quiet {
        a.quiet = quiet;
        lines.push(if quiet { format!("Audio quiet: the loudest watched input stayed under {} dB for {} s.", QUIET_DB, QUIET_S as u32) } else { "Audio level is back up.".into() });
    }
    for l in lines {
        app.say(l);
    }
}

/// The meters are drawn on the Live desk and the OBS tab.
pub fn meter_shown(app: &App) -> bool {
    matches!(app.tab, Tab::Live | Tab::Obs)
}

/// From `obs::poll`: the meter stream stays on, whatever tab shows.
pub fn sync_meters(app: &mut App) {
    let want = true;
    if app.audio.meters_on == want {
        return;
    }
    if let Some(real) = &mut app.out.real {
        real.sink.send(Cmd::SetAudioMeters(want));
        app.audio.meters_on = want;
    }
}

/// Where a level sits on the meter, 0 (floor or below) to 1 (0 dBFS).
pub fn meter_fraction(db: f32) -> f32 {
    ((db - METER_FLOOR_DB) / -METER_FLOOR_DB).clamp(0.0, 1.0)
}
