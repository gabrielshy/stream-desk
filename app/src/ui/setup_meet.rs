//! Blocks of the Meet setup tab's right column, split from `setup.rs`: the sponsor names and
//! logos (editable, `sponsors.rs`), the commentator page (`commentary.rs`) and "This computer" (the
//! settings export and import, `settings_io.rs`).

use rune::{El, Tx, col, edit_access, row};
use sd_model::Link;

use crate::commentary::{self, State};
use crate::state::App;
use crate::theme::{self, AMBER, DIM, GREEN, TEXT};
use crate::ui::widgets::{Choice, FORM_LABEL_W_NARROW, FORM_PAD, form_button, form_button_by, form_row, form_row_blank, label, segmented_by, status_line, text_field, value_box};

fn caption(text: &str) -> El {
    label(text, theme::sans(12.0, 400.0), DIM).wrap().px(FORM_PAD)
}

fn add_sponsor(app: &mut App, _: &mut Tx) {
    crate::sponsors::add_row(app);
}

fn reset_sponsors(app: &mut App, _: &mut Tx) {
    crate::sponsors::reset(app);
}

/// One editable row per sponsor, then Add sponsor and Reset to the pack's names.
pub fn sponsors(app: &App) -> El {
    let mut rows = col().key("pack-sponsors").role("list").label("Sponsors").w_full().px(FORM_PAD).py(14.0).gap(8.0);
    if app.packs.active.is_none() {
        return rows.child(label("No sponsors read yet.", theme::sans(14.0, 400.0), DIM));
    }
    let list = &app.sponsors.rows;
    if list.is_empty() {
        rows = rows.child(label("No sponsor names. The sponsor card stays empty.", theme::sans(14.0, 400.0), DIM).key("sponsors-none"));
    }
    for (i, edit) in list.iter().enumerate() {
        let name = format!("Sponsor {}", i + 1);
        let field = text_field(&format!("sponsor-{i}"), &name, edit, "Sponsor name", false, edit_access(move |a: &mut App| a.sponsors.row_mut(i)))
            .on_input_change(|a: &mut App, _: &mut Tx| crate::sponsors::edited(a));
        let mut r = row().role("listitem").label(name.as_str()).w_full().gap(8.0).center_y().child(field.grow(1.0).shrink().min_w(0.0));
        // A fixed slot, so every field is as wide whether or not it is tagged.
        let mut tag = row().w(76.0).center_y();
        if crate::sponsors::is_placeholder(app, &edit.text) {
            tag = tag.child(label("Placeholder", theme::sans(12.0, 500.0), AMBER).key(format!("sponsor-{i}-placeholder")));
        }
        r = r.child(tag).child(logo_controls(app, i));
        r = r.child(form_button_by(&format!("sponsor-{i}-remove"), "Remove", false, move |a: &mut App, _: &mut Tx| crate::sponsors::remove_row(a, i)));
        rows = rows.child(r);
    }
    // The logo warnings and problems as lines under the rows, so the rows keep their height.
    for i in (0..list.len()).filter(|i| crate::sponsors::opaque(app, *i)) {
        let text = format!("Sponsor {}: {}", i + 1, crate::sponsors::OPAQUE_WARNING);
        rows = rows.child(status_line(&format!("sponsor-{i}-logo-warning"), Link::Warn, &text));
    }
    if let Some(why) = &app.sponsors.problem {
        rows = rows.child(status_line("sponsor-logo-problem", Link::Down, &format!("Logo not set. {why}")));
    }
    let full = list.len() >= crate::sponsors::MAX_NAMES;
    let add = if full { form_button("sponsor-add", "Add sponsor", false, None).description("20 names at most.") } else { form_button("sponsor-add", "Add sponsor", false, Some(add_sponsor)) };
    let reset = if crate::sponsors::edited_here(app) {
        form_button("sponsor-reset", "Reset to the pack's names", false, Some(reset_sponsors))
    } else {
        form_button("sponsor-reset", "Reset to the pack's names", false, None).description("The pack's names are shown.")
    };
    rows.child(row().w_full().pt(4.0).gap(8.0).flex_wrap().child(add).child(reset))
}

/// A row's logo: a fixed slot for its state ("Logo set", amber when the image has no transparent
/// pixel, its warning then under the rows; "Reading..."), then "Logo..." to choose one, or "Clear"
/// once set. Both buttons are as wide, so every row's name field is too.
fn logo_controls(app: &App, i: usize) -> El {
    let s = &app.sponsors;
    let reading = s.reading();
    let mut state = row().w(LOGO_STATE_W).center_y();
    let note = if reading == Some(i) {
        Some(("Reading...", DIM))
    } else if crate::sponsors::opaque(app, i) {
        Some(("Logo set", AMBER))
    } else if s.logo(i).is_some() {
        Some(("Logo set", DIM))
    } else {
        None
    };
    if let Some((text, color)) = note {
        state = state.child(label(text, theme::sans(12.0, 500.0), color).key(format!("sponsor-{i}-logo-state")));
    }
    let button = if s.logo(i).is_some() {
        form_button_by(&format!("sponsor-{i}-logo-clear"), "Clear", false, move |a: &mut App, _: &mut Tx| crate::sponsors::clear_logo(a, i)).label("Clear logo")
    } else if s.dir.is_none() || reading.is_some() {
        let why = if s.dir.is_none() { "There is no folder to keep logos in on this computer." } else { "A logo is being read." };
        form_button(&format!("sponsor-{i}-logo"), "Logo...", false, None).description(why)
    } else {
        form_button_by(&format!("sponsor-{i}-logo"), "Logo...", false, move |a: &mut App, tx: &mut Tx| crate::sponsors::choose_pressed(a, i, tx)).label("Choose a logo")
    };
    row().gap(8.0).center_y().child(state).child(button.w(LOGO_BUTTON_W))
}

