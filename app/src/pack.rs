//! The theme pack the app uses, on top of `sd_theme`: the library of installed packs, which one
//! is active, uploading a zip, and what the Meet setup tab shows of it.
//!
//! Packs live in the themes folder next to the settings file (`%APPDATA%\Stream Desk\themes\<id>`,
//! [`Library::real`]; tests use a temp folder). The active pack is chosen once at start, inside
//! the settings load (`persist::work`, off the UI thread), because it needs `theme_id`: that pack
//! if it is installed and passes its check, else the first installed pack that passes, else (for
//! development only) the repo's `theme-packs/demo`, else none.
//!
//! All file work (`check_dir`, `import_zip`, `list`, reading the slate's bytes) happens in
//! [`choose`] and [`import`], which never run on the UI thread in the real window: the start
//! choice runs on the settings thread, an upload on its own short-lived thread
//! ([`Runner::Thread`]); tests run them inline. [`poll`] (from `dispatch::poll`) applies the
//! results and hands the slate's bytes to Rune's `ImageCache`, which decodes them on its worker.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};

use rune::{Image, ImageCache};
use sd_model::Scene;
use sd_theme::{Finding, Level, Manifest, Report};

use crate::persist::Runner;
use crate::state::App;

/// The dev theme pack, relative to the repo root.
pub const PACK: &str = "theme-packs/demo";
/// How often an upload's result is checked for while it runs.
const WORK_WAKE_S: f64 = 0.05;

/// Where packs are installed, and whether the repo's dev pack may stand in when none is.
#[derive(Clone, Debug, Default)]
pub struct Library {
    /// `None`: no themes folder (APPDATA is not set, or headless runs and tests that set none).
    pub dir: Option<PathBuf>,
    pub dev_fallback: bool,
}

impl Library {
    /// `%APPDATA%\Stream Desk\themes`, the settings file's folder. Reads an environment variable
    /// only; nothing on disk.
    pub fn real() -> Library {
        let dir = sd_settings::SettingsFile::default_location().ok().and_then(|f| f.path().parent().map(|p| p.join("themes")));
        Library { dir, dev_fallback: true }
    }

    /// A chosen folder and no dev pack (tests).
    #[cfg(test)]
    pub fn at(dir: &Path) -> Library {
        Library { dir: Some(dir.to_path_buf()), dev_fallback: false }
    }
}

/// A pack that passed its check, as the app holds it.
#[derive(Clone, Debug)]
pub struct Active {
    /// The pack's folder, absolute (OBS is given the slate inside it).
    pub dir: PathBuf,
    pub manifest: Manifest,
    /// Its check: no Error, maybe Warnings.
    pub report: Report,
    /// In the library (`false`: the repo's dev pack standing in).
    pub installed: bool,
    /// Files in its folder, counted when it was read (tells two packs of one name apart).
    pub files: usize,
}

impl Active {
    /// The pack's name, else its id.
    pub fn name(&self) -> &str {
        if self.manifest.name.is_empty() { &self.manifest.id } else { &self.manifest.name }
    }

    /// The safe slate inside the pack, as an absolute path.
    pub fn slate_path(&self) -> PathBuf {
        self.manifest.safe_slate.split(['/', '\\']).filter(|c| !c.is_empty()).fold(self.dir.clone(), |p, c| p.join(c))
    }

    /// "Riverside Barbell Club, Riverside Arena, December 19, 2026", leaving out what the pack does not say.
    pub fn meet_line(&self) -> String {
        let m = &self.manifest.meet;
        let date = long_date(&m.date);
        [m.host.as_str(), m.venue.as_str(), date.as_str()].iter().filter(|s| !s.is_empty()).copied().collect::<Vec<_>>().join(", ")
    }

    /// Scene labels in the pack's order; unknown ids as written.
    pub fn scene_labels(&self) -> Vec<String> {
        self.manifest.scenes.iter().map(|s| scene_label(s)).collect()
    }
}

