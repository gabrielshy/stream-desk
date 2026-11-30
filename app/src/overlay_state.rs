//! What the overlay is sent about the meet, assembled in one place (`design/contract-v1-extensions.md`).
//!
//! [`Feed`] keeps what `MeetState` has no room for: the latest LiftingCast roster (every lifter of
//! the meet), the last decided attempt, the decision hold, the fixed flight order and the pace.
//! [`send`] builds `contract::state_with` from it, or sends `contract::stale` once instead.
//!
//! * The roster used is LiftingCast's ([`sd_liftingcast::Update::Roster`]) with each lifter that
//!   `MeetState` lists given `MeetState`'s attempts (the roster is coalesced, so it may lag a
//!   second). The demo meet has no roster: one is made from its lifters.
//! * `lifters`: the whole flight in lifting order: the lifter on the platform, then LiftingCast's
//!   order of those still to come (`MeetState::upcoming`), then the rest of the flight by their
//!   next attempt (number, then entered weight, then lot), lifters done with the lift last by lot.
//! * `next`: the next two lifters of that order who have an entered attempt left in the lift; at
//!   the end of a flight, then the first lifters of the next round on the platform (the next
//!   flight of the session for this lift, else the first flight of the next lift), by attempt,
//!   entered weight and lot.
//! * Decision hold: when the lights come in, the decided lifter stays `currentId` with the lights
//!   for [`HOLD_S`] or until the next clock starts, whichever is first, even once LiftingCast has
//!   called the next lifter (who then comes second in `lifters`), also when the call came in the
//!   same update as the decision. The Now dock never holds.
//! * `last`: the most recent decision, the attempt `decided.rs` finds (whoever is on the platform
//!   afterwards); while a replay is on air it stays the replayed lifter.
//! * `flightOrder`: the flight by opening attempt of the lift, worked out when the flight, lift,
//!   session or platform shown changes and fixed until then.
//! * `stale`: sent once (never a `state`) when there is no lifter on the platform, no meet, or the
//!   data is late (`Effect::LifterData(false)`); the next `state` clears it.
//! * `event`: sent when it changes, after an overlay connects, and with each periodic resend.
//! * Lifter history (`profile`, `pr`, `bestLifters`, `last.pr`, `last.prLikely`): only what
//!   `history.rs` allows under the trust rules, built in the same `state`.

use std::borrow::Cow;
use std::collections::HashSet;

use sd_core::contract::{self, EventInfo, Extras, FlightOrder, FlightOrderRow, Flags, Last, NextUp, Record, StandingRow, Standings};
use sd_core::pace::Estimate;
use serde_json::Value;
use sd_core::standings::roster::{class_board, has_rival, lift_finished, place_if_successful, session_finished};
use sd_model::{Entrant, Lift, LiftSet, Lifter, MeetState, Roster, Scene, Verdict};

use crate::effects::STATE_RESEND_S;
use crate::state::{App, ordinal};

/// Seconds the decided lifter stays `currentId` after the lights.
pub const HOLD_S: f64 = 6.0;
/// Decisions before the pace line shows.
pub const PACE_MIN: usize = 5;

/// The decided lifter, as the overlay keeps showing them.
#[derive(Clone, Debug, PartialEq)]
pub struct Hold {
    /// The meet as it was when the lights came in: `current_id` is the decided lifter.
    pub meet: MeetState,
    /// Rune clock seconds.
    pub until: f64,
}

/// Platform, session, flight and lift: what fixes the flight order.
type OrderKey = (String, Option<u32>, String, Lift);

#[derive(Default)]
pub struct Feed {
    /// The latest `Update::Roster`; `None` without a LiftingCast session.
    pub roster: Option<Roster>,
    /// The most recent decision.
    pub last: Option<Last>,
    /// Every attempt decided since the meet started (`decided.rs`), so none counts twice.
    pub decided: HashSet<crate::decided::Key>,
    /// What `last` sends: `last`, except while a replay is on air.
    on_air_last: Option<Last>,
    pub hold: Option<Hold>,
    order: Option<(OrderKey, FlightOrder)>,
    /// Decision times (Rune clock), cleared at a break and when the flight or lift changes.
    pub pace: Estimate,
    /// The session was finished at the last check (`None`: not checked yet).
    session_done: Option<bool>,
    sent_event: Option<String>,
    stale_sent: bool,
}

