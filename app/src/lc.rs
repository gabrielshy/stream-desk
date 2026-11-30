//! The LiftingCast session behind the Meet setup tab.
//!
//! [`connect`] starts `sd_liftingcast::connect` on its own thread; [`poll`] (from
//! `dispatch::poll`) drains it, or the recording being played (`lc_play.rs`), without blocking
//! and hands each `Update` to [`handle_update`], then feeds the data age to [`check_age`]. Both
//! are plain functions on `App` taking values, so tests drive them without a network. The first
//! `Update::Meet` ends the demo meet if it is on and replaces its lifters; every `Update::Meet`
//! goes through `dispatch::meet_changed`, the simulator's own path. `Update::Roster` is kept for
//! the standings and the flight (`overlay_state::on_roster`) and `Update::BreakTimer` goes to the
//! engine as `Event::BreakTimer`. When the session ends the real meet is cleared: no meet is shown.
//!
//! Connect reads the "Meet link or ID" field (`lc_link::meet_id_from`) and, with no password,
//! reads LiftingCast's public read-only copy of the meet: nothing is stored but the meet ID. A
//! meet that is not public can be read with its password ("This meet is not public" on Meet
//! setup). That password sits in a secure `TextEdit`; after the session first reports Live it is
//! saved in Windows Credential Manager (`persist.rs`), never in the settings file; a failed login
//! stores nothing. It is never logged and `Lc` has no `Debug`. Disconnect wipes it from state
//! unless it is saved for this meet.

use std::time::Duration;

use rune::TextEdit;
use sd_core::{Effect, Event};
use sd_liftingcast::{AttemptFlags, Config, Follower, MeetInfo, PlatformInfo, Status, Update};
use sd_model::Link;

use crate::dispatch::{clear_meet, dispatch, meet_changed};
use crate::lc_link::{NOT_A_MEET, meet_id_from};
use crate::lc_meets::Meets;
use crate::lc_play::Rec;
use crate::state::App;

/// The CouchDB heartbeat asked for. Every heartbeat refreshes the data age, so it must be well
/// under the shortest `stale_s` the Automation tab allows ([`STALE_MIN_S`]) or a quiet but
/// healthy feed would read as lost. The crate's default is 30 s.
pub const HEARTBEAT: Duration = Duration::from_secs(5);
/// The shortest "no data" limit the Automation tab offers (twice the heartbeat).
pub const STALE_MIN_S: u32 = 10;

/// The status line for [`Phase::NotPublic`].
pub const NOT_PUBLIC: &str = "This meet is not public. Ask the meet director to upload it to the cloud, or enter its password below.";

/// Where the session is, as the status line and the LiftingCast light show it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    /// No session: no meet, or the demo meet if it is on.
    Idle,
    /// Connect was pressed with an empty field.
    NeedId,
    /// Connect was pressed with text that holds no meet ID.
    BadLink,
    Connecting,
    Live,
    Reconnecting,
    AuthFailed,
    /// Public mode: the meet has no public copy (or it is private).
    NotPublic,
    MeetNotFound,
    Stopped,
}

pub struct Lc {
    /// "Meet link or ID": a pasted link or the bare ID.
    pub meet_id: TextEdit,
    /// Masked; saved only in Credential Manager (see the module notes). Empty: public mode.
    pub password: TextEdit,
    /// The "This meet is not public" disclosure is open (it opens by itself on `NotPublic`).
    pub password_open: bool,
    /// `Some` while a session runs. Dropping it stops the reader thread.
    pub follower: Option<Follower>,
    pub phase: Phase,
    /// From the latest `Update::Platforms` (or `Update::Info`).
    pub platforms: Vec<PlatformInfo>,
    /// The platform followed (`PlatformInfo::id`).
    pub platform: Option<String>,
    /// The first `Update::Meet` arrived: the real (or recorded) meet is shown.
    pub live_meet: bool,
    /// Whole seconds since LiftingCast last answered, as of the last poll.
    pub age: Option<u32>,
    /// `Event::DataLost` was dispatched and `Event::DataBack` has not followed.
    pub data_lost: bool,
    /// The latest `Update::Info`: the meet's name, units and platforms.
    pub info: Option<MeetInfo>,
    /// LiftingCast's own long timer (a break), seconds left. Never a lifter's clock.
    pub break_timer: Option<u32>,
    /// The current attempt's flags.
    pub flags: AttemptFlags,
    /// The session's meet ID (and platform) are saved; `false` for `STREAM_DESK_MEET`.
    pub remember: bool,
    /// A platform name (or id) to follow once the platforms are known (`STREAM_DESK_PLATFORM`).
    pub wanted_platform: Option<String>,
    /// "Play a recorded meet" (`lc_play.rs`).
    pub rec: Rec,
    /// "Public meets today" (`lc_meets.rs`).
    pub meets: Meets,
}