/// The overlay size and the replay windows OBS setup lays out against: the active pack's, or
/// the defaults without one. A size with a zero side is not usable and takes the default.
pub fn obs_layout(pack: Option<&Active>) -> ((u32, u32), sd_obs::Rect, sd_obs::Rect) {
    let Some(p) = pack else { return (sd_obs::OVERLAY_SIZE, sd_obs::CLIP_WINDOW, sd_obs::CAMERA_WINDOW) };
    let [w, h] = p.manifest.resolution;
    let size = if w > 0 && h > 0 { (w, h) } else { sd_obs::OVERLAY_SIZE };
    let rect = |r: sd_theme::Rect| sd_obs::Rect::new(r.x, r.y, r.w, r.h);
    (size, rect(p.manifest.replay.clip_window), rect(p.manifest.replay.camera_window))
}

/// A pack read off the UI thread: the pack and its slate's bytes.
pub struct Loaded {
    pub pack: Active,
    pub slate: Option<Vec<u8>>,
}

/// A pack from a passing report. Blocking (reads the slate).
fn loaded(dir: &Path, report: Report, installed: bool) -> Result<Loaded, Box<Report>> {
    let Some(manifest) = report.manifest.clone().filter(|_| report.passes()) else { return Err(Box::new(report)) };
    let dir = std::path::absolute(dir).unwrap_or_else(|_| dir.to_path_buf());
    let files = count_files(&dir, 0);
    let pack = Active { dir, manifest, report, installed, files };
    let slate = std::fs::read(pack.slate_path()).ok();
    Ok(Loaded { pack, slate })
}

/// Files under `dir`, folders followed at most 8 deep; unreadable entries are skipped. Blocking.
fn count_files(dir: &Path, depth: u32) -> usize {
    let Ok(entries) = std::fs::read_dir(dir) else { return 0 };
    entries
        .flatten()
        .map(|e| match e.file_type() {
            Ok(t) if t.is_dir() && depth < 8 => count_files(&e.path(), depth + 1),
            Ok(t) if t.is_file() => 1,
            _ => 0,
        })
        .sum()
}

/// Checks the unpacked pack in `dir` and reads its slate. Blocking.
pub fn load_dir(dir: &Path, installed: bool) -> Result<Loaded, Box<Report>> {
    loaded(dir, sd_theme::check_dir(dir), installed)
}

/// The dev pack from the current directory, else from the executable's ancestors
/// (`target/debug/stream-desk.exe` sits three levels under the repo). Blocking.
pub fn find_dev() -> Option<PathBuf> {
    let here = std::env::current_dir().ok().map(|d| d.join(PACK));
    let exe = std::env::current_exe().ok();
    let ancestors = exe.iter().flat_map(|e| e.ancestors().skip(1)).map(|d| d.join(PACK));
    here.into_iter().chain(ancestors).find(|p| p.join("theme.json").is_file())
}

/// A pack id as `sd_theme` allows them, so a settings file can never name a folder outside the
/// library.
fn plain_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 64 && id.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

/// The start choice. Blocking: runs on the settings thread.
pub fn choose(lib: &Library, theme_id: Option<&str>) -> Option<Loaded> {
    if let Some(dir) = &lib.dir {
        if let Some(id) = theme_id.map(str::trim).filter(|id| plain_id(id))
            && let Ok(l) = load_dir(&dir.join(id), true)
        {
            return Some(l);
        }
        for p in sd_theme::list(dir).into_iter().filter(|p| p.ok) {
            if let Ok(l) = load_dir(&p.dir, true) {
                return Some(l);
            }
        }
    }
    if lib.dev_fallback { find_dev().and_then(|d| load_dir(&d, false).ok()) } else { None }
}

fn error(text: impl Into<String>) -> Finding {
    Finding { level: Level::Error, text: text.into() }
}

/// Imports `zip` into the library. On failure, the Error findings to show. Blocking.
pub fn import(lib: &Library, zip: &Path) -> Result<Loaded, Vec<Finding>> {
    let Some(dir) = &lib.dir else {
        return Err(vec![error("There is no themes folder on this laptop (APPDATA is not set), so the pack cannot be kept.")]);
    };
    let errors = |r: Box<Report>| r.errors().cloned().collect::<Vec<_>>();
    match sd_theme::import_zip(zip, dir) {
        Ok(imp) => loaded(&imp.dir, imp.report, true).map_err(errors),
        Err(sd_theme::Error::Rejected(report)) => Err(errors(report)),
        Err(e) => Err(vec![error(format!("{}.", e.to_string().trim_end_matches('.')))]),
    }
}

