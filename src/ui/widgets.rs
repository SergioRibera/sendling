//! The styled primitives every screen is built from.

use freya::icons::lucide;
use freya::prelude::*;

use super::theme::{Palette, font, radius, space, use_palette};

/// A Lucide icon.
#[derive(Clone, PartialEq)]
pub(crate) struct Glyph {
    name: &'static str,
    svg: Bytes,
}

macro_rules! glyphs {
    ($($name:ident),* $(,)?) => {
        impl Glyph {
            $(
                #[must_use]
                pub(crate) fn $name() -> Self {
                    Self { name: stringify!($name), svg: lucide::$name() }
                }
            )*
        }
    };
}

glyphs!(
    upload,
    download,
    file,
    file_text,
    folder,
    image,
    link,
    external_link,
    copy,
    eye,
    eye_off,
    chevron_down,
    pencil,
    wifi,
    wifi_off,
    ethernet_port,
    bluetooth,
    bluetooth_off,
    sliders_horizontal,
    tablet,
    smartphone,
    laptop,
    monitor,
    check,
    x,
    triangle_alert,
    hard_drive,
    plus,
    circle_alert,
);

impl Glyph {
    /// Sized and tinted.
    pub(crate) fn view(self, size: f32, color: Color) -> SvgViewer {
        SvgViewer::new((self.name, self.svg))
            .color(color)
            .width(Size::px(size))
            .height(Size::px(size))
    }
}

/// A plain text line with the UI font.
pub(crate) fn text(content: impl Into<String>, size: f32, color: Color) -> Label {
    label().text(content.into()).font_size(size).color(color)
}

pub(crate) fn title(content: impl Into<String>, palette: &Palette) -> Label {
    text(content, font::size::LG, palette.text).font_weight(FontWeight::SEMI_BOLD)
}

pub(crate) fn caption(content: impl Into<String>, palette: &Palette) -> Label {
    text(content, font::size::XS, palette.muted)
}

pub(crate) fn body(content: impl Into<String>, palette: &Palette) -> Label {
    text(content, font::size::SM, palette.text)
}

pub(crate) fn divider(palette: &Palette) -> Rect {
    rect()
        .width(Size::fill())
        .height(Size::px(1.))
        .background(palette.border)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum Tone {
    /// Filled with the accent.
    Primary,
    /// Outlined.
    #[default]
    Secondary,
    /// Text only.
    Ghost,
}

/// A button with an optional leading icon.
#[derive(PartialEq)]
pub(crate) struct Btn {
    label: String,
    icon: Option<Glyph>,
    tone: Tone,
    enabled: bool,
    on_press: Option<EventHandler<()>>,
}

impl Btn {
    pub(crate) fn new(label: impl Into<String>) -> Self {
        Self {
            label: label.into(),
            icon: None,
            tone: Tone::Secondary,
            enabled: true,
            on_press: None,
        }
    }

    #[must_use]
    pub(crate) fn icon(mut self, icon: Glyph) -> Self {
        self.icon = Some(icon);
        self
    }

    #[must_use]
    pub(crate) const fn primary(mut self) -> Self {
        self.tone = Tone::Primary;
        self
    }

    #[must_use]
    pub(crate) const fn ghost(mut self) -> Self {
        self.tone = Tone::Ghost;
        self
    }

    #[must_use]
    pub(crate) const fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }

    #[must_use]
    pub(crate) fn on_press(mut self, on_press: impl FnMut(()) + 'static) -> Self {
        self.on_press = Some(EventHandler::new(on_press));
        self
    }
}

impl Component for Btn {
    fn render(&self) -> impl IntoElement {
        let palette = use_palette();
        let mut hovered = use_state(|| false);
        let hover = *hovered.read() && self.enabled;
        let (background, foreground, border) = match self.tone {
            Tone::Primary => (
                if hover {
                    palette.accent
                } else {
                    palette.accent_fill
                },
                palette.on_accent,
                None,
            ),
            Tone::Secondary => (
                if hover { palette.hover() } else { palette.bg },
                palette.text,
                Some(palette.border_strong.with_a(110)),
            ),
            Tone::Ghost => (
                if hover {
                    palette.hover()
                } else {
                    Color::TRANSPARENT
                },
                palette.accent_text,
                None,
            ),
        };
        let on_press = self.on_press.clone();
        let enabled = self.enabled;
        rect()
            .horizontal()
            .content(Content::flex())
            .cross_align(Alignment::Center)
            .spacing(space::S2)
            .padding((
                space::S2,
                if self.tone == Tone::Ghost {
                    space::S2
                } else {
                    space::S4
                },
            ))
            .corner_radius(radius::MD - 2.)
            .background(background)
            .maybe(border.is_some(), |r| {
                r.border(Border::new().fill(border.unwrap_or_default()).width(1.))
            })
            .opacity(if enabled { 1. } else { 0.45 })
            .a11y_role(AccessibilityRole::Button)
            .a11y_focusable(enabled)
            .on_pointer_enter(move |_| hovered.set(true))
            .on_pointer_leave(move |_| hovered.set(false))
            .on_press(move |_| {
                if enabled && let Some(on_press) = &on_press {
                    on_press.call(());
                }
            })
            .maybe_child(self.icon.clone().map(|icon| icon.view(16., foreground)))
            .child(
                text(self.label.clone(), font::size::SM, foreground)
                    .font_weight(FontWeight::MEDIUM)
                    .max_lines(1),
            )
    }
}

