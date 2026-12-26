//! This device, who can see it, the connection, and the way to Settings.

use freya::prelude::*;
use freya::radio::use_radio;

use super::theme::{font, radius, space, use_palette};
use super::widgets::{Glyph, IconBtn, caption, divider, text};
use istmo::plugins::LinkKind;

use crate::controller::Controller;
use crate::service::{Radio, Visibility};
use crate::state::{AppState, Channel, NetworkStatus, Page};

const LOGO: &[u8] = include_bytes!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/design/logo/kit/symbol-color.svg"
));
const LOGO_REVERSED: &[u8] = include_bytes!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/design/logo/kit/symbol-reversed.svg"
));

pub(crate) const WIDTH: f32 = 258.;
/// The icon rail that replaces the sidebar in a narrow window.
const RAIL_WIDTH: f32 = 64.;
/// Window width under which the sidebar becomes the rail.
const COMPACT_BELOW: f32 = 760.;

#[derive(PartialEq)]
pub(crate) struct Sidebar;

impl Component for Sidebar {
    fn render(&self) -> impl IntoElement {
        let palette = use_palette();
        let controller = use_consume::<Controller>();
        let settings = use_radio::<AppState, Channel>(Channel::Settings);
        let page = use_radio::<AppState, Channel>(Channel::Page);
        let on_settings = page.read().page == Page::Settings;
        let save_dir = settings.read().settings.save_dir.clone();
        let folder = save_dir.file_name().map_or_else(
            || save_dir.display().to_string(),
            |name| name.to_string_lossy().into_owned(),
        );

        let logo: &'static [u8] = if palette.dark { LOGO_REVERSED } else { LOGO };
        let to_settings = controller.clone();
        let open_folder = controller;

        if Platform::get().current_window().root_size.read().width < COMPACT_BELOW {
            return Rail.into_element();
        }

        rect()
            .width(Size::px(WIDTH))
            .height(Size::fill())
            .background(palette.surface)
            .content(Content::flex())
            .border(Border::right(palette.border, 1.))
            .padding((space::S6, space::S4 + 4.))
            .spacing(space::S6)
            .child(
                rect()
                    .horizontal()
                    .content(Content::flex())
                    .cross_align(Alignment::Center)
                    .spacing(space::S2)
                    .child(
                        SvgViewer::new(("sendling-logo", Bytes::from_static(logo)))
                            .width(Size::px(22.))
                            .height(Size::px(22.)),
                    )
                    .child(
                        text("sendling", font::size::LG, palette.text)
                            .font_weight(FontWeight::BOLD),
                    ),
            )
            .child(DeviceName)
            .child(VisibilityPicker { compact: false })
            .child(Connection { compact: false })
            .child(rect().height(Size::flex(1.)))
            .child(
                rect()
                    .width(Size::fill())
                    .spacing(space::S1)
                    .child(divider(&palette))
                    .child(rect().height(Size::px(space::S2)))
                    .child(
                        nav_row(
                            Glyph::folder(),
                            format!("Saving to {folder}"),
                            None,
                            false,
                            &palette,
                        )
                        .on_press(move |_| open_folder.show_in_folder(&save_dir)),
                    )
                    .child(
                        nav_row(
                            Glyph::sliders_horizontal(),
                            "Settings".to_owned(),
                            Some("Ctrl+,"),
                            on_settings,
                            &palette,
                        )
                        .on_press(move |_| {
                            to_settings.toggle_settings();
                        }),
                    ),
            )
            .into_element()
    }
}

fn nav_row(
    glyph: Glyph,
    label: String,
    shortcut: Option<&'static str>,
    active: bool,
    palette: &super::theme::Palette,
) -> Rect {
    rect()
        .width(Size::fill())
        .horizontal()
        .content(Content::flex())
        .cross_align(Alignment::Center)
        .spacing(space::S3)
        .padding((space::S2, space::S2))
        .corner_radius(radius::MD - 2.)
        .maybe(active, |r| {
            r.background(palette.bg)
                .border(Border::new().fill(palette.border).width(1.))
        })
        .a11y_role(AccessibilityRole::Button)
        .a11y_focusable(true)
        .child(glyph.view(16., palette.text))
        .child(
            rect().width(Size::flex(1.)).child(
                text(label, font::size::SM, palette.text)
                    .max_lines(1)
                    .text_overflow(TextOverflow::Ellipsis),
            ),
        )
        .maybe_child(shortcut.map(|shortcut| caption(shortcut, palette)))
}

/// The sidebar as a column of icons, for a narrow window: who can see this
/// computer, the connection, the save folder and Settings. The device name
/// stays in Settings.
#[derive(PartialEq)]
struct Rail;

