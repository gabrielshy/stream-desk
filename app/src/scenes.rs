//! Named states for headless snapshots (`--scene`), matching the prototype's `start` states.
//! Each starts from [`App::fixture`] (the sample meet, no simulator, no server) and drives the
//! engine's desk with real commands. All but `default` pin the log clock to the prototype's
//! "12:43" so snapshots are stable. Without `--scene` the app starts with no meet instead.
//!
//! The `tab-*` scenes keep the state the app opens in (no meet, the demo off) unless noted, make the
//! dev theme pack active (as the start choice does in the real window when no pack is
//! installed; `tab-setup-nopack` has none), and drive the LiftingCast
//! session by feeding `Update` values to `lc::handle_update`: no scene opens a connection.
//! The OBS scenes start a session on a recording sink (`obs::Sink::recorder`) and feed
//! `sd_obs::Update`s to `obs::handle_update`; they never call `sd_obs::connect`.

use sd_core::Event;
use sd_liftingcast::{PlatformInfo, Status, Update};
use sd_model::{Command, Link, MeetState, Scene as DeskScene};

use crate::dispatch::dispatch;
use crate::hotkeys::{Action, Hk};
use crate::lc::{check_age, handle_update};
use crate::obs::{self, Sink};
use crate::pack::Upload;
use crate::state::{App, LogClock, Tab};

/// An OBS session on a recorder that has connected and reported the prototype's OBS: inputs,
/// the replay buffer running, the stream live for 1:42:07.
fn obs_connected(app: &mut App) {
    app.obs_form.password.replace_text("not-the-real-one");
    app.obs_form.camera = Some("ATEM Mini (Video Capture Device)".into());
    obs::begin(app, Sink::recorder(), "127.0.0.1:4455".into());
    let inputs = ["ATEM Mini (Video Capture Device)", "Mic/Aux", "Desktop Audio", "SD Overlay", "SD Replay Clip", "SD Safe Slate"];
    for u in [
        sd_obs::Update::Status(sd_obs::Status::Connected { obs_version: "31.0.2".into() }),
        sd_obs::Update::Stream { live: true, secs: Some(6127) },
        sd_obs::Update::ReplayBuffer { enabled: true, running: true },
        sd_obs::Update::Inputs(inputs.iter().map(|s| (*s).to_string()).collect()),
        sd_obs::Update::ProgramScene("SD Live".into()),
    ] {
        obs::handle_update(app, u, 0.0);
    }
}

/// A stand-in for an OBS screenshot: a 960x540 frame decoded the way real ones are (Rune's
/// image worker), waited for so the snapshot is deterministic.
fn standin_frame() -> Option<rune::Image> {
    let (w, h) = (960u32, 540u32);
    let mut rgba = Vec::with_capacity((w * h * 4) as usize);
    for y in 0..h {
        for x in 0..w {
            // A dim stage with a lit platform in the middle and a lifter bar near the bottom.
            let (dx, dy) = ((x as f32 - 480.0) / 480.0, (y as f32 - 300.0) / 300.0);
            let lit = (1.0 - (dx * dx + dy * dy)).max(0.0);
            let bar = (440..480).contains(&y) && (60..900).contains(&x);
            let v = (24.0 + 90.0 * lit) as u8;
            let px = if bar { [200, 16, 46, 255] } else { [v, v, v.saturating_add(6), 255] };
            rgba.extend_from_slice(&px);
        }
    }
    let cache = rune::ImageCache::new(std::sync::Arc::new(|| {}));
    let img = cache.rgba(w, h, rgba);
    img.wait().ok()?;
    Some(img)
}

/// The fader each scene input sits at.
fn fader(input: &str) -> f32 {
    match input {
        "Desktop Audio" => -12.0,
        "Mic/Aux" => -3.0,
        _ => 0.0,
    }
}

/// One audio report from OBS at `clock`: (input, peak dB, muted).
fn audio(app: &mut App, levels: &[(&str, f32, bool)], clock: f64) {
    let levels = levels.iter().map(|(n, db, m)| sd_obs::AudioLevel { input: (*n).into(), peak_db: *db, muted: *m, volume_db: Some(fader(n)) }).collect();
    obs::handle_update(app, sd_obs::Update::Audio(levels), clock);
}

/// The prototype's OBS inputs with audio, at a speaking level.
fn audio_good(app: &mut App) {
    audio(app, &[("Desktop Audio", -24.0, false), ("Mic/Aux", -14.0, false), ("SD Overlay", -100.0, false), ("SD Replay Clip", -100.0, true)], 0.0);
}

