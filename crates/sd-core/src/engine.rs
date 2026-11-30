//! The desk state machine: operator commands and meet events in, desk state and effects out.
//!
//! `Engine::handle` is the only entry point. It never does I/O or reads a clock; the caller
//! passes the wall-clock label for log lines, performs the returned [`Effect`]s, turns
//! `Effect::After` into a real timer that feeds `Event::Timer` back, sends `Event::Second`
//! once a second, and reports OBS replay results as `ReplaySaved` / `ReplayFailed` /
//! `ReplayEnded`. If OBS never answers a `SaveReplay`, the caller must time out and send
//! `ReplayFailed`; until then a second Replay press is ignored.
//!
//! Safety rules the machine keeps: Panic wins over everything and locks the desk until the
//! two-step return; a replay, leaderboard or flight intro never covers a lifter for longer than
//! `rules.replay_grace_s` after the clock starts (see `meet`); timers
//! carry ids so a timer from an earlier state changes nothing; scene changes by automation
//! happen only while [`Engine::auto_active`].
//!
//! Countdowns: Break, Starting soon and Coming up ([`Scene::has_timer`]) go on air without one
//! (Automation's Coming up excepted, when `rules.coming_up_min` is set). While such a scene is
//! on air the operator can add, adjust and remove its timer; leaving the scene clears it.
//!
//! Scene logic for automation lives in `meet`.

use sd_model::{Command, Desk, LogLine, ObsScene, Panic, Rules, Scene};

use crate::diff::MeetEvent;

mod lc_break;
mod meet;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_board;
#[cfg(test)]
mod tests_grace;
#[cfg(test)]
mod tests_cutoff;
#[cfg(test)]
mod tests_lc_break;
#[cfg(test)]
mod tests_meet;

/// The most log lines kept; older ones fall off the end.
pub const LOG_CAP: usize = 200;
/// The longest countdown, in seconds (3 hours).
pub const TIMER_MAX_S: u32 = 3 * 60 * 60;

/// A delayed step. The id says which state asked for it; a timer whose id no longer matches
/// does nothing when it fires.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Timer {
    /// Start the queued replay (id of the decision that queued it).
    ReplayDue(u32),
    /// A timed scene (leaderboard, flight intro, results) has run its course (id of the scene
    /// change that started it).
    SceneEnd(u32),
    /// The grace period after a clock start is over: cut the replay still queued, saving or
    /// playing (id of the cutoff that was armed; a newer clock start or press makes it stale).
    ReplayCutoff(u32),
}

#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    Command(Command),
    Meet(MeetEvent),
    /// No LiftingCast data for `rules.stale_s` seconds (detected by the caller).
    DataLost,
    DataBack,
    ReplaySaved,
    ReplayFailed,
    /// OBS reports the replay clip finished playing.
    ReplayEnded,
    Timer(Timer),
    /// One second has passed.
    Second,
    /// LiftingCast's own break timer (a platform timer longer than 120 s): seconds left while it
    /// runs, sent when the value changes; `None` once it stops. See `lc_break`.
    BreakTimer(Option<u32>),
}

/// What the caller must do. Order matters: perform in the order given.
#[derive(Clone, Debug, PartialEq)]
pub enum Effect {
    /// Switch the OBS program scene.
    Obs(ObsScene),
    /// Tell the overlay which scene to show.
    Scene(Scene),
    /// Overlay graphics visible or hidden.
    Graphics(bool),
    /// Lifter bar, on-deck card and leaderboard visible or hidden (stale data).
    LifterData(bool),
    /// The overlay countdown: `Some(seconds left)` each second while a timer runs (and when one
    /// is set or adjusted), `None` once when a timer scene goes on air without a timer or its
    /// timer is removed or runs out without changing the scene, so the overlay hides it.
    Countdown(Option<u32>),
    SaveReplay,
    StopReplay,
    MuteVenueMic(bool),
    /// Feed `Event::Timer(timer)` back after `secs` seconds.
    After { secs: u32, timer: Timer },
}

