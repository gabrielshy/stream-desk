//! The replay: save the buffer, load the file into SD Replay Clip, work out the window, put it on
//! air and seek.
//!
//! The window: the app's anchor (the lights, or the Replay key press) is `age` milliseconds
//! before the moment OBS was asked to save, so it sits at `duration - age` in the clip. The
//! replay starts `replay_back_s` before it, at `duration - (replay_back_s + age)`, and ends
//! `replay_show_s` later. A seek lands on the keyframe before its target, so the end is timed
//! from the cursor read back after the seek: `end - cursor`, at most `replay_show_s` plus
//! [`EXTRA_MS`], reported as `Update::ReplayWindow` for the app to time the end with.
//!
//! Two ways to run it: in one go (`SaveReplay`), or prepared off air first and shown on
//! `ShowReplay` (`SaveReplay` with `hold`), so the app can cover the cut with a wipe.

use serde_json::{Value, json};
use tokio::time::Instant;

use crate::conn::{Conn, REPLAY_CLIP};
use crate::ops::{note_program, set_scene};
use crate::proto::RpcError;
use crate::{ReplayAsk, Update};
use sd_model::ObsScene;

/// How often, and how many times, to ask for the clip's duration after the restart (OBS reports
/// `null` until the file is open): about 1 s in all.
const DURATION_POLL: std::time::Duration = std::time::Duration::from_millis(100);
const DURATION_TRIES: u32 = 10;
/// Seeks sent in all, and the wait after each before its cursor is read back.
const SEEK_TRIES: u32 = 4;
const SEEK_SETTLE: std::time::Duration = std::time::Duration::from_millis(100);
/// The whole seek-and-confirm, however slow OBS answers.
const SEEK_BUDGET: std::time::Duration = std::time::Duration::from_millis(590);
/// OBS lands a seek on the keyframe before the target: up to this much early counts as taken.
const KEYFRAME_SLACK_MS: f64 = 6_000.0;
/// A seek that lands early keeps the window's end: at most this much more footage is shown.
pub(crate) const EXTRA_MS: u64 = 5_000;

/// A saved clip: its file and when OBS was asked to save it (the clip ends about then).
#[derive(Clone, Debug)]
pub(crate) struct Saved {
    pub path: String,
    pub asked: Instant,
}

/// Where a replay starts and ends in its clip, in media milliseconds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Window {
    /// Where to seek; `None` plays from the start.
    pub target: Option<u64>,
    /// Where the replay ends; `None` when not known (no duration, or the whole clip is wanted).
    pub end: Option<u64>,
    /// The clip is shorter than the look-back: it plays from its start (reported).
    pub short: bool,
}

/// The window for a clip of `duration` ms whose save was asked for `age_ms` after the anchor.
/// A show length of 0 is the whole clip. A clip that does not reach back to the start point
/// plays from its start for `show_ms` (or to its end).
pub(crate) fn window(duration: Option<u64>, back_ms: u64, show_ms: u64, age_ms: i64) -> Window {
    let none = Window { target: None, end: None, short: false };
    let Some(d) = duration.filter(|_| show_ms > 0) else { return none };
    let lead = i64::try_from(back_ms).unwrap_or(i64::MAX).saturating_add(age_ms).max(0);
    let start = i64::try_from(d).unwrap_or(i64::MAX).saturating_sub(lead);
    match u64::try_from(start) {
        Ok(s) if s > 0 => Window { target: Some(s), end: Some(s.saturating_add(show_ms).min(d)), short: false },
        _ => Window { target: None, end: Some(show_ms.min(d)), short: true },
    }
}

/// Footage from `cursor` to the window's `end`, at most `show_ms + EXTRA_MS`; `None` when the end
/// is not known or already passed.
pub(crate) fn footage(end: Option<u64>, cursor: u64, show_ms: u64) -> Option<u32> {
    let left = end?.saturating_sub(cursor).min(show_ms.saturating_add(EXTRA_MS));
    (left > 0).then(|| u32::try_from(left).unwrap_or(u32::MAX))
}

