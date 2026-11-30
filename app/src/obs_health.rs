//! OBS's health reports (`sd_obs::Update::Health`, every 5 s while connected), kept for the
//! ready check. The skipped-frame share is over the last sweep: between the last two reports
//! (the first report's own totals until there are two), the worst of stream, render and encode.
//!
//! OBS's free-space figure is for the drive OBS records to. The session does not say which drive
//! that is, so it is learnt from the files OBS reports writing there (a finished local recording,
//! a Replay Buffer clip) and [`library_space`] gives the figure for the clip library only when the
//! library is on that same drive letter; otherwise its free space is not known.

use std::path::{Component, Path, Prefix};

use sd_obs::Health;

use crate::state::App;

pub struct ObsHealth {
    pub last: Option<Health>,
    prev: Option<Health>,
    /// The drive letter OBS records to, once a file OBS wrote there was reported.
    pub record_drive: Option<char>,
}

/// The drive letter of an absolute Windows path ("D:\Clips" gives 'D'); `None` for anything
/// else (a network share, a relative path).
pub fn drive_of(p: &Path) -> Option<char> {
    match p.components().next()? {
        Component::Prefix(pre) => match pre.kind() {
            Prefix::Disk(d) | Prefix::VerbatimDisk(d) => Some(char::from(d.to_ascii_uppercase())),
            _ => None,
        },
        _ => None,
    }
}

/// OBS reported writing `path` where it records (`obs_record::on_record`, a Replay Buffer clip).
pub fn learn_record_path(app: &mut App, path: &Path) {
    if let Some(d) = drive_of(path) {
        app.health.record_drive = Some(d);
    }
}

/// The clip library's free space, as far as it is known.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum LibrarySpace {
    /// OBS has not reported a figure yet.
    NotChecked,
    /// The library is on the drive OBS records to: OBS's figure (MB) is the library's.
    Same { mb: f64, drive: char },
    /// Another drive, or which drive OBS records to is not known yet.
    Unknown,
}

pub fn library_space(app: &App) -> LibrarySpace {
    let Some(mb) = app.health.last.as_ref().and_then(|h| h.disk_free_mb) else { return LibrarySpace::NotChecked };
    match (drive_of(&app.clips.library), app.health.record_drive) {
        (Some(lib), Some(rec)) if lib == rec => LibrarySpace::Same { mb, drive: lib },
        _ => LibrarySpace::Unknown,
    }
}

impl ObsHealth {
    pub fn new() -> ObsHealth {
        ObsHealth { last: None, prev: None, record_drive: None }
    }

    pub fn on_update(&mut self, h: Health) {
        self.prev = self.last.replace(h);
    }

    /// Percent of frames skipped in the last sweep, the worst of the three; `None` before a report
    /// with frame counts.
    pub fn skipped_pct(&self) -> Option<f64> {
        let last = self.last.as_ref()?;
        let prev = self.prev.as_ref();
        let pairs = [
            (last.stream_skipped_frames.zip(last.stream_total_frames), prev.and_then(|p| p.stream_skipped_frames.zip(p.stream_total_frames))),
            (last.render_skipped_frames.zip(last.render_total_frames), prev.and_then(|p| p.render_skipped_frames.zip(p.render_total_frames))),
            (last.encode_skipped_frames.zip(last.encode_total_frames), prev.and_then(|p| p.encode_skipped_frames.zip(p.encode_total_frames))),
        ];
        pairs.into_iter().filter_map(|(now, before)| pct(now?, before)).reduce(f64::max)
    }
}

/// Skipped over total since `before` (counters that went down, as after a restart, count from 0).
fn pct(now: (u64, u64), before: Option<(u64, u64)>) -> Option<f64> {
    let (skipped, total) = match before {
        Some((s, t)) if now.0 >= s && now.1 >= t => (now.0 - s, now.1 - t),
        _ => now,
    };
    (total > 0).then(|| skipped as f64 * 100.0 / total as f64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_share_is_over_the_last_sweep_and_the_worst_of_three() {
        let mut h = ObsHealth::new();
        assert_eq!(h.skipped_pct(), None);
        h.on_update(Health { render_skipped_frames: Some(10), render_total_frames: Some(1000), ..Health::default() });
        assert_eq!(h.skipped_pct(), Some(1.0));
        h.on_update(Health { render_skipped_frames: Some(10), render_total_frames: Some(1300), encode_skipped_frames: Some(30), encode_total_frames: Some(300), ..Health::default() });
        // Render: nothing new skipped; encode has no earlier report, so its own totals: 10 %.
        assert_eq!(h.skipped_pct(), Some(10.0));
    }
}
