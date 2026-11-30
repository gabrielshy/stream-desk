//! Meet setup's LiftingCast section and "Practice without a meet" (split from `setup.rs`).
//!
//! LiftingCast: one "Meet link or ID" field (`lc_link`), "Public meets today" (`lc_meets`), a
//! collapsed "This meet is not public" disclosure holding the meet password (it opens by itself
//! when LiftingCast answers `NotPublic`), the platform picker, Connect and the status line.
//! Practice: the demo meet, the Auto test (`autotest.rs`), a rehearsal and a recorded meet
//! (`lc_play`). A live connection, a recording, the demo meet and the Auto test are mutually
//! exclusive: starting one stops the others.

use rune::{Cursor, El, Tx, col, row};
use sd_model::Link;

use crate::lc;
use crate::lc_meets::{self, LOAD_FAILED, List};
use crate::lc_play::{self, SPEEDS};
use crate::state::App;
use crate::theme::{self, AMBER, DIM, TEXT};
use crate::ui::widgets::{Choice, FIELD_MAX_W, FORM_LABEL_W, form_button, form_row, form_row_blank, form_section, label, password_row, picker, segmented_by, status_line, text_field};

/// The note under the LiftingCast section.
pub const READ_ONLY_NOTE: &str = "Read-only. Stream Desk reads LiftingCast's public copy of the meet over HTTPS. No password is needed and nothing is ever written.";

/// Most meets listed at once; the filter narrows the rest.
const MEETS_SHOWN: usize = 8;

fn connect_pressed(app: &mut App, tx: &mut Tx) {
    if app.lc.running() {
        lc::disconnect(app, tx.clock());
    } else {
        lc::connect(app, tx.clock());
    }
}

/// The disclosure is open: by the operator, by `NotPublic`, or because a password is in the field
/// (a password in use is never hidden).
pub fn password_shown(app: &App) -> bool {
    app.lc.password_open || !app.lc.password.text.is_empty()
}

/// "This meet is not public": a plain text button that opens the password in place.
fn disclosure(app: &App) -> El {
    let open = password_shown(app);
    let text = "This meet is not public";
    row()
        .key("lc-not-public")
        .role("button")
        .label(text)
        .expanded(open)
        .min_h(32.0)
        .gap(8.0)
        .center_y()
        .focusable(true)
        .focus_ring(2.0, 2.0, TEXT)
        .cursor(Cursor::Pointer)
        .hover(TEXT.alpha(0.05))
        .on_press(|a: &mut App| a.lc.password_open = !password_shown(a))
        .child(label(if open { "-" } else { "+" }, theme::mono(14.0, 500.0), DIM).a11y_hidden())
        .child(label(text, theme::sans(14.0, 500.0), TEXT).a11y_hidden())
}

fn meet_item(id: &str, name: &str, date: &str) -> El {
    let id = id.to_string();
    let shown = if name.trim().is_empty() { id.clone() } else { name.trim().to_string() };
    row()
        .key(format!("meet-pick-{id}"))
        .role("button")
        .label(format!("{shown}, {date}"))
        .w_full()
        .min_h(32.0)
        .px(8.0)
        .gap(12.0)
        .center_y()
        .justify_between()
        .focusable(true)
        .focus_ring(2.0, 2.0, TEXT)
        .cursor(Cursor::Pointer)
        .hover(TEXT.alpha(0.05))
        .on_press(move |a: &mut App| lc_meets::pick(a, &id))
        .child(label(shown, theme::sans(14.0, 400.0), TEXT).truncate().shrink().a11y_hidden())
        .child(label(date.to_string(), theme::mono(13.0, 400.0), DIM).a11y_hidden())
}

