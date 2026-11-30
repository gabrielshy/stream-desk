//! What survives a restart.
//!
//! * [`settings`]: the [`Settings`] struct (meet id, OBS address, rules, theme, ...). No password
//!   ever lives here.
//! * [`store`]: [`SettingsFile`], which loads and saves that struct as JSON in
//!   `%APPDATA%\Stream Desk\settings.json`. Blocking calls; run them off the UI thread.
//! * [`transfer`]: the settings export file for another computer, and importing one.
//! * [`reasons`]: "No-lift reasons", the wording for each referee card per lift.
//! * [`secrets`]: the LiftingCast meet password, the OBS password and the Attempt key, kept in
//!   Windows Credential Manager ([`WindowsCredentials`]) or in memory for tests and headless runs
//!   ([`MemorySecrets`]), behind the [`SecretStore`] trait.

#![forbid(unsafe_code)]

mod error;
pub mod reasons;
pub mod secrets;
pub mod settings;
pub mod store;
pub mod transfer;

pub use error::Error;
pub use secrets::{MemorySecrets, Secret, SecretKey, SecretStore, WindowsCredentials};
pub use settings::Settings;
pub use store::{Loaded, SettingsFile};
