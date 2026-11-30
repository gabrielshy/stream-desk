//! "Send to Attempt live" (Meet setup, `ATTEMPT-LIVE-TIMINGS-SPEC.md`): the app's side of
//! `sd_attempt::live`, which follows the real meet's timestamp log (`timings.rs`) on its own
//! thread and posts it to Attempt. Nothing here waits on the network: the UI thread only hands
//! the sender a target and reads its reports in [`poll`].
//!
//! * Off by default, per meet: the switch is kept in `<id>-attempt-live.txt` next to the log.
//! * The key is typed once per meet. It is held in a masked field and, once Attempt has accepted
//!   it (a 200, live or dry run), stored in Windows Credential Manager as
//!   `Stream Desk: Attempt <meet id>` (`persist.rs`), like the LiftingCast meet password; it is
//!   never in the settings file, a log line, the element tree or `Debug` output. It is read back
//!   when the meet's log opens.
//! * Nothing is sent without a real meet's log: never for a recorded meet (its log is the
//!   rehearsal log, which the sender refuses as well), the demo or a rehearsal on the roster
//!   (both simulated), nor while the key does not look like Attempt's (`ltk_` + 43 characters).
//! * A key being typed is handed over once it has not changed for [`KEY_SETTLE_S`], so a key
//!   half typed is not sent.
//! * `url` is `None` in headless runs and tests unless a test gives a fake's address; only the
//!   real window ([`Live::real`]) uses `sd_attempt::live::LIVE_URL`.
//! * An answer that is not Attempt's own (Cloudflare's page, say: see `sd_attempt::live`) is
//!   said as "blocked before reaching Attempt", never as a refused key, and the key is kept.
//! * The activity log gets one line when sending starts, stops for a reason, recovers or is
//!   switched off: counts and reasons only.

use std::fmt;
use std::path::PathBuf;

use rune::TextEdit;
use sd_attempt::live::{self, DryRun, DryRunError, Key, LiveConfig, Report, State, Status, Target};
use sd_model::Link;
use sd_settings::{Secret, SecretKey};

use crate::state::App;

/// A key typed is used once it has not changed for this long (seconds).
pub const KEY_SETTLE_S: f64 = 1.0;
/// How often reports are read while the sender runs (seconds).
const WAKE_S: f64 = 0.5;

/// What the sender follows now.
struct Pushed {
    meet_id: String,
    log: PathBuf,
    key: Key,
    video: String,
}

pub struct Live {
    /// The switch for the open meet.
    pub on: bool,
    /// The meet's key (masked in the UI).
    pub key: TextEdit,
    /// The endpoint; `None`: nothing is ever sent (headless runs, tests that give none).
    url: Option<String>,
    /// The sender's settings (tests shorten the waits).
    config: LiveConfig,
    sender: Option<live::Sender>,
    pushed: Option<Pushed>,
    /// The meet the key field belongs to.
    meet: Option<String>,
    /// The sender's last status.
    pub status: Option<Status>,
    /// The dry run's result line.
    pub dry: Option<(Link, String)>,
    pub dry_running: bool,
    /// When the key field last changed (Rune clock).
    key_edited_at: Option<f64>,
    /// The key last handed to the sender (live or dry run), for storing once accepted.
    used: Option<(String, Key)>,
    /// The key stored for a meet (or loaded from the store).
    saved: Option<(String, Key)>,
}

impl fmt::Debug for Live {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Live")
            .field("on", &self.on)
            .field("key", &if self.key.text.is_empty() { "" } else { "***" })
            .field("url", &self.url)
            .field("meet", &self.meet)
            .field("status", &self.status)
            .field("dry", &self.dry)
            .finish_non_exhaustive()
    }
}

impl Live {
    /// Never sends (headless runs and tests).
    pub fn off() -> Live {
        Live {
            on: false,
            key: TextEdit::new(""),
            url: None,
            config: LiveConfig::default(),
            sender: None,
            pushed: None,
            meet: None,
            status: None,
            dry: None,
            dry_running: false,
            key_edited_at: None,
            used: None,
            saved: None,
        }
    }

    /// The real window: Attempt itself, once the operator switches sending on or runs the dry run.
    pub fn real() -> Live {
        Live { url: Some(live::LIVE_URL.to_string()), ..Live::off() }
    }

    /// An endpoint is set (tests).
    #[cfg(test)]
    pub fn sends(&self) -> bool {
        self.url.is_some()
    }

    /// A test's fake server, with these waits.
    #[cfg(test)]
    pub fn at(config: LiveConfig) -> Live {
        Live { url: Some(config.url.clone()), config, ..Live::off() }
    }
}

