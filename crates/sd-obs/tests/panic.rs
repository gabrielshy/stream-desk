mod common;
use common::*;
use sd_model::ObsScene;
use sd_obs::{Cmd, ReplayAsk, Update, connect_with};
use std::time::{Duration, Instant};
use tokio::net::TcpListener;

#[tokio::test(flavor = "multi_thread")]
async fn scene_request_first_then_mute() {
    let fake = Fake::start(None).await;
    let obs = connect_with(fake.config(""), fast());
    connected(&obs).await;
    let before = fake.w().log.len();
    obs.send(Cmd::Panic);
    until(&obs, |u| *u == Update::PanicDone).await;
    let w = fake.w();
    let tail = &w.log[before..];
    assert_eq!(tail.len(), 2, "{tail:?}");
    assert_eq!(tail[0].0, "SetCurrentProgramScene");
    assert_eq!(tail[0].1["sceneName"], "SD Safe");
    assert_eq!(tail[1].0, "SetInputMute");
    assert_eq!(tail[1].1["inputName"], "Venue Mic");
    assert_eq!(tail[1].1["inputMuted"], true);
}

#[tokio::test(flavor = "multi_thread")]
async fn without_a_mic_only_the_scene_is_sent() {
    let fake = Fake::start(None).await;
    let mut cfg = fake.config("");
    cfg.venue_mic = None;
    let obs = connect_with(cfg, fast());
    connected(&obs).await;
    obs.send(Cmd::Panic);
    until(&obs, |u| *u == Update::PanicDone).await;
    assert!(fake.w().of("SetInputMute").is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn failed_scene_still_tries_the_mute_and_reports_failure() {
    let fake = Fake::start(None).await;
    let obs = connect_with(fake.config(""), fast());
    connected(&obs).await;
    fake.w().stall.insert("SetCurrentProgramScene".into());
    obs.send(Cmd::Panic);
    let seen = until(&obs, |u| matches!(u, Update::PanicFailed(_))).await;
    let Some(Update::PanicFailed(why)) = seen.last() else { unreachable!() };
    assert!(why.contains("safe slate"), "{why}");
    let types = fake.w().types();
    let scene = types.iter().rposition(|t| t == "SetCurrentProgramScene").unwrap();
    let mute = types.iter().rposition(|t| t == "SetInputMute").unwrap();
    assert!(scene < mute);
}

#[tokio::test(flavor = "multi_thread")]
async fn disconnected_fails_immediately() {
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = l.local_addr().unwrap().port();
    drop(l);
    let obs = connect_with(sd_obs::Config { port, ..Default::default() }, fast());
    let t = Instant::now();
    obs.send(Cmd::Panic);
    let seen = until(&obs, |u| matches!(u, Update::PanicFailed(_))).await;
    assert!(t.elapsed() < Duration::from_millis(300), "{:?}", t.elapsed());
    assert!(matches!(seen.last(), Some(Update::PanicFailed(m)) if m.contains("not connected")));
}

#[tokio::test(flavor = "multi_thread")]
async fn panic_pressed_while_offline_puts_safe_on_air_at_reconnect() {
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = l.local_addr().unwrap().port();
    drop(l);
    let mut cfg = sd_obs::Config { port, ..Default::default() };
    cfg.venue_mic = None;
    let obs = connect_with(cfg, fast());
    obs.send(Cmd::Panic);
    until(&obs, |u| matches!(u, Update::PanicFailed(_))).await;
    let fake = Fake::start_at(None, port).await;
    until(&obs, |u| matches!(u, Update::Status(sd_obs::Status::Connected { .. }))).await;
    eventually(&fake, |w| w.program == "SD Safe").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn does_not_wait_for_in_flight_requests_or_queued_commands() {
    let fake = Fake::start(None).await;
    let obs = connect_with(fake.config(""), fast());
    connected(&obs).await;
    // A replay waiting on OBS, and requests that OBS never answers.
    fake.w().stall.insert("SaveReplayBuffer".into());
    fake.w().stall.insert("StartStream".into());
    obs.send(Cmd::SaveReplay(ReplayAsk::default()));
    obs.send(Cmd::StartStream);
    obs.send(Cmd::Scene(ObsScene::Live));
    obs.send(Cmd::Scene(ObsScene::Replay));
    let t = Instant::now();
    obs.send(Cmd::Panic);
    until(&obs, |u| *u == Update::PanicDone).await;
    assert!(t.elapsed() < Duration::from_millis(250), "{:?}", t.elapsed());
    assert_eq!(fake.w().program, "SD Safe");
}

#[tokio::test(flavor = "multi_thread")]
async fn commands_queued_before_panic_never_override_it() {
    let fake = Fake::start(None).await;
    let obs = connect_with(fake.config(""), fast());
    connected(&obs).await;
    for _ in 0..20 {
        obs.send(Cmd::Scene(ObsScene::Live));
        obs.send(Cmd::Scene(ObsScene::Replay));
    }
    obs.send(Cmd::Panic);
    until(&obs, |u| *u == Update::PanicDone).await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(fake.w().program, "SD Safe");
    // After the panic, an explicit scene change is the operator's way out.
    obs.send(Cmd::Scene(ObsScene::Live));
    eventually(&fake, |w| w.program == "SD Live").await;
}
