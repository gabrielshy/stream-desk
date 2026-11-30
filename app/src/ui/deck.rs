//! The Stream Deck tab (`design/prototype/StreamDeck.dc.html`): the 5 x 3 key layout showing
//! the live desk's state as the deck's keys would (the scene on air outlined red, Auto green
//! while on, Panic red), the device panel with the link's real status (`deck_link.rs`), how to
//! connect, and the Panic notes. The keys here are a picture of the mapping, not buttons.

use rune::{Color, El, col, row};
use sd_model::{Link, Scene};

use crate::state::App;
use crate::theme::{self, AMBER, BG, BORDER, DIM, GREEN, KEY, RADIUS, RED, RED_HI, RED_TEXT, RULE, TEXT};
use crate::ui::widgets::{FORM_LABEL_W_NARROW, FORM_PAD, form_button, form_panel, form_row, form_row_blank, form_section, label, picker, section_strip, status_line};

/// One key: its face, border, label and an optional second line.
struct Key {
    name: String,
    sub: Option<(String, Color)>,
    bg: Color,
    fg: Color,
    border: Color,
    dashed: bool,
}

impl Key {
    fn plain(name: &str) -> Key {
        Key { name: name.into(), sub: None, bg: KEY, fg: TEXT, border: BORDER, dashed: false }
    }
}

fn scene_key(app: &App, scene: Scene) -> Key {
    let d = &app.engine.desk;
    let on = app.obs_up() && !d.panic.is_on() && d.scene == scene;
    let mut k = Key::plain(scene.label());
    if on {
        k.border = RED_HI;
        k.sub = Some(("On air".into(), RED_TEXT));
    }
    k
}

fn keys(app: &App) -> [Key; 15] {
    let d = &app.engine.desk;
    let auto = if d.auto {
        Key { name: "Auto".into(), sub: Some(("On".into(), BG)), bg: GREEN, fg: BG, border: GREEN, dashed: false }
    } else {
        Key { sub: Some(("Off".into(), DIM)), ..Key::plain("Auto") }
    };
    let replay = if d.replay { Key { name: "Cancel replay".into(), bg: TEXT, fg: BG, ..Key::plain("") } } else { Key::plain("Replay") };
    let graphics = if d.graphics { Key::plain("Hide graphics") } else { Key { name: "Show graphics".into(), bg: AMBER, fg: BG, ..Key::plain("") } };
    let unassigned = Key { name: "Not assigned".into(), sub: None, bg: Color::TRANSPARENT, fg: DIM, border: BORDER, dashed: true };
    let panic = Key {
        name: "Panic".into(),
        sub: Some((if d.panic.is_on() { "Panic is on".into() } else { "Press twice".into() }, TEXT)),
        bg: RED,
        fg: TEXT,
        border: RED,
        dashed: false,
    };
    [
        auto,
        replay,
        graphics,
        unassigned,
        panic,
        scene_key(app, Scene::Live),
        scene_key(app, Scene::LiveBoard),
        scene_key(app, Scene::ComingUp),
        scene_key(app, Scene::Flight),
        scene_key(app, Scene::Starting),
        scene_key(app, Scene::Results),
        scene_key(app, Scene::Thanks),
        Key::plain("Break 5 min"),
        Key::plain("Break 10 min"),
        Key::plain("Break 15 min"),
    ]
}

fn key_face(i: usize, k: Key) -> El {
    let spoken = match &k.sub {
        Some((s, _)) => format!("Key {}: {}, {s}", i + 1, k.name),
        None => format!("Key {}: {}", i + 1, k.name),
    };
    let small = k.dashed;
    let mut face = col()
        .key(format!("deck-key-{}", i + 1))
        .role("img")
        .label(spoken)
        .min_w(0.0)
        .aspect_ratio(1.0)
        .padding(4.0)
        .gap(2.0)
        .center()
        .radius(RADIUS)
        .fill(k.bg)
        .border(2.0, k.border)
        .child(label(k.name, theme::sans(if small { 12.0 } else { 14.0 }, if small { 400.0 } else { 600.0 }), k.fg).wrap().align(rune::Align::Center).a11y_hidden());
    if k.dashed {
        face = face.border_dash(4.0, 3.0);
    }
    if let Some((s, c)) = k.sub {
        face = face.child(label(s, theme::sans(12.0, 700.0), c).a11y_hidden());
    }
    face
}

