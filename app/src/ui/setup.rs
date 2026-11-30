//! The Meet setup tab (`design/prototype/Setup.dc.html`). Left: the theme pack, the
//! LiftingCast connection (`lc.rs`, drawn by `setup_lc.rs`) and, apart from it, "Practice
//! without a meet" (the demo meet and a recorded meet, off at every start). Right: the ready check (`ready.rs`) at the top, then the safe slate, the pack's scenes and sponsors, how
//! many overlays are connected, the commentator page (`setup_meet.rs`, with the editable sponsor
//! names) and "After the meet": the stream's timestamps (`timestamps.rs`)
//! and the saved activity log's folder (`logfile.rs`), then the timestamp log for Attempt
//! (`timings.rs`): the YouTube video, "Export timings for Attempt" and "Copy chapters by lifter";
//! then "Live timings for Attempt" (`attempt_live.rs`).
//!
//! The pack shown is the active one (`pack.rs`), with every finding of its check. "Upload theme
//! zip" ("Replace zip" once a pack is active) opens a file dialog for a .zip; a zip dropped on
//! the window does the same (`ui::view`). The import runs off the UI thread: "Importing..."
//! shows meanwhile, and a rejected zip's errors show in the same place, the active pack
//! unchanged.

use rune::{El, FileDialogOptions, SurfaceFit, Tx, col, el, row};
use sd_model::Link;

use crate::pack::{self, Active, Upload};
use crate::state::App;
use crate::ready::Level;
use crate::theme::{self, AMBER, DIM, MONITOR, RULE, STRIP, TEXT};
use crate::ui::setup_lc::{self, READ_ONLY_NOTE};
use crate::ui::setup_meet;
use crate::ui::widgets::{
    Choice, FORM_LABEL_W, FORM_LABEL_W_NARROW, FORM_PAD, check_line, finding_line, form_button, form_panel, form_row, form_row_blank, form_section, label, ready_line, section_strip,
    segmented_by, segmented_disabled, status_line, text_field, title_strip, value_box,
};

/// The address OBS loads the overlay from: the server's own, else the one it will have.
fn overlay_url(app: &App) -> String {
    app.out.server.as_ref().map_or_else(|| format!("http://127.0.0.1:{}/overlay/index.html#obs", crate::overlay::PORT), |s| s.overlay_url())
}

fn copy_url(app: &mut App, tx: &mut Tx) {
    tx.copy(overlay_url(app));
    app.say("Overlay address copied.");
}

/// "Upload theme zip" / "Replace zip": a file dialog for a .zip, then the import.
pub fn upload_pressed(app: &mut App, tx: &mut Tx) {
    if app.packs.importing() {
        return;
    }
    let options = FileDialogOptions { title: "Upload the meet's theme pack".into(), ..Default::default() }.filter("Theme pack zip", &["zip"]);
    tx.open_file(options, |a: &mut App, result, _: &mut Tx| match result {
        Ok(Some(path)) => pack::upload(a, path),
        Ok(None) => {}
        Err(e) => a.say(format!("The file dialog did not open: {e}.")),
    });
}

/// The OBS slate warning after an upload, until setup has run with the new pack.
pub fn slate_stale_line(app: &App) -> Option<El> {
    if !app.packs.obs_slate_stale {
        return None;
    }
    let running = app.obs_conn.connected() && app.obs_conn.setup == crate::obs::SetupState::Running;
    let text = if running {
        "Updating the safe slate in OBS."
    } else {
        "OBS still has the previous pack's safe slate. Connect OBS and press Set up OBS for me."
    };
    Some(status_line("obs-slate-stale", Link::Warn, text))
}

fn upload_button(app: &App) -> El {
    let p = &app.packs;
    let button = if p.importing() {
        form_button("replace-zip", "Importing...", false, None).description("The theme pack is being checked and installed.")
    } else if p.active.is_some() {
        form_button("replace-zip", "Replace zip", false, Some(upload_pressed))
    } else {
        form_button("replace-zip", "Upload theme zip", true, Some(upload_pressed))
    };
    col().gap(4.0).items_end().child(button).child(label("Or drop the zip on this window", theme::sans(12.0, 400.0), DIM).a11y_hidden())
}