impl Lc {
    pub fn new() -> Lc {
        Lc {
            meet_id: TextEdit::new(""),
            password: TextEdit::new("").secure(),
            password_open: false,
            follower: None,
            phase: Phase::Idle,
            platforms: Vec::new(),
            platform: None,
            live_meet: false,
            age: None,
            data_lost: false,
            info: None,
            break_timer: None,
            flags: AttemptFlags::default(),
            remember: true,
            wanted_platform: None,
            rec: Rec::new(),
            meets: Meets::new(),
        }
    }

    /// A live session is running (the button reads Disconnect). A recording is not one.
    pub fn running(&self) -> bool {
        self.follower.is_some() || (!self.rec.playing() && matches!(self.phase, Phase::Connecting | Phase::Live | Phase::Reconnecting))
    }

    /// The platform's name for the picker, if one is chosen.
    pub fn platform_name(&self) -> Option<&str> {
        let id = self.platform.as_deref()?;
        self.platforms.iter().find(|p| p.id == id).map(|p| if p.name.is_empty() { p.id.as_str() } else { p.name.as_str() })
    }

    /// The meet's name from LiftingCast, once known and not empty.
    pub fn meet_name(&self) -> Option<&str> {
        self.info.as_ref().map(|i| i.name.trim()).filter(|n| !n.is_empty())
    }

    /// "lb" when the meet's units are pounds, else "kg".
    pub fn unit(&self) -> &'static str {
        match self.info.as_ref().map(|i| i.units.trim().to_ascii_lowercase()) {
            Some(u) if u == "lb" || u == "lbs" => "lb",
            _ => "kg",
        }
    }

    /// No data for at least `stale_s`.
    fn late(&self, stale_s: u32) -> bool {
        self.age.is_some_and(|a| a >= stale_s)
    }

    /// The LiftingCast light while a session (or a recording) exists: colour and a short state.
    /// `None` when idle (the status strip then shows the simulator's light).
    pub fn light(&self, stale_s: u32) -> Option<(Link, String)> {
        if self.rec.playing() {
            return Some((Link::Warn, "Recorded meet".into()));
        }
        let no_data = |a: Option<u32>| format!("No data for {} s", a.unwrap_or(0));
        Some(match self.phase {
            Phase::Idle | Phase::NeedId | Phase::BadLink => return None,
            Phase::Connecting => (Link::Warn, "Connecting".into()),
            Phase::Live if self.data_lost || self.late(stale_s) => (Link::Down, no_data(self.age)),
            Phase::Live => (Link::Ok, "Connected".into()),
            Phase::Reconnecting if self.late(stale_s) => (Link::Down, no_data(self.age)),
            Phase::Reconnecting => (Link::Warn, "Reconnecting".into()),
            Phase::AuthFailed => (Link::Down, "Login failed".into()),
            Phase::NotPublic => (Link::Down, "Not public".into()),
            Phase::MeetNotFound => (Link::Down, "Meet not found".into()),
            Phase::Stopped => (Link::Down, "Stopped".into()),
        })
    }
}

