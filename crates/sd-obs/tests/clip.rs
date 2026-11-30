//! `Cmd::SaveClip`: a clean clip without anything on air changing, shared with a replay asked for
//! at the same moment, never from the built-in buffer.
mod common;
use common::*;
use sd_obs::{CleanReplay, Cmd, Obs, ReplayAsk, Update, connect_with};
use serde_json::Value;

fn vendor_saves(fake: &Fake) -> usize {
    fake.w().of("CallVendorRequest").iter().filter(|d| d["requestType"] == "replay_buffer_save").count()
}

/// A session with the plugin installed and setup done (the clean recorder ready).
async fn ready(fake: &Fake) -> Obs {
    fake.w().plugin = true;
    let obs = connect_with(fake.config(""), fast());
    until(&obs, |u| matches!(u, Update::ProgramScene(_))).await;
    obs.send(Cmd::SetupScenes);
    let seen = until(&obs, |u| matches!(u, Update::SetupDone(_) | Update::SetupFailed(_))).await;
    assert!(seen.contains(&Update::CleanReplay(CleanReplay::Ready)), "{seen:?}");
    obs
}

fn since(fake: &Fake, before: usize) -> Vec<(String, Value)> {
    fake.w().log[before..].to_vec()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_clip_saves_the_clean_buffer_and_touches_nothing_on_air() {
    let fake = Fake::start(None).await;
    let obs = ready(&fake).await;
    let program = fake.w().program.clone();
    let before = fake.w().log.len();
    obs.send(Cmd::SaveClip);
    let seen = until(&obs, |u| matches!(u, Update::ClipSaved(_) | Update::ClipFailed(_))).await;
    assert_eq!(seen.last(), Some(&Update::ClipSaved("C:\\Videos\\SD clean 1.mkv".into())));
    let tail = since(&fake, before);
    let types: Vec<&str> = tail.iter().map(|(t, _)| t.as_str()).collect();
    assert_eq!(types, ["CallVendorRequest"], "only the plugin's save: no scene, no replay source");
    assert_eq!(tail[0].1["requestType"], "replay_buffer_save");
    assert_eq!(fake.w().program, program);
    assert!(!seen.iter().any(|u| matches!(u, Update::ReplayClip(_) | Update::ReplaySaved | Update::ProgramScene(_))), "{seen:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_replay_and_a_clip_at_the_same_moment_save_once() {
    let fake = Fake::start(None).await;
    let obs = ready(&fake).await;
    let saves = vendor_saves(&fake);
    obs.send(Cmd::SaveReplay(ReplayAsk::default()));
    obs.send(Cmd::SaveClip);
    let mut seen = until(&obs, |u| matches!(u, Update::ClipSaved(_) | Update::ClipFailed(_))).await;
    if !seen.contains(&Update::ReplaySaved) {
        seen.extend(until(&obs, |u| matches!(u, Update::ReplaySaved | Update::ReplayFailed(_))).await);
    }
    let replay = seen.iter().find_map(|u| if let Update::ReplayClip(p) = u { Some(p.clone()) } else { None });
    let clip = seen.iter().find_map(|u| if let Update::ClipSaved(p) = u { Some(p.clone()) } else { None });
    assert_eq!(replay.as_deref(), Some("C:\\Videos\\SD clean 1.mkv"), "{seen:?}");
    assert_eq!(clip, replay, "one file for both");
    assert_eq!(vendor_saves(&fake) - saves, 1, "saved once");
    assert!(!fake.w().types().contains(&"SaveReplayBuffer".to_string()));

    // The clip asked for just after the replay's save finished takes the same file too, once.
    fake.w().program = "Gameplay".into();
    obs.send(Cmd::SaveReplay(ReplayAsk::default()));
    until(&obs, |u| *u == Update::ReplaySaved).await;
    obs.send(Cmd::SaveClip);
    until(&obs, |u| matches!(u, Update::ClipSaved(_))).await;
    assert_eq!(vendor_saves(&fake) - saves, 2, "the second pair saved once as well");
    // A second clip right after is a new save.
    obs.send(Cmd::SaveClip);
    until(&obs, |u| matches!(u, Update::ClipSaved(_))).await;
    assert_eq!(vendor_saves(&fake) - saves, 3);
}

#[tokio::test(flavor = "multi_thread")]
async fn without_the_clean_recorder_a_clip_fails_and_the_program_buffer_is_not_used() {
    // Plugin missing.
    let fake = Fake::start(None).await;
    let obs = connect_with(fake.config(""), fast());
    connected(&obs).await;
    obs.send(Cmd::SaveClip);
    let seen = until(&obs, |u| matches!(u, Update::ClipSaved(_) | Update::ClipFailed(_))).await;
    assert_eq!(seen.last(), Some(&Update::ClipFailed("Clean recorder not ready".into())));
    assert!(!fake.w().types().iter().any(|t| t == "SaveReplayBuffer" || t == "CallVendorRequest"), "{:?}", fake.w().types());

    // Switched off.
    let fake = Fake::start(None).await;
    fake.w().plugin = true;
    let mut cfg = fake.config("");
    cfg.clean_replay = false;
    let obs = connect_with(cfg, fast());
    connected(&obs).await;
    obs.send(Cmd::SaveClip);
    let seen = until(&obs, |u| matches!(u, Update::ClipSaved(_) | Update::ClipFailed(_))).await;
    assert_eq!(seen.last(), Some(&Update::ClipFailed("Clean recorder not ready".into())));
    assert!(!fake.w().types().iter().any(|t| t == "SaveReplayBuffer"));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_failed_clip_is_reported_without_a_fallback() {
    let fake = Fake::start(None).await;
    fake.w().vendor_save_fails = true;
    let obs = ready(&fake).await;
    obs.send(Cmd::SaveClip);
    let seen = until(&obs, |u| matches!(u, Update::ClipSaved(_) | Update::ClipFailed(_))).await;
    assert!(matches!(seen.last(), Some(Update::ClipFailed(w)) if w.contains("replay output is not active")), "{seen:?}");
    assert!(!fake.w().types().contains(&"SaveReplayBuffer".to_string()));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_clip_while_disconnected_fails_at_once() {
    let obs = connect_with(sd_obs::Config { port: 1, ..sd_obs::Config::default() }, fast());
    obs.send(Cmd::SaveClip);
    let seen = until(&obs, |u| matches!(u, Update::ClipFailed(_))).await;
    assert_eq!(seen.last(), Some(&Update::ClipFailed("OBS is not connected".into())));
}
