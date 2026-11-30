//! The Controls dock: Auto, Replay, Hide graphics, Break, the Timer of a scene that can take one,
//! the Audio section (Mute stream, and the watched inputs with a meter, a fader nudge and a Mute
//! toggle each), and Panic in its recessed well. While Panic is on, the dock turns red and offers
//! Return to live, then Confirm or Stay on the slate.

use rune::{ClipboardContent, Cursor, El, Key, KeyEvent, ScrollSpec, Tx, col, row, text_input};
use sd_model::{Command, Link, Panic};

use crate::hotkeys::{Action, badge};
use crate::state::App;
use crate::theme::{self, AMBER, BG, BORDER, DIM, GREEN, PAD, RED, RED_TEXT, RULE, STRIP, TEXT, WELL};
use crate::ui::widgets::{Choice, Handler, KeyLook, KeySize, Segment, dock, fact_row, kbd, key_button, key_button_tx, label, level_meter, press, segmented, segmented_by, segmented_disabled, title_strip};

/// The key of the "Add timer" minutes field; `keys.rs` leaves the hotkeys alone while it has focus.
pub const TIMER_FIELD: &str = "timer-minutes";
/// The minutes field takes 1 to this many minutes (3 hours).
const TIMER_MAX_MIN: u32 = 180;

/// A countdown as `mm:ss`, or `h:mm:ss` from an hour up.
pub fn mmss(secs: u32) -> String {
    let (h, m, s) = (secs / 3600, secs / 60 % 60, secs % 60);
    if h > 0 { format!("{h}:{m:02}:{s:02}") } else { format!("{m:02}:{s:02}") }
}

/// The minutes typed in the field, if they are a whole number from 1 to 180.
fn typed_minutes(app: &App) -> Option<u32> {
    app.timer_minutes.text.parse::<u32>().ok().filter(|m| (1..=TIMER_MAX_MIN).contains(m))
}

/// "Add" and Enter in the field: sets the typed timer and empties the field.
fn add_typed(app: &mut App, tx: &mut Tx) {
    if let Some(m) = typed_minutes(app) {
        app.timer_minutes.clear();
        press(app, Command::SetTimer { seconds: m * 60 }, tx);
    }
}

/// Whether `insert` may go into the field in place of its selection: digits only, at most three.
fn fits(app: &App, insert: &str) -> bool {
    let kept = app.timer_minutes.text.len() - app.timer_minutes.selected().len();
    !insert.is_empty() && insert.chars().all(|c| c.is_ascii_digit()) && kept + insert.len() <= 3
}

/// Keys in the minutes field before its editor: digits that fit go in, other characters are
/// dropped (so R and H never reach the hotkeys) and Esc leaves the field without arming Panic.
fn field_key(app: &mut App, ev: &KeyEvent, tx: &mut Tx) -> bool {
    match &ev.key {
        Key::Text(t) => !fits(app, t),
        Key::Escape => {
            tx.blur();
            true
        }
        _ => false,
    }
}

/// A paste keeps only its digits, and only if they fit.
fn field_paste(app: &mut App, content: &ClipboardContent, _: &mut Tx) -> bool {
    let digits: String = content.text().chars().filter(char::is_ascii_digit).collect();
    if fits(app, &digits) {
        app.timer_minutes.insert(&digits);
    }
    true
}

fn auto_section(app: &App) -> El {
    let d = &app.engine.desk;
    let text = match (d.auto, d.auto_paused) {
        (true, true) => "Paused for this scene until the next lifter is called.",
        (true, false) => "Scenes and replays follow the meet.",
        (false, _) => "Graphics still update. Scenes stay where you put them.",
    };
    let mut name = row().gap(10.0).center_y().child(label("Auto", theme::sans(18.0, 600.0), TEXT).a11y_hidden());
    if let Some(k) = badge(app, Action::Auto) {
        name = name.child(kbd(&k, TEXT));
    }
    col()
        .key("auto")
        .gap(6.0)
        .pb(12.0)
        .border_sides([0.0, 0.0, 1.0, 0.0], RULE)
        .child(
            row()
                .w_full()
                .gap(12.0)
                .center_y()
                .justify_between()
                .child(name)
                .child(segmented(
                    "auto-switch",
                    "Auto",
                    &[
                        Segment { name: "Off", selected: !d.auto, cmd: Command::SetAuto(false), on_bg: TEXT },
                        Segment { name: "On", selected: d.auto, cmd: Command::SetAuto(true), on_bg: GREEN },
                    ],
                )),
        )
        .child(label(text, theme::sans(13.0, 400.0), DIM).key("auto-text").wrap())
}

