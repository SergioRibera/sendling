//! Home: the drop zone and Recent.

use freya::prelude::*;
use freya::radio::use_radio;

use istmo::plugins::LinkKind;

use super::format;
use super::theme::{Palette, font, radius, space, use_palette};
use super::widgets::{Btn, Glyph, IconBtn, caption, centered, plain_tile, text, tile};
use crate::controller::Controller;
use crate::service::Radio;
use crate::state::{Action, AppState, Channel, RecentEntry, RecentKind};

#[derive(PartialEq)]
pub(crate) struct Home {
    pub dragging: bool,
    pub on_text: EventHandler<()>,
}

impl Component for Home {
    fn render(&self) -> impl IntoElement {
        let palette = use_palette();
        let controller = use_consume::<Controller>();
        let pick_files = controller.clone();
        let pick_folder = controller;
        let on_text = self.on_text.clone();
        let dragging = self.dragging;

        let drop_zone = rect()
            .width(Size::fill())
            .padding(space::S8)
            .spacing(space::S2)
            .cross_align(Alignment::Center)
            .corner_radius(radius::LG)
            .background(if dragging {
                palette.soft(palette.accent)
            } else {
                palette.bg
            })
            .border(
                Border::new()
                    .fill(if dragging {
                        palette.accent
                    } else {
                        palette.border_strong.with_a(140)
                    })
                    .width(if dragging { 2. } else { 1.5 }),
            )
            .child(tile(Glyph::upload(), palette.accent, &palette, 56.))
            .child(rect().height(Size::px(space::S2)))
            .child(
                text(
                    if dragging {
                        "Drop to send"
                    } else {
                        "Drop files or folders here"
                    },
                    font::size::LG - 2.,
                    palette.text,
                )
                .font_weight(FontWeight::SEMI_BOLD),
            )
            .child(caption(
                "Send to a phone, tablet or computer nearby.",
                &palette,
            ))
            .child(rect().height(Size::px(space::S3)))
            // Wraps onto a second row in a narrow window.
            .child(
                rect()
                    .max_width(Size::fill())
                    .horizontal()
                    .content(Content::wrap_spacing(space::S2))
                    .spacing(space::S2)
                    .child(
                        Btn::new("Choose files")
                            .icon(Glyph::file())
                            .primary()
                            .on_press(move |()| pick_files.pick_files()),
                    )
                    .child(
                        Btn::new("Choose folder")
                            .icon(Glyph::folder())
                            .on_press(move |()| pick_folder.pick_folder_to_send()),
                    )
                    .child(
                        Btn::new("Text or link")
                            .icon(Glyph::file_text())
                            .on_press(move |()| on_text.call(())),
                    )
                    .child(ShareWifi),
            )
            .child(WifiHint);

        centered(
            rect()
                .expanded()
                .padding(space::S8)
                .spacing(space::S6)
                .child(BluetoothNotice)
                .child(drop_zone)
                .child(Recent),
            Size::fill(),
        )
    }
}

/// Bluetooth off or not allowed: a warning, Wi-Fi transfers still work.
#[derive(PartialEq)]
struct BluetoothNotice;

impl Component for BluetoothNotice {
    fn render(&self) -> impl IntoElement {
        let palette = use_palette();
        let controller = use_consume::<Controller>();
        let status = use_radio::<AppState, Channel>(Channel::Status);
        let state = status.read();
        if state.bluetooth_dismissed {
            return rect().into_element();
        }
        let (heading, detail) = match &state.bluetooth {
            Radio::Off => (
                "Bluetooth is off",
                "Wi-Fi transfers still work. Phones with Quick Share closed cannot be woken up.",
            ),
            Radio::Unavailable(reason) if is_permission(reason) => (
                "Sendling cannot use Bluetooth",
                if cfg!(target_os = "macos") {
                    "Allow it in System Settings, Privacy & Security, Bluetooth. Wi-Fi transfers still work."
                } else {
                    "Allow Bluetooth for Sendling in the system privacy settings. Wi-Fi transfers still work."
                },
            ),
            Radio::Unknown | Radio::On | Radio::Unavailable(_) => return rect().into_element(),
        };
        rect()
            .width(Size::fill())
            .horizontal()
            .content(Content::flex())
            .cross_align(Alignment::Center)
            .spacing(space::S4)
            .padding((space::S3, space::S4))
            .corner_radius(radius::MD)
            .background(palette.soft(palette.warning))
            .child(Glyph::bluetooth_off().view(18., palette.warning))
            .child(
                rect()
                    .width(Size::flex(1.))
                    .spacing(2.)
                    .child(
                        text(heading, font::size::SM, palette.text)
                            .font_weight(FontWeight::SEMI_BOLD),
                    )
                    .child(caption(detail, &palette)),
            )
            .child(
                Btn::new("Dismiss")
                    .ghost()
                    .on_press(move |()| controller.dispatch(Action::DismissBluetooth)),
            )
            .into_element()
    }
}

