//! The OBS-down banner and the status strip: LiftingCast, OBS, Stream, Replay buffer, Audio and
//! Stream Deck lights, then Start or Stop stream. With red ready-check lines, Start stream turns
//! into "Start anyway" and the red lines show in a bar under the strip (`ready.rs`).

use rune::{Cursor, El, row};
use sd_model::Link;

use crate::obs;
use crate::state::App;
use crate::theme::{self, BORDER, DIM, KEY, PAD, PANEL, RADIUS, RED, TEXT};
use crate::ui::widgets::{label, level_meter, ready_line, status_cell, status_light, status_light_as};

/// The red banner shown while OBS is not running.
pub fn obs_banner() -> El {
    row()
        .key("obs-banner")
        .role("alert")
        .label("OBS is not running. Reopen OBS. Stream Desk reconnects and restores the last scene.")
        .w_full()
        .px(PAD)
        .py(12.0)
        .gap(16.0)
        .center_y()
        .flex_wrap()
        .fill(RED)
        .child(label("OBS is not running", theme::sans(18.0, 700.0), TEXT).a11y_hidden())
        .child(label("Reopen OBS. Stream Desk reconnects and restores the last scene.", theme::sans(14.0, 400.0), TEXT).a11y_hidden())
}

/// The red banner on every tab while the demo meet, a rehearsal or a recorded meet runs with the
/// stream live (`rehearsal::on_air`), with the one button that ends it.
pub fn on_air_banner() -> El {
    let stop = crate::ui::widgets::form_button_by("on-air-stop", "Stop rehearsal", false, |a: &mut App, tx: &mut rune::Tx| crate::rehearsal::stop_any(a, tx.clock()));
    row()
        .key("on-air-banner")
        .role("alert")
        .label(crate::rehearsal::ON_AIR)
        .w_full()
        .px(PAD)
        .py(8.0)
        .gap(16.0)
        .center_y()
        .flex_wrap()
        .fill(RED)
        .child(label(crate::rehearsal::ON_AIR, theme::sans(16.0, 700.0), TEXT).a11y_hidden().grow(1.0).shrink().wrap())
        .child(stop)
}

/// The amber banner while the demo meet runs, a recorded meet plays or no OBS session runs,
/// saying only what is: the meet is simulated or recorded, scene changes are not reaching OBS,
/// or both.
pub fn demo_banner(app: &App) -> El {
    const NO_OBS: &str = "OBS not connected. Scene changes are not reaching OBS.";
    const REHEARSAL: &str = "Rehearsal: simulated lifting with the real roster. Not live.";
    let rehearsal = crate::rehearsal::running(app);
    let text = match (app.demo.is_some(), app.lc.rec.playing(), app.obs_simulated) {
        (true, _, true) if rehearsal => format!("{REHEARSAL} {NO_OBS}"),
        (true, _, false) if rehearsal => REHEARSAL.to_string(),
        (true, _, true) if crate::autotest::running(app) => format!("Auto test. Simulated meet. {NO_OBS}"),
        (true, _, false) if crate::autotest::running(app) => "Auto test. Simulated meet.".to_string(),
        (true, _, true) => "Demo mode. Simulated meet. OBS not connected. Scene changes are not reaching OBS.".to_string(),
        (true, _, false) => "Demo mode. Simulated meet.".to_string(),
        (false, true, true) => format!("{} {NO_OBS}", crate::lc_play::banner(&app.lc.rec)),
        (false, true, false) => crate::lc_play::banner(&app.lc.rec),
        _ => NO_OBS.to_string(),
    };
    row()
        .key("demo-banner")
        .role("status")
        .label(text.as_str())
        .w_full()
        .px(PAD)
        .py(8.0)
        .center_y()
        .fill(theme::AMBER)
        .child(label(text, theme::sans(14.0, 600.0), theme::BG).a11y_hidden())
}

/// `h:mm:ss`, the stream's running time.
fn hms(secs: u32) -> String {
    format!("{:02}:{:02}:{:02}", secs / 3600, secs / 60 % 60, secs % 60)
}

/// The words a light shows for each link state. The prototype only shows Ok, Down and Unknown;
/// Warn has no wording in the design yet.
fn words(link: Link, ok: &'static str, down: &'static str) -> &'static str {
    match link {
        Link::Ok => ok,
        Link::Warn => "Degraded",
        Link::Down => down,
        Link::Unknown => "Unknown",
    }
}

