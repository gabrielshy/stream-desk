//! The ready check: one list that says, in plain words, whether everything is ready to stream.
//! [`checks`] is a pure function of the app's state, recomputed on every view (Meet setup's
//! "Ready check" block, and the red lines beside "Start anyway" on the Live desk).
//!
//! Start stream: with any red line, the first press arms "Start anyway" and shows the red lines
//! (the same two-press pattern as Stop stream, no modal); the second press starts the stream and
//! logs which red lines it overrode. Amber lines never block. Lines that need OBS read amber
//! "waiting for OBS" while it is not connected; the OBS line itself is red then.

use sd_model::{Link, ObsScene};
use sd_obs::{Cmd, CleanReplay};

use crate::audio::AudioState;
use crate::state::App;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    Ok,
    Warn,
    Error,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Check {
    pub level: Level,
    pub text: String,
}

fn check(level: Level, text: impl Into<String>) -> Check {
    Check { level, text: text.into() }
}

/// The canvas the theme packs are made for.
pub const CANVAS: (u32, u32) = (1920, 1080);
/// Skipped frames in the last sweep: amber above, red above.
pub const SKIPPED_WARN_PCT: f64 = 1.0;
pub const SKIPPED_ERROR_PCT: f64 = 5.0;
/// Free disk space where OBS records: amber under, red under (MB).
pub const DISK_WARN_MB: f64 = 10.0 * 1024.0;
pub const DISK_ERROR_MB: f64 = 2.0 * 1024.0;
/// The theme check's warning about web fonts (`sd_theme`'s wording).
const WEB_FONTS: &str = "loads fonts from the internet";

fn waiting(what: &str) -> Check {
    check(Level::Warn, format!("{what}: waiting for OBS."))
}

fn pack(app: &App) -> Check {
    let Some(p) = &app.packs.active else { return check(Level::Error, "No theme pack loaded. Upload the meet's zip.") };
    // The names shown, edited in the app or the pack's.
    let placeholders = crate::sponsors::placeholders_shown(app);
    let fonts = p.report.findings.iter().any(|f| f.text.contains(WEB_FONTS));
    match (placeholders, fonts) {
        (false, false) => check(Level::Ok, format!("Theme pack {} loaded.", p.name())),
        (true, false) => check(Level::Warn, format!("Theme pack {} loaded, but the sponsor names are placeholders.", p.name())),
        (false, true) => check(Level::Warn, format!("Theme pack {} loaded, but the overlay loads fonts from the internet.", p.name())),
        (true, true) => check(Level::Warn, format!("Theme pack {} loaded, but the sponsor names are placeholders and the overlay loads fonts from the internet.", p.name())),
    }
}

fn liftingcast(app: &App) -> Check {
    if app.demo.is_some() {
        return check(Level::Warn, "Demo meet: LiftingCast is not connected.");
    }
    if app.lc.rec.playing() {
        return check(Level::Warn, "Recorded meet: LiftingCast is not connected.");
    }
    match app.lc.light(app.engine.rules.stale_s) {
        Some((Link::Ok, _)) if app.meet.is_some() => check(Level::Ok, "LiftingCast connected and receiving data."),
        Some((Link::Ok, _)) => check(Level::Warn, "LiftingCast connected, waiting for the meet's data."),
        Some((Link::Down, s)) => check(Level::Error, format!("LiftingCast: {s}.")),
        Some((_, s)) => check(Level::Warn, format!("LiftingCast: {s}.")),
        // A headless fixture's sample meet stands in for a session.
        None if app.meet.is_some() && app.status.liftingcast == Link::Ok => check(Level::Ok, "LiftingCast connected and receiving data."),
        None => check(Level::Error, "LiftingCast is not connected to a meet."),
    }
}