/// The Meet setup tab's status line: light colour and sentence.
pub fn status_line(app: &App) -> (Link, String) {
    let lc = &app.lc;
    let stale_s = app.engine.rules.stale_s;
    let age = lc.age.unwrap_or(0);
    if lc.rec.playing() {
        return (Link::Unknown, "Not connected. A recorded meet is playing.".into());
    }
    match lc.phase {
        Phase::Idle if app.demo.is_some() => (Link::Unknown, "Not connected. The simulated meet is running.".into()),
        Phase::Idle => (Link::Unknown, "Not connected.".into()),
        Phase::NeedId => (Link::Down, "Enter the meet link or ID first.".into()),
        Phase::BadLink => (Link::Down, NOT_A_MEET.into()),
        Phase::Connecting => (Link::Warn, "Connecting".into()),
        Phase::Live if lc.data_lost || lc.late(stale_s) => (Link::Down, format!("Connected, but no data for {age} s")),
        Phase::Live => match (lc.live_meet, app.meet.as_ref().and_then(sd_model::MeetState::current)) {
            (true, Some(l)) => (Link::Ok, format!("Connected. On the platform: {}.", l.name)),
            (true, None) => (Link::Ok, "Connected. Nobody on the platform yet.".into()),
            (false, _) => (Link::Ok, "Connected. Waiting for the platform's data.".into()),
        },
        Phase::Reconnecting if lc.late(stale_s) => (Link::Down, format!("Reconnecting. No data for {age} s")),
        Phase::Reconnecting => (Link::Warn, "Reconnecting".into()),
        Phase::AuthFailed => (Link::Down, "Wrong meet ID or password".into()),
        Phase::NotPublic => (Link::Down, NOT_PUBLIC.into()),
        Phase::MeetNotFound => (Link::Down, "No meet with this ID".into()),
        Phase::Stopped => (Link::Down, "The connection stopped. Press Connect to try again.".into()),
    }
}

/// Stops a reader thread without waiting for it on the UI thread (`Follower`'s drop joins).
fn release(follower: Follower) {
    // If the thread cannot be spawned the closure, and the follower, drop here instead.
    let _ = std::thread::Builder::new().name("sd-liftingcast-stop".into()).spawn(move || drop(follower));
}

/// Connect: starts following the meet in the link field. Does nothing while a session runs.
pub fn connect(app: &mut App, clock: f64) {
    connect_with(app, clock, |config| Some(sd_liftingcast::connect(config)));
}

/// [`connect`] with the reader's start passed in: tests pass one that starts nothing (and may
/// look at the `Config` it gets), so no connection is opened and updates are fed to
/// [`handle_update`] instead. A password in the field reads the main database with it; an
/// empty one reads the public read-only copy with no credentials.
pub fn connect_with(app: &mut App, clock: f64, start: impl FnOnce(Config) -> Option<Follower>) {
    if app.lc.follower.is_some() {
        return;
    }
    let text = app.lc.meet_id.text.clone();
    let Some(meet_id) = meet_id_from(&text) else {
        app.lc.phase = if text.trim().is_empty() { Phase::NeedId } else { Phase::BadLink };
        return;
    };
    let password = app.lc.password.text.clone();
    let config = if password.is_empty() { Config::public(meet_id.clone()) } else { Config::with_password(meet_id.clone(), password) };
    begin(app, config, true, clock, start);
}

/// `STREAM_DESK_MEET` (a link or ID) at start: connects to it in public mode without saving it;
/// `STREAM_DESK_PLATFORM` names the platform to follow. Nothing happens when it is unset.
pub fn connect_from_env(app: &mut App, clock: f64) {
    let Ok(text) = std::env::var("STREAM_DESK_MEET") else { return };
    let Some(meet_id) = meet_id_from(&text) else {
        app.say(format!("STREAM_DESK_MEET is set but holds no meet link or ID: {}", text.trim()));
        return;
    };
    let platform = std::env::var("STREAM_DESK_PLATFORM").ok().map(|p| p.trim().to_string()).filter(|p| !p.is_empty());
    let on = platform.as_deref().map_or(String::new(), |p| format!(", platform {p}"));
    app.say(format!("STREAM_DESK_MEET is set: connecting to LiftingCast meet {meet_id}{on} (public, not saved)."));
    app.lc.wanted_platform = platform;
    begin(app, Config::public(meet_id), false, clock, |config| Some(sd_liftingcast::connect(config)));
}

