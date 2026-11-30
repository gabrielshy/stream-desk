//! Plays a recording (see [`crate::recording`]) through the same store, mapping and update logic
//! as the live follower, so the app can rehearse on real data.
//!
//! There is no thread: each `try_recv`/`drain` advances the recording to "now" (wall time since
//! start, times `speed`, plus any jump), applying each group of changes recorded at the same time
//! (one `_changes` response) as one batch, exactly as the follower applies one response, and then
//! ticks the clock. Updates are queued in order and handed out without blocking. The clock is
//! counted in recording time, so it runs `speed` times faster too.

use std::cell::RefCell;
use std::io;
use std::path::Path;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use crate::recording::{self, Event, Recording};
use crate::session::{Session, Status, Update};
use crate::store::Store;
use crate::timing::TimingRead;

/// Opens a recording. `platform` is a platform id (`None` follows the first platform by name, like
/// the follower); `speed` 1.0 is real time (values that are not positive and finite count as 1.0).
/// The first snapshot is applied at once, so `Connecting`, `Platforms`, `Info`, `Meet`, ... and
/// `Live` are queued before this returns.
pub fn open(path: impl AsRef<Path>, platform: Option<String>, speed: f64) -> io::Result<Player> {
    Ok(Player::new(recording::read(path)?, platform, speed))
}

/// A recording being played. Not `Sync` (it is driven from one thread, like the app's poll).
pub struct Player {
    inner: RefCell<Inner>,
}

impl std::fmt::Debug for Player {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Player").finish_non_exhaustive()
    }
}

struct Inner {
    rec: Recording,
    session: Session,
    rx: mpsc::Receiver<Update>,
    timings: mpsc::Receiver<TimingRead>,
    /// Index of the next event to apply.
    next: usize,
    /// Recording time at `wall`.
    base_t: f64,
    wall: Instant,
    speed: f64,
}

impl Player {
    /// Plays an already-read recording.
    pub fn new(rec: Recording, platform: Option<String>, speed: f64) -> Player {
        let (tx, rx) = mpsc::channel();
        let (timing_tx, timings) = mpsc::channel();
        let speed = if speed.is_finite() && speed > 0.0 { speed } else { 1.0 };
        let mut session = Session::new(tx, platform);
        session.forward_timings(timing_tx);
        let mut inner = Inner { rec, session, rx, timings, next: 0, base_t: 0.0, wall: Instant::now(), speed };
        inner.session.status(Status::Connecting);
        inner.play_until(0.0);
        inner.session.status(Status::Live);
        Player { inner: RefCell::new(inner) }
    }

    /// Next pending update, without blocking.
    pub fn try_recv(&self) -> Option<Update> {
        let mut i = self.inner.borrow_mut();
        i.advance();
        i.rx.try_recv().ok()
    }

    /// All pending updates, without blocking.
    pub fn drain(&self) -> Vec<Update> {
        let mut i = self.inner.borrow_mut();
        i.advance();
        i.rx.try_iter().collect()
    }

    /// All pending [`TimingRead`]s (see `timing.rs`), without advancing: call right after
    /// [`Player::drain`], which advances the recording.
    pub fn drain_timings(&self) -> Vec<TimingRead> {
        self.inner.borrow().timings.try_iter().collect()
    }

    /// The recorded meet's LiftingCast id (from its first snapshot); empty when it has none.
    pub fn meet_id(&self) -> String {
        self.inner.borrow().rec.meet.clone()
    }

    /// Follow another platform; a `Meet` update for it follows at once.
    pub fn set_platform(&self, platform_id: impl Into<String>) {
        let mut i = self.inner.borrow_mut();
        i.advance();
        let now = dur(i.now_t());
        i.session.set_platform(Some(platform_id.into()), now);
    }

    /// Always fresh: a recording has no connection that can go quiet.
    pub fn data_age(&self) -> Option<Duration> {
        Some(Duration::ZERO)
    }

    /// Jumps to `offset` from the start of the recording (forwards or backwards) and plays on from
    /// there. Only the resulting state is queued, not every step in between. The clock, if running
    /// at `offset`, counts from when it started in the recording (backward jumps replay from the
    /// last snapshot before `offset`).
    pub fn jump_to(&self, offset: Duration) {
        self.inner.borrow_mut().jump_to(offset.as_secs_f64());
    }

    /// Current position in recording time.
    pub fn position(&self) -> Duration {
        dur(self.inner.borrow().now_t())
    }

    /// Time of the last recorded event.
    pub fn duration(&self) -> Duration {
        dur(self.inner.borrow().rec.duration())
    }

    /// True once every event has been played.
    pub fn finished(&self) -> bool {
        let mut i = self.inner.borrow_mut();
        i.advance();
        i.next >= i.rec.events.len()
    }
}

fn dur(t: f64) -> Duration {
    Duration::try_from_secs_f64(t.max(0.0)).unwrap_or(Duration::MAX)
}

impl Inner {
    fn now_t(&self) -> f64 {
        self.base_t + self.wall.elapsed().as_secs_f64() * self.speed
    }

    fn advance(&mut self) {
        let t = self.now_t();
        self.play_until(t);
        if self.session.clock_running() {
            self.session.emit(dur(t));
        }
        self.session.flush_roster(dur(t));
    }

    /// Applies every event up to `t`, one same-time group at a time, sending updates after each.
    fn play_until(&mut self, t: f64) {
        while let Some(group_t) = self.rec.events.get(self.next).map(|e| e.0).filter(|gt| *gt <= t) {
            let (snapshot, changed, _) = self.apply_group(group_t);
            if snapshot {
                self.session.loaded(dur(group_t));
            } else if changed {
                self.session.changed(dur(group_t));
            }
        }
    }

    /// Applies the events recorded at `group_t`: (had a snapshot, store changed, touched a platform).
    fn apply_group(&mut self, group_t: f64) -> (bool, bool, bool) {
        let (mut snapshot, mut changed, mut platform) = (false, false, false);
        while let Some((t, event)) = self.rec.events.get(self.next) {
            if *t != group_t {
                break;
            }
            match event {
                Event::Snapshot(docs) => {
                    let mut store = Store::new();
                    for d in docs {
                        store.apply(d);
                    }
                    self.session.store = store;
                    snapshot = true;
                }
                Event::Change(row) => {
                    let c = self.session.store.apply_change(row);
                    changed |= c;
                    platform |= c && row.get("id").and_then(|v| v.as_str()).is_some_and(|id| id.starts_with('p'));
                }
            }
            self.next += 1;
        }
        (snapshot, changed, platform)
    }

    fn jump_to(&mut self, target: f64) {
        let target = target.max(0.0);
        if target < self.now_t() {
            // Back to the last snapshot at or before the target (the first one if none is).
            let start = self.rec.events.iter().rposition(|(t, e)| *t <= target && matches!(e, Event::Snapshot(_)));
            self.next = start.unwrap_or(0);
            self.session.store = Store::new();
            self.session.forget_clock();
        }
        // Apply silently, only tracking when the clock started (it depends on platform documents).
        while let Some(group_t) = self.rec.events.get(self.next).map(|e| e.0).filter(|gt| *gt <= target) {
            let (snapshot, _, platform) = self.apply_group(group_t);
            if snapshot || platform {
                self.session.track(dur(group_t));
            }
        }
        self.base_t = target;
        self.wall = Instant::now();
        self.session.changed(dur(target));
        // A jump queues its end state at once, roster included.
        self.session.flush_roster_now();
    }
}
