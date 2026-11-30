//! The five messages of data contract v1, as JSON strings ready to send over `/live`.
//!
//! Field names follow the theme pack's README exactly: `currentId`, `class`, kebab-case scene
//! ids, `null` for a stopped clock or missing lights. Per-lifter `flight` is added only when
//! the lifter has one (the overlay ignores unknown fields). Weights are kilograms and are
//! written as JSON numbers. [`replay`] is an optional extension of v1 that packs may ignore.
//!
//! The optional extensions of `design/contract-v1-extensions.md`: [`state_with`] adds the
//! [`Extras`] fields to `state` (`units`, `next`, `ifSuccessful`, `last`, `flags`, `standings`,
//! `flightOrder`); [`event`] and [`stale`] are the two new messages. A field that is not known is
//! sent as `null`. The history fields (`profile`, `pr`, `bestLifters`, `last.pr`, `last.prLikely`)
//! are the exception: they are absent unless the app gives them.
//!
//! Referee cards and no-lift reasons: [`Decision`] is `state.decision` (present exactly while
//! `lights` is set) and `last.decision` (present when `last` has lights), built by
//! [`Decision::new`] from the lights, each referee's call and the app's reasons table.
//!
//! Sponsor logos: [`sponsors`] always carries `logos`, one entry per name (a path on the overlay
//! server, [`sponsor_logo_path`], or `null`).

use sd_model::{Card, Lift, MeetState, RefCall, RefPos, Scene, Verdict};
use serde::Serialize;
use serde_json::{json, Value};

/// `{"type":"state", ...}`: the whole `MeetState` flattened, with `"type":"state"` added.
pub fn state(meet: &MeetState) -> String {
    state_value(meet).to_string()
}

fn state_value(meet: &MeetState) -> Value {
    let mut value = serde_json::to_value(meet).unwrap_or_else(|_| json!({}));
    if let Value::Object(map) = &mut value {
        map.insert("type".into(), Value::from("state"));
    }
    value
}

/// One entry of `next`: on deck first, then in the hole, with the attempt they will take.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct NextUp {
    pub id: String,
    pub name: String,
    pub team: String,
    pub weight: Option<f32>,
    /// 1, 2 or 3.
    pub attempt: u8,
}

/// `last`: the most recently decided attempt.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Last {
    pub id: String,
    pub name: String,
    pub team: String,
    #[serde(rename = "class")]
    pub class_label: String,
    pub lift: Lift,
    pub attempt: u8,
    pub weight: Option<f32>,
    pub result: Option<Verdict>,
    /// The three referee lights; `None` when they were not seen.
    pub lights: Option<[Verdict; 3]>,
    /// Each referee's call behind `lights`, when known. Not sent: [`Last::decision`] is.
    #[serde(skip)]
    pub calls: Option<[RefCall; 3]>,
    /// `last.decision`; left out when `None`. The app fills it when it sends `last`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub decision: Option<Decision>,
}

/// The most characters a reason's `label` may have (packs print it).
pub const LABEL_MAX: usize = 28;

/// One referee in `decision.refs`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct DecisionRef {
    pub pos: RefPos,
    pub good: bool,
    /// Red, blue, yellow order; empty for none (or when cards are not shown).
    pub cards: Vec<Card>,
}

/// One entry of `decision.reasons`: a colour shown by a referee who gave a red light.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Reason {
    pub card: Card,
    /// The red-light referees who showed it, left, head, right order.
    pub refs: Vec<RefPos>,
    /// At most [`LABEL_MAX`] characters.
    pub label: String,
    pub detail: String,
}

/// `decision`: the result, the three referees and the reasons a lift was turned down.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Decision {
    pub result: Verdict,
    /// Always left, head, right.
    pub refs: Vec<DecisionRef>,
    /// Red, blue, yellow; empty for a good lift.
    pub reasons: Vec<Reason>,
}