/// The scene on air can take a timer and Panic is off: the Timer section shows.
pub fn timer_slot(app: &App) -> bool {
    let d = &app.engine.desk;
    d.scene.has_timer() && !d.panic.is_on()
}

/// Break: one key. It puts Back shortly on air with no timer, and reads "End break" while a
/// break is on.
fn break_key(app: &App, size: KeySize) -> El {
    let hint = badge(app, Action::Break);
    if app.engine.on_break() {
        key_button("break", "End break", KeyLook { bg: TEXT, fg: BG, border: Some(theme::BORDER) }, size, Command::EndBreak, hint.as_deref(), Some(true))
    } else {
        key_button("break", "Break", KeyLook::PLAIN, size, Command::StartBreak { minutes: 0 }, hint.as_deref(), Some(false))
    }
}

/// The Timer section, for a scene that can take one: "Add timer" with presets and a minutes
/// field, or the running countdown with -1 min, +1 min and Remove timer. Each is a heading line
/// over one row of keys, so the dock still fits a 1280x720 window with Panic in view.
fn timer_section(app: &App, compact: bool) -> El {
    let d = &app.engine.desk;
    let key_h = if compact { 44.0 } else { 48.0 };
    let step = KeySize { min_h: key_h, style: theme::sans(14.0, 500.0) };
    let s = col().key("timer").w_full().gap(if compact { 6.0 } else { 8.0 }).pt(12.0).border_sides([1.0, 0.0, 0.0, 0.0], RULE);
    let heading = |text: &str, note: &str| {
        row()
            .w_full()
            .gap(8.0)
            .center_y()
            .justify_between()
            .child(label(text, theme::sans(15.0, 600.0), TEXT).role("heading").level(3))
            .child(label(note, theme::sans(13.0, 400.0), DIM).truncate().shrink())
    };
    match d.timer_left {
        Some(left) => {
            let adjust = |key: &str, name: &str, spoken: &str, minutes: i32| {
                key_button(key, name, KeyLook::PLAIN, step, Command::AdjustTimer { minutes }, None, None).label(spoken).w(56.0).px(0.0)
            };
            let time = mmss(left);
            // h:mm:ss takes a smaller face to stay inside the row.
            let face = if left >= 3600 { theme::tight(theme::mono(22.0, 500.0), 28.0) } else { theme::tight(theme::mono(28.0, 500.0), 34.0) };
            s.child(heading("Timer", "Counts down on the overlay")).child(
                row()
                    .w_full()
                    .gap(6.0)
                    .center_y()
                    .child(adjust("timer-minus", "-1 min", "One minute less", -1))
                    .child(
                        row()
                            .key("timer-clock")
                            .role("timer")
                            .label(format!("{}, {time} left", d.scene.label()))
                            .grow(1.0)
                            .shrink()
                            .min_w(0.0)
                            .justify_center()
                            .child(label(time.clone(), face, TEXT).a11y_hidden()),
                    )
                    .child(adjust("timer-plus", "+1 min", "One minute more", 1))
                    .child(key_button("timer-remove", "Remove timer", KeyLook::PLAIN, step, Command::ClearTimer, None, None).w(100.0).px(0.0)),
            )
        }
        None => {
            let mut keys = row().w_full().gap(6.0).center_y();
            for m in [5, 10, 15] {
                let size = KeySize { min_h: key_h, ..KeySize::PRESET };
                keys = keys.child(
                    key_button(&format!("timer-{m}"), &format!("{m} min"), KeyLook::PLAIN, size, Command::SetTimer { seconds: m * 60 }, None, None)
                        .px(0.0)
                        .grow(1.0)
                        .shrink()
                        .min_w(0.0),
                );
            }
            let field = text_input(&app.timer_minutes, theme::mono(15.0, 400.0))
                .single_line()
                .key(TIMER_FIELD)
                .label("Minutes, 1 to 180")
                .color(TEXT)
                .caret(TEXT, TEXT.alpha(0.25))
                .placeholder("min", DIM)
                .w(60.0)
                .min_h(key_h)
                .px(10.0)
                // A field's text sits at its top: padding centres it in the key row.
                .py((key_h - 21.0) / 2.0)
                .radius(theme::RADIUS)
                .fill(WELL)
                .border(1.0, BORDER)
                .focus_ring(2.0, 2.0, TEXT)
                .on_edit(|a: &mut App| &mut a.timer_minutes)
                .on_input_key(field_key)
                .on_input_paste(field_paste)
                .on_submit(add_typed);
            let add: Option<Handler> = typed_minutes(app).map(|_| add_typed as Handler);
            keys = keys.child(field).child(key_button_tx("timer-add", "Add", KeySize { min_h: key_h, ..KeySize::SMALL }, add).w(52.0).px(0.0));
            s.child(heading("Add timer", "Or type minutes, 1 to 180")).child(keys)
        }
    }
}

