//! Receiving: the request sheet, the progress view and the results.

use std::path::{Path, PathBuf};

use freya::prelude::*;
use freya::radio::use_radio;
use sendling_share::{Decline, WifiNetwork};

use super::format;
use super::send::{device_glyph, progress_rows, progress_summary, transfer_header};
use super::theme::{Palette, font, radius, space, use_palette};
use super::widgets::{
    Btn, Glyph, body, button_row, caption, card, centered, divider, plain_tile, sheet, text, tile,
};
use crate::controller::Controller;
use crate::service::{IncomingFile, IncomingRequest, Outcome};
use crate::state::{Action, AppState, Channel, Incoming, Phase, device_label};

/// Files listed in the request before "and N more".
const LISTED_FILES: usize = 3;

fn file_glyph(file: &IncomingFile) -> Glyph {
    if file.mime_type.starts_with("image/") {
        Glyph::image()
    } else {
        Glyph::file()
    }
}

/// `5 files`, `a link`, `2 files and a text`.
pub(crate) fn offer_summary(request: &IncomingRequest) -> String {
    let files = match request.files.len() {
        0 => None,
        1 => Some("a file".to_owned()),
        n => Some(format!("{n} files")),
    };
    let texts = match request.texts.len() {
        0 => None,
        1 if request.texts.first().is_some_and(|t| format::is_link(t)) => Some("a link".to_owned()),
        1 => Some("a text".to_owned()),
        n => Some(format!("{n} texts")),
    };
    let networks = match request.networks.len() {
        0 => None,
        1 => Some("a Wi-Fi network".to_owned()),
        n => Some(format!("{n} Wi-Fi networks")),
    };
    let parts: Vec<String> = [files, texts, networks].into_iter().flatten().collect();
    match parts.as_slice() {
        [] => "nothing".to_owned(),
        [one] => one.clone(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

/// The request waiting for an answer, over whatever is on screen.
#[derive(PartialEq)]
pub(crate) struct RequestSheet;

impl Component for RequestSheet {
    fn render(&self) -> impl IntoElement {
        let palette = use_palette();
        let controller = use_consume::<Controller>();
        let state = use_radio::<AppState, Channel>(Channel::Incoming);
        let settings = use_radio::<AppState, Channel>(Channel::Settings);
        let Some(incoming) = state.read().pending_request().cloned() else {
            return rect().into_element();
        };
        let save_dir = settings.read().settings.save_dir.clone();
        let folder = save_dir.file_name().map_or_else(
            || save_dir.display().to_string(),
            |n| n.to_string_lossy().into_owned(),
        );
        let request = &incoming.request;
        let id = incoming.id;
        let accept = controller.clone();
        let decline = controller.clone();
        let keys = controller.clone();
        let change = controller;
        let has_files = !request.files.is_empty();
        let fits = incoming.fits();
        let space = incoming
            .available
            .map(|available| format!(" · {} free", format::bytes(available)))
            .unwrap_or_default();
        // Enter accepts (when it fits), Esc declines.
        let on_key = move |event: Event<KeyboardEventData>| match event.key {
            Key::Named(NamedKey::Enter) if fits => keys.answer(id, true),
            Key::Named(NamedKey::Escape) => keys.answer(id, false),
            _ => {}
        };
        let kind = device_label(request.device).to_lowercase();

        let files =
            rect()
                .width(Size::fill())
                .spacing(space::S2)
                .children(request.files.iter().take(LISTED_FILES).enumerate().map(
                    |(index, file)| {
                        rect()
                            .key(index)
                            .width(Size::fill())
                            .horizontal()
                            .content(Content::flex())
                            .cross_align(Alignment::Center)
                            .spacing(space::S3)
                            .child(file_glyph(file).view(18., palette.muted))
                            .child(
                                rect().width(Size::flex(1.)).child(
                                    body(file.name.clone(), &palette)
                                        .max_lines(1)
                                        .text_overflow(TextOverflow::Ellipsis),
                                ),
                            )
                            .child(caption(format::bytes(file.size), &palette))
                            .into_element()
                    },
                ))
                .maybe_child((request.files.len() > LISTED_FILES).then(|| {
                    rect().padding((0., 0., 0., 30.)).child(caption(
                        format!("and {} more", request.files.len() - LISTED_FILES),
                        &palette,
                    ))
                }))
                .children(request.texts.iter().enumerate().map(|(index, preview)| {
                    rect()
                        .key(index + 1000)
                        .width(Size::fill())
                        .padding(space::S3)
                        .corner_radius(radius::MD - 2.)
                        .background(palette.surface)
                        .child(
                            text(
                                preview.clone(),
                                font::size::SM,
                                if format::is_link(preview) {
                                    palette.accent_text
                                } else {
                                    palette.text
                                },
                            )
                            .max_lines(4)
                            .text_overflow(TextOverflow::Ellipsis),
                        )
                        .into_element()
                }))
                .children(request.networks.iter().enumerate().map(|(index, ssid)| {
                    rect()
                        .key(index + 2000)
                        .width(Size::fill())
                        .horizontal()
                        .content(Content::flex())
                        .cross_align(Alignment::Center)
                        .spacing(space::S3)
                        .child(Glyph::wifi().view(18., palette.muted))
                        .child(
                            rect().width(Size::flex(1.)).child(
                                body(ssid.clone(), &palette)
                                    .max_lines(1)
                                    .text_overflow(TextOverflow::Ellipsis),
                            ),
                        )
                        .child(caption("Wi-Fi network", &palette))
                        .into_element()
                }));

        let code = rect()
            .width(Size::fill())
            .horizontal()
            .content(Content::flex())
            .cross_align(Alignment::Center)
            .spacing(space::S6)
            .padding(space::S4)
            .corner_radius(radius::MD)
            .background(palette.surface)
            .child(
                rect()
                    .spacing(space::S1)
                    .child(caption("Code", &palette))
                    .child(
                        text(format::pin(&request.pin), font::size::XL + 4., palette.text)
                            .font_weight(FontWeight::BOLD),
                    ),
            )
            .child(rect().width(Size::flex(1.)).child(caption(
                format!("Make sure the {kind} shows the same code."),
                &palette,
            )));

        let destination = has_files.then(|| {
            rect()
                .width(Size::fill())
                .horizontal()
                .content(Content::flex())
                .cross_align(Alignment::Center)
                .spacing(space::S2)
                .child(Glyph::folder().view(16., palette.muted))
                .child(
                    rect()
                        .width(Size::flex(1.))
                        .child(body(format!("Save to {folder}{space}"), &palette)),
                )
                .child(
                    Btn::new("Change")
                        .ghost()
                        .on_press(move |()| change.pick_save_dir()),
                )
        });
        let no_space = (!fits).then(|| {
            rect()
                .width(Size::fill())
                .horizontal()
                .content(Content::flex())
                .spacing(space::S2)
                .padding(space::S3)
                .corner_radius(radius::MD - 2.)
                .background(palette.soft(palette.warning))
                .child(Glyph::hard_drive().view(16., palette.warning))
                .child(rect().width(Size::flex(1.)).child(text(
                    format!(
                        "Not enough space. It needs {}. Choose another folder or decline.",
                        format::bytes(request.total)
                    ),
                    font::size::SM,
                    palette.text,
                )))
        });

        // Windows puts the affirmative button first.
        let accept_btn = Btn::new("Accept")
            .primary()
            .enabled(fits)
            .on_press(move |()| accept.answer(id, true));
        let decline_btn = Btn::new("Decline").on_press(move |()| decline.answer(id, false));
        let buttons = if cfg!(windows) {
            rect()
                .horizontal()
                .content(Content::flex())
                .spacing(space::S2)
                .child(accept_btn)
                .child(decline_btn)
        } else {
            rect()
                .horizontal()
                .content(Content::flex())
                .spacing(space::S2)
                .child(decline_btn)
                .child(accept_btn)
        };

        let content = rect()
            .width(Size::fill())
            .spacing(space::S4)
            .child(
                rect()
                    .horizontal()
                    .content(Content::flex())
                    .cross_align(Alignment::Center)
                    .spacing(space::S4)
                    .child(tile(
                        device_glyph(request.device),
                        palette.accent,
                        &palette,
                        48.,
                    ))
                    .child(
                        rect()
                            .spacing(space::S1)
                            .child(
                                text(request.sender.clone(), font::size::MD + 1., palette.text)
                                    .font_weight(FontWeight::SEMI_BOLD),
                            )
                            .child(caption(
                                if request.total == 0 {
                                    format!("wants to share {}", offer_summary(&incoming.request))
                                } else {
                                    format!(
                                        "wants to share {} · {}",
                                        offer_summary(&incoming.request),
                                        format::bytes(request.total)
                                    )
                                },
                                &palette,
                            )),
                    ),
            )
            .child(files)
            .child(code)
            .maybe_child(destination)
            .maybe_child(no_space)
            .child(
                rect()
                    .width(Size::fill())
                    .horizontal()
                    .content(Content::flex())
                    .main_align(Alignment::End)
                    .child(buttons),
            );

        sheet(&palette, 440., content)
            .on_global_key_down(on_key)
            .into_element()
    }
}

/// Receiving transfers and their results, one block per device.
#[derive(PartialEq)]
pub(crate) struct Receiving;

impl Component for Receiving {
    fn render(&self) -> impl IntoElement {
        let palette = use_palette();
        let state = use_radio::<AppState, Channel>(Channel::Incoming);
        let state = state.read();
        let transfers = state.receiving().cloned();
        ScrollView::new().height(Size::fill()).child(centered(
            rect()
                .width(Size::fill())
                .padding(space::S8)
                .spacing(space::S6)
                .children(transfers.enumerate().flat_map(|(index, incoming)| {
                    let separator =
                        (index > 0).then(|| divider(&palette).key(index * 2 + 1).into_element());
                    let block: Element = match incoming.phase {
                        Phase::Done { .. } => Received { incoming }.into(),
                        _ => InProgress { incoming }.into(),
                    };
                    separator
                        .into_iter()
                        .chain(std::iter::once(rect().key(index * 2).child(block).into()))
                })),
            Size::auto(),
        ))
    }
}

#[derive(PartialEq)]
struct InProgress {
    incoming: Incoming,
}

impl Component for InProgress {
    fn render(&self) -> impl IntoElement {
        let palette = use_palette();
        let controller = use_consume::<Controller>();
        let incoming = &self.incoming;
        let id = incoming.id;
        let Phase::Moving { progress, started } = incoming.phase.clone() else {
            return rect().into_element();
        };
        let request = &incoming.request;
        let rows = request
            .files
            .iter()
            .map(|file| {
                (
                    file_glyph(file),
                    file.name.clone(),
                    format::bytes(file.size),
                    file.size,
                )
            })
            .chain(
                request
                    .texts
                    .iter()
                    .map(|text| (Glyph::file_text(), text.clone(), "Text".to_owned(), 0)),
            )
            .collect();
        rect()
            .width(Size::fill())
            .spacing(space::S6)
            .child(
                rect()
                    .width(Size::fill())
                    .horizontal()
                    .content(Content::flex())
                    .cross_align(Alignment::Center)
                    .child(rect().width(Size::flex(1.)).child(transfer_header(
                        device_glyph(request.device),
                        format!("Receiving from {}", request.sender),
                        format!("Code {}", request.pin),
                        &palette,
                    )))
                    .child(Btn::new("Cancel").on_press(move |()| controller.cancel(id))),
            )
            .child(progress_summary(
                progress.transferred,
                progress.total,
                started,
                &palette,
            ))
            .child(progress_rows(rows, progress.transferred, &palette))
            .into_element()
    }
}

#[derive(PartialEq)]
struct Received {
    incoming: Incoming,
}

impl Component for Received {
    fn render(&self) -> impl IntoElement {
        let palette = use_palette();
        let controller = use_consume::<Controller>();
        let incoming = &self.incoming;
        let id = incoming.id;
        let Phase::Done { outcome, .. } = incoming.phase.clone() else {
            return rect().into_element();
        };
        let sender = incoming.request.sender.clone();
        let close = controller.clone();
        let close_btn = Btn::new("Close").on_press(move |()| close.dispatch(Action::Dismiss(id)));

        let failure = |glyph: Glyph, tone: Color, heading: String, detail: String| {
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
                        .child(close_btn),
                )
                .into_element()
        };

        match outcome {
            Outcome::Received { files, texts, wifi } => received_view(
                &controller,
                &palette,
                &sender,
                incoming,
                Contents {
                    files: &files,
                    texts: &texts,
                    wifi: &wifi,
                },
            ),
            Outcome::NotEnoughSpace { needed, available } => failure(
                Glyph::hard_drive(),
                palette.warning,
                format!("Not enough space for {sender}'s files"),
                format!(
                    "It needs {}, only {} are free. Nothing was saved.",
                    format::bytes(needed),
                    format::bytes(available)
                ),
            ),
            Outcome::CanceledByPeer => failure(
                Glyph::x(),
                palette.danger,
                format!("{sender} canceled"),
                "The partial files were removed.".to_owned(),
            ),
            Outcome::Canceled => failure(
                Glyph::x(),
                palette.muted,
                "Canceled".to_owned(),
                "You stopped receiving. The partial files were removed.".to_owned(),
            ),
            Outcome::Declined(Decline::NotEnoughSpace) => failure(
                Glyph::hard_drive(),
                palette.warning,
                "Not enough space".to_owned(),
                "The request was declined.".to_owned(),
            ),
            Outcome::Failed(reason) => failure(
                Glyph::triangle_alert(),
                palette.danger,
                format!("Receiving from {sender} failed"),
                format!("{reason} The partial files were removed."),
            ),
            Outcome::Declined(_) | Outcome::Delivered | Outcome::Unreachable => failure(
                Glyph::triangle_alert(),
                palette.danger,
                format!("Receiving from {sender} stopped"),
                "Nothing was saved.".to_owned(),
            ),
        }
    }
}

fn received_view(
    controller: &Controller,
    palette: &Palette,
    sender: &str,
    incoming: &Incoming,
    contents: Contents<'_>,
) -> Element {
    let Contents { files, texts, wifi } = contents;
    let id = incoming.id;
    let folder = incoming.save_dir.file_name().map_or_else(
        || incoming.save_dir.display().to_string(),
        |n| n.to_string_lossy().into_owned(),
    );
    let close = controller.clone();

    let files_block = (!files.is_empty()).then(|| {
        let first = files.first().cloned().unwrap_or_default();
        let show = controller.clone();
        let open = controller.clone();
        let open_target = if files.len() == 1 {
            first.clone()
        } else {
            first
                .parent()
                .map(std::path::Path::to_path_buf)
                .unwrap_or_default()
        };
        let total: u64 = incoming.request.files.iter().map(|file| file.size).sum();
        rect()
            .width(Size::fill())
            .spacing(space::S4)
            .child(
                rect()
                    .horizontal()
                    .content(Content::flex())
                    .cross_align(Alignment::Center)
                    .spacing(space::S4)
                    .child(tile(Glyph::check(), palette.success, palette, 40.))
                    .child(
                        rect()
                            .spacing(space::S1)
                            .child(
                                text(
                                    format!(
                                        "{} from {sender}",
                                        if files.len() == 1 {
                                            "1 file".to_owned()
                                        } else {
                                            format!("{} files", files.len())
                                        }
                                    ),
                                    font::size::MD + 1.,
                                    palette.text,
                                )
                                .font_weight(FontWeight::SEMI_BOLD),
                            )
                            .child(caption(
                                format!("Saved to {folder} · {}", format::bytes(total)),
                                palette,
                            )),
                    ),
            )
            .maybe_child(thumbnails(files, palette))
            .child(
                rect()
                    .width(Size::fill())
                    .spacing(space::S2)
                    .children(others(files).take(6).enumerate().map(|(index, path)| {
                        let name = path
                            .file_name()
                            .map(|n| n.to_string_lossy().into_owned())
                            .unwrap_or_default();
                        rect()
                            .key(index)
                            .horizontal()
                            .content(Content::flex())
                            .cross_align(Alignment::Center)
                            .spacing(space::S3)
                            .child(plain_tile(Glyph::file(), palette))
                            .child(body(name, palette))
                            .into_element()
                    }))
                    .maybe_child({
                        let rest = others(files).count().saturating_sub(6);
                        (rest > 0).then(|| caption(format!("and {rest} more"), palette))
                    }),
            )
            .child(
                button_row()
                    .child(
                        Btn::new("Show in folder")
                            .icon(Glyph::folder())
                            .primary()
                            .on_press(move |()| show.show_in_folder(&first)),
                    )
                    .child(
                        Btn::new("Open")
                            .icon(Glyph::external_link())
                            .on_press(move |()| open.open(&open_target.to_string_lossy())),
                    ),
            )
    });

    let texts_block = texts.iter().enumerate().map(|(index, received)| {
        let link = format::is_link(received);
        let open = controller.clone();
        let target = received.clone();
        let copied = received.clone();
        rect()
            .key(index + 100)
            .width(Size::fill())
            .spacing(space::S4)
            .child(
                rect()
                    .horizontal()
                    .content(Content::flex())
                    .cross_align(Alignment::Center)
                    .spacing(space::S4)
                    .child(tile(
                        if link {
                            Glyph::link()
                        } else {
                            Glyph::file_text()
                        },
                        palette.accent,
                        palette,
                        40.,
                    ))
                    .child(
                        rect()
                            .spacing(space::S1)
                            .child(
                                text(
                                    format!("{} from {sender}", if link { "Link" } else { "Text" }),
                                    font::size::MD + 1.,
                                    palette.text,
                                )
                                .font_weight(FontWeight::SEMI_BOLD),
                            )
                            .child(caption(
                                "Texts and links are kept in Recent, not saved as files.",
                                palette,
                            )),
                    ),
            )
            .child(
                rect()
                    .width(Size::fill())
                    .padding(space::S4)
                    .corner_radius(radius::MD)
                    .background(palette.surface)
                    .child(
                        text(
                            received.clone(),
                            font::size::SM,
                            if link {
                                palette.accent_text
                            } else {
                                palette.text
                            },
                        )
                        .max_lines(8)
                        .text_overflow(TextOverflow::Ellipsis),
                    ),
            )
            .child(
                button_row()
                    .maybe_child(link.then(|| {
                        Btn::new("Open link")
                            .icon(Glyph::external_link())
                            .primary()
                            .on_press(move |()| open.open(&target))
                    }))
                    .child(
                        Btn::new("Copy")
                            .icon(Glyph::copy())
                            .on_press(move |()| Controller::copy(copied.clone())),
                    ),
            )
            .into_element()
    });

    rect()
        .width(Size::fill())
        .spacing(space::S6)
        .maybe_child(files_block)
        .children(texts_block)
        .children(wifi.iter().enumerate().map(|(index, network)| {
            rect()
                .key(index + 200)
                .width(Size::fill())
                .child(WifiCard {
                    network: network.clone(),
                    sender: sender.to_owned(),
                })
                .into_element()
        }))
        .child(
            rect()
                .width(Size::fill())
                .horizontal()
                .content(Content::flex())
                .main_align(Alignment::End)
                .child(Btn::new("Done").on_press(move |()| close.dispatch(Action::Dismiss(id)))),
        )
        .into_element()
}

/// Thumbnails shown for received pictures.
const THUMBNAILS: usize = 5;
const THUMBNAIL_SIZE: f32 = 96.;

/// Whether a received file is a picture Freya can decode.
fn is_picture(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| {
            matches!(
                ext.to_ascii_lowercase().as_str(),
                "jpg" | "jpeg" | "png" | "webp" | "gif" | "bmp"
            )
        })
}

/// Received files that are not pictures; pictures get thumbnails.
fn others(files: &[PathBuf]) -> impl Iterator<Item = &PathBuf> {
    files.iter().filter(|path| !is_picture(path))
}

/// A row of picture thumbnails, the last one counting the rest.
fn thumbnails(files: &[PathBuf], palette: &Palette) -> Option<Rect> {
    let pictures: Vec<&PathBuf> = files.iter().filter(|path| is_picture(path)).collect();
    if pictures.is_empty() {
        return None;
    }
    let rest = pictures.len().saturating_sub(THUMBNAILS);
    let muted = palette.muted;
    Some(
        // Wraps in a narrow window.
        rect()
            .width(Size::fill())
            .horizontal()
            .content(Content::wrap_spacing(space::S3))
            .spacing(space::S3)
            .children(
                pictures
                    .into_iter()
                    .take(THUMBNAILS)
                    .enumerate()
                    .map(|(index, path)| {
                        rect()
                            .key(index)
                            .width(Size::px(THUMBNAIL_SIZE))
                            .height(Size::px(THUMBNAIL_SIZE))
                            .corner_radius(radius::LG - 4.)
                            .overflow(Overflow::Clip)
                            .background(palette.surface)
                            .child(
                                ImageViewer::new(path.clone())
                                    .width(Size::fill())
                                    .height(Size::fill())
                                    .aspect_ratio(AspectRatio::Max)
                                    .image_cover(ImageCover::Center)
                                    // A picture that no longer opens: its kind, not the error.
                                    .error_renderer(move |_: String| {
                                        rect()
                                            .expanded()
                                            .center()
                                            .child(Glyph::image().view(28., muted))
                                            .into_element()
                                    }),
                            )
                            .into_element()
                    }),
            )
            .maybe_child((rest > 0).then(|| {
                rect()
                    .width(Size::px(THUMBNAIL_SIZE))
                    .height(Size::px(THUMBNAIL_SIZE))
                    .center()
                    .corner_radius(radius::LG - 4.)
                    .background(palette.surface)
                    .child(text(format!("+{rest}"), font::size::LG, palette.muted))
            })),
    )
}

/// What a finished share brought.
#[derive(Clone, Copy)]
struct Contents<'a> {
    files: &'a [std::path::PathBuf],
    texts: &'a [String],
    wifi: &'a [WifiNetwork],
}

