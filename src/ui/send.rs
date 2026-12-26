//! Sending: choose a device, compare the code, follow the transfer, see
//! how it ended.

use std::time::{Duration, Instant};

use freya::prelude::*;
use freya::radio::use_radio;
use sendling_share::{Decline, DeviceType};

use super::format;
use super::theme::{Palette, font, radius, space, use_palette};
use super::widgets::{
    Btn, Glyph, IconBtn, body, caption, card, centered, notice, plain_tile, progress_bar, spinner,
    text, tile, title,
};
use crate::controller::Controller;
use crate::service::{Device, ItemKind, Outcome, PreparedItem, Radio};
use crate::state::{Action, AppState, Channel, Draft, Outgoing, Phase};

/// After this long with no device, the list explains what to check.
const EMPTY_HINT_AFTER: Duration = Duration::from_secs(10);
const CARDS_PER_ROW: usize = 3;
/// About three rows of item chips; more scroll.
const CHIPS_MAX_HEIGHT: f32 = 136.;
/// Chips share one width so rows wrap evenly; long names end in an
/// ellipsis.
const CHIP_WIDTH: f32 = 200.;

pub(crate) fn device_glyph(kind: DeviceType) -> Glyph {
    match kind {
        DeviceType::Tablet => Glyph::tablet(),
        DeviceType::Laptop => Glyph::laptop(),
        DeviceType::Unknown | DeviceType::Car | DeviceType::Xr => Glyph::monitor(),
        DeviceType::Phone | DeviceType::Foldable => Glyph::smartphone(),
    }
}

pub(crate) fn item_glyph(item: &PreparedItem) -> Glyph {
    match item.kind {
        ItemKind::Folder { .. } => Glyph::folder(),
        ItemKind::File if item.mime_type.starts_with("image/") => Glyph::image(),
        ItemKind::File => Glyph::file(),
    }
}

/// The Send page: the device list, or the transfer once one started.
#[derive(PartialEq)]
pub(crate) struct Send;

impl Component for Send {
    fn render(&self) -> impl IntoElement {
        let outgoing = use_radio::<AppState, Channel>(Channel::Outgoing);
        let current = outgoing.read().outgoing.clone();
        match current {
            None => ChooseDevice.into_element(),
            Some(outgoing) => match &outgoing.phase {
                Phase::Asking | Phase::Waiting { .. } => Waiting { outgoing }.into_element(),
                Phase::Moving { .. } => Sending { outgoing }.into_element(),
                Phase::Done { .. } => Finished { outgoing }.into_element(),
            },
        }
    }
}

/// Header, footer and the space between, shared by every Send screen.
fn page(header: impl IntoElement, content: impl IntoElement, footer: impl IntoElement) -> Rect {
    centered(
        rect()
            .expanded()
            .content(Content::flex())
            .padding(space::S8)
            .spacing(space::S6)
            .child(header)
            .child(
                rect()
                    .width(Size::fill())
                    .height(Size::flex(1.))
                    .child(content),
            )
            .child(footer),
        Size::fill(),
    )
}

fn footer(hint: impl Into<String>, palette: &Palette, action: impl IntoElement) -> Rect {
    rect()
        .width(Size::fill())
        .horizontal()
        .content(Content::flex())
        .cross_align(Alignment::Center)
        .spacing(space::S4)
        .child(rect().width(Size::flex(1.)).child(caption(hint, palette)))
        .child(action)
}

#[derive(PartialEq)]
struct ChooseDevice;

