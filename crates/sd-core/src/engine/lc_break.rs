//! LiftingCast's own break timer (`Event::BreakTimer`).
//!
//! Scorers run breaks with LiftingCast's platform clock set to a long timer (10 and 15 minutes
//! were seen), and start it 23 to 78 s after the lift changed, when the automation's own Coming
//! up is usually on air already. The rule (`rules.break_timer`):
//! * When the timer starts (first `Some` after `None`) with 120 s or more left and Automation
//!   active (Auto on, not paused, no Panic, no Break running), and the scene on air is Live or a
//!   scene Automation put there (Coming up, Leaderboard, Flight intro, Results; not one the
//!   operator picked by hand, and never Break, Starting soon or Thanks): any pending replay is
//!   dropped, queued scenes other than a flight intro are dropped, and Coming up goes on air (or
//!   stays, if Automation's Coming up is on air) with a countdown of the seconds left. Log:
//!   "LiftingCast break timer started, 10 min. Coming up on air." (or "... Coming up shows the
//!   countdown." when it was on air already).
//! * During a replay it waits: when the replay ends (or is cancelled) and the timer still runs,
//!   Coming up takes over as above. A clock start, a lifter called or the timer stopping first
//!   ends the wait. Log: "LiftingCast break timer started, 10 min. Coming up after the replay."
//! * Otherwise nothing changes on air and one line is logged:
//!   "LiftingCast break timer started, 10 min."
//! * While that Coming up is on air and no other scene was put on air since, each new value
//!   becomes the countdown (`Effect::Countdown(Some(secs))`, only when it changes) and
//!   `Event::Second` leaves the countdown alone. Automated scenes that would show meanwhile
//!   (leaderboard, flight intro, results) wait in the queue; another Coming up is not shown again.
//! * The timer stopping (`None`) hides the countdown and keeps Coming up on air. The next lifter
//!   being called ends it (the queued scenes, else Live); a clock start ends it as any Coming up
//!   ends (see `meet`).
//! * Any other scene change (a manual scene, which also pauses Auto as usual; Panic; a Break; an
//!   automated scene) or an operator timer command releases it: later values change nothing.

use sd_model::Scene;

use super::{span, Effect, Engine, TIMER_MAX_S};

/// The shortest LiftingCast timer treated as a break.
pub const LC_BREAK_MIN_S: u32 = 120;

impl Engine {
    /// The Coming up on air was put there by a LiftingCast break timer and nothing replaced it.
    pub(super) fn lc_driving(&self) -> bool {
        self.lc_drive == Some(self.seq)
            && self.desk.scene == Scene::ComingUp
            && self.auto_active()
    }

    /// The scene on air lets a break timer put Coming up on air: Live, or a scene Automation put
    /// there.
    fn lc_may_take_over(&self) -> bool {
        let automation = self.auto_seq == Some(self.seq)
            && matches!(self.desk.scene, Scene::ComingUp | Scene::LiveBoard | Scene::Flight | Scene::Results);
        self.desk.scene == Scene::Live || automation
    }

    pub(super) fn break_timer(&mut self, secs: Option<u32>, fx: &mut Vec<Effect>) {
        let started = secs.is_some() && !self.lc_timer;
        self.lc_timer = secs.is_some();
        self.lc_left = secs.map(|s| s.min(TIMER_MAX_S));
        match secs {
            None => {
                self.lc_wait = false;
                if self.lc_driving() {
                    if self.desk.timer_left.take().is_some() {
                        fx.push(Effect::Countdown(None));
                    }
                    self.log("LiftingCast break timer stopped. Coming up stays until the next lifter is called.");
                }
            }
            Some(left) if started => {
                let length = span(left);
                let act = self.rules.break_timer && self.auto_active() && left >= LC_BREAK_MIN_S;
                if act && self.desk.replay {
                    self.lc_wait = true;
                    self.log(format!("LiftingCast break timer started, {length}. Coming up after the replay."));
                } else if act && self.lc_may_take_over() {
                    let step = self.lc_take_over(left, fx);
                    self.log(format!("LiftingCast break timer started, {length}. {step}"));
                } else {
                    self.log(format!("LiftingCast break timer started, {length}."));
                }
            }
            Some(left) => {
                let left = left.min(TIMER_MAX_S);
                if self.lc_driving() && self.desk.timer_left != Some(left) {
                    self.desk.timer_left = Some(left);
                    fx.push(Effect::Countdown(Some(left)));
                }
            }
        }
    }

    /// Puts (or keeps) Coming up on air with `left` seconds following the break timer. Returns
    /// the log sentence.
    fn lc_take_over(&mut self, left: u32, fx: &mut Vec<Effect>) -> &'static str {
        self.cancel_replay(fx);
        self.queue.retain(|s| *s == Scene::Flight);
        let left = left.min(TIMER_MAX_S);
        let kept = self.desk.scene == Scene::ComingUp;
        if kept {
            self.desk.timer_left = Some(left);
            fx.push(Effect::Countdown(Some(left)));
        } else {
            self.set_scene_timed(Scene::ComingUp, Some(left), fx);
            self.auto_seq = Some(self.seq);
        }
        self.lc_drive = Some(self.seq);
        if kept { "Coming up shows the countdown." } else { "Coming up on air." }
    }

    /// A replay ended while a break timer that started during it still runs: Coming up takes
    /// over. Returns the log sentence, `None` when it does not.
    pub(super) fn lc_after_replay(&mut self, fx: &mut Vec<Effect>) -> Option<String> {
        if !std::mem::take(&mut self.lc_wait) || !self.lc_timer || !self.auto_active() {
            return None;
        }
        let left = self.lc_left?;
        Some(format!("LiftingCast break timer running. {}", self.lc_take_over(left, fx)))
    }
}
