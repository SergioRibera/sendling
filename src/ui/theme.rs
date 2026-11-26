//! Colours from `sendling-tokens`, as Freya colours, plus the Freya
//! component theme derived from them so built-in inputs, scroll bars and
//! loaders match.

use freya::prelude::*;
use sendling_tokens::Rgb;

pub(crate) use sendling_tokens::{font, radius, space};

use crate::settings::ThemeMode;

/// Freya colour of a token.
const fn color(rgb: Rgb) -> Color {
    Color::from_rgb(rgb.r, rgb.g, rgb.b)
}

/// Every role the UI paints with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Palette {
    pub(crate) dark: bool,
    pub(crate) bg: Color,
    pub(crate) surface: Color,
    pub(crate) raised: Color,
    pub(crate) border: Color,
    pub(crate) border_strong: Color,
    pub(crate) text: Color,
    pub(crate) muted: Color,
    pub(crate) accent: Color,
    pub(crate) accent_text: Color,
    pub(crate) accent_fill: Color,
    pub(crate) on_accent: Color,
    pub(crate) focus: Color,
    pub(crate) success: Color,
    pub(crate) warning: Color,
    pub(crate) danger: Color,
    pub(crate) logo_sender: Color,
    pub(crate) logo_receiver: Color,
}

impl Palette {
    #[must_use]
    pub(crate) const fn new(dark: bool) -> Self {
        let tokens = if dark {
            sendling_tokens::DARK
        } else {
            sendling_tokens::LIGHT
        };
        Self {
            dark,
            bg: color(tokens.bg),
            surface: color(tokens.surface),
            raised: color(tokens.surface_raised),
            border: color(tokens.border),
            border_strong: color(tokens.border_strong),
            text: color(tokens.text),
            muted: color(tokens.text_muted),
            accent: color(tokens.accent),
            accent_text: color(tokens.accent_text),
            accent_fill: color(tokens.accent_fill),
            on_accent: color(tokens.on_accent),
            focus: color(tokens.focus),
            success: color(tokens.success),
            warning: color(tokens.warning),
            danger: color(tokens.danger),
            logo_sender: color(tokens.logo_sender),
            logo_receiver: color(tokens.logo_receiver),
        }
    }

    /// The setting resolved against what the OS prefers: istmo's theme
    /// preference first, the window system's when istmo has no answer.
    #[must_use]
    pub(crate) fn resolve(
        mode: ThemeMode,
        system_dark: Option<bool>,
        preferred: PreferredTheme,
    ) -> Self {
        let dark = match mode {
            ThemeMode::Light => false,
            ThemeMode::Dark => true,
            ThemeMode::System => system_dark.unwrap_or(preferred == PreferredTheme::Dark),
        };
        Self::new(dark)
    }

    /// A tint of `tone` for icon tiles and selected cards.
    #[must_use]
    pub(crate) fn soft(&self, tone: Color) -> Color {
        tone.with_a(if self.dark { 46 } else { 26 })
    }

    /// Hover fill for flat controls.
    #[must_use]
    pub(crate) const fn hover(&self) -> Color {
        if self.dark {
            Color::from_af32rgb(0.06, 255, 255, 255)
        } else {
            Color::from_af32rgb(0.05, 0, 0, 0)
        }
    }

    pub(crate) const fn scrim() -> Color {
        Color::from_af32rgb(0.4, 0, 0, 0)
    }

    /// The Freya theme for built-in components, from the same roles.
    #[must_use]
    pub(crate) fn freya_theme(&self) -> Theme {
        let mut theme = if self.dark {
            dark_theme()
        } else {
            light_theme()
        };
        let colors = &mut theme.colors;
        colors.primary = self.accent_fill;
        colors.secondary = self.soft(self.accent);
        colors.tertiary = self.accent_text;
        colors.success = self.success;
        colors.warning = self.warning;
        colors.error = self.danger;
        colors.background = self.bg;
        colors.surface_primary = self.border;
        colors.surface_secondary = self.surface;
        colors.surface_tertiary = self.raised;
        colors.border = self.border_strong;
        colors.border_focus = self.focus;
        colors.text_primary = self.text;
        colors.text_secondary = self.muted;
        colors.text_placeholder = self.muted;
        colors.text_inverse = self.on_accent;
        colors.text_highlight = self.soft(self.accent);
        colors.focus = self.focus;
        theme
    }
}

/// The palette of the current theme.
#[must_use]
pub(crate) fn use_palette() -> Palette {
    let palette = use_consume::<State<Palette>>();
    *palette.read()
}
