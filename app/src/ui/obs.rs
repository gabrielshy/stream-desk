//! The OBS tab (`design/prototype/ObsProposed.dc.html`), driven by the OBS session (`obs.rs`),
//! in three columns side by side from 1280 px wide:
//! - Connection and Scenes: address and password, Connect or Disconnect, Test connection, the
//!   camera picker (filled from OBS's inputs), "Set up OBS for me" and its report, and the four
//!   scenes' state (SD Camera's from the clean replay status).
//! - Replay: the picture, where the replay starts (seconds before the lights), how long it is,
//!   the speed, the buffer length, the wipe in and the way back (`rules.replay_*`,
//!   `ObsForm::replay_wipe`, `ObsForm::back_to_live`), what
//!   that adds up to on screen, then the clean recorder's and the built-in
//!   Replay Buffer's state (`obs_clean.rs`), then "Lift clips" and the clip library (`clips.rs`)
//!   ("Record a local copy while streaming", `obs_record.rs`, sits in column 1 under Connection).
//! - Panic: Mute on Panic first, the safe slate's state and its preview; under it Audio: every
//!   OBS audio input with its own meter, its mute state and a Watch box (`audio.rs`).
//!
//! Columns 2 and 3 fit a 1440x900 window without scrolling (column 3 at 1280x720 too with up to
//! four audio inputs); column 1 scrolls inside itself if the setup report is long.

use rune::{Cursor, El, FileDialogOptions, Shape, SurfaceFit, Tx, col, el, row};
use sd_model::{Lift, Link, ObsScene};
use sd_obs::CleanReplay;

use crate::obs::{self, MUTE_NONE, SetupState};
use crate::obs_clean;
use crate::state::App;
use crate::theme::{self, BORDER, DIM, GREEN, MONITOR, RED_TEXT, RULE, TEXT, WELL};
use crate::ui::widgets::{
    Choice, FORM_PAD, form_button, form_panel, form_row, form_row_blank, form_section, label, level_meter, password_row, picker, picker_tx, section_strip,
    segmented_fill, status_line, stepper, text_field,
};

const NEEDS_CONNECTION: &str = "Needs a connection to OBS.";
/// The label column: 132 px in Connection and Scenes and in Replay status, 112 px elsewhere.
const LABEL_W: f32 = 132.0;
const LABEL_W_NARROW: f32 = 112.0;

fn connect_pressed(app: &mut App, tx: &mut Tx) {
    if app.out.real.is_some() {
        obs::disconnect(app, tx.clock());
    } else {
        obs::connect(app);
    }
}

fn test_pressed(app: &mut App, tx: &mut Tx) {
    obs::test_connection(app, tx.clock());
}

fn setup_pressed(app: &mut App, tx: &mut Tx) {
    crate::obs_replay::setup_pressed(app, tx.clock());
}

fn check_pressed(app: &mut App, _: &mut Tx) {
    if app.obs_conn.connected()
        && let Some(real) = &mut app.out.real
    {
        real.sink.send(sd_obs::Cmd::TestConnection);
    }
}

// ---------------------------------------------------------------- column 1: connection and scenes

fn connection(app: &App) -> El {
    let f = &app.obs_form;
    let running = app.out.real.is_some();
    let (link, line) = app.obs_conn.status_line();
    let connect = form_button("obs-connect", if running { "Disconnect" } else { "Connect" }, !running, Some(connect_pressed));
    let test = if running { form_button("obs-test", "Test connection", false, Some(test_pressed)) } else { form_button("obs-test", "Test connection", false, None).description("Connect first.") };
    form_section("obs-connection")
        .pb(28.0)
        .child(form_row("OBS address", LABEL_W, text_field("obs-address", "OBS address", &f.address, "ws://127.0.0.1:4455", false, |a| &mut a.obs_form.address), true))
        .child(form_row(
            "WebSocket password",
            LABEL_W,
            password_row(
                text_field("obs-password", "WebSocket password", &f.password, "", true, |a| &mut a.obs_form.password),
                app.persist.obs_saved.then_some(("obs-forget-password", |a: &mut App, _: &mut Tx| crate::persist::forget_obs(a))),
            ),
            true,
        ))
        .child(
            form_row_blank(LABEL_W, label("In OBS: Tools, WebSocket Server Settings, Show Connect Info. Needs OBS 28 or later.", theme::sans(12.0, 400.0), DIM).wrap())
                .pt(0.0)
                .pb(4.0),
        )
        .child(form_row_blank(LABEL_W, row().gap(12.0).center_y().flex_wrap().child(connect).child(test).child(status_line("obs-status", link, &line).shrink())).pt(8.0))
        .child(local_copy_row(app))
}