/// A received Wi-Fi network. The password is only on this card: Recent
/// keeps the name alone.
#[derive(PartialEq)]
struct WifiCard {
    network: WifiNetwork,
    sender: String,
}

/// Joining a received network from the card.
#[derive(Debug, Clone, PartialEq)]
enum Join {
    Idle,
    Joining,
    Failed(String),
}

impl Component for WifiCard {
    fn render(&self) -> impl IntoElement {
        let palette = use_palette();
        let controller = use_consume::<Controller>();
        let status = use_radio::<AppState, Channel>(Channel::Status);
        let mut revealed = use_state(|| false);
        let mut join = use_state(|| Join::Idle);
        let network = &self.network;
        let joined = status.read().wifi_ssid.as_deref() == Some(network.ssid.as_str());
        let has_password = !network.password.is_empty();
        let shown = if *revealed.read() {
            network.password.clone()
        } else {
            "•".repeat(network.password.chars().count().min(16))
        };
        let password = network.password.clone();
        let name = network.ssid.clone();
        let target = network.clone();
        let detail = if has_password {
            "Connect to it, or copy the password. It is not kept after you close this."
        } else {
            "An open network: it has no password."
        };
        let joining = *join.read() == Join::Joining;
        let (connect_label, connect_enabled) = if joined {
            ("Connected", false)
        } else if joining {
            ("Connecting…", false)
        } else {
            ("Connect", true)
        };
        let failure = match &*join.read() {
            Join::Failed(reason) => Some(reason.clone()),
            Join::Idle | Join::Joining => None,
        };

        rect()
            .width(Size::fill())
            .spacing(space::S4)
            .child(
                rect()
                    .horizontal()
                    .content(Content::flex())
                    .cross_align(Alignment::Center)
                    .spacing(space::S4)
                    .child(tile(Glyph::wifi(), palette.accent, &palette, 40.))
                    .child(
                        rect()
                            .width(Size::flex(1.))
                            .spacing(space::S1)
                            .child(
                                text(
                                    format!("Wi-Fi network from {}", self.sender),
                                    font::size::MD + 1.,
                                    palette.text,
                                )
                                .font_weight(FontWeight::SEMI_BOLD),
                            )
                            .child(caption(detail, &palette)),
                    ),
            )
            .child(
                rect()
                    .width(Size::fill())
                    .padding(space::S4)
                    .spacing(space::S2)
                    .corner_radius(radius::MD)
                    .background(palette.surface)
                    .child(field("Network", network.ssid.clone(), &palette))
                    .maybe_child(has_password.then(|| field("Password", shown, &palette))),
            )
            .child(
                button_row()
                    .child(
                        Btn::new(connect_label)
                            .icon(if joined {
                                Glyph::check()
                            } else {
                                Glyph::wifi()
                            })
                            .primary()
                            .enabled(connect_enabled)
                            .on_press(move |()| {
                                join.set(Join::Joining);
                                let controller = controller.clone();
                                let network = target.clone();
                                spawn(async move {
                                    join.set(match controller.connect_wifi(network).await {
                                        Ok(()) => Join::Idle,
                                        Err(err) => Join::Failed(err.to_string()),
                                    });
                                });
                            }),
                    )
                    .maybe_child(has_password.then(|| {
                        Btn::new("Copy password")
                            .icon(Glyph::copy())
                            .on_press(move |()| Controller::copy(password.clone()))
                    }))
                    .maybe_child(has_password.then(|| {
                        let now = *revealed.read();
                        Btn::new(if now { "Hide" } else { "Show" })
                            .icon(if now { Glyph::eye_off() } else { Glyph::eye() })
                            .on_press(move |()| revealed.set(!now))
                    }))
                    .child(
                        Btn::new("Copy name")
                            .icon(Glyph::copy())
                            .on_press(move |()| Controller::copy(name.clone())),
                    ),
            )
            .maybe_child(failure.map(|reason| {
                text(
                    format!("Could not connect: {reason}"),
                    font::size::SM,
                    palette.danger,
                )
            }))
    }
}

/// `label` over `value`, in a Wi-Fi card.
fn field(label: &str, value: String, palette: &Palette) -> Rect {
    rect()
        .width(Size::fill())
        .spacing(2.)
        .child(caption(label.to_owned(), palette))
        .child(
            text(value, font::size::SM, palette.text)
                .max_lines(1)
                .text_overflow(TextOverflow::Ellipsis),
        )
}