fn layout(app: &App) -> El {
    let mut grid = col().key("deck-keys").role("group").label("Stream Deck key layout").w_full().max_w(620.0).padding(14.0).gap(10.0).radius(RADIUS).fill(BG).border(1.0, RULE);
    let mut r = row().w_full().gap(10.0).equal_columns(5);
    for (i, k) in keys(app).into_iter().enumerate() {
        r = r.child(key_face(i, k));
        if i % 5 == 4 {
            grid = grid.child(r);
            r = row().w_full().gap(10.0).equal_columns(5);
        }
    }
    let body = col()
        .w_full()
        .child(section_strip("deck-layout-strip", "Key layout"))
        .child(col().w_full().padding(FORM_PAD).child(grid))
        .child(
            col()
                .w_full()
                .max_w(620.0 + 2.0 * FORM_PAD)
                .px(FORM_PAD)
                .pb(FORM_PAD)
                .gap(6.0)
                .child(label("Keys show the same state as the Live desk: the scene on air is outlined in red, Auto is green while it is on.", theme::sans(14.0, 400.0), DIM).wrap()),
        );
    form_panel("deck-left", "Key layout", body, None)
}

fn set_model(app: &mut App, id: &str) {
    app.deck_model = id.to_string();
}

/// The device status: connected while the Stream Desk plugin is connected to this app.
fn status(app: &App) -> (Link, String) {
    match (app.status.stream_deck, app.deck.clients) {
        (Link::Ok, Some(n)) if n > 1 => (Link::Ok, format!("Connected ({n} Stream Deck apps)")),
        (Link::Ok, _) => (Link::Ok, "Connected".into()),
        (_, None) if app.out.server_tried && app.out.server.is_none() => {
            (Link::Down, "Not connected. The local server did not start, so the deck cannot reach this app.".into())
        }
        _ => (Link::Unknown, "Not connected".into()),
    }
}

/// How to connect, only the steps this build can stand behind.
fn how_to(w: f32) -> El {
    let step = |n: &str, text: &str| form_row(n, w, label(text, theme::sans(14.0, 400.0), TEXT).wrap(), false);
    form_section("deck-how")
        .child(step("Step 1", "Install the Stream Desk plugin file in Elgato's Stream Deck software."))
        .child(step("Step 2", "Drag the Stream Desk keys onto the deck."))
        .child(step("Step 3", "The keys light up while this app is running."))
        .child(form_row_blank(
            w,
            label(
                "The plugin is the file com.streamdesk.deck.streamDeckPlugin in the Stream Deck folder that came with Stream Desk. Double-click it to install it.",
                theme::sans(12.0, 400.0),
                DIM,
            )
            .wrap(),
        ))
}

fn device(app: &App) -> El {
    let models: Vec<(String, String)> =
        ["Stream Deck, 15 keys", "Stream Deck Mini, 6 keys", "Stream Deck XL, 32 keys"].iter().map(|m| ((*m).to_string(), (*m).to_string())).collect();
    let w = FORM_LABEL_W_NARROW;
    let body = col()
        .w_full()
        .child(section_strip("deck-device-strip", "Device"))
        .child(
            form_section("deck-device")
                .child(form_row("Status", w, {
                    let (link, text) = status(app);
                    status_line("deck-status", link, &text)
                }, false))
                .child(form_row("Model", w, picker("deck-model", "Model", &app.deck_model, &models, &app.deck_model, set_model), true))
                .child(form_row_blank(w, row().child(form_button("deck-reset", "Reset to the default layout", false, None).description("Keys are placed in the Stream Deck software.")))),
        )
        .child(section_strip("deck-how-strip", "How to connect"))
        .child(how_to(w))
        .child(section_strip("deck-panic-strip", "Panic on the deck"))
        .child(
            form_section("deck-panic")
                .child(form_row("Panic", w, label("Two presses, the same as Esc twice", theme::sans(14.0, 400.0), TEXT).wrap(), false))
                .child(form_row("Return to live", w, label("On the laptop only, with Confirm", theme::sans(14.0, 400.0), TEXT).wrap(), false)),
        );
    form_panel(
        "deck-right",
        "Device and safety",
        body,
        Some("The deck is optional. Every control also works from the Live desk and the keyboard, so the stream runs the same if the deck is unplugged."),
    )
}

pub fn deck_tab(app: &App) -> El {
    row().key("streamdeck").w_full().grow(1.0).min_h(0.0).gap(1.0).child(layout(app).w(0.0).grow(3.0).h_full()).child(device(app).w(0.0).grow(2.0).h_full())
}
