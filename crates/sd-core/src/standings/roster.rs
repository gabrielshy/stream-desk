//! Standings over the whole meet ([`Roster`]): one division and weight class at a time, across
//! every flight, session and platform.
//!
//! Ranking rules, within one division (`division_id`) and weight class (`weight_class`):
//! * Only the lifts the division includes ([`Entrant::lifts`]) count. A bench-only division
//!   ignores squat and deadlift entirely.
//! * The ranking total is the sum of the best good attempt of each included lift, a lift with no
//!   good attempt counting 0. Lifters who have not started rank by what they have (0).
//! * A lifter has bombed out when an included lift is finished for them (all three attempts of it
//!   have a result) and none of its attempts was good. Bombed-out lifters rank below everyone who
//!   has not bombed out, and among themselves by their ranking total.
//! * Ties (same bombed-out state and same ranking total): when every lifter of the tie has a known
//!   body weight, lighter first; otherwise lower lot first. Then lifter id, so places are always
//!   distinct: 1, 2, 3, ... (Applying "lighter first" only when the whole tie has body weights
//!   keeps the order total: a pairwise "body weight when both known, else lot" can go round in a
//!   circle.)
//! * Only `score_by == "TOTAL"` is ranked officially by total. Any other value (Wilks, DOTS, IPF
//!   points, ...) is still ranked by total here, and [`ClassBoard::scored_by_other`] carries the
//!   value so the caller can say the official ranking uses a formula. An empty `score_by` counts
//!   as total.

use std::cmp::Ordering;

use sd_model::{Entrant, Lift, Roster, Verdict};

/// The heaviest good attempt of `lift`, whether or not the division includes it.
pub fn best(e: &Entrant, lift: Lift) -> Option<f32> {
    e.attempts
        .of(lift)
        .iter()
        .filter(|a| a.result == Some(Verdict::Good))
        .filter_map(|a| a.weight)
        .max_by(f32::total_cmp)
}

/// All three attempts of `lift` have a result.
pub fn lift_finished(e: &Entrant, lift: Lift) -> bool {
    e.attempts.of(lift).iter().all(|a| a.result.is_some())
}

/// An included lift is finished for this entrant with no good attempt.
pub fn bombed_out(e: &Entrant) -> bool {
    e.lifts.lifts().any(|l| lift_finished(e, l) && best(e, l).is_none())
}

/// Sum of the best good attempts of the included lifts so far (0 for a lift without one).
pub fn ranking_total(e: &Entrant) -> f32 {
    e.lifts.lifts().filter_map(|l| best(e, l)).sum()
}

/// The total once every included lift has a good attempt; `None` before that, after a bomb-out,
/// or when the division includes no lift.
pub fn total(e: &Entrant) -> Option<f32> {
    let mut lifts = e.lifts.lifts().peekable();
    lifts.peek()?;
    lifts.map(|l| best(e, l)).sum()
}

/// Squat plus bench over the included ones that have a good attempt; `None` when there is none.
pub fn subtotal(e: &Entrant) -> Option<f32> {
    let parts: Vec<f32> = [Lift::Squat, Lift::Bench]
        .into_iter()
        .filter(|l| e.lifts.includes(*l))
        .filter_map(|l| best(e, l))
        .collect();
    if parts.is_empty() { None } else { Some(parts.iter().sum()) }
}

/// `entrants` in place order (index 0 is 1st). See the module docs for the rules.
pub fn rank<'a>(entrants: impl IntoIterator<Item = &'a Entrant>) -> Vec<&'a Entrant> {
    let mut keyed: Vec<(bool, f32, &Entrant)> =
        entrants.into_iter().map(|e| (bombed_out(e), ranking_total(e), e)).collect();
    keyed.sort_by(|a, b| {
        a.0.cmp(&b.0)
            .then_with(|| b.1.total_cmp(&a.1))
            .then_with(|| a.2.lot.cmp(&b.2.lot))
            .then_with(|| a.2.lifter_id.cmp(&b.2.lifter_id))
    });
    // Within each tie, lighter first when every member has a body weight.
    let mut start = 0;
    while start < keyed.len() {
        let (bomb, tot, _) = keyed[start];
        let len = keyed[start..].iter().take_while(|k| k.0 == bomb && k.1.total_cmp(&tot) == Ordering::Equal).count();
        let tie = &mut keyed[start..start + len.max(1)];
        if tie.len() > 1 && tie.iter().all(|k| k.2.body_weight.is_some_and(f32::is_finite)) {
            tie.sort_by(|a, b| {
                let bw = |k: &(bool, f32, &Entrant)| k.2.body_weight.unwrap_or(f32::INFINITY);
                bw(a).total_cmp(&bw(b))
                    .then_with(|| a.2.lot.cmp(&b.2.lot))
                    .then_with(|| a.2.lifter_id.cmp(&b.2.lifter_id))
            });
        }
        start += len.max(1);
    }
    keyed.into_iter().map(|k| k.2).collect()
}