/// Whether a Bluetooth error means the OS denied access (macOS TCC, the
/// Windows privacy toggle, `BlueZ` policy).
fn is_permission(reason: &str) -> bool {
    let reason = reason.to_lowercase();
    [
        "permission",
        "denied",
        "not authorized",
        "unauthorized",
        "notpermitted",
    ]
    .iter()
    .any(|word| reason.contains(word))
}

#[derive(PartialEq)]
struct Recent;

impl Component for Recent {
    fn render(&self) -> impl IntoElement {
        let palette = use_palette();
        let controller = use_consume::<Controller>();
        let recent = use_radio::<AppState, Channel>(Channel::Recent);
        let entries = recent.read().recent.clone();
        let clear = controller;

        let header = rect()
            .width(Size::fill())
            .horizontal()
            .content(Content::flex())
            .cross_align(Alignment::Center)
            .child(
                rect().width(Size::flex(1.)).child(
                    text("Recent", font::size::MD - 1., palette.text)
                        .font_weight(FontWeight::SEMI_BOLD),
                ),
            )
            .maybe_child((!entries.is_empty()).then(|| {
                Btn::new("Clear")
                    .ghost()
                    .on_press(move |()| clear.dispatch(Action::ClearRecent))
            }));

        let body: Element =
            if entries.is_empty() {
                rect()
                    .width(Size::fill())
                    .padding((space::S6, 0.))
                    .cross_align(Alignment::Center)
                    .spacing(space::S1)
                    .child(text("Nothing yet", font::size::SM, palette.muted))
                    .child(caption(
                        "Files and links you send or receive show up here.",
                        &palette,
                    ))
                    .into()
            } else {
                ScrollView::new()
                    .height(Size::fill())
                    .child(rect().width(Size::fill()).children(
                        entries.into_iter().enumerate().map(|(index, entry)| {
                            rect().key(index).child(RecentRow { entry }).into_element()
                        }),
                    ))
                    .into()
            };

        rect()
            .width(Size::fill())
            .height(Size::fill())
            .spacing(space::S2)
            .child(header)
            .child(body)
    }
}

#[derive(PartialEq)]
struct RecentRow {
    entry: RecentEntry,
}

