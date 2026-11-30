//! Checks an unpacked theme pack and says what it found in plain language.

use std::io::Read;
use std::path::{Path, PathBuf};

use crate::manifest::{Manifest, FORMAT};
use crate::names;
use crate::png::{png_size, PngSize};

/// The newest `dataContract` this app can drive.
pub const SUPPORTED_CONTRACT: u64 = 1;
/// The newest `formatVersion` this app can read.
pub const SUPPORTED_FORMAT_VERSION: u64 = 1;
/// Scene ids the app knows.
pub const KNOWN_SCENES: [&str; 9] =
    ["live", "live-board", "replay", "coming-up", "flight", "starting", "break", "results", "thanks"];

/// How many bytes of `theme.json` are read at most.
const MAX_MANIFEST_BYTES: u64 = 1024 * 1024;
/// How much of the overlay is searched for a Google Fonts link.
const OVERLAY_SNIFF_BYTES: u64 = 8 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Level {
    Ok,
    /// The pack works, but the operator should know.
    Warning,
    /// The pack is unusable.
    Error,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Finding {
    pub level: Level,
    pub text: String,
}

/// The findings of one check, in reading order, plus the manifest when it could be read.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Report {
    pub findings: Vec<Finding>,
    pub manifest: Option<Manifest>,
}

impl Report {
    fn push(&mut self, level: Level, text: impl Into<String>) {
        self.findings.push(Finding { level, text: text.into() });
    }
    fn ok(&mut self, text: impl Into<String>) {
        self.push(Level::Ok, text);
    }
    fn warn(&mut self, text: impl Into<String>) {
        self.push(Level::Warning, text);
    }
    fn error(&mut self, text: impl Into<String>) {
        self.push(Level::Error, text);
    }

    pub fn has_errors(&self) -> bool {
        self.findings.iter().any(|f| f.level == Level::Error)
    }
    pub fn has_warnings(&self) -> bool {
        self.findings.iter().any(|f| f.level == Level::Warning)
    }
    /// True when there is no Error finding.
    pub fn passes(&self) -> bool {
        !self.has_errors()
    }
    pub fn errors(&self) -> impl Iterator<Item = &Finding> {
        self.findings.iter().filter(|f| f.level == Level::Error)
    }
    pub fn warnings(&self) -> impl Iterator<Item = &Finding> {
        self.findings.iter().filter(|f| f.level == Level::Warning)
    }
}

/// Resolves a manifest path inside `root`, or reports why it is not allowed. A path that
/// exists is also checked, after following links, to still be inside the pack.
fn resolve(root: &Path, rel: &str, what: &str, report: &mut Report) -> Option<PathBuf> {
    let parts = match names::components(rel) {
        Ok(p) if !p.is_empty() => p,
        Ok(_) => {
            report.error(format!("The {what} path is empty."));
            return None;
        }
        Err(reason) => {
            report.error(format!("The {what} path \"{rel}\" is not allowed: {reason}."));
            return None;
        }
    };
    let path = parts.iter().fold(root.to_path_buf(), |p, c| p.join(c));
    if let (Ok(real), Ok(base)) = (path.canonicalize(), root.canonicalize())
        && !real.starts_with(&base)
    {
        report.error(format!("The {what} path \"{rel}\" leads outside the pack folder."));
        return None;
    }
    Some(path)
}

/// Checks the unpacked pack in folder `path`. Blocking; reads `theme.json`, the overlay's
/// first few kilobytes, and the headers of the safe slate.
pub fn check_dir(path: &Path) -> Report {
    let mut report = Report::default();
    let file = path.join("theme.json");
    let text = match std::fs::File::open(&file).and_then(|f| {
        let mut s = String::new();
        f.take(MAX_MANIFEST_BYTES).read_to_string(&mut s).map(|_| s)
    }) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            report.error("theme.json is missing. This is not a Stream Desk theme pack.");
            return report;
        }
        Err(e) => {
            report.error(format!("theme.json could not be read: {e}."));
            return report;
        }
    };
    let m = match Manifest::parse(&text) {
        Ok(m) => m,
        Err(e) => {
            report.error(format!("theme.json is not valid: {e}."));
            return report;
        }
    };
    check_header(&m, &mut report);
    check_files(path, &m, &mut report);
    check_content(&m, &mut report);
    report.manifest = Some(m);
    report
}