fn pack_head(app: &App, p: Option<&Active>) -> El {
    let text = col().grow(1.0).shrink().min_w(0.0);
    let text = match p {
        Some(p) => text
            .child(label(p.name(), theme::sans(18.0, 600.0), TEXT).key("pack-name").wrap())
            .child(label(p.meet_line(), theme::sans(12.0, 400.0), DIM).key("pack-meet").wrap()),
        None if app.packs.chosen => text.child(label("No theme pack yet. Upload the meet's zip.", theme::sans(14.0, 400.0), TEXT).key("pack-none").wrap()),
        None => text.child(label("Read when the window opens.", theme::sans(14.0, 400.0), DIM).key("pack-none").wrap()),
    };
    row().gap(12.0).center_y().child(text).child(upload_button(app))
}

/// The findings: the active pack's check, or the rejected zip's errors in the same place.
fn checks(app: &App, p: Option<&Active>) -> Option<El> {
    let mut list = col().key("pack-checks").role("list").label("Checks").gap(6.0);
    match &app.packs.upload {
        Upload::Rejected { zip, errors } => {
            let kept = if p.is_some() { " The pack above is still the one in use." } else { "" };
            list = list.child(status_line("pack-rejected", Link::Down, &format!("{zip} was not loaded.{kept}")));
            for f in errors {
                list = list.child(finding_line(f.level, &f.text));
            }
        }
        Upload::Importing(zip) => {
            list = list.child(status_line("pack-importing", Link::Warn, &format!("Importing {zip}...")));
            for f in p.map(|p| p.report.findings.as_slice()).unwrap_or_default() {
                list = list.child(finding_line(f.level, &f.text));
            }
        }
        Upload::Idle => {
            for f in &p?.report.findings {
                list = list.child(finding_line(f.level, &f.text));
            }
        }
    }
    Some(list)
}

fn theme_section(app: &App) -> El {
    let p = app.packs.active.as_ref();
    let mut s = form_section("theme-pack").child(form_row("Pack", FORM_LABEL_W, pack_head(app, p), false));
    // The last upload that became active, until the next upload: a same-named pack otherwise
    // looks unchanged.
    if let Some(note) = &app.packs.loaded_note {
        s = s.child(form_row_blank(FORM_LABEL_W, check_line(true, note).key("pack-loaded").role("status").label(note.as_str())));
    }
    if let Some(p) = p {
        let files = if p.files == 1 { "1 file".to_string() } else { format!("{} files", p.files) };
        let mut folder = col()
            .gap(2.0)
            .child(label(p.dir.display().to_string(), theme::mono(14.0, 400.0), TEXT).key("pack-folder").wrap())
            .child(label(files, theme::sans(12.0, 400.0), DIM).key("pack-files"));
        if !p.installed {
            folder = folder.child(label("The development copy in the repo. Upload the zip to install it.", theme::sans(12.0, 400.0), DIM).wrap());
        }
        s = s.child(form_row("Folder", FORM_LABEL_W, folder, false));
    }
    if let Some(c) = checks(app, p) {
        s = s.child(form_row("Checks", FORM_LABEL_W, c, true));
    }
    if let Some(line) = slate_stale_line(app) {
        s = s.child(form_row_blank(FORM_LABEL_W, line));
    }
    let url = overlay_url(app);
    s.child(form_row(
        "Overlay address for OBS",
        FORM_LABEL_W,
        row().gap(6.0).child(value_box("overlay-url", "Overlay address for OBS", &url)).child(form_button("copy-url", "Copy", false, Some(copy_url))),
        true,
    ))
}