impl Feed {
    /// No meet any more: everything but the roster goes.
    pub fn clear_meet(&mut self) {
        let roster = self.roster.take();
        *self = Feed { roster, ..Feed::default() };
    }
}

// ---------------------------------------------------------------- the roster and the lifting order

pub fn lifter_of(e: &Entrant) -> Lifter {
    Lifter {
        id: e.lifter_id.clone(),
        name: e.name.clone(),
        team: e.team.clone(),
        class_label: e.class_label.clone(),
        lot: e.lot,
        flight: e.flight.clone(),
        attempts: e.attempts,
    }
}

/// The demo meet's stand-in roster: its lifters, one class per class line.
fn synthesized(lifters: &[&Lifter]) -> Roster {
    let entrants = lifters
        .iter()
        .map(|l| Entrant {
            lifter_id: l.id.clone(),
            name: l.name.clone(),
            team: l.team.clone(),
            division_id: l.class_label.clone(),
            division: l.class_label.clone(),
            class_label: l.class_label.clone(),
            flight: l.flight.clone(),
            lot: l.lot,
            attempts: l.attempts,
            ..Entrant::default()
        })
        .collect();
    Roster { entrants, units: String::new(), federation: String::new() }
}

pub fn verdict_of(lights: [Verdict; 3]) -> Verdict {
    if lights.iter().filter(|v| **v == Verdict::Good).count() >= 2 { Verdict::Good } else { Verdict::Bad }
}

/// The held lifter with the decided attempt's result filled in from the lights when the data has
/// none yet.
fn held_lifter(hold: &Hold, roster: &Roster) -> Option<Lifter> {
    let m = &hold.meet;
    let mut l = m.current()?.clone();
    if let Some(e) = roster.first_entry(&l.id) {
        l.attempts = e.attempts;
    }
    let slot = usize::from(m.attempt.clamp(1, 3) - 1);
    let a = &mut l.attempts.of_mut(m.lift)[slot];
    if a.result.is_none() {
        a.result = m.lights.map(verdict_of);
    }
    Some(l)
}

/// The roster with `meet`'s lifters' attempts (fresher than a coalesced roster) and the held
/// lifter's result.
fn merged<'a>(feed: &'a Feed, meet: &MeetState) -> Cow<'a, Roster> {
    let mut r = match &feed.roster {
        Some(r) => Cow::Borrowed(r),
        None => {
            let mut all: Vec<&Lifter> = meet.lifters.iter().collect();
            if let Some(h) = feed.hold.as_ref().and_then(|h| h.meet.current())
                && !all.iter().any(|l| l.id == h.id)
            {
                all.push(h);
            }
            Cow::Owned(synthesized(&all))
        }
    };
    let stale = |r: &Roster, l: &Lifter| r.entrants.iter().any(|e| e.lifter_id == l.id && e.attempts != l.attempts);
    if meet.lifters.iter().any(|l| stale(&r, l)) {
        let owned = r.to_mut();
        for l in &meet.lifters {
            for e in owned.entrants.iter_mut().filter(|e| e.lifter_id == l.id) {
                e.attempts = l.attempts;
            }
        }
    }
    if let Some(h) = &feed.hold
        && let Some(l) = held_lifter(h, &r)
        && stale(&r, &l)
    {
        for e in r.to_mut().entrants.iter_mut().filter(|e| e.lifter_id == l.id) {
            e.attempts = l.attempts;
        }
    }
    r
}

/// The next attempt of `lift` without a result: (number, entered weight).
pub fn next_attempt(l: &Lifter, lift: Lift) -> Option<(u8, Option<f32>)> {
    let slots = l.attempts.of(lift);
    let i = slots.iter().position(|a| a.result.is_none())?;
    Some((u8::try_from(i + 1).unwrap_or(3), slots[i].weight))
}

/// The lifter's division includes `lift` (all three when the roster does not know them).
pub fn includes(roster: &Roster, id: &str, lift: Lift) -> bool {
    roster.first_entry(id).map_or(LiftSet::default(), |e| e.lifts).includes(lift)
}

