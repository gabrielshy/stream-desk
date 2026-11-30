//! The Lifters tab's "Registration list" block (`registration.rs`): the list in use (file, when
//! imported, rows matched, lifters with a birth date), "Import a spreadsheet", "Fetch meet
//! histories" (with its statement, progress and Cancel), "Delete registration data", the import
//! preview with its column and date-order choices, and the rows not matched to the roster.
//! Outside the preview only birth YEARS are shown.

use rune::{El, Tx, col, row};
use sd_attempt::registration::{Birth, Order, Row};
use sd_model::Link;

use crate::registration::{self, PREVIEW_ROWS};
use crate::state::App;
use crate::theme::{self, AMBER, DIM, RULE, TEXT};
use crate::ui::widgets::{Choice, FORM_LABEL_W_NARROW, form_button, form_button_by, form_row, form_row_blank, label, picker_tx, segmented_by, status_line};

/// The caption under the block.
pub const PRIVACY: &str = "Birth dates stay on this computer, in a file of their own, and are deleted 30 days after the meet. They are never sent anywhere; the tab shows the birth year only.";

fn import(app: &mut App, tx: &mut Tx) {
    registration::import_pressed(app, tx);
}

fn delete(app: &mut App, tx: &mut Tx) {
    registration::delete(app, tx.clock());
}

fn ask_fetch(app: &mut App, _: &mut Tx) {
    app.lifters.registration.confirming = true;
}

fn start_fetch(app: &mut App, _: &mut Tx) {
    registration::start_fetch(app);
}

fn cancel_fetch(app: &mut App, _: &mut Tx) {
    registration::cancel_fetch(app);
}

fn confirm(app: &mut App, tx: &mut Tx) {
    registration::confirm(app, tx.clock());
}

fn cancel(app: &mut App, _: &mut Tx) {
    registration::cancel_preview(app);
}

/// "2008-03-12" (the preview only).
fn date_text(b: Birth) -> String {
    match b {
        Birth::Day(d) => {
            let (y, m, dd) = d.ymd();
            format!("{y:04}-{m:02}-{dd:02}")
        }
        Birth::Year(y) => format!("{y} (year only)"),
    }
}

fn caption(text: &str) -> El {
    form_row_blank(FORM_LABEL_W_NARROW, label(text, theme::sans(12.0, 400.0), DIM).wrap())
}

pub fn block(app: &App) -> El {
    let r = &app.lifters.registration;
    let mut c = col().key("registration").w_full().pt(8.0).pb(10.0).gap(2.0);
    if let Some(s) = &r.saved {
        let (m, unmatched) = registration::matches(app);
        let born = m.values().filter(|i| s.rows.get(**i).is_some_and(|g| g.birth.is_some())).count();
        c = c
            .child(form_row("File", FORM_LABEL_W_NARROW, label(s.file.clone(), theme::mono(13.0, 400.0), TEXT).key("registration-file").truncate(), false))
            .child(form_row("Imported", FORM_LABEL_W_NARROW, label(s.imported.clone(), theme::sans(14.0, 400.0), TEXT), false))
            .child(form_row("Rows matched", FORM_LABEL_W_NARROW, label(format!("{} of {} rows matched to the roster, {} not matched", m.len(), s.rows.len(), unmatched.len()), theme::sans(14.0, 400.0), TEXT).key("registration-matched").wrap(), false))
            .child(form_row("Birth dates", FORM_LABEL_W_NARROW, label(format!("{born} lifters have a birth date"), theme::sans(14.0, 400.0), TEXT).key("registration-born"), false));
    }
    let busy = r.reading || r.fetching() || r.preview.is_some();
    let fetchable = r.saved.is_some() && !busy && !r.confirming && !registration::to_fetch(app).is_empty();
    let fetch_b = if fetchable {
        form_button("registration-fetch", "Fetch meet histories", false, Some(ask_fetch))
    } else {
        let why = if r.saved.is_none() { "Import a registration list with birth dates first." } else { "No lifter with a birth date and a profile needs one." };
        form_button("registration-fetch", "Fetch meet histories", false, None).description(why)
    };
    let mut buttons = row().gap(8.0).flex_wrap().child(form_button("registration-import", "Import a spreadsheet", false, (!busy).then_some(import as fn(&mut App, &mut Tx)))).child(fetch_b);
    if r.saved.is_some() {
        buttons = buttons.child(form_button("registration-delete", "Delete registration data", false, (!busy).then_some(delete as fn(&mut App, &mut Tx))));
    }
    c = c.child(if r.saved.is_some() { form_row_blank(FORM_LABEL_W_NARROW, buttons).pt(6.0) } else { form_row("No list yet", FORM_LABEL_W_NARROW, buttons, false) });
    if r.confirming {
        let text = registration::statement(app);
        c = c.child(form_row_blank(
            FORM_LABEL_W_NARROW,
            col()
                .key("registration-confirm")
                .w_full()
                .padding(12.0)
                .gap(10.0)
                .radius(theme::RADIUS)
                .border(1.0, AMBER)
                .child(label(text.as_str(), theme::sans(14.0, 400.0), TEXT).key("registration-confirm-text").role("status").label(text.as_str()).wrap())
                .child(row().gap(8.0).child(form_button("registration-fetch-start", "Start", true, Some(start_fetch))).child(form_button("registration-fetch-cancel", "Cancel", false, Some(cancel_fetch)))),
        ));
    } else if let Some((done, total)) = r.progress {
        let text = format!("Fetching meet histories: {done} of {total} done.");
        c = c.child(form_row_blank(FORM_LABEL_W_NARROW, row().gap(12.0).center_y().child(status_line("registration-progress", Link::Warn, &text).shrink()).child(form_button("registration-fetch-cancel", "Cancel", false, Some(cancel_fetch)))));
    }
    if let Some((fine, m)) = &r.message {
        c = c.child(form_row_blank(FORM_LABEL_W_NARROW, status_line("registration-message", if *fine { Link::Ok } else { Link::Warn }, m)));
    }
    if let Some(p) = preview(app) {
        c = c.child(p);
    }
    if let Some(n) = not_matched(app) {
        c = c.child(n);
    }
    if r.saved.is_some() || r.preview.is_some() {
        c = c.child(caption(PRIVACY));
    }
    c
}

