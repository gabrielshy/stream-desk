//! Sponsor names, editable on the Meet setup tab. The theme pack's manifest names the sponsors
//! (some marked placeholders); the operator can change, add and remove names in the app. An
//! edited list is saved per theme pack id (settings `sponsors`) and, while it exists, replaces
//! the pack's. "Reset to the pack's names" drops it.
//!
//! What the overlay gets ([`names`]): the list's names trimmed, empty ones skipped, at most
//! [`MAX_NAMES`] of at most [`MAX_CHARS`] characters, as the `sponsors` message, at once on every
//! edit and with everything else when the server starts or the pack changes (`overlay::send_all`).
//! The server replays the last `sponsors` to an overlay that connects later.
//!
//! Logos: each row can have a PNG logo ("Logo..."). The chosen file is read and checked off the UI
//! thread ([`read_logo`]): a PNG by its signature, at most [`MAX_LOGO_BYTES`] and
//! [`MAX_LOGO_SIDE`] pixels a side, decoded once to see whether any pixel is transparent. It is
//! copied into the logo folder (`%APPDATA%\Stream Desk\sponsor-logos`, [`real_dir`]) as
//! `<sha-256 of the bytes>.png`, so the same image is stored once and a changed one gets a new
//! name. An image with no transparent pixel is still taken, with a warning: the pack draws logos
//! in solid white, so it would show as a white block. The logo file names are saved beside the
//! names (settings `sponsor_logos`, aligned by index) and go out as the message's `logos`, which
//! the overlay server serves at `/sponsor-logo/<file>`. A saved logo whose file is not in the
//! folder (settings imported from another computer) counts as no logo. "Reset to the pack's
//! names" drops the logos too; the files stay in the folder.

use std::collections::{BTreeMap, BTreeSet};
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, TryRecvError};

use rune::{FileDialogOptions, TextEdit, Tx};
use sd_core::contract;
use sha2::{Digest, Sha256};

use crate::persist::Runner;
use crate::state::App;

/// Most names sent and rows shown.
pub const MAX_NAMES: usize = 20;
/// Longest name, in characters.
pub const MAX_CHARS: usize = 60;
/// Largest logo file accepted, in bytes.
pub const MAX_LOGO_BYTES: u64 = 2 * 1024 * 1024;
/// Largest logo width and height accepted, in pixels.
pub const MAX_LOGO_SIDE: u32 = 4000;
/// The logo folder's name, next to the settings file.
pub const LOGO_DIR: &str = "sponsor-logos";
/// The warning for a logo with no transparent pixel.
pub const OPAQUE_WARNING: &str = "This image has no transparent background, so it will show as a white block. Use a PNG with a transparent background.";
/// How often a logo being read is looked for (Rune seconds).
const WAKE_S: f64 = 0.05;

const PNG_SIGNATURE: &[u8; 8] = b"\x89PNG\r\n\x1a\n";

/// A chosen logo read, checked and stored: for row `row` of the rows made at `generation`.
struct LogoDone {
    row: usize,
    generation: u64,
    result: Result<Stored, String>,
}

/// A logo in the folder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Stored {
    /// `<hash>.png`.
    pub file: String,
    /// At least one pixel is not fully opaque.
    pub transparent: bool,
}

pub struct Sponsors {
    /// Lists edited in the app, by theme pack id (settings `sponsors`).
    pub saved: BTreeMap<String, Vec<String>>,
    /// The logo files of the edited lists, by pack id, aligned with `saved` (settings
    /// `sponsor_logos`). Only packs with at least one logo have an entry.
    pub saved_logos: BTreeMap<String, Vec<Option<String>>>,
    /// The Meet setup rows, for the active pack.
    pub rows: Vec<TextEdit>,
    /// Each row's logo file, aligned with `rows`.
    pub logos: Vec<Option<String>>,
    /// The logo folder; `None` (headless runs, most tests): logos cannot be chosen.
    pub dir: Option<PathBuf>,
    /// The files in the logo folder: listed once when the folder is set, then each one stored.
    pub known: BTreeSet<String>,
    /// Files found to have no transparent pixel in this run (only a chosen file is decoded).
    pub opaque: BTreeSet<String>,
    /// The last logo that could not be used: why, for the line under the rows.
    pub problem: Option<String>,
    /// Where a chosen logo is read (tests: inline).
    pub runner: Runner,
    /// The row whose logo is being read, and its answer.
    work: Option<(usize, Receiver<LogoDone>)>,
    /// Counts the times the rows were made or added to or removed from, so a logo read for a row
    /// that has since moved is not put on another.
    generation: u64,
    /// Stands in for a row that was removed while its field still had focus.
    spare: TextEdit,
    /// The pack id the rows were made for; `None` until they are made.
    made_for: Option<Option<String>>,
}