fn check_header(m: &Manifest, report: &mut Report) {
    let before = report.findings.len();
    if m.format != FORMAT {
        report.error(format!("theme.json is not a Stream Desk theme (format is \"{}\", expected \"{FORMAT}\").", m.format));
    }
    if m.format_version > SUPPORTED_FORMAT_VERSION {
        report.error(format!(
            "This pack uses theme format {}, which is newer than this app understands ({SUPPORTED_FORMAT_VERSION}). Update Stream Desk.",
            m.format_version
        ));
    }
    if m.data_contract > SUPPORTED_CONTRACT {
        report.error(format!(
            "This pack needs data contract {}, which is newer than this app supports ({SUPPORTED_CONTRACT}). Update Stream Desk.",
            m.data_contract
        ));
    }
    if !names::valid_id(&m.id) {
        report.error(format!(
            "The pack id \"{}\" is not valid. Use lowercase letters, digits and dashes, up to 64, starting with a letter or digit.",
            m.id
        ));
    } else if names::is_reserved(&m.id) {
        report.error(format!("The pack id \"{}\" is a reserved Windows name.", m.id));
    }
    if report.findings.len() == before {
        report.ok(format!("theme.json is valid, data contract {}", m.data_contract));
    }
}

fn check_files(root: &Path, m: &Manifest, report: &mut Report) {
    if let Some(overlay) = resolve(root, &m.overlay, "overlay", report) {
        if overlay.is_file() {
            report.ok(format!("Overlay found ({})", m.overlay));
            if loads_google_fonts(&overlay) {
                report.warn("The overlay loads fonts from the internet. Without internet at the venue the fonts will change.");
            }
        } else {
            report.error(format!("The overlay file \"{}\" is missing.", m.overlay));
        }
    }
    if let Some(slate) = resolve(root, &m.safe_slate, "safe slate", report) {
        let [w, h] = m.resolution;
        match png_size(&slate) {
            PngSize::Missing => report.error(format!("The safe slate \"{}\" is missing.", m.safe_slate)),
            PngSize::NotPng => report.error(format!("The safe slate \"{}\" is not a PNG image.", m.safe_slate)),
            PngSize::Size(sw, sh) if (sw, sh) == (w, h) => report.ok(format!("Safe slate is {sw} x {sh}")),
            PngSize::Size(sw, sh) => report.error(format!("The safe slate is {sw} x {sh} but the pack is {w} x {h}.")),
        }
    }
    for (what, rel) in [("logo", &m.assets.logo), ("background", &m.assets.background)] {
        match rel {
            None if what == "logo" => report.warn("The pack has no logo."),
            None => {}
            Some(rel) => {
                if let Some(p) = resolve(root, rel, what, report) {
                    if p.is_file() {
                        report.ok(format!("The {what} image is present"));
                    } else if what == "logo" {
                        report.warn(format!("The logo \"{rel}\" is missing."));
                    } else {
                        report.warn(format!("The background image \"{rel}\" is missing."));
                    }
                }
            }
        }
    }
}

fn check_content(m: &Manifest, report: &mut Report) {
    let n = m.scenes.len();
    if n == 0 {
        report.warn("The pack lists no scenes.");
    } else {
        report.ok(format!("{n} {} found", if n == 1 { "scene" } else { "scenes" }));
    }
    for s in m.scenes.iter().filter(|s| !KNOWN_SCENES.contains(&s.as_str())) {
        report.warn(format!("The scene \"{s}\" is not one this app knows. It will be ignored."));
    }
    let placeholders = m.sponsors.iter().filter(|s| s.placeholder).count();
    if m.sponsors.is_empty() {
        report.ok("No sponsors listed");
    } else if placeholders > 0 {
        report.warn(format!(
            "Sponsor names are placeholders ({placeholders} of {}). Replace them with the real sponsors.",
            m.sponsors.len()
        ));
    } else {
        report.ok(format!("{} sponsors listed", m.sponsors.len()));
    }
    if let Some(w) = m.transitions.wipe {
        match w.problem() {
            Some(why) => report.error(why),
            None => report.ok("Wipe transition declared"),
        }
    }
    if let Some(r) = m.transitions.replay_exit {
        match r.problem() {
            Some(why) => report.error(why),
            None => report.ok("Replay exit declared"),
        }
    }
}

/// Looks for a Google Fonts address in the overlay's first few kilobytes.
fn loads_google_fonts(overlay: &Path) -> bool {
    let mut buf = Vec::new();
    let read = std::fs::File::open(overlay).and_then(|f| f.take(OVERLAY_SNIFF_BYTES).read_to_end(&mut buf));
    read.is_ok() && {
        let text = String::from_utf8_lossy(&buf).to_ascii_lowercase();
        text.contains("fonts.googleapis.com") || text.contains("fonts.gstatic.com")
    }
}
