//! Meet events, replays and automated scenes (the "Automation rules" of the spec).
//!
//! Automated scenes and the lifter's clock (`rules.replay_grace_s`, the cut-off, 15 s by
//! default):
//! * A clock start no longer clears the queued scenes (only a queued Coming up goes: it covers
//!   the time before a lift). Coming up on air ends at the clock start and the next queued scene,
//!   if any, follows it.
//! * A leaderboard or flight intro may stay on air, or go on air from the queue, while the
//!   lifter's clock runs, but it is off when the clock has run `replay_grace_s` seconds (the
//!   `Timer::ReplayCutoff` also used for the replay). The replay keeps its own grace rule.
//! * A queued leaderboard or flight intro goes on air during a running clock only if at least
//!   [`MIN_AIR_S`] seconds are left before the cut-off (counted in whole `Event::Second`s, so
//!   never less in real time); otherwise it is dropped and one line is logged. When both are
//!   queued and there is no time for both at their own durations, the flight intro is shown (it
//!   comes from a flight start) and the leaderboard is dropped.
//! * The next lifter's call does not end a leaderboard that has been on air less than
//!   [`MIN_AIR_S`] seconds; it ends at its own time or at the cut-off.
//! * At a lift change Coming up wins: a flight intro of the same change waits behind it and
//!   follows when Coming up ends (subject to the rules above).
//! * A good lift over Live puts the leaderboard on air at once for `rules.board_on_good_s`
//!   (4 to 6 s), if the lifter has a rival in their class. That board does not block the
//!   replay (the replay replaces it when it starts) and the next clock start ends it at once.
//!   Scenes queued meanwhile wait behind it as behind any leaderboard.

use sd_model::Scene;

use super::{Effect, Engine, Timer};
use crate::diff::MeetEvent;

/// The shortest time an automated scene is on air, in seconds.
pub const MIN_AIR_S: u32 = 4;
/// The longest a good-lift leaderboard is on air, in seconds: the app's decision hold
/// (`overlay_state::HOLD_S`), after which the standings sent are the next lifter's class.
const GOOD_BOARD_MAX_S: u32 = 6;

/// Scenes that may cover a running lifter's clock until the cut-off.
fn covers_clock(scene: Scene) -> bool {
    matches!(scene, Scene::LiveBoard | Scene::Flight)
}

impl Engine {
    pub(super) fn meet_event(&mut self, event: MeetEvent, fx: &mut Vec<Effect>) {
        match event {
            MeetEvent::LifterCalled => self.lifter_called(fx),
            MeetEvent::ClockStarted => self.clock_started(fx),
            MeetEvent::Decision { good } => self.decision(good, fx),
            MeetEvent::FlightEnded => self.present(Scene::LiveBoard, "Flight finished.", fx),
            MeetEvent::FlightStarted => self.present(Scene::Flight, "New flight started.", fx),
            MeetEvent::LiftChanged => self.present(Scene::ComingUp, "Lift changed.", fx),
            MeetEvent::SessionEnded => self.present(Scene::Results, "Session finished.", fx),
        }
    }

    /// A new lifter ends a break (Auto on or off, timer or not), clears the Auto pause and, with Auto
    /// active, returns to Live from a full-screen scene. Flight intro and Coming up stay
    /// until a clock starts, because they exist to cover the time before the first lift.
    fn lifter_called(&mut self, fx: &mut Vec<Effect>) {
        if self.desk.panic.is_on() {
            return;
        }
        self.desk.auto_paused = false;
        self.clock_running = false;
        self.lc_wait = false;
        if self.on_break() {
            self.end_break("Break ended. Next lifter called.", fx);
            return;
        }
        if self.lc_driving() {
            self.lc_drive = None;
            let step = self.advance(fx);
            self.log(format!("Next lifter called. {step}"));
            return;
        }
        if !self.auto_active() || !self.rules.new_lifter {
            return;
        }
        match self.desk.scene {
            Scene::LiveBoard if self.scene_secs > MIN_AIR_S => {
                let step = if self.good_board_on_air() { self.end_good_board(fx) } else { self.advance(fx) };
                self.log(format!("Next lifter called. {step}"));
            }
            Scene::Starting | Scene::Results | Scene::Thanks => {
                self.set_scene(Scene::Live, fx);
                self.log("Next lifter called. Back to Live.");
            }
            _ => {}
        }
    }

