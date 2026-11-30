//! In-memory copy of a meet's documents, and the `MeetState` view for one platform.

use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};
use std::time::Duration;

use serde_json::Value;

use sd_model::{Attempt, Attempts, Lift, Lifter, MeetState, RefCall, RefPos, Verdict};

use crate::docs::{AttemptDoc, DivisionDoc, DivisionRef, DocKind, LifterDoc, MeetDoc, PlatformDoc, Position, RefereeDoc};

mod roster;

/// Clock length used when a started platform has no readable `clockTimerLength` (60000 ms was seen).
pub const DEFAULT_CLOCK_MS: u64 = 60_000;

/// The longest running timer that counts as a lifter's clock. Longer timers (600000 and 900000 ms
/// were seen running during breaks) are break timers and never shown as a lifter's clock.
pub const MAX_LIFTER_CLOCK_MS: u64 = 120_000;

/// A stored document: the types the view reads are parsed, the rest kept raw.
#[derive(Clone, Debug, PartialEq)]
pub enum Doc {
    Platform(PlatformDoc),
    Lifter(LifterDoc),
    Attempt(AttemptDoc),
    Referee(RefereeDoc),
    Division(DivisionDoc),
    Meet(MeetDoc),
    /// Entry and restricted documents (and any `w...`), unparsed.
    Raw(DocKind, Value),
}

/// Meet-level facts for the app, sent once after each load and whenever they change.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MeetInfo {
    pub name: String,
    /// As stored: `"KG"` or `"LB"`; empty when unknown.
    pub units: String,
    pub federation: String,
    /// As stored, written per `date_format` (e.g. `"11/21/2026"` and `"MM/DD/YYYY"`).
    pub date: String,
    pub date_format: String,
    pub platforms: Vec<PlatformInfo>,
}

/// Facts about the current attempt that `MeetState` has no room for.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AttemptFlags {
    /// `attempt.americanRecord`.
    pub american_record: bool,
    /// `platform.attemptChangeInProgress` (the scorer's "Attempt Change" warning).
    pub attempt_change_in_progress: bool,
    /// Any jury field on the attempt is set (see [`AttemptDoc::jury_overturned`]).
    pub jury_overturned: bool,
}

/// One entry for the platform picker.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlatformInfo {
    pub id: String,
    /// Empty when the platform document has no `name`.
    pub name: String,
}

/// The three live referee positions, with the name used in their canonical ids.
const SEATS: [(Position, &str); 3] = [(Position::Left, "left"), (Position::Head, "head"), (Position::Right, "right")];

#[derive(Clone, Debug, Default)]
pub struct Store {
    docs: HashMap<String, Doc>,
    /// Per platform whose current attempt changed: which referee seats (left, head, right) have
    /// not been seen cleared since. Real meets clear the referee documents about 3 s after the
    /// next lifter is called, so until all three were seen cleared their decisions belong to the
    /// previous attempt and are not shown. No entry: the referee documents are read as they are.
    lights_held: HashMap<String, [bool; 3]>,
}

impl Store {
    pub fn new() -> Store {
        Store::default()
    }

    pub fn len(&self) -> usize {
        self.docs.len()
    }

    pub fn is_empty(&self) -> bool {
        self.docs.is_empty()
    }

    pub fn get(&self, id: &str) -> Option<&Doc> {
        self.docs.get(id)
    }

    /// Every stored document, in no particular order (for `timing.rs`).
    pub(crate) fn docs(&self) -> impl Iterator<Item = (&String, &Doc)> {
        self.docs.iter()
    }

