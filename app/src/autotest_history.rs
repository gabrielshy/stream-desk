//! The Auto test's invented lifter history (`autotest.rs`): a lookup cache held only in memory,
//! in the same `sd_attempt` structures the real lookup fills, so `history.rs` treats the
//! invented lifters as it treats real ones (lifter card, "COMP PR ATTEMPT", `prsToday`).
//!
//! Eight of the nine invented lifters (`sd_core::sim::tour::LIFTERS`) have a record: their bests
//! per lift (the ones the simulator plans a third attempt 2.5 kg above), a best total, three
//! invented meets on record dated before today, and a single exact match with nothing against
//! it, so the match confidence is high. The ninth was looked up and not found. Every name, team,
//! meet and record is made up. Nothing here reads or writes a file.

use sd_attempt::{Cache, CachedLifter, CachedPerson, Candidate, Conflict, Date, EquipmentBests, LifterRecord, Match, MeetRef};
use sd_core::sim::tour::{Invented, LIFTERS};
use serde_json::json;

use crate::lifters::Lifters;

/// The credit line the invented records carry.
pub const ATTRIBUTION: &str = "Invented lifter history for the Auto test. Not from Attempt.";

/// The invented meets on record: (name, days before today, share of the best total).
const MEETS: [(&str, i32, f64); 3] = [("Gulf Coast Open", 120, 1.0), ("Bayou Classic", 300, 0.97), ("Pineywoods Pull", 520, 0.94)];

/// The slug of an invented record.
pub fn slug(p: &Invented) -> String {
    format!("auto-test-{}", p.name.to_lowercase().replace(' ', "-"))
}

fn record(p: &Invented, today: Date, region: Option<String>) -> LifterRecord {
    let best = p.best.map(f64::from);
    // A best total a little under the three bests together (they came at different meets).
    let total = best.iter().sum::<f64>() - 10.0;
    let date = |days: i32| Date(today.0 - days).to_string();
    let (last_name, last_days, _) = MEETS[0];
    LifterRecord {
        name: p.name.into(),
        slug: slug(p),
        url: None,
        sex: Some(p.sex.to_lowercase()),
        country: Some("USA".into()),
        region,
        weight_class: Some(p.class.into()),
        equipment: Some("Raw".into()),
        federation: Some("USAPL".into()),
        meet_count: Some(u32::try_from(MEETS.len()).unwrap_or(3)),
        best_total_kg: Some(total),
        bests: vec![EquipmentBests {
            equipment: "Raw".into(),
            meets: Some(u32::try_from(MEETS.len()).unwrap_or(3)),
            squat_kg: Some(best[0]),
            bench_kg: Some(best[1]),
            deadlift_kg: Some(best[2]),
            total_kg: Some(total),
            total_meet: Some(last_name.into()),
            total_date: Some(date(last_days)),
            dots: None,
        }],
        last_meet: Some(MeetRef { name: Some(last_name.into()), date: Some(date(last_days)), federation: Some("USAPL".into()), total_kg: Some(total), place: Some("2".into()) }),
        attribution: Some(ATTRIBUTION.into()),
        ..LifterRecord::default()
    }
}

/// The invented cache, for the meet's state and "today" as `real` has them.
pub fn cache(real: &Lifters) -> Cache {
    let today = real.today();
    let state = real.meet_state.text.trim();
    let region = (!state.is_empty()).then(|| state.to_uppercase());
    let mut c = Cache::default();
    for p in &LIFTERS {
        let mut person = CachedPerson { name_key: sd_attempt::name_key(p.name), searched: today, ..CachedPerson::unsearched() };
        if !p.history {
            person.matched = Match::None { searched: true };
            c.people.insert(p.id.into(), person);
            continue;
        }
        let rec = record(p, today, region.clone());
        person.matched = Match::Confident(Candidate {
            slug: rec.slug.clone(),
            name: rec.name.clone(),
            url: rec.page_url(),
            score: 9,
            reasons_for: ["Same sex", "Same class", "Competed in USAPL", "Has raw results", "Last meet within 2 years"].map(String::from).to_vec(),
            reasons_against: Vec::new(),
            conflict: Conflict::None,
        });
        let rows: Vec<serde_json::Value> = MEETS
            .iter()
            .map(|(name, days, share)| json!({"date": Date(today.0 - days).to_string(), "meet": name, "federation": "USAPL", "total": (rec.best_total_kg.unwrap_or(0.0) * share / 2.5).round() * 2.5}))
            .collect();
        sd_attempt::meets::save(&mut c, &rec.slug, today, rows);
        c.lifters.insert(rec.slug.clone(), CachedLifter { fetched: today, record: rec });
        c.people.insert(p.id.into(), person);
    }
    c
}
