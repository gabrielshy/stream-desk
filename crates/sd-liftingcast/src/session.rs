//! The updates sent to the app, and the state that decides when to send them. Shared by the live
//! follower and the recording player so both produce the same stream from the same documents.
//!
//! Time is passed in as `now`: the time since the session started (wall time for the follower,
//! recording time for the player). The clock is counted from the `now` at which the platform was
//! first seen with `clockState == "started"` for the current attempt.
//!
//! A result and the next call often land in one batch (LiftingCast calls the next lifter 0.5 to
//! 0.9 s after a result). When the lifter who was on the platform then drops out of the lifter
//! list (nothing more entered in that round), the new meet state no longer shows their result, so
//! `sd_core::diff` could not see that attempt decided. In that case one extra `Update::Meet` goes
//! out first: the last state sent with that lifter's attempts as stored now, the attempt's own
//! lights and no clock, which is what LiftingCast showed between the result and the call.

use std::sync::mpsc;
use std::time::Duration;

use sd_model::{MeetState, Roster};

use crate::store::{AttemptFlags, MeetInfo, MeetView, PlatformInfo, Store};
use crate::timing::TimingRead;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Status {
    Connecting,
    /// Initial load done and the changes feed is answering.
    Live,
    /// The connection failed; retrying. `since_secs` counts from the first failure.
    Reconnecting { since_secs: u64 },
    /// Password mode: 401 or 403. The follower has stopped.
    AuthFailed,
    /// Public mode: 401 or 403 on the read-only copy. The meet may be local-only (never uploaded)
    /// or private; it may still be readable with the password. The follower has stopped.
    NotPublic,
    /// 404. The follower has stopped.
    MeetNotFound,
    /// The follower was asked to stop.
    Stopped,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Update {
    Status(Status),
    /// The view of the chosen platform changed (including the clock ticking down). `clock` is only
    /// ever a lifter's clock (a timer of 120 s or less).
    Meet(MeetState),
    /// After each full load, and whenever the list changes.
    Platforms(Vec<PlatformInfo>),
    /// After each full load, and whenever the meet document or the platform list changes.
    Info(MeetInfo),
    /// Seconds left on a running break timer (a platform timer longer than 120 s) of the chosen
    /// platform; `None` once it stops. Sent only when the value changes.
    BreakTimer(Option<u32>),
    /// The current attempt's flags, when they change (and once with the first view).
    Flags(AttemptFlags),
    /// Every lifter of the meet (all platforms and sessions; see [`Store::roster`]). Sent after
    /// each full load, then when it changes: changes are coalesced, so a roster goes out once the
    /// first unsent change is [`ROSTER_DELAY`] old (at most about one a second).
    Roster(Roster),
}

/// How long a roster change waits so that a burst of changes gives one `Update::Roster`.
pub const ROSTER_DELAY: Duration = Duration::from_secs(1);

/// (platform, current attempt, timer length) and the `now` the clock was first seen started.
type ClockSeen = (String, Option<String>, Option<u64>, Duration);

pub(crate) struct Session {
    tx: mpsc::Sender<Update>,
    pub store: Store,
    pub platform: Option<String>,
    view: Option<MeetView>,
    clock_seen: Option<ClockSeen>,
    last_meet: Option<MeetState>,
    /// (platform, current attempt id) of `last_meet`.
    last_attempt: Option<(String, String)>,
    last_platforms: Option<Vec<PlatformInfo>>,
    last_info: Option<MeetInfo>,
    last_break: Option<u32>,
    last_flags: Option<AttemptFlags>,
    last_status: Option<Status>,
    last_roster: Option<Roster>,
    /// The `now` of the first change not yet reflected in a sent roster.
    roster_dirty: Option<Duration>,
    /// Where [`TimingRead`]s go (`timing.rs`); `None` until [`Session::forward_timings`].
    timing_tx: Option<mpsc::Sender<TimingRead>>,
    last_timing: Option<TimingRead>,
}

impl Session {
    pub fn new(tx: mpsc::Sender<Update>, platform: Option<String>) -> Session {
        Session {
            tx,
            store: Store::new(),
            platform,
            view: None,
            clock_seen: None,
            last_meet: None,
            last_attempt: None,
            last_platforms: None,
            last_info: None,
            last_break: None,
            last_flags: None,
            last_status: None,
            last_roster: None,
            roster_dirty: None,
            timing_tx: None,
            last_timing: None,
        }
    }

    /// Starts sending a [`TimingRead`] after each load and batch of changes, when it differs from
    /// the last one sent. A separate channel so `Update` (matched exhaustively by the app) is
    /// unchanged.
    pub fn forward_timings(&mut self, tx: mpsc::Sender<TimingRead>) {
        self.timing_tx = Some(tx);
        self.last_timing = None;
    }

    fn send_timing(&mut self) {
        let Some(tx) = &self.timing_tx else { return };
        let read = self.store.timing_read();
        if self.last_timing.as_ref() != Some(&read) {
            let _ = tx.send(read.clone());
            self.last_timing = Some(read);
        }
    }

    fn send(&self, u: Update) {
        let _ = self.tx.send(u);
    }

    pub fn status(&mut self, s: Status) {
        if self.last_status.as_ref() != Some(&s) {
            self.last_status = Some(s.clone());
            self.send(Update::Status(s));
        }
    }

    /// After a full load into `self.store`: platforms and info are sent even if unchanged.
    pub fn loaded(&mut self, now: Duration) {
        self.meta(true);
        let roster = self.store.roster();
        self.last_roster = Some(roster.clone());
        self.roster_dirty = None;
        self.send(Update::Roster(roster));
        self.refresh(now);
        self.send_timing();
    }

    /// Forgets when the clock was seen starting (the player, when jumping backwards).
    pub fn forget_clock(&mut self) {
        self.clock_seen = None;
    }

    /// After one batch of changes was applied to `self.store`.
    pub fn changed(&mut self, now: Duration) {
        self.meta(false);
        self.roster_dirty.get_or_insert(now);
        self.flush_roster(now);
        self.refresh(now);
        self.send_timing();
    }

    /// Sends the roster once the first unsent change is [`ROSTER_DELAY`] old, if it differs from
    /// the last one sent. Called after each batch and on every tick.
    pub fn flush_roster(&mut self, now: Duration) {
        if self.roster_dirty.is_some_and(|t| now.saturating_sub(t) >= ROSTER_DELAY) {
            self.flush_roster_now();
        }
    }

    /// Sends the roster now if a change is pending and it differs from the last one sent.
    pub fn flush_roster_now(&mut self) {
        if self.roster_dirty.take().is_none() {
            return;
        }
        let roster = self.store.roster();
        if self.last_roster.as_ref() != Some(&roster) {
            self.last_roster = Some(roster.clone());
            self.send(Update::Roster(roster));
        }
    }

    pub fn set_platform(&mut self, platform: Option<String>, now: Duration) {
        if platform != self.platform {
            self.platform = platform;
            self.refresh(now);
        }
    }

    fn meta(&mut self, force: bool) {
        let list = self.store.platforms();
        if force || self.last_platforms.as_ref() != Some(&list) {
            self.last_platforms = Some(list.clone());
            self.send(Update::Platforms(list));
        }
        let info = self.store.meet_info();
        if force || self.last_info.as_ref() != Some(&info) {
            self.last_info = Some(info.clone());
            self.send(Update::Info(info));
        }
    }

    fn chosen_platform(&self) -> Option<String> {
        self.platform.clone().or_else(|| self.store.platforms().first().map(|p| p.id.clone()))
    }

    /// Recomputes the view and the clock tracking without sending anything (the player uses this
    /// while jumping through a recording).
    pub fn track(&mut self, now: Duration) {
        self.view = self.chosen_platform().and_then(|p| self.store.view(&p));
        match &self.view {
            Some(v) if v.clock_started => {
                let key = (&v.platform_id, &v.current_attempt_id, v.clock_timer_length_ms);
                let same = matches!(&self.clock_seen, Some((p, a, l, _)) if (p, a, *l) == key);
                if !same {
                    let (p, a, l) = key;
                    self.clock_seen = Some((p.clone(), a.clone(), l, now));
                }
            }
            _ => self.clock_seen = None,
        }
    }

    /// Recompute the view after a data or platform change, then send what changed.
    pub fn refresh(&mut self, now: Duration) {
        self.track(now);
        self.emit(now);
    }

    /// Any timer (lifter clock or break timer) is running, so time alone changes the output.
    pub fn clock_running(&self) -> bool {
        self.view.as_ref().is_some_and(|v| v.clock_started)
    }

    /// Sends the meet state, break timer and flags that differ from what was last sent.
    pub fn emit(&mut self, now: Duration) {
        let Some(view) = &self.view else { return };
        let since = self.clock_seen.as_ref().map(|(_, _, _, t)| now.saturating_sub(*t));
        let state = view.to_meet_state(since);
        let break_left = view.break_remaining(since);
        let flags = view.flags;
        if self.last_meet.as_ref() != Some(&state) {
            if let Some(between) = self.decided_before_call(view, &state) {
                self.send(Update::Meet(between));
            }
            self.last_meet = Some(state.clone());
            self.send(Update::Meet(state));
        }
        self.last_attempt = view.current_attempt_id.clone().map(|a| (view.platform_id.clone(), a));
        if self.last_break != break_left {
            self.last_break = break_left;
            self.send(Update::BreakTimer(break_left));
        }
        if self.last_flags != Some(flags) {
            self.last_flags = Some(flags);
            self.send(Update::Flags(flags));
        }
    }
}

impl Session {
    /// The state between a result and the next call that arrived in one batch, when the new
    /// state `next` (of `view`) no longer lists the lifter who was on the platform. See the module
    /// docs.
    fn decided_before_call(&self, view: &MeetView, next: &MeetState) -> Option<MeetState> {
        let old = self.last_meet.as_ref()?;
        let (platform, attempt) = self.last_attempt.as_ref()?;
        if *platform != view.platform_id || view.current_attempt_id.as_ref() == Some(attempt) {
            return None;
        }
        let id = old.current_id.as_deref()?;
        if next.lifters.iter().any(|l| l.id == id) {
            return None;
        }
        let slot = usize::from(old.attempt).checked_sub(1).filter(|i| *i < 3)?;
        if old.current()?.attempts.of(old.lift)[slot].result.is_some() {
            return None;
        }
        let (lifter, lights) = self.store.decided_attempt(attempt)?;
        if lifter.id != id || lifter.attempts.of(old.lift)[slot].result.is_none() {
            return None;
        }
        let mut between = old.clone();
        between.clock = None;
        between.lights = lights;
        // The cards come with the lights, from the attempt's own decisions.
        between.calls = lights.and(lifter.attempts.of(old.lift)[slot].calls);
        if let Some(l) = between.lifters.iter_mut().find(|l| l.id == id) {
            *l = lifter;
        }
        Some(between)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn rosters(rx: &mpsc::Receiver<Update>) -> Vec<Roster> {
        rx.try_iter().filter_map(|u| if let Update::Roster(r) = u { Some(r) } else { None }).collect()
    }

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    #[test]
    fn roster_after_load_then_one_per_burst() {
        let (tx, rx) = mpsc::channel();
        let mut s = Session::new(tx, None);
        s.store.apply(&json!({"_id": "l1", "name": "A", "lot": 1}));
        s.loaded(ms(0));
        let first = rosters(&rx);
        assert_eq!(first.len(), 1, "sent after the load");
        assert_eq!(first[0].entrants.len(), 1);

        // A burst inside one second: nothing yet.
        for (i, t) in [100, 400, 900].into_iter().enumerate() {
            s.store.apply(&json!({"_id": format!("l{}", i + 2), "name": "B", "lot": 2}));
            s.changed(ms(t));
        }
        assert!(rosters(&rx).is_empty());
        // One second after the first unsent change: one roster with all of the burst.
        s.flush_roster(ms(1099));
        assert!(rosters(&rx).is_empty());
        s.flush_roster(ms(1100));
        let sent = rosters(&rx);
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0].entrants.len(), 4);
        s.flush_roster(ms(5000));
        assert!(rosters(&rx).is_empty(), "nothing pending");

        // A change that does not touch the roster (a referee) sends nothing.
        s.store.apply(&json!({"_id": "rleft-p1", "platformId": "p1", "position": "left", "decision": "good"}));
        s.changed(ms(6000));
        s.flush_roster(ms(8000));
        assert!(rosters(&rx).is_empty());

        // A change seen by a batch that is itself a second later goes out with that batch.
        s.store.apply(&json!({"_id": "l1", "name": "A2", "lot": 1}));
        s.changed(ms(9000));
        s.store.apply(&json!({"_id": "l1", "name": "A3", "lot": 1}));
        s.changed(ms(10_000));
        let sent = rosters(&rx);
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0].entrants[0].name, "A3");
    }

    fn meets(rx: &mpsc::Receiver<Update>) -> Vec<MeetState> {
        rx.try_iter().filter_map(|u| if let Update::Meet(m) = u { Some(m) } else { None }).collect()
    }

    #[test]
    fn result_and_next_call_in_one_batch_send_the_decided_state_first() {
        let (tx, rx) = mpsc::channel();
        let mut s = Session::new(tx, Some("p1".into()));
        for d in [
            json!({"_id": "p1", "name": "1", "currentAttemptId": "a2s-l1", "clockState": "initial", "clockTimerLength": 60000}),
            json!({"_id": "l1", "name": "A", "platformId": "p1", "session": 1, "flight": "A", "lot": 1}),
            json!({"_id": "l2", "name": "B", "platformId": "p1", "session": 1, "flight": "A", "lot": 2}),
            json!({"_id": "a1s-l1", "lifterId": "l1", "liftName": "squat", "attemptNumber": "1", "weight": 100, "result": "good"}),
            json!({"_id": "a2s-l1", "lifterId": "l1", "liftName": "squat", "attemptNumber": "2", "weight": 110}),
            json!({"_id": "a1s-l2", "lifterId": "l2", "liftName": "squat", "attemptNumber": "1", "weight": 100, "result": "good"}),
            json!({"_id": "a2s-l2", "lifterId": "l2", "liftName": "squat", "attemptNumber": "2", "weight": 115}),
        ] {
            s.store.apply(&d);
        }
        s.loaded(ms(0));
        let first = meets(&rx);
        assert_eq!(first.last().and_then(|m| m.current_id.as_deref()), Some("l1"));
        // One batch: l1's result (with its lights) and the call of l2. l1 has no third attempt
        // entered, so the new state no longer lists l1.
        s.store.apply(&json!({"_id": "a2s-l1", "lifterId": "l1", "liftName": "squat", "attemptNumber": "2", "weight": 110, "result": "bad",
            "decisions": {"left": {"decision": "bad", "cards": {"red": true, "blue": false, "yellow": false}},
                          "head": {"decision": "bad", "cards": {"red": false, "blue": true, "yellow": true}},
                          "right": {"decision": "good", "cards": {"red": false, "blue": false, "yellow": false}}}}));
        s.store.apply(&json!({"_id": "p1", "name": "1", "currentAttemptId": "a2s-l2", "clockState": "initial", "clockTimerLength": 60000}));
        s.changed(ms(1000));
        let sent = meets(&rx);
        assert_eq!(sent.len(), 2, "{sent:#?}");
        let (between, called) = (&sent[0], &sent[1]);
        assert_eq!(between.current_id.as_deref(), Some("l1"));
        assert_eq!(between.lights, Some([sd_model::Verdict::Bad, sd_model::Verdict::Bad, sd_model::Verdict::Good]));
        assert_eq!(between.current().map(|l| l.attempts.squat[1].result), Some(Some(sd_model::Verdict::Bad)));
        // The decided attempt's cards come with its lights, though l2 is already called.
        let cards = between.calls.map(|c| c.map(|c| (c.cards.red, c.cards.blue, c.cards.yellow)));
        assert_eq!(cards, Some([(true, false, false), (false, true, true), (false, false, false)]));
        assert_eq!(called.calls, None);
        assert_eq!(called.current_id.as_deref(), Some("l2"));
        assert!(!called.lifters.iter().any(|l| l.id == "l1"));
        let events: Vec<_> = [sd_core::diff(first.last(), between), sd_core::diff(Some(between), called)].concat();
        let decisions = events.iter().filter(|e| matches!(e, sd_core::MeetEvent::Decision { .. })).count();
        assert_eq!(decisions, 1, "{events:?}");
        assert!(events.contains(&sd_core::MeetEvent::Decision { good: false }));

        // A call with no result first sends only the new state.
        s.store.apply(&json!({"_id": "p1", "name": "1", "currentAttemptId": "a2s-l1", "clockState": "initial", "clockTimerLength": 60000}));
        s.changed(ms(2000));
        assert_eq!(meets(&rx).len(), 1);
    }
}
