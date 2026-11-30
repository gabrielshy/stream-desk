//! The Lifters tab (`lifters.rs`, `history.rs`): left, the roster with each lifter's match
//! status, the saved lookup's date, "Look up lifters" (with its confirmation, progress and
//! Cancel) and "Export weigh-in sheet"; right, the selected lifter's evidence and actions
//! (`lifters_evidence.rs`) and the "On the stream" settings. Up and Down move through the list
//! (`keys.rs`). Nothing on this tab calls Attempt except the confirmation's "Start lookup".

use rune::{El, ScrollSpec, Tx, col, row};
use sd_model::Link;

use sd_attempt::Confidence;

use crate::lifters::{self, Filter, FormulaChoice, OnStream};
use crate::state::App;
use crate::theme::{self, AMBER, DIM, KEY, PANEL, RULE, STRIP, TEXT};
use crate::ui::lifters_evidence;
use crate::ui::widgets::{
    Choice, FORM_LABEL_W_NARROW, FORM_PAD, form_button, form_panel, form_row, form_row_blank, form_section, label, picker_tx, section_strip, segmented_by, status_line, text_field,
    title_strip,
};

/// The list's Confidence and History columns.
const CONF_W: f32 = 96.0;
const HIST_W: f32 = 196.0;

/// "21 Nov 2026".
pub fn day(d: sd_attempt::Date) -> String {
    const MON: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    let (y, m, dd) = d.ymd();
    format!("{dd} {} {y}", MON[(m as usize).clamp(1, 12) - 1])
}

/// "High", "Medium", "Low", "Not found".
pub fn confidence_word(c: Confidence) -> &'static str {
    match c {
        Confidence::Confirmed => "Confirmed",
        Confidence::High => "High",
        Confidence::Medium => "Medium",
        Confidence::Low => "Low",
        Confidence::None => "Not found",
    }
}

/// The light colour of a confidence (red is kept for on air and Panic).
pub fn confidence_link(c: Confidence) -> Link {
    match c {
        Confidence::Confirmed | Confidence::High => Link::Ok,
        Confidence::Medium | Confidence::Low => Link::Warn,
        Confidence::None => Link::Unknown,
    }
}

/// The title strip's counts: "74 lifters · 38 high · 4 medium · 7 low · 25 not found · 40 shown",
/// with "· 3 confirmed" first once any match is confirmed by birth date.
pub fn counts(app: &App) -> String {
    let Some(r) = lifters::roster(app) else { return "No roster".into() };
    let all = lifters::lifters_of(r);
    let levels: Vec<Confidence> = all.iter().map(|e| crate::confidence::assess(app, r, &e.lifter_id).confidence).collect();
    let n = |c: Confidence| levels.iter().filter(|x| **x == c).count();
    let shown = all.iter().filter(|e| crate::history::shown(app, r, &e.lifter_id).is_some()).count();
    let confirmed = match n(Confidence::Confirmed) {
        0 => String::new(),
        c => format!(" · {c} confirmed"),
    };
    format!(
        "{} lifters{confirmed} · {} high · {} medium · {} low · {} not found · {shown} shown",
        all.len(),
        n(Confidence::High),
        n(Confidence::Medium),
        n(Confidence::Low),
        n(Confidence::None)
    )
}

/// The lifter the evidence shows: the selected one if listed, else the first listed.
pub fn selected(app: &App) -> Option<String> {
    let list = lifters::listed(app);
    let sel = app.lifters.selected.as_deref();
    list.iter().find(|e| Some(e.lifter_id.as_str()) == sel).or(list.first()).map(|e| e.lifter_id.clone())
}

/// Up (-1) or Down (+1) through the list.
pub fn step(app: &mut App, by: i32) {
    let list: Vec<String> = lifters::listed(app).iter().map(|e| e.lifter_id.clone()).collect();
    if list.is_empty() {
        return;
    }
    let at = selected(app).and_then(|id| list.iter().position(|x| *x == id)).unwrap_or(0);
    let next = (i64::try_from(at).unwrap_or(0) + i64::from(by)).clamp(0, i64::try_from(list.len()).unwrap_or(1) - 1);
    app.lifters.selected = list.get(usize::try_from(next).unwrap_or(0)).cloned();
}