/// Platform, session and flight of a lifter, from the roster.
fn flight_key(roster: &Roster, id: &str, flight: &str) -> (String, Option<u32>, String) {
    match roster.first_entry(id) {
        Some(e) => (e.platform_id.clone(), e.session, e.flight.clone()),
        None => (String::new(), None, flight.to_owned()),
    }
}

/// One lifter per id (their first entry) of the flight `key`.
fn flight_members<'a>(roster: &'a Roster, key: &(String, Option<u32>, String)) -> Vec<&'a Entrant> {
    let mut out: Vec<&Entrant> = Vec::new();
    for e in &roster.entrants {
        if e.platform_id == key.0 && e.session == key.1 && e.flight == key.2 && !out.iter().any(|o| o.lifter_id == e.lifter_id) {
            out.push(e);
        }
    }
    out
}

/// The whole flight in lifting order: `head` (the lifter on the platform, or the held lifter and
/// then the one called), `upcoming` (LiftingCast's order), then the rest of the flight.
fn ordered<'m>(roster: &Roster, upcoming: impl Iterator<Item = &'m Lifter>, head: Vec<Lifter>, lift: Lift, key: &(String, Option<u32>, String)) -> Vec<Lifter> {
    let mut out = head;
    for l in upcoming {
        if !out.iter().any(|o| o.id == l.id) {
            out.push(l.clone());
        }
    }
    let mut rest: Vec<Lifter> = flight_members(roster, key).into_iter().filter(|e| !out.iter().any(|o| o.id == e.lifter_id)).map(lifter_of).collect();
    rest.sort_by(|a, b| {
        let k = |l: &Lifter| match next_attempt(l, lift) {
            Some((n, w)) => (0u8, n, w.unwrap_or(f32::INFINITY)),
            None => (1, 0, 0.0),
        };
        let (ka, kb) = (k(a), k(b));
        ka.0.cmp(&kb.0).then(ka.1.cmp(&kb.1)).then(ka.2.total_cmp(&kb.2)).then(a.lot.cmp(&b.lot)).then(a.id.cmp(&b.id))
    });
    out.extend(rest);
    out
}

/// The round after the flight `key` on its platform and session: the next flight of the session
/// lifting `lift`, else the first flight of the next lift, with the lifters who have an entered
/// attempt left in it, by attempt, weight and lot.
fn following(roster: &Roster, key: &(String, Option<u32>, String), lift: Lift) -> Option<(Lift, Vec<Lifter>)> {
    let mut members: Vec<&Entrant> = Vec::new();
    for e in roster.entrants.iter().filter(|e| e.platform_id == key.0 && e.session == key.1) {
        if !members.iter().any(|m| m.lifter_id == e.lifter_id) {
            members.push(e);
        }
    }
    let mut flights: Vec<&str> = members.iter().map(|e| e.flight.as_str()).collect();
    flights.sort_unstable();
    flights.dedup();
    let later = flights.iter().filter(|f| **f > key.2.as_str()).map(|f| (lift, *f));
    let next_lifts = Lift::ALL.into_iter().skip_while(|l| *l != lift).skip(1).flat_map(|l| flights.iter().map(move |f| (l, *f)));
    for (l, f) in later.chain(next_lifts) {
        let mut up: Vec<(u8, f32, Lifter)> = members
            .iter()
            .filter(|e| e.flight == f && e.lifts.includes(l))
            .filter_map(|e| {
                let lifter = lifter_of(e);
                match next_attempt(&lifter, l) {
                    Some((n, Some(w))) => Some((n, w, lifter)),
                    _ => None,
                }
            })
            .collect();
        if !up.is_empty() {
            up.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.total_cmp(&b.1)).then(a.2.lot.cmp(&b.2.lot)).then(a.2.id.cmp(&b.2.id)));
            return Some((l, up.into_iter().map(|(_, _, x)| x).collect()));
        }
    }
    None
}

/// A meet to show and the roster it was worked out from.
pub struct Shown<'a> {
    /// `lifters` is the whole flight in lifting order, the current lifter first.
    pub meet: MeetState,
    pub roster: Cow<'a, Roster>,
    /// The next round, when the flight has fewer than two lifters left (see [`following`]).
    pub after: Option<(Lift, Vec<Lifter>)>,
}

