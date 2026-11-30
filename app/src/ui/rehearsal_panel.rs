//! The Live desk's Rehearsal panel, beside the activity log while a rehearsal or the demo meet
//! runs (never for a live or recorded meet): "Run by itself | Step by hand", and in "Step by
//! hand" the controls of `hand.rs` in label-left rows: lifter, bar and quick sets, clock,
//! decision (with a per-referee editor and presets), jump, and whole cases. The body scrolls
//! when the window is short; Panic and the scene buttons are never covered (the panel takes the
//! activity log's place, under the docks).

use rune::{El, ScrollSpec, Tx, col, row};
use sd_model::{Card, Lift};

use crate::hand;
use crate::state::App;
use crate::theme::{self, BORDER, DIM, GREEN, KEY, PAD, PANEL, RADIUS, RED_TEXT, RULE, STRIP, TEXT, WELL};
use crate::ui::cards;
use crate::ui::widgets::{Choice, label, picker_tx, segmented_by, small_button_by, title_strip};

/// The panel's height on the desk, and on a short one (the docks above keep their room).
pub const PANEL_H: f32 = 252.0;
pub const PANEL_H_SHORT: f32 = 188.0;
const NAME_W: f32 = 72.0;

/// A small button, or the same look dimmed with no action and a reason for a screen reader.
fn btn(key: &str, name: &str, why_not: Option<&str>, on: impl Fn(&mut App, &mut Tx) + 'static) -> El {
    match why_not {
        None => small_button_by(key, name, on),
        Some(why) => row()
            .key(key)
            .role("button")
            .label(name)
            .description(why)
            .min_h(30.0)
            .px(10.0)
            .center()
            .radius(RADIUS)
            .fill(WELL)
            .border(1.0, BORDER)
            .child(label(name, theme::sans(13.0, 500.0), DIM).a11y_hidden()),
    }
}

fn line(name: &str, controls: El) -> El {
    row()
        .w_full()
        .gap(10.0)
        .child(label(name, theme::sans(13.0, 400.0), DIM).w(NAME_W).pt(6.0))
        .child(controls.grow(1.0).shrink().min_w(0.0))
}

fn wrap() -> El {
    row().gap(6.0).flex_wrap().center_y()
}

fn lifter_row(app: &App) -> El {
    let m = app.meet.as_ref();
    let options: Vec<(String, String)> = m.map(|m| m.lifters.iter().map(|l| (l.id.clone(), l.name.clone())).collect()).unwrap_or_default();
    let current = m.and_then(|m| m.current_id.clone()).unwrap_or_default();
    let shown = m.and_then(|m| m.current()).map_or_else(|| "Nobody".to_string(), |l| l.name.clone());
    let pick = picker_tx("hand-lifter", "Lifter on the platform", &shown, &options, &current, |a: &mut App, id, tx: &mut Tx| hand::select(a, id, tx.clock())).max_w(240.0);
    line(
        "Lifter",
        wrap()
            .child(small_button_by("hand-prev", "Previous", |a: &mut App, tx: &mut Tx| hand::step_lifter(a, true, tx.clock())))
            .child(small_button_by("hand-next", "Next", |a: &mut App, tx: &mut Tx| hand::step_lifter(a, false, tx.clock())))
            .child(pick),
    )
}

fn bar_row(app: &App) -> El {
    let unit = app.lc.unit();
    let w = hand::bar(app).map_or_else(|| "-".to_string(), |w| format!("{} {unit}", crate::ui::now::kg(w)));
    let pr = hand::lift_pr(app);
    let total = hand::total_pr(app);
    let up = hand::move_up(app);
    let up_name = match &up {
        Ok((w, from, to)) => format!("Move up: {} to {} at {}", crate::state::ordinal(*from), crate::state::ordinal(*to), crate::ui::now::kg(*w)),
        Err(_) => "Move up a place".to_string(),
    };
    let rec = match hand::record(app).flatten() {
        Some(sd_core::contract::Record::State) => "Record: state",
        Some(sd_core::contract::Record::American) => "Record: American",
        _ => "Record: none",
    };
    line(
        "Bar",
        wrap()
            .child(small_button_by("hand-minus", "-", |a: &mut App, tx: &mut Tx| hand::nudge(a, false, tx.clock())))
            .child(label(w, theme::mono(14.0, 500.0), TEXT).key("hand-weight").min_w(84.0).center())
            .child(small_button_by("hand-plus", "+", |a: &mut App, tx: &mut Tx| hand::nudge(a, true, tx.clock())))
            .child(btn("hand-lift-pr", "Set a lift PR", pr.as_ref().err().map(String::as_str), move |a: &mut App, tx: &mut Tx| {
                if let Ok(w) = hand::lift_pr(a) {
                    let what = format!(" for a {} PR", a.meet.as_ref().map_or("lift", |m| m.lift.label()).to_lowercase());
                    hand::set_weight(a, w, &what, tx.clock());
                }
            }))
            .child(btn("hand-total-pr", "Set a total PR", total.as_ref().err().map(String::as_str), |a: &mut App, tx: &mut Tx| {
                if let Ok(w) = hand::total_pr(a) {
                    hand::set_weight(a, w, " for a total PR", tx.clock());
                }
            }))
            .child(btn("hand-move-up", &up_name, up.as_ref().err().map(String::as_str), |a: &mut App, tx: &mut Tx| {
                if let Ok((w, from, to)) = hand::move_up(a) {
                    let why = format!(" to move from {} to {} if good", crate::state::ordinal(from), crate::state::ordinal(to));
                    hand::set_weight(a, w, &why, tx.clock());
                }
            }))
            .child(small_button_by("hand-record", rec, |a: &mut App, tx: &mut Tx| hand::cycle_record(a, tx.clock()))),
    )
}

