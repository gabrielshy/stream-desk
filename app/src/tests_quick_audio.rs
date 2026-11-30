//! The Controls dock's Audio section (`audio.rs` quick audio, `ui/controls.rs`): Mute stream
//! remembers and restores exactly the inputs it muted, new inputs and hand unmutes while it is
//! on, the audio check while the stream is muted, Panic and Mute stream not undoing each other,
//! the per-input Mute toggle and fader nudge, nothing sent without OBS, the hotkey, and the
//! dock at 1440x900 and 1280x720. All on a recording sink: nothing reaches a real OBS.

use rune::Runtime;
use sd_core::Event;
use sd_model::{Command, Link};
use sd_obs::{AudioLevel, Cmd, Status, Update};

use crate::audio::{self, AudioState};
use crate::dispatch::dispatch;
use crate::hotkeys::{self, Action, Group, Hk};
use crate::obs::{self, Sink, handle_update};
use crate::state::App;

const MIC: &str = "Mic/Aux";
const DESKTOP: &str = "Desktop Audio";
const OVERLAY: &str = "SD Overlay";
const CLIP: &str = "SD Replay Clip";

fn app() -> App {
    let mut a = App::fixture();
    obs::begin(&mut a, Sink::recorder(), "127.0.0.1:4455".into());
    handle_update(&mut a, Update::Status(Status::Connected { obs_version: "33.0.2".into() }), 0.0);
    a
}

/// One report at `t`: (input, muted), every input at a speaking level and a -6 dB fader.
fn at(a: &mut App, t: f64, l: &[(&str, bool)]) {
    let levels = l.iter().map(|(n, m)| AudioLevel { input: (*n).into(), peak_db: if *m { -100.0 } else { -14.0 }, muted: *m, volume_db: Some(-6.0) }).collect();
    handle_update(a, Update::Audio(levels), t);
}

fn sent(a: &App) -> Vec<Cmd> {
    a.out.real.as_ref().expect("a session").sink.sent().iter().filter(|c| !matches!(c, Cmd::Screenshot { .. })).cloned().collect()
}

fn mutes(a: &App, muted: bool) -> Vec<String> {
    let mut v: Vec<String> = sent(a)
        .into_iter()
        .filter_map(|c| match c {
            Cmd::SetInputMute { input, muted: m } if m == muted => Some(input),
            _ => None,
        })
        .collect();
    v.sort();
    v
}

fn clear_sent(a: &mut App) {
    if let Some(r) = &mut a.out.real
        && let Sink::Record { sent, .. } = &mut r.sink
    {
        sent.clear();
    }
}

fn lines(a: &App, text: &str) -> usize {
    a.engine.desk.log.iter().filter(|l| l.text.contains(text)).count()
}

fn panic_and_back(a: &mut App, t: f64) {
    dispatch(a, Event::Command(Command::Panic), t);
}

fn end_panic(a: &mut App, t: f64) {
    dispatch(a, Event::Command(Command::ReturnToLive), t);
    dispatch(a, Event::Command(Command::ConfirmReturn), t);
    assert!(!a.engine.desk.panic.is_on());
}

#[test]
fn mute_stream_mutes_every_unmuted_input_and_off_unmutes_exactly_those() {
    let mut a = app();
    at(&mut a, 0.0, &[(DESKTOP, false), (MIC, false), (OVERLAY, false), (CLIP, true)]);
    audio::set_stream_mute(&mut a, true, 0.1);
    // SD sources too; the clip was muted already and is left alone.
    assert_eq!(mutes(&a, true), [DESKTOP, MIC, OVERLAY]);
    assert!(a.audio.levels.iter().all(|l| l.muted), "shown muted at once");
    assert_eq!(lines(&a, "Stream muted: 3 inputs muted in OBS."), 1);
    at(&mut a, 0.3, &[(DESKTOP, true), (MIC, true), (OVERLAY, true), (CLIP, true)]);
    assert_eq!(audio::state(&a), AudioState::StreamMuted);
    assert_eq!(audio::state(&a).words(), "Stream muted");
    assert_eq!(audio::state(&a).link(), Link::Warn, "amber, not the red Muted");
    clear_sent(&mut a);
    audio::set_stream_mute(&mut a, false, 1.0);
    assert_eq!(mutes(&a, false), [DESKTOP, MIC, OVERLAY]);
    assert!(mutes(&a, true).is_empty());
    assert!(!sent(&a).iter().any(|c| matches!(c, Cmd::SetInputMute { input, .. } if input == CLIP)), "the clip stays muted");
    assert_eq!(lines(&a, "Stream unmuted: 3 inputs unmuted in OBS."), 1);
    at(&mut a, 1.2, &[(DESKTOP, false), (MIC, false), (OVERLAY, false), (CLIP, true)]);
    assert_eq!(audio::state(&a), AudioState::Good);
}

