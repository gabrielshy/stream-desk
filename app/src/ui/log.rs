//! The activity log under the docks: a time and a plain sentence per line, newest first.

use rune::{El, LiveRegion, col, row};

use crate::state::{App, LOG_LINES};
use crate::theme::{self, DIM, PAD, PANEL, STRIP, TEXT};
use crate::ui::widgets::{label, title_strip};

pub fn activity_log(app: &App) -> El {
    let mut rows = col().key("log-rows").px(PAD).pt(10.0).pb(12.0).gap(4.0).live_region(LiveRegion::Polite);
    for (i, line) in app.engine.desk.log.iter().take(LOG_LINES).enumerate() {
        rows = rows.child(
            row()
                .key(format!("log-{i}"))
                .label(format!("{} {}", line.time, line.text))
                .w_full()
                .gap(16.0)
                .child(label(line.time.clone(), theme::mono(14.0, 400.0), DIM).a11y_hidden())
                .child(label(line.text.clone(), theme::sans(14.0, 400.0), if i == 0 { TEXT } else { DIM }).truncate().shrink().a11y_hidden()),
        );
    }
    col()
        .key("log")
        .role("region")
        .label("Activity log")
        .w_full()
        .fill(PANEL)
        .child(title_strip("log-strip", "Activity log", None, STRIP))
        .child(rows)
}
