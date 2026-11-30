//! The top bar: the app's name, the tabs, and the meet at the right.

use rune::{Cursor, El, row};

use crate::state::{App, Tab};
use crate::theme::{self, DIM, PAD, PANEL, TEXT};
use crate::ui::widgets::label;

pub fn topbar(app: &App) -> El {
    let mut tabs = row().key("tabs").role("tablist").label("Tabs").focus_group();
    for tab in Tab::ALL {
        let on = app.tab == tab;
        let mut t = row()
            .key(tab.key())
            .role("tab")
            .label(tab.label())
            .checked(on)
            .min_h(44.0)
            .px(PAD)
            .center_y()
            .focusable(true)
            .focus_ring(2.0, -2.0, TEXT)
            .cursor(Cursor::Pointer)
            .hover(TEXT.alpha(0.05))
            // Switching tabs is view state, not a desk command, so it does not go through `dispatch`.
            // A Hotkeys row still waiting for a key stops waiting.
            .on_press(move |a: &mut App| {
                a.tab = tab;
                a.hotkeys.capture = None;
            })
            .child(label(tab.label(), theme::sans(13.0, if on { 600.0 } else { 500.0 }), if on { TEXT } else { DIM }).a11y_hidden());
        if on {
            t = t.border_sides([0.0, 0.0, 2.0, 0.0], TEXT);
        }
        tabs = tabs.child(t);
    }
    row()
        .key("topbar")
        .w_full()
        .min_h(44.0)
        .px(PAD)
        .gap(24.0)
        .center_y()
        .fill(PANEL)
        .child(label("Stream Desk", theme::sans(14.0, 700.0), TEXT).role("heading").level(1))
        .child(tabs.self_stretch())
        .child(row().grow(1.0).a11y_hidden())
        .child(label(app.meet_title(), theme::sans(13.0, 400.0), DIM).truncate().shrink())
}
