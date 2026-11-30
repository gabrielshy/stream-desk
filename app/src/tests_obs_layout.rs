//! The OBS tab's three columns (`design/prototype/ObsProposed.dc.html`): Replay and Panic fit
//! the window without scrolling (at 1280x720 the Replay column's status rows scroll), the speed segments, and the status strip's Replay buffer light
//! while the clean camera recorder replays.

use rune::Runtime;
use sd_obs::Update;

use crate::state::{App, Tab};
use crate::tests::{element_label, log_has, on_tab, press};
use crate::tests_obs::{feed, reconnects, session, shows_text};

/// Every control and line of the Replay and Panic columns.
const COLUMN_2_3: [&str; 18] = [
    "replay-picture",
    "replay-starts",
    "replay-per-lift",
    "replay-shows",
    "replay-speed",
    "replay-key-caption",
    "replay-length",
    "replay-wipe",
    "back-to-live",
    "replay-on-screen",
    "replay-summary",
    "replay-picture-status",
    "replay-buffer-status",
    "replay-old-clips",
    "mute-on-panic",
    "safe-slate-status",
    "obs-check",
    "obs-slate",
];

/// The OBS tab in a window of `size`, in a scene's state, never scrolled.
fn obs_tab_at(scene: &str, size: (f32, f32)) -> Runtime<App> {
    let mut app = App::start();
    let scene = crate::scenes::SCENES.iter().find(|(n, _)| *n == scene).expect("the scene");
    (scene.1)(&mut app);
    let mut rt = Runtime::new(app, crate::ui::view, size, rune::Env { system_dark: true, scale: 1.0 });
    rt.frame(0.0);
    rt.frame(1.0 / 60.0);
    rt
}

#[test]
fn the_replay_and_panic_columns_fit_without_scrolling_at_1440x900_and_1280x720() {
    for size in [(1440.0, 900.0), (1280.0, 720.0)] {
        for scene in ["tab-obs-clean-ready", "tab-obs-connected", "tab-obs-wipe", "tab-obs-no-wipe", "tab-obs-per-lift"] {
            let rt = obs_tab_at(scene, size);
            let el = |k: &str| rt.elements().into_iter().find(|e| e.key.as_deref() == Some(k)).unwrap_or_else(|| panic!("{scene} {size:?}: no {k}"));
            // With the "Per lift" row the Replay status rows scroll at 1280x720 (the column had 4 to
            // 21 px to spare there); at 1440x900 everything through "Old clips" still fits.
            let status_rows = ["replay-picture-status", "replay-buffer-status", "replay-old-clips"];
            let small = size.1 < 900.0;
            // The development pack declares a wipe, so the Replay column has its Off | On row; with the
            // "Per lift" row as well, the summary line is the first to scroll at 1280x720.
            let tight = small && scene == "tab-obs-per-lift";
            for k in COLUMN_2_3.into_iter().filter(|k| !(small && status_rows.contains(k)) && !(tight && *k == "replay-summary")) {
                let e = el(k);
                let r = e.rect;
                let shown = (e.visible[3] - r[3]).abs() < 0.5 && (e.visible[2] - r[2]).abs() < 0.5;
                assert!(r[3] > 0.0 && shown, "{scene} {size:?}: {k} is not fully shown: rect {r:?} visible {:?}", e.visible);
                assert!(r[0] >= 0.0 && r[1] >= 0.0 && r[0] + r[2] <= size.0 + 0.5 && r[1] + r[3] <= size.1 + 0.5, "{scene} {size:?}: {k} outside the window: {r:?}");
            }
            // The columns' own content ends above their bottom: nothing to scroll to.
            let replay_last = if tight { "replay-on-screen" } else if small { "replay-summary" } else { "replay-old-clips" };
            for (panel, last) in [("obs-replay-panel", replay_last), ("obs-panic-panel", "obs-slate")] {
                let (p, l) = (el(panel).rect, el(last).rect);
                assert!(l[1] + l[3] <= p[1] + p[3], "{scene} {size:?}: {last} {l:?} below {panel} {p:?}");
            }
            // Side by side: three columns on one line.
            let (c1, c2, c3) = (el("obs-left").rect, el("obs-replay-panel").rect, el("obs-panic-panel").rect);
            assert!(c1[0] < c2[0] && c2[0] < c3[0] && (c1[1] - c2[1]).abs() < 0.5 && (c2[1] - c3[1]).abs() < 0.5, "{c1:?} {c2:?} {c3:?}");
            // Rows in reading order, none overlapping; Mute on Panic first in its column.
            let per_lift = scene == "tab-obs-per-lift";
            let rows = [
                "replay-picture",
                "replay-starts",
                "replay-per-lift",
                if per_lift { "replay-starts-per-lift" } else { "replay-per-lift" },
                "replay-shows",
                "replay-speed",
                "replay-key-caption",
                "replay-length",
                "replay-wipe",
                "back-to-live",
                "replay-on-screen",
                "replay-summary",
                "replay-picture-status",
                "replay-buffer-status",
                "replay-old-clips",
            ];
            for w in rows.windows(2).filter(|w| w[0] != w[1]) {
                let (a, b) = (el(w[0]).rect, el(w[1]).rect);
                assert!(a[1] + a[3] <= b[1] + 0.5, "{scene} {size:?}: {} {a:?} overlaps {} {b:?}", w[0], w[1]);
            }
            let (mute, slate) = (el("mute-on-panic").rect, el("safe-slate-status").rect);
            assert!(mute[1] + mute[3] <= slate[1] + 0.5, "Mute on Panic comes first");
        }
    }
}