/// A replay prepared off air, waiting for `ShowReplay`.
#[derive(Clone, Debug)]
pub(crate) struct Plan {
    path: String,
    window: Window,
    show_ms: u64,
}

/// What became of the seek.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Seek {
    /// No jump was needed or possible (short clip, show length 0, no duration).
    None,
    Done,
    /// OBS never took it: the clip plays from where it is.
    Missed,
}

/// `Cmd::SaveReplay`: prepare, then show at once, or (with `hold`) keep the plan for `ShowReplay`.
/// `received` is when the command was handled.
pub(crate) async fn replay(conn: Conn, ask: ReplayAsk, received: Instant) {
    {
        let mut st = conn.sh.state();
        if st.replay_busy {
            return; // a replay is already being prepared
        }
        st.replay_busy = true;
    }
    let plan = prepare(&conn, ask, received).await;
    let plan = match plan {
        Ok(p) => p,
        Err(why) => {
            conn.sh.state().replay_busy = false;
            conn.sh.emit(Update::ReplayFailed(why));
            return;
        }
    };
    if ask.hold {
        let path = plan.path.clone();
        {
            let mut st = conn.sh.state();
            st.replay_busy = false;
            st.replay_held = Some(plan);
        }
        conn.sh.emit(Update::ReplayClip(path));
        conn.sh.emit(Update::ReplayPrepared);
        return;
    }
    let shown = show(&conn, &plan).await;
    conn.sh.state().replay_busy = false;
    match shown {
        Ok(report) => {
            conn.sh.state().replay_active = true;
            conn.sh.emit(Update::ReplayClip(plan.path));
            report.emit(&conn);
            conn.sh.emit(Update::ReplaySaved);
        }
        Err(why) => conn.sh.emit(Update::ReplayFailed(why)),
    }
}

/// `Cmd::ShowReplay`: the prepared replay on air.
pub(crate) async fn show_held(conn: Conn) {
    let plan = {
        let mut st = conn.sh.state();
        if st.replay_busy {
            None
        } else {
            st.replay_busy = st.replay_held.is_some();
            st.replay_held.take()
        }
    };
    let Some(plan) = plan else {
        conn.sh.emit(Update::ReplayFailed("No replay is ready to show".into()));
        return;
    };
    let shown = show(&conn, &plan).await;
    conn.sh.state().replay_busy = false;
    match shown {
        Ok(report) => {
            conn.sh.state().replay_active = true;
            report.emit(&conn);
            conn.sh.emit(Update::ReplayShown);
        }
        Err(why) => conn.sh.emit(Update::ReplayFailed(why)),
    }
}

/// What `show` found, reported just before `ReplaySaved` or `ReplayShown`.
struct Report {
    from_start: bool,
    footage_ms: Option<u32>,
}

impl Report {
    fn emit(&self, conn: &Conn) {
        if self.from_start {
            conn.sh.emit(Update::ReplayFromStart);
        }
        if let Some(footage_ms) = self.footage_ms {
            conn.sh.emit(Update::ReplayWindow { footage_ms });
        }
    }
}