/// "Record a local copy while streaming" (`obs_record.rs`): here, so the Replay column still fits.
fn local_copy_row(app: &App) -> El {
    let local = [Choice { name: "Off", selected: !app.recording.local, on_bg: TEXT }, Choice { name: "On", selected: app.recording.local, on_bg: TEXT }];
    let note = if app.recording.local { "Starts and stops OBS recording with the stream." } else { "Start stream does not record." };
    let control = col()
        .gap(4.0)
        .child(segmented_fill("record-local", "Record a local copy while streaming", &local, crate::obs_record::pick).max_w(240.0))
        .child(label(note, theme::sans(12.0, 400.0), DIM).wrap());
    form_row("Local copy", LABEL_W, control, true).pt(16.0)
}

/// OBS's inputs for a picker, without Stream Desk's own "SD " sources.
fn input_options(app: &App) -> Vec<(String, String)> {
    app.obs_conn.inputs.iter().filter(|n| !n.starts_with("SD ")).map(|n| (n.clone(), n.clone())).collect()
}

/// A scene's state: from the setup report, and "On air" when it is OBS's program scene.
fn scene_state(app: &App, s: ObsScene) -> (&'static str, rune::Color) {
    let c = &app.obs_conn;
    if !c.connected() {
        return ("Not connected", DIM);
    }
    if c.program.as_deref() == Some(s.name()) {
        return ("On air", RED_TEXT);
    }
    match &c.setup {
        SetupState::Done(r) if r.created_scenes.iter().any(|n| n == s.name()) => ("Created", GREEN),
        SetupState::Done(r) if r.existing_scenes.iter().any(|n| n == s.name()) => ("Found", GREEN),
        SetupState::Done(_) => ("Missing", RED_TEXT),
        _ => ("Not checked", DIM),
    }
}

/// SD Camera's state, from the clean replay status: the recorder is ready, the plugin is
/// missing, or it is not set up.
fn camera_scene_state(app: &App) -> (&'static str, rune::Color) {
    let c = &app.obs_conn;
    if !c.connected() {
        return ("Not connected", DIM);
    }
    match c.clean {
        Some(CleanReplay::Ready) => ("Ready", GREEN),
        Some(CleanReplay::PluginMissing) => ("Needs the Source Record plugin", DIM),
        _ => ("Not set up", DIM),
    }
}

/// What "Set up OBS for me" did, or why it failed.
fn setup_result(app: &App) -> Option<El> {
    let list = |v: &[String]| if v.is_empty() { "none".to_string() } else { v.join(", ") };
    let lines: Vec<(Link, String)> = match &app.obs_conn.setup {
        SetupState::Idle => return None,
        SetupState::Running => vec![(Link::Warn, "Setting up OBS".into())],
        SetupState::Failed(why) => vec![(Link::Down, format!("Set up failed: {why}"))],
        SetupState::Done(r) => {
            let mut v = vec![(Link::Ok, format!("Created: {}. Already there: {}.", list(&r.created_scenes), list(&r.existing_scenes)))];
            if !r.created_sources.is_empty() || !r.existing_sources.is_empty() {
                v.push((Link::Ok, format!("Sources created: {}. Already there: {}.", list(&r.created_sources), list(&r.existing_sources))));
            }
            if !r.repaired_scenes.is_empty() {
                v.push((Link::Ok, format!("Laid out again for the {}x{} canvas: {}.", r.canvas.0, r.canvas.1, list(&r.repaired_scenes))));
            }
            if !r.added_items.is_empty() {
                v.push((Link::Ok, format!("Added what was missing: {}.", list(&r.added_items))));
            }
            v.extend(crate::obs_clean::setup_lines(r).into_iter().map(|l| (Link::Ok, l)));
            v.extend(r.notes.iter().map(|n| (Link::Warn, n.clone())));
            v
        }
    };
    let mut c = col().key("obs-setup-report").gap(6.0);
    for (i, (link, text)) in lines.into_iter().enumerate() {
        c = c.child(status_line(&format!("obs-setup-line-{i}"), link, &text));
    }
    Some(form_row_blank(LABEL_W, c).pb(12.0))
}

fn pick_camera(app: &mut App, id: &str, tx: &mut Tx) {
    obs::pick_camera(app, id, tx.clock());
}

