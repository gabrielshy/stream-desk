//! Audio inputs: the meter stream reduced to one `Update::Audio` per window, mute changes, and
//! which inputs have audio.
//!
//! `InputVolumeMeters` carries, per input, `inputLevelsMul`: one `[magnitude, peak, input peak]`
//! triple per channel as linear multipliers. In obs-websocket's `Obs_VolumeMeter.cpp` the first
//! two are multiplied by the input's volume (0 while muted) and the third is not, so index 1 is
//! the post-fader sample peak: what actually goes into the mix. That is the number used here,
//! the highest over all channels and every event in the window, in dBFS clamped to -100..0.
//!
//! Only inputs that have appeared in the meter stream with at least one channel are reported:
//! OBS answers `GetInputMute` for window captures and browser sources too, which carry no sound.
//! An input is reported once its mute state is known (the sweep, a mute event, or, for one that
//! first shows in the meter stream after the sweep, its own `GetInputMute`), so the app never
//! takes a muted input for an unmuted one.
//!
//! Each input's fader comes from `GetInputVolume` (the sweep, and with a new input's mute) and
//! `InputVolumeChanged`, in dB (`inputVolumeDb`).

use std::collections::BTreeMap;

use serde_json::{Value, json};
use tokio::time::Instant;

use crate::conn::Conn;
use crate::proto::{self, CODE_INVALID_STATE};
use crate::{AUDIO_WINDOW, AudioLevel, Update};

/// Index of the post-fader peak in a channel's `[magnitude, peak, input peak]`.
const POST_FADER_PEAK: usize = 1;
/// `OBS_SOURCE_AUDIO` in `inputKindCaps` (OBS 30+ lists it in `GetInputList`).
const CAP_AUDIO: u64 = 1 << 1;

#[derive(Default)]
struct Input {
    muted: bool,
    /// Highest post-fader peak (linear) in the current window.
    peak: f32,
    /// Seen in the meter stream with at least one channel: the input carries audio.
    metered: bool,
    /// `muted` is OBS's answer, not a guess.
    known: bool,
    /// The fader in dB, once OBS has said.
    volume_db: Option<f32>,
}

/// The audio inputs the connection knows of, and the meter window in progress.
#[derive(Default)]
pub(crate) struct Meter {
    inputs: BTreeMap<String, Input>,
    window: Option<Instant>,
    /// A sweep has finished: an input new to the meter stream after it asks for its own state.
    swept: bool,
}

impl Meter {
    /// Every metered input's level so far in this window; `reset` starts the next window.
    fn levels(&mut self, reset: bool) -> Vec<AudioLevel> {
        self.inputs
            .iter_mut()
            .filter(|(_, i)| i.metered && i.known)
            .map(|(name, i)| {
                let l = AudioLevel { input: name.clone(), peak_db: to_db(i.peak), muted: i.muted, volume_db: i.volume_db };
                if reset {
                    i.peak = 0.0;
                }
                l
            })
            .collect()
    }
}

/// A linear level as dBFS, -100 (silence) to 0.
pub(crate) fn to_db(mul: f32) -> f32 {
    if !mul.is_finite() || mul <= 0.0 {
        return -100.0;
    }
    (20.0 * mul.log10()).clamp(-100.0, 0.0)
}

/// A fader in dB from a `GetInputVolume` answer or an `InputVolumeChanged` event: `inputVolumeDb`,
/// or from `inputVolumeMul` when the dB figure is not a number (OBS sends -inf as null).
fn volume_of(v: &Value) -> Option<f32> {
    match v["inputVolumeDb"].as_f64() {
        Some(db) if db.is_finite() => Some((db as f32).max(-100.0)),
        _ => v["inputVolumeMul"].as_f64().map(|m| to_db(m as f32)),
    }
}

/// How many channels an input's `inputLevelsMul` has.
fn channels_of(levels: &Value) -> usize {
    levels.as_array().map_or(0, Vec::len)
}

/// The highest post-fader peak over an input's channels.
fn peak_of(levels: &Value) -> f32 {
    levels
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|ch| ch.get(POST_FADER_PEAK).and_then(Value::as_f64))
        .map(|v| v as f32)
        .filter(|v| v.is_finite())
        .fold(0.0, f32::max)
}