fn left(app: &App) -> El {
    // The note scrolls with the form rather than being pinned under it: pinned, its two lines
    // covered half of Connect in a 1280x720 window.
    let note = READ_ONLY_NOTE;
    let body = col()
        .w_full()
        .child(section_strip("theme-pack-strip", "Theme pack"))
        .child(theme_section(app))
        .child(section_strip("liftingcast-strip", "LiftingCast"))
        .child(setup_lc::liftingcast_section(app))
        .child(row().key("setup-left-note").w_full().px(FORM_PAD).py(12.0).border_sides([1.0, 0.0, 0.0, 0.0], RULE).child(label(note, theme::sans(12.0, 400.0), DIM).wrap().shrink()))
        .child(section_strip("demo-meet-strip", "Practice without a meet"))
        .child(setup_lc::practice_section(app));
    form_panel("setup-left", "Theme pack and LiftingCast", body, None)
}

fn slate(app: &App) -> El {
    let frame = col().key("setup-slate").role("img").label("Back shortly safe slate").w_full().aspect_ratio(16.0 / 9.0).center().fill(MONITOR);
    match pack::slate_image(app) {
        Some(img) => frame.child(el().w_full().h_full().pixels_fit(img.pixels(), SurfaceFit::Fill).a11y_hidden()),
        None => frame.child(label("Back shortly slate", theme::sans(13.0, 400.0), DIM).a11y_hidden()),
    }
}

fn caption(text: &str) -> El {
    label(text, theme::sans(12.0, 400.0), DIM).wrap().px(FORM_PAD)
}

fn scenes(app: &App) -> El {
    let names: Vec<String> = app.packs.active.as_ref().map(Active::scene_labels).unwrap_or_default();
    let mut grid = col().key("pack-scenes").role("list").label("Scenes in the pack").w_full().px(FORM_PAD).pt(14.0).pb(18.0).gap(8.0);
    if names.is_empty() {
        return grid.child(label("No scenes read yet.", theme::sans(14.0, 400.0), DIM));
    }
    for chunk in names.chunks(3) {
        let mut r = row().w_full().gap(16.0).equal_columns(3);
        for n in chunk {
            r = r.child(label(n.clone(), theme::sans(14.0, 400.0), TEXT).role("listitem").truncate());
        }
        grid = grid.child(r);
    }
    grid
}

fn overlays(app: &App) -> El {
    let (link, text) = match app.out.server.as_ref().map(|s| s.clients()) {
        None => (sd_model::Link::Unknown, "Overlay server is not running.".to_string()),
        Some(0) => (sd_model::Link::Warn, "None connected. Add the overlay address to OBS as a Browser source.".to_string()),
        Some(1) => (sd_model::Link::Ok, "1 overlay connected".to_string()),
        Some(n) => (sd_model::Link::Ok, format!("{n} overlays connected")),
    };
    col().w_full().px(FORM_PAD).py(14.0).child(status_line("overlay-clients", link, &text))
}

/// "Check again": the OBS health sweep runs again (the rest of the list follows the app's state).
fn check_again(app: &mut App, _: &mut Tx) {
    if app.obs_conn.connected()
        && let Some(real) = &mut app.out.real
    {
        real.sink.send(sd_obs::Cmd::TestConnection);
    }
}

/// The ready check: one line per check, a summary in the strip, and "Check again".
fn ready_check(app: &App) -> (El, El) {
    let checks = crate::ready::checks(app);
    let count = |l: Level| checks.iter().filter(|c| c.level == l).count();
    let (red, amber) = (count(Level::Error), count(Level::Warn));
    let (summary, color) = match (red, amber) {
        (0, 0) => ("Ready to stream".to_string(), theme::GREEN),
        (0, 1) => ("Ready, 1 warning".to_string(), AMBER),
        (0, n) => (format!("Ready, {n} warnings"), AMBER),
        (1, _) => ("1 thing to fix".to_string(), theme::RED_TEXT),
        (n, _) => (format!("{n} things to fix"), theme::RED_TEXT),
    };
    let strip = title_strip("ready-strip", "Ready check", Some(label(summary.as_str(), theme::sans(12.0, 600.0), color).key("ready-summary").role("status").label(summary.as_str())), STRIP).px(FORM_PAD);
    let mut list = col().key("ready-check").role("list").label("Ready check").w_full().px(FORM_PAD).pt(12.0).gap(7.0);
    for (i, c) in checks.iter().enumerate() {
        list = list.child(ready_line(&format!("ready-line-{i}"), c.level, &c.text).w_full());
    }
    let again = if app.obs_conn.connected() {
        form_button("ready-check-again", "Check again", false, Some(check_again))
    } else {
        form_button("ready-check-again", "Check again", false, None).description("Needs a connection to OBS.")
    };
    let body = col()
        .w_full()
        .pb(16.0)
        .child(list)
        .child(row().w_full().px(FORM_PAD).pt(10.0).gap(12.0).center_y().child(again).child(label("Re-reads OBS. The rest updates by itself.", theme::sans(12.0, 400.0), DIM).wrap().shrink()));
    (strip, body)
}