impl<'a> Shown<'a> {
    fn new(meet: MeetState, roster: Cow<'a, Roster>, key: &(String, Option<u32>, String)) -> Shown<'a> {
        let mut s = Shown { meet, roster, after: None };
        if s.in_flight().count() < 2 {
            s.after = following(&s.roster, key, s.meet.lift);
        }
        s
    }

    /// Lifters after the first with an entered attempt left in the lift.
    fn in_flight(&self) -> impl Iterator<Item = (&Lifter, u8, Option<f32>)> {
        let lift = self.meet.lift;
        self.meet.lifters.iter().skip(1).filter_map(move |l| match next_attempt(l, lift) {
            Some((n, Some(w))) if includes(&self.roster, &l.id, lift) => Some((l, n, Some(w))),
            _ => None,
        })
    }

    /// The next two lifters: (lifter, attempt, weight). See the module notes.
    pub fn next(&self) -> Vec<(&Lifter, u8, Option<f32>)> {
        let after = self.after.iter().flat_map(|(lift, ls)| ls.iter().filter_map(move |l| next_attempt(l, *lift).map(|(n, w)| (l, n, w))));
        self.in_flight().chain(after).take(2).collect()
    }

    /// Attempts of the lift still to be decided in the flight.
    pub fn attempts_left(&self) -> u32 {
        let lift = self.meet.lift;
        let n: usize = self.meet.lifters.iter().filter(|l| includes(&self.roster, &l.id, lift)).map(|l| l.attempts.of(lift).iter().filter(|a| a.result.is_none()).count()).sum();
        u32::try_from(n).unwrap_or(u32::MAX)
    }
}

/// Lifter `id` has a rival in their class, in the roster the standings are made from
/// ([`merged`]); for the engine's `class_rival` before a good lift is handled. False with no meet.
pub fn class_rival(app: &App, id: &str) -> bool {
    app.meet.as_ref().is_some_and(|m| has_rival(&merged(&app.feed, m), id))
}

/// The meet as the Now dock shows it: the lifter LiftingCast has on the platform, no hold.
pub fn real(app: &App) -> Option<Shown<'_>> {
    let meet = app.meet.as_ref()?;
    let current = meet.current()?.clone();
    let roster = merged(&app.feed, meet);
    let key = flight_key(&roster, &current.id, &meet.flight);
    let lifters = ordered(&roster, meet.upcoming(), vec![current], meet.lift, &key);
    Some(Shown::new(MeetState { lifters, ..meet.clone() }, roster, &key))
}

/// The meet as the overlay shows it: [`real`], or the held lifter while the hold lasts. The
/// lifter called comes second when in the same flight; one called from the next flight is not in
/// `lifters` (the held flight) but leads `next`.
fn shown(app: &App) -> Option<Shown<'_>> {
    let Some(hold) = &app.feed.hold else { return real(app) };
    let meet = app.meet.as_ref()?;
    let roster = merged(&app.feed, meet);
    let Some(held) = held_lifter(hold, &roster) else { return real(app) };
    let h = &hold.meet;
    let key = flight_key(&roster, &held.id, &h.flight);
    let mut head = vec![held];
    let called = meet.current().filter(|c| c.id != head[0].id && flight_key(&roster, &c.id, &meet.flight) == key && meet.lift == h.lift);
    let upcoming: Vec<&Lifter> = if called.is_some() || meet.current_id == h.current_id { meet.upcoming().collect() } else { Vec::new() };
    if let Some(c) = called {
        head.push(c.clone());
    }
    let lifters = ordered(&roster, upcoming.into_iter(), head, h.lift, &key);
    let meet = MeetState { lift: h.lift, attempt: h.attempt, flight: h.flight.clone(), division: h.division.clone(), current_id: h.current_id.clone(), clock: None, lights: h.lights, calls: h.calls, lifters };
    Some(Shown::new(meet, roster, &key))
}

// ---------------------------------------------------------------- places, standings, flight order

/// The current lifter's place in class if this attempt is good, and the class size.
pub fn place(s: &Shown) -> Option<(u32, usize)> {
    let id = s.meet.current_id.as_deref()?;
    let place = place_if_successful(&s.roster, id, s.meet.lift, s.meet.attempt)?;
    let e = s.roster.first_entry(id)?;
    Some((place, s.roster.class(&e.division_id, &e.weight_class).count()))
}

