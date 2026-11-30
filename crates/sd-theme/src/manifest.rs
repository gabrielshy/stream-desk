//! The typed `theme.json`. Unknown fields are ignored; absent fields take defaults, and the
//! checker (not the parser) decides what is an error.

use std::collections::BTreeMap;

use serde::{Deserialize, Deserializer};
use serde_json::Value;

/// The `format` value every pack carries.
pub const FORMAT: &str = "streamdesk-theme";

/// `[x, y, width, height]` in overlay pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

impl Rect {
    /// Where the replay scene shows the clip when the pack does not say.
    pub const DEFAULT_CLIP: Rect = Rect { x: 80.0, y: 150.0, w: 1180.0, h: 664.0 };
    /// Where the replay scene shows the live camera when the pack does not say.
    pub const DEFAULT_CAMERA: Rect = Rect { x: 1320.0, y: 150.0, w: 520.0, h: 292.0 };

    /// Four finite numbers with a positive size; anything else is `None`.
    fn from_value(v: &Value) -> Option<Rect> {
        let a = v.as_array().filter(|a| a.len() == 4)?;
        let n: Vec<f64> = a.iter().filter_map(Value::as_f64).filter(|n| n.is_finite()).collect();
        (n.len() == 4 && n[2] > 0.0 && n[3] > 0.0).then(|| Rect { x: n[0], y: n[1], w: n[2], h: n[3] })
    }
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Meet {
    pub host: String,
    pub venue: String,
    /// Usually `YYYY-MM-DD`; kept as written.
    pub date: String,
    pub sanction: String,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Assets {
    pub logo: Option<String>,
    pub background: Option<String>,
    /// The emblem the pack's own wipe draws; the app only carries it.
    pub emblem: Option<String>,
}

/// `transitions.wipe`: the pack's full-screen wipe around a replay, in milliseconds. The checker
/// decides whether the values make sense.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Wipe {
    /// Time to cover the whole frame.
    pub cover_ms: u32,
    /// Time to uncover it again.
    pub reveal_ms: u32,
    /// The pack reveals by itself this long after a `cover` with no `reveal` or `clear`.
    pub max_hold_ms: u32,
}

/// `transitions.replayExit`: the way back from a replay where the live camera grows to the full
/// frame, in milliseconds. The checker decides whether the values make sense.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ReplayExit {
    /// Time the pack takes to fade out the replay scene's graphics.
    pub clear_ms: u32,
    /// Time the app takes to grow the camera to the full frame.
    pub grow_ms: u32,
    /// Time the next scene's graphics take to fade in.
    pub fade_in_ms: u32,
    /// The pack fades the replay graphics back in this long after `replayExit` with no `scene`.
    pub max_wait_ms: u32,
    /// A border the app draws in OBS around the growing camera; `None`: no border.
    pub frame: Option<ReplayExitFrame>,
}

/// `transitions.replayExit.frame`: the border around the growing live picture.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct ReplayExitFrame {
    /// `"#RRGGBB"` as `0xRRGGBB`; `None` when absent or not in that form (a checker problem).
    #[serde(deserialize_with = "hex_color")]
    pub color: Option<u32>,
    /// Thickness in overlay pixels.
    pub px: u32,
}

/// `"#RRGGBB"` (either case) as `0xRRGGBB`; anything else is `None`.
fn hex_color<'de, D: Deserializer<'de>>(d: D) -> Result<Option<u32>, D::Error> {
    let v = Value::deserialize(d)?;
    let hex = v.as_str().and_then(|s| s.strip_prefix('#')).filter(|h| h.len() == 6 && h.bytes().all(|b| b.is_ascii_hexdigit()));
    Ok(hex.and_then(|h| u32::from_str_radix(h, 16).ok()))
}

/// `transitions`: optional; a pack without it has none.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Transitions {
    pub wipe: Option<Wipe>,
    pub replay_exit: Option<ReplayExit>,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Font {
    pub family: String,
    #[serde(rename = "use")]
    pub usage: String,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Sponsor {
    pub name: String,
    pub placeholder: bool,
}

/// Replay settings. A window that is absent or malformed takes its default.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Replay {
    pub seconds: f64,
    pub speed: f64,
    #[serde(deserialize_with = "clip_window")]
    pub clip_window: Rect,
    #[serde(deserialize_with = "camera_window")]
    pub camera_window: Rect,
}

impl Default for Replay {
    fn default() -> Self {
        Replay { seconds: 20.0, speed: 0.5, clip_window: Rect::DEFAULT_CLIP, camera_window: Rect::DEFAULT_CAMERA }
    }
}

fn window<'de, D: Deserializer<'de>>(d: D, default: Rect) -> Result<Rect, D::Error> {
    Ok(Rect::from_value(&Value::deserialize(d)?).unwrap_or(default))
}
fn clip_window<'de, D: Deserializer<'de>>(d: D) -> Result<Rect, D::Error> {
    window(d, Rect::DEFAULT_CLIP)
}
fn camera_window<'de, D: Deserializer<'de>>(d: D) -> Result<Rect, D::Error> {
    window(d, Rect::DEFAULT_CAMERA)
}

