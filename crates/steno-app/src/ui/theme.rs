//! Design tokens.
//!
//! Colours live here rather than at their point of use so the whole app can be
//! recoloured in one place, and so the keyboard view and the drill screen agree
//! on what "a left-hand key" looks like. That agreement is the point: bank
//! colour is a learning cue, not decoration.
//!
//! Colours are plain `0xRRGGBB` values rather than a toolkit type: the theme is
//! compared (it is part of every screen's view model) and blended, and neither
//! needs a UI framework.

use serde::{Deserialize, Serialize};
use steno_core::Bank;

/// Which palette to draw with.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum ThemeMode {
    #[default]
    Dark,
    Light,
}

impl ThemeMode {
    pub fn label(self) -> &'static str {
        match self {
            ThemeMode::Dark => "Dark",
            ThemeMode::Light => "Light",
        }
    }
}

/// Spacing scale, in points. Using a scale instead of ad-hoc numbers keeps
/// rhythm consistent across screens.
pub const SPACE_XS: f32 = 4.0;
pub const SPACE_SM: f32 = 8.0;
pub const SPACE_MD: f32 = 14.0;
pub const SPACE_LG: f32 = 22.0;

pub const RADIUS: f32 = 6.0;

/// A colour as `0xRRGGBB`.
pub type Colour = u32;

/// The resolved palette for one mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Theme {
    pub bg: Colour,
    pub panel: Colour,
    pub surface: Colour,
    pub raised: Colour,
    pub border: Colour,
    pub text: Colour,
    pub muted: Colour,
    pub accent: Colour,
    /// Left-hand consonants.
    pub left: Colour,
    /// Vowels and the star.
    pub mid: Colour,
    /// Right-hand consonants.
    pub right: Colour,
    pub ok: Colour,
    pub err: Colour,
    pub is_dark: bool,
}

impl Theme {
    pub fn new(mode: ThemeMode) -> Self {
        match mode {
            ThemeMode::Dark => Theme {
                bg: 0x14161a,
                panel: 0x1a1d23,
                surface: 0x23272f,
                raised: 0x2d323c,
                border: 0x333944,
                text: 0xe6e9ef,
                muted: 0x939dad,
                accent: 0x6ea8fe,
                left: 0x6ea8fe,
                mid: 0xf5b13d,
                right: 0x4ecdc4,
                ok: 0x5be08f,
                err: 0xf87171,
                is_dark: true,
            },
            ThemeMode::Light => Theme {
                bg: 0xf6f7fa,
                panel: 0xffffff,
                surface: 0xeceff4,
                raised: 0xdee3eb,
                border: 0xd2d8e1,
                text: 0x1a1d23,
                muted: 0x5c6472,
                accent: 0x2563eb,
                left: 0x2563eb,
                mid: 0xb45309,
                right: 0x0d9488,
                ok: 0x16a34a,
                err: 0xdc2626,
                is_dark: false,
            },
        }
    }

    /// The colour that identifies a steno key's bank.
    pub fn bank(&self, bank: Bank) -> Colour {
        match bank {
            Bank::Left => self.left,
            Bank::Mid => self.mid,
            Bank::Right => self.right,
        }
    }
}

fn channels(c: Colour) -> [u8; 3] {
    [(c >> 16) as u8, (c >> 8) as u8, c as u8]
}

/// Linear interpolation between two colours; `t` of 0 keeps `a`.
pub fn blend(a: Colour, b: Colour, t: f32) -> Colour {
    let t = t.clamp(0.0, 1.0);
    let mix = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
    let ([ar, ag, ab], [br, bg, bb]) = (channels(a), channels(b));
    (mix(ar, br) as u32) << 16 | (mix(ag, bg) as u32) << 8 | mix(ab, bb) as u32
}

/// Rec. 601 luma, 0–255: good enough to decide black-or-white on flat fills.
pub fn luma(c: Colour) -> f32 {
    let [r, g, b] = channels(c);
    0.299 * r as f32 + 0.587 * g as f32 + 0.114 * b as f32
}

/// Text sizes used across screens, so headings stay consistent.
pub mod font {
    pub const DISPLAY: f32 = 34.0;
    pub const HEADING: f32 = 19.0;
    pub const BODY: f32 = 14.0;
    pub const SMALL: f32 = 12.0;
    pub const MONO_LG: f32 = 20.0;
    pub const MONO: f32 = 14.0;
    /// The monospace family; the platform resolves the generic name.
    pub const MONO_FAMILY: &str = "monospace";
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blend_endpoints_and_midpoint() {
        assert_eq!(blend(0x000000, 0xffffff, 0.0), 0x000000);
        assert_eq!(blend(0x000000, 0xffffff, 1.0), 0xffffff);
        assert_eq!(blend(0x000000, 0xfefefe, 0.5), 0x7f7f7f);
    }
}