/// Save (clean when ready, else the built-in Replay Buffer), point SD Replay Clip at the file at
/// the replay speed, restart it, read its duration and work out the window. Nothing goes on air.
async fn prepare(conn: &Conn, ask: ReplayAsk, received: Instant) -> Result<Plan, String> {
    if conn.sh.state().panic {
        return Err("Panic is on".into());
    }
    // The clean (Source Record) clip when it is ready; any failure there falls back, in this same
    // replay, to the built-in Replay Buffer, timed the same way.
    let saved = match crate::clean::try_save(conn).await {
        Some(s) => s,
        None => builtin_save(conn).await?,
    };
    // The save may have been asked for before this command (a lift clip's, shared).
    let age_ms = i64::from(ask.since_anchor_ms) + signed_ms(saved.asked, received);
    load(conn, &saved.path).await?;
    let duration = duration(conn).await;
    let (back_ms, show_ms) = {
        let st = conn.sh.state();
        (u64::from(st.replay_back_s) * 1000, u64::from(st.replay_show_s) * 1000)
    };
    // Still off air: the replay border, if this OBS was set up before it existed.
    crate::grow::ensure_frame(conn).await;
    Ok(Plan { path: saved.path, window: window(duration, back_ms, show_ms, age_ms), show_ms })
}

/// `later - earlier` in whole milliseconds, negative when `later` is the earlier one.
fn signed_ms(later: Instant, earlier: Instant) -> i64 {
    let ms = |d: std::time::Duration| i64::try_from(d.as_millis()).unwrap_or(i64::MAX);
    if later >= earlier { ms(later - earlier) } else { -ms(earlier - later) }
}

/// The built-in Replay Buffer: save it and wait for the file's path.
async fn builtin_save(conn: &Conn) -> Result<Saved, String> {
    let mut saved = conn.saved.subscribe();
    let asked = Instant::now();
    conn.rpc.call("SaveReplayBuffer", Value::Null).await.map_err(|e| format!("Replay did not save: {e}"))?;
    match tokio::time::timeout(conn.sh.tune.save_timeout, async {
        loop {
            match saved.recv().await {
                Ok(p) => return Some(p),
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {}
                Err(_) => return None,
            }
        }
    })
    .await
    {
        Ok(Some(path)) => Ok(Saved { path, asked }),
        _ => Err("Replay did not save".into()),
    }
}

/// ffmpeg_source ("Media Source") settings: local_file, is_local_file, speed_percent, looping;
/// then a restart, so the clip is open (and, off program, stays at its start).
async fn load(conn: &Conn, path: &str) -> Result<(), String> {
    let speed = conn.sh.state().replay_speed_pct;
    let settings = json!({
        "inputName": REPLAY_CLIP,
        "inputSettings": { "local_file": path, "is_local_file": true, "speed_percent": speed, "looping": false, "close_when_inactive": false },
        "overlay": true,
    });
    conn.rpc.call("SetInputSettings", settings).await.map_err(step)?;
    conn.rpc
        .call("TriggerMediaInputAction", json!({ "inputName": REPLAY_CLIP, "mediaAction": "OBS_WEBSOCKET_MEDIA_INPUT_ACTION_RESTART" }))
        .await
        .map_err(step)?;
    Ok(())
}

fn step(e: RpcError) -> String {
    format!("Replay failed: {e}")
}

/// SD Replay on program, and only then the seek: OBS ignores a seek on a media source that is not
/// on program. Then the footage left in the window, from the cursor read back.
async fn show(conn: &Conn, plan: &Plan) -> Result<Report, String> {
    if conn.sh.state().panic {
        return Err("Panic is on".into()); // never cover the safe slate
    }
    // A camera the way back from the last replay grew must be in its window before it is seen.
    crate::grow::before_show(conn).await;
    set_scene(conn, ObsScene::Replay.name()).wait().await.map_err(step)?;
    note_program(conn, ObsScene::Replay.name());
    let w = plan.window;
    let (seek, cursor) = match w.target {
        None => (Seek::None, 0),
        Some(t) => seek_confirmed(conn, t).await,
    };
    Ok(Report { from_start: seek == Seek::Missed || w.short, footage_ms: footage(w.end, cursor, plan.show_ms) })
}