/// The current lifter's place in their class now: `None` before their first good lift.
pub fn place_now(s: &Shown) -> Option<u32> {
    let id = s.meet.current_id.as_deref()?;
    let e = s.roster.first_entry(id)?;
    let board = class_board(&s.roster, &e.division_id, &e.weight_class);
    let r = board.rows.iter().find(|r| r.lifter_id == id)?;
    (r.squat.is_some() || r.bench.is_some() || r.dead.is_some()).then_some(r.place)
}

/// The Now dock's "If successful": "2nd of 21 in class".
pub fn place_text(app: &App) -> Option<String> {
    let (p, n) = place(&real(app)?)?;
    Some(format!("{} of {n} in class", ordinal(p)))
}

fn standings(s: &Shown) -> Option<Standings> {
    let id = s.meet.current_id.as_deref()?;
    let e = s.roster.first_entry(id)?;
    let board = class_board(&s.roster, &e.division_id, &e.weight_class);
    let rows = board
        .rows
        .iter()
        .map(|r| StandingRow {
            id: r.lifter_id.clone(),
            name: r.name.clone(),
            team: r.team.clone(),
            place: r.place,
            squat: r.squat,
            bench: r.bench,
            dead: r.dead,
            subtotal: r.subtotal,
            total: r.total,
            bombed_out: r.bombed_out,
            current: r.lifter_id == id,
        })
        .collect();
    let division = if board.class_label.is_empty() { e.class_label.clone() } else { board.class_label.clone() };
    Some(Standings { division, scored_by: board.scored_by_other.clone(), rows })
}

/// The flight by opening attempt of `lift`: entered openers lightest first, then lot.
fn opening_order(roster: &Roster, key: &OrderKey) -> FlightOrder {
    let (platform, session, flight, lift) = key.clone();
    let mut rows: Vec<FlightOrderRow> = flight_members(roster, &(platform, session, flight.clone()))
        .into_iter()
        .map(|e| FlightOrderRow { id: e.lifter_id.clone(), name: e.name.clone(), team: e.team.clone(), class_label: e.class_label.clone(), lot: e.lot, weight: e.attempts.of(lift)[0].weight })
        .collect();
    rows.sort_by(|a, b| {
        let w = |r: &FlightOrderRow| r.weight.unwrap_or(f32::INFINITY);
        w(a).total_cmp(&w(b)).then(a.lot.cmp(&b.lot)).then(a.id.cmp(&b.id))
    });
    FlightOrder { flight, lift, rows }
}

fn flags(app: &App) -> Flags {
    let f = app.lc.flags;
    // A record attempt set by hand in a rehearsal replaces LiftingCast's.
    let record = crate::hand::record(app).unwrap_or(f.american_record.then_some(Record::American));
    Flags { record, attempt_change: f.attempt_change_in_progress, jury_overturned: f.jury_overturned }
}

// ---------------------------------------------------------------- the event message

/// The lift the platform lifts next: the current one while the session still has attempts of it
/// to decide, else the next lift its divisions include; `None` after the last.
fn next_lift(members: &[&Entrant], lift: Lift) -> Option<Lift> {
    let lifting: Vec<&&Entrant> = members.iter().filter(|e| e.lifts.includes(lift)).collect();
    if lifting.is_empty() || !lifting.iter().all(|e| lift_finished(e, lift)) {
        return Some(lift);
    }
    Lift::ALL.into_iter().skip_while(|l| *l != lift).skip(1).find(|l| members.iter().any(|e| e.lifts.includes(*l)))
}

pub fn event_info(app: &App) -> Option<EventInfo> {
    let meet = app.meet.as_ref()?;
    let roster = merged(&app.feed, meet);
    let id = meet.current_id.as_deref().or_else(|| meet.lifters.first().map(|l| l.id.as_str()));
    let (platform, session, _) = id.map_or((String::new(), None, meet.flight.clone()), |id| flight_key(&roster, id, &meet.flight));
    let members: Vec<&Entrant> = roster.entrants.iter().filter(|e| e.platform_id == platform && e.session == session).collect();
    let mut flights: Vec<String> = members.iter().map(|e| e.flight.clone()).filter(|f| !f.is_empty()).collect();
    flights.sort();
    flights.dedup();
    Some(EventInfo {
        meet: app.lc.meet_name().unwrap_or(&app.meet_name).to_string(),
        session,
        flight: meet.flight.clone(),
        flights,
        lift: meet.lift,
        next_lift: next_lift(&members, meet.lift),
        platform: app.lc.platform_name().map(str::to_string),
    })
}