impl Component for Rail {
    fn render(&self) -> impl IntoElement {
        let palette = use_palette();
        let controller = use_consume::<Controller>();
        let settings = use_radio::<AppState, Channel>(Channel::Settings);
        let page = use_radio::<AppState, Channel>(Channel::Page);
        let on_settings = page.read().page == Page::Settings;
        let save_dir = settings.read().settings.save_dir.clone();
        let logo: &'static [u8] = if palette.dark { LOGO_REVERSED } else { LOGO };
        let to_settings = controller.clone();
        let open_folder = controller;

        rect()
            .width(Size::px(RAIL_WIDTH))
            .height(Size::fill())
            .background(palette.surface)
            .content(Content::flex())
            .cross_align(Alignment::Center)
            .border(Border::right(palette.border, 1.))
            .padding((space::S6, space::S2))
            .spacing(space::S6)
            .child(
                SvgViewer::new(("sendling-logo", Bytes::from_static(logo)))
                    .width(Size::px(22.))
                    .height(Size::px(22.)),
            )
            .child(VisibilityPicker { compact: true })
            .child(Connection { compact: true })
            .child(rect().height(Size::flex(1.)))
            .child(
                rect()
                    .width(Size::fill())
                    .cross_align(Alignment::Center)
                    .spacing(space::S1)
                    .child(divider(&palette))
                    .child(rect().height(Size::px(space::S2)))
                    .child(
                        rail_btn(Glyph::folder(), "Open the save folder", false, &palette)
                            .on_press(move |_| open_folder.show_in_folder(&save_dir)),
                    )
                    .child(
                        rail_btn(
                            Glyph::sliders_horizontal(),
                            "Settings",
                            on_settings,
                            &palette,
                        )
                        .on_press(move |_| to_settings.toggle_settings()),
                    ),
            )
    }
}

/// A square button on the rail, marked like [`nav_row`] while active.
fn rail_btn(
    glyph: Glyph,
    hint: &'static str,
    active: bool,
    palette: &super::theme::Palette,
) -> Rect {
    rect()
        .center()
        .width(Size::px(40.))
        .height(Size::px(40.))
        .corner_radius(radius::MD - 2.)
        .maybe(active, |r| {
            r.background(palette.bg)
                .border(Border::new().fill(palette.border).width(1.))
        })
        .a11y_role(AccessibilityRole::Button)
        .a11y_alt(hint)
        .a11y_focusable(true)
        .child(glyph.view(18., palette.text))
}

/// The name nearby phones see, edited inline.
#[derive(PartialEq)]
struct DeviceName;

impl Component for DeviceName {
    fn render(&self) -> impl IntoElement {
        let palette = use_palette();
        let controller = use_consume::<Controller>();
        let settings = use_radio::<AppState, Channel>(Channel::Settings);
        let mut editing = use_state(|| false);
        let mut draft = use_state(String::new);
        let name = settings.read().settings.device_name.clone();

        let content: Element = if *editing.read() {
            let save = controller;
            Input::new(draft)
                .width(Size::fill())
                .auto_focus(true)
                .on_submit(move |value: String| {
                    let value = value.trim().to_owned();
                    if !value.is_empty() {
                        save.update_settings(|settings| settings.device_name = value);
                    }
                    editing.set(false);
                })
                .on_pre_key_down(move |event: Event<KeyboardEventData>| {
                    if event.key == Key::Named(NamedKey::Escape) {
                        editing.set(false);
                        return true;
                    }
                    false
                })
                .into()
        } else {
            let current = name.clone();
            rect()
                .width(Size::fill())
                .horizontal()
                .content(Content::flex())
                .cross_align(Alignment::Center)
                .child(
                    rect().width(Size::flex(1.)).child(
                        text(name, font::size::MD, palette.text)
                            .font_weight(FontWeight::SEMI_BOLD)
                            .max_lines(1)
                            .text_overflow(TextOverflow::Ellipsis),
                    ),
                )
                .child(IconBtn::new(Glyph::pencil(), "Rename", move |()| {
                    draft.set(current.clone());
                    editing.set(true);
                }))
                .into()
        };

        rect()
            .width(Size::fill())
            .spacing(space::S1)
            .child(caption("This device", &palette))
            .child(content)
    }
}

/// Everyone / for 10 minutes / no one, as a select; on the rail, its icon
/// opens the list beside it.
#[derive(PartialEq)]
struct VisibilityPicker {
    compact: bool,
}

const VISIBILITIES: [(Visibility, &str, &str); 3] = [
    (
        Visibility::Everyone,
        "Everyone",
        "Any phone nearby can find this computer.",
    ),
    (
        Visibility::Temporary,
        "Everyone for 10 minutes",
        "Then goes back to No one.",
    ),
    (
        Visibility::Hidden,
        "No one",
        "Hidden. You get a notice when a phone nearby is sharing.",
    ),
];