/// One `InputVolumeMeters` event. The window's update goes out with the first event at least
/// [`AUDIO_WINDOW`] after the window opened, so never more than one per window.
pub(crate) fn on_meters(conn: &Conn, d: &Value) {
    let now = Instant::now();
    let mut new = Vec::new();
    let levels = {
        let mut st = conn.sh.state();
        if !st.meters {
            return; // still in flight when the stream was switched off
        }
        let m = &mut st.audio;
        for i in d["inputs"].as_array().into_iter().flatten() {
            let Some(name) = i["inputName"].as_str() else { continue };
            let peak = peak_of(&i["inputLevelsMul"]);
            let metered = channels_of(&i["inputLevelsMul"]) > 0;
            match m.inputs.get_mut(name) {
                Some(e) => {
                    e.peak = e.peak.max(peak);
                    e.metered |= metered;
                }
                // Its mute state comes with the next sweep, or (after the sweep) its own request.
                None => {
                    m.inputs.insert(name.to_string(), Input { muted: false, peak, metered, known: false, volume_db: None });
                    if m.swept {
                        new.push(name.to_string());
                    }
                }
            }
        }
        for name in new.drain(..) {
            tokio::spawn(learn(conn.clone(), name));
        }
        let start = *m.window.get_or_insert(now);
        if now.duration_since(start) < AUDIO_WINDOW {
            return;
        }
        m.window = Some(now);
        m.levels(true)
    };
    conn.sh.emit(Update::Audio(levels));
}

/// An input new to the meter stream after the sweep: its mute state and fader, then one
/// `Update::Audio`. Without an answer it is reported as unmuted, as before the sweep knew it.
async fn learn(conn: Conn, name: String) {
    let mute = conn.rpc.start("GetInputMute", json!({ "inputName": name }), false);
    let volume = conn.rpc.start("GetInputVolume", json!({ "inputName": name }), false);
    let muted = mute.wait().await.ok().and_then(|v| v["inputMuted"].as_bool());
    let volume_db = volume.wait().await.ok().and_then(|v| volume_of(&v));
    let levels = {
        let mut st = conn.sh.state();
        let Some(i) = st.audio.inputs.get_mut(&name) else { return };
        if !i.known {
            i.muted = muted.unwrap_or(i.muted);
            i.known = true;
        }
        if i.volume_db.is_none() {
            i.volume_db = volume_db;
        }
        st.audio.levels(false)
    };
    conn.sh.emit(Update::Audio(levels));
}

/// `InputMuteStateChanged`: reported at once, with the window's levels so far.
pub(crate) fn on_mute(conn: &Conn, d: &Value) {
    let (Some(name), Some(muted)) = (d["inputName"].as_str(), d["inputMuted"].as_bool()) else { return };
    let levels = {
        let mut st = conn.sh.state();
        let i = st.audio.inputs.entry(name.to_string()).or_default();
        i.muted = muted;
        i.known = true;
        st.audio.levels(false)
    };
    conn.sh.emit(Update::Audio(levels));
}

/// `InputVolumeChanged`: reported at once, like a mute change. An input not seen yet is left to
/// the meter stream.
pub(crate) fn on_volume(conn: &Conn, d: &Value) {
    let (Some(name), Some(db)) = (d["inputName"].as_str(), volume_of(d)) else { return };
    let levels = {
        let mut st = conn.sh.state();
        let Some(i) = st.audio.inputs.get_mut(name) else { return };
        i.volume_db = Some(db);
        st.audio.levels(false)
    };
    conn.sh.emit(Update::Audio(levels));
}

/// `InputRemoved` and `InputNameChanged`: nothing is emitted until the next window.
pub(crate) fn on_removed(conn: &Conn, d: &Value) {
    if let Some(name) = d["inputName"].as_str() {
        conn.sh.state().audio.inputs.remove(name);
    }
}

pub(crate) fn on_renamed(conn: &Conn, d: &Value) {
    if let (Some(old), Some(new)) = (d["oldInputName"].as_str(), d["inputName"].as_str()) {
        let mut st = conn.sh.state();
        if let Some(i) = st.audio.inputs.remove(old) {
            st.audio.inputs.insert(new.to_string(), i);
        }
    }
}

/// `Cmd::SetAudioMeters` on a live session: `Reidentify` with or without the meter bit.
pub(crate) fn set_meters(conn: &Conn, on: bool) {
    {
        let mut st = conn.sh.state();
        if st.meters == on {
            return;
        }
        st.meters = on;
        st.audio.window = None;
    }
    conn.rpc.send_raw(proto::reidentify(on));
}