#[derive(Clone, Debug)]
pub struct Engine {
    pub desk: Desk,
    pub rules: Rules,
    /// Wall-clock label of the event being handled.
    now: String,
    /// Bumped on every scene change; `Timer::SceneEnd` must carry the current value.
    seq: u32,
    /// Counter handing out `Timer::ReplayDue` ids.
    replay_tokens: u32,
    /// The decision whose replay is waiting for its delay; cleared by a clock start.
    replay_due: Option<u32>,
    /// `SaveReplay` was sent and OBS has not answered.
    saving: bool,
    /// A lifter's clock has started since the last decision.
    clock_running: bool,
    /// The cutoff for the current clock has fired.
    clock_cut: bool,
    /// Counter handing out `Timer::ReplayCutoff` ids.
    cutoff_tokens: u32,
    /// The armed cutoff, if any; a `Timer::ReplayCutoff` must carry this id.
    cutoff: Option<u32>,
    /// Automated scenes waiting for a replay (or the scene on air) to finish, oldest first.
    queue: Vec<Scene>,
    /// LiftingCast's break timer was running at the last `Event::BreakTimer`.
    lc_timer: bool,
    /// The scene id of the Coming up that a LiftingCast break timer put on air; it drives that
    /// scene only while no other scene change happened since (see `lc_break`).
    lc_drive: Option<u32>,
    /// The latest seconds left on LiftingCast's break timer, while it runs.
    lc_left: Option<u32>,
    /// A LiftingCast break timer started while a replay was on air: Coming up takes over when
    /// the replay ends (see `lc_break`).
    lc_wait: bool,
    /// The scene id of the last scene automation put on air (`show_auto`, `lc_break`); the scene
    /// on air is automation's while this equals `seq`.
    auto_seq: Option<u32>,
    /// `Event::Second`s since the lifter's clock started (while `clock_running`).
    clock_secs: u32,
    /// `Event::Second`s since the scene on air went on air.
    scene_secs: u32,
    /// The scene id of the leaderboard a good lift put on air (`rules.board_on_good`); that
    /// board is on air while this equals `seq`. It does not block the replay, which replaces it,
    /// and the next clock start ends it at once. It lasts at most 6 s because the app keeps the
    /// decided lifter as the overlay's current lifter for `overlay_state::HOLD_S` (6 s) after
    /// the lights; after that the standings sent belong to the next lifter's class.
    good_board: Option<u32>,
    /// Set by the app before a decision is handled: the decided lifter has at least one rival in
    /// their class. A class of one gets no good-lift leaderboard. True unless the app says so.
    pub class_rival: bool,
}

impl Engine {
    pub fn new(rules: Rules) -> Engine {
        let desk = Desk { auto: rules.auto_on_start, ..Desk::default() };
        Engine {
            desk,
            rules,
            now: String::new(),
            seq: 0,
            replay_tokens: 0,
            replay_due: None,
            saving: false,
            clock_running: false,
            clock_cut: false,
            cutoff_tokens: 0,
            cutoff: None,
            queue: Vec::new(),
            lc_timer: false,
            lc_drive: None,
            lc_left: None,
            lc_wait: false,
            auto_seq: None,
            clock_secs: 0,
            scene_secs: 0,
            good_board: None,
            class_rival: true,
        }
    }

    /// Applies one event and returns the effects to perform, in order.
    pub fn handle(&mut self, event: Event, time: &str) -> Vec<Effect> {
        self.now.clear();
        self.now.push_str(time);
        let mut fx = Vec::new();
        match event {
            Event::Command(c) => self.command(c, &mut fx),
            Event::Meet(e) => self.meet_event(e, &mut fx),
            Event::DataLost => {
                if self.rules.stale {
                    fx.push(Effect::LifterData(false));
                    let secs = self.rules.stale_s;
                    self.log(format!("No LiftingCast data for {secs} s. Lifter graphics hidden."));
                }
            }
            Event::DataBack => {
                if self.rules.stale {
                    fx.push(Effect::LifterData(true));
                    self.log("LiftingCast data is back.");
                }
            }
            Event::ReplaySaved => self.replay_saved(&mut fx),
            Event::ReplayFailed => self.replay_failed(&mut fx),
            Event::ReplayEnded => self.replay_ended(&mut fx),
            Event::Timer(t) => self.timer(t, &mut fx),
            Event::Second => self.second(&mut fx),
            Event::BreakTimer(secs) => self.break_timer(secs, &mut fx),
        }
        fx
    }

    /// Automation may change scenes and start replays right now.
    pub fn auto_active(&self) -> bool {
        self.desk.auto && !self.desk.auto_paused && !self.desk.panic.is_on() && !self.on_break()
    }

    /// `SaveReplay` was sent and the engine is waiting for `ReplaySaved` or `ReplayFailed` (a
    /// replay that a clock start or a scene change dropped is no longer waited for).
    pub fn replay_saving(&self) -> bool {
        self.saving
    }

    /// Automated scenes waiting their turn (long-run checks count them).
    pub fn queued_scenes(&self) -> usize {
        self.queue.len()
    }

    /// The leaderboard on air is the one a good lift put there (`rules.board_on_good`).
    pub fn good_board_on_air(&self) -> bool {
        self.desk.scene == Scene::LiveBoard && self.good_board == Some(self.seq)
    }

