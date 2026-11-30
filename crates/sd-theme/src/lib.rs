//! Theme packs: reading a pack's `theme.json` ([`Manifest`]), checking an unpacked pack
//! ([`check_dir`]), and importing, listing and removing packs in the app's themes folder
//! ([`import_zip`], [`list`], [`remove`]).
//!
//! Everything here does blocking file work. Call it from a worker thread, never from the UI
//! thread.

#![forbid(unsafe_code)]

mod check;
mod error;
mod import;
mod library;
mod manifest;
mod names;
mod png;

pub use check::{check_dir, Finding, Level, Report, KNOWN_SCENES, SUPPORTED_CONTRACT, SUPPORTED_FORMAT_VERSION};
pub use error::Error;
pub use import::{import_zip, import_zip_with, ImportOptions, Imported};
pub use library::{list, remove, Installed};
pub use manifest::{
    Assets, Font, Manifest, Meet, Rect, Replay, ReplayExit, ReplayExitFrame, Sponsor, Transitions, Wipe, FORMAT, REPLAY_EXIT_FADE_MAX_MS, REPLAY_EXIT_FRAME_MAX_PX, REPLAY_EXIT_MAX_MS,
    REPLAY_EXIT_WAIT_MARGIN_MS, WIPE_HOLD_MARGIN_MS, WIPE_MAX_MS,
};
pub use png::{png_size, PngSize};