    /// Upserts one document, or removes it when it carries `"_deleted": true`.
    /// Documents that are not objects, have no string `_id`, or have an unknown id prefix are ignored.
    /// A known-type document whose body cannot be read at all replaces (removes) the old copy, so a
    /// stale version is never shown. Returns whether the store changed.
    pub fn apply(&mut self, doc: &Value) -> bool {
        let Some(obj) = doc.as_object() else { return false };
        let Some(id) = obj.get("_id").and_then(Value::as_str) else { return false };
        if obj.get("_deleted").and_then(Value::as_bool) == Some(true) {
            return self.remove(id);
        }
        let Some(kind) = DocKind::of_id(id) else { return false };
        let parsed = match kind {
            DocKind::Platform => serde_json::from_value(doc.clone()).ok().map(Doc::Platform),
            DocKind::Lifter => serde_json::from_value(doc.clone()).ok().map(Doc::Lifter),
            DocKind::Attempt => serde_json::from_value(doc.clone()).ok().map(Doc::Attempt),
            DocKind::Referee => serde_json::from_value(doc.clone()).ok().map(Doc::Referee),
            DocKind::Division => serde_json::from_value(doc.clone()).ok().map(Doc::Division),
            DocKind::Meet => serde_json::from_value(doc.clone()).ok().map(Doc::Meet),
            other => Some(Doc::Raw(other, doc.clone())),
        };
        match parsed {
            Some(parsed) => {
                let changed = self.docs.get(id) != Some(&parsed);
                if changed {
                    let before = match self.docs.get(id) {
                        Some(Doc::Platform(p)) => Some(p.current_attempt_id.clone()),
                        _ => None,
                    };
                    let after = match &parsed {
                        Doc::Platform(p) => Some(p.current_attempt_id.clone()),
                        _ => None,
                    };
                    self.docs.insert(id.to_owned(), parsed);
                    if let (Some(before), Some(after)) = (before, after)
                        && before != after
                    {
                        self.hold_lights(id);
                    }
                    self.release_lights();
                }
                changed
            }
            None => self.remove(id),
        }
    }

    /// The platform's current attempt changed: the seats still holding a decision are held until
    /// each is seen cleared.
    fn hold_lights(&mut self, platform_id: &str) {
        let held = SEATS.map(|(pos, name)| self.referee_decision(platform_id, pos, name).is_some());
        self.lights_held.insert(platform_id.to_owned(), held);
    }

    /// Releases every held seat whose referee document is now clear (null, or gone); a platform
    /// with no seat held any more reads its referee documents again.
    fn release_lights(&mut self) {
        if self.lights_held.is_empty() {
            return;
        }
        let ids: Vec<String> = self.lights_held.keys().cloned().collect();
        for id in ids {
            let clear = SEATS.map(|(pos, name)| self.referee_decision(&id, pos, name).is_none());
            if let Some(held) = self.lights_held.get_mut(&id) {
                for (h, c) in held.iter_mut().zip(clear) {
                    *h &= !c;
                }
                if !held.iter().any(|h| *h) {
                    self.lights_held.remove(&id);
                }
            }
        }
    }

    /// Applies one row of a `_changes` response (`{seq, id, deleted, doc}`).
    pub fn apply_change(&mut self, row: &Value) -> bool {
        if row.get("deleted").and_then(Value::as_bool) == Some(true) {
            return match row.get("id").and_then(Value::as_str) {
                Some(id) => self.remove(id),
                None => false,
            };
        }
        match row.get("doc") {
            Some(doc) => self.apply(doc),
            None => false,
        }
    }

    pub fn remove(&mut self, id: &str) -> bool {
        let removed = self.docs.remove(id).is_some();
        if removed {
            self.release_lights();
        }
        removed
    }

    /// All platforms, sorted by name then id.
    pub fn platforms(&self) -> Vec<PlatformInfo> {
        let mut list: Vec<PlatformInfo> = self
            .docs
            .iter()
            .filter_map(|(id, doc)| match doc {
                Doc::Platform(p) => Some(PlatformInfo { id: id.clone(), name: p.name.clone().unwrap_or_default() }),
                _ => None,
            })
            .collect();
        list.sort_by(|a, b| a.name.cmp(&b.name).then_with(|| a.id.cmp(&b.id)));
        list
    }

    /// The meet document (the one with the smallest id, should there be several).
    fn meet_doc(&self) -> Option<&MeetDoc> {
        self.docs
            .iter()
            .filter_map(|(id, d)| match d {
                Doc::Meet(m) => Some((id, m)),
                _ => None,
            })
            .min_by(|a, b| a.0.cmp(b.0))
            .map(|(_, m)| m)
    }

    /// Meet name, units, federation, date and platforms. Empty strings for what is unknown.
    pub fn meet_info(&self) -> MeetInfo {
        let m = self.meet_doc().cloned().unwrap_or_default();
        MeetInfo {
            name: m.name.unwrap_or_default(),
            units: m.units.unwrap_or_default(),
            federation: m.federation.unwrap_or_default(),
            date: m.date.unwrap_or_default(),
            date_format: m.date_format.unwrap_or_default(),
            platforms: self.platforms(),
        }
    }

