//! The replay wipe (`design/contract-v1-extensions.md`, "Wipe transition"): the theme pack's
//! full-screen wipe hides the cut into a replay. It applies while the active pack declares
//! `transitions.wipe`, "Replay wipe" is on, graphics are visible, OBS is connected and Panic is
//! off ([`applies`]). Without it the cut in is a plain cut.
//!
//! The way back is the operator's "Back to live" ([`BackToLive`], [`exit`]): the live picture
//! grows ("Replay exit") when the pack declares `transitions.replayExit`; else the wipe when the
//! choice is "Wipe" (or "Grow" with "Replay wipe" on) and the pack has one; else a plain cut. All
//! of them need graphics visible, OBS connected and Panic off.
//!
//! Into a replay: the crate saves, loads the file and reads its duration off air
//! (`ReplayAsk::hold`), then answers `ReplayPrepared` ([`prepared`]). `cover` goes out;
//! `coverMs +` [`CUT_MARGIN_MS`] later ([`poll`]) the desk takes the replay (`Event::ReplaySaved`),
//! so OBS switches to SD Replay and seeks (`Cmd::ShowReplay`) and the overlay gets its `scene`;
//! `reveal` once the crate reports `ReplayShown` (the seek confirmed or given up, [`shown`]), but
//! never sooner than [`REVEAL_AFTER_CUT_S`] after the cut (the pack's reveal may be see-through:
//! the scene change must be done under it); an earlier `ReplayShown` leaves the `reveal` to the
//! poll. The replay's on-air time counts from `ReplayShown` (`obs_replay::start_end`).
//!
//! Back to Live with the wipe: the first OBS scene change away from SD Replay sends `cover` and is held back,
//! with the scene, countdown and clip stop that follow it ([`before`]), until `coverMs +`
//! [`CUT_MARGIN_MS`] later; `reveal` once OBS reports SD Live on program ([`on_program`]) or
//! [`OUT_CONFIRM_S`] after the cut. A replay the next lifter's clock cuts (`plain_exit`) is a plain
//! cut, so the wipe never covers the lifter past `replay_grace_s`; the cover before the cut in
//! counts as replay time anyway (the engine is still waiting for the replay then).
//!
//! Back to Live with the grow: the same first scene change sends `replayExit` and, in the same
//! moment, `Cmd::GrowCamera { lift_ms: clearMs, ms: growMs, border }` (the pack's `frame`): one
//! OBS animation that lifts the live window and draws its border while the pack fades its
//! graphics, then grows it to the full frame. The scene change and what follows it are held back,
//! exactly as under the wipe's cover, until the crate answers `CameraGrown { ok: true }` (after
//! OBS's batch answer, so the full frame has been rendered) or at the latest `clearMs + growMs +`
//! [`GROW_DEADLINE_MARGIN_MS`] after `GrowCamera` (an OBS that runs the batch slower than its
//! frames, or never answers): OBS cuts to SD Live unseen (the camera fills the frame) and the
//! overlay gets `scene`, which it fades in. `CameraGrown { ok: false }` (no camera in SD Replay,
//! OBS could not animate) cuts at once ([`camera_grown`]). The crate puts the camera and its
//! border back off air.
//!
//! All of it runs on the poll's clock (`obs::poll` wakes for it), never sleeping. Panic sends
//! `clear` at once, after its own `Cmd::Panic`, and drops what was held ([`abort`]); hiding
//! graphics sends `clear` and cuts at once; a failed step or OBS dropping sends `clear` and
//! carries on as a plain cut ([`failed`], [`obs_lost`]). The grow is ended the same ways: Panic
//! drops what it held, hiding graphics or OBS dropping cuts at once, a replay prepared during it
//! cuts first ([`prepared`]).

use sd_core::contract::{self, Wipe as Phase};
use sd_core::{Effect, Event};
use sd_model::ObsScene;
use sd_obs::Cmd;

use crate::dispatch::dispatch;
use crate::effects::Outputs;
use crate::state::App;