impl Component for RecentRow {
    fn render(&self) -> impl IntoElement {
        let palette = use_palette();
        let controller = use_consume::<Controller>();
        let entry = &self.entry;
        let (glyph, detail) = match &entry.kind {
            RecentKind::Received { .. } => (
                Glyph::download(),
                format!(
                    "From {} · {} · {}",
                    entry.peer,
                    format::bytes(entry.size),
                    format::ago(entry.at)
                ),
            ),
            // A Wi-Fi network alone has no size worth showing.
            RecentKind::Sent if entry.size == 0 => (
                Glyph::upload(),
                format!("Sent to {} · {}", entry.peer, format::ago(entry.at)),
            ),
            RecentKind::Sent => (
                Glyph::upload(),
                format!(
                    "Sent to {} · {} · {}",
                    entry.peer,
                    format::bytes(entry.size),
                    format::ago(entry.at)
                ),
            ),
            RecentKind::Text(text) if format::is_link(text) => (
                Glyph::link(),
                format!("Link from {} · {}", entry.peer, format::ago(entry.at)),
            ),
            RecentKind::Text(_) => (
                Glyph::file_text(),
                format!("Text from {} · {}", entry.peer, format::ago(entry.at)),
            ),
            RecentKind::Wifi { .. } => (
                Glyph::wifi(),
                format!(
                    "Wi-Fi network from {} · {}",
                    entry.peer,
                    format::ago(entry.at)
                ),
            ),
            RecentKind::WifiSent { .. } => (
                Glyph::wifi(),
                format!(
                    "Wi-Fi network sent to {} · {}",
                    entry.peer,
                    format::ago(entry.at)
                ),
            ),
        };

        let actions: Vec<Element> = match &entry.kind {
            RecentKind::Received { files } => files
                .first()
                .cloned()
                .map(|first| {
                    let show = controller.clone();
                    IconBtn::new(Glyph::folder(), "Show in folder", move |()| {
                        show.show_in_folder(&first);
                    })
                    .into()
                })
                .into_iter()
                .collect(),
            RecentKind::Sent | RecentKind::Wifi { .. } | RecentKind::WifiSent { .. } => Vec::new(),
            RecentKind::Text(text) => {
                let mut actions = Vec::new();
                if format::is_link(text) {
                    let open = controller.clone();
                    let link = text.clone();
                    actions.push(
                        IconBtn::new(Glyph::external_link(), "Open link", move |()| {
                            open.open(&link);
                        })
                        .into(),
                    );
                }
                let copied = text.clone();
                actions.push(
                    IconBtn::new(Glyph::copy(), "Copy", move |()| {
                        Controller::copy(copied.clone());
                    })
                    .into(),
                );
                actions
            }
        };
        let mut menu = use_state(|| false);
        let mut hovered = use_state(|| false);
        let menu_open = *menu.read();
        let entries = context_actions(entry, &controller, menu);

        rect()
            .width(Size::fill())
            .child(
                rect()
                    .width(Size::fill())
                    .horizontal()
                    .content(Content::flex())
                    .spacing(space::S4)
                    .padding((space::S2 + 2., space::S2))
                    .corner_radius(radius::MD - 2.)
                    .background(if *hovered.read() || menu_open {
                        palette.hover()
                    } else {
                        Color::TRANSPARENT
                    })
                    .border(Border::bottom(palette.border, 1.))
                    .cross_align(Alignment::Center)
                    .a11y_focusable(true)
                    .on_pointer_enter(move |_| hovered.set(true))
                    .on_pointer_leave(move |_| hovered.set(false))
                    // Right click, or Shift+F10 / the menu key on the focused row.
                    .on_secondary_down(move |_| menu.set(true))
                    .on_key_down(move |event: Event<KeyboardEventData>| {
                        let shift_f10 =
                            event.modifiers.shift() && event.key == Key::Named(NamedKey::F10);
                        if shift_f10 || event.key == Key::Named(NamedKey::ContextMenu) {
                            menu.set(true);
                        }
                    })
                    .child(plain_tile(glyph, &palette))
                    .child(
                        rect()
                            .width(Size::flex(1.))
                            .spacing(space::S1)
                            .child(
                                text(entry.title.clone(), font::size::SM + 1., palette.text)
                                    .max_lines(1)
                                    .text_overflow(TextOverflow::Ellipsis),
                            )
                            .child(
                                caption(detail, &palette)
                                    .max_lines(1)
                                    .text_overflow(TextOverflow::Ellipsis),
                            ),
                    )
                    .child(
                        rect()
                            .horizontal()
                            .content(Content::flex())
                            .spacing(space::S1)
                            .children(actions),
                    ),
            )
            .maybe_child(menu_open.then(|| context_menu(entries, menu, &palette)))
    }
}

/// One action of a Recent row's menu.
struct MenuEntry {
    glyph: Glyph,
    label: &'static str,
    run: Box<dyn FnMut()>,
}

/// What the menu of `entry` offers; each closes the menu when run.
fn context_actions(
    entry: &RecentEntry,
    controller: &Controller,
    mut menu: State<bool>,
) -> Vec<MenuEntry> {
    let mut entries = Vec::new();
    let mut push = |glyph: Glyph, label: &'static str, mut action: Box<dyn FnMut()>| {
        entries.push(MenuEntry {
            glyph,
            label,
            run: Box::new(move || {
                menu.set(false);
                action();
            }),
        });
    };
    match &entry.kind {
        RecentKind::Received { files } => {
            if let Some(first) = files.first().cloned() {
                let show = controller.clone();
                let folder = first.clone();
                push(
                    Glyph::folder(),
                    "Show in folder",
                    Box::new(move || show.show_in_folder(&folder)),
                );
                if files.len() == 1 {
                    let open = controller.clone();
                    push(
                        Glyph::external_link(),
                        "Open",
                        Box::new(move || open.open(&first.to_string_lossy())),
                    );
                }
            }
        }
        RecentKind::Sent => {}
        RecentKind::Text(text) => {
            if format::is_link(text) {
                let open = controller.clone();
                let link = text.clone();
                push(
                    Glyph::external_link(),
                    "Open link",
                    Box::new(move || open.open(&link)),
                );
            }
            let copied = text.clone();
            push(
                Glyph::copy(),
                "Copy",
                Box::new(move || Controller::copy(copied.clone())),
            );
        }
        RecentKind::Wifi { ssid } | RecentKind::WifiSent { ssid } => {
            let copied = ssid.clone();
            push(
                Glyph::copy(),
                "Copy network name",
                Box::new(move || Controller::copy(copied.clone())),
            );
        }
    }
    let remove = controller.clone();
    let id = entry.id;
    push(
        Glyph::x(),
        "Remove from Recent",
        Box::new(move || remove.dispatch(Action::RemoveRecent(id))),
    );
    entries
}

