//! What survives a restart: the settings file, the two saved passwords and each meet's Attempt key
//! (`sd-settings`).
//!
//! [`Persist`] owns the settings snapshot, the dirty mark, the save debounce and the background
//! work. Every file and credential call runs in [`work`], which [`Runner::Thread`] runs on a
//! short-lived thread (one job at a time, in order) and [`Runner::Inline`] runs in place, so
//! tests are deterministic. Results come back on a channel that [`poll`] (from
//! `dispatch::poll`) drains without blocking. Nothing here touches the disk or the credential
//! store on the UI thread.
//!
//! * Load: [`start`], once, from `on_ready` in the real window. The result is applied by
//!   [`apply`]; until then nothing is tracked or saved, so defaults never overwrite the file.
//! * Save: each poll compares the persisted values with the snapshot (no allocation when
//!   nothing changed). A change marks the snapshot dirty; it is saved [`SAVE_GAP_S`] after the
//!   first unsaved change, and never sooner than [`SAVE_GAP_S`] after the last save, with the
//!   latest values. A failed save logs once and waits for the next change.
//! * Passwords: the one a connect used is held (as a [`Secret`]) until that session first
//!   reports success, then stored. A failed login drops it, so a wrong password never
//!   overwrites a saved one. Headless runs and tests without a store use [`Persist::off`].

use std::collections::VecDeque;
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, Sender};

use sd_settings::{Loaded, MemorySecrets, Secret, SecretKey, SecretStore, Settings, SettingsFile, WindowsCredentials};

use crate::hotkeys::Bindings;
use crate::state::App;

/// Settings are written at most once per this many seconds, this long after the first change.
pub const SAVE_GAP_S: f64 = 1.0;
/// How often the result channel is checked while a job runs.
const WORK_WAKE_S: f64 = 0.05;
/// `ObsForm::address`'s starting text: a loaded address replaces it only while it is unchanged.
pub const DEFAULT_OBS_ADDRESS: &str = "ws://127.0.0.1:4455";
/// `ObsForm::mute`'s starting choice.
pub const DEFAULT_MUTE: &str = "Mic/Aux";

/// Where [`work`] runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Runner {
    /// A short-lived background thread per job (the real window).
    Thread,
    /// In place, on the caller's thread (tests only).
    #[cfg_attr(not(test), allow(dead_code))]
    Inline,
}

/// How a saved connection is started at launch. Tests record the attempts and start the
/// sessions on the existing seams (`lc::connect_with`, `obs::begin` on a recorder).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Connector {
    Real,
    #[cfg_attr(not(test), allow(dead_code))]
    Record { lc: u32, obs: u32 },
}

/// One piece of background work.
pub enum Job {
    /// The settings, the saved passwords and the theme pack to start with (from this library).
    Load(Box<crate::pack::Library>),
    Save(Box<Settings>),
    SetSecret(SecretKey, Secret),
    DeleteSecret(SecretKey),
    /// A meet's Attempt key, read when its log opens (`attempt_live.rs`).
    GetSecret(SecretKey),
}

/// What the load found: the settings, the saved passwords for them, and the theme pack to
/// start with (`pack::choose`, so neither the pack nor an automatic OBS connect reads the disk
/// on the UI thread).
pub struct Start {
    pub loaded: Loaded,
    pub lc: Result<Option<Secret>, String>,
    pub obs: Result<Option<Secret>, String>,
    pub pack: Option<crate::pack::Loaded>,
}

