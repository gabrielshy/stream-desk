//! The Now dock: the lifter on the platform, their attempts, the clock and lights, the next two
//! lifters, then the rest of the flight as a short scrolling list and the pace. Read-only: it
//! shows the meet as LiftingCast sends it, in the app's lifting order (`overlay_state::real`;
//! never the overlay's decision hold). With no meet it says so and points to Meet setup; nothing
//! invented is shown.
//!
//! Compact (a short window, or "Start anyway" showing): smaller type and gaps and no footer, so
//! the lifter, the clock and the next two always fit; the flight list takes what is left.
//!
//! LiftingCast's own break timer (`Update::BreakTimer`) shows in place of the lifter clock, dim,
//! and is never shown as a lifter's clock. The current attempt's flags (`Update::Flags`) show as
//! short notes. Lights, and "Good lift" / "No lift", only show once the current attempt has a
//! result: a lifter just called never shows the previous lifter's lights. Under each light the
//! referee's cards show as small chips (`ui/cards.rs`), and for a no-lift the reasons follow in
//! plain words ([`reason_line`]: "Depth: left, head. Lockout, bounce or bar dip: right."),
//! whatever "Show why a lift was turned down" says (that rule is about the overlay).

use rune::{Color, El, ScrollSpec, Shape, Tx, col, el, row};
use sd_model::{Attempt, Lifter, MeetState, RefCall, Verdict};

use crate::overlay_state::{Shown, includes, next_attempt};
use crate::state::{App, Tab};
use crate::theme::{self, DIM, GREEN, PAD, RED_TEXT, RULE, STRIP, TEXT, WELL};
use crate::ui::widgets::{dock, form_button, label, label_value, small_button_by, title_strip};

/// "205", "212.5": kilograms as the meet writes them.
pub fn kg(w: f32) -> String {
    if w.fract() == 0.0 { format!("{w:.0}") } else { format!("{w}") }
}

/// Below this height of the dock's body the dock is compact.
pub const NOW_FULL_H: f32 = 520.0;

const ORDINALS: [&str; 3] = ["1st", "2nd", "3rd"];

fn mark(verdict: Verdict) -> El {
    let (shape, name) = match verdict {
        Verdict::Good => (Shape::new().stroke(vec![[2.0, 7.5], [5.2, 10.5], [12.0, 3.5]], 2.0, GREEN), "Good lift"),
        Verdict::Bad => (Shape::new().stroke(vec![[3.0, 3.0], [11.0, 11.0]], 2.0, RED_TEXT).stroke(vec![[11.0, 3.0], [3.0, 11.0]], 2.0, RED_TEXT), "No lift"),
    };
    el().size(14.0, 14.0).shape(shape.view_box(14.0, 14.0)).role("img").label(name)
}

/// One attempt cell, scoresheet style. The attempt on the bar (called, not yet decided) is
/// inverted. A decided attempt shows its weight in green with a check, or in red, struck
/// through, with a cross and the words "No lift" so colour is not the only signal.
fn attempt_cell(i: usize, a: Attempt, current: bool) -> El {
    let on_bar = current && a.result.is_none();
    let (bg, fg, sub) = if on_bar { (TEXT, theme::BG, theme::BG) } else { (WELL, TEXT, DIM) };
    let mut title = row().gap(6.0).child(label(if on_bar { format!("{}, on the bar", ORDINALS[i]) } else { ORDINALS[i].to_string() }, theme::sans(12.0, 400.0), sub));
    if a.weight.is_some() && a.result == Some(Verdict::Bad) {
        title = title.child(label("No lift", theme::sans(12.0, 600.0), RED_TEXT));
    }
    let value = match (a.weight, a.result) {
        (None, _) => label("Not entered", theme::tight(theme::sans(13.0, 400.0), 28.0), DIM),
        (Some(w), None) => label(kg(w), theme::mono(20.0, 500.0), fg),
        (Some(w), Some(v)) => {
            let c: Color = if v == Verdict::Good { GREEN } else { RED_TEXT };
            let weight = kg(w);
            let len = weight.len();
            let mut text = label(weight, theme::mono(20.0, 500.0), c);
            if v == Verdict::Bad {
                text = text.strike(0, len, None);
            }
            row().gap(6.0).center_y().child(text).child(mark(v))
        }
    };
    col()
        .key(format!("attempt-{}", i + 1))
        .min_w(0.0)
        .px(10.0)
        .py(8.0)
        .gap(2.0)
        .fill(bg)
        .child(title)
        .child(value)
}