fn copy_timestamps(app: &mut App, tx: &mut Tx) {
    crate::timestamps::copy(app, tx);
}

fn save_timestamps(app: &mut App, _: &mut Tx) {
    crate::timestamps::save(app);
}

/// Rune opens only web and mail links, so the log folder's path is copied for Explorer.
fn copy_log_folder(app: &mut App, tx: &mut Tx) {
    if let Some(dir) = app.logfile.dir.clone() {
        tx.copy(dir.display().to_string());
        app.say("Log folder copied. Paste it into Explorer's address bar.");
    }
}

/// "After the meet": the timestamps for the video description and the saved log.
fn after_meet(app: &App) -> El {
    let marks = crate::timestamps::count_text(app);
    let note = if app.obs_conn.live() { format!("{marks} so far. Collected while the stream is live.") } else { format!("{marks}. Collected while the stream is live.") };
    let log = app.logfile.dir.as_ref().map_or_else(|| "Not saved in this window.".to_string(), |d| d.display().to_string());
    let log_button = if app.logfile.dir.is_some() { form_button("copy-log-folder", "Copy log folder", false, Some(copy_log_folder)) } else { form_button("copy-log-folder", "Copy log folder", false, None) };
    col()
        .key("after-meet")
        .w_full()
        .px(FORM_PAD)
        .py(14.0)
        .gap(10.0)
        .child(
            row()
                .gap(8.0)
                .flex_wrap()
                .child(form_button("copy-timestamps", "Copy timestamps", false, Some(copy_timestamps)))
                .child(form_button("save-timestamps", "Save timestamps", false, Some(save_timestamps))),
        )
        .child(label(note, theme::sans(12.0, 400.0), DIM).key("timestamp-count").wrap())
        .child(row().gap(10.0).center_y().child(log_button).child(label(log, if app.logfile.dir.is_some() { theme::mono(12.0, 400.0) } else { theme::sans(12.0, 400.0) }, DIM).key("log-folder").wrap().shrink()))
        .child(attempt_timings(app))
}

fn export_timings(app: &mut App, tx: &mut Tx) {
    crate::timings::export_pressed(app, tx);
}

fn copy_chapters(app: &mut App, tx: &mut Tx) {
    crate::timings::copy_chapters(app, tx);
}

/// The timestamp log for Attempt (`timings.rs`): the meet's YouTube video, the export and the
/// chapters by lifter, and how much is logged.
fn attempt_timings(app: &App) -> El {
    let ready = crate::timings::ready(app);
    let video = text_field("youtube-video", "YouTube video", &app.timings.video, "Video link or ID", false, |a| &mut a.timings.video)
        .on_input_change(|a: &mut App, _: &mut Tx| crate::timings::video_edited(a));
    let mut c = col()
        .key("attempt-timings")
        .w_full()
        .pt(6.0)
        .gap(10.0)
        .child(label("YouTube video", theme::sans(14.0, 400.0), DIM))
        .child(video)
        .child(
            row()
                .gap(8.0)
                .flex_wrap()
                .child(form_button("export-timings", "Export timings for Attempt", false, ready.then_some(export_timings as fn(&mut App, &mut Tx))))
                .child(form_button("copy-chapters", "Copy chapters by lifter", false, ready.then_some(copy_chapters as fn(&mut App, &mut Tx)))),
        )
        .child(label(crate::timings::summary(app), theme::sans(12.0, 400.0), DIM).key("timings-count").wrap());
    if let Some((link, line)) = &app.timings.status {
        c = c.child(status_line("timings-status", *link, line));
    }
    c
}