impl Decision {
    /// From the lights (the source of truth for `good`), each referee's call when known (for the
    /// cards) and `reason(lift, card)` = (label, detail) from the app's table. With `cards` false
    /// nothing about cards is sent: every `refs[].cards` and `reasons` is empty. `reasons` has
    /// one entry per colour shown by a referee who gave a red light, in the order red, blue,
    /// yellow; none for a good lift (a minority referee's card stays in `refs`, a dissent).
    /// Labels are cut to [`LABEL_MAX`] characters.
    pub fn new(lift: Lift, result: Verdict, lights: [Verdict; 3], calls: Option<&[RefCall; 3]>, cards: bool, reason: &dyn Fn(Lift, Card) -> (String, String)) -> Decision {
        let shown = |i: usize| -> Vec<Card> {
            match calls {
                Some(c) if cards => c[i].cards.list().collect(),
                _ => Vec::new(),
            }
        };
        let refs: Vec<DecisionRef> = RefPos::ALL.iter().enumerate().map(|(i, pos)| DecisionRef { pos: *pos, good: lights[i] == Verdict::Good, cards: shown(i) }).collect();
        let mut reasons = Vec::new();
        if result == Verdict::Bad {
            for card in Card::ALL {
                let by: Vec<RefPos> = refs.iter().filter(|r| !r.good && r.cards.contains(&card)).map(|r| r.pos).collect();
                if !by.is_empty() {
                    let (label, detail) = reason(lift, card);
                    reasons.push(Reason { card, refs: by, label: label.trim().chars().take(LABEL_MAX).collect(), detail: detail.trim().to_string() });
                }
            }
        }
        Decision { result, refs, reasons }
    }
}

/// `flags.record`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Record {
    State,
    American,
    Regional,
    World,
}

/// `flags`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Flags {
    pub record: Option<Record>,
    pub attempt_change: bool,
    pub jury_overturned: bool,
}

/// One row of `standings.rows`.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StandingRow {
    pub id: String,
    pub name: String,
    pub team: String,
    pub place: u32,
    pub squat: Option<f32>,
    pub bench: Option<f32>,
    pub dead: Option<f32>,
    pub subtotal: Option<f32>,
    pub total: Option<f32>,
    pub bombed_out: bool,
    pub current: bool,
}

/// `standings`: the current lifter's division and weight class over the whole meet, ranked.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Standings {
    pub division: String,
    /// `None` when ranked by total, else the name of the federation's formula.
    pub scored_by: Option<String>,
    pub rows: Vec<StandingRow>,
}

/// One row of `flightOrder.rows`.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct FlightOrderRow {
    pub id: String,
    pub name: String,
    pub team: String,
    #[serde(rename = "class")]
    pub class_label: String,
    pub lot: u32,
    /// The opening attempt of the lift.
    pub weight: Option<f32>,
}

/// `flightOrder`: the whole flight in opening-attempt order, fixed when the flight starts.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct FlightOrder {
    pub flight: String,
    pub lift: Lift,
    pub rows: Vec<FlightOrderRow>,
}

/// Everything [`state_with`] adds to a v1 `state`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Extras {
    /// `"kg"` or `"lb"`.
    pub units: String,
    /// 0, 1 or 2 entries.
    pub next: Vec<NextUp>,
    /// The current lifter's place in their class, over the whole meet, if this attempt is good.
    pub if_successful: Option<u32>,
    pub last: Option<Last>,
    pub flags: Flags,
    pub standings: Option<Standings>,
    pub flight_order: Option<FlightOrder>,
    /// Lifter history ("Lifter history and personal records" in the extensions): unlike the
    /// fields above, each of these is left OUT of the message when `None`, never sent as `null`.
    /// The app decides who gets them (its trust rules); this module only places them.
    /// `profile`, for commentators (with `trust` and `pr` inside).
    pub profile: Option<Value>,
    /// `pr`, what viewers may see for the attempt on the bar.
    pub pr: Option<Value>,
    /// `bestLifters`.
    pub best_lifters: Option<Value>,
    /// `last.pr`, added inside `last` (only when `last` is sent).
    pub last_pr: Option<Value>,
    /// `last.prLikely`, added inside `last` (commentators only).
    pub last_pr_likely: Option<Value>,
    /// `decision`, for the attempt whose lights are on the bar: sent only while `lights` is set.
    pub decision: Option<Decision>,
}