    /// `"lb"` when the meet's units are LB, else `"kg"`.
    fn unit_word(&self) -> &'static str {
        match self.meet_doc().and_then(|m| m.units.as_deref()) {
            Some(u) if u.eq_ignore_ascii_case("lb") || u.eq_ignore_ascii_case("lbs") => "lb",
            _ => "kg",
        }
    }

    /// Convenience: `view(platform_id)` then `to_meet_state(since_clock_start)`.
    pub fn to_meet_state(&self, platform_id: &str, since_clock_start: Option<Duration>) -> Option<MeetState> {
        Some(self.view(platform_id)?.to_meet_state(since_clock_start))
    }

    /// The view for one platform; `None` when no such platform document exists.
    pub fn view(&self, platform_id: &str) -> Option<MeetView> {
        let Some(Doc::Platform(platform)) = self.docs.get(platform_id) else { return None };

        // Lifters on this platform and their attempts.
        let mut lifters: HashMap<&str, &LifterDoc> = HashMap::new();
        for (id, doc) in &self.docs {
            if let Doc::Lifter(l) = doc
                && l.platform_id.as_deref() == Some(platform_id)
            {
                lifters.insert(id.as_str(), l);
            }
        }
        let mut attempts: Vec<(&str, &AttemptDoc)> = self
            .docs
            .iter()
            .filter_map(|(id, doc)| match doc {
                Doc::Attempt(a) if a.lifter_id.as_deref().is_some_and(|l| lifters.contains_key(l)) => {
                    Some((id.as_str(), a))
                }
                _ => None,
            })
            .collect();
        attempts.sort_by(|a, b| a.0.cmp(b.0));

        // Lifting order over attempts with a weight and no result.
        let mut pending: Vec<(OrderKey, &str, &AttemptDoc)> = attempts
            .iter()
            .filter(|(_, a)| a.entered_weight().is_some() && a.result.is_none() && a.lift_name.is_some())
            .filter_map(|(id, a)| {
                let lifter_id = a.lifter_id.as_deref()?;
                Some((OrderKey::new(lifters.get(lifter_id)?, lifter_id, a), *id, *a))
            })
            .collect();
        pending.sort_by(|a, b| a.0.cmp(&b.0));

        let current_attempt_id = platform.current_attempt_id.clone();
        let current = current_attempt_id.as_deref().and_then(|id| match self.docs.get(id) {
            Some(Doc::Attempt(a)) => Some(a),
            _ => None,
        });
        let current_lifter_id = current.and_then(|a| a.lifter_id.clone());

        // The round the list is anchored to: the current attempt's, else the first pending one's.
        let anchor: Option<(Option<f64>, Lift, Option<String>)> = match current {
            Some(a) => {
                let l = a.lifter_id.as_deref().and_then(|id| lifters.get(id));
                a.lift_name.map(|lift| (l.and_then(|l| l.session), lift, l.and_then(|l| l.flight.clone())))
            }
            None => pending.first().map(|(k, _, _)| (k.session, k.lift, k.flight.clone())),
        };

        let mut order: Vec<&str> = Vec::new();
        let mut seen: HashSet<&str> = HashSet::new();
        if let Some(id) = current_lifter_id.as_deref()
            && let Some((key, _)) = lifters.get_key_value(id)
        {
            order.push(key);
            seen.insert(key);
        }
        if let Some((session, lift, flight)) = &anchor {
            for (k, attempt_id, _) in &pending {
                if Some(*attempt_id) == current_attempt_id.as_deref() {
                    continue;
                }
                let same_round = k.session.map(f64::to_bits) == session.map(f64::to_bits)
                    && k.lift == *lift
                    && k.flight == *flight;
                if same_round && seen.insert(k.lifter_id) {
                    order.push(k.lifter_id);
                }
            }
        }

        let mut by_lifter: HashMap<&str, Vec<&AttemptDoc>> = HashMap::new();
        for (_, a) in &attempts {
            if let Some(l) = a.lifter_id.as_deref() {
                by_lifter.entry(l).or_default().push(a);
            }
        }
        let lifter_list: Vec<Lifter> = order
            .iter()
            .filter_map(|id| {
                let l = lifters.get(id)?;
                Some(self.build_lifter(id, l, by_lifter.get(id).map(Vec::as_slice).unwrap_or(&[])))
            })
            .collect();

        let (lift, attempt) = match current {
            Some(a) => (a.lift_name, a.number()),
            None => pending.first().map_or((None, None), |(_, _, a)| (a.lift_name, a.number())),
        };

        let current_lifter = current_lifter_id.as_deref().and_then(|id| lifter_list.iter().find(|l| l.id == id));
        let flight = current_lifter
            .map(|l| l.flight.clone())
            .or_else(|| anchor.as_ref().and_then(|a| a.2.clone()))
            .unwrap_or_default();
        let division = current_lifter.map(|l| l.class_label.clone()).unwrap_or_default();

        // The attempt's own decisions always count; the live referee documents only once they
        // belong to this attempt (see `lights_held`). The cards come from the same place as the
        // lights, so they are held and released with them.
        let own = current.and_then(|a| a.decisions.as_ref());
        let (lights, calls) = match own.and_then(|d| d.lights()) {
            Some(l) => (Some(l), own.and_then(|d| d.calls())),
            None if self.lights_held.contains_key(platform_id) => (None, None),
            None => (self.referee_lights(platform_id), self.referee_calls(platform_id)),
        };

        let clock_started = platform.clock_state.as_deref() == Some("started");
        let clock_timer_length_ms = platform.clock_timer_length.filter(|ms| *ms >= 0.0).map(|ms| ms as u64);
        let flags = AttemptFlags {
            american_record: current.and_then(|a| a.american_record).unwrap_or(false),
            attempt_change_in_progress: platform.attempt_change_in_progress.unwrap_or(false),
            jury_overturned: current.is_some_and(AttemptDoc::jury_overturned),
        };

        Some(MeetView {
            platform_id: platform_id.to_owned(),
            platform_name: platform.name.clone().unwrap_or_default(),
            current_attempt_id,
            clock_started,
            clock_timer_length_ms,
            flags,
            state: MeetState {
                lift: lift.unwrap_or(Lift::Squat),
                attempt: attempt.unwrap_or(1),
                flight,
                division,
                current_id: current_lifter_id,
                clock: None,
                lights,
                calls,
                lifters: lifter_list,
            },
        })
    }

    /// The lifter of attempt `attempt_id` with all their attempts as stored now, and that
    /// attempt's own lights, when the attempt has a result. `None` when it is undecided or unknown.
    pub fn decided_attempt(&self, attempt_id: &str) -> Option<(Lifter, Option<[Verdict; 3]>)> {
        let Some(Doc::Attempt(a)) = self.docs.get(attempt_id) else { return None };
        a.result?;
        let lifter_id = a.lifter_id.as_deref()?;
        let Some(Doc::Lifter(l)) = self.docs.get(lifter_id) else { return None };
        let mut theirs: Vec<(&str, &AttemptDoc)> = self
            .docs
            .iter()
            .filter_map(|(id, d)| match d {
                Doc::Attempt(x) if x.lifter_id.as_deref() == Some(lifter_id) => Some((id.as_str(), x)),
                _ => None,
            })
            .collect();
        theirs.sort_by(|x, y| x.0.cmp(y.0));
        let attempts: Vec<&AttemptDoc> = theirs.into_iter().map(|(_, x)| x).collect();
        let lights = a.decisions.as_ref().and_then(|d| d.lights());
        Some((self.build_lifter(lifter_id, l, &attempts), lights))
    }

    fn build_lifter(&self, id: &str, l: &LifterDoc, attempts: &[&AttemptDoc]) -> Lifter {
        let mut slots = Attempts::default();
        for a in attempts {
            if let (Some(lift), Some(n)) = (a.lift_name, a.number()) {
                slots.of_mut(lift)[usize::from(n - 1)] =
                    Attempt { weight: a.entered_weight().map(|w| w as f32), result: a.result, calls: a.decisions.as_ref().and_then(|d| d.calls()) };
            }
        }
        Lifter {
            id: id.to_owned(),
            name: l.name.clone().unwrap_or_default(),
            team: l.team.clone().unwrap_or_default(),
            class_label: self.class_label(l),
            lot: l.lot.filter(|n| *n >= 0.0 && *n <= f64::from(u32::MAX)).map_or(0, |n| n as u32),
            flight: l.flight.clone().unwrap_or_default(),
            attempts: slots,
        }
    }

    /// From the lifter's FIRST `divisions` entry: `"<division name> <class name> <unit>"`, e.g.
    /// "Men's Raw Collegiate 67.5 kg" (unit "kg" or "lb" per the meet's units). The class is the
    /// entry's `declaredAwardsWeightClassId` looked up in that division's `weightClasses` map. The
    /// unit is added only when the class name starts with a digit ("100+" gets it, "All Guest" does
    /// not). Falls back to the division name alone, then to an empty string.
    fn class_label(&self, l: &LifterDoc) -> String {
        l.divisions.first().map(|entry| self.entry_class(entry).2).unwrap_or_default()
    }

    /// One `divisions` entry: (its division document, the weight class name, the class label as
    /// [`Store::class_label`] builds it). Empty strings when the division document is missing.
    fn entry_class(&self, entry: &DivisionRef) -> (Option<&DivisionDoc>, String, String) {
        let Some(Doc::Division(d)) = entry.division_id.as_deref().and_then(|id| self.docs.get(id)) else {
            return (None, String::new(), String::new());
        };
        let division = d.name.as_deref().map(str::trim).unwrap_or_default();
        let class_name = entry
            .declared_awards_weight_class_id
            .as_deref()
            .and_then(|k| d.weight_classes.get(k))
            .and_then(|w| w.name.as_deref())
            .map(str::trim)
            .unwrap_or_default();
        let class = if class_name.starts_with(|c: char| c.is_ascii_digit()) {
            format!("{class_name} {}", self.unit_word())
        } else {
            class_name.to_owned()
        };
        let label = [division, class.as_str()].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" ");
        (Some(d), class_name.to_owned(), label)
    }

    /// The three live referee documents for the platform, when all three have a decision.
    fn referee_lights(&self, platform_id: &str) -> Option<[Verdict; 3]> {
        let [l, h, r] = SEATS.map(|(pos, name)| self.referee_decision(platform_id, pos, name));
        Some([l?, h?, r?])
    }

    /// The three live referee documents' calls (with their cards), when all three have a decision.
    fn referee_calls(&self, platform_id: &str) -> Option<[RefCall; 3]> {
        let [l, h, r] = SEATS.map(|(pos, name)| {
            let seat = match pos {
                Position::Left => RefPos::Left,
                Position::Head => RefPos::Head,
                Position::Right => RefPos::Right,
            };
            self.referee_doc(platform_id, pos, name).and_then(|r| r.call(seat))
        });
        Some([l?, h?, r?])
    }

    fn referee_decision(&self, platform_id: &str, pos: Position, name: &str) -> Option<Verdict> {
        self.referee_doc(platform_id, pos, name).and_then(|r| r.decision)
    }

    /// One seat's live referee document: `r<name>-<platformId>`, else the first (by id) referee
    /// document for that platform and position.
    fn referee_doc(&self, platform_id: &str, pos: Position, name: &str) -> Option<&RefereeDoc> {
        let canonical = format!("r{name}-{platform_id}");
        if let Some(Doc::Referee(r)) = self.docs.get(&canonical) {
            return Some(r);
        }
        let mut found: Vec<(&String, &RefereeDoc)> = self
            .docs
            .iter()
            .filter_map(|(id, d)| match d {
                Doc::Referee(r) if r.platform_id.as_deref() == Some(platform_id) && r.position == Some(pos) => {
                    Some((id, r))
                }
                _ => None,
            })
            .collect();
        found.sort_by(|a, b| a.0.cmp(b.0));
        found.first().map(|(_, r)| *r)
    }
}

