//! Starts the overlay server OBS loads graphics from. Runs once, from `App::on_ready` in the
//! real window only (Rune does not call `on_ready` in headless runs or `Runtime` tests), so
//! the port bind and the thread spawn never delay the first frame.
//!
//! The server starts before the theme pack is chosen (`pack.rs`, with the settings load) and
//! serves nothing until then: its root is empty, so every file is "not found". The Stream Deck
//! link (`deck_link.rs`) rides on the same server and works with or without a pack.

use std::path::PathBuf;

use sd_core::contract;

use crate::state::App;

pub const PORT: u16 = 4777;

/// Starts the server on port 4777 (serving the active pack, if one is already chosen), logs
/// the outcome, then sends everything the overlay shows. Does nothing after the first call.
pub fn start(app: &mut App, clock: f64) {
    if app.out.server_tried {
        return;
    }
    app.out.server_tried = true;
    let root = app.packs.active.as_ref().map_or_else(PathBuf::new, |p| p.dir.clone());
    match sd_server::start(sd_server::Config { root, port: PORT }) {
        Ok(server) => {
            app.say(format!("Overlay ready at {}.", server.overlay_url()));
            server.set_sponsor_logo_dir(app.sponsors.dir.clone());
            app.out.server = Some(std::sync::Arc::new(server));
        }
        Err(sd_server::Error::PortInUse(port)) => {
            app.say(format!("Port {port} is in use. Overlay not served."));
            return;
        }
        Err(e) => {
            app.say(format!("Overlay not served: {e}."));
            return;
        }
    }
    send_all(app, clock);
}

/// Sends sponsors (`sponsors::message`: the active pack's or the list edited for it, with their
/// logos; none without a pack), graphics, the replay speed
/// (`contract::replay`, an optional extension), scene (and, on a scene that can take a timer,
/// its countdown or `null` for none), then `state` or `stale` and `event`
/// (`overlay_state::send`; nothing about lifters while no meet is known). After the server
/// starts and whenever the pack changes.
pub fn send_all(app: &mut App, clock: f64) {
    let sponsors = crate::sponsors::message(app);
    let desk = &app.engine.desk;
    app.out.send(|| sponsors);
    app.out.send(|| contract::graphics(desk.graphics));
    let speed = crate::effects::replay_speed_pct(&app.engine.rules);
    app.out.send(|| contract::replay(speed));
    app.out.send(|| contract::scene(desk.scene));
    if desk.scene.has_timer() {
        app.out.send(|| contract::countdown(desk.timer_left));
    }
    if app.meet.is_some() {
        crate::overlay_state::send(app, clock);
        crate::overlay_state::send_event(app, true);
    }
}
