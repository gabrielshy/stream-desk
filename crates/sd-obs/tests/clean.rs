//! Clean replay through the Source Record plugin, against the fake OBS that models it.
mod common;
use common::*;
use sd_obs::{CleanReplay, Cmd, Config, Obs, ReplayAsk, SetupReport, Update, connect_with};
use serde_json::{Value, json};

const CLIP: &str = "SD Replay Clip";

fn clean_updates(seen: &[Update]) -> Vec<CleanReplay> {
    seen.iter().filter_map(|u| if let Update::CleanReplay(c) = u { Some(c.clone()) } else { None }).collect()
}

/// Connect and wait for the first health sweep; the clean-replay state it reported.
async fn start(fake: &Fake, cfg: Config) -> (Obs, CleanReplay) {
    let obs = connect_with(cfg, fast());
    let seen = until(&obs, |u| matches!(u, Update::ProgramScene(_))).await;
    let states = clean_updates(&seen);
    assert_eq!(states.len(), 1, "one report per health sweep: {seen:?}");
    let _ = fake;
    (obs, states[0].clone())
}

async fn setup_on(fake: &Fake, obs: &Obs) -> (SetupReport, Vec<(String, Value)>, Vec<CleanReplay>) {
    let before = fake.w().log.len();
    obs.send(Cmd::SetupScenes);
    let seen = until(obs, |u| matches!(u, Update::SetupDone(_) | Update::SetupFailed(_))).await;
    let Some(Update::SetupDone(r)) = seen.last().cloned() else { panic!("setup did not finish: {seen:?}") };
    let log = fake.w().log[before..].to_vec();
    (r, log, clean_updates(&seen))
}

/// A session with the plugin installed and setup done.
async fn ready(fake: &Fake) -> Obs {
    fake.w().plugin = true;
    let (obs, state) = start(fake, fake.config("")).await;
    assert_eq!(state, CleanReplay::NotSetUp);
    let (_, _, states) = setup_on(fake, &obs).await;
    assert_eq!(states, [CleanReplay::Ready]);
    obs
}

fn types(log: &[(String, Value)]) -> Vec<&str> {
    log.iter().map(|(t, _)| t.as_str()).collect()
}

/// The requests after `before`, as (type, data).
fn since(fake: &Fake, before: usize) -> Vec<(String, Value)> {
    fake.w().log[before..].to_vec()
}

async fn replay(fake: &Fake, obs: &Obs) -> (Vec<Update>, Vec<(String, Value)>) {
    let before = fake.w().log.len();
    obs.send(Cmd::SaveReplay(ReplayAsk::default()));
    let seen = until(obs, |u| matches!(u, Update::ReplaySaved | Update::ReplayFailed(_))).await;
    (seen, since(fake, before))
}

fn vendor_calls(log: &[(String, Value)]) -> Vec<&str> {
    log.iter().filter(|(t, _)| t == "CallVendorRequest").map(|(_, d)| d["requestType"].as_str().unwrap_or_default()).collect()
}

// ------------------------------------------------------------------ detection

#[tokio::test(flavor = "multi_thread")]
async fn detection_reports_each_state() {
    // Plugin missing.
    let fake = Fake::start(None).await;
    let (_obs, s) = start(&fake, fake.config("")).await;
    assert_eq!(s, CleanReplay::PluginMissing);
    assert_eq!(fake.w().types().iter().filter(|t| *t == "GetSourceFilterKindList").count(), 1);

    // Plugin there, nothing of ours yet.
    let fake = Fake::start(None).await;
    fake.w().plugin = true;
    let (obs, s) = start(&fake, fake.config("")).await;
    assert_eq!(s, CleanReplay::NotSetUp);

    // After setup, and TestConnection reports it again.
    setup_on(&fake, &obs).await;
    obs.send(Cmd::TestConnection);
    let seen = until(&obs, |u| matches!(u, Update::CleanReplay(_))).await;
    assert_eq!(clean_updates(&seen), [CleanReplay::Ready]);

    // Switched off in the config: no plugin request at all.
    let fake = Fake::start(None).await;
    fake.w().plugin = true;
    let mut cfg = fake.config("");
    cfg.clean_replay = false;
    let (_obs, s) = start(&fake, cfg).await;
    assert_eq!(s, CleanReplay::Off);
    assert!(!fake.w().types().iter().any(|t| t.contains("Filter") || t == "CallVendorRequest"), "{:?}", fake.w().types());

    // The check itself fails.
    let fake = Fake::start(None).await;
    fake.w().stall.insert("GetSourceFilterKindList".into());
    let (_obs, s) = start(&fake, fake.config("")).await;
    assert!(matches!(s, CleanReplay::Failed(_)), "{s:?}");
}