    /// A break is running: Break is on air (with or without a timer) and Panic is off.
    pub fn on_break(&self) -> bool {
        self.desk.scene == Scene::Break && !self.desk.panic.is_on()
    }

    fn log(&mut self, text: impl Into<String>) {
        self.desk.log.insert(0, LogLine { time: self.now.clone(), text: text.into() });
        self.desk.log.truncate(LOG_CAP);
    }

    /// Puts `scene` on air with no timer. See [`Engine::set_scene_timed`].
    fn set_scene(&mut self, scene: Scene, fx: &mut Vec<Effect>) {
        self.set_scene_timed(scene, None, fx);
    }

    /// Puts `scene` on air: bumps the scene id (staling older scene timers), replaces the
    /// countdown with `timer` (seconds; kept only if the scene can take one) and emits `Obs`,
    /// `Scene` and, for a timer scene, `Countdown`.
    fn set_scene_timed(&mut self, scene: Scene, timer: Option<u32>, fx: &mut Vec<Effect>) {
        self.seq = self.seq.wrapping_add(1);
        self.scene_secs = 0;
        self.desk.scene = scene;
        self.desk.timer_left = if scene.has_timer() { timer.map(|t| t.clamp(1, TIMER_MAX_S)) } else { None };
        fx.push(Effect::Obs(if scene == Scene::Replay { ObsScene::Replay } else { ObsScene::Live }));
        fx.push(Effect::Scene(scene));
        if scene.has_timer() {
            fx.push(Effect::Countdown(self.desk.timer_left));
        }
    }

    // ------------------------------------------------------------ operator commands

    fn command(&mut self, command: Command, fx: &mut Vec<Effect>) {
        if self.desk.panic.is_on() {
            self.panic_command(command, fx);
            return;
        }
        if matches!(command, Command::SetTimer { .. } | Command::AdjustTimer { .. } | Command::ClearTimer) {
            // The operator took over the countdown: a LiftingCast break timer no longer drives it.
            self.lc_drive = None;
        }
        match command {
            Command::SetAuto(on) => {
                self.desk.auto = on;
                self.desk.auto_paused = false;
                if !on {
                    self.replay_due = None;
                    self.queue.clear();
                }
                self.log(if on { "Auto on." } else { "Auto off." });
            }
            Command::PickScene(scene) => self.pick_scene(scene, fx),
            Command::Replay => self.replay_command(fx),
            Command::ToggleGraphics => {
                self.desk.graphics = !self.desk.graphics;
                fx.push(Effect::Graphics(self.desk.graphics));
                self.log(if self.desk.graphics { "Graphics back on." } else { "Graphics hidden. Camera stays on air." });
            }
            Command::StartBreak { minutes } => self.start_break(minutes, fx),
            Command::AdjustTimer { minutes } => self.adjust_timer(minutes, fx),
            Command::EndBreak => {
                if self.on_break() {
                    self.end_break("Break ended.", fx);
                }
            }
            Command::SetTimer { seconds } => self.set_timer(seconds, fx),
            Command::ClearTimer => {
                if self.desk.timer_left.take().is_some() {
                    fx.push(Effect::Countdown(None));
                    self.log("Timer removed.");
                }
            }
            Command::Panic => self.panic(fx),
            Command::ReturnToLive | Command::ConfirmReturn | Command::CancelReturn => {}
        }
    }

    fn pick_scene(&mut self, scene: Scene, fx: &mut Vec<Effect>) {
        match scene {
            Scene::Break => return self.start_break(0, fx),
            Scene::Replay => return self.replay_command(fx),
            _ => {}
        }
        self.cancel_replay(fx);
        self.queue.clear();
        self.lc_wait = false;
        self.set_scene(scene, fx);
        let paused = self.desk.auto && scene != Scene::Live;
        if paused {
            self.desk.auto_paused = true;
        }
        let tail = if paused { " Auto paused for this scene." } else { "" };
        self.log(format!("{} on air by hand.{tail}", scene.label()));
    }

    /// Puts Break on air with a countdown of `minutes` (0: no timer).
    fn start_break(&mut self, minutes: u32, fx: &mut Vec<Effect>) {
        self.cancel_replay(fx);
        self.queue.clear();
        self.lc_wait = false;
        let timer = (minutes > 0).then(|| minutes.saturating_mul(60));
        self.set_scene_timed(Scene::Break, timer, fx);
        match self.desk.timer_left {
            Some(secs) => self.log(format!("Break started. {}.", span(secs))),
            None => self.log("Break started. No timer."),
        }
    }