impl Default for Sponsors {
    fn default() -> Self {
        Sponsors {
            saved: BTreeMap::new(),
            saved_logos: BTreeMap::new(),
            rows: Vec::new(),
            logos: Vec::new(),
            dir: None,
            known: BTreeSet::new(),
            opaque: BTreeSet::new(),
            problem: None,
            runner: Runner::Thread,
            work: None,
            generation: 0,
            spare: TextEdit::default(),
            made_for: None,
        }
    }
}

impl Sponsors {
    /// Row `i`'s field (the spare one when there is no such row any more).
    pub fn row_mut(&mut self, i: usize) -> &mut TextEdit {
        if i < self.rows.len() { &mut self.rows[i] } else { &mut self.spare }
    }

    /// Row `i`'s logo file, when it has one.
    pub fn logo(&self, i: usize) -> Option<&str> {
        self.logos.get(i).and_then(Option::as_deref)
    }

    /// The row whose logo is being read.
    pub fn reading(&self) -> Option<usize> {
        self.work.as_ref().map(|(row, _)| *row)
    }
}

fn cut(name: &str) -> String {
    name.trim().chars().take(MAX_CHARS).collect::<String>().trim_end().to_string()
}

/// `list` as the overlay gets it: trimmed, empty names skipped, at most [`MAX_NAMES`] names of at
/// most [`MAX_CHARS`] characters. (The app cleans names with their logos, [`shown`]; this is the
/// same rule on names alone.)
#[cfg_attr(not(test), allow(dead_code))]
pub fn clean<S: AsRef<str>>(list: &[S]) -> Vec<String> {
    list.iter().map(|s| cut(s.as_ref())).filter(|s| !s.is_empty()).take(MAX_NAMES).collect()
}

fn pack_id(app: &App) -> Option<String> {
    app.packs.active.as_ref().map(|p| p.manifest.id.clone())
}

/// The active pack's own names.
pub fn pack_names(app: &App) -> Vec<String> {
    app.packs.active.as_ref().map(|p| p.manifest.sponsors.iter().map(|s| s.name.clone()).collect()).unwrap_or_default()
}

/// The list in use for the active pack, before cleaning, each name with its logo: the saved one,
/// else the pack's (without logos). A logo not in the folder is none.
fn list(app: &App) -> Vec<(String, Option<String>)> {
    let id = pack_id(app);
    match id.as_ref().and_then(|id| app.sponsors.saved.get(id)) {
        Some(saved) => {
            let logos = id.as_ref().and_then(|id| app.sponsors.saved_logos.get(id));
            let logo = |i: usize| logos.and_then(|l| l.get(i).cloned().flatten()).filter(|f| app.sponsors.known.contains(f));
            saved.iter().enumerate().map(|(i, n)| (n.clone(), logo(i))).collect()
        }
        None => pack_names(app).into_iter().map(|n| (n, None)).collect(),
    }
}

/// The names the overlay shows with their logo files, cleaned as [`clean`] does.
fn shown(app: &App) -> Vec<(String, Option<String>)> {
    list(app).into_iter().map(|(n, l)| (cut(&n), l)).filter(|(n, _)| !n.is_empty()).take(MAX_NAMES).collect()
}

/// The names the overlay shows (nothing without a pack).
pub fn names(app: &App) -> Vec<String> {
    shown(app).into_iter().map(|(n, _)| n).collect()
}

/// The `sponsors` message: the names shown, each with its logo or `null`.
pub fn message(app: &App) -> String {
    let (names, logos): (Vec<String>, Vec<Option<String>>) = shown(app).into_iter().unzip();
    contract::sponsors(&names, &logos)
}

/// The saved list replaces the pack's for the active pack.
pub fn edited_here(app: &App) -> bool {
    pack_id(app).is_some_and(|id| app.sponsors.saved.contains_key(&id))
}

/// `name` is one of the pack's placeholder names.
pub fn is_placeholder(app: &App, name: &str) -> bool {
    let name = name.trim();
    !name.is_empty() && app.packs.active.as_ref().is_some_and(|p| p.manifest.sponsors.iter().any(|s| s.placeholder && s.name.trim() == name))
}