/// One row of the scene list: the scene's name, what it is for, its state.
fn scene_row(name: &str, what: &str, state: &str, color: rune::Color) -> El {
    row()
        .role("listitem")
        .label(format!("{name}: {what}. {state}."))
        .w_full()
        .gap(14.0)
        .child(label(name, theme::mono(14.0, 400.0), TEXT).w(LABEL_W_NARROW).a11y_hidden())
        .child(label(what, theme::sans(14.0, 400.0), DIM).wrap().grow(1.0).shrink().min_w(0.0).a11y_hidden())
        .child(label(state, theme::sans(14.0, 400.0), color).wrap().shrink().max_w(150.0).a11y_hidden())
}

fn scenes(app: &App) -> El {
    let what = |s: ObsScene| match s {
        ObsScene::Live => "Camera with the overlay on top",
        ObsScene::Replay => "Clip and live camera in the pack's replay windows",
        ObsScene::Safe => "The safe slate only",
    };
    let mut list = col().key("obs-scenes").role("list").label("Stream Desk scenes in OBS").w_full().px(FORM_PAD).pt(12.0).gap(8.0).border_sides([1.0, 0.0, 0.0, 0.0], RULE);
    for s in [ObsScene::Live, ObsScene::Replay, ObsScene::Safe] {
        let (state, color) = scene_state(app, s);
        list = list.child(scene_row(s.name(), what(s), state, color));
    }
    let (state, color) = camera_scene_state(app);
    list = list.child(scene_row("SD Camera", "Camera only, recorded for clean replays", state, color).key("obs-scene-camera"));
    let cameras = input_options(app);
    let camera = app.obs_form.camera.clone();
    let shown = match (&camera, cameras.is_empty()) {
        (Some(c), _) => c.clone(),
        (None, true) => "Listed when OBS is connected".to_string(),
        (None, false) => "Pick the camera feed".to_string(),
    };
    let connected = app.obs_conn.connected();
    let setup = if connected && app.obs_conn.setup != SetupState::Running {
        form_button("obs-setup", "Set up OBS for me", true, Some(setup_pressed))
    } else {
        form_button("obs-setup", "Set up OBS for me", true, None).description(NEEDS_CONNECTION)
    };
    let mut s = form_section("obs-scene-setup")
        .pb(20.0)
        .child(form_row("Camera source", LABEL_W, picker_tx("obs-camera", "Camera source", &shown, &cameras, camera.as_deref().unwrap_or_default(), pick_camera), true))
        .child(
            form_row_blank(LABEL_W, row().gap(12.0).center_y().flex_wrap().child(setup).child(label("Your own scenes are never touched.", theme::sans(12.0, 400.0), DIM)))
                .pt(8.0)
                .pb(12.0),
        );
    if let Some(r) = setup_result(app) {
        s = s.child(r);
    }
    s.child(list)
}

fn connection_column(app: &App) -> El {
    let body = col()
        .w_full()
        .child(section_strip("obs-connection-strip", "Connection"))
        .child(connection(app))
        .child(section_strip("obs-scenes-strip", "Scenes"))
        .child(scenes(app));
    form_panel("obs-left", "Connection and scenes", body, None)
}

// ---------------------------------------------------------------- column 2: replay

fn set_replay_len(app: &mut App, id: &str) {
    if let Ok(s) = id.parse::<u32>() {
        app.engine.rules.replay_len_s = s;
    }
}

/// "Clip length" choices, in seconds of buffer (at least `effects::replay_buffer_s` is used).
const LEN_CHOICES: [u32; 3] = [30, 45, 60];
/// "Starts": seconds of footage before the lights (or the Replay key press).
pub const BACK_RANGE: (u32, u32) = (5, 25);
/// "Length": seconds of footage shown.
pub const SHOW_RANGE: (u32, u32) = (3, 20);
/// The caption under the replay timing.
pub const KEY_CAPTION: &str = "The Replay key uses the same look-back, counted from the moment you press it.";
/// The "Replay wipe" row when the active pack has none.
pub const NO_WIPE: &str = "This theme pack has no wipe";

fn set_replay_back(app: &mut App, s: u32) {
    app.engine.rules.replay_back_s = s;
}

/// "Per lift" is on while any lift has its own look-back.
pub fn per_lift_on(rules: &sd_model::Rules) -> bool {
    rules.replay_back_squat_s.is_some() || rules.replay_back_bench_s.is_some() || rules.replay_back_dead_s.is_some()
}

