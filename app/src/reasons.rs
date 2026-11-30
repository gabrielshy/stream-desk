//! "No-lift reasons" (Automation tab): the app's table of what each referee card means per lift
//! (`sd_settings::reasons`), and what is built from it.
//!
//! * The overlay: `state.decision` and `last.decision` ([`decision`]); with "Show why a lift was
//!   turned down" Off every `refs[].cards` and `reasons` is sent empty.
//! * The desk's own records, whatever the rule (it is about the overlay): the Now dock's reason
//!   line, the activity log's "No lift." line, `lifts.csv` and `timestamps-by-lifter.txt`, all
//!   from [`words`]: "Depth: left, head. Lockout, bounce or bar dip: right."
//!
//! Labels are edited in the Automation tab's 3 x 3 grid ([`Reasons::labels`], at most
//! [`LABEL_MAX`] characters, cut as they are typed); the details for commentators are read-only
//! and follow the federation preset. The table is saved with the settings (`persist.rs`) and in
//! the settings export.

use rune::TextEdit;
use sd_core::contract::Decision;
use sd_model::{Card, Lift, RefCall, Verdict};
use sd_settings::reasons::{LABEL_MAX, NoLiftReasons, Preset};

use crate::state::App;

pub struct Reasons {
    /// The saved setting; labels are copied in from [`Reasons::labels`] as they are typed.
    pub table: NoLiftReasons,
    /// The grid's fields: squat, bench, deadlift by red, blue, yellow.
    pub labels: [[TextEdit; 3]; 3],
    /// "Details for commentators" is open.
    pub details_open: bool,
}

fn fields(t: &NoLiftReasons) -> [[TextEdit; 3]; 3] {
    Lift::ALL.map(|l| Card::ALL.map(|c| TextEdit::new(t.of(l).of(c).label.clone())))
}

impl Reasons {
    pub fn new() -> Reasons {
        Reasons::from(NoLiftReasons::default())
    }

    pub fn from(table: NoLiftReasons) -> Reasons {
        let labels = fields(&table);
        Reasons { table, labels, details_open: false }
    }

    pub fn field_mut(&mut self, lift: usize, card: usize) -> &mut TextEdit {
        &mut self.labels[lift.min(2)][card.min(2)]
    }
}

/// (label, detail) for a card on a lift, from the table.
pub fn text(t: &NoLiftReasons, lift: Lift, card: Card) -> (String, String) {
    t.text(lift, card)
}

/// `decision` for the overlay: see `sd_core::contract::Decision::new`.
pub fn decision(app: &App, lift: Lift, result: Verdict, lights: [Verdict; 3], calls: Option<&[RefCall; 3]>) -> Decision {
    let t = &app.reasons.table;
    Decision::new(lift, result, lights, calls, t.show, &|l, c| text(t, l, c))
}

/// "Depth: left, head. Lockout, bounce or bar dip: right." for the red-light referees' cards;
/// empty when the lift was good or no card is known.
pub fn words(t: &NoLiftReasons, lift: Lift, calls: Option<&[RefCall; 3]>) -> String {
    let Some(c) = calls else { return String::new() };
    let lights = c.map(|c| if c.good { Verdict::Good } else { Verdict::Bad });
    let good = lights.iter().filter(|v| **v == Verdict::Good).count() >= 2;
    let result = if good { Verdict::Good } else { Verdict::Bad };
    let d = Decision::new(lift, result, lights, Some(c), true, &|l, k| text(t, l, k));
    d.reasons.iter().map(|r| format!("{}: {}.", r.label, r.refs.iter().map(|p| p.word()).collect::<Vec<_>>().join(", "))).collect::<Vec<_>>().join(" ")
}

/// One referee's cards for the spreadsheet: "red", "red, blue", or empty.
pub fn cards_cell(c: &RefCall) -> String {
    c.cards.list().map(Card::word).collect::<Vec<_>>().join(", ")
}

/// A label was typed in: cut to [`LABEL_MAX`] characters and copied into the table.
pub fn edited(app: &mut App) {
    let r = &mut app.reasons;
    for (li, lift) in Lift::ALL.into_iter().enumerate() {
        for (ci, card) in Card::ALL.into_iter().enumerate() {
            let f = &mut r.labels[li][ci];
            if f.text.chars().count() > LABEL_MAX {
                let cut: String = f.text.chars().take(LABEL_MAX).collect();
                f.replace_text(cut);
            }
            r.table.of_mut(lift).of_mut(card).label = f.text.clone();
        }
    }
    app.out.state_due = true;
}

/// "Show why a lift was turned down".
pub fn set_show(app: &mut App, on: bool) {
    app.reasons.table.show = on;
    app.out.state_due = true;
}

/// The federation preset: labels still worded as the old preset has them take the new one's;
/// labels the operator changed stay. Details always follow the preset (they are read-only).
pub fn set_preset(app: &mut App, preset: Preset) {
    let t = &mut app.reasons.table;
    if t.preset == preset {
        return;
    }
    let (old, new) = (NoLiftReasons::preset(t.preset), NoLiftReasons::preset(preset));
    for lift in Lift::ALL {
        for card in Card::ALL {
            let mine = t.of_mut(lift).of_mut(card);
            if mine.label.trim() == old.of(lift).of(card).label {
                mine.label.clone_from(&new.of(lift).of(card).label);
            }
            mine.detail.clone_from(&new.of(lift).of(card).detail);
        }
    }
    t.preset = preset;
    app.reasons.labels = fields(t);
    app.out.state_due = true;
}

/// "Reset to the preset's wording".
pub fn reset(app: &mut App) {
    app.reasons.table.reset();
    app.reasons.labels = fields(&app.reasons.table);
    app.out.state_due = true;
}

/// Any label differs from the preset's wording.
pub fn edited_here(app: &App) -> bool {
    let t = &app.reasons.table;
    let p = NoLiftReasons::preset(t.preset);
    Lift::ALL.iter().any(|l| Card::ALL.iter().any(|c| t.of(*l).of(*c).label.trim() != p.of(*l).of(*c).label))
}

/// The saved setting arrived (settings load or import).
pub fn loaded(app: &mut App, table: &NoLiftReasons) {
    let details_open = app.reasons.details_open;
    app.reasons = Reasons { details_open, ..Reasons::from(table.clone()) };
}
