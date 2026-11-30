//! Referee card chips: small flat squares in fixed card colours, each with its letter (R, B, Y) so
//! colour is never the only signal. The card red is a vermilion, not the app's on-air red (which
//! means on air and Panic), so a card is never mistaken for either. These three colours belong to
//! the cards alone and are kept here, not among the desk's tokens in `theme.rs`.

use rune::{Color, El, row};
use sd_model::{Card, Cards};

use crate::theme;
use crate::ui::widgets::label;

const fn rgb(r: f32, g: f32, b: f32) -> Color {
    Color { r, g, b, a: 1.0 }
}

/// Card red (vermilion), linear light.
pub const CARD_RED: Color = rgb(0.775822, 0.095307, 0.027321); // #E4572E
/// Card blue.
pub const CARD_BLUE: Color = rgb(0.043735, 0.223228, 0.672443); // #3B82D6
/// Card yellow.
pub const CARD_YELLOW: Color = rgb(0.887923, 0.539480, 0.029557); // #F2C230
/// A chip's side.
pub const CHIP: f32 = 14.0;

pub fn colour(card: Card) -> Color {
    match card {
        Card::Red => CARD_RED,
        Card::Blue => CARD_BLUE,
        Card::Yellow => CARD_YELLOW,
    }
}

/// "R", "B", "Y".
pub fn letter(card: Card) -> &'static str {
    match card {
        Card::Red => "R",
        Card::Blue => "B",
        Card::Yellow => "Y",
    }
}

/// "Red card", "Blue card", "Yellow card".
pub fn spoken(card: Card) -> &'static str {
    match card {
        Card::Red => "Red card",
        Card::Blue => "Blue card",
        Card::Yellow => "Yellow card",
    }
}

/// One chip: the colour with its letter in near-black (readable on all three colours).
pub fn chip(key: &str, card: Card) -> El {
    row()
        .key(key)
        .size(CHIP, CHIP)
        .radius(2.0)
        .center()
        .fill(colour(card))
        .role("img")
        .label(spoken(card))
        .child(label(letter(card), theme::tight(theme::sans(10.0, 700.0), CHIP), theme::BG).a11y_hidden())
}

/// A referee's chips side by side (none, one or two; three is possible), keyed `<key>-r` etc.
pub fn chips(key: &str, cards: Cards) -> El {
    let mut r = row().key(key).gap(2.0).min_h(CHIP).center();
    for c in cards.list() {
        r = r.child(chip(&format!("{key}-{}", letter(c).to_lowercase()), c));
    }
    r
}