impl Component for ChooseDevice {
    fn render(&self) -> impl IntoElement {
        let palette = use_palette();
        let controller = use_consume::<Controller>();
        let draft = use_radio::<AppState, Channel>(Channel::Draft);
        let devices = use_radio::<AppState, Channel>(Channel::Devices);
        let status = use_radio::<AppState, Channel>(Channel::Status);
        let opened = use_hook(Instant::now);
        let mut tick = use_state(|| 0_u8);
        use_hook(move || {
            spawn(async move {
                tokio::time::sleep(EMPTY_HINT_AFTER).await;
                *tick.write() += 1;
            });
        });
        let _ = *tick.read();

        let draft = draft.read().draft.clone();
        let mut devices = devices.read().devices.clone();
        // Devices sent to before come first, most recent first.
        let known = controller.station().peek().known_devices.clone();
        devices.sort_by_key(|device| {
            known
                .iter()
                .position(|id| *id == device.id)
                .unwrap_or(usize::MAX)
        });
        let bluetooth = status.read().bluetooth.clone();
        let add_more = controller.clone();
        let send = controller.clone();
        let cancel = controller;
        let enabled = draft.count() > 0 && draft.preparing == 0;

        // Arrow keys move between the cards, Enter sends to the selected one.
        let mut selected = use_state(|| 0_usize);
        let count = devices.len();
        let current = (*selected.read()).min(count.saturating_sub(1));
        let targets = devices.clone();
        let on_key = move |event: Event<KeyboardEventData>| {
            // The request sheet takes Enter while it is open.
            if count == 0 || send.station().peek().pending_request().is_some() {
                return;
            }
            let step = |delta: isize| {
                let last = count.cast_signed() - 1;
                (current.cast_signed() + delta)
                    .clamp(0, last)
                    .cast_unsigned()
            };
            let row = CARDS_PER_ROW.cast_signed();
            match event.key {
                Key::Named(NamedKey::ArrowRight) => selected.set(step(1)),
                Key::Named(NamedKey::ArrowLeft) => selected.set(step(-1)),
                Key::Named(NamedKey::ArrowDown) => selected.set(step(row)),
                Key::Named(NamedKey::ArrowUp) => selected.set(step(-row)),
                Key::Named(NamedKey::Enter) if enabled => {
                    if let Some(device) = targets.get(current) {
                        send.send_to(device.clone());
                    }
                }
                _ => {}
            }
        };

        let header = rect()
            .width(Size::fill())
            .horizontal()
            .content(Content::flex())
            .child(
                rect()
                    .width(Size::flex(1.))
                    .spacing(space::S1)
                    .child(title(
                        format!("Send {}", format::items(draft.count())),
                        &palette,
                    ))
                    .child(caption(
                        if draft.preparing > 0 {
                            "Measuring…".to_owned()
                        } else if draft.total() == 0 && draft.wifi.is_some() {
                            "A Wi-Fi network and its password".to_owned()
                        } else {
                            format!("{} in total", format::bytes(draft.total()))
                        },
                        &palette,
                    )),
            )
            .child(
                Btn::new("Add more")
                    .icon(Glyph::plus())
                    .on_press(move |()| add_more.pick_files()),
            );

        let list: Element = if devices.is_empty() && opened.elapsed() >= EMPTY_HINT_AFTER {
            notice(
                Glyph::smartphone(),
                palette.muted,
                "No devices yet",
                "Open Quick Share on the phone and set Receive from to Everyone. \
                 Keep it unlocked, close to this computer and on the same Wi-Fi.",
                &palette,
            )
            .into()
        } else {
            rect()
                .width(Size::fill())
                .spacing(space::S3)
                .children(
                    devices
                        .chunks(CARDS_PER_ROW)
                        .enumerate()
                        .map(|(row, chunk)| {
                            let first = row * CARDS_PER_ROW;
                            rect()
                                .key(row)
                                .width(Size::fill())
                                .horizontal()
                                .content(Content::flex())
                                .spacing(space::S3)
                                .children(chunk.iter().enumerate().map(|(column, device)| {
                                    rect()
                                        .key(device.id.clone())
                                        .width(Size::flex(1.))
                                        .child(DeviceCard {
                                            device: device.clone(),
                                            enabled,
                                            selected: first + column == current,
                                        })
                                        .into_element()
                                }))
                                .children((chunk.len()..CARDS_PER_ROW).map(|filler| {
                                    rect()
                                        .key(filler + 100)
                                        .width(Size::flex(1.))
                                        .into_element()
                                }))
                                .into_element()
                        }),
                )
                .into()
        };

        let bluetooth_notice = matches!(bluetooth, Radio::Off | Radio::Unavailable(_)).then(|| {
            notice(
                Glyph::bluetooth_off(),
                palette.warning,
                "Bluetooth is off",
                "Only devices already on this Wi-Fi show up. Phones with Quick Share closed \
                 cannot be woken up.",
                &palette,
            )
        });

        // The items scroll on their own, capped, so the devices stay in view
        // however many files were picked.
        let content = rect()
            .expanded()
            .content(Content::flex())
            .spacing(space::S4)
            .child(
                ScrollView::new()
                    .height(Size::auto())
                    .max_height(Size::px(CHIPS_MAX_HEIGHT))
                    .child(
                        rect()
                            .width(Size::fill())
                            // Room for the scroll bar, which floats over the content.
                            .padding((0., space::S4, 0., 0.))
                            .child(Chips { draft }),
                    ),
            )
            .child(
                rect()
                    .width(Size::fill())
                    .horizontal()
                    .content(Content::flex())
                    .cross_align(Alignment::Center)
                    .child(
                        rect().width(Size::flex(1.)).child(
                            text("Choose a device", font::size::MD - 1., palette.text)
                                .font_weight(FontWeight::SEMI_BOLD),
                        ),
                    )
                    .child(
                        rect()
                            .horizontal()
                            .content(Content::flex())
                            .spacing(space::S2)
                            .cross_align(Alignment::Center)
                            .child(spinner(14.))
                            .child(caption("Looking for devices nearby", &palette)),
                    ),
            )
            .child(
                ScrollView::new().height(Size::flex(1.)).child(
                    rect()
                        .width(Size::fill())
                        .padding((0., space::S4, 0., 0.))
                        .spacing(space::S4)
                        .child(list)
                        .maybe_child(bluetooth_notice),
                ),
            );

        page(
            header,
            content,
            footer(
                "Click a device or use the arrow keys and Enter.",
                &palette,
                Btn::new("Cancel").on_press(move |()| cancel.discard_draft()),
            ),
        )
        .on_global_key_down(on_key)
    }
}

