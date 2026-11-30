//! Where the engine's effects go: overlay messages through the local server, a list of pending
//! engine timers, and OBS. While an OBS session runs (`obs.rs`, [`Outputs::real`]) OBS effects
//! become `sd_obs::Cmd`s; without one they go to the SIMULATED [`SimObs`].

use sd_core::{Effect, Event, Timer, contract};
use sd_model::{Lift, ObsScene, Rules, Scene};
use sd_obs::{Cmd, ReplayAsk};

use crate::obs::RealObs;

/// While lifter data is fresh, `state` is resent this often (with `event` and `replay`) so the
/// overlay's 20 s staleness timer never fires on a quiet platform (`overlay_state::resend`).
pub const STATE_RESEND_S: f64 = 5.0;

/// Seconds of buffer a replay needs beyond its look-back and delay.
pub const BUFFER_SPARE_S: u32 = 8;

/// The replay buffer OBS is asked for: `replay_len_s`, but at least the longest look-back
/// ([`replay_back_max`]) `+ replay_delay_s +` [`BUFFER_SPARE_S`], so an auto replay of any lift can
/// always reach back far enough.
pub fn replay_buffer_s(rules: &Rules) -> u32 {
    rules.replay_len_s.max(replay_back_max(rules).saturating_add(rules.replay_delay_s).saturating_add(BUFFER_SPARE_S))
}

/// The look-back of a replay of `lift`: its own value ("Per lift") when set, else `replay_back_s`.
pub fn replay_back_for(rules: &Rules, lift: Lift) -> u32 {
    let own = match lift {
        Lift::Squat => rules.replay_back_squat_s,
        Lift::Bench => rules.replay_back_bench_s,
        Lift::Dead => rules.replay_back_dead_s,
    };
    own.unwrap_or(rules.replay_back_s)
}

/// The longest look-back any lift uses.
pub fn replay_back_max(rules: &Rules) -> u32 {
    Lift::ALL.into_iter().map(|l| replay_back_for(rules, l)).max().unwrap_or(rules.replay_back_s)
}

/// Seconds of footage a replay shows: `replay_show_s` from `replay_back_s` before the lights (or
/// the Replay key press), at most the buffer; 0 is the whole buffer. Slowed down it is on screen
/// longer ([`replay_on_screen_s`]). The crate reports the real footage of each replay
/// (`Update::ReplayWindow`); this is the rules' figure.
pub fn replay_shown_s(rules: &Rules) -> u32 {
    match rules.replay_show_s {
        0 => replay_buffer_s(rules),
        s => s.min(replay_buffer_s(rules)),
    }
}

/// The speed a replay plays at, in percent: `rules.replay_speed_pct` as `sd_obs` uses it (50, 75
/// or 100; anything else 100).
pub fn replay_speed_pct(rules: &Rules) -> u32 {
    sd_obs::replay_speed(rules.replay_speed_pct)
}

/// Seconds a replay is on screen: the shown footage divided by the speed.
pub fn replay_on_screen_s(rules: &Rules) -> f64 {
    footage_on_screen_s(f64::from(replay_shown_s(rules)), rules)
}

/// Seconds `footage_s` of footage is on screen at the rules' speed.
pub fn footage_on_screen_s(footage_s: f64, rules: &Rules) -> f64 {
    footage_s * 100.0 / f64::from(replay_speed_pct(rules))
}

/// The simulated replay clip's progress.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum SimReplay {
    Idle,
    /// `SaveReplay` arrived; the clip is reported saved on the next poll.
    Saving,
    /// Playing until `ends` (Rune clock seconds).
    Playing { ends: f64 },
}

/// SIMULATED OBS. Records what real OBS would be told and answers replay requests the way OBS
/// would: saved on the next poll, ended after the on-screen time ([`replay_on_screen_s`]). While a real
/// session runs, `scene` and `mic_muted` still mirror what was asked for (the Panic dock reads
/// them) but `replay` stays idle, so it never answers.
#[derive(Clone, Debug, PartialEq)]
pub struct SimObs {
    /// The OBS program scene ("SD Live", "SD Replay", "SD Safe").
    pub scene: ObsScene,
    pub mic_muted: bool,
    pub replay: SimReplay,
}

impl SimObs {
    pub fn new() -> SimObs {
        SimObs { scene: ObsScene::Live, mic_muted: false, replay: SimReplay::Idle }
    }