/// The logo state slot and button widths in a sponsor row.
const LOGO_STATE_W: f32 = 62.0;
const LOGO_BUTTON_W: f32 = 76.0;

/// The caption under the sponsors.
pub fn sponsors_caption(app: &App) -> Option<El> {
    app.packs.active.as_ref()?;
    let mut text = "Shown in turn on the sponsor card. Up to 20 names of up to 60 characters; empty rows are skipped.".to_string();
    if crate::sponsors::placeholders_shown(app) {
        text.push_str(" Replace the placeholder names before the stream starts.");
    }
    Some(caption(&text).key("sponsors-caption").pb(18.0))
}

fn confirm_import(app: &mut App, tx: &mut Tx) {
    crate::settings_io::confirm(app, tx.clock());
}

fn cancel_import(app: &mut App, _: &mut Tx) {
    crate::settings_io::cancel(app);
}

/// "This computer": Export settings and Import settings (`settings_io.rs`), the check of a file
/// being imported (what would change, Confirm import or Cancel) or the last result, and the
/// caption saying what is not exported.
pub fn this_computer(app: &App) -> El {
    let t = &app.transfer;
    let on = |f: fn(&mut App, &mut Tx)| (!t.busy() && t.pending.is_none()).then_some(f);
    let buttons = row()
        .gap(8.0)
        .flex_wrap()
        .child(form_button("settings-export", "Export settings", false, on(crate::settings_io::export_pressed)))
        .child(form_button("settings-import", "Import settings", false, on(crate::settings_io::import_pressed)));
    let mut block = col().key("this-computer").w_full().px(FORM_PAD).py(14.0).gap(10.0).child(buttons);
    if let Some(p) = &t.pending {
        block = block.child(label(p.summary.as_str(), theme::sans(14.0, 400.0), TEXT).key("import-summary").wrap()).child(
            row()
                .gap(8.0)
                .child(form_button("import-confirm", "Confirm import", true, Some(confirm_import)))
                .child(form_button("import-cancel", "Cancel", false, Some(cancel_import))),
        );
    } else if let Some((link, line)) = &t.status {
        block = block.child(status_line("settings-transfer-status", *link, line));
    }
    block.child(label(crate::settings_io::CAPTION, theme::sans(12.0, 400.0), DIM).key("settings-transfer-caption").wrap())
}

fn copy_address(app: &mut App, tx: &mut Tx) {
    if let State::On(list) = &app.commentary.state
        && !list.is_empty()
    {
        let text = list.iter().map(|a| commentary::url(*a)).collect::<Vec<_>>().join("\n");
        tx.copy(text);
        app.say("Commentator page address copied.");
    }
}

/// "Commentator page": Off | On, the address to type into a tablet, the viewers and the caption.
pub fn commentary_block(app: &App) -> El {
    let c = &app.commentary;
    let switch = segmented_by(
        "commentary",
        "Commentator page",
        &[Choice { name: "Off", selected: !c.on, on_bg: TEXT }, Choice { name: "On", selected: c.on, on_bg: GREEN }],
        |a: &mut App, i, _: &mut Tx| commentary::set(a, i == 1),
    );
    let mut block = col().key("commentary-block").w_full().pt(12.0).pb(16.0).child(form_row("Commentator page", FORM_LABEL_W_NARROW, row().child(switch), true));
    if c.on {
        match &c.state {
            State::On(list) if !list.is_empty() => {
                let mut boxes = col().gap(6.0).w_full();
                for (i, a) in list.iter().enumerate() {
                    let b = value_box(&format!("commentary-url-{i}"), "Address for a tablet", &commentary::url(*a));
                    boxes = boxes.child(if i == 0 { row().w_full().gap(6.0).child(b).child(form_button("commentary-copy", "Copy", false, Some(copy_address))) } else { row().w_full().child(b) });
                }
                block = block.child(form_row("Address for a tablet", FORM_LABEL_W_NARROW, boxes, true));
                let viewers = match c.clients {
                    0 => "None connected".to_string(),
                    1 => "1 connected".to_string(),
                    n => format!("{n} connected"),
                };
                let link = if c.clients > 0 { Link::Ok } else { Link::Unknown };
                block = block.child(form_row("Viewers", FORM_LABEL_W_NARROW, status_line("commentary-viewers", link, &viewers), false));
            }
            State::On(_) => block = block.child(form_row_blank(FORM_LABEL_W_NARROW, status_line("commentary-status", Link::Warn, "Connect this computer to a network first."))),
            State::Starting => block = block.child(form_row_blank(FORM_LABEL_W_NARROW, status_line("commentary-status", Link::Warn, "Starting."))),
            State::Failed(why) => {
                let text = format!("{} Switch it Off and On to try again.", why);
                block = block.child(form_row_blank(FORM_LABEL_W_NARROW, status_line("commentary-status", Link::Down, &text)));
            }
            State::Off => {}
        }
    }
    block.child(caption(commentary::CAPTION).key("commentary-caption").pt(6.0))
}