fn obs(app: &App) -> Check {
    if app.obs_conn.connected() {
        return check(Level::Ok, "OBS connected.");
    }
    use sd_obs::Status;
    if app.out.real.is_some() && app.obs_conn.status == Some(Status::Connecting) {
        return check(Level::Warn, "OBS: connecting.");
    }
    check(
        Level::Error,
        match (&app.out.real, &app.obs_conn.status) {
            (Some(_), Some(Status::AuthFailed)) => "OBS: wrong WebSocket password. Fix it on the OBS tab.",
            (Some(_), Some(Status::Unreachable)) => "OBS is not running.",
            (Some(_), Some(Status::Reconnecting)) => "OBS connection lost. Reconnecting.",
            _ => "OBS is not connected. Connect it on the OBS tab.",
        },
    )
}

/// SD scenes known to be in OBS: the last health sweep's scene list and the last setup's report.
fn scene_present(app: &App, s: ObsScene) -> bool {
    let swept = app.health.last.as_ref().and_then(|h| h.scenes.as_ref()).is_some_and(|l| l.iter().any(|n| n == s.name()));
    let set_up = match &app.obs_conn.setup {
        crate::obs::SetupState::Done(r) => r.created_scenes.iter().chain(&r.existing_scenes).any(|n| n == s.name()),
        _ => false,
    };
    swept || set_up
}

fn scenes(app: &App) -> Check {
    let missing: Vec<&str> = [ObsScene::Live, ObsScene::Replay, ObsScene::Safe].into_iter().filter(|s| !scene_present(app, *s)).map(ObsScene::name).collect();
    if missing.is_empty() {
        return check(Level::Ok, "Scenes SD Live, SD Replay and SD Safe are in OBS.");
    }
    let known = app.health.last.as_ref().is_some_and(|h| h.scenes.is_some()) || matches!(app.obs_conn.setup, crate::obs::SetupState::Done(_));
    if !known {
        return check(Level::Warn, "Scenes not checked yet. Press Check again or Set up OBS for me.");
    }
    check(Level::Error, format!("Missing in OBS: {}. Press Set up OBS for me on the OBS tab.", missing.join(", ")))
}

fn overlay(app: &App) -> Check {
    match app.out.clients_seen {
        Some(1) => check(Level::Ok, "1 overlay page is connected."),
        Some(n) if n > 1 => check(Level::Ok, format!("{n} overlay pages are connected.")),
        Some(_) => check(Level::Error, "No overlay page is connected. Add the overlay address to OBS as a Browser source."),
        None => check(Level::Error, "The overlay server is not running."),
    }
}

fn replay(app: &App) -> Check {
    if crate::obs_clean::ready(app) {
        if let Some(short) = crate::obs_replay::buffer_short(app) {
            return check(Level::Warn, short);
        }
        return check(Level::Ok, "Replays: the clean camera recorder is ready.");
    }
    let reason = match &app.obs_conn.clean {
        _ if !app.obs_form.clean_replay => "camera-only replays are switched off".to_string(),
        Some(CleanReplay::PluginMissing) => "the Source Record plugin is not in OBS".into(),
        Some(CleanReplay::NotSetUp) => "the clean recorder is not set up".into(),
        Some(CleanReplay::Failed(why)) => why.trim().trim_end_matches('.').to_string(),
        _ => "the clean recorder is not ready".into(),
    };
    match app.obs_conn.buffer {
        Some((true, true)) => check(Level::Warn, format!("Replays use OBS's Replay Buffer, with graphics: {reason}.")),
        Some((true, false)) => check(Level::Error, format!("No replays: OBS's Replay Buffer is not running and {reason}.")),
        Some((false, _)) => check(Level::Error, format!("No replays: OBS's Replay Buffer is off and {reason}.")),
        None => check(Level::Warn, "Replays: checking."),
    }
}