/// The items about to be sent, removable.
#[derive(PartialEq)]
struct Chips {
    draft: Draft,
}

impl Component for Chips {
    fn render(&self) -> impl IntoElement {
        let palette = use_palette();
        let controller = use_consume::<Controller>();
        let chip = |glyph: Glyph, label: String, size: Option<u64>, remove: Action, key: String| {
            let remove_it = controller.clone();
            rect()
                .key(key)
                .width(Size::px(CHIP_WIDTH))
                .horizontal()
                .content(Content::flex())
                .cross_align(Alignment::Center)
                .spacing(space::S2)
                .padding((space::S1, space::S1, space::S1, space::S3))
                .corner_radius(radius::MD - 2.)
                .background(palette.surface)
                .child(glyph.view(15., palette.text))
                .child(
                    rect().width(Size::flex(1.)).child(
                        text(label, font::size::SM, palette.text)
                            .width(Size::fill())
                            .max_lines(1)
                            .text_overflow(TextOverflow::Ellipsis),
                    ),
                )
                .maybe_child(size.map(|size| caption(format::bytes(size), &palette).max_lines(1)))
                .child(IconBtn::new(Glyph::x(), "Remove", move |()| {
                    remove_it.dispatch(remove.clone());
                }))
                .into_element()
        };
        let items = self.draft.items.iter().enumerate().map(|(index, item)| {
            let label = match (&item.error, item.kind) {
                (Some(_), _) => format!("{} (cannot be read)", item.name),
                (None, ItemKind::Folder { files }) => format!("{} · {files} files", item.name),
                (None, ItemKind::File) => item.name.clone(),
            };
            chip(
                item_glyph(item),
                label,
                Some(item.size),
                Action::RemoveItem(index),
                item.path.display().to_string(),
            )
        });
        let texts = self.draft.texts.iter().enumerate().map(|(index, text)| {
            chip(
                if format::is_link(text) {
                    Glyph::link()
                } else {
                    Glyph::file_text()
                },
                text.clone(),
                None,
                Action::RemoveText(index),
                format!("text-{index}"),
            )
        });
        rect()
            .width(Size::fill())
            .horizontal()
            .content(Content::wrap_spacing(space::S2))
            .spacing(space::S2)
            .children(items.chain(texts))
            .maybe_child(self.draft.wifi.as_ref().map(|network| {
                chip(
                    Glyph::wifi(),
                    network.ssid.clone(),
                    None,
                    Action::RemoveWifi,
                    "wifi".to_owned(),
                )
            }))
            .maybe_child((self.draft.preparing > 0).then(|| spinner(16.)))
    }
}

