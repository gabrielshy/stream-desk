//! The app's state: which tab is open, the meet as LiftingCast (or the demo meet) shows it, the
//! engine that owns the desk the operator drives, the effect outputs, and the status lights.
//!
//! The app starts with no meet (`App::meet` is `None`): nothing about lifters is shown or sent
//! to the overlay until LiftingCast sends a meet, or the operator switches the demo meet on
//! (Meet setup, `dispatch::start_demo`). The demo is never saved between runs.

use std::path::PathBuf;

use rune::{Image, ImageCache, TextEdit};
use sd_core::{Engine, Sim};
use sd_model::{Link, LogLine, MeetState, Rules, Status};

use crate::deck_link::DeckLink;
use crate::effects::Outputs;
use crate::hotkeys::Hotkeys;
use crate::lc::Lc;
use crate::obs::ObsConn;
use crate::pack::Packs;
use crate::persist::Persist;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tab {
    Live,
    Setup,
    Lifters,
    Automation,
    Obs,
    StreamDeck,
    Hotkeys,
}

impl Tab {
    pub const ALL: [Tab; 7] = [Tab::Live, Tab::Setup, Tab::Lifters, Tab::Automation, Tab::Obs, Tab::StreamDeck, Tab::Hotkeys];

    pub fn label(self) -> &'static str {
        match self {
            Tab::Live => "Live desk",
            Tab::Setup => "Meet setup",
            Tab::Lifters => "Lifters",
            Tab::Automation => "Automation",
            Tab::Obs => "OBS",
            Tab::StreamDeck => "Stream Deck",
            Tab::Hotkeys => "Hotkeys",
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            Tab::Live => "tab-live",
            Tab::Setup => "tab-setup",
            Tab::Lifters => "tab-lifters",
            Tab::Automation => "tab-automation",
            Tab::Obs => "tab-obs",
            Tab::StreamDeck => "tab-streamdeck",
            Tab::Hotkeys => "tab-hotkeys",
        }
    }
}

/// Where activity-log times come from. The running app reads the wall clock; headless scenes
/// pin a time so snapshots are stable.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LogClock {
    Wall,
    Fixed(&'static str),
}

impl LogClock {
    pub fn now(self) -> String {
        match self {
            LogClock::Fixed(t) => t.to_string(),
            LogClock::Wall => {
                let ms = rune::time::system_now()
                    .duration_since(rune::time::UNIX_EPOCH)
                    .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(0));
                let t = rune::time::LocalTime::at(ms);
                format!("{:02}:{:02}", t.hour, t.minute)
            }
        }
    }
}

/// The demo meet: the simulator stands in for LiftingCast while the operator rehearses.
pub struct Demo {
    pub sim: Sim,
    /// Simulated seconds per real second (`STREAM_DESK_SIM_SPEED`, default 1).
    pub speed: f64,
    /// Rune clock at the last advance; `None` before the first poll.
    pub last: Option<f64>,
    /// `Some` for "Rehearse with this meet's roster" (`rehearsal.rs`): the simulator lifts the
    /// connected meet's own lifters, and the live meet waits here.
    pub rehearsal: Option<crate::rehearsal::Rehearsal>,
    /// The Rehearsal panel's "Step by hand" state (`hand.rs`); goes with the demo.
    pub hand: crate::hand::Hand,
}

impl Demo {
    pub fn new() -> Demo {
        let speed = std::env::var("STREAM_DESK_SIM_SPEED")
            .ok()
            .and_then(|v| v.trim().parse::<f64>().ok())
            .filter(|v| v.is_finite() && *v > 0.0)
            .unwrap_or(1.0);
        Demo { sim: Sim::new(), speed, last: None, rehearsal: None, hand: crate::hand::Hand::default() }
    }
}

