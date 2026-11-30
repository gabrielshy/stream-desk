//! The Live desk prototype's tokens (`design/prototype/Main.dc.html`), and nothing else.
//!
//! Rune's `Color` is linear sRGB, so each token is the prototype's hex decoded to linear light
//! ahead of time (the hex is in the comment). Use these names; do not add colours here without
//! the design changing first.

use rune::{Color, Family, TextStyle};

const fn rgb(r: f32, g: f32, b: f32) -> Color {
    Color { r, g, b, a: 1.0 }
}

// ---------------------------------------------------------------- surfaces
/// Page background, and the 1px gaps between panels.
pub const BG: Color = rgb(0.003035, 0.003035, 0.003035); // #0A0A0A
/// Panels: top bar, status cells, docks.
pub const PANEL: Color = rgb(0.010330, 0.010330, 0.010330); // #1A1A1A
/// Title strips on docks.
pub const STRIP: Color = rgb(0.015996, 0.015996, 0.015996); // #222222
/// Recessed areas: attempt cells, label bar under the monitor, segmented track.
pub const WELL: Color = rgb(0.005605, 0.005605, 0.005605); // #111111
/// Key (button) face.
pub const KEY: Color = rgb(0.023153, 0.023153, 0.023153); // #2A2A2A
/// The program monitor's frame. The brief asks for a black 16:9 frame.
pub const MONITOR: Color = rgb(0.0, 0.0, 0.0); // #000000

// ---------------------------------------------------------------- lines
/// Key borders, segmented track border, "unknown" light.
pub const BORDER: Color = rgb(0.051269, 0.051269, 0.051269); // #404040
/// Rules between sections, attempt grid lines, the Panic well's edge.
pub const RULE: Color = rgb(0.029557, 0.029557, 0.029557); // #303030

// ---------------------------------------------------------------- text
pub const TEXT: Color = rgb(0.854993, 0.854993, 0.854993); // #EEEEEE
pub const DIM: Color = rgb(0.407240, 0.407240, 0.407240); // #ABABAB

// ---------------------------------------------------------------- signal
/// On air, Panic, the OBS-down banner.
pub const RED: Color = rgb(0.577580, 0.005182, 0.027321); // #C8102E
/// The outline of the scene button on air.
pub const RED_HI: Color = rgb(0.783538, 0.019382, 0.045186); // #E5263C
/// Red text and red lights on dark surfaces.
pub const RED_TEXT: Color = rgb(1.0, 0.102242, 0.124772); // #FF5A63
pub const GREEN: Color = rgb(0.046665, 0.715694, 0.230740); // #3DDC84
pub const AMBER: Color = rgb(0.913099, 0.479320, 0.046665); // #F5B83D

// ---------------------------------------------------------------- shape
pub const RADIUS: f32 = 3.0;
/// Horizontal padding every panel uses.
pub const PAD: f32 = 14.0;
/// Side docks (Now, Controls). The Program dock takes the rest.
pub const SIDE_DOCK_W: f32 = 360.0;

// ---------------------------------------------------------------- type
/// Registered in `main.rs` from `assets/fonts/`: the sans and mono slots.
pub const SANS_FAMILY: &str = "IBM Plex Sans";
pub const MONO_FAMILY: &str = "IBM Plex Mono";

/// IBM Plex Sans at `size` and `weight` (400, 500, 600, 700), with the prototype's 1.4 line
/// height and tabular figures.
pub const fn sans(size: f32, weight: f32) -> TextStyle {
    TextStyle::new(size, weight).family(Family::Named(SANS_FAMILY)).lh(size * 1.4).features("'tnum' 1")
}

/// IBM Plex Mono (400, 500) for clocks, weights and log times.
pub const fn mono(size: f32, weight: f32) -> TextStyle {
    TextStyle::new(size, weight).family(Family::Named(MONO_FAMILY)).lh(size * 1.4)
}

/// The same face with a set line height in points (headlines at 1.15, clocks at 1).
pub const fn tight(style: TextStyle, line_height: f32) -> TextStyle {
    style.lh(line_height)
}