#[derive(PartialEq)]
struct DeviceCard {
    device: Device,
    enabled: bool,
    /// Chosen with the arrow keys.
    selected: bool,
}

impl Component for DeviceCard {
    fn render(&self) -> impl IntoElement {
        let palette = use_palette();
        let controller = use_consume::<Controller>();
        let mut hovered = use_state(|| false);
        let reachable = self.device.is_reachable();
        let active = (*hovered.read() || self.selected) && reachable && self.enabled;
        let device = self.device.clone();
        let enabled = self.enabled;
        let detail = if device.over_bluetooth_only() {
            format!("{} · Bluetooth", crate::state::device_label(device.kind))
        } else if reachable {
            format!("{} · Wi-Fi", crate::state::device_label(device.kind))
        } else {
            "Waking it up over Bluetooth".to_owned()
        };
        let tone = if active { palette.accent } else { palette.text };
        rect()
            .width(Size::fill())
            .padding((space::S6, space::S4))
            .spacing(space::S2)
            .cross_align(Alignment::Center)
            .corner_radius(radius::LG - 4.)
            .background(if active {
                palette.soft(palette.accent)
            } else {
                palette.bg
            })
            .border(
                Border::new()
                    .fill(if active {
                        palette.accent
                    } else {
                        palette.border
                    })
                    .width(if active { 2. } else { 1. }),
            )
            .opacity(if reachable { 1. } else { 0.6 })
            .a11y_role(AccessibilityRole::Button)
            .a11y_focusable(reachable && enabled)
            .on_pointer_enter(move |_| hovered.set(true))
            .on_pointer_leave(move |_| hovered.set(false))
            .on_press(move |_| {
                if enabled {
                    controller.send_to(device.clone());
                }
            })
            .child(
                rect()
                    .center()
                    .width(Size::px(48.))
                    .height(Size::px(48.))
                    .corner_radius(radius::MD)
                    .background(if active {
                        palette.soft(palette.accent)
                    } else {
                        palette.surface
                    })
                    .child(device_glyph(self.device.kind).view(22., tone)),
            )
            .child(
                text(self.device.name.clone(), font::size::SM + 1., palette.text)
                    .font_weight(FontWeight::SEMI_BOLD)
                    .max_lines(1)
                    .text_overflow(TextOverflow::Ellipsis),
            )
            .child(caption(detail, &palette))
            .maybe_child((!reachable).then(|| {
                rect()
                    .position(Position::new_absolute().top(space::S3).right(space::S3))
                    .child(spinner(14.))
            }))
    }
}

/// Connecting, then the PIN while the receiver decides.
#[derive(PartialEq)]
struct Waiting {
    outgoing: Outgoing,
}

