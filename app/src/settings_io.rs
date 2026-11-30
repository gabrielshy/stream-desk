//! Meet setup's "This computer" block: moving the settings to another laptop
//! (`sd_settings::transfer`).
//!
//! "Export settings" asks for a folder (Documents when the folder dialog cannot open) and writes
//! `Stream Desk settings <YYYY-MM-DD>.json` there: every setting, hotkeys, rules, sponsor names and
//! the theme pack id included, without passwords (never in the settings) or the clip library
//! folder. "Import settings" asks for a file, which is read and checked on a thread with the theme
//! pack it names (when this computer has it); the block then shows in one line what would change,
//! and Confirm applies it, keeping this computer's passwords, folder paths and window size. A file
//! from a newer version, a damaged one or one that is not a settings file is refused with a plain
//! line. Every file read and write runs on a short-lived thread; [`poll`] collects the result.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, TryRecvError};

use rune::{FileDialogOptions, Tx};
use sd_model::Link;
use sd_settings::Settings;
use sd_settings::transfer;

use crate::state::App;

/// How often a running export or import is looked at (Rune seconds).
const WAKE_S: f64 = 0.1;

/// The caption under the buttons: exactly what is not exported.
pub const CAPTION: &str = "Passwords are not exported. Enter the OBS password again on the other computer. The clip library folder stays as each computer has it.";

/// An import read and checked, waiting for Confirm.
pub struct Pending {
    /// The imported settings merged over this computer's.
    pub settings: Box<Settings>,
    /// What would change, in one line.
    pub summary: String,
    /// The theme pack the file names, read from this computer's library (`None`: not here).
    pack: Option<crate::pack::Loaded>,
    /// The file name, for the log.
    file: String,
}

enum Done {
    Exported(Result<PathBuf, String>),
    /// The settings, the pack they name, and how many of their sponsor logos this computer lacks.
    Read { file: String, result: Result<Box<(Settings, Option<crate::pack::Loaded>, usize)>, String> },
}

#[derive(Default)]
pub struct Transfer {
    work: Option<Receiver<Done>>,
    pub pending: Option<Pending>,
    /// The last result: its colour and line.
    pub status: Option<(Link, String)>,
}

impl Transfer {
    pub fn busy(&self) -> bool {
        self.work.is_some()
    }
}

fn documents() -> PathBuf {
    std::env::var_os("USERPROFILE").filter(|p| !p.is_empty()).map(|p| PathBuf::from(p).join("Documents")).unwrap_or_default()
}

/// Starts `job` on a thread; its answer is collected by [`poll`].
fn run(app: &mut App, job: impl FnOnce() -> Done + Send + 'static) {
    let (tx, rx) = mpsc::channel();
    let spawned = std::thread::Builder::new().name("sd-settings-transfer".into()).spawn(move || {
        let _ = tx.send(job());
    });
    match spawned {
        Ok(_) => app.transfer.work = Some(rx),
        Err(e) => app.transfer.status = Some((Link::Down, format!("Could not start: {e}."))),
    }
}

/// Writes the export into `dir` on a thread.
pub fn export_to(app: &mut App, dir: PathBuf) {
    if app.transfer.busy() {
        return;
    }
    let settings = crate::persist::snapshot(app);
    let date = crate::clips::wall_now().0;
    run(app, move || Done::Exported(transfer::write_export(&dir, &date, &settings).map_err(|e| e.to_string())));
}

/// "Export settings": a folder dialog, then [`export_to`]. When the dialog cannot open, Documents.
pub fn export_pressed(app: &mut App, tx: &mut Tx) {
    if app.transfer.busy() {
        return;
    }
    let directory = Some(documents()).filter(|d| d.is_dir());
    let options = FileDialogOptions { title: "Choose where to save the settings file".into(), directory, ..Default::default() };
    tx.open_folder(options, |a: &mut App, result, _: &mut Tx| match result {
        Ok(Some(dir)) => export_to(a, dir),
        Ok(None) => {}
        Err(_) => export_to(a, documents()),
    });
}

/// Reads and checks `path` on a thread, with the theme pack it names.
pub fn import_from(app: &mut App, path: PathBuf) {
    if app.transfer.busy() {
        return;
    }
    app.transfer.pending = None;
    let library = app.packs.library.clone();
    let logo_dir = app.sponsors.dir.clone();
    let file = path.file_name().map_or_else(|| path.display().to_string(), |n| n.to_string_lossy().into_owned());
    run(app, move || {
        let result = transfer::read_import(Path::new(&path)).map_err(|e| e.to_string()).map(|s| {
            let id = s.theme_id.clone();
            let pack = id.as_deref().and_then(|id| crate::pack::choose(&library, Some(id)).filter(|l| l.pack.manifest.id == id));
            let missing = crate::sponsors::missing_logos(&s.sponsor_logos, logo_dir.as_deref());
            Box::new((s, pack, missing))
        });
        Done::Read { file, result }
    });
}

/// "Import settings": a file dialog, then [`import_from`].
pub fn import_pressed(app: &mut App, tx: &mut Tx) {
    if app.transfer.busy() {
        return;
    }
    let options = FileDialogOptions { title: "Choose a Stream Desk settings file".into(), ..Default::default() }.filter("Stream Desk settings", &["json"]);
    tx.open_file(options, |a: &mut App, result, _: &mut Tx| match result {
        Ok(Some(path)) => import_from(a, path),
        Ok(None) => {}
        Err(e) => a.say(format!("The file dialog did not open: {e}.")),
    });
}