/// The current lifter's current attempt has a result.
fn decided(meet: &MeetState) -> bool {
    let slot = usize::from(meet.attempt.clamp(1, 3) - 1);
    meet.current().is_some_and(|l| l.attempts.of(meet.lift)[slot].result.is_some())
}

/// "LiftingCast break timer 9:41".
pub fn break_text(secs: u32) -> String {
    format!("LiftingCast break timer {}:{:02}", secs / 60, secs % 60)
}

fn break_line(secs: u32) -> El {
    label(break_text(secs), theme::sans(14.0, 400.0), DIM).key("break-timer").wrap()
}

/// The flags that are set, as plain words.
pub fn flag_notes(app: &App) -> Vec<&'static str> {
    let f = app.lc.flags;
    [
        (f.american_record, "American record attempt"),
        (f.attempt_change_in_progress, "Attempt change in progress"),
        (f.jury_overturned, "Jury overturned"),
    ]
    .into_iter()
    .filter_map(|(on, text)| on.then_some(text))
    .collect()
}

/// The cards behind the lights shown, in words for a screen reader: "left yellow card".
fn cards_said(calls: &[RefCall; 3]) -> String {
    let parts: Vec<String> = calls
        .iter()
        .filter(|c| !c.cards.is_empty())
        .map(|c| format!("{} {}", c.pos.word(), c.cards.list().map(|k| crate::ui::cards::spoken(k).to_lowercase()).collect::<Vec<_>>().join(" and ")))
        .collect();
    parts.join(", ")
}

/// The reasons for the no-lift on the bar, when its lights and cards are shown.
pub fn reason_line(app: &App, meet: &MeetState) -> Option<String> {
    if !decided(meet) || meet.lights.is_none() {
        return None;
    }
    let words = crate::reasons::words(&app.reasons.table, meet.lift, meet.calls.as_ref());
    (!words.is_empty()).then_some(words)
}

fn lights(meet: &MeetState) -> El {
    // Lights that are not the current attempt's own (no result yet) are not shown.
    let shown = if decided(meet) { meet.lights } else { None };
    let calls = shown.and(meet.calls);
    let ring = |fill: Option<Color>| {
        let dot = el().size(20.0, 20.0).radius(10.0);
        match fill {
            Some(c) => dot.fill(c),
            None => dot.border(2.0, theme::BORDER),
        }
    };
    let (dots, said): ([Option<Color>; 3], String) = match shown {
        None => ([None; 3], "Waiting for referees".into()),
        Some(v) => {
            let good = v.iter().filter(|x| **x == Verdict::Good).count();
            let fill = v.map(|x| Some(if x == Verdict::Good { GREEN } else { RED_TEXT }));
            (fill, if good >= 2 { "Good lift".into() } else { "No lift".into() })
        }
    };
    let mut spoken = format!("Referee lights: {}", if shown.is_none() { "none yet".into() } else { said.clone() });
    if let Some(c) = calls.as_ref().map(cards_said).filter(|c| !c.is_empty()) {
        spoken = format!("{spoken}. Cards: {c}");
    }
    // Each light over its referee's cards; a column wide enough for two chips.
    let mut r = row().key("lights").gap(2.0).role("img").label(spoken);
    for (i, d) in dots.into_iter().enumerate() {
        let mut seat = col().w(2.0 * crate::ui::cards::CHIP + 4.0).gap(4.0).items_center().child(ring(d));
        if let Some(c) = &calls {
            seat = seat.child(crate::ui::cards::chips(&format!("cards-{}", c[i].pos.word()), c[i].cards).a11y_hidden());
        }
        r = r.child(seat);
    }
    col().items_end().gap(6.0).child(r).child(label(said, theme::sans(13.0, 400.0), DIM).key("lights-said"))
}

