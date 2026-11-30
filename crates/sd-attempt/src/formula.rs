//! DOTS and IPF GL computed locally, and best-lifter standings. Pure, no network.
//!
//! Both formulas match Attempt's `dots` and `goodlift` tools to the 2 decimals they return
//! (checked against recorded answers in `tests/formula.rs`):
//! * DOTS: `total * 500 / (a*bw^4 + b*bw^3 + c*bw^2 + d*bw + e)`, body weight clamped to 40..210 kg
//!   for men and 40..150 kg for women.
//! * IPF GL (2020 coefficients): `total * 100 / (A - B * exp(-C * bw))`, no clamp (the server gives
//!   a score below 35 kg too).
//!
//! [`best_lifters`]: one group per sex (Men, then Women), only lifters with a total, a body weight
//! and a sex; score rounded to 2 decimals; best score first, ties by lighter body weight, then
//! lower lot, then id; at most 10 rows a group, places 1, 2, 3, ...

use serde::{Deserialize, Serialize};

use sd_core::standings::roster::total;
use sd_model::{Entrant, Roster};

use crate::facts::LB_PER_KG;
use crate::types::{Equipment, Sex, Units};

/// A full meet or a bench-only one (IPF GL has separate coefficients).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Event {
    FullPower,
    BenchOnly,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Formula {
    Dots,
    IpfGl { equipment: Equipment, event: Event },
}

impl Formula {
    /// The contract's `formula` value: "DOTS" or "IPF GL".
    pub fn label(self) -> &'static str {
        match self {
            Formula::Dots => "DOTS",
            Formula::IpfGl { .. } => "IPF GL",
        }
    }

    pub fn score(self, sex: Sex, bodyweight_kg: f64, total_kg: f64) -> f64 {
        match self {
            Formula::Dots => dots(sex, bodyweight_kg, total_kg),
            Formula::IpfGl { equipment, event } => goodlift(sex, bodyweight_kg, total_kg, equipment, event),
        }
    }
}

/// DOTS, unrounded.
pub fn dots(sex: Sex, bodyweight_kg: f64, total_kg: f64) -> f64 {
    let (a, b, c, d, e, lo, hi) = match sex {
        Sex::Male => (-0.000_001_093, 0.000_739_129_3, -0.191_875_922_1, 24.090_075_6, -307.750_76, 40.0, 210.0),
        Sex::Female => (-0.000_001_070_6, 0.000_515_856_8, -0.112_665_549_5, 13.617_503_2, -57.962_88, 40.0, 150.0),
    };
    let x: f64 = bodyweight_kg.clamp(lo, hi);
    let denom = a * x.powi(4) + b * x.powi(3) + c * x.powi(2) + d * x + e;
    if denom > 0.0 { total_kg * 500.0 / denom } else { 0.0 }
}

/// IPF GL points, unrounded.
pub fn goodlift(sex: Sex, bodyweight_kg: f64, total_kg: f64, equipment: Equipment, event: Event) -> f64 {
    let (a, b, c) = match (sex, equipment, event) {
        (Sex::Male, Equipment::Raw, Event::FullPower) => (1199.72839, 1025.18162, 0.00921),
        (Sex::Male, Equipment::Equipped, Event::FullPower) => (1236.25115, 1449.21864, 0.01644),
        (Sex::Male, Equipment::Raw, Event::BenchOnly) => (320.98041, 281.40258, 0.01008),
        (Sex::Male, Equipment::Equipped, Event::BenchOnly) => (381.22073, 733.79378, 0.02398),
        (Sex::Female, Equipment::Raw, Event::FullPower) => (610.32796, 1045.59282, 0.03048),
        (Sex::Female, Equipment::Equipped, Event::FullPower) => (758.63878, 949.31382, 0.02435),
        (Sex::Female, Equipment::Raw, Event::BenchOnly) => (142.40398, 442.52671, 0.04724),
        (Sex::Female, Equipment::Equipped, Event::BenchOnly) => (221.82209, 357.00377, 0.02937),
    };
    let denom = a - b * (-c * bodyweight_kg).exp();
    if denom > 0.0 { total_kg * 100.0 / denom } else { 0.0 }
}