    /// A clock start means a lifter is on the platform. Coming up goes (the next queued scene
    /// follows it); a leaderboard or flight intro may stay until the cut-off, except the good-lift
    /// leaderboard, which goes at once. A replay that is
    /// queued, saving or playing gets `rules.replay_grace_s` seconds (then `Timer::ReplayCutoff`
    /// cuts it, and any leaderboard or flight intro); with a grace of 0 all of them go at once.
    fn clock_started(&mut self, fx: &mut Vec<Effect>) {
        if self.desk.panic.is_on() {
            return;
        }
        self.queue.retain(|s| *s != Scene::ComingUp);
        self.clock_running = true;
        self.clock_cut = false;
        self.cutoff = None;
        self.clock_secs = 0;
        self.lc_wait = false;
        let grace = self.rules.replay_grace_s;
        if grace == 0 {
            return self.clock_started_no_grace(fx);
        }
        let replay = self.desk.replay || self.saving || self.replay_due.is_some();
        let mut step = None;
        if !self.desk.replay && self.auto_active() && self.desk.scene == Scene::ComingUp {
            self.lc_drive = None;
            step = Some(self.advance(fx));
        }
        // The good-lift leaderboard does not wait for the cut-off.
        let board_off = (self.auto_active() && self.good_board_on_air()).then(|| format!("Leaderboard off. {}", self.end_good_board(fx)));
        let covering = !self.desk.replay && self.auto_active() && covers_clock(self.desk.scene);
        if replay || covering || self.queue.iter().any(|s| covers_clock(*s)) {
            self.arm_cutoff(fx);
        }
        if let Some(off) = board_off {
            let tail = if replay { format!(" Replay may run for {grace} s.") } else { String::new() };
            self.log(format!("Clock started. {off}{tail}"));
        } else if replay {
            self.log(format!("Clock started. Replay may run for {grace} s."));
        } else if let Some(step) = step {
            self.log(format!("Clock started. {step}"));
        } else if covering {
            self.log(format!("Clock started. {} may stay for {grace} s.", self.desk.scene.label()));
        }
    }

    /// `clock_started` with `rules.replay_grace_s` 0: nothing may cover the lifter.
    fn clock_started_no_grace(&mut self, fx: &mut Vec<Effect>) {
        self.clock_cut = true;
        self.queue.retain(|s| !covers_clock(*s));
        self.replay_due = None;
        if self.desk.replay {
            fx.push(Effect::StopReplay);
            self.desk.replay = false;
            self.set_scene(Scene::Live, fx);
            self.log("Clock started. Replay cut. Back to Live.");
            return;
        } else if self.saving {
            self.saving = false;
            if self.auto_active() && self.good_board_on_air() {
                // The good-lift leaderboard the replay would have replaced.
                self.set_scene(Scene::Live, fx);
                self.log("Clock started. Replay skipped. Back to Live.");
            } else {
                self.log("Clock started. Replay skipped.");
            }
            return;
        }
        if self.auto_active() && matches!(self.desk.scene, Scene::Flight | Scene::ComingUp | Scene::LiveBoard) {
            self.lc_drive = None;
            self.set_scene(Scene::Live, fx);
            self.log("Clock started. Back to Live.");
        }
    }

    /// Arms a new cutoff (replacing any pending one) `rules.replay_grace_s` from now.
    fn arm_cutoff(&mut self, fx: &mut Vec<Effect>) {
        self.cutoff_tokens = self.cutoff_tokens.wrapping_add(1);
        self.cutoff = Some(self.cutoff_tokens);
        self.clock_cut = false;
        fx.push(Effect::After { secs: self.rules.replay_grace_s, timer: Timer::ReplayCutoff(self.cutoff_tokens) });
    }