fn audio(app: &App) -> Check {
    match crate::audio::state(app) {
        AudioState::Good => check(Level::Ok, "Audio is good."),
        AudioState::Quiet => check(Level::Warn, "Audio is quiet: the loudest watched input has stayed under -30 dB for 30 s."),
        AudioState::Silent { secs } => check(Level::Error, format!("Audio is silent: no sound for {secs} s.")),
        AudioState::Clipping => check(Level::Error, "Audio is clipping. Turn the input down in OBS."),
        AudioState::Muted => check(Level::Error, format!("Muted in OBS: {}.", crate::audio::muted_inputs(app).join(", "))),
        AudioState::MutedForPanic => check(Level::Warn, "The venue mic is muted for Panic."),
        AudioState::StreamMuted => check(Level::Warn, "The stream is muted (Mute stream on the Live desk)."),
        AudioState::NoInputs => check(Level::Error, "OBS has no audio inputs to watch."),
        AudioState::Checking => check(Level::Warn, "Audio: checking."),
        AudioState::NotConnected => waiting("Audio"),
    }
}

fn destination(app: &App) -> Check {
    match app.health.last.as_ref().and_then(|h| h.stream_destination) {
        Some(true) => check(Level::Ok, "A stream destination is set in OBS."),
        // Not sure: a service type may store no server, and an account linked inside OBS has
        // neither server nor key.
        Some(false) => check(Level::Warn, "No stream key or server found in OBS. If your account is linked inside OBS, ignore this."),
        None => check(Level::Warn, "Stream destination not checked yet."),
    }
}

fn picture(app: &App) -> Check {
    let Some(h) = &app.health.last else { return check(Level::Warn, "Picture not checked yet.") };
    let mut level = Level::Ok;
    let mut text = match h.canvas {
        Some(c) if c == CANVAS => format!("Canvas {}x{}", c.0, c.1),
        Some((w, h)) => {
            level = Level::Warn;
            format!("Canvas is {w}x{h}, not {}x{}", CANVAS.0, CANVAS.1)
        }
        None => {
            level = Level::Warn;
            "Canvas size unknown".into()
        }
    };
    match app.health.skipped_pct() {
        Some(p) if p > SKIPPED_ERROR_PCT => {
            level = Level::Error;
            text.push_str(&format!(", {p:.1} % of frames skipped in the last check."));
        }
        Some(p) if p > SKIPPED_WARN_PCT => {
            level = level.max(Level::Warn);
            text.push_str(&format!(", {p:.1} % of frames skipped in the last check."));
        }
        Some(_) => text.push_str(", no skipped frames to speak of."),
        None => text.push('.'),
    }
    check(level, text)
}

fn disk(app: &App) -> Check {
    match app.health.last.as_ref().and_then(|h| h.disk_free_mb) {
        Some(mb) if mb < DISK_ERROR_MB => check(Level::Error, format!("Only {:.1} GB free where OBS records.", mb / 1024.0)),
        Some(mb) if mb < DISK_WARN_MB => check(Level::Warn, format!("{:.1} GB free where OBS records.", mb / 1024.0)),
        Some(mb) => check(Level::Ok, format!("{:.0} GB free where OBS records.", mb / 1024.0)),
        None => check(Level::Warn, "Disk space not checked yet."),
    }
}

fn recording(app: &App) -> Check {
    let local = app.recording.local;
    match crate::obs_record::recording(app) {
        Some(true) => check(Level::Ok, "OBS is recording a local copy."),
        Some(false) if local && app.obs_conn.live() => check(Level::Warn, "Not recording a local copy, though it is switched on. Start it in OBS."),
        Some(false) if local => check(Level::Ok, "A local copy is recorded when the stream starts."),
        Some(false) => check(Level::Warn, "Not recording a local copy."),
        None => check(Level::Warn, "Local recording not checked yet."),
    }
}

/// With "Keep every lift": under 20 GB free on the clip library's drive, about how many lifts
/// still fit. Only when the library is on the drive OBS records to (OBS's figure is that
/// drive's); for another drive the free space is not known and nothing is said.
fn clip_space(app: &App) -> Option<Check> {
    if !app.clips.keep_every {
        return None;
    }
    let crate::obs_health::LibrarySpace::Same { mb, .. } = crate::obs_health::library_space(app) else { return None };
    let mb = Some(mb).filter(|mb| *mb < crate::clips::LOW_SPACE_MB)?;
    Some(match app.clips.average().filter(|b| *b > 0) {
        Some(avg) => {
            let lifts = (mb * 1024.0 * 1024.0 / avg as f64).floor() as u64;
            check(Level::Warn, format!("About {lifts} lifts of space left for lift clips ({:.1} GB free).", mb / 1024.0))
        }
        None => check(Level::Warn, format!("Only {:.1} GB free for lift clips.", mb / 1024.0)),
    })
}