/// A finished [`Job`].
pub enum Done {
    Loaded(Box<Start>),
    Saved(Result<Box<Settings>, String>),
    Secret { key: SecretKey, result: Result<(), String> },
    Got { key: SecretKey, result: Result<Option<Secret>, String> },
    /// The background thread could not be started; the job did not run.
    NoThread(&'static str),
}

/// The blocking part of every job. Runs on a background thread in the real window.
pub fn work(file: Option<&SettingsFile>, store: &dyn SecretStore, job: Job) -> Done {
    match job {
        Job::Load(library) => {
            let loaded = file.map_or_else(|| Loaded { settings: Settings::default(), note: None }, SettingsFile::load);
            let id = loaded.settings.meet_id.trim().to_string();
            let lc = if id.is_empty() { Ok(None) } else { store.get(&SecretKey::LiftingCast { meet_id: id }).map_err(|e| e.to_string()) };
            let obs = store.get(&SecretKey::Obs).map_err(|e| e.to_string());
            let pack = crate::pack::choose(&library, loaded.settings.theme_id.as_deref());
            Done::Loaded(Box::new(Start { loaded, lc, obs, pack }))
        }
        Job::Save(settings) => match file {
            None => Done::Saved(Ok(settings)),
            Some(f) => Done::Saved(f.save(&settings).map(|()| settings).map_err(|e| e.to_string())),
        },
        Job::SetSecret(key, value) => {
            let result = store.set(&key, &value).map_err(|e| e.to_string());
            Done::Secret { key, result }
        }
        Job::DeleteSecret(key) => {
            let result = store.delete(&key).map_err(|e| e.to_string());
            Done::Secret { key, result }
        }
        Job::GetSecret(key) => {
            let result = store.get(&key).map_err(|e| e.to_string());
            Done::Got { key, result }
        }
    }
}

pub struct Persist {
    /// `false`: nothing is loaded, saved or stored (headless runs and most tests).
    enabled: bool,
    file: Option<SettingsFile>,
    store: Arc<dyn SecretStore>,
    runner: Runner,
    pub connector: Connector,
    /// Shown once the load is applied (the settings folder could not be found).
    note: Option<String>,
    started: bool,
    /// The load has been applied: changes are tracked and saved from here on.
    ready: bool,
    /// The persisted values as of the last poll.
    current: Settings,
    /// What the last successful save (or the load) holds.
    saved: Settings,
    /// The meet ID and OBS address of the last successful connects.
    meet_id: String,
    obs_address: String,
    /// The pack of the last successful upload (or the loaded `theme_id`).
    theme_id: Option<String>,
    /// The hotkeys `current.hotkeys` holds, so a poll compares them without building the map.
    keys: Bindings,
    /// When the oldest unsaved change was seen (Rune clock).
    dirty_since: Option<f64>,
    last_save_at: Option<f64>,
    save_failed: bool,
    queue: VecDeque<Job>,
    busy: bool,
    tx: Sender<Done>,
    rx: Receiver<Done>,
    /// The credential store answered; `false` after its first failure (memory only from then).
    store_ok: bool,
    /// The meet whose LiftingCast password is saved, if any.
    pub lc_saved: Option<String>,
    /// An OBS password (possibly empty) is saved.
    pub obs_saved: bool,
    /// The meet ID and, in password mode, the password the running LiftingCast session started
    /// with (`None` in public mode: nothing is stored but the meet ID).
    lc_try: Option<(String, Option<Secret>)>,
    /// The address text and password the running OBS session started with.
    obs_try: Option<(String, Secret)>,
    /// The operator changed Auto before the settings arrived, so `auto_on_start` is not applied.
    pub auto_touched: bool,
    /// Settings saves that completed (tests count them).
    #[cfg(test)]
    pub saves: u32,
}

impl Persist {
    fn with(enabled: bool, file: Option<SettingsFile>, store: Arc<dyn SecretStore>, runner: Runner) -> Persist {
        let (tx, rx) = mpsc::channel();
        Persist {
            enabled,
            file,
            store,
            runner,
            connector: Connector::Real,
            note: None,
            started: false,
            ready: false,
            current: Settings::default(),
            saved: Settings::default(),
            meet_id: String::new(),
            obs_address: String::new(),
            theme_id: None,
            keys: Bindings::defaults(),
            dirty_since: None,
            last_save_at: None,
            save_failed: false,
            queue: VecDeque::new(),
            busy: false,
            tx,
            rx,
            store_ok: true,
            lc_saved: None,
            obs_saved: false,
            lc_try: None,
            obs_try: None,
            auto_touched: false,
            #[cfg(test)]
            saves: 0,
        }
    }

    /// No persistence: headless runs, scenes and tests that do not ask for it.
    pub fn off() -> Persist {
        Persist::with(false, None, Arc::new(MemorySecrets::new()), Runner::Thread)
    }