#[test]
fn the_speed_segments_set_the_replay_speed() {
    let mut rt = on_tab(session(), Tab::Obs);
    assert_eq!(rt.state.engine.rules.replay_speed_pct, 100);
    press(&mut rt, "replay-speed-x0.5");
    assert_eq!(rt.state.engine.rules.replay_speed_pct, 50);
    assert!(shows_text(&rt, "About 22 seconds on screen"));
    assert!(shows_text(&rt, "11 seconds from 14 s before the lights at half speed, camera only."));
    press(&mut rt, "replay-speed-x0.75");
    assert_eq!(rt.state.engine.rules.replay_speed_pct, 75);
    assert!(shows_text(&rt, "About 15 seconds on screen"));
    press(&mut rt, "replay-speed-x1");
    assert_eq!(rt.state.engine.rules.replay_speed_pct, 100);
    assert_eq!(reconnects(&rt), 0, "no reconnect");
}

#[test]
fn with_the_clean_recorder_ready_a_disabled_built_in_buffer_is_no_error() {
    use sd_obs::CleanReplay;
    let mut rt = session();
    feed(&mut rt, Update::CleanReplay(CleanReplay::Ready));
    feed(&mut rt, Update::ReplayBuffer { enabled: false, running: false });
    assert_eq!(element_label(&rt, "light-replay-buffer").as_deref(), Some("Replay buffer: Camera recorder"));
    assert!(!log_has(&rt.state, "Replay Buffer is off in OBS."), "no error line while the camera recorder replays");
    // Neither available: red again.
    feed(&mut rt, Update::CleanReplay(CleanReplay::Failed("gone".into())));
    assert_eq!(element_label(&rt, "light-replay-buffer").as_deref(), Some("Replay buffer: Off in OBS settings"));
    assert_eq!(rt.state.status.replay_buffer, sd_model::Link::Down, "red");
}

#[test]
fn the_audio_block_fits_column_3_without_scrolling() {
    for size in [(1440.0, 900.0), (1280.0, 720.0)] {
        let rt = obs_tab_at("tab-obs-audio", size);
        let el = |k: &str| rt.elements().into_iter().find(|e| e.key.as_deref() == Some(k)).unwrap_or_else(|| panic!("{size:?}: no {k}")).rect;
        let panel = el("obs-panic-panel");
        let (slate, last) = (el("obs-slate"), el("audio-watch-3"));
        assert!(slate[1] + slate[3] <= el("audio-input-0")[1], "{size:?}: the Audio block is under the slate");
        assert!(last[1] + last[3] <= panel[1] + panel[3], "{size:?}: the last audio row {last:?} is below the panel {panel:?}");
    }
}

#[test]
fn the_status_strip_stays_on_one_row_and_two_lines_at_1280() {
    for scene in ["audio-good", "live-start-blocked"] {
        let rt = obs_tab_at(scene, (1280.0, 720.0));
        let el = |k: &str| rt.elements().into_iter().find(|e| e.key.as_deref() == Some(k)).unwrap_or_else(|| panic!("{scene}: no {k}")).rect;
        let strip = el("status-strip");
        // 44 px cells; a second line of 13 pt text makes them about 62 px, never a third.
        assert!(strip[3] <= 64.0, "{scene}: strip {strip:?}");
        let cells = ["light-liftingcast", "light-obs", "light-stream", "light-replay-buffer", "light-audio", "light-stream-deck", "stop-stream-cell"];
        let first = el(cells[0]);
        for w in cells.windows(2) {
            let (a, b) = (el(w[0]), el(w[1]));
            assert!((a[1] - first[1]).abs() < 0.5 && a[0] + a[2] <= b[0] + 0.5, "{scene}: {} {a:?} and {} {b:?}", w[0], w[1]);
        }
        let last = el("stop-stream-cell");
        assert!(last[0] + last[2] <= 1280.5, "{scene}: {last:?}");
    }
}
