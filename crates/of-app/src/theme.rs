//! Dark theme. FormulaPro's palette (amber accent #FFC92B on greys) moved to a dark surface.

use gpui::{rgb, rgba, Rgba};

pub const ACCENT: u32 = 0xFFC92B;

pub fn bg() -> Rgba { rgb(0x161616) }
pub fn rail() -> Rgba { rgb(0x0f0f0f) }
pub fn panel() -> Rgba { rgb(0x1f1f1f) }
pub fn raised() -> Rgba { rgb(0x282828) }
pub fn hover() -> Rgba { rgb(0x2e2e2e) }
pub fn border() -> Rgba { rgb(0x333333) }
pub fn text() -> Rgba { rgb(0xEEEEEE) }
pub fn dim() -> Rgba { rgb(0xA8A8A8) }
pub fn muted() -> Rgba { rgb(0x737373) }
pub fn accent() -> Rgba { rgb(ACCENT) }
pub fn on_accent() -> Rgba { rgb(0x1a1a1a) }
/// Selected-row tint: accent at low alpha.
pub fn selected() -> Rgba { rgba((ACCENT << 8) | 0x24) }
pub fn danger() -> Rgba { rgb(0xF2726B) }
pub fn ok() -> Rgba { rgb(0x6CCB8F) }
pub fn backdrop() -> Rgba { rgba(0x000000b0) }

/// Source-family tag colours.
pub fn kind_color(kind: &str) -> Rgba {
    match kind {
        "ppg-efb" => rgb(0x5AA9F0),
        "xrite-colordesigner" => rgb(0x6CCB8F),
        "xrite-fm-colorpro" => rgb(0xC792EA),
        "custom" => rgb(ACCENT),
        "customer" => rgb(0xF0A35A),
        _ => muted(),
    }
}

/// A swatch colour, or a neutral placeholder.
pub fn swatch(rgb_value: Option<u32>) -> Rgba {
    rgb_value.map(rgb).unwrap_or(rgb(0x3a3a3a))
}
pub fn clear() -> Rgba { rgba(0x00000000) }
