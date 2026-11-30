mod common;
use common::*;
use sd_obs::{Cmd, ReplayAsk, Update, connect_with};
use serde_json::json;
use std::time::Duration;

/// A seek target the crate worked out: `want` ms, less the few real milliseconds between the
/// command arriving and the save being asked for (they count as time since the anchor).
fn near(v: &serde_json::Value, want: u64) -> u64 {
    let got = v.as_u64().unwrap_or_else(|| panic!("not a cursor: {v}"));
    assert!(got <= want && got + 60 >= want, "seek target {got}, expected about {want}");
    got
}

/// The `ReplayWindow` reported, if any.
fn footage(seen: &[Update]) -> Option<u32> {
    seen.iter().find_map(|u| if let Update::ReplayWindow { footage_ms } = u { Some(*footage_ms) } else { None })
}

#[tokio::test(flavor = "multi_thread")]
async fn full_sequence_in_order_at_normal_speed() {
    let fake = Fake::start(None).await;
    let obs = connect_with(fake.config(""), fast());
    connected(&obs).await;
    let before = fake.w().log.len();
    obs.send(Cmd::SaveReplay(ReplayAsk::default()));
    let seen = until(&obs, |u| *u == Update::ReplaySaved).await;
    assert!(!seen.contains(&Update::ReplayFromStart), "{seen:?}");
    let n = seen.len();
    assert_eq!(seen[n - 3..], [Update::ReplayClip("C:\\Videos\\Replay 1.mkv".into()), Update::ReplayWindow { footage_ms: 11_000 }, Update::ReplaySaved]);
    {
        let w = fake.w();
        let tail: Vec<_> = w.log[before..].to_vec();
        let types: Vec<&str> = tail.iter().map(|(t, _)| t.as_str()).collect();
        // SD Replay goes on program before the seek (OBS ignores a seek off program), and the
        // cursor is read back once to confirm it.
        assert_eq!(
            types,
            [
                "SaveReplayBuffer",
                "SetInputSettings",
                "TriggerMediaInputAction",
                "GetMediaInputStatus",
                "SetCurrentProgramScene",
                "SetMediaInputCursor",
                "GetMediaInputStatus"
            ]
        );
        let s = &tail[1].1;
        assert_eq!(s["inputName"], "SD Replay Clip");
        assert_eq!(s["inputSettings"]["local_file"], "C:\\Videos\\Replay 1.mkv");
        assert_eq!(s["inputSettings"]["speed_percent"], 100, "the default speed");
        assert_eq!(tail[2].1["mediaAction"], "OBS_WEBSOCKET_MEDIA_INPUT_ACTION_RESTART");
        assert_eq!(tail[2].1["inputName"], "SD Replay Clip");
        assert_eq!(tail[3].1["inputName"], "SD Replay Clip");
        assert_eq!(tail[4].1["sceneName"], "SD Replay");
        // The Replay key's anchor is the moment it was sent: an 18 s clip saved then starts 14 s
        // before its end, at 4 s.
        assert_eq!(tail[5].1["inputName"], "SD Replay Clip");
        let at = near(&tail[5].1["mediaCursor"], 4000);
        assert_eq!(tail[6].1["inputName"], "SD Replay Clip");
        assert_eq!(w.media_cursor, at, "the fake took the seek");
    }

    // Playback ended: only the replay clip counts, and only while a replay is on.
    fake.event("MediaInputPlaybackEnded", json!({ "inputName": "Music" }));
    fake.event("MediaInputPlaybackEnded", json!({ "inputName": "SD Replay Clip" }));
    fake.event("MediaInputPlaybackEnded", json!({ "inputName": "SD Replay Clip" }));
    let seen = until(&obs, |u| *u == Update::ReplayEnded).await;
    assert_eq!(seen.iter().filter(|u| **u == Update::ReplayEnded).count(), 1);
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(obs.try_recv().is_none());
}