/// Any serializable value as JSON (`null` if it cannot be written).
fn to_json<T: Serialize>(v: &T) -> Value {
    serde_json::to_value(v).unwrap_or(Value::Null)
}

/// `{"type":"state", ...}`: the v1 fields of [`state`] plus the fields of [`Extras`].
pub fn state_with(meet: &MeetState, extras: &Extras) -> String {
    let mut value = state_value(meet);
    if let Value::Object(map) = &mut value {
        map.insert("units".into(), Value::from(extras.units.as_str()));
        map.insert("next".into(), to_json(&extras.next));
        map.insert("ifSuccessful".into(), extras.if_successful.map_or(Value::Null, |p| json!({ "place": p })));
        map.insert("last".into(), to_json(&extras.last));
        map.insert("flags".into(), to_json(&extras.flags));
        map.insert("standings".into(), to_json(&extras.standings));
        map.insert("flightOrder".into(), to_json(&extras.flight_order));
        if meet.lights.is_some()
            && let Some(d) = &extras.decision
        {
            map.insert("decision".into(), to_json(d));
        }
        for (k, v) in [("profile", &extras.profile), ("pr", &extras.pr), ("bestLifters", &extras.best_lifters)] {
            if let Some(v) = v {
                map.insert(k.into(), v.clone());
            }
        }
        if let Some(Value::Object(last)) = map.get_mut("last") {
            for (k, v) in [("pr", &extras.last_pr), ("prLikely", &extras.last_pr_likely)] {
                if let Some(v) = v {
                    last.insert(k.into(), v.clone());
                }
            }
        }
    }
    value.to_string()
}

/// The `event` message's values.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EventInfo {
    pub meet: String,
    pub session: Option<u32>,
    pub flight: String,
    /// The flights of the session, in order.
    pub flights: Vec<String>,
    pub lift: Lift,
    /// `None` after deadlifts.
    pub next_lift: Option<Lift>,
    pub platform: Option<String>,
}

/// `{"type":"event","meet":"...","session":2,"flight":"B","flights":["A","B"],"lift":"squat",
/// "nextLift":"bench","platform":"1"}`.
pub fn event(info: &EventInfo) -> String {
    let mut value = to_json(info);
    if let Value::Object(map) = &mut value {
        map.insert("type".into(), Value::from("event"));
    }
    value.to_string()
}

/// `{"type":"stale"}`: the overlay hides lifter data now.
pub fn stale() -> String {
    json!({ "type": "stale" }).to_string()
}

/// `{"type":"scene","id":"live-board"}`.
pub fn scene(scene: Scene) -> String {
    let id = serde_json::to_value(scene).unwrap_or(Value::Null);
    json!({ "type": "scene", "id": id }).to_string()
}

/// `{"type":"countdown","seconds":300}`, or `{"type":"countdown","seconds":null}` when the scene
/// on air has no timer (the overlay hides its countdown).
pub fn countdown(seconds: Option<u32>) -> String {
    json!({ "type": "countdown", "seconds": seconds }).to_string()
}

/// `{"type":"graphics","visible":false}`.
pub fn graphics(visible: bool) -> String {
    json!({ "type": "graphics", "visible": visible }).to_string()
}

/// Where the overlay server serves sponsor logos: `/sponsor-logo/<file>`.
pub const SPONSOR_LOGO_PATH: &str = "/sponsor-logo/";

