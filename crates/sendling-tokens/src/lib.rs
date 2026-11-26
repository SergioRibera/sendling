//! Sendling design tokens.
//!
//! Generated at build time from `tokens.json` (DTCG format), the single
//! source shared with the website and design files. Use [`Theme`] (with
//! [`LIGHT`] / [`DARK`]) for UI colours; the [`color`] primitives are for the
//! rare cases a role does not cover (the logo, illustrations).
//!
//! ```
//! use sendling_tokens::{DARK, LIGHT, space};
//!
//! let theme = if true { DARK } else { LIGHT };
//! assert_eq!(theme.accent.to_hex(), "#F2552C");
//! assert_eq!(space::S4, 16.0);
//! ```

#![no_std]

extern crate std;

include!(concat!(env!("OUT_DIR"), "/tokens.rs"));

/// An sRGB colour, 8 bits per channel.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Rgb {
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

impl Rgb {
    #[must_use]
    pub const fn new(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b }
    }

    /// `0xRRGGBB`.
    #[must_use]
    pub const fn to_u32(self) -> u32 {
        ((self.r as u32) << 16) | ((self.g as u32) << 8) | self.b as u32
    }

    /// `#RRGGBB`, upper case.
    #[must_use]
    pub fn to_hex(self) -> std::string::String {
        std::format!("#{:02X}{:02X}{:02X}", self.r, self.g, self.b)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn brand_values_match_the_logo() {
        assert_eq!(color::brand::EMBER.to_hex(), "#F2552C");
        assert_eq!(color::brand::INK.to_u32(), 0x0016_171C);
        assert_eq!(LIGHT.logo_receiver, color::brand::INK);
        assert_eq!(DARK.logo_receiver, color::brand::PAPER);
    }

    #[test]
    #[expect(clippy::float_cmp, reason = "the values are exact literals")]
    fn references_resolve() {
        assert_eq!(LIGHT.accent_fill, color::brand::EMBER_DEEP);
        assert_eq!(DARK.bg, color::neutral::N900);
        assert_eq!(font::FAMILY_UI, "Figtree");
        assert_eq!(font::size::XXL, 32.0);
        assert_eq!(motion::BASE.as_millis(), 200);
        assert_eq!(motion::EASE_STANDARD, [0.2, 0.0, 0.0, 1.0]);
    }
}

/// The README examples, compiled as doc tests.
#[cfg(doctest)]
#[doc = include_str!("../README.md")]
struct ReadmeDoctests;