/// "Per lift" Off | On: On starts each lift at the common "Starts", Off goes back to it.
fn set_per_lift(app: &mut App, i: usize, _: &mut Tx) {
    let r = &mut app.engine.rules;
    if (i == 1) == per_lift_on(r) {
        return;
    }
    let own = (i == 1).then_some(r.replay_back_s);
    (r.replay_back_squat_s, r.replay_back_bench_s, r.replay_back_dead_s) = (own, own, own);
}

fn set_back_squat(app: &mut App, s: u32) {
    app.engine.rules.replay_back_squat_s = Some(s);
}

fn set_back_bench(app: &mut App, s: u32) {
    app.engine.rules.replay_back_bench_s = Some(s);
}

fn set_back_dead(app: &mut App, s: u32) {
    app.engine.rules.replay_back_dead_s = Some(s);
}

/// "Per lift" and, when on, one compact row with a "Starts" stepper for each lift (three rows
/// would not fit the column at 1440x900).
fn per_lift_rows(rules: &sd_model::Rules) -> Vec<El> {
    let on = per_lift_on(rules);
    let choices = [Choice { name: "Off", selected: !on, on_bg: TEXT }, Choice { name: "On", selected: on, on_bg: TEXT }];
    let mut rows = vec![form_row("Per lift", LABEL_W_NARROW, segmented_fill("replay-per-lift", "Replay starts per lift", &choices, set_per_lift), true)];
    if on {
        let sets: [fn(&mut App, u32); 3] = [set_back_squat, set_back_bench, set_back_dead];
        // Three steppers and two 8 px gaps (364 px) fit the column at 1280 px wide too.
        let mut line = row().key("replay-starts-per-lift").w_full().px(FORM_PAD).pt(2.0).pb(6.0).gap(8.0).flex_wrap();
        for ((lift, id), set) in Lift::ALL.into_iter().zip(["squat", "bench", "dead"]).zip(sets) {
            let value = crate::effects::replay_back_for(rules, lift).clamp(BACK_RANGE.0, BACK_RANGE.1);
            let name = format!("{} replay starts, seconds before the lights", lift.label());
            let step = stepper(&format!("replay-starts-{id}"), &name, value, BACK_RANGE.0, BACK_RANGE.1, set);
            line = line.child(col().gap(4.0).child(label(format!("{}, s before", lift.label()), theme::sans(12.0, 400.0), DIM).a11y_hidden()).child(step));
        }
        rows.push(line);
    }
    rows
}

fn set_replay_show(app: &mut App, s: u32) {
    app.engine.rules.replay_show_s = s;
}

fn set_replay_wipe(app: &mut App, i: usize, _: &mut Tx) {
    app.obs_form.replay_wipe = i == 1;
}

/// A stepper with its unit after it.
fn seconds_stepper(key: &str, name: &str, value: u32, range: (u32, u32), unit: &str, set: fn(&mut App, u32)) -> El {
    row()
        .gap(10.0)
        .center_y()
        .child(stepper(key, name, value.clamp(range.0, range.1), range.0, range.1, set))
        .child(label(unit, theme::sans(14.0, 400.0), DIM).wrap().shrink().min_w(0.0).a11y_hidden())
}

/// "Replay wipe": Off | On, or why there is none.
fn wipe_row(app: &App) -> El {
    if crate::wipe::pack_timing(app).is_none() {
        let note = label(NO_WIPE, theme::sans(14.0, 400.0), DIM).key("replay-wipe-none").wrap();
        return form_row("Replay wipe", LABEL_W_NARROW, row().key("replay-wipe").role("group").label("Replay wipe").disabled(true).description(NO_WIPE).child(note.a11y_hidden()), true);
    }
    let on = app.obs_form.replay_wipe;
    let choices = [Choice { name: "Off", selected: !on, on_bg: TEXT }, Choice { name: "On", selected: on, on_bg: TEXT }];
    form_row("Replay wipe", LABEL_W_NARROW, segmented_fill("replay-wipe", "Replay wipe", &choices, set_replay_wipe), true)
}

fn pick_back_to_live(app: &mut App, id: &str) {
    app.obs_form.back_to_live = crate::wipe::BackToLive::from_id(id);
}

/// "Back to live": the way back from a replay. "Replay wipe" above it is the way in only.
fn back_row(app: &App) -> El {
    use crate::wipe::BackToLive;
    let options: Vec<(String, String)> = BackToLive::ALL.iter().map(|b| (b.id().to_string(), b.label().to_string())).collect();
    let now = app.obs_form.back_to_live;
    form_row("Back to live", LABEL_W_NARROW, picker("back-to-live", "Back to live", now.label(), &options, now.id(), pick_back_to_live), true)
}