/// Starts a live session on `config`: a recording that plays stops first. `remember` saves the
/// meet ID (and a password, in password mode) once the session reports Live.
fn begin(app: &mut App, mut config: Config, remember: bool, clock: f64, start: impl FnOnce(Config) -> Option<Follower>) {
    if app.lc.rec.playing() {
        crate::lc_play::stop(app, clock);
    }
    let meet_id = config.meet_id.clone();
    if app.lc.meet_id.text.trim() != meet_id {
        // The field shows the ID that is followed (a pasted link is reduced to it).
        app.lc.meet_id.replace_text(&meet_id);
    }
    let public = config.is_public();
    config.heartbeat = HEARTBEAT;
    config.platform_id = app.lc.platform.clone();
    app.lc.follower = start(config);
    app.lc.remember = remember;
    if remember {
        crate::persist::lc_trying(app, &meet_id, public);
    } else {
        crate::persist::lc_failed(app);
    }
    app.lc.phase = Phase::Connecting;
    app.lc.age = None;
    // The meet's timestamp log for Attempt opens (and continues, after a restart).
    crate::timings::open(app, &meet_id, false);
    if public {
        app.say(format!("Connecting to LiftingCast meet {meet_id}. Reading its public copy, no password."));
    } else {
        app.say(format!("Connecting to LiftingCast meet {meet_id} with its password."));
    }
}

/// Ends the session (live or recorded): stops the reader and clears the real meet, if one was
/// shown (no meet is shown then; the demo stays off). Keeps `phase` (a failure stays on screen)
/// and the typed fields.
pub(crate) fn end_session(app: &mut App, clock: f64) {
    if let Some(f) = app.lc.follower.take() {
        release(f);
    }
    app.lc.rec.player = None;
    crate::timings::close_rehearsal(app);
    app.lc.age = None;
    app.lc.info = None;
    app.lc.break_timer = None;
    app.lc.flags = AttemptFlags::default();
    if let Some(r) = app.demo.as_mut().and_then(|d| d.rehearsal.as_mut()) {
        // The rehearsal goes on with its own roster; the live meet it would return to is gone.
        r.real_roster = sd_model::Roster::default();
        r.real_meet = None;
        app.lc.live_meet = false;
    }
    if !crate::rehearsal::running(app) {
        app.feed.roster = None;
    }
    if app.lc.live_meet {
        app.lc.live_meet = false;
        clear_meet(app);
        app.say("The LiftingCast meet is no longer shown. No meet connected.");
    }
    if app.lc.data_lost {
        // Lifter data counts as fresh again for the next meet; with none shown nothing is sent.
        app.lc.data_lost = false;
        app.out.perform(vec![Effect::LifterData(true)], crate::effects::replay_speed_pct(&app.engine.rules), clock);
        app.out.state_due = false;
    }
    // A demo meet that ran while Connect was tried keeps its light.
    app.status.liftingcast = if app.demo.is_some() { Link::Warn } else { Link::Unknown };
    app.status.stale_secs = None;
}

/// Disconnect: ends the session, forgets the platforms and wipes the password from state,
/// unless it is saved for this meet (the field then stays filled for the next Connect).
pub fn disconnect(app: &mut App, clock: f64) {
    end_session(app, clock);
    crate::persist::lc_failed(app);
    app.lc.phase = Phase::Idle;
    app.lc.platforms.clear();
    app.lc.platform = None;
    app.lc.remember = true;
    app.lc.wanted_platform = None;
    if !crate::persist::lc_password_saved(app) {
        // `clear` wipes the secure buffer; assigning `text` would not.
        app.lc.password.clear();
    }
    app.say("LiftingCast disconnected.");
}

/// Platform picker: follow another platform.
pub fn pick_platform(app: &mut App, id: &str) {
    if app.lc.platform.as_deref() == Some(id) {
        return;
    }
    app.lc.platform = Some(id.to_string());
    if let Some(f) = &app.lc.follower {
        f.set_platform(id);
    }
    if let Some(p) = &app.lc.rec.player {
        p.set_platform(id);
    }
}