/// "Public meets today": the button, the filter, and the list or its state.
fn public_meets(app: &App) -> El {
    let m = &app.lc.meets;
    let button = if m.loading() {
        form_button("meets-show", "Loading...", false, None)
    } else {
        form_button("meets-show", "Show today's meets", false, Some(|a: &mut App, _: &mut Tx| lc_meets::show(a)))
    };
    let mut head = row().gap(8.0).center_y().flex_wrap().child(button);
    if matches!(m.list, List::Loaded(_)) {
        head = head.child(text_field("meets-filter", "Filter the meets", &m.filter, "Filter by name", false, |a| &mut a.lc.meets.filter).max_w(220.0));
    }
    let small = |t: String, key: &str| label(t, theme::sans(13.0, 400.0), DIM).key(key).wrap();
    let body = match &m.list {
        List::Idle => small("Lists the public meets dated yesterday to tomorrow.".into(), "meets-note"),
        List::Loading(_) => small("Loading...".into(), "meets-loading"),
        List::Failed => status_line("meets-failed", Link::Down, LOAD_FAILED),
        List::Loaded(all) if all.is_empty() => small("No public meets are dated yesterday to tomorrow.".into(), "meets-empty"),
        List::Loaded(_) => {
            let shown = m.shown();
            if shown.is_empty() {
                small(format!("No meet's name or ID contains \"{}\".", m.filter.text.trim()), "meets-empty")
            } else {
                let mut list = col().key("meets-list").role("list").label("Public meets today").w_full().gap(0.0);
                for p in shown.iter().take(MEETS_SHOWN) {
                    list = list.child(meet_item(&p.id, &p.name, &p.date));
                }
                if shown.len() > MEETS_SHOWN {
                    list = list.child(small(format!("And {} more. Type part of the name to narrow the list.", shown.len() - MEETS_SHOWN), "meets-more"));
                }
                list
            }
        }
    };
    col().key("meets").gap(6.0).w_full().max_w(FIELD_MAX_W + 140.0).child(head).child(body)
}

pub fn liftingcast_section(app: &App) -> El {
    let l = &app.lc;
    let platforms: Vec<(String, String)> =
        l.platforms.iter().map(|p| (p.id.clone(), if p.name.is_empty() { p.id.clone() } else { p.name.clone() })).collect();
    let shown = match l.platform_name() {
        Some(n) => n.to_string(),
        None if l.running() => "Listed once LiftingCast answers".to_string(),
        None => "Listed after Connect".to_string(),
    };
    let (link, line) = lc::status_line(app);
    let running = l.running();
    let button = form_button("lc-connect", if running { "Disconnect" } else { "Connect" }, !running, Some(connect_pressed));
    let mut s = form_section("liftingcast")
        .child(form_row(
            "Meet link or ID",
            FORM_LABEL_W,
            text_field("meet-id", "Meet link or ID", &l.meet_id, "Paste the meet's LiftingCast link", false, |a| &mut a.lc.meet_id),
            true,
        ))
        .child(form_row("Public meets today", FORM_LABEL_W, public_meets(app), false))
        .child(form_row_blank(FORM_LABEL_W, row().child(disclosure(app))));
    if l.phase == lc::Phase::NotPublic {
        // Said here too: the status line under Connect is below the fold on a short window.
        s = s.child(form_row_blank(FORM_LABEL_W, status_line("lc-not-public-status", Link::Down, lc::NOT_PUBLIC)));
    }
    if password_shown(app) {
        s = s
            .child(form_row(
                "Meet password",
                FORM_LABEL_W,
                password_row(
                    text_field("meet-password", "Meet password", &l.password, "", true, |a| &mut a.lc.password),
                    app.persist.lc_saved.is_some().then_some(("lc-forget-password", |a: &mut App, _: &mut Tx| crate::persist::forget_lc(a))),
                ),
                true,
            ))
            .child(form_row_blank(
                FORM_LABEL_W,
                label(
                    "With a password Stream Desk reads the meet itself instead of its public copy, still read-only. After a successful connect the password is saved with Windows Credential Manager on this laptop, never in the settings file.",
                    theme::sans(12.0, 400.0),
                    DIM,
                )
                .key("lc-password-note")
                .wrap(),
            ));
    }
    s.child(form_row(
        "Platform",
        FORM_LABEL_W,
        picker("platform", "Platform", &shown, &platforms, l.platform.as_deref().unwrap_or_default(), lc::pick_platform),
        true,
    ))
    .child(
        form_row_blank(FORM_LABEL_W, row().gap(16.0).center_y().flex_wrap().child(button).child(status_line("lc-status", link, &line).shrink()))
            .pt(12.0)
            .pb(8.0),
    )
}

