//! Serde types for the LiftingCast documents the reader understands.
//!
//! The schema was checked against live public meets on 2026-11-21 (see the real fixture in
//! `tests/fixtures/`). Every field is still optional, unknown fields are ignored, and a field of an
//! unexpected type reads as `None` instead of failing the whole document. Every document also
//! carries a `changes` audit list, which is ignored.

use std::collections::BTreeMap;

use serde::de::DeserializeOwned;
use serde::{Deserialize, Deserializer};
use serde_json::Value;

use sd_model::{Cards, Lift, LiftSet, RefCall, RefPos, Verdict};

/// Document type, taken from the first letter of `_id`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DocKind {
    Attempt,
    Division,
    Entry,
    Lifter,
    Meet,
    Platform,
    Referee,
    RestrictedLifter,
    RestrictedMeet,
    WeightClass,
}

impl DocKind {
    /// `None` for ids with an unknown prefix (including `_design/...`).
    pub fn of_id(id: &str) -> Option<DocKind> {
        Some(match id.as_bytes().first()? {
            b'a' => DocKind::Attempt,
            b'd' => DocKind::Division,
            b'e' => DocKind::Entry,
            b'l' => DocKind::Lifter,
            b'm' => DocKind::Meet,
            b'p' => DocKind::Platform,
            b'r' => DocKind::Referee,
            b's' => DocKind::RestrictedLifter,
            b'n' => DocKind::RestrictedMeet,
            b'w' => DocKind::WeightClass,
            _ => return None,
        })
    }
}

/// Platform document (`p...`).
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct PlatformDoc {
    #[serde(deserialize_with = "de_string")]
    pub name: Option<String>,
    #[serde(deserialize_with = "de_string")]
    pub current_attempt_id: Option<String>,
    /// `"initial"` or `"started"`.
    #[serde(deserialize_with = "de_string")]
    pub clock_state: Option<String>,
    /// Milliseconds.
    #[serde(deserialize_with = "de_number")]
    pub clock_timer_length: Option<f64>,
    #[serde(deserialize_with = "de_number")]
    pub bar_and_collars_weight: Option<f64>,
    /// The scorer's "Attempt Change" warning; often absent.
    #[serde(deserialize_with = "de_bool")]
    pub attempt_change_in_progress: Option<bool>,
}

/// One entry of `lifter.divisions`: `{rawOrEquipped, divisionId, declaredAwardsWeightClassId}`.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct DivisionRef {
    #[serde(deserialize_with = "de_string")]
    pub division_id: Option<String>,
    /// `"RAW"` or `"EQUIPPED"`, as stored.
    #[serde(deserialize_with = "de_string")]
    pub raw_or_equipped: Option<String>,
    /// A key of the division's `weightClasses` map (e.g. `"w-3"`), not a document id.
    #[serde(deserialize_with = "de_string")]
    pub declared_awards_weight_class_id: Option<String>,
}

/// One value of `division.weightClasses`.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct WeightClass {
    #[serde(deserialize_with = "de_string")]
    pub name: Option<String>,
    /// 9999 for the top class.
    #[serde(deserialize_with = "de_number")]
    pub max_weight: Option<f64>,
}

/// Division document (`d...`). Weight classes live inside it; there are no weight-class documents.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct DivisionDoc {
    #[serde(deserialize_with = "de_string")]
    pub name: Option<String>,
    #[serde(deserialize_with = "de_map")]
    pub weight_classes: BTreeMap<String, WeightClass>,
    /// Which lifts the division includes; absent means all three.
    #[serde(deserialize_with = "de_any")]
    pub lifts: Option<LiftsDoc>,
    /// E.g. `"TOTAL"`; other values name a formula (Wilks, DOTS, IPF points, ...).
    #[serde(deserialize_with = "de_string")]
    pub score_by: Option<String>,
}

/// `division.lifts`: `{squat, bench, dead}` booleans. A missing or unreadable one counts as included.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct LiftsDoc {
    #[serde(deserialize_with = "de_bool")]
    pub squat: Option<bool>,
    #[serde(deserialize_with = "de_bool")]
    pub bench: Option<bool>,
    #[serde(deserialize_with = "de_bool")]
    pub dead: Option<bool>,
}

impl LiftsDoc {
    pub fn to_set(&self) -> LiftSet {
        LiftSet {
            squat: self.squat.unwrap_or(true),
            bench: self.bench.unwrap_or(true),
            dead: self.dead.unwrap_or(true),
        }
    }
}

/// Meet document (`m<meetId>`).
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct MeetDoc {
    #[serde(deserialize_with = "de_string")]
    pub name: Option<String>,
    /// `"KG"` or `"LB"`.
    #[serde(deserialize_with = "de_string")]
    pub units: Option<String>,
    #[serde(deserialize_with = "de_string")]
    pub federation: Option<String>,
    /// Written per `dateFormat`, e.g. `"11/21/2026"` for `"MM/DD/YYYY"`.
    #[serde(deserialize_with = "de_string")]
    pub date: Option<String>,
    #[serde(deserialize_with = "de_string")]
    pub date_format: Option<String>,
}