fn look_up(app: &mut App, _: &mut Tx) {
    lifters::ask(app);
}

fn start_lookup(app: &mut App, _: &mut Tx) {
    lifters::start(app);
}

fn cancel_lookup(app: &mut App, _: &mut Tx) {
    lifters::cancel(app);
}

fn export(app: &mut App, _: &mut Tx) {
    crate::weighin::export(app);
}

/// The buttons, the saved lookup's date, and the confirmation or progress.
fn toolbar(app: &App) -> El {
    let l = &app.lifters;
    let todo = lifters::to_look_up(app).len();
    let look = if l.running() || l.confirming || todo == 0 {
        let why = if lifters::roster(app).is_none() { "No roster yet." } else if todo == 0 { "Every lifter has a saved result." } else { "A lookup is open." };
        form_button("lookup", "Look up lifters", false, None).description(why)
    } else {
        form_button("lookup", "Look up lifters", false, Some(look_up))
    };
    let export_b = if lifters::roster(app).is_some() { form_button("weighin-export", "Export weigh-in sheet", false, Some(export)) } else { form_button("weighin-export", "Export weigh-in sheet", false, None) };
    let date = match l.lookup_date() {
        Some(d) => format!("Saved lookup from {}", day(d)),
        None => "No saved lookup for this meet".into(),
    };
    let mut c = col()
        .key("lifters-toolbar")
        .w_full()
        .px(FORM_PAD)
        .py(10.0)
        .gap(8.0)
        .border_sides([0.0, 0.0, 1.0, 0.0], RULE)
        .child(row().gap(8.0).center_y().flex_wrap().child(look).child(export_b).child(label(date, theme::sans(13.0, 400.0), DIM).key("lookup-date").pl(8.0)));
    if l.confirming {
        let (calls, worst) = lifters::max_calls(todo);
        let who = if todo == 1 { "1 lifter".to_string() } else { format!("{todo} lifters") };
        let text = format!("Look up {who} with no saved result on Attempt? At most {calls} calls ({worst} if calls time out and are retried). Lifters already looked up are not looked up again.");
        c = c.child(
            col()
                .key("lookup-confirm")
                .w_full()
                .padding(12.0)
                .gap(10.0)
                .radius(theme::RADIUS)
                .border(1.0, AMBER)
                .child(label(text.as_str(), theme::sans(14.0, 400.0), TEXT).key("lookup-confirm-text").role("status").label(text.as_str()).wrap())
                .child(row().gap(8.0).child(form_button("lookup-start", "Start lookup", true, Some(start_lookup))).child(form_button("lookup-cancel", "Cancel", false, Some(cancel_lookup)))),
        );
    } else if let Some((done, total)) = l.progress {
        let text = format!("Looking up lifters on Attempt: {done} of {total} done.");
        c = c.child(row().gap(12.0).center_y().child(status_line("lookup-progress", Link::Warn, &text).shrink()).child(form_button("lookup-cancel", "Cancel", false, Some(cancel_lookup))));
    } else if let Some(f) = &l.finished {
        c = c.child(label(f.clone(), theme::sans(12.0, 400.0), DIM).key("lookup-finished").wrap());
    }
    if let Some(n) = &l.note {
        c = c.child(status_line("lookup-note", Link::Warn, n));
    }
    c
}

fn filters(app: &App) -> El {
    let choices: Vec<Choice<'_>> = Filter::ALL.iter().map(|f| Choice { name: f.label(), selected: app.lifters.filter == *f, on_bg: TEXT }).collect();
    let seg = segmented_by("lifters-filter", "Show", &choices, |a: &mut App, i, _: &mut Tx| {
        if let Some(f) = Filter::ALL.get(i) {
            a.lifters.filter = *f;
        }
    });
    row().w_full().px(FORM_PAD).py(8.0).flex_wrap().child(seg)
}