/// "Speed" segments, slowest first: `rules.replay_speed_pct` and its words.
const SPEED_CHOICES: [(u32, &str); 3] = [(50, "x0.5"), (75, "x0.75"), (100, "x1")];

fn set_replay_speed(app: &mut App, i: usize, _: &mut Tx) {
    if let Some((p, _)) = SPEED_CHOICES.get(i) {
        app.engine.rules.replay_speed_pct = *p;
    }
}

/// "Normal speed", "Three-quarter speed" or "Half speed" for the rules' replay speed.
pub fn speed_words(rules: &sd_model::Rules) -> &'static str {
    match crate::effects::replay_speed_pct(rules) {
        50 => "Half speed",
        75 => "Three-quarter speed",
        _ => "Normal speed",
    }
}

/// Whole seconds a replay is on screen (shown seconds / speed, rounded).
pub fn on_screen_secs(rules: &sd_model::Rules) -> u32 {
    crate::effects::replay_on_screen_s(rules).round() as u32
}

/// "About 10 seconds on screen".
pub fn on_screen_text(rules: &sd_model::Rules) -> String {
    format!("About {} seconds on screen", on_screen_secs(rules))
}

/// The settings in one sentence: "11 seconds from 14 s before the lights at normal speed, camera
/// only."
pub fn replay_summary(rules: &sd_model::Rules, camera_only: bool) -> String {
    let picture = if camera_only { "camera only" } else { "with graphics" };
    format!("{} at {}, {picture}.", replay_window_words(rules), speed_words(rules).to_lowercase())
}

/// "11 seconds from 14 s before the lights" ("from 12 to 20 s" when the lifts differ).
pub fn replay_window_words(rules: &sd_model::Rules) -> String {
    let backs = Lift::ALL.map(|l| crate::effects::replay_back_for(rules, l));
    let (lo, hi) = (backs.iter().min().copied().unwrap_or(rules.replay_back_s), crate::effects::replay_back_max(rules));
    let from = if lo == hi { format!("{lo} s") } else { format!("{lo} to {hi} s") };
    format!("{} seconds from {from} before the lights", crate::effects::replay_shown_s(rules))
}

fn buffer_line(app: &App) -> (Link, &'static str) {
    let c = &app.obs_conn;
    if !c.connected() {
        return (Link::Unknown, "Not connected");
    }
    // Replays are saved camera only: the built-in buffer is only the fallback, so off is no error.
    if crate::obs_clean::ready(app) {
        return match c.buffer {
            None => (Link::Unknown, "Fallback only. Checking"),
            Some((false, _)) => (Link::Unknown, "Fallback only. Off in OBS settings"),
            Some((true, true)) => (Link::Ok, "Fallback only. Enabled in OBS"),
            Some((true, false)) => (Link::Unknown, "Fallback only. Enabled, not running"),
        };
    }
    match c.buffer {
        None => (Link::Warn, "Checking"),
        Some((false, _)) => (Link::Down, "Off in OBS settings"),
        Some((true, true)) => (Link::Ok, "Enabled in OBS"),
        Some((true, false)) => (Link::Warn, "Enabled, not running"),
    }
}

/// A row of the Replay status block: a dim name in the 132 px column, then its state.
fn status_row(name: &str, value: El) -> El {
    row().w_full().gap(16.0).center_y().child(label(name, theme::sans(14.0, 400.0), DIM).w(LABEL_W)).child(value.grow(1.0).shrink().min_w(0.0))
}

fn choose_library(app: &mut App, tx: &mut Tx) {
    let directory = Some(app.clips.library.clone()).filter(|d| d.is_dir());
    let options = FileDialogOptions { title: "Choose the clip library folder".into(), directory, ..Default::default() };
    tx.open_folder(options, |a: &mut App, result, _: &mut Tx| match result {
        Ok(Some(dir)) => crate::clips::choose(a, dir),
        Ok(None) => {}
        Err(e) => a.say(format!("The folder dialog did not open: {e}.")),
    });
}

/// Rune opens only web and mail links, so the folder's path is copied for Explorer's address bar.
fn copy_library(app: &mut App, tx: &mut Tx) {
    tx.copy(app.clips.library.display().to_string());
    app.say("Clip library folder copied. Paste it into Explorer's address bar.");
}