#[test]
fn an_input_muted_before_stays_muted_after_mute_stream() {
    let mut a = app();
    at(&mut a, 0.0, &[(DESKTOP, false), (MIC, false)]);
    at(&mut a, 0.25, &[(DESKTOP, true), (MIC, false)]);
    audio::set_stream_mute(&mut a, true, 0.5);
    assert_eq!(mutes(&a, true), [MIC]);
    at(&mut a, 0.75, &[(DESKTOP, true), (MIC, true)]);
    audio::set_stream_mute(&mut a, false, 1.0);
    assert_eq!(mutes(&a, false), [MIC]);
}

#[test]
fn while_on_a_new_input_is_muted_and_a_hand_unmute_in_obs_is_respected() {
    let mut a = app();
    at(&mut a, 0.0, &[(DESKTOP, false), (MIC, false)]);
    audio::set_stream_mute(&mut a, true, 0.1);
    at(&mut a, 0.3, &[(DESKTOP, true), (MIC, true)]);
    clear_sent(&mut a);
    // A new input appears unmuted: muted and remembered.
    at(&mut a, 0.5, &[(DESKTOP, true), (MIC, true), ("Room Mic", false)]);
    assert_eq!(mutes(&a, true), ["Room Mic"]);
    assert!(a.audio.quick.by_stream.contains("Room Mic"));
    // A report from before OBS took the mute does not count as a hand unmute.
    at(&mut a, 0.6, &[(DESKTOP, true), (MIC, true), ("Room Mic", false)]);
    assert!(a.audio.quick.by_stream.contains("Room Mic"));
    assert_eq!(mutes(&a, true), ["Room Mic"], "asked once");
    at(&mut a, 0.8, &[(DESKTOP, true), (MIC, true), ("Room Mic", true)]);
    // Desktop Audio unmuted by hand in OBS: left unmuted and forgotten.
    clear_sent(&mut a);
    at(&mut a, 1.0, &[(DESKTOP, false), (MIC, true), ("Room Mic", true)]);
    assert!(sent(&a).is_empty(), "not muted again: {:?}", sent(&a));
    assert!(!a.audio.quick.by_stream.contains(DESKTOP));
    audio::set_stream_mute(&mut a, false, 2.0);
    assert_eq!(mutes(&a, false), [MIC, "Room Mic"]);
}

#[test]
fn no_silent_quiet_or_muted_alarm_while_the_stream_is_muted_on_purpose() {
    let mut a = app();
    at(&mut a, 0.0, &[(DESKTOP, false), (MIC, false)]);
    audio::set_stream_mute(&mut a, true, 0.1);
    let mut t = 0.25;
    while t <= 45.0 {
        at(&mut a, t, &[(DESKTOP, true), (MIC, true)]);
        t += 0.25;
    }
    assert_eq!(audio::state(&a), AudioState::StreamMuted);
    for alarm in ["Audio silent", "Audio quiet", "Audio muted in OBS"] {
        assert_eq!(lines(&a, alarm), 0, "{alarm}");
    }
    assert!(audio::muted_inputs(&a).is_empty());
    // The ready check says it in plain words, amber.
    assert!(crate::ready::checks(&a).iter().any(|l| l.text.contains("The stream is muted") && l.level == crate::ready::Level::Warn));
}