/// "Run a demo meet": Off | On. Off at start and never saved. On starts the simulator
/// (`dispatch::start_demo`), ending a LiftingCast connection or a recording; Off, or a
/// LiftingCast meet, stops it.
fn demo_rows(app: &App) -> [El; 2] {
    let on = app.demo.is_some() && !crate::rehearsal::running(app) && !crate::autotest::running(app);
    let switch = segmented_by(
        "demo-meet",
        "Run a demo meet",
        &[Choice { name: "Off", selected: !on, on_bg: TEXT }, Choice { name: "On", selected: on, on_bg: AMBER }],
        |a: &mut App, i, tx: &mut Tx| {
            if i == 1 {
                crate::rehearsal::stop(a, tx.clock());
                crate::dispatch::start_demo(a, tx.clock());
            } else if !crate::rehearsal::running(a) && !crate::autotest::running(a) {
                crate::dispatch::stop_demo(a);
            }
        },
    );
    let note = "An invented flight runs by itself so you can rehearse the controls. Nothing is sent to LiftingCast. Switching it on ends a LiftingCast connection or a recorded meet.";
    let mut control = row().gap(16.0).center_y().flex_wrap().child(switch);
    if !on && let Some(why) = crate::rehearsal::refused(app) {
        control = control.child(status_line("demo-refused", Link::Warn, why).shrink());
    }
    [
        form_row("Run a demo meet", FORM_LABEL_W, control, true),
        form_row_blank(FORM_LABEL_W, label(note, theme::sans(12.0, 400.0), DIM).key("demo-meet-note").wrap()).pt(0.0),
    ]
}

/// The note under "Run the Auto test". The length is measured in `tests_autotest.rs`.
const AUTO_TEST_NOTE: &str = "Three flights of three invented lifters lift squat, bench and deadlift. Every Automation rule fires at least once, including a break timer and a pause in the data. About 47 minutes, or use Skip on the Live desk. Nothing is sent to LiftingCast.";

/// "Run the Auto test": Off | On (`autotest.rs`). Off at start and never saved. On ends the
/// demo meet, a rehearsal, a recorded meet or a LiftingCast connection, as the demo does.
fn auto_test_rows(app: &App) -> [El; 2] {
    let on = crate::autotest::running(app);
    let switch = segmented_by(
        "auto-test",
        "Run the Auto test",
        &[Choice { name: "Off", selected: !on, on_bg: TEXT }, Choice { name: "On", selected: on, on_bg: AMBER }],
        |a: &mut App, i, tx: &mut Tx| {
            if i == 1 {
                crate::autotest::start(a, tx.clock());
            } else {
                crate::autotest::stop(a, tx.clock());
            }
        },
    );
    let mut control = row().gap(16.0).center_y().flex_wrap().child(switch);
    if !on && let Some(why) = crate::rehearsal::refused(app) {
        control = control.child(status_line("auto-test-refused", Link::Warn, why).shrink());
    }
    [
        form_row("Run the Auto test", FORM_LABEL_W, control, true),
        form_row_blank(FORM_LABEL_W, label(AUTO_TEST_NOTE, theme::sans(12.0, 400.0), DIM).key("auto-test-note").wrap()).pt(0.0),
    ]
}

fn play_pressed(app: &mut App, tx: &mut Tx) {
    if app.lc.rec.playing() {
        lc_play::stop(app, tx.clock());
    } else {
        lc_play::play(app);
    }
}

