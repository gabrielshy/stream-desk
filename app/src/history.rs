//! What the overlay and the commentator page are sent about lifter history: the one place that
//! decides (`design/contract-v1-extensions.md`, "Lifter history, personal records and the If
//! successful panel"). Both pages get the same message stream: a lifter's history is sent to
//! everyone or not at all.
//!
//! [`verdict`] for a lifter, with the setting S ("Show history for") and the lifter's control C
//! (`lifters::Control`) and confidence K (`confidence.rs`):
//! * S Off: nothing for anyone.
//! * C "Not this person" or "Never show": nothing.
//! * C "Always show": shown, `confidence` "confirmed", with the profile the operator chose.
//! * C "Automatic": shown when K is confirmed (by birth date or member number) or high, or K is
//!   medium and S is "High and medium"; never low.
//! * Shown also needs the profile's facts saved, and a record with meets on it: a first-timer
//!   (`meets` 0) gets no `profile`, `pr`, `last.pr` or `prsToday` row.
//!
//! Fields: `profile` (with `confidence`), `pr` and `last.pr` with `from`, `to` and `by` (meet
//! units), `prsToday` (records set today by lifters whose history is shown, newest first, 12
//! rows) and `bestLifters` (today's lifting only, for everyone). `ifSuccessful` and
//! `cardSeconds` are added by `overlay_state.rs`; they need no history.

use serde_json::{Value, json};

use sd_attempt::{Confidence, Event, Formula, Pr, Profile};
use sd_core::contract::Last;
use sd_model::{Lift, Roster};

use crate::lifters::{Control, FormulaChoice, OnStream, equipment, units};
use crate::overlay_state::Shown;
use crate::state::App;

/// Rows of `prsToday` at most.
pub const PRS_ROWS: usize = 12;

/// What happens to a lifter's history, in the Lifters tab's words.
#[derive(Clone, Debug, PartialEq)]
pub enum Shows {
    /// Sent; the word is `profile.confidence`.
    Shown(&'static str),
    HiddenConfidence(Confidence),
    HiddenByYou,
    NotThisPerson,
    /// No profile, or its facts are not saved, or a first meet.
    NoRecord,
    Off,
}

impl Shows {
    pub fn text(&self) -> String {
        match self {
            Shows::Shown(_) => "Shown".into(),
            Shows::HiddenConfidence(Confidence::None) | Shows::NoRecord => "No record".into(),
            Shows::HiddenConfidence(c) => format!("Hidden: {} confidence", c.id()),
            Shows::HiddenByYou => "Hidden by you".into(),
            Shows::NotThisPerson => "Not this person".into(),
            Shows::Off => "Hidden: history is off".into(),
        }
    }
}

/// The decision for one lifter, and the profile sent when it is shown.
pub fn verdict(app: &App, roster: &Roster, id: &str) -> (Shows, Option<Profile>) {
    let l = &app.lifters;
    let control = l.control(id);
    match control {
        Control::NotThisPerson => return (Shows::NotThisPerson, None),
        Control::Never => return (Shows::HiddenByYou, None),
        _ if l.on_stream == OnStream::Off => return (Shows::Off, None),
        _ => {}
    }
    let word = match control {
        Control::Always(_) => "confirmed",
        _ => {
            let k = crate::confidence::assess(app, roster, id).confidence;
            let shown = k >= Confidence::High || (k == Confidence::Medium && l.on_stream == OnStream::Medium);
            if !shown {
                return (Shows::HiddenConfidence(k), None);
            }
            k.id()
        }
    };
    match crate::confidence::judged(app, roster, id).filter(|p| p.meets > 0) {
        Some(p) => (Shows::Shown(word), Some(p)),
        None => (Shows::NoRecord, None),
    }
}

/// The profile sent for `id`, when their history is shown.
pub fn shown(app: &App, roster: &Roster, id: &str) -> Option<(Profile, &'static str)> {
    match verdict(app, roster, id) {
        (Shows::Shown(word), Some(p)) => Some((p, word)),
        _ => None,
    }
}

/// The history fields of one `state`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Fields {
    pub profile: Option<Value>,
    pub pr: Option<Value>,
    pub best_lifters: Option<Value>,
    pub last_pr: Option<Value>,
    /// Records set today, in meet order, each with its key for "newest first".
    pub prs: Vec<PrRow>,
    /// Lifters whose history these fields carry.
    pub used: Vec<String>,
}