/// A name the overlay shows is one of the pack's placeholders (the ready check's line).
pub fn placeholders_shown(app: &App) -> bool {
    names(app).iter().any(|n| is_placeholder(app, n))
}

/// Row `i` has a logo with no transparent pixel (known only for a logo chosen in this run).
pub fn opaque(app: &App, i: usize) -> bool {
    app.sponsors.logo(i).is_some_and(|f| app.sponsors.opaque.contains(f))
}

fn send(app: &App) {
    let msg = message(app);
    app.out.send(|| msg);
}

/// From `dispatch::poll`: makes the rows again when the active pack (or, with the settings load,
/// its saved list) changed. True when it did.
pub fn sync(app: &mut App) -> bool {
    let id = pack_id(app);
    if app.sponsors.made_for.as_ref() == Some(&id) {
        return false;
    }
    let (rows, logos) = list(app).into_iter().take(MAX_NAMES).map(|(n, l)| (TextEdit::new(n.chars().take(MAX_CHARS).collect::<String>()), l)).unzip();
    app.sponsors.rows = rows;
    app.sponsors.logos = logos;
    app.sponsors.made_for = Some(id);
    app.sponsors.generation += 1;
    true
}

/// The settings load: its saved lists and their logos (kept beside any made in this run before
/// it arrived).
pub fn loaded(app: &mut App, saved: BTreeMap<String, Vec<String>>, mut logos: BTreeMap<String, Vec<Option<String>>>) {
    for (id, names) in saved {
        if app.sponsors.saved.contains_key(&id) {
            continue;
        }
        if let Some(l) = logos.remove(&id) {
            app.sponsors.saved_logos.insert(id.clone(), l);
        }
        app.sponsors.saved.insert(id, names);
    }
    app.sponsors.made_for = None;
}

/// "Import settings" confirmed: the imported lists and logos replace these (`settings_io.rs`).
pub fn replaced(app: &mut App, saved: BTreeMap<String, Vec<String>>, logos: BTreeMap<String, Vec<Option<String>>>) {
    app.sponsors.saved = saved;
    app.sponsors.saved_logos = logos;
    app.sponsors.made_for = None;
}

/// A row was typed in, removed or reset, or its logo changed: names over [`MAX_CHARS`] are cut,
/// the rows are saved for the active pack (a row without a name is not saved, its logo neither)
/// and the overlay gets the names at once.
pub fn edited(app: &mut App) {
    let Some(id) = pack_id(app) else { return };
    let s = &mut app.sponsors;
    for r in &mut s.rows {
        if r.text.chars().count() > MAX_CHARS {
            let cut: String = r.text.chars().take(MAX_CHARS).collect();
            r.replace_text(cut);
        }
    }
    s.logos.resize(s.rows.len(), None);
    let (names, logos): (Vec<String>, Vec<Option<String>>) =
        s.rows.iter().zip(&s.logos).map(|(r, l)| (r.text.trim().to_string(), l.clone())).filter(|(n, _)| !n.is_empty()).unzip();
    if logos.iter().any(Option::is_some) {
        s.saved_logos.insert(id.clone(), logos);
    } else {
        s.saved_logos.remove(&id);
    }
    s.saved.insert(id, names);
    send(app);
}

/// "Add sponsor": an empty row at the end (nothing changes until a name is typed).
pub fn add_row(app: &mut App) {
    if app.packs.active.is_some() && app.sponsors.rows.len() < MAX_NAMES {
        app.sponsors.rows.push(TextEdit::new(""));
        app.sponsors.logos.push(None);
        app.sponsors.generation += 1;
    }
}

/// A row's "Remove": the name and its logo.
pub fn remove_row(app: &mut App, i: usize) {
    if i < app.sponsors.rows.len() {
        app.sponsors.rows.remove(i);
        if i < app.sponsors.logos.len() {
            app.sponsors.logos.remove(i);
        }
        app.sponsors.generation += 1;
        edited(app);
    }
}

/// "Reset to the pack's names": the saved list and its logos go, the pack's names are shown and
/// sent.
pub fn reset(app: &mut App) {
    let Some(id) = pack_id(app) else { return };
    app.sponsors.saved.remove(&id);
    app.sponsors.saved_logos.remove(&id);
    app.sponsors.made_for = None;
    app.sponsors.problem = None;
    sync(app);
    send(app);
    app.say("Sponsor names reset to the theme pack's.");
}