fn clock_row() -> El {
    let set = |k: &'static str, n: &'static str, s: u32| small_button_by(k, n, move |a: &mut App, tx: &mut Tx| hand::clock(a, Some(s), false, tx.clock()));
    line(
        "Clock",
        wrap()
            .child(small_button_by("hand-clock-start", "Start", |a: &mut App, tx: &mut Tx| hand::clock(a, None, true, tx.clock())))
            .child(small_button_by("hand-clock-stop", "Stop", |a: &mut App, tx: &mut Tx| hand::clock(a, None, false, tx.clock())))
            .child(label("Set to", theme::sans(13.0, 400.0), DIM))
            .child(set("hand-clock-60", "1:00", 60))
            .child(set("hand-clock-30", "0:30", 30))
            .child(set("hand-clock-10", "0:10", 10)),
    )
}

/// One referee in the editor: a white / red light toggle and, for red, R B Y toggles.
fn referee(app: &App, i: usize) -> El {
    let Some(d) = app.demo.as_ref() else { return row() };
    let r = d.hand.refs[i];
    let pos = r.pos.word();
    let light = row()
        .key(format!("hand-ref-{pos}"))
        .role("button")
        .label(format!("{pos} referee: {}", if r.good { "white" } else { "red" }))
        .size(26.0, 26.0)
        .radius(13.0)
        .fill(if r.good { GREEN } else { RED_TEXT })
        .border(1.0, BORDER)
        .on_press_tx(move |a: &mut App, _: &mut Tx| hand::toggle_light(a, i));
    let mut seat = row().gap(4.0).center_y().child(label(pos, theme::sans(12.0, 400.0), DIM)).child(light);
    if !r.good {
        for c in Card::ALL {
            let on = r.cards.has(c);
            let chip = row()
                .key(format!("hand-ref-{pos}-{}", cards::letter(c).to_lowercase()))
                .role("button")
                .label(format!("{pos} referee {}", cards::spoken(c).to_lowercase()))
                .checked(on)
                .size(24.0, 24.0)
                .radius(2.0)
                .center()
                .fill(if on { cards::colour(c) } else { KEY })
                .border(1.0, BORDER)
                .child(label(cards::letter(c), theme::sans(11.0, 700.0), if on { theme::BG } else { DIM }).a11y_hidden())
                .on_press_tx(move |a: &mut App, _: &mut Tx| hand::toggle_card(a, i, c));
            seat = seat.child(chip);
        }
    }
    seat
}

fn decision_rows(app: &App) -> [El; 2] {
    let lift = app.meet.as_ref().map_or(Lift::Squat, |m| m.lift);
    let draft = app.demo.as_ref().map(|d| d.hand.refs);
    let mut editor = wrap()
        .child(small_button_by("hand-good", "Good lift (3 white)", |a: &mut App, tx: &mut Tx| hand::decide(a, hand::Hand::default().refs, tx.clock())))
        .child(rune::el().w(8.0).a11y_hidden());
    for i in 0..3 {
        editor = editor.child(referee(app, i));
    }
    editor = editor
        .child(small_button_by("hand-apply", "Show these lights", move |a: &mut App, tx: &mut Tx| {
            if let Some(c) = draft {
                hand::decide(a, c, tx.clock());
            }
        }))
        .child(small_button_by("hand-clear", "Clear the decision", |a: &mut App, tx: &mut Tx| hand::clear_decision(a, tx.clock())));
    let mut presets = wrap();
    for (k, (name, calls)) in hand::presets(app, lift).into_iter().enumerate() {
        presets = presets.child(small_button_by(&format!("hand-preset-{k}"), &name, move |a: &mut App, tx: &mut Tx| hand::decide(a, calls, tx.clock())));
    }
    [line("Decision", editor), line("Presets", presets)]
}