/// One record set today.
#[derive(Clone, Debug, PartialEq)]
pub struct PrRow {
    pub key: (String, Lift, u8, &'static str),
    pub value: Value,
}

fn round(v: f32, p: &Profile) -> f32 {
    let scale = if p.units == sd_attempt::Units::Lb { 10.0 } else { 100.0 };
    ((f64::from(v) * scale).round() / scale) as f32
}

/// `pr` / `last.pr` with `from`, `to` and `by`: the lift's from the best on record to the weight,
/// the total's from the best total on record to that plus `by`.
pub fn pr_json(pr: &Pr, p: &Profile, lift: Lift, weight: f32) -> Value {
    let lift_v = pr.lift.and_then(|b| p.best.of(lift).map(|from| json!({"by": b.by, "from": from, "to": weight})));
    let total_v = pr.total.and_then(|b| p.best.total.map(|from| json!({"by": b.by, "from": from, "to": round(from + b.by, p)})));
    json!({"lift": lift_v, "total": total_v})
}

/// The fields for the meet `s` shows, with `last` the decided attempt being sent.
pub fn fields(app: &App, s: &Shown, last: Option<&Last>) -> Fields {
    let mut out = Fields { best_lifters: best_lifters(app, &s.roster, s.meet.current_id.as_deref()), prs: prs_today(app, &s.roster), ..Fields::default() };
    if let Some(l) = s.meet.current()
        && let Some((p, word)) = shown(app, &s.roster, &l.id)
        && let Some(e) = s.roster.first_entry(&l.id)
    {
        let weight = weight_on_bar(s).unwrap_or(0.0);
        let pr = sd_attempt::pr_if_good(&p, &l.attempts, s.meet.lift, s.meet.attempt, weight, e.lifts);
        if let Ok(Value::Object(mut v)) = serde_json::to_value(&p) {
            v.insert("confidence".into(), Value::from(word));
            out.profile = Some(Value::Object(v));
        }
        out.pr = Some(pr_json(&pr, &p, s.meet.lift, weight));
        out.used.push(l.id.clone());
    }
    if let Some(last) = last
        && let Some((p, _)) = shown(app, &s.roster, &last.id)
        && let Some(e) = s.roster.first_entry(&last.id)
        && let Some(pr) = sd_attempt::pr_set(&p, &e.attempts, (last.lift, last.attempt), e.lifts)
    {
        let w = e.attempts.of(last.lift)[usize::from(last.attempt.clamp(1, 3) - 1)].weight.unwrap_or(0.0);
        out.last_pr = Some(pr_json(&pr, &p, last.lift, w));
        out.used.push(last.id.clone());
    }
    out
}

fn weight_on_bar(s: &Shown) -> Option<f32> {
    let l = s.meet.current()?;
    l.attempts.of(s.meet.lift)[usize::from(s.meet.attempt.clamp(1, 3) - 1)].weight
}

/// Every record on record set today by a lifter whose history is shown, in meet order (lift,
/// attempt, lot).
pub fn prs_today(app: &App, roster: &Roster) -> Vec<PrRow> {
    let mut rows = Vec::new();
    let people = crate::lifters::lifters_of(roster);
    for lift in Lift::ALL {
        for n in 1..=3u8 {
            let mut by_lot: Vec<_> = people.iter().filter(|e| e.lifts.includes(lift)).collect();
            by_lot.sort_by_key(|e| e.lot);
            for e in by_lot {
                let Some((p, _)) = shown(app, roster, &e.lifter_id) else { continue };
                let Some(pr) = sd_attempt::pr_set(&p, &e.attempts, (lift, n), e.lifts) else { continue };
                let w = e.attempts.of(lift)[usize::from(n - 1)].weight.unwrap_or(0.0);
                let v = pr_json(&pr, &p, lift, w);
                let row = |what: &'static str, b: &Value| PrRow {
                    key: (e.lifter_id.clone(), lift, n, what),
                    value: json!({"id": e.lifter_id, "name": e.name, "class": e.class_label, "what": what, "by": b["by"], "to": b["to"]}),
                };
                if v["lift"].is_object() {
                    rows.push(row(lift_id(lift), &v["lift"]));
                }
                if v["total"].is_object() {
                    rows.push(row("total", &v["total"]));
                }
            }
        }
    }
    rows
}

fn lift_id(l: Lift) -> &'static str {
    match l {
        Lift::Squat => "squat",
        Lift::Bench => "bench",
        Lift::Dead => "dead",
    }
}

