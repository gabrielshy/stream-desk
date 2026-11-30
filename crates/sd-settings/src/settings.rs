use std::collections::BTreeMap;

use sd_model::Rules;
use serde::{Deserialize, Serialize};

/// Everything the app remembers between runs, except passwords (see [`crate::secrets`]).
///
/// Every field has a default, so an older or partial file still loads, and unknown fields in a
/// newer file are ignored.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// File format version. Currently 1.
    pub version: u32,
    pub meet_id: String,
    pub platform_id: Option<String>,
    /// `None` means the default LiftingCast host.
    pub liftingcast_base_url: Option<String>,
    pub reconnect_meet_on_start: bool,
    pub obs_address: String,
    pub obs_connect_on_start: bool,
    pub camera_source: Option<String>,
    pub venue_mic: Option<String>,
    /// Record replays from the camera only (the Source Record plugin), without the overlay.
    /// Missing in older files, which load with `true`.
    pub clean_replay: bool,
    /// "Replay wipe": cover the cut into and out of a replay with the theme pack's wipe, when the
    /// pack has one. Missing in older files, which load with `true`.
    pub replay_wipe: bool,
    /// "Back to live": the way back from a replay, `"grow"` (the live picture grows, when the pack
    /// has a replay exit), `"wipe"` (the pack's wipe) or `"cut"`. "Replay wipe" then only governs
    /// the way into a replay. Missing in older files, which load with `"grow"`; an unknown value is
    /// read as `"grow"` by the app.
    pub back_to_live: String,
    /// An older file (its `rules` have no `replay_back_s`) is migrated once on load: see
    /// [`migrate_rules`].
    pub rules: Rules,
    pub theme_id: Option<String>,
    pub stream_deck_model: Option<String>,
    /// Last window size in logical pixels.
    pub window: Option<(f32, f32)>,
    /// Hotkeys: action id to key name ("R", "1", "F5", "Space", "Esc"). Empty means every
    /// action has its default key; an action mapped to "" has none. The app ignores ids and
    /// key names it does not know. Missing in older files, which load with it empty.
    pub hotkeys: BTreeMap<String, String>,
    /// OBS audio inputs the audio check watches, by name. Empty means the default: every
    /// unmuted input. Missing in older files, which load with it empty.
    pub watched_audio: Vec<String>,
    /// "Lift clips": keep a named copy of every decided lift in the clip library (`true`), or
    /// only the newest two replay clips (`false`). Missing in older files, which load with `false`.
    pub keep_every_lift: bool,
    /// The clip library folder. `None` means the default (`%USERPROFILE%\Videos\Stream Desk
    /// clips`). Missing in older files, which load with `None`.
    pub clip_library: Option<String>,
    /// "Record a local copy while streaming": starting the stream from the app also starts OBS
    /// recording, stopping it stops the recording. Missing in older files, which load with `false`.
    pub record_local: bool,
    /// "Commentator page": serve the read-only commentator page on the local network at launch.
    /// Missing in older files, which load with `false`.
    pub commentary: bool,
    /// Sponsor names edited in the app, by theme pack id. A pack with an entry shows these names
    /// instead of its manifest's. Missing in older files, which load with it empty.
    pub sponsors: BTreeMap<String, Vec<String>>,
    /// Sponsor logos, by theme pack id, aligned by index with that pack's `sponsors` list: entry
    /// `i` is the logo of name `i`, a file name in the app's `sponsor-logos` folder
    /// (`<content hash>.png`), or `None`. A missing entry, or a list shorter than the names, means
    /// no logo. Kept apart from `sponsors` so a file with logos still loads in an older Stream Desk
    /// (which drops this field when it saves). The app writes an entry only while a logo is set.
    /// Missing in older files, which load with it empty.
    pub sponsor_logos: BTreeMap<String, Vec<Option<String>>>,
    /// Lifters tab, "History on the stream": `"verified"` (PR tags for verified lifters only),
    /// `"reviewed"` (verified and reviewed) or `"off"`. Missing in older files, which load with
    /// `"verified"`; an unknown value is read as `"verified"` by the app.
    pub history_on_stream: String,
    /// Lifters tab, best-lifter formula: `"dots"` or `"ipf-gl"`. Missing in older files, which
    /// load with `"dots"`.
    pub best_lifter_formula: String,
    /// Lifters tab, "Meet state" (a two-letter code) for the evidence's state check. Missing in
    /// older files, which load with `"TX"`.
    pub meet_state: String,
    /// Automation, "Lifter card when a lifter is called": on, and its seconds on screen. Missing
    /// in older files, which load with on and 8.
    pub lifter_card: bool,
    pub lifter_card_s: u32,
    /// Automation, "No-lift reasons" ([`crate::reasons`]). Missing in older files, which load
    /// with the rule on and the USA Powerlifting wording.
    pub no_lift_reasons: crate::reasons::NoLiftReasons,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            version: 1,
            meet_id: String::new(),
            platform_id: None,
            liftingcast_base_url: None,
            reconnect_meet_on_start: true,
            obs_address: "ws://127.0.0.1:4455".to_string(),
            obs_connect_on_start: true,
            camera_source: None,
            venue_mic: None,
            clean_replay: true,
            replay_wipe: true,
            back_to_live: "grow".to_string(),
            rules: Rules::default(),
            theme_id: None,
            stream_deck_model: None,
            window: None,
            hotkeys: BTreeMap::new(),
            watched_audio: Vec::new(),
            keep_every_lift: false,
            clip_library: None,
            record_local: false,
            commentary: false,
            sponsors: BTreeMap::new(),
            sponsor_logos: BTreeMap::new(),
            history_on_stream: "verified".to_string(),
            best_lifter_formula: "dots".to_string(),
            meet_state: "TX".to_string(),
            lifter_card: true,
            lifter_card_s: 8,
            no_lift_reasons: crate::reasons::NoLiftReasons::default(),
        }
    }
}

/// The replay buffer length an older file is given at least, in seconds.
pub const MIGRATED_REPLAY_LEN_S: u32 = 30;
/// The replay length an older file is given, in seconds of footage.
pub const MIGRATED_REPLAY_SHOW_S: u32 = 11;

/// Older files timed a replay from the end of the clip; their `rules` have no `replay_back_s`.
/// Such a file gets the default look-back (serde's default), `replay_show_s` 11 and a buffer of at
/// least 30 s. `raw` is the file as JSON; a file with no `rules` at all already has the defaults.
/// Once saved, the file carries `replay_back_s` and is never migrated again.
pub fn migrate_rules(settings: &mut Settings, raw: &serde_json::Value) {
    let Some(rules) = raw.get("rules").and_then(serde_json::Value::as_object) else { return };
    if rules.contains_key("replay_back_s") {
        return;
    }
    settings.rules.replay_show_s = MIGRATED_REPLAY_SHOW_S;
    settings.rules.replay_len_s = settings.rules.replay_len_s.max(MIGRATED_REPLAY_LEN_S);
}