/// Confirm: the imported settings take effect and are saved.
pub fn confirm(app: &mut App, clock: f64) {
    let Some(p) = app.transfer.pending.take() else { return };
    let Pending { settings, pack, file, .. } = p;
    let s = *settings;
    app.engine.rules = s.rules.clone();
    app.hotkeys.bindings = crate::hotkeys::Bindings::from_map(&s.hotkeys);
    // A file with no meet or OBS address (never connected there) leaves this computer's.
    if !app.lc.running() && !app.lc.rec.playing() && !s.meet_id.trim().is_empty() {
        app.lc.meet_id.replace_text(s.meet_id.trim());
        app.lc.platform.clone_from(&s.platform_id);
    }
    if app.out.real.is_none() {
        if !s.obs_address.trim().is_empty() {
            app.obs_form.address.replace_text(s.obs_address.trim());
        }
        app.obs_form.camera.clone_from(&s.camera_source);
        if let Some(m) = s.venue_mic.as_deref().filter(|m| !m.is_empty()) {
            app.obs_form.mute = m.to_string();
        }
    }
    app.obs_form.clean_replay = s.clean_replay;
    app.obs_form.replay_wipe = s.replay_wipe;
    app.obs_form.back_to_live = crate::wipe::BackToLive::from_id(&s.back_to_live);
    if let Some(d) = s.stream_deck_model.as_deref().filter(|d| !d.is_empty()) {
        app.deck_model = d.to_string();
    }
    app.audio.chosen = (!s.watched_audio.is_empty()).then(|| s.watched_audio.clone());
    app.clips.keep_every = s.keep_every_lift;
    app.recording.local = s.record_local;
    crate::sponsors::replaced(app, s.sponsors.clone(), s.sponsor_logos.clone());
    crate::commentary::set(app, s.commentary);
    app.lifters.on_stream = crate::lifters::OnStream::from_id(&s.history_on_stream);
    app.lifters.formula = crate::lifters::FormulaChoice::from_id(&s.best_lifter_formula);
    if !s.meet_state.trim().is_empty() {
        app.lifters.meet_state.replace_text(s.meet_state.trim());
    }
    app.lifters.card = s.lifter_card;
    app.lifters.card_s = s.lifter_card_s.clamp(crate::ui::automation::CARD_MIN_S, crate::ui::automation::CARD_MAX_S);
    crate::reasons::loaded(app, &s.no_lift_reasons);
    crate::persist::imported(app, &s, clock);
    let pack_here = s.theme_id.is_none() || pack.is_some();
    if let Some(l) = pack {
        let same = app.packs.active.as_ref().is_some_and(|a| a.manifest.id == l.pack.manifest.id);
        if !same {
            crate::pack::activate(app, l, clock);
        }
    }
    let mut line = format!("Settings imported from {file}.");
    if app.lc.running() || app.out.real.is_some() {
        line.push_str(" The connections in use were left as they are.");
    }
    if !pack_here {
        line.push_str(" Upload the theme pack on this computer too.");
    }
    app.say(line.clone());
    app.transfer.status = Some((Link::Ok, line));
}

/// A file read and checked: merged over this computer's settings, waiting for Confirm with the
/// line saying what would change.
pub fn review(app: &mut App, file: String, imported: Settings, pack: Option<crate::pack::Loaded>) {
    let local = crate::persist::snapshot(app);
    let merged = transfer::merge(&local, imported);
    let summary = transfer::changes(&local, &merged);
    app.transfer.status = None;
    app.transfer.pending = Some(Pending { settings: Box::new(merged), summary, pack, file });
}

pub fn cancel(app: &mut App) {
    if app.transfer.pending.take().is_some() {
        app.transfer.status = None;
    }
}

/// From `dispatch::poll`: a finished export or import. Returns whether anything shown changed,
/// and when to poll again.
pub fn poll(app: &mut App, clock: f64) -> (bool, Option<f64>) {
    let Some(rx) = &app.transfer.work else { return (false, None) };
    let done = match rx.try_recv() {
        Ok(d) => d,
        Err(TryRecvError::Empty) => return (false, Some(clock + WAKE_S)),
        Err(TryRecvError::Disconnected) => Done::Exported(Err("the background work stopped".into())),
    };
    app.transfer.work = None;
    match done {
        Done::Exported(Ok(path)) => {
            let line = format!("Settings exported to {}.", path.display());
            app.say(line.clone());
            app.transfer.status = Some((Link::Ok, line));
        }
        Done::Exported(Err(e)) => {
            let line = format!("Settings not exported. {}", crate::obs::sentence(&e));
            app.say(line.clone());
            app.transfer.status = Some((Link::Down, line));
        }
        Done::Read { file, result: Ok(read) } => {
            let (imported, pack, missing) = *read;
            review(app, file, imported, pack);
            // Only the logos' names travel; those sponsors show their names until a logo is chosen.
            if let Some(p) = app.transfer.pending.as_mut().filter(|_| missing > 0) {
                let n = if missing == 1 { "1 sponsor logo is".to_string() } else { format!("{missing} sponsor logos are") };
                p.summary.push_str(&format!(" {n} not on this computer; those sponsors show their names until a logo is chosen here."));
            }
        }
        Done::Read { file, result: Err(e) } => {
            let line = format!("{file} was not imported. {e}");
            app.say(line.clone());
            app.transfer.status = Some((Link::Down, line));
        }
    }
    (true, None)
}
