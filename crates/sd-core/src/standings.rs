//! Best lifts, subtotals, totals, ranking and the "if successful" place.
//!
//! Only best lift, subtotal, total and place are computed; there are no federation rules.
//!
//! Ranking rules (bodyweight is not in the data, so these are stand-ins):
//! * Lifters are ranked only against others with the same `class_label`.
//! * Rank is by the *running total*: the sum of each lift's best good attempt so far, a lift
//!   with no good attempt counting as 0. A lifter mid-meet is therefore ranked on what they
//!   have lifted so far, and moves up as lifts are made.
//! * Ties go to the lower `lot` number (stand-in for the lighter bodyweight rule). Places are
//!   therefore always distinct: 1, 2, 3, ...
//! * `total` itself is `None` until all three lifts have a good attempt; a lifter who has
//!   missed every attempt of one lift has no total (they are still ranked by running total).

use std::cmp::Ordering;

use sd_model::{Lift, Lifter, MeetState, Verdict};

/// The heaviest attempt of `lift` that was judged good, if any.
pub fn best_lift(lifter: &Lifter, lift: Lift) -> Option<f32> {
    lifter
        .attempts
        .of(lift)
        .iter()
        .filter(|a| a.result == Some(Verdict::Good))
        .filter_map(|a| a.weight)
        .max_by(f32::total_cmp)
}

/// Squat plus bench, counting only lifts with a good attempt. `None` when neither has one.
pub fn subtotal(lifter: &Lifter) -> Option<f32> {
    let squat = best_lift(lifter, Lift::Squat);
    let bench = best_lift(lifter, Lift::Bench);
    if squat.is_none() && bench.is_none() {
        None
    } else {
        Some(squat.unwrap_or(0.0) + bench.unwrap_or(0.0))
    }
}

/// Squat plus bench plus deadlift, only once all three lifts have a good attempt.
pub fn total(lifter: &Lifter) -> Option<f32> {
    Some(best_lift(lifter, Lift::Squat)? + best_lift(lifter, Lift::Bench)? + best_lift(lifter, Lift::Dead)?)
}

/// Sum of the best good attempts so far, a lift without one counting 0. This is what ranking uses.
pub fn running_total(lifter: &Lifter) -> f32 {
    Lift::ALL.iter().filter_map(|&l| best_lift(lifter, l)).sum()
}

/// One leaderboard line.
#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    /// 1-based place within the lifter's class.
    pub place: u32,
    pub id: String,
    pub name: String,
    pub team: String,
    pub class_label: String,
    pub lot: u32,
    pub squat: Option<f32>,
    pub bench: Option<f32>,
    pub dead: Option<f32>,
    pub subtotal: Option<f32>,
    pub total: Option<f32>,
    pub running_total: f32,
}

fn row(lifter: &Lifter, place: u32) -> Row {
    Row {
        place,
        id: lifter.id.clone(),
        name: lifter.name.clone(),
        team: lifter.team.clone(),
        class_label: lifter.class_label.clone(),
        lot: lifter.lot,
        squat: best_lift(lifter, Lift::Squat),
        bench: best_lift(lifter, Lift::Bench),
        dead: best_lift(lifter, Lift::Dead),
        subtotal: subtotal(lifter),
        total: total(lifter),
        running_total: running_total(lifter),
    }
}

/// `Less` when `a` ranks ahead of `b`: higher running total first, then lower lot.
fn rank_order(a: &Lifter, b: &Lifter) -> Ordering {
    running_total(b).total_cmp(&running_total(a)).then(a.lot.cmp(&b.lot))
}

/// Every lifter ranked within their class. Classes appear in order of first appearance in
/// `meet.lifters`; within a class rows run from place 1 down.
pub fn leaderboard(meet: &MeetState) -> Vec<Row> {
    let mut classes: Vec<&str> = Vec::new();
    for l in &meet.lifters {
        if !classes.contains(&l.class_label.as_str()) {
            classes.push(&l.class_label);
        }
    }
    let mut out = Vec::with_capacity(meet.lifters.len());
    for class in classes {
        let mut group: Vec<&Lifter> = meet.lifters.iter().filter(|l| l.class_label == class).collect();
        group.sort_by(|a, b| rank_order(a, b));
        out.extend(group.into_iter().zip(1..).map(|(l, place)| row(l, place)));
    }
    out
}

/// The place the current lifter would hold in their class if the current attempt
/// (`meet.lift`, `meet.attempt`) were good. Other lifters count as they stand now.
/// `None` when there is no current lifter or the attempt has no weight entered yet.
pub fn place_if_successful(meet: &MeetState) -> Option<u32> {
    let current = meet.current()?;
    let idx = usize::from(meet.attempt).checked_sub(1).filter(|i| *i < 3)?;
    current.attempts.of(meet.lift)[idx].weight?;
    let mut hypothetical = current.clone();
    hypothetical.attempts.of_mut(meet.lift)[idx].result = Some(Verdict::Good);
    let ahead = meet
        .lifters
        .iter()
        .filter(|o| o.id != current.id && o.class_label == current.class_label)
        .filter(|o| rank_order(o, &hypothetical) == Ordering::Less)
        .count();
    Some(u32::try_from(ahead).unwrap_or(u32::MAX).saturating_add(1))
}

pub mod roster;

#[cfg(test)]
mod tests;
