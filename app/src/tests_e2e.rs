//! Test-only helper for the overlay end-to-end check: plays the recorded meet through the app
//! (the real poll, Auto on, the simulated OBS answering replays) with a recording sink and writes
//! every overlay message with its playback second to `.frugal-fable/e2e/app-messages.jsonl`.
//! It does nothing unless `SD_DUMP_OVERLAY=1`, so normal test runs write nothing.
//!
//! Besides what the recording does by itself, an operator picks the leaderboard (t=500), results
//! (t=600) and flight intro (t=700) for a few seconds, LiftingCast starts a 600 s break timer at
//! the end (t=895), the operator goes back to Live (t=905) and the platform then has no lifter
//! (t=910). Each line is
//! `{"t": <second>, "msg": <message>}`; decisions are marked `{"t": .., "decided": <lifter id>}`.

use std::cell::RefCell;
use std::io::Write;
use std::time::Duration;

use sd_core::Event;
use sd_liftingcast::{Update, playback};
use sd_model::{Command, Scene};

use crate::state::App;
use crate::tests::runtime;

const FIXTURE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../crates/sd-liftingcast/tests/fixtures/tx-collegiate-state-2026-11-21-15min.jsonl");
const OUT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../.frugal-fable/e2e/app-messages.jsonl");

#[test]
fn dump_overlay_messages_for_the_e2e_check() {
    if std::env::var("SD_DUMP_OVERLAY").as_deref() != Ok("1") {
        return;
    }
    let mut app = App::start();
    app.out.captured = Some(RefCell::new(Vec::new()));
    app.engine.desk.auto = true;
    // As at start in the real window: the pack becomes active and everything is sent once.
    crate::pack::dev_for_scene(&mut app);
    let mut rt = runtime(app);
    let player = playback::open(FIXTURE, None, 1e-9).expect("the fixture opens");
    rt.update(|s, tx| {
        s.lc.rec.path = Some(FIXTURE.into());
        crate::lc_play::begin(s, player, tx.clock());
    });
    let mut lines: Vec<String> = Vec::new();
    let mut last_id: Option<(String, sd_model::Lift, u8)> = None;
    let mut take = |rt: &mut rune::Runtime<App>, t: u64, lines: &mut Vec<String>| {
        if let Some(log) = &rt.state.out.captured {
            for m in log.borrow_mut().drain(..) {
                lines.push(format!("{{\"t\":{t},\"msg\":{m}}}"));
            }
        }
        let last = rt.state.feed.last.as_ref().map(|l| (l.id.clone(), l.lift, l.attempt));
        if last.is_some() && last != last_id {
            lines.push(format!("{{\"t\":{t},\"decided\":\"{}\"}}", last.as_ref().map_or("", |l| l.0.as_str())));
            last_id = last;
        }
    };
    let pick = |rt: &mut rune::Runtime<App>, scene: Scene| rt.update(|s, tx| crate::dispatch::dispatch(s, Event::Command(Command::PickScene(scene)), tx.clock()));
    for t in 0..=920u64 {
        if t <= 890
            && let Some(p) = &rt.state.lc.rec.player
        {
            p.jump_to(Duration::from_secs(t));
        }
        match t {
            500 => pick(&mut rt, Scene::LiveBoard),
            600 => pick(&mut rt, Scene::Results),
            700 => pick(&mut rt, Scene::Flight),
            508 | 608 | 708 | 905 => pick(&mut rt, Scene::Live),
            895 => rt.update(|s, tx| crate::lc::handle_update(s, Update::BreakTimer(Some(600)), tx.clock())),
            910 => rt.update(|s, tx| {
                let mut m = s.meet.clone().expect("a meet");
                m.current_id = None;
                crate::lc::handle_update(s, Update::Meet(m), tx.clock());
            }),
            _ => {}
        }
        rt.frame(1.0);
        take(&mut rt, t, &mut lines);
    }
    let path = std::path::Path::new(OUT);
    std::fs::create_dir_all(path.parent().expect("a folder")).expect("the e2e folder");
    let mut f = std::fs::File::create(path).expect("the dump file");
    for l in &lines {
        writeln!(f, "{l}").expect("written");
    }
    println!("{} lines to {}", lines.len(), path.display());
}
