//! Shared pieces of the Stream Desk visual language, for the Live desk and the setup tabs: docks
//! with title strips, keys, the segmented control, status lights, label/value rows, and the
//! setup tabs' form pieces (form rows, text fields, pickers, steppers, small buttons).
//!
//! Every pressable piece takes a [`Command`] and runs it through [`press`] (and so
//! `dispatch`), so the UI never changes the desk any other way.

use rune::{Align, Color, Cursor, El, PopupMenu, ScrollSpec, Shape, TextEdit, TextStyle, Tx, col, el, row, text, text_input};
use sd_core::Event;
use sd_model::{Command, Link};

use crate::dispatch::dispatch;
use crate::state::App;
use crate::theme::{self, BORDER, DIM, GREEN, KEY, PAD, PANEL, RADIUS, RED_TEXT, RULE, STRIP, TEXT, WELL};

/// What every desk button does when pressed: dispatch its command at Rune's clock.
pub fn press(app: &mut App, cmd: Command, tx: &mut Tx) {
    dispatch(app, Event::Command(cmd), tx.clock());
}

/// A line of text in one style and colour.
pub fn label(content: impl Into<String>, style: TextStyle, color: Color) -> El {
    text(content).font(style).color(color)
}

/// Hover and press tints over a key, as the prototype's `brightness(1.14)` and pressed nudge.
fn pressable(e: El) -> El {
    e.hover(TEXT.alpha(0.07)).press(TEXT.alpha(0.12)).focusable(true).focus_ring(2.0, 2.0, TEXT).cursor(Cursor::Pointer)
}

/// The 30pt title strip at the top of a dock: a bold 12pt title, and an optional note or tag at
/// the right.
pub fn title_strip(key: &str, title: &str, right: Option<El>, fill: Color) -> El {
    let mut strip = row()
        .key(key)
        .w_full()
        .min_h(30.0)
        .px(PAD)
        .gap(12.0)
        .center_y()
        .justify_between()
        .fill(fill)
        .child(label(title, theme::sans(12.0, 600.0), TEXT).role("heading").level(2));
    if let Some(r) = right {
        strip = strip.child(r);
    }
    strip
}

/// A dock: a panel with a title strip and a body that takes the rest of its height.
pub fn dock(key: &str, name: &str, strip: El, body: El) -> El {
    col().key(key).role("region").label(name).min_h(0.0).fill(PANEL).child(strip).child(body)
}

/// How a key is painted.
#[derive(Clone, Copy)]
pub struct KeyLook {
    pub bg: Color,
    pub fg: Color,
    /// 1px border; `None` for the borderless keys (Panic, Return to live, Confirm).
    pub border: Option<Color>,
}

impl KeyLook {
    /// The ordinary key: dark face, grey border, light text.
    pub const PLAIN: KeyLook = KeyLook { bg: KEY, fg: TEXT, border: Some(BORDER) };
}

/// A key's size and type.
#[derive(Clone, Copy)]
pub struct KeySize {
    pub min_h: f32,
    pub style: TextStyle,
}

impl KeySize {
    /// Replay, Hide graphics, Panic.
    pub const BIG: KeySize = KeySize { min_h: 56.0, style: theme::sans(18.0, 600.0) };
    /// Timer presets.
    pub const PRESET: KeySize = KeySize { min_h: 48.0, style: theme::sans(15.0, 500.0) };
    /// Timer steps and Remove timer, Stay on the slate.
    pub const SMALL: KeySize = KeySize { min_h: 44.0, style: theme::sans(14.0, 500.0) };
}

/// A keyboard hint drawn in a thin box in the key's own text colour ("R", "Esc Esc").
pub fn kbd(hint: &str, color: Color) -> El {
    row()
        .px(7.0)
        .py(2.0)
        .radius(2.0)
        .border(1.0, color)
        .a11y_hidden()
        .child(label(hint, theme::mono(12.0, 500.0), color))
}

/// A key that runs `cmd`. With a `hint` the label sits left and the hint right (Replay, Panic);
/// without, the label is centred. `pressed` reports a toggle's state to assistive tech.
pub fn key_button(key: &str, name: &str, look: KeyLook, size: KeySize, cmd: Command, hint: Option<&str>, pressed: Option<bool>) -> El {
    pressable(key_face(key, name, look, size, hint, pressed)).on_press_tx(move |a: &mut App, tx: &mut Tx| press(a, cmd, tx))
}