/// The cut comes this long after the cover has had `coverMs`.
pub const CUT_MARGIN_MS: u32 = 80;
/// Back to Live, growing: without `CameraGrown` the cut comes this long after `clearMs + growMs`.
pub const GROW_DEADLINE_MARGIN_MS: u32 = 400;
/// Into a replay: `reveal` no sooner than this long after the cut.
pub const REVEAL_AFTER_CUT_S: f64 = 0.15;
/// Back to Live: `reveal` this long after the cut when OBS has not confirmed SD Live by then.
pub const OUT_CONFIRM_S: f64 = 0.3;
/// Into a replay: `reveal` anyway this long before the pack's own `maxHoldMs` would.
const HOLD_SPARE_S: f64 = 0.2;

/// The pack's wipe timings, in milliseconds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Timing {
    pub cover_ms: u32,
    pub reveal_ms: u32,
    pub max_hold_ms: u32,
}

impl Timing {
    /// Seconds from `cover` to the cut.
    pub fn cut_s(&self) -> f64 {
        f64::from(self.cover_ms.saturating_add(CUT_MARGIN_MS)) / 1000.0
    }

    /// Seconds from `cover` to the latest `reveal` the app sends.
    fn hold_s(&self) -> f64 {
        (f64::from(self.max_hold_ms) / 1000.0 - HOLD_SPARE_S).max(self.cut_s())
    }
}

/// The pack's replay exit timings, in milliseconds (`fadeInMs` and `maxWaitMs` are the pack's),
/// and its border.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ExitTiming {
    pub clear_ms: u32,
    pub grow_ms: u32,
    pub border: Option<sd_obs::Border>,
}

impl ExitTiming {
    /// Seconds from `replayExit` (and `GrowCamera`) to the latest cut.
    fn deadline_s(&self) -> f64 {
        f64::from(self.clear_ms.saturating_add(self.grow_ms).saturating_add(GROW_DEADLINE_MARGIN_MS)) / 1000.0
    }

    fn cmd(&self) -> Cmd {
        Cmd::GrowCamera { lift_ms: self.clear_ms, ms: self.grow_ms, border: self.border }
    }
}

/// "Back to live": how a replay ends. Saved as its [`BackToLive::id`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum BackToLive {
    /// The live picture grows to the full frame (the default).
    #[default]
    Grow,
    /// The pack's wipe covers the cut.
    Wipe,
    Cut,
}

impl BackToLive {
    pub const ALL: [BackToLive; 3] = [BackToLive::Grow, BackToLive::Wipe, BackToLive::Cut];

    /// As saved in the settings file.
    pub fn id(self) -> &'static str {
        match self {
            BackToLive::Grow => "grow",
            BackToLive::Wipe => "wipe",
            BackToLive::Cut => "cut",
        }
    }

    /// Anything unknown reads as the default.
    pub fn from_id(id: &str) -> BackToLive {
        match id {
            "wipe" => BackToLive::Wipe,
            "cut" => BackToLive::Cut,
            _ => BackToLive::Grow,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            BackToLive::Grow => "Grow the live picture",
            BackToLive::Wipe => "Wipe",
            BackToLive::Cut => "Cut",
        }
    }
}

/// The way back from a replay right now ([`exit`]).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Exit {
    #[default]
    Cut,
    Wipe(Timing),
    Grow(ExitTiming),
}

/// Where a wipe sequence is. Times are Rune clock seconds.
#[derive(Debug, Default, PartialEq)]
pub enum Step {
    #[default]
    Idle,
    /// Into a replay: covering; the cut at `cut_at`, `reveal` by `until` at the latest.
    InCover { cut_at: f64, until: f64 },
    /// Into a replay: cut; `reveal` on `ReplayShown` once it is `reveal_at` (the cut plus
    /// [`REVEAL_AFTER_CUT_S`]), or at `until`. `shown`: `ReplayShown` came before `reveal_at`.
    InShow { reveal_at: f64, until: f64, shown: bool },
    /// Back to Live: covering; `held` (the scene change and what followed it) at `cut_at`.
    OutCover { cut_at: f64, held: Vec<Effect> },
    /// Back to Live: cut; `reveal` when OBS reports SD Live, or at `until`.
    OutReveal { until: f64 },
    /// Back to Live, growing: `GrowCamera` sent; `held` on `CameraGrown`, or at `deadline`.
    GrowMove { deadline: f64, held: Vec<Effect> },
}