    /// Adds or replaces the countdown, if the scene on air can take one.
    fn set_timer(&mut self, seconds: u32, fx: &mut Vec<Effect>) {
        if !self.desk.scene.has_timer() {
            return;
        }
        let secs = seconds.clamp(1, TIMER_MAX_S);
        self.desk.timer_left = Some(secs);
        fx.push(Effect::Countdown(Some(secs)));
        self.log(format!("Timer set, {}.", span(secs)));
    }

    /// Plus or minus whole minutes on a running timer, kept within 1 s and [`TIMER_MAX_S`].
    fn adjust_timer(&mut self, minutes: i32, fx: &mut Vec<Effect>) {
        let Some(left) = self.desk.timer_left else { return };
        if minutes == 0 {
            return;
        }
        let secs = (i64::from(left) + i64::from(minutes) * 60).clamp(1, i64::from(TIMER_MAX_S));
        let secs = u32::try_from(secs).unwrap_or(TIMER_MAX_S);
        self.desk.timer_left = Some(secs);
        fx.push(Effect::Countdown(Some(secs)));
        let word = if minutes > 0 { "plus" } else { "minus" };
        self.log(format!("Timer {word} {} min.", minutes.unsigned_abs()));
    }

    /// Ends the break and puts Live on air. `lead` is the start of the log sentence.
    fn end_break(&mut self, lead: &str, fx: &mut Vec<Effect>) {
        self.set_scene(Scene::Live, fx);
        self.log(format!("{lead} Back to Live."));
    }

    /// One second off the running timer. At zero: Break returns to Live; Coming up returns to
    /// Live (or the next queued scene) while Auto is active; otherwise the timer just clears.
    fn second(&mut self, fx: &mut Vec<Effect>) {
        self.scene_secs = self.scene_secs.saturating_add(1);
        if self.clock_running {
            self.clock_secs = self.clock_secs.saturating_add(1);
        }
        if self.desk.panic.is_on() || self.lc_driving() {
            return;
        }
        let Some(left) = self.desk.timer_left else { return };
        let left = left.saturating_sub(1);
        fx.push(Effect::Countdown(Some(left)));
        if left > 0 {
            self.desk.timer_left = Some(left);
            return;
        }
        self.desk.timer_left = None;
        match self.desk.scene {
            Scene::Break => self.end_break("Break over.", fx),
            Scene::ComingUp if self.auto_active() => {
                let step = self.advance(fx);
                self.log(format!("Coming up over. {step}"));
            }
            _ => fx.push(Effect::Countdown(None)),
        }
    }

    // ------------------------------------------------------------ panic

    fn panic(&mut self, fx: &mut Vec<Effect>) {
        fx.push(Effect::Obs(ObsScene::Safe));
        let was_playing = self.desk.replay;
        self.seq = self.seq.wrapping_add(1);
        self.desk.panic = Panic::On;
        self.desk.auto = false;
        self.desk.auto_paused = false;
        self.desk.graphics = false;
        self.desk.replay = false;
        self.desk.timer_left = None;
        self.saving = false;
        self.replay_due = None;
        self.cutoff = None;
        self.clock_running = false;
        self.clock_cut = false;
        self.queue.clear();
        self.lc_wait = false;
        fx.push(Effect::Graphics(false));
        fx.push(Effect::MuteVenueMic(true));
        if was_playing {
            fx.push(Effect::StopReplay);
        }
        self.log("Panic. Back shortly slate on air. Auto off.");
    }

    /// While panic is on only the two-step return is accepted; everything else is ignored.
    fn panic_command(&mut self, command: Command, fx: &mut Vec<Effect>) {
        match (command, self.desk.panic) {
            (Command::ReturnToLive, Panic::On) => {
                self.desk.panic = Panic::Confirming;
                self.log("Return to live? Press Confirm. The slate stays on air until then.");
            }
            (Command::CancelReturn, Panic::Confirming) => {
                self.desk.panic = Panic::On;
                self.log("Return cancelled. Back shortly slate stays on air.");
            }
            (Command::ConfirmReturn, Panic::Confirming) => {
                self.desk.panic = Panic::Off;
                self.desk.graphics = true;
                self.set_scene(Scene::Live, fx);
                fx.push(Effect::Graphics(true));
                fx.push(Effect::MuteVenueMic(false));
                self.log("Back to Live. Graphics on. Auto stays off.");
            }
            _ => {}
        }
    }
}

/// "10 min" for whole minutes, else "90 s".
fn span(secs: u32) -> String {
    if secs.is_multiple_of(60) { format!("{} min", secs / 60) } else { format!("{secs} s") }
}