/// A square icon button for row actions.
#[derive(PartialEq)]
pub(crate) struct IconBtn {
    icon: Glyph,
    hint: &'static str,
    on_press: EventHandler<()>,
}

impl IconBtn {
    pub(crate) fn new(icon: Glyph, hint: &'static str, on_press: impl FnMut(()) + 'static) -> Self {
        Self {
            icon,
            hint,
            on_press: EventHandler::new(on_press),
        }
    }
}

impl Component for IconBtn {
    fn render(&self) -> impl IntoElement {
        let palette = use_palette();
        let mut hovered = use_state(|| false);
        let on_press = self.on_press.clone();
        rect()
            .center()
            .width(Size::px(32.))
            .height(Size::px(32.))
            .corner_radius(radius::SM)
            .background(if *hovered.read() {
                palette.hover()
            } else {
                Color::TRANSPARENT
            })
            .a11y_role(AccessibilityRole::Button)
            .a11y_alt(self.hint)
            .a11y_focusable(true)
            .on_pointer_enter(move |_| hovered.set(true))
            .on_pointer_leave(move |_| hovered.set(false))
            .on_press(move |_| on_press.call(()))
            .child(self.icon.clone().view(18., palette.text))
    }
}

/// An on/off switch.
#[derive(PartialEq)]
pub(crate) struct Toggle {
    on: bool,
    on_toggle: EventHandler<bool>,
}

impl Toggle {
    pub(crate) fn new(on: bool, on_toggle: impl FnMut(bool) + 'static) -> Self {
        Self {
            on,
            on_toggle: EventHandler::new(on_toggle),
        }
    }
}

impl Component for Toggle {
    fn render(&self) -> impl IntoElement {
        let palette = use_palette();
        let on = self.on;
        let on_toggle = self.on_toggle.clone();
        rect()
            .width(Size::px(40.))
            .height(Size::px(24.))
            .padding(3.)
            .corner_radius(radius::FULL)
            .background(if on {
                palette.accent_fill
            } else {
                palette.border_strong
            })
            .main_align(if on { Alignment::End } else { Alignment::Start })
            .horizontal()
            .content(Content::flex())
            .a11y_role(AccessibilityRole::Switch)
            .a11y_focusable(true)
            .on_press(move |_| on_toggle.call(!on))
            .child(
                rect()
                    .width(Size::px(18.))
                    .height(Size::px(18.))
                    .corner_radius(radius::FULL)
                    .background(Color::WHITE),
            )
    }
}

/// One choice out of a few, side by side.
#[derive(PartialEq)]
pub(crate) struct Segmented {
    options: Vec<&'static str>,
    selected: usize,
    on_select: EventHandler<usize>,
}

impl Segmented {
    pub(crate) fn new(
        options: Vec<&'static str>,
        selected: usize,
        on_select: impl FnMut(usize) + 'static,
    ) -> Self {
        Self {
            options,
            selected,
            on_select: EventHandler::new(on_select),
        }
    }
}

impl Component for Segmented {
    fn render(&self) -> impl IntoElement {
        let palette = use_palette();
        rect()
            .horizontal()
            .content(Content::flex())
            .padding(3.)
            .spacing(2.)
            .corner_radius(radius::MD)
            .background(palette.surface)
            .children(self.options.iter().enumerate().map(|(index, option)| {
                let selected = index == self.selected;
                let on_select = self.on_select.clone();
                rect()
                    .key(index)
                    .padding((6., 12.))
                    .corner_radius(radius::SM + 1.)
                    .background(if selected {
                        palette.bg
                    } else {
                        Color::TRANSPARENT
                    })
                    .maybe(selected, |r| r.shadow((0., 1., 2., 0., (0, 0, 0, 30))))
                    .a11y_role(AccessibilityRole::RadioButton)
                    .a11y_focusable(true)
                    .on_press(move |_| on_select.call(index))
                    .child(
                        text(
                            *option,
                            font::size::SM,
                            if selected {
                                palette.text
                            } else {
                                palette.muted
                            },
                        )
                        .font_weight(if selected {
                            FontWeight::MEDIUM
                        } else {
                            FontWeight::NORMAL
                        }),
                    )
                    .into_element()
            }))
    }
}

