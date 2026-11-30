//! Importing a theme pack zip into the app's themes folder.
//!
//! All calls block on disk work: run them off the UI thread.

use std::fs::{self, File, OpenOptions};
use std::io::{BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use zip::ZipArchive;

use crate::check::{check_dir, Report};
use crate::error::Error;
use crate::names;

/// Prefix of the unpacking folder inside the library. `list` ignores it.
pub(crate) const TMP_PREFIX: &str = ".tmp-";
/// Prefix of the folder an old pack is moved to during a swap. `list` ignores it.
pub(crate) const OLD_PREFIX: &str = ".old-";

/// Limits applied to a zip. The defaults are the app's; tests use small ones.
#[derive(Clone, Debug)]
pub struct ImportOptions {
    /// Most entries a zip may hold (default 2,000).
    pub max_entries: usize,
    /// Most uncompressed bytes in one entry (default 100 MB).
    pub max_entry_bytes: u64,
    /// Most uncompressed bytes in all entries together (default 300 MB).
    pub max_total_bytes: u64,
    /// Test hook: fail the swap after the old pack was moved aside, to prove it is restored.
    #[doc(hidden)]
    pub simulate_swap_failure: bool,
}

impl Default for ImportOptions {
    fn default() -> Self {
        ImportOptions {
            max_entries: 2_000,
            max_entry_bytes: 100 * 1024 * 1024,
            max_total_bytes: 300 * 1024 * 1024,
            simulate_swap_failure: false,
        }
    }
}

/// A pack that was installed.
#[derive(Clone, Debug)]
pub struct Imported {
    pub id: String,
    pub name: String,
    /// `library_dir/<id>`
    pub dir: PathBuf,
    /// The check of the installed pack; it has no Error but may have Warnings.
    pub report: Report,
    /// A pack with the same id was there and has been replaced.
    pub replaced: bool,
}

struct Item {
    index: usize,
    /// The entry name as written, for messages.
    name: String,
    /// Destination components under the pack folder (top folder already stripped).
    parts: Vec<String>,
    dir: bool,
}

/// [`import_zip_with`] with the default limits.
pub fn import_zip(zip_path: &Path, library_dir: &Path) -> Result<Imported, Error> {
    import_zip_with(zip_path, library_dir, &ImportOptions::default())
}

/// Imports the theme pack zip into `library_dir/<id>`. Blocking.
///
/// The zip is vetted before anything is written. It is then unpacked into a temporary folder
/// inside `library_dir`, checked, and only if the check has no Error moved into place. A pack
/// with the same id is replaced; at every moment `library_dir/<id>` is the complete old pack
/// or the complete new one. On any failure the temporary folder is removed.
pub fn import_zip_with(zip_path: &Path, library_dir: &Path, opts: &ImportOptions) -> Result<Imported, Error> {
    let name = zip_path.display();
    let file = File::open(zip_path).map_err(|e| Error::io(format!("The zip file {name} cannot be opened"), e))?;
    let mut archive =
        ZipArchive::new(BufReader::new(file)).map_err(|e| Error::Zip { entry: None, message: e.to_string() })?;
    let plan = plan(&mut archive, opts)?;

    fs::create_dir_all(library_dir)
        .map_err(|e| Error::io(format!("The themes folder {} cannot be created", library_dir.display()), e))?;
    let tmp = unique_dir(library_dir, TMP_PREFIX);
    fs::create_dir(&tmp).map_err(|e| Error::io(format!("The temporary folder {} cannot be created", tmp.display()), e))?;

    let result = extract(&mut archive, &plan, &tmp, opts).and_then(|()| {
        let report = check_dir(&tmp);
        match report.manifest.as_ref().filter(|_| report.passes()) {
            Some(m) => {
                let (id, name) = (m.id.clone(), m.name.clone());
                let (dir, replaced) = install(library_dir, &tmp, &id, opts.simulate_swap_failure)?;
                Ok(Imported { id, name, dir, report, replaced })
            }
            None => Err(Error::Rejected(Box::new(report))),
        }
    });
    if result.is_err() {
        let _ = fs::remove_dir_all(&tmp);
    }
    result
}

/// Vets every entry and works out where each one goes. Writes nothing.
fn plan(archive: &mut ZipArchive<BufReader<File>>, opts: &ImportOptions) -> Result<Vec<Item>, Error> {
    let count = archive.len();
    if count > opts.max_entries {
        return Err(Error::TooManyEntries { count, limit: opts.max_entries });
    }
    let mut items = Vec::new();
    let mut declared_total: u64 = 0;
    for index in 0..count {
        let name = match archive.name_for_index(index) {
            Some(Ok(n)) => n.into_owned(),
            Some(Err(e)) => return Err(Error::Zip { entry: Some(format!("#{index}")), message: e.to_string() }),
            None => return Err(Error::Zip { entry: Some(format!("#{index}")), message: "missing entry".into() }),
        };
        let entry = archive
            .by_index_raw(index)
            .map_err(|e| Error::Zip { entry: Some(name.clone()), message: e.to_string() })?;
        let parts = names::components(&name).map_err(|reason| Error::Unsafe { entry: name.clone(), reason })?;
        if entry.unix_mode().is_some_and(|m| m & 0o170000 == 0o120000) {
            return Err(Error::Unsafe { entry: name, reason: "it is a symbolic link" });
        }
        if entry.size() > opts.max_entry_bytes {
            return Err(Error::EntryTooLarge { entry: name, limit: opts.max_entry_bytes });
        }
        declared_total = declared_total.saturating_add(entry.size());
        if declared_total > opts.max_total_bytes {
            return Err(Error::TotalTooLarge { limit: opts.max_total_bytes });
        }
        let dir = entry.is_dir();
        // Archive litter from macOS is dropped, not extracted.
        if parts.first().is_some_and(|p| p == "__MACOSX") || parts.last().is_some_and(|p| p == ".DS_Store") {
            continue;
        }
        items.push(Item { index, name, parts, dir });
    }
    strip_top_folder(&mut items);
    items.retain(|i| !i.parts.is_empty());
    Ok(items)
}

/// Strips the single top-level folder when theme.json is not at the zip root.
fn strip_top_folder(items: &mut [Item]) {
    if items.iter().any(|i| !i.dir && i.parts.len() == 1 && i.parts[0] == "theme.json") {
        return;
    }
    let Some(first) = items.first().and_then(|i| i.parts.first()).cloned() else { return };
    let single = items.iter().all(|i| i.parts.first() == Some(&first) && (i.parts.len() > 1 || i.dir));
    if single {
        for i in items.iter_mut() {
            i.parts.remove(0);
        }
    }
}

/// Writes the planned entries under `dest`, counting the real bytes as they are copied.
fn extract(archive: &mut ZipArchive<BufReader<File>>, plan: &[Item], dest: &Path, opts: &ImportOptions) -> Result<(), Error> {
    let mut total: u64 = 0;
    let mut buf = vec![0u8; 64 * 1024];
    for item in plan {
        let target = item.parts.iter().fold(dest.to_path_buf(), |p, c| p.join(c));
        let io = |e| Error::io(format!("The zip entry \"{}\" cannot be written", item.name), e);
        if item.dir {
            fs::create_dir_all(&target).map_err(io)?;
            continue;
        }
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent).map_err(io)?;
        }
        let mut entry = archive
            .by_index(item.index)
            .map_err(|e| Error::Zip { entry: Some(item.name.clone()), message: e.to_string() })?;
        let mut out = OpenOptions::new().write(true).create_new(true).open(&target).map_err(io)?;
        let mut written: u64 = 0;
        loop {
            let n = entry
                .by_ref()
                .take(opts.max_entry_bytes.saturating_add(1).saturating_sub(written))
                .read(&mut buf)
                .map_err(|e| Error::Zip { entry: Some(item.name.clone()), message: e.to_string() })?;
            if n == 0 {
                break;
            }
            written += n as u64;
            total += n as u64;
            if written > opts.max_entry_bytes {
                return Err(Error::EntryTooLarge { entry: item.name.clone(), limit: opts.max_entry_bytes });
            }
            if total > opts.max_total_bytes {
                return Err(Error::TotalTooLarge { limit: opts.max_total_bytes });
            }
            out.write_all(&buf[..n]).map_err(io)?;
        }
    }
    Ok(())
}

