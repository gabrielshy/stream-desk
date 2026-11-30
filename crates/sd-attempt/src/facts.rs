//! The facts the live show uses, from a confirmed [`LifterRecord`]. Pure functions, no network.
//!
//! # Units
//! A [`Profile`] is in the meet's units. Kilograms are kept to 2 decimals (the archive's own
//! precision). Pounds are `kg * 2.20462262185` rounded to 0.1 lb: that turns a best set at a pound
//! meet (stored as e.g. 213.19 kg) back into exactly 470.0 lb, so repeating it is not a "PR".
//! `attempts_today` and `weight` given to the PR functions must be in the same units.
//!
//! # PR rules (data contract v1 extensions, "Lifter history and personal records")
//! * No claim at all for a lifter whose record has `meets == 0` (a confirmed first-timer).
//! * Lift: `lift.by = weight - best[lift]` when that is above 0 after rounding (0.01 kg, 0.1 lb).
//!   The best is the record's best before today; earlier good attempts today do not raise it, so
//!   a second PR today is still measured from the old best. A best of `None` (no record in that
//!   lift) gives no claim, never an automatic PR.
//! * Total: "the total would be" the sd-core total (`sd_core::standings::roster::total`) of the
//!   lifter's attempts today with THIS attempt counted as good: for each lift the division
//!   includes, its best good attempt (this attempt's lift: the heavier of this attempt and any
//!   earlier good one). It exists only when every included lift then has a good attempt, so
//!   before the last lift of the division it exists only for the attempt that completes the set
//!   or later. `total.by` is that minus the record's best total, when above 0 after rounding;
//!   no best total means no claim.
//! * [`pr_set`] (for `last.pr`): only a GOOD decided attempt, measured with only the attempts
//!   decided before it (earlier lifts in meet order, earlier attempts of the same lift), so the
//!   answer does not change when later lifts come in. `None` unless something was a PR.

use serde::{Deserialize, Serialize};

use sd_core::standings::roster::total;
use sd_model::{Attempt, Attempts, Entrant, Lift, LiftSet, Verdict};

use crate::types::{Equipment, LifterRecord, Units};

pub const LB_PER_KG: f64 = 2.204_622_621_85;

/// A kilogram value in `units`, rounded as the module docs say.
pub fn to_units(kg: f64, units: Units) -> f32 {
    match units {
        Units::Kg => ((kg * 100.0).round() / 100.0) as f32,
        Units::Lb => ((kg * LB_PER_KG * 10.0).round() / 10.0) as f32,
    }
}

fn round_by(v: f32, units: Units) -> f32 {
    let scale = match units {
        Units::Kg => 100.0,
        Units::Lb => 10.0,
    };
    ((f64::from(v) * scale).round() / scale) as f32
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct LastMeet {
    pub date: String,
    pub name: String,
}

/// Bests before today in the meet's units; `None` where the archive has none.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Best {
    pub squat: Option<f32>,
    pub bench: Option<f32>,
    pub dead: Option<f32>,
    pub total: Option<f32>,
}

impl Best {
    pub fn of(&self, lift: Lift) -> Option<f32> {
        match lift {
            Lift::Squat => self.squat,
            Lift::Bench => self.bench,
            Lift::Dead => self.dead,
        }
    }
}

/// The contract's `profile`. Serializes exactly to it; the other fields are for the app.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Profile {
    /// Always "attempt".
    pub source: String,
    pub url: String,
    pub meets: u32,
    pub last_meet: Option<LastMeet>,
    pub best: Best,
    #[serde(skip)]
    pub slug: String,
    #[serde(skip)]
    pub units: Units,
    /// The equipment whose bests are in `best`; `None` when none could be chosen.
    #[serde(skip)]
    pub equipment: Option<Equipment>,
    /// The server's credit line, to show wherever these facts are shown.
    #[serde(skip)]
    pub attribution: Option<String>,
}

