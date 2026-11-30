//! Stream Desk: the operator's window for a powerlifting livestream.
//! `cargo run -p stream-desk` opens it; `-- --snap out.png --scene panic` renders it headless
//! (`--list-scenes` lists the states).

#![forbid(unsafe_code)]
// A release build is a plain Windows program: no console window opens behind it.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod attempt_live;
mod audio;
mod autotest;
mod autotest_check;
mod autotest_history;
mod clips;
mod commentary;
mod confidence;
mod decided;
mod deck_link;
mod dispatch;
mod effects;
mod hand;
mod history;
mod hotkeys;
mod keys;
mod lc;
mod lc_link;
mod lc_meets;
mod lc_play;
mod lifters;
mod logfile;
mod obs;
mod obs_clean;
mod obs_health;
mod obs_pack;
mod obs_record;
mod obs_replay;
mod overlay;
mod overlay_state;
mod pack;
mod persist;
mod reasons;
mod ready;
mod registration;
mod rehearsal;
mod scenes;
mod scenes_lifters;
mod settings_io;
mod sponsors;
mod weighin;
mod state;
mod theme;
mod timestamps;
mod timings;
mod ui;
mod wipe;

#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_audio;
#[cfg(test)]
mod tests_autotest;
#[cfg(test)]
mod tests_quick_audio;
#[cfg(test)]
mod tests_cards;
#[cfg(test)]
mod tests_clips;
#[cfg(test)]
mod tests_clip_race;
#[cfg(test)]
mod tests_extras;
#[cfg(test)]
mod tests_logos;
#[cfg(test)]
mod tests_fixes;
#[cfg(test)]
mod tests_e2e;
#[cfg(test)]
mod tests_deck;
#[cfg(test)]
mod tests_hand;
#[cfg(test)]
mod tests_history;
#[cfg(test)]
mod tests_hotkeys;
#[cfg(test)]
mod tests_lc;
#[cfg(test)]
mod tests_lifters;
#[cfg(test)]
mod tests_meet;
#[cfg(test)]
mod tests_obs;
#[cfg(test)]
mod tests_obs_layout;
#[cfg(test)]
mod tests_obs_script;
#[cfg(test)]
mod tests_session_end;
#[cfg(test)]
mod tests_overlay;
#[cfg(test)]
mod tests_pack;
#[cfg(test)]
mod tests_ready;
#[cfg(test)]
mod tests_registration;
#[cfg(test)]
mod tests_rehearsal;
#[cfg(test)]
mod tests_replay;
#[cfg(test)]
mod tests_persist;
#[cfg(test)]
mod tests_soak;
#[cfg(test)]
mod tests_speed;
#[cfg(test)]
mod tests_timer;
#[cfg(test)]
mod tests_transfer;
#[cfg(test)]
mod tests_wipe;
#[cfg(test)]
mod tests_grow;
#[cfg(test)]
mod tests_timings;
#[cfg(test)]
mod tests_attempt_live;

use rune::{AppSpec, ImageCache};

use crate::state::App;

/// IBM Plex Sans (400, 500, 600, 700) and IBM Plex Mono (400, 500), OFL (`assets/fonts/OFL.txt`).
const FONTS: &[&[u8]] = &[
    include_bytes!("../assets/fonts/IBMPlexSans-Regular.ttf"),
    include_bytes!("../assets/fonts/IBMPlexSans-Medium.ttf"),
    include_bytes!("../assets/fonts/IBMPlexSans-SemiBold.ttf"),
    include_bytes!("../assets/fonts/IBMPlexSans-Bold.ttf"),
    include_bytes!("../assets/fonts/IBMPlexMono-Regular.ttf"),
    include_bytes!("../assets/fonts/IBMPlexMono-Medium.ttf"),
];

/// The built-in safe slate, shown in the program monitor for Break and Panic while no theme
/// pack is active (the active pack's own slate replaces it, `pack::slate_image`).
const SAFE_SLATE: &[u8] = include_bytes!("../assets/safe-slate.png");

fn setup(app: &mut App, waker: rune::Waker) {
    let cache = ImageCache::new(waker);
    let slate = cache.load(SAFE_SLATE);
    // One small PNG, decoded before the first frame so Panic never shows an empty monitor.
    // A decode failure leaves the monitor's text fallback; it is not fatal.
    if let Err(e) = slate.wait() {
        eprintln!("stream-desk: safe slate did not decode: {e}");
    }
    app.slate = Some(slate);
    app.images = Some(cache);
}

/// The exe's icon resource (`build.rs`), also the window's title bar and taskbar icon.
#[cfg(windows)]
const ICON_RESOURCE_ID: u16 = 1;

fn main() {
    #[cfg(windows)]
    rune::set_app_icon_resource(ICON_RESOURCE_ID);
    let spec = AppSpec::<App> {
        min_size: Some((1280.0, 720.0)),
        scenes: scenes::SCENES,
        fonts: FONTS,
        families: (theme::SANS_FAMILY, theme::MONO_FAMILY),
        setup: Some(setup),
        poll: Some(dispatch::poll),
        on_key: Some(keys::on_key),
        ..AppSpec::new("Stream Desk", (1440.0, 900.0), App::start, ui::view)
    };
    let app = rune::App::new(spec);
    let handle = app.handle();
    // The overlay server starts and the settings and the theme pack load (on a background
    // thread) after the first frame, in the real window only: Rune does not call `on_ready` in
    // headless runs (`--snap`, `--script`) or `Runtime` tests, so those never touch the real
    // settings file, themes folder or Credential Manager. `STREAM_DESK_MEET` (a meet link or ID,
    // optionally `STREAM_DESK_PLATFORM`) connects to that meet's public copy at start without
    // saving it; `STREAM_DESK_RECORDING` (optionally `STREAM_DESK_RECORDING_SPEED`) plays a
    // recording at start.
    app.on_ready(move |_| {
        handle.update(|s, tx| {
            // The sponsor logo folder first, so the server serves it from the start.
            sponsors::set_dir(s, sponsors::real_dir());
            overlay::start(s, tx.clock());
            // The commentator page may be served from here on (the saved switch starts it once
            // the settings load).
            s.commentary.listener = commentary::Listener::Real;
            s.persist = persist::Persist::real();
            s.packs.library = pack::Library::real();
            s.obs_form.replay_dir = obs_clean::replays_dir();
            obs_clean::make_dir(&s.obs_form.replay_dir);
            if !s.clips.chosen {
                s.clips.library = clips::default_library();
            }
            if let Some(dir) = logfile::default_dir() {
                s.logfile = logfile::LogFile::start(dir);
            }
            // The timestamp log for Attempt: read and appended on its own thread.
            if let Some(dir) = timings::default_dir() {
                s.timings = timings::Timings::new(dir, timings::Io::thread());
            }
            // Live timings for Attempt: only here can anything reach attemptpl.com, and only once
            // the operator switches it on or runs the dry run.
            s.live = attempt_live::Live::real();
            // The saved Attempt lookups: read when a meet's roster arrives, never looked up here.
            s.lifters.dir = lifters::default_dir();
            // Registration lists 30 days past their meet are deleted (on a thread).
            registration::retention(s);
            persist::start(s);
            // For testing from the command line: a meet or a recording named in the environment.
            lc::connect_from_env(s, tx.clock());
            lc_play::play_from_env(s);
        })
    })
    // The saved activity log's last lines are flushed before the app goes.
    .on_quit(|s, _| {
        s.timings.finish();
        s.logfile.finish();
    })
    .run();
}