    /// The real window: `%APPDATA%\Stream Desk\settings.json` and Windows Credential Manager.
    pub fn real() -> Persist {
        let (file, note) = match SettingsFile::default_location() {
            Ok(f) => (Some(f), None),
            Err(e) => (None, Some(format!("Settings will not be kept between runs: {e}"))),
        };
        let mut p = Persist::with(true, file, Arc::new(WindowsCredentials::new()), Runner::Thread);
        p.note = note;
        p
    }

    /// A chosen file and store (tests: a temp path and `MemorySecrets`).
    #[cfg(test)]
    pub fn new(file: Option<SettingsFile>, store: Arc<dyn SecretStore>, runner: Runner) -> Persist {
        Persist::with(true, file, store, runner)
    }

    fn enqueue(&mut self, job: Job) {
        if self.enabled {
            self.queue.push_back(job);
        }
    }

    fn enqueue_secret(&mut self, job: Job) {
        if self.store_ok {
            self.enqueue(job);
        }
    }

    /// Starts the next job if none runs. A thread that cannot start answers `Done::NoThread`.
    fn pump(&mut self) {
        if self.busy {
            return;
        }
        let Some(job) = self.queue.pop_front() else { return };
        self.busy = true;
        let (file, store, tx) = (self.file.clone(), Arc::clone(&self.store), self.tx.clone());
        match self.runner {
            Runner::Inline => {
                let _ = tx.send(work(file.as_ref(), store.as_ref(), job));
            }
            Runner::Thread => {
                let what = match job {
                    Job::Load(_) => "load",
                    Job::Save(_) => "save",
                    Job::SetSecret(..) | Job::DeleteSecret(_) | Job::GetSecret(_) => "secret",
                };
                let spawned = std::thread::Builder::new().name("sd-settings".into()).spawn(move || {
                    let _ = tx.send(work(file.as_ref(), store.as_ref(), job));
                });
                if spawned.is_err() {
                    let _ = self.tx.send(Done::NoThread(what));
                }
            }
        }
    }

    /// Copies the persisted values from the app into `current`. True when any changed. No
    /// allocation when nothing did.
    fn sync(&mut self, app_rules: &sd_model::Rules, platform: Option<&str>, camera: Option<&str>, mute: &str, clean: bool, deck: &str) -> bool {
        let c = &mut self.current;
        let mut changed = false;
        if c.rules != *app_rules {
            c.rules = app_rules.clone();
            changed = true;
        }
        if c.meet_id != self.meet_id {
            c.meet_id.clone_from(&self.meet_id);
            changed = true;
        }
        if c.obs_address != self.obs_address {
            c.obs_address.clone_from(&self.obs_address);
            changed = true;
        }
        if c.theme_id != self.theme_id {
            c.theme_id.clone_from(&self.theme_id);
            changed = true;
        }
        // Disconnect forgets the platform list; the last choice is kept.
        if let Some(p) = platform
            && c.platform_id.as_deref() != Some(p)
        {
            c.platform_id = Some(p.to_string());
            changed = true;
        }
        if c.camera_source.as_deref() != camera {
            c.camera_source = camera.map(str::to_string);
            changed = true;
        }
        // "none" (keep room sound) is kept as it is, so it reads back the same.
        if c.venue_mic.as_deref() != Some(mute) {
            c.venue_mic = Some(mute.to_string());
            changed = true;
        }
        if c.clean_replay != clean {
            c.clean_replay = clean;
            changed = true;
        }
        if c.stream_deck_model.as_deref() != Some(deck) {
            c.stream_deck_model = Some(deck.to_string());
            changed = true;
        }
        changed
    }

    /// Copies the audio watch choice into `current` (empty: the default). True when it changed.
    fn sync_watch(&mut self, chosen: Option<&[String]>) -> bool {
        let w = chosen.unwrap_or_default();
        if self.current.watched_audio == w {
            return false;
        }
        self.current.watched_audio = w.to_vec();
        true
    }

