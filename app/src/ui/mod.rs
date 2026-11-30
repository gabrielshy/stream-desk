//! The window: top bar, the demo banner while anything is simulated or recorded, then the open
//! tab.

pub mod automation;
pub mod cards;
pub mod controls;
mod deck;
mod hotkeys;
pub mod lifters;
pub mod lifters_evidence;
pub mod lifters_registration;
mod log;
pub mod now;
mod obs;
mod program;
pub mod rehearsal_panel;
pub mod reasons;
pub mod setup;
mod setup_lc;
mod setup_meet;
mod status;
mod topbar;
pub mod widgets;

use rune::{Cx, El, col, row};

use crate::state::{App, Tab};
use crate::theme::{BG, SIDE_DOCK_W};

/// The Program dock's width at the default window size, used until the first layout reports it.
const PROGRAM_W_DEFAULT: f32 = 1440.0 - 2.0 * SIDE_DOCK_W - 2.0;

pub fn view(app: &App, cx: &mut Cx<App>) -> El {
    let body = match app.tab {
        Tab::Live => live_desk(app, cx),
        Tab::Setup => setup::setup_tab(app),
        Tab::Lifters => lifters::lifters_tab(app),
        Tab::Automation => automation::automation_tab(app),
        Tab::Obs => obs::obs_tab(app),
        Tab::StreamDeck => deck::deck_tab(app),
        Tab::Hotkeys => hotkeys::hotkeys_tab(app),
    };
    // A theme pack zip dropped anywhere on the window is imported, as "Upload theme zip" does.
    let mut root = col()
        .key("root")
        .w_full()
        .h_full()
        .gap(1.0)
        .fill(BG)
        .on_drop_files(|a: &mut App, files, _| {
            if let Some(zip) = files.first() {
                crate::pack::upload(a, zip.clone());
            }
        })
        .accepts_extensions(&["zip"])
        .child(topbar::topbar(app));
    if crate::rehearsal::on_air(app) {
        root = root.child(status::on_air_banner());
    } else if app.demo.is_some() || app.lc.rec.playing() || app.obs_simulated {
        root = root.child(status::demo_banner(app));
    }
    root.child(body)
}

fn live_desk(app: &App, cx: &mut Cx<App>) -> El {
    let program_w = cx.layout_size("program").map_or(PROGRAM_W_DEFAULT, |[w, _]| w);
    let compact = cx.layout_size("controls-scroll").is_some_and(|[_, h]| h < controls::CONTROLS_FULL_H);
    // The Now dock's body height does not depend on its content, so this does not flip-flop.
    let now_compact = cx.layout_size("now-main").is_some_and(|[_, h]| h < now::NOW_FULL_H);
    let docks = row()
        .key("docks")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .gap(1.0)
        .child(now::now_dock(app, now_compact).w(SIDE_DOCK_W))
        .child(program::program_dock(app, program::scene_columns(program_w), cx.env().scale).grow(1.0).shrink())
        .child(controls::controls_dock(app, compact).w(SIDE_DOCK_W));
    let mut desk = col().key("live-desk").w_full().grow(1.0).min_h(0.0).gap(1.0);
    if app.obs_not_running() {
        desk = desk.child(status::obs_banner());
    }
    desk = desk.child(status::status_strip(app));
    if let Some(bar) = status::start_check(app) {
        desk = desk.child(bar);
    }
    // A rehearsal or the demo meet: the Rehearsal panel shares the log's strip (`hand.rs`).
    let bottom = if app.demo.is_some() {
        let short = cx.layout_size("live-desk").is_some_and(|[_, h]| h < 700.0);
        let h = if short { rehearsal_panel::PANEL_H_SHORT } else { rehearsal_panel::PANEL_H };
        row()
            .key("desk-bottom")
            .w_full()
            .h(h)
            .gap(1.0)
            .child(log::activity_log(app).w(0.0).grow(2.0).min_w(0.0).h_full())
            .child(rehearsal_panel::panel(app, h).w(0.0).grow(3.0))
    } else {
        log::activity_log(app)
    };
    desk.child(docks).child(bottom)
}