/// The header's columns as picker options, with "None".
fn options(header: &[String]) -> Vec<(String, String)> {
    let mut o = vec![("none".to_string(), "None".to_string())];
    o.extend(header.iter().enumerate().map(|(i, h)| (i.to_string(), if h.trim().is_empty() { format!("Column {}", i + 1) } else { h.trim().to_string() })));
    o
}

fn shown(o: &[(String, String)], i: Option<usize>) -> (String, String) {
    let id = i.map_or_else(|| "none".to_string(), |i| i.to_string());
    let title = o.iter().find(|(k, _)| *k == id).map_or_else(|| "None".to_string(), |(_, t)| t.clone());
    (id, title)
}

/// The import preview, before anything is applied.
fn preview(app: &App) -> Option<El> {
    let p = app.lifters.registration.preview.as_ref()?;
    let header = p.table.first().cloned().unwrap_or_default();
    let opts = options(&header);
    let (name_id, name_t) = shown(&opts, p.cols.name.or(p.cols.last));
    let (birth_id, birth_t) = shown(&opts, p.cols.birth.or(p.cols.year));
    let name = picker_tx("registration-name-col", "Name column", &name_t, &opts, &name_id, |a: &mut App, id: &str, _: &mut Tx| {
        let i = id.parse::<usize>().ok();
        registration::change_preview(a, |c, _| {
            c.name = i;
            c.first = None;
            c.last = None;
        });
    });
    let birth = picker_tx("registration-birth-col", "Birth date column", &birth_t, &opts, &birth_id, |a: &mut App, id: &str, _: &mut Tx| {
        let i = id.parse::<usize>().ok();
        registration::change_preview(a, |c, _| {
            c.birth = i;
            c.year = None;
        });
    });
    let order = segmented_by(
        "registration-order",
        "Date order",
        &[Choice { name: "Month first", selected: p.order == Order::MonthFirst, on_bg: TEXT }, Choice { name: "Day first", selected: p.order == Order::DayFirst, on_bg: TEXT }],
        |a: &mut App, i, _: &mut Tx| registration::change_preview(a, |_, o| *o = if i == 1 { Order::DayFirst } else { Order::MonthFirst }),
    );
    let ok = p.rows.iter().filter(|r| matches!(r, Row::Ok(_))).count();
    let matched = registration::preview_matched(app, p);
    let order_note = if p.settled { "Read from the data." } else { "No row settles the order: read as month first (M/D/YYYY). Check the dates below." };
    let taken: Vec<String> = [("sex", p.cols.sex), ("state", p.cols.state), ("team", p.cols.team), ("weight class", p.cols.class), ("division", p.cols.division), ("member number", p.cols.member)]
        .iter()
        .filter_map(|(w, i)| i.and_then(|i| header.get(i)).map(|h| format!("{w}: {}", h.trim())))
        .collect();
    let mut list = col().key("registration-preview-rows").role("list").label("First rows as read").gap(4.0);
    for r in p.rows.iter().take(PREVIEW_ROWS) {
        list = list.child(match r {
            Row::Ok(g) => label(format!("Row {}: {}, born {}", g.row, g.name, g.birth.map_or_else(|| "no date".to_string(), date_text)), theme::mono(13.0, 400.0), TEXT).wrap(),
            Row::Rejected(n, name, why) => label(format!("Row {n}: {name}: not used, {why}"), theme::mono(13.0, 400.0), AMBER).wrap(),
        });
    }
    let rejected: Vec<String> = p.rows.iter().filter_map(|r| if let Row::Rejected(n, _, why) = r { Some(format!("row {n}: {why}")) } else { None }).take(3).collect();
    let mut c = col()
        .key("registration-preview")
        .w_full()
        .mt(8.0)
        .py(10.0)
        .gap(2.0)
        .border_sides([1.0, 0.0, 1.0, 0.0], RULE)
        .child(form_row("Preview", FORM_LABEL_W_NARROW, label(format!("{}: {} rows, {ok} read, {matched} match the roster", p.file, p.rows.len()), theme::sans(14.0, 600.0), TEXT).key("registration-preview-summary").wrap(), false))
        .child(form_row("Name column", FORM_LABEL_W_NARROW, name, true))
        .child(form_row("Birth date column", FORM_LABEL_W_NARROW, birth, true))
        .child(form_row("Date order", FORM_LABEL_W_NARROW, row().child(order), true))
        .child(caption(order_note).key("registration-order-note"));
    if !taken.is_empty() {
        c = c.child(form_row("Also read", FORM_LABEL_W_NARROW, label(taken.join(" · "), theme::sans(13.0, 400.0), DIM).wrap(), false));
    }
    c = c.child(form_row("First rows", FORM_LABEL_W_NARROW, list, false));
    if !rejected.is_empty() {
        c = c.child(caption(&format!("Not used: {}.", rejected.join("; "))));
    }
    Some(c.child(form_row_blank(FORM_LABEL_W_NARROW, row().gap(8.0).child(form_button("registration-confirm-import", "Confirm import", true, Some(confirm))).child(form_button("registration-cancel-import", "Cancel", false, Some(cancel))))))
}