#[test]
fn ending_panic_while_mute_stream_is_on_leaves_everything_muted() {
    // Mute stream first, then Panic.
    let mut a = app();
    at(&mut a, 0.0, &[(DESKTOP, false), (MIC, false)]);
    audio::set_stream_mute(&mut a, true, 0.1);
    at(&mut a, 0.3, &[(DESKTOP, true), (MIC, true)]);
    panic_and_back(&mut a, 1.0);
    clear_sent(&mut a);
    end_panic(&mut a, 2.0);
    assert!(!sent(&a).contains(&Cmd::MuteVenueMic(false)), "{:?}", sent(&a));
    assert!(mutes(&a, false).is_empty());
    assert_eq!(lines(&a, "The venue mic stays muted: Mute stream is on."), 1);
    audio::set_stream_mute(&mut a, false, 3.0);
    assert_eq!(mutes(&a, false), [DESKTOP, MIC], "Mute stream unmutes the mic now");

    // Panic first (it mutes the mic), then Mute stream: the mic is Mute stream's once Panic ends.
    let mut a = app();
    at(&mut a, 0.0, &[(DESKTOP, false), (MIC, false)]);
    panic_and_back(&mut a, 0.5);
    at(&mut a, 0.75, &[(DESKTOP, false), (MIC, true)]);
    audio::set_stream_mute(&mut a, true, 1.0);
    assert_eq!(mutes(&a, true), [DESKTOP], "the mic was muted already");
    at(&mut a, 1.25, &[(DESKTOP, true), (MIC, true)]);
    clear_sent(&mut a);
    end_panic(&mut a, 2.0);
    assert!(!sent(&a).contains(&Cmd::MuteVenueMic(false)));
    audio::set_stream_mute(&mut a, false, 3.0);
    assert_eq!(mutes(&a, false), [DESKTOP, MIC]);
}

#[test]
fn mute_stream_off_during_panic_leaves_the_venue_mic_muted_for_panic() {
    let mut a = app();
    at(&mut a, 0.0, &[(DESKTOP, false), (MIC, false)]);
    audio::set_stream_mute(&mut a, true, 0.1);
    at(&mut a, 0.3, &[(DESKTOP, true), (MIC, true)]);
    panic_and_back(&mut a, 1.0);
    clear_sent(&mut a);
    audio::set_stream_mute(&mut a, false, 2.0);
    assert_eq!(mutes(&a, false), [DESKTOP], "not the venue mic");
    assert_eq!(lines(&a, "The venue mic stays muted for Panic."), 1);
    at(&mut a, 2.25, &[(DESKTOP, false), (MIC, true)]);
    assert_eq!(audio::state(&a), AudioState::MutedForPanic);
    // Panic ends as it always did: the mic is unmuted.
    clear_sent(&mut a);
    end_panic(&mut a, 3.0);
    assert!(sent(&a).contains(&Cmd::MuteVenueMic(false)));
}

#[test]
fn a_hand_mute_is_independent_of_mute_stream_and_panic() {
    let mut a = app();
    at(&mut a, 0.0, &[(DESKTOP, false), (MIC, false)]);
    audio::toggle_input_mute(&mut a, MIC, 0.1);
    assert_eq!(mutes(&a, true), [MIC]);
    at(&mut a, 0.3, &[(DESKTOP, false), (MIC, true)]);
    assert!(a.audio.quick.by_hand.contains(MIC));
    // Mute stream on and off: the mic is not Mute stream's, so it stays muted.
    audio::set_stream_mute(&mut a, true, 0.5);
    at(&mut a, 0.75, &[(DESKTOP, true), (MIC, true)]);
    audio::set_stream_mute(&mut a, false, 1.0);
    assert_eq!(mutes(&a, false), [DESKTOP]);
    at(&mut a, 1.25, &[(DESKTOP, false), (MIC, true)]);
    // Panic and back: the mic muted by hand stays muted.
    panic_and_back(&mut a, 2.0);
    clear_sent(&mut a);
    end_panic(&mut a, 3.0);
    assert!(!sent(&a).contains(&Cmd::MuteVenueMic(false)));
    assert_eq!(lines(&a, "The venue mic stays muted: it was muted by hand."), 1);
    // Its own toggle unmutes it.
    audio::toggle_input_mute(&mut a, MIC, 4.0);
    assert_eq!(mutes(&a, false), [MIC]);
    assert!(!a.audio.quick.by_hand.contains(MIC));
}