/// Why nothing can be sent now, in words; `None` when it can.
pub fn blocked(app: &App) -> Option<&'static str> {
    if app.demo.is_some() {
        return Some("Not sent while the demo meet or a rehearsal runs.");
    }
    let Some(log) = app.timings.log.as_ref() else { return Some("Connect a meet first.") };
    if log.rehearsal {
        return Some("Not sent for a recorded meet.");
    }
    if !log.loaded {
        return Some("Reading the timings log.");
    }
    let key = app.live.key.text.trim();
    if key.is_empty() {
        return Some("Enter the meet's key from Attempt.");
    }
    if !live::looks_like_key(key) {
        return Some("That does not look like an Attempt key.");
    }
    None
}

/// The target the sender should follow now, if any.
fn target(app: &App) -> Option<Target> {
    if blocked(app).is_some() {
        return None;
    }
    let log = app.timings.log.as_ref()?;
    Some(Target { meet_id: log.meet_id.clone(), log: log.path.clone(), key: Key::new(app.live.key.text.as_str()), video_ids: sd_core::timings::video_ids(&app.timings.video.text) })
}

/// The pushed target differs from what the app shows now (no allocation when it does not).
fn differs(app: &App) -> bool {
    let want = app.live.on && blocked(app).is_none();
    match (&app.live.pushed, want, app.timings.log.as_ref()) {
        (None, false, _) => false,
        (Some(p), true, Some(log)) => p.meet_id != log.meet_id || p.log != log.path || p.key.expose() != app.live.key.text.trim() || p.video != app.timings.video.text,
        _ => true,
    }
}

fn sender(app: &mut App) -> Option<&live::Sender> {
    let l = &mut app.live;
    let url = l.url.clone()?;
    if l.sender.is_none() {
        l.sender = Some(live::start(LiveConfig { url, ..l.config.clone() }));
    }
    l.sender.as_ref()
}

/// A meet's log was read (`timings::loaded`): its saved switch, and its saved key asked for.
pub fn opened(app: &mut App, meet_id: &str, rehearsal: bool, on: bool) {
    let l = &mut app.live;
    if l.meet.as_deref() != Some(meet_id) {
        l.key = TextEdit::new("");
        l.dry = None;
        l.saved = None;
        l.key_edited_at = None;
    }
    l.meet = Some(meet_id.to_string());
    l.on = on && !rehearsal;
    if !rehearsal {
        crate::persist::load_attempt_key(app, meet_id);
    }
}

/// The saved key arrived (`persist.rs`): filled in when it is this meet's and nothing is typed.
pub fn key_loaded(app: &mut App, key: &SecretKey, found: Option<Secret>) {
    let (SecretKey::Attempt { meet_id }, Some(secret)) = (key, found) else { return };
    let l = &mut app.live;
    if l.meet.as_deref() != Some(meet_id.as_str()) {
        return;
    }
    if l.key.text.is_empty() {
        l.key.replace_text(secret.expose());
    }
    l.saved = Some((meet_id.clone(), Key::new(secret.expose())));
}

/// The key field changed.
pub fn key_edited(app: &mut App, clock: f64) {
    app.live.key_edited_at = Some(clock);
    app.live.dry = None;
}

/// "Send to Attempt live" Off | On.
pub fn set(app: &mut App, on: bool) {
    if app.live.on == on {
        return;
    }
    app.live.on = on;
    crate::timings::live_edited(app);
}

/// "Test (dry run)": everything logged so far, flagged `dry_run`, no cursor changes.
pub fn dry_run(app: &mut App) {
    if app.live.dry_running {
        return;
    }
    let Some(t) = target(app) else { return };
    let used = (t.meet_id.clone(), t.key.clone());
    let Some(s) = sender(app) else { return };
    s.dry_run(t);
    app.live.used = Some(used);
    app.live.dry_running = true;
    app.live.dry = Some((Link::Unknown, "Dry run: sending.".into()));
}

/// "1 event", "212 events".
fn events_text(n: usize) -> String {
    if n == 1 { "1 event".into() } else { format!("{n} events") }
}

fn counts(s: &Status) -> String {
    let mut t = format!("{} sent", s.sent);
    if s.unknown > 0 {
        t.push_str(&format!(", {} not recognised by Attempt", s.unknown));
    }
    match s.skipped {
        0 => {}
        1 => t.push_str(", 1 line skipped by Attempt"),
        n => t.push_str(&format!(", {n} lines skipped by Attempt")),
    }
    t
}