// ------------------------------------------------------------------ setup

/// No request names a scene, source or filter that is not ours, except the camera referenced as a
/// scene item's source; the plugin is only ever asked about SD Camera's SD filter.
fn only_sd_names(log: &[(String, Value)], camera: &str) {
    for (ty, d) in log {
        for key in ["sceneName", "inputName", "sourceName", "filterName"] {
            let Some(n) = d[key].as_str() else { continue };
            let camera_ref = ty == "CreateSceneItem" && key == "sourceName" && n == camera;
            assert!(n.starts_with("SD ") || camera_ref, "{ty} names {n}");
        }
        if ty == "CallVendorRequest" {
            assert_eq!(d["requestData"]["source"], "SD Camera");
            assert_eq!(d["requestData"]["filter"], "SD Clean Replay");
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn setup_creates_the_camera_scene_and_the_filter_and_starts_the_buffer() {
    let fake = Fake::start(None).await;
    fake.w().plugin = true;
    let mut cfg = fake.config("");
    cfg.clean_replay_dir = "D:\\Clips".into();
    cfg.replay_len_s = 25;
    let (obs, _) = start(&fake, cfg).await;
    let (r, log, states) = setup_on(&fake, &obs).await;
    assert_eq!(states, [CleanReplay::Ready]);
    assert_eq!(r.created_scenes, ["SD Live", "SD Replay", "SD Safe", "SD Camera"]);
    assert_eq!(r.created_filters, ["SD Clean Replay on SD Camera"]);
    assert!(r.existing_filters.is_empty() && r.updated_filters.is_empty());
    assert_eq!(r.muted_sources, [CLIP]);
    assert!(r.notes.is_empty(), "{:?}", r.notes);
    only_sd_names(&log, "ATEM");

    let w = fake.w();
    assert_eq!(w.stack("SD Camera"), ["ATEM"]);
    let t = w.transform("SD Camera", "ATEM");
    assert_eq!((t["positionX"].clone(), t["boundsWidth"].clone(), t["boundsHeight"].clone()), (json!(0.0), json!(1920.0), json!(1080.0)));
    assert_eq!(t["boundsType"], "OBS_BOUNDS_SCALE_OUTER");
    // The camera itself is only referenced.
    assert_eq!(w.inputs[..3], ["ATEM", "Venue Mic", "Music"]);

    let creates = w.of("CreateSourceFilter");
    assert_eq!(creates.len(), 1);
    assert_eq!(creates[0]["sourceName"], "SD Camera");
    assert_eq!(creates[0]["filterName"], "SD Clean Replay");
    assert_eq!(creates[0]["filterKind"], "source_record_filter");
    assert_eq!(
        creates[0]["filterSettings"],
        json!({
            "replay_buffer": true,
            "replay_duration": 25,
            "path": "D:\\Clips",
            "replay_filename_formatting": "SD clean %CCYY-%MM-%DD %hh-%mm-%ss",
            "rec_format": "mkv",
            "keyint_sec": 1,
        })
    );
    assert_eq!(r.filter_settings, ["keyframe every 1 s", "buffer 25 s"], "the setup report says what it set");
    let vendor = w.of("CallVendorRequest");
    assert_eq!(vendor.len(), 1);
    assert_eq!(vendor[0]["vendorName"], "source-record");
    assert_eq!(vendor[0]["requestType"], "replay_buffer_start");
    assert_eq!(vendor[0]["requestData"], json!({ "source": "SD Camera", "filter": "SD Clean Replay" }));
    // The filter is made before the buffer is started.
    let order = types(&log);
    let at = |t: &str| order.iter().position(|x| *x == t).unwrap();
    assert!(at("CreateSourceFilter") < at("CallVendorRequest"));
}

#[tokio::test(flavor = "multi_thread")]
async fn without_a_folder_no_path_is_set() {
    let fake = Fake::start(None).await;
    fake.w().plugin = true;
    let (obs, _) = start(&fake, fake.config("")).await;
    setup_on(&fake, &obs).await;
    let s = fake.w().of("CreateSourceFilter")[0]["filterSettings"].clone();
    assert!(s.get("path").is_none(), "{s}");
    assert_eq!(s["replay_duration"], 30);
    assert_eq!(s["keyint_sec"], 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_second_setup_creates_nothing_and_leaves_the_running_buffer_alone() {
    let fake = Fake::start(None).await;
    let obs = ready(&fake).await;
    let (r, log, states) = setup_on(&fake, &obs).await;
    assert!(states.is_empty(), "no change, nothing to report: {states:?}");
    assert!(r.created_scenes.is_empty() && r.created_filters.is_empty() && r.updated_filters.is_empty() && r.muted_sources.is_empty());
    assert!(r.filter_settings.is_empty(), "keyframes and buffer already right: {:?}", r.filter_settings);
    assert_eq!(r.existing_filters, ["SD Clean Replay on SD Camera"]);
    assert!(r.existing_scenes.contains(&"SD Camera".to_string()));
    assert!(r.repaired_scenes.contains(&"SD Camera".to_string()));
    assert!(!log.iter().any(|(t, _)| t.starts_with("Create") || t == "SetSourceFilterSettings" || t == "SetInputMute"), "{:?}", types(&log));
    // A start on a running buffer would restart it and empty it (the plugin's own behaviour).
    assert!(vendor_calls(&log).is_empty());
    only_sd_names(&log, "ATEM");
    assert_eq!(fake.w().stack("SD Camera"), ["ATEM"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_changed_duration_or_folder_updates_the_filter() {
    let fake = Fake::start(None).await;
    let obs = ready(&fake).await;
    drop(obs);
    let mut cfg = fake.config("");
    cfg.replay_len_s = 40;
    cfg.clean_replay_dir = "E:\\Replays".into();
    let (obs, state) = start(&fake, cfg).await;
    assert_eq!(state, CleanReplay::Ready);
    let (r, log, _) = setup_on(&fake, &obs).await;
    assert_eq!(r.updated_filters, ["SD Clean Replay on SD Camera"]);
    assert!(r.created_filters.is_empty() && r.existing_filters.is_empty());
    let sets: Vec<&Value> = log.iter().filter(|(t, _)| t == "SetSourceFilterSettings").map(|(_, d)| d).collect();
    assert_eq!(sets.len(), 1);
    assert_eq!(sets[0]["sourceName"], "SD Camera");
    assert_eq!(sets[0]["filterName"], "SD Clean Replay");
    assert_eq!(sets[0]["filterSettings"], json!({ "replay_duration": 40, "path": "E:\\Replays" }));
    assert_eq!(r.filter_settings, ["buffer 40 s (was 30 s)", "clip folder E:\\Replays"]);
    assert_eq!(vendor_calls(&log), ["replay_buffer_start"]);
    let w = fake.w();
    let f = &w.filters["SD Camera"][0];
    assert_eq!(f.2["replay_duration"], 40);
    assert_eq!(f.2["rec_format"], "mkv");
    drop(w);
    only_sd_names(&log, "ATEM");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_filter_from_before_gets_keyframes_every_second_and_the_longer_buffer() {
    // The filter as it was on the real OBS: automatic keyframes (0), a 20 s buffer, plus the
    // plugin's own settings, which are left alone.
    let fake = Fake::start(None).await;
    fake.w().plugin = true;
    fake.w().scenes.push("SD Camera".into());
    let have = json!({ "rec_format": "mkv", "replay_buffer": true, "replay_duration": 20, "keyint_sec": 0, "encoder": "nvenc", "rate_control": "cbr", "bitrate": 10000 });
    fake.w().filters.insert("SD Camera".into(), vec![("SD Clean Replay".into(), "source_record_filter".into(), have)]);
    let (obs, state) = start(&fake, fake.config("")).await;
    assert_eq!(state, CleanReplay::Ready);
    let (r, log, _) = setup_on(&fake, &obs).await;
    let sets: Vec<&Value> = log.iter().filter(|(t, _)| t == "SetSourceFilterSettings").map(|(_, d)| d).collect();
    assert_eq!(sets.len(), 1);
    assert_eq!(sets[0]["filterSettings"], json!({ "replay_duration": 30, "keyint_sec": 1 }), "only what differs");
    assert_eq!(r.updated_filters, ["SD Clean Replay on SD Camera"]);
    assert_eq!(r.filter_settings, ["buffer 30 s (was 20 s)", "keyframe every 1 s (was automatic)"]);
    let f = fake.w().filters["SD Camera"][0].2.clone();
    assert_eq!((f["keyint_sec"].clone(), f["replay_duration"].clone(), f["encoder"].clone(), f["bitrate"].clone()), (json!(1), json!(30), json!("nvenc"), json!(10000)));
    // Run again: already right, nothing is written and the buffer is not restarted.
    let (r, log, _) = setup_on(&fake, &obs).await;
    assert!(!log.iter().any(|(t, _)| t == "SetSourceFilterSettings" || t == "CreateSourceFilter"), "{:?}", types(&log));
    assert!(vendor_calls(&log).is_empty());
    assert!(r.filter_settings.is_empty() && r.updated_filters.is_empty());
    assert_eq!(r.existing_filters, ["SD Clean Replay on SD Camera"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_missing_plugin_changes_nothing_and_adds_one_note() {
    let fake = Fake::start(None).await;
    let (obs, state) = start(&fake, fake.config("")).await;
    assert_eq!(state, CleanReplay::PluginMissing);
    let (r, log, _) = setup_on(&fake, &obs).await;
    assert_eq!(r.notes, ["Source Record plugin not found: replays will include the overlay."]);
    assert_eq!(r.created_scenes, ["SD Live", "SD Replay", "SD Safe"]);
    assert!(r.created_filters.is_empty());
    assert!(!fake.w().scenes.contains(&"SD Camera".to_string()));
    assert!(!log.iter().any(|(t, _)| t == "CreateSourceFilter" || t == "CallVendorRequest"));
    // Replays are the built-in flow.
    let (_, tail) = replay(&fake, &obs).await;
    assert_eq!(tail[0].0, "SaveReplayBuffer");
    assert!(vendor_calls(&tail).is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn setup_with_clean_replay_off_touches_no_plugin_thing() {
    let fake = Fake::start(None).await;
    fake.w().plugin = true;
    let mut cfg = fake.config("");
    cfg.clean_replay = false;
    let (obs, _) = start(&fake, cfg).await;
    let (r, log, _) = setup_on(&fake, &obs).await;
    assert!(r.notes.is_empty());
    assert!(!fake.w().scenes.contains(&"SD Camera".to_string()));
    assert!(!log.iter().any(|(t, _)| t.contains("Filter") || t == "CallVendorRequest"), "{:?}", types(&log));
}

#[tokio::test(flavor = "multi_thread")]
async fn without_a_camera_the_plugin_has_nothing_to_record() {
    let fake = Fake::start(None).await;
    fake.w().plugin = true;
    let mut cfg = fake.config("");
    cfg.camera_source = None;
    let (obs, _) = start(&fake, cfg).await;
    let (r, _, states) = setup_on(&fake, &obs).await;
    assert_eq!(states, [] as [CleanReplay; 0]);
    assert!(!fake.w().scenes.contains(&"SD Camera".to_string()));
    assert_eq!(r.notes.len(), 1, "only the no-camera note: {:?}", r.notes);
}

#[tokio::test(flavor = "multi_thread")]
async fn setup_mutes_the_replay_clip_once() {
    let fake = Fake::start(None).await;
    let (obs, _) = start(&fake, fake.config("")).await;
    let (r, log, _) = setup_on(&fake, &obs).await;
    assert_eq!(r.muted_sources, [CLIP]);
    assert!(fake.w().muted.contains(CLIP));
    let mutes: Vec<&Value> = log.iter().filter(|(t, _)| t == "SetInputMute").map(|(_, d)| d).collect();
    assert_eq!(mutes, [&json!({ "inputName": CLIP, "inputMuted": true })]);
    let (r, log, _) = setup_on(&fake, &obs).await;
    assert!(r.muted_sources.is_empty());
    assert!(!log.iter().any(|(t, _)| t == "SetInputMute"));
    // An operator who unmuted it by hand is muted again by the next setup, and it says so.
    fake.w().muted.clear();
    let (r, _, _) = setup_on(&fake, &obs).await;
    assert_eq!(r.muted_sources, [CLIP]);
}

// ------------------------------------------------------------------ replay

#[tokio::test(flavor = "multi_thread")]
async fn a_clean_replay_saves_through_the_plugin_and_uses_the_event_path() {
    let fake = Fake::start(None).await;
    let obs = ready(&fake).await;
    let (seen, tail) = replay(&fake, &obs).await;
    assert!(seen.contains(&Update::ReplaySaved), "{seen:?}");
    assert!(clean_updates(&seen).is_empty());
    assert_eq!(
        types(&tail),
        [
            "CallVendorRequest",
            "SetInputSettings",
            "TriggerMediaInputAction",
            "GetMediaInputStatus",
            "SetCurrentProgramScene",
            "SetMediaInputCursor",
            "GetMediaInputStatus"
        ]
    );
    assert_eq!(
        tail[0].1,
        json!({ "vendorName": "source-record", "requestType": "replay_buffer_save", "requestData": { "source": "SD Camera", "filter": "SD Clean Replay" } })
    );
    assert_eq!(tail[1].1["inputName"], CLIP);
    assert_eq!(tail[1].1["inputSettings"]["local_file"], "C:\\Videos\\SD clean 1.mkv");
    assert_eq!(tail[1].1["inputSettings"]["speed_percent"], 100);
    assert!(!fake.w().types().contains(&"SaveReplayBuffer".to_string()));
    assert_eq!(fake.w().program, "SD Replay");
}

/// One replay that falls back, then a second that uses the built-in flow without asking the
/// plugin again; `Failed` is reported once.
async fn falls_back(fake: &Fake, why_contains: &str) {
    let obs = ready(fake).await;
    let (seen, tail) = replay(fake, &obs).await;
    assert!(seen.contains(&Update::ReplaySaved), "the same replay still plays: {seen:?}");
    let states = clean_updates(&seen);
    assert!(matches!(&states[..], [CleanReplay::Failed(w)] if w.contains(why_contains)), "{states:?}");
    assert_eq!(vendor_calls(&tail), ["replay_buffer_save"]);
    assert!(types(&tail).contains(&"SaveReplayBuffer"));
    let s = tail.iter().find(|(t, _)| t == "SetInputSettings").unwrap();
    assert_eq!(s.1["inputSettings"]["local_file"], "C:\\Videos\\Replay 1.mkv", "the built-in buffer's file");
    assert_eq!(fake.w().program, "SD Replay");

    // The next replay does not try the plugin.
    fake.w().program = "Gameplay".into();
    let (seen, tail) = replay(fake, &obs).await;
    assert!(seen.contains(&Update::ReplaySaved));
    assert!(clean_updates(&seen).is_empty(), "reported once: {seen:?}");
    assert!(vendor_calls(&tail).is_empty());
    assert_eq!(tail[0].0, "SaveReplayBuffer");

    // A TestConnection checks again and the plugin is back in use.
    obs.send(Cmd::TestConnection);
    until(&obs, |u| *u == Update::CleanReplay(CleanReplay::Ready)).await;
    fake.w().vendor_save_fails = false;
    fake.w().vendor_no_event = false;
    fake.w().vendor_empty_path = false;
    let (_, tail) = replay(fake, &obs).await;
    assert_eq!(vendor_calls(&tail), ["replay_buffer_save"]);
    assert!(!types(&tail).contains(&"SaveReplayBuffer"));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_failed_vendor_request_falls_back_in_the_same_replay() {
    let fake = Fake::start(None).await;
    fake.w().vendor_save_fails = true;
    falls_back(&fake, "replay output is not active").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_event_that_never_comes_falls_back_after_the_timeout() {
    let fake = Fake::start(None).await;
    fake.w().vendor_no_event = true;
    falls_back(&fake, "in time").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_empty_path_falls_back() {
    let fake = Fake::start(None).await;
    fake.w().vendor_empty_path = true;
    falls_back(&fake, "no file path").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_event_for_another_filter_is_not_taken() {
    let fake = Fake::start(None).await;
    fake.w().vendor_no_event = true;
    let obs = ready(&fake).await;
    obs.send(Cmd::SaveReplay(ReplayAsk::default()));
    eventually(&fake, |w| w.of("CallVendorRequest").len() == 2).await;
    fake.event(
        "VendorEvent",
        json!({ "vendorName": "source-record", "eventType": "replay_buffer_saved", "eventData": { "path": "C:\\Other.mkv", "filter": "Someone Else", "source": "Cam" } }),
    );
    let seen = until(&obs, |u| *u == Update::ReplaySaved).await;
    assert!(matches!(&clean_updates(&seen)[..], [CleanReplay::Failed(_)]), "{seen:?}");
    assert_eq!(fake.w().settings[CLIP]["local_file"], "C:\\Videos\\Replay 1.mkv");
}

#[tokio::test(flavor = "multi_thread")]
async fn switching_clean_replay_off_and_on_on_a_live_session() {
    let fake = Fake::start(None).await;
    let obs = ready(&fake).await;
    let before = fake.w().log.len();
    obs.send(Cmd::SetCleanReplay(false));
    let seen = until(&obs, |u| matches!(u, Update::CleanReplay(_))).await;
    assert_eq!(clean_updates(&seen), [CleanReplay::Off]);
    assert!(since(&fake, before).is_empty(), "off sends nothing");
    let (_, tail) = replay(&fake, &obs).await;
    assert_eq!(tail[0].0, "SaveReplayBuffer");
    assert!(vendor_calls(&tail).is_empty());

    fake.w().program = "Gameplay".into();
    obs.send(Cmd::SetCleanReplay(true));
    until(&obs, |u| *u == Update::CleanReplay(CleanReplay::Ready)).await;
    let (_, tail) = replay(&fake, &obs).await;
    assert_eq!(vendor_calls(&tail), ["replay_buffer_save"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn turning_it_on_without_the_plugin_reports_the_plugin_missing() {
    let fake = Fake::start(None).await;
    let mut cfg = fake.config("");
    cfg.clean_replay = false;
    let (obs, state) = start(&fake, cfg).await;
    assert_eq!(state, CleanReplay::Off);
    obs.send(Cmd::SetCleanReplay(true));
    until(&obs, |u| *u == Update::CleanReplay(CleanReplay::PluginMissing)).await;
}