fn slate(app: &App) -> Check {
    let Some(name) = app.packs.active.as_ref().map(|p| p.name().to_string()) else {
        return check(Level::Warn, "No theme pack: the safe slate in OBS is not the meet's.");
    };
    if app.packs.obs_slate_stale {
        return check(Level::Warn, "OBS still has the previous pack's safe slate. Press Set up OBS for me.");
    }
    if !scene_present(app, ObsScene::Safe) {
        let known = app.health.last.as_ref().is_some_and(|h| h.scenes.is_some());
        return if known {
            check(Level::Error, "SD Safe is missing in OBS: Panic has no safe slate. Press Set up OBS for me.")
        } else {
            check(Level::Warn, "Safe slate not checked yet: SD Safe is not known to be in OBS.")
        };
    }
    check(Level::Ok, format!("The safe slate in OBS is {name}'s."))
}

fn deck(app: &App) -> Check {
    if app.status.stream_deck == Link::Ok {
        check(Level::Ok, "Stream Deck connected.")
    } else {
        check(Level::Warn, "Stream Deck not connected. It is optional.")
    }
}

/// Every line, in order. Lines that need OBS wait for it while it is not connected.
pub fn checks(app: &App) -> Vec<Check> {
    let up = app.obs_conn.connected();
    let need = |c: Check, what: &str| if up { c } else { waiting(what) };
    let mut list = vec![
        pack(app),
        liftingcast(app),
        obs(app),
        need(scenes(app), "Scenes"),
        overlay(app),
        need(replay(app), "Replays"),
        audio(app),
        need(destination(app), "Stream destination"),
        need(picture(app), "Picture"),
        need(disk(app), "Disk space"),
        need(recording(app), "Local recording"),
        need(slate(app), "Safe slate"),
        deck(app),
    ];
    if up && let Some(c) = clip_space(app) {
        // Right after the disk line.
        list.insert(10, c);
    }
    if crate::rehearsal::on_air(app) {
        list.insert(0, check(Level::Error, crate::rehearsal::ON_AIR));
    }
    list
}

/// The red lines' sentences.
pub fn red_lines(app: &App) -> Vec<String> {
    checks(app).into_iter().filter(|c| c.level == Level::Error).map(|c| c.text).collect()
}

/// "Start stream" (and "Start anyway"). With red lines the first press only arms.
pub fn start_pressed(app: &mut App) {
    let red = red_lines(app);
    if !red.is_empty() && !app.start_armed {
        app.start_armed = true;
        return;
    }
    app.start_armed = false;
    if let Some(real) = &mut app.out.real {
        real.sink.send(Cmd::StartStream);
    }
    crate::obs_record::stream_started(app);
    if !red.is_empty() {
        app.say(format!("Stream started anyway, with {}: {}", if red.len() == 1 { "1 red line".to_string() } else { format!("{} red lines", red.len()) }, red.join(" ")));
    }
    app.say("Start stream sent to OBS.");
}

pub fn cancel_start(app: &mut App) {
    app.start_armed = false;
}

/// "Start anyway" shows: armed and still something red.
pub fn start_blocked(app: &App) -> Option<Vec<String>> {
    if !app.start_armed {
        return None;
    }
    Some(red_lines(app)).filter(|r| !r.is_empty())
}

/// A session started or ended: audio, health and an armed "Start anyway" start over.
pub fn session_reset(app: &mut App) {
    app.audio.reset();
    // Which drive OBS records to is kept: it is learnt only from files OBS reports.
    let drive = app.health.record_drive;
    app.health = crate::obs_health::ObsHealth::new();
    app.health.record_drive = drive;
    app.start_armed = false;
    app.recording.active = None;
}