fn rejected_text(status: u16, message: &str) -> String {
    let why = if message.is_empty() { format!("HTTP {status}") } else { format!("{message} (HTTP {status})") };
    format!("Attempt did not accept the timings: {why}")
}

/// The one status line: its light and words.
pub fn status_text(app: &App) -> (Link, String) {
    let l = &app.live;
    // A key that cannot be right is said even while Off.
    if let Some(why @ "That does not look like an Attempt key.") = blocked(app) {
        return (Link::Warn, why.trim_end_matches('.').to_string());
    }
    if !l.on {
        // Off, and why it cannot be switched on when it cannot.
        return (Link::Unknown, blocked(app).map_or_else(|| "Off".to_string(), |why| format!("Off. {why}")));
    }
    if let Some(why) = blocked(app) {
        return (Link::Unknown, format!("Not sending. {why}"));
    }
    let Some(s) = &l.status else {
        let text = if l.url.is_none() { "Not sent from this window." } else { "Starting." };
        return (Link::Unknown, text.into());
    };
    match &s.state {
        State::Off => (Link::Unknown, "Starting.".into()),
        State::Sending | State::UpToDate => (Link::Ok, format!("Sending: {}", counts(s))),
        State::Retrying { blocked: true, .. } => (Link::Warn, format!("Waiting to retry: blocked or unavailable before reaching Attempt. {}.", counts(s))),
        State::Retrying { busy: true, .. } => (Link::Warn, format!("Waiting to retry: Attempt is busy. {}.", counts(s))),
        State::Retrying { busy: false, .. } => (Link::Warn, format!("Waiting to retry: Attempt did not answer. {}.", counts(s))),
        State::KeyRefused { status: 403 } => (Link::Down, "Stopped: this key is for another meet. Check the key, or use Export timings for Attempt.".into()),
        State::KeyRefused { .. } => (Link::Down, "Stopped: Attempt refused the key. Check the key, or use Export timings for Attempt.".into()),
        State::Rejected { status, message } => (Link::Down, format!("Stopped: {}. Use Export timings for Attempt.", rejected_text(*status, message))),
        State::Blocked { .. } => (Link::Down, BLOCKED.into()),
        State::Refused => (Link::Unknown, "Not sending. Not sent for a recorded meet.".into()),
    }
}

/// A 4xx that did not come from Attempt: nothing is said about the key.
const BLOCKED: &str = "Stopped: blocked before reaching Attempt (Cloudflare or a network filter). Use Export timings for Attempt.";

fn dry_text(r: &Result<DryRun, DryRunError>) -> (Link, String) {
    match r {
        // An empty log still checks the key and the meet.
        Ok(d) if d.events == 0 => (Link::Ok, "Dry run: Attempt accepted the key. Nothing logged yet.".into()),
        Ok(d) => {
            let mut t = format!("Dry run: Attempt accepted {}", events_text(d.events));
            match d.unknown {
                Some(0) => {}
                Some(n) => t.push_str(&format!(", {n} not recognised")),
                None => t.push_str(", could not check the attempt ids just now"),
            }
            if d.skipped > 0 {
                t.push_str(&format!(", {} skipped as malformed", d.skipped));
            }
            (Link::Ok, t + ".")
        }
        Err(DryRunError::Refused) => (Link::Down, "Dry run: not sent for a recorded meet.".into()),
        Err(DryRunError::KeyRefused { status: 403 }) => (Link::Down, "Dry run: this key is for another meet.".into()),
        Err(DryRunError::KeyRefused { .. }) => (Link::Down, "Dry run: Attempt refused the key.".into()),
        Err(DryRunError::Rejected { status, message }) => (Link::Down, format!("Dry run: {}.", rejected_text(*status, message))),
        Err(DryRunError::Blocked { .. }) => (Link::Down, "Dry run: blocked before reaching Attempt (Cloudflare or a network filter).".into()),
        Err(DryRunError::NoAnswer { blocked: true, .. }) => (Link::Warn, "Dry run: blocked or unavailable before reaching Attempt. Try again in a minute.".into()),
        Err(DryRunError::NoAnswer { busy: true, .. }) => (Link::Warn, "Dry run: Attempt is busy. Try again in a minute.".into()),
        Err(DryRunError::NoAnswer { why, .. }) => (Link::Warn, format!("Dry run: Attempt did not answer ({why}).")),
    }
}

/// What kind of state, for the activity log.
#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Ok,
    Retrying,
    Stopped,
}