/// Lifter document (`l...`).
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct LifterDoc {
    #[serde(deserialize_with = "de_string")]
    pub name: Option<String>,
    #[serde(deserialize_with = "de_string")]
    pub team: Option<String>,
    #[serde(deserialize_with = "de_string")]
    pub platform_id: Option<String>,
    #[serde(deserialize_with = "de_number")]
    pub session: Option<f64>,
    #[serde(deserialize_with = "de_string")]
    pub flight: Option<String>,
    #[serde(deserialize_with = "de_number")]
    pub lot: Option<f64>,
    /// A lifter can be in several divisions; the first entry is the one shown.
    #[serde(deserialize_with = "de_list")]
    pub divisions: Vec<DivisionRef>,
    /// In the meet's units.
    #[serde(deserialize_with = "de_number")]
    pub body_weight: Option<f64>,
    /// `"MALE"` or `"FEMALE"`, as stored.
    #[serde(deserialize_with = "de_string")]
    pub gender: Option<String>,
}

/// `cards`: `{red, blue, yellow}` booleans, or null. A missing or non-boolean colour reads as not
/// shown.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct CardsDoc {
    #[serde(deserialize_with = "de_bool")]
    pub red: Option<bool>,
    #[serde(deserialize_with = "de_bool")]
    pub blue: Option<bool>,
    #[serde(deserialize_with = "de_bool")]
    pub yellow: Option<bool>,
}

impl CardsDoc {
    pub fn to_cards(&self) -> Cards {
        Cards { red: self.red == Some(true), blue: self.blue == Some(true), yellow: self.yellow == Some(true) }
    }
}

/// One seat's call from its decision and its (possibly missing) cards. A card on a good decision
/// is kept: it is a dissent.
fn call(pos: RefPos, decision: Option<Verdict>, cards: Option<&CardsDoc>) -> Option<RefCall> {
    Some(RefCall { pos, good: decision? == Verdict::Good, cards: cards.map(CardsDoc::to_cards).unwrap_or_default() })
}

/// One referee's entry in `attempt.decisions`.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct RefDecision {
    #[serde(deserialize_with = "de_verdict")]
    pub decision: Option<Verdict>,
    #[serde(deserialize_with = "de_cards")]
    pub cards: Option<CardsDoc>,
}

/// `attempt.decisions`: `{left, head, right}`.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Decisions {
    #[serde(deserialize_with = "de_any")]
    pub left: Option<RefDecision>,
    #[serde(deserialize_with = "de_any")]
    pub head: Option<RefDecision>,
    #[serde(deserialize_with = "de_any")]
    pub right: Option<RefDecision>,
}

impl Decisions {
    /// Left, head, right, when all three have a decision.
    pub fn lights(&self) -> Option<[Verdict; 3]> {
        let get = |d: &Option<RefDecision>| d.as_ref().and_then(|d| d.decision);
        Some([get(&self.left)?, get(&self.head)?, get(&self.right)?])
    }

    /// Each referee's call with their cards, when all three have a decision (exactly when
    /// [`Decisions::lights`] is `Some`).
    pub fn calls(&self) -> Option<[RefCall; 3]> {
        let get = |pos, d: &Option<RefDecision>| d.as_ref().and_then(|d| call(pos, d.decision, d.cards.as_ref()));
        Some([get(RefPos::Left, &self.left)?, get(RefPos::Head, &self.head)?, get(RefPos::Right, &self.right)?])
    }
}

/// Attempt document (`a<attemptNumber><s|b|d>-<lifterId>`, e.g. `a3s-...`). The slot is read from
/// `liftName` and `attemptNumber`, not from the id.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct AttemptDoc {
    #[serde(deserialize_with = "de_string")]
    pub lifter_id: Option<String>,
    #[serde(deserialize_with = "de_lift")]
    pub lift_name: Option<Lift>,
    /// String `"1"`..`"3"` or a number; both accepted.
    #[serde(deserialize_with = "de_number")]
    pub attempt_number: Option<f64>,
    /// Number or numeric string; absent, null or 0 = not entered.
    #[serde(deserialize_with = "de_number")]
    pub weight: Option<f64>,
    #[serde(deserialize_with = "de_verdict")]
    pub result: Option<Verdict>,
    #[serde(deserialize_with = "de_any")]
    pub decisions: Option<Decisions>,
    #[serde(deserialize_with = "de_bool")]
    pub end_of_round: Option<bool>,
    #[serde(deserialize_with = "de_bool")]
    pub american_record: Option<bool>,
    // Jury fields: only ever seen as null so far, so their non-null shape is unknown.
    #[serde(deserialize_with = "de_value")]
    pub jury_override: Option<Value>,
    #[serde(deserialize_with = "de_value")]
    pub jury_overturn_card: Option<Value>,
    #[serde(deserialize_with = "de_value")]
    pub pre_jury_overturn_decisions: Option<Value>,
}