fn list_row(app: &App, i: usize, e: &sd_model::Entrant, on: bool) -> El {
    let r = lifters::roster(app);
    let c = r.map_or(Confidence::None, |r| crate::confidence::assess(app, r, &e.lifter_id).confidence);
    let history = r.map_or_else(String::new, |r| crate::history::verdict(app, r, &e.lifter_id).0.text());
    let color = match c {
        Confidence::Medium | Confidence::Low => AMBER,
        Confidence::Confirmed | Confidence::High => TEXT,
        Confidence::None => DIM,
    };
    let id = e.lifter_id.clone();
    let spoken = format!("{}, {}, {}: {} confidence, history {}", e.name, e.team, e.class_label, confidence_word(c), history.to_lowercase());
    row()
        .key(format!("lifter-row-{i}"))
        .role("option")
        .label(spoken)
        .checked(on)
        .w_full()
        .min_h(34.0)
        .px(FORM_PAD)
        .gap(12.0)
        .center_y()
        .fill(if on { KEY } else { PANEL })
        .hover(TEXT.alpha(0.05))
        .cursor(rune::Cursor::Pointer)
        .on_press(move |a: &mut App| a.lifters.selected = Some(id.clone()))
        .child(label(e.name.clone(), theme::sans(14.0, if on { 600.0 } else { 500.0 }), TEXT).truncate().w(0.0).grow(1.7).a11y_hidden())
        .child(label(e.team.clone(), theme::sans(13.0, 400.0), DIM).truncate().w(0.0).grow(1.2).a11y_hidden())
        .child(label(e.class_label.clone(), theme::sans(13.0, 400.0), DIM).truncate().w(0.0).grow(2.1).a11y_hidden())
        .child(label(confidence_word(c), theme::sans(13.0, 500.0), color).truncate().w(CONF_W).a11y_hidden())
        .child(label(history, theme::sans(13.0, 400.0), if history_dim(app, e) { DIM } else { TEXT }).truncate().w(HIST_W).a11y_hidden())
}

fn history_dim(app: &App, e: &sd_model::Entrant) -> bool {
    lifters::roster(app).is_none_or(|r| crate::history::shown(app, r, &e.lifter_id).is_none())
}

fn list(app: &App) -> El {
    let Some(_) = lifters::roster(app) else {
        return col()
            .key("lifters-empty")
            .padding(FORM_PAD)
            .gap(6.0)
            .child(label("No roster yet.", theme::sans(16.0, 600.0), TEXT))
            .child(label("Connect LiftingCast in Meet setup. The meet's lifters show here, with what the saved lookup found for each.", theme::sans(14.0, 400.0), DIM).wrap());
    };
    let rows = lifters::listed(app);
    let sel = selected(app);
    let mut c = col().key("lifters-list").role("listbox").label("Lifters").w_full().gap(1.0).fill(RULE);
    if rows.is_empty() {
        return col().key("lifters-empty").padding(FORM_PAD).child(label("No lifter has this status.", theme::sans(14.0, 400.0), DIM));
    }
    for (i, e) in rows.iter().enumerate() {
        c = c.child(list_row(app, i, e, sel.as_deref() == Some(e.lifter_id.as_str())));
    }
    c
}

fn left(app: &App) -> El {
    let head = row()
        .w_full()
        .px(FORM_PAD)
        .py(6.0)
        .gap(12.0)
        .fill(STRIP)
        .a11y_hidden()
        .child(label("Name", theme::sans(12.0, 600.0), DIM).w(0.0).grow(1.7))
        .child(label("Team", theme::sans(12.0, 600.0), DIM).w(0.0).grow(1.2))
        .child(label("Division and class", theme::sans(12.0, 600.0), DIM).w(0.0).grow(2.1))
        .child(label("Confidence", theme::sans(12.0, 600.0), DIM).w(CONF_W))
        .child(label("History", theme::sans(12.0, 600.0), DIM).w(HIST_W));
    col()
        .key("lifters-left")
        .role("region")
        .label("Lifters")
        .min_w(0.0)
        .min_h(0.0)
        .fill(PANEL)
        .child(title_strip("lifters-strip", "Lifters", Some(label(counts(app), theme::sans(12.0, 400.0), DIM).key("lifters-counts").truncate().shrink()), STRIP).px(FORM_PAD))
        .child(toolbar(app))
        .child(filters(app))
        .child(head)
        .child(col().key("lifters-scroll").w_full().grow(1.0).min_h(0.0).scroll(ScrollSpec { stick_bottom: false }).child(list(app)))
}