/// Rounded as the server rounds: 2 decimals.
pub fn round2(v: f64) -> f64 {
    (v * 100.0).round() / 100.0
}

/// One lifter for best-lifter standings. Body weight and total in the meet's units.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Contender {
    pub id: String,
    pub name: String,
    pub team: String,
    pub class_label: String,
    pub sex: Option<Sex>,
    pub lot: u32,
    pub body_weight: Option<f32>,
    pub total: Option<f32>,
}

/// One contender per lifter of the roster (their first division), total as sd-core computes it.
/// `sex_of` gives each entrant's sex (the roster does not carry it).
pub fn contenders(roster: &Roster, sex_of: impl Fn(&Entrant) -> Option<Sex>) -> Vec<Contender> {
    let mut out: Vec<Contender> = Vec::new();
    for e in &roster.entrants {
        if out.iter().any(|c| c.id == e.lifter_id) {
            continue;
        }
        out.push(Contender {
            id: e.lifter_id.clone(),
            name: e.name.clone(),
            team: e.team.clone(),
            class_label: e.class_label.clone(),
            sex: sex_of(e),
            lot: e.lot,
            body_weight: e.body_weight,
            total: total(e),
        });
    }
    out
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BestLifterRow {
    pub id: String,
    pub name: String,
    pub team: String,
    #[serde(rename = "class")]
    pub class_label: String,
    pub bodyweight: f32,
    pub total: f32,
    pub score: f64,
    pub place: u32,
    pub current: bool,
}

/// One entry of the contract's `bestLifters`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BestLifterGroup {
    pub group: String,
    pub formula: String,
    pub rows: Vec<BestLifterRow>,
}

/// At most this many rows a group.
pub const BEST_LIFTER_ROWS: usize = 10;

/// Best-lifter standings by `formula` (see the module docs). `units` are the meet's: pounds are
/// converted to kilograms for the formula; rows keep the meet's units. `current_id` marks the
/// lifter on the platform.
pub fn best_lifters(contenders: &[Contender], formula: Formula, units: Units, current_id: Option<&str>) -> Vec<BestLifterGroup> {
    let to_kg = |v: f32| match units {
        Units::Kg => f64::from(v),
        Units::Lb => f64::from(v) / LB_PER_KG,
    };
    let mut groups = Vec::new();
    for sex in [Sex::Male, Sex::Female] {
        let mut rows: Vec<(BestLifterRow, u32)> = contenders
            .iter()
            .filter(|c| c.sex == Some(sex))
            .filter_map(|c| {
                let bw = c.body_weight.filter(|b| *b > 0.0)?;
                let t = c.total.filter(|t| *t > 0.0)?;
                let score = round2(formula.score(sex, to_kg(bw), to_kg(t)));
                let row = BestLifterRow {
                    id: c.id.clone(),
                    name: c.name.clone(),
                    team: c.team.clone(),
                    class_label: c.class_label.clone(),
                    bodyweight: bw,
                    total: t,
                    score,
                    place: 0,
                    current: current_id == Some(c.id.as_str()),
                };
                Some((row, c.lot))
            })
            .collect();
        if rows.is_empty() {
            continue;
        }
        rows.sort_by(|(a, lot_a), (b, lot_b)| {
            b.score
                .total_cmp(&a.score)
                .then(a.bodyweight.total_cmp(&b.bodyweight))
                .then(lot_a.cmp(lot_b))
                .then_with(|| a.id.cmp(&b.id))
        });
        let rows = rows
            .into_iter()
            .take(BEST_LIFTER_ROWS)
            .zip(1u32..)
            .map(|((mut r, _), place)| {
                r.place = place;
                r
            })
            .collect();
        groups.push(BestLifterGroup { group: sex.group().into(), formula: formula.label().into(), rows });
    }
    groups
}