/// Watched inputs the Audio section lists; the rest are on the OBS tab.
pub const AUDIO_ROWS: usize = 3;
/// Height of an input row's keys.
const AUDIO_ROW_H: f32 = 28.0;

/// What an input row's key does when pressed.
type RowPress = Box<dyn Fn(&mut App, &mut Tx)>;

/// A small key of an input row: hover and press tints when `on` is given, else dim and disabled.
fn row_key(key: String, name: String, face: El, w: f32, look: KeyLook, on: Option<RowPress>) -> El {
    let mut b = row().key(key).role("button").label(name).w(w).h(AUDIO_ROW_H).center().radius(theme::RADIUS).fill(look.bg).child(face.a11y_hidden());
    if let Some(c) = look.border {
        b = b.border(1.0, c);
    }
    match on {
        Some(f) => b.focusable(true).focus_ring(2.0, 2.0, TEXT).cursor(Cursor::Pointer).hover(TEXT.alpha(0.07)).press(TEXT.alpha(0.12)).on_press_tx(move |a: &mut App, tx: &mut Tx| f(a, tx)),
        None => b.disabled(true),
    }
}

/// A fader as the readout shows it: whole dB, "-inf" at the bottom, "-" when not known.
fn volume_text(db: Option<f32>) -> String {
    match db {
        None => "-".into(),
        Some(d) if d <= -99.5 => "-inf".into(),
        Some(d) => format!("{:.0} dB", d.round() + 0.0),
    }
}

/// One watched input: name, meter, fader nudge (- readout +) and its own Mute toggle.
fn audio_row(i: usize, l: &sd_obs::AudioLevel) -> El {
    use crate::audio::{VOLUME_STEP_DB, nudged};
    let nudge = |step: i32, glyph: &str, spoken: &str| {
        let can = l.volume_db.and_then(|v| nudged(v, step * VOLUME_STEP_DB)).is_some();
        let input = l.input.clone();
        let on: Option<RowPress> = can.then(|| Box::new(move |a: &mut App, tx: &mut Tx| crate::audio::nudge_volume(a, &input, step, tx.clock())) as RowPress);
        let face = label(glyph, theme::mono(14.0, 500.0), if can { TEXT } else { BORDER });
        row_key(format!("audio-vol-{i}-{}", if step < 0 { "down" } else { "up" }), format!("{} {spoken}", l.input), face, 24.0, KeyLook::PLAIN, on)
    };
    let input = l.input.clone();
    let (mute_look, mute_name) = if l.muted { (KeyLook { bg: AMBER, fg: BG, border: None }, "Muted") } else { (KeyLook::PLAIN, "Mute") };
    let mute = row_key(
        format!("audio-mute-{i}"),
        format!("Mute {}", l.input),
        label(mute_name, theme::sans(13.0, 600.0), mute_look.fg),
        56.0,
        mute_look,
        Some(Box::new(move |a: &mut App, tx: &mut Tx| crate::audio::toggle_input_mute(a, &input, tx.clock()))),
    )
    .checked(l.muted);
    let volume = volume_text(l.volume_db);
    let spoken = format!("{}: {}, volume {volume}", l.input, if l.muted { "muted".to_string() } else { format!("{:.0} dB", l.peak_db) });
    row()
        .key(format!("audio-row-{i}"))
        .role("listitem")
        .label(spoken)
        .w_full()
        .gap(8.0)
        .center_y()
        .child(label(l.input.clone(), theme::sans(14.0, 400.0), TEXT).truncate().grow(1.0).shrink().min_w(0.0).a11y_hidden())
        .child(level_meter((!l.muted).then_some(l.peak_db), 40.0, 8.0))
        .child(
            row()
                .gap(2.0)
                .center_y()
                .child(nudge(-1, "-", "volume down 3 dB"))
                .child(row().key(format!("audio-vol-{i}")).w(50.0).justify_center().a11y_hidden().child(label(volume, theme::mono(13.0, 400.0), if l.volume_db.is_some() { TEXT } else { DIM })))
                .child(nudge(1, "+", "volume up 3 dB")),
        )
        .child(mute)
}