pub fn status_strip(app: &App) -> El {
    let s = &app.status;
    // The demo meet marks its LiftingCast light Warn (amber) "Simulated"; "Simulated" is said of
    // nothing else.
    let demo = app.demo.is_some();
    let words = |link: Link, ok: &'static str, down: &'static str| match (demo, link) {
        (true, Link::Warn) => "Simulated",
        (true, Link::Unknown) => "Not connected",
        _ => words(link, ok, down),
    };
    // No OBS session (and no headless fixture standing in for one): OBS, Stream and Replay
    // buffer are grey "Not connected", whatever the app's own scene tracking holds.
    let no_obs = app.out.real.is_none() && app.obs_simulated;
    // A LiftingCast session (Meet setup tab) drives its own light; without one the demo meet's
    // (or a headless fixture's) shows, and grey "Not connected" while there is no meet.
    let (lc_link, lc_state, lc_fig) = match app.lc.light(app.engine.rules.stale_s) {
        Some((link, state)) => (link, state, None),
        None if app.meet.is_none() && app.demo.is_none() => (Link::Unknown, "Not connected".to_string(), None),
        None => {
            let state = match s.liftingcast {
                Link::Warn if !demo => "Data late",
                other => words(other, "Connected", "No data"),
            };
            let fig = match s.liftingcast {
                Link::Warn | Link::Down => s.stale_secs.map(|n| format!("{n} s")),
                _ => None,
            };
            (s.liftingcast, state.to_string(), fig)
        }
    };
    let stream_fig = (s.stream == Link::Ok).then_some(s.stream_secs).flatten().map(hms);
    let mut buffer_fig = (s.replay_buffer == Link::Ok).then_some(s.replay_secs).flatten().map(|n| format!("{n} s"));
    // A real OBS session words its own lights; the simulated or fixture OBS uses the table above.
    let real = app.out.real.is_some();
    let c = &app.obs_conn;
    let obs_state = if real { c.light() } else { words(s.obs, "Connected", "Not running") };
    let (obs_link, stream_link) = if no_obs { (Link::Unknown, Link::Unknown) } else { (s.obs, s.stream) };
    let obs_state = if no_obs { "Not connected" } else { obs_state };
    let stream_state = match (real, s.stream) {
        (true, Link::Ok) => "Live",
        (true, Link::Down) => "Ended",
        (true, _) => "Not live",
        (false, _) if no_obs => "Not connected",
        (false, l) => words(l, "Live", "Ended"),
    };
    let mut buffer_state = if real { c.buffer_light() } else { words(s.replay_buffer, "Running", "Stopped") };
    let mut buffer_link = s.replay_buffer;
    // Replays come from the clean camera recorder: the built-in buffer is only the fallback, so
    // its being off is no error. Red stays for when neither is available.
    if crate::obs_clean::ready(app) {
        (buffer_link, buffer_state, buffer_fig) = (Link::Ok, "Camera recorder", None);
    } else if no_obs {
        (buffer_link, buffer_state, buffer_fig) = (Link::Unknown, "Not connected", None);
    }

    row()
        .key("status-strip")
        .w_full()
        .gap(1.0)
        .fill(theme::BG)
        .child(status_light("light-liftingcast", "LiftingCast", lc_link, &lc_state, lc_fig))
        .child(status_light("light-obs", "OBS", obs_link, obs_state, None))
        .child(status_light("light-stream", "Stream", stream_link, stream_state, stream_fig))
        .child(status_light_as("light-replay-buffer", "Replay buffer", "Replay", buffer_link, buffer_state, buffer_fig))
        .child(audio_cell(app))
        .child(deck_light(s.stream_deck))
        .child(stream_cell(app))
}

/// The Stream Deck light: green "Connected" while a deck client is connected (the light follows
/// `Server::deck_clients`, `deck_link::refresh_light`), grey "Not connected" otherwise.
fn deck_light(link: Link) -> El {
    let (link, state) = if link == Link::Ok { (Link::Ok, "Connected") } else { (Link::Unknown, "Not connected") };
    status_light("light-stream-deck", "Stream Deck", link, state, None)
}

