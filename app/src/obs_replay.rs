//! The replay settings a live OBS session follows, the replay's updates, its end and the Replay
//! safety net, split from `obs.rs`.
//!
//! `rules.replay_show_s`, `rules.replay_back_s` and `rules.replay_speed_pct` reach the crate in
//! its `Config`; [`sync`] sends a later change of any on the next poll (no reconnect). With "Per
//! lift" on, the look-back is the lift's own (`effects::replay_back_for`): the crate is kept at the
//! lift on the platform's ([`back_now`]), and each `SaveReplay` is preceded by its own lift's when
//! that differs ([`back_for_save`], `effects::Outputs`); the buffer covers the longest.
//!
//! The buffer length is read at connect only (`effects::replay_buffer_s` in the `Config`), and
//! "Set up OBS for me" gives the clean recorder that length. When "Starts" or the replay delay
//! change afterwards, OBS keeps the old buffer: [`buffer_short`] is the amber line the OBS tab and
//! the ready check show then, and [`setup_pressed`] restarts the session first so the setup it
//! runs sets the new length. A replay whose clip is still too short plays from the clip's start
//! (the crate's `ReplayFromStart`), as before.
//!
//! The end: the crate reports the footage left in the replay's window from where the clip really
//! is after the seek (`Update::ReplayWindow`); [`start_end`] times it on screen (footage divided
//! by the speed) from the moment the replay is on air (`ReplaySaved`, or the wipe's `reveal`), and
//! [`ended`] then ends the replay through the engine and stops the clip, long before the clip
//! itself ends. [`net`] ends a replay nothing ended: `obs::REPLAY_GRACE_S` after that end, or after
//! the rules' on-screen time (`effects::replay_on_screen_s`) when none was timed.

use sd_core::{Effect, Event};
use sd_model::Rules;
use sd_obs::{Cmd, Update};

use crate::dispatch::dispatch;
use crate::effects::{BUFFER_SPARE_S, replay_back_for, replay_back_max, replay_buffer_s};
use crate::obs::{REPLAY_GRACE_S, RealObs, Sink, send};
use crate::state::App;

/// "Set up OBS for me" finished: the clean recorder now keeps the crate's buffer length.
pub fn setup_done(app: &mut App) {
    if let Some(real) = &mut app.out.real {
        real.buffer_s = Some(real.replay_len_s);
    }
}

/// The look-back for the lift on the platform (`rules.replay_back_s` without a meet).
pub fn back_now(app: &App) -> u32 {
    app.meet.as_ref().map_or(app.engine.rules.replay_back_s, |m| replay_back_for(&app.engine.rules, m.lift))
}

/// The look-back a `SaveReplay` from this dispatch uses: the decided attempt's lift for an auto
/// replay (the next lift may already be on the platform), the lift on the platform otherwise.
pub fn back_for_save(app: &App, auto_replay: bool) -> u32 {
    match app.feed.last.as_ref().filter(|_| auto_replay) {
        Some(last) => replay_back_for(&app.engine.rules, last.lift),
        None => back_now(app),
    }
}

/// What [`sync`] keeps the crate's look-back at: the lift on the platform's, except while a replay
/// is being saved (the crate reads it once the clip is saved; `effects` set it for that replay).
pub fn back_wanted(app: &App) -> Option<u32> {
    (!app.engine.replay_saving()).then(|| back_now(app))
}

/// "OBS keeps 30 s of replay, less than this setting needs. Press Set up OBS for me." while the
/// clean recorder's buffer set up in this session is shorter than the longest look-back `+
/// replay_delay_s +` [`BUFFER_SPARE_S`]. Only for camera-only replays: the built-in Replay
/// Buffer's length is set in OBS, not by setup.
pub fn buffer_short(app: &App) -> Option<String> {
    let have = app.out.real.as_ref().and_then(|r| r.buffer_s).filter(|_| app.obs_conn.connected() && app.obs_form.clean_replay)?;
    let r = &app.engine.rules;
    let need = replay_back_max(r).saturating_add(r.replay_delay_s).saturating_add(BUFFER_SPARE_S);
    (have < need).then(|| format!("OBS keeps {have} s of replay, less than this setting needs. Press Set up OBS for me."))
}

/// "Set up OBS for me". When the rules need a longer buffer than the session's `Config` has, the
/// session restarts with the new length and setup runs once it is connected again.
pub fn setup_pressed(app: &mut App, clock: f64) {
    let stale = app.out.real.as_ref().is_some_and(|r| matches!(r.sink, Sink::Real(_)) && r.replay_len_s < replay_buffer_s(&app.engine.rules));
    if stale && app.obs_conn.connected() {
        app.say("Restarting the OBS session for the longer replay buffer, then setting up OBS.");
        crate::obs::reconnect(app, clock);
        app.packs.repair_pending = true;
        crate::obs_pack::on_connected(app);
    } else {
        crate::obs::setup_scenes(app);
    }
}