impl Component for Waiting {
    fn render(&self) -> impl IntoElement {
        let palette = use_palette();
        let controller = use_consume::<Controller>();
        let outgoing = &self.outgoing;
        let id = outgoing.id;
        let device = &outgoing.device;
        let pin = match &outgoing.phase {
            Phase::Waiting { pin } => Some(pin.clone()),
            _ => None,
        };
        let heading = if pin.is_some() {
            format!("Waiting for {} to accept", device.name)
        } else {
            format!("Connecting to {}…", device.name)
        };
        let kind = crate::state::device_label(device.kind).to_lowercase();
        page(
            rect(),
            rect()
                .expanded()
                .center()
                .spacing(space::S3)
                .child(tile(
                    device_glyph(device.kind),
                    palette.accent,
                    &palette,
                    64.,
                ))
                .child(rect().height(Size::px(space::S2)))
                .child(title(heading, &palette).font_size(font::size::LG - 2.))
                .child(caption(
                    format!("Check that the same code shows on the {kind}."),
                    &palette,
                ))
                .child(rect().height(Size::px(space::S2)))
                .child(pin_box(pin.as_deref(), &palette))
                .child(caption(
                    format!(
                        "{} · {}",
                        format::items(outgoing.draft.count()),
                        format::bytes(outgoing.draft.total())
                    ),
                    &palette,
                )),
            footer(
                "",
                &palette,
                Btn::new("Cancel").on_press(move |()| controller.cancel(id)),
            ),
        )
    }
}

pub(crate) fn pin_box(pin: Option<&str>, palette: &Palette) -> Rect {
    rect()
        .width(Size::px(240.))
        .height(Size::px(96.))
        .center()
        .corner_radius(radius::LG - 4.)
        .background(palette.surface)
        .child(pin.map_or_else(
            || spinner(24.).into_element(),
            |pin| {
                text(format::pin(pin), font::size::XXL + 6., palette.text)
                    .font_weight(FontWeight::BOLD)
                    .into_element()
            },
        ))
}

/// One row per item with its share of the progress. Items are sent in
/// order, so each one's progress follows from the bytes moved so far.
pub(crate) fn progress_rows(
    rows: Vec<(Glyph, String, String, u64)>,
    transferred: u64,
    palette: &Palette,
) -> Rect {
    let mut before = 0_u64;
    rect()
        .width(Size::fill())
        .spacing(space::S3)
        .children(
            rows.into_iter()
                .enumerate()
                .map(|(index, (glyph, name, detail, size))| {
                    let done = transferred.saturating_sub(before).min(size);
                    before += size;
                    let status: Element = if size == 0 || done >= size {
                        Glyph::check().view(18., palette.success).into()
                    } else if done == 0 {
                        caption("Waiting", palette).into()
                    } else {
                        #[expect(clippy::cast_precision_loss, reason = "a percentage")]
                        let fraction = done as f64 / size as f64;
                        rect()
                            .width(Size::px(140.))
                            .horizontal()
                            .content(Content::flex())
                            .cross_align(Alignment::Center)
                            .spacing(space::S2)
                            .child(
                                rect()
                                    .width(Size::flex(1.))
                                    .child(progress_bar(fraction, 6., palette)),
                            )
                            .child(caption(format!("{:.0}%", fraction * 100.), palette))
                            .into()
                    };
                    rect()
                        .key(index)
                        .width(Size::fill())
                        .horizontal()
                        .content(Content::flex())
                        .cross_align(Alignment::Center)
                        .spacing(space::S4)
                        .child(plain_tile(glyph, palette))
                        .child(
                            rect()
                                .width(Size::flex(1.))
                                .spacing(2.)
                                .child(
                                    body(name, palette)
                                        .max_lines(1)
                                        .text_overflow(TextOverflow::Ellipsis),
                                )
                                .child(caption(detail, palette)),
                        )
                        .child(status)
                        .into_element()
                }),
        )
}

