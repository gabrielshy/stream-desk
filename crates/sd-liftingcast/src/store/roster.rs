//! The whole meet as a [`Roster`]: every lifter on every platform, one entrant per division entry.

use std::collections::{HashMap, HashSet};

use sd_model::{Entrant, LiftSet, Roster};

use super::{Doc, Store};
use crate::docs::{AttemptDoc, DivisionRef, LifterDoc};

impl Store {
    /// Every lifter document of the meet, sorted by lifter id; for each, one [`Entrant`] per entry
    /// of `lifter.divisions` in the order given (a repeated `divisionId` is kept once). A lifter with
    /// no division entry still gets one entrant, with empty division fields and all three lifts.
    /// A division document that is missing gives empty names, all three lifts and an empty
    /// `score_by`; `lifts` absent from the division also means all three.
    pub fn roster(&self) -> Roster {
        let mut lifters: Vec<(&String, &LifterDoc)> = self
            .docs
            .iter()
            .filter_map(|(id, d)| match d {
                Doc::Lifter(l) => Some((id, l)),
                _ => None,
            })
            .collect();
        lifters.sort_by(|a, b| a.0.cmp(b.0));
        let mut attempts: Vec<(&String, &AttemptDoc)> = self
            .docs
            .iter()
            .filter_map(|(id, d)| match d {
                Doc::Attempt(a) => Some((id, a)),
                _ => None,
            })
            .collect();
        attempts.sort_by(|a, b| a.0.cmp(b.0));
        let mut by_lifter: HashMap<&str, Vec<&AttemptDoc>> = HashMap::new();
        for (_, a) in attempts {
            if let Some(l) = a.lifter_id.as_deref() {
                by_lifter.entry(l).or_default().push(a);
            }
        }

        let no_division = DivisionRef::default();
        let mut entrants = Vec::new();
        for (id, l) in lifters {
            let base = self.build_lifter(id, l, by_lifter.get(id.as_str()).map(Vec::as_slice).unwrap_or(&[]));
            let mut seen: HashSet<Option<&str>> = HashSet::new();
            let mut entries: Vec<&DivisionRef> =
                l.divisions.iter().filter(|e| seen.insert(e.division_id.as_deref())).collect();
            if entries.is_empty() {
                entries.push(&no_division);
            }
            for entry in entries {
                let (division, weight_class, class_label) = self.entry_class(entry);
                entrants.push(Entrant {
                    lifter_id: base.id.clone(),
                    name: base.name.clone(),
                    team: base.team.clone(),
                    division_id: entry.division_id.clone().unwrap_or_default(),
                    division: division.and_then(|d| d.name.as_deref()).map(str::trim).unwrap_or_default().to_owned(),
                    weight_class,
                    class_label,
                    lifts: division.and_then(|d| d.lifts.as_ref()).map_or(LiftSet::default(), |s| s.to_set()),
                    score_by: division.and_then(|d| d.score_by.clone()).unwrap_or_default(),
                    session: l.session.filter(|n| n.fract() == 0.0 && *n >= 0.0 && *n <= f64::from(u32::MAX)).map(|n| n as u32),
                    flight: base.flight.clone(),
                    platform_id: l.platform_id.clone().unwrap_or_default(),
                    lot: base.lot,
                    body_weight: l.body_weight.filter(|w| *w > 0.0 && *w < f64::from(f32::MAX)).map(|w| w as f32),
                    attempts: base.attempts,
                    sex: l.gender.as_deref().map(str::trim).unwrap_or_default().to_owned(),
                    raw_or_equipped: entry.raw_or_equipped.as_deref().map(str::trim).unwrap_or_default().to_owned(),
                });
            }
        }
        let meet = self.meet_doc();
        Roster {
            entrants,
            units: meet.and_then(|m| m.units.clone()).unwrap_or_default(),
            federation: meet.and_then(|m| m.federation.as_deref()).map(str::trim).unwrap_or_default().to_owned(),
        }
    }
}