/// What the store knows about one platform. The store cannot know the time left on a running
/// clock: LiftingCast stores only `clockState` and `clockTimerLength`, with no start timestamp. The
/// caller (the follower or the player) records when it first saw `clockState == "started"` for the
/// current attempt and passes the time since then to [`MeetView::to_meet_state`]. A reader that
/// connects (or reconnects) while a clock is already running therefore overstates the time left,
/// by however long the clock had been running before it was seen.
#[derive(Clone, Debug, PartialEq)]
pub struct MeetView {
    pub platform_id: String,
    pub platform_name: String,
    pub current_attempt_id: Option<String>,
    /// `clockState == "started"`.
    pub clock_started: bool,
    /// `clockTimerLength` in milliseconds, if readable.
    pub clock_timer_length_ms: Option<u64>,
    pub flags: AttemptFlags,
    /// The state with `clock: None`.
    state: MeetState,
}

impl MeetView {
    /// The app's view. `since_clock_start` is the time since the clock was seen to start; `None`
    /// while the clock is started is treated as "just started" (full timer length). When the clock is
    /// not started, or the running timer is a break timer (longer than [`MAX_LIFTER_CLOCK_MS`]),
    /// `clock` is `None` whatever is passed.
    ///
    /// When the platform has no readable current attempt, `current_id` is `None` and `lift`/`attempt`
    /// come from the first attempt in lifting order (or Squat 1 when there is none).
    pub fn to_meet_state(&self, since_clock_start: Option<Duration>) -> MeetState {
        let mut state = self.state.clone();
        state.clock = self.clock_remaining(since_clock_start);
        state
    }