pub struct App {
    pub tab: Tab,
    /// The meet as LiftingCast (or, with the demo on, the simulator) shows it. `None` until
    /// either sends one: nothing invented is shown or sent meanwhile.
    pub meet: Option<MeetState>,
    /// The desk state machine. The UI reads `engine.desk`; every change goes through
    /// `dispatch::dispatch`.
    pub engine: Engine,
    pub status: Status,
    /// Shown at the right of the top bar, before the platform's name.
    pub meet_name: String,
    /// "If successful" on the Now dock: "2nd of 21 in class", the place over the whole meet
    /// (`overlay_state::place_text`).
    pub if_successful: Option<String>,
    /// The roster, the last decision, the overlay's decision hold and the pace
    /// (`overlay_state.rs`).
    pub feed: crate::overlay_state::Feed,
    pub log_clock: LogClock,
    /// Overlay server, simulated OBS and pending engine timers.
    pub out: Outputs,
    /// `Some` while the demo meet runs (switched on in Meet setup, off at start). Headless
    /// fixtures have none.
    pub demo: Option<Demo>,
    /// When the next `Event::Second` is due (Rune clock); `None` before the first poll.
    pub next_second: Option<f64>,
    /// When Panic's hotkey (Esc by default) was last pressed (on `Tx::clock`), for its double
    /// press.
    pub last_escape: Option<f64>,
    /// The built-in safe slate, shown in the program monitor for Break and Panic and on the
    /// setup tabs only while no theme pack is active (`pack::slate_image`). `None` until
    /// `setup` decodes it (and in `Runtime` tests, which have no setup).
    pub slate: Option<Image>,
    /// Kept alive so the slate's decoded pixels stay resident.
    pub images: Option<ImageCache>,
    /// No OBS session runs: scene changes are tracked by the simulated OBS in `effects.rs` only
    /// and the banner says they are not reaching OBS. `obs::begin` clears it and the session's
    /// end sets it again. Headless fixtures clear it to show the prototype's connected desk.
    pub obs_simulated: bool,
    /// The LiftingCast session behind the Meet setup tab.
    pub lc: Lc,
    /// The theme packs: the library, the active pack and an upload (`pack.rs`). Read off the UI
    /// thread, never in view or poll.
    pub packs: Packs,
    /// The OBS tab's fields.
    pub obs_form: ObsForm,
    /// What the OBS session has reported (`obs.rs`). Its command sink is `out.real`.
    pub obs_conn: ObsConn,
    /// The Stream Deck model picked on the Stream Deck tab.
    pub deck_model: String,
    /// The Stream Deck link: the Panic arming and what was last pushed (`deck_link.rs`).
    pub deck: DeckLink,
    /// The Controls dock's "Add timer" minutes field (digits only, `ui/controls.rs`).
    pub timer_minutes: TextEdit,
    /// The settings file and saved passwords (`persist.rs`). Off until `on_ready` in the real
    /// window; headless runs and tests never touch the real file or Credential Manager.
    pub persist: Persist,
    /// The hotkeys and the Hotkeys tab's state (`hotkeys.rs`).
    pub hotkeys: Hotkeys,
    /// OBS's audio levels and the audio check (`audio.rs`).
    pub audio: crate::audio::Audio,
    /// OBS's health reports (`obs_health.rs`), for the ready check.
    pub health: crate::obs_health::ObsHealth,
    /// Start stream was pressed with red ready-check lines: the button reads "Start anyway"
    /// (`ready.rs`).
    pub start_armed: bool,
    /// The clip library ("Lift clips", `clips.rs`).
    pub clips: crate::clips::Clips,
    /// Timestamps for the video description (`timestamps.rs`).
    pub marks: crate::timestamps::Marks,
    /// OBS's local recording and chapters (`obs_record.rs`).
    pub recording: crate::obs_record::Recording,
    /// The saved activity log (`logfile.rs`): off until `on_ready` in the real window.
    pub logfile: crate::logfile::LogFile,
    /// Sponsor names edited on Meet setup (`sponsors.rs`).
    pub sponsors: crate::sponsors::Sponsors,
    /// The commentator page (`commentary.rs`).
    pub commentary: crate::commentary::Commentary,
    /// Meet setup's "Export settings" and "Import settings" (`settings_io.rs`).
    pub transfer: crate::settings_io::Transfer,
    /// The Lifters tab: the saved Attempt lookup, trust levels and the lookup (`lifters.rs`).
    pub lifters: crate::lifters::Lifters,
    /// The "rehearsal while live" line was logged and has not stopped being true since.
    pub on_air_said: bool,
    /// Automation's "No-lift reasons": the referee-card wording (`reasons.rs`).
    pub reasons: crate::reasons::Reasons,
    /// The timestamp log for Attempt (`timings.rs`): off until `on_ready` in the real window.
    pub timings: crate::timings::Timings,
    /// "Send to Attempt live" (`attempt_live.rs`): never sends until `on_ready` in the real window.
    pub live: crate::attempt_live::Live,
    /// `Some` while the Auto test runs (`autotest.rs`; its simulator is `demo`). Off at start,
    /// never saved.
    pub tour: Option<crate::autotest::Tour>,
}