/// A health report with everything as it should be (`canvas` aside).
fn health(app: &mut App, canvas: (u32, u32), destination: bool, disk_mb: f64, recording: bool) {
    let scenes = ["SD Live", "SD Replay", "SD Safe", "SD Camera"].iter().map(|s| (*s).to_string()).collect();
    let h = sd_obs::Health {
        render_skipped_frames: Some(0),
        render_total_frames: Some(36_000),
        encode_skipped_frames: Some(0),
        encode_total_frames: Some(36_000),
        cpu_percent: Some(9.0),
        disk_free_mb: Some(disk_mb),
        recording: Some(recording),
        canvas: Some(canvas),
        output: Some((1920, 1080)),
        fps: Some(60.0),
        stream_destination: Some(destination),
        scenes: Some(scenes),
        ..sd_obs::Health::default()
    };
    obs::handle_update(app, sd_obs::Update::Health(h), 0.0);
}

/// The Meet setup tab with LiftingCast live on the sample meet and OBS connected (on a recorder).
/// A pack held in memory (nothing is read): the demo pack's name, with or without a wipe.
pub fn pack_with(wipe: Option<sd_theme::Wipe>) -> crate::pack::Active {
    pack_with_exit(wipe, None)
}

/// [`pack_with`], with or without a replay exit too.
pub fn pack_with_exit(wipe: Option<sd_theme::Wipe>, replay_exit: Option<sd_theme::ReplayExit>) -> crate::pack::Active {
    let manifest = sd_theme::Manifest {
        id: "stream-desk-demo".into(),
        name: "Demo meet".into(),
        transitions: sd_theme::Transitions { wipe, replay_exit },
        ..sd_theme::Manifest::default()
    };
    crate::pack::Active { dir: std::path::PathBuf::new(), manifest, report: sd_theme::Report::default(), installed: true, files: 0 }
}

fn setup_connected(app: &mut App) {
    typed_and_connecting(app);
    handle_update(app, Update::Status(Status::Live), 0.0);
    handle_update(app, Update::Meet(MeetState::sample()), 0.0);
    check_age(app, Some(std::time::Duration::from_secs(2)), 0.0);
    obs_connected(app);
}

fn fixture(app: &mut App) {
    app.make_fixture();
    app.log_clock = LogClock::Fixed("12:43");
}

fn run(app: &mut App, cmd: Command) {
    dispatch(app, Event::Command(cmd), 0.0);
}

/// The start state on a tab, with the dev pack active and the log clock pinned.
fn no_lift(a: &mut App) {
    use sd_model::{Cards, RefCall, RefPos, Verdict};
    fixture(a);
    let mut m = MeetState { clock: None, ..MeetState::sample() };
    let card = |red, blue, yellow| Cards { red, blue, yellow };
    let calls = [
        RefCall { pos: RefPos::Left, good: false, cards: card(true, false, false) },
        RefCall { pos: RefPos::Head, good: true, cards: Cards::default() },
        RefCall { pos: RefPos::Right, good: false, cards: card(true, true, false) },
    ];
    m.lights = Some([Verdict::Bad, Verdict::Good, Verdict::Bad]);
    m.calls = Some(calls);
    m.lifters[0].attempts.squat[1].result = Some(Verdict::Bad);
    m.lifters[0].attempts.squat[1].calls = Some(calls);
    crate::dispatch::meet_changed(a, m, 0.0);
}

fn tab(app: &mut App, tab: Tab) {
    app.log_clock = LogClock::Fixed("12:43");
    crate::pack::dev_for_scene(app);
    app.tab = tab;
}

/// A typed meet ID and password, then Connect's first answer from LiftingCast.
fn typed_and_connecting(app: &mut App) {
    tab(app, Tab::Setup);
    app.lc.meet_id.replace_text("demo-meet-2026");
    app.lc.password.replace_text("not-the-real-one");
    handle_update(app, Update::Status(Status::Connecting), 0.0);
}

/// The recorded meet the crate's tests play (lifter names invented in it). Headless scenes only:
/// they read it in place, where the app reads a recording on a worker thread.
const RECORDING: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../crates/sd-liftingcast/tests/fixtures/tx-collegiate-state-2026-11-21-15min.jsonl");

/// The recording playing at x2, its state at `at` seconds in (or the first moment after it with
/// a lifter's clock running), frozen there for a stable snapshot. Every update on the way goes
/// through `lc::handle_update`, so the log reads as it would have.
fn recorded(app: &mut App, at: u64) {
    let Ok(player) = sd_liftingcast::playback::open(RECORDING, None, 1e-9) else {
        app.say("The recording could not be read.");
        return;
    };
    app.lc.rec.path = Some(RECORDING.into());
    app.lc.rec.speed = 2.0;
    // Each batch keeps its recording second, so the pace reads as it would have.
    let mut batches = vec![(0, player.drain())];
    let mut t = 0;
    while t < 890 {
        t += 1;
        player.jump_to(std::time::Duration::from_secs(t));
        let more = player.drain();
        let clock = more.iter().rev().find_map(|u| if let Update::Meet(m) = u { Some(m.clock.is_some()) } else { None });
        batches.push((t, more));
        if t >= at && clock == Some(true) {
            break;
        }
    }
    crate::lc_play::begin(app, player, 0.0);
    for (t, updates) in batches {
        for u in updates {
            handle_update(app, u, t as f64);
        }
    }
}