impl Step {
    /// The effects the way back holds, while it holds any.
    fn held(&mut self) -> Option<&mut Vec<Effect>> {
        match self {
            Step::OutCover { held, .. } | Step::GrowMove { held, .. } => Some(held),
            _ => None,
        }
    }
}

pub struct Wipe {
    pub step: Step,
    /// `cover` was sent and neither `reveal` nor `clear` since.
    pub covered: bool,
    /// The wipe would apply to the way in now: set by `dispatch` before each batch of effects.
    pub applies: Option<Timing>,
    /// The way back now ([`exit`]): set by `dispatch` with `applies`.
    pub exit: Exit,
    /// The batch being performed leaves the replay with a plain cut (set by `dispatch`).
    pub plain_exit: bool,
    /// The next `Effect::Obs(Replay)` is the prepared replay going on air: `Cmd::ShowReplay`.
    pub show_held: bool,
}

impl Wipe {
    pub fn new() -> Wipe {
        Wipe { step: Step::Idle, covered: false, applies: None, exit: Exit::Cut, plain_exit: false, show_held: false }
    }
}

/// The active pack's wipe, when it declares a usable one.
pub fn pack_timing(app: &App) -> Option<Timing> {
    let w = app.packs.active.as_ref()?.manifest.wipe()?;
    Some(Timing { cover_ms: w.cover_ms, reveal_ms: w.reveal_ms, max_hold_ms: w.max_hold_ms })
}

/// The active pack's replay exit, when it declares a usable one.
pub fn pack_exit(app: &App) -> Option<ExitTiming> {
    let r = app.packs.active.as_ref()?.manifest.replay_exit()?;
    let border = r.frame.and_then(|f| Some(sd_obs::Border { rgb: f.color?, px: f.px }));
    Some(ExitTiming { clear_ms: r.clear_ms, grow_ms: r.grow_ms, border })
}

/// A transition may run: graphics are visible, OBS is connected and Panic is off.
fn may_transition(app: &App) -> bool {
    let d = &app.engine.desk;
    d.graphics && !d.panic.is_on() && app.out.real.as_ref().is_some_and(|r| r.connected)
}

/// The wipe applies to the way in right now: the pack has one, "Replay wipe" is on, graphics are
/// visible, OBS is connected and Panic is off.
pub fn applies(app: &App) -> Option<Timing> {
    pack_timing(app).filter(|_| app.obs_form.replay_wipe && may_transition(app))
}

/// The way back right now, from "Back to live" and what the pack declares. "Grow" with a pack
/// that has no replay exit is the wipe when "Replay wipe" is on (as before the grow existed).
pub fn exit(app: &App) -> Exit {
    if !may_transition(app) {
        return Exit::Cut;
    }
    let wipe = pack_timing(app);
    match app.obs_form.back_to_live {
        BackToLive::Grow => match (pack_exit(app), wipe) {
            (Some(g), _) => Exit::Grow(g),
            (None, Some(t)) if app.obs_form.replay_wipe => Exit::Wipe(t),
            _ => Exit::Cut,
        },
        BackToLive::Wipe => wipe.map_or(Exit::Cut, Exit::Wipe),
        BackToLive::Cut => Exit::Cut,
    }
}

fn send(out: &Outputs, phase: Phase) {
    out.send(|| contract::wipe(phase));
}

fn cover(out: &mut Outputs) {
    send(out, Phase::Cover);
    out.wipe.covered = true;
}