fn live_dry_run(app: &mut App, _: &mut Tx) {
    crate::attempt_live::dry_run(app);
}

/// "Live timings for Attempt" (`attempt_live.rs`): Off | On, the meet's key, one status line,
/// and the dry run with its result.
fn attempt_live(app: &App) -> El {
    let l = &app.live;
    let options = [Choice { name: "Off", selected: !l.on, on_bg: TEXT }, Choice { name: "On", selected: l.on, on_bg: theme::GREEN }];
    let switch = if crate::attempt_live::blocked(app).is_some() {
        segmented_disabled("attempt-live", "Send to Attempt live", &options)
    } else {
        segmented_by("attempt-live", "Send to Attempt live", &options, |a: &mut App, i, _: &mut Tx| crate::attempt_live::set(a, i == 1))
    };
    let key = text_field("attempt-key", "Attempt key", &l.key, "Key from Attempt", true, |a| &mut a.live.key)
        .on_input_change(|a: &mut App, tx: &mut Tx| crate::attempt_live::key_edited(a, tx.clock()));
    let (link, text) = crate::attempt_live::status_text(app);
    let dry = form_button("attempt-dry-run", "Test (dry run)", false, crate::attempt_live::dry_run_ready(app).then_some(live_dry_run as fn(&mut App, &mut Tx)));
    let mut test = row().gap(12.0).center_y().child(dry);
    if let Some((link, line)) = &l.dry {
        test = test.child(status_line("attempt-dry-result", *link, line).shrink().min_w(0.0));
    }
    col()
        .key("attempt-live-block")
        .w_full()
        .pt(12.0)
        .pb(16.0)
        .child(form_row("Send to Attempt live", FORM_LABEL_W_NARROW, row().child(switch), true))
        .child(form_row("Attempt key", FORM_LABEL_W_NARROW, key, true))
        .child(form_row_blank(FORM_LABEL_W_NARROW, status_line("attempt-live-status", link, &text)))
        .child(form_row_blank(FORM_LABEL_W_NARROW, test))
}

fn right(app: &App) -> El {
    let slate_note = if app.packs.active.is_some() {
        "The still image Panic puts on air."
    } else {
        "The still image Panic puts on air. Stream Desk's built-in slate shows until a pack is uploaded."
    };
    let (ready_strip, ready_body) = ready_check(app);
    let mut body = col()
        .w_full()
        .child(ready_strip)
        .child(ready_body)
        .child(section_strip("slate-strip", "Safe slate"))
        .child(slate(app))
        .child(caption(slate_note).pt(8.0).pb(14.0))
        .child(section_strip("scenes-strip", "Scenes"))
        .child(scenes(app))
        .child(section_strip("sponsors-strip", "Sponsors"))
        .child(setup_meet::sponsors(app));
    if let Some(c) = setup_meet::sponsors_caption(app) {
        body = body.child(c);
    }
    body = body.child(section_strip("overlays-strip", "Overlays in OBS")).child(overlays(app));
    body = body.child(section_strip("commentary-strip", "Commentator page")).child(setup_meet::commentary_block(app));
    body = body.child(section_strip("after-meet-strip", "After the meet")).child(after_meet(app));
    body = body.child(section_strip("attempt-live-strip", "Live timings for Attempt")).child(attempt_live(app));
    body = body.child(section_strip("this-computer-strip", "This computer")).child(setup_meet::this_computer(app));
    form_panel("setup-right", "Pack contents", body, None)
}

pub fn setup_tab(app: &App) -> El {
    // The prototype's flex 3 : 2 split, 1px apart on the page background.
    row()
        .key("setup")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .gap(1.0)
        .child(left(app).w(0.0).grow(3.0).h_full())
        .child(right(app).w(0.0).grow(2.0).h_full())
}
