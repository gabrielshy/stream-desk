//! The match confidence of one roster lifter, from the saved lookup and the roster, with no
//! network: the app's side of `sd_attempt::confidence` (whose docs state every rule and
//! threshold). What is then sent is decided in `history.rs`. A lifter's team (the roster's team
//! name) gets a home state from its single-profile matches (`sd_attempt::team_state`), so a
//! record from that state passes the STATE check like one from the meet's state.

use sd_attempt::confidence::{Assessment, Facts, TeamState};
use sd_attempt::team_state::{TeamHome, team_home};
use sd_attempt::{Match, Profile, profile};
use sd_model::{Lift, Roster};

use crate::lifters::{equipment, units};
use crate::state::App;

/// The profile being judged for `id`: the one the operator shows, the candidate picked for a
/// check, else the suggestion. With its facts in the meet's units, when they are saved.
pub fn judged(app: &App, roster: &Roster, id: &str) -> Option<Profile> {
    let slug = app.lifters.shown_slug(id)?;
    let record = app.lifters.cache.record(&slug)?;
    let e = roster.first_entry(id);
    Some(profile(record, e.and_then(equipment), units(app, roster)))
}

/// The home state of `team` (roster team name, trimmed, ignoring ASCII case) from its lifters'
/// single-profile matches with a state on record.
pub fn home_of(app: &App, roster: &Roster, team: &str) -> Option<TeamHome> {
    let t = team.trim();
    if t.is_empty() || app.lifters.cache.lifters.is_empty() {
        return None;
    }
    // Called for every lifter assessed: a plain pass over the roster, no sorting or allocation
    // per entrant, each lifter once (their first entry).
    let mut rows: Vec<(String, String)> = Vec::new();
    for e in roster.entrants.iter().filter(|e| e.team.trim().eq_ignore_ascii_case(t)) {
        if rows.iter().any(|(id, _)| *id == e.lifter_id) {
            continue;
        }
        let Some(Match::Confident(c)) = app.lifters.matched(&e.lifter_id) else { continue };
        if let Some(r) = app.lifters.cache.record(&c.slug).and_then(|r| r.region.clone()) {
            rows.push((e.lifter_id.clone(), r));
        }
    }
    team_home(rows.iter().map(|(i, s)| (i.as_str(), s.as_str())))
}

/// The confidence and every check for `id` (see `sd_attempt::confidence`).
pub fn assess(app: &App, roster: &Roster, id: &str) -> Assessment {
    let l = &app.lifters;
    // A rejected match keeps the matcher's confidence; `history.rs` sends nothing for it.
    let slug = l.shown_slug(id);
    let record = slug.as_deref().and_then(|s| l.cache.record(s));
    let p = record.and(judged(app, roster, id));
    let e = roster.first_entry(id);
    let reg = crate::registration::of(app, id);
    let meets = slug.as_deref().and_then(|s| sd_attempt::meets::saved(&l.cache, s));
    let today = if reg.is_some() { crate::registration::meet_date(app) } else { l.today() };
    let home = e.and_then(|e| home_of(app, roster, &e.team));
    let team = home.as_ref().map(|h| TeamState { state: h.state.as_str(), teammates: h.teammates_of(id) });
    let opener = |lift: Lift| e.filter(|e| e.lifts.includes(lift)).and_then(|e| e.attempts.of(lift)[0].weight);
    let facts = Facts {
        record,
        profile: p.as_ref(),
        division: e.map_or("", |e| e.division.as_str()),
        openers: [opener(Lift::Squat), opener(Lift::Bench), opener(Lift::Dead)],
        meet_state: l.meet_state.text.trim(),
        team,
        today,
        birth: reg.and_then(|r| r.birth),
        sheet_state: reg.map(|r| r.state.as_str()),
        member: reg.map(|r| r.member.as_str()),
        meets: meets.as_deref(),
    };
    sd_attempt::confidence::assess(l.matched(id), &facts)
}