/// The OBS tab's fields. The password is saved in Windows Credential Manager after a successful
/// connect (`persist.rs`), never in the settings file.
pub struct ObsForm {
    pub address: TextEdit,
    pub password: TextEdit,
    /// Mute on Panic: an OBS audio source name, or "none" for "keep room sound".
    pub mute: String,
    /// The camera input "Set up OBS for me" puts in SD Live and SD Replay.
    pub camera: Option<String>,
    /// "Replay picture": camera only (Source Record plugin) when true, the program otherwise.
    pub clean_replay: bool,
    /// "Replay wipe": the theme pack's wipe covers the cut into a replay, when the pack has one
    /// (`wipe.rs`). Saved.
    pub replay_wipe: bool,
    /// "Back to live": how a replay ends (`wipe::exit`). Saved.
    pub back_to_live: crate::wipe::BackToLive,
    /// Where clean clips are written (`obs_clean::replays_dir`): set in the real window only,
    /// empty in headless runs and tests (the plugin then uses its own folder). Not shown.
    pub replay_dir: PathBuf,
    /// Clips OBS saved for this run's replays, oldest first (see `obs_clean::clip_used`).
    pub own_clips: Vec<PathBuf>,
}

impl ObsForm {
    pub fn new() -> ObsForm {
        ObsForm {
            address: TextEdit::new("ws://127.0.0.1:4455"),
            password: TextEdit::new("").secure(),
            mute: "Mic/Aux".into(),
            camera: None,
            clean_replay: true,
            replay_wipe: true,
            back_to_live: crate::wipe::BackToLive::Grow,
            replay_dir: PathBuf::new(),
            own_clips: Vec::new(),
        }
    }
}

/// The prototype's log, newest first, for the headless scenes.
const SEED_LOG: [(&str, &str); 4] = [
    ("12:42", "Clock started."),
    ("12:42", "Mateo Villarreal called. Squat, attempt 2, 205 kg."),
    ("12:41", "Replay played. Back to Live."),
    ("12:41", "Good lift. Replay queued."),
];

/// The activity log shows the five newest lines, as the prototype does.
pub const LOG_LINES: usize = 5;

/// "1st", "2nd", "3rd", "4th", "11th", "22nd".
pub fn ordinal(n: u32) -> String {
    let suffix = match (n % 10, n % 100) {
        (_, 11..=13) => "th",
        (1, _) => "st",
        (2, _) => "nd",
        (3, _) => "rd",
        _ => "th",
    };
    format!("{n}{suffix}")
}