/// The upload under the Theme pack section.
#[derive(Clone, Debug, PartialEq)]
pub enum Upload {
    Idle,
    /// The zip's file name.
    Importing(String),
    /// The last zip was not loaded: its name and the Error findings. Nothing changed.
    Rejected { zip: String, errors: Vec<Finding> },
}

struct Done {
    zip: String,
    result: Result<Loaded, Vec<Finding>>,
}

pub struct Packs {
    pub library: Library,
    pub runner: Runner,
    /// The start choice has landed (with the settings load in the real window).
    pub chosen: bool,
    pub active: Option<Active>,
    pub upload: Upload,
    /// The active pack's slate bytes, waiting for the image cache.
    slate_bytes: Option<Vec<u8>>,
    /// The active pack's slate, decoding or decoded.
    slate: Option<Image>,
    slate_ready: bool,
    /// A pack was uploaded since OBS's "SD Safe Slate" was last set up: the amber line shows.
    pub obs_slate_stale: bool,
    /// Run "Set up OBS for me" as soon as the OBS session (re)connects.
    pub repair_pending: bool,
    /// Reload OBS's "SD Overlay" once connected and any setup has finished (`obs_pack.rs`).
    pub refresh_pending: bool,
    /// "Loaded demo.zip at 14:05.": the last upload that became active, until the next upload.
    pub loaded_note: Option<String>,
    tx: Sender<Done>,
    rx: Receiver<Done>,
}

impl Packs {
    pub fn new() -> Packs {
        let (tx, rx) = mpsc::channel();
        Packs {
            library: Library::default(),
            runner: Runner::Thread,
            chosen: false,
            active: None,
            upload: Upload::Idle,
            slate_bytes: None,
            slate: None,
            slate_ready: false,
            obs_slate_stale: false,
            repair_pending: false,
            refresh_pending: false,
            loaded_note: None,
            tx,
            rx,
        }
    }

    pub fn importing(&self) -> bool {
        matches!(self.upload, Upload::Importing(_))
    }
}

/// The slate to draw: the active pack's once decoded, the built-in one without a pack.
pub fn slate_image(app: &App) -> Option<&Image> {
    match &app.packs.active {
        Some(_) => app.packs.slate.as_ref().filter(|_| app.packs.slate_ready),
        None => app.slate.as_ref(),
    }
}

/// Hands waiting slate bytes to the cache and notes when the decode finished. True when what
/// the view shows changed.
fn advance_slate(app: &mut App) -> bool {
    let p = &mut app.packs;
    if let Some(cache) = &app.images
        && let Some(bytes) = p.slate_bytes.take()
    {
        p.slate = Some(cache.load(bytes));
    }
    let ready = p.slate.as_ref().is_some_and(|i| i.is_ready() && i.error().is_none());
    let changed = ready != p.slate_ready;
    p.slate_ready = ready;
    changed
}

/// Makes `loaded` the active pack: the overlay server serves it and the overlay gets sponsors,
/// graphics, scene and state again.
pub fn activate(app: &mut App, loaded: Loaded, clock: f64) {
    let Loaded { pack, slate } = loaded;
    if let Some(server) = &app.out.server {
        server.set_root(pack.dir.clone());
    }
    if !pack.manifest.name.is_empty() {
        app.meet_name.clone_from(&pack.manifest.name);
    }
    let p = &mut app.packs;
    p.active = Some(pack);
    p.slate = None;
    p.slate_ready = false;
    p.slate_bytes = slate;
    advance_slate(app);
    crate::overlay::send_all(app, clock);
}

/// The start choice landed (`persist::apply`).
pub fn chosen(app: &mut App, loaded: Option<Loaded>, clock: f64) {
    app.packs.chosen = true;
    match loaded {
        Some(l) => {
            let dev = !l.pack.installed;
            let name = l.pack.name().to_string();
            activate(app, l, clock);
            if dev {
                app.say(format!("No theme pack installed. Using the development copy of {name}."));
            }
        }
        None => app.say("No theme pack yet. Upload the meet's zip. The overlay shows nothing until then."),
    }
}