/// The clip's duration in media milliseconds; `None` when it never shows up (the replay still
/// plays, from the start).
async fn duration(conn: &Conn) -> Option<u64> {
    for attempt in 0..DURATION_TRIES {
        if attempt > 0 {
            tokio::time::sleep(DURATION_POLL).await;
        }
        match conn.rpc.call("GetMediaInputStatus", json!({ "inputName": REPLAY_CLIP })).await {
            Ok(v) => {
                if let Some(d) = v["mediaDuration"].as_f64().filter(|d| *d > 0.0) {
                    return Some(d as u64);
                }
            }
            Err(_) => return None,
        }
    }
    None
}

/// Seek to `target` (SD Replay already on program) and read the cursor back after a moment; send
/// the seek again until it took, at most [`SEEK_TRIES`] times and within [`SEEK_BUDGET`]. It took
/// when the cursor is at most [`KEYFRAME_SLACK_MS`] before the target, or past it. Returns the
/// last cursor read (0 when none was).
async fn seek_confirmed(conn: &Conn, target: u64) -> (Seek, u64) {
    let mut cursor = 0.0_f64;
    let attempts = async {
        for _ in 0..SEEK_TRIES {
            if conn.sh.state().panic {
                return Seek::None; // SD Safe is on air; the clip no longer matters
            }
            let _ = conn.rpc.call("SetMediaInputCursor", json!({ "inputName": REPLAY_CLIP, "mediaCursor": target })).await;
            tokio::time::sleep(SEEK_SETTLE).await;
            let status = conn.rpc.call("GetMediaInputStatus", json!({ "inputName": REPLAY_CLIP })).await;
            if let Ok(v) = status
                && let Some(c) = v["mediaCursor"].as_f64()
            {
                cursor = c;
                if c >= target as f64 - KEYFRAME_SLACK_MS {
                    return Seek::Done;
                }
            }
        }
        Seek::Missed
    };
    let seek = tokio::time::timeout(SEEK_BUDGET, attempts).await.unwrap_or(Seek::Missed);
    (seek, cursor.max(0.0) as u64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_window_looks_back_from_the_anchor() {
        // Lights, saved 4 s later, a 30 s clip: from 14 s before the lights, 11 s.
        assert_eq!(window(Some(30_000), 14_000, 11_000, 4_000), Window { target: Some(12_000), end: Some(23_000), short: false });
        // The Replay key: saved at once.
        assert_eq!(window(Some(30_000), 14_000, 11_000, 0), Window { target: Some(16_000), end: Some(27_000), short: false });
        // A window that would run past the clip's end stops at it.
        assert_eq!(window(Some(30_000), 5_000, 20_000, 0), Window { target: Some(25_000), end: Some(30_000), short: false });
        // Shorter than the look-back: from the start.
        assert_eq!(window(Some(12_000), 14_000, 11_000, 4_000), Window { target: None, end: Some(11_000), short: true });
        assert_eq!(window(Some(8_000), 14_000, 11_000, 4_000), Window { target: None, end: Some(8_000), short: true });
        // A save asked for before the anchor's command (shared with a clip): earlier in the clip.
        assert_eq!(window(Some(30_000), 14_000, 11_000, -500), Window { target: Some(16_500), end: Some(27_500), short: false });
        // No duration, or the whole clip.
        assert_eq!(window(None, 14_000, 11_000, 4_000), Window { target: None, end: None, short: false });
        assert_eq!(window(Some(30_000), 14_000, 0, 4_000), Window { target: None, end: None, short: false });
    }

    #[test]
    fn the_footage_keeps_the_end_and_is_capped() {
        assert_eq!(footage(Some(23_000), 12_000, 11_000), Some(11_000));
        // Landed 2.5 s early: 2.5 s more.
        assert_eq!(footage(Some(23_000), 9_500, 11_000), Some(13_500));
        // Landed 8 s early: capped at 11 + 5 s.
        assert_eq!(footage(Some(23_000), 4_000, 11_000), Some(16_000));
        assert_eq!(footage(Some(23_000), 23_000, 11_000), None);
        assert_eq!(footage(None, 0, 11_000), None);
    }
}