fn clock(meet: &MeetState) -> String {
    match meet.clock {
        Some(s) => format!("{}:{:02}", s / 60, s % 60),
        None => "-:--".into(),
    }
}

fn next_row(role: &str, next: Option<&(&Lifter, u8, Option<f32>)>) -> El {
    let (name, w) = match next {
        Some((l, _, w)) => (l.name.clone(), w.map(kg).unwrap_or_default()),
        None => ("Nobody".into(), String::new()),
    };
    row()
        .w_full()
        .gap(12.0)
        .child(label(role, theme::sans(14.0, 400.0), DIM).w(crate::ui::widgets::LABEL_W))
        .child(label(name, theme::sans(14.0, 400.0), TEXT).truncate().grow(1.0).shrink())
        .child(label(w, theme::mono(14.0, 400.0), TEXT))
}

/// Where a lifter of the flight stands in this round.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Standing {
    OnPlatform,
    Done,
    ToGo,
}

fn standing(s: &Shown, i: usize, l: &Lifter) -> Standing {
    let slot = usize::from(s.meet.attempt.clamp(1, 3) - 1);
    if i == 0 {
        Standing::OnPlatform
    } else if l.attempts.of(s.meet.lift)[slot].result.is_some() || !includes(&s.roster, &l.id, s.meet.lift) {
        Standing::Done
    } else {
        Standing::ToGo
    }
}

/// Lifters of the flight still to take this round's attempt, the one on the platform included
/// until it is decided.
pub fn to_go(s: &Shown) -> usize {
    let slot = usize::from(s.meet.attempt.clamp(1, 3) - 1);
    s.meet.lifters.iter().filter(|l| includes(&s.roster, &l.id, s.meet.lift) && l.attempts.of(s.meet.lift)[slot].result.is_none()).count()
}

/// "Flight B, 7 to go".
pub fn flight_title(s: &Shown) -> String {
    let n = to_go(s);
    match s.meet.flight.trim() {
        "" => format!("This flight, {n} to go"),
        f => format!("Flight {f}, {n} to go"),
    }
}

fn standing_mark(st: Standing) -> El {
    let shape = match st {
        Standing::OnPlatform => Shape::new().stroke(vec![[4.0, 3.0], [10.0, 7.0], [4.0, 11.0]], 2.0, TEXT),
        Standing::Done => Shape::new().stroke(vec![[2.5, 7.5], [5.5, 10.5], [11.5, 3.5]], 1.5, DIM),
        Standing::ToGo => Shape::new(),
    };
    el().size(14.0, 14.0).shape(shape.view_box(14.0, 14.0)).a11y_hidden()
}

/// The whole flight in lifting order: number, name, the weight they will take, a mark.
fn flight_list(app: &App, s: &Shown) -> El {
    let mut rows = col().key("flight-rows").role("list").label("The flight in lifting order").gap(2.0).px(PAD).pb(8.0);
    for (i, l) in s.meet.lifters.iter().enumerate() {
        let st = standing(s, i, l);
        let w = next_attempt(l, s.meet.lift).and_then(|(_, w)| w).map(kg).unwrap_or_default();
        let ink = if st == Standing::Done { DIM } else { TEXT };
        let said = match st {
            Standing::OnPlatform => ", on the platform",
            Standing::Done => ", done this round",
            Standing::ToGo => "",
        };
        let spoken = if w.is_empty() { format!("{}. {}{said}", i + 1, l.name) } else { format!("{}. {}, {w} {}{said}", i + 1, l.name, app.lc.unit()) };
        rows = rows.child(
            row()
                .key(format!("flight-row-{i}"))
                .role("listitem")
                .label(spoken)
                .w_full()
                .gap(8.0)
                .center_y()
                .child(label(format!("{}", i + 1), theme::mono(12.0, 400.0), DIM).key(format!("flight-num-{i}")).w(22.0).a11y_hidden())
                .child(label(l.name.clone(), theme::sans(13.0, 400.0), ink).truncate().grow(1.0).shrink().min_w(0.0).a11y_hidden())
                .child(label(w, theme::mono(13.0, 400.0), ink).a11y_hidden())
                .child(standing_mark(st)),
        );
    }
    let mut head = col().gap(2.0).px(PAD).pt(10.0).pb(6.0).child(label(flight_title(s), theme::sans(12.0, 600.0), DIM).key("flight-title"));
    if let Some(line) = crate::overlay_state::pace_line(app, s) {
        head = head.child(label(line, theme::sans(12.0, 400.0), DIM).key("pace-line").wrap());
    }
    col()
        .key("flight-list")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .border_sides([1.0, 0.0, 0.0, 0.0], RULE)
        .child(head)
        .child(col().key("flight-scroll").w_full().grow(1.0).min_h(0.0).scroll(ScrollSpec { stick_bottom: false }).child(rows))
}