/// The overall bar with bytes, rate and time left.
pub(crate) fn progress_summary(
    transferred: u64,
    total: u64,
    started: Instant,
    palette: &Palette,
) -> Rect {
    let elapsed = started.elapsed();
    let speed = [
        format::rate(transferred, elapsed),
        format::remaining(transferred, total, elapsed),
    ]
    .into_iter()
    .flatten()
    .collect::<Vec<_>>()
    .join(" · ");
    #[expect(clippy::cast_precision_loss, reason = "a progress bar")]
    let fraction = if total == 0 {
        1.0
    } else {
        transferred as f64 / total as f64
    };
    rect()
        .width(Size::fill())
        .spacing(space::S2)
        .child(progress_bar(fraction, 8., palette))
        .child(
            rect()
                .width(Size::fill())
                .horizontal()
                .content(Content::flex())
                .child(
                    rect().width(Size::flex(1.)).child(
                        text(
                            format!("{} of {}", format::bytes(transferred), format::bytes(total)),
                            font::size::SM,
                            palette.text,
                        )
                        .font_weight(FontWeight::MEDIUM),
                    ),
                )
                .child(caption(speed, palette)),
        )
}

/// A device tile with a heading and a line under it.
pub(crate) fn transfer_header(
    glyph: Glyph,
    heading: String,
    detail: String,
    palette: &Palette,
) -> Rect {
    rect()
        .horizontal()
        .content(Content::flex())
        .cross_align(Alignment::Center)
        .spacing(space::S4)
        .child(tile(glyph, palette.accent, palette, 48.))
        .child(
            rect()
                .spacing(space::S1)
                .child(title(heading, palette))
                .child(caption(detail, palette)),
        )
}

#[derive(PartialEq)]
struct Sending {
    outgoing: Outgoing,
}

impl Component for Sending {
    fn render(&self) -> impl IntoElement {
        let palette = use_palette();
        let controller = use_consume::<Controller>();
        let outgoing = &self.outgoing;
        let id = outgoing.id;
        let Phase::Moving { progress, started } = outgoing.phase.clone() else {
            return rect().into_element();
        };
        let mut rows: Vec<(Glyph, String, String, u64)> = outgoing
            .draft
            .sendable()
            .map(|item| {
                let detail = match item.kind {
                    ItemKind::Folder { files } => {
                        format!("{} · {files} files", format::bytes(item.size))
                    }
                    ItemKind::File => format::bytes(item.size),
                };
                (item_glyph(item), item.name.clone(), detail, item.size)
            })
            .collect();
        rows.extend(outgoing.draft.texts.iter().map(|text| {
            (
                Glyph::file_text(),
                text.clone(),
                "Text".to_owned(),
                text.len() as u64,
            )
        }));
        rows.extend(outgoing.draft.wifi.iter().map(|network| {
            (
                Glyph::wifi(),
                network.ssid.clone(),
                "Wi-Fi network".to_owned(),
                0,
            )
        }));
        page(
            transfer_header(
                device_glyph(outgoing.device.kind),
                format!("Sending to {}", outgoing.device.name),
                "Accepted".to_owned(),
                &palette,
            ),
            rect()
                .width(Size::fill())
                .spacing(space::S6)
                .child(progress_summary(
                    progress.transferred,
                    progress.total,
                    started,
                    &palette,
                ))
                .child(ScrollView::new().height(Size::fill()).child(progress_rows(
                    rows,
                    progress.transferred,
                    &palette,
                ))),
            footer(
                "You can close the window. Sending continues in the background.",
                &palette,
                Btn::new("Cancel").on_press(move |()| controller.cancel(id)),
            ),
        )
        .into_element()
    }
}

/// How the send ended, with what to do next.
#[derive(PartialEq)]
struct Finished {
    outgoing: Outgoing,
}