/// "3 clips this run. 41 GB free on drive D:, where OBS records." The figure is OBS's, so it is
/// shown only when the library is on the drive OBS records to.
fn clips_text(app: &App) -> String {
    use crate::obs_health::LibrarySpace;
    let n = match app.clips.saved {
        1 => "1 clip this run".to_string(),
        n => format!("{n} clips this run"),
    };
    match crate::obs_health::library_space(app) {
        LibrarySpace::Same { mb, drive } => format!("{n}. {:.0} GB free on drive {drive}:, where OBS records.", mb / 1024.0),
        LibrarySpace::Unknown => format!("{n}. Free space not known for this drive."),
        LibrarySpace::NotChecked => format!("{n}."),
    }
}

/// "Lift clips" and "Local copy": the clip library and the local recording.
fn clips_block(app: &App) -> El {
    let keep: Vec<(String, String)> =
        [(crate::clips::KEEP_NEWEST, "Keep the newest 2"), (crate::clips::KEEP_EVERY, "Keep every lift")].iter().map(|(id, t)| ((*id).to_string(), (*t).to_string())).collect();
    let keep_id = if app.clips.keep_every { crate::clips::KEEP_EVERY } else { crate::clips::KEEP_NEWEST };
    let keep_shown = keep.iter().find(|(id, _)| id == keep_id).map_or("", |(_, t)| t.as_str()).to_string();
    let folder = app.clips.library.display().to_string();
    let folder = if folder.is_empty() { "Set when the window opens".to_string() } else { folder };
    let buttons = row()
        .gap(8.0)
        .child(form_button("clip-library-change", "Change", false, Some(choose_library)))
        .child(if app.clips.library.as_os_str().is_empty() { form_button("clip-library-copy", "Copy", false, None) } else { form_button("clip-library-copy", "Copy", false, Some(copy_library)) });
    let library = col()
        .gap(6.0)
        .child(label(folder, theme::mono(13.0, 400.0), TEXT).key("clip-library").wrap())
        .child(row().gap(10.0).center_y().flex_wrap().child(buttons).child(label(clips_text(app), theme::sans(12.0, 400.0), DIM).key("clip-count").wrap().shrink()));
    form_section("obs-lift-clips")
        .pb(16.0)
        .child(form_row("Lift clips", LABEL_W_NARROW, picker("lift-clips", "Lift clips", &keep_shown, &keep, keep_id, crate::clips::pick), true))
        .child(form_row("Library", LABEL_W_NARROW, library, false))
}

fn replay_column(app: &App) -> El {
    let rules = &app.engine.rules;
    // The buffer OBS is asked for; a choice below it reads as the buffer used.
    let len = crate::effects::replay_buffer_s(rules);
    let lens: Vec<(String, String)> = LEN_CHOICES.iter().map(|s| (s.to_string(), format!("{s} seconds"))).collect();
    let speed = crate::effects::replay_speed_pct(rules);
    let speeds: Vec<Choice<'_>> = SPEED_CHOICES.iter().map(|(p, t)| Choice { name: t, selected: *p == speed, on_bg: TEXT }).collect();
    let pictures: Vec<(String, String)> = [(obs_clean::CAMERA_ONLY, "Camera only (Source Record plugin)"), (obs_clean::PROGRAM, "Program, with graphics")]
        .iter()
        .map(|(id, t)| ((*id).to_string(), (*t).to_string()))
        .collect();
    let picture_id = if app.obs_form.clean_replay { obs_clean::CAMERA_ONLY } else { obs_clean::PROGRAM };
    let picture_shown = pictures.iter().find(|(id, _)| id == picture_id).map_or("", |(_, t)| t.as_str()).to_string();
    let result = col()
        .key("replay-result")
        .mt(14.0)
        .mx(FORM_PAD)
        .pt(14.0)
        .gap(4.0)
        .border_sides([1.0, 0.0, 0.0, 0.0], RULE)
        .child(label(on_screen_text(rules), theme::sans(18.0, 600.0), TEXT).key("replay-on-screen").wrap())
        .child(label(replay_summary(rules, app.obs_form.clean_replay), theme::sans(14.0, 400.0), DIM).key("replay-summary").wrap());
    let replay = form_section("obs-replay")
        .pb(20.0)
        .child(form_row("Picture", LABEL_W_NARROW, picker("replay-picture", "Replay picture", &picture_shown, &pictures, picture_id, obs_clean::pick), true))
        .child(form_row("Starts", LABEL_W_NARROW, seconds_stepper("replay-starts", "Replay starts, seconds before the lights", rules.replay_back_s, BACK_RANGE, "s before the lights", set_replay_back), true))
        .children(per_lift_rows(rules))
        .child(form_row("Length", LABEL_W_NARROW, seconds_stepper("replay-shows", "Replay length, seconds", rules.replay_show_s, SHOW_RANGE, "s", set_replay_show), true))
        .child(form_row("Speed", LABEL_W_NARROW, segmented_fill("replay-speed", "Replay speed", &speeds, set_replay_speed), true))
        .child(form_row_blank(LABEL_W_NARROW, label(KEY_CAPTION, theme::sans(12.0, 400.0), DIM).key("replay-key-caption").wrap()).pt(0.0))
        .child(form_row("Clip length", LABEL_W_NARROW, picker("replay-length", "Replay clip length", &format!("{len} seconds"), &lens, &len.to_string(), set_replay_len), true))
        .child(wipe_row(app))
        .child(back_row(app))
        .child(result);
    let (clean_link, clean_text) = obs_clean::status(app);
    let (buf_link, buf_text) = buffer_line(app);
    let kept = if app.clips.keep_every {
        format!("The newest {} are kept here, every lift in the library", obs_clean::KEEP_CLIPS)
    } else {
        format!("The newest {} are kept", obs_clean::KEEP_CLIPS)
    };
    let mut status = col().key("replay-status").w_full().px(FORM_PAD).pt(14.0).pb(20.0).gap(10.0);
    if let Some(short) = crate::obs_replay::buffer_short(app) {
        status = status.child(status_row("Buffer", status_line("replay-buffer-short", Link::Warn, &short)));
    }
    let status = status
        .child(status_row("Clean recorder", status_line("replay-picture-status", clean_link, &clean_text)))
        .child(status_row("OBS Replay Buffer", status_line("replay-buffer-status", buf_link, buf_text)))
        .child(status_row("Old clips", label(kept, theme::sans(14.0, 400.0), TEXT).key("replay-old-clips").wrap()));
    let body = col()
        .w_full()
        .child(section_strip("obs-replay-strip", "Replay"))
        .child(replay)
        .child(section_strip("obs-replay-status-strip", "Replay status"))
        .child(status)
        .child(section_strip("obs-lift-clips-strip", "Lift clips"))
        .child(clips_block(app));
    form_panel("obs-replay-panel", "Replay", body, None)
}