impl AttemptDoc {
    /// True when any jury field holds something other than null or `false`. Best effort: a non-null
    /// jury field has not been observed on a real meet yet.
    pub fn jury_overturned(&self) -> bool {
        [&self.jury_override, &self.jury_overturn_card, &self.pre_jury_overturn_decisions]
            .into_iter()
            .flatten()
            .any(|v| !matches!(v, Value::Bool(false)))
    }

    /// Attempt number 1..=3, if readable.
    pub fn number(&self) -> Option<u8> {
        let n = self.attempt_number?;
        if n.fract() == 0.0 && (1.0..=3.0).contains(&n) { Some(n as u8) } else { None }
    }

    /// Entered weight (> 0), if any.
    pub fn entered_weight(&self) -> Option<f64> {
        self.weight.filter(|w| *w > 0.0)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Position {
    Left,
    Head,
    Right,
}

/// Live referee document (`r<position>-<platformId>`).
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct RefereeDoc {
    #[serde(deserialize_with = "de_string")]
    pub platform_id: Option<String>,
    #[serde(deserialize_with = "de_position")]
    pub position: Option<Position>,
    #[serde(deserialize_with = "de_verdict")]
    pub decision: Option<Verdict>,
    /// Null while the lights are off.
    #[serde(deserialize_with = "de_cards")]
    pub cards: Option<CardsDoc>,
}

impl RefereeDoc {
    /// This seat's live call, while it has a decision.
    pub fn call(&self, pos: RefPos) -> Option<RefCall> {
        call(pos, self.decision, self.cards.as_ref())
    }
}

// ---------------------------------------------------------------- lenient field readers
// Each reads the field as a raw JSON value first, so a wrong type never fails the document.

fn de_value<'de, D: Deserializer<'de>>(d: D) -> Result<Option<Value>, D::Error> {
    let v = Value::deserialize(d)?;
    Ok(if v.is_null() { None } else { Some(v) })
}

fn de_any<'de, D: Deserializer<'de>, T: DeserializeOwned>(d: D) -> Result<Option<T>, D::Error> {
    let v = Value::deserialize(d)?;
    Ok(if v.is_null() { None } else { serde_json::from_value(v).ok() })
}

/// `cards` only as an object: a list or anything else reads as no cards (serde would otherwise
/// read a list by position).
fn de_cards<'de, D: Deserializer<'de>>(d: D) -> Result<Option<CardsDoc>, D::Error> {
    Ok(match Value::deserialize(d)? {
        v @ Value::Object(_) => serde_json::from_value(v).ok(),
        _ => None,
    })
}

fn de_list<'de, D: Deserializer<'de>, T: DeserializeOwned>(d: D) -> Result<Vec<T>, D::Error> {
    Ok(match Value::deserialize(d)? {
        Value::Array(items) => items.into_iter().filter_map(|v| serde_json::from_value(v).ok()).collect(),
        _ => Vec::new(),
    })
}

fn de_map<'de, D: Deserializer<'de>, T: DeserializeOwned>(d: D) -> Result<BTreeMap<String, T>, D::Error> {
    Ok(match Value::deserialize(d)? {
        Value::Object(map) => map.into_iter().filter_map(|(k, v)| Some((k, serde_json::from_value(v).ok()?))).collect(),
        _ => BTreeMap::new(),
    })
}

fn de_string<'de, D: Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    Ok(match Value::deserialize(d)? {
        Value::String(s) => Some(s),
        _ => None,
    })
}

fn de_bool<'de, D: Deserializer<'de>>(d: D) -> Result<Option<bool>, D::Error> {
    Ok(Value::deserialize(d)?.as_bool())
}

/// A number, or a string holding one. Non-finite values read as `None`.
fn de_number<'de, D: Deserializer<'de>>(d: D) -> Result<Option<f64>, D::Error> {
    let n = match Value::deserialize(d)? {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => s.trim().parse::<f64>().ok(),
        _ => None,
    };
    Ok(n.filter(|n| n.is_finite()))
}

fn de_lift<'de, D: Deserializer<'de>>(d: D) -> Result<Option<Lift>, D::Error> {
    Ok(match de_string(d)?.as_deref().map(str::to_ascii_lowercase).as_deref() {
        Some("squat") => Some(Lift::Squat),
        Some("bench") => Some(Lift::Bench),
        Some("dead") | Some("deadlift") => Some(Lift::Dead),
        _ => None,
    })
}

fn de_verdict<'de, D: Deserializer<'de>>(d: D) -> Result<Option<Verdict>, D::Error> {
    Ok(match de_string(d)?.as_deref() {
        Some("good") => Some(Verdict::Good),
        Some("bad") => Some(Verdict::Bad),
        _ => None,
    })
}

fn de_position<'de, D: Deserializer<'de>>(d: D) -> Result<Option<Position>, D::Error> {
    Ok(match de_string(d)?.as_deref() {
        Some("left") => Some(Position::Left),
        Some("head") => Some(Position::Head),
        Some("right") => Some(Position::Right),
        _ => None,
    })
}