fn reveal(out: &mut Outputs) {
    if std::mem::take(&mut out.wipe.covered) {
        send(out, Phase::Reveal);
    }
}

fn clear(out: &mut Outputs) {
    if std::mem::take(&mut out.wipe.covered) {
        send(out, Phase::Clear);
    }
}

/// Stops SD Replay Clip and forgets a replay the crate prepared and that will not be shown.
fn stop_clip(out: &mut Outputs) {
    if let Some(real) = &mut out.real {
        real.sink.send(Cmd::StopReplay);
    }
}

/// From `Outputs::perform`, before each effect. True when the effect is held back until the
/// frame is covered (or the camera has grown).
pub fn before(out: &mut Outputs, effect: &Effect, speed: u32, clock: f64) -> bool {
    match effect {
        Effect::Graphics(false) => {
            hide(out, speed, clock);
            false
        }
        Effect::Obs(ObsScene::Live) => leaving(out, effect, clock),
        Effect::Scene(_) | Effect::Countdown(_) | Effect::StopReplay => {
            if let Some(held) = out.wipe.step.held() {
                held.push(effect.clone());
                return true;
            }
            false
        }
        _ => false,
    }
}

/// OBS is asked for SD Live: from SD Replay, with the wipe or the grow, that is the way back to
/// Live.
fn leaving(out: &mut Outputs, effect: &Effect, clock: f64) -> bool {
    let w = &mut out.wipe;
    match &mut w.step {
        Step::OutCover { held, .. } | Step::GrowMove { held, .. } => {
            held.push(effect.clone());
            return true;
        }
        // Still waiting for the replay to save: OBS is on SD Live already.
        Step::InCover { .. } => return false,
        // Already covered: cut now, reveal once OBS confirms.
        Step::InShow { .. } | Step::OutReveal { .. } if w.covered => {
            w.step = Step::OutReveal { until: clock + OUT_CONFIRM_S };
            return false;
        }
        _ => w.step = Step::Idle,
    }
    if out.obs.scene != ObsScene::Replay || w.plain_exit {
        return false;
    }
    match w.exit {
        Exit::Wipe(t) => {
            w.step = Step::OutCover { cut_at: clock + t.cut_s(), held: vec![effect.clone()] };
            cover(out);
            true
        }
        Exit::Grow(g) => {
            w.step = Step::GrowMove { deadline: clock + g.deadline_s(), held: vec![effect.clone()] };
            out.send(contract::replay_exit);
            if let Some(real) = &mut out.real {
                real.sink.send(g.cmd());
            }
            true
        }
        Exit::Cut => false,
    }
}

/// Graphics hidden: `clear` at once and cut now.
fn hide(out: &mut Outputs, speed: u32, clock: f64) {
    clear(out);
    match std::mem::take(&mut out.wipe.step) {
        // The cut into the replay on the next poll, plainly.
        Step::InCover { until, .. } => out.wipe.step = Step::InCover { cut_at: clock, until },
        Step::OutCover { held, .. } | Step::GrowMove { held, .. } => out.apply_all(held, speed, clock),
        Step::Idle | Step::InShow { .. } | Step::OutReveal { .. } => {}
    }
}

/// Panic (after its `Cmd::Panic` went out): `clear` at once, no waits; what was held is dropped
/// (SD Safe is on air), the clip is stopped.
pub fn abort(out: &mut Outputs) {
    clear(out);
    out.wipe.show_held = false;
    match std::mem::take(&mut out.wipe.step) {
        Step::InCover { .. } => stop_clip(out),
        Step::OutCover { held, .. } | Step::GrowMove { held, .. } if held.contains(&Effect::StopReplay) => stop_clip(out),
        _ => {}
    }
}

