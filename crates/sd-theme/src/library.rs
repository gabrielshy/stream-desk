//! The installed packs: listing and removing. Blocking; run off the UI thread.

use std::fs;
use std::path::{Path, PathBuf};

use crate::check::check_dir;
use crate::error::Error;
use crate::import::{unique_dir, OLD_PREFIX};
use crate::names;

/// One folder in the themes folder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Installed {
    /// The folder name.
    pub id: String,
    /// The pack's name, or the id when `theme.json` cannot be read.
    pub name: String,
    pub dir: PathBuf,
    /// The pack passes the check (no Error finding).
    pub ok: bool,
}

/// Lists the installed packs sorted by id. Leftover temporary folders (names starting with a
/// dot) and plain files are ignored. A missing library is an empty list. Blocking.
pub fn list(library_dir: &Path) -> Vec<Installed> {
    let Ok(read) = fs::read_dir(library_dir) else { return Vec::new() };
    let mut out: Vec<Installed> = read
        .filter_map(Result::ok)
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .filter_map(|e| {
            let id = e.file_name().into_string().ok().filter(|n| !n.starts_with('.'))?;
            let dir = e.path();
            let report = check_dir(&dir);
            let name = report.manifest.as_ref().map(|m| m.name.clone()).filter(|n| !n.is_empty()).unwrap_or_else(|| id.clone());
            Some(Installed { id, name, dir, ok: report.passes() })
        })
        .collect();
    out.sort_by(|a, b| a.id.cmp(&b.id));
    out
}

/// Removes the installed pack `id`. The folder is first renamed out of the way, so a pack is
/// never left half deleted under its own id. Blocking.
pub fn remove(library_dir: &Path, id: &str) -> Result<(), Error> {
    if !names::valid_id(id) {
        return Err(Error::BadId(id.to_string()));
    }
    let dir = library_dir.join(id);
    if !dir.is_dir() {
        return Err(Error::NotInstalled(id.to_string()));
    }
    let gone = unique_dir(library_dir, OLD_PREFIX);
    fs::rename(&dir, &gone).map_err(|e| Error::io(format!("The theme \"{id}\" could not be removed (is it open in another program?)"), e))?;
    fs::remove_dir_all(&gone).map_err(|e| Error::io(format!("The theme \"{id}\" was removed but {} could not be deleted", gone.display()), e))
}