/// One line of a class board.
#[derive(Clone, Debug, PartialEq)]
pub struct BoardRow {
    /// 1-based place in the class over the whole meet.
    pub place: u32,
    pub lifter_id: String,
    pub name: String,
    pub team: String,
    pub lot: u32,
    pub body_weight: Option<f32>,
    /// Best good attempts; `None` for a lift without one or that the division does not include.
    pub squat: Option<f32>,
    pub bench: Option<f32>,
    pub dead: Option<f32>,
    pub subtotal: Option<f32>,
    pub total: Option<f32>,
    /// What the ranking used (see [`ranking_total`]).
    pub ranking_total: f32,
    pub bombed_out: bool,
}

/// One division and weight class, ranked over the whole meet.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ClassBoard {
    pub division_id: String,
    pub division: String,
    pub weight_class: String,
    pub class_label: String,
    pub lifts: sd_model::LiftSet,
    pub score_by: String,
    /// `Some(score_by)` when the division is officially scored by something other than total.
    pub scored_by_other: Option<String>,
    /// From 1st place down. Empty when nobody is in the class.
    pub rows: Vec<BoardRow>,
}

/// The board of one division and weight class.
pub fn class_board(roster: &Roster, division_id: &str, weight_class: &str) -> ClassBoard {
    let ranked = rank(roster.class(division_id, weight_class));
    let mut board = ClassBoard {
        division_id: division_id.to_owned(),
        weight_class: weight_class.to_owned(),
        ..ClassBoard::default()
    };
    if let Some(first) = ranked.first() {
        board.division = first.division.clone();
        board.class_label = first.class_label.clone();
        board.lifts = first.lifts;
        board.score_by = first.score_by.clone();
        let s = first.score_by.trim();
        if !s.is_empty() && !s.eq_ignore_ascii_case("TOTAL") {
            board.scored_by_other = Some(first.score_by.clone());
        }
    }
    board.rows = ranked.into_iter().zip(1u32..).map(|(e, place)| row(e, place)).collect();
    board
}

fn row(e: &Entrant, place: u32) -> BoardRow {
    let included = |l: Lift| if e.lifts.includes(l) { best(e, l) } else { None };
    BoardRow {
        place,
        lifter_id: e.lifter_id.clone(),
        name: e.name.clone(),
        team: e.team.clone(),
        lot: e.lot,
        body_weight: e.body_weight,
        squat: included(Lift::Squat),
        bench: included(Lift::Bench),
        dead: included(Lift::Dead),
        subtotal: subtotal(e),
        total: total(e),
        ranking_total: ranking_total(e),
        bombed_out: bombed_out(e),
    }
}

/// Someone else in the lifter's FIRST division's class (the group [`place_if_successful`] ranks
/// within) is still in it, i.e. has not bombed out. Without such a rival the lifter cannot finish
/// anywhere but first, so a place "if successful" is not news
/// (`design/contract-v1-extensions.md`, display revisions). `false` for a lifter not in the roster.
/// The model has no withdrawn state, so bombing out is the only way to be out.
pub fn has_rival(roster: &Roster, lifter_id: &str) -> bool {
    roster.first_entry(lifter_id).is_some_and(|entry| {
        roster.class(&entry.division_id, &entry.weight_class).any(|e| e.lifter_id != lifter_id && !bombed_out(e))
    })
}

/// The place the lifter would hold in their FIRST division's class, over the whole meet, if
/// attempt `attempt_no` (1..=3) of `lift` were good. Others count as they stand now.
/// `None` when the lifter is not in the roster, the attempt number is not 1..=3, the division does
/// not include `lift`, the attempt has no weight entered, or the lifter has no rival (see
/// [`has_rival`]).
pub fn place_if_successful(roster: &Roster, lifter_id: &str, lift: Lift, attempt_no: u8) -> Option<u32> {
    let entry = roster.first_entry(lifter_id)?;
    let idx = usize::from(attempt_no).checked_sub(1).filter(|i| *i < 3)?;
    if !entry.lifts.includes(lift) || !has_rival(roster, lifter_id) {
        return None;
    }
    entry.attempts.of(lift)[idx].weight?;
    let mut hypothetical = entry.clone();
    hypothetical.attempts.of_mut(lift)[idx].result = Some(Verdict::Good);
    let others = roster.class(&entry.division_id, &entry.weight_class).filter(|e| e.lifter_id != lifter_id);
    let ranked = rank(others.chain(std::iter::once(&hypothetical)));
    let at = ranked.iter().position(|e| std::ptr::eq(*e, &hypothetical))?;
    Some(u32::try_from(at).unwrap_or(u32::MAX).saturating_add(1))
}

/// This entrant has nothing left to lift: the third attempt of the last lift the division
/// includes has a result, or they have bombed out. A division with no lift is done.
pub fn entrant_done(e: &Entrant) -> bool {
    match e.lifts.last() {
        Some(last) => e.attempts.of(last)[2].result.is_some() || bombed_out(e),
        None => true,
    }
}

/// True when the platform and session have at least one entrant and every one of them is done
/// (see [`entrant_done`]). A lifter in two divisions must be done in both. A lifter who never
/// enters their last third attempt (and has not bombed out) keeps the session open.
pub fn session_finished(roster: &Roster, platform_id: &str, session: u32) -> bool {
    let mut any = false;
    for e in roster.session(platform_id, session) {
        any = true;
        if !entrant_done(e) {
            return false;
        }
    }
    any
}

#[cfg(test)]
mod tests;