/// `Update::CameraGrown`: the held effects go out now. With `ok` the camera fills the frame (the
/// crate answers after OBS rendered the last step); without it OBS could not animate it, so the
/// cut is plain (the overlay still gets `scene` and fades it in).
pub fn camera_grown(app: &mut App, _ok: bool, clock: f64) {
    if !matches!(app.out.wipe.step, Step::GrowMove { .. }) {
        return;
    }
    if let Step::GrowMove { held, .. } = std::mem::take(&mut app.out.wipe.step) {
        let speed = crate::effects::replay_speed_pct(&app.engine.rules);
        app.out.apply_all(held, speed, clock);
    }
}

/// `Update::ReplayPrepared`: the clip is saved and loaded off air. Covered, the cut follows on
/// the poll; without the wipe it is cut at once. A replay the desk no longer waits for is
/// dropped (the late-replay guard: nothing went on air). A way back still holding its cut (the
/// wipe's cover, the grow) cuts first.
pub fn prepared(app: &mut App, clock: f64) {
    crate::obs_clean::replay_saved(app);
    if !app.engine.replay_saving() || app.engine.desk.panic.is_on() {
        stop_clip(&mut app.out);
        app.say("Replay arrived too late and was skipped.");
        return;
    }
    let speed = crate::effects::replay_speed_pct(&app.engine.rules);
    // The held clip stop is dropped: sent now it would reach the crate after this replay was
    // prepared and forget it (the new clip replaces the old one in SD Replay Clip anyway).
    let keep = |held: Vec<Effect>| held.into_iter().filter(|e| *e != Effect::StopReplay).collect::<Vec<_>>();
    match std::mem::take(&mut app.out.wipe.step) {
        Step::OutCover { held, .. } => {
            app.out.apply_all(keep(held), speed, clock);
            app.out.wipe.step = Step::OutReveal { until: clock + OUT_CONFIRM_S };
        }
        Step::GrowMove { held, .. } => app.out.apply_all(keep(held), speed, clock),
        other => app.out.wipe.step = other,
    }
    match applies(app) {
        Some(t) if app.out.wipe.step == Step::Idle && !app.out.wipe.covered => {
            cover(&mut app.out);
            app.out.wipe.step = Step::InCover { cut_at: clock + t.cut_s(), until: clock + t.hold_s() };
        }
        _ => cut_in(app, clock, clock + OUT_CONFIRM_S),
    }
}

/// The desk takes the replay: OBS switches and seeks (`Cmd::ShowReplay`), the overlay gets its
/// `replay` and `scene`. Covered, `reveal` waits for `ReplayShown` (or `until`), and in any case
/// for [`REVEAL_AFTER_CUT_S`] after this cut.
fn cut_in(app: &mut App, clock: f64, until: f64) {
    app.out.wipe.show_held = true;
    dispatch(app, Event::ReplaySaved, clock);
    app.out.wipe.show_held = false;
    if app.engine.desk.replay {
        let reveal_at = clock + REVEAL_AFTER_CUT_S;
        app.out.wipe.step = if app.out.wipe.covered { Step::InShow { reveal_at, until: until.max(reveal_at), shown: false } } else { Step::Idle };
    } else {
        clear(&mut app.out);
        stop_clip(&mut app.out);
        app.out.wipe.step = Step::Idle;
    }
}

/// `Update::ReplayShown`: the seek is confirmed or given up. `reveal` (now, or from the poll once
/// the cut is [`REVEAL_AFTER_CUT_S`] old), and the replay's time on air starts now.
pub fn shown(app: &mut App, clock: f64) {
    match app.out.wipe.step {
        Step::InShow { reveal_at, until, .. } if clock < reveal_at => app.out.wipe.step = Step::InShow { reveal_at, until, shown: true },
        Step::InShow { .. } => {
            reveal(&mut app.out);
            app.out.wipe.step = Step::Idle;
        }
        _ => {}
    }
    crate::obs_replay::start_end(app, clock);
}

