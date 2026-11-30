//! The Automation tab (`design/prototype/Automation.dc.html`): what Auto does while it is on,
//! one Off | On switch and one timing per rule, bound to `app.engine.rules`. The engine reads
//! its rules on every event, so a change applies at once. The rules are saved in the settings
//! file (`persist.rs`) and applied again when the app opens.

use rune::{El, ScrollSpec, Tx, col, row};
use sd_model::Rules;

use crate::lc::STALE_MIN_S;
use crate::state::App;
use crate::theme::{self, DIM, GREEN, PANEL, RULE, TEXT};
use crate::ui::widgets::{Choice, FORM_PAD, label, section_strip, segmented_by, stepper, stepper_by};

/// An editable timing: its field, its range and the words after it.
struct Timing {
    get: fn(&Rules) -> u32,
    set: fn(&mut Rules, u32),
    min: u32,
    max: u32,
}

struct Rule {
    key: &'static str,
    when: &'static str,
    does: &'static str,
    timing: Option<Timing>,
    /// After the number, or the whole timing ("Immediately").
    unit: &'static str,
    on: fn(&Rules) -> bool,
    set_on: fn(&mut Rules, bool),
}

const GROUPS: [(&str, &[Rule]); 3] = [
    (
        "Every attempt",
        &[
            Rule {
                key: "new-lifter",
                when: "A new current lifter",
                does: "Updates name, class, attempts, \"if successful\" place and the on-deck card. Returns to Live if a full-screen graphic is up.",
                timing: None,
                unit: "Immediately",
                on: |r| r.new_lifter,
                set_on: |r, v| r.new_lifter = v,
            },
            Rule {
                key: "clock",
                when: "The clock starts",
                does: "Starts the clock in the lifter bar.",
                timing: None,
                unit: "Immediately",
                on: |r| r.clock,
                set_on: |r, v| r.clock = v,
            },
            Rule {
                key: "lights",
                when: "Three referee decisions",
                does: "Shows the lights and Good lift or No lift, marks the attempt, updates standings.",
                timing: None,
                unit: "Immediately",
                on: |r| r.lights,
                set_on: |r, v| r.lights = v,
            },
            Rule {
                key: "board-on-good",
                when: "A good lift",
                does: "Shows the leaderboard for a few seconds, so viewers see the lifter move to their new place. The replay then takes over. Not for a class of one lifter.",
                timing: Some(Timing { get: |r| r.board_on_good_s, set: |r, v| r.board_on_good_s = v, min: 4, max: 6 }),
                unit: "s on screen",
                on: |r| r.board_on_good,
                set_on: |r, v| r.board_on_good = v,
            },
            Rule {
                key: "replay",
                when: "A decision, a few seconds later",
                // Shown by `replay_does`, which follows the OBS tab's "Starts", "Length" and "Speed".
                does: "Saves the replay clip, plays it, returns to Live.",
                timing: Some(Timing { get: |r| r.replay_delay_s, set: |r, v| r.replay_delay_s = v, min: 0, max: 15 }),
                unit: "s after lights",
                on: |r| r.replay,
                set_on: |r, v| r.replay = v,
            },
        ],
    ),
    (
        "Between flights and lifts",
        &[
            Rule {
                key: "leaderboard",
                when: "The last lifter of a flight has lifted",
                does: "Shows the leaderboard, after the replay. Once the next clock runs it goes off at the replay's cut-off, and is skipped if less than 4 s are left.",
                timing: Some(Timing { get: |r| r.leaderboard_s, set: |r, v| r.leaderboard_s = v, min: 5, max: 60 }),
                unit: "s on screen",
                on: |r| r.leaderboard,
                set_on: |r, v| r.leaderboard = v,
            },
            Rule {
                key: "flight-intro",
                when: "A new flight begins",
                does: "Shows Flight intro with the lifting order, after Coming up at a lift change. Same cut-off as the leaderboard; if there is time for only one, the intro.",
                timing: Some(Timing { get: |r| r.flight_intro_s, set: |r, v| r.flight_intro_s = v, min: 5, max: 60 }),
                unit: "s on screen",
                on: |r| r.flight_intro,
                set_on: |r, v| r.flight_intro = v,
            },
            Rule {
                key: "break-timer",
                when: "LiftingCast starts a break timer",
                does: "Shows Coming up with the same countdown, over Live or Automation's own scenes. Stays until the next lifter is called.",
                timing: None,
                unit: "Immediately",
                on: |r| r.break_timer,
                set_on: |r, v| r.break_timer = v,
            },
            Rule {
                key: "coming-up",
                when: "The lift changes",
                // At 0 minutes `rule_row` says there is no countdown instead.
                does: "Shows Coming up with a countdown.",
                timing: Some(Timing { get: |r| r.coming_up_min, set: |r, v| r.coming_up_min = v, min: 0, max: 30 }),
                unit: "min, ends on the next clock",
                on: |r| r.coming_up,
                set_on: |r, v| r.coming_up = v,
            },
        ],
    ),
    (
        "End of session and lost data",
        &[
            Rule {
                key: "results",
                when: "The last attempt of the session is decided",
                does: "Shows Results, then Thanks for watching.",
                timing: Some(Timing { get: |r| r.results_s, set: |r, v| r.results_s = v, min: 5, max: 120 }),
                unit: "s of Results",
                on: |r| r.results,
                set_on: |r, v| r.results = v,
            },
            Rule {
                key: "stale",
                when: "No data for a while",
                does: "Hides the lifter bar, on-deck card and leaderboard. Camera stays on air.",
                timing: Some(Timing { get: |r| r.stale_s, set: |r, v| r.stale_s = v, min: STALE_MIN_S, max: 120 }),
                unit: "s without data",
                on: |r| r.stale,
                set_on: |r, v| r.stale = v,
            },
        ],
    ),
];