/// The profile for a division of `equipment` (`None`: the archive's main equipment for the
/// lifter) in the meet's `units`. Bests come from the record's `bests` entry for that equipment
/// only; with no such entry every best is `None`.
pub fn profile(record: &LifterRecord, equipment: Option<Equipment>, units: Units) -> Profile {
    let label = match equipment {
        Some(e) => Some(e.archive_label().to_owned()),
        None => record.equipment.clone(),
    };
    let bests = label.as_deref().and_then(|l| record.bests.iter().find(|b| b.equipment.eq_ignore_ascii_case(l)));
    let conv = |v: Option<f64>| v.filter(|x| *x > 0.0).map(|x| to_units(x, units));
    let best = bests.map_or_else(Best::default, |b| Best {
        squat: conv(b.squat_kg),
        bench: conv(b.bench_kg),
        dead: conv(b.deadlift_kg),
        total: conv(b.total_kg),
    });
    let last_meet = record.last_meet.as_ref().and_then(|m| {
        m.date.clone().map(|date| LastMeet { date, name: m.name.clone().unwrap_or_default() })
    });
    Profile {
        source: "attempt".into(),
        url: record.page_url(),
        meets: record.meet_count.unwrap_or(0),
        last_meet,
        best,
        slug: record.slug.clone(),
        units,
        equipment: equipment.or_else(|| label.as_deref().and_then(Equipment::from_archive)),
        attribution: record.attribution.clone(),
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct By {
    pub by: f32,
}

/// The contract's `pr` and `last.pr`: `{"lift": {"by": 7.5}, "total": null}`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Pr {
    pub lift: Option<By>,
    pub total: Option<By>,
}

impl Pr {
    pub fn is_pr(&self) -> bool {
        self.lift.is_some() || self.total.is_some()
    }
}

fn above(value: f32, best: Option<f32>, units: Units) -> Option<By> {
    let by = round_by(value - best?, units);
    (by > 0.0).then_some(By { by })
}

/// What the attempt on the bar would be if it is good (see the module docs). `attempt_no` is
/// 1 to 3; `weight` and `attempts_today` in the profile's units.
pub fn pr_if_good(
    profile: &Profile,
    attempts_today: &Attempts,
    lift: Lift,
    attempt_no: u8,
    weight: f32,
    lifts_in_division: LiftSet,
) -> Pr {
    if profile.meets == 0 || !(1..=3).contains(&attempt_no) || !(weight.is_finite() && weight > 0.0) {
        return Pr::default();
    }
    let units = profile.units;
    let lift_pr = above(weight, profile.best.of(lift), units);
    let total_pr = if lifts_in_division.includes(lift) {
        let mut e = Entrant { lifts: lifts_in_division, attempts: *attempts_today, ..Entrant::default() };
        e.attempts.of_mut(lift)[usize::from(attempt_no - 1)] = Attempt { weight: Some(weight), result: Some(Verdict::Good), calls: None };
        total(&e).and_then(|t| above(t, profile.best.total, units))
    } else {
        None
    };
    Pr { lift: lift_pr, total: total_pr }
}

/// `last.pr` for the decided attempt `(lift, attempt_no)`: `Some` only when it was good and set
/// a personal record (see the module docs).
pub fn pr_set(profile: &Profile, attempts_today: &Attempts, decided: (Lift, u8), lifts_in_division: LiftSet) -> Option<Pr> {
    let (lift, n) = decided;
    if !(1..=3).contains(&n) {
        return None;
    }
    let slot = attempts_today.of(lift)[usize::from(n - 1)];
    if slot.result != Some(Verdict::Good) {
        return None;
    }
    let weight = slot.weight?;
    let mut before = Attempts::default();
    for l in Lift::ALL {
        let order = |x: Lift| Lift::ALL.iter().position(|y| *y == x).unwrap_or(0);
        if order(l) < order(lift) {
            *before.of_mut(l) = *attempts_today.of(l);
        } else if l == lift {
            for i in 0..usize::from(n - 1) {
                before.of_mut(l)[i] = attempts_today.of(l)[i];
            }
        }
    }
    let pr = pr_if_good(profile, &before, lift, n, weight, lifts_in_division);
    pr.is_pr().then_some(pr)
}