/// "Upload theme zip", or a zip dropped on the window: imports it off the UI thread. Ignored
/// while another import runs.
pub fn upload(app: &mut App, zip: PathBuf) {
    if app.packs.importing() {
        return;
    }
    let name = zip.file_name().map_or_else(|| zip.display().to_string(), |n| n.to_string_lossy().into_owned());
    app.packs.upload = Upload::Importing(name.clone());
    app.packs.loaded_note = None;
    let (lib, tx) = (app.packs.library.clone(), app.packs.tx.clone());
    match app.packs.runner {
        Runner::Inline => {
            let _ = tx.send(Done { result: import(&lib, &zip), zip: name });
        }
        Runner::Thread => {
            let job_name = name.clone();
            let spawned = std::thread::Builder::new().name("sd-theme".into()).spawn(move || {
                let _ = tx.send(Done { result: import(&lib, &zip), zip: job_name });
            });
            if spawned.is_err() {
                let _ = app.packs.tx.send(Done { zip: name, result: Err(vec![error("The import could not start: no background thread.")]) });
            }
        }
    }
}

fn finish(app: &mut App, done: Done, clock: f64) {
    match done.result {
        Ok(loaded) => {
            let name = loaded.pack.name().to_string();
            let id = loaded.pack.manifest.id.clone();
            app.packs.upload = Upload::Idle;
            activate(app, loaded, clock);
            crate::persist::theme_loaded(app, &id);
            app.say(format!("Theme pack {name} loaded."));
            app.packs.loaded_note = Some(format!("Loaded {} at {}.", done.zip, app.log_clock.now()));
            crate::obs_pack::pack_changed(app, clock);
        }
        Err(errors) => {
            let why = errors.first().map_or("it did not pass its check.", |f| f.text.as_str());
            app.say(format!("Theme pack {} was not loaded: {why}", done.zip));
            app.packs.upload = Upload::Rejected { zip: done.zip, errors };
        }
    }
}

/// From `dispatch::poll`: applies a finished upload and swaps in the decoded slate. Returns
/// whether anything shown changed, and when to poll again.
pub fn poll(app: &mut App, clock: f64) -> (bool, Option<f64>) {
    let mut changed = false;
    while let Ok(done) = app.packs.rx.try_recv() {
        finish(app, done, clock);
        changed = true;
    }
    changed |= advance_slate(app);
    let decoding = app.packs.slate.as_ref().is_some_and(|i| !i.is_ready());
    let wake = (app.packs.importing() || decoding).then_some(clock + WORK_WAKE_S);
    (changed, wake)
}

/// Headless scenes: the dev pack, read and its slate decoded before the snapshot (a scene is
/// not the running window's UI thread).
pub fn dev_for_scene(app: &mut App) {
    app.packs.chosen = true;
    let Some(l) = find_dev().and_then(|d| load_dir(&d, false).ok()) else { return };
    activate(app, l, 0.0);
    let p = &mut app.packs;
    if p.slate.is_none()
        && let Some(bytes) = p.slate_bytes.take()
    {
        let cache = ImageCache::new(std::sync::Arc::new(|| {}));
        let img = cache.load(bytes);
        p.slate_ready = img.wait().is_ok();
        p.slate = Some(img);
    }
}

const MONTHS: [&str; 12] =
    ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"];

/// "2026-12-19" as "December 19, 2026".
fn long_date(iso: &str) -> String {
    let mut parts = iso.splitn(3, '-').map(|p| p.parse::<u32>().ok());
    match (parts.next().flatten(), parts.next().flatten(), parts.next().flatten()) {
        (Some(y), Some(m @ 1..=12), Some(d @ 1..=31)) => format!("{} {d}, {y}", MONTHS[(m - 1) as usize]),
        _ => iso.to_string(),
    }
}

/// A scene id from `theme.json` ("live-board") as its button label ("Leaderboard").
fn scene_label(id: &str) -> String {
    serde_json::from_value::<Scene>(serde_json::Value::from(id)).map_or_else(|_| id.to_string(), |s| s.label().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_and_scene_ids_read_as_people_write_them() {
        assert_eq!(long_date("2026-12-19"), "December 19, 2026");
        assert_eq!(long_date("soon"), "soon");
        assert_eq!(scene_label("live-board"), "Leaderboard");
        assert_eq!(scene_label("mystery"), "mystery");
    }
}
