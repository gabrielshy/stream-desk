//! The Lifters tab's evidence panel for one lifter: the match confidence and what will happen to
//! their history, the profile judged (the one shown, the candidate picked for a check, or the
//! suggestion), every check with its reason in plain words (`sd_attempt::confidence`), and the
//! control: Automatic | Always show | Never show, plus "Not this person" and Undo. For a lifter
//! with several candidates the operator picks one, which then counts as Always show. Each
//! action takes effect on the very next overlay message. The decision sits at the TOP: the name,
//! the confidence, what will happen ("History: shown") and the controls come first, so they fit
//! the first screen at 1280x720; the evidence follows and scrolls with the panel.

use rune::{El, Tx, col, row};
use sd_attempt::confidence::{Check, Kind, Outcome};
use sd_attempt::{Date, Match, Profile};

use crate::lifters::{self, Change, Control, equipment, units};
use crate::state::App;
use crate::theme::{self, AMBER, DIM, GREEN, TEXT};
use crate::ui::lifters::{confidence_link, confidence_word, day};
use crate::ui::now::kg;
use crate::ui::widgets::{Choice, FORM_LABEL_W_NARROW, FORM_PAD, check_line, finding_line, form_button, form_button_by, form_row, form_row_blank, label, segmented_by, segmented_fill, status_line, value_box};

/// A label-left row whose label sits at the top of a tall control (lists of checks and reasons).
fn top_row(name: &str, control: El) -> El {
    row()
        .w_full()
        .px(FORM_PAD)
        .py(5.0)
        .gap(16.0)
        .child(label(name, theme::sans(14.0, 400.0), DIM).w(FORM_LABEL_W_NARROW).a11y_hidden())
        .child(control.grow(1.0).shrink().min_w(0.0))
}

fn text_row(name: &str, value: impl Into<String>) -> El {
    form_row(name, FORM_LABEL_W_NARROW, label(value.into(), theme::sans(14.0, 400.0), TEXT).wrap(), false)
}

fn bests(p: &Profile, unit: &str) -> String {
    let b = p.best;
    let one = |name: &str, v: Option<f32>| format!("{name} {}", v.map_or_else(|| "none".to_string(), kg));
    format!("{} · {} · {} · {} {unit}", one("Squat", b.squat), one("Bench", b.bench), one("Deadlift", b.dead), one("Total", b.total))
}

/// Sets a control, logs it and resends.
fn set(app: &mut App, id: &str, control: Control, tx: &mut Tx) {
    let name = lifters::roster(app).and_then(|r| r.first_entry(id)).map_or_else(|| id.to_owned(), |e| e.name.clone());
    let word = match &control {
        Control::Automatic => "automatic",
        Control::Always(_) => "always show",
        Control::Never => "never show",
        Control::NotThisPerson => "not this person",
    };
    lifters::change(app, Change(id.to_owned(), control));
    app.say(format!("History for {name}: {word}."));
    crate::history::resend(app, tx.clock());
}

fn controls(app: &App, id: &str, slug: Option<&str>) -> El {
    let c = app.lifters.control(id);
    let names = ["Automatic", "Always show", "Never show"];
    let on = match c {
        Control::Automatic => Some(0),
        Control::Always(_) => Some(1),
        Control::Never => Some(2),
        Control::NotThisPerson => None,
    };
    let choices: Vec<Choice<'_>> = names.iter().enumerate().map(|(i, n)| Choice { name: n, selected: on == Some(i), on_bg: TEXT }).collect();
    let idc = id.to_owned();
    let slug_c = slug.map(str::to_owned);
    let seg = segmented_by("evidence-control", "History for this lifter", &choices, move |a: &mut App, i, tx: &mut Tx| {
        let control = match i {
            0 => Control::Automatic,
            1 => match &slug_c {
                Some(s) => Control::Always(s.clone()),
                None => return,
            },
            _ => Control::Never,
        };
        set(a, &idc, control, tx);
    });
    let mut r = row().key("evidence-actions").gap(8.0).flex_wrap().center_y().child(seg);
    r = r.child(if c != Control::NotThisPerson && slug.is_some() {
        let idc = id.to_owned();
        form_button_by("evidence-reject", "Not this person", false, move |a: &mut App, tx: &mut Tx| set(a, &idc, Control::NotThisPerson, tx))
    } else {
        form_button("evidence-reject", "Not this person", false, None)
    });
    r.child(if app.lifters.can_undo(id) {
        let idc = id.to_owned();
        form_button_by("evidence-undo", "Undo", false, move |a: &mut App, tx: &mut Tx| {
            lifters::undo(a, &idc);
            crate::history::resend(a, tx.clock());
        })
    } else {
        form_button("evidence-undo", "Undo", false, None)
    })
}