fn one() -> u64 {
    1
}
fn full_hd() -> [u32; 2] {
    [1920, 1080]
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Manifest {
    pub format: String,
    pub format_version: u64,
    pub data_contract: u64,
    pub id: String,
    pub name: String,
    pub meet: Meet,
    /// Relative path of the overlay page.
    pub overlay: String,
    /// `[width, height]`; 1920 x 1080 when absent.
    pub resolution: [u32; 2],
    pub scenes: Vec<String>,
    /// Relative path of the safe slate PNG.
    pub safe_slate: String,
    pub assets: Assets,
    pub colors: BTreeMap<String, String>,
    pub fonts: Vec<Font>,
    pub sponsors: Vec<Sponsor>,
    pub replay: Replay,
    pub transitions: Transitions,
}

impl Default for Manifest {
    fn default() -> Self {
        Manifest {
            format: String::new(),
            format_version: one(),
            data_contract: one(),
            id: String::new(),
            name: String::new(),
            meet: Meet::default(),
            overlay: String::new(),
            resolution: full_hd(),
            scenes: Vec::new(),
            safe_slate: String::new(),
            assets: Assets::default(),
            colors: BTreeMap::new(),
            fonts: Vec::new(),
            sponsors: Vec::new(),
            replay: Replay::default(),
            transitions: Transitions::default(),
        }
    }
}

impl Manifest {
    /// Parses `theme.json` text (a leading byte order mark is accepted).
    pub fn parse(text: &str) -> Result<Manifest, serde_json::Error> {
        serde_json::from_str(text.strip_prefix('\u{feff}').unwrap_or(text))
    }

    /// The pack's wipe when it declares one with values that make sense ([`Wipe::problem`]).
    pub fn wipe(&self) -> Option<Wipe> {
        self.transitions.wipe.filter(|w| w.problem().is_none())
    }

    /// The pack's replay exit when it declares one with values that make sense
    /// ([`ReplayExit::problem`]).
    pub fn replay_exit(&self) -> Option<ReplayExit> {
        self.transitions.replay_exit.filter(|r| r.problem().is_none())
    }
}

/// The longest `coverMs` or `revealMs` accepted.
pub const WIPE_MAX_MS: u32 = 2000;
/// `maxHoldMs` must leave at least this long after the cover.
pub const WIPE_HOLD_MARGIN_MS: u32 = 500;

impl Wipe {
    /// Why these values cannot be used, if they cannot.
    pub fn problem(&self) -> Option<String> {
        for (name, v) in [("coverMs", self.cover_ms), ("revealMs", self.reveal_ms)] {
            if v == 0 || v > WIPE_MAX_MS {
                return Some(format!("The wipe's {name} is {v}; it must be 1 to {WIPE_MAX_MS}."));
            }
        }
        let least = self.cover_ms.saturating_add(WIPE_HOLD_MARGIN_MS);
        (self.max_hold_ms < least).then(|| format!("The wipe's maxHoldMs is {}; it must be at least coverMs plus {WIPE_HOLD_MARGIN_MS} ({least}).", self.max_hold_ms))
    }
}

/// The longest `clearMs` or `growMs` accepted: the replay's graphics are gone for both.
pub const REPLAY_EXIT_MAX_MS: u32 = 2000;
/// The longest `fadeInMs` accepted.
pub const REPLAY_EXIT_FADE_MAX_MS: u32 = 3000;
/// The thickest `frame.px` accepted.
pub const REPLAY_EXIT_FRAME_MAX_PX: u32 = 24;
/// `maxWaitMs` must leave at least this long after `clearMs` plus `growMs` (the app's `scene`
/// comes then).
pub const REPLAY_EXIT_WAIT_MARGIN_MS: u32 = 500;

impl ReplayExit {
    /// Why these values cannot be used, if they cannot.
    pub fn problem(&self) -> Option<String> {
        for (name, v, max) in [("clearMs", self.clear_ms, REPLAY_EXIT_MAX_MS), ("growMs", self.grow_ms, REPLAY_EXIT_MAX_MS), ("fadeInMs", self.fade_in_ms, REPLAY_EXIT_FADE_MAX_MS)] {
            if v == 0 || v > max {
                return Some(format!("The replay exit's {name} is {v}; it must be 1 to {max}."));
            }
        }
        if let Some(f) = self.frame {
            if f.color.is_none() {
                return Some("The replay exit's frame color must be written #RRGGBB.".into());
            }
            if f.px == 0 || f.px > REPLAY_EXIT_FRAME_MAX_PX {
                return Some(format!("The replay exit's frame px is {}; it must be 1 to {REPLAY_EXIT_FRAME_MAX_PX}.", f.px));
            }
        }
        let least = self.clear_ms.saturating_add(self.grow_ms).saturating_add(REPLAY_EXIT_WAIT_MARGIN_MS);
        (self.max_wait_ms < least).then(|| {
            format!("The replay exit's maxWaitMs is {}; it must be at least clearMs plus growMs plus {REPLAY_EXIT_WAIT_MARGIN_MS} ({least}).", self.max_wait_ms)
        })
    }
}