static COUNTER: AtomicU64 = AtomicU64::new(0);

/// A folder name inside `library_dir` that does not exist yet.
pub(crate) fn unique_dir(library_dir: &Path, prefix: &str) -> PathBuf {
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    library_dir.join(format!("{prefix}{}-{nanos}-{n}", std::process::id()))
}

/// Moves `tmp` to `library_dir/<id>`, replacing a pack already there. Returns the folder and
/// whether something was replaced.
fn install(library_dir: &Path, tmp: &Path, id: &str, fail: bool) -> Result<(PathBuf, bool), Error> {
    let target = library_dir.join(id);
    if fs::symlink_metadata(&target).is_err() {
        fs::rename(tmp, &target).map_err(|e| Error::io(format!("The pack could not be moved into {}", target.display()), e))?;
        return Ok((target, false));
    }
    let old = unique_dir(library_dir, OLD_PREFIX);
    fs::rename(&target, &old).map_err(|e| {
        Error::Swap(format!(
            "The installed theme \"{id}\" could not be replaced (is it open in another program?): {e}. The installed theme is unchanged."
        ))
    })?;
    let moved = if fail { Err(std::io::Error::other("simulated failure")) } else { fs::rename(tmp, &target) };
    match moved {
        Ok(()) => {
            let _ = fs::remove_dir_all(&old);
            Ok((target, true))
        }
        Err(e) => match fs::rename(&old, &target) {
            Ok(()) => Err(Error::Swap(format!("The new theme \"{id}\" could not be moved in: {e}. The previous theme was restored."))),
            Err(e2) => Err(Error::Swap(format!(
                "The new theme \"{id}\" could not be moved in ({e}) and the previous theme could not be restored ({e2}). \
                 The previous theme is saved in {}.",
                old.display()
            ))),
        },
    }
}
