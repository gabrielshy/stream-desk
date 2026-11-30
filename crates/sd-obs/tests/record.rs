//! Local recording: start, stop, the record state and chapter markers.
mod common;
use std::time::Duration;

use common::*;
use sd_obs::{Cmd, Update, connect_with};

fn failures(seen: &[Update]) -> Vec<String> {
    seen.iter().filter_map(|u| if let Update::CmdFailed(w) = u { Some(w.clone()) } else { None }).collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn start_and_stop_report_the_record_state_and_the_file() {
    let fake = Fake::start(None).await;
    let obs = connect_with(fake.config(""), fast());
    let seen = until(&obs, |u| matches!(u, Update::ProgramScene(_))).await;
    assert!(seen.contains(&Update::Record { active: false, path: None }), "the sweep reports it: {seen:?}");

    obs.send(Cmd::StartRecord);
    until(&obs, |u| *u == Update::Record { active: true, path: None }).await;
    assert!(fake.w().recording);
    // Already recording is no error.
    obs.send(Cmd::StartRecord);
    obs.send(Cmd::StopRecord);
    let seen = until(&obs, |u| matches!(u, Update::Record { active: false, .. })).await;
    assert_eq!(seen.last(), Some(&Update::Record { active: false, path: Some("C:\\Videos\\2026-11-21 10-00-00.mp4".into()) }));
    assert!(failures(&seen).is_empty(), "{seen:?}");
    assert_eq!(fake.w().of("StartRecord").len(), 2);
    // Not recording is no error either.
    obs.send(Cmd::StopRecord);
    obs.send(Cmd::TestConnection);
    let seen = until(&obs, |u| matches!(u, Update::ProgramScene(_))).await;
    assert!(failures(&seen).is_empty(), "{seen:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_recording_started_in_obs_is_seen_from_its_event() {
    let fake = Fake::start(None).await;
    let obs = connect_with(fake.config(""), fast());
    connected(&obs).await;
    fake.w().recording = true;
    fake.event("RecordStateChanged", serde_json::json!({ "outputActive": true, "outputState": "OBS_WEBSOCKET_OUTPUT_STARTED", "outputPath": null }));
    until(&obs, |u| *u == Update::Record { active: true, path: None }).await;
    obs.send(Cmd::RecordChapter("Ana Diaz - Squat 1 - 140 kg".into()));
    eventually(&fake, |w| !w.of("CreateRecordChapter").is_empty()).await;
    assert_eq!(fake.w().of("CreateRecordChapter")[0]["chapterName"], "Ana Diaz - Squat 1 - 140 kg");
}

#[tokio::test(flavor = "multi_thread")]
async fn chapters_are_skipped_while_not_recording() {
    let fake = Fake::start(None).await;
    let obs = connect_with(fake.config(""), fast());
    connected(&obs).await;
    obs.send(Cmd::RecordChapter("Nobody - Squat 1 - 100 kg".into()));
    obs.send(Cmd::TestConnection);
    let seen = until(&obs, |u| matches!(u, Update::ProgramScene(_))).await;
    assert!(fake.w().of("CreateRecordChapter").is_empty(), "nothing sent");
    assert!(failures(&seen).is_empty(), "{seen:?}");

    // Offline: quiet as well.
    let obs = connect_with(sd_obs::Config { port: 1, ..sd_obs::Config::default() }, fast());
    obs.send(Cmd::RecordChapter("x".into()));
    obs.send(Cmd::StartRecord);
    let seen = until(&obs, |u| matches!(u, Update::CmdFailed(_))).await;
    assert_eq!(failures(&seen), ["OBS is not connected"], "only the start fails: {seen:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_format_without_chapters_is_reported_once() {
    let fake = Fake::start(None).await;
    fake.w().chapters_ok = false;
    let obs = connect_with(fake.config(""), fast());
    connected(&obs).await;
    obs.send(Cmd::StartRecord);
    until(&obs, |u| *u == Update::Record { active: true, path: None }).await;
    for i in 1..=3 {
        obs.send(Cmd::RecordChapter(format!("Lifter {i} - Squat 1 - 100 kg")));
    }
    eventually(&fake, |w| w.of("CreateRecordChapter").len() == 3).await;
    obs.send(Cmd::TestConnection);
    let seen = until(&obs, |u| matches!(u, Update::ProgramScene(_))).await;
    let f = failures(&seen);
    assert_eq!(f.len(), 1, "{seen:?}");
    assert!(f[0].contains("Hybrid MP4"), "{f:?}");
    tokio::time::sleep(Duration::from_millis(50)).await;
    while let Some(u) = obs.try_recv() {
        assert!(!matches!(u, Update::CmdFailed(_)), "{u:?}");
    }
}