/// The four columns (the prototype's `minmax(200px, 1.1fr) minmax(240px, 2.2fr)
/// minmax(180px, 1fr) 136px`, 24px apart).
pub fn columns(cells: [El; 4], py: f32) -> El {
    let [when, does, timing, switch] = cells;
    row()
        .w_full()
        .px(FORM_PAD)
        .py(py)
        .gap(24.0)
        .center_y()
        .child(when.w(0.0).min_w(200.0).grow(1.1))
        .child(does.w(0.0).min_w(240.0).grow(2.2))
        .child(timing.w(0.0).min_w(180.0).grow(1.0))
        .child(switch.w(136.0))
}

/// Off | On, the selected half filled as on the Live desk.
fn switch(key: &str, name: &str, on: bool, set: fn(&mut Rules, bool)) -> El {
    segmented_by(
        key,
        name,
        &[Choice { name: "Off", selected: !on, on_bg: TEXT }, Choice { name: "On", selected: on, on_bg: GREEN }],
        move |a: &mut App, i, _: &mut Tx| set(&mut a.engine.rules, i == 1),
    )
}

/// Most seconds a replay may keep playing into the next lifter's clock, and the step.
pub const GRACE_MAX_S: u32 = 60;
const GRACE_STEP_S: u32 = 5;

/// The replay grace's words: "may keep playing 15 s into the next lifter's clock (the cut-off)".
/// The same cut-off ends a leaderboard or flight intro (see `sd_core`'s `engine::meet`).
pub fn grace_words(grace_s: u32) -> String {
    if grace_s == 0 {
        "is cut when the next clock starts (the cut-off)".to_string()
    } else {
        format!("may keep playing {grace_s} s into the next lifter's clock (the cut-off)")
    }
}

/// The replay row's second timing: `rules.replay_grace_s`, 0 to 60 s in steps of 5.
fn grace(rules: &Rules, ink: rune::Color) -> El {
    let words = grace_words(rules.replay_grace_s);
    row()
        .gap(8.0)
        .center_y()
        .child(stepper_by(
            "timing-replay-grace",
            &format!("A replay {words}"),
            rules.replay_grace_s,
            0,
            GRACE_MAX_S,
            GRACE_STEP_S,
            |a: &mut App, v| a.engine.rules.replay_grace_s = v,
        ))
        .child(label(words, theme::sans(14.0, 400.0), ink).key("timing-replay-grace-unit").wrap().shrink())
}

/// The replay row's words: what is shown and for how long, as the OBS tab's Playback line says.
fn replay_does(rules: &Rules) -> String {
    let what = crate::ui::obs::replay_window_words(rules);
    let speed = crate::ui::obs::speed_words(rules).to_lowercase();
    format!("Saves the replay clip, plays {what} at {speed} (about {} seconds on screen), returns to Live.", crate::ui::obs::on_screen_secs(rules))
}

fn rule_row(app: &App, rule: &Rule) -> El {
    let rules = &app.engine.rules;
    // Coming up at 0 minutes goes on air with no countdown.
    let no_countdown = rule.key == "coming-up" && rules.coming_up_min == 0;
    let does = match rule.key {
        "replay" => replay_does(rules),
        "coming-up" if no_countdown => "Shows Coming up, with no countdown.".to_string(),
        _ => rule.does.to_string(),
    };
    let unit = if no_countdown { "No countdown" } else { rule.unit };
    let on = (rule.on)(rules);
    let ink = if on { TEXT } else { DIM };
    let mut timing = row().gap(8.0).center_y();
    if let Some(t) = &rule.timing {
        let name = format!("{}: {}", rule.when, unit);
        let set = t.set;
        timing = timing.child(stepper(&format!("timing-{}", rule.key), &name, (t.get)(rules), t.min, t.max, move |a: &mut App, v| set(&mut a.engine.rules, v)));
    }
    timing = timing.child(label(unit, theme::sans(14.0, 400.0), ink).key(format!("timing-{}-unit", rule.key)).wrap().shrink());
    if rule.key == "replay" {
        timing = col().gap(8.0).child(timing).child(grace(rules, ink));
    }
    let sw = switch(&format!("rule-{}", rule.key), rule.when, on, rule.set_on);
    let tw = row().w_full().child(sw.grow(1.0));
    columns(
        [
            label(rule.when, theme::sans(14.0, 600.0), ink).wrap(),
            label(does, theme::sans(14.0, 400.0), ink).wrap(),
            timing,
            tw,
        ],
        8.0,
    )
    .key(format!("rule-row-{}", rule.key))
}