/// Sends `event` if it differs from the last one sent (or `force`).
pub fn send_event(app: &mut App, force: bool) {
    let Some(info) = event_info(app) else { return };
    let json = contract::event(&info);
    if force || app.feed.sent_event.as_deref() != Some(json.as_str()) {
        app.out.send(|| json.clone());
        app.feed.sent_event = Some(json);
    }
}

// ---------------------------------------------------------------- sending

/// The `state` to send now, or `None` when the overlay should hide lifter data.
pub fn build(app: &mut App) -> Option<String> {
    if !app.out.lifter_data {
        return None;
    }
    let replay_on = app.engine.desk.replay || app.engine.desk.scene == Scene::Replay;
    if !replay_on {
        app.feed.on_air_last = app.feed.last.clone();
    }
    let (json, order, used, prs) = {
        let s = shown(app)?;
        // `currentId` is always a lifter of `lifters` (the first), never null.
        let id = s.meet.current()?.id.clone();
        let (platform, session, flight) = flight_key(&s.roster, &id, &s.meet.flight);
        let key: OrderKey = (platform, session, flight, s.meet.lift);
        // Fixed while the key stays the same.
        let order = match &app.feed.order {
            Some((k, o)) if *k == key => o.clone(),
            _ => opening_order(&s.roster, &key),
        };
        let history = crate::history::fields(app, &s, app.feed.on_air_last.as_ref());
        // `decision` while the lights are on the bar, `last.decision` for the attempt in `last`.
        let decision = s.meet.lights.map(|l| crate::reasons::decision(app, s.meet.lift, verdict_of(l), l, s.meet.calls.as_ref()));
        let last = app.feed.on_air_last.clone().map(|mut last| {
            last.decision = last.lights.map(|l| crate::reasons::decision(app, last.lift, last.result.unwrap_or(verdict_of(l)), l, last.calls.as_ref()));
            last
        });
        let extras = Extras {
            profile: history.profile,
            pr: history.pr,
            best_lifters: history.best_lifters,
            last_pr: history.last_pr,
            last_pr_likely: None,
            units: app.lc.unit().to_string(),
            next: s.next().into_iter().map(|(l, attempt, weight)| NextUp { id: l.id.clone(), name: l.name.clone(), team: l.team.clone(), weight, attempt }).collect(),
            if_successful: place(&s).map(|(p, _)| p),
            last,
            decision,
            flags: flags(app),
            standings: standings(&s),
            flight_order: Some(order.clone()),
        };
        let mut json = contract::state_with(&s.meet, &extras);
        let prs = crate::history::prs_value(&history.prs, &app.lifters.prs_seen, &s.roster);
        let card = if app.lifters.card { app.lifters.card_s } else { 0 };
        if let Ok(Value::Object(mut map)) = serde_json::from_str::<Value>(&json) {
            // The contract's additions sd_core does not place: `ifSuccessful.from`, `cardSeconds`
            // and `prsToday` (`design/contract-v1-extensions.md`).
            let from = place_now(&s);
            let at = extras.if_successful;
            // No rival: the place cannot change, so no panel data at all, not even `from`.
            let rival = s.meet.current_id.as_deref().is_some_and(|id| has_rival(&s.roster, id));
            map.insert("ifSuccessful".into(), if !rival || (at.is_none() && from.is_none()) { Value::Null } else { serde_json::json!({"place": at, "from": from}) });
            map.insert("cardSeconds".into(), Value::from(card));
            if let Some(p) = prs {
                map.insert("prsToday".into(), p);
            }
            json = Value::Object(map).to_string();
        }
        (json, (key, order), history.used, history.prs.into_iter().map(|r| r.key).collect::<Vec<_>>())
    };
    app.feed.order = Some(order);
    app.lifters.used.extend(used);
    for k in prs {
        if !app.lifters.prs_seen.contains(&k) {
            app.lifters.prs_seen.push(k);
        }
    }
    Some(json)
}

