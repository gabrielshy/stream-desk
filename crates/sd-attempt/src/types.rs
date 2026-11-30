//! The caller's input ([`Person`]) and Attempt's answers as this crate reads them
//! ([`SearchPage`], [`LifterRecord`]). Server weights are kilograms, dates `yyyy-mm-dd`.
//!
//! The server types keep every field optional that the server could leave out or send as `null`,
//! so a sparse answer still reads; only the slug (and the name) is required.

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Sex {
    Male,
    Female,
}

impl Sex {
    /// The value Attempt's tools take and give: `"male"` or `"female"`.
    pub fn api(self) -> &'static str {
        match self {
            Sex::Male => "male",
            Sex::Female => "female",
        }
    }

    /// Reads Attempt's `sex` field (`"male"`, `"female"`; also `M`/`F`).
    pub fn parse(s: &str) -> Option<Sex> {
        match s.trim().to_ascii_lowercase().as_str() {
            "male" | "m" | "men" => Some(Sex::Male),
            "female" | "f" | "women" => Some(Sex::Female),
            _ => None,
        }
    }

    /// The best-lifter group name: "Men" or "Women".
    pub fn group(self) -> &'static str {
        match self {
            Sex::Male => "Men",
            Sex::Female => "Women",
        }
    }
}

/// Raw or equipped, as a division declares it. On Attempt's side, `Raw` means results recorded
/// as "Raw" and `Equipped` means "Single-ply" (see [`Equipment::archive_label`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Equipment {
    Raw,
    Equipped,
}

impl Equipment {
    /// The archive's equipment label whose bests count for this division. Wraps and multi-ply
    /// results are never mixed in: a wraps squat or a multi-ply bench is not comparable.
    pub fn archive_label(self) -> &'static str {
        match self {
            Equipment::Raw => "Raw",
            Equipment::Equipped => "Single-ply",
        }
    }

    /// Reads an archive label: "Raw" is raw, "Single-ply" is equipped, anything else `None`.
    pub fn from_archive(label: &str) -> Option<Equipment> {
        let l = label.trim().to_ascii_lowercase();
        match l.as_str() {
            "raw" => Some(Equipment::Raw),
            "single-ply" => Some(Equipment::Equipped),
            _ => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Equipment::Raw => "raw",
            Equipment::Equipped => "equipped",
        }
    }
}

/// The meet's units. Attempt always answers in kilograms; [`crate::Profile`] converts.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Units {
    #[default]
    Kg,
    Lb,
}

impl Units {
    /// From `Roster::units` (`"KG"`, `"LB"`; anything else, including empty, is kilograms).
    pub fn from_roster(units: &str) -> Units {
        if units.trim().eq_ignore_ascii_case("lb") || units.trim().eq_ignore_ascii_case("lbs") {
            Units::Lb
        } else {
            Units::Kg
        }
    }
}

/// One lifter to look up, as the app knows them from the meet's entries. Body weight and the
/// opening-total hint are KILOGRAMS whatever the meet's units; `weight_class` is a kilogram class
/// as LiftingCast names it ("82.5", "100+").
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Person {
    /// The caller's id (the app's `lifter_id`); the cache key for the match and the decision.
    pub id: String,
    pub name: String,
    pub sex: Option<Sex>,
    pub team: String,
    /// Federation code as OpenPowerlifting writes it ("USAPL", "USPA"), when known.
    pub federation: Option<String>,
    pub division: String,
    pub raw_or_equipped: Option<Equipment>,
    pub weight_class: String,
    pub body_weight: Option<f32>,
    /// Sum of today's declared openers in kilograms, when all are known.
    pub opening_total_hint: Option<f32>,
}

/// One `search_lifters` hit.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SearchHit {
    pub name: String,
    pub slug: String,
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub sex: Option<String>,
    #[serde(default)]
    pub weight_class: Option<String>,
    #[serde(default)]
    pub equipment: Option<String>,
    #[serde(default)]
    pub best_total_kg: Option<f64>,
    #[serde(default)]
    pub best_dots: Option<f64>,
    #[serde(default)]
    pub meet_count: Option<u32>,
    #[serde(default)]
    pub country: Option<String>,
    #[serde(default)]
    pub region: Option<String>,
}

/// One page of `search_lifters` (25 hits a page).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SearchPage {
    #[serde(default)]
    pub matched: Option<u32>,
    #[serde(default)]
    pub next_cursor: Option<String>,
    #[serde(default)]
    pub items: Vec<SearchHit>,
    #[serde(default)]
    pub attribution: Option<String>,
}

/// Bests in one equipment, from `get_lifter`'s `bests`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct EquipmentBests {
    pub equipment: String,
    #[serde(default)]
    pub meets: Option<u32>,
    #[serde(default)]
    pub squat_kg: Option<f64>,
    #[serde(default)]
    pub bench_kg: Option<f64>,
    #[serde(default)]
    pub deadlift_kg: Option<f64>,
    #[serde(default)]
    pub total_kg: Option<f64>,
    #[serde(default)]
    pub total_meet: Option<String>,
    #[serde(default)]
    pub total_date: Option<String>,
    #[serde(default)]
    pub dots: Option<f64>,
}

/// A meet reference from `get_lifter` (`last_meet`).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct MeetRef {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub date: Option<String>,
    #[serde(default)]
    pub federation: Option<String>,
    #[serde(default)]
    pub total_kg: Option<f64>,
    #[serde(default)]
    pub place: Option<String>,
}

/// `get_lifter`'s answer: one lifter's competition record in brief.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct LifterRecord {
    pub name: String,
    pub slug: String,
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub sex: Option<String>,
    #[serde(default)]
    pub country: Option<String>,
    #[serde(default)]
    pub region: Option<String>,
    #[serde(default)]
    pub weight_class: Option<String>,
    /// The archive's main equipment for this lifter ("Raw", "Single-ply", ...).
    #[serde(default)]
    pub equipment: Option<String>,
    #[serde(default)]
    pub federation: Option<String>,
    #[serde(default)]
    pub meet_count: Option<u32>,
    #[serde(default)]
    pub best_total_kg: Option<f64>,
    #[serde(default)]
    pub best_dots: Option<f64>,
    #[serde(default)]
    pub bests: Vec<EquipmentBests>,
    #[serde(default)]
    pub last_meet: Option<MeetRef>,
    #[serde(default)]
    pub upcoming_meet: Option<serde_json::Value>,
    #[serde(default)]
    pub attribution: Option<String>,
    /// A federation membership number, should the archive ever send one (it does not today).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub member_id: Option<String>,
}

impl LifterRecord {
    /// The bests recorded in `equipment`'s archive label, if any.
    pub fn bests_for(&self, equipment: Equipment) -> Option<&EquipmentBests> {
        self.bests.iter().find(|b| b.equipment.eq_ignore_ascii_case(equipment.archive_label()))
    }

    /// The Attempt page: the server's `url`, else built from the slug.
    pub fn page_url(&self) -> String {
        self.url.clone().unwrap_or_else(|| format!("https://www.attemptpl.com/athletes/{}", self.slug))
    }
}