impl Component for VisibilityPicker {
    fn render(&self) -> impl IntoElement {
        let palette = use_palette();
        let controller = use_consume::<Controller>();
        let settings = use_radio::<AppState, Channel>(Channel::Settings);
        let mut open = use_state(|| false);
        // The option the arrow keys point at while the list is open.
        let mut cursor = use_state(|| 0_usize);
        let visibility = settings.read().settings.visibility;
        let visible_until = settings.read().visible_until;
        let (glyph, label) = match visibility {
            Visibility::Everyone => (Glyph::eye(), "Everyone".to_owned()),
            Visibility::Temporary => (
                Glyph::eye(),
                visible_until.map_or_else(
                    || "Everyone".to_owned(),
                    |until| {
                        let minutes = until
                            .saturating_duration_since(std::time::Instant::now())
                            .as_secs()
                            .div_ceil(60);
                        format!("Everyone · {minutes} min left")
                    },
                ),
            ),
            Visibility::Hidden => (Glyph::eye_off(), "No one".to_owned()),
        };
        let hint = match visibility {
            Visibility::Everyone | Visibility::Temporary => "Nearby phones can see this computer.",
            Visibility::Hidden => "Hidden from phones nearby.",
        };
        let tone = if visibility.is_visible() {
            palette.accent_text
        } else {
            palette.muted
        };

        let keys = controller.clone();
        let on_key = move |event: Event<KeyboardEventData>| {
            if !*open.peek() {
                return;
            }
            let last = VISIBILITIES.len() - 1;
            let at = *cursor.peek();
            match event.key {
                Key::Named(NamedKey::ArrowDown) => cursor.set((at + 1).min(last)),
                Key::Named(NamedKey::ArrowUp) => cursor.set(at.saturating_sub(1)),
                Key::Named(NamedKey::Enter) => {
                    if let Some((option, ..)) = VISIBILITIES.get(at) {
                        keys.set_visibility(*option);
                    }
                    open.set(false);
                }
                Key::Named(NamedKey::Escape) => open.set(false),
                _ => {}
            }
        };

        // Under the list: a click anywhere else closes it.
        let backdrop = open.read().then(|| {
            rect()
                .position(Position::new_global().top(0.).left(0.))
                .width(Size::window_percent(100.))
                .height(Size::window_percent(100.))
                .layer(Layer::Overlay)
                .on_press(move |_| open.set(false))
        });
        let menu = open.read().then(|| {
            rect()
                .position(if self.compact {
                    Position::new_absolute().top(0.).left(48.)
                } else {
                    Position::new_absolute().top(44.).left(0.)
                })
                .layer(Layer::Overlay)
                .width(Size::px(2.0f32.mul_add(-(space::S4 + 4.), WIDTH)))
                .padding(space::S1)
                .corner_radius(radius::MD)
                .background(palette.bg)
                .border(Border::new().fill(palette.border).width(1.))
                .shadow((0., 8., 24., 0., (0, 0, 0, 40)))
                .children(VISIBILITIES.iter().enumerate().map(
                    |(index, (option, name, description))| {
                        let option = *option;
                        let pick = controller.clone();
                        let selected = option == visibility;
                        let pointed = index == *cursor.read();
                        rect()
                            .key(*name)
                            .width(Size::fill())
                            .padding((space::S2, space::S3))
                            .spacing(2.)
                            .corner_radius(radius::SM)
                            .maybe(selected, |r| r.background(palette.soft(palette.accent)))
                            .maybe(pointed && !selected, |r| r.background(palette.hover()))
                            .a11y_role(AccessibilityRole::MenuItem)
                            .a11y_focusable(true)
                            .on_press(move |_| {
                                pick.set_visibility(option);
                                open.set(false);
                            })
                            .child(text(*name, font::size::SM, palette.text))
                            .child(caption(*description, &palette))
                            .into_element()
                    },
                ))
        });

        let toggle = move |_| {
            let now = *open.read();
            if !now {
                cursor.set(
                    VISIBILITIES
                        .iter()
                        .position(|(option, ..)| *option == visibility)
                        .unwrap_or(0),
                );
            }
            open.set(!now);
        };
        let border = Border::new()
            .fill(palette.border_strong.with_a(110))
            .width(1.);

        if self.compact {
            return rect()
                .on_global_key_down(on_key)
                .child(
                    rect()
                        .center()
                        .width(Size::px(40.))
                        .height(Size::px(40.))
                        .corner_radius(radius::MD - 2.)
                        .background(palette.bg)
                        .border(border)
                        .a11y_role(AccessibilityRole::ComboBox)
                        .a11y_alt(format!("Visible to {label}"))
                        .a11y_focusable(true)
                        .on_press(toggle)
                        .child(glyph.view(18., tone)),
                )
                .maybe_child(backdrop)
                .maybe_child(menu)
                .into_element();
        }

        rect()
            .width(Size::fill())
            .spacing(space::S1 + 2.)
            .on_global_key_down(on_key)
            .child(caption("Visible to", &palette))
            .child(
                rect()
                    .width(Size::fill())
                    .child(
                        rect()
                            .width(Size::fill())
                            .horizontal()
                            .content(Content::flex())
                            .cross_align(Alignment::Center)
                            .spacing(space::S2 + 2.)
                            .padding((space::S2, space::S3))
                            .corner_radius(radius::MD - 2.)
                            .background(palette.bg)
                            .border(border)
                            .a11y_role(AccessibilityRole::ComboBox)
                            .a11y_focusable(true)
                            .on_press(toggle)
                            .child(glyph.view(18., tone))
                            .child(
                                rect().width(Size::flex(1.)).child(
                                    text(label, font::size::SM, palette.text)
                                        .max_lines(1)
                                        .text_overflow(TextOverflow::Ellipsis),
                                ),
                            )
                            .child(Glyph::chevron_down().view(16., palette.muted)),
                    )
                    .maybe_child(backdrop)
                    .maybe_child(menu),
            )
            .child(caption(hint, &palette))
            .into_element()
    }
}