/// The menu under a Recent row, over a backdrop that closes it.
fn context_menu(entries: Vec<MenuEntry>, mut menu: State<bool>, palette: &Palette) -> Rect {
    rect()
        .width(Size::fill())
        .height(Size::px(0.))
        .child(
            rect()
                .position(Position::new_global().top(0.).left(0.))
                .width(Size::window_percent(100.))
                .height(Size::window_percent(100.))
                .layer(Layer::Overlay)
                .on_press(move |_| menu.set(false))
                .on_global_key_down(move |event: Event<KeyboardEventData>| {
                    if event.key == Key::Named(NamedKey::Escape) {
                        menu.set(false);
                    }
                }),
        )
        .child(
            rect()
                .position(Position::new_absolute().top(-space::S2).right(0.))
                .layer(Layer::Overlay)
                .width(Size::px(208.))
                .padding(space::S1)
                .corner_radius(radius::MD)
                .background(palette.raised)
                .border(Border::new().fill(palette.border).width(1.))
                .shadow((0., 8., 24., 0., (0, 0, 0, 40)))
                .children(entries.into_iter().map(|entry| {
                    let MenuEntry {
                        glyph,
                        label,
                        mut run,
                    } = entry;
                    MenuRow {
                        glyph,
                        label,
                        on_press: EventHandler::new(move |()| run()),
                    }
                    .into_element()
                })),
        )
}

#[derive(PartialEq)]
struct MenuRow {
    glyph: Glyph,
    label: &'static str,
    on_press: EventHandler<()>,
}

impl Component for MenuRow {
    fn render(&self) -> impl IntoElement {
        let palette = use_palette();
        let mut hovered = use_state(|| false);
        let on_press = self.on_press.clone();
        rect()
            .width(Size::fill())
            .horizontal()
            .cross_align(Alignment::Center)
            .spacing(space::S3)
            .padding((space::S2, space::S3))
            .corner_radius(radius::SM)
            .background(if *hovered.read() {
                palette.hover()
            } else {
                Color::TRANSPARENT
            })
            .a11y_role(AccessibilityRole::MenuItem)
            .a11y_focusable(true)
            .on_pointer_enter(move |_| hovered.set(true))
            .on_pointer_leave(move |_| hovered.set(false))
            .on_press(move |_| on_press.call(()))
            .child(self.glyph.clone().view(16., palette.text))
            .child(text(self.label, font::size::SM, palette.text))
    }
}

/// Sends this computer's Wi-Fi network; only on Wi-Fi.
#[derive(PartialEq)]
struct ShareWifi;

impl Component for ShareWifi {
    fn render(&self) -> impl IntoElement {
        let controller = use_consume::<Controller>();
        let status = use_radio::<AppState, Channel>(Channel::Status);
        let on_wifi = status.read().wifi_ssid.is_some();
        Btn::new("Share Wi-Fi")
            .icon(Glyph::wifi())
            .enabled(on_wifi)
            .on_press(move |()| controller.share_wifi())
    }
}

/// Which network "Share Wi-Fi" would send, or why there is none.
#[derive(PartialEq)]
struct WifiHint;

impl Component for WifiHint {
    fn render(&self) -> impl IntoElement {
        let palette = use_palette();
        let status = use_radio::<AppState, Channel>(Channel::Status);
        let state = status.read();
        let hint = match (&state.wifi_ssid, state.link.as_ref().map(|link| link.link)) {
            (Some(ssid), _) => format!("Share Wi-Fi sends “{ssid}” and its password."),
            (None, Some(LinkKind::Ethernet)) => {
                "On a wired connection: there is no Wi-Fi network to share.".to_owned()
            }
            (None, Some(LinkKind::Cellular)) => {
                "On mobile data: there is no Wi-Fi network to share.".to_owned()
            }
            (None, _) => "Not on a Wi-Fi network: there is none to share.".to_owned(),
        };
        rect()
            .padding((space::S2, 0., 0., 0.))
            .child(caption(hint, &palette))
    }
}
