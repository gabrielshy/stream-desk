//! The saved activity log: every activity-log line (the engine's and the app's) is also appended
//! to `%APPDATA%\Stream Desk\logs\YYYY-MM-DD.log` as "14:03:27 text".
//!
//! One background thread owns the one open file: lines reach it over a channel, it writes them
//! through a buffer and flushes at most once a second (and when told to finish, at quit). It opens
//! the next day's file when the date changes. At start it deletes log files older than
//! [`KEEP_DAYS`] days in its folder (only names shaped like "2026-11-21.log"). A failure to write is
//! sent back once; [`LogFile::poll`] hands it to the on-screen log and the thread stays quiet after.
//! Headless runs and tests have [`LogFile::off`]: nothing is written; tests start one on a temp folder.

use std::fs;
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::{Duration, Instant, SystemTime};

pub const KEEP_DAYS: u64 = 30;
const FLUSH_EVERY: Duration = Duration::from_secs(1);
/// How long quitting waits for the last flush.
const FINISH_WAIT: Duration = Duration::from_millis(500);

enum Msg {
    Line { date: String, time: String, text: String },
    /// Flush and stop; the answer goes back on the given channel.
    Finish(mpsc::Sender<()>),
}

pub struct LogFile {
    tx: Option<mpsc::Sender<Msg>>,
    errors: Option<mpsc::Receiver<String>>,
    /// The folder, when one is in use.
    pub dir: Option<PathBuf>,
}

/// `%APPDATA%\Stream Desk\logs`, next to the settings file; `None` without `APPDATA`.
pub fn default_dir() -> Option<PathBuf> {
    sd_settings::SettingsFile::default_location().ok().and_then(|f| f.path().parent().map(|p| p.join("logs")))
}

/// "2026-11-21.log" and the like.
fn is_log_name(name: &str) -> bool {
    let b = name.as_bytes();
    b.len() == 14 && name.ends_with(".log") && b[..10].iter().enumerate().all(|(i, c)| if i == 4 || i == 7 { *c == b'-' } else { c.is_ascii_digit() })
}

/// Deletes the log files in `dir` last changed more than `days` days before `now`. Plain files with
/// log names only. Returns how many went. Blocking: the writer thread runs it.
pub fn prune(dir: &Path, days: u64, now: SystemTime) -> usize {
    let Ok(entries) = fs::read_dir(dir) else { return 0 };
    let limit = Duration::from_secs(days * 24 * 3600);
    entries
        .filter_map(Result::ok)
        .filter(|e| e.file_type().is_ok_and(|t| t.is_file()) && e.file_name().to_str().is_some_and(is_log_name))
        .filter(|e| e.metadata().and_then(|m| m.modified()).is_ok_and(|t| now.duration_since(t).is_ok_and(|age| age > limit)))
        .filter(|e| fs::remove_file(e.path()).is_ok())
        .count()
}

struct Writer {
    dir: PathBuf,
    date: String,
    out: Option<BufWriter<fs::File>>,
    dirty: bool,
    last_flush: Instant,
    errors: mpsc::Sender<String>,
    failed: bool,
}

impl Writer {
    fn fail(&mut self, why: String) {
        self.out = None;
        if !std::mem::replace(&mut self.failed, true) {
            let _ = self.errors.send(why);
        }
    }

    fn open(&mut self, date: &str) {
        self.flush();
        self.date = date.to_string();
        let path = self.dir.join(format!("{date}.log"));
        match fs::create_dir_all(&self.dir).and_then(|()| fs::OpenOptions::new().create(true).append(true).open(&path)) {
            Ok(f) => self.out = Some(BufWriter::new(f)),
            Err(e) => self.fail(format!("The activity log is not being saved to {}: {e}.", path.display())),
        }
    }

    fn line(&mut self, date: &str, time: &str, text: &str) {
        if self.out.is_none() || self.date != date {
            self.open(date);
        }
        let Some(out) = &mut self.out else { return };
        let text = text.replace(['\r', '\n'], " ");
        if let Err(e) = out.write_all(format!("{time} {text}\r\n").as_bytes()) {
            self.fail(format!("The activity log is not being saved: {e}."));
            return;
        }
        self.dirty = true;
        if self.last_flush.elapsed() >= FLUSH_EVERY {
            self.flush();
        }
    }

    fn flush(&mut self) {
        self.last_flush = Instant::now();
        if !std::mem::take(&mut self.dirty) {
            return;
        }
        if let Some(out) = &mut self.out
            && let Err(e) = out.flush()
        {
            self.fail(format!("The activity log is not being saved: {e}."));
        }
    }
}

fn run(dir: PathBuf, rx: mpsc::Receiver<Msg>, errors: mpsc::Sender<String>) {
    prune(&dir, KEEP_DAYS, SystemTime::now());
    let mut w = Writer { dir, date: String::new(), out: None, dirty: false, last_flush: Instant::now(), errors, failed: false };
    loop {
        match rx.recv_timeout(FLUSH_EVERY) {
            Ok(Msg::Line { date, time, text }) => w.line(&date, &time, &text),
            Ok(Msg::Finish(done)) => {
                w.dirty = true;
                w.flush();
                let _ = done.send(());
                return;
            }
            Err(RecvTimeoutError::Timeout) => w.flush(),
            Err(RecvTimeoutError::Disconnected) => {
                w.dirty = true;
                w.flush();
                return;
            }
        }
    }
}

impl LogFile {
    /// Nothing is written.
    pub fn off() -> LogFile {
        LogFile { tx: None, errors: None, dir: None }
    }

    /// The writer thread on `dir` (it prunes old files first). Off when the thread cannot start.
    pub fn start(dir: PathBuf) -> LogFile {
        let (tx, rx) = mpsc::channel();
        let (etx, errors) = mpsc::channel();
        let d = dir.clone();
        match std::thread::Builder::new().name("sd-log".into()).spawn(move || run(d, rx, etx)) {
            Ok(_) => LogFile { tx: Some(tx), errors: Some(errors), dir: Some(dir) },
            Err(_) => LogFile::off(),
        }
    }

    /// One activity-log line, stamped with the wall clock now. Never blocks.
    pub fn line(&self, text: &str) {
        let Some(tx) = &self.tx else { return };
        let (date, time) = crate::clips::wall_now();
        let _ = tx.send(Msg::Line { date, time, text: text.to_string() });
    }

    /// The one write failure, once, for the on-screen log.
    pub fn poll(&mut self) -> Option<String> {
        self.errors.as_ref().and_then(|r| r.try_recv().ok())
    }

    /// At quit: the last lines are flushed (waits at most [`FINISH_WAIT`]).
    pub fn finish(&mut self) {
        let Some(tx) = self.tx.take() else { return };
        let (done, wait) = mpsc::channel();
        if tx.send(Msg::Finish(done)).is_ok() {
            let _ = wait.recv_timeout(FINISH_WAIT);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn log_names() {
        assert!(is_log_name("2026-11-21.log"));
        assert!(!is_log_name("2026-11-21.txt"));
        assert!(!is_log_name("notes.log"));
        assert!(!is_log_name("2026_11_21.log"));
    }
}