/// Meet setup with a real meet's log shown, a key typed and "Send to Attempt live" as given.
fn attempt_live(a: &mut App, on: bool, state: Option<sd_attempt::live::State>) {
    tab(a, Tab::Setup);
    crate::timings::shown_log(a, "mdemo0000001", false);
    a.timings.video = rune::TextEdit::new("dQw4w9WgXcQ");
    a.live.key = rune::TextEdit::new(format!("ltk_{}", "0".repeat(43)));
    a.live.on = on;
    a.live.status = state.map(|state| sd_attempt::live::Status { state, sent: 212, through_seq: 214, unknown: 3, stored: 70, unchanged: 0, skipped: 0 });
}

/// A named state: its `--scene` name and how it changes the initial state.
type Scene = (&'static str, fn(&mut App));

pub const SCENES: &[Scene] = &[
    ("default", |a| a.make_fixture()),
    ("auto-off", |a| {
        fixture(a);
        run(a, Command::SetAuto(false));
    }),
    ("graphics-hidden", |a| {
        fixture(a);
        run(a, Command::ToggleGraphics);
    }),
    ("replay", |a| {
        fixture(a);
        run(a, Command::Replay);
        // The simulated OBS saves the clip and the replay goes on air.
        let len = crate::effects::replay_on_screen_s(&a.engine.rules);
        if let Some(answer) = a.out.obs.answer(0.0, len) {
            dispatch(a, answer, 0.0);
        }
    }),
    ("break", |a| {
        // Back shortly on air, no timer yet: the Timer section offers one.
        fixture(a);
        run(a, Command::PickScene(DeskScene::Break));
    }),
    ("break-timer", |a| {
        fixture(a);
        run(a, Command::PickScene(DeskScene::Break));
        run(a, Command::SetTimer { seconds: 600 });
        // The prototype's break state is two seconds in.
        a.engine.desk.timer_left = Some(598);
    }),
    ("starting-timer", |a| {
        fixture(a);
        run(a, Command::PickScene(DeskScene::Starting));
        run(a, Command::SetTimer { seconds: 15 * 60 });
        a.engine.desk.timer_left = Some(14 * 60 + 21);
    }),
    ("coming-up", |a| {
        // Coming up picked by hand: no timer, Auto paused for the scene.
        fixture(a);
        run(a, Command::PickScene(DeskScene::ComingUp));
    }),
    ("panic", |a| {
        fixture(a);
        run(a, Command::Panic);
    }),
    ("panic-confirm", |a| {
        fixture(a);
        run(a, Command::Panic);
        run(a, Command::ReturnToLive);
    }),
    ("nodata", |a| {
        fixture(a);
        a.status.liftingcast = Link::Down;
        a.status.stale_secs = Some(24);
        dispatch(a, Event::DataLost, 0.0);
    }),
    ("obsdown", |a| {
        fixture(a);
        a.status.obs = Link::Down;
        a.status.stream = Link::Down;
        a.status.stream_secs = None;
        a.status.replay_buffer = Link::Unknown;
        a.status.replay_secs = None;
        a.engine.desk.auto = false;
        a.say("OBS is not running. Waiting to reconnect.");
    }),
    ("no-meet", |a| {
        // The state the app opens in: no meet, no OBS session, the demo off.
        tab(a, Tab::Live);
    }),
    ("tab-setup", |a| tab(a, Tab::Setup)),
    ("tab-setup-demo-on", |a| {
        // "Run a demo meet" switched on: the simulator's first lifter is called.
        tab(a, Tab::Setup);
        crate::dispatch::start_demo(a, 0.0);
    }),
    ("tab-setup-autotest", |a| {
        // "Run the Auto test" switched on: the first lifter of flight A is called.
        tab(a, Tab::Setup);
        crate::autotest::start(a, 0.0);
    }),
    ("live-autotest", |a| {
        // The Live desk two minutes into the Auto test: the Skip button and the checklist.
        tab(a, Tab::Live);
        crate::autotest::start(a, 0.0);
        for t in 0..120 {
            crate::dispatch::advance_sim(a, f64::from(t));
        }
    }),
    ("tab-setup-nopack", |a| {
        // The start choice found no pack: nothing installed and no dev copy.
        a.log_clock = LogClock::Fixed("12:43");
        a.packs.chosen = true;
        a.tab = Tab::Setup;
    }),
    ("tab-setup-importing", |a| {
        tab(a, Tab::Setup);
        a.packs.upload = Upload::Importing("spring-open-2027-theme.zip".into());
    }),
    ("tab-setup-uploaded", |a| {
        // A zip just loaded (as `pack::finish` leaves it): the confirmation line, the log line.
        tab(a, Tab::Setup);
        a.say("Theme pack Demo meet loaded.");
        a.packs.loaded_note = Some("Loaded stream-desk-demo-theme.zip at 12:43.".into());
    }),
    ("tab-setup-rejected", |a| {
        // A zip that failed its check, with sd-theme's own wording; the active pack stays, and
        // OBS still has to be set up with the pack loaded before it.
        tab(a, Tab::Setup);
        let error = |t: &str| sd_theme::Finding { level: sd_theme::Level::Error, text: t.into() };
        a.packs.upload = Upload::Rejected {
            zip: "spring-open-2027-theme.zip".into(),
            errors: vec![
                error("The overlay file \"overlay/index.html\" is missing."),
                error("The safe slate is 1280 x 720 but the pack is 1920 x 1080."),
            ],
        };
        a.packs.obs_slate_stale = true;
    }),
    ("tab-setup-connected", |a| {
        typed_and_connecting(a);
        let platform = |id: &str, name: &str| PlatformInfo { id: id.into(), name: name.into() };
        handle_update(a, Update::Platforms(vec![platform("p2", "Platform 2"), platform("p1", "Platform 1")]), 0.0);
        handle_update(a, Update::Status(Status::Live), 0.0);
        handle_update(a, Update::Meet(MeetState::sample()), 0.0);
        check_age(a, Some(std::time::Duration::from_secs(2)), 0.0);
    }),
    ("tab-setup-authfailed", |a| {
        typed_and_connecting(a);
        handle_update(a, Update::Status(Status::AuthFailed), 0.0);
    }),
    ("tab-setup-notpublic", |a| {
        // Connect on a meet that has no public copy: the password disclosure opens by itself.
        tab(a, Tab::Setup);
        a.lc.meet_id.replace_text("mdemo0000001");
        handle_update(a, Update::Status(Status::Connecting), 0.0);
        handle_update(a, Update::Status(Status::NotPublic), 0.0);
    }),
    ("tab-setup-meets-list", |a| {
        // "Show today's meets" answered (invented meets), nothing typed in the filter yet.
        tab(a, Tab::Setup);
        let today = sd_liftingcast::meets::today_utc_days();
        let meet = |id: &str, name: &str, days: i64| {
            let (y, m, d) = sd_liftingcast::meets::civil_from_days(days);
            sd_liftingcast::PublicMeet { id: id.into(), name: name.into(), date: format!("{m:02}/{d:02}/{y}"), date_format: "MM/DD/YYYY".into() }
        };
        let list = vec![
            meet("mdemo0000001", "Demo meet", today),
            meet("mspring27open", "Spring Open Powerlifting", today),
            meet("mrivercity001", "River City Raw Championships", today + 1),
            meet("mnovice2026aa", "Novice Push Pull", today - 1),
        ];
        crate::lc_meets::loaded(a, Ok(list), today);
    }),
    ("tab-setup-recording", |a| {
        // "Play a recorded meet" playing the crate's recording at x2.
        tab(a, Tab::Setup);
        recorded(a, 0);
    }),
    ("live-recorded", |a| {
        // The Live desk mid-way through the recording at x2, a lifter's clock running.
        tab(a, Tab::Live);
        recorded(a, 420);
    }),
    ("tab-setup-saved", |a| {
        // A meet whose password is saved (flags only: headless runs never touch the store).
        tab(a, Tab::Setup);
        a.lc.meet_id.replace_text("demo-meet-2026");
        a.lc.password.replace_text("not-the-real-one");
        a.persist.lc_saved = Some("demo-meet-2026".into());
    }),
    // "Live timings for Attempt" (flags only: no log is read or written, nothing is sent; the key
    // is invented and shows masked).
    ("tab-setup-attempt-off", |a| attempt_live(a, false, None)),
    ("tab-setup-attempt-sending", |a| attempt_live(a, true, Some(sd_attempt::live::State::UpToDate))),
    ("tab-setup-attempt-stopped", |a| attempt_live(a, true, Some(sd_attempt::live::State::KeyRefused { status: 401 }))),
    ("tab-setup-attempt-dryrun", |a| {
        attempt_live(a, false, None);
        a.live.dry = Some((Link::Ok, "Dry run: Attempt accepted 212 events, 3 not recognised.".into()));
    }),
    ("tab-setup-attempt-rehearsal", |a| {
        tab(a, Tab::Setup);
        crate::timings::shown_log(a, "mdemo0000001", true);
    }),
    ("tab-automation", |a| tab(a, Tab::Automation)),
    ("tab-obs", |a| tab(a, Tab::Obs)),
    ("tab-obs-per-lift", |a| {
        // "Per lift" On: bench and deadlift look further back than squat.
        tab(a, Tab::Obs);
        let r = &mut a.engine.rules;
        (r.replay_back_squat_s, r.replay_back_bench_s, r.replay_back_dead_s) = (Some(14), Some(12), Some(20));
    }),
    ("tab-setup-import", |a| {
        // "Import settings" read a file from another laptop: what would change, then Confirm.
        tab(a, Tab::Setup);
        let mut s = crate::persist::snapshot(a);
        s.hotkeys.insert("replay".into(), "F5".into());
        s.theme_id = Some("stream-desk-demo".into());
        s.rules.replay_back_dead_s = Some(20);
        crate::settings_io::review(a, "Stream Desk settings 2026-11-21.json".into(), s, None);
    }),
    ("tab-obs-saved", |a| {
        tab(a, Tab::Obs);
        a.obs_form.password.replace_text("not-the-real-one");
        a.persist.obs_saved = true;
    }),
    ("tab-obs-connected", |a| {
        tab(a, Tab::Obs);
        obs_connected(a);
        obs::handle_update(
            a,
            sd_obs::Update::SetupDone(sd_obs::SetupReport {
                created_scenes: vec!["SD Replay".into(), "SD Safe".into()],
                existing_scenes: vec!["SD Live".into()],
                created_sources: vec!["SD Replay Clip".into(), "SD Safe Slate".into()],
                existing_sources: vec!["SD Overlay".into()],
                canvas: (1920, 1080),
                repaired_scenes: vec!["SD Live".into()],
                added_items: Vec::new(),
                notes: Vec::new(),
                ..sd_obs::SetupReport::default()
            }),
            0.0,
        );
    }),
    ("tab-obs-clean-ready", |a| {
        // Setup created the clean replay recorder; the crate then reports it ready.
        tab(a, Tab::Obs);
        obs_connected(a);
        obs::handle_update(
            a,
            sd_obs::Update::SetupDone(sd_obs::SetupReport {
                created_scenes: vec!["SD Camera".into()],
                existing_scenes: vec!["SD Live".into(), "SD Replay".into(), "SD Safe".into()],
                existing_sources: vec!["SD Overlay".into(), "SD Replay Clip".into(), "SD Safe Slate".into()],
                canvas: (1920, 1080),
                created_filters: vec!["SD Clean Replay on SD Camera".into()],
                muted_sources: vec!["SD Replay Clip".into()],
                ..sd_obs::SetupReport::default()
            }),
            0.0,
        );
        obs::handle_update(a, sd_obs::Update::CleanReplay(sd_obs::CleanReplay::Ready), 0.0);
    }),
    ("tab-obs-buffer-short", |a| {
        // As `tab-obs-clean-ready`, then "Starts" moved to 20 s while connected: OBS's 30 s buffer
        // is shorter than the 32 s this needs.
        tab(a, Tab::Obs);
        obs_connected(a);
        let report = sd_obs::SetupReport {
            existing_scenes: vec!["SD Live".into(), "SD Replay".into(), "SD Safe".into(), "SD Camera".into()],
            existing_sources: vec!["SD Overlay".into(), "SD Replay Clip".into(), "SD Safe Slate".into()],
            canvas: (1920, 1080),
            existing_filters: vec!["SD Clean Replay on SD Camera".into()],
            ..sd_obs::SetupReport::default()
        };
        obs::handle_update(a, sd_obs::Update::SetupDone(report), 0.0);
        obs::handle_update(a, sd_obs::Update::CleanReplay(sd_obs::CleanReplay::Ready), 0.0);
        a.engine.rules.replay_back_s = 20;
    }),
    ("tab-obs-wipe", |a| {
        // Connected, the clean recorder ready, and a pack that declares a wipe (in memory only).
        tab(a, Tab::Obs);
        obs_connected(a);
        obs::handle_update(a, sd_obs::Update::CleanReplay(sd_obs::CleanReplay::Ready), 0.0);
        a.packs.active = Some(pack_with(Some(sd_theme::Wipe { cover_ms: 450, reveal_ms: 450, max_hold_ms: 3000 })));
    }),
    ("tab-obs-no-wipe", |a| {
        tab(a, Tab::Obs);
        obs_connected(a);
        obs::handle_update(a, sd_obs::Update::CleanReplay(sd_obs::CleanReplay::Ready), 0.0);
        a.packs.active = Some(pack_with(None));
    }),
    ("tab-obs-clips", |a| {
        // "Keep every lift" with the clean recorder ready, a library chosen, clips saved so far
        // and recording a local copy (the counts are set directly: nothing is written).
        tab(a, Tab::Obs);
        obs_connected(a);
        obs::handle_update(a, sd_obs::Update::CleanReplay(sd_obs::CleanReplay::Ready), 0.0);
        let health = sd_obs::Health { disk_free_mb: Some(48_000.0), recording: Some(true), ..sd_obs::Health::default() };
        obs::handle_update(a, sd_obs::Update::Health(health), 0.0);
        a.clips.keep_every = true;
        a.clips.library = "C:\\Users\\Operator\\Videos\\Stream Desk clips".into();
        a.clips.saved = 37;
        a.recording.local = true;
    }),
    ("tab-obs-clean-missing", |a| {
        tab(a, Tab::Obs);
        obs_connected(a);
        obs::handle_update(a, sd_obs::Update::CleanReplay(sd_obs::CleanReplay::PluginMissing), 0.0);
    }),
    ("tab-obs-clean-failed", |a| {
        tab(a, Tab::Obs);
        obs_connected(a);
        obs::handle_update(a, sd_obs::Update::CleanReplay(sd_obs::CleanReplay::Ready), 0.0);
        let why = "Source Record did not report the saved clip within 3 seconds";
        obs::handle_update(a, sd_obs::Update::CleanReplay(sd_obs::CleanReplay::Failed(why.into())), 0.0);
    }),
    ("tab-obs-authfailed", |a| {
        tab(a, Tab::Obs);
        a.obs_form.password.replace_text("not-the-real-one");
        obs::begin(a, Sink::recorder(), "127.0.0.1:4455".into());
        obs::handle_update(a, sd_obs::Update::Status(sd_obs::Status::AuthFailed), 0.0);
    }),
    ("obs-real-live", |a| {
        // The Live desk with a real-OBS session (on a recorder) and a stand-in program frame.
        fixture(a);
        obs_connected(a);
        a.obs_conn.frame = standin_frame();
    }),
    ("audio-good", |a| {
        fixture(a);
        obs_connected(a);
        a.obs_conn.frame = standin_frame();
        audio_good(a);
    }),
    ("audio-silent", |a| {
        // Nothing above -50 dB for 12 s: amber, the seconds counting.
        fixture(a);
        obs_connected(a);
        a.obs_conn.frame = standin_frame();
        for i in 0..=48 {
            audio(a, &[("Desktop Audio", -80.0, false), ("Mic/Aux", -66.0, false)], f64::from(i) * 0.25);
        }
    }),
    ("audio-clipping", |a| {
        fixture(a);
        obs_connected(a);
        a.obs_conn.frame = standin_frame();
        for i in 0..3 {
            audio(a, &[("Desktop Audio", -24.0, false), ("Mic/Aux", -0.4, false)], f64::from(i) * 0.25);
        }
    }),
    ("audio-stream-muted", |a| {
        // Mute stream on: every input muted, as OBS reports back.
        fixture(a);
        obs_connected(a);
        a.obs_conn.frame = standin_frame();
        audio_good(a);
        crate::audio::set_stream_mute(a, true, 0.25);
        audio(a, &[("Desktop Audio", -100.0, true), ("Mic/Aux", -100.0, true), ("SD Overlay", -100.0, true), ("SD Replay Clip", -100.0, true)], 0.5);
    }),
    ("audio-hand-muted", |a| {
        // Mic/Aux muted with its own toggle on the Controls dock.
        fixture(a);
        obs_connected(a);
        a.obs_conn.frame = standin_frame();
        audio_good(a);
        crate::audio::toggle_input_mute(a, "Mic/Aux", 0.25);
        audio(a, &[("Desktop Audio", -24.0, false), ("Mic/Aux", -100.0, true), ("SD Overlay", -100.0, false), ("SD Replay Clip", -100.0, true)], 0.5);
    }),
    ("audio-many", |a| {
        // Five inputs with sound: three rows on the dock, the rest on the OBS tab.
        fixture(a);
        obs_connected(a);
        a.obs_conn.frame = standin_frame();
        audio(
            a,
            &[("ATEM Mini (Video Capture Device)", -30.0, false), ("Desktop Audio", -24.0, false), ("Mic/Aux", -14.0, false), ("Music", -40.0, false), ("Room Mic", -35.0, false), ("SD Overlay", -100.0, false)],
            0.0,
        );
    }),
    ("audio-not-connected", |a| {
        // OBS went away: the Audio section's controls are disabled.
        fixture(a);
        obs_connected(a);
        audio_good(a);
        obs::handle_update(a, sd_obs::Update::Status(sd_obs::Status::Reconnecting), 0.5);
    }),
    ("live-start-blocked", |a| {
        // Not live yet, OBS has no stream destination: Start stream pressed once.
        fixture(a);
        obs_connected(a);
        a.obs_conn.frame = standin_frame();
        obs::handle_update(a, sd_obs::Update::Stream { live: false, secs: None }, 0.0);
        health(a, (1920, 1080), false, 512_000.0, true);
        audio_good(a);
        a.out.clients_seen = Some(1);
        obs::stream_pressed(a);
    }),
    ("tab-obs-audio", |a| {
        tab(a, Tab::Obs);
        obs_connected(a);
        obs::handle_update(a, sd_obs::Update::CleanReplay(sd_obs::CleanReplay::Ready), 0.0);
        audio(a, &[("Desktop Audio", -24.0, false), ("Mic/Aux", -5.0, false), ("SD Overlay", -100.0, false), ("SD Replay Clip", -100.0, true)], 0.0);
    }),
    ("tab-setup-ready", |a| {
        // Every ready-check line green. The dev pack's web fonts and placeholder sponsors are set
        // aside here.
        setup_connected(a);
        if let Some(p) = &mut a.packs.active {
            p.report.findings.retain(|f| !f.text.contains("fonts from the internet"));
            for s in &mut p.manifest.sponsors {
                s.placeholder = false;
            }
        }
        obs::handle_update(a, sd_obs::Update::Stream { live: false, secs: None }, 0.0);
        obs::handle_update(a, sd_obs::Update::CleanReplay(sd_obs::CleanReplay::Ready), 0.0);
        health(a, (1920, 1080), true, 512_000.0, true);
        audio_good(a);
        a.out.clients_seen = Some(1);
        crate::deck_link::refresh_light(a, Some(1));
    }),
    ("tab-setup-ready-mixed", |a| {
        // Some green, some amber, some red: the demo meet, a 720p canvas, no destination, little
        // disk, not recording, the mic muted, no overlay page and no Stream Deck.
        tab(a, Tab::Setup);
        crate::dispatch::start_demo(a, 0.0);
        obs_connected(a);
        obs::handle_update(a, sd_obs::Update::Stream { live: false, secs: None }, 0.0);
        obs::handle_update(a, sd_obs::Update::CleanReplay(sd_obs::CleanReplay::PluginMissing), 0.0);
        health(a, (1280, 720), false, 6_500.0, false);
        audio(a, &[("Desktop Audio", -24.0, false), ("Mic/Aux", -14.0, false)], 0.0);
        audio(a, &[("Desktop Audio", -24.0, false), ("Mic/Aux", -100.0, true)], 0.25);
        a.out.clients_seen = Some(0);
    }),
    ("tab-setup-commentary", |a| {
        // The commentator page On (a fake listener: nothing is bound) with two viewers, and the
        // sponsor names edited: one placeholder kept, one renamed, one added.
        tab(a, Tab::Setup);
        a.commentary.listener = crate::commentary::Commentary::fake(vec![std::net::Ipv4Addr::new(192, 168, 1, 20)], 2);
        crate::commentary::set(a, true);
        crate::commentary::poll(a, 0.0);
        crate::sponsors::sync(a);
        if let Some(r) = a.sponsors.rows.get_mut(1) {
            r.replace_text("Texas Barbell Co.");
        }
        crate::sponsors::add_row(a);
        if let Some(r) = a.sponsors.rows.last_mut() {
            r.replace_text("Houston Strength Club");
        }
        crate::sponsors::edited(a);
    }),
    ("tab-setup-sponsor-logos", |a| {
        // Sponsor logos: the first row's set, the second's set but with no transparent pixel (its
        // warning under the rows), the third without one. Only names are set: no file is read.
        tab(a, Tab::Setup);
        a.sponsors.dir = Some(std::path::PathBuf::from("sponsor-logos"));
        crate::sponsors::sync(a);
        let (clear, solid) = ("3fa9c1".repeat(10) + "3fa9.png", "b07c2e".repeat(10) + "b07c.png");
        a.sponsors.known.extend([clear.clone(), solid.clone()]);
        a.sponsors.opaque.insert(solid.clone());
        a.sponsors.logos = vec![Some(clear), Some(solid), None];
        if let Some(r) = a.sponsors.rows.get_mut(1) {
            r.replace_text("Texas Barbell Co.");
        }
        crate::sponsors::edited(a);
    }),
    ("tab-setup-commentary-busy", |a| {
        // The commentator page On, but its port is taken by another program.
        tab(a, Tab::Setup);
        a.commentary.listener = crate::commentary::Listener::Fake { starts: 0, stops: 0, port_in_use: true, addresses: Vec::new(), clients: 0 };
        crate::commentary::set(a, true);
        crate::commentary::poll(a, 0.0);
    }),
    ("tab-streamdeck", |a| {
        // The fixture desk: Auto on and Live on air, so the keys show both. No deck client.
        fixture(a);
        tab(a, Tab::StreamDeck);
        crate::deck_link::refresh_light(a, Some(0));
    }),
    ("tab-streamdeck-connected", |a| {
        // The plugin connected, and a first Panic press from the deck waiting for the second.
        fixture(a);
        tab(a, Tab::StreamDeck);
        crate::deck_link::refresh_light(a, Some(1));
        crate::deck_link::handle_deck(a, 1, r#"{"t":"cmd","id":"k1","cmd":"panic"}"#, 0, 0.0);
    }),
    // The Lifters tab on an invented meet (`scenes_lifters.rs`): a suggestion with a state that
    // does not match and an old last meet, a check between two candidates, a reviewed lifter
    // whose openers do not fit the record, the lookup's confirmation, a roster with no saved
    // lookup, and no roster at all.
    ("tab-lifters", |a| crate::scenes_lifters::lifters_tab(a, "l02")),
    ("tab-lifters-check", |a| crate::scenes_lifters::lifters_tab(a, "l03")),
    ("tab-lifters-misfit", |a| crate::scenes_lifters::lifters_tab(a, "l09")),
    ("tab-lifters-confirm", |a| {
        crate::scenes_lifters::lifters_tab(a, "l01");
        crate::lifters::ask(a);
    }),
    ("tab-lifters-no-lookup", |a| {
        crate::scenes_lifters::connected(a, false);
        a.tab = Tab::Lifters;
    }),
    ("tab-lifters-no-roster", |a| tab(a, Tab::Lifters)),
    // The confidence model: a high lifter, a low one ruled out by an age division, the
    // registration list (a lifter confirmed by birth date, one ruled out by it, the preview),
    // and a rehearsal left running when the stream went live.
    ("tab-lifters-high", |a| crate::scenes_lifters::lifters_tab(a, "l07")),
    ("tab-lifters-age", crate::scenes_lifters::teen_division),
    ("tab-lifters-registration", |a| crate::scenes_lifters::registration(a, "l07")),
    ("tab-lifters-registration-ruled-out", |a| crate::scenes_lifters::registration(a, "l02")),
    ("tab-lifters-registration-preview", crate::scenes_lifters::registration_preview),
    ("rehearsal-live", crate::scenes_lifters::rehearsal_live),
    // The Live desk with a verified lifter on the platform: the Now dock's history line.
    ("now-history", |a| {
        crate::scenes_lifters::connected(a, true);
        a.tab = Tab::Live;
    }),
    // Meet setup with "Rehearse with this meet's roster" available, and a rehearsal running.
    ("tab-setup-rehearsal", |a| {
        crate::scenes_lifters::connected(a, true);
        a.tab = Tab::Setup;
    }),
    ("rehearsal", |a| {
        crate::scenes_lifters::connected(a, true);
        crate::rehearsal::start(a, 0.0);
        a.tab = Tab::Live;
    }),
    // A split no-lift with cards on the Now dock (the lights held): two chips on one referee.
    ("now-no-lift", no_lift),
    // A rehearsal in "Step by hand", a split no-lift staged by hand.
    ("rehearsal-hand", |a| {
        crate::scenes_lifters::connected(a, true);
        crate::rehearsal::start(a, 0.0);
        a.tab = Tab::Live;
        crate::hand::set_hand(a, true, 0.0);
        crate::hand::toggle_light(a, 0);
        crate::hand::toggle_card(a, 0, sd_model::Card::Blue);
        crate::hand::scenario(a, "split", 0.0);
    }),
    ("tab-hotkeys", |a| tab(a, Tab::Hotkeys)),
    ("tab-hotkeys-capture", |a| {
        // Change pressed on Live: the row waits for a key.
        tab(a, Tab::Hotkeys);
        crate::hotkeys::start_capture(a, Action::Live);
    }),
    ("tab-hotkeys-conflict", |a| {
        // Change on Live, then R, which Replay has: the row offers Swap.
        tab(a, Tab::Hotkeys);
        crate::hotkeys::start_capture(a, Action::Live);
        crate::hotkeys::take(a, Some(Hk::Letter(b'R')), false);
    }),
];