#[tokio::test(flavor = "multi_thread")]
async fn save_timeout_reports_failure_and_leaves_the_scene_alone() {
    let fake = Fake::start(None).await;
    fake.w().saved_path = None; // OBS accepts the request but never reports a file
    let obs = connect_with(fake.config(""), fast());
    connected(&obs).await;
    obs.send(Cmd::SaveReplay(ReplayAsk::default()));
    until(&obs, |u| *u == Update::ReplayFailed("Replay did not save".into())).await;
    assert!(fake.w().of("SetInputSettings").is_empty());
    assert_eq!(fake.w().program, "Gameplay");
    // The next attempt is allowed.
    fake.w().saved_path = Some("C:\\Videos\\Replay 2.mkv".into());
    obs.send(Cmd::SaveReplay(ReplayAsk::default()));
    until(&obs, |u| *u == Update::ReplaySaved).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn stop_replay_stops_the_clip() {
    let fake = Fake::start(None).await;
    let obs = connect_with(fake.config(""), fast());
    connected(&obs).await;
    obs.send(Cmd::StopReplay);
    eventually(&fake, |w| !w.of("TriggerMediaInputAction").is_empty()).await;
    let r = fake.w().of("TriggerMediaInputAction")[0].clone();
    assert_eq!(r["mediaAction"], "OBS_WEBSOCKET_MEDIA_INPUT_ACTION_STOP");
    assert_eq!(r["inputName"], "SD Replay Clip");
}

#[tokio::test(flavor = "multi_thread")]
async fn no_replay_while_panic_is_in_force() {
    let fake = Fake::start(None).await;
    let obs = connect_with(fake.config(""), fast());
    connected(&obs).await;
    obs.send(Cmd::Panic);
    until(&obs, |u| *u == Update::PanicDone).await;
    obs.send(Cmd::SaveReplay(ReplayAsk::default()));
    until(&obs, |u| matches!(u, Update::ReplayFailed(_))).await;
    assert!(fake.w().of("SaveReplayBuffer").is_empty());
    assert_eq!(fake.w().program, "SD Safe");
}

/// The replay's requests from `before` on, as types.
fn tail_types(fake: &Fake, before: usize) -> Vec<String> {
    fake.w().log[before..].iter().map(|(t, _)| t.clone()).collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_clip_shorter_than_the_look_back_plays_from_its_start() {
    let fake = Fake::start(None).await;
    fake.w().media_duration = Some(9_000);
    let obs = connect_with(fake.config(""), fast());
    connected(&obs).await;
    let before = fake.w().log.len();
    obs.send(Cmd::SaveReplay(ReplayAsk::default()));
    let seen = until(&obs, |u| *u == Update::ReplaySaved).await;
    let types = tail_types(&fake, before);
    assert_eq!(types, ["SaveReplayBuffer", "SetInputSettings", "TriggerMediaInputAction", "GetMediaInputStatus", "SetCurrentProgramScene"]);
    assert_eq!(fake.w().program, "SD Replay");
    // 9 s cannot reach back 14 s: played from the start, reported, and the show length timed.
    let n = seen.len();
    assert_eq!(seen[n - 3..], [Update::ReplayFromStart, Update::ReplayWindow { footage_ms: 9_000 }, Update::ReplaySaved], "{seen:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn an_auto_replay_looks_back_from_the_lights() {
    // The lights came 4 s before the app asked; the clip is 30 s.
    let fake = Fake::start(None).await;
    fake.w().media_duration = Some(30_000);
    let obs = connect_with(fake.config(""), fast());
    connected(&obs).await;
    obs.send(Cmd::SaveReplay(ReplayAsk { since_anchor_ms: 4_000, hold: false }));
    let seen = until(&obs, |u| *u == Update::ReplaySaved).await;
    // 30 - (14 + 4) = 12 s, then 11 s of footage.
    near(&fake.w().of("SetMediaInputCursor")[0]["mediaCursor"], 12_000);
    assert_eq!(footage(&seen), Some(11_000));
    assert!(!seen.contains(&Update::ReplayFromStart), "{seen:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_duration_that_is_null_at_first_is_waited_for() {
    let fake = Fake::start(None).await;
    fake.w().media_null_polls = 3; // just after the restart OBS has not opened the file yet
    let obs = connect_with(fake.config(""), fast());
    connected(&obs).await;
    let before = fake.w().log.len();
    obs.send(Cmd::SaveReplay(ReplayAsk::default()));
    until(&obs, |u| *u == Update::ReplaySaved).await;
    let types = tail_types(&fake, before);
    let seek = types.iter().position(|t| t == "SetMediaInputCursor").unwrap();
    let scene = types.iter().position(|t| t == "SetCurrentProgramScene").unwrap();
    assert!(scene < seek, "the scene switch before the seek: {types:?}");
    let polls = types[..scene].iter().filter(|t| *t == "GetMediaInputStatus").count();
    assert_eq!(polls, 4, "four duration polls: {types:?}");
    // The polls take real time, but the anchor is where the save was asked for.
    near(&fake.w().of("SetMediaInputCursor")[0]["mediaCursor"], 4000);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_duration_that_never_arrives_still_plays_from_the_start() {
    let fake = Fake::start(None).await;
    fake.w().media_duration = None;
    let obs = connect_with(fake.config(""), fast());
    connected(&obs).await;
    let start = std::time::Instant::now();
    obs.send(Cmd::SaveReplay(ReplayAsk::default()));
    let seen = until(&obs, |u| *u == Update::ReplaySaved).await;
    let waited = start.elapsed();
    assert!(fake.w().of("SetMediaInputCursor").is_empty());
    assert_eq!(fake.w().program, "SD Replay");
    assert!(fake.w().of("GetMediaInputStatus").len() >= 2, "it polled");
    assert!(waited < Duration::from_millis(2500), "gave up after about a second, took {waited:?}");
    assert_eq!(footage(&seen), None, "no window without a duration: the app times it from the rules");
}

#[tokio::test(flavor = "multi_thread")]
async fn set_replay_show_and_back_change_the_next_replay() {
    let fake = Fake::start(None).await;
    let obs = connect_with(fake.config(""), fast());
    connected(&obs).await;
    obs.send(Cmd::SetReplayShow(5));
    obs.send(Cmd::SaveReplay(ReplayAsk::default()));
    let seen = until(&obs, |u| *u == Update::ReplaySaved).await;
    near(&fake.w().of("SetMediaInputCursor")[0]["mediaCursor"], 4_000);
    assert_eq!(footage(&seen), Some(5_000));
    fake.event("MediaInputPlaybackEnded", json!({ "inputName": "SD Replay Clip" }));
    until(&obs, |u| *u == Update::ReplayEnded).await;
    obs.send(Cmd::SetReplayBack(8));
    obs.send(Cmd::SaveReplay(ReplayAsk::default()));
    until(&obs, |u| *u == Update::ReplaySaved).await;
    near(&fake.w().of("SetMediaInputCursor")[1]["mediaCursor"], 10_000);
    fake.event("MediaInputPlaybackEnded", json!({ "inputName": "SD Replay Clip" }));
    until(&obs, |u| *u == Update::ReplayEnded).await;
    // Further back than the clip: from its start.
    obs.send(Cmd::SetReplayBack(20));
    obs.send(Cmd::SaveReplay(ReplayAsk::default()));
    let seen = until(&obs, |u| *u == Update::ReplaySaved).await;
    assert!(seen.contains(&Update::ReplayFromStart), "{seen:?}");
    assert_eq!(fake.w().of("SetMediaInputCursor").len(), 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_look_back_and_show_length_come_from_the_config() {
    let fake = Fake::start(None).await;
    let cfg = sd_obs::Config { replay_back_s: 10, replay_show_s: 6, ..fake.config("") };
    let obs = connect_with(cfg, fast());
    connected(&obs).await;
    obs.send(Cmd::SaveReplay(ReplayAsk::default()));
    let seen = until(&obs, |u| *u == Update::ReplaySaved).await;
    near(&fake.w().of("SetMediaInputCursor")[0]["mediaCursor"], 8_000);
    assert_eq!(footage(&seen), Some(6_000));
}

/// The `speed_percent` of each replay's `SetInputSettings` so far.
fn speeds(fake: &Fake) -> Vec<serde_json::Value> {
    fake.w().of("SetInputSettings").iter().map(|s| s["inputSettings"]["speed_percent"].clone()).collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn the_speed_comes_from_the_config() {
    let fake = Fake::start(None).await;
    let cfg = sd_obs::Config { replay_speed_pct: 50, ..fake.config("") };
    let obs = connect_with(cfg, fast());
    connected(&obs).await;
    obs.send(Cmd::SaveReplay(ReplayAsk::default()));
    let seen = until(&obs, |u| *u == Update::ReplaySaved).await;
    assert_eq!(speeds(&fake), [json!(50)]);
    assert_eq!(footage(&seen), Some(11_000), "footage, not on-screen time: the app divides by the speed");
}

#[tokio::test(flavor = "multi_thread")]
async fn set_replay_speed_changes_the_next_replay() {
    let fake = Fake::start(None).await;
    let obs = connect_with(fake.config(""), fast());
    connected(&obs).await;
    obs.send(Cmd::SetReplaySpeed(75));
    obs.send(Cmd::SaveReplay(ReplayAsk::default()));
    until(&obs, |u| *u == Update::ReplaySaved).await;
    fake.event("MediaInputPlaybackEnded", json!({ "inputName": "SD Replay Clip" }));
    until(&obs, |u| *u == Update::ReplayEnded).await;
    obs.send(Cmd::SetReplaySpeed(50));
    obs.send(Cmd::SaveReplay(ReplayAsk::default()));
    until(&obs, |u| *u == Update::ReplaySaved).await;
    assert_eq!(speeds(&fake), [json!(75), json!(50)]);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_invalid_speed_plays_at_normal_speed() {
    let fake = Fake::start(None).await;
    let cfg = sd_obs::Config { replay_speed_pct: 33, ..fake.config("") };
    let obs = connect_with(cfg, fast());
    connected(&obs).await;
    obs.send(Cmd::SaveReplay(ReplayAsk::default()));
    until(&obs, |u| *u == Update::ReplaySaved).await;
    fake.event("MediaInputPlaybackEnded", json!({ "inputName": "SD Replay Clip" }));
    until(&obs, |u| *u == Update::ReplayEnded).await;
    obs.send(Cmd::SetReplaySpeed(0));
    obs.send(Cmd::SaveReplay(ReplayAsk::default()));
    until(&obs, |u| *u == Update::ReplaySaved).await;
    assert_eq!(speeds(&fake), [json!(100), json!(100)]);
    assert_eq!(sd_obs::replay_speed(200), 100);
    assert_eq!(sd_obs::replay_speed(75), 75);
}

/// Replays once with the fake set up by `prep` and the app's `ask`; the updates up to
/// `ReplaySaved`, the replay's request types and how long it took.
async fn replay_asked(prep: impl FnOnce(&mut World), ask: ReplayAsk) -> (Fake, Vec<Update>, Vec<String>, Duration) {
    let fake = Fake::start(None).await;
    prep(&mut fake.w());
    let obs = connect_with(fake.config(""), fast());
    connected(&obs).await;
    let before = fake.w().log.len();
    let start = std::time::Instant::now();
    obs.send(Cmd::SaveReplay(ask));
    let seen = until(&obs, |u| *u == Update::ReplaySaved).await;
    let took = start.elapsed();
    let types = tail_types(&fake, before);
    (fake, seen, types, took)
}

async fn replay_with(prep: impl FnOnce(&mut World)) -> (Fake, Vec<Update>, Vec<String>, Duration) {
    replay_asked(prep, ReplayAsk::default()).await
}

#[tokio::test(flavor = "multi_thread")]
async fn a_seek_that_does_not_take_at_first_is_sent_again() {
    // A 30 s clip, so a seek that was not taken (the cursor near 0) is told from one that was.
    let (fake, seen, types, _) = replay_with(|w| {
        w.media_duration = Some(30_000);
        w.seek_ignores = 2;
    })
    .await;
    let after_scene: Vec<&str> = types.iter().skip_while(|t| *t != "SetCurrentProgramScene").skip(1).map(String::as_str).collect();
    assert_eq!(
        after_scene,
        ["SetMediaInputCursor", "GetMediaInputStatus", "SetMediaInputCursor", "GetMediaInputStatus", "SetMediaInputCursor", "GetMediaInputStatus"]
    );
    let seeks = fake.w().of("SetMediaInputCursor");
    let at = near(&seeks[0]["mediaCursor"], 16_000);
    assert!(seeks.iter().all(|s| s["mediaCursor"] == at), "the same target each time");
    assert_eq!(fake.w().media_cursor, at);
    assert!(!seen.contains(&Update::ReplayFromStart), "{seen:?}");
    assert_eq!(footage(&seen), Some(11_000));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_seek_that_never_takes_gives_up_after_four_and_still_plays() {
    let (fake, seen, types, took) = replay_with(|w| {
        w.media_duration = Some(30_000);
        w.seek_ignores = 100;
    })
    .await;
    assert_eq!(fake.w().of("SetMediaInputCursor").len(), 4, "{types:?}");
    assert_eq!(fake.w().media_cursor, 0, "the clip plays from where it is");
    assert_eq!(fake.w().program, "SD Replay");
    let n = seen.len();
    // From 0 to the window's end (about 27 s) would be more than 11 + 5 s: capped.
    assert_eq!(seen[n - 3..], [Update::ReplayFromStart, Update::ReplayWindow { footage_ms: 16_000 }, Update::ReplaySaved], "{seen:?}");
    // Four tries at about 100 ms each, on top of a save the fake answers at once.
    assert!(took < Duration::from_millis(1000), "took {took:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_seek_that_lands_on_an_earlier_keyframe_keeps_the_end_of_the_window() {
    // An auto replay on a 30 s clip asks for about 12 s; keyframes every 9.5 s put it at 9.5 s,
    // 2.5 s early: the replay runs 2.5 s longer and still ends where the window ends.
    let ask = ReplayAsk { since_anchor_ms: 4_000, hold: false };
    let (fake, seen, _, _) = replay_asked(
        |w| {
            w.media_duration = Some(30_000);
            w.keyframe_ms = Some(9_500);
        },
        ask,
    )
    .await;
    assert_eq!(fake.w().of("SetMediaInputCursor").len(), 1, "accepted without a retry");
    assert_eq!(fake.w().media_cursor, 9_500);
    let asked = near(&fake.w().of("SetMediaInputCursor")[0]["mediaCursor"], 12_000);
    assert_eq!(footage(&seen), Some((asked + 11_000 - 9_500) as u32), "to the window's end, about 13.5 s");
    assert!(!seen.contains(&Update::ReplayFromStart), "{seen:?}");
    // Landing about 5.5 s early would be about 16.5 s: capped at 11 + 5 s.
    let (fake, seen, _, _) = replay_asked(
        |w| {
            w.media_duration = Some(30_000);
            w.keyframe_ms = Some(6_500);
        },
        ask,
    )
    .await;
    assert_eq!(fake.w().media_cursor, 6_500);
    assert_eq!(footage(&seen), Some(16_000));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_seek_that_never_answers_stays_within_its_budget() {
    // Each unanswered seek would wait out the 500 ms request timeout; the budget cuts it short.
    let (fake, seen, _, took) = replay_with(|w| {
        w.stall.insert("SetMediaInputCursor".into());
    })
    .await;
    assert_eq!(fake.w().program, "SD Replay");
    assert!(seen.contains(&Update::ReplayFromStart), "{seen:?}");
    let seeks = fake.w().of("SetMediaInputCursor").len();
    assert!((1..=2).contains(&seeks), "about 600 ms in all: the first waits out its timeout; sent {seeks}");
    assert!(took < Duration::from_millis(1100), "took {took:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_held_replay_is_prepared_off_air_and_shown_on_request() {
    let fake = Fake::start(None).await;
    fake.w().media_duration = Some(30_000);
    let obs = connect_with(fake.config(""), fast());
    connected(&obs).await;
    let before = fake.w().log.len();
    obs.send(Cmd::SaveReplay(ReplayAsk { since_anchor_ms: 4_000, hold: true }));
    let seen = until(&obs, |u| *u == Update::ReplayPrepared).await;
    let n = seen.len();
    assert_eq!(seen[n - 2..], [Update::ReplayClip("C:\\Videos\\Replay 1.mkv".into()), Update::ReplayPrepared]);
    // Everything that can be done off air, nothing on air.
    assert_eq!(tail_types(&fake, before), ["SaveReplayBuffer", "SetInputSettings", "TriggerMediaInputAction", "GetMediaInputStatus"]);
    assert_eq!(fake.w().program, "Gameplay");
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(obs.try_recv().is_none(), "it waits for ShowReplay");

    let mid = fake.w().log.len();
    obs.send(Cmd::ShowReplay);
    let seen = until(&obs, |u| *u == Update::ReplayShown).await;
    assert_eq!(tail_types(&fake, mid), ["SetCurrentProgramScene", "SetMediaInputCursor", "GetMediaInputStatus"]);
    assert_eq!(fake.w().program, "SD Replay");
    near(&fake.w().of("SetMediaInputCursor")[0]["mediaCursor"], 12_000);
    assert!(seen.contains(&Update::ProgramScene("SD Replay".into())), "note_program: {seen:?}");
    let n = seen.len();
    assert_eq!(seen[n - 2..], [Update::ReplayWindow { footage_ms: 11_000 }, Update::ReplayShown]);
    assert!(!seen.contains(&Update::ReplaySaved), "the app already put the replay on air in its desk");
    // A second Scene(Replay) from the desk is skipped: SD Replay is already on air.
    let mid = fake.w().log.len();
    obs.send(Cmd::Scene(sd_model::ObsScene::Replay));
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(fake.w().log.len() == mid, "{:?}", tail_types(&fake, mid));
    // It ends as any replay does.
    fake.event("MediaInputPlaybackEnded", json!({ "inputName": "SD Replay Clip" }));
    until(&obs, |u| *u == Update::ReplayEnded).await;
    // Nothing is held any more.
    obs.send(Cmd::ShowReplay);
    until(&obs, |u| *u == Update::ReplayFailed("No replay is ready to show".into())).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_held_replay_that_is_stopped_is_never_shown() {
    let fake = Fake::start(None).await;
    let obs = connect_with(fake.config(""), fast());
    connected(&obs).await;
    obs.send(Cmd::SaveReplay(ReplayAsk { since_anchor_ms: 0, hold: true }));
    until(&obs, |u| *u == Update::ReplayPrepared).await;
    obs.send(Cmd::StopReplay);
    obs.send(Cmd::ShowReplay);
    until(&obs, |u| matches!(u, Update::ReplayFailed(_))).await;
    assert!(fake.w().of("SetCurrentProgramScene").iter().all(|s| s["sceneName"] != "SD Replay"));
    assert_eq!(fake.w().program, "Gameplay");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_held_replay_is_not_shown_over_panic() {
    let fake = Fake::start(None).await;
    let obs = connect_with(fake.config(""), fast());
    connected(&obs).await;
    obs.send(Cmd::SaveReplay(ReplayAsk { since_anchor_ms: 0, hold: true }));
    until(&obs, |u| *u == Update::ReplayPrepared).await;
    obs.send(Cmd::Panic);
    until(&obs, |u| *u == Update::PanicDone).await;
    obs.send(Cmd::ShowReplay);
    until(&obs, |u| matches!(u, Update::ReplayFailed(_))).await;
    assert_eq!(fake.w().program, "SD Safe");
    assert!(fake.w().of("SetMediaInputCursor").is_empty());
}