/// Wi-Fi LAN and Bluetooth status; on the rail, their icons alone.
#[derive(PartialEq)]
struct Connection {
    compact: bool,
}

impl Component for Connection {
    fn render(&self) -> impl IntoElement {
        let palette = use_palette();
        let status = use_radio::<AppState, Channel>(Channel::Status);
        let state = status.read();
        let link_kind = state.link.as_ref().map(|state| state.link);
        let link_name = match (link_kind, &state.wifi_ssid) {
            (Some(LinkKind::Wifi), Some(ssid)) => format!("Wi-Fi · {ssid}"),
            (Some(LinkKind::Wifi), None) => "Wi-Fi".to_owned(),
            (Some(LinkKind::Ethernet), _) => "Ethernet".to_owned(),
            (Some(LinkKind::Vpn), _) => "VPN".to_owned(),
            _ => "Local network".to_owned(),
        };
        let link_glyph = if link_kind == Some(LinkKind::Ethernet) {
            Glyph::ethernet_port()
        } else {
            Glyph::wifi()
        };
        let (wifi_glyph, wifi, wifi_tone) = match (&state.network, link_kind) {
            (NetworkStatus::Error(err), _) => (Glyph::wifi_off(), err.clone(), palette.danger),
            (_, Some(LinkKind::None)) => (
                Glyph::wifi_off(),
                "No network. Connect to the same Wi-Fi as the phone.".to_owned(),
                palette.danger,
            ),
            (NetworkStatus::Starting, _) => (Glyph::wifi(), "Starting…".to_owned(), palette.muted),
            (NetworkStatus::Listening(_), _) => (link_glyph, link_name, palette.text),
            (NetworkStatus::Hidden, _) => {
                (link_glyph, format!("{link_name} · hidden"), palette.text)
            }
        };
        let (bt_glyph, bluetooth, bt_tone) = match &state.bluetooth {
            Radio::Unknown => (Glyph::bluetooth(), "Bluetooth".to_owned(), palette.muted),
            Radio::On => (Glyph::bluetooth(), "Bluetooth on".to_owned(), palette.text),
            Radio::Off => (
                Glyph::bluetooth_off(),
                "Bluetooth off".to_owned(),
                palette.warning,
            ),
            Radio::Unavailable(_) => (
                Glyph::bluetooth_off(),
                "Bluetooth unavailable".to_owned(),
                palette.muted,
            ),
        };
        if self.compact {
            let icon = |glyph: Glyph, label: String, tone: Color| {
                rect()
                    .center()
                    .width(Size::px(40.))
                    .height(Size::px(28.))
                    .a11y_role(AccessibilityRole::Label)
                    .a11y_alt(label)
                    .child(glyph.view(16., tone))
            };
            return rect()
                .cross_align(Alignment::Center)
                .child(icon(wifi_glyph, wifi, wifi_tone))
                .child(icon(bt_glyph, bluetooth, bt_tone))
                .into_element();
        }
        let line = |glyph: Glyph, label: String, tone: Color| {
            rect()
                .width(Size::fill())
                .horizontal()
                .content(Content::flex())
                .cross_align(Alignment::Center)
                .spacing(space::S2 + 2.)
                .child(glyph.view(16., tone))
                .child(
                    rect()
                        .width(Size::flex(1.))
                        .child(text(label, font::size::SM, tone).max_lines(2)),
                )
        };
        rect()
            .width(Size::fill())
            .spacing(space::S2 + 2.)
            .child(caption("Connection", &palette))
            .child(line(wifi_glyph, wifi, wifi_tone))
            .child(line(bt_glyph, bluetooth, bt_tone))
            .into_element()
    }
}