/// `prsToday` from the rows, newest first by `seen` (the order rows were first sent; rows not
/// seen yet are the newest, in meet order). `None` until the first record.
pub fn prs_value(rows: &[PrRow], seen: &[(String, Lift, u8, &'static str)], roster: &Roster) -> Option<Value> {
    if rows.is_empty() {
        return None;
    }
    let at = |k: &(String, Lift, u8, &'static str)| seen.iter().position(|s| s == k).unwrap_or(usize::MAX);
    let mut ordered: Vec<(usize, usize, &PrRow)> = rows.iter().enumerate().map(|(i, r)| (at(&r.key), i, r)).collect();
    ordered.sort_by(|a, b| b.0.cmp(&a.0).then(b.1.cmp(&a.1)));
    let mut lifters: Vec<&str> = rows.iter().map(|r| r.key.0.as_str()).collect();
    lifters.sort_unstable();
    lifters.dedup();
    let people = crate::lifters::lifters_of(roster);
    let of = people.iter().filter(|e| Lift::ALL.iter().any(|l| e.attempts.of(*l).iter().any(|a| a.result.is_some()))).count();
    let shown: Vec<Value> = ordered.into_iter().take(PRS_ROWS).map(|(_, _, r)| r.value.clone()).collect();
    Some(json!({"count": rows.len(), "lifters": lifters.len(), "of": of, "rows": shown}))
}

/// `bestLifters` from today's totals and body weights; `None` until a group has a row.
pub fn best_lifters(app: &App, roster: &Roster, current: Option<&str>) -> Option<Value> {
    let contenders = sd_attempt::contenders(roster, |e| sd_attempt::Sex::parse(&e.sex));
    let formula = match app.lifters.formula {
        FormulaChoice::Dots => Formula::Dots,
        FormulaChoice::IpfGl => {
            // One set of coefficients for the meet: equipped only when most entries are.
            let eq = roster.entrants.iter().filter(|e| equipment(e) == Some(sd_attempt::Equipment::Equipped)).count();
            let equipment = if eq * 2 > roster.entrants.len() { sd_attempt::Equipment::Equipped } else { sd_attempt::Equipment::Raw };
            let bench_only = !roster.entrants.is_empty() && roster.entrants.iter().all(|e| !e.lifts.squat && !e.lifts.dead);
            Formula::IpfGl { equipment, event: if bench_only { Event::BenchOnly } else { Event::FullPower } }
        }
    };
    let groups = sd_attempt::best_lifters(&contenders, formula, units(app, roster), current);
    if groups.is_empty() { None } else { serde_json::to_value(&groups).ok() }
}

/// The Now dock's history line for the lifter on the platform: (text, shown). `None` without a
/// lifter on the platform.
pub fn now_line(app: &App) -> Option<(String, bool)> {
    let s = crate::overlay_state::real(app)?;
    let id = s.meet.current_id.as_deref()?;
    let k = crate::confidence::assess(app, &s.roster, id).confidence;
    Some(match verdict(app, &s.roster, id).0 {
        Shows::Shown("confirmed") if app.lifters.control(id) != Control::Automatic => ("History: shown (you chose to show it)".into(), true),
        Shows::Shown("confirmed") => ("History: shown (confirmed by birth date)".into(), true),
        Shows::Shown(w) => (format!("History: shown ({w} confidence)"), true),
        Shows::HiddenConfidence(Confidence::None) | Shows::NoRecord => ("History: no record".into(), false),
        Shows::HiddenConfidence(c) => (format!("History: hidden ({} confidence)", c.id()), false),
        Shows::HiddenByYou => (format!("History: hidden by you ({} confidence)", k.id()), false),
        Shows::NotThisPerson => ("History: hidden, not this person".into(), false),
        Shows::Off => ("History: off".into(), false),
    })
}

/// "Hide" / "Show" for one lifter: Never show or Always show (the profile the tab shows), from
/// the very next message.
pub fn set_shown(app: &mut App, id: &str, show: bool, clock: f64) {
    use crate::lifters::Change;
    let name = app.feed.roster.as_ref().and_then(|r| r.first_entry(id)).map_or_else(|| id.to_owned(), |e| e.name.clone());
    let control = if show {
        match app.lifters.shown_slug(id) {
            Some(slug) => Control::Always(slug),
            None => return,
        }
    } else {
        Control::Never
    };
    crate::lifters::change(app, Change(id.to_owned(), control));
    app.say(if show { format!("History shown for {name}.") } else { format!("History hidden for {name}.") });
    resend(app, clock);
}

/// Sends `state` now, so a change reaches the very next message.
pub fn resend(app: &mut App, clock: f64) {
    if app.meet.is_some() {
        crate::overlay_state::send(app, clock);
    }
}

/// The Now dock's Hide or Show, for the lifter on the platform.
pub fn toggle_current(app: &mut App, clock: f64) {
    let Some((_, shown)) = now_line(app) else { return };
    let Some(id) = crate::overlay_state::real(app).and_then(|s| s.meet.current_id.clone()) else { return };
    set_shown(app, &id, !shown, clock);
}

/// The credit line to save with the timestamps, when any history was sent this run.
pub fn attribution(app: &App) -> Option<String> {
    if app.lifters.used.is_empty() {
        return None;
    }
    let c = &app.lifters.cache;
    let from = app.lifters.used.iter().filter_map(|id| app.lifters.shown_slug(id).and_then(|s| c.record(&s)).and_then(|r| r.attribution.clone())).next();
    Some(from.unwrap_or_else(|| "Lifter history from Attempt (attemptpl.com).".into()))
}

/// "Name: https://www.attemptpl.com/athletes/..." for each lifter whose history was shown this
/// run.
pub fn addresses(app: &App) -> Vec<String> {
    let Some(roster) = crate::lifters::roster(app) else { return Vec::new() };
    let c = &app.lifters.cache;
    crate::lifters::lifters_of(roster)
        .into_iter()
        .filter(|e| app.lifters.used.contains(&e.lifter_id))
        .filter_map(|e| {
            let slug = app.lifters.shown_slug(&e.lifter_id)?;
            let url = c.record(&slug).map_or_else(|| format!("https://www.attemptpl.com/athletes/{slug}"), sd_attempt::LifterRecord::page_url);
            Some(format!("{}: {url}", e.name))
        })
        .collect()
}