    /// The grace period is over: cut a playing replay, drop a saving one. A queued replay stays
    /// queued and is skipped when it falls due.
    fn cutoff_fired(&mut self, fx: &mut Vec<Effect>) {
        self.cutoff = None;
        self.clock_cut = true;
        let secs = self.rules.replay_grace_s;
        if self.desk.replay {
            fx.push(Effect::StopReplay);
            self.desk.replay = false;
            self.set_scene(Scene::Live, fx);
            self.log(format!("Replay cut. The lifter's clock has been running {secs} s. Back to Live."));
        } else if self.saving {
            self.saving = false;
            self.log(format!("Replay dropped. The lifter's clock has been running {secs} s."));
        } else if self.auto_active() && covers_clock(self.desk.scene) {
            let label = self.desk.scene.label();
            self.set_scene(Scene::Live, fx);
            self.log(format!("{label} off. The lifter's clock has been running {secs} s. Back to Live."));
        }
        if let Some(skipped) = self.trim_queue() {
            self.log(skipped);
        }
    }

    /// While a lifter's clock runs: drops the queued leaderboard and flight intro there is no
    /// time for (see the module docs). Returns the log sentence, if any was dropped.
    fn trim_queue(&mut self) -> Option<String> {
        if !self.clock_running || !self.queue.iter().any(|s| covers_clock(*s)) {
            return None;
        }
        let grace = self.rules.replay_grace_s;
        let left = if self.clock_cut { 0 } else { grace.saturating_sub(self.clock_secs) };
        let both = self.queue.contains(&Scene::LiveBoard) && self.queue.contains(&Scene::Flight);
        let (dropped, why): (Vec<Scene>, String) = if left < MIN_AIR_S {
            let why = format!("Less than {MIN_AIR_S} s left before the lifter's clock reaches {grace} s.");
            (self.queue.iter().copied().filter(|s| covers_clock(*s)).collect(), why)
        } else if both && left < self.rules.leaderboard_s.saturating_add(self.rules.flight_intro_s) {
            (vec![Scene::LiveBoard], "No time for both before the lifter's lift; the flight intro goes first.".to_string())
        } else {
            return None;
        };
        self.queue.retain(|s| !dropped.contains(s));
        let names: Vec<&str> = dropped.iter().map(|s| s.label()).collect();
        Some(format!("{} skipped. {why}", names.join(" and ")))
    }

    fn decision(&mut self, good: bool, fx: &mut Vec<Effect>) {
        let mut text = String::from(if good { "Good lift." } else { "No lift." });
        self.clock_running = false;
        self.clock_cut = false;
        self.cutoff = None;
        let board = good
            && self.auto_active()
            && self.rules.board_on_good
            && self.class_rival
            && self.desk.scene == Scene::Live
            && !self.desk.replay
            && !self.saving;
        let mut replay = "";
        if self.auto_active() && self.rules.replay {
            self.replay_tokens = self.replay_tokens.wrapping_add(1);
            self.replay_due = Some(self.replay_tokens);
            fx.push(Effect::After {
                secs: self.rules.replay_delay_s,
                timer: Timer::ReplayDue(self.replay_tokens),
            });
            replay = " Replay queued.";
        }
        if board {
            // The good-lift leaderboard (`good_board`), after the replay's timer.
            self.set_scene(Scene::LiveBoard, fx);
            self.auto_seq = Some(self.seq);
            self.good_board = Some(self.seq);
            let secs = self.rules.board_on_good_s.clamp(MIN_AIR_S, GOOD_BOARD_MAX_S);
            fx.push(Effect::After { secs, timer: Timer::SceneEnd(self.seq) });
            text.push_str(&format!(" Leaderboard on air for {secs} s."));
        }
        text.push_str(replay);
        self.log(text);
    }

    fn rule_on(&self, scene: Scene) -> bool {
        match scene {
            Scene::LiveBoard => self.rules.leaderboard,
            Scene::Flight => self.rules.flight_intro,
            Scene::ComingUp => self.rules.coming_up,
            Scene::Results => self.rules.results,
            _ => false,
        }
    }