    /// The timer length in use (the default when unreadable).
    fn timer_ms(&self) -> u64 {
        self.clock_timer_length_ms.unwrap_or(DEFAULT_CLOCK_MS)
    }

    /// True when the timer is longer than a lifter's clock may be.
    pub fn is_break_timer(&self) -> bool {
        self.timer_ms() > MAX_LIFTER_CLOCK_MS
    }

    /// A lifter's clock: whole seconds left (rounded up); `None` when the clock is not started or
    /// the running timer is a break timer.
    pub fn clock_remaining(&self, since_clock_start: Option<Duration>) -> Option<u32> {
        if self.is_break_timer() { None } else { self.timer_remaining(since_clock_start) }
    }

    /// A running break timer: whole seconds left; `None` when none is running.
    pub fn break_remaining(&self, since_clock_start: Option<Duration>) -> Option<u32> {
        if self.is_break_timer() { self.timer_remaining(since_clock_start) } else { None }
    }

    fn timer_remaining(&self, since_clock_start: Option<Duration>) -> Option<u32> {
        if !self.clock_started {
            return None;
        }
        let total = self.timer_ms();
        let elapsed = since_clock_start.map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX));
        let left_ms = total.saturating_sub(elapsed);
        Some(u32::try_from(left_ms.div_ceil(1000)).unwrap_or(u32::MAX))
    }
}