fn jump_row(app: &App) -> El {
    let (lift, round) = app.meet.as_ref().map_or((Lift::Squat, 1), |m| (m.lift, m.attempt));
    let mut r = wrap();
    for l in Lift::ALL {
        r = r.child(small_button_by(&format!("hand-jump-{}", l.label().to_lowercase()), l.label(), move |a: &mut App, tx: &mut Tx| hand::jump(a, l, round, tx.clock())));
    }
    r = r.child(label("Round", theme::sans(13.0, 400.0), DIM).pl(6.0));
    for n in 1..=3u8 {
        r = r.child(small_button_by(&format!("hand-round-{n}"), &n.to_string(), move |a: &mut App, tx: &mut Tx| hand::jump(a, lift, n, tx.clock())));
    }
    line("Jump", r)
}

fn cases_row() -> El {
    let mut r = wrap();
    for (k, name) in hand::SCENARIOS {
        r = r.child(small_button_by(&format!("hand-case-{k}"), name, move |a: &mut App, tx: &mut Tx| hand::scenario(a, k, tx.clock())));
    }
    line("Cases", r)
}

/// "Skip to the last lift of this flight" (`hand::skip`), for a rehearsal or the Auto test.
fn skip_row() -> El {
    wrap().child(small_button_by("hand-skip", "Skip to the last lift of this flight", |a: &mut App, tx: &mut Tx| hand::skip(a, tx.clock())))
}

/// Width of one checklist cell: the cells wrap into columns.
const CHECK_W: f32 = 230.0;

/// The Auto test's checklist (`autotest_check.rs`): item name, then its state word.
fn checklist(app: &App) -> El {
    use crate::autotest_check::{Item, State, state};
    let mut list = row().key("auto-check").role("list").label("Auto test checklist").w_full().gaps(2.0, 16.0).flex_wrap();
    for item in Item::ALL {
        let s = state(app, item);
        let ink = match s {
            State::Seen => GREEN,
            State::NotYet => DIM,
            State::Off => theme::AMBER,
        };
        list = list.child(
            row()
                .key(format!("auto-check-{}", item.key()))
                .role("listitem")
                .label(format!("{}: {}", item.name(), s.word()))
                .w(CHECK_W)
                .gap(8.0)
                .center_y()
                .child(label(item.name(), theme::sans(13.0, 400.0), TEXT).a11y_hidden().truncate().shrink())
                .child(label(s.word(), theme::sans(13.0, 600.0), ink).a11y_hidden()),
        );
    }
    list
}

pub fn panel(app: &App, h: f32) -> El {
    let on = hand::active(app);
    let sw = segmented_by(
        "hand-mode",
        "Rehearsal",
        &[Choice { name: "Run by itself", selected: !on, on_bg: TEXT }, Choice { name: "Step by hand", selected: on, on_bg: GREEN }],
        |a: &mut App, i, tx: &mut Tx| hand::set_hand(a, i == 1, tx.clock()),
    );
    let strip = title_strip("hand-strip", "Rehearsal", Some(sw.min_h(0.0)), STRIP);
    let mut body = col().key("hand-body").w_full().px(PAD).py(8.0).gap(6.0);
    if let Some(why) = crate::rehearsal::refused(app) {
        body = body.child(label(why, theme::sans(13.0, 400.0), RED_TEXT).wrap());
    } else if !on && crate::autotest::running(app) {
        body = body.child(skip_row()).child(checklist(app));
    } else if !on {
        body = body.child(label("The simulator runs by itself. Step by hand to set lifters, weights, clocks and decisions yourself and stage any case.", theme::sans(13.0, 400.0), DIM).wrap());
        if crate::rehearsal::running(app) {
            body = body.child(skip_row());
        }
    } else {
        let [d, p] = decision_rows(app);
        body = body.child(lifter_row(app)).child(bar_row(app)).child(clock_row()).child(d).child(p).child(jump_row(app)).child(cases_row());
    }
    col()
        .key("hand-panel")
        .role("region")
        .label("Rehearsal")
        .h(h)
        .min_w(0.0)
        .fill(PANEL)
        .border_sides([0.0, 0.0, 0.0, 1.0], RULE)
        .child(strip)
        .child(col().key("hand-scroll").w_full().grow(1.0).min_h(0.0).scroll(ScrollSpec { stick_bottom: false }).child(body))
}
