//! "Public meets today" on Meet setup: LiftingCast's public meet list
//! (`sd_liftingcast::public_meets`), fetched on a short-lived thread when the operator asks,
//! narrowed to meets dated yesterday to tomorrow (UTC, so every time zone's "today" is in it)
//! and filtered as the operator types. Picking one fills the "Meet link or ID" field.

use std::sync::mpsc::{self, Receiver, TryRecvError};

use rune::TextEdit;
use sd_liftingcast::PublicMeet;
use sd_liftingcast::meets::today_utc_days;

use crate::lc::Phase;
use crate::state::App;

/// The failure line.
pub const LOAD_FAILED: &str = "Could not load the list. Check the internet connection.";

pub enum List {
    /// Not asked for yet.
    Idle,
    Loading(Receiver<Result<Vec<PublicMeet>, String>>),
    /// Yesterday to tomorrow, by date then name.
    Loaded(Vec<PublicMeet>),
    Failed,
}

pub struct Meets {
    /// Typed text narrows the list (name or ID, any case).
    pub filter: TextEdit,
    pub list: List,
}

impl Meets {
    pub fn new() -> Meets {
        Meets { filter: TextEdit::new(""), list: List::Idle }
    }

    pub fn loading(&self) -> bool {
        matches!(self.list, List::Loading(_))
    }

    /// The loaded meets the filter lets through.
    pub fn shown(&self) -> Vec<&PublicMeet> {
        let List::Loaded(all) = &self.list else { return Vec::new() };
        let needle = self.filter.text.trim().to_lowercase();
        all.iter().filter(|m| needle.is_empty() || m.name.to_lowercase().contains(&needle) || m.id.contains(&needle)).collect()
    }
}

/// "Show today's meets": fetches the list over HTTPS on a short-lived thread.
pub fn show(app: &mut App) {
    show_with(app, || sd_liftingcast::public_meets(sd_liftingcast::MEETS_BASE_URL).map_err(|e| e.to_string()));
}

/// [`show`] with the fetch passed in (tests pass one with no network). It runs on its own thread.
pub fn show_with(app: &mut App, fetch: impl FnOnce() -> Result<Vec<PublicMeet>, String> + Send + 'static) {
    if app.lc.meets.loading() {
        return;
    }
    let (tx, rx) = mpsc::channel();
    let spawned = std::thread::Builder::new().name("sd-liftingcast-meets".into()).spawn(move || {
        let _ = tx.send(fetch());
    });
    app.lc.meets.list = if spawned.is_ok() { List::Loading(rx) } else { List::Failed };
}

/// The fetch's answer, narrowed to `today - 1 ..= today + 1` (days since 1970-01-01) and sorted.
pub fn loaded(app: &mut App, result: Result<Vec<PublicMeet>, String>, today: i64) {
    app.lc.meets.list = match result {
        Ok(all) => {
            let mut near: Vec<PublicMeet> = all.into_iter().filter(|m| m.days().is_some_and(|d| (today - 1..=today + 1).contains(&d))).collect();
            near.sort_by(|a, b| a.days().cmp(&b.days()).then_with(|| a.name.cmp(&b.name)));
            List::Loaded(near)
        }
        Err(_) => List::Failed,
    };
}

/// From `lc::poll`: collects the list once it arrives. True then.
pub fn poll(app: &mut App) -> bool {
    let List::Loading(rx) = &app.lc.meets.list else { return false };
    let result = match rx.try_recv() {
        Ok(r) => r,
        Err(TryRecvError::Empty) => return false,
        Err(TryRecvError::Disconnected) => Err("the list thread stopped".into()),
    };
    loaded(app, result, today_utc_days());
    true
}

/// A meet in the list was picked: its ID goes in the link field.
pub fn pick(app: &mut App, id: &str) {
    app.lc.meet_id.replace_text(id);
    if matches!(app.lc.phase, Phase::NeedId | Phase::BadLink) {
        app.lc.phase = Phase::Idle;
    }
}
