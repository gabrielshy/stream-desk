mod common;
use common::*;
use sd_model::ObsScene;
use sd_obs::{Cmd, Status, Update, connect_with};
use serde_json::json;
use std::time::Duration;
use tokio::net::TcpListener;

const SECRET: &str = "hunter2-do-not-leak";

#[tokio::test(flavor = "multi_thread")]
async fn identifies_without_password_and_reports_health() {
    let fake = Fake::start(None).await;
    let obs = connect_with(fake.config(""), fast());
    let seen = until(&obs, |u| matches!(u, Update::ProgramScene(_))).await;
    assert_eq!(seen[0], Update::Status(Status::Connecting));
    assert!(seen.contains(&Update::Status(Status::Connected { obs_version: "30.2.3".into() })));
    assert!(seen.contains(&Update::Stream { live: false, secs: None }));
    assert!(seen.contains(&Update::ReplayBuffer { enabled: true, running: true }));
    assert!(seen.contains(&Update::Inputs(vec!["ATEM".into(), "Venue Mic".into(), "Music".into()])));
    assert_eq!(seen.last(), Some(&Update::ProgramScene("Gameplay".into())));
    let id = fake.w().identifies[0].clone();
    assert!(id["authentication"].is_null());
    assert_eq!(id["rpcVersion"], 1);
    // Scenes, Inputs, Outputs, MediaInputs, Vendors, and the InputVolumeMeters high-volume bit.
    assert_eq!(id["eventSubscriptions"], (1 << 2) | (1 << 3) | (1 << 6) | (1 << 8) | (1 << 9) | (1 << 16));
}

#[tokio::test(flavor = "multi_thread")]
async fn identifies_with_password_using_the_challenge() {
    let fake = Fake::start(Some(PASSWORD)).await;
    let obs = connect_with(fake.config(PASSWORD), fast());
    connected(&obs).await;
    // The fake compares against a hash computed independently of the crate.
    assert_eq!(fake.w().identifies[0]["authentication"], "1Ct943GAT+6YQUUX47Ia/ncufilbe6+oD6lY+5kaCu4=");
}

#[tokio::test(flavor = "multi_thread")]
async fn wrong_password_is_auth_failed_without_a_reconnect_storm() {
    let fake = Fake::start(Some(PASSWORD)).await;
    let obs = connect_with(fake.config(SECRET), fast());
    let seen = until(&obs, |u| *u == Update::Status(Status::AuthFailed)).await;
    tokio::time::sleep(Duration::from_millis(800)).await; // 16 backoff periods
    assert_eq!(fake.w().connections, 1);
    // TestConnection is the explicit retry.
    obs.send(Cmd::TestConnection);
    eventually(&fake, |w| w.connections == 2).await;
    assert!(!format!("{seen:?}").contains(SECRET));
}

#[tokio::test(flavor = "multi_thread")]
async fn password_required_but_none_given_is_auth_failed() {
    let fake = Fake::start(Some(PASSWORD)).await;
    let obs = connect_with(fake.config(""), fast());
    until(&obs, |u| *u == Update::Status(Status::AuthFailed)).await;
    assert!(fake.w().identifies.is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn nothing_listening_is_unreachable() {
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = l.local_addr().unwrap().port();
    drop(l);
    let cfg = sd_obs::Config { port, ..Default::default() };
    let obs = connect_with(cfg, fast());
    let seen = until(&obs, |u| *u == Update::Status(Status::Unreachable)).await;
    assert_eq!(seen[0], Update::Status(Status::Connecting));
}

#[tokio::test(flavor = "multi_thread")]
async fn disabled_replay_buffer_is_reported_and_not_started() {
    let fake = Fake::start(None).await;
    fake.w().replay_enabled = false;
    let obs = connect_with(fake.config(""), fast());
    let seen = until(&obs, |u| matches!(u, Update::ProgramScene(_))).await;
    assert!(seen.contains(&Update::ReplayBuffer { enabled: false, running: false }));
    assert!(!fake.w().types().contains(&"StartReplayBuffer".to_string()));
}

#[tokio::test(flavor = "multi_thread")]
async fn stopped_replay_buffer_is_started() {
    let fake = Fake::start(None).await;
    fake.w().replay_running = false;
    let obs = connect_with(fake.config(""), fast());
    let seen = until(&obs, |u| matches!(u, Update::ProgramScene(_))).await;
    assert!(seen.contains(&Update::ReplayBuffer { enabled: true, running: true }));
    assert_eq!(fake.w().of("StartReplayBuffer").len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn reconnects_and_restores_the_last_scene() {
    let fake = Fake::start(None).await;
    let obs = connect_with(fake.config(""), fast());
    connected(&obs).await;
    obs.send(Cmd::Scene(ObsScene::Live));
    eventually(&fake, |w| w.program == "SD Live").await;
    fake.w().program = "Gameplay".into(); // OBS came back on its own scene
    fake.kill();
    until(&obs, |u| *u == Update::Status(Status::Reconnecting)).await;
    until(&obs, |u| matches!(u, Update::Status(Status::Connected { .. }))).await;
    eventually(&fake, |w| w.program == "SD Live").await;
    assert_eq!(fake.w().connections, 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn reconnect_during_panic_restores_safe() {
    let fake = Fake::start(None).await;
    let obs = connect_with(fake.config(""), fast());
    connected(&obs).await;
    obs.send(Cmd::Scene(ObsScene::Live));
    obs.send(Cmd::Panic);
    until(&obs, |u| *u == Update::PanicDone).await;
    fake.w().program = "Gameplay".into();
    fake.kill();
    until(&obs, |u| matches!(u, Update::Status(Status::Connected { .. }))).await;
    eventually(&fake, |w| w.program == "SD Safe").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn stream_start_and_stop() {
    let fake = Fake::start(None).await;
    let obs = connect_with(fake.config(""), fast());
    connected(&obs).await;
    obs.send(Cmd::StartStream);
    until(&obs, |u| *u == Update::Stream { live: true, secs: Some(0) }).await;
    obs.send(Cmd::StopStream);
    until(&obs, |u| *u == Update::Stream { live: false, secs: None }).await;
    let w = fake.w();
    assert_eq!(w.of("StartStream").len() + w.of("StopStream").len(), 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn already_live_reports_elapsed_seconds() {
    let fake = Fake::start(None).await;
    fake.w().stream = true;
    let obs = connect_with(fake.config(""), fast());
    until(&obs, |u| *u == Update::Stream { live: true, secs: Some(12) }).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn screenshot_of_the_program_scene() {
    let fake = Fake::start(None).await;
    let obs = connect_with(fake.config(""), fast());
    connected(&obs).await;
    obs.send(Cmd::Screenshot { width: 640 });
    until(&obs, |u| *u == Update::Screenshot(vec![0xFF, 0xD8, 1, 2, 3])).await;
    let req = fake.w().of("GetSourceScreenshot")[0].clone();
    assert_eq!(req["sourceName"], "Gameplay");
    assert_eq!(req["imageWidth"], 640);
    assert_eq!(req["imageFormat"], json!("jpg"));
}

#[tokio::test(flavor = "multi_thread")]
async fn password_never_appears_in_debug_output() {
    let cfg = sd_obs::Config { password: SECRET.into(), ..Default::default() };
    assert!(!format!("{cfg:?}").contains(SECRET));
    assert!(!format!("{:?}", cfg.password).contains(SECRET));
    assert!(!format!("{cfg:#?}").contains(SECRET));
}