impl App {
    /// The running app at start: no meet, no OBS session, the demo off.
    pub fn start() -> App {
        let status = Status {
            liftingcast: Link::Unknown,
            stale_secs: None,
            obs: Link::Warn,
            stream: Link::Warn,
            stream_secs: None,
            replay_buffer: Link::Warn,
            replay_secs: None,
            stream_deck: Link::Unknown,
        };
        App {
            tab: Tab::Live,
            if_successful: None,
            feed: crate::overlay_state::Feed::default(),
            meet: None,
            engine: Engine::new(Rules::default()),
            status,
            meet_name: "Demo meet".into(),
            log_clock: LogClock::Wall,
            out: Outputs::new(),
            demo: None,
            next_second: None,
            last_escape: None,
            slate: None,
            images: None,
            obs_simulated: true,
            lc: Lc::new(),
            packs: Packs::new(),
            obs_form: ObsForm::new(),
            obs_conn: ObsConn::new(),
            deck_model: "Stream Deck, 15 keys".into(),
            deck: DeckLink::new(),
            timer_minutes: TextEdit::new(""),
            persist: Persist::off(),
            hotkeys: Hotkeys::new(),
            audio: crate::audio::Audio::new(),
            health: crate::obs_health::ObsHealth::new(),
            start_armed: false,
            clips: crate::clips::Clips::new(),
            marks: crate::timestamps::Marks::default(),
            recording: crate::obs_record::Recording::default(),
            logfile: crate::logfile::LogFile::off(),
            sponsors: crate::sponsors::Sponsors::default(),
            commentary: crate::commentary::Commentary::new(),
            transfer: crate::settings_io::Transfer::default(),
            lifters: crate::lifters::Lifters::new(),
            on_air_said: false,
            reasons: crate::reasons::Reasons::new(),
            timings: crate::timings::Timings::off(),
            live: crate::attempt_live::Live::off(),
            tour: None,
        }
    }

    /// The prototype's sample state for headless scenes and tests: `MeetState::sample()`, every
    /// link connected, Auto on, the prototype's log. No simulator and no server.
    #[cfg(test)]
    pub fn fixture() -> App {
        let mut app = App::start();
        app.make_fixture();
        app
    }

    /// Turns this app into [`App::fixture`] in place (headless scenes get the initial state).
    pub fn make_fixture(&mut self) {
        self.demo = None;
        self.obs_simulated = false;
        self.meet = Some(MeetState::sample());
        self.if_successful = crate::overlay_state::place_text(self);
        self.status = Status {
            liftingcast: Link::Ok,
            stale_secs: None,
            obs: Link::Ok,
            stream: Link::Ok,
            stream_secs: Some(6127),
            replay_buffer: Link::Ok,
            replay_secs: Some(20),
            stream_deck: Link::Ok,
        };
        self.engine = Engine::new(Rules::default());
        self.engine.desk.auto = true;
        self.engine.desk.log = SEED_LOG.iter().map(|(t, s)| LogLine { time: (*t).into(), text: (*s).into() }).collect();
    }

    /// Adds a line of the app's own (not the engine's) to the top of the activity log.
    pub fn say(&mut self, text: impl Into<String>) {
        let line = LogLine { time: self.log_clock.now(), text: text.into() };
        self.logfile.line(&line.text);
        let log = &mut self.engine.desk.log;
        log.insert(0, line);
        log.truncate(sd_core::engine::LOG_CAP);
    }

    pub fn obs_up(&self) -> bool {
        self.status.obs != Link::Down
    }

    /// OBS is known not to be running: the red "OBS is not running" banner. A wrong password
    /// is red too, but OBS is running then.
    pub fn obs_not_running(&self) -> bool {
        match &self.out.real {
            Some(_) => self.obs_conn.not_running(),
            None => !self.obs_up(),
        }
    }

    /// A Panic would reach OBS now. With a session, only while it is connected; the Controls
    /// dock shows the manual steps otherwise.
    pub fn panic_reaches_obs(&self) -> bool {
        match &self.out.real {
            Some(real) => real.connected,
            None => self.obs_up(),
        }
    }

    /// The top bar's "Demo meet, Platform 1": the meet's name (LiftingCast's once it
    /// has sent one, else the theme pack's) and the followed LiftingCast platform,
    /// "Platform 1" for the demo (or fixture) meet, and the meet name alone while no meet or
    /// platform is known.
    pub fn meet_title(&self) -> String {
        // LiftingCast's own meet name (`Update::Info`) while a session or recording has sent one.
        let name = self.lc.meet_name().unwrap_or(&self.meet_name);
        match (self.lc.platform_name(), &self.meet) {
            (Some(p), _) => format!("{name}, {p}"),
            (None, Some(_)) if !self.lc.live_meet => format!("{name}, Platform 1"),
            _ => name.to_string(),
        }
    }

    /// LiftingCast data is late enough that lifter graphics are hidden.
    pub fn stale(&self) -> bool {
        self.status.liftingcast == Link::Down
    }
}
