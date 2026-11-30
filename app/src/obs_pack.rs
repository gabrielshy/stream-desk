//! What OBS needs after a new theme pack, split from `obs.rs`.
//!
//! OBS's "SD Safe Slate" still shows the previous pack's slate until "Set up OBS for me" runs
//! again, and its "SD Overlay" browser source keeps the previous page until it is reloaded. So
//! after a pack becomes active: the session restarts with the new pack (the crate reads the slate
//! and the layout at connect), setup runs by itself if OBS was connected, and the overlay is
//! reloaded (`Cmd::RefreshOverlay`) as the last step: after setup has finished, or on the next
//! successful connect if OBS was not connected. Every "Set up OBS for me" that finishes reloads
//! the overlay too.

use sd_obs::Cmd;

use crate::obs::{SetupState, reconnect, setup_scenes};
use crate::state::App;

/// A new theme pack was loaded (upload or drop). The amber slate line shows until setup runs.
pub fn pack_changed(app: &mut App, clock: f64) {
    app.packs.obs_slate_stale = true;
    app.packs.refresh_pending = true;
    if app.out.real.is_none() {
        return;
    }
    let was_connected = app.obs_conn.connected();
    reconnect(app, clock);
    if was_connected {
        app.packs.repair_pending = true;
    }
    on_connected(app);
}

/// The session is connected (or may be): the repair a pack upload asked for, then the reload.
pub fn on_connected(app: &mut App) {
    if app.packs.repair_pending && app.obs_conn.connected() && app.obs_conn.setup != SetupState::Running {
        app.packs.repair_pending = false;
        setup_scenes(app);
    }
    if app.packs.refresh_pending && app.obs_conn.setup != SetupState::Running {
        refresh(app);
    }
}

/// "Set up OBS for me" finished. A success always reloads the overlay; a failure only when a
/// pack upload is still waiting for its reload.
pub fn setup_finished(app: &mut App, ok: bool) {
    if ok || app.packs.refresh_pending {
        refresh(app);
    }
}

/// Reloads "SD Overlay" now if OBS is connected, else on the next successful connect.
fn refresh(app: &mut App) {
    let connected = app.obs_conn.connected();
    match &mut app.out.real {
        Some(real) if connected => {
            real.sink.send(Cmd::RefreshOverlay);
            app.packs.refresh_pending = false;
            app.say("Overlay reloaded in OBS.");
        }
        _ => app.packs.refresh_pending = true,
    }
}