/// The rows that match no roster lifter, or a name two lifters share: assign or skip.
fn not_matched(app: &App) -> Option<El> {
    let s = app.lifters.registration.saved.as_ref()?;
    let (_, unmatched) = registration::matches(app);
    if unmatched.is_empty() {
        return None;
    }
    let roster = crate::lifters::roster(app).map(crate::lifters::lifters_of).unwrap_or_default();
    let opts: Vec<(String, String)> = roster.iter().map(|e| (e.lifter_id.clone(), format!("{}, {}", e.name, e.team))).collect();
    let mut list = col().key("registration-unmatched").role("list").label("Not matched").w_full().gap(1.0);
    for (k, i) in unmatched.iter().take(12).enumerate() {
        let Some(g) = s.rows.get(*i) else { continue };
        let n = g.row;
        let assign = picker_tx(&format!("registration-assign-{k}"), "Assign to", "Assign to a lifter", &opts, "", move |a: &mut App, id: &str, tx: &mut Tx| registration::assign(a, n, Some(id), tx.clock())).max_w(220.0);
        let skip = form_button_by(&format!("registration-skip-{k}"), "Skip", false, move |a: &mut App, tx: &mut Tx| registration::assign(a, n, None, tx.clock()));
        list = list.child(
            row()
                .role("listitem")
                .label(g.name.as_str())
                .w_full()
                .py(4.0)
                .gap(10.0)
                .center_y()
                .child(label(format!("Row {n}: {}", g.name), theme::sans(14.0, 400.0), TEXT).truncate().w(0.0).grow(1.0))
                .child(assign)
                .child(skip),
        );
    }
    if unmatched.len() > 12 {
        list = list.child(label(format!("and {} more", unmatched.len() - 12), theme::sans(12.0, 400.0), DIM));
    }
    Some(form_row("Not matched", FORM_LABEL_W_NARROW, list, false).pt(8.0))
}
