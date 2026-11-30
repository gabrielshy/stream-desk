//! The Program dock: the monitor of what viewers see, the label bar under it, and one button
//! per scene.
//!
//! The monitor does not redraw the overlay graphics. With OBS connected it shows the latest
//! screenshot of OBS's program output (`obs::poll` asks for them); without one, the safe slate
//! for Break and Panic and a neutral frame otherwise.

use rune::{Align, El, SurfaceFit, col, el, row};
use sd_model::{Command, Scene};

use crate::hotkeys::{Action, badge};
use crate::state::App;
use crate::theme::{self, BORDER, DIM, KEY, MONITOR, PAD, RADIUS, RED, RED_HI, RED_TEXT, RULE, STRIP, TEXT, WELL};
use crate::ui::widgets::{dock, kbd, label, press, title_strip};

/// Scene buttons are at least this wide; the grid fits as many columns as that allows (the
/// prototype's `repeat(auto-fill, minmax(132px, 1fr))`).
const SCENE_MIN_W: f32 = 132.0;
const SCENE_GAP: f32 = 6.0;

/// How many scene columns fit in a Program dock `width` points wide.
pub fn scene_columns(width: f32) -> usize {
    let inner = width - 2.0 * PAD + SCENE_GAP;
    ((inner / (SCENE_MIN_W + SCENE_GAP)).floor() as usize).clamp(1, Scene::ALL.len())
}

/// `scale` is the window's pixels per point: the monitor reports its width in pixels so the
/// screenshots asked for match it (`obs::shot_width`).
fn monitor(app: &App, scale: f32) -> El {
    let obs = app.obs_up();
    let slate = obs && (app.engine.desk.panic.is_on() || app.engine.desk.scene == Scene::Break);
    let frame = col()
        .key("monitor")
        .role("img")
        .aspect_fit(16.0 / 9.0)
        .on_layout(move |a: &mut App, r: [f32; 4]| a.obs_conn.monitor_px = Some(r[2] * scale))
        .self_center()
        .center()
        .fill(MONITOR)
        // Demo: OBS is simulated, nothing is on air, so the monitor is not outlined red.
        .border(2.0, if obs && !app.obs_simulated { RED } else if obs { BORDER } else { RULE });
    // OBS's own program picture, overlay included, inside the 2px border.
    if app.obs_conn.connected()
        && let Some(shot) = &app.obs_conn.frame
    {
        return frame
            .label("Program output from OBS")
            .child(el().key("monitor-frame").pin(Some(2.0), Some(2.0), Some(2.0), Some(2.0)).pixels_fit(shot.pixels(), SurfaceFit::Fit).a11y_hidden());
    }
    match (slate, crate::pack::slate_image(app)) {
        // The image sits inside the 2px border: drawn on the frame itself it would cover it.
        (true, Some(img)) => frame
            .label("Back shortly slate")
            .child(el().pin(Some(2.0), Some(2.0), Some(2.0), Some(2.0)).pixels_fit(img.pixels(), SurfaceFit::Fill).a11y_hidden()),
        (true, None) => frame.label("Back shortly slate").child(label("Back shortly slate", theme::sans(13.0, 400.0), DIM)),
        (false, _) => {
            let line = "Program preview appears when OBS is connected";
            frame.label(line).child(label(line, theme::sans(13.0, 400.0), DIM).a11y_hidden())
        }
    }
}