/// A radio button row with a description.
pub(crate) fn radio_row(
    palette: &Palette,
    selected: bool,
    label: &str,
    description: &str,
    on_press: impl FnMut(Event<PressEventData>) + 'static,
) -> Rect {
    rect()
        .horizontal()
        .content(Content::flex())
        .spacing(space::S3)
        .padding((space::S2, 0.))
        .a11y_role(AccessibilityRole::RadioButton)
        .a11y_focusable(true)
        .on_press(on_press)
        .child(
            rect()
                .center()
                .width(Size::px(20.))
                .height(Size::px(20.))
                .corner_radius(radius::FULL)
                .border(
                    Border::new()
                        .fill(if selected {
                            palette.accent_fill
                        } else {
                            palette.border_strong
                        })
                        .width(if selected { 6. } else { 1.5 }),
                ),
        )
        .child(
            rect()
                .spacing(2.)
                .child(body(label.to_owned(), palette))
                .child(caption(description.to_owned(), palette)),
        )
}

/// The soft square holding an icon (devices, file kinds, outcomes).
pub(crate) fn tile(glyph: Glyph, tone: Color, palette: &Palette, size: f32) -> Rect {
    rect()
        .center()
        .width(Size::px(size))
        .height(Size::px(size))
        .corner_radius(if size > 40. {
            radius::LG - 4.
        } else {
            radius::MD - 2.
        })
        .background(palette.soft(tone))
        .child(glyph.view(size * 0.45, tone))
}

/// A neutral tile, for file rows.
pub(crate) fn plain_tile(glyph: Glyph, palette: &Palette) -> Rect {
    rect()
        .center()
        .width(Size::px(36.))
        .height(Size::px(36.))
        .corner_radius(radius::MD - 2.)
        .background(palette.surface)
        .child(glyph.view(18., palette.text))
}

/// A thin progress bar.
pub(crate) fn progress_bar(fraction: f64, height: f32, palette: &Palette) -> Rect {
    #[expect(clippy::cast_possible_truncation, reason = "a percentage")]
    let percent = (fraction.clamp(0.0, 1.0) * 100.0) as f32;
    rect()
        .width(Size::fill())
        .height(Size::px(height))
        .corner_radius(radius::FULL)
        .background(palette.border)
        .child(
            rect()
                .width(Size::percent(percent))
                .height(Size::fill())
                .corner_radius(radius::FULL)
                .background(palette.accent),
        )
}

/// The widest a page's column grows, padding included: rows and lines stay
/// readable on a large monitor, and the page sits in the middle.
pub(crate) const PAGE_WIDTH: f32 = 880.;

/// `column` capped at [`PAGE_WIDTH`] and centered across the window.
pub(crate) fn centered(column: Rect, height: Size) -> Rect {
    rect()
        .width(Size::fill())
        .height(height)
        .cross_align(Alignment::Center)
        .child(column.max_width(Size::px(PAGE_WIDTH)))
}

/// A row of buttons that wraps onto more rows in a narrow window.
pub(crate) fn button_row() -> Rect {
    rect()
        .width(Size::fill())
        .horizontal()
        .content(Content::wrap_spacing(space::S2))
        .spacing(space::S2)
}

/// A bordered card.
pub(crate) fn card(palette: &Palette) -> Rect {
    rect()
        .width(Size::fill())
        .padding(space::S4 + 4.)
        .spacing(space::S3)
        .corner_radius(radius::LG - 4.)
        .border(Border::new().fill(palette.border).width(1.))
        .background(palette.bg)
}

/// A one-line notice on the surface colour.
pub(crate) fn notice(
    glyph: Glyph,
    tone: Color,
    heading: &str,
    detail: &str,
    palette: &Palette,
) -> Rect {
    rect()
        .width(Size::fill())
        .horizontal()
        .content(Content::flex())
        .spacing(space::S4)
        .padding(space::S4)
        .corner_radius(radius::MD)
        .background(palette.surface)
        .child(glyph.view(18., tone))
        .child(
            rect()
                .width(Size::flex(1.))
                .spacing(2.)
                .child(body(heading.to_owned(), palette).font_weight(FontWeight::SEMI_BOLD))
                .child(text(detail.to_owned(), font::size::SM, palette.muted)),
        )
}

/// A centered scrim with a sheet over the window.
pub(crate) fn sheet(palette: &Palette, width: f32, content: impl IntoElement) -> Rect {
    rect()
        .position(Position::new_global().top(0.).left(0.))
        .width(Size::window_percent(100.))
        .height(Size::window_percent(100.))
        .background(Palette::scrim())
        .center()
        .layer(Layer::Overlay)
        .child(
            rect()
                .width(Size::px(width))
                .padding(space::S6)
                .spacing(space::S4)
                .corner_radius(radius::LG)
                .background(palette.bg)
                .shadow((0., 12., 40., 0., (0, 0, 0, 60)))
                .child(content),
        )
}

/// A small spinner.
pub(crate) fn spinner(size: f32) -> CircularLoader {
    CircularLoader::new().size(size)
}