    /// Copies "Lift clips", the chosen clip library and "Record a local copy" into `current`.
    /// True when any changed.
    fn sync_clips(&mut self, keep_every: bool, library: Option<&std::path::Path>, record_local: bool) -> bool {
        let c = &mut self.current;
        let library = library.map(|p| p.to_string_lossy().into_owned());
        let changed = c.keep_every_lift != keep_every || c.clip_library != library || c.record_local != record_local;
        if changed {
            (c.keep_every_lift, c.clip_library, c.record_local) = (keep_every, library, record_local);
        }
        changed
    }

    /// Copies "Replay wipe" and "Back to live" into `current`. True when either changed.
    fn sync_wipe(&mut self, on: bool, back: crate::wipe::BackToLive) -> bool {
        let changed = self.current.replay_wipe != on || self.current.back_to_live != back.id();
        if changed {
            self.current.replay_wipe = on;
            self.current.back_to_live = back.id().to_string();
        }
        changed
    }

    /// Copies "Commentator page" and the edited sponsor lists and their logos into `current`.
    /// True when any changed (the lists are a few short names: compared without allocating).
    fn sync_meet_extras(&mut self, commentary: bool, sponsors: &crate::sponsors::Sponsors) -> bool {
        let c = &mut self.current;
        let changed = c.commentary != commentary || c.sponsors != sponsors.saved || c.sponsor_logos != sponsors.saved_logos;
        if changed {
            c.commentary = commentary;
            c.sponsors.clone_from(&sponsors.saved);
            c.sponsor_logos.clone_from(&sponsors.saved_logos);
        }
        changed
    }

    /// Copies the Lifters tab's settings into `current`. True when any changed.
    fn sync_history(&mut self, on_stream: &str, formula: &str, meet_state: &str) -> bool {
        let c = &mut self.current;
        let changed = c.history_on_stream != on_stream || c.best_lifter_formula != formula || c.meet_state != meet_state;
        if changed {
            (c.history_on_stream, c.best_lifter_formula, c.meet_state) = (on_stream.to_string(), formula.to_string(), meet_state.to_string());
        }
        changed
    }

    /// Copies the lifter card rule into `current`. True when it changed.
    fn sync_card(&mut self, on: bool, secs: u32) -> bool {
        let c = &mut self.current;
        let changed = c.lifter_card != on || c.lifter_card_s != secs;
        (c.lifter_card, c.lifter_card_s) = (on, secs);
        changed
    }

    /// Copies "No-lift reasons" into `current`. True when it changed.
    fn sync_reasons(&mut self, table: &sd_settings::reasons::NoLiftReasons) -> bool {
        let changed = self.current.no_lift_reasons != *table;
        if changed {
            self.current.no_lift_reasons.clone_from(table);
        }
        changed
    }

    /// Copies the hotkeys into `current` when they changed. True when they did.
    fn sync_keys(&mut self, keys: &Bindings) -> bool {
        if self.keys == *keys {
            return false;
        }
        self.keys = *keys;
        self.current.hotkeys = keys.to_map();
        true
    }