// ---------------------------------------------------------------- logos

/// `%APPDATA%\Stream Desk\sponsor-logos`, next to the settings file. Reads an environment
/// variable only; nothing on disk.
pub fn real_dir() -> Option<PathBuf> {
    sd_settings::SettingsFile::default_location().ok().and_then(|f| f.path().parent().map(|p| p.join(LOGO_DIR)))
}

/// Uses `dir` as the logo folder: lists the logos already in it (a short listing, once at start)
/// and has the overlay server serve them.
pub fn set_dir(app: &mut App, dir: Option<PathBuf>) {
    app.sponsors.known = dir.as_deref().map(listed).unwrap_or_default();
    if let Some(server) = &app.out.server {
        server.set_sponsor_logo_dir(dir.clone());
    }
    app.sponsors.dir = dir;
    app.sponsors.made_for = None;
}

/// The stored logo names in `dir` (none when it does not exist yet).
fn listed(dir: &Path) -> BTreeSet<String> {
    let Ok(entries) = std::fs::read_dir(dir) else { return BTreeSet::new() };
    entries.filter_map(Result::ok).filter_map(|e| e.file_name().into_string().ok()).filter(|n| contract::sponsor_logo_path(n).is_some()).collect()
}

/// Checks a logo's bytes: a PNG (by its signature), at most [`MAX_LOGO_BYTES`] and
/// [`MAX_LOGO_SIDE`] pixels a side, that decodes. `Ok(true)` when some pixel is not fully opaque.
/// The error is a sentence for the operator.
pub fn check_png(bytes: &[u8]) -> Result<bool, String> {
    if bytes.len() as u64 > MAX_LOGO_BYTES {
        return Err("This image is larger than 2 MB. Choose a smaller PNG.".into());
    }
    if !bytes.starts_with(PNG_SIGNATURE) {
        return Err("This file is not a PNG image. Choose a PNG file.".into());
    }
    let damaged = |_| "This PNG could not be read. It may be damaged; save it again and choose it.".to_string();
    let mut decoder = png::Decoder::new(Cursor::new(bytes));
    // 8 bits a sample, a palette's or a colour key's transparency as an alpha channel.
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut reader = decoder.read_info().map_err(damaged)?;
    let (w, h) = reader.info().size();
    if w > MAX_LOGO_SIDE || h > MAX_LOGO_SIDE {
        return Err(format!("This image is {w} x {h} pixels. Use one of at most {MAX_LOGO_SIDE} pixels a side."));
    }
    let channels = match reader.output_color_type().0 {
        png::ColorType::Rgba => Some(4),
        png::ColorType::GrayscaleAlpha => Some(2),
        _ => None,
    };
    // Every row is decoded, so a file cut short is refused even once a transparent pixel is seen.
    let mut transparent = false;
    while let Some(row) = reader.next_row().map_err(damaged)? {
        if let Some(n) = channels.filter(|_| !transparent) {
            transparent = row.data().chunks_exact(n).any(|px| px[n - 1] < u8::MAX);
        }
    }
    Ok(transparent)
}

/// `<sha-256 of bytes, hex>.png`.
pub fn logo_file_name(bytes: &[u8]) -> String {
    format!("{:x}.png", Sha256::digest(bytes))
}

/// Reads the logo at `path`, checks it ([`check_png`]) and copies it into `dir` under its content
/// name (once: an identical file already there is kept). Blocking.
pub fn read_logo(path: &Path, dir: &Path) -> Result<Stored, String> {
    let len = std::fs::metadata(path).map_err(|e| format!("The file could not be read: {e}."))?.len();
    if len > MAX_LOGO_BYTES {
        return Err("This image is larger than 2 MB. Choose a smaller PNG.".into());
    }
    let bytes = std::fs::read(path).map_err(|e| format!("The file could not be read: {e}."))?;
    let transparent = check_png(&bytes)?;
    let file = logo_file_name(&bytes);
    let dest = dir.join(&file);
    if !std::fs::metadata(&dest).is_ok_and(|m| m.is_file() && m.len() == bytes.len() as u64) {
        let not_kept = |e: std::io::Error| format!("The logo could not be kept: {e}.");
        std::fs::create_dir_all(dir).map_err(not_kept)?;
        // Written beside it, then renamed, so the server never serves half a file.
        let part = dir.join(format!("{file}.part"));
        std::fs::write(&part, &bytes).map_err(not_kept)?;
        std::fs::rename(&part, &dest).map_err(|e| {
            let _ = std::fs::remove_file(&part);
            not_kept(e)
        })?;
    }
    Ok(Stored { file, transparent })
}