    /// Logs `base` and, if automation may act, shows `scene` now or queues it behind a replay
    /// (or, for Flight intro and Coming up, behind a leaderboard still on air).
    fn present(&mut self, scene: Scene, base: &str, fx: &mut Vec<Effect>) {
        let mut text = base.to_string();
        if self.auto_active() && self.rule_on(scene) && self.lc_driving() {
            // A LiftingCast break timer is running: other scenes wait for its end.
            if scene != Scene::ComingUp {
                self.enqueue(scene);
                text.push_str(&format!(" {} after the break.", scene.label()));
            }
            self.log(text);
            return;
        }
        if self.auto_active() && self.rule_on(scene) {
            let busy = self.desk.replay || self.saving || self.replay_due.is_some();
            let board_up = self.desk.scene == Scene::LiveBoard;
            // At a lift change Coming up goes on air first; the flight intro follows it.
            let coming_up = self.desk.scene == Scene::ComingUp && self.auto_seq == Some(self.seq);
            if scene == Scene::Results {
                self.queue.clear();
            }
            if busy || (board_up && matches!(scene, Scene::Flight | Scene::ComingUp)) || (coming_up && scene == Scene::Flight) {
                self.enqueue(scene);
                let when = if busy {
                    "after the replay"
                } else if board_up {
                    "next"
                } else {
                    "after Coming up"
                };
                text.push_str(&format!(" {} {when}.", scene.label()));
            } else {
                text.push(' ');
                text.push_str(&self.show_auto(scene, fx));
            }
        }
        self.log(text);
    }

    /// Queues `scene` once. A newer Coming up replaces a queued Coming up or flight intro; a newer
    /// flight intro replaces a queued one and waits behind a queued Coming up.
    fn enqueue(&mut self, scene: Scene) {
        match scene {
            Scene::ComingUp => self.queue.retain(|s| !matches!(s, Scene::Flight | Scene::ComingUp)),
            Scene::Flight => self.queue.retain(|s| *s != Scene::Flight),
            _ => {}
        }
        if !self.queue.contains(&scene) {
            self.queue.push(scene);
        }
    }

    /// Puts an automated scene on air with its own end (timer or countdown). Returns the log
    /// sentence describing it. Coming up gets a countdown only when `rules.coming_up_min > 0`.
    pub(super) fn show_auto(&mut self, scene: Scene, fx: &mut Vec<Effect>) -> String {
        let minutes = self.rules.coming_up_min;
        let countdown = (scene == Scene::ComingUp && minutes > 0).then(|| minutes.saturating_mul(60));
        self.set_scene_timed(scene, countdown, fx);
        self.auto_seq = Some(self.seq);
        let timer = Timer::SceneEnd(self.seq);
        match scene {
            Scene::LiveBoard => {
                let secs = self.rules.leaderboard_s;
                fx.push(Effect::After { secs, timer });
                format!("Leaderboard on air for {secs} s.")
            }
            Scene::Flight => {
                let secs = self.rules.flight_intro_s;
                fx.push(Effect::After { secs, timer });
                format!("Flight intro on air for {secs} s.")
            }
            Scene::ComingUp if countdown.is_some() => format!("Coming up on air. {minutes} min countdown."),
            Scene::ComingUp => "Coming up on air.".to_string(),
            Scene::Results => {
                fx.push(Effect::After { secs: self.rules.results_s, timer });
                "Results on air.".to_string()
            }
            other => format!("{} on air.", other.label()),
        }
    }

    /// The scene on air has finished: show the next queued scene, or Live. Returns the log sentence.
    /// While a lifter's clock runs, queued scenes there is no time for are dropped first.
    pub(super) fn advance(&mut self, fx: &mut Vec<Effect>) -> String {
        let skipped = self.trim_queue();
        let step = if self.queue.is_empty() {
            self.set_scene(Scene::Live, fx);
            "Back to Live.".to_string()
        } else {
            let next = self.queue.remove(0);
            self.show_auto(next, fx)
        };
        match skipped {
            Some(s) => format!("{s} {step}"),
            None => step,
        }
    }

    /// The good-lift leaderboard goes off: the next queued scene follows it, unless a replay is
    /// still due or saving, then Live (the queue waits for the replay, as `present` queued it).
    /// Returns the log sentence.
    fn end_good_board(&mut self, fx: &mut Vec<Effect>) -> String {
        if self.saving || self.replay_due.is_some() {
            self.set_scene(Scene::Live, fx);
            "Back to Live.".to_string()
        } else {
            self.advance(fx)
        }
    }

    /// Shows queued scenes if Live is on air and automation may act.
    fn flush_queue(&mut self, lead: &str, fx: &mut Vec<Effect>) {
        if self.desk.scene == Scene::Live && !self.queue.is_empty() && self.auto_active() {
            let step = self.advance(fx);
            self.log(format!("{lead} {step}"));
        }
    }