/// The Audio section: the audio check's words, Mute stream, and the first [`AUDIO_ROWS`]
/// watched inputs. Without OBS the controls are disabled and the rows say why.
fn audio_section(app: &App, compact: bool) -> El {
    let a = &app.audio;
    let state = crate::audio::state(app);
    let can = crate::audio::can_control(app);
    let on = a.quick.stream;
    let note_color = match state.link() {
        Link::Warn => AMBER,
        Link::Down => RED_TEXT,
        _ => DIM,
    };
    let mut s = col().key("audio").w_full().gap(if compact { 6.0 } else { 8.0 }).pt(12.0).border_sides([1.0, 0.0, 0.0, 0.0], RULE).child(
        row()
            .w_full()
            .gap(8.0)
            .center_y()
            .justify_between()
            .child(label("Audio", theme::sans(15.0, 600.0), TEXT).role("heading").level(3))
            .child(label(state.words(), theme::sans(13.0, 500.0), note_color).key("audio-state").truncate().shrink()),
    );
    let mut name = row().gap(10.0).center_y().child(label("Mute stream", theme::sans(14.0, 400.0), if can { TEXT } else { DIM }).a11y_hidden());
    if let Some(k) = badge(app, Action::MuteStream) {
        name = name.child(kbd(&k, if can { TEXT } else { DIM }));
    }
    let options = [Choice { name: "Off", selected: !on, on_bg: TEXT }, Choice { name: "On", selected: on, on_bg: AMBER }];
    let switch = if can {
        segmented_by("mute-stream", "Mute stream", &options, |a: &mut App, i, tx: &mut Tx| crate::audio::set_stream_mute(a, i == 1, tx.clock()))
    } else {
        segmented_disabled("mute-stream", "Mute stream", &options).description("Needs a connection to OBS (OBS tab).")
    };
    s = s.child(row().w_full().gap(12.0).center_y().justify_between().child(name).child(switch));
    let list = col().key("audio-rows").role("list").label("Watched audio inputs").w_full().gap(4.0);
    let line = |t: String| label(t, theme::sans(13.0, 400.0), DIM);
    let list = if !app.obs_conn.connected() {
        list.child(line("OBS is not connected.".into()))
    } else if !a.reported {
        list.child(line("Checking.".into()))
    } else {
        let names = crate::audio::watched_names(a);
        let shown: Vec<&sd_obs::AudioLevel> = a.levels.iter().filter(|l| names.contains(&l.input)).collect();
        let mut list = list;
        for (i, l) in shown.iter().take(AUDIO_ROWS).enumerate() {
            list = list.child(audio_row(i, l));
        }
        if shown.len() > AUDIO_ROWS {
            list = list.child(line(format!("{} more on the OBS tab", shown.len() - AUDIO_ROWS)).key("audio-more"));
        }
        list
    };
    s.child(list)
}

/// "Panic cannot reach OBS" and the two steps to do in OBS by hand.
fn manual_steps() -> El {
    col()
        .key("panic-manual")
        .role("alert")
        .padding(6.0)
        .gap(4.0)
        .child(label("Panic cannot reach OBS", theme::sans(18.0, 600.0), RED_TEXT))
        .child(label("Do it by hand:", theme::sans(14.0, 400.0), TEXT))
        .child(label("1. Reopen OBS if it is closed.", theme::sans(14.0, 400.0), TEXT).wrap())
        .child(label("2. In OBS, click the scene SD Safe.", theme::sans(14.0, 400.0), TEXT).wrap())
}

/// Panic in its recess at the bottom of the dock, or the manual steps when OBS is down (or an
/// OBS session is not connected). Panic's hotkey pressed twice still dispatches Panic then
/// (`keys.rs`).
fn panic_well(app: &App) -> El {
    let well = col().key("panic-well").w_full().padding(8.0).radius(theme::RADIUS).fill(BG).border(1.0, RULE);
    if app.panic_reaches_obs() {
        well.child(key_button("panic", "Panic", KeyLook { bg: RED, fg: TEXT, border: None }, KeySize::BIG, Command::Panic, badge(app, Action::Panic).as_deref(), None))
    } else {
        well.child(manual_steps())
    }
}

/// The everyday controls' natural height with the Timer section showing (measured with
/// `--tree`: 377.2). A shorter viewport (1280x720) gets [`compact`] spacing.
pub const CONTROLS_FULL_H: f32 = 378.0;