// ---------------------------------------------------------------- column 3: panic

fn set_mute(app: &mut App, id: &str, tx: &mut Tx) {
    obs::pick_mute(app, id, tx.clock());
}

fn slate_line(app: &App) -> (Link, &'static str) {
    let c = &app.obs_conn;
    if !c.connected() {
        return (Link::Unknown, "Not connected");
    }
    match &c.setup {
        SetupState::Done(r) if r.created_scenes.iter().chain(&r.existing_scenes).any(|n| n == ObsScene::Safe.name()) => (Link::Ok, "SD Safe is in OBS"),
        SetupState::Done(_) => (Link::Down, "SD Safe is missing"),
        _ => (Link::Unknown, "Checked by Set up OBS for me"),
    }
}

fn panic_column(app: &App) -> El {
    let mut mutes = input_options(app);
    let chosen = app.obs_form.mute.clone();
    if chosen != MUTE_NONE && !mutes.iter().any(|(id, _)| *id == chosen) {
        // The default (or a mic OBS no longer lists) stays pickable.
        mutes.insert(0, (chosen.clone(), chosen.clone()));
    }
    mutes.push((MUTE_NONE.into(), "Nothing, keep room sound".into()));
    let mute_shown = mutes.iter().find(|(id, _)| *id == chosen).map_or(chosen.as_str(), |(_, t)| t.as_str()).to_string();
    let (slate_link, slate_text) = slate_line(app);
    let check = if app.obs_conn.connected() { form_button("obs-check", "Check again", false, Some(check_pressed)) } else { form_button("obs-check", "Check again", false, None).description(NEEDS_CONNECTION) };
    let mut panic = form_section("obs-panic")
        .pb(20.0)
        .child(form_row("Mute on Panic", LABEL_W_NARROW, picker_tx("mute-on-panic", "Mute on Panic", &mute_shown, &mutes, &chosen, set_mute), true))
        .child(form_row(
            "Safe slate",
            LABEL_W_NARROW,
            row().gap(12.0).center_y().justify_between().flex_wrap().child(status_line("safe-slate-status", slate_link, slate_text).shrink()).child(check),
            false,
        ));
    if let Some(line) = crate::ui::setup::slate_stale_line(app) {
        panic = panic.child(form_row_blank(LABEL_W_NARROW, line));
    }
    let slate = col().key("obs-slate").role("img").label("Back shortly safe slate").w_full().aspect_ratio(16.0 / 9.0).center().fill(MONITOR).border(1.0, RULE);
    let slate = match crate::pack::slate_image(app) {
        Some(img) => slate.child(el().w_full().h_full().pixels_fit(img.pixels(), SurfaceFit::Fill).a11y_hidden()),
        None => slate.child(label("Back shortly slate", theme::sans(13.0, 400.0), DIM).a11y_hidden()),
    };
    let body = col()
        .w_full()
        .child(section_strip("obs-panic-strip", "Panic"))
        .child(panic)
        .child(row().w_full().px(FORM_PAD).pb(14.0).child(slate))
        .child(section_strip("obs-audio-strip", "Audio"))
        .child(audio_block(app));
    form_panel(
        "obs-panic-panel",
        "Panic",
        body,
        Some("The slate is a still stored in OBS, so Panic works even if the app's data or the internet is down. It follows the active theme pack."),
    )
}