/// The overlay's path for a stored logo file (`<content hash>.png`, lowercase hex): `None` for any
/// other name, which the server would refuse anyway.
pub fn sponsor_logo_path(file: &str) -> Option<String> {
    let hash = file.strip_suffix(".png")?;
    let ok = !hash.is_empty() && hash.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b));
    ok.then(|| format!("{SPONSOR_LOGO_PATH}{file}"))
}

/// `{"type":"sponsors","names":[...],"logos":[...]}`. `logos` always has one entry per name (the
/// display revisions of `design/contract-v1-extensions.md`): entry `i` is the path of name `i`'s
/// logo file ([`sponsor_logo_path`]) or `null`. `logo_files` is aligned with `names`; a missing
/// entry or an unusable file name is `null`.
pub fn sponsors<S: AsRef<str>, F: AsRef<str>>(names: &[S], logo_files: &[Option<F>]) -> String {
    let logos: Vec<Option<String>> = (0..names.len())
        .map(|i| logo_files.get(i).and_then(|f| f.as_ref()).and_then(|f| sponsor_logo_path(f.as_ref())))
        .collect();
    let names: Vec<&str> = names.iter().map(AsRef::as_ref).collect();
    json!({ "type": "sponsors", "names": names, "logos": logos }).to_string()
}

/// `{"type":"replay","speed":1}`, `0.75` or `0.5`: the speed the next replay plays at, from
/// `Rules::replay_speed_pct` (50, 75 or 100; anything else is sent as 1). An optional extension
/// of data contract v1: a pack may use it (e.g. for a speed badge) or ignore it, and a v1 pack
/// that does not know it is unaffected.
pub fn replay(speed_pct: u32) -> String {
    let speed = match speed_pct {
        50 => json!(0.5),
        75 => json!(0.75),
        _ => json!(1),
    };
    json!({ "type": "replay", "speed": speed }).to_string()
}

/// The three phases of the optional wipe transition (`design/contract-v1-extensions.md`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Wipe {
    /// Animate until the frame is opaque, then hold covered.
    Cover,
    /// Animate off.
    Reveal,
    /// Remove at once, no animation (Panic, graphics hidden, a step that failed).
    Clear,
}

/// `{"type":"wipe","phase":"cover"}`, `"reveal"` or `"clear"`. Never replayed to late joiners.
pub fn wipe(phase: Wipe) -> String {
    let phase = match phase {
        Wipe::Cover => "cover",
        Wipe::Reveal => "reveal",
        Wipe::Clear => "clear",
    };
    json!({ "type": "wipe", "phase": phase }).to_string()
}