/// A platform list from `Update::Platforms` or `Update::Info`. The reader follows the first
/// platform by name until one is picked; a wanted platform (`STREAM_DESK_PLATFORM`) is picked
/// as soon as it is listed.
fn set_platforms(app: &mut App, list: Vec<PlatformInfo>) {
    if let Some(want) = app.lc.wanted_platform.clone()
        && let Some(p) = list.iter().find(|p| p.id == want || p.name.trim().eq_ignore_ascii_case(&want))
    {
        let id = p.id.clone();
        app.lc.wanted_platform = None;
        app.lc.platforms = list;
        pick_platform(app, &id);
        return;
    }
    let chosen_known = app.lc.platform.as_ref().is_some_and(|id| list.iter().any(|p| &p.id == id));
    if !chosen_known {
        app.lc.platform = list.iter().min_by(|a, b| a.name.cmp(&b.name)).map(|p| p.id.clone());
    }
    app.lc.platforms = list;
}

/// One update from the reader (or the recording). Plain values in, so tests feed it directly.
/// During a rehearsal the meet's attempt data (meet, roster, flags, break timer) is kept aside
/// unused (`rehearsal.rs`).
pub fn handle_update(app: &mut App, update: Update, clock: f64) {
    let playing = app.lc.rec.playing();
    let update = match (app.demo.as_mut().and_then(|d| d.rehearsal.as_mut()), update) {
        (Some(r), Update::Roster(roster)) => {
            r.real_roster = roster;
            return;
        }
        (Some(r), Update::Meet(meet)) => {
            r.real_meet = Some(meet);
            app.lc.live_meet = true;
            return;
        }
        (Some(_), Update::Flags(_) | Update::BreakTimer(_)) => return,
        (_, u) => u,
    };
    if crate::autotest::running(app) && matches!(update, Update::Roster(_) | Update::Meet(_)) {
        // A meet from LiftingCast ends the Auto test (its lifter state comes back first).
        crate::autotest::stop(app, clock);
        app.say("LiftingCast sent a meet. The Auto test has stopped.");
    }
    match update {
        Update::Status(status) => {
            let phase = match status {
                Status::Connecting => Phase::Connecting,
                Status::Live => Phase::Live,
                Status::Reconnecting { .. } => Phase::Reconnecting,
                Status::AuthFailed => Phase::AuthFailed,
                Status::NotPublic => Phase::NotPublic,
                Status::MeetNotFound => Phase::MeetNotFound,
                Status::Stopped => Phase::Stopped,
            };
            if phase == app.lc.phase {
                return;
            }
            app.lc.phase = phase;
            match phase {
                Phase::Live => {
                    if app.lc.live_meet && !app.lc.data_lost {
                        app.status.liftingcast = Link::Ok;
                    }
                    if !playing {
                        app.say("LiftingCast connected.");
                        crate::persist::lc_live(app);
                    }
                }
                Phase::Reconnecting => {
                    if app.lc.live_meet && !app.lc.data_lost {
                        app.status.liftingcast = Link::Warn;
                    }
                    app.say("LiftingCast connection lost. Reconnecting.");
                }
                Phase::AuthFailed | Phase::NotPublic | Phase::MeetNotFound | Phase::Stopped => {
                    app.say(match phase {
                        Phase::AuthFailed => "LiftingCast: wrong meet ID or password.",
                        Phase::NotPublic => "LiftingCast: this meet is not public. It can be read with its password.",
                        Phase::MeetNotFound => "LiftingCast: no meet with this ID.",
                        _ => "LiftingCast connection stopped.",
                    });
                    if phase == Phase::NotPublic {
                        app.lc.password_open = true;
                    }
                    crate::persist::lc_failed(app);
                    end_session(app, clock);
                }
                Phase::Idle | Phase::NeedId | Phase::BadLink | Phase::Connecting => {}
            }
        }
        Update::Platforms(list) => set_platforms(app, list),
        Update::Info(info) => {
            if app.lc.platforms != info.platforms {
                set_platforms(app, info.platforms.clone());
            }
            app.lc.info = Some(info);
            if app.lc.live_meet {
                // The meet's name or platform may have changed.
                crate::overlay_state::send_event(app, false);
            }
        }
        Update::BreakTimer(left) => {
            if left.is_some() && app.lc.break_timer.is_none() {
                // A break: the pace starts over after it, and it is a chapter mark.
                app.feed.pace.clear();
                crate::timestamps::on_break(app);
            }
            app.lc.break_timer = left;
            dispatch(app, Event::BreakTimer(left), clock);
        }
        Update::Flags(flags) => {
            let changed = app.lc.flags != flags;
            app.lc.flags = flags;
            if changed && app.lc.live_meet {
                crate::overlay_state::send(app, clock);
            }
        }
        Update::Roster(roster) => crate::overlay_state::on_roster(app, roster, clock),
        Update::Meet(meet) => {
            if !app.lc.live_meet {
                app.lc.live_meet = true;
                app.status.liftingcast = Link::Ok;
                app.status.stale_secs = None;
                let what = if playing { "Playing the recorded meet." } else { "Following the meet on LiftingCast." };
                if app.demo.take().is_some() {
                    // The invented lifters go; the real meet starts from nothing.
                    clear_meet(app);
                    app.say(format!("{what} The demo meet has stopped."));
                } else {
                    app.say(what);
                }
            }
            meet_changed(app, meet, clock);
        }
    }
}