    // ------------------------------------------------------------ replay

    /// Replay button: cancels a replay in progress, otherwise asks OBS to save the clip.
    pub(super) fn replay_command(&mut self, fx: &mut Vec<Effect>) {
        if self.desk.replay {
            fx.push(Effect::StopReplay);
            self.leave_replay("Replay cancelled.", fx);
        } else if self.saving {
            // Already waiting for OBS.
        } else if self.on_break() {
            self.log("Replay not started. A break is running.");
        } else {
            self.replay_due = None;
            self.saving = true;
            fx.push(Effect::SaveReplay);
            if self.clock_running && self.rules.replay_grace_s > 0 {
                self.arm_cutoff(fx);
            }
        }
    }

    /// Stops any replay activity without touching the scene (the caller sets the next scene).
    pub(super) fn cancel_replay(&mut self, fx: &mut Vec<Effect>) {
        if self.desk.replay {
            fx.push(Effect::StopReplay);
            self.desk.replay = false;
        }
        self.saving = false;
        self.replay_due = None;
    }

    /// The replay is over: queued scenes if any, else Live.
    fn leave_replay(&mut self, lead: &str, fx: &mut Vec<Effect>) {
        self.desk.replay = false;
        if let Some(step) = self.lc_after_replay(fx) {
            self.log(format!("{lead} {step}"));
            return;
        }
        let step = if self.auto_active() && !self.queue.is_empty() {
            self.advance(fx)
        } else {
            self.set_scene(Scene::Live, fx);
            "Back to Live.".to_string()
        };
        self.log(format!("{lead} {step}"));
    }

    pub(super) fn replay_saved(&mut self, fx: &mut Vec<Effect>) {
        if self.desk.panic.is_on() || !self.saving {
            return;
        }
        self.saving = false;
        self.desk.replay = true;
        self.set_scene(Scene::Replay, fx);
        self.log("Replay on air.");
    }

    pub(super) fn replay_failed(&mut self, fx: &mut Vec<Effect>) {
        if !self.saving {
            return;
        }
        self.saving = false;
        self.log("Replay did not save.");
        self.flush_queue("Replay skipped.", fx);
    }

    pub(super) fn replay_ended(&mut self, fx: &mut Vec<Effect>) {
        if self.desk.panic.is_on() || !self.desk.replay {
            return;
        }
        self.leave_replay("Replay ended.", fx);
    }

    // ------------------------------------------------------------ timers

    pub(super) fn timer(&mut self, timer: Timer, fx: &mut Vec<Effect>) {
        if self.desk.panic.is_on() {
            return;
        }
        match timer {
            Timer::ReplayDue(id) => {
                if self.replay_due != Some(id) {
                    return;
                }
                self.replay_due = None;
                // A full-screen graphic blocks the replay, except the good-lift leaderboard:
                // `replay_saved` replaces it with the replay.
                if !self.auto_active() || !self.rules.replay || self.saving || self.desk.replay {
                    return;
                }
                if self.clock_running && self.clock_cut {
                    self.log("Replay skipped. The lifter's clock is running.");
                } else if self.desk.scene.is_full_screen() && !self.good_board_on_air() {
                    self.log("Replay skipped. A full-screen graphic is on air.");
                } else {
                    self.saving = true;
                    fx.push(Effect::SaveReplay);
                }
            }
            Timer::ReplayCutoff(id) => {
                if self.cutoff == Some(id) {
                    self.cutoff_fired(fx);
                }
            }
            Timer::SceneEnd(id) => {
                if id != self.seq {
                    return;
                }
                match self.desk.scene {
                    Scene::LiveBoard if self.good_board_on_air() => {
                        let step = self.end_good_board(fx);
                        self.log(format!("Leaderboard over. {step}"));
                    }
                    Scene::LiveBoard | Scene::Flight => {
                        let label = self.desk.scene.label();
                        let step = self.advance(fx);
                        self.log(format!("{label} over. {step}"));
                    }
                    // Thanks is a scene automation puts on air: not while Auto is off or paused.
                    Scene::Results if self.auto_active() => {
                        self.set_scene(Scene::Thanks, fx);
                        self.log("Results over. Thanks on air.");
                    }
                    _ => {}
                }
            }
        }
    }
}