/// The Audio cell: the state's light, a small level meter of the loudest watched input and the
/// state in words.
fn audio_cell(app: &App) -> El {
    let state = crate::audio::state(app);
    let words = state.words();
    let db = crate::audio::loudest(app).filter(|_| app.obs_conn.connected());
    let spoken = match db {
        Some(d) if state != crate::audio::AudioState::NotConnected => format!("Audio: {words}, peak {d:.0} dB"),
        _ => format!("Audio: {words}"),
    };
    let words = row()
        .gaps(0.0, 8.0)
        .flex_wrap()
        .center_y()
        .grow(1.0)
        .shrink()
        .min_w(0.0)
        .child(row().gap(8.0).center_y().child(label("Audio", theme::sans(13.0, 400.0), DIM).a11y_hidden()).child(level_meter(db, 48.0, 10.0)))
        .child(label(words, theme::sans(13.0, 600.0), TEXT).a11y_hidden());
    status_cell("light-audio", spoken, state.link()).child(words)
}

/// Under the strip while "Start anyway" shows: the red ready-check lines, then where to see all.
pub fn start_check(app: &App) -> Option<El> {
    let red = crate::ready::start_blocked(app)?;
    let mut list = row().key("start-check-lines").role("list").label("Not ready").gap(20.0).flex_wrap().grow(1.0).shrink().min_w(0.0);
    for (i, line) in red.iter().enumerate() {
        list = list.child(ready_line(&format!("start-check-{i}"), crate::ready::Level::Error, line).shrink().min_w(0.0));
    }
    Some(
        row()
            .key("start-check")
            .role("alert")
            .label("Not ready to stream")
            .w_full()
            .px(PAD)
            .py(8.0)
            .gap(16.0)
            .fill(PANEL)
            .child(label("Not ready:", theme::sans(14.0, 600.0), theme::RED_TEXT).a11y_hidden())
            .child(list)
            .child(label("All checks: Meet setup", theme::sans(12.0, 400.0), DIM).a11y_hidden()),
    )
}

/// A small status-strip button. `on: None` draws it disabled.
fn strip_button(key: &str, name: &str, fill: rune::Color, on: Option<fn(&mut App)>) -> El {
    let b = row()
        .key(key)
        .role("button")
        .label(name)
        .min_h(32.0)
        .px(12.0)
        .center()
        .radius(RADIUS)
        .fill(fill)
        .border(1.0, BORDER)
        .child(label(name, theme::sans(13.0, if fill == RED { 600.0 } else { 500.0 }), if on.is_some() { TEXT } else { DIM }).a11y_hidden());
    match on {
        Some(f) => b.focusable(true).focus_ring(2.0, 2.0, TEXT).cursor(Cursor::Pointer).hover(TEXT.alpha(0.07)).press(TEXT.alpha(0.12)).on_press(f),
        None => b.disabled(true),
    }
}

/// Start stream or Stop stream from OBS's real state. Stop takes two presses, as Return to live
/// does: Stop stream turns into Confirm stop with a small Cancel. Disabled without a connection.
fn stream_cell(app: &App) -> El {
    let c = &app.obs_conn;
    let cell = row().key("stop-stream-cell").px(PAD).gap(6.0).center_y().fill(PANEL);
    if !c.connected() {
        // The headless fixtures show the prototype's live stream with no session behind it.
        let name = if app.out.real.is_none() && !app.obs_simulated { "Stop stream" } else { "Stream: OBS not connected" };
        return cell.child(strip_button("stop-stream", name, KEY, None).description("Needs a connection to OBS (OBS tab)."));
    }
    if !c.live() {
        if crate::ready::start_blocked(app).is_some() {
            return cell.child(strip_button("stop-stream", "Start anyway", RED, Some(obs::stream_pressed))).child(strip_button("start-cancel", "Cancel", KEY, Some(crate::ready::cancel_start)));
        }
        return cell.child(strip_button("stop-stream", "Start stream", KEY, Some(obs::stream_pressed)));
    }
    if c.stop_confirm {
        return cell.child(strip_button("stop-stream", "Confirm stop", RED, Some(obs::stream_pressed))).child(strip_button("stop-cancel", "Cancel", KEY, Some(obs::cancel_stop)));
    }
    cell.child(strip_button("stop-stream", "Stop stream", KEY, Some(obs::stream_pressed)))
}