/// The candidate chooser for a lifter with several candidates: picking one is Always show.
fn chooser(app: &App, id: &str, shown: Option<&str>) -> Option<El> {
    let l = &app.lifters;
    if !matches!(l.matched(id), Some(Match::Check { .. })) {
        return None;
    }
    let cands = l.candidates(id);
    if cands.len() < 2 {
        return None;
    }
    let names: Vec<String> = (1..=cands.len()).map(|i| format!("Candidate {i}")).collect();
    let choices: Vec<Choice<'_>> = cands.iter().zip(&names).map(|(c, n)| Choice { name: n.as_str(), selected: Some(c.slug.as_str()) == shown, on_bg: TEXT }).collect();
    let slugs: Vec<String> = cands.iter().map(|c| c.slug.clone()).collect();
    let idc = id.to_owned();
    let seg = segmented_fill("evidence-candidates", "Candidate", &choices, move |a: &mut App, i, tx: &mut Tx| {
        if let Some(s) = slugs.get(i) {
            a.lifters.picked.insert(idc.clone(), s.clone());
            set(a, &idc, Control::Always(s.clone()), tx);
        }
    });
    Some(form_row("Candidate", FORM_LABEL_W_NARROW, seg, true))
}

pub fn evidence(app: &App, id: Option<&str>) -> El {
    let body = col().key("evidence").w_full().pt(12.0).pb(24.0).gap(2.0);
    let (Some(id), Some(roster)) = (id, lifters::roster(app)) else {
        return body.px(FORM_PAD).child(label("Select a lifter to see how sure the match is.", theme::sans(14.0, 400.0), DIM).wrap());
    };
    let Some(e) = roster.first_entry(id) else { return body };
    let l = &app.lifters;
    let a = crate::confidence::assess(app, roster, id);
    let (shows, _) = crate::history::verdict(app, roster, id);
    let u = units(app, roster);
    let unit = if u == sd_attempt::Units::Lb { "lb" } else { "kg" };
    let mut body = body.child(
        col()
            .px(FORM_PAD)
            .pb(8.0)
            .gap(2.0)
            .child(label(e.name.clone(), theme::sans(18.0, 600.0), TEXT).key("evidence-name").wrap())
            .child(label([e.team.as_str(), e.class_label.as_str()].iter().filter(|s| !s.is_empty()).copied().collect::<Vec<_>>().join(" · "), theme::sans(13.0, 400.0), DIM).wrap()),
    );
    let conf = format!("{} confidence", confidence_word(a.confidence));
    let conf = match a.confidence {
        sd_attempt::Confidence::None => "Not found".to_string(),
        sd_attempt::Confidence::Confirmed => "Confirmed by birth date or member number".to_string(),
        _ => conf,
    };
    body = body.child(form_row("Confidence", FORM_LABEL_W_NARROW, status_line("evidence-status", confidence_link(a.confidence), &conf), true));
    let shown = matches!(shows, crate::history::Shows::Shown(_));
    body = body.child(form_row("History", FORM_LABEL_W_NARROW, label(shows.text(), theme::sans(14.0, 600.0), if shown { GREEN } else { TEXT }).key("evidence-history"), false));
    let slug = l.shown_slug(id).filter(|_| l.control(id) != Control::NotThisPerson);
    if let Some(c) = chooser(app, id, slug.as_deref()) {
        body = body.child(c);
    }
    if a.confidence == sd_attempt::Confidence::Low && l.control(id) == Control::Automatic {
        body = body.child(form_row_blank(FORM_LABEL_W_NARROW, label("Low confidence never goes out by itself. Check it by hand, then choose Always show.", theme::sans(12.0, 400.0), AMBER).wrap()));
    }
    body = body.child(form_row_blank(FORM_LABEL_W_NARROW, controls(app, id, slug.as_deref())).pt(4.0).pb(10.0).border_sides([0.0, 0.0, 1.0, 0.0], crate::theme::RULE));
    body = body.child(rune::el().h(8.0).a11y_hidden());
    match slug.as_deref().and_then(|s| l.cache.record(s)) {
        None => {
            let text = match (l.control(id), l.matched(id)) {
                (Control::NotThisPerson, _) => "You said the profile found is not this lifter. Nothing about their history is sent.",
                (_, None) => "Not looked up yet. Press Look up lifters.",
                (_, Some(Match::None { .. })) => "No lifter with this name on Attempt. A first meet, or a name written differently.",
                _ => "The profile's facts are not in the saved lookup.",
            };
            body = body.child(form_row_blank(FORM_LABEL_W_NARROW, label(text, theme::sans(14.0, 400.0), DIM).wrap()));
        }
        Some(rec) => {
            let p = sd_attempt::profile(rec, equipment(e), u);
            body = body
                .child(text_row("On record as", rec.name.clone()))
                .child(text_row("Federation", rec.federation.clone().or_else(|| rec.last_meet.as_ref().and_then(|m| m.federation.clone())).unwrap_or_else(|| "Not on record".into())))
                .child(text_row("Weight class", rec.weight_class.as_deref().map_or_else(|| "Not on record".into(), |c| format!("{c} kg"))))
                .child(text_row("Meets on record", p.meets.to_string()))
                .child(text_row(
                    "Last meet",
                    p.last_meet.as_ref().map_or_else(|| "Not on record".into(), |m| [Date::parse(&m.date).map_or_else(|| m.date.clone(), day), m.name.clone()].join(", ")),
                ))
                .child(text_row("Bests on record", bests(&p, unit)))
                .child(form_row("Attempt address", FORM_LABEL_W_NARROW, value_box("evidence-url", "Attempt address", &p.url), true));
        }
    }
    let line = |c: &Check| match c.outcome {
        Outcome::Pass => check_line(true, &c.reason),
        Outcome::Note => label(c.reason.clone(), theme::sans(14.0, 400.0), DIM).wrap().role("listitem"),
        Outcome::Warn | Outcome::Lowers => finding_line(sd_theme::Level::Warning, &c.reason),
        Outcome::Impossible => finding_line(sd_theme::Level::Warning, &format!("Rules it out: {}", c.reason)),
    };
    let mut checks = col().key("evidence-checks").role("list").label("Checks").gap(6.0);
    for c in a.checks.iter().filter(|c| c.kind != Kind::Age) {
        checks = checks.child(line(c));
    }
    body = body.child(top_row("Checks", checks).pt(10.0));
    // The "Age" group: from the registration list (a birth YEAR and the age on the meet day,
    // never the date), then every age check.
    let mut age = col().key("evidence-age").role("list").label("Age").gap(6.0);
    if let Some(b) = crate::registration::of(app, id).and_then(|g| g.birth) {
        let (young, old) = b.age_on(crate::registration::meet_date(app));
        let years = if young == old { format!("{old}") } else { format!("{young} or {old}") };
        age = age.child(label(format!("Born {}, {years} on the meet day (registration list)", b.year()), theme::sans(14.0, 500.0), TEXT).key("evidence-born").wrap());
    }
    for c in a.checks.iter().filter(|c| c.kind == Kind::Age) {
        age = age.child(line(c));
    }
    body = body.child(top_row("Age", age).pt(10.0));
    if let Some(c) = l.candidates(id).into_iter().find(|c| Some(c.slug.as_str()) == slug.as_deref())
        && !(c.reasons_for.is_empty() && c.reasons_against.is_empty())
    {
        let mut why = col().key("evidence-reasons").role("list").label("Matcher's reasons").gap(6.0);
        for r in &c.reasons_for {
            why = why.child(check_line(true, r));
        }
        for r in &c.reasons_against {
            why = why.child(finding_line(sd_theme::Level::Warning, r));
        }
        body = body.child(top_row("Matcher's reasons", why).pt(10.0));
    }
    body
}