/// "Lifter card when a lifter is called" (`state.cardSeconds`): Off | On, and its seconds.
pub const CARD_MIN_S: u32 = 3;
pub const CARD_MAX_S: u32 = 30;

fn card_row(app: &App) -> El {
    let l = &app.lifters;
    let ink = if l.card { TEXT } else { DIM };
    let timing = row()
        .gap(8.0)
        .center_y()
        .child(stepper("timing-lifter-card", "Lifter card when a lifter is called: seconds on screen", l.card_s, CARD_MIN_S, CARD_MAX_S, |a: &mut App, v| {
            a.lifters.card_s = v;
            a.out.state_due = true;
        }))
        .child(label("s on screen", theme::sans(14.0, 400.0), ink).key("timing-lifter-card-unit").wrap().shrink());
    let sw = segmented_by(
        "rule-lifter-card",
        "Lifter card when a lifter is called",
        &[Choice { name: "Off", selected: !l.card, on_bg: TEXT }, Choice { name: "On", selected: l.card, on_bg: GREEN }],
        |a: &mut App, i, tx: &mut Tx| {
            a.lifters.card = i == 1;
            crate::history::resend(a, tx.clock());
        },
    );
    columns(
        [
            label("Lifter card when a lifter is called", theme::sans(14.0, 600.0), ink).wrap(),
            label("The pack may show the lifter's bests and meets on record, for lifters whose history is shown.", theme::sans(14.0, 400.0), ink).wrap(),
            timing,
            row().w_full().child(sw.grow(1.0)),
        ],
        8.0,
    )
    .key("rule-row-lifter-card")
}

fn header(app: &App) -> El {
    let auto_on = app.engine.rules.auto_on_start;
    row()
        .key("automation-header")
        .w_full()
        .px(FORM_PAD)
        .py(10.0)
        .gap(24.0)
        .center_y()
        .justify_between()
        .flex_wrap()
        .fill(PANEL)
        .child(
            label("What Auto does while it is on. A replay never interrupts a lifter. Changes apply at once and are kept for the next time the app opens.", theme::sans(14.0, 400.0), DIM)
                .wrap()
                .shrink(),
        )
        .child(
            row()
                .gap(12.0)
                .center_y()
                .child(label("When the app opens, Auto is", theme::sans(14.0, 400.0), TEXT).a11y_hidden())
                .child(segmented_by(
                    "auto-on-start",
                    "When the app opens, Auto is",
                    &[Choice { name: "Off", selected: !auto_on, on_bg: TEXT }, Choice { name: "On", selected: auto_on, on_bg: GREEN }],
                    |a: &mut App, i, _: &mut Tx| a.engine.rules.auto_on_start = i == 1,
                )),
        )
}

pub fn automation_tab(app: &App) -> El {
    let head = |s: &str| label(s, theme::sans(12.0, 400.0), DIM);
    let mut table = col()
        .key("automation-table")
        .role("table")
        .label("Automation rules")
        .w_full()
        .child(columns([head("When LiftingCast shows"), head("The app does"), head("Timing"), head("Rule")], 10.0).border_sides([0.0, 0.0, 1.0, 0.0], RULE));
    for (i, (title, rules)) in GROUPS.iter().enumerate() {
        table = table.child(section_strip(&format!("automation-group-{i}"), title));
        for r in *rules {
            table = table.child(rule_row(app, r));
        }
    }
    table = table.child(section_strip("automation-group-lifter-card", "Lifter graphics")).child(card_row(app));
    table = table
        .child(section_strip("automation-group-no-lift", "No-lift reasons"))
        .child(columns(crate::ui::reasons::rule_cells(app), 8.0).key("rule-row-no-lift-reasons"))
        .child(crate::ui::reasons::body(app));
    col()
        .key("automation")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .gap(1.0)
        .child(header(app))
        .child(col().key("automation-scroll").w_full().grow(1.0).min_h(0.0).fill(PANEL).scroll(ScrollSpec { stick_bottom: false }).child(table))
}