/// Which of `GetInputList`'s inputs have audio, whether each is muted, and its fader:
/// `GetInputMute` for each (all sent at once), skipping inputs whose `inputKindCaps` says they
/// have no audio, then `GetInputVolume` for those with audio. OBS answers `InvalidResourceState`
/// for an input without audio. Then one `Update::Audio`.
pub(crate) async fn sweep(conn: &Conn, list: &Value) {
    let names: Vec<String> = list["inputs"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|i| i["inputKindCaps"].as_u64().is_none_or(|c| c & CAP_AUDIO != 0))
        .filter_map(|i| i["inputName"].as_str().map(String::from))
        .collect();
    let pending: Vec<_> = names.iter().map(|n| conn.rpc.start("GetInputMute", json!({ "inputName": n }), false)).collect();
    let mut found = BTreeMap::new();
    let mut failed = false;
    for (name, p) in names.into_iter().zip(pending) {
        match p.wait().await {
            Ok(v) => {
                found.insert(name, v["inputMuted"].as_bool().unwrap_or(false));
            }
            Err(e) if e.code == CODE_INVALID_STATE => {}
            Err(_) => failed = true,
        }
    }
    if failed {
        return; // keep what is known rather than drop inputs on a timeout
    }
    let pending: Vec<_> = found.keys().map(|n| conn.rpc.start("GetInputVolume", json!({ "inputName": n }), false)).collect();
    let mut volumes = BTreeMap::new();
    for (name, p) in found.keys().zip(pending) {
        if let Some(db) = p.wait().await.ok().and_then(|v| volume_of(&v)) {
            volumes.insert(name.clone(), db);
        }
    }
    let levels = {
        let mut st = conn.sh.state();
        let m = &mut st.audio;
        m.inputs.retain(|n, _| found.contains_key(n));
        for (name, muted) in found {
            let volume_db = volumes.get(&name).copied();
            let i = m.inputs.entry(name).or_default();
            i.muted = muted;
            i.known = true;
            i.volume_db = volume_db.or(i.volume_db);
        }
        m.swept = true;
        m.levels(false)
    };
    conn.sh.emit(Update::Audio(levels));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn levels_are_dbfs_clamped() {
        assert_eq!(to_db(1.0), 0.0);
        assert_eq!(to_db(2.0), 0.0);
        assert_eq!(to_db(0.0), -100.0);
        assert_eq!(to_db(f32::NAN), -100.0);
        assert!((to_db(0.5) - -6.0206).abs() < 0.01);
        assert_eq!(to_db(1e-9), -100.0);
    }

    #[test]
    fn a_fader_is_read_in_db_or_from_its_multiplier() {
        assert_eq!(volume_of(&json!({ "inputVolumeDb": -6.5, "inputVolumeMul": 0.47 })), Some(-6.5));
        assert_eq!(volume_of(&json!({ "inputVolumeDb": null, "inputVolumeMul": 0.0 })), Some(-100.0));
        assert_eq!(volume_of(&json!({ "inputVolumeDb": -250.0 })), Some(-100.0));
        assert_eq!(volume_of(&json!({})), None);
    }

    #[test]
    fn the_post_fader_peak_of_the_loudest_channel_is_used() {
        // [magnitude, post-fader peak, pre-fader peak] per channel.
        let v = json!([[0.1, 0.25, 0.9], [0.1, 0.5, 0.95]]);
        assert_eq!(peak_of(&v), 0.5);
        assert_eq!(peak_of(&json!([])), 0.0);
    }

    #[test]
    fn only_inputs_metered_with_a_channel_are_reported() {
        let mut m = Meter::default();
        m.inputs.insert("Window Capture".into(), Input { muted: false, peak: 0.0, metered: false, known: true, volume_db: None });
        m.inputs.insert("Mic".into(), Input { muted: true, peak: 0.0, metered: true, known: true, volume_db: None });
        m.inputs.insert("New".into(), Input { muted: false, peak: 0.0, metered: true, known: false, volume_db: None });
        let names: Vec<String> = m.levels(false).into_iter().map(|l| l.input).collect();
        assert_eq!(names, ["Mic"], "a metered input whose mute state is not known yet waits");
        assert_eq!(channels_of(&json!([[0.0, 0.0, 0.0], [0.0, 0.0, 0.0]])), 2);
        assert_eq!(channels_of(&json!([])), 0);
        assert_eq!(channels_of(&Value::Null), 0);
    }
}