fn lifter_body(app: &App, s: &Shown, l: &Lifter, compact: bool) -> El {
    let meet = &s.meet;
    let attempt = usize::from(meet.attempt.clamp(1, 3));
    let slots = *l.attempts.of(meet.lift);
    let (gap, pad, clock_size, name_size) = if compact { (8.0, 10.0, 32.0, 20.0) } else { (16.0, PAD, 44.0, 24.0) };

    let mut facts = col()
        .gap(if compact { 2.0 } else { 6.0 })
        .child(label_value("Division", label(l.class_label.clone(), theme::sans(14.0, 400.0), TEXT).wrap()))
        .child(label_value("Flight", label(format!("{}, lot {}", l.flight, l.lot), theme::sans(14.0, 400.0), TEXT)))
        .child(label_value("Lift", label(format!("{}, attempt {attempt} of 3", meet.lift.label()), theme::sans(14.0, 600.0), TEXT)));
    if let Some(place) = &app.if_successful {
        facts = facts.child(label_value("If successful", label(place.clone(), theme::sans(14.0, 400.0), TEXT)));
    }
    // Lifter history being sent, and the one control that pulls it off air (`history.rs`).
    if let Some((text, shown)) = crate::history::now_line(app) {
        // Show needs a profile to show; a lifter with none has the line alone.
        let can_show = shown || app.lifters.shown_slug(&l.id).is_some();
        let mut line = row()
            .key("now-history")
            .w_full()
            .gap(8.0)
            .center_y()
            .child(label(text, theme::sans(13.0, 400.0), if shown || !can_show { DIM } else { theme::AMBER }).key("now-history-text").wrap().grow(1.0).shrink().min_w(0.0));
        if can_show {
            line = line.child(small_button_by("now-history-toggle", if shown { "Hide" } else { "Show" }, |a: &mut App, tx: &mut Tx| crate::history::toggle_current(a, tx.clock())));
        }
        facts = facts.child(line);
    }
    let notes = flag_notes(app);
    if !notes.is_empty() {
        let mut list = col().key("attempt-flags").gap(2.0);
        for n in notes {
            list = list.child(label(n, theme::sans(13.0, 400.0), TEXT).wrap());
        }
        facts = facts.child(list);
    }

    // The prototype's 1px grid lines: the cells sit 1px apart on a RULE fill.
    let mut cells = row().key("attempts").gap(1.0).fill(RULE).padding(1.0);
    for (i, a) in slots.iter().enumerate() {
        cells = cells.child(attempt_cell(i, *a, i + 1 == attempt).grow(1.0).shrink());
    }

    let next = s.next();

    let top = col()
        .key("now-top")
        .w_full()
        .gap(gap)
        .padding(pad)
        .child(
            col()
                .gap(2.0)
                .child(label(l.name.clone(), theme::tight(theme::sans(name_size, 600.0), name_size * 1.15), TEXT).key("lifter-name").wrap())
                .child(label(l.team.clone(), theme::sans(14.0, 400.0), DIM)),
        )
        .child(facts)
        .child(cells)
        .child(
            row()
                .items_end()
                .justify_between()
                .gap(12.0)
                .child(match app.lc.break_timer {
                    // LiftingCast's break timer, never a lifter's clock.
                    Some(secs) => break_line(secs).grow(1.0).shrink(),
                    None => label(clock(meet), theme::tight(theme::mono(clock_size, 500.0), clock_size), TEXT).key("platform-clock"),
                })
                .child(lights(meet)),
        );
    let top = match reason_line(app, meet) {
        Some(why) => top.child(label(why, theme::sans(13.0, 400.0), TEXT).key("now-reasons").wrap()),
        None => top,
    };
    let top = top
        .child(
            col()
                .pt(if compact { 8.0 } else { PAD })
                .gap(if compact { 4.0 } else { 8.0 })
                .border_sides([1.0, 0.0, 0.0, 0.0], RULE)
                .child(next_row("On deck", next.first()))
                .child(next_row("In the hole", next.get(1))),
        );
    col().key("now-lifter").w_full().grow(1.0).min_h(0.0).child(top).child(flight_list(app, s))
}