/// `[session, lift, flight, attemptNumber, endOfRound, weight, lot]`, then lifter id for a stable order.
struct OrderKey<'a> {
    session: Option<f64>,
    lift: Lift,
    flight: Option<String>,
    attempt_number: Option<f64>,
    end_of_round: bool,
    weight: f64,
    lot: Option<f64>,
    lifter_id: &'a str,
}

impl<'a> OrderKey<'a> {
    fn new(l: &LifterDoc, lifter_id: &'a str, a: &AttemptDoc) -> OrderKey<'a> {
        OrderKey {
            session: l.session,
            lift: a.lift_name.unwrap_or(Lift::Dead),
            flight: l.flight.clone(),
            attempt_number: a.attempt_number,
            end_of_round: a.end_of_round.unwrap_or(false),
            weight: a.entered_weight().unwrap_or(0.0),
            lot: l.lot,
            lifter_id,
        }
    }

    fn cmp(&self, o: &OrderKey) -> Ordering {
        fn num(a: Option<f64>, b: Option<f64>) -> Ordering {
            match (a, b) {
                (Some(a), Some(b)) => a.total_cmp(&b),
                (a, b) => a.is_some().cmp(&b.is_some()),
            }
        }
        let lift_rank = |l: Lift| match l {
            Lift::Squat => 0,
            Lift::Bench => 1,
            Lift::Dead => 2,
        };
        num(self.session, o.session)
            .then_with(|| lift_rank(self.lift).cmp(&lift_rank(o.lift)))
            .then_with(|| self.flight.cmp(&o.flight))
            .then_with(|| num(self.attempt_number, o.attempt_number))
            .then_with(|| self.end_of_round.cmp(&o.end_of_round))
            .then_with(|| self.weight.total_cmp(&o.weight))
            .then_with(|| num(self.lot, o.lot))
            .then_with(|| self.lifter_id.cmp(o.lifter_id))
    }
}