/// Sends `Cmd::SetReplayShow` / `SetReplayBack` / `SetReplaySpeed` when the rules differ from what
/// the crate has. `back` is [`back_wanted`]: `None` leaves the look-back alone.
pub fn sync(real: &mut RealObs, rules: &Rules, back: Option<u32>) {
    if real.replay_show_s != rules.replay_show_s {
        real.replay_show_s = rules.replay_show_s;
        real.sink.send(Cmd::SetReplayShow(rules.replay_show_s));
    }
    if let Some(back) = back
        && real.replay_back_s != back
    {
        real.replay_back_s = back;
        real.sink.send(Cmd::SetReplayBack(back));
    }
    if real.replay_speed_pct != rules.replay_speed_pct {
        real.replay_speed_pct = rules.replay_speed_pct;
        real.sink.send(Cmd::SetReplaySpeed(rules.replay_speed_pct));
    }
}

/// The replay's updates from the crate (`obs::handle_update`).
pub fn on_update(app: &mut App, update: Update, clock: f64) {
    match update {
        Update::ReplaySaved => {
            dispatch(app, Event::ReplaySaved, clock);
            crate::obs_clean::replay_saved(app);
            // The engine had dropped this replay (the next clock started while it saved), but the
            // crate has put SD Replay on air: stop the clip and put back the scene the desk is on.
            if app.engine.desk.replay {
                start_end(app, clock);
            } else {
                app.obs_conn.replay_footage_ms = None;
                let scene = app.out.obs.scene;
                send(app, Cmd::StopReplay);
                send(app, Cmd::Scene(scene));
                app.say("Replay arrived too late and was skipped.");
            }
        }
        Update::ReplayPrepared => crate::wipe::prepared(app, clock),
        Update::ReplayShown => crate::wipe::shown(app, clock),
        Update::ReplayWindow { footage_ms } => app.obs_conn.replay_footage_ms = Some(footage_ms),
        Update::ReplayClip(path) => crate::obs_clean::clip_used(app, path),
        Update::ReplayFromStart => {
            // Once a session: OBS did not take the jump to the lift.
            if !std::mem::replace(&mut app.obs_conn.seek_missed_said, true) {
                app.say("Replay played from the start of the clip.");
            }
        }
        Update::ReplayEnded => dispatch(app, Event::ReplayEnded, clock),
        Update::ReplayFailed(why) => {
            crate::wipe::failed(app, clock);
            let before = app.engine.desk.log.first().cloned();
            dispatch(app, Event::ReplayFailed, clock);
            // Only when the engine was waiting for this replay (it logged "Replay did not save.").
            if app.engine.desk.log.first() != before.as_ref() {
                app.say(format!("OBS: {}", crate::obs::sentence(&why)));
            }
        }
        _ => {}
    }
}

/// The replay is on air from `clock`: it ends when its footage has played at the replay speed
/// (the crate's `ReplayWindow`, else the rules' footage).
pub fn start_end(app: &mut App, clock: f64) {
    let footage = app.obs_conn.replay_footage_ms.take();
    if !app.engine.desk.replay {
        return;
    }
    let rules = &app.engine.rules;
    let footage_s = footage.map_or(f64::from(crate::effects::replay_shown_s(rules)), |ms| f64::from(ms) / 1000.0);
    app.obs_conn.replay_end_at = Some(clock + crate::effects::footage_on_screen_s(footage_s, rules));
}

/// The replay's footage has played: back to Live through the engine, then the clip stops (held
/// back with the scene change while the wipe covers). Returns when it is due.
pub fn ended(app: &mut App, clock: f64) -> Option<f64> {
    let at = app.obs_conn.replay_end_at?;
    if !app.engine.desk.replay {
        app.obs_conn.replay_end_at = None;
        return None;
    }
    if clock < at {
        return Some(at);
    }
    app.obs_conn.replay_end_at = None;
    dispatch(app, Event::ReplayEnded, clock);
    let speed = crate::effects::replay_speed_pct(&app.engine.rules);
    app.out.perform(vec![Effect::StopReplay], speed, clock);
    None
}

/// The Replay safety net. Returns when it would fire, while the desk is on Replay.
pub fn net(app: &mut App, clock: f64) -> Option<f64> {
    if !app.engine.desk.replay {
        app.obs_conn.replay_since = None;
        app.obs_conn.replay_rescued = false;
        return None;
    }
    let since = *app.obs_conn.replay_since.get_or_insert(clock);
    let due = match app.obs_conn.replay_end_at {
        Some(end) => end + REPLAY_GRACE_S,
        None => since + crate::effects::replay_on_screen_s(&app.engine.rules) + REPLAY_GRACE_S,
    };
    if app.obs_conn.replay_rescued {
        return None;
    }
    if clock > due {
        app.obs_conn.replay_rescued = true;
        dispatch(app, Event::ReplayEnded, clock);
        app.say("Replay end was not reported by OBS. Back to Live.");
        return None;
    }
    Some(due)
}