fn go_to_setup(app: &mut App, _: &mut Tx) {
    app.tab = Tab::Setup;
    app.hotkeys.capture = None;
}

/// No meet: what is missing and where to get it. While a LiftingCast session waits for its
/// first data it says that instead.
fn no_meet(app: &App) -> El {
    let (title, line) = if app.lc.running() {
        ("Waiting for LiftingCast.", "The meet shows here as soon as LiftingCast sends the platform's data.")
    } else {
        ("No meet connected.", "Connect LiftingCast in Meet setup, or switch on the demo meet there to rehearse.")
    };
    col()
        .key("now-empty")
        .padding(PAD)
        .gap(8.0)
        .child(label(title, theme::sans(18.0, 600.0), TEXT).key("now-empty-title").wrap())
        .child(label(line, theme::sans(14.0, 400.0), DIM).wrap())
        .child(row().pt(8.0).child(form_button("now-go-setup", "Go to Meet setup", false, Some(go_to_setup))))
}

pub fn now_dock(app: &App, compact: bool) -> El {
    let stale = app.stale();
    let (note, note_color) = match (stale, app.status.stale_secs) {
        (true, Some(n)) => (format!("Last data {n} s ago"), RED_TEXT),
        (true, None) => ("No data".to_string(), RED_TEXT),
        (false, _) if app.demo.is_some() => ("Simulated".to_string(), DIM),
        (false, _) if app.lc.rec.playing() => ("Recorded meet".to_string(), DIM),
        (false, _) if app.meet.is_none() => ("Not connected".to_string(), DIM),
        (false, _) => ("From LiftingCast".to_string(), DIM),
    };
    let shown = crate::overlay_state::real(app);
    let lifter = shown.as_ref().and_then(|s| s.meet.lifters.first().map(|l| (s, l)));
    let body = match (&app.meet, lifter) {
        (None, _) => no_meet(app),
        (Some(_), Some((s, l))) => lifter_body(app, s, l, compact),
        (Some(_), None) => {
            let body = col().padding(PAD).gap(8.0).child(label("No lifter on the platform yet.", theme::sans(14.0, 400.0), DIM));
            match app.lc.break_timer {
                Some(secs) => body.child(break_line(secs)),
                None => body,
            }
        }
    };
    // With a lifter the body does not scroll: the flight list in it does.
    let mut body = col().key("now-body").w_full().grow(1.0).min_h(0.0).opacity(if stale { 0.45 } else { 1.0 }).child(body);
    if lifter.is_none() {
        body = body.scroll(ScrollSpec { stick_bottom: false });
    }
    let mut main = col().key("now-main").grow(1.0).min_h(0.0).child(body);
    if !compact {
        main = main.child(
            row()
                .w_full()
                .px(PAD)
                .py(10.0)
                .border_sides([1.0, 0.0, 0.0, 0.0], RULE)
                .child(label("Read-only. Wrong data is fixed in LiftingCast.", theme::sans(12.0, 400.0), DIM).wrap()),
        );
    }
    dock("now", "Now", title_strip("now-strip", "Now", Some(label(note, theme::sans(12.0, 400.0), note_color).key("now-note")), STRIP), main)
}