/// `{"type":"replayExit"}`: the replay scene's graphics fade out while the app grows the live
/// camera; the next `scene` fades in (`design/contract-v1-extensions.md`, "Replay exit"). Never
/// replayed to late joiners, like `wipe`: the hub caches only the types it replays.
pub fn replay_exit() -> String {
    json!({ "type": "replayExit" }).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use sd_model::Verdict;

    fn parse(s: &str) -> Value {
        serde_json::from_str(s).unwrap()
    }

    #[test]
    fn state_has_contract_field_names() {
        let mut m = MeetState::sample();
        m.clock = None;
        m.lights = Some([Verdict::Good, Verdict::Bad, Verdict::Good]);
        let v = parse(&state(&m));
        assert_eq!(v["type"], "state");
        assert_eq!(v["lift"], "squat");
        assert_eq!(v["attempt"], 2);
        assert_eq!(v["flight"], "A");
        assert_eq!(v["division"], "Men's Raw Collegiate 82.5 kg");
        assert_eq!(v["currentId"], "l1");
        assert!(v["clock"].is_null());
        assert_eq!(v["lights"], json!(["good", "bad", "good"]));
        let l = &v["lifters"][0];
        assert_eq!(l["id"], "l1");
        assert_eq!(l["name"], "Mateo Villarreal");
        assert_eq!(l["team"], "Northside Barbell");
        assert_eq!(l["class"], "Men's Raw Collegiate 82.5 kg");
        assert_eq!(l["lot"], 14);
        assert!(l.get("class_label").is_none());
        assert_eq!(l["attempts"]["squat"][0]["weight"], 190.0);
        assert_eq!(l["attempts"]["squat"][0]["result"], "good");
        assert!(l["attempts"]["squat"][1]["result"].is_null());
        assert!(l["attempts"]["squat"][2]["weight"].is_null());
        assert!(l["attempts"]["bench"].is_array() && l["attempts"]["dead"].is_array());
        assert!(v.get("current_id").is_none());
    }

    #[test]
    fn state_null_lights_and_running_clock() {
        let v = parse(&state(&MeetState::sample()));
        assert_eq!(v["clock"], 47);
        assert!(v["lights"].is_null());
    }

    #[test]
    fn state_with_no_current_lifter_has_null_current_id() {
        let mut m = MeetState::sample();
        m.current_id = None;
        assert!(parse(&state(&m))["currentId"].is_null());
    }

    #[test]
    fn scene_ids_are_kebab_case() {
        let ids: Vec<String> =
            Scene::ALL.iter().map(|s| parse(&scene(*s))["id"].as_str().unwrap().to_string()).collect();
        assert_eq!(
            ids,
            ["live", "live-board", "replay", "coming-up", "flight", "starting", "break", "results", "thanks"]
        );
        assert_eq!(parse(&scene(Scene::Live))["type"], "scene");
    }

    #[test]
    fn countdown_graphics_sponsors() {
        assert_eq!(parse(&countdown(Some(300))), json!({"type":"countdown","seconds":300}));
        assert_eq!(parse(&countdown(None)), json!({"type":"countdown","seconds":null}));        assert_eq!(parse(&graphics(false)), json!({"type":"graphics","visible":false}));
        assert_eq!(parse(&graphics(true)), json!({"type":"graphics","visible":true}));
        assert_eq!(
            parse(&sponsors(&["One".to_string(), "Two".to_string()], &[None::<&str>, None])),
            json!({"type":"sponsors","names":["One","Two"],"logos":[null,null]})
        );
        assert_eq!(parse(&sponsors::<&str, &str>(&[], &[])), json!({"type":"sponsors","names":[],"logos":[]}));
    }

    #[test]
    fn sponsors_carry_one_logo_entry_per_name() {
        let names = ["Acme Barbell", "Bolt Chalk", "Third"];
        assert_eq!(
            parse(&sponsors(&names, &[Some("3fa9c1.png"), None])),
            json!({"type":"sponsors","names":["Acme Barbell","Bolt Chalk","Third"],"logos":["/sponsor-logo/3fa9c1.png",null,null]}),
            "a short list pads with null"
        );
        // A longer list is cut; a name the server would refuse is null.
        let v = parse(&sponsors(&names[..1], &[Some("../x.png"), Some("ab.png")]));
        assert_eq!(v["logos"], json!([null]));
        for bad in ["", ".png", "AB.png", "ab.PNG", "ab.png.png", "ab/c.png", "ab", "ab.jpg"] {
            assert_eq!(sponsor_logo_path(bad), None, "{bad}");
        }
        assert_eq!(sponsor_logo_path("09af.png").as_deref(), Some("/sponsor-logo/09af.png"));
    }

    fn extras() -> Extras {
        Extras {
            units: "kg".into(),
            next: vec![NextUp { id: "l2".into(), name: "Daniel Okafor".into(), team: "Eastgate Barbell".into(), weight: Some(212.5), attempt: 2 }],
            if_successful: Some(2),
            last: Some(Last {
                id: "l1".into(),
                name: "Mateo Villarreal".into(),
                team: "Northside Barbell".into(),
                class_label: "Men's Raw Collegiate 82.5 kg".into(),
                lift: Lift::Squat,
                attempt: 2,
                weight: Some(205.0),
                result: Some(Verdict::Good),
                lights: Some([Verdict::Good, Verdict::Bad, Verdict::Good]),
                calls: None,
                decision: None,
            }),
            flags: Flags { record: None, attempt_change: false, jury_overturned: false },
            standings: Some(Standings {
                division: "Men's Raw Collegiate 82.5 kg".into(),
                scored_by: None,
                rows: vec![StandingRow {
                    id: "l4".into(),
                    name: "Elias Brandt".into(),
                    team: "Riverside Strength".into(),
                    place: 1,
                    squat: Some(210.0),
                    bench: Some(140.0),
                    dead: None,
                    subtotal: Some(350.0),
                    total: None,
                    bombed_out: false,
                    current: false,
                }],
            }),
            flight_order: Some(FlightOrder {
                flight: "A".into(),
                lift: Lift::Squat,
                rows: vec![FlightOrderRow {
                    id: "l1".into(),
                    name: "Mateo Villarreal".into(),
                    team: "Northside Barbell".into(),
                    class_label: "Men's Raw Collegiate 82.5 kg".into(),
                    lot: 14,
                    weight: Some(190.0),
                }],
            }),
            profile: None,
            pr: None,
            best_lifters: None,
            last_pr: None,
            last_pr_likely: None,
            decision: None,
        }
    }

    #[test]
    fn state_with_extras_has_the_spec_shapes() {
        let m = MeetState::sample();
        let v = parse(&state_with(&m, &extras()));
        let plain = parse(&state(&m));
        let (all, plain) = (v.as_object().unwrap(), plain.as_object().unwrap());
        for (k, want) in plain {
            assert_eq!(&all[k], want, "v1 field {k} unchanged");
        }
        assert_eq!(all.len(), plain.len() + 7, "{:?}", all.keys().collect::<Vec<_>>());
        assert_eq!(v["units"], "kg");
        assert_eq!(v["next"], json!([{"id":"l2","name":"Daniel Okafor","team":"Eastgate Barbell","weight":212.5,"attempt":2}]));
        assert_eq!(v["ifSuccessful"], json!({"place": 2}));
        assert_eq!(
            v["last"],
            json!({"id":"l1","name":"Mateo Villarreal","team":"Northside Barbell","class":"Men's Raw Collegiate 82.5 kg",
                   "lift":"squat","attempt":2,"weight":205.0,"result":"good","lights":["good","bad","good"]})
        );
        assert_eq!(v["flags"], json!({"record":null,"attemptChange":false,"juryOverturned":false}));
        assert_eq!(
            v["standings"],
            json!({"division":"Men's Raw Collegiate 82.5 kg","scoredBy":null,"rows":[
                {"id":"l4","name":"Elias Brandt","team":"Riverside Strength","place":1,"squat":210.0,"bench":140.0,
                 "dead":null,"subtotal":350.0,"total":null,"bombedOut":false,"current":false}]})
        );
        assert_eq!(
            v["flightOrder"],
            json!({"flight":"A","lift":"squat","rows":[{"id":"l1","name":"Mateo Villarreal","team":"Northside Barbell",
                   "class":"Men's Raw Collegiate 82.5 kg","lot":14,"weight":190.0}]})
        );
    }

    #[test]
    fn state_with_unknown_extras_sends_nulls() {
        let m = MeetState::sample();
        let v = parse(&state_with(&m, &Extras { units: "lb".into(), ..Extras::default() }));
        assert_eq!(v["units"], "lb");
        assert_eq!(v["next"], json!([]));
        for k in ["ifSuccessful", "last", "standings", "flightOrder"] {
            assert!(v[k].is_null(), "{k}: {}", v[k]);
        }
        let flags = Flags { record: Some(Record::American), attempt_change: true, jury_overturned: true };
        let v = parse(&state_with(&m, &Extras { flags, ..Extras::default() }));
        assert_eq!(v["flags"], json!({"record":"american","attemptChange":true,"juryOverturned":true}));
        let sb = Standings { division: "D".into(), scored_by: Some("DOTS".into()), rows: Vec::new() };
        let v = parse(&state_with(&m, &Extras { standings: Some(sb), ..Extras::default() }));
        assert_eq!(v["standings"], json!({"division":"D","scoredBy":"DOTS","rows":[]}));
        let last = Last { lights: None, result: None, weight: None, ..extras().last.unwrap() };
        let v = parse(&state_with(&m, &Extras { last: Some(last), ..Extras::default() }));
        assert!(v["last"]["lights"].is_null() && v["last"]["result"].is_null() && v["last"]["weight"].is_null());
    }

    #[test]
    fn history_fields_are_absent_unless_given() {
        let m = MeetState::sample();
        let v = parse(&state_with(&m, &extras()));
        for k in ["profile", "pr", "bestLifters"] {
            assert!(v.get(k).is_none(), "{k} absent without history");
        }
        assert!(v["last"].get("pr").is_none() && v["last"].get("prLikely").is_none());
        let pr = json!({"lift": {"by": 7.5}, "total": null});
        let with = Extras {
            profile: Some(json!({"source": "attempt", "trust": "verified"})),
            pr: Some(pr.clone()),
            best_lifters: Some(json!([])),
            last_pr: Some(pr.clone()),
            last_pr_likely: Some(pr.clone()),
            ..extras()
        };
        let v = parse(&state_with(&m, &with));
        assert_eq!(v["profile"]["trust"], "verified");
        assert_eq!(v["pr"], pr);
        assert_eq!(v["bestLifters"], json!([]));
        assert_eq!((&v["last"]["pr"], &v["last"]["prLikely"]), (&pr, &pr));
        // No `last`: the last-attempt fields have nowhere to go and are not sent.
        let v = parse(&state_with(&m, &Extras { last: None, ..with }));
        assert!(v["last"].is_null());
    }

    #[test]
    fn event_and_stale_shapes() {
        let info = EventInfo {
            meet: "Demo meet".into(),
            session: Some(2),
            flight: "B".into(),
            flights: vec!["A".into(), "B".into(), "C".into()],
            lift: Lift::Squat,
            next_lift: Some(Lift::Bench),
            platform: Some("1".into()),
        };
        assert_eq!(
            parse(&event(&info)),
            json!({"type":"event","meet":"Demo meet","session":2,"flight":"B","flights":["A","B","C"],
                   "lift":"squat","nextLift":"bench","platform":"1"})
        );
        let after_dead = EventInfo { session: None, lift: Lift::Dead, next_lift: None, platform: None, flights: Vec::new(), ..info };
        let v = parse(&event(&after_dead));
        assert!(v["nextLift"].is_null() && v["session"].is_null() && v["platform"].is_null());
        assert_eq!(v["lift"], "dead");
        assert_eq!(v["flights"], json!([]));
        assert_eq!(parse(&stale()), json!({"type":"stale"}));
    }

    #[test]
    fn replay_speed_is_a_json_number() {
        assert_eq!(replay(100), r#"{"speed":1,"type":"replay"}"#);
        assert_eq!(parse(&replay(100)), json!({"type":"replay","speed":1}));
        assert_eq!(parse(&replay(75)), json!({"type":"replay","speed":0.75}));
        assert_eq!(parse(&replay(50)), json!({"type":"replay","speed":0.5}));
        assert_eq!(parse(&replay(33)), json!({"type":"replay","speed":1}));
        assert!(parse(&replay(50))["speed"].is_number());
    }

    #[test]
    fn wipe_phases_match_the_spec() {
        assert_eq!(parse(&wipe(Wipe::Cover)), json!({"type":"wipe","phase":"cover"}));
        assert_eq!(parse(&wipe(Wipe::Reveal)), json!({"type":"wipe","phase":"reveal"}));
        assert_eq!(parse(&wipe(Wipe::Clear)), json!({"type":"wipe","phase":"clear"}));
    }

    #[test]
    fn replay_exit_matches_the_spec() {
        assert_eq!(parse(&replay_exit()), json!({"type":"replayExit"}));
    }
}
