//! Audio meters, mute state and the health report, against the fake OBS.

mod common;
use common::*;
use sd_obs::{AudioLevel, Cmd, Health, Tuning, Update, connect_with};
use serde_json::{Value, json};
use std::time::{Duration, Instant};

/// One `InputVolumeMeters` event: each input with two channels, `[magnitude, post-fader peak,
/// pre-fader peak]`. The pre-fader peak is set higher so a wrong index would show.
fn meters(inputs: &[(&str, f64)]) -> Value {
    let list: Vec<Value> = inputs.iter().map(|(n, p)| json!({ "inputName": n, "inputLevelsMul": [[p / 4.0, p, 1.0], [p / 8.0, p / 2.0, 1.0]] })).collect();
    json!({ "inputs": list })
}

fn level<'a>(levels: &'a [AudioLevel], name: &str) -> &'a AudioLevel {
    levels.iter().find(|l| l.input == name).unwrap_or_else(|| panic!("no {name} in {levels:?}"))
}

fn audio_of(seen: &[Update]) -> Vec<Vec<AudioLevel>> {
    seen.iter().filter_map(|u| if let Update::Audio(l) = u { Some(l.clone()) } else { None }).collect()
}

/// Everything that arrives in `d`.
async fn collect(obs: &sd_obs::Obs, d: Duration) -> Vec<Update> {
    let end = Instant::now() + d;
    let mut seen = vec![];
    while Instant::now() < end {
        while let Some(u) = obs.try_recv() {
            seen.push(u);
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    seen
}

#[tokio::test(flavor = "multi_thread")]
async fn the_sweep_lists_audio_inputs_only_with_their_mute_state() {
    let fake = Fake::start(None).await;
    fake.w().muted.insert("Music".into());
    let obs = connect_with(fake.config(""), fast());
    let seen = until(&obs, |u| matches!(u, Update::Audio(_))).await;
    let Some(Update::Audio(levels)) = seen.last() else { unreachable!() };
    assert!(levels.is_empty(), "nothing listed before it is seen in the meter stream: {levels:?}");
    // Both appear in the meter stream; a browser source answers GetInputMute but has no channels.
    let mut silent = meters(&[("Venue Mic", 0.0), ("Music", 0.0)]);
    if let Some(list) = silent["inputs"].as_array_mut() {
        list.push(json!({ "inputName": "Browser", "inputLevelsMul": [] }));
    }
    fake.event("InputVolumeMeters", silent.clone());
    tokio::time::sleep(Duration::from_millis(220)).await;
    fake.event("InputVolumeMeters", silent);
    let seen = until(&obs, |u| matches!(u, Update::Audio(l) if !l.is_empty())).await;
    let Some(Update::Audio(levels)) = seen.last() else { unreachable!() };
    let names: Vec<&str> = levels.iter().map(|l| l.input.as_str()).collect();
    assert_eq!(names, ["Music", "Venue Mic"], "ATEM has no audio, the browser source no channel");
    assert!(level(levels, "Music").muted, "the sweep's mute state is kept");
    assert!(!level(levels, "Venue Mic").muted);
    assert_eq!(level(levels, "Venue Mic").peak_db, -100.0, "silent");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_window_reports_the_highest_post_fader_peak() {
    let fake = Fake::start(None).await;
    let obs = connect_with(fake.config(""), fast());
    connected(&obs).await;
    while obs.try_recv().is_some() {}
    fake.event("InputVolumeMeters", meters(&[("Venue Mic", 0.5), ("Music", 0.1)]));
    tokio::time::sleep(Duration::from_millis(50)).await;
    fake.event("InputVolumeMeters", meters(&[("Venue Mic", 0.25), ("Music", 0.05)]));
    tokio::time::sleep(Duration::from_millis(220)).await;
    fake.event("InputVolumeMeters", meters(&[("Venue Mic", 0.1), ("Music", 0.0)]));
    let seen = until(&obs, |u| matches!(u, Update::Audio(_))).await;
    let windows = audio_of(&seen);
    assert_eq!(windows.len(), 1, "one update for the window: {seen:?}");
    let mic = level(&windows[0], "Venue Mic");
    assert!((mic.peak_db - -6.02).abs() < 0.05, "0.5 is -6 dBFS: {mic:?}");
    assert!((level(&windows[0], "Music").peak_db - -20.0).abs() < 0.05);
    // The event that closed the window was counted in it; the next window starts empty.
    fake.event("InputVolumeMeters", meters(&[("Venue Mic", 0.1)]));
    tokio::time::sleep(Duration::from_millis(220)).await;
    fake.event("InputVolumeMeters", meters(&[]));
    let seen = until(&obs, |u| matches!(u, Update::Audio(_))).await;
    let next = audio_of(&seen);
    assert!((level(&next[0], "Venue Mic").peak_db - -20.0).abs() < 0.05, "only the 0.1 event was in it: {next:?}");
    assert_eq!(level(&next[0], "Music").peak_db, -100.0, "an input missing from the events reads silent");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_fast_meter_stream_gives_at_most_five_updates_a_second() {
    let fake = Fake::start(None).await;
    let obs = connect_with(fake.config(""), fast());
    connected(&obs).await;
    while obs.try_recv().is_some() {}
    let start = Instant::now();
    let mut last = start;
    let mut seen = vec![];
    for i in 0..150 {
        fake.event("InputVolumeMeters", meters(&[("Venue Mic", 0.01 * f64::from(i % 50 + 1))]));
        last = Instant::now();
        tokio::time::sleep(Duration::from_millis(8)).await;
        while let Some(u) = obs.try_recv() {
            seen.push(u);
        }
    }
    seen.extend(collect(&obs, Duration::from_millis(100)).await);
    let n = audio_of(&seen).len();
    let elapsed_ms = (last - start).as_millis();
    assert!(n >= 2, "{n} updates in {elapsed_ms} ms");
    // Each window is at least 200 ms long, so n windows need n * 200 ms after the first event.
    assert!(n as u128 <= elapsed_ms / 200, "{n} updates in {elapsed_ms} ms");
    assert!(n as u128 * 1000 / elapsed_ms.max(1) <= 5, "{n} updates in {elapsed_ms} ms");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_mute_change_is_reported_at_once() {
    let fake = Fake::start(None).await;
    let obs = connect_with(fake.config(""), fast());
    connected(&obs).await;
    while obs.try_recv().is_some() {}
    // Seen in the meter stream first (an input never metered is not reported).
    fake.event("InputVolumeMeters", meters(&[("Venue Mic", 0.1)]));
    tokio::time::sleep(Duration::from_millis(50)).await;
    while obs.try_recv().is_some() {}
    fake.event("InputMuteStateChanged", json!({ "inputName": "Venue Mic", "inputUuid": "u", "inputMuted": true }));
    let t = Instant::now();
    let seen = until(&obs, |u| matches!(u, Update::Audio(_))).await;
    assert!(t.elapsed() < Duration::from_millis(150), "not held for the window");
    assert!(level(&audio_of(&seen)[0], "Venue Mic").muted);
    // Panic's own mute (SetInputMute) comes back the same way.
    obs.send(Cmd::MuteVenueMic(false));
    let seen = until(&obs, |u| matches!(u, Update::Audio(l) if l.iter().any(|x| x.input == "Venue Mic" && !x.muted))).await;
    assert!(!audio_of(&seen).is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn meters_switch_off_and_on_with_reidentify_and_stay_off_after_a_reconnect() {
    let fake = Fake::start(None).await;
    let obs = connect_with(fake.config(""), fast());
    connected(&obs).await;
    assert_ne!(fake.w().identifies[0]["eventSubscriptions"].as_u64().unwrap() & (1 << 16), 0);
    obs.send(Cmd::SetAudioMeters(false));
    eventually(&fake, |w| w.reidentifies.len() == 1).await;
    let subs = fake.w().reidentifies[0]["eventSubscriptions"].as_u64().unwrap();
    assert_eq!(subs & (1 << 16), 0);
    assert_ne!(subs & (1 << 3), 0, "mute events stay on");
    while obs.try_recv().is_some() {}
    // A late meter event after the switch is not reported.
    fake.event("InputVolumeMeters", meters(&[("Venue Mic", 0.5)]));
    tokio::time::sleep(Duration::from_millis(250)).await;
    fake.event("InputVolumeMeters", meters(&[("Venue Mic", 0.5)]));
    assert!(audio_of(&collect(&obs, Duration::from_millis(150)).await).is_empty());
    // Sending it again changes nothing.
    obs.send(Cmd::SetAudioMeters(false));
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(fake.w().reidentifies.len(), 1);
    // A reconnect identifies without the meters.
    fake.kill();
    eventually(&fake, |w| w.identifies.len() == 2).await;
    assert_eq!(fake.w().identifies[1]["eventSubscriptions"].as_u64().unwrap() & (1 << 16), 0);
    connected(&obs).await;
    obs.send(Cmd::SetAudioMeters(true));
    eventually(&fake, |w| w.reidentifies.len() == 2).await;
    assert_ne!(fake.w().reidentifies[1]["eventSubscriptions"].as_u64().unwrap() & (1 << 16), 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn health_is_filled_from_the_requests() {
    let fake = Fake::start(None).await;
    fake.w().stream = true;
    fake.w().recording = true;
    fake.w().canvas = (1280, 720);
    let obs = connect_with(fake.config(""), fast());
    let seen = until(&obs, |u| matches!(u, Update::Health(_))).await;
    let Some(Update::Health(h)) = seen.last() else { unreachable!() };
    let want = Health {
        stream_skipped_frames: Some(12),
        stream_total_frames: Some(6000),
        congestion: Some(0.05),
        render_skipped_frames: Some(3),
        render_total_frames: Some(36_000),
        encode_skipped_frames: Some(1),
        encode_total_frames: Some(35_990),
        cpu_percent: Some(12.5),
        disk_free_mb: Some(51_200.0),
        recording: Some(true),
        canvas: Some((1280, 720)),
        output: Some((1920, 1080)),
        fps: Some(60.0),
        stream_destination: Some(true),
        scenes: Some(vec!["Gameplay".into(), "BRB".into()]),
    };
    assert_eq!(*h, want);
    // TestConnection sweeps again; no server set reads as no destination.
    fake.w().stream_service = json!({ "server": "", "key": STREAM_KEY });
    fake.w().stream = false;
    obs.send(Cmd::TestConnection);
    let seen = until(&obs, |u| matches!(u, Update::Health(_))).await;
    let Some(Update::Health(h)) = seen.last() else { unreachable!() };
    assert_eq!(h.stream_destination, Some(false));
    assert_eq!((h.stream_skipped_frames, h.stream_total_frames, h.congestion), (None, None, None), "not live");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_poll_refreshes_the_cheap_parts_and_keeps_the_rest() {
    let fake = Fake::start(None).await;
    let obs = connect_with(fake.config(""), Tuning { poll: Duration::from_millis(150), ..fast() });
    until(&obs, |u| matches!(u, Update::Health(_))).await;
    let sweeps = fake.w().of("GetVideoSettings").len();
    fake.w().recording = true;
    let seen = until(&obs, |u| matches!(u, Update::Health(h) if h.recording == Some(true))).await;
    let Some(Update::Health(h)) = seen.last() else { unreachable!() };
    assert_eq!(h.canvas, Some((1920, 1080)), "kept from the sweep");
    assert_eq!(h.stream_destination, Some(true));
    assert_eq!(fake.w().of("GetVideoSettings").len(), sweeps, "the poll does not ask again");
    assert!(fake.w().of("GetStats").len() >= 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_stream_key_never_appears_in_an_update() {
    let fake = Fake::start(None).await;
    let obs = connect_with(fake.config(""), Tuning { poll: Duration::from_millis(100), ..fast() });
    connected(&obs).await;
    obs.send(Cmd::TestConnection);
    fake.event("InputVolumeMeters", meters(&[("Venue Mic", 0.5)]));
    let mut seen = collect(&obs, Duration::from_millis(400)).await;
    fake.w().stall.insert("GetStreamServiceSettings".into());
    obs.send(Cmd::TestConnection);
    seen.extend(collect(&obs, Duration::from_millis(700)).await);
    assert!(seen.iter().any(|u| matches!(u, Update::Health(h) if h.stream_destination == Some(true))));
    for u in &seen {
        let text = format!("{u:?} {u:#?}");
        assert!(!text.contains(STREAM_KEY) && !text.contains("DoNotLeak"), "{text}");
    }
    assert!(fake.w().of("GetStreamServiceSettings").len() >= 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn set_input_mute_asks_obs_and_the_new_state_comes_back() {
    let fake = Fake::start(None).await;
    let obs = connect_with(fake.config(""), fast());
    connected(&obs).await;
    fake.event("InputVolumeMeters", meters(&[("Music", 0.1)]));
    tokio::time::sleep(Duration::from_millis(50)).await;
    while obs.try_recv().is_some() {}
    obs.send(Cmd::SetInputMute { input: "Music".into(), muted: true });
    let seen = until(&obs, |u| matches!(u, Update::Audio(l) if l.iter().any(|x| x.input == "Music" && x.muted))).await;
    assert!(!audio_of(&seen).is_empty());
    assert_eq!(fake.w().of("SetInputMute"), vec![json!({ "inputName": "Music", "inputMuted": true })]);
    obs.send(Cmd::SetInputMute { input: "Music".into(), muted: false });
    until(&obs, |u| matches!(u, Update::Audio(l) if l.iter().any(|x| x.input == "Music" && !x.muted))).await;
    assert!(!fake.w().muted.contains("Music"));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_failed_mute_is_reported_without_the_input_name() {
    let fake = Fake::start(None).await;
    let obs = connect_with(fake.config(""), fast());
    connected(&obs).await;
    while obs.try_recv().is_some() {}
    // OBS never answers: the request times out.
    fake.w().stall.insert("SetInputMute".into());
    obs.send(Cmd::SetInputMute { input: "Music".into(), muted: true });
    let seen = until(&obs, |u| matches!(u, Update::CmdFailed(_))).await;
    let Some(Update::CmdFailed(why)) = seen.last() else { unreachable!() };
    assert!(why.starts_with("Could not mute an input"), "{why}");
    assert!(!why.contains("Music"), "{why}");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_sweep_reads_each_fader_and_set_input_volume_changes_it() {
    let fake = Fake::start(None).await;
    fake.w().volumes.insert("Music".into(), -12.0);
    let obs = connect_with(fake.config(""), fast());
    connected(&obs).await;
    fake.event("InputVolumeMeters", meters(&[("Music", 0.1), ("Venue Mic", 0.1)]));
    tokio::time::sleep(Duration::from_millis(220)).await;
    fake.event("InputVolumeMeters", meters(&[("Music", 0.1), ("Venue Mic", 0.1)]));
    let seen = until(&obs, |u| matches!(u, Update::Audio(l) if l.len() == 2)).await;
    let Some(Update::Audio(levels)) = seen.last() else { unreachable!() };
    assert_eq!(level(levels, "Music").volume_db, Some(-12.0));
    assert_eq!(level(levels, "Venue Mic").volume_db, Some(0.0));
    assert!(fake.w().of("GetInputVolume").iter().all(|d| d["inputName"] != "ATEM"), "no fader asked of an input without audio");
    while obs.try_recv().is_some() {}
    obs.send(Cmd::SetInputVolume { input: "Music".into(), db: -15 });
    let t = Instant::now();
    until(&obs, |u| matches!(u, Update::Audio(l) if l.iter().any(|x| x.input == "Music" && x.volume_db == Some(-15.0)))).await;
    assert!(t.elapsed() < Duration::from_millis(150), "reported with the event, not held for the window");
    assert_eq!(fake.w().of("SetInputVolume"), vec![json!({ "inputName": "Music", "inputVolumeDb": -15.0 })]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_volume_change_made_in_obs_is_reported() {
    let fake = Fake::start(None).await;
    let obs = connect_with(fake.config(""), fast());
    connected(&obs).await;
    fake.event("InputVolumeMeters", meters(&[("Venue Mic", 0.1)]));
    tokio::time::sleep(Duration::from_millis(50)).await;
    while obs.try_recv().is_some() {}
    fake.event("InputVolumeChanged", json!({ "inputName": "Venue Mic", "inputUuid": "u", "inputVolumeMul": 0.5, "inputVolumeDb": -6.02 }));
    let seen = until(&obs, |u| matches!(u, Update::Audio(_))).await;
    assert_eq!(level(&audio_of(&seen)[0], "Venue Mic").volume_db, Some(-6.02));
    // -inf arrives as null: the multiplier says silence.
    fake.event("InputVolumeChanged", json!({ "inputName": "Venue Mic", "inputUuid": "u", "inputVolumeMul": 0.0, "inputVolumeDb": null }));
    let seen = until(&obs, |u| matches!(u, Update::Audio(_))).await;
    assert_eq!(level(&audio_of(&seen)[0], "Venue Mic").volume_db, Some(-100.0));
}

#[tokio::test(flavor = "multi_thread")]
async fn an_input_new_after_the_sweep_is_reported_with_its_own_mute_state() {
    let fake = Fake::start(None).await;
    let obs = connect_with(fake.config(""), fast());
    connected(&obs).await;
    // Added in OBS after the sweep, already muted.
    {
        let mut w = fake.w();
        w.inputs.push("Room Mic".into());
        w.muted.insert("Room Mic".into());
        w.volumes.insert("Room Mic".into(), -9.0);
    }
    while obs.try_recv().is_some() {}
    let mut first = None;
    for _ in 0..6 {
        fake.event("InputVolumeMeters", meters(&[("Room Mic", 0.1)]));
        tokio::time::sleep(Duration::from_millis(60)).await;
        let seen: Vec<Update> = std::iter::from_fn(|| obs.try_recv()).collect();
        if let Some(l) = audio_of(&seen).into_iter().flatten().find(|l| l.input == "Room Mic") {
            first = Some(l);
            break;
        }
    }
    let first = first.expect("Room Mic reported");
    assert!(first.muted, "never reported as unmuted first: {first:?}");
    assert_eq!(first.volume_db, Some(-9.0));
    assert_eq!(fake.w().of("GetInputMute").iter().filter(|d| d["inputName"] == "Room Mic").count(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn input_mute_and_volume_fail_at_once_while_not_connected() {
    let obs = connect_with(sd_obs::Config { port: 1, ..sd_obs::Config::default() }, fast());
    obs.send(Cmd::SetInputMute { input: "Music".into(), muted: true });
    obs.send(Cmd::SetInputVolume { input: "Music".into(), db: -3 });
    let seen = until(&obs, |u| matches!(u, Update::CmdFailed(_))).await;
    let failed: Vec<&Update> = seen.iter().filter(|u| matches!(u, Update::CmdFailed(_))).collect();
    assert_eq!(failed[0], &Update::CmdFailed("OBS is not connected".into()));
}