fn kind(s: &Status) -> Option<Kind> {
    match s.state {
        State::Sending | State::UpToDate => Some(Kind::Ok),
        State::Retrying { .. } => Some(Kind::Retrying),
        State::KeyRefused { .. } | State::Rejected { .. } | State::Blocked { .. } | State::Refused => Some(Kind::Stopped),
        State::Off => None,
    }
}

fn on_status(app: &mut App, s: Status) {
    let before = app.live.status.as_ref().and_then(kind);
    let now = kind(&s);
    if before != now {
        match (&s.state, before) {
            (State::Retrying { busy, blocked, .. }, _) => {
                let why = match (*blocked, *busy) {
                    (true, _) => "blocked or unavailable before reaching Attempt",
                    (false, true) => "Attempt is busy",
                    (false, false) => "Attempt did not answer",
                };
                app.say(format!("Attempt live timings waiting to retry: {why}. Everything stays in the timings log."));
            }
            (State::Sending | State::UpToDate, Some(Kind::Retrying)) => app.say(format!("Attempt live timings recovered: {} sent.", s.sent)),
            (State::KeyRefused { status: 403 }, _) => app.say("Attempt live timings stopped: the key is for another meet. Use Export timings for Attempt."),
            (State::KeyRefused { .. }, _) => app.say("Attempt live timings stopped: Attempt refused the key. Use Export timings for Attempt."),
            (State::Blocked { status }, _) => {
                let line = format!("Attempt live timings stopped: blocked before reaching Attempt (HTTP {status}, Cloudflare or a network filter). Use Export timings for Attempt.");
                app.say(line);
            }
            (State::Rejected { status, message }, _) => {
                let line = format!("Attempt live timings stopped: {}. Use Export timings for Attempt.", rejected_text(*status, message));
                app.say(line);
            }
            _ => {}
        }
    }
    app.live.status = Some(s);
}

/// Attempt accepted the key last used for this meet: kept in Credential Manager (once).
fn accepted(app: &mut App, meet_id: &str) {
    let Some((m, key)) = app.live.used.clone() else { return };
    if m != meet_id || app.live.saved.as_ref() == Some(&(m.clone(), key.clone())) {
        return;
    }
    if crate::persist::store_attempt_key(app, &m, Secret::new(key.expose())) {
        app.live.saved = Some((m, key));
    }
}

/// From `dispatch::poll`: hands the sender what to follow and reads its reports. Returns whether
/// anything shown changed, and when to look again.
pub fn poll(app: &mut App, clock: f64) -> (bool, Option<f64>) {
    if app.live.url.is_none() {
        return (false, None);
    }
    let mut changed = false;
    let settling = app.live.key_edited_at.filter(|t| clock - t < KEY_SETTLE_S);
    if settling.is_none() && differs(app) {
        let t = if app.live.on { target(app) } else { None };
        match t {
            Some(t) => {
                let started = app.live.pushed.is_none();
                app.live.pushed = Some(Pushed { meet_id: t.meet_id.clone(), log: t.log.clone(), key: t.key.clone(), video: app.timings.video.text.clone() });
                app.live.used = Some((t.meet_id.clone(), t.key.clone()));
                if let Some(s) = sender(app) {
                    s.set(Some(t));
                }
                if started {
                    app.live.status = None;
                    app.say("Sending timings to Attempt live.");
                }
            }
            None => {
                app.live.pushed = None;
                if let Some(s) = &app.live.sender {
                    s.set(None);
                }
                app.live.status = None;
                app.say("Attempt live timings off.");
            }
        }
        changed = true;
    }
    let mut reports = Vec::new();
    if let Some(s) = &app.live.sender {
        while let Some(r) = s.try_recv() {
            reports.push(r);
        }
    }
    for r in reports {
        changed = true;
        match r {
            // A status from before the last change (the sender was just set to off) is dropped.
            Report::Status(s) if app.live.pushed.is_none() && s.state != State::Off => {}
            Report::Status(s) if s.state == State::Off => app.live.status = None,
            Report::Status(s) => on_status(app, s),
            Report::KeyAccepted { meet_id } => accepted(app, &meet_id),
            Report::DryRun(r) => {
                app.live.dry_running = false;
                app.live.dry = Some(dry_text(&r));
            }
        }
    }
    let wake = if let Some(t) = settling {
        Some(t + KEY_SETTLE_S)
    } else {
        (app.live.pushed.is_some() || app.live.dry_running).then_some(clock + WAKE_S)
    };
    (changed, wake)
}

/// "Test (dry run)" can be pressed.
pub fn dry_run_ready(app: &App) -> bool {
    !app.live.dry_running && blocked(app).is_none()
}