// ---------------------------------------------------------------- column 3: audio

/// The Watch box: a small checkbox and the word. The last watched input cannot be unwatched.
fn watch_box(i: usize, input: &str, on: bool, enabled: bool) -> El {
    let mark = el().size(16.0, 16.0).radius(2.0).border(1.0, if on { GREEN } else { BORDER }).fill(if on { GREEN } else { WELL }).a11y_hidden();
    let mark = if on { mark.shape(Shape::new().stroke(vec![[3.5, 8.0], [6.5, 11.0], [12.5, 4.5]], 2.0, theme::BG).view_box(16.0, 16.0)) } else { mark };
    let b = row()
        .key(format!("audio-watch-{i}"))
        .role("checkbox")
        .label(format!("Watch {input}"))
        .checked(on)
        .min_h(28.0)
        .px(4.0)
        .gap(6.0)
        .center_y()
        .radius(2.0)
        .child(mark)
        .child(label("Watch", theme::sans(13.0, 400.0), if enabled { TEXT } else { DIM }).a11y_hidden());
    if !enabled {
        return b.disabled(true).description("At least one input stays watched.");
    }
    let input = input.to_string();
    b.focusable(true).focus_ring(2.0, 2.0, TEXT).cursor(Cursor::Pointer).hover(TEXT.alpha(0.07)).on_press(move |a: &mut App| crate::audio::toggle_watch(a, &input))
}

fn audio_block(app: &App) -> El {
    let a = &app.audio;
    let list = col().key("obs-audio").role("list").label("Audio inputs").w_full().px(FORM_PAD).pt(10.0).pb(14.0).gap(4.0);
    if !app.obs_conn.connected() {
        return list.child(label("Listed when OBS is connected.", theme::sans(14.0, 400.0), DIM));
    }
    if !a.reported {
        return list.child(label("Checking.", theme::sans(14.0, 400.0), DIM));
    }
    if a.levels.is_empty() {
        return list.child(status_line("obs-audio-none", Link::Down, "OBS has no audio inputs."));
    }
    let watched = crate::audio::watched_names(a);
    let mut list = list;
    for (i, l) in a.levels.iter().enumerate() {
        let on = watched.contains(&l.input);
        let (state, color) = if l.muted { ("Muted", if on { RED_TEXT } else { DIM }) } else { ("", DIM) };
        let db = (!l.muted).then_some(l.peak_db);
        let spoken = format!("{}: {}{}", l.input, if l.muted { "muted".to_string() } else { format!("{:.0} dB", l.peak_db) }, if on { ", watched" } else { "" });
        list = list.child(
            row()
                .key(format!("audio-input-{i}"))
                .role("listitem")
                .label(spoken)
                .w_full()
                .gap(10.0)
                .center_y()
                .child(label(l.input.clone(), theme::sans(14.0, 400.0), if on { TEXT } else { DIM }).truncate().grow(1.0).shrink().min_w(0.0).a11y_hidden())
                .child(level_meter(db, 72.0, 10.0))
                .child(label(state, theme::sans(13.0, 500.0), color).w(46.0).a11y_hidden())
                .child(watch_box(i, &l.input, on, !(on && watched.len() == 1))),
        );
    }
    list
}

pub fn obs_tab(app: &App) -> El {
    // The prototype's flex 1.25 : 1 : 0.9 on bases of 400, 360 and 320 px, 1px apart.
    row()
        .key("obs")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .gap(1.0)
        .child(connection_column(app).w(400.0).grow(1.25).shrink().h_full())
        .child(replay_column(app).w(360.0).grow(1.0).shrink().h_full())
        .child(panic_column(app).w(320.0).grow(0.9).shrink().h_full())
}