/// Reads `path` as row `row`'s logo (on a thread in the real window); [`poll`] applies it.
pub fn choose_from(app: &mut App, row: usize, path: PathBuf) {
    if app.sponsors.work.is_some() || row >= app.sponsors.rows.len() {
        return;
    }
    let Some(dir) = app.sponsors.dir.clone() else {
        app.sponsors.problem = Some("There is no folder to keep logos in on this computer (APPDATA is not set).".into());
        return;
    };
    let generation = app.sponsors.generation;
    let job = move || LogoDone { row, generation, result: read_logo(&path, &dir) };
    let (tx, rx) = mpsc::channel();
    match app.sponsors.runner {
        Runner::Inline => drop(tx.send(job())),
        Runner::Thread => {
            if std::thread::Builder::new().name("sd-sponsor-logo".into()).spawn(move || drop(tx.send(job()))).is_err() {
                app.sponsors.problem = Some("Could not start: no background thread.".into());
                return;
            }
        }
    }
    app.sponsors.work = Some((row, rx));
}

/// A row's "Logo...": a file dialog for a PNG, then [`choose_from`].
pub fn choose_pressed(app: &mut App, row: usize, tx: &mut Tx) {
    if app.sponsors.work.is_some() {
        return;
    }
    let options = FileDialogOptions { title: "Choose the sponsor's logo (PNG with a transparent background)".into(), ..Default::default() }.filter("PNG image", &["png"]);
    tx.open_file(options, move |a: &mut App, result, _: &mut Tx| match result {
        Ok(Some(p)) => choose_from(a, row, p),
        Ok(None) => {}
        Err(e) => a.say(format!("The file dialog did not open: {e}.")),
    });
}

/// A row's "Clear logo": the row keeps its name, without a logo.
pub fn clear_logo(app: &mut App, row: usize) {
    if let Some(l) = app.sponsors.logos.get_mut(row) {
        *l = None;
        app.sponsors.problem = None;
        edited(app);
    }
}

/// From `dispatch::poll`: a logo read. Returns whether anything shown changed, and when to look
/// again.
pub fn poll(app: &mut App, clock: f64) -> (bool, Option<f64>) {
    let Some((_, rx)) = &app.sponsors.work else { return (false, None) };
    let done = match rx.try_recv() {
        Ok(d) => d,
        Err(TryRecvError::Empty) => return (false, Some(clock + WAKE_S)),
        Err(TryRecvError::Disconnected) => {
            app.sponsors.work = None;
            app.sponsors.problem = Some("The logo was not read: the background work stopped.".into());
            return (true, None);
        }
    };
    app.sponsors.work = None;
    let s = &mut app.sponsors;
    match done.result {
        Err(why) => {
            s.problem = Some(why.clone());
            app.say(format!("Logo not set. {why}"));
        }
        Ok(_) if done.generation != s.generation || done.row >= s.rows.len() => {
            s.problem = Some("The logo was not set: the sponsor rows changed while it was read. Choose it again.".into());
        }
        Ok(stored) => {
            s.problem = None;
            s.known.insert(stored.file.clone());
            if stored.transparent {
                s.opaque.remove(&stored.file);
            } else {
                s.opaque.insert(stored.file.clone());
            }
            s.logos.resize(s.rows.len(), None);
            s.logos[done.row] = Some(stored.file);
            let name = s.rows[done.row].text.trim().to_string();
            let who = if name.is_empty() { format!("sponsor {}", done.row + 1) } else { name };
            edited(app);
            app.say(if stored.transparent { format!("Logo set for {who}.") } else { format!("Logo set for {who}. {OPAQUE_WARNING}") });
        }
    }
    (true, None)
}

/// How many logos `logos` names that are not files in `dir` (settings being imported). Blocking.
pub fn missing_logos(logos: &BTreeMap<String, Vec<Option<String>>>, dir: Option<&Path>) -> usize {
    let present = |f: &str| dir.is_some_and(|d| contract::sponsor_logo_path(f).is_some() && d.join(f).is_file());
    logos.values().flatten().flatten().filter(|f| !present(f)).count()
}
