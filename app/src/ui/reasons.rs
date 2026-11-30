//! The Automation tab's "No-lift reasons" section (`reasons.rs`): the rule "Show why a lift was
//! turned down" (Off | On), the federation whose wording is the starting point, and a 3 x 3 grid
//! of the labels a theme pack prints (squat, bench, deadlift by red, blue, yellow card), each at
//! most 28 characters with a live count. "Reset to the preset's wording" puts every label back.
//! The details for commentators are read-only: "Show the commentators' details" lists them.

use rune::{El, Tx, col, edit_access, row};
use sd_model::{Card, Lift};
use sd_settings::reasons::{LABEL_MAX, Preset};

use crate::state::App;
use crate::theme::{self, DIM, GREEN, RULE, TEXT};
use crate::ui::cards;
use crate::ui::widgets::{Choice, FORM_PAD, form_button, form_button_by, label, segmented_by, text_field};

/// Width of the lift names at the left of the grid.
const LIFT_W: f32 = 120.0;

/// "Show why a lift was turned down": the cells of one Automation rule row.
pub fn rule_cells(app: &App) -> [El; 4] {
    let on = app.reasons.table.show;
    let ink = if on { TEXT } else { DIM };
    let sw = segmented_by(
        "rule-no-lift-reasons",
        "Show why a lift was turned down",
        &[Choice { name: "Off", selected: !on, on_bg: TEXT }, Choice { name: "On", selected: on, on_bg: GREEN }],
        |a: &mut App, i, _: &mut Tx| crate::reasons::set_show(a, i == 1),
    );
    let does = if on {
        "Sends each referee's cards with the lights, and for a no-lift the reasons worded below. The commentator page shows the details."
    } else {
        "Sends the lights only: no card and no reason reaches the overlay."
    };
    [
        label("Show why a lift was turned down", theme::sans(14.0, 600.0), ink).wrap(),
        label(does, theme::sans(14.0, 400.0), ink).wrap().key("rule-no-lift-reasons-does"),
        label("With the lights", theme::sans(14.0, 400.0), ink).wrap(),
        row().w_full().child(sw.grow(1.0)),
    ]
}

fn preset_row(app: &App) -> El {
    let now = app.reasons.table.preset;
    let choices: Vec<Choice<'_>> = Preset::ALL.iter().map(|p| Choice { name: p.name(), selected: *p == now, on_bg: TEXT }).collect();
    row()
        .key("no-lift-preset-row")
        .w_full()
        .px(FORM_PAD)
        .py(8.0)
        .gap(16.0)
        .center_y()
        .flex_wrap()
        .child(label("Rules of", theme::sans(14.0, 400.0), DIM).w(LIFT_W).a11y_hidden())
        .child(segmented_by("no-lift-preset", "Rules of", &choices, |a: &mut App, i, _: &mut Tx| {
            if let Some(p) = Preset::ALL.get(i) {
                crate::reasons::set_preset(a, *p);
            }
        }))
        .child(label("Labels you changed stay as you wrote them.", theme::sans(13.0, 400.0), DIM).wrap().shrink())
}

fn card_head(card: Card) -> El {
    let name = match card {
        Card::Red => "Red card",
        Card::Blue => "Blue card",
        Card::Yellow => "Yellow card",
    };
    row()
        .gap(8.0)
        .center_y()
        .child(cards::chip(&format!("no-lift-head-{}", card.word()), card).a11y_hidden())
        .child(label(name, theme::sans(12.0, 400.0), DIM))
        .w(0.0)
        .grow(1.0)
        .min_w(0.0)
}

fn cell(app: &App, li: usize, ci: usize, lift: Lift, card: Card) -> El {
    let edit = &app.reasons.labels[li][ci];
    let n = edit.text.chars().count();
    let name = format!("{} {} card label", lift.label(), card.word());
    let key = format!("no-lift-{}-{}", lift.label().to_lowercase(), card.word());
    let field = text_field(&key, &name, edit, "Label", false, edit_access(move |a: &mut App| a.reasons.field_mut(li, ci)))
        .on_input_change(|a: &mut App, _: &mut Tx| crate::reasons::edited(a))
        .py(8.0);
    let count = label(format!("{n}/{LABEL_MAX}"), theme::mono(12.0, 400.0), if n >= LABEL_MAX { theme::AMBER } else { DIM }).key(format!("{key}-count"));
    col().w(0.0).grow(1.0).min_w(0.0).gap(4.0).child(field).child(row().w_full().justify_end().child(count))
}

fn grid(app: &App) -> El {
    let mut g = col().key("no-lift-grid").role("table").label("No-lift labels").w_full().px(FORM_PAD).py(8.0).gap(8.0);
    let mut head = row().w_full().gap(12.0).child(el_w(LIFT_W));
    for c in Card::ALL {
        head = head.child(card_head(c));
    }
    g = g.child(head);
    for (li, lift) in Lift::ALL.into_iter().enumerate() {
        let mut r = row().key(format!("no-lift-row-{}", lift.label().to_lowercase())).w_full().gap(12.0).child(label(lift.label(), theme::sans(14.0, 600.0), TEXT).w(LIFT_W).pt(8.0));
        for (ci, card) in Card::ALL.into_iter().enumerate() {
            r = r.child(cell(app, li, ci, lift, card));
        }
        g = g.child(r);
    }
    g
}

fn el_w(w: f32) -> El {
    rune::el().w(w).a11y_hidden()
}

fn reset(app: &mut App, _: &mut Tx) {
    crate::reasons::reset(app);
}

fn details(app: &App) -> El {
    let t = &app.reasons.table;
    let mut list = col().key("no-lift-details").role("list").label("Details for commentators").w_full().px(FORM_PAD).pb(12.0).gap(6.0);
    for lift in Lift::ALL {
        for card in Card::ALL {
            let (l, d) = crate::reasons::text(t, lift, card);
            list = list.child(
                row()
                    .role("listitem")
                    .w_full()
                    .gap(12.0)
                    .child(row().w(LIFT_W).gap(8.0).center_y().child(cards::chip(&format!("no-lift-detail-{}-{}", lift.label().to_lowercase(), card.word()), card).a11y_hidden()).child(label(lift.label(), theme::sans(13.0, 400.0), DIM)))
                    .child(label(format!("{l}. {d}"), theme::sans(13.0, 400.0), TEXT).wrap().grow(1.0).shrink().min_w(0.0)),
            );
        }
    }
    list
}

/// The section's body under the rule row: preset, grid, buttons and the details when open.
pub fn body(app: &App) -> El {
    let r = &app.reasons;
    let reset_btn = if crate::reasons::edited_here(app) {
        form_button("no-lift-reset", "Reset to the preset's wording", false, Some(reset))
    } else {
        form_button("no-lift-reset", "Reset to the preset's wording", false, None).description("The preset's wording is shown.")
    };
    let toggle = form_button_by("no-lift-details-toggle", if r.details_open { "Hide the commentators' details" } else { "Show the commentators' details" }, false, |a: &mut App, _: &mut Tx| {
        a.reasons.details_open = !a.reasons.details_open;
    });
    let mut out = col()
        .key("no-lift-reasons")
        .w_full()
        .border_sides([1.0, 0.0, 0.0, 0.0], RULE)
        .child(preset_row(app))
        .child(grid(app))
        .child(row().w_full().px(FORM_PAD).pb(12.0).gap(8.0).flex_wrap().child(reset_btn).child(toggle));
    if r.details_open {
        out = out.child(details(app));
    }
    out
}