    /// What the simulated OBS reports by `clock`, if anything. `on_screen_s` is
    /// [`replay_on_screen_s`].
    pub fn answer(&mut self, clock: f64, on_screen_s: f64) -> Option<Event> {
        match self.replay {
            SimReplay::Saving => {
                self.replay = SimReplay::Playing { ends: clock + on_screen_s };
                Some(Event::ReplaySaved)
            }
            SimReplay::Playing { ends } if clock >= ends => {
                self.replay = SimReplay::Idle;
                Some(Event::ReplayEnded)
            }
            _ => None,
        }
    }

    /// When the simulated OBS next has something to say. `Saving` answers on the next poll.
    pub fn next_due(&self, clock: f64) -> Option<f64> {
        match self.replay {
            SimReplay::Idle => None,
            SimReplay::Saving => Some(clock),
            SimReplay::Playing { ends } => Some(ends),
        }
    }
}

/// Everything effects reach: the overlay server (when running), the simulated OBS and the
/// engine's pending timers.
pub struct Outputs {
    /// `None` in headless runs and tests, and when the server could not start.
    pub server: Option<std::sync::Arc<sd_server::Server>>,
    /// The overlay server was already tried (it starts once).
    pub server_tried: bool,
    /// Lifter data is fresh (`Effect::LifterData`); while true `state` is resent periodically.
    pub lifter_data: bool,
    /// When `state` is next resent (Rune clock seconds).
    pub next_state_at: Option<f64>,
    /// `Effect::LifterData` changed: `dispatch` sends `state` (or `stale`) through
    /// `overlay_state::send` right after the effects.
    pub state_due: bool,
    pub obs: SimObs,
    /// The real OBS session, if one runs (`obs::connect`). `None`: effects go to [`SimObs`].
    pub real: Option<RealObs>,
    /// Engine events an effect produced at once (a replay that cannot be saved because OBS is not
    /// connected). `dispatch` feeds them back right after the effects.
    pub feedback: Vec<Event>,
    /// `Effect::After` timers: when each is due (Rune clock seconds), oldest first.
    pub timers: Vec<(f64, Timer)>,
    /// Overlays connected at the last poll (`Server::clients`); `None` without a server.
    pub clients_seen: Option<usize>,
    /// The replay wipe around the cut into and out of a replay (`wipe.rs`).
    pub wipe: crate::wipe::Wipe,
    /// When the last replay decision was made (Rune clock): the anchor of the auto replay its
    /// `Timer::ReplayDue` asks for.
    pub decision_at: Option<f64>,
    /// The anchor of a `SaveReplay` in the effects being performed (set by `dispatch`): the
    /// decision for an auto replay, the moment of the press for the Replay key.
    pub save_anchor: Option<f64>,
    /// The look-back of a `SaveReplay` in the effects being performed (set by `dispatch`): the
    /// decided lift's for an auto replay, the lift on the platform's for the Replay key.
    pub save_back: Option<u32>,
    /// Tests only: when `Some`, every overlay message is also kept here, server or not.
    #[cfg(test)]
    pub captured: Option<std::cell::RefCell<Vec<String>>>,
}

impl Outputs {
    pub fn new() -> Outputs {
        Outputs {
            server: None,
            server_tried: false,
            lifter_data: true,
            next_state_at: None,
            state_due: false,
            obs: SimObs::new(),
            real: None,
            feedback: Vec::new(),
            timers: Vec::new(),
            clients_seen: None,
            wipe: crate::wipe::Wipe::new(),
            decision_at: None,
            save_anchor: None,
            save_back: None,
            #[cfg(test)]
            captured: None,
        }
    }

    /// Sends one contract message to the overlay if the server runs. `json` is only built then.
    pub fn send(&self, json: impl FnOnce() -> String) {
        #[cfg(test)]
        if let Some(log) = &self.captured {
            let json = json();
            log.borrow_mut().push(json.clone());
            if let Some(server) = &self.server {
                server.send(json);
            }
            return;
        }
        if let Some(server) = &self.server {
            server.send(json());
        }
    }