/// A plain [`key_button`] that runs `on` instead of a fixed command (the timer's Add key).
/// `None` draws it with dim text and leaves it disabled.
pub fn key_button_tx(key: &str, name: &str, size: KeySize, on: Option<Handler>) -> El {
    match on {
        Some(f) => pressable(key_face(key, name, KeyLook::PLAIN, size, None, None)).on_press_tx(move |a: &mut App, tx: &mut Tx| f(a, tx)),
        None => key_face(key, name, KeyLook { fg: DIM, ..KeyLook::PLAIN }, size, None, None).disabled(true),
    }
}

/// A key's face: fill, border, label and the optional hint, not yet pressable.
fn key_face(key: &str, name: &str, look: KeyLook, size: KeySize, hint: Option<&str>, pressed: Option<bool>) -> El {
    let mut b = row()
        .key(key)
        .role("button")
        .label(name)
        .w_full()
        .min_h(size.min_h)
        .px(PAD)
        .gap(12.0)
        .center_y()
        .radius(RADIUS)
        .fill(look.bg)
        .child(label(name, size.style, look.fg).a11y_hidden());
    if let Some(c) = look.border {
        b = b.border(1.0, c);
    }
    b = match hint {
        Some(h) => b.justify_between().child(kbd(h, look.fg)).shortcut_hint(h),
        None => b.justify_center(),
    };
    if let Some(on) = pressed {
        b = b.checked(on);
    }
    b
}

/// One option of a [`segmented`] control.
pub struct Segment<'a> {
    pub name: &'a str,
    pub selected: bool,
    pub cmd: Command,
    /// The fill of the selected segment.
    pub on_bg: Color,
}

/// A segmented control: a recessed track with one pressable segment per option. The selected
/// segment takes its own fill and dark text; the rest are dim text on the track.
pub fn segmented(key: &str, name: &str, options: &[Segment<'_>]) -> El {
    let looks: Vec<Choice<'_>> = options.iter().map(|o| Choice { name: o.name, selected: o.selected, on_bg: o.on_bg }).collect();
    let cmds: Vec<Command> = options.iter().map(|o| o.cmd).collect();
    segmented_by(key, name, &looks, move |a: &mut App, i, tx: &mut Tx| {
        if let Some(cmd) = cmds.get(i) {
            press(a, *cmd, tx);
        }
    })
}

/// How one option of [`segmented_by`] looks.
pub struct Choice<'a> {
    pub name: &'a str,
    pub selected: bool,
    pub on_bg: Color,
}