/// The line under the monitor: the scene on air, and a note on its state.
fn label_bar(app: &App) -> El {
    let d = &app.engine.desk;
    let obs = app.obs_up();
    let on_camera = matches!(d.scene, Scene::Live | Scene::Replay);
    let name = if !obs {
        "Nothing on air"
    } else if d.panic.is_on() {
        "Back shortly (safe slate)"
    } else {
        d.scene.label()
    };
    let note = if !obs {
        "Returns when OBS reconnects"
    } else if d.panic.is_on() {
        "A still image stored in OBS"
    } else if app.stale() && d.scene == Scene::Live {
        "Lifter graphics hidden until data returns"
    } else if !d.graphics && on_camera {
        "Graphics hidden, camera on air"
    } else if d.auto_paused {
        "Auto paused until the next lifter is called"
    } else {
        ""
    };
    // The remaining time beside the scene name while a timer runs.
    let mut scene = row().gap(10.0).center_y().child(label(name, theme::sans(15.0, 600.0), TEXT).key("scene-name"));
    if let (true, false, Some(left)) = (obs, d.panic.is_on(), d.timer_left) {
        let time = super::controls::mmss(left);
        scene = scene.child(label(time.clone(), theme::mono(15.0, 500.0), TEXT).key("scene-timer").role("timer").label(format!("{time} left")));
    }
    row()
        .key("monitor-label")
        .w_full()
        .min_h(34.0)
        .px(PAD)
        .py(4.0)
        .gap(16.0)
        .center_y()
        .justify_between()
        .flex_wrap()
        .fill(WELL)
        .child(scene)
        .child(label(note, theme::sans(13.0, 400.0), DIM).key("monitor-note").align(Align::End))
}

fn scene_button(app: &App, scene: Scene) -> El {
    let on = app.obs_up() && !app.engine.desk.panic.is_on() && app.engine.desk.scene == scene;
    let mut b = row()
        .key(format!("scene-{}", scene.label().to_lowercase().replace(' ', "-")))
        .role("button")
        .label(scene.label())
        .checked(on)
        .min_w(0.0)
        .min_h(48.0)
        .px(10.0)
        .gap(6.0)
        .center_y()
        .justify_between()
        .radius(RADIUS)
        .fill(KEY)
        .border(2.0, if on { RED_HI } else { BORDER })
        .focusable(true)
        .focus_ring(2.0, 2.0, TEXT)
        .cursor(rune::Cursor::Pointer)
        .hover(TEXT.alpha(0.07))
        .press(TEXT.alpha(0.12))
        .on_press_tx(move |a: &mut App, tx: &mut rune::Tx| press(a, Command::PickScene(scene), tx))
        .child(label(scene.label(), theme::sans(14.0, 500.0), TEXT).truncate().shrink().a11y_hidden());
    // "On air" and the scene's hotkey, small, together at the right (Replay and Break share the
    // Replay and Break keys').
    let mut right = row().gap(6.0).center_y();
    if on {
        right = right.child(label("On air", theme::sans(11.0, 700.0), RED_TEXT).a11y_hidden());
    }
    if let Some(k) = badge(app, Action::for_scene(scene)) {
        right = right.child(kbd(&k, DIM));
        b = b.shortcut_hint(k);
    }
    b.child(right)
}

fn scene_grid(app: &App, columns: usize) -> El {
    let mut grid = col().key("scenes").w_full().px(PAD).py(12.0).gap(SCENE_GAP);
    for chunk in Scene::ALL.chunks(columns) {
        // Equal columns per row, so a short last row lines up with the rows above it.
        let mut r = row().w_full().gap(SCENE_GAP).equal_columns(columns);
        for s in chunk {
            r = r.child(scene_button(app, *s));
        }
        grid = grid.child(r);
    }
    grid
}

pub fn program_dock(app: &App, columns: usize, scale: f32) -> El {
    let obs = app.obs_up();
    let (tally_text, tally_fill) = match (obs, app.obs_simulated) {
        (true, false) => ("On air", RED),
        // No OBS session: nothing goes on air. "Demo" only while the demo meet runs.
        (true, true) if app.demo.is_some() => ("Demo", BORDER),
        (true, true) => ("Off air", BORDER),
        (false, _) => ("Off air", BORDER),
    };
    let tally = row()
        .key("tally")
        .px(8.0)
        .py(2.0)
        .radius(2.0)
        .fill(tally_fill)
        .child(label(tally_text, theme::sans(12.0, 700.0), TEXT));
    dock(
        "program",
        "Program",
        title_strip("program-strip", "Program", Some(tally), STRIP),
        col()
            .grow(1.0)
            .min_h(0.0)
            .child(monitor(app, scale))
            .child(label_bar(app))
            .child(row().w_full().min_h(30.0).px(PAD).center_y().fill(STRIP).child(label("Scenes", theme::sans(12.0, 600.0), TEXT).role("heading").level(2)))
            .child(scene_grid(app, columns)),
    )
}