fn pick_on_stream(app: &mut App, id: &str, tx: &mut Tx) {
    app.lifters.on_stream = OnStream::from_id(id);
    crate::history::resend(app, tx.clock());
}

fn settings(app: &App) -> El {
    let l = &app.lifters;
    let options: Vec<(String, String)> = OnStream::ALL.iter().map(|o| (o.id().to_string(), o.label().to_string())).collect();
    let on_stream = picker_tx("history-on-stream", "Show history for", l.on_stream.label(), &options, l.on_stream.id(), pick_on_stream);
    let f = l.formula;
    let formula = segmented_by(
        "best-lifter-formula",
        "Best lifter formula",
        &[Choice { name: "DOTS", selected: f == FormulaChoice::Dots, on_bg: TEXT }, Choice { name: "IPF GL", selected: f == FormulaChoice::IpfGl, on_bg: TEXT }],
        |a: &mut App, i, tx: &mut Tx| {
            a.lifters.formula = if i == 1 { FormulaChoice::IpfGl } else { FormulaChoice::Dots };
            crate::history::resend(a, tx.clock());
        },
    );
    let state = text_field("meet-state", "Meet state", &l.meet_state, "TX", false, |a: &mut App| &mut a.lifters.meet_state).max_w(90.0);
    let note = match l.on_stream {
        OnStream::High => "History goes to the stream and the commentator page for high-confidence matches, and for lifters you set to Always show.",
        OnStream::Medium => "History goes out for high and medium matches, and for lifters you set to Always show. Low never goes out by itself.",
        OnStream::Off => "No lifter history is sent anywhere.",
    };
    form_section("on-stream")
        .child(form_row("Show history for", FORM_LABEL_W_NARROW, on_stream, true))
        .child(form_row_blank(FORM_LABEL_W_NARROW, label(note, theme::sans(12.0, 400.0), DIM).key("on-stream-note").wrap()).pt(0.0))
        .child(form_row("Best lifter formula", FORM_LABEL_W_NARROW, row().child(formula), true))
        .child(form_row("Meet state", FORM_LABEL_W_NARROW, state, true))
}

fn right(app: &App) -> El {
    let body = col()
        .w_full()
        .child(section_strip("registration-strip", "Registration list"))
        .child(crate::ui::lifters_registration::block(app))
        .child(section_strip("evidence-strip", "Evidence"))
        .child(lifters_evidence::evidence(app, selected(app).as_deref()))
        .child(section_strip("on-stream-strip", "On the stream"))
        .child(settings(app));
    form_panel("lifters-right", "Evidence", body, Some("A name match is not proof. History goes out only for matches the checks call high (or medium, if you allow it), or that you chose to show."))
}

pub fn lifters_tab(app: &App) -> El {
    row()
        .key("lifters")
        // Up and Down move through the list even while a button on the tab has focus (the
        // window's `keys::on_key` covers no focus). Not while the Meet state field is typed in.
        .on_key(|a: &mut App, ev: &rune::KeyEvent, _: &mut Tx| {
            let m = ev.mods;
            let plain = !(m.cmd || m.ctrl || m.alt || m.logo || m.shift);
            if !plain || a.lifters.meet_state.focused || !matches!(ev.key, rune::Key::Up | rune::Key::Down) {
                return false;
            }
            step(a, if ev.key == rune::Key::Up { -1 } else { 1 });
            true
        })
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .gap(1.0)
        .child(left(app).w(0.0).grow(1.0).h_full())
        .child(right(app).w(0.0).grow(1.0).h_full())
}