/// [`segmented`] for settings that are not desk commands (Automation rules): `pick` gets the
/// index of the pressed option.
pub fn segmented_by(key: &str, name: &str, options: &[Choice<'_>], pick: impl Fn(&mut App, usize, &mut Tx) + Clone + 'static) -> El {
    segmented_track(key, name, options, false, true, pick)
}

/// [`segmented_by`] whose segments share the row's whole width (the OBS tab's replay speed).
pub fn segmented_fill(key: &str, name: &str, options: &[Choice<'_>], pick: impl Fn(&mut App, usize, &mut Tx) + Clone + 'static) -> El {
    segmented_track(key, name, options, true, true, pick).w_full()
}

/// [`segmented_by`] that cannot be pressed (Mute stream while OBS is not connected): the selected
/// segment on a key fill, every label dim.
pub fn segmented_disabled(key: &str, name: &str, options: &[Choice<'_>]) -> El {
    segmented_track(key, name, options, false, false, |_: &mut App, _, _: &mut Tx| {})
}

fn segmented_track(key: &str, name: &str, options: &[Choice<'_>], fill: bool, enabled: bool, pick: impl Fn(&mut App, usize, &mut Tx) + Clone + 'static) -> El {
    let mut track = row()
        .key(key)
        .role("group")
        .label(name)
        .padding(2.0)
        .gap(2.0)
        .radius(RADIUS)
        .fill(WELL)
        .border(1.0, BORDER)
        .focus_group();
    for (i, seg) in options.iter().enumerate() {
        let pick = pick.clone();
        let (bg, fg) = match (seg.selected, enabled) {
            (true, true) => (seg.on_bg, theme::BG),
            (true, false) => (KEY, DIM),
            (false, _) => (Color::TRANSPARENT, DIM),
        };
        let segment = row();
        let segment = if fill { segment.grow(1.0).shrink().min_w(0.0) } else { segment.min_w(64.0) };
        let segment = segment
            .key(format!("{key}-{}", seg.name.to_lowercase()))
            .role("button")
            .label(seg.name)
            .checked(seg.selected)
            .min_h(40.0)
            .px(10.0)
            .center()
            .radius(2.0)
            .fill(bg)
            .child(label(seg.name, theme::sans(14.0, 600.0), fg).a11y_hidden());
        track = track.child(if enabled { pressable(segment).on_press_tx(move |a: &mut App, tx: &mut Tx| pick(a, i, tx)) } else { segment.disabled(true) });
    }
    track
}

/// The colour of a status light.
pub fn link_color(link: Link) -> Color {
    match link {
        Link::Ok => GREEN,
        Link::Warn => theme::AMBER,
        Link::Down => RED_TEXT,
        Link::Unknown => BORDER,
    }
}

/// One cell of the status strip: a 10pt light, the name, a bold state, an optional mono figure.
pub fn status_light(key: &str, name: &str, link: Link, state: &str, figure: Option<String>) -> El {
    status_light_as(key, name, name, link, state, figure)
}

/// [`status_light`] showing a shorter `shown` name ("Replay" for "Replay buffer"); the spoken
/// label keeps `name`. In a narrow cell the words wrap to a second line, never a third.
pub fn status_light_as(key: &str, name: &str, shown: &str, link: Link, state: &str, figure: Option<String>) -> El {
    let spoken = match &figure {
        Some(f) => format!("{name}: {state}, {f}"),
        None => format!("{name}: {state}"),
    };
    let mut words = row()
        .gaps(0.0, 8.0)
        .flex_wrap()
        .center_y()
        .grow(1.0)
        .shrink()
        .min_w(0.0)
        .child(label(shown, theme::sans(13.0, 400.0), DIM).a11y_hidden())
        .child(label(state, theme::sans(13.0, 600.0), TEXT).a11y_hidden());
    if let Some(f) = figure {
        words = words.child(label(f, theme::mono(13.0, 400.0), TEXT).a11y_hidden());
    }
    status_cell(key, spoken, link).child(words)
}

/// A status-strip cell's frame and light, for [`status_light`] and the Audio cell.
pub fn status_cell(key: &str, spoken: String, link: Link) -> El {
    row()
        .key(key)
        .role("status")
        .label(spoken)
        .grow(1.0)
        .shrink()
        .min_w(0.0)
        .min_h(44.0)
        .px(12.0)
        .py(4.0)
        .gap(8.0)
        .center_y()
        .fill(PANEL)
        .child(el().size(10.0, 10.0).radius(5.0).fill(link_color(link)).a11y_hidden())
}

/// Width of the label column in label/value rows (the prototype's 104px grid column).
pub const LABEL_W: f32 = 104.0;

/// A dim label in a fixed column, then a value that takes the rest of the row.
pub fn label_value(name: &str, value: El) -> El {
    row()
        .w_full()
        .gap(12.0)
        .child(label(name, theme::sans(14.0, 400.0), DIM).w(LABEL_W))
        .child(value.grow(1.0).shrink())
}

/// A label left and a value right, for short facts (the Panic dock's Auto / Graphics rows).
pub fn fact_row(name: &str, value: &str) -> El {
    row()
        .w_full()
        .gap(12.0)
        .justify_between()
        .child(label(name, theme::sans(14.0, 400.0), DIM))
        .child(label(value, theme::sans(14.0, 400.0), TEXT).align(Align::End))
}

// ---------------------------------------------------------------- setup tabs (forms)

/// Horizontal padding on the setup tabs (the prototypes' 20px).
pub const FORM_PAD: f32 = 20.0;
/// Text fields and pickers are at most this wide (the prototypes' `max-width: 420px`).
pub const FIELD_MAX_W: f32 = 420.0;
/// Label column on the left-hand panels (180px) and the right-hand ones (150px).
pub const FORM_LABEL_W: f32 = 180.0;
pub const FORM_LABEL_W_NARROW: f32 = 150.0;

/// A setup panel's section heading: the dock title strip at the setup tabs' padding.
pub fn section_strip(key: &str, title: &str) -> El {
    title_strip(key, title, None, STRIP).px(FORM_PAD)
}

/// A setup panel: a body that scrolls if the window is short, over an optional footer note.
pub fn form_panel(key: &str, name: &str, body: El, footer: Option<&str>) -> El {
    let mut p = col().key(key).role("region").label(name).min_w(0.0).min_h(0.0).fill(PANEL).child(
        col().key(format!("{key}-scroll")).w_full().grow(1.0).min_h(0.0).scroll(ScrollSpec { stick_bottom: false }).child(body),
    );
    if let Some(note) = footer {
        p = p.child(
            row()
                .w_full()
                .px(FORM_PAD)
                .py(12.0)
                .border_sides([1.0, 0.0, 0.0, 0.0], RULE)
                .child(label(note, theme::sans(12.0, 400.0), DIM).wrap().shrink()),
        );
    }
    p
}

/// The rows of one section, with the prototypes' 12px top and 32px bottom padding.
pub fn form_section(key: &str) -> El {
    col().key(key).w_full().pt(12.0).pb(32.0)
}

/// A form row: a dim label in a fixed column, then the control. `hide_label` keeps the visible
/// label out of the accessibility tree when the control carries the same name.
pub fn form_row(name: &str, label_w: f32, control: El, hide_label: bool) -> El {
    let mut l = label(name, theme::sans(14.0, 400.0), DIM).w(label_w);
    if hide_label {
        l = l.a11y_hidden();
    }
    row().w_full().px(FORM_PAD).py(5.0).gap(16.0).center_y().child(l).child(control.grow(1.0).shrink().min_w(0.0))
}

/// A row with an empty label column (the prototypes' button rows and notes).
pub fn form_row_blank(label_w: f32, control: El) -> El {
    row().w_full().px(FORM_PAD).py(5.0).gap(16.0).center_y().child(el().w(label_w).a11y_hidden()).child(control.grow(1.0).shrink().min_w(0.0))
}

/// A single-line text field bound to `edit` in app state; `secure` masks it (passwords).
/// `access` may capture (a row index); wrap such a closure in `rune::edit_access`.
pub fn text_field(key: &str, name: &str, edit: &TextEdit, placeholder: &str, secure: bool, access: impl for<'a> Fn(&'a mut App) -> &'a mut TextEdit + 'static) -> El {
    let mut f = text_input(edit, theme::mono(14.0, 400.0)).single_line();
    if secure {
        f = f.secure();
    }
    f.key(key)
        .label(name)
        .color(TEXT)
        .caret(TEXT, TEXT.alpha(0.25))
        .placeholder(placeholder, DIM)
        .w_full()
        .max_w(FIELD_MAX_W)
        .px(10.0)
        .py(12.0)
        .radius(RADIUS)
        .fill(WELL)
        .border(1.0, BORDER)
        .focus_ring(2.0, 2.0, TEXT)
        .on_edit(access)
}

/// A button's press handler.
pub type Handler = fn(&mut App, &mut Tx);

/// A password field and, when a password is saved, "Forget saved password" beside it (`forget`
/// is its key and handler).
pub fn password_row(field: El, forget: Option<(&str, Handler)>) -> El {
    let mut r = row().w_full().gap(8.0).center_y().flex_wrap().child(field.grow(1.0).shrink().min_w(160.0));
    if let Some((key, on)) = forget {
        r = r.child(form_button(key, "Forget saved password", false, Some(on)));
    }
    r
}

/// A read-only value in a field's frame (the overlay address).
pub fn value_box(key: &str, name: &str, value: &str) -> El {
    row()
        .key(key)
        .role("textbox")
        .label(name)
        .read_only(true)
        .a11y_value(value)
        .grow(1.0)
        .shrink()
        .min_w(0.0)
        .min_h(44.0)
        .px(10.0)
        .center_y()
        .radius(RADIUS)
        .fill(WELL)
        .border(1.0, BORDER)
        .child(label(value, theme::mono(14.0, 400.0), TEXT).truncate().shrink().a11y_hidden())
}

/// The chevron at the right of a picker, drawn as strokes.
fn chevron(color: Color) -> El {
    el().size(12.0, 12.0).shape(Shape::new().stroke(vec![[2.0, 4.0], [6.0, 8.0], [10.0, 4.0]], 1.5, color).view_box(12.0, 12.0)).a11y_hidden()
}

/// A picker: shows the chosen option and opens a pop-up menu of `options` (id, title). With no
/// options it is disabled and shows `shown` dimmed. `pick` gets the chosen id.
pub fn picker(key: &str, name: &str, shown: &str, options: &[(String, String)], selected: &str, pick: fn(&mut App, &str)) -> El {
    picker_tx(key, name, shown, options, selected, move |a, id, _| pick(a, id))
}

/// [`picker`] whose `pick` also gets the handler's `Tx` (for its clock).
pub fn picker_tx(
    key: &str,
    name: &str,
    shown: &str,
    options: &[(String, String)],
    selected: &str,
    pick: impl Fn(&mut App, &str, &mut Tx) + Clone + 'static,
) -> El {
    let enabled = !options.is_empty();
    let b = row()
        .key(key)
        .role("combobox")
        .label(name)
        .a11y_value(shown)
        .w_full()
        .max_w(FIELD_MAX_W)
        .min_h(44.0)
        .px(10.0)
        .gap(8.0)
        .center_y()
        .justify_between()
        .radius(RADIUS)
        .fill(WELL)
        .border(1.0, BORDER)
        .child(label(shown, theme::sans(14.0, 400.0), if enabled { TEXT } else { DIM }).truncate().shrink().a11y_hidden())
        .child(chevron(if enabled { TEXT } else { BORDER }));
    if !enabled {
        return b.disabled(true);
    }
    let options = options.to_vec();
    let selected = selected.to_string();
    let anchor = key.to_string();
    b.focusable(true).focus_ring(2.0, 2.0, TEXT).cursor(Cursor::Pointer).hover(TEXT.alpha(0.05)).on_press_tx(move |_: &mut App, tx: &mut Tx| {
        let menu = PopupMenu::picker(options.iter().map(|(id, t)| (id.clone(), t.clone())), &selected);
        let pick = pick.clone();
        tx.popup_menu(menu, anchor.clone(), move |a: &mut App, picked, tx: &mut Tx| {
            if let Some(id) = picked {
                pick(a, id, tx);
            }
        });
    })
}

/// A small form button (Copy, Test connection); `primary` is the light one (Connect). `on` is
/// `None` for a disabled button, drawn dim and left out of the focus order.
pub fn form_button(key: &str, name: &str, primary: bool, on: Option<fn(&mut App, &mut Tx)>) -> El {
    let (bg, fg, border) = match (primary, on.is_some()) {
        (true, true) => (TEXT, theme::BG, None),
        (_, false) => (KEY, DIM, Some(BORDER)),
        (false, true) => (KEY, TEXT, Some(BORDER)),
    };
    let mut b = row()
        .key(key)
        .role("button")
        .label(name)
        .min_h(44.0)
        .px(if primary { 28.0 } else { 14.0 })
        .center()
        .radius(RADIUS)
        .fill(bg)
        .child(label(name, theme::sans(14.0, if primary { 600.0 } else { 500.0 }), fg).a11y_hidden());
    if let Some(c) = border {
        b = b.border(1.0, c);
    }
    match on {
        Some(f) => pressable(b).on_press_tx(move |a: &mut App, tx: &mut Tx| f(a, tx)),
        None => b.disabled(true),
    }
}

/// A small form button whose press runs a closure (a Hotkeys row's Change, Clear and Swap).
/// `danger` fills it red, as Confirm stop.
pub fn form_button_by(key: &str, name: &str, danger: bool, on: impl Fn(&mut App, &mut Tx) + 'static) -> El {
    let b = row()
        .key(key)
        .role("button")
        .label(name)
        .min_h(44.0)
        .px(14.0)
        .center()
        .radius(RADIUS)
        .fill(if danger { theme::RED } else { KEY })
        .border(1.0, BORDER)
        .child(label(name, theme::sans(14.0, if danger { 600.0 } else { 500.0 }), TEXT).a11y_hidden());
    pressable(b).on_press_tx(move |a: &mut App, tx: &mut Tx| on(a, tx))
}

/// A compact button for a line of text (the Now dock's history Hide and Show): 30px high, 13pt.
pub fn small_button_by(key: &str, name: &str, on: impl Fn(&mut App, &mut Tx) + 'static) -> El {
    let b = row()
        .key(key)
        .role("button")
        .label(name)
        .min_h(30.0)
        .px(10.0)
        .center()
        .radius(RADIUS)
        .fill(KEY)
        .border(1.0, BORDER)
        .child(label(name, theme::sans(13.0, 500.0), TEXT).a11y_hidden());
    pressable(b).on_press_tx(move |a: &mut App, tx: &mut Tx| on(a, tx))
}

/// A light and a sentence: the setup tabs' status lines.
pub fn status_line(key: &str, link: Link, text: &str) -> El {
    row()
        .key(key)
        .role("status")
        .label(text)
        .gap(8.0)
        .center_y()
        .child(el().size(10.0, 10.0).radius(5.0).fill(link_color(link)).a11y_hidden())
        .child(label(text, theme::sans(14.0, 400.0), TEXT).wrap().shrink().a11y_hidden())
}

/// A file check: a green check or a red cross drawn as strokes, then the sentence.
pub fn check_line(ok: bool, text: &str) -> El {
    let shape = if ok {
        Shape::new().stroke(vec![[2.0, 7.5], [5.2, 10.5], [12.0, 3.5]], 2.0, GREEN)
    } else {
        Shape::new().stroke(vec![[3.0, 3.0], [11.0, 11.0]], 2.0, RED_TEXT).stroke(vec![[11.0, 3.0], [3.0, 11.0]], 2.0, RED_TEXT)
    };
    row()
        .role("listitem")
        .label(if ok { format!("Passed: {text}") } else { format!("Failed: {text}") })
        .gap(8.0)
        .center_y()
        .child(el().size(14.0, 14.0).shape(shape.view_box(14.0, 14.0)).a11y_hidden())
        .child(label(text, theme::sans(14.0, 400.0), TEXT).wrap().shrink().a11y_hidden())
}

/// A theme pack finding: Ok as a [`check_line`] (green check), Warning as an amber exclamation
/// mark with amber text, Error as a red cross with red text.
pub fn finding_line(level: sd_theme::Level, text: &str) -> El {
    let (shape, spoken, color) = match level {
        sd_theme::Level::Ok => return check_line(true, text),
        sd_theme::Level::Warning => (
            Shape::new().stroke(vec![[7.0, 2.0], [7.0, 8.5]], 2.0, theme::AMBER).stroke(vec![[7.0, 11.0], [7.0, 12.5]], 2.0, theme::AMBER),
            format!("Warning: {text}"),
            theme::AMBER,
        ),
        sd_theme::Level::Error => (
            Shape::new().stroke(vec![[3.0, 3.0], [11.0, 11.0]], 2.0, RED_TEXT).stroke(vec![[11.0, 3.0], [3.0, 11.0]], 2.0, RED_TEXT),
            format!("Error: {text}"),
            RED_TEXT,
        ),
    };
    row()
        .role("listitem")
        .label(spoken)
        .gap(8.0)
        .center_y()
        .child(el().size(14.0, 14.0).shape(shape.view_box(14.0, 14.0)).a11y_hidden())
        .child(label(text, theme::sans(14.0, 400.0), color).wrap().shrink().a11y_hidden())
}

/// A ready-check line: [`check_line`]'s green check, or an amber exclamation mark or a red
/// cross, then the sentence in the normal text colour (the mark carries the state).
pub fn ready_line(key: &str, level: crate::ready::Level, text: &str) -> El {
    use crate::ready::Level;
    let (shape, spoken) = match level {
        Level::Ok => (Shape::new().stroke(vec![[2.0, 7.5], [5.2, 10.5], [12.0, 3.5]], 2.0, GREEN), format!("Ready: {text}")),
        Level::Warn => (
            Shape::new().stroke(vec![[7.0, 2.0], [7.0, 8.5]], 2.0, theme::AMBER).stroke(vec![[7.0, 11.0], [7.0, 12.5]], 2.0, theme::AMBER),
            format!("Warning: {text}"),
        ),
        Level::Error => (
            Shape::new().stroke(vec![[3.0, 3.0], [11.0, 11.0]], 2.0, RED_TEXT).stroke(vec![[11.0, 3.0], [3.0, 11.0]], 2.0, RED_TEXT),
            format!("Not ready: {text}"),
        ),
    };
    row()
        .key(key)
        .role("listitem")
        .label(spoken)
        .gap(8.0)
        .child(el().size(14.0, 14.0).mt(3.0).shape(shape.view_box(14.0, 14.0)).a11y_hidden())
        .child(label(text, theme::sans(14.0, 400.0), TEXT).wrap().grow(1.0).shrink().min_w(0.0).a11y_hidden())
}

/// A horizontal level meter `w` x `h`: a dark track and a fill as long as the level (from
/// `audio::METER_FLOOR_DB` to 0 dBFS), green up to `METER_AMBER_DB`, amber up to `METER_RED_DB`,
/// red above. `None` draws the empty track. Plain rectangles only.
pub fn level_meter(db: Option<f32>, w: f32, h: f32) -> El {
    use crate::audio::{METER_AMBER_DB, METER_RED_DB, meter_fraction};
    let inner = (w - 2.0).max(0.0);
    let level = db.map_or(0.0, meter_fraction);
    let (amber_at, red_at) = (meter_fraction(METER_AMBER_DB), meter_fraction(METER_RED_DB));
    let green = level.min(amber_at);
    let amber = (level.min(red_at) - amber_at).max(0.0);
    let red = (level - red_at).max(0.0);
    let mut track = row().w(w).h(h).padding(1.0).radius(2.0).fill(WELL).border(1.0, BORDER).a11y_hidden();
    for (part, color) in [(green, GREEN), (amber, theme::AMBER), (red, RED_TEXT)] {
        if part > 0.0 {
            track = track.child(el().w((inner * part).round().max(1.0)).h_full().fill(color));
        }
    }
    track
}

/// One -/+ key of a [`stepper`].
fn step_key(key: String, name: String, glyph: &str, enabled: bool, f: impl Fn(&mut App) + 'static) -> El {
    let b = row()
        .key(key)
        .role("button")
        .label(name)
        .size(32.0, 34.0)
        .center()
        .radius(RADIUS)
        .fill(KEY)
        .border(1.0, BORDER)
        .child(label(glyph, theme::mono(16.0, 500.0), if enabled { TEXT } else { BORDER }).a11y_hidden());
    if enabled { pressable(b).on_press(move |a: &mut App| f(a)) } else { b.disabled(true) }
}

/// A whole number with - and + keys, kept within `min..=max`. Arrow keys step it while the
/// number has focus.
pub fn stepper(key: &str, name: &str, value: u32, min: u32, max: u32, set: impl Fn(&mut App, u32) + Clone + 'static) -> El {
    stepper_by(key, name, value, min, max, 1, set)
}

/// [`stepper`] that moves `step` at a time.
pub fn stepper_by(key: &str, name: &str, value: u32, min: u32, max: u32, step: u32, set: impl Fn(&mut App, u32) + Clone + 'static) -> El {
    let step = step.max(1);
    let down = value.saturating_sub(step).max(min);
    let up = value.saturating_add(step).min(max);
    let (set_down, set_up, set_step) = (set.clone(), set.clone(), set);
    row()
        .key(key)
        .gap(2.0)
        .center_y()
        .child(step_key(format!("{key}-minus"), format!("{name}: one less"), "-", value > min, move |a| set_down(a, down)))
        .child(
            row()
                .key(format!("{key}-value"))
                .role("spinbutton")
                .label(name)
                .range_value(f64::from(value), f64::from(min), f64::from(max))
                .range_step(f64::from(step))
                .min_w(48.0)
                .min_h(34.0)
                .px(8.0)
                .center_y()
                .justify_end()
                .radius(RADIUS)
                .fill(WELL)
                .border(1.0, BORDER)
                .focusable(true)
                .focus_ring(2.0, 2.0, TEXT)
                .on_step(move |a: &mut App, delta: i32, _: &mut Tx| {
                    let next = (i64::from(value) + i64::from(delta) * i64::from(step)).clamp(i64::from(min), i64::from(max));
                    set_step(a, u32::try_from(next).unwrap_or(min));
                })
                .child(label(value.to_string(), theme::mono(14.0, 400.0), TEXT).a11y_hidden()),
        )
        .child(step_key(format!("{key}-plus"), format!("{name}: one more"), "+", value < max, move |a| set_up(a, up)))
}