    /// Performs the engine's effects in order. `clock` is Rune's clock now. `replay_speed_pct`
    /// ([`replay_speed_pct`]) goes to the overlay as `contract::replay` right before each
    /// `Scene(Replay)` (the pack may show a speed badge).
    ///
    /// With a real session, `Obs(Safe)` is `Cmd::Panic`: the crate's Panic lane puts SD Safe on
    /// air first and then mutes the configured mic, so the engine's `MuteVenueMic(true)` that
    /// follows it is not sent again.
    ///
    /// The replay wipe (`wipe.rs`) sees each effect first: on the way out of a replay it covers
    /// the frame and holds the scene changes back until the frame is covered.
    pub fn perform(&mut self, effects: Vec<Effect>, replay_speed_pct: u32, clock: f64) {
        let mut panic_sent = false;
        for effect in effects {
            if crate::wipe::before(self, &effect, replay_speed_pct, clock) {
                continue; // held back until the frame is covered
            }
            let panic = effect == Effect::Obs(ObsScene::Safe);
            self.apply(effect, replay_speed_pct, clock, &mut panic_sent);
            if panic {
                crate::wipe::abort(self);
            }
        }
    }

    /// Performs effects the wipe held back, in order, now that the frame is covered.
    pub fn apply_all(&mut self, effects: Vec<Effect>, replay_speed_pct: u32, clock: f64) {
        let mut panic_sent = false;
        for effect in effects {
            self.apply(effect, replay_speed_pct, clock, &mut panic_sent);
        }
    }

    fn apply(&mut self, effect: Effect, replay_speed_pct: u32, clock: f64, panic_sent: &mut bool) {
        match effect {
            Effect::Scene(scene) => {
                if scene == Scene::Replay {
                    self.send(|| contract::replay(replay_speed_pct));
                }
                self.send(|| contract::scene(scene));
            }
            Effect::Graphics(visible) => self.send(|| contract::graphics(visible)),
            Effect::Countdown(secs) => self.send(|| contract::countdown(secs)),
            // `stale` (or `state` again) goes out through `overlay_state::send`.
            Effect::LifterData(fresh) => {
                self.lifter_data = fresh;
                self.state_due = true;
                if !fresh {
                    self.next_state_at = None;
                }
            }
            Effect::Obs(scene) => {
                self.obs.scene = scene;
                let show_held = scene == ObsScene::Replay && std::mem::take(&mut self.wipe.show_held);
                if let Some(real) = &mut self.real {
                    if scene == ObsScene::Safe {
                        real.sink.send(Cmd::Panic);
                        *panic_sent = true;
                    } else if show_held {
                        // The replay prepared off air goes on air now (switch, then seek).
                        real.sink.send(Cmd::ShowReplay);
                    } else {
                        real.sink.send(Cmd::Scene(scene));
                    }
                }
            }
            Effect::MuteVenueMic(muted) => match &mut self.real {
                Some(real) => {
                    self.obs.mic_muted = muted && real.mutes_mic;
                    if !(muted && *panic_sent) {
                        real.sink.send(Cmd::MuteVenueMic(muted));
                    }
                }
                None => self.obs.mic_muted = muted,
            },
            Effect::SaveReplay => match &mut self.real {
                // The engine waits for an answer; a session that is not connected cannot
                // give one in time, so the replay fails at once.
                Some(real) if !real.connected => self.feedback.push(Event::ReplayFailed),
                Some(real) => {
                    // The crate reads its look-back once the clip is saved, so this one's goes first.
                    if let Some(back) = self.save_back
                        && real.replay_back_s != back
                    {
                        real.replay_back_s = back;
                        real.sink.send(Cmd::SetReplayBack(back));
                    }
                    // The crate works out where the anchor is in the clip from this.
                    let anchor = self.save_anchor.unwrap_or(clock);
                    let since_anchor_ms = ((clock - anchor).max(0.0) * 1000.0).round() as u32;
                    let hold = self.wipe.applies.is_some();
                    real.sink.send(Cmd::SaveReplay(ReplayAsk { since_anchor_ms, hold }));
                }
                None => self.obs.replay = SimReplay::Saving,
            },
            Effect::StopReplay => {
                self.obs.replay = SimReplay::Idle;
                if let Some(real) = &mut self.real {
                    real.sink.send(Cmd::StopReplay);
                }
            }
            Effect::After { secs, timer } => {
                if matches!(timer, Timer::ReplayDue(_)) {
                    self.decision_at = Some(clock);
                }
                self.timers.push((clock + f64::from(secs), timer));
            }
        }
    }

    /// Removes and returns the timers due by `clock`, in due order.
    pub fn due_timers(&mut self, clock: f64) -> Vec<Timer> {
        let mut due: Vec<(f64, Timer)> = Vec::new();
        self.timers.retain(|t| {
            let fire = clock >= t.0;
            if fire {
                due.push(*t);
            }
            !fire
        });
        due.sort_by(|a, b| a.0.total_cmp(&b.0));
        due.into_iter().map(|(_, t)| t).collect()
    }
}