/// "Play a recorded meet": Choose recording, the file's name, the speed, Play / Stop.
fn recording_rows(app: &App) -> Vec<El> {
    let r = &app.lc.rec;
    let file = match r.file_name() {
        Some(n) => label(n, theme::mono(14.0, 400.0), TEXT).key("rec-file").truncate().shrink(),
        None => label("No recording chosen", theme::sans(14.0, 400.0), DIM).key("rec-file").truncate().shrink(),
    };
    let speed_names: Vec<String> = SPEEDS.iter().map(|s| lc_play::speed_text(*s)).collect();
    let choices: Vec<Choice<'_>> =
        SPEEDS.iter().zip(&speed_names).map(|(s, n)| Choice { name: n.as_str(), selected: (r.speed - s).abs() < 1e-9, on_bg: TEXT }).collect();
    let speed = segmented_by("rec-speed", "Playback speed", &choices, |a: &mut App, i, _: &mut Tx| {
        if let Some(s) = SPEEDS.get(i) {
            a.lc.rec.speed = *s;
        }
    });
    let play = if r.opening() {
        form_button("rec-play", "Opening...", false, None)
    } else if r.playing() {
        form_button("rec-play", "Stop", false, Some(play_pressed))
    } else if let Some(why) = crate::rehearsal::refused(app) {
        form_button("rec-play", "Play", false, None).description(why)
    } else {
        form_button("rec-play", "Play", r.path.is_some(), r.path.is_some().then_some(play_pressed as fn(&mut App, &mut Tx)))
    };
    let refused = (!r.playing()).then(|| crate::rehearsal::refused(app)).flatten();
    let state = match (&r.error, r.playing(), r.ended) {
        (_, false, _) if refused.is_some() => refused.map(|why| status_line("rec-status", Link::Warn, why)),
        (Some(e), _, _) => Some(status_line("rec-status", Link::Down, e)),
        (None, true, true) => Some(status_line("rec-status", Link::Warn, "Played to its end. Stop clears the meet.")),
        (None, true, false) => Some(status_line("rec-status", Link::Warn, &format!("Playing at {}. Not live.", lc_play::speed_text(r.speed)))),
        (None, false, _) => None,
    };
    let mut controls = row().gap(16.0).center_y().flex_wrap().child(play);
    if let Some(s) = state {
        controls = controls.child(s.shrink());
    }
    let mut speed_row = row().gap(12.0).center_y().flex_wrap().child(speed);
    if r.playing() {
        speed_row = speed_row.child(label("A new speed applies the next time you press Play.", theme::sans(12.0, 400.0), DIM).wrap().shrink());
    }
    let note = "Plays a meet recorded from LiftingCast through the same path as a live one. Starting it ends a LiftingCast connection or the demo meet. Not kept between runs.";
    vec![
        form_row(
            "Play a recorded meet",
            FORM_LABEL_W,
            row().gap(12.0).center_y().child(form_button("rec-choose", "Choose recording", false, Some(lc_play::choose))).child(file),
            false,
        ),
        form_row("Speed", FORM_LABEL_W, speed_row, true),
        form_row_blank(FORM_LABEL_W, controls),
        form_row_blank(FORM_LABEL_W, label(note, theme::sans(12.0, 400.0), DIM).key("rec-note").wrap()).pt(0.0),
    ]
}

fn rehearse_pressed(app: &mut App, tx: &mut Tx) {
    if crate::rehearsal::running(app) {
        crate::rehearsal::stop(app, tx.clock());
    } else {
        crate::rehearsal::start(app, tx.clock());
    }
}

/// "Rehearse with this meet's roster": Start / Stop (`rehearsal.rs`). Enabled while a
/// LiftingCast meet is connected and its roster has flights.
fn rehearsal_rows(app: &App) -> [El; 2] {
    let on = crate::rehearsal::running(app);
    let button = if on {
        form_button("rehearse", "Stop rehearsal", false, Some(rehearse_pressed))
    } else if let Some(why) = crate::rehearsal::refused(app) {
        form_button("rehearse", "Rehearse with this meet's roster", false, None).description(why)
    } else if crate::rehearsal::available(app) {
        form_button("rehearse", "Rehearse with this meet's roster", false, Some(rehearse_pressed))
    } else {
        form_button("rehearse", "Rehearse with this meet's roster", false, None).description("Connect a LiftingCast meet whose roster has flights first.")
    };
    let mut controls = row().gap(16.0).center_y().flex_wrap().child(button);
    if on {
        controls = controls.child(status_line("rehearse-status", Link::Warn, "Rehearsing. Simulated lifting, not live.").shrink());
    } else if let Some(why) = crate::rehearsal::refused(app) {
        controls = controls.child(status_line("rehearse-refused", Link::Warn, why).shrink());
    }
    let note = "Simulated lifting over the connected meet's real lifters, flights and divisions, with what viewers would see. LiftingCast keeps running; its attempts are set aside until you stop. Nothing is written anywhere.";
    [
        form_row("Rehearsal", FORM_LABEL_W, controls, true),
        form_row_blank(FORM_LABEL_W, label(note, theme::sans(12.0, 400.0), DIM).key("rehearse-note").wrap()).pt(0.0),
    ]
}

/// "Practice without a meet": the demo meet, a rehearsal on the real roster and a recorded meet.
pub fn practice_section(app: &App) -> El {
    let mut s = form_section("demo-meet-section");
    for r in demo_rows(app) {
        s = s.child(r);
    }
    for r in auto_test_rows(app) {
        s = s.child(r);
    }
    for r in rehearsal_rows(app) {
        s = s.child(r);
    }
    for r in recording_rows(app) {
        s = s.child(r);
    }
    s
}