/// Sends `state` (and `event` if it changed) now and schedules the resend; or `stale`, once.
pub fn send(app: &mut App, clock: f64) {
    app.out.state_due = false;
    match build(app) {
        Some(json) => {
            if app.tour.is_some() {
                crate::autotest_check::on_state(app, &json);
            }
            app.out.send(|| json);
            app.feed.stale_sent = false;
            app.out.next_state_at = (app.out.server.is_some()).then_some(clock + STATE_RESEND_S);
        }
        None => send_stale(app),
    }
    send_event(app, false);
}

/// `stale` once, and no more resends until the next `state`.
pub fn send_stale(app: &mut App) {
    app.out.next_state_at = None;
    if !app.feed.stale_sent {
        app.feed.stale_sent = true;
        app.out.send(contract::stale);
    }
}

/// From `dispatch::poll`: the periodic resend of `state`, with `event` and `replay` (the server
/// replays only the five v1 types to an overlay that connects later). True when it was due.
pub fn resend(app: &mut App, clock: f64) -> bool {
    match app.out.next_state_at {
        Some(due) if clock >= due => {
            send(app, clock);
            send_event(app, true);
            let speed = crate::effects::replay_speed_pct(&app.engine.rules);
            app.out.send(|| contract::replay(speed));
            true
        }
        _ => false,
    }
}

/// An overlay connected: `event` and `replay` (not replayed by the server), and `stale` again if
/// lifter data is hidden (the server replays the last `state` it has).
pub fn on_connect(app: &mut App) {
    send_event(app, true);
    let speed = crate::effects::replay_speed_pct(&app.engine.rules);
    app.out.send(|| contract::replay(speed));
    if app.feed.stale_sent {
        app.out.send(contract::stale);
    }
}

/// From `dispatch::poll`: ends a hold whose time is up, and sends the lifter now called.
pub fn tick(app: &mut App, clock: f64) -> bool {
    if app.feed.hold.as_ref().is_some_and(|h| clock >= h.until) {
        app.feed.hold = None;
        send(app, clock);
        return true;
    }
    false
}

/// When [`tick`] next has something to do.
pub fn next_due(app: &App) -> Option<f64> {
    app.feed.hold.as_ref().map(|h| h.until)
}

// ---------------------------------------------------------------- meet changes

/// Is the session of the lifter on the platform finished? `None` without a LiftingCast roster.
fn session_done(app: &App, meet: &MeetState) -> Option<bool> {
    app.feed.roster.as_ref()?;
    let id = meet.current_id.as_deref().or_else(|| meet.lifters.first().map(|l| l.id.as_str()))?;
    let roster = merged(&app.feed, meet);
    let e = roster.first_entry(id)?;
    let session = e.session?;
    Some(session_finished(&roster, &e.platform_id, session))
}

/// The session just became finished (and was seen unfinished before).
fn session_ended(app: &mut App, meet: &MeetState) -> bool {
    let Some(now) = session_done(app, meet) else { return false };
    let before = app.feed.session_done.replace(now);
    before == Some(false) && now
}

/// A decision `decided.rs` found: kept as `last` and counted for the pace; with its lights known
/// the hold starts, on `base` (the meet the lifter was on the platform in).
fn record(app: &mut App, f: &crate::decided::Found, base: Option<&MeetState>, clock: f64) {
    app.feed.decided.insert(f.key());
    app.feed.last = Some(f.last());
    if f.lights.is_some()
        && let Some(base) = base
    {
        app.feed.hold = Some(Hold { meet: f.hold_meet(base), until: clock + HOLD_S });
    }
    app.feed.pace.push(clock);
}