#[test]
fn unmuting_a_remembered_input_by_its_toggle_takes_it_out_of_mute_stream() {
    let mut a = app();
    at(&mut a, 0.0, &[(DESKTOP, false), (MIC, false)]);
    audio::set_stream_mute(&mut a, true, 0.1);
    at(&mut a, 0.3, &[(DESKTOP, true), (MIC, true)]);
    audio::toggle_input_mute(&mut a, DESKTOP, 0.5);
    assert!(!a.audio.quick.by_stream.contains(DESKTOP));
    clear_sent(&mut a);
    at(&mut a, 0.75, &[(DESKTOP, false), (MIC, true)]);
    assert!(sent(&a).is_empty(), "not muted again");
}

#[test]
fn the_fader_nudges_3_db_within_minus_60_to_0() {
    assert_eq!(audio::nudged(-12.0, 3), Some(-9));
    assert_eq!(audio::nudged(-12.0, -3), Some(-15));
    assert_eq!(audio::nudged(-1.0, 3), Some(0));
    assert_eq!(audio::nudged(0.0, 3), None);
    assert_eq!(audio::nudged(6.0, 3), None, "above 0 dB it only comes down");
    assert_eq!(audio::nudged(6.0, -3), Some(0));
    assert_eq!(audio::nudged(-59.0, -3), Some(-60));
    assert_eq!(audio::nudged(-60.0, -3), None);
    assert_eq!(audio::nudged(-100.0, -3), None, "-inf never jumps up on minus");
    assert_eq!(audio::nudged(-100.0, 3), Some(-60));
    let mut a = app();
    at(&mut a, 0.0, &[(MIC, false)]);
    audio::nudge_volume(&mut a, MIC, 1, 0.1);
    audio::nudge_volume(&mut a, MIC, 1, 0.2);
    assert_eq!(sent(&a), [Cmd::SetInputVolume { input: MIC.into(), db: -3 }, Cmd::SetInputVolume { input: MIC.into(), db: 0 }]);
    // A report from before OBS took it does not undo the readout; OBS's own change shows.
    at(&mut a, 0.3, &[(MIC, false)]);
    assert_eq!(a.audio.levels[0].volume_db, Some(0.0));
    let l = vec![AudioLevel { input: MIC.into(), peak_db: -14.0, muted: false, volume_db: Some(0.0) }];
    handle_update(&mut a, Update::Audio(l), 0.4);
    let l = vec![AudioLevel { input: MIC.into(), peak_db: -14.0, muted: false, volume_db: Some(-20.0) }];
    handle_update(&mut a, Update::Audio(l), 0.5);
    assert_eq!(a.audio.levels[0].volume_db, Some(-20.0), "a change made in OBS");
}

#[test]
fn nothing_is_sent_while_obs_is_not_connected() {
    // No session at all.
    let mut a = App::fixture();
    audio::set_stream_mute(&mut a, true, 0.0);
    assert!(!a.audio.quick.stream);
    // A session that lost OBS.
    let mut a = app();
    at(&mut a, 0.0, &[(DESKTOP, false), (MIC, false)]);
    handle_update(&mut a, Update::Status(Status::Reconnecting), 0.5);
    clear_sent(&mut a);
    audio::set_stream_mute(&mut a, true, 1.0);
    audio::toggle_input_mute(&mut a, MIC, 1.0);
    audio::nudge_volume(&mut a, MIC, 1, 1.0);
    assert!(sent(&a).is_empty(), "{:?}", sent(&a));
    assert!(!a.audio.quick.stream);
    hotkeys::fire(&mut a, Action::MuteStream, 1.0);
    assert!(sent(&a).is_empty());
    assert_eq!(lines(&a, "Mute stream needs OBS to be connected."), 1);
}