    /// The settings JSON as it was last saved (tests).
    #[cfg(test)]
    pub fn saved(&self) -> &Settings {
        &self.saved
    }
}

/// Copies the app's persisted values into the snapshot. True when any changed.
fn sync(app: &mut App) -> bool {
    let (rules, lc, form, deck) = (&app.engine.rules, &app.lc, &app.obs_form, &app.deck_model);
    // A session started from `STREAM_DESK_MEET` (or a recording) does not save its platform.
    let platform = if lc.remember && !lc.rec.playing() { lc.platform.as_deref() } else { None };
    let changed = app.persist.sync(rules, platform, form.camera.as_deref(), &form.mute, form.clean_replay, deck);
    let changed = app.persist.sync_watch(app.audio.chosen.as_deref()) || changed;
    let library = app.clips.chosen.then_some(app.clips.library.as_path());
    let changed = app.persist.sync_clips(app.clips.keep_every, library, app.recording.local) || changed;
    let changed = app.persist.sync_meet_extras(app.commentary.on, &app.sponsors) || changed;
    let changed = app.persist.sync_wipe(app.obs_form.replay_wipe, app.obs_form.back_to_live) || changed;
    let l = &app.lifters;
    let changed = app.persist.sync_history(l.on_stream.id(), l.formula.id(), l.meet_state.text.trim()) || changed;
    let changed = app.persist.sync_card(l.card, l.card_s) || changed;
    let changed = app.persist.sync_reasons(&app.reasons.table) || changed;
    app.persist.sync_keys(&app.hotkeys.bindings) || changed
}

/// From `on_ready` (real window) or a test: queues the load. Runs once.
pub fn start(app: &mut App) {
    let p = &mut app.persist;
    if !p.enabled || p.started {
        return;
    }
    p.started = true;
    let library = Box::new(app.packs.library.clone());
    let p = &mut app.persist;
    p.enqueue(Job::Load(library));
    p.pump();
}

/// The credential store failed: say so once, then keep passwords in memory only.
fn store_failed(app: &mut App, why: &str) {
    if !app.persist.store_ok {
        return;
    }
    app.persist.store_ok = false;
    app.persist.lc_saved = None;
    app.persist.obs_saved = false;
    app.persist.queue.retain(|j| !matches!(j, Job::SetSecret(..) | Job::DeleteSecret(_) | Job::GetSecret(_)));
    app.say(format!("Saved passwords are not available ({}). Passwords are kept for this session only.", why.trim_end_matches('.')));
}

/// Applies loaded settings and saved passwords, makes the chosen theme pack active, then starts
/// the saved connections (OBS with that pack's slate and layout).
pub fn apply(app: &mut App, start: Start, clock: f64) {
    let Start { loaded, lc, obs, pack } = start;
    if let Some(n) = app.persist.note.take() {
        app.say(n);
    }
    if let Some(n) = loaded.note {
        app.say(n);
    }
    let s = loaded.settings;
    app.engine.rules = s.rules.clone();
    if !app.persist.auto_touched {
        app.engine.desk.auto = s.rules.auto_on_start;
    }
    let meet_id = s.meet_id.trim().to_string();
    if app.lc.meet_id.text.trim().is_empty() && !meet_id.is_empty() {
        app.lc.meet_id.replace_text(&meet_id);
    }
    if app.lc.platform.is_none() {
        app.lc.platform.clone_from(&s.platform_id);
    }
    if app.obs_form.address.text.trim() == DEFAULT_OBS_ADDRESS && !s.obs_address.trim().is_empty() {
        app.obs_form.address.replace_text(s.obs_address.trim());
    }
    if app.obs_form.camera.is_none() {
        app.obs_form.camera.clone_from(&s.camera_source);
    }
    if let Some(m) = s.venue_mic.as_deref().filter(|m| !m.is_empty())
        && app.obs_form.mute == DEFAULT_MUTE
    {
        app.obs_form.mute = m.to_string();
    }
    // Like the mic: only while the choice is still its default (camera only).
    if app.obs_form.clean_replay {
        app.obs_form.clean_replay = s.clean_replay;
    }
    if app.obs_form.replay_wipe {
        app.obs_form.replay_wipe = s.replay_wipe;
    }
    if app.obs_form.back_to_live == crate::wipe::BackToLive::Grow {
        app.obs_form.back_to_live = crate::wipe::BackToLive::from_id(&s.back_to_live);
    }
    if let Some(d) = s.stream_deck_model.as_deref().filter(|d| !d.is_empty()) {
        app.deck_model = d.to_string();
    }
    // Unknown ids and key names in the file are left out; the file keeps them until a change.
    app.hotkeys.bindings = Bindings::from_map(&s.hotkeys);
    app.persist.keys = app.hotkeys.bindings;
    // Like the mic: only while the operator has not chosen yet.
    if app.audio.chosen.is_none() && !s.watched_audio.is_empty() {
        app.audio.chosen = Some(s.watched_audio.clone());
    }
    // Off by default; a saved On is taken unless the operator has switched it already.
    app.clips.keep_every |= s.keep_every_lift;
    app.recording.local |= s.record_local;
    if !app.clips.chosen
        && let Some(dir) = s.clip_library.as_deref().map(str::trim).filter(|d| !d.is_empty())
    {
        app.clips.library = std::path::PathBuf::from(dir);
        app.clips.chosen = true;
    }
    // Before the pack is chosen, so the overlay gets the edited names with it.
    crate::sponsors::loaded(app, s.sponsors.clone(), s.sponsor_logos.clone());
    // Off by default; a saved On is taken unless the operator has switched it already.
    app.commentary.on |= s.commentary;
    // The Lifters tab's settings, while they are still their defaults.
    if app.lifters.on_stream == crate::lifters::OnStream::High {
        app.lifters.on_stream = crate::lifters::OnStream::from_id(&s.history_on_stream);
    }
    if app.lifters.formula == crate::lifters::FormulaChoice::Dots {
        app.lifters.formula = crate::lifters::FormulaChoice::from_id(&s.best_lifter_formula);
    }
    if app.lifters.meet_state.text.trim() == "TX" && !s.meet_state.trim().is_empty() {
        app.lifters.meet_state.replace_text(s.meet_state.trim());
    }
    app.lifters.card = s.lifter_card;
    app.lifters.card_s = s.lifter_card_s.clamp(crate::ui::automation::CARD_MIN_S, crate::ui::automation::CARD_MAX_S);
    // Like the Lifters tab's: only while the operator has not changed it yet.
    if app.reasons.table == sd_settings::reasons::NoLiftReasons::default() {
        crate::reasons::loaded(app, &s.no_lift_reasons);
    }
    let p = &mut app.persist;
    p.meet_id = meet_id.clone();
    p.obs_address = s.obs_address.clone();
    p.theme_id.clone_from(&s.theme_id);
    p.current = s.clone();
    p.ready = true;
    sync(app);
    // What was applied counts as saved: the file is only written once something changes.
    app.persist.saved = app.persist.current.clone();
    crate::pack::chosen(app, pack, clock);
    // A saved On starts the commentator listener now (the overlay server started before the load).
    crate::commentary::launch(app);

    let lc = lc.unwrap_or_else(|e| {
        store_failed(app, &e);
        None
    });
    let obs = obs.unwrap_or_else(|e| {
        store_failed(app, &e);
        None
    });
    // The meet ID alone reconnects (the public copy); a saved password, for a meet that is not
    // public, is filled in and its disclosure opened so it is plain which mode is used.
    let same_meet = !meet_id.is_empty() && crate::lc_link::meet_id_from(&app.lc.meet_id.text).as_deref() == Some(meet_id.as_str());
    if let Some(pw) = lc
        && same_meet
    {
        app.persist.lc_saved = Some(meet_id.clone());
        if app.lc.password.text.is_empty() {
            app.lc.password.replace_text(pw.expose());
            app.lc.password_open = true;
        }
    }
    let mut obs_ready = false;
    if let Some(pw) = obs {
        app.persist.obs_saved = true;
        if app.obs_form.password.text.is_empty() {
            app.obs_form.password.replace_text(pw.expose());
            obs_ready = true;
        }
    }
    if s.obs_connect_on_start && obs_ready && app.out.real.is_none() {
        app.say("Reconnecting to OBS with the saved settings.");
        connect_obs(app);
    }
    if s.reconnect_meet_on_start && same_meet && !app.lc.running() && !app.lc.rec.playing() && !app.lc.rec.opening() {
        app.say(format!("Reconnecting to LiftingCast meet {meet_id} with the saved settings."));
        connect_lc(app, clock);
    }
}

fn connect_obs(app: &mut App) {
    match app.persist.connector {
        Connector::Real => crate::obs::connect(app),
        Connector::Record { lc, obs } => {
            app.persist.connector = Connector::Record { lc, obs: obs + 1 };
            if let Ok((host, port)) = crate::obs::parse_address(&app.obs_form.address.text) {
                crate::obs::begin(app, crate::obs::Sink::recorder(), format!("{host}:{port}"));
            }
        }
    }
}

fn connect_lc(app: &mut App, clock: f64) {
    match app.persist.connector {
        Connector::Real => crate::lc::connect(app, clock),
        Connector::Record { lc, obs } => {
            app.persist.connector = Connector::Record { lc: lc + 1, obs };
            crate::lc::connect_with(app, clock, |_| None);
        }
    }
}

fn finish(app: &mut App, done: Done, clock: f64) {
    match done {
        Done::Loaded(start) => apply(app, *start, clock),
        Done::Saved(Ok(s)) => {
            let p = &mut app.persist;
            p.saved = *s;
            p.save_failed = false;
            #[cfg(test)]
            {
                p.saves += 1;
            }
            if p.current != p.saved && p.dirty_since.is_none() {
                p.dirty_since = Some(clock);
            }
        }
        Done::Saved(Err(e)) => {
            // Retried on the next change, not in a loop.
            if !app.persist.save_failed {
                app.persist.save_failed = true;
                app.say(format!("Settings could not be saved: {e}"));
            }
        }
        Done::Secret { key, result: Err(e) } => {
            if key == SecretKey::Obs {
                app.persist.obs_saved = false;
            }
            store_failed(app, &e);
        }
        Done::Secret { result: Ok(()), .. } => {}
        Done::Got { key, result: Ok(found) } => crate::attempt_live::key_loaded(app, &key, found),
        Done::Got { result: Err(e), .. } => store_failed(app, &e),
        Done::NoThread(what) => match what {
            "load" => {
                app.say("Settings could not be loaded: no background thread. They will not be saved in this run.");
                crate::pack::chosen(app, None, clock);
            }
            "save" => {
                if !app.persist.save_failed {
                    app.persist.save_failed = true;
                    app.say("Settings could not be saved: no background thread.");
                }
            }
            _ => store_failed(app, "no background thread"),
        },
    }
}

/// From `dispatch::poll`: applies finished work, marks changes dirty, starts a due save and the
/// next job. Returns whether anything shown changed, and when to poll again.
pub fn poll(app: &mut App, clock: f64) -> (bool, Option<f64>) {
    if !app.persist.enabled {
        return (false, None);
    }
    let log_before = (app.engine.desk.log.len(), app.engine.desk.log.first().map(|l| l.text.len()));
    let mut changed = drain(app, clock);
    if app.persist.ready && sync(app) {
        app.persist.dirty_since.get_or_insert(clock);
    }
    let p = &mut app.persist;
    let due = p.dirty_since.map(|d| p.last_save_at.map_or(d, |l| l + SAVE_GAP_S).max(d + SAVE_GAP_S));
    if p.ready
        && !p.busy
        && p.queue.is_empty()
        && let Some(due) = due
        && clock >= due
    {
        p.queue.push_back(Job::Save(Box::new(p.current.clone())));
        p.last_save_at = Some(clock);
        p.dirty_since = None;
    }
    app.persist.pump();
    // Inline work (tests) has already answered.
    changed |= drain(app, clock);
    let p = &app.persist;
    let wake = if p.busy || !p.queue.is_empty() {
        Some(clock + WORK_WAKE_S)
    } else {
        p.dirty_since.map(|d| p.last_save_at.map_or(d, |l| l + SAVE_GAP_S).max(d + SAVE_GAP_S))
    };
    changed |= (app.engine.desk.log.len(), app.engine.desk.log.first().map(|l| l.text.len())) != log_before;
    (changed, wake)
}

/// Applies every finished job. True when one landed (the load changes what is shown).
fn drain(app: &mut App, clock: f64) -> bool {
    let mut any = false;
    while let Ok(done) = app.persist.rx.try_recv() {
        app.persist.busy = false;
        any |= matches!(done, Done::Loaded(_));
        finish(app, done, clock);
        app.persist.pump();
    }
    any
}

// ------------------------------------------------------------ hooks from the sessions

/// `lc::connect` started a session with this meet ID: in public mode (`public`) nothing else,
/// otherwise with the password in the field.
pub fn lc_trying(app: &mut App, meet_id: &str, public: bool) {
    if app.persist.enabled {
        let pw = (!public).then(|| Secret::new(app.lc.password.text.clone()));
        app.persist.lc_try = Some((meet_id.to_string(), pw));
    }
}

/// The LiftingCast session reported Live: the first time, its meet ID is kept, and in password
/// mode its password. Public mode stores no credential.
pub fn lc_live(app: &mut App) {
    let p = &mut app.persist;
    let Some((meet_id, pw)) = p.lc_try.take() else { return };
    p.meet_id.clone_from(&meet_id);
    if let Some(pw) = pw
        && p.store_ok
    {
        p.lc_saved = Some(meet_id.clone());
        p.enqueue_secret(Job::SetSecret(SecretKey::LiftingCast { meet_id }, pw));
    }
}

/// The LiftingCast session failed (wrong password, no such meet, stopped): nothing is stored.
pub fn lc_failed(app: &mut App) {
    app.persist.lc_try = None;
}

/// `obs::begin` started a session with the OBS tab's address and password.
pub fn obs_trying(app: &mut App) {
    if app.persist.enabled {
        let f = &app.obs_form;
        app.persist.obs_try = Some((f.address.text.trim().to_string(), Secret::new(f.password.text.clone())));
    }
}

/// OBS reported Connected: the session's address and password are kept. A wrong password
/// never gets here, so it never replaces a saved one.
pub fn obs_connected(app: &mut App) {
    let p = &mut app.persist;
    let Some((address, pw)) = p.obs_try.take() else { return };
    p.obs_address = address;
    if p.store_ok {
        p.obs_saved = true;
        p.enqueue_secret(Job::SetSecret(SecretKey::Obs, pw));
    }
}

/// A theme pack upload succeeded: its id is saved as `theme_id`.
pub fn theme_loaded(app: &mut App, id: &str) {
    app.persist.theme_id = Some(id.to_string());
}

/// The settings as they stand now, as the file would hold them ("Export settings").
pub fn snapshot(app: &mut App) -> Settings {
    sync(app);
    app.persist.current.clone()
}

/// "Import settings" confirmed (`settings_io.rs`): the values kept only here (the meet, OBS
/// address and theme pack of the last connects, and the start-up switches) take the imported
/// ones, and the file is saved with the next poll.
pub fn imported(app: &mut App, s: &Settings, clock: f64) {
    let p = &mut app.persist;
    p.meet_id.clone_from(&s.meet_id);
    p.obs_address.clone_from(&s.obs_address);
    p.theme_id.clone_from(&s.theme_id);
    let c = &mut p.current;
    c.platform_id.clone_from(&s.platform_id);
    c.liftingcast_base_url.clone_from(&s.liftingcast_base_url);
    (c.reconnect_meet_on_start, c.obs_connect_on_start) = (s.reconnect_meet_on_start, s.obs_connect_on_start);
    if p.ready {
        p.dirty_since.get_or_insert(clock);
    }
}

/// Disconnect keeps the LiftingCast password field filled when that meet's password is saved.
pub fn lc_password_saved(app: &App) -> bool {
    app.persist.lc_saved.as_deref().is_some_and(|id| crate::lc_link::meet_id_from(&app.lc.meet_id.text).as_deref() == Some(id))
}

/// "Forget saved password" on Meet setup.
pub fn forget_lc(app: &mut App) {
    let Some(meet_id) = app.persist.lc_saved.take() else { return };
    app.persist.lc_try = None;
    app.persist.enqueue_secret(Job::DeleteSecret(SecretKey::LiftingCast { meet_id }));
    app.lc.password.clear();
    app.say("Saved LiftingCast password removed from this laptop.");
}

/// Reads a meet's saved Attempt key (the answer goes to `attempt_live::key_loaded`).
pub fn load_attempt_key(app: &mut App, meet_id: &str) {
    app.persist.enqueue_secret(Job::GetSecret(SecretKey::Attempt { meet_id: meet_id.to_string() }));
    app.persist.pump();
}

/// Attempt accepted this meet's key: it is kept in Windows Credential Manager, never in the
/// settings file. False when nothing can be stored.
pub fn store_attempt_key(app: &mut App, meet_id: &str, key: Secret) -> bool {
    if !app.persist.enabled || !app.persist.store_ok {
        return false;
    }
    app.persist.enqueue_secret(Job::SetSecret(SecretKey::Attempt { meet_id: meet_id.to_string() }, key));
    app.persist.pump();
    true
}

/// "Forget saved password" on the OBS tab.
pub fn forget_obs(app: &mut App) {
    if !app.persist.obs_saved {
        return;
    }
    app.persist.obs_saved = false;
    app.persist.obs_try = None;
    app.persist.enqueue_secret(Job::DeleteSecret(SecretKey::Obs));
    app.obs_form.password.clear();
    app.say("Saved OBS password removed from this laptop.");
}