/// From `dispatch::meet_changed`, before `next` replaces the meet: the attempt the update decided
/// (returned, for the clip and the timestamps), the decision hold, `last`, the pace, and the
/// session end worked out from the roster (which replaces `diff`'s, made from the lifters
/// `MeetState` lists, while a LiftingCast roster is known).
pub fn on_meet(app: &mut App, next: &MeetState, events: &mut Vec<sd_core::MeetEvent>, clock: f64) -> Option<crate::decided::Found> {
    use sd_core::MeetEvent as E;
    let found = {
        let seen = |k: &crate::decided::Key| app.feed.decided.contains(k);
        crate::decided::on_meet(app.meet.as_ref(), next, app.feed.roster.as_ref(), events, &seen)
    };
    if let Some(f) = &found {
        let on_platform = next.current_id.as_deref() == Some(f.lifter.id.as_str());
        let base = if on_platform { Some(next.clone()) } else { app.meet.clone() };
        record(app, f, base.as_ref(), clock);
    } else if app.meet.as_ref().is_some_and(|m| m.lights.is_none())
        && !events.contains(&E::LifterCalled)
        && let (Some(lights), Some(last)) = (next.lights, app.feed.last.as_mut())
        && last.lights.is_none()
        && next.current_id.as_deref() == Some(last.id.as_str())
        && (last.lift, last.attempt) == (next.lift, next.attempt)
    {
        // The result came first and the lights now: the same decision, held with its lights.
        last.lights = Some(lights);
        last.calls = next.calls;
        app.feed.hold = Some(Hold { meet: next.clone(), until: clock + HOLD_S });
    }
    if events.contains(&E::ClockStarted) {
        app.feed.hold = None;
    }
    if events.iter().any(|e| matches!(e, E::FlightStarted | E::LiftChanged)) {
        app.feed.pace.clear();
    }
    if app.feed.roster.is_some() {
        events.retain(|e| *e != E::SessionEnded);
        if session_ended(app, next) {
            let at = events.iter().position(|e| matches!(e, E::FlightStarted | E::LiftChanged | E::ClockStarted)).unwrap_or(events.len());
            events.insert(at, E::SessionEnded);
        }
    }
    found
}

/// `Update::Roster`: kept, an attempt it decided recorded (with its clip and timestamps line),
/// the place and session end worked out again, and the overlay updated.
pub fn on_roster(app: &mut App, roster: Roster, clock: f64) {
    let found = match (&app.feed.roster, &app.meet) {
        (Some(old), Some(meet)) => {
            let seen = |k: &crate::decided::Key| app.feed.decided.contains(k);
            crate::decided::on_roster(Some(meet), old, &roster, &seen)
        }
        _ => None,
    };
    app.feed.roster = Some(roster);
    crate::lifters::sync_meet(app);
    let Some(meet) = app.meet.clone() else { return };
    if let Some(f) = found {
        record(app, &f, None, clock);
        let d = crate::clips::decided(app, &f);
        crate::clips::on_meet(app, Some(&d), clock);
        crate::timestamps::on_meet(app, &meet, &[], Some(&d));
    }
    app.if_successful = place_text(app);
    if session_ended(app, &meet) {
        crate::dispatch::dispatch(app, sd_core::Event::Meet(sd_core::MeetEvent::SessionEnded), clock);
    }
    send(app, clock);
}

/// The pace line: "About 70 s per attempt. This flight ends around 3:40 pm." Shown from
/// [`PACE_MIN`] decisions on.
pub fn pace_line(app: &App, s: &Shown) -> Option<String> {
    let pace = &app.feed.pace;
    if pace.len() < PACE_MIN {
        return None;
    }
    let per = pace.secs_per_attempt()?.round();
    let left = pace.secs_to_end_of_flight(s.attempts_left())?;
    let end = time_of_day(app.log_clock)? + left;
    let (h, m) = (end / 3600 % 24, end / 60 % 60);
    let (h12, half) = (if h % 12 == 0 { 12 } else { h % 12 }, if h < 12 { "am" } else { "pm" });
    Some(format!("About {per:.0} s per attempt. This flight ends around {h12}:{m:02} {half}."))
}

/// Seconds since midnight on the log clock ("12:43" for headless scenes, else local time).
fn time_of_day(clock: crate::state::LogClock) -> Option<u32> {
    match clock {
        crate::state::LogClock::Fixed(t) => {
            let (h, m) = t.split_once(':')?;
            Some(h.trim().parse::<u32>().ok()? * 3600 + m.trim().parse::<u32>().ok()? * 60)
        }
        crate::state::LogClock::Wall => {
            let ms = rune::time::system_now().duration_since(rune::time::UNIX_EPOCH).map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(0));
            let t = rune::time::LocalTime::at(ms);
            Some(t.hour * 3600 + t.minute * 60 + t.second)
        }
    }
}