impl Component for Finished {
    fn render(&self) -> impl IntoElement {
        let palette = use_palette();
        let controller = use_consume::<Controller>();
        let outgoing = &self.outgoing;
        let Phase::Done { outcome, elapsed } = outgoing.phase.clone() else {
            return rect().into_element();
        };
        let name = outgoing.device.name.clone();
        let again = controller.clone();
        let done = controller;
        let percent = (outgoing.last_fraction * 100.).round();

        let (glyph, tone, heading, detail, retry_label) = match &outcome {
            Outcome::Delivered | Outcome::Received { .. } => (
                Glyph::check(),
                palette.success,
                format!("Sent to {name}"),
                format!(
                    "{} · {} in {}",
                    format::items(outgoing.draft.count()),
                    format::bytes(outgoing.draft.total()),
                    format::duration(elapsed)
                ),
                "Send more",
            ),
            Outcome::Declined(Decline::NotEnoughSpace) => (
                Glyph::hard_drive(),
                palette.warning,
                format!("Not enough space on {name}"),
                format!(
                    "It needs {} free. Free up space or send fewer items.",
                    format::bytes(outgoing.draft.total())
                ),
                "Edit items",
            ),
            Outcome::Declined(Decline::TimedOut) => (
                Glyph::x(),
                palette.danger,
                format!("{name} did not answer"),
                "Nothing was sent.".to_owned(),
                "Try again",
            ),
            Outcome::Declined(_) => (
                Glyph::x(),
                palette.danger,
                format!("{name} declined"),
                "Nothing was sent.".to_owned(),
                "Choose another device",
            ),
            Outcome::Canceled => (
                Glyph::x(),
                palette.muted,
                "Canceled".to_owned(),
                format!("You stopped sending to {name}."),
                "Send again",
            ),
            Outcome::CanceledByPeer => (
                Glyph::x(),
                palette.danger,
                format!("{name} canceled"),
                format!("Sending stopped at {percent}%. The partial files were removed."),
                "Try again",
            ),
            Outcome::NotEnoughSpace { .. } => (
                Glyph::hard_drive(),
                palette.warning,
                format!("Not enough space on {name}"),
                "Free up space or send fewer items.".to_owned(),
                "Edit items",
            ),
            Outcome::Unreachable => (
                Glyph::wifi_off(),
                palette.danger,
                format!("Cannot reach {name}"),
                "Check that it is on the same Wi-Fi and Quick Share is open.".to_owned(),
                "Try again",
            ),
            Outcome::Failed(reason) => (
                Glyph::triangle_alert(),
                palette.danger,
                if percent > 0. {
                    format!("Sending stopped at {percent}%")
                } else {
                    "Sending failed".to_owned()
                },
                reason.clone(),
                "Try again",
            ),
        };
        let delivered = matches!(outcome, Outcome::Delivered);

        centered(
            rect()
                .expanded()
                .padding(space::S8)
                .child(
                    card(&palette)
                        .child(
                            rect()
                                .width(Size::fill())
                                .horizontal()
                                .content(Content::flex())
                                .spacing(space::S4)
                                .child(tile(glyph, tone, &palette, 40.))
                                .child(
                                    rect()
                                        .width(Size::flex(1.))
                                        .spacing(space::S1)
                                        .child(
                                            text(heading, font::size::MD, palette.text)
                                                .font_weight(FontWeight::SEMI_BOLD),
                                        )
                                        .child(text(detail, font::size::SM, palette.muted)),
                                ),
                        )
                        .child(
                            rect()
                                .width(Size::fill())
                                .horizontal()
                                .content(Content::flex())
                                .main_align(Alignment::End)
                                .spacing(space::S2)
                                .child(
                                    Btn::new(retry_label)
                                        .on_press(move |()| again.finish_send(true)),
                                )
                                .child(
                                    Btn::new("Done")
                                        .primary()
                                        .on_press(move |()| done.finish_send(false)),
                                ),
                        ),
                )
                .maybe_child((!delivered).then(|| rect().height(Size::px(0.)))),
            Size::fill(),
        )
        .into_element()
    }
}