#[test]
fn mute_stream_is_a_hotkey_action_without_a_default_key() {
    assert!(Action::ALL.contains(&Action::MuteStream));
    assert_eq!(Action::MuteStream.group(), Group::Controls);
    assert_eq!(Action::MuteStream.name(), "Mute stream (toggle)");
    let mut a = app();
    assert_eq!(a.hotkeys.bindings.get(Action::MuteStream), None);
    // Kept in the settings map like every action, and bound from it.
    let map = std::collections::BTreeMap::from([("mute-stream".to_string(), "M".to_string())]);
    a.hotkeys.bindings = hotkeys::Bindings::from_map(&map);
    assert_eq!(a.hotkeys.bindings.get(Action::MuteStream), Hk::parse("M"));
    assert_eq!(a.hotkeys.bindings.to_map().get("mute-stream").map(String::as_str), Some("M"), "saved like every action");
    at(&mut a, 0.0, &[(DESKTOP, false), (MIC, false)]);
    hotkeys::fire(&mut a, Action::MuteStream, 0.1);
    assert!(a.audio.quick.stream);
    assert_eq!(mutes(&a, true), [DESKTOP, MIC]);
    at(&mut a, 0.3, &[(DESKTOP, true), (MIC, true)]);
    hotkeys::fire(&mut a, Action::MuteStream, 0.5);
    assert!(!a.audio.quick.stream);
    assert_eq!(mutes(&a, false), [DESKTOP, MIC]);
}

/// The Live desk in a window of `size`, in a scene's state.
fn desk_at(scene: &str, size: (f32, f32)) -> Runtime<App> {
    let mut app = App::start();
    let scene = crate::scenes::SCENES.iter().find(|(n, _)| *n == scene).expect("the scene");
    (scene.1)(&mut app);
    let mut rt = Runtime::new(app, crate::ui::view, size, rune::Env { system_dark: true, scale: 1.0 });
    rt.frame(0.0);
    rt.frame(1.0 / 60.0);
    rt
}

#[test]
fn the_audio_section_sits_in_the_controls_scroll_and_panic_stays_in_view() {
    for size in [(1440.0, 900.0), (1280.0, 720.0)] {
        for scene in ["audio-good", "audio-stream-muted", "audio-hand-muted", "audio-many", "audio-not-connected"] {
            let rt = desk_at(scene, size);
            let el = |k: &str| rt.elements().into_iter().find(|e| e.key.as_deref() == Some(k)).unwrap_or_else(|| panic!("{scene} {size:?}: no {k}"));
            let (scroll, audio, mute) = (el("controls-scroll"), el("audio"), el("mute-stream"));
            let well = el("panic-well");
            let shown = |e: &rune::ElementInfo| (e.visible[3] - e.rect[3]).abs() < 0.5 && (e.visible[2] - e.rect[2]).abs() < 0.5;
            assert!(shown(&well), "{scene} {size:?}: Panic is pinned and whole");
            assert!(audio.rect[1] >= scroll.rect[1] - 0.5, "{scene} {size:?}: inside the scroll");
            // Every row fits the dock's width.
            if scene != "audio-not-connected" {
                let row = el("audio-row-0");
                assert!(row.rect[0] + row.rect[2] <= audio.rect[0] + audio.rect[2] + 0.5, "{scene} {size:?}: {row:?}");
            }
            eprintln!(
                "{scene} {size:?}: scroll viewport {:.1}, audio section top {:.1} h {:.1}, Mute stream visible {}, compact {}",
                scroll.rect[3],
                audio.rect[1] - scroll.rect[1],
                audio.rect[3],
                shown(&mute),
                scroll.rect[3] < crate::ui::controls::CONTROLS_FULL_H
            );
            if size.1 >= 900.0 {
                assert!(shown(&mute), "{scene} {size:?}: Mute stream in view without scrolling");
            }
        }
    }
}