/// The data age as of now: dispatches `Event::DataLost` once when it passes `rules.stale_s`
/// (while the real meet is shown) and `Event::DataBack` when data returns.
pub fn check_age(app: &mut App, age: Option<Duration>, clock: f64) {
    app.lc.age = age.map(|d| u32::try_from(d.as_secs()).unwrap_or(u32::MAX));
    // The rehearsal's lifter data is the simulator's, never late.
    if !app.lc.live_meet || crate::rehearsal::running(app) {
        return;
    }
    let late = app.lc.late(app.engine.rules.stale_s);
    if late && !app.lc.data_lost {
        app.lc.data_lost = true;
        dispatch(app, Event::DataLost, clock);
    } else if !late && app.lc.data_lost && app.lc.age.is_some() {
        app.lc.data_lost = false;
        dispatch(app, Event::DataBack, clock);
    }
    if app.lc.data_lost {
        app.status.liftingcast = Link::Down;
        app.status.stale_secs = app.lc.age;
    } else {
        app.status.liftingcast = if app.lc.phase == Phase::Reconnecting { Link::Warn } else { Link::Ok };
        app.status.stale_secs = None;
    }
}

/// What the view reads of the session besides the updates themselves, to tell `poll` whether
/// to redraw.
fn mark(app: &App) -> (Phase, Option<u32>, bool, bool) {
    let lc = &app.lc;
    (lc.phase, lc.age, lc.live_meet, lc.data_lost)
}

/// From `dispatch::poll`: drains the reader (or the recording) without blocking, and collects
/// the meet list and a recording being opened. True when anything shown changed.
pub fn poll(app: &mut App, clock: f64) -> bool {
    let mut changed = crate::lc_meets::poll(app);
    changed |= crate::lc_play::poll_open(app, clock);
    // The timing reads right after the updates, so both are of the same moment.
    let (updates, reads, age) = match (&app.lc.follower, &app.lc.rec.player) {
        (Some(f), _) => (f.drain(), f.drain_timings(), f.data_age()),
        (None, Some(p)) => (p.drain(), p.drain_timings(), p.data_age()),
        (None, None) => return changed,
    };
    let before = mark(app);
    changed |= !updates.is_empty();
    for u in updates {
        handle_update(app, u, clock);
    }
    // After the updates: the meet's units (`Update::Info`) are known.
    crate::timings::on_reads(app, reads);
    if app.lc.follower.is_some() || app.lc.rec.playing() {
        check_age(app, age, clock);
    }
    changed |= crate::lc_play::check_end(app);
    changed || mark(app) != before
}
