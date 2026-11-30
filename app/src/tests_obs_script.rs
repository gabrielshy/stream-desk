//! A scripted OBS for long runs (the session-end test and the app-level soak): it takes what the
//! app sent the recording sink and answers it the way the real OBS (through `sd_obs`) does, after
//! short delays on Rune's clock. Replays: without the wipe `SaveReplay` is answered with SD Replay
//! on program, its window and `ReplaySaved`; with the wipe (`hold`) with the clip and
//! `ReplayPrepared`, and `ShowReplay` with SD Replay on program, the window and `ReplayShown`.
//! Scene changes are confirmed on program, clips are saved as small files after a short delay,
//! Panic is confirmed and `StartRecord` reports the recording active.

use std::path::PathBuf;

use sd_model::ObsScene;
use sd_obs::{Cmd, Update};

use crate::obs::Sink;
use crate::state::App;

/// Seconds OBS takes to save and load a replay.
pub const SAVE_S: f64 = 0.3;
/// Seconds OBS takes to switch the program scene (and seek a held replay).
pub const SWITCH_S: f64 = 0.1;
/// Seconds OBS takes to write a clip.
pub const CLIP_S: f64 = 1.5;

/// The app on Rune's runtime with its real poll (`dispatch::poll`, every update path) but an empty
/// view: hours of meet in a test, where drawing the window each second would only cost time.
pub fn headless(app: App) -> rune::Runtime<App> {
    fn blank(_: &App, _: &mut rune::Cx<App>) -> rune::El {
        rune::col()
    }
    let mut rt = rune::Runtime::new(app, blank, (1440.0, 900.0), rune::Env { system_dark: true, scale: 1.0 });
    rt.poll = Some(crate::dispatch::poll);
    rt.frame(0.0);
    rt
}

pub struct Script {
    /// Answers waiting for their time: (Rune clock, update).
    due: Vec<(f64, Update)>,
    /// Where the clip files are written; `None`: clips are answered `ClipFailed`.
    clip_dir: Option<PathBuf>,
    pub clips: u32,
    pub replays: u32,
    /// The footage the crate reports for each replay, in milliseconds.
    pub footage_ms: u32,
    /// The poll time given to the last [`Script::step`].
    prev: Option<f64>,
}

impl Script {
    pub fn new(clip_dir: Option<PathBuf>) -> Script {
        Script { due: Vec::new(), clip_dir, clips: 0, replays: 0, footage_ms: 11_000, prev: None }
    }

    /// Answers waiting (tests that bound the app's memory count them too).
    pub fn waiting(&self) -> usize {
        self.due.len()
    }

    fn later(&mut self, at: f64, updates: impl IntoIterator<Item = Update>) {
        for u in updates {
            self.due.push((at, u));
        }
    }

    fn answer(&mut self, cmd: &Cmd, now: f64) {
        let window = Update::ReplayWindow { footage_ms: self.footage_ms };
        match cmd {
            Cmd::Scene(s) => self.later(now + SWITCH_S, [Update::ProgramScene(s.name().into())]),
            Cmd::SaveReplay(ask) if ask.hold => {
                // A file name in the test's own folder: the app prunes old replay clips by name.
                self.replays += 1;
                let clip = self.clip_dir.as_ref().map_or_else(|| format!("SD replay {}.mkv", self.replays), |d| d.join(format!("SD replay {}.mkv", self.replays)).display().to_string());
                self.later(now + SAVE_S, [Update::ReplayClip(clip), Update::ReplayPrepared]);
            }
            Cmd::SaveReplay(_) => self.later(now + SAVE_S, [Update::ProgramScene(ObsScene::Replay.name().into()), window, Update::ReplaySaved]),
            Cmd::ShowReplay => self.later(now + SWITCH_S, [Update::ProgramScene(ObsScene::Replay.name().into()), window, Update::ReplayShown]),
            Cmd::Panic => self.later(now + SWITCH_S, [Update::ProgramScene(ObsScene::Safe.name().into()), Update::PanicDone]),
            Cmd::StartRecord => self.later(now + SWITCH_S, [Update::Record { active: true, path: None }]),
            Cmd::SaveClip => {
                self.clips += 1;
                let answer = match &self.clip_dir {
                    Some(dir) => {
                        let p = dir.join(format!("SD clean {}.mkv", self.clips));
                        match std::fs::write(&p, [7u8; 64]) {
                            Ok(()) => Update::ClipSaved(p.display().to_string()),
                            Err(e) => Update::ClipFailed(e.to_string()),
                        }
                    }
                    None => Update::ClipFailed("Clean recorder not ready".into()),
                };
                self.later(now + CLIP_S, [answer]);
            }
            _ => {}
        }
    }

    /// Call before each frame with the Rune clock that frame's poll will have (`next_poll`). Takes
    /// the commands the app sent since the last call (screenshots dropped), answers each as sent
    /// at the previous call's `next_poll`, and hands the answers due by `next_poll` to the sink so
    /// that poll drains them. Returns the commands.
    pub fn step(&mut self, app: &mut App, next_poll: f64) -> Vec<Cmd> {
        let sent_at = self.prev.replace(next_poll).unwrap_or(next_poll);
        let Some(real) = app.out.real.as_mut() else { return Vec::new() };
        let Sink::Record { sent, .. } = &mut real.sink else { return Vec::new() };
        let cmds: Vec<Cmd> = std::mem::take(sent).into_iter().filter(|c| !matches!(c, Cmd::Screenshot { .. })).collect();
        for c in &cmds {
            self.answer(c, sent_at);
        }
        let (ready, later): (Vec<_>, Vec<_>) = std::mem::take(&mut self.due).into_iter().partition(|(t, _)| *t <= next_poll + 1e-9);
        self.due = later;
        if let Some(Sink::Record { incoming, .. }) = app.out.real.as_mut().map(|r| &mut r.sink) {
            incoming.extend(ready.into_iter().map(|(_, u)| u));
        }
        cmds
    }
}