/// `Update::ReplayFailed`, before the engine hears of it: a replay that failed after the cut
/// leaves plainly.
pub fn failed(app: &mut App, clock: f64) {
    match std::mem::take(&mut app.out.wipe.step) {
        Step::InShow { .. } => {
            clear(&mut app.out);
            if app.engine.desk.replay {
                app.out.wipe.plain_exit = true;
                dispatch(app, Event::ReplayEnded, clock);
                app.out.wipe.plain_exit = false;
            }
            stop_clip(&mut app.out);
        }
        Step::InCover { .. } => clear(&mut app.out),
        other => app.out.wipe.step = other,
    }
}

/// OBS is no longer connected (or the session ends): `clear`, and the rest plainly.
pub fn obs_lost(app: &mut App, clock: f64) {
    clear(&mut app.out);
    let speed = crate::effects::replay_speed_pct(&app.engine.rules);
    match std::mem::take(&mut app.out.wipe.step) {
        // The crate lost the prepared clip with the connection.
        Step::InCover { .. } => dispatch(app, Event::ReplayFailed, clock),
        Step::InShow { shown: false, .. } => crate::obs_replay::start_end(app, clock),
        Step::OutCover { held, .. } | Step::GrowMove { held, .. } => app.out.apply_all(held, speed, clock),
        Step::Idle | Step::InShow { .. } | Step::OutReveal { .. } => {}
    }
}

/// `Update::ProgramScene`: SD Live on program ends the way back.
pub fn on_program(app: &mut App, name: &str) {
    if matches!(app.out.wipe.step, Step::OutReveal { .. }) && name == ObsScene::Live.name() {
        reveal(&mut app.out);
        app.out.wipe.step = Step::Idle;
    }
}

/// From `obs::poll`: the steps that are due. Returns when to poll again.
pub fn poll(app: &mut App, clock: f64) -> Option<f64> {
    let speed = crate::effects::replay_speed_pct(&app.engine.rules);
    match app.out.wipe.step {
        Step::Idle => None,
        Step::InCover { cut_at, until } => {
            // Dropped while covered (the next clock's grace ran out, a scene was picked).
            if !app.engine.replay_saving() || app.engine.desk.panic.is_on() {
                clear(&mut app.out);
                stop_clip(&mut app.out);
                app.out.wipe.step = Step::Idle;
                return None;
            }
            if clock < cut_at {
                return Some(cut_at);
            }
            cut_in(app, clock, until);
            match app.out.wipe.step {
                Step::InShow { reveal_at, .. } => Some(reveal_at),
                _ => None,
            }
        }
        // `ReplayShown` came early: `reveal` once the cut is old enough (its time already runs).
        Step::InShow { reveal_at, shown: true, .. } if clock < reveal_at => Some(reveal_at),
        Step::InShow { shown: true, .. } => {
            reveal(&mut app.out);
            app.out.wipe.step = Step::Idle;
            None
        }
        Step::InShow { until, .. } | Step::OutReveal { until } if clock < until => Some(until),
        // No `ReplayShown` in time: the seek is given up on; the replay's time starts now.
        Step::InShow { .. } => {
            reveal(&mut app.out);
            app.out.wipe.step = Step::Idle;
            crate::obs_replay::start_end(app, clock);
            None
        }
        Step::OutReveal { .. } => {
            reveal(&mut app.out);
            app.out.wipe.step = Step::Idle;
            None
        }
        Step::OutCover { cut_at, .. } if clock < cut_at => Some(cut_at),
        Step::OutCover { .. } => {
            if let Step::OutCover { held, .. } = std::mem::take(&mut app.out.wipe.step) {
                app.out.apply_all(held, speed, clock);
            }
            let until = clock + OUT_CONFIRM_S;
            app.out.wipe.step = Step::OutReveal { until };
            Some(until)
        }
        Step::GrowMove { deadline, .. } if clock < deadline => Some(deadline),
        // No answer from the crate in time: cut anyway (the camera should fill the frame by now).
        Step::GrowMove { .. } => {
            if let Step::GrowMove { held, .. } = std::mem::take(&mut app.out.wipe.step) {
                app.out.apply_all(held, speed, clock);
            }
            None
        }
    }
}