fn controls_body(app: &App, compact: bool) -> El {
    let d = &app.engine.desk;
    // Compact: Replay and Hide graphics at 44pt (the Small key height) and 6pt gaps.
    let (big, gap) = if compact { (KeySize { min_h: 44.0, ..KeySize::BIG }, 6.0) } else { (KeySize::BIG, 10.0) };
    let (r, h) = (badge(app, Action::Replay), badge(app, Action::Graphics));
    let (r, h) = (r.as_deref(), h.as_deref());
    let replay = if d.replay {
        key_button("replay", "Cancel replay", KeyLook { bg: TEXT, fg: BG, border: Some(theme::BORDER) }, big, Command::Replay, r, Some(true))
    } else {
        key_button("replay", "Replay", KeyLook::PLAIN, big, Command::Replay, r, Some(false))
    };
    let graphics = if d.graphics {
        key_button("graphics", "Hide graphics", KeyLook::PLAIN, big, Command::ToggleGraphics, h, Some(false))
    } else {
        key_button("graphics", "Show graphics", KeyLook { bg: AMBER, fg: BG, border: Some(theme::BORDER) }, big, Command::ToggleGraphics, h, Some(true))
    };
    let mut keys = col().gap(gap).child(auto_section(app)).child(replay).child(graphics).child(break_key(app, big));
    if timer_slot(app) {
        keys = keys.child(timer_section(app, compact));
    }
    keys = keys.child(audio_section(app, compact));
    // The everyday controls scroll if the window is short; Panic stays pinned at the bottom.
    let everyday = col().key("controls-scroll").grow(1.0).min_h(0.0).scroll(ScrollSpec { stick_bottom: false }).child(keys);
    col().key("controls-body").grow(1.0).min_h(0.0).padding(PAD).gap(10.0).child(everyday).child(panic_well(app))
}

fn panic_body(app: &App) -> El {
    let buttons = match app.engine.desk.panic {
        Panic::Confirming => col()
            .gap(8.0)
            .child(key_button("confirm-live", "Confirm", KeyLook { bg: GREEN, fg: BG, border: None }, KeySize { min_h: 64.0, style: theme::sans(18.0, 600.0) }, Command::ConfirmReturn, None, None))
            .child(key_button("stay-slate", "Stay on the slate", KeyLook::PLAIN, KeySize::SMALL, Command::CancelReturn, None, None)),
        _ => col().child(key_button(
            "return-live",
            "Return to live",
            KeyLook { bg: TEXT, fg: BG, border: None },
            KeySize { min_h: 64.0, style: theme::sans(18.0, 600.0) },
            Command::ReturnToLive,
            None,
            None,
        )),
    };
    let mut body = col()
        .key("panic-body")
        .grow(1.0)
        .min_h(0.0)
        .padding(PAD)
        .gap(16.0)
        .child(
            col()
                .gap(4.0)
                .child(label("Panic is on", theme::tight(theme::sans(24.0, 600.0), 24.0 * 1.15), TEXT).role("heading").level(3))
                .child(label("Viewers see the Back shortly slate. The stream is still live.", theme::sans(14.0, 400.0), TEXT).wrap()),
        );
    // OBS reported the Panic did not get through (or is not connected): do it by hand.
    if app.obs_conn.panic_failed || (app.out.real.is_some() && !app.panic_reaches_obs()) {
        body = body.child(col().w_full().padding(8.0).radius(theme::RADIUS).fill(BG).border(1.0, RULE).child(manual_steps()));
    }
    body
        .child(
            col()
                .py(12.0)
                .gap(6.0)
                .border_sides([1.0, 0.0, 1.0, 0.0], RULE)
                .child(fact_row("Auto", if app.engine.desk.auto { "On" } else { "Off" }))
                .child(fact_row("Graphics", if app.engine.desk.graphics { "Shown" } else { "Hidden" }))
                .child(fact_row("Venue microphone", if app.out.obs.mic_muted { "Muted" } else { "Not muted" })),
        )
        .child(row().grow(1.0).min_h(0.0).a11y_hidden())
        .child(
            col().gap(8.0).child(buttons).child(
                label("Auto stays off until you turn it on again. Not sure what happened? Stay on the slate and call whoever set up the stream.", theme::sans(13.0, 400.0), DIM).wrap(),
            ),
        )
}

/// `compact` when the everyday controls' viewport is shorter than [`CONTROLS_FULL_H`].
pub fn controls_dock(app: &App, compact: bool) -> El {
    let panic = app.engine.desk.panic.is_on();
    let (title, fill) = if panic { ("Panic", RED) } else { ("Controls", STRIP) };
    dock("controls", "Controls", title_strip("controls-strip", title, None, fill), if panic { panic_body(app) } else { controls_body(app, compact) })
}
